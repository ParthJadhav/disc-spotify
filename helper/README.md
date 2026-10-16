# disc-audio

A standalone Cargo binary converting the native service's DSCP v2 PCM stream to
the stock AirPlay receiver at `127.0.0.1:5000`. The service owns the helper process,
starts it through a held executable FD and sends private DABR v1 configuration on
stdin (parent PID/UID, local epoch, socket path and receiver public key). The
helper reports bounded public lifecycle JSON on stdout. It takes no ordinary CLI
arguments; `--self-check` runs pure accounting/startup checks without network or
crypto. See [native architecture](../native/README.md) for service CLI and IPC v7.

## Build and test

```sh
scripts/build-helper.sh         # build/helper/disc-audio, build.log, SHA256SUMS
scripts/test-native.sh          # Linux fixtures, helper self-check and volume tests
```

`Cargo.lock` pins libc/OpenSSL/cc and their transitive dependencies. `build.rs`
compiles the six C units (`alac352`, `alac_tail`, `pcm_packetizer`, `rtp_audio`,
`rtsp_parser`, `transport_value`) directly. Neither frozen rlibs nor a prebuilt
archive is required. C sources match the frozen inputs used for the original
six-member archive. `src/mips_entry.rs` retains the MIPS layout/signature assertions;
only its architecture guard is relaxed for host self-check builds.

The Rust bridge/control files come from `functional-integration/receiver-volume`;
crypto/transport come from the exact frozen `bridge-mips-inputs-1` bundle.
Only include/module paths and the host-only wrapper cfg have changed. See
`IMPORT.json` and [build comparison](../native/REPRODUCIBILITY.md).

The sender activates the stock owner through existing POSIX `/player` mqueue
mode 10, performs RTSP setup, RSA-OAEP(SHA-1) wrapping of a fresh AES-128 key,
and packet-scoped AES-CBC encryption of ALAC-framed 44.1 kHz/16-bit/stereo PCM.
After RECORD it sends **`SET_PARAMETER volume: -24.000000`** and requires a
correlated acknowledgment before readiness/data admission. It retains bounded
startup and I/O deadlines, explicit flush/stop accounting, and cleanup ownership.
The stock receiver continues to own the actual DAC/output path.

The volume fixture is adapted from `receiver-volume/test_volume.py`: its four
Rust tests exercise the actual extracted request/budget methods, and a Python
check enforces RECORD → volume acknowledgment → ready/data ordering. Historical
builder AST and donor custody comparisons stay in the research archive; they
do not test this new Cargo build. The pure helper self-check covers additional
PCM accounting and startup budget cases. These do not establish live receiver
compatibility or audible output.

## Receiver public key provenance

`native/service/src/receiver-public.pem` is a **public** 2048-bit RSA key with
exponent 65537, exported as SubjectPublicKeyInfo (SPKI). The service embeds it and
sends it to the helper; the helper checks the SPKI fingerprint before use.

The research function `stages/stock-airplay-receiver-qemu-v1/receiver-audio-v5.py`
`public_receiver_pem()` derived it from the stock FiiO `mq_player` binary
(4,601,368 bytes, SHA-256
`a5a6740435758bb3f3d008a4306c93a463c6634318957bbf32086bd7b00fabbc`).
It parsed the key region at offset `0x42ced0` (1675 bytes) in private RAM,
retained only the public modulus/exponent and encoded a new SPKI object.
The stock binary and private region are neither needed nor included here.

- Public SPKI DER: 294 bytes, SHA-256
  `e14bc3d4793ca6f8be156fc07c4d41ef22faa082fb88308f3d8426daa5a39ede`.
- Public PEM: 451 bytes, SHA-256
  `27b5264d9ead993919bc62c241df7210fbfc507497256f9bbaaceb5741a36ea2`.

Do not replace this with an account key or arbitrary AirPlay key. New firmware
receiver keys require a separately reviewed public-key compatibility change.

The helper's bridge, control and C units retain **GPL-3.0-or-later** notices;
the crypto/transport support and dependencies retain their original licenses.
