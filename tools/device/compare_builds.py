#!/usr/bin/env python3
"""Compare saved check_build.py run reports offline. No device connection is used."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import stat
from statistics import median
import sys

ROLES = ("native", "helper", "ui")
PROCESSES = ("ui", "native", "audio", "player")
PHASES = ("start", "resume")
RECEIVER_STAGES = ("ready_connect", "options", "announce", "setup", "record", "volume")
MAX_BYTES = 64 * 1024


class InvalidRun(ValueError):
    pass


def require(ok, reason="invalid_report"):
    if not ok:
        raise InvalidRun(reason)


def unique_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def load(path):
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as stream:
        require(stat.S_ISREG(os.fstat(fd).st_mode))
        data = stream.read(MAX_BYTES + 1)
    require(len(data) <= MAX_BYTES)
    return json.loads(data.decode("utf-8"), object_pairs_hook=unique_object)


def integer(value, low=0, high=2**32 - 1):
    require(type(value) is int and low <= value <= high)
    return value


def number(value):
    require(type(value) in (int, float) and math.isfinite(value))
    return value


def segment(window):
    elapsed = number(window["seconds"])
    require(3 <= elapsed < 12 and elapsed == round(elapsed, 3))
    ms = round(1000 * elapsed)
    # Match the controller's arithmetic at the inclusive 90% and 110% limits.
    require(0.90 <= integer(window["pcm_delta"]) / (88200 * ms / 1000) <= 1.10, "pcm_rate")
    return ms


def resources(window, phase):
    # Older saved runs can omit the entire sample. Never infer zero CPU
    # or memory from a missing field or from an absent publisher.
    if not {"cpu_percent_one_core", "rss_kib", "available_kib"}.intersection(window):
        return {}
    cpu, rss = window["cpu_percent_one_core"], window["rss_kib"]
    require(type(cpu) is dict and type(rss) is dict and cpu.keys() == rss.keys())
    allowed = {*PROCESSES, "publisher"} if phase in ("idle", "stopped") else set(PROCESSES)
    require(set(PROCESSES) <= cpu.keys() <= allowed)
    result = {f"{phase}_available_kib": integer(window["available_kib"])}
    for role in cpu:
        value = number(cpu[role])
        # check_player records hundredths of one core. Multithreaded
        # processes can use more than one core.
        require(value == integer(round(value * 100)) / 100)
        result[f"{phase}_{role}_cpu_pct"] = value
        result[f"{phase}_{role}_rss_kib"] = integer(rss[role], 1)
    return result


def packet_metrics(event, phase):
    # The peak is the first largest interval, ending at a one-based packet
    # number. A later padded packet can tie that peak after rounding.
    detail = event.get("packet_detail")
    require(type(detail) is dict and "receiver_ms" in event)
    gap, packets = event["max_gap_us"], event["packets"]
    peak = integer(detail["max_gap_packet"], 2, packets)
    padding = integer(detail["padded_stop_gap_us"], high=gap)
    long_gaps = integer(detail["over_100_ms"], high=event["over_30_ms"])
    require(gap >= 100000 if long_gaps else gap <= 100000)
    if padding and peak == packets:
        require(padding == gap)
    prefix = f"sender_{phase}_"
    values = {prefix + "packets": packets, prefix + "max_gap_us": gap,
              prefix + "max_gap_packet": peak, prefix + "gaps_over_100_ms": long_gaps}
    if padding:
        values[prefix + "padded_stop_gap_us"] = padding
    # An OPTIONS exchange can overlap many packets. Only the interval
    # ending at the next packet is bounded by the maximum sender gap.
    after = 0
    if any(key in detail for key in ("keepalives", "max_keepalive_us", "keepalive_error", "max_after_keepalive_us")):
        count = integer(detail["keepalives"])
        exchange = integer(detail["max_keepalive_us"])
        after = integer(detail["max_after_keepalive_us"], high=gap)
        integer(detail["keepalive_error"], high=0)
        require(count or not (exchange or after))
        if count:
            values[prefix + "keepalives"] = count
            values[prefix + "max_keepalive_us"] = exchange
        if after:
            values[prefix + "max_after_keepalive_us"] = after

    # Different durations require distinct intervals. A post-OPTIONS
    # interval can coincide with the peak or the padded packet. Two equal
    # peaks are certain only if padding tied an earlier packet.
    observed = list({gap, padding, after} - {0})
    if peak < packets and padding == gap:
        observed.append(padding)
    gaps_over_30 = event["over_30_ms"]
    for threshold, count in ((30000, gaps_over_30), (100000, long_gaps)):
        require(sum(v > threshold for v in observed) <= count)
        require(count <= packets - 1 - sum(v < threshold for v in observed))
        if gap == threshold:
            # Only the first peak and later ties can have crossed the
            # threshold before truncation. A shorter final gap cannot.
            slots = packets - peak + 1
            if 0 < padding < gap:
                slots -= 1
            require(count <= slots)
    # Exact thresholds may have lost a fractional microsecond.
    require(sum(30000 < v < 100000 for v in observed) <= gaps_over_30 - long_gaps)
    return values


def selection_metrics(timing):
    total = integer(timing["select_ms"])
    values = {"select_to_pcm_ms": total}
    for field in ("metadata_ms", "key_ms", "stream_ms", "load_first_pcm_ms"):
        values[field] = integer(timing[field], high=total)
    load = values["load_first_pcm_ms"]
    for field, limit in (("resolve_ms", values["stream_ms"]), ("before_prepare_ms", total),
                         ("scratch_ms", total), ("load_decoded_ms", load), ("pacer_ms", load)):
        if field in timing:
            values[field] = integer(timing[field], high=limit)
    if "stop_ms" in timing:
        # The trial's final Stop has a separate clock and value.
        limit = values.get("before_prepare_ms", total)
        values["selection_stop_ms"] = integer(timing["stop_ms"], high=limit)
    if "load_decoded_ms" in values:
        # Both timestamps start when the service queues this load.
        write = load - values["load_decoded_ms"]
        require(write >= values.get("pacer_ms", 0))
        values["first_write_ms"] = write
    return values


def receiver_metrics(times, phase, limit):
    require(type(times) is list and len(times) == len(RECEIVER_STAGES))
    values = {}
    previous = 0
    for stage, timestamp in zip(RECEIVER_STAGES, times):
        elapsed = integer(timestamp, previous, 4000)
        values[f"receiver_{phase}_{stage}_ms"] = elapsed - previous
        previous = elapsed
    require(previous <= limit)
    values[f"receiver_{phase}_ms"] = previous
    return values


def sender_metrics(events, playback, first_pcm_ms):
    # Older reports may contain a partial tail. Attributed clocks and
    # packet details, when present, must cover both playing windows.
    clocks = any("receiver_ms" in event for event in events)
    detailed = any("packet_detail" in event for event in events)
    if len(events) != len(PHASES):
        require(not clocks and not detailed)
        return {}

    values = {}
    for phase, event in zip(PHASES, events):
        if clocks:
            limit = playback[phase]["ready_ms"]
            if phase == "start" and first_pcm_ms is not None:
                limit = min(limit, first_pcm_ms)
            values.update(receiver_metrics(event.get("receiver_ms"), phase, limit))
        # 352 stereo frames per packet. Allow one trailing fragment.
        packets = integer(event["packets"], playback[phase]["pcm_delta"] // 704)
        gaps = integer(event["over_30_ms"], 0, packets - 1)
        gap = integer(event["max_gap_us"])
        # Gap samples truncate to whole microseconds after counting.
        require(gap >= 30000 if gaps else gap <= 30000)
        if detailed:
            values.update(packet_metrics(event, phase))
    values["max_sender_gap_us"] = max(e["max_gap_us"] for e in events)
    values["sender_gaps_over_30_ms"] = sum(e["over_30_ms"] for e in events)
    values["sender_packets"] = sum(e["packets"] for e in events)
    return values


def measurements(report):
    require(type(report) is dict and report.get("event") == "disc_build_check_v1")
    require(report.get("success") is True and report.get("restored") is True and
            not {"restore_error", "restore_step", "reason"}.intersection(report), "incomplete_trial")
    build = report["build"]
    require(set(build) == set(ROLES) and all(re.fullmatch("[0-9a-f]{12}", build[k]) for k in ROLES))
    playback = report["playback"]
    require(playback["stopped"] is True, "incomplete_trial")
    for quiet in (report["before"], report["candidate"], playback["post_stop"], report["installed"]):
        require(integer(quiet["samples"]) == 4 and 2.85 <= number(quiet["seconds"]) <= 6 and
                integer(quiet["pcm_delta"]) == integer(quiet["nonzero_delta"]) == 0, "unverified_idle")
    start, resume = playback["start"], playback["resume"]
    values = dict(start_ready_ms=integer(start["ready_ms"], 1, 130000),
                  start_window_ms=segment(start), seek_ms=integer(playback["seek_ms"], 1, 12000),
                  seek_error_ms=integer(playback["seek_error_ms"], 0, 250),
                  resume_ready_ms=integer(resume["ready_ms"], 1, 20000),
                  resume_window_ms=segment(resume), stop_ms=integer(playback["stop_ms"], 1, 5000))
    values.update(resources(report["candidate"], "idle"))
    values.update(resources(playback["post_stop"], "stopped"))
    start_usage, resume_usage = resources(start, "start"), resources(resume, "resume")
    require(bool(start_usage) == bool(resume_usage), "incomplete_profile")
    values.update(start_usage)
    values.update(resume_usage)
    if "startup_wait_ms" in report:
        values["startup_wait_ms"] = integer(report["startup_wait_ms"])
    events = report["timings"]
    require(type(events) is list and len(events) <= 16)
    pcm = [e for e in events if e["event"] == "disc_select_first_pcm_v1"]
    sender = [e for e in events if e["event"] == "disc_sender_timing_v1"]
    if len(pcm) == 1:
        values.update(selection_metrics(pcm[0]))
    values.update(sender_metrics(sender, playback, values.get("load_first_pcm_ms")))
    return {k: build[k] for k in ROLES}, values


def workload(report, values):
    if "workload_id" not in report and "requested_seconds" not in report:
        return None
    identifier = report["workload_id"]
    require(type(identifier) is str and re.fullmatch("[0-9a-f]{64}", identifier))
    # Both playing windows have already passed the same resource checks.
    return identifier, integer(report["requested_seconds"], 3, 10), "start_available_kib" in values


def check_windows(runs, requested_seconds):
    # Allow the controller's two seconds of overrun. Legacy reports omit
    # the request, so all windows must fit one possible integer duration.
    windows = [run[key] for run in runs for key in ("start_window_ms", "resume_window_ms")]
    shortest, longest = min(windows), max(windows)
    durations = (requested_seconds,) if requested_seconds is not None else range(3, 11)
    require(any(1000 * s <= shortest and longest < 1000 * (s + 2)
                for s in durations), "incompatible_windows")


def stats(runs, field):
    sample = [row[field] for row in runs if field in row]
    if not sample:
        return {"n": 0}
    return {"n": len(sample), "min": min(sample), "median": round(median(sample), 3), "max": max(sample)}


def compare(before, after):
    seen = set()
    groups = []
    for paths in (before, after):
        require(paths)
        runs = []
        build = None
        for path in paths:
            report = load(path)
            current, values = measurements(report)
            # Older reports always restarted the UI. Set the default before
            # fingerprinting so an explicit false cannot disguise a duplicate.
            mode = report.setdefault("service_only", False)
            require(type(mode) is bool)
            if not seen:
                service_only = mode
                expected = workload(report, values)
            else:
                require(mode == service_only, "mixed_trial_modes")
                require(workload(report, values) == expected, "mixed_workloads")
            require(build is None or build == current, "mixed_builds")
            build = current
            key = json.dumps(report, sort_keys=True, allow_nan=False)
            require(key not in seen, "duplicate_report")
            seen.add(key)
            runs.append(values)
        groups.append((build, runs))

    (old, a), (new, b) = groups
    check_windows(a + b, expected[1] if expected else None)
    metrics = {}
    for field in sorted({key for row in a + b for key in row}):
        left, right = stats(a, field), stats(b, field)
        delta = None
        if left["n"] == len(a) and right["n"] == len(b):
            delta = round(right["median"] - left["median"], 3)
        metrics[field] = dict(before=left, after=right, median_delta=delta)
    return dict(before=old, after=new, service_only=service_only, changed=[k for k in ROLES if old[k] != new[k]],
                before_runs=len(a), after_runs=len(b), workload_verified=expected is not None, metrics=metrics)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--before", type=Path, nargs="+", action="extend", required=True)
    parser.add_argument("--after", type=Path, nargs="+", action="extend", required=True)
    args = parser.parse_args(argv)
    result = dict(event="disc_build_compare_v1", success=False)
    try:
        result.update(compare(args.before, args.after))
        result["success"] = True
    except InvalidRun as exc:
        result["reason"] = str(exc)
    except (OSError, KeyError, ValueError, TypeError, OverflowError, RecursionError):
        result["reason"] = "invalid_report"
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    sys.exit(main())
