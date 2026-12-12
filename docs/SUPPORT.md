# Open source and community support

Name chosen by the owner on 20 October 2026: **Riffnook**, replacing SpotiDisc.

Decision, 20 October 2026: Riffnook will be free and open source, with optional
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

The repository remains private while the public release is prepared. Before
changing visibility, check the entire published history and release assets for
credentials, account data, device captures, development-only builds and FiiO
files. A source license is not a substitute for that publication check.
The [publication checklist](PUBLICATION.md) separates public-source preparation,
installable-release checks and optional donation setup.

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
