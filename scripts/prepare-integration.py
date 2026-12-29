#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Prepare an offline, pinned UI build plus a small source overlay for a firmware host."""
from __future__ import annotations
import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODULE_FILES = (
    'spotify.c', 'spotify.h', 'spotify_ipc.c', 'spotify_ipc.h',
    'catalog_ipc.c', 'catalog_ipc.h', 'spotify_catalog.c', 'spotify_catalog.h',
    'spotify_gate.c', 'spotify_gate.h',
    'spotify_art.c', 'spotify_art.h', 'spotify_keyboard.c', 'spotify_keyboard.h',
    'spotify_json.h', 'spotify_paths.h', 'product.h', 'local_handoff.c', 'local_handoff.h',
)


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def git(source: Path, *args: str) -> bytes:
    return subprocess.check_output(['git', '-C', str(source), *args], stderr=subprocess.PIPE)


def regular(path: Path) -> bytes:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f'expected regular source file: {path}')
    return path.read_bytes()


def validate_source(source: Path, flavor: dict) -> None:
    upstream = flavor['upstream']
    if git(source, 'rev-parse', 'HEAD').decode().strip() != upstream['commit']:
        raise ValueError('source HEAD does not match the pinned upstream commit')
    if git(source, 'rev-parse', 'HEAD:ui').decode().strip() != upstream['ui_tree']:
        raise ValueError('source UI tree does not match the pin')
    if git(source, 'status', '--porcelain', '--untracked-files=all', '--', 'ui'):
        raise ValueError('source ui/ must be clean (including untracked build files)')
    for name, expected in flavor['preimages'].items():
        if sha(regular(source / name)) != expected:
            raise ValueError(f'upstream preimage mismatch: {name}')


def unpack_ui(archive: bytes, output: Path) -> None:
    # No tar extraction primitive: only regular files below ui/ are admitted.
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        for member in tar:
            name = Path(member.name)
            if name.is_absolute() or '..' in name.parts or not name.parts or name.parts[0] != 'ui':
                raise ValueError(f'unsafe source archive entry: {member.name}')
            if member.isdir():
                (output / name).mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                target = output / name
                target.parent.mkdir(parents=True, exist_ok=True)
                stream = tar.extractfile(member)
                assert stream is not None
                target.write_bytes(stream.read())
                target.chmod(0o755 if member.mode & 0o111 else 0o644)
            else:
                raise ValueError(f'unsupported source archive entry: {member.name}')


def module_files(root: Path) -> dict[str, bytes]:
    files = {f'ui/{name}': regular(root / 'ui' / name) for name in MODULE_FILES}
    for path in sorted((root / 'ui/spotify').glob('*.[ch]')):
        files['ui/spotify/' + path.name] = regular(path)
    if not any(name.startswith('ui/spotify/') for name in files):
        raise ValueError('missing Spotify module parts')
    for name in ('spotidisc_host.c', 'spotidisc_host.h', 'spotidisc_catalog.c'):
        files['ui/' + name] = regular(root / 'integrations/host' / name)
    files['ui/tools/disc_spotify_artdec.c'] = regular(root / 'ui/tools/diskos_artdec.c')
    return files


def write_tar(path: Path, files: dict[str, bytes]) -> None:
    with tarfile.open(path, 'w', format=tarfile.PAX_FORMAT) as tar:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo(name)
            info.mode = 0o644
            info.size = len(data)
            info.mtime = 0
            tar.addfile(info, io.BytesIO(data))


def prepare(source: Path, output: Path, flavor_dir: Path, root: Path = ROOT) -> dict:
    if output.exists() or output.is_symlink():
        raise ValueError('output must not exist; never modify an existing source/build tree')
    flavor = json.loads(regular(flavor_dir / 'flavor.json'))
    patch = regular(flavor_dir / 'hooks.patch')
    if sha(patch) != flavor['patch_sha256']:
        raise ValueError('adapter patch hash mismatch')
    validate_source(source, flavor)
    modules = module_files(root)
    output.parent.mkdir(parents=True, exist_ok=True)
    # Build fully before publishing. A failed check leaves no partial output.
    with tempfile.TemporaryDirectory(prefix='.spotidisc-', dir=output.parent) as temp:
        stage = Path(temp) / 'stage'
        stage.mkdir()
        unpack_ui(git(source, 'archive', '--format=tar', flavor['upstream']['commit'], 'ui'), stage)
        # All touched inputs are hash-checked. git apply has no fuzz fallback.
        subprocess.run(['git', 'apply', '--check', '-'], cwd=stage, input=patch, check=True, capture_output=True)
        subprocess.run(['git', 'apply', '-'], cwd=stage, input=patch, check=True, capture_output=True)
        for name, expected in flavor['postimages'].items():
            if sha(regular(stage / name)) != expected:
                raise ValueError(f'adapter postimage mismatch: {name}')
        for name, data in modules.items():
            if (stage / name).exists():
                raise ValueError(f'module would overwrite upstream: {name}')
            (stage / name).parent.mkdir(parents=True, exist_ok=True)
            (stage / name).write_bytes(data)
        overlay = {name: regular(stage / name) for name in flavor['postimages']}
        overlay.update(modules)
        overlay['COPYING.ui'] = regular(root / 'ui/COPYING')
        overlay['LICENSE.tools'] = regular(root / 'LICENSE')
        overlay['NOTICE.txt'] = (
            'Riffnook UI source overlay. UI and adapters: GPL-3.0-or-later.\n'
            'Build tools: MIT. Preserve the copyright notices in each source.\n'
            'Apply only to the upstream commit recorded in integration.json.\n'
            'The overlay is not complete corresponding source: retain the pinned\n'
            'upstream checkout, its dependency sources/licenses, and Riffnook source.\n'
        ).encode()
        receipt = {
            'schema': 1, 'flavor': flavor['id'], 'base': flavor['base'],
            'compat': flavor['compat'], 'upstream': flavor['upstream'],
            'status': flavor['status'], 'runtime_contract': flavor['runtime_contract'],
            'patch_sha256': sha(patch),
            'files': {name: sha(data) for name, data in sorted(overlay.items())},
            'build_files': {str(p.relative_to(stage)): sha(regular(p))
                            for p in sorted((stage / 'ui').rglob('*')) if p.is_file()},
            'qualification': {'device': False, 'signed_release': False},
        }
        metadata = (json.dumps(receipt, indent=2) + '\n').encode()
        (stage / 'integration.json').write_bytes(metadata)
        overlay['integration.json'] = metadata
        overlay['upstream-preimages.json'] = (json.dumps(flavor['preimages'], indent=2) + '\n').encode()
        write_tar(stage / 'overlay.tar', overlay)
        stage.rename(output)
    return receipt


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--flavor', choices=['diskos', 'disco'], required=True)
    parser.add_argument('--source', type=Path, required=True, help='clean upstream Git checkout at the pinned commit')
    parser.add_argument('--out', type=Path, required=True, help='new host build directory')
    args = parser.parse_args()
    try:
        receipt = prepare(args.source.resolve(), args.out.absolute(), ROOT / 'integrations/flavors' / args.flavor)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'integration refused: {error}\n')
    print(f"Prepared {receipt['flavor']} source overlay: {args.out}")
    print('Source integration only; no firmware installation or device qualification.')


if __name__ == '__main__':
    main()
