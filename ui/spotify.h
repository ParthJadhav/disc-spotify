/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_SCREEN_H
#define DISC_SPOTIFY_SCREEN_H
#include "lvgl/lvgl.h"
#include "spotify_ipc.h"
void spotify_create(lv_obj_t *root);
void spotify_visibility(bool visible);
void spotify_screen_sleep(bool sleeping);
#ifdef DISKOS_HOST
/* Explicit synthetic-state seam for headless widget tests, never in mq_ui. */
void spotify_test_state(const sp_status *status, bool valid);
#endif
#endif
