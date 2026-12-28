#!/usr/bin/env bash
# All synthetic Linux native fixtures, trust tests, helper self-check and volume tests.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"
OUT=${1:-$ROOT/build/native-tests}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then
  fetch_crate native "$OUT"
  fetch_crate helper "$OUT"
fi
# The pressure tests use the container task limit to reproduce thread refusal.
docker_run --network none --cap-drop ALL --security-opt no-new-privileges:true \
  --ipc=private --sysctl fs.mqueue.msg_max=32 --tmpfs /emu:rw,mode=0700 \
  --pids-limit 64 -e DISC_TEST_THREAD_LIMIT=1 \
  -v "$OUT:/out" \
  -e CARGO_PROFILE_DEV_DEBUG=0 -e CARGO_PROFILE_TEST_DEBUG=0 \
  -e CARGO_BUILD_JOBS=2 "$IMAGE" sh -euc '
    # Without DAC_OVERRIDE the container cannot write a Linux runner-owned
    # bind mount. Keep the cache when usable, otherwise build on the disposable
    # filesystem. The host tee below always owns the log.
    export CARGO_TARGET_DIR=/out/target
    if ! mkdir -p "$CARGO_TARGET_DIR" 2>/dev/null || [ ! -w "$CARGO_TARGET_DIR" ]; then
      CARGO_TARGET_DIR=$(mktemp -d)
    fi
    cd /source/native
    cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test -- --test-threads=1
    # Include the service to retain its vendored OpenSSL feature unification.
    cargo test --offline --locked -p disc-resident-service -p librespot-audio --features offline-native-catalog-test --lib -- --test-threads=1
    # Include session limits, HTTP reuse, decoder buffers, structural EOF and seek tests.
    cargo test --offline --locked -p disc-resident-service -p librespot-core -p librespot-playback -p symphonia-format-ogg --features offline-native-catalog-test --lib -- --test-threads=1
    cargo test --offline --locked -p disc-trust -- --test-threads=1
    # Exercise the real entrypoints without cfg(test) or access to a network.
    # Only synthetic state in the disposable container, never a host vault.
    cargo build --offline --locked -p disc-resident-service --features qualification
    for mode in entropy-ready service-config; do
      timeout -k 5 90 "$CARGO_TARGET_DIR/debug/disc-resident-service" --fixture-"$mode"
    done
    mkdir -m 700 /private /vault /scratch
    # Verify the shipped C parser and request builder against the service actor.
    cc -O1 -D_GNU_SOURCE -I/source/ui /source/scripts/test-native-paging.c /source/ui/catalog_ipc.c -o /private/paging-client
    ui_out=$(mktemp -d)
    make -C /source/ui/tests/spotify -j2 OUT="$ui_out" "$ui_out/catalog_touch_test"
    mv "$ui_out/catalog_touch_test" /private/catalog_touch_test
    # Exercise the same capability flags as S99disc_spotify, including the
    # queue read that follows STATUS while the user scrolls.
    DISC_SPOTIFY_QUEUE=1 DISC_SPOTIFY_ART=1 \
      timeout -k 5 90 cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test \
      --bin disc-resident-service -- --ignored --exact enrollment::paging_fixtures::catalog_client_round_trip > /private/paging.log || {
        cat /private/paging.log
        exit 1
      }
    cat /private/paging.log
    grep -Fq "test result: ok. 1 passed;" /private/paging.log
    rm /private/paging-client /private/catalog_touch_test /private/paging.log
    for mode in logout-state catalog-paging session-recovery playback native-adapter; do
      timeout -k 5 90 "$CARGO_TARGET_DIR/debug/disc-resident-service" --fixture-"$mode"
    done
    # Leave the normal executable in the build directory after qualification.
    cargo build --offline --locked -p disc-resident-service
    cc -O1 -D_GNU_SOURCE -I/source/ui /source/scripts/test-native-logout.c /source/ui/catalog_ipc.c -o /tmp/logout-client
    python3 -I -B /source/scripts/test-native-modes.py --logout-client /tmp/logout-client "$CARGO_TARGET_DIR/debug/disc-resident-service"
    cd /source/helper
    cargo test --offline --locked -- --test-threads=1
    cargo build --offline --locked
    "$CARGO_TARGET_DIR/debug/disc-audio" --self-check
    cc -std=gnu11 -Wall -Wextra -Werror -O2 /source/scripts/test-managed-audio.c -o /tmp/launch -lrt
    timeout -k 2 20 python3 -I -B /source/scripts/test-managed-audio.py --cold "$CARGO_TARGET_DIR/debug/disc-audio"
    python3 tests/test_volume.py
  ' 2>&1 | tee "$OUT/tests.log"
