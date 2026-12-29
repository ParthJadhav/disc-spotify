/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_CATALOG_H
#define DISC_SPOTIFY_CATALOG_H
#include "lvgl/lvgl.h"
#include <stdbool.h>
#include <stdint.h>
void spotify_catalog_create(lv_obj_t *root);
void spotify_catalog_visibility(bool visible);
/* the panel is off (screen asleep): the status loop slows down; turning it back on polls at once */
void spotify_catalog_screen_off(bool off);
/* the panel is dimmed (or off): nothing animates endlessly (the title marquee, a row peek, the keyboard caret) */
void spotify_catalog_dimmed(bool dimmed);
/* header Back: pops the Spotify view stack; false when the screen itself should close */
bool spotify_catalog_back(void);
/* true while a finger is scrubbing the Now Playing ring: main.c's nav gestures leave that touch alone */
bool spotify_scrubbing(void);
/* main.c's release edge, after lv_timer_handler() and before any gesture: the finger is up, so no scrub outlives it */
void spotify_scrub_release(void);
bool spotify_service_restarting(void);   /* Restart SpotiDisc's child is running (main.c holds a theme reload) */

/* ---- shared playback ownership (the one catalog client keeps polling while the screen is hidden) ----
 * spotify_owns_audio: native Spotify holds the audio path (loading/playing/paused, sink running, a Select,
 * control or release in flight) or, while native cannot be reached, last did. Local playback, transport,
 * seek and output/source switches must not act on the stock player meanwhile. */
bool spotify_owns_audio(void);
/* Home/Quick Settings show Spotify (owns audio, or its session ended and no local play happened since) */
bool spotify_home_source(void);
bool spotify_home_playing(void);
/* Stock transport entry (ui_transport_command). Returns SPOTIFY_TRANSPORT_LOCAL when the stock player owns it,
 * 1 when Spotify took a play/pause, -1 when refused (toasted): next/prev/seek are not Spotify controls. */
enum { SPOTIFY_TOGGLE, SPOTIFY_NEXT, SPOTIFY_PREV };
#define SPOTIFY_TRANSPORT_LOCAL 2
int spotify_transport(int which);
/* the Home card while Spotify is the source: open Spotify's Now Playing */
void spotify_open_now_playing(void);
/* a local play was actually sent: Home returns to the stock player */
void spotify_note_local_play(void);
/* Local hand-off: stop Spotify for one retained local intent. Returns the release serial (0 = refused, toasted).
 * While one is running the same serial is returned. The catalog later calls exactly one of
 * ui_local_intent_ready(serial) (stopped and settled: run the intent once) or ui_local_intent_cancel(serial, why). */
uint64_t spotify_release_begin(void);
void ui_local_intent_ready(uint64_t serial);
void ui_local_intent_cancel(uint64_t serial, const char *why);
/* local side, for Spotify Select: local music audibly playing on the local source; pause it once */
bool ui_local_audio_playing(void);
int ui_local_pause(void);
bool ui_spotify_source_ok(void);   /* DISC is on the local source with no source/output switch in flight */
void ui_stock_now_playing_resync(void);   /* Home returns to the stock player: push its metadata again */
/* the Apps launcher's Riffnook tile: its mark and PRODUCT_NAME (apps.c) */
lv_obj_t *spotify_launcher_tile(lv_obj_t *grid,lv_event_cb_t cb,const char *action);
/* the mark alone, centred on black, for a flavor's own app rows: large (40 px, Disco's 46 px tiles) or 24 px (its 28 px
 * icon slots). The caller gives the tile its shape and an opaque ground */
void spotify_shelf_mark(lv_obj_t *tile, bool large);
/* the mark at 80 px, centred in parent, for a flavor's app landing page (Disco's 128 px circle). The ground is the
 * caller's, and black */
lv_obj_t *spotify_landing_mark(lv_obj_t *parent);
#endif
