/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotify_catalog.h"
#include "spotify_paths.h"
#include "catalog_ipc.h"
#include "spotify_ipc.h"
#include "screens.h"
#include "theme.h"
#include "theme_kit.h"
#include "spotify_art.h"
#include "product.h"
#include "spotify_keyboard.h"
#if __has_include("disc_version.h")
#include "disc_version.h"   /* generated at build time; never committed */
#endif
#ifndef DISC_SPOTIFY_VERSION
#define DISC_SPOTIFY_VERSION "dev"
#endif
#include <stdio.h>
#include <inttypes.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>
#include <time.h>
#ifndef DISKOS_HOST
#include <ifaddrs.h>
#include <net/if.h>
#include <netinet/in.h>
#else
#define TROUBLE_FAKE_SPAWN   /* host tests script the Restart SpotiDisc child (trouble_spawn / trouble_reap below) */
#endif
/* error layers, escalation, reference codes and the Restart SpotiDisc child (docs/ERROR-UX.md): pure C, no screen state */
#include "spotify/trouble.c"

/* PHYSICALLY CIRCULAR 360x360 GLASS. Anything outside the chord is invisible and untappable. Every
 * touch target clears the circle by at least 8 px, text by 6 px, measured RADIALLY: a target's farthest corner lies
 * within 172 px of (180,180), text within 174 (tests/geometry_test.c measures the built objects). Screen coordinates throughout (the panel covers the whole glass).
 * Rects follow circular-experience/touch-geometry.md (H1/H2, L*, B*, P*, N*, C*, A*). */
#define BACK_X 90       /* own header: the kit Back at 72,24 has its top-left corner off the glass; at 84,34 the corner
                         * was hypot(96,146) = 174.7 from the centre, only 5.3 px inside; at 90,34 it clears by 8.5 */
#define BACK_Y 34
#define COL_X 52        /* the one scroller: 52..308 x 88..294, its bottom corners clear by 8.6 px */
#define COL_Y 88
#define COL_W 256
#define COL_H 206
#define ROW_H 52        /* 3 whole rows under the title; the swipe guard drops a tap after 16 px */
#define PAGE_H 44
#define HEAD_H 44
/* List header (every list view): "< Title" as one centred back button at the top of the glass. 42..82 tall, at most
 * 204 wide; at y 42, x >= 78 keeps its top corners 8.4 px inside the circle (at y 38 they were only 5.2 px inside).
 * The chevron and the title are centred as a group. */
#define TITLE_Y 42
#define TITLE_H 40
#define TITLE_MAX_W 204
#define TITLE_PAD 12
#define TITLE_GAP 6
/* the recovery screen's two 104 px pills (build_auth), or Sign out alone at RECOVERY_ALONE_X */
#define RECOVERY_Y 248
#define RECOVERY_LEFT_X 72
#define RECOVERY_RIGHT_X 184
#define RECOVERY_ALONE_X 128
#define TROUBLE_PRIMARY_Y 214     /* the service screen's pills and code line (build_auth, render_service) */
#define TROUBLE_SECONDARY_Y 272
#define TROUBLE_SERVICE_CODE_Y 318
#define TROUBLE_CODE_Y 306        /* the code under the sign-in and recovery pills (248..300) */
#define AUTH_HINT_Y 166   /* the sign-in hint under a one-line title (build_auth); a two-line title moves it a line down */
#define FILTER_W (COL_W-24)   /* the search pill under the title (v8.5 library_filter), first in the column */
#define FILTER_H 44
/* Icon scale (docs/SPOTIFY-UI.md). One glyph size and one round touch target per role, the same on every screen and
 * at every font-size setting (glyph-only labels never follow the text size):
 *   secondary  heart, lyrics, shuffle, repeat, list, stop   22 px glyph, 44 px target
 *   transport  previous, next                               26 px glyph, 52 px target
 *   primary    play / pause (and the armed-gap Stop)        24 px glyph on a 60 px green disc */
#define ICON_S theme_font_base(22)
#define ICON_T theme_font_base(26)
#define ICON_P theme_font_base(24)
#define TARGET_S 44
#define TARGET_T 52
#define TARGET_P 60
/* the heart only exists in the 28 px icon font: shown scaled to the 22 px secondary size */
#define HEART_SCALE (256*22/28)
/* Now Playing rhythm (square cover): chevron 16..52, cover 54..202, title 202, the transport row's centre at 288,
 * its outer controls centred at x 110 and 250, the elapsed time under it at 322 */
#define NP_COVER_Y 54
#define NP_TITLE_Y 202
#define NP_ROW_Y 258
#define NP_PRIMARY_X 150
#define NP_LEFT_X 110
#define NP_RIGHT_X 250

/* The screen's own palette. Like a streaming app this screen does not follow the system theme, so these are fixed
 * constants, not theme roles: the accent green #1ED760 (a colour, kept; the Spotify logo is gone, see product.h and
 * docs/LICENSING.md 3.6) on a pure black canvas; the greys and the error pink are design choices
 * (circular-experience/DESIGN.md section 1). */
enum { SP_BG=0x000000, SP_SURFACE=0x1F1F1F, SP_RAISED=0x2A2A2A, SP_PRESSED=0x3E3E3E, SP_TEXT=0xFFFFFF,
       SP_TEXT2=0xB3B3B3, SP_GREEN=0x1ED760, SP_INK=0x000000, SP_DANGER=0xF3727F,
       SP_IVORY=0xF2EEE6, SP_ORANGE=0xBB4926 };   /* the last two: the Riffnook mark only (product_mark) */
/* Home's collection tiles, diagonal (top-left to bottom-right) gradients in Spotify's manner: Liked Songs is Spotify's own
 * purple-blue to pale mint; Albums a deep raspberry to apricot; Playlists a deep navy to soft sky */
#define SP_LIKED_A 0x450AF5
#define SP_LIKED_B 0xC4EFD9
#define SP_ALBUMS_A 0x8E1840
#define SP_ALBUMS_B 0xF2AE7E
#define SP_PLAYLISTS_A 0x0E2A66
#define SP_PLAYLISTS_B 0x7CC8E4
/* Corner radii (Spotify Encore): artwork 4 px (the 148 px Now Playing cover 6), cards and tiles 8, buttons and search
 * fields a full pill */
#define R_ART 4
#define R_CARD 8
static lv_color_t sp(uint32_t rgb) { return theme_color_from_rgb(rgb); }
/* Spotify's typeface, not the active theme's pixel face: chrome is Montserrat (theme_font_base) and every label
 * that can carry catalog text uses the same faces with the international/CJK fallback chain (ui_text_font). Both
 * follow the font-size preference exactly as theme.c steps the UI_n/USER_n roles. Glyph-only labels at 24/28 px
 * keep the role fonts. */
static int sp_px(int px,bool user) {
    int size=theme_font_size();
    if(size==0&&(px==16||px==20)) return px-2;
    if(size==2&&!user&&px==16) return 18;
    return px;
}
static const lv_font_t *ui_face(int px) { return theme_font_base(sp_px(px,false)); }
static const lv_font_t *user_face(int px) { return ui_text_font(sp_px(px,true)); }

/* Views the header Back walks through: Home -> list (and library context) -> Now Playing. */
typedef enum { VIEW_HOME, VIEW_LIST, VIEW_PLAYING, VIEW_LYRICS, VIEW_SETTINGS } spotify_view;
/* Settings (settings.c): how Now Playing shows the cover: the square 148 px cover, or the art filling the glass */
typedef enum { ART_SQUARE, ART_CIRCLE } art_style;
static art_style album_art=ART_SQUARE;
typedef enum { ROOT_LIKED, ROOT_SEARCH, ROOT_ALBUMS, ROOT_PLAYLISTS, ROOT_RECENT } list_root;
typedef enum { SHEET_NONE, SHEET_ACCOUNT, SHEET_CONFIRM, SHEET_ABOUT } sheet_state;

