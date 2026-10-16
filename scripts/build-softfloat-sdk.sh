#!/usr/bin/env bash
# Populate an empty SDK volume; never rebuild over an existing installed SDK.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
docker_run -v "$SDK_VOLUME:/stage" -e TAR_OPTIONS=--no-same-owner "$IMAGE" sh -euc '
  test ! -e /stage/sdk || { echo "SDK already exists; select a fresh DISC_SDK_VOLUME" >&2; exit 1; }
  cd /stage
  test ! -e mcm || { echo "Partial mcm tree exists; select a fresh DISC_SDK_VOLUME" >&2; exit 1; }
  git clone https://github.com/richfelker/musl-cross-make.git mcm
  cd mcm
  git checkout --detach 227df8b99103f9c59f6570babf892978e293082f
  test "$(git rev-parse HEAD)" = 227df8b99103f9c59f6570babf892978e293082f
  cp /source/firmware/mips/mcm-softfloat-config.mak config.mak
  make -j2 OUTPUT=/stage/sdk
  make install OUTPUT=/stage/sdk
  /stage/sdk/bin/mipsel-linux-muslsf-gcc -dumpfullversion
'
