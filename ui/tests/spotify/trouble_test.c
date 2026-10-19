/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test of ui/spotify/trouble.c (docs/ERROR-UX.md): the layer classification of every cat_client code, the
 * escalation on a fake clock, the reference codes, and the real Restart SpotiDisc child against a fixture init script
 * (TROUBLE_RESTART_SCRIPT, set by the Makefile to a private stage directory): stop then start, a minimal environment,
 * no inherited descriptor, its own session, never waited for, never killed, at most one a minute.
 * No device, socket, network or account. usage: trouble_test STAGE_DIR */
#include "spotify/trouble.c"
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static int failures, checks;
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)
static const char *stage_dir;

static void classification(void) {
    static const struct { const char *error, *ref; } link[] = {
        { "catalog_unavailable", "S-10" }, { "wrong_or_unavailable_peer", "S-11" }, { "request_timeout", "S-12" },
        { "catalog_restarted", "S-13" }, { "invalid_response", "S-14" }, { "socket_failed", "S-15" }, { "request_failed", "S-15" },
        { "response_incomplete", "S-15" }, { "response_too_large", "S-15" }, { "invalid_socket_path", "S-16" },
        { "private_socket_required", "S-16" }, { "", "S-19" } };
    for(unsigned i = 0; i < sizeof link / sizeof *link; i++)
        CHECK(trouble_link_code(link[i].error) && !strcmp(trouble_service_ref(link[i].error), link[i].ref), "link code %s -> %s (%s)",
              link[i].error, link[i].ref, trouble_service_ref(link[i].error));
    /* client-side fences asked nothing of the service: not a link failure */
    static const char *const fences[] = { "stale_selection", "invalid_query", "not_recovering", "playback_identity_required",
        "library_identity_required", "recovery_identity_required", "authorization_identity_required", "invalid_command",
        "pagination_unqualified", "clock_unavailable", "service_protocol_unqualified", "busy", "playback_failed" };
    for(unsigned i = 0; i < sizeof fences / sizeof *fences; i++) CHECK(!trouble_link_code(fences[i]), "%s is not a link failure", fences[i]);
    CHECK(!strcmp(trouble_service_ref("some_future_code"), "S-19"), "an unknown code is S-19");
}

