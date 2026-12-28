#!/usr/bin/env bash
# Signed-out lifecycle under contention or a paired poll comparison.
# Only the selected service binaries and driver enter the disposable container.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
BEFORE=
if [[ ${1:-} == --compare ]]; then
  [[ -n ${2:-} ]] || { echo "Missing baseline directory" >&2; exit 2; }
  BEFORE=$(cd "$2" && pwd)/disc-resident-service
  [[ -f "$BEFORE" && -x "$BEFORE" ]] || { echo "Build the baseline first" >&2; exit 1; }
  shift 2
fi
[[ $# -le 1 ]] || { echo "Usage: $0 [--compare BEFORE_DIR] [OUT]" >&2; exit 2; }
OUT=${1:-$ROOT/build/native}
OUT=$(cd "$OUT" && pwd)
[[ -f "$OUT/disc-resident-service" && -x "$OUT/disc-resident-service" ]] || { echo "Build native first" >&2; exit 1; }
set -- "$IMAGE" python3 -I -B /modes.py
if [[ -n $BEFORE ]]; then
  set -- -v "$BEFORE:/baseline:ro" "$@" --compare /baseline
else
  set -- "$@" --pressure
fi
docker --context "$DOCKER_CONTEXT" run --init --rm --network none --cpus 1 \
  --memory 128m --memory-swap 128m --pids-limit 64 --cap-drop ALL \
  --security-opt no-new-privileges:true \
  -v "$ROOT/scripts/test-native-modes.py:/modes.py:ro" \
  -v "$OUT/disc-resident-service:/service:ro" "$@" \
  qemu-mipsel -cpu P5600 /service
