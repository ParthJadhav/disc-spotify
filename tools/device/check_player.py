"""Observe a DISC over SSH. Start, qualify, cycle and advance play audio."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys
import time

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


def playback_sample(lines, expected, queue):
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
    return now, player


def check_progress(previous, current, playing):
    then, older = previous
    now, newer = current
    if not 0.95 <= now - then <= 2 or older["generation"] != newer["generation"]:
        raise CheckFailed("discontinuous_window")
    if playing:
        if newer["pcm_samples"] <= older["pcm_samples"] or newer["pcm_nonzero"] < older["pcm_nonzero"]:
            raise CheckFailed("pcm_stalled")
    elif newer["pcm_samples"] != older["pcm_samples"] or newer["pcm_nonzero"] != older["pcm_nonzero"]:
        raise CheckFailed("unexpected_pcm")


def cpu_usage(before, after, cores, elapsed_ticks):
    cpu = {}
    if before.keys() != after.keys():
        raise CheckFailed("process_changed")
    for role in before:
        pid, started, ticks, _ = before[role]
        current_pid, current_start, current_ticks, _ = after[role]
        if (pid, started) != (current_pid, current_start) or current_ticks < ticks:
            raise CheckFailed("process_changed")
        cpu[role] = round(100 * cores * (current_ticks - ticks) / elapsed_ticks, 2)
    return cpu


def evaluate(raw, expected, seconds, *, selection=None, watch=None):
    lines = iter(raw.splitlines(keepends=True))
    boot, ticks, cores, _, before = resources(lines)
    first = next(lines)
    queue = project(first, queue_status=True)["queue"]
    if selection is not None and (queue["kind"] != "radio" or
            (json.loads(first)["queue"]["instance_id"], queue["generation"], queue["epoch"]) != selection):
        raise CheckFailed("selection_changed")
    active = expected in ("playing", "paused")
    if (not queue["enabled"] or queue["pending"] or queue["error"] or
            (active and not queue["current_present"]) or (expected == "idle" and queue["current_present"]) or
            (expected == "stopped" and queue["auto_enabled"]) or
            (queue["current_present"] and not queue["generation"])):
        raise CheckFailed("queue_not_ready")
    first_sample = last_sample = playback_sample(lines, expected, queue)
    for _ in range(seconds):
        current = playback_sample(lines, expected, queue)
        check_progress(last_sample, current, expected == "playing")
        last_sample = current
    # Compare the full validated replies privately. Settings and instance
    # changes do not necessarily advance either generation or epoch.
    last = next(lines)
    project(last, queue_status=True)
    if json.loads(first) != json.loads(last):
        raise CheckFailed("queue_changed")
    end_boot, end_ticks, end_cores, available, after = resources(lines)
    if next(lines, None) is not None or boot != end_boot or cores != end_cores or end_ticks <= ticks:
        raise CheckFailed("invalid_window")
    cpu = cpu_usage(before, after, cores, end_ticks - ticks)
    started, initial = first_sample
    ended, final = last_sample
    duration = ended - started
    pcm_delta = final["pcm_samples"] - initial["pcm_samples"]
    if expected == "playing" and not 0.90 <= pcm_delta / (88200 * duration) <= 1.10:
        raise CheckFailed("pcm_rate")
    if watch is not None:
        # Only the running controller needs these PID/start tick pairs.
        # Do not write them into a report or the restore receipt.
        watch[:] = [v for role in ROLES for v in after[role][:2]]
    return {"seconds": round(duration, 2), "samples": seconds + 1, "pcm_delta": pcm_delta,
            "nonzero_delta": final["pcm_nonzero"] - initial["pcm_nonzero"], "cpu_percent_one_core": cpu,
            "rss_kib": {role: after[role][3] for role in after}, "available_kib": available}


def remote_command(probe, seconds, mode, args=()):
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
shift
set -- /proc/self/fd/9 "$@"
"""
    action = {None: SAMPLE, "cycle": 'exec "$1" --resume-paused "$2"',
              "advance": 'exec "$1" --advance-paused "$2"',
              "catalog": 'exec "$1" "$3"',
              "qualify": ('probe=$1; shift; exec "$probe" --profile-row "$@"' if len(args) == 13 else
                          'exec "$1" --qualify-row "$2" "$3" "$4" "$5" "$6" "$7"'),
              "start": 'exec "$1" --select-row "$2" "$3" "$4" "$5" "$6" "$7"'}[mode]
    return shlex.join(["sh", "-c", prepare + action, "disc-check", digest, str(seconds), *map(str, args)])


