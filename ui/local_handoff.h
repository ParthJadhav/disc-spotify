/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_LOCAL_HANDOFF_H
#define DISC_LOCAL_HANDOFF_H
#include <stdint.h>
/* One retained local playback intent while Spotify is stopped for it (main.c's play entry points).
 * Typed and bounded: a copy of exactly what the entry point was called with, nothing resolved later. */
typedef enum { LH_NONE, LH_LIST, LH_PLAYLIST, LH_PLAN, LH_BOOK, LH_JUMP, LH_SOURCE_MODE } lh_kind;
typedef struct {
    lh_kind kind;
    int list_type, pos, build_idx;      /* LIST: ui_play_list_ex(list_type, text, pos, build_idx); PLAYLIST/JUMP: pos */
    long id;                            /* PLAYLIST: pid; BOOK: resume_ms; PLAN: song_id */
    char text[400];                     /* LIST name, BOOK path, PLAN name */
    int *ids; int count;                /* PLAN: a private copy of the queue (freed here) */
} lh_intent;
#define LH_PLAN_MAX 20000               /* bounded copy: larger plans are refused while Spotify holds audio */
/* 1 = go ahead now (Spotify does not hold the audio path, or this is the retained intent running);
 * 0 = retained until Spotify has stopped, or refused (toasted). Takes ownership of in->ids either way. */
int lh_gate(lh_intent *in);
int lh_pending(void);                   /* an intent is waiting for Spotify to stop */
int ui_local_intent_run(const lh_intent *in);   /* main.c: the entry point the intent came from, once */
#endif
