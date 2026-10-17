/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: Settings (reached from Home): the album-art style, the account entry and the build.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- settings ----------------
 * UI-owned, one small text file next to native's data (never native's vault): "album_art=square|circle\n". Read once
 * when the screen is built; written atomically (an exclusive 0600 temp file, fsync, rename) on every change, so a
 * power cut leaves either the old or the new file. Anything unreadable means the defaults. */
#ifdef DISKOS_HOST
static const char *settings_path="ui-settings";   /* host tests run in their private output directory */
#else
static const char *settings_path="/usr/data/disc-spotify/ui-settings";
#endif
static lv_obj_t *settings_panel, *art_square, *art_circle, *settings_account;
static void settings_load(void) {
    album_art=ART_SQUARE;
    int fd=open(settings_path,O_RDONLY|O_NOFOLLOW|O_CLOEXEC);
    if(fd<0) return;
    char text[128];ssize_t n=read(fd,text,sizeof text-1);close(fd);
    if(n<=0) return;
    text[n]=0;
    for(char *line=text;line&&*line;) {
        char *end=strchr(line,'\n');if(end) *end=0;
        if(!strcmp(line,"album_art=circle")) album_art=ART_CIRCLE;
        else if(!strcmp(line,"album_art=square")) album_art=ART_SQUARE;
        line=end?end+1:NULL;
    }
}
static bool settings_save(void) {
    char temp[160],body[64];
    int length=snprintf(body,sizeof body,"album_art=%s\n",album_art==ART_CIRCLE?"circle":"square");
    if(snprintf(temp,sizeof temp,"%s.tmp",settings_path)>=(int)sizeof temp) return false;
    unlink(temp);   /* a temp file a power cut left behind */
    int fd=open(temp,O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC,0600);
    if(fd<0) return false;
    bool ok=write(fd,body,(size_t)length)==length;
    ok=fsync(fd)==0&&ok;ok=close(fd)==0&&ok;
    if(!ok||rename(temp,settings_path)) { unlink(temp);return false; }
    return true;
}
/* a pressed choice: the one look Now Playing uses from now on; a failed save keeps it for this run and says so */
static void art_choose(lv_event_t *event) {
    if(!clicked(event)) return;
    art_style chosen=(art_style)(uintptr_t)lv_event_get_user_data(event);
    if(chosen==album_art) return;
    album_art=chosen;
    if(!settings_save()) ui_toast("Couldn't save the setting");
    render();
}
static void open_settings(lv_event_t *event) {
    if(!clicked(event)||!visible) return;
    view=VIEW_SETTINGS;render();
}
/* a choice chip: a small preview of the shape, then its name; Spotify green when chosen */
static lv_obj_t *art_option(int x,const char *name,art_style style,const char *action) {
    lv_obj_t *chip=outline(settings_panel,x,136,114,44,NULL,art_choose,(void*)(uintptr_t)style,action);
    lv_obj_set_flex_flow(chip,LV_FLEX_FLOW_ROW);lv_obj_set_flex_align(chip,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(chip,7,0);
    lv_obj_t *shape=box(chip,0,0,14,14,style==ART_CIRCLE?LV_RADIUS_CIRCLE:3,SP_TEXT);lv_obj_set_style_bg_opa(shape,LV_OPA_TRANSP,0);
    lv_obj_set_style_border_width(shape,2,0);
    lv_obj_t *label=lv_label_create(chip);lv_label_set_text(label,name);
    lv_obj_set_style_text_font(label,user_face(14),0);
    return chip;
}
static void chip_look(lv_obj_t *chip,bool on) {
    lv_obj_t *shape=lv_obj_get_child(chip,0),*label=lv_obj_get_child(chip,1);
    lv_obj_set_style_bg_color(chip,sp(on?SP_GREEN:SP_RAISED),0);lv_obj_set_style_bg_opa(chip,on?LV_OPA_COVER:LV_OPA_TRANSP,0);
    lv_obj_set_style_border_color(chip,sp(on?SP_GREEN:SP_TEXT2),0);
    lv_obj_set_style_text_color(label,sp(on?SP_INK:SP_TEXT),0);lv_obj_set_style_border_color(shape,sp(on?SP_INK:SP_TEXT),0);
}
static void build_settings(lv_obj_t *root) {
    settings_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(settings_panel,LV_OPA_TRANSP,0);lv_obj_remove_flag(settings_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    caption(settings_panel,60,110,240,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"Album art on Now Playing");
    art_square=art_option(62,"Square",ART_SQUARE,"spotify.settings.art.square");
    art_circle=art_option(184,"Full circle",ART_CIRCLE,"spotify.settings.art.circle");
    /* the account entry: the Spotify sign-in this DISC keeps, and the way to sign out */
    settings_account=button(settings_panel,56,204,248,56,NULL,open_account,NULL,"spotify.account.open");
    lv_obj_set_style_radius(settings_account,R_CARD,0);lv_obj_set_style_bg_color(settings_account,sp(SP_SURFACE),0);
    spotify_icon(settings_account,14,16,24);
    lv_obj_t *name=caption(settings_account,50,9,160,user_face(16)->line_height+2,user_face(16),SP_TEXT,"Spotify account");
    lv_obj_set_style_text_align(name,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(name,LV_LABEL_LONG_DOT);
    lv_obj_t *state=caption(settings_account,50,30,160,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"Signed in");
    lv_obj_set_style_text_align(state,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(state,LV_LABEL_LONG_DOT);
    lv_obj_t *chevron=glyph(settings_account,LV_SYMBOL_RIGHT,ui_face(16),SP_TEXT2);lv_obj_align(chevron,LV_ALIGN_RIGHT_MID,-14,0);
    /* which build this is, for bug reports (scripts/build-ui.sh writes disc_version.h from firmware/VERSION) */
    /* one line: a release build's version ("0.1.0-dev+76a424c") is longer than the host tests' "dev" and wrapped under
     * the glass on the device; the chord at y 280 is ~290 px, so 250 px with an ellipsis always fits */
    lv_obj_t *version=caption(settings_panel,55,280,250,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"DISC Spotify " DISC_SPOTIFY_VERSION);
    lv_label_set_long_mode(version,LV_LABEL_LONG_DOT);
    hidden(settings_panel,true);
}
static void render_settings_page(bool on) {
    hidden(settings_panel,!on);
    if(!on) return;
    header_title(true,"Settings");
    chip_look(art_square,album_art==ART_SQUARE);chip_look(art_circle,album_art==ART_CIRCLE);
    enabled(settings_account,can_logout());
}
