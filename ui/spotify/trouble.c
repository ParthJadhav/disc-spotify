/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Error layers, escalation and the "Restart SpotiDisc" child (trouble.h, docs/ERROR-UX.md). Pure C: the screen
 * (spotify_catalog.c) includes this file into its translation unit; ui/tests/spotify/trouble_test.c includes it alone. */
#include "trouble.h"
#include <errno.h>
#include <stdio.h>
#include <string.h>
#ifndef TROUBLE_FAKE_SPAWN
#include <fcntl.h>
#include <signal.h>
#include <pthread.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

/* ---------------- the local link (S) ---------------- */
/* the cat_client codes (catalog_ipc.c fail()) that mean the exchange with the player service broke. Client-side
 * fences ("stale_selection", "playback_identity_required", "invalid_query", "not_recovering"...) are not: nothing
 * was asked of the service, so they neither start nor clear a link failure. */
static const struct { const char *error, *ref; } link_codes[] = {
    { "catalog_unavailable", "S-10" },        /* no socket: the service is not running (or between its epochs) */
    { "wrong_or_unavailable_peer", "S-11" },  /* the connection was refused, or the peer is not the service's owner */
    { "request_timeout", "S-12" },            /* connected, no complete reply in 1.5 s: hung or overloaded */
    { "catalog_restarted", "S-13" },          /* a new socket: the service restarted (respawned within ~1 s) */
    { "invalid_response", "S-14" },           /* a reply this UI cannot read: a version mismatch or a bug */
    { "socket_failed", "S-15" }, { "request_failed", "S-15" }, { "response_incomplete", "S-15" }, { "response_too_large", "S-15" },
    { "invalid_socket_path", "S-16" }, { "private_socket_required", "S-16" },   /* this DISC's setup: not fixed by waiting */
    { "", "S-19" },                           /* a failure without a code */
};
static const char *link_ref(const char *error) {
    for(unsigned i = 0; i < sizeof link_codes / sizeof *link_codes; i++) if(!strcmp(error ? error : "", link_codes[i].error)) return link_codes[i].ref;
    return NULL;
}
bool trouble_link_code(const char *error) { return link_ref(error) != NULL; }
const char *trouble_service_ref(const char *error) { const char *r = link_ref(error); return r ? r : "S-19"; }
void trouble_link_failed(trouble_link *t, const char *error, uint64_t now) {
    if(!error) error = "";
    if(!t->since) { t->since = now ? now : 1; t->failures = 0; t->protocol_failures = 0; t->restarted = false; }
    t->failures++;
    t->protocol_failures = !strcmp(error, "invalid_response") ? t->protocol_failures + 1 : 0;
    if(!strcmp(error, "catalog_restarted")) t->restarted = true;
    snprintf(t->error, sizeof t->error, "%s", error);
}
void trouble_link_ok(trouble_link *t) { memset(t, 0, sizeof *t); }
/* waiting will not fix it: this DISC's socket setup (S-16, once past boot and the connecting stage), or replies that
 * keep being unreadable (S-14) */
