/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotify_catalog.h"
#include "spotify_paths.h"
#include "catalog_ipc.h"
#include "spotify_ipc.h"
#include "screens.h"
#include "theme.h"
#include "theme_kit.h"
#include "spotify_art.h"
#include "spotify_brand_icon.h"
#include "spotify_keyboard.h"
#if __has_include("disc_version.h")
#include "disc_version.h"   /* generated at build time; never committed */
#endif
#ifndef DISC_SPOTIFY_VERSION
#define DISC_SPOTIFY_VERSION "dev"
#endif
#include <stdio.h>
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>

/* PHYSICALLY CIRCULAR 360x360 GLASS. Anything outside the chord is invisible and untappable. Every
 * touch target clears the circle by at least 8 px, text by 6 px; tests/geometry_test.c measures the
 * built objects. Screen coordinates throughout (the panel covers the whole glass).
 * Rects follow circular-experience/touch-geometry.md (H1/H2, L*, B*, P*, N*, C*, A*). */
#define BACK_X 84       /* own header: the kit Back at 72,24 has its top-left corner off the glass */
#define BACK_Y 34
#define COL_X 52        /* the one scroller: 52..308 x 88..296, corners clear by 9.6 px */
#define COL_Y 88
#define COL_W 256
#define COL_H 208
#define ROW_H 58        /* 3 whole rows and a peek; the swipe guard drops a tap after 16 px */
#define PAGE_H 44
#define HEAD_H 52

/* Spotify's own palette. Like the real app this screen does not follow the system theme, so these are
 * brand constants, not theme roles: green #1ED760 from the official logo asset; the canvas is pure black because the
 * guidelines allow the green icon only on black or white; the greys and the error pink are design choices
 * (circular-experience/DESIGN.md section 1). */
enum { SP_BG=0x000000, SP_SURFACE=0x1F1F1F, SP_RAISED=0x2A2A2A, SP_PRESSED=0x3E3E3E, SP_TEXT=0xFFFFFF,
       SP_TEXT2=0xB3B3B3, SP_GREEN=0x1ED760, SP_INK=0x000000, SP_DANGER=0xF3727F, SP_LIKED_A=0x450AF5, SP_LIKED_B=0x8E8CE8 };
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
typedef enum { VIEW_HOME, VIEW_LIST, VIEW_PLAYING } spotify_view;
typedef enum { ROOT_LIKED, ROOT_SEARCH, ROOT_ALBUMS, ROOT_PLAYLISTS, ROOT_RECENT } list_root;
typedef enum { SHEET_NONE, SHEET_ACCOUNT, SHEET_CONFIRM } sheet_state;

