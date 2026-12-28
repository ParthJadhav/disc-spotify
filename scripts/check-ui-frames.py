#!/usr/bin/env python3
"""Compare complete, glass-masked geometry outputs from two clean builds."""
import argparse
import json
from pathlib import Path
import re


def frames(root):
    log = (root / "geometry.log").read_text()
    counts = re.findall(r"^scenes ([1-9][0-9]*), checks [1-9][0-9]*, failures 0;", log, re.M)
    if len(counts) != 1 or not log.rstrip().endswith("\nPASS"):
        raise ValueError(f"{root}: expected one successful geometry run")
    files = {p.name for p in (root / "frames").glob("*.ppm")}
    if len(files) != int(counts[0]):
        raise ValueError(f"{root}: expected {counts[0]} frames, found {len(files)}")
    return files


def compare(host, mips):
    names, actual = frames(host), frames(mips)
    if names != actual:
        raise ValueError(f"different scenes: {sorted(names ^ actual)}")
    header = b"P6\n360 360\n255\n"
    for name in sorted(names):
        frame = (host / "frames" / name).read_bytes()
        if not frame.startswith(header) or len(frame) != len(header) + 360 * 360 * 3:
            raise ValueError(f"incomplete frame: {name}")
        if frame != (mips / "frames" / name).read_bytes():
            raise ValueError(f"different pixels or incomplete frame: {name}")
    for font in range(3):
        if not any(name.startswith(f"{font}-") for name in names):
            raise ValueError(f"no frames at font size {font}")
        name = f"points-{font}.json"
        raw = (host / name).read_bytes()
        if raw != (mips / name).read_bytes():
            raise ValueError(f"different touch coordinates: {name}")
        points = json.loads(raw)
        if not isinstance(points, dict) or not points or not all(
            isinstance(pair, list) and len(pair) == 2 and
            all(type(x) is int and 0 <= x < 360 for x in pair)
            for pair in points.values()
        ):
            raise ValueError(f"invalid touch coordinates: {name}")
    return len(names)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("mips", type=Path)
    args = parser.parse_args()
    try:
        count = compare(args.host, args.mips)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(f"Host and MIPS match on {count} frames and all three touch maps.")