static cat_client client;
static bool logout_pending;
static lv_obj_t *playback_label, *pause_button, *resume_button, *stop_button, *prev_button, *next_button;
static cat_command control_wait=CAT_STATUS;
/* the read-only polls: STATUS and, from a queue-capable native, the queue view chained after it */
static bool poll_command(cat_command command) { return command==CAT_STATUS||command==CAT_QUEUE_STATUS; }
static uint64_t control_generation, control_deadline;
static lv_timer_t *timer;
static lv_obj_t *panel, *back_button, *header_logo, *title_back, *title_chevron, *title_label;
/* Home */
static lv_obj_t *home, *home_search, *home_liked, *home_albums, *home_playlists, *home_settings, *home_recent;
static lv_obj_t *home_card, *card_title, *card_artist, *card_toggle, *card_glyph, *card_note, *card_image, *home_idle, *idle_title, *idle_note;
/* list column */
static lv_obj_t *list, *list_head, *head_title, *head_sub, *query_row, *query_label, *note_label;
static lv_obj_t *filter_row, *filter_text, *filter_clear_button;   /* v8.5: the search pill of Liked Songs, Albums, Playlists */
static lv_obj_t *head_cover, *head_image, *head_glyph, *head_play, *head_shuffle;   /* album/playlist header */
static bool head_cover_wanted(void);
static void shuffle_after_step(uint64_t now);
static lv_obj_t *retry_row, *previous, *state_card, *state_label, *state_button, *state_button_label, *next, *footer_label;
static lv_obj_t *rows[CAT_PAGE_MAX], *row_glyphs[CAT_PAGE_MAX], *titles[CAT_PAGE_MAX], *subtitles[CAT_PAGE_MAX], *chevrons[CAT_PAGE_MAX], *row_images[CAT_PAGE_MAX];
static lv_obj_t *pill, *pill_text, *pill_note, *fade_top, *fade_bottom;
/* Now Playing */
static lv_obj_t *now_panel, *now_collapse, *now_title, *now_artist, *now_state, *now_list, *now_back, *now_retry;
static lv_obj_t *now_cover, *now_backdrop;   /* square cover / full circle */
static lv_obj_t *now_glyph, *now_image, *now_ring, *now_time, *shuffle_button, *shuffle_dot, *repeat_button, *repeat_dot, *repeat_one, *like_button, *like_glyph, *lyrics_button, *title_fade_l, *title_fade_r;
/* lyrics.c (included last): the view, its fetches and its construction */
static void render_lyrics(bool on);
static void lyrics_take(int result,uint64_t now);
static void lyrics_request(uint64_t now);
static void open_lyrics(lv_event_t *event);
static void build_lyrics(lv_obj_t *root);
/* sheets, sign-in */
static lv_obj_t *sheet_panel, *sheet_account, *sheet_confirm, *account_signout, *account_close, *confirm_signout, *confirm_cancel;
static lv_obj_t *sheet_about, *about_note, *about_close;
/* settings.c (included after the construction): the page, its file */
static void render_settings_page(bool on);
static void build_settings(lv_obj_t *root);
static void open_settings(lv_event_t *event);
static void settings_load(void);
static lv_obj_t *recovery_stop, *recovery_signout, *recovery_retry, *recovery_wifi;
static lv_obj_t *wifi_button;
static lv_obj_t *auth_panel, *auth_title, *auth_hint, *auth_code_box, *auth_code, *auth_time, *sign_in, *sign_in_label, *cancel_auth;
static lv_obj_t *pair_retry, *restart_button;   /* Try again after a failed pair-code fetch; Restart sign-in on a sign-in error */
/* v8.7 (auth_recovery): a sign-in native refused or could not save is erased or replaced without a restart. Two pills:
 * the way on (Sign in / Try again, which authorize, online; Wi-Fi settings offline) beside a confirm-gated Sign out
 * (Logout, which erases the saved sign-in with no login or network); or Try again alone after a failed erase. */
static lv_obj_t *erase_signin, *erase_signin_label, *erase_signout, *erase_wifi, *logout_retry;
/* the service screen (docs/ERROR-UX.md): a green pill and an outline one whose actions follow the stage, and the
 * reference code line every error screen shares ("Code S-12") */
typedef enum { TROUBLE_ACT_NONE, TROUBLE_ACT_RETRY, TROUBLE_ACT_RESTART, TROUBLE_ACT_DISC, TROUBLE_ACT_WIFI } trouble_action;
static trouble_action trouble_actions[2];
static lv_obj_t *trouble_primary, *trouble_primary_label, *trouble_secondary, *trouble_secondary_label, *trouble_code;
static char shown_code[35], code_instance[33];
static uint64_t code_attempt, code_deadline;
static bool code_fetched;
/* a pair-code fetch that failed (no answer or a refusal) is retried by itself with a backoff, and the screen says so with
 * a Try again; code_failures counts the failed fetches of this attempt, code_retry_at is when the next one goes out */
static unsigned code_failures;
static uint64_t code_retry_at;
/* the second the pair code's countdown shows: it is redrawn when that changes, not on every tick */
static uint64_t countdown_shown;
static uint64_t countdown_second(uint64_t now) { return code_deadline>now?(code_deadline-now)/1000:0; }
/* Restart sign-in on a signed-out error was refused by native: only a fresh service helps (the screen offers Restart SpotiDisc) */
static bool restart_refused, restart_sent;
static void begin(cat_command command,const char *text,uint32_t offset,uint64_t generation,unsigned index);
static void ownership_step(int result,uint64_t now);
static void release_cancel(const char *why);
static bool queue_holds(void);
static bool queue_hold_latch;   /* set/cleared only by a fresh queue view; see queue_holds() */
static void render(void);
static uint32_t poll_interval(void);   /* commands.c: the status cadence (the service screen's countdown reads it) */
/* the round search keyboard (spotify_keyboard.c, #included below the construction helpers) */
static void keyboard_build(lv_obj_t *root);
static void keyboard_open(const char *initial,void (*done)(const char *value));
static void keyboard_open_with(const char *initial,const char *hint,bool recents,void (*done)(const char *value));
static bool keyboard_close(void);
static void keyboard_sync(void);
static void keyboard_remember(const char *value);
static void keyboard_forget(void);
static char query[97];
static uint64_t last_poll, rendered_generation, invalid_since;
static bool visible, valid, rendered, ever_valid;
static bool dimmed;   /* main.c: the panel is dimmed or off */
static bool page_visible;
static spotify_view view=VIEW_HOME, playing_return=VIEW_HOME;
static uint64_t open_grace;       /* Now Playing was opened before its state arrived: keep it until this deadline */
static list_root root_kind=ROOT_LIKED;
static sheet_state sheet;
static int peek=-1;               /* the row whose title scrolls after a long press */
/* library navigation the user last asked for, so Retry repeats it with the current generation */
static cat_command last_library=CAT_STATUS;
static unsigned last_library_index;
static char list_refusal[48];
/* Now Playing identity: only the row this UI selected, kept while the playback that Select
 * started is the one native reports. The wire has no track identity or position. */
static char now_track[129], now_by[97], now_instance[33];
static bool now_known, now_accepted, now_bound;
static uint64_t now_before, now_generation;
/* Stop -> Select switching. One explicit tap on another row stops the current track; the Select for
 * that row is sent once, only after a settled Stop acknowledgement on the same instance, catalog
 * generation, window and row. Anything ambiguous cancels it; nothing retries. */
static struct {
    bool active, acked;
    char instance[33], uri[37];
    uint64_t catalog_generation, playback_generation;
    uint32_t offset;
    unsigned index;
    list_root root;
} sw;
typedef struct { bool pressed; uint64_t generation; uint32_t offset; char instance[33]; } catalog_gesture;
static catalog_gesture row_gestures[CAT_PAGE_MAX], page_gestures[2];
/* rows per window: what INFO advertised (v8 page), or the legacy 5 */
static unsigned page_rows(void) { return client.page_size&&client.page_size<=CAT_PAGE_MAX?client.page_size:5; }
static uint64_t auto_paged_generation;   /* the window whose end already asked for the next one (commands.c) */
static char held_title[129], held_artist[97];   /* Now Playing's last named track, kept across a step */
/* ring scrubbing (v8.3 seek): a finger on the ring previews a position; release seeks once, and the display holds the
 * target until native's position arrives there (or 4 s) */
