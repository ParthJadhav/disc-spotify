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
/* link: the DISC's own Wi-Fi link; reported: native sent recovery{} (v8.6). The deepest missing layer wins: no Wi-Fi
 * explains no route, no route explains no clock, and no clock explains every TLS failure. */
recovery_cause trouble_recovery_cause(bool link, bool reported, bool waiting_for_network, uint32_t retry_in_ms, bool clock_set) {
    if(!link) return RECOVERY_WIFI;
    if(reported && waiting_for_network) return RECOVERY_INTERNET;
    if(!clock_set) return RECOVERY_CLOCK;
    if(reported && retry_in_ms) return RECOVERY_SPOTIFY;
    return RECOVERY_SIGNING_IN;
}
const char *trouble_recovery_ref(recovery_cause cause) {
    switch(cause) {
    case RECOVERY_WIFI: return "W-01";
    case RECOVERY_INTERNET: return "W-02";
    case RECOVERY_CLOCK: return "T-01";
    case RECOVERY_SPOTIFY: return "N-01";
    default: return NULL;
    }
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
