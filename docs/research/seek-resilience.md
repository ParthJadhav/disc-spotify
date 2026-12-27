# Seek resilience — issue #65

Implementation on `feat/portable-spotidisc-reliability`, 2026-10-20.
Issue: https://github.com/ParthJadhav/disc-spotify/issues/65

## Original behavior and bounds (20 October 2026)

Strict Ogg seeks in this version replay from BOS. Later measurements below
cover forward reuse and indexed seeks. The resident player
observes consumed source bytes through a wrapping `AtomicU32` heartbeat on the
existing load cancellation token. Background downloads alone do not count as
progress. Successful streaming and cached reads advance the heartbeat; zero-byte
reads do not. There are no 64-bit atomics or additional track-sized buffers.

An in-stream seek may run for 55 seconds while consuming bytes. Five seconds
without consumption triggers recovery, sampled every 100ms. The absolute bound
does not reset on progress. Both precede the strict reader's 60-second guard.
Recovery cancels the existing load token (waking its condition-variable reader),
enqueues Stop and awaits its actual callback/sink acknowledgement with a separate
five-second bound. On confirmation the player is stopped and reusable. The worker
discards coalesced pending targets and disarms automatic progression when no
genuine terminal completion was observed. A successful near-end seek may reach
certified EOF before the worker is scheduled again; that completion remains
eligible for its one natural queue advance. Cleanup
failure still fails closed. Filesystem syscalls and individual decoder operations
are cooperatively cancellable only between calls; no hard real-time claim is made.

Stop and Logout are admitted while a seek is pending. Stop drops the seek future,
cancels source I/O and drains through the normal control path. A cancelled native
seek emits neither Seeked nor TrackTerminated. The stopped callback clears pending
seek state. Only a genuine Seeked callback can rebase position. No recovery
manufactures EOF, structural proof, PCM, or natural queue advancement.

The one-slot 30ms debounce remains: replacements during replay overwrite the
pending target and are applied after the current attempt. They do not spawn
parallel decoders or allocate a command backlog. If that attempt times out, the
track stops and queued targets are discarded; the user can select a track again.
Post-seek blocking prefetch was removed: subsequent decoder reads fetch on demand,
so an acknowledgement cannot hide another synchronous wait from the watchdog.
Successful seek, pause/resume, FLUSH and completion proof rules stay intact.

The issue's secondary parser finding is also addressed: nested artist arrays and
GraphQL errors are limited to 20 elements during deserialization, using the same
bounded visitor as search hits. Socket diagnostics use per-call nonblocking,
no-SIGPIPE sends. If procfs reopening fails, an already nonblocking descriptor can
still be written without changing shared flags. A blocking pipe without procfs
still drops diagnostics: safely changing its shared open-file description is not
possible here, and blocking the event loop is unacceptable.

## Pre-review verification

All host commands use the existing `scripts/rust-build-common.sh` Docker
settings, offline/locked dependencies, `--network none`, `--cap-drop ALL` and
`--security-opt no-new-privileges:true`. Final service/script evidence uses
`build/native-tests-seek65`; the earlier library evidence uses
`build/native-tests/seek-libraries.log`.

- Final focused service filter `seek`: **13 passed**, including live-helper
  drain/fresh transport and delayed-worker natural EOF. The added EOF test also
  passed alone. Log: `build/native-tests-seek65/focused.log`.
- Core `disc_log::tests`: **3 passed**, including socket and procfs-free
  nonblocking-descriptor behavior, full output and closed peers.
- Vendored libraries: **13 playback**, **14 strict Ogg**, **5 audio/scratch**
  tests passed. Includes 160/320-kbit/s generated long-track seek/restore at 90%.
- `DISC_SKIP_FETCH=1 scripts/test-native.sh build/native-tests-seek65`:
  **exit 0**. **327 service tests passed, zero failed, one ignored** (the
  opt-in `status_poll_cost` microbenchmark); five scratch tests; five trust
  tests; helper suites **30 and 26 passed**; helper self-check **2,495 checks**;
  volume checks **one Python and four Rust tests passed**.
  Log: `build/native-tests-seek65/tests.log`.
- `DISC_SKIP_FETCH=1 scripts/build-native.sh build/native-seek65`: **passed**.
  The build used a copy-on-write clone of the existing native target cache.
  Static MIPS32r2/O32 hard-float, FP ABI 6, ELF flags `0x70001407`, no setuid/setgid.
  Binary size: **10,925,184 bytes**. Logs/ABI proof:
  `build/native-seek65/build.log`, `build/native-seek65/abi-check.txt`.
  Candidate: `build/native-seek65/disc-resident-service`.
  SHA-256: `183b5c021bf5e660d340e3f60a6f9aa68dc7a5b6be8ba16aa885432d4fdaccc0`.
  This supersedes the earlier `937aebcd...` candidate, adding the near-end
  natural-completion correction. Final native diff snapshot:
  `build/native-seek65/native.patch`, SHA-256
  `736ddc5ffc434b9d64fd07eee82f2750d6af4b588fe7e1d8abeb389836d0e955`.
