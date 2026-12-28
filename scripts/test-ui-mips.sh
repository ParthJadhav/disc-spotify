#!/usr/bin/env bash
# Exercise the same headless round UI on the Linux host and the DISC's C ABI.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
[[ $# == 0 ]] || { echo 'usage: scripts/test-ui-mips.sh' >&2; exit 2; }

CPUS=$(docker_cpu_limit)
docker --context "$DOCKER_CONTEXT" run --rm -i --network none --cap-drop ALL \
  --security-opt no-new-privileges:true --cpus "$CPUS" --memory 2g \
  -v "$ROOT/ui:/input:ro" -v "$SOFT_SDK_VOLUME:/stage:ro" \
  -v "$ROOT/scripts/check-ui-frames.py:/scripts/check-ui-frames.py:ro" \
  -v "$ROOT/scripts/check-mips-elf.py:/scripts/check-mips-elf.py:ro" \
  -v "$ROOT/firmware/image/mips_elf.py:/firmware/image/mips_elf.py:ro" \
  -e "CROSS=$SOFT_CROSS" -e "FLAGS=$SOFT_FLAGS" -e "JOBS=$CPUS" \
  "$IMAGE" bash -seuo pipefail <<'CHECK'
# Use one snapshot and independent, initially empty output directories.
cd "$(mktemp -d)"
cp -R /input ui
make -j"$JOBS" -C ui/tests/spotify OUT="$PWD/host" "$PWD/host/geometry_test"
make -j"$JOBS" -C ui/tests/spotify OUT="$PWD/mips" "$PWD/mips/geometry_test" CC="${CROSS}gcc $FLAGS -static"
python3 -I -B /scripts/check-mips-elf.py --float soft mips/geometry_test
(cd host && timeout -k 5 120 ./geometry_test | tee geometry.log)
(cd mips && timeout -k 5 300 qemu-mipsel -cpu P5600 ./geometry_test | tee geometry.log)
python3 -I -B /scripts/check-ui-frames.py host mips
CHECK
