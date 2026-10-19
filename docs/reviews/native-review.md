# Native service production-readiness review

Scope: `native/service/src` (about 30.8k lines), the vendored librespot parts it depends on, and
`firmware/init/S99disc_spotify` where it decides failure behaviour. Target: SNOWSKY DISC (X2000
MIPS32r2, 128 MiB RAM, tmpfs `/tmp`, no RTC). Reviewed against `native/CONTRACT-v8.md` (v8.0–v8.6).
This was a source-only review. No source was edited and no device was accessed.

## Method and test run

- Each finding below was checked by reading the cited code. Line numbers refer to the tree as of
  2026-10-19.
- `DISC_SKIP_FETCH=1 scripts/test-native.sh` ran in Docker context `colima-disc-browser` with no
  problems. **Exit 0.**
  - Service: 269 passed, 1 ignored.
  - librespot-audio scratch test: 1 passed.
  - Trust tests: 3 passed.
  - Helper tests, helper self-check, Python volume check and 4 control tests also passed.
  - Console log: `/tmp/native-review-test-console.log` (not in the repo).
- The compiler emits dead-code warnings, listed under P3-M5.

## Systemic context: why many bugs are worse than they look

Four facts combine:

1. **Release builds abort on panic.** `native/Cargo.toml:18` sets `panic = "abort"`.
2. **Any `Err` that reaches the top of the persistent service exits the process.** The path is
   `supervise_epochs` → `main.rs:797-802`, which prints `resident_service_failed` and calls
   `exit(1)`.
3. **Nothing restarts the service.** `firmware/init/S99disc_spotify:2` says "no supervisor or
   automatic restart", and no UI path relaunches it. A grep of `ui/` and `firmware/` found no
   restart caller.
4. **The service is the first OOM victim.** `main.rs:771` writes `oom_score_adj=1000`.

So every "fatal" error class below means **Spotify stays dead until the next reboot**. Most of the
worker's invariant checks are written as `return Err(...)` or `?` inside `worker_cycle`. That turns
a local inconsistency into process death.

---

## P0: likely field outages

### P0-1. A refused saved credential kills the service on every boot

- **Where:** `enrollment.rs:2020` (`Err(error) if context.is_some() => return Err(error)`). The error
  then goes through `run_epoch` and `supervise_epochs` (`enrollment.rs:3945`) to `main.rs:800`.
- **Classification:** only `epoch_recovery::retryable` errors stay in-process
  (`session_recovery.rs:425-427`: `saved_auth_retry && kind ∈ {4,14}`).
  - An AP `LoginFailed` maps to PermissionDenied, kind 7 (`librespot/core/src/connection/mod.rs:52`).
  - The fixture `recovery_fixtures.rs:136,230` explicitly expects this case to end the service
    (kind 16).
- **Failure scenario:**
  1. The user changes their Spotify password, or Spotify revokes the device's reusable
     credentials.
  2. Each boot loads the vault, authenticates, is refused, and exits.
  3. The UI never gets a socket, so it cannot offer Sign out or re-pair. Recovery needs SSH and a
     manual vault delete.
- **Fix:**
  - Treat a permanent credential refusal as an in-process state, for example `phase:"signed_out"`
    with `error:"recovery_required"`. Keep the socket up.
  - Let Logout and Authorize erase the vault and re-pair.
  - Change the fixture to expect that new state.

### P0-2. Common network failures during re-authentication are classified as fatal

The contract (v8.4) says retryable failures include "DNS/no route". Only kinds 4
(DeadlineExceeded) and 14 (Unavailable) are retried, but the vendored code produces other kinds
for ordinary network loss:

**Access point (AP) connection**
- `librespot/core/src/socket.rs:75-83`: `connect_error` keeps the cause's `io::ErrorKind`.
- `error.rs:387-413` then maps those kinds:
  - getaddrinfo failure (Uncategorized), ENETUNREACH, EHOSTUNREACH → `Unknown` (2). The DNS
    fixture uses `NotFound` → 5.
  - ECONNRESET, EPIPE → `Aborted` (10).
  - EOF or invalid data → `FailedPrecondition` (9).
- `session.rs:249-273` tries 6 APs and returns the last error.

**HTTP (client token, Login5)**
- `error.rs:359-366`: a hyper-util legacy error that is not a connect error (for example a reset
  mid-request) → `Unknown` (2).
