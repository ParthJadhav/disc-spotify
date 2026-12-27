"""ROOT-only, fixed STATUS, COMPLETION or QUEUE_STATUS; raw reply stays in memory.

Uses a reviewed target helper over an already authenticated SSH master. Output is
a fresh private sanitized observation. Never saves or prints raw catalog replies.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import time


NUMBERS = ("generation", "pcm_samples", "pcm_nonzero")
BOOLEANS = ("sink_running", "failed", "control_pending", "load_pending", "join_complete")
STATE_BOOLEANS = ("busy", "grant_present", "load_queued")
PHASES = {"idle", "loading", "playing", "paused", "stopping", "stopped", "ended", "closing", "closed", "failed"}
REASONS = {"none", "decoder_exhausted", "read_failure", "decode_failure", "sample_failure",
           "explicit_skip", "sink_failure", "sink_stop_failure", "no_pcm_output"}
COMPLETION_BOOLEANS = ("terminal_observed", "decoder_integrity_verified", "sink_stop_ack", "helper_stop_ack", "failed")
QUEUE_BOOLEANS = ("enabled", "pending", "auto_enabled", "can_next", "can_previous")
QUEUE_KINDS = {"none", "playlist", "album", "liked", "radio"}
QUEUE_ERRORS = {"queue_unavailable", "radio_unavailable", "playback_failed", "queue_limit",
                "save_forbidden", "save_unavailable", "save_unconfirmed", "track_unavailable"}
QUEUE_FIELDS = {"schema", "instance_id", "epoch", "kind", "generation", "error", "current", *QUEUE_BOOLEANS}
QUEUE_SETTINGS = {"saved", "shuffle", "repeat"}
QUEUE_SHAPES = (QUEUE_FIELDS, QUEUE_FIELDS | QUEUE_SETTINGS, QUEUE_FIELDS | QUEUE_SETTINGS | {"skipped"})


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate_field")
        result[key] = value
    return result


def project_queue(root):
    if set(root) != {"v", "ok", "accepted", "error", "queue"}:
        raise ValueError("invalid_queue_reply")
    view = root["queue"]
    if (type(view) is not dict or set(view) not in QUEUE_SHAPES or
            type(view["schema"]) is not int or view["schema"] != 1 or
            type(view["instance_id"]) is not str or
            not re.fullmatch(r"[0-9a-f]{32}", view["instance_id"]) or
            type(view["kind"]) is not str or view["kind"] not in QUEUE_KINDS):
        raise ValueError("invalid_queue")
    # These additions also appear in version 7 replies. Validate the complete
    # group but never persist the account's saved state or playback settings.
    if "saved" in view:
        if ((view["saved"] is not None and type(view["saved"]) is not bool) or
                type(view["shuffle"]) is not bool or view["repeat"] not in ("off", "context", "track")):
            raise ValueError("invalid_queue_settings")
        if view["kind"] == "none" and (view["saved"] is not None or view["shuffle"] or view["repeat"] != "off"):
            raise ValueError("invalid_empty_queue")
    if "skipped" in view and (type(view["skipped"]) is not int or not 0 <= view["skipped"] < 2**32):
        raise ValueError("invalid_skipped")
    error = view["error"]
    if error is not None and (type(error) is not str or error not in QUEUE_ERRORS):
        raise ValueError("invalid_queue_error")
    safe = {"schema": 1, "kind": view["kind"], "error": error}
    for name in ("epoch", "generation"):
        value = view[name]
        if type(value) is not int or not 0 <= value <= 2**64 - 1:
            raise ValueError("invalid_queue_counter")
        safe[name] = value
    for name in QUEUE_BOOLEANS:
        if type(view[name]) is not bool:
            raise ValueError("invalid_queue_boolean")
        safe[name] = view[name]
    current = view["current"]
    duration = None
    if current is not None:
        if (type(current) is not dict or set(current) != {"title", "artist", "duration_ms"} or
                type(current["title"]) is not str or type(current["artist"]) is not str):
            raise ValueError("invalid_queue_current")
        duration = current["duration_ms"]
        if duration is not None and (type(duration) is not int or not 0 <= duration <= 2**32 - 1):
            raise ValueError("invalid_queue_duration")
    if view["kind"] == "none":
        if (view["epoch"] != 0 or view["generation"] != 0 or current is not None or
                any(view[name] for name in QUEUE_BOOLEANS if name != "enabled")):
            raise ValueError("invalid_empty_queue")
    elif not view["enabled"] or view["epoch"] == 0 or current is None:
        raise ValueError("invalid_active_queue")
    if view["pending"] and (view["can_next"] or view["can_previous"]):
        raise ValueError("invalid_pending_queue")
    safe["current_present"] = current is not None
    safe["current_duration_ms"] = duration
    return {"queue": safe}


def project(raw, completion=False, queue_status=False, *, require_ready=False):
    if completion and queue_status:
        raise ValueError("invalid_mode")
    limit = 8192 if queue_status or completion else 32768
    if not 0 < len(raw) <= limit or not raw.endswith(b"\n") or raw.count(b"\n") != 1:
        raise ValueError("invalid_frame")
    root = json.loads(raw, object_pairs_hook=unique)
    if (type(root) is not dict or type(root.get("v")) is not int or root["v"] != 7 or
            root.get("ok") is not True or root.get("accepted") is not False or root.get("error") is not None):
        raise ValueError("invalid_reply")
    if queue_status:
        return project_queue(root)
    if completion:
        view = root.get("completion")
        if (type(view) is not dict or type(view.get("schema_version")) is not int or
                view["schema_version"] != 1 or type(view.get("reason")) is not str or
                view["reason"] not in REASONS or view.get("decoder_integrity_verified") is not False):
            raise ValueError("invalid_completion")
        safe = {"schema_version": 1, "reason": view["reason"]}
    else:
        state = root.get("state")
        if type(state) is not dict or type(state.get("playback")) is not dict:
            raise ValueError("invalid_state")
        if require_ready and (state.get("phase") not in ("ready", "signed_in") or state.get("error", True) is not None):
            raise ValueError("catalog_not_ready")
        view = state["playback"]
        if type(view.get("phase")) is not str or view["phase"] not in PHASES:
            raise ValueError("invalid_phase")
        safe = {"phase": view["phase"]}
    for name in NUMBERS:
        value = view.get(name)
        if type(value) is not int or not 0 <= value <= 2**64 - 1:
            raise ValueError("invalid_counter")
        safe[name] = value
    if safe["pcm_nonzero"] > safe["pcm_samples"]:
        raise ValueError("invalid_counter")
    for name in COMPLETION_BOOLEANS if completion else BOOLEANS:
        if type(view.get(name)) is not bool:
            raise ValueError("invalid_boolean")
        safe[name] = view[name]
    if completion:
        return {"completion": safe}
    selected = {}
    for name in STATE_BOOLEANS:
        if type(state.get(name)) is not bool:
            raise ValueError("invalid_boolean")
        selected[name] = state[name]
    return {"playback": safe, "state": selected}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", required=True)
    p.add_argument("--control", required=True)
    p.add_argument("--helper", required=True)
    modes = p.add_mutually_exclusive_group()
    modes.add_argument("--completion", action="store_true", help="read cached terminal evidence instead of live STATUS")
    modes.add_argument("--queue-status", action="store_true", help="read the separate queue view instead of live STATUS")
    p.add_argument("--output", required=True, type=Path, help="new private observation directory")
    a = p.parse_args()
    if not re.fullmatch(r"root@[A-Za-z0-9.-]+", a.host):
        p.error("explicit root@host required")
    if not re.fullmatch(r"/tmp/[A-Za-z0-9_./-]+", a.helper) or ".." in a.helper:
        p.error("explicit temporary helper path required")
    for part in (a.output.parent, *a.output.parent.parents):
        if part.is_symlink():
            p.error("output parent must not traverse symlinks")
    a.output.mkdir(mode=0o700)
    ssh = ["ssh", "-T", "-S", a.control, "-o", "BatchMode=yes", "-o", "ProxyCommand=false",
           "-o", "ConnectTimeout=5", a.host]
    event = "disc_catalog_queue_status_v1" if a.queue_status else (
        "disc_catalog_completion_v1" if a.completion else "disc_catalog_status_v1")
    result = {"event": event,
              "success": False, "read_only": True}
    started = time.monotonic()
    try:
        subprocess.run(ssh[:-1] + ["-O", "check", a.host], timeout=5, check=True,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        mode = ["--queue-status"] if a.queue_status else (["--completion"] if a.completion else [])
        command = shlex.join([a.helper] + mode)
        proc = subprocess.run(ssh + [command], timeout=5, check=False,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if proc.returncode != 0 or len(proc.stderr) > 1024:
            raise ValueError("remote_failure")
        result.update(project(proc.stdout, a.completion, a.queue_status))
        result["success"] = True
    except (ValueError, OSError, RecursionError, subprocess.SubprocessError) as error:
        result["failure_type"] = type(error).__name__
        result["remote_terminal_unknown"] = isinstance(error, subprocess.TimeoutExpired)
    result["elapsed_seconds"] = round(time.monotonic() - started, 3)
    encoded = (json.dumps(result, separators=(",", ":")) + "\n").encode()
    fd = os.open(a.output / "result.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(encoded)
    print(encoded.decode(), end="")
    return 0 if result["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
