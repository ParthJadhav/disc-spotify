#!/usr/bin/env bash
# Hot-replace the running UI on a DISC for this boot (rolls back automatically on failure; reverts at reboot).
#   tools/device/deploy-ui.sh LABEL [BINARY]     BINARY defaults to build/ui/mq_ui
# Env: DISC_HOST (root@192.168.1.63), DISC_CONTROL (an authenticated ssh ControlMaster socket),
#      DISC_RUN (/tmp/disc-wired-2: where the dev native/helper/artdec run from RAM)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
LABEL=$1; BIN=${2:-$ROOT/build/ui/mq_ui}
HOST=${DISC_HOST:-root@192.168.1.63}; CTL=${DISC_CONTROL:?set DISC_CONTROL to the ssh control socket}; RUN=${DISC_RUN:-/tmp/disc-wired-2}
ssh_() { ssh -S "$CTL" -o BatchMode=yes "$HOST" "$@"; }
read -r UI_PID UI_START UI_COMM OLD_SHA WATCH_PID WATCH_START HELPER_SHA ART_SHA < <(ssh_ '
  for p in /proc/[0-9]*; do c=$(tr "\0" " " < $p/cmdline 2>/dev/null)
    case "$c" in "/bin/sh /usr/project/fiio_init.sh "*) w=${p#/proc/}; ws=$(cut -d" " -f22 $p/stat);; esac
    [ "$(readlink $p/exe 2>/dev/null)" = /usr/data/mq_ui ] && { u=${p#/proc/}; us=$(cut -d" " -f22 $p/stat); uc=$(cat $p/comm); }
  done
  echo $u $us $uc $(sha256sum /usr/data/mq_ui | cut -d" " -f1) $w $ws $(sha256sum '"$RUN"'/disc-audio | cut -d" " -f1) $(sha256sum '"$RUN"'/diskos-artdec | cut -d" " -f1)')
NEW_SHA=$(shasum -a 256 "$BIN" | cut -d' ' -f1)
echo "ui pid=$UI_PID start=$UI_START comm=$UI_COMM old=${OLD_SHA:0:8} new=${NEW_SHA:0:8} watcher=$WATCH_PID"
OLD_ENV=(); [ "$UI_COMM" = mq_ui ] && OLD_ENV=(--old-audio-helper "$RUN/disc-audio" --old-audio-helper-sha256 "$HELPER_SHA" --old-art-decoder "$RUN/diskos-artdec" --old-art-decoder-sha256 "$ART_SHA")
exec python3 -I -B "$ROOT/tools/device/ui_hotreplace.py" --host "$HOST" --control "$CTL" --stage "/usr/data/.disc-ui-hotreplace-$LABEL" \
  --sha256 "$NEW_SHA" --old-sha "$OLD_SHA" --ui-comm "$UI_COMM" --ui-pid "$UI_PID" --ui-start "$UI_START" \
  --watcher-pid "$WATCH_PID" --watcher-start "$WATCH_START" --binary "$BIN" \
  --audio-helper "$RUN/disc-audio" --audio-helper-sha256 "$HELPER_SHA" --art-decoder "$RUN/diskos-artdec" --art-decoder-sha256 "$ART_SHA" \
  "${OLD_ENV[@]}" --execute
