/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef SPOTIDISC_HOST_H
#define SPOTIDISC_HOST_H
#include <stdbool.h>
/* Snapshot on the UI thread. A missing/unknown observation must be false for
 * ready and true for busy. Mode 0 is local; Disco mode 5 is stock AirPlay.
 * Native ownership remains spotify_owns_audio(), including uncertainty. */
typedef struct {
    bool ready;
    int source_mode;
    bool switch_pending;
    bool output_busy;
    bool other_receiver_busy;
} sp_host_state;
bool sp_host_can_acquire(const sp_host_state *state);
/* A fresh UI cannot infer receiver availability from absence of a prior owner.
 * Other integrations wait for one valid, pinned native status that shows free. */
bool sp_host_native_free(bool valid, bool pinned, bool owns_audio);
bool spotify_audio_observed_free(void);
/* proc is a fixed host path (/proc in production), never device environment.
 * Errors count as present; this only refuses admission and never kills. */
bool sp_host_process_present(const char *proc, const char *argv0);
#endif
