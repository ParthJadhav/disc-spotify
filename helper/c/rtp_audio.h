/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_RTP_AUDIO_H
#define DISC_RTP_AUDIO_H
#include <stddef.h>
#include <stdint.h>
#define DISC_RTP_HEADER_BYTES 12u
#define DISC_RTP_PAYLOAD_MAX 1412u
#define DISC_RTP_PACKET_MAX 1424u
/* Stateless RTP v2/PT96 header plus one opaque, already encrypted ALAC body.
 * frames is 1..352; body length is 4*frames+8 for 1..351, 1412 for 352.
 * marker is exactly 0 or 1. All wire integers use network byte order.
 * P/X/CC are zero. This function does not encrypt or inspect body content.
 *
 * For admitted requests, caller supplies body_bytes readable input bytes and
 * capacity writable output bytes, with no concurrent modification. Invalid
 * arguments are refused before any buffer access; non-NULL pointer values
 * must still be valid object pointers. Flat uintptr_t ordering must be
 * admitted by the platform. NULL, invalid marker/frame count/body length,
 * insufficient output capacity, numeric overflow of the actual read/write
 * ranges, or overlap returns 0 before any read or write. Only the returned
 * output prefix is written; spare capacity is untouched and is not part of
 * the overlap/address check. No allocation, state, I/O, crypto or clock.
 *
 * The session owner chooses fresh sequence/timestamp/SSRC after entropy
 * admission, maintains them and advances after confirmed whole-datagram
 * submission. RTP timestamp advances by the number of sample frames, including
 * a partial tail. This API's success means bytes formed, not sent or played. */
size_t disc_rtp_audio_pack(const uint8_t *body, size_t body_bytes, size_t frames,
                          uint16_t sequence, uint32_t timestamp, uint32_t ssrc,
                          int marker, uint8_t *out, size_t capacity);
#endif
