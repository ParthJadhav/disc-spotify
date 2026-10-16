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
scripts/test-native.sh              # full synthetic Linux suite, including all 27 queue tests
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

The firmware launcher must prepare three owned `0700` directories before use:
`/usr/data/disc-spotify`, its `vault` child and its `scratch` child. Paths must be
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

## IPC v7

The private Unix catalog socket defaults to `/usr/data/disc-spotify/catalog.sock`.
Each connection sends one newline-terminated JSON object, e.g.
`{"v":7,"command":"status"}`, then reads one newline-terminated reply. Requests
are at most 511 bytes before LF, replies at most 8191, with a 750 ms exchange
deadline and peer-UID checks. Unknown/duplicate fields and unsupported versions
are rejected. State-changing requests are fenced by current instance and catalog
generation where required; never reuse a stale UI selection.

Commands:

- `status`, `info`, `completion`, `queue_status` read public state/capabilities.
- `authorize`, `pairing`, `cancel_authorization`, `logout` manage enrollment.
- `search`, `saved_tracks`, `library_playlists`, `library_albums`, `library_open`,
  `library_next`, `library_previous`, `library_back` browse five-row pages.
- `catalog_geometry`, `track_durations` read metadata for the current page;
  `library_probe` is diagnostic.
- `select`, `pause`, `resume`, `stop`, `next`, `previous` control playback.
- `art_get`, `art_cancel` transfer bounded cover chunks.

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

Audio scratch is separate from the vault, with 32 MiB per-file / 64 MiB total
bounds and a 32 MiB free-space floor. TLS uses the pinned Mozilla CA bundle via
`disc-trust`; there is no production root-file override.

This import and its tests establish source/build and host fixture evidence.
Hardware playback, recovery, Wi-Fi behavior and acoustic output are separate
acceptance work; no physical device is accessed by these commands.