static bool scrubbing;
static lv_indev_t *scrub_indev;   /* the pointer that scrubs; NULL for synthetic events */
static int32_t scrub_restore;   /* the ring's own value, put back when a press turns out not to be a scrub */
static bool scrub_lifted(void) { return scrub_indev&&lv_indev_get_state(scrub_indev)!=LV_INDEV_STATE_PRESSED; }
static void toast_front(void);                /* build.c: Spotify's toast stays the top layer */
static void toast_hide(lv_timer_t *unused);
static void scrub_end(bool restore);          /* commands.c: the ring back to its resting look */
static bool scrub_current(uint64_t *length);  /* commands.c: the scrub still belongs to what plays */
static uint64_t seek_target_ms, seek_hold_until, seek_generation;
static bool user_scroll;
/* Wi-Fi: Spotify streams over it, so the sign-in and not-responding screens say so when wlan0 has no IPv4 address.
 * Read at most every 2 s. Host tests set sp_test_wifi. */
#ifdef DISKOS_HOST
static bool sp_test_wifi=true;
static bool wifi_link(void) { return sp_test_wifi; }
#else
static bool wifi_link(void) {
    static uint64_t at;static bool up=true;
    uint64_t now=sp_now_ms();
    if(at&&now-at<2000) return up;
    at=now?now:1;struct ifaddrs *list=NULL;
    if(getifaddrs(&list)) return up=true;   /* unknown: never claim Wi-Fi is off */
    up=false;
    for(struct ifaddrs *a=list;a;a=a->ifa_next)
        if(a->ifa_addr&&a->ifa_addr->sa_family==AF_INET&&(a->ifa_flags&IFF_UP)&&!strncmp(a->ifa_name,"wlan",4)) up=true;
    freeifaddrs(list);return up;
}
#endif
/* The DISC's uptime (a player that is not up yet during boot is not a failure) and wall clock (no RTC: before NTP it
 * reads 2020 and TLS to Spotify fails). Read only while a trouble screen asks, uptime at most once a second. */
#ifdef DISKOS_HOST
static unsigned sp_test_uptime=1000;
static int64_t sp_test_wall=1790000000;
static bool sp_test_restart_script=true;
static int sp_test_spawns, sp_test_disc_restarts;
static pid_t sp_test_spawn_pid=4242;
static int sp_test_reap, sp_test_reap_status;   /* the next trouble_reap(): 0 running, the pid when it ended, -1 */
static unsigned uptime_s(void) { return sp_test_uptime; }
static int64_t wall_s(void) { return sp_test_wall; }
static bool service_restart_available(void) { return sp_test_restart_script; }
pid_t trouble_spawn(void) { sp_test_spawns++;return sp_test_spawn_pid; }
int trouble_reap(pid_t pid,int *status) { (void)pid;int r=sp_test_reap;if(r) { *status=sp_test_reap_status;sp_test_reap=0; }return r; }
static void disc_restart(void) { sp_test_disc_restarts++; }
#else
static unsigned uptime_s(void) {
    static uint64_t at;static unsigned up=TROUBLE_BOOT_S;
    uint64_t now=sp_now_ms();
    if(at&&now-at<1000) return up;
    at=now?now:1;char text[32]={0};int fd=open("/proc/uptime",O_RDONLY|O_CLOEXEC);
    if(fd<0) return up=TROUBLE_BOOT_S;   /* unknown: never claim the DISC is still starting */
    ssize_t n=read(fd,text,sizeof text-1);close(fd);
    return up=n>0?(unsigned)strtoul(text,NULL,10):TROUBLE_BOOT_S;
}
static int64_t wall_s(void) { return (int64_t)time(NULL); }
static bool service_restart_available(void) { static int known=-1;if(known<0) known=!access(TROUBLE_RESTART_SCRIPT,X_OK);return known==1; }
void settings_restart_prompt(const char *note);   /* settings.c: the safe DISC restart (drains SD writers, syncs), confirmed */
static void disc_restart(void) { settings_restart_prompt("Restarts DISC. Your Spotify sign-in stays saved."); }
#endif
/* the link to the player service and the one Restart SpotiDisc child (trouble.h) */
static trouble_link link_trouble;
static trouble_restart restart_job;
/* v8.8: the service's process as its detail INFOs show it (crash loops), and Spotify's requested wait after a rate limit
 * (the recovery screen counts it down and holds Try again until it is over) */
static trouble_process native_process;
static trouble_wait rate_wait;
/* main.c: a theme reload re-execs the UI and would lose the child (a zombie, the rate limit reset, a second overlapping
 * restart that strands S99's stop marker): it waits while one runs */
bool spotify_service_restarting(void) { return restart_job.pid!=0; }
static bool booting(void) { return uptime_s()<TROUBLE_BOOT_S; }
static trouble_stage service_stage(uint64_t now) {
    if(!restart_job.pid&&!link_trouble.since) return TROUBLE_NONE;
    link_trouble.crash_loop=trouble_crash_loop(&native_process,now);
    return trouble_service_stage(&link_trouble,&restart_job,now,ever_valid,link_trouble.since&&booting());
}
static int page_direction;   /* the last page turn: +1 forward, -1 back; where the next window is scrolled to */
/* Back returns to where the user was: each level opened from a list (an album, a playlist, an artist, a category) keeps
 * the parent's scroll position, restored when native's Back window arrives. open_scroll is the position at the tap,
 * pushed once the opened level arrives; restore_scroll is the one native's Back window will get. */
#define BACK_LEVELS 8
static int32_t back_scroll[BACK_LEVELS], open_scroll, restore_scroll=-1;
static unsigned back_levels;
static bool open_pending;
static void forget_levels(void) { back_levels=0;open_pending=false;restore_scroll=-1; }
/* Back pressed while the list could not go back yet (an album still opening, a request or control in flight): it goes
 * one level up once the list settles, never straight to Home. after_open: the level being opened, from generation. */
static struct { bool active, after_open; uint64_t generation, deadline; } back_pending;
/* a long-pressed row's title scrolls (an endless LVGL animation) only while its list shows: back to dots */
static void peek_stop(void) {
    if(peek>=0&&peek<CAT_PAGE_MAX&&titles[peek]&&lv_obj_is_valid(titles[peek])) {
        if(lv_label_get_long_mode(titles[peek])!=LV_LABEL_LONG_DOT) lv_label_set_long_mode(titles[peek],LV_LABEL_LONG_DOT);
        if(lv_label_get_long_mode(subtitles[peek])!=LV_LABEL_LONG_DOT) lv_label_set_long_mode(subtitles[peek],LV_LABEL_LONG_DOT);
    }
    peek=-1;
}
static void clear_page(void) {
    peek_stop();page_visible=false;rendered=false;rendered_generation=0;
    memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);
}
/* hiding the screen drops the rows' gestures but not which window they were laid out for, so a wake on the same window
 * keeps its scroll position */
static void hide_page(void) {
    peek_stop();page_visible=false;
    memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);
}
/* native's busy that replaces or empties the catalog window (a search, a library load, sign-out, sign-in recovery). Any
 * other busy is playback work (Select, a queue step, seek, Like): the rows and their generation stay native's. */
