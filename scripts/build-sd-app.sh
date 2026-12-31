#!/usr/bin/env bash
# Build the standalone app only. No stock image, USB tools, update key or attached DISC.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
cd "$ROOT"
rev=$(git rev-parse HEAD)
[[ -z $(git status --porcelain) ]] || { echo "Build the SD preview from a clean commit." >&2; exit 1; }
mkdir -p build/sd-cache dist
work=$(mktemp -d "$ROOT/build/sd-build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/src" "$work/sdk" "$work/bin"
git archive "$rev" -- ui sdapp | tar -xf - -C "$work/src"
fetch() {
    local file="$ROOT/build/sd-cache/$1" digest=$2 url=$3
    if [[ ! -f $file ]]; then
        curl --proto '=https' --proto-redir '=https' --retry 3 --fail --location --silent --show-error "$url" -o "$work/$1"
        echo "$digest  $work/$1" | shasum -a 256 -c -
        mv "$work/$1" "$file"
    fi
    echo "$digest  $file" | shasum -a 256 -c -
    cp "$file" "$work/$1"
}
# SDK linked from FiiO's third-party application guide. GCC 8 needs these host libraries.
fetch sdk.tar.gz e317079fabc087f4d060cb92494c2349c51b72ef2e1565fc786302f29bfa0333 \
    https://codeload.github.com/GoldMinerFangFish/snowsky_disc_third_party_application/tar.gz/f07d73cf53cc8dfded18adace614bf0d843d3d6a
fetch isl.deb d51e27d3fcba9bd0fe5f3303b61d08ebbd1a3bc57c40d467338b34f5d4ee762f \
    https://archive.debian.org/debian/pool/main/i/isl/libisl19_0.20-2_amd64.deb
fetch mpc.deb d7f79544790e44f9b0c8cb9034a18c58d37f8702a15f32539050718679e52f80 \
    https://deb.debian.org/debian/pool/main/m/mpclib3/libmpc3_1.3.1-1_amd64.deb
fetch mpfr.deb 37b7a2b4e78890b6a074777f27b96c84f58e81558ba08410c2b6c0ca4a4ad77b \
    https://deb.debian.org/debian/pool/main/m/mpfr4/libmpfr6_4.2.0-1_amd64.deb
tar -xzf "$work/sdk.tar.gz" -C "$work/sdk" --strip-components=1
printf '#define DISC_SPOTIFY_VERSION "sd-preview+%.8s"\n' "$rev" > "$work/src/ui/disc_version.h"
docker --context "$DOCKER_CONTEXT" run --rm --network none --platform linux/amd64 \
    -v "$work:/work:ro" -v "$work/bin:/out" -w /work/src/sdapp \
    python:3.12-slim@sha256:5b5fe805d367f8f5a359ded6ab2652b7f9a206453ee6ee789c0045ba6ec15016 sh -euc '
    for f in /work/*.deb; do dpkg-deb -x "$f" /tmp/libs; done
    export LD_LIBRARY_PATH=/tmp/libs/usr/lib/x86_64-linux-gnu
    sdk=/work/sdk
    "$sdk/toolchain/bin/mips-linux-gnu-gcc" -O2 -Wall -Wextra -Werror -no-pie \
        -Wl,--dynamic-linker=/lib/ld-linux-mipsn8.so.1 -Wl,-rpath,\$ORIGIN \
        -I"$sdk/include" -I"$sdk/third_party/tinyalsa/include/tinyalsa" audio.c output.c \
        "$sdk/lib/libdisc_hw.so.1" "$sdk/third_party/tinyalsa/lib/libtinyalsa.so" -o /out/disc-audio
    '
docker --context "$DOCKER_CONTEXT" run --rm --network none --cpus "$(docker_cpu_limit)" --memory 2g \
    -v "$work/src:/src:ro" -v "$work/bin:/out" -v "$SOFT_SDK_VOLUME:/stage:ro" \
    -e FLAGS="$SOFT_FLAGS" -e CROSS="$SOFT_CROSS" "$IMAGE" sh -euc '
    "${CROSS}gcc" -Os -static -Wall -Wextra -Werror $FLAGS /src/sdapp/launcher.c -o /out/riffnook
    cp -R /src/ui /tmp/ui
    make -s -j4 -C /tmp/ui riffnook-ui CROSS="$CROSS" EXTRA_CFLAGS="$FLAGS"
    make -s -C /tmp/ui diskos-artdec CROSS="$CROSS" CC="${CROSS}gcc $FLAGS"
    cp /tmp/ui/riffnook-ui /tmp/ui/diskos-artdec /out/
    '
# Reuse the normal service only with a matching clean-build receipt.
if ! python3 -B sdapp/package.py --check-native "$rev"; then
    DISC_FLOAT=hard scripts/build-native.sh
fi
if [[ ! -f build/dependency-notices/SHA256SUMS ]]; then scripts/generate-dependency-notices.sh; fi
python3 -B sdapp/package.py "$work" "$rev"
