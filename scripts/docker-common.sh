#!/usr/bin/env bash
# The build environment every Docker-based build and test script shares; sourced, never run.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DOCKER_CONTEXT=${DOCKER_CONTEXT:-colima-disc-browser}
IMAGE=${DISC_BUILD_IMAGE:-sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d}
# The UI, the art decoder, the updater and the stock-tool tests always link against the stock soft-float C ABI,
# whatever DISC_FLOAT the Rust components are built for.
# DISC_UI_SDK_VOLUME (build-all.sh) and DISC_UPDATER_SDK_VOLUME (build-updater.sh) are the former names of this
# volume; they are still read when DISC_SOFT_SDK_VOLUME is unset so existing environments keep building.
if [[ -z ${DISC_SOFT_SDK_VOLUME:-} && -n ${DISC_UI_SDK_VOLUME:-}${DISC_UPDATER_SDK_VOLUME:-} ]]; then
  if [[ -n ${DISC_UI_SDK_VOLUME:-} && -n ${DISC_UPDATER_SDK_VOLUME:-} && $DISC_UI_SDK_VOLUME != "$DISC_UPDATER_SDK_VOLUME" ]]; then
    echo 'DISC_UI_SDK_VOLUME and DISC_UPDATER_SDK_VOLUME differ; set DISC_SOFT_SDK_VOLUME to the one soft-float SDK volume' >&2
    exit 2
  fi
  DISC_SOFT_SDK_VOLUME=${DISC_UI_SDK_VOLUME:-$DISC_UPDATER_SDK_VOLUME}
  echo "note: using $DISC_SOFT_SDK_VOLUME from a former variable name; set DISC_SOFT_SDK_VOLUME instead" >&2
fi
SOFT_SDK_VOLUME=${DISC_SOFT_SDK_VOLUME:-disc-softfloat-sdk}
SOFT_CROSS=/stage/sdk/bin/mipsel-linux-muslsf-
SOFT_FLAGS='-mips32r2 -msoft-float -mnan=2008'

# Docker refuses --cpus above the daemon's capacity (including two-core CI
# runners). The client and daemon can be on different machines.
docker_cpu_limit() {
  local available limit=${1:-4}
  available=$(docker --context "$DOCKER_CONTEXT" info --format '{{.NCPU}}') || return
  if [[ ! $available =~ ^[1-9][0-9]*$ ]]; then
    echo 1
  elif (( available < limit )); then
    echo "$available"
  else
    echo "$limit"
  fi
}

# Only clean builds can supply release packages. Mount their committed sources
# so ignored files (including extra LVGL units and Cargo config) cannot sneak in.
COMPONENT_ROOT=$ROOT
begin_component_build() {
  local component=$1
  shift
  REVISION=$(python3 "$ROOT/scripts/build_receipt.py" "$component" "$OUT")
  if [[ -n $REVISION ]]; then
    mkdir -p "$ROOT/build"
    COMPONENT_ROOT=$(mktemp -d "$ROOT/build/source-$component.XXXXXXXX")
    readonly COMPONENT_ROOT
    trap 'rm -rf -- "$COMPONENT_ROOT"' EXIT
    # Use fresh mtimes so Cargo rebuilds local code even from an older commit.
    git -C "$ROOT" archive "$REVISION" -- "$@" | tar -xmf - -C "$COMPONENT_ROOT"
  fi
}
