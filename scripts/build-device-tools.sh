#!/usr/bin/env bash
# Development probes only. Never included in an image or app package.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
out=${1:-$ROOT/build/device}
mkdir -p "$out"
out=$(cd "$out" && pwd)
docker_run --network none -v "$SDK_VOLUME:/stage:ro" -v "$out:/out" \
    -e "SDK_TRIPLE=$SDK_TRIPLE" -e "DISC_FLOAT=$DISC_FLOAT" -e "FLAGS=$FLOAT_FLAGS" "$IMAGE" sh -euc '
    cd /source/tools/device
    for pair in "queue-status/catalog_status.c catalog-status" "disc_device_io.c disc-device-io" "catctl/catctl.c catctl"; do
        set -- $pair
        /stage/sdk/bin/$SDK_TRIPLE-gcc -Os -Wall -Wextra -Werror -std=c11 -static -mips32r2 \
            $FLAGS -mnan=2008 -s "$1" -o "/out/$2"
        python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" "/out/$2"
        chown '"$(id -u):$(id -g)"' "/out/$2"
    done'
(cd "$out" && shasum -a 256 catalog-status disc-device-io catctl | tee SHA256SUMS)