static bool catalog_busy(void) {
    const cat_state *s=&client.state;const char *p=s->phase;
    return s->busy&&(!strcmp(p,"searching")||!strcmp(p,"library_loading")||!strcmp(p,"signing_out")||!strcmp(p,"recovering")
        ||!strcmp(p,"restoring")||s->reconnecting);
}
static bool library_command(cat_command command) { return (command>=CAT_LIBRARY_PLAYLISTS&&command<=CAT_LIBRARY_BACK)||command==CAT_SEARCH_CATEGORIES||command==CAT_LIBRARY_RECENT||command==CAT_LIBRARY_FILTER; }
static bool catalog_request(void) {
    return cat_busy(&client)&&(client.command==CAT_SEARCH||client.command==CAT_SAVED_TRACKS||library_command(client.command));
}

/* render() runs on every poll and sets every view's whole state. LVGL 9.2 repaints on every flag or style write, even
 * one that changes nothing (a HIDDEN removal invalidates the object, lv_obj.c), so these setters write only what differs:
 * an unchanged poll repaints nothing. */
static void enabled(lv_obj_t *object,bool value) {
    if(lv_obj_has_state(object,LV_STATE_DISABLED)!=value) return;
    if(value) lv_obj_remove_state(object,LV_STATE_DISABLED); else lv_obj_add_state(object,LV_STATE_DISABLED);
}
static void style_num(lv_obj_t *object,lv_style_prop_t prop,int32_t value,lv_style_selector_t selector) {
    lv_style_value_t old;
    if(lv_obj_get_local_style_prop(object,prop,&old,selector)==LV_STYLE_RES_FOUND&&old.num==value) return;
    lv_obj_set_local_style_prop(object,prop,(lv_style_value_t){.num=value},selector);
}
static void style_color(lv_obj_t *object,lv_style_prop_t prop,lv_color_t value,lv_style_selector_t selector) {
    lv_style_value_t old;
    if(lv_obj_get_local_style_prop(object,prop,&old,selector)==LV_STYLE_RES_FOUND&&lv_color_eq(old.color,value)) return;
    lv_obj_set_local_style_prop(object,prop,(lv_style_value_t){.color=value},selector);
}
static void text_color(lv_obj_t *object,uint32_t rgb) { style_color(object,LV_STYLE_TEXT_COLOR,theme_color_from_rgb(rgb),0); }
static void text_align(lv_obj_t *object,lv_text_align_t align) { style_num(object,LV_STYLE_TEXT_ALIGN,align,0); }
static void text_font(lv_obj_t *object,const lv_font_t *font) {
    lv_style_value_t old;
    if(lv_obj_get_local_style_prop(object,LV_STYLE_TEXT_FONT,&old,0)==LV_STYLE_RES_FOUND&&old.ptr==font) return;
    lv_obj_set_style_text_font(object,font,0);
}
/* lv_obj_align() always rewrites the align style (a relayout and a repaint); the position setters already compare */
static void align_at(lv_obj_t *object,lv_align_t align,int32_t x,int32_t y) {
    style_num(object,LV_STYLE_ALIGN,align,0);lv_obj_set_pos(object,x,y);
}
/* A dotted label's buffer holds the truncated text, so compare with the exact text last set (kept in
 * user_data, freed with the label): nothing is redrawn while the state is unchanged. */
static void forget_text(lv_event_t *event) {
    lv_obj_t *object=lv_event_get_target(event);
    lv_free(lv_obj_get_user_data(object));lv_obj_set_user_data(object,NULL);
}
static void label_text(lv_obj_t *object,const char *value) {
    char *shown=lv_obj_get_user_data(object);
    if(shown&&!strcmp(shown,value)) return;
    if(!shown&&!strcmp(lv_label_get_text(object),value)&&lv_label_get_long_mode(object)!=LV_LABEL_LONG_DOT) return;
    size_t length=strlen(value)+1;char *copy=lv_malloc(length);
    if(copy) { memcpy(copy,value,length);if(!shown) lv_obj_add_event_cb(object,forget_text,LV_EVENT_DELETE,NULL); }
    lv_free(shown);lv_obj_set_user_data(object,copy);
    lv_label_set_text(object,value);
}
static void long_mode(lv_obj_t *label,lv_label_long_mode_t mode) {
    if(lv_label_get_long_mode(label)!=mode) lv_label_set_long_mode(label,mode);
}
/* What went wrong is said inside SpotiDisc, never as a popup over another screen (the firmware Home, the drawer, the
 * stock player). On the glass: Spotify's own toast (build.c). Hidden or asleep: the words wait, and the next time
 * SpotiDisc is on the glass they show inline, in secondary grey, on Now Playing's state line or SpotiDisc Home's card
 * for NOTICE_SHOW_MS, and only where that line would otherwise be plain (a live failure, load or skip says itself).
 * Never in the list: a note there would push every row under the finger. A notice older than NOTICE_KEEP_MS when the
 * screen comes back is no longer news; a new native, a sign-out or lost sign-in, and any accepted action drop it. */
#define NOTICE_KEEP_MS 60000u
#define NOTICE_SHOW_MS 6000u
static char notice[96];
static uint64_t notice_at, notice_until;
static void sp_say(const char *msg) {
    if(!msg||!*msg) return;
    if(visible) { ui_toast(msg);return; }
    size_t n=0;
    for(;msg[n]&&n<sizeof notice-1;n++) notice[n]=msg[n]=='\n'?' ':msg[n];   /* one line: the inline labels are single-line */
    notice[n]=0;notice_at=sp_now_ms();notice_until=0;
}
/* an answer to a tap on another screen (Home's or the drawer's transport): on SpotiDisc's glass its toast; elsewhere
 * nothing pops up, and it is not kept: the card on that screen already shows native's state */
static void sp_answer(const char *msg) { if(visible) ui_toast(msg); }
/* the reply to a command sent while SpotiDisc was hidden (only Home's, Quick Settings' or the sleep timer's transport,
 * and the local hand-off's Stop, can be: begin) answers that other screen's tap: sp_answer, never a waiting notice */
static bool sent_hidden;
/* the local hand-off's own answer on the stock screen it was tapped on: neutral, not a Spotify error (local_handoff.c) */
#define LOCAL_RETRY "Couldn't play. Try again"
static void sp_reply(const char *msg) { if(sent_hidden) sp_answer(msg); else sp_say(msg); }
static void notice_forget(void) { notice[0]=0;notice_at=notice_until=0; }
/* the waiting notice, while it may show: only on the glass (render also runs while the screen is hidden) */
static const char *notice_live(uint64_t now) {
    if(!notice[0]||!visible) return NULL;
    if(!notice_until) {
        if(now-notice_at>NOTICE_KEEP_MS) { notice_forget();return NULL; }
        notice_until=now+NOTICE_SHOW_MS;
    }
    if(now>=notice_until) { notice_forget();return NULL; }
    return notice;
}
static bool can_act(void) {
    return visible&&valid&&!logout_pending&&control_wait==CAT_STATUS&&!client.state.playback.control_pending&&client.state.grant_present&&!client.state.load_queued&&!client.state.busy&&(!cat_busy(&client)||poll_command(client.command));
}
static bool can_interrupt(void) {
    return valid&&!logout_pending&&control_wait==CAT_STATUS&&!client.state.playback.control_pending
        &&client.state.grant_present&&client.native_pinned
        &&(!strcmp(client.state.authorization.phase,"complete"))
        &&(!cat_busy(&client)||poll_command(client.command)||catalog_request());
}
/* native signs in again from the saved grant, or restores a track across a lost session. The shape alone also reads the
 * last STATUS through a brief poll miss (each failed recovery attempt rebinds native's socket). */
static bool recovery_shape(void) {
    const cat_state *s=&client.state;
    return s->reconnecting||(!strcmp(s->phase,"recovering")&&!s->grant_present&&!s->error[0]
        &&!strcmp(s->authorization.phase,"idle")&&!s->authorization.phone_url[0]);
}
static bool recovering(void) { return valid&&recovery_shape(); }
/* still bringing up the saved sign-in (no STATUS yet since this UI started, a recovery, native's first restore):
 * a refused tap says so rather than "unavailable" */