- `error.rs:343-345`: an incomplete message → `DataLoss` (15).
- `http_client.rs:49-95`, status codes:
  - 502 → `Unknown`
  - 429 → `ResourceExhausted` (8)
  - 504 → 4, which is fine.

**Failure scenario:** on flapping Wi-Fi, the client token succeeds, the route then drops, and the
AP DNS lookup or TCP connect fails with a non-timeout error. The service exits permanently. A
transient 502 from Login5 does the same.

Only the HTTPS connect step (`is_connect` → 14) and the outer 75 s bound are safe.

**Fix:** classify at the service boundary (`main.rs:45-51`, `Failure::core`).
- Treat these as retryable: io kinds NetworkUnreachable, HostUnreachable, ConnectionReset,
  ConnectionAborted, UnexpectedEof; DNS errors; HTTP 5xx and 429; hyper incomplete-message and
  non-connect transport errors.
- Keep only explicit credential refusals terminal, handled as in P0-1.
- Add one fixture per class.

### P0-3. No supervisor amplifies every crash into "dead until reboot"

- **Where:** `firmware/init/S99disc_spotify:2`, `main.rs:771`, `native/Cargo.toml:18`.
- **Failure scenario:** any panic (for example a librespot `.expect`, `println!` hitting EPIPE as in
  P2-9, or an OOM kill under tmpfs spool pressure) ends Spotify for the rest of the boot.
- **Fix:** add a minimal respawn with exponential backoff in S99 (or a tiny parent watchdog). Keep
  the existing owner/PID/socket checks. This is the cheapest mitigation for the whole P0/P1 class.

---

## P1: serious reliability issues

### P1-1. A crash during any vault write permanently blocks sign-in, and the vault is rewritten on every epoch

- **How the vault is written:** `vault.rs:420-469` `publish` creates `.vault-<hex>`. The temp file is
  removed only on an in-process error (`created` flag).
- **How it is checked:** `enrollment.rs:1368-1380` `store_entries` rejects any directory entry other
  than `key.bin` and `credentials.vault`, and requires `nlink == 1`.
- **What a failed check does:** `open_store` fails, which leads to `recovery(..,"restore_failed")`
  (`enrollment.rs:2087`, `2862-2869`). That sets `enrollment_allowed=false` and
  `grant_present=false`.
  - Authorize is then refused with `recovery_required` (`enrollment.rs:1071`).
  - Logout is refused because there is no grant (`enrollment.rs:980-985`).
  - There is no in-band way out. The fixture at `vault.rs:792-793` deliberately checks that this
    case fails closed.
- **Exposure:**
  - `enrollment.rs:2044` saves the vault after **every** successful authentication, including
    every Wi-Fi recovery epoch. So the crash window recurs on each boot and each reconnect.
  - Power loss, a hard reset or an OOM kill during that window leaves an orphaned temp file.
  - On the `key.bin` path, `linkat` followed by a failed `unlinkat` (`vault.rs:444-457`) leaves
    `nlink=2`.
- **Fix:**
  - At open, while holding the flock, delete stale owned 0600 `.vault-*` files and repair a
    `nlink=2` key.
  - Skip the save when the returned reusable credentials equal the stored ones.
  - Allow Logout/erase from the `vault_failed` and `restore_failed` states.

### P1-2. After one helper fault, Spotify audio can stay unavailable until the service restarts

- **Where:** `managed_audio_recovery.rs:68-75`, `:93-94`, `:22-28`; `managed_audio.rs:161-166`.
- **What happens:**
  - After a helper fault, the helper may be respawned only if `retired_for_retry()` holds. That
    requires the child to be reaped, both pipes at EOF, **and** the socket path to be gone.
  - Otherwise `held=true`. It is never cleared, so every later `ensure_available()` returns false.
  - A spawn error also sets `held=true` (line 94).
  - The helper unlinks `audio.sock` only on a graceful exit (`helper/src/bridge.rs:631-635`).
  - `Owner::spawn` refuses an existing path (`managed_audio.rs:163-166`).
- **Failure scenario:** the helper is killed after the 5 s TERM grace, crashes on a signal, or is
  OOM-killed mid-track. The socket stays behind, and every later Select or restore reports audio
  unavailable until the device reboots.
