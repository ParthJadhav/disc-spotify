/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test of the Spotify artwork worker: the real overlay spotify_art.c, art.c (owned-child lifecycle) and
 * catalog_ipc.c (wire), against a scripted native on a private 0700 Unix socket and a scripted decoder executable.
 * No network, account, device, LVGL or real Spotify bytes. The decoder modes themselves are tested by artdec_test.py
 * against the real diskos-artdec build. */
#include "catalog_ipc.c"
#include "art.c"
/* Measured seams, for spotify_art.c only: its sleeps, its polls (on a catalog socket or on its wake pipe) and its heap,
 * counted so the tests can say how often the worker wakes and how much it holds at once. */
static unsigned sa_sleeps, sa_sock_polls, sa_wake_polls;
static size_t sa_live, sa_peak;
static pthread_mutex_t sa_heap_mu = PTHREAD_MUTEX_INITIALIZER;
static int counted_usleep(useconds_t us) { __atomic_fetch_add(&sa_sleeps, 1, __ATOMIC_SEQ_CST); return usleep(us); }
static int sa_wake_fd(void);
static int counted_poll(struct pollfd *p, nfds_t n, int ms) {
    __atomic_fetch_add(p[0].fd == sa_wake_fd() ? &sa_wake_polls : &sa_sock_polls, 1, __ATOMIC_SEQ_CST);
    return poll(p, n, ms);
}
static void *counted_malloc(size_t n) {
    size_t *h = malloc(n + 16); if(!h) return NULL;
    h[0] = n; pthread_mutex_lock(&sa_heap_mu); sa_live += n; if(sa_live > sa_peak) sa_peak = sa_live; pthread_mutex_unlock(&sa_heap_mu);
    return (char *)h + 16;
}
static void counted_free(void *q) {
    if(!q) return;
    size_t *h = (size_t *)((char *)q - 16);
    pthread_mutex_lock(&sa_heap_mu); sa_live -= h[0]; pthread_mutex_unlock(&sa_heap_mu); free(h);
}
#define usleep counted_usleep
#define poll counted_poll
#define malloc counted_malloc
#define free counted_free
#include "spotify_art.c"
#undef usleep
#undef poll
#undef malloc
#undef free
static int sa_wake_fd(void) { return sa_wake[0]; }
static void measure_reset(void) {
    __atomic_store_n(&sa_sleeps, 0, __ATOMIC_SEQ_CST); __atomic_store_n(&sa_sock_polls, 0, __ATOMIC_SEQ_CST); __atomic_store_n(&sa_wake_polls, 0, __ATOMIC_SEQ_CST);
    pthread_mutex_lock(&sa_heap_mu); sa_peak = sa_live; pthread_mutex_unlock(&sa_heap_mu);
}
#include <signal.h>
#include <dirent.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/resource.h>
#include <sys/time.h>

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
/* sock fits sun_path (104 macOS, 108 Linux) and so the job's socket field: never truncated into a wrong path */
static char dir[64], sock[sizeof ((struct sockaddr_un *)0)->sun_path], decoder[160], bmp42[160], bmp148[160], bmp360[160], expect_in[160];