static bool connecting(void) {
    return !ever_valid||recovery_shape()||(!client.state.grant_present&&!strcmp(client.state.phase,"restoring"));
}
static bool can_recovery_interrupt(void) {
    return recovering()&&client.native_pinned&&!logout_pending
        &&(!cat_busy(&client)||poll_command(client.command));
}
/* Try again cuts native's backoff short (recovery_retry). Not while an attempt runs (retry_in_ms 0), nor for 1.5 s after
 * a tap, until STATUS has had the chance to show the attempt. */
static uint64_t retry_hold;
static bool can_recovery_retry(void) {
    const cat_recovery *r=&client.state.recovery;
    uint64_t now=sp_now_ms();
    /* Spotify asked DISC to wait (v8.8 rate_limited): cutting native's backoff short would only be refused again */
    bool asked_to_wait=rate_wait.active&&rate_wait.until>now&&!strcmp(r->reason,"rate_limited");
    return client.recovery_retry_capable&&can_recovery_interrupt()&&!client.state.reconnecting
        &&(!r->present||r->retry_in_ms>0)&&now>=retry_hold&&!asked_to_wait;
}
static bool can_erase_logout(void);
static bool can_logout(void) {
    return can_interrupt()||can_recovery_interrupt()||can_erase_logout();
}
static bool can_control(cat_command command) {
    const cat_playback *p=&client.state.playback;
    if((command==CAT_STOP||((command==CAT_PAUSE||command==CAT_RESUME)&&client.state.reconnecting))&&recovering()) return can_recovery_interrupt()&&control_wait==CAT_STATUS;
    if(!can_interrupt()||p->failed||p->join_complete) return false;
    if(command!=CAT_STOP&&catalog_request()) return false;
    if(command==CAT_PAUSE) return !p->load_pending&&!strcmp(p->phase,"playing")&&p->sink_running;
    if(command==CAT_RESUME) return !p->load_pending&&!strcmp(p->phase,"paused")&&!p->sink_running;
    if(command==CAT_STOP) return catalog_request()||client.state.busy||client.state.load_queued||p->load_pending||!strcmp(p->phase,"loading")||!strcmp(p->phase,"playing")||!strcmp(p->phase,"paused")||!strcmp(p->phase,"ended")
        ||queue_holds()||queue_hold_latch;   /* a stopped Player with a pending/armed (or unproven) queue: native Stop drops the refill and disarms */
    return false;
}
/* ---- what the current state is: list family, library view ---- */
static const cat_library *library(void) { return &client.state.library; }
/* search_lib: this Search runs on native's categorized search (v8.2 search_categories), so it browses like the
 * library (categories, artists, albums, playlists, Back), not the legacy track-only window */
static bool search_lib;
/* filtering: this list shows (or is loading) the matches of a v8.5 library_filter for filter_query. Liked matches come
 * as a library window, so a filtered Liked Songs browses like the library (Next/Previous/Back through native). */
static bool filtering;
static char filter_query[97];
static const char *filter_root_name(void) { return root_kind==ROOT_LIKED?"liked":root_kind==ROOT_ALBUMS?"albums":root_kind==ROOT_PLAYLISTS?"playlists":NULL; }
static const char *filter_hint(void) { return root_kind==ROOT_LIKED?"Search liked songs":root_kind==ROOT_ALBUMS?"Search albums":"Search playlists"; }
static bool library_root(void) { return root_kind==ROOT_ALBUMS||root_kind==ROOT_PLAYLISTS||root_kind==ROOT_RECENT||(root_kind==ROOT_SEARCH&&search_lib)||(root_kind==ROOT_LIKED&&filtering); }
/* the current window is this list's filter matches (not yet an album/playlist opened from them) */
static bool filter_window(void) {
    const cat_library *l=&client.state.library;const char *r=filter_root_name();
    return r&&l->present&&!strcmp(l->view,"filter")&&!strcmp(l->filter_root,r);
}
/* list_serial counts opened lists. A library window is this list's own only after one of its requests was accepted
 * (loading_serial, on loading_instance at the catalog generation it advanced to) and the first state that settled it
 * (not busy, at or after that generation) showed a window with no error (owned_serial): native keeps the last good
 * window through loading and errors, and Search's "albums" category looks like saved Albums (#46). An admission
 * settles once: a later state that merely clears the error (any admitted Pause or Save does) owns nothing. Ownership
 * is per native instance. */
static uint64_t list_serial, loading_serial, loading_generation, owned_serial;
static bool admission_pending;
static char loading_instance[33];
static bool containers(void) { return cat_library_is_container(library()); }
/* the state belongs to the list the user opened: never show one list's rows under another's title */
static bool family_ok(void) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(root_kind==ROOT_LIKED&&!filtering) return !l->present&&!s->query[0];
    if(library_root()&&owned_serial!=list_serial) return false;
    if(filtering) return filter_window()||(l->present&&((root_kind==ROOT_ALBUMS&&!strcmp(l->view,"album"))||(root_kind==ROOT_PLAYLISTS&&!strcmp(l->view,"playlist"))));
    if(root_kind==ROOT_SEARCH&&search_lib) {
        static const char *const views[]={"search","tracks","artists","albums","playlists","artist","album","playlist","track"};
        for(unsigned i=0;l->present&&i<sizeof views/sizeof *views;i++) if(!strcmp(l->view,views[i])) return true;
        return false;
    }
    if(root_kind==ROOT_SEARCH) return !l->present&&s->query[0]&&!strcmp(s->query,query);   /* this query's tracks */
    if(!l->present) return false;
    if(root_kind==ROOT_RECENT) return !strcmp(l->view,"recent")||!strcmp(l->view,"track");
    return root_kind==ROOT_ALBUMS?(!strcmp(l->view,"albums")||!strcmp(l->view,"album")):(!strcmp(l->view,"playlists")||!strcmp(l->view,"playlist"));
}
static bool library_error(void) {
    const char *e=client.state.error;
    return !strcmp(e,"library_unavailable")||!strcmp(e,"library_changed")||!strcmp(e,"library_limit");
}
/* a library error keeps the last good window on screen: native still admits Open/Previous/Back on it.
 * A playback failure that keeps the catalog (native containment) keeps its rows too: a tap may retry. */
static bool retained_window(void) {
    if(library_error()) return library()->present&&family_ok();
    return !strcmp(client.state.error,"playback_failed")&&family_ok()&&!containers()&&client.state.count>0;
}
static bool page_current(void) { return page_visible&&rendered&&rendered_generation==client.state.generation; }
/* Native Select refuses ("playback_busy") unless playback is idle or stopped with no load or
 * control pending (enrollment.rs dispatch). Container windows refuse Select entirely. */
static bool playback_failed(void);
static bool clicked(lv_event_t *event);
static int retry_index(void);
static bool can_retry_reopen(void);
static bool screen_off;   /* main.c's panel state (spotify_catalog_screen_off) */
/* After a failure only an explicit row tap retries. Native admits that Select despite the failed Player's own
 * sink/load/control flags (it retires the old Player first), so those flags are not checked here; the screen,
 * page, client, auth and catalog fences are. A queued control is refused by native (playback_busy): shown, never
 * retried and never read as a release. */
