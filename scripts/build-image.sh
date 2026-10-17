#!/usr/bin/env bash
# Host-only build. No device nodes, USB, privileges or flasher are exposed.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -ge 1 && $# -le 2 ]] || { echo "usage: $0 <FiiO V2.57 zip> [out-directory]" >&2; exit 2; }
FW=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
OUT=${2:-$ROOT/build/image}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
for path in "$ROOT" "$FW" "$OUT"; do
  [[ $path == "$HOME/"* ]] || { echo 'Colima inputs/output must be under $HOME' >&2; exit 2; }
done
CONTEXT=${DOCKER_CONTEXT:-colima-disc-browser}
IMAGE=${DISC_IMAGE_BUILDER:-disc-spotify-image:local}
"$ROOT/scripts/build-updater.sh"
docker --context "$CONTEXT" build -f "$ROOT/firmware/image/Dockerfile" -t "$IMAGE" "$ROOT"
docker --context "$CONTEXT" run --rm --network none --cpus 4 --memory 2g \
  --cap-drop ALL --cap-add CHOWN --cap-add FOWNER --cap-add DAC_OVERRIDE \
  --security-opt no-new-privileges \
  -e DISC_FLOAT="${DISC_FLOAT:-hard}" -e DISC_DEV_SSH="${DISC_DEV_SSH:-}" -v "$ROOT:/source:ro" -v "$FW:/firmware/official.zip:ro" -v "$OUT:/out" \
  "$IMAGE" /firmware/official.zip /out/disc-spotify.bin
