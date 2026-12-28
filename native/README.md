# Native Spotify service

`service/` is the materialized source used for the installed `6102d875` service:
48 files in `spotify-queue-mips-1/inputs/src`, plus the separately mounted protocol
build script. `IMPORT.json` records every service file's original hash. No patch
chain needs to run during a production build. The six librespot 0.8.0 crates,
patched Ogg demuxer and `disc-trust` live in `third_party/`; see its `PATCHES.md`.
Unmodified dependencies come from crates.io and are pinned by `Cargo.lock`.

## Build and test

From the repository root:

```sh
scripts/build-native.sh             # build/native/disc-resident-service + SHA256SUMS
scripts/build-helper.sh             # build/helper/disc-audio + SHA256SUMS
scripts/test-native.sh              # full synthetic Linux suite, including protocol v8 and queue fixtures
```

The first step fetches locked dependencies with network access. Compilation and
tests run with Docker networking disabled. `DISC_SKIP_FETCH=1` skips fetching
once the cache is populated. Logs and Cargo targets stay under `build/`.
See [BUILDING](../docs/BUILDING.md) for toolchain setup and overrides, and
[REPRODUCIBILITY](REPRODUCIBILITY.md) for measured hashes and differences.

## Architecture and launch

The single resident actor owns enrollment, the encrypted credential vault,
catalog generations, artwork, playback and queue tickets. Librespot decodes to
PCM. An owned `disc-audio` child sends PCM to the stock receiver; it does not open
the DAC itself. The default service does not automatically enable the helper.

The firmware launcher must prepare owned `0700` directories before use:
`/usr/data/disc-spotify`, its `vault` child, `/run/disc-spotify` and
`/run/disc-spotify/scratch` (tmpfs). Paths must be
absolute, distinct, without symlinks. Example launcher command:

```sh
DISC_SPOTIFY_ART=1 DISC_SPOTIFY_QUEUE=1 \
  /opt/diskos/bin/disc-resident-service --resident-service --manage-audio-helper
```

Modes: `--resident-service` runs persistently; `--check-service-config` validates
configuration/storage without authentication. Both accept `--state-dir`,
`--vault-dir`, `--scratch-dir`, `--catalog-socket`, `--audio-socket` and
`--audio-helper` (each takes a path). Changing `--state-dir` does **not** rebase
the other defaults: supply all child paths too. The helper default is
`/opt/diskos/bin/disc-audio`. `--manage-audio-helper` opts into child ownership.
`--simulation-discard` is a host simulation mode and cannot accompany managed
audio. The default executable accepts only the two service modes above.
The `qualification` Cargo feature adds the standalone `--fixture-*`,
`--qualification-*` and benchmark commands to a debug host build. MIPS
builds and builds with debug assertions disabled refuse that feature.
Use `scripts/test-native.sh` for offline verification. In the network-isolated
Linux container, the suite connects the UI's C catalog client to the service
over a private Unix socket. It walks a generated catalog in both directions,
checks that a stale tap is refused and the next tap selects the right row,
then reconnects to stop the pending selection and sign out. A second session
uses pointer events on the headless LVGL screen to open Liked Songs, turn
the page and select its third row. The service checks the actual track ID
and row index in both sessions. Authentication and catalog data are synthetic.
Audio and physical touch still need a device check.

Feature flags are enabled only by the exact value `1`:

- `DISC_SPOTIFY_ART`: artwork fetching/chunks and advertised artwork capability.
- `DISC_SPOTIFY_QUEUE`: queue status, next/previous and completion-driven advance.
- `DISC_PLAYBACK_DIAGNOSTIC`: fixed-field playback/helper diagnostic observations.
  Set to `1` to include [sender timing](../docs/research/audio-stability-quality.md)
  at a seek, pause or stop when running the matching helper.
- `DISC_LIBRARY_PROBE`: opt-in diagnostic library probe command.

`offline-native-catalog-test` is a Cargo feature used only for synthetic in-memory
HTTP fixtures; shipping builds omit it. Normal service use requires Wi-Fi and a
Spotify Premium account. Build/test commands require neither an account nor a device.

## IPC v8 (v7-compatible requests)

The private Unix catalog socket defaults to `/usr/data/disc-spotify/catalog.sock`.
Each connection sends one newline-terminated JSON object, e.g.
`{"v":8,"command":"status"}`, then reads one newline-terminated reply. Requests
are at most 511 bytes before LF, replies at most 32767, with a 750 ms exchange
deadline and peer-UID checks. When all four ordinary handlers are busy, the
service admits one extra client so a complete UI request can still get through.
That client has 100 ms to send the request line, within the same 750 ms overall
deadline. The service closes further connections while all five handlers are busy.