static bool can_retry_failed(void) {
    const cat_state *s=&client.state;
    return visible&&valid&&!logout_pending&&control_wait==CAT_STATUS&&s->grant_present&&client.native_pinned
        &&!strcmp(s->authorization.phase,"complete")&&!s->load_queued&&!s->busy&&(!cat_busy(&client)||poll_command(client.command))
        &&(!s->error[0]||!strcmp(s->error,"playback_failed"));
}
static bool can_select(void) {
    const cat_playback *p=&client.state.playback;const cat_state *s=&client.state;
    if(!page_current()||!family_ok()||containers()) return false;
    if(playback_failed()) return can_retry_failed();
    if(!can_act()||p->load_pending) return false;
    return !s->error[0]&&!p->join_complete&&(!strcmp(p->phase,"idle")||!strcmp(p->phase,"stopped"));
}
/* Another row while a track plays: Stop first (native Stop admits playing/paused/ended only). */
static bool can_switch(void) {
    const cat_playback *p=&client.state.playback;
    return !sw.active&&page_current()&&family_ok()&&!containers()&&can_act()&&client.native_pinned&&!client.state.error[0]
        &&!p->failed&&!p->join_complete&&!p->load_pending&&!p->control_pending
        &&(!strcmp(p->phase,"playing")||!strcmp(p->phase,"paused")||!strcmp(p->phase,"ended"))&&can_control(CAT_STOP);
}
static bool can_open(unsigned index) {
    return page_current()&&family_ok()&&containers()&&can_act()&&client.native_pinned&&index<library()->entry_count;
}
static bool can_page(bool forward) {
    const cat_state *s=&client.state;
    if(!page_current()||!family_ok()||!can_act()||!client.native_pinned) return false;
    if(library_root()) return s->library.present&&(forward?s->has_more:s->library.can_previous);
    return s->paging_qualified&&!s->error[0]&&(forward?(s->has_more&&s->offset<=UINT32_MAX-page_rows()):s->offset>=page_rows());
}
static bool gesture_current(catalog_gesture *gesture) {
    bool current=gesture->pressed&&client.native_pinned&&gesture->generation==client.state.generation
        &&gesture->offset==client.state.offset&&!strcmp(gesture->instance,client.native_instance);
    gesture->pressed=false;return current;
}
static void catalog_press(lv_event_t *event) {
    catalog_gesture *gesture=lv_event_get_user_data(event);
    memset(gesture,0,sizeof *gesture);
    if(!page_visible||!rendered||!valid||!client.native_pinned) return;
    gesture->pressed=true;gesture->generation=rendered_generation;gesture->offset=client.state.offset;
    snprintf(gesture->instance,sizeof gesture->instance,"%s",client.native_instance);
}
static bool control_confirmed(void) {
    const cat_playback *p=&client.state.playback;
    if(p->generation!=control_generation||p->control_pending||p->load_pending) return false;
    if(control_wait==CAT_PAUSE) return !strcmp(p->phase,"paused")&&!p->sink_running;
    if(control_wait==CAT_RESUME) return !strcmp(p->phase,"playing")&&p->sink_running;
    if(control_wait==CAT_STOP) return (!strcmp(p->phase,"stopped")||(!strcmp(p->phase,"idle")&&!client.state.load_queued))&&!p->sink_running;
    return false;
}
static void hidden(lv_obj_t *object,bool value) {
    if(lv_obj_has_flag(object,LV_OBJ_FLAG_HIDDEN)==value) return;
    if(value) lv_obj_add_flag(object,LV_OBJ_FLAG_HIDDEN); else lv_obj_remove_flag(object,LV_OBJ_FLAG_HIDDEN);
}
static const char *socket_path(void) {
    const char *path=getenv("DISC_SPOTIFY_CATALOG");
    return path&&*path?path:DISC_SPOTIFY_CATALOG_SOCKET;
}
/* ---- what a refusal says (native/CONTRACT-v8.md "Error codes") ----
 * A code that means the same whatever was asked has its own words. A known code whose meaning depends on the request
 * says what did not happen ("Couldn't pause. Try again"). Only a code this UI does not know is "Something went wrong". */
static const char *const known_codes[]={
    "invalid_request","unsupported_version","invalid_parameters","invalid_page","stale_instance","stale_catalog",
    "stale_selection","stale_playback","busy","operation_limit","setup_required","recovery_required","playback_unqualified",
    "playback_busy","playback_failed","playback_state","catalog_terminal","queue_disabled","queue_unavailable",
    "stale_authorization","pairing_unavailable","authorization_not_cancelable","authorization_failed","vault_failed",
    "vault_unconfirmed","operation_failed","library_unavailable","library_changed","library_limit","probe_disabled",
    "catalog_geometry_unavailable","track_durations_unavailable","completion_unavailable","stale_art","art_unavailable",
    "art_limit","radio_unavailable","queue_limit","save_forbidden","save_unavailable","save_unconfirmed","track_unavailable",
    "not_recovering","pagination_unqualified","invalid_query",
    "credentials_refused","premium_required","client_banned","authentication_failed","logout_failed"};