static trouble_restart idle_restart;
static trouble_stage at(const trouble_link *t, uint64_t now, bool ever_valid, bool booting) { return trouble_service_stage(t, &idle_restart, now, ever_valid, booting); }
static void escalation(void) {
    trouble_link t = {0}; uint64_t t0 = 50000;
    CHECK(at(&t, t0, true, false) == TROUBLE_NONE, "a fine link: no stage");
    trouble_link_failed(&t, "catalog_unavailable", t0);
    CHECK(t.since == t0 && t.failures == 1, "the first failure starts the clock");
    CHECK(at(&t, t0, true, false) == TROUBLE_GRACE && at(&t, t0 + TROUBLE_GRACE_MS - 1, true, false) == TROUBLE_GRACE, "0-2 s: grace");
    CHECK(at(&t, t0 + TROUBLE_GRACE_MS, true, false) == TROUBLE_CONNECTING && at(&t, t0 + TROUBLE_CONNECT_MS - 1, true, false) == TROUBLE_CONNECTING, "2-12 s: connecting");
    trouble_link_failed(&t, "request_timeout", t0 + 6000);
    CHECK(t.since == t0 && t.failures == 2 && !strcmp(t.error, "request_timeout"), "later failures keep the start, update the cause");
    CHECK(at(&t, t0 + TROUBLE_CONNECT_MS, true, false) == TROUBLE_FAILED && at(&t, t0 + TROUBLE_STUCK_MS - 1, true, false) == TROUBLE_FAILED, "12 s to 3 min: failed");
    CHECK(at(&t, t0 + TROUBLE_STUCK_MS, true, false) == TROUBLE_STUCK, "3 min: stuck");
    CHECK(!strcmp(trouble_stage_ref(&t, &idle_restart, TROUBLE_FAILED), "S-12"), "failed shows the latest cause");
    /* never answered since this UI started: nothing to hold, so no grace */
    CHECK(at(&t, t0, false, false) == TROUBLE_CONNECTING, "no last screen: connecting at once");
    /* boot: the service may simply not be up yet; nothing is a failure until uptime passes TROUBLE_BOOT_S */
    CHECK(at(&t, t0 + 60000, true, true) == TROUBLE_CONNECTING && at(&t, t0 + TROUBLE_STUCK_MS, true, true) == TROUBLE_STUCK, "boot: connecting, but never past stuck");
    trouble_link_ok(&t);
    CHECK(!t.since && at(&t, t0 + 999999, true, false) == TROUBLE_NONE, "a good exchange clears it all");
    /* unreadable replies: two are a miss, three in a row a mismatch said at once; anything else in between resets */
    trouble_link_failed(&t, "invalid_response", t0); trouble_link_failed(&t, "invalid_response", t0 + 100);
    CHECK(at(&t, t0 + 200, true, false) == TROUBLE_GRACE && !trouble_link_definite(&t), "two unreadable replies: still a miss");
    trouble_link_failed(&t, "request_timeout", t0 + 300); trouble_link_failed(&t, "invalid_response", t0 + 400); trouble_link_failed(&t, "invalid_response", t0 + 500);
    CHECK(t.protocol_failures == 2 && at(&t, t0 + 600, true, false) == TROUBLE_GRACE, "a different failure resets the run");
    trouble_link_failed(&t, "invalid_response", t0 + 600);
    CHECK(trouble_link_definite(&t) && at(&t, t0 + 700, true, false) == TROUBLE_FAILED && !strcmp(trouble_stage_ref(&t, &idle_restart, TROUBLE_FAILED), "S-14"),
          "three unreadable replies: failed at once, S-14");
    trouble_link_ok(&t);
    /* this DISC's socket setup: waiting cannot fix it, but only once it outlasts boot and the connecting stage (review 3b:
     * on a first boot after a flash S99 creates /usr/data/disc-spotify while the UI already looks, ENOENT = S-16) */
    trouble_link_failed(&t, "private_socket_required", t0);
    CHECK(at(&t, t0, true, false) == TROUBLE_GRACE && at(&t, t0 + TROUBLE_GRACE_MS, true, false) == TROUBLE_CONNECTING, "setup: a brief one is a miss");
    CHECK(at(&t, t0 + 60000, true, true) == TROUBLE_CONNECTING, "setup during boot: connecting, never S-16 yet");
    CHECK(at(&t, t0 + TROUBLE_CONNECT_MS, true, false) == TROUBLE_STUCK && !strcmp(trouble_stage_ref(&t, &idle_restart, TROUBLE_STUCK), "S-16"),
          "setup past 12 s, not booting: stuck, S-16");
    trouble_link_ok(&t);
    trouble_link_failed(&t, "catalog_restarted", t0);
    CHECK(t.restarted, "a new socket is remembered as a restart");
    trouble_link_ok(&t);
    /* a restart during the failure: running, finished OK (connecting for 20 s, then stuck), failed, overdue */
    trouble_restart r = {0};
    trouble_link_failed(&t, "request_timeout", t0);
    r.pid = 999; r.started = t0 + 20000;
    CHECK(trouble_service_stage(&t, &r, t0 + 30000, true, false) == TROUBLE_RESTARTING, "restart running: restarting");
    CHECK(trouble_service_stage(&t, &r, r.started + RESTART_OVERDUE_MS, true, false) == TROUBLE_STUCK
          && !strcmp(trouble_stage_ref(&t, &r, TROUBLE_STUCK), "S-20"), "restart overdue: stuck, S-20");
    /* review 2: a restart that ends OK after the 3 min mark still gets its 20 s to bring the service back */
    { trouble_restart late = {0}; late.started = t0 + 170000; late.finished = t0 + 185000; late.outcome = RESTART_OK;
      CHECK(trouble_service_stage(&t, &late, t0 + 186000, true, false) == TROUBLE_CONNECTING
            && trouble_service_stage(&t, &late, late.finished + TROUBLE_AFTER_RESTART_MS - 1, true, false) == TROUBLE_CONNECTING,
            "restart OK at 185 s: connecting, not straight back to stuck");
      CHECK(trouble_service_stage(&t, &late, late.finished + TROUBLE_AFTER_RESTART_MS, true, false) == TROUBLE_STUCK, "and stuck 20 s after it, if still nothing"); }
    r.pid = 0; r.finished = t0 + 40000; r.outcome = RESTART_OK;
    CHECK(trouble_service_stage(&t, &r, t0 + 45000, true, false) == TROUBLE_CONNECTING, "restart done: the new service is starting");
    CHECK(trouble_service_stage(&t, &r, r.finished + TROUBLE_AFTER_RESTART_MS, true, false) == TROUBLE_STUCK
          && !strcmp(trouble_stage_ref(&t, &r, TROUBLE_STUCK), "S-12"), "restart done, still no service 20 s on: stuck with the link's code");
    r.outcome = RESTART_FAILED;
    CHECK(trouble_service_stage(&t, &r, t0 + 41000, true, false) == TROUBLE_STUCK && !strcmp(trouble_stage_ref(&t, &r, TROUBLE_STUCK), "S-21"), "restart failed: S-21");
    r.outcome = RESTART_SPAWN_FAILED;
    CHECK(!strcmp(trouble_stage_ref(&t, &r, TROUBLE_STUCK), "S-22"), "restart could not start: S-22");
    /* a restart from before this failure says nothing about it */
    trouble_link_ok(&t); trouble_link_failed(&t, "request_timeout", t0 + 50000); r.outcome = RESTART_FAILED;
    CHECK(trouble_service_stage(&t, &r, t0 + 50500, true, false) == TROUBLE_GRACE, "an older restart is not this failure's");
}

