# Native/helper dependency notice generation

20 October 2026. This is a host-only reporting step toward the free/open-source
release. It does not change the application, install anything on the DISC or
clear the release inventory.

## Implemented

[The generator](../../scripts/notices/README.md) runs SHA-256-pinned cargo-about
0.9.2 in the existing build container. Cargo dependencies are locked; generation
is offline. Reports select the Linux/MIPS/musl default-feature normal/build
dependency graph, excluding development-only dependencies.

Reports retain original top-level copyright/license/notice files, the project
and librespot ancestor licenses, OpenSSL's nested license, and libdbus's
COPYING/AUTHORS. They validate the MPL-2.0 choice for priority-queue. The
completion manifest covers both reports and their supplemental material.

## Observed result

`DISC_SKIP_FETCH=1 scripts/generate-dependency-notices.sh` generated reports
using the existing registry cache and checksum-verified reporting tool:

- Native: 256 reported packages.
- Helper: 29 reported packages.
- Native: 21 package cases use generic SPDX fallback text; helper: zero.
- All four cargo-about generation diagnostic logs were empty.

Five focused tests passed, including missing notices, wrong license election,
failed preparation and interrupted completion-manifest writes. Root review
verified all 503 output hashes and all recorded source-input hashes. The final
`SHA256SUMS` digest is
`b578395905cfe3515a242736d01ab9c8e50205bae28a5717950f96c4137e84c6`.

Output is ignored under `build/dependency-notices/`; `provenance.json` records
input hashes and the unresolved fallback cases. Reuse it when source manifests,
lockfiles and reporting inputs match; do not repeat generation solely because
a new agent takes over.

## Remaining work

Review the 21 fallback cases against retained original notices; a generic
license text may omit attribution. The reported graph is not an exact inventory
of code in the linked binary. Rust build-std, compiler runtimes, the SDK,
standalone C sources, UI and installer dependencies remain outside this report.
Corresponding-source delivery and packager integration are still pending.

Fresh-cache online preparation has not been exercised. The existing-cache
generation result does not establish a clean-machine bootstrap.