static bool known_code(const char *error) {
    for(unsigned i=0;i<sizeof known_codes/sizeof *known_codes;i++) if(!strcmp(error,known_codes[i])) return true;
    return false;
}
#define SOMETHING_WRONG "Something went wrong. Try again"
/* what did not happen, in the words of the control the user touched */
static const char *command_failed(cat_command command) {
    switch(command) {
    case CAT_PAUSE: return "Couldn't pause. Try again";
    case CAT_RESUME: return "Couldn't play. Try again";
    case CAT_STOP: return "Couldn't stop. Try again";
    case CAT_QUEUE_NEXT: return "Couldn't skip. Try again";
    case CAT_QUEUE_PREVIOUS: return "Couldn't go back. Try again";
    case CAT_SEEK: return "Couldn't jump there. Try again";
    case CAT_SAVE: return "Couldn't update Liked Songs";
    case CAT_SHUFFLE: return "Couldn't change shuffle";
    case CAT_REPEAT: return "Couldn't change repeat";
    case CAT_SELECT: return "Couldn't play this song. Try again";
    case CAT_SEARCH: case CAT_SEARCH_CATEGORIES: return "Couldn't search right now";
    case CAT_AUTHORIZE: case CAT_PAIRING: return "Couldn't start sign-in. Try again";
    case CAT_CANCEL_AUTH: return "Couldn't cancel sign-in";
    case CAT_LOGOUT: return "Couldn't sign out. Try again";
    case CAT_LYRICS: return "Couldn't load lyrics";
    case CAT_RECOVERY_RETRY: return "Still connecting to Spotify...";
    case CAT_SAVED_TRACKS: return root_kind==ROOT_SEARCH?"Couldn't search right now":"Couldn't load your liked songs";
    default:
        if(command==CAT_LIBRARY_FILTER) return "Couldn't search right now";
        if(library_command(command)) return root_kind==ROOT_SEARCH&&view==VIEW_LIST?"Couldn't search right now":"Couldn't load your library";
        return NULL;
    }
}
/* the words for native's refusal of command with error */
static const char *refusal_message(cat_command command,const char *error) {
    const char *e=error;bool browse=library_command(command)||command==CAT_SAVED_TRACKS||command==CAT_SEARCH;
    if(!strcmp(e,"stale_selection")||!strcmp(e,"stale_catalog")||!strcmp(e,"invalid_page")) return "This list changed. Try again";
    if(!strcmp(e,"stale_playback")) return "Playback changed. Tap again";
    if(!strcmp(e,"stale_instance")) return PRODUCT_NAME " restarted. Try again";
    if(!strcmp(e,"stale_authorization")) return "Sign-in changed. Try again";
    if(!strcmp(e,"busy")) return PRODUCT_NAME " is busy. Try again";
    if(!strcmp(e,"playback_busy")) return command==CAT_SELECT?"Stop the current track first":PRODUCT_NAME " is busy. Try again";
    if(!strcmp(e,"operation_limit")) return PRODUCT_NAME " needs a moment.\nTry again soon";
    if(!strcmp(e,"setup_required")) return "Sign in to Spotify first";
    if(!strcmp(e,"recovery_required")) return "Reconnecting to Spotify.\nTry again soon";
    if(!strcmp(e,"playback_unqualified")) return "Playback isn't available\non this DISC yet";
    if(!strcmp(e,"playback_failed")) return "Couldn't play this track";
    if(!strcmp(e,"playback_state")) return command==CAT_PAUSE?"Nothing is playing":command==CAT_RESUME?"Nothing to resume"
        :command==CAT_STOP?"Nothing is playing":command==CAT_SEEK?"Can't jump in this song now":command_failed(command)?command_failed(command):SOMETHING_WRONG;
    if(!strcmp(e,"catalog_terminal")) return PRODUCT_NAME " can't browse\nright now. Try again later";
    if(!strcmp(e,"queue_disabled")||!strcmp(e,"queue_unavailable"))
        return command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS?"Skipping isn't available\nright now":command==CAT_SAVE?"Liked Songs isn't available\nright now"
            :command_failed(command)?command_failed(command):"Not available right now";
    if(!strcmp(e,"pairing_unavailable")) return "Couldn't get a sign-in code";
    if(!strcmp(e,"authorization_not_cancelable")) return "Sign-in is finishing.\nPlease wait";
    if(!strcmp(e,"authorization_failed")) return "Sign-in didn't work. Try again";
    if(!strcmp(e,"vault_failed")) return "Couldn't save your sign-in";
    if(!strcmp(e,"vault_unconfirmed")) return "Your sign-in may not be saved";
    if(!strcmp(e,"logout_failed")) return "Couldn't sign out. Try again";
    if(!strcmp(e,"library_unavailable")) return root_kind==ROOT_SEARCH&&view==VIEW_LIST?"Couldn't search right now":"Couldn't load your library";
    if(!strcmp(e,"library_changed")) return "Your library changed.\nReload to continue";
    if(!strcmp(e,"library_limit")) return "Browsing limit reached.\nGo back or reload";
    if(!strcmp(e,"invalid_request")||!strcmp(e,"unsupported_version"))
        return browse||command==CAT_STATUS?PRODUCT_NAME " can't browse\nyour library yet":PRODUCT_NAME " can't do that yet";
    if(!strcmp(e,"radio_unavailable")) return "Autoplay isn't available";
    if(!strcmp(e,"queue_limit")) return "Queue limit reached";
    if(!strcmp(e,"save_forbidden")) return "This account can't change\nLiked Songs here";
    if(!strcmp(e,"save_unavailable")) return "Couldn't update Liked Songs";
    if(!strcmp(e,"save_unconfirmed")) return "Liked Songs may not\nhave updated";
    if(!strcmp(e,"track_unavailable")) return "This song isn't available";
    if(!strcmp(e,"pagination_unqualified")) return "More results unavailable";
    if(!strcmp(e,"invalid_query")) return "Use a shorter search";
    if(!strcmp(e,"not_recovering")) return command==CAT_RECOVERY_RETRY?"Still connecting to Spotify...":"Spotify is connected";
    /* a known code with no meaning of its own (operation_failed, invalid_parameters, a diagnostic or artwork code) */
    if(known_code(e)&&command_failed(command)) return command_failed(command);
    return SOMETHING_WRONG;
}
/* a state error under a list (the catalog's own error, or the refusal of the list's last request) */
static const char *message(const char *error) {
    return refusal_message(root_kind==ROOT_LIKED&&!filtering?CAT_SAVED_TRACKS:root_kind==ROOT_SEARCH&&!search_lib?CAT_SEARCH:CAT_LIBRARY_PLAYLISTS,error);
}
static void clear_code(void) {
    volatile unsigned char *value=(volatile unsigned char*)shown_code;
    for(size_t i=0;i<sizeof shown_code;i++) value[i]=0;
    cat_clear_pairing(&client);
    if(auth_code&&lv_obj_is_valid(auth_code)) lv_label_set_text_static(auth_code,shown_code);
}
/* v8.7: why native refused the saved sign-in and stayed up signed out (credentials_refused, premium_required,
 * client_banned, authentication_failed), or logout_failed when erasing a sign-in failed. Read from the last STATUS
 * (also through a brief poll miss); NULL otherwise. */
static const char *refusal(void) {
    static const char *const reasons[]={"credentials_refused","premium_required","client_banned","authentication_failed","logout_failed"};
    const cat_state *s=&client.state;
    if(s->grant_present||s->busy||s->reconnecting) return NULL;
    bool signed_out=!strcmp(s->phase,"signed_out");
    for(unsigned i=0;i<sizeof reasons/sizeof *reasons;i++)
        if(!strcmp(s->error,reasons[i])) return signed_out||!strcmp(reasons[i],"logout_failed")?reasons[i]:NULL;
    return NULL;
}
/* the saved sign-in failed to save or may not be saved: native keeps it, refused (vault_failed / vault_unconfirmed) */
static bool vault_trouble(void) {
    const cat_state *s=&client.state;
    return !s->grant_present&&!s->busy&&!s->reconnecting&&(!strcmp(s->error,"vault_failed")||!strcmp(s->error,"vault_unconfirmed")
        ||!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->authorization.phase,"save_unconfirmed"));
}
/* native admits Authorize (erase, then pair) and Logout (erase) on a refused or unsaved sign-in: after a refusal reason
 * (only an opted-in STATUS to an auth_recovery native carries one), and in the vault states when INFO advertised it */
static bool erasable(void) {
    return refusal()||(client.auth_recovery_capable&&vault_trouble());
}
static bool can_enroll(void) {
    const cat_state *s=&client.state;
    if(!visible||!valid||!client.native_pinned||s->busy||s->grant_present||logout_pending) return false;
    if(!strcmp(s->phase,"signed_out")||!strcmp(s->phase,"canceled")||!strcmp(s->phase,"expired")||!strcmp(s->phase,"denied")) return true;
    if(!strcmp(s->error,"setup_required")) return true;   /* native admits a new sign-in there */
    if(erasable()) return true;
    return !strcmp(s->phase,"error")&&s->authorization.id&&!strcmp(s->error,"authorization_failed");
}
/* Logout without a grant: native erases the refused or unsaved sign-in */
static bool can_erase_logout(void) {
    return visible&&valid&&client.native_pinned&&!logout_pending&&!client.state.busy&&erasable()
        &&(!cat_busy(&client)||poll_command(client.command));
}
/* Signed out on an error a new sign-in cannot clear (the saved sign-in failed to save or verify, an operation failed):
 * the only way on is to restart Spotify's sign-in, recovery_retry (v8.6) or else authorize. Native may refuse both
 * until the service itself restarts; the screen then says to restart the DISC. */
