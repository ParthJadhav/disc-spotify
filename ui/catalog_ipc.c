/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "catalog_ipc.h"
#include "spotify_json.h"
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

void cat_init(cat_client *c) { memset(c,0,sizeof *c); c->fd=-1; c->page_size=CAT_LEGACY_PAGE; }
static void scrub(void *value,size_t length) { volatile unsigned char *p=value; while(length--) *p++=0; }
/* Only recv writes the reply buffer, at [0, received): every byte past it is already zero (each exchange's bytes are
 * scrubbed before received restarts at 0), so a scrub covers what arrived, not all 32 KiB, three times per STATUS. */
static void scrub_response(cat_client *c) { scrub(c->response,c->received<sizeof c->response?c->received:sizeof c->response); }
void cat_clear_pairing(cat_client *c) { scrub(&c->pairing,sizeof c->pairing); scrub_response(c); }
void cat_cancel(cat_client *c) { if(c->fd>=0) close(c->fd); c->fd=-1; c->stage=0; c->state.native_next_link_body_validated=false; cat_clear_pairing(c); c->received=0; }
static void finish(cat_client *c) { if(c->fd>=0) close(c->fd); c->fd=-1;c->stage=0;scrub_response(c);c->received=0; }
static bool instance_id(const char *value) {
    if(strlen(value)!=32) return false;
    for(unsigned i=0;i<32;i++) if(!((value[i]>='0'&&value[i]<='9')||(value[i]>='a'&&value[i]<='f'))) return false;
    return true;
}
static bool pair_url(const char *value) { return !strcmp(value,"https://spotify.com/pair")||!strcmp(value,"https://www.spotify.com/pair"); }
static bool code_text(const char *value) {
    size_t length=strlen(value);if(length<4||length>32) return false;
    for(size_t i=0;i<length;i++) if(!((value[i]>='0'&&value[i]<='9')||(value[i]>='A'&&value[i]<='Z')||(value[i]>='a'&&value[i]<='z')||value[i]=='-')) return false;
    return true;
}
static bool member(const char *value,const char *const *names,size_t count) {
    for(size_t i=0;i<count;i++) if(!strcmp(value,names[i])) return true;
    return false;
}
bool cat_library_is_container(const cat_library *l) {
    static const char *const containers[]={"playlists","albums","search","artists","artist","recent"};
    if(l->present&&!strcmp(l->view,"filter")) return strcmp(l->filter_root,"liked")!=0;   /* liked matches are tracks */
    return l->present&&member(l->view,containers,6);
}
bool cat_busy(const cat_client *c) { return c->fd>=0; }
static int fail(cat_client *c,const char *error) {
    /* the optional detail INFO (v8.8) failing leaves the plain v8 INFO's pin in place: cat_step reports the discovery */
    bool detail=c->command==CAT_INFO&&c->info_detail&&c->native_pinned;
    if(!detail&&c->command!=CAT_SERVICE_STATUS&&c->command!=CAT_SERVICE_LOGOUT) { c->native_pinned=c->art_capable=c->queue_capable=false;c->position_capable=c->save_capable=c->shuffle_capable=c->repeat_capable=c->seek_capable=false;c->search_categories_capable=c->recent_capable=c->lyrics_capable=c->wifi_resume_capable=c->filter_capable=c->recovery_retry_capable=c->auth_recovery_capable=false;c->status_detail_capable=c->recovery_reason_capable=c->reconnecting_reason_capable=c->playback_failure_capable=c->process_uptime_capable=c->has_uptime=false;memset(&c->lyrics,0,sizeof c->lyrics);c->page_size=CAT_LEGACY_PAGE;memset(&c->queue,0,sizeof c->queue);scrub(c->native_instance,sizeof c->native_instance); }
    snprintf(c->error,sizeof c->error,"%s",error); c->ok=c->accepted=false; cat_cancel(c); return -1;
}
static int number64(const char *js,const jsmntok_t *t,uint64_t *out) {
    if(t->type!=JSMN_PRIMITIVE||t->end<=t->start||(t->end-t->start>1&&js[t->start]=='0')) return -1;
    uint64_t value=0;
    for(int i=t->start;i<t->end;i++) { unsigned char ch=(unsigned char)js[i]; if(ch<'0'||ch>'9'||value>(UINT64_MAX-(ch-'0'))/10) return -1; value=value*10+(ch-'0'); }
    *out=value; return 0;
}
static int optional_error(const char *js,const jsmntok_t *token,char *out,size_t cap) {
    if(token->type==JSMN_PRIMITIVE&&equal(js,token,"null")) { out[0]=0; return 0; }
    return text(js,token,out,cap)||!out[0] ? -1 : 0;
}
static bool has_key(const char *js,const jsmntok_t *tk,int nt,int object,const char *name) {
    if(object<0||object>=nt||tk[object].type!=JSMN_OBJECT) return false;
    int index=object+1;
    for(int pair=0;pair<tk[object].size&&index+1<nt;pair++) {
        if(tk[index].type==JSMN_STRING&&equal(js,&tk[index],name)) return true;
        int value=index+1; index=value+1;
        while(index<nt&&tk[index].start<tk[value].end) index++;
    }
    return false;
}
static bool hex32(const char *value) { return instance_id(value); }
static unsigned art_cap(unsigned size) { return size==64?32768u:size==300?98304u:0u; }
/* one {image_id,small,default[,index|playback_generation]} reference; at least one size must exist */
static int art_ref(const char *js,const jsmntok_t *tk,int nt,int object,const char *extra,cat_art_ref *ref,uint64_t *value) {
    const char *names[4]={"image_id","small","default",extra}; int f[4];
    if(fields(js,tk,nt,object,names,extra?4:3,f)||text(js,&tk[f[0]],ref->image_id,sizeof ref->image_id)||!hex32(ref->image_id)
       ||boolean(js,&tk[f[1]],&ref->small)||boolean(js,&tk[f[2]],&ref->large)||!(ref->small||ref->large)) return -1;
    return extra?number64(js,&tk[f[3]],value):0;
}
/* state.art (artwork.rs Engine::manifest): epoch, at most the advertised page of rows in ascending index order that
 * name rows on this page, an optional context and an optional now bound to the current playback. */
static int art_manifest(const char *js,const jsmntok_t *tk,int nt,int object,cat_state *s) {
    static const char *const names[]={"epoch","rows","context","now"};
    int f[4]; cat_art *art=&s->art; memset(art,0,sizeof *art);
    if(!s->grant_present||fields(js,tk,nt,object,names,4,f)||number64(js,&tk[f[0]],&art->epoch)||!art->epoch
       ||tk[f[1]].type!=JSMN_ARRAY||tk[f[1]].size>CAT_PAGE_MAX) return -1;
    bool container=cat_library_is_container(&s->library);
    unsigned rows=container?s->library.entry_count:s->count; int last=-1;
    int prior=tk[f[1]].start+1, at=f[1]+1;
    for(int item=0;item<tk[f[1]].size;item++) {
        cat_art_ref ref; uint64_t index;
        if(at>=nt||!gap(js,prior,raw_start(&tk[at]),item?',':0)||art_ref(js,tk,nt,at,"index",&ref,&index)
           ||index>=rows||(int)index<=last) return -1;
        last=(int)index; art->rows[index]=ref; art->row[index]=true;
        prior=raw_end(&tk[at]); int end=tk[at].end; at++;
        while(at<nt&&tk[at].start<end) at++;
    }
    if(!gap(js,prior,tk[f[1]].end-1,0)) return -1;
    if(tk[f[2]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[2]],"null")) art->has_context=false;
    else if(art_ref(js,tk,nt,f[2],NULL,&art->context,NULL)) return -1; else art->has_context=true;
    if(tk[f[3]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[3]],"null")) art->has_now=false;
    else if(art_ref(js,tk,nt,f[3],"playback_generation",&art->now,&art->now_playback_generation)
            ||art->now_playback_generation!=s->playback.generation) return -1;
    else art->has_now=true;
    art->present=true; return 0;
}
static int base64_value(unsigned char ch) {
    return ch>='A'&&ch<='Z'?ch-'A':ch>='a'&&ch<='z'?ch-'a'+26:ch>='0'&&ch<='9'?ch-'0'+52:ch=='+'?62:ch=='/'?63:-1;
}
/* canonical standard base64 with padding (openssl encode_block): no whitespace, no escapes, zero pad bits */
static int base64_decode(const char *in,size_t n,unsigned char *out,size_t cap,size_t *length) {
    if(!n||n%4) return -1;
    size_t used=0;
    for(size_t i=0;i<n;i+=4) {
        bool final=i+4==n; int pad=final?(in[i+3]=='=')+(in[i+3]=='='&&in[i+2]=='='):0;
        int q[4];
        for(int k=0;k<4;k++) { q[k]=k>=4-pad?0:base64_value((unsigned char)in[i+k]); if(q[k]<0) return -1; }
        if((pad==1&&(q[2]&3))||(pad==2&&(q[1]&15))) return -1;
        unsigned char b[3]={(unsigned char)(q[0]<<2|q[1]>>4),(unsigned char)(q[1]<<4|q[2]>>2),(unsigned char)(q[2]<<6|q[3])};
        for(int k=0;k<3-pad;k++) { if(used>=cap) return -1; out[used++]=b[k]; }
    }
    *length=used; return 0;
}
/* {v,ok,accepted,error,art}: never account state. Errors are one closed enum with art null; a GET answers
 * pending or one ready chunk of exactly the bytes asked for; a CANCEL answers unavailable. */
