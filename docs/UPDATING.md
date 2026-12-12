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
embedded `/opt/diskos` baseline. Each new trial version gets two consecutive unconfirmed boot attempts. After
30 seconds, S99 confirms its owned native plus the exact installed UI/native/helper process
inodes; otherwise the next boot after those attempts rolls back. This checks
startup liveness, **not** playback, saved-login migration or long-term stability.

The card file can stay in place: a durable release high-water mark prevents
reinstalling it, including after rollback. Remove it to reclaim card space.
A pending-download bundle is deleted after the installed set and active state
are durable. Removable-card files are never deleted or modified.

Before staging, the updater durably records the source identity, baked base
epoch and a sorted SHA-256 digest vector of the trusted public-key filenames and
contents. Pending-download identities use device/inode, size and
modification/change timestamps. Card identities use size, mtime and a bounded
64-bit FNV-1a fingerprint of the first and last 64 KiB, which includes the entire
manifest/signature. They do not depend on device/inode/ctime, which can change
when FAT/exFAT is remounted. Sampling reads at most 128 KiB with a 4 KiB buffer;
it is a retry key, not authentication or a complete payload hash. Payload
acceptance still requires every signed SHA-256 hash.
Changing the base floor or trust roots resets this identity. Deterministic
format, compatibility, downgrade, version-reuse and length rejections are final
for that identity. Signature rejection is final only when the verifier exits
1 and its bounded stdout is exactly `Verification Failure` followed by one
newline. OpenSSL 1.1.1f also exits 1 for key/signature/manifest load or read errors
and allocation failure; these, other stdout, output overflow, fork/exec errors
and alarm termination are transient.
Space, I/O, payload verification and interrupted attempts get at most **three
boot attempts per identity**, debited before staging so interrupted boots count.
An exhausted or final record logs `ALREADY_ATTEMPTED` on each skipped boot.
A transient failure can recover on either remaining boot without replacing the
file. After the budget is exhausted, replace the card file with a fresh download
whose contents or mtime changes; recreating identical card bytes with the same
mtime does not reset the budget. Downloaders must atomically rename a fresh
file to the pending path.
Old attempt records without this identity/budget are retried under the new rules.
A pre-publication rejection does not change the selection or consume an epoch.
If the attempt record or trust digest cannot be written/read, staging is skipped
and the current verified selection continues. Trust-digest execution failures
have a separate three-boot budget, debited before hashing, keyed by the source,
base epoch and cheap trust-file metadata. Changing those files or the source
identity permits hashing again; successful hashing clears this separate budget.
An already final/exhausted main record uses a read-only trust recheck and writes
no trust ledger on success. A failed recheck consumes the trust budget after the
failure and cannot stage anything. Interrupted read-only rechecks do not debit
this budget; all rechecks still have the child/total deadlines. Trust contents
are rehashed rather than accepted from a userdata cache.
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
  The format marker is separate: `/usr/data/disc-spotify/state-format` contains
  `2` plus a newline. The active record retains the original ordered schema so
  older updaters can parse it after a base-image downgrade. On migration, an
  old record without a marker at `attempts=1` is treated as confirmed, including
  `previous=baseline`. This preserves the old updater's post-confirmation state.
  **Inherent limit:** a genuinely unconfirmed old-format trial at `attempts=1`
  is indistinguishable and is also treated as confirmed. Legacy normalization
  is durable before the marker is published; marker failures keep selection
  boot-only and skip installs/GC. Existing inline `format=2` records are accepted
  and rewritten to the original schema only after the marker is durable.
  New trials retain the two-boot limit even when they have a previous set.
  It is deliberately not a separately updated symlink and counter pair.
  Before returning from an older updater to this one, remove `state-format`
  while the updater is stopped so the older updater's confirmation records
  receive legacy migration. Preserve `active` and its `highest` value. If
  downgrading directly from a round-2 image whose active record still starts
  with `format=2`, first run this updater or atomically remove that first line
  while stopped; older parsers cannot read that inline marker.
- Download hook: atomically rename a completed bundle to
  `/usr/data/disc-spotify/updates/pending/disc-spotify-update.dspu`, then reboot.
  Future Wi-Fi code should download to a temporary sibling and fsync it.
  Hold an exclusive flock on the updater's private
  `/usr/data/disc-spotify/update.lock` across the rename and parent directory
  fsync. This serializes publication with the updater's final identity check
  and unlink. If the pending path has already changed during installation,
  cleanup leaves the replacement for a later boot and logs `PENDING_CHANGED`.
  Never rewrite a pending bundle in place or modify the active record. Expose
  verification failures from the update log. No networking or download UI is added here.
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

