/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Riffnook as a microSD app on the stock firmware (make riffnook-ui, -DRIFFNOOK_SD_APP).
 *   sd_app.c       main(): framebuffer, touch, hardware keys, screen sleep, clean exit
 *   sd_adapters.c  what the Riffnook screen asks of its host, without the diskOS UI, the stock player or its settings
 * The launcher owns the player service, audio, Wi-Fi and cleanup. The working directory is the app's own directory. */
#ifndef DISC_SD_APP_H
#define DISC_SD_APP_H
#include <stdbool.h>
#include <stdint.h>

/* Leave the app at the next loop turn. Async-signal-safe. */
void sd_app_exit(void);
bool sd_app_exiting(void);

/* The volume the audio helper reads: one decimal 0..100 and a newline, replaced atomically. */
#ifndef SD_VOLUME_DIR
#define SD_VOLUME_DIR "/run/disc-spotify"
#endif
#define SD_VOLUME_PATH SD_VOLUME_DIR "/volume"
#define SD_VOLUME_DEFAULT 15
#define SD_VOLUME_STEP 5
int sd_volume_init(void);        /* keep a valid value already there, else publish the default; returns the volume */
int sd_volume_step(int steps);   /* the new volume, or -1 when it could not be written (the old one stays) */

/* x2000_key codes, as libdisc_hw's disc_hw_key_from_code() folds them (short, long and double presses of one key) */
typedef enum { SD_KEY_NONE, SD_KEY_POWER, SD_KEY_PLAY, SD_KEY_VOLUME_DOWN, SD_KEY_VOLUME_UP } sd_key;
sd_key sd_key_from_code(unsigned code);
/* One press may report more than one code: true for the first report, false for more of them within SD_KEY_GAP_MS.
 * now: lv_tick_get(). A zeroed sd_press has seen none. */
#define SD_KEY_GAP_MS 250u
typedef struct { bool seen; uint32_t at; } sd_press;
bool sd_key_once(sd_press *last, uint32_t now);
#endif
