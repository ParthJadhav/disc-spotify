#!/usr/bin/env bash
# Populate an empty SDK volume; never rebuild over an existing installed SDK.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
# GCC genautomata for MIPS exceeds the Rust-build 2 GiB limit.
DISC_DOCKER_MEMORY=${DISC_SDK_MEMORY:-6g}
docker_run -v "$SDK_VOLUME:/stage" -e TAR_OPTIONS=--no-same-owner -e "DISC_FLOAT=$DISC_FLOAT" -e "SDK_TRIPLE=$SDK_TRIPLE" "$IMAGE" sh -euc '
  test ! -e /stage/sdk || { echo "SDK already exists; select a fresh DISC_SDK_VOLUME" >&2; exit 1; }
  cd /stage
  test ! -e mcm || { echo "Partial mcm tree exists; select a fresh DISC_SDK_VOLUME" >&2; exit 1; }
  git clone https://github.com/richfelker/musl-cross-make.git mcm
  cd mcm
  git checkout --detach 227df8b99103f9c59f6570babf892978e293082f
  test "$(git rev-parse HEAD)" = 227df8b99103f9c59f6570babf892978e293082f
  cp /source/firmware/mips/mcm-${DISC_FLOAT}float-config.mak config.mak
  make -j2 OUTPUT=/stage/sdk
  make install OUTPUT=/stage/sdk
  /stage/sdk/bin/$SDK_TRIPLE-gcc -dumpfullversion
  sh /source/scripts/verify-mips-sdk.sh /stage
'
