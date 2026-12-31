# Install Riffnook

Riffnook is an unofficial Spotify client for the SNOWSKY DISC. It requires Spotify Premium and Wi-Fi.
Spotify and FiiO do not endorse it. Some accounts can [sign in but cannot play music](https://github.com/librespot-org/librespot/issues/1649).

## microSD app for stock FiiO V2.73

Use the [app preview](../README.md#install-riffnook) on a DISC with third-party app support.
It runs from the card. Keep the card inserted and use wired headphones. The preview still needs
hardware testing. See [app installation and removal](../sdapp/README.md).

## Legacy Alpha 2 firmware installer for V2.57

The rest of this guide applies only to the firmware installer. **Do not use it on V2.73 or downgrade.**

**Before you start** — This is an alpha. Back up your files, charge the DISC and allow several GB on
your computer.

Your DISC must already run **FiiO V2.57**. If you have an older version, install FiiO’s full V2.57
update and let the player restart first. The installer uses the download to build Riffnook on your
computer. It doesn’t upgrade the player. If the firmware doesn’t match, it stops before writing.

Keep a [recovery plan](#restore-the-stock-ui) and read [Privacy and support](PRIVACY.md).

## Choose your computer

| Platform | Recommended installer | Alternative |
| --- | --- | --- |
| Mac with Apple Silicon | [Mac app](#apple-silicon-mac) | [Terminal](#mac-or-linux-terminal) |
| Windows 10 or 11 x64 | [Windows app](#windows-10-and-11-x64) | [WSL 2 without the Riffnook EXE](#windows-without-the-exe) |
| Linux x86-64 | [Terminal](#mac-or-linux-terminal) | |

Intel Macs, ARM Linux and Windows on ARM are unsupported. Choose your **computer’s** download.
The installer builds the image locally. Never flash the release ZIP, source or component archives directly.
Allow about 20 minutes. The installer downloads and verifies the official FiiO firmware for you.

## Apple Silicon Mac

1. [Download the Mac app](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-app-macos-arm64.zip).
   Unzip it and open **Riffnook Installer**. No Terminal or Python needed.
2. Click **Download Firmware** (**Continue** in Alpha 2).
3. When prompted, power off the DISC. Hold **Volume Down** while connecting it by USB.
4. Review the summary. Confirm only if you are ready to write. The screen stays black in flash mode. Keep the DISC connected and the
   computer awake until verification finishes.
5. After verification, restart the DISC and [sign in](#first-sign-in).

You can cancel during preparation or while waiting for USB. The final confirmation defaults to Cancel.
Never disconnect during a write. An uncertain result requires the [recovery instructions](#if-something-goes-wrong).

## Windows 10 and 11 x64

Prefer a terminal? See [Windows without the EXE](#windows-without-the-exe).

1. [Download the Windows ZIP](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2-windows.1/disc-spotify-0.1.0-alpha.2-app-windows-x86_64.zip).
   The app is unsigned. Open PowerShell in the download folder and run

   ```powershell
   Get-FileHash .\disc-spotify-0.1.0-alpha.2-app-windows-x86_64.zip -Algorithm SHA256
   ```

   Compare the hash with the Windows ZIP entry in [SHA256SUMS](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2-windows.1/SHA256SUMS).
   Ignore letter case. Stop if they differ.
2. Choose **Extract All**, then open **Riffnook Installer.exe** in the extracted folder.
   Leave `_internal` beside it. You don’t need Python or WSL.
3. Power off the DISC. Hold **Volume Down** while plugging it into your PC. Its screen stays black.
4. On first use, choose **Set Up USB Driver…**. Confirm only for your DISC. Windows may ask for
   administrator approval. If asked to restart Windows, restart and repeat steps 2 and 3.
   Otherwise choose **Back to Setup** when ready.
5. Click **Download Firmware** (**Continue** in Alpha 2).
   Review the separate write confirmation. Keep the PC awake and the DISC connected until verification
   finishes, then restart the player and [sign in](#first-sign-in).

This alpha has not been tested on a physical DISC from Windows. Driver setup never starts a write.
If it reports an unfamiliar driver, stop. Do not replace other drivers.

## Windows without the EXE

Use the Linux installer in [Ubuntu on WSL 2](https://learn.microsoft.com/en-us/windows/wsl/install) on an x64 PC. This experimental route skips the
Riffnook Windows app. Building an image needs no USB access. Installing and restoring require
[USB forwarding with usbipd-win](https://learn.microsoft.com/en-us/windows/wsl/connect-usb).
Physical USB writes from WSL have not been verified.

**In Ubuntu** with Python 3.10 or newer, download the launcher once.

```sh
cd ~
sudo apt install python3-venv libusb-1.0-0 curl
curl -fLO https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2-windows.1/riffnook.py
sha256sum riffnook.py
```

Check the result against [SHA256SUMS](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2-windows.1/SHA256SUMS).
Stop if it differs. For a USB-free test, run `python3 -I ~/riffnook.py build` from your Linux home
folder. It downloads and verifies the installer and firmware, then builds `disc-spotify.bin` locally.

**To install or restore**, keep Ubuntu open and the PC awake. Use a WSL distribution with udev
running. Before attaching USB, allow your Linux group to open the DISC in flash mode.

```sh
echo "SUBSYSTEM==\"usb\", ATTR{idVendor}==\"a108\", ATTR{idProduct}==\"eaef\", MODE=\"0660\", GROUP=\"$(id -g)\"" | sudo tee /etc/udev/rules.d/70-riffnook-disc.rules
sudo udevadm control --reload-rules
```

1. Connect only one DISC. Power it off and hold **Volume Down** while plugging in USB.
2. In **PowerShell as administrator**, run `usbipd bind --hardware-id a108:eaef` once.
   This shares the device until unbound. If the target is ambiguous, stop.
3. In **PowerShell**, run `usbipd attach --wsl --hardware-id a108:eaef` each time you connect.
4. Back in **Ubuntu**, run `python3 -I ~/riffnook.py` to install or
   `python3 -I ~/riffnook.py restore-stock` to [restore](#restore-the-stock-ui).
   Leave the already attached DISC connected. Run as your normal user. Check the summary before
   confirming and wait for verification. Never reconnect or retry during an uncertain write.

## Mac or Linux terminal

Download the portable ZIP for [Apple Silicon](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-installer-macos-arm64.zip)
or [Linux x86-64](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-installer-linux-x86_64.zip).
Extract it to a fresh folder. You need Python 3.10+ with venv and a connection to PyPI.
Open a terminal in the extracted `disc-spotify` folder.

Power off the DISC, hold **Volume Down** and connect USB. Run this command and follow the prompts.

```sh
sh install.sh --download
```

Review the final confirmation before proceeding. The same backup and verification steps apply. The launcher
installs pinned Python dependencies in a temporary environment and removes it on exit.

To **build only** without connecting or writing to a player, run
`sh install.sh build --download`.
The output is `build/image/disc-spotify.bin` plus its audit report. Use `--output /path/to/new.bin`
for a fresh destination on a filesystem supporting hard links. Existing outputs are never replaced.

After verification finishes, restart the DISC and [sign in](#first-sign-in).

## First sign-in

Connect the DISC to Wi-Fi. Open Riffnook, choose **Sign in** and enter the code at
[spotify.com/pair](https://spotify.com/pair) on your phone or computer.
Only sign in on a player you control. The saved login and the means to decrypt it live together on the DISC.

## Restore the stock UI

- **Mac or Windows app** — Choose **Restore Stock Firmware…**.
- **Mac or Linux terminal** — Run `sh install.sh restore-stock --download` from the extracted folder.
- **WSL 2** — Attach the DISC as above and run `python3 -I ~/riffnook.py restore-stock`.

Use the same official V2.57 firmware and USB steps. Restore works without a saved image.
**Restoring keeps your files and saved Spotify login.** [Sign out on the DISC](PRIVACY.md#how-do-i-remove-my-sign-in-before-lending-selling-or-restoring)
first to remove the login.

## If something goes wrong

- **Uncertain write** — Keep the player powered and connected for the entire interval in the error.
  Follow the exact instructions in the details. The installer never retries a write automatically.
- **Missing files or E232 before confirmation** — Nothing has been flashed. Check free space, compare
  the ZIP with the Windows checksum above or the [Mac and Linux checksums](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/SHA256SUMS)
  and extract into a new folder. If the app components are damaged, restore is still available
  when the recovery tools are intact.
- **Linux access denied** — Follow the diskOS guidance to install
  `firmware/image/upstream/udev/70-diskos-maskrom.rules` in `/etc/udev/rules.d/`, reload udev
  and reconnect. Do not run the installer with sudo.
- **WSL installer download failed** — Download the [Linux x86-64 ZIP](https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/disc-spotify-0.1.0-alpha.2-installer-linux-x86_64.zip)
  and add `--bundle "/path/to/installer.zip"` to the Ubuntu command.
- **Firmware download failed** — Retry the download. If it still fails, use **Choose ZIP…**
  in the app. In a terminal, replace `--download` with `--firmware "/path/to/official.zip"`.
  In WSL, add `--firmware "/path/to/official.zip"` to the Ubuntu command.
  Use the unopened [official V2.57 ZIP](https://fiio-firmware.fiio.net/DISC/SNOWSKY_DISC_update_20260909_v257.zip).
  Downloads use a verified cache at `~/.disc-spotify/firmware`. A local file is never modified.
  The expected SHA-256 is `2bfad000609440bcbf492468e9e5f8f3d5e0bade797323431a15b5755688bfcf`.

Keep the FiiO ZIP and generated image private. Never share credentials, device logs or firmware.
[Report a problem safely](SUPPORT.md#report-a-problem-without-sending-raw-logs).
