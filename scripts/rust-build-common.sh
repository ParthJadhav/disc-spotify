#!/usr/bin/env bash
# Shared Docker settings; sourced by the native/helper build and test commands.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/docker-common.sh"
DISC_FLOAT=${DISC_FLOAT:-hard}
case "$DISC_FLOAT" in
  soft) SDK_TRIPLE=mipsel-linux-muslsf; TARGET_SPEC=mipsel-unknown-linux-musl; FLOAT_FLAGS='-msoft-float' ;;
  hard) SDK_TRIPLE=mipsel-linux-musl; TARGET_SPEC=mipsel-hardfloat-linux-musl; FLOAT_FLAGS='-mhard-float -mfp64' ;;
  *) echo 'DISC_FLOAT must be soft or hard' >&2; exit 1 ;;
esac
# Keep Cargo's canonical name: openssl-src matches it to linux-mips32.
# The selected JSON still controls every ABI/code-generation setting.
TARGET_NAME=mipsel-unknown-linux-musl
if [[ $DISC_FLOAT == hard ]]; then
  SDK_VOLUME=${DISC_SDK_VOLUME:-disc-hardfloat-sdk-fresh-20261018}
else
  SDK_VOLUME=${DISC_SDK_VOLUME:-$SOFT_SDK_VOLUME}
fi
CARGO_CACHE=${DISC_CARGO_CACHE:-disc-spotify-cargo}
export SOURCE_DATE_EPOCH=1792108800
docker_run() {
  local cpus
  cpus=$(docker_cpu_limit) || return
  docker --context "$DOCKER_CONTEXT" run --rm --cpus "$cpus" --memory "${DISC_DOCKER_MEMORY:-2g}" \
    -v "$COMPONENT_ROOT:/source:ro" -v "$CARGO_CACHE:/root/.cargo/registry" \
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
# The release binaries and test executables use exactly the same SDK and ABI.
run_mips_builder() {
  local crate=$1 out=$2
  shift 2
  local cflags="-mips32r2 -mabi=32 $FLOAT_FLAGS -mnan=2008"
  # openssl-src otherwise adds -O2 even when Cargo optimizes Rust for size.
  local c_opt=${DISC_C_OPT_LEVEL:-s}
  case "$c_opt" in s|2) ;; *) echo 'DISC_C_OPT_LEVEL must be s or 2' >&2; return 1 ;; esac
  if [[ $c_opt == s ]]; then cflags="$cflags -Os"; fi
  local CARGO_PROFILE_RELEASE_STRIP=${CARGO_PROFILE_RELEASE_STRIP-}
  if [[ ${DISC_SIZE_ANALYSIS:-0} == 1 ]]; then export CARGO_PROFILE_RELEASE_STRIP=none; fi
  docker_run --network none -v "$SDK_VOLUME:/stage:ro" -v "$out:/out" \
    -w "/source/$crate" -e RUSTC_BOOTSTRAP=1 -e CARGO_BUILD_JOBS=2 \
    -e CARGO_TARGET_DIR=/out/target \
    -e CARGO_PROFILE_RELEASE_OPT_LEVEL -e CARGO_PROFILE_RELEASE_LTO \
    -e CARGO_PROFILE_RELEASE_STRIP -e DISC_SIZE_ANALYSIS \
    -e "CC_${TARGET_NAME//-/_}=/stage/sdk/bin/$SDK_TRIPLE-gcc" \
    -e "AR_${TARGET_NAME//-/_}=/stage/sdk/bin/$SDK_TRIPLE-ar" \
    -e "CFLAGS_${TARGET_NAME//-/_}=$cflags" \
    -e "TARGET_SPEC=$TARGET_SPEC" -e "TARGET_NAME=$TARGET_NAME" -e "SDK_TRIPLE=$SDK_TRIPLE" -e "DISC_FLOAT=$DISC_FLOAT" \
    -e 'RUSTFLAGS=-C link-self-contained=no -C target-feature=+crt-static -C link-arg=-lgcc --remap-path-prefix=/source=/disc-spotify' \
    "$IMAGE" sh -euc '
      test "$(/stage/sdk/bin/$SDK_TRIPLE-gcc -dumpmachine)" = "$SDK_TRIPLE"
      sh /source/scripts/verify-mips-sdk.sh /out
      python3 /source/firmware/mips/use-gcc-unwind.py
      mkdir -p /tmp/disc-target
      cp /source/firmware/mips/$TARGET_SPEC.json /tmp/disc-target/$TARGET_NAME.json
      exec "$@"
    ' mips-builder "$@"
}
build_mips() {
  local crate=$1 binary=$2 out=$3
  mkdir -p "$out"
  if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then fetch_crate "$crate" "$out"; fi
  run_mips_builder "$crate" "$out" sh -euc '
      cargo build --offline --locked --release --jobs 2 --bin '"$binary"' \
        -Z json-target-spec -Z build-std=std,panic_abort \
        --target /tmp/disc-target/$TARGET_NAME.json
      cp /out/target/$TARGET_NAME/release/'"$binary"' /out/
      if [ "${DISC_SIZE_ANALYSIS:-0}" = 1 ]; then
        # The analysis build retains symbols; only the stripped copy is shipped.
        cp /out/'"$binary"' /out/'"$binary"'.unstripped
        /stage/sdk/bin/$SDK_TRIPLE-nm -S --size-sort --radix=d --demangle \
          /out/'"$binary"'.unstripped > /out/symbol-sizes.txt
        # BSS consumes memory, but contributes no payload bytes on flash.
        awk '\''$3 !~ /^[Bb]$/'\'' /out/symbol-sizes.txt | tail -20 > /out/top-20-symbols.txt
        tail -20 /out/symbol-sizes.txt > /out/top-20-memory-symbols.txt
        /stage/sdk/bin/$SDK_TRIPLE-strip --strip-all /out/'"$binary"'
        /stage/sdk/bin/$SDK_TRIPLE-size -A /out/'"$binary"' > /out/sections.txt
        /stage/sdk/bin/$SDK_TRIPLE-readelf -h -A -l /out/'"$binary"' > /out/elf.txt
      fi
      python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" /out/'"$binary"' > /out/abi-check.txt
      printf "%s\n" "$DISC_FLOAT" > /out/FLOAT
      cat /out/abi-check.txt
      chown -R '"$(id -u):$(id -g)"' /out
    ' >"$out/build.log" 2>&1 || { tail -60 "$out/build.log"; return 1; }
  if grep -E 'uses -m(soft|hard)-float|uses -mfp(32|64|xx)' "$out/build.log"; then
    echo 'refusing linker FP-ABI mismatch warnings' >&2
    rm -f "$out/$binary"
    return 1
  fi
  (cd "$out" && shasum -a 256 "$binary" | tee SHA256SUMS)
}
