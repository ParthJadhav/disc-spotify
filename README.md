<h1 align="center">Riffnook</h1>

<p align="center">
  <b>An unofficial Spotify client for the SNOWSKY DISC.</b><br>
  Your library, search and lyrics on the round screen, streaming straight over the DISC's Wi-Fi.
</p>

<p align="center">
  <img src="docs/images/hero.png" width="880" alt="Four Riffnook screens on the round display: Home with a song playing, Now Playing with the cover filling the glass, Liked Songs, and synced lyrics">
</p>

<p align="center">
  <a href="https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-app-macos-arm64.zip"><b>Download for Apple Silicon</b></a>
  · <a href="docs/INSTALL.md#windows-10-and-11-x64"><b>Windows x64</b></a>
  · <a href="docs/INSTALL.md#windows-without-the-exe">Windows without EXE</a>
  · <a href="docs/INSTALL.md#mac-or-linux-terminal">Linux &amp; Terminal</a>
  · <a href="https://github.com/ParthJadhav/disc-spotify/releases">Releases</a>
</p>

> **Alpha.** Requires Spotify Premium and a DISC already running complete official FiiO V2.57.
> Unofficial and unaffiliated with Spotify or FiiO. [Read before installing](docs/INSTALL.md).

## What it does

- **Plays your Spotify library.** Liked Songs, albums and playlists, with covers.
- **Searches** songs, artists, albums and playlists on a keyboard made for the round screen.
- **Shows what's playing** with a seek ring, shuffle, repeat and like, and the cover as a square or across the
  whole glass.
- **Scrolls synced lyrics** with the sung line in the middle.
- **Signs in once.** Type a code on your phone; the DISC remembers the sign-in after that.
- **Keeps the DISC's own sound.** Audio goes through the stock output path, and the local music player still works.

<table>
  <tr>
    <td align="center"><img src="docs/images/keyboard.png" width="200" alt="Typing a search on the round keyboard"><br>Search</td>
    <td align="center"><img src="docs/images/album.png" width="200" alt="An album with its cover, Play and Shuffle"><br>Albums and playlists</td>
    <td align="center"><img src="docs/images/now-square.png" width="200" alt="Now Playing with a square cover and the seek ring"><br>Now Playing</td>
    <td align="center"><img src="docs/images/pair.png" width="200" alt="The sign-in screen showing a code to type on a phone"><br>Sign in from your phone</td>
  </tr>
</table>

<sub>The pictures are drawn by the real interface code on a computer and cropped to the circular 360×360 glass. The
songs, artists and covers are placeholders made up for them. They are not photos of a device or of a Spotify account.
To redraw them, see [BUILDING.md](docs/BUILDING.md#readme-pictures).</sub>

## Before you rely on it

- **It is pre-release.** Playback, the library, search, covers, lyrics, seek and Next/Previous have worked on our
  test DISC, with older builds than today's `main`. Recent changes have passed computer tests only.
- **Only the 3.5 mm headphone output has been tried.** Bluetooth and other outputs are untested, and a recorded
  listening test is still open.
- **Not every Premium account plays.** Some accounts sign in but are refused audio
  ([librespot #1649](https://github.com/librespot-org/librespot/issues/1649)), and Spotify can change its service
  at any time.
- **Free and open source.** All features are available without payment to the project.
  See [support and contributions](docs/SUPPORT.md).

## Install

Back up and charge the DISC. Unzip the Mac app, open **Riffnook Installer** and follow the prompts.
It builds your image locally and asks before writing. See [installation and recovery](docs/INSTALL.md)
or [privacy and support](docs/PRIVACY.md).

## Build from source

Set up the toolchain once with [BUILDING.md](docs/BUILDING.md#fresh-machine-setup), then:

```sh
scripts/build-ui.sh                                   # the device UI for the DISC (about 30 s)
make -C ui/tests/spotify all OUT=$PWD/build/ui-tests  # computer tests: draws and measures every screen
```

More: [contributing rules](AGENTS.md), [release workflow](docs/RELEASING.md),
[reusing Riffnook in other DISC firmware](docs/INTEGRATING.md).

## How it fits together

| Part | Path | What it does |
|---|---|---|
| UI (`mq_ui`) | [`ui/`](ui/) | The device UI in C and LVGL 9.2: a fork of the [diskOS](https://github.com/b0hemia/diskos) UI with the Riffnook screens added. |
| Player service | [`native/`](native/) | Rust on librespot 0.8: sign-in, the saved login, library, search, covers, queue and decoding. |
| Audio helper (`disc-audio`) | [`helper/`](helper/) | Feeds the decoded sound to the stock player, so the DISC's own output path plays it. |
| Artwork decoder | [`ui/tools/diskos_artdec.c`](ui/tools/diskos_artdec.c) | Decodes covers in a separate process. |
| Firmware | [`firmware/`](firmware/) | Init scripts, the signed app updater and the image recipe on top of diskOS. |
| Installer | [`installer/`](installer/) | Builds and flashes the image from the user's own FiiO file. |
| Device tools | [`tools/device/`](tools/device/queue-status/README.md) | Screenshots, taps and status probes over SSH for development. |

## Names and licenses

Riffnook was previously developed as SpotiDisc. Code, paths and binaries keep the older `disc-spotify` prefix on
purpose, because installed devices and updates depend on it. The Spotify logo is not used. Details:
[LICENSING.md](docs/LICENSING.md).

The [UI](ui/COPYING) and [audio helper](helper/COPYING) are **GPL-3.0-or-later**.
Other project code uses the [MIT license](LICENSE) unless marked otherwise.
See [third-party notices](THIRD_PARTY.md) for bundled dependencies.
