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
typedef enum { ROOT_LIKED, ROOT_SEARCH, ROOT_ALBUMS, ROOT_PLAYLISTS } list_root;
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
static lv_obj_t *home, *home_search, *home_liked, *home_albums, *home_playlists, *home_account;
static lv_obj_t *home_card, *card_title, *card_artist, *card_toggle, *card_glyph, *card_note, *card_image, *home_idle, *idle_title, *idle_note;
/* list column */
static lv_obj_t *list, *list_head, *head_title, *head_sub, *query_row, *query_label, *range_label, *note_label;
static lv_obj_t *retry_row, *previous, *state_card, *state_label, *state_button, *state_button_label, *next, *footer_label;
static lv_obj_t *rows[5], *row_glyphs[5], *titles[5], *subtitles[5], *chevrons[5], *row_images[5];
static lv_obj_t *pill, *pill_text, *fade_top, *fade_bottom;
/* Now Playing */
static lv_obj_t *now_panel, *now_collapse, *now_collapse_label, *now_title, *now_artist, *now_state, *now_list, *now_back, *now_retry;
static lv_obj_t *now_glyph, *now_image, *now_ring, *now_time;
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
static sheet_state sheet;
static int peek=-1;               /* the row whose title scrolls after a long press */
/* library navigation the user last asked for, so Retry repeats it with the current generation */
static cat_command last_library=CAT_STATUS;
static unsigned last_library_index;
static char pending_title[129], list_refusal[48];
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
static catalog_gesture row_gestures[5], page_gestures[2];
static void clear_page(void) {
    page_visible=false;rendered=false;rendered_generation=0;peek=-1;
    memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);
}
static bool library_command(cat_command command) { return command>=CAT_LIBRARY_PLAYLISTS&&command<=CAT_LIBRARY_BACK; }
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
static bool library_root(void) { return root_kind==ROOT_ALBUMS||root_kind==ROOT_PLAYLISTS; }
static bool containers(void) {
    const cat_library *l=library();
    return l->present&&(!strcmp(l->view,"playlists")||!strcmp(l->view,"albums"));
}
/* the state belongs to the list the user opened: never show one list's rows under another's title */
static bool family_ok(void) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(root_kind==ROOT_LIKED) return !l->present&&!s->query[0];
    if(root_kind==ROOT_SEARCH) return !l->present&&s->query[0];
    if(!l->present) return false;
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
    return s->paging_qualified&&!s->error[0]&&(forward?(s->has_more&&s->offset<=UINT32_MAX-5):s->offset>=5);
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
/* ---------------- native playback queue (spotify-queue/CONTRACT.md) ----------------
 * Only from a native whose INFO advertised capabilities.queue=1. The view is native's, for this INFO instance; its
 * current title/artist name the playback generation it reports and nothing else (never the browser rows). A next or
 * previous is one fenced command with the current PLAYBACK generation; accepted means queued, never Playing. */
static cat_command queue_wait=CAT_STATUS;   /* a next/previous sent and not yet settled */
static bool queue_send(cat_command command);
static uint64_t queue_wait_generation, queue_wait_deadline;
static const cat_queue *queue_view(void) {
    const cat_queue *q=&client.queue;
    return valid&&client.native_pinned&&client.queue_capable&&q->present&&!strcmp(q->instance,client.native_instance)?q:NULL;
}
/* the queue's current item IS what native reports playing: same instance and playback generation */
static const cat_queue *queue_now(void) {
    const cat_queue *q=queue_view();const cat_playback *p=&client.state.playback;
    return q&&q->has_current&&strcmp(q->kind,"none")&&q->generation&&q->generation==p->generation&&!playback_failed()?q:NULL;
}
/* native may start audio by itself: a transition is pending, or automatic progression is armed */
/* queue_hold_latch: once a queue view showed native can start audio, that stays true until a FRESH view (read for
 * the current pin) shows it disarmed. fail() clears the view and capability, so a re-pinned native's first STATUS (stopped, sink off) must not
 * read as free before its queue view arrives. Only a re-pin without queue support ends it (legacy compatibility). */
static bool queue_holds(void) {
    const cat_queue *q=queue_view();
    return q&&strcmp(q->kind,"none")&&(q->pending||q->auto_enabled);
}
static bool can_queue(cat_command command) {
    const cat_queue *q=queue_now();const cat_playback *p=&client.state.playback;
    if(!q||q->pending||queue_wait!=CAT_STATUS||!can_interrupt()||p->failed||p->join_complete||catalog_request()) return false;
    return command==CAT_QUEUE_NEXT?q->can_next:command==CAT_QUEUE_PREVIOUS?q->can_previous:false;
}
static const char *queue_label(void) {
    const cat_queue *q=queue_now();
    if(!q) return NULL;
    if(!strcmp(q->kind,"playlist")) return "Playlist";
    if(!strcmp(q->kind,"album")) return "Album";
    if(!strcmp(q->kind,"liked")) return "Liked Songs";
    return "Autoplay";
}
static const char *queue_message(const char *error) {
    if(!strcmp(error,"radio_unavailable")) return "Autoplay isn't available";
    if(!strcmp(error,"queue_limit")) return "Queue limit reached";
    if(!strcmp(error,"playback_failed")) return "Couldn't play this track";
    return "Queue unavailable";
}
/* Keep the selected title only while it can still be the track native is loading or playing:
 * bind it to the first new playback generation after Select, drop it when that one ends. */
static void update_now(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(!now_known||!valid) return;
    if(!s->grant_present||!client.native_pinned||strcmp(now_instance,client.native_instance)) { forget_now();return; }
    if(playback_failed()) {
        /* name a failure only when it is this Select's generation: the bound one, or, while still
         * unbound, the first new generation after native accepted the Select. The failure of the generation
         * this Select replaces (an explicit retry) is not this Select's: keep waiting. Anything else forgets. */
        if(!now_bound&&p->generation==now_before&&(now_accepted||cat_busy(&client))) return;
        if(!now_bound&&now_accepted&&p->generation!=now_before) { now_bound=true;now_generation=p->generation; }
        if(!now_bound||p->generation!=now_generation) forget_now();
        return;
    }
    bool started=playback_active(p)&&p->generation!=now_before;
    if(!now_bound) {
        if(started) { now_bound=true;now_generation=p->generation; }
        else if(now_accepted&&!s->load_queued&&!p->load_pending&&!s->busy) forget_now();
        return;
    }
    if(p->generation!=now_generation||!playback_active(p)) forget_now();
}
static const char *playback_text(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(!valid) return cat_busy(&client)?"Connecting...":"Playback unavailable";
    if(playback_failed()) return "Couldn't play this track";
    if(sw.active) return "Switching tracks...";
    if(control_wait!=CAT_STATUS||p->control_pending) return "Updating playback...";
    if(p->load_pending||s->load_queued||!strcmp(p->phase,"loading")) return "Loading track...";
    if(!strcmp(p->phase,"playing")) return p->sink_running?"Playing":"Starting playback...";
    if(!strcmp(p->phase,"paused")) return p->sink_running?"Ending playback...":"Paused";
    if(!strcmp(p->phase,"stopped")) return p->sink_running?"Ending playback...":"Stopped";
    if(!strcmp(p->phase,"ended")) return "Track ended";
    if(!strcmp(p->phase,"closed")) return "Playback closed";
    if(cat_busy(&client)&&client.command==CAT_SELECT) return "Loading track...";
    return "Nothing playing";
}
/* The pill, the Home card and Now Playing appear only for a real selection or a real playback state. */
static bool now_showable(void) {
    const cat_state *s=&client.state;
    /* queue_holds: between two tracks of a queue (pending skip, armed progression) the next one is native's to start,
     * so Now Playing stays instead of closing for the gap */
    return now_known||sw.active||queue_now()||queue_holds()||(valid&&s->grant_present&&(playback_active(&s->playback)||s->load_queued||playback_failed()));
}
static const char *source_label(void) {
    if(queue_label()) return queue_label();
    if(!now_from) return "Spotify";
    return now_from;
}
static void cancel_switch(const char *why) {
    if(!sw.active) return;
    memset(&sw,0,sizeof sw);
    if(why) ui_toast(why);
}
/* the switch may continue only while everything the tap was made against still holds */
static bool switch_fenced(void) {
    const cat_state *s=&client.state;
    return valid&&visible&&client.native_pinned&&!strcmp(sw.instance,client.native_instance)&&s->grant_present&&!logout_pending
        &&sheet==SHEET_NONE&&view==VIEW_LIST&&root_kind==sw.root&&s->generation==sw.catalog_generation&&s->offset==sw.offset
        &&family_ok()&&!containers()&&sw.index<s->count&&!strcmp(s->tracks[sw.index].uri,sw.uri)&&!s->error[0]&&!s->busy
        &&!playback_failed()&&s->playback.generation==sw.playback_generation;
}

/* ---------------- shared playback ownership (Home, Quick Settings, local hand-off) ----------------
 * This screen's one catalog client is the only native owner: its status loop keeps running while the screen is
 * hidden (slower), so Home can show and control what native actually plays. Nothing is claimed from an accepted
 * command alone: "playing" is native's own phase with its sink running. While native cannot be reached the last
 * verdict holds (no stock command may act on audio Spotify might still hold) until a VALID status from native
 * positively shows it released. A missing, refused or failing socket proves nothing about the old Player/helper,
 * so no amount of time releases it; a UI that starts fresh (no verdict yet) leaves local playback alone.
 * A failed native playback is held too: its sink/load/control flags may be stale until native's own cleanup
 * (an explicit Spotify retry) or a new idle Player shows the path free. */
static bool owner_seen, home_spotify;
/* local hand-off: one Stop for a retained local intent, completed only by a settled same-generation stop */
static struct { bool active, acked; uint64_t serial, generation, deadline, ack_reads; char instance[33]; } rel;
static uint64_t queue_reads;   /* successful queue views read so far: a release needs one read after its Stop ACK */
static uint64_t rel_serials;
/* Spotify Select while local music plays: one pause, then the Select once local playback is observed stopped */
static struct { bool active; unsigned index; uint64_t catalog_generation, deadline; uint32_t offset; char instance[33], uri[37]; list_root root; } lp;
static bool audio_held(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(playback_failed()) return true;   /* failed / unjoined Player: uncertain until native shows it cleaned up */
    /* output flags are the Player's, not the account's: a grant change is not retirement */
    return s->load_queued||p->load_pending||p->control_pending||p->sink_running
        ||!strcmp(p->phase,"loading")||!strcmp(p->phase,"playing")||!strcmp(p->phase,"paused");
}
bool spotify_owns_audio(void) {
    if(rel.active||sw.active||control_wait!=CAT_STATUS||queue_wait!=CAT_STATUS||(cat_busy(&client)&&client.command==CAT_SELECT)) return true;
    return valid?audio_held()||queue_holds()||queue_hold_latch:owner_seen;
}
bool spotify_home_source(void) { return spotify_owns_audio()||home_spotify; }
bool spotify_home_playing(void) {
    const cat_playback *p=&client.state.playback;
    return valid&&!strcmp(p->phase,"playing")&&p->sink_running;
}
void spotify_note_local_play(void) { if(!spotify_owns_audio()) home_spotify=false; }
static void release_cancel(const char *why) {
    if(!rel.active) return;
    uint64_t serial=rel.serial;memset(&rel,0,sizeof rel);
    ui_local_intent_cancel(serial,why);
}
static void local_pause_cancel(const char *why) { if(!lp.active) return;memset(&lp,0,sizeof lp);if(why) ui_toast(why); }
/* after every reply: only a valid status changes the verdict; a failed exchange keeps the last one */
static void ownership_step(int result,uint64_t now) {
    (void)now;
    if(result>0&&valid) owner_seen=audio_held()||queue_holds()||queue_hold_latch;
    if(owner_seen) home_spotify=true;
    if(result>0&&valid&&!client.state.grant_present&&!owner_seen) home_spotify=false;
}
static bool release_fenced(void) {
    return valid&&client.native_pinned&&!strcmp(rel.instance,client.native_instance)&&client.state.grant_present&&!logout_pending;
}
/* the stop the intent waits for: acknowledged, same playback generation, stopped or idle, sink off, nothing
 * pending or failed. The Stop ACK alone is never enough. */
