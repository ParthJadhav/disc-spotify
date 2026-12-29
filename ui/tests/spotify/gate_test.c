/* SPDX-License-Identifier: GPL-3.0-or-later */
/* ui/spotify_gate.c on its own, with the shipping catalog_ipc.c: which command each state admits, and how each pending
 * operation settles. No LVGL, socket or clock. */
#include "spotify_gate.h"
#include <stdio.h>
#include <string.h>

static int checks, failures;
#define CHECK(x, ...) do { checks++; if (!(x)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); puts(""); } } while (0)
#define SET(field, text) snprintf(field, sizeof field, "%s", text)

static cat_client c;
static gate_pending w;
static bool visible, valid;
static cat_state *const s = &c.state;
static cat_playback *const p = &c.state.playback;
static cat_queue *const q = &c.queue;
static gate_view view(void) { return (gate_view){ &c, &w, visible, valid }; }
static void sending(cat_command command) { c.fd = 3; c.command = command; }

/* ---- the states a gate opens in ---- */
static void idle(void) {
    memset(&c, 0, sizeof c); memset(&w, 0, sizeof w); c.fd = -1; visible = valid = true;
    c.native_pinned = c.queue_capable = c.shuffle_capable = c.repeat_capable = c.save_capable = c.seek_capable = c.recovery_retry_capable = true;
    SET(c.native_instance, "one"); SET(s->phase, "ready"); SET(s->authorization.phase, "complete");
    s->grant_present = s->paging_qualified = s->has_more = true; s->generation = 7; s->offset = 20; s->count = 2;
    SET(s->tracks[1].uri, "spotify:track:b"); SET(p->phase, "idle");
}
static void playing(void) {
    idle(); SET(p->phase, "playing"); p->sink_running = true; p->generation = 4;
    q->present = q->has_current = q->has_saved = q->can_next = q->can_previous = true;
    SET(q->instance, "one"); SET(q->kind, "context"); q->generation = 4;
}
static void paused(void) { playing(); SET(p->phase, "paused"); p->sink_running = false; }
static void failed(void) { idle(); SET(p->phase, "failed"); p->failed = true; }
static void albums(void) {
    idle(); s->library.present = s->library.can_previous = true; SET(s->library.view, "albums"); s->library.entry_count = 2;
}
static void signed_out(void) { idle(); s->grant_present = false; SET(s->phase, "signed_out"); SET(s->authorization.phase, "idle"); }
static void refused(void) { signed_out(); SET(s->error, "premium_required"); }
static void broken(void) { signed_out(); SET(s->phase, "error"); SET(s->error, "authorization_changed"); }
static void awaiting(void) {
    signed_out(); SET(s->phase, "ready"); SET(s->authorization.phase, "awaiting_user");
    s->authorization.id = 1; s->authorization.cancelable = true; s->authorization.remaining_ms = 1000;
}
static void recovering(void) { signed_out(); SET(s->phase, "recovering"); s->recovery.present = true; s->recovery.retry_in_ms = 900; }

/* ---- the gates ---- */
static bool g_browse(void) { return gate_browse(view()); }
static bool g_open(void) { return gate_open(view(), 1); }
static bool g_library_page(void) { return gate_page(view(), true, true, 20); }
static bool g_track_page(void) { return gate_page(view(), false, true, 20); }
static bool g_select(void) { return gate_select(view()); }
static bool g_switch(void) { return gate_switch(view()); }
static bool g_pause(void) { return gate_control(view(), CAT_PAUSE); }
static bool g_resume(void) { return gate_control(view(), CAT_RESUME); }
static bool g_stop(void) { return gate_control(view(), CAT_STOP); }
static bool g_next(void) { return gate_step(view(), CAT_QUEUE_NEXT); }
static bool g_shuffle(void) { return gate_setting(view(), CAT_SHUFFLE); }
static bool g_like(void) { return gate_setting(view(), CAT_SAVE); }
static bool g_seek(void) { return gate_seek(view()); }
static bool g_enroll(void) { return gate_enroll(view()); }
static bool g_erase(void) { return gate_erase(view()); }
static bool g_logout(void) { return gate_logout(view()); }
static bool g_restart(void) { return gate_restart(view()); }
static bool g_cancel(void) { return gate_cancel_auth(view()); }
static bool g_pairing(void) { return gate_pairing(view()); }
static bool g_retry(void) { return gate_recovery_retry(view()); }