static int art_reply(cat_client *c,const char *js,size_t length) {
    static const char *const roots[]={"v","ok","accepted","error","art"};
    static const char *const errors[]={"stale_instance","stale_catalog","stale_art","busy","art_unavailable","art_limit","invalid_request"};
    static const char *const pending[]={"state","request_id"};
    static const char *const ready[]={"state","request_id","image_id","size","total_bytes","offset","data_b64","eof"};
    static const char *const unavailable[]={"state"};
    jsmn_parser parser; jsmntok_t tk[40]; int root[5],f[8]; uint32_t version; bool ok,accepted; char error[48],state[12];
    cat_art_reply *r=&c->art_reply; memset(r,0,sizeof *r);
    if(!length||length>=sizeof c->response) return -1;
    jsmn_init(&parser); int nt=jsmn_parse(&parser,js,length,tk,40);
    if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)
       ||number(js,&tk[root[0]],&version)||(version!=7&&version!=8)||boolean(js,&tk[root[1]],&ok)||boolean(js,&tk[root[2]],&accepted)||accepted
       ||optional_error(js,&tk[root[3]],error,sizeof error)||ok!=(error[0]==0)) return -1;
    if(!ok) {
        if(tk[root[4]].type!=JSMN_PRIMITIVE||!equal(js,&tk[root[4]],"null")||!member(error,errors,sizeof errors/sizeof errors[0])) return -1;
        c->ok=c->accepted=false;snprintf(c->error,sizeof c->error,"%s",error);return 0;
    }
    int object=root[4];
    if(object+2>=nt||tk[object].type!=JSMN_OBJECT||!has_key(js,tk,nt,object,"state")) return -1;
    int count=tk[object].size;
    const char *const *names=count==1?unavailable:count==2?pending:count==8?ready:NULL;
    if(!names||fields(js,tk,nt,object,names,count,f)||text(js,&tk[f[0]],state,sizeof state)) return -1;
    uint64_t want=c->art_request.request_id;
    if(c->command==CAT_ART_CANCEL) {
        if(count!=1||strcmp(state,"unavailable")) return -1;
        r->phase=CAT_ART_UNAVAILABLE;
    } else if(count==2) {
        if(strcmp(state,"pending")||number64(js,&tk[f[1]],&r->request_id)||!r->request_id||(want&&r->request_id!=want)) return -1;
        r->phase=CAT_ART_PENDING;
    } else if(count==8) {
        char id[33]; uint32_t size,total,offset; bool eof; size_t got=0;
        const jsmntok_t *data=&tk[f[6]];
        if(strcmp(state,"ready")||number64(js,&tk[f[1]],&r->request_id)||!r->request_id||(want&&r->request_id!=want)
           ||text(js,&tk[f[2]],id,sizeof id)||strcmp(id,c->art_request.image_id)
           ||number(js,&tk[f[3]],&size)||size!=c->art_request.size||number(js,&tk[f[4]],&total)||!total||total>art_cap(size)
           ||number(js,&tk[f[5]],&offset)||offset!=c->art_request.offset||offset>=total||boolean(js,&tk[f[7]],&eof)
           ||data->type!=JSMN_STRING||data->end-data->start>4096
           ||base64_decode(js+data->start,(size_t)(data->end-data->start),r->data,sizeof r->data,&got)) return -1;
        uint32_t expect=total-offset<CAT_ART_CHUNK?total-offset:CAT_ART_CHUNK;
        if(got!=expect||eof!=(offset+expect==total)) return -1;
        r->phase=CAT_ART_READY;r->total=total;r->offset=offset;r->length=expect;r->eof=eof;
    } else return -1;
    c->ok=true;c->accepted=false;c->error[0]=0;return 0;
}
/* queue_status: exactly {v,ok,accepted,error,queue}, never accepted. The view is the 12 legacy fields plus optional v8 settings and skipped fields, for
 * the pinned INFO instance only. kind "none" carries zero epoch/generation, false flags and a null current. */
