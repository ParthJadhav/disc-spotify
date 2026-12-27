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

Look only for `disc_sender_timing_v1` in the RAM service's private standard
error log. Match the last report to the correct action. A seek ends one
interval with FLUSH (state 3). Pause and Stop close the stream (state 4).
The next DATA starts a fresh timing interval. Compare the selected
`format` of the matching accepted `disc_audio_alternative_v1` event in
standard output. A preference alone does not identify the actual file.

The helper samples a monotonic clock after each successful audio datagram
submission. It reports the packet count, span from first to last packet in
microseconds, maximum gap in microseconds, and counts of intervals strictly
under 1 ms, over 30 ms and over 100 ms. One DATA block can produce several
packets in quick succession. The counters exclude the first wait, the hold
across a seek, network receipt and speaker output. They contain no media
bytes or identifiers. The helper omits the optional summary if it would
exceed the existing report size limit.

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
