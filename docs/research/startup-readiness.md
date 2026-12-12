# Riffnook startup readiness

Updated 12 December 2026 for [#21](https://github.com/ParthJadhav/disc-spotify/issues/21)
and the profiling reference [#57](https://github.com/ParthJadhav/disc-spotify/issues/57).
The test DISC did not respond to SSH. All new results are from the host.
No firmware was flashed. See also the [paging and artwork measurements](browsing-costs.md).

## Evidence and limits

The historical [device log](../DEVICE-LOG.md) records two cold-boot observations:
the earlier client took about two minutes to sign in; the 18 October candidate
linked Wi-Fi at 43.9 s, stepped its clock at about 69 s, and signed in at 71.8 s.
These are measurements of those recorded builds, not of this patch or the
user's current boot. They already show that the previous route/clock backoff
wake removed much of the old delay. They do not establish another 75 s delay
on the current device.

Issue #57 records about 24 s of mq_ui worker CPU across the first three minutes
after a **UI hot restart**, including navigation and full-circle artwork. It was
closed on GitHub by the time of this investigation. The local packaging report
still calls it open; that status text is historical. The CPU observation does
not identify a cold-boot bottleneck or establish whether artwork, thumbnails,
or transitions caused the work. No UI profiler was run here.

| Finding | Evidence and meaning |
|---|---|
| Association, DHCP/default route, and a plausible wall clock precede Spotify access | Required by the current network/TLS path. The exact 43.9 s / 25 s waits are historical stock behavior, not inevitable minimums. |
| No RTC; boot wall time is 2020-03-01 until stock NTP | Device facts and prior log. Native checks the reproducible build epoch (2025-01-01 fallback). Passing this floor is not proof of NTP synchronization or Internet access. |
| Backoff already wakes on network availability and clock steps greater than 30 s | Source and existing fake-clock tests. Polling during backoff is once per second; a provider Retry-After floor still applies. |
| A saved-login exchange could start with no usable route or an unset clock | Reproduced at the synthetic authentication boundary. Before the fix, the new regression entered authentication instead of deferring. The real exchange has a 75 s outer bound; an exchange already running does not receive the backoff wake. Whether it actually stalls that long on hardware is unmeasured. |
| UI artwork work may compete for CPU during startup/navigation | Historical #57 observation; attribution and effect on sign-in are suspected, unprofiled. |
| Helper listening is separate from Spotify sign-in and audibility | Source. A helper failure does not prevent auth/catalog availability. No new helper, receiver or audio claim follows from native readiness. |

## Startup path

1. Stock SysV startup reaches `S97diskos_install` before `S98FIIO` launches the
   stock processes/UI. S97 verifies and selects the boot's UI/runtime and
   publishes readiness. Its installation/update checks are safety gates.
2. `S99disc_spotify` requires that selection, prepares private storage and tmpfs
   scratch, enables shipping art/queue features, mounts the mqueue view if
   needed, and observes the two existing stock queues for at most 20 s. Queue
   appearance proves neither a stock reader nor receiver readiness. If that
   deadline expires, init fails before the native respawn watcher is started;
   whether this occurs on a slow cold boot needs measurement.
3. The init watcher launches native under exact PID/start-time/executable/argv
   custody and respawns unexpected exits with a capped 1-to-30 s backoff. The
   30 s update-health task is background work, not a startup sleep. Init's
   `STARTED_OWNED_ONLY` proves process ownership only.
4. Native waits for Linux RNG initialization before creating Tokio or security
   owners: at most 60 s, cancellable and fail closed. The resident service then
   owns runtime/socket paths. Each epoch binds catalog IPC before saved-login
   work; `resident_service_ready` means that socket is ready, not signed in.
5. In parallel, the managed audio task starts one owned helper. It allows 5 s
   for a valid listening report with initialized entropy and an identity-checked
   socket. It does not hold up authentication. Select/restore admission still
   requires helper availability and the existing bounded retry path (6 s caller
   wait); receiver handoff and audio acknowledgments happen later.
6. The actor opens the vault without publishing its contents. A saved grant
   enters `recovering`. Authentication obtains a client token, connects and
   authenticates the access point, then obtains Login5 credentials. The whole
   exchange remains bounded by 75 s, with owned-session cleanup on failure or
   cancellation. The production TLS connector and certificate checks are
   unchanged. Without a saved grant, normal signed-out enrollment remains
   separate.
7. Successful matching authentication and vault reconciliation expose the grant
   and catalog. A new catalog query, track metadata/key/file preparation,
   decoder startup, helper and stock receiver are still required before sound.
   None of the earlier readiness events proves audible playback.

Relevant source: `firmware/init/S97diskos_install`, `S99disc_spotify`,
`native/service/src/{startup,entropy_ready,service_config,enrollment,session_recovery,managed_audio,managed_audio_recovery}.rs`
and `main.rs::authenticate_named`. UI context was read in
`ui/catalog_ipc.c`, `ui/spotify_catalog.c`, and [ERROR-UX.md](../ERROR-UX.md).

## Removed work and preserved bounds

`Context::authenticate` now checks the existing route/operstate decision and
clock floor before constructing a Session/TLS connector or cloning reusable
credentials. While either is unavailable, the actor keeps the current
socket and saved credentials and reports `no_network` or `clock`. The first
automatic recheck waits 1–1000 ms at random, then checks repeat once a second.
This avoids replacing the socket and losing UI requests while waiting for
local prerequisites. Retry wakes the check immediately. Logout, local cancellation
and shutdown interrupt the wait. Blank or truncated route lines are skipped.

When both prerequisites are ready there is no extra sleep. Only successful
authentication can establish the grant. Saved auth keeps its existing unbounded
recovery policy, capped jittered backoff, provider floor, interruptible logout
and shutdown, and bounded individual exchanges. Playback restoration still has
its separate retry/deadline limits. TLS still decides certificate validity.
Wi-Fi or clock changes immediately after admission can still cause an exchange
to fail or spend its existing timeout; this patch does not cancel in-flight
authentication on a readiness change.

Admission deliberately uses the DISC's existing IPv4-default-route policy.
IPv6-only networks or hosts where procfs cannot be read are not qualified by
this change; they are not inferred ready from a successful Wi-Fi association.

Host regressions cover network-before-clock precedence, no authentication/session
creation while prerequisites fail, retention of the synthetic reusable grant,
admission after both become usable, NTP wake with a preserved Retry-After floor,
and the real epoch recovery path waking after dormant Wi-Fi returns. Existing
tests cover unchanged backoff, cancellation, refusal and diagnostic fixtures.
These tests replace network and wall-time inputs; they are not a real Spotify
login or hardware timing measurement.

## Startup feedback

No protocol extension is needed. Keep v8.8 INFO discovery and request-local
`STATUS {"v":8,"command":"status","detail":1}` (with `auth_reason:1` when
advertised). Default STATUS and strict-parser fixture shapes remain unchanged.

| Observation | Safe UI interpretation |
|---|---|
| Socket absent before native admission | Service startup/unavailability; native cannot describe pre-runtime entropy or init work yet. |
| `recovering`, `recovery.reason:no_network` | Native has no usable default-route interface. A route and carrier alone do not establish Wi-Fi: wlan0 may be `dormant`. |
| `recovering`, `recovery.reason:clock` | Clock is below the build floor, or the last failure identified certificate time. Say the clock is being set/checking time; do not claim NTP has completed. |
| `recovering`, `retry_in_ms > 0` | Native is waiting for a local recheck or provider retry. The countdown is live and `retry_after_ms` is the provider floor, not another countdown. |
| `recovering`, `retry_in_ms == 0`, usable local link/clock | Connecting/authenticating or short filesystem reconciliation. The last failure reason may remain until success; this field is not a precise authentication substage. |
| Grant present and no recovery | Native accepted saved sign-in; playback/helper/stock receiver readiness remains separate. |
| `signed_out` with opted-in `auth_reason` | Explicit account refusal, distinct from network or clock recovery. |

`recovery.attempts` counts failed authentication attempts and resets after
successful authentication. Local readiness checks leave the count alone. `waiting_for_network` is the last recovery observation;
diagnostic `reason` prioritizes current network/clock conditions. `uptime_ms`
is process monotonic uptime, not physical boot time. Keep fallback local
link/wall-time checks for old native builds. Existing detail fixture tests
still exercise every reason and request-local opt-in.

The **physically circular 360×360** display requires
touch targets at least 36 px, with at least 8 px glass-edge clearance, and text
at least 6 px from the edge. This patch provides no new UI layout.

If the clock becomes plausible, the next attempt shows “Connecting to Spotify”.
If the certificate-time failure persists, the clock guidance stays visible
across retries. Losing Wi-Fi takes precedence.

The host tests use controlled clocks, synthetic sessions and a private socket.
The standalone `--fixture-session-recovery` entrypoint passed 15 scenarios
and 111 checks, including three additional consecutive runs. The synthetic
audio helper waits for an actual interruption before acknowledging pending
audio. The failed-player case checks for a disconnect and zero accepted samples.
The MIPS component checks passed under QEMU, including 2,495 helper self-checks
and 53 decoder checks. These checks do not run the resident service on the DISC.

The long outage case checks that simulated authentication starts only after
both local conditions recover. The socket test also checks playback restoration
and the one-second backoff ceiling after a network wake.

## Startup and shutdown under contention

The S99 queue wait can take 20 seconds while the stop command allows 10
seconds to get the control lock. In the simulated shutdown case, the original
wait consumed all 20 seconds or continued toward launch when the queues
appeared. The queue wait now yields when it sees Stop. Stop uses a nonempty
marker while waiting for the lock and restores it during retries. A slow
restart also checks for a waiting stop before relaunching. A concurrent start can then release the lock instead of waiting for
a child that Stop has yet to signal. Once Stop holds the lock it validates
and clears the marker contents, keeping the file present through shutdown
so the watcher cannot relaunch the child.

The log reader now caps each write directly with the shell's built-in printf.
In an isolated test of the shipping function with V2.57 BusyBox under
qemu-mipsel, median elapsed time fell from 764.3 to 60.1 ms over three runs
per version. The input had 512 synthetic status lines, one 8 KiB line and
a final line without a newline. Both versions wrote the same 33,797 bytes.
Separate tests covered truncation at 2,048 bytes and rotation after 65,536
bytes. The container had one CPU and 128 MiB of RAM. Emulation can amplify
subprocess costs. This measures the log reader alone and gives no estimate
of time to sound on a DISC.

## Hardware procedure for the coordinating owner

Do not treat this checklist as an executed device check. Use a separately
authorized cold boot on the owner's test DISC with a saved login; do not flash
for this task. Record native/helper/UI hashes and the boot base first. Never
export credentials, vault data, account contents, tokens or device captures
into Git or Markdown. Save only allowlisted timings, fixed enum/boolean fields
and hashes in the device log.

1. Sample `/proc/uptime`, an unset-clock boolean, wlan0 operstate and default
   route presence once per second, starting as early as authorized observation
   permits. Late SSH availability misses earlier events; mark those unknown.
   Use device monotonic uptime for intervals across the NTP wall-clock step.
2. Record stock queue appearance, native ownership, catalog socket availability,
   helper listening observation, association, route availability, clock-floor
   crossing and grant availability as separate timestamps. Inspect only fixed
   readiness/event fields; do not dump arbitrary logs or account state. A
   floor crossing is a clock observation, not NTP provenance.
3. Poll existing INFO/STATUS at most once per second; retain only protocol
   version, capability flags, uptime, grant/busy/phase, recovery reason/attempts,
   waiting flag and retry countdown. Exercise boot without Wi-Fi, reassociation
   with a stale route, working Wi-Fi before NTP, and a normal saved-login boot.
   Verify the UI stays usable for service/clock/network/account feedback.
4. Compare boot-to-link, link-to-route, route-to-clock, clock-to-grant and
   grant-to-first-audible-playback against the same base without this patch.
   Identify each component rather than reporting one aggregate delay. Check
   library availability separately. Confirm audio by the authorized microphone
   procedure/person listening, never by PCM counters alone.
5. If CPU remains high, profile mq_ui thread CPU across those intervals and
   distinguish artwork decode/bake, list thumbnails and transitions (#57).
   Check native/helper CPU and memory pressure concurrently. No CPU reduction
   is claimed here. Stock association and NTP scheduling should be investigated
   separately before changing their timing or ownership.
6. Verify logout/shutdown during recovery, bounded retry after Internet/server
   failure, and absence of new automatic playback. Add the sanitized outcomes
   and build hashes to DEVICE-LOG.md only after the owner actually runs them.

The target remains MIPS32r2 with no 64-bit atomics, 128 MiB shared with tmpfs,
69 MB userdata, no pre-NTP RTC and operstate-based Wi-Fi detection. The change
uses existing 32-bit/bool atomics and locks, adds no service process, and stages
no media or image. Host/MIPS validation cannot qualify physical boot behavior,
NAND, audio routes, a public release, or universal Spotify compatibility.
