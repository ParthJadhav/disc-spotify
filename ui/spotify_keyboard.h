/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_KEYBOARD_H
#define DISC_SPOTIFY_KEYBOARD_H
#include <stdbool.h>
/* Spotify's own search keyboard, laid out for the PHYSICALLY CIRCULAR 360x360 glass (spotify_keyboard.c, compiled
 * inside spotify_catalog.c). While it is up it owns every touch: main.c runs no navigation gesture (rim scroll,
 * back swipe, pull-down), exactly as for the stock kbinput modal. */
bool spotify_keyboard_active(void);
#endif
