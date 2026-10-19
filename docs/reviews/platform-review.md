# Platform production-readiness review: helper, firmware, installer, updates, build, CI

Date: 2026-10-19. Scope: `helper/`, `firmware/` (init, update, image recipe), `installer/`, `scripts/`,
`docs/UPDATING.md`, `.github/workflows/`. Method: I read the source plus the local build and `dist/`
artifacts, and listed archive contents and audit manifests. I did not edit source, run a build, flash,
or access the device. Each finding cites the code it is based on. Where a claim depends on device
behavior that the code cannot prove, the finding says so.

Device facts used: Ingenic X2000 MIPS32r2, 128 MiB RAM, 69 MB `/usr/data` UBIFS (about 51 MB free on a
normal device, per #59).

## Summary

| ID | P | Area | Finding |
|---|---|---|---|
| P0-1 | P0 | Security | Every image and release trusts the **development** update key. No code gate stops it; tests require it. |
| P0-2 | P0 | Updates | No signed-update route works on a real device. Pending can't fit (#59), and microSD falls short by the same arithmetic. |
| P1-1 | P1 | Security | The `DISC_DEV_SSH` guard is only an environment variable. The existing `dist/` installer zip is pinned to dev SSH. |
| P1-2 | P1 | Robustness | Two short boots permanently demote a *confirmed* release, and that release can never be reinstalled. |
| P1-3 | P1 | Robustness | No supervisor for native. Helper retry is one-shot and on-demand, and an OOM-first native stays dead until reboot. |
| P1-4 | P1 | Image | The image audit records stock metadata deltas but never fails on them (#58 shipped silently). The `install` path skips the audit entirely. |
| P1-5 | P1 | Installer UX | No path for non-developers: CLI only, Python 3.10+/venv/pip, and Windows cannot flash at all (#31). |
| P2-1 | P2 | Robustness | `die()` inside `install()` on media or staging I/O drops the whole boot selection to baseline, on every boot. |
| P2-2 | P2 | Updates | A consumed pending bundle is never deleted, which doubles the userdata cost. |
| P2-3 | P2 | Updates UX | Update outcomes are silent: no UI, and the log sits in `/usr/data`, which users can't reach. |
| P2-4 | P2 | Release | The source tarball includes untracked files. Releases ship `docs/DEVICE-LOG.md`. `package_release` has no clean-tree gate. |
| P2-5 | P2 | Reproducibility | UI/updater builds need a local-only image tag. Builder images are unpinned. Release archives are nondeterministic. |
| P2-6 | P2 | CI | CI never builds MIPS, the updater cross-build, the image, or a release, and runs on no macOS or Windows host. |
| P2-7 | P2 | Updates | The health check needs the helper process alive at T+30 s, but the helper is respawned only on demand. |
| P3-1..10 | P3 | Various | Smaller items: error handling, logs, UX nits, `base-epoch` 0, a misleading log code, CI hygiene, NAND writes per boot. |

---

## P0

### P0-1: Every image and release trusts the development signing key
- **Where:**
  - `firmware/image/recipe.py:71-74` bakes *every* `firmware/update/keys/*.pem`, and `recipe.py:110-112` installs them read-only at `/etc/disc-spotify-update/keys/`.
  - The only key in the repo is `firmware/update/keys/development.pem`.
  - `installer/package_release.py:97-99` copies `firmware/update` (keys included) into every release.
  - `firmware/update/package.py:92-93` defaults to signing with `~/.config/disc-spotify/signing/dev-p256.key` and `development.pem`.
  - Tests enforce the dev key: `installer/tests/test_installer.py:91-92` and `:123-124` assert that `development.pem` is in the image and the release stage.
- **Evidence:** every local audit manifest (`build/{fw-main,image-main,image-check,fw-final*}/disc-spotify.manifest.json`) lists `update_public_keys: ['development.pem']`. So does `dist/disc-spotify-0.1.0-dev-installer-macos-arm64.zip:component-manifest.json`. `update_base_epoch` is 0.
- **Scenario:** a user builds an image from a release made today. Their device then accepts any bundle signed with the dev private key, which sits unprotected on a developer laptop. UPDATING.md (lines 140-171) says trust roots can only be revoked by reflashing over mask-ROM. A leak of that laptop key becomes root code execution on every device, with no remote fix. AGENTS.md says "Never ship a base image that trusts the development key", but only a manual doc step (UPDATING.md:158) enforces that.
- **Fix:**
  1. Move `development.pem` to `firmware/update/dev-keys/`. Make `recipe.py` bake it only when an explicit `--development` flag (or `DISC_DEV_KEY=1`) is set. Record `development_update_key: true` in the manifest.
  2. Make `component_manifest()` and `package_release.py` refuse when any key's SHA-256 equals the dev key's (`1696ac35…82ec`), unless the build is explicitly marked development.
  3. Require a non-zero `base-epoch` for releases.
  4. Invert the two tests so they assert that the dev key is *absent* from release staging.
  5. Have `package.py` require `--key` and `--public-key` (no dev defaults).

### P0-2: No signed-update route fits on a real device (extends #59 and #32)
- **Where:** `firmware/update/updater.c:41` (`RESERVE` 32 MiB), `updater.c:215-222` (`space_ok`: `f_bavail` must be at least `required_free + RESERVE`), `updater.c:243`, and `firmware/update/package.py:50` (default `required_free = payload + 1 MiB`).
- **Arithmetic:**
  - The current payload is 18.7 MB (native 11 MB, helper 3.4 MB, UI 4.2 MB, artdec 0.13 MB, from `build/*`).
  - Admission therefore needs about 19.7 MB + 33.5 MB ≈ **53 MB free**.
  - #59 measured about 51 MB free on a normal device, so the **microSD route is also refused** on that device. #59's statement that the SD route "works only because the bundle sits on the card" is not borne out by its own numbers.
  - A second SD update also has the first installed set (about 19 MB) counted as used. That leaves roughly 32 MB free against 53 MB required, which never fits.
  - `docs/DEVICE-LOG.md:57` confirms the SD route has never been run on hardware.
- **Scenario:** a user follows UPDATING.md "Apply a release". The updater logs `SPACE_REJECTED` and nothing changes. The only working way to update is a 20-minute mask-ROM reflash.
- **Fix:**
  1. Make the reserve a signed, per-release value, or compute it from actual peak need (staging + one set). Don't use a fixed 32 MiB. Native scratch is already RAM (UPDATING.md:126-130).
  2. For the pending route, count the pending bundle as reclaimable and delete it once verified (see P2-2), or stream-install component by component.
  3. Before any release, run an SD-route update twice on hardware, with `df` recorded before and after.

---

## P1

### P1-1: The `DISC_DEV_SSH` guard is an environment variable only, and a dev-pinned installer already exists
- **Where:**
  - `firmware/image/recipe.py:34-36` and `:84-85` read the variable at import time.
  - `scripts/build-image.sh:20` forwards the variable into the container.
  - `scripts/build-all.sh:25` only writes a `DEVELOPMENT` marker file next to an image that has the same `disc-spotify.bin` name as a release.
  - `installer/package_release.py:118` builds the release manifest from whatever the environment says.
  - Nothing reads `development_ssh_at_boot` to refuse it.
- **Evidence:** `dist/disc-spotify-0.1.0-dev-installer-macos-arm64.zip` contains `firmware/init/S98disc_dev_ssh`. Its `component-manifest.json` has `"development_ssh_at_boot": true` and trusts only `development.pem`.
- **What does hold:**
  - A release that lacks S98 cannot be turned into a dev image: `component_manifest()` raises "missing regular component" or "manifest mismatch" (`recipe.py:60-62`, `86-88`).
  - S98 does nothing without a root-owned 0600 `$6$` hash file (`firmware/init/S98disc_dev_ssh:12-17`).
- **Scenario:** a developer who keeps `DISC_DEV_SSH=1` exported for their test device runs `scripts/package-release.sh`. The resulting installer only works for users who also set `DISC_DEV_SSH=1`, and BUILDING.md:195 documents exactly that. Those users then get an image with root SSH at boot (enabled once the hash file exists). Everyone else gets an opaque "component bundle manifest mismatch".
- **Fix:**
  1. Make `package_release.py` and `disc_installer.py` exit non-zero when `DISC_DEV_SSH` is set or `manifest.get('development_ssh_at_boot')` is true.
  2. Name dev outputs `disc-spotify-DEV.bin`.
  3. Add a test asserting the release manifest has no `etc/init.d/S98*`.
  4. Consider moving S98 out of `firmware/init/` so it can't be staged by accident.
  5. Rebuild or delete the existing `dist/` artifacts.

### P1-2: Two short boots permanently demote a confirmed release, and it can't be reinstalled
- **Where:**
  - `firmware/update/updater.c:268-272` re-arms on *every* app boot: `healthy=0; attempts++`.
  - `updater.c:261-265` rolls back when `!healthy && attempts>=2`, sets `previous="baseline"`, and leaves `highest` unchanged.
  - `updater.c:308-314` (`gc`) then deletes the demoted set.
  - `updater.c:239` rejects reinstalling it (`DOWNGRADE_REJECTED`, epoch ≤ highest).
  - Health is confirmed only 30 s after S99 starts native (`firmware/init/S99disc_spotify:259-263`). S99 itself may wait up to 20 s for stock queues (`S99:221-226`).
  - The test `firmware/tests/test_updates.py:207-219` codifies this behavior.
- **Scenario:** the battery is nearly flat, or the user power-cycles twice inside about a minute of boot. Alternatively, a transient S99 refusal (`STOCK_QUEUES_PENDING`, `CONTROL_BUSY`) happens on two consecutive boots. A release that had been healthy for weeks is rolled back to the previous set or to baseline. The user's `.dspu` on the card is then rejected forever, and they must wait for a higher-epoch release.
- **Fix:**
  1. For a version that has already been confirmed once, allow more attempts (for example 3 to 5) before rollback, or require consecutive *started-and-failed* boots: record "S99 started" separately from "healthy".
  2. On rollback of a once-confirmed version, keep its directory and allow re-selecting it (same epoch) after a later healthy boot.
  3. At minimum, document the behavior in UPDATING.md and surface it in the UI.

### P1-3: Native has no supervisor, helper recovery is one-shot and on-demand, and native is the OOM killer's first choice
- **Where:**
  - `firmware/init/S99disc_spotify:2` ("no supervisor or automatic restart").
  - `docs/UPDATING.md:195-207`: native runs with `oom_score_adj=1000` (`native/service/src/main.rs:771`), the stock watchdog ignores it, and recovery requires a manual `S99disc_spotify start` or a reboot.
  - Helper: `native/service/src/managed_audio_recovery.rs:68-76`. After a failure, retry is allowed only if the child was reaped, both pipes reached EOF and the socket is gone. Otherwise `held=true` permanently (`:87`, `:94`).
  - The helper deliberately exits on any stream fault (`helper/src/bridge.rs:976-978`).
- **Scenario:** on a 128 MiB device, an OOM, a native panic or an unclean helper exit leaves the UI showing "Retrying automatically" indefinitely. Spotify is dead until a reboot. Issue #17 tracks this.
- **Fix:** add a minimal restart loop with backoff and a crash budget, either as a tiny supervisor started by S99 or as a respawn in rcS/inittab. It must reuse S99's ownership checks and stop after N crashes per boot. In native, allow bounded retries when `held` is set (for example after `owner.shutdown()` succeeds, with a delay), not only after clean retirement.

### P1-4: The image audit never gates, and the `install` path never runs it
- **Where:**
  - `firmware/image/recipe.py:181-201` (`audit`) computes every mode, owner and content delta against stock, writes it to `.manifest.json`, and returns. Only size is enforced.
  - `installer/disc_installer.py:53-55` (`install`) calls upstream `service.do_install`, which rebuilds the image itself (`firmware/image/upstream/diskos_installer/service.py:205-210`) and flashes it. `recipe.audit` is never called on the image that is actually flashed.
  - `recipe.py:121-129` repairs only symlink modes on macOS.
- **Scenario:** #58. A macOS-built image changes 454 stock entries (setuid stripped from `bin/busybox`, 0775→0755, 0664→0644) and still flashes without warning. Ownership normalization (`run/dbus` 1001→0, `var/www` 33→0) comes from upstream's `-all-root` (`imagebuild.py:1345-1346`) on every host. Every local Docker audit shows it too.
- **Fix:** add an allowlist of expected deltas (our 26 additions, `bin/rm`, `usr/project/fiio_init.sh`, and the two `-all-root` owners for now), and fail on anything else. Run the same audit inside the `install` flow: wrap `imagebuild.build_image` in `shipping_components` so it audits before `flasher.preflight`. Fix #58 by repacking from the stock inode table (the Windows `-pf` pseudo-file path at `imagebuild.py:1385-1403` already does this) on macOS and Linux too.

### P1-5: Non-developers can't install, and Windows can't flash (#31)
- **Where:**
  - `docs/INSTALL.md:13-23` requires native Python 3.10+, a venv, and `pip --require-hashes` from PyPI. The `/usr/bin/python3` bundled with macOS Command Line Tools is 3.9.
  - `INSTALL.md:62-64`: Linux needs a root-copied udev rule.
  - `INSTALL.md:66-71`: **Windows flashing and restoring are disabled** by upstream's gate. `setup-driver` exists, but no flash path follows it.
  - `installer/disc_installer.py` is CLI-only, even though upstream ships a GUI (`firmware/image/upstream/diskos_installer/gui.py`, `gui_entry.py`).
  - The macOS zip ships upstream's unsigned native tools (`build/build-macos.sh:33-40` admits Gatekeeper may block them). Packaging tests ran on a "freshly extracted" zip (RELEASING.md:152), not on a browser-downloaded, quarantined one. I did not verify whether quarantined binaries are blocked.
- **Fix:**
  1. Ship per-OS frozen bundles. Upstream already has PyInstaller specs (`build/diskos-installer.spec`) and a GUI. Wire `shipping_components` into the GUI entry and sign/notarize on macOS.
  2. Until Windows flashing is qualified upstream, say plainly at the top of INSTALL.md that Windows users need a Mac or Linux machine.
  3. Test a browser-downloaded zip on macOS with quarantine set.

---

## P2

### P2-1: Media or staging I/O errors abort the whole boot selection
- **Where:**
  - `firmware/update/updater.c:209-213` (`copy_exact` calls `die` on short reads, create failures or fsync failures).
  - `updater.c:74-77` (`write_all`), `233-234`, `244`, `250` (`die("INSTALL_RENAME_FAILED")`).
  - `main` runs `install()` and `card_update()` *before* `select_boot(&s,1)` (`updater.c:358-361`).
  - When the updater fails, S97 revokes the selection and pins baseline (`firmware/init/S97diskos_install:445-451`).
- **Scenario:** the SD card has a bad sector inside the bundle, `/usr/data` is full (even the 2 KB manifest write fails, before the space check), or the header claims more manifest bytes than the file holds (`BUNDLE_TRUNCATED`). The updater exits, the user's healthy installed version is skipped, and the device runs baseline. This repeats **every boot** while the file stays on the card, and `gc()` never runs. If `/usr/data` is full, the baseline UI copy can also fail, and the device falls back to the stock FiiO UI with Spotify disabled. That is fail-safe, but the user gets no explanation.
- **Fix:** make `install()` failures local. Return an error code, `clean_dir(STAGE)`, log, and continue to `select_boot`. Reserve `die()` for state-record corruption. Add a test that injects ENOSPC and short reads and asserts the current version stays selected.

### P2-2: A consumed pending bundle stays on `/usr/data` forever
- **Where:** `firmware/update/updater.c:254` ("Keep sources untouched"). Nothing unlinks `updates/pending/disc-spotify-update.dspu`. UPDATING.md:59-63 directs the future Wi-Fi downloader to that path.
- **Scenario:** once space allows a pending install (P0-2), the 18 MB bundle permanently occupies the same small volume as the installed set. The next update can't fit. The high-water mark already prevents replay, so keeping the file buys nothing.
- **Fix:** after `INSTALLED_TRIAL`, and after `DOWNGRADE_REJECTED`/`VERSION_REUSED`, unlink the pending source and fsync its parent. Card sources can stay read-only.

### P2-3: Update outcomes are invisible to the user
- **Where:** `docs/UPDATING.md:30-32` ("There is no updater UI yet. A small public-event log is at `/usr/data/disc-spotify/update.log`"), and `updater.c:48-54`.
- **Scenario:** the likely outcomes (`SPACE_REJECTED`, `DOWNGRADE_REJECTED`, `ROLLED_BACK`) give no feedback. The user can't tell "installed" from "ignored" without SSH.
- **Fix:** write a one-line `last-result` record (code, version, time) that the UI shows once in Settings, and add it to the F-8 log export (#27).

### P2-4: Release packaging leaks working-tree state and has no clean-tree gate
- **Where:**
  - `installer/package_release.py:79` uses `git ls-files --cached --others --exclude-standard`, so **untracked** files go into the source tarball. Currently `AGENTS.md` and `CLAUDE.md` are untracked, and any scratch file not covered by `.gitignore` would be packed too.
  - `package_release.py:104` copies all of `docs/`, including `docs/DEVICE-LOG.md`, into every installer zip. It contains a LAN IP (`192.168.1.63`, line 41), the DACP id and device history. The file is confirmed present in the `dist/` zip.
  - `package_release.py:118-123` has no dirty-tree check, unlike `scripts/build-all.sh:12`, and records no commit.
  - I found no secrets in tracked files or history: no private keys, `$6$` hashes or tokens.
- **Fix:** use `git archive HEAD` (or `ls-files --cached` only), refuse a dirty tree, and record `SOURCE_COMMIT` in the release. Exclude `docs/DEVICE-LOG.md` and `docs/research/` from user installers. Add a `.gitignore` rule for `*.key` (not just `*.pem.key`).

### P2-5: Builds can't be reproduced off the maintainer's machine
- **Where:**
  - `scripts/build-ui.sh:12` and `scripts/build-updater.sh:11` default to the local-only tag `disc-devkit:phone-auth`. No Dockerfile in the repo produces it.
  - `scripts/rust-build-common.sh:6` uses the local image ID `sha256:16305cc…`, while CI builds a *different* image (`firmware/mips/Dockerfile.rust`). See `docs/BUILDING.md:46-50`.
  - Both `Dockerfile.rust:4-7` and `firmware/image/Dockerfile:2` run unpinned `apt-get install` (RELEASING.md:30-32 admits this).
  - SDK volumes are local Docker volumes named by date (`rust-build-common.sh:17`).
  - The Docker context `colima-disc-browser` and the "paths must be under `$HOME`" rule are maintainer-specific (`build-image.sh:10-13`).
  - Release archives are nondeterministic: `package_release.py:84-88` and `129-130` write tar.gz with host mtime, uid and uname, and `:144-147` writes zip with mtimes. Upstream ships `build/deterministic_zip.py`, but it isn't used.
  - `scripts/build-all.sh:12` ignores untracked files (`--untracked-files=no`), so a new untracked source file can leak into "one commit" images.
- **Fix:** commit a Dockerfile for the UI/updater devkit and publish it by digest. Pin apt through `snapshot.debian.org`/`snapshot.ubuntu.com`. Make the SDK build a cached CI artifact. Use deterministic tar and zip (`SOURCE_DATE_EPOCH`, uid/gid 0, sorted, fixed mtime). Add a CI job that builds twice and runs `scripts/compare-rust-builds.py`.

### P2-6: CI misses most of the shipping path
- **Where:** `.github/workflows/firmware.yml` (host Python tests only), `native.yml` (x86 fixtures only), `host-tests.yml` (UI host tests).
- **Missing:**
  - Any MIPS build (native, helper, UI, updater), so MIPS-only failures such as 64-bit atomics escape CI.
  - `scripts/test-updates-stock.sh` (busybox `sh -n` of S97/S99).
  - A `package_release.py` dry run with the P0-1 and P1-1 assertions.
  - Image-recipe runs.
  - shellcheck.
  - macOS or Windows runners (#58 would have been caught by comparing a macOS installer audit with the Docker audit).
- **Also:** actions are pinned by mutable tag (`@v4`), with no `permissions:` block. `firmware.yml:4-6` path filters omit `scripts/package-release.sh` and `scripts/build-all.sh`.
- **Fix:** add a job with a cached SDK artifact that cross-builds all four components plus the updater and runs `check-mips-elf.py`. Add a macOS job that runs `disc_installer.py build` against a synthetic stock squashfs fixture and diffs `rootfs_delta`. Add shellcheck and a busybox `sh -n` check. Pin actions by SHA and set `permissions: contents: read`.

### P2-7: Health requires a live helper at T+30 s, but the helper is respawned only on request
- **Where:** `firmware/update/updater.c:296-305` (UI, native and helper inodes must all be running), `S99disc_spotify:259-263` (a single check at +30 s), and `managed_audio_recovery.rs:62-76` and `:87-94` (no respawn until a Select asks for one).
- **Scenario:** `activate_stock()` fails (`helper/src/bridge.rs:959`), or a stream fault happens in the first 30 s (`bridge.rs:976-978`). The helper is absent at the check, the boot counts as unhealthy, and two such boots trigger P1-2. I can't tell from code alone how often this happens on hardware.
- **Fix:** base health on native (and UI) plus a native-reported "helper supervisor alive" state, or retry the check a few times over 2 minutes before recording failure.

---

## P3

- **P3-1. Panics are swallowed.** `helper/src/bridge.rs:1054` installs an empty panic hook, so a helper panic leaves only a fault code. Write a single bounded line (location only, no payload) to stderr, which already goes through the bounded log.
- **P3-2. The native log is lost on restart.** `S99disc_spotify:233` truncates `/run/disc-spotify/native.log` on every start, so a manual restart after a crash erases the evidence. Rotate it to `native.log.1` first.
- **P3-3. A bad selection exits silently.** `S99disc_spotify:37-44` exits 1 on a malformed selection without calling `say`. Emit `SELECTION_REFUSED`.
- **P3-4. A corrupt state record never self-heals.** `updater.c:189-196` (`STATE_REFUSED`) makes every boot fall back to baseline with updates disabled, and the only recovery is SSH. Quarantine the bad `active` (rename it to `active.bad`) and restart from baseline with `highest` = max(base, the highest installed set's epoch).
- **P3-5. Misleading log code.** `updater.c:122`: a signed bundle with `min_base>1` is logged as `AUTH_REJECTED` (`parse_manifest` returns 0). Log `BASE_TOO_OLD` after signature verification.
- **P3-6. NAND writes and hashing every boot.** A `.dspu` left on the card (UPDATING.md:28 says it "can stay") is re-staged on every boot: manifest and signature are written and fsynced to `/usr/data` and re-verified with openssl (`updater.c:233-238`). Separately, the selected set is fully re-hashed twice per boot (`select_boot` 0 and 1, about 19 MB each), on top of S97's `verify_ui`. Cache the rejected source by (size, mtime, header sha) in tmpfs, and verify the active set once per boot.
- **P3-7. Installer CLI rough edges.**
  - `disc_installer.py:85` catches only ValueError, OSError and DiskOSError, so `CalledProcessError` and Ctrl-C show tracebacks.
  - `:16-17` doesn't unescape macOS Terminal drag-and-drop paths (`\ `).
  - `recipe.py:209-210` refuses an existing `build/image/disc-spotify.bin`, so re-running the documented `build` step fails.
  - INSTALL.md:22 has users run `build`, but `install` rebuilds the image anyway (`service.py:205-210`), doubling time and disk use.
- **P3-8. `base-epoch` is 0** (`firmware/update/base-epoch`), so older app bundles are not refused across base images. Set it per base release (UPDATING.md:150-153) and enforce non-zero in the release gate.
- **P3-9. Fixed lock path and no partial-file rename.** Upstream locks `/tmp/diskos-installer.lock` (`__main__.py:35`), which is fine. However, the macOS/Linux build path writes `out_bin` directly without a `.partial` rename (`imagebuild.py:1363-1365`). An interrupted `build` leaves a truncated `disc-spotify.bin` under the final name.
- **P3-10. The UI helper binding depends on `/etc/profile` sourcing `/etc/profile.d`.** `firmware/update/profile.sh:1` and `recipe.py:30` assume it does. I couldn't verify that against the stock rootfs. If it doesn't, the UI checks the baseline helper inode (`ui/main.c:732`, `:798`) while an updated helper owns the receiver. Add it to the hardware acceptance list, or set the variables in `fiio_init.sh`.

---

## Checked and found sound

- **Signature path.** No archive extraction. The fixed `DSPU0001` envelope has bounded lengths (`updater.c:230-232`). A canonical ordered manifest schema rejects unknown, duplicate or missing fields (`:107-134`). Signatures are verified before payload copy (`:237`). Fixed-argv `execve` uses a clean environment and a 15 s child alarm (`:136-153`). Payloads are re-hashed from a private 0700 stage (`:245`). Version strings can't traverse paths (`version_ok`, `:96-100`; also `S99:39`). The epoch high-water mark is durable.
- **Power loss during an app update.** Files are fsynced, then the directory is renamed, its parent fsynced, and the state record written atomically (`:244-253`). Leftovers are cleaned at the next boot. I found no window that leaves a half-selected set.
- **Shell.** No injection paths: S99 uses `set -f`, every external value is pattern-checked, and S97's verifier output is sanitized with `tr -cd`. Build scripts use `set -euo pipefail`. Python uses no `shell=True`. `package_release.safe_name` rejects absolute and `..` archive members.
- **S97 fail-closed behavior.** A supervisor deadline, quarantine and a readiness gate cover updater failure: the selection is revoked and baseline is pinned (`S97:445-451`).
- **Firmware input.** The FiiO zip and the upstream tool archives are SHA-256 pinned (`recipe.py:20-21`, `installer/upstream-releases.json`). Pip dependencies are hash-locked.

---

## What installing costs a buyer today (macOS or Linux; Windows can't complete it)

| # | Step | Approx. time |
|---|---|---|
| 1 | Download the installer zip (64 MB, `dist/` macOS) and check its SHA-256 against `SHA256SUMS` in a terminal | 2-5 min |
| 2 | Extract it to a writable folder with several GB free | 1 min |
| 3 | Install Python 3.10+ (python.org or Homebrew; macOS's bundled 3.9 doesn't qualify). Linux: distro package | 5-15 min |
| 4 | Open a terminal, `cd` into the folder, create the venv, `pip install --require-hashes …` (needs PyPI) | 2-5 min |
| 5 | `disc_installer.py build --download`: fetches the FiiO V2.57 zip (rootfs alone is 80.6 MB) and builds the image. **Redundant**, because step 9 rebuilds it | 3-10 min |
| 6 | Confirm the DISC already runs the *full* FiiO V2.57 (kernel and recovery). If not, do FiiO's own update first | 0-20 min |
| 7 | Back up files and charge the player | user-dependent |
| 8 | Linux only: copy the udev rule with sudo, reload udev, replug | 2-5 min |
| 9 | Power off, hold Vol-Down, plug in USB (mask-ROM). Run `install --download`: rebuild, read the summary, confirm | 5-10 min |
| 10 | Flash and read back. Don't touch the cable (DEVICE-LOG:53: about 20 min) | ~20 min |
| 11 | Power-cycle. Join Wi-Fi on the device. Wait for NTP and sign-in (DEVICE-LOG:59: sign-in ready about 72 s after boot) | 2-3 min |
| 12 | Open Spotify → Sign in → enter the code at spotify.com/pair on a phone | 1-2 min |

**Total: about 12 steps and 5 terminal commands. Expect about 45-75 minutes wall-clock, of which roughly
15-30 minutes is hands-on.** It assumes comfort with a terminal and with Python packaging. A Windows-only
buyer can't finish at all (INSTALL.md:66-71). After that, each app update today is: copy the `.dspu` to the
card root, eject, reboot. There is no feedback, and on a typical device it is refused for space (P0-2).
The only reliable update today is repeating steps 9-10 (about 25 minutes).

Fastest wins: drop step 5, reuse upstream's GUI and frozen bundles (removes steps 3-4), and fix P0-2 so
updates don't need a reflash.

## Not verified (needs hardware or the stock rootfs)

- Whether stock `/etc/profile` sources `profile.d` (P3-10).
- Gatekeeper behavior for quarantined bundled tools (P1-5).
- Whether exfat or vfat mount and mount namespaces are available at S97 time.
- How often the helper is absent at T+30 s (P2-7).
- Real power-cut behavior during NAND writes.
