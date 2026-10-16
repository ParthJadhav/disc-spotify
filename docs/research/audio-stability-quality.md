# Playback stutter and source quality

User report, 16 October 2026: occasional skips/stutters through the wired output;
high playback quality is required. Keep this issue open until the intermittent
audible fault is reproduced and the fix is verified. An occupied ALSA buffer or
advancing PCM count alone does not establish uninterrupted sound.

## Baseline on the DISC

Native `497f25ed`, helper `92b337d8`, UI `db24c538`, FiiO V2.57-based system.
No firmware writes. The current native requested 160 kbps.

- A 120-sample capture over 30.85 seconds included a normal song transition:
  112 active PCM samples, eight inactive, two successive receiver owners. Active
  ALSA delay was 7,744–14,112 frames; total device CPU busy about 19%. Quarter-second
  samples cannot exclude shorter starvation. The large ALSA stop threshold also
  means no reported XRUN is not proof of no audible interruption.
- A separate packet-header-only capture covered 43.931 seconds of one stream:
  5,505 full 352-frame audio datagrams, maximum interpacket gap 25.53 ms, no gaps
  over 30 ms and no capture drops. Packet-count media time was 43.932 seconds.
- Nine receiver OPTIONS exchanges took 165–193 microseconds. Keep the five-second
  keepalive: it prevents the previously demonstrated stock RTSP CPU spin. Its
  synchronous execution can delay subsequent audio if a reply is slow, but that
  hypothesis was not reproduced in this capture.

Private captures: main checkout `build/device-checks/stutter-baseline-1` and
`stutter-wire-2`. `stutter-wire-1` failed before capture because stock BusyBox lacks
`timeout`; the replacement uses a bounded shell watchdog. No media payloads or
account metadata were retained in the packet capture.

## Changes under qualification

1. The pacer previously rebased a late packet to **now plus a whole packet**.
   That adds unnecessary silence opportunity and permanently spends buffer margin
   even for a small scheduling miss. Short lateness now retains the media clock;
   lateness over 100 ms rebases to now. Initial start/resume keeps its lead-in.
   Cancellation still adopts no pending schedule and counts no unacknowledged PCM.
2. Source quality preference is consistently 320 → 160 → 96 kbps Ogg in preparation,
   with the pinned Player configured for 320. Fallback happens on asset/key refusal
   or explicit per-file size rejection. The accepted file and key remain bound
   together. Generic connectivity or malformed-response errors abort preparation.

The 100 ms value limits recovered lateness, not total instantaneous burst size.
The current decoded packet can add up to 92.88 ms. A delayed wake/ACK may release
two consecutive packets before normal pacing resumes; unbounded clock debt is
never replayed. No additional queue or per-packet allocation was introduced.

Host regressions cover mixed 128/1024-frame blocks with recurring 35 ms stalls,
long outages, the catch-up boundary, delayed commit, start/resume and cancellation.
Quality fixtures verify highest quality first, lower-quality refusal fallback,
exact accepted-file binding and unchanged transport-error handling.

## Candidate device results

Candidate native `3c8ecbeb908f5cfc8426c89a635133ae5cb5dcb77ae9b9c6a26d7dadf2c749e5`
replaced only the running native app in RAM. Helper `92b337d8` and UI `db24c538`
were unchanged. Saved sign-in returned; the audio-key preparation log confirmed
the accepted 320 kbps asset. Pause froze the PCM count at 9,283,840 samples;
Resume advanced it. Natural progression reached generation 3 without failure.
These are control/data observations, not a new listening confirmation.

| Capture | RTP span | Largest packet gap | Gaps >30 / >100 ms | Other observations |
|---|---:|---:|---:|---|
| `quality320-1` | 43.949 s | 34.99 ms | 1 / 0 | 5,509 packets; no capture/UDP drops; native RSS 14,476 KiB, HWM 14,564 KiB; native ~22.8% of one core, whole system ~18.3% busy |
| `quality320-2`, after pause/resume | 43.954 s | **154.37 ms** | **26 / 4** | 5,479 packets; no capture/UDP drops; native RSS unchanged; 43.725 s of packet media vs 43.954 s elapsed |

Both stayed Playing on one generation throughout each capture. The second run
also recorded **2,007 I/O-wait ticks over 48.09 s**, versus 104 over 45.97 s in the
first. Available RAM remained around 24–26 MiB. This is a storage-stall lead,
not proof that flash caused every gap or that the pacer change fixed stutter.

Private captures live in this branch's `build/device-checks/`; packet headers
only, no audio/account payloads. The old 160 kbps baseline was a different run,
so it is not a controlled quality-only comparison.

## Flash path identified

The shipping `AudioFileStreaming` creates a `ScratchFile` pair. `receive.rs`
seeks and writes each encrypted chunk synchronously before marking the range
available to the decoder. That handler runs on the service's single-thread
Tokio runtime. The device's `/usr/data` is UBIFS mounted `sync`, and the current
audio descriptor points to an unlinked file under the configured scratch
directory. The decoder also performs synchronous reads from this file.

Pause keeps the download controller alive and does not disable streaming
prefetch. The five-second read-ahead parameter is not a hard download-ahead cap;
background downloads can traverse the remaining file while paused.

