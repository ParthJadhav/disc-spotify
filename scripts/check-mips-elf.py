#!/usr/bin/env python3
"""Fail closed unless a deployment ELF is static MIPS32r2 O32 NaN2008."""
import argparse
import json
import struct
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "firmware/image"))
from mips_elf import check


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--float', choices=['soft', 'hard'], required=True)
    parser.add_argument('elf', type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(check(args.elf, args.float), sort_keys=True))
    except (ValueError, IndexError, struct.error) as error:
        parser.exit(1, f'{error}\n')
