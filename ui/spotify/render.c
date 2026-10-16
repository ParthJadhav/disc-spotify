/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: rendering: every view from the current client state.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- rendering ---------------- */
static void set_range(char *out,size_t cap,const char *prefix,unsigned count) {
    const cat_state *s=&client.state;
    if(count) snprintf(out,cap,"%s%" PRIu64 "-%" PRIu64,prefix,(uint64_t)s->offset+1,(uint64_t)s->offset+count);
    else if(cap) out[0]=0;
}
static const char *loading_text(void) {
    cat_command c=catalog_request()?client.command:CAT_STATUS;
    if(c==CAT_SEARCH||c==CAT_SEARCH_CATEGORIES||(c==CAT_STATUS&&root_kind==ROOT_SEARCH&&(!search_lib||last_library==CAT_SEARCH_CATEGORIES))) return "Searching...";
    if(c==CAT_SAVED_TRACKS||(c==CAT_STATUS&&root_kind==ROOT_LIKED)) return "Loading liked songs...";
    if(c==CAT_LIBRARY_OPEN||last_library==CAT_LIBRARY_OPEN)
        return !strcmp(pending_kind,"album")?"Opening album...":!strcmp(pending_kind,"playlist")?"Opening playlist...":
               !strcmp(pending_kind,"artist")?"Opening artist...":!strcmp(pending_kind,"track")?"Opening song...":"Opening...";
    if(c==CAT_LIBRARY_NEXT||last_library==CAT_LIBRARY_NEXT) return "Loading more...";
    if(c==CAT_LIBRARY_PREVIOUS||last_library==CAT_LIBRARY_PREVIOUS) return "Loading earlier...";
    if(c==CAT_LIBRARY_BACK||last_library==CAT_LIBRARY_BACK) return "Going back...";
    return root_kind==ROOT_ALBUMS?"Loading albums...":root_kind==ROOT_RECENT?"Loading recently played...":
           root_kind==ROOT_PLAYLISTS?"Loading playlists...":root_kind==ROOT_SEARCH?"Searching...":"Loading liked songs...";
}
static bool list_loading(void) {
    const cat_state *s=&client.state;
    return catalog_request()||(s->busy&&(!strcmp(s->phase,"searching")||!strcmp(s->phase,"library_loading")));
}
typedef enum { CARD_NONE, CARD_RETRY, CARD_CONTINUE } card_action;
/* "Nothing loaded yet": the open list has no window of its own (e.g. a fresh sign-in epoch after idle wake).
 * The list asks native for its root once by itself, read-only: never a Select, control or replayed action. */
