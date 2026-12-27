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
    build_probe() {
        output="/out/$1"
        shift
        /stage/sdk/bin/$SDK_TRIPLE-gcc -Os -Wall -Wextra -Werror -std=c11 -static -mips32r2 \
            $FLAGS -mnan=2008 -s "$@" -o "$output"
        python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" "$output"
        chown '"$(id -u):$(id -g)"' "$output"
    }
    build_probe catalog-status queue-status/catalog_status.c
    build_probe disc-device-io disc_device_io.c
    build_probe catctl catctl/catctl.c
    build_probe exercise-player -D_GNU_SOURCE -I/source/ui exercise_player.c /source/ui/catalog_ipc.c'
(cd "$out" && shasum -a 256 catalog-status disc-device-io catctl exercise-player | tee SHA256SUMS)
