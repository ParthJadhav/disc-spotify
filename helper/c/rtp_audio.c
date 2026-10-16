/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "rtp_audio.h"
#include <string.h>

static void put32(uint8_t *p, uint32_t value)
{
    p[0] = (uint8_t)(value >> 24);
    p[1] = (uint8_t)(value >> 16);
    p[2] = (uint8_t)(value >> 8);
    p[3] = (uint8_t)value;
}

size_t disc_rtp_audio_pack(const uint8_t *body, size_t body_bytes, size_t frames,
                          uint16_t sequence, uint32_t timestamp, uint32_t ssrc,
                          int marker, uint8_t *out, size_t capacity)
{
    size_t expected, need;
    uintptr_t input_start, output_start;
    if (body == NULL || out == NULL || frames < 1u || frames > 352u ||
        (marker != 0 && marker != 1))
        return 0;
    expected = frames == 352u ? DISC_RTP_PAYLOAD_MAX : frames * 4u + 8u;
    if (body_bytes != expected) return 0;
    need = DISC_RTP_HEADER_BYTES + expected;
    if (capacity < need) return 0;
    input_start = (uintptr_t)body;
    output_start = (uintptr_t)out;
    if ((uintmax_t)body_bytes > (uintmax_t)(UINTPTR_MAX - input_start) ||
        (uintmax_t)need > (uintmax_t)(UINTPTR_MAX - output_start))
        return 0;
    if (input_start < output_start + need &&
        output_start < input_start + body_bytes)
        return 0;
    out[0] = 0x80u;
    out[1] = (uint8_t)(96u | (marker ? 0x80u : 0u));
    out[2] = (uint8_t)(sequence >> 8);
    out[3] = (uint8_t)sequence;
    put32(out + 4u, timestamp);
    put32(out + 8u, ssrc);
    memcpy(out + DISC_RTP_HEADER_BYTES, body, body_bytes);
    return need;
}

