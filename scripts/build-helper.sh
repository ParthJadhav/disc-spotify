#!/usr/bin/env bash
# Build the static MIPS PCM-to-AirPlay helper, including its six C units.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
OUT=${1:-$ROOT/build/helper}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
begin_component_build helper helper native scripts firmware/mips firmware/image/mips_elf.py
build_mips helper disc-audio "$OUT"
python3 "$ROOT/scripts/build_receipt.py" helper "$OUT" "$REVISION"
