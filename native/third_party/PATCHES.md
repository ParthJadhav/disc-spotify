# Imported third-party changes

The reference is each published **librespot 0.8.0** source package from crates.io
(`https://static.crates.io/crates/librespot-<crate>/librespot-<crate>-0.8.0.crate`),
plus **symphonia-format-ogg 0.5.5**. `upstream-changes.json` lists changed/added
librespot files with upstream and imported SHA-256 values. These are retained
research modifications, not a fresh reimplementation. Those checksums describe
the imported baseline; subsequent native changes are documented below and in
`../CONTRACT-v8.md`.

## Librespot (MIT)

Only audio, core, metadata, oauth, playback and protocol are needed. The librespot
CLI, connect, discovery, examples and workspace tooling are omitted. Cargo paths
and workspace inheritance now resolve inside this repository. Normal builds
disable default audio backends and use native TLS, the owned DSCP sink and
vendored OpenSSL. Disabled desktop backends and their optional manifest
dependencies are omitted; the always-compiled upstream pipe/subprocess remain.

- **audio**: `body.rs`, `fetch/mod.rs`, `fetch/receive.rs` implement bounded body
  streaming/queues, cooperative load cancellation and timeouts. `scratch.rs`
  implements the private bounded spool, source/vault separation and startup
  cleanup (the final shipping-startup overlay). When several media servers
  are available, a valid range and one bounded nonempty data frame are
  required before choosing one. The normal receiver consumes that frame
  once. A single server retains the original reconnect at byte zero.
  `lib.rs` exports scratch management.
- **core authentication**: `authentication.rs` bounds pairing input and identifies
  reusable credentials. `cache.rs` adds clone-shared memory-only credentials,
  allowing the service's own vault to persist secrets. `diffie_hellman.rs`
  validates the remote key. `audio_key.rs` checks exact reply lengths, preserves
  refusal codes and provides synthetic packet checks without logging key bytes.
- **short retries** in `http_client.rs` and `login5.rs` randomize the start
  of the next attempt after a short HTTP 429 or a temporary Login5 error.
  The HTTP delay stays within 10 seconds and the host cooldown remains
  independent of the caller's random delay.
- **concurrent refresh**: `token.rs`, `session.rs`, `login5.rs` and `spclient.rs`
  share an in-flight refresh among callers in the same session. Client and
  Login5 tokens have separate caches. Expired tokens and failed requests
  start a fresh attempt on the next call. Shutdown interrupts waiters and
  cancelling the active caller lets a waiter take over. `http_client.rs`
  keeps typed status and throttling errors available to each caller.
- **core connections/TLS**: `config.rs`, `session.rs`, `http_client.rs`,
  `dealer/{mod,manager}.rs` propagate the process-owned TLS connector. The HTTP
  client/session also provide the nondefault `__offline-http-fixture` in-memory
  backend; synthetic sessions cannot authenticate through AP connect.
  `socket.rs` uses Hyper's async connector/all-address fallback with a bounded
  deadline. `connection/mod.rs` moves setup inside the timeout and retains fixed
  authentication diagnostic codes. `connection/handshake.rs` and
  `connection/mod.rs` retain the fork's host-platform identification changes;
  `login5.rs` adds a fixed numeric diagnostic. `dealer/mod.rs` and `mercury/mod.rs`
  also retain borrow-only formatting cleanups.
- **buffered HTTP replies** — `http_client.rs` limits buffered responses to
  1 MiB, with a 64 KiB budget for AP resolution, Login5 and client token
  replies in `apresolve.rs`, `login5.rs` and `spclient.rs`. Both declared and
  streamed lengths are checked. The service treats an oversized sign-in
  response as a retryable server error. Audio ranges use a separate stream.
- **core session limits** — `session.rs` queues at most 16 access point packets
  (up to 65,535 payload bytes each). A stalled full queue invalidates the session.
  Both transport halves retire on shutdown or loss of the last session owner.
  `component.rs`, `audio_key.rs` and `mercury/mod.rs` release abandoned requests.
  Mercury allows 16 outstanding requests and separately holds up to four partial
  events. Each reply or event is limited to 256 parts and 256 KiB of payload.
  The `session_limits` tests in `scripts/test-native.sh` use synthetic frames
  and simulated time.