- `git diff --check -- native docs/research/seek-resilience.md`: passed.

Exact Cargo commands inside the host container:

```sh
cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test seek -- --test-threads=1
cargo test --offline --locked -p disc-resident-service -p librespot-core --features offline-native-catalog-test disc_log::tests -- --test-threads=1
cargo test --offline --locked -p disc-resident-service -p librespot-playback -p librespot-audio -p symphonia-format-ogg --features offline-native-catalog-test --lib -- --test-threads=1
```

The first full service run had 322 passes, three failures and one ignored test.
All three failures were `ENOENT` while launching `current_exe()` in subprocess
tests: a concurrent focused-test rebuild had replaced that running executable
in the shared Cargo target directory. That run is not passing suite evidence.
Its log is retained as `build/native-tests/seek-full-interrupted.log`.
The final focused tests and full script run sequentially in their own
`build/native-tests-seek65` target directory, copied before final compilation.

An independent read-only review required by repository AGENTS.md completed
before root's request to coordinate review slots. It found a user Stop racing
watchdog Stop drain. `ResidentPlayer::stop` now joins an existing pending Stop
instead of issuing a second control; the delayed helper ACK regression covers
this case. No further independent review was started by that implementation agent.

The delayed-progress regression uses the committed 176,130-byte synthetic
`highpacket.ogg` (132,352 frames, about three seconds of audio), actual strict
Ogg demux/Vorbis decode, and the native Player thread. After an initial paused
load, its in-memory source limits reads to 1024 bytes and delays each read by
90ms. A 2.9-second seek stays pending past the old ten-second deadline, while
the Tokio timer remains responsive, and then completes with a genuine rebase.
The stall source delays reads by 60 seconds but checks cancellation every 5ms.
These source delays are deterministic fault injection, not a shaped TCP/CDN
download. They do not exercise TLS, HTTP ranges, Spotify AES decryption,
real Wi-Fi throughput, or target CPU cost.

The helper-drain regression additionally uses the production HelperSink over a
local Unix socket with a synthetic DSCP peer. It confirms START, nonempty DATA
and STOP on the interrupted stream, holds its STOP ACK for 200ms to exercise
a concurrent user Stop joining watchdog recovery, then requires a higher
playback generation and a second START/nonempty DATA/STOP exchange after
seek/resume/pause. This establishes fresh transport after recovery on the host;
the peer does not implement the real helper's RTSP/RTP or the receiver/DAC.
A separate regression holds FLUSH ACK for 100ms and leaves the seek-worker
future unpolled until genuine suffix completion arrives (a four-second test
bound). Tokio's timers keep running while the native thread publishes Seeked,
finishes the suffix and obtains STOP ACK. The worker must preserve exactly one
natural advance rather than mistake the stopped phase for watchdog recovery.

## Independent-review P2 repair: Stop during FLUSH

The coordinating root's independent review found one additional race: Stop can
cancel a seek while the native thread waits synchronously for the helper FLUSH
ACK. A successful FLUSH previously published `Seeked` despite that cancellation,
and the resident callback could retain the canceled position after Stopped.

The native player now rechecks cancellation after successful FLUSH, before
updating stream position or publishing `Seeked`. The resident callback also
checks `stop_pending` under the same model mutex that admits Stop, fencing a
callback already in flight. The acknowledged Stopped callback still clears
pending seek state. No timeout, EOF proof, Stop-join, transport protocol, or
memory/atomic-width policy changed.

`seek_stop_during_flush_ack_suppresses_late_rebase_and_reuses_helper` uses real
strict Ogg decoding and the production HelperSink against a synthetic Unix
socket peer. It holds FLUSH ACK, admits Stop, then releases FLUSH. It requires
no native `Seeked`/terminal event, no position rebase, and no premature Stop
completion. It separately holds STOP ACK, injects a late matching `Seeked`
callback while Stop is pending, and requires the position and pending seek to
remain unchanged. Current-thread Tokio timers must remain responsive during both
held ACKs. After actual STOP ACK, the player must be stopped and reusable, with
no terminal/structural completion. A higher generation then seeks, resumes,
pauses and stops using a fresh helper connection with START, nonempty DATA and
STOP acknowledgements.