/* ---- one thing in the way at a time ---- */
static void block(char what) {
    switch (what) {
    case 'h': visible = false; break;                                  /* another screen shows */
    case 'i': valid = false; break;                                    /* the last exchange failed */
    case 'u': c.native_pinned = false; break;
    case 'l': w.logout = true; break;
    case 'g': s->grant_present = !s->grant_present; break;             /* no grant; for the sign-in gates, one */
    case 'a': SET(s->authorization.phase, "idle"); break;              /* granted, the sign-in not complete */
    case 'b': s->busy = true; break;
    case 'q': s->load_queued = true; break;
    case 'C': w.control.command = CAT_PAUSE; break;                    /* our own operations in flight */
    case 'T': w.step.command = CAT_QUEUE_NEXT; break;
    case 'S': w.setting.command = CAT_SAVE; break;
    case 'P': p->control_pending = true; break;                        /* native's */
    case 'r': sending(CAT_SEEK); break;                                /* on the wire */
    case 'c': sending(CAT_LIBRARY_OPEN); break;
    case 'o': sending(CAT_QUEUE_STATUS); break;
    case 'k': sending(CAT_PAIRING); break;
    case 'f': p->failed = true; break;
    case 'j': p->join_complete = true; break;
    case 'Q': q->pending = true; break;
    case 'e': SET(s->error, "library_limit"); break;
    }
}
/* a letter: that alone refuses the command. '.': it does not matter to this one */
static const char columns[] = "hiulgabqCTSPrcokfjQe";
static const struct { const char *name; void (*state)(void); bool (*gate)(void); const char *refuses; } gates[] = {
    /*                                       hiulgabqCTSPrcokfjQe */
    { "browse",           idle,       g_browse,       "hi.lg.bqC..Prc.k...." },
    { "open album",       albums,     g_open,         "hiulg.bqC..Prc.k...." },   /* over an error: the last window stays */
    { "next albums",      albums,     g_library_page, "hiulg.bqC..Prc.k...." },
    { "next tracks",      idle,       g_track_page,   "hiulg.bqC..Prc.k...e" },
    { "select",           idle,       g_select,       "hi.lg.bqC..Prc.k.j.e" },   /* failed: the retry below */
    { "select (retry)",   failed,     g_select,       "hiulgabqC...rc.k...e" },   /* a failed Player's own flags are stale */
    { "switch",           playing,    g_switch,       "hiulgabqC..Prc.kfj.e" },
    { "pause",            playing,    g_pause,        ".iulga..C..Prc.kfj.." },   /* hidden too: Home, Quick Settings */
    { "resume",           paused,     g_resume,       ".iulga..C..Prc.kfj.." },
    { "stop",             playing,    g_stop,         ".iulga..C..Pr..kfj.." },   /* cancels a catalog load */
    { "next",             playing,    g_next,         ".iulga..CT.Prc.kfjQ." },
    { "shuffle",          playing,    g_shuffle,      ".iulga..CTSPrc.kf.Q." },
    { "like",             playing,    g_like,         ".iulga..CTSPrc.kf.Q." },
    { "seek",             playing,    g_seek,         ".i......CT.P.c..f..." },   /* checked under a moving finger */
    { "sign in",          signed_out, g_enroll,       "hiulg.b............." },   /* never blinks with a poll or request */
    { "erase sign-in",    refused,    g_erase,        "hiulg.b.....rc.k...e" },
    { "sign out",         playing,    g_logout,       ".iulga..C..Pr..k...." },
    { "sign out (retry)", recovering, g_logout,       ".iulg.......rc.k...e" },
    { "restart sign-in",  broken,     g_restart,      "hiulg.b.....rc.k...." },
    { "cancel sign-in",   awaiting,   g_cancel,       "hiu.g.......rc......" },   /* cancels a pair-code fetch */
    { "fetch pair code",  awaiting,   g_pairing,      "hiu.ga......rc.k...." },
    { "try again",        recovering, g_retry,        ".iulg.......rc.k...e" },
};
static void matrix(void) {
    for (unsigned g = 0; g < sizeof gates / sizeof *gates; g++) {
        gates[g].state(); CHECK(gates[g].gate(), "%s: open in its own state", gates[g].name);
        char got[sizeof columns] = {0};
        for (unsigned i = 0; columns[i]; i++) { gates[g].state(); block(columns[i]); got[i] = gates[g].gate() ? '.' : columns[i]; }
        CHECK(!strcmp(got, gates[g].refuses), "%s: refused by %s, want %s", gates[g].name, got, gates[g].refuses);
    }
}

