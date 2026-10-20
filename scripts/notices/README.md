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
`SHA256SUMS` is written only after both reports and their required supplemental
files succeed; it certifies generation completion, **not release clearance**.
It is removed before a rerun, including before preparation. Intermediate
reports from failed runs must not be packaged.

The graph uses default features, `mipsel-unknown-linux-musl` filtering, normal
and build dependencies, and excludes dependencies used only for development.
This is not an exact inventory of code linked into the custom MIPS binaries.
Rust `build-std`, compiler runtimes, musl, the SDK, standalone C sources, UI and
installer dependencies require their own notice/source coverage.

Before release packaging, review `generic_spdx_fallbacks_requiring_review`:
cargo-about can succeed with generic SPDX text that omits a crate's copyright
attribution. A supplemental original notice may resolve an individual case,
but successful generation does not clear that review. Resolve missing upstream
notices with pinned, reviewed cargo-about clarifications where necessary.
Keep the resulting notices with binary downloads and separately provide the
required corresponding source and build instructions. This tooling does not
change firmware or installer packaging, publish sources, or satisfy that
remaining distribution work.

Primary references: cargo-about 0.9.2
[configuration](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/docs/src/cli/generate/config.md),
[output data](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/docs/src/cli/generate/output.md),
[CLI source](https://github.com/EmbarkStudios/cargo-about/blob/0.9.2/src/cargo-about/generate.rs),
and [release artifacts](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.9.2).
Use the pinned executable's `generate --help` for flags: its older prose docs
still mention the removed `--include-local` flag; local crates are included
without that flag in this release.
