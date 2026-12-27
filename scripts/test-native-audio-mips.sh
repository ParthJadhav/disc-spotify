#!/usr/bin/env bash
# One offline pass by default. --device repeats only the synthetic transfer
# cases on a developer DISC, without replacing or connecting to the player.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"

case "$#:$*" in
  0:) ;;
  1:--device)
    [[ ${DISC_HOST:-} =~ ^root@[A-Za-z0-9.-]+$ && -n ${DISC_CONTROL:-} ]] ||
      { echo "Set DISC_HOST and DISC_CONTROL to the authenticated DISC" >&2; exit 2; }
    ssh_args=(-T -S "$DISC_CONTROL" -o BatchMode=yes -o ProxyCommand=false -o ConnectTimeout=5)
    ssh "${ssh_args[@]}" -O check "$DISC_HOST"
    ;;
  *) echo "usage: $0 [--device]" >&2; exit 2 ;;
esac

out=$ROOT/build/mips-audio-check
mkdir -p "$out"
if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then fetch_crate native "$out"; fi
# Keep the test harness out of the shipping build. Include the service package
# for the vendored TLS dependency used for cross compilation. Cargo's JSON
# identifies this invocation's executable even with stale files in target/.
run_mips_builder native "$out" sh -euc "$(cat <<'BUILD'
cargo test --offline --locked --release --no-run --lib -p disc-resident-service -p librespot-audio \
  -Z panic-abort-tests -Z json-target-spec -Z build-std=std,panic_abort,test \
  --target /tmp/disc-target/$TARGET_NAME.json --message-format=json-render-diagnostics > /out/artifacts.jsonl
python3 - <<'PY'
import json
import shutil

with open("/out/artifacts.jsonl") as lines:
    binary, = (a["executable"] for a in map(json.loads, lines)
               if a["reason"] == "compiler-artifact" and a.get("executable")
               and a["target"]["name"] == "librespot_audio" and a["profile"]["test"])
shutil.copy(binary, "/out/disc-audio-fixtures")
PY
/stage/sdk/bin/$SDK_TRIPLE-strip --strip-all /out/disc-audio-fixtures
python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" /out/disc-audio-fixtures
BUILD
)"
binary=$out/disc-audio-fixtures
sha=$(shasum -a 256 "$binary" | cut -d' ' -f1)
echo "MIPS audio fixture $sha"
filter=fetch::receive::tests::interrupted_audio_

# Under QEMU the test binary cannot exec a second MIPS process. Run the
# scratch isolation case separately, in the same fresh state as its child.
docker --context "$DOCKER_CONTEXT" run --rm --network none --cpus 1 \
  --memory 128m --memory-swap 128m --pids-limit 64 --cap-drop ALL \
  --security-opt no-new-privileges:true -e RUSTC_BOOTSTRAP=1 -v "$binary:/tests:ro" "$IMAGE" sh -euc '
    epoch=scratch::tests::recovery_epochs_reuse_scratch
    set -- qemu-mipsel -cpu P5600 /tests --test-threads=1 -Z unstable-options --force-run-in-process
    timeout -k 3 90 "$@" --skip "$epoch"
    DISC_SCRATCH_EPOCH_TEST=1 timeout -k 3 15 "$@" --exact "$epoch"
  '
[[ ${1:-} == --device ]] || exit 0

# One session owns the directory through cleanup, even on a partial upload.
# The DISC has no timeout command. Keep the test process bounded on-device.
remote=$(cat <<'REMOTE'
set -eu
umask 077
ulimit -c 0
[ ! -L /tmp ] && grep -q ' /tmp tmpfs ' /proc/mounts || exit 3
awk '/^MemAvailable:/ && $2 >= 28000 {ok=1} END {exit !ok}' /proc/meminfo
df -k /tmp | awk '$NF == "/tmp" && $4 >= 16000 {ok=1} END {exit !ok}'
d=$(mktemp -d /tmp/disc-fetch.XXXXXX)
pid=
cleanup() {
    if [ -n "$pid" ] && [ "$(readlink "/proc/$pid/exe")" = "$d/run" ]; then
        kill -TERM "$pid" 2>/dev/null || :
    fi
    rm -f "$d/run"
    rmdir "$d"
}
trap cleanup EXIT
trap 'exit 4' INT HUP TERM
gzip -dc > "$d/run"
test "$(sha256sum "$d/run" | cut -d' ' -f1)" = "$sha"
chmod 500 "$d/run"
TMPDIR="$d" RUSTC_BOOTSTRAP=1 "$d/run" --test-threads=1 -Z unstable-options --force-run-in-process "$filter" &
pid=$!
n=0
while kill -0 "$pid" 2>/dev/null; do
    [ "$n" -lt 45 ] || exit 5
    sleep 1
    n=$((n+1))
done
wait "$pid"
pid=
REMOTE
)
result=$(gzip -1c < "$binary" | ssh "${ssh_args[@]}" "$DISC_HOST" "sha=$sha; filter=$filter; $remote") ||
  { printf '%s\n' "$result" >&2; exit 1; }
printf '%s\n' "$result"
# libtest exits successfully with zero matches. Require all seven scenarios.
count=$(grep -c "^test $filter.* \.\.\. ok$" <<<"$result" || :)
[[ $count -ge 7 ]] || { echo "Missing interrupted audio cases" >&2; exit 1; }
