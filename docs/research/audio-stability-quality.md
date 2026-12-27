# Playback timing and source quality

Issue #33 tracks intermittent stuttering on wired headphones. A successful
status poll cannot exclude short gaps. A steady sender cannot establish
what reached the headphones either. Keep the listening check open until
there is separate acoustic evidence.

## Measure a stream on the DISC

Use the [device checklist](../../tools/device/queue-status/README.md) and
build both components. The RAM launcher enables `DISC_PLAYBACK_DIAGNOSTIC=1`.
The native service passes just that opt-in flag to the helper alongside its
fixed minimal environment. The ordinary launch skips the clock reads and
leaves the lifecycle report unchanged.

Select the same test track through the UI, pause it, and run the cycle with
more than 80 seconds remaining. During the playing portion take a shorter
stable resource window from another shell. Use the same SSH master.

```sh
python3 -I -B tools/device/check_player.py cycle 60 --resume-paused
# In the second shell, after playback starts
python3 -I -B tools/device/check_player.py playing 50
```

Look for `disc_sender_timing_v1` in the RAM service's private standard
error log. Match the last report to the correct action. A seek ends one
interval with FLUSH (state 3). Pause and Stop close the stream (state 4).
The next DATA starts a fresh timing interval. Compare the selected
`format` of the matching accepted `disc_audio_alternative_v1` event in
standard output. A preference alone does not identify the actual file.

A failed stream can emit a separate `disc_sender_fault_v1` summary
(state 5). Keep it out of the successful windows. Both summaries count
periodic receiver OPTIONS requests in `keepalives` and record the longest
exchange in `max_keepalive_us`. A nonzero `keepalive_error` identifies a
failed keepalive using the control error codes in `helper/src/control.rs`.
A general control fault (kind 9) alone cannot identify the failed operation.

`max_after_keepalive_us` measures the largest packet gap ending at the
first submission after a successful keepalive in the same interval. The
gap includes pacing and may include the final padded STOP packet. Use it
to locate a delay, without assuming the request caused the entire gap.
Older reports omit these fields and are read as zero.

The helper samples a monotonic clock after each successful audio datagram
submission. It reports the packet count, span from first to last packet in
microseconds, maximum gap in microseconds, and counts of intervals strictly
under 1 ms, over 30 ms and over 100 ms. One DATA block can produce several
packets in quick succession. The counters exclude the first wait, the hold
across a seek, network receipt and speaker output. They contain no media
bytes or identifiers. The helper omits the optional summary if it would
exceed the existing report size limit.

To locate a long interval, compare `max_gap_packet` (one-based index of
the packet ending the first largest gap in microseconds) with `packets`.
`padded_stop_gap_us` is the interval before the zero-padded final partial
packet, when STOP had one to submit. Older summaries lack these fields.
Zero means there is no measured value to attribute. A single >100 ms gap
on the final padded packet after end-of-stream silence has a different
cause from an equally long gap in the middle of playback. Always keep
the full counters, including that last interval.

## 160 kbps baseline, 27 December 2026

RAM service `e02a4e3e`, helper `cbcc5945`, UI `6850cb21`. The first minute
lost its SSH connection near the end. The device-side report survived, and
the track was paused on reconnect. The associated resource observation
was invalid and discarded.

| Segment | Packets | Span (s) | Maximum gap (ms) | Under 1 ms | Over 30 ms | Over 100 ms |
|---|---:|---:|---:|---:|---:|---:|
| First resume | 7,556 | 60.345 | 25.780 | 4,070 | 0 | 0 |
| Second resume | 7,556 | 60.331 | 25.310 | 3,974 | 0 | 0 |
| Before a live seek | 580 | 4.613 | 23.745 | 294 | 0 | 0 |
| After the seek | 1,211 | 9.666 | 23.836 | 599 | 0 | 0 |

