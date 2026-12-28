#!/usr/bin/env bash
# Run a development player service (native + audio helper) on a DISC from RAM, replacing the running one.
#   tools/device/run-native.sh LABEL NATIVE_BINARY HELPER_BINARY
#   tools/device/run-native.sh --from-idle INSTALLED_SHA256 LABEL NATIVE_BINARY HELPER_BINARY
#   check_build.py --service-only uses --from-idle INSTALLED_SHA256 --installed-helper SHA256 LABEL NATIVE_BINARY
#   tools/device/run-native.sh --restore LABEL   # retire exactly this live test run and start the installed service
# Stages both binaries in /tmp/disc-dev/LABEL (tmpfs, gone at reboot), stops the running disc-resident-service with
# TERM (never KILL), and verifies that the staged process owns the catalog listener. Launches with the
# shipping feature flags. Saved sign-in in /usr/data/disc-spotify/vault is reused. Env: DISC_HOST, DISC_CONTROL.
set -euo pipefail
BASE_SHA=-
if [[ $# = 6 && $1 = --from-idle && $3 = --installed-helper ]]; then
  [[ $2 =~ ^[0-9a-f]{64}$ && $4 =~ ^[0-9a-f]{64}$ ]] || exit 2
  MODE=service; BASE_SHA=$2; HSHA=$4; LABEL=$5; NATIVE=$6
elif [[ ${1:-} = --from-idle ]]; then
  [[ $# = 5 && $2 =~ ^[0-9a-f]{64}$ ]] || { echo "expected installed SHA and build" >&2; exit 2; }
  MODE=run; BASE_SHA=$2; LABEL=$3; NATIVE=$4; HELPER=$5
elif [[ $# = 2 && $1 = --restore ]]; then
  MODE=restore; LABEL=$2; NSHA=-; HSHA=-
elif [[ $# = 3 && $1 != --restore ]]; then
  MODE=run; LABEL=$1; NATIVE=$2; HELPER=$3
else
  echo "usage: $0 LABEL NATIVE_BINARY HELPER_BINARY | --restore LABEL" >&2
  exit 2
fi
HOST=${DISC_HOST:-root@192.168.1.63}; CTL=${DISC_CONTROL:?set DISC_CONTROL to the ssh control socket}
[[ $LABEL =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || { echo "bad label" >&2; exit 2; }
if [[ $MODE != restore ]]; then
  NSHA=$(shasum -a 256 "$NATIVE" | cut -d' ' -f1)
  if [[ $MODE = run ]]; then HSHA=$(shasum -a 256 "$HELPER" | cut -d' ' -f1); fi
fi
ssh_() { ssh -S "$CTL" -o BatchMode=yes -o ProxyCommand=false -o ConnectTimeout=5 "$HOST" "$@"; }
D=/tmp/disc-dev/$LABEL
TRIAL=${DISC_TRIAL_BOOT:--}
[[ $MODE != service || $TRIAL != - ]] || exit 2
if [[ $TRIAL != - ]]; then
  [[ $TRIAL =~ ^[0-9a-f]{64}$ && $LABEL =~ ^trial_[0-9a-f]{16}$ ]] || exit 2
  [[ $MODE = restore || $BASE_SHA != - ]] || exit 2
fi
# Serialize cleanup and upload so a second run cannot remove a partial
# transfer. Never follow a substitute staging root into persistent storage.
ssh_ "trial=$TRIAL d=$D sh -s" <<'LOCK'
set -eu
umask 077
base=/tmp/disc-dev
[ ! -L "$base" ] && { [ -d "$base" ] || mkdir "$base"; } || exit 3
ls -ldn "$base" | awk -v uid="$(id -u)" '
  NF==9 && $1=="drwx------" && $3==uid {ok=1} END {exit !ok}
' || exit 3
if [ "$trial" = - ]; then
  mkdir "$base/.upload" || { echo staging_busy; exit 3; }
else
  # Only a same-boot trial can recover its own lock after loss of SSH.
  [ "$(sha256sum /proc/sys/kernel/random/boot_id | cut -d' ' -f1)" = "$trial" ] &&
    command -v flock >/dev/null || exit 3
  (set -C; echo "$d" >"$base/.upload") || { echo staging_busy; exit 3; }
fi
LOCK
uploading=0
guard=
unlock="rmdir /tmp/disc-dev/.upload"
if [[ $TRIAL != - ]]; then
  guard="set -eu; exec 9</tmp/disc-dev/.upload; flock -n 9; [ \"\$(cat /tmp/disc-dev/.upload)\" = '$D' ]; "
  unlock="${guard}rm /tmp/disc-dev/.upload"
fi
finish_upload() {
  # Before launch the staged files belong exclusively to this transfer.
  if [ "$uploading" = 1 ]; then
    ssh_ "${guard}rm -rf '$D'" || echo partial_transfer_retained >&2
  fi
  ssh_ "$unlock" || echo staging_lock_retained >&2
}
trap finish_upload EXIT
if [[ $MODE != restore ]]; then
  if [[ $TRIAL != - ]]; then
    # Do not prune unrelated runs for an automatic trial. A private marker
    # survives retirement until the controller verifies the original owner.
    bytes=$(wc -c < "$NATIVE")
    if [[ $MODE = run ]]; then bytes=$((bytes + $(wc -c < "$HELPER"))); fi
    need=$(( (bytes + 1023) / 1024 ))
    ssh_ "need=$need sh -s" <<'SPACE'
set -eu
# /tmp shares physical memory. Budget the decompressed files and leave
# 20 MiB for the player and 4 MiB in tmpfs for probes and staging.
grep -q ' /tmp tmpfs ' /proc/mounts &&
  [ "$(awk '/^MemAvailable:/{print $2}' /proc/meminfo)" -ge "$((need + 20480))" ] &&
  [ "$(df -k /tmp | awk 'NR==2{print $4}')" -ge "$((need + 4096))" ] ||
  { echo insufficient_staging_space; exit 3; }
SPACE
    ssh_ "${guard}umask 077; mkdir $D; echo '$TRIAL' >$D/trial"
  else
  # /tmp is RAM (tmpfs) on a 128 MiB player with no swap: staging another ~15 MB pair next to old ones while
  # a player runs has OOM-rebooted the DISC. Drop earlier stages no live process executes from before staging.
  ssh_ sh -s <<'CLEAN'
for d in /tmp/disc-dev/*; do
  [ -d "$d" ] && [ ! -L "$d" ] || continue
  for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      "$d/"*) continue 2;;
      /usr/data/mq_ui)
        tr "\000" "\n" < "$p/environ" | grep -Fxq "DISC_AUDIO_HELPER_PATH=$d/disc-audio" && continue 2;;
    esac
  done
  rm -rf "$d" || exit 3
  echo "freed old stage $d"
done
CLEAN
  ssh_ "set -eu; umask 077; mkdir $D"
  fi
  uploading=1
  # Stream into the final files. An extra compressed copy also costs RAM.
  if command -v gzip >/dev/null && ssh_ 'command -v gunzip >/dev/null'; then
    gzip -1c < "$NATIVE" | ssh_ "${guard}gunzip -c > $D/disc-resident-service"
    if [[ $MODE = run ]]; then gzip -1c < "$HELPER" | ssh_ "${guard}gunzip -c > $D/disc-audio"; fi
  else
    ssh_ "${guard}cat > $D/disc-resident-service" < "$NATIVE"
    if [[ $MODE = run ]]; then ssh_ "${guard}cat > $D/disc-audio" < "$HELPER"; fi
  fi
  if [[ $BASE_SHA != - ]]; then
    # An upload can take several seconds. Recheck after it finishes, while
    # the installed service still owns playback and transfer cleanup is armed.
    python3 -I -B "$(dirname "$0")/check_player.py" idle 3
  fi
  uploading=0
fi
ssh_ sh -s -- "$D" "$NSHA" "$HSHA" "$MODE" "$BASE_SHA" "$TRIAL" <<'REMOTE'
set -eu
umask 077
d=$1; mode=$4
trial=${6:--}
if [ "$trial" != - ]; then
  exec 9</tmp/disc-dev/.upload
  flock -n 9
  [ "$(cat /tmp/disc-dev/.upload)" = "$d" ] &&
    [ ! -L "$d" ] && [ "$(cat "$d/trial")" = "$trial" ] &&
    [ "$(sha256sum /proc/sys/kernel/random/boot_id | cut -d' ' -f1)" = "$trial" ] || exit 3
fi
# Preserve the previous UI helper binding, but release retired native
# binaries before measuring or restarting the installed service.
release_stage() {
  for proc in /proc/[0-9]*; do
    case "$(readlink "$proc/exe" 2>/dev/null)" in "$1/"*) return 1;; esac
  done
  rm -f "$1/disc-resident-service" || return 1
  if [ "$trial" != - ]; then return 0; fi
  for proc in /proc/[0-9]*; do
    [ "$(readlink "$proc/exe" 2>/dev/null)" = /usr/data/mq_ui ] || continue
    if tr "\000" "\n" < "$proc/environ" | grep -Fxq "DISC_AUDIO_HELPER_PATH=$1/disc-audio"; then
      return 0
    fi
  done
  rm -rf "$1"
}
audio=$d/disc-audio
if [ "$mode" = run ] || [ "$mode" = service ]; then
  trap 'release_stage "$d" || echo stage_retained >&2' EXIT
  [ "$(sha256sum "$d/disc-resident-service" | cut -d' ' -f1)" = "$2" ] || { echo transfer_mismatch; exit 3; }
  chmod 0500 "$d/disc-resident-service"
  if [ "$mode" = service ]; then
    [ "$trial" != - ] && [ "$5" != - ] && [ ! -e "$audio" ] && [ ! -L "$audio" ] || exit 3
    audio=/opt/diskos/bin/disc-audio
    [ -f "$audio" ] && [ ! -L "$audio" ] && [ -x "$audio" ] || exit 3
  else
    chmod 0500 "$audio"
  fi
  [ "$(sha256sum "$audio" | cut -d' ' -f1)" = "$3" ] || { echo transfer_mismatch; exit 3; }
  # Private RAM scratch; reject symlinks/non-private existing paths. The native
  # pins this directory and verifies tmpfs before admitting any streamed audio.
  awk '$2=="/run"&&$3=="tmpfs"{f=1}END{exit !f}' /proc/mounts || { echo scratch_refused; exit 4; }
  for path in /run/disc-spotify /run/disc-spotify/scratch; do
    [ ! -L "$path" ] || { echo scratch_refused; exit 4; }
    [ -e "$path" ] || mkdir -m 700 "$path" || { echo scratch_refused; exit 4; }
    [ -d "$path" ] && ls -ldn "$path" | awk -v uid="$(id -u)" '
      NF==9 && $1=="drwx------" && $3==uid {ok=1} END {exit !ok}
    ' || { echo scratch_refused; exit 4; }
  done
  # queues the stock boot may not mount
  [ -e /dev/mqueue ] || mkdir -m 755 /dev/mqueue
  awk '$2=="/dev/mqueue"&&$3=="mqueue"{f=1}END{exit !f}' /proc/mounts || mount -t mqueue mqueue /dev/mqueue
elif [ "$mode" != restore ]; then
  exit 2
fi
# Native checks both stale sockets under its exclusive state-directory lock.
# Leave the pathnames untouched, including on a failed launch.
init=/etc/init.d/S99disc_spotify
run=/run/disc-spotify
managed=0
if [ ! -e "$run/native.stop" ] && { [ -e "$run/native.watch" ] || [ -e "$run/native.owner" ]; }; then
  # Even during backoff (no native PID) the parent can launch a replacement.
  managed=1
fi

# A previous RAM run has no init owner. Only stop a process from its own
# private stage, never an arbitrary process with a matching basename.
stage_pid() {
  pid=$(cat "$1/native.pid" 2>/dev/null) || return 1
  case "$pid" in ''|*[!0-9]*) return 1;; esac
  [ "$pid" -gt 1 ] && [ "$(readlink "/proc/$pid/exe" 2>/dev/null)" = "$1/disc-resident-service" ] &&
    [ "/proc/$pid/exe" -ef "$1/disc-resident-service" ]
}
stop_stage() {
  stage_pid "$1" || return 1
  kill -TERM "$pid" || return 1
  n=0
  while [ -d "/proc/$pid" ]; do
    [ "$n" -lt 40 ] || return 1
    sleep 0.5
    n=$((n+1))
  done
}
owns_catalog() {
  catalog=/usr/data/disc-spotify/catalog.sock
  [ -S "$catalog" ] || return 1
  # /proc/net/unix uses the target ABI. On Linux MIPS SOCK_STREAM is 2
  # and SOCK_DGRAM is 1, the reverse of the development host.
  inode=$(awk -v s="$catalog" '$8==s && $4=="00010000" && $5=="0002" && $6=="01"{print $7}' /proc/net/unix) || return 1
  case "$inode" in ''|*[!0-9]*) return 1;; esac
  for fd in /proc/"$pid"/fd/*; do
    [ "$(readlink "$fd" 2>/dev/null)" = "socket:[$inode]" ] && return 0
  done
  return 1
}
installed_ready() {
  [ ! -e "$run/native.stop" ] && [ -f "$run/native.owner" ] || return 1
  read -r pid start executable_inode < "$run/native.owner" || return 1
  case "$pid" in ''|*[!0-9]*) return 1;; esac
  [ "$pid" -gt 1 ] && [ "$(cat "$run/native.pid" 2>/dev/null)" = "$pid" ] || return 1
  path=$(readlink "/proc/$pid/exe" 2>/dev/null) || return 1
  case "$path" in
    /opt/diskos/bin/disc-resident-service|/usr/data/disc-spotify/app/*/disc-resident-service) ;;
    *) return 1;;
  esac
  [ "/proc/$pid/exe" -ef "$path" ] &&
    [ "$(ls -diL "$path" | awk '{print $1}')" = "$executable_inode" ] &&
    [ "$(awk '{sub(/^.*\) /,"");print $20}' "/proc/$pid/stat")" = "$start" ] &&
    owns_catalog
}
restore_service() {
  # Startup can exit zero with DISABLED. Require the new owner's listener.
  DISC_SPOTIFY_START=ui "$init" start 9<&- || return 1
  n=0
  until installed_ready; do
    [ "$n" -lt 30 ] || return 1
    sleep 0.5
    n=$((n+1))
  done
}
old_stage=
for p in /proc/[0-9]*; do
  exe=$(readlink "$p/exe" 2>/dev/null) || continue
  case "$exe" in
    /tmp/disc-dev/*/disc-resident-service)
      [ -z "$old_stage" ] || { echo multiple_native_stages; exit 4; }
      old_stage=${exe%/*}
      stage_pid "$old_stage" && [ "$p" = "/proc/$pid" ] || { echo stage_owner_refused; exit 4; };;
    /opt/diskos/bin/disc-resident-service|/usr/data/disc-spotify/app/*/disc-resident-service)
      managed=1;;
    */disc-resident-service) echo unknown_native_owner; exit 4;;
  esac
done
base_enabled() {
  [ "$(readlink /tmp/disc-spotify-app)" = /opt/diskos/bin ] &&
    [ ! -e /tmp/.disc_spotify_selection ] && [ ! -L /tmp/.disc_spotify_selection ] &&
    [ -f /tmp/.diskos_ready ] && [ ! -L /tmp/.diskos_ready ] &&
    /opt/diskos/bin/diskos-selected
}
if [ "$mode" = restore ]; then
  [ "$managed" = 0 ] && [ "$old_stage" = "$d" ] && [ -x "$init" ] || { echo restore_owner_refused; exit 4; }
  # The UI hot-replacement tool can rebind only the base firmware alias.
  base_enabled || { echo restore_unavailable; exit 4; }
  stop_stage "$old_stage" || { echo stage_stop_failed; exit 4; }
  release_stage "$old_stage" || { echo old_stage_still_active; exit 4; }
  restore_service || { echo init_restore_failed; exit 5; }
  echo "installed service started; rebind the UI with tools/device/deploy-ui.sh"
  exit 0
fi
if [ "${5:--}" != - ]; then
  [ "$managed" = 1 ] && [ -z "$old_stage" ] && base_enabled && installed_ready &&
    [ "$path" = /opt/diskos/bin/disc-resident-service ] &&
    [ "$(sha256sum "/proc/$pid/exe" | cut -d' ' -f1)" = "$5" ] ||
    { echo installed_owner_changed; exit 4; }
fi
if [ "$mode" = service ]; then
  # The existing UI must still be guarding this exact helper inode.
  ui= child=
  for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      /usr/data/mq_ui) [ -z "$ui" ] || exit 4; ui=$p;;
      */disc-audio)
        if tr '\000' '\n' < "$p/cmdline" | grep -Fxq -- --dacp-publish; then continue; fi
        [ -z "$child" ] || exit 4
        child=$p;;
    esac
  done
  [ -n "$child" ] && [ "$child/exe" -ef "$audio" ] &&
    [ "$(awk '{sub(/^.*\) /,"");print $2}' "$child/stat")" = "$pid" ] ||
    { echo helper_owner_changed; exit 4; }
  alias=/tmp/disc-spotify-app
  [ -n "$ui" ] && [ "$ui/exe" -ef /usr/data/mq_ui ] && [ "$alias/disc-audio" -ef "$audio" ] &&
    [ "$(tr '\000' '\n' < "$ui/environ" | sed -n 's/^DISC_AUDIO_HELPER_PATH=//p')" = "$alias/disc-audio" ] &&
    [ "$(tr '\000' '\n' < "$ui/environ" | sed -n 's/^DISC_SPOTIFY_ARTDEC_PATH=//p')" = "$alias/diskos-artdec" ] ||
    { echo ui_binding_changed; exit 4; }
fi

# Carry the original init ownership through successive RAM runs. A machine
# with no supervisor at the first swap must stay that way on failed launch.
if [ "$managed" = 1 ] || { [ -n "$old_stage" ] && [ -f "$old_stage/restore-init" ]; }; then
  : > "$d/restore-init"
  restore_init=1
else
  restore_init=0
fi
if [ "$managed" = 1 ]; then
  [ -z "$old_stage" ] || { echo multiple_native_owners; exit 4; }
  "$init" stop || { echo init_stop_failed; exit 4; }
elif [ -n "$old_stage" ]; then
  stop_stage "$old_stage" || { echo stage_stop_failed; exit 4; }
  release_stage "$old_stage" || { echo old_stage_still_active; exit 4; }
fi

# After launch only reclaim the stage once retirement is confirmed.
trap - EXIT
setsid sh -c '
  d=$1; umask 077
  DISC_PLAYBACK_DIAGNOSTIC=1 DISC_SPOTIFY_ART=1 DISC_SPOTIFY_QUEUE=1 "$d/disc-resident-service" --resident-service --scratch-dir /run/disc-spotify/scratch --manage-audio-helper --audio-helper "$2" >"$d/native.stdout" 2>"$d/native.stderr" &
  child=$!
  if ! echo "$child" > "$d/native.pid"; then
    kill -TERM "$child"
  fi
  wait "$child"; echo $? > "$d/native.exit"' sh "$d" "$audio" 9<&- </dev/null >/dev/null 2>&1 &
n=0
until stage_pid "$d" && owns_catalog; do
  if [ -f "$d/native.exit" ] || [ "$n" -ge 30 ]; then
    echo no_owned_catalog_socket
    if stage_pid "$d"; then
      stop_stage "$d" || { echo candidate_stop_failed; exit 5; }
    fi
    release_stage "$d" || { echo candidate_still_active; exit 5; }
    # An operator-initiated restart must not certify an update trial.
    if [ "$restore_init" = 1 ]; then
      restore_service || echo init_restore_failed
    fi
    exit 5
  fi
  sleep 0.5
  n=$((n+1))
done
echo "started native pid=$pid dir=$d"; free | sed -n 2p
[ "$mode" != service ] || exit 0
# the UI's receiver guard knows the helper by path: a UI bound to another run's helper sends local init when it next
# leaves Spotify, tearing the receiver down mid-song. Redeploy the UI (deploy-ui.sh) after switching runs.
for p in /proc/[0-9]*; do [ "$(readlink $p/exe 2>/dev/null)" = /usr/data/mq_ui ] || continue
  h=$(tr "\0" "\n" < $p/environ | sed -n "s/^DISC_AUDIO_HELPER_PATH=//p")
  [ -z "$h" ] || [ "$h" = "$d/disc-audio" ] || echo "WARNING: the UI is bound to helper $h, not $d/disc-audio: run tools/device/deploy-ui.sh"
done
REMOTE