- **Fix:**
  - Record the socket's (dev, ino) from LISTENING. After a confirmed reap of that exact child,
    unlink the path if it still matches.
  - Replace the permanent `held` latch with a bounded backoff and retry budget, and expose a
    distinct public error.

### P1-3. Helper or output failure at session invalidation exits the service

- **Where:** `enrollment.rs:2786`:
  `if invalidated && output_failed { return Err(Failure::new("session_recovery_helper",13)); }`
- **What also exits:**
  - The `close_invalidated` 5 s timeout and the `finish_close` 15 s timeout
    (`resident_player.rs:826`, `:888-891`) go through `cleanup?` (`enrollment.rs:2811`).
  - So does the `!join_complete || sink_running` snapshot check (`:2795-2799`).
- **Failure scenario:**
  1. A Wi-Fi stall starves the spool.
  2. The helper hits its 10 s stream-idle limit and the sink fails.
  3. About 80 s later the AP keepalive invalidates the session (see P2-2).
  4. Instead of showing `playback_failed` and recovering, the process exits. This is the most
     likely path through the v8.4 "Wi-Fi resume" feature on real hardware.
- **Fix:** on invalidation, retire the failed Player, surface `playback_failed`, and continue the
  epoch handoff. Exit only for genuine custody uncertainty, and then rely on P0-3.

### P1-4. Unbounded thread joins on the single runtime thread can freeze the whole service

- **Where:**
  - `startup.rs:54-61` builds a **current-thread** runtime.
  - `ClosingOwner::drop` calls `cleanup.join()` (`native_player.rs:722-731`).
  - librespot `Player::drop` calls `handle.join()` (`playback/src/player.rs:975-985`).
  - `ResidentPlayer::drop` runs both (`resident_player.rs:896-903`).
- **Failure scenario:**
  1. `finish_close` gives up after 15 s with `playback_cleanup` and keeps the handle
     (`resident_player.rs:888-891`, comment: "Its Drop joins, never detaches").
  2. The caller drops it on the runtime thread (`enrollment.rs:2646` via `?`, `2785`, `2811`).
  3. If the Player or loader thread is stuck in a blocking read or syscall, the join never returns.
  4. The catalog socket stops answering and SIGTERM (a Tokio signal) is never processed.
  5. S99 stop ends in `STOP_PENDING` and never sends KILL.
- **Fix:** move pending `ClosingOwner`/Player values to a dedicated reaper thread (keep custody of
  the session). Add a runtime-liveness watchdog that self-terminates when the main loop has not
  ticked for N seconds; P0-3 then restarts it.

### P1-5. Any `accept()` error on `catalog.sock` ends the process

- **Where:** `enrollment.rs:4037-4043`. Any `Err` sets `transport_failure` and stops the epoch, then
  `:4049` returns `Err`, and `main.rs:800` exits. The same pattern is in `run_inner` (`:3048`).
- **Failure scenario:** EMFILE, ENFILE, ENOMEM, ENOBUFS or ECONNABORTED under memory pressure on a
  128 MiB device. These are all transient.
- **Fix:** log, sleep about 100 ms, and keep accepting. Count consecutive failures before giving up.
  Treat only a closed or invalid listener as fatal.

### P1-6. Logout racing a queued Save (Like) exits the service

- **Where:** `enrollment.rs:2248-2249`. When `work` is `Select` or `Catalog`, Logout requires
  `jobs.try_recv()` to return one of `Select|QueueStep|Search|Collection|LibraryProbe|Library|Page`.
  Anything else returns `Err(resident_playback,13)`.
- **Why it is reachable:**
  - `queue_actor.rs:147-148` queues `Job::Save` with `work=WorkKind::Catalog`.
  - Logout admission (`enrollment.rs:987-993`) does not refuse while `work` is `Catalog`.
  - The worker's biased `select!` takes `playback_controls` (Logout) before `jobs`.
  - So a Save still sitting in the channel when Logout arrives kills the process.
- **Related:** the Stop and Select invariant check at `:2259` has the same "unexpected job means
  exit" shape.
- **Fix:** drain or cancel whatever job is queued. Never return `Err` for an unexpected variant;
  log a diagnostic and continue. Add `Job::Save` to the list now, and add a regression test.

---

## P2: moderate

