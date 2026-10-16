/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "pcm_packetizer.h"
#include "alac_tail.h"
#include <string.h>

static int active(const struct disc_pcm_packetizer *s)
{
    return s != NULL && s->state == DISC_PCM_ACTIVE && s->frames <= 351;
}

static void clear(struct disc_pcm_packetizer *s)
{
    memset(s->carry, 0, sizeof(s->carry));
    s->frames = 0;
}

static enum disc_pcm_result failed(struct disc_pcm_packetizer *s)
{
    clear(s);
    s->state = DISC_PCM_FAILED;
    return DISC_PCM_SEND_FAILED;
}

static enum disc_pcm_result emit_packet(struct disc_pcm_packetizer *s,
    const uint8_t *pcm, size_t frames, disc_pcm_emit emit, void *ctx)
{
    uint8_t packet[DISC_ALAC_TAIL_MAX_PACKET_BYTES];
    size_t n = disc_alac_tail_pack(pcm, frames * 4, frames,
                                  packet, sizeof(packet));
    if (n == 0)
        return failed(s);
    s->state = DISC_PCM_BUSY;
    if (emit(ctx, packet, n, frames) != 1)
        return failed(s);
    s->state = DISC_PCM_ACTIVE;
    return DISC_PCM_OK;
}

enum disc_pcm_result disc_pcm_begin(struct disc_pcm_packetizer *s)
{
    if (s == NULL || s->frames != 0 ||
        (s->state != DISC_PCM_IDLE && s->state != DISC_PCM_STOPPED))
        return DISC_PCM_INVALID;
    clear(s);
    s->state = DISC_PCM_ACTIVE;
    return DISC_PCM_OK;
}

enum disc_pcm_result disc_pcm_feed(struct disc_pcm_packetizer *s,
    const uint8_t *pcm, size_t bytes, disc_pcm_emit emit, void *ctx)
{
    uintptr_t a, b;
    size_t remaining, have, take;
    uint8_t full[1408];
    if (!active(s) || pcm == NULL || emit == NULL || bytes == 0 ||
        bytes > DISC_PCM_INPUT_MAX || bytes % 4 != 0)
        return DISC_PCM_INVALID;
    a = (uintptr_t)pcm;
    b = (uintptr_t)s;
    if (a > UINTPTR_MAX - bytes || b > UINTPTR_MAX - sizeof(*s) ||
        (a < b + sizeof(*s) && b < a + bytes))
        return DISC_PCM_INVALID;
    remaining = bytes / 4;
    while (remaining != 0) {
        have = s->frames;
        take = 352 - have;
        if (remaining < take) {
            memcpy(s->carry + have * 4, pcm, remaining * 4);
            s->frames = have + remaining;
            return DISC_PCM_OK;
        }
        if (have != 0)
            memcpy(full, s->carry, have * 4);
        memcpy(full + have * 4, pcm, take * 4);
        if (emit_packet(s, full, 352, emit, ctx) != DISC_PCM_OK)
            return DISC_PCM_SEND_FAILED;
        clear(s);
        pcm += take * 4;
        remaining -= take;
    }
    return DISC_PCM_OK;
}

enum disc_pcm_result disc_pcm_discard(struct disc_pcm_packetizer *s)
{
    if (!active(s))
        return DISC_PCM_INVALID;
    clear(s);
    return DISC_PCM_OK;
}

enum disc_pcm_result disc_pcm_finish(struct disc_pcm_packetizer *s,
    disc_pcm_emit emit, void *ctx)
{
    if (!active(s) || emit == NULL)
        return DISC_PCM_INVALID;
    if (s->frames != 0 &&
        emit_packet(s, s->carry, s->frames, emit, ctx) != DISC_PCM_OK)
        return DISC_PCM_SEND_FAILED;
    clear(s);
    s->state = DISC_PCM_STOPPED;
    return DISC_PCM_OK;
}