Versions 7 and 8 are accepted. Unknown/duplicate fields and unsupported versions
are rejected. State-changing requests are fenced by current instance and catalog
generation where required; never reuse a stale UI selection.

Commands:

- `status`, `info`, `completion`, `queue_status` read public state/capabilities.
- `authorize`, `pairing`, `cancel_authorization`, `logout` manage enrollment.
- `search`, `saved_tracks`, `library_playlists`, `library_albums`, `library_open`,
  `library_next`, `library_previous`, `library_back` browse 20-row windows.
- `catalog_geometry`, `track_durations` read metadata for the current page;
  `library_probe` is diagnostic.
- `select`, `pause`, `resume`, `stop`, `next`, `previous` control playback.
  A refused selection preserves the current queue and resume intent.
- `seek` and `lyrics` use the current playback generation. Rapid seeks keep
  only the latest target. Stop and Sign out cancel queued and active seeks.
- `save`, `shuffle`, `repeat` bind the current playback generation, independently
  of browsing.
- `art_get`, `art_cancel` transfer bounded cover chunks.

When a playlist window contains only episodes or local files, the queue
continues from the next raw position. One transition can read up to four
windows (eight 20-item playlist pages) and repeat the playlist at most once.
The 30-second deadline includes any repeat or radio fallback. If the scan
budget runs out while there are still pages, the queue reports `queue_limit`.
An empty window alone never starts radio. Browsing still scans two pages
at a time, and changing the playlist revision interrupts the scan.

The playback worker and recovery snapshots share cached track metadata
until the cache changes. The private playlist or album cursor retains the
forward position without copying the displayed rows or back history.
Run the host-only `queue_metadata_snapshot_cost` benchmark with
`--ignored --nocapture` to time 10,000 clones of a synthetic 53-row
metadata cache. It excludes provider, player and device latency.

See [CONTRACT-v8](CONTRACT-v8.md) for every field, limit, error and integration
rule. INFO advertises `page:20`, `position:1`, `seek:1`, `lyrics:1` and conditional queue controls.
Position subtracts nominal helper/receiver buffering (328 ms); its acoustic
error is unqualified without receiver telemetry. Save uses Login5 collection
write and contains readback. A signed-in session with queue enabled advertises
Save until a provider refusal disables it for that session. Its presence in
INFO does not confirm a write.
The updated C client also accepts legacy natives; old strict client binaries
need rebuilding with the updated parser before using this service.

The authoritative field validation is in `service/src/enrollment.rs::Request`
and `service/src/artwork.rs::Request`. Replies use `v`, `ok`, `accepted`, `error`
and a command-specific state/result. No credentials are part of catalog IPC.

The helper socket defaults to `/usr/data/disc-spotify/audio.sock`. DSCP v2 frames
have a 12-byte header, `DSCP\x02` magic/version, operation, reserved zero bytes and
a bounded body length. START/DATA/FLUSH/STOP require correlated acknowledgments;
DATA is 44,100 Hz, signed 16-bit little-endian stereo, at most 4096 bytes/frame.
See `service/src/audio_transport.rs` for the exact wire format.

If the managed helper dies before reporting readiness, the next Play can
start a fresh helper once the supervisor has reaped the child and read EOF
on both pipes. For a path absent before launch, the supervisor checks once
for an orphan in the same private directory under the service lock. Startup
also checks both socket paths. An interrupted bind may leave mode 0700
before chmod sets 0600. A nonblocking datagram probe checks the actual path
in case a live stream socket was renamed after bind. The probe sends no data
and queues no stream connection. Live sockets, ambiguous kernel names, changed nodes
and invalid permissions block removal. Ready helper sockets still require 0600.

## Vault and scratch

The vault defaults to `/usr/data/disc-spotify/vault`. `key.bin` is a locally
generated 32-byte key; `credentials.vault` is an AES-256-GCM envelope: 8-byte
`DISCVLT\x01` magic, 12-byte random nonce, 4-byte big-endian plaintext length,
encrypted bounded JSON payload, and 16-byte authentication tag. The entire
24-byte header is authenticated. Writes use private files and durable publication.
The payload binds client ID, device ID, native username and reusable credentials.
Copying the whole volume includes the decryption key; this is not hardware-backed
storage. Never commit or publish either file.

