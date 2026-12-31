# Riffnook releases

The version on the DISC is in **Settings → About**. The final digits after
`+` identify the source revision. The installer can change independently.

## Unreleased

- Added an experimental microSD app for stock FiiO V2.73 with its own launcher and wired audio.
  Hardware validation is pending. The legacy Alpha 2 firmware installer still targets V2.57.

- Mac and Windows now show **Choose ZIP…** only if firmware download or verification fails.
  The terminal installer downloads firmware by default. You still confirm before writing to the DISC.
- Soft orbit replaces the record icon in the installers and on the player.
- Home shows cover art on supported layouts and opens playback errors so you can retry.
- A swipe to go back or open quick settings no longer drags the seek ring.
  A held finger cannot seek into the next track.
- Now Playing keeps the heart in place while it checks whether a track is saved.

## [0.1.0-alpha.2-windows.1](https://github.com/ParthJadhav/disc-spotify/releases/tag/v0.1.0-alpha.2-windows.1)

Windows 10 and 11 x64 get a guided installer. The ZIP is unsigned. Verify the
checksum before opening it. The player software is the same as Alpha 2.

## [0.1.0-alpha.2](https://github.com/ParthJadhav/disc-spotify/releases/tag/v0.1.0-alpha.2)

The Mac app guides you through installation and stock recovery. You can
also use a terminal on Apple Silicon or Linux x86-64. Setup downloads and
verifies the official firmware or accepts a local ZIP.

## [0.1.0-alpha.1](https://github.com/ParthJadhav/disc-spotify/releases/tag/v0.1.0-alpha.1)

First Apple Silicon installer preview. It builds a custom image on your Mac
from FiiO V2.57. See the [current installation guide](docs/INSTALL.md) before
writing anything to the player.
