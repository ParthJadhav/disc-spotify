# Riffnook candidate for DISC testing, 12 December 2026

**Hold public rollout.** The last [physical observations](../DEVICE-LOG.md)
cover older binaries. SSH to the test DISC failed before authentication.
The following checks used synthetic inputs. A local build check used the pinned stock input and temporary test trust.
No live account, provider load test or firmware installation was involved.

## What changed

- On cold boot the player waits for a usable route and clock. The startup
  screen can move on from an old clock warning after time synchronizes.
  [Browsing and artwork measurements](browsing-costs.md) cover cursor copies,
  worker memory and wakeups. They cannot predict time to audible playback.
- On a stalled connection, the access point writer holds at most 16 packets.
  Mercury admits 16 pending requests and four partial events, each bounded to
  256 KiB and 256 parts. Cancelled requests release their slots. These limits
  cover individual queues and replies. Total process memory also includes
  decoding, caches, allocator overhead and temporary files in RAM.
- The HTTP client limits buffered sign-in and access point discovery
  replies to 64 KiB and other buffered replies to 1 MiB. It checks every
  chunk even without a declared length. Oversized sign-in replies trigger
  server-error recovery. The audio stream follows a separate path.
  Compatibility with live responses still needs testing.
- When Spotify reports a non-Premium account, the service retires that
  session and clears pending playback restore. The user can sign out or
  pair another account without restarting the player. The existing
  [opt-in v8 status](../../native/CONTRACT-v8.md) carries the reason.
- A saved sign-in retry waits for the provider minimum, capped at 30 seconds,
  then adds a random delay up to an exponential ceiling of 1 to 30 seconds.
  A route or clock change first seen at the deadline preserves this spread.
  Try again may skip the random delay. Sign out and shutdown interrupt both.

## What the measurements cover

The tested source combines `a639b72`, `b86ab27` and `e8c92e8` on top of
`89b9b74` (Git tree `9652ce900b7d5bc16d487bc8b02aa87f459da690`).
The static hard-float MIPS32r2 service is 9,286,172 bytes. Its SHA-256 is
`de000f7c2fdb8832a3b77f704b2c28c0ac40233a674a33d0db3e87b6486c6b9e`.
The [earlier seek build](seek-resilience.md) was 10,925,184 bytes. The 15%
reduction is file size. Resident memory and update headroom need separate
measurements.

The deterministic test
`shared_throttle_preserves_the_spread_across_five_thousand_devices` schedules
5,000 saved sign-in retries with the same 30-second minimum. The busiest
100 ms bucket previously held all 5,000 retries. With the new schedule it
held 541 at a one-second ceiling and 28 at a 30-second ceiling. The test
samples a seeded random sequence without making requests. It excludes
inline HTTP retries, simultaneous user actions and actual provider quotas.

The offline Linux run of `scripts/test-native.sh` passed 346 service tests
with two benchmarks ignored, 48 core tests, the standalone recovery fixture
and helper checks. The firmware and installer suites passed 70 and 40 tests
respectively before the new device-script tests were added.

Build the components and the additional test image with Pillow as described
in [BUILDING.md](../BUILDING.md). Then run the component tests.

```sh
DISC_BUILD_IMAGE=disc-component-tests scripts/test-mips-components.sh
```

All five binaries passed ABI checks.
QEMU checks covered signed-out startup, exclusive ownership, shutdown,
relaunch, invalid arguments, 2,495 helper checks, updater usage and 53
decoder checks. The UI, helper, decoder and updater were reused unchanged.

## Short retries within one request

When many players get the same response, even one retry per player can
cause a second burst. The seeded core test
`short_retry_peaks_across_five_thousand_devices` schedules 5,000 retries
from the same instant. A fixed delay puts all 5,000 in one 100 ms interval.
These are the highest counts in successive 100 ms intervals after the minimum.