bool trouble_link_definite(const trouble_link *t) {
    if(!t->since) return false;
    const char *r = link_ref(t->error);
    return (r && !strcmp(r, "S-16")) || t->protocol_failures >= TROUBLE_PROTOCOL_FAILURES;
}
trouble_stage trouble_service_stage(const trouble_link *t, const trouble_restart *r, uint64_t now, bool ever_valid, bool booting) {
    if(r->pid) return now - r->started >= RESTART_OVERDUE_MS ? TROUBLE_STUCK : TROUBLE_RESTARTING;
    if(!t->since) return TROUBLE_NONE;
    uint64_t elapsed = now >= t->since ? now - t->since : 0;
    /* a restart that ended during this failure: failed, it is stuck; succeeded, the new service gets
     * TROUBLE_AFTER_RESTART_MS to answer, however long the failure had lasted before (it may have ended past 3 min) */
    bool after_restart = r->finished && r->finished >= t->since;
    if(after_restart && (r->outcome == RESTART_FAILED || r->outcome == RESTART_SPAWN_FAILED)) return TROUBLE_STUCK;
    if(after_restart && r->outcome == RESTART_OK) return now - r->finished < TROUBLE_AFTER_RESTART_MS ? TROUBLE_CONNECTING : TROUBLE_STUCK;
    if(elapsed >= TROUBLE_STUCK_MS) return TROUBLE_STUCK;
    if(t->protocol_failures >= TROUBLE_PROTOCOL_FAILURES) return TROUBLE_FAILED;
    if(ever_valid && elapsed < TROUBLE_GRACE_MS) return TROUBLE_GRACE;
    /* the service keeps respawning (v8.8 uptime, trouble_crash_loop): its supervisor already restarts it, and waiting or
     * restarting it again will not help. Past the grace it is said at once, during boot too. */
    if(t->crash_loop) return TROUBLE_STUCK;
    if(booting || elapsed < TROUBLE_CONNECT_MS) return TROUBLE_CONNECTING;
    /* S-16 only once it has outlasted the boot and the connecting stage: on a first boot after a flash, S99 creates
     * /usr/data/disc-spotify while the UI already looks for it (ENOENT reads as private_socket_required) */
    const char *ref = link_ref(t->error);
    if(ref && !strcmp(ref, "S-16")) return TROUBLE_STUCK;
    return TROUBLE_FAILED;
}
/* the code a screen in this stage shows: the restart's own outcome when that is what failed, else the link's cause */
const char *trouble_stage_ref(const trouble_link *t, const trouble_restart *r, trouble_stage stage) {
    if(stage == TROUBLE_STUCK) {
        if(r->pid) return "S-20";
        if(r->finished && r->finished >= t->since) {
            if(r->outcome == RESTART_FAILED) return "S-21";
            if(r->outcome == RESTART_SPAWN_FAILED) return "S-22";
        }
        if(t->crash_loop) return "S-17";
    }
    if(t->protocol_failures >= TROUBLE_PROTOCOL_FAILURES) return "S-14";
    return trouble_service_ref(t->error);
}

/* ---------------- Restart SpotiDisc ----------------
 * The service is firmware/init/S99disc_spotify: start|stop only, both fenced by its control lock and owner records; stop
 * publishes the stop marker so the respawn parent stands down, signals TERM and waits up to 20 s; start waits for that
 * parent to retire and relaunches it. The UI runs as root and asks for exactly that, in one detached child:
 *   - fixed absolute paths, a fixed command string, no user input, a minimal environment (PATH only, like rcS);
 *   - its own session (setsid), default signal dispositions and an empty mask, stdio on /dev/null and every other
 *     descriptor closed, so the service it starts inherits nothing of the UI (framebuffer, input, sockets, SD files);
 *   - never waited for on the UI thread: trouble_restart_poll() reaps it with WNOHANG from the status timer;
 *   - never killed: SIGKILL would skip the script's EXIT trap and leave its control lock behind, blocking every later
 *     start until a reboot. A restart past RESTART_OVERDUE_MS is reported (S-20) and still reaped when it ends;
 *   - at most one at a time and one a minute. */
#ifndef TROUBLE_RESTART_SCRIPT
#define TROUBLE_RESTART_SCRIPT "/etc/init.d/S99disc_spotify"
#endif
/* A script that lists "restart" under `capabilities` (the planned atomic verb: one control-lock hold, KILL after the
 * TERM wait) gets that; today's script answers `capabilities` with its usage error and no side effect, and gets stop
 * then start. The whole decision runs in the detached child. */
#define TROUBLE_RESTART_COMMAND "s='" TROUBLE_RESTART_SCRIPT "'; for c in $(\"$s\" capabilities 2>/dev/null); do " \
    "[ \"$c\" = restart ] && exec \"$s\" restart; done; \"$s\" stop; exec \"$s\" start"
