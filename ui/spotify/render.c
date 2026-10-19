/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: rendering: every view from the current client state.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- rendering ---------------- */
static const char *loading_text(void) {
    cat_command c=catalog_request()?client.command:CAT_STATUS;
    if(filtering&&(c==CAT_LIBRARY_FILTER||last_library==CAT_LIBRARY_FILTER))
        return root_kind==ROOT_LIKED?"Searching liked songs...":root_kind==ROOT_ALBUMS?"Searching albums...":"Searching playlists...";
    if(c==CAT_SEARCH||(c==CAT_STATUS&&root_kind==ROOT_SEARCH)) return "Searching...";
    if(c==CAT_SAVED_TRACKS||(c==CAT_STATUS&&root_kind==ROOT_LIKED)) return "Loading liked songs...";
    if(c==CAT_LIBRARY_OPEN||last_library==CAT_LIBRARY_OPEN) return root_kind==ROOT_ALBUMS?"Opening album...":"Opening playlist...";
    if(c==CAT_LIBRARY_NEXT||last_library==CAT_LIBRARY_NEXT) return "Loading more...";
    if(c==CAT_LIBRARY_BACK||last_library==CAT_LIBRARY_BACK) return "Going back...";
    if(root_kind==ROOT_RECENT) return "Loading recently played...";
    if(root_kind==ROOT_SEARCH) return "Searching...";
    return root_kind==ROOT_ALBUMS?"Loading albums...":"Loading playlists...";
}
static bool list_loading(void) {
    const cat_state *s=&client.state;
    return catalog_request()||(s->busy&&(!strcmp(s->phase,"searching")||!strcmp(s->phase,"library_loading")));
}
typedef enum { CARD_NONE, CARD_RETRY, CARD_CONTINUE } card_action;
/* "Nothing loaded yet": the open list has no window of its own (e.g. a fresh sign-in epoch after idle wake).
 * The list asks native for its root once by itself, read-only: never a Select, control or replayed action. */
