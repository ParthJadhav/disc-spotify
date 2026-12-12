#!/usr/bin/env bash
# Host-only static MIPS build; uses the existing SDK, no new crypto dependency.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
OUT=${1:-$ROOT/build/updater}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
REVISION=$(python3 "$ROOT/scripts/build_receipt.py" updater "$OUT")
docker --context "$DOCKER_CONTEXT" run --rm --network none \
  --cap-drop ALL --security-opt no-new-privileges \
  -v "$ROOT/firmware/update:/source:ro" -v "$SOFT_SDK_VOLUME:/stage:ro" \
  -v "$OUT:/out" "$IMAGE" \
  "${SOFT_CROSS}gcc" -std=c11 -Os -Wall -Wextra -Werror \
  $SOFT_FLAGS -static -s -o /out/disc-update /source/updater.c

printf "soft\n" > "$OUT/FLOAT"
python3 "$ROOT/scripts/check-mips-elf.py" --float soft "$OUT/disc-update" > "$OUT/abi-check.txt"
python3 "$ROOT/scripts/build_receipt.py" updater "$OUT" "$REVISION"
