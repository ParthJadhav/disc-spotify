#!/usr/bin/env bash
# Build the MIPS UI (mq_ui) and the matching artwork decoder (diskos-artdec).
#
#   scripts/build-ui.sh [OUT_DIR]        default OUT_DIR: build/ui
#
# Uses the soft-float mipsel musl SDK (GCC 13.3, musl 1.2.6, -mips32r2 -msoft-float -mnan=2008)
# from the soft-float SDK volume (docker-common.sh), mounted at /stage. See docs/BUILDING.md.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
OUT=${1:-$ROOT/build/ui}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
REVISION=$(python3 "$ROOT/scripts/build_receipt.py" ui "$OUT")
VERSION=$(tr -d ' \n' < "$ROOT/firmware/VERSION")+$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo local)
[[ $VERSION =~ ^[A-Za-z0-9.+-]+$ ]] || { echo "bad version $VERSION" >&2; exit 2; }
FLAGS=$SOFT_FLAGS
SQLITE="-Os -pipe -static -ffunction-sections -fdata-sections -DSQLITE_THREADSAFE=1 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_DEFAULT_MEMSTATUS=0 -DSQLITE_DQS=0 -DSQLITE_OMIT_DEPRECATED \$(REPRO_FLAGS) \$(FP_FLAGS) $FLAGS"
CPUS=$(docker_cpu_limit)
docker --context "$DOCKER_CONTEXT" run --rm --network none --cpus "$CPUS" --memory 2g \
  -v "$ROOT/ui:/ui-source:ro" -v "$SOFT_SDK_VOLUME:/stage:ro" -v "$OUT:/out" \
  -e REVISION="$REVISION" -e FLAGS="$FLAGS" -e SQLITE="$SQLITE" -e VERSION="$VERSION" -e CROSS="$SOFT_CROSS" "$IMAGE" sh -euc '
    rm -rf /tmp/ui && cp -R /ui-source /tmp/ui
    if [ -n "$REVISION" ]; then rm -f /tmp/ui/config.mk; fi
    make -C /tmp/ui clean >/dev/null
    printf "#define DISC_SPOTIFY_VERSION \"%s\"\n" "$VERSION" > /tmp/ui/disc_version.h
    make -j4 -C /tmp/ui mq_ui CROSS="$CROSS" EXTRA_CFLAGS="$FLAGS" SQLITE_FLAGS="$SQLITE" >/out/build.log 2>&1 || { tail -40 /out/build.log; exit 1; }
    make -C /tmp/ui diskos-artdec CROSS="$CROSS" CC="${CROSS}gcc $FLAGS" >/out/artdec.log 2>&1 || { tail -40 /out/artdec.log; exit 1; }
    cp /tmp/ui/mq_ui /tmp/ui/diskos-artdec /out/
    chown -R '"$(id -u):$(id -g)"' /out'
cd "$OUT" && shasum -a 256 mq_ui diskos-artdec | tee SHA256SUMS
python3 "$ROOT/scripts/build_receipt.py" ui "$OUT" "$REVISION"