Over 50.53 s within the second resume, the native service used 4.91% of
one core and 12,588 KiB RSS, the audio helper 2.24% and 3,100 KiB, the UI
1.40% and 8,772 KiB, and the stock player 7.73% and 22,440 KiB. Available
memory at the end was 37,812 KiB. PCM advanced by 4,453,376 interleaved
samples. Next and Previous each started a fresh stream. Neither short
segment exceeded 30 ms between submissions. These samples did not reproduce
a long gap. No listening result was available.

## Late audio blocks

A late decoder block used to wait another block duration before it could
leave. A new live stream still primes immediately. After that, a block
up to 100 ms late leaves immediately while the following blocks stay on the
original clock. Beyond 100 ms the current block starts a new clock. This
limits how much earlier audio can be sent in quick succession after the
overdue block. The block itself can contain up to 4,096 frames. The discard
sink and end padding retain their lead-in.

A deterministic test alternates runs of 128 and 1,024 frames. Over 1,024
blocks with 16 delays of 35 ms, the previous implementation took 19.136 s
for 18.576 s of media after priming. The longest wait was 58.219 ms. The
updated clock finishes in 18.576 s and the longest wait is 35 ms. The
test also checks cancellation, a late acknowledgment on either side of
the recovery limit and the first future deadline after catching up.

The same DISC, UI and helper with RAM service `4874811c` repeated the two
160 kbps minutes. Each window sent 7,562 packets. The maximum gaps were
25.120 ms and 24.871 ms, with none over 30 ms. The first resource sample
was discarded because the remote-control publisher changed. In the
second 50.51 s resource window, native used 4.87% of one core and 12,580 KiB
RSS, the helper 2.24% and 3,100 KiB, the UI 1.48% and 8,768 KiB, and the
stock player 8.06% and 21,496 KiB. Available RAM ended at 38,004 KiB.
Both builds stayed below 30 ms on these particular one-minute windows.
The simulated delay test is the evidence for the timing correction.

A separate natural advance after a seek near the end of a track produced
one gap of 160.358 ms. The normal end path sends 50 silent 352-frame blocks,
allows 160 ms of playout, then sends STOP. A partially filled final packet
is padded and submitted on STOP. That sequence could explain the observed
gap. This summary has no packet index, so it cannot establish where the
gap occurred. Keep end-of-track measurements separate from steady playback.

With packet position reporting, a repeat of that 160 kbps near-end test
on the DISC produced one gap over 30 ms. The 160.359 ms interval was
on packet 738 of 738 and matched the padded STOP interval exactly.
The following track reached 4,387 packets with a peak gap of 24.857 ms.
SSH disconnected during that track, so the laptop's final pause needed
a reconnect. The on-device timing summaries survived. This identifies
the long interval in the repeat run only. It leaves the question of
intermittent audible stutter open.

## Higher source quality on the DISC, 27 December 2026

Native `fa00a3c4` prefers an eligible 320 kbps Ogg Vorbis source. It retains
the RAM-only scratch limits and 20 MiB reserve. The same 179.368 s test track
used 8,262,117 bytes instead of 3,330,599 bytes. These are variable-rate
files, so the actual ratio varies by track. The helper and UI were unchanged
from the packet position check.

| 320 kbps segment | Packets | Span (s) | Maximum gap (ms) | Under 1 ms | Over 30 ms | Over 100 ms |
|---|---:|---:|---:|---:|---:|---:|
| First resume | 7,564 | 60.356 | 25.919 | 2,635 | 0 | 0 |
| Second resume | 7,564 | 60.349 | 26.140 | 1,867 | 0 | 0 |
| Before a live seek | 347 | 2.763 | 23.388 | 81 | 0 | 0 |
| After the seek | 1,098 | 8.749 | 23.899 | 247 | 0 | 0 |

Each resume contained a 50.52 s resource observation. Native CPU was
6.30% and 6.74% of one core with 12,404 and 12,400 KiB RSS. Helper CPU
was 2.73% and 2.99% with 3,104 KiB RSS. The UI used 1.49% and 1.46%
with 8,772 KiB RSS. Stock player CPU was 7.97% and 7.95% with 20,176
and 21,496 KiB RSS. Available RAM ended at 34,628 and 33,352 KiB.
These samples show the extra cost on this track. They cannot establish
a change in what someone hears.

