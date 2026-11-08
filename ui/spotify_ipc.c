/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotify_ipc.h"
#include <time.h>

uint64_t sp_now_ms(void) {
    struct timespec ts;
    if(clock_gettime(CLOCK_MONOTONIC, &ts)) return UINT64_MAX;
    return (uint64_t)ts.tv_sec * 1000 + (unsigned long)ts.tv_nsec / 1000000;
}
