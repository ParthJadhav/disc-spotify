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
        "pagination_unqualified", "clock_unavailable", "busy", "playback_failed" };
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
    CHECK(trouble_recovery_cause(false, true, true, 5000, false, "", true) == RECOVERY_WIFI, "no link: Wi-Fi first, whatever else");
    CHECK(trouble_recovery_cause(true, true, true, 5000, false, "", true) == RECOVERY_INTERNET, "link, no route: the internet");
    CHECK(trouble_recovery_cause(true, true, false, 5000, false, "", true) == RECOVERY_CLOCK, "route, 2020 clock: the clock");
    CHECK(trouble_recovery_cause(true, false, false, 0, false, "", true) == RECOVERY_CLOCK, "a legacy native, 2020 clock: the clock");
    CHECK(trouble_recovery_cause(true, true, false, 5000, true, "", true) == RECOVERY_SPOTIFY, "all fine here, backing off: Spotify");
    CHECK(trouble_recovery_cause(true, true, false, 0, true, "", true) == RECOVERY_SIGNING_IN, "an attempt running: signing in");
    CHECK(trouble_recovery_cause(true, false, false, 0, true, "", true) == RECOVERY_SIGNING_IN, "a legacy native: signing in");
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

/* v8.8 diagnostics: native's reasons on the recovery screen (the UI's Wi-Fi and clock checks stay first), escalation on
 * attempts as well as time, Spotify's requested wait, the playback failures and the restore reasons, crash loops */
/* native's "clock" with this DISC's clock set, over a recovery's attempts (issue #70): stale once per clock change, so
 * the NTP step that woke native says connecting, but a certificate-time failure that repeats stays T-01 between attempts */
