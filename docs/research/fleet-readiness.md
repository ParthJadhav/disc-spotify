# Riffnook candidate for DISC testing, 12 December 2026

**Hold public rollout.** The last [physical observations](../DEVICE-LOG.md)
cover older binaries. SSH to the test DISC failed before authentication.
The following checks used synthetic inputs. No live account, provider load
test or firmware installation was involved.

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
- When Spotify reports a non-Premium account, the service retires that
  session and clears pending playback restore. The user can sign out or
  pair another account without restarting the player. The existing
  [opt-in v8 status](../../native/CONTRACT-v8.md) carries the reason.
- A saved sign-in retry waits for the provider minimum, capped at 30 seconds,
  then adds a random delay up to an exponential ceiling of 1 to 30 seconds.
  A route or clock change first seen at the deadline preserves this spread.
  Try again may skip the random delay. Sign out and shutdown interrupt both.

## What the measurements cover

The candidate combines `a639b72` and `b86ab27` on the source from PRs #74
and #75. The static hard-float MIPS32r2 service is 9,286,172 bytes. The
[earlier seek build](seek-resilience.md) was 10,925,184 bytes. The 15%
reduction is file size. Resident memory and update headroom need separate
measurements.

The deterministic test
`shared_throttle_preserves_the_spread_across_five_thousand_devices` schedules
5,000 saved sign-in retries with the same 30-second minimum. The busiest
100 ms bucket previously held all 5,000 retries. With the new schedule it
held 541 at a one-second ceiling and 28 at a 30-second ceiling. The test
samples a seeded random sequence without making requests. It excludes
inline HTTP retries, simultaneous user actions and actual provider quotas.

Run `scripts/test-native.sh` for the synthetic service and helper suites.
Build the components and the additional test image with Pillow as described
in [BUILDING.md](../BUILDING.md). Then run the component tests.

```sh
DISC_BUILD_IMAGE=disc-component-tests scripts/test-mips-components.sh
```

All five binaries passed ABI checks.
QEMU checks covered signed-out startup, exclusive ownership, shutdown,
relaunch, invalid arguments, 2,495 helper checks, updater usage and 53
decoder checks. The UI, helper, decoder and updater were reused unchanged.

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
