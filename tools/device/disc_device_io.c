/* Host-built, temporary DISC diagnostic; no daemon or persistent writes. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/input.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

/* The DISC kernel uses the 32-bit evdev ABI, even if libc time_t is 64-bit. */
_Static_assert(sizeof(struct input_event) == 16, "DISC evdev requires 16-byte input_event");
_Static_assert(offsetof(struct input_event, type) == 8, "DISC evdev type offset");
_Static_assert(offsetof(struct input_event, code) == 10, "DISC evdev code offset");
_Static_assert(offsetof(struct input_event, value) == 12, "DISC evdev value offset");

static volatile sig_atomic_t interrupted;
static void interrupt_run(int sig) { interrupted = sig; }
static int fail(const char *stage) {
    fprintf(stderr, "{\"event\":\"device_io_failed\",\"stage\":\"%s\",\"errno\":%d}\n", stage, errno);
    return 1;
}
static int char_open(const char *path, int flags) {
    int fd = open(path, flags | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (fd >= 0 && (fstat(fd, &st) || !S_ISCHR(st.st_mode))) { close(fd); errno = EINVAL; return -1; }
    return fd;
}
static int frame(int capture) {
    int fd = char_open("/dev/fb0", O_RDONLY);
    struct fb_var_screeninfo v, after;
    struct fb_fix_screeninfo f;
    if (fd < 0) return fail("fb_open");
    if (ioctl(fd, FBIOGET_VSCREENINFO, &v) || ioctl(fd, FBIOGET_FSCREENINFO, &f)) { close(fd); return fail("fb_info"); }
    /* Exact shipped XRGB8888 layout; never guess a different pixel format. */
    if (v.xres != 360 || v.yres != 360 || v.bits_per_pixel != 32 ||
        v.red.offset != 16 || v.green.offset != 8 || v.blue.offset != 0 ||
        v.red.length != 8 || v.green.length != 8 || v.blue.length != 8 ||
        v.red.msb_right || v.green.msb_right || v.blue.msb_right ||
        f.line_length < 1440 || f.line_length > 16384 ||
        (uint64_t)v.xoffset + v.xres > v.xres_virtual ||
        (uint64_t)v.yoffset + v.yres > v.yres_virtual ||
        ((uint64_t)v.xoffset + v.xres) * 4 > f.line_length ||
        ((uint64_t)v.yoffset + v.yres - 1) * f.line_length + ((uint64_t)v.xoffset + v.xres) * 4 > f.smem_len) {
        close(fd); errno = EINVAL; return fail("fb_geometry");
    }
    unsigned char *pixels = NULL;
    if (capture) {
        pixels = malloc(360 * 360 * 4);
        if (!pixels) { close(fd); return fail("allocation"); }
        for (unsigned y = 0; y < 360; ++y) {
            off_t off = (off_t)(v.yoffset + y) * f.line_length + v.xoffset * 4;
            size_t done = 0;
            while (done < 1440) {
                ssize_t n = pread(fd, pixels + y * 1440 + done, 1440 - done, off + done);
                if (n < 0 && errno == EINTR && !interrupted) continue;
                if (n <= 0 || interrupted) { free(pixels); close(fd); return fail("fb_read"); }
                done += (size_t)n;
            }
        }
        if (ioctl(fd, FBIOGET_VSCREENINFO, &after) || after.xoffset != v.xoffset || after.yoffset != v.yoffset ||
            after.xres != v.xres || after.yres != v.yres || after.bits_per_pixel != v.bits_per_pixel) {
            free(pixels); close(fd); errno = EAGAIN; return fail("fb_changed");
        }
    }
    close(fd);
    printf("{\"event\":\"device_frame\",\"width\":360,\"height\":360,\"bits_per_pixel\":32,\"stride\":%u,\"xoffset\":%u,\"yoffset\":%u,\"virtual_width\":%u,\"virtual_height\":%u,\"bytes\":%u,\"atomic\":false}\n",
           f.line_length, v.xoffset, v.yoffset, v.xres_virtual, v.yres_virtual, capture ? 518400 : 0);
    if (pixels && fwrite(pixels, 1, 518400, stdout) != 518400) { free(pixels); return fail("frame_output"); }
    free(pixels);
    return fflush(stdout) ? fail("flush") : 0;
}
static int event(int fd, unsigned short type, unsigned short code, int value) {
    struct input_event e;
    memset(&e, 0, sizeof(e)); e.type = type; e.code = code; e.value = value;
    ssize_t n;
    do { n = write(fd, &e, sizeof(e)); } while (n < 0 && errno == EINTR);
    return n == (ssize_t)sizeof(e) ? 0 : -1;
}
static int release(int fd) {
    int bad = 0;
    bad |= event(fd, EV_ABS, ABS_MT_SLOT, 0);
    bad |= event(fd, EV_ABS, ABS_MT_TRACKING_ID, -1);
    bad |= event(fd, EV_KEY, BTN_TOUCH, 0);
    bad |= event(fd, EV_SYN, SYN_REPORT, 0);
    return bad;
}
static int number(const char *s) {
    char *end; errno = 0; long n = strtol(s, &end, 10);
    return !errno && s[0] && !*end && n >= 0 && n < 360 ? (int)n : -1;
}
static int touch(const char *xs, const char *ys, int release_only, const char *end_xs, const char *end_ys) {
    int x = release_only ? 0 : number(xs), y = release_only ? 0 : number(ys);
    int swipe = end_xs != NULL && end_ys != NULL;
    int end_x = swipe ? number(end_xs) : x, end_y = swipe ? number(end_ys) : y;
    if (x < 0 || y < 0 || end_x < 0 || end_y < 0 || (swipe && x == end_x && y == end_y)) {
        errno = EINVAL; return fail("coordinates");
    }
    int fd = char_open("/dev/input/event1", O_RDWR | O_NONBLOCK);
    if (fd < 0) return fail("touch_open");
    struct input_absinfo ax, ay, slot;
    int tracking[17] = { ABS_MT_TRACKING_ID };
    unsigned char keys[(KEY_MAX + 8) / 8];
    memset(keys, 0, sizeof(keys));
    if (ioctl(fd, EVIOCGABS(ABS_MT_POSITION_X), &ax) || ioctl(fd, EVIOCGABS(ABS_MT_POSITION_Y), &ay) ||
        ioctl(fd, EVIOCGABS(ABS_MT_SLOT), &slot) || ax.minimum != 0 || ay.minimum != 0 ||
        ax.maximum < 359 || ax.maximum > 360 || ay.maximum < 359 || ay.maximum > 360 ||
        slot.minimum != 0 || slot.maximum < 0 || slot.maximum > 15 ||
        ioctl(fd, EVIOCGMTSLOTS((slot.maximum + 2) * sizeof(int)), tracking) || ioctl(fd, EVIOCGKEY(sizeof(keys)), keys) < 0) {
        close(fd); errno = EINVAL; return fail("touch_geometry_or_state");
    }
    /* No concurrent physical finger. release-only is an explicit emergency recovery. */
    int active = !!(keys[BTN_TOUCH / 8] & (1u << (BTN_TOUCH % 8)));
    for (int i = 1; i <= slot.maximum + 1; ++i) active |= tracking[i] >= 0;
    if (!release_only && active) {
        close(fd); errno = EBUSY; return fail("touch_already_down");
    }
    if (interrupted) { close(fd); errno = EINTR; return fail("touch_interrupted"); }
    int bad = 0;
    if (!release_only) {
        bad |= event(fd, EV_ABS, ABS_MT_SLOT, 0);
        bad |= event(fd, EV_ABS, ABS_MT_TRACKING_ID, 0);
        bad |= event(fd, EV_ABS, ABS_MT_POSITION_X, x);
        bad |= event(fd, EV_ABS, ABS_MT_POSITION_Y, y);
        bad |= event(fd, EV_KEY, BTN_TOUCH, 1);
        bad |= event(fd, EV_SYN, SYN_REPORT, 0);
        if (swipe) {
            /* Twelve 25ms moves: fixed 300ms, bounded endpoints, no key/grab. */
            for (int step = 1; step <= 12 && !bad && !interrupted; ++step) {
                struct timespec delay = { 0, 25000000 };
                if (nanosleep(&delay, NULL) || interrupted) { bad = 1; break; }
                bad |= event(fd, EV_ABS, ABS_MT_POSITION_X, x + (end_x - x) * step / 12);
                bad |= event(fd, EV_ABS, ABS_MT_POSITION_Y, y + (end_y - y) * step / 12);
                bad |= event(fd, EV_SYN, SYN_REPORT, 0);
            }
        } else {
            struct timespec delay = { 0, 120000000 };
            if (!bad && !interrupted) nanosleep(&delay, NULL);
        }
    }
    int released = release(fd) == 0;
    close(fd);
    if (bad || !released || interrupted) return fail("touch_or_release");
    if (swipe) {
        printf("{\"event\":\"device_swipe_sent\",\"raw_source\":[%d,%d],\"raw_destination\":[%d,%d],\"steps\":12,\"duration_ms\":300,\"release_written\":true,\"ui_effect_verified\":false}\n", x, y, end_x, end_y);
    } else puts("{\"event\":\"device_touch_sent\",\"release_written\":true,\"ui_effect_verified\":false}");
    return 0;
}
static int input_info(void) {
    int fd = char_open("/dev/input/event1", O_RDONLY | O_NONBLOCK);
    struct input_absinfo ax, ay, slot;
    if (fd < 0) return fail("touch_open");
    if (ioctl(fd, EVIOCGABS(ABS_MT_POSITION_X), &ax) || ioctl(fd, EVIOCGABS(ABS_MT_POSITION_Y), &ay) ||
        ioctl(fd, EVIOCGABS(ABS_MT_SLOT), &slot)) { close(fd); return fail("touch_info"); }
    close(fd);
    printf("{\"event\":\"device_input_info\",\"event_bytes\":%zu,\"x_min\":%d,\"x_max\":%d,\"y_min\":%d,\"y_max\":%d,\"slot_min\":%d,\"slot_max\":%d}\n",
           sizeof(struct input_event), ax.minimum, ax.maximum, ay.minimum, ay.maximum, slot.minimum, slot.maximum);
    return 0;
}
int main(int argc, char **argv) {
    struct sigaction sa; memset(&sa, 0, sizeof(sa)); sa.sa_handler = interrupt_run;
    sigaction(SIGTERM, &sa, NULL); sigaction(SIGINT, &sa, NULL); sigaction(SIGHUP, &sa, NULL); sigaction(SIGALRM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN); alarm(5);
    if (argc == 2 && !strcmp(argv[1], "inspect")) return frame(0);
    if (argc == 2 && !strcmp(argv[1], "shot")) return frame(1);
    if (argc == 2 && !strcmp(argv[1], "input-info")) return input_info();
    if (argc == 2 && !strcmp(argv[1], "release")) return touch(NULL, NULL, 1, NULL, NULL);
    if (argc == 4 && !strcmp(argv[1], "tap")) return touch(argv[2], argv[3], 0, NULL, NULL);
    if (argc == 6 && !strcmp(argv[1], "swipe")) return touch(argv[2], argv[3], 0, argv[4], argv[5]);
    fputs("usage: disc-device-io inspect|input-info|shot|tap RAW_X RAW_Y|swipe RAW_X RAW_Y RAW_END_X RAW_END_Y|release\n", stderr); return 2;
}
