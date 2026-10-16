#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
task_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
build_name=${DISC_RESIDENT_FIRMWARE_UI_BUILD_NAME:-disc-resident-firmware-ui-compiler-1}
case "$build_name" in disc-resident-firmware-ui-compiler-*) ;; *) echo 'invalid UI compiler name' >&2; exit 1;; esac
build_number=${build_name#disc-resident-firmware-ui-compiler-}
case "$build_number" in ''|*[!0-9]*) echo 'invalid UI compiler name' >&2; exit 1;; esac
mkdir -p "$task_root/evidence/resident-firmware-ui/ui"
exec docker --context colima-disc-browser run --name "$build_name" \
  --network none --cap-drop ALL --security-opt no-new-privileges --ulimit core=0 \
  --memory 1g --memory-swap 1g --pids-limit 128 \
  --mount type=volume,source=disc-softfloat-sdk,destination=/stage,readonly \
  --mount type=volume,source=disc-resident-firmware-ui-build,destination=/native \
  --mount "type=bind,source=$task_root,destination=/research,readonly" \
  --mount "type=bind,source=$task_root/evidence/resident-firmware-ui/ui,destination=/out" \
  -e "DISC_UI_SOURCE=/native/ui-$build_number" \
  sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d sh -ec '
    test ! -e "$DISC_UI_SOURCE"
    mkdir -p "$DISC_UI_SOURCE"
    tar -h -C /research/build/diskos-signin-ui --exclude="*.o" --exclude="*.d" \
      --exclude="mq_ui*" --exclude=".git" -cf - . | tar --no-same-owner -C "$DISC_UI_SOURCE" -xf -
    cp /research/stages/cold-signin/ui/* "$DISC_UI_SOURCE/"
    cp /research/stages/resident-playback-interrupts/ui/* "$DISC_UI_SOURCE/"
    cp /research/stages/resident-firmware-ui/ui/spotify_paths.h "$DISC_UI_SOURCE/spotify_paths.h"
    git -C "$DISC_UI_SOURCE" apply --check /research/stages/resident-firmware-ui/apps-font.patch
    git -C "$DISC_UI_SOURCE" apply /research/stages/resident-firmware-ui/apps-font.patch
    git -C "$DISC_UI_SOURCE" apply --check /research/stages/resident-firmware-ui/catalog-font.patch
    git -C "$DISC_UI_SOURCE" apply /research/stages/resident-firmware-ui/catalog-font.patch
    mkdir "$DISC_UI_SOURCE/qualification-inputs"
    cp /research/scripts/build-resident-firmware-ui.sh "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-firmware-ui/apps-font.patch "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-firmware-ui/catalog-font.patch "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-firmware-ui/archive-ui-source.py "$DISC_UI_SOURCE/qualification-inputs/"
    python3 /research/stages/resident-firmware-ui/archive-ui-source.py
    make -j2 -C "$DISC_UI_SOURCE" mq_ui CROSS=/stage/sdk/bin/mipsel-linux-muslsf- \
      EXTRA_CFLAGS="-mips32r2 -msoft-float -mnan=2008" \
      SQLITE_FLAGS="-Os -pipe -static -ffunction-sections -fdata-sections -DSQLITE_THREADSAFE=1 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_DEFAULT_MEMSTATUS=0 -DSQLITE_DQS=0 -DSQLITE_OMIT_DEPRECATED \$(REPRO_FLAGS) \$(FP_FLAGS) -mips32r2 -msoft-float -mnan=2008"
    cp "$DISC_UI_SOURCE/mq_ui" /out/mq_ui
    cp "$DISC_UI_SOURCE/mq_ui.manifest" /out/mq_ui.manifest
    /stage/sdk/bin/mipsel-linux-muslsf-readelf -aW /out/mq_ui > /out/mq_ui.elf.txt
    /stage/sdk/bin/mipsel-linux-muslsf-objdump -d /out/mq_ui > /out/mq_ui.disassembly.txt
    sha256sum /out/mq_ui /out/mq_ui.manifest /out/ui-source.tar.gz /out/ui-source.json > /out/SHA256SUMS
  '
