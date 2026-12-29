/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: shared playback ownership: Home, Quick Settings, local hand-off.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- shared playback ownership (Home, Quick Settings, local hand-off) ----------------
 * This screen's one catalog client is the only native owner: its status loop keeps running while the screen is
 * hidden (slower), so Home can show and control what native actually plays. Nothing is claimed from an accepted
 * command alone: "playing" is native's own phase with its sink running. While native cannot be reached the last
 * verdict holds (no stock command may act on audio Spotify might still hold) until a VALID status from native
 * positively shows it released. A missing, refused or failing socket proves nothing about the old Player/helper,
 * so no amount of time releases it; a UI that starts fresh (no verdict yet) leaves local playback alone.
 * A failed native playback is held too: its sink/load/control flags may be stale until native's own cleanup
 * (an explicit Spotify retry) or a new idle Player shows the path free. */
static bool owner_seen, home_spotify;
/* local hand-off: one Stop for a retained local intent, completed only by a settled same-generation stop */
static struct { bool active, acked, recovering; uint64_t serial, generation, deadline, ack_reads; char instance[33]; } rel;
static uint64_t queue_reads;   /* successful queue views read so far: a release needs one read after its Stop ACK */
static uint64_t rel_serials;
/* Spotify Select while local music plays: one pause, then the Select once local playback is observed stopped */
static struct { bool active; unsigned index; uint64_t catalog_generation, deadline; uint32_t offset; char instance[33], uri[37]; list_root root; spotify_view view; } lp;
static bool audio_held(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(playback_failed()) return true;   /* failed / unjoined Player: uncertain until native shows it cleaned up */
    /* output flags are the Player's, not the account's: a grant change is not retirement */
    return s->reconnecting||s->load_queued||p->load_pending||p->control_pending||p->sink_running
        ||!strcmp(p->phase,"loading")||!strcmp(p->phase,"playing")||!strcmp(p->phase,"paused");
}
bool spotify_owns_audio(void) {
    if(rel.active||sw.active||control_wait!=CAT_STATUS||queue_wait!=CAT_STATUS||(cat_busy(&client)&&client.command==CAT_SELECT)) return true;
    return valid?audio_held()||queue_holds()||queue_hold_latch:owner_seen;
}
bool spotify_home_source(void) { return spotify_owns_audio()||home_spotify; }
bool spotify_home_playing(void) {
    const cat_playback *p=&client.state.playback;
    return valid&&!strcmp(p->phase,"playing")&&p->sink_running;
}
void spotify_note_local_play(void) { if(!spotify_owns_audio()) home_spotify=false; }
static void release_cancel(const char *why) {
    if(!rel.active) return;
    uint64_t serial=rel.serial;memset(&rel,0,sizeof rel);
    ui_local_intent_cancel(serial,why);
}
static void local_pause_cancel(const char *why) { if(!lp.active) return;memset(&lp,0,sizeof lp);if(why) sp_say(why); }
/* after every reply: only a valid status changes the verdict; a failed exchange keeps the last one */
static void ownership_step(int result,uint64_t now) {
    (void)now;
    if(result>0&&valid) owner_seen=audio_held()||queue_holds()||queue_hold_latch;
    if(owner_seen) home_spotify=true;
    if(result>0&&valid&&!client.state.grant_present&&!owner_seen) home_spotify=false;
}
static bool release_fenced(void) {
    return valid&&client.native_pinned&&!strcmp(rel.instance,client.native_instance)&&(client.state.grant_present||(rel.recovering&&recovering()))&&!logout_pending;
}
/* the stop the intent waits for: acknowledged, same playback generation, stopped or idle, sink off, nothing
 * pending or failed. The Stop ACK alone is never enough. */
