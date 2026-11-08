/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_IPC_H
#define DISC_SPOTIFY_IPC_H
#include <stdint.h>

/* Monotonic milliseconds: the clock every catalog request deadline and screen timer is measured on. UINT64_MAX when
 * the clock is unavailable (the request builders refuse that). */
uint64_t sp_now_ms(void);
#endif
