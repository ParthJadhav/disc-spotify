/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The microSD app's host side (ui/sd_app.h), linked like the shipping binary: Back on the root leaves the app, no text
 * offers a restart or settings it cannot open, the volume file, the key map. Argument: a fresh private directory. */
#include "lvgl/lvgl.h"
#include "sd_app.h"
#include "screens.h"
#include "spotify.h"
#include "spotify_catalog.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(x) do { if(!(x)) { fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #x); exit(1); } } while(0)
static uint32_t ticks;
static uint32_t tick_cb(void) { return ticks; }
static lv_point_t finger;
static bool pressed;
static void pointer(lv_indev_t *indev, lv_indev_data_t *data) { (void)indev; data->point = finger; data->state = pressed ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED; }
static void flush(lv_display_t *display, const lv_area_t *area, uint8_t *pixels) { (void)area; (void)pixels; lv_display_flush_ready(display); }
static void run(unsigned ms) { for(unsigned i = 0; i < ms; i += 10) { ticks += 10; lv_timer_handler(); } }
static void tap(int x, int y) { finger = (lv_point_t){ x, y }; pressed = true; run(80); pressed = false; run(80); }

static lv_obj_t *find_label(lv_obj_t *root, const char *text) {
    if(lv_obj_check_type(root, &lv_label_class) && strstr(lv_label_get_text(root), text)) return root;
    for(uint32_t i = 0; i < lv_obj_get_child_count(root); i++) {
        lv_obj_t *found = find_label(lv_obj_get_child(root, (int32_t)i), text);
        if(found) return found;
    }
    return NULL;
}
static bool shown(lv_obj_t *object) {
    if(!object) return false;
    for(; object; object = lv_obj_get_parent(object)) if(lv_obj_has_flag(object, LV_OBJ_FLAG_HIDDEN)) return false;
    return true;
}
static void put(const char *text) { FILE *f = fopen(SD_VOLUME_PATH, "w"); CHECK(f); fputs(text, f); fclose(f); }
static void expect(const char *text) {
    char got[16] = ""; FILE *f = fopen(SD_VOLUME_PATH, "r"); CHECK(f);
    CHECK(fgets(got, sizeof got, f)); fclose(f); CHECK(!strcmp(got, text));
}

static void volume_test(void) {
    CHECK(sd_volume_init() == 15); expect("15\n");
    CHECK(sd_volume_step(1) == 20); expect("20\n");
    for(int i = 0; i < 5; i++) sd_volume_step(-1);
    CHECK(sd_volume_step(-1) == 0); expect("0\n");
    put("98\n"); CHECK(sd_volume_init() == 98); CHECK(sd_volume_step(1) == 100); CHECK(sd_volume_step(1) == 100); expect("100\n");
    static const char *const bad[] = { "101\n", "-1\n", "", "\n", "1000\n", "7x\n", " 5\n", "12345678901\n" };
    for(unsigned i = 0; i < sizeof bad / sizeof *bad; i++) { put(bad[i]); CHECK(sd_volume_init() == 15); expect("15\n"); }
    CHECK(access(SD_VOLUME_PATH ".ui", F_OK));
    struct stat st; CHECK(!stat(SD_VOLUME_PATH, &st) && (st.st_mode & 0777) == 0600);
    CHECK(!unlink(SD_VOLUME_PATH) && !rmdir(SD_VOLUME_DIR));
    FILE *f = fopen(SD_VOLUME_DIR, "w"); CHECK(f); fclose(f);   /* not a directory: refused, the old volume stays */
    CHECK(sd_volume_step(1) == -1);
    CHECK(!unlink(SD_VOLUME_DIR)); CHECK(sd_volume_step(1) == 20);
}
static void key_test(void) {
    CHECK(sd_key_from_code(259) == SD_KEY_POWER && sd_key_from_code(250) == SD_KEY_PLAY);
    CHECK(sd_key_from_code(252) == SD_KEY_VOLUME_DOWN && sd_key_from_code(251) == SD_KEY_VOLUME_UP);
    CHECK(sd_key_from_code(249) == SD_KEY_NONE && sd_key_from_code(253) == SD_KEY_NONE && sd_key_from_code(270) == SD_KEY_NONE);
    /* one press, several reports: acted on once, also within one tick, at tick 0 and over the tick's wrap */
    static const uint32_t starts[] = { 100, 101, 0, 1, UINT32_MAX, UINT32_MAX - 100 };
    for(unsigned i = 0; i < sizeof starts / sizeof *starts; i++) {
        sd_press press = { 0 }; uint32_t t = starts[i];
        CHECK(sd_key_once(&press, t)); CHECK(!sd_key_once(&press, t)); CHECK(!sd_key_once(&press, t + 1));
        CHECK(!sd_key_once(&press, t + SD_KEY_GAP_MS - 1)); CHECK(sd_key_once(&press, t + SD_KEY_GAP_MS));
        CHECK(!sd_key_once(&press, t + SD_KEY_GAP_MS));
    }
}

int main(int argc, char **argv) {
    CHECK(argc == 2 && !chdir(argv[1]));
    volume_test(); key_test();
    /* no service at all: the launcher failed to start it */
    char absent[512]; CHECK(getcwd(absent, sizeof absent - 16)); strcat(absent, "/catalog.sock");
    setenv("DISC_SPOTIFY_CATALOG", absent, 1);
    lv_init(); lv_tick_set_cb(tick_cb);
    lv_display_t *display = lv_display_create(360, 360);
    static uint8_t pixels[360 * 60 * 4] __attribute__((aligned(64)));
    lv_display_set_color_format(display, LV_COLOR_FORMAT_XRGB8888);
    lv_display_set_buffers(display, pixels, NULL, sizeof pixels, LV_DISPLAY_RENDER_MODE_PARTIAL);
    lv_display_set_flush_cb(display, flush);
    lv_indev_t *indev = lv_indev_create(); lv_indev_set_type(indev, LV_INDEV_TYPE_POINTER); lv_indev_set_read_cb(indev, pointer);
    lv_obj_t *root = lv_screen_active();
    spotify_create(root); spotify_visibility(true); run(200);
    CHECK(shown(find_label(root, "Starting Riffnook")));

    CHECK(!find_label(root, "Restart DISC") && !find_label(root, "Wi-Fi settings") && find_label(root, "Exit Riffnook"));
    CHECK(!spotify_catalog_back() && !sd_app_exiting());        /* the root has nothing to go back to, and asking exits nothing */
    CHECK(spotify_transport(SPOTIFY_TOGGLE) == SPOTIFY_TRANSPORT_LOCAL && ui_spotify_source_ok() && !ui_local_audio_playing());

    /* the volume toast: inside the glass by 6 px, taken down by itself */
    ui_toast("Volume 100%");
    lv_obj_t *label = find_label(root, "Volume 100%"); CHECK(label && shown(label));
    lv_obj_update_layout(root); lv_area_t a; lv_obj_get_coords(label, &a);
    CHECK(hypot(a.x1 - 180, a.y1 - 180) <= 174 && hypot(a.x2 - 180, a.y1 - 180) <= 174);
    run(2400); CHECK(!shown(label));
    /* panel off and on again keeps the screen */
    spotify_screen_sleep(true); run(300); spotify_screen_sleep(false); run(100);
    CHECK(shown(find_label(root, "Starting Riffnook")));

    CHECK(!sd_app_exiting()); tap(112, 56);                     /* the corner Back (90,34 44x44) */
    CHECK(sd_app_exiting());
    puts("microSD app: links, volume, keys, words, Back exits from the root: PASS");
    return 0;
}