Audio scratch defaults to `/run/disc-spotify/scratch`. `--scratch-dir` may
select another private, service-owned tmpfs directory; disk/NAND, ramfs and
pseudo filesystems are refused. There is no NAND fallback: low memory rejects
the track instead of wearing flash or consuming update space. Existing old
`/usr/data/disc-spotify/scratch` directories are unused and are not traversed.

The limits are 32 MiB per file, 48 MiB total live reservations and a 20 MiB
`MemAvailable` reserve. Device evidence from binary `080bc678`: a 7:14 track
played with about 8 MB in `/run` and 33.8 MB MemAvailable, implying roughly
42 MB idle available (MB here are approximate device observations, not MiB).
The 20 MiB reserve is an engineering margin for stock/UI/helper bursts and
kernel work, not a measured peak guarantee. This leaves roughly 21 MB for a
single spool, about 8–9 minutes at 320 kbps before container overhead.
Playback prefers Ogg Vorbis at 320 kbps when available. That uses roughly
twice the data and RAM of a 160 kbps file. A 20-minute track is about
48,000,000 bytes at 320 kbps, 24,000,000 at 160 or 14,400,000 at 96.
Preparation checks duration × bitrate plus 10% allowance immediately
before attempting each format, in descending order. Unknown or implausible
durations bypass that estimate. Preflight opens and admits the exact provider
file size before binding playback; ENOMEM/ENOSPC/EFBIG at creation tries the next
format, and the player consumes that same open spool. Preparation waits up to
one second in 100 ms steps for old reservations to drain after stopping.
If scratch pressure prevents preparation, `scratch_memory` surfaces as ordinary
`playback_failed`, preserves the queue row without skipping, and is retryable
during Wi-Fi resume. A [device check](../docs/research/audio-stability-quality.md)
verified the 320, 160 and 96 kbps choices, including a seek and short resumed
playback at 90% on a 25-minute track at 96 kbps.

Each admission checks tmpfs capacity and MemAvailable against the new file plus
only the unallocated remainder (`size - st_blocks*512`) of existing live spools.
Allocated pages are already absent from both available counts. The 48 MiB total
ceiling still counts full file sizes. Memory refusal returns ENOMEM; tmpfs
capacity refusal returns ENOSPC. Missing/malformed memory data fails closed.
There is no NAND fallback or native scratch disk reserve. Native sets its
`oom_score_adj` to 1000 at resident startup so OOM retirement closes its tmpfs
spools; its managed helper resets its inherited score to zero before exec.
This makes native the preferred victim, not an absolute OOM guarantee.
Recovery epochs reuse the process-wide scratch lock and policy. Native is not
restarted automatically after OOM; see [the recovery limit](../docs/UPDATING.md#native-oom-recovery-limit).

The current service sets `gapless: false` and does not issue `Player::preload`
commands. The same shared budget applies to concurrent loaders. Admission
cannot prevent unrelated processes consuming RAM after the check; no swap is
assumed.

The pinned directory, no-follow checks, O_EXCL creation, unlink-before-size
allocation and bounded reads/writes remain. An exclusive directory lock
prevents two services sharing it. Startup (after runtime ownership) removes
only service-owned regular `disc-audio-*` stale files through the pinned
directory, without following links or recursing; live spools are already
unlinked and reclaimed by the kernel on exit. Unexpected matching links or
nodes fail closed. `--check-service-config` does not clean files.

TLS uses the pinned Mozilla CA bundle via
`disc-trust`; there is no production root-file override.

This import and its tests establish source/build and host fixture evidence.
Hardware playback, recovery, Wi-Fi behavior and acoustic output are separate
acceptance work; no physical device is accessed by these commands.

The default RAM hierarchy can be created by native through pinned `mkdirat` /
`openat(O_NOFOLLOW)` parents, validating owner, permissions and tmpfs before
use. Config checking validates storage without taking the service's flock and
creates nothing. S99 removes only an empty legacy NAND scratch directory.

The launcher contract uses compatibility family `disc-spotify-v2-fiio257-mipsel`.
Both base updater and bundle builder changed together: a v1 base rejects v2
bundles and the v2 base rejects v1 bundles, preventing incompatible base/app
selection in either direction. `min_base=1` remains the first base within this
new compatibility family; it is already compared by the updater against 1.
Deploy the v2 base before installing v2 app bundles. Native's directory creation
also supports manual launch with a missing RAM hierarchy; it does not bypass
signed bundle compatibility checks.