static cat_client client;
static bool logout_pending;
static lv_obj_t *playback_label, *pause_button, *resume_button, *stop_button, *prev_button, *next_button;
static cat_command control_wait=CAT_STATUS;
/* the read-only polls: STATUS and, from a queue-capable native, the queue view chained after it */
static bool poll_command(cat_command command) { return command==CAT_STATUS||command==CAT_QUEUE_STATUS; }
static uint64_t control_generation, control_deadline;
static lv_timer_t *timer;
static lv_obj_t *panel, *back_button, *header_logo;
/* Home */
static lv_obj_t *home, *home_search, *home_hint, *home_liked, *home_albums, *home_playlists, *home_recent, *home_account;
static lv_obj_t *home_card, *card_title, *card_artist, *card_toggle, *card_glyph, *card_note, *card_image, *home_idle, *idle_title, *idle_note;
/* list column */
static lv_obj_t *list, *list_head, *head_title, *head_sub, *query_row, *query_label, *range_label, *note_label;
static lv_obj_t *head_cover, *head_image, *head_glyph, *head_play, *head_shuffle;   /* album/playlist header */
static bool head_cover_wanted(void);
static void shuffle_after_step(uint64_t now);
static lv_obj_t *retry_row, *previous, *state_card, *state_label, *state_button, *state_button_label, *next, *footer_label;
static lv_obj_t *rows[CAT_PAGE_MAX], *row_glyphs[CAT_PAGE_MAX], *titles[CAT_PAGE_MAX], *subtitles[CAT_PAGE_MAX], *chevrons[CAT_PAGE_MAX], *row_images[CAT_PAGE_MAX];
static lv_obj_t *pill, *pill_text, *fade_top, *fade_bottom;
/* Now Playing */
static lv_obj_t *now_panel, *now_collapse, *now_collapse_label, *now_title, *now_artist, *now_state, *now_list, *now_back, *now_retry;
static lv_obj_t *now_glyph, *now_image, *now_ring, *now_time, *shuffle_button, *shuffle_dot, *repeat_button, *repeat_dot, *repeat_one, *like_button, *like_glyph;
/* sheets, sign-in */
static lv_obj_t *sheet_panel, *sheet_account, *sheet_confirm, *account_signout, *confirm_signout;
static lv_obj_t *recovery_stop, *recovery_signout;
static lv_obj_t *auth_panel, *auth_title, *auth_hint, *auth_code_box, *auth_code, *auth_time, *sign_in, *cancel_auth;
static char shown_code[35], code_instance[33];
static uint64_t code_attempt, code_deadline;
static bool code_fetched;
static void begin(cat_command command,const char *text,uint32_t offset,uint64_t generation,unsigned index);
static void ownership_step(int result,uint64_t now);
static void release_cancel(const char *why);
static bool queue_holds(void);
static bool queue_hold_latch;   /* set/cleared only by a fresh queue view; see queue_holds() */
static void render(void);
static void home_tiles(bool four);
/* the round search keyboard (spotify_keyboard.c, #included below the construction helpers) */
static void keyboard_build(lv_obj_t *root);
static void keyboard_open(const char *initial,void (*done)(const char *value));
static bool keyboard_close(void);
static void keyboard_sync(void);
static void keyboard_remember(const char *value);
static void keyboard_forget(void);
static char query[97];
static uint64_t last_poll, rendered_generation, invalid_since;
static bool visible, valid, rendered, ever_valid;
static bool page_visible;
static spotify_view view=VIEW_HOME, playing_return=VIEW_HOME;
static uint64_t open_grace;       /* Now Playing was opened before its state arrived: keep it until this deadline */
static list_root root_kind=ROOT_LIKED;
/* v8.2: this search opened native's categorized root (Top tracks / Artists / Albums / Playlists), browsed like the
 * library; false: the track-only search of an older native. Chosen from INFO when the search (re)starts. */
static bool search_lib;
static sheet_state sheet;
static int peek=-1;               /* the row whose title scrolls after a long press */
/* library navigation the user last asked for, so Retry repeats it with the current generation */
static cat_command last_library=CAT_STATUS;
static unsigned last_library_index;
static char pending_title[129], pending_kind[10], list_refusal[48];
/* Now Playing identity: only the row this UI selected, kept while the playback that Select
 * started is the one native reports. The wire has no track identity or position. */
static char now_track[129], now_by[97], now_instance[33];
static const char *now_from;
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
static char held_title[129], held_artist[97], held_source[32];   /* Now Playing's last named track, kept across a step */
static bool user_scroll;   /* the current list scroll began under a finger */
static int page_direction;   /* the last page turn: +1 forward, -1 back; where the next window is scrolled to */
static void clear_page(void) {
    page_visible=false;rendered=false;rendered_generation=0;peek=-1;
    memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);
}
static bool library_command(cat_command command) {
    return (command>=CAT_LIBRARY_PLAYLISTS&&command<=CAT_LIBRARY_BACK)||command==CAT_LIBRARY_RECENT||command==CAT_SEARCH_CATEGORIES;
}
static bool catalog_request(void) {
    return cat_busy(&client)&&(client.command==CAT_SEARCH||client.command==CAT_SAVED_TRACKS||library_command(client.command));
}

