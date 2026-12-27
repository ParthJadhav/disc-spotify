"""Check a stable DISC playback window over an authenticated SSH master. Read only."""
import argparse
import json
import math
from pathlib import Path
import re
import shlex
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from catalog_status import project

ROLES = ("ui", "native", "audio", "player")
# One SSH exchange per window. Read the target's monotonic clock, not the
# laptop's wall clock or Wi-Fi round-trip time. No target files are created.
SAMPLE = rb"""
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
    if not all(role in processes for role in ROLES):
        raise CheckFailed("missing_process")
    return boot, ticks, cores, available, processes


def evaluate(raw, expected, seconds):
    lines = iter(raw.splitlines(keepends=True))
    boot, ticks, cores, _, before = resources(lines)
    queue = project(next(lines), queue_status=True)["queue"]
    active = expected in ("playing", "paused")
    if (not queue["enabled"] or queue["pending"] or queue["error"] or queue["current_present"] != active
            or (active and not queue["generation"])):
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
        if active and player["generation"] != queue["generation"]:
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
    if project(next(lines), queue_status=True)["queue"] != queue:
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


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", required=True)
    p.add_argument("--control", required=True)
    p.add_argument("--helper", required=True)
    p.add_argument("--expect", choices=("idle", "playing", "paused", "stopped"), required=True)
    p.add_argument("--seconds", type=int, default=10)
    a = p.parse_args()
    if not 3 <= a.seconds <= 120:
        p.error("expected 3 to 120 seconds")
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", a.host):
        p.error("expected root@host")
    if not re.fullmatch(r"/tmp/[a-zA-Z0-9_./-]+", a.helper) or ".." in a.helper:
        p.error("expected temporary helper path")
    ssh = ["ssh", "-T", "-S", a.control, "-o", "BatchMode=yes", "-o", "ProxyCommand=false",
           "-o", "ConnectTimeout=5", a.host, shlex.join(["sh", "-s", "--", a.helper, str(a.seconds)])]
    result = {"event": "disc_player_window_v1", "expect": a.expect, "success": False, "read_only": True}
    try:
        proc = subprocess.run(ssh, input=SAMPLE, capture_output=True, timeout=2 * a.seconds + 12)
        if proc.returncode or proc.stderr:
            raise CheckFailed("remote_failure")
        result.update(evaluate(proc.stdout, a.expect, a.seconds))
        result["success"] = True
    except CheckFailed as exc:
        result["reason"] = str(exc)
    except (OSError, subprocess.SubprocessError, RecursionError, StopIteration, ValueError, OverflowError):
        result["reason"] = "observation_failed"
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
