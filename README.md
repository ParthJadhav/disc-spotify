# Riffnook

Previously developed as SpotiDisc. Internal `disc-spotify` identifiers remain unchanged for compatibility.

Riffnook is an unofficial Spotify client for the **SNOWSKY DISC** (FiiO), a music player with a physically circular
360×360 touch display. Sign in to Spotify once on your phone, then browse your library, search and stream directly
over the DISC's Wi-Fi. It uses the stock audio path and works alongside the
DISC's local music player. The 3.5 mm headphone route has been verified on our
test device; other output routes require separate qualification.

> **Riffnook is an unofficial client for the SNOWSKY DISC. Requires Spotify Premium. Not affiliated with or endorsed
> by Spotify or FiiO.**
>
> Status: **pre-release.** Playback, Liked Songs, Albums, Playlists, Search, artwork and Next/Previous work on real
> hardware. See [docs/ROADMAP.md](docs/ROADMAP.md) for what remains before the first public release.

Sign-in does not guarantee playback for every account. Upstream reports include
accounts that authenticate but cannot obtain audio keys; see
[librespot issue #1649](https://github.com/librespot-org/librespot/issues/1649).
Spotify service changes can also interrupt compatibility.

Riffnook is being prepared for a **free, open-source release supported by optional donations**.
All features remain available without donating. See [status and troubleshooting](docs/SUPPORT.md)
and [how to remove your saved sign-in](docs/PRIVACY.md#how-do-i-remove-my-sign-in-before-lending-selling-or-restoring)
before lending or restoring a DISC.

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

On a new machine, follow [the toolchain setup](docs/BUILDING.md#fresh-machine-setup)
first. With the builder and soft-float UI SDK provisioned:

```sh
scripts/build-ui.sh                                   # MIPS mq_ui + diskos-artdec into build/ui (≈30 s)
make -C ui/tests/spotify all OUT=$PWD/build/ui-tests  # host tests, renders every Spotify screen to PPM
```

Firmware image and portable installer: [installation](docs/INSTALL.md), [release workflow](docs/RELEASING.md).

## Integrating with another firmware

Firmware maintainers can reuse the native player and audio helper, then compile
the Riffnook screens into their UI through a host adapter. Start with
[docs/INTEGRATING.md](docs/INTEGRATING.md) and the
[runtime build package](firmware/app/README.md). The supported audio platform is
currently FiiO DISC V2.57. This is a source integration, not a universal binary
plugin: the host still owns navigation, audio handoff and signed updates.

## Naming

The product name is defined once per language: `ui/product.h` (`PRODUCT_NAME`, `PRODUCT_DISCLAIMER`) for the UI and
`installer/product.py` for the installer and release packaging. Internal identifiers keep the legacy `disc-spotify`
prefix on purpose: the repo, paths such as `/usr/data/disc-spotify/`, the catalog socket, `S99disc_spotify`, `DISC_*`
environment variables, binaries, archive names and protocol fields. Installed devices and the update path depend on
them. The Spotify logo is not used; see [docs/LICENSING.md](docs/LICENSING.md) section 3.6.

## Licenses

The UI in `ui/` is derived from the diskOS UI and is **GPL-3.0-or-later** (see `ui/COPYING`). Everything else in this
repository is MIT unless a file says otherwise. Third-party notices: [THIRD_PARTY.md](THIRD_PARTY.md).
