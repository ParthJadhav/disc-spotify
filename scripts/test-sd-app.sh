#!/usr/bin/env bash
# Offline check of the actual ZIP. The DISC's dynamic loader and libc are private
# test inputs. Only these two files enter the disposable container.
set -euo pipefail
source "$(dirname "$0")/docker-common.sh"
runtime=${1:?usage: scripts/test-sd-app.sh DISC_SYSROOT [SD_ZIP]}
zip=${2:-$ROOT/dist/riffnook-sd-preview.zip}
[[ -f "$zip" ]] || { echo 'Build the microSD ZIP first' >&2; exit 1; }
loader=$(realpath "$runtime/lib/ld-linux-mipsn8.so.1")
libc=$(realpath "$runtime/lib/libc.so.6")
docker --context "$DOCKER_CONTEXT" run --rm -i --init --network none --cap-drop ALL \
    --tmpfs /run:exec,mode=0755 --tmpfs /usr/data:mode=0700 \
    -v "$loader:/runtime/lib/ld-linux-mipsn8.so.1:ro" -v "$libc:/runtime/lib/libc.so.6:ro" \
    -v "$(realpath "$zip"):/app.zip:ro" "$IMAGE" timeout -k 2 30 sh -eu <<'TEST'
umask 077
mkdir -p /run/disc-spotify/scratch /usr/data/disc-spotify/vault
cd /run/disc-spotify
python3 - <<'PY'
from pathlib import Path
from zipfile import ZipFile
with ZipFile('/app.zip') as z:
    for name in ('disc-resident-service', 'disc-audio', 'libdisc_hw.so.1', 'libtinyalsa.so.1'):
        Path(name).write_bytes(z.read('apps/riffnook/' + name))
        Path(name).chmod(0o700)
PY
# The service directly execs its helper through a held fd. This bridge keeps
# the parent/child relationship and stdio intact without global binfmt setup.
cat >/tmp/runner.c <<'C'
#include <unistd.h>
int main(void) {
    execl("/usr/bin/qemu-mipsel", "qemu-mipsel", "-L", "/runtime", "-cpu", "74Kf",
          "/run/disc-spotify/disc-audio", (char *)0);
    return 127;
}
C
cc /tmp/runner.c -o run-audio
chmod 700 run-audio
for pass in 1 2; do
    qemu-mipsel -cpu P5600 ./disc-resident-service --resident-service \
        --manage-audio-helper --audio-helper /run/disc-spotify/run-audio >service.log 2>&1 &
    pid=$!
    python3 - <<'PY'
import json, socket, time
from pathlib import Path
base = Path('/usr/data/disc-spotify')
deadline = time.monotonic() + 7
while not all((base / f'{name}.sock').is_socket() for name in ('catalog', 'audio')):
    if time.monotonic() > deadline:
        raise SystemExit('Missing catalog or audio socket')
    time.sleep(.05)
for version in (7, 8):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(base / 'catalog.sock'))
        client.sendall(json.dumps({'v': version, 'command': 'info'}).encode() + b'\n')
        reply = json.loads(client.makefile('rb').readline(32768))
        if not reply['ok'] or reply['v'] != version or reply['info']['backend'] != 'native':
            raise SystemExit('Unexpected catalog INFO response')
PY
    kill -TERM "$pid"
    wait "$pid" || { cat service.log >&2; exit 1; }
    test ! -e /usr/data/disc-spotify/catalog.sock
    test ! -e /usr/data/disc-spotify/audio.sock
    echo "Pass $pass: MIPS service and SDK audio helper, catalog INFO, clean exit"
done
TEST
