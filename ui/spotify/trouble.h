/* SPDX-License-Identifier: GPL-3.0-or-later */
/* What is wrong, and how long it has been wrong (docs/ERROR-UX.md). Pure C: no LVGL, no screen state, so the host
 * tests drive it with a fake clock (ui/tests/spotify/trouble_test.c). spotify_catalog.c includes trouble.c into its
 * one translation unit, as it does its other parts.
 *
 * Layers, from the glass outwards:
 *   S  the SpotiDisc player service on this DISC (the catalog socket): the cat_client error codes
 *   W  the DISC's Wi-Fi: no link (wlan0 has no IPv4 address), or a link without a usable route
 *   T  the DISC's clock (no RTC): TLS fails until NTP has set it
 *   N  Spotify's servers, as seen from native's sign-in recovery (v8.8 recovery.reason says which way they failed)
 *   A  the Spotify account and the saved sign-in (v8.7 auth_recovery reasons, vault states)
 *   P  playback (inline: v8.8 playback.failure says which part failed)
 * Reference codes ("S-12") name the cause for support; the table is in docs/ERROR-UX.md. */
#ifndef DISC_SPOTIFY_TROUBLE_H
#define DISC_SPOTIFY_TROUBLE_H
#include <stdbool.h>
#include <stdint.h>
#include <sys/types.h>

/* the escalation of a broken link to the player service */
#define TROUBLE_GRACE_MS 2000u          /* a brief miss keeps the last good screen */
#define TROUBLE_CONNECT_MS 12000u       /* then a calm, specific "Starting SpotiDisc" until here */
#define TROUBLE_STUCK_MS 180000u        /* after this long, restarting the DISC is suggested */
#define TROUBLE_AFTER_RESTART_MS 20000u /* a restart that finished but did not bring the player back */
#define TROUBLE_BOOT_S 90u              /* uptime under which the player may simply not be started yet */
#define TROUBLE_PROTOCOL_FAILURES 3u    /* unreadable replies in a row: a mismatch or a bug, not a network problem */
#define TROUBLE_RETRY_MS 5000u          /* the automatic check while the failure is shown (with a countdown) */
#define TROUBLE_RECOVERY_CODE_MS 15000u /* a sign-in recovery shows its reference code after this long */
#define TROUBLE_RECOVERY_CODE_ATTEMPTS 3u   /* ... or once native has failed this many attempts (v8.8 recovery.attempts) */
#define TROUBLE_CLOCK_WORDS_MS 60000u       /* the clock screen says what to check after this long */
#define TROUBLE_CLOCK_WORDS_ATTEMPTS 4u     /* ... or this many failed attempts */
#define TROUBLE_REACH_WORDS_MS 120000u      /* "Can't reach Spotify" asks whether this Wi-Fi is online after this long */
#define TROUBLE_REACH_WORDS_ATTEMPTS 6u     /* ... or this many failed attempts */
/* crash-loop detection (v8.8 info.uptime_ms): the process start each detail INFO implies, on the UI's own monotonic clock */
#define TROUBLE_RESPAWN_SLACK_MS 3000u      /* a later start than this is a new process (the exchange and the tick add jitter) */
#define TROUBLE_CRASH_WINDOW_MS 120000u     /* two unexpected respawns this close together: a crash loop, while the newest of
                                             * them is no older than this */
#define TROUBLE_CRASH_CLEAR_MS 30000u       /* a process that has answered this long after its start ends the suspicion: a
                                             * crash-looping one dies within seconds (S99 backs off up to 30 s between) */
#define TROUBLE_CLOCK_FLOOR 1735689600  /* 2025-01-01T00:00:00Z: an earlier wall clock has not been set (no RTC) */

typedef enum { TROUBLE_NONE, TROUBLE_GRACE, TROUBLE_CONNECTING, TROUBLE_FAILED, TROUBLE_RESTARTING, TROUBLE_STUCK } trouble_stage;

/* the local link: every failed exchange is noted, any good one clears it */
typedef struct {
    uint64_t since;              /* the first failure since the last good exchange; 0 = the link is fine */
    unsigned failures;           /* failures since then */
    unsigned protocol_failures;  /* unreadable replies in a row */
    bool restarted;              /* the player restarted (a new socket) during this failure */
    bool crash_loop;             /* the screen's verdict (trouble_crash_loop): the process keeps respawning */
    char error[48];              /* the latest failure's code */
} trouble_link;

/* "Restart SpotiDisc": one detached child that runs the init script's stop then start (trouble.c) */
typedef enum { RESTART_NONE, RESTART_OK, RESTART_FAILED, RESTART_SPAWN_FAILED } restart_outcome;
#define RESTART_MIN_GAP_MS 60000u   /* at most one restart a minute */
/* worst cases of S99disc_spotify: stop = control lock 10 s + TERM wait 20 s; start = lock 10 s + a stop-marked parent's
 * retirement 20 s + stock queues 20 s + custody 5 s, about 55 s. Together about 85 s; reported overdue after 120 s. */
