#!/bin/sh
# Return only known roles and digests. Reject other stages, updater-selected
# installations, stale executable labels and unknown UI helper bindings.
set -eu
d=/tmp/disc-dev/$1
base=/opt/diskos/bin
alias=/tmp/disc-spotify-app
run=/run/disc-spotify
[ "$(readlink "$alias")" = "$base" ] || exit 2
[ ! -e /tmp/.disc_spotify_selection ] && [ ! -L /tmp/.disc_spotify_selection ] &&
    [ -f /tmp/.diskos_ready ] && [ ! -L /tmp/.diskos_ready ] && "$base/diskos-selected" || exit 2
n='' u='' h=''
for p in /proc/[0-9]*; do
    path=$(readlink "$p/exe" 2>/dev/null) || continue
    case "$path" in
      */disc-resident-service) [ -z "$n" ] || exit 3; n=$p;;
      */disc-audio)
        if tr '\000' '\n' < "$p/cmdline" | grep -Fxq -- --dacp-publish; then continue; fi
        [ -z "$h" ] || exit 3; h=$p;;
      /usr/data/mq_ui) [ -z "$u" ] || exit 3; u=$p;;
    esac
done
[ -n "$n" ] && [ -n "$u" ] || exit 4
case "$(readlink "$n/exe")" in
  "$base/disc-resident-service")
    source=base
    root=$base
    [ ! -e "$run/native.stop" ] && [ -f "$run/native.owner" ] || exit 5
    read -r pid start inode < "$run/native.owner" || exit 5
    [ "$n" = "/proc/$pid" ] && [ "$(cat "$run/native.pid")" = "$pid" ] &&
    [ "$(ls -diL "$n/exe" | awk '{print $1}')" = "$inode" ] &&
    [ "$(awk '{sub(/^.*\) /,"");print $20}' "$n/stat")" = "$start" ] || exit 5
    [ -f "$run/native.watch" ] && read -r watcher since < "$run/native.watch" || exit 5
    case "$watcher:$since" in *[!0-9:]*|:*|*:) exit 5;; esac
    parent=$(awk '{sub(/^.*\) /,"");print $2}' "$n/stat") || exit 5
    # BusyBox can leave the supervisor's shell between the recorded
    # watch process and the resident child. Accept only the same init script.
    if [ "$parent" != "$watcher" ]; then
        [ "$(cat "/proc/$parent/comm")" = S99disc_spotify ] &&
          [ "$(awk '{sub(/^.*\) /,"");print $2}' "/proc/$parent/stat")" = "$watcher" ] || exit 5
    fi
    [ "$(cat "/proc/$watcher/comm")" = S99disc_spotify ] &&
      [ "$(awk '{sub(/^.*\) /,"");print $20}' "/proc/$watcher/stat")" = "$since" ] || exit 5;;
  "$d/disc-resident-service")
    source=ram
    root=$d
    [ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ -f "$d/restore-init" ] &&
    [ "$n" = "/proc/$(cat "$d/native.pid")" ] || exit 5;;
  *) exit 5;;
esac
[ "$n/exe" -ef "$root/disc-resident-service" ] && [ "$u/exe" -ef /usr/data/mq_ui ] || exit 6
if [ "$source" = ram ] && [ "${3:-}" = service ]; then
    # The installed helper can have the same hash as a staged one. Check
    # the launch argument, actual child and inode, including during recovery.
    [ ! -e "$d/disc-audio" ] && [ ! -L "$d/disc-audio" ] &&
      tr '\000' '\n' < "$n/cmdline" | awk -v h="$base/disc-audio" '
        prev=="--audio-helper" {count++; if ($0==h) ok=1}
        {prev=$0}
        END {exit !(count==1 && ok)}
      ' || exit 6
    root=$base
fi
if [ -n "$h" ]; then
    helper=$h/exe
    [ "$helper" -ef "$root/disc-audio" ] &&
      [ "/proc/$(awk '{sub(/^.*\) /,"");print $2}' "$h/stat")" = "$n" ] || exit 6
else
    # A managed helper may fail before accepting its first request.
    # Only retirement can use the expected file as identity proof.
    [ "$source" = ram ] && [ "${2:-}" = recover ] || exit 4
    helper=$root/disc-audio
    [ -f "$helper" ] && [ ! -L "$helper" ] || exit 6
fi
value() { tr '\000' '\n' < "$u/environ" | sed -n "s/^$1=//p"; }
case "$(value DISC_AUDIO_HELPER_PATH)" in
  "$alias/disc-audio") binding=base;;
  "$d/disc-audio") binding=ram;;
  *) exit 7;;
esac
[ "$(value DISC_SPOTIFY_ARTDEC_PATH)" = "$alias/diskos-artdec" ] || exit 7
echo "$source $binding"
for file in /proc/sys/kernel/random/boot_id "$n/exe" "$helper" "$u/exe" "$base/diskos-artdec"; do
    sha256sum "$file" | cut -d' ' -f1
done