static void recovery_and_account(void) {
    CHECK(!trouble_clock_set(1583020800) && trouble_clock_set(1790000000) && trouble_clock_set(TROUBLE_CLOCK_FLOOR), "2020 (no RTC) is unset; 2026 is set");
    CHECK(trouble_recovery_cause(false, true, true, 5000, false) == RECOVERY_WIFI, "no link: Wi-Fi first, whatever else");
    CHECK(trouble_recovery_cause(true, true, true, 5000, false) == RECOVERY_INTERNET, "link, no route: the internet");
    CHECK(trouble_recovery_cause(true, true, false, 5000, false) == RECOVERY_CLOCK, "route, 2020 clock: the clock");
    CHECK(trouble_recovery_cause(true, false, false, 0, false) == RECOVERY_CLOCK, "a legacy native, 2020 clock: the clock");
    CHECK(trouble_recovery_cause(true, true, false, 5000, true) == RECOVERY_SPOTIFY, "all fine here, backing off: Spotify");
    CHECK(trouble_recovery_cause(true, true, false, 0, true) == RECOVERY_SIGNING_IN, "an attempt running: signing in");
    CHECK(trouble_recovery_cause(true, false, false, 0, true) == RECOVERY_SIGNING_IN, "a legacy native: signing in");
    CHECK(!strcmp(trouble_recovery_ref(RECOVERY_WIFI), "W-01") && !strcmp(trouble_recovery_ref(RECOVERY_INTERNET), "W-02")
          && !strcmp(trouble_recovery_ref(RECOVERY_CLOCK), "T-01") && !strcmp(trouble_recovery_ref(RECOVERY_SPOTIFY), "N-01")
          && !trouble_recovery_ref(RECOVERY_SIGNING_IN), "recovery codes");
    static const struct { const char *error, *phase, *auth, *ref; } acc[] = {
        { "credentials_refused", "signed_out", "error", "A-01" }, { "premium_required", "signed_out", "error", "A-02" },
        { "client_banned", "signed_out", "error", "A-03" }, { "authentication_failed", "signed_out", "idle", "A-04" },
        { "logout_failed", "signed_out", "idle", "A-05" }, { "vault_failed", "error", "error", "A-06" },
        { "vault_unconfirmed", "error", "error", "A-07" }, { "", "save_unconfirmed", "save_unconfirmed", "A-07" },
        { "", "error", "save_unconfirmed", "A-07" }, { "authorization_failed", "error", "error", "A-08" },
        { "operation_failed", "error", "error", "A-09" }, { "", "error", "idle", "A-09" } };
    for(unsigned i = 0; i < sizeof acc / sizeof *acc; i++) {
        const char *r = trouble_account_ref(acc[i].error, acc[i].phase, acc[i].auth);
        CHECK(r && !strcmp(r, acc[i].ref), "account %s/%s -> %s (%s)", acc[i].error, acc[i].phase, acc[i].ref, r ? r : "null");
    }
    CHECK(!trouble_account_ref("", "signed_out", "idle") && !trouble_account_ref(NULL, NULL, NULL), "plain signed out: no code");
}

