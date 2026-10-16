/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_ALAC352_H
#define DISC_ALAC352_H
#include <stddef.h>
#include <stdint.h>
#define DISC_ALAC352_FRAMES 352u
#define DISC_ALAC352_PCM_BYTES 1408u
#define DISC_ALAC352_PACKET_BYTES 1412u
/* PCM input is 352 interleaved stereo frames, signed S16 little endian.
 * Output is one uncompressed ALAC frame, not an RTP/AES packet.
 * The receiver's configured ALAC frame length MUST be 352.
 * Caller supplies accessible input/output memory. NULL, wrong input length,
 * insufficient capacity, address overflow or overlap returns 0 without writes.
 * Success returns 1412 and leaves output bytes beyond that boundary untouched. */
size_t disc_alac352_pack(const uint8_t *pcm, size_t pcm_bytes,
                        uint8_t *out, size_t out_capacity);
#endif