#ifdef TROUBLE_FAKE_SPAWN
pid_t trouble_spawn(void);                  /* host tests script these two */
int trouble_reap(pid_t pid, int *status);   /* 0 = still running, pid = ended (status set), -1 = not ours */
#else
static pid_t trouble_spawn(void) {
    if(access(TROUBLE_RESTART_SCRIPT, X_OK)) return -1;
    static char *const argv[] = { "sh", "-c", TROUBLE_RESTART_COMMAND, NULL };
    /* DISC_SPOTIFY_START=ui: a user restart does not re-arm an update's 30 s boot health trial (S99) */
    static char *const envp[] = { "PATH=/usr/sbin:/usr/bin:/sbin:/bin", "DISC_SPOTIFY_START=ui", NULL };
    /* everything the child needs is computed before fork: after it, only async-signal-safe calls */
    struct rlimit limit; int max_fd = 1024;
    if(!getrlimit(RLIMIT_NOFILE, &limit)) max_fd = limit.rlim_cur == RLIM_INFINITY || limit.rlim_cur > 65536 ? 65536 : (int)limit.rlim_cur;
    struct sigaction dfl; memset(&dfl, 0, sizeof dfl); dfl.sa_handler = SIG_DFL; sigemptyset(&dfl.sa_mask);
    sigset_t all, old, none; sigfillset(&all); sigemptyset(&none);
    pthread_sigmask(SIG_BLOCK, &all, &old);   /* no UI handler may run in the child between fork and exec */
    pid_t pid = fork();
    if(pid == 0) {
        for(int s = 1; s < 32; s++) if(s != SIGKILL && s != SIGSTOP) sigaction(s, &dfl, NULL);
        sigprocmask(SIG_SETMASK, &none, NULL);
        setsid();
        int null = open("/dev/null", O_RDWR);
        if(null < 0) _exit(126);
        dup2(null, 0); dup2(null, 1); dup2(null, 2);
        for(int fd = 3; fd < max_fd; fd++) close(fd);
        if(chdir("/")) _exit(126);   /* hold no directory of the UI's (an SD mount) busy */
        execve("/bin/sh", argv, envp);
        _exit(127);
    }
    int saved = errno;
    pthread_sigmask(SIG_SETMASK, &old, NULL);
    errno = saved;
    return pid;
}
static int trouble_reap(pid_t pid, int *status) {
    pid_t w;
    do w = waitpid(pid, status, WNOHANG); while(w < 0 && errno == EINTR);
    return w;
}
#endif
bool trouble_restart_running(const trouble_restart *r) { return r->pid != 0; }
bool trouble_restart_ready(const trouble_restart *r, uint64_t now) {
    return !r->pid && (!r->started || now - r->started >= RESTART_MIN_GAP_MS);
}
int trouble_restart_begin(trouble_restart *r, uint64_t now) {
    if(!trouble_restart_ready(r, now)) return -1;
    r->started = now ? now : 1; r->finished = 0; r->outcome = RESTART_NONE; r->status = 0; r->attempts++;
    pid_t pid = trouble_spawn();
    if(pid <= 0) { r->pid = 0; r->finished = r->started; r->outcome = RESTART_SPAWN_FAILED; return -1; }
    r->pid = pid;
    return 0;
}
/* reap without blocking; true when the restart just ended */
bool trouble_restart_poll(trouble_restart *r, uint64_t now) {
    if(!r->pid) return false;
    int status = 0;
    int w = trouble_reap(r->pid, &status);
    if(w == 0) return false;
    r->finished = now ? now : 1; r->pid = 0;
    if(w < 0) { r->outcome = RESTART_FAILED; r->status = -1; return true; }   /* not ours to wait for (e.g. reaped elsewhere) */
    r->status = status;
    r->outcome = WIFEXITED(status) && WEXITSTATUS(status) == 0 ? RESTART_OK : RESTART_FAILED;
    return true;
}