A live seek to 45 s reached 44.995 s, advanced 630,784 samples over 19
observations and paused. After seeking near the end, the next track also
used 320 kbps and played through a four-second guarded check. The single
long interval in the outgoing stream ended on its padded final packet.

| Duration (s) | Accepted kbps | Exact bytes | Why higher rates were skipped | First observed 90% seek (s) |
|---|---:|---:|---|---:|
| 434.720 | 320 | 17,725,235 | None | 6.289 |
| 743.760 | 160 | 13,798,457 | 320 estimate would cross the RAM reserve | 7.676 |
| 1,525.826 | 96 | 15,948,626 | Both estimates exceed 32 MiB | 7.481 |

These paused seeks started shortly after selection and include SSH polling.
All three finished within 23 ms of target. For the longest track, the initial
range started two requests and first PCM took 5.395 s. Lower source quality
does not guarantee a quick start. The two lower rates both passed short
resume and pause checks. Stop released the last scratch file.

## Selecting a server on first data, 27 December 2026

A loopback server sent a matching partial response and then held its body.
The old selector chose that server at the headers. With multiple locations,
the selector now waits for at least one checked, nonempty chunk and retains
it for the normal reader. The delayed alternative delivered the requested
bytes exactly once on the DISC. A sole location still uses the receiver's
one retry at the first missing byte, including byte zero.

On RAM native `c2414fe1`, Search, Next, Previous, natural advance and two
more selections reached PCM in 1,127, 1,222, 782, 852, 650 and 692 ms.
All six used one of three available servers with no second request.
The measured header-to-data interval rounded down to 0 ms in each case.
The slowest selection spent 585 ms before media preparation. There was
one 30.491 ms gap early in the successor and a 160.541 ms final padded
STOP interval on its predecessor. These measurements do not identify
the cause of earlier slow starts or establish an audible difference.

## Paused playback after helper exit, 27 December 2026

The player retained its decoder and queue while paused. With the original
test build, removing the helper during that pause left Resume and Next
unable to start output. Restarting only the helper still left a race on
the DISC. Its mode switch could reset a responsive receiver between the
initial readiness check and the next playback request. The second OPTIONS
exchange failed in 9–14 ms on three consecutive trials.

The service now rechecks the child before it admits a new load or resume.
The helper tries the receiver first and sends one mode switch only after
connection refusal. On the DISC, two Resumes kept the original generation,
Next and Previous preserved the radio queue, and Resume after a seek near
the end advanced naturally. Each action followed a separate confirmed
exit of the paused test helper. The eight stream starts took 263–445 ms
from START through receiver setup. See the [device log](../DEVICE-LOG.md).

This test covers outages while paused. It provides no evidence about
sound at the headphone jack or an exit during a DATA request.

### Periodic receiver requests on the DISC

With service `4fc03ba6` and helper `b9cd28e8`, a 320 kbps selection and
two resumes on the same generation produced the following intervals.
The last two rows each include a separate 50 s or longer process sample.

| Action | Packets | OPTIONS | Longest exchange (ms) | Largest gap after reply (ms) | Largest gap (ms) | Gaps over 30 ms |
|---|---:|---:|---:|---:|---:|---:|
| Start, 10 s | 1,308 | 2 | 56.871 | 58.382 | 58.382 | 3 |
| Resume, 60 s | 7,558 | 11 | 132.188 | 132.450 | 132.450 | 5 |
| Resume, 60 s | 7,569 | 12 | 1.394 | 23.373 | 24.604 | 0 |

The largest gap in the first minute ended on packet 630, near the first
five-second OPTIONS exchange. The helper acknowledged the previous DATA
before sending OPTIONS but waited for the reply before reading more DATA.
The UI averaged 16.01% of one core in the first minute's sample and 0.97%
in the second. The receiver and system load varied. Use a delayed reply
fixture to test the ordering independently. The microphone was unavailable.

### Reading OPTIONS replies while sending audio

