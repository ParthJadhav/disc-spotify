# Releasing Riffnook

## microSD preview (stock V2.73)

[Build the app](BUILDING.md#microsd-app) from the exact commit published alongside the ZIP.
Include its SHA-256, the corresponding source, and the wired-only and hardware-test status.
This is a separate third-party app. Keep the firmware release tags, V2.57 checks and update
channel separate. Before promoting the preview, verify installation, saved Wi-Fi after cold boot,
sign-in, low-volume wired playback, volume and mute, Back, re-entry, sign-out and removal on V2.73.

## Source previews

Run **Publish source preview** from [Actions](https://github.com/ParthJadhav/disc-spotify/actions/workflows/source-release.yml)
on `main`, or use `gh workflow run source-release.yml --ref main`. The workflow
runs all host suites, including the Linux native fixtures and Windows installer
checks, against the selected commit. Only the final job can write a release.

The prerelease tag is `source-<first 12 commit digits>`. The attached archive
contains the tracked tree and notices. Download it with `SHA256SUMS` and run
`shasum -a 256 -c SHA256SUMS`. GitHub's automatic zip and tar links are separate
downloads. Clone the tag for builds that require Git history.

To check packaging locally, run `scripts/package-source.sh build/source-preview`
from the repository root with an existing `build/` and a new output directory.
These previews leave `firmware/VERSION` and the updater channel unchanged.

## Firmware and installers

Work from the exact release source revision with a clean tracked tree. Never distribute FiiO's zip,
extracted filesystem, generated image, userdata, vault, or device captures.
The component tarball contains our binaries, recipe, init scripts, matching
source and notices. Each host installer zip adds only pinned diskOS host tools,
licenses and their complete corresponding source.

Release builds require `DISC_UPDATE_PUBLIC_KEY` pointing to a production public
key outside the checkout and a non-zero `DISC_BASE_EPOCH` (or committed base-epoch).
The development key fingerprint is refused regardless of filename/PEM formatting.
Signing an app bundle requires explicit `--key` and `--public-key`; no private
key is selected implicitly. See [UPDATING.md](UPDATING.md).

## Build and check

```sh
scripts/build-ui.sh
scripts/build-native.sh
scripts/build-helper.sh
scripts/build-updater.sh
python3 -m unittest discover -s firmware/tests -v
python3 -m unittest discover -s installer/tests -v
scripts/test-native.sh
scripts/build-image.sh /absolute/path/SNOWSKY_DISC_update_20260909_v257.zip
# or, in one step from a clean tree (rebuilds every component, records SOURCE_COMMIT):
# scripts/build-all.sh /absolute/path/SNOWSKY_DISC_update_20260909_v257.zip
scripts/generate-dependency-notices.sh
scripts/package-release.sh
```

Each component build records its Git revision and output hashes locally under
`build/`. Run all four build scripts **after** the final commit, even for a
version-only change. Use a clean checkout without untracked files in `ui/`,
`native/`, `helper/`, `firmware/` or `scripts/`. Release builds compile committed source
snapshots, excluding ignored files such as local `ui/config.mk` overrides. Edited trees and exported sources can still
build for development. Starting a rebuild invalidates the previous record,
so rerun any interrupted build. Keep one writer per component directory.

`scripts/package-release.sh` checks all five binaries before downloading tools
and checks the revision again before replacing the previous archives. These
local checks catch accidental mix-ups. They do not authenticate a builder or
replace signing. Signed app updates use the same build records for the four
application binaries. Standalone image builds have separate checks.

All builds are host-only. The image script uses Docker context
`colima-disc-browser` by default (`DOCKER_CONTEXT=default` on Linux); input and
output paths must be under `$HOME`. It exposes no hardware, host devices,
Docker socket or host network. It builds the Dockerfile under `firmware/image/`,
then runs the recipe offline. `DISC_IMAGE_BUILDER` selects its local image tag.
Its Ubuntu base digest is pinned; apt packages are not snapshot-pinned, so this
recipe promises component identity/content validation rather than byte-identical
squashfs images across build dates. diskOS adds build timestamps too.

`firmware/VERSION` defines the component version. The firmware branch uses the
build outputs from base commit `1da1377` (record exact source in release notes).
Bump the version only with the full component set, never publish an independent
UI/artwork decoder or native/helper mix. S97 uses `/etc/diskos_manifest` SHA256
and SIZE; diskOS writes those from the actual UI input. The recipe installs the
repository's S97 and matching artdec before upstream's independent output check.
The combined signed updater and read-only public keys are included by default.
Upstream UI-only OTA remains disabled (`no_ota=True`) so it cannot select a UI
independently of native/helper. See [UPDATING.md](UPDATING.md) for bundle signing,
monotonic release epochs, production-key provisioning/rotation and boot rollback.
Never ship a production base image that still trusts the development key.
The public variant preserves diskOS's optional Debug Mode; no always-on shell is
added. The build never starts SSH.

The audit manifest next to the image contains the image hash, compressed
superblock bytes used, exact 100,663,296-byte padded size, headroom, component
hashes/version and **every content/type/mode/owner/link/xattr delta against
stock**, including old/new SHA-256 for regular files. Modification times are
excluded because repacking changes them. An explicit allow-list gates additions
and stock edits; unexpected content, type, permission (including setuid), owner,
link or xattr deltas fail both build-only and install's image build, before flash
preflight. Only the named diskOS payload additions, the guarded `bin/rm`, boot
script content and exact `run/dbus`/`var/www` root-owner normalizations are allowed.
The boot script must retain its stock metadata. Inspect this list before release.
A full independent squashfs export reads every regular file; diskOS also
independently extracts and validates its boot hook, guard, manifest and UI.
Oversized images are refused, never truncated to fit.

The recipe pins the SHA-256 of `firmware/image/upstream/UPSTREAM.json`.
Packaging checks the seven diskOS files used in the public image both in
the checkout and in the staged release. Installation checks those inputs
again and verifies the bytes at all eight paths in the repacked image,
including both copies of the file-removal guard. When updating diskOS,
review the inventory and the source-to-image paths in `DISKOS_PAYLOAD`
before changing `DISKOS_INVENTORY_SHA256`. S97 and the artwork decoder
use Riffnook's component manifest.

## Signed playback status

Use a clean checkout and the production update signing inputs described above.
Set `LATEST` and `MINIMUM` to released player versions and `BROKEN` to `yes` for a
confirmed service-wide outage or `no` after checking playback. Leave the notice
unpublished when the minimum version or service status is unknown.

```sh
python3 firmware/update/status.py sign build/notice --key "$PRIVATE_KEY" \
  --public-key "$DISC_UPDATE_PUBLIC_KEY" --latest "$LATEST" --minimum "$MINIMUM" --broken "$BROKEN"
python3 firmware/update/status.py check build/notice --public-key "$DISC_UPDATE_PUBLIC_KEY" --installed "$LATEST"
```

The output folder must be new. Attach both `status.json` and `status.sig` to the
release together and link to the [support guide](SUPPORT.md#check-a-signed-playback-notice).
The client verifies the exact bytes with an independently trusted update key.
This is an advisory with a 30-day validity window. Older signed notices can
still be replayed within that window. The player does not fetch or enforce it.

## Notices in the downloads

The packager puts the tracked UI licenses and UI and helper COPYING files
under `notices/`. It includes the [Cargo notice reports](../scripts/notices/README.md)
under `notices/cargo/` in the component archive, each portable installer and
the macOS app. These files stay on the host.

By default the packager uses `build/dependency-notices/`. When that directory
is absent it creates the cache and runs the generator there using the Docker
builder. To assemble on a separate host, pass `--notices DIR` pointing to a
completed, trusted generation from the same sources. A missing checksum file,
stale inputs or changed reports stop packaging. Regenerate with
`scripts/generate-dependency-notices.sh` and retry. Checksums catch accidental
changes. They do not authenticate an external supplier.

## Portable host tools

The image recipe imports the unmodified vendored diskOS installer 1.2.1 at
`4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9`. `firmware/image/upstream/UPSTREAM.json`
records hashes of the vendored inputs (raw host flasher blobs are omitted;
release packaging supplies the pinned host tool sets and their source). The original UI, artdec and OTA public key
are omitted; our build supplies the first two and disables upstream UI-only OTA. The
separate combined updater has its own audited read-only public-key set. The adapter wraps
only upstream's shared edit and validation functions and payload lookup. Stock
hash/version checks, base gate, writer pin, confirmation, backup and readback flow
remain upstream-owned.

`installer/upstream-releases.json` pins the three v1.2.1 release archives by
SHA-256 (from GitHub's release-asset digests). Packaging verifies them before
copying host tools plus their corresponding source and license directories.
Downloads live in `build/upstream/releases/`. `--cache DIR` selects an existing
cache; `--platform TAG` limits packaging for a development check. Default
packaging creates all three installer zips plus source and component tarballs in
`dist/`. The packager assembles the whole set in a temporary directory before
replacing the requested archives, then publishes `SHA256SUMS` last. Each run
lists only its own outputs. A platform-specific run leaves other archives in
place and excludes them from its checksum list. Verify the list and use only
the files it names. Never upload the directory wholesale.

If publication stops partway through, the directory can contain a mix of
versions. A missing checksum list means the set is incomplete. If a crash
leaves `dist/.publishing`, confirm that no packaging process is active, remove
that empty directory and rerun the complete packaging command. No release
upload or publication is automatic. `docs/DEVICE-LOG.md` is excluded
from installer payloads and their embedded source archives. Development SSH
requires explicit `DISC_DEV_SSH=1` and installer names ending `-devssh.zip`;
installer build/install rejects a dev-SSH manifest or hook without that flag.
Dev-key-only artifacts are separately marked `-devkey`. Never publish either.

- Linux x86-64: diskOS's static squashfs/usbboot tools and NAND writer/SPL.
- macOS arm64: diskOS's native squashfs/usbboot tools with private dylibs.
  diskOS creates its case-sensitive scratch volume for the stock filename set.
  The adapter restores Linux symlink mode 0777 without following targets before
  repacking; APFS otherwise creates links as 0755.
- Windows x86-64: diskOS's native MSYS squashfs tools plus adjacent pinned DLLs;
  Python reads/edits the upstream inode archive and feeds pseudo-files to
  mksquashfs. POSIX names, links and metadata never need NTFS extraction.
  Its PE dependency closure is checked by upstream before launch. No Docker,
  WSL, manually installed MSYS shell or custom squashfs implementation is needed.
  Install and restore require the native Windows app below. The Python
  source runtime stays build-only on Windows.

The component-only tarball has no host tools; use it with qualified LZO-capable
squashfs tools or the Docker recipe. Portable ZIPs include the tools.
For source-based launchers, Python 3.10+ and network access for the hash-pinned PyUSB 1.3.1 / PyCryptodome
3.23.0 dependencies are required. No private venv, absolute developer path or
prebuilt FiiO-derived image is shipped.

## Build the Windows x64 app

On a clean Windows x64 checkout with CPython 3.12.10, run

```powershell
python -m pip install --only-binary=:all: --require-hashes -r firmware/image/upstream/build/windows-build.lock
python -B installer/package_windows.py --verify-image
```

The Windows installer uses the complete published Alpha 2 device component set.
When targeting a new device release, update the version, commit and component
archive SHA-256 in `installer/package_windows.py` together. The Windows build
embeds the installer commit separately. Keep the pinned upstream sources, native
tools, notices and corresponding source together. Only a clean frozen x64 build
gets the diskOS Windows capability. Never use development flash flags.

The packager tests the extracted EXE and verifies that a child without the
parent's authorization refuses to run. With `--verify-image` it also downloads
the official FiiO ZIP, builds and audits the image in temporary storage, then
discards both. Neither check probes USB. The main-branch firmware workflow
retains only the Windows installer ZIP. Publish it with its SHA-256 and identify
both commits, signing status and outstanding device checks in the release notes.

Publish `installer/riffnook.py` alongside that ZIP and include both in
`SHA256SUMS`. The WSL launcher uses the Linux release. When updating it, pin
the matching Linux ZIP name, URL and digest together and run
`python3 -I installer/riffnook.py build` on x86-64 Linux as an ordinary user.
Verify the build and audit report. Test WSL USB forwarding separately before
claiming a hardware install or restore.

## Build the macOS double-click app

From a clean tracked tree with the complete matching MIPS component outputs
and production update public key/base epoch prepared as above, on an arm64 Mac:

```sh
# Build machine only: use native arm64 Python 3.10+ with working Tcl/Tk and pip.
# Package all three portable installers plus the app in one checksum list.
python3 installer/package_release.py --app
# For a macOS-only development run, use --platform macos-arm64 --app.
```

This additionally produces `dist/disc-spotify-<version>-app-macos-arm64.zip`
(with the existing development suffix when applicable). The build creates an
isolated temporary venv, installs `requirements.txt` and `requirements-build.txt`
with `--require-hashes --only-binary=:all:`, then freezes the staged portable
release. No Python installation or package download is needed by the app user.
Build-time PyPI/tool downloads still need network access. Use `--cache DIR` for
the existing hash-verified diskOS release cache. No FiiO zip is fetched or image
built during packaging, and no USB probe or device access is performed.

We use PyInstaller **onedir/windowed BUNDLE** with Tk: it already supports the
upstream Python/ctypes stack and collects Python, Tcl/Tk and Crypto native
modules. Onedir avoids extracting another runtime/tools tree at every launch,
supports inside-out signing and retains LGPL relinkable private libraries. A
Briefcase port would add an app-runtime integration, while a standalone Python
distribution would still require our own `.app` bootstrap/dependency collector.
The frozen resource root contains the allowlisted portable release, component
manifest, notices and complete corresponding source, never a checkout glob.
macOS uses its `/etc/ssl/cert.pem` for HTTPS, not a build-machine Python path.
See [PyInstaller's macOS signing notes](https://pyinstaller.org/en/stable/feature-notes.html#macos-binary-code-signing).

The app includes `Contents/Resources/runtime-licenses/index.json`. Each entry
gives the version, path relative to Resources and SHA-256 for the notice shipped
with Python, Tcl, Tk, PyUSB, PyCryptodome or PyInstaller. The build checks those
six files and the index in the assembled bundle before Developer ID signing.

Some Python distributions omit the `license.terms` files referenced by Tcl and
Tk. The packager preserves installed notices. When either is absent it reads the
exact version from the corresponding startup script and uses a checked copy of
the [Tcl](https://github.com/tcltk/tcl/blob/core-9-0-3/license.terms) or
[Tk](https://github.com/tcltk/tk/blob/core-9-0-3/license.terms) terms. The
copies match upstream tags 8.6.8 through 8.6.18, 9.0.0 through 9.0.4 and 9.1.0.
For another version, supply the original notice beside the script or compare
the new upstream tag and update `scripts/notices/macos.py` before freezing.

The GUI calls `disc_installer.run_diskos`, including upstream's CLI dispatch,
machine-wide lock and public/no-OTA component adapter. A scoped presentation
adapter supplies QueueReporter and replaces the terminal implementation of
`ui.confirm` with a blocking modal dialog. `_cli_confirm` still prints the
summary and calls `ui.confirm`; every prompt requires a fresh answer, defaulting
to Cancel. No `--yes`, base override or Windows development flag is passed.
Stock checks, stock-delta audit, backup generations, writer pin, base plan and
readback verification stay upstream-owned. Restore uses that same CLI path.

Only arm64 is packaged. The pinned upstream release has no macOS x86_64 host
tools; Intel support requires qualifying that tool closure and its dylibs,
plus a native x86_64 Python/Tk freeze. Rosetta is not an arm64-on-Intel solution.

### macOS app signing and notarization

Apple distribution requires an Apple Developer Program membership, a
**Developer ID Application** certificate/private key in the build machine's
Keychain, and Xcode command-line tools (`codesign`, `xcrun notarytool`, `stapler`,
`spctl`, `ditto`). Store notarization credentials in a named Keychain profile
using `notarytool store-credentials` outside the repo. Never put credentials,
private keys, passwords or API keys in source, shell scripts, logs or Markdown.
The macOS app signing identity is separate from the firmware update key.
See [Apple's Developer ID guide](https://developer.apple.com/developer-id/).

Supply **both** environment variables to enable the packaging hook:

- `SPOTIDISC_CODESIGN_IDENTITY`: the Developer ID Application identity name
  already installed in the Keychain.
- `SPOTIDISC_NOTARY_PROFILE`: the existing notarization Keychain profile name.

With neither variable the output is an ad-hoc preview. With only one, packaging
fails. `installer/sign_macos.py <path-to-app>` signs nested Mach-O tools,
libraries and frameworks first, then the app, with hardened runtime and secure
timestamps; verifies signatures; submits a zip to Apple; requires **Accepted**;
staples/validates the ticket; and runs `spctl`. The final distribution zip is
created only after the hook succeeds. No credentials are echoed or committed.
No App Sandbox is used: diskOS needs user-selected files, temporary build
volumes and libusb access. No broad library-validation/JIT entitlements are added.
Qualify the chosen Python/Tk runtime under hardened runtime before release.

The app zip uses `ditto` to preserve framework symlinks and executable modes.
Extract it and check that the app and `Privacy and support.txt` appear side
by side. Check that the guide matches `docs/PRIVACY.md` in each portable
installer and the component archive.
`SHA256SUMS` hashes the final transport zip; the portable
`PACKAGE-SHA256.json` is omitted from app resources because freezing/signing
changes Mach-O bytes. Component/writer pins remain enforced at runtime.

Until signed/notarized, clearly label previews and show the Finder
**right-click → Open** instructions in INSTALL.md. Acceptance still requires a
browser-downloaded quarantined zip on a clean Mac without development Python,
including launch, dialogs, tool execution and offline stapled-ticket assessment.
`Riffnook Installer.app/Contents/MacOS/Riffnook Installer --self-check` is a
host-only check of Tk, AES, component pins, bundled tool paths and libusb loading;
it never starts the controller, enumerates USB or executes a flasher. A smoke
check is not a real Gatekeeper or hardware qualification.

Host verification on 19 October 2026: all 37 installer tests pass with both
system Python 3.9 and a Python 3.13 test environment; all 59 firmware host tests
pass. The app build/runtime still requires Python 3.10+ on the build machine.
A synthetic component stage (no FiiO firmware) passed the isolated hash-checked
PyInstaller build, ad-hoc signing hook and `ditto` zip pipeline on arm64 macOS.
The relocated, freshly extracted app passed `--self-check` with only
`/usr/bin:/bin` on PATH after its build venv was deleted. Its bundled squashfs
tools launched for version checks; no usbboot process was started. This tests
runtime packaging, not a production component set, firmware build, flash,
quarantined Gatekeeper launch or Apple notarization. Exact runtime license and
dependency inventory remains part of public-release acceptance above.

## Verify the Apple Silicon installer

For a Mac and Linux prerelease, build the full versioned component set from the
merged commit. Configure the production key, epoch and Apple credentials
above, then use a Python 3.10+ environment with Tk.

```sh
python3 installer/package_release.py --platform macos-arm64 --platform linux-x86_64 --app
scripts/verify-macos-release.sh
```

The verifier checks the checksum list, extracts the shipped zip, checks the
signature, stapled ticket and Gatekeeper assessment, compares the manifest with
the local build receipts, then runs the app self-check without build overrides.
From the extracted portable folder on each host, run
`sh install.sh build --firmware "/path/to/official.zip"` without the release
environment variables. Keep the image private. Update the direct download
links in README and INSTALL whenever the version changes.

Tag the tested commit as `v<firmware/VERSION>`. Attach the app zip, both portable
installers, components, source and their SHA256SUMS from this run to a GitHub
prerelease. List the supported host, device tests still outstanding, base epoch,
public key fingerprint and component hashes in the release notes.

## Licenses and release acceptance

Retain root LICENSE/THIRD_PARTY.md, UI COPYING, native/helper dependency licenses,
upstream LICENSE/NOTICE.md/licenses and complete corresponding source. Our UI and
helper are GPL-3.0-or-later; diskOS installer Python is MIT. diskOS's host tools
and linked libraries have GPL/LGPL obligations: package their supplied complete
source, relink/build recipes and notices alongside each host archive. The source
tarball includes this repository's UI/helper/native source and all tracked build
inputs. Source availability must be public/accessible to every binary recipient
before a public release; a private GitHub link alone is insufficient. Upstream's
NOTICE.md details the native dependency terms and SPL source provenance.

Verify installer archives contain no FiiO zip/rootfs/image or credentials. Test
fresh extracted installers (including dependencies) on each target OS, including
macOS case collisions and Windows archive editing. Packaging on macOS is not
proof of Windows/Linux runtime behavior. Confirm upstream Windows support before
enabling that flow. Hardware reboot with saved login, Wi-Fi interruptions,
actual playback, NAND write/readback and restore are separate acceptance gates;
this firmware task performs none of them.

## Host verification on 16 October 2026

The complete V2.57 image built from base source `1da1377` is audited in
[`firmware-audit.json`](firmware-audit.json): 100,663,296 bytes, compressed
filesystem 90,091,520 bytes including alignment, 10,571,776 bytes headroom,
and 23 changed/added paths. The audit lists old/new hashes for every affected
regular file. The two stock owner normalizations (`run/dbus`, `var/www`) come
from upstream's required `-all-root`; no stock executable content changed except
the guarded `bin/rm` replacement. The patched `usr/project/fiio_init.sh` is listed
separately.

Five boot/stock-applet tests and eight installer tests pass. The actual V2.57
BusyBox binary hash and complete QEMU-executed `--list` agree with the committed
inventory. Its shell accepts S99. `scripts/test-native.sh` passes 139 service
fixtures (including stale-socket recovery), three trust tests, helper self-check
and four receiver-volume tests.

The new image also passes the existing devkit packaged-userspace QEMU harness:
UI first paint, exact native/helper binding, four signed-out INFO/STATUS/
COMPLETION/INFO exchanges, advertised artwork+queue capabilities, key-only empty
login state, and normal poweroff. Both processes, sockets and S99 ownership
records disappear before the emulator cleanup sweep. Individual native/helper
exit statuses remain unknown. Stock rcK returns 1 from the unchanged start-only
S01 script; the harness checks that exact vendor contract instead of calling it
exit 0. No global binfmt handler changed; all descendants were joined.

The run uses the existing `disc-packaged-proc-stat:20261016-2` image and
`packaged_startup` overlays, private user/mount/network/IPC/PID views, modeled
framebuffer/audio/input devices, empty temporary userdata and loopback-only
networking. The harness was adapted for our image/UI hashes, explicit helper
argument, production capability fields and the official stock 0775 permissions
on five init scripts. The image's init scripts were executed unchanged.
The first shutdown attempt exposed the procfs disappearance race now covered
by the boot regression test. Runtime shims and board stubs remain emulator-only.
This is userspace emulation, not execution of the physical DISC kernel or NAND.

A freshly extracted macOS arm64 installer also builds and fully audits the same
component set using bundled native tools and a newly created Python 3.13 venv,
without Docker or the research devkit's private venv. All three host archives
are produced and checked for accidental firmware/image/vault entries. Linux
and Windows native installer runtime checks are still pending. Windows source
flashing remains disabled by upstream. No USB enumeration, SSH, hardware access,
flashing, real sign-in, playback or saved-login reboot was performed.

## F-5 combined update verification

Build `scripts/build-updater.sh` before portable release packaging; the component
manifest includes the static updater and profile hook and binds every public key.
The component/installer archives retain `firmware/update` (including public keys
and corresponding updater/packager source). Use `scripts/package-update.sh
--version <version> --epoch <increasing-sequence>` for the four-component signed
app bundle. Both `--key` and `--public-key` are required. Sign from a clean
checkout of the build commit with a version matching `firmware/VERSION`.
See [offline signing inputs](UPDATING.md#development-signing-and-packaging)
when transferring the build to a separate signing host. App bundles cannot
change init scripts, base compatibility, trust roots or kernel/firmware.

The F-5 host build has 10,485,760 bytes (10 MiB) compressed-image headroom in
a 100,663,296-byte image. This is rootfs headroom, **not** free userdata for
updates. The image audit generated beside the build remains the exact authority
for component/key hashes and stock deltas. Hardware acceptance is outstanding;
see UPDATING.md. Historical F-2/QEMU results above apply to their stated source
revision, not automatically to the new combined-update startup path.