static bool nothing_loaded;
static uint64_t reloaded_serial;
static char reloaded_instance[33];
/* The list's single answer when it has no rows to show: loading, error, empty, still scanning. */
static bool list_card(const char **text,card_action *action) {
    const cat_state *s=&client.state;const cat_library *l=library();*action=CARD_NONE;nothing_loaded=false;
    if(!valid) { *text=cat_busy(&client)?"Connecting to Spotify...":"Spotify isn't responding.\nRetrying automatically";return true; }
    if(back_pending.active) { *text="Going back...";return true; }   /* Back waits for the list to settle, then goes up */
    if(list_loading()) { *text=loading_text();return true; }
    if(s->busy&&!strcmp(s->phase,"signing_out")) { *text="Signing out...";return true; }
    if(retained_window()) return false;                     /* rows stay, the error sits above them */
    if(s->error[0]) {
        *text=message(s->error);
        if(strcmp(s->error,"playback_failed")&&strcmp(s->error,"library_limit")) *action=CARD_RETRY;
        return true;
    }
    if(library_root()&&list_refusal[0]&&!family_ok()) { *text=message(list_refusal);*action=strcmp(list_refusal,"invalid_request")?CARD_RETRY:CARD_NONE;return true; }
    if(!family_ok()) {
        if(s->busy||s->load_queued) { *text="Please wait";return true; }
        *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
    }
    unsigned rows_here=containers()?l->entry_count:s->count;
    if(rows_here) return false;
    if(l->present&&l->scanning) { *text="Still scanning your library";*action=CARD_CONTINUE;return true; }
    if(filter_window()&&!s->offset) {   /* a search inside the list that matched nothing (a successful empty window) */
        *text=root_kind==ROOT_LIKED?"No liked songs match\nthis search":root_kind==ROOT_ALBUMS?"No saved albums match\nthis search":"No playlists match\nthis search";
        return true;
    }
    if(l->present&&s->offset) { *text="End of list";return true; }   /* the end of this scan, not an empty library */
    if(l->present&&root_kind==ROOT_SEARCH) {   /* a search category, artist page or result, never "saved" wording */
        const char *v=l->view;
        *text=!strcmp(v,"tracks")?"No songs found":!strcmp(v,"artists")?"No artists found":!strcmp(v,"albums")?"No albums found":
              !strcmp(v,"playlists")?"No playlists found":"Nothing found.\nTry another search";
        return true;
    }
    if(l->present&&root_kind==ROOT_RECENT) { *text="Nothing played yet.\nSongs you play on\nthis DISC show up here";return true; }
    if(l->present) {
        *text=!strcmp(l->view,"albums")?"No saved albums yet.\nAlbums you save in Spotify\nshow up here":
              !strcmp(l->view,"playlists")?"No playlists yet":
              !strcmp(l->view,"album")?"No playable songs\non this album":"This playlist is empty";
        return true;
    }
    if(!strcmp(s->phase,"ready")) { *text=root_kind==ROOT_LIKED?"No liked songs yet":"No songs found.\nTry another search";return true; }
    if(s->busy||s->load_queued) { *text="Please wait";return true; }
    *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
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
        if(!present) { long_mode(titles[i],LV_LABEL_LONG_DOT);long_mode(subtitles[i],LV_LABEL_LONG_DOT);continue; }   /* no hidden marquee */
        const char *title,*sub;
        const char *glyph_text=LV_SYMBOL_AUDIO;bool round=false;char initial[2]="?";
        if(box) {
            const cat_entry *e=&l->entries[i];const char *k=e->kind;
            /* v8.2 entry kinds: categories (tracks/artists/albums/playlists), artist, album, playlist, track */
            bool artist=!strcmp(k,"artist"),album=!strcmp(k,"album")||!strcmp(k,"albums"),track=!strcmp(k,"track")||!strcmp(k,"tracks");
            title=e->title[0]?e->title:artist?"Unknown artist":album?"Untitled album":track?"Untitled":"Untitled playlist";
            sub=e->artist[0]?e->artist:artist?"Artist":album?"Album":track?"Song":!strcmp(k,"playlist")||!strcmp(k,"playlists")?"Playlist":"";
            if(!strcmp(k,"tracks")||!strcmp(k,"artists")||!strcmp(k,"albums")||!strcmp(k,"playlists")) sub="";   /* a category row */
            round=artist||!strcmp(k,"artists");
            if(artist) { unsigned char c=(unsigned char)title[0];initial[0]=(char)(c<128&&c>='a'&&c<='z'?c-32:c<128&&c>' '?c:'?');glyph_text=initial; }
            else if(!strcmp(k,"artists")) glyph_text="A";
            else glyph_text=album?LV_SYMBOL_IMAGE:track?LV_SYMBOL_AUDIO:LV_SYMBOL_LIST;
            enabled(rows[i],can_open(i));
        } else {
            title=s->tracks[i].title[0]?s->tracks[i].title:"Untitled";
            sub=sw.active&&sw.index==i?"Starting...":s->tracks[i].artist;
            enabled(rows[i],selectable||switchable);
        }
        label_text(titles[i],title);label_text(subtitles[i],sub);
        /* a one-line row (a category) centres its title; two-line rows keep the title above the subtitle */
        int th=lv_font_get_line_height(lv_obj_get_style_text_font(titles[i],0)),sh=lv_font_get_line_height(lv_obj_get_style_text_font(subtitles[i],0));
        lv_obj_set_y(titles[i],sub[0]?(ROW_H-th-sh-2)/2:(ROW_H-th)/2);hidden(subtitles[i],!sub[0]);
        label_text(row_glyphs[i],glyph_text);
        style_num(lv_obj_get_parent(row_glyphs[i]),LV_STYLE_RADIUS,round?LV_RADIUS_CIRCLE:R_ART,0);   /* artists are round, as in Spotify */
        hidden(chevrons[i],!box);
        lv_obj_set_width(titles[i],box?COL_W-60-34:COL_W-60-12);lv_obj_set_width(subtitles[i],box?COL_W-60-34:COL_W-60-12);
        long_mode(titles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
        long_mode(subtitles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
    }
}
/* continuity across windows: forward lands on the first new row (past the header and Previous), back on the last; native's
 * Back window where the user left it */
static int scroll_after_page;
static int32_t scroll_restore_y=-1;
static void place_after_page(unsigned count) {
    if(scroll_restore_y>=0&&count) {
        lv_obj_update_layout(list);lv_obj_scroll_to_y(list,scroll_restore_y,LV_ANIM_OFF);
        scroll_restore_y=-1;scroll_after_page=0;return;
    }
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
        &&(!strcmp(l->view,"album")||!strcmp(l->view,"playlist"));
}
static bool head_cover_wanted(void) {
    return context_header()&&list&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN)&&lv_obj_get_scroll_y(list)<68;
}
static void render_context_head(bool listing) {
    bool on=listing&&context_header();
    int line=ui_face(16)->line_height;
    hidden(head_cover,!on);hidden(head_play,!on);hidden(head_sub,!on);
    hidden(head_shuffle,!on||!client.shuffle_capable);
    /* compact: cover left, name beside it, Play/Shuffle below, so the first tracks still show under the header; a later
     * window (or an empty album) keeps just the name, centred */
    lv_obj_set_pos(head_title,on?82:8,on?12:4);lv_obj_set_width(head_title,on?COL_W-90:COL_W-16);
    lv_obj_set_pos(head_sub,82,16+line);lv_obj_set_width(head_sub,COL_W-90);
    text_align(head_title,on?LV_TEXT_ALIGN_LEFT:LV_TEXT_ALIGN_CENTER);
    text_align(head_sub,LV_TEXT_ALIGN_LEFT);
    lv_obj_set_height(list_head,on?120:line+12);
    lv_obj_set_x(head_play,client.shuffle_capable?8:(COL_W-116)/2);   /* alone, Play is centred */
    art_show(head_image,head_glyph,on?art_find_context():NULL);
    if(!on) return;
    bool can=client.state.count&&(can_select()||can_switch());
    enabled(head_play,can);enabled(head_shuffle,can);
}
/* the list header: "< Title", centred as a group on the glass, the title truncated to the band's width */
static void header_title(bool on,const char *title) {
    hidden(title_back,!on);
    if(!on) return;
    label_text(title_label,title);
    const lv_font_t *font=lv_obj_get_style_text_font(title_label,0),*chevron=lv_obj_get_style_text_font(title_chevron,0);
    int32_t cw=lv_text_get_width(LV_SYMBOL_LEFT,strlen(LV_SYMBOL_LEFT),chevron,0);
    int32_t tw=lv_text_get_width(title,(uint32_t)strlen(title),font,0),room=TITLE_MAX_W-2*TITLE_PAD-cw-TITLE_GAP;
    if(tw>room) tw=room;
    int32_t width=2*TITLE_PAD+cw+TITLE_GAP+tw;
    lv_obj_set_size(title_label,tw,font->line_height);
    lv_obj_set_pos(title_back,180-width/2,TITLE_Y);lv_obj_set_width(title_back,width);
    align_at(title_chevron,LV_ALIGN_LEFT_MID,TITLE_PAD,0);align_at(title_label,LV_ALIGN_LEFT_MID,TITLE_PAD+cw+TITLE_GAP,0);
}
/* the section this list belongs to; an open album/playlist names itself in its own compact header below */
static const char *list_title(void) {
    const cat_library *l=library();
    if(root_kind==ROOT_ALBUMS) return "Albums";
    if(root_kind==ROOT_PLAYLISTS) return "Playlists";
    if(root_kind==ROOT_RECENT) return "Recently played";
    if(root_kind==ROOT_LIKED) return "Liked Songs";
    /* categorized search: name the category or artist */
    if(search_lib&&l->present&&family_ok()&&strcmp(l->view,"search")&&strcmp(l->view,"album")&&strcmp(l->view,"playlist")) {
        const char *v=l->view;
        return l->title[0]?l->title:!strcmp(v,"tracks")?"Songs":!strcmp(v,"artists")?"Artists":!strcmp(v,"albums")?"Albums":!strcmp(v,"playlists")?"Playlists":"Search";
    }
    return "Search";
}
/* v8.5: the search pill of Liked Songs, Albums and Playlists (only from a native that advertised filter), on the root
 * and on its matches, never inside an opened album or playlist */
