/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The microSD app's host adapters (sd_app.h): portable C, linked and run by ui/tests/spotify/sd_app_test.c too.
 * Nothing here talks to the stock player, its database or an init script. */
#include "sd_app.h"
#include "controls.h"
#include "fonts_intl.h"
#include "screens.h"
#include "sdio.h"
#include "spotify_catalog.h"
#include "theme.h"
#include "theme_kit.h"
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

/* ---- leaving the app ---- */
static volatile sig_atomic_t exiting;
void sd_app_exit(void) { exiting = 1; }
bool sd_app_exiting(void) { return exiting != 0; }

/* ---- navigation: Riffnook is the only screen, and Back from its root leaves the app ---- */
int screen_current(void) { return SCR_SPOTIFY; }
void screen_show(int which) { (void)which; }
void screen_back(void) { sd_app_exit(); }
lv_obj_t *screen_get_root(int which) { return which == SCR_SPOTIFY ? lv_screen_active() : NULL; }
/* Wi-Fi is joined in the stock settings: the screens say so, and their button is an Exit */
void wifi_open(void) { sd_app_exit(); }

/* ---- toasts: always the screen's own pill ---- */
static int (*toast_route)(const char *msg);
void ui_toast_route(int (*show)(const char *msg)) { toast_route = show; }
void ui_toast(const char *msg) { if(msg && toast_route) toast_route(msg); }

/* ---- there is no local player: the source is always free and nothing has to be handed over ---- */
bool ui_local_audio_playing(void) { return false; }
int ui_local_pause(void) { return 0; }
bool ui_spotify_source_ok(void) { return true; }
void ui_local_intent_ready(uint64_t serial) { (void)serial; }
void ui_local_intent_cancel(uint64_t serial, const char *why) { (void)serial; (void)why; }
void ui_stock_now_playing_resync(void) {}
void home_set_now_playing(const char *title, const char *artist, lv_color_t accent, bool playing) { (void)title; (void)artist; (void)accent; (void)playing; }
void home_set_art_src(const void *src) { (void)src; }
void home_set_backdrop(const char *src) { (void)src; }
void quicksettings_refresh(int playing) { (void)playing; }

/* ---- artwork (art.c): one decoder at a time; its local-music half, which leases the SD card, is never called ---- */
static pthread_mutex_t decode_mutex = PTHREAD_MUTEX_INITIALIZER;
void ui_decode_lock(void) { pthread_mutex_lock(&decode_mutex); }
void ui_decode_unlock(void) { pthread_mutex_unlock(&decode_mutex); }
int sd_io_begin(void) { return 0; }
void sd_io_end(void) {}
void sd_io_fault(void) {}

/* ---- display rotation (fb_pan.c): the panel's fixed 180 degree mounting; the stock setting is not read ---- */
int ctl_rot_get(void) { return 0; }
void ctl_rot_set(int v) { (void)v; }
void controls_boot_rotation(void) {}
void ctl_rot_touch_cal(int v, int size, int *swap, int *min_x, int *min_y, int *max_x, int *max_y) {
    (void)v;
    *swap = 0; *min_x = *min_y = size - 1; *max_x = *max_y = 0;
}
void ctl_blit(uint8_t *base, uint32_t line, int w, int h, int v, const uint32_t *src, int x1, int y1, int x2, int y2) {
    (void)v;
    ctl_flush_default(base, line, w, h, src, x1, y1, x2, y2);
}

