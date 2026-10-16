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