### P2-1. After a latched failure, the decoder runs unthrottled, and a late seek re-admits PCM

- **Where:** `resident_player.rs:263-278` (`latch_failure` calls `output.interrupt()` only),
  `native_player.rs:116-127`, `native_player.rs:268-272` (`write_packet` returns `Ok(())` while
  `admission_interrupted`), and `native_player.rs:138-145` (`seek_flushed` clears
  `admission_interrupted` unconditionally).
- **Failure scenario:**
  - After a seek or `wait_for` timeout latches failure, the Player thread keeps decoding the rest
    of the spooled track at full CPU speed, discarding every packet.
  - A seek acknowledged after its 10 s failure latch clears the interrupt and resumes audio until
    the next `refresh()` latches failure again.
- **Fix:**
  - On the first latch, also issue a native Player `stop()`, or block `write_packet` on the
    condvar while interrupted.
  - Make `seek_flushed` refuse to clear the interrupt when the model has failed.

### P2-2. Wi-Fi loss is detected only by AP keepalive, which can take up to 80 s

- **Where:** `librespot/core/src/session.rs:718-721` (80 s ping timeout; 60 s pong delay plus 20 s
  ack). The route and operstate sampling in `session_recovery.rs:433+` runs only while a backoff
  sleeps. The epoch monitor (`enrollment.rs:4012-4016`) only checks `is_invalid()`.
- **Effect:**
  - "Reconnecting…" appears 1–2 minutes late.
  - The spool drains meanwhile, which feeds P1-3.
  - The two-minute auto-play window in the contract is measured from detection, not from the
    actual outage.
- **Fix:** in the existing 1 s monitor, cheaply read operstate while signed in. When it stays
  `dormant` or `down` for a few seconds, enter reconnecting early or shorten the keepalive
  deadline.

### P2-3. HTTP client: no connect timeout or keepalive, unbounded 429 retries, TLS store rebuilt every attempt

- **No timeouts:** `librespot/core/src/http_client.rs:205-211` uses a plain `HttpConnector::new()`.
  There is no `set_connect_timeout`, no TCP keepalive and no pool idle timeout. The AP socket sets
  5 s (`socket.rs:11,30`), but HTTPS calls fall back to the kernel SYN timeout (about 127 s). Only
  the callers' outer bounds cut them, and each new caller must remember to add one (see P3-M3).
- **429 retries:** `http_client.rs:249-259` sleeps and retries on 429 with a Retry-After of 10 s or
  less, with no attempt cap.
- **TLS rebuild:** `enrollment.rs:1533` calls `disc_trust::production_connector()` on every
  recovery attempt. That re-parses the CA bundle and builds a new OpenSSL store every 1–30 s
  backoff cycle, which is CPU and heap churn on MIPS.
- **Fix:** set a 5 s connect timeout, keepalive and pool idle timeout; cap 429 retries at about 2;
  build the TLS connector once and clone it.

### P2-4. Catalog Previous beyond the checkpoint ring replays from the root, with no overall deadline

- **Where:** `catalog_paging.rs:376-391`. The loop `for skipped in 0..offset` is followed by
  `pager.history.clear()`.
- **Deadlines:** each fetch has 10 s (`:282`), but there is no total. `authenticated_budget` is
  `None` when persistent (`enrollment.rs:3858-3863`).
- **Failure scenario:**
  1. The user is in Liked Songs at offset 1000. Each Previous press replays every continuation page
     from the root.
  2. The replay then clears the ring, so the next Previous replays again. Walking back costs
     O(n²) requests.
  3. On slow Wi-Fi the actor stays busy for minutes and all navigation is refused meanwhile.
- **Fix:** wrap `window()` in a 30 s total deadline, like the library browser. During replay, keep
  checkpoints for the last `HISTORY` windows before the target.

### P2-5. Device-code pairing aborts on any single transient poll failure

- **Where:** `flow.rs:126-131` (`timeout_at(...)…??`) and `flow.rs:141-143` (any status other than
  200 or 400 is fatal).
- **Failure scenario:** one Wi-Fi blip, a 10 s request timeout, a 5xx, or a TLS failure before NTP
  sets the clock ends the pairing. That can happen at any point in the 240 s window, and the user
  must start over with a new code.
