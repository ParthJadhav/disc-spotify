#!/usr/bin/env bash
# Shared Docker settings; sourced by the native/helper build and test commands.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DOCKER_CONTEXT=${DOCKER_CONTEXT:-colima-disc-browser}
IMAGE=${DISC_BUILD_IMAGE:-sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d}
SDK_VOLUME=${DISC_SDK_VOLUME:-disc-softfloat-sdk}
CARGO_CACHE=${DISC_CARGO_CACHE:-disc-spotify-cargo}
export SOURCE_DATE_EPOCH=1792108800
docker_run() {
  docker --context "$DOCKER_CONTEXT" run --rm --cpus 4 --memory 2g \
    -v "$ROOT:/source:ro" -v "$CARGO_CACHE:/root/.cargo/registry" \
    -e CARGO_HOME=/root/.cargo -e SOURCE_DATE_EPOCH -e VERGEN_GIT_SHA=disc-source-import \
    -e VERGEN_GIT_COMMIT_DATE=2026-10-16 -e VERGEN_BUILD_DATE=2026-10-16 "$@"
}
fetch_crate() {
  local crate=$1 out=$2
  # Cargo needs a writable manifest directory even for locked fetches.
  docker_run "$IMAGE" sh -euc '
    cp -R /source/'"$crate"' /tmp/crate
    cd /tmp/crate
    cargo fetch --locked
    RUSTC_BOOTSTRAP=1 cargo fetch --locked --manifest-path \
      "$(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml"
  ' >"$out/fetch.log" 2>&1 || { tail -40 "$out/fetch.log"; return 1; }
}
build_mips() {
  local crate=$1 binary=$2 out=$3
  local cflags='-mips32r2 -msoft-float -mnan=2008'
  if [[ $crate == helper ]]; then cflags='-mips32r2 -mabi=32 -msoft-float -mnan=2008'; fi
  mkdir -p "$out"
  if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then fetch_crate "$crate" "$out"; fi
  docker_run --network none -v "$SDK_VOLUME:/stage:ro" -v "$out:/out" \
    -w "/source/$crate" -e RUSTC_BOOTSTRAP=1 -e CARGO_BUILD_JOBS=2 \
    -e CARGO_TARGET_DIR=/out/target \
    -e CC_mipsel_unknown_linux_musl=/stage/sdk/bin/mipsel-linux-muslsf-gcc \
    -e AR_mipsel_unknown_linux_musl=/stage/sdk/bin/mipsel-linux-muslsf-ar \
    -e "CFLAGS_mipsel_unknown_linux_musl=$cflags" \
    -e 'RUSTFLAGS=-C link-self-contained=no -C target-feature=+crt-static -C link-arg=-lgcc --remap-path-prefix=/source=/disc-spotify' \
    "$IMAGE" sh -euc '
      python3 /source/firmware/mips/use-gcc-unwind.py
      cargo build --offline --locked --release --jobs 2 --bin '"$binary"' \
        -Z json-target-spec -Z build-std=std,panic_abort \
        --target /source/firmware/mips/mipsel-unknown-linux-musl.json
      cp /out/target/mipsel-unknown-linux-musl/release/'"$binary"' /out/
      chown -R '"$(id -u):$(id -g)"' /out
    ' >"$out/build.log" 2>&1 || { tail -60 "$out/build.log"; return 1; }
  (cd "$out" && shasum -a 256 "$binary" | tee SHA256SUMS)
}