static void render_filter(bool in_list) {
    const cat_library *l=library();
    bool inside=l->present&&family_ok()&&(!strcmp(l->view,"album")||!strcmp(l->view,"playlist"));
    bool on=in_list&&client.filter_capable&&filter_root_name()&&!inside;
    hidden(filter_row,!on);
    if(!on) return;
    enabled(filter_row,can_act());
    label_text(filter_text,filtering?filter_query:filter_hint());
    text_color(filter_text,filtering?SP_TEXT:SP_TEXT2);
    lv_obj_set_width(filter_text,FILTER_W-48-(filtering?44:18));
    hidden(filter_clear_button,!filtering);enabled(filter_clear_button,can_act());
}
static void render_list(bool in_list) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(valid&&page_visible&&(!rendered||rendered_generation!=s->generation)) {
        memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);peek_stop();
        lv_obj_scroll_to_y(list,0,LV_ANIM_OFF); rendered_generation=s->generation; rendered=true;
        scroll_after_page=page_direction;page_direction=0;scroll_restore_y=-1;
        /* an opened level arrived: remember where its parent was; native's Back window: go back there */
        if(open_pending&&!s->error[0]&&l->present&&l->can_back&&last_library==CAT_LIBRARY_OPEN) {
            if(back_levels==BACK_LEVELS) { memmove(back_scroll,back_scroll+1,sizeof back_scroll-sizeof *back_scroll);back_levels--; }
            back_scroll[back_levels++]=open_scroll;
        }
        open_pending=false;
        if(restore_scroll>=0&&!s->error[0]&&containers()&&last_library==CAT_LIBRARY_BACK) { scroll_restore_y=restore_scroll;restore_scroll=-1; }
    }
    /* the white query pill heads the search root; inside a category/artist/album the list title names it instead */
    bool search=in_list&&root_kind==ROOT_SEARCH&&(!search_lib||!l->present||!family_ok()||!strcmp(l->view,"search"));
    hidden(query_row,!search);enabled(query_row,can_act());
    /* an open album/playlist (a track context with a library title) heads its own rows; nothing else does */
    bool context=in_list&&l->present&&family_ok()&&!containers()&&(!strcmp(l->view,"album")||!strcmp(l->view,"playlist"));
    hidden(list_head,!context);
    header_title(in_list,list_title());
    render_filter(in_list);
    const char *card_text=NULL;card_action action=CARD_NONE;
    bool card=in_list&&list_card(&card_text,&action);
    hidden(state_card,!card);
    /* the card replaces the rows: it shows at the top, never off-screen below where the rows were scrolled (the parent's
     * position is kept for Back in back_scroll) */
    if(card&&lv_obj_get_scroll_y(list)) lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);
    if(card) {
        label_text(state_label,card_text);
        bool trouble=!valid||(client.state.error[0]&&strcmp(client.state.error,"library_limit"))||list_refusal[0];   /* an error, not an answer */
        text_color(state_label,trouble&&action==CARD_RETRY?SP_DANGER:SP_TEXT2);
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
    if(listing&&retained_window()) note=!strcmp(s->error,"playback_failed")?"Couldn't play. Tap to retry":message(s->error);
    else if(listing&&count&&!box&&!can_select()&&!can_switch()&&!sw.active) {
        if(playback_failed()) note="Playback unavailable right now";
        else if(s->playback.load_pending||s->load_queued||!strcmp(s->playback.phase,"loading")) note="Wait for the track to start";
    }
    hidden(note_label,!note);if(note) label_text(note_label,note);
    text_color(note_label,note&&retained_window()?SP_DANGER:SP_TEXT2);
    hidden(retry_row,!(listing&&retained_window()&&strcmp(s->error,"library_limit")&&strcmp(s->error,"playback_failed")));
    enabled(retry_row,can_act());
    bool lib=library_root();
    bool show_previous=lib?(in_list&&!list_loading()&&valid&&family_ok()&&l->present&&l->can_previous&&(listing||card)):(listing&&s->paging_qualified&&s->offset>=page_rows());
    hidden(previous,!show_previous);enabled(previous,can_page(false));
    bool show_next=listing&&count&&(lib?s->has_more:(s->paging_qualified&&s->has_more));
    hidden(next,!show_next);enabled(next,can_page(true));
    if(listing) place_after_page(count);
    /* a fixed menu (search categories, an artist's Top tracks / Albums) has no "end": only real lists say so */
    bool menu=root_kind==ROOT_SEARCH&&search_lib&&l->present&&(!strcmp(l->view,"search")||!strcmp(l->view,"artist"));
    hidden(footer_label,!(listing&&count&&!s->has_more&&!menu));
    if(listing&&count) { char first[32];snprintf(first,sizeof first,"Showing the first %u",page_rows());label_text(footer_label,lib||s->paging_qualified?"End of list":first); }
    if(context) {
        bool album=!strcmp(l->view,"album");
        label_text(head_title,l->title[0]?l->title:album?"Album":"Playlist");
        long_mode(head_title,LV_LABEL_LONG_DOT);   /* the compact header has no room for a marquee (#39) */
        label_text(head_sub,album?"Album":"Playlist");
    }
}
static void render_home(bool home_view,bool showable) {
    const cat_state *s=&client.state;
    hidden(home,!home_view);
    art_show(card_image,card_note,home_view&&showable?art_find_now():NULL);
    if(!home_view) return;
    bool action=can_act();
    enabled(home_search,action);enabled(home_liked,action);enabled(home_albums,action);enabled(home_playlists,action);
    enabled(home_settings,!logout_pending);   /* the page is the UI's own; its account entry checks sign-out itself */
    /* Recently played only from a native that keeps it; alone, Settings is centred */
    hidden(home_recent,!client.recent_capable);enabled(home_recent,action);
    lv_obj_set_x(home_settings,client.recent_capable?184:143);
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
    /* just after a seek, show where the user asked until native's own position gets there */
    if(seek_hold_until&&seek_generation==client.state.playback.generation&&sp_now_ms()<seek_hold_until) {
        uint64_t d=*at>seek_target_ms?*at-seek_target_ms:seek_target_ms-*at;
        if(d>1500) *at=seek_target_ms; else seek_hold_until=0;
    }
    return true;
}
static void render_progress(bool failed) {
    const cat_playback *p=&client.state.playback;uint64_t at=0,length=0;
    bool known=!failed&&(playback_active(p)||!strcmp(p->phase,"paused"))&&progress_numbers(&at,&length);
    hidden(now_ring,!known);hidden(now_time,!known);
    if(known&&client.seek_capable) lv_obj_add_flag(now_ring,LV_OBJ_FLAG_CLICKABLE); else lv_obj_remove_flag(now_ring,LV_OBJ_FLAG_CLICKABLE);   /* the ring is the scrubber */
    /* a poll under the finger: the position or length became unknown, or another track plays: the scrub ends here */
    uint64_t scrub_len;
    if(scrubbing&&(!known||!scrub_current(&scrub_len))) scrub_end(false);
    if(!known||scrubbing) return;   /* while a finger scrubs, the ring and time follow the finger */
    lv_arc_set_value(now_ring,(int32_t)(at*1000u/length));
    char a[16],b[16],text[40];clock_text(a,sizeof a,at);clock_text(b,sizeof b,length);
    snprintf(text,sizeof text,"%s / %s",a,b);label_text(now_time,text);
}
static void setting_look(lv_obj_t *button,lv_obj_t *dot,bool on,bool pending) {
    text_color(lv_obj_get_child(button,0),on?SP_GREEN:SP_TEXT);
    hidden(dot,!on);style_num(button,LV_STYLE_OPA,pending?LV_OPA_60:LV_OPA_COVER,0);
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
        text_color(like_glyph,q->saved?SP_GREEN:SP_TEXT);
        style_num(like_button,LV_STYLE_OPA,setting_wait==CAT_SAVE?LV_OPA_60:LV_OPA_COVER,0);
        enabled(like_button,can_setting(CAT_SAVE));
    }
}
static void render_playing(bool np) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    hidden(now_panel,!np);
    /* the title marquee is an endless LVGL animation, and any running animation keeps main.c at 5 ms sleeps: it runs only
     * while Now Playing is on the glass */
    long_mode(now_title,np&&!dimmed?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);   /* dimmed: nobody reads it */
    /* Settings' full-circle look: the darkened 360 px decode behind everything. Until it arrives (or if it failed) the
     * square cover shows: the 148 px one stretched 2.4x over the glass was a full-screen transform on every repaint */
    art_entry *backdrop=np&&album_art==ART_CIRCLE?art_find_now_side(360):NULL;
    bool full=backdrop!=NULL;
    art_show(now_backdrop,NULL,backdrop);
    hidden(now_cover,full);
    art_show(now_image,now_glyph,np&&!full?art_find_now_side(148):NULL);
    /* the ring's track: dark grey on black, a translucent white over art */
    style_color(now_ring,LV_STYLE_ARC_COLOR,sp(full?SP_TEXT:SP_RAISED),LV_PART_MAIN);style_num(now_ring,LV_STYLE_ARC_OPA,full?LV_OPA_30:LV_OPA_COVER,LV_PART_MAIN);
    if(!np) return;
    bool failed=playback_failed()&&!s->reconnecting, active=playback_active(p)&&!failed;
    /* between two queue items (a next/previous in flight, native's own skip or load) the last named track stays on
     * screen until native names the next one, instead of flashing a generic title and source */
    const cat_queue *qv=queue_view();
    bool moving=s->reconnecting||(!failed&&(queue_wait!=CAT_STATUS||(qv&&qv->pending)||p->load_pending||!strcmp(p->phase,"loading")));
    if(named()&&!failed) {
        snprintf(held_title,sizeof held_title,"%s",named_title());snprintf(held_artist,sizeof held_artist,"%s",named_artist());
    } else if(!moving) held_title[0]=held_artist[0]=0;
    bool hold=!named()&&moving&&held_title[0];
    label_text(now_title,named()?named_title():hold?held_title:s->reconnecting?"":failed?"Couldn't play this track":active?"Playing on DISC":playback_text());
    label_text(now_artist,named()?named_artist():hold?held_artist:active?"Track details unavailable":"");
    const char *state=s->reconnecting||named()||active?playback_text():"";
    const cat_queue *q=queue_view();
    if(queue_wait!=CAT_STATUS||(q&&q->pending)) state=queue_wait==CAT_QUEUE_PREVIOUS?"Going back...":"Skipping...";
    else if(q&&q->error[0]&&(!strcmp(state,"Playing")||!strcmp(state,"Paused")||!strcmp(state,"Stopped")||!strcmp(state,"Track ended")||!state[0]))
        state=queue_message(q->error);
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused")||!state[0];
    label_text(now_state,state);
    /* green only while something is in progress ("Loading track...", "Skipping..."); a failure in the error colour;
     * anything else (queue unavailable, stopped, ended) is plain secondary text */
    size_t n=strlen(state);bool progress=n>3&&!strcmp(state+n-3,"...");
    text_color(now_state,failed?SP_DANGER:progress?SP_GREEN:SP_TEXT2);
    hidden(now_state,plain);hidden(now_artist,!plain);
    bool paused=!strcmp(p->phase,"paused");
    /* queue layout (N2): previous/next flank play/pause. Like Spotify there is no Stop on this surface: a local play
     * already ends Spotify with one fenced Stop (local hand-off), and the collapse chevron returns to the list. A native
     * without the queue keeps the legacy Stop / Play / List row. */
    bool queue=client.queue_capable&&!failed;
    /* between tracks with progression armed nothing can be paused, yet native may start audio by itself: the centre
     * button becomes Stop, which disarms it (the armed-gap contract in native/CONTRACT-queue.md) */
    /* not while a step is already under way (the user's next/previous, or native's own skip): that is not a pause */
    bool gap=!s->reconnecting&&(queue&&queue_holds()&&!playback_active(p)&&!paused&&queue_wait==CAT_STATUS&&!(qv&&qv->pending));
    if(gap) { lv_obj_set_pos(stop_button,NP_PRIMARY_X,NP_ROW_Y);lv_obj_set_size(stop_button,TARGET_P,TARGET_P);style_num(stop_button,LV_STYLE_BG_OPA,LV_OPA_COVER,0); }
    else { lv_obj_set_pos(stop_button,NP_LEFT_X-TARGET_S/2,NP_ROW_Y+(TARGET_P-TARGET_S)/2);lv_obj_set_size(stop_button,TARGET_S,TARGET_S);style_num(stop_button,LV_STYLE_BG_OPA,LV_OPA_TRANSP,0); }
    text_font(lv_obj_get_child(stop_button,0),gap?ICON_P:ICON_S);
    hidden(prev_button,!queue||s->reconnecting);hidden(next_button,!queue||s->reconnecting);
    enabled(prev_button,can_queue(CAT_QUEUE_PREVIOUS));enabled(next_button,can_queue(CAT_QUEUE_NEXT));
    hidden(stop_button,failed||(queue&&!gap&&!s->reconnecting));hidden(now_list,failed||(queue&&!s->reconnecting));
    /* no new track's length under the held old title; while reconnecting the position is frozen, so no ring or time
     * (a frozen green arc reads as a hung player and must not be scrubbed, #51) */
    render_progress(failed||hold||s->reconnecting);
    render_settings(failed);
    /* the end fades only while the title is too long and scrolls */
    const char *tt=lv_label_get_text(now_title);
    bool scrolls=lv_text_get_width(tt,(uint32_t)strlen(tt),lv_obj_get_style_text_font(now_title,0),0)>lv_obj_get_width(now_title);
    hidden(title_fade_l,!scrolls||full);hidden(title_fade_r,!scrolls||full);   /* black fades would read as bars over art */
    hidden(lyrics_button,!client.lyrics_capable||failed||!(active||paused));
    /* a failed track offers Try again when its row is still on the current page, else the way back to the list */
    bool retry=failed&&retry_index()>=0;
    hidden(now_retry,!retry);hidden(now_back,!failed||retry);
    hidden(pause_button,failed||paused||gap);hidden(resume_button,failed||!paused||gap);
    enabled(pause_button,can_control(CAT_PAUSE));enabled(resume_button,can_control(CAT_RESUME));enabled(stop_button,can_control(CAT_STOP)&&!sw.active);
}
static unsigned render_calls;   /* every render() (host tests count them per poll) */
static void render(void) {
    const cat_state *s=&client.state;render_calls++;
    uint64_t now=sp_now_ms();
    if(valid) { ever_valid=true;invalid_since=0; } else if(!invalid_since) invalid_since=now?now:1;
    /* a brief poll miss keeps the last screen (actions disabled); a lasting one says so */
    bool offline=!valid&&(!ever_valid||now-invalid_since>=2000);
    /* that brief miss keeps a sign-in or recovery screen too, never a flash of the library behind it */
    bool held=!valid&&!offline;
    bool auth=(valid||held)&&!s->grant_present&&!s->reconnecting;
    bool recovery=recovering()||(held&&recovery_shape());
    static bool retry_seen, restart_seen;   /* recovery_retry as last pinned (a miss drops the capability until INFO); a restart error */
    /* a pair code that could not be fetched (kept through a brief miss): said, with Try again */
    bool trouble=auth&&code_failures&&!shown_code[0]&&!strcmp(s->authorization.phase,"awaiting_user")&&s->authorization.cancelable;
    if(valid) retry_seen=client.recovery_retry_capable;
    /* v8.7: a refused or unsaved sign-in that native erases or replaces without a restart (auth_recovery as last pinned:
     * a brief miss drops the capability until INFO, and must not flash the legacy Restart screen) */
    static bool erase_seen;
    if(valid) erase_seen=client.auth_recovery_capable;
    const char *why=auth&&!recovery?refusal():NULL;
    bool erase=auth&&!recovery&&(why||(erase_seen&&vault_trouble()));
    bool body=!auth&&!offline;
    /* already signed out; the Sign out confirm of a refused sign-in (v8.7, nothing granted) stays */
    if(sheet!=SHEET_NONE&&valid&&!s->grant_present&&!recovery&&!(sheet==SHEET_CONFIRM&&erasable())) sheet=SHEET_NONE;
    /* an explicit open (Home card, launcher, pill) made before the first STATUS/queue view arrived waits for them
     * briefly instead of bouncing to Home; it ends as soon as something is showable or the grace runs out */
    if(open_grace&&(now_showable()||now>=open_grace)) open_grace=0;
    /* nothing to sing along to, nothing playing: fall back, but not on a brief miss (the last screen holds) */
    if(view==VIEW_LYRICS&&!now_showable()&&!held) view=VIEW_PLAYING;
    if(view==VIEW_PLAYING&&!now_showable()&&!open_grace&&!held&&!(cat_busy(&client)&&client.command==CAT_SELECT)) view=playing_return==VIEW_PLAYING?VIEW_HOME:playing_return;
    hidden(auth_panel,!(auth||offline));
    /* Stop only while there is a track being restored (native Stop then cancels that restore); otherwise Try again, or
     * Wi-Fi while the link is down. A native without recovery_retry keeps Sign out alone. */
    const cat_playback *rp=&s->playback;
    bool restoring=recovery&&(s->reconnecting||rp->sink_running||rp->load_pending||!strcmp(rp->phase,"loading")||!strcmp(rp->phase,"playing")||!strcmp(rp->phase,"paused"));
    /* the Wi-Fi link (getifaddrs) is read only while a screen that talks about it is up */
    bool link=!(auth||offline||recovery)||wifi_link(), no_link=!link, left=restoring||(recovery&&(no_link||retry_seen));
    hidden(playback_label,!restoring);hidden(recovery_stop,!restoring);hidden(recovery_signout,!recovery);
    hidden(recovery_wifi,!recovery||restoring||!no_link);hidden(recovery_retry,!recovery||restoring||no_link||!retry_seen);
    style_num(recovery_signout,LV_STYLE_X,left?RECOVERY_RIGHT_X:RECOVERY_ALONE_X,0);
    enabled(recovery_stop,can_control(CAT_STOP));enabled(recovery_signout,can_logout());enabled(recovery_retry,can_recovery_retry());
    if(auth||offline) {
        const char *title="Restoring Spotify", *hint="Opening the sign-in saved\non this DISC";
        if(offline) { title=cat_busy(&client)?"Connecting to Spotify":"Spotify isn't responding";hint=cat_busy(&client)?"Using the sign-in saved\non this DISC":"Retrying automatically"; }
        else if(recovery) {
            /* what native is doing: no Wi-Fi (the link, or native has no route yet), a backoff counting down, an attempt */
            const cat_recovery *r=&s->recovery;static char retry_text[64];
            title="Reconnecting Spotify";
            if(no_link) hint="Waiting for Wi-Fi...\nYour sign-in is saved";
            else if(r->present&&r->waiting_for_network) hint="Waiting for the internet...\nYour sign-in is saved";   /* linked, no route yet */
            else if(r->present&&r->retry_in_ms) {
                snprintf(retry_text,sizeof retry_text,"Couldn't reach Spotify.\nTrying again in %u s",(unsigned)((r->retry_in_ms+999)/1000));hint=retry_text;
            } else hint=r->present||retry_seen?"Connecting with your\nsaved sign-in...":"Saved sign-in will retry\nautomatically";
        }
        else if(why) {
            /* v8.7: native refused the saved sign-in and says why; each screen has its way on */
            if(!strcmp(why,"premium_required")) { title="Spotify Premium needed";hint="Playing music on DISC needs\na Premium account"; }
            else if(!strcmp(why,"credentials_refused")) { title="Signed out";hint="Your saved sign-in was\nremoved or has expired"; }
            else if(!strcmp(why,"client_banned")) { title="Spotify can't be reached\nfrom DISC right now";hint="Your account is fine. Try later."; }
            else if(!strcmp(why,"logout_failed")) { title="Couldn't sign out";hint="Your sign-in is still on\nthis DISC. Try again."; }
            else { title="Couldn't sign in";hint="Spotify didn't accept the\nsaved sign-in on this DISC"; }
        }
        else if(!strcmp(s->phase,"signed_out")) { title="Listen on DISC";hint="Sign in once with a phone or\ncomputer. DISC remembers you."; }
        else if(!strcmp(s->phase,"requesting_code")) { title="Getting a sign-in code...";hint="Please wait"; }
        else if(!strcmp(s->phase,"awaiting_user")) {
            /* the link and code show together (below); until the code is here nothing asks the user to open a link */
            static char pair_text[64];
            if(!s->authorization.cancelable) { title="Ending sign-in...";hint="Please wait"; }
            else if(trouble) {
                title="Couldn't get a sign-in code";
                if(cat_busy(&client)&&client.command==CAT_PAIRING) hint="Trying again...";
                else if(code_retry_at>now) {
                    snprintf(pair_text,sizeof pair_text,"Spotify didn't send one.\nTrying again in %u s",(unsigned)((code_retry_at-now+999)/1000));hint=pair_text;
                } else hint="Trying again...";
            } else { title="Pair your Spotify account";hint="Getting your code..."; }
        } else if(!strcmp(s->phase,"authenticating")) { title=s->authorization.cancelable?"Signing in...":"Ending sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"saving")) { title="Saving sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"canceled")) { title="Sign-in canceled";hint="Sign in again when\nyou're ready"; }
        else if(!strcmp(s->phase,"expired")) { title="Sign-in code expired";hint="Codes last a few minutes.\nGet a new one to sign in."; }
        else if(!strcmp(s->phase,"denied")) { title="Sign-in declined";hint="Sign in again when\nyou're ready"; }
        else if(!strcmp(s->error,"authorization_failed")&&can_enroll()) { title="Sign-in didn't work";hint="Get a new code and\ntry again"; }
        else if(!strcmp(s->error,"setup_required")) { title="Listen on DISC";hint="Sign in once with a phone or\ncomputer. DISC remembers you."; }
        else if(signin_error()||erase||(held&&restart_seen)) {   /* a brief miss keeps the error's own words */
            bool unsure=!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->authorization.phase,"save_unconfirmed")||!strcmp(s->error,"vault_unconfirmed");
            title=unsure?"Sign-in may not be saved":!strcmp(s->error,"vault_failed")?"Couldn't save your sign-in":"Spotify needs a restart";
            hint=restart_refused?"Spotify couldn't restart.\nTurn DISC off and on again.":"Restart Spotify to check\nthe sign-in on this DISC";
            if(erase) hint="Sign in again, or sign out\nof Spotify on this DISC";   /* v8.7: no restart needed */
        }
        else if(!strcmp(s->phase,"signing_out")) { title="Signing out...";hint="Please wait"; }
        if(no_link&&(offline||!strcmp(s->phase,"signed_out")||s->error[0])) { title="Connect DISC to Wi-Fi";hint="Spotify streams over Wi-Fi.\nTurn it on to listen."; }
        else if(no_link&&trouble) { title="Connect DISC to Wi-Fi";hint="Spotify sends your sign-in\ncode over Wi-Fi"; }
        label_text(auth_title,title);label_text(auth_hint,hint);
        /* a two-line title (client_banned) pushes the hint down a line; the buttons stay where they are */
        int32_t title_line=lv_obj_get_style_text_font(auth_title,0)->line_height,title_lines=strchr(title,'\n')?2:1;
        style_num(auth_title,LV_STYLE_HEIGHT,title_lines*title_line+4,0);style_num(auth_hint,LV_STYLE_Y,AUTH_HINT_Y+(title_lines-1)*title_line,0);
    }
    bool display_code=visible&&auth&&awaiting_code()&&shown_code[0]&&code_deadline>now;
    if(!display_code&&shown_code[0]) clear_code();
    hidden(auth_code_box,!display_code);hidden(auth_time,!display_code);
    if(display_code) {
        uint64_t seconds=countdown_second(now);char remaining[48];countdown_shown=seconds;
        snprintf(remaining,sizeof remaining,"Expires in %u:%02u",(unsigned)(seconds/60),(unsigned)(seconds%60));label_text(auth_time,remaining);
        /* shown the way people type it: no scheme, no www. (the native URL is unchanged on the wire) */
        const char *url=client.state.authorization.phone_url;
        if(!strncmp(url,"https://",8)) url+=8; else if(!strncmp(url,"http://",7)) url+=7;
        if(!strncmp(url,"www.",4)) url+=4;
        label_text(auth_hint,url);
    }
    bool no_wifi=(auth||offline)&&!recovery&&no_link&&!awaiting_code();   /* recovery has its own Wi-Fi pill */
    hidden(wifi_button,!no_wifi);
    /* v8.7 erase screens: two pills (client_banned, an unsaved sign-in) or Try again alone after a failed erase */
    bool erase_pair=erase&&!no_wifi&&(!why||!strcmp(why,"client_banned")), erase_retry=erase&&!no_wifi&&why&&!strcmp(why,"logout_failed");
    hidden(sign_in,!auth||!can_enroll()||no_wifi||erase_pair||erase_retry);enabled(sign_in,can_enroll());
    label_text(sign_in_label,why&&!strcmp(why,"premium_required")?"Use another account":why?"Sign in again"
        :!strcmp(s->phase,"expired")?"Get a new code":!strcmp(s->error,"authorization_failed")&&strcmp(s->phase,"signed_out")?"Try again":"Sign in");
    {   /* the pill fits its words ("Use another account"), centred, never narrower than 160 */
        const char *words=lv_label_get_text(sign_in_label);
        int32_t width=lv_text_get_width(words,(uint32_t)strlen(words),lv_obj_get_style_text_font(sign_in_label,0),0)+48;
        if(width<160) width=160;
        style_num(sign_in,LV_STYLE_WIDTH,width,0);style_num(sign_in,LV_STYLE_X,180-width/2,0);
    }
    hidden(erase_signin,!erase_pair);hidden(erase_signout,!erase_pair);hidden(logout_retry,!erase_retry);
    label_text(erase_signin_label,why?"Try again":"Sign in");
    enabled(erase_signin,can_enroll());enabled(erase_signout,can_logout());enabled(logout_retry,can_erase_logout());
    /* a held (brief miss) error screen keeps its button, disabled, rather than flashing it away */
    bool restart=auth&&!no_wifi&&!erase&&(signin_error()||(held&&restart_seen))&&!can_enroll();
    if(valid) restart_seen=signin_error()&&!can_enroll();
    hidden(restart_button,!restart);enabled(restart_button,can_restart());
    bool code_retry=auth&&!display_code&&trouble;
    hidden(pair_retry,!code_retry);enabled(pair_retry,can_retry_code());
    hidden(cancel_auth,!auth||!can_cancel_auth());enabled(cancel_auth,can_cancel_auth());
    label_text(playback_label,playback_text());

    bool home_view=body&&view==VIEW_HOME, in_list=body&&view==VIEW_LIST, lyr_view=body&&view==VIEW_LYRICS;
    bool np=body&&view==VIEW_PLAYING&&visible;   /* hidden (another screen, or asleep): nothing of Now Playing animates */
    bool settings_view=body&&view==VIEW_SETTINGS;
    bool showable=now_showable();
    /* Home and the sign-in screens keep the corner Back; a list has its own "< Title" header and no logo; sign-in/offline
     * screens carry their own large mark */
    hidden(back_button,np||lyr_view||in_list||settings_view);hidden(header_logo,np||lyr_view||in_list||settings_view||auth||offline);
    hidden(list,!in_list);fades_update();
    render_home(home_view,showable);
    render_list(in_list);
    render_playing(np);
    render_lyrics(lyr_view);
    render_settings_page(settings_view);
    hidden(pill,!in_list||!showable||sheet!=SHEET_NONE);
    hidden(pill_note,s->reconnecting);
    lv_obj_set_width(pill_text,s->reconnecting?126:102);
    align_at(pill_text,LV_ALIGN_LEFT_MID,s->reconnecting?12:36,0);
    text_align(pill_text,s->reconnecting?LV_TEXT_ALIGN_CENTER:LV_TEXT_ALIGN_LEFT);
    label_text(pill_text,s->reconnecting?"Reconnecting...":sw.active?"Switching...":playback_failed()?"Couldn't play":named()?named_title():playback_text());
    text_color(pill_text,s->reconnecting?SP_GREEN:playback_failed()?SP_DANGER:SP_TEXT);
    text_color(pill_note,playback_failed()?SP_DANGER:SP_GREEN);

    hidden(sheet_panel,sheet==SHEET_NONE);hidden(sheet_account,sheet!=SHEET_ACCOUNT);hidden(sheet_confirm,sheet!=SHEET_CONFIRM);
    hidden(sheet_about,sheet!=SHEET_ABOUT);
    if(sheet!=SHEET_NONE) { lv_obj_move_foreground(sheet_panel);toast_front(); }   /* a toast stays above a sheet */
    enabled(account_signout,can_logout());enabled(confirm_signout,can_logout());
    art_in_list=in_list;art_np=np;art_home=home_view&&showable;art_schedule();
    publish_home();
    if(spotify_keyboard_active()) { if(auth) keyboard_close(); else keyboard_sync(); }   /* signed out under it: nothing to search */
}