static bool release_settled(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    return rel.acked&&p->generation==rel.generation&&(!strcmp(p->phase,"stopped")||!strcmp(p->phase,"idle"))
        &&!p->sink_running&&!p->load_pending&&!p->control_pending&&!s->busy&&!s->load_queued&&!playback_failed()
        /* a queue-capable native also shows, in a view read after the ACK, that nothing can start audio again */
        &&(!client.queue_capable||(queue_reads>rel.ack_reads&&queue_view()&&!queue_holds()));
}
static void release_step(cat_command command,int result) {
    if(!rel.active) return;
    if(command==CAT_STOP) {
        if(result<0||!client.ok||!client.accepted) { release_cancel("Couldn't stop Spotify. Try again");return; }
        rel.acked=true;rel.ack_reads=queue_reads;
    } else if(result<0) { release_cancel("Spotify didn't answer. Try again");return; }
    if(!release_fenced()) { release_cancel("Spotify changed. Try again");return; }
    if(playback_failed()) { release_cancel("Playback failed; retry Spotify");return; }
    if(client.state.playback.generation!=rel.generation) { release_cancel("Spotify started something else. Try again");return; }
    if(release_settled()) {
        uint64_t serial=rel.serial;memset(&rel,0,sizeof rel);
        owner_seen=false;home_spotify=false;
        ui_local_intent_ready(serial);
    }
}
uint64_t spotify_release_begin(void) {
    if(rel.active) return rel.serial;
    if(!valid||!client.native_pinned) { ui_toast("Spotify isn't responding. Try again");return 0; }
    if(playback_failed()) { ui_toast("Playback failed; retry Spotify");return 0; }   /* native Stop refuses a failed Player */
    if(!can_control(CAT_STOP)) { ui_toast("Spotify is busy. Try again");return 0; }
    cancel_switch(NULL);local_pause_cancel(NULL);
    memset(&rel,0,sizeof rel);
    rel.active=true;rel.serial=++rel_serials;rel.generation=client.state.playback.generation;rel.deadline=sp_now_ms()+15000;
    snprintf(rel.instance,sizeof rel.instance,"%s",client.native_instance);
    control_wait=CAT_STOP;control_generation=rel.generation;control_deadline=rel.deadline;
    begin(CAT_STOP,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==CAT_STOP)) { memset(&rel,0,sizeof rel);control_wait=CAT_STATUS;return 0; }
    return rel.serial;
}
/* Home / Quick Settings play-pause while Spotify is the source; next/prev/seek have no Spotify meaning here */
int spotify_transport(int which) {
    if(!spotify_home_source()) return SPOTIFY_TRANSPORT_LOCAL;
    if(which!=SPOTIFY_TOGGLE) {
        cat_command command=which==SPOTIFY_NEXT?CAT_QUEUE_NEXT:CAT_QUEUE_PREVIOUS;
        if(!queue_view()) { ui_toast("Not available for Spotify");return -1; }
        if(rel.active) { ui_toast("Stopping Spotify...");return -1; }
        if(playback_failed()) { ui_toast("Playback failed; retry Spotify");return -1; }
        if(!can_queue(command)) {
            const cat_queue *q=queue_now();
            ui_toast(!q?"Not available for Spotify":q->pending||queue_wait!=CAT_STATUS||control_wait!=CAT_STATUS?"Please wait"
                :command==CAT_QUEUE_NEXT?"No next track":"No previous track");
            return -1;
        }
        return queue_send(command)?1:-1;
    }
    if(!valid) { ui_toast(spotify_owns_audio()?"Spotify isn't responding":"Spotify unavailable");return -1; }
    if(rel.active) { ui_toast("Stopping Spotify...");return -1; }
    const cat_playback *p=&client.state.playback;
    cat_command command=!strcmp(p->phase,"paused")?CAT_RESUME:CAT_PAUSE;
    if(playback_failed()) { ui_toast("Playback failed; retry Spotify");return -1; }
    if(!spotify_owns_audio()) { ui_toast("Choose a song in Spotify");return -1; }
    if(!can_control(command)) { ui_toast(control_wait!=CAT_STATUS||p->control_pending?"Please wait":"Spotify is starting");return -1; }
    control_wait=command;control_generation=p->generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==command)) { control_wait=CAT_STATUS;return -1; }
    return 1;
}
/* What plays: native's queue current for this generation, else the row this UI selected (private RAM only) */
static bool named(void) { return queue_now()||now_known; }
static const char *named_title(void) { const cat_queue *q=queue_now();return q?(q->title[0]?q->title:"Untitled"):now_track; }
static const char *named_artist(void) { const cat_queue *q=queue_now();return q?q->artist:now_by; }
/* Home's card: the named track, else native's state words; never invented */
static char pub_title[129], pub_artist[97];
static bool pub_shown, pub_playing;
static void publish_home(void) {
    bool source=spotify_home_source();
    if(!source) {
        if(pub_shown) { pub_shown=false;pub_title[0]=pub_artist[0]=0;ui_stock_now_playing_resync(); }
        return;
    }
    const char *title=named()?named_title():"Spotify";
    const char *artist;
    const char *state=playback_text();
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused");
    if(!valid) artist=spotify_owns_audio()?"Spotify isn't responding":"Spotify";
    else if(rel.active) artist="Stopping Spotify...";
    else artist=named()&&plain?named_artist():state;
    bool playing=spotify_home_playing();
    if(pub_shown&&playing==pub_playing&&!strcmp(title,pub_title)&&!strcmp(artist,pub_artist)) return;
    bool first=!pub_shown;
    pub_shown=true;pub_playing=playing;
    snprintf(pub_title,sizeof pub_title,"%s",title);snprintf(pub_artist,sizeof pub_artist,"%s",artist);
    home_set_now_playing(pub_title,pub_artist,sp(SP_GREEN),playing);
    if(first) { home_set_art_src(NULL);home_set_backdrop(NULL); }
    quicksettings_refresh(playing);
}
void spotify_open_now_playing(void) {
    if(!panel) return;
    sheet=SHEET_NONE;
    /* showing the screen re-pins native (valid=false until the next STATUS), so even an open that is showable now
     * keeps Now Playing through that first round trip */
    if(now_showable()||!valid||!client.native_pinned||(client.queue_capable&&!queue_view())) { playing_return=VIEW_HOME;view=VIEW_PLAYING;open_grace=sp_now_ms()+4000; }
    screen_show(SCR_SPOTIFY);
    render();
}
/* Spotify Select while local music plays: pause it once (the stock toggle, as ui_route_bt does), then Select
 * only after local playback is OBSERVED stopped, with the tap's fences intact. Never a mode change from here:
 * native's helper takes the receiver itself at START when its connection is refused. */
static bool local_pause_fenced(void) {
    const cat_state *s=&client.state;
    return valid&&visible&&client.native_pinned&&!strcmp(lp.instance,client.native_instance)&&s->generation==lp.catalog_generation
        &&s->offset==lp.offset&&view==VIEW_LIST&&root_kind==lp.root&&sheet==SHEET_NONE&&family_ok()&&!containers()
        &&lp.index<s->count&&!strcmp(s->tracks[lp.index].uri,lp.uri);
}
static void start_select(unsigned index);
static void local_pause_step(uint64_t now) {
    if(!lp.active) return;
    if(!local_pause_fenced()) { local_pause_cancel("Track list changed. Tap the song again");return; }
    if(ui_local_audio_playing()) {
        if(now>=lp.deadline) local_pause_cancel("Couldn't pause local music");
        return;
    }
    unsigned index=lp.index;memset(&lp,0,sizeof lp);
    if(can_select()) start_select(index); else ui_toast("Couldn't start Spotify. Tap the song again");
}
static void select_row(unsigned index) {
    if(!ui_spotify_source_ok()) { ui_toast("Return DISC to local playback first");return; }
    if(!ui_local_audio_playing()) { start_select(index);return; }
    if(lp.active) return;
    if(ui_local_pause()<0) { ui_toast("Couldn't pause local music");return; }
    const cat_state *s=&client.state;
    memset(&lp,0,sizeof lp);
    lp.active=true;lp.index=index;lp.catalog_generation=s->generation;lp.offset=s->offset;lp.root=root_kind;lp.deadline=sp_now_ms()+4000;
    snprintf(lp.instance,sizeof lp.instance,"%s",client.native_instance);snprintf(lp.uri,sizeof lp.uri,"%s",s->tracks[index].uri);
    ui_toast("Pausing local music...");
    if(timer) lv_timer_set_period(timer,100);
}

/* ---------------- artwork (spotify-art/README.md) ----------------
 * Exact bindings only. A row thumbnail (64 px source, 42 px shown) belongs to INFO instance + art epoch + catalog
 * generation + the handle the current manifest names for that row index. The Now Playing cover (300 -> 148) belongs
 * to instance + epoch + playback generation: native's `now` is the Selected pair bound to that playback generation,
 * so it may keep its pixels when a page change re-issues the handle. Nothing is guessed from titles or URIs; when
 * a binding does not hold the placeholder shows. Decoded pixels live in a bounded LRU (ART_BUDGET); entries whose
 * bindings can never return are freed at once, unbound ones go oldest first. One worker job at a time: Now Playing
 * first, then the visible rows top-down, no prefetch. A failure is remembered for its binding and never retried
 * automatically; a new page (new handles) or reopening Now Playing asks again. */