static bool release_settled(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    return rel.acked&&p->generation==rel.generation&&(!strcmp(p->phase,"stopped")||!strcmp(p->phase,"idle"))
        &&!p->sink_running&&!p->load_pending&&!p->control_pending&&!s->busy&&!s->load_queued&&!playback_failed()
        /* a queue-capable native also shows, in a view read after the ACK, that nothing can start audio again */
        &&(!client.queue_capable||(queue_reads>rel.ack_reads&&queue_view()&&!queue_holds()));
}
static void release_step(cat_command command,int result) {
    if(!rel.active) return;
    if(command==CAT_STOP) {
        if(result<0||!client.ok||!client.accepted) { release_cancel(LOCAL_RETRY);return; }
        rel.acked=true;rel.ack_reads=queue_reads;
    } else if(result<0) { release_cancel(LOCAL_RETRY);return; }
    /* every way the hand-off ends without a settled stop is the same answer to that local tap (LOCAL_RETRY) */
    if(!release_fenced()||playback_failed()||client.state.playback.generation!=rel.generation) { release_cancel(LOCAL_RETRY);return; }
    if(release_settled()) {
        uint64_t serial=rel.serial;memset(&rel,0,sizeof rel);
        owner_seen=false;home_spotify=false;
        ui_local_intent_ready(serial);
    }
}
/* asked by a stock screen's own play (local hand-off): its refusal answers that tap there, once, as the stock toast, in
 * neutral words (no Spotify error over the firmware screens) */
uint64_t spotify_release_begin(void) {
    if(rel.active) return rel.serial;
    /* unreachable, a failed Player (native Stop refuses it) or busy: the local play cannot start yet */
    if(!valid||!client.native_pinned||playback_failed()||!can_control(CAT_STOP)) { ui_toast(LOCAL_RETRY);return 0; }
    cancel_switch(NULL);local_pause_cancel(NULL);
    memset(&rel,0,sizeof rel);
    rel.active=true;rel.recovering=recovering();rel.serial=++rel_serials;rel.generation=client.state.playback.generation;rel.deadline=sp_now_ms()+15000;
    snprintf(rel.instance,sizeof rel.instance,"%s",client.native_instance);
    control_wait=CAT_STOP;control_generation=rel.generation;control_deadline=rel.deadline;
    begin(CAT_STOP,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==CAT_STOP)) { memset(&rel,0,sizeof rel);control_wait=CAT_STATUS;ui_toast(LOCAL_RETRY);return 0; }
    return rel.serial;
}
/* Home / Quick Settings play-pause while Spotify is the source; next/prev/seek have no Spotify meaning here */
int spotify_transport(int which) {
    if(!spotify_home_source()) return SPOTIFY_TRANSPORT_LOCAL;
    /* a failed song has nothing to pause or skip, and stock Home shows no reason: its key opens the screen that says why
     * and offers Try again, instead of doing nothing (#7) */
    if(!visible&&!screen_off&&valid&&!rel.active&&playback_failed()) { spotify_open_now_playing();return -1; }
    if(which!=SPOTIFY_TOGGLE) {
        cat_command command=which==SPOTIFY_NEXT?CAT_QUEUE_NEXT:CAT_QUEUE_PREVIOUS;
        if(!queue_view()) { sp_answer("Not available for Spotify");return -1; }
        if(rel.active) { sp_answer("Stopping Spotify...");return -1; }
        if(playback_failed()) { sp_answer("Playback failed; retry Spotify");return -1; }
        if(!can_queue(command)) {
            const cat_queue *q=queue_now();
            sp_answer(!q?"Not available for Spotify":q->pending||queue_wait!=CAT_STATUS||control_wait!=CAT_STATUS?"Please wait"
                :command==CAT_QUEUE_NEXT?"No next track":"No previous track");
            return -1;
        }
        return queue_send(command)?1:-1;
    }
    if(!valid) { sp_answer(spotify_owns_audio()?PRODUCT_NAME " isn't responding":connecting()?"Still connecting to Spotify...":PRODUCT_NAME " isn't ready yet");return -1; }
    if(rel.active) { sp_answer("Stopping Spotify...");return -1; }
    const cat_playback *p=&client.state.playback;
    cat_command command=!strcmp(p->phase,"paused")?CAT_RESUME:CAT_PAUSE;
    if(playback_failed()) { sp_answer("Playback failed; retry Spotify");return -1; }
    if(!spotify_owns_audio()) { sp_answer("Choose a song in " PRODUCT_NAME);return -1; }
    if(!can_control(command)) { sp_answer(control_wait!=CAT_STATUS||p->control_pending?"Please wait":"Spotify is starting");return -1; }
    control_wait=command;control_generation=p->generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==command)) { control_wait=CAT_STATUS;return -1; }
    return 1;
}
/* What plays: native's queue current for this generation, else the row this UI selected (private RAM only) */
static bool named(void) { return queue_now()||now_known; }
static const char *named_title(void) { const cat_queue *q=queue_now();return q?(q->title[0]?q->title:"Untitled"):now_track; }
static const char *named_artist(void) { const cat_queue *q=queue_now();return q?q->artist:now_by; }
/* Home's card: the named track, else native's state words; never invented */
static bool holding;   /* render.c: the last named song stays on every surface between two songs */
static uint64_t advance_since;   /* render.c: when native's own move to the next song began (0: none) */
static char pub_title[129], pub_artist[97];
static bool pub_shown, pub_playing;
/* The stock Home card's cover (#5): it draws a native 42 px image 1:1, so the 148 px decode is averaged down into a buffer
 * of its own, which outlives the artwork cache. One cover per song: kept through a hold, a reconnect or a brief miss with
 * the name it belongs to, taken down when another song is named before its own cover is there, or the song failed. */