/* ---- the real child against a fixture init script ---- */
static void put(const char *name, const char *text) {
    char path[512]; snprintf(path, sizeof path, "%s/%s", stage_dir, name);
    FILE *f = fopen(path, "w"); if(f) { fputs(text, f); fclose(f); }
}
static bool read_file(const char *name, char *out, size_t cap) {
    char path[512]; snprintf(path, sizeof path, "%s/%s", stage_dir, name);
    FILE *f = fopen(path, "r"); if(!f) { out[0] = 0; return false; }
    size_t n = fread(out, 1, cap - 1, f); out[n] = 0; fclose(f); return true;
}
static void forget(const char *name) { char path[512]; snprintf(path, sizeof path, "%s/%s", stage_dir, name); unlink(path); }
static uint64_t mono_ms(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (uint64_t)t.tv_sec * 1000u + (uint64_t)t.tv_nsec / 1000000u; }
/* poll like the screen's timer does, never blocking; the fake clock only moves forward */
static bool wait_end(trouble_restart *r, uint64_t *now, unsigned limit_ms) {
    for(unsigned waited = 0; waited < limit_ms; waited += 20) {
        *now += 20; if(trouble_restart_poll(r, *now)) return true;
        usleep(20000);
    }
    return false;
}
static void restart_child(void) {
    static const char script[] =
        "#!/bin/sh\n"
        "dir=${0%/*}\n"
        "echo \"$1\" >> \"$dir/calls\"\n"
        "if [ \"$1\" = capabilities ]; then [ \"$(cat \"$dir/mode\")\" = caps ] && echo 'start stop restart'; exit 2; fi\n"
        "[ \"$1\" = start ] || [ \"$1\" = restart ] || exit 0\n"
        "pwd > \"$dir/cwd\"\n"
        "env > \"$dir/env\"\n"
        "for fd in 3 4 5 6 7 8 9; do if { true >&$fd; } 2>/dev/null; then echo \"open $fd\"; fi; done > \"$dir/fds\"\n"
        "mode=$(cat \"$dir/mode\")\n"
        "case \"$mode\" in fail) exit 3;; slow) sleep 1; exit 0;; esac\n"
        "exit 0\n";
    put("S99-fixture", script);
    char path[512]; snprintf(path, sizeof path, "%s/S99-fixture", stage_dir); chmod(path, 0700);
    CHECK(!strcmp(TROUBLE_RESTART_SCRIPT, path), "the fixture is the compiled-in script (%s)", TROUBLE_RESTART_SCRIPT);
    /* the UI holds descriptors (framebuffer, input, sockets): none may reach the service it starts */
    /* (fds 3..9: the shell itself parks saved descriptors at 10 and up while it redirects) */
    int pipes[2]; CHECK(!pipe(pipes), "pipe"); int extra = dup(pipes[0]), more = open("/dev/null", O_RDONLY);
    CHECK(pipes[0] >= 3 && more <= 9, "the UI's stand-in descriptors sit in 3..9 (%d..%d)", pipes[0], more);
    setenv("TROUBLE_UI_SECRET", "ui-only", 1);
    signal(SIGPIPE, SIG_IGN);
    trouble_restart r = {0}; uint64_t now = 1000000;

    put("mode", "ok"); forget("calls"); forget("env"); forget("fds");
    uint64_t t = mono_ms();
    CHECK(trouble_restart_ready(&r, now) && trouble_restart_begin(&r, now) == 0 && r.pid > 0 && trouble_restart_running(&r), "a restart starts one child");
    CHECK(mono_ms() - t < 500, "starting it does not wait for it (%llu ms)", (unsigned long long)(mono_ms() - t));
    CHECK(trouble_restart_begin(&r, now) == -1, "one at a time");
    CHECK(wait_end(&r, &now, 5000) && r.outcome == RESTART_OK && !r.pid && r.finished, "it ends, reaped without blocking: OK");
    char text[4096];
    read_file("calls", text, sizeof text);
    CHECK(!strcmp(text, "capabilities\nstop\nstart\n"), "today's script: asked for its capabilities, then stop, then start (%s)", text);
    read_file("cwd", text, sizeof text); CHECK(!strcmp(text, "/\n"), "the child runs in / (%s)", text);
    read_file("env", text, sizeof text);
    CHECK(strstr(text, "PATH=/usr/sbin:/usr/bin:/sbin:/bin") && strstr(text, "DISC_SPOTIFY_START=ui") && !strstr(text, "TROUBLE_UI_SECRET") && !strstr(text, "HOME="), "a minimal environment, nothing of the UI's");
    read_file("fds", text, sizeof text); CHECK(text[0] == 0, "no descriptor of the UI is inherited (%s)", text);
    CHECK(!trouble_restart_ready(&r, now) && !trouble_restart_ready(&r, r.started + RESTART_MIN_GAP_MS - 1) && trouble_restart_ready(&r, r.started + RESTART_MIN_GAP_MS),
          "at most one a minute");
    CHECK(trouble_restart_begin(&r, r.started + 1000) == -1, "a second restart within the minute is refused");

    /* a script that lists the atomic restart verb gets that instead (the seam for the planned S99 `restart`) */
    now = r.started + RESTART_MIN_GAP_MS; put("mode", "caps"); forget("calls");
    CHECK(trouble_restart_begin(&r, now) == 0 && wait_end(&r, &now, 5000) && r.outcome == RESTART_OK, "caps: the restart ends OK");
    read_file("calls", text, sizeof text); CHECK(!strcmp(text, "capabilities\nrestart\n"), "caps: `restart`, never stop then start (%s)", text);
    /* the script fails: the outcome says so */
    now = r.started + RESTART_MIN_GAP_MS; put("mode", "fail");
    CHECK(trouble_restart_begin(&r, now) == 0 && wait_end(&r, &now, 5000) && r.outcome == RESTART_FAILED && WIFEXITED(r.status) && WEXITSTATUS(r.status) == 3,
          "a failing start: RESTART_FAILED, its exit status kept");

    /* slow: its own session; past the overdue mark it is reported, not killed, and still reaped */
    now = r.started + RESTART_MIN_GAP_MS; put("mode", "slow");
    CHECK(trouble_restart_begin(&r, now) == 0, "a slow restart starts");
    pid_t child = r.pid; usleep(150000);
    CHECK(getsid(child) == child, "the child leads its own session (%d / %d)", (int)getsid(child), (int)child);
    trouble_link link = {0}; trouble_link_failed(&link, "catalog_unavailable", now);
    uint64_t late = now + RESTART_OVERDUE_MS;
    CHECK(trouble_service_stage(&link, &r, late, true, false) == TROUBLE_STUCK && !strcmp(trouble_stage_ref(&link, &r, TROUBLE_STUCK), "S-20") && r.pid == child,
          "overdue: S-20, still running");
    CHECK(!kill(child, 0), "never killed");
    uint64_t fake = late; CHECK(wait_end(&r, &fake, 5000) && r.outcome == RESTART_OK, "the slow restart ends by itself and is reaped");

    /* no executable script (a development run without the init script): S-22, nothing started */
    chmod(path, 0600);
    now = r.started + RESTART_MIN_GAP_MS;
    CHECK(trouble_restart_begin(&r, now) == -1 && r.outcome == RESTART_SPAWN_FAILED && !r.pid, "no script: RESTART_SPAWN_FAILED, nothing running");
    trouble_link_ok(&link); trouble_link_failed(&link, "catalog_unavailable", now - 1);
    CHECK(trouble_service_stage(&link, &r, now, true, false) == TROUBLE_STUCK && !strcmp(trouble_stage_ref(&link, &r, TROUBLE_STUCK), "S-22"), "no script: stuck, S-22");
    chmod(path, 0700);
    close(pipes[0]); close(pipes[1]); close(extra); close(more);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    stage_dir = argc > 1 ? argv[1] : ".";
    classification();
    escalation();
    recovery_and_account();
    restart_child();
    printf("trouble checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