The regression failed before repair on the actual late `Seeked` event at
2,879ms. With only the native cancellation recheck, it failed on the injected
callback consuming pending seek state. With both changes it passed:

- `build/native-tests-seek65-flush/regression-before.log`: expected failure,
  actual late native event.
- `build/native-tests-seek65-flush/regression-native-only.log`: expected
  failure, resident callback still accepted while Stop pending.
- `build/native-tests-seek65-flush/regression-after.log`: **1 passed**.
- `build/native-tests-seek65-flush/relevant-tests.log`: **14 seek tests passed**,
  **9 additional resident-player tests passed**, **8 sink/native-player tests
  passed**, and **13 playback-library tests passed**. The seek filter includes
  genuine near-end EOF, delayed-worker natural advancement, slow source replay,
  watchdog recovery and pending Stop joining.

All commands ran sequentially in the isolated
`build/native-tests-seek65-flush/target`, cloned from the prior host cache.
The existing full-script **327-pass** result above predates this repair; it was
not rerun or claimed as a fresh result. No other native paths changed.
Exact Cargo commands, with the same offline Docker settings described above:

```sh
cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test seek_stop_during_flush_ack -- --test-threads=1 --nocapture
cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test seek -- --test-threads=1
cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test resident_player:: -- --test-threads=1 --skip seek
cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test native_player:: -- --test-threads=1
cargo test --offline --locked -p disc-resident-service -p librespot-playback --features offline-native-catalog-test --lib -- --test-threads=1
```

After host tests completed, the isolated MIPS build also passed:
`DISC_SKIP_FETCH=1 scripts/build-native.sh build/native-seek65-flush`.
Its target cache was cloned before compilation; no test executable was rebuilt
while running. Candidate `build/native-seek65-flush/disc-resident-service`
supersedes `183b5c02...` above. It is **10,925,184 bytes**, static MIPS32r2/O32
hard-float, FP ABI 6, flags `0x70001407`, with no setuid/setgid.
SHA-256:
`25c31d903a568bc03d6077093a7789c7ad893b047d3e41d37744ebb538d6745a`.
Build and ABI logs: `build/native-seek65-flush/build.log` and
`build/native-seek65-flush/abi-check.txt`.

The complete native diff snapshot is `build/native-seek65-flush/native.patch`,
SHA-256 `9bbb1b4c1e5459eeaa94d687c4a5b222bc273baa85c308d93fabe8954c97568b`;
its hash still matched the working native diff after the build.
The narrow production/test repair for re-review is
`build/native-seek65-flush/review-fix.patch`, SHA-256
`ddf6ac4b10fcc9d749df0435b12cb5bb7fbcb432b21a59a3678a9b4fd8566b86`.
`git apply --reverse --check` verified that repair patch against the current
sources without applying it. `git diff --check -- native
docs/research/seek-resilience.md` passed.

Independent re-review of the narrow repair was clear. It verified the post-FLUSH
cancellation return, the pending-Stop callback fence under the admission mutex,
the withheld-ACK regression and subsequent transport, and the candidate/diff
hashes. Existing passing logs were reused; no redundant test run was needed.
Physical helper/receiver, acoustic output and slow-network device checks remain
pending.
Root owns the narrowly scoped re-review. This implementation agent created no
children or commits, pushed nothing, and accessed no device or accounts.

## Remaining qualification

No device, account, network playback, flashing, or acoustic checks were performed.
Host fixtures do not establish device behavior. The cost of a 90%-seek on a
12-minute 320-kbit/s track on MIPS with incomplete download remains unmeasured.
Prefix replay remains O(prefix bytes); indexing requires a separate design that
preserves Vorbis continuation/overlap and suffix structural evidence.
The coordinating root reports that `/sbin/tc` exists on the device but qdisc
dump returns `Operation not supported`; no traffic-control changes were made.
This is root-provided context, not a device observation by this implementation
agent. Root may separately test ordinary and long-track seeks.

## Buffered reads and stalled ranges (12 December 2026)

A streaming decoder waiting for a byte used to restart its eight-second
timeout on every download notification, including progress on a different
range. The reader now waits for the missing offset with a single timeout
and still wakes on cancellation. In the offline regression a different
range grows every 50 ms. The old reader was still waiting when cancelled
at 11 seconds. The new reader reports a timeout without claiming progress.

Relative seeks now use the scratch file's checked offsets. Previously a
seek to EOF from the last byte could incorrectly stay at that byte. The
reader has its own open file description, so a writer seeking elsewhere
cannot move its cursor. Sequential reads no longer seek again, and windows
already downloaded or fully requested skip allocating a temporary range
list. Partial windows still request only the missing ranges.

