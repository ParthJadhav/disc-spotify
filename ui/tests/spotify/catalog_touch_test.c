/* SPDX-License-Identifier: GPL-3.0-or-later */
/* A finger on the real screen against the real client and a synthetic service. The shipping spotify_catalog.c runs
 * headless on the pinned LVGL, its shipping catalog_ipc.c talks to the native service's paging fixture, and only a
 * pointer drives it: Liked Songs, scroll, Show more, the third song of the second page. No command is sent from here.
 * PHYSICALLY CIRCULAR 360x360 GLASS, NOT SQUARE: every touch lands inside it.
 *   catalog_touch_test browse <instance>     (scripts/test-native.sh; the fixture's own instance id)
 * The socket is fixed, never the DISC's, and nothing is tapped until INFO named that instance. A command this path does
 * not need (Like, a control, a library request) stops the test before a byte of it is sent. Failures name the stage and
 * the client's own codes, never a title, query or id. */
#include "catalog_ipc.h"
#include <signal.h>
/* The real client, watched. A request builder may write its bytes at once, so what the screen may ask is checked before
 * the builder runs, and builders this path never needs are refused outright; cat_step is passed through and read. */
static void asking(cat_command command, uint32_t offset, unsigned index);
static int refused(void);
static int watched_step(cat_client *c, uint64_t now);
#define cat_begin(c, path, command, query, offset, generation, index, now) (asking(command, offset, index), cat_begin(c, path, command, query, offset, generation, index, now))
#define cat_begin_queue(c, path, command, instance, generation, now) (asking(command, 0, 0), cat_begin_queue(c, path, command, instance, generation, now))
#define cat_begin_playback(...) refused()
#define cat_begin_authorization(...) refused()
#define cat_begin_library(...) refused()
#define cat_begin_library_filter(...) refused()
#define cat_begin_search_categories(...) refused()
#define cat_begin_lyrics(...) refused()
#define cat_begin_seek(...) refused()
#define cat_begin_save(...) refused()
#define cat_begin_shuffle(...) refused()
#define cat_begin_repeat(...) refused()
#define cat_begin_recovery_retry(...) refused()
#define cat_step watched_step
#include "spotify_catalog.c"
#undef cat_step
#include "host_seams.h"

/* theme.c's Default faces at the default size, and no kit: theme_kit.c is linked for ui_on() and its real tap guard */
LV_FONT_DECLARE(font_icons_20); LV_FONT_DECLARE(font_icons_28);
const lv_font_t *theme_font(theme_font_role_t role) {
    switch(role) {
    case THEME_FONT_ICON_20: return &font_icons_20;
    case THEME_FONT_ICON_28: return &font_icons_28;
    case THEME_FONT_UI_12: return &lv_font_montserrat_12;
    case THEME_FONT_UI_14: case THEME_FONT_USER_14: return theme_font_base(14);
    case THEME_FONT_UI_18: case THEME_FONT_USER_18: return theme_font_base(18);
    case THEME_FONT_UI_20: case THEME_FONT_USER_20: return theme_font_base(20);
    case THEME_FONT_UI_24: return theme_font_base(24);
    case THEME_FONT_UI_28: return theme_font_base(28);
    default: return theme_font_base(16);
    }
}
const lv_font_t *theme_font_substitute(const lv_font_t *f) { (void)f; return NULL; }
const theme_kit_t *theme_kit_for_active(void) { return NULL; }
lv_obj_t *screen_get_root(int which) { (void)which; return NULL; }

#define FIXTURE_SOCKET "/private/catalog.sock"
#define PAGE 20u
#define PICK 2u            /* the third row of the second page: fixture track 22 */
#define STAGE_MS 6000u     /* each wait */
#define TOTAL_S 45u        /* the whole run, whatever hangs */
#define GLASS_R 172        /* 8 px inside the rim */

static const char *stage = "start", *expected_instance;
static bool instance_ok, pick_accepted;
static unsigned pages_asked, picks_asked;

static void stop(const char *why) {
    printf("catalog touch FAIL at %s: %s (command %d, busy %d, ok %d, error %.47s, phase %.24s, offset %u, count %u, view %d)\n", stage, why,
           (int)client.command, cat_busy(&client), client.ok, client.error[0] ? client.error : "none", client.state.phase[0] ? client.state.phase : "none",
           (unsigned)client.state.offset, client.state.count, (int)view);
    fflush(stdout); _exit(1);
}
static void need(bool ok, const char *what) { if(!ok) stop(what); }
static void timed_out(int unused) {   /* async-signal-safe: the stage only */
    (void)unused; static const char a[] = "catalog touch FAIL: hung at "; ssize_t n = write(1, a, sizeof a - 1);
    n = write(1, stage, strlen(stage)); n = write(1, "\n", 1); (void)n; _exit(1);
}

