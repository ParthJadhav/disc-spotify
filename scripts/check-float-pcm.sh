#!/usr/bin/env bash
# Compile the production decoder with a qualification-only entry point, then run QEMU.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
OUT=${1:-$ROOT/build/float-pcm-$DISC_FLOAT}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then fetch_crate native "$OUT"; fi
docker_run --network none -v "$SDK_VOLUME:/stage:ro" -v "$OUT:/out" \
  -e "TARGET_SPEC=$TARGET_SPEC" -e "TARGET_NAME=$TARGET_NAME" -e "SDK_TRIPLE=$SDK_TRIPLE" -e "DISC_FLOAT=$DISC_FLOAT" \
  -e "CC_${TARGET_NAME//-/_}=/stage/sdk/bin/$SDK_TRIPLE-gcc" \
  -e "AR_${TARGET_NAME//-/_}=/stage/sdk/bin/$SDK_TRIPLE-ar" \
  -e "CFLAGS_${TARGET_NAME//-/_}=-mips32r2 -mabi=32 $FLOAT_FLAGS -mnan=2008 -Os" \
  -e CARGO_TARGET_DIR=/out/target -e RUSTC_BOOTSTRAP=1 \
  -e 'RUSTFLAGS=-C link-self-contained=no -C target-feature=+crt-static -C link-arg=-lgcc --remap-path-prefix=/source=/disc-spotify' \
  "$IMAGE" sh -euc '
    python3 /source/firmware/mips/use-gcc-unwind.py
    cp -R /source/native /tmp/native
    mkdir -p /tmp/native/service/examples
    cp /source/firmware/mips/float-decode.rs /tmp/native/service/examples/float-decode.rs
    cd /tmp/native
    mkdir -p /tmp/disc-target
    cp /source/firmware/mips/$TARGET_SPEC.json /tmp/disc-target/$TARGET_NAME.json
    cargo build --offline --locked --release --jobs 2 -p disc-resident-service --example float-decode \
      -Z json-target-spec -Z build-std=std,panic_abort --target /tmp/disc-target/$TARGET_NAME.json
    cp /out/target/$TARGET_NAME/release/examples/float-decode /out/
    python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" /out/float-decode
    for fixture in tone highpacket; do
      qemu-mipsel -cpu P5600 /out/float-decode /source/native/service/fixtures/$fixture.ogg /out/$fixture.f64le
    done
    chown -R '"$(id -u):$(id -g)"' /out
  ' 2>&1 | tee "$OUT/qemu.log"