- **Fix:** keep polling on transport, timeout and 5xx errors until the deadline, with the existing
  interval. Fail only on terminal OAuth errors (`expired_token`, `access_denied`).

### P2-6. Seek and position restore re-read the whole Ogg prefix from the beginning

- **Where:** `third_party/symphonia-format-ogg/src/strict.rs:378-404` re-reads and CRC-checks every
  page from the beginning of the stream (BOS) up to the target, through a blocking `AudioFile`.
  Seek has a 10 s bound and latches failure on timeout (`resident_player.rs:786-794`). Restore at a
  position uses the same path (`player.rs:2458-2464`).
- **Failure scenario:** soon after track start on slow Wi-Fi, or right after recovery with an empty
  spool, a seek to minute 9 needs most of the file downloaded first. The result is
  `playback_failed`, and each seek costs CPU proportional to the prefix.
- **Fix:** keep a bounded index of verified pages (granule to offset) and replay from the nearest
  one. Or scale the deadline to the bytes still missing, and report a timeout as
  `seek_unavailable` without latching failure.

### P2-7. Startup refuses permanently if the kernel RNG is not ready within 2 s

- **Where:** `entropy_ready.rs:5` (`MAX_WAIT = 2 s`); `main.rs:430-435` (`STARTUP_REFUSED`, `exit(1)`).
- **Failure scenario:** on a board with no hardware RNG, crng may not be initialised about 10 s
  after power-on. Spotify then does not start for that boot. The device's actual timing has not
  been measured.
- **Fix:** wait longer with a bounded backoff (for example 60 s), staying cancellable by signals,
  or let S99 retry (P0-3).

### P2-8. The search body cap is 1 MiB, against the contract's 64 KiB provider-body limit

- **Where:** `discovery.rs:14` (`SEARCH_BODY = 1024*1024`), `:152-153`. `Limited::collect()` followed
  by `to_bytes()` can briefly hold both the chunk list and a contiguous copy, about 2 MiB.
- **Failure scenario:** heap spikes on a 128 MiB device that also hosts up to 48 MiB of tmpfs spool.
  This contradicts `CONTRACT-v8.md:57`.
- **Fix:** measure real `searchDesktop` replies, cap at about 256 KiB, and update the contract.

### P2-9. stdout and stderr: EPIPE aborts the process, and a full pipe blocks the runtime

- **Where:** `println!` is used in `authenticate_named` (`main.rs:173,186,213`), on every recovery
  attempt, in `playback.rs:65,131,343,412,418,434`, and in librespot (`connection/mod.rs:61`,
  `login5.rs:102`, `audio/src/fetch/mod.rs:755`). stdout goes to the S99 FIFO reader shell loop.
- **Failure scenario:**
  - If that reader dies, `println!` panics on EPIPE, which aborts the process (Rust ignores
    SIGPIPE).
  - If the reader stalls, the 64 KiB pipe fills and blocks the only runtime thread.
- **Fix:** use a non-panicking, drop-on-full logger, for example `let _ = writeln!(...)` on a
  non-blocking fd, as `playback_failure_diagnostic` already does.

### P2-10. Artist pages fail outright for large artists instead of truncating

- **Where:** `discovery.rs:321-323` and `:337-339` return `Err(limit())` at 256 top tracks or
  albums. The ARTIST_V4 body is capped at `metadata_limit(1)` = 64 KiB (`discovery.rs:272`,
  `library_browser.rs:605-608`).
- **Failure scenario:** for an artist with more than 256 album, single and compilation entities, or
  a metadata body over 64 KiB, the whole artist view fails with `library_limit`. Real body sizes
  have not been measured live.
- **Fix:** truncate at 256 instead of erroring, and give ARTIST_V4 its own cap.

### P2-11. Logout erase and cleanup failures are fatal

- **Where:** `enrollment.rs:2661-2671` (erase uncertain → `Err(enrollment_vault)`), then
  `:2754-2758`, where Logout, Select, Pause, Resume and Stop errors on this branch
  `return Err(error)`. The same pattern is at `:2203` and `:2833`.
- **Failure scenario:** an EIO or a slow unlink on UBIFS while the user taps Sign out exits the
  service.
- **Fix:** surface a `logout_failed` state and keep serving. The user can retry, which is safe
  because the erase is idempotent.

### P2-12. Invariant checks in `worker_cycle` are written as process-fatal returns

