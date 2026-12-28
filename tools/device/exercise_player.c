/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Opt-in development probe. Own both controls on the DISC so loss of the SSH
 * connection cannot strand a healthy test track between host commands. */
#include "catalog_ipc.h"
#include <errno.h>
#include <inttypes.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static bool number(const char *text, uint64_t *out);
#include "playback_usage.h"

#ifndef PLAYER_SOCKET
#define PLAYER_SOCKET "/usr/data/disc-spotify/catalog.sock"
#endif

static cat_client client;
static cat_playback *const player = &client.state.playback;
static char instance[33];
static uint64_t generation, epoch, successor;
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
    bool control = command == CAT_PAUSE || command == CAT_STOP;
    if (control)
        rc = cat_begin_playback(&client, PLAYER_SOCKET, command, instance, generation, now);
    else if (command == CAT_QUEUE_STATUS)
        rc = cat_begin_queue(&client, PLAYER_SOCKET, command, instance, 0, now);
    else
        rc = cat_begin(&client, PLAYER_SOCKET, command, NULL, 0, 0, 0, now);
    return completed(rc) && client.ok && (client.accepted == control);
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

static bool ready(unsigned window, bool advance) {
    cat_state *s = &client.state;
    if (!request(CAT_INFO) || !client.native_pinned || !client.position_capable ||
        !client.queue_capable || !request(CAT_STATUS)) return false;
    memcpy(instance, client.native_instance, sizeof instance);
    generation = player->generation;
    if (!generation || !settled("paused") || !read_queue()) return false;
    epoch = client.queue.epoch;
    uint64_t pcm = player->pcm_samples;
    delay_ms(250);
    if (!(same_queue() && request(CAT_STATUS) && settled("paused") &&
           s->grant_present && !s->busy && !s->load_queued && !s->reconnecting &&
           !strcmp(s->authorization.phase, "complete") &&
           !s->error[0] && player->pcm_samples == pcm && player->has_position &&
           player->has_duration && player->duration_ms > player->position_ms)) return false;
    uint64_t remaining = player->duration_ms - player->position_ms;
    if (!advance) return remaining > window + 20000;
    if (remaining < 4000 || remaining > 10000 || generation == UINT64_MAX ||
        !client.queue.auto_enabled || !client.queue.can_next ||
        client.queue.repeat != CAT_REPEAT_OFF) return false;
    successor = generation + 1;
    return true;
}

/* Only an explicit advance permits one further load in the original queue.
 * Check both STATUS and QUEUE_STATUS before taking ownership of it. Selection
 * changes the queue epoch, even if it happened to allocate this generation. */
enum transition { UNAVAILABLE, REPLACED, PENDING, ADOPTED };

static enum transition follow_successor(void) {
    if (!successor || (player->generation != successor && player->generation != generation))
        return REPLACED;
    if (!request(CAT_QUEUE_STATUS)) return UNAVAILABLE;
    if (client.queue.epoch != epoch) return REPLACED;
    if (client.queue.pending && client.queue.generation == generation) return PENDING;
    if (player->generation != successor || client.queue.generation != successor ||
        client.queue.pending || !client.queue.enabled || !client.queue.has_current) return UNAVAILABLE;
    generation = successor;
    successor = 0;
    return ADOPTED;
}

/* A failed exchange drops the client's socket pin. Rediscover only the
 * original service, and never follow a selection or a second transition. */