Each boot verifies the selected app's signature and all four component
hashes before launch. A confirmed app needs only that one verification when
there is no update file or a different update has a final or exhausted
retry record. The updater still checks the source identity and trust roots.
A pending download whose manifest and signature match the current or
previous set may be left over from an interrupted cleanup. Before deleting it, the updater
verifies the full selected set and compares both metadata files again after
any rollback. Unconfirmed trials keep their early rollback checks. Before
staging an eligible update the updater also verifies the current set so a
damaged installation cannot become the rollback target. No boot reuses a
previous boot's verification.

After a successful 30-second wait, S99 passes the first native launch's
PID, start tick and executable inode to `disc-update confirm-trial` as
one argument. The updater checks that the boot selection matches the
active record. After verifying the files, UI and helper, it rechecks
that launch against the supervisor record and the live process in
`/proc`. A pending stop, a reused PID or a replacement service running
the same binary leaves the trial unconfirmed. For a previously confirmed release this
call leaves the active record alone and skips the extra hashes. An explicit
`disc-update healthy` still verifies the files and running processes even
on a confirmed release. Both changes require an updated base image.

New files are written to a private same-filesystem `.install` directory, fsynced,
verified again, then renamed to the immutable version directory. Its parent is
fsynced before the complete state record is fsynced and atomically renamed.
A power cut leaves either the old pointer or a complete authenticated new set;
leftover staging/unselected directories are removed on a subsequent successful
boot. If state publication fails, the updater restores the old atomic record
when possible and retains the old verified selection for this boot. Further
installs and garbage collection are skipped; both complete sets are retained
until a later boot resolves any directory-fsync uncertainty. Only the active and previous sets remain after garbage collection. A
verified previous set (or baseline) is selected before accepting another update.
An unconfirmed version cannot be superseded until confirmed or rolled back.
Only an unconfirmed trial increments the startup counter. Confirmation is
permanent for that installed set: two later short boots cannot demote or delete
it. Deterministic signature/hash corruption or an exhausted trial can persist
a rollback to a verified previous set or baseline. A transient verifier/hash/I/O
error in either selected or fallback set uses a verified previous set or baseline
**for this boot only**: no active-state write, no further installs and no GC.
The durable confirmed selection and both retained sets survive subsequent boots
and are selected again when verification succeeds. A deterministic verification
rollback also skips GC on that boot; later boots may collect unselected sets.
If a rollback or trial-counter write fails (including ENOSPC or uncertain
rename/fsync), fallback is likewise boot-only, with no recursive state save.
Both sets are preserved for a later boot. S99's existing startup check needs no
change for this policy.

The signed `required_free` covers peak **additional** installation bytes: one
payload set plus metadata. The packager requires at least **max(8 MiB,
payload + 64 KiB)** and defaults to max(8 MiB, payload + 1 MiB). The updater
requires that amount **plus max(8 MiB, floor(required_free / 16))** free on
`/usr/data`, using `statvfs` available blocks. There is no fixed 32 MiB reserve.
A 19,000,000-byte payload therefore needs 28,437,184 available bytes with the
default metadata allowance, fitting both 50 MB free and 31 MB free after one
19 MB installation. Existing app sets and a pending download are already counted
as used space; do not add their sizes again to this admission check. A pending
bundle still needs room alongside its installed payload until commit; SD is
preferable when userdata cannot hold both.

Installation streams directly from the source into the private `.install`
directory without a second bundle copy or full payload in RAM. The selected set
remains intact until complete files are authenticated, fsynced and renamed, then
the state record is atomically committed. So does the previous set, unless it
is retired for space as described below. Garbage collection keeps
the active/previous sets. This makes an interrupted install leave a bootable
selection; it does not establish real UBIFS power-cut or capacity qualification.
Native scratch uses RAM tmpfs.

Two installed full-size sets can leave too little room for a third on the
69 MB volume. When an authenticated, newer update fails the space check, the updater
first removes unselected leftovers, such as a trial that ran out of attempts
or the remains of an interrupted retirement, and checks again. A boot that
rolled back because verification failed skips this, as it skips garbage
collection. If the update still does not
fit, it retires the **older rollback set**. It does this only when:

- the current set is confirmed (`healthy=1`) and passed verification on this boot;
- no verification rollback or uncertain state write happened on this boot;
- the space expected back, added to the available space, admits the update.