static bool nothing_loaded;
static uint64_t list_serial, reloaded_serial;
static char reloaded_instance[33];
/* The list's single answer when it has no rows to show: loading, error, empty, still scanning. */
static bool list_card(const char **text,card_action *action) {
    const cat_state *s=&client.state;const cat_library *l=library();*action=CARD_NONE;nothing_loaded=false;
    if(!valid) { *text=cat_busy(&client)?"Connecting to Spotify...":"Spotify isn't responding.\nRetrying automatically";return true; }
    if(list_loading()) { *text=loading_text();return true; }
    if(s->busy&&!strcmp(s->phase,"signing_out")) { *text="Signing out...";return true; }
    if(retained_window()) return false;                     /* rows stay, the error sits above them */
    if(s->error[0]) {
        *text=list_message(s->error);
        if(strcmp(s->error,"playback_failed")&&strcmp(s->error,"library_limit")) *action=CARD_RETRY;
        return true;
    }
    if(library_root()&&list_refusal[0]&&!family_ok()) { *text=list_message(list_refusal);*action=strcmp(list_refusal,"invalid_request")?CARD_RETRY:CARD_NONE;return true; }
    if(!family_ok()) {
        if(s->busy||s->load_queued) { *text="Please wait";return true; }
        *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
    }
    unsigned rows_here=containers()?l->entry_count:s->count;
    if(rows_here) return false;
    if(l->present&&l->scanning) { *text="Still scanning your library";*action=CARD_CONTINUE;return true; }
    if(l->present&&s->offset) { *text="End of list";return true; }   /* the end of this scan, not an empty library */
    if(l->present) {
        bool found=root_kind==ROOT_SEARCH;   /* a search's category, not the user's own library */
        *text=view_is("albums")?(found?"No albums found":"No saved albums yet.\nAlbums you save in Spotify\nshow up here"):
              view_is("playlists")?(found?"No playlists found":"No playlists yet"):
              view_is("tracks")?"No songs found":view_is("artists")?"No artists found":
              view_is("recent")?"Songs you play on this DISC\nshow up here":view_is("track")?"This song can't be played":
              view_is("search")||view_is("artist")?"Nothing found":
              view_is("album")?"No playable songs\non this album":"This playlist is empty";
        return true;
    }
    if(!strcmp(s->phase,"ready")) { *text=root_kind==ROOT_LIKED?"No liked songs yet":"No songs found.\nTry another search";return true; }
    if(s->busy||s->load_queued) { *text="Please wait";return true; }
    *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
}
/* how a container entry reads: its placeholder (artists round, with their initial), and the words for a blank field */
typedef struct { const char *glyph, *title, *sub; bool round; } entry_look;
static entry_look look_of(const char *kind) {
    if(!strcmp(kind,"album")) return (entry_look){LV_SYMBOL_IMAGE,"Untitled album","Album",false};
    if(!strcmp(kind,"artist")) return (entry_look){NULL,"Unknown artist","Artist",true};
    if(!strcmp(kind,"track")) return (entry_look){LV_SYMBOL_AUDIO,"Untitled","Song",false};
    if(!strcmp(kind,"tracks")) return (entry_look){LV_SYMBOL_AUDIO,"Songs","",false};
    if(!strcmp(kind,"artists")) return (entry_look){LV_SYMBOL_AUDIO,"Artists","",true};
    if(!strcmp(kind,"albums")) return (entry_look){LV_SYMBOL_IMAGE,"Albums","",false};
    if(!strcmp(kind,"playlists")) return (entry_look){LV_SYMBOL_LIST,"Playlists","",false};
    return (entry_look){LV_SYMBOL_LIST,"Untitled playlist","Playlist",false};
}
/* the first character of a name (one UTF-8 sequence), for an artist without a portrait */
static void initial(char *out,const char *name) {
    size_t n=1;unsigned char c=(unsigned char)name[0];
    if(c>=0xF0) n=4; else if(c>=0xE0) n=3; else if(c>=0xC0) n=2;
    for(size_t i=1;i<n;i++) if(((unsigned char)name[i]&0xC0)!=0x80) { n=1;break; }
    if(!c||c<0x20||(c>=0x80&&c<0xC0)) { snprintf(out,5,"%s","?");return; }
    memcpy(out,name,n);out[n]=0;
}
static void render_rows(bool listing) {
    const cat_state *s=&client.state;const cat_library *l=library();
    bool box=containers();
    unsigned count=listing?(box?l->entry_count:s->count):0;
    bool selectable=can_select(), switchable=can_switch();
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) {
        bool present=i<count;
        hidden(rows[i],!present);
        art_show(row_images[i],row_glyphs[i],present?art_find_row(i):NULL);
        if(!present) continue;
        const char *title,*sub,*glyph=LV_SYMBOL_AUDIO;bool round=false;char letter[5];
        if(box) {
            const cat_entry *e=&l->entries[i];entry_look look=look_of(e->kind);
            title=e->title[0]?e->title:look.title;
            sub=e->artist[0]?e->artist:look.sub;
            round=look.round;
            if(look.glyph) glyph=look.glyph; else { initial(letter,title);glyph=letter; }
            enabled(rows[i],can_open(i));
        } else {
            title=s->tracks[i].title[0]?s->tracks[i].title:"Untitled";
            sub=sw.active&&sw.index==i?"Starting...":s->tracks[i].artist;
            enabled(rows[i],selectable||switchable);
        }
        label_text(titles[i],title);label_text(subtitles[i],sub);
        /* a category has no subtitle: its one line sits in the middle of the row */
        int title_height=user_face(16)->line_height,sub_height=user_face(14)->line_height;
        lv_obj_set_y(titles[i],sub[0]?(ROW_H-title_height-sub_height-2)/2:(ROW_H-title_height)/2);hidden(subtitles[i],!sub[0]);
        label_text(row_glyphs[i],glyph);
        lv_obj_set_style_text_font(row_glyphs[i],glyph==letter?user_face(16):ui_face(16),0);   /* a name's letter may need the international faces */
        lv_obj_set_style_radius(lv_obj_get_parent(row_glyphs[i]),round?LV_RADIUS_CIRCLE:4,0);
        hidden(chevrons[i],!box);
        lv_obj_set_width(titles[i],box?COL_W-60-34:COL_W-60-12);lv_obj_set_width(subtitles[i],box?COL_W-60-34:COL_W-60-12);
        long_mode(titles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
        long_mode(subtitles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
    }
}
/* continuity across windows: forward lands on the first new row (past the header and Previous), back on the last */
static int scroll_after_page;
static void place_after_page(unsigned count) {
    if(!scroll_after_page||!count) return;
    lv_obj_update_layout(list);
    if(scroll_after_page>0) lv_obj_scroll_to_y(list,lv_obj_get_y(rows[0])-4,LV_ANIM_OFF);
    else { lv_obj_scroll_to_y(list,LV_COORD_MAX,LV_ANIM_OFF);auto_paged_generation=client.state.generation; }   /* arriving back at the end never bounces forward */
    scroll_after_page=0;
}
/* the open album/playlist (a track context with a library title), on its first window */
static bool context_header(void) {
    const cat_library *l=library();
    return view==VIEW_LIST&&library_root()&&l->present&&family_ok()&&!containers()&&client.state.offset==0
        &&(view_is("album")||view_is("playlist")||view_is("track"));
}
static bool head_cover_wanted(void) {
    return context_header()&&list&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN)&&lv_obj_get_scroll_y(list)<92;
}
static void render_context_head(bool listing) {
    bool on=listing&&context_header();
    int line=ui_face(16)->line_height;
    hidden(head_cover,!on);hidden(head_play,!on);
    bool shuffle=client.shuffle_capable&&!view_is("track");   /* one song: Play only */
    hidden(head_shuffle,!on||!shuffle);
    lv_obj_set_y(head_title,on?92:4);lv_obj_set_y(head_sub,on?94+line:28);
    lv_obj_set_height(list_head,on?182:HEAD_H);
    lv_obj_set_x(head_play,shuffle?24:(COL_W-100)/2);   /* alone, Play is centred */
    art_show(head_image,head_glyph,on?art_find_context():NULL);
    if(!on) return;
    bool can=client.state.count&&(can_select()||can_switch());
    enabled(head_play,can);enabled(head_shuffle,can);
}
static void render_list(bool in_list) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(valid&&page_visible&&(!rendered||rendered_generation!=s->generation)) {
        memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);peek=-1;
        lv_obj_scroll_to_y(list,0,LV_ANIM_OFF); rendered_generation=s->generation; rendered=true;
        scroll_after_page=page_direction;page_direction=0;
    }
    /* the search field heads a search's results; a category, artist, album or playlist opened from them has its own title
     * (from the moment it is being opened) and Back returns to the field */
    bool search=in_list&&root_kind==ROOT_SEARCH&&(!search_lib||!l->present||!family_ok()
        ||(view_is("search")&&!(list_loading()&&last_library==CAT_LIBRARY_OPEN)));
    hidden(query_row,!search);enabled(query_row,can_act());
    hidden(list_head,!in_list||search);
    const char *card_text=NULL;card_action action=CARD_NONE;
    bool card=in_list&&list_card(&card_text,&action);
    hidden(state_card,!card);
    if(card) {
        if(lv_obj_get_scroll_y(list)) lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);   /* a page turn left the rows scrolled: the card replaces them at the top */
        label_text(state_label,card_text);
        hidden(state_button,action==CARD_NONE);
        label_text(state_button_label,action==CARD_CONTINUE?"Continue":"Try again");
        enabled(state_button,action!=CARD_NONE&&can_act()&&(action!=CARD_CONTINUE||can_page(true)));
    }
    bool listing=in_list&&!card&&page_visible&&family_ok();
    bool box=containers();
    unsigned count=listing?(box?l->entry_count:s->count):0;
    render_rows(listing);
    render_context_head(listing);
    /* a note under the title: a kept window's error, or why rows cannot be chosen right now */
    const char *note=NULL;
    if(listing&&retained_window()) note=!strcmp(s->error,"playback_failed")?"Couldn't play. Tap a song to try again":list_message(s->error);
    else if(listing&&count&&!box&&!can_select()&&!can_switch()&&!sw.active) {
        if(playback_failed()) note="Playback unavailable right now";
        else if(s->playback.load_pending||s->load_queued||!strcmp(s->playback.phase,"loading")) note="Wait for the track to start";
    }
    hidden(note_label,!note);if(note) label_text(note_label,note);
    hidden(retry_row,!(listing&&retained_window()&&strcmp(s->error,"library_limit")&&strcmp(s->error,"playback_failed")));
    enabled(retry_row,can_act());
    bool lib=library_root();
    bool show_previous=lib?(in_list&&!list_loading()&&valid&&family_ok()&&l->present&&l->can_previous&&(listing||card)):(listing&&s->paging_qualified&&s->offset>=page_rows());
    hidden(previous,!show_previous);enabled(previous,can_page(false));
    bool show_next=listing&&count&&(lib?s->has_more:(s->paging_qualified&&s->has_more));
    hidden(next,!show_next);enabled(next,can_page(true));
    if(listing) place_after_page(count);
    hidden(footer_label,!(listing&&count&&!s->has_more));
    if(listing&&count) { char first[32];snprintf(first,sizeof first,"Showing the first %u",page_rows());label_text(footer_label,lib||s->paging_qualified?"End of list":first); }
    char range[64]="";
    if(search) { set_range(range,sizeof range,"",listing&&!search_lib?count:0);label_text(range_label,range); }   /* categories need no count */
    else if(in_list) {
        /* title, the range prefix while rows show (NULL: no range) and the line under the title otherwise */
        const char *title="Liked Songs",*prefix="Songs ",*bare="";
        bool context=l->present&&family_ok()&&!box;
        bool named=context||(l->present&&family_ok()&&root_kind==ROOT_SEARCH);   /* a search's views carry their own titles */
        if(root_kind==ROOT_ALBUMS) { title="Albums";prefix="Saved albums "; }
        if(root_kind==ROOT_PLAYLISTS) { title="Playlists";prefix="Your playlists "; }
        if(root_kind==ROOT_RECENT) { title="Recently played";prefix=NULL;bare="Played on this DISC"; }   /* native's own scope */
        if(named) {
            title=l->title[0]?l->title:view_is("album")?"Album":view_is("playlist")?"Playlist":view_is("artist")?"Artist":"Search";
            prefix=view_is("album")?"Album songs ":view_is("playlist")?"Playlist songs ":view_is("tracks")?"Songs ":view_is("artists")?"Artists ":
                   view_is("albums")?"Albums ":view_is("playlists")?"Playlists ":NULL;
            bare=view_is("album")?"Album":view_is("playlist")?"Playlist":view_is("artist")?"Artist":view_is("track")?"Song":"";
        }
        if(lib&&list_loading()&&pending_title[0]) title=pending_title;   /* the album being opened, not the root still on file */
        label_text(head_title,title);
        long_mode(head_title,named||pending_title[0]?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
        if(prefix) set_range(range,sizeof range,prefix,listing?count:0);
        if(!range[0]) snprintf(range,sizeof range,"%s",bare);
        label_text(head_sub,range);
    }
}
static void render_home(bool home_view,bool showable) {
    const cat_state *s=&client.state;
    hidden(home,!home_view);
    art_show(card_image,card_note,home_view&&showable?art_find_now():NULL);
    if(!home_view) return;
    bool action=can_act();
    home_tiles(client.recent_capable);
    label_text(home_hint,search_hint());
    enabled(home_search,action);enabled(home_liked,action);enabled(home_albums,action);enabled(home_playlists,action);enabled(home_recent,action);
    enabled(home_account,can_logout());
    hidden(home_card,!showable);hidden(home_idle,showable);
    bool paused=!strcmp(s->playback.phase,"paused");
    bool toggle=showable&&!playback_failed()&&(!strcmp(s->playback.phase,"playing")||paused);
    hidden(card_toggle,!toggle);
    label_text(card_glyph,paused?LV_SYMBOL_PLAY:LV_SYMBOL_PAUSE);
    enabled(card_toggle,paused?can_control(CAT_RESUME):can_control(CAT_PAUSE));
    if(showable) {
        bool active=playback_active(&s->playback)&&!playback_failed();
        label_text(card_title,named()?named_title():playback_failed()?"Couldn't play this track":active?"Playing on DISC":playback_text());
        label_text(card_artist,named()?(sw.active||!active?playback_text():named_artist()):active?"Track details unavailable":"");
    }
    const char *note="Pick a song to start";
    if(logout_pending||(s->busy&&!strcmp(s->phase,"signing_out"))) note="Signing out...";
    else if(!valid) note="Reconnecting...";
    else if(catalog_request()||s->busy) note="Please wait";
    label_text(idle_note,note);
}
/* Progress from native's own numbers. A v8 native (capabilities.position) reports the audible position and the track
 * length for the current playback generation; an older one only counts the PCM handed to the sink (44.1 kHz stereo,
 * interleaved), which runs ahead of the ear, and names the length in its queue view. Hidden whenever either is unknown. */
