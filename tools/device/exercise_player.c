/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Opt-in development probe. Own both controls on the DISC so loss of the SSH
 * connection cannot strand a healthy test track between host commands. */
#include "catalog_ipc.h"
#include <inttypes.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifndef PLAYER_SOCKET
#define PLAYER_SOCKET "/usr/data/disc-spotify/catalog.sock"
#endif

static cat_client client;
static cat_playback *const player = &client.state.playback;
static char instance[33];
static uint64_t generation, epoch;
static volatile sig_atomic_t interrupted;

static void interrupt(int sig) {
    (void)sig;
    interrupted = 1;
}

static uint64_t now_ms(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) exit(1);
    return (uint64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void delay_ms(unsigned ms) {
    struct timespec delay = {ms / 1000, (long)(ms % 1000) * 1000000};
    nanosleep(&delay, NULL);
}

static bool completed(int rc) {
    while (!rc) {
        rc = cat_step(&client, now_ms());
        if (!rc) delay_ms(5);
    }
    return rc == 1;
}

static bool request(cat_command command) {
    int rc;
    uint64_t now = now_ms();
    if (command == CAT_PAUSE)
        rc = cat_begin_playback(&client, PLAYER_SOCKET, command, instance, generation, now);
    else if (command == CAT_QUEUE_STATUS)
        rc = cat_begin_queue(&client, PLAYER_SOCKET, command, instance, 0, now);
    else
        rc = cat_begin(&client, PLAYER_SOCKET, command, NULL, 0, 0, 0, now);
    return completed(rc) && client.ok && (client.accepted == (command == CAT_PAUSE));
}

static bool read_queue(void) {
    const cat_queue *q = &client.queue;
    return request(CAT_QUEUE_STATUS) && q->enabled && q->has_current &&
           !q->pending && !q->error[0] && q->generation == generation && q->epoch;
}

static bool same_queue(void) {
    return read_queue() && client.queue.epoch == epoch;
}

static bool settled(const char *phase) {
    return player->generation == generation && !strcmp(player->phase, phase) &&
           player->sink_running == !strcmp(phase, "playing") && !player->failed &&
           !player->control_pending && !player->load_pending;
}

static bool ready(unsigned window) {
    cat_state *s = &client.state;
    if (!request(CAT_INFO) || !client.native_pinned || !client.position_capable ||
        !client.queue_capable || !request(CAT_STATUS)) return false;
    memcpy(instance, client.native_instance, sizeof instance);
    generation = player->generation;
    if (!generation || !settled("paused") || !read_queue()) return false;
    epoch = client.queue.epoch;
    uint64_t pcm = player->pcm_samples;
    delay_ms(250);
    return same_queue() && request(CAT_STATUS) && settled("paused") &&
           s->grant_present && !s->busy && !s->load_queued && !s->reconnecting &&
           !strcmp(s->authorization.phase, "complete") &&
           !s->error[0] && player->pcm_samples == pcm && player->has_position &&
           player->has_duration && player->duration_ms > player->position_ms + window + 20000;
}

/* A failed exchange drops the client's socket pin. Rediscover only the
 * original service, and never send a control to a replacement generation. */
static bool restore_pause(bool *clean) {
    uint64_t deadline = now_ms() + 8000;
    unsigned attempts = 0;
    while (now_ms() < deadline) {
        delay_ms(100);
        if ((!client.native_pinned && !request(CAT_INFO)) || !request(CAT_STATUS)) {
            *clean = false;
            continue;
        }
        if (strcmp(instance, client.native_instance) || player->generation != generation)
            return false;
        if (settled("paused")) {
            if (!attempts) *clean = false;
            uint64_t pcm = player->pcm_samples, nonzero = player->pcm_nonzero;
            delay_ms(1000);
            if (request(CAT_STATUS) && settled("paused") && player->pcm_samples == pcm &&
                player->pcm_nonzero == nonzero) return true;
            *clean = false;
        } else if (!player->control_pending && !strcmp(player->phase, "playing") &&
                   attempts < 2) {
            if (attempts++) *clean = false;
            if (!request(CAT_PAUSE)) *clean = false;
        }
    }
    return false;
}

static bool observe(unsigned window, uint64_t *elapsed, uint64_t *delta) {
    uint64_t deadline = now_ms() + 4000;
    do {
        delay_ms(100);
        if (interrupted || !request(CAT_STATUS) || player->generation != generation ||
            player->failed || now_ms() >= deadline) return false;
    } while (!settled("playing"));

    uint64_t start = now_ms(), first = player->pcm_samples, nonzero = player->pcm_nonzero;
    do {
        uint64_t previous = player->pcm_samples;
        delay_ms(500);
        if (interrupted || !request(CAT_STATUS) || !settled("playing") ||
            player->pcm_samples <= previous) return false;
        *elapsed = now_ms() - start;
    } while (*elapsed < window);
    *delta = player->pcm_samples - first;
    uint64_t expected = 88200 * *elapsed / 1000;
    return *elapsed < window + 2000 && *delta >= expected * 9 / 10 &&
           *delta <= expected * 11 / 10 && player->pcm_nonzero > nonzero && same_queue();
}

int main(int argc, char **argv) {
    if (argc != 3 || strcmp(argv[1], "--resume-paused") || strlen(argv[2]) > 2 ||
        strspn(argv[2], "0123456789") != strlen(argv[2])) return 2;
    unsigned seconds = (unsigned)atoi(argv[2]);
    if (seconds < 3 || seconds > 60) return 2;
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, interrupt);
    signal(SIGHUP, interrupt);
    signal(SIGTERM, interrupt);
    cat_init(&client);
    unsigned window = seconds * 1000;
    if (!ready(window) || interrupted) {
        puts("refused");
        return 1;
    }

    /* A different controller can resume between ready() and admission. Never
     * pause on a definite refusal. A lost reply after sending the complete
     * request, including its newline, can still mean we started playback. */
    int rc = cat_begin_playback(&client, PLAYER_SOCKET, CAT_RESUME, instance,
                                generation, now_ms());
    bool replied = completed(rc);
    if (rc < 0 || client.sent != client.request_len || (replied && !client.accepted)) {
        puts("refused");
        return 1;
    }
    uint64_t elapsed = 0, delta = 0;
    bool clean = replied && observe(window, &elapsed, &delta);
    bool paused = restore_pause(&clean);
    if (!paused || !clean || interrupted || !same_queue()) {
        puts(paused ? "paused" : "unconfirmed");
        return 1;
    }
    printf("ok %" PRIu64 " %" PRIu64 "\n", elapsed, delta);
    return 0;
}