def run_probe(host, control, seconds, *, mode=None, args=()):
    name = {None: "catalog-status", "catalog": "catctl"}.get(mode, "exercise-player")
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
        timeout = {None: 2 * seconds + 12, "cycle": seconds + 40, "advance": seconds + 330,
                   "catalog": 25, "start": seconds + 130, "qualify": 2 * seconds + 190}[mode]
        proc = subprocess.run([*ssh, host, remote_command(probe, seconds, mode, args)], input=probe,
                              capture_output=True, timeout=timeout)
    finally:
        signal.signal(signal.SIGTERM, previous)
    if proc.returncode:
        if mode and proc.returncode == 1:
            reasons = {b"refused\n": "refused", b"paused\n": "failed_paused",
                       b"profile_unavailable\n": "profile_unavailable",
                       b"resume_refused\n": "resume_refused",
                       b"unconfirmed\n": "pause_unconfirmed", b"seek_unconfirmed\n": "seek_unconfirmed",
                       b"stop_unconfirmed\n": "stop_unconfirmed"}
            raise CheckFailed(reasons.get(proc.stdout, "remote_failure"))
        raise CheckFailed("ssh_failed" if proc.returncode == 255 else "remote_failure")
    return proc.stdout


def observe(host, control, expected, seconds, *, selection=None, watch=None):
    return evaluate(run_probe(host, control, seconds), expected, seconds, selection=selection, watch=watch)


def valid_query(query):
    return bool(query) and query.isprintable() and query.strip() == query and len(query.encode()) <= 96


def quiet_generation(state):
    playback = state["playback"]
    if (not state["grant_present"] or state["authorization"]["phase"] != "complete" or
            state["busy"] or state["error"] or state["load_queued"] or state.get("reconnecting") or
            playback["phase"] not in ("idle", "stopped") or playback["failed"] or
            playback["control_pending"] or playback["load_pending"] or playback["sink_running"]):
        raise CheckFailed("refused")
    return playback["generation"]


def track_duration(page, data, index, seconds):
    rows = data["rows"]
    if (data["schema_version"] != 1 or data["generation"] != page["generation"] or data["offset"] or
            len(rows) != len(page["tracks"]) or not 0 <= index < len(rows) or rows[index]["index"] != index):
        raise CheckFailed("catalog_changed")
    duration = rows[index]["duration_ms"]
    if type(duration) is not int or duration < seconds * 1000 + 30000:
        raise CheckFailed("duration_unavailable")
    return duration


def search_row(host, control, query, index, seconds, *, with_row=False):
    """Resolve a public search result. No client on the laptop sends SELECT."""
    def request(command, **fields):
        message = json.dumps(dict(v=8, command=command, **fields), ensure_ascii=False, separators=(",", ":"))
        raw = run_probe(host, control, 0, mode="catalog", args=(message,))
        reply = json.loads(raw)
        admitted = command in ("search_categories", "library_open")
        if (not isinstance(reply, dict) or reply.get("ok") is not True or reply.get("error") is not None or
                reply.get("accepted") is not admitted):
            raise CheckFailed("catalog_refused")
        return reply

    instance = request("info")["info"]["instance_id"]
    if not re.fullmatch(r"[0-9a-f]{32}", instance):
        raise CheckFailed("invalid_instance")
    state = request("status")["state"]
    before = quiet_generation(state)

    def navigate(previous, command, view, **fields):
        generation = previous["generation"]
        request(command, instance_id=instance, generation=generation, **fields)
        deadline = time.monotonic() + 35
        while time.monotonic() < deadline:
            time.sleep(0.25)
            current = request("status")["state"]
            if current["busy"]:
                continue
            library = current["library"]
            if (quiet_generation(current) != before or current["generation"] != generation + 1 or
                    current["phase"] != "ready" or current["offset"] or
                    library["view"] != view or library["scanning"]):
                raise CheckFailed("catalog_changed")
            return current
        raise CheckFailed("search_timeout")

    groups = navigate(state, "search_categories", "search", query=query)
    if groups["library"]["title"] != query or groups["library"]["entries"][0]["kind"] != "tracks":
        raise CheckFailed("catalog_changed")
    page = navigate(groups, "library_open", "tracks", index=0)
    generation = page["generation"]
    data = request("track_durations", instance_id=instance, generation=generation, offset=0)["track_durations"]
    duration = track_duration(page, data, index, seconds)
    arguments = instance, generation, before, index, duration
    return (arguments, page["tracks"][index]) if with_row else arguments


def segment(seconds, elapsed, delta, mode):
    if (not seconds * 1000 <= elapsed < seconds * 1000 + 2000 or
            not 0.90 <= delta / (88200 * elapsed / 1000) <= 1.10):
        raise CheckFailed("invalid_" + mode)
    return {"seconds": elapsed / 1000, "pcm_delta": delta}


def exercise(host, control, seconds, mode, args=()):
    raw = run_probe(host, control, seconds, mode=mode, args=args)
    match = re.fullmatch(rb"ok ([0-9]{1,5}) ([0-9]{1,8})\n", raw)
    if not match:
        raise CheckFailed("invalid_" + mode)
    elapsed, delta = map(int, match.groups())
    return {**segment(seconds, elapsed, delta, mode), "paused": True}


