# Error experience

The SNOWSKY DISC display is a **physically circular 360x360 panel, not a square**. Anything outside the inscribed
circle is invisible. Every screen here keeps touch targets ≥8 px inside the glass, text ≥6 px, and targets ≥36 px.
`ui/tests/spotify/geometry_test.c` measures each one at all three font sizes.

## Why this exists

On a real DISC, a UI bug broke the UI's local link to the SpotiDisc player service (the empty socket path in
`980542e`). For minutes the screen said "Spotify isn't responding / Retrying automatically". That was wrong three ways:

- **Wrong cause.** Spotify was fine. The DISC's own link had failed.
- **No action.** The screen offered no button.
- **False promise.** It said "Retrying automatically" but showed no progress and had no end.

This page defines how every failure is said and handled:

- **Honest:** the right layer and the right words.
- **Specific:** the cause, not "something went wrong".
- **Calm:** no alarm for a brief miss.
- **A way out:** Back, plus at least one action that works.

## Vocabulary

| Word | Means | Never means |
|---|---|---|
| **SpotiDisc** (`PRODUCT_NAME`) | The app and its player service on this DISC (the native service behind the catalog socket) | Spotify's servers |
| **DISC** | The device: its Wi-Fi, its clock, restarting it | The app |
| **Spotify** | Spotify's service and the Spotify account only | The local service ("Spotify isn't responding" for a local fault is the bug this page fixes) |
| **Restart SpotiDisc** | Stop and start the player service (below) | Rebooting |
| **Restart DISC** | The safe reboot from Settings (drains SD writers, syncs, confirms) | Restarting the service |
| **Restart sign-in** | Ask native to retry the saved sign-in (`recovery_retry`, or Authorize) | Restarting anything |
| **Try now / Try again** | Do the automatic check or request right now | A promise that it will work |

Rules:

- Use "..." only while something is really in progress.
- Use "Checking again in N s" only with a real countdown to a real check.
- A code ("Code S-12") appears only once something is a failure, never during a calm wait.

## Escalation

Every layer follows the same clock. The thresholds are in `ui/spotify/trouble.h`.

| Stage | When | What the user sees | Actions |
|---|---|---|---|
| GRACE | 0-2 s after the first failure, if a good screen was ever shown | The last good screen stays. Its actions are disabled. No error, and no flash on wake | None new |
| CONNECTING | 2-12 s, or from the start with no last screen, or while uptime < 90 s (boot), or for 20 s after a Restart SpotiDisc | "Starting SpotiDisc" plus the reason: "One moment...", "DISC is still starting up.", "It restarted. Connecting...", "This is taking longer than usual..." | Try now, once it has lasted 12 s |
| FAILED | 12 s, or at once after three unreadable replies (S-14) | An honest title, the cause, a real countdown "Checking again in 5 s" (the poll slows to every 5 s), and the code | Restart SpotiDisc (green), Try now |
| RESTARTING | While the Restart SpotiDisc child runs. The check is every second on screen, every 5 s hidden or with the panel off | "Restarting SpotiDisc", "This can take a minute.", "N s so far" | Try now |
| STUCK | 3 min; a restart that failed, ran past 120 s, or finished without the service coming back within 20 s; or a setup fault (S-16) that outlasted boot and 12 s | What fixes it: "Restart DISC to fix this.", the countdown that keeps going, and the code | Restart DISC (green); Restart SpotiDisc if not yet tried this time (never for S-16), else Try now |

A restart that finishes OK always gets its 20 s of CONNECTING, even when it ends past the 3 min mark. The screen only
redraws when its visible text changes: CONNECTING shows no number, so it does not redraw between checks.

The sign-in recovery screens (W, T, N) always show their actions. Their code appears once the same cause has lasted
15 s. The clock screen escalates its words at 60 s.

## Inventory, by layer

Codes are in the last column. Each row lists the signal that identifies the failure today.

### S: the SpotiDisc player service (local link)

