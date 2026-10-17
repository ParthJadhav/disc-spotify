#!/usr/bin/env bash
# Build every shipped component from this checkout, then the flashable image.
#   scripts/build-all.sh <FiiO V2.57 zip> [out-directory]
#   DISC_DEV_SSH=1 adds the development-only Debug-SSH-at-boot hook (firmware/init/S98disc_dev_ssh).
# build-image.sh only packages what is already in build/{native,helper,updater,ui}; running it alone can ship a stale
# component. This rebuilds all four from the current commit first and refuses a dirty tree, so an image always maps to
# one commit. Host-only: no device, USB or flasher is touched.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# -ge 1 && $# -le 2 ]] || { echo "usage: $0 <FiiO V2.57 zip> [out-directory]" >&2; exit 2; }
FW=$1; OUT=${2:-$ROOT/build/image}
if [[ -n $(git -C "$ROOT" status --porcelain --untracked-files=no) ]]; then
  echo "refusing: uncommitted changes; an image must map to one commit" >&2; exit 3
fi
export DISC_FLOAT=${DISC_FLOAT:-hard}
COMMIT=$(git -C "$ROOT" rev-parse HEAD)
echo "building all components at $COMMIT"
"$ROOT/scripts/build-native.sh" "$ROOT/build/native"
"$ROOT/scripts/build-helper.sh" "$ROOT/build/helper"
"$ROOT/scripts/build-updater.sh" "$ROOT/build/updater"
DISC_SDK_VOLUME=${DISC_UI_SDK_VOLUME:-disc-softfloat-sdk} "$ROOT/scripts/build-ui.sh" "$ROOT/build/ui"
"$ROOT/scripts/build-image.sh" "$FW" "$OUT"
printf "%s\nfloat=%s\n" "$COMMIT" "$DISC_FLOAT" > "$OUT/SOURCE_COMMIT"
printf "%s\n" "$DISC_FLOAT" > "$OUT/FLOAT"
[[ ${DISC_DEV_SSH:-} == 1 ]] && echo "DEVELOPMENT IMAGE: Debug SSH at boot (DISC_DEV_SSH=1); never release it" | tee "$OUT/DEVELOPMENT"
echo "image at $OUT (source $COMMIT)"
