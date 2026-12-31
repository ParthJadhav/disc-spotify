/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_ART_H
#define DISC_SPOTIFY_ART_H
#include <stdbool.h>
#include <stdint.h>
/* One background worker for Spotify artwork (spotify-art/README.md wire). The main (LVGL) thread submits at most
 * one wanted image; the worker fetches it in <=3072-byte chunks over the catalog socket, decodes it with the
 * Spotify decoder mode and hands back top-down RGB888 pixels. The worker never touches LVGL, never retries,
 * and a newer submit or a cancel supersedes whatever it is doing. */
enum { SPOTIFY_ART_DONE = 1, SPOTIFY_ART_FAILED, SPOTIFY_ART_STALE };
typedef struct {
    uint64_t serial;                        /* the main thread's job identity, nonzero */
    char socket[108], instance[33], image_id[33];
    uint64_t native_inode, native_device;   /* the socket the main client pinned at INFO */
    uint64_t generation, epoch;             /* catalog generation and art epoch the handle belongs to */
    unsigned size;                          /* 64 (row, 42 px), 300 (cover, 148 px) or 360 (the 300 px image decoded
                                             * to 360 px for the full-circle Now Playing) */
} spotify_art_job;
typedef struct {
    uint64_t serial;
    int status;                             /* SPOTIFY_ART_*: STALE = the bindings moved on, not a failure */
    unsigned side;                          /* 42, 148 or 360 */
    uint8_t *pixels;                        /* side*side*3 bytes B,G,R (LVGL RGB888) when DONE; free with spotify_art_free */
} spotify_art_result;
bool spotify_art_submit(const spotify_art_job *job);   /* false: no worker could be started */
void spotify_art_cancel(void);
/* The process is about to end: cancel, take no more jobs, and wait at most ms for the worker to stop its decoder and remove
 * its own staging files. False: it did not finish in time. */
bool spotify_art_shutdown(unsigned ms);
bool spotify_art_take(spotify_art_result *out);
void spotify_art_free(uint8_t *pixels);
#endif