| Response | Minimum | Extra delay | Peak retries per 100 ms |
| --- | ---: | ---: | ---: |
| HTTP 429 without a useful hint | 1 s | 1–1,000 ms | 538 |
| Temporary Login5 error | 3 s | 1–500 ms | 1,011 |
| HTTP 429 near the cap | 9.6 s | 1–400 ms | 1,294 |

At exactly 10 seconds the HTTP minimum fills the entire wait, so retries
can still coincide. A longer minimum goes to the existing recovery policy.
Two Login5 retries plus the final cooldown now take at most 10 seconds
of scheduled waits, up from 9 seconds. The simulation excludes network
time, real device timer resolution and provider traffic.

## Search and cover requests during throttling

Categorized search and cover downloads now record HTTP 429 responses on
their respective hosts. The same session refuses a new request to that
host until the provider delay expires, with a one-second minimum and a
30-second cap. The original request returns immediately. Other hosts
remain available. This covers the two dedicated hosts and leaves the
shared catalog and playback endpoints unchanged.

In the offline test `search_throttle_blocks_rapid_repeats_without_sleeping_or_switching_slots`,
a 15-second wait suppressed all 20 immediate repeat searches. A new
search at the deadline succeeded. The artwork test checks a different
cover 999 ms after a 429 without a hint, then again at one second.

If Spotify rejects the newest search format, further searches start with
the last one that produced a usable reply. The offline rotation test
checks two terms, two format changes, a fresh session and a malformed
reply. The browser keeps only the format index for this optimization.
It still requests fresh results for each search.

In a separate offline comparison, 50 searches on one session received
HTTP 404 for the first three formats and a valid four-category result for
the fourth. At `b99c99a` the client sent 200 search requests. With the
preference it sent 53, four for the first search and one for each of the
next 49. The script checked the requested format on every call. This count
excludes authentication. If the first format already works there is no
request saving. If all four fail the client still needs a format update.
These tests do not establish real quota or deployment behavior.

## Memory during fragmented downloads

A response byte limit alone cannot bound the cost of retaining every network
frame. The native service now copies catalog, search and artwork bytes into
one growing buffer and releases each frame before polling the next. Pairing
and profile data go directly into a buffer that gets wiped on drop. The
artwork cache keeps up to 128 entries within its 384 KiB payload budget.

The offline test `fragmented_search_releases_each_frame_before_reading_the_next`
supplies a 512 KiB reply as 8,192 frames. Each carries a 64-byte slice of
a 1 KiB allocation. The previous collector retained all 8,192 allocations
at once (8 MiB). The new reader retained one (1 KiB). The test checks the
entire returned payload. These numbers count only the synthetic frame
backing storage. They exclude the output buffer, allocator overhead,
transport internals, JSON parsing and other device processes.

## Concurrent token refresh

When browsing and playback need the same expired token, one caller refreshes
it. Other callers in that session wait for its result. A later call can retry
a failure. Each new session starts with empty caches. The existing HTTP
deadlines, provider cooldowns and retry counts apply to the shared operation.

The offline `refresh_fixtures` tests in `scripts/test-native.sh` run 32
concurrent callers with an empty cache and with a cached client token.
Each run completes with one client-token exchange and one Login5 exchange
including any warm-up. The script rejects duplicate connections. Held replies
exercise cancellation and shutdown. A 503, a 25-second provider delay and a
malformed reply exercise recovery after a shared error.

In a separate offline comparison, each of 32 Login5 calls was polled once
before any reply. A test counter at the start of `request_auth_body` held
the first uncached request pending. With an empty cache, 32 client-token
requests reached that point at `15f4384` and one did after the change. With
the client token already cached, the Login5 counts were also 32 and one.
The comparison measures request starts under synchronized load. It sent no provider traffic.

On the Linux host test build, the client-token future decreased from 2,768
bytes at `15f4384` to 400 and the Login5 future from 3,520 to 424. These
measurements use `size_of_val` on the caller's future. Only the caller doing
the refresh allocates the network future on the heap. These figures exclude
heap storage and cannot predict total RAM or latency on DISC.

### Session expiry on a DISC without a real-time clock

