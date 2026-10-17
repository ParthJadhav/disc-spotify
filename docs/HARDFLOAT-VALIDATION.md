# Hard-float toolchain validation — 2026-10-18

## Acceptance status

**Hard-float is now the default, following supplied ROOT device acceptance.**
ROOT measured hard native 6.0% CPU versus soft 26.6% during playback; decode
thread 4.8% versus 25%. Play/next/pause/resume passed. On-device soft/hard PCM
is bit-identical for tone.ogg and highpacket.ogg; tone also matches QEMU.
Hard decode was 5.8x faster. This task performs host/container verification only
and does not touch the device. Device observations above were supplied by ROOT.

The earlier validation below describes the recovered SDK and historical
artifacts. The default-build follow-up uses a fresh SDK volume and adds startup,
linker, SDK and packaging gates; current results are recorded at the end.

## SDK recovery and build fixes

The surviving `disc-hardfloat-sdk` volume contains the installed GCC **13.3.0**
SDK (about 1.2 GiB) and the pinned musl-cross-make clone/source archives (about
143 MiB after the previous cleanup). The compiler is readable and all builds
completed using it. No Docker volumes were deleted during this resumed run.

Pinned musl-cross-make: `227df8b99103f9c59f6570babf892978e293082f`;
binutils 2.44, musl 1.2.6. Configuration:
`firmware/mips/mcm-hardfloat-config.mak`. C flags include
`-mips32r2 -mabi=32 -mhard-float -mfp64 -mnan=2008 -Os`.
Rust uses `firmware/mips/mipsel-hardfloat-linux-musl.json` with
`+mips32r2,+fp64,+nan2008`, static CRT, and the matching SDK linker.

The resume exposed two build blockers, now fixed:

- `openssl-src` rejects an unfamiliar Cargo target name. The build copies the
  selected JSON to a temporary target directory under the canonical name
  `mipsel-unknown-linux-musl`, which OpenSSL maps to `linux-mips32`. The JSON
  contents and C flags still select hard FP64 or soft-float. Keep hard and soft
  output/target directories separate, as in the commands below.
- The helper's C layout witness previously required soft-float. Hard builds
  explicitly define `DISC_HARD_FLOAT_FP64`; that branch requires hard-float and
  64-bit FPU registers, retaining every existing layout/type assertion. The
  default branch still rejects hard-float. Positive FP64 and negative
  soft-float/FP32/default-hard compiler checks passed; log:
  `build/hard-helper/witness-check.log`.

Historical failure evidence: the first SDK attempt exceeded the old 2 GiB
limit in GCC `genautomata` (exit 137). A 6 GiB SDK build completed installation.
Subsequent application builds failed with ENOSPC, followed by Docker I/O errors,
before the VM restart. Those failed builds were not accepted. This run reused
the installed SDK and completed the application builds successfully. SDK
creation defaults to 6 GiB; ordinary Rust builds retain a 2 GiB limit/two jobs.

## Artifacts

All paths below are relative to the absolute worktree root
`/Users/parthjadhav/Development/disc-spotify-hardfloat`.
Sizes are stripped ELF file bytes, not loaded memory. Artifacts and build logs
are local under `build/`, intentionally excluded from Git. The machine-readable
manifest is `build/hardfloat-results.json`.

- `build/soft-native/disc-resident-service` — **10,597,668 bytes**.
  SHA-256: `2209cda1b8ef76082e8ef2bd6e0db5645354ddb297404f853c91043fa421e4dd`.
- `build/soft-helper/disc-audio` — **3,375,532 bytes**.
  SHA-256: `06ed9f06be42c4bfd10ed413b75c9d00eb40c2bbde994650749f037ab742dd04`.
- `build/soft-native/float-decode` — **921,456 bytes**.
  SHA-256: `4004e7b7be8420e8e1db234ca1202c4ac6c70ce93b64c075d4c9dc0a7c4ba2d4`.
- `build/hard-native/disc-resident-service` — **10,531,864 bytes**.
  SHA-256: `a5cbb274a9eb178a67fb310827865620c876a7a842e49d4e2f815437fcf739f6`.
