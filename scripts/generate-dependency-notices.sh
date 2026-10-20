#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Generate reviewable Cargo notices; does not build or package runtime binaries.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
if [[ $# -gt 1 || ${1:-} == --help ]]; then
  echo "Usage: $0 [output-directory]"
  echo "Default: build/dependency-notices. DISC_SKIP_FETCH=1 disables preparation network access."
  exit "$(( $# > 1 ))"
fi
out=${1:-"$ROOT/build/dependency-notices"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
mkdir -p "$out/tools"
# A failed preparation or generation must invalidate any previous completion.
rm -f "$out/SHA256SUMS"

# Pinned upstream release checksums, not a moving installer or global cargo install.
arch=$(docker_run --network none "$IMAGE" uname -m)
case "$arch" in
  aarch64) digest=af5169282fb6f84e13471493f405437e43ac517744c9ae12fbe2cdf0a6f0e5a8 ;;
  x86_64) digest=9099a59e820c38a68b9d65f300662a567d56562f9a10f6aa4c7e86c17c2566af ;;
  *) echo "Unsupported Docker architecture: $arch" >&2; exit 1 ;;
esac
archive="cargo-about-0.9.2-$arch-unknown-linux-musl.tar.gz"
tool="$out/tools/$archive"
if [[ ! -f $tool ]]; then
  if [[ ${DISC_SKIP_FETCH:-0} == 1 ]]; then
    echo "Missing $tool; rerun without DISC_SKIP_FETCH=1 to prepare." >&2
    exit 1
  fi
  curl --fail --location --retry 3 \
    "https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.2/$archive" \
    --output "$tool.tmp"
  mv "$tool.tmp" "$tool"
fi
actual=$(shasum -a 256 "$tool" | awk '{print $1}')
[[ $actual == "$digest" ]] || { echo "cargo-about archive checksum mismatch" >&2; exit 1; }
tar -xzf "$tool" -C "$out/tools"
if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then
  for component in native helper; do
    docker_run "$IMAGE" sh -euc '
      cp -R "/source/$1" /tmp/crate
      cargo fetch --locked --manifest-path /tmp/crate/Cargo.toml
    ' sh "$component" >"$out/$component-fetch.log" 2>&1 \
      || { tail -40 "$out/$component-fetch.log" >&2; exit 1; }
  done
fi
docker_run --network none -v "$out:/out" \
  -e "NOTICE_TOOL=/out/tools/${archive%.tar.gz}/cargo-about" \
  -e "NOTICE_TOOL_ARCHIVE=$archive" -e "NOTICE_TOOL_SHA256=$digest" \
  -e "NOTICE_BUILD_IMAGE=$IMAGE" \
  "$IMAGE" sh -euc '
    test "$("$NOTICE_TOOL" --version)" = "cargo-about 0.9.2"
    for component in native helper; do
      mkdir -p "/out/$component"
      manifest="/source/$component/Cargo.toml"
      if [ "$component" = native ]; then manifest=/source/native/service/Cargo.toml; fi
      "$NOTICE_TOOL" generate --locked --offline --fail \
        --manifest-path "$manifest" \
        --config /source/scripts/notices/about.toml \
        --format json --output-file "/out/$component/licenses.json" \
        2>"/out/$component/generate-json.log"
      "$NOTICE_TOOL" generate --locked --offline --fail \
        --manifest-path "$manifest" \
        --config /source/scripts/notices/about.toml \
        --output-file "/out/$component/THIRD_PARTY_NOTICES.txt" \
        /source/scripts/notices/notices.hbs \
        2>"/out/$component/generate-text.log"
      cargo metadata --locked --offline --format-version 1 \
        --manifest-path "$manifest" >"/out/$component/metadata.json"
    done
    python3 /source/scripts/notices/finish.py /source /out
  ' >"$out/generate.log" 2>&1 || {
    tail -40 "$out/generate.log" >&2
    for component in native helper; do
      [[ ! -f "$out/$component/generate-json.log" ]] || tail -40 "$out/$component/generate-json.log" >&2
    done
    exit 1
  }
echo "Dependency notices generated in $out (completion manifest: SHA256SUMS)"