A temporary MIPS32r2 release probe compared the reader at `0fbd6c0` with
this change under QEMU, one CPU and 128 MiB. It filled an 8 MiB synthetic
spool, marked the whole file available, enabled streaming and checked every
returned byte. A counting allocator and QEMU syscall trace measured the
read loop only, excluding setup and rewinds.

| Read size | Reads | Allocations before → after | Seek calls before → after |
| --- | ---: | ---: | ---: |
| 4096 bytes | 2,048 | 2,048 → 0 | 2,048 → 0 |
| 512 bytes | 16,384 | 16,384 → 0 | 16,384 → 0 |

Run `scripts/test-native.sh` for the streaming reader, scratch, decoder and
player regressions. The probe excludes network transfers, decryption, Ogg
validation and audio output. The strict reader still replays the prefix
when seeking. Physical seek and Stop latency remain unmeasured.

## Incoming audio chunks on MIPS32r2

The old rate calculation multiplied bytes by 1,000 in a 32-bit integer
before dividing by elapsed milliseconds. For an 8 MiB response in two
seconds, a MIPS release probe reported 2,046,820 bytes/s. Widening before
multiplication gave the expected 4,194,304 bytes/s. The moving average
and range limit also handle a saturated estimate.

A separate measurement in the same temporary probe wrote an 8 MiB
synthetic spool in reverse chunk order under QEMU with one CPU and 128 MiB.
It compared the write and pending-byte calculations from `c875b04` with
the new helpers. The probe marked the entire file requested and computed
pending bytes after each chunk, checking the count each time. It then
read the file in order and verified every byte.

| Chunk size | Writes | Allocations for pending bytes before → after | File positioning calls before → after |
| --- | ---: | ---: | ---: |
| 4096 bytes | 2,048 | 2,048 → 0 | 4,096 → 0 |
| 512 bytes | 16,384 | 16,384 → 0 | 32,768 → 0 |

The allocation counter and syscall trace cover just this loop. In the
service, pending bytes are checked when streaming with a free download
slot. A transfer may hold that slot across many chunks. These figures
exclude HTTP, decoder and audio output costs. Device performance remains
unmeasured.

The Linux audio tests also check failed ranges, out-of-order completion
and rejection of an oversized write before it changes any bytes. The
receiver still publishes each range only after the whole write succeeds.

## Forward seek on the DISC, 27 December 2026

The streaming reader keeps its Vorbis mapping state, unread packets, page
sequence and verified bytes for a forward target beyond the end of every
packet acquired so far. Already published ranges in this private spool
are immutable. The first packet whose end reaches the target still wins,
including a packet carried across pages. This version replayed other seeks
from byte zero.
The reader keeps the same cumulative resource limits, starts a new evidence
epoch and clears the count of packets returned to the decoder. A nonzero
seek can qualify suffix exhaustion only after new playback and a verified
end. It cannot certify continuous playback from the beginning.

On a 60 s synthetic track, three forward seeks and draining the remainder
read 2,357,892 source bytes once, down from 5,478,020. Separate fixtures
compare decoded samples at 160 and 320 kbps against replay and test a
damaged final page, expired seek budget, packet cap, seeks at a packet
boundary, an unconsumed target, reverse seeks, and replay after EOS.

### Paused, fully downloaded 320 kbps file

The same 434.720 s track occupied 17,725,235 bytes in RAM. An on-device shell
timed each request from before admission until STATUS reported both the target
position and no pending control. Times include the 30 ms debounce, process and
IPC overhead, 25 ms poll sleeps and the 10 ms resolution of /proc/uptime.
Service CPU is the change in process user plus system ticks. All 15 targets
were within 22 ms on each build. One overlapping pair of test invocations
was discarded, then both sequences ran serially.

| Operation | Original seconds, five trials | Candidate seconds, five trials | Median CPU ticks before → after |
|---|---|---|---|
| 80% → 90% | 1.70, 1.70, 1.72, 1.74, 1.70 | 0.25, 0.28, 0.25, 0.30, 0.32 | 161 → 20 |
| 90% → 80% | 1.53, 1.52, 1.53, 1.53, 1.56 | 1.77, 1.54, 1.63, 1.59, 1.70 | 143 → 147 |
| One point at a time, 91–95% | 1.73, 1.74, 1.77, 1.81, 1.77 | 0.09, 0.13, 0.23, 0.07, 0.09 | 168 → 2 |