The session cache measures elapsed time from receipt of the provider reply.
Correcting the wall clock in either direction leaves that lifetime unchanged.
On Linux the cache also checks `CLOCK_BOOTTIME` to count time spent asleep.
If this clock becomes unreadable or moves backwards, the old entry expires.
If unavailable from the start, only the runtime's monotonic clock applies,
so suspend time may be missed.

The client cache uses the earlier of the provider's refresh and expiry times.
Both caches refresh on demand with ten seconds remaining. Zero and negative
lifetimes allow the original request to finish but prevent reuse.

With synthetic 60-second replies, the offline tests check reuse at 49 seconds
and one shared refresh at 50 seconds with the host wall clock unchanged.
Separate cases simulate wall-clock corrections, suspend, an unavailable
boot clock and malformed lifetimes. All ten refresh tests passed 100 times
in a one-CPU Linux container with 128 MiB of memory. Physical sleep and wake
and a live provider refresh still need testing on a DISC.

## Combined startup and installer checks

At `543b9f6` the Linux firmware suite passed 87 tests and the macOS installer
suite passed 56. The [S99 results](startup-readiness.md#startup-and-shutdown-under-contention)
include stopping while waiting for stock queues and a concurrent restart.
S99 is part of the base system. An ordinary four-component update cannot
deliver that change.

The signed-out service pressure test passed 40 MIPS launches and 40,000
status polls with a 128 MiB container limit, no swap and 88 MiB held by the
driver. It reported no out-of-memory events. This test omits the UI,
stock processes, Spotify session, audio decoder and real memory contention.

The updater passed 49 tests under MIPS emulation with the V2.57 OpenSSL and
BusyBox tools. The four candidate files totaled 16,989,548 bytes. The updater
refused an install one byte below the simulated 26,426,732-byte free-space
threshold and accepted it at the threshold. Staging the tested download on
the same volume first would require 43,416,925 bytes free, excluding any
additional filesystem overhead. Two failed launches restored all four
previous files byte for byte. These are different space budgets from the
base image partition. The tests do not measure available space on a DISC.

The build-only installer ran offline, verified the stock input, audited 29
filesystem changes and matched all eight staged components after extraction.
The temporary test image was discarded. No production signing or physical
power-loss test was performed.

## Before expanding beyond test devices

1. Follow the [cold boot procedure](startup-readiness.md#hardware-procedure-for-the-coordinating-owner)
   on the same DISC and base firmware for both builds. Compare boot to usable
   controls, first audible playback, peak memory including tmpfs and repeated
   track changes. Record hashes and results in the device log.
2. Check Wi-Fi loss during playback, recovery after a long outage, Stop
   during recovery, and offline sign-out. Confirm each by listening and
   checking the display. Test fresh and established Premium accounts (#61).
3. Qualify [update and rollback](../UPDATING.md) on hardware, including
   actual free space, interrupted writes, cold boot and saved sign-in.
   Follow the [release procedure](../RELEASING.md) for production trust
   and the complete component set. Keep development images private.
4. Resolve the project's [Spotify integration concerns](../PRODUCTION-SPOTIFY.md)
   and [publication checklist](../PUBLICATION.md) before broad distribution.

## Local readiness after a shared outage

A fleet that starts together can align its once-per-second checks even before a
provider request. Saved sign-in and sleeping backoff now check immediately,
wait a random 1–1000 ms before the first automatic recheck and then check
once per second. This can add one local check in the first second. A usable
route and clock at startup still permit immediate authentication.

`shared_route_or_clock_recovery_spreads_local_wakes` replays 5,000 devices on
identical paused timelines for each wait. Half see the route return and half
see a clock step at 5.25 seconds. The busiest 100 ms window previously held
all 5,000 wakes. With seeded offsets it held 532 for saved sign-in readiness
and 534 for backoff. All wakes followed the change within one simulated
second. These counts measure local wakeups. They exclude DNS, network and
provider traffic, physical timer resolution and real authentication latency.
