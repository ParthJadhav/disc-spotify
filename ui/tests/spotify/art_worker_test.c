/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test of the Spotify artwork worker: the real overlay spotify_art.c, art.c (owned-child lifecycle) and
 * catalog_ipc.c (wire), against a scripted native on a private 0700 Unix socket and a scripted decoder executable.
 * No network, account, device, LVGL or real Spotify bytes. The decoder modes themselves are tested by artdec_test.py
 * against the real diskos-artdec build. */
#include "catalog_ipc.c"
#include "art.c"
#include "spotify_art.c"
#include <signal.h>
#include <dirent.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/resource.h>

static int failures, checks;
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)

/* art.c's SD hooks: Spotify art never takes SD admission */
static int sd_calls;
int sd_io_begin(void) { sd_calls++; return 1; }
void sd_io_end(void) { sd_calls++; }
void sd_io_fault(void) { sd_calls++; }
/* the global decode lock (ui.c), real */
static pthread_mutex_t decode_mu = PTHREAD_MUTEX_INITIALIZER;
void ui_decode_lock(void) { pthread_mutex_lock(&decode_mu); }
void ui_decode_unlock(void) { pthread_mutex_unlock(&decode_mu); }

#define INSTANCE "0123456789abcdef0123456789abcdef"
#define IMAGE "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
static char dir[64], sock[128], decoder[160], bmp42[160], bmp148[160], bmp360[160], expect_in[160];

