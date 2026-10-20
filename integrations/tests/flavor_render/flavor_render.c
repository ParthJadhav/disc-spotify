/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Flavor host render: the SpotiDisc module inside a PREPARED flavor UI tree (diskOS 1.2.1 or Disco 2.5.9), linked
 * with that tree's real LVGL, lv_conf.h, theme.c/theme_kit.c presets, fonts, screen manager, launcher, Home and main.c
 * seams. Only the native socket client (catalog_ipc.c's cat_* functions) is replaced by scripted replies, so the frames
 * show the flavor's own rendering of real module code; they are not device proof. Three link-time wraps (GNU ld):
 * sp_now_ms (a fake clock), ui_spotify_source_ok (admission: the host has no player IPC) and theme_kit_for_active (the
 * real kit, its style calls counted when they land in the SpotiDisc tree).
 * PHYSICALLY CIRCULAR 360x360 GLASS, NOT SQUARE: touch targets clear the glass by >= 8 px, text by >= 6 px, targets
 * are >= 36 px. Nothing connects to a socket, device or account; names are synthetic.
 * usage: flavor-render PRESET VARIANT FONT_SIZE OUTDIR   (frames OUTDIR/<tag>-<scene>.ppm, report on stdout) */
#include "spotidisc_catalog.c"
#include "config.h"
#include <math.h>
#include <strings.h>
#include <sys/stat.h>

static int failures, checks;
static char tag[48], outdir[200];
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL [%s] ", tag); printf(__VA_ARGS__); printf("\n"); } } while(0)
const char *ui_action_of(const lv_obj_t *o);   /* theme_kit.c, DISKOS_HOST: the action ui_on() registered */

/* ---------------- time: one fake clock for LVGL and the module (sp_now_ms is wrapped at link) ---------------- */
static uint64_t fake_now = 1000000;
uint64_t __wrap_sp_now_ms(void) { return fake_now; }
static uint32_t tick_ms(void) { return (uint32_t)fake_now; }
time_t time(time_t *out) { time_t t = 1791022170; if(out) *out = t; return t; }   /* stable host clocks in frames */
/* Admission: the flavor's real gate (main.c, sp_host_can_acquire) refuses on a host with no player IPC, which is right.
 * The module's calls are wrapped at link to admit, so a row tap can reach Now Playing; main() prints the real verdict. */
bool __real_ui_spotify_source_ok(void);
bool __wrap_ui_spotify_source_ok(void) { return true; }
static void settle(int ms) { for(int i = 0; i < ms; i += 10) { fake_now += 10; lv_timer_handler(); } }

/* ---------------- the cat_* seam (as ui/tests/spotify/geometry_test.c): records, replies with scripted state ------- */
static char fake_instance[33] = "0123456789abcdef0123456789abcdef";
static struct { bool pending; int result; bool ok, accepted; cat_state state; } reply;
void cat_init(cat_client *c) { memset(c, 0, sizeof *c); c->fd = -1; }
void cat_cancel(cat_client *c) { c->fd = -1; }
void cat_clear_pairing(cat_client *c) { memset(&c->pairing, 0, sizeof c->pairing); }
bool cat_busy(const cat_client *c) { return c->fd >= 0; }
static int record(cat_client *c, cat_command command) { c->command = command; c->fd = 7; c->request_started = fake_now; return 0; }
int cat_begin(cat_client *c, const char *p, cat_command m, const char *q, uint32_t o, uint64_t g, unsigned i, uint64_t n) { (void)p; (void)q; (void)o; (void)g; (void)i; (void)n; return record(c, m); }
int cat_begin_playback(cat_client *c, const char *p, cat_command m, const char *s, uint64_t g, uint64_t n) { (void)p; (void)s; (void)g; (void)n; return record(c, m); }
int cat_begin_authorization(cat_client *c, const char *p, cat_command m, const char *s, uint64_t i, uint64_t n) { (void)p; (void)s; (void)i; (void)n; return record(c, m); }
int cat_begin_library(cat_client *c, const char *p, cat_command m, const char *s, uint64_t g, unsigned i, uint64_t n) { (void)p; (void)s; (void)g; (void)i; (void)n; return record(c, m); }
int cat_begin_queue(cat_client *c, const char *p, cat_command m, const char *s, uint64_t g, uint64_t n) { (void)p; (void)s; (void)g; (void)n; return record(c, m); }
int cat_begin_seek(cat_client *c, const char *p, const char *s, uint64_t g, uint64_t ms, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)ms; (void)n; return -1; }
int cat_begin_lyrics(cat_client *c, const char *p, const char *s, uint64_t g, uint32_t o, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)o; (void)n; return -1; }
int cat_begin_save(cat_client *c, const char *p, const char *s, uint64_t g, bool v, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)v; (void)n; return -1; }
int cat_begin_shuffle(cat_client *c, const char *p, const char *s, uint64_t g, bool v, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)v; (void)n; return -1; }
int cat_begin_repeat(cat_client *c, const char *p, const char *s, uint64_t g, cat_repeat v, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)v; (void)n; return -1; }
int cat_begin_recovery_retry(cat_client *c, const char *p, const char *s, uint64_t n) { (void)c; (void)p; (void)s; (void)n; return -1; }
int cat_begin_service(cat_client *c, const char *p, bool l, const cat_service_state *e, uint64_t n) { (void)c; (void)p; (void)l; (void)e; (void)n; return -1; }
int cat_begin_search_categories(cat_client *c, const char *p, const char *s, uint64_t g, const char *q, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)q; (void)n; return -1; }
int cat_begin_library_filter(cat_client *c, const char *p, const char *s, uint64_t g, const char *r, const char *q, uint64_t n) { (void)c; (void)p; (void)s; (void)g; (void)r; (void)q; (void)n; return -1; }
bool cat_library_is_container(const cat_library *l) {
    static const char *const views[] = { "playlists", "albums", "search", "artists", "artist", "recent" };
    if(!l->present) return false;
    for(unsigned i = 0; i < 6; i++) if(!strcmp(l->view, views[i])) return true;
    return false;
}
int cat_parse(cat_client *c, const char *json, size_t length) { (void)c; (void)json; (void)length; return -1; }
int cat_step(cat_client *c, uint64_t now) {
    (void)now;
    if(!reply.pending) return 0;
    reply.pending = false; c->fd = -1;
    c->ok = reply.ok; c->accepted = reply.accepted; c->error[0] = 0;
    if(c->command == CAT_INFO) { c->native_pinned = true; c->page_size = 5; snprintf(c->native_instance, sizeof c->native_instance, "%s", fake_instance); }
    else c->state = reply.state;
    return reply.result;
}
/* the artwork worker is not in a DISKOS_HOST translation unit (spotify_catalog.c); no art is decoded here */
bool spotify_art_submit(const spotify_art_job *job) { (void)job; return true; }
void spotify_art_cancel(void) {}
bool spotify_art_take(spotify_art_result *out) { (void)out; return false; }
void spotify_art_free(uint8_t *pixels) { free(pixels); }

