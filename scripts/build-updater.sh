#!/usr/bin/env bash
# Host-only static MIPS build; uses the existing SDK, no new crypto dependency.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${1:-$ROOT/build/updater}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
docker --context "${DOCKER_CONTEXT:-colima-disc-browser}" run --rm --network none \
  --cap-drop ALL --security-opt no-new-privileges \
  -v "$ROOT/firmware/update:/source:ro" -v "${DISC_UPDATER_SDK_VOLUME:-disc-softfloat-sdk}:/stage:ro" \
  -v "$OUT:/out" "${DISC_BUILD_IMAGE:-disc-devkit:phone-auth}" \
  /stage/sdk/bin/mipsel-linux-muslsf-gcc -std=c11 -Os -Wall -Wextra -Werror \
  -mips32r2 -msoft-float -mnan=2008 -static -s -o /out/disc-update /source/updater.c

printf "soft\n" > "$OUT/FLOAT"
python3 "$ROOT/scripts/check-mips-elf.py" --float soft "$OUT/disc-update" > "$OUT/abi-check.txt"