With service `4fc03ba6`, helper `314bcbf5` and the same 320 kbps selection,
the sender polled the pending OPTIONS response alongside DATA. Only one
control exchange can be outstanding. A partial response cannot extend the
750 ms deadline or pass validation. STOP and FLUSH first drain the reply
and check for newly queued receiver requests.

| Action | Packets | OPTIONS | Longest exchange (ms) | Largest gap after reply (ms) | Largest gap (ms) | Gaps over 30 ms |
|---|---:|---:|---:|---:|---:|---:|
| Start, 10 s | 1,303 | 2 | 36.181 | 18.519 | 25.613 | 0 |
| Resume, 60 s | 7,563 | 12 | 88.189 | 22.952 | 26.992 | 0 |
| Resume, 60 s | 7,569 | 12 | 0.946 | 23.364 | 24.995 | 0 |

UI CPU in the two resource samples was 26.01% and 0.92% of one core.
The 88.189 ms exchange outlasted every packet gap in that interval.
A separate selection later stalled for 443.270 ms before the first
periodic exchange. That delay remains outside the scope of this change.

For a controlled test, the MIPS fixture in `scripts/test-managed-audio.py`
withholds half a valid reply until an audio datagram and DATA acknowledgement
arrive. The old helper timed out waiting for a packet. The updated helper
sent both, then held STOP until the rest of the reply arrived. Separate
cases cover an incomplete reply with no further DATA, rejection, cancellation,
and receiver resend requests during STOP and FLUSH. The test checks sender
behavior only.

### Headroom when streaming starts

With `DISC_PLAYBACK_DIAGNOSTIC=1` the service emits two more numeric
events. Both describe the encrypted input to the decoder.

- `disc_audio_buffer_v1` records the decoder offset, consecutive bytes
  ready from that offset, consecutive bytes requested there and the
  nominal bytes per second on entry to streaming mode. A request includes
  bytes that have arrived. Never add the two counts.
- `disc_audio_wait_v1` records the first eight successful read waits of
  at least 20 ms per stream. It reports the starting offset, ready bytes
  after the wait, streaming mode and elapsed microseconds. This can
  include seeks. A blocked input read can overlap buffered playback.
  Cancellations and failed reads are outside this count.

The first range now combines the existing startup and playback windows.
At nominal 96, 160 and 320 kbps that asks for 72, 120 and 240 KiB,
respectively, with a hard upper bound of 256 KiB. Each chunk becomes
readable as it lands. Skipping early or racing a second CDN can cost
extra network bytes. The scratch file, four-frame queue and memory
admission test keep their existing limits.

On the DISC, an adaptive HTTP/1 read delivered 120 KiB in a single
frame during the new loopback test. The audio reader rejected it at
64 KiB and the test timed out. Both Linux and MIPS emulation had passed.
The shared client now limits the HTTP/1 buffer to 64 KiB too. This
also constrains unusually large response headers. Catalog bodies still
span multiple reads under their own limits, including a 1 MiB chunked
reply in the host tests.

Run `scripts/test-native-audio-mips.sh --device` with the player
stopped. The loopback server withholds the remainder of the first
response until the reader consumes an 8 KiB prefix. It then stalls
the next GET. The 64 KiB request left only 56 KiB for playback. With
the new window the reader can consume five nominal seconds at 320 kbps
and release the fetch task and its permit before the server closes.

On the DISC, four old and seven new 320 kbps starts all entered streaming
mode at byte 7,335. The requested coverage remaining there rose from
58,201 to 238,425 bytes (1.42 to 5.82 nominal seconds). Actual ready
bytes varied from 8,466 to 31,745 before and 8,464 to 68,038 after.
The case for this change is the extra coverage once that response
arrives. Live first PCM ranged from 684–2,065 ms before and 664–7,315 ms
after. The slowest trial spent 4,382 ms opening the stream and tried
two hosts. These runs do not establish a startup speedup.

Two input waits during a paused seek lasted 64 and 181 ms. No observed
sender gap exceeded 30 ms in either set. These short trials cannot
explain the earlier 443 ms delay or establish how playback sounded.