/* ---------------- state builders (geometry_test.c shapes, synthetic names) ---------------- */
static cat_state base_state(void) {
    cat_state s; memset(&s, 0, sizeof s);
    snprintf(s.phase, sizeof s.phase, "signed_in"); s.grant_present = true; s.generation = 10;
    snprintf(s.authorization.phase, sizeof s.authorization.phase, "complete"); snprintf(s.authorization.step, sizeof s.authorization.step, "playback");
    snprintf(s.playback.phase, sizeof s.playback.phase, "idle"); s.playback.generation = 3;
    return s;
}
static void with_tracks(cat_state *s, unsigned count) {
    snprintf(s->phase, sizeof s->phase, "ready"); s->offset = 0; s->has_more = true; s->busy = false; s->error[0] = 0;
    s->paging_qualified = true; s->generation++; s->count = count;
    for(unsigned i = 0; i < count; i++) {
        snprintf(s->tracks[i].uri, sizeof s->tracks[i].uri, "spotify:track:%022u", i);
        snprintf(s->tracks[i].title, sizeof s->tracks[i].title, "Synthetic Track %u With A Long Title", i + 1);
        snprintf(s->tracks[i].artist, sizeof s->tracks[i].artist, "Fixture Artist %u", i + 1);
    }
}
static void respond(bool accepted, const cat_state *state) {
    reply.pending = true; reply.result = 1; reply.ok = true; reply.accepted = accepted; if(state) reply.state = *state;
    tick(NULL);
}
static void status(const cat_state *s) { fake_now += 6000; tick(NULL); respond(false, s); }