#define ART_SLOTS 12
#define ART_BUDGET (512u*1024u)
#define ART_FAILED 16
typedef struct {
    bool used, now;
    char instance[33], image_id[33];
    uint64_t epoch, generation, playback_generation, stamp;
    uint8_t *pixels;
    lv_image_dsc_t dsc;
} art_entry;
static art_entry art_cache[ART_SLOTS];
static uint64_t art_clock, art_serial;
static struct { bool active, now; char instance[33], image_id[33]; uint64_t serial, epoch, generation, playback_generation; } art_job;
/* wide: a Now Playing failure covers its playback generation, whatever handle names it later */
static struct { bool used, now, wide; char instance[33], image_id[33]; uint64_t epoch, generation, playback_generation; } art_failed[ART_FAILED];
static unsigned art_failed_next;
static char pinned_instance[33];   /* the INFO instance the failure table was last reset for */
static bool art_in_list, art_np, art_home;
static bool art_usable(void) {
    const cat_state *s=&client.state;
    return valid&&client.native_pinned&&client.art_capable&&s->grant_present&&s->art.present;
}
static const cat_art_ref *art_row_ref(unsigned i) {
    const cat_art *a=&client.state.art;
    return art_usable()&&i<5&&a->row[i]&&a->rows[i].small?&a->rows[i]:NULL;
}
static const cat_art_ref *art_now_ref(void) {
    const cat_art *a=&client.state.art;
    return art_usable()&&a->has_now&&a->now.large&&a->now_playback_generation==client.state.playback.generation&&!playback_failed()?&a->now:NULL;
}
static art_entry *art_find_row(unsigned i) {
    const cat_art_ref *ref=art_row_ref(i);
    if(!ref) return NULL;
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(e->used&&!e->now&&e->epoch==client.state.art.epoch&&e->generation==client.state.generation
           &&!strcmp(e->instance,client.native_instance)&&!strcmp(e->image_id,ref->image_id)) return e;
    }
    return NULL;
}
static art_entry *art_find_now(void) {
    if(!art_now_ref()) return NULL;
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(e->used&&e->now&&e->epoch==client.state.art.epoch&&e->playback_generation==client.state.art.now_playback_generation
           &&!strcmp(e->instance,client.native_instance)) return e;
    }
    return NULL;
}
static bool art_bound(const art_entry *e) {
    if(e==art_find_now()) return true;
    for(unsigned i=0;i<5;i++) if(e==art_find_row(i)) return true;
    return false;
}
/* show e in image (hiding the placeholder glyph), or the placeholder */
static void art_show(lv_obj_t *image,lv_obj_t *placeholder,art_entry *e) {
    if(!image) return;
    if(e) { if(lv_image_get_src(image)!=&e->dsc) lv_image_set_src(image,&e->dsc); }
    else if(lv_image_get_src(image)) lv_image_set_src(image,NULL);
    hidden(image,!e);if(placeholder) hidden(placeholder,e!=NULL);
}
static void art_free(art_entry *e) {
    for(unsigned i=0;i<5;i++) if(row_images[i]&&lv_image_get_src(row_images[i])==&e->dsc) art_show(row_images[i],row_glyphs[i],NULL);
    if(now_image&&lv_image_get_src(now_image)==&e->dsc) art_show(now_image,now_glyph,NULL);
    if(card_image&&lv_image_get_src(card_image)==&e->dsc) art_show(card_image,card_note,NULL);
    lv_image_cache_drop(&e->dsc);
    spotify_art_free(e->pixels);
    memset(e,0,sizeof *e);
}
static void art_stop(void) { if(art_job.active) spotify_art_cancel(); memset(&art_job,0,sizeof art_job); }
/* sign-out, a lost grant or a new native instance: nothing artwork-related survives */
static void art_forget(void) {
    art_stop();
    for(unsigned k=0;k<ART_SLOTS;k++) if(art_cache[k].used) art_free(&art_cache[k]);
    memset(art_failed,0,sizeof art_failed);art_failed_next=0;
}
static size_t art_bytes(void) {
    size_t total=0;
    for(unsigned k=0;k<ART_SLOTS;k++) if(art_cache[k].used) total+=art_cache[k].dsc.data_size;
    return total;
}
/* entries whose binding can never hold again: another instance or epoch, a revoked page, a past playback */
static void art_prune(void) {
    const cat_state *s=&client.state;
    if(valid&&(!s->grant_present||!client.native_pinned||!client.art_capable)) { art_forget();return; }
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(!e->used) continue;
        bool gone=strcmp(e->instance,client.native_instance)||(s->art.present&&e->epoch!=s->art.epoch)
            ||(!e->now&&e->generation!=s->generation)
            ||(e->now&&s->art.present&&s->art.has_now&&e->playback_generation!=s->art.now_playback_generation)
            ||(e->now&&s->playback.generation!=e->playback_generation);
        if(gone) art_free(e);
    }
}
static art_entry *art_slot(size_t want) {
    for(;;) {
        art_entry *free_slot=NULL,*oldest=NULL;
        for(unsigned k=0;k<ART_SLOTS;k++) {
            art_entry *e=&art_cache[k];
            if(!e->used) { if(!free_slot) free_slot=e;continue; }
            if(!art_bound(e)&&(!oldest||e->stamp<oldest->stamp)) oldest=e;
        }
        if(free_slot&&art_bytes()+want<=ART_BUDGET) return free_slot;
        if(!oldest) return NULL;
        art_free(oldest);
    }
}
static bool art_failed_match(bool now,const cat_art_ref *ref) {
    const cat_state *s=&client.state;
    for(unsigned k=0;k<ART_FAILED;k++) {
        const typeof(art_failed[0]) *f=&art_failed[k];
        /* a restarted native may reuse epoch and generation counters: the instance tells them apart */
        if(!f->used||f->now!=now||f->epoch!=s->art.epoch||strcmp(f->instance,client.native_instance)) continue;
        if(now&&f->wide&&f->playback_generation==s->art.now_playback_generation) return true;
        if(f->generation==s->generation&&!strcmp(f->image_id,ref->image_id)) return true;
    }
    return false;
}
static void art_fail(bool wide) {
    typeof(art_failed[0]) *f=&art_failed[art_failed_next++%ART_FAILED];
    f->used=true;f->now=art_job.now;f->wide=wide&&art_job.now;f->epoch=art_job.epoch;f->generation=art_job.generation;
    f->playback_generation=art_job.playback_generation;snprintf(f->image_id,sizeof f->image_id,"%s",art_job.image_id);
    snprintf(f->instance,sizeof f->instance,"%s",art_job.instance);
}
/* the job's binding still holds for what this state shows */
static bool art_job_bound(void) {
    const cat_state *s=&client.state;
    if(!art_usable()||strcmp(art_job.instance,client.native_instance)||art_job.epoch!=s->art.epoch) return false;
    if(art_job.now) return art_now_ref()&&s->art.now_playback_generation==art_job.playback_generation;
    if(art_job.generation!=s->generation) return false;
    for(unsigned i=0;i<5;i++) { const cat_art_ref *ref=art_row_ref(i); if(ref&&!strcmp(ref->image_id,art_job.image_id)) return true; }
    return false;
}
/* main thread: take the worker's answer; only a still-bound success is stored */
static void art_collect(void) {
    spotify_art_result r;
    while(spotify_art_take(&r)) {
        if(!art_job.active||r.serial!=art_job.serial) { spotify_art_free(r.pixels);continue; }
        art_job.active=false;
        size_t size=(size_t)r.side*r.side*3;
        art_entry *e=NULL;
        if(r.status==SPOTIFY_ART_DONE&&r.pixels&&r.side==(art_job.now?148u:42u)&&art_job_bound()&&(e=art_slot(size))) {
            memset(e,0,sizeof *e);
            e->used=true;e->now=art_job.now;e->epoch=art_job.epoch;e->generation=art_job.generation;
            e->playback_generation=art_job.playback_generation;e->stamp=++art_clock;e->pixels=r.pixels;
            snprintf(e->instance,sizeof e->instance,"%s",art_job.instance);snprintf(e->image_id,sizeof e->image_id,"%s",art_job.image_id);
            e->dsc.header.magic=LV_IMAGE_HEADER_MAGIC;e->dsc.header.cf=LV_COLOR_FORMAT_RGB888;
            e->dsc.header.w=e->dsc.header.h=r.side;e->dsc.header.stride=r.side*3;
            e->dsc.data_size=(uint32_t)size;e->dsc.data=r.pixels;
            continue;
        }
        spotify_art_free(r.pixels);
        if(r.status==SPOTIFY_ART_FAILED) art_fail(true);
        else if(r.status==SPOTIFY_ART_STALE||r.status==SPOTIFY_ART_DONE) art_fail(false);   /* this handle only */
    }
}
static bool art_row_on_screen(unsigned i) {
    lv_area_t row,column;
    if(lv_obj_has_flag(rows[i],LV_OBJ_FLAG_HIDDEN)) return false;
    lv_obj_get_coords(rows[i],&row);lv_obj_get_coords(list,&column);
    return row.y2>=column.y1&&row.y1<=column.y2;
}
static void art_schedule(void) {
    const cat_state *s=&client.state;const cat_art_ref *ref=NULL;
    bool now=false;unsigned index=0;
    art_prune();
    if(visible&&sheet==SHEET_NONE&&!logout_pending&&art_usable()) {
        if(art_np||art_home) { ref=art_now_ref();now=true;if(ref&&(art_find_now()||art_failed_match(true,ref))) ref=NULL; }
        else if(art_in_list&&page_current()&&family_ok()) {
            unsigned count=containers()?library()->entry_count:s->count;
            lv_obj_update_layout(list);
            for(;index<count&&index<5;index++) {
                const cat_art_ref *r=art_row_ref(index);
                if(r&&art_row_on_screen(index)&&!art_find_row(index)&&!art_failed_match(false,r)) { ref=r;break; }
            }
        }
    }
    if(!ref) { art_stop();return; }
    if(art_job.active&&art_job.now==now&&!strcmp(art_job.image_id,ref->image_id)&&art_job.generation==s->generation
       &&art_job.epoch==s->art.epoch&&!strcmp(art_job.instance,client.native_instance)) return;
    spotify_art_job job;memset(&job,0,sizeof job);
    job.serial=++art_serial;job.size=now?300:64;job.generation=s->generation;job.epoch=s->art.epoch;
    job.native_inode=client.native_inode;job.native_device=client.native_device;
    snprintf(job.socket,sizeof job.socket,"%s",socket_path());snprintf(job.instance,sizeof job.instance,"%s",client.native_instance);
    snprintf(job.image_id,sizeof job.image_id,"%s",ref->image_id);
    memset(&art_job,0,sizeof art_job);
    art_job.active=true;art_job.now=now;art_job.serial=job.serial;art_job.epoch=job.epoch;art_job.generation=job.generation;
    art_job.playback_generation=now?s->art.now_playback_generation:0;
    snprintf(art_job.instance,sizeof art_job.instance,"%s",job.instance);snprintf(art_job.image_id,sizeof art_job.image_id,"%s",job.image_id);
    if(!spotify_art_submit(&job)) { art_fail(true);memset(&art_job,0,sizeof art_job);return; }
    if(timer) lv_timer_set_period(timer,100);   /* pick the answer up promptly; the next reply sets its own period */
}
static void art_scrolled(lv_event_t *event) { (void)event;art_schedule(); }
/* the column's edges fade into the black canvas instead of cutting a row in half, each only while more content lies
 * past it (so the title and the last button are never dimmed) */
static void fades_update(void) {
    bool in_list=list&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN);
    if(in_list) lv_obj_update_layout(list);
    hidden(fade_bottom,!in_list||lv_obj_get_scroll_bottom(list)<=4);hidden(fade_top,!in_list||lv_obj_get_scroll_y(list)<=4);
}
static void list_scrolling(lv_event_t *event) { (void)event;fades_update(); }

/* ---------------- rendering ---------------- */
static void set_range(char *out,size_t cap,const char *prefix,unsigned count) {
    const cat_state *s=&client.state;
    if(count) snprintf(out,cap,"%s%" PRIu64 "-%" PRIu64,prefix,(uint64_t)s->offset+1,(uint64_t)s->offset+count);
    else if(cap) out[0]=0;
}
static const char *loading_text(void) {
    cat_command c=catalog_request()?client.command:CAT_STATUS;
    if(c==CAT_SEARCH||(c==CAT_STATUS&&root_kind==ROOT_SEARCH)) return "Searching...";
    if(c==CAT_SAVED_TRACKS||(c==CAT_STATUS&&root_kind==ROOT_LIKED)) return "Loading liked songs...";
    if(c==CAT_LIBRARY_OPEN||last_library==CAT_LIBRARY_OPEN) return root_kind==ROOT_ALBUMS?"Opening album...":"Opening playlist...";
    if(c==CAT_LIBRARY_NEXT||last_library==CAT_LIBRARY_NEXT) return "Loading more...";
    if(c==CAT_LIBRARY_BACK||last_library==CAT_LIBRARY_BACK) return "Going back...";
    return root_kind==ROOT_ALBUMS?"Loading albums...":"Loading playlists...";
}
static bool list_loading(void) {
    const cat_state *s=&client.state;
    return catalog_request()||(s->busy&&(!strcmp(s->phase,"searching")||!strcmp(s->phase,"library_loading")));
}
typedef enum { CARD_NONE, CARD_RETRY, CARD_CONTINUE } card_action;
/* "Nothing loaded yet": the open list has no window of its own (e.g. a fresh sign-in epoch after idle wake).
 * The list asks native for its root once by itself, read-only: never a Select, control or replayed action. */