def qualification(raw, seconds, before, *, profile=False):
    """Accept only the numeric receipt from the single device-side control process."""
    if profile:
        receipt, _, usage = raw.partition(b"\n")
        raw = receipt + b"\n"
        if not re.fullmatch(rb"usage(?: [0-9]{1,10}){19}\n", usage):
            raise CheckFailed("invalid_profile")
        hz, *data = map(int, usage.split()[1:])
        if not 1 <= hz <= 1000000 or max(data) > 2**32 - 1:
            raise CheckFailed("invalid_profile")
    if not re.fullmatch(rb"qualified(?: [0-9]{1,8}){9}(?: [0-9]{1,20}){2}\n", raw):
        raise CheckFailed("invalid_qualify")
    fields = list(map(int, raw.split()[1:]))
    start, first_ms, first_pcm, seek, error, resume, second_ms, second_pcm, stop, generation, epoch = fields
    if not (0 < start <= 130000 and 0 < seek <= 12000 and error <= 250 and
            0 < resume <= 20000 and 0 < stop <= 5000 and
            0 < generation - before <= 2 and generation < 2**64 and 0 < epoch < 2**64):
        raise CheckFailed("invalid_qualify")

    public = {
        "start": {"ready_ms": start, **segment(seconds, first_ms, first_pcm, "qualify")},
        "seek_ms": seek, "seek_error_ms": error,
        "resume": {"ready_ms": resume, **segment(seconds, second_ms, second_pcm, "qualify")},
        "stop_ms": stop, "stopped": True,
    }
    if profile:
        for phase, ms, sample in (("start", first_ms, data[:9]), ("resume", second_ms, data[9:])):
            available, *pairs = sample
            if not all(pairs[1::2]):
                raise CheckFailed("invalid_profile")
            cpu = {role: round(100000 * ticks / (hz * ms), 2)
                   for role, ticks in zip(ROLES, pairs[::2])}
            public[phase].update(available_kib=available, cpu_percent_one_core=cpu,
                                 rss_kib=dict(zip(ROLES, pairs[1::2])))
    return public, generation, epoch


def qualify(report, host, control, seconds, row, *, watch=None):
    """Run the guarded selection, then verify the same selection has stopped."""
    if watch is not None:
        if len(watch) != 2 * len(ROLES):
            raise CheckFailed("profile_unavailable")
        row = (*row, *watch)
    raw = run_probe(host, control, seconds, mode="qualify", args=row)
    public, generation, epoch = qualification(raw, seconds, row[2], profile=watch is not None)
    # The standalone check reports completed windows even if final verification fails.
    report.update(public)
    report["post_stop"] = observe(host, control, "stopped", 3, selection=(row[0], generation, epoch))


def parse_args():
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    p.add_argument("expect", choices=("idle", "playing", "paused", "stopped", "cycle", "advance", "start", "qualify"))
    p.add_argument("seconds", type=int, nargs="?", default=10)
    p.add_argument("--search", help="public test query for start or qualify, replaces the current browser page")
    p.add_argument("--select-row", type=int, help="1-based Top tracks row. Start leaves it paused, qualify stops it.")
    p.add_argument("--resume-paused", action="store_true",
                   help="cycle pauses the same track, advance pauses its immediate queue successor")
    a = p.parse_args()
    if (a.expect in ("cycle", "advance")) != a.resume_paused:
        p.error("use --resume-paused only and always with cycle or advance")
    selecting = a.expect in ("start", "qualify")
    if selecting:
        if not valid_query(a.search) or a.select_row not in range(1, 21):
            p.error("start and qualify require --search (1–96 printable bytes) and --select-row (1–20)")
    elif a.search is not None or a.select_row is not None:
        p.error("only start and qualify accept --search and --select-row")
    if (selecting or a.expect == "advance") and not 3 <= a.seconds <= 10:
        p.error("advance, start and qualify require 3 to 10 seconds")
    if a.expect == "cycle" and not 3 <= a.seconds <= 60:
        p.error("cycle requires 3 to 60 seconds")
    if not 3 <= a.seconds <= 120:
        p.error("expected 3 to 120 seconds")
    host, control = os.environ.get("DISC_HOST", ""), os.environ.get("DISC_CONTROL", "")
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", host) or not control:
        p.error("set DISC_HOST to root@host and DISC_CONTROL to the matching SSH master")
    return a, host, control


def main():
    a, host, control = parse_args()
    selecting = a.expect in ("start", "qualify")
    action = a.expect if selecting or a.resume_paused else "window"
    result = {"event": f"disc_player_{action}_v1", "expect": a.expect, "success": False}
    try:
        row = ()
        if selecting:
            duration = 2 * a.seconds + 10 if action == "qualify" else a.seconds
            row = search_row(host, control, a.search, a.select_row - 1, duration)
        if action == "window":
            result.update(observe(host, control, a.expect, a.seconds))
        elif action == "qualify":
            qualify(result, host, control, a.seconds, row)
        else:
            result.update(exercise(host, control, a.seconds, action, row))
        result["success"] = True
    except CheckFailed as exc:
        result["reason"] = str(exc)
    except (OSError, subprocess.SubprocessError, RecursionError, StopIteration, ValueError, OverflowError,
            KeyError, IndexError, TypeError):
        result["reason"] = "observation_failed"
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
