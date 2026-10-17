#!/usr/bin/env bash
# Run a development player service (native + audio helper) on a DISC from RAM, replacing the running one.
#   tools/device/run-native.sh LABEL NATIVE_BINARY HELPER_BINARY
# Stages both binaries in /tmp/disc-dev/LABEL (tmpfs, gone at reboot), stops the running disc-resident-service with
# TERM (never KILL), moves aside socket pathnames that no live process owns, and starts the new pair with the
# shipping feature flags. Saved sign-in in /usr/data/disc-spotify/vault is reused. Env: DISC_HOST, DISC_CONTROL.
set -euo pipefail
LABEL=$1; NATIVE=$2; HELPER=$3
HOST=${DISC_HOST:-root@192.168.1.63}; CTL=${DISC_CONTROL:?set DISC_CONTROL to the ssh control socket}
[[ $LABEL =~ ^[A-Za-z0-9._-]+$ ]] || { echo "bad label" >&2; exit 2; }
NSHA=$(shasum -a 256 "$NATIVE" | cut -d' ' -f1); HSHA=$(shasum -a 256 "$HELPER" | cut -d' ' -f1)
ssh_() { ssh -S "$CTL" -o BatchMode=yes "$HOST" "$@"; }
D=/tmp/disc-dev/$LABEL
# /tmp is RAM (tmpfs) on a 128 MiB player with no swap: staging another ~15 MB pair next to old ones while
# a player runs has OOM-rebooted the DISC. Drop earlier stages no live process executes from before staging.
ssh_ 'for d in /tmp/disc-dev/*/; do [ -d "$d" ] || continue; busy=0
  for p in /proc/[0-9]*; do case "$(readlink $p/exe 2>/dev/null)" in "$d"*) busy=1;; esac; done
  [ $busy = 0 ] && rm -rf "$d" && echo "freed old stage $d"; done; true'
ssh_ "set -eu; umask 077; mkdir -p /tmp/disc-dev; [ ! -e $D ]; mkdir $D"
ssh_ "cat > $D/disc-resident-service" < "$NATIVE"
ssh_ "cat > $D/disc-audio" < "$HELPER"
ssh_ sh -s -- "$D" "$NSHA" "$HSHA" <<'REMOTE'
set -eu
d=$1
[ "$(sha256sum $d/disc-resident-service | cut -d' ' -f1)" = "$2" ] && [ "$(sha256sum $d/disc-audio | cut -d' ' -f1)" = "$3" ] || { echo transfer_mismatch; exit 3; }
chmod 0500 $d/disc-resident-service $d/disc-audio
# stop the running service (TERM only) and wait for it to exit
for p in /proc/[0-9]*; do
  case "$(readlink $p/exe 2>/dev/null)" in */disc-resident-service) old=${p#/proc/}; echo "stopping native pid=$old exe=$(readlink $p/exe)"; kill -TERM $old;; esac
done
n=0; while [ -n "${old:-}" ] && [ -d /proc/$old ]; do [ $n -lt 40 ] || { echo stop_timeout; exit 4; }; sleep 0.5; n=$((n+1)); done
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
# socket pathnames nobody listens on any more are moved aside, never deleted
for name in catalog audio; do
  s=/usr/data/disc-spotify/$name.sock
  if [ -S "$s" ] && ! awk -v s="$s" '$8==s{f=1}END{exit !f}' /proc/net/unix; then mv "$s" "$s.orphan-$(date +%s)"; fi
done
setsid sh -c '
  d=$1; umask 077
  DISC_PLAYBACK_DIAGNOSTIC=1 DISC_SPOTIFY_ART=1 DISC_SPOTIFY_QUEUE=1 "$d/disc-resident-service" --resident-service --scratch-dir /run/disc-spotify/scratch --manage-audio-helper --audio-helper "$d/disc-audio" >"$d/native.stdout" 2>"$d/native.stderr" &
  echo $! > "$d/native.pid"; wait $!; echo $? > "$d/native.exit"' sh "$d" </dev/null >/dev/null 2>&1 &
n=0; while [ ! -S /usr/data/disc-spotify/catalog.sock ]; do [ $n -lt 30 ] || { echo no_catalog_socket; tail -5 $d/native.stderr; exit 5; }; sleep 0.5; n=$((n+1)); done
echo "started native pid=$(cat $d/native.pid) dir=$d"; free | sed -n 2p
# the UI's receiver guard knows the helper by path: a UI bound to another run's helper sends local init when it next
# leaves Spotify, tearing the receiver down mid-song. Redeploy the UI (deploy-ui.sh) after switching runs.
for p in /proc/[0-9]*; do [ "$(readlink $p/exe 2>/dev/null)" = /usr/data/mq_ui ] || continue
  h=$(tr "\0" "\n" < $p/environ | sed -n "s/^DISC_AUDIO_HELPER_PATH=//p")
  [ -z "$h" ] || [ "$h" = "$d/disc-audio" ] || echo "WARNING: the UI is bound to helper $h, not $d/disc-audio: run tools/device/deploy-ui.sh"
done
REMOTE