static bool nothing_loaded;
static uint64_t list_serial, reloaded_serial;
static char reloaded_instance[33];
/* The list's single answer when it has no rows to show: loading, error, empty, still scanning. */
static bool list_card(const char **text,card_action *action) {
    const cat_state *s=&client.state;const cat_library *l=library();*action=CARD_NONE;nothing_loaded=false;
    if(!valid) { *text=cat_busy(&client)?"Connecting to Spotify...":"Spotify isn't responding.\nRetrying automatically";return true; }
    if(list_loading()) { *text=loading_text();return true; }
    if(s->busy&&!strcmp(s->phase,"signing_out")) { *text="Signing out...";return true; }
    if(retained_window()) return false;                     /* rows stay, the error sits above them */
    if(s->error[0]) {
        *text=message(s->error);
        if(strcmp(s->error,"playback_failed")&&strcmp(s->error,"library_limit")) *action=CARD_RETRY;
        return true;
    }
    if(library_root()&&list_refusal[0]&&!family_ok()) { *text=message(list_refusal);*action=strcmp(list_refusal,"invalid_request")?CARD_RETRY:CARD_NONE;return true; }
    if(!family_ok()) {
        if(s->busy||s->load_queued) { *text="Please wait";return true; }
        *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
    }
    unsigned rows_here=containers()?l->entry_count:s->count;
    if(rows_here) return false;
    if(l->present&&l->scanning) { *text="Still scanning your library";*action=CARD_CONTINUE;return true; }
    if(l->present&&s->offset) { *text="End of list";return true; }   /* the end of this scan, not an empty library */
    if(l->present) {
        *text=!strcmp(l->view,"albums")?"No saved albums yet.\nAlbums you save in Spotify\nshow up here":
              !strcmp(l->view,"playlists")?"No playlists yet":
              !strcmp(l->view,"album")?"No playable songs\non this album":"This playlist is empty";
        return true;
    }
    if(!strcmp(s->phase,"ready")) { *text=root_kind==ROOT_LIKED?"No liked songs yet":"No songs found.\nTry another search";return true; }
    if(s->busy||s->load_queued) { *text="Please wait";return true; }
    *text="Nothing loaded yet";*action=CARD_RETRY;nothing_loaded=true;return true;
}
static void render_rows(bool listing) {
    const cat_state *s=&client.state;const cat_library *l=library();
    bool box=containers();
    unsigned count=listing?(box?l->entry_count:s->count):0;
    bool selectable=can_select(), switchable=can_switch();
    for(unsigned i=0;i<5;i++) {
        bool present=i<count;
        hidden(rows[i],!present);
        art_show(row_images[i],row_glyphs[i],present?art_find_row(i):NULL);
        if(!present) continue;
        const char *title,*sub;
        if(box) {
            const cat_entry *e=&l->entries[i];
            title=e->title[0]?e->title:(!strcmp(l->view,"albums")?"Untitled album":"Untitled playlist");
            sub=e->artist[0]?e->artist:(!strcmp(l->view,"albums")?"Album":"Playlist");
            enabled(rows[i],can_open(i));
        } else {
            title=s->tracks[i].title[0]?s->tracks[i].title:"Untitled";
            sub=sw.active&&sw.index==i?"Starting...":s->tracks[i].artist;
            enabled(rows[i],selectable||switchable);
        }
        label_text(titles[i],title);label_text(subtitles[i],sub);
        label_text(row_glyphs[i],box?(!strcmp(l->view,"albums")?LV_SYMBOL_IMAGE:LV_SYMBOL_LIST):LV_SYMBOL_AUDIO);
        hidden(chevrons[i],!box);
        lv_obj_set_width(titles[i],box?COL_W-60-34:COL_W-60-12);lv_obj_set_width(subtitles[i],box?COL_W-60-34:COL_W-60-12);
        long_mode(titles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
        long_mode(subtitles[i],(int)i==peek?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
    }
}
static void render_list(bool in_list) {
    const cat_state *s=&client.state;const cat_library *l=library();
    if(valid&&page_visible&&(!rendered||rendered_generation!=s->generation)) {
        memset(row_gestures,0,sizeof row_gestures);memset(page_gestures,0,sizeof page_gestures);peek=-1;
        lv_obj_scroll_to_y(list,0,LV_ANIM_OFF); rendered_generation=s->generation; rendered=true;
    }
    bool search=in_list&&root_kind==ROOT_SEARCH;
    hidden(query_row,!search);enabled(query_row,can_act());
    hidden(list_head,!in_list||search);
    const char *card_text=NULL;card_action action=CARD_NONE;
    bool card=in_list&&list_card(&card_text,&action);
    hidden(state_card,!card);
    if(card) {
        label_text(state_label,card_text);
        hidden(state_button,action==CARD_NONE);
        label_text(state_button_label,action==CARD_CONTINUE?"Continue":"Try again");
        enabled(state_button,action!=CARD_NONE&&can_act()&&(action!=CARD_CONTINUE||can_page(true)));
    }
    bool listing=in_list&&!card&&page_visible&&family_ok();
    bool box=containers();
    unsigned count=listing?(box?l->entry_count:s->count):0;
    render_rows(listing);
    /* a note under the title: a kept window's error, or why rows cannot be chosen right now */
    const char *note=NULL;
    if(listing&&retained_window()) note=!strcmp(s->error,"playback_failed")?"Couldn't play. Tap a song to try again":message(s->error);
    else if(listing&&count&&!box&&!can_select()&&!can_switch()&&!sw.active) {
        if(playback_failed()) note="Playback unavailable right now";
        else if(s->playback.load_pending||s->load_queued||!strcmp(s->playback.phase,"loading")) note="Wait for the track to start";
    }
    hidden(note_label,!note);if(note) label_text(note_label,note);
    hidden(retry_row,!(listing&&retained_window()&&strcmp(s->error,"library_limit")&&strcmp(s->error,"playback_failed")));
    enabled(retry_row,can_act());
    bool lib=library_root();
    bool show_previous=lib?(in_list&&!list_loading()&&valid&&family_ok()&&l->present&&l->can_previous&&(listing||card)):(listing&&s->paging_qualified&&s->offset>=5);
    hidden(previous,!show_previous);enabled(previous,can_page(false));
    bool show_next=listing&&count&&(lib?s->has_more:(s->paging_qualified&&s->has_more));
    hidden(next,!show_next);enabled(next,can_page(true));
    hidden(footer_label,!(listing&&count&&!s->has_more));
    if(listing&&count) label_text(footer_label,lib||s->paging_qualified?"End of list":"Showing the first 5");
    char range[64]="";
    if(search) { set_range(range,sizeof range,"",listing?count:0);label_text(range_label,range); }
    else if(in_list) {
        const char *title="Liked Songs",*prefix="Songs ";
        bool context=l->present&&family_ok()&&!box;
        if(root_kind==ROOT_ALBUMS) { title="Albums";prefix="Saved albums "; }
        if(root_kind==ROOT_PLAYLISTS) { title="Playlists";prefix="Your playlists "; }
        if(context) { title=l->title[0]?l->title:(!strcmp(l->view,"album")?"Album":"Playlist");prefix=!strcmp(l->view,"album")?"Album songs ":"Playlist songs "; }
        if(lib&&list_loading()&&pending_title[0]) title=pending_title;   /* the album being opened, not the root still on file */
        label_text(head_title,title);
        long_mode(head_title,context||pending_title[0]?LV_LABEL_LONG_SCROLL_CIRCULAR:LV_LABEL_LONG_DOT);
        set_range(range,sizeof range,prefix,listing?count:0);
        if(!range[0]) snprintf(range,sizeof range,"%s",context?(!strcmp(l->view,"album")?"Album":"Playlist"):"");
        label_text(head_sub,range);
    }
}
static void render_home(bool home_view,bool showable) {
    const cat_state *s=&client.state;
    hidden(home,!home_view);
    art_show(card_image,card_note,home_view&&showable?art_find_now():NULL);
    if(!home_view) return;
    bool action=can_act();
    enabled(home_search,action);enabled(home_liked,action);enabled(home_albums,action);enabled(home_playlists,action);
    enabled(home_account,can_logout());
    hidden(home_card,!showable);hidden(home_idle,showable);
    bool paused=!strcmp(s->playback.phase,"paused");
    bool toggle=showable&&!playback_failed()&&(!strcmp(s->playback.phase,"playing")||paused);
    hidden(card_toggle,!toggle);
    label_text(card_glyph,paused?LV_SYMBOL_PLAY:LV_SYMBOL_PAUSE);
    enabled(card_toggle,paused?can_control(CAT_RESUME):can_control(CAT_PAUSE));
    if(showable) {
        bool active=playback_active(&s->playback)&&!playback_failed();
        label_text(card_title,named()?named_title():playback_failed()?"Couldn't play this track":active?"Playing on DISC":playback_text());
        label_text(card_artist,named()?(sw.active||!active?playback_text():named_artist()):active?"Track details unavailable":"");
    }
    const char *note="Pick a song to start";
    if(logout_pending||(s->busy&&!strcmp(s->phase,"signing_out"))) note="Signing out...";
    else if(!valid) note="Reconnecting...";
    else if(catalog_request()||s->busy) note="Please wait";
    label_text(idle_note,note);
}
/* Progress from native's own counters: the queue view's duration for this playback generation and the PCM samples
 * native has handed to the sink for it (44.1 kHz stereo, interleaved). The sink runs slightly ahead of the ear, so this
 * is a display estimate, never a seek position. Hidden whenever either side is unknown. */
#define SP_PCM_RATE 88200u
static void clock_text(char *out,size_t size,uint64_t ms) {
    unsigned s=(unsigned)(ms/1000);snprintf(out,size,"%u:%02u",s/60,s%60);
}
static void render_progress(bool failed) {
    const cat_playback *p=&client.state.playback;const cat_queue *q=queue_now();
    bool known=!failed&&q&&q->has_duration&&q->duration_ms>=1000&&(playback_active(p)||!strcmp(p->phase,"paused"));
    hidden(now_ring,!known);hidden(now_time,!known);
    if(!known) return;
    uint64_t at=p->pcm_samples*1000u/SP_PCM_RATE;if(at>q->duration_ms) at=q->duration_ms;
    lv_arc_set_value(now_ring,(int32_t)(at*1000u/q->duration_ms));
    char a[16],b[16],text[40];clock_text(a,sizeof a,at);clock_text(b,sizeof b,q->duration_ms);
    snprintf(text,sizeof text,"%s / %s",a,b);label_text(now_time,text);
}
static void render_playing(bool np) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    hidden(now_panel,!np);
    art_show(now_image,now_glyph,np?art_find_now():NULL);
    if(!np) return;
    bool failed=playback_failed(), active=playback_active(p)&&!failed;
    label_text(now_collapse_label,source_label());
    label_text(now_title,named()?named_title():failed?"Couldn't play this track":active?"Playing on DISC":playback_text());
    label_text(now_artist,named()?named_artist():active?"Track details unavailable":"");
    const char *state=named()||active?playback_text():"";
    const cat_queue *q=queue_view();
    if(queue_wait!=CAT_STATUS||(q&&q->pending)) state=queue_wait==CAT_QUEUE_PREVIOUS?"Going back...":"Skipping...";
    else if(q&&q->error[0]&&(!strcmp(state,"Playing")||!strcmp(state,"Paused")||!strcmp(state,"Stopped")||!strcmp(state,"Track ended")||!state[0]))
        state=queue_message(q->error);
    bool plain=!strcmp(state,"Playing")||!strcmp(state,"Paused")||!state[0];
    label_text(now_state,state);
    lv_obj_set_style_text_color(now_state,sp(failed?SP_DANGER:SP_GREEN),0);   /* a failure never reads as Spotify green */
    hidden(now_state,plain);hidden(now_artist,!plain);
    bool paused=!strcmp(p->phase,"paused");
    /* queue layout (N2): previous/next flank play/pause. Like Spotify there is no Stop on this surface: a local play
     * already ends Spotify with one fenced Stop (local hand-off), and the collapse header returns to the list. A native
     * without the queue keeps the legacy Stop / Play / List row. */
    bool queue=client.queue_capable&&!failed;
    /* between tracks with progression armed nothing can be paused, yet native may start audio by itself: the centre
     * button becomes Stop, which disarms it (the armed-gap contract in native/CONTRACT-queue.md) */
    bool gap=queue&&queue_holds()&&!playback_active(p)&&!paused;
    if(gap) { lv_obj_set_pos(stop_button,150,258);lv_obj_set_size(stop_button,60,60);lv_obj_set_style_bg_opa(stop_button,LV_OPA_COVER,0); }
    else { lv_obj_set_pos(stop_button,88,264);lv_obj_set_size(stop_button,48,48);lv_obj_set_style_bg_opa(stop_button,LV_OPA_TRANSP,0); }
    hidden(prev_button,!queue);hidden(next_button,!queue);
    enabled(prev_button,can_queue(CAT_QUEUE_PREVIOUS));enabled(next_button,can_queue(CAT_QUEUE_NEXT));
    hidden(stop_button,failed||(queue&&!gap));hidden(now_list,failed||queue);
    render_progress(failed);
    /* a failed track offers Try again when its row is still on the current page, else the way back to the list */
    bool retry=failed&&retry_index()>=0;
    hidden(now_retry,!retry);hidden(now_back,!failed||retry);
    hidden(pause_button,failed||paused||gap);hidden(resume_button,failed||!paused||gap);
    enabled(pause_button,can_control(CAT_PAUSE));enabled(resume_button,can_control(CAT_RESUME));enabled(stop_button,can_control(CAT_STOP)&&!sw.active);
}
static void render(void) {
    const cat_state *s=&client.state;
    uint64_t now=sp_now_ms();
    if(valid) { ever_valid=true;invalid_since=0; } else if(!invalid_since) invalid_since=now?now:1;
    /* a brief poll miss keeps the last screen (actions disabled); a lasting one says so */
    bool offline=!valid&&(!ever_valid||now-invalid_since>=2000);
    bool auth=valid&&!s->grant_present;
    bool recovery=recovering();
    bool body=!auth&&!offline;
    if(sheet!=SHEET_NONE&&valid&&!s->grant_present&&!recovery) sheet=SHEET_NONE;   /* already signed out */
    /* an explicit open (Home card, launcher, pill) made before the first STATUS/queue view arrived waits for them
     * briefly instead of bouncing to Home; it ends as soon as something is showable or the grace runs out */
    if(open_grace&&(now_showable()||now>=open_grace)) open_grace=0;
    if(view==VIEW_PLAYING&&!now_showable()&&!open_grace&&!(cat_busy(&client)&&client.command==CAT_SELECT)) view=playing_return==VIEW_PLAYING?VIEW_HOME:playing_return;
    hidden(auth_panel,!(auth||offline));
    hidden(playback_label,!recovery);hidden(recovery_stop,!recovery);hidden(recovery_signout,!recovery);
    enabled(recovery_stop,can_control(CAT_STOP));enabled(recovery_signout,can_logout());
    if(auth||offline) {
        const char *title="Restoring Spotify", *hint="Opening the sign-in saved\non this DISC";
        if(offline) { title=cat_busy(&client)?"Connecting to Spotify":"Spotify isn't responding";hint=cat_busy(&client)?"Using the sign-in saved\non this DISC":"Retrying automatically"; }
        else if(recovery) { title="Reconnecting Spotify";hint="Saved sign-in will retry\nautomatically"; }
        else if(!strcmp(s->phase,"signed_out")) { title="Listen on DISC";hint="Sign in once with a phone or\ncomputer. DISC remembers you."; }
        else if(!strcmp(s->phase,"requesting_code")) { title="Getting a sign-in code...";hint="Please wait"; }
        else if(!strcmp(s->phase,"awaiting_user")) {
            title=s->authorization.cancelable?"Pair your Spotify account":"Ending sign-in...";
            hint=s->authorization.cancelable?"On your phone or computer,\nopen the link below":"Please wait";
        } else if(!strcmp(s->phase,"authenticating")) { title=s->authorization.cancelable?"Signing in...":"Ending sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"saving")) { title="Saving sign-in...";hint="Please wait"; }
        else if(!strcmp(s->phase,"canceled")) { title="Sign-in canceled";hint="Start again when you're ready"; }
        else if(!strcmp(s->phase,"expired")) { title="Sign-in code expired";hint="Get a new code to try again"; }
        else if(!strcmp(s->phase,"denied")) { title="Sign-in declined";hint="Start again when you're ready"; }
        else if(!strcmp(s->phase,"save_unconfirmed")||!strcmp(s->error,"vault_failed")) { title="Saved sign-in needs recovery";hint="Restart Spotify to check\nsaved sign-in"; }
        else if(s->error[0]) { title="Sign-in unavailable";hint="Try again when you're ready"; }
        else if(!strcmp(s->phase,"signing_out")) { title="Signing out...";hint="Please wait"; }
        label_text(auth_title,title);label_text(auth_hint,hint);
    }
    bool display_code=visible&&auth&&awaiting_code()&&shown_code[0]&&code_deadline>now;
    if(!display_code&&shown_code[0]) clear_code();
    hidden(auth_code_box,!display_code);hidden(auth_time,!display_code);
    if(display_code) {
        uint64_t seconds=(code_deadline-now)/1000;char remaining[48];
        snprintf(remaining,sizeof remaining,"Expires in %u:%02u",(unsigned)(seconds/60),(unsigned)(seconds%60));label_text(auth_time,remaining);
        /* shown the way people type it: no scheme, no www. (the native URL is unchanged on the wire) */
        const char *url=client.state.authorization.phone_url;
        if(!strncmp(url,"https://",8)) url+=8; else if(!strncmp(url,"http://",7)) url+=7;
        if(!strncmp(url,"www.",4)) url+=4;
        label_text(auth_hint,url);
    }
    hidden(sign_in,!auth||!can_enroll());enabled(sign_in,can_enroll());
    hidden(cancel_auth,!auth||!can_cancel_auth());enabled(cancel_auth,can_cancel_auth());
    label_text(playback_label,playback_text());

    bool home_view=body&&view==VIEW_HOME, in_list=body&&view==VIEW_LIST, np=body&&view==VIEW_PLAYING;
    bool showable=now_showable();
    hidden(back_button,np);hidden(header_logo,np||auth||offline);   /* sign-in/offline screens carry their own large logo */
    hidden(list,!in_list);fades_update();
    render_home(home_view,showable);
    render_list(in_list);
    render_playing(np);
    hidden(pill,!in_list||!showable||sheet!=SHEET_NONE);
    label_text(pill_text,sw.active?"Switching...":named()?named_title():playback_text());

    hidden(sheet_panel,sheet==SHEET_NONE);hidden(sheet_account,sheet!=SHEET_ACCOUNT);hidden(sheet_confirm,sheet!=SHEET_CONFIRM);
    if(sheet!=SHEET_NONE) lv_obj_move_foreground(sheet_panel);
    enabled(account_signout,can_logout());enabled(confirm_signout,can_logout());
    art_in_list=in_list;art_np=np;art_home=home_view&&showable;art_schedule();
    publish_home();
    if(spotify_keyboard_active()) { if(auth) keyboard_close(); else keyboard_sync(); }   /* signed out under it: nothing to search */
}

/* ---------------- commands ---------------- */
static void begin(cat_command command,const char *text,uint32_t offset,uint64_t generation,unsigned index) {
    /* hidden: the status loop and playback controls (Home, Quick Settings, local hand-off) only */
    if(!visible&&command!=CAT_STATUS&&command!=CAT_INFO&&command!=CAT_PAUSE&&command!=CAT_RESUME&&command!=CAT_STOP
       &&command!=CAT_QUEUE_STATUS&&command!=CAT_QUEUE_NEXT&&command!=CAT_QUEUE_PREVIOUS) return;
    if(cat_busy(&client)) { if(poll_command(client.command)||((command==CAT_STOP||command==CAT_LOGOUT)&&catalog_request())) cat_cancel(&client); else return; }
    if(command==CAT_STATUS&&!client.native_pinned) command=CAT_INFO;
    uint64_t now=sp_now_ms();
    int started=(command==CAT_PAUSE||command==CAT_RESUME||command==CAT_STOP)?
        cat_begin_playback(&client,socket_path(),command,client.native_instance,generation,now):
        (command==CAT_AUTHORIZE||command==CAT_CANCEL_AUTH||command==CAT_PAIRING)?
        cat_begin_authorization(&client,socket_path(),command,client.native_instance,command==CAT_AUTHORIZE?0:client.state.authorization.id,now):
        library_command(command)?cat_begin_library(&client,socket_path(),command,client.native_instance,generation,index,now):
        (command==CAT_QUEUE_STATUS||command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS)?
        cat_begin_queue(&client,socket_path(),command,client.native_instance,generation,now):
        cat_begin(&client,socket_path(),command,text,offset,generation,index,now);
    if(started) {
        ownership_step(-1,now);release_cancel("Spotify isn't responding. Try again");   /* no exchange happened: ambiguous */
        valid=false;control_wait=CAT_STATUS;clear_page();clear_code();code_fetched=false;cancel_switch(NULL);
        if(command==CAT_LOGOUT) logout_pending=false;
        if(command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS) queue_wait=CAT_STATUS;
        if(!poll_command(command)) ui_toast(!strcmp(client.error,"invalid_query")?"Use a shorter search":"Spotify unavailable. Try again");
    } else lv_timer_set_period(timer,20);
    render();
}
/* one next/previous, fenced by instance and the current playback generation; settled by native's own views */
static bool queue_send(cat_command command) {
    const cat_playback *p=&client.state.playback;
    queue_wait=command;queue_wait_generation=p->generation;queue_wait_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,queue_wait_generation,0);
    if(!(cat_busy(&client)&&client.command==command)) { queue_wait=CAT_STATUS;render();return false; }
    return true;
}
/* settled: native moved to another generation, or shows nothing pending for the one we left, or failed */
static void queue_settle(uint64_t now) {
    if(queue_wait==CAT_STATUS||(cat_busy(&client)&&client.command==queue_wait)) return;
    const cat_queue *q=queue_view();const cat_playback *p=&client.state.playback;
    if(!valid||playback_failed()||now>=queue_wait_deadline) { queue_wait=CAT_STATUS;return; }
    if(!q||q->pending) return;
    /* moved on, or native answered the step authoritatively for the same generation: an error or no queue left */
    if((p->generation!=queue_wait_generation&&q->generation==p->generation)||q->error[0]||!strcmp(q->kind,"none")) queue_wait=CAT_STATUS;
}
/* The row this UI last selected, so a failed track can be retried from Now Playing with one tap. Only while that
 * exact window is still the current page (same root, catalog generation, offset, instance and track URI): a retry is
 * the same explicit row Select a list tap would send, never a replay of anything else. */
static struct { bool set; list_root root; uint64_t generation; uint32_t offset; unsigned index; char uri[37], instance[33]; } last_pick;
static int retry_index(void) {
    const cat_state *s=&client.state;
    /* now_known: the failing playback is the one this pick started, not a later queue item */
    if(!now_known||!last_pick.set||last_pick.root!=root_kind||last_pick.generation!=s->generation||last_pick.offset!=s->offset
       ||last_pick.index>=s->count||strcmp(last_pick.uri,s->tracks[last_pick.index].uri)||strcmp(last_pick.instance,client.native_instance)) return -1;
    return can_select()?(int)last_pick.index:-1;
}
static void retry_playing(lv_event_t *event) {
    if(!clicked(event)) return;
    int index=retry_index();
    if(index<0) { spotify_catalog_back();return; }
    select_row((unsigned)index);
}
static void start_select(unsigned index) {
    const cat_track *track=&client.state.tracks[index];
    last_pick.set=true;last_pick.root=root_kind;last_pick.generation=client.state.generation;last_pick.offset=client.state.offset;last_pick.index=index;
    snprintf(last_pick.uri,sizeof last_pick.uri,"%s",track->uri);snprintf(last_pick.instance,sizeof last_pick.instance,"%s",client.native_instance);
    release_cancel("Local play canceled");
    forget_now();
    snprintf(now_track,sizeof now_track,"%s",track->title[0]?track->title:"Untitled");
    snprintf(now_by,sizeof now_by,"%s",track->artist);
    snprintf(now_instance,sizeof now_instance,"%s",client.native_instance);
    now_from=root_kind==ROOT_SEARCH?"Search":root_kind==ROOT_ALBUMS?"Album":
        root_kind==ROOT_PLAYLISTS?"Playlist":"Liked Songs";
    now_before=client.state.playback.generation;now_known=true;
    begin(CAT_SELECT,NULL,0,client.state.generation,index);
    if(cat_busy(&client)&&client.command==CAT_SELECT) { playing_return=VIEW_LIST;view=VIEW_PLAYING;render(); }
    else forget_now();
}
/* After a reply: continue a pending switch only on a settled Stop (sink off, nothing pending) with
 * every fence intact; otherwise cancel. Returns true when the one Select should be sent now. */
static bool switch_step(cat_command command,int result,bool stop_settled) {
    if(!sw.active) return false;
    if(command==CAT_STOP) {
        if(result<0||!client.ok||!client.accepted) { cancel_switch("Couldn't switch tracks");return false; }
        sw.acked=true;
    } else if(result<0) { cancel_switch("Couldn't switch tracks");return false; }   /* no answer is never a go */
    if(!switch_fenced()) { cancel_switch(playback_failed()?NULL:"Track list changed. Tap the song again");return false; }
    if(!sw.acked) return false;
    if(stop_settled) return true;
    if(control_wait!=CAT_STOP) cancel_switch("Couldn't switch tracks");   /* the Stop ended some other way */
    return false;
}
static void library_action(cat_command command,unsigned index);
/* once per opened list and native instance, only when the screen shows nothing for it and nothing is pending */
static void reload_once(void) {
    if(!nothing_loaded||view!=VIEW_LIST||sheet!=SHEET_NONE||sw.active||!can_act()||client.state.error[0]||list_refusal[0]
       ||(reloaded_serial==list_serial&&!strcmp(reloaded_instance,client.native_instance))) return;
    if(root_kind==ROOT_SEARCH&&!query[0]) return;
    reloaded_serial=list_serial;snprintf(reloaded_instance,sizeof reloaded_instance,"%s",client.native_instance);
    if(root_kind==ROOT_LIKED) begin(CAT_SAVED_TRACKS,NULL,0,0,0);
    else if(root_kind==ROOT_SEARCH) begin(CAT_SEARCH,query,0,0,0);
    else library_action(root_kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:CAT_LIBRARY_PLAYLISTS,0);
}
static void tick(lv_timer_t *unused) {
    (void)unused;uint64_t now=sp_now_ms();
    if(art_job.active) { art_collect();if(!art_job.active) render(); }
    if(rel.active&&now>=rel.deadline) { release_cancel("Couldn't stop Spotify. Try again");render(); }   /* e.g. a queue that never disarms */
    if(control_wait!=CAT_STATUS&&now>=control_deadline) { control_wait=CAT_STATUS;valid=false;cancel_switch("Couldn't switch tracks");release_cancel("Couldn't stop Spotify. Try again");render(); }
    local_pause_step(now);
    if(shown_code[0]&&now>=code_deadline) { clear_code();render(); }
    if(cat_busy(&client)) {
        bool was_recovering=recovering();
        cat_command command=client.command;int result=cat_step(&client,now);if(!result) return;
        if(result<0) ownership_step(result,now);
        if(command==CAT_INFO) {
            if(result>0&&rel.active&&strcmp(rel.instance,client.native_instance)) release_cancel("Spotify restarted. Try again");
            if(result>0&&strcmp(pinned_instance,client.native_instance)) {   /* a different native: no earlier failure applies */
                memset(art_failed,0,sizeof art_failed);art_failed_next=0;
                snprintf(pinned_instance,sizeof pinned_instance,"%s",client.native_instance);
            }
            if(result>0&&!client.queue_capable) queue_hold_latch=false;
            valid=false;control_wait=queue_wait=CAT_STATUS;logout_pending=false;clear_page();clear_code();code_fetched=false;code_attempt=0;code_deadline=0;code_instance[0]=0;last_poll=now;
            cancel_switch(NULL);render();
            if(result>0) begin(CAT_STATUS,NULL,0,0,0);else lv_timer_set_period(timer,500);
            return;
        }
        if(command==CAT_QUEUE_STATUS) {   /* a read-only side view: never the catalog state, ownership verdict or a toast */
            if(result<0) valid=false;
            /* a successful view joins the retained verdict (armed progression is Spotify's audio); a failed read never clears it */
            else if(valid&&client.ok) { if(queue_view()) { queue_reads++;queue_hold_latch=queue_holds(); } ownership_step(result,now); }
            release_step(command,result);   /* a lost queue read cancels a release (ambiguity holds); a disarmed view may settle it */
            queue_settle(now);
            lv_timer_set_period(timer,awaiting_code()&&visible?100:rel.active||lp.active?100:visible?500:1000);render();return;
        }
        if(command==CAT_PAIRING) {
            bool matches=result>0&&client.ok&&client.pairing.valid&&awaiting_code()
                &&client.pairing.authorization_id==client.state.authorization.id&&!strcmp(client.pairing.instance,client.native_instance);
            if(matches&&client.request_started<=UINT64_MAX-client.pairing.remaining_ms) {
                uint64_t candidate=client.request_started+client.pairing.remaining_ms;
                if(!code_deadline||candidate<code_deadline) code_deadline=candidate;
                if(now<code_deadline) {
                    const char *code=client.pairing.user_code;size_t length=strlen(code),used=0;
                    for(size_t i=0;i<length;i++) { if(i==16) shown_code[used++]='\n';shown_code[used++]=code[i]; }
                    shown_code[used]=0;
                    lv_obj_set_style_text_font(auth_code,length>12?user_face(14):user_face(20),0);
                    lv_label_set_text_static(auth_code,shown_code);
                } else clear_code();
            } else clear_code();
            cat_clear_pairing(&client);code_fetched=true;
            if(result<0) valid=false;
            last_poll=now;lv_timer_set_period(timer,100);render();return;
        }
        valid=result>0;
        if(valid&&recovering()&&!was_recovering) { control_wait=CAT_STATUS;control_generation=control_deadline=0;clear_page();clear_code();code_fetched=false; }
        if(!valid||!client.state.grant_present||client.state.busy||(client.state.error[0]&&!retained_window())) clear_page();
        else page_visible=true;
        bool control=command==CAT_PAUSE||command==CAT_RESUME||command==CAT_STOP;
        bool stop_settled=control_wait==CAT_STOP&&result>0&&client.ok&&!client.state.playback.failed&&control_confirmed()
            &&!client.state.load_queued&&!client.state.busy;
        /* A refusal clears the pending gesture. The authoritative response state
         * is rendered below; a subsequent user tap uses its current generation. */
        if(control_wait!=CAT_STATUS&&(result<0||!client.ok||client.state.playback.failed||control_confirmed())) control_wait=CAT_STATUS;
        if(control&&result>0&&client.ok&&!client.accepted) control_wait=CAT_STATUS;
        if(library_command(command)&&result>0) {
            if(client.ok&&client.accepted) list_refusal[0]=0;
            else snprintf(list_refusal,sizeof list_refusal,"%s",client.error[0]?client.error:"library_unavailable");
        }
        if(command==CAT_SELECT&&now_known) {
            /* refused: nothing started, so nothing is playing under this name. Unconfirmed (no
             * reply): keep the name only until status shows no load for it. */
            if(result>0&&(!client.ok||!client.accepted)) { forget_now();if(view==VIEW_PLAYING) view=playing_return; }
            else now_accepted=true;
        }
        if(command==CAT_LOGOUT&&result>0&&client.ok) { forget_now();keyboard_forget();sheet=SHEET_NONE;view=VIEW_HOME; }
        bool queue_command=command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS;
        if(queue_command&&(result<0||!client.ok||!client.accepted)) queue_wait=CAT_STATUS;   /* refused or unanswered: nothing queued */
        queue_settle(now);
        update_now();
        if(result>0) ownership_step(result,now);
        release_step(command,result);
        bool fire=switch_step(command,result,stop_settled);
        if(!valid) { clear_code();code_fetched=false; }
        else update_deadline(now);
        if(valid&&!client.state.busy) logout_pending=false;
        if(result<0&&command!=CAT_STATUS) ui_toast(command==CAT_SELECT?"Selection unconfirmed":"Request did not respond");
        else if(result>0&&!client.ok&&command!=CAT_STATUS) ui_toast(message(client.error));
        last_poll=now;lv_timer_set_period(timer,awaiting_code()&&visible?100:rel.active||lp.active?100:visible?500:1000);render();
        if(fire) {
            unsigned index=sw.index;memset(&sw,0,sizeof sw);
            if(can_select()) start_select(index); else ui_toast("Couldn't switch tracks");
            return;
        }
        if(visible&&valid&&awaiting_code()&&!code_fetched&&now<code_deadline) { code_fetched=true;begin(CAT_PAIRING,NULL,0,0,0); }
        else if(visible) reload_once();
        /* the queue view follows every STATUS, a queued next/previous and a control reply from a queue-capable native */
        if(!cat_busy(&client)&&valid&&client.queue_capable&&(command==CAT_STATUS||queue_command||control)) begin(CAT_QUEUE_STATUS,NULL,0,0,0);
    } else if(now-last_poll>=(visible||rel.active?500u:1000u)) { last_poll=now;begin(CAT_STATUS,NULL,0,0,0); }
    else if(shown_code[0]) render();
}
static void open_list(list_root kind) {
    cancel_switch(NULL);list_serial++;
    root_kind=kind;view=VIEW_LIST;pending_title[0]=0;list_refusal[0]=0;last_library=CAT_STATUS;peek=-1;
    lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);
}
static void library_action(cat_command command,unsigned index) {
    const cat_state *s=&client.state;
    pending_title[0]=0;
    if(command==CAT_LIBRARY_OPEN&&index<s->library.entry_count) snprintf(pending_title,sizeof pending_title,"%s",s->library.entries[index].title);
    last_library=command;last_library_index=index;
    begin(command,NULL,0,s->generation,index);
}
static void on_query(const char *value) {
    if(!value||!can_act()) return;
    if(strlen(value)>96) { ui_toast("Use a shorter search"); return; }
    keyboard_remember(value);
    snprintf(query,sizeof query,"%s",value); lv_label_set_text(query_label,query);
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    open_list(ROOT_SEARCH);
    begin(CAT_SEARCH,query,0,0,0);
}
static bool clicked(lv_event_t *event) {
    return lv_event_get_code(event)==LV_EVENT_CLICKED&&!lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED);
}
static void logout(lv_event_t *event) {
    if(!clicked(event)||sheet!=SHEET_CONFIRM||!can_logout()) return;
    sheet=SHEET_NONE;cancel_switch(NULL);art_forget();release_cancel("Signing out of Spotify");local_pause_cancel(NULL);
    logout_pending=true;
    clear_page();
    begin(CAT_LOGOUT,NULL,0,0,0);
}
static void open_account(lv_event_t *event) {
    if(!clicked(event)||!can_logout()) return;
    sheet=SHEET_ACCOUNT;render();
}
static void ask_logout(lv_event_t *event) {
    if(!clicked(event)||!can_logout()) return;
    sheet=SHEET_CONFIRM;render();
}
static void close_sheet(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED) return;
    sheet=SHEET_NONE;render();
}
/* Home starts a new search (the recent ones show while the field is empty); the results' query row edits this one */
static void edit(lv_event_t *event) {
    if(clicked(event)&&visible&&can_act()) keyboard_open(lv_event_get_current_target(event)==query_row?query:"",on_query);
}
static void browse(lv_event_t *event) {
    list_root kind=(list_root)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)||!can_act()) return;
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    open_list(kind);
    if(kind==ROOT_LIKED) begin(CAT_SAVED_TRACKS,NULL,0,0,0);
    else library_action(kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:CAT_LIBRARY_PLAYLISTS,0);
}
static void library_retry(void) {
    const cat_state *s=&client.state;const cat_library *l=library();
    cat_command root=root_kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:CAT_LIBRARY_PLAYLISTS;
    /* a changed library needs its root again; otherwise repeat what failed, if this window still allows it */
    if(strcmp(s->error,"library_changed")&&family_ok()&&l->present) {
        if(last_library==CAT_LIBRARY_OPEN&&containers()&&last_library_index<l->entry_count) { library_action(CAT_LIBRARY_OPEN,last_library_index);return; }
        if(last_library==CAT_LIBRARY_NEXT&&s->has_more) { library_action(CAT_LIBRARY_NEXT,0);return; }
        if(last_library==CAT_LIBRARY_PREVIOUS&&l->can_previous) { library_action(CAT_LIBRARY_PREVIOUS,0);return; }
        if(last_library==CAT_LIBRARY_BACK&&l->can_back) { library_action(CAT_LIBRARY_BACK,0);return; }
    }
    library_action(root,0);
}
static void retry_list(lv_event_t *event) {
    if(!clicked(event)||!can_act()) return;
    cancel_switch(NULL);
    if(library_root()) { clear_page();library_retry();return; }
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    if(root_kind==ROOT_SEARCH&&query[0]) begin(CAT_SEARCH,query,0,0,0); else { root_kind=ROOT_LIKED;begin(CAT_SAVED_TRACKS,NULL,0,0,0); }
}
static void card_button(lv_event_t *event) {
    if(!clicked(event)) return;
    if(!strcmp(lv_label_get_text(state_button_label),"Continue")) {
        if(can_page(true)) library_action(CAT_LIBRARY_NEXT,0);
        return;
    }
    retry_list(event);
}
static void begin_switch(unsigned index) {
    const cat_state *s=&client.state;
    memset(&sw,0,sizeof sw);
    sw.active=true;sw.index=index;sw.offset=s->offset;sw.root=root_kind;sw.catalog_generation=s->generation;
    sw.playback_generation=s->playback.generation;
    snprintf(sw.instance,sizeof sw.instance,"%s",client.native_instance);snprintf(sw.uri,sizeof sw.uri,"%s",s->tracks[index].uri);
    control_wait=CAT_STOP;control_generation=s->playback.generation;control_deadline=sp_now_ms()+15000;
    begin(CAT_STOP,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==CAT_STOP)) { memset(&sw,0,sizeof sw);control_wait=CAT_STATUS; }
    render();
}
static void row_tap(lv_event_t *event) {
    unsigned index=(unsigned)(uintptr_t)lv_event_get_user_data(event);
    if(lv_event_get_code(event)!=LV_EVENT_SHORT_CLICKED||index>=5) return;
    bool current=gesture_current(&row_gestures[index]);
    if(!current||lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED)) return;
    if(containers()) { if(can_open(index)) library_action(CAT_LIBRARY_OPEN,index);return; }
    if(index>=client.state.count) return;
    if(can_select()) select_row(index);
    else if(can_switch()) begin_switch(index);
}
/* hold a row to read its whole title: only that row scrolls, and the release does not select */
static void row_peek(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_LONG_PRESSED) return;
    peek=(int)(uintptr_t)lv_event_get_user_data(event);render();
}
static void page_turn(lv_event_t *event) {
    bool forward=(bool)(uintptr_t)lv_event_get_user_data(event);
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED) return;
    bool current=gesture_current(&page_gestures[forward?1:0]);
    if(!current||!can_page(forward)||lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED)) return;
    cancel_switch(NULL);
    if(library_root()) { library_action(forward?CAT_LIBRARY_NEXT:CAT_LIBRARY_PREVIOUS,0);return; }
    const cat_state *s=&client.state;
    uint32_t offset=forward?s->offset+5:s->offset-5;
    begin(s->query[0]?CAT_SEARCH:CAT_SAVED_TRACKS,s->query[0]?s->query:NULL,offset,s->generation,0);
}
static void authorize(lv_event_t *event) {
    if(!clicked(event)||!can_enroll()) return;
    clear_code();code_fetched=false;begin(CAT_AUTHORIZE,NULL,0,0,0);
}
static void cancel_authorization(lv_event_t *event) {
    if(!clicked(event)||!can_cancel_auth()) return;
    clear_code();code_fetched=true;begin(CAT_CANCEL_AUTH,NULL,0,0,0);
}
static void playback_control(lv_event_t *event) {
    cat_command command=(cat_command)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)||!can_control(command)) return;
    cancel_switch(NULL);
    control_wait=command;control_generation=client.state.playback.generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
}
static void queue_control(lv_event_t *event) {
    cat_command command=(cat_command)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)||!can_queue(command)) return;
    cancel_switch(NULL);
    queue_send(command);
}
static void card_toggle_cb(lv_event_t *event) {
    if(!clicked(event)) return;
    cat_command command=!strcmp(client.state.playback.phase,"paused")?CAT_RESUME:CAT_PAUSE;
    if(!can_control(command)) return;
    control_wait=command;control_generation=client.state.playback.generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
}
static void open_playing(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED||!now_showable()||view==VIEW_PLAYING) return;
    cancel_switch(NULL);
    for(unsigned k=0;k<ART_FAILED;k++) if(art_failed[k].now) art_failed[k].used=false;   /* an explicit reopen may ask again */
    playing_return=view;view=VIEW_PLAYING;render();
}
static void leave_playing(lv_event_t *event) {
    if(lv_event_get_code(event)==LV_EVENT_CLICKED) spotify_catalog_back();
}
static void header_back(lv_event_t *event) {
    if(lv_event_get_code(event)==LV_EVENT_CLICKED&&!spotify_catalog_back()) screen_back();
}
bool spotify_catalog_back(void) {
    if(!panel) return false;
    if(keyboard_close()) return true;   /* the keyboard first: closing it searches nothing */
    if(sheet!=SHEET_NONE) { sheet=sheet==SHEET_CONFIRM&&!recovering()?SHEET_ACCOUNT:SHEET_NONE;render();return true; }
    if(valid&&!client.state.grant_present) return false;   /* sign-in and recovery have no sub-views */
    if(view==VIEW_PLAYING) { view=playing_return==VIEW_PLAYING?VIEW_HOME:playing_return;render();return true; }
    if(view==VIEW_LIST) {
        cancel_switch(NULL);
        const cat_library *l=library();
        /* inside an album or playlist, Back restores the parent window (native: no network request) */
        if(library_root()&&family_ok()&&l->present&&l->can_back&&can_act()&&page_current()) { library_action(CAT_LIBRARY_BACK,0);return true; }
        view=VIEW_HOME;peek=-1;lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);render();return true;
    }
    return false;
}
lv_obj_t *spotify_scroller(void) {
    return list&&visible&&sheet==SHEET_NONE&&!spotify_keyboard_active()&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_flag(panel,LV_OBJ_FLAG_HIDDEN)?list:NULL;
}

