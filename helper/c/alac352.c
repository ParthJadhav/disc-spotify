/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "alac352.h"

size_t disc_alac352_pack(const uint8_t *pcm, size_t pcm_bytes,
                        uint8_t *out, size_t out_capacity)
{
    uintptr_t in_start, out_start;
    uint32_t carry = 1u; /* seven remaining header bits, escape flag set */
    size_t sample, at = 2u;

    if (pcm == NULL || out == NULL ||
        pcm_bytes != DISC_ALAC352_PCM_BYTES ||
        out_capacity < DISC_ALAC352_PACKET_BYTES)
        return 0;
    in_start = (uintptr_t)pcm;
    out_start = (uintptr_t)out;
    if (in_start > UINTPTR_MAX - DISC_ALAC352_PCM_BYTES ||
        out_start > UINTPTR_MAX - DISC_ALAC352_PACKET_BYTES)
        return 0;
    if (in_start < out_start + DISC_ALAC352_PACKET_BYTES &&
        out_start < in_start + DISC_ALAC352_PCM_BYTES)
        return 0;

    /* Stereo element 001, instance 0000, twelve unused zero bits,
     * partial-frame 0, bytes-shifted 00, uncompressed 1: 23 bits. */
    out[0] = 0x20u;
    out[1] = 0u;
    for (sample = 0; sample < DISC_ALAC352_FRAMES * 2u; sample++) {
        uint32_t value = (uint32_t)pcm[sample * 2u] |
                         ((uint32_t)pcm[sample * 2u + 1u] << 8);
        uint32_t joined = (carry << 16) | value;
        out[at++] = (uint8_t)(joined >> 15);
        out[at++] = (uint8_t)(joined >> 7);
        carry = joined & 0x7fu;
    }
    /* Three-bit END element 111, followed by six zero alignment bits. */
    carry = (carry << 3) | 7u;
    out[at++] = (uint8_t)(carry >> 2);
    out[at++] = (uint8_t)((carry & 3u) << 6);
    return at;
}

