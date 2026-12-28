#!/bin/sh
# Only the recorded boot and owner may release a stranded lock. flock
# distinguishes a stale transfer from one still running after host loss.
# With no resident or helper left, an empty init stop record and trial
# restoration marker are evidence that our handoff needs to restart init.
set -eu
d=/tmp/disc-dev/$1
lock=/tmp/disc-dev/.upload
run=/run/disc-spotify
base=/opt/diskos/bin
[ "$(sha256sum /proc/sys/kernel/random/boot_id | cut -d' ' -f1)" = "$2" ] &&
    [ "$(readlink /tmp/disc-spotify-app)" = "$base" ] &&
    [ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ ! -L "$lock" ] || exit 2
if [ -e "$lock" ]; then
    [ -f "$lock" ] || exit 3
    exec 9<"$lock"
    flock -n 9 && [ /proc/self/fd/9 -ef "$lock" ] && [ "$(cat "$lock")" = "$d" ] || exit 3
    trap 'if [ /proc/self/fd/9 -ef "$lock" ]; then rm -f "$lock"; fi' EXIT
fi
helper=0
for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      */disc-resident-service) exit 0;;
      */disc-audio) helper=1;;
    esac
done
[ "$helper" = 0 ] && [ -f "$d/restore-init" ] && [ "$(cat "$d/trial")" = "$2" ] &&
    [ -f "$run/native.stop" ] && [ ! -L "$run/native.stop" ] && [ ! -s "$run/native.stop" ] &&
    [ ! -e "$run/native.owner" ] && [ ! -e "$run/native.pid" ] && [ ! -e "$run/control.lock" ] &&
    [ ! -e /tmp/.disc_spotify_selection ] && [ ! -L /tmp/.disc_spotify_selection ] &&
    [ -f /tmp/.diskos_ready ] && [ ! -L /tmp/.diskos_ready ] && "$base/diskos-selected" &&
    [ "$(sha256sum "$base/disc-resident-service" | cut -d' ' -f1)" = "$3" ] &&
    [ "$(sha256sum "$base/disc-audio" | cut -d' ' -f1)" = "$4" ] || exit 4
if [ -f "$run/native.watch" ]; then
    read -r w _since < "$run/native.watch"
    case "$w" in ''|*[!0-9]*) exit 4;; esac
    [ ! -e "/proc/$w" ] || exit 4
fi
DISC_SPOTIFY_START=ui /etc/init.d/S99disc_spotify start 9<&- >/dev/null