- `build/hard-helper/disc-audio` — **3,375,444 bytes**.
  SHA-256: `0561b7b40584148b4d59ed8a15e042d3468a39f4ea9383d9b797bbc878131870`.
- `build/hard-native/float-decode` — **855,704 bytes**.
  SHA-256: `433f35f3e5ff48e7ff3f3b73f57a28111151cf6bcf9da0d06bdb3dac376f47af`.

Hard native saves **65,804 bytes (0.62%)** versus the same-profile soft native;
hard helper saves **88 bytes**. This does not establish loaded-memory savings
or solve [issue #32](https://github.com/ParthJadhav/disc-spotify/issues/32):
rollback/staging space and the 32 MiB song-scratch reserve remain separate.

The earlier global-`z` soft baseline (`build/soft-baseline/disc-resident-service`)
is historical, not the same-source comparison artifact: 10,204,432 bytes,
SHA-256 `30755743b68fec913658cb3b331cf455064e9210b000bbec1d42c9cccbea844c`.
The current level-3 hot-crate overrides cost 393,236 bytes (+3.85%) on soft-float.
Level 3 is limited to `symphonia-codec-vorbis`, `symphonia-core`,
`symphonia-utils-xiph`, `librespot-playback`, and `librespot-audio`; other native
crates retain `z`, fat LTO, one codegen unit, and stripping. C retains `-Os`.
No lewton package is present.

## ELF and QEMU results

`scripts/check-mips-elf.py` passed for all six ELFs above. All are ELF32 little
endian, MIPS32r2 O32 NaN2008, static, with **no PT_INTERP or PT_DYNAMIC** and no
setuid/setgid bits. All have e_flags `0x70001407`; the soft binaries have FP ABI
**3**, while hard binaries have FP ABI **6** and **64-bit FPRs**. The gate also
requires the kernel's PT_MIPS_ABIFLAGS to match the section ABI record.

ABI mutation checks passed for both hard deployment ELFs: corrupted
NaN/architecture/O32 flags, dynamic/interpreter segments, mismatched kernel ABI
header, wrong FP ABI, truncated files, and setuid mode were rejected. The prior
soft checks were repeated successfully on the rebuilt soft deployment ELFs.

QEMU: **qemu-mipsel 7.2.22**, Debian package
`1:7.2+dfsg-7+deb12u18+b3`, explicitly **`-cpu P5600`** for FP64/NaN2008.
Both helpers passed **2,495 self-checks** under this CPU model. No QEMU timing is
used as a device benchmark.

The qualification-only `float-decode` entry point calls the production strict
Symphonia decoder, binds a play request, checks structural completion and finite
samples, and writes interleaved f64le PCM. It is built in a temporary workspace;
the service source/protocol is not modified. Both ABI builds decoded:

- `tone.ogg`: **2,646,016 samples**, max absolute difference
  **0.0**, **bit-exact** (full byte comparison and identical SHA-256).
  Input SHA-256: `86210d11e1e7425386a34cd64b5abbd03adb0efe5cb2f6a7ce8bb4d94b22e05d`.
  Both PCM SHA-256: `4d9354c2035382baca688d70861e4629a071e81555d1cfebf1adcedfcf521365`.
- `highpacket.ogg`: **264,704 samples**, max absolute difference
  **0.0**, **bit-exact** (full byte comparison and identical SHA-256).
  Input SHA-256: `f77e253f699927ff2c5e2b312149b745d5408f7717ec42d448b6066bc0aa6985`.
  Both PCM SHA-256: `6af5060f23192300ee5600a7d8c0fa50ff233ea4be26bbb44ed8ea49f72e8471`.

The comparator tolerance is 1e-6 normalized sample amplitude with equal sample
counts; observed error is zero. This covers these two fixtures only. The earlier
comparator self-comparison, excessive-error rejection and nonfinite rejection
checks also passed. `build/float-comparison.json` records the native ELF size and
section comparison; it executes no binaries.

## Native tests

`scripts/test-native.sh` exited **0** on this run, with
`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0` and
`CARGO_BUILD_JOBS=2` supplied by the script. Debug-info linking previously
exceeded the VM memory limit; do not remove those settings.

Passed: **236 service tests**, scratch groups (1 and 5 checks), **3 trust
tests**, **2,495 helper self-checks**, the Python volume source test,
**4 compiled volume behavior tests**, and **23 DACP tests**.
Log: `build/native-tests/tests.log`.

## Reproduction on the host

Use the existing Docker context `colima-disc-browser` and installed SDK volumes.
Do not run SDK creation over an installed SDK. These commands fetch locked
sources before compiling offline; the PCM harness uses the same production
decoder/profile. No device command is included here.

```sh
repo=/Users/parthjadhav/Development/disc-spotify-hardfloat
DISC_FLOAT=hard "$repo/scripts/build-native.sh" "$repo/build/hard-native"
DISC_FLOAT=hard "$repo/scripts/build-helper.sh" "$repo/build/hard-helper"
DISC_FLOAT=soft "$repo/scripts/build-native.sh" "$repo/build/soft-native"
DISC_FLOAT=soft "$repo/scripts/build-helper.sh" "$repo/build/soft-helper"
DISC_FLOAT=hard "$repo/scripts/check-float-pcm.sh" "$repo/build/hard-native"
DISC_FLOAT=soft "$repo/scripts/check-float-pcm.sh" "$repo/build/soft-native"
for fixture in tone highpacket; do
  python3 "$repo/scripts/compare-float-pcm.py" \
    "$repo/build/soft-native/$fixture.f64le" "$repo/build/hard-native/$fixture.f64le"
  cmp "$repo/build/soft-native/$fixture.f64le" "$repo/build/hard-native/$fixture.f64le"
done
CARGO_BUILD_JOBS=2 "$repo/scripts/test-native.sh" "$repo/build/native-tests"
```

## Historical ROOT-only device measurement procedure (not executed by this task)

Keep the known-good soft pair available. ROOT controls device access and any
service switching; this document grants no new installation/flash authority.
No PR_SET_FP_MODE call or setuid installation is introduced. Supplied stock
observations establish hard O32 FP64 NaN2008 userland, but the device kernel's
handling of these static FP64 programs still needs a direct run.

First measure the isolated production decoder using the two `float-decode`
artifacts above. This measures decoder plus fixture input and f64 serialization;
it excludes network, service orchestration, PCM conversion and AirPlay. It is
not an end-to-end playback benchmark.

1. ROOT stages the two harnesses as `soft-float-decode` and `hard-float-decode`,
   and the exact `tone.ogg` / `highpacket.ogg` fixtures, in a private directory
   under the device's `$HOME/disc-hardfloat-validation`. Verify all transferred
   SHA-256s against this document before execution; chmod the harnesses 0500.
   Retain a known-good soft playback pair. Do not alter boot files or flash.
2. In an idle device shell, record kernel version, CPU model, governor/frequency,
   temperature if exposed, and `busybox time --help` (confirm the `time` applet
   supports `-p`). Keep power, governor, thermal state and background load equal.
   Run a soft and hard helper `--self-check` first and require all 2,495 checks.
3. Set `bench="$HOME/disc-hardfloat-validation"` (device shell). Warm each
   fixture/ABI once and verify both decodes print the expected sample count and
   `strict_complete=true`. Use `/dev/null` to avoid timing flash output:

   ```sh
   bench="$HOME/disc-hardfloat-validation"
   for fixture in tone highpacket; do
     "$bench/soft-float-decode" "$bench/$fixture.ogg" /dev/null
     "$bench/hard-float-decode" "$bench/$fixture.ogg" /dev/null
   done
   ```

4. Collect seven paired rounds in alternating order. BusyBox `time -p` reports
   user/system CPU seconds as well as elapsed time; keep each decode's exit
   status and output. Twenty decodes per observation reduce timer granularity.
   CPU work here includes process startup; use the same loop for both modes.

   ```sh
   for fixture in tone highpacket; do
     round=1
     while [ "$round" -le 7 ]; do
       if [ $((round % 2)) -eq 1 ]; then modes="soft hard"; else modes="hard soft"; fi
       for mode in $modes; do
         printf '%s round=%s mode=%s\n' "$fixture" "$round" "$mode"
         busybox time -p sh -ec '
           i=0
           while [ "$i" -lt 20 ]; do
             "$1" "$2" /dev/null
             i=$((i + 1))
           done
         ' sh "$bench/$mode-float-decode" "$bench/$fixture.ogg"
       done
       round=$((round + 1))
     done
   done
   ```

5. Compare medians of `(user + sys) / 20` seconds per decode, report each paired
   result/spread and `100 * (1 - hard_cpu / soft_cpu)` percent CPU reduction.
   Also report elapsed seconds separately. Any SIGILL/SIGFPE, crash, nonzero
   exit, incomplete decode, or nonfinite PCM blocks hard-float acceptance.
   Produce one real PCM file per fixture/mode on device and compare it on the
   host with `compare-float-pcm.py`; QEMU agreement alone is insufficient.
6. ROOT then validates the actual native/helper pair with the existing approved
   playback workflow, using one ABI pair at a time, the same track/quality,
   receiver, volume and network. Confirm the UI is bound to the selected helper
   path; `tools/device/run-native.sh` documents this existing requirement.
   Repeat soft/hard/soft runs. For each steady 60-second window, record native
   and helper PIDs/start times and `/proc/<pid>/stat` before/after; use the sum
   of fields 14 and 15 (utime + stime), the device's actual CLK_TCK, and elapsed
   time to report CPU separately for service and helper. Reject windows with
   PID replacement, loading, seeking or underruns. Do not infer CLK_TCK from
   host/QEMU. Also test pause/resume, seek, track transition, threaded playback,
   signal/unwind paths and audio output; preserve diagnostic logs privately.

O32 FP64 requires FR=1; Linux's static ELF loader uses PT_MIPS_ABIFLAGS to select
FP mode even without an interpreter. The gate verifies that header, but does
not prove the target kernel's behavior. Reference:
[Linux MIPS ELF loader](https://github.com/torvalds/linux/blob/v4.4/arch/mips/kernel/elf.c).
The linked musl/libgcc and C dependencies must match the selected ABI; a static
program does not share a float calling convention with its parent glibc process.
[PR_SET_FP_MODE](https://man7.org/linux/man-pages/man2/pr_set_fp_mode.2const.html)
is for dynamically changing a process's FP requirements, not used here.

**Historical unverified list (superseded in part by ROOT acceptance above):**
device launch/kernel FP mode, physical FP64/NaN behavior,
denormals, threaded playback, signal/unwind behavior, audio quality, sustained
CPU/thermal reduction, loaded memory, and update/install behavior. Retain soft as an explicit fallback. The supplied ROOT acceptance above supersedes
the earlier device-launch/PCM/playback/CPU unknowns; other untested cases remain open.

## Default-build review fixes and fresh SDK verification

Implementation commit: `a9602da188819f7a13f512137cd04a4ad9b2461b`, after merging
`origin/main` at `a2253bfc67336345ad80fdb1bd608d1c1dac4be3` (merge `c4e2b78`).
This follow-up changes the default to hard, adds fail-closed FR/NAN2008 startup
checks, ET_EXEC/PT_LOAD and packaging gates, rejects linker FP-ABI mismatch
warnings, and separates the soft updater SDK. Helper ABI witness selection
uses the actual Cargo `fp64` target feature. `FLOAT`, ABI reports and SDK hashes
accompany the native/helper binaries. No task edits were made to `ui/`.

The SDK was rebuilt from source into the previously nonexistent volume
`disc-hardfloat-sdk-fresh-20261018`, now the hard default. No Docker volumes
were deleted. The initial invocation completed installation but could not see
the newly added verification script in its existing source mount. A fresh
container ran that final verification successfully; no interrupted SDK from a
previous run was adopted. GCC 13.3.0 defaults report `__mips_fpr 64` and
`__mips_nan2008 1`. Fresh and recovered SDK library hashes are identical:

```
libc.a   fa80ac5b7a507cecb27f7d5ae7c0671788e9b3cd554b64babef4ff81213079f4
libgcc.a 10a995c4a3f1474d60dcfc8d939098cdea71047ae63d8e7a730454847f1b68ea
crt1.o   b6024dbbfdf24f05e802df4bfeb5629859b86deaa73a534afe5800f14dbe07c8
```

Default native/helper builds used fresh target directories and the fresh SDK.
Both binaries are byte-identical to same-source builds using the recovered SDK.
The same-source soft builds also passed their ABI gates. Sizes and SHA-256s:

- `build/native/disc-resident-service`: 10,531,872 bytes;
  SHA-256 `86f6cac6ce35b1382f12e3c0446197418f7ecfbc481a3bd4534dbc22d4379647`.
- `build/helper/disc-audio`: 3,375,452 bytes;
  SHA-256 `f3191464a8fa3f300e37fd8050c81087a8ae0affec41bde1106b424d758391a5`.
- `build/soft-current-native/disc-resident-service`: 10,597,668 bytes;
  SHA-256 `32b26805b2f3d1bc76edc39211ea6322ba593288f5af34d4504299bb0a998e1c`.
- `build/soft-current-helper/disc-audio`: 3,375,532 bytes;
  SHA-256 `06ed9f06be42c4bfd10ed413b75c9d00eb40c2bbde994650749f037ab742dd04`.
- `build/updater/disc-update`: 83,140 bytes;
  SHA-256 `a3646bb406fbde2a16397f0a0ea95a017ea97ceb7601829729e2ffd399a45436`.

Hard native saves 65,796 bytes versus soft (10,531,872 vs 10,597,668).
Hard helper saves 80 bytes (3,375,452 vs 3,375,532).

Validation completed:

- `scripts/test-native.sh`: 237 service tests, scratch/trust checks, helper
  2,495-check self-check, receiver-volume tests and 23 DACP tests passed.
- Firmware tests: 18 passed. Installer tests: 10 passed, including retained
  validator code in release staging and wrong-float rejection at packaging.
- ELF mutation tests passed on current hard/soft native/helper outputs,
  including ET_DYN, missing PT_LOAD, wrong ABI, truncation and setuid rejection.
- QEMU `-cpu P5600`: hard and soft native PCM conversion fixtures passed
  475,286 comparisons, 4,096 dither comparisons, zero mismatches, and all sink
  checks. Hard and soft helper self-checks passed all 2,495 checks. The exact
  fresh default artifacts passed again. PR_GET_FP_MODE returned FR=1 and the
  FCSR probe returned `0x000c0000`; the hard startup checks were exercised.
- No linker FP-ABI mismatch warnings occurred. The soft updater builds and
  passes its own ABI gate independently of the hard SDK.
- From the clean implementation commit, the exact requested `build-all.sh`
  command rebuilt every component and completed the image's full extraction,
  content/mode/manifest and NAND size checks. Both native/helper manifest
  entries record `"float": "hard"`; output `FLOAT` is `hard`, and
  `SOURCE_COMMIT` records the implementation commit and `float=hard`.

Image remains only at `build/fw-hard/disc-spotify.bin`: 100,663,296 bytes.
Squashfs uses 89,760,006 bytes, padded to 89,763,840;
headroom is **10,899,456 bytes** (10.39 MiB), positive.
Image SHA-256: `399ff7a4a38a0dd9cede38509841f5bdd5dea9cdc5ab10e4cb9080f0fc20ccb4`.
Manifest SHA-256: `bad8aefc196a34e969343a901df0cc4c3180eb6b1813de2a7541b36cfe2010a0`.
Logs and machine-readable results are in `build/hardfloat-default-results.json`,
`build/fw-hard-run.log`, `build/sdk-fresh/`, `build/fp-mode-check/`, and the
individual artifact directories. This documentation-only follow-up does not
change the implementation commit recorded in the image.

No device access, flashing, credential additions to the repository, image
sharing or image copies were performed. The new startup guard and newly built
image have not been run on the physical DISC. ROOT's supplied device evidence
covers the earlier hard binaries, not a physical test of these new guards.
Denormals, signal/unwind stress, sustained thermal/memory behavior and actual
update/install remain outside this host-only verification.
