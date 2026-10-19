# Releasing firmware and installers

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
scripts/package-release.sh
```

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
`dist/`, then writes `SHA256SUMS`. No release upload or publication is automatic. `docs/DEVICE-LOG.md` is excluded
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
  **Windows flashing stays disabled by upstream's source-runtime gate.** Do not
  advertise qualified Windows flashing merely because the zip was produced.

The component-only tarball has no host tools; use it with qualified LZO-capable
squashfs tools or the Docker recipe. Released installer zips include the tools.
Python 3.10+ and network access for the hash-pinned PyUSB 1.3.1 / PyCryptodome
3.23.0 dependencies are required. No private venv, absolute developer path or
prebuilt FiiO-derived image is shipped.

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
app bundle; use `--key`/`--public-key` for production authority. App bundles cannot
change init scripts, base compatibility, trust roots or kernel/firmware.

The F-5 host build has 10,485,760 bytes (10 MiB) compressed-image headroom in
a 100,663,296-byte image. This is rootfs headroom, **not** free userdata for
updates. The image audit generated beside the build remains the exact authority
for component/key hashes and stock deltas. Hardware acceptance is outstanding;
see UPDATING.md. Historical F-2/QEMU results above apply to their stated source
revision, not automatically to the new combined-update startup path.
