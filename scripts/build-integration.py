#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Cross-build a prepared flavor UI and its separate Spotify artwork decoder."""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def validate_prepared(prepared: Path) -> dict:
    receipt = json.loads((prepared / 'integration.json').read_text())
    expected = receipt['build_files']
    actual = {str(p.relative_to(prepared)) for p in (prepared / 'ui').rglob('*') if not p.is_dir()}
    if actual != set(expected):
        raise ValueError('prepared source file set changed; prepare a fresh tree')
    for name, digest in expected.items():
        path = prepared / name
        if path.is_symlink() or not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f'prepared source changed: {name}')
    return receipt


def build(prepared: Path, output: Path, context: str, image: str, volume: str) -> None:
    receipt = validate_prepared(prepared)
    if output.exists() or output.is_symlink():
        raise ValueError('build output must not exist')
    output.mkdir(parents=True)
    command = r'''
set -eu
cp -R /source /tmp/spotidisc-ui
cd /tmp/spotidisc-ui
make -j4 mq_ui disc-spotify-artdec CROSS=/stage/sdk/bin/mipsel-linux-muslsf- \
    EXTRA_CFLAGS='-mips32r2 -msoft-float -mnan=2008' \
    CC='/stage/sdk/bin/mipsel-linux-muslsf-gcc -mips32r2 -msoft-float -mnan=2008' \
    > /out/build.log 2>&1 || { tail -40 /out/build.log; exit 1; }
cp mq_ui disc-spotify-artdec /out/
'''
    subprocess.run([
        'docker', '--context', context, 'run', '--rm', '--network', 'none',
        '--cpus', '4', '--memory', '2g',
        '-v', f'{prepared / "ui"}:/source:ro', '-v', f'{output}:/out',
        '-v', f'{volume}:/stage:ro', image, 'sh', '-c', command,
    ], check=True)
    binaries = {}
    for name in ('mq_ui', 'disc-spotify-artdec'):
        path = output / name
        subprocess.run([sys.executable, str(ROOT / 'scripts/check-mips-elf.py'), '--float', 'soft', str(path)], check=True)
        binaries[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    result = {'integration': receipt, 'artifacts': binaries,
              'validation': 'MIPS cross-build and static ELF checks only; no device qualification'}
    (output / 'build.json').write_text(json.dumps(result, indent=2) + '\n')
    (output / 'SHA256SUMS').write_text(''.join(f'{digest}  {name}\n' for name, digest in binaries.items()))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prepared', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--docker-context', default='colima-disc-browser')
    parser.add_argument('--image', default='disc-devkit:phone-auth')
    parser.add_argument('--sdk-volume', default='disc-softfloat-sdk')
    args = parser.parse_args()
    try:
        build(args.prepared.resolve(), args.output.absolute(), args.docker_context, args.image, args.sdk_volume)
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'integration build failed: {error}\n')
    print(f'Built UI and decoder: {args.output}; host-only validation.')


if __name__ == '__main__':
    main()
