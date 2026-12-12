/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test: the real diskOS styling pass (snapshot theme_kit.c, linked unchanged) over the real Spotify screen
 * (overlay spotify_catalog.c), with a textured screen root and an active flat-list kit. The kit's KIT_ROW styler is
 * theme.c theme_list_row's body (flat-list trait on); every other role is restyled destructively, so any object the
 * pass is allowed to touch shows it. Build-3 on the device showed exactly this failure (texture + cleared Search).
 * PHYSICALLY CIRCULAR 360x360; nothing connects to a socket, device or account. */
#include "spotify_catalog.c"
#include <stdlib.h>

static int failures, checks;
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)

/* ---- theme seams the pass and the screen read (theme.c / ui.c / screenmgr.c) ---- */
int theme_font_size(void) { return 1; }
const lv_font_t *theme_font_base(int px) { return px >= 28 ? &lv_font_montserrat_28 : px >= 26 ? &lv_font_montserrat_26 : px >= 24 ? &lv_font_montserrat_24 : px >= 22 ? &lv_font_montserrat_22 : px >= 20 ? &lv_font_montserrat_20 : px >= 18 ? &lv_font_montserrat_18 : px >= 16 ? &lv_font_montserrat_16 : &lv_font_montserrat_14; }
const lv_font_t *ui_text_font(int px) { return theme_font_base(px > 20 ? 20 : px); }
const lv_font_t *theme_font(theme_font_role_t role) { (void)role; return &lv_font_montserrat_12; }   /* the theme's "pixel" face */
const lv_font_t *theme_font_substitute(const lv_font_t *f) { return f == &lv_font_montserrat_12 ? NULL : &lv_font_montserrat_12; }
const lv_font_t *theme_font_smaller(const lv_font_t *f) { (void)f; return NULL; }
const char theme_title_tag = 0;
lv_color_t theme_color(theme_color_role_t role) { (void)role; return lv_color_hex(0x808080); }
lv_color_t theme_color_from_rgb(uint32_t rgb) { return lv_color_hex(rgb & 0xFFFFFFu); }
void theme_screen_solid(lv_obj_t *root) { if(root) lv_obj_set_style_bg_image_src(root, NULL, 0); }   /* theme.c, verbatim */
static lv_obj_t *screen_root;
int screen_current(void) { return 0; }
lv_obj_t *screen_get_root(int which) { (void)which; return screen_root; }
lv_obj_t *kit_default_header(lv_obj_t *root, const char *title, lv_event_cb_t back_cb) { (void)root; (void)title; (void)back_cb; return NULL; }
/* the flat-list kit */
static int styled, styled_spotify;
static lv_obj_t *outsider;
static bool inside(lv_obj_t *o) { for(; o; o = lv_obj_get_parent(o)) if(o == panel) return true; return false; }
static void flat_style(lv_obj_t *o, kit_role_t r) {
    styled++; if(inside(o) || o == screen_root) styled_spotify++;
    if(r == KIT_ROW) {   /* theme.c theme_list_row, flat-list trait on */
        int h = lv_obj_get_style_height(o, 0);
        lv_obj_set_style_bg_opa(o, LV_OPA_TRANSP, 0); lv_obj_set_style_bg_opa(o, LV_OPA_TRANSP, LV_STATE_PRESSED);
        lv_obj_set_style_border_side(o, LV_BORDER_SIDE_BOTTOM, 0); lv_obj_set_style_border_width(o, 1, 0);
        lv_obj_set_style_radius(o, h > 0 ? h / 2 : 24, 0);
    } else if(r == KIT_SCREEN) lv_obj_set_style_bg_color(o, lv_color_hex(0xEEEEEE), 0);
    else if(r == KIT_BUTTON || r == KIT_CARD || r == KIT_ICON_BUTTON) lv_obj_set_style_bg_opa(o, LV_OPA_TRANSP, 0);
}
static theme_kit_t flat_kit = { .id = "flat-test", .style = flat_style };
const theme_kit_t *theme_kit_for_active(void) { return &flat_kit; }
/* ---- the screen's other seams (as geometry_test.c) ---- */
void ui_toast(const char *msg) { (void)msg; }
void ui_toast_route(int (*show)(const char *msg)) { (void)show; }
void kbinput_open(const char *title, const char *initial, kbinput_done_cb_t cb) { (void)title; (void)initial; (void)cb; }
void screen_back(void) {}
uint64_t sp_now_ms(void) { return 1000000; }
void cat_init(cat_client *c) { memset(c, 0, sizeof *c); c->fd = -1; }
void cat_cancel(cat_client *c) { c->fd = -1; }
void cat_clear_pairing(cat_client *c) { memset(&c->pairing, 0, sizeof c->pairing); }
bool cat_busy(const cat_client *c) { return c->fd >= 0; }
int cat_begin(cat_client *c, const char *p, cat_command m, const char *q, uint32_t o, uint64_t g, unsigned i, uint64_t n) { (void)p; (void)q; (void)o; (void)g; (void)i; (void)n; c->command = m; c->fd = 7; return 0; }
int cat_begin_playback(cat_client *c, const char *p, cat_command m, const char *s, uint64_t g, uint64_t n) { (void)c; (void)p; (void)m; (void)s; (void)g; (void)n; return -1; }
int cat_begin_authorization(cat_client *c, const char *p, cat_command m, const char *s, uint64_t i, uint64_t n) { (void)c; (void)p; (void)m; (void)s; (void)i; (void)n; return -1; }
int cat_begin_library(cat_client *c, const char *p, cat_command m, const char *s, uint64_t g, unsigned i, uint64_t n) { (void)c; (void)p; (void)m; (void)s; (void)g; (void)i; (void)n; return -1; }
int cat_step(cat_client *c, uint64_t now) { (void)c; (void)now; return 0; }
int cat_begin_seek(cat_client *c, const char *p, const char *i, uint64_t g, uint64_t ms, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)ms; (void)n; return -1; }
int cat_begin_lyrics(cat_client *c, const char *p, const char *i, uint64_t g, uint32_t o, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)o; (void)n; return -1; }
bool cat_library_is_container(const cat_library *l) { return l->present && (!strcmp(l->view, "playlists") || !strcmp(l->view, "albums")); }
int cat_begin_search_categories(cat_client *c, const char *p, const char *i, uint64_t g, const char *q, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)q; (void)n; return -1; }
/* every request builder commands.c names: GCC keeps the references clang's -O1 drops, so stub them all (refused) */
int cat_begin_library_filter(cat_client *c, const char *p, const char *i, uint64_t g, const char *r, const char *q, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)r; (void)q; (void)n; return -1; }
int cat_begin_queue(cat_client *c, const char *p, cat_command m, const char *i, uint64_t g, uint64_t n) { (void)c; (void)p; (void)m; (void)i; (void)g; (void)n; return -1; }
int cat_begin_save(cat_client *c, const char *p, const char *i, uint64_t g, bool on, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)on; (void)n; return -1; }
int cat_begin_shuffle(cat_client *c, const char *p, const char *i, uint64_t g, bool on, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)on; (void)n; return -1; }
int cat_begin_repeat(cat_client *c, const char *p, const char *i, uint64_t g, cat_repeat m, uint64_t n) { (void)c; (void)p; (void)i; (void)g; (void)m; (void)n; return -1; }
int cat_begin_recovery_retry(cat_client *c, const char *p, const char *i, uint64_t n) { (void)c; (void)p; (void)i; (void)n; return -1; }
bool spotify_art_submit(const spotify_art_job *job) { (void)job; return true; }
void spotify_art_cancel(void) {}
bool spotify_art_take(spotify_art_result *out) { (void)out; return false; }
void spotify_art_free(uint8_t *pixels) { free(pixels); }
/* r4 global seams: inert here (this test is about the styling pass only) */
void home_set_now_playing(const char *t, const char *a, lv_color_t c, bool p) { (void)t; (void)a; (void)c; (void)p; }
void home_set_art_src(const void *src) { (void)src; }
void home_set_backdrop(const char *src) { (void)src; }
void quicksettings_refresh(int playing) { (void)playing; }
void screen_show(int which) { (void)which; }
void wifi_open(void) {}
void ui_stock_now_playing_resync(void) {}
bool ui_local_audio_playing(void) { return false; }
int ui_local_pause(void) { return 0; }
bool ui_spotify_source_ok(void) { return true; }
void ui_local_intent_ready(uint64_t serial) { (void)serial; }
void ui_local_intent_cancel(uint64_t serial, const char *why) { (void)serial; (void)why; }

