# Open source and community support

Name chosen by the owner on 20 October 2026: **Riffnook**, replacing SpotiDisc.

Decision, 20 October 2026: Riffnook is free and open source, with optional
donations supporting development. This supersedes the earlier paid-client and
paid-Pro-pack options considered in the research documents.

- All app features and source are available without payment.
- No activation keys, subscriptions to Riffnook, paid feature tiers or
  donation prompts on the DISC.
- Donations belong on the project website or repository. A verified donation
  destination has not been selected yet; do not invent a payment link.
- Donations do not purchase Spotify access or change Spotify account requirements.
- Keep existing component licenses and corresponding-source obligations.
  See [THIRD_PARTY.md](../THIRD_PARTY.md) and [LICENSING.md](LICENSING.md).

The [public repository](https://github.com/ParthJadhav/disc-spotify) includes
source code and development tools. Keep account data, credentials, device
captures, development builds and FiiO files out of issues and pull requests.
The [publication checklist](PUBLICATION.md) separates public-source preparation,
installable-release checks and optional donation setup.

## Status and common questions

**Do I need to replace my firmware?** On stock FiiO V2.73 use the experimental
[microSD app](../README.md#install-riffnook). It needs the card to run. If Install
is missing, check the firmware version and make sure you extracted the ZIP and
opened `app.json`. The legacy Alpha 2 installer targets V2.57 only.

The [release history](https://github.com/ParthJadhav/disc-spotify/releases)
lists installer builds. Check [open reports](https://github.com/ParthJadhav/disc-spotify/issues)
for ongoing playback problems. This project has no live monitor of Spotify accounts.

**I can sign in. Why won't a song play?** Check Wi-Fi and let the DISC set
its clock. Try a different track. Spotify can refuse playback even after
sign-in, especially on [newer accounts](https://github.com/librespot-org/librespot/issues/1649).
Reinstalling the firmware cannot fix an account restriction.

**Can I use my phone as a remote?** The phone completes pairing. You choose
music and control playback on the DISC. This build has no Spotify Connect target.

**Can I use Bluetooth headphones?** The microSD preview is wired only. On Alpha 2, stop playback before changing the audio
output. The stock player can pair headphones, but Riffnook playback over that
route is unverified. A connection indicator alone cannot confirm audio.
Use wired headphones if the Bluetooth output stays silent.

**Do I have to flash again to troubleshoot?** No. See the
[installer troubleshooting steps](INSTALL.md#if-something-goes-wrong) and
the reporting instructions below. Only use the
[stock recovery procedure](INSTALL.md#restore-the-stock-ui) if you intend
to restore the original interface.

### Check a signed playback notice

When a release includes `status.json` and `status.sig`, save both in a folder called
`notice`. From the source checkout on a computer with Python 3.10+ and OpenSSL,
use the public key from a previously verified portable installer. Never trust a
key supplied with a notice. Substitute the **player** version from About, leaving
off the build revision after `+`.

```sh
python3 firmware/update/status.py check notice --installed 0.1.0-alpha.2 \
  --public-key /path/to/verified-installer/firmware/update/keys/release.pem
```

A notice can report an outage, a minimum supported version or an available
update. It describes the situation on its issue date. It expires after 30 days
and a newer notice might supersede it sooner. If the notice is absent, invalid
or expired, status is unknown. Check the issue tracker. This optional check
runs offline and cannot disable the player or install software.

## Report a problem without sending raw logs

Use the short checklist in [Privacy and support](PRIVACY.md) or the copy
beside your installer. No debug access is required. You can use this template.

- Version from Settings → About Riffnook or the installer filename
- Action and step that failed
- Wi-Fi connected or offline, if relevant
- Short error label, expected result and actual result

Leave out account details, pairing codes, screenshots, paths, logs and
firmware. Never repeat a firmware write to gather a report.

If you already have authorized debug access to your DISC, you can also collect
a short report before rebooting. From the extracted portable installer folder
or source checkout on macOS or Linux, replace `DISC_HOST` with your player's
address and run this command in a terminal.

```sh
ssh -T root@DISC_HOST '/bin/busybox sh -s' < installer/support-report.sh
```

Read the output before sharing it. Copy only the block starting with
`DISC support report v1`. The script prints a snapshot of the Wi-Fi link,
default route, clock range and available RAM range. It counts selected
diagnostic markers in the current boot's bounded service log on the player.
Only fixed labels leave the script. It writes no files and sends nothing
to the project. No debug access is needed to report a problem.

- A default route can remain present after Wi-Fi drops. The clock check
  spots the early boot date but cannot confirm synchronization.
- `repeated` means at least two matching lines, possibly from the same
  operation. Service readiness is recorded once per process.
- `none seen` means no matching marker appeared in the sampled log. Lines
  may be dropped or rotated, and the shipping service disables optional
  playback diagnostics. `unavailable` means the current log could not be
  sampled safely. Neither result rules out a fault.

## Contributing

Use a working branch and pull request. Read [AGENTS.md](../AGENTS.md), choose
an existing issue, and record the smallest reproducible case before changing
code. State which checks ran on the host and which ran on a physical DISC.
Never attach account tokens, pairing codes, vaults or proprietary firmware.

UI contributions target a physically circular 360×360 display. Run geometry
and sanitizer tests and inspect the rendered screens, including loading,
offline and long-title states. Firmware integrations must document their
stock base and audio-ownership behavior; an adapter that builds is not yet a
hardware-qualified release.
