/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify's search keyboard for the PHYSICALLY CIRCULAR 360x360 GLASS, NOT SQUARE. It joins spotify_catalog.c's
 * translation unit (#included after the construction helpers), so it shares the Spotify palette, the faces that follow
 * the font-size preference and button()/primary()/outline()/box(); the Makefile source list stays unchanged.
 * One full-screen layer over the panel: Close on top, the query field, up to three recent searches while the field is
 * empty, three letter rows where the chord is widest and one action row with the only confirm, Search.
 *
 * Key cells tile each row with no gap, so a touch between two keycaps still lands on a key; a 2 px canvas-black border
 * draws the gap (the visible keycap is the cell less 2 px a side). Radial clearance of the outer cell corners from the
 * glass (geometry_test.c measures the built objects):
 *   row 1  y 154-194  q..p              10 x 34       x 10-350   8.0 px  (10 x 36 cannot fit: 8 px inside the glass
 *                                                                          the widest 40 px band is 341 px)
 *   row 2  y 194-234  a..l               9 x 36       x 18-342   9.2 px
 *   row 3  y 234-274  z..m, Backspace    7 x 36, 36   x 36-324   8.0 px
 *   row 4  y 274-314  123, space, Search 52, 66, 96   x 73-287   8.5 px
 *   recents 36 tall at y 112 inside x 24-336; Close 44 x 44 at 158,14; the field (no target) 256 x 44 at 52,64. */
#include "spotify_keyboard.h"
#include <strings.h>

#define KB_MAX 96          /* bytes: on_query's cap */
#define KB_KEYS 26
#define KB_ROW_H 40
#define KB_FIELD_W 256
#define KB_FIELD_H 44
#define KB_TEXT_X 44       /* the text starts after the magnifier */
#define KB_CHIP_Y 112
#define KB_CHIP_W 312      /* x 24..336: the chord at y 112 is 13.3..346.7 */
enum { KB_HINT=0x6A6A6A }; /* placeholder grey on the white field */
static const char *const kb_letters[3]={"qwertyuiop","asdfghjkl","zxcvbnm"};
static const char *const kb_symbols[3]={"1234567890","-/:;()$&@",".,?!'#+"};
static const struct { int16_t x,y,w; } kb_rows[3]={{10,154,34},{18,194,36},{36,234,36}};
static lv_obj_t *kb_panel,*kb_field,*kb_text,*kb_caret,*kb_close,*kb_backspace,*kb_page,*kb_page_label,*kb_space,*kb_search;
static lv_obj_t *kb_keys[KB_KEYS],*kb_key_labels[KB_KEYS],*kb_chips[3],*kb_chip_labels[3];
/* the query being typed and the last three searches: RAM only, this boot; both are wiped on close and sign-out */
static char kb_value[KB_MAX+1], kb_recent[3][KB_MAX+1];
static bool kb_symbol_page, kb_recents=true;   /* recent searches belong to song Search only */
static const char *kb_hint="Search songs";
static void (*kb_done)(const char *value);

bool spotify_keyboard_active(void) { return kb_panel&&!lv_obj_has_flag(kb_panel,LV_OBJ_FLAG_HIDDEN); }
static unsigned kb_row(unsigned i) { return i<10?0:i<19?1:2; }
static unsigned kb_col(unsigned i) { return i<10?i:i<19?i-10:i-19; }
static char kb_char(unsigned i) { return (kb_symbol_page?kb_symbols:kb_letters)[kb_row(i)][kb_col(i)]; }
/* the query without leading/trailing spaces; empty means there is nothing to search */
static void kb_trimmed(char *out,size_t size) {
    const char *from=kb_value;while(*from==' ') from++;
    snprintf(out,size,"%s",from);
    size_t n=strlen(out);while(n&&out[n-1]==' ') out[--n]=0;
}
/* a steady 530 ms blink that restarts visible on every keystroke. An lv_timer, not an endless LVGL animation: a running
 * animation holds main.c's loop at 5 ms sleeps; the timer wakes it twice a second. It stops while the screen is dimmed. */
static lv_timer_t *kb_caret_timer;
static void kb_caret_tick(lv_timer_t *unused) {
    (void)unused;
    if(kb_caret) lv_obj_set_style_opa(kb_caret,lv_obj_get_style_opa(kb_caret,0)==LV_OPA_COVER?LV_OPA_TRANSP:LV_OPA_COVER,0);
}
static void kb_caret_stop(void) { if(kb_caret_timer) lv_timer_pause(kb_caret_timer); }
static void kb_caret_restart(void) {
    lv_obj_set_style_opa(kb_caret,LV_OPA_COVER,0);
    if(!kb_caret_timer) kb_caret_timer=lv_timer_create(kb_caret_tick,530,NULL);
    lv_timer_reset(kb_caret_timer);lv_timer_resume(kb_caret_timer);
}
/* The field keeps the end of a long query in view: whole characters drop off the front behind "...". */
static void kb_show_text(void) {
    const lv_font_t *font=lv_obj_get_style_text_font(kb_text,0);
    int32_t room=KB_FIELD_W-KB_TEXT_X-20;
    char clipped[KB_MAX+4];const char *shown=kb_value;size_t length=strlen(kb_value);
    if(length&&lv_text_get_width(kb_value,length,font,0)>room) {
        int32_t dots=lv_text_get_width("...",3,font,0);size_t at=0;
        while(at<length&&lv_text_get_width(kb_value+at,length-at,font,0)>room-dots) {
            at++;while(at<length&&((unsigned char)kb_value[at]&0xC0)==0x80) at++;
        }
        snprintf(clipped,sizeof clipped,"...%s",kb_value+at);shown=clipped;
    }
    label_text(kb_text,length?shown:kb_hint);
    lv_obj_set_style_text_color(kb_text,sp(length?SP_INK:KB_HINT),0);
    lv_obj_set_x(kb_text,length?KB_TEXT_X:KB_TEXT_X+5);
    lv_obj_set_x(kb_caret,length?KB_TEXT_X+lv_text_get_width(shown,strlen(shown),font,0)+1:KB_TEXT_X);
}
/* recent searches only while the field is empty: content-wide chips, centred, the widest shrunk to fit the band */
static void kb_show_recent(void) {
    const lv_font_t *font=lv_obj_get_style_text_font(kb_chip_labels[0],0);
    int32_t width[3]={0},total=0;unsigned count=0;
    for(unsigned i=0;i<3;i++) {
        bool on=kb_recents&&!kb_value[0]&&kb_recent[i][0];
        hidden(kb_chips[i],!on);
        if(!on) continue;
        label_text(kb_chip_labels[i],kb_recent[i]);
        width[i]=LV_MAX(lv_text_get_width(kb_recent[i],strlen(kb_recent[i]),font,0)+26,52);total+=width[i];count++;
    }
    if(!count) return;
    int32_t room=KB_CHIP_W-(int32_t)(count-1)*6;
    if(total>room) {   /* water-fill: one cap for the wide chips, the narrow ones keep their width */
        int32_t cap=room/(int32_t)count;
        for(;;) {
            int32_t fixed=0,next;unsigned wide=0;
            for(unsigned i=0;i<count;i++) { if(width[i]<=cap) fixed+=width[i]; else wide++; }
            next=wide?(room-fixed)/(int32_t)wide:cap;
            if(next<=cap) break;
            cap=next;
        }
        total=0;for(unsigned i=0;i<count;i++) { width[i]=LV_MIN(width[i],cap);total+=width[i]; }
    }
    int32_t x=180-(total+(int32_t)(count-1)*6)/2;
    for(unsigned i=0;i<count;i++) {
        lv_obj_set_pos(kb_chips[i],x,KB_CHIP_Y);lv_obj_set_width(kb_chips[i],width[i]);
        lv_obj_set_width(kb_chip_labels[i],width[i]-20);x+=width[i]+6;
    }
}
static void kb_relabel(void) {
    for(unsigned i=0;i<KB_KEYS;i++) { char text[2]={kb_char(i),0};label_text(kb_key_labels[i],text); }
    label_text(kb_page_label,kb_symbol_page?"abc":"123");
}
/* Search and the recents act only when the catalog would take a search now (on_query checks can_act() again) */
static void keyboard_sync(void) {
    char value[KB_MAX+1];kb_trimmed(value,sizeof value);
    enabled(kb_search,value[0]&&can_act());
    for(unsigned i=0;i<3;i++) enabled(kb_chips[i],can_act());
}
static void kb_render(void) { kb_show_text();kb_show_recent();keyboard_sync(); }
static void kb_insert(char c) {
    size_t n=strlen(kb_value);
    if(n>=KB_MAX||(c==' '&&(!n||kb_value[n-1]==' '))) return;   /* the cap; no leading or double space */
    kb_value[n]=c;kb_value[n+1]=0;kb_caret_restart();kb_render();
}
static void kb_type(lv_event_t *event) {
    if(lv_event_get_code(event)==LV_EVENT_CLICKED) kb_insert(kb_char((unsigned)(uintptr_t)lv_event_get_user_data(event)));
}
static void kb_type_space(lv_event_t *event) { if(lv_event_get_code(event)==LV_EVENT_CLICKED) kb_insert(' '); }
/* one UTF-8 character (a query passed in may carry any); hold to clear the field */
static void kb_erase(lv_event_t *event) {
    lv_event_code_t code=lv_event_get_code(event);
    if(code==LV_EVENT_LONG_PRESSED) kb_value[0]=0;
    else if(code==LV_EVENT_CLICKED) {
        size_t n=strlen(kb_value);
        while(n&&((unsigned char)kb_value[n-1]&0xC0)==0x80) n--;
        if(n) n--;
        kb_value[n]=0;
    } else return;
    kb_caret_restart();kb_render();
}
static void kb_flip(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED) return;
    kb_symbol_page=!kb_symbol_page;kb_relabel();
}
static void keyboard_hide(void) {
    kb_caret_stop();hidden(kb_panel,true);
    memset(kb_value,0,sizeof kb_value);kb_symbol_page=false;
}
/* close first, then hand the one query (NULL: nothing) to the catalog */
static void kb_finish(const char *value) {
    void (*done)(const char *value)=kb_done;kb_done=NULL;
    keyboard_hide();
    if(done&&value) done(value);
}
static void kb_submit(lv_event_t *event) {
    if(!clicked(event)) return;
    char value[KB_MAX+1];kb_trimmed(value,sizeof value);
    if(value[0]) kb_finish(value);
}
static void kb_pick(lv_event_t *event) {
    unsigned i=(unsigned)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)||i>=3||!kb_recent[i][0]) return;
    char value[KB_MAX+1];snprintf(value,sizeof value,"%s",kb_recent[i]);   /* on_query reorders the recents */
    kb_finish(value);
}
static void kb_cancel(lv_event_t *event) { if(lv_event_get_code(event)==LV_EVENT_CLICKED) kb_finish(NULL); }
static void keyboard_open_with(const char *initial,const char *hint,bool recents,void (*done)(const char *value)) {
    if(!kb_panel) return;
    kb_hint=hint;kb_recents=recents;
    snprintf(kb_value,sizeof kb_value,"%s",initial?initial:"");kb_done=done;kb_symbol_page=false;
    hidden(kb_panel,false);lv_obj_move_foreground(kb_panel);toast_front();
    kb_relabel();kb_caret_restart();kb_render();
}
static void keyboard_open(const char *initial,void (*done)(const char *value)) { keyboard_open_with(initial,"Search songs",true,done); }
/* Back, the screen hiding, sign-out: close without searching. False when it was not up. */
static bool keyboard_close(void) {
    if(!spotify_keyboard_active()) return false;
    kb_finish(NULL);return true;
}
/* a search the catalog accepted: first in the recents, a repeat (any case) moves up instead of filling two slots */
static void keyboard_remember(const char *value) {
    char entry[KB_MAX+1];snprintf(entry,sizeof entry,"%s",value);
    unsigned slot=2;
    for(unsigned i=0;i<3;i++) if(!strcasecmp(kb_recent[i],entry)) { slot=i;break; }
    for(unsigned i=slot;i>0;i--) memcpy(kb_recent[i],kb_recent[i-1],sizeof kb_recent[i]);
    memcpy(kb_recent[0],entry,sizeof entry);
}
static void keyboard_forget(void) { memset(kb_recent,0,sizeof kb_recent);memset(kb_value,0,sizeof kb_value); }
static lv_obj_t *kb_key(int x,int y,int width,uint32_t color,lv_event_cb_t cb,void *data,const char *action) {
    lv_obj_t *key=button(kb_panel,x,y,width,KB_ROW_H,NULL,cb,data,action);
    lv_obj_set_style_radius(key,8,0);lv_obj_set_style_bg_color(key,sp(color),0);
    lv_obj_set_style_border_width(key,2,0);lv_obj_set_style_border_color(key,sp(SP_BG),0);
    return key;
}
static void keyboard_build(lv_obj_t *root) {
    memset(kb_value,0,sizeof kb_value);kb_done=NULL;kb_symbol_page=false;
    /* an opaque layer that takes every tap the keys do not */
    kb_panel=box(root,0,0,360,360,0,SP_BG);
    lv_obj_add_flag(kb_panel,LV_OBJ_FLAG_CLICKABLE);lv_obj_remove_flag(kb_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    kb_close=button(kb_panel,158,14,44,44,NULL,kb_cancel,NULL,"spotify.keyboard.close");
    lv_obj_set_style_radius(kb_close,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(kb_close,sp(SP_SURFACE),0);lv_obj_set_ext_click_area(kb_close,4);
    glyph(kb_close,LV_SYMBOL_CLOSE,ui_face(16),SP_TEXT);
    /* the white field continues Home's Search pill; the caret is Spotify green */
    kb_field=box(kb_panel,52,64,KB_FIELD_W,KB_FIELD_H,LV_RADIUS_CIRCLE,SP_TEXT);
    magnifier(kb_field);
    const lv_font_t *face=user_face(20);
    kb_text=lv_label_create(kb_field);lv_obj_set_pos(kb_text,KB_TEXT_X,(KB_FIELD_H-face->line_height)/2);
    lv_obj_set_style_text_font(kb_text,face,0);lv_label_set_text(kb_text,"");
    kb_caret=box(kb_field,KB_TEXT_X,(KB_FIELD_H-face->line_height)/2+2,2,face->line_height-4,1,SP_GREEN);
    for(unsigned i=0;i<3;i++) {
        kb_chips[i]=outline(kb_panel,24,KB_CHIP_Y,96,36,NULL,kb_pick,(void*)(uintptr_t)i,"spotify.keyboard.recent");
        kb_chip_labels[i]=lv_label_create(kb_chips[i]);lv_label_set_long_mode(kb_chip_labels[i],LV_LABEL_LONG_DOT);
        lv_obj_set_style_text_font(kb_chip_labels[i],user_face(14),0);lv_obj_set_style_text_color(kb_chip_labels[i],sp(SP_TEXT),0);
        lv_obj_set_style_text_align(kb_chip_labels[i],LV_TEXT_ALIGN_CENTER,0);lv_obj_center(kb_chip_labels[i]);
        hidden(kb_chips[i],true);
    }
    for(unsigned i=0;i<KB_KEYS;i++) {
        unsigned row=kb_row(i);
        kb_keys[i]=kb_key(kb_rows[row].x+(int)kb_col(i)*kb_rows[row].w,kb_rows[row].y,kb_rows[row].w,SP_RAISED,kb_type,(void*)(uintptr_t)i,"spotify.keyboard.key");
        kb_key_labels[i]=glyph(kb_keys[i],"",ui_face(16),SP_TEXT);
    }
    kb_backspace=kb_key(36+7*36,234,36,SP_SURFACE,kb_erase,NULL,"spotify.keyboard.backspace");
    lv_obj_add_event_cb(kb_backspace,kb_erase,LV_EVENT_LONG_PRESSED,NULL);
    glyph(kb_backspace,LV_SYMBOL_BACKSPACE,ui_face(16),SP_TEXT);
    kb_page=kb_key(73,274,52,SP_SURFACE,kb_flip,NULL,"spotify.keyboard.page");
    kb_page_label=glyph(kb_page,"123",ui_face(16),SP_TEXT);
    kb_space=kb_key(125,274,66,SP_RAISED,kb_type_space,NULL,"spotify.keyboard.space");
    glyph(kb_space,"space",ui_face(14),SP_TEXT2);
    kb_search=primary(kb_panel,191,274,96,KB_ROW_H,"Search",kb_submit,NULL,"spotify.keyboard.search");
    lv_obj_set_style_border_width(kb_search,2,0);lv_obj_set_style_border_color(kb_search,sp(SP_BG),0);
    hidden(kb_panel,true);
}
