/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Riffnook as a microSD app: the entry point (sd_app.h). The firmware's launcher hands over the display, touch and keys
 * and takes them back when this process ends. Nothing here writes a system setting, runs a script or reboots. */
#include "sd_app.h"
#include "fb_pan.h"
#include "screens.h"
#include "spotify.h"
#include "spotify_art.h"
#include "spotify_catalog.h"
#include "spotify_keyboard.h"
#include "lvgl/src/drivers/evdev/lv_evdev.h"
#include <errno.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/input.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define PANEL 360
#define DIM_MS 60000u            /* idle time until the screen dims, then until it turns off */
#define OFF_MS 180000u
#define BACK_EDGE 64             /* the back swipe, as in main.c: from the left edge, mostly horizontal */
#define BACK_TRAVEL 60
#define BACK_MS 700u

/* ---- input devices, found by name ---- */
static int open_input(const char *name, char *path, size_t size) {
    for(int i = 0; i < 16; i++) {
        char found[64] = "";
        snprintf(path, size, "/dev/input/event%d", i);
        int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if(fd < 0) continue;
        if(ioctl(fd, EVIOCGNAME(sizeof found - 1), found) > 0 && !strcmp(found, name)) return fd;
        close(fd);
    }
    return -1;
}

/* ---- backlight ---- */
#define BACKLIGHT "/sys/class/backlight/backlight/"
static int sysfs_read(const char *path) {
    char text[16];
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if(fd < 0) return -1;
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if(n <= 0) return -1;
    text[n] = 0;
    return atoi(text);
}
static void sysfs_write(const char *path, int value) {
    char text[16];
    int length = snprintf(text, sizeof text, "%d", value);
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if(fd < 0) return;
    if(write(fd, text, (size_t)length) != length) fprintf(stderr, "riffnook: cannot set %s\n", path);
    close(fd);
}
static int lit_level;   /* the brightness the DISC was at when the app started; put back on exit */
static void backlight(int level) {
    sysfs_write(BACKLIGHT "brightness", level);
    sysfs_write(BACKLIGHT "bl_power", level ? 0 : 4);   /* brightness 0 alone leaves the LED driver powered */
}
static void backlight_init(void) {
    lit_level = sysfs_read(BACKLIGHT "brightness");
    if(lit_level <= 0) {                                 /* handed over dark: 60 % */
        int max = sysfs_read(BACKLIGHT "max_brightness");
        lit_level = max > 0 ? (max * 6 + 9) / 10 : 16;
    }
    backlight(lit_level);
}

/* ---- the screen: lit, dimmed, off ---- */
enum { SCREEN_LIT, SCREEN_DIM, SCREEN_OFF };
static int screen;
static uint32_t last_activity;
static lv_indev_t *touch;
static int touch_raw = -1;       /* a second reader of the touch node: a new contact wakes a dark screen */
static bool finger;              /* from touch_raw */
static bool gesture_dropped;     /* the screen turned off under this touch, or this touch woke it */
static void touch_drop(void) {   /* the touch on the panel presses nothing; touch_poll() lets the next one through */
    spotify_scrub_release();
    lv_indev_reset(touch, NULL);
    lv_indev_enable(touch, false);
    gesture_dropped = true;
}
static void screen_set(int state) {
    if(screen == state) return;
    if(state == SCREEN_OFF) touch_drop();   /* no tap may land on a screen nobody sees */
    screen = state;
    spotify_catalog_dimmed(state != SCREEN_LIT);
    spotify_screen_sleep(state == SCREEN_OFF);
    if(state == SCREEN_LIT) {
        last_activity = lv_tick_get();
        lv_refr_now(NULL);       /* the current state is drawn before the light comes on */
    }
    int dim = lit_level / 4;
    backlight(state == SCREEN_LIT ? lit_level : state == SCREEN_DIM ? (dim > 0 ? dim : 1) : 0);
}
static void touch_poll(void) {
    struct input_event events[16];
    ssize_t n;
    bool any = false, contact = false;
    while((n = read(touch_raw, events, sizeof events)) >= (ssize_t)sizeof *events) {
        any = true;
        for(size_t i = 0; i < (size_t)n / sizeof *events; i++) {
            const struct input_event *e = &events[i];
            bool down = finger;
            if(e->type == EV_KEY && e->code == BTN_TOUCH) down = e->value != 0;
            else if(e->type == EV_ABS && e->code == ABS_MT_TRACKING_ID) down = e->value >= 0;
            if(down && !finger) contact = true;
            finger = down;
        }
    }
    if(contact && screen != SCREEN_LIT) {   /* a new touch only: lifting the finger that was down at sleep wakes nothing */
        touch_drop();                       /* also on a dimmed screen: the touch that lights it only lights it */
        screen_set(SCREEN_LIT);
    }
    if(any) last_activity = lv_tick_get();
    /* the touch that woke the screen presses nothing: LVGL hears of the panel again once the finger is up */
    if(screen != SCREEN_OFF && !finger) lv_indev_enable(touch, true);
}