**Signal:** a `cat_client` exchange fails (`cat_step` < 0, or `cat_begin_*` refuses before sending). `client.error` holds
the code from `catalog_ipc.c fail()`. Any parsed reply proves the link (`trouble_link_ok`), even a refusal, with one
exception: INFO. Every failure unpins the client, so each check after one is INFO then STATUS. A native that answers
INFO but not STATUS (a version mismatch, or a hung actor) must not clear its own failure on every cycle.

Client-side fences are not link failures and never start the clock: `stale_selection`, `invalid_query`, `not_recovering`,
`*_identity_required`, `invalid_command`, `pagination_unqualified`.

| Code | `client.error` | Meaning | FAILED words |
|---|---|---|---|
| S-10 | `catalog_unavailable` | No socket: the service is not running, or it is between its recovery epochs or a respawn (the S99 supervisor respawns it within about 1 s; a crash loop backs off up to 30 s) | "SpotiDisc isn't responding / Part of it stopped running." |
| S-11 | `wrong_or_unavailable_peer` | Connection refused, or the peer is not the same-UID owner | same as S-10 |
| S-12 | `request_timeout` | Connected, but no complete reply in 1.5 s: hung or overloaded | "SpotiDisc isn't responding / Part of it stopped answering." |
| S-13 | `catalog_restarted` | A new socket inode: the service restarted (usually a one-poll miss, then the new INFO) | same as S-10 |
| S-14 | `invalid_response` ×3 in a row | A reply this UI cannot parse: a UI/native version mismatch or a bug, **not** a network problem | "SpotiDisc hit a problem / It got a reply it can't read." (FAILED at once) |
| S-15 | `socket_failed`, `request_failed`, `response_incomplete`, `response_too_large` | The connection broke mid-exchange | same as S-10 |
| S-16 | `invalid_socket_path`, `private_socket_required` | This DISC's socket setup or a UI bug (the incident's class). The service may be playing fine, so Restart SpotiDisc is never offered | "SpotiDisc hit a problem / Restart DISC to fix this." (STUCK once it outlasts boot and 12 s: on a first boot after a flash, S99 creates `/usr/data/disc-spotify` while the UI already looks for it, and that ENOENT reads as `private_socket_required`) |
| S-19 | anything else, or an empty code | Unknown link failure | same as S-10 |
| S-20 | — | Restart SpotiDisc still running after 120 s | "Restart is taking too long" |
| S-21 | — | The restart's script exited non-zero | "Couldn't restart SpotiDisc" |
| S-22 | — | The restart could not start (no executable `/etc/init.d/S99disc_spotify`, or fork failed) | "Couldn't restart SpotiDisc" |

**Surface.** In GRACE the last screen holds. A list shows a calm "Reconnecting..." card, with no action and no error
colour. From CONNECTING on, the whole glass is the service screen.

Layout, top to bottom:

- the mark;
- the title (y 138) and the two-line hint (y 166);
- the green pill (y 214, grows to fit its words);
- the outline pill (y 272);
- `Code S-xx` (y 318).

**Automatic.** The status loop keeps checking at the normal cadence (500 ms when shown, 5 s hidden or with the panel
off) until FAILED. It then checks every 5 s and shows the countdown, redrawn each second. The real `poll_interval`
drives both. A check in flight says "Checking now...". A good reply ends it all, wherever the user is.

**The Wi-Fi state is irrelevant here.** The screen never offers Wi-Fi for a local failure.

**Elsewhere.**

- Home's stock card shows "Reconnecting..." during GRACE and CONNECTING, "SpotiDisc isn't responding" from FAILED on,
  and "Restarting SpotiDisc..." during a restart.
- Toasts say "SpotiDisc didn't answer. Try again" (a request lost on the link) and "SpotiDisc isn't responding. Try again"
  (nothing could be sent). They never say "Spotify".

### W: the DISC's Wi-Fi

**Signals:**

- the UI's own link test (`wifi_link()`: wlan0 has an IPv4 address; `getifaddrs`, read at most every 2 s, and only while
  a screen that talks about Wi-Fi is up);
