#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
task_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
build_name=${DISC_RECOVERY_UI_BUILD_NAME:-disc-resident-session-recovery-ui-compiler-1}
case "$build_name" in disc-resident-session-recovery-ui-compiler-*) ;; *) exit 1;; esac
build_number=${build_name#disc-resident-session-recovery-ui-compiler-}
case "$build_number" in ''|*[!0-9]*) exit 1;; esac
out="$task_root/evidence/resident-session-recovery-ui/ui-$build_number"
test ! -e "$out"
mkdir -p "$out"
exec docker --context colima-disc-browser run --name "$build_name" \
  --user 0:0 --label disc.qualification=resident-session-recovery-ui --label "disc.phase=compiler-$build_number" \
  --read-only --network none --cap-drop ALL --security-opt no-new-privileges \
  --ulimit core=0 --memory 1g --memory-swap 1g --pids-limit 128 --log-driver none \
  --restart no --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=700 \
  --mount type=volume,source=disc-softfloat-sdk,destination=/stage,readonly \
  --mount type=volume,source=disc-resident-session-recovery-ui-build,destination=/native \
  --mount "type=bind,source=$task_root,destination=/research,readonly" \
  --mount "type=bind,source=$out,destination=/out" \
  -e "DISC_UI_SOURCE=/native/ui-$build_number" \
  sha256:16305cc3fad13925f6cbc1ddf87e9fd4197102f30c3d72220a15baf16d9ebf2d sh -ec '
    echo "2fc4fcd7d3bb374dd852c9b74645ff5de3b0ac3045b6c4c09916c3fb7d2e24d2  /research/evidence/resident-firmware-ui/ui/ui-source.tar.gz" | sha256sum -c -
    echo "787491ed6e821900c0abcee9ed591133b6be8a5371876a3c9fb26fc2893cb990  /research/stages/resident-playback-interrupts/playback-headless.c" | sha256sum -c -
    test ! -e "$DISC_UI_SOURCE"
    mkdir "$DISC_UI_SOURCE"
    tar -xzf /research/evidence/resident-firmware-ui/ui/ui-source.tar.gz -C "$DISC_UI_SOURCE"
    cp /research/stages/resident-session-recovery-ui/ui/* "$DISC_UI_SOURCE/"
    cp /research/scripts/build-resident-session-recovery-ui.sh "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-session-recovery-ui/recovery-ui-fixtures.c "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-session-recovery-ui/headless-ui.mk "$DISC_UI_SOURCE/qualification-inputs/"
    cp /research/stages/resident-session-recovery-ui/source-inputs.json "$DISC_UI_SOURCE/qualification-inputs/recovery-source-inputs.json"
    cp /research/stages/resident-playback-interrupts/playback-headless.c "$DISC_UI_SOURCE/qualification-inputs/parent-playback-headless.c"
    cp /research/stages/resident-session-recovery-ui/archive-ui-source.py "$DISC_UI_SOURCE/qualification-inputs/archive-ui-source.py"
    python3 /research/stages/resident-session-recovery-ui/archive-ui-source.py
    make -j2 -C "$DISC_UI_SOURCE" mq_ui CROSS=/stage/sdk/bin/mipsel-linux-muslsf- \
      EXTRA_CFLAGS="-mips32r2 -msoft-float -mnan=2008" \
      SQLITE_FLAGS="-Os -pipe -static -ffunction-sections -fdata-sections -DSQLITE_THREADSAFE=1 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_DEFAULT_MEMSTATUS=0 -DSQLITE_DQS=0 -DSQLITE_OMIT_DEPRECATED \$(REPRO_FLAGS) \$(FP_FLAGS) -mips32r2 -msoft-float -mnan=2008"
    make -j2 -f "$DISC_UI_SOURCE/qualification-inputs/headless-ui.mk" UI="$DISC_UI_SOURCE" OUT="$DISC_UI_SOURCE-fixture" \
      TEST="$DISC_UI_SOURCE/qualification-inputs/recovery-ui-fixtures.c" CC=/stage/sdk/bin/mipsel-linux-muslsf-gcc \
      EXTRA_CFLAGS="-static -mips32r2 -msoft-float -mnan=2008"
    cp "$DISC_UI_SOURCE/mq_ui" /out/mq_ui
    cp "$DISC_UI_SOURCE/mq_ui.manifest" /out/mq_ui.manifest
    cp "$DISC_UI_SOURCE-fixture/spotify-headless" /out/recovery-ui-fixtures
    for binary in mq_ui recovery-ui-fixtures; do
      /stage/sdk/bin/mipsel-linux-muslsf-readelf -aW /out/$binary > /out/$binary.elf.txt
      /stage/sdk/bin/mipsel-linux-muslsf-objdump -d /out/$binary > /out/$binary.disassembly.txt
    done
    sha256sum /out/mq_ui /out/mq_ui.manifest /out/recovery-ui-fixtures /out/ui-source.tar.gz /out/ui-source.json > /out/SHA256SUMS
  '
