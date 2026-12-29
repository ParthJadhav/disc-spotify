"""Tie local release binaries to a clean checkout. These records are not signatures."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

OUTPUTS = {
    'ui': ('mq_ui', 'diskos-artdec'),
    'native': ('disc-resident-service',),
    'helper': ('disc-audio',),
    'updater': ('disc-update',),
}


def clean_commit(root):
    # A source export inside some other repository must not inherit its HEAD.
    if not (root / '.git').exists():
        return None
    git = ['git', '-C', str(root)]
    try:
        commit = subprocess.check_output(git + ['rev-parse', '--verify', 'HEAD'], text=True).strip()
        if subprocess.check_output(git + ['status', '--porcelain', '--untracked-files=no']):
            return None
        # E.g. an extra LVGL source can be picked up by make but omitted by git archive.
        if subprocess.check_output(git + ['ls-files', '--others', '--exclude-standard',
                                          '--', 'ui', 'native', 'helper', 'firmware', 'installer', 'scripts']):
            return None
        return commit
    except (FileNotFoundError, subprocess.CalledProcessError):
        pass
    return None


def receipt(out, component):
    return out / f'build-{component}.json'


def begin(root, out, component):
    # Even a failed or interrupted rebuild invalidates the previous set.
    receipt(out, component).unlink(missing_ok=True)
    return clean_commit(root)


def finish(root, out, component, commit):
    if not commit:
        return  # Local builds from source exports or edited trees still work.
    hashes = {}
    for name in OUTPUTS[component]:
        path = out / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'missing regular build output: {path}')
        hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    if clean_commit(root) != commit:
        raise ValueError('checkout changed during build; rebuild from a clean revision')
    with tempfile.TemporaryDirectory(dir=out) as directory:
        tmp = Path(directory) / 'receipt'
        tmp.write_text(json.dumps({'commit': commit, 'sha256': hashes}, sort_keys=True) + '\n')
        tmp.replace(receipt(out, component))


def verify(root, commit, manifest):
    # Match the already validated transport hashes. Staging checks them again.
    hashes = {item['source'].removeprefix('build/'): item['sha256']
              for item in manifest['components'].values() if item['source'].startswith('build/')}
    verify_hashes(root / 'build', commit, hashes, OUTPUTS)


def verify_hashes(build, commit, hashes, components):
    remaining = hashes.copy()
    for component in components:
        path = receipt(build / component, component)
        expected = {name: remaining.pop(f'{component}/{name}', None) for name in OUTPUTS[component]}
        error = f'missing or stale build record for {component}; run scripts/build-{component}.sh'
        if None in expected.values() or path.is_symlink() or not path.is_file():
            raise ValueError(error)
        try:
            record = json.loads(path.read_bytes())
        except (OSError, ValueError) as exc:
            raise ValueError(error) from exc
        if record != {'commit': commit, 'sha256': expected}:
            raise ValueError(error)
    if remaining:
        raise ValueError('unrecorded release binaries: ' + ', '.join(sorted(remaining)))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('component', choices=OUTPUTS)
    parser.add_argument('out', type=Path)
    parser.add_argument('commit', nargs='?', help='finish a build started without this argument')
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    if args.commit is None:
        print(begin(root, args.out, args.component) or '')
    else:
        finish(root, args.out, args.component, args.commit)