/* ---------------- display ---------------- */
static unsigned char pixels[360 * 360 * 3];
static void flush(lv_display_t *d, const lv_area_t *a, unsigned char *p) {
    int width = a->x2 - a->x1 + 1;
    for(int y = a->y1; y <= a->y2; y++) memcpy(pixels + ((size_t)y * 360 + a->x1) * 3, p + (size_t)(y - a->y1) * width * 3, (size_t)width * 3);
    lv_display_flush_ready(d);
}
static void write_frame(const char *scene) {
    settle(60); lv_obj_invalidate(lv_screen_active()); lv_refr_now(NULL);
    char path[320]; snprintf(path, sizeof path, "%s/%s-%s.ppm", outdir, tag, scene);
    FILE *f = fopen(path, "wb"); if(!f) { CHECK(0, "cannot write %s", path); return; }
    fprintf(f, "P6\n360 360\n255\n");
    for(int y = 0; y < 360; y++) for(int x = 0; x < 360; x++) {   /* RGB888 is stored B,G,R; outside the glass is masked */
        const unsigned char *p = pixels + (y * 360 + x) * 3; double dx = x + .5 - 180, dy = y + .5 - 180;
        bool glass = dx * dx + dy * dy <= 180.0 * 180.0;
        unsigned char rgb[3] = { glass ? p[2] : 40, glass ? p[1] : 16, glass ? p[0] : 16 };
        fwrite(rgb, 1, 3, f);
    }
    fclose(f);
}

/* ---------------- the round glass (geometry_test.c rules) ---------------- */
/* Signed RADIAL clearance of a pixel rect from the glass: 180 minus the distance from (180,180) to its farthest outer
 * corner, pixel edges x1..x2+1, y1..y2+1 (>= 8 is inside the 172 px touch circle, >= 6 inside the 174 px text circle).
 * It replaces the horizontal gap to the chord at the top/bottom rows, which overstated corners: Back at 84,34 44x44
 * read 9.3 px there but clears the glass by 5.3 px (docs/research/radial-clearance.md). */
static double clearance(const lv_area_t *a) {
    double dx = fmax(fabs(a->x1 - 180.0), fabs(a->x2 + 1.0 - 180.0)), dy = fmax(fabs(a->y1 - 180.0), fabs(a->y2 + 1.0 - 180.0));
    return 180.0 - hypot(dx, dy);
}
static bool shown(lv_obj_t *o) { for(; o; o = lv_obj_get_parent(o)) if(lv_obj_has_flag(o, LV_OBJ_FLAG_HIDDEN)) return false; return true; }
static bool visible_area(lv_obj_t *o, lv_area_t *out) {
    lv_obj_get_coords(o, out);
    for(lv_obj_t *p = lv_obj_get_parent(o); p; p = lv_obj_get_parent(p)) {
        lv_area_t b; lv_obj_get_coords(p, &b);
        out->x1 = LV_MAX(out->x1, b.x1); out->y1 = LV_MAX(out->y1, b.y1); out->x2 = LV_MIN(out->x2, b.x2); out->y2 = LV_MIN(out->y2, b.y2);
        if(out->x1 > out->x2 || out->y1 > out->y2) return false;
    }
    return true;
}
/* the hit area: the click area (ext_click_area included) clipped by every non-OVERFLOW_VISIBLE ancestor, as
 * lv_indev_search_obj() descends. The 8 px rule applies to this whole area, not only the drawn rect. */
