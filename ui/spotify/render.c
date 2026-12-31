/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: rendering: every view from the current client state.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- rendering ---------------- */
static const char *loading_text(void) {
    cat_command c=gate_loading_catalog(&client)?client.command:CAT_STATUS;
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
    return gate_loading_catalog(&client)||(s->busy&&(!strcmp(s->phase,"searching")||!strcmp(s->phase,"library_loading")));
}
typedef enum { CARD_NONE, CARD_RETRY, CARD_CONTINUE, CARD_WIFI } card_action;
static card_action shown_card;   /* the card button's action as last drawn (card_button) */
/* "Nothing loaded yet": the open list has no window of its own (e.g. a fresh sign-in epoch after idle wake).
 * The list asks native for its root once by itself, read-only: never a Select, control or replayed action. */
static bool nothing_loaded;
static uint64_t reloaded_serial;
static char reloaded_instance[33];
/* The list's single answer when it has no rows to show: loading, error, empty, still scanning. */
static bool list_card(const char **text,card_action *action) {
    const cat_state *s=&client.state;const cat_library *l=library();*action=CARD_NONE;nothing_loaded=false;
    /* a brief miss (the GRACE before the service screen takes the glass): calm, no error, no action */
    if(!valid) { *text="Reconnecting...";return true; }
    if(back_pending.active) { *text="Going back...";return true; }   /* Back waits for the list to settle, then goes up */
    if(list_loading()) { *text=loading_text();return true; }
    if(s->busy&&!strcmp(s->phase,"signing_out")) { *text="Signing out...";return true; }
    if(retained_window()) return false;                     /* rows stay, the error sits above them */
    /* a load that failed while DISC has no Wi-Fi link: that is the cause, and Wi-Fi settings the way on */
    if(s->error[0]) {
        /* a failed track says which part failed when native does (v8.8 playback.failure) */
        *text=!strcmp(s->error,"playback_failed")?trouble_playback_words(s->playback.failure):message(s->error);
        if(strcmp(s->error,"playback_failed")&&strcmp(s->error,"library_limit")) *action=CARD_RETRY;
        if(*action==CARD_RETRY&&!wifi_link()) { *text=WIFI_LIST;*action=CARD_WIFI; }
        return true;
    }
    if(library_root()&&list_refusal[0]&&!family_ok()) {
        *text=message(list_refusal);*action=strcmp(list_refusal,"invalid_request")?CARD_RETRY:CARD_NONE;
        if(*action==CARD_RETRY&&!wifi_link()) { *text=WIFI_LIST;*action=CARD_WIFI; }
        return true;
    }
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
/* a track loads or native moves to the next song while this window stays (not the catalog's own busy): the rows keep
 * their look instead of dimming for a second at every song change; a tap is answered, not sent (row_tap) */
static bool track_wait(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    return valid&&!catalog_busy()&&!playback_failed()&&!s->error[0]&&!sw.active
        &&!s->reconnecting&&(s->load_queued||p->load_pending||!strcmp(p->phase,"loading")||advance_since);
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
            sub=sw.active&&sw.row.index==i?"Starting...":s->tracks[i].artist;
            enabled(rows[i],selectable||switchable||track_wait());   /* a tap while a track loads says to wait (row_tap) */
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
        label_text(state_button_label,action==CARD_CONTINUE?"Continue":action==CARD_WIFI?WIFI_LABEL:"Try again");
        {   /* the pill fits its words (the card centres it) */
            const char *words=lv_label_get_text(state_button_label);
            int32_t width=lv_text_get_width(words,(uint32_t)strlen(words),lv_obj_get_style_text_font(state_button_label,0),0)+40;
            style_num(state_button,LV_STYLE_WIDTH,width<136?136:width,0);
        }
        enabled(state_button,action==CARD_WIFI||(action!=CARD_NONE&&can_act()&&(action!=CARD_CONTINUE||can_page(true))));
    }
    shown_card=card?action:CARD_NONE;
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
        /* the user's own pick loading; native's own move to the next song is not news (and the note would push every row) */
        else if((s->playback.load_pending||s->load_queued||!strcmp(s->playback.phase,"loading"))&&!advance_since&&!holding) note="Wait for the track to start";
    }
    hidden(note_label,!note);if(note) label_text(note_label,note);
    text_color(note_label,note&&retained_window()?SP_DANGER:SP_TEXT2);
    hidden(retry_row,!(listing&&retained_window()&&strcmp(s->error,"library_limit")&&strcmp(s->error,"playback_failed")));
    enabled(retry_row,can_act());
    bool lib=library_root();
    bool show_previous=lib?(in_list&&!list_loading()&&valid&&family_ok()&&l->present&&l->can_previous&&(listing||card)):(listing&&s->paging_qualified&&s->offset>=page_rows());
    bool steady=track_wait();   /* a track loading: the page buttons keep their look; a tap checks can_page itself */
    hidden(previous,!show_previous);if(!steady) enabled(previous,can_page(false));
    bool show_next=listing&&count&&(lib?s->has_more:(s->paging_qualified&&s->has_more));
    hidden(next,!show_next);if(!steady) enabled(next,can_page(true));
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
/* Between two queue items (a next/previous in flight, native's own advance or load) the last named track stays on every
 * surface until native names the next one, instead of flashing a generic title ("Playing on DISC", "Spotify") and the
 * state words in between. track_hold() runs once per render, before any surface is drawn.
 *   holding: every surface (Now Playing, the pill, both Home cards) holds the name. Never while reconnecting: the cards
 *            then say so, with native's own glyph and buttons.
 *   np_hold: Now Playing's title and artist only. Also while reconnecting (its state line says why), and in the full-circle
 *            look while the newly named song's art decodes (art_wait), at most ART_HOLD_MS: the last song's name stays
 *            with the last song's art, and name and art change together in one repaint instead of the whole glass going
 *            black and then lighting up again.
 *   np_between: Now Playing's controls keep their look (a tap native cannot take says "Wait for the track to start"). */
