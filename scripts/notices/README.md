# Cargo dependency notices

Run from the repository root:

```sh
scripts/generate-dependency-notices.sh
# Once the pinned tool archive and crates are cached:
DISC_SKIP_FETCH=1 scripts/generate-dependency-notices.sh
python3 -m unittest discover -s scripts/tests -v
```

The default output is ignored `build/dependency-notices/`; an optional first
argument selects another output directory. Docker settings match
`scripts/rust-build-common.sh`. No host Cargo installation or global toolchain
is changed. Preparation downloads a SHA-256-pinned cargo-about 0.9.2 release
for the Docker architecture and performs locked Cargo fetches. The generation
container has no network access, uses locked dependencies, and does not build
runtime binaries. Tool licenses remain alongside the cached executable.

For each component, retain `licenses.json`, `THIRD_PARTY_NOTICES.txt`, both
generation logs, and **all of `supplemental/`**. The supplement includes
verbatim top-level package notices, ancestor project/librespot licenses,
OpenSSL's nested license, and vendored dbus `COPYING` and `AUTHORS`.
The latter retains both upstream alternatives; the generator makes no new
dbus license election. The native report must elect MPL-2.0 for priority-queue.

`provenance.json` records the tool checksum, builder reference, configuration
and manifest/lockfile hashes, package counts, and generic SPDX fallback cases.
`fallback-notices.json` maps the reviewed fallback packages to exact license
files and source-notice excerpts. Sources, versions, upstream commits, excerpt
ranges and SHA-256 values appear in `reviewed_fallback_notice_coverage`.
Two upstream licenses are retained under `upstream/`; their immutable URLs and
verified hashes are in the mapping. No network access is needed to assemble them.
Source-tree fingerprints also protect the reviewed nested-notice inventories.
Unknown fallbacks, changed sources, missing files and stale mappings fail closed.
`SHA256SUMS` is written only after both reports and their required supplemental
files succeed; it certifies generation completion, **not release clearance**.
It is removed before a rerun, including before preparation. Intermediate
reports from failed runs must not be packaged.

The graph uses default features, `mipsel-unknown-linux-musl` filtering, normal
and build dependencies, and excludes dependencies used only for development.
This is not an exact inventory of code linked into the custom MIPS binaries.
Rust `build-std`, compiler runtimes, musl, the SDK, standalone C sources, UI and
installer dependencies require their own notice/source coverage.

The original `generic_spdx_fallbacks_requiring_review` diagnostic is preserved:
cargo-about can succeed with generic SPDX text that omits copyright attribution.
The separate reviewed-coverage field records which specific evidence supplies
each fallback's notices. All 21 current native cases have mapped evidence;
helper has no fallback cases. This includes libm's nested BSD/Sun/MIT notices,
not merely its top-level license. See the
[fallback audit](../../docs/research/dependency-notice-fallback-audit.md).

For a supplemental-only repair, reuse existing validated reports instead of
rerunning cargo-about:

```sh
source scripts/rust-build-common.sh
docker_run --network none -v "$ROOT/build/dependency-notices:/out" "$IMAGE" \
  python3 /source/scripts/notices/finish.py --reuse-reports /source /out
```

This verifies the previous completion manifest and unchanged report-generation
inputs, invalidates completion, and reassembles supplemental files and provenance.
It also requires the original supplemental source inventory and bytes to match
the authenticated prior bundle: deleted, added or changed cached notice files
stop reuse. The same checks run before copying, and copied bytes are checked
again. `original_supplemental_sources` records each source path and SHA-256.
The package metadata used for assembly comes from the hashed cargo-about JSON.
Changes to the lockfiles, manifests, about configuration or report template
require a fresh full generation. Assembly inputs may change only with review.

Keep the resulting notices with binary downloads and separately provide the
required corresponding source and build instructions. [Release packaging](../../docs/RELEASING.md#notices-in-the-downloads) checks
the current input hashes and copies only completed output files to the host
archives. It excludes the generator binaries, cache and preparation logs.
The Cargo reports leave the remaining source and runtime inventory work open.

Primary references: cargo-about 0.9.2
[configuration](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/docs/src/cli/generate/config.md),
[output data](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/docs/src/cli/generate/output.md),
[CLI source](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/src/cargo-about/generate.rs),
and [release artifacts](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.9.2).
Use the pinned executable's `generate --help` for flags: its older prose docs
still mention the removed `--include-local` flag; local crates are included
without that flag in this release.
