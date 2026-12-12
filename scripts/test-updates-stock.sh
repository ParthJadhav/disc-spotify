#!/usr/bin/env bash
# Run updater tests with actual stock OpenSSL/BusyBox under user-mode QEMU.
# Read-only firmware input, no devices, network, binfmt registration or mounts.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
if [[ $# == 2 && $1 == --firmware ]]; then
  [[ -f $2 && ! -L $2 ]] || { echo 'Expected a regular FiiO V2.57 ZIP' >&2; exit 2; }
  firmware=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
  work=$(mktemp -d "$HOME/.disc-upgrade.XXXXXXXX")
  volume=
  cleanup() {
    local result=$?
    rm -f "$work"/{signing.key,public.pem,update.dspu,update.dspu.partial} || result=1
    rmdir "$work" || result=1
    if [[ -n $volume ]]; then docker --context "$DOCKER_CONTEXT" volume rm "$volume" >/dev/null || result=1; fi
    exit "$result"
  }
  trap cleanup EXIT
  volume=$(docker --context "$DOCKER_CONTEXT" volume create)
  docker --context "$DOCKER_CONTEXT" run --rm -i --network none --pull never --memory 1g \
    --cap-drop ALL --security-opt no-new-privileges \
    -v "$volume:/stock" -v "$ROOT:/source:ro" -v "$firmware:/official.zip:ro" \
    -e PYTHONPATH=/source/firmware/image --entrypoint python3 \
    "${DISC_IMAGE_BUILDER:-disc-spotify-image:local}" -B - <<'PY'
from pathlib import Path
import subprocess
import recipe

recipe.verify_firmware(Path('/official.zip'))
stock = '/tmp/stock.squashfs'
recipe.imagebuild.extract_stock_rootfs('/official.zip', stock, '/tmp')
if recipe.imagebuild.validate_stock_rootfs(stock, allow_override=False) != '257':
    raise SystemExit('Expected stock V2.57')
subprocess.run(['unsquashfs', '-no-progress', '-no-xattrs', '-d', '/stock', stock,
                'usr/bin/openssl', 'bin/busybox', 'lib', 'usr/lib'], check=True)
PY
  # Use the release CLI with its normal clean-tree and build-receipt gates.
  # The ephemeral private key never enters the checkout or a container.
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$work/signing.key"
  openssl pkey -in "$work/signing.key" -pubout -out "$work/public.pem"
  "$ROOT/scripts/package-update.sh" --version "$(cat "$ROOT/firmware/VERSION")" --epoch 2 \
    --build "$ROOT/build" --key "$work/signing.key" --public-key "$work/public.pem" --out "$work/update.dspu"
  rm "$work/signing.key"
  chmod 644 "$work/public.pem" "$work/update.dspu"
  STOCK=$volume
  set -- -v "$work/public.pem:/candidate/public.pem:ro" -v "$work/update.dspu:/candidate/update.dspu:ro" \
    --tmpfs /budget:rw,nosuid,nodev,noexec,size=51000000 -e DISC_TEST_USERDATA=/budget \
    -e DISC_TEST_CANDIDATE=/candidate
elif [[ $# == 1 && -d $1 ]]; then
  STOCK=$(cd "$1" && pwd)
  set --
else
  echo "usage: $0 <extracted-stock-rootfs> | --firmware <FiiO V2.57 zip>" >&2
  exit 2
fi
docker --context "$DOCKER_CONTEXT" run --rm --pull never --network none \
  --cap-drop ALL --security-opt no-new-privileges \
  -v "$ROOT:/source:ro" -v "$STOCK:/stock:ro" \
  -v "$SOFT_SDK_VOLUME:/stage:ro" -e CROSS="$SOFT_CROSS" \
  "$@" "$IMAGE" sh -euc '
    printf "#!/bin/sh\nexec /usr/bin/qemu-mipsel -L /stock /stock/usr/bin/openssl \"\$@\"\n" > /tmp/stock-openssl
    printf "#!/bin/sh\nexec /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sha256sum \"\$@\"\n" > /tmp/stock-sha256sum
    chmod 700 /tmp/stock-openssl /tmp/stock-sha256sum
    version=$(/tmp/stock-openssl version)
    case "$version" in "OpenSSL 1.1.1f "*) printf "%s\n" "$version";; *) echo "unexpected stock OpenSSL: $version" >&2; exit 1;; esac
    export DISC_TEST_OPENSSL=/tmp/stock-openssl DISC_TEST_SHA256SUM=/tmp/stock-sha256sum
    export DISC_TEST_CC="${CROSS}gcc" DISC_TEST_QEMU=/usr/bin/qemu-mipsel
    python3 -m unittest discover -s /source/firmware/tests -p test_updates.py -v
    /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sh -n /source/firmware/init/S97diskos_install
    /usr/bin/qemu-mipsel -L /stock /stock/bin/busybox sh -n /source/firmware/init/S99disc_spotify
    /usr/bin/qemu-mipsel /source/build/updater/disc-update usage && exit 1
    test "$?" = 2
  '
