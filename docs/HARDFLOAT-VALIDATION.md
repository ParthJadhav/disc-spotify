# Hard-float toolchain validation — 2026-10-17

Base: `4eed494` (`origin/main` when the `hardfloat` worktree was created).
No device access, account access, or credentials were used. Service/helper logic
and `ui/` are unchanged. Soft-float remains the default; hard-float is opt-in
with `DISC_FLOAT=hard`.

## Current acceptance status

**Incomplete: hard application binaries and the cross-ABI PCM comparison are
not yet verified.** The SDK source build/install completed and reported GCC
13.3.0. Both hard application builds then failed with `ENOSPC` while rebuilding
Rust core/dependencies, before producing deployment ELFs. Docker subsequently
reported containerd metadata and executable I/O errors. No hard binary size,
hash, ABI success, PCM difference, or hardware speedup is claimed.

The Mac initially had about 7.8 GiB free. The SDK temporarily occupied 3.7 GiB
of sources/objects plus 1.2 GiB installed. Completed task Cargo targets were
cleaned, and `make clean` removed this task's SDK sources/objects after install,
retaining `/stage/sdk`, its copied configuration, pinned clone, and source
archives in `disc-hardfloat-sdk`. The Docker VM did not return its freed blocks
to macOS; host free space fell below 200 MiB. Recovery needs host space and a
healthy Docker VM before the commands below can be completed.

The first SDK attempt hit the old 2 GiB Docker memory limit in GCC
`genautomata` (exit 137). Resuming the same pinned source/configuration with a
6 GiB limit completed successfully. SDK creation now defaults to 6 GiB via
`DISC_SDK_MEMORY`; ordinary Rust builds retain their 2 GiB default.

## Completed build results

All sizes below are stripped ELF file bytes, not loaded memory or bundle sizes.
Artifacts are local under `build/` and intentionally not committed.

- Soft native, original global `z` profile: **10,204,432 bytes**.
  `build/soft-baseline/disc-resident-service`
  SHA-256: `30755743b68fec913658cb3b331cf455064e9210b000bbec1d42c9cccbea844c`
- Soft native, new level-3 hot-crate overrides: **10,597,668 bytes**.
  `build/soft-native/disc-resident-service`
  SHA-256: `2209cda1b8ef76082e8ef2bd6e0db5645354ddb297404f853c91043fa421e4dd`
- Soft helper: **3,375,532 bytes**.
  `build/soft-helper/disc-audio`
  SHA-256: `06ed9f06be42c4bfd10ed413b75c9d00eb40c2bbde994650749f037ab742dd04`

The profile overrides cost **393,236 bytes (+3.85%)** on soft-float. No lewton
package is present. Level 3 is limited to `symphonia-codec-vorbis`,
`symphonia-core`, `symphonia-utils-xiph`, `librespot-playback`, and
`librespot-audio`; other native crates retain `z`, fat LTO, one codegen unit,
and stripping. C dependencies retain `-Os`.

