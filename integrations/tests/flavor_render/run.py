#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Render SpotiDisc inside each prepared flavor UI (real flavor sources, scripted native replies).

usage: python3 integrations/tests/flavor_render/run.py --out build/flavor-render-<tag> [--flavor diskos|disco ...]

The prepared tree (build/integration-<flavor>-ui-<DEFAULT_TREE>-source by default) is hash-checked with build-integration.py's
validate_prepared, mounted read-only into the existing offline build container, copied to scratch there and built
with that image's native gcc. Frames (PNG, outside the round glass masked) and a contact sheet per flavor land in OUT.
PHYSICALLY CIRCULAR 360x360: this is a host render, not device or hardware proof.
"""
from __future__ import annotations
import argparse
import importlib.util
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
# (preset, variant, font size) per flavor. diskOS: 0 halo (default) at all three font sizes, halo light, 3 terminal and
# 7 zine. Disco: 8 Ring, 9 Braun, 10 Disco (default), 11 Null and 12 Squash, each at all three font sizes, plus Ring and
# Braun light.
CASES = {
    'diskos': [(0, 0, 0), (0, 0, 1), (0, 0, 2), (0, 1, 1), (3, 0, 1), (7, 0, 1)],
    'disco': [(p, 0, f) for p in (8, 9, 10, 11, 12) for f in (0, 1, 2)] + [(8, 1, 1), (9, 1, 1)],
}

# r7: radial hit-area layout and launcher padding, plus Disco Null drawer exclusion.
DEFAULT_TREE = {'diskos': 'r7', 'disco': 'r7'}


def load_build():
    spec = importlib.util.spec_from_file_location('build_integration', ROOT / 'scripts/build-integration.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def run_flavor(flavor: str, prepared: Path, out: Path, context: str, image: str) -> bool:
    receipt = load_build().validate_prepared(prepared)
    if receipt['flavor'] != flavor:
        raise ValueError(f'{prepared} is a {receipt["flavor"]} tree, not {flavor}')
    frames = out / flavor / 'frames'
    frames.mkdir(parents=True)
    cases = ' '.join(f'{p}:{v}:{f}' for p, v, f in CASES[flavor])
    command = rf'''
set -u
cp -R /source /tmp/ui && cd /tmp/ui
make -j4 -f /driver/flavor_render.mk UI=/tmp/ui FLAVOR={flavor} DRIVER=/driver/flavor_render.c flavor-render \
    > /out/build.log 2>&1 || {{ tail -60 /out/build.log; exit 3; }}
status=0
for c in {cases}; do
    IFS=: read p v f <<EOF
$c
EOF
    rm -f /tmp/ui/flavor_render_build/diskos.conf
    /tmp/ui/flavor_render_build/flavor-render "$p" "$v" "$f" /out/frames || status=1
done
exit $status
'''
    result = subprocess.run([
        'docker', '--context', context, 'run', '--rm', '--network', 'none', '--cpus', '4', '--memory', '3g',
        '-v', f'{prepared / "ui"}:/source:ro', '-v', f'{HERE}:/driver:ro', '-v', f'{out / flavor}:/out',
        image, 'bash', '-c', command,
    ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (out / flavor / 'report.txt').write_text(result.stdout)
    print(f'== {flavor} ({receipt["upstream"]["tag"]} {receipt["upstream"]["commit"][:12]})')
    print(result.stdout, end='')
    if result.returncode == 3:
        raise SystemExit(f'{flavor}: host build failed; see {out / flavor / "build.log"}')
    subprocess.run([sys.executable, str(ROOT / 'scripts/render-ui.py'), str(frames), str(out / flavor / 'png'), '*'], check=True)
    return result.returncode == 0


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--out', type=Path, required=True, help='a new directory')
    parser.add_argument('--flavor', action='append', choices=sorted(CASES))
    parser.add_argument('--prepared', type=Path, action='append', help='prepared tree per --flavor, in order')
    parser.add_argument('--docker-context', default='colima-disc-browser')
    parser.add_argument('--image', default='disc-devkit:phone-auth')
    args = parser.parse_args()
    if args.out.exists():
        raise SystemExit('--out must not exist')
    flavors = args.flavor or sorted(CASES)
    prepared = args.prepared or [ROOT / f'build/integration-{f}-ui-{DEFAULT_TREE[f]}-source' for f in flavors]
    if len(prepared) != len(flavors):
        raise SystemExit('give one --prepared per --flavor')
    results = {f: run_flavor(f, p.resolve(), args.out.resolve(), args.docker_context, args.image) for f, p in zip(flavors, prepared)}
    for flavor, ok in results.items():
        print(f'{flavor}: {"PASS" if ok else "FAIL"}')
    raise SystemExit(0 if all(results.values()) else 1)


if __name__ == '__main__':
    main()