/* ---- the client, watched ---- */
static int refused(void) { stop("a command this test never asks for"); return -1; }
static void asking(cat_command command, uint32_t offset, unsigned index) {
    switch(command) {
    case CAT_INFO: case CAT_STATUS: case CAT_QUEUE_STATUS: break;   /* the screen's own polls */
    case CAT_SAVED_TRACKS: need(instance_ok && offset == PAGE * pages_asked++, "a page out of turn"); break;
    case CAT_SELECT: need(instance_ok && !picks_asked++ && index == PICK && client.state.offset == PAGE, "a selection other than the third song of page two"); break;
    default: refused();
    }
}
static int watched_step(cat_client *c, uint64_t now) {
    cat_command command = c->command;
    int result = cat_step(c, now);
    if(!result) return 0;
    need(result > 0 && c->ok, "an exchange failed or was refused");
    if(command == CAT_INFO) { need(!strcmp(c->native_instance, expected_instance), "INFO names another instance"); instance_ok = true; }
    if(command == CAT_SAVED_TRACKS) need(c->accepted, "a page was not accepted");
    if(command == CAT_SELECT) { need(c->accepted, "the selection was not accepted"); pick_accepted = true; }
    return result;
}

/* ---- the clock, the glass and the finger, as main.c runs them ---- */
uint64_t sp_now_ms(void) { struct timespec t; if(clock_gettime(CLOCK_MONOTONIC, &t)) return UINT64_MAX; return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000; }
static uint32_t lvgl_ms(void) { return (uint32_t)sp_now_ms(); }
static void flush(lv_display_t *d, const lv_area_t *a, uint8_t *px) { (void)a; (void)px; lv_display_flush_ready(d); }
static lv_obj_t *root; static lv_indev_t *pointer;
static lv_point_t finger_at; static bool finger_down; static unsigned finger_reads;
static void finger_read(lv_indev_t *in, lv_indev_data_t *data) { (void)in; data->point = finger_at; data->state = finger_down ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED; finger_reads++; }
static void loop(void) { lv_timer_handler(); usleep(1000); }   /* one pass of main.c's: LVGL reads the panel on its own timer */
static void finger(int32_t x, int32_t y, bool down) {   /* until LVGL has read this very sample */
    int32_t dx = x - 180, dy = y - 180; need(dx * dx + dy * dy <= GLASS_R * GLASS_R, "a touch off the round glass");
    finger_at = (lv_point_t){ x, y }; finger_down = down; uint64_t end = sp_now_ms() + STAGE_MS;
    for(unsigned from = finger_reads; finger_reads == from; loop()) need(sp_now_ms() < end, "LVGL stopped reading the finger");
}
static void await(const char *name, bool (*ready)(void)) {
    stage = name; for(uint64_t end = sp_now_ms() + STAGE_MS; !ready(); loop()) need(sp_now_ms() < end, "timed out");
    lv_obj_update_layout(root);
}
/* how much of o the scrolling list shows; its middle is what a finger aims for */
static bool aim(lv_obj_t *o, lv_point_t *at) {
    lv_area_t a; lv_obj_update_layout(root); if(!lv_obj_is_visible(o) || lv_obj_has_state(o, LV_STATE_DISABLED)) return false;
    lv_obj_get_coords(o, &a); if(!lv_obj_area_is_visible(o, &a)) return false;   /* clips a to its parents */
    *at = (lv_point_t){ (a.x1 + a.x2) / 2, (a.y1 + a.y2) / 2 };
    return lv_area_get_width(&a) >= 36 && lv_area_get_height(&a) >= 36 && lv_indev_search_obj(root, at) == o;
}
static void tap(const char *name, lv_obj_t *o) {
    stage = name; lv_point_t p; need(instance_ok && client.native_pinned && !strcmp(client.native_instance, expected_instance), "the fixture is not the one pinned");
    need(aim(o, &p), "its target is not on the glass"); finger(p.x, p.y, true); finger(p.x, p.y, true); finger(p.x, p.y, false);
}