This does not resolve [issue #32](https://github.com/ParthJadhav/disc-spotify/issues/32):
rollback copies, staging space, and the 32 MiB song-scratch reserve still need
an update-space solution. Hard-float's final size delta remains unmeasured.

## ELF checks

All three completed soft deployment ELFs pass. Their gate output (only `file`
differs) is:

```json
{"e_flags":"0x70001407","float":"soft","fp_abi":3,"isa":32,"revision":2,"setuid_setgid":false,"static":true}
```

The gate checks ELF32 little-endian MIPS, architecture 32r2, O32, NaN2008,
32-bit GPRs, the FP ABI and FPR width, absence of PT_INTERP/PT_DYNAMIC, and
matching program/section ABI records. Hard mode requires **fp_abi 6 and 64-bit
FPRs**. ELF e_flags alone do not distinguish these soft and hard FP ABIs.

Mutation checks passed against the soft native and helper ELFs: corrupted
NaN/architecture/O32 flags, dynamic/interpreter segments, mismatched kernel ABI
header, wrong FP ABI, truncated files, and setuid mode were rejected.

```sh
python3 scripts/test-mips-elf.py build/soft-native/disc-resident-service soft
python3 scripts/test-mips-elf.py build/soft-helper/disc-audio soft
```

`compare-rust-builds.py` successfully recorded the baseline/profile ELF delta
in `build/profile-comparison.json`; this script executes no binaries.

## QEMU and tests

QEMU: `qemu-mipsel` 7.2.22 (Debian 7.2 package), **`-cpu P5600`**.
The soft helper passed **2,495 self-checks** under this CPU model.

The production strict decoder harness passed both existing Vorbis fixtures on
soft-float, with finite f64le output and request-bound structural completion:

- `tone.ogg`: **2,646,016 interleaved samples**.
  Input SHA-256: `86210d11e1e7425386a34cd64b5abbd03adb0efe5cb2f6a7ce8bb4d94b22e05d`.
  PCM SHA-256: `4d9354c2035382baca688d70861e4629a071e81555d1cfebf1adcedfcf521365`.
- `highpacket.ogg`: **264,704 interleaved samples**.
  Input SHA-256: `f77e253f699927ff2c5e2b312149b745d5408f7717ec42d448b6066bc0aa6985`.
  PCM SHA-256: `6af5060f23192300ee5600a7d8c0fa50ff233ea4be26bbb44ed8ea49f72e8471`.

The comparator's self-comparison, excessive-error rejection, and nonfinite
rejection checks passed. **Soft-versus-hard maximum sample difference is still
unknown.** The acceptance threshold is 1e-6 normalized sample amplitude with
identical sample counts; the standalone harness calls the production decoder
without editing service source. QEMU performance is not device performance.

The full `scripts/test-native.sh` exited **0**:
236 service tests; scratch test groups (1 and 5 checks); 3 trust tests;
2,495 helper self-checks; Python volume source test; 4 compiled volume behavior
tests; **23 DACP tests**. Logs: `build/native-tests/tests.log`.

## Kernel and privilege considerations

The supplied stock-binary observations establish O32 FP64 NaN2008 userland;
they were not remeasured here. O32 FP64 needs FR=1. Linux's MIPS loader selects
that mode using PT_MIPS_ABIFLAGS even without an interpreter; see
[the Linux ELF loader](https://github.com/torvalds/linux/blob/v4.4/arch/mips/kernel/elf.c).
A fully static program does not share a floating-point calling convention with
its parent or the stock glibc process. Its linked musl/libgcc and C dependencies
must all match the target, which is why the SDK and flags change together.

No PR_SET_FP_MODE call or setuid installation is introduced or required.
Existing service/helper prctl calls only set PR_SET_PDEATHSIG; completed output
artifacts have no setuid/setgid bits, and the new gate rejects those bits.
[PR_SET_FP_MODE](https://man7.org/linux/man-pages/man2/pr_set_fp_mode.2const.html)
is for changing a process's FP requirements dynamically. No device kernel
configuration, launch, threaded playback, signal/unwind behavior, denormal
handling, audio quality, update install, or CPU reduction has been verified.
Keep soft-float as the fallback until hardware acceptance passes.

## Resume after host/Docker recovery

The installed hard SDK should already be in `disc-hardfloat-sdk`; do not run
the SDK creation command over it. First ensure the volume and compiler are
readable. Then:

```sh
DISC_FLOAT=hard scripts/build-native.sh build/hard-native
DISC_FLOAT=hard scripts/build-helper.sh build/hard-helper
DISC_FLOAT=hard scripts/check-float-pcm.sh build/hard-native
python3 scripts/test-mips-elf.py build/hard-native/disc-resident-service hard
python3 scripts/test-mips-elf.py build/hard-helper/disc-audio hard
python3 scripts/compare-float-pcm.py build/soft-native/tone.f64le build/hard-native/tone.f64le
python3 scripts/compare-float-pcm.py build/soft-native/highpacket.f64le build/hard-native/highpacket.f64le
python3 scripts/compare-rust-builds.py build/soft-native/disc-resident-service build/hard-native/disc-resident-service build/float-comparison.json
```

Also run the hard helper's `--self-check` under QEMU/P5600, record both ELF gate
outputs, SHA-256s, file sizes and PCM maximum differences here, and retain
soft-float as the default. Do not promote the incomplete build to device
qualification.
