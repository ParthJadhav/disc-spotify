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