static bool touch_area(lv_obj_t *o, lv_area_t *out) {
    lv_obj_get_click_area(o, out);
    for(lv_obj_t *p = lv_obj_get_parent(o); p; p = lv_obj_get_parent(p)) {
        if(lv_obj_has_flag(p, LV_OBJ_FLAG_OVERFLOW_VISIBLE)) continue;
        lv_area_t b; lv_obj_get_coords(p, &b);
        out->x1 = LV_MAX(out->x1, b.x1); out->y1 = LV_MAX(out->y1, b.y1); out->x2 = LV_MIN(out->x2, b.x2); out->y2 = LV_MIN(out->y2, b.y2);
        if(out->x1 > out->x2 || out->y1 > out->y2) return false;
    }
    return true;
}
static double worst_touch = 1e9, worst_text = 1e9; static int smallest_target = 1000, smallest_line = 1000;
/* a host-owned launcher entry: measured and printed as a NOTE (the adapters reuse the host's launcher layouts) */
static void note_target(const char *scene, lv_obj_t *o, const char *act) {
    lv_area_t a, full; if(!touch_area(o, &a)) return; lv_obj_get_coords(o, &full);
    double c = clearance(&a); int w = lv_area_get_width(&full), h = lv_area_get_height(&full);
    printf("%s [%s] %s: host-owned %s, hit area %d,%d..%d,%d, %dx%d, radial glass clearance %.1f px\n", c >= 8.0 && (w < h ? w : h) >= 36 ? "ok  " : "NOTE",
           tag, scene, act, a.x1, a.y1, a.x2, a.y2, w, h, c);
}
static void audit_target(const char *scene, lv_obj_t *o, const char *act) {
    lv_area_t a, full; if(!touch_area(o, &a)) return;
    double c = clearance(&a); if(c < worst_touch) worst_touch = c;
    CHECK(c >= 8.0, "%s: touch target %s at %d,%d..%d,%d clears the glass by %.1f px (< 8)", scene, act, a.x1, a.y1, a.x2, a.y2, c);
    lv_obj_get_coords(o, &full);
    int w = lv_area_get_width(&full), h = lv_area_get_height(&full), m = w < h ? w : h;
    if(strcmp(act, "spotify.keyboard.key")) { if(m < smallest_target) smallest_target = m; CHECK(m >= 36, "%s: touch target %s is %dx%d (< 36 px)", scene, act, w, h); }
}
static void audit(const char *scene, lv_obj_t *o) {
    if(!shown(o)) return;
    const char *act = ui_action_of(o);
    if(act) audit_target(scene, o, act);
    lv_area_t a;
    if(lv_obj_check_type(o, &lv_label_class) && lv_label_get_text(o)[0] && visible_area(o, &a)) {
        double c = clearance(&a); if(c < worst_text) worst_text = c;
        CHECK(c >= 6.0, "%s: text \"%.24s\" at %d,%d..%d,%d clears the glass by %.1f px (< 6)", scene, lv_label_get_text(o), a.x1, a.y1, a.x2, a.y2, c);
        const lv_font_t *f = lv_obj_get_style_text_font(o, 0);
        if(f->line_height < smallest_line) smallest_line = f->line_height;
        CHECK(f->line_height >= lv_font_montserrat_14.line_height, "%s: text \"%.24s\" line height %d below the 14 px face's %d", scene,
              lv_label_get_text(o), f->line_height, lv_font_montserrat_14.line_height);
    }
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) audit(scene, lv_obj_get_child(o, i));
}
static void click(lv_obj_t *o) {
    lv_obj_send_event(o, LV_EVENT_PRESSED, NULL); lv_obj_send_event(o, LV_EVENT_RELEASED, NULL);
    lv_obj_send_event(o, LV_EVENT_SHORT_CLICKED, NULL); lv_obj_send_event(o, LV_EVENT_CLICKED, NULL);
}
/* The flavor's real kit, wrapped at link (theme_kit.c -> theme.c): every style call of the real pass is counted when it
 * lands in the SpotiDisc tree, then forwarded unchanged. A kit without a styling pass stays without one. */
