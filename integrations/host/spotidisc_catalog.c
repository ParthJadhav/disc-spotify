/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Compile this wrapper instead of spotify_catalog.c. Keep the shared module in
 * ui/ unchanged; access its existing authoritative status, never a second IPC
 * client or a timing heuristic for receiver ownership. */
#include "spotidisc_host.h"
#include "spotify_catalog.c"
bool spotify_audio_observed_free(void) {
    /* STATUS alone can say stopped before the first queue view arrives. An
     * armed/pending native queue is also a receiver owner. */
    return sp_host_native_free(valid, client.native_pinned, spotify_owns_audio())
        && (!client.queue_capable || queue_view() != NULL);
}
