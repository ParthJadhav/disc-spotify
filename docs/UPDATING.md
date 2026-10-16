# Signed app updates

Flash a base image containing the combined updater and your trusted public key
once (see [INSTALL.md](INSTALL.md)). Earlier images built without this trust
root cannot acquire it through an app update. No app bundle flashes firmware,
replaces init scripts, opens SSH, or changes the saved login.

## Apply a release

1. Download the release's `disc-spotify-update.dspu` from its official source.
2. Copy that exact filename to the **root of the DISC's music microSD card**
   (the same card exposed by the DISC's USB mass-storage mode), or put it on the
   card with a card reader. Safely eject/disconnect mass storage.
3. Insert the card and reboot into diskOS. Leave the device powered while it
   verifies and installs. Start playback normally.

All four components travel together: UI, native service, audio helper and artwork
decoder. The updater checks signatures, every size/hash, base compatibility,
release sequence and available space. It rejects unsafe input and retains the
embedded `/opt/diskos` baseline. Each selected version gets two consecutive unconfirmed boot attempts. After
30 seconds, S99 confirms its owned native plus the exact installed UI/native/helper process
inodes; otherwise the next boot after those attempts rolls back. This checks
startup liveness, **not** playback, saved-login migration or long-term stability.

The card file can stay in place: a durable release high-water mark prevents
reinstalling it, including after rollback. Remove it to reclaim card space.
A rejected update leaves the current verified set selected. There is no updater
UI yet. A small public-event log is at `/usr/data/disc-spotify/update.log`.
If space is insufficient, free music-independent userdata through supported app
controls or use a smaller release; never delete the vault or reduce the updater safety
reserve to force installation.

## Device paths and boot integration

- Read-only verifier: `/opt/diskos/bin/disc-update`; trusted public keys:
  `/etc/disc-spotify-update/keys/*.pem` (up to eight); baked downgrade floor:
  `/etc/disc-spotify-update/base-epoch`.
- Installed sets: `/usr/data/disc-spotify/app/<version>/`, each with `manifest`,
  `signature`, `mq_ui`, `disc-resident-service`, `disc-audio`, `diskos-artdec`.
- `/usr/data/disc-spotify/active` is one atomic **text pointer/state record**:
  selected version, previous version, highest accepted epoch, attempts, health.
  It is deliberately not a separately updated symlink and counter pair.
- Download hook: atomically rename a completed bundle to
  `/usr/data/disc-spotify/updates/pending/disc-spotify-update.dspu`, then reboot.
  Future Wi-Fi code should download to a temporary sibling, fsync it, rename it,
  fsync its parent, and expose verification failures from the update log. It must
  not modify the active record. No networking or download UI is added here.
- `/tmp/.disc_spotify_selection` and `/tmp/disc-spotify-app` bind the selection to
  this boot. The profile exports the UI's existing helper/artdec overrides using
  this fixed boot alias. S99 uses concrete version paths, including for stop and
  its existing executable/inode/argv ownership checks.

S97 invokes the updater inside its existing 180-second supervisor/process group,
before S98/UI and S99/native. The updater has a 140-second total deadline and
15-second crypto/hash child deadlines. It reads already mounted `/tmp/sdcard`
and `/mnt/external_sd` paths. Stock startup does **not** mount the music card
before S97: its player/UI mounts `/dev/mmcblk0p1` later at `/tmp/sdcard`.
Consequently the boot updater optionally creates a private mount namespace and
opens that partition read-only (`exfat`, then `vfat`, with nosuid/nodev/noexec) at
`/tmp/disc-update-media`. It never opens a USB block device or formats media.
Mounts cannot propagate outside this namespace and disappear on process exit,
including SIGKILL. Failure to obtain this view is logged and the pending-download
route still works. No insert/remove or live-update daemon is installed.

After full signature/hash verification, the updater returns the authenticated UI
SHA256/size to S97. Its existing ELF checks, quarantine, repair, hardlink/copy and
readiness gates remain active. Upstream's independent UI-only OTA stays disabled:
its trial launcher must not roll the UI back independently of native/helper.
A failed updater revokes the boot selection and S97 returns to the baseline pin.
No userdata shell configuration or manifest is sourced/evaluated.

New files are written to a private same-filesystem `.install` directory, fsynced,
verified again, then renamed to the immutable version directory. Its parent is
fsynced before the complete state record is fsynced and atomically renamed.
A power cut leaves either the old pointer or a complete authenticated new set;
leftover staging/unselected directories are removed on a subsequent successful
boot. Only the active and previous sets remain after garbage collection. A
verified previous set (or baseline) is selected before accepting another update.
An unconfirmed version cannot be superseded until confirmed or rolled back.
Every diskOS app boot re-arms the startup counter, including previously confirmed
versions; S99 clears it only after a successful startup check.

The signed `required_free` is peak **additional** install bytes plus metadata;
the updater additionally keeps a 32 MiB update safety reserve on `/usr/data`.
Native scratch now uses RAM tmpfs. The disk reserve remains pending the full
capacity/recovery work in #32; this scratch change does not establish that
removing it is safe.

Base and app bundles must use compatibility family
`disc-spotify-v2-fiio257-mipsel`; v1 and v2 are deliberately rejected across the
base/app boundary. `min_base=1` denotes the first base in that family.
The existing active/previous sets and any downloaded bundle are already counted
as used space by `statvfs`. Wi-Fi downloaders must budget both bundle and installed
payload; SD installation does not duplicate the bundle onto userdata. Actual
capacity, UBIFS overhead and account/cache usage can make an update inadmissible.

## Development signing and packaging

The stock rootfs contains **OpenSSL 1.1.1f** and BusyBox `sha256sum`. This updater
reuses diskOS/diskos-disco's P-256/SHA-256 `openssl dgst -verify` primitive and
strict line-based manifest approach, with a new four-component envelope. It
does not ship a custom cryptographic implementation. Verification runs fixed
absolute commands with a clean environment and checks exit status.

This branch includes a **DEVELOPMENT public key only**. Its private P-256 key
was generated outside the repository at
`~/.config/disc-spotify/signing/dev-p256.key`, mode 0600 (P-256, the curve the
stock OpenSSL 1.1.1f verifies). Do not treat this key as a
production release authority. It is never baked into an image, bundle or source
archive. The build never generates or silently replaces private keys.

```sh
scripts/build-ui.sh
scripts/build-native.sh
scripts/build-helper.sh
scripts/build-updater.sh
scripts/package-update.sh --version 0.2.0 --epoch 2
```

The output defaults to `build/disc-spotify-update.dspu`; existing outputs are
refused. Each changed release needs a unique version (1–32 ASCII alphanumeric,
`.`, `_`, `-`, starting alphanumeric) and strictly increasing numeric `epoch`
(1–999999999). Semver text is informational; **epoch** enforces ordering.
`--min-base 1` selects the minimum base ABI number. The separate compatibility
identifier is `disc-spotify-v2-fiio257-mipsel`; changes to startup, trust or storage layout need
a new base image. Native releases must retain backwards-compatible saved-state
formats for rollback. Packaging refuses non-MIPS ELF inputs, keys inside this
repository, loose private-key permissions and a key/public-key mismatch.

The binary envelope is `DSPU0001`, big-endian uint32 manifest length and signature
length, ASCII manifest (max 2047 bytes), DER signature (max 128 bytes), then the
four exact payloads in the order above. There are no archive paths, executable
scripts, links or compression to extract. The signed canonical schema includes
format/version/epoch/compat/min_base/required_free followed by each component's
size and SHA256. Unknown/duplicate/missing fields, control bytes, extra/truncated
payload, wrong architecture, wrong signature or wrong hashes are refused.

## Production key creation and rotation

Create the real release key **outside every checkout**, preferably offline. Keep
it backed up with restricted access; only the public half belongs in source.
For example (choose a fresh path; never overwrite an existing key):

```sh
umask 077
mkdir -p "$HOME/.config/disc-spotify/signing"
# Run only if release-p256.key does not already exist.
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
  -out "$HOME/.config/disc-spotify/signing/release-p256.key"
openssl pkey -in "$HOME/.config/disc-spotify/signing/release-p256.key" \
  -pubout -out firmware/update/keys/release.pem
```

For each base-image release, set `firmware/update/base-epoch` to that release's
epoch (development baseline is 0). Older app bundles and installed sets are
then refused even if userdata predates this base image.

Before production image assembly, **remove `development.pem`** from the public-key
set and provision the release public key. Package using `--key` and
`--public-key firmware/update/keys/release.pem`. Record the public-key fingerprint,
source revision and complete component hashes in release notes. Keep source and
license delivery obligations from [RELEASING.md](RELEASING.md).

For rotation without another base flash, provision the next public key in the
initial read-only key set as well. An already provisioned next private key can
sign a later higher-epoch release. Adding/revoking a trust root or recovering
from loss/compromise of all provisioned keys requires a new base image. This
simple trust model has no downloaded key delegation or remote revocation; don't
claim that an app bundle can change its read-only trust roots.

## Host verification and remaining hardware work

```sh
python3 -m unittest discover -s firmware/tests -v
scripts/test-updates-stock.sh /absolute/path/to/extracted-stock-rootfs
scripts/build-image.sh /absolute/path/to/official-v257.zip
```

The updater suite compiles/runs the real parser and state machine in private
host directories. The stock variant cross-compiles and executes the actual static MIPS updater
state machine, firmware OpenSSL and BusyBox hashing under QEMU. It also checks
S97/S99 syntax with the stock BusyBox shell.
No global binfmt handlers are registered. Shell tests cover stock-applet use and
S99's start/stop identity contract. These checks do not boot the physical kernel.

Hardware acceptance remains: cold-boot mount-namespace/exfat/vfat availability,
USB mass-storage handoff after safe ejection, actual userdata headroom, watchdog
interaction and UI/helper/artdec bindings, saved-login playback, two failed starts,
and real power interruption during NAND writes. A kernel I/O operation stuck in
uninterruptible sleep can outlive a userspace deadline; the existing S97 parent
still proceeds without readiness. No physical-device operation was performed
while implementing this feature.

### Native OOM recovery limit

Native deliberately has `oom_score_adj=1000`; the audio helper remains at 0.
An OOM kill can therefore retire native before the helper or stock UI. S99 is
one-shot startup, not an external supervisor; native's helper supervision dies
with native. The stock watchdog targets `mq_ui`/`mq_player`, not
`disc-resident-service`, so it does not provide Spotify recovery. After a native
OOM kill, restart the service with `S99disc_spotify start` (or reboot). S99 checks
and retires stale ownership records before starting a replacement.

The UI displays “Spotify isn't responding” and “Retrying automatically” while
its socket reconnect loop runs. That loop cannot restart the native process;
automatic reconnection succeeds only after the service has been restarted.
No automatic native restart after OOM is claimed by this release.