const theme_kit_t *__real_theme_kit_for_active(void);
static void (*real_style)(lv_obj_t *, kit_role_t);
static int styled_spotify, styled_total;
static void counting_style(lv_obj_t *o, kit_role_t role) {
    styled_total++;
    for(lv_obj_t *p = o; p; p = lv_obj_get_parent(p)) if(p == screen_get_root(SCR_SPOTIFY)) { styled_spotify++; break; }
    real_style(o, role);
}
const theme_kit_t *__wrap_theme_kit_for_active(void) {
    static theme_kit_t kit; kit = *__real_theme_kit_for_active();
    if(kit.style) { real_style = kit.style; kit.style = counting_style; }
    return &kit;
}
/* the flavor's styling pass must keep the module's own faces and fills (theme_pass_test.c, here with the real kit) */
static void kept(const char *scene) {
    CHECK(styled_spotify == 0, "%s: the flavor's styling pass restyled %d SpotiDisc objects (kit_keep bypassed)", scene, styled_spotify);
    CHECK(lv_obj_get_style_bg_image_src(screen_get_root(SCR_SPOTIFY), 0) == NULL, "%s: theme texture behind the SpotiDisc root", scene);
    CHECK(lv_obj_get_style_bg_opa(home_search, 0) == LV_OPA_COVER, "%s: the Search pill lost its fill", scene);
    CHECK(lv_obj_get_style_bg_opa(home_liked, 0) == LV_OPA_COVER, "%s: the Liked Songs tile lost its fill", scene);
    CHECK(lv_obj_get_style_radius(home_search, 0) > 0, "%s: the Search pill lost its round ends", scene);
}
/* host-owned targets drawn ABOVE SpotiDisc (later siblings of its root, the top layer; e.g. Null's right-rim drawer
 * handle, r4): an overlap with a SpotiDisc target fails, since a tap there reaches the host, not SpotiDisc */
static void overlap_with(const char *scene, lv_obj_t *host, const lv_area_t *h, const char *hact, lv_obj_t *o) {
    if(!shown(o)) return;
    const char *act = ui_action_of(o); lv_area_t a, i;
    if(act && touch_area(o, &a) && lv_area_intersect(&i, &a, h))
        CHECK(0, "%s: host-owned %s at %d,%d..%d,%d covers SpotiDisc %s at %d,%d..%d,%d (overlap %dx%d)", scene, hact,
              h->x1, h->y1, h->x2, h->y2, act, a.x1, a.y1, a.x2, a.y2, lv_area_get_width(&i), lv_area_get_height(&i));
    for(uint32_t k = 0; k < lv_obj_get_child_count(o); k++) overlap_with(scene, host, h, hact, lv_obj_get_child(o, k));
}
static void host_targets_over(const char *scene, lv_obj_t *root, lv_obj_t *o) {
    if(!shown(o)) return;
    const char *act = ui_action_of(o); lv_area_t h;
    if((act || lv_obj_has_flag(o, LV_OBJ_FLAG_CLICKABLE)) && lv_obj_get_width(o) < 300 && touch_area(o, &h))
        overlap_with(scene, o, &h, act ? act : "clickable", root);
    for(uint32_t k = 0; k < lv_obj_get_child_count(o); k++) host_targets_over(scene, root, lv_obj_get_child(o, k));
}
static void host_overlays(const char *scene, lv_obj_t *root) {
    lv_obj_t *parent = lv_obj_get_parent(root);
    for(int32_t k = lv_obj_get_index(root) + 1; parent && k < (int32_t)lv_obj_get_child_count(parent); k++)
        host_targets_over(scene, root, lv_obj_get_child(parent, k));
    for(uint32_t k = 0; k < lv_obj_get_child_count(lv_layer_top()); k++) host_targets_over(scene, root, lv_obj_get_child(lv_layer_top(), k));
}
#ifdef FLAVOR_DISCO
/* Null's right-rim drawer edge (null_theme.c, "null.nav.drawer", 312,152..359,207): the adapter hides it on SpotiDisc
 * (SCR_SPOTIFY in null_screen_entered()'s hidden list, beside SCR_NOWPLAYING); the host's Home must get it back */
static lv_obj_t *find_action(lv_obj_t *o, const char *act) {
    if(ui_action_of(o) && !strcmp(ui_action_of(o), act)) return o;
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) { lv_obj_t *f = find_action(lv_obj_get_child(o, i), act); if(f) return f; }
    return NULL;
}
static void null_drawer(const char *name, bool want) {
    if(!th_null()) return;
    lv_obj_t *e = find_action(lv_screen_active(), "null.nav.drawer");
    if(!e) e = find_action(lv_layer_top(), "null.nav.drawer");
    CHECK(e != NULL, "%s: Null's drawer edge (null.nav.drawer) not found", name); if(!e) return;
    printf("[%s] %s: null.nav.drawer %s\n", tag, name, shown(e) ? "shown" : "hidden");
    CHECK(shown(e) == want, "%s: Null's drawer edge is %s (want %s)", name, shown(e) ? "shown" : "hidden", want ? "shown" : "hidden");
}
#else
static void null_drawer(const char *name, bool want) { (void)name; (void)want; }
#endif
static void scene(const char *name, lv_obj_t *root) {
    write_frame(name); lv_obj_update_layout(root); audit(name, root); host_overlays(name, root); null_drawer(name, false);
}