#define HOME_COVER 42u
typedef struct art_entry art_entry;
static const art_entry *home_cover_art(void);           /* artwork.c: the square decode bound to what plays now */
static const uint8_t *home_cover_pixels(const art_entry *e);
static uint8_t home_pixels[HOME_COVER*HOME_COVER*3];
static lv_image_dsc_t home_dsc;
static struct { bool shown; uint64_t epoch, generation; char instance[33]; } home_cover;
static void home_cover_draw(const uint8_t *in) {
    for(unsigned y=0;y<HOME_COVER;y++) for(unsigned x=0;x<HOME_COVER;x++) {
        unsigned x0=x*148/HOME_COVER,x1=(x+1)*148/HOME_COVER,y0=y*148/HOME_COVER,y1=(y+1)*148/HOME_COVER,n=(x1-x0)*(y1-y0),sum[3]={0};
        for(unsigned v=y0;v<y1;v++) for(unsigned u=x0;u<x1;u++) for(unsigned c=0;c<3;c++) sum[c]+=in[(v*148+u)*3+c];
        for(unsigned c=0;c<3;c++) home_pixels[(y*HOME_COVER+x)*3+c]=(uint8_t)((sum[c]+n/2)/n);
    }
    home_dsc.header.magic=LV_IMAGE_HEADER_MAGIC;home_dsc.header.cf=LV_COLOR_FORMAT_RGB888;
    home_dsc.header.w=home_dsc.header.h=HOME_COVER;home_dsc.header.stride=HOME_COVER*3;
    home_dsc.data_size=sizeof home_pixels;home_dsc.data=home_pixels;
    lv_image_cache_drop(&home_dsc);
}
static void publish_cover(void) {
    const cat_state *s=&client.state;uint64_t generation=s->playback.generation;
    bool same=home_cover.shown&&home_cover.generation==generation&&!strcmp(home_cover.instance,client.native_instance);
    const art_entry *e=home_cover_art();
    if(e&&!(same&&home_cover.epoch==s->art.epoch)) {
        home_cover_draw(home_cover_pixels(e));
        home_cover.shown=true;home_cover.epoch=s->art.epoch;home_cover.generation=generation;
        snprintf(home_cover.instance,sizeof home_cover.instance,"%s",client.native_instance);
        home_set_art_src(&home_dsc);
        return;
    }
    if(e||!home_cover.shown||!valid||holding||(s->reconnecting&&held_title[0])) return;
    if(same&&s->grant_present&&!playback_failed()) return;
    home_cover.shown=false;home_set_art_src(NULL);
}
static void publish_home(void) {
    bool source=spotify_home_source();
    if(!source) {
        if(pub_shown) { pub_shown=home_cover.shown=false;pub_title[0]=pub_artist[0]=0;ui_stock_now_playing_resync(); }
        return;
    }
    /* between two songs (render's track_hold) the card keeps the last one's name, artist and play glyph: the stock Home
     * changes once per song, never through "Spotify" / "Loading track..." and back */
    /* a reconnect keeps the held name too (as SpotiDisc's own card does); its artist line and glyph stay native's */
    const char *title=named()?named_title():holding||(client.state.reconnecting&&held_title[0])?held_title:"Spotify";
    const char *artist;
    const char *state=playback_text();
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused");
    /* the stock Home card: a brief miss is not news; a failure the service screen shows is said here too */
    trouble_stage stage=valid?TROUBLE_NONE:service_stage(sp_now_ms());
    if(!valid) artist=!spotify_owns_audio()?"Spotify":stage==TROUBLE_RESTARTING?"Restarting " PRODUCT_NAME "..."
        :stage>=TROUBLE_FAILED?PRODUCT_NAME " isn't responding":"Reconnecting...";
    else if(rel.active) artist="Stopping Spotify...";
    else artist=named()&&(plain||advance_since)?named_artist():holding?held_artist:state;
    bool playing=(holding||advance_since)&&pub_shown?pub_playing:spotify_home_playing();
    if(pub_shown&&playing==pub_playing&&!strcmp(title,pub_title)&&!strcmp(artist,pub_artist)) { publish_cover();return; }
    bool first=!pub_shown;
    pub_shown=true;pub_playing=playing;
    snprintf(pub_title,sizeof pub_title,"%s",title);snprintf(pub_artist,sizeof pub_artist,"%s",artist);
    home_set_now_playing(pub_title,pub_artist,sp(SP_GREEN),playing);
    if(first) { home_cover.shown=false;home_set_art_src(NULL);home_set_backdrop(NULL); }
    publish_cover();
    quicksettings_refresh(playing);
}
void spotify_open_now_playing(void) {
    if(!panel) return;
    sheet=SHEET_NONE;
    /* showing the screen asks native again at once (a lost answer is a brief miss), so even an open that is showable
     * now keeps Now Playing through that first round trip */
    if(now_showable()||!valid||!client.native_pinned||(client.queue_capable&&!queue_view())) { playing_return=VIEW_HOME;view=VIEW_PLAYING;open_grace=sp_now_ms()+4000; }
    screen_show(SCR_SPOTIFY);
    render();
}
/* Spotify Select while local music plays: pause it once (the stock toggle, as ui_route_bt does), then Select
 * only after local playback is OBSERVED stopped, with the tap's fences intact. Never a mode change from here:
 * native's helper takes the receiver itself at START when its connection is refused. */
