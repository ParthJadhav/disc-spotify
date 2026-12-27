#!/usr/bin/env bash
# Hot-replace the running UI on a DISC for this boot (rolls back automatically on failure; reverts at reboot).
#   tools/device/deploy-ui.sh LABEL [BINARY]     BINARY defaults to build/ui/mq_ui
# Env: DISC_HOST (root@192.168.1.63), DISC_CONTROL (an authenticated ssh ControlMaster socket),
#      DISC_RUN (/tmp/disc-wired-2: where the dev native/helper/artdec run from RAM)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
LABEL=$1; BIN=${2:-$ROOT/build/ui/mq_ui}
HOST=${DISC_HOST:-root@192.168.1.63}; CTL=${DISC_CONTROL:?set DISC_CONTROL to the ssh control socket}; RUN=${DISC_RUN:-/tmp/disc-wired-2}
ssh_() { ssh -S "$CTL" -o BatchMode=yes -o ProxyCommand=false -o ConnectTimeout=5 "$HOST" "$@"; }
valid_tmp_path() { [[ $1 =~ ^/tmp/[-A-Za-z0-9_.]+(/[-A-Za-z0-9_.]+)*$ && ! $1 =~ /\.{1,2}(/|$) ]]; }
[[ $LABEL =~ ^[A-Za-z0-9_-]+$ ]] && valid_tmp_path "$RUN" || { echo "bad stage" >&2; exit 2; }
# The UI's receiver guard recognises the audio helper by this exact path: take it from the running player's
# --audio-helper argument, or a hot restart mid-song will run local init and tear the receiver down.
HELPER=$(ssh_ 'for p in /proc/[0-9]*; do case "$(readlink $p/exe 2>/dev/null)" in */disc-resident-service) tr "\0" "\n" < $p/cmdline | grep -A1 -x -- --audio-helper | tail -1; break;; esac; done')
HELPER=${HELPER:-$RUN/disc-audio}
if [[ $HELPER != /opt/diskos/bin/disc-audio ]]; then
  valid_tmp_path "$HELPER" && [[ $HELPER == /tmp/*/disc-audio ]] || { echo "unsupported audio helper" >&2; exit 2; }
fi
echo "audio helper: $HELPER"
read -r UI_PID UI_START UI_COMM OLD_SHA WATCH_PID WATCH_START HELPER_SHA ART_SHA < <(ssh_ '
  for p in /proc/[0-9]*; do c=$(tr "\0" " " < $p/cmdline 2>/dev/null)
    case "$c" in "/bin/sh /usr/project/fiio_init.sh "*) w=${p#/proc/}; ws=$(cut -d" " -f22 $p/stat);; esac
    [ "$(readlink $p/exe 2>/dev/null)" = /usr/data/mq_ui ] && { u=${p#/proc/}; us=$(cut -d" " -f22 $p/stat); uc=$(cat $p/comm); }
  done
  echo $u $us $uc $(sha256sum /usr/data/mq_ui | cut -d" " -f1) $w $ws $(sha256sum '"$HELPER"' | cut -d" " -f1) $(sha256sum '"$RUN"'/diskos-artdec | cut -d" " -f1)')
NEW_SHA=$(shasum -a 256 "$BIN" | cut -d' ' -f1)
echo "ui pid=$UI_PID start=$UI_START comm=$UI_COMM old=${OLD_SHA:0:8} new=${NEW_SHA:0:8} watcher=$WATCH_PID"
# A UI started against an earlier dev run may name a helper whose /tmp/disc-dev/LABEL directory is gone. The
# hot-replace check needs that binding to exist: stand a copy of the current helper there for the swap, then remove it.
RESTORED=$(ssh_ "h=\$(tr '\0' '\n' < /proc/$UI_PID/environ | sed -n 's/^DISC_AUDIO_HELPER_PATH=//p'); case \"\$h\" in /tmp/disc-dev/*/disc-audio) [ -e \"\$h\" ] || { umask 077; mkdir -p \"\${h%/disc-audio}\" && cp '$HELPER' \"\$h\" && echo \"\${h%/disc-audio}\"; };; esac")
[ -n "$RESTORED" ] && echo "restored old helper binding for the swap: $RESTORED"
# the same for the art decoder binding (DISC_SPOTIFY_ARTDEC_PATH) of a UI started against an earlier dev run
RESTORED_ART=$(ssh_ "a=\$(tr '\0' '\n' < /proc/$UI_PID/environ | sed -n 's/^DISC_SPOTIFY_ARTDEC_PATH=//p'); case \"\$a\" in /tmp/*/diskos-artdec) [ -e \"\$a\" ] || { umask 077; mkdir -p \"\${a%/diskos-artdec}\" && cp '$RUN/diskos-artdec' \"\$a\" && echo \"\$a\"; };; esac")
[ -n "$RESTORED_ART" ] && echo "restored old art decoder binding for the swap: $RESTORED_ART"
# the running UI's own bindings (what the hot-replace check compares against), from its environment
read -r OLD_HELPER OLD_HELPER_SHA OLD_ART OLD_ART_SHA < <(ssh_ "e=/proc/$UI_PID/environ; h=\$(tr '\0' '\n' < \$e | sed -n 's/^DISC_AUDIO_HELPER_PATH=//p'); a=\$(tr '\0' '\n' < \$e | sed -n 's/^DISC_SPOTIFY_ARTDEC_PATH=//p'); [ -f \"\$h\" ] || h=; [ -f \"\$a\" ] || a=; echo \${h:--} \$([ -n \"\$h\" ] && sha256sum \$h | cut -d' ' -f1 || echo -) \${a:--} \$([ -n \"\$a\" ] && sha256sum \$a | cut -d' ' -f1 || echo -)")
# Only the installed service needs the verified /tmp alias to /opt/diskos/bin.
# Keep the active helper's hash. The old UI can belong to a different run and
# its helper is only a rollback binding.
ART=$RUN/diskos-artdec
case "$HELPER" in /opt/diskos/bin/disc-audio) HELPER=/tmp/disc-spotify-app/disc-audio;; esac
case "$OLD_ART" in /tmp/disc-spotify-app/*) ART=$OLD_ART ART_SHA=$OLD_ART_SHA;; esac
OLD_ENV=()
[ "$OLD_HELPER" != - ] && OLD_ENV+=(--old-audio-helper "$OLD_HELPER" --old-audio-helper-sha256 "$OLD_HELPER_SHA")
[ "$OLD_ART" != - ] && OLD_ENV+=(--old-art-decoder "$OLD_ART" --old-art-decoder-sha256 "$OLD_ART_SHA")
# a stock UI started as `mq_ui settings` (the debug-mode screen) must be bound with that exact argv
ssh_ "printf 'mq_ui\\000settings\\000' | cmp /proc/$UI_PID/cmdline - >/dev/null 2>&1" && OLD_ENV+=(--ui-screen settings)
status=0
python3 -I -B "$ROOT/tools/device/ui_hotreplace.py" --host "$HOST" --control "$CTL" --stage "/usr/data/.disc-ui-hotreplace-$LABEL" \
  --sha256 "$NEW_SHA" --old-sha "$OLD_SHA" --ui-comm "$UI_COMM" --ui-pid "$UI_PID" --ui-start "$UI_START" \
  --watcher-pid "$WATCH_PID" --watcher-start "$WATCH_START" --binary "$BIN" \
  --audio-helper "$HELPER" --audio-helper-sha256 "$HELPER_SHA" --art-decoder "$ART" --art-decoder-sha256 "$ART_SHA" \
  ${OLD_ENV[@]+"${OLD_ENV[@]}"} --execute || status=$?
# A failed or uncertain launch can still depend on the rollback bindings.
# On confirmed success remove only our copies. A stage can have other owners.
if [ "$status" = 0 ]; then
  if [[ -n $RESTORED && $RESTORED/disc-audio != "$HELPER" ]] && valid_tmp_path "$RESTORED"; then
    ssh_ "rm -f '$RESTORED/disc-audio' && { rmdir '$RESTORED' 2>/dev/null || :; }"
  fi
  if [[ -n $RESTORED_ART && $RESTORED_ART != "$ART" ]] && valid_tmp_path "$RESTORED_ART"; then
    ssh_ "rm -f '$RESTORED_ART' && { rmdir '${RESTORED_ART%/diskos-artdec}' 2>/dev/null || :; }"
  fi
fi
# Only changed binaries create a backup. A same-binary relaunch uses a temporary
# launch receipt in RAM, so leave all existing userdata backups alone.
# Each replacement keeps a full copy of the UI it replaced on /usr/data (UBIFS, ~69 MB, shared with settings, the music DB
# and the Spotify vault); 24 stages filled it to 100 %. After a successful swap keep only this stage and the oldest one
# (the backup of the UI that was running before the first dev swap, normally stock diskOS).
if [ $status = 0 ] && [ "$OLD_SHA" != "$NEW_SHA" ] && [ "${DISC_PRESERVE_UI_BACKUPS:-0}" != 1 ]; then
  ssh_ "cd /usr/data && keep=\$(ls -dtr .disc-ui-hotreplace-* 2>/dev/null | head -1) && for d in .disc-ui-hotreplace-*; do
    [ \"\$d\" = \"\$keep\" ] || [ \"\$d\" = .disc-ui-hotreplace-$LABEL ] || rm -rf \"./\$d\"; done; df -k /usr/data | tail -1" | sed 's/^/userdata: /'
fi
exit $status
