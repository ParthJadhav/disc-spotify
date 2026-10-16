# Building

## Toolchain

All device binaries are static `mipsel` (MIPS32r2, soft-float, NaN2008, musl 1.2.6, GCC 13.3) for the Ingenic X2000.
The SDK lives in a Docker volume `disc-softfloat-sdk` mounted at `/stage` and is built once by
`scripts/build-softfloat-sdk.sh` (musl-cross-make `227df8b9`). The build image is `disc-devkit:phone-auth`
(Debian 12 + Rust 1.96.1 + rust-src). Override with `DOCKER_CONTEXT`, `DISC_BUILD_IMAGE`, `DISC_SDK_VOLUME`.

On macOS the Docker VM (colima) only sees paths under `$HOME`, so keep the checkout under your home directory.

## UI

    scripts/build-ui.sh [OUT]          # mq_ui + diskos-artdec, ~30 s

The output is reproducible: the tree at the "build-7" commit rebuilds the installed UI `70d192c4` bit for bit.

Host tests (no device, no Docker; needs a C compiler and Python with Pillow for the artdec test):

    make -C ui/tests/spotify all OUT=$PWD/build/ui-tests -j8

`run` renders every Spotify scene at three font sizes to `$OUT/frames/*.ppm`, and checks each touch target and text
box against the round glass (≥8 px touch clearance, ≥6 px text clearance, ≥36 px targets).
`scripts/render-ui.sh` converts the frames to PNG contact sheets.

## Native player and audio helper

See `native/README.md` and `helper/README.md`.
