/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: construction: the LVGL tree of every view.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- construction ---------------- */
static lv_obj_t *transport(lv_obj_t *parent,int x,int y,int size,const char *symbol,const lv_font_t *font,lv_event_cb_t cb,void *data,const char *action);
static lv_obj_t *button(lv_obj_t *root,int x,int y,int width,int height,const char *caption,lv_event_cb_t cb,void *data,const char *action) {
    lv_obj_t *object=lv_button_create(root); lv_obj_remove_style_all(object);
    lv_obj_set_pos(object,x,y); lv_obj_set_size(object,width,height); lv_obj_clear_flag(object,LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_set_style_radius(object,12,0); lv_obj_set_style_bg_opa(object,LV_OPA_COVER,0);
    lv_obj_set_style_bg_color(object,sp(SP_RAISED),0); lv_obj_set_style_bg_color(object,sp(SP_PRESSED),LV_STATE_PRESSED);
    lv_obj_set_style_opa(object,LV_OPA_40,LV_STATE_DISABLED); if(cb) ui_on(object,cb,LV_EVENT_CLICKED,data,action,UI_CORE);
    if(caption) { lv_obj_t *label=lv_label_create(object); lv_label_set_text(label,caption); lv_obj_set_style_text_font(label,ui_face(16),0); lv_obj_set_style_text_color(label,sp(SP_TEXT),0); lv_obj_center(label); }
    return object;
}
/* Spotify's primary action: a green pill with black text */
static lv_obj_t *primary(lv_obj_t *root,int x,int y,int width,int height,const char *caption,lv_event_cb_t cb,void *data,const char *action) {
    lv_obj_t *object=button(root,x,y,width,height,caption,cb,data,action);
    lv_obj_set_style_radius(object,LV_RADIUS_CIRCLE,0);
    lv_obj_set_style_bg_color(object,sp(SP_GREEN),0);lv_obj_set_style_bg_color(object,sp(SP_GREEN),LV_STATE_PRESSED);
    lv_obj_set_style_bg_opa(object,LV_OPA_80,LV_STATE_PRESSED);
    if(caption) lv_obj_set_style_text_color(lv_obj_get_child(object,0),sp(SP_INK),0);
    return object;
}
/* a quiet outline pill for secondary actions */
static lv_obj_t *outline(lv_obj_t *root,int x,int y,int width,int height,const char *caption,lv_event_cb_t cb,void *data,const char *action) {
    lv_obj_t *object=button(root,x,y,width,height,caption,cb,data,action);
    lv_obj_set_style_radius(object,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(object,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(object,LV_OPA_COVER,LV_STATE_PRESSED);
    lv_obj_set_style_border_width(object,1,0);lv_obj_set_style_border_color(object,sp(SP_TEXT2),0);
    return object;
}
static lv_obj_t *caption(lv_obj_t *parent,int x,int y,int width,int height,const lv_font_t *font,uint32_t color,const char *value) {
    lv_obj_t *label=lv_label_create(parent);
    lv_obj_set_pos(label,x,y);lv_obj_set_size(label,width,height);
    lv_obj_set_style_text_font(label,font,0);lv_obj_set_style_text_color(label,sp(color),0);
    lv_obj_set_style_text_align(label,LV_TEXT_ALIGN_CENTER,0);lv_label_set_text(label,value);
    return label;
}
static lv_obj_t *glyph(lv_obj_t *parent,const char *symbol,const lv_font_t *font,uint32_t color) {
    lv_obj_t *label=lv_label_create(parent);lv_label_set_text(label,symbol);
    lv_obj_set_style_text_font(label,font,0);lv_obj_set_style_text_color(label,sp(color),0);lv_obj_center(label);
    return label;
}
static lv_obj_t *box(lv_obj_t *parent,int x,int y,int width,int height,int radius,uint32_t color) {
    lv_obj_t *object=lv_obj_create(parent);lv_obj_remove_style_all(object);
    lv_obj_set_pos(object,x,y);lv_obj_set_size(object,width,height);lv_obj_clear_flag(object,LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_clear_flag(object,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(object,LV_OBJ_FLAG_EVENT_BUBBLE);
    lv_obj_set_style_radius(object,radius,0);lv_obj_set_style_bg_color(object,sp(color),0);lv_obj_set_style_bg_opa(object,LV_OPA_COVER,0);
    return object;
}
/* The Riffnook mark (Soft orbit; product.h names the product): an ivory orbit around a burnt-orange record, the reverse
 * for this black screen. Not Spotify's logo, which we have no licence for. The coverage masks come from the artwork
 * (ui/tools/gen_product_mark.py; LVGL here has no vector renderer), at 40 px (sign-in, launcher, About) and 24 px (Home
 * header); each size is coloured once into a static image with a transparent ground. */
#include "product_mark.h"
static void keep_spotify_styles(lv_obj_t *object);
static const lv_image_dsc_t *mark_image(bool large) {
    static uint8_t pixels_large[40*40*4],pixels_small[24*24*4];
    static lv_image_dsc_t images[2];
    lv_image_dsc_t *d=&images[large];
    if(d->data) return d;
    unsigned size=large?40:24;uint8_t *p=large?pixels_large:pixels_small;
    const uint8_t *orbit=large?mark_orbit_40:mark_orbit_24,*record=large?mark_record_40:mark_record_24;
    for(unsigned i=0;i<size*size;i++) {
        /* the two shapes never overlap; a pixel in the narrow gap may hold a little of each */
        unsigned a=orbit[i],b=record[i],sum=a+b;
        for(unsigned c=0;c<3;c++) p[i*4+c]=sum?(uint8_t)((((SP_IVORY>>(8*c))&0xFF)*a+((SP_ORANGE>>(8*c))&0xFF)*b+sum/2)/sum):0;   /* B, G, R */
        p[i*4+3]=(uint8_t)LV_MIN(sum,255u);
    }
    d->header.magic=LV_IMAGE_HEADER_MAGIC;d->header.cf=LV_COLOR_FORMAT_ARGB8888;d->header.w=d->header.h=size;d->header.stride=size*4;
    d->data_size=size*size*4;d->data=p;
    return d;
}
static lv_obj_t *product_mark(lv_obj_t *parent,int x,int y,int size) {
    lv_obj_t *mark=lv_image_create(parent);lv_image_set_src(mark,mark_image(size>=40));lv_obj_set_pos(mark,x,y);
    lv_obj_remove_flag(mark,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(mark,LV_OBJ_FLAG_EVENT_BUBBLE);
    return mark;
}
/* A flavor's app landing page (Disco): the large mark at twice its size, 80 px, centred in the caller's circle */
lv_obj_t *spotify_landing_mark(lv_obj_t *parent) {
    lv_obj_t *mark=product_mark(parent,0,0,40);
    lv_obj_set_size(mark,80,80);lv_image_set_antialias(mark,true);lv_image_set_scale(mark,2*LV_SCALE_NONE);lv_obj_center(mark);
    return mark;
}
/* the Spotify account (Settings row, account sheet): a head and shoulders from primitives, the shoulders a pill the
 * glyph's own square clips */
static lv_obj_t *account_glyph(lv_obj_t *parent,int x,int y,int size,uint32_t color) {
    lv_obj_t *glyph_box=box(parent,x,y,size,size,0,SP_BG);lv_obj_set_style_bg_opa(glyph_box,LV_OPA_TRANSP,0);
    int head=size*5/12,body=size*3/4;
    box(glyph_box,(size-head)/2,size/12,head,head,LV_RADIUS_CIRCLE,color);
    box(glyph_box,(size-body)/2,size*7/12,body,size*2/3,LV_RADIUS_CIRCLE,color);
    return glyph_box;
}
/* A flavor's own app row (Disco's 46 px Apps and Choose tiles, its 28 px All apps icons): the mark on black, centred */
void spotify_shelf_mark(lv_obj_t *tile, bool large) {
    lv_obj_set_style_bg_color(tile, sp(SP_INK), 0);
    lv_obj_center(product_mark(tile, 0, 0, large ? 40 : 24));
}
/* The Apps launcher tile (apps.c): the Riffnook mark and name. Black whatever the theme like the screen it opens,
 * with a white caption; same size/radius as its neighbours. */
lv_obj_t *spotify_launcher_tile(lv_obj_t *grid,lv_event_cb_t cb,const char *action) {
    lv_obj_t *tile=lv_button_create(grid);lv_obj_remove_style_all(tile);
    lv_obj_set_size(tile,128,108);lv_obj_set_style_radius(tile,18,0);
    lv_obj_set_style_bg_color(tile,sp(SP_INK),0);lv_obj_set_style_bg_opa(tile,LV_OPA_COVER,0);
    lv_obj_set_style_border_width(tile,1,0);lv_obj_set_style_border_color(tile,sp(SP_RAISED),0);
    lv_obj_set_style_border_color(tile,sp(SP_GREEN),LV_STATE_PRESSED);lv_obj_set_style_border_width(tile,2,LV_STATE_PRESSED);
    /* no ext_click_area: the 128x108 tile is target enough, and in the Apps grid (44,74 272x252) the old 4 px extension put
     * the hit area's top-right corner within 8 px of the round glass */
    lv_obj_clear_flag(tile,LV_OBJ_FLAG_SCROLLABLE);
    ui_on(tile,cb,LV_EVENT_CLICKED,NULL,action,UI_CORE);
    product_mark(tile,44,16,40);
    lv_obj_t *label=lv_label_create(tile);lv_label_set_text(label,PRODUCT_NAME);
    lv_obj_set_style_text_font(label,ui_face(14),0);lv_obj_set_style_text_color(label,sp(SP_TEXT),0);
    lv_obj_align(label,LV_ALIGN_BOTTOM_MID,0,-14);
    keep_spotify_styles(tile);   /* the theme pass restyled it on the device (grey, round): it keeps its own styling */
    return tile;
}
/* a search glass from primitives (the built-in symbol font has none): a ring and a short handle; (x,y) is the ring's
 * top-left (18,15 centres it in a 48 px pill) */
static void magnifier_at(lv_obj_t *parent,int x,int y,uint32_t color) {
    lv_obj_t *ring=box(parent,x,y,13,13,LV_RADIUS_CIRCLE,SP_BG);lv_obj_set_style_bg_opa(ring,LV_OPA_TRANSP,0);
    lv_obj_set_style_border_width(ring,2,0);lv_obj_set_style_border_color(ring,sp(color),0);
    static const lv_point_precise_t handle[2]={{0,0},{5,5}};
    lv_obj_t *line=lv_line_create(parent);lv_line_set_points(line,handle,2);lv_obj_set_pos(line,x+11,y+11);
    lv_obj_set_style_line_width(line,2,0);lv_obj_set_style_line_color(line,sp(color),0);lv_obj_set_style_line_rounded(line,true,0);
    lv_obj_clear_flag(line,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(line,LV_OBJ_FLAG_EVENT_BUBBLE);
}
static void magnifier(lv_obj_t *parent) { magnifier_at(parent,18,15,SP_BG); }
/* a 40 px diagonal gradient (LVGL draws only horizontal/vertical ones here), made once into a static RGB888 image */
#define TILE_ART 40
static uint8_t tile_pixels[3][TILE_ART*TILE_ART*3];
static lv_image_dsc_t tile_images[3];
static const lv_image_dsc_t *diagonal(unsigned slot,uint32_t from,uint32_t to) {
    uint8_t *p=tile_pixels[slot];
    for(unsigned y=0;y<TILE_ART;y++) for(unsigned x=0;x<TILE_ART;x++) {
        unsigned t=(x+y)*255/(2*(TILE_ART-1));
        for(unsigned c=0;c<3;c++) {   /* B, G, R */
            unsigned a=(from>>(8*c))&0xFF,b=(to>>(8*c))&0xFF;
            p[(y*TILE_ART+x)*3+c]=(uint8_t)((a*(255-t)+b*t+127)/255);
        }
    }
    lv_image_dsc_t *d=&tile_images[slot];memset(d,0,sizeof *d);
    d->header.magic=LV_IMAGE_HEADER_MAGIC;d->header.cf=LV_COLOR_FORMAT_RGB888;d->header.w=d->header.h=TILE_ART;d->header.stride=TILE_ART*3;
    d->data_size=sizeof tile_pixels[slot];d->data=p;
    return d;
}
static lv_obj_t *tile(lv_obj_t *parent,int x,const char *name,const char *symbol,list_root kind,const char *action) {
    lv_obj_t *object=button(parent,x,142,100,94,NULL,browse,(void*)(uintptr_t)kind,action);
    lv_obj_set_style_bg_color(object,sp(SP_SURFACE),0);lv_obj_set_style_radius(object,R_CARD,0);
    lv_obj_t *art=box(object,30,14,TILE_ART,TILE_ART,R_ART,SP_RAISED);lv_obj_set_style_clip_corner(art,true,0);
    unsigned slot=kind==ROOT_LIKED?0:kind==ROOT_ALBUMS?1:2;
    lv_obj_t *wash=lv_image_create(art);lv_obj_set_pos(wash,0,0);lv_obj_set_size(wash,TILE_ART,TILE_ART);
    lv_image_set_src(wash,diagonal(slot,slot==0?SP_LIKED_A:slot==1?SP_ALBUMS_A:SP_PLAYLISTS_A,slot==0?SP_LIKED_B:slot==1?SP_ALBUMS_B:SP_PLAYLISTS_B));
    lv_obj_remove_flag(wash,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(wash,LV_OBJ_FLAG_EVENT_BUBBLE);
    glyph(art,symbol,ui_face(20),SP_TEXT);
    lv_obj_t *label=caption(object,4,62,92,user_face(14)->line_height+2,user_face(14),SP_TEXT,name);
    lv_label_set_long_mode(label,LV_LABEL_LONG_DOT);
    return object;
}
static void build_header(lv_obj_t *root) {
    back_button=lv_button_create(root);lv_obj_remove_style_all(back_button);
    lv_obj_set_pos(back_button,BACK_X,BACK_Y);lv_obj_set_size(back_button,44,44);lv_obj_set_ext_click_area(back_button,0);   /* any reach toward the rim ends < 8 px inside the glass */
    lv_obj_set_style_radius(back_button,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(back_button,sp(SP_RAISED),LV_STATE_PRESSED);
    lv_obj_set_style_bg_opa(back_button,LV_OPA_COVER,LV_STATE_PRESSED);
    ui_on(back_button,header_back,LV_EVENT_CLICKED,NULL,"nav.back",UI_CORE);
    glyph(back_button,LV_SYMBOL_LEFT,ui_face(20),SP_TEXT);
    header_logo=product_mark(root,168,44,24);
    /* every list's header: "< Title" as one back button, centred at the top of the glass (render sizes it) */
    title_back=button(root,(360-TITLE_MAX_W)/2,TITLE_Y,TITLE_MAX_W,TITLE_H,NULL,header_back,NULL,"spotify.list.back");
    lv_obj_set_style_radius(title_back,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(title_back,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(title_back,LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_ext_click_area(title_back,0);   /* hit area = drawn, 8.4 px inside */
    title_chevron=glyph(title_back,LV_SYMBOL_LEFT,theme_font_base(18),SP_TEXT);
    title_label=lv_label_create(title_back);lv_label_set_long_mode(title_label,LV_LABEL_LONG_DOT);lv_label_set_text(title_label,"");
    lv_obj_set_style_text_font(title_label,ui_face(20),0);lv_obj_set_style_text_color(title_label,sp(SP_TEXT),0);
    hidden(title_back,true);
}
static void build_home(lv_obj_t *root) {
    home=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(home,LV_OPA_TRANSP,0);lv_obj_remove_flag(home,LV_OBJ_FLAG_EVENT_BUBBLE);
    /* Spotify's own search affordance: the first, largest control */
    home_search=button(home,52,86,256,48,NULL,edit,NULL,"spotify.catalog.search");
    lv_obj_set_style_radius(home_search,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(home_search,sp(SP_TEXT),0);
    lv_obj_set_style_bg_color(home_search,sp(SP_TEXT2),LV_STATE_PRESSED);
    magnifier(home_search);
    lv_obj_t *hint=lv_label_create(home_search);lv_label_set_text(hint,"Search songs");
    lv_obj_set_style_text_font(hint,ui_face(16),0);lv_obj_set_style_text_color(hint,sp(SP_BG),0);lv_obj_align(hint,LV_ALIGN_LEFT_MID,48,0);
    home_liked=tile(home,24,"Liked Songs",LV_SYMBOL_AUDIO,ROOT_LIKED,"spotify.catalog.liked");
    home_albums=tile(home,130,"Albums",LV_SYMBOL_IMAGE,ROOT_ALBUMS,"spotify.catalog.albums");
    home_playlists=tile(home,236,"Playlists",LV_SYMBOL_LIST,ROOT_PLAYLISTS,"spotify.catalog.playlists");
    /* the now-playing slot is always there, so nothing moves when playback starts */
    home_idle=box(home,56,241,248,52,R_CARD,SP_SURFACE);   /* the same slot as the mini-player */
    lv_obj_t *idle_art=box(home_idle,8,6,40,40,R_ART,SP_RAISED);glyph(idle_art,LV_SYMBOL_AUDIO,ui_face(16),SP_TEXT2);
    idle_title=caption(home_idle,56,6,180,user_face(16)->line_height,user_face(16),SP_TEXT,"Nothing playing");
    lv_obj_set_style_text_align(idle_title,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(idle_title,LV_LABEL_LONG_DOT);
    idle_note=caption(home_idle,56,28,180,user_face(14)->line_height,user_face(14),SP_TEXT2,"Pick a song to start");
    lv_obj_set_style_text_align(idle_note,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(idle_note,LV_LABEL_LONG_DOT);
    /* the card spans the toggle too (a mini-player), so the toggle no longer floats beside it */
    home_card=button(home,56,241,248,52,NULL,open_playing,NULL,"spotify.nowplaying.open");
    lv_obj_set_style_bg_color(home_card,sp(SP_SURFACE),0);lv_obj_set_style_radius(home_card,R_CARD,0);
    lv_obj_t *card_art=box(home_card,8,6,40,40,R_ART,SP_RAISED);lv_obj_set_style_clip_corner(card_art,true,0);
    card_note=glyph(card_art,LV_SYMBOL_AUDIO,ui_face(16),SP_GREEN);
    /* the Now Playing cover (148 px) shown at 40 px: one fetch serves both, so opening Now Playing shows it at once */
    card_image=lv_image_create(card_art);lv_obj_set_size(card_image,40,40);lv_obj_center(card_image);
    lv_image_set_inner_align(card_image,LV_IMAGE_ALIGN_STRETCH);lv_obj_clear_flag(card_image,LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_flag(card_image,LV_OBJ_FLAG_EVENT_BUBBLE);hidden(card_image,true);
    card_title=caption(home_card,56,6,132,user_face(16)->line_height,user_face(16),SP_TEXT,"");
    lv_obj_set_style_text_align(card_title,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(card_title,LV_LABEL_LONG_DOT);
    card_artist=caption(home_card,56,28,132,user_face(14)->line_height,user_face(14),SP_TEXT2,"");
    lv_obj_set_style_text_align(card_artist,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(card_artist,LV_LABEL_LONG_DOT);
    card_toggle=button(home,256,245,44,44,NULL,card_toggle_cb,NULL,"spotify.playback.toggle");
    lv_obj_set_style_radius(card_toggle,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(card_toggle,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(card_toggle,LV_OPA_COVER,LV_STATE_PRESSED);
    card_glyph=glyph(card_toggle,LV_SYMBOL_PAUSE,ui_face(20),SP_TEXT);
    /* the bottom of the circle is narrow: two small labelled pills, Recent and Settings (icons alone were ambiguous, #45);
     * 5 px under the card and 8 px apart, with no touch margin: their hit areas are the drawn 104..256 x 298..334, whose
     * outer corners are 8.3 px inside the glass. Settings holds the album-art look, the account (sign out) and
     * the build. */
    home_recent=outline(home,104,298,72,36,"Recent",browse,(void*)(uintptr_t)ROOT_RECENT,"spotify.recent.open");
    home_settings=outline(home,184,298,72,36,"Settings",open_settings,NULL,"spotify.settings.open");
    for(lv_obj_t *b=home_recent;b;b=b==home_recent?home_settings:NULL) {
        lv_obj_t *t=lv_obj_get_child(b,0);lv_obj_set_style_text_font(t,user_face(14),0);lv_obj_set_style_text_color(t,sp(SP_TEXT2),0);
        lv_obj_set_ext_click_area(b,0);
    }
}
static lv_obj_t *page_button(const char *text,bool forward,const char *action,int width) {
    lv_obj_t *object=button(list,0,0,width,forward?48:PAGE_H,text,page_turn,(void*)(uintptr_t)forward,action);
    lv_obj_set_style_radius(object,LV_RADIUS_CIRCLE,0);
    if(!forward) { lv_obj_set_style_bg_opa(object,LV_OPA_TRANSP,0);lv_obj_set_style_bg_opa(object,LV_OPA_COVER,LV_STATE_PRESSED);
                   lv_obj_set_style_text_color(lv_obj_get_child(object,0),sp(SP_TEXT2),0); }
    lv_obj_add_event_cb(object,catalog_press,LV_EVENT_PRESSED,&page_gestures[forward?1:0]);
    return object;
}
/* the real cover over its placeholder: unaltered pixels, the parent's radius clips the corners */
static lv_obj_t *art_image(lv_obj_t *parent,int side) {
    lv_obj_t *image=lv_image_create(parent);
    lv_obj_set_pos(image,0,0);lv_obj_set_size(image,side,side);
    lv_obj_remove_flag(image,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(image,LV_OBJ_FLAG_EVENT_BUBBLE);lv_obj_add_flag(image,LV_OBJ_FLAG_HIDDEN);
    return image;
}
static void build_list(lv_obj_t *root) {
    list=lv_obj_create(root); lv_obj_remove_style_all(list); lv_obj_set_pos(list,COL_X,COL_Y); lv_obj_set_size(list,COL_W,COL_H);
    lv_obj_set_style_pad_row(list,2,0); lv_obj_set_flex_flow(list,LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(list,LV_FLEX_ALIGN_START,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER);
    lv_obj_set_scroll_dir(list,LV_DIR_VER); lv_obj_set_scrollbar_mode(list,LV_SCROLLBAR_MODE_ACTIVE);
    lv_obj_add_flag(list,LV_OBJ_FLAG_SCROLL_MOMENTUM);
    lv_obj_add_event_cb(list,art_scrolled,LV_EVENT_SCROLL_END,NULL);   /* rows that scroll into view may want art */
    lv_obj_add_event_cb(list,list_scrolling,LV_EVENT_SCROLL,NULL);
    lv_obj_add_event_cb(list,list_scroll_begin,LV_EVENT_SCROLL_BEGIN,NULL);
    lv_obj_add_event_cb(list,list_scroll_end,LV_EVENT_SCROLL_END,NULL);   /* the end of a window loads the next */
    list_head=box(list,0,0,COL_W,HEAD_H,0,SP_BG);lv_obj_set_style_bg_opa(list_head,LV_OPA_TRANSP,0);
    head_title=caption(list_head,8,4,COL_W-16,ui_face(16)->line_height+2,ui_face(16),SP_TEXT,"");lv_label_set_long_mode(head_title,LV_LABEL_LONG_DOT);
    head_sub=caption(list_head,82,23,COL_W-90,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"");lv_label_set_long_mode(head_sub,LV_LABEL_LONG_DOT);
    /* an album or playlist opens on its cover, name, Play and Shuffle (first window only; render places them) */
    head_cover=box(list_head,8,4,64,64,R_ART,SP_RAISED);lv_obj_set_style_clip_corner(head_cover,true,0);
    head_glyph=glyph(head_cover,LV_SYMBOL_AUDIO,ui_face(20),SP_TEXT2);
    head_image=lv_image_create(head_cover);lv_obj_set_size(head_image,64,64);lv_obj_center(head_image);
    lv_image_set_inner_align(head_image,LV_IMAGE_ALIGN_STRETCH);lv_obj_clear_flag(head_image,LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_flag(head_image,LV_OBJ_FLAG_EVENT_BUBBLE);hidden(head_image,true);
    head_play=primary(list_head,8,76,116,38,LV_SYMBOL_PLAY "  Play",context_play_cb,(void*)(uintptr_t)0,"spotify.context.play");
    head_shuffle=outline(list_head,132,76,116,38,LV_SYMBOL_SHUFFLE "  Shuffle",context_play_cb,(void*)(uintptr_t)1,"spotify.context.shuffle");
    hidden(head_cover,true);hidden(head_play,true);hidden(head_shuffle,true);
    query_row=button(list,0,0,COL_W,48,NULL,edit,NULL,"spotify.catalog.query");
    lv_obj_set_style_radius(query_row,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(query_row,sp(SP_TEXT),0);
    lv_obj_set_style_bg_color(query_row,sp(SP_TEXT2),LV_STATE_PRESSED);
    magnifier(query_row);
    query_label=lv_label_create(query_row); lv_label_set_text(query_label,"");
    lv_obj_set_style_text_font(query_label,user_face(16),0); lv_obj_set_style_text_color(query_label,sp(SP_BG),0);
    lv_obj_set_width(query_label,COL_W-48-24); lv_label_set_long_mode(query_label,LV_LABEL_LONG_DOT); lv_obj_align(query_label,LV_ALIGN_LEFT_MID,44,0);
    /* v8.5: "Search playlists" under the title; once searched, the query and a clear (x) that returns to the full list.
     * A quiet raised pill (the white one is Home's song Search); its x is a 36 px target inside the 44 px pill. */
    filter_row=button(list,0,0,FILTER_W,FILTER_H,NULL,filter_edit,NULL,"spotify.library.filter");
    lv_obj_set_style_radius(filter_row,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(filter_row,sp(SP_RAISED),0);
    lv_obj_set_style_bg_color(filter_row,sp(SP_PRESSED),LV_STATE_PRESSED);
    magnifier_at(filter_row,16,(FILTER_H-16)/2,SP_TEXT);
    filter_text=lv_label_create(filter_row);lv_label_set_text(filter_text,"");lv_label_set_long_mode(filter_text,LV_LABEL_LONG_DOT);
    lv_obj_set_style_text_font(filter_text,user_face(16),0);lv_obj_set_style_text_color(filter_text,sp(SP_TEXT2),0);
    lv_obj_set_size(filter_text,FILTER_W-48-18,user_face(16)->line_height);lv_obj_align(filter_text,LV_ALIGN_LEFT_MID,42,0);
    filter_clear_button=button(filter_row,FILTER_W-40,(FILTER_H-36)/2,36,36,NULL,filter_clear_cb,NULL,"spotify.library.filter.clear");
    lv_obj_set_style_radius(filter_clear_button,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(filter_clear_button,sp(SP_PRESSED),0);
    lv_obj_set_style_bg_color(filter_clear_button,sp(SP_TEXT2),LV_STATE_PRESSED);
    glyph(filter_clear_button,LV_SYMBOL_CLOSE,theme_font_base(14),SP_TEXT);
    hidden(filter_row,true);
    note_label=lv_label_create(list); lv_obj_set_width(note_label,COL_W-16); lv_label_set_long_mode(note_label,LV_LABEL_LONG_WRAP);
    lv_obj_set_style_text_font(note_label,user_face(14),0); lv_obj_set_style_text_color(note_label,sp(SP_TEXT2),0);
    lv_obj_set_style_text_align(note_label,LV_TEXT_ALIGN_CENTER,0); lv_label_set_text(note_label,"");
    retry_row=outline(list,0,0,160,PAGE_H,"Try again",retry_list,NULL,"spotify.catalog.retry");
    previous=page_button(LV_SYMBOL_UP "  Previous",false,"spotify.catalog.previous",COL_W);
    /* the card grows with its text, so its one action stays in view under one to three lines */
    state_card=box(list,0,0,COL_W,LV_SIZE_CONTENT,0,SP_BG);lv_obj_set_style_bg_opa(state_card,LV_OPA_TRANSP,0);lv_obj_remove_flag(state_card,LV_OBJ_FLAG_EVENT_BUBBLE);
    lv_obj_set_flex_flow(state_card,LV_FLEX_FLOW_COLUMN);lv_obj_set_flex_align(state_card,LV_FLEX_ALIGN_START,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(state_card,8,0);lv_obj_set_style_pad_ver(state_card,4,0);
    state_label=caption(state_card,0,0,COL_W-16,LV_SIZE_CONTENT,user_face(14),SP_TEXT2,"");
    lv_label_set_long_mode(state_label,LV_LABEL_LONG_WRAP);
    state_button=outline(state_card,0,0,136,48,NULL,card_button,NULL,"spotify.catalog.retry");
    state_button_label=lv_label_create(state_button);lv_label_set_text(state_button_label,"Try again");
    lv_obj_set_style_text_font(state_button_label,ui_face(16),0);lv_obj_set_style_text_color(state_button_label,sp(SP_TEXT),0);lv_obj_center(state_button_label);
    int title_height=user_face(16)->line_height, sub_height=user_face(14)->line_height;
    int top=(ROW_H-title_height-sub_height-2)/2;
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) {
        rows[i]=button(list,0,0,COL_W,ROW_H,NULL,NULL,NULL,NULL);
        lv_obj_set_style_bg_opa(rows[i],LV_OPA_TRANSP,0);lv_obj_set_style_bg_opa(rows[i],LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_style_radius(rows[i],R_CARD,0);
        ui_on(rows[i],row_tap,LV_EVENT_SHORT_CLICKED,(void*)(uintptr_t)i,"spotify.catalog.result",UI_CORE);
        lv_obj_add_event_cb(rows[i],row_peek,LV_EVENT_LONG_PRESSED,(void*)(uintptr_t)i);
        lv_obj_add_event_cb(rows[i],catalog_press,LV_EVENT_PRESSED,&row_gestures[i]);
        /* neutral art placeholder; the row's real art (artwork.c) shows over it while its binding holds */
        lv_obj_t *art=box(rows[i],6,8,42,42,R_ART,SP_RAISED);lv_obj_set_style_clip_corner(art,true,0);
        row_glyphs[i]=glyph(art,LV_SYMBOL_AUDIO,ui_face(16),SP_TEXT2);
        row_images[i]=art_image(art,42);
        titles[i]=lv_label_create(rows[i]); lv_obj_set_pos(titles[i],60,top); lv_obj_set_size(titles[i],COL_W-72,title_height);
        lv_obj_set_style_text_font(titles[i],user_face(16),0); lv_obj_set_style_text_color(titles[i],sp(SP_TEXT),0); lv_label_set_long_mode(titles[i],LV_LABEL_LONG_DOT); lv_label_set_text(titles[i],"");
        subtitles[i]=lv_label_create(rows[i]); lv_obj_set_pos(subtitles[i],60,top+title_height+2); lv_obj_set_size(subtitles[i],COL_W-72,sub_height);
        lv_obj_set_style_text_font(subtitles[i],user_face(14),0); lv_obj_set_style_text_color(subtitles[i],sp(SP_TEXT2),0); lv_label_set_long_mode(subtitles[i],LV_LABEL_LONG_DOT); lv_label_set_text(subtitles[i],"");
        chevrons[i]=glyph(rows[i],LV_SYMBOL_RIGHT,ui_face(16),SP_TEXT2);lv_obj_align(chevrons[i],LV_ALIGN_RIGHT_MID,-12,0);
    }
    next=page_button("Show more",true,"spotify.catalog.next",200);
    footer_label=lv_label_create(list); lv_obj_set_width(footer_label,COL_W); lv_label_set_text(footer_label,"");
    lv_obj_set_style_text_font(footer_label,user_face(14),0); lv_obj_set_style_text_color(footer_label,sp(SP_TEXT2),0);
    lv_obj_set_style_text_align(footer_label,LV_TEXT_ALIGN_CENTER,0); lv_obj_set_style_pad_ver(footer_label,8,0);
    /* the bottom slot right under the column (105..254 x 294..333, 8.5 px inside the glass) opens Now Playing; it never
     * covers rows */
    pill=button(root,105,294,150,40,NULL,open_playing,NULL,"spotify.nowplaying.open");   /* below the column, wide enough for a title */
    lv_obj_set_style_radius(pill,LV_RADIUS_CIRCLE,0);lv_obj_set_ext_click_area(pill,0);   /* hit area = drawn, 8.5 px inside */
    pill_note=glyph(pill,LV_SYMBOL_AUDIO,ui_face(16),SP_GREEN);lv_obj_align(pill_note,LV_ALIGN_LEFT_MID,14,0);
    pill_text=lv_label_create(pill); lv_obj_set_size(pill_text,102,user_face(14)->line_height); lv_label_set_long_mode(pill_text,LV_LABEL_LONG_DOT); lv_label_set_text(pill_text,"");   /* one line: the dots need a fixed height */
    lv_obj_set_style_text_font(pill_text,user_face(14),0); lv_obj_set_style_text_color(pill_text,sp(SP_TEXT),0); lv_obj_align(pill_text,LV_ALIGN_LEFT_MID,36,0);
    /* edge fades over the column (not clickable: taps reach the rows underneath) */
    fade_top=box(root,COL_X,COL_Y,COL_W,16,0,SP_BG);
    lv_obj_set_style_bg_grad_dir(fade_top,LV_GRAD_DIR_VER,0);lv_obj_set_style_bg_grad_color(fade_top,sp(SP_BG),0);
    lv_obj_set_style_bg_main_opa(fade_top,LV_OPA_COVER,0);lv_obj_set_style_bg_grad_opa(fade_top,LV_OPA_TRANSP,0);
    fade_bottom=box(root,COL_X,COL_Y+COL_H-28,COL_W,28,0,SP_BG);
    lv_obj_set_style_bg_grad_dir(fade_bottom,LV_GRAD_DIR_VER,0);lv_obj_set_style_bg_grad_color(fade_bottom,sp(SP_BG),0);
    lv_obj_set_style_bg_main_opa(fade_bottom,LV_OPA_TRANSP,0);lv_obj_set_style_bg_grad_opa(fade_bottom,LV_OPA_COVER,0);
    hidden(fade_top,true);hidden(fade_bottom,true);
}
static lv_obj_t *transport(lv_obj_t *parent,int x,int y,int size,const char *symbol,const lv_font_t *font,lv_event_cb_t cb,void *data,const char *action) {
    lv_obj_t *object=button(parent,x,y,size,size,NULL,cb,data,action);
    lv_obj_set_style_radius(object,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(object,LV_OPA_TRANSP,0);lv_obj_set_style_bg_opa(object,LV_OPA_COVER,LV_STATE_PRESSED);
    glyph(object,symbol,font,SP_TEXT);
    return object;
}
/* Lyrics, drawn (the subsetted icon fonts hold no text or quote glyph, and a microphone reads as "sing", not "words"):
 * a speech bubble with two lines of text in it, the secondary 22 px size, white like the other secondary icons */
static void lyrics_icon(lv_obj_t *button) {
    lv_obj_t *icon=box(button,0,0,22,21,0,SP_BG);lv_obj_set_style_bg_opa(icon,LV_OPA_TRANSP,0);lv_obj_center(icon);
    lv_obj_t *bubble=box(icon,0,0,22,16,4,SP_BG);lv_obj_set_style_bg_opa(bubble,LV_OPA_TRANSP,0);
    lv_obj_set_style_border_width(bubble,2,0);lv_obj_set_style_border_color(bubble,sp(SP_TEXT),0);
    box(icon,5,5,12,2,1,SP_TEXT);box(icon,5,9,8,2,1,SP_TEXT);
    static const lv_point_precise_t tail[3]={{5,14},{4,20},{10,15}};
    lv_obj_t *line=lv_line_create(icon);lv_line_set_points(line,tail,3);lv_obj_set_pos(line,0,0);
    lv_obj_set_style_line_width(line,2,0);lv_obj_set_style_line_color(line,sp(SP_TEXT),0);lv_obj_set_style_line_rounded(line,true,0);
    lv_obj_clear_flag(line,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(line,LV_OBJ_FLAG_EVENT_BUBBLE);
}
static void build_playing(lv_obj_t *root) {
    now_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(now_panel,LV_OPA_TRANSP,0);lv_obj_remove_flag(now_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    /* the way back down to the list: a small chevron, no text or logo (Back swipe and the List button also return) */
    now_collapse=button(now_panel,158,16,TARGET_S,36,NULL,leave_playing,NULL,"spotify.nowplaying.collapse");
    lv_obj_set_style_radius(now_collapse,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(now_collapse,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(now_collapse,LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_ext_click_area(now_collapse,5);   /* 6 reached 7.7 px from the rim */
    glyph(now_collapse,LV_SYMBOL_DOWN,theme_font_base(18),SP_TEXT2);
    /* the progress ring hugs the glass (radius 166..170), drawn first so everything else sits on top of it */
    now_ring=lv_arc_create(now_panel);lv_obj_remove_style_all(now_ring);
    lv_obj_set_pos(now_ring,10,10);lv_obj_set_size(now_ring,340,340);lv_obj_clear_flag(now_ring,LV_OBJ_FLAG_CLICKABLE);
    lv_arc_set_rotation(now_ring,270);lv_arc_set_bg_angles(now_ring,0,359);   /* LVGL reads 0..360 as an empty span for hits and drags */lv_arc_set_range(now_ring,0,1000);lv_arc_set_value(now_ring,0);
    lv_obj_set_style_arc_width(now_ring,4,LV_PART_MAIN);lv_obj_set_style_arc_color(now_ring,sp(SP_RAISED),LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(now_ring,true,LV_PART_MAIN);
    lv_obj_set_style_arc_width(now_ring,4,LV_PART_INDICATOR);lv_obj_set_style_arc_color(now_ring,sp(SP_GREEN),LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(now_ring,true,LV_PART_INDICATOR);
    lv_obj_set_style_bg_opa(now_ring,LV_OPA_TRANSP,LV_PART_KNOB);lv_obj_set_style_pad_all(now_ring,4,LV_PART_KNOB);
    lv_obj_set_style_bg_color(now_ring,sp(SP_TEXT),LV_PART_KNOB);lv_obj_set_style_radius(now_ring,LV_RADIUS_CIRCLE,LV_PART_KNOB);
    /* scrubbing: a 28 px band along the glass grabs the ring (buttons drawn above it keep their own taps) */
    lv_obj_set_ext_click_area(now_ring,24);
    lv_obj_add_flag(now_ring,LV_OBJ_FLAG_ADV_HITTEST);   /* only the ring band, never the cover/title inside it (#43) */
    lv_obj_add_event_cb(now_ring,ring_scrub,LV_EVENT_ALL,NULL);
    lv_obj_add_flag(now_ring,LV_OBJ_FLAG_HIDDEN);lv_obj_move_to_index(now_ring,0);
    /* the 148 px cover (layout N1): the real Spotify art when its exact binding holds, else a neutral placeholder;
     * art is never invented, cropped, scaled or overlaid */
    now_cover=box(now_panel,106,NP_COVER_Y,148,148,6,SP_RAISED);lv_obj_set_style_clip_corner(now_cover,true,0);
    now_glyph=glyph(now_cover,LV_SYMBOL_AUDIO,theme_font_base(20),SP_TEXT2);
    now_image=art_image(now_cover,148);
    int title_h=user_face(20)->line_height+2, artist_h=user_face(16)->line_height+2;
    /* title + one second line fit between the cover and the controls at 258: the artist, or the playback state
     * when it says more than the Pause/Resume button already does */
    int title_y=NP_TITLE_Y, artist_y=title_y+title_h, state_y=artist_y;
    /* the title keeps symmetric margins so the heart can sit at its right, as in Spotify */
    now_title=caption(now_panel,70,title_y,220,title_h,user_face(20),SP_TEXT,"");lv_label_set_long_mode(now_title,LV_LABEL_LONG_SCROLL_CIRCULAR);
    /* a scrolling title fades in and out at its ends instead of cutting letters in half (#39) */
    title_fade_l=box(now_panel,70,title_y,18,title_h,0,SP_BG);lv_obj_set_style_bg_grad_dir(title_fade_l,LV_GRAD_DIR_HOR,0);
    lv_obj_set_style_bg_grad_color(title_fade_l,sp(SP_BG),0);lv_obj_set_style_bg_main_opa(title_fade_l,LV_OPA_COVER,0);lv_obj_set_style_bg_grad_opa(title_fade_l,LV_OPA_TRANSP,0);
    title_fade_r=box(now_panel,272,title_y,18,title_h,0,SP_BG);lv_obj_set_style_bg_grad_dir(title_fade_r,LV_GRAD_DIR_HOR,0);
    lv_obj_set_style_bg_grad_color(title_fade_r,sp(SP_BG),0);lv_obj_set_style_bg_main_opa(title_fade_r,LV_OPA_TRANSP,0);lv_obj_set_style_bg_grad_opa(title_fade_r,LV_OPA_COVER,0);
    now_artist=caption(now_panel,60,artist_y,240,artist_h,user_face(16),SP_TEXT2,"");lv_label_set_long_mode(now_artist,LV_LABEL_LONG_DOT);
    /* the state line is a little wider than the artist's: "DISC's audio stopped. Try again" fits whole (x 44..316 clears the
     * glass by > 25 px at this height) */
    now_state=caption(now_panel,44,state_y,272,artist_h,user_face(16),SP_GREEN,"");lv_label_set_long_mode(now_state,LV_LABEL_LONG_DOT);
    /* the transport row: secondary Stop/List or transport Previous/Next centred at x 110 and 250 around the primary */
    int row_s=NP_ROW_Y+(TARGET_P-TARGET_S)/2, row_t=NP_ROW_Y+(TARGET_P-TARGET_T)/2;
    stop_button=transport(now_panel,NP_LEFT_X-TARGET_S/2,row_s,TARGET_S,LV_SYMBOL_STOP,ICON_S,playback_control,(void*)(uintptr_t)CAT_STOP,"spotify.playback.stop");
    pause_button=primary(now_panel,NP_PRIMARY_X,NP_ROW_Y,TARGET_P,TARGET_P,NULL,playback_control,(void*)(uintptr_t)CAT_PAUSE,"spotify.playback.pause");
    glyph(pause_button,LV_SYMBOL_PAUSE,ICON_P,SP_INK);
    resume_button=primary(now_panel,NP_PRIMARY_X,NP_ROW_Y,TARGET_P,TARGET_P,NULL,playback_control,(void*)(uintptr_t)CAT_RESUME,"spotify.playback.resume");
    glyph(resume_button,LV_SYMBOL_PLAY,ICON_P,SP_INK);
    now_list=transport(now_panel,NP_RIGHT_X-TARGET_S/2,row_s,TARGET_S,LV_SYMBOL_LIST,ICON_S,leave_playing,NULL,"spotify.nowplaying.list");
    prev_button=transport(now_panel,NP_LEFT_X-TARGET_T/2,row_t,TARGET_T,LV_SYMBOL_PREV,ICON_T,queue_control,(void*)(uintptr_t)CAT_QUEUE_PREVIOUS,"spotify.queue.previous");
    next_button=transport(now_panel,NP_RIGHT_X-TARGET_T/2,row_t,TARGET_T,LV_SYMBOL_NEXT,ICON_T,queue_control,(void*)(uintptr_t)CAT_QUEUE_NEXT,"spotify.queue.next");
    hidden(prev_button,true);hidden(next_button,true);
    /* shuffle and repeat flank the cover, where the circle is widest; native's state, with a dot when on */
    shuffle_button=transport(now_panel,46,NP_COVER_Y+54,TARGET_S,LV_SYMBOL_SHUFFLE,ICON_S,setting_control,(void*)(uintptr_t)CAT_SHUFFLE,"spotify.queue.shuffle");
    shuffle_dot=box(shuffle_button,20,38,4,4,LV_RADIUS_CIRCLE,SP_GREEN);
    repeat_button=transport(now_panel,270,NP_COVER_Y+54,TARGET_S,LV_SYMBOL_LOOP,ICON_S,setting_control,(void*)(uintptr_t)CAT_REPEAT,"spotify.queue.repeat");
    repeat_dot=box(repeat_button,20,38,4,4,LV_RADIUS_CIRCLE,SP_GREEN);
    repeat_one=lv_label_create(repeat_button);lv_label_set_text(repeat_one,"1");
    lv_obj_set_style_text_font(repeat_one,ui_face(14),0);lv_obj_set_style_text_color(repeat_one,sp(SP_GREEN),0);lv_obj_align(repeat_one,LV_ALIGN_TOP_RIGHT,-2,0);
    hidden(shuffle_button,true);hidden(repeat_button,true);
    /* Like: add/remove the playing track in Liked Songs (v8 save), right of the title */
    like_button=transport(now_panel,290,title_y-10,TARGET_S,"\xEF\x82\x8A",TF(ICON_28),setting_control,(void*)(uintptr_t)CAT_SAVE,"spotify.queue.like");
    like_glyph=lv_obj_get_child(like_button,0);   /* FA f08a outline heart; f004 solid when liked */
    lv_obj_set_style_transform_scale(like_glyph,HEART_SCALE,0);
    lv_obj_set_style_transform_pivot_x(like_glyph,lv_pct(50),0);lv_obj_set_style_transform_pivot_y(like_glyph,lv_pct(50),0);
    hidden(like_button,true);
    /* Lyrics: left of the title, mirroring the heart */
    lyrics_button=transport(now_panel,26,title_y-10,TARGET_S,"",ICON_S,open_lyrics,NULL,"spotify.lyrics.open");
    lv_obj_delete(lv_obj_get_child(lyrics_button,0));   /* no glyph: the icon is drawn */
    lyrics_icon(lyrics_button);
    hidden(lyrics_button,true);
    /* elapsed / length under the transport row, only while both are known */
    now_time=caption(now_panel,130,322,100,ui_face(14)->line_height+2,ui_face(14),SP_TEXT2,"");hidden(now_time,true);
    now_back=outline(now_panel,116,266,128,44,"Back to list",leave_playing,NULL,"spotify.nowplaying.back");
    now_retry=primary(now_panel,116,266,128,44,"Try again",retry_playing,NULL,"spotify.nowplaying.retry");hidden(now_retry,true);
    /* Settings > Album art > Full circle: the cover decoded at 360 px fills the glass behind everything, darkened the way
     * Spotify darkens art under text (baked into the decode, artwork.c art_bake) so white text and controls stay legible
     * on any cover. Under the ring and every control. */
    now_backdrop=lv_image_create(now_panel);lv_obj_set_pos(now_backdrop,0,0);lv_obj_set_size(now_backdrop,360,360);
    lv_obj_remove_flag(now_backdrop,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(now_backdrop,LV_OBJ_FLAG_EVENT_BUBBLE);
    lv_obj_move_to_index(now_backdrop,0);hidden(now_backdrop,true);
}
static void build_auth(lv_obj_t *root) {
    auth_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(auth_panel,LV_OPA_TRANSP,0);lv_obj_remove_flag(auth_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    product_mark(auth_panel,160,88,40);
    auth_title=caption(auth_panel,50,138,260,ui_face(16)->line_height+4,ui_face(16),SP_TEXT,"");lv_label_set_long_mode(auth_title,LV_LABEL_LONG_DOT);
    auth_hint=caption(auth_panel,55,AUTH_HINT_Y,250,2*user_face(14)->line_height+4,user_face(14),SP_TEXT2,"");
    auth_code_box=box(auth_panel,70,212,220,44,12,SP_RAISED);
    auth_code=lv_label_create(auth_code_box);lv_obj_set_width(auth_code,212);
    lv_obj_set_style_text_font(auth_code,user_face(20),0);lv_obj_set_style_text_color(auth_code,sp(SP_TEXT),0);lv_obj_set_style_text_align(auth_code,LV_TEXT_ALIGN_CENTER,0);
    lv_label_set_text_static(auth_code,shown_code);lv_obj_center(auth_code);
    auth_time=caption(auth_panel,90,258,180,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"");
    sign_in=primary(auth_panel,100,248,160,52,"Sign in",authorize,NULL,"spotify.signin.begin");
    sign_in_label=lv_obj_get_child(sign_in,0);   /* "Sign in", "Get a new code" or "Try again": the hint's own words */
    wifi_button=primary(auth_panel,100,248,160,52,"Wi-Fi settings",open_wifi,NULL,"spotify.wifi.open");hidden(wifi_button,true);
    /* every signed-out error has its one action: Restart sign-in where a new sign-in cannot help (render relabels it
     * Restart SpotiDisc once native refused) */
    restart_button=primary(auth_panel,100,248,160,52,"Restart sign-in",restart_spotify,NULL,"spotify.signin.restart");hidden(restart_button,true);
    /* v8.7 auth_recovery: a sign-in native refused or could not save. The recovery screen's two pills: Sign in (or Try
     * again) authorizes, which erases it and pairs again; Sign out (confirm-gated) erases it. A failed erase: Try again. */
    erase_signin=primary(auth_panel,RECOVERY_LEFT_X,RECOVERY_Y,104,48,"Sign in",authorize,NULL,"spotify.signin.erase_signin");hidden(erase_signin,true);
    erase_signin_label=lv_obj_get_child(erase_signin,0);
    erase_signout=outline(auth_panel,RECOVERY_RIGHT_X,RECOVERY_Y,104,48,"Sign out",ask_logout,NULL,"spotify.signin.erase_signout");hidden(erase_signout,true);
    /* without Wi-Fi the left pill opens Wi-Fi settings instead of authorizing (which needs the network); Sign out stays */
    erase_wifi=primary(auth_panel,RECOVERY_LEFT_X,RECOVERY_Y,104,48,"Wi-Fi",open_wifi,NULL,"spotify.signin.erase_wifi");hidden(erase_wifi,true);
    logout_retry=primary(auth_panel,100,248,160,52,"Try again",retry_logout,NULL,"spotify.signin.logout_retry");hidden(logout_retry,true);
    /* a failed pair-code fetch: Try again where the code goes, Cancel stays under it (212..260 and 284..324) */
    pair_retry=primary(auth_panel,100,212,160,48,"Try again",retry_code,NULL,"spotify.signin.code_retry");hidden(pair_retry,true);
    cancel_auth=outline(auth_panel,116,284,128,40,"Cancel",cancel_authorization,NULL,"spotify.signin.cancel");
    /* recovery: the left pill is Try again (Wi-Fi while DISC has no Wi-Fi link; Stop while a track is being restored), the
     * right one a confirm-gated Sign out, centred when it is alone. 104 x 48 at y 248..296: > 20 px inside the glass. */
    playback_label=caption(auth_panel,60,214,240,user_face(14)->line_height+2,user_face(14),SP_TEXT,"");
    recovery_stop=button(auth_panel,RECOVERY_LEFT_X,RECOVERY_Y,104,48,"Stop",playback_control,(void*)(uintptr_t)CAT_STOP,"spotify.recovery.stop");
    recovery_retry=primary(auth_panel,RECOVERY_LEFT_X,RECOVERY_Y,104,48,"Try again",retry_recovery,NULL,"spotify.recovery.retry");
    recovery_wifi=primary(auth_panel,RECOVERY_LEFT_X,RECOVERY_Y,104,48,"Wi-Fi",open_wifi,NULL,"spotify.recovery.wifi");
    recovery_signout=outline(auth_panel,RECOVERY_RIGHT_X,RECOVERY_Y,104,48,"Sign out",ask_logout,NULL,"spotify.recovery.signout");
    /* the service screen (SpotiDisc's own player not answering, docs/ERROR-UX.md): the stage's main action as a green pill
     * that grows to its words (214..262), a second one as an outline pill under it (272..312), the reference code under
     * both (up to y 339 at the largest font, with radial clearance checked by the host suite). Every other error screen shows its code under its pills (TROUBLE_CODE_Y). */
    trouble_primary=primary(auth_panel,100,TROUBLE_PRIMARY_Y,160,48,"Restart " PRODUCT_NAME,trouble_tap,(void*)(uintptr_t)0,"spotify.trouble.primary");
    trouble_primary_label=lv_obj_get_child(trouble_primary,0);hidden(trouble_primary,true);
    trouble_secondary=outline(auth_panel,116,TROUBLE_SECONDARY_Y,128,40,"Try now",trouble_tap,(void*)(uintptr_t)1,"spotify.trouble.secondary");
    trouble_secondary_label=lv_obj_get_child(trouble_secondary,0);hidden(trouble_secondary,true);
    trouble_code=caption(auth_panel,120,TROUBLE_CODE_Y,120,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"");hidden(trouble_code,true);
}
/* a sheet is the whole glass: no card (a rounded rectangle reads wrong on round glass), its content centred on it */
static lv_obj_t *sheet_page(lv_obj_t *parent) {
    lv_obj_t *page=box(parent,0,0,360,360,0,SP_INK);lv_obj_set_style_bg_opa(page,LV_OPA_TRANSP,0);
    lv_obj_remove_flag(page,LV_OBJ_FLAG_EVENT_BUBBLE);lv_obj_add_flag(page,LV_OBJ_FLAG_CLICKABLE);
    return page;
}
/* the sheet's two answers side by side on the glass's wide band: 112 px pills 12 px apart, centred */
#define SHEET_BUTTONS_Y 214
static void build_sheets(lv_obj_t *root) {
    /* an opaque layer that takes every tap: the page under it must not show through */
    sheet_panel=box(root,0,0,360,360,0,SP_INK);lv_obj_set_style_bg_opa(sheet_panel,LV_OPA_COVER,0);
    lv_obj_add_flag(sheet_panel,LV_OBJ_FLAG_CLICKABLE);lv_obj_remove_flag(sheet_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    sheet_account=sheet_page(sheet_panel);
    account_glyph(sheet_account,160,70,40,SP_TEXT);
    caption(sheet_account,60,122,240,ui_face(20)->line_height+4,ui_face(20),SP_TEXT,"Spotify account");
    lv_obj_t *detail=caption(sheet_account,50,152,260,2*user_face(14)->line_height+6,user_face(14),SP_TEXT2,"Signed in. DISC remembers\nyou after restart.");
    lv_label_set_long_mode(detail,LV_LABEL_LONG_WRAP);
    account_signout=outline(sheet_account,62,SHEET_BUTTONS_Y,112,48,"Sign out",ask_logout,NULL,"spotify.signout.begin");
    lv_obj_set_style_border_color(account_signout,sp(SP_DANGER),0);lv_obj_set_style_text_color(lv_obj_get_child(account_signout,0),sp(SP_DANGER),0);
    account_close=button(sheet_account,186,SHEET_BUTTONS_Y,112,48,"Close",close_sheet,NULL,"spotify.sheet.close");
    lv_obj_set_style_radius(account_close,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(account_close,sp(SP_TEXT),0);
    lv_obj_set_style_text_color(lv_obj_get_child(account_close,0),sp(SP_INK),0);
    sheet_confirm=sheet_page(sheet_panel);
    caption(sheet_confirm,50,112,260,ui_face(20)->line_height+4,ui_face(20),SP_TEXT,"Sign out of Spotify?");
    detail=caption(sheet_confirm,50,148,260,2*user_face(14)->line_height+6,user_face(14),SP_TEXT2,"To sign in again, you'll need\na phone or computer.");
    lv_label_set_long_mode(detail,LV_LABEL_LONG_WRAP);
    confirm_cancel=outline(sheet_confirm,62,SHEET_BUTTONS_Y,112,48,"Cancel",close_sheet,NULL,"spotify.signout.cancel");
    confirm_signout=button(sheet_confirm,186,SHEET_BUTTONS_Y,112,48,"Sign out",logout,NULL,"spotify.signout.confirm");
    lv_obj_set_style_radius(confirm_signout,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(confirm_signout,sp(SP_DANGER),0);
    lv_obj_set_style_text_color(lv_obj_get_child(confirm_signout,0),sp(SP_INK),0);
    /* About (Settings): the name, the build for bug reports (scripts/build-ui.sh writes disc_version.h from
     * firmware/VERSION) and the disclaimer, wrapped on the glass's wide band; Close under it. Version one line: a release
     * build's "0.1.0-dev+76a424c" is longer than the host tests' "dev", so it ellipsizes */
    sheet_about=sheet_page(sheet_panel);
    product_mark(sheet_about,160,44,40);
    caption(sheet_about,60,92,240,ui_face(20)->line_height+4,ui_face(20),SP_TEXT,PRODUCT_NAME);
    lv_obj_t *version=caption(sheet_about,60,120,240,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"Version " DISC_SPOTIFY_VERSION);
    lv_label_set_long_mode(version,LV_LABEL_LONG_DOT);
    about_note=caption(sheet_about,50,150,260,5*user_face(14)->line_height+4,user_face(14),SP_TEXT2,PRODUCT_DISCLAIMER);
    lv_label_set_long_mode(about_note,LV_LABEL_LONG_WRAP);
    about_close=button(sheet_about,124,252,112,48,"Close",close_sheet,NULL,"spotify.about.close");
    lv_obj_set_style_radius(about_close,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(about_close,sp(SP_TEXT),0);
    lv_obj_set_style_text_color(lv_obj_get_child(about_close,0),sp(SP_INK),0);
    hidden(sheet_panel,true);
}
/* Spotify's toast. While this screen is on the glass every ui_toast lands here (toast.c routes it): a #2A2A2A pill in the
 * upper chord, under the top of the glass and above everything Spotify plays with, so it never covers play/pause, the
 * transport row, the Home mini-player or the list's Now Playing pill. Up to 216 px wide (at y 40 the glass is 226 px
 * wide; the text sits >= 30 px inside it), taps pass through, gone after 2.2 s. */
#define TOAST_Y 40
#define TOAST_MAX_W 216
#define TOAST_PAD_X 16
#define TOAST_PAD_Y 9
static lv_obj_t *sp_toast, *sp_toast_label;
static lv_timer_t *sp_toast_timer;
static void toast_hide(lv_timer_t *unused) {
    (void)unused;
    if(sp_toast) hidden(sp_toast,true);
    if(sp_toast_timer) lv_timer_pause(sp_toast_timer);
}
static void toast_front(void) {
    if(sp_toast&&!lv_obj_has_flag(sp_toast,LV_OBJ_FLAG_HIDDEN)&&lv_obj_get_index(sp_toast)!=(int32_t)lv_obj_get_child_count(panel)-1)
        lv_obj_move_foreground(sp_toast);
}
static int spotify_toast(const char *msg) {
    if(!msg||!sp_toast||!visible||lv_obj_has_flag(panel,LV_OBJ_FLAG_HIDDEN)) return 0;
    const lv_font_t *font=lv_obj_get_style_text_font(sp_toast_label,0);lv_point_t size;
    lv_text_get_size(&size,msg,font,0,0,TOAST_MAX_W-2*TOAST_PAD_X,LV_TEXT_FLAG_NONE);
    lv_label_set_text(sp_toast_label,msg);lv_obj_set_width(sp_toast_label,size.x+1);
    hidden(sp_toast,false);lv_obj_update_layout(sp_toast);
    lv_obj_set_pos(sp_toast,180-lv_obj_get_width(sp_toast)/2,TOAST_Y);
    toast_front();
    lv_timer_reset(sp_toast_timer);lv_timer_resume(sp_toast_timer);
    return 1;
}
static void build_toast(lv_obj_t *root) {
    sp_toast=lv_obj_create(root);lv_obj_remove_style_all(sp_toast);
    lv_obj_set_size(sp_toast,LV_SIZE_CONTENT,LV_SIZE_CONTENT);
    lv_obj_set_style_bg_color(sp_toast,sp(SP_RAISED),0);lv_obj_set_style_bg_opa(sp_toast,LV_OPA_COVER,0);
    lv_obj_set_style_radius(sp_toast,R_CARD*2,0);
    lv_obj_set_style_border_width(sp_toast,1,0);lv_obj_set_style_border_color(sp_toast,sp(SP_PRESSED),0);
    lv_obj_set_style_pad_hor(sp_toast,TOAST_PAD_X,0);lv_obj_set_style_pad_ver(sp_toast,TOAST_PAD_Y,0);
    lv_obj_clear_flag(sp_toast,LV_OBJ_FLAG_CLICKABLE);lv_obj_clear_flag(sp_toast,LV_OBJ_FLAG_SCROLLABLE);
    sp_toast_label=lv_label_create(sp_toast);lv_label_set_long_mode(sp_toast_label,LV_LABEL_LONG_WRAP);lv_label_set_text(sp_toast_label,"");
    lv_obj_set_style_text_font(sp_toast_label,user_face(14),0);lv_obj_set_style_text_color(sp_toast_label,sp(SP_TEXT),0);
    lv_obj_set_style_text_align(sp_toast_label,LV_TEXT_ALIGN_CENTER,0);
    hidden(sp_toast,true);
    if(sp_toast_timer) lv_timer_delete(sp_toast_timer);
    sp_toast_timer=lv_timer_create(toast_hide,2200,NULL);lv_timer_pause(sp_toast_timer);
}
