# Device test log

Short record of what was checked on a real DISC, newest first. Screenshots stay on the development Mac
(`artifacts/device-testing/<date>/<label>` in the research tree); this log keeps the outcome.

## 2026-10-16

| What | Build | Result |
|---|---|---|
| Repo-built player + helper replace the research binaries (RAM, `tools/device/run-native.sh repo-1`) | native `eeb0f5bd`, helper `648217af` (main `215769f`) | PASS. Saved sign-in restored without pairing; Liked list with artwork; Select → Playing gen 2, PCM 454,656 samples in ~5.1 s (real time); helper start phase 6 (includes the receiver-volume ACK); stock PCM RUNNING. Pause froze PCM at 2,703,488; Resume advanced; Next → gen 3 Playing. Audibility not listened to (user away). |
| Spotify Home mini-player cover | UI `9f9d92a8` | PASS. Real cover on the card; Now Playing opened 0.6 s later with the cover already shown. |
| Now Playing redesign (UI-1) | UI `aa6cbf8b`..`76b0eee0` | PASS. Real cover, ring 3:46/4:41 tracking, no floating Stop/badge. |
| Home card opens Now Playing (UI-4) | UI `3c5942a9` | PASS after fix (was bouncing to Spotify Home: showing the screen re-pins native). |
| UI hot-restart during playback | UI deploys | Intermittent: once gen 28 failed with helper terminal code 1 (N-8); a later restart kept playing. |
| Round Search keyboard (UI-2) | UI `e1c071ed` | PASS. Typed "qwertyuiop" (all 10 incl. edge keys) and "tyla"; Search returned Water / CHANEL / PUSH 2 START with art. One early 't'→'y' tap at 0.4 s spacing was dropped once; not reproduced in later runs. |
| Playback across a UI hot restart | UI `e1c071ed`, native repo-1 | Root cause of the two failures: deploy-ui.sh gave the new UI a stale DISC_AUDIO_HELPER_PATH, so the receiver guard did not see the running helper and local init (0657 8) tore the receiver down (sink_write → terminal 6). Fixed in the script (helper path from the running player); re-test kept playing 15 s past the 9 s timer. Installed paths match on a flashed device. |
| Performance baseline during Spotify playback | native repo-1, helper `648217af`, UI `e1c071ed` | RSS: native 15.0 MiB (HWM 15.1), helper 2.9, mq_ui 6.3 (HWM 8.0), stock mq_player 22.0 (HWM 29.7); 23.8 MiB available. CPU (10 s): stock `rtsp_conversation` thread ~96% of a core (pure user-space spin, issue #28), native ~23%, system ~66% busy. Paused: RTSP closed, spin stops. |
| Protocol v8 player + UI-3 lists | native `717b286e`, helper `648217af`, UI `d82da86f`/`87f3e144` | PASS: saved sign-in; Liked "Songs 1-20" with art on lower rows; finger-scroll to the end loaded "Songs 21-40" automatically with Previous above; Now Playing time from native position (0:08 / 1:35 consistent with PCM); shuffle on (green + dot) and repeat context confirmed by native's queue view. |
| Unplayable tracks | native `717b286e` | FAIL (product gap): Liked #22 "KINNA SONA - LoFi Flip Mix" is refused by the AP audio-key service (`qualification_audio_key_diagnostic` cause ap_refused, refusal_code 1) every time; when autoplay reached it after a natural end (terminal code 1 = DecoderExhausted, normal) the queue stopped as failed. Needs alternative-file retry and skip-to-next. |
| Mini-player label | UI `87f3e144` | Bug: "Couldn't play this track" wrapped to two lines in the pill; fixed (fixed-height label) in the next build. |
| Like (save) live | native `717b286e`, UI `3512e815` | PASS: an idempotent save of an already-liked track (via tools/device/catctl) returned accepted, readback saved=true, and native then advertised save:1. Now Playing shows a solid green heart for a liked track; natural progression Water → Through the Valley worked and playback survived the UI restart. Did not toggle a heart (would reorder the user's Liked Songs). |
| Receiver CPU fix (#28): OPTIONS keepalive every 5 s | helper `1a5847c3`, native `717b286e` | PASS: during playback the stock `rtsp_conversation` thread dropped from ~96% of a core to ≤2 ticks/20 s; whole device went from ~34% idle to ~83% idle (2 cores). Remaining receiver cost: digital_thread ~2%, player_thread ~1%, rtp_receiver ~0.5%. PCM kept advancing (gen 2). Audibility not listened to. |
| DACP hardware-key server round 1 | helper `61c6fb43` | FAIL: session A published `iTunes_Ctrl_56B29BB6CB904862` (lo+wlan0, 127.0.0.1:38939); one DACP `nextitem` via busybox wget did not advance the queue and the publication + listener vanished (helper/PCM kept running). A later session never published (pin likely refused native's `loading` phase). Sent back to Codex (round 2). Physical keys not yet tried. |
| DACP round 2 | helper `92b337d8` | FAIL, cause found: after publication the stock mq_player killed and restarted avahi-daemon (its "client collision … restart daemon" path); avahi-publish exited, respawns failed with "Daemon not running", worker gave up. A second session never published (pin refused). Captured with strace (native discards helper stderr). Round 3 with Codex. With no publication avahi-daemon stays up >2 min during playback. |
| Album/playlist header (UI-6) | UI `2ad8dfaa`, native `717b286e` | PASS: Albums → "Serotonin Dreams" opened on its real cover, name, "Album songs 1-11", Play and Shuffle. Shuffle started a random album track (IDGAF) and native's queue view then showed kind album, shuffle true; Now Playing shows Album + green shuffle. |
| Unplayable tracks (N-11) | native `497f25ed`, UI `b2dad141`/`7a4e44da` | PASS: explicit Select of Liked #22 tried 3 alternatives (all AP-refused) and failed visibly; Next from #21 skipped #22 to "Scary Garry" (queue.skipped 1) and the UI showed "Skipped an unavailable song". Previous/Next through history correctly skip nothing. Transition polish verified: title/source held, no Stop mid-step. |

## 2026-10-17

| What | Build | Result |
|---|---|---|
| Fresh boot (device had rebooted; stock f919 UI, no mqueue) → main's build from RAM | native `5f8542bd`, helper `eea24f36`, UI `2111de73` | PASS: saved sign-in restored with no pairing; INFO advertises art, lyrics, page 20, position, queue, recent, repeat, save, search_categories, seek, shuffle. |
| Lyrics live (v8.3) | same | PASS: "Far Away" (BoyWithUke) showed real synced lyrics, the sung line bright and centred, "Lyrics by Musixmatch". |
| Seek | same | PASS: native seek (catctl) to 100 s → position 101 s and real-time PCM; ring drag 3 → 6 o'clock → control_pending, then 72.2 s = 50 % of 2:24. A drag that starts at 12 o'clock is taken by the header button (expected). Audible check pending (Mac mic blocked). |
