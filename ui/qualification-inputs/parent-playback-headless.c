/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Production Spotify widgets + pinned LVGL; fixture palette/header, no hardware drivers. */
#include "spotify.h"
#include "screens.h"
#include "theme.h"
#include "theme_kit.h"
#include "catalog_ipc.h"
#include <inttypes.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef DISKOS_HOST
bool spotify_catalog_playback_snapshot(cat_playback *out);
#endif

static uint8_t pixels[360*360*4];
static bool light, large, fixture_only=true;
static struct { const char *name; lv_obj_t *object; } actions[128];
static int action_count, toast_count;

const theme_def_t *theme_def(void) { return NULL; }
void theme_screen_bg(lv_obj_t *root) {
    lv_obj_set_style_bg_opa(root,LV_OPA_COVER,0); lv_obj_set_style_bg_color(root,TC(CANVAS),0);
}

/* These are test fixtures, not evidence that every diskOS theme was rendered. */
lv_color_t theme_color(theme_color_role_t role) {
    uint32_t rgb=light?0x15171a:0xf2f4f7;
    if(role==THEME_CLR_CANVAS) rgb=light?0xf8fafc:0x101216;
    else if(role==THEME_CLR_SURFACE||role==THEME_CLR_KEY_SURFACE||role==THEME_CLR_SURFACE_RAISED||role==THEME_CLR_SURFACE_PRESSED) rgb=light?0xe3e7ed:0x272c34;
    else if(role==THEME_CLR_TEXT_MUTED||role==THEME_CLR_TEXT_SECONDARY) rgb=light?0x576171:0x9aa5b5;
    else if(role==THEME_CLR_ACCENT_PRIMARY) rgb=light?0x155db6:0x91bbff;
    else if(role==THEME_CLR_ON_ACCENT) rgb=light?0xffffff:0x0c203e;
    else if(role==THEME_CLR_FIXED_QR_DARK) rgb=0x000000;
    else if(role==THEME_CLR_FIXED_QR_LIGHT) rgb=0xffffff;
    else if(role==THEME_CLR_KEY_TEXT) rgb=light?0x15171a:0xf2f4f7;
    return lv_color_hex(rgb);
}
const lv_font_t *theme_font(theme_font_role_t role) {
    if(role==THEME_FONT_ICON_28) return &lv_font_montserrat_28;
    if(role==THEME_FONT_USER_20||role==THEME_FONT_HEADER) return large?&lv_font_montserrat_24:&lv_font_montserrat_20;
    if(role==THEME_FONT_UI_12) return &lv_font_montserrat_12;
    if(role==THEME_FONT_UI_14) return &lv_font_montserrat_14;
    if(role==THEME_FONT_UI_16) return &lv_font_montserrat_16;
    if(role==THEME_FONT_USER_14) return large?&lv_font_montserrat_20:&lv_font_montserrat_14;
    if(role==THEME_FONT_UI_20||role==THEME_FONT_ICON_20) return &lv_font_montserrat_20;
    return large?&lv_font_montserrat_20:&lv_font_montserrat_16;
}
static void unregister(lv_event_t *event) {
    lv_obj_t *object=lv_event_get_target(event);
    for(int i=0;i<action_count;i++) if(actions[i].object==object) actions[i].name=NULL;
}
void ui_on(lv_obj_t *object,lv_event_cb_t cb,lv_event_code_t code,void *data,const char *action,ui_tier_t tier) {
    (void)tier; int slot=0; while(slot<action_count&&actions[slot].name) slot++;
    assert(slot<128); if(slot==action_count) action_count++;
    actions[slot]=(typeof(actions[0])){action,object};
    lv_obj_add_event_cb(object,cb,code,data);
    lv_obj_add_event_cb(object,unregister,LV_EVENT_DELETE,NULL);
}
void ui_toast(const char *message) { (void)message; toast_count++; }
static lv_obj_t *find(const char *name) {
    for(int i=0;i<action_count;i++) if(actions[i].name&&!strcmp(name,actions[i].name)) return actions[i].object;
    assert(!"Missing production action"); return NULL;
}
lv_obj_t *ui_header(lv_obj_t *root,const char *title) {
    lv_obj_t *text=lv_label_create(root); lv_label_set_text(text,title);
    lv_obj_set_pos(text,104,30); lv_obj_set_size(text,152,26);
    lv_obj_set_style_text_align(text,LV_TEXT_ALIGN_CENTER,0);
    lv_obj_set_style_text_font(text,TF(HEADER),0); lv_obj_set_style_text_color(text,TC(TEXT_PRIMARY),0);
    return text;
}
static void flush(lv_display_t *display,const lv_area_t *area,uint8_t *map) {
    (void)area; (void)map; lv_display_flush_ready(display);
}
static void capture(lv_display_t *display,lv_obj_t *root,const char *directory,const char *name) {
    lv_obj_update_layout(root); lv_obj_invalidate(root); lv_refr_now(display);
    char path[512]; assert(snprintf(path,sizeof path,"%s/%s.ppm",directory,name)>0);
    FILE *out=fopen(path,"wb"); assert(out); fprintf(out,"P6\n360 360\n255\n");
    for(int i=0;i<360*360;i++) { uint8_t rgb[]={pixels[i*4+2],pixels[i*4+1],pixels[i*4]}; assert(fwrite(rgb,1,3,out)==3); }
    assert(!fclose(out));
}
static void pump(void) {
    lv_tick_inc(5); lv_timer_handler(); struct timespec pause={0,5000000}; nanosleep(&pause,NULL);
}
static lv_obj_t *nth(const char *name,unsigned index) {
    for(int i=0;i<action_count;i++) if(actions[i].name&&!strcmp(name,actions[i].name)) {
        if(!index--) return actions[i].object;
    }
    assert(!"Missing indexed production action"); return NULL;
}
static const char *status(void) {
    lv_obj_t *panel=lv_obj_get_parent(find("spotify.catalog.search"));
    return lv_label_get_text(lv_obj_get_child(panel,1));
}
static void wait_status(const char *expected) {
    uint64_t deadline=sp_now_ms()+30000;
    while(strcmp(status(),expected)) { assert(sp_now_ms()<deadline); pump(); }
}
static void wait_search(void) {
    uint64_t deadline=sp_now_ms()+(fixture_only?15000:330000);
    while(lv_obj_has_state(find("spotify.catalog.search"),LV_STATE_DISABLED)) { assert(sp_now_ms()<deadline); pump(); }
}
static void key(const char *caption) {
    for(int i=0;i<action_count;i++) if(actions[i].name&&!strcmp(actions[i].name,"kbinput.skb_key")) {
        lv_obj_t *label=lv_obj_get_child(actions[i].object,0);
        if(!strcmp(lv_label_get_text(label),caption)) { lv_obj_send_event(actions[i].object,LV_EVENT_CLICKED,NULL); return; }
    }
    assert(!"Missing actual keyboard key");
}
static lv_obj_t *auth_panel_object(void) { return lv_obj_get_parent(find("spotify.signin.begin")); }
static const char *auth_title_text(void) { return lv_label_get_text(lv_obj_get_child(auth_panel_object(),0)); }
static const char *code(void) { return lv_label_get_text(lv_obj_get_child(auth_panel_object(),2)); }
static void wait_title(const char *expected) {
    uint64_t deadline=sp_now_ms()+20000;
    while(strcmp(auth_title_text(),expected)||lv_obj_has_flag(auth_panel_object(),LV_OBJ_FLAG_HIDDEN)) { assert(sp_now_ms()<deadline);pump(); }
}
static void capture_public(lv_display_t *display,lv_obj_t *root,const char *directory,const char *name) {
    assert(!code()[0]);capture(display,root,directory,name);
}
static const char *public_query="synthetic player test";
static const char *known_uri="spotify:track:14XWXWv5FoCbFzLksawpEe";
static lv_obj_t *keyboard_area(lv_obj_t *object) {
    if(lv_obj_check_type(object,&lv_textarea_class)) return object;
    for(unsigned i=0;i<lv_obj_get_child_count(object);i++) {
        lv_obj_t *found=keyboard_area(lv_obj_get_child(object,i));if(found) return found;
    }
    return NULL;
}
static void clear_keyboard(void) {
    for(int i=0;i<action_count;i++) if(actions[i].name&&!strcmp(actions[i].name,"kbinput.skb_key")) {
        lv_obj_t *label=lv_obj_get_child(actions[i].object,0);
        if(!strcmp(lv_label_get_text(label),LV_SYMBOL_BACKSPACE)) {
            lv_obj_send_event(actions[i].object,LV_EVENT_LONG_PRESSED,NULL);return;
        }
    }
    assert(!"Missing keyboard clear gesture");
}
static void search_public(void) {
    lv_obj_send_event(find("spotify.catalog.search"),LV_EVENT_CLICKED,NULL);assert(kbinput_active());
    clear_keyboard();lv_obj_t *area=keyboard_area(lv_layer_top());assert(area&&!lv_textarea_get_text(area)[0]);
    for(const char *p=public_query;*p;p++) { char letter[2]={*p,0};key(*p==' '?"space":letter); }
    assert(!strcmp(lv_textarea_get_text(area),public_query));
    key(LV_SYMBOL_OK);assert(!kbinput_active());wait_status("Tap a track");
}
static void exchange(cat_client *client,cat_command command) {
    const char *path=getenv("DISC_SPOTIFY_CATALOG");assert(path);
    int result=cat_begin(client,path,command,NULL,0,0,0,sp_now_ms());assert(!result);
    while(!result&&cat_busy(client)) { result=cat_step(client,sp_now_ms());pump(); }
    assert(result>0&&client->ok);
}
static unsigned known_index(uint64_t *generation) {
    cat_client client;cat_init(&client);exchange(&client,CAT_INFO);exchange(&client,CAT_STATUS);
    assert(!client.state.busy&&client.state.grant_present&&client.state.count==5&&!strcmp(client.state.query,public_query));
    unsigned index=5;
    for(unsigned i=0;i<client.state.count;i++) if(!strcmp(client.state.tracks[i].uri,known_uri)) { assert(index==5);index=i; }
    assert(index<5);*generation=client.state.generation;cat_cancel(&client);return index;
}
static const char *playback_text(void) {
    lv_obj_t *panel=lv_obj_get_parent(find("spotify.playback.pause"));
    /* Locate by the dedicated control relationship, never catalog status. */
    for(unsigned i=0;i<lv_obj_get_child_count(panel);i++) {
        lv_obj_t *child=lv_obj_get_child(panel,i);
        if(lv_obj_check_type(child,&lv_label_class)&&lv_obj_get_y(child)==181) return lv_label_get_text(child);
    }
    assert(!"Missing playback label");return NULL;
}
static void wait_playback(const char *expected) {
    uint64_t deadline=sp_now_ms()+15000;
    while(strcmp(playback_text(),expected)) { assert(sp_now_ms()<deadline);pump(); }
}
static void click_control(const char *action,const char *expected) {
    lv_obj_t *object=find(action);assert(!lv_obj_has_state(object,LV_STATE_DISABLED));
    lv_obj_send_event(object,LV_EVENT_CLICKED,NULL);
    /* Actual widgets disable immediately, including duplicate synthetic gestures. */
    assert(lv_obj_has_state(object,LV_STATE_DISABLED));lv_obj_send_event(object,LV_EVENT_CLICKED,NULL);
    wait_playback(expected);
}
static unsigned parser_case(cat_client *client,const char *playback,unsigned protocol,bool good) {
    int n=snprintf(client->response,sizeof client->response,
        "{\"v\":%u,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"phase\":\"signed_in\",\"busy\":false,\"generation\":123,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,\"grant_present\":true,\"authorization\":{\"id\":0,\"phase\":\"complete\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"paging_qualified\":false,\"playback\":%s}}",protocol,playback);
    assert(n>0&&(size_t)n<sizeof client->response);client->command=CAT_STATUS;
    int result=cat_parse(client,client->response,(size_t)n);assert((result==0)==good);return 1;
}
static unsigned parser_checks(void) {
    cat_client client;cat_init(&client);unsigned checks=0;
    const char *phases[]={"idle","loading","playing","paused","stopped","ended","failed","closed"};
    char payload[512];
    for(unsigned i=0;i<8;i++) {
        int n=snprintf(payload,sizeof payload,"{\"phase\":\"%s\",\"generation\":18446744073709551615,\"pcm_samples\":705600,\"pcm_nonzero\":657734,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}",phases[i]);assert(n>0&&(size_t)n<sizeof payload);
        checks+=parser_case(&client,payload,7,true);
    }
    const char *bad[]={
        "null",
        "{\"phase\":\"invented\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}",
        "{\"phase\":\"playing\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":3,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}",
        "{\"phase\":\"playing\",\"generation\":18446744073709551616,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}",
        "{\"phase\":\"playing\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":true,\"failed\":false,\"control_pending\":false}",
        "{\"phase\":\"playing\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false,\"secret\":0}",
        "{\"phase\":\"playing\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":1,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}",
        "{\"phase\":\"playing\",\"phase\":\"paused\",\"generation\":1,\"pcm_samples\":2,\"pcm_nonzero\":1,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}"
    };
    for(unsigned i=0;i<sizeof bad/sizeof bad[0];i++) checks+=parser_case(&client,bad[i],7,false);
    /* Fail-closed protocol version: the retained adapter never falls back to v5. */
    checks+=parser_case(&client,payload,7,true);
    checks+=parser_case(&client,payload,6,false);
    cat_cancel(&client);return checks;
}
int main(int argc,char **argv) {
    assert(argc==3&&(!strcmp(argv[1],"--fixture")||!strcmp(argv[1],"--interrupt-fixture")));
    bool interrupts=!strcmp(argv[1],"--interrupt-fixture");
    unsigned checks=parser_checks();
    lv_init();lv_display_t *display=lv_display_create(360,360);assert(display);
    lv_display_set_color_format(display,LV_COLOR_FORMAT_XRGB8888);
    lv_display_set_buffers(display,pixels,NULL,sizeof pixels,LV_DISPLAY_RENDER_MODE_FULL);lv_display_set_flush_cb(display,flush);
    lv_obj_t *root=lv_screen_active();lv_obj_remove_style_all(root);lv_obj_set_style_bg_opa(root,LV_OPA_COVER,0);
    lv_obj_set_style_bg_color(root,TC(CANVAS),0);lv_obj_clear_flag(root,LV_OBJ_FLAG_SCROLLABLE);
    spotify_create(root);spotify_visibility(true);wait_search();assert(!code()[0]);
    wait_playback("Choose a track");capture_public(display,root,argv[2],"idle");
    if(interrupts) {
        search_public();uint64_t generation;unsigned index=known_index(&generation);
        lv_obj_scroll_to_view(nth("spotify.catalog.result",index),LV_ANIM_OFF);pump();
        lv_obj_send_event(nth("spotify.catalog.result",index),LV_EVENT_CLICKED,NULL);
        uint64_t deadline=sp_now_ms()+10000;cat_client observed;cat_init(&observed);exchange(&observed,CAT_INFO);
        do { exchange(&observed,CAT_STATUS);assert(sp_now_ms()<deadline); } while(!observed.state.playback.load_pending||strcmp(observed.state.playback.phase,"loading"));
        assert(observed.state.busy&&observed.state.load_queued&&observed.state.playback.pcm_samples==0&&!observed.state.playback.sink_running);
        uint64_t selected_generation=observed.state.playback.generation;cat_cancel(&observed);
        deadline=sp_now_ms()+2000;
        cat_playback widget;
        /* The independent peer can observe Loading before the UI has consumed its
         * next STATUS. Wait for the actual widget's matching generation instead
         * of clicking an already-enabled Stop with the earlier queued ACK epoch. */
        while(!spotify_catalog_playback_snapshot(&widget)||widget.generation!=selected_generation
              ||!widget.load_pending||strcmp(widget.phase,"loading")
              ||lv_obj_has_state(find("spotify.playback.stop"),LV_STATE_DISABLED)) {
            assert(sp_now_ms()<deadline);pump();
        }
        assert(widget.pcm_samples==0&&!widget.sink_running&&!widget.failed&&!widget.control_pending);
        uint64_t began=sp_now_ms();click_control("spotify.playback.stop","Stopped; choose a track");
        uint64_t stop_elapsed_ms=sp_now_ms()-began;assert(stop_elapsed_ms<2000);
        cat_init(&observed);exchange(&observed,CAT_INFO);exchange(&observed,CAT_STATUS);
        assert(observed.state.playback.generation==selected_generation&&!strcmp(observed.state.playback.phase,"stopped")&&!observed.state.playback.load_pending&&!observed.state.playback.control_pending&&!observed.state.playback.sink_running&&observed.state.playback.pcm_samples==0&&!observed.state.busy);
        cat_cancel(&observed);capture_public(display,root,argv[2],"loading-stopped");
        /* Start a real keyboard catalog request but leave the two-second actor future pending. */
        lv_obj_send_event(find("spotify.catalog.search"),LV_EVENT_CLICKED,NULL);assert(kbinput_active());clear_keyboard();
        for(const char *p=public_query;*p;p++) {char letter[2]={*p,0};key(*p==' '?"space":letter);}key(LV_SYMBOL_OK);
        deadline=sp_now_ms()+1000;cat_init(&observed);exchange(&observed,CAT_INFO);
        do { exchange(&observed,CAT_STATUS);assert(sp_now_ms()<deadline); } while(!observed.state.busy||strcmp(observed.state.phase,"searching"));
        cat_cancel(&observed);
        while(lv_obj_has_state(find("spotify.signout.begin"),LV_STATE_DISABLED)) {assert(sp_now_ms()<deadline);pump();}
        began=sp_now_ms();lv_obj_send_event(find("spotify.signout.begin"),LV_EVENT_CLICKED,NULL);
        deadline=began+2000;cat_init(&observed);exchange(&observed,CAT_INFO);
        /* A responsive acknowledgement/progress state is distinct from owned
         * runtime joins and vault erasure. Keep the native cleanup owner intact. */
        do { exchange(&observed,CAT_STATUS);assert(sp_now_ms()<deadline); }
        while(strcmp(observed.state.phase,"signing_out")
              && !(observed.state.playback.join_complete&&!strcmp(observed.state.playback.phase,"closed")));
        uint64_t logout_ack_elapsed_ms=sp_now_ms()-began;
        cat_cancel(&observed);deadline=began+15000;
        while(strcmp(auth_title_text(),"Sign in to Spotify")||lv_obj_has_flag(auth_panel_object(),LV_OBJ_FLAG_HIDDEN)) {
            assert(sp_now_ms()<deadline);pump();
        }
        assert(!code()[0]);cat_init(&observed);exchange(&observed,CAT_INFO);exchange(&observed,CAT_STATUS);
        assert(!observed.state.grant_present&&!observed.state.busy&&!observed.state.playback.load_pending&&!observed.state.playback.sink_running&&observed.state.playback.join_complete&&!strcmp(observed.state.playback.phase,"closed")&&observed.state.playback.pcm_samples==0);
        uint64_t logout_join_elapsed_ms=sp_now_ms()-began;assert(logout_join_elapsed_ms<15000);
        cat_cancel(&observed);capture_public(display,root,argv[2],"busy-logout");spotify_visibility(false);
        printf("{\"event\":\"resident_playback_interrupt_ui_summary\",\"success\":true,\"fixture_only\":true,\"parser_checks\":%u,\"stop_during_loading\":true,\"logout_during_search\":true,\"logout_ack_responsive\":true,\"logout_join_bounded\":true,\"stop_elapsed_ms\":%" PRIu64 ",\"logout_ack_elapsed_ms\":%" PRIu64 ",\"logout_join_elapsed_ms\":%" PRIu64 ",\"native_service_run\":true,\"real_authentication_qualified\":false,\"real_pcm_qualified\":false,\"hardware_actions\":0}\n",checks,stop_elapsed_ms,logout_ack_elapsed_ms,logout_join_elapsed_ms);
        return 0;
    }
    search_public();uint64_t generation;unsigned index=known_index(&generation);
    printf("{\"event\":\"resident_playback_ui_selection\",\"fixture_only\":true,\"index\":%u,\"catalog_generation\":%" PRIu64 ",\"hardware_actions\":0}\n",index,generation);fflush(stdout);
    lv_obj_scroll_to_view(nth("spotify.catalog.result",index),LV_ANIM_OFF);pump();
    lv_obj_send_event(nth("spotify.catalog.result",index),LV_EVENT_CLICKED,NULL);wait_playback("Playing");capture_public(display,root,argv[2],"playing");
    assert(lv_obj_has_state(nth("spotify.catalog.result",index),LV_STATE_DISABLED));
    lv_obj_send_event(nth("spotify.catalog.result",index),LV_EVENT_CLICKED,NULL);pump();wait_playback("Playing");
    click_control("spotify.playback.pause","Paused");capture_public(display,root,argv[2],"paused");
    assert(lv_obj_has_state(nth("spotify.catalog.result",index),LV_STATE_DISABLED));
    assert(lv_obj_has_state(find("spotify.playback.pause"),LV_STATE_DISABLED));
    click_control("spotify.playback.resume","Playing");capture_public(display,root,argv[2],"resumed");
    /* Private test-only signal makes the synthetic service emit a terminal state. */
    FILE *signal=fopen("/private/fixture-ended","wb");assert(signal&&!fclose(signal));
    wait_playback("Track ended");capture_public(display,root,argv[2],"ended");
    assert(lv_obj_has_state(nth("spotify.catalog.result",index),LV_STATE_DISABLED));
    lv_obj_send_event(nth("spotify.catalog.result",index),LV_EVENT_CLICKED,NULL);pump();wait_playback("Track ended");
    click_control("spotify.playback.stop","Stopped; choose a track");capture_public(display,root,argv[2],"stopped");
    assert(!lv_obj_has_state(nth("spotify.catalog.result",index),LV_STATE_DISABLED));
    assert(lv_obj_has_state(find("spotify.playback.resume"),LV_STATE_DISABLED));
    /* Stopped tracks cannot resume: the actual row selection issues a new load. */
    lv_obj_scroll_to_view(nth("spotify.catalog.result",index),LV_ANIM_OFF);pump();
    lv_obj_send_event(nth("spotify.catalog.result",index),LV_EVENT_CLICKED,NULL);wait_playback("Playing");
    search_public();wait_playback("Playing");uint64_t searched_generation;known_index(&searched_generation);assert(searched_generation!=generation);
    capture_public(display,root,argv[2],"search-while-playing");
    lv_obj_send_event(find("spotify.signout.begin"),LV_EVENT_CLICKED,NULL);wait_title("Sign in to Spotify");assert(!code()[0]);
    cat_client closed;cat_init(&closed);exchange(&closed,CAT_INFO);exchange(&closed,CAT_STATUS);
    assert(!strcmp(closed.state.playback.phase,"closed")&&closed.state.playback.join_complete&&!closed.state.playback.sink_running&&!closed.state.grant_present);cat_cancel(&closed);
    capture_public(display,root,argv[2],"signed-out");spotify_visibility(false);assert(!code()[0]);
    printf("{\"event\":\"resident_playback_ui_fixture_summary\",\"success\":true,\"fixture_only\":true,\"parser_checks\":%u,\"pause\":true,\"resume\":true,\"stop\":true,\"ended_stop_reload\":true,\"row_selection_gated\":true,\"search_while_playing\":true,\"logout_closed\":true,\"real_authentication_qualified\":false,\"real_pcm_qualified\":false,\"hardware_actions\":0}\n",checks);
    return 0;
}
