/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test of the circular Spotify overlay: the real spotify_catalog.c widget tree on the pinned
 * LVGL 9.2.2, laid out and rendered headless at 360x360. PHYSICALLY CIRCULAR GLASS, NOT SQUARE.
 * Catalog replies are scripted through the cat_* seam; nothing connects to a socket, device or
 * account. Every assertion reads the built objects' actual coordinates, so a layout change in the
 * C source is what this test measures. Names are synthetic. Frames (PPM, glass-masked) go to ./frames,
 * touch centres to ./points-<font>.json. */
static _Bool back_right;   /* a flavor with mirrored gestures (Disco, Side = Left): Back starts at the right edge */
#define SPOTIFY_BACK_RIGHT() back_right
#include "spotify_catalog.c"
#include <errno.h>
#include <math.h>
#include <stdarg.h>
#include "lvgl/src/misc/lv_timer_private.h"
#include "lvgl/src/core/lv_obj_private.h"
#include <sys/stat.h>
#include <unistd.h>

/* ---------------- fixtures for the screen's few external calls ---------------- */
static int failures, checks; static bool check_quiet;   /* check_quiet: a probe expected to fail (radial_rule) prints nothing */
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; if(!check_quiet) { printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } } while(0)

static int font_size_setting = 1;   /* 0 Small, 1 Medium (default), 2 Large, as theme_font_size() */
/* theme.c sized_role(): the user's font-size setting steps these roles (copied: the test owns no theme.c) */
static theme_font_role_t sized(theme_font_role_t r) {
    static const signed char STEP[THEME_FONT_COUNT][2] = {
        [THEME_FONT_UI_14] = { THEME_FONT_UI_12, 0 }, [THEME_FONT_UI_16] = { THEME_FONT_UI_14, THEME_FONT_UI_18 },
        [THEME_FONT_UI_18] = { THEME_FONT_UI_16, THEME_FONT_UI_20 }, [THEME_FONT_UI_20] = { THEME_FONT_UI_18, 0 },
        [THEME_FONT_USER_16] = { THEME_FONT_USER_14, 0 }, [THEME_FONT_USER_18] = { THEME_FONT_USER_16, THEME_FONT_USER_20 },
        [THEME_FONT_USER_20] = { THEME_FONT_USER_18, 0 } };
    if(font_size_setting == 1) return r;
    int n = STEP[r][font_size_setting == 0 ? 0 : 1];
    return n ? (theme_font_role_t)n : r;
}
/* Default theme: UI_n is Montserrat n; USER_n is Montserrat n first in its fallback chain (theme.c/ui.c),
 * so line heights and widths of ASCII text are Montserrat's. */
LV_FONT_DECLARE(font_icons_20); LV_FONT_DECLARE(font_icons_28);   /* the real icon fonts (linked by the Makefile) */
const lv_font_t *theme_font(theme_font_role_t role) {
    if(role == THEME_FONT_ICON_20) return &font_icons_20;
    if(role == THEME_FONT_ICON_28) return &font_icons_28;
    switch(sized(role)) {
    case THEME_FONT_UI_12: return &lv_font_montserrat_12;
    case THEME_FONT_UI_14: case THEME_FONT_USER_14: return &lv_font_montserrat_14;
    case THEME_FONT_UI_16: case THEME_FONT_USER_16: return &lv_font_montserrat_16;
    case THEME_FONT_UI_18: case THEME_FONT_USER_18: return &lv_font_montserrat_18;
    case THEME_FONT_UI_20: case THEME_FONT_USER_20: return &lv_font_montserrat_20;
    case THEME_FONT_UI_24: return &lv_font_montserrat_24;
    case THEME_FONT_UI_28: return &lv_font_montserrat_28;
    default: return &lv_font_montserrat_16;
    }
}
/* ---- the global playback seams (main.c / home.c / quicksettings.c / screenmgr.c), recorded ---- */
#include "local_handoff.c"   /* the real retained-intent logic */
static struct { char title[129], artist[97]; bool playing; int calls; } home_np;
void home_set_now_playing(const char *t, const char *a, lv_color_t c, bool playing) {
    (void)c; snprintf(home_np.title, sizeof home_np.title, "%s", t ? t : ""); snprintf(home_np.artist, sizeof home_np.artist, "%s", a ? a : "");
    home_np.playing = playing; home_np.calls++;
}
static int home_art_clears, qs_refreshes, qs_playing = -1, resyncs, screens_shown, last_screen = -1;
static const lv_image_dsc_t *home_art; static int home_art_sets;   /* the stock card's cover: NULL is its note glyph */
void home_set_art_src(const void *src) { home_art = src; if(src) home_art_sets++; else home_art_clears++; }
static int stock_screen = -1;   /* the stock screen on the glass while Spotify's is hidden; SCR_HOME only in home_cover_flows */
int screen_current(void) { return stock_screen; }
void home_set_backdrop(const char *src) { (void)src; }
void quicksettings_refresh(int playing) { qs_refreshes++; qs_playing = playing; }
void spotify_catalog_visibility(bool value);
static bool screen_show_reveals;   /* when set, showing SCR_SPOTIFY runs the real visibility path like main.c does */
static int wifi_opens; void wifi_open(void) { wifi_opens++; }
void screen_show(int which) { screens_shown++; last_screen = which; if(screen_show_reveals && which == SCR_SPOTIFY) spotify_catalog_visibility(true); }
void ui_stock_now_playing_resync(void) { resyncs++; }
static bool local_playing, source_ok = true; static int local_pauses;
bool ui_local_audio_playing(void) { return local_playing; }
int ui_local_pause(void) { local_pauses++; return 0; }
bool ui_spotify_source_ok(void) { return source_ok; }
static lh_intent ran[8]; static int ran_count;
int ui_local_intent_run(const lh_intent *in) {
    if(ran_count < 8) { ran[ran_count] = *in; ran[ran_count].ids = NULL; } ran_count++;
    /* the entry point calls lh_gate again while running: it must go straight through */
    lh_intent again = *in; again.ids = NULL; int through = lh_gate(&again);
    return through;
}
int theme_font_size(void) { return font_size_setting; }
/* theme.c theme_font_base / ui.c ui_text_font: Montserrat; the fallback chain does not change ASCII metrics */
const lv_font_t *theme_font_base(int px) { return px >= 28 ? &lv_font_montserrat_28 : px >= 26 ? &lv_font_montserrat_26 : px >= 24 ? &lv_font_montserrat_24 : px >= 22 ? &lv_font_montserrat_22 : px >= 20 ? &lv_font_montserrat_20 : px >= 18 ? &lv_font_montserrat_18 : px >= 16 ? &lv_font_montserrat_16 : &lv_font_montserrat_14; }
const lv_font_t *ui_text_font(int px) { return theme_font_base(px > 20 ? 20 : px); }
#define KIT_DONE_FLAG LV_OBJ_FLAG_USER_4   /* theme_kit.c KIT_DONE */
void kit_keep(lv_obj_t *obj) { if(obj) lv_obj_add_flag(obj, KIT_DONE_FLAG); }
void theme_screen_solid(lv_obj_t *root) { if(root) lv_obj_set_style_bg_image_src(root, NULL, 0); }
/* the artwork worker seam (spotify_art.h): records submissions, answers with scripted results */
static spotify_art_job art_sent[64]; static int art_sent_count, art_cancels;
static spotify_art_result art_answer; static bool art_answer_ready;
bool spotify_art_submit(const spotify_art_job *job) { if(art_sent_count < 64) art_sent[art_sent_count] = *job; art_sent_count++; return true; }
void spotify_art_cancel(void) { art_cancels++; }
bool spotify_art_take(spotify_art_result *out) { if(!art_answer_ready) return false; *out = art_answer; art_answer_ready = false; return true; }
static int art_frees;
void spotify_art_free(uint8_t *pixels) { if(pixels) art_frees++; free(pixels); }
lv_color_t theme_color(theme_color_role_t role) { (void)role; return lv_color_hex(0x808080); }
lv_color_t theme_color_from_rgb(uint32_t rgb) { return lv_color_hex(rgb & 0xFFFFFFu); }   /* theme.c, verbatim */
static struct { const char *name; lv_obj_t *obj; } actions[512];
static int action_count;
/* A deleted object leaves the registry: glibc hands its address straight to the next lv_obj_create (a 3 px probe once
 * inherited a deleted launcher tile's name and failed the >= 36 px rule), so a stale entry would audit the wrong object. */
static void action_forget(lv_event_t *e) {
    lv_obj_t *obj = lv_event_get_current_target(e); int kept = 0;
    for(int i = 0; i < action_count; i++) if(actions[i].obj != obj) actions[kept++] = actions[i];
    action_count = kept;
}
void ui_on(lv_obj_t *obj, lv_event_cb_t cb, lv_event_code_t code, void *data, const char *action, ui_tier_t tier) {
    (void)tier;
    CHECK(action_count < 512, "action registry full: %s would go unaudited", action);
    if(action_count < 512) {
        bool known = false;
        for(int i = 0; i < action_count; i++) known |= actions[i].obj == obj;
        if(!known) lv_obj_add_event_cb(obj, action_forget, LV_EVENT_DELETE, NULL);
        actions[action_count].name = action; actions[action_count].obj = obj; action_count++;
    }
    lv_obj_add_event_cb(obj, cb, code, data);
}
static const char *action_of(const lv_obj_t *obj) {
    for(int i = 0; i < action_count; i++) if(actions[i].obj == obj) return actions[i].name;
    return NULL;
}
static int toasts; static char last_toast[96];
void ui_toast(const char *msg) { toasts++; snprintf(last_toast, sizeof last_toast, "%s", msg); }
static int (*toast_route)(const char *msg);   /* toast.c's route: the scenes that show a toast call it themselves */
void ui_toast_route(int (*show)(const char *msg)) { toast_route = show; }
static int source_cancels;
void modes_spotify_source_cancel(void) { source_cancels++; }   /* modes.c is not linked here */
static int screen_backs;
void kbinput_open(const char *title, const char *initial, kbinput_done_cb_t cb) {   /* the stock keyboard: Spotify never opens it */
    (void)title; (void)initial; (void)cb; CHECK(false, "the stock kbinput keyboard was opened");
}
void screen_back(void) { screen_backs++; }
static uint64_t fake_now = 1000000;
static char fake_instance[33] = "0123456789abcdef0123456789abcdef"; static bool fake_art, fake_queue_cap, fake_v8, fake_filter, fake_recovery_retry, fake_auth_recovery; static unsigned fake_page;
static cat_queue fake_queue;   /* the scripted queue_status view (instance filled from the pinned native unless set) */
/* v8.8: a native that lists the diagnostics; fake_uptime > 0: its detail INFO reports this process uptime */
static bool fake_detail; static uint64_t fake_uptime;
uint64_t sp_now_ms(void) { return fake_now; }

/* ---------------- the cat_* seam: records commands, replies with scripted state ---------------- */
#define SENT_MAX 4096
static cat_command sent[SENT_MAX]; static unsigned sent_index[SENT_MAX]; static uint32_t sent_offset[SENT_MAX]; static uint64_t sent_generation[SENT_MAX];
static int sent_count;
static struct { bool pending; int result; bool ok, accepted; char error[48]; cat_state state; } reply;
void cat_init(cat_client *c) { memset(c, 0, sizeof *c); c->fd = -1; }
void cat_cancel(cat_client *c) { c->fd = -1; }
void cat_clear_pairing(cat_client *c) { memset(&c->pairing, 0, sizeof c->pairing); }
bool cat_busy(const cat_client *c) { return c->fd >= 0; }
static int record(cat_client *c, cat_command command, uint32_t offset, uint64_t generation, unsigned index) {
    if(sent_count < SENT_MAX) { sent[sent_count] = command; sent_offset[sent_count] = offset; sent_generation[sent_count] = generation; sent_index[sent_count] = index; sent_count++; }
    c->command = command; c->fd = 7; c->request_started = fake_now; return 0;
}
static char sent_query[128];   /* the text of the last CAT_SEARCH */
int cat_begin(cat_client *c, const char *path, cat_command command, const char *query, uint32_t offset, uint64_t generation, unsigned index, uint64_t now) {
    (void)path; (void)now; if(command == CAT_SEARCH) snprintf(sent_query, sizeof sent_query, "%s", query ? query : "");
    return record(c, command, offset, generation, index);
}
int cat_begin_playback(cat_client *c, const char *path, cat_command command, const char *instance, uint64_t generation, uint64_t now) {
    (void)path; (void)instance; (void)now; return record(c, command, 0, generation, 0);
}
int cat_begin_authorization(cat_client *c, const char *path, cat_command command, const char *instance, uint64_t id, uint64_t now) {
    (void)path; (void)instance; (void)id; (void)now; return record(c, command, 0, 0, 0);
}
int cat_begin_library(cat_client *c, const char *path, cat_command command, const char *instance, uint64_t generation, unsigned index, uint64_t now) {
    (void)path; (void)instance; (void)now; return record(c, command, 0, generation, index);
}
int cat_begin_queue(cat_client *c, const char *path, cat_command command, const char *instance, uint64_t generation, uint64_t now) {
    (void)path; (void)instance; (void)now; return record(c, command, 0, generation, 0);
}
/* v8.3: seek records its target in sent_offset; lyrics its line offset */
int cat_begin_seek(cat_client *c, const char *path, const char *instance, uint64_t generation, uint64_t position_ms, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->seek_capable ? record(c, CAT_SEEK, (uint32_t)position_ms, generation, 0) : -1;
}
int cat_begin_lyrics(cat_client *c, const char *path, const char *instance, uint64_t generation, uint32_t offset, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->lyrics_capable ? record(c, CAT_LYRICS, offset, generation, 0) : -1;
}
/* v8.2: the real container rule (catalog_ipc.c) and a recorded categorized search */
bool cat_library_is_container(const cat_library *l) {
    static const char *const views[] = { "playlists", "albums", "search", "artists", "artist", "recent" };
    if(!l->present) return false;
    if(!strcmp(l->view, "filter")) return strcmp(l->filter_root, "liked") != 0;   /* v8.5: liked matches are tracks */
    for(unsigned i = 0; i < 6; i++) if(!strcmp(l->view, views[i])) return true;
    return false;
}

/* v8.5 library_filter: the root in sent_filter_root, the query in sent_query (catalog_ipc.c checks the capability too) */
static char sent_filter_root[16];
int cat_begin_library_filter(cat_client *c, const char *path, const char *instance, uint64_t generation, const char *root, const char *query, uint64_t now) {
    (void)path; (void)instance; (void)now; if(!c->filter_capable || !root || !query || !query[0]) return -1;
    snprintf(sent_query, sizeof sent_query, "%s", query); snprintf(sent_filter_root, sizeof sent_filter_root, "%s", root);
    return record(c, CAT_LIBRARY_FILTER, 0, generation, 0);
}
int cat_begin_search_categories(cat_client *c, const char *path, const char *instance, uint64_t generation, const char *query, uint64_t now) {
    (void)path; (void)instance; (void)now; snprintf(sent_query, sizeof sent_query, "%s", query ? query : "");
    return c->search_categories_capable ? record(c, CAT_SEARCH_CATEGORIES, 0, generation, 0) : -1;
}
/* v8 settings: the asked value is recorded in sent_index (shuffle on = 1, repeat = cat_repeat, saved = 1) */
int cat_begin_save(cat_client *c, const char *path, const char *instance, uint64_t generation, bool saved, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->save_capable ? record(c, CAT_SAVE, 0, generation, saved) : -1;
}
int cat_begin_shuffle(cat_client *c, const char *path, const char *instance, uint64_t generation, bool on, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->shuffle_capable ? record(c, CAT_SHUFFLE, 0, generation, on) : -1;
}
int cat_begin_repeat(cat_client *c, const char *path, const char *instance, uint64_t generation, cat_repeat mode, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->repeat_capable ? record(c, CAT_REPEAT, 0, generation, (unsigned)mode) : -1;
}
/* boot recovery: refused unless advertised, like catalog_ipc.c */
int cat_begin_recovery_retry(cat_client *c, const char *path, const char *instance, uint64_t now) {
    (void)path; (void)instance; (void)now; return c->recovery_retry_capable ? record(c, CAT_RECOVERY_RETRY, 0, 0, 0) : -1;
}
int cat_step(cat_client *c, uint64_t now) {
    (void)now;
    if(!reply.pending) return 0;
    reply.pending = false; c->fd = -1;
    if(reply.result > 0) {
        c->ok = reply.ok; c->accepted = reply.accepted; snprintf(c->error, sizeof c->error, "%s", reply.error);
        if(c->command == CAT_INFO) { c->native_pinned = true; c->art_capable = fake_art; c->queue_capable = fake_queue_cap; c->page_size = fake_page ? fake_page : 5; c->position_capable = c->shuffle_capable = c->repeat_capable = c->save_capable = c->search_categories_capable = c->recent_capable = c->seek_capable = c->lyrics_capable = fake_v8; c->filter_capable = fake_filter; c->recovery_retry_capable = fake_recovery_retry; c->auth_recovery_capable = fake_auth_recovery; memset(&c->queue, 0, sizeof c->queue);
            c->status_detail_capable = c->recovery_reason_capable = c->reconnecting_reason_capable = c->playback_failure_capable = c->process_uptime_capable = fake_detail;
            c->has_uptime = fake_detail && fake_uptime; c->uptime_ms = fake_uptime; snprintf(c->native_instance, sizeof c->native_instance, "%s", fake_instance); }
        else if(c->command == CAT_QUEUE_STATUS) {   /* catalog_ipc.c queue_reply: the view only, never the catalog state */
            if(reply.ok) { c->queue = fake_queue; c->queue.present = true; if(!c->queue.instance[0]) snprintf(c->queue.instance, sizeof c->queue.instance, "%s", c->native_instance); }
        }
        else if(c->command == CAT_PAIRING) {
            memset(&c->pairing, 0, sizeof c->pairing); c->pairing.valid = true; c->pairing.authorization_id = c->state.authorization.id;
            snprintf(c->pairing.instance, sizeof c->pairing.instance, "%s", c->native_instance);
            snprintf(c->pairing.user_code, sizeof c->pairing.user_code, "SYNTH-CODE"); c->pairing.remaining_ms = 200000;
        } else c->state = reply.state;
    } else if(reply.result < 0) { snprintf(c->error, sizeof c->error, "%s", reply.error); c->native_pinned = c->art_capable = c->queue_capable = c->recovery_retry_capable = c->auth_recovery_capable = false;
        c->status_detail_capable = c->recovery_reason_capable = c->reconnecting_reason_capable = c->playback_failure_capable = c->process_uptime_capable = c->has_uptime = false;
        memset(&c->queue, 0, sizeof c->queue); }   /* catalog_ipc.c fail() */
    return reply.result;
}
int cat_parse(cat_client *c, const char *json, size_t length) { (void)c; (void)json; (void)length; return -1; }

/* ---------------- state builders (shape follows native enrollment.rs replies) ---------------- */
static cat_state base_state(void) {
    cat_state s; memset(&s, 0, sizeof s);
    snprintf(s.phase, sizeof s.phase, "signed_in"); s.grant_present = true; s.generation = 10;
    snprintf(s.authorization.phase, sizeof s.authorization.phase, "complete"); snprintf(s.authorization.step, sizeof s.authorization.step, "playback");
    snprintf(s.playback.phase, sizeof s.playback.phase, "idle"); s.playback.generation = 3;
    return s;
}
static void fill_tracks(cat_state *s, unsigned count, uint32_t offset, const char *prefix) {
    s->count = count;
    for(unsigned i = 0; i < count; i++) {
        snprintf(s->tracks[i].uri, sizeof s->tracks[i].uri, "spotify:track:%022u", offset + i);
        snprintf(s->tracks[i].title, sizeof s->tracks[i].title, "%s Track %u With A Long Title", prefix, offset + i + 1);
        snprintf(s->tracks[i].artist, sizeof s->tracks[i].artist, "Fixture Artist %u", offset + i + 1);
    }
}
static void with_tracks(cat_state *s, unsigned count, uint32_t offset, bool has_more, const char *query) {
    snprintf(s->phase, sizeof s->phase, "ready"); s->offset = offset; s->has_more = has_more; s->busy = false; s->error[0] = 0;
    s->paging_qualified = true; snprintf(s->query, sizeof s->query, "%s", query ? query : ""); memset(&s->library, 0, sizeof s->library);
    s->generation++; fill_tracks(s, count, offset, "Synthetic");
}
/* a committed library window: enrollment.rs Ok(Job::Library) */
static void with_library(cat_state *s, const char *view, const char *title, unsigned rows, uint32_t offset, bool has_more, bool back) {
    snprintf(s->phase, sizeof s->phase, "ready"); s->busy = false; s->error[0] = 0; s->query[0] = 0; s->paging_qualified = false;
    s->generation++; s->offset = offset; s->has_more = has_more; s->count = 0;
    cat_library *l = &s->library; memset(l, 0, sizeof *l); l->present = true;
    snprintf(l->view, sizeof l->view, "%s", view); snprintf(l->title, sizeof l->title, "%s", title);
    l->can_previous = offset > 0; l->can_back = back; l->scanning = !rows && has_more;
    bool albums = !strcmp(view, "albums");
    if(albums || !strcmp(view, "playlists")) {
        l->entry_count = rows;
        for(unsigned i = 0; i < rows; i++) {
            snprintf(l->entries[i].title, sizeof l->entries[i].title, albums ? "Synthetic Album %u With A Long Name" : "Fixture Playlist %u", offset + i + 1);
            snprintf(l->entries[i].artist, sizeof l->entries[i].artist, albums ? "Fixture Band %u" : "%.0u", albums ? offset + i + 1 : 0);
            snprintf(l->entries[i].kind, sizeof l->entries[i].kind, albums ? "album" : "playlist");
        }
    } else fill_tracks(s, rows, offset, !strcmp(view, "album") ? "Album" : "List");
}
/* admission of a library action: generation +1, library_loading, the last window kept */
static cat_state admitted(const cat_state *from) {
    cat_state s = *from; snprintf(s.phase, sizeof s.phase, "library_loading"); s.busy = true; s.error[0] = 0;
    s.paging_qualified = false; s.generation++; return s;
}
static cat_state library_failed(const cat_state *loading, const char *error) {
    cat_state s = *loading; snprintf(s.phase, sizeof s.phase, "error"); s.busy = false; snprintf(s.error, sizeof s.error, "%s", error); return s;
}
static void playback(cat_state *s, const char *phase, uint64_t generation, bool sink) {
    snprintf(s->playback.phase, sizeof s->playback.phase, "%s", phase); s->playback.generation = generation; s->playback.sink_running = sink;
    s->playback.control_pending = false; s->playback.load_pending = false; s->playback.failed = false;
}
/* one poll/command round trip through the screen's own tick() */
static void respond(int result, bool ok, bool accepted, const char *error, const cat_state *state) {
    reply.pending = true; reply.result = result; reply.ok = ok; reply.accepted = accepted;
    snprintf(reply.error, sizeof reply.error, "%s", error ? error : ""); if(state) reply.state = *state;
    tick(NULL);
}
/* time to the next poll: at least the given gap (the fixtures' 500 ms / 1 s rhythm), longer where the screen polls slowly
 * (hidden, panel off, signed out: 5 s) */
static uint32_t poll_interval(void);
static uint64_t poll_gap(uint64_t at_least) { uint64_t i = poll_interval() + 100; return i > at_least ? i : at_least; }
static void status(const cat_state *s) {   /* the next poll, answered */
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, s);
}
static int count_sent(cat_command command, int from) { int n = 0; for(int i = from; i < sent_count; i++) if(sent[i] == command) n++; return n; }

/* ---------------- display ---------------- */
static uint8_t frame[360 * 360 * 4];
static void flush(lv_display_t *d, const lv_area_t *a, uint8_t *px) { (void)a; (void)px; lv_display_flush_ready(d); }
static uint32_t tick_ms(void) { return (uint32_t)fake_now; }
static lv_obj_t *screen;

/* ---------------- the glass ---------------- */
/* Signed RADIAL clearance of a pixel rect [x1,x2]x[y1,y2] from the glass: 180 minus the distance from the centre
 * (180,180) to its farthest point. Pixel edges: the rect covers x1..x2+1, y1..y2+1, and the farthest point of a rect is
 * one of those outer corners. Clearance >= c is the rect lying inside the inset circle of radius 180 - c (172 for
 * touch, 174 for text). The old measure (the horizontal gap to the chord at the top and bottom rows) overstated every
 * corner: Back at 84,34 44x44 read 9.3 px, but its outer corner (84,34) is hypot(96,146) = 174.7 from the centre, 5.3 px
 * inside the glass. */
static double clearance(const lv_area_t *a) {
    double dx = fmax(fabs(a->x1 - 180.0), fabs(a->x2 + 1.0 - 180.0));
    double dy = fmax(fabs(a->y1 - 180.0), fabs(a->y2 + 1.0 - 180.0));
    return 180.0 - hypot(dx, dy);
}
static bool shown(lv_obj_t *o) {
    for(; o; o = lv_obj_get_parent(o)) if(lv_obj_has_flag(o, LV_OBJ_FLAG_HIDDEN)) return false;
    return true;
}
/* the part of o that can be seen or touched: its area clipped by every ancestor */
static bool clip(lv_area_t *a, const lv_area_t *b) {
    a->x1 = LV_MAX(a->x1, b->x1); a->y1 = LV_MAX(a->y1, b->y1); a->x2 = LV_MIN(a->x2, b->x2); a->y2 = LV_MIN(a->y2, b->y2);
    return a->x1 <= a->x2 && a->y1 <= a->y2;
}
static bool visible_area(lv_obj_t *o, lv_area_t *out) {
    lv_obj_get_coords(o, out);
    for(lv_obj_t *p = lv_obj_get_parent(o); p; p = lv_obj_get_parent(p)) {
        lv_area_t pa; lv_obj_get_coords(p, &pa);
        if(!clip(out, &pa)) return false;
    }
    return true;
}
/* the part of o a finger can reach: its click area (coords grown by any ext_click_area) clipped by every ancestor's
 * coords, as lv_indev_search_obj() only descends into a parent the point lies on (an OVERFLOW_VISIBLE parent does not
 * clip, which can only make the measured area larger). The 8 px rule is enforced on this hit area, not only the drawn
 * rect: an ext_click_area margin that reaches toward the rim counts. */
static bool touch_area(lv_obj_t *o, lv_area_t *out) {
    lv_obj_get_click_area(o, out);
    for(lv_obj_t *p = lv_obj_get_parent(o); p; p = lv_obj_get_parent(p)) {
        if(lv_obj_has_flag(p, LV_OBJ_FLAG_OVERFLOW_VISIBLE)) continue;
        lv_area_t pa; lv_obj_get_coords(p, &pa);
        if(!clip(out, &pa)) return false;
    }
    return true;
}
static double worst_touch = 1e9, worst_text = 1e9; static int smallest_target = 1000, smallest_key = 1000;
static bool under_sheet(lv_obj_t *o) {
    if(sheet == SHEET_NONE) return false;
    for(; o; o = lv_obj_get_parent(o)) if(o == sheet_panel) return false;
    return true;
}
static void audit(const char *scene, lv_obj_t *o) {
    if(!shown(o)) return;
    lv_area_t a;
    const char *act = action_of(o);
    if(act && touch_area(o, &a)) {
        double c = clearance(&a);
        if(c < worst_touch) worst_touch = c;
        CHECK(c >= 8.0, "%s: touch target %s at %d,%d..%d,%d clears the glass by %.1f px (< 8)", scene, act, a.x1, a.y1, a.x2, a.y2, c);
        lv_area_t full; lv_obj_get_coords(o, &full);
        int w = lv_area_get_width(&full), h = lv_area_get_height(&full), m = w < h ? w : h;
        if(!strcmp(act, "spotify.keyboard.key")) {
            /* A letter/digit key: 10 x 36 px cannot fit 8 px inside the glass (the widest 40 px band leaves 341 px), so
             * a character key is a 40 px tall cell of its row's pitch, >= 34 wide, tiled with no gap between cells
             * (keyboard_flows checks the tiling) and a >= 30 px visible keycap inside its border. */
            int cap = w - 2 * lv_obj_get_style_border_width(o, 0);
            if(w < smallest_key) smallest_key = w;
            CHECK(w >= 34 && h >= 40 && cap >= 30, "%s: key %s is %dx%d, keycap %d (< 34x40, 30)", scene, act, w, h, cap);
        } else {
            if(m < smallest_target) smallest_target = m;
            CHECK(m >= 36, "%s: touch target %s is %dx%d (< 36 px)", scene, act, w, h);
        }
        CHECK(!lv_obj_has_state(o, LV_STATE_DISABLED) || lv_obj_get_style_opa(o, LV_STATE_DISABLED) < LV_OPA_COVER,
              "%s: %s disabled without a visible disabled style", scene, act);
    }
    if(lv_obj_check_type(o, &lv_label_class) && lv_label_get_text(o)[0] && visible_area(o, &a) && !under_sheet(o)) {
        double c = clearance(&a);
        if(c < worst_text) worst_text = c;
        CHECK(c >= 6.0, "%s: text \"%.24s\" at %d,%d..%d,%d clears the glass by %.1f px (< 6)", scene, lv_label_get_text(o), a.x1, a.y1, a.x2, a.y2, c);
        const lv_font_t *f = lv_obj_get_style_text_font(o, 0);
        CHECK(f != &lv_font_montserrat_12 && f != &lv_font_montserrat_10 && f->line_height >= lv_font_montserrat_14.line_height,
              "%s: text \"%.24s\" below 14 px", scene, lv_label_get_text(o));
    }
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) audit(scene, lv_obj_get_child(o, i));
}
/* Progress is shown only from native's own numbers: the one ring and time label on Now Playing, visible only while the
 * queue view carries a duration for the current playback generation. No other progress widget or clock-like text. */
static void no_fake_progress(const char *scene, lv_obj_t *o) {
    bool progress = lv_obj_check_type(o, &lv_arc_class) || lv_obj_check_type(o, &lv_bar_class) || lv_obj_check_type(o, &lv_slider_class);
    CHECK(!progress || o == now_ring, "%s: a progress-style widget exists", scene);
    if(o == now_ring || o == now_time) {
        uint64_t at, length;
        /* between two songs the ring stays where the last one left it, untouchable, with no time (render_progress) */
        CHECK(!shown(o) || progress_numbers(&at, &length) || (o == now_ring && ring_frozen && !lv_obj_has_flag(o, LV_OBJ_FLAG_CLICKABLE) && !shown(now_time)),
              "%s: progress shown without a native duration", scene);
    }
    if(lv_obj_check_type(o, &lv_label_class) && shown(o) && o != auth_time && o != now_time) {
        const char *t = lv_label_get_text(o);
        for(const char *p = t; *p; p++) CHECK(!(p[0] >= '0' && p[0] <= '9' && p[1] == ':' && p[2] >= '0' && p[2] <= '5'), "%s: clock-like text \"%s\"", scene, t);
    }
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) no_fake_progress(scene, lv_obj_get_child(o, i));
}
/* The frames and points files are what this program is run for: one that cannot be written whole ends the run at once,
 * naming it, instead of a PASS with missing or cut files. Short files sit in stdio's buffer until fclose, so that is
 * checked too. */
typedef struct { FILE *f; const char *path; } output;   /* path: the caller's, kept while the file is open */
static void output_failed(const output *out, const char *step) {
    int why = errno; char cwd[1024];
    printf("FAIL: cannot %s %s: %s (working directory %s)\n", step, out->path, strerror(why), getcwd(cwd, sizeof cwd) ? cwd : "unknown");
    exit(1);
}
static output output_open(const char *path) {
    output out = { fopen(path, "wb"), path }; if(!out.f) output_failed(&out, "open");
    return out;
}
static void output_write(output *out, const void *data, size_t size) { if(fwrite(data, 1, size, out->f) != size) output_failed(out, "write"); }
static void output_print(output *out, const char *format, ...) {
    va_list args; va_start(args, format); int n = vfprintf(out->f, format, args); va_end(args);
    if(n < 0) output_failed(out, "write");
}
static void output_close(output *out) { bool bad = ferror(out->f); if(fclose(out->f) || bad) output_failed(out, "finish writing"); }
static void write_frame(const char *scene) {
    lv_obj_invalidate(screen); lv_refr_now(NULL);
    lv_display_t *d = lv_display_get_default();
    lv_draw_buf_t *b = lv_display_get_buf_active(d);
    memcpy(frame, b->data, sizeof frame);
    char path[160]; snprintf(path, sizeof path, "frames/%d-%s.ppm", font_size_setting, scene);
    output out = output_open(path);
    output_print(&out, "P6\n360 360\n255\n");
    static unsigned char pixels[360 * 360 * 3]; unsigned char *rgb = pixels;   /* one write a frame, off the stack */
    for(int y = 0; y < 360; y++) for(int x = 0; x < 360; x++, rgb += 3) {
        const uint8_t *p = frame + (y * 360 + x) * 4; double dx = x + .5 - 180, dy = y + .5 - 180;
        bool glass = dx * dx + dy * dy <= 180.0 * 180.0;
        rgb[0] = glass ? p[2] : 40; rgb[1] = glass ? p[1] : 16; rgb[2] = glass ? p[0] : 16;
    }
    output_write(&out, pixels, sizeof pixels);
    output_close(&out);
}
static int scenes;
static void scene(const char *name) {
    render(); lv_obj_update_layout(screen);
    audit(name, screen); no_fake_progress(name, screen); write_frame(name); scenes++;
    CHECK(!shown(lyrics_button) || shown(like_button), "%s: the lyrics button has the heart opposite it (#45)", name);
}
/* the Riffnook mark as the last frame shows it: the ivory orbit, the burnt-orange record right and below it, the hole
 * and the ground black. Points are in the artwork's own 64 x 64 box */
static void mark_drawn(const char *where, lv_obj_t *mark, int size) {
    static const struct { double x, y; uint32_t rgb; const char *part; } at[] = {
        { 14, 32, 0xF2EEE6, "orbit, left" }, { 32, 14, 0xF2EEE6, "orbit, top" }, { 37, 40, 0xBB4926, "record, upper left" }, { 54, 50, 0xBB4926, "record, right" },
        { 46, 46, 0x000000, "spindle hole" }, { 62, 2, 0x000000, "ground" } };
    lv_area_t a; lv_obj_get_coords(mark, &a);
    CHECK(shown(mark) && lv_area_get_width(&a) == size && lv_area_get_height(&a) == size, "%s: the mark is %d px", where, size);
    for(unsigned i = 0; i < sizeof at / sizeof *at; i++) {
        const uint8_t *p = frame + ((a.y1 + (int)(at[i].y * size / 64)) * 360 + a.x1 + (int)(at[i].x * size / 64)) * 4;
        int dr = p[2] - (int)(at[i].rgb >> 16), dg = p[1] - (int)(at[i].rgb >> 8 & 0xFF), db = p[0] - (int)(at[i].rgb & 0xFF);
        CHECK(abs(dr) <= 24 && abs(dg) <= 24 && abs(db) <= 24, "%s mark, %s: %02X%02X%02X, not %06X", where, at[i].part, p[2], p[1], p[0], (unsigned)at[i].rgb);
    }
}
static void press(lv_obj_t *o) { lv_obj_send_event(o, LV_EVENT_PRESSED, NULL); }
static void release(lv_obj_t *o) { lv_obj_send_event(o, LV_EVENT_RELEASED, NULL); lv_obj_send_event(o, LV_EVENT_SHORT_CLICKED, NULL); lv_obj_send_event(o, LV_EVENT_CLICKED, NULL); }
static void click(lv_obj_t *o) {
    CHECK(shown(o) && !lv_obj_has_state(o, LV_STATE_DISABLED), "click on a hidden or disabled %s", action_of(o) ? action_of(o) : "object");
    press(o); release(o);
}
static bool fully_visible(lv_obj_t *o) {
    lv_area_t a, v; lv_obj_get_coords(o, &a);
    return visible_area(o, &v) && v.x1 == a.x1 && v.y1 == a.y1 && v.x2 == a.x2 && v.y2 == a.y2;
}
static int rows_fully_visible(void) { int n = 0; for(unsigned i = 0; i < 5; i++) if(shown(rows[i]) && fully_visible(rows[i])) n++; return n; }
/* the exact text the screen set (a dotted label's own buffer holds the truncation) */
static const char *text(lv_obj_t *label) { const char *t = lv_obj_get_user_data(label); return t ? t : lv_label_get_text(label); }
static void point(output *f, const char *name, lv_obj_t *o, bool *first) {
    render(); lv_obj_update_layout(screen);
    lv_area_t a; if(!shown(o) || !visible_area(o, &a)) { printf("note: %s not on screen for points\n", name); return; }
    output_print(f, "%s\n \"%s\":[%d,%d]", *first ? "" : ",", name, (a.x1 + a.x2) / 2, (a.y1 + a.y2) / 2); *first = false;
}

/* ---------------- flows ---------------- */
static cat_state liked;   /* the shared Liked page-1 window */
static void open_liked(void) {
    view = VIEW_HOME; render(); click(home_liked); respond(1, true, true, NULL, &liked); status(&liked);
}
static void sign_in_flows(void) {
    spotify_catalog_visibility(true);
    CHECK(sent_count == 1 && sent[0] == CAT_INFO, "first request is INFO");
    scene("A1-connecting");
    CHECK(shown(auth_panel) && !strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !strcmp(text(auth_hint), "One moment...") && !shown(home)
          && !shown(trouble_primary) && !shown(trouble_code), "explicit connecting state: calm, no code, no false alarm");
    respond(-1, false, false, "catalog_unavailable", NULL);      /* no native yet */
    scene("A5-not-responding");
    CHECK(!strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !shown(trouble_code), "a first miss is not a failure yet (%s)", text(auth_title));
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "retries INFO on its own");
    respond(1, true, false, NULL, NULL);
    CHECK(sent[sent_count - 1] == CAT_STATUS, "status after INFO");

    cat_state out = base_state(); out.grant_present = false; snprintf(out.phase, sizeof out.phase, "signed_out");
    snprintf(out.authorization.phase, sizeof out.authorization.phase, "idle");
    respond(1, true, false, NULL, &out);
    scene("A2-signed-out");
    sp_test_wifi = false; render(); scene("A9-no-wifi");
    CHECK(!strcmp(text(auth_title), "Connect DISC to Wi-Fi") && shown(wifi_button) && !shown(sign_in), "no Wi-Fi: say so, offer Wi-Fi settings, not Sign in");
    int wo = wifi_opens; click(wifi_button); CHECK(wifi_opens == wo + 1, "the button opens Wi-Fi settings");
    sp_test_wifi = true; render();
    CHECK(shown(sign_in) && !shown(list) && !shown(pill) && !shown(home) && shown(back_button), "sign-in alone when signed out");
    CHECK(!spotify_catalog_back(), "Back leaves the screen from sign-in");
    int before = sent_count; click(sign_in); CHECK(sent[before] == CAT_AUTHORIZE, "Sign in authorizes");
    cat_state pair = out; snprintf(pair.phase, sizeof pair.phase, "awaiting_user"); snprintf(pair.authorization.phase, sizeof pair.authorization.phase, "awaiting_user");
    pair.authorization.id = 5; pair.authorization.cancelable = true; pair.authorization.remaining_ms = 200000;
    snprintf(pair.authorization.phone_url, sizeof pair.authorization.phone_url, "https://www.spotify.com/pair");
    respond(1, true, true, NULL, &pair);
    CHECK(sent[sent_count - 1] == CAT_PAIRING, "pairing fetched once awaiting");
    respond(1, true, false, NULL, NULL);
    scene("A3-pair-code");
    CHECK(shown(auth_code_box) && !strcmp(text(auth_code), "SYNTH-CODE") && shown(cancel_auth) && !shown(sign_in), "pair code with Cancel");
    CHECK(!strcmp(text(auth_hint), "spotify.com/pair") && !shown(header_logo), "the pairing address is shown as typed, one logo");
    before = sent_count; click(cancel_auth); CHECK(sent[before] == CAT_CANCEL_AUTH && !shown_code[0], "Cancel clears the code");
    respond(1, true, true, NULL, &out);

    cat_state rec = out; snprintf(rec.phase, sizeof rec.phase, "recovering"); playback(&rec, "playing", 4, true);
    status(&rec);
    scene("A8-recovering");
    CHECK(shown(recovery_stop) && shown(recovery_signout), "recovery keeps Stop and Sign out");
    before = sent_count; click(recovery_signout);
    CHECK(sheet == SHEET_CONFIRM && sent_count == before, "recovery Sign out asks first");
    scene("C3-recovering-confirm");
    spotify_catalog_back(); CHECK(sheet == SHEET_NONE, "Back dismisses the confirmation");
}
/* The radial rule on the real Home scene (#60). Back at 84,34 44x44 passed the earlier measure, the horizontal gap to the
 * chord at its top row (9.3 px), yet its outer corner is hypot(96,146) = 174.7 from the centre: 5.3 px inside the glass,
 * and its 4 px ext_click_area extended about 0.3 px past the rim. The scene audit must fail exactly that target there (as built
 * before, with the extension), and pass the shipped Back, whose whole hit area lies inside the 172 px touch circle. */
static void radial_rule(const char *name) {
    double wt = worst_touch, wx = worst_text; int st = smallest_target, f0 = failures, c0 = checks;
    int32_t ext = back_button->spec_attr ? back_button->spec_attr->ext_click_pad : 0;
    lv_area_t a = { 84, 34, 84 + 43, 34 + 43 };
    double half = sqrt(180.0 * 180.0 - 146.0 * 146.0), chord = a.x1 - (180.0 - half);   /* the superseded measure */
    check_quiet = true;
    lv_obj_set_pos(back_button, 84, 34); lv_obj_set_ext_click_area(back_button, 4); lv_obj_update_layout(screen); audit(name, screen);
    int old_failed = failures - f0; failures = f0;
    lv_obj_set_pos(back_button, BACK_X, BACK_Y); lv_obj_update_layout(screen); audit(name, screen);
    int extension_failed = failures - f0; failures = f0;
    lv_area_t drawn, extended; bool areas = visible_area(back_button, &drawn) && touch_area(back_button, &extended);
    lv_obj_set_pos(back_button, BACK_X, BACK_Y); lv_obj_set_ext_click_area(back_button, ext); lv_obj_update_layout(screen); audit(name, screen);
    int new_failed = failures - f0; failures = f0; checks = c0; check_quiet = false;
    worst_touch = wt; worst_text = wx; smallest_target = st;
    lv_area_t b; CHECK(touch_area(back_button, &b), "%s: Back reachable", name);
    CHECK(chord >= 8.0 && clearance(&a) < 8.0 && fabs(clearance(&a) - 5.265) < 0.01 && old_failed == 1,
          "%s: Back at 84,34 (chord %.1f px, radial %.2f px) fails the scene audit once (%d)", name, chord, clearance(&a), old_failed);
    CHECK(areas && clearance(&drawn) >= 8.0 && clearance(&extended) < 8.0 && extension_failed == 1,
          "%s: safe drawn Back with unsafe 4 px extension fails the audit once (%d)", name, extension_failed);
    CHECK(new_failed == 0 && clearance(&b) >= 8.0 && hypot(fmax(180.0 - b.x1, b.x2 + 1.0 - 180.0), 180.0 - b.y1) <= 172.0,
          "%s: Back's hit area %d,%d..%d,%d is inside the 172 px touch circle (%.2f px, %d failures)", name, b.x1, b.y1, b.x2, b.y2, clearance(&b), new_failed);
}
static void home_flows(void) {
    cat_state s = base_state();
    status(&s);
    scene("H1-home-idle");
    radial_rule("H1-home-idle");
    CHECK(view == VIEW_HOME && shown(home_search) && shown(home_liked) && shown(home_albums) && shown(home_playlists) && shown(home_settings), "Home controls");
    CHECK(shown(home_idle) && !shown(home_card) && !shown(card_toggle) && !shown(pill) && !strcmp(text(idle_title), "Nothing playing"), "idle slot, no pill");
    CHECK(shown(back_button) && shown(header_logo), "own header");
    mark_drawn("Home header", header_logo, 24);
    CHECK(spotify_scroller() == NULL, "Home has no scroller (fits without scrolling)");
    int before = sent_count; click(home_settings);
    CHECK(view == VIEW_SETTINGS && sent_count == before && shown(title_back) && !strcmp(text(title_label), "Settings") && !shown(back_button)
          && !shown(header_logo) && shown(art_square) && shown(art_circle) && shown(settings_account), "Settings: a page of its own, sends nothing");
    scene("G1-settings");
    click(settings_account);
    CHECK(sheet == SHEET_ACCOUNT && sent_count == before, "the account entry opens the sheet, sends nothing");
    scene("C1-account");
    { lv_area_t a, c, page; lv_obj_get_coords(account_signout, &a); lv_obj_get_coords(account_close, &c); lv_obj_get_coords(sheet_account, &page);
      CHECK(lv_area_get_width(&page) == 360 && lv_area_get_height(&page) == 360 && lv_obj_get_style_bg_opa(sheet_account, 0) == LV_OPA_TRANSP
            && (a.x1 + c.x2 + 1) / 2 == 180 && a.y1 == c.y1, "the account sheet is the whole glass, no card, its answers centred"); }
    click(account_signout); CHECK(sheet == SHEET_CONFIRM && sent_count == before, "Sign out asks to confirm");
    scene("C2-confirm-signout");
    spotify_catalog_back(); CHECK(sheet == SHEET_ACCOUNT, "Back from confirm returns to the account sheet");
    spotify_catalog_back(); CHECK(sheet == SHEET_NONE && sent_count == before && view == VIEW_SETTINGS, "Back closes the sheet, back on Settings");
    /* About: the product's name, its build and the disclaimer (product.h), on a sheet of its own */
    CHECK(shown(settings_about) && !strcmp(text(lv_obj_get_child(settings_about, 0)), "About " PRODUCT_NAME), "Settings: About " PRODUCT_NAME);
    click(settings_about);
    CHECK(sheet == SHEET_ABOUT && sent_count == before && shown(sheet_about) && !shown(sheet_account) && !shown(sheet_confirm)
          && !strcmp(text(about_note), PRODUCT_DISCLAIMER), "About shows the disclaimer, sends nothing");
    scene("C4-about");
    { lv_point_t need; const lv_font_t *f = lv_obj_get_style_text_font(about_note, 0);
      lv_text_get_size(&need, PRODUCT_DISCLAIMER, f, 0, lv_obj_get_style_text_line_space(about_note, 0), lv_obj_get_width(about_note), LV_TEXT_FLAG_NONE);
      CHECK(need.y <= lv_obj_get_height(about_note), "the disclaimer is never cut: %d of %d px", (int)need.y, (int)lv_obj_get_height(about_note)); }
    click(about_close); CHECK(sheet == SHEET_NONE && view == VIEW_SETTINGS && sent_count == before, "About Close returns to Settings");
    click(settings_about); spotify_catalog_back(); CHECK(sheet == SHEET_NONE && view == VIEW_SETTINGS, "Back closes About");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "Back from Settings returns Home");
    click(home_settings); click(settings_account); click(account_signout); click(confirm_signout);
    CHECK(sent_count == before + 1 && sent[before] == CAT_LOGOUT && sheet == SHEET_NONE, "confirmed Sign out sends LOGOUT once");
    respond(1, true, true, NULL, &s);
    status(&s);
}
/* ---------------- the round search keyboard ---------------- */
/* the key showing c, flipping to the other page when this one does not have it */
static lv_obj_t *key_of(char c) {
    for(int page = 0; page < 2; page++) {
        for(unsigned i = 0; i < KB_KEYS; i++) if(kb_char(i) == c && !strcmp(lv_label_get_text(kb_key_labels[i]), (char[]){ c, 0 })) return kb_keys[i];
        click(kb_page);
    }
    return NULL;
}
static void type(const char *s) {
    for(; *s; s++) {
        lv_obj_t *key = *s == ' ' ? kb_space : key_of(*s);
        CHECK(key, "a key types '%c'", *s); if(key) click(key);
    }
}
static void search_flows(void) {
    CHECK(!kb_recent[0][0], "sign-out forgot the recent searches");
    CHECK(!spotify_keyboard_active(), "keyboard down");
    click(home_search);
    CHECK(spotify_keyboard_active() && !kb_value[0] && !shown(kb_chips[0]) && !strcmp(text(kb_text), "Search songs"), "Search opens the round keyboard, empty, no recents yet");
    CHECK(lv_obj_has_state(kb_search, LV_STATE_DISABLED) && shown(kb_close), "nothing typed: Search disabled, Close offered");
    CHECK(spotify_scroller() == NULL, "no rim scroll target while the keyboard is up");
    scene("K1-keyboard-empty");
    /* the keys tile each row: no dead gap between two cells, every cell 40 px tall */
    for(unsigned i = 1; i < KB_KEYS; i++) if(kb_row(i) == kb_row(i - 1))
        CHECK(lv_obj_get_x(kb_keys[i]) == lv_obj_get_x(kb_keys[i - 1]) + lv_obj_get_width(kb_keys[i - 1]) && lv_obj_get_height(kb_keys[i]) == 40, "key %u tiles its row", i);
    CHECK(lv_obj_get_x(kb_backspace) == lv_obj_get_x(kb_keys[25]) + lv_obj_get_width(kb_keys[25]) && lv_obj_get_x(kb_space) == lv_obj_get_x(kb_page) + lv_obj_get_width(kb_page)
          && lv_obj_get_x(kb_search) == lv_obj_get_x(kb_space) + lv_obj_get_width(kb_space), "Backspace and the action row tile too");
    CHECK(lv_obj_get_y(kb_keys[0]) + 40 == lv_obj_get_y(kb_keys[10]) && lv_obj_get_y(kb_keys[10]) + 40 == lv_obj_get_y(kb_keys[19])
          && lv_obj_get_y(kb_keys[19]) + 40 == lv_obj_get_y(kb_search) && lv_obj_get_y(kb_backspace) == lv_obj_get_y(kb_keys[19]), "the rows stack with no gap");
    int before = sent_count;
    type("fixture quer");
    click(kb_backspace); click(kb_backspace); type("er");
    CHECK(!strcmp(kb_value, "fixture quer") && !strcmp(text(kb_text), "fixture quer"), "typing builds the query, Backspace removes one character (got \"%s\")", kb_value);
    lv_obj_t *y = key_of('y'); click(y);
    lv_obj_add_state(y, LV_STATE_PRESSED);   /* the frame shows the finger still on 'y' */
    CHECK(lv_color_to_u32(lv_obj_get_style_bg_color(y, LV_PART_MAIN)) == lv_color_to_u32(lv_color_hex(SP_PRESSED)), "a pressed key shows #3E3E3E");
    scene("K2-keyboard-typing");
    lv_obj_remove_state(y, LV_STATE_PRESSED);
    CHECK(sent_count == before && !lv_obj_has_state(kb_search, LV_STATE_DISABLED), "typing sends nothing; Search ready");
    click(kb_search);
    CHECK(!spotify_keyboard_active() && sent_count == before + 1 && sent[before] == CAT_SEARCH && !strcmp(sent_query, "fixture query"), "Search sends exactly one CAT_SEARCH with the query");
    CHECK(!strcmp(kb_recent[0], "fixture query") && !kb_value[0], "the search is remembered; the typed text is not kept");
    CHECK(view == VIEW_LIST && root_kind == ROOT_SEARCH && sent[sent_count - 1] == CAT_SEARCH, "query searches");
    scene("S0-search-loading");
    CHECK(shown(state_card) && !strcmp(text(state_label), "Searching...") && !shown(state_button), "explicit search loading");
    cat_state empty = base_state(); with_tracks(&empty, 0, 0, false, "fixture query");
    respond(1, true, true, NULL, &empty); status(&empty);
    scene("S3-search-none");
    CHECK(shown(state_card) && strstr(text(state_label), "No songs found") && !shown(state_button) && shown(query_row), "explicit empty search");
    cat_state results = base_state(); with_tracks(&results, 5, 0, true, "fixture query");
    status(&results);
    scene("S2-search-results");
    CHECK(shown(rows[0]) && shown(title_back) && !strcmp(text(title_label), "Search") && !shown(list_head) && !shown(back_button) && !shown(header_logo),
          "search results under the \"< Search\" header, no range, no logo");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "Back from a list returns Home");
}
/* one search typed from Home, answered, and Back to Home */
static void search_from_home(const char *q) {
    click(home_search); type(q); click(kb_search);
    cat_state r = base_state(); with_tracks(&r, 5, 0, true, q); respond(1, true, true, NULL, &r); status(&r);
    spotify_catalog_back();
}
static void keyboard_flows(void) {
    cat_state s = base_state(); with_tracks(&s, 5, 0, true, "fixture query"); status(&s);
    CHECK(view == VIEW_HOME && !spotify_keyboard_active(), "at Home");
    /* Close and Back search nothing */
    int before = sent_count;
    click(home_search); type("abc"); click(kb_close);
    CHECK(!spotify_keyboard_active() && sent_count == before && view == VIEW_HOME, "Close searches nothing");
    click(home_search);
    CHECK(!kb_value[0] && shown(kb_chips[0]) && !shown(kb_chips[1]) && !strcmp(text(kb_chip_labels[0]), "fixture query"), "reopened empty; the last search is a recent chip");
    type("x"); CHECK(!shown(kb_chips[0]), "recents hide while typing");
    CHECK(spotify_catalog_back() && !spotify_keyboard_active() && view == VIEW_HOME && sent_count == before, "Back closes the keyboard first and searches nothing");
    /* three recents; a repeat in another case moves to the front instead of taking a slot */
    search_from_home("daft punk");
    search_from_home("a very long recent search with many words");
    search_from_home("fixture query");
    CHECK(!strcmp(kb_recent[0], "fixture query") && !strcmp(kb_recent[1], "a very long recent search with many words") && !strcmp(kb_recent[2], "daft punk"),
          "recents newest first, a repeat moved up (%s | %s | %s)", kb_recent[0], kb_recent[1], kb_recent[2]);
    keyboard_remember("FIXTURE QUERY"); keyboard_remember("fixture query");
    CHECK(!strcmp(kb_recent[2], "daft punk"), "a repeat in another case does not take a slot");
    click(home_search);
    scene("K3-keyboard-recents");
    lv_area_t first, last; lv_obj_get_coords(kb_chips[0], &first); lv_obj_get_coords(kb_chips[2], &last);
    CHECK(shown(kb_chips[2]) && first.x1 >= 24 && last.x2 < 336 && lv_obj_get_height(kb_chips[0]) == 36, "three chips inside the band");
    before = sent_count; click(kb_chips[2]);
    CHECK(!spotify_keyboard_active() && sent_count == before + 1 && sent[before] == CAT_SEARCH && !strcmp(sent_query, "daft punk") && !strcmp(kb_recent[0], "daft punk"),
          "a recent chip searches it directly, once, and moves to the front");
    cat_state r = base_state(); with_tracks(&r, 5, 0, true, "daft punk"); respond(1, true, true, NULL, &r); status(&r);
    /* the results' query row edits the current query; the screen keeps no rim scroll under the keyboard */
    CHECK(spotify_scroller() == list, "results scroll");
    click(query_row);
    CHECK(spotify_keyboard_active() && !strcmp(kb_value, "daft punk") && spotify_scroller() == NULL, "the query row opens the keyboard on the current query");
    /* digits and symbols */
    click(kb_backspace); lv_obj_send_event(kb_backspace, LV_EVENT_LONG_PRESSED, NULL);
    CHECK(!kb_value[0], "holding Backspace clears the field");
    click(kb_page);
    CHECK(kb_symbol_page && !strcmp(text(kb_key_labels[0]), "1") && !strcmp(text(kb_page_label), "abc"), "123 shows digits and symbols");
    type("2024");
    scene("K4-keyboard-symbols");
    click(kb_page); CHECK(!kb_symbol_page && !strcmp(text(kb_key_labels[0]), "q"), "abc returns to letters");
    type(" hits & co. ");
    CHECK(!strcmp(kb_value, "2024 hits & co. "), "letters, digits and symbols mix (got \"%s\")", kb_value);
    before = sent_count; click(kb_search);
    CHECK(sent_count == before + 1 && !strcmp(sent_query, "2024 hits & co."), "Search trims the trailing space");
    respond(1, true, true, NULL, &r); status(&r);
    /* the 96-byte cap and a long query keeping its end in view */
    click(query_row); lv_obj_send_event(kb_backspace, LV_EVENT_LONG_PRESSED, NULL);
    for(int i = 0; i < 12; i++) type("abcdefghij");
    CHECK(strlen(kb_value) == 96, "the field stops at 96 bytes (got %zu)", strlen(kb_value));
    const char *shown_text = text(kb_text); size_t n = strlen(shown_text);
    CHECK(!strncmp(shown_text, "...", 3) && n > 6 && !strcmp(shown_text + n - 6, kb_value + 90) && lv_obj_get_x(kb_caret) + 2 <= KB_FIELD_W - 16,
          "a long query shows its end behind \"...\" with the caret after it (\"%s\")", shown_text);
    scene("K5-keyboard-long");
    before = sent_count; click(kb_search);
    CHECK(sent_count == before + 1 && strlen(sent_query) == 96, "a 96-byte query searches");
    respond(1, true, true, NULL, &r); status(&r);
    char longer[98]; memset(longer, 'a', 97); longer[97] = 0; before = sent_count; toasts = 0;
    on_query(longer); CHECK(sent_count == before && toasts == 1 && !strcmp(last_toast, "Use a shorter search"), "on_query still refuses 97 bytes");
    /* UTF-8: Backspace removes a whole character of a query passed in */
    keyboard_open("caf\xC3\xA9", on_query); click(kb_backspace);
    CHECK(!strcmp(kb_value, "caf"), "Backspace removes a whole UTF-8 character");
    /* the screen hiding, or a sign-out under it, closes it without a search */
    before = sent_count; spotify_catalog_visibility(false);
    CHECK(!spotify_keyboard_active() && count_sent(CAT_SEARCH, before) == 0, "hiding the screen closes the keyboard");
    spotify_catalog_visibility(true); respond(1, true, false, NULL, &r);
    CHECK(valid && view == VIEW_LIST, "shown again on the results");
    click(query_row); CHECK(spotify_keyboard_active(), "up again");
    cat_state out = r; out.grant_present = false; snprintf(out.phase, sizeof out.phase, "signed_out"); snprintf(out.authorization.phase, sizeof out.authorization.phase, "idle");
    before = sent_count; status(&out);
    CHECK(!spotify_keyboard_active() && count_sent(CAT_SEARCH, before) == 0, "signed out under the keyboard: it closes, nothing searched");
    status(&r); spotify_catalog_back(); CHECK(view == VIEW_HOME, "Home again");
}
static void liked_flows(void) {
    click(home_liked);
    CHECK(view == VIEW_LIST && root_kind == ROOT_LIKED && sent[sent_count - 1] == CAT_SAVED_TRACKS, "Liked loads saved tracks");
    scene("L1-liked-loading");
    CHECK(!strcmp(text(state_label), "Loading liked songs...") && !strcmp(text(title_label), "Liked Songs"), "explicit liked loading");
    cat_state err = base_state(); snprintf(err.phase, sizeof err.phase, "error"); snprintf(err.error, sizeof err.error, "catalog_unavailable");
    respond(1, true, true, NULL, &err); status(&err);
    scene("L6-liked-error");
    CHECK(shown(state_button) && !lv_obj_has_state(state_button, LV_STATE_DISABLED) && !strcmp(text(state_button_label), "Try again"), "error offers Try again");
    click(state_button); CHECK(sent[sent_count - 1] == CAT_SAVED_TRACKS && sent_offset[sent_count - 1] == 0, "Try again reloads Liked from the start");
    cat_state none = base_state(); with_tracks(&none, 0, 0, false, NULL);
    respond(1, true, true, NULL, &none); status(&none);
    scene("L0-liked-empty");
    CHECK(!strcmp(text(state_label), "No liked songs yet") && !shown(state_button), "an empty Liked list is an answer, not an error");

    liked = base_state(); with_tracks(&liked, 5, 0, true, NULL);
    spotify_catalog_back(); open_liked();
    scene("L2-liked");
    int visible_rows = rows_fully_visible();
    printf("font %d: %d of 5 rows fully visible before scrolling\n", font_size_setting, visible_rows);
    CHECK(visible_rows >= 2 && shown(rows[2]), "two whole rows and a peek of the third under the title");
    lv_area_t r0; lv_obj_get_coords(rows[0], &r0); CHECK(lv_area_get_height(&r0) == ROW_H && lv_area_get_width(&r0) == COL_W, "58 px rows, 256 wide");
    CHECK(shown(title_back) && !strcmp(text(title_label), "Liked Songs") && !shown(list_head) && !shown(header_logo) && !shown(back_button)
          && !shown(filter_row), "list header: \"< Liked Songs\" only (no logo, no range; no search pill without filter)");
    CHECK(!shown(previous) && shown(next), "first page: no Previous, Show more present");
    CHECK(lv_obj_get_scroll_dir(list) == LV_DIR_VER && spotify_scroller() == list, "one vertical scroller, rim scroll drives it");
    for(unsigned i = 0; i < 5; i++) CHECK(!lv_obj_has_flag(rows[i], LV_OBJ_FLAG_SCROLLABLE), "rows do not scroll (no nested scroll)");
    /* scrolling to the end of the window asks for the next one by itself, once, fenced to that window */
    int before = sent_count; auto_paged_generation = 0;
    lv_obj_scroll_to_y(list, LV_COORD_MAX, LV_ANIM_OFF); lv_obj_update_layout(screen);
    CHECK(fully_visible(rows[4]) && sent_count == before, "scrolled to the end by code: reachable, nothing sent");
    user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL);   /* the same end reached by a finger */
    CHECK(sent_count == before + 1 && sent[before] == CAT_SAVED_TRACKS && sent_offset[before] == 5 && sent_generation[before] == liked.generation,
          "the end of the window pages forward by itself with the window generation");
    user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL); CHECK(sent_count == before + 1, "only once per window");
    scene("L3-liked-end");
    cat_state page2 = base_state(); page2.generation = liked.generation; with_tracks(&page2, 4, 5, false, NULL);
    respond(1, true, true, NULL, &page2); status(&page2);
    scene("L4-liked-page2");
    CHECK(shown(previous) && !shown(next) && shown(footer_label) && !strcmp(text(footer_label), "End of list"), "last page: Previous and End of list");
    lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF); lv_obj_update_layout(screen);
    CHECK(fully_visible(previous), "Previous 5 at the top of the column");
    before = sent_count; click(previous);
    CHECK(sent[before] == CAT_SAVED_TRACKS && sent_offset[before] == 0, "Previous pages back");
    respond(1, true, true, NULL, &liked); status(&liked);

    /* long titles: holding a row scrolls its whole title and the release does not select */
    before = sent_count; press(rows[0]); lv_obj_send_event(rows[0], LV_EVENT_LONG_PRESSED, NULL); lv_obj_send_event(rows[0], LV_EVENT_RELEASED, NULL); lv_obj_send_event(rows[0], LV_EVENT_CLICKED, NULL);
    CHECK(peek == 0 && lv_label_get_long_mode(titles[0]) == LV_LABEL_LONG_SCROLL_CIRCULAR && lv_label_get_long_mode(titles[1]) == LV_LABEL_LONG_DOT, "hold reveals the full title");
    CHECK(sent_count == before, "a long press selects nothing");
    scene("L7-liked-peek");
    /* a stale gesture: the window changed between press and release */
    press(rows[1]); cat_state moved = liked; moved.generation++; status(&moved); release(rows[1]);
    CHECK(count_sent(CAT_SELECT, before) == 0, "a tap pressed on an older window selects nothing");
    status(&liked);
}
static void playing_flows(void) {
    CHECK(!lv_obj_has_state(rows[1], LV_STATE_DISABLED), "rows selectable while idle");
    int before = sent_count; click(rows[1]);
    CHECK(sent[before] == CAT_SELECT && sent_index[before] == 1 && sent_generation[before] == liked.generation, "row selects its index in this generation");
    CHECK(view == VIEW_PLAYING && !strncmp(text(now_title), "Synthetic Track 2", 17) && !strcmp(text(now_artist), "Fixture Artist 2"), "Now Playing names the selected row");
    CHECK(!shown(back_button) && shown(now_collapse) && lv_obj_get_child_count(now_collapse) == 1 && lv_obj_check_type(lv_obj_get_child(now_collapse, 0), &lv_label_class)
          && !strcmp(lv_label_get_text(lv_obj_get_child(now_collapse, 0)), LV_SYMBOL_DOWN), "the collapse is a bare chevron: no source text, no logo");
    cat_state queued = liked; queued.load_queued = true;
    respond(1, true, true, NULL, &queued);
    scene("N4-loading");
    CHECK(!strcmp(text(now_state), "Loading track...") && lv_obj_has_state(pause_button, LV_STATE_DISABLED), "loading state, controls wait");
    cat_state play = liked; playback(&play, "playing", 4, true);
    status(&play);
    CHECK(now_bound && now_generation == 4, "identity bound to the new playback generation");
    scene("N1-now-playing");
    CHECK(!strcmp(text(now_state), "Playing") && shown(pause_button) && !shown(resume_button)
          && !lv_obj_has_state(pause_button, LV_STATE_DISABLED) && !lv_obj_has_state(stop_button, LV_STATE_DISABLED), "playing controls");
    before = sent_count; click(pause_button);
    CHECK(sent[before] == CAT_PAUSE && sent_generation[before] == 4, "Pause carries the playback generation");
    cat_state paused = liked; playback(&paused, "paused", 4, false);
    respond(1, true, true, NULL, &paused); status(&paused);
    scene("N3-paused");
    CHECK(!strcmp(text(now_state), "Paused") && shown(resume_button) && !shown(pause_button), "paused shows Resume");
    click(now_list); CHECK(view == VIEW_LIST, "list button returns to the source list");
    scene("L5-list-while-paused");
    CHECK(shown(pill) && !strncmp(text(pill_text), "Synthetic", 9), "pill names the track");
    CHECK(!lv_obj_has_state(rows[0], LV_STATE_DISABLED), "another row can switch tracks");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "Back to Home while paused");
    scene("H2-home-playing");
    CHECK(shown(home_card) && !shown(home_idle) && !strncmp(text(card_title), "Synthetic Track 2", 17) && shown(card_toggle)
          && !strcmp(text(card_glyph), LV_SYMBOL_PLAY), "Home card names the track with Resume");
    before = sent_count; click(card_toggle);
    CHECK(sent[before] == CAT_RESUME && sent_generation[before] == 4, "card Resume carries the playback generation");
    respond(1, true, true, NULL, &play); status(&play);
    click(home_card); CHECK(view == VIEW_PLAYING, "card opens Now Playing");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "Back from Now Playing returns where it came from");
}
/* Stop -> Select. play = playing gen 4 on the Liked window. */
static void switch_flows(void) {
    cat_state play = liked; playback(&play, "playing", 4, true);
    cat_state stopping = play; stopping.playback.control_pending = true;
    cat_state stopped = liked; playback(&stopped, "stopped", 4, false);
    open_liked(); status(&play);
    /* the authorized path: tap -> Stop -> settled ACK -> exactly one Select for the tapped row */
    int before = sent_count; click(rows[3]);
    CHECK(sent[before] == CAT_STOP && sent_generation[before] == 4 && sw.active, "tap while playing stops first");
    scene("L8-switching");
    { lv_area_t pa; lv_obj_get_coords(pill_text, &pa); CHECK(lv_area_get_height(&pa) <= lv_font_get_line_height(lv_obj_get_style_text_font(pill_text, 0)), "the pill label stays one line"); }
    CHECK(!strcmp(text(subtitles[3]), "Starting...") && !strcmp(text(pill_text), "Switching...") && lv_obj_has_state(rows[0], LV_STATE_DISABLED), "switch shown, rows wait");
    respond(1, true, true, NULL, &stopping);
    CHECK(count_sent(CAT_SELECT, before) == 0 && sw.active && sw.acked, "an accepted Stop alone is not enough");
    status(&stopping);
    CHECK(count_sent(CAT_SELECT, before) == 0, "nothing while the Stop is pending");
    status(&stopped);
    CHECK(count_sent(CAT_SELECT, before) == 1 && sent[sent_count - 1] == CAT_SELECT && sent_index[sent_count - 1] == 3 && sent_generation[sent_count - 1] == liked.generation,
          "settled Stop sends one Select for the tapped row and window");
    CHECK(view == VIEW_PLAYING && !strncmp(text(now_title), "Synthetic Track 4", 17) && !sw.active, "Now Playing names the new row");
    respond(1, true, true, NULL, &stopped); status(&stopped); status(&stopped);
    CHECK(count_sent(CAT_SELECT, before) == 1, "never a second Select");
    view = VIEW_LIST; forget_now();

    struct { const char *name; int mode; } cases[] = { {"stop timeout",0}, {"stop refused",1}, {"catalog changed",2}, {"signed out",3},
        {"user went back",4}, {"control deadline",5}, {"row changed",6}, {"screen closed",7}, {"stop not accepted",8}, {"poll lost",9}, {"failure",10} };
    for(unsigned k = 0; k < sizeof cases / sizeof cases[0]; k++) {
        open_liked(); status(&play); before = sent_count;
        click(rows[2]);
        CHECK(sw.active && sent[before] == CAT_STOP, "%s: switch began", cases[k].name);
        int m = cases[k].mode;
        if(m == 0) respond(-1, false, false, NULL, NULL);
        else if(m == 1) respond(1, false, false, "playback_state", &play);
        else if(m == 8) respond(1, true, false, NULL, &play);
        else respond(1, true, true, NULL, &stopping);
        if(m == 2) { cat_state changed = stopped; changed.generation++; status(&changed); }
        if(m == 3) { cat_state gone = stopped; gone.grant_present = false; snprintf(gone.phase, sizeof gone.phase, "signed_out"); gone.count = 0; status(&gone); }
        if(m == 4) { spotify_catalog_back(); }
        if(m == 5) { fake_now += 16000; tick(NULL); }
        if(m == 6) { cat_state other = stopped; snprintf(other.tracks[2].uri, sizeof other.tracks[2].uri, "spotify:track:%022u", 999u); status(&other); }
        if(m == 7) { spotify_catalog_visibility(false); spotify_catalog_visibility(true); respond(1, true, false, NULL, NULL); }
        if(m == 9) { fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, NULL, NULL); }
        if(m == 10) { cat_state bad = liked; playback(&bad, "failed", 4, false); bad.playback.failed = true; status(&bad); }
        CHECK(!sw.active, "%s: switch canceled", cases[k].name);
        if(m == 0 || m == 9) { fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); }   /* re-pin after a lost reply */
        status(&stopped); status(&stopped);
        CHECK(count_sent(CAT_SELECT, before) == 0, "%s: no Select is chained", cases[k].name);
        CHECK(view != VIEW_PLAYING || !now_known, "%s: nothing named as playing", cases[k].name);
        cat_state idle = liked; status(&idle); forget_now(); view = VIEW_HOME; render();
    }
}
static void failure_flows(void) {
    cat_state stopped = liked; playback(&stopped, "stopped", 5, false);
    open_liked(); status(&stopped);
    /* a different generation means a different load: the name is dropped, never guessed */
    cat_state other = liked; playback(&other, "playing", 6, true);
    status(&other); click(pill);
    CHECK(view == VIEW_PLAYING && !now_known && !strcmp(text(now_title), "Playing on DISC") && !strcmp(text(now_artist), "Track details unavailable"), "unknown track is not named");
    scene("N6-unknown");
    cat_state idle = liked; playback(&idle, "stopped", 6, false);
    status(&idle);
    CHECK(view == VIEW_LIST, "Now Playing closes when nothing is playing or known");
    /* refusal from native: identity forgotten, back to the list, refusal explained */
    click(rows[0]);
    CHECK(view == VIEW_PLAYING && now_known, "select");
    respond(1, false, false, "playback_busy", &idle);
    CHECK(!now_known && view == VIEW_LIST && toasts && !strcmp(last_toast, "Stop the current track first"), "native refusal handled");
    /* failure: named, explicit, one way out */
    click(rows[2]);
    cat_state queued = idle; queued.load_queued = true;
    respond(1, true, true, NULL, &queued);
    cat_state loading = idle; playback(&loading, "loading", 7, false); loading.playback.load_pending = true;
    status(&loading);
    scene("L9-list-while-loading");
    cat_state failed = base_state(); snprintf(failed.phase, sizeof failed.phase, "error"); snprintf(failed.error, sizeof failed.error, "playback_failed");
    playback(&failed, "failed", 7, false); failed.playback.failed = true;
    view = VIEW_PLAYING; status(&failed);
    scene("N5-failed");
    CHECK(now_known && !strncmp(text(now_title), "Synthetic Track 3", 17) && !strcmp(text(now_state), "Couldn't play this track"), "failure names the track");
    CHECK(!shown(stop_button) && !shown(pause_button) && shown(now_retry) && !shown(now_back), "a failed song from Liked, its window gone: Try again (#7)");
    spotify_catalog_back(); scene("L10-list-after-failure");
    CHECK(shown(state_card) && !shown(state_button) && !strcmp(text(state_label), "Couldn't play this track"), "list shows the failure without Retry");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "back Home"); CHECK(!spotify_catalog_back(), "Back from Home leaves the screen");
    cat_state fine = base_state(); status(&fine); forget_now();
}
/* PR #34 port: a legacy search's tracks belong to their own query. A refused new search leaves native on the previous
 * query's results (state.query names them): they never show under the new query, and an answer for it does. */
static void query_ownership_flows(void) {
    cat_state home_state = liked; status(&home_state); view = VIEW_HOME; sheet = SHEET_NONE; render();
    int before = sent_count; on_query("first query");
    CHECK(sent[before] == CAT_SEARCH && root_kind == ROOT_SEARCH, "a search asks native");
    cat_state first = base_state(); with_tracks(&first, 5, 0, true, "first query"); respond(1, true, true, NULL, &first); status(&first);
    CHECK(shown(rows[0]) && !strcmp(text(query_label), "first query"), "the first query's results");
    before = sent_count; on_query("second query");
    CHECK(sent[before] == CAT_SEARCH && !strcmp(sent_query, "second query"), "a changed query asks native");
    respond(1, false, false, "busy", &first);   /* refused: native still holds the first query's window */
    CHECK(!shown(rows[0]) && !strcmp(text(query_label), "second query"), "a refused changed query never shows the previous query's rows");
    status(&first);
    scene("S4-search-refused");
    CHECK(!shown(rows[0]) && shown(state_card) && shown(state_button), "nor on the next poll: the card offers Try again");
    before = sent_count; click(state_button);
    CHECK(sent_count == before + 1 && sent[before] == CAT_SEARCH && !strcmp(sent_query, "second query"), "Try again repeats the field's query");
    cat_state second = first; with_tracks(&second, 5, 0, true, "second query"); respond(1, true, true, NULL, &second); status(&second);
    CHECK(shown(rows[0]) && !shown(state_card), "the second query's own answer shows");
    spotify_catalog_back(); CHECK(view == VIEW_HOME, "Back Home");
}
static void library_flows(void) {
    cat_state home_state = liked; status(&home_state); view = VIEW_HOME; render();
    /* Albums: root, loading keeps the Liked window but never shows it under the Albums title */
    int before = sent_count; click(home_albums);
    CHECK(sent[before] == CAT_LIBRARY_ALBUMS && sent_generation[before] == home_state.generation && root_kind == ROOT_ALBUMS, "Albums starts the album scan with the catalog generation");
    cat_state loading = admitted(&home_state);
    respond(1, true, true, NULL, &loading);
    scene("B0-albums-loading");
    CHECK(shown(state_card) && !strcmp(text(state_label), "Loading albums...") && !shown(rows[0]) && !strcmp(text(title_label), "Albums"), "album loading, no Liked rows");
    cat_state root = loading; with_library(&root, "albums", "Albums", 5, 0, true, false);
    status(&root);
    scene("B1-albums");
    CHECK(shown(rows[0]) && shown(chevrons[0]) && !strncmp(text(titles[0]), "Synthetic Album 1", 17) && !strcmp(text(subtitles[0]), "Fixture Band 1")
          && !strncmp(text(titles[0]), "Synthetic Album 1 ", 18) && !lv_obj_has_state(rows[0], LV_STATE_DISABLED), "album root rows");
    before = sent_count;
    lv_obj_scroll_to_y(list, LV_COORD_MAX, LV_ANIM_OFF); lv_obj_update_layout(screen); user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL);
    CHECK(sent_count == before + 1 && sent[before] == CAT_LIBRARY_NEXT && sent_generation[before] == root.generation, "library: the end of the window loads the next");
    cat_state more = admitted(&root); respond(1, true, true, NULL, &more);
    CHECK(!strcmp(text(state_label), "Loading more..."), "loading more");
    cat_state root2 = more; with_library(&root2, "albums", "Albums", 3, 5, false, false);
    status(&root2);
    CHECK(shown(previous) && !shown(next) && !strcmp(text(footer_label), "End of list") && !strncmp(text(titles[0]), "Synthetic Album 6 ", 18), "second window");
    before = sent_count; click(previous); CHECK(sent[before] == CAT_LIBRARY_PREVIOUS && sent_generation[before] == root2.generation, "library Previous");
    cat_state back1 = admitted(&root2); respond(1, true, true, NULL, &back1); root = back1; with_library(&root, "albums", "Albums", 5, 0, true, false); status(&root);
    /* a stale container gesture opens nothing */
    before = sent_count; press(rows[1]); cat_state moved = root; moved.generation++; status(&moved); release(rows[1]);
    CHECK(sent_count == before + 1 && count_sent(CAT_LIBRARY_OPEN, before) == 0, "older window: no Open");
    status(&root);
    /* open an album */
    before = sent_count; click(rows[1]);
    CHECK(sent[before] == CAT_LIBRARY_OPEN && sent_index[before] == 1 && sent_generation[before] == root.generation && count_sent(CAT_SELECT, before) == 0, "a container row opens, never selects");
    cat_state opening = admitted(&root); respond(1, true, true, NULL, &opening);
    scene("B2-album-opening");
    CHECK(!strcmp(text(state_label), "Opening album...") && !strcmp(text(title_label), "Albums"), "opening says so under the Albums header");
    cat_state album = opening; with_library(&album, "album", "Synthetic Album 2 With A Long Name That Scrolls In The Header", 5, 0, true, true);
    status(&album);
    scene("B3-album-tracks");
    CHECK(shown(rows[0]) && !shown(chevrons[0]) && !strncmp(text(titles[0]), "Album Track 1", 13) && shown(list_head) && !strcmp(text(head_sub), "Album")
          && lv_label_get_long_mode(head_title) == LV_LABEL_LONG_DOT, "album context title fits the compact header");
    before = sent_count; click(rows[0]);
    CHECK(sent[before] == CAT_SELECT && sent_generation[before] == album.generation && sent_index[before] == 0 && view == VIEW_PLAYING,
          "a library track selects with the catalog generation");
    respond(1, false, false, "playback_busy", &album); forget_now(); view = VIEW_LIST; render();
    before = sent_count; spotify_catalog_back();
    CHECK(sent[before] == CAT_LIBRARY_BACK && sent_generation[before] == album.generation && view == VIEW_LIST, "Back in an album restores its parent");
    cat_state going = admitted(&album); respond(1, true, true, NULL, &going);
    CHECK(!strcmp(text(state_label), "Going back..."), "going back");
    root = going; with_library(&root, "albums", "Albums", 5, 0, true, false); status(&root);
    /* failure keeps the last good window; Retry repeats the failed Open with the new generation */
    before = sent_count; click(rows[4]); cat_state open_fail = admitted(&root); respond(1, true, true, NULL, &open_fail);
    cat_state failed = library_failed(&open_fail, "library_unavailable"); status(&failed);
    scene("B4-albums-error-kept");
    CHECK(shown(rows[0]) && shown(note_label) && !strcmp(text(note_label), "Couldn't load your library") && shown(retry_row)
          && !lv_obj_has_state(rows[0], LV_STATE_DISABLED), "error above the kept window, rows still open");
    before = sent_count; click(retry_row);
    CHECK(sent[before] == CAT_LIBRARY_OPEN && sent_index[before] == 4 && sent_generation[before] == failed.generation, "Retry repeats the Open");
    cat_state changed = library_failed(&open_fail, "library_changed"); changed.generation = failed.generation + 1; respond(1, true, true, NULL, &changed); status(&changed);
    before = sent_count; click(retry_row); CHECK(sent[before] == CAT_LIBRARY_ALBUMS, "a changed library reloads its root");
    cat_state limit = library_failed(&open_fail, "library_limit"); limit.generation = changed.generation + 1; respond(1, true, true, NULL, &limit); status(&limit);
    CHECK(!shown(retry_row) && strstr(text(note_label), "limit"), "limit: no Retry");
    /* the first library request fails while the Liked rows are still on file */
    view = VIEW_HOME; render(); status(&home_state); click(home_albums); cat_state first = admitted(&home_state); respond(1, true, true, NULL, &first);
    cat_state first_fail = library_failed(&first, "library_unavailable"); status(&first_fail);
    scene("B5-albums-error");
    CHECK(shown(state_card) && !shown(rows[0]) && !strcmp(text(state_label), "Couldn't load your library") && shown(state_button), "first failure: card, no Liked rows");
    CHECK(fully_visible(state_button), "Try again in view without scrolling");
    before = sent_count; click(state_button); CHECK(sent[before] == CAT_LIBRARY_ALBUMS && sent_generation[before] == first_fail.generation, "Try again restarts Albums");
    /* an empty scanning window is not an empty library */
    cat_state scan = admitted(&first_fail); respond(1, true, true, NULL, &scan); with_library(&scan, "albums", "Albums", 0, 5, true, false); status(&scan);
    scene("B6-albums-scanning");
    CHECK(shown(state_card) && strstr(text(state_label), "Still scanning") && !strcmp(text(state_button_label), "Continue") && !strstr(text(state_label), "No saved"), "scanning: Continue");
    CHECK(fully_visible(state_button), "Continue in view under Previous without scrolling");
    before = sent_count; click(state_button); CHECK(sent[before] == CAT_LIBRARY_NEXT && sent_generation[before] == scan.generation, "Continue scans on");
    cat_state end = admitted(&scan); respond(1, true, true, NULL, &end); with_library(&end, "albums", "Albums", 0, 10, false, false); status(&end);
    scene("B7-albums-end");
    CHECK(!strcmp(text(state_label), "End of list") && shown(previous), "end after earlier windows, not an empty library");
    cat_state empty = admitted(&end); respond(1, true, true, NULL, &empty);
    with_library(&empty, "albums", "Albums", 0, 0, false, false); status(&empty);
    scene("P3-albums-empty");
    CHECK(strstr(text(state_label), "No saved albums yet") && !shown(state_button), "empty album library");
    before = sent_count; spotify_catalog_back(); CHECK(view == VIEW_HOME && sent_count == before, "Back from a root goes Home without a request");

    /* Playlists */
    cat_state now_home = empty; status(&now_home);
    before = sent_count; click(home_playlists); CHECK(sent[before] == CAT_LIBRARY_PLAYLISTS, "Playlists starts the rootlist");
    cat_state pl = admitted(&now_home); respond(1, true, true, NULL, &pl); with_library(&pl, "playlists", "Playlists", 4, 0, false, false); status(&pl);
    scene("P1-playlists");
    CHECK(!strcmp(text(subtitles[0]), "Playlist") && !strcmp(text(title_label), "Playlists") && !strcmp(text(row_glyphs[0]), LV_SYMBOL_LIST), "playlist rows");
    click(rows[0]); cat_state plo = admitted(&pl); respond(1, true, true, NULL, &plo); with_library(&plo, "playlist", "Fixture Playlist 1", 0, 0, false, true); status(&plo);
    scene("P2-playlist-empty");
    CHECK(!strcmp(text(state_label), "This playlist is empty") && !strcmp(text(head_title), "Fixture Playlist 1"), "empty playlist");
    cat_state plt = plo; with_library(&plt, "playlist", "Fixture Playlist 1", 5, 0, true, true); status(&plt);
    scene("P4-playlist-tracks");
    CHECK(shown(rows[4]) && !strcmp(text(head_title), "Fixture Playlist 1"), "playlist tracks");
    /* a window from another list never shows under this title */
    cat_state stray = liked; stray.generation = plt.generation + 1; status(&stray);
    CHECK(!shown(rows[0]) && shown(state_card), "Liked rows never shown under Playlists");
    /* an older native without the library commands */
    view = VIEW_HOME; render(); status(&liked);
    click(home_albums); respond(1, false, false, "invalid_request", &liked);
    scene("B8-library-unsupported");
    CHECK(shown(state_card) && strstr(text(state_label), "can't") && !shown(state_button), "unsupported library explained, no Retry loop");
    spotify_catalog_back();
}


/* ---------------- artwork: exact bindings, one job, no retry, bounded cache ---------------- */
static void art_id(char *out, unsigned n) { snprintf(out, 33, "%032x", n); }
/* the manifest native would publish for this window: rows with art (skip names a row without), now if given */
static void with_art(cat_state *s, uint64_t epoch, unsigned base, int skip, uint64_t now_generation, unsigned now_id) {
    cat_art *a = &s->art; memset(a, 0, sizeof *a); a->present = true; a->epoch = epoch;
    unsigned rows = s->library.present && (!strcmp(s->library.view, "albums") || !strcmp(s->library.view, "playlists")) ? s->library.entry_count : s->count;
    for(unsigned i = 0; i < rows; i++) if((int)i != skip) { a->row[i] = true; art_id(a->rows[i].image_id, base + i); a->rows[i].small = a->rows[i].large = true; }
    if(now_generation) { a->has_now = true; a->now_playback_generation = now_generation; art_id(a->now.image_id, now_id); a->now.small = a->now.large = true; }
}
static uint8_t *pixels(unsigned side, uint8_t b, uint8_t g, uint8_t r) {
    uint8_t *p = malloc((size_t)side * side * 3);
    for(size_t i = 0; i < (size_t)side * side; i++) { p[i * 3] = b; p[i * 3 + 1] = g; p[i * 3 + 2] = r; }
    return p;
}
/* synthetic "album art" for the full-circle scenes: a warm diagonal wash with a pale sun right where the title and the
 * controls sit (the hardest case for white text) */
static uint8_t *art_pattern(unsigned side) {
    uint8_t *p = malloc((size_t)side * side * 3);
    for(unsigned y = 0; y < side; y++) for(unsigned x = 0; x < side; x++) {
        double dx = x - side * 0.62, dy = y - side * 0.58, d = sqrt(dx * dx + dy * dy) / side, sun = d < 0.22 ? 1.0 : d < 0.32 ? (0.32 - d) / 0.10 : 0.0;
        double r = 230 - 140.0 * y / side, g = 90 + 70.0 * x / side, b = 70 + 120.0 * (x + y) / (2.0 * side);
        r += (250 - r) * sun; g += (236 - g) * sun; b += (200 - b) * sun;
        uint8_t *q = p + ((size_t)y * side + x) * 3; q[0] = (uint8_t)b; q[1] = (uint8_t)g; q[2] = (uint8_t)r;
    }
    return p;
}
static void answer(int status, unsigned side, uint8_t *px) {
    art_answer.serial = art_job.serial; art_answer.status = status; art_answer.side = side; art_answer.pixels = px; art_answer_ready = true;
    tick(NULL);
}
static int used_entries(void) { int n = 0; for(unsigned k = 0; k < ART_SLOTS; k++) n += art_cache[k].used; return n; }
static bool showing(lv_obj_t *image) { return shown(image) && lv_image_get_src(image) != NULL; }
static bool all_kept(lv_obj_t *o) {
    if(!lv_obj_has_flag(o, KIT_DONE_FLAG)) return false;
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) if(!all_kept(lv_obj_get_child(o, i))) return false;
    return true;
}
/* the baked full-circle decode draws exactly what the three full-glass overlays (an even 40% black scrim, a 50% -> 0
 * top gradient over 72 rows, a 0 -> 80% bottom gradient from row 150 with its stop at 120) drew over the raw decode */
static lv_obj_t *scrim_box(lv_obj_t *parent, int y, int h, lv_opa_t main, lv_opa_t grad, int grad_stop, bool gradient) {
    lv_obj_t *b = lv_obj_create(parent); lv_obj_remove_style_all(b); lv_obj_set_pos(b, 0, y); lv_obj_set_size(b, 360, h);
    lv_obj_set_style_bg_color(b, lv_color_black(), 0); lv_obj_set_style_bg_opa(b, gradient ? LV_OPA_COVER : main, 0);
    if(gradient) {
        lv_obj_set_style_bg_grad_dir(b, LV_GRAD_DIR_VER, 0); lv_obj_set_style_bg_grad_color(b, lv_color_black(), 0);
        lv_obj_set_style_bg_main_opa(b, main, 0); lv_obj_set_style_bg_grad_opa(b, grad, 0);
        lv_obj_set_style_bg_main_stop(b, 0, 0); lv_obj_set_style_bg_grad_stop(b, grad_stop, 0);
    }
    return b;
}
static void bake_matches_overlays(void) {
    static uint8_t want[360 * 360 * 4];
    uint8_t *raw = art_pattern(360);
    lv_image_dsc_t raw_dsc = { .header = { .magic = LV_IMAGE_HEADER_MAGIC, .cf = LV_COLOR_FORMAT_RGB888, .w = 360, .h = 360, .stride = 360 * 3 },
                               .data_size = 360 * 360 * 3, .data = raw };
    lv_obj_t *ref = lv_obj_create(screen); lv_obj_remove_style_all(ref); lv_obj_set_pos(ref, 0, 0); lv_obj_set_size(ref, 360, 360);
    lv_obj_t *img = lv_image_create(ref); lv_image_set_src(img, &raw_dsc); lv_obj_set_pos(img, 0, 0);
    scrim_box(ref, 0, 360, LV_OPA_40, 0, 0, false); scrim_box(ref, 0, 72, LV_OPA_50, LV_OPA_TRANSP, 255, true);
    scrim_box(ref, 150, 210, LV_OPA_TRANSP, LV_OPA_80, 120, true);
    lv_obj_invalidate(screen); lv_refr_now(NULL); memcpy(want, lv_display_get_buf_active(NULL)->data, sizeof want);
    lv_obj_clean(ref);
    uint8_t *baked = art_bake(raw);
    lv_image_dsc_t baked_dsc = { .header = { .magic = LV_IMAGE_HEADER_MAGIC, .cf = LV_COLOR_FORMAT_XRGB8888, .w = 360, .h = 360, .stride = 360 * 4 },
                                 .data_size = 360 * 360 * 4, .data = baked };
    img = lv_image_create(ref); lv_image_set_src(img, &baked_dsc); lv_obj_set_pos(img, 0, 0);
    lv_obj_invalidate(screen); lv_refr_now(NULL);
    const uint8_t *got = lv_display_get_buf_active(NULL)->data; int differ = 0, worst = 0;
    for(size_t i = 0; i < sizeof want; i++) if((i & 3) != 3 && got[i] != want[i]) { differ++; int d = abs(got[i] - want[i]); if(d > worst) worst = d; }
    CHECK(differ == 0, "full circle: the baked decode draws the overlays' exact pixels (%d channels differ, worst by %d)", differ, worst);
    lv_obj_delete(ref); lv_image_cache_drop(&raw_dsc); lv_image_cache_drop(&baked_dsc); lv_free(baked); free(raw);
    lv_obj_invalidate(screen); lv_refr_now(NULL);
}
static void art_flows(void) {
    art_sent_count = art_cancels = art_frees = 0; memset(&art_answer, 0, sizeof art_answer); art_answer_ready = false;
    /* styling repair: plain canvas and every Spotify object kept from the theme pass */
    CHECK(lv_obj_get_style_bg_image_src(screen, 0) == NULL, "Spotify root drops the theme texture");
    CHECK(all_kept(screen), "root and every descendant are kept from the theme styling pass");
    CHECK(lv_obj_get_style_text_font(titles[0], 0) == ui_text_font(font_size_setting == 0 ? 14 : 16)
          && lv_obj_get_style_text_font(head_title, 0) == theme_font_base(font_size_setting == 0 ? 14 : font_size_setting == 2 ? 18 : 16),
          "row titles use the fallback-chained user face, chrome the Montserrat base, both at the size preference");

    /* legacy native (no capability): a manifest is never acted on */
    client.art_capable = false;
    cat_state s = base_state(); with_tracks(&s, 5, 0, true, NULL); with_art(&s, 4, 0x100, 3, 0, 0);
    open_liked(); status(&s);
    CHECK(art_sent_count == 0 && !shown(row_images[0]) && shown(row_glyphs[0]), "no capability: no art request, placeholders");
    client.art_capable = true;
    status(&s);
    CHECK(art_sent_count == 1 && art_sent[0].size == 64 && !strcmp(art_sent[0].image_id, s.art.rows[0].image_id)
          && art_sent[0].generation == s.generation && art_sent[0].epoch == 4 && !strcmp(art_sent[0].instance, client.native_instance),
          "first visible row first: its handle, generation, epoch and instance");
    status(&s); CHECK(art_sent_count == 1, "the job in flight is not resubmitted");
    answer(SPOTIFY_ART_DONE, 42, pixels(42, 0x30, 0x60, 0xd0));
    CHECK(showing(row_images[0]) && !shown(row_glyphs[0]) && !showing(row_images[1]), "row 0 shows its art, row 1 still a placeholder");
    CHECK(art_sent_count == 2 && !strcmp(art_sent[1].image_id, s.art.rows[1].image_id), "then the next visible row");
    answer(SPOTIFY_ART_FAILED, 42, NULL);
    CHECK(!showing(row_images[1]) && shown(row_glyphs[1]), "a failure keeps the placeholder");
    int after_failure = art_sent_count;
    status(&s); status(&s);
    bool retried = false; for(int i = after_failure; i < art_sent_count; i++) retried |= !strcmp(art_sent[i].image_id, s.art.rows[1].image_id);
    CHECK(!retried, "a failed image is not requested again for the same binding");
    /* a wrong-size or stale answer for the current job is never shown */
    if(art_job.active) answer(SPOTIFY_ART_DONE, 148, pixels(148, 0, 0, 0));
    CHECK(!showing(row_images[2]) || art_find_row(2), "a 148 px answer is not a row thumbnail");
    scene("R1-liked-art");
    /* the row's handle moves (a new STATUS with another id for row 0): the old pixels are not shown for it */
    cat_state moved = s; art_id(moved.art.rows[0].image_id, 0x999);
    status(&moved);
    CHECK(!showing(row_images[0]) && shown(row_glyphs[0]), "a different handle for the row: placeholder, never the old image");
    /* a new page: every row binding is revoked and its pixels freed at once */
    int frees = art_frees;
    cat_state page2 = s; with_tracks(&page2, 5, 5, true, NULL); with_art(&page2, 4, 0x200, -1, 0, 0);
    status(&page2);
    CHECK(!showing(row_images[0]) && art_frees > frees && used_entries() == 0, "page change frees the previous page's thumbnails");
    /* epoch change while a job runs: cancelled and nothing stored */
    status(&page2); int cancels = art_cancels;
    cat_state epoch = page2; epoch.art.epoch = 5;
    status(&epoch);
    CHECK(art_job.epoch == 5 || art_cancels > cancels, "a new art epoch supersedes the job");
    if(art_job.active) { uint64_t old = art_job.serial; art_job.serial = old; }
    /* sheet open: no art work behind it */
    click(rows[0]);   /* keep the list; open the sheet directly */
    sheet = SHEET_ACCOUNT; cancels = art_cancels; render();
    CHECK(!art_job.active && art_cancels >= cancels, "a sheet stops artwork work");
    sheet = SHEET_NONE; render();

    /* Now Playing: the 300 px image first, bound to the playback generation */
    view = VIEW_LIST; render();
    cat_state play = epoch; playback(&play, "playing", 21, true); with_art(&play, 5, 0x300, -1, 21, 0x777);
    status(&play);
    playing_return = VIEW_LIST; view = VIEW_PLAYING; render();
    CHECK(art_job.active && art_job.now && art_sent[art_sent_count - 1].size == 300
          && !strcmp(art_sent[art_sent_count - 1].image_id, play.art.now.image_id), "Now Playing asks for the 300 px cover first");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 0x20, 0xd7, 0x1e));
    CHECK(showing(now_image) && !shown(now_glyph), "cover shows");
    lv_area_t cover; lv_obj_get_coords(lv_obj_get_parent(now_image), &cover);
    CHECK(lv_area_get_width(&cover) == 148 && lv_area_get_height(&cover) == 148 && cover.x1 == 106 && cover.y1 == 54, "148 px cover at 106,54");
    lv_area_t t, a2, b2; lv_obj_get_coords(now_title, &t); lv_obj_get_coords(now_artist, &a2); lv_obj_get_coords(now_state, &b2);
    CHECK(t.y1 > cover.y2 && a2.y2 < 258 && b2.y2 < 258 && shown(now_artist) != shown(now_state),
          "title below the cover, one second line above the controls at 258 (ends %d/%d)", (int)a2.y2, (int)b2.y2);
    scene("N7-now-art");
    /* a page change re-issues the now handle for the same playback: the same Selected cover stays */
    int sent_before = art_sent_count;
    cat_state play2 = play; with_tracks(&play2, 5, 10, false, NULL); with_art(&play2, 5, 0x400, -1, 21, 0x778);
    status(&play2);
    CHECK(showing(now_image) && art_sent_count == sent_before, "same playback generation keeps its cover, no refetch");
    /* Spotify Home's card shows the same cover, from the same cache entry: no second fetch */
    spotify_view keep_view = view; view = VIEW_HOME; render(); scene("H3-home-card-art");
    CHECK(showing(card_image) && !shown(card_note) && art_find_now() && lv_image_get_src(card_image) == &art_find_now()->dsc && art_sent_count == sent_before,
          "Home card cover reuses the Now Playing cover");
    view = keep_view; render();
    /* Settings > Album art > Full circle: the same 300 px image decoded to 360 px fills the glass behind Now Playing */
    album_art = ART_CIRCLE; render();
    CHECK(art_job.active && art_job.now && art_job.side == 360 && art_sent[art_sent_count - 1].size == 360
          && !strcmp(art_sent[art_sent_count - 1].image_id, play2.art.now.image_id), "full circle asks for the 360 px decode of the now image");
    CHECK(showing(now_image) && shown(now_cover) && !showing(now_backdrop), "full circle pending: the square cover stays, never the 148 px one stretched");
    answer(SPOTIFY_ART_DONE, 360, art_pattern(360));
    { lv_area_t bd; lv_obj_get_coords(now_backdrop, &bd); const art_entry *e = art_find_now_side(360);
      CHECK(showing(now_backdrop) && e && e->baked && e->dsc.header.cf == LV_COLOR_FORMAT_XRGB8888 && lv_image_get_src(now_backdrop) == &e->dsc && !shown(now_cover)
            && bd.x1 == 0 && bd.y1 == 0 && lv_area_get_width(&bd) == 360 && lv_area_get_height(&bd) == 360,
            "full circle: the darkened 360 px art (XRGB8888) fills the glass, no square cover"); }
    CHECK(lv_obj_get_index(now_backdrop) == 0 && lv_obj_get_index(now_ring) > 0, "full circle: the art lies under the ring and every control");
    bake_matches_overlays();
    CHECK(art_find_now_side(148) && art_bytes() <= ART_BUDGET, "both decodes of the cover fit the art budget (%u bytes)", (unsigned)art_bytes());
    scene("N10-now-full-circle");
    /* the setting back to Square: the 148 px cover again, nothing refetched */
    sent_before = art_sent_count; album_art = ART_SQUARE; render();
    CHECK(showing(now_image) && shown(now_cover) && !showing(now_backdrop) && art_sent_count == sent_before, "square again at once");
    /* a full-circle decode that fails falls back to the square decode, shown as the square cover */
    album_art = ART_CIRCLE;
    cat_state circle = play2; playback(&circle, "playing", 23, true); with_art(&circle, 5, 0x500, -1, 23, 0x790); status(&circle);
    CHECK(art_job.active && art_job.side == 360, "a new track asks for its 360 px decode");
    answer(SPOTIFY_ART_FAILED, 360, NULL);
    CHECK(art_job.active && art_job.side == 148 && art_sent[art_sent_count - 1].size == 300, "a failed 360 decode falls back to the square one");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 0x40, 0x30, 0xa0));
    CHECK(!showing(now_backdrop) && showing(now_image) && shown(now_cover) && lv_image_get_src(now_image) == &art_find_now_side(148)->dsc && !art_job.active,
          "a failed full-circle decode leaves the square cover, nothing retried");
    /* Home's card never shows the darkened full-circle decode: it asks for its own square one */
    cat_state circle2 = play2; playback(&circle2, "playing", 24, true); with_art(&circle2, 5, 0x600, -1, 24, 0x791); status(&circle2);
    CHECK(art_job.active && art_job.side == 360, "the next track asks for its 360 px decode");
    answer(SPOTIFY_ART_DONE, 360, art_pattern(360));
    CHECK(showing(now_backdrop) && art_find_now_side(360) && !art_find_now_side(148) && !art_find_now(), "only the full-circle decode so far");
    view = VIEW_HOME; render();
    CHECK(art_job.active && art_job.now && art_job.side == 148 && !showing(card_image) && shown(card_note), "Home's card asks for the square decode");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 0x40, 0x30, 0xa0));
    CHECK(showing(card_image) && lv_image_get_src(card_image) == &art_find_now_side(148)->dsc && art_bytes() <= ART_BUDGET,
          "Home's card shows the un-darkened square decode, both within the budget (%u bytes)", (unsigned)art_bytes());
    view = VIEW_PLAYING; render();
    album_art = ART_SQUARE; status(&play2); render();
    /* the manifest's now must match the playback generation; otherwise nothing is shown */
    cat_state mismatch = play2; mismatch.art.now_playback_generation = 20;
    status(&mismatch);
    CHECK(!showing(now_image) && !art_job.active, "a now binding for another playback generation shows the placeholder and asks nothing");
    view = VIEW_HOME; render(); CHECK(!showing(card_image) && shown(card_note), "and so does the Home card"); view = VIEW_PLAYING; render();
    status(&play2);
    CHECK(art_job.active && art_job.now && art_job.playback_generation == 21, "a valid binding asks for its cover again");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 0x20, 0xd7, 0x1e));
    CHECK(showing(now_image), "the bound cover returns with its binding");
    /* a new playback generation: the old cover is freed, never shown for the new track */
    frees = art_frees;
    cat_state next = play2; playback(&next, "playing", 22, true); with_art(&next, 5, 0x400, -1, 22, 0x779);
    status(&next);
    CHECK(!showing(now_image) && art_frees > frees, "new playback generation drops the old cover");
    answer(SPOTIFY_ART_FAILED, 148, NULL);
    status(&next); status(&next);
    CHECK(!art_job.active && !showing(now_image), "a failed cover is not retried automatically");
    view = VIEW_LIST; render(); click(pill);
    CHECK(art_job.active && art_job.now, "reopening Now Playing may ask once more");
    /* leaving the screen cancels; signing out forgets everything */
    cancels = art_cancels;
    spotify_catalog_visibility(false);
    CHECK(art_cancels > cancels && !art_job.active, "hidden screen cancels the job");
    spotify_catalog_visibility(true); respond(1, true, false, NULL, NULL); status(&next);
    playing_return = VIEW_LIST; view = VIEW_PLAYING; render();   /* while reconnecting the screen fell back to the list */
    CHECK(art_job.active && art_job.now, "shown again: the cover is asked for once more");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 1, 2, 3));
    CHECK(used_entries() >= 1, "cover stored again");
    view = VIEW_HOME; sheet = SHEET_CONFIRM; render(); click(confirm_signout);
    CHECK(used_entries() == 0 && !art_job.active, "sign-out frees every decoded image");
    cat_state out = base_state(); out.grant_present = false; snprintf(out.phase, sizeof out.phase, "signed_out");
    snprintf(out.authorization.phase, sizeof out.authorization.phase, "idle");
    respond(1, true, true, NULL, &out); status(&out);
    CHECK(used_entries() <= 6 && art_bytes() <= ART_BUDGET, "decoded cache stays bounded");
}
/* a fresh sign-in epoch (idle wake) leaves an open list with nothing loaded: one read-only reload of its root */
static void reload_flows(void) {
    cat_state s = base_state(); with_tracks(&s, 5, 0, true, NULL);
    status(&s); view = VIEW_HOME; render(); open_liked();
    cat_state fresh = base_state(); fresh.generation = 40; snprintf(fresh.phase, sizeof fresh.phase, "signed_in");
    int before = sent_count;
    status(&fresh);
    CHECK(count_sent(CAT_SAVED_TRACKS, before) == 1 && count_sent(CAT_SELECT, before) == 0 && count_sent(CAT_STOP, before) == 0,
          "one read-only root reload, never a Select or control");
    respond(1, true, true, NULL, &fresh); status(&fresh); status(&fresh);
    CHECK(count_sent(CAT_SAVED_TRACKS, before) == 1, "the reload happens once for this list and instance");
    scene("L11-nothing-loaded");
    CHECK(shown(state_card) && !strcmp(text(state_label), "Nothing loaded yet") && shown(state_button), "manual Retry remains");
}

/* ---------------- r4: global controls, Home metadata, local hand-off, failed retry ---------------- */
static int count_timers(void) { int n = 0; for(lv_timer_t *t = lv_timer_get_next(NULL); t; t = lv_timer_get_next(t)) n += ((lv_timer_t *)t)->timer_cb == tick; return n; }
static void hstatus(const cat_state *s) { fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, s); }   /* hidden: 5 s polls */
static void hidden_reset(void) {
    spotify_catalog_visibility(false); ran_count = 0;
    memset(&rel, 0, sizeof rel); memset(&lp, 0, sizeof lp); gate_clear(&pending.control); forget_now();
    owner_seen = home_spotify = false; pub_shown = false; pending.queue_latch = false;   /* a fresh UI */
}
static void global_flows(void) {
    int flow_start = sent_count;
    /* one owner: a second create replaces the timer, never adds one */
    CHECK(count_timers() == 1, "one catalog status loop");
    cat_state idle = base_state(); with_tracks(&idle, 5, 0, true, NULL);
    spotify_catalog_visibility(true); respond(1, true, false, NULL, NULL); status(&idle);
    view = VIEW_LIST; root_kind = ROOT_LIKED; render(); status(&idle);
    hidden_reset();
    /* hidden: the loop keeps polling, slower; no pair-code fetch */
    int before = sent_count; for(int i = 0; i < 3; i++) hstatus(&idle);
    CHECK(count_sent(CAT_STATUS, before) == 3 && count_timers() == 1 && poll_interval() == 5000, "hidden screen keeps one 5 s status loop");
    fake_now += 500; tick(NULL); CHECK(!cat_busy(&client), "no 500 ms poll while hidden");
    fake_now += 1100; tick(NULL); CHECK(!cat_busy(&client), "no 1 s poll while hidden (P2-6)");
    /* ordinary local: Spotify idle -> stock transport and an immediate local play */
    CHECK(!spotify_owns_audio() && !spotify_home_source() && spotify_transport(SPOTIFY_TOGGLE) == SPOTIFY_TRANSPORT_LOCAL, "idle Spotify leaves the stock transport");
    lh_intent direct = { .kind = LH_LIST, .list_type = 1, .pos = 3 };
    before = sent_count;
    CHECK(lh_gate(&direct) == 1 && !lh_pending() && sent_count == before, "ordinary local play goes straight through, no Stop");

    /* Spotify playing (selected on this UI): Home shows native's own state */
    snprintf(now_track, sizeof now_track, "Fixture Song"); snprintf(now_by, sizeof now_by, "Fixture Band");
    snprintf(now_instance, sizeof now_instance, "%s", client.native_instance); now_known = true; now_before = 3; now_accepted = true;
    cat_state play = idle; playback(&play, "playing", 7, true);
    int clears = home_art_clears; hstatus(&play);
    CHECK(spotify_owns_audio() && spotify_home_source() && !strcmp(home_np.title, "Fixture Song") && !strcmp(home_np.artist, "Fixture Band")
          && home_np.playing && qs_playing == 1 && home_art_clears == clears + 1, "Home and drawer show native's track, playing, no stock art");
    /* Home play/pause while hidden: Pause with the playback generation; Playing stays until native says Paused */
    before = sent_count;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == 1 && sent[before] == CAT_PAUSE && sent_generation[before] == 7, "Home toggle pauses native, hidden");
    respond(1, true, true, NULL, &play);
    CHECK(pending.control.command == CAT_PAUSE && home_np.playing, "an accepted Pause is not yet Paused");
    cat_state paused = idle; playback(&paused, "paused", 7, false);
    hstatus(&paused);
    CHECK(!gate_busy(&pending.control) && !home_np.playing && !strcmp(home_np.artist, "Fixture Band"), "native Paused: Home shows paused");
    before = sent_count;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == 1 && sent[before] == CAT_RESUME, "toggle resumes");
    respond(1, true, true, NULL, &play); hstatus(&play);
    before = sent_count; int t0 = toasts;
    /* hidden (the firmware Home on the glass): refused truthfully, nothing sent, and no Spotify popup over Home */
    CHECK(spotify_transport(SPOTIFY_NEXT) == -1 && spotify_transport(SPOTIFY_PREV) == -1 && sent_count == before && toasts == t0 && !notice[0], "next/prev refused, nothing sent, no popup on Home");
    /* the Home card opens Spotify Now Playing, and it survives the screen becoming visible (re-pin, valid=false) */
    screen_show_reveals = true; spotify_open_now_playing(); screen_show_reveals = false;
    CHECK(last_screen == SCR_SPOTIFY && view == VIEW_PLAYING && playing_return == VIEW_HOME, "card opens Spotify Now Playing");
    respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &play);
    CHECK(view == VIEW_PLAYING && valid && !open_grace, "still Now Playing once the first STATUS arrives");
    spotify_catalog_visibility(false);
    /* opened before any state arrived (a fresh UI): Now Playing waits up to 4 s instead of bouncing to Home */
    view = VIEW_HOME; forget_now(); valid = false; open_grace = 0;
    spotify_open_now_playing();
    CHECK(view == VIEW_PLAYING && open_grace, "an early open waits for state");
    render(); CHECK(view == VIEW_PLAYING, "kept while waiting");
    fake_now += 4100; render(); CHECK(view == VIEW_HOME && !open_grace, "nothing showable after the grace: Home");
    hidden_reset(); hstatus(&play); hstatus(&play);

    /* local hand-off: retained, one generation-fenced Stop, run only after a settled stop */
    lh_intent a = { .kind = LH_LIST, .list_type = 3, .pos = 2, .build_idx = -1 }; snprintf(a.text, sizeof a.text, "Album A");
    before = sent_count;
    CHECK(lh_gate(&a) == 0 && lh_pending() && sent[before] == CAT_STOP && sent_generation[before] == 7, "local play retained, Stop sent for generation 7");
    respond(1, true, true, NULL, &play);
    CHECK(ran_count == 0, "Stop ACK alone runs nothing");
    cat_state stopping = idle; playback(&stopping, "stopped", 7, true);
    hstatus(&stopping); CHECK(ran_count == 0, "sink still on: wait");
    cat_state stopped = idle; playback(&stopped, "stopped", 7, false);
    hstatus(&stopped);
    CHECK(ran_count == 1 && ran[0].kind == LH_LIST && ran[0].list_type == 3 && ran[0].pos == 2 && !strcmp(ran[0].text, "Album A") && !lh_pending(),
          "settled same-generation stop runs the intent once");
    hstatus(&stopped); hstatus(&stopped);
    CHECK(ran_count == 1 && !spotify_owns_audio(), "never again; Spotify released");
    CHECK(count_sent(CAT_SELECT, flow_start) == 0, "nothing replays a Select");

    /* replaced: the newer intent runs, the older never; one Stop */
    hidden_reset(); hstatus(&play);
    lh_intent b1 = { .kind = LH_BOOK, .id = 5000 }; snprintf(b1.text, sizeof b1.text, "/mnt/sd/book.m4b");
    lh_intent b2 = { .kind = LH_PLAYLIST, .id = 42, .pos = 1 };
    before = sent_count;
    CHECK(lh_gate(&b1) == 0 && lh_gate(&b2) == 0 && count_sent(CAT_STOP, before) == 1, "a second intent replaces the first, one Stop");
    respond(1, true, true, NULL, &play); hstatus(&stopped);
    CHECK(ran_count == 1 && ran[0].kind == LH_PLAYLIST && ran[0].id == 42, "only the newest intent runs");
    /* #56: a held source switch replaced by a newer local play un-marks its Working Mode row */
    hidden_reset(); hstatus(&play);
    { lh_intent sm = { .kind = LH_SOURCE_MODE, .pos = 0 }, pl = { .kind = LH_PLAYLIST, .id = 43, .pos = 1 }; int was = source_cancels;
      CHECK(lh_gate(&sm) == 0 && source_cancels == was, "a held source switch keeps its row switching");
      CHECK(lh_gate(&pl) == 0 && source_cancels == was + 1, "#56: a newer local play un-marks the replaced source switch");
      respond(1, true, true, NULL, &play); hstatus(&stopped); }

    /* refused Stop */
    hidden_reset(); hstatus(&play); t0 = toasts;
    lh_intent c = { .kind = LH_JUMP, .pos = 4 };
    lh_gate(&c); respond(1, true, false, "stale_playback", &play); hstatus(&stopped);
    CHECK(ran_count == 0 && !lh_pending() && toasts > t0, "refused Stop: dropped with a message");
    /* stale: another playback generation appears */
    hidden_reset(); hstatus(&play);
    lh_gate(&c); respond(1, true, true, NULL, &play);
    cat_state other = idle; playback(&other, "stopped", 8, false); hstatus(&other);
    CHECK(ran_count == 0 && !lh_pending(), "a different playback generation cancels");
    /* ambiguous: a lost poll */
    hidden_reset(); hstatus(&play);
    lh_gate(&c); respond(1, true, true, NULL, &play);
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "request_timeout", NULL); hstatus(&stopped);
    CHECK(ran_count == 0 && !lh_pending(), "a lost poll cancels");
    /* changed instance */
    hidden_reset(); hstatus(&play);
    lh_gate(&c); respond(1, true, true, NULL, &play);
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL);
    snprintf(fake_instance, sizeof fake_instance, "fedcba9876543210fedcba9876543210");
    fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL); hstatus(&stopped);
    CHECK(ran_count == 0 && !lh_pending(), "a restarted native cancels");
    snprintf(fake_instance, sizeof fake_instance, "0123456789abcdef0123456789abcdef");
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    /* deadline */
    hidden_reset(); hstatus(&play);
    lh_gate(&c); respond(1, true, true, NULL, &play);
    for(int i = 0; i < 15; i++) hstatus(&play);
    CHECK(ran_count == 0 && !lh_pending(), "15 s without a settled stop cancels");
    /* a newer Spotify choice cancels the local intent */
    spotify_catalog_visibility(true); respond(1, true, false, NULL, NULL); status(&play);
    hidden_reset(); hstatus(&play);
    lh_gate(&c); respond(1, true, true, NULL, &play);
    release_cancel("Local play canceled");   /* what start_select does first */
    hstatus(&stopped);
    CHECK(ran_count == 0 && !lh_pending(), "a newer Spotify Select cancels the local intent");

    /* unreachable native: refuse, never fall back to stock */
    hidden_reset(); hstatus(&play);
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "request_timeout", NULL);
    for(int i = 0; i < 5; i++) { fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "request_timeout", NULL); }
    CHECK(spotify_owns_audio() && spotify_transport(SPOTIFY_TOGGLE) == -1 && !strcmp(home_np.artist, PRODUCT_NAME " isn't responding"), "hung native: still owned, refused, said (%s)", home_np.artist);
    lh_intent d = { .kind = LH_LIST, .list_type = 1, .pos = 1 }; t0 = toasts;
    CHECK(lh_gate(&d) == 0 && !lh_pending() && toasts > t0, "local play refused while native is unreachable");
    /* review: an absent/refused socket for well past 3 s proves nothing about the old Player: still held */
    for(int i = 0; i < 8; i++) { fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL); }
    t0 = toasts;
    CHECK(spotify_owns_audio() && lh_gate(&d) == 0 && !lh_pending() && toasts > t0 && spotify_transport(SPOTIFY_TOGGLE) == -1,
          "observed playing, then catalog_unavailable for 8.8 s: local and stock fallback stay refused");
    fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);   /* INFO: same native answers again */
    hstatus(&idle);
    CHECK(!spotify_owns_audio() && lh_gate(&d) == 1, "a valid idle status from native releases; local plays directly");
    /* a failed Player is held (its flags may be stale), refused truthfully, never handed to local */
    cat_state broke = idle; playback(&broke, "failed", 7, false); broke.playback.failed = true;
    hstatus(&broke);
    /* the local tap is answered once, where it was made, in neutral words: no Spotify error over the firmware screens */
    CHECK(spotify_owns_audio() && lh_gate(&d) == 0 && !lh_pending() && !strcmp(last_toast, LOCAL_RETRY), "failed native: local refused, neutral words (%s)", last_toast);
    t0 = toasts;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == -1 && toasts == t0 && !notice[0], "failed native: Home toggle refused, no popup over Home, nothing kept");
    for(int i = 0; i < 5; i++) { fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL); }
    CHECK(spotify_owns_audio(), "failed then unreachable: still held");
    fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    snprintf(fake_instance, sizeof fake_instance, "fedcba9876543210fedcba9876543210");   /* a new native, idle */
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    hstatus(&idle);
    CHECK(!spotify_owns_audio() && lh_gate(&d) == 1, "a new idle native releases");
    snprintf(fake_instance, sizeof fake_instance, "0123456789abcdef0123456789abcdef");
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    hstatus(&idle);

    /* natural end: released for local, Home keeps Spotify's stopped state until a local play */
    hidden_reset(); hstatus(&play);
    cat_state ended = idle; playback(&ended, "ended", 7, false); ended.playback.join_complete = true;
    hstatus(&ended);
    CHECK(!spotify_owns_audio() && spotify_home_source() && !home_np.playing && !strcmp(home_np.artist, "Track ended"), "ended: Home shows Spotify ended, not owned");
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == -1, "Home play after the end does not poke the stock player");
    CHECK(lh_gate(&d) == 1, "local explicit play works after the end");
    int resync = resyncs; spotify_note_local_play(); hstatus(&ended);
    CHECK(!spotify_home_source() && resyncs == resync + 1, "a local play returns Home to the stock player");

    /* failed playback keeps rows: an explicit tap retries, nothing automatic */
    spotify_catalog_visibility(true); respond(1, true, false, NULL, NULL);
    cat_state failed = idle; playback(&failed, "failed", 9, false); failed.playback.failed = true; snprintf(failed.error, sizeof failed.error, "playback_failed");
    snprintf(failed.phase, sizeof failed.phase, "error");
    view = VIEW_LIST; root_kind = ROOT_LIKED; status(&failed); status(&failed);
    scene("L12-failed-retry");
    CHECK(shown(rows[0]) && !lv_obj_has_state(rows[0], LV_STATE_DISABLED) && strstr(text(note_label), "retry") && !shown(retry_row), "rows stay with a retry note");
    before = sent_count; click(rows[1]);
    CHECK(sent[before] == CAT_SELECT && sent_index[before] == 1 && count_sent(CAT_LOGOUT, before) == 0, "explicit retry is a Select, no sign-out");
    respond(1, true, false, "playback_busy", &failed);
    CHECK(count_sent(CAT_SELECT, before) == 1, "a refused retry is not repeated");
    status(&failed); status(&failed); CHECK(count_sent(CAT_SELECT, before) == 1, "no automatic retry");
    before = sent_count; click(rows[1]); respond(1, true, true, NULL, &failed);
    cat_state again = idle; playback(&again, "playing", 14, true); status(&again);   /* generation skipped 9 -> 14 */
    CHECK(now_bound && now_generation == 14 && view == VIEW_PLAYING, "the retry binds to the new (skipping) playback generation (sent %d bound %d gen %llu view %d known %d)",
          count_sent(CAT_SELECT, before), now_bound, (unsigned long long)now_generation, (int)view, now_known);
    /* that track fails while Now Playing is open and its row is still the current page: one Try again re-selects that
     * same row; nothing is sent automatically */
    cat_state failed2 = failed; failed2.playback.generation = 14; status(&failed2); status(&failed2);
    view = VIEW_PLAYING; render(); scene("N8-failed-try-again");
    CHECK(shown(now_retry) && !shown(now_back) && !shown(pause_button), "Try again on Now Playing");
    before = sent_count; status(&failed2); CHECK(count_sent(CAT_SELECT, before) == 0, "no automatic retry from Now Playing");
    before = sent_count; click(now_retry); CHECK(sent[before] == CAT_SELECT && sent_index[before] == 1, "Try again is the same row Select");
    respond(1, true, true, NULL, &failed2); status(&again);
    /* that generation fails again: it is not the new Select's failure, so nothing is named and only the way back is offered */
    cat_state moved = failed2; moved.generation++; status(&moved); view = VIEW_PLAYING; render();
    CHECK(!now_known && !shown(now_retry) && shown(now_back), "an unnamed failure offers the way back, not a retry");
    status(&again);

    /* native truthful failure: the old Player's sink/load/control flags all still set, current catalog */
    cat_state stuck = idle; playback(&stuck, "failed", 20, true); stuck.playback.failed = true;
    stuck.playback.control_pending = stuck.playback.load_pending = true; snprintf(stuck.error, sizeof stuck.error, "playback_failed");
    snprintf(stuck.phase, sizeof stuck.phase, "error");
    view = VIEW_LIST; root_kind = ROOT_LIKED; status(&stuck); status(&stuck);
    CHECK(!lv_obj_has_state(rows[3], LV_STATE_DISABLED), "failed with old flags set: the row stays tappable");
    before = sent_count; click(rows[3]);
    CHECK(count_sent(CAT_SELECT, before) == 1 && sent_index[sent_count - 1] == 3, "exactly one explicit Select");
    respond(1, true, false, "playback_busy", &stuck);
    for(int i = 0; i < 4; i++) status(&stuck);
    CHECK(count_sent(CAT_SELECT, before) == 1 && count_sent(CAT_STOP, before) == 0, "refused (queued control): no automatic Select or Stop");
    lh_intent e = { .kind = LH_LIST, .list_type = 1, .pos = 1 };
    CHECK(spotify_owns_audio() && lh_gate(&e) == 0 && !lh_pending() && !strcmp(last_toast, LOCAL_RETRY), "local hand-off still refused");
    /* output flags without a grant: an account change is not output retirement */
    cat_state nogrant = idle; nogrant.grant_present = false; nogrant.count = 0; snprintf(nogrant.phase, sizeof nogrant.phase, "signed_in");
    playback(&nogrant, "stopped", 21, true);
    status(&nogrant);
    CHECK(spotify_owns_audio() && lh_gate(&e) == 0, "grant=false with the sink running: still held");
    cat_state quiet = nogrant; playback(&quiet, "stopped", 21, false); status(&quiet);
    CHECK(!spotify_owns_audio() && lh_gate(&e) == 1, "stopped, sink off, nothing pending: released");
    spotify_catalog_visibility(true); status(&idle);

    /* local music playing when a Spotify song is chosen: one pause, Select after it is observed stopped */
    cat_state still = idle; status(&still); view = VIEW_LIST; render(); status(&still);
    local_playing = true; int pauses = local_pauses; before = sent_count;
    click(rows[2]);
    CHECK(local_pauses == pauses + 1 && count_sent(CAT_SELECT, before) == 0, "local paused once, no Select yet");
    fake_now += 600; tick(NULL); click(rows[2]);
    CHECK(local_pauses == pauses + 1 && count_sent(CAT_SELECT, before) == 0, "still playing: wait, no second pause");
    local_playing = false; fake_now += 100; tick(NULL);
    CHECK(count_sent(CAT_SELECT, before) == 1 && sent_index[sent_count - 1] == 2, "Select once local is observed stopped");
    respond(1, true, false, "playback_busy", &still); status(&still);
    local_playing = true; before = sent_count; click(rows[2]); fake_now += 4100; tick(NULL); tick(NULL);
    CHECK(count_sent(CAT_SELECT, before) == 0 && !lp.active, "local never stops: canceled, no Select");
    local_playing = false; source_ok = false; before = sent_count; click(rows[2]);
    CHECK(count_sent(CAT_SELECT, before) == 0, "another DISC source: Spotify Select refused");
    source_ok = true;

    /* review P2: a cover failure must not suppress a different native's cover with the same counters */
    fake_art = true; snprintf(fake_instance, sizeof fake_instance, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state cover = idle; playback(&cover, "playing", 30, true); with_art(&cover, 6, 0x500, -1, 30, 0xabc);
    status(&cover); playing_return = VIEW_LIST; view = VIEW_PLAYING; render();
    CHECK(art_job.active && art_job.now, "cover asked");
    answer(SPOTIFY_ART_FAILED, 148, NULL); status(&cover);
    CHECK(!art_job.active, "failed cover not retried");
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "request_timeout", NULL); fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    status(&cover); view = VIEW_PLAYING; render();
    CHECK(!art_job.active, "same instance re-pinned after a hiccup: still not retried");
    snprintf(fake_instance, sizeof fake_instance, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state restarted = cover; art_id(restarted.art.now.image_id, 0xdef);   /* same epoch and playback generation, other handle */
    status(&restarted); view = VIEW_PLAYING; render();
    CHECK(art_job.active && art_job.now && !strcmp(art_job.image_id, restarted.art.now.image_id), "a restarted native's cover is asked for despite equal counters (job %d now %d np %d usable %d failed %d valid %d inst %s)", art_job.active, art_job.now, art_np, art_usable(), art_now_ref() ? art_failed_match(true, art_now_ref()) : -1, valid, client.native_instance);
    {
        /* even without the reset, the failure table compares the instance */
        snprintf(art_failed[0].instance, sizeof art_failed[0].instance, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"); art_failed[0].used = art_failed[0].now = art_failed[0].wide = true;
        art_failed[0].epoch = 6; art_failed[0].playback_generation = 30;
        CHECK(!art_failed_match(true, &restarted.art.now), "a failure recorded for another instance never matches");
    }
    snprintf(fake_instance, sizeof fake_instance, "0123456789abcdef0123456789abcdef"); fake_art = false;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    status(&idle); view = VIEW_HOME; render();
}
/* ---------------- one full pass at a font size ---------------- */
/* ---------------- native queue (spotify-queue/CONTRACT.md): identity, next/previous, natural progression ---------------- */
static cat_queue qview(const char *kind, uint64_t generation, const char *title, bool next, bool previous, bool pending, bool autoplay) {
    cat_queue q; memset(&q, 0, sizeof q); q.enabled = true; q.epoch = 2; snprintf(q.kind, sizeof q.kind, "%s", kind); q.generation = generation;
    q.can_next = next; q.can_previous = previous; q.pending = pending; q.auto_enabled = autoplay;
    if(title) { q.has_current = true; snprintf(q.title, sizeof q.title, "%s", title); snprintf(q.artist, sizeof q.artist, "Queue Band"); }
    return q;
}
/* one poll: STATUS answered, then the chained queue_status answered with q */
static void qpoll(const cat_state *s, const cat_queue *q, bool hidden_poll) {
    fake_now += poll_gap(hidden_poll ? 1100 : 600); tick(NULL); respond(1, true, false, NULL, s);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS, "queue_status chained after STATUS");
    fake_queue = *q; respond(1, true, false, NULL, NULL);
}
/* ---- a real pointer on the ring (#43): presses at 9 and 12 o'clock are shared with the back swipe and the pull-down ---- */
static lv_point_t finger; static bool finger_down;
static void finger_read(lv_indev_t *indev, lv_indev_data_t *data) { (void)indev; data->point = finger; data->state = finger_down ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED; }
static lv_indev_t *finger_dev;
static bool finger_scrubbed;   /* the ring took it at any moment of the gesture */
static void finger_to(int x, int y) { finger = (lv_point_t){ x, y }; finger_down = true; fake_now += 10; lv_indev_read(finger_dev); finger_scrubbed |= spotify_scrubbing(); }
static void finger_up_unseen(void) { finger_down = false; fake_now += 10; lv_indev_read(finger_dev); }
static void finger_up(void) { finger_up_unseen(); spotify_scrub_release(); }   /* as main.c: LVGL first, then the release edge */
static void press_forgotten(void) { lv_obj_add_state(back_button, LV_STATE_DISABLED); lv_obj_remove_state(back_button, LV_STATE_DISABLED); }   /* LVGL drops the pressed object */
static lv_point_t on_ring(int degrees) { double a = degrees * M_PI / 180; return (lv_point_t){ (int)lround(180 + 164 * sin(a)), (int)lround(180 - 164 * cos(a)) }; }   /* clockwise from 12 */
static void finger_line(lv_point_t from, lv_point_t to) { finger_scrubbed = false; for(int i = 0; i <= 14; i++) finger_to(from.x + (to.x - from.x) * i / 14, from.y + (to.y - from.y) * i / 14); }
static void finger_round(int from, int to) { finger_scrubbed = false; for(int d = from, step = to > from ? 3 : -3; (to - d) * step >= 0; d += step) { lv_point_t p = on_ring((d + 720) % 360); finger_to(p.x, p.y); } }
static void ring_settled(const cat_state *play, const cat_queue *qp) {   /* the seek answered, its hold over */
    while(cat_busy(&client)) { if(client.command == CAT_QUEUE_STATUS) { fake_queue = *qp; respond(1, true, false, NULL, NULL); } else respond(1, true, true, NULL, play); }
    seek_hold_until = 0; qpoll(play, qp, false);
}
static void ring_pointer_flows(const cat_state *play, const cat_queue *qp) {
    finger_dev = lv_indev_create(); lv_indev_set_type(finger_dev, LV_INDEV_TYPE_POINTER); lv_indev_set_read_cb(finger_dev, finger_read); lv_indev_set_mode(finger_dev, LV_INDEV_MODE_EVENT);
    int32_t was = lv_arc_get_value(now_ring); int before;
    static const struct { lv_point_t from, to; const char *what; } swipes[] = {
        { { 12, 180 }, { 190, 180 }, "back swipe from 9 o'clock" }, { { 24, 120 }, { 200, 120 }, "level back swipe above it" }, { { 24, 240 }, { 200, 240 }, "level back swipe below it" },
        { { 60, 65 }, { 220, 65 }, "level back swipe from the strip's top corner" }, { { 146, 20 }, { 146, 178 }, "pull-down beside the chevron" },
        { { 120, 28 }, { 120, 180 }, "pull-down left of it" }, { { 240, 28 }, { 240, 180 }, "pull-down right of it" } };
    for(unsigned i = 0; i < sizeof swipes / sizeof *swipes; i++) {
        before = sent_count; finger_line(swipes[i].from, swipes[i].to);
        CHECK(!finger_scrubbed && lv_arc_get_value(now_ring) == was, "#43: a %s is not a scrub (value %d, was %d)", swipes[i].what, (int)lv_arc_get_value(now_ring), (int)was);
        finger_up();
        CHECK(count_sent(CAT_SEEK, before) == 0 && lv_arc_get_value(now_ring) == was && view == VIEW_PLAYING, "#43: a %s seeks nothing", swipes[i].what);
    }
    /* a tap, with this panel's wobble, in either strip */
    static const lv_point_t taps[][2] = { { { 16, 180 }, { 26, 184 } }, { { 146, 20 }, { 152, 30 } } };
    for(unsigned i = 0; i < 2; i++) {
        before = sent_count; finger_line(taps[i][0], taps[i][1]); finger_up();
        CHECK(!finger_scrubbed && count_sent(CAT_SEEK, before) == 0 && lv_arc_get_value(now_ring) == was, "#43: a tap in strip %u does nothing", i);
    }
    /* along the ring from the same strips: one scrub, one seek, to where the finger lifted (225 s round the glass) */
    static const struct { int from, to; uint32_t least, most; const char *what; } drags[] = {
        { 270, 320, 195000, 205000, "up from 9 o'clock" }, { 270, 220, 132000, 143000, "down from 9 o'clock" }, { 14, 60, 33000, 42000, "right from 12 o'clock" },
        { 330, 420, 224999, 224999, "past 12 o'clock: held at the end" }, { 40, -60, 0, 0, "back past 12 o'clock: held at the start" },
        { 100, 180, 108000, 117000, "from 3 o'clock, outside the strips" } };
    for(unsigned i = 0; i < sizeof drags / sizeof *drags; i++) {
        before = sent_count; finger_round(drags[i].from, drags[i].to);
        CHECK(finger_scrubbed && spotify_scrubbing() && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 8, "#43: a drag %s scrubs", drags[i].what);
        finger_up();
        CHECK(!spotify_scrubbing() && count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= drags[i].least && sent_offset[before] <= drags[i].most,
              "#43: a drag %s seeks once (%d, to %u)", drags[i].what, count_sent(CAT_SEEK, before), (unsigned)sent_offset[before]);
        ring_settled(play, qp);
    }
    /* past 12 and back again in one drag: the finger has the ring again */
    before = sent_count; finger_round(330, 390); finger_round(390, 300); finger_up();
    CHECK(count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= 183000 && sent_offset[before] <= 193000, "#43: back over 12 o'clock the ring follows again (%u)", (unsigned)sent_offset[before]);
    ring_settled(play, qp);
    /* the finger-down look: the thick ring and its knob, inside the glass */
    finger_round(100, 70); scene("V12-seek-pressed");
    CHECK(spotify_scrubbing() && lv_obj_get_style_bg_opa(now_ring, LV_PART_KNOB) == LV_OPA_COVER && !strcmp(text(now_time), "0:43 / 3:45"), "#43: finger down: knob, thick ring, its time (%s)", text(now_time));
    { double a = 70 * M_PI / 180, fx = 180 + 166 * sin(a), fy = 180 - 166 * cos(a);   /* the knob: a disc under the finger */
      int white = 0, x1 = 360, x2 = 0, y1 = 360, y2 = 0;
      for(int y = (int)fy - 16; y <= fy + 16; y++) for(int x = (int)fx - 16; x <= fx + 16; x++) {
          const uint8_t *p = frame + (y * 360 + x) * 4; if(p[0] <= 200 || p[1] <= 200 || p[2] <= 200) continue;
          white++; x1 = LV_MIN(x1, x); x2 = LV_MAX(x2, x); y1 = LV_MIN(y1, y); y2 = LV_MAX(y2, y); }
      int w = x2 - x1 + 1, h = y2 - y1 + 1;
      CHECK(w == h && w >= 14 && white * 100 < w * h * 85 && hypot((x1 + x2) / 2.0 - fx, (y1 + y2) / 2.0 - fy) <= 4, "#43: a round knob is drawn where the finger is (%dx%d, %d white px)", w, h, white); }
    finger_up(); ring_settled(play, qp);
    /* native takes no seek (a Pause pending): the ring is still under the finger, and stays where the song is */
    cat_state held = *play; held.playback.control_pending = true; qpoll(&held, qp, false); was = lv_arc_get_value(now_ring);
    CHECK(!can_seek() && lv_obj_has_flag(now_ring, LV_OBJ_FLAG_CLICKABLE), "#43: a pending Pause: no seek, the ring still takes presses");
    static const struct { lv_point_t from, to; const char *what; } idle[] = {
        { { 12, 180 }, { 190, 180 }, "back swipe" }, { { 146, 20 }, { 146, 178 }, "pull-down" }, { { 16, 180 }, { 18, 182 }, "tap at 9 o'clock" },
        { { 146, 20 }, { 148, 22 }, "tap at 12 o'clock" }, { { 340, 180 }, { 330, 240 }, "drag at 3 o'clock" } };
    for(unsigned i = 0; i < sizeof idle / sizeof *idle; i++) {
        before = sent_count; finger_line(idle[i].from, idle[i].to); int32_t under = lv_arc_get_value(now_ring); finger_up();
        CHECK(!finger_scrubbed && under == was && lv_arc_get_value(now_ring) == was && count_sent(CAT_SEEK, before) == 0, "#43: seeking unavailable: a %s leaves the ring at %d (%d, then %d)", idle[i].what, (int)was, (int)under, (int)lv_arc_get_value(now_ring));
    }
    /* a poll under a refused finger: the ring goes on with the song, not back to where the press found it */
    finger_to(16, 180); finger_to(40, 180); held.playback.position_ms = 150000; qpoll(&held, qp, false); int32_t later = lv_arc_get_value(now_ring);
    finger_to(60, 180); finger_up(); CHECK(later == 666 && lv_arc_get_value(now_ring) == later, "#43: a poll moves the ring under a refused press (%d, %d)", (int)later, (int)lv_arc_get_value(now_ring));
    qpoll(play, qp, false);
    /* seeking goes away mid-drag with another track: the finger still down moves nothing more */
    { cat_state other = *play; other.playback.generation++; other.playback.position_ms = 1000; cat_queue qo = *qp; qo.generation = other.playback.generation;
      finger_round(100, 160); qpoll(&other, &qo, false); int32_t start = lv_arc_get_value(now_ring);
      before = sent_count; finger_round(160, 250); int32_t under = lv_arc_get_value(now_ring); finger_up();
      CHECK(!finger_scrubbed && start == 4 && under == start && lv_arc_get_value(now_ring) == start && count_sent(CAT_SEEK, before) == 0, "#43: a cancelled scrub's finger leaves the next song's ring alone (%d, %d)", (int)start, (int)under);
      qpoll(play, qp, false); }
    before = sent_count; finger_round(100, 160); finger_up(); CHECK(count_sent(CAT_SEEK, before) == 1, "#43: the next press scrubs again"); ring_settled(play, qp);
    /* LVGL forgets the pressed object whenever some widget is disabled, with no PRESS_LOST, and presses the ring anew on the
     * next read. However the finger then lifts, the scrub must not outlive it: main.c stands down while one lasts */
#define RING_AT_REST (!spotify_scrubbing() && !scrubbing && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 4 && lv_obj_get_style_arc_width(now_ring, LV_PART_MAIN) == 4 \
                      && lv_obj_get_style_bg_opa(now_ring, LV_PART_KNOB) == LV_OPA_TRANSP)
    was = lv_arc_get_value(now_ring);
    /* A: a poll mid-drag brings a pending control: no seek is possible any more */
    held = *play; held.playback.control_pending = true;
    before = sent_count; finger_round(90, 120); CHECK(spotify_scrubbing(), "#43 re-press: a drag from 3 o'clock scrubs");
    qpoll(&held, qp, false); finger_round(120, 160); finger_up();
    CHECK(RING_AT_REST && lv_arc_get_value(now_ring) == was && count_sent(CAT_SEEK, before) == 0, "#43 re-press: a control pending mid-drag ends the scrub (scrubbing %d, value %d, was %d)", scrubbing, (int)lv_arc_get_value(now_ring), (int)was);
    qpoll(play, qp, false); CHECK(RING_AT_REST && !strcmp(text(now_time), "1:23 / 3:45"), "#43 re-press: the time is the song's again (%s)", text(now_time));
    /* B: an unrelated button is disabled while the finger is outside, then inside, the 9 o'clock strip: one scrub, one seek */
    static const int reset_at[] = { 200, 270 };
    for(unsigned i = 0; i < 2; i++) {
        before = sent_count; finger_round(180, reset_at[i]); lv_obj_add_state(back_button, LV_STATE_DISABLED); lv_obj_remove_state(back_button, LV_STATE_DISABLED);
        finger_round(reset_at[i] + 3, 300); CHECK(finger_scrubbed && spotify_scrubbing(), "#43 re-press at %d: still the same scrub", reset_at[i]); finger_up();
        CHECK(RING_AT_REST && count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= 183000 && sent_offset[before] <= 189000, "#43 re-press at %d: seeks once, on release (%d, %u)", reset_at[i], count_sent(CAT_SEEK, before), (unsigned)sent_offset[before]);
        ring_settled(play, qp);
    }
    /* and lifted there, barely moved since: the drag before it counts */
    before = sent_count; finger_round(180, 270); lv_obj_add_state(back_button, LV_STATE_DISABLED); lv_obj_remove_state(back_button, LV_STATE_DISABLED);
    finger_round(270, 273); finger_up();
    CHECK(RING_AT_REST && count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= 167000 && sent_offset[before] <= 173000, "#43 re-press in the strip, then lifted: the scrub ends and seeks once (scrubbing %d, %d, %u)", scrubbing, count_sent(CAT_SEEK, before), (unsigned)sent_offset[before]);
    ring_settled(play, qp);
    /* C: the finger lifts before LVGL presses again: no event reaches the ring. main.c's release edge ends the scrub; the
     * next poll would too */
    for(int poll = 1; poll >= 0; poll--) {
        before = sent_count; finger_round(90, 120); lv_obj_add_state(back_button, LV_STATE_DISABLED); lv_obj_remove_state(back_button, LV_STATE_DISABLED); if(poll) finger_up_unseen(); else finger_up();
        CHECK(!spotify_scrubbing() && (poll || RING_AT_REST), "#43 re-press: a lifted finger does not hold the gestures");
        if(poll) { qpoll(play, qp, false); CHECK(RING_AT_REST && lv_arc_get_value(now_ring) == was && !strcmp(text(now_time), "1:23 / 3:45"), "#43 re-press: lifted unseen, the next poll ends the scrub"); }
        /* D: or another touch comes first: it is its own press, and a tap */
        else { finger_to(on_ring(200).x, on_ring(200).y); finger_up(); CHECK(RING_AT_REST && lv_arc_get_value(now_ring) == was, "#43 re-press: a tap elsewhere is not the old drag (%d)", (int)lv_arc_get_value(now_ring)); }
        CHECK(count_sent(CAT_SEEK, before) == 0, "#43 re-press: and seeks nothing");
    }
    qpoll(play, qp, false);
    /* E: the finger has slid inward off the ring, over a button or none, when LVGL drops it. Untouched it seeks once; after
     * the drop the touch is over: nothing under the finger is pressed, not even one enabled again before the lift */
    static const struct { lv_point_t at; lv_obj_t **under; } inward[] = {
        { { 180, 284 }, &pause_button }, { { 240, 284 }, &next_button }, { { 120, 284 }, &prev_button }, { { 180, 180 }, NULL }, { { 180, 110 }, NULL }, { { 180, 240 }, NULL } };
    was = lv_arc_get_value(now_ring);
    for(unsigned i = 0; i < sizeof inward / sizeof *inward; i++) for(int drop = 0; drop < 3; drop++) {
        lv_point_t to = inward[i].at; lv_obj_t *under = inward[i].under ? *inward[i].under : NULL;
        if(drop == 2 && !under) continue;
        before = sent_count; finger_round(100, 160); finger_line(on_ring(160), to);
        CHECK(spotify_scrubbing() && (!under || lv_obj_hit_test(under, &to)), "#43 inward %u: still a scrub, over its button", i);
        if(drop) press_forgotten();
        if(drop == 2) { lv_obj_add_state(under, LV_STATE_DISABLED); finger_to(to.x + 1, to.y); lv_obj_remove_state(under, LV_STATE_DISABLED); }
        else finger_to(to.x + 1, to.y);
        if(drop == 1) { CHECK(RING_AT_REST && lv_arc_get_value(now_ring) == was, "#43 inward %u: dropped, the scrub ends at once", i); finger_to(to.x + 2, to.y); }
        finger_up();
        CHECK(RING_AT_REST && (!under || !lv_obj_has_state(under, LV_STATE_PRESSED)), "#43 inward %u/%d: at rest after the lift", i, drop);
        CHECK(sent_count - before == !drop && count_sent(CAT_SEEK, before) == !drop && view == VIEW_PLAYING, "#43 inward %u/%d: %s (%d sent)", i, drop, drop ? "nothing is sent" : "one seek", sent_count - before);
        if(!drop) ring_settled(play, qp); else { qpoll(play, qp, false); was = lv_arc_get_value(now_ring); }
        if(under && drop) { before = sent_count; finger_to(to.x, to.y); finger_up(); CHECK(sent_count == before + 1 && count_sent(CAT_SEEK, before) == 0, "#43 inward %u/%d: the next tap there works", i, drop);
            memset(&pending, 0, sizeof pending); ring_settled(play, qp); }
    }
    /* G: the same for a press that never became a scrub: refused (a control pending when it began), handed to the pull-down, or
     * still offered in a strip. The drop is an ordinary queue poll that takes Previous away, or an injected one */
    { cat_queue no_prev = *qp; no_prev.can_previous = false; const cat_queue *polls[] = { &no_prev, NULL };
      lv_obj_t *buttons[] = { pause_button, next_button, prev_button }; static const lv_point_t over[] = { { 180, 284 }, { 240, 284 }, { 120, 284 } };
      enum { REFUSED, PULLED, OFFERED }; static const char *const kind[] = { "refused", "pull-down", "offered" };
      for(int k = REFUSED; k <= OFFERED; k++) for(unsigned b = 0; b < 3; b++) for(unsigned d = 0; d < 2; d++) for(int late = 0; late < 2; late++) {
          if(b == 2 && polls[d]) continue;   /* Previous itself is what that poll disables */
          lv_point_t to = over[b], strip = b == 1 ? (lv_point_t){ 240, 28 } : (lv_point_t){ 146, 20 };
          if(k == REFUSED) { cat_state wait = *play; wait.playback.control_pending = true; qpoll(&wait, qp, false); finger_round(100, 160); qpoll(play, qp, false); finger_line(on_ring(160), to); }
          else { finger_to(strip.x, strip.y); if(k == PULLED) finger_line(strip, to); }
          CHECK(strip_press == (k == OFFERED ? STRIP_OFFERED : STRIP_REFUSED) && !spotify_scrubbing() && lv_obj_hit_test(buttons[b], &to), "#43 %s %u: not a scrub", kind[k], b);
          if(polls[d]) qpoll(play, polls[d], false); else press_forgotten();
          if(late) { lv_obj_add_state(buttons[b], LV_STATE_DISABLED); finger_to(to.x + 1, to.y); lv_obj_remove_state(buttons[b], LV_STATE_DISABLED); }
          before = sent_count; finger_to(to.x + 1, to.y); CHECK(!spotify_scrubbing(), "#43 %s %u: main.c's gestures still have the touch", kind[k], b);
          finger_up();
          CHECK(sent_count == before && RING_AT_REST && !lv_obj_has_state(buttons[b], LV_STATE_PRESSED), "#43 %s %u, dropped by %s%s: the lift presses nothing (%d sent, first %d)", kind[k], b, polls[d] ? "a poll" : "hand", late ? ", enabled late" : "", sent_count - before, sent_count > before ? (int)sent[before] : -1);
          memset(&pending, 0, sizeof pending); ring_settled(play, qp);
          before = sent_count; finger_to(to.x, to.y); finger_up(); CHECK(sent_count == before + 1, "#43 %s %u: the next tap there works", kind[k], b);
          memset(&pending, 0, sizeof pending); ring_settled(play, qp);
      }
      /* dropped but still on the ring it is the same touch: refused stays refused, offered is still measured from where it began */
      cat_state wait = *play; wait.playback.control_pending = true; was = lv_arc_get_value(now_ring);
      qpoll(&wait, qp, false); before = sent_count; finger_round(100, 130); qpoll(play, qp, false); press_forgotten(); finger_round(133, 200);
      CHECK(!finger_scrubbed && lv_arc_get_value(now_ring) == was, "#43 refused, pressed anew on the ring: still refused"); finger_up();
      CHECK(count_sent(CAT_SEEK, before) == 0 && RING_AT_REST, "#43 refused, pressed anew on the ring: seeks nothing");
      before = sent_count; finger_to(on_ring(270).x, on_ring(270).y); finger_to(on_ring(273).x, on_ring(273).y); press_forgotten(); finger_to(on_ring(276).x, on_ring(276).y);
      CHECK(strip_press == STRIP_NONE && spotify_scrubbing(), "#43 offered, pressed anew on the ring: 17 px from where it began it is a scrub"); finger_round(279, 320); finger_up();
      CHECK(count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= 195000 && sent_offset[before] <= 205000, "#43 offered, pressed anew on the ring: seeks once"); ring_settled(play, qp);
      /* lifted before LVGL presses again: the next touch is a new one */
      qpoll(&wait, qp, false); finger_round(100, 130); press_forgotten(); finger_up(); qpoll(play, qp, false);
      before = sent_count; finger_round(100, 160); CHECK(spotify_scrubbing(), "#43 refused, lifted unseen: the next drag scrubs"); finger_up(); CHECK(count_sent(CAT_SEEK, before) == 1, "#43 refused, lifted unseen: and seeks"); ring_settled(play, qp); }
    /* F: the read after the drop finds the finger far along the ring (a repaint in between): the same drag, one seek */
    static const int jumps[] = { 12, 26, 40, 90 };
    for(unsigned i = 0; i < 4; i++) {
        before = sent_count; finger_round(100, 160); press_forgotten(); lv_point_t to = on_ring(160 + jumps[i]); finger_to(to.x, to.y); finger_up();
        uint32_t want = (uint32_t)(160 + jumps[i]) * 225000 / 360;
        CHECK(RING_AT_REST && count_sent(CAT_SEEK, before) == 1 && sent_offset[before] + 2000 > want && sent_offset[before] < want + 2000, "#43 jump of %d degrees: seeks once, to the finger (%d, %u)", jumps[i], count_sent(CAT_SEEK, before), (unsigned)sent_offset[before]);
        ring_settled(play, qp);
    }
    /* mirrored gestures: Back starts at the right edge there, and the left edge is plain ring */
    back_right = true; was = lv_arc_get_value(now_ring);
    static const lv_point_t mirrored[][2] = { { { 346, 180 }, { 170, 180 } }, { { 336, 120 }, { 160, 120 } }, { { 336, 240 }, { 160, 240 } }, { { 300, 65 }, { 140, 65 } } };
    for(unsigned i = 0; i < 4; i++) {
        before = sent_count; finger_line(mirrored[i][0], mirrored[i][1]); finger_up();
        CHECK(!finger_scrubbed && lv_arc_get_value(now_ring) == was && count_sent(CAT_SEEK, before) == 0, "#43 mirrored: level back swipe %u from the right is not a scrub", i);
    }
    static const struct { int from, to; uint32_t least, most; } sides[] = { { 90, 140, 82000, 88000 }, { 270, 320, 195000, 205000 } };
    for(unsigned i = 0; i < 2; i++) {
        before = sent_count; finger_to(on_ring(sides[i].from).x, on_ring(sides[i].from).y);
        CHECK(spotify_scrubbing() == (i == 1), "#43 mirrored: only the right edge waits for the drag's direction (%u)", i);
        finger_round(sides[i].from, sides[i].to); finger_up();
        CHECK(count_sent(CAT_SEEK, before) == 1 && sent_offset[before] >= sides[i].least && sent_offset[before] <= sides[i].most, "#43 mirrored: a drag along the ring at %d degrees seeks once (%u)", sides[i].from, (unsigned)sent_offset[before]);
        ring_settled(play, qp);
    }
    back_right = false;
    lv_indev_delete(finger_dev); finger_dev = NULL;
}
/* A v8 native (native/CONTRACT-v8.md): 20-row windows, position/duration in playback. */
/* one poll on a queue-capable native: STATUS, then the chained queue read answered with "no queue" */
static void vstatus(const cat_state *st) {
    status(st);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
}
/* Device ly-h (2026-10-16): the sung line sat at y~250 and neighbours overlapped. The device placed lines from label
 * heights LVGL had not laid out yet (wrapped multi-line labels). Here the centring runs inside a layout pass (LVGL's
 * lv_obj_update_layout is then a no-op), before the new wrapped lines have any layout: the sung line must still end
 * up centred, every line centred horizontally, as tall as its wrapped text, and no two lines may overlap. */
static bool reenter_render;
static void reentrant_render(lv_event_t *e) { (void)e; if(reenter_render) { reenter_render = false; render(); } }
static void lyrics_wrapped(cat_lyrics *ly) {
    static const char *const words[] = { "A first line that is long enough to wrap onto a second line", "Short", "",
        "Telling me (yeah)", "That you really mean it, why try to hide it? Ooh, this one wraps onto three rows", "Talk is cheap, so show me",
        "The last line of the window" };
    static const uint64_t starts[] = { 0, 20000, 40000, 60000, 80000, 95000, 100000 };
    unsigned n = sizeof words / sizeof *words;
    lv_obj_t *probe = lv_obj_create(screen); lv_obj_remove_style_all(probe); lv_obj_move_to_index(probe, 0);
    lv_obj_add_event_cb(probe, reentrant_render, LV_EVENT_SIZE_CHANGED, NULL); lv_obj_update_layout(screen);
    lyrics_forget(); lyr.generation = ly->generation; snprintf(lyr.instance, sizeof lyr.instance, "%s", client.native_instance);
    ly->phase = CAT_LYRICS_AVAILABLE; ly->synced = true; ly->offset = 0; ly->total = n; ly->count = n; ly->has_more = false;
    for(unsigned i = 0; i < n; i++) { ly->lines[i].has_start = true; ly->lines[i].start_ms = starts[i]; snprintf(ly->lines[i].text, sizeof ly->lines[i].text, "%s", words[i]); }
    client.ok = true; lyrics_take(1, fake_now);
    lyrics_anim = false; lyr.current = -1;
    reenter_render = true; lv_obj_set_size(probe, 3, 3); lv_obj_update_layout(screen);
    CHECK(!reenter_render, "lyrics: the probe rendered from inside a layout pass");
    render(); fake_now += 500; render();   /* the next polls */
    scene("V19-lyrics-wrapped");
    CHECK(lyr.current == 4, "lyrics: the wrapped line 5 is sung (%d)", lyr.current);
    if(lyr.current >= 0) {
        lv_area_t sung; lv_obj_get_coords(lyr_labels[lyr.current], &sung); int mid = (sung.y1 + sung.y2) / 2;
        CHECK(mid >= 176 && mid <= 184, "lyrics: the sung wrapped line is centred on the glass (centre y %d) (ly-h)", mid);
    }
    for(unsigned i = 0; i < n; i++) {
        lv_area_t a; lv_obj_get_coords(lyr_labels[i], &a);
        const lv_font_t *f = lv_obj_get_style_text_font(lyr_labels[i], 0); lv_point_t size;
        lv_text_get_size(&size, lv_label_get_text(lyr_labels[i]), f, 0, 0, lv_obj_get_content_width(lyr_labels[i]), LV_TEXT_FLAG_NONE);
        CHECK(lv_area_get_height(&a) >= size.y + 16, "lyrics: line %u is as tall as its wrapped text (%d < %d)", i, (int)lv_area_get_height(&a), (int)size.y + 16);
        CHECK(abs((a.x1 + a.x2 + 1) / 2 - 180) <= 1, "lyrics: line %u is centred horizontally (%d..%d)", i, (int)a.x1, (int)a.x2);
        if(i) { lv_area_t p; lv_obj_get_coords(lyr_labels[i - 1], &p); CHECK(a.y1 > p.y2, "lyrics: line %u does not overlap line %u (%d <= %d)", i, i - 1, (int)a.y1, (int)p.y2); }
    }
    lv_obj_delete(probe); lyrics_anim = true;
}
static void v8_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    cat_state idle = base_state(); with_tracks(&idle, 5, 0, true, NULL); status(&idle);
    if(cat_busy(&client)) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
    fake_queue_cap = true; fake_v8 = true; fake_page = 20;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "v8: re-INFO"); respond(1, true, false, NULL, NULL);
    CHECK(client.page_size == 20 && page_rows() == 20 && client.position_capable, "v8: 20-row windows and position advertised");
    cat_state w1 = base_state(); with_tracks(&w1, 20, 0, true, NULL);
    respond(1, true, false, NULL, &w1); fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL);
    int before = sent_count; click(home_liked); respond(1, true, true, NULL, &w1); vstatus(&w1);
    CHECK(view == VIEW_LIST && sent[before] == CAT_SAVED_TRACKS && !strncmp(text(titles[0]), "Synthetic Track 1 ", 18), "v8: Liked opens on a 20-row window");
    unsigned shown_rows = 0; for(unsigned i = 0; i < CAT_PAGE_MAX; i++) shown_rows += shown(rows[i]);
    CHECK(shown_rows == 20 && !strncmp(text(titles[19]), "Synthetic Track 20", 18), "v8: all 20 rows built and named (%u)", shown_rows);
    scene("V1-liked-20");
    lv_obj_scroll_to_y(list, LV_COORD_MAX, LV_ANIM_OFF); lv_obj_update_layout(screen);
    CHECK(fully_visible(rows[19]), "v8: the 20th row is reachable");
    before = sent_count; user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL);
    CHECK(sent_count == before + 1 && sent[before] == CAT_SAVED_TRACKS && sent_offset[before] == 20 && sent_generation[before] == w1.generation,
          "v8: the end of the window asks for offset 20 with its generation");
    cat_state w2 = base_state(); w2.generation = w1.generation; with_tracks(&w2, 20, 20, true, NULL);
    respond(1, true, true, NULL, &w2); vstatus(&w2); lv_obj_update_layout(screen);
    lv_area_t r0, col; lv_obj_get_coords(rows[0], &r0); lv_obj_get_coords(list, &col);
    CHECK(!strncmp(text(titles[0]), "Synthetic Track 21 ", 19) && shown(previous) && r0.y1 >= col.y1 && r0.y1 <= col.y1 + 8,
          "v8: the next window opens on its first row (y %d, column %d), Previous above", (int)r0.y1, (int)col.y1);
    scene("V2-liked-window-2");
    /* Previous lands on the last row of the earlier window and never bounces forward */
    lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF); before = sent_count; click(previous);
    CHECK(sent[before] == CAT_SAVED_TRACKS && sent_offset[before] == 0, "v8: Previous asks for offset 0");
    cat_state w3 = base_state(); w3.generation = w2.generation; with_tracks(&w3, 20, 0, true, NULL);
    respond(1, true, true, NULL, &w3); vstatus(&w3); lv_obj_update_layout(screen);
    before = sent_count; user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL);
    CHECK(lv_obj_get_scroll_bottom(list) <= 8 && sent_count == before, "v8: back at the end of window 1, no automatic forward");
    /* native position and duration drive the ring (no queue duration needed) */
    cat_state play = w3; playback(&play, "playing", 41, true);
    play.playback.has_position = true; play.playback.position_ms = 83000; play.playback.has_duration = true; play.playback.duration_ms = 225000;
    play.playback.pcm_samples = 88200ull * 90;   /* the raw counter runs ahead; it must not be used */
    cat_queue qp = qview("liked", 41, "Native Position", true, true, false, true);
    forget_now(); qpoll(&play, &qp, false); view = VIEW_PLAYING; render();
    scene("V3-native-position");
    CHECK(shown(now_ring) && !strcmp(text(now_time), "1:23 / 3:45"), "v8: ring and time from native position (%s)", text(now_time));
    /* scrubbing (v8.3 seek): the ring takes a finger, the time follows it, release sends one seek */
    CHECK(lv_obj_has_flag(now_ring, LV_OBJ_FLAG_CLICKABLE), "v8.3: the ring is a scrubber when seek is advertised");
    { lv_point_t cover = { 180, 128 }, title = { 180, 214 }, rim = { 340, 180 }, back = { 20, 180 }, back_hi = { 50, 100 }, pull = { 150, 16 };
      lv_obj_t *on_cover = lv_indev_search_obj(screen, &cover), *on_title = lv_indev_search_obj(screen, &title), *on_rim = lv_indev_search_obj(screen, &rim);
      CHECK(on_cover != now_ring && on_title != now_ring && on_rim == now_ring, "v8.3: only the rim band reaches the ring (#43)");
      CHECK(lv_indev_search_obj(screen, &back) == now_ring && lv_indev_search_obj(screen, &back_hi) == now_ring
            && lv_indev_search_obj(screen, &pull) == now_ring, "#43: the strips at 9 and 12 o'clock reach the ring too, which decides by the drag"); }
    ring_pointer_flows(&play, &qp);
    /* only travel around the circle makes a scrub: a 12 px radial wobble or a 10 px slip is still a tap */
    CHECK(!ring_travelled((lv_point_t){ 340, 180 }, (lv_point_t){ 328, 180 }) && !ring_travelled((lv_point_t){ 340, 180 }, (lv_point_t){ 340, 190 })
          && ring_travelled((lv_point_t){ 340, 180 }, (lv_point_t){ 338, 200 }) && ring_travelled((lv_point_t){ 180, 340 }, (lv_point_t){ 160, 338 }),
          "#43: the scrub threshold counts 16 px along the ring, not radial wobble");
    /* a tap on the rim (no travel) previews nothing and seeks nothing */
    { int32_t was = lv_arc_get_value(now_ring); lv_obj_send_event(now_ring, LV_EVENT_PRESSED, NULL); scrub_moved = false;
      lv_arc_set_value(now_ring, 750); lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL);
      before = sent_count; lv_obj_send_event(now_ring, LV_EVENT_RELEASED, NULL);
      CHECK(sent_count == before && lv_arc_get_value(now_ring) == was && !spotify_scrubbing(), "#43: a rim tap does not seek"); }
    lv_obj_send_event(now_ring, LV_EVENT_PRESSED, NULL);
    CHECK(spotify_scrubbing(), "v8.3: a finger on the ring is a scrub (nav gestures stand down)");
    lv_arc_set_value(now_ring, 500); lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL);
    CHECK(!strcmp(text(now_time), "1:52 / 3:45"), "v8.3: the time follows the finger (%s)", text(now_time));
    qpoll(&play, &qp, false); CHECK(lv_arc_get_value(now_ring) == 500, "v8.3: a poll does not yank the ring from under the finger");
    before = sent_count; lv_obj_send_event(now_ring, LV_EVENT_RELEASED, NULL);
    CHECK(!spotify_scrubbing() && sent[before] == CAT_SEEK && sent_offset[before] == 112500 && sent_generation[before] == 41,
          "v8.3: release seeks once to 1:52.5 for playback 41 (sent %d at %u)", sent[before], sent_offset[before]);
    respond(1, true, true, NULL, &play); if(cat_busy(&client)) { fake_queue = qp; respond(1, true, false, NULL, NULL); }
    qpoll(&play, &qp, false); scene("V13-seek-held");
    CHECK(!strcmp(text(now_time), "1:52 / 3:45"), "v8.3: the display holds the target until native gets there (%s)", text(now_time));
    cat_state there = play; there.playback.position_ms = 113000; qpoll(&there, &qp, false);
    CHECK(!strcmp(text(now_time), "1:53 / 3:45") && !seek_hold_until, "v8.3: native's position takes over once it arrives");
    qpoll(&play, &qp, false);
    /* P2-1: a scrub belongs to the track it started on. The track auto-advances under the finger: the scrub is cancelled at
     * the next poll (thin ring, no knob) and the release seeks nothing */
    { cat_state next_track = play; next_track.playback.generation = 42; next_track.playback.position_ms = 1000;
      cat_queue qn = qview("liked", 42, "The Next Song", true, true, false, true);
      lv_obj_send_event(now_ring, LV_EVENT_PRESSED, NULL); lv_arc_set_value(now_ring, 950); lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL);
      CHECK(spotify_scrubbing() && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 8, "P2-1: scrubbing, thick ring");
      qpoll(&next_track, &qn, false);
      CHECK(!spotify_scrubbing() && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 4 && lv_obj_get_style_arc_width(now_ring, LV_PART_MAIN) == 4
            && lv_obj_get_style_bg_opa(now_ring, LV_PART_KNOB) == LV_OPA_TRANSP, "P2-1: another track under the finger ends the scrub, ring restored");
      before = sent_count; lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL); lv_obj_send_event(now_ring, LV_EVENT_RELEASED, NULL);
      CHECK(count_sent(CAT_SEEK, before) == 0, "P2-1: the release after a track change seeks nothing");
      /* the same between two polls: the event itself sees the new generation */
      qpoll(&play, &qp, false);
      lv_obj_send_event(now_ring, LV_EVENT_PRESSED, NULL); client.state.playback.generation = 42;
      lv_arc_set_value(now_ring, 900); lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL);
      before = sent_count; lv_obj_send_event(now_ring, LV_EVENT_RELEASED, NULL);
      CHECK(!spotify_scrubbing() && count_sent(CAT_SEEK, before) == 0 && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 4,
            "P2-1: a generation change seen by the drag itself cancels the scrub");
      qpoll(&play, &qp, false);
      /* the length becomes unknown mid-scrub: the ring hides and is left thin, without a knob */
      cat_state lost = play; lost.playback.has_duration = false; cat_queue qnd = qp; qnd.has_duration = false;
      lv_obj_send_event(now_ring, LV_EVENT_PRESSED, NULL); lv_arc_set_value(now_ring, 300); lv_obj_send_event(now_ring, LV_EVENT_VALUE_CHANGED, NULL);
      qpoll(&lost, &qnd, false);
      CHECK(!spotify_scrubbing() && !shown(now_ring) && lv_obj_get_style_arc_width(now_ring, LV_PART_INDICATOR) == 4
            && lv_obj_get_style_bg_opa(now_ring, LV_PART_KNOB) == LV_OPA_TRANSP, "P2-1: an unknown length ends the scrub and restores the ring");
      before = sent_count; lv_obj_send_event(now_ring, LV_EVENT_RELEASED, NULL);
      CHECK(count_sent(CAT_SEEK, before) == 0, "P2-1: no seek without a length");
      qpoll(&play, &qp, false);
      CHECK(shown(now_ring) && !strcmp(text(now_time), "1:23 / 3:45"), "P2-1: the ring returns with native's numbers (%s)", text(now_time)); }
    /* lyrics (v8.3): the microphone opens them; native's lines, the sung one centred and bright, the credit shown */
    CHECK(shown(lyrics_button), "v8.3: a lyrics button beside the title");
    while(cat_busy(&client)) { if(client.command == CAT_QUEUE_STATUS) { fake_queue = qp; respond(1, true, false, NULL, NULL); } else respond(1, true, false, NULL, &play); }
    before = sent_count; click(lyrics_button);
    CHECK(view == VIEW_LYRICS && sent[before] == CAT_LYRICS && sent_offset[before] == 0 && sent_generation[before] == 41, "v8.3: lyrics asked for playback 41 from line 0");
    cat_lyrics *ly = &client.lyrics; memset(ly, 0, sizeof *ly); ly->present = true; ly->generation = 41; ly->phase = CAT_LYRICS_LOADING;
    snprintf(ly->instance, sizeof ly->instance, "%s", client.native_instance);
    respond(1, true, false, NULL, NULL); scene("V14-lyrics-loading");
    CHECK(shown(lyr_state) && !strcmp(text(lyr_state), "Loading lyrics..."), "v8.3: loading says so");
    fake_now += 900; before = sent_count; tick(NULL); if(cat_busy(&client) && client.command == CAT_STATUS) { respond(1, true, false, NULL, &play); }
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = qp; respond(1, true, false, NULL, NULL); }
    CHECK(count_sent(CAT_LYRICS, before) == 1, "v8.3: a loading answer is polled again");
    ly->phase = CAT_LYRICS_AVAILABLE; ly->synced = true; ly->offset = 0; ly->total = 3; ly->count = 3; ly->has_more = false;
    snprintf(ly->provider, sizeof ly->provider, "Musixmatch");
    const char *words[3] = { "The first line of a synthetic song", "The second line, sung now", "A third line that comes later" };
    uint64_t starts[3] = { 0, 80000, 90000 };
    for(int i = 0; i < 3; i++) { ly->lines[i].has_start = true; ly->lines[i].start_ms = starts[i]; snprintf(ly->lines[i].text, sizeof ly->lines[i].text, "%s", words[i]); }
    if(!(cat_busy(&client) && client.command == CAT_LYRICS)) { fake_now += 900; tick(NULL); }
    lyrics_anim = false; lyr.current = -1;
    respond(1, true, false, NULL, NULL); render(); scene("V15-lyrics");
    { lv_area_t sung; lv_obj_get_coords(lyr_labels[1], &sung); int mid = (sung.y1 + sung.y2) / 2;
      CHECK(mid > 168 && mid < 192, "v8.3: the sung line is centred on the glass (centre y %d) (#44)", mid); }
    lyrics_anim = true;
    CHECK(!shown(lyr_state) && shown(lyr_list) && shown(lyr_labels[2]) && !shown(lyr_labels[3]),
          "v8.3: three lines, no provider credit on the glass");
    CHECK(lv_color_to_u32(lv_obj_get_style_text_color(lyr_labels[1], 0)) == lv_color_to_u32(sp(SP_TEXT))
          && lv_color_to_u32(lv_obj_get_style_text_color(lyr_labels[0], 0)) == lv_color_to_u32(sp(SP_TEXT2)), "v8.3: the sung line (1:23 -> line 2) is bright");
    while(cat_busy(&client)) { if(client.command == CAT_QUEUE_STATUS) { fake_queue = qp; respond(1, true, false, NULL, NULL); } else respond(1, true, false, NULL, &play); }
    before = sent_count; lv_obj_send_event(lyr_labels[2], LV_EVENT_SHORT_CLICKED, NULL);
    CHECK(sent[before] == CAT_SEEK && sent_offset[before] == 90000, "v8.3: tapping a synced line seeks to it");
    respond(1, true, true, NULL, &play); if(cat_busy(&client)) { fake_queue = qp; respond(1, true, false, NULL, NULL); }
    lyrics_wrapped(ly);
    lyr.phase = CAT_LYRICS_UNAVAILABLE; render(); scene("V16-lyrics-none");
    CHECK(!strcmp(text(lyr_state), "No lyrics for this song") && !shown(lyr_list), "v8.3: no lyrics says so");
    CHECK(spotify_catalog_back() && view == VIEW_PLAYING, "v8.3: Back returns to Now Playing");
    /* shuffle and repeat: native's state, one fenced setting at a time, settled by a fresh view */
    CHECK(shown(shuffle_button) && shown(repeat_button) && !shown(shuffle_dot) && !shown(repeat_dot), "v8: shuffle/repeat offered, both off");
    before = sent_count; click(shuffle_button);
    CHECK(sent[before] == CAT_SHUFFLE && sent_index[before] == 1 && sent_generation[before] == 41 && pending.setting.command == CAT_SHUFFLE, "v8: shuffle on, fenced to playback 41");
    CHECK(lv_obj_has_state(repeat_button, LV_STATE_DISABLED), "v8: one setting at a time");
    respond(1, true, true, NULL, &play);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS, "v8: a fresh queue view follows the setting");
    cat_queue qs = qp; qs.shuffle = true; fake_queue = qs; respond(1, true, false, NULL, NULL);
    CHECK(!gate_busy(&pending.setting) && shown(shuffle_dot), "v8: the view shows shuffle on; settled");
    scene("V4-shuffle-on");
    before = sent_count; click(repeat_button);
    CHECK(sent[before] == CAT_REPEAT && sent_index[before] == CAT_REPEAT_CONTEXT, "v8: repeat off -> context");
    respond(1, true, true, NULL, &play); qs.repeat = CAT_REPEAT_CONTEXT; fake_queue = qs; respond(1, true, false, NULL, NULL);
    before = sent_count; click(repeat_button);
    CHECK(sent[before] == CAT_REPEAT && sent_index[before] == CAT_REPEAT_TRACK, "v8: context -> track");
    respond(1, true, true, NULL, &play); qs.repeat = CAT_REPEAT_TRACK; fake_queue = qs; respond(1, true, false, NULL, NULL);
    CHECK(shown(repeat_one) && shown(repeat_dot), "v8: repeat one shows its badge");
    scene("V5-repeat-one");
    /* a refusal settles at once and changes nothing */
    before = sent_count; click(repeat_button); respond(1, false, false, "playback_busy", &play);
    CHECK(!gate_busy(&pending.setting) && shown(repeat_one), "v8: a refused setting settles, state unchanged");
    if(cat_busy(&client)) { fake_queue = qs; respond(1, true, false, NULL, NULL); }
    /* radio has no finite context: off <-> track */
    cat_queue radio = qview("radio", 41, "Radio Song", true, true, false, true); qpoll(&play, &radio, false);
    before = sent_count; click(repeat_button); CHECK(sent[before] == CAT_REPEAT && sent_index[before] == CAT_REPEAT_TRACK, "v8: radio repeat skips context");
    respond(1, true, true, NULL, &play); fake_queue = radio; respond(1, true, false, NULL, NULL);
    fake_now += 7000; tick(NULL); if(cat_busy(&client)) respond(1, true, false, NULL, &play); if(cat_busy(&client)) { fake_queue = radio; respond(1, true, false, NULL, NULL); }
    CHECK(!gate_busy(&pending.setting), "v8: an unconfirmed setting expires");
    /* Like: only when native knows whether the playing track is saved */
    CHECK(shown(like_button) && lv_obj_has_state(like_button, LV_STATE_DISABLED) && !strcmp(text(like_glyph), "\xEF\x82\x8A"),
          "v8: a disabled outline heart while the saved state is unknown (#45)");
    cat_queue liked = qview("liked", 41, "Liked Song", true, true, false, true); liked.has_saved = true; liked.saved = false;
    qpoll(&play, &liked, false);
    CHECK(shown(like_button) && !lv_obj_has_state(like_button, LV_STATE_DISABLED) && !strcmp(text(like_glyph), "\xEF\x82\x8A"), "v8: outline heart for an unsaved track");
    scene("V6b-unsaved");
    { lv_area_t l, h; lv_obj_get_coords(lyrics_button, &l); lv_obj_get_coords(like_button, &h);
      CHECK(l.x1 + h.x2 == 359 && l.y1 == h.y1 && l.y2 == h.y2, "#45: lyrics and heart mirror each other across the title"); }
    before = sent_count; click(like_button);
    CHECK(sent[before] == CAT_SAVE && sent_index[before] == 1 && sent_generation[before] == 41, "v8: Like saves the playing track, fenced to its playback");
    respond(1, true, true, NULL, &play); liked.saved = true; fake_queue = liked; respond(1, true, false, NULL, NULL);
    CHECK(!gate_busy(&pending.setting) && !strcmp(text(like_glyph), "\xEF\x80\x84"), "v8: solid heart once native confirms");
    scene("V6-liked");
    {   /* Full circle with every control: the art fills the glass, the ring, heart, lyrics, shuffle and repeat on the scrim */
        album_art = ART_CIRCLE; client.art_capable = true;
        cat_state pa = play; with_art(&pa, 7, 0x600, -1, 41, 0x601); qpoll(&pa, &liked, false);
        if(art_job.active && art_job.side == 360) answer(SPOTIFY_ART_DONE, 360, art_pattern(360));
        render(); scene("V20-now-full-circle-controls");
        CHECK(showing(now_backdrop) && shown(like_button) && shown(lyrics_button) && shown(shuffle_button) && shown(now_ring) && !shown(now_cover)
              && lv_obj_get_style_arc_opa(now_ring, LV_PART_MAIN) == LV_OPA_30, "full circle: every control over the art, the ring's track translucent");
        album_art = ART_SQUARE; client.art_capable = false; qpoll(&play, &liked, false);
        CHECK(!showing(now_backdrop) && shown(now_cover), "square again");
    }
    {   /* the icon scale: every secondary control one 44 px target with a 22 px glyph (the heart scaled to it),
         * previous/next one 52 px target, play/pause one 60 px disc */
        lv_obj_t *secondary[] = { like_button, lyrics_button, shuffle_button, repeat_button, now_list, stop_button };
        for(unsigned i = 0; i < sizeof secondary / sizeof *secondary; i++) {
            lv_obj_t *o = secondary[i]; lv_obj_t *g = lv_obj_get_child(o, 0);
            CHECK(lv_obj_get_width(o) == TARGET_S && lv_obj_get_height(o) == TARGET_S, "icon scale: %s is %dx%d, not 44", action_of(o), (int)lv_obj_get_width(o), (int)lv_obj_get_height(o));
            if(o == like_button) CHECK(lv_obj_get_style_transform_scale_x(g, 0) == HEART_SCALE, "icon scale: the heart is scaled to 22 px");
            else if(o == lyrics_button) { lv_obj_update_layout(o); CHECK(lv_obj_get_width(g) == 22, "icon scale: the lyrics icon is 22 px wide"); }
            else CHECK(lv_obj_get_style_text_font(g, 0) == ICON_S, "icon scale: %s glyph is the 22 px secondary font", action_of(o));
        }
        CHECK(lv_obj_get_width(prev_button) == TARGET_T && lv_obj_get_width(next_button) == TARGET_T
              && lv_obj_get_style_text_font(lv_obj_get_child(next_button, 0), 0) == ICON_T, "icon scale: previous/next are one transport size");
        CHECK(lv_obj_get_width(pause_button) == TARGET_P && lv_obj_get_width(resume_button) == TARGET_P
              && lv_obj_get_style_text_font(lv_obj_get_child(pause_button, 0), 0) == ICON_P, "icon scale: play/pause are one primary size");
        CHECK(!lv_obj_check_type(lv_obj_get_child(lyrics_button, 0), &lv_label_class), "the lyrics control is a drawn text icon, not the microphone glyph");
    }
    before = sent_count; click(like_button); CHECK(sent[before] == CAT_SAVE && sent_index[before] == 0, "v8: tapping again removes it");
    respond(1, true, true, NULL, &play); cat_queue failed_save = liked; snprintf(failed_save.error, sizeof failed_save.error, "save_unavailable");
    fake_queue = failed_save; respond(1, true, false, NULL, NULL);
    CHECK(!gate_busy(&pending.setting) && !strcmp(text(now_state), "Couldn't update Liked Songs"), "v8: a failed save settles and says so (%s)", text(now_state));
    /* an album header: cover (context art), Play = row 1, Shuffle = a row + one shuffle-on for the new playback */
    view = VIEW_LIST; root_kind = ROOT_ALBUMS; fake_art = true; pending.load.owned = list_serial;   /* as if this list had loaded it */
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state alb = base_state(); with_library(&alb, "album", "Fixture Album", 5, 0, false, true);
    alb.art.present = true; alb.art.epoch = 9; alb.art.has_context = true; alb.art.context.large = true;
    snprintf(alb.art.context.image_id, sizeof alb.art.context.image_id, "%s", "c0ffee00c0ffee00c0ffee00c0ffee00");
    vstatus(&alb); vstatus(&alb); page_visible = true; render();
    scene("V7-album-header");
    CHECK(shown(head_cover) && shown(head_play) && shown(head_shuffle) && !strcmp(text(head_title), "Fixture Album"), "v8: album header with cover, Play, Shuffle");
    bool asked = false; for(int i = 0; i < art_sent_count && i < 64; i++) asked |= art_sent[i].size == 300 && !strcmp(art_sent[i].image_id, alb.art.context.image_id);
    CHECK(asked, "v8: the header asks for the album cover (300)");
    before = sent_count; click(head_play);
    CHECK(sent[before] == CAT_SELECT && sent_index[before] == 0 && sent_generation[before] == alb.generation, "v8: Play selects the first row");
    respond(1, true, true, NULL, &alb); vstatus(&alb); view = VIEW_LIST; render();
    before = sent_count; click(head_shuffle);
    CHECK(sent[before] == CAT_SELECT && shuffle_after.active, "v8: Shuffle selects a row and waits for its playback");
    respond(1, true, true, NULL, &alb);
    cat_state alb_play = alb; playback(&alb_play, "playing", 77, true);
    cat_queue aq = qview("album", 77, "Album Track", true, false, false, true);
    before = sent_count; qpoll(&alb_play, &aq, false);
    CHECK(count_sent(CAT_SHUFFLE, before) == 1 && !shuffle_after.active, "v8: one shuffle-on for the new playback");
    respond(1, true, true, NULL, &alb_play); aq.shuffle = true; fake_queue = aq; respond(1, true, false, NULL, NULL);
    before = sent_count; qpoll(&alb_play, &aq, false); CHECK(count_sent(CAT_SHUFFLE, before) == 0, "v8: never twice");
    fake_art = false;
    /* native skipped an unavailable song: one toast per skip, none when nothing new was skipped */
    int t0 = toasts; cat_queue sk = aq; sk.skipped = 1; qpoll(&alb_play, &sk, false);
    CHECK(toasts == t0 + 1 && !strcmp(last_toast, "Skipped an unavailable song"), "v8: a skip is announced once (%s)", last_toast);
    qpoll(&alb_play, &sk, false); CHECK(toasts == t0 + 1, "v8: not repeated for the same count");
    sk.skipped = 3; qpoll(&alb_play, &sk, false); CHECK(toasts == t0 + 2 && !strcmp(last_toast, "Skipped 2 unavailable songs"), "v8: more skips counted");
    /* a Next in flight: native stops the old player and names nothing yet; Now Playing keeps the last track, no Stop */
    view = VIEW_PLAYING; render();
    cat_queue named_q = aq; named_q.skipped = 3; qpoll(&alb_play, &named_q, false);
    CHECK(!strcmp(text(now_title), "Album Track"), "v8: named before the step");
    click(next_button); respond(1, true, true, NULL, &alb_play);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = named_q; fake_queue.pending = true; respond(1, true, false, NULL, NULL); }
    cat_state between = alb_play; playback(&between, "loading", 78, false); between.playback.load_pending = true;
    cat_queue moving = qview("album", 77, NULL, false, true, true, true); moving.skipped = 3;
    qpoll(&between, &moving, false); scene("V8-step-in-flight");
    CHECK(!strcmp(text(now_title), "Album Track") && !shown(stop_button),
          "v8: the last track stays during the step and no Stop appears (title '%s')", text(now_title));
    CHECK(!shown(now_ring) && !shown(now_time), "v8: no progress while the old title is held");
    /* back to the legacy native the next font pass starts from */
    fake_v8 = false; fake_page = 0; fake_queue_cap = false; view = VIEW_HOME;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &idle);
    if(cat_busy(&client)) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
    CHECK(client.page_size == 5 && !client.position_capable, "legacy native restored");
}
/* v8.2 categorized search: categories → artists → artist → top tracks, all through the library browser */
static void lib_window(cat_state *st, const char *viewname, const char *title, unsigned n, const char *kind, bool back) {
    with_library(st, viewname, title, 0, 0, false, back);
    cat_library *l = &st->library; l->entry_count = n;
    static const char *const cats[] = { "Top tracks", "Artists", "Albums", "Playlists" };
    static const char *const ckinds[] = { "tracks", "artists", "albums", "playlists" };
    for(unsigned i = 0; i < n; i++) {
        bool c = !strcmp(kind, "category");
        if(c) snprintf(l->entries[i].title, sizeof l->entries[i].title, "%s", cats[i]);
        else snprintf(l->entries[i].title, sizeof l->entries[i].title, "%s %u", !strcmp(kind, "artist") ? "fixture artist" : "Entry", i + 1);
        snprintf(l->entries[i].kind, sizeof l->entries[i].kind, "%s", c ? ckinds[i] : kind);
    }
}
static void v82_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    cat_state idle = base_state(); with_tracks(&idle, 5, 0, true, NULL); vstatus(&idle);
    fake_queue_cap = true; fake_v8 = true; fake_page = 20;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); vstatus(&idle);
    CHECK(client.search_categories_capable, "v8.2: categorized search advertised");
    int before = sent_count; on_query("doors");
    CHECK(sent[before] == CAT_SEARCH_CATEGORIES && !strcmp(sent_query, "doors") && search_lib && root_kind == ROOT_SEARCH,
          "v8.2: a search asks native for categories");
    cat_state root = idle; lib_window(&root, "search", "doors", 4, "category", false);
    respond(1, true, true, NULL, &root); vstatus(&root);
    scene("V9-search-categories");
    CHECK(shown(query_row) && !strcmp(text(query_label), "doors") && shown(rows[3]) && !shown(rows[4])
          && !strcmp(text(titles[1]), "Artists") && shown(chevrons[0]), "v8.2: four categories under the query pill");
    before = sent_count; click(rows[1]);
    CHECK(sent[before] == CAT_LIBRARY_OPEN && sent_index[before] == 1 && sent_generation[before] == root.generation, "v8.2: a category opens");
    cat_state artists = root; lib_window(&artists, "artists", "Artists", 3, "artist", true);
    respond(1, true, true, NULL, &artists); vstatus(&artists);
    scene("V10-search-artists");
    CHECK(!shown(query_row) && !shown(list_head) && !strcmp(text(title_label), "Artists") && !strcmp(text(row_glyphs[0]), "F")
          && lv_obj_get_style_radius(lv_obj_get_parent(row_glyphs[0]), 0) == LV_RADIUS_CIRCLE, "v8.2: artists as round initials under a title");
    before = sent_count; click(rows[0]); CHECK(sent[before] == CAT_LIBRARY_OPEN, "v8.2: an artist opens");
    cat_state artist = artists; lib_window(&artist, "artist", "fixture artist 1", 2, "category", true);
    artist.library.entries[1].kind[0] = 0; snprintf(artist.library.entries[1].kind, sizeof artist.library.entries[1].kind, "albums");
    snprintf(artist.library.entries[1].title, sizeof artist.library.entries[1].title, "Albums");
    respond(1, true, true, NULL, &artist); vstatus(&artist);
    CHECK(!strcmp(text(title_label), "fixture artist 1") && !strcmp(text(titles[0]), "Top tracks"), "v8.2: the artist page lists Top tracks and Albums");
    CHECK(!shown(footer_label), "v8.2: an artist page is a menu: no End of list");
    before = sent_count; click(rows[0]);
    cat_state top = artist; with_library(&top, "tracks", "Top tracks", 0, 0, false, true); fill_tracks(&top, 5, 0, "Synthetic"); top.count = 5;
    respond(1, true, true, NULL, &top); vstatus(&top);
    scene("V11-artist-top-tracks");
    CHECK(!containers() && shown(rows[0]) && !lv_obj_has_state(rows[0], LV_STATE_DISABLED) && !shown(chevrons[0]), "v8.2: top tracks are selectable songs");
    before = sent_count; CHECK(spotify_catalog_back() && sent[before] == CAT_LIBRARY_BACK, "v8.2: Back walks the stack through native");
    respond(1, true, true, NULL, &artist); vstatus(&artist);
    /* Recently played (v8.2, this DISC's session): the clock on Home opens it; entries open into one playable track */
    view = VIEW_HOME; render(); scene("H4-home-recent");
    CHECK(shown(home_recent) && shown(home_settings) && lv_obj_get_x(home_settings) == 184, "v8.2: Home offers Recently played beside Settings");
    { lv_area_t r, a, c; lv_obj_get_coords(home_recent, &r); lv_obj_get_coords(home_settings, &a); lv_obj_get_coords(home_card, &c);
      int32_t er = home_recent->spec_attr ? home_recent->spec_attr->ext_click_pad : 0, ea = home_settings->spec_attr ? home_settings->spec_attr->ext_click_pad : 0;
      CHECK(r.y1 - er - c.y2 >= 4 && a.y1 - ea - c.y2 >= 4 && (a.x1 - ea) - (r.x2 + er) >= 4,
            "#45: the Recent/Account touch areas clear the card and each other by 4 px"); }
    before = sent_count; click(home_recent);
    CHECK(sent[before] == CAT_LIBRARY_RECENT && root_kind == ROOT_RECENT && view == VIEW_LIST, "v8.2: the clock opens Recently played");
    cat_state recent = artist; lib_window(&recent, "recent", "Recently played on this DISC", 2, "track", false);
    cat_state recent_empty = artist; lib_window(&recent_empty, "recent", "Recently played on this DISC", 0, "track", false);
    respond(1, true, true, NULL, &recent_empty); vstatus(&recent_empty); scene("V18-recent-empty");
    CHECK(shown(state_card) && !strcmp(text(state_label), "Nothing played yet.\nSongs you play on\nthis DISC show up here"),
          "v8.2: an empty Recently played explains itself (%s)", text(state_label));
    vstatus(&recent); scene("V12-recent");
    CHECK(!strcmp(text(title_label), "Recently played") && shown(rows[1]) && shown(chevrons[0]) && !shown(filter_row), "v8.2: recent entries listed, no search pill");
    before = sent_count; click(rows[0]); CHECK(sent[before] == CAT_LIBRARY_OPEN, "v8.2: a recent entry opens");
    /* #46: a failed search keeps native's last good window (here saved Albums, whose view name a search category
     * shares): it must read as the search failing, never as the results */
    respond(1, true, true, NULL, &recent); vstatus(&recent);
    before = sent_count; on_query("doors");
    CHECK(sent[before] == CAT_SEARCH_CATEGORIES, "#46: a second search asks native");
    cat_state stale = recent; lib_window(&stale, "albums", "Albums", 4, "album", false);
    cat_state searching = stale; searching.busy = true; snprintf(searching.phase, sizeof searching.phase, "searching");
    respond(1, true, true, NULL, &searching);
    cat_state failed = stale; snprintf(failed.error, sizeof failed.error, "library_unavailable");
    vstatus(&failed); scene("V17-search-failed");
    CHECK(!shown(rows[0]) && shown(state_card) && !strcmp(text(state_label), "Couldn't search right now") && shown(state_button)
          && !shown(list_head), "#46: a failed search shows its error, not the retained Albums window (%s)", text(state_label));
    before = sent_count; click(state_button);
    CHECK(sent[before] == CAT_SEARCH_CATEGORIES, "#46: Try again searches again");
    respond(1, true, true, NULL, &root); vstatus(&root);
    CHECK(shown(rows[3]) && !strcmp(text(titles[1]), "Artists"), "#46: a good answer then lists the categories");
    /* and saved Albums opened after a search never shows the search's Albums category while its own load fails */
    view = VIEW_HOME; render(); before = sent_count; click(home_albums);
    CHECK(sent[before] == CAT_LIBRARY_ALBUMS && root_kind == ROOT_ALBUMS, "#46: Albums opens its root");
    cat_state cat_albums = root; lib_window(&cat_albums, "albums", "Albums", 3, "album", true);
    cat_state albums_busy = cat_albums; albums_busy.busy = true; snprintf(albums_busy.phase, sizeof albums_busy.phase, "library_loading");
    respond(1, true, true, NULL, &albums_busy);
    snprintf(cat_albums.error, sizeof cat_albums.error, "library_unavailable"); vstatus(&cat_albums);
    CHECK(!shown(rows[0]) && shown(state_card) && !strcmp(text(state_label), "Couldn't load your library"), "#46: saved Albums never shows a search category");
    /* PR #34 port: an admission settles once. Any later admitted job (a Pause, a Save) clears native's error while the
     * search's Albums category is still the window on file: that settled state is not this list's answer */
    /* (a Pause or Save only clears the error: native's phase stays "error" and the generation stays the same) */
    cat_state paused = cat_albums; paused.error[0] = 0; paused.busy = true; snprintf(paused.phase, sizeof paused.phase, "error");
    vstatus(&paused); paused.busy = false; before = sent_count; vstatus(&paused);
    CHECK(!shown(rows[0]), "stale root admission: an error cleared later never adopts the search's Albums category");
    /* nothing shows and no error is left to offer Try again: the list asks native again by itself, exactly once */
    CHECK(count_sent(CAT_LIBRARY_ALBUMS, before) == 1 && sent[sent_count - 1] == CAT_LIBRARY_ALBUMS && cat_busy(&client),
          "Albums asks native again by itself, once (sent %d)", sent[sent_count - 1]);
    cat_state own_loading = admitted(&paused); respond(1, true, true, NULL, &own_loading);
    cat_state own = own_loading; with_library(&own, "albums", "Albums", 5, 0, false, false); vstatus(&own);
    CHECK(shown(rows[0]) && !strncmp(text(titles[0]), "Synthetic Album 1", 17), "its own answer shows");
    /* the same native reconnecting keeps the window it answered */
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); vstatus(&own);
    CHECK(shown(rows[0]), "same-instance reconnect: the owned window stays");
    /* another native instance owns nothing of the last one's lists, even a window that looks like this list's */
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL);
    snprintf(fake_instance, sizeof fake_instance, "fedcba9876543210fedcba9876543210");
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state other = own; other.generation = 4; before = sent_count; vstatus(&other);
    CHECK(!shown(rows[0]), "different-instance reconnect: a window this list never asked that native for is not shown");
    CHECK(count_sent(CAT_LIBRARY_ALBUMS, before) == 1 && cat_busy(&client), "the list asks the new native once");
    cat_state other_loading = admitted(&other); respond(1, true, true, NULL, &other_loading);
    cat_state other_own = other_loading; with_library(&other_own, "albums", "Albums", 5, 0, false, false); vstatus(&other_own);
    CHECK(shown(rows[0]), "the new native's own answer shows");
    /* the same race with the failure never seen: Albums is admitted (G+1) and fails (phase "error",
     * library_unavailable, the search's Albums category kept), then a Pause or Save is admitted before the next poll.
     * The first state this list sees is settled, error-free and at G+1, but its phase is still "error": that window
     * is not this list's answer, and its rows must never be adopted */
    view = VIEW_HOME; render(); before = sent_count; click(home_albums);
    CHECK(sent[before] == CAT_LIBRARY_ALBUMS && root_kind == ROOT_ALBUMS && cat_busy(&client), "unseen failure: Albums opens its root");
    cat_state race_window = other_own; lib_window(&race_window, "albums", "Albums", 3, "album", true);
    cat_state race_loading = admitted(&race_window); respond(1, true, true, NULL, &race_loading);
    cat_state race_cleared = library_failed(&race_loading, "library_unavailable"); race_cleared.error[0] = 0;
    before = sent_count; vstatus(&race_cleared);
    CHECK(!shown(rows[0]), "unseen failure: a settled error-free state still in phase error never adopts the retained window");
    CHECK(count_sent(CAT_LIBRARY_ALBUMS, before) == 1 && cat_busy(&client), "unseen failure: the list asks native again by itself, once");
    cat_state race_reload = admitted(&race_cleared); respond(1, true, true, NULL, &race_reload);
    cat_state race_own = race_reload; with_library(&race_own, "albums", "Albums", 5, 0, false, false);
    before = sent_count; vstatus(&race_own); vstatus(&race_own);
    CHECK(shown(rows[0]) && !strncmp(text(titles[0]), "Synthetic Album 1", 17) && count_sent(CAT_LIBRARY_ALBUMS, before) == 0,
          "unseen failure: the true root then shows, with no further ask");
    snprintf(fake_instance, sizeof fake_instance, "0123456789abcdef0123456789abcdef");
    /* back to the legacy native the next font pass starts from */
    fake_v8 = false; fake_page = 0; fake_queue_cap = false; view = VIEW_HOME; search_lib = false;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &idle);
    if(cat_busy(&client)) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
    status(&idle); view = VIEW_HOME; render(); lv_obj_update_layout(screen); CHECK(!shown(home_recent) && lv_obj_get_x(home_settings) == 144, "legacy: no Recently played, Account centred");
}
/* v8.5 search inside a library list (native/CONTRACT-v8.md): the "< Title" header with a search pill, the matches under
 * it with the query and a clear (x), opening a match and Back through native, and Liked Songs' matches selectable and
 * paged like the library */
static void filter_matches(cat_state *st, const char *root, const char *q, unsigned n, bool more) {
    with_library(st, "filter", q, 0, 0, more, true);
    cat_library *l = &st->library; snprintf(l->filter_root, sizeof l->filter_root, "%s", root);
    if(!strcmp(root, "liked")) { fill_tracks(st, n, 0, "Matched"); return; }
    l->entry_count = n; l->scanning = false;
    for(unsigned i = 0; i < n; i++) {
        snprintf(l->entries[i].title, sizeof l->entries[i].title, "%s Mix %u", !strcmp(root, "albums") ? "Album" : "Playlist", i + 1);
        snprintf(l->entries[i].kind, sizeof l->entries[i].kind, "%s", !strcmp(root, "albums") ? "album" : "playlist");
    }
}
static void filter_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    cat_state idle = base_state(); with_tracks(&idle, 5, 0, true, NULL); vstatus(&idle);
    fake_queue_cap = true; fake_v8 = true; fake_page = 20; fake_filter = true;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); vstatus(&idle);
    CHECK(client.filter_capable, "v8.5: filter advertised");
    /* Playlists: "< Playlists" with "Search playlists" under it */
    int before = sent_count; click(home_playlists);
    cat_state root = idle; with_library(&root, "playlists", "Playlists", 5, 0, false, false);
    respond(1, true, true, NULL, &root); vstatus(&root);
    scene("F1-playlists-search-pill");
    CHECK(sent[before] == CAT_LIBRARY_PLAYLISTS && shown(title_back) && !strcmp(text(title_label), "Playlists") && shown(filter_row)
          && !strcmp(text(filter_text), "Search playlists") && !shown(filter_clear_button) && !shown(header_logo) && !shown(list_head) && shown(rows[0]),
          "v8.5: the list header is \"< Playlists\" with a search pill, no logo or range");
    { lv_area_t t, f; lv_obj_get_coords(title_back, &t); lv_obj_get_coords(filter_row, &f);
      CHECK(f.y1 > t.y2 && abs((f.x1 + f.x2 + 1) / 2 - 180) <= 1 && abs((t.x1 + t.x2 + 1) / 2 - 180) <= 1, "v8.5: header and pill centred, pill under the title"); }
    /* the pill opens the round keyboard with its own hint and no song-search recents */
    keyboard_remember("a song search");
    click(filter_row);
    CHECK(spotify_keyboard_active() && !strcmp(text(kb_text), "Search playlists") && !shown(kb_chips[0]), "v8.5: the keyboard says what it searches, no song recents");
    scene("F6-filter-keyboard");
    type("mix"); before = sent_count; click(kb_search);
    CHECK(!spotify_keyboard_active() && sent[before] == CAT_LIBRARY_FILTER && !strcmp(sent_query, "mix") && !strcmp(sent_filter_root, "playlists")
          && sent_generation[before] == root.generation && filtering, "v8.5: a submitted query sends one library_filter for this root and generation");
    cat_state loading = admitted(&root); respond(1, true, true, NULL, &loading);
    scene("F5-filter-searching");
    CHECK(shown(state_card) && !strcmp(text(state_label), "Searching playlists...") && !shown(rows[0]) && !strcmp(text(filter_text), "mix") && shown(filter_clear_button),
          "v8.5: searching under the pill, the old rows gone (%s)", text(state_label));
    cat_state matches = loading; filter_matches(&matches, "playlists", "mix", 2, false); vstatus(&matches);
    scene("F2-filter-results");
    CHECK(shown(rows[0]) && shown(rows[1]) && !shown(rows[2]) && !strcmp(text(titles[0]), "Playlist Mix 1") && !strcmp(text(title_label), "Playlists")
          && !strcmp(text(filter_text), "mix") && shown(filter_clear_button) && !lv_obj_has_state(rows[0], LV_STATE_DISABLED),
          "v8.5: the matches under the same header, the query and a clear in the pill");
    CHECK(lv_color_to_u32(lv_obj_get_style_text_color(filter_text, 0)) == lv_color_to_u32(sp(SP_TEXT)), "v8.5: the query reads as typed text, not a hint");
    /* a match opens like the unfiltered list: the album/playlist context with Play/Shuffle, no pill */
    before = sent_count; click(rows[0]);
    CHECK(sent[before] == CAT_LIBRARY_OPEN && sent_index[before] == 0 && sent_generation[before] == matches.generation, "v8.5: a match opens through native");
    cat_state opened = admitted(&matches); respond(1, true, true, NULL, &opened);
    cat_state context = opened; with_library(&context, "playlist", "Playlist Mix 1", 5, 0, false, true); vstatus(&context);
    CHECK(shown(rows[0]) && shown(head_cover) && shown(head_play) && !shown(filter_row) && !strcmp(text(head_title), "Playlist Mix 1") && filtering,
          "v8.5: an opened match keeps the compact context header, no pill");
    /* Back from it returns to the matches (native's stack), still filtered */
    before = sent_count; CHECK(spotify_catalog_back() && sent[before] == CAT_LIBRARY_BACK && filtering, "v8.5: Back from an opened match asks native for the matches");
    respond(1, true, true, NULL, &matches); vstatus(&matches);
    CHECK(shown(rows[1]) && shown(filter_row) && !strcmp(text(filter_text), "mix"), "v8.5: back on the matches");
    /* Back from the matches: the full list again (native Back, no provider request) */
    before = sent_count; CHECK(spotify_catalog_back() && sent[before] == CAT_LIBRARY_BACK && !filtering && view == VIEW_LIST, "v8.5: Back from the matches returns to the full list");
    respond(1, true, true, NULL, &root); vstatus(&root);
    CHECK(shown(rows[4]) && !strcmp(text(filter_text), "Search playlists") && !shown(filter_clear_button), "v8.5: the full list, the pill empty");
    /* nothing matched: a successful empty window says so under the pill */
    click(filter_row); type("zzz"); before = sent_count; click(kb_search);
    respond(1, true, true, NULL, &loading);
    cat_state none = loading; filter_matches(&none, "playlists", "zzz", 0, false); vstatus(&none);
    scene("F3-filter-empty");
    CHECK(shown(state_card) && !strcmp(text(state_label), "No playlists match\nthis search") && !shown(state_button) && shown(filter_clear_button),
          "v8.5: an empty filter says so (%s)", text(state_label));
    /* the clear (x) returns to the full list */
    before = sent_count; click(filter_clear_button);
    CHECK(sent[before] == CAT_LIBRARY_BACK && !filtering && !strcmp(text(filter_text), "Search playlists"), "v8.5: clear asks native for the full list");
    respond(1, true, true, NULL, &root); vstatus(&root); CHECK(shown(rows[4]), "v8.5: cleared");
    /* Liked Songs: its matches are selectable tracks in 20-row windows that page like the library */
    view = VIEW_HOME; render(); before = sent_count; click(home_liked);
    cat_state liked20 = idle; with_tracks(&liked20, 20, 0, true, NULL); respond(1, true, true, NULL, &liked20); vstatus(&liked20);
    CHECK(sent[before] == CAT_SAVED_TRACKS && shown(filter_row) && !strcmp(text(filter_text), "Search liked songs"), "v8.5: Liked Songs has the pill");
    scene("F7-liked-search-pill");
    click(filter_row); type("water"); before = sent_count; click(kb_search);
    CHECK(sent[before] == CAT_LIBRARY_FILTER && !strcmp(sent_filter_root, "liked") && !strcmp(sent_query, "water"), "v8.5: Liked filter request");
    cat_state lload = admitted(&liked20); lload.paging_qualified = false; respond(1, true, true, NULL, &lload);
    cat_state lm = lload; filter_matches(&lm, "liked", "water", 20, true); vstatus(&lm);
    scene("F4-liked-filter-results");
    CHECK(shown(rows[19]) && !strcmp(text(titles[0]), "Matched Track 1 With A Long Title") && can_select() && !lv_obj_has_state(rows[0], LV_STATE_DISABLED)
          && !shown(chevrons[0]), "v8.5: Liked matches are selectable songs");
    lv_obj_scroll_to_y(list, LV_COORD_MAX, LV_ANIM_OFF); lv_obj_update_layout(screen);
    before = sent_count; user_scroll = true; lv_obj_send_event(list, LV_EVENT_SCROLL_END, NULL);
    CHECK(sent_count == before + 1 && sent[before] == CAT_LIBRARY_NEXT && sent_generation[before] == lm.generation, "v8.5: the end of the matches pages on (auto-paging)");
    cat_state lnext = admitted(&lm); respond(1, true, true, NULL, &lnext);
    cat_state lm2 = lnext; filter_matches(&lm2, "liked", "water", 3, false); lm2.offset = 20; lm2.library.can_previous = true;
    for(unsigned i = 0; i < 3; i++) snprintf(lm2.tracks[i].title, sizeof lm2.tracks[i].title, "Matched Track %u", 21 + i);
    vstatus(&lm2);
    CHECK(shown(rows[2]) && !shown(rows[3]) && !strcmp(text(titles[0]), "Matched Track 21") && shown(previous) && shown(footer_label), "v8.5: the second window of matches");
    before = sent_count; click(rows[0]);
    CHECK(sent[before] == CAT_SELECT && sent_index[before] == 0 && sent_generation[before] == lm2.generation, "v8.5: a matched song plays (Liked Songs context, native)");
    respond(1, false, false, "playback_busy", &lm2); forget_now(); view = VIEW_LIST; vstatus(&lm2);
    before = sent_count; click(filter_clear_button);
    CHECK(sent[before] == CAT_SAVED_TRACKS && !filtering, "v8.5: clearing Liked Songs reloads its own first window");
    respond(1, true, true, NULL, &liked20); vstatus(&liked20);
    CHECK(shown(rows[0]) && !strncmp(text(titles[0]), "Synthetic Track 1 ", 18) && !strcmp(text(filter_text), "Search liked songs"), "v8.5: the full Liked Songs again");
    /* a native without filter: no pill at all */
    fake_filter = false;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); vstatus(&liked20); render();
    CHECK(!client.filter_capable && !shown(filter_row), "v8.5: no search pill unless native advertises filter");
    /* back to the legacy native the next font pass starts from */
    fake_v8 = false; fake_page = 0; fake_queue_cap = false; view = VIEW_HOME; search_lib = false; keyboard_forget();
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &idle);
    if(cat_busy(&client)) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
    status(&idle); view = VIEW_HOME; render();
}
/* Settings: the album-art choice, persisted atomically in the UI's own small file and read back on a restart */
static bool file_is(const char *path, const char *want) {
    char got[128] = ""; FILE *f = fopen(path, "r"); if(!f) return false;
    size_t n = fread(got, 1, sizeof got - 1, f); fclose(f); got[n] = 0; return !strcmp(got, want);
}
static void settings_flows(void) {
    cat_state s = base_state(); with_tracks(&s, 5, 0, true, NULL); status(&s); sheet = SHEET_NONE; view = VIEW_HOME; render();
    unlink("ui-settings"); unlink("ui-settings.tmp");
    settings_load(); CHECK(album_art == ART_SQUARE, "settings: square by default, no file needed");
    click(home_settings); CHECK(view == VIEW_SETTINGS, "settings: open");
    CHECK(lv_obj_get_style_bg_opa(art_square, 0) == LV_OPA_COVER && lv_obj_get_style_bg_opa(art_circle, 0) == LV_OPA_TRANSP, "settings: Square chosen");
    click(art_circle);
    scene("G2-settings-circle");
    struct stat st; bool saved = !stat("ui-settings", &st);
    CHECK(album_art == ART_CIRCLE && saved && (st.st_mode & 0777) == 0600 && file_is("ui-settings", "album_art=circle\n") && access("ui-settings.tmp", F_OK) != 0,
          "settings: Full circle written atomically (0600, no temp left)");
    CHECK(lv_obj_get_style_bg_opa(art_circle, 0) == LV_OPA_COVER && lv_obj_get_style_bg_opa(art_square, 0) == LV_OPA_TRANSP, "settings: Full circle chosen");
    album_art = ART_SQUARE; settings_load(); CHECK(album_art == ART_CIRCLE, "settings: Full circle survives a restart");
    /* a temp file a power cut left behind never blocks the next save; garbage reads as the default */
    FILE *junk = fopen("ui-settings.tmp", "w"); if(junk) { fputs("half", junk); fclose(junk); }
    click(art_square); CHECK(album_art == ART_SQUARE && file_is("ui-settings", "album_art=square\n") && access("ui-settings.tmp", F_OK) != 0, "settings: Square saved over a stale temp file");
    junk = fopen("ui-settings", "w"); if(junk) { fputs("album_art=sideways\n", junk); fclose(junk); }
    album_art = ART_CIRCLE; settings_load(); CHECK(album_art == ART_SQUARE, "settings: an unknown value reads as the default");
    unlink("ui-settings"); album_art = ART_SQUARE; view = VIEW_HOME; render();
}
static void queue_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE;
    cat_state idle = base_state(); with_tracks(&idle, 5, 0, true, NULL);
    /* a legacy native first: no queue read, no previous/next */
    fake_queue_cap = false; status(&idle);
    CHECK(!cat_busy(&client) && !queue_view(), "legacy native: no queue_status");
    /* the queue-capable native: re-INFO */
    fake_queue_cap = true;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "re-INFO"); respond(1, true, false, NULL, NULL);
    CHECK(client.queue_capable && sent[sent_count - 1] == CAT_STATUS, "capability pinned, STATUS follows");
    respond(1, true, false, NULL, &idle); fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL);
    CHECK(queue_view() && !queue_now() && !spotify_owns_audio(), "empty queue: idle, nothing held");
    /* a playlist plays generation 21 (natively named; this UI's own selection is not needed) */
    cat_state play = idle; playback(&play, "playing", 21, true);
    cat_queue q1 = qview("playlist", 21, "First Song", true, false, false, true);
    forget_now(); qpoll(&play, &q1, false); view = VIEW_PLAYING; playing_return = VIEW_LIST;
    scene("Q1-queue-playing");
    CHECK(!strcmp(text(now_title), "First Song") && !strcmp(text(now_artist), "Queue Band"),
          "Now Playing names the queue's current item (title '%s' view %d valid %d qv %p qn %p qgen %llu pgen %llu kind %s cur %d)",
          text(now_title), view, valid, (void *)queue_view(), (void *)queue_now(), (unsigned long long)client.queue.generation,
          (unsigned long long)client.state.playback.generation, client.queue.kind, client.queue.has_current);
    CHECK(shown(prev_button) && shown(next_button) && !shown(now_list) && lv_obj_has_state(prev_button, LV_STATE_DISABLED)
          && !lv_obj_has_state(next_button, LV_STATE_DISABLED) && !shown(stop_button) && shown(pause_button),
          "previous disabled (no history), next enabled, no Stop beside the cover");
    CHECK(spotify_owns_audio(), "playing queue held");
    CHECK(!shown(now_ring) && !shown(now_time), "no duration in the view: no progress");
    /* with a duration for this generation, the ring and time follow native's PCM count (1:23 of 3:45) */
    cat_state prog = play; prog.playback.pcm_samples = 88200ull * 83; prog.playback.pcm_nonzero = prog.playback.pcm_samples;
    cat_queue q1d = q1; q1d.has_duration = true; q1d.duration_ms = 225000;
    qpoll(&prog, &q1d, false); scene("Q6-progress");
    CHECK(shown(now_ring) && shown(now_time) && !strcmp(text(now_time), "1:23 / 3:45") && lv_arc_get_value(now_ring) == 368,
          "progress: ring %d, time '%s'", (int)lv_arc_get_value(now_ring), text(now_time));
    cat_queue q1other = q1d; q1other.generation = 20; qpoll(&prog, &q1other, false);
    CHECK(!shown(now_ring) && !shown(now_time), "a duration for another generation is never shown");
    qpoll(&play, &q1, false);
    /* the queue view for another generation never names this one */
    cat_queue stale = q1; stale.generation = 20; qpoll(&play, &stale, false);
    CHECK(!queue_now() && strcmp(text(now_title), "First Song") && lv_obj_has_state(next_button, LV_STATE_DISABLED), "stale queue generation: not named, no next");
    cat_queue other = q1; snprintf(other.instance, sizeof other.instance, "fedcba9876543210fedcba9876543210"); qpoll(&play, &other, false);
    CHECK(!queue_view() && lv_obj_has_state(next_button, LV_STATE_DISABLED), "another instance's view is ignored");
    qpoll(&play, &q1, false);
    /* Next: the playback generation, accepted is only queued */
    int before = sent_count; click(next_button);
    CHECK(sent[before] == CAT_QUEUE_NEXT && sent_generation[before] == 21, "Next carries the playback generation");
    respond(1, true, true, NULL, &play);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS, "queue read follows the accepted Next");
    cat_queue moving = q1; moving.pending = true; fake_queue = moving; respond(1, true, false, NULL, NULL);
    scene("Q2-queue-skipping");
    CHECK(lv_color_to_u32(lv_obj_get_style_text_color(now_state, 0)) == lv_color_to_u32(sp(SP_GREEN)), "progress is green");
    CHECK(pending.step.command == CAT_QUEUE_NEXT && lv_obj_has_state(next_button, LV_STATE_DISABLED) && !strcmp(text(now_state), "Skipping...") && shown(now_state),
          "accepted Next: Skipping..., controls disabled, not Playing");
    /* native stops the old Player before the load: still Spotify's, a local play is not let through */
    cat_state gap = idle; playback(&gap, "stopped", 21, false); qpoll(&gap, &moving, false);
    lh_intent local = { .kind = LH_LIST, .list_type = 1, .pos = 2 }; before = sent_count; int ran = ran_count;
    CHECK(spotify_owns_audio() && lh_gate(&local) == 0 && ran_count == ran && sent[before] == CAT_STOP && sent_generation[before] == 21,
          "between tracks the path stays Spotify's: a local play is never run directly, Spotify gets one Stop");
    respond(1, false, false, "busy", &gap);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS, "a queue read follows the control reply"); fake_queue = moving; respond(1, true, false, NULL, NULL);
    CHECK(!lh_pending() && ran_count == ran && spotify_owns_audio(), "a refused Stop drops the intent; still Spotify's");
    /* the new generation plays: named, settled */
    cat_state play2 = idle; playback(&play2, "playing", 22, true);
    cat_queue q2 = qview("playlist", 22, "Second Song", true, true, false, true); qpoll(&play2, &q2, false);
    CHECK(!gate_busy(&pending.step) && !strcmp(text(now_title), "Second Song") && !lv_obj_has_state(prev_button, LV_STATE_DISABLED), "new generation named; Previous now enabled");
    /* natural progression while hidden: Home follows native's queue, never this UI's stale selection */
    hidden_reset(); fake_queue = q2;
    cat_state play3 = idle; playback(&play3, "playing", 23, true);
    cat_queue q3 = qview("radio", 23, "Autoplay Song", true, true, false, true); qpoll(&play3, &q3, true);
    CHECK(spotify_home_source() && !strcmp(home_np.title, "Autoplay Song") && !strcmp(home_np.artist, "Queue Band") && home_np.playing, "hidden: Home names the auto-advanced track");
    /* Home transport: next through native, previous refused truthfully when not allowed */
    cat_queue q3n = q3; q3n.can_previous = false; qpoll(&play3, &q3n, true);
    before = sent_count; int t0 = toasts;
    CHECK(spotify_transport(SPOTIFY_PREV) == -1 && sent_count == before && toasts == t0, "Home previous refused: no history, no popup on Home");
    CHECK(spotify_transport(SPOTIFY_NEXT) == 1 && sent[before] == CAT_QUEUE_NEXT && sent_generation[before] == 23, "Home next goes to native, hidden");
    respond(1, false, false, "playback_busy", &play3);
    /* Home's own tap: answered there (the -1 and its card), never a popup over Home nor a notice kept for SpotiDisc */
    CHECK(!gate_busy(&pending.step) && toasts == t0 && !notice[0], "a refused Next queues nothing; no popup on Home, nothing waits for SpotiDisc");
    if(cat_busy(&client)) { fake_queue = q3n; respond(1, true, false, NULL, NULL); }
    /* radio unavailable at the end, Stop disarmed: released */
    spotify_catalog_visibility(true); view = VIEW_PLAYING;
    cat_state ended = idle; playback(&ended, "stopped", 23, false);
    cat_queue done = qview("playlist", 23, "Autoplay Song", false, true, false, false); snprintf(done.error, sizeof done.error, "radio_unavailable");
    qpoll(&ended, &done, false);
    CHECK(!spotify_owns_audio(), "nothing pending, progression disarmed: released");
    cat_queue armed = done; armed.auto_enabled = true; qpoll(&ended, &armed, false);
    CHECK(spotify_owns_audio(), "armed progression on a stopped Player still holds");
    /* ROOT delta 1: the FIRST observation is a stopped Player with armed progression; the next exchange then fails */
    hidden_reset(); spotify_catalog_visibility(true); view = VIEW_PLAYING; memset(&client.queue, 0, sizeof client.queue);   /* no earlier view */
    qpoll(&ended, &armed, false);
    CHECK(owner_seen && spotify_owns_audio(), "queue-armed ownership is retained from the queue read itself");
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    CHECK(!valid && spotify_owns_audio() && spotify_home_source(), "a failed exchange after it keeps Spotify's ownership");
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);   /* re-INFO */
    respond(1, true, false, NULL, &ended); fake_queue = armed; respond(1, true, false, NULL, NULL);
    /* ROOT delta 2: a provider failure for the same generation settles at once, shows the error, never retries */
    cat_state still = idle; playback(&still, "playing", 23, true);
    cat_queue q4 = qview("playlist", 23, "Autoplay Song", true, true, false, true); qpoll(&still, &q4, false); view = VIEW_PLAYING; render();
    before = sent_count; click(next_button); respond(1, true, true, NULL, &still);
    cat_queue busy = q4; busy.pending = true; fake_queue = busy; respond(1, true, false, NULL, NULL);
    CHECK(pending.step.command == CAT_QUEUE_NEXT, "Next pending");
    cat_queue err = q4; snprintf(err.error, sizeof err.error, "queue_unavailable"); err.can_next = false; qpoll(&still, &err, false);
    scene("Q4-queue-error");
    CHECK(lv_color_to_u32(lv_obj_get_style_text_color(now_state, 0)) == lv_color_to_u32(sp(SP_TEXT2)), "a queue error is not shown in Spotify green");
    CHECK(!gate_busy(&pending.step) && !strcmp(text(now_state), "Up next isn't available") && shown(now_state) && lv_obj_has_state(next_button, LV_STATE_DISABLED),
          "same-generation queue error: settled immediately and shown");
    for(int i = 0; i < 3; i++) qpoll(&still, &err, false);
    CHECK(count_sent(CAT_QUEUE_NEXT, before) == 1, "no automatic retry");
    /* build-7: Stop for a stopped Player whose queue can still start audio (native enrollment.rs 814-824: Stop drops the
     * refill fetch/load, disarms, and is a no-op on an already-stopped Player). Generation = fresh STATUS, never queue. */
    cat_queue refill = qview("playlist", 22, "Autoplay Song", true, true, true, true);   /* view generation deliberately stale */
    cat_queue disarmed = qview("playlist", 22, "Autoplay Song", false, true, false, false);
    /* A: a local play during the refill: one Stop, released only after a view read after the ACK shows it disarmed */
    hidden_reset(); spotify_catalog_visibility(true); memset(&client.queue, 0, sizeof client.queue);
    qpoll(&ended, &refill, false);
    CHECK(spotify_owns_audio() && can_control(CAT_STOP), "refill gap: held, Stop admitted");
    lh_intent during = { .kind = LH_LIST, .list_type = 1, .pos = 4 }; before = sent_count; ran = ran_count;
    CHECK(lh_gate(&during) == 0 && lh_pending() && sent[before] == CAT_STOP && sent_generation[before] == 23,
          "local during refill: intent kept, Stop with the STATUS playback generation (23), not the queue's (22)");
    respond(1, true, true, NULL, &ended);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS, "queue read after the Stop ACK");
    fake_queue = refill; respond(1, true, false, NULL, NULL);
    CHECK(ran_count == ran && lh_pending() && spotify_owns_audio(), "ACK + stopped/sink off is not enough while the view still shows the refill");
    qpoll(&ended, &disarmed, false);
    CHECK(ran_count == ran + 1 && !lh_pending() && !spotify_owns_audio(), "disarmed view after the ACK: released, the intent runs once");
    qpoll(&ended, &disarmed, false); CHECK(ran_count == ran + 1, "never twice");
    /* B: the Now Playing Stop on an armed stopped gap */
    cat_queue gap_armed = qview("playlist", 23, "Autoplay Song", false, true, false, true);
    /* a skip in flight: the old track ended, native names no current item yet; Now Playing must not close for it */
    cat_queue skipping = qview("playlist", 23, NULL, false, true, true, true);
    qpoll(&ended, &gap_armed, false); view = VIEW_PLAYING; playing_return = VIEW_LIST; forget_now(); qpoll(&ended, &skipping, false);
    CHECK(view == VIEW_PLAYING && !queue_now(), "a pending skip between tracks keeps Now Playing open");
    qpoll(&ended, &gap_armed, false);
    scene("Q5-armed-stopped-gap");
    CHECK(spotify_owns_audio() && shown(stop_button) && !lv_obj_has_state(stop_button, LV_STATE_DISABLED) && lv_obj_get_x(stop_button) == 150
          && lv_obj_get_width(stop_button) == 60 && !shown(pause_button) && !shown(resume_button), "armed stopped gap: held, Stop takes the centre");
    before = sent_count; click(stop_button);
    CHECK(sent[before] == CAT_STOP && sent_generation[before] == 23, "Stop sent with the STATUS generation");
    respond(1, true, true, NULL, &ended); fake_queue = gap_armed; respond(1, true, false, NULL, NULL);
    CHECK(spotify_owns_audio(), "still armed after the ACK: held");
    cat_queue gap_off = gap_armed; gap_off.auto_enabled = false; qpoll(&ended, &gap_off, false);
    CHECK(!spotify_owns_audio(), "disarmed: released");
    /* C: a lost queue read after the ACK is ambiguous: the intent is dropped, ownership holds */
    qpoll(&ended, &refill, false);
    lh_intent lost = { .kind = LH_LIST, .list_type = 1, .pos = 5 }; ran = ran_count;
    CHECK(lh_gate(&lost) == 0 && lh_pending(), "intent kept");
    respond(1, true, true, NULL, &ended); respond(-1, false, false, "catalog_unavailable", NULL);
    CHECK(!lh_pending() && ran_count == ran && spotify_owns_audio(), "lost queue read: no release, intent dropped, still Spotify's");
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &ended); fake_queue = refill; respond(1, true, false, NULL, NULL);
    /* D: a queue that never disarms: the 15 s release deadline drops the intent and keeps ownership */
    lh_intent stuck = { .kind = LH_LIST, .list_type = 1, .pos = 1 }; ran = ran_count;
    CHECK(lh_gate(&stuck) == 0 && lh_pending(), "intent kept");
    respond(1, true, true, NULL, &ended); fake_queue = refill; respond(1, true, false, NULL, NULL);
    for(int i = 0; i < 27 && lh_pending(); i++) qpoll(&ended, &refill, false);
    CHECK(!lh_pending() && ran_count == ran && spotify_owns_audio(), "never disarmed: deadline cancels, nothing runs, still held");
    qpoll(&ended, &disarmed, false);
    /* F (review): a lost queue read, then INFO -> stopped/sink-off STATUS -> a NEW local tap before the fresh queue view:
     * the tap must not bypass Stop; only a fresh disarmed view releases */
    qpoll(&ended, &refill, false);
    lh_intent first = { .kind = LH_LIST, .list_type = 1, .pos = 2 }; ran = ran_count;
    CHECK(lh_gate(&first) == 0 && lh_pending(), "intent kept");
    respond(1, true, true, NULL, &ended); respond(-1, false, false, "catalog_unavailable", NULL);
    CHECK(!lh_pending() && !client.queue_capable && !queue_view(), "lost read: intent dropped, view and capability cleared");
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "re-INFO"); respond(1, true, false, NULL, NULL);
    respond(1, true, false, NULL, &ended);
    CHECK(valid && cat_busy(&client) && client.command == CAT_QUEUE_STATUS && !queue_view(), "re-pinned, stopped STATUS valid, fresh queue read in flight");
    CHECK(spotify_owns_audio() && owner_seen, "INFO->STATUS gap: still Spotify's (no fresh disarm proof)");
    lh_intent second = { .kind = LH_LIST, .list_type = 1, .pos = 3 }; before = sent_count;
    CHECK(lh_gate(&second) == 0 && lh_pending() && ran_count == ran && sent[before] == CAT_STOP && sent_generation[before] == 23,
          "a new local tap in the gap does not run directly: Spotify gets a Stop with the STATUS generation");
    respond(1, true, true, NULL, &ended); fake_queue = refill; respond(1, true, false, NULL, NULL);
    CHECK(ran_count == ran && lh_pending(), "the fresh view still refills: held");
    qpoll(&ended, &disarmed, false);
    CHECK(ran_count == ran + 1 && !lh_pending() && !spotify_owns_audio() && !pending.queue_latch, "fresh disarmed view: released once");
    /* G: compatibility: a re-pin to a native WITHOUT queue support ends the latch; a stopped STATUS is free */
    qpoll(&ended, &refill, false); CHECK(pending.queue_latch, "armed again");
    fake_queue_cap = false; fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &ended);
    lh_intent legacy = { .kind = LH_LIST, .list_type = 1, .pos = 1 };
    CHECK(!pending.queue_latch && !spotify_owns_audio() && lh_gate(&legacy) == 1, "legacy native: no latch, stopped is free, local goes straight through");
    fake_queue_cap = true; fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &ended); fake_queue = disarmed; respond(1, true, false, NULL, NULL);
    /* E: the view before the Stop already looks disarmed: still only a view read AFTER the ACK may release */
    cat_state pz = idle; playback(&pz, "paused", 23, false);
    qpoll(&pz, &disarmed, false);
    lh_intent fresh = { .kind = LH_LIST, .list_type = 1, .pos = 3 }; ran = ran_count;
    CHECK(lh_gate(&fresh) == 0 && lh_pending(), "paused: intent kept, Stop sent");
    respond(1, true, true, NULL, &ended);
    CHECK(ran_count == ran && lh_pending(), "the ACK reply alone (old disarmed view) does not release");
    fake_queue = disarmed; respond(1, true, false, NULL, NULL);
    CHECK(ran_count == ran + 1 && !lh_pending(), "the fresh disarmed view releases once");
    /* failure: previous/next disabled, nothing named from the queue */
    cat_state failed = play2; failed.playback.failed = true; qpoll(&failed, &q2, false); view = VIEW_PLAYING; render();
    CHECK(!queue_now() && !shown(prev_button) && !shown(next_button) && shown(now_back), "failed: no queue controls, Back to list");
    /* the legacy layout returns with a legacy native */
    fake_queue_cap = false; fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &play);
    view = VIEW_PLAYING; scene("Q3-legacy-playing");
    CHECK(!client.queue_capable && !shown(prev_button) && !shown(next_button) && lv_obj_get_x(stop_button) == 88, "legacy native: Stop and list as before");
    view = VIEW_HOME; hidden_reset(); spotify_catalog_visibility(true);
    /* the Apps launcher tile with the official icon, in apps.c's own grid geometry */
    hidden(panel, true);
    lv_obj_t *grid = lv_obj_create(screen); lv_obj_remove_style_all(grid); lv_obj_set_pos(grid, 44, 74); lv_obj_set_size(grid, 272, 252);
    lv_obj_set_style_pad_row(grid, 10, 0); lv_obj_set_style_pad_column(grid, 10, 0); lv_obj_set_flex_flow(grid, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_flex_align(grid, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER);
    lv_obj_t *placeholder = lv_obj_create(grid); lv_obj_remove_style_all(placeholder); lv_obj_set_size(placeholder, 128, 108);
    lv_obj_t *tile = spotify_launcher_tile(grid, header_back, "apps.spotify");
    lv_obj_update_layout(screen);
    lv_obj_t *mark = lv_obj_get_child(tile, 0), *name = lv_obj_get_child(tile, 1);
    CHECK(lv_obj_check_type(name, &lv_label_class) && !strcmp(text(name), PRODUCT_NAME), "launcher tile: named %s", PRODUCT_NAME);
    scene("A1-apps-launcher-tile");
    mark_drawn("launcher tile", mark, 40);
    lv_obj_delete(grid);
    /* a flavor's own app rows (Disco's 46 px Apps and Choose, its 28 px All apps icons): the mark alone, centred on black */
    for(int large = 0; large < 2; large++) {
    int side = large ? 46 : 28, size = large ? 40 : 24, edge = (side - size) / 2;
    lv_obj_t *shelf = lv_obj_create(screen); lv_obj_remove_style_all(shelf); lv_obj_set_size(shelf, side, side); lv_obj_set_pos(shelf, 60, 157);
    lv_obj_set_style_radius(shelf, side * 3 / 10, 0); lv_obj_set_style_bg_opa(shelf, LV_OPA_COVER, 0); lv_obj_set_style_bg_color(shelf, lv_color_hex(0x3A6EA5), 0);
    spotify_shelf_mark(shelf, large); scene(large ? "A2-shelf-mark" : "A3-shelf-mark-small");
    lv_obj_t *on = lv_obj_get_child(shelf, 0); lv_area_t in, out; lv_obj_get_coords(on, &in); lv_obj_get_coords(shelf, &out);
    CHECK(lv_obj_get_child_count(shelf) == 1 && in.x1 - out.x1 == edge && out.x2 - in.x2 == edge && in.y1 - out.y1 == edge && out.y2 - in.y2 == edge, "shelf mark: centred in %d px", side);
    CHECK(!lv_obj_has_flag(on, LV_OBJ_FLAG_CLICKABLE), "shelf mark: the row keeps its taps");
    mark_drawn(large ? "shelf" : "small shelf", on, size);
    lv_obj_delete(shelf); }
    /* a flavor's landing page (Disco: a 128 px circle at 116,38 with a 2 px border) */
    lv_obj_t *land = lv_obj_create(screen); lv_obj_remove_style_all(land); lv_obj_set_size(land, 128, 128); lv_obj_set_pos(land, 116, 38);
    lv_obj_set_style_radius(land, LV_RADIUS_CIRCLE, 0); lv_obj_set_style_bg_opa(land, LV_OPA_COVER, 0); lv_obj_set_style_bg_color(land, lv_color_black(), 0);
    lv_obj_set_style_border_width(land, 2, 0); lv_obj_set_style_border_color(land, lv_color_hex(0x808080), 0); lv_obj_set_style_clip_corner(land, true, 0);
    lv_obj_t *big = spotify_landing_mark(land); scene("A4-landing-mark");
    lv_area_t m; lv_obj_get_coords(big, &m);
    CHECK(lv_obj_get_parent(big) == land && m.x1 == 140 && m.x2 == 219 && m.y1 == 62 && m.y2 == 141, "landing mark: 80 px, centred (%d,%d..%d,%d)", (int)m.x1, (int)m.y1, (int)m.x2, (int)m.y2);
    mark_drawn("landing", big, 80);
    { int x1 = 360, x2 = 0, y1 = 360, y2 = 0;   /* what is drawn fills that box: scaled about its centre, not cut or shifted */
      for(int y = 60; y < 144; y++) for(int x = 140; x < 220; x++) {   /* inside the circle's border */
          const uint8_t *p = frame + (y * 360 + x) * 4; if(p[2] < 120) continue; x1 = LV_MIN(x1, x); x2 = LV_MAX(x2, x); y1 = LV_MIN(y1, y); y2 = LV_MAX(y2, y); }
      CHECK(abs(x1 - 143) <= 2 && abs(y1 - 65) <= 2 && abs(x2 - 215) <= 2 && abs(y2 - 137) <= 2, "landing mark: drawn at 80 px (%d,%d..%d,%d)", x1, y1, x2, y2); }
    lv_obj_delete(land); hidden(panel, false);
}
/* re-pin a native (a failed exchange, then INFO) and answer its first STATUS */
static void repin(const cat_state *s) {
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "re-INFO"); respond(1, true, false, NULL, NULL);
    CHECK(sent[sent_count - 1] == CAT_STATUS, "STATUS after INFO"); respond(1, true, false, NULL, s);
}
static void pill_inside(const char *name, lv_obj_t *o) {
    lv_area_t a; lv_obj_get_coords(o, &a);
    CHECK(shown(o) && clearance(&a) >= 8.0 && lv_area_get_width(&a) >= 44 && lv_area_get_height(&a) >= 44,
          "%s inside the glass (%.1f px) and >= 44 px (%dx%d)", name, clearance(&a), lv_area_get_width(&a), lv_area_get_height(&a));
}
/* Cold boot: native signs in from the saved grant with no Wi-Fi yet and a 2020 clock; every failed attempt is a new
 * instance on a rebound socket. The screen says what native waits for and offers Try again (recovery_retry). */
static void boot_recovery_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = false; fake_page = 0; fake_filter = false; fake_recovery_retry = true;
    cat_state r = base_state(); r.grant_present = false; r.busy = true; snprintf(r.phase, sizeof r.phase, "recovering");
    snprintf(r.authorization.phase, sizeof r.authorization.phase, "idle"); playback(&r, "idle", 0, false);
    r.recovery.present = true; r.recovery.waiting_for_network = true; r.recovery.retry_in_ms = 16000;
    sp_test_wifi = false; repin(&r);
    CHECK(client.recovery_retry_capable, "boot: recovery_retry advertised");
    scene("A10-boot-no-wifi");
    CHECK(shown(auth_panel) && !strcmp(text(auth_title), "DISC isn't on Wi-Fi") && !strcmp(text(auth_hint), WIFI_RECOVERY),
          "boot without Wi-Fi says so: %s", text(auth_hint));
    CHECK(shown(recovery_wifi) && !shown(recovery_retry) && !shown(recovery_stop) && !shown(playback_label) && !shown(wifi_button) && shown(recovery_signout),
          "no Wi-Fi: the Wi-Fi pill beside Sign out; no Stop, no overlapping sign-in Wi-Fi button");
    pill_inside("recovery Wi-Fi", recovery_wifi);
    int wo = wifi_opens; click(recovery_wifi); CHECK(wifi_opens == wo + 1, "recovery Wi-Fi pill opens Wi-Fi settings");
    /* the link is up but native has no default route yet */
    sp_test_wifi = true; status(&r);
    scene("A10b-boot-no-route");
    CHECK(!strcmp(text(auth_title), "Waiting for the internet") && shown(recovery_retry) && !lv_obj_has_state(recovery_retry, LV_STATE_DISABLED),
          "link up, no route yet: waiting for the internet, Try again offered: %s", text(auth_hint));
    /* backing off after a failed attempt */
    r.recovery.waiting_for_network = false; r.recovery.retry_in_ms = 15200; status(&r);
    scene("A11-boot-retry-countdown");
    CHECK(!strcmp(text(auth_title), "Can't reach Spotify") && !strcmp(text(auth_hint), "Your sign-in is saved.\nTrying again in 16 s"), "countdown hint: %s", text(auth_hint));
    pill_inside("Try again", recovery_retry); pill_inside("recovery Sign out", recovery_signout);
    lv_area_t ra, sa; lv_obj_get_coords(recovery_retry, &ra); lv_obj_get_coords(recovery_signout, &sa);
    CHECK(ra.x2 < sa.x1 && ra.y1 == sa.y1 && 180 - ra.x1 == sa.x2 + 1 - 180, "Try again and Sign out side by side, symmetric about the centre");
    CHECK(lv_obj_get_style_bg_color(recovery_retry, 0).green > lv_obj_get_style_bg_color(recovery_retry, 0).red, "Try again is the green primary");
    int before = sent_count, t0 = toasts; click(recovery_retry);
    CHECK(sent_count == before + 1 && sent[before] == CAT_RECOVERY_RETRY, "Try again sends recovery_retry");
    CHECK(lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "no second tap while it is in flight");
    respond(1, true, true, NULL, &r);
    CHECK(lv_obj_has_state(recovery_retry, LV_STATE_DISABLED) && toasts == t0, "accepted: no toast, held until STATUS can show the attempt");
    r.recovery.retry_in_ms = 0; status(&r);
    CHECK(!strcmp(text(auth_title), "Connecting to Spotify") && !strcmp(text(auth_hint), "Signing in with the sign-in\nsaved on this DISC...") && lv_obj_has_state(recovery_retry, LV_STATE_DISABLED),
          "attempt running: says so, Try again disabled");
    fake_now += 2000; r.recovery.retry_in_ms = 1000; status(&r);
    CHECK(!lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "the next backoff: Try again again");
    t0 = toasts; click(recovery_retry); respond(1, false, false, "not_recovering", &r);
    CHECK(toasts == t0 + 1 && !strcmp(last_toast, "Still connecting to Spotify..."), "refused retry (native moved on): %s", last_toast);
    /* the next attempt's epoch rebinds the socket: the brief miss keeps this screen, never the library behind it */
    fake_now += 2000; tick(NULL); respond(-1, false, false, "catalog_restarted", NULL);
    render(); scene("A12-boot-socket-rebind");
    CHECK(shown(auth_panel) && !shown(home) && !strcmp(text(auth_title), "Can't reach Spotify") && shown(recovery_retry)
          && lv_obj_has_state(recovery_retry, LV_STATE_DISABLED) && lv_obj_has_state(recovery_signout, LV_STATE_DISABLED),
          "socket rebind: the recovery screen is held, its actions disabled");
    t0 = toasts; begin(CAT_RECOVERY_RETRY, NULL, 0, 0, 0);
    CHECK(toasts == t0 + 1 && !strcmp(last_toast, "Still connecting to Spotify..."), "a refused request while connecting: %s", last_toast);
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "re-INFO after the rebind"); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &r);
    CHECK(shown(recovery_retry) && !lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "new instance: Try again again");
    /* a native without recovery_retry: no Try again, no meaningless Stop; Sign out alone, centred */
    fake_recovery_retry = false; r.recovery.present = false; repin(&r);
    scene("A13-recovery-legacy");
    CHECK(!shown(recovery_retry) && !shown(recovery_stop) && !shown(recovery_wifi) && shown(recovery_signout) && lv_obj_get_style_x(recovery_signout, 0) == RECOVERY_ALONE_X
          && !strcmp(text(auth_hint), "Using the sign-in saved\non this DISC"), "legacy recovery: Sign out alone, centred, no promise it cannot show");
    pill_inside("lone Sign out", recovery_signout);
    lv_obj_get_coords(recovery_signout, &sa); CHECK(180 - sa.x1 == sa.x2 + 1 - 180, "lone Sign out is centred");
    /* a track being restored (a legacy native's recovery with playback still active) keeps Stop */
    playback(&r, "paused", 4, false); status(&r);
    CHECK(shown(recovery_stop) && shown(playback_label) && !shown(recovery_retry) && lv_obj_get_style_x(recovery_signout, 0) == RECOVERY_RIGHT_X, "restoring a track keeps Stop");
    playback(&r, "idle", 0, false); status(&r);
    sp_test_wifi = true;
}
static void wifi_resume_flows(void) {
    cat_state s=base_state();s.reconnecting=true;s.grant_present=false;s.busy=true;
    snprintf(s.phase,sizeof s.phase,"recovering");snprintf(s.authorization.phase,sizeof s.authorization.phase,"idle");
    playback(&s,"paused",4,false);status(&s);sheet=SHEET_NONE;view=VIEW_PLAYING;render();
    held_title[0]=0;render();
    CHECK(!text(now_title)[0],"unnamed reconnect leaves the track title blank");
    CHECK(shown(resume_button)&&!shown(pause_button)&&!lv_obj_has_state(resume_button,LV_STATE_DISABLED),"paused reconnect intent offers Play in the centre");
    scene("N8-wifi-reconnecting");
    CHECK(shown(now_panel)&&!shown(auth_panel)&&!strcmp(playback_text(),"Reconnecting..."),"recovery stays on Now Playing");
    CHECK(spotify_owns_audio()&&!spotify_home_playing(),"resume intent keeps ownership without claiming playing");
    CHECK(shown(stop_button)&&!lv_obj_has_state(stop_button,LV_STATE_DISABLED),"reconnecting keeps a fenced Stop available");
    int before=sent_count;click(resume_button);
    CHECK(sent[before]==CAT_RESUME&&sent_generation[before]==4,"recovery Resume carries the current playback fence");
    respond(1,true,true,NULL,&s);
    CHECK(!gate_busy(&pending.control)&&!lv_obj_has_state(stop_button,LV_STATE_DISABLED),"accepted recovery Pause leaves Stop available during the outage");
    playback(&s,"playing",4,false);status(&s);render();
    CHECK(shown(pause_button)&&!shown(resume_button),"playing reconnect intent offers Pause");
    { cat_state qs=s; qs.playback.has_position=true;qs.playback.position_ms=93700;qs.playback.has_duration=true;qs.playback.duration_ms=250000;
      /* a v8.4 native with queue + seek + position, and a present queue view naming the track (#53) */
      bool qc=client.queue_capable,sc=client.seek_capable,pc=client.position_capable;
      client.queue_capable=client.seek_capable=client.position_capable=true;
      status(&qs); client.queue=qview("album",4,"Queue Song",true,true,false,false); client.queue.present=true;
      snprintf(client.queue.instance,sizeof client.queue.instance,"%s",client.native_instance); render(); scene("N9-wifi-reconnecting-queue");
      CHECK(named()&&!strcmp(text(now_title),"Queue Song"),"#53: the reconnecting queue track is named (%s)",text(now_title));
      CHECK(!shown(now_ring)&&!shown(now_time)&&!can_seek(),"#51: no frozen, scrubbable ring while reconnecting");
      CHECK(shown(stop_button)&&shown(now_list)&&!shown(prev_button)&&!shown(next_button)&&lv_obj_get_x(stop_button)+lv_obj_get_x(now_list)+TARGET_S==360,
            "#52: the reconnecting row is Stop | Play/Pause | List, symmetric about the centre");
      memset(&client.queue,0,sizeof client.queue); client.queue_capable=qc;client.seek_capable=sc;client.position_capable=pc; status(&s); render(); }
    before=sent_count;click(pause_button);CHECK(sent[before]==CAT_PAUSE,"centre toggles back to Pause");respond(1,true,true,NULL,&s);
    client.queue_capable=true;
    lh_intent source = { .kind = LH_SOURCE_MODE, .pos = 1 }; int ran_before = ran_count;
    CHECK(lh_gate(&source)==0&&lh_pending(),"source change sends fenced hand-off Stop during recovery");
    s.reconnecting=false;s.busy=false;playback(&s,"stopped",4,false);respond(1,true,true,NULL,&s);
    CHECK(rel.active&&rel.acked,"recovery Stop ACK retains hand-off until settled status");
    fake_queue=qview("none",0,NULL,false,false,false,false);respond(1,true,false,NULL,NULL);
    CHECK(!rel.active&&!spotify_owns_audio()&&!lh_pending()&&ran_count==ran_before+1&&ran[ran_before].kind==LH_SOURCE_MODE&&ran[ran_before].pos==1,
          "fresh disarmed queue executes retained source change once without a grant");
    /* Normal playback uses the same source hand-off as reconnecting. */
    s=base_state();playback(&s,"playing",5,true);status(&s);render();
    before=sent_count;ran_before=ran_count;
    CHECK(lh_gate(&source)==0&&lh_pending()&&sent_count==before+1&&sent[before]==CAT_STOP,
          "normal Spotify source change requests fenced Stop");
    playback(&s,"stopped",5,false);respond(1,true,true,NULL,&s);
    fake_queue=qview("none",0,NULL,false,false,false,false);respond(1,true,false,NULL,NULL);
    CHECK(!lh_pending()&&!spotify_owns_audio()&&ran_count==ran_before+1&&ran[ran_before].kind==LH_SOURCE_MODE,
          "normal Spotify source change runs once after settled release");
    client.queue_capable=false;
    s.reconnecting=true;s.busy=true;
    playback(&s,"closed",4,false);s.playback.failed=true;status(&s);view=VIEW_PLAYING;render();
    CHECK(shown(now_state)&&!strcmp(text(now_state),"Reconnecting..."),"joined or failed old owner still shows reconnecting");
    view=VIEW_LIST;render();scene("L8-wifi-reconnecting");
    CHECK(shown(pill)&&!strcmp(text(pill_text),"Reconnecting..."),"mini-player shows reconnecting");
    CHECK(lv_obj_get_style_text_align(pill_text,0)==LV_TEXT_ALIGN_CENTER,"reconnecting text is centred inside the pill label");
    CHECK(lv_text_get_width(text(pill_text),(uint32_t)strlen(text(pill_text)),lv_obj_get_style_text_font(pill_text,0),0)<=lv_obj_get_width(pill_text),"reconnecting fits the mini-player at every font size");
}
/* ---------------- sign-in errors and recovery (ui-review P1-1, P1-2): never a dead end ----------------
 * Every signed-out error has one actionable button; a failed pair-code fetch retries by itself with a backoff and says so
 * with Try again; nothing asks the user to "open the link below" while no link or code shows. */
static bool says_open_link(lv_obj_t *o) {
    if(!shown(o)) return false;
    if(lv_obj_check_type(o, &lv_label_class) && strstr(lv_label_get_text(o), "link below")) return true;
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) if(says_open_link(lv_obj_get_child(o, i))) return true;
    return false;
}
static bool one_action(void) {   /* the auth screen offers an enabled way on */
    lv_obj_t *const b[] = { sign_in, restart_button, pair_retry, wifi_button, erase_signin, erase_wifi, erase_signout, logout_retry, trouble_primary, trouble_secondary };
    for(unsigned i = 0; i < sizeof b / sizeof *b; i++) if(shown(b[i]) && !lv_obj_has_state(b[i], LV_STATE_DISABLED)) return true;
    return false;
}
static cat_state signed_out_state(const char *phase, const char *auth_phase, const char *error, uint64_t id) {
    cat_state s = base_state(); s.grant_present = false; playback(&s, "idle", 0, false);
    snprintf(s.phase, sizeof s.phase, "%s", phase); snprintf(s.authorization.phase, sizeof s.authorization.phase, "%s", auth_phase);
    snprintf(s.error, sizeof s.error, "%s", error ? error : ""); s.authorization.id = id; return s;
}
static void signin_error_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = false; fake_page = 0; fake_filter = false; fake_recovery_retry = false; sp_test_wifi = true;
    cat_state out = signed_out_state("signed_out", "idle", NULL, 0);
    repin(&out);
    int before = sent_count; click(sign_in); CHECK(sent[before] == CAT_AUTHORIZE, "sign-in: Sign in authorizes");
    cat_state pair = signed_out_state("awaiting_user", "awaiting_user", NULL, 9);
    pair.authorization.cancelable = true; pair.authorization.remaining_ms = 200000;
    snprintf(pair.authorization.phone_url, sizeof pair.authorization.phone_url, "https://www.spotify.com/pair");
    respond(1, true, true, NULL, &pair);
    CHECK(cat_busy(&client) && client.command == CAT_PAIRING, "pair: the code is fetched once awaiting");
    scene("A17-pair-code-fetching");
    CHECK(!strcmp(text(auth_title), "Pair your Spotify account") && !strcmp(text(auth_hint), "Getting your code...") && !says_open_link(screen)
          && !shown(auth_code_box) && !shown(pair_retry) && shown(cancel_auth), "pair: fetching says so, never 'open the link below' without a link (%s)", text(auth_hint));
    /* refused: the screen says so, offers Try again, and fetches again by itself after 2 s */
    int t0 = toasts; respond(1, false, false, "pairing_unavailable", NULL);
    scene("A16-pair-code-failed");
    CHECK(!strcmp(text(auth_title), "Couldn't get a sign-in code") && strstr(text(auth_hint), "Trying again in 2 s") && shown(pair_retry)
          && !lv_obj_has_state(pair_retry, LV_STATE_DISABLED) && shown(cancel_auth) && !shown(auth_code_box) && !says_open_link(screen) && toasts == t0,
          "pair failed: said on the screen with Try again and Cancel, no toast (%s)", text(auth_hint));
    { lv_area_t r, c; lv_obj_get_coords(pair_retry, &r); lv_obj_get_coords(cancel_auth, &c); pill_inside("pair Try again", pair_retry);
      CHECK(r.y2 + 16 < c.y1 && 180 - r.x1 == r.x2 + 1 - 180, "pair Try again sits centred above Cancel, apart"); }
    CHECK(poll_interval() == 1000, "pair: STATUS every second while a code is awaited (%u)", (unsigned)poll_interval());
    before = sent_count; status(&pair);
    CHECK(count_sent(CAT_PAIRING, before) == 0, "pair: no refetch before the backoff");
    status(&pair);
    CHECK(count_sent(CAT_PAIRING, before) == 1 && cat_busy(&client) && client.command == CAT_PAIRING, "pair: fetched again by itself after 2 s");
    render(); CHECK(!strcmp(text(auth_hint), "Trying again...") && lv_obj_has_state(pair_retry, LV_STATE_DISABLED), "pair: in flight, Try again waits");
    respond(-1, false, false, "request_timeout", NULL);   /* no answer: a re-pin of the same native keeps the backoff */
    render(); CHECK(shown(pair_retry) && !strcmp(text(auth_title), "Couldn't get a sign-in code"), "pair: a lost answer keeps the error through the miss");
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "pair: re-INFO"); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &pair);
    before = sent_count; status(&pair); status(&pair);
    CHECK(count_sent(CAT_PAIRING, before) == 0 && strstr(text(auth_hint), "Trying again in"), "pair: the 4 s backoff holds across the re-pin (%s)", text(auth_hint));
    /* Try again fetches now */
    before = sent_count; click(pair_retry);
    CHECK(sent_count == before + 1 && sent[before] == CAT_PAIRING, "pair: Try again fetches at once");
    respond(1, true, false, NULL, NULL);
    CHECK(shown(auth_code_box) && !strcmp(text(auth_code), "SYNTH-CODE") && !shown(pair_retry) && !strcmp(text(auth_hint), "spotify.com/pair"),
          "pair: the code and its link show, Try again gone");
    /* P2-6: the countdown redraws once a second, not every 100 ms */
    status(&pair);
    { unsigned r0 = render_calls; for(int i = 0; i < 9; i++) { fake_now += 100; tick(NULL); }
      CHECK(tick_period() == 1000 && render_calls - r0 <= 1 && !cat_busy(&client), "pair: the countdown renders at 1 Hz (%u renders in 0.9 s, tick %u ms)",
            render_calls - r0, (unsigned)tick_period()); }
    /* no Wi-Fi while the fetch fails: says so */
    clear_code(); code_failures = 1; code_retry_at = fake_now + 3000; sp_test_wifi = false; render();
    CHECK(!strcmp(text(auth_title), "Connect DISC to Wi-Fi") && shown(pair_retry), "pair failed without Wi-Fi: says Wi-Fi, keeps Try again");
    sp_test_wifi = true; click(cancel_auth); respond(1, true, true, NULL, &out);

    /* every signed-out error has its action */
    cat_state expired = signed_out_state("expired", "expired", NULL, 9); status(&expired);
    scene("A19-code-expired");
    CHECK(shown(sign_in) && !strcmp(text(sign_in_label), "Get a new code") && one_action(), "expired: Get a new code (%s)", text(sign_in_label));
    CHECK(poll_interval() == 5000, "P2-6: signed out with nothing under way, STATUS every 5 s (%u)", (unsigned)poll_interval());
    cat_state denied = signed_out_state("denied", "denied", NULL, 9); status(&denied);
    CHECK(shown(sign_in) && !strcmp(text(sign_in_label), "Sign in") && one_action(), "declined: Sign in");
    cat_state failed = signed_out_state("error", "error", "authorization_failed", 9); status(&failed);
    scene("A15-signin-error");
    CHECK(!strcmp(text(auth_title), "Sign-in didn't work") && shown(sign_in) && !strcmp(text(sign_in_label), "Try again") && !shown(restart_button) && one_action(),
          "authorization failed: Try again (%s)", text(auth_title));
    before = sent_count; click(sign_in); CHECK(sent[before] == CAT_AUTHORIZE, "authorization failed: Try again signs in again");
    respond(1, true, false, "busy", &failed);
    cat_state vault = signed_out_state("error", "error", "vault_failed", 9); status(&vault);
    scene("A14-vault-failed");
    CHECK(!strcmp(text(auth_title), "Couldn't save your sign-in") && strstr(text(auth_hint), "Restart sign-in") && shown(restart_button) && !shown(sign_in)
          && !strcmp(text(lv_obj_get_child(restart_button, 0)), "Restart sign-in") && one_action() && shown(trouble_code) && !strcmp(text(trouble_code), "Code A-06"),
          "vault failed: Restart sign-in, Code A-06 (%s)", text(auth_title));
    pill_inside("Restart sign-in", restart_button);
    /* Restart Spotify: recovery_retry on a v8.6 native, authorize otherwise; a refusal says what will help */
    before = sent_count; click(restart_button); CHECK(sent[before] == CAT_AUTHORIZE, "restart (no recovery_retry): authorize");
    CHECK(lv_obj_has_state(restart_button, LV_STATE_DISABLED), "restart: no second tap while it is in flight");
    t0 = toasts; respond(1, false, false, "recovery_required", &vault);
    scene("A18-restart-refused");
    CHECK(restart_refused && strstr(text(auth_hint), "Restart " PRODUCT_NAME " to fix it") && toasts == t0 + 1 && shown(restart_button) && one_action()
          && !strcmp(text(lv_obj_get_child(restart_button, 0)), "Restart " PRODUCT_NAME),
          "restart refused: said, and the button restarts the service (%s / %s)", text(auth_hint), last_toast);
    pill_inside("Restart SpotiDisc (sign-in)", restart_button);
    fake_recovery_retry = true; repin(&vault);
    CHECK(!restart_refused && strstr(text(auth_hint), "Restart sign-in"), "a re-pinned native: Restart may work again");
    before = sent_count; click(restart_button); CHECK(sent[before] == CAT_RECOVERY_RETRY, "restart (v8.6): recovery_retry");
    cat_state rec = signed_out_state("recovering", "idle", NULL, 0); rec.busy = true; respond(1, true, true, NULL, &rec);
    CHECK(!restart_refused && shown(auth_panel) && !strcmp(text(auth_title), "Connecting to Spotify"), "restart accepted: native signs in again from the saved grant (%s)", text(auth_title));
    cat_state unsure = signed_out_state("save_unconfirmed", "save_unconfirmed", "vault_unconfirmed", 9); status(&unsure);
    scene("A14b-save-unconfirmed");
    CHECK(!strcmp(text(auth_title), "Sign-in may not be saved") && shown(restart_button) && one_action() && !strcmp(text(trouble_code), "Code A-07"), "save unconfirmed: Restart sign-in, A-07");
    cat_state other = signed_out_state("error", "error", "operation_failed", 0); status(&other);
    CHECK(!strcmp(text(auth_title), "Sign-in needs a restart") && shown(restart_button) && one_action() && !strcmp(text(trouble_code), "Code A-09"), "an operation failure: Restart sign-in (%s)", text(auth_title));
    cat_state setup = signed_out_state("error", "idle", "setup_required", 0); status(&setup);
    CHECK(shown(sign_in) && !shown(restart_button) && one_action(), "setup required: Sign in");
    sp_test_wifi = false; status(&other);
    CHECK(!strcmp(text(auth_title), "Connect DISC to Wi-Fi") && shown(wifi_button) && !shown(restart_button) && one_action(), "no Wi-Fi: the Wi-Fi button");
    sp_test_wifi = true; fake_recovery_retry = false;
    cat_state in = base_state(); repin(&in);
}
/* ---------------- v8.7 auth recovery: a refused or unsaved sign-in, said and resolved without a restart ----------------
 * Native stays up signed out with the reason (credentials_refused, premium_required, client_banned, authentication_failed),
 * or logout_failed; with INFO auth_recovery:1 the vault states take Authorize (erase + pair) and Logout (erase) too. */
static bool label_fits(lv_obj_t *label) {   /* every line of the label's own text inside its box, nothing dotted */
    lv_point_t size; const char *t = text(label);
    lv_text_get_size(&size, t, lv_obj_get_style_text_font(label, 0), lv_obj_get_style_text_letter_space(label, 0), lv_obj_get_style_text_line_space(label, 0), LV_COORD_MAX, LV_TEXT_FLAG_NONE);
    lv_obj_update_layout(label);
    return size.x <= lv_obj_get_content_width(label) && size.y <= lv_obj_get_content_height(label);
}
static void refusal_screen(const char *name, const char *title, lv_obj_t *const *buttons, unsigned count) {
    scene(name);
    CHECK(shown(auth_panel) && !strcmp(text(auth_title), title), "%s: title \"%s\"", name, text(auth_title));
    CHECK(label_fits(auth_title) && label_fits(auth_hint), "%s: title and hint fit their boxes (%s / %s)", name, text(auth_title), text(auth_hint));
    lv_area_t t, h; lv_obj_get_coords(auth_title, &t); lv_obj_get_coords(auth_hint, &h);
    CHECK(t.y2 < h.y1, "%s: the hint sits under the title (%d < %d)", name, t.y2, h.y1);
    CHECK(!shown(restart_button) && one_action(), "%s: an actionable button, never Restart Spotify", name);
    for(unsigned i = 0; i < count; i++) {
        lv_area_t b; lv_obj_get_coords(buttons[i], &b); pill_inside(name, buttons[i]);
        CHECK(h.y2 < b.y1 && !lv_obj_has_state(buttons[i], LV_STATE_DISABLED), "%s: %s under the hint, enabled", name, action_of(buttons[i]));
        CHECK(label_fits(lv_obj_get_child(buttons[i], 0)) || lv_obj_get_width(lv_obj_get_child(buttons[i], 0)) <= lv_obj_get_width(buttons[i]) - 24,
              "%s: \"%s\" fits its pill", name, lv_label_get_text(lv_obj_get_child(buttons[i], 0)));
    }
}
static void auth_recovery_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = true; fake_page = 20; fake_filter = false; fake_recovery_retry = true; fake_auth_recovery = true; sp_test_wifi = true;
    cat_state premium = signed_out_state("signed_out", "error", "premium_required", 0);
    repin(&premium);
    CHECK(client.auth_recovery_capable, "auth_recovery advertised");
    /* every refusal and the vault-trouble states pair the way on with a confirm-gated Sign out (erase, no network) */
    lv_obj_t *const pair[] = { erase_signin, erase_signout };
    refusal_screen("A20-premium-required", "Spotify Premium needed", pair, 2);
    CHECK(!shown(sign_in) && !shown(logout_retry) && !strcmp(text(erase_signin_label), "Sign in"),
          "premium: a fresh sign-in beside Sign out, no lone pill (%s)", text(erase_signin_label));
    { lv_area_t l, r; lv_obj_get_coords(erase_signin, &l); lv_obj_get_coords(erase_signout, &r);
      CHECK(l.x2 < r.x1 && l.y1 == r.y1 && 180 - l.x1 == r.x2 + 1 - 180, "premium: the pills side by side, symmetric about the centre"); }
    int before = sent_count; click(erase_signin); CHECK(sent[before] == CAT_AUTHORIZE, "premium: Sign in pairs again (authorize)");
    respond(1, true, false, "busy", &premium);
    cat_state refused = signed_out_state("signed_out", "error", "credentials_refused", 0); status(&refused);
    refusal_screen("A21-credentials-refused", "Saved sign-in refused", pair, 2);
    /* the saved sign-in is still on the DISC: never claim it was removed, and offer the erase explicitly */
    CHECK(!strcmp(text(erase_signin_label), "Sign in") && !strstr(text(auth_hint), "removed") && shown(erase_signout),
          "refused: honest hint, Sign in beside Sign out (%s)", text(auth_hint));
    before = sent_count; click(erase_signin); CHECK(sent[before] == CAT_AUTHORIZE, "refused: Sign in authorizes");
    respond(1, true, false, "busy", &refused);
    cat_state failed = signed_out_state("signed_out", "error", "authentication_failed", 0); status(&failed);
    refusal_screen("A23-auth-failed", "Couldn't sign in", pair, 2);
    CHECK(!strcmp(text(erase_signin_label), "Sign in") && shown(erase_signout), "authentication failed: Sign in beside Sign out");
    /* client_banned: neutral two-line title and no unprovable account-safety claim, Try again beside Sign out */
    cat_state banned = signed_out_state("signed_out", "error", "client_banned", 0); status(&banned);
    refusal_screen("A22-client-banned", "Spotify can't be reached\nfrom DISC right now", pair, 2);
    CHECK(!shown(sign_in) && !strcmp(text(erase_signin_label), "Try again") && !strstr(text(auth_hint), "account is fine"),
          "banned: Try again and Sign out, no account-safety claim (%s)", text(auth_hint));
    { lv_area_t l, r; lv_obj_get_coords(erase_signin, &l); lv_obj_get_coords(erase_signout, &r);
      CHECK(l.x2 < r.x1 && l.y1 == r.y1 && 180 - l.x1 == r.x2 + 1 - 180, "banned: the pills side by side, symmetric about the centre"); }
    before = sent_count; click(erase_signin); CHECK(sent[before] == CAT_AUTHORIZE, "banned: Try again authorizes");
    respond(1, true, false, "busy", &banned);
    /* a brief poll miss keeps the screen, its pills disabled */
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "request_timeout", NULL); render();
    CHECK(shown(auth_panel) && !strcmp(text(auth_title), "Spotify can't be reached\nfrom DISC right now") && shown(erase_signin) && shown(erase_signout)
          && lv_obj_has_state(erase_signin, LV_STATE_DISABLED) && lv_obj_has_state(erase_signout, LV_STATE_DISABLED), "banned: held through a miss, disabled");
    fake_now += poll_gap(600); tick(NULL); CHECK(sent[sent_count - 1] == CAT_INFO, "banned: re-INFO"); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &banned);
    /* Sign out: the confirm sheet stays up although nothing is granted, then Logout erases with the playback fence */
    click(erase_signout); CHECK(sheet == SHEET_CONFIRM, "banned: Sign out asks first");
    status(&banned); CHECK(sheet == SHEET_CONFIRM && shown(sheet_confirm), "banned: the confirm sheet stays over a refused sign-in");
    scene("A26-erase-signout-confirm");
    before = sent_count; click(confirm_signout);
    CHECK(sent_count == before + 1 && sent[before] == CAT_LOGOUT && sent_generation[before] == 0 && sheet == SHEET_NONE, "banned: Sign out sends logout");
    respond(1, true, true, NULL, &banned);
    CHECK(pending.logout && lv_obj_has_state(erase_signout, LV_STATE_DISABLED) && lv_obj_has_state(erase_signin, LV_STATE_DISABLED), "banned: held until STATUS shows the erase");
    cat_state out = signed_out_state("signed_out", "idle", NULL, 0); status(&out);
    CHECK(!pending.logout && !strcmp(text(auth_title), "Listen on DISC") && shown(sign_in) && !shown(erase_signout), "erased: the plain sign-in screen");
    /* logout_failed: Try again repeats the Logout, and stays reachable without Wi-Fi (Logout needs no network) */
    cat_state unerased = signed_out_state("signed_out", "error", "logout_failed", 0); status(&unerased);
    lv_obj_t *const retry[] = { logout_retry };
    refusal_screen("A25-logout-failed", "Couldn't sign out", retry, 1);
    CHECK(!shown(sign_in) && !shown(erase_signin) && !shown(erase_wifi), "logout failed: Try again alone");
    /* a failed unlink/dir-sync may leave no files, or some: the hint keeps the uncertainty, never claims it is still there */
    CHECK(strstr(text(auth_hint), "may still be") && !strstr(text(auth_hint), "is still on"), "logout failed: honest uncertainty, not a definite claim (%s)", text(auth_hint));
    before = sent_count; click(logout_retry); CHECK(sent[before] == CAT_LOGOUT, "logout failed: Try again signs out again");
    respond(1, true, true, NULL, &unerased);
    sp_test_wifi = false; status(&unerased);
    CHECK(!strcmp(text(auth_title), "Couldn't sign out") && shown(logout_retry) && !lv_obj_has_state(logout_retry, LV_STATE_DISABLED) && !shown(wifi_button),
          "logout failed without Wi-Fi: Try again still works, never the Wi-Fi screen (%s)", text(auth_title));
    before = sent_count; click(logout_retry); CHECK(sent[before] == CAT_LOGOUT, "logout failed offline: Try again still signs out");
    respond(1, true, true, NULL, &unerased); sp_test_wifi = true;
    cat_state unerased_vault = signed_out_state("error", "idle", "logout_failed", 0); status(&unerased_vault);
    CHECK(shown(logout_retry) && !strcmp(text(auth_title), "Couldn't sign out"), "logout failed after a vault erase: the same screen");
    /* the vault states: Sign in (authorize, which erases) and Sign out, never recovery_retry */
    cat_state vault = signed_out_state("error", "error", "vault_failed", 9); status(&vault);
    refusal_screen("A24-vault-failed-erase", "Couldn't save your sign-in", pair, 2);
    CHECK(!strcmp(text(erase_signin_label), "Sign in") && strstr(text(auth_hint), "Sign in again") && !shown(sign_in), "vault: Sign in and Sign out (%s)", text(auth_hint));
    before = sent_count; click(erase_signin); CHECK(sent[before] == CAT_AUTHORIZE, "vault: Sign in authorizes, not recovery_retry");
    cat_state pairing = signed_out_state("requesting_code", "requesting_code", NULL, 10); pairing.busy = true; respond(1, true, true, NULL, &pairing);
    CHECK(!strcmp(text(auth_title), "Getting a sign-in code...") && !shown(erase_signin), "vault: the new sign-in starts");
    cat_state unsure = signed_out_state("save_unconfirmed", "save_unconfirmed", "vault_unconfirmed", 9); status(&unsure);
    refusal_screen("A24b-save-unconfirmed-erase", "Sign-in may not be saved", pair, 2);
    click(erase_signout); CHECK(sheet == SHEET_CONFIRM, "unsure: Sign out asks first");
    before = sent_count; click(confirm_signout); CHECK(sent[before] == CAT_LOGOUT, "unsure: Sign out erases");
    respond(1, true, true, NULL, &unsure); status(&out);
    /* without Wi-Fi the refusal screens keep their own words and their Sign out; the left pill becomes Wi-Fi settings
     * (authorize needs the network), and the plain "Connect DISC to Wi-Fi" screen is never shown over an erase screen */
    sp_test_wifi = false; status(&premium);
    lv_obj_t *const pair_wifi[] = { erase_wifi, erase_signout };
    refusal_screen("A27-premium-no-wifi", "Spotify Premium needed", pair_wifi, 2);
    CHECK(!shown(sign_in) && !shown(erase_signin) && !shown(wifi_button), "premium without Wi-Fi: Wi-Fi settings beside Sign out, not the Wi-Fi screen (%s)", text(auth_title));
    { int wo = wifi_opens; before = sent_count; click(erase_wifi); CHECK(wifi_opens == wo + 1 && sent_count == before, "premium offline: the left pill opens Wi-Fi settings"); }
    click(erase_signout); CHECK(sheet == SHEET_CONFIRM, "premium offline: Sign out still asks first");
    before = sent_count; click(confirm_signout); CHECK(sent[before] == CAT_LOGOUT, "premium offline: Sign out erases without the network");
    respond(1, true, true, NULL, &premium);
    status(&banned); CHECK(shown(erase_wifi) && shown(erase_signout) && !shown(erase_signin) && !shown(wifi_button)
          && !strcmp(text(auth_title), "Spotify can't be reached\nfrom DISC right now"), "banned without Wi-Fi: Wi-Fi settings beside Sign out");
    status(&vault); CHECK(shown(erase_wifi) && shown(erase_signout) && !shown(erase_signin) && strstr(text(auth_hint), "Wi-Fi"),
          "vault without Wi-Fi: Wi-Fi settings beside Sign out, the hint points to Wi-Fi (%s)", text(auth_hint));
    sp_test_wifi = true;
    /* an older native (no auth_recovery, so no opted-in reasons): the vault states keep Restart Spotify */
    fake_auth_recovery = false; repin(&vault);
    CHECK(!client.auth_recovery_capable && shown(restart_button) && !shown(erase_signin) && strstr(text(auth_hint), "Restart sign-in"), "legacy vault: Restart sign-in");
    before = sent_count; click(restart_button); CHECK(sent[before] == CAT_RECOVERY_RETRY, "legacy vault: the v8.6 restart");
    respond(1, false, false, "not_recovering", &vault);
    fake_recovery_retry = false; fake_v8 = false; fake_page = 0;
    cat_state in = base_state(); repin(&in);
}
/* ---------------- opening or waking the screen (ui-review P1-3): the last valid state stays, no "Connecting" flash ---------------- */
static void wake_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = false; fake_page = 0; fake_filter = false; fake_recovery_retry = false;
    cat_state play = base_state(); with_tracks(&play, 5, 0, true, NULL); playback(&play, "playing", 71, true);
    repin(&play);
    snprintf(now_track, sizeof now_track, "Wake Song"); snprintf(now_by, sizeof now_by, "Wake Band");
    snprintf(now_instance, sizeof now_instance, "%s", client.native_instance); now_known = true; now_before = 70; now_accepted = true;
    view = VIEW_PLAYING; playing_return = VIEW_HOME; status(&play);
    CHECK(shown(now_panel) && !strcmp(text(now_title), "Wake Song"), "wake: Now Playing before sleep");
    /* the panel turns off (spotify_screen_sleep: hidden, slow loop), a few slow polls, then it wakes */
    spotify_catalog_visibility(false); spotify_catalog_screen_off(true);
    for(int i = 0; i < 2; i++) { fake_now += 5100; tick(NULL); respond(1, true, false, NULL, &play); }
    fake_now += 3000; spotify_catalog_visibility(true); spotify_catalog_screen_off(false);
    CHECK(cat_busy(&client) && client.command == CAT_STATUS, "wake: a STATUS at once");
    render(); scene("N11-wake-first-frame");
    CHECK(shown(now_panel) && !shown(auth_panel) && !strcmp(text(now_title), "Wake Song") && !lv_obj_has_state(pause_button, LV_STATE_DISABLED),
          "wake: the first frame is the last Now Playing, live, never 'Connecting to Spotify'");
    respond(1, true, false, NULL, &play);
    CHECK(shown(now_panel) && valid, "wake: the answer keeps it");
    /* the same from Home and a list, by an ordinary open (screenmgr) */
    view = VIEW_HOME; render(); spotify_catalog_visibility(false); fake_now += 1100; spotify_catalog_visibility(true); render();
    CHECK(shown(home) && !shown(auth_panel) && !lv_obj_has_state(home_liked, LV_STATE_DISABLED), "open: Home at once, its tiles live");
    respond(1, true, false, NULL, &play);
    /* a list keeps its scroll position across a sleep on the same window */
    cat_state many = play; with_tracks(&many, 5, 0, true, NULL); many.playback = play.playback;
    view = VIEW_HOME; render(); click(home_liked); respond(1, true, true, NULL, &many); status(&many); lv_obj_update_layout(screen);
    lv_obj_scroll_to_y(list, 120, LV_ANIM_OFF); int32_t y = lv_obj_get_scroll_y(list);
    spotify_catalog_visibility(false); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, &many);
    spotify_catalog_visibility(true); respond(1, true, false, NULL, &many); render(); lv_obj_update_layout(screen);
    CHECK(y > 0 && lv_obj_get_scroll_y(list) == y && shown(rows[0]), "wake: the list keeps its scroll position (%d, was %d)", (int)lv_obj_get_scroll_y(list), (int)y);
    /* the STATUS after waking is lost: the last screen holds for 2 s (actions off), then says it is reconnecting */
    view = VIEW_PLAYING; render(); spotify_catalog_visibility(false); spotify_catalog_visibility(true);
    respond(-1, false, false, "request_timeout", NULL); render();
    CHECK(shown(now_panel) && view == VIEW_PLAYING && !shown(auth_panel) && lv_obj_has_state(pause_button, LV_STATE_DISABLED), "wake miss: held, actions off");
    fake_now += 2100; render();
    CHECK(shown(auth_panel) && !shown(now_panel), "wake miss: after 2 s the connecting screen");
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &play);
    CHECK(shown(now_panel) && view == VIEW_PLAYING, "wake miss: back on Now Playing once native answers");
    playback(&play, "stopped", 71, false); forget_now(); status(&play); view = VIEW_HOME; render();
}
/* ---------------- refusal copy (ui-review P2-2): accurate words per code, the generic one only for unknown codes ---------------- */
static void refusal_copy_flows(void) {
    static const cat_command commands[] = { CAT_PAUSE, CAT_RESUME, CAT_STOP, CAT_QUEUE_NEXT, CAT_QUEUE_PREVIOUS, CAT_SEEK, CAT_SAVE,
        CAT_SHUFFLE, CAT_REPEAT, CAT_SELECT, CAT_SEARCH, CAT_SAVED_TRACKS, CAT_LIBRARY_OPEN, CAT_LIBRARY_FILTER, CAT_AUTHORIZE, CAT_LOGOUT };
    for(unsigned c = 0; c < sizeof commands / sizeof *commands; c++)
        for(unsigned k = 0; k < sizeof known_codes / sizeof *known_codes; k++) {
            const char *m = refusal_message(commands[c], known_codes[k]);
            CHECK(m && m[0] && strcmp(m, SOMETHING_WRONG) && !strstr(m, "Check Wi-Fi") && !strstr(m, "unconfirmed") && !strstr(m, "did not respond"),
                  "refusal %s to command %d has its own words (%s)", known_codes[k], (int)commands[c], m ? m : "(null)");
        }
    CHECK(!strcmp(refusal_message(CAT_PAUSE, "some_future_code"), SOMETHING_WRONG) && !strcmp(refusal_message(CAT_SAVE, ""), SOMETHING_WRONG),
          "an unknown code is the generic message");
    CHECK(!strcmp(refusal_message(CAT_SAVE, "save_forbidden"), "This account can't change\nLiked Songs here")
          && !strcmp(refusal_message(CAT_QUEUE_NEXT, "queue_unavailable"), "Skipping isn't available\nright now")
          && !strcmp(refusal_message(CAT_SEEK, "playback_state"), "Can't jump in this song now")
          && !strcmp(refusal_message(CAT_PAUSE, "operation_failed"), "Couldn't pause. Try again")
          && !strcmp(refusal_message(CAT_SELECT, "playback_busy"), "Stop the current track first"),
          "known codes say what happened to the control touched");
    /* through the screen: a refused Pause and an unanswered one */
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE;
    fake_queue_cap = false; fake_v8 = false; fake_page = 0; fake_filter = false; fake_recovery_retry = false;
    cat_state play = base_state(); playback(&play, "playing", 81, true); repin(&play);
    snprintf(now_track, sizeof now_track, "Copy Song"); snprintf(now_instance, sizeof now_instance, "%s", client.native_instance);
    now_known = true; now_before = 80; now_accepted = true; view = VIEW_PLAYING; status(&play);
    int t0 = toasts; click(pause_button); respond(1, false, false, "playback_state", &play);
    CHECK(toasts == t0 + 1 && !strcmp(last_toast, "Nothing is playing"), "refused Pause: %s", last_toast);
    status(&play); t0 = toasts; click(pause_button); respond(-1, false, false, "request_timeout", NULL);
    CHECK(toasts == t0 + 1 && !strcmp(last_toast, PRODUCT_NAME " didn't answer. Try again"), "unanswered Pause: %s", last_toast);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &play);
    playback(&play, "stopped", 81, false); forget_now(); status(&play); view = VIEW_HOME; render();
}
/* ---------------- Spotify's toast (ui-review P2-3): above the controls, never over play/pause, the transport or a mini-player ---------------- */
static bool protected_action(const char *a) {
    static const char *const keep[] = { "spotify.playback.", "spotify.queue.", "spotify.nowplaying.open", "spotify.nowplaying.list",
        "spotify.nowplaying.retry", "spotify.nowplaying.back", "spotify.lyrics.open", "spotify.recovery.", "spotify.signin.", "spotify.context.", "spotify.trouble." };
    for(unsigned i = 0; a && i < sizeof keep / sizeof *keep; i++) if(!strncmp(a, keep[i], strlen(keep[i]))) return true;
    return false;
}
static int toast_covered;
static void toast_clear_of(const char *name, lv_obj_t *o, const lv_area_t *t) {
    if(!shown(o) || o == sp_toast) return;
    const char *a = action_of(o); lv_area_t v;
    if(protected_action(a) && visible_area(o, &v)) {
        lv_area_t x = v; bool hit = clip(&x, t);
        if(hit) toast_covered++;
        CHECK(!hit, "%s: the toast (%d,%d..%d,%d) covers %s (%d,%d..%d,%d)", name, t->x1, t->y1, t->x2, t->y2, a, v.x1, v.y1, v.x2, v.y2);
    }
    for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) toast_clear_of(name, lv_obj_get_child(o, i), t);
}
static void toast_scene(const char *name, const char *msg) {
    CHECK(toast_route && toast_route(msg) == 1, "%s: the Spotify screen shows its own toast", name);
    scene(name);   /* audit(): the toast's text clears the glass by >= 6 px like any label */
    lv_area_t t; lv_obj_get_coords(sp_toast, &t);
    CHECK(shown(sp_toast) && clearance(&t) >= 2.0 && lv_area_get_width(&t) <= TOAST_MAX_W && abs((t.x1 + t.x2 + 1) / 2 - 180) <= 1,
          "%s: the toast is centred inside the glass (%.1f px, %d wide)", name, clearance(&t), lv_area_get_width(&t));
    CHECK(lv_color_eq(lv_obj_get_style_bg_color(sp_toast, 0), sp(SP_RAISED)) && lv_obj_get_style_text_font(sp_toast_label, 0) == user_face(14),
          "%s: Spotify's surface and face", name);
    CHECK(lv_obj_get_index(sp_toast) == (int32_t)lv_obj_get_child_count(panel) - 1, "%s: the toast is the top layer", name);
    toast_clear_of(name, screen, &t);
    toast_hide(NULL); CHECK(!shown(sp_toast), "%s: the toast hides", name);
}
static void toast_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME; album_art = ART_SQUARE;
    fake_queue_cap = true; fake_v8 = true; fake_page = 20; fake_filter = false; fake_recovery_retry = false;
    cat_state play = base_state(); with_tracks(&play, 20, 0, true, NULL); playback(&play, "playing", 91, true);
    play.playback.has_position = play.playback.has_duration = true; play.playback.position_ms = 61000; play.playback.duration_ms = 241000;
    cat_queue q = qview("album", 91, "Toast Song With A Long Title", true, true, false, false); q.has_saved = true;
    repin(&play); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q; respond(1, true, false, NULL, NULL); }
    qpoll(&play, &q, false);
    view = VIEW_PLAYING; playing_return = VIEW_HOME; render();
    CHECK(shown(pause_button) && shown(prev_button) && shown(next_button) && shown(like_button), "toast: the full Now Playing row");
    toast_covered = 0;
    toast_scene("T1-toast-now-playing", "Skipping isn't available\nright now");
    toast_scene("T1b-toast-now-playing-long", "Couldn't start Spotify. Tap the song again");
    view = VIEW_HOME; render(); CHECK(shown(home_card) && shown(card_toggle), "toast: Home's mini-player");
    toast_scene("T2-toast-home", "Pausing local music...");
    view = VIEW_HOME; render(); click(home_liked); respond(1, true, true, NULL, &play); qpoll(&play, &q, false); render(); CHECK(shown(pill) && shown(rows[0]), "toast: a list with its Now Playing pill");
    toast_scene("T3-toast-list", PRODUCT_NAME " didn't answer. Try again");
    view = VIEW_HOME; sheet = SHEET_ACCOUNT; render(); toast_scene("T4-toast-over-sheet", PRODUCT_NAME " is busy. Try again"); sheet = SHEET_NONE; render();
    CHECK(toast_covered == 0, "toast: no protected control was covered");
    /* hidden: the stock toast */
    spotify_catalog_visibility(false); CHECK(toast_route("Hidden") == 0 && !shown(sp_toast), "toast: a hidden Spotify screen leaves toasts to the stock pill");
    spotify_catalog_visibility(true); qpoll(&play, &q, false);
    playback(&play, "stopped", 91, false); cat_queue none = qview("none", 0, NULL, false, false, false, false); qpoll(&play, &none, false);
    forget_now(); view = VIEW_HOME; render(); fake_queue_cap = fake_v8 = false; fake_page = 0;
}
/* ---------------- the error experience (docs/ERROR-UX.md): honest, specific, calm, always a way out ----------------
 * The player service on this DISC (S), Wi-Fi (W), the clock (T), Spotify (N), the account (A): each said in its own
 * words, escalated on a clock (GRACE 2 s, CONNECTING to 12 s, FAILED with Restart SpotiDisc / Try now and a real countdown,
 * STUCK with Restart DISC), with a reference code once it is a failure. */
static void fail_poll(const char *code) {   /* the next automatic check, and the service still not answering */
    fake_now += poll_gap(600); tick(NULL);
    if(!cat_busy(&client)) { fake_now += poll_gap(600); tick(NULL); }   /* the stage changed under the gap: FAILED checks every 5 s */
    CHECK(cat_busy(&client) && (client.command == CAT_INFO || client.command == CAT_STATUS), "a check went out (%s)", code);
    respond(-1, false, false, code, NULL);
}
static void fail_until(const char *code, uint64_t since, uint64_t elapsed) { while(fake_now - since < elapsed) fail_poll(code); render(); }
static bool under(lv_obj_t *upper, lv_obj_t *lower) {   /* lower sits wholly below upper */
    lv_area_t a, b; lv_obj_get_coords(upper, &a); lv_obj_get_coords(lower, &b); return a.y2 < b.y1;
}
static void way_out(const char *name) {   /* Back plus at least one enabled action, every pill and line inside the glass */
    CHECK(shown(back_button) && !lv_obj_has_state(back_button, LV_STATE_DISABLED), "%s: Back is there", name);
    bool action = false; lv_obj_t *const b[] = { trouble_primary, trouble_secondary, recovery_retry, recovery_wifi, recovery_signout, sign_in, restart_button, erase_signin, state_button };
    for(unsigned i = 0; i < sizeof b / sizeof *b; i++) if(shown(b[i]) && !lv_obj_has_state(b[i], LV_STATE_DISABLED)) action = true;
    CHECK(action, "%s: at least one enabled action", name);
    CHECK(label_fits(auth_title) && label_fits(auth_hint), "%s: title and hint fit (%s / %s)", name, text(auth_title), text(auth_hint));
    if(shown(trouble_primary)) { pill_inside(name, trouble_primary); CHECK(under(auth_hint, trouble_primary), "%s: the main pill under the hint", name); }
    if(shown(trouble_secondary)) { CHECK(under(trouble_primary, trouble_secondary) || !shown(trouble_primary), "%s: the second pill under the first", name);
        lv_area_t a; lv_obj_get_coords(trouble_secondary, &a); CHECK(clearance(&a) >= 8.0 && lv_area_get_height(&a) >= 36, "%s: the second pill inside the glass", name); }
    if(shown(trouble_code)) { lv_obj_t *const above[] = { trouble_secondary, trouble_primary, sign_in, restart_button, erase_signin, recovery_signout, recovery_retry };
        for(unsigned i = 0; i < sizeof above / sizeof *above; i++) if(shown(above[i])) CHECK(under(above[i], trouble_code), "%s: the code under %s", name, action_of(above[i]));
        CHECK(label_fits(trouble_code), "%s: the code fits", name); }
}
static void service_screen(const char *name, const char *title, const char *hint, const char *primary_words, const char *secondary_words, const char *code) {
    render(); scene(name);
    CHECK(shown(auth_panel) && !shown(home) && !shown(list) && !strcmp(text(auth_title), title), "%s: title \"%s\"", name, text(auth_title));
    CHECK(!hint || !strcmp(text(auth_hint), hint), "%s: hint \"%s\"", name, text(auth_hint));
    CHECK(primary_words ? shown(trouble_primary) && !strcmp(text(trouble_primary_label), primary_words) : !shown(trouble_primary), "%s: main pill \"%s\"", name, shown(trouble_primary) ? text(trouble_primary_label) : "-");
    CHECK(secondary_words ? shown(trouble_secondary) && !strcmp(text(trouble_secondary_label), secondary_words) : !shown(trouble_secondary), "%s: second pill \"%s\"", name, shown(trouble_secondary) ? text(trouble_secondary_label) : "-");
    char want[24]; if(code) snprintf(want, sizeof want, "Code %s", code);
    CHECK(code ? shown(trouble_code) && !strcmp(text(trouble_code), want) : !shown(trouble_code), "%s: code \"%s\"", name, shown(trouble_code) ? text(trouble_code) : "-");
    CHECK(!shown(sign_in) && !shown(wifi_button) && !shown(recovery_signout) && !shown(restart_button), "%s: nothing of the sign-in screens", name);
    if(primary_words || secondary_words) way_out(name);
}
static void reset_service(const cat_state *s) {   /* the service answers again */
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, s); render();
}
static void error_ux_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = false; fake_page = 0; fake_filter = false; fake_recovery_retry = false; fake_auth_recovery = false;
    sp_test_wifi = true; sp_test_uptime = 1000; sp_test_wall = 1790000000; sp_test_restart_script = true; sp_test_spawn_pid = 4242;
    memset(&restart_job, 0, sizeof restart_job); fake_now += RESTART_MIN_GAP_MS;
    cat_state in = base_state(); repin(&in); render();
    CHECK(shown(home) && !shown(auth_panel) && !link_trouble.since, "errors: signed in on Home, the link fine");

    /* GRACE: a brief miss keeps Home, actions off; no error, no flash */
    fail_poll("catalog_unavailable"); uint64_t since = link_trouble.since; render();
    CHECK(since && shown(home) && !shown(auth_panel) && lv_obj_has_state(home_liked, LV_STATE_DISABLED), "grace: Home held, its tiles off");
    fake_now += 1500; render(); CHECK(shown(home) && !shown(auth_panel), "grace: still Home 1.5 s in");
    /* CONNECTING (2-12 s): a calm, specific screen, no code, no pill */
    fail_until("catalog_unavailable", since, 2500);
    service_screen("E1-service-connecting", "Starting " PRODUCT_NAME, "One moment...", NULL, NULL, NULL);
    CHECK(poll_interval() == 500, "connecting: the usual 500 ms cadence (%u)", (unsigned)poll_interval());
    /* the cause words follow the code: a hung service, a restarted one */
    fail_poll("request_timeout"); render(); CHECK(!strcmp(text(auth_hint), "This is taking longer\nthan usual..."), "connecting, hung: %s", text(auth_hint));
    fail_poll("catalog_restarted"); render(); CHECK(!strcmp(text(auth_hint), "It restarted. Connecting..."), "connecting, restarted: %s", text(auth_hint));
    /* FAILED (12 s): honest words, Restart SpotiDisc and Try now, a real countdown, the code */
    fail_until("catalog_unavailable", since, TROUBLE_CONNECT_MS);
    service_screen("E2-service-failed", PRODUCT_NAME " isn't responding", "Part of it stopped running.\nChecking again in 5 s", "Restart " PRODUCT_NAME, "Try now", "S-10");
    CHECK(poll_interval() == TROUBLE_RETRY_MS && timer->period <= 1000, "failed: a check every 5 s, the countdown redrawn every second (%u, %u)", (unsigned)poll_interval(), (unsigned)timer->period);
    CHECK(!strstr(text(auth_hint), "Spotify") && !strstr(text(auth_title), "Spotify "), "failed: the service's failure never blames Spotify");
    sp_test_wifi = false; render();
    CHECK(!strcmp(text(auth_title), PRODUCT_NAME " isn't responding") && !shown(wifi_button) && !strstr(text(auth_hint), "Wi-Fi"), "failed: not a Wi-Fi problem, whatever the link");
    sp_test_wifi = true; render();
    fake_now += 2000; int r0 = render_calls; tick(NULL);
    CHECK(!cat_busy(&client) && render_calls == r0 + 1 && !strcmp(text(auth_hint), "Part of it stopped running.\nChecking again in 3 s"), "the countdown counts: %s", text(auth_hint));
    fake_now += 3100; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_INFO, "the countdown's end is a real check");
    render(); CHECK(!strcmp(text(auth_hint), "Part of it stopped running.\nChecking now..."), "checking: %s", text(auth_hint));
    respond(-1, false, false, "request_timeout", NULL); render();
    service_screen("E2b-service-failed-timeout", PRODUCT_NAME " isn't responding", "Part of it stopped answering.\nChecking again in 5 s", "Restart " PRODUCT_NAME, "Try now", "S-12");
    /* Try now: a check at once, and the countdown starts again from it */
    fake_now += 3000; tick(NULL); render(); int before = sent_count; click(trouble_secondary);
    CHECK(sent_count == before + 1 && sent[before] == CAT_INFO && lv_obj_has_state(trouble_secondary, LV_STATE_DISABLED), "Try now: one check now, no second tap while it is out");
    respond(-1, false, false, "request_timeout", NULL); render();
    CHECK(!strcmp(text(auth_hint), "Part of it stopped answering.\nChecking again in 5 s"), "Try now failed: the countdown starts again (%s)", text(auth_hint));

    /* Restart SpotiDisc: one detached child, progress on the glass, the new service's INFO ends it */
    int spawns = sp_test_spawns; click(trouble_primary);
    CHECK(sp_test_spawns == spawns + 1 && restart_job.pid == sp_test_spawn_pid, "Restart SpotiDisc starts one child");
    service_screen("E3-service-restarting", "Restarting " PRODUCT_NAME, "This can take a minute.\n0 s so far", NULL, "Try now", NULL);
    CHECK(poll_interval() == 1000 && timer->period <= 1000, "restarting: look for the new service every second");
    CHECK(!trouble_restart_ready(&restart_job, fake_now), "restarting: no second restart");
    fake_now += 7000; tick(NULL); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL); render();
    CHECK(!strcmp(text(auth_hint), "This can take a minute.\n7 s so far"), "restarting: real progress (%s)", text(auth_hint));
    sp_test_reap = sp_test_spawn_pid; sp_test_reap_status = 0; fake_now += 1000; tick(NULL);
    CHECK(!restart_job.pid && restart_job.outcome == RESTART_OK && cat_busy(&client) && client.command == CAT_INFO, "the restart ended: the new service is looked for at once");
    respond(-1, false, false, "catalog_unavailable", NULL);
    service_screen("E3b-service-restarted", "Starting " PRODUCT_NAME, "It restarted. Connecting...", NULL, "Try now", NULL);
    reset_service(&in);
    CHECK(shown(home) && !shown(auth_panel) && !link_trouble.since, "the new service answers: Home");
    CHECK(!trouble_restart_ready(&restart_job, fake_now), "at most one restart a minute");

    /* a restart that failed: STUCK, Restart DISC (the safe reboot, confirmed in Settings' own modal), the restart's code */
    fail_poll("request_timeout"); since = link_trouble.since; fail_until("request_timeout", since, RESTART_MIN_GAP_MS);
    CHECK(shown(trouble_primary) && !lv_obj_has_state(trouble_primary, LV_STATE_DISABLED), "a minute on: Restart SpotiDisc offered again");
    click(trouble_primary); CHECK(restart_job.pid, "second restart");
    sp_test_reap = sp_test_spawn_pid; sp_test_reap_status = 1 << 8; fake_now += 1000; tick(NULL); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL);
    service_screen("E4-service-restart-failed", "Couldn't restart " PRODUCT_NAME, NULL, DISC_RESTART_LABEL, "Try now", "S-21");
    CHECK(!strncmp(text(auth_hint), DISC_RESTART_THIS "\nChecking again in ", strlen(DISC_RESTART_THIS "\nChecking again in ")), "stuck: what fixes it, and the check that goes on (%s)", text(auth_hint));
    int discs = sp_test_disc_restarts; click(trouble_primary); CHECK(sp_test_disc_restarts == discs + 1, "Restart DISC opens the DISC restart");
    reset_service(&in);
    /* a restart that never ends: reported at 90 s (never killed: the init script's lock must not be left behind) */
    fake_now += RESTART_MIN_GAP_MS; fail_poll("request_timeout"); since = link_trouble.since; fail_until("request_timeout", since, TROUBLE_CONNECT_MS);
    click(trouble_primary); uint64_t began = fake_now;
    fail_until("catalog_unavailable", began, RESTART_OVERDUE_MS);
    service_screen("E4b-service-restart-overdue", "Restart is taking too long", NULL, DISC_RESTART_LABEL, "Try now", "S-20");
    CHECK(restart_job.pid && strstr(text(auth_hint), "s so far"), "overdue: still followed, not killed (%s)", text(auth_hint));
    sp_test_reap = sp_test_spawn_pid; sp_test_reap_status = 0; fake_now += 1000; tick(NULL); if(cat_busy(&client)) respond(1, true, false, NULL, NULL);
    if(cat_busy(&client)) respond(1, true, false, NULL, &in);
    render();
    CHECK(shown(home) && !restart_job.pid, "overdue restart ended, the service answers: Home");
    /* review 2: a restart that ends OK after the 3 min mark gets its 20 s, at the restart pace, never straight to STUCK */
    fake_now += RESTART_MIN_GAP_MS; fail_poll("request_timeout"); since = link_trouble.since; fail_until("request_timeout", since, 175000);
    click(trouble_primary); CHECK(restart_job.pid, "a late restart");
    fail_until("catalog_unavailable", since, 185000);
    sp_test_reap = sp_test_spawn_pid; sp_test_reap_status = 0; fake_now += 1000; tick(NULL); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL);
    render();
    CHECK(fake_now - since >= TROUBLE_STUCK_MS && !strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !strcmp(text(auth_hint), "It restarted. Connecting...")
          && poll_interval() == 500, "restart OK past 3 min: connecting at the usual pace (%s, %u ms)", text(auth_title), (unsigned)poll_interval());
    reset_service(&in);
    /* review 4: hidden or with the panel off, a running restart keeps the 5 s battery cadence */
    fake_now += RESTART_MIN_GAP_MS; fail_poll("request_timeout"); since = link_trouble.since; fail_until("request_timeout", since, TROUBLE_CONNECT_MS);
    click(trouble_primary); CHECK(restart_job.pid && poll_interval() == 1000, "restarting on screen: every second");
    CHECK(spotify_service_restarting(), "review 5: main.c's theme reload can see the restart");
    spotify_catalog_visibility(false); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL);
    CHECK(poll_interval() == 5000 && tick_period() == 5000, "restarting while hidden: 5 s (%u, %u)", (unsigned)poll_interval(), (unsigned)tick_period());
    spotify_catalog_screen_off(true); CHECK(poll_interval() == 5000, "restarting, panel off: 5 s");
    spotify_catalog_screen_off(false); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL);
    spotify_catalog_visibility(true); if(cat_busy(&client)) respond(-1, false, false, "catalog_unavailable", NULL);
    sp_test_reap = sp_test_spawn_pid; sp_test_reap_status = 0; fake_now += 1000; tick(NULL); if(cat_busy(&client)) respond(1, true, false, NULL, NULL);
    if(cat_busy(&client)) respond(1, true, false, NULL, &in);
    render();
    CHECK(!spotify_service_restarting() && shown(home), "restart over: Home");
    /* nit: CONNECTING shows no number, so a tick between checks redraws nothing */
    fail_poll("catalog_unavailable"); since = link_trouble.since; fail_until("catalog_unavailable", since, 3000);
    { int r0 = render_calls; fake_now += 100; tick(NULL); CHECK(!cat_busy(&client) && render_calls == r0, "connecting: no redraw between checks (%d)", render_calls - r0); }
    reset_service(&in);
    /* stuck by time (3 min), never restarted: Restart DISC, and Restart SpotiDisc still on offer */
    fake_now += RESTART_MIN_GAP_MS; fail_poll("request_timeout"); since = link_trouble.since; fail_until("request_timeout", since, TROUBLE_STUCK_MS);
    service_screen("E5-service-stuck", PRODUCT_NAME " isn't responding", NULL, DISC_RESTART_LABEL, "Restart " PRODUCT_NAME, "S-12");
    reset_service(&in);
    /* unreadable replies three times: a mismatch or a bug, said at once (no waiting) */
    fail_poll("invalid_response"); fail_poll("invalid_response"); fail_poll("invalid_response");
    service_screen("E6-service-unreadable", PRODUCT_NAME " hit a problem", NULL, "Restart " PRODUCT_NAME, "Try now", "S-14");
    CHECK(!strncmp(text(auth_hint), "It got a reply it can't read.\n", 30), "unreadable: %s", text(auth_hint));
    reset_service(&in);
    /* this DISC's socket setup (review 3): a brief one, or one during boot, is "Starting SpotiDisc"; past 12 s it is S-16,
     * and Restart SpotiDisc is never offered for it (the UI's own fault: the service may be playing fine) */
    fail_poll("private_socket_required"); since = link_trouble.since; fail_until("private_socket_required", since, 3000);
    CHECK(!strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !shown(trouble_code), "setup, 3 s: still connecting (%s)", text(auth_title));
    fail_until("private_socket_required", since, TROUBLE_CONNECT_MS);
    service_screen("E7-service-setup", PRODUCT_NAME " hit a problem", NULL, DISC_RESTART_LABEL, "Try now", "S-16");
    reset_service(&in);
    sp_test_uptime = 20; fail_poll("private_socket_required"); since = link_trouble.since; fail_until("private_socket_required", since, 30000);
    CHECK(!strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !strcmp(text(auth_hint), "DISC is still starting up.\nThis can take a minute.") && !shown(trouble_code),
          "first boot after a flash, S99 still creating its directory: starting, no S-16 (%s)", text(auth_title));
    sp_test_uptime = 1000; reset_service(&in);
    /* review 1: a native that answers INFO but not STATUS. Every failure unpins, so each check is INFO (OK) then STATUS
     * (fails): INFO's answer must not clear the failure, or the screen sits on "Starting SpotiDisc" for ever */
    for(int i = 0; i < 3; i++) {
        fake_now += poll_gap(600); tick(NULL); if(!cat_busy(&client)) { fake_now += poll_gap(600); tick(NULL); }
        CHECK(cat_busy(&client) && client.command == (i ? CAT_INFO : CAT_STATUS), "mismatch: STATUS, then INFO each time");
        if(client.command == CAT_INFO) { respond(1, true, false, NULL, NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS, "mismatch: then STATUS"); }
        respond(-1, false, false, "invalid_response", NULL);
    }
    CHECK(link_trouble.protocol_failures == 3, "mismatch: three unreadable STATUS replies in a row, INFO's answers in between (%u)", link_trouble.protocol_failures);
    service_screen("E6b-service-mismatch-info-ok", PRODUCT_NAME " hit a problem", NULL, "Restart " PRODUCT_NAME, "Try now", "S-14");
    reset_service(&in);
    since = 0;
    for(int i = 0; i < 40 && (!since || fake_now - since < TROUBLE_CONNECT_MS); i++) {
        fake_now += poll_gap(600); tick(NULL); if(!cat_busy(&client)) { fake_now += poll_gap(600); tick(NULL); }
        if(cat_busy(&client) && client.command == CAT_INFO) respond(1, true, false, NULL, NULL);
        CHECK(cat_busy(&client) && client.command == CAT_STATUS, "hung: STATUS goes out"); respond(-1, false, false, "request_timeout", NULL);
        if(!since) since = link_trouble.since;
    }
    render();
    CHECK(link_trouble.since == since && !strcmp(text(auth_title), PRODUCT_NAME " isn't responding") && !strcmp(text(trouble_code), "Code S-12"),
          "INFO answers, STATUS hangs: S-12 after 12 s (%s, %s)", text(auth_title), text(trouble_code));
    reset_service(&in);
    /* no init script (a development run): Try now, and Restart DISC */
    sp_test_restart_script = false; fail_poll("catalog_unavailable"); since = link_trouble.since; fail_until("catalog_unavailable", since, TROUBLE_CONNECT_MS);
    service_screen("E8-service-failed-no-restart", PRODUCT_NAME " isn't responding", NULL, "Try now", DISC_RESTART_LABEL, "S-10");
    sp_test_restart_script = true; reset_service(&in);
    /* boot: the service is not up yet; nothing has failed, DISC is starting */
    sp_test_uptime = 30; fail_poll("catalog_unavailable"); since = link_trouble.since; fail_until("catalog_unavailable", since, 20000);
    service_screen("E9-service-boot", "Starting " PRODUCT_NAME, "DISC is still starting up.\nThis can take a minute.", NULL, "Try now", NULL);
    sp_test_uptime = 1000; render();
    CHECK(!strcmp(text(auth_title), PRODUCT_NAME " isn't responding"), "boot over: a failure after all (%s)", text(auth_title));
    reset_service(&in);

    /* sign-in recovery: the layer native waits on, in its own words; the code once it has lasted 15 s */
    fake_recovery_retry = true;
    cat_state r = base_state(); r.grant_present = false; r.busy = true; snprintf(r.phase, sizeof r.phase, "recovering");
    snprintf(r.authorization.phase, sizeof r.authorization.phase, "idle"); playback(&r, "idle", 0, false);
    r.recovery.present = true; r.recovery.waiting_for_network = false; r.recovery.retry_in_ms = 8000;
    sp_test_wall = 1583020800; repin(&r);   /* 2020-03-01: the DISC's clock before NTP */
    scene("E10-recovery-clock");
    CHECK(!strcmp(text(auth_title), "Setting the clock") && !shown(trouble_code) && shown(recovery_retry) && shown(recovery_signout), "clock not set: said, Try again and Sign out (%s)", text(auth_title));
    way_out("E10-recovery-clock");
    for(int i = 0; i < 130; i++) status(&r);
    scene("E10b-recovery-clock-lasting");
    CHECK(!strcmp(text(auth_title), "DISC's clock isn't set") && shown(trouble_code) && !strcmp(text(trouble_code), "Code T-01"), "clock lasting: %s, %s", text(auth_title), text(trouble_code));
    way_out("E10b-recovery-clock-lasting");
    sp_test_wall = 1790000000; status(&r);
    CHECK(!strcmp(text(auth_title), "Can't reach Spotify") && !shown(trouble_code), "clock set, Spotify still unreachable: a new cause, its code not yet");
    for(int i = 0; i < 30; i++) status(&r);
    scene("E11-recovery-spotify-lasting");
    CHECK(!strcmp(text(trouble_code), "Code N-01"), "Spotify unreachable 15 s: N-01 (%s)", text(trouble_code));
    way_out("E11-recovery-spotify-lasting");
    r.recovery.waiting_for_network = true; for(int i = 0; i < 30; i++) status(&r);
    scene("E11b-recovery-internet");
    CHECK(!strcmp(text(auth_title), "Waiting for the internet") && !strcmp(text(trouble_code), "Code W-02"), "no route: W-02 (%s)", text(trouble_code));
    sp_test_wifi = false; sp_test_uptime = 40; status(&r);
    scene("E12-recovery-boot-wifi");
    CHECK(!strcmp(text(auth_title), "Connecting to Wi-Fi") && shown(recovery_wifi), "boot without Wi-Fi yet: connecting, Wi-Fi offered (%s)", text(auth_title));
    sp_test_wifi = true; sp_test_uptime = 1000; fake_recovery_retry = false;
    reset_service(&in); repin(&in);

    /* a list that failed to load while DISC has no Wi-Fi: that is the cause, Wi-Fi settings the way on */
    view = VIEW_HOME; render(); before = sent_count; click(home_albums);
    cat_state loading = admitted(&in); respond(1, true, true, NULL, &loading);
    cat_state failed = library_failed(&loading, "library_unavailable"); sp_test_wifi = false; status(&failed);
    scene("E13-list-no-wifi");
    CHECK(shown(state_card) && !strcmp(text(state_label), WIFI_LIST) && shown(state_button)
          && !strcmp(text(state_button_label), WIFI_LABEL) && !lv_obj_has_state(state_button, LV_STATE_DISABLED), "list, no Wi-Fi: %s", text(state_label));
    CHECK(lv_obj_get_width(state_button) >= lv_obj_get_width(state_button_label) + 24, "list, no Wi-Fi: the pill fits \"Wi-Fi settings\" (%d for %d)",
          (int)lv_obj_get_width(state_button), (int)lv_obj_get_width(state_button_label));
    int wo = wifi_opens; click(state_button); CHECK(wifi_opens == wo + 1, "the card opens Wi-Fi settings");
    sp_test_wifi = true; status(&failed);
    CHECK(!strcmp(text(state_button_label), "Try again"), "Wi-Fi back: Try again");
#ifdef RIFFNOOK_SD_APP
    /* a double Back out of a list: its second tap lands on Home's Back and must not leave the app; a later one does */
    {
        view = VIEW_HOME; render(); fake_now += 5000; int left = screen_backs;
        view = VIEW_LIST; render(); fake_now += 5000;
        lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); CHECK(view == VIEW_HOME && screen_backs == left, "Back from the list: Home");
        fake_now += 200; lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); CHECK(screen_backs == left, "a double Back stops at Home");
        fake_now += ROOT_BACK_MS - 1; lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); CHECK(screen_backs == left, "an early Back starts the wait again");
        render(); fake_now += ROOT_BACK_MS; lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); CHECK(screen_backs == left + 1, "a Back of its own leaves");
        sheet = SHEET_ACCOUNT; render(); lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); fake_now += 200;
        lv_obj_send_event(back_button, LV_EVENT_CLICKED, NULL); CHECK(sheet == SHEET_NONE && screen_backs == left + 1, "a double Back closes a sheet and stays");
        fake_now += 5000; view = VIEW_LIST; render();
    }
#endif
    view = VIEW_HOME; render();
    /* Now Playing while native restores a track across a lost session, without Wi-Fi */
    cat_state rec = in; rec.reconnecting = true; sp_test_wifi = false; status(&rec);
    CHECK(!strcmp(playback_text(), "Waiting for Wi-Fi..."), "reconnecting without Wi-Fi: %s", playback_text());
    sp_test_wifi = true; status(&rec); CHECK(!strcmp(playback_text(), "Reconnecting..."), "reconnecting: %s", playback_text());
    status(&in);

    /* account: a failure carries its code under the pills; a plain outcome (Premium, signed out) none */
    fake_v8 = true; fake_page = 20; fake_auth_recovery = true;
    cat_state banned = signed_out_state("signed_out", "error", "client_banned", 0); repin(&banned);
    scene("E14-account-banned");
    CHECK(shown(erase_signin) && !strcmp(text(trouble_code), "Code A-03"), "client_banned: A-03 (%s)", text(trouble_code));
    way_out("E14-account-banned");
    cat_state premium = signed_out_state("signed_out", "error", "premium_required", 0); status(&premium);
    CHECK(!shown(trouble_code), "premium: no code");
    fake_v8 = false; fake_page = 0; fake_auth_recovery = false; repin(&in); view = VIEW_HOME; render();
}

/* ---------------- v8.8 diagnostics (docs/ERROR-UX.md): native's reasons on the recovery screen, escalation on attempts,
 * Spotify's requested wait, Now Playing's failures and restore reasons, and a crash loop. Every scene at all three font
 * sizes against the round glass: titles and hints fit, Back plus an enabled action. ---------------- */
static void recovery_scene(const char *name, const char *title, const char *hint, const char *code) {
    scene(name);
    CHECK(shown(auth_panel) && !strcmp(text(auth_title), title), "%s: title \"%s\"", name, text(auth_title));
    CHECK(!hint || !strcmp(text(auth_hint), hint), "%s: hint \"%s\"", name, text(auth_hint));
    char want[24]; if(code) snprintf(want, sizeof want, "Code %s", code);
    CHECK(code ? shown(trouble_code) && !strcmp(text(trouble_code), want) : !shown(trouble_code), "%s: code \"%s\"", name, shown(trouble_code) ? text(trouble_code) : "-");
    CHECK(shown(recovery_signout) && !lv_obj_has_state(recovery_signout, LV_STATE_DISABLED), "%s: Sign out", name);
    way_out(name);
}
static void reason(cat_state *r, const char *why, uint32_t attempts, uint32_t retry_in_ms) {
    snprintf(r->recovery.reason, sizeof r->recovery.reason, "%s", why); r->recovery.has_attempts = true; r->recovery.attempts = attempts;
    r->recovery.retry_in_ms = retry_in_ms; r->recovery.has_retry_after = false; r->recovery.retry_after_ms = 0;
}
static bool now_state_fits(void) { return shown(now_state) && label_fits(now_state); }
static void diagnostic_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = true; fake_page = 20; fake_filter = false; fake_recovery_retry = true; fake_auth_recovery = true; fake_detail = true; fake_uptime = 0;
    sp_test_wifi = true; sp_test_uptime = 1000; sp_test_wall = 1790000000;
    memset(&native_process, 0, sizeof native_process); memset(&rate_wait, 0, sizeof rate_wait); memset(&clock_watch, 0, sizeof clock_watch);
    cat_state r = base_state(); r.grant_present = false; r.busy = true; snprintf(r.phase, sizeof r.phase, "recovering");
    snprintf(r.authorization.phase, sizeof r.authorization.phase, "idle"); playback(&r, "idle", 0, false); r.recovery.present = true;

    /* N-02, the native fixture: Spotify asked to wait, but retry_in_ms 0 means native's attempt runs now. retry_after_ms
     * is not a timer (review 2): no countdown of the UI's own, "Trying again now..."; the code at once (3 attempts) */
    reason(&r, "rate_limited", 3, 0); r.recovery.has_retry_after = true; r.recovery.retry_after_ms = 30000; repin(&r);
    recovery_scene("E15-recovery-rate-limited", "Spotify asked DISC to wait", "Your sign-in is saved.\nTrying again now...", "N-02");
    CHECK(shown(recovery_retry) && lv_obj_has_state(recovery_retry, LV_STATE_DISABLED) && !rate_wait.active, "rate limited mid-attempt: Try again off (an attempt runs), no timer started");
    for(int i = 0; i < 5; i++) status(&r);
    CHECK(!strcmp(text(auth_hint), "Your sign-in is saved.\nTrying again now...") && !rate_wait.active, "seconds later, still no invented countdown: %s", text(auth_hint));
    r.recovery.retry_after_ms = 3000;
    /* another 429 while native sleeps 4 s: native's countdown shows, Try again waits out Spotify's 3 s */
    reason(&r, "rate_limited", 4, 4000); r.recovery.has_retry_after = true; r.recovery.retry_after_ms = 3000; status(&r);
    recovery_scene("E15b-recovery-rate-limited-backoff", "Spotify asked DISC to wait", "Your sign-in is saved.\nTrying again in 4 s", "N-02");
    CHECK(lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "rate limited, backing off: Try again still held");
    for(int i = 0; i < 6; i++) { r.recovery.retry_in_ms -= r.recovery.retry_in_ms > 600 ? 600 : r.recovery.retry_in_ms - 1; status(&r); }
    CHECK(!lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "Spotify's wait over: Try again (%u ms left)", (unsigned)r.recovery.retry_in_ms);
    /* N-03: Spotify's own trouble, said as such */
    reason(&r, "server_error", 1, 8000); status(&r);
    recovery_scene("E16-recovery-server-error", "Spotify is having trouble", "It isn't your DISC or Wi-Fi.\nTrying again in 8 s", NULL);
    CHECK(!lv_obj_has_state(recovery_retry, LV_STATE_DISABLED), "server error: Try again");
    /* N-04: the session dropped, an attempt running now: the cause stays, no promise of a countdown */
    reason(&r, "session_lost", 0, 0); status(&r);
    recovery_scene("E17-recovery-session-lost", "Spotify connection lost", "Your sign-in is saved.\nTrying again now...", NULL);
    /* N-01: DNS; the code once 3 attempts failed (well before 15 s); after 6, the words ask about this Wi-Fi */
    reason(&r, "dns", 2, 4000); status(&r);
    CHECK(!strcmp(text(auth_title), "Can't reach Spotify") && !shown(trouble_code), "dns, 2 attempts: N-01, no code yet");
    reason(&r, "dns", 3, 4000); status(&r);
    recovery_scene("E18-recovery-dns-attempts", "Can't reach Spotify", "Your sign-in is saved.\nTrying again in 4 s", "N-01");
    reason(&r, "unreachable", 6, 16000); status(&r);
    recovery_scene("E18b-recovery-unreachable-lasting", "Can't reach Spotify", "Is this Wi-Fi online?\nTrying again in 16 s", "N-01");
    reason(&r, "unknown", 7, 16000); status(&r);
    CHECK(!strcmp(text(auth_hint), "Your sign-in is saved.\nTrying again in 16 s"), "unknown: the plain N-01 words (%s)", text(auth_hint));
    reason(&r, "unknown", 7, 0); status(&r);
    CHECK(!strcmp(text(auth_title), "Connecting to Spotify"), "unknown, an attempt running: connecting (%s)", text(auth_title));
    /* W-02 from native's reason alone (the route went, the hint's flag not yet); the UI's own Wi-Fi check stays first */
    reason(&r, "no_network", 1, 2000); status(&r);
    recovery_scene("E19-recovery-no-network", "Waiting for the internet", NULL, NULL);
    sp_test_wifi = false; status(&r);
    CHECK(!strcmp(text(auth_title), "DISC isn't on Wi-Fi") && shown(recovery_wifi), "no_network without a Wi-Fi link: W-01 (%s)", text(auth_title));
    sp_test_wifi = true;
    /* T-01 from native's reason while the UI's clock looks set; its stronger words after 4 attempts */
    reason(&r, "clock", 1, 2000); status(&r);
    CHECK(!strcmp(text(auth_title), "Setting the clock"), "clock reason: T-01 (%s)", text(auth_title));
    /* the next attempt runs now (retry 0) with this DISC's clock set: "clock" is only the last failure, so it says connecting */
    reason(&r, "clock", 1, 0); status(&r);
    recovery_scene("E19c-recovery-clock-stale-connecting", "Connecting to Spotify", "Signing in with the sign-in\nsaved on this DISC...", NULL);
    /* that attempt failed on the clock again (a certificate-time failure: a clock set wrong, an expired certificate in the
     * path): no longer stale. The next attempt keeps T-01, and its time adds up to the code (#70) */
    reason(&r, "clock", 2, 2000); status(&r);
    CHECK(!strcmp(text(auth_title), "Setting the clock") && clock_watch.persistent, "clock failed again: T-01 (%s)", text(auth_title));
    reason(&r, "clock", 2, 0); status(&r);
    recovery_scene("E19d-recovery-clock-persistent-attempt", "Setting the clock", "DISC needs the right time\nto reach Spotify. One moment...", NULL);
    uint64_t clock_from = cause_since;
    for(int i = 0; fake_now - clock_from < TROUBLE_RECOVERY_CODE_MS + 600; i++) { reason(&r, "clock", 2, i & 1 ? 0 : 2000); status(&r); }
    CHECK(cause_since == clock_from && shown(trouble_code) && !strcmp(text(trouble_code), "Code T-01") && !strcmp(text(auth_title), "Setting the clock"),
          "backoffs and attempts alternate: T-01 lasts, and its code shows after 15 s");
    reason(&r, "clock", 4, 2000); status(&r);
    recovery_scene("E19b-recovery-clock-attempts", "DISC's clock isn't set", NULL, "T-01");
    reason(&r, "clock", 4, 0); status(&r);
    CHECK(!strcmp(text(auth_title), "DISC's clock isn't set") && shown(trouble_code), "attempt 5 running: still the clock (%s)", text(auth_title));
    /* NTP corrects that clock (a step of a day): the next attempt may be stale again, once */
    sp_test_wall -= 86400; reason(&r, "clock", 4, 0); status(&r);
    CHECK(!strcmp(text(auth_title), "Connecting to Spotify") && !shown(trouble_code), "the clock stepped: connecting (%s)", text(auth_title));
    sp_test_wall += 86400;
    /* an older native (no reason): exactly the v8.7 screens */
    r.recovery.reason[0] = 0; r.recovery.has_attempts = false; r.recovery.attempts = 0; r.recovery.retry_in_ms = 8000; status(&r);
    CHECK(!strcmp(text(auth_title), "Can't reach Spotify") && !strcmp(text(auth_hint), "Your sign-in is saved.\nTrying again in 8 s") && !shown(trouble_code),
          "no reason: as before (%s)", text(auth_hint));

    /* Now Playing: which part failed. The DISC's own audio is not the track's fault */
    cat_state in = base_state(); repin(&in);
    open_liked(); click(rows[2]);
    cat_state queued = liked; queued.load_queued = true; respond(1, true, true, NULL, &queued);
    cat_state failed = liked; playback(&failed, "failed", 7, false); failed.playback.failed = true; snprintf(failed.playback.failure, sizeof failed.playback.failure, "helper");
    view = VIEW_PLAYING; status(&failed);
    scene("E21-np-audio-stopped");
    CHECK(now_known && !strncmp(text(now_title), "Synthetic Track 3", 17) && !strcmp(text(now_state), "DISC's audio stopped. Try again") && now_state_fits(),
          "helper: the DISC's audio, not the track (%s)", text(now_state));
    CHECK(shown(now_retry) && !shown(now_back), "helper: Try again, the row is still there");
    snprintf(failed.playback.failure, sizeof failed.playback.failure, "unavailable"); status(&failed);
    scene("E22-np-unavailable");
    CHECK(!strcmp(text(now_state), "This track isn't available") && now_state_fits() && !shown(now_retry) && shown(now_back), "unavailable: said, Back only (%s)", text(now_state));
    snprintf(failed.playback.failure, sizeof failed.playback.failure, "network"); status(&failed);
    CHECK(!strcmp(text(now_state), "Couldn't load this track") && now_state_fits() && shown(now_retry), "network: %s", text(now_state));
    { cat_state gone = failed; gone.generation++; snprintf(gone.playback.failure, sizeof gone.playback.failure, "helper"); status(&gone);
      CHECK(shown(now_retry) && !shown(now_back), "helper, the list reloaded with the song in it: Try again still");
      last_pick.root = ROOT_ALBUMS; with_tracks(&gone, 5, 40, true, NULL); snprintf(gone.error, sizeof gone.error, "playback_failed"); status(&gone);
      CHECK(shown(now_back) && !shown(now_retry) && !strcmp(text(now_state), "DISC's audio stopped"), "helper, its row gone: Back, and no \"Try again\" in the words (%s)", text(now_state));
      last_pick.root = ROOT_LIKED; }
    snprintf(failed.playback.failure, sizeof failed.playback.failure, "sink"); status(&failed);
    view = VIEW_LIST; render(); scene("E25-pill-audio-failed");
    CHECK(shown(pill) && !strcmp(text(pill_text), "Audio failed")
          && lv_text_get_width(text(pill_text), (uint32_t)strlen(text(pill_text)), lv_obj_get_style_text_font(pill_text, 0), 0) <= lv_obj_get_width(pill_text),
          "the mini-player: \"%s\" fits", text(pill_text));
    view = VIEW_PLAYING; forget_now(); status(&failed);
    scene("E23-np-audio-stopped-unnamed");
    CHECK(!strcmp(text(now_title), "DISC's audio stopped") && shown(now_back) && !shown(now_retry), "unnamed helper failure: the title says it, Back to list (%s)", text(now_title));
    failed.playback.failure[0] = 0; status(&failed);
    CHECK(!strcmp(text(now_title), "Couldn't play this track"), "no failure reported: as before (%s)", text(now_title));
    status(&in); view = VIEW_HOME; render();

    /* Now Playing while native restores a track: the short reason */
    cat_state rec = base_state(); rec.reconnecting = true; rec.grant_present = false; rec.busy = true;
    snprintf(rec.phase, sizeof rec.phase, "recovering"); snprintf(rec.authorization.phase, sizeof rec.authorization.phase, "idle"); playback(&rec, "paused", 4, false);
    static const struct { const char *why, *words; } restore[] = {
        { "server_error", "Spotify is having trouble..." }, { "no_network", "Waiting for the internet..." }, { "dns", "Trying to reach Spotify..." },
        { "rate_limited", "Spotify asked to wait..." }, { "clock", "Setting the clock..." }, { "session_lost", "Reconnecting..." } };
    view = VIEW_PLAYING;
    for(unsigned i = 0; i < sizeof restore / sizeof *restore; i++) {
        snprintf(rec.reconnecting_reason, sizeof rec.reconnecting_reason, "%s", restore[i].why); status(&rec); render();
        if(!i) scene("E24-np-reconnecting-server");
        CHECK(shown(now_panel) && !strcmp(text(now_state), restore[i].words) && now_state_fits(), "restoring, %s: \"%s\" fits", restore[i].why, text(now_state));
    }
    sp_test_wifi = false; status(&rec); CHECK(!strcmp(text(now_state), "Waiting for Wi-Fi..."), "restoring without a Wi-Fi link: Wi-Fi first (%s)", text(now_state));
    sp_test_wifi = true; status(&in); view = VIEW_HOME; render();

    /* a crash loop (v8.8 uptime): the supervisor keeps respawning the service; Restart DISC, at once */
    fake_uptime = 600000; repin(&in);
    CHECK(native_process.known && !native_process.respawns, "crash loop: the first uptime is the baseline");
    fake_uptime = 1200; repin(&in);
    CHECK(native_process.respawns == 1 && !trouble_crash_loop(&native_process, fake_now) && shown(home), "one respawn: a crash, the service answers again");
    fake_now += 20000; fake_uptime = 900; repin(&in);
    CHECK(trouble_crash_loop(&native_process, fake_now) && shown(home) && !shown(auth_panel), "a second respawn 20 s later: a loop, nothing on the glass while it answers");
    fail_poll("catalog_unavailable"); uint64_t since = link_trouble.since; render();
    CHECK(shown(home) && !shown(auth_panel), "crash loop: a brief miss is still held");
    fail_until("catalog_unavailable", since, TROUBLE_GRACE_MS);
    service_screen("E20-service-crash-loop", PRODUCT_NAME " keeps stopping", NULL, DISC_RESTART_LABEL, "Try now", "S-17");
    CHECK(!strncmp(text(auth_hint), DISC_RESTART_THIS "\n", strlen(DISC_RESTART_THIS "\n")), "crash loop: what fixes it (%s)", text(auth_hint));
    int discs = sp_test_disc_restarts; click(trouble_primary); CHECK(sp_test_disc_restarts == discs + 1, "crash loop: Restart DISC");
    /* review 3: the same process answers on; 30 s after its start the loop is over, and a brief miss is an ordinary one */
    fake_now += poll_gap(600); tick(NULL); fake_uptime = (uint64_t)((int64_t)fake_now - native_process.start); respond(1, true, false, NULL, NULL); respond(1, true, false, NULL, &in);
    CHECK(shown(home) && native_process.respawns == 2, "back: the same process, still counted");
    CHECK(trouble_crash_loop(&native_process, fake_now), "a few seconds after its start: still suspected");
    while((int64_t)fake_now - native_process.start < (int64_t)TROUBLE_CRASH_CLEAR_MS) status(&in);
    CHECK(!trouble_crash_loop(&native_process, fake_now), "answering 30 s after its start: no longer a crash loop");
    fail_poll("catalog_unavailable"); since = link_trouble.since; fail_until("catalog_unavailable", since, TROUBLE_GRACE_MS + 100);
    scene("E20b-service-miss-after-loop");
    CHECK(!strcmp(text(auth_title), "Starting " PRODUCT_NAME) && !shown(trouble_code), "a brief miss 30 s into a healthy process: connecting as usual, no S-17 (%s)", text(auth_title));
    fail_until("catalog_unavailable", since, TROUBLE_CONNECT_MS);
    CHECK(!strcmp(text(trouble_code), "Code S-10") && !strcmp(text(trouble_primary_label), "Restart " PRODUCT_NAME), "and FAILED offers Restart SpotiDisc again (%s)", text(trouble_code));
    fake_uptime = 0; reset_service(&in);
    fake_detail = false; fake_v8 = false; fake_page = 0; fake_recovery_retry = false; fake_auth_recovery = false;
    memset(&native_process, 0, sizeof native_process); repin(&in); view = VIEW_HOME; render();
}
/* ---------------- Back from an album (ui-review P2-4): the list where the user left it, never Home while it loads ---------------- */
static void back_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME;
    fake_queue_cap = false; fake_v8 = true; fake_page = 20; fake_filter = false; fake_recovery_retry = false;
    cat_state home_state = base_state(); repin(&home_state);
    int before = sent_count; click(home_albums); CHECK(sent[before] == CAT_LIBRARY_ALBUMS, "back: Albums");
    cat_state loading = admitted(&home_state); respond(1, true, true, NULL, &loading);
    cat_state root = loading; with_library(&root, "albums", "Albums", 20, 0, true, false); status(&root);
    lv_obj_update_layout(screen); lv_obj_scroll_to_view(rows[11], LV_ANIM_OFF); lv_obj_update_layout(screen);
    int32_t y = lv_obj_get_scroll_y(list);
    CHECK(y > 200 && fully_visible(rows[11]), "back: scrolled down to album 12 (%d)", (int)y);
    /* open album 12, then Back: native's parent window comes back where the user left it */
    before = sent_count; click(rows[11]); CHECK(sent[before] == CAT_LIBRARY_OPEN && sent_index[before] == 11, "back: album 12 opens");
    cat_state opening = admitted(&root); respond(1, true, true, NULL, &opening);
    cat_state album = opening; with_library(&album, "album", "Synthetic Album 12", 8, 0, false, true); status(&album);
    CHECK(shown(list_head) && lv_obj_get_scroll_y(list) == 0, "back: the album opens at its top");
    before = sent_count; spotify_catalog_back(); CHECK(sent[before] == CAT_LIBRARY_BACK && view == VIEW_LIST, "back: Back sends library_back");
    cat_state going = admitted(&album); respond(1, true, true, NULL, &going);
    root = going; with_library(&root, "albums", "Albums", 20, 0, true, false); status(&root); lv_obj_update_layout(screen);
    scene("B9-back-restores-scroll");
    CHECK(lv_obj_get_scroll_y(list) == y && fully_visible(rows[11]), "back: the albums list is where the user left it (%d, was %d)", (int)lv_obj_get_scroll_y(list), (int)y);
    /* Back while the album is still opening: no jump to Home; once it opens, one Back takes the list back up */
    before = sent_count; click(rows[11]); opening = admitted(&root); respond(1, true, true, NULL, &opening);
    CHECK(!strcmp(text(state_label), "Opening album..."), "back: opening");
    int backs = count_sent(CAT_LIBRARY_BACK, before); spotify_catalog_back();
    scene("B10-back-while-opening");
    CHECK(view == VIEW_LIST && back_pending.active && !strcmp(text(state_label), "Going back...") && fully_visible(state_label) && count_sent(CAT_LIBRARY_BACK, before) == backs,
          "back while opening: stays in the list, says it is going back (in view), waits");
    album = opening; with_library(&album, "album", "Synthetic Album 12", 8, 0, false, true);
    before = sent_count; status(&album);
    CHECK(count_sent(CAT_LIBRARY_BACK, before) == 1 && !back_pending.active && view == VIEW_LIST, "back while opening: the album arrived, Back goes up once");
    going = admitted(&album); respond(1, true, true, NULL, &going);
    root = going; with_library(&root, "albums", "Albums", 20, 0, true, false); status(&root); lv_obj_update_layout(screen);
    CHECK(lv_obj_get_scroll_y(list) == y && !shown(list_head), "back while opening: back on the albums, where the user was (%d)", (int)lv_obj_get_scroll_y(list));
    /* the open fails: the parent stays, nothing more is sent */
    before = sent_count; click(rows[11]); opening = admitted(&root); respond(1, true, true, NULL, &opening);
    spotify_catalog_back(); cat_state failed = library_failed(&opening, "library_unavailable"); status(&failed); status(&failed);
    CHECK(view == VIEW_LIST && !back_pending.active && count_sent(CAT_LIBRARY_BACK, before) == 0, "back while opening, the open fails: stays on the albums");
    root = failed; with_library(&root, "albums", "Albums", 20, 0, true, false); status(&root);
    /* inside an album while a request is in flight: Back waits for it, then goes up (not Home) */
    click(rows[3]); opening = admitted(&root); respond(1, true, true, NULL, &opening);
    album = opening; with_library(&album, "album", "Synthetic Album 4", 8, 0, false, true); playback(&album, "playing", 5, true); status(&album);
    before = sent_count; CHECK(spotify_transport(SPOTIFY_TOGGLE) == 1 && cat_busy(&client) && client.command == CAT_PAUSE, "back: a Pause in flight (Home's toggle)");
    spotify_catalog_back(); CHECK(view == VIEW_LIST && back_pending.active && count_sent(CAT_LIBRARY_BACK, before) == 0, "back while a request is in flight: waits");
    playback(&album, "paused", 5, false); respond(1, true, true, NULL, &album);
    CHECK(count_sent(CAT_LIBRARY_BACK, before) == 1 && !back_pending.active, "back: the Pause settled, Back goes up");
    going = admitted(&album); respond(1, true, true, NULL, &going); root = going; with_library(&root, "albums", "Albums", 20, 0, true, false); status(&root);
    /* a second Back while waiting is the way out: Home */
    click(rows[5]); opening = admitted(&root); respond(1, true, true, NULL, &opening);
    spotify_catalog_back(); CHECK(back_pending.active && view == VIEW_LIST, "back: waiting");
    spotify_catalog_back(); CHECK(!back_pending.active && view == VIEW_HOME, "back: a second Back while waiting goes Home");
    album = opening; with_library(&album, "album", "Synthetic Album 6", 8, 0, false, true); before = sent_count; status(&album);
    CHECK(count_sent(CAT_LIBRARY_BACK, before) == 0 && view == VIEW_HOME, "back: nothing is sent once the user left");
    fake_v8 = false; fake_page = 0; cat_state idle = base_state(); repin(&idle); view = VIEW_HOME; render();
}
/* ---------------- repaint and wakeup budget (device: mq_ui 8.6% of a core, ~88 wakeups/s while a song plays) ----------
 * Every pixel LVGL is asked to redraw goes through the display's INVALIDATE_AREA event: the union of those areas over one
 * poll is what the panel repaints for it. An idle poll (nothing changed but the clock) must repaint next to nothing, and
 * no Spotify animation may keep running while its view is not on the glass (main.c sleeps 5 ms while any anim runs). */
static uint8_t inv_map[360 * 360];
static long inv_px;
static void inv_area(lv_event_t *e) {
    const lv_area_t *a = lv_event_get_param(e);
    for(int y = a->y1 < 0 ? 0 : a->y1; y <= a->y2 && y < 360; y++)
        for(int x = a->x1 < 0 ? 0 : a->x1; x <= a->x2 && x < 360; x++) if(!inv_map[y * 360 + x]) { inv_map[y * 360 + x] = 1; inv_px++; }
}
static void inv_reset(void) { lv_refr_now(NULL); memset(inv_map, 0, sizeof inv_map); inv_px = 0; }
/* the average px invalidated by n polls of s (STATUS, then the chained queue view q), the position moving by step ms */
static long idle_polls(cat_state *s, const cat_queue *q, int n, uint64_t step) {
    qpoll(s, q, false); render(); lv_obj_update_layout(screen);   /* settle on this state first, its artwork decoded */
    for(int k = 0; k < 30 && art_job.active; k++) { answer(SPOTIFY_ART_DONE, art_job.side, art_pattern(art_job.side)); render(); }
    qpoll(s, q, false); render(); lv_obj_update_layout(screen);
    long total = 0;
    for(int i = 0; i < n; i++) {
        inv_reset(); s->playback.position_ms += step; qpoll(s, q, false); lv_obj_update_layout(screen); total += inv_px;
    }
    lv_refr_now(NULL);
    return total / n;
}
static void perf_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME; album_art = ART_SQUARE;
    fake_queue_cap = true; fake_v8 = true; fake_page = 20; fake_art = true;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);   /* INFO: a v8 native with the queue and artwork */
    cat_state idle = base_state(); with_tracks(&idle, 20, 0, true, NULL); with_art(&idle, 9, 0x900, -1, 0, 0);
    respond(1, true, false, NULL, &idle);
    cat_queue none = qview("none", 0, NULL, false, false, false, false); fake_queue = none; respond(1, true, false, NULL, NULL);
    long home_idle_px = idle_polls(&idle, &none, 5, 0);
    cat_state play = idle; playback(&play, "playing", 51, true); with_art(&play, 9, 0x900, -1, 51, 0x951);
    play.playback.has_position = play.playback.has_duration = true; play.playback.position_ms = 61000; play.playback.duration_ms = 241000;
    cat_queue q = qview("album", 51, "A Queue Song With A Title Far Too Long For The Glass", true, true, false, false);
    long home_play_px = idle_polls(&play, &q, 5, 600);
    view = VIEW_PLAYING; playing_return = VIEW_HOME; render();
    long np_play_px = idle_polls(&play, &q, 5, 600);
    CHECK(lv_anim_get(now_title, NULL) != NULL, "perf: the long title scrolls on Now Playing");
    cat_state paused = play; playback(&paused, "paused", 51, false);
    paused.playback.has_position = paused.playback.has_duration = true; paused.playback.duration_ms = 241000;
    long np_paused_px = idle_polls(&paused, &q, 5, 0);
    /* synced lyrics, 40 lines: a poll on the same sung line repaints nothing (it used to recolour every line) */
    view = VIEW_LYRICS; lyrics_anim = false; render();
    cat_lyrics *ly = &client.lyrics; memset(ly, 0, sizeof *ly); ly->present = true; ly->generation = 51; ly->phase = CAT_LYRICS_AVAILABLE; ly->synced = true;
    snprintf(ly->instance, sizeof ly->instance, "%s", client.native_instance); ly->count = ly->total = 40;
    for(unsigned i = 0; i < 40; i++) { ly->lines[i].has_start = true; ly->lines[i].start_ms = i * 5000u; snprintf(ly->lines[i].text, sizeof ly->lines[i].text, "Lyric line %u", i + 1); }
    lyrics_forget(); lyr.generation = 51; snprintf(lyr.instance, sizeof lyr.instance, "%s", client.native_instance); client.ok = true; lyrics_take(1, fake_now);
    long lyrics_px = idle_polls(&paused, &q, 5, 0);
    int sung = lyr.current; CHECK(sung >= 0 && sung < 39 && lyr.lit == sung, "perf: the sung lyric line is lit (%d)", sung);
    paused.playback.position_ms += 5000; qpoll(&paused, &q, false); render();
    unsigned bright = 0; for(unsigned i = 0; i < 40; i++) bright += lv_color_eq(lv_obj_get_style_text_color(lyr_labels[i], 0), sp(SP_TEXT));
    CHECK(lyr.current == sung + 1 && bright == 1 && lv_color_eq(lv_obj_get_style_text_color(lyr_labels[sung + 1], 0), sp(SP_TEXT)),
          "perf: one bright line, the new one, after a line change (%u)", bright);
    paused.playback.position_ms -= 5000; lyrics_anim = true; view = VIEW_PLAYING; render();
    album_art = ART_CIRCLE; render();
    long np_circle_px = idle_polls(&play, &q, 5, 600);
    CHECK(showing(now_backdrop) && !shown(now_cover), "perf: the full-circle polls ran over the art");
    album_art = ART_SQUARE; render();
    view = VIEW_LIST; root_kind = ROOT_LIKED; render();
    long list_px = idle_polls(&play, &q, 5, 600);
    printf("perf: px invalidated per idle poll: Home idle %ld, Home playing %ld, Now Playing playing %ld, paused %ld, full circle %ld, list %ld, lyrics %ld\n",
           home_idle_px, home_play_px, np_play_px, np_paused_px, np_circle_px, list_px, lyrics_px);
    /* the clock moves the ring and the elapsed time (a few hundred px); nothing else repaints */
    CHECK(home_idle_px == 0 && home_play_px == 0 && np_paused_px == 0 && lyrics_px == 0, "perf: a poll that changes nothing repaints nothing (Home %ld/%ld, paused %ld, lyrics %ld)",
          home_idle_px, home_play_px, np_paused_px, lyrics_px);
    CHECK(np_play_px <= 4000 && np_circle_px <= 4000 && list_px <= 4000, "perf: a playing poll repaints only the ring and the time (%ld, %ld, list %ld px)",
          np_play_px, np_circle_px, list_px);
    /* leaving Now Playing (to Home, or the screen hidden or asleep) stops its marquee: nothing keeps main.c at 5 ms sleeps */
    view = VIEW_PLAYING; render(); CHECK(lv_anim_get(now_title, NULL) != NULL, "perf: the marquee runs again on Now Playing");
    spotify_catalog_back(); render();
    CHECK(view == VIEW_HOME && lv_anim_count_running() == 0, "perf: no Spotify animation runs after leaving Now Playing (%u)", (unsigned)lv_anim_count_running());
    view = VIEW_PLAYING; render(); spotify_catalog_visibility(false);
    CHECK(lv_anim_count_running() == 0, "perf: no Spotify animation runs while the screen is hidden (%u)", (unsigned)lv_anim_count_running());
    spotify_catalog_visibility(true); qpoll(&play, &q, false); view = VIEW_PLAYING; render();   /* a re-shown screen re-pins native first */
    CHECK(lv_anim_get(now_title, NULL) != NULL, "perf: the marquee comes back with the screen");
    /* a long-pressed row title scrolls only while its list is on the glass */
    view = VIEW_LIST; render(); lv_obj_send_event(rows[2], LV_EVENT_LONG_PRESSED, NULL);
    CHECK(peek == 2 && lv_label_get_long_mode(titles[2]) == LV_LABEL_LONG_SCROLL_CIRCULAR, "perf: a long press scrolls that row's title");
    spotify_catalog_back(); render();
    CHECK(lv_anim_count_running() == 0 && lv_label_get_long_mode(titles[2]) == LV_LABEL_LONG_DOT, "perf: leaving the list stops the row marquee (%u)",
          (unsigned)lv_anim_count_running());
    view = VIEW_LIST; render(); lv_obj_send_event(rows[1], LV_EVENT_LONG_PRESSED, NULL); spotify_catalog_visibility(false);
    CHECK(lv_anim_count_running() == 0 && lv_label_get_long_mode(titles[1]) == LV_LABEL_LONG_DOT, "perf: hiding the screen stops the row marquee");
    spotify_catalog_visibility(true); qpoll(&play, &q, false); view = VIEW_HOME; render();
    /* P2-5: a dimmed panel animates nothing endlessly: the marquee and a row peek stop, the caret is a timer that pauses */
    view = VIEW_PLAYING; render(); CHECK(lv_anim_get(now_title, NULL) != NULL, "dim: the marquee runs while lit");
    spotify_catalog_dimmed(true);
    CHECK(lv_anim_count_running() == 0 && lv_label_get_long_mode(now_title) == LV_LABEL_LONG_DOT, "dim: no animation runs while dimmed (%u)", (unsigned)lv_anim_count_running());
    qpoll(&play, &q, false); CHECK(lv_anim_count_running() == 0, "dim: a poll does not restart it");
    spotify_catalog_dimmed(false); CHECK(lv_anim_get(now_title, NULL) != NULL, "dim: lit again, the marquee comes back");
    view = VIEW_LIST; render(); lv_obj_send_event(rows[1], LV_EVENT_LONG_PRESSED, NULL); spotify_catalog_dimmed(true);
    CHECK(lv_anim_count_running() == 0 && peek < 0, "dim: a row peek stops"); spotify_catalog_dimmed(false);
    view = VIEW_HOME; render(); click(home_search);
    CHECK(spotify_keyboard_active() && lv_anim_count_running() == 0 && kb_caret_timer && !kb_caret_timer->paused, "keyboard: the caret blinks on a timer, not an animation");
    spotify_catalog_dimmed(true); CHECK(kb_caret_timer->paused, "dim: the caret stops");
    spotify_catalog_dimmed(false); CHECK(!kb_caret_timer->paused, "lit: the caret blinks again");
    keyboard_close(); CHECK(kb_caret_timer->paused, "the keyboard closed: the caret timer pauses");
    /* P2-6: one render per idle poll (STATUS; its unchanged queue view and the requests going out render nothing) */
    view = VIEW_PLAYING; render(); qpoll(&play, &q, false);
    { unsigned r0 = render_calls; play.playback.position_ms += 600; qpoll(&play, &q, false);
      CHECK(render_calls - r0 == 1, "P2-6: one render per idle poll (%u)", render_calls - r0);
      cat_queue q2 = q; snprintf(q2.title, sizeof q2.title, "Another Title"); r0 = render_calls; qpoll(&play, &q2, false);
      CHECK(render_calls - r0 == 2 && !strcmp(text(now_title), "Another Title"), "P2-6: a changed queue view renders (%u)", render_calls - r0);
      qpoll(&play, &q, false); }
    view = VIEW_HOME; render();

    /* the status cadence: 500 ms at rest, POLL_SETTLE while an accepted request settles in native */
    view = VIEW_LIST; root_kind = ROOT_LIKED; render(); qpoll(&idle, &none, false); render();
    fake_now += 200; tick(NULL); CHECK(!cat_busy(&client), "cadence: no poll 200 ms after a settled one");
    fake_now += 400; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS, "cadence: 500 ms at rest");
    respond(1, true, false, NULL, &idle); fake_queue = none; respond(1, true, false, NULL, NULL);
    int before = sent_count; click(rows[3]); CHECK(sent[before] == CAT_SELECT, "cadence: a row Select");
    cat_state loading = idle; loading.load_queued = true; respond(1, true, true, NULL, &loading);
    CHECK(timer->period <= 150, "cadence: the timer follows a loading track closely (%u ms)", (unsigned)timer->period);
    fake_now += 130; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS, "cadence: the next STATUS 130 ms after the accepted Select");
    respond(1, true, false, NULL, &loading); fake_queue = none; respond(1, true, false, NULL, NULL);
    fake_now += 130; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS, "cadence: fast while native still loads");
    respond(1, true, false, NULL, &loading); fake_queue = none; respond(1, true, false, NULL, NULL);
    for(int i = 0; i < 40; i++) {   /* native never finishes the load: fast polling stops ~5 s after the tap */
        fake_now += 130; tick(NULL);
        if(cat_busy(&client) && client.command == CAT_STATUS) { respond(1, true, false, NULL, &loading); if(cat_busy(&client)) { fake_queue = none; respond(1, true, false, NULL, NULL); } }
    }
    CHECK(timer->period == 500, "cadence: a load native never finishes falls back to 500 ms after 5 s (%u ms)", (unsigned)timer->period);
    fake_now += 500; tick(NULL);
    cat_state started = idle; playback(&started, "playing", 61, true); respond(1, true, false, NULL, &started); fake_queue = none; respond(1, true, false, NULL, NULL);
    CHECK(timer->period == 500, "cadence: back to 500 ms once playing (%u ms)", (unsigned)timer->period);
    fake_now += 130; tick(NULL); CHECK(!cat_busy(&client), "cadence: no fast poll once settled");
    view = VIEW_PLAYING; render();
    before = sent_count; click(pause_button); CHECK(sent[before] == CAT_PAUSE, "cadence: Pause");
    respond(1, true, true, NULL, &started);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = none; respond(1, true, false, NULL, NULL); }   /* chained after a control */
    fake_now += 130; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS && pending.control.command == CAT_PAUSE, "cadence: fast while a Pause is unconfirmed");
    cat_state paused2 = started; playback(&paused2, "paused", 61, false); respond(1, true, false, NULL, &paused2); fake_queue = none; respond(1, true, false, NULL, NULL);
    CHECK(!gate_busy(&pending.control) && timer->period == 500, "cadence: confirmed, back to 500 ms");

    /* panel off: STATUS every 5 s, the queue view only while Spotify holds the audio; waking polls at once */
    view = VIEW_HOME; render(); spotify_catalog_visibility(false); spotify_catalog_screen_off(true);
    CHECK(timer->period == 5000, "screen off: a 5 s loop (%u ms)", (unsigned)timer->period);
    fake_now += 1100; tick(NULL); CHECK(!cat_busy(&client), "screen off: no 1 s poll");
    fake_now += 4000; tick(NULL); CHECK(cat_busy(&client) && client.command == CAT_STATUS, "screen off: a poll after 5 s");
    respond(1, true, false, NULL, &paused2);
    CHECK(cat_busy(&client) && client.command == CAT_QUEUE_STATUS && spotify_owns_audio(), "screen off: the queue view follows while Spotify holds the audio");
    fake_queue = none; respond(1, true, false, NULL, NULL);
    for(int i = 0; i < 3; i++) { fake_now += 5100; tick(NULL); respond(-1, false, false, "request_timeout", NULL); fake_now += 5100; tick(NULL); respond(1, true, false, NULL, NULL); }
    CHECK(spotify_owns_audio(), "screen off: slow, even failing, polls never release the held audio");
    fake_now += 5100; tick(NULL); respond(1, true, false, NULL, &paused2); fake_queue = none; if(cat_busy(&client)) respond(1, true, false, NULL, NULL);
    cat_state stopped = paused2; playback(&stopped, "stopped", 61, false);
    fake_now += 5100; tick(NULL); respond(1, true, false, NULL, &stopped);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = none; respond(1, true, false, NULL, NULL); }
    CHECK(!spotify_owns_audio(), "screen off: a settled stop still releases it");
    fake_now += 5100; tick(NULL); respond(1, true, false, NULL, &stopped);
    CHECK(!cat_busy(&client), "screen off: no queue view while Spotify holds nothing");
    fake_now += 300; spotify_catalog_screen_off(false);
    CHECK(cat_busy(&client) && client.command == CAT_STATUS, "wake: a STATUS at once");
    respond(1, true, false, NULL, &stopped); if(cat_busy(&client)) { fake_queue = none; respond(1, true, false, NULL, NULL); }
    CHECK(timer->period == 5000, "wake, hidden: 5 s (%u ms)", (unsigned)timer->period);
    spotify_catalog_visibility(true); qpoll(&idle, &none, false); view = VIEW_HOME; render();
    fake_queue_cap = fake_v8 = fake_art = false; fake_page = 0; lv_anim_delete_all();
}

/* ---------------- a track change is an incremental update, never a rebuild ----------------
 * PHYSICALLY CIRCULAR 360x360 GLASS. Native's own advance to the next song (and a Select, next or previous) makes
 * STATUS busy with a load while the catalog rows stay native's; then a new playback generation; then the queue view
 * names the new song; then its art lands. Each step may write only what differs: no object is created or deleted, no
 * key widget is replaced, the title is set once (its marquee is not restarted by the polls in between), the full-circle
 * layout does not flip to the square look and back, the list keeps its rows and scroll, and the stock Home card changes
 * once. Every pixel LVGL is asked to redraw is counted (INVALIDATE_AREA), per step, inside the circle. */
static int tree_count(lv_obj_t *o) { int n = 1; for(uint32_t i = 0; i < lv_obj_get_child_count(o); i++) n += tree_count(lv_obj_get_child(o, i)); return n; }
static long glass_total;
static long inv_glass(void) {
    long n = 0, all = 0;
    for(int y = 0; y < 360; y++) for(int x = 0; x < 360; x++) {
        double dx = x + .5 - 180, dy = y + .5 - 180;
        if(dx * dx + dy * dy > 180.0 * 180.0) continue;
        all++; n += inv_map[y * 360 + x];
    }
    glass_total = all; return n;
}
/* what one step changed on the watched objects: label words, image sources, shown/hidden */
#define TW_MAX 16
static struct { lv_obj_t *o; char text[160]; const void *src; bool shown; int texts, srcs, flips; } tw[TW_MAX];
static int tw_count;
static void tw_watch(lv_obj_t *o) {
    if(tw_count >= TW_MAX) return;
    tw[tw_count].o = o; tw[tw_count].texts = tw[tw_count].srcs = tw[tw_count].flips = 0; tw_count++;
}
static void tw_take(bool count) {
    for(int i = 0; i < tw_count; i++) {
        lv_obj_t *o = tw[i].o; bool label = lv_obj_check_type(o, &lv_label_class), image = lv_obj_check_type(o, &lv_image_class);
        const char *t = label ? text(o) : ""; const void *src = image ? lv_image_get_src(o) : NULL; bool sh = shown(o);
        if(count) { tw[i].texts += label && strcmp(t, tw[i].text); tw[i].srcs += image && src != tw[i].src; tw[i].flips += sh != tw[i].shown; }
        snprintf(tw[i].text, sizeof tw[i].text, "%s", t); tw[i].src = src; tw[i].shown = sh;
    }
}
static int tw_find(lv_obj_t *o) { for(int i = 0; i < tw_count; i++) if(tw[i].o == o) return i; return 0; }
/* one step of the advance: the px it repaints inside the circle, whether that is (nearly) the whole glass, and whether the
 * title's marquee was restarted (a restarted LONG_SCROLL_CIRCULAR animation starts over from act_time <= 0) */

static int marquee_restarts;
static long step_px[8]; static int full_steps, steps;
static uint64_t step_art[8];   /* the playback generation of the full-circle art on the glass after each step (0: none) */
static uint64_t backdrop_generation(void) {
    const void *src = shown(now_backdrop) ? lv_image_get_src(now_backdrop) : NULL;
    for(unsigned k = 0; src && k < ART_SLOTS; k++) if(art_cache[k].used && src == &art_cache[k].dsc) return art_cache[k].playback_generation;
    return 0;
}
static void advance_step(const char *name, const cat_state *s, const cat_queue *q, bool art) {
    lv_anim_t *a = lv_anim_get(now_title, NULL); if(a) a->act_time = 777;
    inv_reset();
    if(art) { answer(SPOTIFY_ART_DONE, art_job.side, art_pattern(art_job.side)); render(); }
    else qpoll(s, q, false);
    lv_obj_update_layout(screen);
    long px = inv_glass(); if(steps < 8) { step_px[steps] = px; step_art[steps] = backdrop_generation(); } steps++;
    if(px * 10 >= glass_total * 9) full_steps++;
    a = lv_anim_get(now_title, NULL);
    if(view == VIEW_PLAYING && !dimmed && (!a || a->act_time < 777)) marquee_restarts++;
    tw_take(true);
    printf("  track change %-28s %6ld px (%3ld%% of the glass)\n", name, px, px * 100 / (glass_total ? glass_total : 1));
}
static void track_change_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME; album_art = ART_CIRCLE;
    fake_queue_cap = true; fake_v8 = true; fake_page = 20; fake_art = true;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state idle = base_state(); with_tracks(&idle, 20, 0, true, NULL); with_art(&idle, 9, 0x900, -1, 0, 0);
    respond(1, true, false, NULL, &idle); fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL);
    /* song one plays, named by the queue, its full-circle art decoded */
    cat_state one = idle; playback(&one, "playing", 71, true); with_art(&one, 9, 0x900, -1, 71, 0x971);
    one.playback.has_position = one.playback.has_duration = true; one.playback.position_ms = 236000; one.playback.duration_ms = 241000;
    cat_queue q1 = qview("album", 71, "The First Song Has A Title Far Too Long For The Glass", true, true, false, true);
    qpoll(&one, &q1, false); view = VIEW_PLAYING; playing_return = VIEW_HOME; render();
    for(int k = 0; k < 30 && art_job.active; k++) { answer(SPOTIFY_ART_DONE, art_job.side, art_pattern(art_job.side)); render(); }
    qpoll(&one, &q1, false); render(); lv_obj_update_layout(screen);
    CHECK(showing(now_backdrop) && !shown(now_cover) && lv_anim_get(now_title, NULL), "advance: song one over its full-circle art, its title scrolling");
    /* the advance: native's own end of song one */
    cat_state ending = one; ending.busy = true; ending.load_queued = true; snprintf(ending.playback.phase, sizeof ending.playback.phase, "ended");
    ending.playback.sink_running = false; ending.playback.position_ms = 241000;
    cat_queue q1p = q1; q1p.pending = true;
    cat_state loading = ending; loading.load_queued = false; playback(&loading, "loading", 72, false); loading.playback.load_pending = true;
    loading.playback.has_position = true; loading.playback.has_duration = false; loading.playback.position_ms = 0;
    cat_state two = idle; playback(&two, "playing", 72, true); with_art(&two, 9, 0x900, -1, 72, 0x972);
    two.playback.has_position = two.playback.has_duration = true; two.playback.position_ms = 400; two.playback.duration_ms = 198000;
    cat_queue q2 = qview("album", 72, "And The Second Song Also Has A Title Far Too Long", true, true, false, true);
    int objects = tree_count(panel);
    lv_obj_t *keys[] = { now_panel, now_title, now_artist, now_state, now_ring, now_time, now_backdrop, now_cover, now_image, title_fade_l, title_fade_r,
                         pause_button, prev_button, next_button, home_card, card_title, list, rows[0], titles[0], pill };
    lv_obj_t *kept[sizeof keys / sizeof *keys]; memcpy(kept, keys, sizeof keys);
    tw_count = 0; tw_watch(now_title); tw_watch(now_artist); tw_watch(now_state); tw_watch(now_ring); tw_watch(now_time); tw_watch(now_backdrop);
    tw_watch(now_cover); tw_watch(title_fade_l); tw_watch(pause_button); tw_watch(next_button); tw_take(false);
    int home_calls = home_np.calls; marquee_restarts = 0; full_steps = 0; steps = 0;
    advance_step("1 song one ends (busy)", &ending, &q1p, false);
    scene("Y1-advance-ending-circle");
    advance_step("2 song two loads", &loading, &q1p, false);
    scene("Y2-advance-loading-circle");
    advance_step("3 song two named", &two, &q2, false);
    scene("Y3-advance-named-circle");
    CHECK(art_job.active && art_job.now && art_job.side == 360, "advance: song two's full-circle art is asked for");
    /* named, its art still decoding: the last song's name stays with the last song's art (never one song's art under the
     * other's name), and the ring stays where song one ended */
    CHECK(art_wait && !strcmp(text(now_title), q1.title) && step_art[1] == 71 && step_art[2] == 71, "advance: song one's name and art stay together while song two's art decodes (art %llu/%llu)",
          (unsigned long long)step_art[1], (unsigned long long)step_art[2]);
    advance_step("4 its art lands", NULL, NULL, true);
    CHECK(step_art[3] == 72 && !strcmp(text(now_title), q2.title), "advance: song two's name and art arrive in one frame (art %llu)", (unsigned long long)step_art[3]);
    advance_step("5 next poll", &two, &q2, false);
    scene("Y4-advance-art-circle");
    int ti = tw_find(now_title), ai = tw_find(now_artist), si = tw_find(now_state), ri = tw_find(now_ring), bi = tw_find(now_backdrop), ci = tw_find(now_cover);
    CHECK(tree_count(panel) == objects && !memcmp(kept, keys, sizeof keys), "advance: no Spotify object created, deleted or replaced (%d objects)", objects);
    CHECK(tw[ti].texts == 1 && !strcmp(text(now_title), q2.title), "advance: the title is set once, old to new (%d sets)", tw[ti].texts);
    CHECK(tw[ai].texts == 0 && tw[ai].flips == 0 && tw[si].flips == 0, "advance: the artist line stays, no state words flash between songs (artist %d/%d, state %d)",
          tw[ai].texts, tw[ai].flips, tw[si].flips);
    CHECK(tw[ri].flips == 0, "advance: the ring (a band round the whole glass) never hides and re-shows (%d)", tw[ri].flips);
    CHECK(tw[ci].flips == 0 && tw[tw_find(title_fade_l)].flips == 0, "advance: the full-circle layout never flips to the square look (cover %d)", tw[ci].flips);
    CHECK(tw[bi].flips == 0 && step_art[0] == 71, "advance: the backdrop never leaves the glass between the two songs' art (%d)", tw[bi].flips);
    CHECK(tw[tw_find(pause_button)].flips == 0 && tw[tw_find(next_button)].flips == 0, "advance: the transport row never flickers");
    CHECK(marquee_restarts == 1, "advance: the title marquee restarts only for the new title (%d)", marquee_restarts);
    CHECK(full_steps == 1, "advance: one whole-glass repaint, old art to new (%d)", full_steps);
    CHECK(step_px[0] * 10 < glass_total && step_px[1] * 10 < glass_total && step_px[2] * 10 < glass_total,
          "advance: the end, the load and the naming each repaint under a tenth of the glass (%ld / %ld / %ld px)", step_px[0], step_px[1], step_px[2]);
    CHECK(step_px[4] <= 4000, "advance: the poll after repaints only the ring and time (%ld px)", step_px[4]);
    CHECK(home_np.calls == home_calls + 1 && !strcmp(home_np.title, q2.title), "advance: the stock Home card (behind SpotiDisc) is written once, with the new song (%d)", home_np.calls - home_calls);

    /* square cover: only the 148 px cover box and the words change */
    album_art = ART_SQUARE; render(); qpoll(&two, &q2, false); for(int k = 0; k < 30 && art_job.active; k++) { answer(SPOTIFY_ART_DONE, art_job.side, art_pattern(art_job.side)); render(); }
    cat_state ending2 = two; ending2.busy = true; ending2.load_queued = true; snprintf(ending2.playback.phase, sizeof ending2.playback.phase, "ended"); ending2.playback.sink_running = false;
    cat_queue q2p = q2; q2p.pending = true;
    cat_state loading3 = ending2; loading3.load_queued = false; playback(&loading3, "loading", 73, false); loading3.playback.load_pending = true;
    cat_state three = idle; playback(&three, "playing", 73, true); with_art(&three, 9, 0x900, -1, 73, 0x973);
    three.playback.has_position = three.playback.has_duration = true; three.playback.duration_ms = 200000;
    cat_queue q3 = qview("album", 73, "Third", true, true, false, true);
    qpoll(&two, &q2, false); tw_take(false); full_steps = 0; steps = 0;
    advance_step("square 1 ends", &ending2, &q2p, false);
    advance_step("square 2 loads", &loading3, &q2p, false);
    advance_step("square 3 named", &three, &q3, false);
    scene("Y5-advance-named-square");
    advance_step("square 4 art lands", NULL, NULL, true);
    CHECK(full_steps == 0 && tree_count(panel) == objects, "advance (square): no whole-glass repaint (%d)", full_steps);
    CHECK(tw[tw_find(now_ring)].flips == 0 && tw[tw_find(now_artist)].flips == 0, "advance (square): the ring and artist line stay");
    long most = 0; for(int i = 0; i < 4; i++) if(step_px[i] > most) most = step_px[i];
    CHECK(most * 2 < glass_total, "advance (square): every step repaints under half the glass (worst %ld px)", most);

    /* the list under a playing song: a track load (busy) keeps the rows, their words and the scroll position */
    view = VIEW_LIST; root_kind = ROOT_LIKED; filtering = false; pending.load.owned = list_serial; render();
    qpoll(&three, &q3, false); lv_obj_update_layout(screen);
    lv_obj_scroll_to_y(list, 300, LV_ANIM_OFF); lv_obj_update_layout(screen); int32_t y0 = lv_obj_get_scroll_y(list);
    CHECK(shown(rows[6]) && y0 > 0, "list: rows shown and scrolled (%d)", (int)y0);
    tw_count = 0; for(unsigned i = 0; i < 8; i++) tw_watch(titles[i]); tw_watch(rows[6]); tw_take(false);
    cat_state ending3 = three; ending3.busy = true; ending3.load_queued = true; snprintf(ending3.playback.phase, sizeof ending3.playback.phase, "ended"); ending3.playback.sink_running = false;
    cat_queue q3p = q3; q3p.pending = true;
    cat_state loading4 = ending3; loading4.load_queued = false; playback(&loading4, "loading", 74, false); loading4.playback.load_pending = true;
    cat_state four = three; playback(&four, "playing", 74, true); with_art(&four, 9, 0x900, -1, 74, 0x974); four.playback.has_duration = true; four.playback.duration_ms = 100000;
    cat_queue q4 = qview("album", 74, "Fourth", true, true, false, true);
    full_steps = 0; steps = 0;
    advance_step("list 1 ends (busy)", &ending3, &q3p, false);
    scene("Y6-list-during-load");
    advance_step("list 2 loads", &loading4, &q3p, false);
    advance_step("list 3 named", &four, &q4, false);
    int changed = 0; for(int i = 0; i < tw_count; i++) changed += tw[i].texts + tw[i].flips;
    CHECK(changed == 0 && lv_obj_get_scroll_y(list) == y0 && page_visible && rendered, "list: a track load keeps every row, its words and the scroll (%d changes, y %d -> %d)",
          changed, (int)y0, (int)lv_obj_get_scroll_y(list));
    most = 0; for(int i = 0; i < 3; i++) if(step_px[i] > most) most = step_px[i];
    CHECK(most * 4 < glass_total && full_steps == 0, "list: a track change repaints under a quarter of the glass (worst %ld px)", most);
    CHECK(!lv_obj_has_state(rows[6], LV_STATE_DISABLED), "list: rows are tappable again once the new song plays");

    /* the stock Home (SpotiDisc hidden): one card change per song, never "Spotify" / "Loading track..." / a play glyph in between */
    view = VIEW_HOME; render(); spotify_catalog_visibility(false);
    cat_state ending4 = four; ending4.busy = true; ending4.load_queued = true; snprintf(ending4.playback.phase, sizeof ending4.playback.phase, "ended"); ending4.playback.sink_running = false;
    cat_queue q4p = q4; q4p.pending = true;
    cat_state loading5 = ending4; loading5.load_queued = false; playback(&loading5, "loading", 75, false); loading5.playback.load_pending = true;
    cat_state five = four; playback(&five, "playing", 75, true); five.playback.duration_ms = 90000;
    cat_queue q5 = qview("album", 75, "Fifth", true, true, false, true);
    qpoll(&four, &q4, true);
    int calls = home_np.calls, qs = qs_refreshes; bool generic = false, paused_glyph = false;
    const cat_state *seq[] = { &ending4, &loading5, &loading5, &five }; const cat_queue *qs_seq[] = { &q4p, &q4p, &q4p, &q5 };
    for(int i = 0; i < 4; i++) {
        qpoll(seq[i], qs_seq[i], true);
        generic |= !strcmp(home_np.title, "Spotify") || !strcmp(home_np.artist, "Loading track...") || !strcmp(home_np.artist, "Track ended");
        paused_glyph |= !home_np.playing;
    }
    CHECK(home_np.calls - calls == 1 && !strcmp(home_np.title, "Fifth") && !generic && !paused_glyph && qs_refreshes - qs <= 1,
          "stock Home: one card update per song, no generic words or play glyph between songs (%d updates)", home_np.calls - calls);
    spotify_catalog_visibility(true); qpoll(&five, &q5, false); render();

    /* a failure while SpotiDisc is hidden: no popup over Home; said inline once SpotiDisc is back, then gone */
    view = VIEW_PLAYING; render(); spotify_catalog_visibility(false);
    int t0 = toasts; int before = sent_count;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == 1 && sent[before] == CAT_PAUSE, "hidden failure: Home's pause goes to native");
    respond(1, false, false, "operation_limit", &five);
    /* Home's own tap is answered on Home (its -1, the card showing native's state): nothing pops up, nothing is kept */
    CHECK(toasts == t0 && !notice[0], "hidden failure: a refused Home pause is no popup over Home and waits for nothing (%s)", notice);
    if(cat_busy(&client)) { fake_queue = q5; respond(1, true, false, NULL, NULL); }
    q5.skipped = 1; qpoll(&five, &q5, true);
    CHECK(toasts == t0 && !strcmp(notice, "Skipped an unavailable song"), "hidden: a skipped song is not a popup over Home; its words wait");
    spotify_catalog_visibility(true); qpoll(&five, &q5, false); render();
    CHECK(shown(now_state) && !strcmp(text(now_state), "Skipped an unavailable song") && lv_color_eq(lv_obj_get_style_text_color(now_state, 0), sp(SP_TEXT2)),
          "hidden failure: said inline on Now Playing's state line, in secondary grey (%s)", text(now_state));
    scene("Y7-notice-now-playing");
    fake_now += NOTICE_SHOW_MS + 100; tick(NULL); render();
    CHECK(!notice[0] && !shown(now_state), "hidden failure: the inline words go after %u s", NOTICE_SHOW_MS / 1000);
    {   /* the list never shows it (a note would push every row under the finger); SpotiDisc Home's card does */
        view = VIEW_LIST; render(); lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF); lv_obj_update_layout(screen); int32_t row_y = lv_obj_get_y(rows[0]);
        spotify_catalog_visibility(false); sp_say("Couldn't pause. Try again"); spotify_catalog_visibility(true); qpoll(&five, &q5, false);
        lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF); render(); lv_obj_update_layout(screen);
        CHECK(notice[0] && !notice_until && !(shown(note_label) && !strcmp(text(note_label), "Couldn't pause. Try again")) && lv_obj_get_y(rows[0]) == row_y,
              "hidden failure: the list inserts nothing (rows stay put); the words wait for Now Playing or Home");
        scene("Y8-notice-list-waits");
        notice_forget(); view = VIEW_HOME; render();
        spotify_catalog_visibility(false); sp_say("Couldn't pause. Try again"); spotify_catalog_visibility(true); qpoll(&five, &q5, false); render();
        CHECK(shown(card_artist) && !strcmp(text(card_artist), "Couldn't pause. Try again") && lv_color_eq(lv_obj_get_style_text_color(card_artist, 0), sp(SP_TEXT2)),
              "hidden failure: said inline on SpotiDisc Home's card, in secondary grey");
        CHECK(lv_label_get_long_mode(card_artist) == (lv_text_get_width("Couldn't pause. Try again", 25, lv_obj_get_style_text_font(card_artist, 0), 0) > lv_obj_get_width(card_artist)
              ? LV_LABEL_LONG_SCROLL_CIRCULAR : LV_LABEL_LONG_DOT), "hidden failure: words too wide for the card scroll instead of losing their end");
        scene("Y9-notice-home");
        notice_forget();
        spotify_catalog_visibility(false); sp_say("Old news"); fake_now += NOTICE_KEEP_MS + 1000; spotify_catalog_visibility(true); qpoll(&five, &q5, false); render();
        CHECK(!notice[0] && strcmp(text(card_artist), "Old news"), "hidden failure: a notice older than a minute is dropped");
        view = VIEW_PLAYING; render(); view = VIEW_HOME; render(); fake_now += NOTICE_SHOW_MS + 100; tick(NULL); render();
        CHECK(lv_label_get_long_mode(card_artist) == LV_LABEL_LONG_DOT, "hidden failure: the card line stops scrolling with its notice");
    }
    /* on the glass a failure stays Spotify's own toast */
    t0 = toasts; sp_say("Couldn't pause. Try again"); CHECK(toasts == t0 + 1 && !notice[0], "visible: a failure is Spotify's own toast");
    album_art = ART_SQUARE; view = VIEW_HOME; render();
    fake_queue_cap = fake_v8 = fake_art = false; fake_page = 0; lv_anim_delete_all();
}
/* ---------------- between two songs: each way a song changes, and what the notices may (not) do ----------------
 * PHYSICALLY CIRCULAR 360x360 GLASS. The user's own next/previous, a Select from the list, native's quiet advance and its
 * 2.5 s word, a reconnect under a held name, the armed gap's Stop, the full-circle art bound, and the notice's limits:
 * dropped by a new native, a sign-out and an accepted action, never over native's live words, never twice. */
static cat_state tc_song(const cat_state *idle, uint64_t generation, bool art) {
    cat_state s = *idle; playback(&s, "playing", generation, true);
    if(art) with_art(&s, 9, 0x900, -1, generation, 0x900 + (unsigned)generation);
    s.playback.has_position = s.playback.has_duration = true; s.playback.position_ms = 1000; s.playback.duration_ms = 200000;
    return s;
}
static cat_state tc_loading(const cat_state *from, uint64_t generation) {
    cat_state s = *from; playback(&s, "loading", generation, false); s.playback.load_pending = true;
    s.playback.has_duration = false; s.playback.position_ms = 0; return s;
}
static void tc_art(void) { for(int k = 0; k < 30 && art_job.active; k++) { answer(SPOTIFY_ART_DONE, art_job.side, art_pattern(art_job.side)); render(); } }
static void between_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME; album_art = ART_CIRCLE; notice_forget();
    fake_queue_cap = true; fake_v8 = true; fake_page = 20; fake_art = true;
    fake_now += poll_gap(600); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, NULL);
    cat_state idle = base_state(); with_tracks(&idle, 20, 0, true, NULL); with_art(&idle, 9, 0x900, -1, 0, 0);
    respond(1, true, false, NULL, &idle); fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL);
    char title[64];

    /* the full-circle bound: the next song's art never lands. Its name waits ART_HOLD_MS with the last song's art, then
     * shows over a black glass: never the last song's art under the new name */
    cat_state s81 = tc_song(&idle, 81, true); cat_queue q81 = qview("album", 81, "Eighty One", true, true, false, true);
    q81.has_saved = true; q81.saved = true;   /* song 81's heart is on the glass while 82's art decodes */
    qpoll(&s81, &q81, false); view = VIEW_PLAYING; playing_return = VIEW_HOME; render(); tc_art(); qpoll(&s81, &q81, false);
    CHECK(backdrop_generation() == 81, "bound: song 81 over its own full-circle art");
    cat_queue q81p = q81; q81p.pending = true; cat_state l82 = tc_loading(&s81, 82); cat_state s82 = tc_song(&idle, 82, true);
    cat_queue q82 = qview("album", 82, "Eighty Two", true, true, false, true);
    cat_queue q82s = q82; q82s.has_saved = true;   /* 82 not liked: a heart tap now would like 82 under 81's name */
    qpoll(&l82, &q81p, false); qpoll(&s82, &q82s, false);
    CHECK(art_wait && !strcmp(text(now_title), "Eighty One") && backdrop_generation() == 81, "bound: named, art decoding: the last name stays with its art");
    /* the glass still shows 81: its heart, shuffle, repeat and lyrics act on nothing of 82's; each says to wait */
    {
        lv_obj_t *fenced[] = { like_button, shuffle_button, repeat_button, lyrics_button };
        const char *names[] = { "heart", "shuffle", "repeat", "lyrics" };
        for(unsigned k = 0; k < 4; k++) {
            int b = sent_count, t = toasts;
            click(fenced[k]);
            CHECK(sent_count == b && toasts == t + 1 && !strcmp(last_toast, "Wait for the track to start") && view == VIEW_PLAYING && !gate_busy(&pending.setting),
                  "bound: a %s tap under the last song's name sends nothing and says to wait (%s)", names[k], last_toast);
        }
        CHECK(!strcmp(text(like_glyph), "\xEF\x80\x84") && art_wait, "bound: the heart still shows the last song's, untouched");
    }
    fake_now += ART_HOLD_MS; qpoll(&s82, &q82, false);
    CHECK(!art_wait && !strcmp(text(now_title), "Eighty Two") && backdrop_generation() != 81 && !shown(now_cover),
          "bound: after %u ms the new name shows, the old art is gone and the layout stays (art %llu)", ART_HOLD_MS, (unsigned long long)backdrop_generation());
    scene("Y10-art-bound-black");
    tc_art(); qpoll(&s82, &q82, false);
    CHECK(backdrop_generation() == 82, "bound: the late art lands under its own name");

    /* the user's Next: "Skipping..." under the held name, the buttons keep their look; a tap native cannot take yet says
     * to wait, with no re-layout */
    album_art = ART_SQUARE; render();
    int before = sent_count; click(next_button);
    CHECK(sent[before] == CAT_QUEUE_NEXT && pending.step.command == CAT_QUEUE_NEXT, "next: one queue_next sent");
    fake_queue = q82; fake_queue.pending = true; respond(1, true, true, NULL, &s82);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) respond(1, true, false, NULL, NULL);
    cat_queue q82p = q82; q82p.pending = true; cat_state l83 = tc_loading(&s82, 83);
    qpoll(&l83, &q82p, false);
    CHECK(holding && !strcmp(text(now_title), "Eighty Two") && shown(now_state) && !strcmp(text(now_state), "Skipping..."), "next: the held name, Skipping... (%s)", text(now_state));
    /* next dimmed at the tap itself (the user's step is under way) and stays so; pause keeps its look */
    CHECK(shown(pause_button) && !lv_obj_has_state(pause_button, LV_STATE_DISABLED) && lv_obj_has_state(next_button, LV_STATE_DISABLED), "next: the controls keep their look between songs");
    scene("Y11-next-held");
    int t0 = toasts; unsigned renders = render_calls; before = sent_count;
    click(pause_button);
    CHECK(sent_count == before && toasts == t0 + 1 && !strcmp(last_toast, "Wait for the track to start") && render_calls == renders,
          "next: a pause native cannot take yet says to wait, sends nothing, re-lays out nothing (%s)", last_toast);
    cat_state s83 = tc_song(&idle, 83, false); cat_queue q83 = qview("album", 83, "Eighty Three", true, true, false, true);
    qpoll(&s83, &q83, false);
    CHECK(!holding && !strcmp(text(now_title), "Eighty Three") && !shown(now_state) && !gate_busy(&pending.step), "next: the new song named, its state line plain");
    CHECK(can_control(CAT_PAUSE) && !lv_obj_has_state(pause_button, LV_STATE_DISABLED) && !lv_obj_has_state(next_button, LV_STATE_DISABLED), "next: once it plays, its controls are live again");

    /* the user's Previous: "Going back..." */
    before = sent_count; click(prev_button);
    CHECK(sent[before] == CAT_QUEUE_PREVIOUS, "previous: one queue_previous sent");
    fake_queue = q83; fake_queue.pending = true; respond(1, true, true, NULL, &s83);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) respond(1, true, false, NULL, NULL);
    cat_queue q83p = q83; q83p.pending = true; cat_state l84 = tc_loading(&s83, 84); qpoll(&l84, &q83p, false);
    CHECK(holding && !strcmp(text(now_title), "Eighty Three") && !strcmp(text(now_state), "Going back..."), "previous: the held name, Going back... (%s)", text(now_state));
    cat_state s84 = tc_song(&idle, 84, false); cat_queue q84 = qview("album", 84, "Eighty Four", true, true, false, true);
    qpoll(&s84, &q84, false);
    CHECK(!strcmp(text(now_title), "Eighty Four") && !shown(now_state), "previous: the earlier song named");

    /* native's own advance: quiet for HOLD_QUIET_MS, then "Loading track..." */
    cat_queue q84p = q84; q84p.pending = true; cat_state l85 = tc_loading(&s84, 85);
    qpoll(&l85, &q84p, false);
    CHECK(advance_since && holding && !shown(now_state) && shown(now_artist), "advance: quiet under the held name at first");
    CHECK(!lv_obj_has_state(next_button, LV_STATE_DISABLED), "advance: next keeps its look");
    t0 = toasts; renders = render_calls; before = sent_count; click(next_button);
    CHECK(sent_count == before && toasts == t0 + 1 && !strcmp(last_toast, "Wait for the track to start") && render_calls == renders, "advance: a next native cannot take yet says to wait");
    /* no queue view names the next song yet: shuffle and repeat keep their look and say to wait, never refuse silently */
    CHECK(!queue_now() && np_between && shown(shuffle_button) && shown(repeat_button), "advance: between songs with no queue view");
    for(unsigned k = 0; k < 2; k++) {
        int b = sent_count, t = toasts; click(k ? repeat_button : shuffle_button);
        CHECK(sent_count == b && toasts == t + 1 && !strcmp(last_toast, "Wait for the track to start") && !gate_busy(&pending.setting),
              "advance: a %s tap with no queue view sends nothing and says to wait", k ? "repeat" : "shuffle");
    }
    fake_now += HOLD_QUIET_MS; qpoll(&l85, &q84p, false);
    CHECK(shown(now_state) && !strcmp(text(now_state), "Loading track...") && !strcmp(text(now_title), "Eighty Four"), "advance: after %u ms it says Loading track... (%s)", HOLD_QUIET_MS, text(now_state));

    /* a reconnect under the held name: Now Playing keeps the title; both Home cards say what native says, with its glyph */
    cat_state rec = l85; rec.reconnecting = true; playback(&rec, "paused", 85, false); rec.playback.load_pending = false;
    qpoll(&rec, &q84, false);
    CHECK(np_hold && !holding && !np_between && !strcmp(text(now_title), "Eighty Four") && shown(now_state), "reconnect: Now Playing keeps the name, says why (%s)", text(now_state));
    snprintf(title, sizeof title, "%s", playback_text());
    view = VIEW_HOME; render();
    /* the held name, as on Now Playing; the line under it is the live reconnect (never the old song's artist) */
    CHECK(!strcmp(text(card_artist), title) && !strcmp(text(card_title), "Eighty Four") && strcmp(text(card_title), "Playing on DISC"),
          "reconnect: SpotiDisc Home's card keeps the held name and shows the recovery (%s / %s)", text(card_title), text(card_artist));
    CHECK(!strcmp(home_np.title, "Eighty Four") && strcmp(home_np.artist, "Queue Band"), "reconnect: the stock Home card keeps the held name, not the old artist (%s / %s)", home_np.title, home_np.artist);
    CHECK(!home_np.playing, "reconnect: the stock Home card's glyph is native's (paused), not the held one");
    scene("Y12-reconnect-home");
    view = VIEW_PLAYING; render();

    /* the armed gap (progression armed, nothing playing, nothing pending): the centre button is Stop, live */
    cat_state s86 = tc_song(&idle, 86, false); cat_queue q86 = qview("album", 86, "Eighty Six", true, true, false, true);
    qpoll(&s86, &q86, false);
    cat_state gap = s86; playback(&gap, "stopped", 86, false); qpoll(&gap, &q86, false);
    CHECK(!np_between && shown(stop_button) && !lv_obj_has_state(stop_button, LV_STATE_DISABLED) && !shown(pause_button), "armed gap: Stop shows, enabled");
    before = sent_count; click(stop_button);
    CHECK(sent[before] == CAT_STOP, "armed gap: Stop disarms it");
    respond(1, true, true, NULL, &gap); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q86; respond(1, true, false, NULL, NULL); }
    qpoll(&s86, &q86, false);

    /* a Select from the list: the rows stay; a tap while it loads says to wait */
    cat_state stop86 = s86; playback(&stop86, "stopped", 86, false); cat_queue qn = qview("none", 0, NULL, false, false, false, false);
    view = VIEW_LIST; root_kind = ROOT_LIKED; filtering = false; pending.load.owned = list_serial; render(); qpoll(&stop86, &qn, false);
    before = sent_count; click(rows[2]);
    CHECK(sent[before] == CAT_SELECT && now_known && view == VIEW_PLAYING, "select: one Select, Now Playing opens");
    cat_state l87 = tc_loading(&stop86, 87); l87.load_queued = true; l87.busy = true;
    respond(1, true, true, NULL, &l87); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = qn; respond(1, true, false, NULL, NULL); }
    qpoll(&l87, &qn, false);
    CHECK(!strcmp(text(now_title), idle.tracks[2].title) && shown(now_state) && !strcmp(text(now_state), "Loading track..."), "select: the picked name, Loading track... (%s)", text(now_state));
    view = VIEW_LIST; render();
    CHECK(page_visible && shown(rows[5]) && !lv_obj_has_state(rows[5], LV_STATE_DISABLED), "select: the list keeps its rows while the track loads");
    t0 = toasts; before = sent_count; click(rows[5]);
    CHECK(sent_count == before && toasts == t0 + 1 && !strcmp(last_toast, "Wait for the track to start"), "select: a row tap while loading says to wait");
    cat_state s87 = tc_song(&idle, 87, false); cat_queue q87 = qview("album", 87, idle.tracks[2].title, true, true, false, true);
    qpoll(&s87, &q87, false); qpoll(&s87, &q87, false);

    /* notices: a new native, a sign-out and an accepted action drop one; native's live words win over it */
    view = VIEW_PLAYING; render();
    spotify_catalog_visibility(false); sp_say("Couldn't save the setting"); CHECK(notice[0], "notice: kept while hidden");
    snprintf(fake_instance, sizeof fake_instance, "aaaabbbbccccddddaaaabbbbccccdddd");
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    CHECK(!notice[0], "notice: a new native instance drops it");
    hstatus(&s87); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q87; respond(1, true, false, NULL, NULL); }
    sp_say("Couldn't save the setting");
    cat_state out = s87; out.grant_present = false; playback(&out, "idle", 87, false); snprintf(out.phase, sizeof out.phase, "signed_out"); out.count = 0;
    hstatus(&out); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = qview("none", 0, NULL, false, false, false, false); respond(1, true, false, NULL, NULL); }
    CHECK(!notice[0], "notice: signed out (the sign-in gone) drops it");
    hstatus(&s87); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q87; respond(1, true, false, NULL, NULL); }
    sp_say("Couldn't save the setting");
    before = sent_count;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == 1 && sent[before] == CAT_PAUSE, "notice: Home's pause goes to native");
    cat_state p87 = s87; playback(&p87, "paused", 87, false); p87.playback.has_position = p87.playback.has_duration = true;
    respond(1, true, true, NULL, &p87);
    CHECK(!notice[0], "notice: an accepted action is the news now; the older failure is dropped");
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q87; respond(1, true, false, NULL, NULL); }
    CHECK(!gate_busy(&pending.control), "notice: the pause settled");
    sp_say("Couldn't save the setting");
    cat_queue q87p = q87; q87p.pending = true; cat_state l88 = tc_loading(&s87, 88);
    spotify_catalog_visibility(true); view = VIEW_PLAYING; qpoll(&l88, &q87p, false); fake_now += HOLD_QUIET_MS; qpoll(&l88, &q87p, false);
    CHECK(!strcmp(text(now_state), "Loading track...") && notice[0] && !notice_until, "notice: native's live words win; the notice waits, its time not started (%s)", text(now_state));
    cat_state s88 = tc_song(&idle, 88, false); cat_queue q88 = qview("album", 88, "Eighty Eight", true, true, false, true);
    qpoll(&s88, &q88, false);
    CHECK(!strcmp(text(now_state), "Couldn't save the setting") && lv_color_eq(lv_obj_get_style_text_color(now_state, 0), sp(SP_TEXT2)), "notice: then said, in grey, once the line is plain");
    fake_now += NOTICE_SHOW_MS + 100; tick(NULL); render();
    CHECK(!notice[0] && !shown(now_state), "notice: gone after its time");

    /* the hand-off's Stop refused: the local tap is answered once, on its own screen; nothing waits for SpotiDisc */
    spotify_catalog_visibility(false); hstatus(&s88); if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q88; respond(1, true, false, NULL, NULL); }
    lh_intent intent = { .kind = LH_LIST, .list_type = 1, .pos = 1 };
    before = sent_count; CHECK(lh_gate(&intent) == 0 && lh_pending() && sent[before] == CAT_STOP, "hand-off: one Stop for the local play");
    t0 = toasts; respond(1, false, false, "playback_busy", &s88);
    CHECK(!lh_pending() && toasts == t0 + 1 && !strcmp(last_toast, LOCAL_RETRY) && !notice[0], "hand-off: a refused Stop says %s once, nothing kept (%d toasts)", LOCAL_RETRY, toasts - t0);
    if(cat_busy(&client) && client.command == CAT_QUEUE_STATUS) { fake_queue = q88; respond(1, true, false, NULL, NULL); }
    before = sent_count; CHECK(lh_gate(&intent) == 0 && sent[before] == CAT_STOP, "hand-off: again");
    t0 = toasts; fake_now += poll_gap(1100); respond(-1, false, false, "request_timeout", NULL);
    CHECK(!lh_pending() && toasts == t0 + 1 && !strcmp(last_toast, LOCAL_RETRY) && !notice[0], "hand-off: an unanswered Stop says it once too (%d toasts)", toasts - t0);

    snprintf(fake_instance, sizeof fake_instance, "0123456789abcdef0123456789abcdef");
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_restarted", NULL); fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL);
    spotify_catalog_visibility(true); qpoll(&idle, &q88, false); album_art = ART_SQUARE; view = VIEW_HOME; render(); notice_forget();
    fake_queue_cap = fake_v8 = fake_art = false; fake_page = 0; lv_anim_delete_all();
}
/* ---- #7: Try again finds the song, never a row number; every other failure leads somewhere ---- */
static cat_state failed_pick(unsigned row) {   /* row of Liked's first window selected, then its playback failed */
    open_liked(); click(rows[row]);
    cat_state queued = liked; queued.load_queued = true; respond(1, true, true, NULL, &queued);
    cat_state f = liked; playback(&f, "failed", 30, false); f.playback.failed = true; snprintf(f.playback.failure, sizeof f.playback.failure, "network");
    view = VIEW_PLAYING; playing_return = VIEW_LIST; status(&f);
    CHECK(now_known && shown(now_retry), "#7: a failed pick offers Try again");
    return f;
}
/* a window native commits while that failure stands */
static cat_state failed_window(const cat_state *f, uint32_t offset) {
    cat_state w = *f; with_tracks(&w, 5, offset, true, NULL); return w;
}
static void retry_flows(void) {
    hidden_reset(); spotify_catalog_visibility(true); sheet = SHEET_NONE; view = VIEW_HOME; stock_screen = -1; local_playing = false; source_ok = true;
    fake_queue_cap = fake_v8 = fake_art = false; fake_page = 0;
    cat_state in = liked; repin(&in);
    /* the list was reloaded and the song moved: its own row is selected, on the new generation */
    cat_state f = failed_pick(2), w = failed_window(&f, 0);
    cat_track moved = w.tracks[2]; w.tracks[2] = w.tracks[4]; w.tracks[4] = moved; status(&w);
    CHECK(shown(now_retry) && retry_index() == 4, "#7: the song is found where it is now (%d)", retry_index());
    int before = sent_count; click(now_retry);
    CHECK(sent[before] == CAT_SELECT && sent_index[before] == 4 && sent_generation[before] == w.generation, "#7: Try again selects that song's row, not the old number");
    respond(1, true, true, NULL, &w); status(&in);
    /* local music plays: Try again pauses it first and still selects from Now Playing */
    f = failed_pick(1); local_playing = true; before = sent_count; int pauses = local_pauses; click(now_retry);
    CHECK(local_pauses == pauses + 1 && count_sent(CAT_SELECT, before) == 0, "#7: local music is paused first");
    fake_now += 100; tick(NULL); local_playing = false; fake_now += 100; tick(NULL);
    CHECK(count_sent(CAT_SELECT, before) == 1 && sent_index[sent_count - 1] == 1, "#7: then the song is selected");
    respond(1, true, true, NULL, &f); status(&in);
    /* another window is loaded: Liked is reopened and the song selected by name once it is there */
    f = failed_pick(3); w = failed_window(&f, 40); status(&w);
    CHECK(shown(now_retry) && retry_index() < 0 && can_retry_reopen(), "#7: not in this window, still Try again");
    before = sent_count; click(now_retry);
    CHECK(view == VIEW_LIST && sent[before] == CAT_SAVED_TRACKS && sent_offset[before] == 0 && count_sent(CAT_SELECT, before) == 0, "#7: Liked reopens first");
    cat_state loading = w; loading.busy = true; snprintf(loading.phase, sizeof loading.phase, "library_loading");
    cat_state back = failed_window(&w, 0); back.tracks[0] = back.tracks[3]; back.tracks[3] = w.tracks[1];
    respond(1, true, true, NULL, &loading); CHECK(retry_find.active && count_sent(CAT_SELECT, before) == 0, "#7: nothing is selected while it loads");
    fake_now += poll_gap(600); tick(NULL); respond(1, true, false, NULL, &back);
    CHECK(count_sent(CAT_SELECT, before) == 1 && sent_index[sent_count - 1] == 0 && sent_generation[sent_count - 1] == back.generation && view == VIEW_PLAYING, "#7: then the song itself, once (%d)", count_sent(CAT_SELECT, before));
    respond(1, true, true, NULL, &back); status(&in);
    /* it is not in the list any more: said, nothing selected, the list stays */
    f = failed_pick(3); w = failed_window(&f, 40); status(&w); before = sent_count; click(now_retry);
    back = failed_window(&w, 60); back.offset = 0; respond(1, true, true, NULL, &back); status(&back);
    CHECK(count_sent(CAT_SELECT, before) == 0 && view == VIEW_LIST && !retry_find.active && !strcmp(last_toast, "Couldn't find that song.\nPick another"), "#7: not found: said, no other song plays (%s)", last_toast);
    scene("L13-retry-not-found"); status(&back); CHECK(count_sent(CAT_SELECT, before) == 0, "#7: and nothing starts later");
    status(&in);
    /* leaving, or a failed load, ends it */
    f = failed_pick(3); w = failed_window(&f, 40); status(&w); before = sent_count; click(now_retry); spotify_catalog_back();
    back = failed_window(&w, 0); respond(1, true, true, NULL, &back); status(&back); status(&back);
    CHECK(view == VIEW_HOME && count_sent(CAT_SELECT, before) == 0 && !retry_find.active, "#7: Back while it loads: nothing plays by itself");
    status(&in);
    f = failed_pick(3); w = failed_window(&f, 40); status(&w); before = sent_count; click(now_retry);
    respond(1, false, false, "library_unavailable", &w); for(int i = 0; i < 4; i++) status(&w);
    cat_state late = failed_window(&w, 0); fake_now += 16000; status(&late); status(&late);
    CHECK(count_sent(CAT_SELECT, before) == 0 && !retry_find.active, "#7: a load that fails: nothing is selected later");
    status(&in);
    /* another list, or matches of a search: no request could find it again, so the way back, named for where it leads */
    f = failed_pick(3); w = failed_window(&f, 40); last_pick.root = ROOT_SEARCH; status(&w); scene("N11-failed-back-to-list");
    CHECK(!shown(now_retry) && shown(now_back) && !strcmp(text(lv_obj_get_child(now_back, 0)), "Back to list") && label_fits(lv_obj_get_child(now_back, 0)), "#7: from another list: Back to list");
    playing_return = VIEW_HOME; render(); scene("N12-failed-pick-a-song");
    CHECK(shown(now_back) && !strcmp(text(lv_obj_get_child(now_back, 0)), "Pick a song") && label_fits(lv_obj_get_child(now_back, 0)), "#7: opened from Home: Pick a song");
    before = sent_count; click(now_back); CHECK(view == VIEW_HOME && count_sent(CAT_SELECT, before) == 0, "#7: which goes Home");
    last_pick.root = ROOT_LIKED; last_pick.filtered = true; view = VIEW_PLAYING; render(); CHECK(!shown(now_retry), "#7: nor a song picked from a filtered list");
    last_pick.filtered = false; status(&in);
    /* the stock Home's key on a failed song opens the screen that says why; with the panel off it changes nothing */
    f = failed_pick(1); spotify_catalog_visibility(false); hstatus(&f); view = VIEW_LIST;
    CHECK(spotify_home_source(), "#7: the failed song is still Home's");
    int opened = screens_shown; before = sent_count;
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == -1 && screens_shown == opened + 1 && last_screen == SCR_SPOTIFY && view == VIEW_PLAYING && sent_count == before, "#7: Home's key opens Now Playing, sends nothing");
    screen_off = true; CHECK(spotify_transport(SPOTIFY_NEXT) == -1 && screens_shown == opened + 1, "#7: not with the panel off"); screen_off = false;
    spotify_catalog_visibility(true); respond(1, true, false, NULL, &in); status(&in); view = VIEW_HOME; render(); forget_now();
}
/* ---- #5: the stock Home card shows Spotify's cover ---- */
static bool home_shows(uint8_t b, uint8_t g, uint8_t r) {   /* a flat cover: every pixel */
    if(!home_art || home_art->header.w != 42 || home_art->header.h != 42 || home_art->header.cf != LV_COLOR_FORMAT_RGB888 || home_art->data_size != 42 * 42 * 3) return false;
    for(unsigned i = 0; i < 42 * 42; i++) if(home_art->data[i * 3] != b || home_art->data[i * 3 + 1] != g || home_art->data[i * 3 + 2] != r) return false;
    return true;
}
static cat_state art_song(uint64_t generation, unsigned id) { cat_state s = liked; playback(&s, "playing", generation, true); with_art(&s, 7, 0x100, -1, generation, id); return s; }
static void home_cover_flows(void) {
    hidden_reset(); art_forget(); fake_art = true; stock_screen = SCR_HOME; home_art = NULL; home_cover.shown = false;
    cat_state one = art_song(50, 0x900); fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "catalog_unavailable", NULL);
    fake_now += poll_gap(1100); tick(NULL); respond(1, true, false, NULL, NULL); if(cat_busy(&client)) respond(1, true, false, NULL, &one);
    CHECK(!visible && client.art_capable && spotify_home_source() && art_job.active && art_job.now && art_job.side == 148 && !home_art, "#5: Home on the glass asks for the song's square cover");
    int jobs = art_sent_count; answer(SPOTIFY_ART_DONE, 148, pixels(148, 0x20, 0x90, 0xd0));
    CHECK(home_shows(0x20, 0x90, 0xd0) && !art_job.active && art_sent_count == jobs, "#5: the card shows it, 42 px, and nothing else is fetched");
    int sets = home_art_sets, clears = home_art_clears; hstatus(&one); hstatus(&one);
    CHECK(home_art_sets == sets && home_art_clears == clears, "#5: a poll does not touch it");
    /* the song changes: the old cover comes down with the old name, the new one goes up */
    cat_state two = art_song(51, 0x901); hstatus(&two);
    CHECK(!home_art && art_job.active && art_job.playback_generation == 51, "#5: the next song never shows the last one's cover");
    uint8_t *half = pixels(148, 0, 0, 0); for(unsigned y = 0; y < 148; y++) for(unsigned x = 74; x < 148; x++) memset(half + (y * 148 + x) * 3, 0xFF, 3);
    answer(SPOTIFY_ART_DONE, 148, half);
    CHECK(home_art && home_art->data[(21 * 42 + 20) * 3] == 0 && home_art->data[(21 * 42 + 21) * 3] == 0xFF && home_art->data[41 * 3] == 0xFF && home_art->data[(41 * 42) * 3] == 0, "#5: averaged down in place, not shifted or skewed");
    /* it outlives the cache's own pixels, a missed poll and a reconnect */
    for(unsigned k = 0; k < ART_SLOTS; k++) if(art_cache[k].used) art_free(&art_cache[k]);
    fake_now += poll_gap(1100); tick(NULL); respond(-1, false, false, "request_timeout", NULL);
    CHECK(home_art && home_art->data[41 * 3] == 0xFF, "#5: kept through a missed poll, from its own pixels");
    hstatus(&two); if(art_job.active) answer(SPOTIFY_ART_DONE, 148, pixels(148, 1, 2, 3));
    cat_state rec = two; rec.reconnecting = true; rec.grant_present = false; memset(&rec.art, 0, sizeof rec.art); playback(&rec, "paused", 51, false);
    snprintf(held_title, sizeof held_title, "Fixture"); hstatus(&rec); CHECK(home_art != NULL, "#5: kept while native reconnects");
    held_title[0] = 0; hstatus(&two); if(art_job.active) answer(SPOTIFY_ART_DONE, 148, pixels(148, 1, 2, 3));
    /* a failed fetch: the note, asked once */
    cat_state three = art_song(52, 0x902); hstatus(&three); jobs = art_sent_count; answer(SPOTIFY_ART_FAILED, 148, NULL); hstatus(&three); hstatus(&three);
    CHECK(!home_art && !art_job.active && art_sent_count == jobs, "#5: a cover that fails leaves the note and is not asked again");
    /* nothing is fetched for a card nobody sees */
    cat_state four = art_song(53, 0x903); stock_screen = SCR_LIBRARY; jobs = art_sent_count; hstatus(&four);
    CHECK(art_sent_count == jobs && !art_job.active, "#5: another stock screen: no fetch");
    stock_screen = SCR_HOME; screen_off = true; hstatus(&four); CHECK(art_sent_count == jobs, "#5: panel off: no fetch"); screen_off = false;
    hstatus(&four); CHECK(art_sent_count == jobs + 1, "#5: Home on the lit glass: asked");
    answer(SPOTIFY_ART_DONE, 148, pixels(148, 9, 8, 7)); CHECK(home_shows(9, 8, 7), "#5: and shown");
    /* the song fails: its cover goes with it */
    cat_state bad = four; playback(&bad, "failed", 53, false); bad.playback.failed = true; hstatus(&bad);
    CHECK(!home_art, "#5: a failed song shows no cover");
    /* the source goes back to the stock player, which draws its own art; Spotify's returns fresh */
    hstatus(&four); if(art_job.active) answer(SPOTIFY_ART_DONE, 148, pixels(148, 9, 8, 7));
    cat_state over = liked; playback(&over, "stopped", 53, false); hstatus(&over); int resync = resyncs; spotify_note_local_play(); hstatus(&over);
    CHECK(!spotify_home_source() && resyncs == resync + 1 && !home_cover.shown, "#5: a local play hands the card back");
    sets = home_art_sets; cat_state five = art_song(54, 0x904); hstatus(&five); answer(SPOTIFY_ART_DONE, 148, pixels(148, 5, 6, 7));
    CHECK(home_art_sets == sets + 1 && home_shows(5, 6, 7), "#5: Spotify again: its cover again");
    stock_screen = -1; fake_art = false; hstatus(&over); art_forget();
    spotify_catalog_visibility(true); respond(1, true, false, NULL, &over); view = VIEW_HOME; render();
}
static void pass(void) {
    lv_obj_clean(screen); action_count = 0; sent_count = 0; toasts = 0;
    static uint8_t texel[4]; static lv_image_dsc_t texture = { .header = { .magic = LV_IMAGE_HEADER_MAGIC, .cf = LV_COLOR_FORMAT_XRGB8888, .w = 1, .h = 1, .stride = 4 }, .data_size = 4, .data = texel };
    lv_obj_set_style_bg_image_src(screen, &texture, 0);   /* screenmgr.c theme_screen_bg in a dot-grid theme */
    spotify_catalog_create(screen);
    sign_in_flows();
    home_flows();
    search_flows();
    keyboard_flows();
    liked_flows();
    playing_flows();
    switch_flows();
    failure_flows();
    query_ownership_flows();
    library_flows();
    reload_flows();
    art_flows();
    global_flows();
    queue_flows();
    v8_flows();
    v82_flows();
    filter_flows();
    settings_flows();

    /* points for ROOT's touch automation (screen coordinates, this font size) */
    char path[64]; snprintf(path, sizeof path, "points-%d.json", font_size_setting);
    output points = output_open(path), *f = &points;
    {
        bool first = true; output_print(f, "{");
        cat_state s = base_state(); with_tracks(&s, 5, 0, true, NULL); status(&s); view = VIEW_HOME; sheet = SHEET_NONE; render();
        point(f, "back", back_button, &first); point(f, "search", home_search, &first); point(f, "liked", home_liked, &first);
        point(f, "albums", home_albums, &first); point(f, "playlists", home_playlists, &first); point(f, "settings", home_settings, &first);
        click(home_settings); point(f, "settings_back", title_back, &first); point(f, "settings_art_square", art_square, &first);
        point(f, "settings_art_circle", art_circle, &first); point(f, "settings_account", settings_account, &first);
        click(settings_account); point(f, "account_signout", account_signout, &first); point(f, "account_close", account_close, &first);
        click(account_signout); point(f, "signout_cancel", confirm_cancel, &first); point(f, "signout_confirm", confirm_signout, &first);
        sheet = SHEET_NONE; render(); point(f, "settings_about", settings_about, &first);
        click(settings_about); point(f, "about_close", about_close, &first);
        sheet = SHEET_NONE; view = VIEW_HOME; render();
        keyboard_remember("fixture query"); click(home_search);
        point(f, "kb_close", kb_close, &first); point(f, "kb_recent0", kb_chips[0], &first);
        point(f, "kb_q", kb_keys[0], &first); point(f, "kb_p", kb_keys[9], &first); point(f, "kb_a", kb_keys[10], &first); point(f, "kb_l", kb_keys[18], &first);
        point(f, "kb_z", kb_keys[19], &first); point(f, "kb_m", kb_keys[25], &first); point(f, "kb_backspace", kb_backspace, &first);
        point(f, "kb_page", kb_page, &first); point(f, "kb_space", kb_space, &first); type("a"); point(f, "kb_search", kb_search, &first);
        keyboard_close(); render();
        click(home_liked); respond(1, true, true, NULL, &s); status(&s);
        for(unsigned i = 0; i < 3; i++) { char n[16]; snprintf(n, sizeof n, "row%u", i); point(f, n, rows[i], &first); }
        lv_obj_scroll_to_y(list, LV_COORD_MAX, LV_ANIM_OFF); point(f, "show_more_scrolled_end", next, &first); lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF);
        cat_state p1 = s; playback(&p1, "playing", 9, true); status(&p1); point(f, "pill", pill, &first);
        view = VIEW_PLAYING; render();
        point(f, "np_collapse", now_collapse, &first); point(f, "np_stop", stop_button, &first); point(f, "np_pause", pause_button, &first); point(f, "np_list", now_list, &first);
        view = VIEW_HOME; render(); point(f, "home_card", home_card, &first); point(f, "home_toggle", card_toggle, &first);
        output_print(f, "\n}\n"); output_close(f);
    }
    boot_recovery_flows();
    wifi_resume_flows();
    signin_error_flows();
    auth_recovery_flows();
    wake_flows();
    refusal_copy_flows();
    toast_flows();
    back_flows();
    error_ux_flows();
    diagnostic_flows();
    lv_anim_delete_all(); perf_flows();
    track_change_flows();
    between_flows();
    retry_flows();
    home_cover_flows();
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    lv_init(); lv_tick_set_cb(tick_ms);
    lv_display_t *d = lv_display_create(360, 360);
    static uint8_t buf[360 * 360 * 4] __attribute__((aligned(64)));   /* LV_DRAW_BUF_ALIGN: lv_display_set_buffers asserts it */
    lv_display_set_buffers(d, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_DIRECT);
    lv_display_set_flush_cb(d, flush);
    lv_display_add_event_cb(d, inv_area, LV_EVENT_INVALIDATE_AREA, NULL);
    screen = lv_screen_active();
    mkdir("frames", 0700);
    for(font_size_setting = 0; font_size_setting <= 2; font_size_setting++) pass();
    printf("scenes %d, checks %d, failures %d; worst touch (hit area) clearance %.1f px, worst text clearance %.1f px (radial), smallest target %d px, smallest key cell %d x 40 px\n",
           scenes, checks, failures, worst_touch, worst_text, smallest_target, smallest_key);
    printf(failures ? "FAIL\n" : "PASS\n");
    return failures ? 1 : 0;
}