/* ---------------- construction ---------------- */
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
/* Spotify's OFFICIAL 2024 icon (spotify_brand_icon.h, generated from the unmodified brand SVG): an A8 coverage mask
 * drawn in Spotify Green, so the arcs stay transparent cutouts. Never scaled at runtime, never below 21 px. */
static void keep_spotify_styles(lv_obj_t *object);
static lv_obj_t *spotify_icon(lv_obj_t *parent,int x,int y,int size) {
    lv_obj_t *icon=lv_image_create(parent);
    lv_image_set_src(icon,size>=40?&spotify_icon_40:&spotify_icon_24);
    lv_obj_set_pos(icon,x,y);lv_obj_set_size(icon,size>=40?40:24,size>=40?40:24);
    lv_obj_set_style_image_recolor(icon,sp(SP_GREEN),0);lv_obj_set_style_image_recolor_opa(icon,LV_OPA_COVER,0);
    lv_obj_clear_flag(icon,LV_OBJ_FLAG_CLICKABLE);lv_obj_add_flag(icon,LV_OBJ_FLAG_EVENT_BUBBLE);
    return icon;
}
/* The Apps launcher tile (apps.c): the brand allows the icon alone as a device app-screen icon. Green on black
 * only, so this one tile is black whatever the theme, with white caption; same size/radius as its neighbours. */