static bool restore_pause(bool *clean) {
    uint64_t deadline = now_ms() + 8000;
    /* A lost RESUME acknowledgement can precede 6 s of helper recovery
     * and 5 s of startup. As long as that control is still pending, leave
     * time for a full pause and quiet check after it settles. */
    uint64_t resume_limit = now_ms() + 12000;
    /* The provider has 30 s, then up to five attempts can each wait 1 s
     * on scratch and 30 s on preflight. The admitted load gets 45 s. Only
     * an observed step in the original queue earns this extra time. */
    uint64_t pending_limit = now_ms() + 240000;
    unsigned attempts = 0;
    while (now_ms() < deadline) {
        delay_ms(100);
        if ((!client.native_pinned && !request(CAT_INFO)) || !request(CAT_STATUS)) {
            *clean = false;
            continue;
        }
        if (strcmp(instance, client.native_instance)) return false;
        if (player->generation != generation || (successor && !strcmp(player->phase, "stopped"))) {
            *clean = false;
            enum transition step = follow_successor();
            if (step == REPLACED) return false;
            if (step != ADOPTED) {
                if (step == PENDING && now_ms() < pending_limit) deadline = now_ms() + 8000;
                continue;
            }
            deadline = now_ms() + 8000;
            attempts = 0;
        }
        if (!attempts && player->control_pending && now_ms() < resume_limit) {
            deadline = now_ms() + 8000;
            continue;
        }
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

static bool await_playing(void) {
    uint64_t deadline = now_ms() + 4000;
    do {
        delay_ms(100);
        if (interrupted || !request(CAT_STATUS) || player->generation != generation ||
            player->failed || now_ms() >= deadline) return false;
    } while (!settled("playing"));
    return true;
}

static bool advance_track(unsigned window) {
    if (!await_playing() || !player->has_position || !player->has_duration ||
        player->duration_ms <= player->position_ms) return false;
    uint64_t remaining = player->duration_ms - player->position_ms;
    uint64_t start = now_ms(), first = player->pcm_samples;
    bool progressed = false;
    while (!interrupted && now_ms() - start < 30000) {
        delay_ms(150);
        if (!request(CAT_STATUS) || player->failed) return false;
        if (player->generation == generation) {
            if (player->pcm_samples > first) progressed = true;
            if (!strcmp(player->phase, "paused")) return false;
            continue;
        }
        if (player->generation != successor) return false;
        if (player->load_pending || strcmp(player->phase, "playing")) continue;
        enum transition step = follow_successor();
        if (step == PENDING) continue;
        uint64_t elapsed = now_ms() - start;
        return step == ADOPTED && progressed && elapsed < 30000 && elapsed + 1000 >= remaining &&
               !client.queue.skipped && !client.queue.error[0] && player->has_duration &&
               player->has_position && player->duration_ms > player->position_ms &&
               player->duration_ms - player->position_ms > window + 20000;
    }
    return false;
}

struct window_result {
    uint64_t began, ready_ms, elapsed, delta;
    struct usage usage;
};

static bool observe(unsigned window, struct window_result *result) {
    if (!await_playing()) return false;
    uint64_t start = now_ms(), first = player->pcm_samples, nonzero = player->pcm_nonzero;
    result->ready_ms = start - result->began;
    if (ticks_per_second) result->usage.valid = sample_usage(&result->usage, false);
    do {
        uint64_t previous = player->pcm_samples;
        delay_ms(500);
        if (interrupted || !request(CAT_STATUS) || !settled("playing") ||
            player->pcm_samples <= previous) return false;
        result->elapsed = now_ms() - start;
    } while (result->elapsed < window);
    if (result->usage.valid) result->usage.valid = sample_usage(&result->usage, true);
    result->delta = player->pcm_samples - first;
    uint64_t expected = 88200 * result->elapsed / 1000;
    return result->elapsed < window + 2000 && result->delta >= expected * 9 / 10 &&
           result->delta <= expected * 11 / 10 && player->pcm_nonzero > nonzero && same_queue();
}

static bool number(const char *text, uint64_t *out) {
    if (!*text || strspn(text, "0123456789") != strlen(text)) return false;
    errno = 0;
    *out = strtoull(text, NULL, 10);
    return !errno;
}

/* The host has resolved this search row's duration at the same catalog
 * generation. Recheck both identities and the quiet state immediately before
 * sending SELECT. Only the device sends commands that can start audio. */
static bool selectable(uint64_t catalog, uint64_t before, unsigned index) {
    const cat_state *s = &client.state;
    return request(CAT_STATUS) && s->generation == catalog && !s->offset &&
           !strcmp(s->phase, "ready") && s->library.present &&
           !strcmp(s->library.view, "tracks") && !s->library.scanning && index < s->count &&
           s->grant_present && !s->busy && !s->load_queued && !s->reconnecting &&
           !strcmp(s->authorization.phase, "complete") && !s->error[0] &&
           player->generation == before && (settled("idle") || settled("stopped"));
}

/* A retained player counts one load. A freshly created player also reserves
 * a generation at construction. In either case wait for the corresponding
 * new queue, even on hangup or a lost SELECT reply. Never follow a later
 * queue or take ownership of a different row. */
static bool selected(const cat_track *row, uint64_t duration, bool *clean) {
    uint64_t deadline = now_ms() + 90000;
    do {
        delay_ms(150);
        if ((!client.native_pinned && !request(CAT_INFO)) || !request(CAT_STATUS)) {
            *clean = false;
            continue;
        }
        if (strcmp(instance, client.native_instance) || player->generation < generation ||
            player->generation - generation > 2 || player->failed) return false;
        if (client.state.busy || player->load_pending) continue;
        if (player->generation == generation) return false;
        if (!request(CAT_QUEUE_STATUS)) {
            *clean = false;
            continue;
        }
        const cat_queue *q = &client.queue;
        if (!q->enabled || q->pending || !q->has_current || !q->epoch ||
            (epoch && q->epoch != epoch + 1) || q->generation != player->generation ||
            strcmp(q->kind, "radio") || !q->has_duration || q->duration_ms != duration ||
            strcmp(q->title, row->title) || strcmp(q->artist, row->artist)) return false;
        generation = player->generation;
        epoch = q->epoch;
        if (q->error[0] || !player->has_duration || !player->has_position ||
            player->duration_ms < player->position_ms ||
            player->duration_ms - player->position_ms < 30000) *clean = false;
        return true;
    } while (now_ms() < deadline);
    return false;
}

static int select_row(char **args, unsigned window, bool qualify, bool *clean) {
    uint64_t catalog, index, duration;
    if (!number(args[1], &catalog) || !catalog || !number(args[2], &generation) ||
        !number(args[3], &index) || index >= CAT_PAGE_MAX ||
        !number(args[4], &duration) || duration < (qualify ? 2 * window + 40000 : window + 30000) ||
        !request(CAT_INFO) || !client.native_pinned || !client.position_capable ||
        (qualify && (!client.seek_capable || duration > UINT32_MAX)) ||
        !client.queue_capable || strcmp(client.native_instance, args[0])) return 0;
    memcpy(instance, client.native_instance, sizeof instance);
    if (!request(CAT_QUEUE_STATUS) || !client.queue.enabled || client.queue.pending ||
        !selectable(catalog, generation, (unsigned)index) || interrupted) return 0;
    epoch = client.queue.epoch;
    cat_track row = client.state.tracks[index];
    int rc = cat_begin(&client, PLAYER_SOCKET, CAT_SELECT, NULL, 0, catalog, (unsigned)index, now_ms());
    bool replied = completed(rc);
    if (rc < 0 || client.sent != client.request_len || (replied && !client.accepted)) return 0;
    *clean = replied;
    return selected(&row, duration, clean) ? 1 : -1;
}

/* A different controller can resume between observation and admission.
 * A definite refusal never owns playback. An uncertain complete write
 * still needs the original-generation pause guard. */
static bool resume(bool *clean) {
    if (interrupted) return false;
    int rc = cat_begin_playback(&client, PLAYER_SOCKET, CAT_RESUME, instance, generation, now_ms());
    *clean = completed(rc);
    return rc >= 0 && client.sent == client.request_len && (!*clean || client.accepted);
}

static bool guarded_window(unsigned window, bool clean, bool advance, struct window_result *result) {
    clean = clean && !interrupted && (!advance || advance_track(window)) && observe(window, result);
    bool paused = restore_pause(&clean);
    if (!paused || !clean || interrupted || !same_queue()) {
        puts(paused ? "paused" : "unconfirmed");
        return false;
    }
    return true;
}

/* Recheck the selected identity, without adopting a replacement instance,
 * generation or queue epoch as a new baseline. */
static bool still_paused(void) {
    return !interrupted && request(CAT_INFO) && client.native_pinned &&
           !strcmp(instance, client.native_instance) && client.seek_capable &&
           client.position_capable && client.queue_capable && same_queue() &&
           request(CAT_STATUS) && settled("paused") && player->has_position &&
           player->has_duration && player->duration_ms > player->position_ms &&
           !client.state.busy && !client.state.load_queued && !client.state.reconnecting &&
           client.state.grant_present && !client.state.error[0] && !interrupted;
}

static bool seek_paused(unsigned window, uint64_t *elapsed, uint64_t *error) {
    if (!still_paused() || player->duration_ms - player->position_ms < window + 30000 ||
        player->position_ms > UINT32_MAX - 10000) return false;
    uint64_t target = player->position_ms + 10000, pcm = player->pcm_samples;
    uint64_t start = now_ms();
    if (interrupted || !completed(cat_begin_seek(&client, PLAYER_SOCKET, instance, generation, target, start)) ||
        !client.ok || !client.accepted) return false;
    do {
        delay_ms(50);
        if (interrupted || !request(CAT_STATUS) || player->generation != generation ||
            player->failed || player->sink_running || player->pcm_samples != pcm) return false;
        if (!settled("paused") || !player->has_position) continue;
        uint64_t pos = player->position_ms;
        *error = pos > target ? pos - target : target - pos;
        if (*error > 250) continue;
        *elapsed = now_ms() - start;
        return *elapsed <= 12000 && still_paused() && player->position_ms == pos &&
               player->pcm_samples == pcm && player->duration_ms - pos > window + 20000;
    } while (now_ms() - start < 12000);
    return false;
}

static bool stop_paused(uint64_t *elapsed) {
    if (!still_paused()) return false;
    uint64_t start = now_ms(), pcm = player->pcm_samples, nonzero = player->pcm_nonzero;
    if (interrupted || !request(CAT_STOP)) return false;
    do {
        delay_ms(50);
        if (!request(CAT_STATUS) || player->generation != generation || player->failed ||
            player->sink_running || player->pcm_samples != pcm) return false;
        if (!settled("stopped")) continue;
        *elapsed = now_ms() - start;
        delay_ms(500);
        return *elapsed <= 5000 && request(CAT_STATUS) && settled("stopped") &&
               player->pcm_samples == pcm && player->pcm_nonzero == nonzero &&
               same_queue() && !client.queue.auto_enabled && !interrupted;
    } while (now_ms() - start < 5000);
    return false;
}

static int qualify_rest(unsigned window, const struct window_result *first) {
    uint64_t seek_ms, error_ms, stop_ms;
    if (!seek_paused(window, &seek_ms, &error_ms)) {
        puts("seek_unconfirmed");
        return 1;
    }
    struct window_result second = { .began = now_ms() };
    bool clean;
    if (!resume(&clean)) {
        /* SELECT already committed. Do not erase the trial's ownership
         * record just because the second playback window was refused. */
        puts("resume_refused");
        return 1;
    }
    if (!guarded_window(window, clean, false, &second)) return 1;
    if (!stop_paused(&stop_ms)) {
        puts("stop_unconfirmed");
        return 1;
    }
    /* A lost sample must never prevent the normal Pause and Stop. */
    if (ticks_per_second && (!first->usage.valid || !second.usage.valid)) {
        puts("profile_unavailable");
        return 1;
    }
    printf("qualified %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64
           " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n",
           first->ready_ms, first->elapsed, first->delta, seek_ms, error_ms,
           second.ready_ms, second.elapsed, second.delta, stop_ms, generation, epoch);
    if (ticks_per_second) {
        printf("usage %ld", ticks_per_second);
        print_usage(&first->usage);
        print_usage(&second.usage);
        putchar('\n');
    }
    return 0;
}

int main(int argc, char **argv) {
    bool profile = argc == 8 + 2 * WATCH_COUNT && !strcmp(argv[1], "--profile-row");
    bool qualify = profile || (argc == 8 && !strcmp(argv[1], "--qualify-row"));
    bool select = qualify || (argc == 8 && !strcmp(argv[1], "--select-row"));
    if ((!select && argc != 3) || strlen(argv[2]) > 2 ||
        strspn(argv[2], "0123456789") != strlen(argv[2])) return 2;
    bool advance = !strcmp(argv[1], "--advance-paused");
    if (!select && !advance && strcmp(argv[1], "--resume-paused")) return 2;
    unsigned seconds = (unsigned)atoi(argv[2]);
    if (seconds < 3 || seconds > (advance || select ? 10u : 60u)) return 2;
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, interrupt);
    signal(SIGHUP, interrupt);
    signal(SIGTERM, interrupt);
    if (profile && !watch_processes(argv + 8)) {
        puts("refused");
        return 1;
    }
    cat_init(&client);
    unsigned window = seconds * 1000;
    bool clean;
    struct window_result first = { .began = now_ms() };
    if (select) {
        int result = select_row(argv + 3, window, qualify, &clean);
        if (result != 1) {
            puts(result ? "unconfirmed" : "refused");
            return 1;
        }
    } else if (!ready(window, advance) || !resume(&clean)) {
        puts("refused");
        return 1;
    }
    if (!guarded_window(window, clean, advance, &first)) return 1;
    if (qualify) return qualify_rest(window, &first);
    printf("ok %" PRIu64 " %" PRIu64 "\n", first.elapsed, first.delta);
    return 0;
}