/* ---- hardware keys (shared, never grabbed: the firmware watches the long power press that exits an app) ---- */
static int key_fd = -1;
static void key_press(sd_key key) {
    static sd_press power, play;
    char text[24];
    if(key == SD_KEY_POWER) {
        if(sd_key_once(&power, lv_tick_get())) screen_set(screen == SCREEN_LIT ? SCREEN_OFF : SCREEN_LIT);
        return;
    }
    if(key == SD_KEY_NONE) return;
    if(screen == SCREEN_DIM) screen_set(SCREEN_LIT);   /* a dark screen stays dark: volume and play work in a pocket */
    last_activity = lv_tick_get();
    if(key == SD_KEY_PLAY) {
        if(sd_key_once(&play, lv_tick_get()) && spotify_transport(SPOTIFY_TOGGLE) == SPOTIFY_TRANSPORT_LOCAL) ui_toast("Pick a song to start");
        return;
    }
    int volume = sd_volume_step(key == SD_KEY_VOLUME_UP ? 1 : -1);
    if(volume < 0) { ui_toast("Couldn't change the volume"); return; }
    snprintf(text, sizeof text, "Volume %d%%", volume);
    ui_toast(text);
}
static void keys_poll(void) {
    struct input_event e;
    ssize_t n = 0;
    while(key_fd >= 0 && (n = read(key_fd, &e, sizeof e)) == (ssize_t)sizeof e)
        if(e.type == EV_KEY && (e.value == 1 || (e.value == 2 && sd_key_from_code(e.code) >= SD_KEY_VOLUME_DOWN)))
            key_press(sd_key_from_code(e.code));
    if(key_fd >= 0 && (n == 0 || (n < 0 && errno != EAGAIN && errno != EINTR))) { close(key_fd); key_fd = -1; }
}

/* ---- the back swipe ---- */
static bool gesture_poll(void) {   /* after lv_timer_handler(); true while a finger is down */
    static bool down, owned;
    static lv_point_t from;
    static uint32_t since;
    bool now = lv_indev_get_state(touch) == LV_INDEV_STATE_PRESSED;
    lv_point_t at;
    lv_indev_get_point(touch, &at);
    if(gesture_dropped) { gesture_dropped = false; down = now; owned = true; return now; }
    if(now && !down) { from = at; since = lv_tick_get(); owned = spotify_keyboard_active(); }
    if(now && (spotify_scrubbing() || spotify_keyboard_active())) owned = true;   /* the seek ring or the keyboard has this touch */
    if(!now && down) {
        spotify_scrub_release();
        int dx = at.x - from.x, dy = at.y - from.y;
        if(dy < 0) dy = -dy;
        /* it walks back to Riffnook's Home and stops there: leaving ends the music, so that takes the Back button */
        if(!owned && !spotify_keyboard_active() && from.x < BACK_EDGE && dx >= BACK_TRAVEL && dx > 2 * dy && lv_tick_elaps(since) < BACK_MS)
            spotify_catalog_back();
    }
    down = now;
    return now;
}