#define RESTART_OVERDUE_MS 120000u
typedef struct {
    pid_t pid;                   /* the running child, 0 = none */
    uint64_t started, finished;  /* when the last restart began / ended */
    restart_outcome outcome;     /* of the last finished restart */
    int status;                  /* its raw wait status */
    unsigned attempts;
} trouble_restart;

/* the cause native's sign-in recovery is waiting on (v8.6 recovery{waiting_for_network,retry_in_ms}; v8.8 reason).
 * RECOVERY_SPOTIFY is "Can't reach Spotify" (dns, unreachable, or a backoff a legacy native does not explain);
 * RATE_LIMITED, SPOTIFY_TROUBLE (server_error) and SESSION_LOST only from a v8.8 reason. */
typedef enum { RECOVERY_WIFI, RECOVERY_INTERNET, RECOVERY_CLOCK, RECOVERY_SPOTIFY, RECOVERY_SIGNING_IN,
               RECOVERY_RATE_LIMITED, RECOVERY_SPOTIFY_TROUBLE, RECOVERY_SESSION_LOST } recovery_cause;
/* Spotify's requested wait after a rate limit (retry_after_ms), from when this UI first saw it: a new limit is a new
 * reason or a new failed attempt. Native's backoff already honours it; the screen counts it down when native's own
 * countdown says nothing (0) and holds Try again until it is over. */
typedef struct { bool active; uint32_t attempts; uint64_t until; } trouble_wait;
/* native's "clock" reason with this DISC's clock set (trouble_clock_stale): stale for one attempt per clock change, then
 * persistent (a certificate-time failure: a clock set wrong, an expired certificate in the path) until the clock steps */
#define TROUBLE_CLOCK_STEP_MS 30000     /* wall minus monotonic moving this much is the clock being set (native's CLOCK_STEP_MS) */
typedef struct {
    bool known; int64_t skew_ms;  /* wall minus monotonic as last seen */
    bool used; uint32_t attempts; /* the stale rule took effect with native's count at this */
    bool persistent;              /* an attempt it covered failed on the clock again */
} trouble_clock_watch;
/* the native process as the detail INFOs show it (trouble_process_seen) */
typedef struct {
    bool known;
    int64_t start;               /* its start, on the UI's monotonic clock (now - uptime_ms) */
    int64_t respawn[2];          /* the starts of the last two unexpected respawns, newest first */
    unsigned respawns;           /* how many of them are recorded (0..2) */
} trouble_process;

bool trouble_link_code(const char *error);
void trouble_link_failed(trouble_link *t, const char *error, uint64_t now);
void trouble_link_ok(trouble_link *t);
bool trouble_link_definite(const trouble_link *t);
const char *trouble_service_ref(const char *error);
trouble_stage trouble_service_stage(const trouble_link *t, const trouble_restart *r, uint64_t now, bool ever_valid, bool booting);
const char *trouble_stage_ref(const trouble_link *t, const trouble_restart *r, trouble_stage stage);

bool trouble_restart_running(const trouble_restart *r);
bool trouble_restart_ready(const trouble_restart *r, uint64_t now);
int trouble_restart_begin(trouble_restart *r, uint64_t now);
bool trouble_restart_poll(trouble_restart *r, uint64_t now);

bool trouble_clock_set(int64_t wall_seconds);
bool trouble_clock_stale(trouble_clock_watch *w, int64_t skew_ms, bool reported, uint32_t attempts, uint32_t retry_in_ms, bool clock_set, const char *reason);
recovery_cause trouble_recovery_cause(bool link, bool reported, bool waiting_for_network, uint32_t retry_in_ms, bool clock_set, const char *reason, bool clock_stale);
const char *trouble_recovery_ref(recovery_cause cause);
bool trouble_escalated(uint64_t lasted, uint32_t attempts, uint64_t after_ms, uint32_t after_attempts);
void trouble_wait_seen(trouble_wait *w, const char *reason, uint32_t attempts, bool has_retry_after, uint32_t retry_after_ms, uint32_t retry_in_ms, uint64_t now);
uint32_t trouble_wait_left(const trouble_wait *w, uint32_t retry_in_ms, uint64_t now);

void trouble_process_seen(trouble_process *p, uint64_t uptime_ms, uint64_t now, uint64_t restarted_at);
void trouble_process_alive(trouble_process *p, uint64_t now);
bool trouble_crash_loop(const trouble_process *p, uint64_t now);

const char *trouble_playback_ref(const char *failure);
const char *trouble_playback_words(const char *failure);
const char *trouble_playback_title(const char *failure);
const char *trouble_playback_short(const char *failure);
const char *trouble_reconnecting_words(const char *reason, bool link);
const char *trouble_account_ref(const char *error, const char *phase, const char *auth_phase);
#endif