- native's `recovery.waiting_for_network` (no usable default route, or operstate not up).

| Code | Signal | Screen | Actions |
|---|---|---|---|
| W-01 | Recovering, no link | "DISC isn't on Wi-Fi / Connect to Wi-Fi to listen. Your sign-in is saved."; during boot (uptime < 90 s): "Connecting to Wi-Fi / DISC is still starting up." | Wi-Fi (opens Wi-Fi settings), Sign out |
| W-02 | Recovering, link but `waiting_for_network` | "Waiting for the internet / DISC is on Wi-Fi, but the internet isn't reachable yet." | Try again (`recovery_retry`), Sign out |
| — | Signed out, no link | "Connect DISC to Wi-Fi / Spotify streams over Wi-Fi." | Wi-Fi settings |
| — | A list failed to load and there is no link | Card: "DISC isn't on Wi-Fi. Connect to load this list." | Wi-Fi settings (Try again again once the link is back) |
| — | A track is being restored across a drop and there is no link | Now Playing and the pill: "Waiting for Wi-Fi..." (else "Reconnecting...") | Play/Pause edit the intent, Stop |

**Automatic.** Native's recovery wakes on route and operstate (v8.6), with no UI polling added.

### T: the DISC's clock (no RTC)

**Signal (UI-side, today):** the wall clock reads before 2025-01-01 (`TROUBLE_CLOCK_FLOOR`; an unset DISC reads
2020-03-01) while native recovers with a link and a route. TLS cannot succeed until NTP sets the clock, about 25 s after
Wi-Fi.

| Code | Screen | Actions |
|---|---|---|
| T-01 | "Setting the clock / DISC needs the right time to reach Spotify. One moment..."; after 60 s: "DISC's clock isn't set / It sets itself online. Check that Wi-Fi reaches the internet." | Try again, Sign out |

**Automatic.** ntpd sets the clock. Native's backoff wakes on a clock step of more than 30 s (v8.6).

### N: Spotify's servers (reached from the DISC)

**Signal:** native recovering, `retry_in_ms > 0`, with a link, a route and a set clock.