static void on_signal(int number) { (void)number; sd_app_exit(); }

int main(void) {
    struct sigaction action = { .sa_handler = on_signal };
    sigemptyset(&action.sa_mask);
    sigaction(SIGTERM, &action, NULL);
    sigaction(SIGINT, &action, NULL);
    sigaction(SIGHUP, &action, NULL);
    setvbuf(stderr, NULL, _IOLBF, 0);

    struct fb_var_screeninfo original;
    int fb = open("/dev/fb0", O_RDWR | O_CLOEXEC);
    if(fb < 0 || ioctl(fb, FBIOGET_VSCREENINFO, &original) < 0) { perror("riffnook: /dev/fb0"); return EXIT_FAILURE; }
    if(original.xres != PANEL || original.yres != PANEL || original.bits_per_pixel != 32) {
        fprintf(stderr, "riffnook: expected a 360x360 32-bit framebuffer\n");
        return EXIT_FAILURE;
    }
    char path[32];
    touch_raw = open_input("cst816t", path, sizeof path);
    if(touch_raw < 0) { fprintf(stderr, "riffnook: no cst816t touch panel\n"); return EXIT_FAILURE; }

    lv_init();
    int result = EXIT_FAILURE;
    if(!fbpan_create("/dev/fb0")) goto restore;
    touch = lv_evdev_create(LV_INDEV_TYPE_POINTER, path);
    if(!touch) { fprintf(stderr, "riffnook: cannot read the touch panel\n"); goto restore; }
    fbpan_bind_touch(touch);
    lv_indev_set_scroll_limit(touch, 18);   /* as main.c: the small round panel is noisy */
    key_fd = open_input("x2000_key", path, sizeof path);
    if(key_fd < 0) fprintf(stderr, "riffnook: no x2000_key: hardware keys are off\n");
    sd_volume_init();

    spotify_create(lv_screen_active());
    spotify_visibility(true);
    lv_refr_now(NULL);
    backlight_init();
    last_activity = lv_tick_get();
    while(!sd_app_exiting()) {
        touch_poll();
        keys_poll();
        uint32_t wait = lv_timer_handler();
        bool pressed = gesture_poll() && screen != SCREEN_OFF;
        if(pressed || spotify_keyboard_active()) last_activity = lv_tick_get();
        uint32_t idle = lv_tick_elaps(last_activity);
        if(screen != SCREEN_OFF && idle >= OFF_MS) screen_set(SCREEN_OFF);
        else if(screen == SCREEN_LIT && idle >= DIM_MS) screen_set(SCREEN_DIM);
        uint32_t cap = pressed || lv_anim_count_running() ? 5 : 30;
        if(screen == SCREEN_OFF) wait = 200;
        else if(wait > cap) wait = cap;
        struct pollfd wake[2] = { { touch_raw, POLLIN, 0 }, { key_fd, POLLIN, 0 } };
        /* a finger on the panel streams events: only a dark or idle screen sleeps on them */
        if(pressed) usleep(wait * 1000); else poll(wake, 2, (int)wait);
    }
    result = EXIT_SUCCESS;
    spotify_visibility(false);              /* drops a pair code and any artwork work */
    backlight(lit_level);
    /* exiting would end the artwork worker before it removes its files, and /tmp is RAM. Killing and collecting the
     * decoder takes at most about 1 s (art.c), well inside the 6 s the launcher allows after its TERM. */
    if(!spotify_art_shutdown(1500)) fprintf(stderr, "riffnook: artwork files may be left in /tmp\n");

restore:
    if(key_fd >= 0) close(key_fd);
    close(touch_raw);
    if(ioctl(fb, FBIOPAN_DISPLAY, &original) < 0) perror("riffnook: restore the framebuffer page");
    close(fb);
    return result;
}