static bool local_pause_fenced(void) {
    const cat_state *s=&client.state;
    return valid&&visible&&client.native_pinned&&!strcmp(lp.instance,client.native_instance)&&s->generation==lp.catalog_generation
        &&s->offset==lp.offset&&view==lp.view&&root_kind==lp.root&&sheet==SHEET_NONE&&family_ok()&&!containers()
        &&lp.index<s->count&&!strcmp(s->tracks[lp.index].uri,lp.uri);
}
static void start_select(unsigned index);
static void local_pause_step(uint64_t now) {
    if(!lp.active) return;
    if(!local_pause_fenced()) { local_pause_cancel("Track list changed. Tap the song again");return; }
    if(ui_local_audio_playing()) {
        if(now>=lp.deadline) local_pause_cancel("Couldn't pause local music");
        return;
    }
    unsigned index=lp.index;memset(&lp,0,sizeof lp);
    if(can_select()) start_select(index); else sp_say("Couldn't start Spotify. Tap the song again");
}
static void select_row(unsigned index) {
    if(!ui_spotify_source_ok()) { sp_say("Return DISC to local playback first");return; }
    if(!ui_local_audio_playing()) { start_select(index);return; }
    if(lp.active) return;
    if(ui_local_pause()<0) { sp_say("Couldn't pause local music");return; }
    const cat_state *s=&client.state;
    memset(&lp,0,sizeof lp);
    lp.active=true;lp.index=index;lp.catalog_generation=s->generation;lp.offset=s->offset;lp.root=root_kind;lp.view=view;lp.deadline=sp_now_ms()+4000;
    snprintf(lp.instance,sizeof lp.instance,"%s",client.native_instance);snprintf(lp.uri,sizeof lp.uri,"%s",s->tracks[index].uri);
    sp_say("Pausing local music...");
    if(timer) lv_timer_set_period(timer,100);
}