UBIFS reports a file's length but stores it compressed, so on that volume the
updater expects only half of the set's length back, and logs
`RETIREMENT_EXPECTS_HALF` when it retires on that basis. It does the same when
it cannot identify the filesystem. This keeps it from giving up a rollback set
for an update that would be refused anyway. The actual ratio on a DISC has not
been measured: if the volume returns less than half, a rollback set can still
be given up for a refused update, and if it compresses very little, the third
full-size update is refused with both sets kept.

The state record is first published with `previous=baseline`, then the older
directory is unlinked and the filesystem synced, because UBIFS credits deleted
files to `statvfs` only after a commit. The log records `PREVIOUS_RETIRED`,
or `PREVIOUS_RETIRE_INCOMPLETE` if the directory could not be removed.
Files that still have another hard link, such as an unchanged UI that S97 kept
installed, are not counted as reclaimable. The current set is never removed to
make space. It becomes the rollback target of the incoming trial, and the
flashed baseline remains the last resort below it.

If the incoming payload then fails verification or staging, the device keeps
running the current set with the baseline as its only fallback until the next
successful update. An unconfirmed trial keeps its rollback set: a further
update waits until that trial is confirmed or rolled back. The expected figure
is an estimate, so admission always uses the available space measured after
the retirement. If that is still short the update is refused with
`SPACE_REJECTED` and the rollback set is not restored.