- **Where (examples beyond P1-6):**
  - `enrollment.rs:2682` (`library_result_current(&status, library)?`)
  - `:2697-2700` (`catalog_page_stale` → `return Err`)
  - `:2684`, `:2701` (`pending_*.take().ok_or_else(...)?`)
  - `:2647-2648`
- **Assessment:** I did not find a concrete trigger for the stale-result checks; the busy gating
  appears to prevent one today. But any future admission change turns a stale catalog result into
  a dead service.
- **Fix:** handle stale results and broken invariants locally: drop the result, log
  `disc_invariant_v1`, and reset the work state. Keep `Err` only for credential and custody
  failures.

---

## P3: minor, performance and hygiene

### Performance and memory

- **P3-1. The Player runs its own multi-thread Tokio runtime.**
  - Where: `playback/src/player.rs:760` (`Runtime::new().expect(...)`).
  - Each Player, which is rebuilt every recovery epoch, gets one worker per core plus a blocking
    pool. `expect` aborts if thread creation fails under memory pressure.
  - Fix: use `Builder::new_multi_thread().worker_threads(1)` and handle the error.
- **P3-2. Every decoded packet allocates and copies about 64 KiB.**
  - Where: `decoder/symphonia_decoder.rs:511` (`samples().to_vec()`).
  - Fix: reuse a buffer, or convert to s16 earlier.
- **P3-3. One helper round-trip per 4 KiB DATA chunk, about 43 per second.**
  - Where: `audio_transport.rs:19,191`; `native_player.rs:316-354`. Each costs poll, sendmsg, poll,
    recv and two mutex locks.
  - Fix: allow a 16 KiB payload or one in-flight ACK in the next DSCP revision. Measure on the
    device first.
- **P3-4. Short polling timers.**
  - `resident_player.rs:870-893`: `finish_close` polls every 5 ms for up to 15 s.
  - `enrollment.rs:2127,2181`: restore polls every 20 ms while a resume is pending.
  - `playback.rs:655-672`: 20 ms polling in the qualification probe.
  - Idle 1 Hz ticks: epoch monitor (`enrollment.rs:3995`), natural-progression fallback
    (`:1820-1823`), helper identity audit (`managed_audio_recovery.rs:104`).
  - Fix: replace the polling with oneshot, Notify or watch signalling.
- **P3-5. The spool of a finished track stays alive.**
  - Where: `player.rs:1154-1158`. `EndOfTrack` keeps `loaded_track`, so its RAM spool (up to
    32 MiB of tmpfs) lives until the next Stop or Load.
  - This matters only when the queue is disabled or progression is skipped (`queue_actor.rs:259`
    stops first).
- **P3-6. Every library navigation deep-clones the Browser.**
  - Where: `library_browser.rs:822-825` (`prior.cloned()`), with `:857-858`. Up to 5 parent frames
    are copied, each with up to 64 cursors and pending entries.
  - Fix: take ownership with `Option::take` instead of cloning.
- **P3-7. Pager clones are heavier than needed.**
  - Where: `catalog_paging.rs:367,376,392`, and `queue_snapshot` at `:126` clones history and then
    clears it.
  - Fix: use `mem::take`.
- **P3-8. Allocations inside hot loops.**
  - `catalog_paging.rs:268`: `session.username()` (an RwLock read plus a String clone) runs on every
    `Cursor::take`.
  - `library_filter.rs:129-131`: two `to_lowercase` allocations per row per query.
  - Fix: check the username once per fetch, and compare with ASCII case folding in place.
- **P3-9. Lazy TTL eviction.**
  - Where: `library_filter.rs:29`. The 0.5–1 MB Liked filter snapshot is evicted only by the next
    browser operation.
  - Fix: also evict when playback goes idle or on a timer.

### Connectivity and correctness

- **P3-10. Token expiry uses the wall clock.**
  - Where: `librespot/core/src/token.rs:117-124`. Token expiry is judged with `SystemTime`, and
    rate-limit headers use the wall clock (`http_client.rs:336-351`).
  - A backward NTP step makes an expired token look valid, which causes 401s.
  - Fix: store an `Instant` deadline.
