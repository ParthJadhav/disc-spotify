"""Observe a DISC over SSH. Playback controls require explicit --resume-paused."""
import argparse
import hashlib
import os
import json
import math
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "queue-status"))
from catalog_status import project

ROLES = ("ui", "native", "audio", "player")
# One SSH exchange per window. Read the target's monotonic clock, not the
# laptop's wall clock or Wi-Fi round-trip time. The probe is already unlinked.
SAMPLE = r"""
set -eu
resources() {
    boot=$(tr -d '-' < /proc/sys/kernel/random/boot_id)
    awk -v boot="$boot" '
      /^cpu / {for (i=2;i<=9;i++) ticks+=$i}
      /^cpu[0-9]+ / {cores++}
      /^MemAvailable:/ {printf "%s %.0f %d %d\n",boot,ticks,cores,$2}
    ' /proc/stat /proc/meminfo
    for p in /proc/[0-9]*; do
        exe=$(readlink "$p/exe" 2>/dev/null) || continue
        case "$exe" in
          /usr/data/mq_ui) role=ui;;
          */disc-resident-service) role=native;;
          */disc-audio)
            role=audio
            if tr '\000' '\n' < "$p/cmdline" | grep -Fxq -- --dacp-publish; then role=publisher; fi;;
          /usr/bin/mq_player) role=player;;
          *) continue;;
        esac
        awk -v role="$role" '
          NR==1 {pid=$1; sub(/^.*\) /,""); start=$20; cpu=$12+$13}
          /^VmRSS:/ {printf "%s %d %.0f %.0f %d\n",role,pid,start,cpu,$2}
        ' "$p/stat" "$p/status"
    done
    echo end
}
resources
"$1" --queue-status
i=0
while :; do
    cut -d' ' -f1 /proc/uptime
    "$1"
    [ "$i" -lt "$2" ] || break
    sleep 1
    i=$((i+1))
done
"$1" --queue-status
resources
"""


class CheckFailed(ValueError):
    """Fixed diagnostic labels only. Never include remote output."""


def resources(lines):
    boot, ticks, cores, available = next(lines).split()
    ticks, cores, available = int(ticks), int(cores), int(available)
    if not re.fullmatch(rb"[0-9a-f]{32}", boot) or ticks <= 0 or cores <= 0 or available < 0:
        raise CheckFailed("invalid_system_sample")
    processes = {}
    for line in lines:
        if line == b"end\n":
            break
        role, pid, start, cpu, rss = line.split()
        role = role.decode("ascii")
        pid, start, cpu, rss = map(int, (pid, start, cpu, rss))
        if role not in (*ROLES, "publisher") or role in processes or min(pid, start, rss) <= 0 or cpu < 0:
            raise CheckFailed("invalid_process_sample")
        processes[role] = (pid, start, cpu, rss)
    else:
        raise CheckFailed("incomplete_sample")
    if not all(role in processes for role in ROLES):
        raise CheckFailed("missing_process")
    return boot, ticks, cores, available, processes


def evaluate(raw, expected, seconds):
    lines = iter(raw.splitlines(keepends=True))
    boot, ticks, cores, _, before = resources(lines)
    first = next(lines)
    queue = project(first, queue_status=True)["queue"]
    active = expected in ("playing", "paused")
    if (not queue["enabled"] or queue["pending"] or queue["error"] or
            (active and not queue["current_present"]) or (expected == "idle" and queue["current_present"]) or
            (expected == "stopped" and queue["auto_enabled"]) or
            (queue["current_present"] and not queue["generation"])):
        raise CheckFailed("queue_not_ready")
    samples = []
    for _ in range(seconds + 1):
        now = float(next(lines))
        status = project(next(lines), require_ready=True)
        state, player = status["state"], status["playback"]
        if state["busy"] or not state["grant_present"] or state["load_queued"]:
            raise CheckFailed("service_not_ready")
        if (player["phase"] != expected or player["failed"] or player["control_pending"]
                or player["load_pending"] or player["sink_running"] != (expected == "playing")):
            raise CheckFailed("unexpected_playback")
        if queue["current_present"] and player["generation"] != queue["generation"]:
            raise CheckFailed("queue_playback_mismatch")
        if not math.isfinite(now) or now < 0:
            raise CheckFailed("invalid_uptime")
        current = (now, player["pcm_samples"], player["pcm_nonzero"], player["generation"])
        if samples:
            old = samples[-1]
            if not 0.95 <= now - old[0] <= 2 or old[3] != current[3]:
                raise CheckFailed("discontinuous_window")
            if expected == "playing":
                if current[1] <= old[1] or current[2] < old[2]:
                    raise CheckFailed("pcm_stalled")
            elif current[1:3] != old[1:3]:
                raise CheckFailed("unexpected_pcm")
        samples.append(current)
    # Compare the full validated replies privately. Settings and instance
    # changes do not necessarily advance either generation or epoch.
    last = next(lines)
    project(last, queue_status=True)
    if json.loads(first) != json.loads(last):
        raise CheckFailed("queue_changed")
    end_boot, end_ticks, end_cores, available, after = resources(lines)
    if next(lines, None) is not None or boot != end_boot or cores != end_cores or end_ticks <= ticks:
        raise CheckFailed("invalid_window")
    cpu = {}
    if before.keys() != after.keys():
        raise CheckFailed("process_changed")
    for role in before:
        if before[role][:2] != after[role][:2] or after[role][2] < before[role][2]:
            raise CheckFailed("process_changed")
        cpu[role] = round(100 * cores * (after[role][2] - before[role][2]) / (end_ticks - ticks), 2)
    duration = samples[-1][0] - samples[0][0]
    pcm_delta = samples[-1][1] - samples[0][1]
    if expected == "playing" and not 0.90 <= pcm_delta / (88200 * duration) <= 1.10:
        raise CheckFailed("pcm_rate")
    return {"seconds": round(duration, 2), "samples": len(samples), "pcm_delta": pcm_delta,
            "nonzero_delta": samples[-1][2] - samples[0][2], "cpu_percent_one_core": cpu,
            "rss_kib": {role: after[role][3] for role in after}, "available_kib": available}


