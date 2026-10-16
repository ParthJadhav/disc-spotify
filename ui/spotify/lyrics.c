/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: lyrics (v8.3 lyrics): fetch the current track's lines window by window, show them on the round
 * glass with the sung line centred and bright, keep the provider credit visible.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- lyrics (native/CONTRACT-v8.md, v8.3) ----------------
 * Only native's own lyrics for the current playback generation; nothing is invented or timed by the UI. Synced lines
 * follow STATUS's position (interpolated between polls while playing), unsynced lyrics are a plain column. A tap on a
 * synced line seeks there (when seek is advertised). Lines are read in native's windows of <=40 up to LYR_MAX. */
#define LYR_MAX 160
static lv_obj_t *lyr_panel, *lyr_collapse, *lyr_list, *lyr_state, *lyr_credit, *lyr_fade_top, *lyr_fade_bottom, *lyr_labels[LYR_MAX];
static struct {
    uint64_t generation;          /* the playback generation these lines belong to (0 = none) */
    char instance[33];
    cat_lyrics_phase phase;
    bool known, synced, rtl, has_more, fetching;
    unsigned count, total;
    uint64_t start_ms[LYR_MAX];
    bool has_start[LYR_MAX];
    uint64_t retry_at, user_until, status_at, status_pos;
    int current;
    char provider[201];
} lyr;
static bool lyrics_anim=true;   /* host tests turn the centring animation off to measure the result */
static void lyrics_forget(void) {
    for(unsigned i=0;i<LYR_MAX&&lyr_labels[i];i++) hidden(lyr_labels[i],true);
    memset(&lyr,0,sizeof lyr);lyr.current=-1;
}
/* the next request worth sending: the first window, a poll while native is still loading, or the next window */
static bool lyrics_due(uint64_t now,uint32_t *offset) {
    const cat_playback *p=&client.state.playback;
    if(view!=VIEW_LYRICS||!visible||!valid||!client.lyrics_capable||!client.native_pinned||lyr.fetching) return false;
    if(!(playback_active(p)||!strcmp(p->phase,"paused"))||playback_failed()||p->load_pending||!p->generation) return false;
    if(lyr.generation!=p->generation||strcmp(lyr.instance,client.native_instance)) { lyrics_forget();lyr.generation=p->generation;
        snprintf(lyr.instance,sizeof lyr.instance,"%s",client.native_instance); }
    if(now<lyr.retry_at) return false;
    if(!lyr.known||lyr.phase==CAT_LYRICS_LOADING) { *offset=0;return true; }
    if(lyr.phase==CAT_LYRICS_AVAILABLE&&lyr.has_more&&lyr.count<LYR_MAX) { *offset=lyr.count;return true; }
    return false;
}
static void lyrics_request(uint64_t now) {
    uint32_t offset=0;
    if(cat_busy(&client)||!lyrics_due(now,&offset)) return;
    lyr.fetching=true;
    begin(CAT_LYRICS,NULL,offset,client.state.playback.generation,0);
    if(!(cat_busy(&client)&&client.command==CAT_LYRICS)) { lyr.fetching=false;lyr.retry_at=now+2000; }
}
/* a lyrics reply: only for the generation and instance we asked for, appended at exactly the offset we hold */
static void lyrics_take(int result,uint64_t now) {
    const cat_lyrics *l=&client.lyrics;
    lyr.fetching=false;
    if(result<=0||!client.ok||!l->present||l->generation!=lyr.generation||strcmp(l->instance,lyr.instance)) { lyr.retry_at=now+2000;return; }
    lyr.known=true;lyr.phase=l->phase;
    if(l->phase==CAT_LYRICS_LOADING) { lyr.retry_at=now+800;return; }
    if(l->phase!=CAT_LYRICS_AVAILABLE) return;
    if(l->offset!=lyr.count) return;   /* not the window we hold next: ignore, the next due request asks again */
    if(!lyr.count) { lyr.synced=l->synced;lyr.rtl=l->rtl;snprintf(lyr.provider,sizeof lyr.provider,"%s",l->provider); }
    lyr.total=l->total;lyr.has_more=l->has_more;
    for(unsigned i=0;i<l->count&&lyr.count<LYR_MAX;i++) {
        unsigned k=lyr.count++;
        lyr.has_start[k]=l->lines[i].has_start;lyr.start_ms[k]=l->lines[i].start_ms;
        lv_label_set_text(lyr_labels[k],l->lines[i].text[0]?l->lines[i].text:" ");   /* an empty line is a stanza break */
        lv_obj_set_style_base_dir(lyr_labels[k],lyr.rtl?LV_BASE_DIR_RTL:LV_BASE_DIR_LTR,0);
        hidden(lyr_labels[k],false);
    }
}
static void lyrics_line_tap(lv_event_t *event) {
    unsigned k=(unsigned)(uintptr_t)lv_event_get_user_data(event);
    if(lv_event_get_code(event)!=LV_EVENT_SHORT_CLICKED||k>=lyr.count||!lyr.synced||!lyr.has_start[k]||!can_seek()) return;
    seek_target_ms=lyr.start_ms[k];seek_hold_until=sp_now_ms()+4000;seek_generation=client.state.playback.generation;
    lyr.user_until=0;
    begin(CAT_SEEK,NULL,(uint32_t)lyr.start_ms[k],client.state.playback.generation,0);
    render();
}
static void lyrics_scrolled(lv_event_t *event) {
    (void)event;
    if(touch_down()) lyr.user_until=sp_now_ms()+5000;   /* a reader scrolling away pauses the follow for 5 s */
    bool on=lyr_list&&!lv_obj_has_flag(lyr_list,LV_OBJ_FLAG_HIDDEN);
    hidden(lyr_fade_top,!on||lv_obj_get_scroll_y(lyr_list)<=4);hidden(lyr_fade_bottom,!on||lv_obj_get_scroll_bottom(lyr_list)<=4);
}
static void open_lyrics(lv_event_t *event) {
    if(!clicked(event)||!client.lyrics_capable) return;
    view=VIEW_LYRICS;lyr.user_until=0;lyr.current=-1;
    lyrics_request(sp_now_ms());render();
}
static void render_lyrics(bool on) {
    hidden(lyr_panel,!on);
    if(!on) return;
    const cat_playback *p=&client.state.playback;uint64_t now=sp_now_ms(),at=0,length=0;
    label_text(lv_obj_get_child(lyr_collapse,1),named()?named_title():"Lyrics");
    const char *state=NULL;
    if(!client.lyrics_capable) state="Lyrics aren't available\non this Spotify service";
    else if(playback_failed()) state="Nothing is playing";
    else if(!lyr.known||lyr.phase==CAT_LYRICS_LOADING) state="Loading lyrics...";
    else if(lyr.phase==CAT_LYRICS_UNAVAILABLE) state="No lyrics for this song";
    else if(lyr.phase==CAT_LYRICS_FORBIDDEN) state="Lyrics aren't available\nfor this account";
    else if(lyr.phase==CAT_LYRICS_ERROR) state="Couldn't load lyrics";
    else if(!lyr.count) state="No lyrics for this song";
    hidden(lyr_state,!state);if(state) label_text(lyr_state,state);
    lv_obj_set_style_text_color(lyr_state,sp(lyr.phase==CAT_LYRICS_ERROR?SP_DANGER:SP_TEXT2),0);
    hidden(lyr_list,state!=NULL);
    char credit[232]="";
    if(!state&&lyr.provider[0]) snprintf(credit,sizeof credit,"Lyrics by %s",lyr.provider);
    hidden(lyr_credit,!credit[0]);label_text(lyr_credit,credit);
    if(state) { hidden(lyr_fade_top,true);hidden(lyr_fade_bottom,true);return; }
    /* the sung line: native's position, carried forward between polls while playing */
    int current=-1;
    if(lyr.synced&&progress_numbers(&at,&length)) {
        if(!strcmp(p->phase,"playing")&&lyr.status_pos==at&&lyr.status_at) at+=now-lyr.status_at; else { lyr.status_pos=at;lyr.status_at=now; }
        for(unsigned i=0;i<lyr.count;i++) if(lyr.has_start[i]&&lyr.start_ms[i]<=at+250) current=(int)i;
    }
    for(unsigned i=0;i<lyr.count;i++)
        lv_obj_set_style_text_color(lyr_labels[i],sp(!lyr.synced||(int)i==current?SP_TEXT:SP_TEXT2),0);
    if(current!=lyr.current) {
        lyr.current=current;
        if(current>=0&&now>=lyr.user_until) {   /* centre the sung line on the glass */
            /* absolute centres, so the list's padding and the current scroll are accounted for (#44) */
            lv_obj_update_layout(lyr_list);lv_area_t line,box_area;
            lv_obj_get_coords(lyr_labels[current],&line);lv_obj_get_coords(lyr_list,&box_area);
            int32_t y=lv_obj_get_scroll_y(lyr_list)+(line.y1+line.y2)/2-(box_area.y1+box_area.y2)/2;
            lv_obj_scroll_to_y(lyr_list,y<0?0:y,lyrics_anim?LV_ANIM_ON:LV_ANIM_OFF);
        }
    }
    lyrics_scrolled(NULL);
}
static void build_lyrics(lv_obj_t *root) {
    lyr_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(lyr_panel,LV_OPA_COVER,0);lv_obj_remove_flag(lyr_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    /* the header names the song and returns to Now Playing, like Now Playing's own source line */
    lyr_collapse=button(lyr_panel,110,18,140,36,NULL,leave_playing,NULL,"spotify.lyrics.close");
    lv_obj_set_style_radius(lyr_collapse,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(lyr_collapse,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(lyr_collapse,LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_ext_click_area(lyr_collapse,6);
    lv_obj_t *mark=glyph(lyr_collapse,LV_SYMBOL_DOWN,ui_face(14),SP_TEXT2);lv_obj_align(mark,LV_ALIGN_LEFT_MID,10,0);
    lv_obj_t *name=lv_label_create(lyr_collapse);lv_obj_set_width(name,100);lv_label_set_long_mode(name,LV_LABEL_LONG_DOT);
    lv_obj_set_style_text_font(name,user_face(14),0);lv_obj_set_style_text_color(name,sp(SP_TEXT2),0);
    lv_obj_align(name,LV_ALIGN_LEFT_MID,30,0);lv_label_set_text(name,"Lyrics");
    /* one centred column; its width follows the circle's widest band, its edges fade */
    lyr_list=lv_obj_create(lyr_panel);lv_obj_remove_style_all(lyr_list);lv_obj_set_pos(lyr_list,44,60);lv_obj_set_size(lyr_list,272,240);
    lv_obj_set_flex_flow(lyr_list,LV_FLEX_FLOW_COLUMN);lv_obj_set_flex_align(lyr_list,LV_FLEX_ALIGN_START,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(lyr_list,2,0);lv_obj_set_style_pad_ver(lyr_list,100,0);   /* room to centre the first and last lines */
    lv_obj_set_scroll_dir(lyr_list,LV_DIR_VER);lv_obj_set_scrollbar_mode(lyr_list,LV_SCROLLBAR_MODE_OFF);
    lv_obj_add_flag(lyr_list,LV_OBJ_FLAG_SCROLL_MOMENTUM);
    lv_obj_add_event_cb(lyr_list,lyrics_scrolled,LV_EVENT_SCROLL,NULL);
    for(unsigned i=0;i<LYR_MAX;i++) {
        lv_obj_t *t=lv_label_create(lyr_list);lyr_labels[i]=t;
        lv_obj_set_width(t,248);lv_label_set_long_mode(t,LV_LABEL_LONG_WRAP);lv_obj_set_style_text_align(t,LV_TEXT_ALIGN_CENTER,0);
        lv_obj_set_style_text_font(t,user_face(20),0);lv_obj_set_style_text_color(t,sp(SP_TEXT2),0);lv_label_set_text(t,"");
        lv_obj_set_style_pad_ver(t,8,0);   /* each line is a tap target (seek there): at least 36 px tall */
        lv_obj_add_flag(t,LV_OBJ_FLAG_CLICKABLE);ui_on(t,lyrics_line_tap,LV_EVENT_SHORT_CLICKED,(void*)(uintptr_t)i,"spotify.lyrics.line",UI_CORE);
        hidden(t,true);
    }
    lyr_fade_top=box(lyr_panel,44,60,272,28,0,SP_BG);
    lv_obj_set_style_bg_grad_dir(lyr_fade_top,LV_GRAD_DIR_VER,0);lv_obj_set_style_bg_grad_color(lyr_fade_top,sp(SP_BG),0);
    lv_obj_set_style_bg_main_opa(lyr_fade_top,LV_OPA_COVER,0);lv_obj_set_style_bg_grad_opa(lyr_fade_top,LV_OPA_TRANSP,0);
    lyr_fade_bottom=box(lyr_panel,44,272,272,28,0,SP_BG);
    lv_obj_set_style_bg_grad_dir(lyr_fade_bottom,LV_GRAD_DIR_VER,0);lv_obj_set_style_bg_grad_color(lyr_fade_bottom,sp(SP_BG),0);
    lv_obj_set_style_bg_main_opa(lyr_fade_bottom,LV_OPA_TRANSP,0);lv_obj_set_style_bg_grad_opa(lyr_fade_bottom,LV_OPA_COVER,0);
    lyr_state=caption(lyr_panel,50,150,260,3*user_face(16)->line_height+6,user_face(16),SP_TEXT2,"");
    lv_label_set_long_mode(lyr_state,LV_LABEL_LONG_WRAP);
    /* the provider credit stays visible under the lyrics (required attribution) */
    lyr_credit=caption(lyr_panel,90,304,180,ui_face(14)->line_height+2,ui_face(14),SP_TEXT2,"");lv_label_set_long_mode(lyr_credit,LV_LABEL_LONG_DOT);
    hidden(lyr_panel,true);lyrics_forget();
}