#define HOLD_QUIET_MS 2500u
#define ART_HOLD_MS 1500u
static bool np_hold, np_between, art_wait;
static uint64_t art_hold_until;
/* native moves on by itself (the queue's advance at a track's end): not a step, Select, switch or control of the user's
 * (now_known: the song this UI selected, loading under its own name until native moves past it) */
static bool native_advance(bool moving) {
    return moving&&!client.state.reconnecting&&!gate_busy(&pending.step)&&!gate_busy(&pending.control)&&!sw.active&&!now_known
        &&!(cat_busy(&client)&&client.command==CAT_SELECT);
}
static bool track_moving(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;const cat_queue *qv=queue_view();
    bool failed=playback_failed()&&!s->reconnecting;
    return s->reconnecting||(!failed&&(gate_busy(&pending.step)||(qv&&qv->pending)||p->load_pending||s->load_queued||!strcmp(p->phase,"loading")));
}
/* Now Playing's full-circle look still shows the last song's art (art_kept) while the song native names now has its
 * own decode on the way (bound, not failed, not landed yet) */
static bool art_coming(bool np) {
    const cat_art_ref *ref=art_now_ref();
    return np&&album_art==ART_CIRCLE&&art_kept&&art_kept->playback_generation!=client.state.playback.generation&&ref
        &&!art_find_now_side(360)&&!art_failed_match_kind(true,false,360,ref);
}
static void track_hold(bool np) {
    bool failed=playback_failed()&&!client.state.reconnecting, moving=track_moving();uint64_t now=sp_now_ms();
    /* the bound starts once per newly named song and ends with its decode (or once nothing is coming any more) */
    bool coming=named()&&!failed&&held_title[0]&&art_coming(np);
    if(!coming) art_hold_until=0; else if(!art_hold_until) art_hold_until=now+ART_HOLD_MS;
    art_wait=coming&&now<art_hold_until;
    if(named()&&!failed&&!art_wait) {
        if(strcmp(held_title,named_title())) snprintf(held_title,sizeof held_title,"%s",named_title());
        if(strcmp(held_artist,named_artist())) snprintf(held_artist,sizeof held_artist,"%s",named_artist());
    } else if(!moving&&!art_wait) held_title[0]=held_artist[0]=0;
    bool held=!named()&&moving&&held_title[0];
    holding=held&&!client.state.reconnecting;
    np_hold=held||art_wait;
    if(!native_advance(moving)) advance_since=0; else if(!advance_since) advance_since=now;
}
static void render_home(bool home_view,bool showable) {
    const cat_state *s=&client.state;
    hidden(home,!home_view);
    art_show(card_image,card_note,home_view&&showable?art_find_now():NULL);
    if(!home_view) { long_mode(card_artist,LV_LABEL_LONG_DOT);return; }   /* no hidden marquee */
    bool action=can_act();
    enabled(home_search,action);enabled(home_liked,action);enabled(home_albums,action);enabled(home_playlists,action);
    enabled(home_settings,!pending.logout);   /* the page is the UI's own; its account entry checks sign-out itself */
    /* Recently played only from a native that keeps it; alone, Settings is centred */
    hidden(home_recent,!client.recent_capable);enabled(home_recent,action);
    lv_obj_set_x(home_settings,client.recent_capable?184:144);
    hidden(home_card,!showable);hidden(home_idle,showable);
    bool paused=!strcmp(s->playback.phase,"paused");
    bool toggle=showable&&!playback_failed()&&(!strcmp(s->playback.phase,"playing")||paused);
    hidden(card_toggle,!toggle);
    label_text(card_glyph,paused?LV_SYMBOL_PLAY:LV_SYMBOL_PAUSE);
    enabled(card_toggle,paused?can_control(CAT_RESUME):can_control(CAT_PAUSE));
    bool active=gate_playback_active(&s->playback)&&!playback_failed();
    const char *note="Pick a song to start";
    if(pending.logout||(s->busy&&!strcmp(s->phase,"signing_out"))) note="Signing out...";
    else if(!valid) note="Reconnecting...";
    else if(gate_loading_catalog(&client)||s->busy) note="Please wait";
    /* a notice from while SpotiDisc was hidden (sp_say), in secondary grey: only in place of the song's artist (or the idle
     * card's plain prompt), never over native's live state words. Asked only then, so its time starts when it shows. */
    bool plain=showable?!sw.active&&named()&&active&&!holding&&!advance_since&&!s->reconnecting:!strcmp(note,"Pick a song to start");
    const char *said=valid&&plain?notice_live(sp_now_ms()):NULL;
    /* the card's line is narrow beside its toggle: words that do not fit scroll through once in a while (the notice shows
     * for NOTICE_SHOW_MS only, and never while dimmed) instead of losing their end */
    bool wide=showable&&said&&!dimmed&&lv_text_get_width(said,(uint32_t)strlen(said),lv_obj_get_style_text_font(card_artist,0),0)>lv_obj_get_width(card_artist);
    long_mode(card_artist,wide?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
    if(showable) {
        /* a reconnect under the held name keeps it (as Now Playing does); its line below says the reconnect */
        label_text(card_title,named()?named_title():holding||(s->reconnecting&&held_title[0])?held_title:playback_failed()?trouble_playback_words(s->playback.failure):active?"Playing on DISC":playback_text());
        /* a reconnect is said on the card (as on the stock Home's), never hidden behind a song's artist */
        label_text(card_artist,said?said:s->reconnecting?playback_text():named()?(sw.active||!active?playback_text():named_artist()):holding?held_artist:active?"Track details unavailable":"");
    } else if(said) note=said;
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
/* The ring is a band around the whole glass: hiding and re-showing it repaints all of it. Between two songs (the held
 * name, or native's own advance) it stays where the last song left it, untouchable, and its time hides, until the next
 * song's own numbers arrive. ring_frozen: the ring shows no position of what plays now. */
static bool ring_frozen;
static uint64_t ring_generation;   /* the playback whose position the ring shows */
static void render_progress(bool failed,bool between) {
    const cat_playback *p=&client.state.playback;uint64_t at=0,length=0;
    bool known=!failed&&(gate_playback_active(p)||!strcmp(p->phase,"paused"))&&progress_numbers(&at,&length);
    ring_frozen=!failed&&between&&!lv_obj_has_flag(now_ring,LV_OBJ_FLAG_HIDDEN)&&(np_hold||!known);
    if(ring_frozen) {
        if(scrubbing) scrub_end(true);
        /* the held name keeps the last song's ring where it ended; the next song's own playback, once named, starts it
         * empty (no position claimed), in the same frame its name (and in the full-circle look its art) arrives */
        if(!np_hold&&p->generation!=ring_generation) { lv_arc_set_value(now_ring,scrub_restore=0);ring_generation=p->generation; }
        lv_obj_remove_flag(now_ring,LV_OBJ_FLAG_CLICKABLE);hidden(now_time,true);return;
    }
    if(known) ring_generation=p->generation;
    hidden(now_ring,!known);hidden(now_time,!known);
    if(known&&client.seek_capable) lv_obj_add_flag(now_ring,LV_OBJ_FLAG_CLICKABLE); else lv_obj_remove_flag(now_ring,LV_OBJ_FLAG_CLICKABLE);   /* the ring is the scrubber */
    /* a poll under the finger: the position or length became unknown, or another track plays: the scrub ends here */
    uint64_t scrub_len;
    /* or the finger lifted unseen: LVGL forgets a pressed object when some widget is disabled, and sends no release */
    if(scrubbing&&(!known||scrub_lifted()||!scrub_current(&scrub_len))) scrub_end(false);
    if(!known||scrubbing) return;   /* while a finger scrubs, the ring and time follow the finger */
    lv_arc_set_value(now_ring,scrub_restore=(int32_t)(at*1000u/length));   /* a press the ring refused goes back to here */
    char a[16],b[16],text[40];clock_text(a,sizeof a,at);clock_text(b,sizeof b,length);
    snprintf(text,sizeof text,"%s / %s",a,b);label_text(now_time,text);
}
static void setting_look(lv_obj_t *button,lv_obj_t *dot,bool on,bool pending) {
    text_color(lv_obj_get_child(button,0),on?SP_GREEN:SP_TEXT);
    hidden(dot,!on);style_num(button,LV_STYLE_OPA,pending?LV_OPA_60:LV_OPA_COVER,0);
}
/* The heart mirrors the lyrics button across the title. Until native says whether this song is saved it shows as a
 * disabled outline, so lyrics never sits alone on one side (#45). */
static void render_like(const cat_queue *q,bool lyrics) {
    bool known=q&&client.save_capable&&q->has_saved, saved=known&&q->saved;
    hidden(like_button,!known&&!lyrics);
    if(!known&&!lyrics) return;
    label_text(like_glyph,saved?"\xEF\x80\x84":"\xEF\x82\x8A");
    text_color(like_glyph,saved?SP_GREEN:SP_TEXT);
    style_num(like_button,LV_STYLE_OPA,known&&pending.setting.command==CAT_SAVE?LV_OPA_60:LV_OPA_COVER,0);
    enabled(like_button,known&&can_setting(CAT_SAVE));
}
static void render_settings(bool failed,bool between,bool lyrics) {
    const cat_queue *q=failed?NULL:queue_now();
    /* between two songs: shuffle, repeat and the heart stay as they were until the next is named (and shown) */
    if((!q&&between)||art_wait) {
        if(lyrics&&lv_obj_has_flag(like_button,LV_OBJ_FLAG_HIDDEN)) render_like(NULL,true);   /* no earlier heart to keep */
        return;
    }
    render_like(q,lyrics);
    hidden(shuffle_button,!q||!client.shuffle_capable);hidden(repeat_button,!q||!client.repeat_capable);
    if(!q) return;
    setting_look(shuffle_button,shuffle_dot,q->shuffle,pending.setting.command==CAT_SHUFFLE);
    setting_look(repeat_button,repeat_dot,q->repeat!=CAT_REPEAT_OFF,pending.setting.command==CAT_REPEAT);
    hidden(repeat_one,q->repeat!=CAT_REPEAT_TRACK);
    enabled(shuffle_button,can_setting(CAT_SHUFFLE));enabled(repeat_button,can_setting(CAT_REPEAT));
}
static bool circle_look;       /* Now Playing is laid out over the full-circle art */
static uint64_t circle_wait;   /* that art went with its track: how long the layout waits for the next decode */
#define CIRCLE_WAIT_MS 3000u
static void render_playing(bool np) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    hidden(now_panel,!np);
    /* the title marquee is an endless LVGL animation, and any running animation keeps main.c at 5 ms sleeps: it runs only
     * while Now Playing is on the glass */
    long_mode(now_title,np&&!dimmed?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);   /* dimmed: nobody reads it */
    /* Settings' full-circle look: the darkened 360 px decode behind everything. Until it arrives (or if it failed) the
     * square cover shows: the 148 px one stretched 2.4x over the glass was a full-screen transform on every repaint */
    art_entry *backdrop=np&&album_art==ART_CIRCLE?art_find_now_side(360):NULL;
    /* Across a track change the full-circle layout stays (the ring, the fades, the square cover box do not flip to the
     * square look and back). The last song's art stays only while the last song's name does (np_hold: between songs, or
     * art_wait), so art never stands for a song it is not; once the new name shows without its decode the glass is black
     * until that decode lands, and it falls back to the square cover once that decode failed or nothing arrives within
     * CIRCLE_WAIT_MS. art_kept is the cache's own entry, released here and pruned once nothing shows it. */
    if(backdrop) art_kept=backdrop;
    else if(np&&album_art==ART_CIRCLE&&np_hold) backdrop=art_kept;
    else art_kept=NULL;
    uint64_t now=sp_now_ms();
    if(!np||album_art!=ART_CIRCLE) circle_look=false;
    else if(backdrop) { circle_look=true;circle_wait=0; }
    else if(circle_look) {
        const cat_art_ref *ref=art_now_ref();
        if(np_hold||!circle_wait) circle_wait=now+CIRCLE_WAIT_MS;
        bool coming=np_hold||(ref&&!art_failed_match_kind(true,false,360,ref)&&now<circle_wait+CIRCLE_WAIT_MS)||now<circle_wait;
        if(!coming) { circle_look=false;circle_wait=0; }
    }
    bool full=circle_look;
    art_show(now_backdrop,NULL,backdrop);
    hidden(now_cover,full);
    art_show(now_image,now_glyph,np&&!full?art_find_now_side(148):NULL);
    /* the ring's track: dark grey on black, a translucent white over art */
    style_color(now_ring,LV_STYLE_ARC_COLOR,sp(full?SP_TEXT:SP_RAISED),LV_PART_MAIN);style_num(now_ring,LV_STYLE_ARC_OPA,full?LV_OPA_30:LV_OPA_COVER,LV_PART_MAIN);
    if(!np) return;
    bool failed=playback_failed()&&!s->reconnecting, active=gate_playback_active(p)&&!failed;
    /* a failed track offers Try again when it is in the current window or can be found again, else the way back; a track
     * Spotify does not offer (v8.8 "unavailable") only the way back: trying again cannot help. Without Try again on the
     * glass the words do not ask for it. */
    bool retry=failed&&strcmp(p->failure,"unavailable")&&(retry_index()>=0||can_retry_reopen());
    /* between two queue items (a next/previous in flight, native's own skip or load) the last named track stays on
     * screen until native names the next one, instead of flashing a generic title and source */
    const cat_queue *qv=queue_view();
    bool hold=np_hold;
    /* between two songs (the held name, or native's own advance; not a reconnect, whose controls are native's): the
     * controls keep their look rather than every button dimming for a second at each song's end; a tap there is refused
     * by its own check (can_control, can_queue) and says to wait (between_refused) */
    bool between=holding||art_wait||advance_since;
    np_between=between;
    label_text(now_title,hold?held_title:named()?named_title():s->reconnecting?"":failed?trouble_playback_title(p->failure):active?"Playing on DISC":playback_text());
    label_text(now_artist,hold?held_artist:named()?named_artist():active?"Track details unavailable":"");
    const char *state=s->reconnecting||named()||active?playback_text():"";
    if(failed&&!retry&&named()) state=trouble_playback_title(p->failure);
    const cat_queue *q=queue_view();
    if(gate_busy(&pending.step)) state=pending.step.command==CAT_QUEUE_PREVIOUS?"Going back...":"Skipping...";   /* the user's own step */
    /* native's own advance to the next song is the ordinary end of a track: the held name and artist stay, quiet, and only
     * a load that takes longer than HOLD_QUIET_MS says so */
    else if(advance_since&&!failed) state=now-advance_since<HOLD_QUIET_MS?"":"Loading track...";
    else if(q&&q->pending) state="Skipping...";
    else if(q&&q->error[0]&&(!strcmp(state,"Playing")||!strcmp(state,"Paused")||!strcmp(state,"Stopped")||!strcmp(state,"Track ended")||!state[0]))
        state=queue_message(q->error);
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused")||!state[0];
    /* a notice from while SpotiDisc was hidden (sp_say): in place of the artist, in secondary grey, only while a song plays
     * and the state line has nothing of its own to say (a live failure, load or skip wins; between songs it waits); asked
     * only then, so its time starts when it shows */
    const char *said=plain&&!failed&&!between?notice_live(now):NULL;
    if(said) { state=said;plain=false; }
    label_text(now_state,state);
    /* green only while something is in progress ("Loading track...", "Skipping..."); a failure in the error colour;
     * anything else (queue unavailable, stopped, ended, a notice) is plain secondary text */
    size_t n=strlen(state);bool progress=!said&&n>3&&!strcmp(state+n-3,"...");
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
    bool gap=!s->reconnecting&&(queue&&queue_holds()&&!gate_playback_active(p)&&!paused&&!gate_busy(&pending.step)&&!(qv&&qv->pending));
    if(gap) { lv_obj_set_pos(stop_button,NP_PRIMARY_X,NP_ROW_Y);lv_obj_set_size(stop_button,TARGET_P,TARGET_P);style_num(stop_button,LV_STYLE_BG_OPA,LV_OPA_COVER,0); }
    else { lv_obj_set_pos(stop_button,NP_LEFT_X-TARGET_S/2,NP_ROW_Y+(TARGET_P-TARGET_S)/2);lv_obj_set_size(stop_button,TARGET_S,TARGET_S);style_num(stop_button,LV_STYLE_BG_OPA,LV_OPA_TRANSP,0); }
    text_font(lv_obj_get_child(stop_button,0),gap?ICON_P:ICON_S);
    hidden(prev_button,!queue||s->reconnecting);hidden(next_button,!queue||s->reconnecting);
    if(!between) { enabled(prev_button,can_queue(CAT_QUEUE_PREVIOUS));enabled(next_button,can_queue(CAT_QUEUE_NEXT)); }
    hidden(stop_button,failed||(queue&&!gap&&!s->reconnecting));hidden(now_list,failed||(queue&&!s->reconnecting));
    /* no new track's length under the held old title; while reconnecting the position is frozen, so no ring or time
     * (a frozen green arc reads as a hung player and must not be scrubbed, #51) */
    render_progress(failed||s->reconnecting,between);
    bool lyrics=client.lyrics_capable&&!failed&&(active||paused);
    render_settings(failed,between,lyrics);
    /* the end fades only while the title is too long and scrolls */
    const char *tt=lv_label_get_text(now_title);
    bool scrolls=lv_text_get_width(tt,(uint32_t)strlen(tt),lv_obj_get_style_text_font(now_title,0),0)>lv_obj_get_width(now_title);
    hidden(title_fade_l,!scrolls||full);hidden(title_fade_r,!scrolls||full);   /* black fades would read as bars over art */
    hidden(lyrics_button,!lyrics);
    hidden(now_retry,!retry);hidden(now_back,!failed||retry);
    label_text(lv_obj_get_child(now_back,0),playing_return==VIEW_LIST?"Back to list":"Pick a song");   /* where it leads */
    hidden(pause_button,failed||paused||gap);hidden(resume_button,failed||!paused||gap);
    if(!between) { enabled(pause_button,can_control(CAT_PAUSE));enabled(resume_button,can_control(CAT_RESUME)); }
    enabled(stop_button,can_control(CAT_STOP)&&!sw.active);
}
static unsigned render_calls;   /* every render() (host tests count them per poll) */
/* ---------------- what is wrong, on the glass (docs/ERROR-UX.md) ---------------- */
/* a pill that fits its words ("Restart SpotiDisc"), centred on the glass, never narrower than min */
static void fit_pill(lv_obj_t *pill,int32_t min) {
    lv_obj_t *label=lv_obj_get_child(pill,0);const char *words=lv_label_get_text(label);
    int32_t width=lv_text_get_width(words,(uint32_t)strlen(words),lv_obj_get_style_text_font(label,0),0)+48;
    if(width<min) width=min;
    style_num(pill,LV_STYLE_WIDTH,width,0);style_num(pill,LV_STYLE_X,180-width/2,0);
}
static const char *trouble_words(trouble_action action) {
    return action==TROUBLE_ACT_RESTART?"Restart " PRODUCT_NAME:action==TROUBLE_ACT_DISC?DISC_RESTART_LABEL:action==TROUBLE_ACT_WIFI?WIFI_LABEL:"Try now";
}
/* The second the service screen shows (its countdown to the next automatic check, or how long a restart has run). tick()
 * redraws when it changes; trouble_shown is what the glass shows now (UINT64_MAX: no such number on the glass). */
static uint64_t trouble_shown=UINT64_MAX;
static uint64_t trouble_second(uint64_t now) {
    if(restart_job.pid) return now>=restart_job.started?(now-restart_job.started)/1000:0;
    if(valid||!link_trouble.since) return UINT64_MAX;
    trouble_stage stage=service_stage(now);
    if(stage!=TROUBLE_FAILED&&stage!=TROUBLE_STUCK) return UINT64_MAX;   /* GRACE and CONNECTING show no number */
    if(cat_busy(&client)) return UINT64_MAX-1;   /* "Checking now..." */
    uint64_t due=last_poll+poll_interval();
    return due>now?(due-now+999)/1000:1;
}
/* The player service on this DISC cannot be reached: say which stage it is in, what happens by itself (a real countdown)
 * and what the user can do. Stages: CONNECTING (calm, its reason), FAILED (Restart SpotiDisc, Try now), RESTARTING
 * (progress), STUCK (Restart DISC). Sets the title, the hint and the code; shows the two pills. */
static void render_service(trouble_stage stage,uint64_t now,const char **title,const char **hint,const char **code) {
    static char text[96];
    const char *ref=trouble_stage_ref(&link_trouble,&restart_job,stage);
    uint64_t second=trouble_second(now);trouble_shown=second;
    char again[40];
    if(second==UINT64_MAX-1) snprintf(again,sizeof again,"Checking now...");
    else snprintf(again,sizeof again,"Checking again in %u s",(unsigned)(second&&second<UINT64_MAX-1?second:1));
    bool service=service_restart_available();
    bool tried=link_trouble.since&&restart_job.finished&&restart_job.finished>=link_trouble.since;
    trouble_action a=TROUBLE_ACT_NONE,b=TROUBLE_ACT_NONE;
    *code=NULL;
    if(stage==TROUBLE_RESTARTING) {
        *title="Restarting " PRODUCT_NAME;
        snprintf(text,sizeof text,"This can take a minute.\n%u s so far",(unsigned)second);
        b=TROUBLE_ACT_RETRY;
    } else if(stage==TROUBLE_STUCK) {
        bool failed=!strcmp(ref,"S-21")||!strcmp(ref,"S-22");
        *title=failed?"Couldn't restart " PRODUCT_NAME:!strcmp(ref,"S-20")?"Restart is taking too long":!strcmp(ref,"S-17")?PRODUCT_NAME " keeps stopping"
            :!strcmp(ref,"S-16")||!strcmp(ref,"S-14")?PRODUCT_NAME " hit a problem":PRODUCT_NAME " isn't responding";
        if(restart_job.pid) snprintf(text,sizeof text,DISC_RESTART_THIS "\n%u s so far",(unsigned)second);
        else snprintf(text,sizeof text,DISC_RESTART_THIS "\n%s",again);
        /* S-16 is this UI's own socket setup: the service may be playing fine and restarting it cannot help. S-17: its
         * supervisor already restarts it over and over (v8.8 uptime); another restart would not either */
        a=TROUBLE_ACT_DISC;b=service&&!tried&&!restart_job.pid&&strcmp(ref,"S-16")&&strcmp(ref,"S-17")&&trouble_restart_ready(&restart_job,now)?TROUBLE_ACT_RESTART:TROUBLE_ACT_RETRY;
        *code=ref;
    } else if(stage==TROUBLE_FAILED) {
        bool unreadable=!strcmp(ref,"S-14");
        *title=unreadable?PRODUCT_NAME " hit a problem":PRODUCT_NAME " isn't responding";
        snprintf(text,sizeof text,"%s\n%s",!strcmp(ref,"S-12")?"Part of it stopped answering.":unreadable?"It got a reply it can't read.":"Part of it stopped running.",again);
        a=service?TROUBLE_ACT_RESTART:TROUBLE_ACT_RETRY;b=service?TROUBLE_ACT_RETRY:TROUBLE_ACT_DISC;
        *code=ref;
    } else {   /* CONNECTING: nothing has failed for long; no code, and no false alarm */
        bool restarted=link_trouble.since&&restart_job.outcome==RESTART_OK&&restart_job.finished>=link_trouble.since;
        *title="Starting " PRODUCT_NAME;
        snprintf(text,sizeof text,"%s",link_trouble.since&&booting()?"DISC is still starting up.\nThis can take a minute."
            :restarted||link_trouble.restarted?"It restarted. Connecting...":!strcmp(link_trouble.error,"request_timeout")?"This is taking longer\nthan usual...":"One moment...");
        if(link_trouble.since&&now-link_trouble.since>=TROUBLE_CONNECT_MS) b=TROUBLE_ACT_RETRY;   /* a long boot: a way to look again */
    }
    *hint=text;
    trouble_actions[0]=a;trouble_actions[1]=b;
    hidden(trouble_primary,a==TROUBLE_ACT_NONE);hidden(trouble_secondary,b==TROUBLE_ACT_NONE);
    if(a!=TROUBLE_ACT_NONE) {
        label_text(trouble_primary_label,trouble_words(a));fit_pill(trouble_primary,160);
        enabled(trouble_primary,a!=TROUBLE_ACT_RESTART||trouble_restart_ready(&restart_job,now));
    }
    if(b!=TROUBLE_ACT_NONE) {
        label_text(trouble_secondary_label,trouble_words(b));fit_pill(trouble_secondary,128);
        enabled(trouble_secondary,b==TROUBLE_ACT_RETRY?!cat_busy(&client):b!=TROUBLE_ACT_RESTART||trouble_restart_ready(&restart_job,now));
    }
}
/* native's sign-in recovery: the cause it waits on, and since when (a code shows once it has lasted) */
static recovery_cause shown_cause;
static uint64_t cause_since;
static trouble_clock_watch clock_watch;   /* whether native's "clock" is stale or repeating, in this recovery */
static void render_recovery(bool restoring,bool link,uint64_t now,const char **title,const char **hint,const char **code) {
    const cat_recovery *r=&client.state.recovery;static char text[80];
    static bool retry_known;if(valid) retry_known=client.recovery_retry_capable;
    /* v8.8 (an opted-in STATUS): why native's last attempt failed, and how many have failed in this recovery */
    const char *reason=r->present?r->reason:"";uint32_t attempts=r->present&&r->has_attempts?r->attempts:0;
    int64_t wall=wall_s();bool clock_set=trouble_clock_set(wall);
    bool clock_stale=trouble_clock_stale(&clock_watch,wall*1000-(int64_t)now,r->present,attempts,r->retry_in_ms,clock_set,reason);
    recovery_cause cause=trouble_recovery_cause(link,r->present,r->waiting_for_network,r->retry_in_ms,clock_set,reason,clock_stale);
    if(cause!=shown_cause||!cause_since) { shown_cause=cause;cause_since=now?now:1; }
    uint64_t lasted=now-cause_since;
    *code=trouble_escalated(lasted,attempts,TROUBLE_RECOVERY_CODE_MS,TROUBLE_RECOVERY_CODE_ATTEMPTS)?trouble_recovery_ref(cause):NULL;
    /* the next attempt: native's real countdown; after a rate limit, what is left of Spotify's requested wait while native's
     * says nothing; an attempt running now says so */
    if(r->present) trouble_wait_seen(&rate_wait,reason,attempts,r->has_retry_after,r->retry_after_ms,r->retry_in_ms,now);
    uint32_t wait=cause==RECOVERY_RATE_LIMITED?trouble_wait_left(&rate_wait,r->retry_in_ms,now):r->retry_in_ms;
    char again[40];
    if(wait) snprintf(again,sizeof again,"Trying again in %u s",(unsigned)((wait+999)/1000)); else snprintf(again,sizeof again,"Trying again now...");
    switch(cause) {
    case RECOVERY_WIFI:
        if(booting()) { *title="Connecting to Wi-Fi";*hint="DISC is still starting up.\nYour sign-in is saved."; }
        else { *title="DISC isn't on Wi-Fi";*hint=WIFI_RECOVERY; }
        break;
    case RECOVERY_INTERNET: *title="Waiting for the internet";*hint="DISC is on Wi-Fi, but the\ninternet isn't reachable yet.";break;
    case RECOVERY_CLOCK:
        if(trouble_escalated(lasted,attempts,TROUBLE_CLOCK_WORDS_MS,TROUBLE_CLOCK_WORDS_ATTEMPTS)) { *title="DISC's clock isn't set";*hint="It sets itself online. Check\nthat Wi-Fi reaches the internet."; }
        else { *title="Setting the clock";*hint="DISC needs the right time\nto reach Spotify. One moment..."; }
        break;
    case RECOVERY_SPOTIFY: {   /* N-01: DNS or the connection failed (or a native that does not say) */
        bool reach=!strcmp(reason,"dns")||!strcmp(reason,"unreachable");
        *title="Can't reach Spotify";
        snprintf(text,sizeof text,"%s\n%s",reach&&trouble_escalated(lasted,attempts,TROUBLE_REACH_WORDS_MS,TROUBLE_REACH_WORDS_ATTEMPTS)?"Is this Wi-Fi online?":"Your sign-in is saved.",again);
        *hint=text;
        break;
    }
    case RECOVERY_RATE_LIMITED:   /* N-02: Spotify answered 429 */
        *title="Spotify asked DISC to wait";snprintf(text,sizeof text,"Your sign-in is saved.\n%s",again);*hint=text;
        break;
    case RECOVERY_SPOTIFY_TROUBLE:   /* N-03: 5xx or a malformed reply: not this DISC's fault */
        *title="Spotify is having trouble";snprintf(text,sizeof text,"It isn't your DISC or Wi-Fi.\n%s",again);*hint=text;
        break;
    case RECOVERY_SESSION_LOST:   /* N-04: the session dropped; native signs in again */
        *title="Spotify connection lost";snprintf(text,sizeof text,"Your sign-in is saved.\n%s",again);*hint=text;
        break;
    default:
        *title="Connecting to Spotify";
        *hint=r->present||retry_known?"Signing in with the sign-in\nsaved on this DISC...":"Using the sign-in saved\non this DISC";
        break;
    }
    if(restoring) *title="Reconnecting to Spotify";   /* a track waits to be restored: the cause stays in the hint */
}
#ifdef RIFFNOOK_SD_APP
static bool at_root=true;      /* Home, or a sign-in or service screen, with nothing over it: Back there leaves the app */
static uint64_t root_since;    /* when a list, a sheet or another view last gave way to it */
#endif
static void render(void) {
    const cat_state *s=&client.state;render_calls++;
    uint64_t now=sp_now_ms();
    if(valid) { ever_valid=true;invalid_since=0; } else if(!invalid_since) invalid_since=now?now:1;
    /* the link to the player service: a brief miss (GRACE, 2 s) keeps the last screen with its actions disabled; anything
     * longer is the service screen, in the stage trouble.c says (no exchange failed yet: the first INFO, or a miss that
     * is not the link's, which lasts no longer than the grace either) */
    trouble_stage stage=service_stage(now);
    if(!valid&&stage==TROUBLE_NONE) stage=ever_valid&&now-invalid_since<TROUBLE_GRACE_MS?TROUBLE_GRACE:TROUBLE_CONNECTING;
    bool offline=stage>=TROUBLE_CONNECTING;
    if(!offline) trouble_shown=UINT64_MAX;
    /* that brief miss keeps a sign-in or recovery screen too, never a flash of the library behind it */
    bool held=!valid&&!offline;
    bool auth=(valid||held)&&!s->grant_present&&!s->reconnecting&&!offline;
    bool recovery=!offline&&(recovering()||(held&&gate_recovery_shape(&client.state)));
    static bool retry_seen, restart_seen;   /* recovery_retry as last pinned (a miss drops the capability until INFO); a restart error */
    /* a pair code that could not be fetched (kept through a brief miss): said, with Try again */
    bool trouble=auth&&code_failures&&!shown_code[0]&&!strcmp(s->authorization.phase,"awaiting_user")&&s->authorization.cancelable;
    if(valid) retry_seen=client.recovery_retry_capable;
    /* v8.7: a refused or unsaved sign-in that native erases or replaces without a restart (auth_recovery as last pinned:
     * a brief miss drops the capability until INFO, and must not flash the legacy Restart screen) */
    static bool erase_seen;
    if(valid) erase_seen=client.auth_recovery_capable;
    const char *why=auth&&!recovery?gate_refusal(&client.state):NULL;
    bool erase=auth&&!recovery&&(why||(erase_seen&&gate_vault_trouble(&client.state)));
    bool body=!auth&&!offline;
    /* already signed out; the Sign out confirm of a refused sign-in (v8.7, nothing granted) stays */
    if(sheet!=SHEET_NONE&&valid&&!s->grant_present&&!recovery&&!(sheet==SHEET_CONFIRM&&gate_erasable(&client))) sheet=SHEET_NONE;
    if(sheet!=SHEET_NONE&&offline) sheet=SHEET_NONE;   /* the service screen is the whole glass */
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
    /* the Wi-Fi link (getifaddrs) is read only while a screen that talks about it is up; the service screen does not:
     * SpotiDisc's own player not answering has nothing to do with Wi-Fi */
    bool link=!(auth||recovery)||wifi_link(), no_link=!link, left=restoring||(recovery&&(no_link||retry_seen));
    hidden(playback_label,!restoring);hidden(recovery_stop,!restoring);hidden(recovery_signout,!recovery);
    hidden(recovery_wifi,!recovery||restoring||!no_link);hidden(recovery_retry,!recovery||restoring||no_link||!retry_seen);
    style_num(recovery_signout,LV_STYLE_X,left?RECOVERY_RIGHT_X:RECOVERY_ALONE_X,0);
    enabled(recovery_stop,can_control(CAT_STOP));enabled(recovery_signout,can_logout());enabled(recovery_retry,can_recovery_retry());
    if(!offline) { hidden(trouble_primary,true);hidden(trouble_secondary,true);trouble_actions[0]=trouble_actions[1]=TROUBLE_ACT_NONE; }
    if(!recovery) { cause_since=0;rate_wait.active=false;memset(&clock_watch,0,sizeof clock_watch); }   /* a later recovery's rate limit, or clock, is a new one */
    const char *code=NULL;
    if(auth||offline) {
        const char *title="Restoring Spotify", *hint="Opening the sign-in saved\non this DISC";
        if(offline) render_service(stage,now,&title,&hint,&code);
        else if(recovery) render_recovery(restoring,link,now,&title,&hint,&code);
        else if(why) {
            /* v8.7: native refused the saved sign-in and says why; each screen has its way on */
            if(!strcmp(why,"premium_required")) { title="Spotify Premium needed";hint="Playing music on DISC needs\na Premium account"; }
            /* the saved sign-in is still on the DISC; Spotify refused it. Don't say "removed": nothing was erased yet. */
            else if(!strcmp(why,"credentials_refused")) { title="Saved sign-in refused";hint="Spotify refused it, or it\nhas expired"; }
            else if(!strcmp(why,"client_banned")) { title="Spotify can't be reached\nfrom DISC right now";hint="This may be temporary.\nTry again later."; }
            /* a failed unlink or directory sync may have left no files, or some: don't claim the sign-in is definitely there */
            else if(!strcmp(why,"logout_failed")) { title="Couldn't sign out";hint="Your sign-in may still be\non this DISC. Try again."; }
            else { title="Couldn't sign in";hint="Spotify didn't accept the\nsaved sign-in on this DISC"; }
            /* a plain outcome (Premium, signed out) carries no code; a failure does */
            if(strcmp(why,"premium_required")&&strcmp(why,"credentials_refused")) code=trouble_account_ref(why,s->phase,s->authorization.phase);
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
        else if(!strcmp(s->error,"authorization_failed")&&can_enroll()) { title="Sign-in didn't work";hint="Get a new code and\ntry again";code="A-08"; }
        else if(!strcmp(s->error,"setup_required")) { title="Listen on DISC";hint="Sign in once with a phone or\ncomputer. DISC remembers you."; }
        else if(signin_error()||erase||(held&&restart_seen)) {   /* a brief miss keeps the error's own words */
            bool unsure=!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->authorization.phase,"save_unconfirmed")||!strcmp(s->error,"vault_unconfirmed");
            title=unsure?"Sign-in may not be saved":!strcmp(s->error,"vault_failed")?"Couldn't save your sign-in":"Sign-in needs a restart";
            /* native refused to restart its sign-in: a fresh service clears that state (Restart SpotiDisc), else the DISC */
            hint=!restart_refused?"Restart sign-in to check\nthe sign-in saved on DISC"
                :service_restart_available()?"Couldn't restart sign-in.\nRestart " PRODUCT_NAME " to fix it.":"Couldn't restart sign-in.\n" DISC_RESTART_IT;
            /* v8.7: no restart needed. Offline the left pill is Wi-Fi, so the hint points there; Sign out works either way */
            if(erase) hint=no_link?WIFI_ERASE:"Sign in again, or sign out\nof Spotify on this DISC";
            code=trouble_account_ref(s->error,s->phase,s->authorization.phase);
        }
        else if(!strcmp(s->phase,"signing_out")) { title="Signing out...";hint="Please wait"; }
        /* an erase screen keeps its own words without Wi-Fi: Sign out (and the logout_failed retry) need no network, and
         * its left pill already offers Wi-Fi settings. Only the plain signed-out/error screens become the Wi-Fi screen. */
        if(auth&&no_link&&!erase&&(!strcmp(s->phase,"signed_out")||s->error[0])) { title="Connect DISC to Wi-Fi";hint=WIFI_LISTEN;code=NULL; }
        else if(no_link&&trouble) { title="Connect DISC to Wi-Fi";hint=WIFI_CODE; }
        label_text(auth_title,title);label_text(auth_hint,hint);
        /* a two-line title (client_banned) pushes the hint down a line; the buttons stay where they are */
        int32_t title_line=lv_obj_get_style_text_font(auth_title,0)->line_height,title_lines=strchr(title,'\n')?2:1;
        style_num(auth_title,LV_STYLE_HEIGHT,title_lines*title_line+4,0);style_num(auth_hint,LV_STYLE_Y,AUTH_HINT_Y+(title_lines-1)*title_line,0);
    }
    /* the reference code: under the service screen's pills, else under the sign-in and recovery pills */
    hidden(trouble_code,!code);
    if(code) {
        char line[24];snprintf(line,sizeof line,"Code %s",code);label_text(trouble_code,line);
        style_num(trouble_code,LV_STYLE_Y,offline?TROUBLE_SERVICE_CODE_Y:TROUBLE_CODE_Y,0);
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
    bool no_wifi=auth&&!recovery&&no_link&&!awaiting_code();   /* recovery has its own Wi-Fi pill */
    /* v8.7 erase screens. A failed erase (logout_failed) offers Try again alone: Logout needs no network, so it stays
     * reachable without Wi-Fi. Every other refusal and the vault-trouble states show two pills: a confirm-gated Sign out
     * (Logout, which erases the saved sign-in with no login or network) on the right, and on the left the way to pair or
     * change account online (authorize) or, without Wi-Fi, a Wi-Fi settings pill. Sign out is offered on every one. */
    bool erase_retry=erase&&why&&!strcmp(why,"logout_failed");
    bool erase_pair=erase&&!erase_retry, erase_online=erase_pair&&!no_wifi, erase_offline=erase_pair&&no_wifi;
    hidden(wifi_button,!no_wifi||erase);   /* an erase screen has its own left Wi-Fi pill (or none: logout needs no net) */
    hidden(sign_in,!auth||!can_enroll()||no_wifi||erase_pair||erase_retry);enabled(sign_in,can_enroll());
    label_text(sign_in_label,!strcmp(s->phase,"expired")?"Get a new code"
        :!strcmp(s->error,"authorization_failed")&&strcmp(s->phase,"signed_out")?"Try again":"Sign in");
    fit_pill(sign_in,160);
    hidden(erase_signin,!erase_online);hidden(erase_wifi,!erase_offline);
    hidden(erase_signout,!erase_pair);hidden(logout_retry,!erase_retry);
    label_text(erase_signin_label,why&&!strcmp(why,"client_banned")?"Try again":"Sign in");
    enabled(erase_signin,can_enroll());enabled(erase_signout,can_logout());enabled(logout_retry,can_erase_logout());
    /* a held (brief miss) error screen keeps its button, disabled, rather than flashing it away */
    bool restart=auth&&!no_wifi&&!erase&&(signin_error()||(held&&restart_seen))&&!can_enroll();
    if(valid) restart_seen=signin_error()&&!can_enroll();
    hidden(restart_button,!restart);enabled(restart_button,can_restart());
    /* Restart sign-in; once native refused that, the service itself (Restart SpotiDisc), or the DISC without one */
    if(restart) { label_text(lv_obj_get_child(restart_button,0),!restart_refused?"Restart sign-in":service_restart_available()?"Restart " PRODUCT_NAME:DISC_RESTART_LABEL);fit_pill(restart_button,160); }
    bool code_retry=auth&&!display_code&&trouble;
    hidden(pair_retry,!code_retry);enabled(pair_retry,can_retry_code());
    hidden(cancel_auth,!auth||!can_cancel_auth());enabled(cancel_auth,can_cancel_auth());
    label_text(playback_label,playback_text());

    bool home_view=body&&view==VIEW_HOME, in_list=body&&view==VIEW_LIST, lyr_view=body&&view==VIEW_LYRICS;
    bool np=body&&view==VIEW_PLAYING&&visible;   /* hidden (another screen, or asleep): nothing of Now Playing animates */
    bool settings_view=body&&view==VIEW_SETTINGS;
#ifdef RIFFNOOK_SD_APP
    bool root=(home_view||auth||offline)&&sheet==SHEET_NONE;
    if(root&&!at_root) root_since=now;
    at_root=root;
#endif
    bool showable=now_showable();
    /* Home and the sign-in screens keep the corner Back; a list has its own "< Title" header and no logo; sign-in/offline
     * screens carry their own large mark */
    hidden(back_button,np||lyr_view||in_list||settings_view);hidden(header_logo,np||lyr_view||in_list||settings_view||auth||offline);
    hidden(list,!in_list);fades_update();
    track_hold(np);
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
    label_text(pill_text,s->reconnecting?"Reconnecting...":sw.active?"Switching...":playback_failed()?trouble_playback_short(s->playback.failure):named()?named_title():holding?held_title:playback_text());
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