def remote_command(probe, seconds, mode):
    # Keep a descriptor to the verified file. Linux can execute it repeatedly
    # through procfs after unlink, even if SSH dies in the middle of a window.
    digest = hashlib.sha256(probe).hexdigest()
    prepare = r"""
set -eu
umask 077
[ ! -L /tmp ]
grep -q " /tmp tmpfs " /proc/mounts
stage=$(mktemp -d /tmp/disc-check.XXXXXX)
cleanup() {
    rm -f "$stage/probe" && rmdir "$stage"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
cat > "$stage/probe"
test "$(sha256sum "$stage/probe" | cut -d' ' -f1)" = "$1"
chmod 500 "$stage/probe"
exec 9< "$stage/probe"
cleanup || exit 1
trap - EXIT HUP INT TERM
set -- /proc/self/fd/9 "$2"
"""
    action = {None: SAMPLE, "cycle": 'exec "$1" --resume-paused "$2"',
              "advance": 'exec "$1" --advance-paused "$2"'}[mode]
    return shlex.join(["sh", "-c", prepare + action, "disc-check", digest, str(seconds)])


def run_probe(host, control, seconds, *, mode=None):
    name = "exercise-player" if mode else "catalog-status"
    probe = (HERE.parents[1] / "build/device" / name).read_bytes()
    ssh = ["ssh", "-T", "-S", control, "-o", "BatchMode=yes", "-o", "ProxyCommand=false",
           "-o", "ConnectTimeout=5"]
    check = subprocess.run([*ssh, "-O", "check", host], input=b"", capture_output=True, timeout=8)
    if check.returncode:
        raise CheckFailed("master_unavailable")

    def interrupt(signum, frame):
        raise CheckFailed("interrupted")

    previous = signal.signal(signal.SIGTERM, interrupt)
    try:
        timeout = {None: 2 * seconds + 12, "cycle": seconds + 40, "advance": seconds + 330}[mode]
        proc = subprocess.run([*ssh, host, remote_command(probe, seconds, mode)], input=probe,
                              capture_output=True, timeout=timeout)
    finally:
        signal.signal(signal.SIGTERM, previous)
    if proc.returncode:
        if mode and proc.returncode == 1:
            reasons = {b"refused\n": "refused", b"paused\n": "failed_paused",
                       b"unconfirmed\n": "pause_unconfirmed"}
            raise CheckFailed(reasons.get(proc.stdout, "remote_failure"))
        raise CheckFailed("ssh_failed" if proc.returncode == 255 else "remote_failure")
    return proc.stdout


def observe(host, control, expected, seconds):
    return evaluate(run_probe(host, control, seconds), expected, seconds)


def exercise(host, control, seconds, mode):
    raw = run_probe(host, control, seconds, mode=mode)
    match = re.fullmatch(rb"ok ([0-9]{1,5}) ([0-9]{1,8})\n", raw)
    if not match:
        raise CheckFailed("invalid_" + mode)
    elapsed, delta = map(int, match.groups())
    if (not seconds * 1000 <= elapsed < seconds * 1000 + 2000 or
            not 0.90 <= delta / (88200 * elapsed / 1000) <= 1.10):
        raise CheckFailed("invalid_" + mode)
    return {"seconds": elapsed / 1000, "pcm_delta": delta, "paused": True}


def main():
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    p.add_argument("expect", choices=("idle", "playing", "paused", "stopped", "cycle", "advance"))
    p.add_argument("seconds", type=int, nargs="?", default=10)
    p.add_argument("--resume-paused", action="store_true",
                   help="cycle pauses the same track, advance pauses its immediate queue successor")
    a = p.parse_args()
    if (a.expect in ("cycle", "advance")) != a.resume_paused:
        p.error("use --resume-paused only and always with cycle or advance")
    if a.expect == "advance" and not 3 <= a.seconds <= 10:
        p.error("advance requires 3 to 10 seconds")
    if a.expect == "cycle" and not 3 <= a.seconds <= 60:
        p.error("cycle requires 3 to 60 seconds")
    if not 3 <= a.seconds <= 120:
        p.error("expected 3 to 120 seconds")
    host, control = os.environ.get("DISC_HOST", ""), os.environ.get("DISC_CONTROL", "")
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", host) or not control:
        p.error("set DISC_HOST to root@host and DISC_CONTROL to the matching SSH master")
    result = {"event": "disc_player_window_v1", "expect": a.expect, "success": False}
    try:
        if a.resume_paused:
            result["event"] = f"disc_player_{a.expect}_v1"
            result.update(exercise(host, control, a.seconds, a.expect))
        else:
            result.update(observe(host, control, a.expect, a.seconds))
        result["success"] = True
    except CheckFailed as exc:
        result["reason"] = str(exc)
    except (OSError, subprocess.SubprocessError, RecursionError, StopIteration, ValueError, OverflowError):
        result["reason"] = "observation_failed"
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
