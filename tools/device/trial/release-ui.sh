#!/bin/sh
# Release only verified files from this trial's UI stages.
set -eu
for root in /usr/data /tmp; do
    d=$root/.disc-ui-hotreplace-$1
    [ ! -L "$root" ] && [ ! -L "$d" ] || exit 1
    [ -d "$d" ] || continue
    [ "$(ls -ldn "$d" | awk '{print $1,$3,$4}')" = "drwx------ 0 0" ] || exit 2
    for file in "$d/previous" "$d/restore" "$d/candidate"; do
        [ ! -L "$file" ] || exit 3
        [ -e "$file" ] || continue
        [ -f "$file" ] || exit 3
        digest=$(sha256sum "$file" | cut -d' ' -f1)
        [ "$digest" = "$2" ] || [ "$digest" = "$3" ] || exit 3
    done
    rm -f "$d/launch" "$d/previous" "$d/candidate" "$d/restore"
    rmdir "$d"
done
