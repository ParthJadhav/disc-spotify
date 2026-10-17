# Native performance review fixes

Review follow-up to `f56a427`, for SNOWSKY DISC. No contract, UI, credentials,
device deployment, flashing, or hardware measurements are part of this round.

## Choices

- Remove the speculative next-track prefetch. Its early trigger, short freshness
  window and cancellation behavior made it wasteful. A reliable replacement
  would need position-aware scheduling and session-owned task retirement; the
  existing contract already specifies omitting the next-track cache/prefetch.
  Ordinary metadata/key/spool admission and its timing diagnostics remain.
- Restore helper process exit on resend refusal and the ten-second stream idle
  deadline. Abort accounting and local shutdown remain; these faults no longer
  prepare another session or return to LISTENING. This uses the previous failure
  lifecycle rather than assuming the stock receiver tolerates RECORD reuse
  without TEARDOWN. ROOT should exercise a >10 s Wi-Fi stall mid-track and verify
  helper retirement, socket cleanup, truthful native failure and recovery.
- Preserve packet cadence pending ROOT's hardware comparison. Relative to main,
  decoder packet grouping, <=4096-byte DATA chunking and 352-frame RTP packetizing
  are unchanged. Header/payload batching is on the Unix socket, not an RTP
  aggregation change. Immediate priming changes the phase at start/resume; removing
  per-RTP control polls can tighten spacing within a batch. Either could affect
  receiver scheduling, but source inspection cannot attribute the measured
  digital_thread wakeup increase or prove an adjustment restores it. No speculative
  per-packet sleeps/polls were added, since they could undo helper wakeup gains.
  A useful device A/B is immediate priming versus the existing Pacer::persistent
  behavior, while holding track, receiver state and measurement window constant.

## Repairs and coverage

- Sink failure and closing notify playback watchers. Both natural queue paths
  retain a one-second fallback for recovery/work/control changes without events.
  A regression test checks terminal sink notifications without Player callbacks.
- Scratch waits poll every 75 ms when inotify is unavailable or fails. The
  one-second bound and authoritative exact admission remain. Tests cover missing
  watcher release/cancellation, normal inotify release and the bound.
- Selection and advisory collection membership race real cancellation together;
  selection failure drops membership immediately. Tests cover error, cancellation
  before selection finishes, and cancellation while only membership remains.
- Helper stdout and stderr drain through WouldBlock after readiness. A regression
  test queues 24 KiB on each stream and verifies one drain empties both.
- First-PCM stderr writes occur after releasing the output mutex. The epoch
  monitor checks every 250 ms while reconnecting and every second otherwise.
  Avahi NameOwnerChanged uses an arg0 bus filter. Status test comments explain
  why JSON member order is irrelevant to the shipped parser.

Build/test evidence and artifact hashes are reported with the handoff. Synthetic
Linux tests and MIPS builds do not qualify receiver recovery or new device CPU,
context-switch, latency, audio, or Wi-Fi behavior.

## Validation

Using Docker context `colima-disc-browser`, `CARGO_BUILD_JOBS=2`, and the scripts'
zero-debug-info test profiles:

- `scripts/test-native.sh` passed on the final implementation: native service
  248 passed, zero failed, one ignored host microbenchmark; scratch reservation,
  trust, helper and volume tests passed. Helper self-check: 2495 checks passed.
  Console evidence: `build/review-test-final-console.log`.
- `scripts/build-native.sh` passed with absolute output directory
  `/Users/parthjadhav/Development/disc-spotify-native-perf-1/build/native-perf`.
- `scripts/build-helper.sh` passed with absolute output directory
  `/Users/parthjadhav/Development/disc-spotify-native-perf-1/build/helper-perf`.
- `git diff --check f56a427` passed. Contract and UI diffs against that head are
  empty. No hardware actions were performed.

SHA-256 of the MIPS artifacts:

```text
d9b88f446782f32004fb250707ff17f327a46ae3ba63392fa11b8211a271c46b  build/native-perf/disc-resident-service
74062db2015d61c9d68649147d285fe31090f61b2b104a34a2c2fb3248fd15af  build/helper-perf/disc-audio
```