/* ---------------- scripted native ---------------- */
enum { N_SERVE, N_PENDING_FOREVER, N_ERROR, N_BAD_OFFSET };
static struct {
    pthread_mutex_t mu;
    int mode, pending_left, gets, cancels, polls;
    unsigned delay_ms;                       /* each reply this late (native busy downloading) */
    uint64_t cancel_id, last_id;
    uint64_t poll_at[64];
    char error[32];
    char last_request[600], first_request[600], last_cancel[600];   /* whole request lines (serve reads <= 599 bytes) */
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
        if(!native.gets && !native.cancels) snprintf(native.first_request, sizeof native.first_request, "%s", line);
        unsigned delay = native.delay_ms;
        uint64_t id = field(line, "\"request_id\":"), offset = field(line, "\"offset\":");
        if(strstr(line, "\"art_cancel\"")) {
            native.cancels++; native.cancel_id = id; snprintf(native.last_cancel, sizeof native.last_cancel, "%s", line);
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
        if(delay) usleep(delay * 1000);
        ssize_t w = write(fd, reply, strlen(reply)); (void)w;
        close(fd);
    }
}
static void native_reset(int mode, int pending, unsigned total) {
    pthread_mutex_lock(&native.mu);
    native.mode = mode; native.pending_left = pending; native.gets = native.cancels = native.polls = 0; native.cancel_id = native.last_id = 0; native.delay_ms = 0;
    native.first_request[0] = native.last_cancel[0] = 0;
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
/* every pixel of a decode is the fixture's top-down (x, y, 7) as B,G,R */
static bool pixels_exact(const uint8_t *p, unsigned n) {
    for(unsigned y = 0; y < n; y++) for(unsigned x = 0; x < n; x++) {
        const uint8_t *q = p + ((size_t)y * n + x) * 3;
        if(q[0] != (uint8_t)x || q[1] != (uint8_t)y || q[2] != 7) return false;
    }
    return true;
}
static int native_count(int *field) { pthread_mutex_lock(&native.mu); int n = *field; pthread_mutex_unlock(&native.mu); return n; }
static bool wait_result(spotify_art_result *r, unsigned ms) {
    for(unsigned t = 0; t < ms; t += 10) { if(spotify_art_take(r)) return true; usleep(10000); }
    return false;
}
static int stage_dirs(void) {
    DIR *d = opendir(SPOTIFY_ART_STAGE); int n = 0; struct dirent *e;
    while(d && (e = readdir(d))) n += !strncmp(e->d_name, ".disc-spotify-art-", 18);
    if(d) closedir(d);
    return n;
}
static int registered(void) { int n = 0; pthread_mutex_lock(&g_pid_mu); for(int i = 0; i < ART_MAX_CHILDREN; i++) n += g_all_pids[i] != 0; pthread_mutex_unlock(&g_pid_mu); return n; }
static void decoder_action(const char *mode, const char *action, const char *bmp) {
    setenv("EXPECT_MODE", mode, 1); setenv("DECODER_ACTION", action, 1); setenv("BMP", bmp, 1); setenv("EXPECT_INPUT", expect_in, 1);
}

static void on_alarm(int number) { (void)number; }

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
    if(r.pixels) CHECK(pixels_exact(r.pixels, 42), "42 px (padded rows): every pixel top-down B,G,R");
    CHECK(!strcmp(native.first_request, "{\"v\":7,\"command\":\"art_get\",\"instance_id\":\"" INSTANCE "\",\"generation\":12,\"art_epoch\":4,\"image_id\":\"" IMAGE "\",\"size\":64,\"offset\":0,\"request_id\":0}\n"),
          "the first request is byte-exact (%s)", native.first_request);
    spotify_art_free(r.pixels);
    CHECK(native.gets == 5 && native.cancels == 0 && native.polls == 2, "2 pending + 3 chunks, no cancel (gets %d)", native.gets);
    CHECK(native.poll_at[1] - native.poll_at[0] >= 195 && mono() - t0 >= 400, "pending polled at most 5 Hz");
    CHECK(stage_dirs() == stages0 && registered() == 0 && sd_calls == 0, "tmpfs stage removed, child reaped, SD untouched");

    /* 2. 300 px: 32 chunks to the 96 KiB cap */
    native_reset(N_SERVE, 0, 98304); decoder_action("spotify300", "copy", bmp148);
    spotify_art_job j2 = job(2, 300); spotify_art_submit(&j2);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.side == 148, "300 px at the 96 KiB cap decoded");
    CHECK(native.gets == 32, "32 sequential chunks (%d)", native.gets);
    if(r.pixels) CHECK(pixels_exact(r.pixels, 148), "148 px: every pixel top-down B,G,R");
    spotify_art_free(r.pixels);
    /* 2b. the full-circle cover: the same 300 px image from native, decoded by spotify360 to 360 px */
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify360", "copy", bmp360);
    spotify_art_job j2b = job(22, 360); spotify_art_submit(&j2b);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.side == 360 && r.pixels, "360: the 300 px image decoded to 360 px (status %d)", r.status);
    CHECK(native.gets == 3, "360: fetched as the 300 px image (%d chunks)", native.gets);
    if(r.pixels) CHECK(pixels_exact(r.pixels, 360), "360 px: every pixel top-down B,G,R");
    spotify_art_free(r.pixels);

    /* 3. superseded while pending: one art_cancel with the returned ID, then the new job runs.
     * The supersede has to land while job 3 is still pending: the native therefore stays N_PENDING_FOREVER until the
     * cancel for the abandoned transfer has been observed, and only then is it switched to serve j4. Flipping the mode
     * to N_SERVE while job 3 is still wanted lets job 3's next 5 Hz poll be served real data, so it finishes (and may
     * publish) instead of being cancelled, and its straggler fetch then contaminates the counts of later cases. Gate
     * on the native's own counters rather than on a fixed sleep, so the ordering holds under any scheduling. */
    native_reset(N_PENDING_FOREVER, 0, 7000); decoder_action("spotify64", "copy", bmp42);
    spotify_art_job j3 = job(3, 64); spotify_art_submit(&j3);
    for(int i = 0; i < 500 && native_count(&native.polls) < 1; i++) usleep(1000);   /* job 3 is polling pending */
    spotify_art_job j4 = job(4, 64); spotify_art_submit(&j4);                        /* supersede it mid-pending */
    for(int i = 0; i < 500 && native_count(&native.cancels) < 1; i++) usleep(1000); /* its transfer is cancelled */
    pthread_mutex_lock(&native.mu); native.mode = N_SERVE; pthread_mutex_unlock(&native.mu);   /* now serve j4 */
    CHECK(wait_result(&r, 5000) && r.serial == 4 && r.status == SPOTIFY_ART_DONE, "the newer job wins");
    CHECK(native.cancels == 1 && native.cancel_id == 5, "the abandoned transfer was cancelled once with its request ID");
    CHECK(!strcmp(native.last_cancel, "{\"v\":7,\"command\":\"art_cancel\",\"instance_id\":\"" INSTANCE "\",\"generation\":12,\"art_epoch\":4,\"request_id\":5}\n"),
          "the cancel is byte-exact (%s)", native.last_cancel);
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

    /* 12. measured: a slow native (40 ms a reply). Each exchange sleeps in poll() on its socket until the reply is
     * readable: no fixed 2 ms ticks (about 20 a reply before), at most two polls an exchange. */
    native_reset(N_SERVE, 0, 7000); native.delay_ms = 40; decoder_action("spotify64", "copy", bmp42); measure_reset();
    spotify_art_job j12 = job(27, 64); spotify_art_submit(&j12);
    CHECK(wait_result(&r, 3000) && r.status == SPOTIFY_ART_DONE && native.gets == 3, "slow native: decoded");
    spotify_art_free(r.pixels);
    unsigned sleeps = __atomic_load_n(&sa_sleeps, __ATOMIC_SEQ_CST), sock_polls = __atomic_load_n(&sa_sock_polls, __ATOMIC_SEQ_CST);
    CHECK(sleeps == 0 && sock_polls <= 2 * 3, "slow native: %u sleeps, %u socket polls for 3 exchanges", sleeps, sock_polls);
    printf("measured: 3 exchanges at 40 ms: %u sleeps, %u socket polls\n", sleeps, sock_polls);

    /* 13. measured: three pending polls. Each 200 ms wait is one sleep on the wake pipe (twenty 10 ms ticks before),
     * still at most 5 Hz */
    native_reset(N_SERVE, 3, 7000); decoder_action("spotify64", "copy", bmp42); measure_reset();
    spotify_art_job j13 = job(28, 64); spotify_art_submit(&j13);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && native.polls == 3, "pending x3: decoded");
    spotify_art_free(r.pixels);
    unsigned wake_polls = __atomic_load_n(&sa_wake_polls, __ATOMIC_SEQ_CST);
    sleeps = __atomic_load_n(&sa_sleeps, __ATOMIC_SEQ_CST);
    CHECK(sleeps == 0 && wake_polls >= 3 && wake_polls <= 6, "pending x3: %u sleeps, %u waits", sleeps, wake_polls);
    printf("measured: 3 pending waits of 200 ms: %u sleeps, %u wake-pipe polls\n", sleeps, wake_polls);
    CHECK(native.poll_at[1] - native.poll_at[0] >= 195 && native.poll_at[2] - native.poll_at[1] >= 195, "pending still polled at most 5 Hz");

    /* 14. a cancel ends a pending wait at once: the transfer is cancelled well inside the 200 ms wait, nothing published */
    native_reset(N_PENDING_FOREVER, 0, 7000); measure_reset();
    spotify_art_job j14 = job(29, 64); spotify_art_submit(&j14);
    for(int i = 0; i < 300 && native_count(&native.polls) < 1; i++) usleep(2000);
    usleep(20000);
    uint64_t t14 = mono(); spotify_art_cancel();
    for(int i = 0; i < 500 && native_count(&native.cancels) < 1; i++) usleep(1000);
    uint64_t woke = mono() - t14;
    CHECK(native.cancels == 1 && native.cancel_id == 5 && native.polls == 1 && woke < 100, "cancel mid-wait: art_cancel after %llu ms, no further poll", (unsigned long long)woke);
    usleep(50000); CHECK(!spotify_art_take(&r), "a cancelled pending job publishes nothing");
    /* the same for a newer submit: the old transfer is cancelled at once and the new job runs. As in case 3, the native
     * stays pending until the supersede-cancel is seen and only then serves the new job: flipping to N_SERVE while job
     * 30 is still wanted would let its mid-wait poll be handed real data instead of being cancelled. The cancel is woken
     * by the submit's poke, not by the mode, so moving the flip after the measurement leaves woke unchanged. */
    native_reset(N_PENDING_FOREVER, 0, 7000); decoder_action("spotify64", "copy", bmp42);
    spotify_art_job j14b = job(30, 64); spotify_art_submit(&j14b);
    for(int i = 0; i < 300 && native_count(&native.polls) < 1; i++) usleep(2000);
    usleep(20000);
    uint64_t t14b = mono(); spotify_art_job j14c = job(31, 64); spotify_art_submit(&j14c);
    for(int i = 0; i < 500 && native_count(&native.cancels) < 1; i++) usleep(1000);
    woke = mono() - t14b;
    pthread_mutex_lock(&native.mu); native.mode = N_SERVE; pthread_mutex_unlock(&native.mu);   /* now serve j14c */
    CHECK(native.cancels == 1 && woke < 100, "superseded mid-wait: art_cancel after %llu ms", (unsigned long long)woke);
    CHECK(wait_result(&r, 3000) && r.serial == 31 && r.status == SPOTIFY_ART_DONE, "and the newer job wins");
    spotify_art_free(r.pixels);

    /* 15. measured heap: the fetched bytes are freed before the decode and the BMP is read into the result alone, so a
     * job never holds more than its largest single buffer (before: bytes + whole file + pixels, ~780 KiB for 360 px) */
    pthread_mutex_lock(&sa_heap_mu); size_t live0 = sa_live; pthread_mutex_unlock(&sa_heap_mu);
    native_reset(N_SERVE, 0, 98304); decoder_action("spotify360", "copy", bmp360); measure_reset();
    spotify_art_job j15 = job(32, 360); spotify_art_submit(&j15);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.side == 360 && r.pixels && pixels_exact(r.pixels, 360), "360 from a 96 KiB fetch: exact");
    spotify_art_free(r.pixels);
    pthread_mutex_lock(&sa_heap_mu); size_t peak = sa_peak - live0, live = sa_live - live0; pthread_mutex_unlock(&sa_heap_mu);
    CHECK(peak == (size_t)360 * 360 * 3 && live == 0, "360: peak %zu bytes (one 360x360x3 buffer), %zu left", peak, live);
    printf("measured: 360 px job from 96 KiB: peak worker heap %zu bytes\n", peak);
    native_reset(N_SERVE, 0, 7000); decoder_action("spotify64", "copy", bmp42); measure_reset();
    spotify_art_job j15b = job(33, 64); spotify_art_submit(&j15b);
    CHECK(wait_result(&r, 5000) && r.status == SPOTIFY_ART_DONE && r.pixels && pixels_exact(r.pixels, 42), "42 again: exact");
    spotify_art_free(r.pixels);
    pthread_mutex_lock(&sa_heap_mu); peak = sa_peak - live0; live = sa_live - live0; pthread_mutex_unlock(&sa_heap_mu);
    CHECK(peak == 7000 && live == 0, "42: peak %zu bytes (the 7000 fetched; the 5376-byte padded read comes after they are freed)", peak);

    /* 16. shutdown, the process's last word before it exits. When it returns, a decode's stage and child are gone. */
    CHECK(spotify_art_shutdown(1500), "idle: nothing to wait for"); sa_closing = false;
    native_reset(N_SERVE, 0, 98304); decoder_action("spotify360", "sleep", bmp360);
    spotify_art_job j16 = job(40, 360); spotify_art_submit(&j16);
    for(int i = 0; i < 3000 && !g_spotify_pid; i++) usleep(1000);
    CHECK(g_spotify_pid && stage_dirs() == stages0 + 1, "decoding, with a stage");
    /* signals (a TERM on top of Back) end no wait early */
    struct sigaction ring = { .sa_handler = on_alarm }, was; sigaction(SIGALRM, &ring, &was);
    struct itimerval every = { { 0, 2000 }, { 0, 2000 } }, off = { { 0, 0 }, { 0, 0 } }; setitimer(ITIMER_REAL, &every, NULL);
    uint64_t t16 = mono(); bool clean = spotify_art_shutdown(1500); uint64_t took16 = mono() - t16;
    int left = stage_dirs() - stages0, children = registered();
    setitimer(ITIMER_REAL, &off, NULL); sigaction(SIGALRM, &was, NULL);
    CHECK(clean && !left && !children && took16 < 1000, "shutdown mid-decode: clean %d, %d stages and %d children left after %llu ms", clean, left, children, (unsigned long long)took16);
    CHECK(!spotify_art_submit(&j16) && !sa_wanted.serial, "after shutdown no job starts");
    for(int i = 0; i < 1000 && stage_dirs() != stages0; i++) usleep(1000);
    sa_closing = false;
    /* a decode that was cancelled just before (the screen hid first, as on exit) is waited for too, asleep */
    decoder_action("spotify360", "sleep", bmp360); spotify_art_job j17 = job(41, 360); spotify_art_submit(&j17);
    for(int i = 0; i < 3000 && !g_spotify_pid; i++) usleep(1000);
    measure_reset(); spotify_art_cancel(); clean = spotify_art_shutdown(1500);
    CHECK(clean && stage_dirs() == stages0 && !registered(), "cancelled, then shutdown: clean");
    CHECK(!sa_sleeps && sa_sock_polls + sa_wake_polls <= 1, "one sleep, no ticking (%u sleeps, %u polls)", sa_sleeps, sa_sock_polls + sa_wake_polls);
    for(int i = 0; i < 1000 && stage_dirs() != stages0; i++) usleep(1000);
    sa_closing = false;
    /* a transfer has no stage: not waited for, and what it fetched is never staged */
    native_reset(N_SERVE, 0, 7000); native.delay_ms = 400; decoder_action("spotify64", "copy", bmp42);
    spotify_art_job j18 = job(42, 64); spotify_art_submit(&j18); usleep(50000);
    uint64_t t18 = mono(); CHECK(spotify_art_shutdown(1500) && mono() - t18 < 100, "shutdown mid-transfer: at once");
    uint8_t *late = counted_malloc(4), *none = NULL;
    CHECK(sa_decode(&j18, late, 4, &none) == SPOTIFY_ART_STALE && !none && stage_dirs() == stages0, "an unwanted fetch is not staged");
    usleep(500000); native.delay_ms = 0; sa_closing = false;
    /* bounded: a worker that cannot finish (the decode lock is held) costs the given time, and still cleans up after */
    native_reset(N_SERVE, 0, 7000); ui_decode_lock();
    spotify_art_job j19 = job(43, 64); spotify_art_submit(&j19);
    /* past its last check for a cancel: a stage alone is not enough, a cancel before that check cleans up at once */
    bool stuck = false;
    for(int i = 0; i < 3000 && !stuck; i++) { usleep(1000); pthread_mutex_lock(&sa_mu); stuck = sa_decoding; pthread_mutex_unlock(&sa_mu); }
    CHECK(stuck && stage_dirs() == stages0 + 1, "staged, waiting for the decode lock");
    uint64_t t19 = mono(); clean = spotify_art_shutdown(200); uint64_t took19 = mono() - t19;
    CHECK(!clean && took19 >= 195 && took19 < 600, "stuck worker: refused after %llu ms", (unsigned long long)took19);
    ui_decode_unlock(); CHECK(spotify_art_shutdown(1500) && stage_dirs() == stages0, "a second shutdown sees it finish");

    CHECK(stage_dirs() == stages0 && registered() == 0, "no stage or child left");
    close(listener); unlink(sock);
    unlink(decoder); unlink(bmp42); unlink(bmp148); unlink(expect_in); rmdir(dir);
    printf("art worker checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
