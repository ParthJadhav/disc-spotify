<p align="center"><img src="installer/soft-orbit.png" width="48" height="48" alt=""></p>

<h1 align="center">Riffnook</h1>

<p align="center">
  <b>An unofficial Spotify client for the SNOWSKY DISC.</b><br>
  Your library, search and lyrics on the round screen, streaming straight over the DISC's Wi-Fi.
</p>

<p align="center">
  <img src="docs/images/hero.png" width="880" alt="Four Riffnook screens on the round display: Home with a song playing, Now Playing with the cover filling the glass, Liked Songs, and synced lyrics">
</p>

## Install Riffnook

**[Website](https://www.parthjadhav.com/products/riffnook)** · [Installation guide](docs/INSTALL.md) · [Changelog](CHANGELOG.md) · [All releases](https://github.com/ParthJadhav/disc-spotify/releases)

### microSD app preview · stock FiiO V2.73

[FiiO V2.73](https://www.fiio.com/newsinfo/1156495.html) adds third-party apps to the SNOWSKY DISC.
If you already have that version, keep your firmware. No desktop installer or USB driver is needed.
The preview requires Spotify Premium, saved Wi-Fi and wired headphones. **Hardware testing is pending.**

1. [Download the preview ZIP](https://github.com/ParthJadhav/disc-spotify/releases/download/sd-preview-1/riffnook-sd-preview.zip) and extract it. Copy the folder to
   `apps/riffnook` at the root of your microSD card.
2. On the DISC, connect to Wi-Fi. Open **Browse Files → apps → riffnook → app.json → Install**.
3. Leave the card in, open **Riffnook** from Home and sign in at [spotify.com/pair](https://spotify.com/pair).

[Build from source](docs/BUILDING.md#microsd-app) · [App help and removal](sdapp/README.md) · [Privacy](docs/PRIVACY.md)

<details>
<summary>Legacy Alpha 2 firmware installer · FiiO V2.57 only</summary>

> [!IMPORTANT]
> This method writes firmware. Never use it on V2.73 or downgrade to run it.
>
> **Alpha 2** requires Spotify Premium, Wi-Fi and a SNOWSKY DISC already running **FiiO V2.57**.
> If your DISC runs an older version, install FiiO’s full V2.57 update first.
> Back up your files, charge the player and allow about 20 minutes.

| Your computer | Download | First step |
| --- | --- | --- |
| Mac with Apple Silicon | [Mac app](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-app-macos-arm64.zip) | Unzip and open **Riffnook Installer**. |
| Windows 10 or 11 x64 | [Windows app](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2-windows.1/disc-spotify-0.1.0-alpha.2-app-windows-x86_64.zip) | [Check the unsigned ZIP](docs/INSTALL.md#windows-10-and-11-x64), then **Extract All**. |
| Linux x86-64 | [Linux ZIP](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-installer-linux-x86_64.zip) | Extract it and [run the terminal installer](docs/INSTALL.md#mac-or-linux-terminal). |

Also available for [Mac Terminal](docs/INSTALL.md#mac-or-linux-terminal) and [Windows without the Riffnook EXE](docs/INSTALL.md#windows-without-the-exe).
Windows and WSL USB writes remain unverified on hardware.

1. **Prepare the firmware.** Follow your [computer’s steps](docs/INSTALL.md). The installer downloads and verifies
   the official firmware, then builds the image locally. On Windows, set up the USB driver first.
2. **Connect when prompted.** Power off the DISC. Hold **Volume Down** while plugging in USB.
   The screen stays black. Review the summary before confirming. Keep the computer awake and the DISC
   connected until verification finishes.
3. **Sign in.** Restart the DISC, join Wi-Fi and open Riffnook. Choose **Sign in** and enter the code at
   [spotify.com/pair](https://spotify.com/pair) on your phone.

[Installation help](docs/INSTALL.md#if-something-goes-wrong) · [Status and FAQ](docs/SUPPORT.md#status-and-common-questions) · [Privacy and saved logins](docs/PRIVACY.md)

</details>

## What it does

- **Plays your Spotify library.** Liked Songs, albums and playlists, with covers.
- **Searches** songs, artists, albums and playlists on a keyboard made for the round screen.
- **Shows what's playing** with a seek ring, shuffle, repeat and like, and the cover as a square or across the
  whole glass.
- **Scrolls synced lyrics** with the sung line in the middle.
- **Signs in once.** Type a code on your phone; the DISC remembers the sign-in after that.
- **Returns to the stock player.** Exit the microSD app with Back to play local music again.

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
  test DISC with older firmware builds. The microSD app has only been tested on computers.
- **Only the 3.5 mm headphone output has been tried.** Bluetooth and other outputs are untested, and a recorded
  listening test is still open.
- **Not every Premium account plays.** Some accounts sign in but are refused audio
  ([librespot #1649](https://github.com/librespot-org/librespot/issues/1649)), and Spotify can change its service
  at any time.
- **Free and open source.** All features are available without payment to the project.
  See [support and contributions](docs/SUPPORT.md).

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
| microSD app | [`sdapp/`](sdapp/) | V2.73 launcher, standalone UI entry point and direct wired playback through the DISC SDK. |
| Firmware UI (`mq_ui`) | [`ui/`](ui/) | The device UI in C and LVGL 9.2: a fork of the [diskOS](https://github.com/b0hemia/diskos) UI with the Riffnook screens added. |
| Player service | [`native/`](native/) | Rust on librespot 0.8: sign-in, the saved login, library, search, covers, queue and decoding. |
| Firmware audio helper (`disc-audio`) | [`helper/`](helper/) | Feeds the decoded sound to the stock player, so the DISC's own output path plays it. |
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
