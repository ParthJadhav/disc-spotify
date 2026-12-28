#!/usr/bin/env python3
"""Compare complete, glass-masked geometry outputs from two clean builds."""
import argparse
import json
from pathlib import Path
import re


HEADER = b"P6\n360 360\n255\n"
STRIDE = 360 * 3


def frames(root):
    log = (root / "geometry.log").read_text()
    counts = re.findall(r"^scenes ([1-9][0-9]*), checks [1-9][0-9]*, failures 0;", log, re.M)
    if len(counts) != 1 or not log.rstrip().endswith("\nPASS"):
        raise ValueError(f"{root}: expected one successful geometry run")
    files = {p.name for p in (root / "frames").glob("*.ppm")}
    if len(files) != int(counts[0]):
        raise ValueError(f"{root}: expected {counts[0]} frames, found {len(files)}")
    for name in files:
        if not re.fullmatch(r"[012]-.+\.ppm", name):
            raise ValueError(f"{root}: invalid frame name: {name}")
    missing = {f"{font}-{name[2:]}" for name in files for font in range(3)} - files
    if missing:
        raise ValueError(f"{root}: missing font variants: {sorted(missing)}")
    return files


def read_frame(root, name):
    data = (root / "frames" / name).read_bytes()
    if not data.startswith(HEADER) or len(data) != len(HEADER) + 360 * STRIDE:
        raise ValueError(f"incomplete frame: {root / 'frames' / name}")
    return data


def changed_bounds(before, after):
    # Only scan mismatching rows. Bounds are inclusive in display coordinates.
    left = top = 360
    right = bottom = -1
    for y in range(360):
        start = len(HEADER) + y * STRIDE
        a, b = before[start:start + STRIDE], after[start:start + STRIDE]
        if a == b:
            continue
        top, bottom = min(y, top), y
        for x in range(360):
            i = 3 * x
            if a[i:i + 3] != b[i:i + 3]:
                left, right = min(x, left), max(x, right)
    return f"({left},{top})-({right},{bottom})"


def compare(host, mips, *, expected=()):
    names, actual = frames(host), frames(mips)
    if not expected and names != actual:
        raise ValueError(f"different scenes: {sorted(names ^ actual)}")
    if names - actual:
        raise ValueError(f"removed frames: {sorted(names - actual)}")
    allowed = {f"{font}-{scene}.ppm" for scene in expected for font in range(3)}
    if allowed - actual:
        raise ValueError(f"missing expected frames: {sorted(allowed - actual)}")
    changes, unexpected = set(), []
    for name in sorted(actual):
        before = read_frame(host, name) if name in names else None
        after = read_frame(mips, name)
        if before == after:
            continue
        if name in allowed:
            changes.add(name[2:-4])
        else:
            detail = "new frame" if before is None else "different pixels " + changed_bounds(before, after)
            unexpected.append(f"{name}: {detail}")
    if unexpected:
        raise ValueError("\n".join(unexpected))
    if set(expected) - changes:
        raise ValueError(f"unchanged scenes: {sorted(set(expected) - changes)}")
    for font in range(3):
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
    return len(actual)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("mips", type=Path)
    parser.add_argument("--expect-scenes", nargs="+", default=[], metavar="NAME",
                        help="compare two revisions with these exact changed or added scenes, across all fonts")
    args = parser.parse_args()
    try:
        count = compare(args.host, args.mips, expected=args.expect_scenes)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    if args.expect_scenes:
        print(f"Checked {count} frames and all three touch maps. Only the named scenes changed.")
    else:
        print(f"Host and MIPS match on {count} frames and all three touch maps.")