| Code | Screen | Actions |
|---|---|---|
| N-01 | "Can't reach Spotify / Your sign-in is saved. Trying again in N s" (native's real `retry_in_ms`) | Try again (`recovery_retry`, disabled while an attempt runs), Sign out |
| — | Attempt running (`retry_in_ms` 0) or a legacy native: "Connecting to Spotify / Signing in with the sign-in saved on this DISC..." (legacy: "Using the sign-in saved on this DISC", no promise it cannot show) | Try again (v8.6) or Sign out alone |

Today the UI cannot tell these apart: 429 rate limiting, 5xx, DNS, TLS, or the session dropping and recovering. Native
retries them all on one backoff with full jitter (v8.7), and the screen says "Can't reach Spotify" for all of them. The
native follow-up below fixes this.

### A: the account and the saved sign-in

Signals: v8.7 `auth_reason` refusals in `signed_out`; vault states (`vault_failed`, `vault_unconfirmed`,
`save_unconfirmed`); `authorization_failed`.

| Code | Signal | Screen | Actions |
|---|---|---|---|
| A-01 | `credentials_refused` | "Signed out / Your saved sign-in was removed or has expired" (an outcome: no code shown) | Sign in again |
| A-02 | `premium_required` | "Spotify Premium needed" (an outcome: no code shown) | Use another account |
| A-03 | `client_banned` | "Spotify can't be reached from DISC right now / Your account is fine. Try later." | Try again, Sign out |
| A-04 | `authentication_failed` | "Couldn't sign in" | Sign in again |
| A-05 | `logout_failed` | "Couldn't sign out" | Try again |
| A-06 | `vault_failed` | "Couldn't save your sign-in" | v8.7: Sign in, Sign out. Older native: Restart sign-in |
| A-07 | `vault_unconfirmed` / `save_unconfirmed` | "Sign-in may not be saved" | same as A-06 |
| A-08 | `authorization_failed` | "Sign-in didn't work / Get a new code and try again" | Try again |
| A-09 | Any other signed-out error | "Sign-in needs a restart" | Restart sign-in |

**Restart sign-in refused.** This replaces the old "Turn DISC off and on again". The toast says "Couldn't restart
sign-in". The hint becomes "Couldn't restart sign-in. Restart SpotiDisc to fix it.", and the same button becomes
**Restart SpotiDisc**. That is exactly what native's refusal needs: a fresh service. Without the init script, the button
is Restart DISC.

### P: playback (inline, no screen)

These keep their existing surfaces:

- Now Playing: "Couldn't play this track", with Try again while its row is current, else Back.
- Toasts: "This song isn't available", "Skipped an unavailable song", "Couldn't pause. Try again".
- The busy refusals: "SpotiDisc is busy. Try again" and "Stop the current track first".

Codes for logs: P-01 `playback_failed`, P-02 `track_unavailable`, P-03 a refused control (`playback_state`,
`playback_busy`, `stale_playback`), P-04 audio helper failure (inside `playback_failed` today; see the native spec).

### L: catalog loads (inline)

- **Library and search errors.** The list card shows the error with Try again: "Couldn't load your library",
  "Couldn't search right now", "Your library changed. Reload to continue". With no Wi-Fi link, the card shows the Wi-Fi
  card above instead.
- **A kept window's error.** The note sits above the rows, with Try again.
- **Empty results.** These are answers, not errors: "No liked songs yet", "No songs found. Try another search" and so on.
- **Lyrics.** "Couldn't load lyrics" (native caches the result, so there is no retry), "No lyrics for this song", or
  "Lyrics aren't available for this account / on this DISC yet".
- **Art.** Art failures are silent: the glyph stays.

### Toast vocabulary (refusal_message and friends)

| Code or path | Words |
|---|---|
| `stale_instance` | "SpotiDisc restarted. Try again" |
| `busy` | "SpotiDisc is busy. Try again" |
| `operation_limit` | "SpotiDisc needs a moment. Try again soon" |
| `catalog_terminal` | "SpotiDisc can't browse right now. Try again later" |
| `recovery_required` | "Reconnecting to Spotify. Try again soon" |
| A request with no answer | "SpotiDisc didn't answer. Try again" |
| A request that could not be sent | "SpotiDisc isn't responding. Try again" (link), "Still connecting to Spotify..." (while recovering), "That changed. Try again" (a client-side fence) |

## Restart SpotiDisc

`firmware/init/S99disc_spotify` knows only `start` and `stop`:

- Both take its control lock and check the owner records.
- `stop` publishes the stop marker, so the respawn parent stands down. It then signals TERM to the recorded owner and
  waits up to 20 s. It never escalates to KILL.
- `start` waits up to 20 s for a stop-marked parent to retire, up to 20 s for the stock queues, and up to 5 s for
  custody.

The UI runs as root. It runs these verbs in one detached child (`trouble_spawn` in `ui/spotify/trouble.c`). The
decision is made in the child: if `S99disc_spotify capabilities` lists `restart` (the planned atomic verb), the child
runs that. Today's script answers `capabilities` with its usage error, so the child runs `stop` then `start`:

```
s=/etc/init.d/S99disc_spotify
for c in $("$s" capabilities 2>/dev/null); do [ "$c" = restart ] && exec "$s" restart; done
"$s" stop; exec "$s" start
```

**Safety properties:**

- **Fixed and minimal.** The paths and the command are fixed, with no user input. The environment is
  `PATH=/usr/sbin:/usr/bin:/sbin:/bin` only, as from rcS.
- **Inherits nothing.**
  - The fork happens with every signal blocked.
  - The child resets every disposition to default, empties its mask and calls `setsid`.
  - Its stdio goes to `/dev/null`, every other descriptor up to `RLIMIT_NOFILE` (capped at 65,536) is closed, and it
    changes to `/` (so it keeps no SD directory busy) before `execve`.
  - So the service it starts inherits nothing of the UI: no framebuffer, input, sockets or SD files.
  - The host test proves the descriptors, the environment, the session and the order (stop, then start) against a
    fixture script.
- **Never blocks the UI thread.** Only the fork runs there, as for the art decoder and Settings' `sync`. The status timer
  reaps the child with `waitpid(WNOHANG)`, every second while it runs.
- **Never killed.** SIGKILL would skip the script's EXIT trap and leave `/run/disc-spotify/control.lock` behind, so every
  later start would fail until a reboot. The script's worst case is about 85 s: `stop` takes up to 30 s (lock 10 s plus
  the TERM wait of 20 s), and `start` up to about 55 s (lock 10, parent retirement 20, stock queues 20, custody 5). A
  restart past 120 s is reported (S-20, with Restart DISC offered) and still reaped when it ends.
