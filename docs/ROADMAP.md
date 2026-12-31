# Riffnook roadmap

Public name: **Riffnook** (owner decision, 20 October 2026), formerly SpotiDisc. Internal identifiers remain unchanged.

Updated 30 December 2026. [Open issues](https://github.com/ParthJadhav/disc-spotify/issues?q=is%3Aissue+is%3Aopen)
track remaining work. The original milestone tables below are historical.

## microSD preview

The [standalone app](../sdapp/README.md) targets stock V2.73. Physical installation,
Wi-Fi, playback and return to the stock player still need [verification](RELEASING.md#microsd-preview-stock-v273).

## Current release

[Alpha 2](../CHANGELOG.md) has installers for Apple Silicon, Windows x64 and Linux x86-64.
The Windows package uses the same player build. See [installation](INSTALL.md) for the
unsigned Windows app, WSL setup and stock recovery. Keep development SSH images private.

## Evidence for completed work

- The [DISC log](DEVICE-LOG.md) records both Home and mini-player navigation (#4),
  radio on track end (#13), synchronized lyrics (#14), categorized search and artist pages
  (#15, #46), and a cold boot with the saved sign-in (#21).
- The [catalog contract](../native/CONTRACT-v8.md) defines per-session Recent (#18) and
  advertising Save at sign-in until a refusal (#30). The [seek measurements](research/seek-resilience.md)
  cover the progress watchdog and indexed rewind (#65). Clock retries have a persistent
  T-01 regression in `trouble_test.c` and geometry scene E19d (#70).
- [Builds](BUILDING.md), [releases](RELEASING.md) and the [changelog](../CHANGELOG.md)
  cover the repository builds, CI, image recipe and installers (#20, #22, #23, #25, #31).
  Installer tests check stock owner, mode and link preservation (#58).
- [Source and notices](../THIRD_PARTY.md) and the [privacy and support guide](PRIVACY.md)
  cover naming, licensing and sanitized reports (#26, #27).
- [Player controls](SPOTIFY-UI.md) and the real-pointer tests cover Home, retrying a
  known song, gesture ownership and the paired heart and lyrics controls (#5, #7, #43, #45).
  When the song cannot be identified safely, the user picks it again.
- The [shared source module](DISKOS-FLAVORS.md) builds on diskOS 1.2.1 and Disco 2.5.9
  without replacing the shipping host (#60). The [support guide](SUPPORT.md) includes
  the offline signed status notice (#62). It does not automatically fetch notices.
- The [player command rules](../ui/spotify_gate.c) now build and run independently
  of the screen. Separate deadlines let a queue change settle while Pause is in flight (#63).
- The [native service](../native/service/src/enrollment.rs) separates sign-in storage
  from IPC, shares request handling and keeps qualification commands out of normal builds (#64).

## Remaining decisions and device checks

A Spotify Connect target (#16) is on hold pending the [client ID decision](PRODUCTION-SPOTIFY.md#41-our-own-client-id).
Automatic helper replacement (#17) recovered in some device tests, but the receiver
handshake still timed out in others. Recheck under active playback and across sleep.

A newer Premium account needs its own playback test (#61). Hardware buttons (#8),
Bluetooth headphones (#19), audible seeks (#42) and the signed updater's boot,
power-loss and space checks (#24, #32, #59, #137) need separate evidence.
[Update tests](UPDATING.md) using a simulated volume cannot measure NAND space returned
by the player's filesystem. See [the device log](DEVICE-LOG.md) for tested revisions.

## December development history

[Startup and browsing](research/browsing-costs.md) and the smaller service
passed CI in PRs #72 and #73. The [combined recovery candidate](research/fleet-readiness.md)
adds bounded connection queues, spreads saved sign-in retries after throttling,
and keeps account recovery available after a Premium refusal. Its evidence
comes from synthetic host tests and MIPS emulation. The DISC was unreachable.
The October device results above cover older binaries.

## October delivery history

PR #66 is merged at `03025ba`, and PR #67 at `3b11de4` adds exact-query and
library-request ownership fixes (including a missed-failure/Pause race).
PR #34 was closed as superseded. PR #35 remains a draft: its older audio
experiments are not qualified for adoption.

A personal-preview V2.57 image and macOS installer were built from `03025ba`.
They exclude PR #67 and subsequent work, use development update trust and have
not been qualified as a public release.

The track-preparation scratch fallback patch (#50), merged in PR #68, passes 345 host tests and the
MIPS build, with independent review clear; device validation remains outstanding.
See [design and regression scope](research/scratch-fallback.md).

Packaging follow-ups from #57 now select native/helper ABIs from artifact labels,
preserve them in installers, and restore the pinned-manifest tampering test.
The OTA schema and device startup profiling remain separate outstanding work:
[scope and evidence](research/artifact-float-packaging.md).

The public-brand rename to **Riffnook** updates the UI, installer and documentation. Host UI checks pass
(513 scenes / 405,374 assertions, plus sanitizers) and the MIPS UI builds successfully. Installer (39), integration
(14), firmware (66) and dependency-notice (15) tests pass. Independent circular UI review passed. The renamed build has not been deployed to the DISC. Changing the
notice-report title invalidates the prior template hash; regenerate reports for the next release candidate.

The reviewed native seek changes are committed as `fad050d` and pushed in
[merged PR #66](https://github.com/ParthJadhav/disc-spotify/pull/66). The pinned
adapters/runtime package are committed as `cc3bcf5`, and the free/open-source
support policy as `ecb2bdb`. A real unsigned Disco runtime bundle was built and
verified from a clean checkout: [evidence](research/portable-runtime-validation.md).
Incremental UI changes are committed as `6f266be`, and both initial adapter MIPS rebuilds
with that UI passed. Actual-flavor rendering subsequently exposed missing
launcher/theme/drawer integration and an inaccurate clearance metric; fixes and
final validation are tracked in [flavor UI validation](research/flavor-ui-validation.md).
On the DISC, temporary native `25c31d90` and UI `93cf9dad`
passed the initial runtime checks below. These updates were not flashed.

| Work | State / acceptance |
|---|---|
| Slow-link far seek (#65) | Stop-during-FLUSH review finding repaired and independent re-review clear. Final candidate `25c31d90` passes 14 seek, 9 additional resident-player, 8 sink/native-player and 13 playback-library tests plus MIPS build. Initial full service suite passed 327 tests before this repair. Device: 90% seek, immediate 80% seek in a 7-minute track, seek then Stop, fresh Play and transport controls passed protocol/PCM checks. Slow-link/held-FLUSH evidence remains synthetic host testing; audibility unverified this round. [Report](research/seek-resilience.md). |
| Quiet background errors | Review findings repaired and checked: hidden Home replies are dropped, old notices clear on state changes, and local-action failures use one neutral answer. Final host suite passes; device check pending. |
| Incremental Now Playing | UI `93cf9dad` passes 513 scenes / 405,464 checks, sanitizers and MIPS build; its historical horizontal-clearance metric did not prove radial glass margins. The reviewed replacement layout passes 513 scenes / 405,476 checks, sanitizers and a fresh MIPS build; it is not yet device-tested. Settings/lyrics cannot act on a new song under old metadata; reconnect titles stay consistent. One full repaint per track in host tests. Device screenshots confirm Home/Now Playing, real artwork and a scrolled library retaining its rows/position across Next. Continuous flicker measurement and error-path checks remain pending. [Measured results](research/ui-incremental-player.md). |
| Portable app and Disco (#60) | Pinned diskOS 1.2.1 and Disco 2.5.9 source adapters pass 14 host tests. Initial MIPS builds passed; the updated launcher/theme/drawer hooks pass actual-flavor host assertions across 23 theme/font cases. Final radial renders pass 4,389 checks and both final MIPS builds pass; source/build evidence is recorded. Shared unsigned runtime packaging passes 6 focused tests and independent review, including source archive provenance repairs. Physical flavor UI, receiver transitions, and host image/update integration remain unqualified. [Integration guide](INTEGRATING.md). |
| Open source with donations | Product decision accepted. No paywall or in-app donation prompts. Fresh-machine setup corrected; native/helper notice reports generated (256/29 packages), with reviewed, pinned supplements for all 21 native fallback cases and 15 passing notice tests. Inventory-preserving report reuse is independently reviewed. [Notice evidence](research/dependency-notices.md), [publication checklist](PUBLICATION.md) and [support plan](SUPPORT.md). The repository is public. Installer source coverage, packaging and donation destination remain pending. |

PR #66's GitHub Actions jobs did not start because GitHub reported failed account
payments or an insufficient spending limit. That run provided no test evidence. Later checks ran successfully for PRs #72 and #73.

The milestone tables below are the original issue inventory, not a statement
that every historical item is still unimplemented. Consult each issue and its
linked evidence before repeating a test.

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
