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
docker_run --network none --cap-drop ALL --security-opt no-new-privileges:true \
  -v "$OUT:/out" -e CARGO_TARGET_DIR=/out/target \
  -e CARGO_PROFILE_DEV_DEBUG=0 -e CARGO_PROFILE_TEST_DEBUG=0 \
  -e CARGO_BUILD_JOBS=2 "$IMAGE" sh -euc '
    cd /source/native
    cargo test --offline --locked -p disc-resident-service --features offline-native-catalog-test -- --test-threads=1
    # Include the service to retain its vendored OpenSSL feature unification.
    cargo test --offline --locked -p disc-resident-service -p librespot-audio --features offline-native-catalog-test scratch::tests -- --test-threads=1
    cargo test --offline --locked -p disc-trust -- --test-threads=1
    cd /source/helper
    cargo test --offline --locked -- --test-threads=1
    cargo build --offline --locked
    /out/target/debug/disc-audio --self-check
    python3 tests/test_volume.py
  ' 2>&1 | tee "$OUT/tests.log"