/* ---------------- Wi-Fi, clock, Spotify: what native's sign-in recovery waits on ---------------- */
bool trouble_clock_set(int64_t wall_seconds) { return wall_seconds >= TROUBLE_CLOCK_FLOOR; }
/* v8.8 recovery.reason "clock" is native's last failure, and stays until an attempt fails otherwise. Once this DISC's clock
 * is past the floor and an attempt runs now (retry 0), it may be stale: the NTP step that set the clock woke native early.
 * The same reason also comes from a certificate-time failure with the clock set (set wrong into the future; an expired
 * certificate from a captive portal or proxy), which every attempt repeats. So the reason is taken as stale for one
 * attempt per clock change: once native's count (failed attempts in this recovery) moves past the attempt it covered and
 * the reason is still "clock", it is the cause again until the wall clock steps (wall minus monotonic moves by more than
 * TROUBLE_CLOCK_STEP_MS) or the count starts again. Without a count (0) nothing ever looks repeated: as before. */
bool trouble_clock_stale(trouble_clock_watch *w, int64_t skew_ms, bool reported, uint32_t attempts, uint32_t retry_in_ms, bool clock_set, const char *reason) {
    int64_t step = skew_ms - w->skew_ms;
    if(w->known && (step > TROUBLE_CLOCK_STEP_MS || step < -(int64_t)TROUBLE_CLOCK_STEP_MS)) { w->used = false; w->persistent = false; }
    w->known = true; w->skew_ms = skew_ms;
    if(attempts < w->attempts) { w->used = false; w->persistent = false; w->attempts = 0; }   /* native's count restarted */
    if(!reported || !clock_set || !reason || strcmp(reason, "clock")) return false;
    if(w->used && attempts > w->attempts) w->persistent = true;
    if(w->persistent || retry_in_ms) return false;
    if(!w->used) { w->used = true; w->attempts = attempts; }
    return true;
}
/* link: the DISC's own Wi-Fi link; reported: native sent recovery{} (v8.6); reason: v8.8 recovery.reason ("" when not
 * reported). The deepest missing layer wins: no Wi-Fi explains no route, no route explains no clock, and no clock
 * explains every TLS failure. The UI's own Wi-Fi and clock checks stay the fallback under native's reason; only past
 * them does the reason say how Spotify's side failed. Without a reason, a backoff is "Can't reach Spotify". */
recovery_cause trouble_recovery_cause(bool link, bool reported, bool waiting_for_network, uint32_t retry_in_ms, bool clock_set, const char *reason, bool clock_stale) {
    const char *why = reason ? reason : "";
    if(!link) return RECOVERY_WIFI;
    if((reported && waiting_for_network) || !strcmp(why, "no_network")) return RECOVERY_INTERNET;
    /* "clock" is native's last failure. With this DISC's clock past the floor and an attempt running now (retry 0), it may
     * be stale (clock_stale: trouble_clock_stale): DISC is connecting, so it must not still say "Setting the clock". A
     * backoff keeps it (native still defers), and so does a clock failure that repeats. */
    if(clock_stale && reported && !retry_in_ms && clock_set && !strcmp(why, "clock")) return RECOVERY_SIGNING_IN;
    if(!clock_set || !strcmp(why, "clock")) return RECOVERY_CLOCK;
    if(!strcmp(why, "dns") || !strcmp(why, "unreachable")) return RECOVERY_SPOTIFY;
    if(!strcmp(why, "rate_limited")) return RECOVERY_RATE_LIMITED;
    if(!strcmp(why, "server_error")) return RECOVERY_SPOTIFY_TROUBLE;
    if(!strcmp(why, "session_lost")) return RECOVERY_SESSION_LOST;
    if(reported && retry_in_ms) return RECOVERY_SPOTIFY;   /* "unknown", or a native that does not say */
    return RECOVERY_SIGNING_IN;
}
const char *trouble_recovery_ref(recovery_cause cause) {
    switch(cause) {
    case RECOVERY_WIFI: return "W-01";
    case RECOVERY_INTERNET: return "W-02";
    case RECOVERY_CLOCK: return "T-01";
    case RECOVERY_SPOTIFY: return "N-01";
    case RECOVERY_RATE_LIMITED: return "N-02";
    case RECOVERY_SPOTIFY_TROUBLE: return "N-03";
    case RECOVERY_SESSION_LOST: return "N-04";
    default: return NULL;
    }
}
/* a recovery screen escalates (its code, its stronger words) once the cause has lasted after_ms, or once native has failed
 * after_attempts attempts in this recovery (v8.8; 0 attempts from a native that does not count them) */
