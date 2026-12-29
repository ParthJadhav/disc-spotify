/* SPDX-License-Identifier: GPL-3.0-or-later */
/* What the Spotify screen may ask native for right now, and what it has asked for and not yet seen done.
 *
 * Pure decisions over the last parsed STATUS / queue view, the request in flight and the pending state below: no LVGL,
 * no I/O, no clock of its own (deadlines take `now`). Compiled separately (spotify_gate.c); spotify_catalog.c is the
 * caller that draws, sends and speaks. What only the screen knows (which list is open, the scrub, the hand-off to local
 * music) stays there and is added to these answers. Tests: ui/tests/spotify/gate_test.c. */
#ifndef DISC_SPOTIFY_GATE_H
#define DISC_SPOTIFY_GATE_H
#include "catalog_ipc.h"

/* ---- pending state ----
 * One request is on the wire at a time, but its effect takes longer than its reply. Each kind has its own slot because
 * they overlap legitimately: a Stop goes out while a Like settles, Pause while a next track is still on its way. A
 * zeroed slot is free (CAT_STATUS is never pending). */
typedef struct {
    cat_command command;
    int value;                  /* a setting's asked value */
    uint64_t generation;        /* the playback it was sent for */
    uint64_t deadline;
} gate_op;
#define GATE_CONTROL_MS 15000u  /* Pause, Resume, Stop */
#define GATE_STEP_MS 15000u     /* next, previous */
#define GATE_SETTING_MS 6000u   /* shuffle, repeat, Like */

typedef struct {
    gate_op control, step, setting;
    bool logout;                /* sign-out sent: everything else waits for it */
    /* once a queue view showed native can start audio by itself, true until a FRESH view of the current pin shows it
     * disarmed: a re-pinned native's first STATUS (stopped, sink off) must not read as free before its queue view */
    bool queue_latch;
    /* a library request native accepted, and the opened list (the screen's serial, never 0) whose own window native then
     * committed: native keeps the last good window through loading and errors, so a window alone proves nothing (#46) */
    struct { bool pending; uint64_t serial, generation, owned; char instance[33]; } load;
} gate_pending;

/* what every question is asked against; built fresh for each one, so it is never stale */
typedef struct {
    const cat_client *client;
    const gate_pending *pending;
    bool visible;               /* the Spotify screen is on the glass */
    bool valid;                 /* the last exchange with native succeeded */
} gate_view;

static inline bool gate_busy(const gate_op *op) { return op->command!=CAT_STATUS; }
static inline bool gate_expired(const gate_op *op,uint64_t now) { return gate_busy(op)&&now>=op->deadline; }
static inline void gate_clear(gate_op *op) { *op=(gate_op){0}; }

/* pending: its transitions */
void gate_send_failed(gate_pending *pending,cat_command command);        /* the request never left */
void gate_repinned(gate_pending *pending,bool other_native);             /* INFO answered, or failed to */
/* a STATUS-shaped reply (any command's) is in: settle what it answers. True when it is the settled end of a pending
 * Stop (stopped, sink off, nothing queued), which alone lets a Select follow */
bool gate_reply(gate_view v,gate_pending *pending,cat_command command,bool answered,uint64_t now);
void gate_queue_reply(gate_view v,gate_pending *pending,uint64_t now);   /* a queue view is in (or failed) */
void gate_logout_reply(gate_view v,gate_pending *pending,cat_command command);
void gate_load_accepted(const cat_client *client,gate_pending *pending,uint64_t list_serial);
void gate_load_reply(gate_view v,gate_pending *pending,uint64_t list_serial);

/* a tapped row: it may be acted on later only while the very same window still holds the very same song there */
typedef struct { char instance[33], uri[37]; uint64_t generation; uint32_t offset; unsigned index; } gate_row;
void gate_row_take(gate_row *row,const cat_client *client,unsigned index);
bool gate_row_holds(const gate_row *row,const cat_client *client);

/* ---- requests ---- */
bool gate_is_poll(cat_command command);              /* STATUS and the queue view chained after it */
bool gate_is_library(cat_command command);
bool gate_loading_catalog(const cat_client *client); /* a catalog load is on the wire */
bool gate_preempts(const cat_client *client,cat_command command);   /* command may cancel the request in flight */

/* ---- what native says ---- */
bool gate_playback_failed(const cat_state *state);
bool gate_playback_active(const cat_playback *playback);
const cat_queue *gate_queue(gate_view v);            /* this native's queue view, or NULL */
const cat_queue *gate_queue_now(gate_view v);        /* the same, when its current item is what plays */
bool gate_queue_holds(gate_view v);                  /* native may start audio by itself */
bool gate_recovery_shape(const cat_state *state);    /* signing in from the saved grant, or restoring a track */
bool gate_awaiting_code(gate_view v);
bool gate_signin_error(gate_view v);                 /* signed out on an error a new sign-in cannot clear */
const char *gate_refusal(const cat_state *state);    /* v8.7: why the saved sign-in was refused, or NULL */
bool gate_vault_trouble(const cat_state *state);      /* the sign-in failed to save, or may not be saved */
bool gate_erasable(const cat_client *client);        /* a refused or unsaved sign-in native lets us erase or replace */

/* ---- may it be sent? ---- */
bool gate_browse(gate_view v);                       /* open, search, reload: anything that replaces the catalog window */
bool gate_control(gate_view v,cat_command command);  /* Pause, Resume, Stop */
bool gate_step(gate_view v,cat_command command);     /* next, previous */
bool gate_setting(gate_view v,cat_command command);  /* shuffle, repeat, Like */
bool gate_seek(gate_view v);
/* on a window the screen knows to be the open list's own, as last drawn */
bool gate_select(gate_view v);
bool gate_switch(gate_view v);                       /* another row while a song plays: Stop, then Select */
bool gate_open(gate_view v,unsigned index);
bool gate_page(gate_view v,bool library,bool forward,unsigned rows);
/* signing in and out */
bool gate_enroll(gate_view v);
bool gate_logout(gate_view v);
bool gate_erase(gate_view v);                        /* Logout without a grant */
bool gate_recovery_retry(gate_view v);
bool gate_restart(gate_view v);
bool gate_cancel_auth(gate_view v);
bool gate_pairing(gate_view v);                      /* fetch the pair code again */
#endif
