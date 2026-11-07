#!/usr/bin/env bash
# The build environment every Docker-based build and test script shares; sourced, never run.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DOCKER_CONTEXT=${DOCKER_CONTEXT:-colima-disc-browser}
IMAGE=${DISC_BUILD_IMAGE:-sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d}
# The UI, the art decoder, the updater and the stock-tool tests always link against the stock soft-float C ABI,
# whatever DISC_FLOAT the Rust components are built for.
SOFT_SDK_VOLUME=${DISC_SOFT_SDK_VOLUME:-disc-softfloat-sdk}
SOFT_CROSS=/stage/sdk/bin/mipsel-linux-muslsf-
SOFT_FLAGS='-mips32r2 -msoft-float -mnan=2008'