/* ---- what each step waits for ---- */
static bool settled(void) { return valid && can_act() && !client.state.error[0]; }
static bool home_ready(void) { return settled() && view == VIEW_HOME && !strcmp(client.state.phase, "signed_in"); }
static bool page_ready(uint32_t offset) {
    const cat_state *s = &client.state;
    if(!settled() || strcmp(s->phase, "ready") || view != VIEW_LIST || root_kind != ROOT_LIKED || s->offset != offset || s->count != PAGE || !page_current()) return false;
    for(unsigned i = 0; i < PAGE; i++) if(lv_obj_has_flag(rows[i], LV_OBJ_FLAG_HIDDEN)) return false;
    return can_select();
}
static bool first_page(void) { return page_ready(0); }
static bool second_page(void) { return page_ready(PAGE); }
static bool accepted(void) { return pick_accepted; }
static void check_playing(void) {   /* the song is still loading: its title is up already, and the list is gone */
    lv_point_t p; need(picks_asked == 1 && view == VIEW_PLAYING, "the selection did not open Now Playing");
    need(lv_obj_has_flag(list, LV_OBJ_FLAG_HIDDEN) && !lv_obj_is_visible(rows[PICK]), "the list is still on the glass");
    need(lv_obj_is_visible(now_panel) && aim(now_collapse, &p), "Now Playing is not on the glass");   /* and nothing covers it */
    need(lv_obj_is_visible(now_title) && !strcmp(lv_label_get_text(now_title), "Synthetic paging track"), "Now Playing does not show the chosen song's title");
}
static void check_page(uint32_t offset) {   /* the fixture's rows: one title, ids counting from 1 in base62 */
    static const char digits[] = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"; const cat_state *s = &client.state;
    need(client.page_size == PAGE && s->paging_qualified && s->has_more && !s->query[0], "not a full window of Liked Songs with more to come");
    for(unsigned i = 0; i < PAGE; i++) {
        char uri[] = "spotify:track:0000000000000000000000"; size_t at = sizeof uri - 1;
        for(uint32_t id = offset + i + 1; id; id /= 62) uri[--at] = digits[id % 62];
        need(!strcmp(s->tracks[i].uri, uri), "a row holds another track");
        need(!strcmp(s->tracks[i].title, "Synthetic paging track") && !strcmp(lv_obj_get_user_data(titles[i]) ? (char *)lv_obj_get_user_data(titles[i]) : "", s->tracks[i].title), "a row shows another title");
    }
}
/* drag up until Show more is under the finger's reach. A drag that ends within 8 px of the end pages by itself
 * (list_scroll_end), so this one stops short, resting before the lift so that nothing coasts */
static void scroll_to_next(void) {
    stage = "scroll to Show more"; lv_point_t p;
    for(int stroke = 0; stroke < 40; stroke++) {
        if(aim(next, &p)) { need(lv_obj_get_scroll_bottom(list) > 8, "the scroll ran to the end"); return; }
        int32_t y = 250; finger(180, y, true);
        while(y > 130 && !aim(next, &p)) { y -= lv_obj_get_scroll_bottom(list) > 80 ? 12 : 3; finger(180, y, true); }
        for(int rest = 0; rest < 8; rest++) finger(180, y, true);
        finger(180, y, false); need(pages_asked == 1 && !picks_asked && view == VIEW_LIST, "a drag did more than scroll");
    }
    stop("Show more never came into view");
}

int main(int argc, char **argv) {
    if(argc != 3 || strcmp(argv[1], "browse") || !argv[2] || strlen(argv[2]) != 32 || strspn(argv[2], "0123456789abcdef") != 32) {
        fprintf(stderr, "usage: catalog_touch_test browse <fixture instance id>\n"); return 2;
    }
    expected_instance = argv[2]; setvbuf(stdout, NULL, _IONBF, 0);
    if(setenv("DISC_SPOTIFY_CATALOG", FIXTURE_SOCKET, 1) || strcmp(socket_path(), FIXTURE_SOCKET)) { fprintf(stderr, "cannot fix the socket\n"); return 2; }
    signal(SIGALRM, timed_out); alarm(TOTAL_S);
    lv_init(); lv_tick_set_cb(lvgl_ms);
    lv_display_t *d = lv_display_create(360, 360);
    static uint8_t buf[360 * 360 * 4] __attribute__((aligned(64)));   /* LV_DRAW_BUF_ALIGN: lv_display_set_buffers asserts it */
    lv_display_set_buffers(d, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_DIRECT); lv_display_set_flush_cb(d, flush);
    root = lv_screen_active();
    pointer = lv_indev_create(); lv_indev_set_type(pointer, LV_INDEV_TYPE_POINTER); lv_indev_set_read_cb(pointer, finger_read);
    lv_indev_set_scroll_limit(pointer, 18);   /* main.c's own limit; timer mode, as there, read faster to keep the run short */
    lv_timer_set_period(lv_indev_get_read_timer(pointer), 10);
    spotify_catalog_create(root); spotify_catalog_visibility(true);

    await("a signed-in Home", home_ready); need(instance_ok && !client.state.count && !pages_asked, "the fixture is not clean");
    tap("tap Liked Songs", home_liked);
    await("the first page", first_page); check_page(0); need(pages_asked == 1, "Liked Songs asked for more than one page");
    scroll_to_next();
    tap("tap Show more", next);
    await("the second page", second_page); check_page(PAGE); need(pages_asked == 2, "Show more did not ask for exactly one page");
    tap("tap the third song", rows[PICK]);
    await("the selection's reply", accepted); check_playing();
    /* an exchange the screen has already begun must end well too (watched_step stops on a failed or refused one), and no
     * other starts, so the service sees no broken peer */
    stage = "the last poll"; for(uint64_t end = sp_now_ms() + STAGE_MS; cat_busy(&client) && !watched_step(&client, sp_now_ms()); usleep(1000)) need(sp_now_ms() < end, "timed out");
    printf("catalog touch: Liked Songs, Show more and the third song, by finger: PASS\n");
    return 0;
}
