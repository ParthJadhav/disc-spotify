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
audio. Other `--fixture-*` / `--qualification-*` entrypoints are retained research
interfaces; use the test script for offline verification.

Feature flags are enabled only by the exact value `1`:

- `DISC_SPOTIFY_ART`: artwork fetching/chunks and advertised artwork capability.
- `DISC_SPOTIFY_QUEUE`: queue status, next/previous and completion-driven advance.
- `DISC_PLAYBACK_DIAGNOSTIC`: fixed-field playback/helper diagnostic observations.
- `DISC_LIBRARY_PROBE`: opt-in diagnostic library probe command.

`offline-native-catalog-test` is a Cargo feature used only for synthetic in-memory
HTTP fixtures; shipping builds omit it. Normal service use requires Wi-Fi and a
Spotify Premium account. Build/test commands require neither an account nor a device.

## IPC v8 (v7-compatible requests)

The private Unix catalog socket defaults to `/usr/data/disc-spotify/catalog.sock`.
Each connection sends one newline-terminated JSON object, e.g.
`{"v":8,"command":"status"}`, then reads one newline-terminated reply. Requests
are at most 511 bytes before LF, replies at most 32767, with a 750 ms exchange
deadline and peer-UID checks. Versions 7 and 8 are accepted. Unknown/duplicate fields and unsupported versions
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
- `save`, `shuffle`, `repeat` bind the current playback generation, independently
  of browsing. Seek is not advertised.
- `art_get`, `art_cancel` transfer bounded cover chunks.

See [CONTRACT-v8](CONTRACT-v8.md) for every field, limit, error and integration
rule. INFO advertises `page:20`, `position:1`, and conditional queue controls.
Position subtracts nominal helper/receiver buffering (328 ms); its acoustic
error is unqualified without receiver telemetry. Save uses Login5 collection
write + contains readback, and is advertised only after a successful real
write/readback in the current instance. It is **untested live** in this change.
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
`MemAvailable` reserve. The reserve leaves roughly one third of the observed
56 MiB available during playback for stock/UI/helper bursts and kernel work;
it is an engineering margin, not a measured peak guarantee. A 20-minute
160 kbps track is about 24,000,000 bytes (22.9 MiB), leaving room for Ogg
overhead under the per-file limit and passing admission at 56 MiB available.
Each admission requires both tmpfs `statvfs` available bytes >= total live
reservations including the new file, and `/proc/meminfo` `MemAvailable` minus
that total >= 20 MiB. Missing/malformed memory data fails closed. No separate
32 MiB disk floor applies.

The current service sets `gapless: false` and does not issue `Player::preload`
commands. For any future preload caller, the same shared budget applies.
Because files are sparse until downloaded, admission conservatively charges
**all** existing reservations again, even pages already reflected in memory
and tmpfs usage. Preload/gapless may therefore be refused until the current
spool is released: two 24 MiB spools need at least 68 MiB `MemAvailable` and
48 MiB tmpfs free at admission, while two smaller spools can coexist. The
48 MiB total ceiling also applies when more RAM is free. Admission cannot
prevent unrelated processes consuming RAM after the check; no swap is assumed.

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
