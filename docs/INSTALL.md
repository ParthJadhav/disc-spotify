# Install Riffnook

> These instructions apply to installer releases. Source previews contain no installer
> or flashable image. Developers can follow the [build guide](BUILDING.md).

Riffnook is an unofficial client for the SNOWSKY DISC. Requires Spotify
Premium. Not affiliated with or endorsed by Spotify or FiiO.

Account compatibility is not guaranteed: some accounts can sign in but fail to
play audio, as reported in [librespot #1649](https://github.com/librespot-org/librespot/issues/1649).
Spotify service changes may interrupt playback. A successful test on one
account does not establish support for every Premium account.

Riffnook is pre-release software for the **FiiO SNOWSKY DISC**. It needs
**Spotify Premium** and Wi-Fi. Back up your personal files and charge the player before installation.
The release has host build/test coverage; physical reboot and saved-login
acceptance are still pending. Keep a restore path available.

Read [Privacy and support](PRIVACY.md) before installing. The extracted
installer includes the same guide as **Privacy and support.txt**. Keep it
for offline help if you need to remove a saved sign-in or report a problem.

Before downloading firmware or waiting for the player, the guided installer
and CLI check the app components and the diskOS files that go into the image.
If either check fails, verify the installer zip against the release checksum
and extract it into a fresh folder. **Restore stock firmware** remains
available with damaged app or diskOS image files if the recovery tools are intact.

**Windows users need a Mac or Linux computer to flash or restore.** Windows
flashing remains disabled by diskOS. Intel Macs are not yet packaged.

## macOS Apple Silicon: double-click installer

When a release includes `disc-spotify-<version>-app-macos-arm64.zip`, download
and extract it, then open **Riffnook Installer.app**. No Python, Terminal,
venv, pip or Docker is needed. Keep the app bundle intact and several GB free.

1. Read the welcome screen. Charge the DISC, back up your files, and make sure
   it already runs the **complete official FiiO V2.57** (kernel and recovery).
2. Choose your official V2.57 zip, or select **Download from FiiO**. The app
   checks its pinned SHA-256 before continuing. It builds your image locally;
   **never share the FiiO zip or generated image**.
3. Power off the DISC, hold **Vol-Down**, and connect USB. The app waits for
   exactly one DISC in flash mode.
4. Read the flash summary and click **OK** only when ready. **Cancel** is the
   default. Keep the DISC connected and the Mac awake throughout building,
   flashing and verification (allow about 20 minutes for flashing).
5. After **Verified**, power-cycle the DISC and follow [First sign-in](#first-sign-in).

For recovery, reopen the same app, select **Restore stock firmware**, and use
the official zip or download option. The same confirmation, base checks,
backup generations and readback verification apply. Restoration preserves saved
data, including Spotify credentials; sign out on the player first to remove
your saved login.

**Unsigned preview builds:** right-click (or Control-click) the app in Finder,
choose **Open**, then confirm **Open**. On newer macOS versions, a blocked app
may instead need **System Settings → Privacy & Security → Open Anyway** after
the first launch attempt. Only do this for a release you trust. Don't disable
Gatekeeper globally. Nested host tools can still be blocked in an unsigned
preview; signing/notarization and a quarantined-download test are release gates,
not implied by this workaround. See [RELEASING.md](RELEASING.md#macos-app-signing-and-notarization).
Apple also documents the [Open Anyway flow](https://support.apple.com/en-us/102445).

If image verification fails with **E232** before confirmation, the installer
has written nothing to the DISC. Check the installer archive checksum and
free disk space, then extract the installer into a fresh folder. If the error
persists, report the code and the failing step. Keep the firmware and image private.

For long errors, scroll through the details under the progress bar.
If the app reports an uncertain flash outcome, retain the exact recovery
instructions in its details and leave the player powered/connected for the
stated interval. The app never retries a write automatically.

## Command-line installer (Linux / development)

Download the installer zip for **macOS Apple Silicon**, **Linux x86-64**, or
**Windows x86-64** and check its SHA-256 against the release's `SHA256SUMS`.
Extract it into a folder you can write to, with several GB free. Install native
**Python 3.10 or newer**. No Docker is needed for the released installers.
Mac Intel, Linux ARM, Windows ARM and MSYS/Cygwin Python are not packaged targets.

Before downloading firmware or starting a device operation, the portable
installer checks its bundled tools and libraries against `PACKAGE-SHA256.json`.
If the check fails, verify the original zip against the release checksum and
extract the correct platform archive into a fresh folder. Avoid merging
different releases into one folder. The included checksums detect extraction
errors. They cannot establish who published the download.

From the extracted `disc-spotify` folder (the legacy internal name):

```sh
python3 -m venv .venv
.venv/bin/python -m pip install --require-hashes -r installer/requirements.txt
.venv/bin/python installer/disc_installer.py build --download
```

On Windows, use `py -3 -m venv .venv`, then replace `.venv/bin/python` with
`.venv\Scripts\python.exe`. A connection to PyPI is needed to install the two
pinned Python dependencies. `--download` fetches firmware only from FiiO; it does
not touch a player. Alternatively use `--firmware "path/to/official.zip"`.
With neither option, the CLI asks for the zip path or offers the official download.

The required firmware is [FiiO V2.57](https://fiio-firmware.fiio.net/DISC/SNOWSKY_DISC_update_20260909_v257.zip).
Its zip SHA-256 must be:

```text
2bfad000609440bcbf492468e9e5f8f3d5e0bade797323431a15b5755688bfcf
```

The extracted rootfs is independently pinned by diskOS to 80,596,992 bytes and
`111e4dd7ee3d7ff91ba7e61181690be7ffd22bd1bbd13ad513f5f015ffb302ae`.
The zip is cached locally under `~/.disc-spotify/firmware`. With `--download`,
the installer reuses a verified copy. If a cached download is corrupt, it
downloads another copy and verifies the checksum before replacing it. A zip
selected with `--firmware` is always left untouched.

When FiiO supplies the download size, the installer shows progress. If the
connection drops after some bytes arrive, the installer requests the missing
part once. If the server sends a full zip instead, the download starts over.
The entire zip must pass the pinned checksum. A second interruption discards
the partial download. This retry applies only to downloading the zip, before
the installer looks for a player.

In the guided installer, Cancel stops a download after the current read or
checksum finishes. Cancelling before replacement leaves the existing cache
entry in place.

The installer builds
your image locally from your zip and the released matching component set. **Do
not share the zip or generated image**: both contain FiiO's firmware.

`build` produces `build/image/disc-spotify.bin` and a JSON manifest with component
hashes, image hash, size/headroom and every rootfs addition/change/removal against
stock. Before asking for firmware, the CLI checks for existing outputs, tests
hard links in the destination folder and checks that the 96 MiB image fits.
Allow several GB for the download and temporary files. The installer repeats
the checks before extraction and publishes the image only after the audit
passes. If either file already exists, choose a different name
with `--output path/to/new.bin`. Use a local filesystem with hard link support
(such as APFS, ext4 or NTFS). An interrupted build may leave a report without
an image. Build again under a fresh name in that case.

## Flash using diskOS

The player must already run **the complete official FiiO V2.57 firmware**,
including its matching kernel and recovery. This installer replaces the rootfs;
it does not upgrade other firmware partitions. diskOS checks the existing base
before writing and refuses a mismatch. Do not bypass this check.

1. Power the DISC **off**.
2. Hold **Vol-Down** and plug the USB cable into the computer to enter mask-ROM mode.
3. Run `.venv/bin/python installer/disc_installer.py install --download` (or `--firmware ...`).
4. Read diskOS's summary and explicitly confirm. Keep the cable connected until
   the write and verification finish; this can take about 20 minutes.
5. Power-cycle the player after diskOS reports success.

On Linux, copy the included `firmware/image/upstream/udev/70-diskos-maskrom.rules`
to `/etc/udev/rules.d/`, reload udev and reconnect if access is denied. Follow
diskOS's access message; do not run the whole installer with sudo.

On **Windows x86-64**, use the CLI `build` command with native 64-bit CPython.
For `install` or `restore-stock`, use macOS or Linux. The installer checks this
before prompting for firmware, downloading it or waiting for a player. The
diskOS development override stays disabled. `setup-driver` only opens the
separate diskOS WinUSB setup and consent flow.

## First sign-in

Only sign in on a player you control. The saved sign-in and the means to
decrypt it live together on the DISC. Before lending or restoring the player,
[sign out locally](PRIVACY.md#how-do-i-remove-my-sign-in-before-lending-selling-or-restoring).

Connect the player to Wi-Fi, open Spotify, choose Sign in, and follow the code on
screen at **https://spotify.com/pair** on your phone or computer. Login is stored
on the player for subsequent boots. Never share the player vault or logs that
might include personal information. The service's bounded runtime log is
`/run/disc-spotify/native.log` (at most 64 KiB; cleared on reboot).
See [how to report a problem without sharing raw logs](SUPPORT.md#report-a-problem-without-sending-raw-logs).

## Restore the stock UI

Enter mask-ROM mode again (power off, hold Vol-Down, connect USB) and run:

```sh
.venv/bin/python installer/disc_installer.py restore-stock --download
```

This delegates entirely to diskOS's stock validation, backup, confirmation,
base checking and verified restore flow. It reconstructs stock from your official
zip, so recovery does not depend on keeping a prior generated image. Keep the
same complete FiiO V2.57 base. `/usr/data` survives rootfs flashing: restoration
**does not securely erase Spotify credentials** or other saved files. To remove
the saved Spotify login, sign out on the player before restoring. See the
included upstream `RECOVERY.txt` for recovery troubleshooting.
