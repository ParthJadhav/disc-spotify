# Public-source and release readiness

Updated 20 October 2026. The product plan is **free open source with optional
donations**, under the existing component licenses. The chosen name is
SpotiDisc. Historical proprietary-sale alternatives in [LICENSING.md](LICENSING.md)
are research, not implementation tasks. This page tracks delivery evidence;
it does not resolve the service-policy or trademark questions in that memo.

## Before publishing the repository

- [ ] Review the exact Git history and assets that will become public. The
  current tree's removal of an asset does not remove it from earlier commits.
  The removed Spotify logo remains in historical commits; the device log also
  contains development observations. Decide whether to publish reviewed existing
  history or a separately prepared source snapshot, preserving required notices
  and attribution. Do not rewrite shared history or change visibility as part
  of an automated source check.
- [ ] Check that publication set for credentials, account data, private keys,
  device captures, FiiO files and development binaries. Release-tar exclusions
  do not exclude files from Git history. A bounded path review is not complete
  history clearance.
- [x] State the free/open-source plan, optional donations, unofficial status
  and Premium requirement in user-facing documentation.
- [x] Disclose that successful sign-in does not guarantee account playback.
  README and INSTALL link the upstream audio-key issue; fresh-account device
  qualification (#61) is still outstanding.
- [x] Document fresh-machine provisioning of **both** SDKs and the explicit
  builder selection for the portable integration commands. The commands have
  been checked against the scripts; a new empty-machine bootstrap has not been
  rerun merely for this documentation change.
- [ ] Complete the dependency notice/source inventory. In particular, registry
  crate license texts, statically included C dependency notices, Rust/SDK source
  coverage and frozen installer dependencies must accompany the relevant
  distributions. Lockfiles are inputs to this work, not replacements for it.
  The [Cargo report generator](../scripts/notices/README.md) now collects the
  native/helper graph and supplemental notices. All 21 observed native fallback cases
  have pinned, reviewed supplements; verified report reuse rejects notice inventory changes.
  Remaining component coverage, source delivery and packager integration are still pending.

## Before an installable firmware release

- [ ] Complete required CI checks. PR #66's jobs were prevented from starting
  by GitHub's account payment/spending restriction; local results are recorded
  separately.
- [ ] Use the production signing configuration, with the private key outside
  the repository. Never distribute the test device's `DISC_DEV_SSH=1` image.
- [ ] Package corresponding source and notices alongside each release, bound
  to the released component versions. Verify every output manifest.
- [ ] Complete the installer extraction, host-platform and signing/notarization
  checks in [RELEASING.md](RELEASING.md).
- [ ] Qualify each advertised firmware flavor's startup, receiver ownership,
  rendering/themes and update channel. Current diskOS/Disco adapters build, but
  that does not qualify either new host image on hardware.
- [ ] Finish the remaining device error-state, controlled network and audible
  playback checks. See [ROADMAP.md](ROADMAP.md) and [DEVICE-LOG.md](DEVICE-LOG.md)
  before repeating any test. Runtime rollback was verified; firmware power-loss
  recovery is not established by that test.

## Optional donations

A verified donation destination has not been selected. That prevents adding a
payment link, not publishing free source. Do not add a placeholder payment URL,
activation requirement or on-device solicitation.

The existing [licensing research](LICENSING.md) and [Spotify compatibility
research](PRODUCTION-SPOTIFY.md) remain separate inputs to publication decisions.
No checklist here claims permission from Spotify or another rights holder.