The median forward jump went from 1.70 to 0.28 seconds. Short steps went
from 1.77 to 0.09 seconds. Backward seeks still paid for a full replay and
the median rose from 1.53 to 1.63 seconds. This comparison uses one file
on one device, without an attempt to control background load.

### Streaming and cancellation

Initial 90% seeks on that track while it was downloading took 7.985 s
before and 9.610 s after, including SSH polling. Both landed 2 ms before
the target. A long forward seek from the beginning still needs to acquire
the complete intervening range. The device also reached 90% on a 12-minute
file at 160 kbps and a 25-minute file at 96 kbps. The higher rates did not
fit the admission policy on those tracks. No claim about 12 minutes at
320 kbps on hardware follows from the host fixture.

A playing seek to 88 s reached 88.023 s and returned 600,192 additional
samples across 18 observations. Seeking near the end and resuming allowed
one automatic transition. Stop during a separate in-flight 95% seek was
confirmed within 87 ms, followed by 6.05 s without PCM growth. A fresh
selection still played, paused and stopped.

## Returning to verified pages on the DISC, 28 December 2026

The private streaming spool keeps a single immutable copy of each published
range. The reader now remembers at most 128 page boundaries across that
file, spaced by at least one 128th of its length. On this path the index
uses at most 8 KiB of element storage. It holds no encoded or decoded audio.
A boundary is eligible only after all packets have been consumed, the
initial timing is known and no partial packet crosses the boundary.

Every packet up to the chosen point must end strictly before the target.
That rule keeps a seek to a packet end on the correct packet. A jump
restores the previous block size, granule, page sequence, byte extent and
packet count. The same reader retains the Vorbis setup and the start bound.
Resuming still validates the next page and every page through EOS. A
nonzero seek cannot certify continuous playback. See the [v8.10 behavior](../../native/CONTRACT-v8.md#v810-seeking-on-a-live-stream-65).

Before the change, a 93% to 81% backward seek on a 1,177,731-byte
synthetic stream reread 983,040 bytes. The regression checks every
revisit in a ten-seek sequence at 160 and 320 kbps against a full replay.
Each revisit reads less than one eighth of the stream. Tests also cover a
split packet, changes in Vorbis block size, equal packet-end targets, a
queued packet, CRC failure, page and packet limits, deadline expiry, zero
and EOS. The decoder comparison checks PCM samples against the exact
reader. Eight focused Ogg cases passed in release builds under MIPS
emulation and on the DISC.

### Matched hardware trials

Tested native `60b1cad2` and `705ae865` with the same `314bcbf5` helper
and installed `605d5644` UI. Used the same 434.720 s track at 320 kbps.
After the initial seek to 90%, checked the full 17,725,235-byte scratch
file had 34,624 allocated 512-byte blocks. Ran one 80% and 90% warm-up,
then timed five alternating 80% and 90% pairs, five steps up through 95%
and five back to 90%. Playback stayed paused. Each timing includes
admission, debouncing, polling and reporting position on the DISC. The
clock resolves 10 ms. Position error never exceeded 22 ms.

| Action | Baseline seconds | Indexed seconds | Median seconds | Median service CPU ticks |
|---|---|---|---|---|
| 90% to 80% | 1.85, 1.79, 2.09, 1.86, 1.92 | 0.17, 0.07, 0.15, 0.36, 0.09 | 1.86 → 0.15 | 157 → 2 |
| Return to 90% | 0.32, 0.31, 0.38, 0.43, 0.32 | 0.08, 0.16, 0.70, 0.05, 0.06 | 0.32 → 0.08 | 20 → 2 |
| Forward by 1% | 0.13, 0.18, 0.12, 0.10, 0.15 | 0.11, 0.09, 0.11, 0.11, 0.14 | 0.13 → 0.11 | 3 → 2 |
| Back by 1% | 2.53, 2.17, 2.27, 1.95, 1.77 | 0.28, 0.19, 0.12, 0.19, 0.12 | 2.17 → 0.19 | 181 → 2 |

Service RSS increased by 8 KiB in each timed sequence, from 12,064 to
12,072 KiB and from 12,028 to 12,036 KiB respectively. Both tests stopped
with no PCM growth for 3.03 s and verified return to the installed player.

Startup activity varied. One indexed return to 90% took 0.70 s despite
one service CPU tick. A separate indexed repeat waited for UI usage below
3% of a core. All 20 seeks then took 0.05–0.10 s. That repeat stopped
cleanly but SSH failed during the final return check, so it is outside the
paired comparison. The initial 90% seeks with the download in progress
took 3.550, 2.619 and 10.431 seconds including SSH. The first trip into
unread audio still has to acquire and verify that part of the stream.
