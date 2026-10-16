"""ROOT-operated SSH screenshot/tap/swipe client; standard library only, no passwords."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import struct
import subprocess
import time
import zlib


def raw_point(x, y, rotation):
    if not (0 <= x < 360 and 0 <= y < 360 and rotation in range(4)):
        raise ValueError("invalid point/rotation")
    return ((359 - x, 359 - y), (y, 359 - x), (x, y), (359 - y, x))[rotation]


def swipe_arguments(x, y, end_x, end_y, rotation):
    source = raw_point(x, y, rotation)
    destination = raw_point(end_x, end_y, rotation)
    if source == destination:
        raise ValueError("swipe endpoints must differ")
    return ["swipe", *map(str, source), *map(str, destination)]


def chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def frame_png(payload, rotation):
    header, pixels = payload.split(b"\n", 1)
    if len(header) > 1024:
        raise ValueError("oversized frame header")
    info = json.loads(header)
    if (info.get("event"), info.get("width"), info.get("height"), info.get("bits_per_pixel"), info.get("bytes")) != (
        "device_frame", 360, 360, 32, 518400
    ) or len(pixels) != 518400:
        raise ValueError("invalid frame")
    rgb = bytearray()
    for y in range(360):
        rgb.append(0)  # PNG filter: none
        for x in range(360):
            rx, ry = raw_point(x, y, rotation)
            off = (ry * 360 + rx) * 4
            rgb.extend((pixels[off + 2], pixels[off + 1], pixels[off]))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 360, 360, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(rgb)) + chunk(b"IEND", b"")
    return png, info


def ssh_command(host, control, helper, args):
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", host):
        raise ValueError("expected explicit root@host")
    if not re.fullmatch(r"/tmp/[a-zA-Z0-9_./-]+", helper) or ".." in helper:
        raise ValueError("helper must be an explicit temporary path")
    return ["ssh", "-T", "-S", control, "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", host,
            shlex.join([helper, *args])]


def write_new(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as out:
        out.write(data)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", required=True)
    p.add_argument("--control", required=True, help="already authenticated SSH control socket")
    p.add_argument("--helper", required=True, help="ROOT-installed temporary target binary")
    p.add_argument("--rotation", type=int, choices=range(4), required=True, help="observed SCREEN_ROT value, 0/1/2/3")
    p.add_argument("--output", type=Path, required=True, help="new private run directory")
    sub = p.add_subparsers(dest="action", required=True)
    sub.add_parser("shot")
    sub.add_parser("inspect")
    sub.add_parser("input-info")
    sub.add_parser("release")
    tap = sub.add_parser("tap")
    tap.add_argument("x", type=int)
    tap.add_argument("y", type=int)
    swipe = sub.add_parser("swipe")
    swipe.add_argument("x", type=int)
    swipe.add_argument("y", type=int)
    swipe.add_argument("end_x", type=int)
    swipe.add_argument("end_y", type=int)
    a = p.parse_args()
    for part in [a.output.parent, *a.output.parent.parents]:
        if part.is_symlink():
            p.error("output parent must not be a symlink")
    args = [a.action]
    if a.action == "tap":
        args.extend(map(str, raw_point(a.x, a.y, a.rotation)))
    elif a.action == "swipe":
        args = swipe_arguments(a.x, a.y, a.end_x, a.end_y, a.rotation)
    command = ssh_command(a.host, a.control, a.helper, args)
    a.output.mkdir(mode=0o700)  # Exclusive directory: never replace a prior observation.
    started = time.monotonic()
    result = {"action": a.action, "rotation": a.rotation, "hardware_action_requested": True,
              "ui_effect_verified": False, "snapshot_atomic": False}
    if a.action == "tap":
        result["logical_point"] = [a.x, a.y]
        result["raw_point"] = list(map(int, args[1:]))
    elif a.action == "swipe":
        result["logical_source"] = [a.x, a.y]
        result["logical_destination"] = [a.end_x, a.end_y]
        result["raw_source"] = list(map(int, args[1:3]))
        result["raw_destination"] = list(map(int, args[3:5]))
    try:
        proc = subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              timeout=12, check=False)
        result["returncode"] = proc.returncode
        result["stderr_bytes"] = len(proc.stderr)
        result["stdout_bytes"] = len(proc.stdout)
        if proc.returncode != 0 or len(proc.stdout) > 520000 or len(proc.stderr) > 8192:
            raise RuntimeError("remote_operation_failed")
        if a.action == "shot":
            png, info = frame_png(proc.stdout, a.rotation)
            write_new(a.output / "screen.png", png)
            result["frame"] = info
            result["image_sha256"] = hashlib.sha256(png).hexdigest()
        else:
            result["device_result"] = json.loads(proc.stdout)
        result["success"] = True
    except (subprocess.TimeoutExpired, RuntimeError, ValueError, OSError) as error:
        # Never emit raw stdout/stderr: the frame may contain account or Pair information.
        result["success"] = False
        result["failure_type"] = type(error).__name__
        result["remote_terminal_unknown"] = isinstance(error, subprocess.TimeoutExpired)
    result["elapsed_seconds"] = round(time.monotonic() - started, 3)
    write_new(a.output / "result.json", (json.dumps(result, indent=2) + "\n").encode())
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