/* ---- what the matrix cannot say ---- */
static void by_phase(void) {
    playing(); CHECK(!g_resume() && !gate_control(view(), CAT_SELECT), "playing: no Resume; not a control");
    p->sink_running = false; CHECK(!g_pause() && g_stop(), "starting (sink off): Stop only");
    playing(); p->load_pending = true; CHECK(!g_pause() && !g_seek() && g_stop() && g_next(), "loading: Stop and Next");
    paused(); CHECK(!g_pause(), "paused: no Pause");
    idle(); CHECK(!g_stop() && !g_seek(), "idle: nothing to stop");
    idle(); s->busy = true; CHECK(g_stop(), "Stop ends a busy native");
    idle(); w.queue_latch = true; CHECK(g_stop(), "Stop reaches an unproven queue");
    idle(); q->present = q->auto_enabled = true; SET(q->instance, "one"); SET(q->kind, "context"); CHECK(g_stop(), "Stop disarms a queue");
    SET(q->instance, "two"); CHECK(!g_stop() && !gate_queue(view()), "another native's view says nothing");
    playing(); q->generation = 3; CHECK(!g_next() && !g_like() && gate_queue(view()) && !gate_queue_now(view()), "a view of the last song steps nothing");
    playing(); q->can_next = false; CHECK(!g_next() && gate_step(view(), CAT_QUEUE_PREVIOUS), "the last song: Previous only");
    playing(); q->has_saved = false; CHECK(!g_like() && g_shuffle(), "no Like without its state");
    playing(); c.shuffle_capable = false; CHECK(!g_shuffle() && gate_setting(view(), CAT_REPEAT) && g_like(), "each setting by its own capability");
    /* restoring a session: Pause and Resume edit what it will do, whatever the Player shows */
    playing(); s->reconnecting = true; CHECK(g_pause() && g_resume() && g_stop() && !g_seek() && !g_retry(), "reconnecting: both ways, and Stop");
    w.control.command = CAT_STOP; CHECK(!g_pause() && g_logout(), "one at a time; Sign out overrides it");
    recovering(); CHECK(g_stop() && !g_pause(), "signing in again: Stop only");
    s->recovery.retry_in_ms = 0; CHECK(!g_retry(), "an attempt runs");
    albums(); CHECK(!g_select() && !gate_open(view(), 2), "albums are opened, not played");
    s->has_more = false; CHECK(!g_library_page() && gate_page(view(), true, false, 20), "the last page: back only");
    idle(); s->offset = UINT32_MAX - 19; CHECK(!g_track_page(), "the offset cannot wrap");
    s->offset = 19; CHECK(!gate_page(view(), false, false, 20), "nor go below 0");
    /* signing in again after a refusal or a failed save */
    refused(); CHECK(g_enroll() && g_logout() && !g_restart(), "refused: a new sign-in or the erase");
    broken(); CHECK(!g_enroll() && !g_logout(), "an error a sign-in cannot clear");
    SET(s->error, "vault_failed"); CHECK(!g_erase() && gate_vault_trouble(s), "unsaved: only once INFO advertised the erase");
    c.auth_recovery_capable = true; CHECK(g_erase() && g_enroll() && !g_restart(), "unsaved: erase or replace");
    refused(); SET(s->phase, "ready"); CHECK(!gate_refusal(s), "a reason counts signed out");
    SET(s->error, "logout_failed"); CHECK(gate_refusal(s), "a failed erase anywhere");
    /* begin()'s rule for a request in flight */
    idle(); sending(CAT_STATUS); CHECK(gate_preempts(&c, CAT_SELECT), "a poll yields");
    sending(CAT_SAVED_TRACKS); CHECK(gate_preempts(&c, CAT_STOP) && gate_preempts(&c, CAT_LOGOUT) && !gate_preempts(&c, CAT_PAUSE), "a load, to Stop and Sign out");
    sending(CAT_PAIRING); CHECK(gate_preempts(&c, CAT_CANCEL_AUTH) && !gate_preempts(&c, CAT_STOP), "a code fetch, to Cancel");
}