static void enabled(lv_obj_t *object,bool value) {
    if(value) lv_obj_remove_state(object,LV_STATE_DISABLED); else lv_obj_add_state(object,LV_STATE_DISABLED);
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
static bool can_act(void) {
    return visible&&valid&&!logout_pending&&control_wait==CAT_STATUS&&!client.state.playback.control_pending&&client.state.grant_present&&!client.state.load_queued&&!client.state.busy&&(!cat_busy(&client)||poll_command(client.command));
}
#ifdef DISKOS_HOST
/* Read-only host fixture seam: observe the same pinned state the actual widget
 * uses for command generations. It cannot refresh state or issue a command. */
bool spotify_catalog_playback_snapshot(cat_playback *out) {
    if(!out||!visible||!valid||!client.native_pinned) return false;
    *out=client.state.playback;
    return true;
}
#endif
static bool can_interrupt(void) {
    return valid&&!logout_pending&&control_wait==CAT_STATUS&&!client.state.playback.control_pending
        &&client.state.grant_present&&client.native_pinned
        &&(!strcmp(client.state.authorization.phase,"complete"))
        &&(!cat_busy(&client)||poll_command(client.command)||catalog_request());
}
static bool recovering(void) {
    const cat_state *s=&client.state;
    return valid&&!strcmp(s->phase,"recovering")&&!s->grant_present&&!s->error[0]
        &&!strcmp(s->authorization.phase,"idle")&&!s->authorization.phone_url[0];
}
static bool can_recovery_interrupt(void) {
    return recovering()&&client.native_pinned&&!logout_pending
        &&(!cat_busy(&client)||poll_command(client.command));
}
static bool can_logout(void) {
    return can_interrupt()||can_recovery_interrupt();
}
static bool can_control(cat_command command) {
    const cat_playback *p=&client.state.playback;
    if(command==CAT_STOP&&recovering()) return can_recovery_interrupt()&&control_wait==CAT_STATUS;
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
/* the open list is browsed through native's library windows (Next/Previous/Back/Open), not offset paging */
static bool library_root(void) { return root_kind==ROOT_ALBUMS||root_kind==ROOT_PLAYLISTS||root_kind==ROOT_RECENT||(root_kind==ROOT_SEARCH&&search_lib); }
/* entries to open (playlists, albums, search, artists, artist, recent), not tracks to select */
static bool containers(void) { return cat_library_is_container(library()); }
static bool view_is(const char *name) { return !strcmp(library()->view,name); }
/* the empty search field says what a search finds: categories only from a native that advertises them */
static const char *search_hint(void) { return client.search_categories_capable?"Songs and artists":"Search songs"; }
/* Which root request the library window on file answers. Native keeps its last good window while a later request
 * loads, fails or is refused, and one browser serves every root, so a view name alone cannot tell a search's Albums
 * category from the saved albums, or one query's results from the next. A window belongs to the open list only after
 * this UI's own root request for it (this list, this query, this native instance) was admitted and the first state
 * that settled it (not busy, at or after the admitted generation; native commits at that generation, and no other
 * catalog request can be sent while it loads) showed the root's view without an error. Open/Next/Previous/Back from
 * an owned window keep it; a new root request, another instance, sign-out or a settled state with no library drop it. */
static struct {
    bool owned, waiting, admitted;
    list_root root;
    cat_command command;
    uint64_t generation;
    char query[97], instance[33];
} window_owner;
static bool root_command(cat_command command) {
    return command==CAT_LIBRARY_ALBUMS||command==CAT_LIBRARY_PLAYLISTS||command==CAT_LIBRARY_RECENT||command==CAT_SEARCH_CATEGORIES;
}
static const char *root_view(list_root root) {
    return root==ROOT_ALBUMS?"albums":root==ROOT_PLAYLISTS?"playlists":root==ROOT_RECENT?"recent":"search";
}
static bool window_owned(void);
/* A root request is going out: whatever was on file no longer belongs to the list, unless it is this same list's own
 * window (a reload or Retry of the owned root, the same query): kept while loading, failing or refused, it is still
 * this list's family. A success replaces it with the new root window either way. */
static void owner_expect(cat_command command) {
    bool keep=window_owned();
    memset(&window_owner,0,sizeof window_owner);
    window_owner.owned=keep;window_owner.waiting=true;window_owner.command=command;window_owner.root=root_kind;
    if(command==CAT_SEARCH_CATEGORIES) snprintf(window_owner.query,sizeof window_owner.query,"%s",query);
    snprintf(window_owner.instance,sizeof window_owner.instance,"%s",client.native_instance);
}
/* the reply to that request: only an admission on the same instance names the generation its window will carry */
static void owner_reply(cat_command command,int result) {
    if(!window_owner.waiting||command!=window_owner.command) return;
    window_owner.waiting=false;
    if(result>0&&client.ok&&client.accepted&&!strcmp(window_owner.instance,client.native_instance)) {
        window_owner.admitted=true;window_owner.generation=client.state.generation;
    }
}
/* every state reply: settle an admission once, drop on a mismatch */
static void owner_step(void) {
    const cat_state *s=&client.state;
    if(!valid) return;
    if(strcmp(window_owner.instance,client.native_instance)) { window_owner.owned=window_owner.admitted=false;return; }
    if(!s->library.present&&!s->busy) window_owner.owned=false;
    if(!window_owner.admitted) return;
    if(s->generation<window_owner.generation) { window_owner.admitted=false;return; }
    if(s->busy) return;
    window_owner.admitted=false;
    if(!s->error[0]&&s->library.present&&!strcmp(s->library.view,root_view(window_owner.root))) window_owner.owned=true;
}
static bool window_owned(void) {
    return window_owner.owned&&window_owner.root==root_kind&&!strcmp(window_owner.instance,client.native_instance)
        &&(root_kind!=ROOT_SEARCH||!strcmp(window_owner.query,query));
}
/* the state belongs to the list the user opened: never show one list's rows under another's title */
static bool family_ok(void) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(root_kind==ROOT_LIKED) return !l->present&&!s->query[0];
    if(root_kind==ROOT_SEARCH&&!search_lib) return !l->present&&s->query[0]&&!strcmp(s->query,query);   /* this query's results */
    if(!l->present||!window_owned()) return false;
    if(root_kind==ROOT_SEARCH) return !view_is("recent")&&!view_is("track");   /* every view reachable from a search */
    if(root_kind==ROOT_RECENT) return view_is("recent")||view_is("track");
    return root_kind==ROOT_ALBUMS?(view_is("albums")||view_is("album")):(view_is("playlists")||view_is("playlist"));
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
    if(value) lv_obj_add_flag(object,LV_OBJ_FLAG_HIDDEN); else lv_obj_remove_flag(object,LV_OBJ_FLAG_HIDDEN);
}
static const char *socket_path(void) {
    const char *path=getenv("DISC_SPOTIFY_CATALOG");
    return path&&*path?path:DISC_SPOTIFY_CATALOG_SOCKET;
}
static const char *message(const char *error) {
    if(!strcmp(error,"stale_selection")||!strcmp(error,"stale_catalog")||!strcmp(error,"invalid_page")) return "This list changed. Try again";
    if(!strcmp(error,"stale_playback")) return "Playback changed. Tap again";
    if(!strcmp(error,"busy")) return "Please wait";
    if(!strcmp(error,"playback_busy")) return "Stop the current track first";
    if(!strcmp(error,"pagination_unqualified")) return "More results unavailable";
    if(!strcmp(error,"playback_failed")) return "Couldn't play this track";
    if(!strcmp(error,"vault_failed")) return "Saved sign-in needs recovery";
    if(!strcmp(error,"library_unavailable")) return "Couldn't load your library";
    if(!strcmp(error,"library_changed")) return "Your library changed.\nReload to continue";
    if(!strcmp(error,"library_limit")) return "Browsing limit reached.\nGo back or reload";
    if(!strcmp(error,"invalid_request")) return "This Spotify service can't\nbrowse your library yet";
    return "Catalog unavailable. Try again";
}
/* a library error in the words of the open list: a search's results and Recently played are not "your library" */
static const char *list_message(const char *error) {
    bool unavailable=!strcmp(error,"library_unavailable"),changed=!strcmp(error,"library_changed");
    if(root_kind==ROOT_SEARCH) {
        if(unavailable) return "Couldn't load search results";
        if(changed) return "Search results changed.\nSearch again to continue";
        if(!strcmp(error,"invalid_request")) return "This Spotify service can't\nsearch this way yet";
    }
    if(root_kind==ROOT_RECENT) {
        if(unavailable) return "Couldn't load\nrecently played";
        if(changed) return "Recently played changed.\nReload to continue";
    }
    return message(error);
}
static void clear_code(void) {
    volatile unsigned char *value=(volatile unsigned char*)shown_code;
    for(size_t i=0;i<sizeof shown_code;i++) value[i]=0;
    cat_clear_pairing(&client);
    if(auth_code&&lv_obj_is_valid(auth_code)) lv_label_set_text_static(auth_code,shown_code);
}
static bool can_enroll(void) {
    const cat_state *s=&client.state;
    if(!visible||!valid||!client.native_pinned||s->busy||s->grant_present||logout_pending) return false;
    if(!strcmp(s->phase,"signed_out")||!strcmp(s->phase,"canceled")||!strcmp(s->phase,"expired")||!strcmp(s->phase,"denied")) return true;
    return !strcmp(s->phase,"error")&&s->authorization.id&&!strcmp(s->error,"authorization_failed");
}
static bool can_cancel_auth(void) {
    return visible&&valid&&client.native_pinned&&!client.state.grant_present&&client.state.authorization.id
        &&client.state.authorization.cancelable&&(!cat_busy(&client)||poll_command(client.command));
}
static bool awaiting_code(void) {
    return valid&&!client.state.grant_present&&!strcmp(client.state.authorization.phase,"awaiting_user")
        &&client.state.authorization.cancelable&&client.state.authorization.remaining_ms;
}
static void update_deadline(uint64_t now) {
    const cat_authorization *a=&client.state.authorization;
    if(!awaiting_code()) { clear_code();code_fetched=false;code_attempt=0;code_deadline=0;code_instance[0]=0;return; }
    if(code_attempt!=a->id||strcmp(code_instance,client.native_instance)) {
        clear_code();code_fetched=false;code_attempt=a->id;snprintf(code_instance,sizeof code_instance,"%s",client.native_instance);code_deadline=0;
    }
    if(client.request_started>UINT64_MAX-a->remaining_ms) { clear_code();code_fetched=true;code_deadline=0;return; }
    uint64_t candidate=client.request_started+a->remaining_ms;
    if(!code_deadline||candidate<code_deadline) code_deadline=candidate;
    if(now>=code_deadline) { clear_code();code_fetched=true; }
}
static void forget_now(void) {
    now_known=now_accepted=now_bound=false;now_before=now_generation=0;
    now_track[0]=now_by[0]=now_instance[0]=0;now_from=NULL;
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
 *   build.c      the LVGL tree */
#include "spotify/queue.c"
#include "spotify/ownership.c"
#include "spotify/artwork.c"
#include "spotify/render.c"
#include "spotify/commands.c"
#include "spotify/build.c"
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
    memset(row_images,0,sizeof row_images);now_image=now_glyph=card_image=card_note=NULL;art_forget();art_in_list=art_np=art_home=false;
    cat_init(&client);auth_code=NULL;
    memset(shown_code,0,sizeof shown_code);code_instance[0]=0;code_attempt=code_deadline=0;code_fetched=false;
    visible=valid=rendered=ever_valid=false;invalid_since=0; query[0]=0; logout_pending=false;control_wait=CAT_STATUS;control_generation=control_deadline=0;
    view=playing_return=VIEW_HOME;root_kind=ROOT_LIKED;sheet=SHEET_NONE;forget_now();memset(&sw,0,sizeof sw);
    last_library=CAT_STATUS;pending_title[0]=pending_kind[0]=list_refusal[0]=0;search_lib=false;memset(&window_owner,0,sizeof window_owner);
    clear_page();
    /* screenmgr gave the root the theme canvas and maybe a dot-grid texture: Spotify is plain black */
    lv_obj_set_style_bg_color(root,sp(SP_BG),0);lv_obj_set_style_bg_opa(root,LV_OPA_COVER,0);theme_screen_solid(root);
    panel=lv_obj_create(root); lv_obj_remove_style_all(panel); lv_obj_set_pos(panel,0,0); lv_obj_set_size(panel,360,360);
    lv_obj_clear_flag(panel,LV_OBJ_FLAG_SCROLLABLE); lv_obj_add_flag(panel,LV_OBJ_FLAG_HIDDEN);
    build_home(panel);
    build_list(panel);
    build_playing(panel);
    build_auth(panel);
    build_header(panel);
    build_sheets(panel);
    keyboard_build(panel);
    owner_seen=home_spotify=pub_shown=false;pinned_instance[0]=0;memset(&rel,0,sizeof rel);memset(&lp,0,sizeof lp);
    /* the one status loop starts now and never pauses: hidden, it polls every second */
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
        keyboard_close();art_stop();sheet=SHEET_NONE;cancel_switch(NULL);local_pause_cancel(NULL);clear_page();clear_code();code_fetched=false;code_attempt=code_deadline=0;code_instance[0]=0;
        if(cat_busy(&client)&&client.command==CAT_PAIRING) cat_cancel(&client);
        lv_obj_add_flag(panel,LV_OBJ_FLAG_HIDDEN);lv_timer_set_period(timer,1000);
    }
    else { keep_spotify_styles(lv_obj_get_parent(panel));valid=ever_valid=false;invalid_since=0; lv_obj_remove_flag(panel,LV_OBJ_FLAG_HIDDEN); last_poll=sp_now_ms(); begin(CAT_STATUS,NULL,0,0,0); }
    render();
}

#ifndef DISKOS_HOST
/* the artwork worker joins this translation unit: the pinned Makefile's source list is not edited */
#include "spotify_art.c"
#endif
