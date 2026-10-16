# Native/helper build comparison — 2026-10-16

Both MIPS outputs were built from this repository, without the research tree,
offline after a locked crates.io/std fetch. Builder: historical image
`16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d`,
Rust 1.96.1 (`31fca3adb`, LLVM 22.1.2), SDK GCC 13.3.0. The GCC executable's
SHA-256 is `76c5b5e38820437cc88aef48b3dd6d981488f443e44f44e7c40727fbef1cb224`.
The existing SDK volume was used; the new SDK creation recipe has not been run
from scratch in this import. No physical device was contacted.

## Measured outputs

| Binary | Reference bytes / SHA-256 | Rebuilt bytes / SHA-256 |
|---|---|---|
| disc-resident-service | 11,815,832 / `6102d875fd648c017ad0d567d48ec94d6ce42ba0487b0efc5b3c55f48db51e72` | 11,815,836 / `eeb0f5bdead7feffc73a021c91580b96deb3a80b95514aa63cd2b7ad4f854fd6` |
| disc-audio | 4,026,340 / `1803d1aac6f99d73336e1bad07d66f9f875c85cb74cdc855007f9f845b349e3f` | 3,865,180 / `648217afe6e2e401ddbc8bccadabbeddb5f138d88f60cc4542bec142c557bb4c` |

**Neither matches the deployed binary bit for bit.** Both new hashes repeated
after forced affected-package rebuilds with cached dependencies. This is not a
claim of two independent cold toolchain/SDK builds. `reproducibility/repeat-builds.json`
records that scope.

Service source bytes are unchanged: all 48 files match the materialized cache
(`IMPORT.json`), and the vendor overlays/protocol build script are retained.
Manifests/workspace paths change, disabled desktop backends are omitted, and
registry source comes from crates.io rather than the old directory vendor tree.
Helper runtime Rust changes are limited to module/include paths and a wrapper
cfg permitting Linux host builds; the actual control/crypto/transport code and
six C units are retained. Every rebuilt C unit has a **byte-identical `.text`**
section to its original archive member (`reproducibility/helper-c-units.json`).

## Exact differences and known input changes

`reproducibility/native.json` and `helper.json` contain the file hashes and
size/hash of every changed ELF section. Their adjacent `*.strings.diff` files
contain complete sorted, unique printable-string diffs (minimum length 12).
Those include symbols and incidental printable instruction bytes, not just text
messages. Recreate either comparison without executing an artifact:

```sh
python3 scripts/compare-rust-builds.py REFERENCE_BINARY REBUILT_BINARY OUT.json
```

- Native: `.text` is 9,271,888 → 9,272,528 bytes; `.rodata` is
  1,541,244 → 1,545,340; `.eh_frame` grows 52 bytes, `.eh_frame_hdr` 8 and `.got`
  4. `.data` and `.data.rel.ro` retain their sizes but change contents. ELF
  alignment/placement absorbs most size changes, leaving a four-byte file delta.
- Helper: `.text` remains 2,538,044 bytes and `.rodata` 390,052, but both hashes
  differ. Eight debug sections totaling 158,944 bytes are absent from the fresh
  Cargo build; symbol/string tables, section-name table and table overhead also
  shrink. The old leaf linked frozen std/OpenSSL rlibs; this crate rebuilds them
  from source. This explains the kind of difference, not an instruction-by-
  instruction equivalence proof.
- Paths in native strings change from `/source/stages/.../vendor/registry/...`
  to `/root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/...`; owned sources
  use `/disc-spotify/...` after remapping. Generated protobuf/OpenSSL OUT_DIR
  hashes change. Helper paths change from `/component/...` and `/bundle/...` to
  repository module paths; its Rust crate name changes from
  `disc_stock_airplay_resident_bridge` to `disc_audio`.
- The upstream librespot build script previously selected a random build ID and
  build/git metadata. The new scripts fix `SOURCE_DATE_EPOCH=1792108800`,
  `VERGEN_BUILD_DATE=2026-10-16`, `VERGEN_GIT_COMMIT_DATE=2026-10-16` and
  `VERGEN_GIT_SHA=disc-source-import`. This removes those volatile inputs.

Byte identity would require reconstructing historical Cargo crate identities,
absolute vendor paths, generated OUT_DIR identities and frozen dependency build
profiles/metadata. The clean source layout and repeatable new outputs are retained
instead. Changed `.text` hashes remain explicitly recorded; paths alone are not
asserted to explain every differing instruction byte.

## Acceptance boundary

`scripts/test-native.sh` passed in both the historical Linux/arm64 builder and
the public-source Dockerfile image (`20c937a567a9`):

- **139 service tests**, including the original **27 queue fixtures** and the
  catalog/art/library/containment/socket-owner tests.
- **3 trust tests**, no failures (plus an empty doc-test target).
- Helper self-check: **2489 checks**, with crypto/network/capture disabled.
- Receiver-volume: **4 Rust behavioral tests + 1 Python ordering check**.

The test runner drops all capabilities, sets no-new-privileges and disables
networking to satisfy the retained host guards. It builds the helper in the host
debug profile for its pure checks; MIPS shipping builds use release profiles.

The source/build comparisons and synthetic Linux tests cover the imported model,
parsers, catalog, queue, artwork, library, containment, trust and helper accounting/
volume logic. They do not establish hardware playback, acoustic output, Wi-Fi
recovery or live Spotify behavior for these new binaries. Deploy/reboot/listening
acceptance remains separate. The public Rust image is a portable build option;
its MIPS output and a freshly created SDK are not asserted identical to this
historical local toolchain.