- **Not lost to a theme reload.** `ui_theme_reload()` re-execs the UI, which would leave the child unreaped, reset the
  rate limit and let a second restart overlap the first (stranding the stop marker). It refuses while the child runs:
  "SpotiDisc is restarting - try again in a minute".
- **Rate-limited.** One at a time, and at most one start a minute (`RESTART_MIN_GAP_MS`). A failed spawn counts too.
- **Offered only where it helps:**
  - the FAILED service screen;
  - STUCK, if not yet tried for this failure;
  - a refused Restart sign-in.
  It is hidden when `/etc/init.d/S99disc_spotify` is not executable (a RAM development run). Restart DISC then takes its
  place.
- **Stops playback.** Native goes down. It is offered only once the service has not answered for 12 s, or after native
  refused to restart its sign-in, when nothing can be playing through it anyway.

**After a restart:**

- **OK exit.** The UI looks for the new INFO at once ("Starting SpotiDisc / It restarted. Connecting..."). If the
  service has not answered 20 s after the restart finished, the screen goes STUCK.
- **Non-zero exit.** STUCK with S-21.

## What is implemented on this branch (UI only)

- **`ui/spotify/trouble.{h,c}`** is pure C, included into `spotify_catalog.c`'s translation unit. It holds the layer
  classification, the escalation stages, the reference codes, the recovery cause (Wi-Fi, internet, clock, Spotify,
  signing in), the account codes, and the Restart SpotiDisc child.
- **`ui/spotify/render.c`:**
  - `render_service()` draws the service screen;
  - `render_recovery()` draws the per-cause sign-in recovery;
  - the code line;
  - the Wi-Fi list card;
  - the renamed Restart sign-in.
- **`ui/spotify/commands.c`:**
  - link notes on every exchange;
  - the FAILED and RESTARTING cadence;
  - the countdown redraw;
  - restart reaping;
  - Try now, Restart SpotiDisc and Restart DISC.
- **Copy.** Every misattributed "Spotify" is fixed in `spotify_catalog.c`, `ownership.c`, `queue.c` and `lyrics.c`.
- **Tests.**
  - `ui/tests/spotify/trouble_test.c` (`make trouble`) covers every code's layer, the stage machine on a fake clock, the
    recovery and account codes, and the real child against a fixture init script.
  - `geometry_test.c` `error_ux_flows()` adds scenes E1-E14 at all three font sizes, each audited against the round
    glass and checked for Back plus an action. It also covers the reworked A1, A5 and A10-A18 scenes.

## Follow-up: native protocol (v8.8 proposal, for the native owner)

All of this is additive. Advertise it in INFO capabilities so an older UI keeps working. The UI keeps its own clock and
Wi-Fi checks as the fallback.

