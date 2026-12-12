/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Exercise the UI's real discovery, generation fence and status parser.
 * The Python harness starts us inside its temporary service directory. */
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
static char path[108];

static uint64_t now_ms(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return (uint64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void exchange(cat_command command) {
    int result = cat_begin(&client, path, command, NULL, 0, 0, 0, now_ms());
    while (result == 0) {
        result = cat_step(&client, now_ms());
        if (result == 0) usleep(20000);
    }
    if (result != 1 || !client.ok)
        fprintf(stderr, "command %d rejected: %s\n", command, client.error);
    assert(result == 1 && client.ok);
}

static void check_status(const char *expected) {
    const uint64_t end = now_ms() + 3500;
    do {
        exchange(CAT_STATUS);
        if (!client.state.busy && !client.state.grant_present) {
            if (!strcmp(expected, "clean")) {
                if (!strcmp(client.state.phase, "signed_out") && !*client.state.error) return;
            } else if (!strcmp(client.state.error, expected)) {
                return;
            }
        }
        usleep(20000);
    } while (now_ms() < end);
    fprintf(stderr, "Expected %s, got %s %s\n", expected, client.state.phase, client.state.error);
    assert(0);
}

int main(int argc, char **argv) {
    const char prefix[] = "/dev/shm/disc-modes-";
    assert(argc == 2 || argc == 3);
    assert(getcwd(path, sizeof path - sizeof "/catalog.sock"));
    assert(!strncmp(path, prefix, strlen(prefix)) && !strchr(path + strlen(prefix), '/'));
    strcat(path, "/catalog.sock");
    cat_init(&client);
    exchange(CAT_INFO);
    assert(client.native_pinned && client.auth_recovery_capable && client.status_detail_capable);
    check_status(argv[1]);
    if (argc == 3) {
        exchange(CAT_LOGOUT);
        assert(client.accepted);
        check_status(argv[2]);
    }
    cat_cancel(&client);
}
