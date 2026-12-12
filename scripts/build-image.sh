#!/usr/bin/env bash
# Host-only build. No device nodes, USB, privileges or flasher are exposed.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
[[ $# -ge 1 && $# -le 2 ]] || { echo "usage: $0 <FiiO V2.57 zip> [out-directory]" >&2; exit 2; }
FW=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
OUT=${2:-$ROOT/build/image}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
for path in "$ROOT" "$FW" "$OUT"; do
  [[ $path == "$HOME/"* ]] || { echo 'Colima inputs/output must be under $HOME' >&2; exit 2; }
done
BUILDER=${DISC_IMAGE_BUILDER:-disc-spotify-image:local}
TRUST_ARGS=(-e DISC_DEV_KEY="${DISC_DEV_KEY:-}")
if [[ ${DISC_BASE_EPOCH+x} ]]; then
  TRUST_ARGS+=(-e DISC_BASE_EPOCH="$DISC_BASE_EPOCH")
fi
if [[ -n ${DISC_UPDATE_PUBLIC_KEY:-} ]]; then
  [[ -f $DISC_UPDATE_PUBLIC_KEY && ! -L $DISC_UPDATE_PUBLIC_KEY ]] || { echo 'public key must be a regular file' >&2; exit 2; }
  DISC_UPDATE_PUBLIC_KEY=$(python3 - "$ROOT" "$DISC_UPDATE_PUBLIC_KEY" <<'PYKEY'
from pathlib import Path
import sys
root, key = (Path(p).resolve() for p in sys.argv[1:])
if key.is_relative_to(root):
    sys.exit('production public key input must stay outside the repository')
print(key)
PYKEY
  )
  [[ $DISC_UPDATE_PUBLIC_KEY == "$HOME/"* ]] || { echo 'Colima public key input must be under $HOME' >&2; exit 2; }
  TRUST_ARGS+=(-v "$DISC_UPDATE_PUBLIC_KEY:/run/disc-update-release.pem:ro" -e DISC_UPDATE_PUBLIC_KEY=/run/disc-update-release.pem)
fi
"$ROOT/scripts/build-updater.sh"
docker --context "$DOCKER_CONTEXT" build -f "$ROOT/firmware/image/Dockerfile" -t "$BUILDER" "$ROOT"
CPUS=$(docker_cpu_limit)
docker --context "$DOCKER_CONTEXT" run --rm --network none --cpus "$CPUS" --memory 2g \
  --cap-drop ALL --cap-add CHOWN --cap-add FOWNER --cap-add DAC_OVERRIDE \
  --security-opt no-new-privileges \
  "${TRUST_ARGS[@]}" -e DISC_FLOAT="${DISC_FLOAT:-hard}" -e DISC_DEV_SSH="${DISC_DEV_SSH:-}" -v "$ROOT:/source:ro" -v "$FW:/firmware/official.zip:ro" -v "$OUT:/out" \
  "$BUILDER" /firmware/official.zip /out/disc-spotify.bin