bool trouble_escalated(uint64_t lasted, uint32_t attempts, uint64_t after_ms, uint32_t after_attempts) {
    return lasted >= after_ms || (after_attempts && attempts >= after_attempts);
}
/* A rate limit (reason rate_limited with retry_after_ms) is new when the reason starts or native counts another failed
 * attempt. retry_after_ms is not a timer (CONTRACT-v8.md v8.8): it is the floor native applies to its own backoff. So
 * the wait starts only while native's backoff runs (retry_in_ms > 0) and never ends after it; retry_in_ms 0 means an
 * attempt is under way now, and nothing is started. The wait only holds Try again (cutting that backoff short would
 * just be refused again). */
void trouble_wait_seen(trouble_wait *w, const char *reason, uint32_t attempts, bool has_retry_after, uint32_t retry_after_ms, uint32_t retry_in_ms, uint64_t now) {
    if(!reason || strcmp(reason, "rate_limited") || !has_retry_after) { w->active = false; return; }
    if(w->active && w->attempts == attempts) return;
    if(!retry_in_ms) return;
    uint32_t wait = retry_in_ms < retry_after_ms ? retry_in_ms : retry_after_ms;
    w->active = true; w->attempts = attempts; w->until = now + wait;
}
/* what the screen counts down: native's remaining backoff (the wait above never outlasts it) */
uint32_t trouble_wait_left(const trouble_wait *w, uint32_t retry_in_ms, uint64_t now) {
    uint64_t own = w->active && w->until > now ? w->until - now : 0;
    return retry_in_ms >= own ? retry_in_ms : (uint32_t)own;
}

/* ---------------- the service's process (v8.8 info.uptime_ms) ----------------
 * Each detail INFO implies when the process started: now - uptime, on the same monotonic clock (CLOCK_MONOTONIC on both
 * sides). A later start is a new process. One the user asked for (Restart SpotiDisc at restarted_at) is expected and
 * starts the count again; two unexpected ones whose starts are within TROUBLE_CRASH_WINDOW_MS are a crash loop. A
 * session epoch rebinding the socket (a new instance) keeps the start: it is not a respawn. */
void trouble_process_seen(trouble_process *p, uint64_t uptime_ms, uint64_t now, uint64_t restarted_at) {
    if(uptime_ms > ((uint64_t)1 << 52)) uptime_ms = (uint64_t)1 << 52;   /* no signed overflow below, whatever native says */
    if(now > ((uint64_t)1 << 62)) return;
    int64_t start = (int64_t)now - (int64_t)uptime_ms;
    if(!p->known) { p->known = true; p->start = start; p->respawns = 0; return; }
    if(start <= p->start + (int64_t)TROUBLE_RESPAWN_SLACK_MS) return;   /* the same process: the estimate only jitters */
    /* the process a Restart SpotiDisc asked for: the first one to start after it (the script takes up to ~85 s) */
    bool expected = restarted_at && restarted_at <= ((uint64_t)1 << 62) && (int64_t)restarted_at > p->start
        && start + (int64_t)TROUBLE_RESPAWN_SLACK_MS >= (int64_t)restarted_at && start <= (int64_t)(restarted_at + RESTART_OVERDUE_MS);
    p->start = start;
    if(expected) { p->respawns = 0; return; }
    p->respawn[1] = p->respawn[0]; p->respawn[0] = start; if(p->respawns < 2) p->respawns++;
}
/* a good exchange with the pinned process: once it has answered TROUBLE_CRASH_CLEAR_MS after its start, it is not
 * crash-looping (any more), and a later brief miss is an ordinary one */
