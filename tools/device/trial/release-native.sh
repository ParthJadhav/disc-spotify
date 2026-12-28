#!/bin/sh
# run-native --restore retains the helper until the UI has been rebound.
# Remove only this run's known files after checking all live references.
set -eu
d=/tmp/disc-dev/$1
[ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ ! -e /tmp/disc-dev/.upload ] || exit 2
[ -d "$d" ] || exit 0
[ ! -L "$d/trial" ] && [ "$(cat "$d/trial")" = "$2" ] || exit 3
for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      "$d/"*) exit 4;;
      /usr/data/mq_ui) if tr '\000' '\n' < "$p/environ" | grep -Fq "$d/"; then exit 4; fi;;
    esac
done
rm -f "$d/disc-resident-service" "$d/disc-audio" "$d/native.exit" "$d/native.pid" "$d/native.stderr" "$d/native.stdout" "$d/restore-init" "$d/trial"
rmdir "$d"