1. **`recovery.reason`** (capability `recovery_reason:1`). It goes beside `waiting_for_network` and `retry_in_ms`, only
   while `phase:"recovering"`:
   - `"no_network"`: no usable route or operstate (as `waiting_for_network` today);
   - `"clock"`: the wall clock is not trusted yet (TLS validity, or a time before the build date), as native sees it;
   - `"dns"`: resolution failed;
   - `"unreachable"`: TCP or TLS connect failed or timed out;
   - `"rate_limited"`: the final HTTP 429; add `retry_after_ms`;
   - `"server_error"`: 5xx or a malformed reply;
   - `"session_lost"`: the AP session dropped and is re-authenticating;
   - `"unknown"`.

   With it, the UI maps `clock` to T-01, `dns`/`unreachable` to N-01, `rate_limited` to N-02 ("Spotify asked DISC to
   wait. Trying again in N s"), `server_error` to N-03 ("Spotify is having trouble"), and `session_lost` to N-04.
2. **`recovery.attempts`** (u32): failed attempts in this recovery. This lets the UI escalate on attempts as well as on
   time.
3. **`state.reconnecting_reason`**: the same enum, for a track being restored. The UI can then say why in Now Playing.
4. **`playback.failure`** (optional, with `failed`): `"helper"` (the audio helper died or refused), `"decoder"`,
   `"sink"`, `"network"`, `"unavailable"` or `"unknown"`. The UI maps these to P-01..P-04 and can say "DISC's audio
   stopped. Try again" for a helper failure, instead of "Couldn't play this track".
5. **`info.uptime_ms`** and **`info.started_at_boot:bool`**. These let the UI tell a fresh respawn apart (crash
   counting: a respawn within N s of the last one is a crash loop, so suggest Restart DISC at once).
6. **CONTRACT-v8.md, "v8.7 UI side", Fallback.** "If native refuses, the screen says 'Turn DISC off and on again'" is
   superseded. The UI now offers Restart SpotiDisc (this page). Please update that line when the contract is next bumped.

## Follow-up: firmware (for the firmware owner)

1. **A `restart` verb in `S99disc_spotify`.** It does `stop` and `start` under one hold of the control lock, so no other
   start or stop can interleave.
   - If TERM has not retired the recorded owner after the 20 s wait, escalate to KILL. Use the same owner checks
     (`snapshot`: exe -ef, argv and start time) and only for this verb: a hung service is exactly what a user restart is
     for.
   - Print one status line and exit 0 only once the new owner is recorded.
   - The UI already switches to it: it runs `restart` as soon as `S99disc_spotify capabilities` prints `restart` among
     whitespace-separated words, and exits without side effects.
2. **Keep the stop marker from stranding the service.** Today, if `stop` returns `STOP_PENDING`, the marker stays. When
   the hung native exits later, the supervisor stands down, and nothing starts it again until the next boot. `restart`
   (above) must clear the marker on the KILL path. A plain `start` after `STOP_PENDING` should keep waiting for the
   parent rather than fail at 20 s.
3. **Trial health.** A UI-initiated start re-arms the 30 s `disc-update healthy` trial for the first launch, just as boot
   does. Confirm that this is wanted while an update is in trial. If it is not, skip the trial when the start was not
   from rcS (an env flag the UI sets, such as `DISC_SPOTIFY_START=ui`).
4. **Log rotation before a restart** (platform-review P3-2). Keep `native.log.1` so a user restart does not erase the
   evidence of the crash it recovers from.
5. **Optionally, a UI restart path for S-16.** The incident's class of fault is in the UI itself, so restarting the
   service cannot fix it. A supervised UI (respawn on exit) would let the UI offer "Restart SpotiDisc" for S-16 too.
   Until then, S-16 says Restart DISC.

## Not covered yet

- Restart SpotiDisc and every screen here are **host-tested only**. The root session needs to check them on a device:
  - `kill -STOP` the native: S-12, FAILED at 12 s, then Restart SpotiDisc;
  - delete the default route: W-02;
  - boot with no Wi-Fi: W-01, then T-01.

  Record what happens in `docs/DEVICE-LOG.md`.
- The pair-code fetch screen keeps its own backoff and Try again, with no code.
- Lyrics and art failures carry no code.