/* ---------------- scripted native ---------------- */
enum { N_SERVE, N_PENDING_FOREVER, N_ERROR, N_BAD_OFFSET };
static struct {
    pthread_mutex_t mu;
    int mode, pending_left, gets, cancels, polls;
    uint64_t cancel_id, last_id;
    uint64_t poll_at[64];
    char error[32];
    char last_request[512];
    unsigned char image[98304];
    unsigned total;
} native = { .mu = PTHREAD_MUTEX_INITIALIZER };
static int listener = -1;
static uint64_t mono(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000; }
static void b64(const unsigned char *in, size_t n, char *out) {
    static const char T[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t o = 0;
    for(size_t i = 0; i < n; i += 3) {
        unsigned v = in[i] << 16 | (i + 1 < n ? in[i + 1] << 8 : 0) | (i + 2 < n ? in[i + 2] : 0);
        out[o++] = T[v >> 18 & 63]; out[o++] = T[v >> 12 & 63]; out[o++] = i + 1 < n ? T[v >> 6 & 63] : '='; out[o++] = i + 2 < n ? T[v & 63] : '=';
    }
    out[o] = 0;
}
static uint64_t field(const char *line, const char *name) {
    const char *p = strstr(line, name); return p ? strtoull(p + strlen(name), NULL, 10) : UINT64_MAX;
}
static void *serve(void *unused) {
    (void)unused;
    for(;;) {
        int fd = accept(listener, NULL, NULL);
        if(fd < 0) return NULL;
        char line[600]; size_t used = 0;
        while(used < sizeof line - 1) { ssize_t n = read(fd, line + used, 1); if(n <= 0) break; used += (size_t)n; if(line[used - 1] == '\n') break; }
        line[used] = 0;
        static char reply[8192]; static char data[4200];
        pthread_mutex_lock(&native.mu);
        snprintf(native.last_request, sizeof native.last_request, "%s", line);
        uint64_t id = field(line, "\"request_id\":"), offset = field(line, "\"offset\":");
        if(strstr(line, "\"art_cancel\"")) {
            native.cancels++; native.cancel_id = id;
            snprintf(reply, sizeof reply, "{\"accepted\":false,\"art\":{\"state\":\"unavailable\"},\"error\":null,\"ok\":true,\"v\":7}\n");
        } else {
            native.gets++; native.last_id = id;
            if(native.mode == N_ERROR) snprintf(reply, sizeof reply, "{\"accepted\":false,\"art\":null,\"error\":\"%s\",\"ok\":false,\"v\":7}\n", native.error);
            else if(native.mode == N_PENDING_FOREVER || native.pending_left > 0) {
                if(native.pending_left > 0) native.pending_left--;
                if(native.polls < 64) native.poll_at[native.polls] = mono();
                native.polls++;
                snprintf(reply, sizeof reply, "{\"accepted\":false,\"art\":{\"request_id\":5,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}\n");
            } else {
                unsigned at = (unsigned)offset, n = native.total - at < 3072 ? native.total - at : 3072;
                b64(native.image + at, n, data);
                snprintf(reply, sizeof reply, "{\"accepted\":false,\"art\":{\"data_b64\":\"%s\",\"eof\":%s,\"image_id\":\"%s\",\"offset\":%u,\"request_id\":5,\"size\":%s,\"state\":\"ready\",\"total_bytes\":%u},\"error\":null,\"ok\":true,\"v\":7}\n",
                         data, at + n == native.total ? "true" : "false", IMAGE, native.mode == N_BAD_OFFSET && at ? at + 3072 : at,
                         strstr(line, "\"size\":300") ? "300" : "64", native.total);
            }
        }
        pthread_mutex_unlock(&native.mu);
        ssize_t w = write(fd, reply, strlen(reply)); (void)w;
        close(fd);
    }
}
static void native_reset(int mode, int pending, unsigned total) {
    pthread_mutex_lock(&native.mu);
    native.mode = mode; native.pending_left = pending; native.gets = native.cancels = native.polls = 0; native.cancel_id = native.last_id = 0;
    native.total = total; for(unsigned i = 0; i < total; i++) native.image[i] = (unsigned char)(i * 37 + 11);
    pthread_mutex_unlock(&native.mu);
    FILE *f = fopen(expect_in, "wb"); fwrite(native.image, 1, total, f); fclose(f);
}

/* ---------------- fixtures ---------------- */
static void write_bmp(const char *path, unsigned n) {
    unsigned stride = (n * 3 + 3) & ~3u, size = 54 + stride * n;
    unsigned char *b = calloc(1, size);
    b[0] = 'B'; b[1] = 'M'; memcpy(b + 2, &size, 4); b[10] = 54; b[14] = 40; memcpy(b + 18, &n, 4); memcpy(b + 22, &n, 4); b[26] = 1; b[28] = 24;
    unsigned dsz = stride * n; memcpy(b + 34, &dsz, 4);
    for(unsigned y = 0; y < n; y++) for(unsigned x = 0; x < n; x++) {   /* top-down (x, y, 7) stored bottom-up as B,G,R */
        unsigned char *p = b + 54 + (size_t)(n - 1 - y) * stride + x * 3; p[0] = (unsigned char)x; p[1] = (unsigned char)y; p[2] = 7;
    }
    FILE *f = fopen(path, "wb"); fwrite(b, 1, size, f); fclose(f); free(b);
}
static spotify_art_job job(uint64_t serial, unsigned size) {
    spotify_art_job j; memset(&j, 0, sizeof j);
    struct stat st; stat(sock, &st);
    j.serial = serial; j.size = size; j.generation = 12; j.epoch = 4; j.native_inode = (uint64_t)st.st_ino; j.native_device = (uint64_t)st.st_dev;
    snprintf(j.socket, sizeof j.socket, "%s", sock); snprintf(j.instance, sizeof j.instance, INSTANCE); snprintf(j.image_id, sizeof j.image_id, IMAGE);
    return j;
}
static bool wait_result(spotify_art_result *r, unsigned ms) {
    for(unsigned t = 0; t < ms; t += 10) { if(spotify_art_take(r)) return true; usleep(10000); }
    return false;
}
static int stage_dirs(void) {
    DIR *d = opendir(SPOTIFY_ART_STAGE); int n = 0; struct dirent *e;
    while(d && (e = readdir(d))) n += !strncmp(e->d_name, ".disc-spotify-art-", 18);
    if(d) closedir(d); return n;
}
static int registered(void) { int n = 0; pthread_mutex_lock(&g_pid_mu); for(int i = 0; i < ART_MAX_CHILDREN; i++) n += g_all_pids[i] != 0; pthread_mutex_unlock(&g_pid_mu); return n; }
static void decoder_action(const char *mode, const char *action, const char *bmp) {
    setenv("EXPECT_MODE", mode, 1); setenv("DECODER_ACTION", action, 1); setenv("BMP", bmp, 1); setenv("EXPECT_INPUT", expect_in, 1);
}

int main(void) {
    signal(SIGPIPE, SIG_IGN);
    struct rlimit nof = { 256, 256 }; setrlimit(RLIMIT_NOFILE, &nof);   /* art.c's fd-closing fallback (no /proc here) */
    snprintf(dir, sizeof dir, "/tmp/disc-arttest-XXXXXX"); if(!mkdtemp(dir)) return 2;
    chmod(dir, 0700);
    snprintf(sock, sizeof sock, "%s/catalog.sock", dir); snprintf(decoder, sizeof decoder, "%s/artdec", dir);
    snprintf(bmp42, sizeof bmp42, "%s/42.bmp", dir); snprintf(bmp148, sizeof bmp148, "%s/148.bmp", dir); snprintf(expect_in, sizeof expect_in, "%s/expect", dir);
    snprintf(bmp360, sizeof bmp360, "%s/360.bmp", dir);
    write_bmp(bmp42, 42); write_bmp(bmp148, 148); write_bmp(bmp360, 360);
    FILE *f = fopen(decoder, "w");
    fprintf(f, "#!/bin/sh\n[ \"$#\" = 3 ] && [ \"$1\" = \"$EXPECT_MODE\" ] || exit 2\n"
               "case \"$DECODER_ACTION\" in sleep) sleep 10; exit 0;; fail) exit 4;; esac\n"
               "cmp -s \"$2\" \"$EXPECT_INPUT\" || exit 5\n[ \"$(ls -A \"$3\")\" = in ] || exit 6\ncp \"$BMP\" \"$3/s.bmp\"\n");
    fclose(f); chmod(decoder, 0700);
    CHECK(!strcmp(art_spotify_decoder(), "/opt/diskos/bin/diskos-artdec"), "production default decoder path (no root-owned override here)");
    snprintf(g_spotify_path, sizeof g_spotify_path, "%s", decoder);   /* test seam: the resolved path */
    listener = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un a = { 0 }; a.sun_family = AF_UNIX; snprintf(a.sun_path, sizeof a.sun_path, "%s", sock);
    if(bind(listener, (struct sockaddr *)&a, sizeof a) || listen(listener, 8) || chmod(sock, 0600)) { perror("socket"); return 2; }
    pthread_t server; pthread_create(&server, NULL, serve, NULL);
    int stages0 = stage_dirs();
    spotify_art_result r;

    /* 1. 64 px: two pending polls, three chunks (3072+3072+856), decode, top-down pixels, no leftovers */
    native_reset(N_SERVE, 2, 7000); decoder_action("spotify64", "copy", bmp42);
    uint64_t t0 = mono();
    spotify_art_job j1 = job(1, 64); CHECK(spotify_art_submit(&j1), "worker starts");
    CHECK(wait_result(&r, 5000) && r.serial == 1 && r.status == SPOTIFY_ART_DONE && r.side == 42 && r.pixels, "64 px image decoded (status %d)", r.status);
    if(r.pixels) CHECK(r.pixels[(5 * 42 + 9) * 3] == 9 && r.pixels[(5 * 42 + 9) * 3 + 1] == 5 && r.pixels[(5 * 42 + 9) * 3 + 2] == 7, "pixels top-down B,G,R");
    spotify_art_free(r.pixels);
    CHECK(native.gets == 5 && native.cancels == 0 && native.polls == 2, "2 pending + 3 chunks, no cancel (gets %d)", native.gets);
    CHECK(native.poll_at[1] - native.poll_at[0] >= 195 && mono() - t0 >= 400, "pending polled at most 5 Hz");
    CHECK(stage_dirs() == stages0 && registered() == 0 && sd_calls == 0, "tmpfs stage removed, child reaped, SD untouched");

    /* 2. 300 px: 32 chunks to the 96 KiB cap */
    native_reset(N_SERVE, 0, 98304); decoder_action("spotify300", "copy", bmp148);
    spotify_art_job j2 = job(2, 300); spotify_art_submit(&j2);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.side == 148, "300 px at the 96 KiB cap decoded");
    CHECK(native.gets == 32, "32 sequential chunks (%d)", native.gets);
    spotify_art_free(r.pixels);
    /* 2b. the full-circle cover: the same 300 px image from native, decoded by spotify360 to 360 px */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify360", "copy", bmp360);
    spotify_art_job j2b = job(22, 360); spotify_art_submit(&j2b);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.side == 360 && r.pixels, "360: the 300 px image decoded to 360 px (status %d)", r.status);
    CHECK(native.gets == 3, "360: fetched as the 300 px image (%d chunks)", native.gets);
    spotify_art_free(r.pixels);

    /* 3. superseded while pending: one art_cancel with the returned ID, then the new job runs */
    native_reset(N_PENDING_FOREVER, 0, 7000); decoder_action("spotify64", "copy", bmp42);
    spotify_art_job j3 = job(3, 64); spotify_art_submit(&j3); usleep(500000);
    native_reset(N_SERVE, 0, 7000);
    native.mode = N_SERVE; native.cancels = 0;
    spotify_art_job j4 = job(4, 64); spotify_art_submit(&j4);
    CHECK(wait_result(&r, 5000) && r.serial == 4 && r.status == SPOTIFY_ART_DONE, "the newer job wins");
    CHECK(native.cancels == 1 && native.cancel_id == 5, "the abandoned transfer was cancelled once with its request ID");
    spotify_art_free(r.pixels);
    CHECK(!spotify_art_take(&r), "the superseded job leaves no result");

    /* 4. closed errors: stale_* is STALE, the rest FAILED; exactly one request, no retry */
    const char *errors[] = { "stale_catalog", "stale_art", "stale_instance", "busy", "art_unavailable", "art_limit", "invalid_request" };
    for(unsigned i = 0; i < 7; i++) {
        native_reset(N_ERROR, 0, 7000); snprintf(native.error, sizeof native.error, "%s", errors[i]);
        spotify_art_job e = job(10 + i, 64); spotify_art_submit(&e);
        CHECK(wait_result(&r, 3000) && r.status == (i < 3 ? SPOTIFY_ART_STALE : SPOTIFY_ART_FAILED) && !r.pixels && native.gets == 1 && native.cancels == 0,
              "%s -> %s, one request", errors[i], i < 3 ? "stale" : "failed");
    }

    /* 5. a chunk out of order is refused; the transfer is cancelled */
    native_reset(N_BAD_OFFSET, 0, 7000);
    spotify_art_job j5 = job(20, 64); spotify_art_submit(&j5);
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_FAILED && native.cancels == 1 && native.cancel_id == 5, "out-of-order chunk fails and cancels");

    /* 6. a replaced socket (other inode) is refused before any request */
    native_reset(N_SERVE, 0, 7000);
    spotify_art_job j6 = job(21, 64); j6.native_inode++; spotify_art_submit(&j6);
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_FAILED && native.gets == 0, "restarted catalog socket refused");

    /* 7. decoder failure exit status */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "fail", bmp42);
    spotify_art_job j7 = job(22, 64); spotify_art_submit(&j7);
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_FAILED && registered() == 0, "decoder failure: placeholder, child reaped");

    /* 8. a hung decoder is killed at the 3 s budget and reaped */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "sleep", bmp42);
    uint64_t t8 = mono(); spotify_art_job j8 = job(23, 64); spotify_art_submit(&j8);
    CHECK(wait_result(&r, 6000) && r.status == SPOTIFY_ART_FAILED, "hung decoder fails");
    uint64_t took = mono() - t8;
    CHECK(took >= 2900 && took < 4500 && registered() == 0 && stage_dirs() == stages0, "killed at the decode budget (%llu ms), reaped, stage removed", (unsigned long long)took);

    /* 9. cancel during decode kills only the Spotify child, promptly */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "sleep", bmp42);
    unsigned local0 = g_cancel_gen;
    spotify_art_job j9 = job(24, 64); spotify_art_submit(&j9);
    for(int i = 0; i < 300 && !g_spotify_pid; i++) usleep(10000);
    uint64_t t9 = mono(); spotify_art_cancel();
    for(int i = 0; i < 300 && registered(); i++) usleep(10000);
    CHECK(registered() == 0 && mono() - t9 < 1000 && g_cancel_gen == local0, "cancel kills the Spotify decode within 1 s; local cancel token untouched");
    usleep(200000); CHECK(!spotify_art_take(&r), "a cancelled job publishes nothing");
    CHECK(stage_dirs() == stages0, "cancelled stage removed");

    /* 10. the decode budget includes waiting for the shared decode lock (a local decode holds it 3.5 s) */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "copy", bmp42);
    ui_decode_lock();
    spotify_art_job j10 = job(25, 64); spotify_art_submit(&j10);
    usleep(3500000); ui_decode_unlock();
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_FAILED && native.gets == 3, "lock wait past the budget: no decode, placeholder");

    /* 11. local art_cancel never reaches a Spotify decode */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "copy", bmp42);
    spotify_art_job j11 = job(26, 64); spotify_art_submit(&j11);
    for(int i = 0; i < 20; i++) { art_cancel(); usleep(20000); }
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_DONE, "local-music cancels leave the Spotify decode alone");
    spotify_art_free(r.pixels);

    CHECK(stage_dirs() == stages0 && registered() == 0, "no stage or child left");
    close(listener); unlink(sock);
    unlink(decoder); unlink(bmp42); unlink(bmp148); unlink(expect_in); rmdir(dir);
    printf("art worker checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