void trouble_process_alive(trouble_process *p, uint64_t now) {
    if(p->known && p->respawns && now <= ((uint64_t)1 << 62) && (int64_t)now - p->start >= (int64_t)TROUBLE_CRASH_CLEAR_MS) p->respawns = 0;
}
/* two unexpected respawns close together, the newest of them recent: an old verdict never outlives the window */
bool trouble_crash_loop(const trouble_process *p, uint64_t now) {
    return p->known && p->respawns >= 2 && p->respawn[0] - p->respawn[1] <= (int64_t)TROUBLE_CRASH_WINDOW_MS
        && now <= ((uint64_t)1 << 62) && (int64_t)now - p->respawn[0] <= (int64_t)TROUBLE_CRASH_WINDOW_MS;
}

/* ---------------- playback (P) and a track being restored ---------------- */
/* v8.8 playback.failure: the DISC's own audio (the helper, the local output) is P-04; a track Spotify does not offer
 * P-02; anything else that stopped this track (its decoder, its download, a cause native does not know) P-01. P-03 is a
 * refused control (toasts). */
const char *trouble_playback_ref(const char *failure) {
    const char *f = failure ? failure : "";
    if(!strcmp(f, "helper") || !strcmp(f, "sink")) return "P-04";
    if(!strcmp(f, "unavailable")) return "P-02";
    return "P-01";
}
const char *trouble_playback_words(const char *failure) {
    const char *f = failure ? failure : "";
    if(!strcmp(f, "helper") || !strcmp(f, "sink")) return "DISC's audio stopped. Try again";
    if(!strcmp(f, "unavailable")) return "This track isn't available";
    if(!strcmp(f, "network")) return "Couldn't load this track";
    return "Couldn't play this track";
}
/* the same, where no Try again is on offer (an unnamed track, or its row gone: Now Playing offers Back to list) */
const char *trouble_playback_title(const char *failure) {
    const char *f = failure ? failure : "";
    if(!strcmp(f, "helper") || !strcmp(f, "sink")) return "DISC's audio stopped";
    return trouble_playback_words(f);
}
/* the mini-player's few words */
const char *trouble_playback_short(const char *failure) {
    const char *f = failure ? failure : "";
    if(!strcmp(f, "helper") || !strcmp(f, "sink")) return "Audio failed";
    if(!strcmp(f, "unavailable")) return "Unavailable";
    return "Couldn't play";
}
/* why a track being restored waits (v8.8 reconnecting_reason; "" when native does not say). The DISC's own Wi-Fi link
 * comes first, as on the recovery screen. In progress, so every one ends in "..." */
const char *trouble_reconnecting_words(const char *reason, bool link) {
    const char *r = reason ? reason : "";
    if(!link) return "Waiting for Wi-Fi...";
    if(!strcmp(r, "no_network")) return "Waiting for the internet...";
    if(!strcmp(r, "clock")) return "Setting the clock...";
    if(!strcmp(r, "dns") || !strcmp(r, "unreachable")) return "Trying to reach Spotify...";
    if(!strcmp(r, "rate_limited")) return "Spotify asked to wait...";
    if(!strcmp(r, "server_error")) return "Spotify is having trouble...";
    return "Reconnecting...";
}
/* the account layer: a refused or unsaved sign-in (v8.7), a failed pairing, any other signed-out error */
const char *trouble_account_ref(const char *error, const char *phase, const char *auth_phase) {
    static const struct { const char *error, *ref; } codes[] = {
        { "credentials_refused", "A-01" }, { "premium_required", "A-02" }, { "client_banned", "A-03" },
        { "authentication_failed", "A-04" }, { "logout_failed", "A-05" }, { "vault_failed", "A-06" },
        { "vault_unconfirmed", "A-07" }, { "authorization_failed", "A-08" } };
    error = error ? error : ""; phase = phase ? phase : ""; auth_phase = auth_phase ? auth_phase : "";
    for(unsigned i = 0; i < sizeof codes / sizeof *codes; i++) if(!strcmp(error, codes[i].error)) return codes[i].ref;
    if(!strcmp(phase, "save_unconfirmed") || !strcmp(auth_phase, "save_unconfirmed")) return "A-07";
    if(error[0] || !strcmp(phase, "error")) return "A-09";
    return NULL;
}
