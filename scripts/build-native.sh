#!/usr/bin/env bash
# Build the static MIPS Spotify service; network fetch followed by offline compile.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
OUT=${1:-$ROOT/build/native}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
begin_component_build native native scripts firmware/mips firmware/image/mips_elf.py
build_mips native disc-resident-service "$OUT"
python3 "$ROOT/scripts/build_receipt.py" native "$OUT" "$REVISION"
