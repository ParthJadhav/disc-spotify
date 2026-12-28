/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Everything around the Spotify screen that a host test does not exercise, inert: the theme's plain faces and colours,
 * the stock player, its other screens, and the artwork decoder. Include once, after spotify_catalog.c. */
#ifndef SPOTIFY_HOST_SEAMS_H
#define SPOTIFY_HOST_SEAMS_H
#include <stdlib.h>
/* theme.c / ui.c */
int theme_font_size(void) { return 1; }
const lv_font_t *theme_font_base(int px) { return px >= 28 ? &lv_font_montserrat_28 : px >= 26 ? &lv_font_montserrat_26 : px >= 24 ? &lv_font_montserrat_24 : px >= 22 ? &lv_font_montserrat_22 : px >= 20 ? &lv_font_montserrat_20 : px >= 18 ? &lv_font_montserrat_18 : px >= 16 ? &lv_font_montserrat_16 : &lv_font_montserrat_14; }
const lv_font_t *ui_text_font(int px) { return theme_font_base(px > 20 ? 20 : px); }
const lv_font_t *theme_font_smaller(const lv_font_t *f) { (void)f; return NULL; }
const char theme_title_tag = 0;
lv_color_t theme_color(theme_color_role_t role) { (void)role; return lv_color_hex(0x808080); }
lv_color_t theme_color_from_rgb(uint32_t rgb) { return lv_color_hex(rgb & 0xFFFFFFu); }
void theme_screen_solid(lv_obj_t *root) { if(root) lv_obj_set_style_bg_image_src(root, NULL, 0); }   /* theme.c, verbatim */
int screen_current(void) { return 0; }
lv_obj_t *kit_default_header(lv_obj_t *root, const char *title, lv_event_cb_t back_cb) { (void)root; (void)title; (void)back_cb; return NULL; }
void ui_toast(const char *msg) { (void)msg; }
void ui_toast_route(int (*show)(const char *msg)) { (void)show; }
void kbinput_open(const char *title, const char *initial, kbinput_done_cb_t cb) { (void)title; (void)initial; (void)cb; }
void screen_back(void) {}
/* spotify_art.c: no decoder, no artwork ever arrives */
bool spotify_art_submit(const spotify_art_job *job) { (void)job; return true; }
void spotify_art_cancel(void) {}
bool spotify_art_take(spotify_art_result *out) { (void)out; return false; }
void spotify_art_free(uint8_t *pixels) { free(pixels); }
/* the stock player and its screens: nothing plays locally, the source is free */
void home_set_now_playing(const char *t, const char *a, lv_color_t c, bool p) { (void)t; (void)a; (void)c; (void)p; }
void home_set_art_src(const void *src) { (void)src; }
void home_set_backdrop(const char *src) { (void)src; }
void quicksettings_refresh(int playing) { (void)playing; }
void screen_show(int which) { (void)which; }
void wifi_open(void) {}
void ui_stock_now_playing_resync(void) {}
bool ui_local_audio_playing(void) { return false; }
int ui_local_pause(void) { return 0; }
bool ui_spotify_source_ok(void) { return true; }
void ui_local_intent_ready(uint64_t serial) { (void)serial; }
void ui_local_intent_cancel(uint64_t serial, const char *why) { (void)serial; (void)why; }
#endif
