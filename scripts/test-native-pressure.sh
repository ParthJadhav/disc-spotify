#!/usr/bin/env bash
# Signed-out lifecycle under contention. Only the service and test driver
# enter the disposable container. No account, firmware or device required.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
OUT=${1:-$ROOT/build/native}
OUT=$(cd "$OUT" && pwd)
[[ -x "$OUT/disc-resident-service" ]] || { echo "Build native first" >&2; exit 1; }
docker --context "$DOCKER_CONTEXT" run --init --rm --network none --cpus 1 \
  --memory 128m --memory-swap 128m --pids-limit 64 --cap-drop ALL \
  --security-opt no-new-privileges:true \
  -v "$ROOT/scripts/test-native-modes.py:/modes.py:ro" \
  -v "$OUT/disc-resident-service:/service:ro" "$IMAGE" \
  python3 -I -B /modes.py --pressure qemu-mipsel -cpu P5600 /service