static bool signin_error(void) {
    const cat_state *s=&client.state;
    if(!valid||s->grant_present||s->reconnecting||logout_pending) return false;
    if(!strcmp(s->phase,"recovering")||!strcmp(s->phase,"signing_out")||!strcmp(s->authorization.phase,"awaiting_user")) return false;
    return !strcmp(s->phase,"error")||!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->authorization.phase,"save_unconfirmed")||s->error[0];
}
static bool can_restart(void) {
    bool ok=visible&&signin_error()&&!can_enroll()&&client.native_pinned&&!client.state.busy&&(!cat_busy(&client)||poll_command(client.command));
    /* after native refused, the same button restarts the service: once a minute */
    return ok&&(!restart_refused||!service_restart_available()||trouble_restart_ready(&restart_job,sp_now_ms()));
}
static bool can_cancel_auth(void) {
    return visible&&valid&&client.native_pinned&&!client.state.grant_present&&client.state.authorization.id
        &&client.state.authorization.cancelable&&(!cat_busy(&client)||poll_command(client.command)||client.command==CAT_PAIRING);
}
static bool awaiting_code(void) {
    return valid&&!client.state.grant_present&&!strcmp(client.state.authorization.phase,"awaiting_user")
        &&client.state.authorization.cancelable&&client.state.authorization.remaining_ms;
}
static void forget_code_attempt(void) {
    clear_code();code_fetched=false;code_attempt=code_deadline=0;code_instance[0]=0;code_failures=0;code_retry_at=0;
}
/* the next automatic pair-code fetch after n failed ones: 2, 4, 8, then every 15 s */
static uint64_t pair_backoff(unsigned n) { return n<=1?2000u:n==2?4000u:n==3?8000u:15000u; }
static void pair_failed(uint64_t now) { code_fetched=false;code_failures++;code_retry_at=now+pair_backoff(code_failures); }
/* the pair code could not be fetched and none shows: the screen says so and offers Try again */
static bool pair_trouble(void) { return awaiting_code()&&code_failures&&!shown_code[0]; }
static bool can_retry_code(void) {
    return visible&&pair_trouble()&&client.native_pinned&&(!cat_busy(&client)||poll_command(client.command));
}
static void update_deadline(uint64_t now) {
    const cat_authorization *a=&client.state.authorization;
    if(!awaiting_code()) { forget_code_attempt();return; }
    if(code_attempt!=a->id||strcmp(code_instance,client.native_instance)) {
        clear_code();code_fetched=false;code_attempt=a->id;snprintf(code_instance,sizeof code_instance,"%s",client.native_instance);code_deadline=0;
        code_failures=0;code_retry_at=0;
    }
    if(client.request_started>UINT64_MAX-a->remaining_ms) { clear_code();code_fetched=true;code_deadline=0;return; }
    uint64_t candidate=client.request_started+a->remaining_ms;
    if(!code_deadline||candidate<code_deadline) code_deadline=candidate;
    if(now>=code_deadline) { clear_code();code_fetched=true; }
}
static void forget_now(void) {
    now_known=now_accepted=now_bound=false;now_before=now_generation=0;
    now_track[0]=now_by[0]=now_instance[0]=0;
}
static bool playback_active(const cat_playback *p) {
    return p->load_pending||!strcmp(p->phase,"loading")||!strcmp(p->phase,"playing")||!strcmp(p->phase,"paused")||!strcmp(p->phase,"ended");
}
static bool playback_failed(void) {
    const cat_state *s=&client.state;
    return s->playback.failed||!strcmp(s->playback.phase,"failed")||!strcmp(s->error,"playback_failed");
}
/* The rest of the screen, in dependency order (one translation unit, so the parts share the state above):
 *   queue.c      native queue view, next/previous, the armed-progression hold
 *   ownership.c  who owns audio: Home/Quick Settings transport, local hand-off, the release protocol
 *   artwork.c    exact-binding artwork cache and the worker schedule
 *   render.c     every view drawn from the current client state
 *   commands.c   requests, replies, taps and navigation
 *   build.c      the LVGL tree
 *   settings.c   the Settings page and its small file
 *   lyrics.c     the lyrics view */
#include "spotify/queue.c"
#include "spotify/ownership.c"
#include "spotify/artwork.c"
#include "spotify/render.c"
#include "spotify/commands.c"
#include "spotify/build.c"
#include "spotify/settings.c"
#include "spotify/lyrics.c"
#include "spotify_keyboard.c"
/* A theme's styling pass (kit_pass, before every redraw) restyles what it classifies: the white Search field is a
 * KIT_ROW to it and a flat-list theme clears its fill, a pixel theme swaps every face. The Spotify screen styles
 * itself, so the root and every descendant are marked kept; the tree is complete after construction (art images
 * included) and is marked again whenever the screen is shown. */
static void keep_spotify_styles(lv_obj_t *object) {
    if(!object) return;
    kit_keep(object);
    for(uint32_t i=0;i<lv_obj_get_child_count(object);i++) keep_spotify_styles(lv_obj_get_child(object,(int32_t)i));
}
void spotify_catalog_create(lv_obj_t *root) {
    if(timer) { lv_timer_delete(timer); cat_cancel(&client); }
    memset(row_images,0,sizeof row_images);now_image=now_glyph=card_image=card_note=now_backdrop=NULL;art_forget();art_in_list=art_np=art_home=false;
    cat_init(&client);auth_code=NULL;settings_load();
    memset(shown_code,0,sizeof shown_code);forget_code_attempt();restart_refused=restart_sent=false;
    visible=valid=rendered=ever_valid=screen_off=false;invalid_since=0;memset(&link_trouble,0,sizeof link_trouble);   /* restart_job survives: its child is reaped */
     query[0]=0; logout_pending=false;control_wait=CAT_STATUS;control_generation=control_deadline=0;
    view=playing_return=VIEW_HOME;root_kind=ROOT_LIKED;sheet=SHEET_NONE;forget_now();memset(&sw,0,sizeof sw);filtering=false;filter_query[0]=0;
    last_library=CAT_STATUS;list_refusal[0]=0;
    clear_page();
    /* screenmgr gave the root the theme canvas and maybe a dot-grid texture: Spotify is plain black */
    lv_obj_set_style_bg_color(root,sp(SP_BG),0);lv_obj_set_style_bg_opa(root,LV_OPA_COVER,0);theme_screen_solid(root);
    panel=lv_obj_create(root); lv_obj_remove_style_all(panel); lv_obj_set_pos(panel,0,0); lv_obj_set_size(panel,360,360);
    lv_obj_clear_flag(panel,LV_OBJ_FLAG_SCROLLABLE); lv_obj_add_flag(panel,LV_OBJ_FLAG_HIDDEN);
    build_home(panel);
    build_list(panel);
    build_playing(panel);
    build_lyrics(panel);
    build_settings(panel);
    build_auth(panel);
    build_header(panel);
    build_sheets(panel);
    keyboard_build(panel);
    build_toast(panel);   /* last: above the sheets and the keyboard */
    ui_toast_route(spotify_toast);
    owner_seen=home_spotify=pub_shown=false;pinned_instance[0]=0;memset(&rel,0,sizeof rel);memset(&lp,0,sizeof lp);
    /* the one status loop starts now and never pauses: hidden, it polls every 5 s */
    last_poll=0;timer=lv_timer_create(tick,1000,NULL); render();
    keep_spotify_styles(root);
}
void spotify_catalog_visibility(bool value) {
    if(visible==value) return;
    visible=value;
    /* Hiding drops what only the screen shows (pair code, artwork, sheets, a row switch or local pause tied to
     * a visible list) but keeps the status loop, a playback control in flight and a local hand-off: their
     * completion is observed from native, not from the screen. */
    if(!value) {
        keyboard_close();art_stop();sheet=SHEET_NONE;cancel_switch(NULL);local_pause_cancel(NULL);hide_page();forget_code_attempt();
        if(cat_busy(&client)&&client.command==CAT_PAIRING) cat_cancel(&client);
        back_pending.active=false;toast_hide(NULL);lv_obj_add_flag(panel,LV_OBJ_FLAG_HIDDEN);if(!cat_busy(&client)) lv_timer_set_period(timer,tick_period());
    }
    /* Shown (opened, or woken from panel-off): the last valid state stays on the glass while the status loop, which kept
     * polling while hidden, asks again at once. Nothing resets to "Connecting to Spotify": only a miss that lasts the
     * same 2 s as any other (render) shows the connecting screen. */
    else { keep_spotify_styles(lv_obj_get_parent(panel)); lv_obj_remove_flag(panel,LV_OBJ_FLAG_HIDDEN); last_poll=sp_now_ms(); begin(CAT_STATUS,NULL,0,0,0); }
    render();
}
void spotify_catalog_dimmed(bool value) {
    if(!panel||dimmed==value) return;
    dimmed=value;
    if(value) { peek_stop();kb_caret_stop(); } else if(spotify_keyboard_active()) kb_caret_restart();
    render();
}
/* main.c's panel state, every loop (spotify.c): with the panel off the status loop slows to 5 s (Home, Quick Settings
 * and the hand-off still read it); waking polls at once so the first lit frame is current */
void spotify_catalog_screen_off(bool off) {
    if(!timer||screen_off==off) return;
    screen_off=off;
    if(cat_busy(&client)) return;   /* the reply in flight sets the next period */
    if(!off) { last_poll=sp_now_ms();begin(CAT_STATUS,NULL,0,0,0); }
    else lv_timer_set_period(timer,tick_period());
}

#ifndef DISKOS_HOST
/* the artwork worker joins this translation unit: the pinned Makefile's source list is not edited */
#include "spotify_art.c"
#endif
