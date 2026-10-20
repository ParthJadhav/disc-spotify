/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Local hand-off (local_handoff.h). #included by main.c (the pinned Makefile's source list is not edited), so
 * every file-scope name carries the lh_ prefix. The Stop itself and the "settled" observation belong to the one
 * Spotify catalog owner (spotify_release_begin); this file only keeps the intent and runs it exactly once.
 * Rules: one intent at a time; a newer one replaces the older (the older never runs); a cancelled, refused or
 * changed release drops it with a message and the user taps again; the intent runs only from
 * ui_local_intent_ready for the release it was attached to. */
#include "local_handoff.h"
#include "spotify_catalog.h"
#include <stdlib.h>
#include <string.h>

void ui_toast(const char *msg);
static lh_intent lh_held;
static uint64_t lh_serial;               /* the release the held intent waits for (0 while it is being attached) */
static int lh_running;                   /* the retained intent is executing: its own nested entry calls go ahead */
int lh_pending(void) { return lh_held.kind != LH_NONE; }
static void lh_drop(void) { free(lh_held.ids); memset(&lh_held, 0, sizeof lh_held); lh_serial = 0; }
/* a held source switch shows its row "switching" in Working Mode: a newer different intent must un-mark it (#56) */
static void lh_forget_source(lh_kind next) { if(lh_held.kind == LH_SOURCE_MODE && next != LH_SOURCE_MODE) modes_spotify_source_cancel(); }
int lh_gate(lh_intent *in) {
    if(lh_running || !spotify_owns_audio()) {
        if(lh_held.kind != LH_NONE && !lh_running) { lh_forget_source(in->kind); lh_drop(); }   /* Spotify already released: a newer direct play wins */
        free(in->ids); in->ids = NULL;
        return 1;
    }
    if(in->kind == LH_PLAN && (in->count <= 0 || in->count > LH_PLAN_MAX)) { free(in->ids); in->ids = NULL; ui_toast("Stop Spotify first"); return 0; }
    int replacing = lh_held.kind != LH_NONE;
    lh_forget_source(in->kind);
    uint64_t serial = lh_serial;
    free(lh_held.ids);
    lh_held = *in; in->ids = NULL;       /* the newest intent; an older one is gone for good */
    if(!replacing) {
        lh_serial = 0;
        serial = spotify_release_begin();
        if(!serial) { lh_drop(); return 0; }   /* refused: already toasted */
    }
    lh_serial = serial;
    ui_toast(lh_held.kind == LH_SOURCE_MODE ? "Stopping Spotify to switch..." : "Stopping Spotify...");
    return 0;
}
void ui_local_intent_ready(uint64_t serial) {
    if(!serial || serial != lh_serial || lh_held.kind == LH_NONE) return;
    lh_intent run = lh_held;             /* taken out before running: it can never run twice */
    memset(&lh_held, 0, sizeof lh_held); lh_serial = 0;
    lh_running = 1;
    ui_local_intent_run(&run);
    lh_running = 0;
    free(run.ids);
}
void ui_local_intent_cancel(uint64_t serial, const char *why) {
    if(!serial || serial != lh_serial || lh_held.kind == LH_NONE) return;
    int source = lh_held.kind == LH_SOURCE_MODE;
    lh_drop();
    if(source) modes_spotify_source_cancel();   /* un-mark the row that was shown switching */
    ui_toast(why && *why ? why : "Couldn't play. Try again");   /* neutral: the answer to a local tap, not a Spotify error */
}
