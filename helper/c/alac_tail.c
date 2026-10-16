/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "alac_tail.h"
#include "alac352.h"

/* Appends one 16-bit word MSB first behind seven pending bits. */
static void put16(uint8_t *out, size_t *at, uint32_t *carry, uint32_t value)
{
    uint32_t joined = (*carry << 16) | (value & 0xffffu);
    out[(*at)++] = (uint8_t)(joined >> 15);
    out[(*at)++] = (uint8_t)(joined >> 7);
    *carry = joined & 0x7fu;
}

size_t disc_alac_tail_pack(const uint8_t *pcm, size_t pcm_bytes, size_t frames,
                           uint8_t *out, size_t out_capacity)
{
    uintptr_t in_start, out_start;
    uint32_t carry;
    size_t need, sample, at = 2u;

    if (pcm == NULL || out == NULL ||
        frames < 1u || frames > DISC_ALAC_TAIL_MAX_FRAMES ||
        pcm_bytes != frames * DISC_ALAC_TAIL_BYTES_PER_FRAME)
        return 0;
    /* The full frame is the held framer's job; it repeats every check. */
    if (frames == DISC_ALAC_TAIL_MAX_FRAMES)
        return disc_alac352_pack(pcm, pcm_bytes, out, out_capacity);

    need = pcm_bytes + DISC_ALAC_TAIL_PARTIAL_OVERHEAD;
    if (out_capacity < need)
        return 0;
    in_start = (uintptr_t)pcm;
    out_start = (uintptr_t)out;
    if (in_start > UINTPTR_MAX - pcm_bytes ||
        out_start > UINTPTR_MAX - need)
        return 0;
    if (in_start < out_start + need && out_start < in_start + pcm_bytes)
        return 0;

    /* Stereo element 001, instance 0000, twelve unused zero bits, then
     * partial-frame 1, bytes-shifted 00, uncompressed 1: 23 bits. The last
     * seven (0001001) stay pending in carry. */
    out[0] = 0x20u;
    out[1] = 0u;
    carry = 0x09u;
    /* Explicit sample count, 32 bits MSB first, as two 16-bit halves. */
    put16(out, &at, &carry, (uint32_t)(frames >> 16));
    put16(out, &at, &carry, (uint32_t)frames);
    for (sample = 0; sample < frames * 2u; sample++)
        put16(out, &at, &carry, (uint32_t)pcm[sample * 2u] |
                                ((uint32_t)pcm[sample * 2u + 1u] << 8));
    /* Three-bit END element 111, followed by six zero alignment bits. */
    carry = (carry << 3) | 7u;
    out[at++] = (uint8_t)(carry >> 2);
    out[at++] = (uint8_t)((carry & 3u) << 6);
    return at;
}
