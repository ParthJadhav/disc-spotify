#!/usr/bin/env bash
# Run updater tests with actual stock OpenSSL/BusyBox under user-mode QEMU.
# Read-only host rootfs input, no devices, network, binfmt registration or mounts.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
[[ $# == 1 ]] || { echo "usage: $0 /absolute/path/to/extracted-stock-rootfs" >&2; exit 2; }
STOCK=$(cd "$1" && pwd)
docker --context "${DOCKER_CONTEXT:-colima-disc-browser}" run --rm --network none \
  --cap-drop ALL --security-opt no-new-privileges \
  -v "$ROOT:/source:ro" -v "$STOCK:/stock:ro" \
  -v "${DISC_SDK_VOLUME:-disc-softfloat-sdk}:/stage:ro" \
  "${DISC_BUILD_IMAGE:-disc-devkit:phone-auth}" sh -euc '
    printf "#!/bin/sh\nexec /usr/bin/qemu-mipsel -L /stock /stock/usr/bin/openssl \"\$@\"\n" > /tmp/stock-openssl
    printf "#!/bin/sh\nexec /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sha256sum \"\$@\"\n" > /tmp/stock-sha256sum
    chmod 700 /tmp/stock-openssl /tmp/stock-sha256sum
    version=$(/tmp/stock-openssl version)
    case "$version" in "OpenSSL 1.1.1f "*) printf "%s\n" "$version";; *) echo "unexpected stock OpenSSL: $version" >&2; exit 1;; esac
    export DISC_TEST_OPENSSL=/tmp/stock-openssl DISC_TEST_SHA256SUM=/tmp/stock-sha256sum
    export DISC_TEST_CC=/stage/sdk/bin/mipsel-linux-muslsf-gcc DISC_TEST_QEMU=/usr/bin/qemu-mipsel
    python3 -m unittest discover -s /source/firmware/tests -p test_updates.py -v
    /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sh -n /source/firmware/init/S97diskos_install
    /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sh -n /source/firmware/init/S99disc_spotify
    /usr/bin/qemu-mipsel /source/build/updater/disc-update usage && exit 1
    test "$?" = 2
  '
