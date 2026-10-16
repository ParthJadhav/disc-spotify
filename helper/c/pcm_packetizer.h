/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_PCM_PACKETIZER_H
#define DISC_PCM_PACKETIZER_H
#include <stddef.h>
#include <stdint.h>
#define DISC_PCM_CARRY_BYTES 1404u
#define DISC_PCM_INPUT_MAX 4096u
enum disc_pcm_state { DISC_PCM_IDLE, DISC_PCM_ACTIVE, DISC_PCM_BUSY,
                      DISC_PCM_STOPPED, DISC_PCM_FAILED };
enum disc_pcm_result { DISC_PCM_INVALID, DISC_PCM_OK, DISC_PCM_SEND_FAILED };
struct disc_pcm_packetizer {
    uint8_t carry[DISC_PCM_CARRY_BYTES];
    size_t frames;
    enum disc_pcm_state state;
};
/* Synchronous borrowed packet (not RTP/AES): return 1 only after accepting
 * the complete packet, 0 on failure. No retries, reentry, retention or direct
 * mutation of this object from the callback. Feed input remains borrowed
 * and unchanged until disc_pcm_feed returns; the callback must not modify
 * that input. Acceptance is not playout. */
typedef int (*disc_pcm_emit)(void *, const uint8_t *, size_t, size_t);
/* All pointers refer to accessible memory; object initialized to all zero.
 * Single caller/thread. Input cannot overlap the object. Flat uintptr_t
 * ordering is an admitted platform precondition. No allocations/devices.
 * Invalid requests leave the object unchanged and invoke no callback. */
enum disc_pcm_result disc_pcm_begin(struct disc_pcm_packetizer *);
enum disc_pcm_result disc_pcm_feed(struct disc_pcm_packetizer *,
    const uint8_t *, size_t, disc_pcm_emit, void *);
enum disc_pcm_result disc_pcm_discard(struct disc_pcm_packetizer *);
enum disc_pcm_result disc_pcm_finish(struct disc_pcm_packetizer *,
    disc_pcm_emit, void *);
#endif