/* ---------------- launcher seam: find the visible PRODUCT_NAME entry, tap it, land on SCR_SPOTIFY ---------------- */
static lv_obj_t *find_label(lv_obj_t *o, const char *text) {
    if(!shown(o)) return NULL;
    if(lv_obj_check_type(o, &lv_label_class) && !strcasecmp(lv_label_get_text(o), text)) return o;
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) { lv_obj_t *f = find_label(lv_obj_get_child(o, i), text); if(f) return f; }
    return NULL;
}
/* the entry's own tappable ancestor; a screen-sized gesture surface is not an entry */
static lv_obj_t *tappable(lv_obj_t *o) {
    for(; o; o = lv_obj_get_parent(o)) if(ui_action_of(o) || lv_obj_has_flag(o, LV_OBJ_FLAG_CLICKABLE))
        return lv_obj_get_width(o) >= 300 && lv_obj_get_height(o) >= 300 ? NULL : o;
    return NULL;
}
/* 1 when an entry named PRODUCT_NAME is on root and its tap (plus a landing page's Open, Disco) shows SCR_SPOTIFY */
static int launch_from(const char *name, int screen_id, void (*open)(void)) {
    if(open) open(); else screen_show(screen_id);
    settle(400);
    lv_obj_t *root = screen_get_root(screen_current());
    char s[64]; snprintf(s, sizeof s, "launcher-%s", name); write_frame(s);
    lv_obj_t *label = find_label(root, PRODUCT_NAME), *t = label ? tappable(label) : NULL;
    printf("[%s] launcher %s: entry %s\n", tag, name, t ? "present" : "absent");
    if(!t) return 0;
    lv_obj_update_layout(root); note_target(s, t, ui_action_of(t) ? ui_action_of(t) : "launcher entry");
    /* the diskOS Apps tile is SpotiDisc's own (spotify_launcher_tile, exported via the hooks): a hard check */
    if(ui_action_of(t) && !strcmp(ui_action_of(t), "apps.spotify")) audit_target(s, t, "apps.spotify");
    click(t); settle(400);
    if(screen_current() != SCR_SPOTIFY) {   /* Disco's Apps shelf: a landing page, then its Open button */
        lv_obj_t *land = screen_get_root(screen_current()); snprintf(s, sizeof s, "launcher-%s-landing", name); write_frame(s);
        lv_obj_t *open_label = find_label(land, "Open"), *b = open_label ? tappable(open_label) : NULL;
        if(b) { lv_obj_update_layout(land); note_target(s, b, "landing Open"); click(b); settle(400); }
    }
    printf("[%s] launcher %s: tap shows %s\n", tag, name, screen_current() == SCR_SPOTIFY ? "SpotiDisc" : "another screen");
    return screen_current() == SCR_SPOTIFY;
}
#ifdef FLAVOR_DISCO
void shortcut_run(const char *key);
static void open_all_apps(void) { screen_show(SCR_APPS); settle(100); shortcut_run("allapps"); }
#endif

