/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The host-only Rust test owns a generated catalog and verifies selection
 * inside the service. Never accept a caller-supplied socket or query. */
#include "catalog_ipc.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef NDEBUG
#error This test requires assertions
#endif

static cat_client client;
static const char path[] = "/private/catalog.sock";
static const cat_state *const state = &client.state;

static uint64_t now_ms(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return (uint64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void exchange(int result, const char *refusal) {
    while (result == 0) {
        result = cat_step(&client, now_ms());
        if (!result) usleep(1000);
    }
    if (result != 1 || client.ok != (refusal == NULL))
        fprintf(stderr, "command %d result %d error %.47s\n", client.command, result, client.error);
    assert(result == 1 && !cat_busy(&client) && client.native_pinned);
    if (refusal) {
        assert(!client.ok && !client.accepted && !strcmp(client.error, refusal));
    } else {
        assert(client.ok && !*client.error);
        assert(client.accepted == (client.command != CAT_INFO && client.command != CAT_STATUS));
    }
}

static void settled(const char *phase) {
    uint64_t end = now_ms() + 3000;
    do {
        exchange(cat_begin(&client, path, CAT_STATUS, NULL, 0, 0, 0, now_ms()), NULL);
        assert(client.request_version == 8 && !*state->error);
        if (!state->busy && !state->load_queued && !strcmp(state->phase, phase)) return;
        usleep(5000);
    } while (now_ms() < end);
    fprintf(stderr, "expected %s, got %.24s\n", phase, state->phase);
    assert(0);
}

static void page(const char *query, unsigned offset, uint64_t generation, unsigned count) {
    cat_command command = query ? CAT_SEARCH : CAT_SAVED_TRACKS;
    exchange(cat_begin(&client, path, command, query, offset, generation, 0, now_ms()), NULL);
    settled("ready");
    assert(state->grant_present && state->paging_qualified && state->offset == offset);
    /* 360 generated rows in 12-track upstream pages. The last 20-track
     * window is full but has no continuation. */
    assert(state->count == count && state->has_more == (count != 0 && offset < 340));
    assert(state->generation && state->generation != generation);
    assert(!strcmp(state->query, query ? query : ""));
    for (unsigned i = 0; i < count; i++) {
        /* Generated tracks have identical labels and consecutive base62 IDs. */
        static const char digits[] = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        char expected[] = "spotify:track:0000000000000000000000";
        size_t pos = sizeof expected - 1;
        for (unsigned id = offset + i + 1; id; id /= 62) expected[--pos] = digits[id % 62];
        assert(!strcmp(state->tracks[i].uri, expected));
        assert(!strcmp(state->tracks[i].title, "Synthetic paging track"));
        assert(!strcmp(state->tracks[i].artist, "Synthetic artist"));
    }
}

static void browse(void) {
    settled("signed_in");
    assert(state->grant_present && !state->count);
    const char *query = "a \"live\" \\ café";
    page(query, 0, 0, 20);
    uint64_t first = state->generation;
    for (unsigned offset = 20; offset <= 340; offset += 20)
        page(query, offset, state->generation, 20);
    for (unsigned offset = 340; offset > 0; offset -= 20)
        page(query, offset - 20, state->generation, 20);
    page("no-match", 0, 0, 0);
    page(NULL, 0, 0, 20);
    page(NULL, 20, state->generation, 20);
    uint64_t current = state->generation;
    exchange(cat_begin(&client, path, CAT_SELECT, NULL, 0, first, 2, now_ms()), "stale_selection");
    settled("ready");
    assert(state->generation == current && !*state->query && state->offset == 20);
    assert(!strcmp(state->tracks[2].uri, "spotify:track:000000000000000000000n"));
    exchange(cat_begin(&client, path, CAT_SELECT, NULL, 0, current, 2, now_ms()), NULL);
}

static void stop_and_logout(void) {
    exchange(cat_begin(&client, path, CAT_STATUS, NULL, 0, 0, 0, now_ms()), NULL);
    assert(state->load_queued && state->grant_present && state->offset == 20);
    exchange(cat_begin_playback(&client, path, CAT_STOP, client.native_instance,
                                state->playback.generation, now_ms()), NULL);
    settled("ready");
    assert(state->count == 20 && state->offset == 20);
    exchange(cat_begin(&client, path, CAT_LOGOUT, NULL, 0, 0, 0, now_ms()), NULL);
    settled("signed_out");
    assert(!state->grant_present && !state->paging_qualified && !state->count && !state->offset);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    alarm(15);
    cat_init(&client);
    exchange(cat_begin(&client, path, CAT_INFO, NULL, 0, 0, 0, now_ms()), NULL);
    assert(!strcmp(client.native_instance, argv[2]) && client.page_size == 20);
    if (!strcmp(argv[1], "browse")) browse();
    else {
        assert(!strcmp(argv[1], "stop"));
        stop_and_logout();
    }
    return 0;
}
