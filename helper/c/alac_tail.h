/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_ALAC_TAIL_H
#define DISC_ALAC_TAIL_H
#include <stddef.h>
#include <stdint.h>
#define DISC_ALAC_TAIL_MAX_FRAMES 352u
#define DISC_ALAC_TAIL_MAX_PARTIAL_FRAMES 351u
#define DISC_ALAC_TAIL_BYTES_PER_FRAME 4u
/* Partial packet: 23-bit header, 32-bit sample count, samples, END, pad. */
#define DISC_ALAC_TAIL_PARTIAL_OVERHEAD 8u
/* Largest packet this API can return: a 351-frame partial packet is
 * 1412 bytes, the same as the 352-frame full packet. */
#define DISC_ALAC_TAIL_MAX_PACKET_BYTES 1412u
/* PCM input is `frames` interleaved stereo frames, signed S16 little endian,
 * exactly 4 * frames bytes, 1 <= frames <= 352. Output is one uncompressed
 * ALAC frame for a receiver configured with ALAC frame length 352, not an
 * RTP/AES packet.
 *   frames == 352: delegates unchanged to the held disc_alac352_pack and
 *                  returns its result (1412 bytes, partial flag 0).
 *   frames 1..351: partial flag 1, explicit 32-bit sample count `frames`,
 *                  returns 4 * frames + 8 bytes.
 * Caller supplies accessible input/output memory. NULL, frames outside
 * 1..352, wrong input length, insufficient capacity, numeric address
 * overflow or overlap returns 0 without writes. Success leaves output bytes
 * beyond the returned length untouched and never modifies the input. */
size_t disc_alac_tail_pack(const uint8_t *pcm, size_t pcm_bytes, size_t frames,
                           uint8_t *out, size_t out_capacity);
#endif
