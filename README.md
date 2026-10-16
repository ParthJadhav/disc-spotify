# DISC Spotify

Native Spotify for the **SNOWSKY DISC** (FiiO), a music player with a physically circular 360×360 touch display. Sign
in once on your phone, then browse your library, search and stream Spotify directly over the DISC's Wi-Fi. It plays
through the stock audio path (3.5 mm and the stock outputs) and works alongside the DISC's local music player.

> Status: **pre-release.** Playback, Liked Songs, Albums, Playlists, Search, artwork and Next/Previous work on real
> hardware. See [docs/ROADMAP.md](docs/ROADMAP.md) for what remains before the first public release.
> Requires Spotify Premium. Not affiliated with or endorsed by Spotify or FiiO.

## How it fits together

| Component | Path | Language | What it does |
|---|---|---|---|
| UI (`mq_ui`) | [`ui/`](ui/) | C, LVGL 9.2 | The whole device UI: a fork of the [diskOS](https://github.com/b0hemia/diskos) UI with the Spotify app (`spotify_catalog.c`, `catalog_ipc.c`, `spotify_art.c`). |
| Player service | [`native/`](native/) | Rust (librespot 0.8) | Spotify sign-in (device-code), saved login vault, catalog/library, artwork, queue, decoding. Serves the UI over `/usr/data/disc-spotify/catalog.sock`. |
| Audio helper (`disc-audio`) | [`helper/`](helper/) | Rust + C | Streams decoded PCM into the stock player's local AirPlay receiver, so the stock DAC/output path owns audio. |
| Artwork decoder | [`ui/tools/diskos_artdec.c`](ui/tools/diskos_artdec.c) | C | Out-of-process JPEG/PNG decode for covers. |
| Firmware | [`firmware/`](firmware/) | sh, Python | Init scripts and the image/installer recipe on top of diskOS. |
| Device tools | [`tools/device/`](tools/device/) | Python, C | SSH screenshot/tap/swipe, hot UI replace, status probes for development. |

## Build

See [docs/BUILDING.md](docs/BUILDING.md). Quick start for the UI:

```sh
scripts/build-ui.sh                                   # MIPS mq_ui + diskos-artdec into build/ui (≈30 s)
make -C ui/tests/spotify all OUT=$PWD/build/ui-tests  # host tests, renders every Spotify screen to PPM
```

Firmware image and portable installer: [installation](docs/INSTALL.md), [release workflow](docs/RELEASING.md).

## Licenses

The UI in `ui/` is derived from the diskOS UI and is **GPL-3.0-or-later** (see `ui/COPYING`). Everything else in this
repository is MIT unless a file says otherwise. Third-party notices: [THIRD_PARTY.md](THIRD_PARTY.md).