- **P3-11. A Select refused as busy still mutates state.**
  - Where: `enrollment.rs:1171`. It calls `select_admitted()` and clears `last_active` before
    `jobs.try_send` at `:1204`.
  - The busy gate makes this unlikely today, but the order contradicts "refusal does not
    acknowledge a mutation".
- **P3-12. Extra connections are dropped silently.**
  - Where: `enrollment.rs:4032-4036`. Connections beyond 4 concurrent handlers are accepted and
    dropped.
  - Fix: stop polling `accept()` while saturated, so clients wait in the backlog.
- **P3-13. Dropping the helper Owner can leave a zombie.**
  - Where: `managed_audio.rs:405-413`. `kill()` is followed by a single non-blocking `try_wait()`.
- **P3-14. `validate()`-dependent unwraps.**
  - Where: `lyrics_seek.rs:18,28` (`request.offset.unwrap()`, `request.position_ms.unwrap()`).
  - Safe only while `validate()` stays exact; under `panic=abort`, a regression crashes the service.
  - Fix: use `ok_or("invalid_parameters")`.
- **P3-15. Queue progression stops at runs of non-track items.**
  - Where: `library_browser.rs:725` (`SCANS=2`); `queue_provider.rs:79` (`queue_empty_page`).
  - A playlist with 40 or more consecutive episodes or local files gives an empty, non-terminal
    window. The queue then reports `queue_unavailable` even though playable tracks follow.
- **P3-16. The AP send queue is unbounded.**
  - Where: `librespot/core/src/session.rs:298`. `tx_connection` grows while TCP is stalled, until
    invalidation. It is small in practice.

### Maintainability

- **P3-M1. Giant files and functions.**
  - `enrollment.rs` is 4,314 lines. `worker_cycle` alone runs from `:1917` to `:2859`, about 940
    lines with deeply nested `select!` and fixture branches.
  - Other large files: `native_player.rs` 1,356; `controller.rs` 1,355; `playback.rs` 1,298;
    `resident_player.rs` 1,223; `session_recovery.rs` 1,201.
  - 69 lines exceed 200 characters and 10 exceed 400.
  - Suggested split: `ipc/{request,dispatch,socket}`, `auth`, `vault_store`,
    `worker/{restore,jobs,logout}`, `supervisor`.
- **P3-M2. Fixture and qualification code ships in the production binary.**
  - Main.rs has 58 `--fixture-*` and `--qualification-*` mode strings.
  - `main.rs:5-6,10,17` declare `completion_fixtures`, `strict_ogg_fixtures`, `entropy_fixtures` and
    `pcm_conversion_fixtures` with no `cfg`.
  - Production fixture code also lives in `native_player.rs:734+`, `catalog.rs:670-~1080`,
    `catalog_paging.rs:455-643` and `enrollment.rs:3177-3855`.
  - Production paths poll fixture hooks, for example `fixture_accept_error` in every accept
    (`enrollment.rs:4026-4029`) and `kill(getpid(),SIGTERM)` in the erase closure (`:2827`).
  - `service.rs` (852 lines) and `persistence.rs` are reachable only through qualification modes,
    and `service.rs` duplicates `State` and the socket handler.
  - Fix: gate them behind `cfg(any(test, feature="qualification"))`.
- **P3-M3. Duplicated logic.**
  - HTTP request plumbing (token, client token, builder, status check, `Limited` collect) exists in
    five copies: `catalog.rs:424-478`, `discovery.rs:129-154`, `metadata_wire.rs:295-343`,
    `flow.rs:284-316` and `account.rs:59`. Timeouts live in the callers.
  - Extended-metadata request and validation code is triplicated (`catalog.rs:279/314`,
    `library_browser.rs:418/445`, `discovery.rs:255/271`).
  - Query validation exists four times (`catalog.rs:635`, `catalog_paging.rs:18`,
    `library_browser.rs:803`, `library_filter.rs:122`).
  - The pairing poll loop exists twice (`flow.rs:102`, `:361`).
  - The logout/erase sequence exists three times (`enrollment.rs:2641-2672`, `2818-2844`,
    `3949-3956`).
  - Fix: one bounded HTTP helper that takes a mandatory deadline.
- **P3-M4. Module layout hides boundaries.**
  - `#[path]` aliasing (`catalog.rs:2-13`, `enrollment.rs:30-40`) and
    `include!("discovery_http_fixtures.rs")` (`catalog_paging.rs:654-655`) make the file layout
    misleading and remove privacy boundaries. For example, `queue.rs` is compiled as
    `enrollment::queue_actor::model`.
