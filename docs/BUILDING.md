# Building

## microSD app

Start with the [fresh machine setup](#fresh-machine-setup) for the soft and hard float SDKs.
Install librsvg for `rsvg-convert`, and enable Linux amd64 containers for the FiiO toolchain.
From a clean commit, run `scripts/build-sd-app.sh`. The output is `dist/riffnook-sd-preview.zip`.
The build verifies pinned SDK and compiler dependency downloads, then cross-compiles the
launcher, UI, artwork decoder and wired audio worker. It checks the Rust player service against
the same commit and builds it if needed. A stale notice report requires
`scripts/generate-dependency-notices.sh`. No stock image or firmware signing key is involved.

On Linux, run `python3 -B -m unittest discover -s sdapp/tests -v` for the launcher and
audio transport fixtures. The round-screen tests include the standalone UI.

If you have a local DISC runtime, run `scripts/test-sd-app.sh /path/to/sysroot` after building.
This mounts only its `lib/ld-linux-mipsn8.so.1` and `lib/libc.so.6` read-only alongside
the ZIP in a network-isolated Docker container. The SDK's Debian development loader uses a
different MIPS NaN mode and cannot load the vendor libraries. QEMU boots the packaged service
and audio worker twice, queries the catalog and checks socket cleanup. The test never signs
in. It cannot establish Wi-Fi association, physical output or the stock launcher handoff.

## Toolchain

Native and helper device binaries are static `mipsel` (MIPS32r2, O32,
NaN2008, musl 1.2.6, GCC 13.3). Hard-float is the default following ROOT
validation on the Ingenic X2000. `DISC_FLOAT=soft` selects the fallback; hard uses
with 64-bit FPU registers (`-mhard-float -mfp64`, GNU FP ABI 6), matching the
reported stock FP64 NaN2008 userland. Both modes link musl and libgcc statically;
neither uses the stock glibc loader.
The SDK lives in a mode-specific Docker volume mounted at `/stage` and is built once by
`scripts/build-mips-sdk.sh` (musl-cross-make `227df8b9`). The build image is `disc-devkit:phone-auth`
(Debian 12 + Rust 1.96.1 + rust-src). Override with `DOCKER_CONTEXT`, `DISC_BUILD_IMAGE`, `DISC_SDK_VOLUME` (Rust
components) and `DISC_SOFT_SDK_VOLUME` (UI, art decoder, updater). Every build script reads these from
`scripts/docker-common.sh`.

On macOS the Docker VM (colima) only sees paths under `$HOME`, so keep the checkout under your home directory.

## UI

    scripts/build-ui.sh [OUT]          # mq_ui + diskos-artdec, ~30 s

This assumes a populated **soft-float** SDK (`disc-softfloat-sdk`) and a local
builder image. The default native/helper SDK is hard-float and cannot build the
UI. On a new machine, first follow [Fresh-machine setup](#fresh-machine-setup)
below, including the separate soft-float SDK step. `DISC_FLOAT=hard` does not
change the UI's ABI; its build always uses the soft-float compiler.

The output is reproducible: the tree at the "build-7" commit rebuilds the installed UI `70d192c4` bit for bit.

Host tests (no device, no Docker; needs a C compiler and Python with Pillow for the artdec test):

    make -C ui/tests/spotify all OUT=$PWD/build/ui-tests -j8

`run` renders every Spotify scene at three font sizes to `$OUT/frames/*.ppm`, and checks each touch target and text
box against the round glass (≥8 px touch clearance, ≥6 px text clearance, ≥36 px targets).
`scripts/render-ui.py` converts the frames to PNG contact sheets.

### Catch unexpected changes between UI revisions

Two builds can agree on the same visual bug. Compare the candidate with
the last good revision as well. Build each revision into a fresh directory.
Run the first two commands before editing and the next two after editing,
using the same compiler and fonts.

    make -C ui/tests/spotify -j8 OUT="$PWD/build/before" "$PWD/build/before/geometry_test"
    (cd build/before && ./geometry_test > geometry.log)
    make -C ui/tests/spotify -j8 OUT="$PWD/build/after" "$PWD/build/after/geometry_test"
    (cd build/after && ./geometry_test > geometry.log)
    python3 -I -B scripts/check-ui-frames.py build/before build/after --expect-scenes V9-search-categories

Use each exact scene name without the font number or `.ppm`. The example
permits only the Search category screen to change. Each named scene must
change or be added, and must render at all three font sizes. A removed
frame, incomplete output or changed touch map always fails. Unexpected
pixel changes include the top left and bottom right corners of the
changed area in 360×360 coordinates. Omit `--expect-scenes` for an exact
comparison. The Linux and MIPS check always requires an exact match.

### Compare the round UI on Linux and MIPS

The DISC has a physically circular 360×360 display. Both runs check for targets at least 36 px wide and tall,
at least 8 px of touch clearance and at least 6 px of text clearance from the glass edge.
After the host suite above, exercise its file error handling and the frame comparison with

    DISC_UI_TESTS="$PWD/build/ui-tests" python3 -I -B -m unittest discover -s scripts/tests -p test_ui_frames.py

With the build image and the soft-float SDK volume described below, run

    scripts/test-ui-mips.sh

One offline container compiles the geometry test twice from the same source copy. It checks the static
MIPS32r2 soft-float executable's ABI before running it under QEMU. The two runs must write a complete
360×360 image for every reported scene. The names, pixels and three font-size touch maps must match.
The temporary outputs disappear when the container exits. These tests use scripted catalog replies and
headless LVGL input. Physical touch, display timing and audio still require the DISC.

### README pictures

The pictures in the README come from `ui/tests/spotify/showcase.c`: the same screen code and scripted service as the
host tests, with invented song names and covers drawn in code. Nothing comes from a device or an account. After a
visible UI change, redraw and commit them (needs Pillow):

    make -C ui/tests/spotify showcase OUT=$PWD/build/ui-tests
    python3 scripts/readme-shots.py        # writes docs/images/*.png, cropped to the circular glass

## Native player and audio helper

```sh
scripts/build-native.sh [OUT]    # default build/native/disc-resident-service
scripts/build-helper.sh [OUT]    # default build/helper/disc-audio
scripts/test-native.sh [OUT]     # default build/native-tests/tests.log
scripts/test-native-audio-mips.sh # MIPS audio tests under QEMU, no DISC required
scripts/test-native-audio-mips.sh --seek # Compare buffered seeks on a synthetic 12-minute track
scripts/test-native-audio-mips.sh --decoder # Check decoded samples and seek positions against full replay
scripts/test-native-audio-mips.sh --player # Queue, controls and recovery with the MIPS service tests
scripts/test-native-audio-mips.sh --recovery # Simulate Wi-Fi drops, reconnects and late controls
scripts/test-native-audio-mips.sh --receiver # Audio helper with synthetic loopback peers
```

The build commands first run `cargo fetch --locked` with network access, including
the pinned Rust standard-library dependencies, then compile with `--offline
--locked --release` in a container with networking disabled. No registry vendor
tree, frozen rlibs or prebuilt helper archive is needed. The helper's `build.rs`
compiles its six C units. Output binaries, logs, Cargo targets and SHA256SUMS live
under the selected output directory; nothing is installed on a device.

The audio test command uses the same SDK and compiler settings as the player.
It builds a separate test executable in `build/mips-audio-check` and runs the
suite offline under a 128 MiB limit. The scratch reuse case gets its own
emulator process because the MIPS program cannot start another copy of
itself on a different host architecture. The optional
[device pass](../tools/device/queue-status/README.md#interrupted-transfers)
uses the same executable for synthetic transfers on a real DISC.

Concurrent checks take turns building in a shared output directory. Each
run keeps its own copy of the executable from hashing through emulation
and any device check. Another build can start as soon as that copy exists.

The `--receiver` pass checks 18 helper cases, including delayed receiver
replies, packet timing, partial frames and backpressure. The helper must
use its own release profile with unwinding. Two more refusal checks run
in the native Linux suite and on an optional `--receiver --device` pass.
With QEMU 7.2.22 a refused nonblocking connection returned host error 111
via `SO_ERROR`, while blocking connect returned MIPS error 146. The
MIPS SDK defines `ECONNREFUSED` as 146. The production error check stays
unchanged.

The coordinating session can run the device pass with the same idle
and SSH prerequisites as the [transfer checks](../tools/device/queue-status/README.md#interrupted-transfers).
All 20 tests use synthetic sockets, with receiver activation replaced
by a test callback. They neither change the output mode nor play music.

The `--player` pass runs only in QEMU and rejects `--device`. It uses the
default service features to check Search, library filtering, page navigation,
collection, queue, v8 controls, lyrics, selection and PCM conversion. It also
checks unplayable tracks, interrupted commands, pacing, seeks and decoder
position after a reconnect. Each group must be present and every selected
test must pass by name. The audio key diagnostic gets a fresh QEMU process
so the runner can verify its failure categories without printing its output.
The synthetic HTTP service stays on the host. Queue and pager snapshot
timings and PCM packing benchmarks remain opt-in.

The `--recovery` pass runs only in QEMU. It checks every compiled
session recovery test by name, including Wi-Fi resume, boot readiness and
retry delays. The service handoff test gets a fresh process for its private
settings and synthetic state. It covers 32 scenarios, including Pause and
Stop during reconnect, a track ending offline and a delayed restore. The
runner also verifies the expected failure reports for metadata, audio key
and file requests. Allow several minutes for the real retry intervals.
The container has no external network access. This checks recovery logic
without changing the DISC or measuring its Wi-Fi hardware.

The PCM check compares 475,286 generated inputs with the reference conversion,
including both neighbors of every half step, and checks 4,096 dithered samples.
It sends 20,488 bytes of PCM through the helper sink to a synthetic peer and
checks every byte. Invalid packets must produce no audio data. The fixtures
run inside a network-isolated container. The test harness stays out of the
shipping build and off the DISC.

The `--decoder` pass checks the samples produced after forward and
reverse seeks against full replay. It also checks opening at 90% of long
160 and 320 kbps tracks and rejecting invalid trailing data. Every test
listed by the MIPS playback library must pass once. The test uses generated
tracks and a network-isolated QEMU process. It rejects `--device` and
does not test the output hardware. With dependencies already cached,
set `DISC_SKIP_FETCH=1` to skip the initial network fetch as well.

After those checks the same executable runs two timed transfers over
loopback. A generated 320 kbps file starts with 120 KiB sent and the first
response held open. The decoder seeks to 90% of a three-minute track or
restores at 90% of a one-minute track. The server paces the remaining
bytes at 4,096 or 512 KiB/s and delays each subsequent response by 120 or
180 ms, respectively. Each `stream_fixture` row gives the request count
for the whole file and microseconds from releasing the initial response
through four decoded packets. Packet times and samples must match full
replay. The stored bytes and end-of-stream evidence are checked after
timing. This excludes the initial connection, decryption and audio output.

The `--seek` pass runs the Ogg tests under QEMU, including split packets,
seek limits and replay equivalence. A separate process then compares full
replay and indexed reads on a 12-minute stream made from the 320 kbps fixture.
Each reader seeks first to 90%, then alternates between 80% and 90% three
times. Each row reports bytes read and microseconds spent inside the
reader's seek operation. The test compares the returned packet contents
and timing. The script checks all 14 measurements in order, including the
stream size and target. It excludes network, decryption, decoding and audio output.
Keep emulator and hardware measurements separate.

For a dedicated idle DISC with the authenticated SSH session described in
the device guide, use `scripts/test-native-audio-mips.sh --seek --device`.
The device pass runs after emulation and requires 55 MiB of available RAM
before and after upload. It generates the track in memory, one copy at a
time, and uses no account or music files.

### Fresh-machine setup

The historical default builder is pinned by image ID
`sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d`
(the local `disc-devkit:phone-auth` image, Linux/arm64). This image ID is local;
it is not a public registry download. For a fresh machine, build the public-source
alternative (host fixture CI uses this Dockerfile too):

```sh
# Use an existing Docker context. On Linux this is usually "default".
export DOCKER_CONTEXT=colima-disc-browser
docker --context "$DOCKER_CONTEXT" build -t disc-spotify-rust - < firmware/mips/Dockerfile.rust
export DISC_BUILD_IMAGE=disc-spotify-rust
# Run each SDK creation only if its volume is not populated; both take substantial disk/time.
DISC_FLOAT=hard scripts/build-mips-sdk.sh  # native/helper SDK
DISC_FLOAT=soft scripts/build-mips-sdk.sh  # separate UI/integration SDK
scripts/build-native.sh
scripts/build-helper.sh
scripts/build-ui.sh
scripts/test-native.sh
```

`DISC_SDK_VOLUME` selects only the Rust components' SDK (leave it unset to select the
mode-specific default); the always-soft-float UI and updater read `DISC_SOFT_SDK_VOLUME`, which is also the default
for soft-float Rust builds. (It replaces the former `DISC_UI_SDK_VOLUME` and `DISC_UPDATER_SDK_VOLUME`, which are still read, with a note, when it is unset.) If using custom volume names, supply the
matching name separately for SDK creation and each component build.
The integration builder uses explicit CLI options rather than these environment
variables; pass `--docker-context "$DOCKER_CONTEXT" --image "$DISC_BUILD_IMAGE"`
as shown in [INTEGRATING.md](INTEGRATING.md).

Generate native/helper dependency notices with
`scripts/generate-dependency-notices.sh`. It uses the same Docker settings,
fetches a checksum-pinned reporting tool, then generates reports offline from
the lockfiles. See [the notice tool guide](../scripts/notices/README.md) for
cached-only operation, the required supplemental files and coverage limits.
These reports are review inputs; release packaging and corresponding-source
coverage remain separate work.

On Linux use `DOCKER_CONTEXT=default`. Scripts accept `DISC_BUILD_IMAGE`,
`DISC_SDK_VOLUME` (default `disc-softfloat-sdk` or `disc-hardfloat-sdk-fresh-20261018` by mode), `DISC_CARGO_CACHE` (default
`disc-spotify-cargo`, Docker registry-cache volume), and `DISC_SKIP_FETCH=1`
(only after the cache is populated). Source and SDK mounts are read-only while
compiling. The SDK creation command refuses to overwrite an installed SDK;
choose a fresh volume to rebuild it. Its musl-cross-make commit and component
versions are pinned in `firmware/mips/mcm-{soft,hard}float-config.mak`.

Rust 1.96.1 rebuilds `std,panic_abort` for the committed JSON target with
`RUSTC_BOOTSTRAP=1 -Z json-target-spec -Z build-std=std,panic_abort`. The
`firmware/mips/use-gcc-unwind.py` step idempotently selects the real SDK
`libgcc_eh.a` instead of LLVM libunwind in rust-src. The helper retains unwind
panic semantics; the service uses abort. Link flags are `-C link-self-contained=no
-C target-feature=+crt-static -C link-arg=-lgcc`. Build IDs/dates are fixed, and
`/source` paths are remapped to `/disc-spotify`. Output is compared against the
historical binaries in [native/REPRODUCIBILITY.md](../native/REPRODUCIBILITY.md);
the public alternative image/SDK rebuild is not claimed byte-identical to that
historical local toolchain.

The host suite runs service unit tests with synthetic HTTP, scratch and trust
tests, the helper self-check and receiver-volume tests. A separate debug
build with `--features qualification` exercises the standalone entropy,
configuration, logout, paging and recovery commands. The script then builds
the default service and checks its command set and signed-out lifecycle.
Its container has networking disabled, zero capabilities and no-new-privileges,
as required by the retained fixture host guards.
`.github/workflows/native.yml` runs the same command on Linux; it has no firmware,
account or hardware prerequisites. See [native/README.md](../native/README.md) and
[helper/README.md](../helper/README.md) for architecture, CLI, IPC and provenance.

### Binary-size measurements

Keep the checkout and output under `$HOME` for Colima. For example:

```sh
DISC_SIZE_ANALYSIS=1 scripts/build-native.sh build/size-native
DISC_SIZE_ANALYSIS=1 scripts/build-helper.sh build/size-helper
```

Analysis mode keeps a `.unstripped` ELF beside the stripped deployment binary,
`symbol-sizes.txt`, `top-20-symbols.txt` (decimal address, size, type, demangled
name; largest last), `sections.txt` and `elf.txt`. The top-20 list excludes BSS;
`top-20-memory-symbols.txt` includes it. Only the stripped binary belongs in a signed bundle.
The symbol list attributes individual linked symbols, not whole-crate totals;
inlined code and anonymous constants cannot be fully assigned to crates this way.

`CARGO_PROFILE_RELEASE_OPT_LEVEL=s` (or `z`) and
`CARGO_PROFILE_RELEASE_LTO=thin` (or `fat`) pass through the Docker build for
controlled comparisons. C dependencies use `-Os`, including OpenSSL (whose
builder otherwise selects `-O2`); `DISC_C_OPT_LEVEL=2` restores the previous C
flags for comparison. The helper's six C units and vendored D-Bus also receive
this flag. Keep separate copies of each binary and build log
before reusing an output directory. Analyze ELF load segments separately from
file size: symbol stripping saves storage, not the loaded code/data footprint.

### Default hard-float toolchain and verification

```sh
# Existing SDK builder selects the matching pinned config and a separate volume.
scripts/build-mips-sdk.sh
scripts/build-native.sh build/hard-native
scripts/build-helper.sh build/hard-helper
DISC_FLOAT=soft scripts/build-native.sh build/soft-native
DISC_FLOAT=soft scripts/build-helper.sh build/soft-helper
scripts/test-native.sh
```

SDK creation uses a 6 GiB container limit because GCC's MIPS `genautomata`
exceeds the ordinary Rust build's 2 GiB limit. Set `DISC_SDK_MEMORY` to override
it; `DISC_DOCKER_MEMORY` controls ordinary build/test limits. Ensure the Docker
VM has sufficient available RAM. A failed partial SDK is never silently reused
by the SDK creation script.

Do not point a mode at the other mode's SDK volume. Both SDK creation and
compilation select the compiler triple, Rust JSON target, and C flags together.
The hard SDK config uses `--with-float=hard --with-abi=32 --with-fp-32=64
--with-nan=2008 --with-arch=mips32r2`. The Rust target uses
`+mips32r2,+fp64,+nan2008` without soft-float, with the same O32 data layout.
No MSA instructions are requested. The native release profile keeps `z` globally
and uses level 3 for `symphonia-codec-vorbis`, `symphonia-core`,
`symphonia-utils-xiph`, `librespot-playback`, and `librespot-audio`.

Every native/helper build runs `scripts/check-mips-elf.py` and writes
`abi-check.txt`. It requires ELF32 little-endian MIPS32r2 O32, EF_MIPS_NAN2008,
PT_MIPS_ABIFLAGS, 32-bit GPRs, and FP ABI 6 / 64-bit FPRs for hard mode
(or FP ABI 3 / no FPR requirement for soft). PT_INTERP and PT_DYNAMIC are
rejected, as are setuid/setgid output files. This check is independent of
readelf's presentation and runs after stripping. Use it manually with
`python3 scripts/check-mips-elf.py --float hard PATH`.

To check all five built binaries, run the following after the fresh-machine
builds above. The extra test image adds Pillow to generate synthetic JPEG and
PNG inputs. Building that image needs network access. The tests run offline.

```sh
scripts/build-updater.sh
docker --context "$DOCKER_CONTEXT" build -t disc-component-tests - <<'EOF'
FROM disc-spotify-rust
RUN apt-get update && apt-get install -y --no-install-recommends qemu-user python3-pil
EOF
DISC_BUILD_IMAGE=disc-component-tests scripts/test-mips-components.sh
```

The script exercises the ABI checker against mutated copies of each binary.
Under QEMU it validates a temporary service configuration, starts the
signed-out service three times, and checks exclusive socket ownership and
rejection of research commands. Four clients leave their request lines
unfinished while a fifth requests INFO. The reply must arrive before any of
the four connections expire. One launch ends with a forced exit during these
partial requests. The next launch must recover the stale socket and serve a
new instance. Four additional launches pair the UI catalog client with the
service to verify offline sign-out with four incomplete requests in flight,
a failed erase, a retry and clean restarts.
The host native suite runs this same sequence. Both use synthetic data in
temporary storage. The MIPS script also runs the audio helper self-check,
checks updater argument rejection and runs the shipping artwork decoder
against the pinned upstream decoder with resource limits
enabled. This does not start the UI, install updates, play audio or measure
performance on the DISC.

The last check runs the MIPS service and its MIPS audio helper together
in a separate one-CPU, 128 MiB container. It needs Docker support for
private IPC with a namespaced `fs.mqueue.msg_max` of 32 and Linux PID
file descriptors. A host launcher starts QEMU in place of the helper
so the parent and pipes stay intact. A private player queue and loopback
responder simulate receiver startup. A synthetic native client first
cancels START while waiting for receiver readiness and at each of the five
RTSP handshake steps. Each helper must exit within 350 ms, report
cancellation and remove its socket. A successful handshake checks START,
volume setup, STOP, teardown and return to idle without sending audio.
The driver holds 64 MiB across these checks and five service launches
with swap disabled. The test kills the
service while a receiver reply is pending and again after the helper reports
readiness. During activation the helper must exit within 350 ms of the
pending request check and 650 ms of launch, before the 750 ms request
timeout can mask a missed cancellation. Once ready, it must exit within
the first one-second S99 respawn delay. A fresh instance must reclaim
the catalog socket. The test also checks that the live receiver gets
no further mode switches,
catalog access after a helper crash, clean shutdown and scratch cleanup.
It sends no audio and does not run S99 itself.

Start the loopback listener before the MIPS helper. In QEMU user mode 7.2.22,
a refused nonblocking connection returned the host's error number from
`SO_ERROR` (111 instead of MIPS 146). This test leaves the request
unanswered to exercise startup cancellation. It does not establish
receiver retry behavior on a DISC.

The cold receiver case runs in `scripts/test-native.sh` with the Linux
helper. This also needs a private IPC namespace with `fs.mqueue.msg_max`
set to 32 inside the container. The driver binds the loopback port but
does not listen until the helper requests mode 10 on the private queue.
It checks the exact request, completes START and STOP, then verifies
that the helper sent no duplicate mode switch.

For a longer signed-out test, run `scripts/test-native-pressure.sh` after
building native. It needs a Docker daemon with cgroup v2 memory and swap
controls. The test runs the MIPS service under QEMU with a 128 MiB container
limit, no swap and 88 MiB occupied by the test driver. It checks 40 launches,
40,000 status requests, ten abrupt exits, and recovery using the same
temporary state directory. This is a process lifecycle test. The container
includes emulator overhead and excludes the UI, audio helper and playback.

To compare the cost of polling two MIPS release builds offline, point the
same script at two directories containing `disc-resident-service`. Run the
same binary on both sides first to estimate timing variation.

```sh
scripts/test-native-pressure.sh --compare build/before build/before
scripts/test-native-pressure.sh --compare build/before build/native
```

This mode runs signed out with the same CPU, memory and network limits,
without the extra 88 MiB reservation. It starts each build eight times,
reversing order every pair. Each launch warms up for 64 pairs of requests,
then alternates 3,000 detailed v8 STATUS and 3,000 v8 QUEUE_STATUS calls.
It times a fresh local socket through reading the reply and closing the
socket, including Python driver overhead. Within each launch every line must
match the first reply for its command. Between launches the decoded replies
must agree except for the catalog generation and service instance.

The single JSON result identifies the builds by SHA-256 prefix. Each
command reports the median of the eight run medians, median of the eight
95th percentiles, slowest run median and number of pairs the new build won.
The delta is after minus before, in microseconds. The three-minute limit
applies to the comparison inside the container. These numbers describe
the emulator and driver. Measure CPU and playback on the DISC separately.

For a credential-free decoder comparison, the build image needs `qemu-user`
(included in `Dockerfile.rust`; the retained historical image also has it):

```sh
DISC_FLOAT=soft scripts/check-float-pcm.sh build/float-pcm-soft
DISC_FLOAT=hard scripts/check-float-pcm.sh build/float-pcm-hard
python3 scripts/compare-float-pcm.py build/float-pcm-soft/tone.f64le build/float-pcm-hard/tone.f64le
python3 scripts/compare-float-pcm.py build/float-pcm-soft/highpacket.f64le build/float-pcm-hard/highpacket.f64le
python3 scripts/compare-rust-builds.py build/soft-native/disc-resident-service build/hard-native/disc-resident-service build/float-comparison.json
```

The harness is copied into a temporary workspace; it calls the production
strict Symphonia decoder, requires structural completion and finite samples,
and emits interleaved f64 little-endian PCM. QEMU uses `-cpu P5600` for
FP64/NaN2008. The comparator requires equal sample counts and maximum absolute
sample error <= 1e-6 by default. QEMU timing is not device CPU evidence.
`compare-rust-builds.py` only compares ELF bytes and sections; it executes nothing.

O32 FP64 requires FR=1. Linux selects the process FP mode from the executable's
PT_MIPS_ABIFLAGS even for a static binary (see
[Linux MIPS ELF mode selection](https://github.com/torvalds/linux/blob/v4.4/arch/mips/kernel/elf.c)).
ROOT has now verified playback on the actual DISC kernel: hard native 6.0% CPU
versus soft 26.6%, decode thread 4.8% versus 25%, and play/next/pause/resume OK.
On-device tone/highpacket PCM is bit-identical between modes; hard decode is 5.8x
faster. These are supplied ROOT observations, not a device run by this build task.
Hard is the default; `DISC_FLOAT=soft` remains an explicit fallback. Do not mix
FP32/FPXX shared objects into either static binary. Both hard executables fail
closed at startup unless PR_GET_FP_MODE reports FR=1 and FCSR has NAN2008 set.

The hard SDK defaults to the freshly rebuilt `disc-hardfloat-sdk-fresh-20261018`
volume; `DISC_SDK_VOLUME` overrides it. Soft retains `disc-softfloat-sdk`.
Each artifact directory includes `FLOAT`, `abi-check.txt`, `sdk-macros.txt` and
`sdk-sha256.txt` (libc.a, libgcc.a, crt1.o). The SDK defaults are checked for FP64
and NaN2008; linker float-ABI mismatch warnings fail the build. The ELF gate
requires ET_EXEC and PT_LOAD as well as the ABI fields above. Image and OTA
packaging repeat the pure Python gate; installer bundles carry the same code.
Packaging reads each native/helper binary's sibling `FLOAT` label and checks
that it matches the ELF. `DISC_FLOAT` selects compilation, not packaging.
Portable installers preserve these labels. An absent label retains the legacy
hard-float default and must still pass that ABI check; soft artifacts need their
`soft` label. Malformed or symlinked labels are rejected.
The UI and the updater remain explicitly soft-float, using `DISC_SOFT_SDK_VOLUME`
(default `disc-softfloat-sdk`) independently of `DISC_SDK_VOLUME`.
`build-softfloat-sdk.sh` is a compatibility wrapper selecting soft unless
DISC_FLOAT is explicitly set. Use separate output directories for soft builds.

## Development images: Debug SSH at every boot

While the project is in device testing, the owner asked for Debug SSH to come up on every boot with
the same password, so testing never waits for someone to re-enable Debug Mode on the player.

- Build with `DISC_DEV_SSH=1 scripts/build-all.sh <FiiO zip> <out>` (and set the same variable for
  `installer/package_release.py` / `disc_installer.py install` when flashing through the installer).
  This adds `firmware/init/S98disc_dev_ssh` and records `"development_ssh_at_boot": true` in the image
  manifest; the output folder gets a `DEVELOPMENT` marker. **Never publish such an image.** Release
  builds leave `DISC_DEV_SSH` unset and contain no hook.
- The password is not in the image or this repository. It lives in the developer's macOS Keychain
  (service `SNOWSKY DISC Debug SSH`). Its sha512-crypt hash is provisioned once on the player at
  `/usr/data/disc-spotify/dev-ssh.hash` (root, 0600; `/usr/data` survives rootfs flashes):
  `security find-generic-password -s 'SNOWSKY DISC Debug SSH' -a root@<ip> -w | tr -d '\n' | openssl passwd -6 -stdin | ssh root@<ip> 'umask 077; cat > /usr/data/disc-spotify/dev-ssh.hash'`
- At boot the hook calls the same fail-closed `/usr/project/diskos-debug.sh ssh-on <hash>` that the UI's
  Debug Mode toggle uses. No hash file, wrong owner/mode or a malformed hash: it does nothing.
- Toggling Debug Mode in the UI replaces the password with a random one until the next reboot.
- To stop: delete the hash file, or flash a release image.