- **core assets/catalog**: `spclient.rs` and `spclient/audio_files.rs` add bounded,
  validated modern AUDIO_FILES retrieval, playlist ranges and synthetic checks.
- **metadata**: `audio/{file,item}.rs` validate asset identity, format and
  restrictions before modern-file fallback; `playlist/list.rs` adds windowed
  playlist parsing and checks.
- **playback**: `player.rs` retains cancellable loads/joins, strict decoder
  completion evidence, diagnostics/failure containment, and the final
  native-playback-diagnostic overlay. `decoder/{mod,symphonia_decoder}.rs` retain
  the native-envelope overlays: strict Ogg structural proof bound to request
  identity and closed terminal failure codes. `audio_backend/mod.rs` adds
  natural-EOF `finish` and seek `flush` hooks (final native-eos-finish overlay).
  `convert.rs` adds scalar integer S16 conversion; `config.rs` retains the
  normalization-report hook. PCM is sent through the service sink.
  The mixer registry keeps the software mixer. The unused ALSA mixer source
  and registration were removed to match the dependencies in this fork.
  `Player::new` now returns an I/O result. The dedicated decoder and loader
  threads enter the active service runtime while it drives network I/O and
  timers. A refused thread start fails playback. A sole owner can take the
  decoder join handle at shutdown without creating another thread.
  During continuous playback, the player lends the decoder one reusable
  interleaving buffer. Volume adjustment and synchronous sink writes use its
  initialized slice. The borrow ends before the next packet. Standalone
  callers of `next_packet` still receive owned data. The native host suite
  compares both paths on synthetic tracks and checks gain at the sink.
  N-11 adds an exact prepared Ogg asset/key handoff to the same cancellable loader,
  preserving actual source identity for provider-declared relinks, and splits
  normal terminal diagnostics into `disc_playback_end_v1`. The service owns the
  bounded metadata/bitrate alternatives and queue skip policy; see v8.1.
- **protocol**: the exact cached `protocol-build.rs` enables collection2v2 and
  audio-files extension generation, using the existing pure-Rust protobuf code
  generator. No externally installed protoc is needed. Protocol v8 adds
  ContainsRequest/ContainsResponse to collection2v2.proto for a bounded
  single-current-track collection membership readback.
- **oauth**: only manifest paths/workspace inheritance change; source is upstream.

`core/build.rs` is upstream. Build scripts supply fixed `SOURCE_DATE_EPOCH` and
`VERGEN_*` values instead of its random build ID and checkout/date defaults.

## Symphonia Ogg (MPL-2.0)

`src/{strict,demuxer,lib,logical,page}.rs` implement bounded strict
Ogg reading, page/CRC/sequence/continuation/granule/EOS checks and structural
witness exports alongside the existing tolerant demuxer. Inside the same
immutable native streaming spool, the reader can continue forward or resume
from an indexed, previously verified page boundary. The changes to
`src/mappings/{mod,vorbis}.rs` let it retain and restore the preceding
Vorbis block size. The exact profile still replays every seek from BOS.
These modified MPL files and the license remain available in this source tree.

## disc-trust and public CA roots

`disc-trust` is the retained project-owned MIT crate, not upstream librespot. Only
its Cargo workspace declarations were relocated. It builds an explicit native-TLS
connector from the 121-root Mozilla/curl bundle dated 2026-09-25, disables built-in
roots and requires TLS 1.2+. `certs/cacert-2026-09-25.pem` is byte-identical to the
research input (188900 bytes, SHA-256
`a41b5d356aea97a529fe27e0f7316d2f9d946d75927476cf9cf1b90637d00505`).
Its header records Mozilla and curl provenance; Mozilla certificate data retains
its MPL-2.0 terms. CA updates are deliberate source changes, not runtime overrides.

The generated `tone.ogg` / `highpacket.ogg` decoder fixtures are retained at the
relative paths expected by service/vendor fixture code. They contain synthetic
test audio, no account captures. Registry crates are fetched by checksum and are
not vendored here. See the root third-party notices for runtime/dependency terms.