lv_obj_t *spotify_launcher_tile(lv_obj_t *grid,lv_event_cb_t cb,const char *action) {
    lv_obj_t *tile=lv_button_create(grid);lv_obj_remove_style_all(tile);
    lv_obj_set_size(tile,128,108);lv_obj_set_style_radius(tile,18,0);
    lv_obj_set_style_bg_color(tile,sp(SP_INK),0);lv_obj_set_style_bg_opa(tile,LV_OPA_COVER,0);
    lv_obj_set_style_border_width(tile,1,0);lv_obj_set_style_border_color(tile,sp(SP_RAISED),0);
    lv_obj_set_style_border_color(tile,sp(SP_GREEN),LV_STATE_PRESSED);lv_obj_set_style_border_width(tile,2,LV_STATE_PRESSED);
    lv_obj_set_ext_click_area(tile,4);lv_obj_clear_flag(tile,LV_OBJ_FLAG_SCROLLABLE);
    ui_on(tile,cb,LV_EVENT_CLICKED,NULL,action,UI_CORE);
    lv_obj_t *icon=spotify_icon(tile,44,16,40);(void)icon;
    lv_obj_t *label=lv_label_create(tile);lv_label_set_text(label,"Spotify");
    lv_obj_set_style_text_font(label,ui_face(14),0);lv_obj_set_style_text_color(label,sp(SP_TEXT),0);
    lv_obj_align(label,LV_ALIGN_BOTTOM_MID,0,-14);
    keep_spotify_styles(tile);   /* the theme pass restyled it on the device (grey, round): it keeps its brand styling */
    return tile;
}
/* a search glass from primitives (the built-in symbol font has none): a ring and a short handle */
static void magnifier(lv_obj_t *parent) {
    lv_obj_t *ring=box(parent,18,15,13,13,LV_RADIUS_CIRCLE,SP_BG);lv_obj_set_style_bg_opa(ring,LV_OPA_TRANSP,0);
    lv_obj_set_style_border_width(ring,2,0);lv_obj_set_style_border_color(ring,sp(SP_BG),0);
    static const lv_point_precise_t handle[2]={{0,0},{5,5}};
    lv_obj_t *line=lv_line_create(parent);lv_line_set_points(line,handle,2);lv_obj_set_pos(line,29,26);
    lv_obj_set_style_line_width(line,2,0);lv_obj_set_style_line_color(line,sp(SP_BG),0);lv_obj_set_style_line_rounded(line,true,0);
    lv_obj_clear_flag(line,LV_OBJ_FLAG_CLICKABLE);
}
static lv_obj_t *tile(lv_obj_t *parent,int x,const char *name,const char *symbol,list_root kind,const char *action) {
    lv_obj_t *object=button(parent,x,142,100,94,NULL,browse,(void*)(uintptr_t)kind,action);
    lv_obj_set_style_bg_color(object,sp(SP_SURFACE),0);
    lv_obj_t *art=box(object,30,14,40,40,6,kind==ROOT_LIKED?SP_LIKED_A:SP_RAISED);
    if(kind==ROOT_LIKED) { lv_obj_set_style_bg_grad_color(art,sp(SP_LIKED_B),0);lv_obj_set_style_bg_grad_dir(art,LV_GRAD_DIR_VER,0); }
    glyph(art,symbol,ui_face(20),SP_TEXT);
    lv_obj_t *label=caption(object,4,62,92,user_face(14)->line_height+2,user_face(14),SP_TEXT,name);
    lv_label_set_long_mode(label,LV_LABEL_LONG_DOT);
    return object;
}
static void build_header(lv_obj_t *root) {
    back_button=lv_button_create(root);lv_obj_remove_style_all(back_button);
    lv_obj_set_pos(back_button,BACK_X,BACK_Y);lv_obj_set_size(back_button,44,44);lv_obj_set_ext_click_area(back_button,4);
    lv_obj_set_style_radius(back_button,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(back_button,sp(SP_RAISED),LV_STATE_PRESSED);
    lv_obj_set_style_bg_opa(back_button,LV_OPA_COVER,LV_STATE_PRESSED);
    ui_on(back_button,header_back,LV_EVENT_CLICKED,NULL,"nav.back",UI_CORE);
    glyph(back_button,LV_SYMBOL_LEFT,ui_face(20),SP_TEXT);
    header_logo=spotify_icon(root,168,44,24);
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
    home_idle=box(home,56,244,248,56,12,SP_SURFACE);   /* the same slot as the mini-player */
    lv_obj_t *idle_art=box(home_idle,8,8,40,40,4,SP_RAISED);glyph(idle_art,LV_SYMBOL_AUDIO,ui_face(16),SP_TEXT2);
    idle_title=caption(home_idle,56,8,180,user_face(16)->line_height,user_face(16),SP_TEXT,"Nothing playing");
    lv_obj_set_style_text_align(idle_title,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(idle_title,LV_LABEL_LONG_DOT);
    idle_note=caption(home_idle,56,30,180,user_face(14)->line_height,user_face(14),SP_TEXT2,"Pick a song to start");
    lv_obj_set_style_text_align(idle_note,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(idle_note,LV_LABEL_LONG_DOT);
    /* the card spans the toggle too (a mini-player), so the toggle no longer floats beside it */
    home_card=button(home,56,244,248,56,NULL,open_playing,NULL,"spotify.nowplaying.open");
    lv_obj_set_style_bg_color(home_card,sp(SP_SURFACE),0);
    lv_obj_t *card_art=box(home_card,8,8,40,40,4,SP_RAISED);lv_obj_set_style_clip_corner(card_art,true,0);
    card_note=glyph(card_art,LV_SYMBOL_AUDIO,ui_face(16),SP_GREEN);
    /* the Now Playing cover (148 px) shown at 40 px: one fetch serves both, so opening Now Playing shows it at once */
    card_image=lv_image_create(card_art);lv_obj_set_size(card_image,40,40);lv_obj_center(card_image);
    lv_image_set_inner_align(card_image,LV_IMAGE_ALIGN_STRETCH);lv_obj_clear_flag(card_image,LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_flag(card_image,LV_OBJ_FLAG_EVENT_BUBBLE);hidden(card_image,true);
    card_title=caption(home_card,56,8,132,user_face(16)->line_height,user_face(16),SP_TEXT,"");
    lv_obj_set_style_text_align(card_title,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(card_title,LV_LABEL_LONG_DOT);
    card_artist=caption(home_card,56,30,132,user_face(14)->line_height,user_face(14),SP_TEXT2,"");
    lv_obj_set_style_text_align(card_artist,LV_TEXT_ALIGN_LEFT,0);lv_label_set_long_mode(card_artist,LV_LABEL_LONG_DOT);
    card_toggle=button(home,256,248,44,48,NULL,card_toggle_cb,NULL,"spotify.playback.toggle");
    lv_obj_set_style_radius(card_toggle,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(card_toggle,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(card_toggle,LV_OPA_COVER,LV_STATE_PRESSED);
    card_glyph=glyph(card_toggle,LV_SYMBOL_PAUSE,ui_face(20),SP_TEXT);
    home_account=outline(home,126,308,108,36,NULL,open_account,NULL,"spotify.account.open");
    lv_obj_set_ext_click_area(home_account,4);
    lv_obj_t *account=lv_label_create(home_account);lv_label_set_text(account,"Account");
    lv_obj_set_style_text_font(account,user_face(14),0);lv_obj_set_style_text_color(account,sp(SP_TEXT2),0);lv_obj_center(account);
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
    lv_obj_set_style_pad_row(list,4,0); lv_obj_set_flex_flow(list,LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(list,LV_FLEX_ALIGN_START,LV_FLEX_ALIGN_CENTER,LV_FLEX_ALIGN_CENTER);
    lv_obj_set_scroll_dir(list,LV_DIR_VER); lv_obj_set_scrollbar_mode(list,LV_SCROLLBAR_MODE_ACTIVE);
    lv_obj_add_flag(list,LV_OBJ_FLAG_SCROLL_MOMENTUM);
    lv_obj_add_event_cb(list,art_scrolled,LV_EVENT_SCROLL_END,NULL);   /* rows that scroll into view may want art */
    lv_obj_add_event_cb(list,list_scrolling,LV_EVENT_SCROLL,NULL);
    list_head=box(list,0,0,COL_W,HEAD_H,0,SP_BG);lv_obj_set_style_bg_opa(list_head,LV_OPA_TRANSP,0);
    head_title=caption(list_head,8,4,COL_W-16,ui_face(16)->line_height+2,ui_face(16),SP_TEXT,"Liked Songs");lv_label_set_long_mode(head_title,LV_LABEL_LONG_DOT);
    head_sub=caption(list_head,8,28,COL_W-16,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"");lv_label_set_long_mode(head_sub,LV_LABEL_LONG_DOT);
    query_row=button(list,0,0,COL_W,48,NULL,edit,NULL,"spotify.catalog.query");
    lv_obj_set_style_radius(query_row,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(query_row,sp(SP_TEXT),0);
    lv_obj_set_style_bg_color(query_row,sp(SP_TEXT2),LV_STATE_PRESSED);
    magnifier(query_row);
    query_label=lv_label_create(query_row); lv_label_set_text(query_label,"");
    lv_obj_set_style_text_font(query_label,user_face(16),0); lv_obj_set_style_text_color(query_label,sp(SP_BG),0);
    lv_obj_set_width(query_label,COL_W-48-60); lv_label_set_long_mode(query_label,LV_LABEL_LONG_DOT); lv_obj_align(query_label,LV_ALIGN_LEFT_MID,44,0);
    range_label=lv_label_create(query_row); lv_label_set_text(range_label,"");
    lv_obj_set_style_text_font(range_label,user_face(14),0); lv_obj_set_style_text_color(range_label,sp(SP_RAISED),0); lv_obj_align(range_label,LV_ALIGN_RIGHT_MID,-18,0);
    note_label=lv_label_create(list); lv_obj_set_width(note_label,COL_W-16); lv_label_set_long_mode(note_label,LV_LABEL_LONG_WRAP);
    lv_obj_set_style_text_font(note_label,user_face(14),0); lv_obj_set_style_text_color(note_label,sp(SP_TEXT2),0);
    lv_obj_set_style_text_align(note_label,LV_TEXT_ALIGN_CENTER,0); lv_label_set_text(note_label,"");
    retry_row=outline(list,0,0,160,PAGE_H,"Try again",retry_list,NULL,"spotify.catalog.retry");
    previous=page_button(LV_SYMBOL_UP "  Previous 5",false,"spotify.catalog.previous",COL_W);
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
    for(unsigned i=0;i<5;i++) {
        rows[i]=button(list,0,0,COL_W,ROW_H,NULL,NULL,NULL,NULL);
        lv_obj_set_style_bg_opa(rows[i],LV_OPA_TRANSP,0);lv_obj_set_style_bg_opa(rows[i],LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_style_radius(rows[i],8,0);
        ui_on(rows[i],row_tap,LV_EVENT_SHORT_CLICKED,(void*)(uintptr_t)i,"spotify.catalog.result",UI_CORE);
        lv_obj_add_event_cb(rows[i],row_peek,LV_EVENT_LONG_PRESSED,(void*)(uintptr_t)i);
        lv_obj_add_event_cb(rows[i],catalog_press,LV_EVENT_PRESSED,&row_gestures[i]);
        /* neutral art placeholder; artwork transport comes separately (DESIGN.md section 6) */
        lv_obj_t *art=box(rows[i],6,8,42,42,4,SP_RAISED);lv_obj_set_style_clip_corner(art,true,0);
        row_glyphs[i]=glyph(art,LV_SYMBOL_AUDIO,ui_face(16),SP_TEXT2);
        row_images[i]=art_image(art,42);
        titles[i]=lv_label_create(rows[i]); lv_obj_set_pos(titles[i],60,top); lv_obj_set_size(titles[i],COL_W-72,title_height);
        lv_obj_set_style_text_font(titles[i],user_face(16),0); lv_obj_set_style_text_color(titles[i],sp(SP_TEXT),0); lv_label_set_long_mode(titles[i],LV_LABEL_LONG_DOT); lv_label_set_text(titles[i],"");
        subtitles[i]=lv_label_create(rows[i]); lv_obj_set_pos(subtitles[i],60,top+title_height+2); lv_obj_set_size(subtitles[i],COL_W-72,sub_height);
        lv_obj_set_style_text_font(subtitles[i],user_face(14),0); lv_obj_set_style_text_color(subtitles[i],sp(SP_TEXT2),0); lv_label_set_long_mode(subtitles[i],LV_LABEL_LONG_DOT); lv_label_set_text(subtitles[i],"");
        chevrons[i]=glyph(rows[i],LV_SYMBOL_RIGHT,ui_face(16),SP_TEXT2);lv_obj_align(chevrons[i],LV_ALIGN_RIGHT_MID,-12,0);
    }
    next=page_button("Show 5 more",true,"spotify.catalog.next",200);
    footer_label=lv_label_create(list); lv_obj_set_width(footer_label,COL_W); lv_label_set_text(footer_label,"");
    lv_obj_set_style_text_font(footer_label,user_face(14),0); lv_obj_set_style_text_color(footer_label,sp(SP_TEXT2),0);
    lv_obj_set_style_text_align(footer_label,LV_TEXT_ALIGN_CENTER,0); lv_obj_set_style_pad_ver(footer_label,8,0);
    /* the bottom slot under the column (114..246 x 300..344) opens Now Playing; it never covers rows */
    pill=button(root,114,300,132,44,NULL,open_playing,NULL,"spotify.nowplaying.open");
    lv_obj_set_style_radius(pill,LV_RADIUS_CIRCLE,0);lv_obj_set_ext_click_area(pill,4);
    lv_obj_t *eq=glyph(pill,LV_SYMBOL_AUDIO,ui_face(16),SP_GREEN);lv_obj_align(eq,LV_ALIGN_LEFT_MID,14,0);
    pill_text=lv_label_create(pill); lv_obj_set_width(pill_text,82); lv_label_set_long_mode(pill_text,LV_LABEL_LONG_DOT); lv_label_set_text(pill_text,"");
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
static void build_playing(lv_obj_t *root) {
    now_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(now_panel,LV_OPA_TRANSP,0);lv_obj_remove_flag(now_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    now_collapse=button(now_panel,110,18,140,36,NULL,leave_playing,NULL,"spotify.nowplaying.collapse");
    lv_obj_set_style_radius(now_collapse,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_opa(now_collapse,LV_OPA_TRANSP,0);
    lv_obj_set_style_bg_opa(now_collapse,LV_OPA_COVER,LV_STATE_PRESSED);lv_obj_set_ext_click_area(now_collapse,6);
    /* the progress ring hugs the glass (radius 166..170), drawn first so everything else sits on top of it */
    now_ring=lv_arc_create(now_panel);lv_obj_remove_style_all(now_ring);
    lv_obj_set_pos(now_ring,10,10);lv_obj_set_size(now_ring,340,340);lv_obj_clear_flag(now_ring,LV_OBJ_FLAG_CLICKABLE);
    lv_arc_set_rotation(now_ring,270);lv_arc_set_bg_angles(now_ring,0,360);lv_arc_set_range(now_ring,0,1000);lv_arc_set_value(now_ring,0);
    lv_obj_set_style_arc_width(now_ring,4,LV_PART_MAIN);lv_obj_set_style_arc_color(now_ring,sp(SP_RAISED),LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(now_ring,true,LV_PART_MAIN);
    lv_obj_set_style_arc_width(now_ring,4,LV_PART_INDICATOR);lv_obj_set_style_arc_color(now_ring,sp(SP_GREEN),LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(now_ring,true,LV_PART_INDICATOR);
    lv_obj_set_style_bg_opa(now_ring,LV_OPA_TRANSP,LV_PART_KNOB);lv_obj_set_style_pad_all(now_ring,0,LV_PART_KNOB);
    lv_obj_add_flag(now_ring,LV_OBJ_FLAG_HIDDEN);lv_obj_move_to_index(now_ring,0);
    /* the source line carries the Spotify attribution inline instead of a badge floating beside the cover */
    lv_obj_t *mark=spotify_icon(now_collapse,6,6,24);(void)mark;
    now_collapse_label=lv_label_create(now_collapse);lv_obj_set_width(now_collapse_label,100);lv_label_set_long_mode(now_collapse_label,LV_LABEL_LONG_DOT);
    lv_obj_set_style_text_font(now_collapse_label,user_face(14),0);lv_obj_set_style_text_color(now_collapse_label,sp(SP_TEXT2),0);
    lv_obj_set_style_text_align(now_collapse_label,LV_TEXT_ALIGN_LEFT,0);lv_obj_align(now_collapse_label,LV_ALIGN_LEFT_MID,34,0);lv_label_set_text(now_collapse_label,"");
    /* the 148 px cover (layout N1): the real Spotify art when its exact binding holds, else a neutral placeholder;
     * art is never invented, cropped, scaled or overlaid. The icon in the source line attributes it to Spotify. */
    lv_obj_t *cover=box(now_panel,106,54,148,148,8,SP_RAISED);lv_obj_set_style_clip_corner(cover,true,0);
    now_glyph=glyph(cover,LV_SYMBOL_AUDIO,theme_font_base(20),SP_TEXT2);
    now_image=art_image(cover,148);
    int title_h=user_face(20)->line_height+2, artist_h=user_face(16)->line_height+2;
    /* title + one second line fit between the cover and the controls at 258: the artist, or the playback state
     * when it says more than the Pause/Resume button already does */
    int title_y=202, artist_y=title_y+title_h, state_y=artist_y;
    now_title=caption(now_panel,50,title_y,260,title_h,user_face(20),SP_TEXT,"");lv_label_set_long_mode(now_title,LV_LABEL_LONG_SCROLL_CIRCULAR);
    now_artist=caption(now_panel,60,artist_y,240,artist_h,user_face(16),SP_TEXT2,"");lv_label_set_long_mode(now_artist,LV_LABEL_LONG_DOT);
    now_state=caption(now_panel,60,state_y,240,artist_h,user_face(16),SP_GREEN,"");lv_label_set_long_mode(now_state,LV_LABEL_LONG_DOT);
    stop_button=transport(now_panel,88,264,48,LV_SYMBOL_STOP,ui_face(20),playback_control,(void*)(uintptr_t)CAT_STOP,"spotify.playback.stop");
    pause_button=primary(now_panel,150,258,60,60,NULL,playback_control,(void*)(uintptr_t)CAT_PAUSE,"spotify.playback.pause");
    glyph(pause_button,LV_SYMBOL_PAUSE,theme_font_base(20),SP_INK);
    resume_button=primary(now_panel,150,258,60,60,NULL,playback_control,(void*)(uintptr_t)CAT_RESUME,"spotify.playback.resume");
    glyph(resume_button,LV_SYMBOL_PLAY,theme_font_base(20),SP_INK);
    now_list=transport(now_panel,224,264,48,LV_SYMBOL_LIST,ui_face(20),leave_playing,NULL,"spotify.nowplaying.list");
    prev_button=transport(now_panel,88,264,48,LV_SYMBOL_PREV,ui_face(20),queue_control,(void*)(uintptr_t)CAT_QUEUE_PREVIOUS,"spotify.queue.previous");
    next_button=transport(now_panel,224,264,48,LV_SYMBOL_NEXT,ui_face(20),queue_control,(void*)(uintptr_t)CAT_QUEUE_NEXT,"spotify.queue.next");
    hidden(prev_button,true);hidden(next_button,true);
    /* elapsed / length under the transport row, only while both are known */
    now_time=caption(now_panel,130,322,100,ui_face(14)->line_height+2,ui_face(14),SP_TEXT2,"");hidden(now_time,true);
    now_back=outline(now_panel,116,266,128,44,"Back to list",leave_playing,NULL,"spotify.nowplaying.back");
    now_retry=primary(now_panel,116,266,128,44,"Try again",retry_playing,NULL,"spotify.nowplaying.retry");hidden(now_retry,true);
}
static void build_auth(lv_obj_t *root) {
    auth_panel=box(root,0,0,360,360,0,SP_BG);lv_obj_set_style_bg_opa(auth_panel,LV_OPA_TRANSP,0);lv_obj_remove_flag(auth_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    spotify_icon(auth_panel,160,88,40);
    auth_title=caption(auth_panel,50,138,260,ui_face(16)->line_height+4,ui_face(16),SP_TEXT,"");lv_label_set_long_mode(auth_title,LV_LABEL_LONG_DOT);
    auth_hint=caption(auth_panel,55,166,250,2*user_face(14)->line_height+4,user_face(14),SP_TEXT2,"");
    auth_code_box=box(auth_panel,70,212,220,44,12,SP_RAISED);
    auth_code=lv_label_create(auth_code_box);lv_obj_set_width(auth_code,212);
    lv_obj_set_style_text_font(auth_code,user_face(20),0);lv_obj_set_style_text_color(auth_code,sp(SP_TEXT),0);lv_obj_set_style_text_align(auth_code,LV_TEXT_ALIGN_CENTER,0);
    lv_label_set_text_static(auth_code,shown_code);lv_obj_center(auth_code);
    auth_time=caption(auth_panel,90,258,180,user_face(14)->line_height+2,user_face(14),SP_TEXT2,"");
    sign_in=primary(auth_panel,100,248,160,52,"Sign in",authorize,NULL,"spotify.signin.begin");
    cancel_auth=outline(auth_panel,116,284,128,40,"Cancel",cancel_authorization,NULL,"spotify.signin.cancel");
    /* recovery keeps Stop and a confirm-gated Sign out */
    playback_label=caption(auth_panel,60,214,240,user_face(14)->line_height+2,user_face(14),SP_TEXT,"");
    recovery_stop=button(auth_panel,72,248,104,48,"Stop",playback_control,(void*)(uintptr_t)CAT_STOP,"spotify.recovery.stop");
    recovery_signout=outline(auth_panel,184,248,104,48,"Sign out",ask_logout,NULL,"spotify.recovery.signout");
}
static lv_obj_t *sheet_card(lv_obj_t *parent) {
    lv_obj_t *card=box(parent,50,100,260,190,32,SP_SURFACE);lv_obj_remove_flag(card,LV_OBJ_FLAG_EVENT_BUBBLE);
    lv_obj_add_flag(card,LV_OBJ_FLAG_CLICKABLE);
    return card;
}
static void build_sheets(lv_obj_t *root) {
    /* a scrim that takes every tap, and a card in the middle of the glass */
    sheet_panel=box(root,0,0,360,360,0,SP_INK);lv_obj_set_style_bg_opa(sheet_panel,LV_OPA_70,0);
    lv_obj_add_flag(sheet_panel,LV_OBJ_FLAG_CLICKABLE);lv_obj_remove_flag(sheet_panel,LV_OBJ_FLAG_EVENT_BUBBLE);
    sheet_account=sheet_card(sheet_panel);
    spotify_icon(sheet_account,118,12,24);
    caption(sheet_account,10,42,240,ui_face(16)->line_height+4,ui_face(16),SP_TEXT,"Spotify");
    lv_obj_t *detail=caption(sheet_account,16,68,228,2*user_face(14)->line_height+4,user_face(14),SP_TEXT2,"Signed in. DISC remembers\nyou after restart.");
    lv_label_set_long_mode(detail,LV_LABEL_LONG_WRAP);
    account_signout=outline(sheet_account,22,128,104,48,"Sign out",ask_logout,NULL,"spotify.signout.begin");
    lv_obj_set_style_border_color(account_signout,sp(SP_DANGER),0);lv_obj_set_style_text_color(lv_obj_get_child(account_signout,0),sp(SP_DANGER),0);
    lv_obj_t *close=button(sheet_account,134,128,104,48,"Close",close_sheet,NULL,"spotify.sheet.close");
    lv_obj_set_style_radius(close,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(close,sp(SP_TEXT),0);
    lv_obj_set_style_text_color(lv_obj_get_child(close,0),sp(SP_INK),0);
    sheet_confirm=sheet_card(sheet_panel);
    caption(sheet_confirm,10,30,240,ui_face(16)->line_height+4,ui_face(16),SP_TEXT,"Sign out of Spotify?");
    detail=caption(sheet_confirm,16,60,228,2*user_face(14)->line_height+4,user_face(14),SP_TEXT2,"To sign in again, you'll need\na phone or computer.");
    lv_label_set_long_mode(detail,LV_LABEL_LONG_WRAP);
    outline(sheet_confirm,22,128,104,48,"Cancel",close_sheet,NULL,"spotify.signout.cancel");
    confirm_signout=button(sheet_confirm,134,128,104,48,"Sign out",logout,NULL,"spotify.signout.confirm");
    lv_obj_set_style_radius(confirm_signout,LV_RADIUS_CIRCLE,0);lv_obj_set_style_bg_color(confirm_signout,sp(SP_DANGER),0);
    lv_obj_set_style_text_color(lv_obj_get_child(confirm_signout,0),sp(SP_INK),0);
    hidden(sheet_panel,true);
}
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
    last_library=CAT_STATUS;pending_title[0]=list_refusal[0]=0;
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
