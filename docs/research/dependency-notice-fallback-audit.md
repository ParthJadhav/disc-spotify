# Native dependency fallback notice audit

20 October 2026. This is a notice-evidence review of the 21 native fallback
cases reported by cargo-about 0.9.2. It does not approve a release or satisfy
corresponding-source delivery. Helper has no fallback cases.

## Evidence and repairs

All 13 registry fallback `.crate` archives were verified against
`native/Cargo.lock`. Inspected source files and existing supplemental notices
matched the cached archives. The other eight cases are local packages.

| Packages | Specific retained evidence |
|---|---|
| `disc-resident-service`, `disc-trust` | Root MIT license, copyright 2026 disc-spotify contributors |
| Six `librespot-{audio,core,metadata,oauth,playback,protocol}` 0.8.0 crates | Ancestor MIT license, copyright 2015 Paul Lietar |
| `chrono` 0.4.45 | Complete `LICENSE.txt`, including Kang Seonghoon attribution |
| `protobuf-parse` 3.7.2 | Complete `LICENSE.txt`, including both Stepan Koltsov MIT and Google BSD material |
| `ryu` 1.0.23 | Apache text plus Ulf Adams notice from `src/d2s.rs`; identical notice appears in eight source files |
| `sync_wrapper` 1.0.2 | Apache text plus Actyx AG notice from `src/lib.rs` |
| `governor` 0.10.4 | Pinned upstream root MIT license, copyright 2023 Andreas Fuchs; the published crate omits this file |
| `libm` 0.2.16 | Complete top-level license plus 11 distinct verbatim source-notice excerpts covering 53 copyright-bearing source files |
| Seven Symphonia 0.5.5 crates | Pinned upstream root MPL-2.0 license plus project copyright/source notices, including newer core and metadata notices |

The seven registry Symphonia crates are `symphonia`, `symphonia-bundle-flac`,
`symphonia-bundle-mp3`, `symphonia-codec-vorbis`, `symphonia-core`,
`symphonia-metadata`, and `symphonia-utils-xiph`.

The libm review includes the BSD binary-notice terms in `src/math/exp2.rs`
and `exp2f.rs`, Sun permission notices across the math sources, and Alexei
Sibidanov's copyright and Trevor Gross's port attribution in `cbrt.rs`.
Its top-level license alone did not retain all of this material. The mapping
lists the representative excerpt and all identical occurrences; an exact
fingerprint of the entire `src/` tree detects changes beyond those representatives.

The machine-readable evidence is
[`scripts/notices/fallback-notices.json`](../../scripts/notices/fallback-notices.json).
It pins each package/version, upstream commit where available, full source-file
hash, excerpt range and source-tree fingerprint. The generator copies original
bytes without attempting to parse SPDX expressions. Every observed fallback
must match this reviewed mapping; missing or changed evidence fails generation.

## Pinned upstream material

| Material | Upstream revision | SHA-256 |
|---|---|---|
| [Governor LICENSE](https://raw.githubusercontent.com/boinkor-net/governor/9f3a79dd47dd32acd589c562b8d4fefe99b93372/LICENSE) | `9f3a79dd47dd32acd589c562b8d4fefe99b93372` | `2248fdedb215c73b6431d4c0419c6476c0aa19621fa94041aa7c5a3ce952e5cc` |
| [Symphonia LICENSE](https://raw.githubusercontent.com/pdeljanov/Symphonia/6d533f26150953a882a6a111ebd13f0abf7129d5/LICENSE) | `6d533f26150953a882a6a111ebd13f0abf7129d5` | `c76f740d1521b9bed9ca7a04ad526c310493c62621b1341d623b431736533b30` |

These files are retained under `scripts/notices/upstream/`. The existing copied
Ogg license has equivalent MPL terms but differs in whitespace, final newline
and the HTTP/HTTPS spelling of the Exhibit A URL; it was not substituted for
the exact registry Symphonia revision.

## Verification and limits

Fifteen focused tests passed, covering missing mappings/notices, changed evidence,
new source files, report tampering, changed generation inputs, reuse of unchanged
reports, and interrupted completion writes. Reuse also rejects deleted, changed
or newly added cached notice files, including changes after initial verification.
The original supplemental source inventory and bytes must match the authenticated
prior bundle; re-enumeration cannot silently remove or replace an original notice.

The existing JSON/text reports were retained byte-for-byte. Supplemental-only
assembly verified the previous completed bundle before replacing supplements
and provenance. All **548** new manifest entries and all recorded source inputs
were verified. The new completion-manifest SHA-256 is
`4c61301ae827964eb2978b8677f6297a4fa43150385b7af29366b1a488459679`.
Provenance records source paths and hashes for all 494 original supplemental files.

`generic_spdx_fallbacks_requiring_review` remains at 21 native / zero helper;
it is the original tool diagnostic. `reviewed_fallback_notice_coverage` records
specific notice evidence for all 21 cases. This distinguishes the classifier's
fallback from the supplemental review without claiming that generic text became
an original upstream notice.

Still pending: distribution packaging, corresponding source and build
instructions, and the separate toolchain/runtime/C/UI/installer coverage.
The reports describe a Cargo graph, not an exact inventory of linked code.
Source excerpts and licenses are not a complete corresponding-source archive.