#define SP_PCM_RATE 88200u
static void clock_text(char *out,size_t size,uint64_t ms) {
    unsigned s=(unsigned)(ms/1000);snprintf(out,size,"%u:%02u",s/60,s%60);
}
static bool progress_numbers(uint64_t *at,uint64_t *length) {
    const cat_playback *p=&client.state.playback;const cat_queue *q=queue_now();
    bool v8=client.position_capable&&p->has_position;
    if(client.position_capable&&p->has_duration) *length=p->duration_ms;
    else if(q&&q->has_duration) *length=q->duration_ms;
    else return false;
    if(*length<1000) return false;
    *at=v8?p->position_ms:p->pcm_samples*1000u/SP_PCM_RATE;
    if(*at>*length) *at=*length;
    return true;
}
static void render_progress(bool failed) {
    const cat_playback *p=&client.state.playback;uint64_t at=0,length=0;
    bool known=!failed&&(playback_active(p)||!strcmp(p->phase,"paused"))&&progress_numbers(&at,&length);
    hidden(now_ring,!known);hidden(now_time,!known);
    if(!known) return;
    lv_arc_set_value(now_ring,(int32_t)(at*1000u/length));
    char a[16],b[16],text[40];clock_text(a,sizeof a,at);clock_text(b,sizeof b,length);
    snprintf(text,sizeof text,"%s / %s",a,b);label_text(now_time,text);
}
static void setting_look(lv_obj_t *button,lv_obj_t *dot,bool on,bool pending) {
    lv_obj_set_style_text_color(lv_obj_get_child(button,0),sp(on?SP_GREEN:SP_TEXT),0);
    hidden(dot,!on);lv_obj_set_style_opa(button,pending?LV_OPA_60:LV_OPA_COVER,0);
}
static void render_settings(bool failed) {
    const cat_queue *q=failed?NULL:queue_now();
    hidden(shuffle_button,!q||!client.shuffle_capable);hidden(repeat_button,!q||!client.repeat_capable);
    if(!q) { hidden(like_button,true);return; }
    setting_look(shuffle_button,shuffle_dot,q->shuffle,setting_wait==CAT_SHUFFLE);
    setting_look(repeat_button,repeat_dot,q->repeat!=CAT_REPEAT_OFF,setting_wait==CAT_REPEAT);
    hidden(repeat_one,q->repeat!=CAT_REPEAT_TRACK);
    enabled(shuffle_button,can_setting(CAT_SHUFFLE));enabled(repeat_button,can_setting(CAT_REPEAT));
    bool like=client.save_capable&&q->has_saved;
    hidden(like_button,!like);
    if(like) {
        label_text(like_glyph,q->saved?"\xEF\x80\x84":"\xEF\x82\x8A");
        lv_obj_set_style_text_color(like_glyph,sp(q->saved?SP_GREEN:SP_TEXT),0);
        lv_obj_set_style_opa(like_button,setting_wait==CAT_SAVE?LV_OPA_60:LV_OPA_COVER,0);
        enabled(like_button,can_setting(CAT_SAVE));
    }
}
static void render_playing(bool np) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    hidden(now_panel,!np);
    art_show(now_image,now_glyph,np?art_find_now():NULL);
    if(!np) return;
    bool failed=playback_failed(), active=playback_active(p)&&!failed;
    /* between two queue items (a next/previous in flight, native's own skip or load) the last named track stays on
     * screen until native names the next one, instead of flashing a generic title and source */
    const cat_queue *qv=queue_view();
    bool moving=!failed&&(queue_wait!=CAT_STATUS||(qv&&qv->pending)||p->load_pending||!strcmp(p->phase,"loading"));
    if(named()&&!failed) {
        snprintf(held_title,sizeof held_title,"%s",named_title());snprintf(held_artist,sizeof held_artist,"%s",named_artist());
        snprintf(held_source,sizeof held_source,"%s",source_label());
    } else if(!moving) held_title[0]=held_artist[0]=held_source[0]=0;
    bool hold=!named()&&moving&&held_title[0];
    label_text(now_collapse_label,hold?held_source:source_label());
    label_text(now_title,named()?named_title():hold?held_title:failed?"Couldn't play this track":active?"Playing on DISC":playback_text());
    label_text(now_artist,named()?named_artist():hold?held_artist:active?"Track details unavailable":"");
    const char *state=named()||active?playback_text():"";
    const cat_queue *q=queue_view();
    if(queue_wait!=CAT_STATUS||(q&&q->pending)) state=queue_wait==CAT_QUEUE_PREVIOUS?"Going back...":"Skipping...";
    else if(q&&q->error[0]&&(!strcmp(state,"Playing")||!strcmp(state,"Paused")||!strcmp(state,"Stopped")||!strcmp(state,"Track ended")||!state[0]))
        state=queue_message(q->error);
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused")||!state[0];
    label_text(now_state,state);
    /* green only while something is in progress ("Loading track...", "Skipping..."); a failure in the error colour;
     * anything else (queue unavailable, stopped, ended) is plain secondary text */
    size_t n=strlen(state);bool progress=n>3&&!strcmp(state+n-3,"...");
    lv_obj_set_style_text_color(now_state,sp(failed?SP_DANGER:progress?SP_GREEN:SP_TEXT2),0);
    hidden(now_state,plain);hidden(now_artist,!plain);
    bool paused=!strcmp(p->phase,"paused");
    /* queue layout (N2): previous/next flank play/pause. Like Spotify there is no Stop on this surface: a local play
     * already ends Spotify with one fenced Stop (local hand-off), and the collapse header returns to the list. A native
     * without the queue keeps the legacy Stop / Play / List row. */
    bool queue=client.queue_capable&&!failed;
    /* between tracks with progression armed nothing can be paused, yet native may start audio by itself: the centre
     * button becomes Stop, which disarms it (the armed-gap contract in native/CONTRACT-queue.md) */
    /* not while a step is already under way (the user's next/previous, or native's own skip): that is not a pause */
    bool gap=queue&&queue_holds()&&!playback_active(p)&&!paused&&queue_wait==CAT_STATUS&&!(qv&&qv->pending);
    if(gap) { lv_obj_set_pos(stop_button,150,258);lv_obj_set_size(stop_button,60,60);lv_obj_set_style_bg_opa(stop_button,LV_OPA_COVER,0); }
    else { lv_obj_set_pos(stop_button,88,264);lv_obj_set_size(stop_button,48,48);lv_obj_set_style_bg_opa(stop_button,LV_OPA_TRANSP,0); }
    hidden(prev_button,!queue);hidden(next_button,!queue);
    enabled(prev_button,can_queue(CAT_QUEUE_PREVIOUS));enabled(next_button,can_queue(CAT_QUEUE_NEXT));
    hidden(stop_button,failed||(queue&&!gap));hidden(now_list,failed||queue);
    render_progress(failed||hold);   /* no new track's length under the held old title */
    render_settings(failed);
    /* a failed track offers Try again when its row is still on the current page, else the way back to the list */
    bool retry=failed&&retry_index()>=0;
    hidden(now_retry,!retry);hidden(now_back,!failed||retry);
    hidden(pause_button,failed||paused||gap);hidden(resume_button,failed||!paused||gap);
    enabled(pause_button,can_control(CAT_PAUSE));enabled(resume_button,can_control(CAT_RESUME));enabled(stop_button,can_control(CAT_STOP)&&!sw.active);
}
static void render(void) {
    const cat_state *s=&client.state;
    uint64_t now=sp_now_ms();
    if(valid) { ever_valid=true;invalid_since=0; } else if(!invalid_since) invalid_since=now?now:1;
    /* a brief poll miss keeps the last screen (actions disabled); a lasting one says so */
    bool offline=!valid&&(!ever_valid||now-invalid_since>=2000);
    bool auth=valid&&!s->grant_present;
    bool recovery=recovering();
    bool body=!auth&&!offline;
    if(sheet!=SHEET_NONE&&valid&&!s->grant_present&&!recovery) sheet=SHEET_NONE;   /* already signed out */
    /* an explicit open (Home card, launcher, pill) made before the first STATUS/queue view arrived waits for them
     * briefly instead of bouncing to Home; it ends as soon as something is showable or the grace runs out */
    if(open_grace&&(now_showable()||now>=open_grace)) open_grace=0;
    if(view==VIEW_PLAYING&&!now_showable()&&!open_grace&&!(cat_busy(&client)&&client.command==CAT_SELECT)) view=playing_return==VIEW_PLAYING?VIEW_HOME:playing_return;
    hidden(auth_panel,!(auth||offline));
    hidden(playback_label,!recovery);hidden(recovery_stop,!recovery);hidden(recovery_signout,!recovery);
    enabled(recovery_stop,can_control(CAT_STOP));enabled(recovery_signout,can_logout());
    if(auth||offline) {
        const char *title="Restoring Spotify", *hint="Opening the sign-in saved\non this DISC";
        if(offline) { title=cat_busy(&client)?"Connecting to Spotify":"Spotify isn't responding";hint=cat_busy(&client)?"Using the sign-in saved\non this DISC":"Retrying automatically"; }
        else if(recovery) { title="Reconnecting Spotify";hint="Saved sign-in will retry\nautomatically"; }
        else if(!strcmp(s->phase,"signed_out")) { title="Listen on DISC";hint="Sign in once with a phone or\ncomputer. DISC remembers you."; }
        else if(!strcmp(s->phase,"requesting_code")) { title="Getting a sign-in code...";hint="Please wait"; }
        else if(!strcmp(s->phase,"awaiting_user")) {
            title=s->authorization.cancelable?"Pair your Spotify account":"Ending sign-in...";
            hint=s->authorization.cancelable?"On your phone or computer,\nopen the link below":"Please wait";
        } else if(!strcmp(s->phase,"authenticating")) { title=s->authorization.cancelable?"Signing in...":"Ending sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"saving")) { title="Saving sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"canceled")) { title="Sign-in canceled";hint="Start again when you're ready"; }
        else if(!strcmp(s->phase,"expired")) { title="Sign-in code expired";hint="Get a new code to try again"; }
        else if(!strcmp(s->phase,"denied")) { title="Sign-in declined";hint="Start again when you're ready"; }
        else if(!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->error,"vault_failed")) { title="Saved sign-in needs recovery";hint="Restart Spotify to check\nsaved sign-in"; }
        else if(s->error[0]) { title="Sign-in unavailable";hint="Try again when you're ready"; }
        else if(!strcmp(s->phase,"signing_out")) { title="Signing out...";hint="Please wait"; }
        label_text(auth_title,title);label_text(auth_hint,hint);
    }
    bool display_code=visible&&auth&&awaiting_code()&&shown_code[0]&&code_deadline>now;
    if(!display_code&&shown_code[0]) clear_code();
    hidden(auth_code_box,!display_code);hidden(auth_time,!display_code);
    if(display_code) {
        uint64_t seconds=(code_deadline-now)/1000;char remaining[48];
        snprintf(remaining,sizeof remaining,"Expires in %u:%02u",(unsigned)(seconds/60),(unsigned)(seconds%60));label_text(auth_time,remaining);
        /* shown the way people type it: no scheme, no www. (the native URL is unchanged on the wire) */
        const char *url=client.state.authorization.phone_url;
        if(!strncmp(url,"https://",8)) url+=8; else if(!strncmp(url,"http://",7)) url+=7;
        if(!strncmp(url,"www.",4)) url+=4;
        label_text(auth_hint,url);
    }
    hidden(sign_in,!auth||!can_enroll());enabled(sign_in,can_enroll());
    hidden(cancel_auth,!auth||!can_cancel_auth());enabled(cancel_auth,can_cancel_auth());
    label_text(playback_label,playback_text());

    bool home_view=body&&view==VIEW_HOME, in_list=body&&view==VIEW_LIST, np=body&&view==VIEW_PLAYING;
    bool showable=now_showable();
    hidden(back_button,np);hidden(header_logo,np||auth||offline);   /* sign-in/offline screens carry their own large logo */
    hidden(list,!in_list);fades_update();
    render_home(home_view,showable);
    render_list(in_list);
    render_playing(np);
    hidden(pill,!in_list||!showable||sheet!=SHEET_NONE);
    label_text(pill_text,sw.active?"Switching...":named()?named_title():playback_text());

    hidden(sheet_panel,sheet==SHEET_NONE);hidden(sheet_account,sheet!=SHEET_ACCOUNT);hidden(sheet_confirm,sheet!=SHEET_CONFIRM);
    if(sheet!=SHEET_NONE) lv_obj_move_foreground(sheet_panel);
    enabled(account_signout,can_logout());enabled(confirm_signout,can_logout());
    art_in_list=in_list;art_np=np;art_home=home_view&&showable;art_schedule();
    publish_home();
    if(spotify_keyboard_active()) { if(auth) keyboard_close(); else keyboard_sync(); }   /* signed out under it: nothing to search */
}

