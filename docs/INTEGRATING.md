# Integrating Riffnook into firmware

Riffnook can be built into another **FiiO DISC V2.57** firmware without copying
this repository's firmware tree. There are two build inputs: a shared runtime
rootfs overlay and a UI compiled for the host. This is a source integration,
not an arbitrary stock-firmware binary drop-in. The native service still needs
the V2.57 stock player, AirPlay receiver, and Linux/musl MIPS platform.

The implemented adapters cover diskOS 1.2.1 and diskOS Disco! 2.5.9. Both use
one unchanged copy of the Riffnook module from `ui/`, including working-tree
changes. They do not replace the host UI with our older diskOS 1.2.0 UI.
See [flavor pins and support status](DISKOS-FLAVORS.md).

## Prepare and build the UI

First complete [fresh-machine setup](BUILDING.md#fresh-machine-setup), which
sets `DOCKER_CONTEXT` and `DISC_BUILD_IMAGE` and provisions the UI's soft-float
SDK. A hard-float native SDK cannot substitute for it.

Use a clean upstream checkout at the exact commit in
`integrations/flavors/<flavor>/flavor.json`. The preparation command does no
network access and never edits that checkout. For example:

```sh
git clone https://github.com/zmd22/diskos-disco.git ../diskos-disco-source
git -C ../diskos-disco-source checkout --detach 1b4665f01f6b7c12a083b3e8a55b7bfcc514b55b
python3 scripts/prepare-integration.py --flavor disco \
  --source ../diskos-disco-source --out build/disco-source
python3 scripts/build-integration.py --prepared build/disco-source \
  --output build/disco-binaries \
  --docker-context "$DOCKER_CONTEXT" --image "$DISC_BUILD_IMAGE"
```

For diskOS, use `--flavor diskos`, repository `b0hemia/diskos`, and commit
`4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9` (v1.2.1). Output directories must be
new; an existing tree is never overwritten. The build uses the same
`disc-softfloat-sdk` Docker volume as `scripts/build-ui.sh`.
`--docker-context`, `--image`, and `--sdk-volume` select that local tooling.
This command does **not** read the build-image/context environment variables
implicitly: keep the explicit options above when using the public-source
`disc-spotify-rust` image. Its historical default image, `disc-devkit:phone-auth`,
is a local development image, not a public download.
Containers have no network access and build in scratch space.

Preparation checks the full upstream commit and Git UI tree, clean UI checkout,
SHA-256 of every patched input, the patch itself, and every patched output.
There is no fuzzy patch fallback. It produces:

- `ui/`: a separate host UI source tree with exact hooks and the shared module;
- `integration.json`: upstream pin, flavor, compatibility ID, runtime contract,
  module hashes, and hashes of every build input;
- `overlay.tar`: only the changed host source files, shared module, adapter,
  manifests, license texts, and source notice. It contains no firmware, LVGL
  copy, credentials, or binaries.

The tar is a **source build input**, not an installer. It is only meaningful
against its recorded upstream tree. Prefer the prepare command, which checks
the preimages before applying changes. Do not blindly unpack an overlay onto
a different release. The local staged UI includes upstream LVGL and other
build dependencies because compilation needs them; they are not vendored in
`integrations/` or copied into the small overlay archive.

The build checks the staged input hashes, compiles `mq_ui` and
`disc-spotify-artdec`, validates static MIPS32r2/O32/NaN2008 soft-float ELF, and
writes `SHA256SUMS` and `build.json`. It neither runs target binaries nor installs
anything. A build receipt is provenance for those input bytes, not a signature
or hardware qualification.

## Check the host's UI integration

Run the circular-screen renderer against the same prepared tree. It needs
Python with Pillow on the development machine and uses the selected Linux
builder for compilation:

```sh
python3 integrations/tests/flavor_render/run.py \
  --flavor disco --prepared build/disco-source --out build/disco-render \
  --docker-context "$DOCKER_CONTEXT" --image "$DISC_BUILD_IMAGE"
```

For diskOS, select `--flavor diskos` and its prepared tree. The output directory
must be new. The runner uses the flavor's real LVGL, fonts, theme passes,
launcher and screen hooks. It checks the launcher path and Riffnook geometry,
and saves screenshots for visual review. Native replies, admission and time
are scripted; artwork decoding and the device hardware loop do not run.
Passing this check does not qualify audio ownership, playback or physical
touch behavior. See [the recorded results](research/flavor-ui-validation.md).

## Add the runtime to the host image

The shared runtime builder and host contract are documented in
[firmware/app/README.md](../firmware/app/README.md). Once the matching native
and helper binaries and corresponding source are ready:

```sh
python3 firmware/app/package.py --contract firmware/app/disco.json \
  --artdec build/disco-binaries/disc-spotify-artdec \
  --output dist/spotidisc-disco-runtime.tar
```

Use `firmware/app/diskos.json` for diskOS. This runtime package installs the
separate decoder as `disc-spotify-artdec`; the host's `diskos-artdec` remains
unchanged. The decoder accepts `spotify64|spotify300|spotify360 INPUT OUTDIR`,
the same interface as the shared artwork worker. Its output, size, cancellation,
and child-process bounds remain those of the existing Riffnook decoder.

The firmware maintainer adds the built `mq_ui` and runtime rootfs overlay to
their normal image build, consumes the runtime environment profile before the
UI starts, and wires the generated S99 supervisor into start/stop. The runtime
contract fixes `id`, `base`, `bin_dir`, `selected`, and `ready` at package time.
Both supplied hosts use the selected-UI executable and boot-local ready marker
from their diskOS boot chain. The native executable, audio helper, and decoder
remain in an immutable root-owned directory. This does not change the shipping
S99 script or use writable environment files to bypass its ownership checks.

## Host interface and audio ownership

`integrations/host/spotidisc_host.h` contains the small admission policy.
`spotidisc_catalog.c` wraps the shared `spotify_catalog.c`. Compile the
wrapper once and link `spotify_gate.c` separately. The wrapper exposes
whether the catalog has
a valid, pinned native status and, for a queue-capable native, a current queue
view that positively show the receiver free. There
is no second IPC client, speculative release timer, or replacement audio owner.
The existing `spotify_catalog.h` and `local_handoff.h` remain the module API.

Each adapter wires:

| Seam | Host obligation |
|---|---|
| Readiness | Refuse Riffnook acquisition until player IPC and the host's local-play readiness verdict are positive. The runtime separately gates boot selection and its ready marker. |
| Source/output | Admit Riffnook only in local mode, outside source/output transitions, with no other receiver user. |
| Local playback | Route list, playlist, queue jump, book, plan, and source-switch intents through the existing retained Stop-and-settle handoff. A Stop acknowledgement alone is insufficient. |
| Transport/seek | Dispatch supported transport to the current owner; refuse stock seek and output rerouting while Riffnook owns the receiver. |
| Screen lifecycle | Register a host-owned `SCR_SPOTIFY`, create the shared screen, propagate visibility/sleep/dim/back/scroll and scrub ownership. Call `spotify_scrub_release()` on the release edge before handling navigation, even if a refresh dropped LVGL’s pressed widget. |
| Now playing | Feed the shared home surface while Riffnook owns it; suppress receiver placeholder metadata and resynchronize local metadata after handoff. |
| Fonts | Bind the module's Montserrat 14–28 sizes, including 26; preserve the host's other fonts and themes. |
| Artwork | Use a separate bounded `disc-spotify-artdec` child; retain the host's own decoder and artwork path. |
| Power/toasts | Preserve Riffnook playback during idle power decisions, route sleep pause to its owner, and forward visible module toasts through its existing handler. |

Disco adds `ma_receiver_busy()`: MA being enabled, running, draining, or awaiting
restart all exclude Riffnook acquisition. A read-only `/proc` probe also
excludes a surviving `ma-sendspin` child after a UI exec/restart; it never kills
or adopts that process. If MA was disabled before its old helper was drained,
admission stays blocked until the helper exits. MA enable/spawn refuses while native
ownership is held **or unknown**. The MA boot/restart path retries admission
without launching until a pinned native status shows free. Entering AirPlay
(mode 5) similarly waits for known availability or the existing native Stop
handoff. Enabling MA while Riffnook owns audio asks the user to stop Riffnook
first; it does not silently take the receiver. If native is unavailable on a
fresh UI, MA/AirPlay admission stays blocked rather than guessing that native
has released audio.

These are in-process UI coordination hooks, not an OS-wide lock. A maintainer
must route additional receiver users through the same policy; an unrelated
process launched outside these hooks is not coordinated. Native automatic
restore, MA restart/drain, and AirPlay transitions need device qualification
before a firmware release.

## Trust and release boundaries

These commands produce unsigned build inputs. Keep the host's firmware signing,
verified boot-selection policy, and recovery workflow. Do not turn signature
verification off, install a development trust key, or remove root-owned path
checks to make an adapter work. The runtime intentionally has no combined UI
updater. Do not package the original flavor's UI-only update channel in a way
that can replace the integrated `mq_ui`; configure that channel at image-build
time or publish compatible complete host releases. The preparation tool does
not patch S97, owner keys, or any update verifier. Disco's SD-card update path
needs particular attention because its owner key is separate from its disabled
upstream Wi-Fi channel.

Flavor compatibility IDs are deliberately distinct. They are build metadata;
this work does not claim that the existing combined updater accepts either new
flavor. A release also needs matching source and notices for Riffnook, its
GPL UI, and the pinned host/dependencies. `overlay.tar` alone is not complete
corresponding source. See [LICENSING.md](LICENSING.md).

## Validation and adding a host

```sh
python3 -m unittest discover -s integrations/tests -v
```

The host tests exercise deterministic overlay assembly, input drift and tamper
refusal, archive path safety, module export, prepared-build input validation,
the audio admission truth table, delayed queue observation after stopped
STATUS, and a surviving Sendspin process across UI restart. Real pinned-tree preparation and MIPS
builds are separate checks. Neither proves that a screen renders correctly or
that receiver handoffs work on hardware.

For another host, add a reviewed full commit/UI-tree pin, an exact source hook
patch with pre/postimage hashes, and the matching runtime contract. Reuse the
module export and admission policy. Add its name to the prepare command only
after a real build and executable fixtures. New hardware, a different stock
receiver, or non-V2.57 firmware also needs a native/audio port; a flavor JSON
cannot provide that compatibility.

The display is **physically circular 360×360**. New host launcher and screen
paths require circular geometry review: at least 8 px touch-target clearance,
6 px text clearance, and 36 px targets. Both adapters reuse the existing host
launcher layouts and shared module; flavor-specific rendering, theme coverage,
and physical handoffs remain unqualified until reviewed and tested.
