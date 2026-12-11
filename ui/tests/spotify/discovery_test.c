/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The real ui/catalog_ipc.c against a threaded fake native on a real private Unix socket (adapted from the ui-detail
 * review probe), driven the UI's way: STATUS becomes INFO while unpinned, a 20 ms tick while busy, the real monotonic
 * clock for every deadline. Covers v8.8, v8.7, v8.6 and legacy v7 natives:
 *   - the byte-exact requests of each discovery and of the STATUS that follows it (no unknown key to an older native);
 *   - c->path intact after every INFO chain (the empty-socket-path bug: an overlapping snprintf of c->path onto itself,
 *     which the DISC's libc empties; make sanitize adds overlap_wrap.h, which aborts on it);
 *   - the optional detail INFO: refused, closed, unanswered; and each exchange's own 1.5 s deadline;
 *   - the 64-bit uptime bounds.
 * Host only: a 0700 temporary directory, nothing else. usage: discovery_test */
#include "catalog_ipc.c"
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <time.h>

#define INST "0123456789abcdef0123456789abcdef"
#define INFO_HEAD "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"pairing_url\":\"https://accounts.spotify.com/pair\",\"backend\":\"native\",\"instance_id\":\"" INST "\""
#define CAPS_V7 ",\"capabilities\":{\"page\":20,\"position\":1,\"lyrics\":1,\"seek\":1,\"search_categories\":1,\"recent\":1,\"filter\":1,\"recovery_retry\":1"
#define CAPS_87 CAPS_V7 ",\"auth_recovery\":1"
#define CAPS_88 CAPS_87 ",\"status_detail\":1,\"recovery_reason\":1,\"reconnecting_reason\":1,\"playback_failure\":1,\"process_uptime\":1"
#define REFUSED_INFO "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"unsupported_version\",\"info\":null}"
static const char *STATUS_REPLY = "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":true,\"authorization\":{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"ready\",\"busy\":false,\"generation\":7,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"failed\",\"generation\":0,\"pcm_samples\":0,\"position_ms\":0,\"duration_ms\":null,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":true,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false%s}}}";

typedef enum { N88, N87, N86, N7, DETAIL_ERR, DETAIL_CLOSE, DETAIL_HANG, V8_HANG, SLOW_88, HUGE_UPTIME, OVER_UPTIME } native_mode;
#define HANG_MS 1800   /* past the client's 1.5 s deadline, short enough that the next discovery is answered within its own */
#define SLOW_MS 1000   /* each INFO answered after this: the chain takes 3 s, each exchange well inside its 1.5 s */
static volatile native_mode mode;
/* path fits sun_path (104 macOS, 108 Linux): never truncated into another socket's path */
static char dir[64], path[sizeof ((struct sockaddr_un *)0)->sun_path]; static int listener;
static char seen[64][600];   /* whole request lines, as native() reads them */
static volatile int logged, unknown_key;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static int failures, checks;
#define CHECK(c, ...) do { checks++; if(!(c)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)
static uint64_t mono(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000; }
static void msleep(int ms) { struct timespec t = { ms / 1000, (ms % 1000) * 1000000L }; nanosleep(&t, NULL); }