static recovery_cause clock_seen(trouble_clock_watch *w, int64_t skew, uint32_t attempts, uint32_t retry, bool clock_set, const char *reason) {
    bool stale = trouble_clock_stale(w, skew, true, attempts, retry, clock_set, reason);
    return trouble_recovery_cause(true, true, false, retry, clock_set, reason, stale);
}
static void clock_staleness(void) {
    int64_t boot = 1583020800000 - 9000, set = 1790000000000 - 30000;   /* wall minus monotonic: 2020, then after NTP */
    /* the first attempt deferred on the 2020 clock; NTP steps it and native wakes at once: connecting */
    trouble_clock_watch w = {0};
    CHECK(clock_seen(&w, boot, 1, 2000, false, "clock") == RECOVERY_CLOCK, "2020 clock, backing off: T-01");
    CHECK(clock_seen(&w, boot + 400, 1, 0, false, "clock") == RECOVERY_CLOCK, "2020 clock, attempt running: still T-01");
    CHECK(clock_seen(&w, set, 1, 0, true, "clock") == RECOVERY_SIGNING_IN, "NTP set the clock, attempt running: connecting");
    CHECK(clock_seen(&w, set + 500, 1, 0, true, "clock") == RECOVERY_SIGNING_IN, "the same attempt, polled again: still connecting");
    CHECK(clock_seen(&w, set + 900, 2, 1000, true, "dns") == RECOVERY_SPOTIFY, "that attempt failed on DNS: N-01");
    CHECK(clock_seen(&w, set + 1900, 2, 0, true, "dns") == RECOVERY_SPOTIFY, "and keeps N-01 while the next runs");
    /* a persistent certificate-time failure with the clock set: the first attempt may look stale, then T-01 stays */
    w = (trouble_clock_watch){0};
    CHECK(clock_seen(&w, set, 1, 2000, true, "clock") == RECOVERY_CLOCK, "clock set, clock failure, backing off: T-01");
    CHECK(clock_seen(&w, set + 2000, 1, 0, true, "clock") == RECOVERY_SIGNING_IN, "attempt 2 running: once, it may be stale");
    CHECK(clock_seen(&w, set + 2300, 2, 2000, true, "clock") == RECOVERY_CLOCK, "attempt 2 failed on the clock: T-01");
    CHECK(clock_seen(&w, set + 4300, 2, 0, true, "clock") == RECOVERY_CLOCK, "attempt 3 running: T-01 stays (no flash of connecting)");
    CHECK(clock_seen(&w, set + 4600, 3, 4000, true, "clock") == RECOVERY_CLOCK && clock_seen(&w, set + 8600, 3, 0, true, "clock") == RECOVERY_CLOCK,
          "attempt 3 failed, attempt 4 running: T-01 throughout");
    CHECK(clock_seen(&w, set + 9000, 4, 8000, true, "dns") == RECOVERY_SPOTIFY && clock_seen(&w, set + 17000, 5, 8000, true, "clock") == RECOVERY_CLOCK
          && clock_seen(&w, set + 25000, 5, 0, true, "clock") == RECOVERY_CLOCK, "a DNS failure between them does not make the clock stale again");
    CHECK(!trouble_clock_stale(&w, set + 25000, true, 5, 0, true, "clock") && w.persistent, "persistent, as the watch says");
    /* NTP corrects a clock set wrong (a step > 30 s): the next attempt may be stale again, once */
    int64_t fixed = set - 86400000;
    CHECK(clock_seen(&w, fixed, 5, 0, true, "clock") == RECOVERY_SIGNING_IN, "the clock stepped: connecting again");
    CHECK(clock_seen(&w, fixed + 400, 6, 1000, true, "clock") == RECOVERY_CLOCK && clock_seen(&w, fixed + 1400, 6, 0, true, "clock") == RECOVERY_CLOCK,
          "and failed on the clock again: T-01 stays");
    CHECK(clock_seen(&w, fixed + 1400 + TROUBLE_CLOCK_STEP_MS, 6, 0, true, "clock") == RECOVERY_CLOCK, "a drift of exactly 30 s is no step");
    /* native's count starting again (a new recovery behind the UI's back) forgets the repeat */
    CHECK(clock_seen(&w, fixed + 32000, 0, 0, true, "clock") == RECOVERY_SIGNING_IN, "count restarted: the stale rule once more");
    /* a native that does not count (0): never repeated, as before */
    w = (trouble_clock_watch){0};
    for(int i = 0; i < 3; i++) {
        CHECK(clock_seen(&w, set, 0, 2000, true, "clock") == RECOVERY_CLOCK && clock_seen(&w, set, 0, 0, true, "clock") == RECOVERY_SIGNING_IN, "no count: as before (%d)", i);
    }
    /* not reported, no clock reason, 2020 clock: the watch never says stale */
    w = (trouble_clock_watch){0};
    CHECK(!trouble_clock_stale(&w, set, false, 1, 0, true, "clock") && !trouble_clock_stale(&w, set, true, 1, 0, true, "dns")
          && !trouble_clock_stale(&w, set, true, 1, 0, true, NULL) && !trouble_clock_stale(&w, boot, true, 1, 0, false, "clock")
          && !trouble_clock_stale(&w, set, true, 1, 3000, true, "clock") && !w.used, "stale only for a running attempt on a set clock");
}
static void diagnostics(void) {
    static const struct { const char *reason; recovery_cause cause; const char *ref; } map[] = {
        { "clock", RECOVERY_CLOCK, "T-01" }, { "dns", RECOVERY_SPOTIFY, "N-01" }, { "unreachable", RECOVERY_SPOTIFY, "N-01" },
        { "rate_limited", RECOVERY_RATE_LIMITED, "N-02" }, { "server_error", RECOVERY_SPOTIFY_TROUBLE, "N-03" },
        { "session_lost", RECOVERY_SESSION_LOST, "N-04" }, { "no_network", RECOVERY_INTERNET, "W-02" } };
    for(unsigned i = 0; i < sizeof map / sizeof *map; i++) {
        recovery_cause c = trouble_recovery_cause(true, true, false, 4000, true, map[i].reason, true);
        CHECK(c == map[i].cause && !strcmp(trouble_recovery_ref(c), map[i].ref), "reason %s -> %s (%s)", map[i].reason, map[i].ref, trouble_recovery_ref(c) ? trouble_recovery_ref(c) : "-");
        /* while an attempt runs (retry_in_ms 0) the cause stays: no flash of "Connecting to Spotify" between attempts */
        if(strcmp(map[i].reason, "clock"))
            CHECK(trouble_recovery_cause(true, true, false, 0, true, map[i].reason, true) == map[i].cause, "reason %s: kept while an attempt runs", map[i].reason);
        /* the UI's own checks stay the fallback: no Wi-Fi link is W-01, a 2020 clock is T-01, whatever native says */
        CHECK(trouble_recovery_cause(false, true, false, 4000, true, map[i].reason, true) == RECOVERY_WIFI, "reason %s without a Wi-Fi link: W-01", map[i].reason);
        if(strcmp(map[i].reason, "no_network"))
            CHECK(trouble_recovery_cause(true, true, false, 4000, false, map[i].reason, true) == RECOVERY_CLOCK, "reason %s with a 2020 clock: T-01", map[i].reason);
    }
    CHECK(trouble_recovery_cause(true, true, true, 4000, true, "dns", true) == RECOVERY_INTERNET, "no route beats a DNS failure");
    /* a stale "clock": the DISC's own clock is set and native is attempting now, so it is connecting, not setting the clock */
    CHECK(trouble_recovery_cause(true, true, false, 0, true, "clock", true) == RECOVERY_SIGNING_IN, "stale clock, clock set, attempt running: connecting");
    CHECK(trouble_recovery_cause(true, true, false, 0, true, "clock", false) == RECOVERY_CLOCK, "clock reason that repeats, attempt running: still the clock");
    CHECK(trouble_recovery_cause(true, true, false, 0, false, "clock", true) == RECOVERY_CLOCK, "clock reason, 2020 clock, attempt running: still the clock");
    CHECK(trouble_recovery_cause(true, true, false, 2000, true, "clock", true) == RECOVERY_CLOCK, "clock reason while native backs off: still the clock");
    CHECK(trouble_recovery_cause(true, true, true, 0, true, "clock", true) == RECOVERY_INTERNET, "no route still beats a stale clock");
    CHECK(trouble_recovery_cause(false, true, false, 0, true, "clock", true) == RECOVERY_WIFI, "no Wi-Fi link still beats a stale clock");
    CHECK(trouble_recovery_cause(true, true, false, 0, true, "no_network", true) == RECOVERY_INTERNET, "no_network is current, never stale");
    CHECK(trouble_recovery_cause(true, false, false, 0, false, "", true) == RECOVERY_CLOCK, "a legacy native, 2020 clock: unchanged");
    CHECK(trouble_recovery_cause(true, true, false, 4000, true, "unknown", true) == RECOVERY_SPOTIFY && trouble_recovery_cause(true, true, false, 0, true, "unknown", true) == RECOVERY_SIGNING_IN,
          "unknown: as a native that does not say");
    CHECK(trouble_recovery_cause(true, true, false, 4000, true, NULL, true) == RECOVERY_SPOTIFY, "no reason at all: as before");
    clock_staleness();
    /* escalation: time or attempts, whichever comes first; a native that does not count attempts escalates on time */
    CHECK(!trouble_escalated(1000, 2, TROUBLE_RECOVERY_CODE_MS, TROUBLE_RECOVERY_CODE_ATTEMPTS) && trouble_escalated(1000, 3, TROUBLE_RECOVERY_CODE_MS, TROUBLE_RECOVERY_CODE_ATTEMPTS)
          && trouble_escalated(TROUBLE_RECOVERY_CODE_MS, 0, TROUBLE_RECOVERY_CODE_MS, TROUBLE_RECOVERY_CODE_ATTEMPTS), "code: after 15 s or 3 failed attempts");
    CHECK(!trouble_escalated(59999, 3, TROUBLE_CLOCK_WORDS_MS, TROUBLE_CLOCK_WORDS_ATTEMPTS) && trouble_escalated(2000, 4, TROUBLE_CLOCK_WORDS_MS, TROUBLE_CLOCK_WORDS_ATTEMPTS),
          "clock words: after 60 s or 4 attempts");
    CHECK(!trouble_escalated(5000, 0, 10000, 0), "no attempt threshold: time only");
    /* Spotify's requested wait (review 2): retry_after_ms is not a timer. First seen while an attempt runs (retry_in_ms 0,
     * native's fixture): nothing starts and nothing counts; during native's backoff it holds Try again, never past it */
    trouble_wait w = {0}; uint64_t now = 100000;
    trouble_wait_seen(&w, "rate_limited", 3, true, 30000, 0, now);
    CHECK(!w.active && trouble_wait_left(&w, 0, now) == 0 && trouble_wait_left(&w, 0, now + 1200) == 0, "first seen mid-attempt: no timer of the UI's (\"Trying again now...\")");
    trouble_wait_seen(&w, "rate_limited", 4, true, 30000, 8000, now + 10000);
    CHECK(w.active && w.until == now + 18000 && trouble_wait_left(&w, 8000, now + 10000) == 8000, "the next failure, an 8 s backoff: 8 s, capped by native's backoff");
    CHECK(trouble_wait_left(&w, 0, now + 18000) == 0, "the backoff over: an attempt now, nothing left");
    trouble_wait_seen(&w, "rate_limited", 4, true, 30000, 3000, now + 15000);
    CHECK(w.until == now + 18000, "the same limit seen again keeps its deadline");
    trouble_wait_seen(&w, "rate_limited", 5, true, 3000, 20000, now + 20000);
    CHECK(w.until == now + 23000 && trouble_wait_left(&w, 20000, now + 20000) == 20000, "a shorter floor than the backoff: Try again held 3 s, the countdown is native's");
    trouble_wait_seen(&w, "rate_limited", 6, true, 3000, 0, now + 40000);
    CHECK(w.until == now + 23000 && trouble_wait_left(&w, 0, now + 40000) == 0, "a new failure seen mid-attempt starts nothing");
    trouble_wait_seen(&w, "dns", 7, false, 0, 4000, now + 41000);
    CHECK(!w.active && trouble_wait_left(&w, 0, now + 41000) == 0, "another reason ends the wait");
    /* playback failures: P-04 the DISC's own audio, P-02 unavailable, P-01 the rest; their words */
    static const struct { const char *failure, *ref, *words, *pill; } play[] = {
        { "helper", "P-04", "DISC's audio stopped. Try again", "Audio failed" }, { "sink", "P-04", "DISC's audio stopped. Try again", "Audio failed" },
        { "unavailable", "P-02", "This track isn't available", "Unavailable" }, { "decoder", "P-01", "Couldn't play this track", "Couldn't play" },
        { "network", "P-01", "Couldn't load this track", "Couldn't play" }, { "unknown", "P-01", "Couldn't play this track", "Couldn't play" },
        { "", "P-01", "Couldn't play this track", "Couldn't play" } };
    for(unsigned i = 0; i < sizeof play / sizeof *play; i++)
        CHECK(!strcmp(trouble_playback_ref(play[i].failure), play[i].ref) && !strcmp(trouble_playback_words(play[i].failure), play[i].words)
              && !strcmp(trouble_playback_short(play[i].failure), play[i].pill), "failure \"%s\" -> %s, \"%s\"", play[i].failure, play[i].ref, trouble_playback_words(play[i].failure));
    CHECK(!strstr(trouble_playback_words("helper"), "Couldn't play this track"), "a helper failure never blames the track");
    CHECK(!strcmp(trouble_playback_title("helper"), "DISC's audio stopped") && !strcmp(trouble_playback_title("sink"), "DISC's audio stopped")
          && !strcmp(trouble_playback_title("unavailable"), "This track isn't available") && !strcmp(trouble_playback_title(""), "Couldn't play this track"),
          "without Try again on the glass: no \"Try again\" in the words");
    /* a track being restored: the short reason; no Wi-Fi link first */
    static const struct { const char *reason, *words; } restore[] = {
        { "no_network", "Waiting for the internet..." }, { "clock", "Setting the clock..." }, { "dns", "Trying to reach Spotify..." },
        { "unreachable", "Trying to reach Spotify..." }, { "rate_limited", "Spotify asked to wait..." }, { "server_error", "Spotify is having trouble..." },
        { "session_lost", "Reconnecting..." }, { "unknown", "Reconnecting..." }, { "", "Reconnecting..." } };
    for(unsigned i = 0; i < sizeof restore / sizeof *restore; i++) {
        CHECK(!strcmp(trouble_reconnecting_words(restore[i].reason, true), restore[i].words), "restoring, %s: %s", restore[i].reason, trouble_reconnecting_words(restore[i].reason, true));
        CHECK(!strcmp(trouble_reconnecting_words(restore[i].reason, false), "Waiting for Wi-Fi..."), "restoring, %s, no Wi-Fi link: Wi-Fi first", restore[i].reason);
    }
    /* crash loops: two unexpected respawns within 2 min; a user restart is expected; an epoch is not a respawn */
    trouble_process p = {0}; uint64_t t = 1000000;
    trouble_process_seen(&p, 400000, t, 0);
    CHECK(p.known && p.start == (int64_t)(t - 400000) && !p.respawns && !trouble_crash_loop(&p, t), "the first uptime is the baseline");
    trouble_process_seen(&p, 400000 + 30000 + 800, t + 30000, 0);
    CHECK(!p.respawns, "an epoch (a new socket, the same process, a little jitter): no respawn");
    trouble_process_seen(&p, 2000, t + 60000, 0);
    CHECK(p.respawns == 1 && !trouble_crash_loop(&p, t + 60000), "one respawn: not yet a loop");
    trouble_process_seen(&p, 1500, t + 150000, 0);
    CHECK(p.respawns == 2 && trouble_crash_loop(&p, t + 150000), "a second respawn 90 s after the first: a crash loop");
    trouble_process_alive(&p, t + 150000 + 10000);
    CHECK(trouble_crash_loop(&p, t + 160000), "answering 11 s after its start does not end it (a looping process dies within seconds)");
    /* review 3: a healthy process 30 s on is no longer suspected; a brief miss then is an ordinary one, not S-17 */
    trouble_process_alive(&p, t + 150000 - 1500 + TROUBLE_CRASH_CLEAR_MS);
    CHECK(!trouble_crash_loop(&p, t + 150000 - 1500 + TROUBLE_CRASH_CLEAR_MS) && !p.respawns, "answering 30 s after its start: no longer a loop");
    /* and without any good exchange to clear it, the verdict ends with the window: only a recent respawn counts */
    { trouble_process v = {0}; trouble_process_seen(&v, 300000, t, 0); trouble_process_seen(&v, 1000, t + 10000, 0); trouble_process_seen(&v, 1000, t + 20000, 0);
      CHECK(trouble_crash_loop(&v, t + 20000) && trouble_crash_loop(&v, t + 19000 + TROUBLE_CRASH_WINDOW_MS), "two respawns 10 s apart: a loop while the newest is recent");
      CHECK(!trouble_crash_loop(&v, t + 19000 + TROUBLE_CRASH_WINDOW_MS + 1), "the newest respawn 2 min old: no longer a loop, even unanswered"); }
    trouble_process_seen(&p, 1000, t + 400000, 0); trouble_process_seen(&p, 1000, t + 400000 + TROUBLE_CRASH_WINDOW_MS + 5000, 0);
    CHECK(p.respawns == 2 && !trouble_crash_loop(&p, t + 400000 + TROUBLE_CRASH_WINDOW_MS + 5000), "two respawns more than 2 min apart: two crashes, not a loop");
    trouble_process q = {0};
    trouble_process_seen(&q, 300000, t, 0); trouble_process_seen(&q, 3000, t + 20000, 0);
    CHECK(q.respawns == 1, "a crash");
    trouble_process_seen(&q, 4000, t + 40000, t + 35000);
    CHECK(!q.respawns && !trouble_crash_loop(&q, t + 40000), "Restart SpotiDisc: the respawn it asked for is expected and starts the count again");
    trouble_process_seen(&q, 2000, t + 60000, t + 35000); trouble_process_seen(&q, 2000, t + 70000, t + 35000);
    CHECK(trouble_crash_loop(&q, t + 70000), "crashing again after the restart: a loop");
    { trouble_process e = {0}; trouble_process_seen(&e, 600000, t, 0); trouble_process_seen(&e, 1000, t + 500000, t - 100000);
      CHECK(e.respawns == 1, "a restart long before this respawn (past its 120 s) did not ask for it"); }
    trouble_process_seen(&q, UINT64_MAX, t + 80000, 0);
    CHECK(trouble_crash_loop(&q, t + 80000) && q.start == (int64_t)(t + 68000), "an absurd uptime: an earlier start, ignored, no overflow");
    /* the service screen: a crash loop is STUCK past the grace, with S-17, during boot too; a restart's own outcome first */
    trouble_link l = {0}; trouble_restart none = {0};
    trouble_link_failed(&l, "catalog_unavailable", t); l.crash_loop = true;
    CHECK(trouble_service_stage(&l, &none, t + 100, true, false) == TROUBLE_GRACE, "crash loop: a brief miss is still a miss");
    CHECK(trouble_service_stage(&l, &none, t + TROUBLE_GRACE_MS, true, false) == TROUBLE_STUCK && !strcmp(trouble_stage_ref(&l, &none, TROUBLE_STUCK), "S-17"),
          "crash loop: stuck at once past the grace, S-17");
    CHECK(trouble_service_stage(&l, &none, t + TROUBLE_GRACE_MS, true, true) == TROUBLE_STUCK, "crash loop during boot: stuck too");
    trouble_restart failed = {0}; failed.started = t + 1; failed.finished = t + 2; failed.outcome = RESTART_FAILED;
    CHECK(!strcmp(trouble_stage_ref(&l, &failed, TROUBLE_STUCK), "S-21"), "a failed restart's own code first");
    l.crash_loop = false;
    CHECK(trouble_service_stage(&l, &none, t + TROUBLE_GRACE_MS, true, false) == TROUBLE_CONNECTING, "no loop: connecting as before");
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
    diagnostics();
    restart_child();
    printf("trouble checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