/* ---- fonts and colours: the Default theme's, at the Medium text size ---- */
LV_FONT_DECLARE(font_icons_20)
LV_FONT_DECLARE(font_icons_28)
const char theme_title_tag = 0;
int theme_font_size(void) { return 1; }
const lv_font_t *theme_font_base(int px) {
    return px >= 28 ? &lv_font_montserrat_28 : px >= 26 ? &lv_font_montserrat_26 : px >= 24 ? &lv_font_montserrat_24
         : px >= 22 ? &lv_font_montserrat_22 : px >= 20 ? &lv_font_montserrat_20 : px >= 18 ? &lv_font_montserrat_18
         : px >= 16 ? &lv_font_montserrat_16 : &lv_font_montserrat_14;
}
const lv_font_t *theme_font(theme_font_role_t role) {
    return role == THEME_FONT_ICON_28 ? &font_icons_28 : role == THEME_FONT_ICON_20 ? &font_icons_20 : theme_font_base(16);
}
const lv_font_t *theme_font_smaller(const lv_font_t *font) { (void)font; return NULL; }
const lv_font_t *theme_font_substitute(const lv_font_t *font) { (void)font; return NULL; }
/* catalog text: Montserrat -> Cyrillic/Greek/Latin -> CJK, the same chain as ui.c's ui_text_font */
const lv_font_t *ui_text_font(int px) {
    static lv_font_t text[4], intl[4], cjk;
    static bool ready;
    if(!ready) {
        static const lv_font_t *const from[4] = { &font_intl_14, &font_intl_16, &font_intl_18, &font_intl_20 };
        cjk = lv_font_source_han_16_cjk; cjk.fallback = &font_cjk_extra_16;
        for(int i = 0; i < 4; i++) {
            intl[i] = *from[i]; intl[i].fallback = &cjk;
            text[i] = *theme_font_base(14 + 2 * i); text[i].fallback = &intl[i];
        }
        ready = true;
    }
    return &text[px >= 20 ? 3 : px >= 18 ? 2 : px == 14 ? 0 : 1];
}
lv_color_t theme_color_from_rgb(uint32_t rgb) { return lv_color_hex(rgb & 0xFFFFFFu); }
void theme_screen_solid(lv_obj_t *root) { if(root) lv_obj_set_style_bg_image_src(root, NULL, 0); }
/* theme_kit.c is linked for ui_on() (a swipe is not a tap); its themed headers are not used */
const theme_kit_t *theme_kit_for_active(void) { return &theme_kit_default; }
lv_obj_t *kit_default_header(lv_obj_t *root, const char *title, lv_event_cb_t back_cb) { (void)root; (void)title; (void)back_cb; return NULL; }

/* ---- volume ---- */
static int volume = SD_VOLUME_DEFAULT;
static int volume_read(void) {
    char text[8];
    int fd = open(SD_VOLUME_PATH, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if(fd < 0) return -1;
    ssize_t n = read(fd, text, sizeof text);
    close(fd);
    if(n > 0 && text[n - 1] == '\n') n--;
    if(n < 1 || n > 3) return -1;
    int value = 0;
    for(ssize_t i = 0; i < n; i++) {
        if(text[i] < '0' || text[i] > '9') return -1;
        value = value * 10 + text[i] - '0';
    }
    return value <= 100 ? value : -1;
}
static bool volume_write(int value) {
    static const char temp[] = SD_VOLUME_PATH ".ui";
    char text[8];
    int length = snprintf(text, sizeof text, "%d\n", value);
    if(mkdir(SD_VOLUME_DIR, 0700) && errno != EEXIST) return false;
    unlink(temp);
    int fd = open(temp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if(fd < 0) return false;
    bool ok = write(fd, text, (size_t)length) == length;
    ok = close(fd) == 0 && ok;
    if(ok && rename(temp, SD_VOLUME_PATH) == 0) return true;
    int why = errno;
    unlink(temp);
    errno = why;
    return false;
}
int sd_volume_init(void) {
    int value = volume_read();
    volume = value < 0 ? SD_VOLUME_DEFAULT : value;
    if(value < 0 && !volume_write(volume)) fprintf(stderr, "riffnook: cannot write %s: %s\n", SD_VOLUME_PATH, strerror(errno));
    return volume;
}
int sd_volume_step(int steps) {
    int value = volume + steps * SD_VOLUME_STEP;
    value = value < 0 ? 0 : value > 100 ? 100 : value;
    if(!volume_write(value)) return -1;   /* also at the ends: a missing file is put back */
    return volume = value;
}

/* ---- keys ---- */
sd_key sd_key_from_code(unsigned code) {
    switch(code) {
    case 259: case 264: case 265: return SD_KEY_POWER;
    case 250: case 268: case 269: return SD_KEY_PLAY;
    case 252: case 262: case 267: return SD_KEY_VOLUME_DOWN;
    case 251: case 263: case 266: return SD_KEY_VOLUME_UP;
    default: return SD_KEY_NONE;
    }
}
bool sd_key_once(sd_press *last, uint32_t now) {
    if(last->seen && now - last->at < SD_KEY_GAP_MS) return false;
    *last = (sd_press){ true, now };
    return true;
}