/* one request per connection, as native: the request logged, the reply this mode gives */
static void *native(void *unused) {
    (void)unused;
    for(;;) {
        int p = accept(listener, NULL, NULL); if(p < 0) { if(errno == EBADF || errno == EINVAL) return NULL; continue; }
        char got[600]; size_t n = 0;
        while(n < sizeof got - 1) { ssize_t r = read(p, got + n, sizeof got - 1 - n); if(r <= 0) break; n += (size_t)r; if(memchr(got, '\n', n)) break; }
        got[n] = 0;
        pthread_mutex_lock(&mu); if(logged < 64) snprintf(seen[logged], sizeof seen[0], "%s", got); logged++; pthread_mutex_unlock(&mu);
        bool v8 = !strncmp(got, "{\"v\":8", 6), info = strstr(got, "\"command\":\"info\"") != NULL, detail = strstr(got, "\"detail\"") != NULL;
        native_mode m = mode;
        if((m == N87 || m == N86 || m == N7) && detail) unknown_key++;
        if((m == N86 || m == N7) && strstr(got, "auth_reason")) unknown_key++;
        char reply[2048];
        if(info) {
            if((m == N7 || m == N86) && v8) snprintf(reply, sizeof reply, REFUSED_INFO);
            else if(m == N7) snprintf(reply, sizeof reply, INFO_HEAD "}}");
            else if(!v8) snprintf(reply, sizeof reply, INFO_HEAD CAPS_V7 "}}}");
            else if(m == N87 || m == N86) snprintf(reply, sizeof reply, INFO_HEAD CAPS_87 "}}}");
            else if(m == V8_HANG && !detail) { msleep(HANG_MS); close(p); continue; }
            else if(!detail) snprintf(reply, sizeof reply, INFO_HEAD CAPS_88 "}}}");
            else if(m == DETAIL_ERR) snprintf(reply, sizeof reply, "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"invalid_parameters\",\"info\":null}");
            else if(m == DETAIL_CLOSE) { close(p); continue; }
            else if(m == DETAIL_HANG) { msleep(HANG_MS); close(p); continue; }
            else if(m == HUGE_UPTIME) snprintf(reply, sizeof reply, INFO_HEAD CAPS_88 "},\"uptime_ms\":18446744073709551615}}");
            else if(m == OVER_UPTIME) snprintf(reply, sizeof reply, INFO_HEAD CAPS_88 "},\"uptime_ms\":18446744073709551616}}");
            else snprintf(reply, sizeof reply, INFO_HEAD CAPS_88 "},\"uptime_ms\":4294967296123}}");
            if(m == SLOW_88) msleep(SLOW_MS);
        } else snprintf(reply, sizeof reply, STATUS_REPLY, m == N88 || m == SLOW_88 ? ",\"failure\":\"helper\"" : "");
        size_t len = strlen(reply); reply[len++] = '\n';
        if(write(p, reply, len) != (ssize_t)len) {}
        close(p);
    }
    return NULL;
}
/* the UI's way (commands.c begin/tick): STATUS becomes INFO while unpinned; a 20 ms tick while busy */
static int run(cat_client *c, cat_command command) {
    if(command == CAT_STATUS && !c->native_pinned) command = CAT_INFO;
    if(cat_begin(c, path, command, NULL, 0, 0, 0, mono())) return -1;
    int r = 0; uint64_t start = mono();
    while(!(r = cat_step(c, mono()))) { msleep(20); if(mono() - start > 10000) { printf("FAIL: runaway exchange\n"); exit(3); } }
    if(command == CAT_INFO) CHECK(!strcmp(c->path, path), "c->path intact after the INFO chain: \"%s\"", c->path);
    return r;
}
static void reset_log(void) { pthread_mutex_lock(&mu); logged = 0; unknown_key = 0; pthread_mutex_unlock(&mu); }
static bool sent(int i, const char *want) { return i < logged && i < 64 && !strcmp(seen[i], want); }
#define INFO7 "{\"v\":7,\"command\":\"info\"}\n"
#define INFO8 "{\"v\":8,\"command\":\"info\"}\n"
#define INFO_DETAIL "{\"v\":8,\"command\":\"info\",\"detail\":1}\n"

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    signal(SIGPIPE, SIG_IGN);
    snprintf(dir, sizeof dir, "/tmp/disc-discovery-XXXXXX"); if(!mkdtemp(dir)) return 2; chmod(dir, 0700);
    snprintf(path, sizeof path, "%s/catalog.sock", dir);
    listener = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un a = { 0 }; a.sun_family = AF_UNIX; snprintf(a.sun_path, sizeof a.sun_path, "%s", path);
    if(bind(listener, (struct sockaddr *)&a, sizeof a) || listen(listener, 16) || chmod(path, 0600)) { perror("bind"); return 2; }
    pthread_t thread; pthread_create(&thread, NULL, native, NULL);
    cat_client c; int r;

    /* v8.8: three INFOs, then the opted-in STATUS; stale bytes primed into the request buffer first */
    mode = N88; cat_init(&c); memset(c.request, 'X', sizeof c.request - 1); c.request[sizeof c.request - 1] = 0; reset_log();
    r = run(&c, CAT_STATUS);
    CHECK(r == 1 && c.native_pinned && c.has_uptime && c.uptime_ms == 4294967296123ull && c.status_detail_capable && c.auth_recovery_capable,
          "v8.8 discovery: r=%d pinned=%d uptime=%llu", r, c.native_pinned, (unsigned long long)c.uptime_ms);
    CHECK(logged == 3 && sent(0, INFO7) && sent(1, INFO8) && sent(2, INFO_DETAIL), "v8.8: the three exact INFO requests (%d)", logged);
    r = run(&c, CAT_STATUS);
    CHECK(r == 1 && !strcmp(c.state.playback.failure, "helper"), "v8.8: the opted-in STATUS parsed (r=%d %s)", r, c.error);
    CHECK(logged == 4 && sent(3, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1,\"detail\":1}\n"), "v8.8 STATUS bytes: %s", seen[3]);
    r = run(&c, CAT_INFO);   /* a shorter request after the longer STATUS: no stale tail */
    CHECK(r == 1 && logged == 7 && sent(4, INFO7) && sent(5, INFO8) && sent(6, INFO_DETAIL), "rediscovery after STATUS: clean requests (%s)", seen[4]);

    /* older natives never see a key they do not know, and pin as before */
    static const struct { native_mode mode; const char *name, *status; bool v8_refused; } old[] = {
        { N87, "v8.7", "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n", false },
        { N86, "v8.6", "{\"v\":8,\"command\":\"status\"}\n", true },
        { N7, "v7", "{\"v\":7,\"command\":\"status\"}\n", false } };
    for(unsigned i = 0; i < 3; i++) {
        mode = old[i].mode; cat_init(&c); reset_log();
        r = run(&c, CAT_STATUS);
        if(old[i].v8_refused) {   /* the refused v8 INFO fails this discovery; from then on it stays v7 */
            CHECK(r < 0 && c.info_v7_only && logged == 2 && sent(0, INFO7) && sent(1, INFO8), "%s: a refused v8 INFO fails one discovery", old[i].name);
            r = run(&c, CAT_STATUS);
        }
        CHECK(r == 1 && c.native_pinned && !c.status_detail_capable && !c.has_uptime, "%s: pinned (r=%d %s)", old[i].name, r, c.error);
        int before = logged; r = run(&c, CAT_STATUS);
        CHECK(r == 1 && sent(before, old[i].status), "%s STATUS bytes: %s", old[i].name, before < 64 ? seen[before] : "?");
        CHECK(!unknown_key, "%s: no unknown key sent (%d)", old[i].name, unknown_key);
    }

    /* the detail INFO is optional (review 1): refused, the plain v8 pin stands and detail stops at once */
    mode = DETAIL_ERR; cat_init(&c); reset_log();
    r = run(&c, CAT_STATUS);
    CHECK(r == 1 && c.native_pinned && c.ok && !c.error[0] && c.info_no_detail && !c.has_uptime && logged == 3, "refused detail INFO: pinned by v8, no detail from now on (r=%d %s)", r, c.error);
    r = run(&c, CAT_STATUS); CHECK(r == 1 && sent(3, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n"), "then STATUS without detail: %s", seen[3]);
    r = run(&c, CAT_INFO); CHECK(r == 1 && logged == 6 && sent(4, INFO7) && sent(5, INFO8), "and discovery stops at the plain v8 INFO (%d)", logged);
    /* closed without a reply: pinned each time; two misses in a row stop asking */
    mode = DETAIL_CLOSE; cat_init(&c); reset_log();
    r = run(&c, CAT_STATUS); CHECK(r == 1 && c.native_pinned && !c.info_no_detail && c.detail_misses == 1, "detail closed: pinned, one miss (r=%d %s)", r, c.error);
    r = run(&c, CAT_INFO); CHECK(r == 1 && c.native_pinned && c.info_no_detail && c.detail_misses == 2, "detail closed again: pinned, no detail from now on");
    r = run(&c, CAT_INFO); CHECK(r == 1 && logged == 8 && sent(6, INFO7) && sent(7, INFO8), "then two INFOs only (%d)", logged);
    /* never answered: its own 1.5 s deadline, then the pin stands */
    mode = DETAIL_HANG; cat_init(&c); reset_log(); uint64_t t0 = mono();
    r = run(&c, CAT_STATUS); uint64_t took = mono() - t0;
    CHECK(r == 1 && c.native_pinned && !c.has_uptime && c.detail_misses == 1 && took >= 1500 && took < 2600, "detail unanswered: timed out at 1.5 s, pinned (r=%d, %llu ms)", r, (unsigned long long)took);
    msleep(HANG_MS - 1400);
    /* a plain v8 INFO never answered: that discovery fails at its deadline, unpinned */
    mode = V8_HANG; cat_init(&c); reset_log(); t0 = mono();
    r = run(&c, CAT_STATUS); took = mono() - t0;
    CHECK(r < 0 && !c.native_pinned && !strcmp(c.error, "request_timeout") && took >= 1500 && took < 2600, "v8 INFO unanswered: request_timeout, unpinned (%s, %llu ms)", c.error, (unsigned long long)took);
    msleep(HANG_MS - 1400);
    /* each exchange has its own deadline: three INFOs at 1 s each make a 3 s discovery, not a timeout */
    mode = SLOW_88; cat_init(&c); reset_log(); t0 = mono();
    r = run(&c, CAT_STATUS); took = mono() - t0;
    CHECK(r == 1 && c.has_uptime && logged == 3 && took >= 3 * SLOW_MS, "slow native: each INFO in its own 1.5 s (r=%d %s, %llu ms)", r, c.error, (unsigned long long)took);

    /* 64-bit uptime bounds */
    mode = HUGE_UPTIME; cat_init(&c); r = run(&c, CAT_STATUS);
    CHECK(r == 1 && c.has_uptime && c.uptime_ms == UINT64_MAX, "uptime UINT64_MAX accepted: %llu", (unsigned long long)c.uptime_ms);
    mode = OVER_UPTIME; cat_init(&c); r = run(&c, CAT_STATUS);
    CHECK(r == 1 && c.native_pinned && !c.has_uptime && c.info_no_detail, "uptime 2^64 refused: pinned by v8, no detail (%s)", c.error);

    close(listener); unlink(path); rmdir(dir);
    printf("discovery checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures != 0;
}
