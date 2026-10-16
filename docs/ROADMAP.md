# Roadmap to the first public release

Updated 16 October 2026. Each item has a GitHub issue; this page is the ordered plan. "Device" means the item is only
done after it was seen working on a real DISC (screenshots/taps over SSH, or a person listening).

## Where we are

Verified on the real DISC through native `497f25ed`, helper `92b337d8` and the current circular UI
(`db24c538`; app updates during this boot, no new firmware flashed):
sign-in once with a phone (spotify.com/pair), saved login across service restarts, Liked Songs, Albums, Playlists,
Search, artwork, Play/Pause/Next/Previous, automatic progression, audible output on 3.5 mm, hand-off to and from the
local player. Now Playing, round Search keyboard, scrolling lists, album/playlist headers,
like/shuffle/repeat, and skipping unavailable queue items have device evidence in
[DEVICE-LOG.md](DEVICE-LOG.md). Acoustic confirmation belongs to the specific builds listed there.

Current priority: [intermittent playback stutter and 320 kbps quality](https://github.com/ParthJadhav/disc-spotify/issues/33).
The candidate `3c8ecbeb` accepts 320 kbps and passes Pause/Resume/natural progression,
but a post-resume trace still has packet gaps up to 154 ms with high I/O wait.
The shipping flash spool performs blocking writes on the single-thread async
runtime. Write isolation, bounded pacing recovery and size-aware 320 → 160 → 96
selection now pass host tests and produce MIPS candidate `afb90c54`; the next
step is a controlled device comparison when Debug SSH is restored. Search
categories/artist navigation and device-session Recent are in draft PR #34;
keep that work separate from audio comparisons.

Not yet shippable: reproducible-build scripts, firmware layering, portable installer work and signed updates
now exist in the repository, but release installation/cold boot, recovery/update hardware acceptance,
storage headroom, licensing and remaining player/UI gaps still need closure. Host tests do not close these gates.

## Milestone 1: a UI people enjoy (beta on our own device)

| # | Item | Needs native | Notes |
|---|---|---|---|
| UI-1 | **Now Playing redesign.** Remove the floating Stop button and Spotify badge beside the cover. Cover with a circular progress ring, elapsed/remaining, Previous / Play-Pause / Next, a quieter secondary row (like, shuffle, repeat, queue). Stop moves out of the main surface. | position (N-1) | User-reported. |
| UI-2 | **Round keyboard for Search.** The stock keyboard is a square grid clipped by the glass, has two confirm buttons and a different visual style. Build a Spotify-styled keyboard that fits the circle, with one Search action and recent searches. | — | User-reported. |
| UI-3 | **Lists that scroll.** Replace "Show 5 more" paging with continuous scrolling and prefetch; rows clear the mini-player; top/bottom fade. | bigger pages (N-2) | |
| UI-4 | **Mini-player opens Now Playing.** Tapping the pill showed an empty list, then Home. | — | Bug seen on device. |
| UI-5 | **Home refresh.** Cover on the now-playing card, Recently played, tidy Account entry. | recently played (N-9) | |
| UI-6 | **Album/playlist detail header** with cover, title, Play and Shuffle. | shuffle (N-3) | |
| UI-7 | **Loading, empty, error, offline states** everywhere, including no Wi-Fi and signed-out onboarding. | — | |
| UI-8 | **Hardware keys and rim scroll** control Spotify (volume, play/pause, next/previous). | — | IMPLEMENTATION-4 gap. |
| UI-9 | **Split `spotify_catalog.c`** (1.8k lines) into home / lists / now playing / search / sign-in modules. | — | Code quality. |

## Milestone 2: player features

| # | Item |
|---|---|
| N-1 | Playback position and duration in the status reply (for progress and seeking). |
| N-2 | Larger catalog pages (5 rows per reply today, 8 KiB reply cap) and continuation for Search/Liked. |
| N-3 | Like/unlike, shuffle, repeat. |
| N-4 | Song radio after a searched song; defined behaviour at the end of a finite album/playlist. Verify live. |
| N-5 | Lyrics where Spotify provides them (probe exists, not deployed). |
| N-6 | Search categories: artists, albums, playlists, not only tracks. Artist pages. |
| N-7 | Spotify Connect target: control the DISC from the phone app (librespot supports this). |
| N-8 | Robustness: Wi-Fi drop/reconnect, token refresh, sleep/wake, helper restart. |
| N-9 | Recently played / Home shelf. |
| N-10 | Bluetooth headphone output (stock A2DP) while Spotify plays. Investigate. |
| N-13 | Intermittent stutter and high-quality streaming. Bounded pacing recovery and 320 kbps preference under device test; retain listening acceptance. [Research and measurements](research/audio-stability-quality.md). |

## Milestone 3: firmware anyone can install

| # | Item |
|---|---|
| F-1 | Reproducible builds of native and helper from this repo (Docker, pinned toolchain), with CI running all host tests. |
| F-2 | Correct boot: S99 starts the service with the shipping features on, `/dev/mqueue` mounted, stale socket recovery in native. Reboot acceptance with saved login. |
| F-3 | One image recipe that layers our files onto diskOS, built from this repo. |
| F-4 | Portable installer (macOS, Linux, Windows) that builds the image locally from the user's own FiiO V2.57 zip, so we never redistribute FiiO firmware. Uses diskOS's mask-ROM flasher and restore-to-stock. |
| F-5 | Signed combined UI/native/helper/artdec updates implemented (SD card + staged-download hook, startup rollback). Host/stock-tools QEMU tested; hardware cold boot, power loss and saved-login playback pending. See [UPDATING.md](UPDATING.md). |
| F-6 | Versioning, changelog, GitHub Releases, an "About" screen with the version. |
| F-7 | Licensing: publish GPL UI source, third-party notices, trademark-safe naming and icon use, Spotify Premium and "unofficial" disclaimer. |
| F-8 | Log export for bug reports (no account data). |

## Working agreements

- Every UI change is checked by the host tests (geometry against the round glass) and then on the device.
- The display is **physically circular**. Nothing interactive may sit outside the glass chord.
- Never commit credentials, account data, FiiO firmware or built images.
- Device recovery is diskOS's restore-to-stock; no automatic flashing from scripts.
