#!/usr/bin/env python3
"""Compare two ELF32 little-endian builds without executing either binary."""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import re
import struct


def sha(data):
    return hashlib.sha256(data).hexdigest()


def sections(data):
    if data[:7] != b'\x7fELF\x01\x01\x01':
        raise ValueError('expected ELF32 little-endian')
    offset = struct.unpack_from('<I', data, 32)[0]
    width, count, names = struct.unpack_from('<HHH', data, 46)
    if width != 40 or offset + count * width > len(data) or names >= count:
        raise ValueError('invalid section table')
    rows = [struct.unpack_from('<10I', data, offset + i * width) for i in range(count)]
    strings = rows[names]
    strings = data[strings[4]:strings[4] + strings[5]]
    result = {}
    for row in rows:
        name = strings[row[0]:].split(b'\0', 1)[0].decode('ascii')
        if row[1] == 8:  # NOBITS: no corresponding file bytes.
            continue
        content = data[row[4]:row[4] + row[5]]
        result[name] = {'bytes': row[5], 'sha256': sha(content)}
    return result


def printable(data):
    return sorted(set(x.decode('ascii') for x in re.findall(rb'[ -~]{12,}', data)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('reference', type=Path)
    parser.add_argument('rebuilt', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    old, new = args.reference.read_bytes(), args.rebuilt.read_bytes()
    a, b = sections(old), sections(new)
    result = {
        'reference': {'bytes': len(old), 'sha256': sha(old)},
        'rebuilt': {'bytes': len(new), 'sha256': sha(new)},
        'identical': old == new,
        'sections': {name: {'reference': a.get(name), 'rebuilt': b.get(name)}
                     for name in sorted(a.keys() | b.keys()) if a.get(name) != b.get(name)},
        'artifact_executed': False,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    diff = difflib.unified_diff(printable(old), printable(new),
                                fromfile='reference strings', tofile='rebuilt strings', lineterm='')
    args.output.with_suffix('.strings.diff').write_text('\n'.join(diff) + '\n')
    print(json.dumps({k: v for k, v in result.items() if k != 'sections'}))


if __name__ == '__main__':
    main()