/* ---- pending operations ---- */
static void all_pending(void) {
    playing();
    w.control = (gate_op){ CAT_PAUSE, 0, 4, 100 }; w.step = (gate_op){ CAT_QUEUE_NEXT, 0, 4, 100 }; w.setting = (gate_op){ CAT_SHUFFLE, 1, 4, 100 };
}
/* a letter per slot still busy */
static const char *busy(void) {
    static char text[4];
    snprintf(text, sizeof text, "%s%s%s", gate_busy(&w.control) ? "C" : "", gate_busy(&w.step) ? "T" : "", gate_busy(&w.setting) ? "S" : "");
    return text;
}
#define BUSY(want, ...) do { CHECK(!strcmp(busy(), want), __VA_ARGS__); } while (0)
static bool reply(cat_command command, bool ok, bool accepted, uint64_t now) {
    c.ok = ok; c.accepted = accepted; return gate_reply(view(), &w, command, true, now);
}
static void overlap(void) {
    /* a Stop goes out over a step and a setting; each then ends by its own evidence, in any order */
    playing(); w.step = (gate_op){ CAT_QUEUE_NEXT, 0, 4, 100 }; w.setting = (gate_op){ CAT_SHUFFLE, 1, 4, 100 };
    CHECK(g_stop() && g_pause(), "a step and a setting never hold a control back");
    all_pending(); reply(CAT_STATUS, true, false, 1); BUSY("CTS", "nothing shown yet: all three wait");
    q->shuffle = true; gate_queue_reply(view(), &w, 2); BUSY("CT", "the view shows shuffle on: only that ends");
    SET(p->phase, "paused"); p->sink_running = false; reply(CAT_STATUS, true, false, 3); BUSY("T", "Paused: only the control ends");
    p->generation = 5; reply(CAT_STATUS, true, false, 4); BUSY("T", "a new song, its view still the old one's");
    q->generation = 5; gate_queue_reply(view(), &w, 5); BUSY("", "its view: the step ends");
    /* a refusal ends its own operation; a failed exchange of any kind also ends the control */
    all_pending(); reply(CAT_PAUSE, true, false, 1); BUSY("TS", "Pause refused");
    all_pending(); reply(CAT_QUEUE_NEXT, true, false, 1); BUSY("CS", "Next refused");
    all_pending(); reply(CAT_SHUFFLE, true, false, 1); BUSY("CT", "Shuffle refused");
    all_pending(); reply(CAT_STATUS, false, false, 1); BUSY("TS", "a refused poll");
    all_pending(); reply(CAT_PAUSE, true, true, 1); BUSY("CTS", "accepted is not done");
    all_pending(); s->reconnecting = true; reply(CAT_PAUSE, true, true, 1); BUSY("TS", "but is while a session is restored");
    all_pending(); w.control.command = CAT_STOP; s->reconnecting = true; reply(CAT_STOP, true, true, 1); BUSY("CTS", "a Stop is still followed there");
    all_pending(); p->failed = true; reply(CAT_STATUS, true, false, 1); BUSY("", "a failed Player ends all three");
    all_pending(); valid = false; gate_queue_reply(view(), &w, 1); BUSY("C", "a lost queue read says nothing about the control");
    /* deadlines */
    all_pending(); w.step.deadline = 50; reply(CAT_STATUS, true, false, 50); BUSY("CS", "each on its own clock");
    CHECK(!gate_expired(&w.control, 99) && gate_expired(&w.control, 100) && !gate_expired(&w.step, 999), "a free slot never expires");
    /* never settled by the state from before the command itself is answered */
    all_pending(); q->shuffle = true; sending(CAT_SHUFFLE); gate_queue_reply(view(), &w, 1); BUSY("CTS", "Shuffle still on the wire");
    /* a request that never left; a new pin */
    all_pending(); w.logout = true; gate_send_failed(&w, CAT_STATUS); BUSY("TS", "a failed poll: only the control"); CHECK(w.logout, "sign-out kept");
    all_pending(); gate_send_failed(&w, CAT_QUEUE_NEXT); BUSY("S", "Next never left");
    all_pending(); w.logout = true; gate_send_failed(&w, CAT_LOGOUT); CHECK(!w.logout, "Sign out never left");
    all_pending(); w.logout = w.queue_latch = w.load.pending = true; w.load.owned = 3; gate_repinned(&w, false); BUSY("S", "a new pin leaves a setting to its views");
    CHECK(!w.logout && w.queue_latch && w.load.pending && w.load.owned == 3, "the same native: its list and queue stand");
    gate_repinned(&w, true); CHECK(!w.load.pending && !w.load.owned && w.queue_latch, "another native owns no list; the queue is still unproven");
}
static void settling(void) {
    /* the settled Stop a Select may follow */
    static const char *const phases[] = { "stopped", "idle" };
    for (unsigned i = 0; i < 2; i++) {
        playing(); w.control = (gate_op){ CAT_STOP, 0, 4, 100 };
        CHECK(!reply(CAT_STOP, true, true, 1) && gate_busy(&w.control), "Stop accepted, still playing");
        SET(p->phase, phases[i]); CHECK(!reply(CAT_STATUS, true, false, 2) && gate_busy(&w.control), "%s, sink still on", phases[i]);
        p->sink_running = false; s->busy = true; CHECK(!reply(CAT_STATUS, true, false, 3) && !gate_busy(&w.control), "%s while busy: over, but no Select", phases[i]);
        s->busy = false; w.control = (gate_op){ CAT_STOP, 0, 4, 100 }; CHECK(reply(CAT_STATUS, true, false, 4) && !gate_busy(&w.control), "%s: settled", phases[i]);
        CHECK(!reply(CAT_STATUS, true, false, 5), "%s: said once", phases[i]);
        w.control = (gate_op){ CAT_STOP, 0, 3, 100 }; CHECK(!reply(CAT_STATUS, true, false, 6) && gate_busy(&w.control), "another playback's stop");
        w.control.generation = 4; c.ok = true; CHECK(!gate_reply(view(), &w, CAT_STATUS, false, 7) && !gate_busy(&w.control), "no answer is never a go");
    }
    /* steps: native can answer one without a new generation */
    all_pending(); q->pending = true; SET(q->error, "queue_limit"); gate_queue_reply(view(), &w, 1); BUSY("CTS", "still pending");
    q->pending = false; gate_queue_reply(view(), &w, 1); BUSY("CS", "an error ends the step");
    all_pending(); SET(q->kind, "none"); gate_queue_reply(view(), &w, 1); BUSY("C", "no queue left: neither a step nor a setting");
    all_pending(); q->present = false; gate_queue_reply(view(), &w, 1); BUSY("CT", "no view yet: the step waits, the setting has nothing to follow");
    /* settings */
    all_pending(); w.setting = (gate_op){ CAT_REPEAT, CAT_REPEAT_TRACK, 4, 100 }; q->repeat = CAT_REPEAT_CONTEXT; gate_queue_reply(view(), &w, 1); BUSY("CTS", "another repeat mode");
    q->repeat = CAT_REPEAT_TRACK; gate_queue_reply(view(), &w, 1); BUSY("CT", "the asked one");
    all_pending(); SET(q->error, "save_failed"); gate_queue_reply(view(), &w, 1); BUSY("CS", "a failed Like is not Shuffle's");
    w.setting = (gate_op){ CAT_SAVE, 1, 4, 100 }; gate_queue_reply(view(), &w, 1); BUSY("C", "it is the Like's");
    /* sign-out */
    signed_out(); w.logout = true; s->busy = true; gate_logout_reply(view(), &w, CAT_STATUS); CHECK(w.logout, "signing out");
    s->busy = false; valid = false; gate_logout_reply(view(), &w, CAT_STATUS); CHECK(w.logout, "no answer");
    valid = true; gate_logout_reply(view(), &w, CAT_STATUS); CHECK(!w.logout, "signed out");
    refused(); w.logout = c.ok = c.accepted = true; gate_logout_reply(view(), &w, CAT_LOGOUT); CHECK(w.logout, "an accepted erase waits for the STATUS that shows it");
    gate_logout_reply(view(), &w, CAT_STATUS); CHECK(!w.logout, "that STATUS");
    refused(); w.logout = c.ok = true; gate_logout_reply(view(), &w, CAT_LOGOUT); CHECK(!w.logout, "a refused erase");
}
/* list 3 asked for its window at catalog generation 7 */
static void loading(void) { albums(); w.load.owned = 2; gate_load_accepted(&c, &w, 3); }
static void loads(void) {
#define LOAD(want_pending, want_owned, ...) do { gate_load_reply(view(), &w, 3); CHECK(w.load.pending == (want_pending) && w.load.owned == (want_owned), __VA_ARGS__); } while (0)
    loading(); s->busy = true; LOAD(true, 2, "loading: the window is still the old list's");
    s->busy = false; s->generation = 6; LOAD(true, 2, "a state from before it");
    s->generation = 7; valid = false; LOAD(true, 2, "no answer");
    valid = true; LOAD(false, 3, "committed");
    loading(); SET(s->phase, "error"); SET(s->error, "library_unavailable"); LOAD(false, 2, "failed: the retained window is not this list's");
    SET(s->error, ""); SET(s->phase, "ready"); LOAD(false, 2, "nor once a Pause cleared the error");
    loading(); SET(s->phase, "error"); LOAD(false, 2, "the error cleared before the first look");
    loading(); s->library.present = false; LOAD(false, 2, "no library window");
    loading(); SET(c.native_instance, "two"); LOAD(false, 2, "another native");
    loading(); gate_load_reply(view(), &w, 4); CHECK(!w.load.pending && w.load.owned == 2, "another list was opened meanwhile");
}
static void rows(void) {
    gate_row row;
    idle(); gate_row_take(&row, &c, 1); CHECK(gate_row_holds(&row, &c), "the row as tapped");
    p->generation++; CHECK(gate_row_holds(&row, &c), "playback moves on: the row is the catalog's");
#define MOVED(change, ...) do { idle(); change; CHECK(!gate_row_holds(&row, &c), __VA_ARGS__); } while (0)
    MOVED(s->generation++, "reloaded"); MOVED(s->offset = 0, "paged"); MOVED(s->count = 1, "shorter"); MOVED(SET(s->tracks[1].uri, "spotify:track:c"), "another song there");
    MOVED(SET(c.native_instance, "two"), "another native"); MOVED(c.native_pinned = false, "unpinned");
    MOVED((s->library.present = true, SET(s->library.view, "albums")), "albums now");
}
int main(void) {
    matrix(); by_phase(); overlap(); settling(); loads(); rows();
    printf("spotify gate: %d checks, %d failures\n%s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures != 0;
}
