#!/usr/bin/env bash
# Stage only the read-only collector. The caller owns taps, deployment and SSH.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
host=${DISC_HOST:?set DISC_HOST to root@DISC}
control=${DISC_CONTROL:?set DISC_CONTROL to the existing SSH control socket}
[[ $host =~ ^root@[A-Za-z0-9.-]+$ ]] || exit 2
if [[ $# -lt 1 || $# -gt 2 || ! $1 =~ ^(idle|playing|paused|stopped)$ ]]; then
    echo "usage: tools/device/check-player.sh {idle|playing|paused|stopped} [seconds]" >&2
    exit 2
fi
seconds=${2:-10}
[[ $seconds =~ ^([3-9]|[1-9][0-9]|1[01][0-9]|120)$ ]] || { echo 'expected 3 to 120 seconds' >&2; exit 2; }
probe=$root/build/device/catalog-status
sha=$(shasum -a 256 "$probe" | cut -d' ' -f1)
ssh_args=(-T -S "$control" -o BatchMode=yes -o ProxyCommand=false -o ConnectTimeout=5)
ssh "${ssh_args[@]}" -O check "$host" >/dev/null
remote() { ssh "${ssh_args[@]}" "$host" "$@"; }
stage=$(remote 'set -e; umask 077; [ ! -L /tmp ]; grep -q " /tmp tmpfs " /proc/mounts; mktemp -d /tmp/disc-check.XXXXXX')
[[ $stage =~ ^/tmp/disc-check\.[A-Za-z0-9]{6}$ ]] || exit 1
cleanup() {
    remote "rm -f '$stage/catalog-status' && rmdir '$stage'" || { echo 'probe cleanup failed' >&2; exit 1; }
}
trap cleanup EXIT
remote "set -e; umask 077; cd '$stage'; cat > catalog-status
    test \"\$(sha256sum catalog-status | cut -d' ' -f1)\" = '$sha'; chmod 500 catalog-status" < "$probe"
python3 -I -B "$root/tools/device/queue-status/measure.py" --host "$host" --control "$control" \
    --helper "$stage/catalog-status" --expect "$1" --seconds "$seconds"
