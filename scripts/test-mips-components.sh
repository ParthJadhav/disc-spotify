#!/usr/bin/env bash
# Validate built DISC components without firmware, accounts or attached hardware.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
OUT=${1:-$ROOT/build}
OUT=$(cd "$OUT" && pwd)
case ${DISC_FLOAT:-hard} in
  hard|soft) ;;
  *) echo 'DISC_FLOAT must be soft or hard' >&2; exit 2 ;;
esac
for binary in native/disc-resident-service helper/disc-audio ui/mq_ui ui/diskos-artdec updater/disc-update; do
  case "$binary" in
    native/*|helper/*) mode=${DISC_FLOAT:-hard} ;;
    *) mode=soft ;;
  esac
  echo "Checking $binary ($mode)"
  python3 -B "$ROOT/scripts/test-mips-elf.py" "$OUT/$binary" "$mode"
done

# Only synthetic inputs and temporary outputs in the container. Keep the
# shipped decoder's resource limits enabled in both versions under test.
CPUS=$(docker_cpu_limit 2)
docker --context "$DOCKER_CONTEXT" run --rm --network none --cap-drop ALL \
  --security-opt no-new-privileges:true --cpus "$CPUS" --memory 512m \
  -v "$ROOT/ui:/ui:ro" -v "$OUT/ui/diskos-artdec:/decoder:ro" \
  -v "$ROOT/scripts/test-native-modes.py:/modes.py:ro" \
  -v "$ROOT/scripts/test-native-logout.c:/logout.c:ro" \
  -v "$OUT/native/disc-resident-service:/service:ro" \
  -v "$OUT/helper/disc-audio:/helper:ro" -v "$OUT/updater/disc-update:/update:ro" \
  -v "$SOFT_SDK_VOLUME:/stage:ro" -e "CROSS=$SOFT_CROSS" -e "FLAGS=$SOFT_FLAGS" \
  "$IMAGE" sh -euc '
    python3 -I -c "from PIL import Image" || {
      echo "Test image needs python3-pil. See docs/BUILDING.md" >&2; exit 1
    }
    "${CROSS}gcc" $FLAGS -Os -static -D_GNU_SOURCE -I/ui /logout.c /ui/catalog_ipc.c -o /tmp/logout-client
    python3 -I -B /modes.py --logout-client /tmp/logout-client qemu-mipsel -cpu P5600 /service
    timeout -k 5 30 qemu-mipsel -cpu P5600 /helper --self-check
    status=0
    timeout -k 5 30 qemu-mipsel -cpu P5600 /update usage || status=$?
    test "$status" = 2 || { echo "Unexpected updater usage status $status" >&2; exit 1; }
    "${CROSS}gcc" $FLAGS -Os -static -I/ui/tools /ui/tests/spotify/fixtures/upstream/diskos_artdec.c -o /base -lm
    mkdir /out
    for name in base decoder; do
      printf "#!/bin/sh\nexec qemu-mipsel -cpu P5600 /%s \"\$@\"\n" "$name" >"/run-$name"
      chmod +x "/run-$name"
    done
    python3 -I -B /ui/tests/spotify/artdec_test.py /run-decoder /run-base /out
  '

# A separate private namespace supplies the DISC queue geometry without
# changing the host's queue limits. Only loopback exists in this container.
docker --context "$DOCKER_CONTEXT" run --rm --init --network none --ipc=private \
  --sysctl fs.mqueue.msg_max=32 --tmpfs /emu:rw,mode=0700 \
  --cap-drop ALL --security-opt no-new-privileges:true --cpus 1 --memory 128m --memory-swap 128m \
  -v "$ROOT/scripts/test-native-modes.py:/modes.py:ro" \
  -v "$ROOT/native/service/src/receiver-public.pem:/receiver.pem:ro" \
  -v "$ROOT/scripts/test-managed-audio.c:/launch.c:ro" \
  -v "$ROOT/scripts/test-managed-audio.py:/pair.py:ro" \
  -v "$OUT/native/disc-resident-service:/service:ro" -v "$OUT/helper/disc-audio:/helper:ro" \
  "$IMAGE" sh -euc '
    cc -std=gnu11 -Wall -Wextra -Werror -O2 /launch.c -o /tmp/launch -lrt
    timeout -k 2 90 python3 -I -B /pair.py
  '
