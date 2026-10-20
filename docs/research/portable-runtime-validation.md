# Portable runtime validation — 20 October 2026

The pinned diskOS 1.2.1 and Disco 2.5.9 adapters and runtime packager are committed
in `cc3bcf5`, on draft PR #66. Packaging provenance re-review is clear; the six
focused packaging tests cover source omission/transformation as well as input
validation and bundle contents. The integration suite now passes all 14 tests, including launcher and theme-hook coverage.

## Real runtime bundle

A clean detached checkout at `ecb2bdb228f8577106ecbd083ba466df3ad549f0`
successfully built `build/spotidisc-disco-runtime-ecb2bdb.tar`. The temporary
checkout was removed after validation; the artifact remains in the ignored build
directory.

- Kind: unsigned firmware-build input, not an installable update.
- Host: `diskos-disco`, FiiO V2.57.
- Size: 66,396,160 bytes, including the corresponding-source archive.
- SHA-256: `78f745106862fb1bcc4ef5f97835ae7b548f4ae754498e7ee5b9cc509adb5119`.
- Native input: `build/native-seek65-flush/disc-resident-service`,
  SHA-256 `25c31d903a568bc03d6077093a7789c7ad893b047d3e41d37744ebb538d6745a`.
- Helper input: `build/helper/disc-audio`,
  SHA-256 `1022fe9e5f56d8e96a508653fe6096376606c98c410e21f1a860517c1a84b35f`.
- Dedicated decoder input: `build/integration-disco-reviewed-bin/disc-spotify-artdec`,
  SHA-256 `2064b6f45764fd18892fbdf704594bbe69a52b2cd2996389616e1100d2d65313`.

The real build passed MIPS ABI checks, source-commit/input checks and final
source-archive checks. A separate read of the output verified all eight manifest
entries' hashes, sizes and modes. No target executable was run.

The artifact contains no UI or updater. Only its `rootfs/` subtree belongs in a
host image; its source and manifest are distribution/build records, not files to
stage onto the DISC's small userdata partition.

## Initial shared-UI rebuilds (r3)

After the final UI repair (`6f266be`), both adapters were prepared again from
their pinned clean upstreams and cross-built successfully. Every resulting ELF
passed static MIPS32r2/O32 soft-float NaN2008 checks.

| Flavor | Build directory | `mq_ui` SHA-256 |
|---|---|---|
| diskOS 1.2.1 | `build/integration-diskos-ui-r3-bin` | `0efb0fecedf7ee6c4d1989a600dcd548165c87e67f8c5fc2c71506b0b265757f` |
| Disco 2.5.9 | `build/integration-disco-ui-r3-bin` | `b4050c230e3d5b47b1b66baab9e3eb135add319efd91b0d9a971f7807fc972f7` |

Both dedicated decoder hashes remain
`2064b6f45764fd18892fbdf704594bbe69a52b2cd2996389616e1100d2d65313`.
Each directory contains `build.json`, `build.log` and `SHA256SUMS`; source
receipts live in the corresponding `build/integration-<flavor>-ui-r3-source`.

The subsequent real-flavor host render found two defects in these r3
integrations: the diskOS launcher omitted the SpotiDisc tile, and Disco's
forced theme passes overwrote SpotiDisc styling. Compilation did not catch
either defect. See [flavor UI validation](flavor-ui-validation.md) for the
regressions, fixes and newer prepared trees; the r3 binaries above are
historical build evidence, not the current candidate.

## Current radial-layout rebuilds (r7)

Freshly prepared pinned trees include the launcher/theme/drawer fixes and the reviewed radial-layout changes.
Both cross-builds passed static MIPS32r2/O32 soft-float NaN2008 verification. These are the current candidates;
the r3 results above are historical.

| Build directory | `mq_ui` SHA-256 |
|---|---|
| `build/integration-diskos-ui-r7-bin` | `a62ef511607c092d0920411889b7256a81599790a7ac83931a225ea667c97994` |
| `build/integration-disco-ui-r7-bin` | `4dd7dbb66cc7561b1886c1c62630b726fdf68190b9e01fb0f2bf77edabee9cab` |
| `build/ui-radial-final-mips` (existing stock integration) | `69ad6263c35b524fa13a0062fc588351c6597b0fcbc50a3a9db6df0250dcf211` |

Both flavor decoder hashes remain `2064b6f45764fd18892fbdf704594bbe69a52b2cd2996389616e1100d2d65313`;
the stock decoder remains `9e6920e8bf6afdfc77e224ecbebd083f2796b0cd0b081506f700b3165a38d864`.
Prepared source receipts, build logs and output hashes are retained under the corresponding ignored build directories.
None of these r7 UI binaries has been deployed to hardware.

## Remaining checks

Real-flavor host rendering is now exercised by the dedicated regression runner;
its scripted native replies and forced admission do not qualify receiver or
hardware behavior. Music Assistant/Sendspin and AirPlay handoffs, host
image/update integration and physical-device playback remain unqualified.
The shared native/UI candidates were subsequently hot-tested on
the existing firmware, including seeks, transport controls, circular screens
and normal native rollback; see [the device log](../DEVICE-LOG.md).
Those checks did not deploy either new flavor's UI or this runtime bundle.
This bundle is not a public release.
