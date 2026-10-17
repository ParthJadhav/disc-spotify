#!/usr/bin/env python3
"""Compare finite f64le PCM from check-float-pcm.sh; fail above tolerance."""
import argparse
import json
import math
import struct
from pathlib import Path


def samples(path):
    data = path.read_bytes()
    if not data or len(data) % 8:
        raise ValueError(f'{path}: expected nonempty f64le PCM')
    values = [row[0] for row in struct.iter_unpack('<d', data)]
    if not all(map(math.isfinite, values)):
        raise ValueError(f'{path}: nonfinite sample')
    return values


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('soft', type=Path)
    parser.add_argument('hard', type=Path)
    parser.add_argument('--tolerance', type=float, default=1e-6)
    args = parser.parse_args()
    if not math.isfinite(args.tolerance) or args.tolerance < 0:
        parser.error('tolerance must be finite and nonnegative')
    a, b = samples(args.soft), samples(args.hard)
    if len(a) != len(b):
        parser.exit(1, f'sample count differs: {len(a)} != {len(b)}\n')
    maximum = max(abs(x - y) for x, y in zip(a, b))
    print(json.dumps({'samples': len(a), 'max_sample_difference': maximum,
                      'tolerance': args.tolerance, 'passed': maximum <= args.tolerance}))
    raise SystemExit(0 if maximum <= args.tolerance else 1)