static int queue_reply(cat_client *c,const char *js,size_t length) {
    static const char *const roots[]={"v","ok","accepted","error","queue"};
    const char *names[]={"schema","enabled","instance_id","epoch","kind","generation","pending","auto_enabled","can_next","can_previous","error","current","saved","shuffle","repeat","skipped"};
    static const char *const kinds[]={"none","playlist","album","liked","radio"};
    static const char *const errors[]={"queue_unavailable","radio_unavailable","playback_failed","queue_limit","save_forbidden","save_unconfirmed","save_unavailable","track_unavailable"};
    static const char *const current[]={"title","artist","duration_ms"};
    jsmn_parser parser; jsmntok_t tk[64]; int root[5],f[16],k[3]; uint32_t version,schema; bool ok,accepted; char error[48];
    cat_queue q; memset(&q,0,sizeof q);
    if(!length||length>=sizeof c->response) return -1;
    jsmn_init(&parser); int nt=jsmn_parse(&parser,js,length,tk,64);
    if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)
       ||number(js,&tk[root[0]],&version)||(version!=7&&version!=8)||boolean(js,&tk[root[1]],&ok)||boolean(js,&tk[root[2]],&accepted)||accepted
       ||optional_error(js,&tk[root[3]],error,sizeof error)||ok!=(error[0]==0)) return -1;
    if(!ok) {
        if(tk[root[4]].type!=JSMN_PRIMITIVE||!equal(js,&tk[root[4]],"null")) return -1;
        c->ok=c->accepted=false;snprintf(c->error,sizeof c->error,"%s",error);return 0;   /* the last good view is kept */
    }
    bool settings=has_key(js,tk,nt,root[4],"saved")||has_key(js,tk,nt,root[4],"shuffle")||has_key(js,tk,nt,root[4],"repeat");
    if((c->shuffle_capable||c->repeat_capable||c->save_capable)&&!settings) return -1;
    bool skipped=has_key(js,tk,nt,root[4],"skipped");
    int count=settings?15:12;
    if(skipped) names[count++]="skipped";
    if(fields(js,tk,nt,root[4],names,count,f)||number(js,&tk[f[0]],&schema)||schema!=1||boolean(js,&tk[f[1]],&q.enabled)
       ||text(js,&tk[f[2]],q.instance,sizeof q.instance)||!instance_id(q.instance)||!c->native_pinned||strcmp(q.instance,c->native_instance)
       ||number64(js,&tk[f[3]],&q.epoch)||text(js,&tk[f[4]],q.kind,sizeof q.kind)||!member(q.kind,kinds,5)
       ||number64(js,&tk[f[5]],&q.generation)||boolean(js,&tk[f[6]],&q.pending)||boolean(js,&tk[f[7]],&q.auto_enabled)
       ||boolean(js,&tk[f[8]],&q.can_next)||boolean(js,&tk[f[9]],&q.can_previous)) return -1;
    if(tk[f[10]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[10]],"null")) q.error[0]=0;
    else if(text(js,&tk[f[10]],q.error,sizeof q.error)||!member(q.error,errors,sizeof errors/sizeof errors[0])) return -1;
    if(tk[f[11]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[11]],"null")) q.has_current=false;
    else {
        if(fields(js,tk,nt,f[11],current,3,k)||text(js,&tk[k[0]],q.title,sizeof q.title)||text(js,&tk[k[1]],q.artist,sizeof q.artist)) return -1;
        if(tk[k[2]].type==JSMN_PRIMITIVE&&equal(js,&tk[k[2]],"null")) q.has_duration=false;
        else if(number64(js,&tk[k[2]],&q.duration_ms)||!q.duration_ms||q.duration_ms>86400000) return -1; else q.has_duration=true;
        q.has_current=true;
    }
    if(settings) {
        char repeat[9];
        if(boolean(js,&tk[f[13]],&q.shuffle)||text(js,&tk[f[14]],repeat,sizeof repeat)) return -1;
        if(!strcmp(repeat,"off")) q.repeat=CAT_REPEAT_OFF;
        else if(!strcmp(repeat,"context")) q.repeat=CAT_REPEAT_CONTEXT;
        else if(!strcmp(repeat,"track")) q.repeat=CAT_REPEAT_TRACK; else return -1;
        if(tk[f[12]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[12]],"null")) q.has_saved=false;
        else if(boolean(js,&tk[f[12]],&q.saved)) return -1; else q.has_saved=true;
        if((!q.has_current&&q.has_saved)||(!q.enabled&&(q.shuffle||q.repeat!=CAT_REPEAT_OFF))) return -1;
    }
    if(skipped&&number(js,&tk[f[count-1]],&q.skipped)) return -1;
    if(!strcmp(q.kind,"none")&&(q.skipped||q.epoch||q.generation||q.pending||q.auto_enabled||q.can_next||q.can_previous||q.has_current||q.has_saved||q.shuffle||q.repeat!=CAT_REPEAT_OFF)) return -1;
    q.present=true;c->queue=q;c->ok=true;c->accepted=false;c->error[0]=0;return 0;
}
static int lyrics_reply(cat_client *c,const char *js,size_t length) {
    static const char *const roots[]={"v","ok","accepted","error","lyrics"};
    static const char *const names[]={"instance_id","generation","state","sync","offset","total","has_more","lines","provider","colors","rtl"};
    static const char *const phases[]={"loading","available","unavailable","forbidden","error"};
    static const char *const line_fields[]={"start_ms","text"};
    static const char *const colors[]={"background","text","highlight"};
    jsmn_parser parser; jsmntok_t tk[400]; int root[5],f[11],k[3]; uint32_t version; bool ok,accepted; char error[48],phase[16],sync[8];
    cat_lyrics q={0};
    if(!length||length>=sizeof c->response) return -1;
    jsmn_init(&parser); int nt=jsmn_parse(&parser,js,length,tk,400);
    if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)
       ||number(js,&tk[root[0]],&version)||version!=8||boolean(js,&tk[root[1]],&ok)||boolean(js,&tk[root[2]],&accepted)||accepted
       ||optional_error(js,&tk[root[3]],error,sizeof error)||ok!=(error[0]==0)) return -1;
    if(!ok) {
        if(tk[root[4]].type!=JSMN_PRIMITIVE||!equal(js,&tk[root[4]],"null")) return -1;
        memset(&c->lyrics,0,sizeof c->lyrics);c->ok=c->accepted=false;snprintf(c->error,sizeof c->error,"%s",error);return 0;
    }
    if(!c->lyrics_capable||!c->native_pinned||fields(js,tk,nt,root[4],names,11,f)
       ||text(js,&tk[f[0]],q.instance,sizeof q.instance)||strcmp(q.instance,c->native_instance)
       ||number64(js,&tk[f[1]],&q.generation)||!q.generation||q.generation!=c->lyrics_generation
       ||text(js,&tk[f[2]],phase,sizeof phase)||!member(phase,phases,5)
       ||text(js,&tk[f[3]],sync,sizeof sync)||(strcmp(sync,"line")&&strcmp(sync,"none"))
       ||number(js,&tk[f[4]],&q.offset)||q.offset!=c->lyrics_offset||q.offset>512
       ||number(js,&tk[f[5]],&q.total)||q.total>512||boolean(js,&tk[f[6]],&q.has_more)
       ||text(js,&tk[f[8]],q.provider,sizeof q.provider)||boolean(js,&tk[f[10]],&q.rtl)) return -1;
    for(int i=0;i<5;i++) if(!strcmp(phase,phases[i])) q.phase=(cat_lyrics_phase)i;
    q.synced=!strcmp(sync,"line");
    int array=f[7];if(tk[array].type!=JSMN_ARRAY||tk[array].size>CAT_LYRICS_LINES) return -1;
    int at=array+1;uint64_t previous=0;
    q.count=(uint32_t)tk[array].size;
    for(unsigned i=0;i<q.count;i++) {
        if(fields(js,tk,nt,at,line_fields,2,k)||text(js,&tk[k[1]],q.lines[i].text,sizeof q.lines[i].text)) return -1;
        if(q.synced) {if(number64(js,&tk[k[0]],&q.lines[i].start_ms)||q.lines[i].start_ms>86400000||(i&&q.lines[i].start_ms<previous)) return -1;
            q.lines[i].has_start=true;previous=q.lines[i].start_ms;
        } else if(tk[k[0]].type!=JSMN_PRIMITIVE||!equal(js,&tk[k[0]],"null")) return -1;
        int end=tk[at].end;at++;while(at<nt&&tk[at].start<end) at++;
    }
    if(tk[f[9]].type==JSMN_PRIMITIVE&&equal(js,&tk[f[9]],"null")) q.has_colors=false;
    else {
        if(fields(js,tk,nt,f[9],colors,3,k)||number(js,&tk[k[0]],&q.background)||q.background>0xffffff
           ||number(js,&tk[k[1]],&q.text)||q.text>0xffffff||number(js,&tk[k[2]],&q.highlight)||q.highlight>0xffffff) return -1;
        q.has_colors=true;
    }
    uint32_t remaining=q.offset<q.total?q.total-q.offset:0,expected=remaining<CAT_LYRICS_LINES?remaining:CAT_LYRICS_LINES;
    if(q.count!=expected||q.has_more!=(q.offset+q.count<q.total)) return -1;
    if(q.phase!=CAT_LYRICS_AVAILABLE&&(q.total||q.count||q.synced||q.provider[0]||q.has_colors||q.rtl)) return -1;
    if(q.phase==CAT_LYRICS_AVAILABLE&&!q.total) return -1;
    q.present=true;c->lyrics=q;c->ok=true;c->accepted=false;c->error[0]=0;return 0;
}
int cat_parse(cat_client *c,const char *js,size_t length) {
    if(c->command==CAT_INFO) {
        static const char *const roots[]={"v","ok","accepted","error","info"};
        /* legacy native: exactly four fields; a capable native adds "capabilities" with "art":1 and/or "queue":1 */
        /* uptime_ms (v8.8 process_uptime) only in the reply to a "detail":1 INFO, beside the capabilities */
        static const char *const names[]={"client_id","pairing_url","backend","instance_id","capabilities","uptime_ms"};
        /* auth_recovery (v8.7) and the v8.8 diagnostics are listed only by a v8 INFO; any other key is still refused */
        static const char *const capability_names[]={"art","queue","page","position","save","shuffle","repeat","seek","search_categories","recent","lyrics","wifi_resume","filter","recovery_retry","auth_recovery",
            "status_detail","recovery_reason","reconnecting_reason","playback_failure","process_uptime"};
        enum { CAPABILITIES=sizeof capability_names/sizeof *capability_names, PROCESS_UPTIME=19 };
        jsmn_parser parser; jsmntok_t tk[96]; int root[5],values[6],cap[CAPABILITIES]; uint32_t levels[CAPABILITIES]={0};
        if(!length||length>=sizeof c->response) return -1;
        jsmn_init(&parser); int nt=jsmn_parse(&parser,js,length,tk,96);
        if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)) return -1;
        bool uptime=c->info_detail&&has_key(js,tk,nt,root[4],"uptime_ms");
        int info_fields=uptime?6:root[4]<nt&&tk[root[4]].type==JSMN_OBJECT&&tk[root[4]].size==5?5:4;
        if(fields(js,tk,nt,root[4],names,info_fields,values)) return -1;
        if(info_fields>=5) {
            int object=values[4],count=object<nt&&tk[object].type==JSMN_OBJECT?tk[object].size:0;
            const char *wanted[CAPABILITIES];int which[CAPABILITIES],n=0;
            for(int i=0;i<CAPABILITIES;i++) if(has_key(js,tk,nt,object,capability_names[i])) {wanted[n]=capability_names[i];which[n++]=i;}
            if(count<1||count!=n||fields(js,tk,nt,object,wanted,n,cap)) return -1;
            for(int i=0;i<n;i++) {
                uint32_t level;
                if(number(js,&tk[cap[i]],&level)||(which[i]==2?(level<1||level>CAT_PAGE_MAX):level!=1)) return -1;
                levels[which[i]]=level;
            }
        }
        uint32_t version; bool ok,accepted; char error[48],url[257],backend[17],id[33],instance[33];
        if(number(js,&tk[root[0]],&version)||(version!=7&&version!=8)||boolean(js,&tk[root[1]],&ok)||!ok
            ||boolean(js,&tk[root[2]],&accepted)||accepted||optional_error(js,&tk[root[3]],error,sizeof error)||error[0]
            ||text(js,&tk[values[0]],id,sizeof id)||strcmp(id,"65b708073fc0480ea92a077233ca87bd")
            ||text(js,&tk[values[1]],url,sizeof url)||strcmp(url,"https://accounts.spotify.com/pair")
            ||text(js,&tk[values[2]],backend,sizeof backend)||strcmp(backend,"native")
            ||text(js,&tk[values[3]],instance,sizeof instance)||!instance_id(instance)) return -1;
        uint64_t uptime_ms=0;
        if(uptime&&(!levels[PROCESS_UPTIME]||number64(js,&tk[values[5]],&uptime_ms))) return -1;
        snprintf(c->native_client_id,sizeof c->native_client_id,"%s",id);
        snprintf(c->native_instance,sizeof c->native_instance,"%s",instance);cat_clear_pairing(c);
        c->native_inode=c->observed_inode;c->native_device=c->observed_device;
        c->native_pinned=true;c->art_capable=levels[0];c->queue_capable=levels[1];
        c->page_size=levels[2]?levels[2]:CAT_LEGACY_PAGE;c->position_capable=levels[3];
        c->save_capable=levels[4];c->shuffle_capable=levels[5];c->repeat_capable=levels[6];c->seek_capable=levels[7];c->search_categories_capable=levels[8];c->recent_capable=levels[9];c->lyrics_capable=levels[10];c->wifi_resume_capable=levels[11];c->filter_capable=levels[12];c->recovery_retry_capable=levels[13];c->auth_recovery_capable=levels[14];
        c->status_detail_capable=levels[15];c->recovery_reason_capable=levels[16];c->reconnecting_reason_capable=levels[17];c->playback_failure_capable=levels[18];c->process_uptime_capable=levels[PROCESS_UPTIME];
        c->has_uptime=uptime;c->uptime_ms=uptime_ms;
        memset(&c->lyrics,0,sizeof c->lyrics);memset(&c->queue,0,sizeof c->queue);
        c->ok=true;c->accepted=false;c->error[0]=0;return 0;
    }
    if(c->command==CAT_PAIRING) {
        scrub(&c->pairing,sizeof c->pairing);
        static const char *const roots[]={"v","ok","accepted","error","pairing"};
        static const char *const names[]={"instance_id","authorization_id","verification_uri","user_code","remaining_ms"};
        jsmn_parser parser;jsmntok_t tk[40];int root[5],v[5];uint32_t version;bool ok,accepted;char error[48];cat_pairing pairing={0};
        if(!length||length>=sizeof c->response) return -1;
        jsmn_init(&parser);int nt=jsmn_parse(&parser,js,length,tk,40);
        if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)
           ||number(js,&tk[root[0]],&version)||(version!=7&&version!=8)||boolean(js,&tk[root[1]],&ok)
           ||boolean(js,&tk[root[2]],&accepted)||accepted||optional_error(js,&tk[root[3]],error,sizeof error)||ok!=(error[0]==0)) return -1;
        if(!ok) {
            if(tk[root[4]].type!=JSMN_PRIMITIVE||!equal(js,&tk[root[4]],"null")) return -1;
            cat_clear_pairing(c);c->ok=false;c->accepted=false;snprintf(c->error,sizeof c->error,"%s",error);return 0;
        }
        if(fields(js,tk,nt,root[4],names,5,v)||text(js,&tk[v[0]],pairing.instance,sizeof pairing.instance)
           ||!instance_id(pairing.instance)||strcmp(pairing.instance,c->native_instance)||strcmp(pairing.instance,c->expected_instance)
           ||number64(js,&tk[v[1]],&pairing.authorization_id)||!pairing.authorization_id||pairing.authorization_id!=c->expected_authorization
           ||text(js,&tk[v[2]],pairing.verification_uri,sizeof pairing.verification_uri)||!pair_url(pairing.verification_uri)
           ||text(js,&tk[v[3]],pairing.user_code,sizeof pairing.user_code)||!code_text(pairing.user_code)
           ||number(js,&tk[v[4]],&pairing.remaining_ms)||!pairing.remaining_ms||pairing.remaining_ms>240000) { scrub(&pairing,sizeof pairing);return -1; }
        pairing.valid=true;c->pairing=pairing;scrub(&pairing,sizeof pairing);c->ok=true;c->accepted=false;c->error[0]=0;return 0;
    }
    if(c->command==CAT_SERVICE_STATUS||c->command==CAT_SERVICE_LOGOUT) return -1;
    if(c->command==CAT_ART_GET||c->command==CAT_ART_CANCEL) return art_reply(c,js,length);
    if(c->command==CAT_QUEUE_STATUS) return queue_reply(c,js,length);
    if(c->command==CAT_LYRICS) return lyrics_reply(c,js,length);
    static const char *const roots[]={"v","ok","accepted","error","state"};
    /* "library" is optional (native serializes it only while the library browser holds a view); "art" is
     * optional and only from a native that advertised it (enrollment.rs reply(): grant and session only) */
    static const char *const base[14]={"phase","busy","generation","query","offset","tracks","has_more","error","load_queued","grant_present","authorization","paging_qualified","playback","native_next_link_body_validated"};
    static const char *const auth_fields[]={"id","phase","phone_url","remaining_ms","cancelable","step"};
    static const char *const tracks[]={"uri","title","artist"};
    jsmn_parser parser; jsmntok_t tk[640]; int root[5], v[20], a[6];
    if(!length||length>=sizeof c->response) return -1;
    jsmn_init(&parser); int nt=jsmn_parse(&parser,js,length,tk,640);
    if(nt<1||!gap(js,0,tk[0].start,0)||!gap(js,tk[0].end,(int)length,0)||fields(js,tk,nt,0,roots,5,root)) return -1;
    const char *states[20]; int state_fields=14, library_at=-1, art_at=-1, reconnect_at=-1, recovery_at=-1, reason_at=-1;
    memcpy(states,base,sizeof base);
    if(has_key(js,tk,nt,root[4],"library")) { library_at=state_fields;states[state_fields++]="library"; }
    if(has_key(js,tk,nt,root[4],"art")) { art_at=state_fields;states[state_fields++]="art"; }
    if(has_key(js,tk,nt,root[4],"reconnecting")) { reconnect_at=state_fields;states[state_fields++]="reconnecting"; }
    if(has_key(js,tk,nt,root[4],"recovery")) { recovery_at=state_fields;states[state_fields++]="recovery"; }
    if(has_key(js,tk,nt,root[4],"reconnecting_reason")) { reason_at=state_fields;states[state_fields++]="reconnecting_reason"; }
    if(fields(js,tk,nt,root[4],states,state_fields,v)||fields(js,tk,nt,v[10],auth_fields,6,a)) return -1;
    uint32_t version; bool ok,accepted; char error[48]; cat_state s={0};
    if(number(js,&tk[root[0]],&version)||(version!=7&&version!=8)||boolean(js,&tk[root[1]],&ok)||boolean(js,&tk[root[2]],&accepted)
       ||optional_error(js,&tk[root[3]],error,sizeof error)||ok!=(error[0]==0)||(accepted&&!ok)||(c->command==CAT_STATUS&&accepted)) return -1;
    if(text(js,&tk[v[0]],s.phase,sizeof s.phase)||boolean(js,&tk[v[1]],&s.busy)||number64(js,&tk[v[2]],&s.generation)
       ||text(js,&tk[v[3]],s.query,sizeof s.query)||number(js,&tk[v[4]],&s.offset)
       ||boolean(js,&tk[v[6]],&s.has_more)||optional_error(js,&tk[v[7]],s.error,sizeof s.error)||boolean(js,&tk[v[8]],&s.load_queued)
       ||boolean(js,&tk[v[9]],&s.grant_present)||number64(js,&tk[a[0]],&s.authorization.id)
       ||text(js,&tk[a[1]],s.authorization.phase,sizeof s.authorization.phase)
       ||text(js,&tk[a[2]],s.authorization.phone_url,sizeof s.authorization.phone_url)
       ||number(js,&tk[a[3]],&s.authorization.remaining_ms)||s.authorization.remaining_ms>600000
       ||boolean(js,&tk[a[4]],&s.authorization.cancelable)
       ||text(js,&tk[a[5]],s.authorization.step,sizeof s.authorization.step)
       ||boolean(js,&tk[v[11]],&s.paging_qualified)
       ||boolean(js,&tk[v[13]],&s.native_next_link_body_validated)||!c->page_size||c->page_size>CAT_PAGE_MAX||s.offset%c->page_size) return -1;
    if(reconnect_at>=0&&(!c->wifi_resume_capable||boolean(js,&tk[v[reconnect_at]],&s.reconnecting))) return -1;
    /* v8.8: the diagnostic fields appear only in the reply to a STATUS that opted in ("detail":1), each only from a native
     * that listed it, and only where native puts it. Without the opt-in every one of them is refused, as before. */
    static const char *const reasons[]={"no_network","clock","dns","unreachable","rate_limited","server_error","session_lost","unknown"};
    bool detail=c->command==CAT_STATUS&&c->status_detail;
    if(reason_at>=0&&(!detail||!c->reconnecting_reason_capable||!s.reconnecting
       ||text(js,&tk[v[reason_at]],s.reconnecting_reason,sizeof s.reconnecting_reason)||!member(s.reconnecting_reason,reasons,8))) return -1;
    if(recovery_at>=0) {
        /* the v8.6 hint, or with the opt-in the diagnostic one: reason and attempts, and retry_after_ms exactly for rate_limited */
        static const char *const recovery_fields[]={"waiting_for_network","retry_in_ms","reason","attempts","retry_after_ms"}; int r[5];
        int hint=v[recovery_at];
        bool after=has_key(js,tk,nt,hint,"retry_after_ms"), reasoned=after||has_key(js,tk,nt,hint,"reason")||has_key(js,tk,nt,hint,"attempts");
        if(!c->recovery_retry_capable||fields(js,tk,nt,hint,recovery_fields,reasoned?(after?5:4):2,r)
           ||boolean(js,&tk[r[0]],&s.recovery.waiting_for_network)||number(js,&tk[r[1]],&s.recovery.retry_in_ms)||s.recovery.retry_in_ms>60000) return -1;
        if(reasoned) {
            if(!detail||!c->recovery_reason_capable||text(js,&tk[r[2]],s.recovery.reason,sizeof s.recovery.reason)||!member(s.recovery.reason,reasons,8)
               ||number(js,&tk[r[3]],&s.recovery.attempts)||after!=!strcmp(s.recovery.reason,"rate_limited")) return -1;
            if(after&&(number(js,&tk[r[4]],&s.recovery.retry_after_ms)||s.recovery.retry_after_ms>60000)) return -1;
            s.recovery.has_attempts=true;s.recovery.has_retry_after=after;
        }
        s.recovery.present=true;
    }
    const char *playback_fields[12]={"phase","generation","pcm_samples","pcm_nonzero","sink_running","failed","control_pending","join_complete","load_pending","position_ms","duration_ms"};
    static const char *const playback_phases[]={"idle","loading","playing","paused","stopped","ended","failed","closed"};
    static const char *const failures[]={"helper","decoder","sink","network","unavailable","unknown"};
    int p[12];cat_playback *play=&s.playback;
    bool position=has_key(js,tk,nt,v[12],"position_ms")||has_key(js,tk,nt,v[12],"duration_ms");
    if(c->position_capable&&!position) return -1;
    /* v8.8 playback.failure: after the position fields (or the nine legacy ones), only with the opt-in and a failure */
    int playback_count=position?11:9, failure_at=-1;
    if(has_key(js,tk,nt,v[12],"failure")) { failure_at=playback_count;playback_fields[playback_count++]="failure"; }
    if(fields(js,tk,nt,v[12],playback_fields,playback_count,p)
       ||text(js,&tk[p[0]],play->phase,sizeof play->phase)
       ||!member(play->phase,playback_phases,sizeof playback_phases/sizeof playback_phases[0])
       ||number64(js,&tk[p[1]],&play->generation)||number64(js,&tk[p[2]],&play->pcm_samples)
       ||number64(js,&tk[p[3]],&play->pcm_nonzero)||play->pcm_nonzero>play->pcm_samples
       ||boolean(js,&tk[p[4]],&play->sink_running)||boolean(js,&tk[p[5]],&play->failed)
       ||boolean(js,&tk[p[6]],&play->control_pending)||boolean(js,&tk[p[7]],&play->join_complete)||boolean(js,&tk[p[8]],&play->load_pending)) return -1;
    if(position) {
        if(number64(js,&tk[p[9]],&play->position_ms)) return -1;
        play->has_position=true;
        if(tk[p[10]].type==JSMN_PRIMITIVE&&equal(js,&tk[p[10]],"null")) play->has_duration=false;
        else if(number64(js,&tk[p[10]],&play->duration_ms)||!play->duration_ms||play->duration_ms>86400000) return -1;
        else play->has_duration=true;
        if((play->has_duration&&play->position_ms>play->duration_ms)||(!play->generation&&(play->position_ms||play->has_duration))) return -1;
    }
    if(failure_at>=0&&(!detail||!c->playback_failure_capable||!play->failed
       ||text(js,&tk[p[failure_at]],play->failure,sizeof play->failure)||!member(play->failure,failures,6))) return -1;
    static const char *const auth_phases[]={"idle","requesting_code","awaiting_user","authenticating","saving","complete","canceled","expired","denied","error","save_unconfirmed"};
    if(strcmp(s.authorization.step,"playback")||!member(s.authorization.phase,auth_phases,sizeof auth_phases/sizeof auth_phases[0])) return -1;
    bool awaiting=!strcmp(s.authorization.phase,"awaiting_user");
    if(awaiting) {
        if(!s.authorization.id||s.authorization.remaining_ms>240000) return -1;
        if(s.authorization.cancelable) { if(!pair_url(s.authorization.phone_url)) return -1; }
        else if(s.authorization.phone_url[0]||s.authorization.remaining_ms) return -1;
    } else if(s.authorization.phone_url[0]||s.authorization.remaining_ms) return -1;
    if(s.authorization.cancelable&&(!s.authorization.id||
        (strcmp(s.authorization.phase,"requesting_code")&&strcmp(s.authorization.phase,"awaiting_user")&&strcmp(s.authorization.phase,"authenticating")))) return -1;
    /* v8.7: a refused saved sign-in leaves native up, signed out, idle, without a grant. Only a STATUS that opted in
     * ("auth_reason":1) sees the reason in error there (or logout_failed when erasing it failed), possibly with the attempt
     * phase "error" and no attempt (id 0); every other reply shows a plain signed-out state. */
    static const char *const refusals[]={"credentials_refused","premium_required","client_banned","authentication_failed","logout_failed"};
    bool opted=c->command==CAT_STATUS&&c->status_auth_reason;
    bool refused=opted&&!strcmp(s.phase,"signed_out")&&member(s.error,refusals,sizeof refusals/sizeof refusals[0]);
    if(!s.authorization.id&&strcmp(s.authorization.phase,"idle")&&strcmp(s.authorization.phase,"complete")
       &&!(refused&&!strcmp(s.authorization.phase,"error"))) return -1;
    static const char *const phases[]={"idle","searching","library_loading","loading","signing_out","ready","load_queued","signed_out","error","signed_in","restoring","recovering","playback_complete","requesting_code","awaiting_user","authenticating","saving","canceled","expired","denied","save_unconfirmed"};
    bool phase=member(s.phase,phases,sizeof phases/sizeof phases[0]);
    if(!phase||tk[v[5]].type!=JSMN_ARRAY||tk[v[5]].size>(int)c->page_size) return -1;
    int previous=tk[v[5]].start+1, index=v[5]+1;
    for(int item=0;item<tk[v[5]].size;item++) {
        int values[3];
        if(index>=nt||!gap(js,previous,raw_start(&tk[index]),item?',':0)||fields(js,tk,nt,index,tracks,3,values)) return -1;
        cat_track *t=&s.tracks[s.count++];
        if(text(js,&tk[values[0]],t->uri,sizeof t->uri)||!track_uri(t->uri)
           ||text(js,&tk[values[1]],t->title,sizeof t->title)||text(js,&tk[values[2]],t->artist,sizeof t->artist)) return -1;
        previous=raw_end(&tk[index]); int end=tk[index].end; index++;
        while(index<nt&&tk[index].start<end) index++;
    }
    if(!gap(js,previous,tk[v[5]].end-1,0)) return -1;
    cat_library *lib=&s.library;
    if(library_at>=0) {
        /* v8.5 adds "filter_root", present exactly when the view is "filter" (and only from a native that advertised it) */
        static const char *const library_fields[]={"view","title","entries","can_previous","can_back","scanning","filter_root"};
        static const char *const views[]={"playlists","albums","playlist","album","search","tracks","artists","artist","recent","track","filter"};
        static const char *const filter_roots[]={"liked","albums","playlists"};
        static const char *const entry_fields[]={"title","artist","kind"};
        int l[7];
        bool filter_field=has_key(js,tk,nt,v[library_at],"filter_root");
        if(fields(js,tk,nt,v[library_at],library_fields,filter_field?7:6,l)||text(js,&tk[l[0]],lib->view,sizeof lib->view)
           ||!member(lib->view,views,11)||text(js,&tk[l[1]],lib->title,sizeof lib->title)
           ||boolean(js,&tk[l[3]],&lib->can_previous)||boolean(js,&tk[l[4]],&lib->can_back)||boolean(js,&tk[l[5]],&lib->scanning)
           ||tk[l[2]].type!=JSMN_ARRAY||tk[l[2]].size>(int)c->page_size) return -1;
        bool filter=!strcmp(lib->view,"filter");
        if(filter!=filter_field||(filter&&(!c->filter_capable||text(js,&tk[l[6]],lib->filter_root,sizeof lib->filter_root)
           ||!member(lib->filter_root,filter_roots,3)))) return -1;
        lib->present=true;
        bool container=cat_library_is_container(lib);
        const char *kind=filter?(!strcmp(lib->filter_root,"albums")?"album":"playlist")
            :!strcmp(lib->view,"albums")?"album":!strcmp(lib->view,"artists")?"artist":!strcmp(lib->view,"recent")?"track":"playlist";
        int prior=tk[l[2]].start+1, at=l[2]+1;
        for(int item=0;item<tk[l[2]].size;item++) {
            int e[3];
            if(at>=nt||!gap(js,prior,raw_start(&tk[at]),item?',':0)||fields(js,tk,nt,at,entry_fields,3,e)) return -1;
            cat_entry *entry=&lib->entries[lib->entry_count++];
            if(text(js,&tk[e[0]],entry->title,sizeof entry->title)||text(js,&tk[e[1]],entry->artist,sizeof entry->artist)
               ||text(js,&tk[e[2]],entry->kind,sizeof entry->kind)) return -1;
            if(!strcmp(lib->view,"search")) {
                static const char *const kinds[]={"tracks","artists","albums","playlists"};
                if(item>=4||strcmp(entry->kind,kinds[item])) return -1;
            } else if(!strcmp(lib->view,"artist")) {
                static const char *const kinds[]={"tracks","albums"};
                if(item>=2||strcmp(entry->kind,kinds[item])) return -1;
            } else if(strcmp(entry->kind,kind)) return -1;
            prior=raw_end(&tk[at]); int end=tk[at].end; at++;
            while(at<nt&&tk[at].start<end) at++;
        }
        if(!gap(js,prior,tk[l[2]].end-1,0)) return -1;
        /* Roots carry entries only, contexts tracks only; an empty scanning window still has more.
         * The library never uses search/collection paging, and Search/Liked/Logout drop it. */
        if((container?s.count!=0:lib->entry_count!=0)||(lib->scanning&&(!s.has_more||(container?lib->entry_count:s.count)))
           ||s.paging_qualified||s.native_next_link_body_validated||s.query[0]||!s.grant_present) return -1;
        lib->present=true;
    }
    /* Library actions keep the last good window while loading or after a fixed library error
     * (enrollment.rs admission and Err(Job::Library)), so those shapes may carry rows, offset and
     * more without search/collection paging. */
    bool library_loading=!strcmp(s.phase,"library_loading")&&s.busy&&s.grant_present&&!s.paging_qualified&&!s.error[0];
    bool library_error=!strcmp(s.error,"library_unavailable")||!strcmp(s.error,"library_changed")||!strcmp(s.error,"library_limit");
    bool retained=lib->present||library_loading||library_error;
    if(!s.paging_qualified&&!retained&&(s.has_more||s.offset)) return -1;
    /* A qualified window is published atomically. A queued selection retains
     * its window; catalog fetches cannot qualify it. More requires a full advertised window. */
    if(s.native_next_link_body_validated&&!s.paging_qualified) return -1;
    if(s.paging_qualified&&(!s.generation||!s.grant_present||(s.busy&&!s.load_queued)||s.error[0]
        ||(strcmp(s.phase,"ready")&&strcmp(s.phase,"load_queued")&&strcmp(s.phase,"playback_complete"))
        ||(s.has_more&&s.count!=c->page_size))) return -1;
    if((!strcmp(s.phase,"searching")||!strcmp(s.phase,"library_loading"))
        &&(!s.busy||!s.grant_present||s.paging_qualified||(!library_loading&&(s.count||s.has_more||s.offset)))) return -1;
    /* v6 playback owns load progress; catalog phase/query/rows stay independent. */
    if(s.load_queued&&(s.error[0]||!s.grant_present)) return -1;
    if(s.error[0]&&(s.busy||(!library_error&&(s.count||s.has_more))||(strcmp(s.phase,"error")&&strcmp(s.phase,"save_unconfirmed")&&!refused))) return -1;
    if(refused&&(s.grant_present||s.offset||s.load_queued||s.paging_qualified||lib->present||s.query[0])) return -1;
    if(!s.grant_present&&s.count) return -1;
    if(s.recovery.present&&(strcmp(s.phase,"recovering")||s.grant_present)) return -1;
    if(!strcmp(s.phase,"recovering")&&(s.grant_present||s.error[0]||s.count||s.has_more||s.load_queued||lib->present||strcmp(s.authorization.phase,"idle"))) return -1;
    if(art_at>=0&&(!c->art_capable||art_manifest(js,tk,nt,v[art_at],&s))) return -1;
    /* A reply that could not opt in (Authorize, Logout, any other command) shows the refused state as plain signed out:
     * while it is the same state (same catalog generation, still signed out and idle) the last opted-in reason stands,
     * so a refused tap does not flash the plain sign-in screen until the next STATUS. */
    if(!opted&&!s.error[0]&&!strcmp(s.phase,"signed_out")&&!s.grant_present&&!s.busy&&s.generation==c->state.generation
       &&!strcmp(c->state.phase,"signed_out")&&member(c->state.error,refusals,sizeof refusals/sizeof refusals[0]))
        snprintf(s.error,sizeof s.error,"%s",c->state.error);
    /* the same for the v8.8 diagnostics: a reply that did not opt in (a mutation, Try again's recovery_retry) keeps the
     * last opted-in cause while it describes the same thing, so the screen does not flash a vaguer one until the next
     * STATUS: the same recovery (catalog generation, still recovering), the same restore, the same failed playback. Any
     * STATUS, opted in or not, is the truth. */
    if(c->command!=CAT_STATUS) {
        const cat_state *o=&c->state;
        if(s.recovery.present&&o->recovery.present&&o->recovery.reason[0]&&s.generation==o->generation&&!strcmp(s.phase,o->phase)) {
            snprintf(s.recovery.reason,sizeof s.recovery.reason,"%s",o->recovery.reason);
            s.recovery.has_attempts=o->recovery.has_attempts;s.recovery.attempts=o->recovery.attempts;
            s.recovery.has_retry_after=o->recovery.has_retry_after;s.recovery.retry_after_ms=o->recovery.retry_after_ms;
        }
        if(s.reconnecting&&o->reconnecting&&o->reconnecting_reason[0]&&s.playback.generation==o->playback.generation)
            snprintf(s.reconnecting_reason,sizeof s.reconnecting_reason,"%s",o->reconnecting_reason);
        if(s.playback.failed&&o->playback.failed&&o->playback.failure[0]&&s.playback.generation==o->playback.generation)
            snprintf(s.playback.failure,sizeof s.playback.failure,"%s",o->playback.failure);
    }
    if(!awaiting) cat_clear_pairing(c);
    if(c->lyrics.present&&(!s.grant_present||s.playback.generation!=c->lyrics.generation)) memset(&c->lyrics,0,sizeof c->lyrics);
    c->state=s; c->ok=ok; c->accepted=accepted; snprintf(c->error,sizeof c->error,"%s",error); return 0;
}
static int peer(int fd) {
#ifdef __linux__
    struct ucred cred; socklen_t length=sizeof cred;
    return getsockopt(fd,SOL_SOCKET,SO_PEERCRED,&cred,&length)||length!=sizeof cred||cred.uid!=geteuid() ? -1 : 0;
#else
    uid_t uid; gid_t gid; return getpeereid(fd,&uid,&gid)||uid!=geteuid() ? -1 : 0;
#endif
}
static int query_json(const char *query,char *out,size_t cap) {
    if(!query||!query[0]||strnlen(query,97)>96) return -1;
    size_t length=strlen(query), used=0; bool nonblank=false;
    char checked[97]; jsmntok_t token={.type=JSMN_STRING,.start=0,.end=(int)length};
    /* Escape before validating so a literal backslash is not mistaken for JSON. */
    for(size_t i=0;i<length;i++) {
        unsigned char ch=(unsigned char)query[i]; if(ch<32||ch==127) return -1;
        if(ch!=' ') nonblank=true;
        if(ch=='"'||ch=='\\') { if(used+1>=cap) return -1; out[used++]='\\'; }
        if(used+1>=cap) return -1;
        out[used++]=(char)ch;
    }
    out[used]=0; token.end=(int)used;
    return !nonblank||text(out,&token,checked,sizeof checked) ? -1 : 0;
}
static int connect_request(cat_client *c,const char *path,cat_command command,int n,uint64_t now);
int cat_begin(cat_client *c,const char *path,cat_command command,const char *query,uint32_t offset,uint64_t generation,unsigned index,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(command==CAT_LOGOUT) return cat_begin_playback(c,path,command,c->native_instance,c->state.playback.generation,now);
    if(now>UINT64_MAX-1500) return fail(c,"clock_unavailable");
    if((unsigned)command>CAT_CANCEL_AUTH&&command!=CAT_INFO&&command!=CAT_SAVED_TRACKS) return fail(c,"invalid_command");
    if(command==CAT_AUTHORIZE||command==CAT_CANCEL_AUTH||command==CAT_PAIRING) return fail(c,"authorization_identity_required");
    bool catalog=command==CAT_SEARCH||command==CAT_SAVED_TRACKS;
    bool navigation=catalog&&generation;
    if(catalog&&offset&&!navigation) return fail(c,"pagination_unqualified");
    if(navigation) {
        const cat_state *s=&c->state;
        bool adjacent=(s->offset>=c->page_size&&offset==s->offset-c->page_size)
            ||(s->offset<=UINT32_MAX-c->page_size&&offset==s->offset+c->page_size&&s->has_more);
        if(!c->native_pinned||!instance_id(c->native_instance)||!s->paging_qualified
            ||s->busy||!s->grant_present||s->error[0]||generation!=s->generation
            ||!c->page_size||offset%c->page_size||!adjacent||(command==CAT_SEARCH?(!query||strcmp(query,s->query)):s->query[0]!=0))
            return fail(c,"stale_selection");
    }
    char escaped[193]; int n;
    if(command==CAT_SEARCH) {
        if(query_json(query,escaped,sizeof escaped)) return fail(c,"invalid_query");
        n=navigation?snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"search\",\"query\":\"%s\",\"offset\":%u,\"instance_id\":\"%s\",\"generation\":%" PRIu64 "}\n",escaped,offset,c->native_instance,generation):
            snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"search\",\"query\":\"%s\",\"offset\":%u}\n",escaped,offset);
    } else if(command==CAT_SELECT) {
        if(index>=c->page_size) return fail(c,"invalid_index");
        n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"select\",\"generation\":%" PRIu64 ",\"index\":%u}\n",generation,index);
    } else if(command==CAT_SAVED_TRACKS) {
        n=navigation?snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"saved_tracks\",\"offset\":%u,\"instance_id\":\"%s\",\"generation\":%" PRIu64 "}\n",offset,c->native_instance,generation):
            snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"saved_tracks\",\"offset\":%u}\n",offset);
    } else if(command==CAT_INFO) n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"info\"}\n");
    else if(command==CAT_CANCEL_AUTH) n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"cancel_authorization\",\"generation\":%" PRIu64 "}\n",generation);
    /* v8.7: a STATUS to a native that advertised auth_recovery opts in to the signed-out refusal reasons; v8.8: one that
     * advertised status_detail (and answered its detail INFO) opts in to the diagnostics. The two are independent. */
    else if(command==CAT_STATUS&&c->native_pinned&&c->page_size>CAT_LEGACY_PAGE&&(c->auth_recovery_capable||(c->status_detail_capable&&!c->info_no_detail)))
        n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"status\"%s%s}\n",c->auth_recovery_capable?",\"auth_reason\":1":"",
            c->status_detail_capable&&!c->info_no_detail?",\"detail\":1":"");
    else n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\"}\n",command==CAT_STATUS?"status":command==CAT_AUTHORIZE?"authorize":"logout");
    c->status_auth_reason=command==CAT_STATUS&&n>0&&strstr(c->request,"\"auth_reason\":1")!=NULL;
    c->status_detail=command==CAT_STATUS&&n>0&&strstr(c->request,"\"detail\":1")!=NULL;
    c->info_detail=false;
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_authorization(cat_client *c,const char *path,cat_command command,const char *instance,uint64_t id,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-240000||!instance||!instance_id(instance)||!c->native_pinned||strcmp(instance,c->native_instance)) return fail(c,"authorization_identity_required");
    if(command!=CAT_AUTHORIZE&&command!=CAT_CANCEL_AUTH&&command!=CAT_PAIRING) return fail(c,"invalid_command");
    if((command==CAT_AUTHORIZE&&id)||(command!=CAT_AUTHORIZE&&!id)) return fail(c,"authorization_identity_required");
    cat_clear_pairing(c);snprintf(c->expected_instance,sizeof c->expected_instance,"%s",instance);c->expected_authorization=id;
    int n=command==CAT_AUTHORIZE?snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"authorize\",\"instance_id\":\"%s\"}\n",instance):
        snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"authorization_id\":%" PRIu64 "}\n",command==CAT_PAIRING?"pairing":"cancel_authorization",instance,id);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_playback(cat_client *c,const char *path,cat_command command,const char *instance,uint64_t generation,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||strcmp(instance,c->native_instance)) return fail(c,"playback_identity_required");
    if(command!=CAT_PAUSE&&command!=CAT_RESUME&&command!=CAT_STOP&&command!=CAT_LOGOUT) return fail(c,"invalid_command");
    int n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 "}\n",
        command==CAT_PAUSE?"pause":command==CAT_RESUME?"resume":command==CAT_STOP?"stop":"logout",instance,generation);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_recovery_retry(cat_client *c,const char *path,const char *instance,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||!c->recovery_retry_capable
        ||strcmp(instance,c->native_instance)) return fail(c,"recovery_identity_required");
    if(c->state.grant_present||strcmp(c->state.phase,"recovering")) return fail(c,"not_recovering");
    int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"recovery_retry\",\"instance_id\":\"%s\"}\n",instance);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,CAT_RECOVERY_RETRY,n,now);
}
int cat_begin_library(cat_client *c,const char *path,cat_command command,const char *instance,uint64_t generation,unsigned index,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||strcmp(instance,c->native_instance)) return fail(c,"library_identity_required");
    const cat_state *s=&c->state; const cat_library *l=&s->library;
    bool container=cat_library_is_container(l);
    const char *name;bool allowed;
    switch(command) {
    case CAT_LIBRARY_PLAYLISTS: name="library_playlists";allowed=true;break;
    case CAT_LIBRARY_ALBUMS: name="library_albums";allowed=true;break;
    case CAT_LIBRARY_RECENT: name="library_recent";allowed=c->recent_capable;break;
    case CAT_LIBRARY_OPEN: name="library_open";allowed=container&&index<l->entry_count;break;
    case CAT_LIBRARY_NEXT: name="library_next";allowed=l->present&&s->has_more;break;
    case CAT_LIBRARY_PREVIOUS: name="library_previous";allowed=l->present&&l->can_previous;break;
    case CAT_LIBRARY_BACK: name="library_back";allowed=l->present&&l->can_back;break;
    default: return fail(c,"invalid_command");
    }
    /* the same admission native applies: current instance and catalog generation, not busy */
    if(!allowed||!s->grant_present||s->busy||generation!=s->generation) return fail(c,"stale_selection");
    int n=command==CAT_LIBRARY_OPEN?
        snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"index\":%u}\n",name,instance,generation,index):
        snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 "}\n",name,instance,generation);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_search_categories(cat_client *c,const char *path,const char *instance,uint64_t generation,const char *query,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||!c->search_categories_capable
        ||strcmp(instance,c->native_instance)) return fail(c,"library_identity_required");
    if(c->state.busy||!c->state.grant_present||generation!=c->state.generation) return fail(c,"stale_selection");
    char escaped[193];
    if(query_json(query,escaped,sizeof escaped)) return fail(c,"invalid_query");
    int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"search_categories\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"query\":\"%s\"}\n",instance,generation,escaped);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,CAT_SEARCH_CATEGORIES,n,now);
}
int cat_begin_library_filter(cat_client *c,const char *path,const char *instance,uint64_t generation,const char *root,const char *query,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||!c->filter_capable
        ||strcmp(instance,c->native_instance)) return fail(c,"library_identity_required");
    static const char *const roots[]={"liked","albums","playlists"};
    if(!root||!member(root,roots,3)) return fail(c,"invalid_command");
    if(c->state.busy||!c->state.grant_present||generation!=c->state.generation) return fail(c,"stale_selection");
    char escaped[193];
    if(query_json(query,escaped,sizeof escaped)) return fail(c,"invalid_query");
    int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"library_filter\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"root\":\"%s\",\"query\":\"%s\"}\n",instance,generation,root,escaped);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,CAT_LIBRARY_FILTER,n,now);
}
int cat_begin_art(cat_client *c,const char *path,cat_command command,const char *instance,uint64_t generation,
                  uint64_t epoch,const char *image_id,unsigned size,uint32_t offset,uint64_t request_id,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||!c->art_capable||strcmp(instance,c->native_instance)) return fail(c,"art_identity_required");
    memset(&c->art_request,0,sizeof c->art_request);memset(&c->art_reply,0,sizeof c->art_reply);
    int n;
    if(!epoch) return fail(c,"invalid_art_request");
    if(command==CAT_ART_GET) {
        unsigned cap=art_cap(size);
        if(!cap||!image_id||!hex32(image_id)||offset%CAT_ART_CHUNK||offset>=cap||(offset&&!request_id)) return fail(c,"invalid_art_request");
        snprintf(c->art_request.image_id,sizeof c->art_request.image_id,"%s",image_id);
        c->art_request.size=size;c->art_request.offset=offset;c->art_request.request_id=request_id;
        n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"art_get\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"art_epoch\":%" PRIu64 ",\"image_id\":\"%s\",\"size\":%u,\"offset\":%" PRIu32 ",\"request_id\":%" PRIu64 "}\n",
            instance,generation,epoch,image_id,size,offset,request_id);
    } else if(command==CAT_ART_CANCEL) {
        if(!request_id) return fail(c,"invalid_art_request");
        c->art_request.request_id=request_id;
        n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"art_cancel\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"art_epoch\":%" PRIu64 ",\"request_id\":%" PRIu64 "}\n",
            instance,generation,epoch,request_id);
    } else return fail(c,"invalid_command");
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_queue(cat_client *c,const char *path,cat_command command,const char *instance,uint64_t generation,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||!c->queue_capable||strcmp(instance,c->native_instance)) return fail(c,"queue_identity_required");
    int n;
    if(command==CAT_QUEUE_STATUS) n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"queue_status\"}\n");
    else if(command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS) {
        if(!generation) return fail(c,"playback_identity_required");
        n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 "}\n",
            command==CAT_QUEUE_NEXT?"next":"previous",instance,generation);
    } else return fail(c,"invalid_command");
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_lyrics(cat_client *c,const char *path,const char *instance,uint64_t generation,uint32_t offset,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(!c->native_pinned||!c->lyrics_capable||!instance||strcmp(instance,c->native_instance)||!generation||offset>512) return fail(c,"playback_identity_required");
    memset(&c->lyrics,0,sizeof c->lyrics);c->lyrics_generation=generation;c->lyrics_offset=offset;
    int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"lyrics\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"offset\":%" PRIu32 "}\n",instance,generation,offset);
    return connect_request(c,path,CAT_LYRICS,n,now);
}
int cat_begin_seek(cat_client *c,const char *path,const char *instance,uint64_t generation,uint64_t position_ms,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(!c->native_pinned||!c->seek_capable||!instance||strcmp(instance,c->native_instance)||!generation||position_ms>UINT32_MAX) return fail(c,"playback_identity_required");
    int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"seek\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"position_ms\":%" PRIu64 "}\n",instance,generation,position_ms);
    return connect_request(c,path,CAT_SEEK,n,now);
}
static int begin_setting(cat_client *c,const char *path,const char *instance,uint64_t generation,
                         cat_command command,const char *field,const char *value,bool capable,uint64_t now) {
    if(cat_busy(c)) return -1;
    if(now>UINT64_MAX-1500||!instance||!instance_id(instance)||!c->native_pinned||strcmp(instance,c->native_instance)
       ||!generation||!capable) return fail(c,"playback_identity_required");
    const char *name=command==CAT_SAVE?"save":command==CAT_SHUFFLE?"shuffle":"repeat";
    int n=snprintf(c->request,sizeof c->request,"{\"v\":7,\"command\":\"%s\",\"instance_id\":\"%s\",\"generation\":%" PRIu64 ",\"%s\":%s}\n",name,instance,generation,field,value);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    return connect_request(c,path,command,n,now);
}
int cat_begin_save(cat_client *c,const char *path,const char *instance,uint64_t generation,bool saved,uint64_t now) {
    return begin_setting(c,path,instance,generation,CAT_SAVE,"saved",saved?"true":"false",c->save_capable,now);
}
int cat_begin_shuffle(cat_client *c,const char *path,const char *instance,uint64_t generation,bool on,uint64_t now) {
    return begin_setting(c,path,instance,generation,CAT_SHUFFLE,"on",on?"true":"false",c->shuffle_capable,now);
}
int cat_begin_repeat(cat_client *c,const char *path,const char *instance,uint64_t generation,cat_repeat mode,uint64_t now) {
    if(mode<CAT_REPEAT_OFF||mode>CAT_REPEAT_TRACK) return fail(c,"invalid_repeat_mode");
    const char *value=mode==CAT_REPEAT_OFF?"\"off\"":mode==CAT_REPEAT_CONTEXT?"\"context\"":"\"track\"";
    return begin_setting(c,path,instance,generation,CAT_REPEAT,"mode",value,c->repeat_capable,now);
}
int cat_begin_service(cat_client *c,const char *path,bool logout,const cat_service_state *expected,uint64_t now) {
    (void)path; (void)logout; (void)expected; (void)now;
    return fail(c,"service_protocol_unqualified");
}
static int connect_request(cat_client *c,const char *path,cat_command command,int n,uint64_t now) {
    struct sockaddr_un address={0}; char parent[sizeof address.sun_path]; struct stat info;
    if(!path||path[0]!='/'||strlen(path)>=sizeof address.sun_path) return fail(c,"invalid_socket_path");
    snprintf(parent,sizeof parent,"%s",path); char *slash=strrchr(parent,'/'); *slash=0;
    if(lstat(parent,&info)||!S_ISDIR(info.st_mode)||info.st_uid!=geteuid()||(info.st_mode&077)) return fail(c,"private_socket_required");
    if(lstat(path,&info)||!S_ISSOCK(info.st_mode)||info.st_uid!=geteuid()||(info.st_mode&077)) return fail(c,"catalog_unavailable");
    if(command!=CAT_SERVICE_STATUS&&command!=CAT_SERVICE_LOGOUT) {
        c->command=command;
        /* the v8 INFO retry passes c->path itself: an overlapping snprintf is undefined and empties it on the DISC's libc */
        if(command==CAT_INFO&&path!=c->path) snprintf(c->path,sizeof c->path,"%s",path);
        if(command!=CAT_INFO&&c->native_pinned&&((uint64_t)info.st_ino!=c->native_inode||(uint64_t)info.st_dev!=c->native_device)) return fail(c,"catalog_restarted");
        c->observed_inode=(uint64_t)info.st_ino;c->observed_device=(uint64_t)info.st_dev;
    }
    /* INFO stays v7 for discovery against older natives. v8 capabilities select the new envelope. */
    if(command!=CAT_INFO&&c->native_pinned&&c->page_size>CAT_LEGACY_PAGE&&c->request[5]=='7') c->request[5]='8';
    c->fd=socket(AF_UNIX,SOCK_STREAM,0); if(c->fd<0) return fail(c,"socket_failed");
    if(fcntl(c->fd,F_SETFD,FD_CLOEXEC)||fcntl(c->fd,F_SETFL,O_NONBLOCK)) return fail(c,"socket_failed");
#ifdef SO_NOSIGPIPE
    int one=1; if(setsockopt(c->fd,SOL_SOCKET,SO_NOSIGPIPE,&one,sizeof one)) return fail(c,"socket_failed");
#endif
    address.sun_family=AF_UNIX; snprintf(address.sun_path,sizeof address.sun_path,"%s",path);
    int result=connect(c->fd,(struct sockaddr*)&address,sizeof address);
    if(result<0&&errno!=EINPROGRESS) return fail(c,"catalog_unavailable");
    cat_clear_pairing(c);c->request_started=now;
    c->command=command; c->stage=result==0?2:1; c->sent=c->received=0;
    c->ok=c->accepted=false; c->state.native_next_link_body_validated=false; c->error[0]=0; c->deadline=now+1500; c->request_len=(size_t)n;
    /* A local socket is usually connected at once: send now, so the first step can already read the reply. Anything
     * short of a complete send (a busy socket, a wrong peer, an error) is left to cat_step, which repeats the same
     * checks and fails there as before. */
    if(c->stage==2&&!peer(c->fd)) {
#ifdef MSG_NOSIGNAL
        ssize_t sent=send(c->fd,c->request,c->request_len,MSG_NOSIGNAL);
#else
        ssize_t sent=send(c->fd,c->request,c->request_len,0);
#endif
        if(sent>0) { c->sent=(size_t)sent; if(c->sent==c->request_len) c->stage=3; }
    }
    return 0;
}
static int step_exchange(cat_client *c,uint64_t now) {
    if(now>=c->deadline) return fail(c,"request_timeout");
    struct pollfd p={c->fd,c->stage<3?POLLOUT:POLLIN,0}; int ready=poll(&p,1,0);
    if(ready<0) return errno==EINTR?0:fail(c,"socket_failed");
    if(!ready) return 0;
    if(c->stage==1) { int error=0; socklen_t size=sizeof error; if(getsockopt(c->fd,SOL_SOCKET,SO_ERROR,&error,&size)||error||peer(c->fd)) return fail(c,"wrong_or_unavailable_peer"); c->stage=2; }
    else if(c->stage==2&&peer(c->fd)) return fail(c,"wrong_or_unavailable_peer");
    if(c->stage==2) {
#ifdef MSG_NOSIGNAL
        ssize_t n=send(c->fd,c->request+c->sent,c->request_len-c->sent,MSG_NOSIGNAL);
#else
        ssize_t n=send(c->fd,c->request+c->sent,c->request_len-c->sent,0);
#endif
        if(n<=0) return n<0&&(errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR)?0:fail(c,"request_failed");
        c->sent+=(size_t)n; if(c->sent<c->request_len) return 0;
        c->stage=3;   /* sent: read on, the reply may be here already */
    }
    if(c->received==sizeof c->response) return fail(c,"response_too_large");
    ssize_t n=recv(c->fd,c->response+c->received,sizeof c->response-c->received,0);
    if(n<=0) return n<0&&(errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR)?0:fail(c,"response_incomplete");
    char *newline=memchr(c->response+c->received,'\n',(size_t)n); c->received+=(size_t)n;
    if(!newline) return 0;
    size_t length=(size_t)(newline-c->response);
    if(length+1!=c->received) return fail(c,"invalid_response");
    bool info_v8=c->command==CAT_INFO&&c->request[5]=='8';
    if(cat_parse(c,c->response,length)) {
        /* a definite answer that is not a v8 INFO: later discovery stays v7 (this attempt fails like any bad INFO); one that
         * is not a detail INFO: from now on discovery stops at the plain v8 INFO, whose pin this one keeps (cat_step), and
         * STATUS never asks for detail */
        if(c->command==CAT_INFO&&c->info_detail) c->info_no_detail=true;
        else if(info_v8) c->info_v7_only=true;
        return fail(c,"invalid_response");
    }
    /* v7 INFO pinned a v8 native: ask once more as v8, the only INFO that lists auth_recovery. Its reply replaces this
     * one; until it arrives the client stays busy with the same INFO command. */
    if(c->command==CAT_INFO&&!info_v8&&!c->info_v7_only&&c->page_size>CAT_LEGACY_PAGE) {
        finish(c);c->request[5]='8';
        return connect_request(c,c->path,CAT_INFO,(int)c->request_len,now)?-1:0;
    }
    /* v8.8: a v8 INFO that lists status_detail and process_uptime: ask once more with "detail":1, the only INFO that
     * carries the process uptime. Its reply replaces this one; the client stays busy with the same INFO until it arrives. */
    if(c->command==CAT_INFO&&info_v8&&!c->info_detail&&!c->info_no_detail&&c->status_detail_capable&&c->process_uptime_capable) {
        finish(c);
        int n=snprintf(c->request,sizeof c->request,"{\"v\":8,\"command\":\"info\",\"detail\":1}\n");
        if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
        c->info_detail=true;
        return connect_request(c,c->path,CAT_INFO,n,now)?-1:0;
    }
    finish(c); return 1;
}
/* The detail INFO is optional: the plain v8 INFO already pinned this native. If it fails (no answer, a broken or refused
 * connection, a reply that does not parse) the discovery still succeeds with that pin, only without the uptime. A reply
 * that does not parse stops detail for this native at once (info_no_detail); CAT_DETAIL_MISSES transport failures in a
 * row do the same, so a native that never answers it costs no more than that many slow discoveries. */
int cat_step(cat_client *c,uint64_t now) {
    if(!cat_busy(c)) return -1;
    int r=step_exchange(c,now);
    if(c->command==CAT_INFO&&c->info_detail) {
        if(r>0) c->detail_misses=0;
        else if(r<0&&c->native_pinned) {
            if(++c->detail_misses>=CAT_DETAIL_MISSES) c->info_no_detail=true;
            c->has_uptime=false;c->ok=true;c->accepted=false;c->error[0]=0;
            return 1;
        }
    }
    return r;
}