The first ten-second write-only syscall trace (`scratch-io-1`) caught only eventfd
writes, not scratch writes; it was too late in the download to test this
mechanism. A subsequent bounded trace intended to cover a fresh Next request
(`scratch-io-new-track-1`) lost SSH responsiveness before INFO returned, so Next
was never sent and that capture is inconclusive. Tracing itself can perturb
timing. Do not rerun an idle trace and call it evidence against this mechanism.
Its remote watchdog was set to 20 seconds, but cleanup could not be confirmed
after the connection was lost. Later TCP checks found SSH and the receiver port
refusing connections; the next device session must first check boot identity,
running binaries and leftover diagnostics before measuring or deploying again.

Implemented for the next experiment: move serialized writes to an awaited blocking worker so they
cannot freeze the async runtime. Keep the existing four-chunk bounded channel,
publish bytes only after a successful write, and preserve cancellation and
writer lifetime. Tests stall a synthetic writer to verify runtime responsiveness,
no early publication, cancellation/error behavior and ordinary runtime shutdown.
The worker remains owned by Tokio if the fetch future is dropped; ordinary
runtime destruction waits for it. Stop/Player join alone does not prove every
write completed, and an in-progress filesystem syscall cannot be interrupted.
Scratch reservations remain held until both descriptors close. The 64 MiB
reservation budget is a byte limit, not a small global writer-count limit.

This does not remove flash-dependent decode waits. A fixed
ciphertext window is a possible later step; older research overlays are donor
source, not a shipping implementation. Do not substitute a whole-track RAM
spool, change filesystem mount flags, or write the user's SD card.

## Size-aware quality selection

Review caught a regression in unconditional 320 kbps selection: a long track's
preferred file can exceed the unchanged 32 MiB scratch-file limit while its
160 kbps alternative fits. The updated preparation path probes validated CDN
range headers after key acceptance and before binding the chosen file. It uses
the same initial range and parser as playback, drops the response without
consuming the body in the application, and checks the configured per-file
limit. This adds a bounded header request per accepted candidate; it does
not mean zero bytes transfer over the network.

Explicit per-file rejection tries the next quality. Failed network, malformed
headers and missing configuration abort; they do not masquerade as file limits.
All qualities rejected for size produce a device scratch error, not an
unplayable-row result that would silently skip the queue item. The complete
metadata/key/size search shares the existing 30-second preparation deadline.
Spool creation still checks and reserves aggregate capacity/free space under its
lock. Those transient checks must not run during preparation: on natural end the
old decoder retains its unlinked file until the prepared Load replaces it. A
preflight free-space snapshot would falsely refuse or downshift a next track
that fits after retirement. Runtime space exhaustion can still prevent loading;
this change does not raise any limit or promise that every 320 kbps file fits.

## Host validation and next device candidate

Source commit `76a9ce0` passed `DISC_SKIP_FETCH=1 scripts/test-native.sh`:
178 service tests, nine audio unit tests, three trust tests, 2,493 helper
self-checks, four volume tests and 17 DACP tests. The audio tests include
blocked writes, cancellation, runtime shutdown, response-size validation and
per-file admission. The unchanged `shared_filesystem_policy_regression` fixture
needs its separate disk-backed Linux scratch harness and was not run here.

`DISC_SKIP_FETCH=1 scripts/build-native.sh` completed the MIPS build. Candidate
SHA-256: `afb90c54c996862437e104dee3f8aab8b1a934e48c1b95803f2960451341f5d8`.
It includes write isolation and size-aware quality selection, unlike the
`3c8ecbeb` candidate measured above. It has **not run on the DISC**. Keep helper
`92b337d8` and UI `db24c538` unchanged for its first controlled comparison.

Host logs: `build/native-tests/final-console.log`, `build/native-tests/tests.log`
and `build/native/build.log`. These ignored build artifacts are development
evidence, not release assets. SSH access must be restored before the comparison;
do not infer that the old RAM deployment survived a possible reboot.

## Acceptance still needed

- Reproduce and reduce the long gaps; correlate storage operations with timing.
- Sustained on-device 320 kbps decoding after the storage change, including
  pause/resume, explicit Next and natural progression with CPU/RSS measurements.
- Listening confirmation specifically for the user's intermittent stutter.
- If it persists with healthy sender timing, inspect receiver jitter-buffer/clock
  behavior; do not equate downstream ALSA occupancy with decoded content quality.

Firmware installation and cold boot remain separate release acceptance work.

## Historical build notification: 15 October

The delayed `standard-packet-timing-mips-build-v1/build-2` notification belongs
to the older research checkout, not this production candidate. Its captured
stdout reports `SOURCE_ADMISSION_OR_PHASE_HOLD`, category `ATTACHMENT_CAPTURE`,
with `execution_authority: false`, `runtime_qualified: false` and zero hardware
actions. The outer collector reaped the child and confirmed the process group
absent; its exit code was one. This is a held experiment, not a qualified compiler
or device result. Preserve it without rerunning the old pipeline. It does not
invalidate the separately completed `afb90c54` MIPS build above.

Original capture: `/private/tmp/disc-dpcm-build2-root-standard-timing-mips-build2-capture-1-20261015/`
(`stdout.log` and `stderr.log`). The inner experiment's own hold remains unresolved.
