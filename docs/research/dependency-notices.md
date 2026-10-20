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

Fifteen focused tests now pass, including missing/changed/added cached notices, mutation after initial verification,
wrong license election, report tampering and interrupted completion publication. The four original JSON/text reports
were reused byte-for-byte; cargo-about was not rerun for supplemental assembly.

The [fallback audit](dependency-notice-fallback-audit.md) maps all 21 native fallback cases to pinned original
license/copyright evidence. The original diagnostic remains at 21; a separate coverage record identifies the reviewed
supplements. This does not imply full release or legal clearance.

Independent review caught a reuse bug that could silently drop a missing cached license. The repaired code verifies
the exact original notice inventory and hashes before replacement, rechecks during assembly, and verifies the bytes
being copied. Targeted independent re-review reproduced rejection of the deleted-license case and found no further
material issue in this change.

Root verified all **548 output hashes** and recorded source-input hashes. Provenance includes **494 original
supplemental source records**. The completion `SHA256SUMS` digest is
`4c61301ae827964eb2978b8677f6297a4fa43150385b7af29366b1a488459679`.
The earlier 503-file manifest is superseded.

Output remains ignored under `build/dependency-notices/`. Reuse completed reports only through the verified
`--reuse-reports` path when generation inputs and the original notice inventory match. Do not repeat generation
merely because a new agent takes over.

## Remaining work

The 21 observed fallback cases now have reviewed supplements. The reported graph is not an exact inventory
of code in the linked binary. Rust build-std, compiler runtimes, the SDK,
standalone C sources, UI and installer dependencies remain outside this report.
Corresponding-source delivery and packager integration are still pending.

Fresh-cache online preparation has not been exercised. The existing-cache
generation result does not establish a clean-machine bootstrap.

## Branding input change (20 October 2026)

The owner subsequently selected Riffnook. The report template now uses that name. The 548-file bundle above
is retained as historical evidence for the previous template; its recorded template hash no longer matches
the current source. Reuse verification must reject that mismatch. Regenerate the reports for the release
candidate rather than relabeling the old evidence. No dependency or license content changed in the rename.