static void flush_dummy_cb(lv_event_t *e) { (void)e; }
static void flush(lv_display_t *d, const lv_area_t *a, uint8_t *px) { (void)a; (void)px; lv_display_flush_ready(d); }
int main(void) {
    lv_init();
    lv_display_t *d = lv_display_create(360, 360);
    static uint8_t buf[360 * 360 * 4] __attribute__((aligned(64)));   /* LV_DRAW_BUF_ALIGN: lv_display_set_buffers asserts it */
    lv_display_set_buffers(d, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_DIRECT); lv_display_set_flush_cb(d, flush);
    /* screenmgr.c screen_make_root: a root with the theme canvas and a dot-grid texture */
    screen_root = lv_obj_create(lv_screen_active()); lv_obj_remove_style_all(screen_root); lv_obj_set_size(screen_root, 360, 360);
    static uint8_t texel[4]; static lv_image_dsc_t texture = { .header = { .magic = LV_IMAGE_HEADER_MAGIC, .cf = LV_COLOR_FORMAT_XRGB8888, .w = 1, .h = 1, .stride = 4 }, .data_size = 4, .data = texel };
    lv_obj_set_style_bg_image_src(screen_root, &texture, 0);
    spotify_catalog_create(screen_root);
    spotify_catalog_visibility(true);
    kit_install();
    kit_pass(screen_root);        /* the pass screen show runs */
    lv_refr_now(NULL);            /* and the one before every redraw (kit_install's REFR_START hook) */
    CHECK(lv_obj_get_style_bg_image_src(screen_root, 0) == NULL, "no theme texture behind Spotify");
    CHECK(styled_spotify == 0, "the real pass styled %d Spotify objects", styled_spotify);
    CHECK(lv_obj_get_style_bg_opa(home_search, 0) == LV_OPA_COVER && lv_color_to_u32(lv_obj_get_style_bg_color(home_search, 0)) == lv_color_to_u32(lv_color_hex(0xFFFFFF)),
          "the white Search pill keeps its fill (a KIT_ROW to the pass)");
    CHECK(lv_obj_get_style_text_font(titles[0], 0) == &lv_font_montserrat_16 && lv_obj_get_style_text_font(head_title, 0) == &lv_font_montserrat_16
          && lv_obj_get_style_text_font(auth_title, 0) == &lv_font_montserrat_16, "no face substituted by the theme");
    CHECK(lv_obj_get_style_bg_opa(home_card, 0) == LV_OPA_COVER && lv_obj_get_style_bg_opa(lv_obj_get_parent(row_images[0]), 0) == LV_OPA_COVER, "cards and art boxes keep their fills");
    /* control: the pass is live; an object built outside the Spotify tree is styled */
    lv_obj_t *holder = lv_obj_create(lv_screen_active()); lv_obj_set_size(holder, 360, 360);
    outsider = lv_button_create(holder); lv_obj_set_size(outsider, 256, 48); lv_obj_add_event_cb(outsider, flush_dummy_cb, LV_EVENT_CLICKED, NULL);
    lv_label_set_text(lv_label_create(outsider), "Control");
    int before = styled; kit_pass(holder);
    CHECK(styled > before && lv_obj_get_style_bg_opa(outsider, 0) == LV_OPA_TRANSP, "control: the same pass restyles an unkept 256x48 row");
    /* hiding and showing again keeps the whole tree kept */
    spotify_catalog_visibility(false); spotify_catalog_visibility(true); kit_pass(screen_root);
    CHECK(styled_spotify == 0, "still untouched after the screen is shown again");
    /* the Apps launcher tile (device build-6 showed it grey and round): kept black, 18 px, under the same pass */
    lv_obj_t *grid = lv_obj_create(holder); lv_obj_set_size(grid, 272, 252);
    lv_obj_t *tile = spotify_launcher_tile(grid, flush_dummy_cb, "apps.spotify");
    kit_pass(holder);
    CHECK(lv_color_to_u32(lv_obj_get_style_bg_color(tile, 0)) == lv_color_to_u32(lv_color_hex(0x000000)) && lv_obj_get_style_bg_opa(tile, 0) == LV_OPA_COVER
          && lv_obj_get_style_radius(tile, 0) == 18 && lv_color_to_u32(lv_obj_get_style_text_color(lv_obj_get_child(tile, 1), 0)) == lv_color_to_u32(lv_color_hex(0xFFFFFF)) && lv_obj_get_style_border_width(tile, 0) == 1, "launcher tile keeps black, 18 px radius and its caption");
    printf("theme pass checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