This does not make a full-size download fit beside two installed sets. A
bundle in `updates/pending` occupies the same volume (issue #59), so repeated
full-size updates need the card as the source.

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
absolute commands with a clean environment and checks exit status plus the
exact bounded failure output described above.

This branch includes a **DEVELOPMENT public key only**. It is baked in only
with explicit `DISC_DEV_KEY=1` (also implied by `DISC_DEV_SSH=1`). Release mode
requires `DISC_UPDATE_PUBLIC_KEY=/absolute/path/outside/checkout/release.pem`
and a non-zero `DISC_BASE_EPOCH` (or a non-zero `firmware/update/base-epoch`).
It rejects the development SubjectPublicKeyInfo DER SHA-256 fingerprint even
if that key is renamed or its PEM formatting changes. A released installer
carries the selected public key and epoch pinned in `component-manifest.json`;
it needs no external key file to rebuild the image. This also applies to an
explicit `-devssh` installer packaged with an external production public key:
its bundled trust set takes precedence over the development-key fallback.
No private key is included. Colima's `build-image.sh` requires the public-key
input's resolved path under `$HOME`, outside the checkout, like its other inputs.
Public keys must be canonical uncompressed P-256 SubjectPublicKeyInfo PEM; other encodings are refused.
The build never generates or silently replaces private keys.

For a release, commit the target version in `firmware/VERSION` before building
(for example, `0.2.0` below). Use a clean Git checkout of that exact commit on
the signing host. The signing command checks the local build records against
the four payload hashes before opening the signing key and again before
publishing. An offline signing host can use `--build /path/to/build` with
the original `ui/`, `native/` and `helper/` output directories, including
their `build-*.json` files and float labels. Transfer these over a trusted
channel. The records catch stale builds but cannot authenticate their origin.
The updater itself stays on the base image.

Only the repository's known development key with explicit development mode
can sign local test versions without those records. Development flags alone
do not relax release checks for any other key. Never distribute a test update.

```sh
scripts/build-ui.sh
scripts/build-native.sh
scripts/build-helper.sh
scripts/build-updater.sh
scripts/package-update.sh --version 0.2.0 --epoch 2 \
  --key /outside/checkout/release-p256.key --public-key /outside/checkout/release.pem
```

The output defaults to `build/disc-spotify-update.dspu`. Build on a local
filesystem that supports hard links. The packager publishes a complete file
without overwriting another build's output or partial file. Copy the finished
bundle separately to media that lack hard links. Each changed release needs a unique version (1–32 ASCII alphanumeric,
`.`, `_`, `-`, starting alphanumeric) and strictly increasing numeric `epoch`
(1–999999999). Semver text is informational; **epoch** enforces ordering.
`--min-base 1` selects the minimum base ABI number. The separate compatibility
identifier is `disc-spotify-v2-fiio257-mipsel`; changes to startup, trust or storage layout need
a new base image. Native releases must retain backwards-compatible saved-state
formats for rollback. Both signing arguments are required; no development private key is selected by default. Packaging refuses non-MIPS ELF inputs, keys inside this
repository, loose private-key permissions and a key/public-key mismatch.

The binary envelope is `DSPU0001`, big-endian uint32 manifest length and signature
length, ASCII manifest (max 2047 bytes), DER signature (max 128 bytes), then the
four exact payloads in the order above. There are no archive paths, executable
scripts, links or compression to extract. The signed canonical schema includes
format/version/epoch/compat/min_base/required_free followed by each component's
size and SHA256. Unknown/duplicate/missing fields, control bytes, extra/truncated
payload, wrong architecture, wrong signature or wrong hashes are refused.

## Production key creation and rotation

Provision the real P-256 release authority **outside every checkout**, preferably
offline, with restricted access and backups. This build does not generate keys.
Keep the production public-key input outside the repo too; only its public half
is copied to a pinned installer bundle. Configure a production base, for example:

```sh
export DISC_UPDATE_PUBLIC_KEY=/outside/checkout/release.pem
export DISC_BASE_EPOCH=2
scripts/build-image.sh /absolute/path/to/official-v257.zip
scripts/package-release.sh
```

The base epoch must be non-zero in release mode. Older/equal-epoch app bundles
and installed sets are refused even if userdata predates this base image.
Record the public-key fingerprint, source revision and complete component hashes
in release notes. Keep source and license delivery obligations from
[RELEASING.md](RELEASING.md). Explicit dev-SSH installers require
`DISC_DEV_SSH=1` both when packaging and building/installing and end in
`-devssh.zip`; never publish them. Dev-key-only archives are marked `-devkey`.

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

To rehearse an actual app update, first build all four components from
the same clean commit as described in [Releasing](RELEASING.md). With
the image builder and MIPS test images available locally, run this from
the checkout with your own official firmware ZIP.

```sh
scripts/test-updates-stock.sh --firmware /absolute/path/to/SNOWSKY_DISC_update_20260909_v257.zip
```

This mode checks the ZIP and extracted root filesystem against the installer
pins. It extracts the stock tools and libraries into a temporary Docker volume.
The release CLI signs the four app binaries using a disposable test key outside
the checkout. Only the public half and the bundle enter the test container.
The script removes the test files and volume on exit.

Two tests start from a synthetic confirmed release. They check rejection one
byte below the modeled free-space threshold, installation at the threshold,
and the bytes of all four selected files. One trial rolls back after two
unconfirmed starts. The other simulates healthy processes and checks that
the new files stay selected for three further boots. Without the ZIP option
these cases use synthetic payloads.

The ZIP run also stages the signed bundle in the pending directory on a
private 51,000,000-byte tmpfs. This models the free space reported in
[#59](https://github.com/ParthJadhav/disc-spotify/issues/59). The MIPS
updater reads available blocks with `statvfs`. An extra allocation forces a
low-space rejection. After that allocation is released, the same download
must install, disappear from pending, and survive confirmation and reboot.
The test reports free bytes before and after download and the installation
threshold. It exercises a first update from baseline.

A second test on the same volume installs four full-size releases in a row
from a source outside the budget. The third and fourth each retire the older
rollback set, and the unconfirmed fourth rolls back to the third. tmpfs has
no compression or NAND overhead, so the retirement estimate, the commit that
credits deleted files and the actual free space still need a check on a DISC.

The updater suite compiles/runs the real parser and state machine in private
host directories. The stock variant cross-compiles and executes the actual static MIPS updater
state machine, firmware OpenSSL and BusyBox hashing under QEMU. It also checks
S97/S99 syntax with the stock BusyBox shell. It checks the stock OpenSSL version
and asserts that a real signature mismatch emits exactly `Verification Failure`
plus a newline with exit status 1; a real key-load error remains transient.
Host OpenSSL releases that emit a different spelling are conservatively treated
as transient by the same parser.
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

The [S99 init script](../firmware/init/S99disc_spotify) supervises the
installed native service. If the child exits unexpectedly, even with status
zero, its parent waits 1, 2, 4, 8, 16 and then 30 seconds between launches.
A run lasting at least 60 seconds resets the delay to one second. The parent
checks that the previous owner retired before replacing it. A replacement
cannot confirm the original launch's update health trial.

Use the init script's `stop` action for an intentional shutdown. It records
the stop before waiting for the control lock. Sending TERM to the child
alone leaves the parent free to launch it again. An earlier image may lack
this supervisor. Check the installed version before relying on it.

Native sets `oom_score_adj=1000`. If the kernel kills it under memory
pressure, recovery depends on the parent surviving, ownership checks passing
and enough memory becoming available. The UI can reconnect to a replacement
but cannot launch it. If the parent has also exited, use the init script's
`start` action or reboot. The [host tests](../firmware/tests/test_respawn.py)
exercise unexpected exits, stop during backoff and trial identity. Recovery
from real memory pressure and audible playback still need a DISC test.