int main(int argc, char **argv) {
    if(argc != 5) { fprintf(stderr, "usage: flavor-render PRESET VARIANT FONT_SIZE OUTDIR\n"); return 2; }
    setvbuf(stdout, NULL, _IONBF, 0); setenv("TZ", "UTC", 1); tzset();
    snprintf(outdir, sizeof outdir, "%s", argv[4]); mkdir(outdir, 0700);
    snprintf(tag, sizeof tag, "p%s-v%s-f%s", argv[1], argv[2], argv[3]);
    lv_init(); lv_tick_set_cb(tick_ms);
    lv_display_t *d = lv_display_create(360, 360);
    static unsigned char buf[360 * 360 * 3];
    lv_display_set_color_format(d, LV_COLOR_FORMAT_RGB888);
    lv_display_set_buffers(d, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_FULL);
    lv_display_set_flush_cb(d, flush);
    cfg_load();
    cfg_set_int_deferred("fork_theme_migrated", 1);
    cfg_set_int_deferred("theme_preset", atoi(argv[1])); cfg_set_int_deferred("theme_variant", atoi(argv[2]));
    cfg_set_int_deferred("theme_auto", 0); cfg_set_int_deferred("font_size", atoi(argv[3]));
    cfg_flush();
    theme_init();
    printf("[%s] theme preset %d (%s), variant %d, font size %d\n", tag, theme_preset(),
           theme_preset() >= 0 && theme_preset() < THEME_PRESET_COUNT && theme_preset_names[theme_preset()] ? theme_preset_names[theme_preset()] : "?",
           atoi(argv[2]), theme_font_size());
    screen_set_anim(0); screens_init(); screen_show(SCR_HOME); settle(200);
    printf("[%s] host admission (real main.c gate, host has no player IPC): %s; scripted as admitted below\n", tag,
           __real_ui_spotify_source_ok() ? "admitted" : "refused");
    write_frame("host-home"); null_drawer("host-home", true);

    /* launcher seams, before SpotiDisc is ever shown */
    int launched = launch_from("apps", SCR_APPS, NULL);
#ifdef FLAVOR_DISCO
    if(!launched) launched = launch_from("all-apps", SCR_APPS, open_all_apps);
    if(!launched) launched = launch_from("appshelf", SCR_APPSHELF, appshelf_open);
#endif
    CHECK(launched, "no visible launcher entry opens SpotiDisc (SCR_SPOTIFY)");
    if(!launched) { screen_show(SCR_SPOTIFY); settle(200); }   /* the screen itself is still rendered below */
    lv_obj_t *root = screen_get_root(SCR_SPOTIFY);

    /* SpotiDisc Home -> Liked list -> Now Playing -> Home playing, through the real screen and its tick */
    CHECK(visible && client.command == CAT_INFO, "showing SCR_SPOTIFY made the module visible and ask INFO");
    respond(false, NULL);
    cat_state s = base_state(); respond(false, &s);
    scene("spotidisc-home", root); kept("spotidisc-home");
    CHECK(view == VIEW_HOME && shown(home_liked), "SpotiDisc Home with Liked");
    cat_state liked = base_state(); with_tracks(&liked, 5);
    click(home_liked); respond(true, &liked); status(&liked);
    scene("spotidisc-list", root);
    CHECK(view == VIEW_LIST && shown(rows[0]), "the Liked list shows rows");
    click(rows[1]); cat_state play = liked; snprintf(play.playback.phase, sizeof play.playback.phase, "playing");
    play.playback.generation = 4; play.playback.sink_running = true; respond(true, &play); status(&play);
    scene("spotidisc-now-playing", root);
    CHECK(view == VIEW_PLAYING, "Now Playing after a row tap");
    spotify_catalog_back(); spotify_catalog_back(); settle(100);
    scene("spotidisc-home-playing", root); kept("spotidisc-home-playing");
#ifdef FLAVOR_DISCO
    /* an album accent change (ui.c -> kit_accent_changed) forces the Ring-family pass on the next shown screen */
    screen_show(SCR_HOME); settle(100); kit_accent_changed(); screen_show(SCR_SPOTIFY); settle(200);
    scene("spotidisc-after-accent", root); kept("spotidisc-after-accent");
#endif
    /* the host's own Home, fed by the module while it owns playback (home_set_now_playing seam). Disco: reached with the
     * host's real Back (screen_back(), as the edge swipe and the module's leave_playing() fallback), from Home's push */
#ifdef FLAVOR_DISCO
    screen_back(); settle(400);
    CHECK(screen_current() == SCR_HOME, "Back from SpotiDisc lands on screen %d, not the host's Home", screen_current());
    if(screen_current() != SCR_HOME) { screen_show(SCR_HOME); settle(400); }
#else
    screen_show(SCR_HOME); settle(400);
#endif
    write_frame("host-home-spotidisc"); null_drawer("host-home-spotidisc", true);

    printf("[%s] styling pass: %s, %d calls, %d inside SpotiDisc\n", tag, real_style ? "active" : "none (no kit style)", styled_total, styled_spotify);
    printf("[%s] checks %d, failures %d; worst touch (hit area) clearance %.1f px, worst text clearance %.1f px (radial), smallest target %d px, smallest text line %d px\n",
           tag, checks, failures, worst_touch, worst_text, smallest_target, smallest_line);
    return failures ? 1 : 0;
}