- **P3-M5. Dead code, as reported by the compiler during the test build.**
  - `controller::Phase::{Stopping,Closing}` are never constructed.
  - `flow` `remaining_ms` is never used.
  - Fields `search` and `collection` are never read.
  - `enqueue_completion_reuse_fixture` and `select` are never used.
  - Unused `play_request_id` and `track_id`.
  - Also dead by inspection: in `dispatch`, the Pause/Resume/Stop/Logout block at `:970-1047`
    always returns, so `Job::Pause/Resume/Stop` are never built.
- **P3-M6. Test coverage gaps.**
  - `vault.rs`, `controller.rs`, `flow.rs`, `persistence.rs` and `account.rs` contain **zero**
    `#[test]` functions.
  - Their checks run only through binary modes (`vault::fixture` at `main.rs:244`,
    `flow::fixture_parser_checks` at `:283`, `controller::fixture_checks` at `:825`), which
    `scripts/test-native.sh` never runs.
  - So the vault crash-safety logic (P1-1) and the OAuth poll classification (P2-5) are not
    covered by CI.
  - Missing fixtures: error kinds 2, 8, 9, 10 and 15 during saved auth (P0-2); an accept error that
    should stay alive (P1-5); Logout with a queued Save (P1-6).

---

## Checked and found OK

- **IPC limits:**
  - 511-byte request limit enforced (`request_line`, `enrollment.rs:1263-1275`).
  - 750 ms whole-exchange timeout.
  - Oversized responses close the connection rather than truncate (`:1296`).
  - SO_PEERCRED same-UID check.
  - Stale socket cleaned at startup.
- **Locks:**
  - No std `MutexGuard` is held across `.await` in non-test code.
  - Production locks use `unwrap_or_else(into_inner)`. Bare `.lock().unwrap()` appears only in
    tests, and poisoning is moot under `panic=abort`.
  - Lock order is consistent (state, then intent/resume, then counts; model, then output).
- **Bounds match the contract:**
  - 32-entry MRU (`queue_actor.rs:343-347`).
  - 73-row queue metadata cache (`queue_provider.rs:113`).
  - 53-occurrence queue window.
  - 5 parent frames.
  - 64-entry owner LRU with 8 lookups.
  - 2,000 / 500 / 500 scan rows and 200 matches.
  - 384 KiB art cache.
  - 512 lyric lines and a 64 KiB lyrics body.
  - Body caps are enforced while streaming (`Limited`) on every HTTP path.
- **Network timeouts:**
  - Browser: 10 s per request, 30 s total.
  - Filter: 30 s total, 1 s per owner lookup.
  - Radio and queue: 10 s / 30 s.
  - Collection: 5 s contains, 10 s save.
  - Art: 5 s. Lyrics: 10 s.
  - AP: 5 s connect plus handshake.
  - Saved auth: 75 s.
  - Vault I/O: `spawn_blocking` with a 10 s observation, never detached.
- **Audio spool (`audio/src/scratch.rs`):**
  - Tmpfs-only, private, flocked, unlinked before allocation.
  - At most 32 MiB per file and 48 MiB total, with at least 20 MiB MemAvailable required.
  - Stale files cleaned at startup.
  - Fetch queue bounded to 4 x 64 KiB frames.
- **Helper IPC:** every exchange has a deadline (750 ms; 5 s for START), uses
  MSG_DONTWAIT/NOSIGNAL, and checks peer and path identity.
- **Clocks:**
  - Wi-Fi resume deadlines and filter TTLs use monotonic `tokio::time::Instant`.
  - The clock-step detector compares wall and monotonic time with a 30 s threshold.
  - TLS failures before NTP map to kind 14 and are retried.
- **64-bit atomics:** `AtomicU64` appears only in tests; the playback mixer uses `portable_atomic`.
- **Recovery backoff:** 1 s doubling to 30 s, with network and clock early wake and `recovery_retry`.
  This is correct per v8.6.
- **Vault cryptography:**
  - AES-256-GCM with header AAD and strict sizes.
  - Temp file, fsync, rename and directory fsync.
  - Payloads are zeroized.
  - The crash-orphan handling is the gap (P1-1).
