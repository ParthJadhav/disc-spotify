#!/usr/bin/env python3
"""Release assembly; downloads tool archives, never executes their programs."""
import argparse
import io
import json
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'firmware/image'))
import recipe


def safe_name(name):
    path = PurePosixPath(name)
    if path.is_absolute() or '..' in path.parts or '\\' in name:
        raise ValueError('unsafe archive member: ' + name)
    return path


def unpack_tools(archive, target):
    """Copy allowlisted release tool/source paths; never extract arbitrary links."""
    allowed = {'vendor', 'corresponding-source', 'licenses', 'src', 'flash', 'build', 'spl-src', 'udev'}
    if archive.suffix == '.zip':
        with zipfile.ZipFile(archive) as source:
            rows = [(i.filename, i, bool(i.external_attr >> 16 & 0o111)) for i in source.infolist() if not i.is_dir()]
            copy_members(source, rows, target, allowed, zipped=True)
    else:
        with tarfile.open(archive) as source:
            rows = [(i.name, i, bool(i.mode & 0o111)) for i in source.getmembers() if i.isfile()]
            copy_members(source, rows, target, allowed, zipped=False)


def copy_members(source, rows, target, allowed, zipped):
    for name, member, executable in rows:
        parts = safe_name(name).parts
        # Windows onedir data can be under _internal; native vendor paths identify
        # the namespace and the other retained source/license directories share it.
        index = next((i for i, part in enumerate(parts) if part in allowed), None)
        if index is None:
            continue
        relative = Path(*parts[index:])
        if relative.parts[0] in {'src', 'flash', 'build', 'udev'}:
            continue  # already vendored from the exact source commit
        destination = target / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        with (source.open(member) if zipped else source.extractfile(member)) as incoming, destination.open('wb') as output:
            shutil.copyfileobj(incoming, output)
        destination.chmod(0o755 if executable else 0o644)


def download_tools(tag, cache):
    config = json.loads((ROOT / 'installer/upstream-releases.json').read_text())
    item = config['assets'][tag]
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / item['name']
    if not archive.exists():
        temporary = archive.with_suffix(archive.suffix + '.partial')
        try:
            with urllib.request.urlopen(config['url_prefix'] + item['name'], timeout=60) as response, temporary.open('wb') as output:
                shutil.copyfileobj(response, output)
            if recipe.sha256(temporary) != item['sha256']:
                raise ValueError('diskOS tool download hash mismatch')
            temporary.replace(archive)
        finally:
            temporary.unlink(missing_ok=True)
    if recipe.sha256(archive) != item['sha256']:
        raise ValueError('diskOS release archive hash mismatch: ' + str(archive))
    return archive


def source_files():
    output = subprocess.check_output(['git', '-C', str(ROOT), 'ls-files', '-z', '--cached', '--others', '--exclude-standard'])
    return sorted({Path(p.decode()) for p in output.split(b'\0') if p})


def make_source(destination):
    with tarfile.open(destination, 'w:gz') as archive:
        for relative in source_files():
            path = ROOT / relative
            if path.is_file():
                archive.add(path, arcname=str(Path('disc-spotify-source') / relative), recursive=False)


def stage_components(stage, manifest, source):
    for info in manifest['components'].values():
        relative = info['source']
        destination = stage / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)
    for relative in ['firmware/image', 'firmware/update', 'installer']:
        shutil.copytree(ROOT / relative, stage / relative, dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns('__pycache__', 'tests'))
    shutil.copy2(ROOT / 'firmware/VERSION', stage / 'firmware/VERSION')
    (stage / 'component-manifest.json').write_bytes(recipe.encoded(manifest))
    for name in ['LICENSE', 'THIRD_PARTY.md']:
        shutil.copy2(ROOT / name, stage / name)
    shutil.copytree(ROOT / 'docs', stage / 'docs')
    shutil.copy2(source, stage / source.name)
    (stage / 'README.txt').write_text('DISC Spotify pre-release; unofficial, Spotify Premium required.\n'
        'See docs/INSTALL.md. Python 3.10+ required; Docker is not required.\n'
        'Create a venv, then pip install --require-hashes -r installer/requirements.txt.\n'
        'Build only: python installer/disc_installer.py build --firmware <your-FiiO-zip>\n'
        'Firmware images and the official FiiO zip must never be redistributed.\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cache', type=Path, default=ROOT / 'build/upstream/releases')
    parser.add_argument('--platform', action='append', choices=['linux-x86_64', 'macos-arm64', 'windows-x86_64'])
    args = parser.parse_args()
    manifest = recipe.component_manifest(ROOT)
    out = ROOT / 'dist'
    out.mkdir(exist_ok=True)
    version = recipe.VERSION
    source = out / f'disc-spotify-{version}-source.tar.gz'
    make_source(source)
    with tempfile.TemporaryDirectory(dir=out, prefix='package-') as temp:
        stage = Path(temp) / 'disc-spotify'
        stage.mkdir()
        stage_components(stage, manifest, source)
        component = out / f'disc-spotify-{version}-components.tar.gz'
        with tarfile.open(component, 'w:gz') as archive:
            archive.add(stage, arcname='disc-spotify')
        for tag in args.platform or ['linux-x86_64', 'macos-arm64', 'windows-x86_64']:
            hoststage = Path(temp) / tag
            shutil.copytree(stage, hoststage)
            tools = hoststage / 'firmware/image/upstream'
            unpack_tools(download_tools(tag, args.cache), tools)
            vendor = tools / 'vendor' / tag
            for name in ['usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin']:
                executable = name + '.exe' if tag.startswith('windows') and not name.endswith('.bin') else name
                if not (vendor / executable).is_file():
                    raise ValueError(f'missing release tool: {tag}/{executable}')
            # Full per-file transport manifest, including native DLLs/dylibs.
            hashes = {str(p.relative_to(hoststage)): recipe.sha256(p) for p in sorted(hoststage.rglob('*')) if p.is_file()}
            (hoststage / 'PACKAGE-SHA256.json').write_bytes(recipe.encoded(hashes))
            with zipfile.ZipFile(out / f'disc-spotify-{version}-installer-{tag}.zip', 'w', zipfile.ZIP_DEFLATED) as archive:
                for path in sorted(hoststage.rglob('*')):
                    if path.is_file():
                        archive.write(path, str(Path('disc-spotify') / path.relative_to(hoststage)))
    sums = {p.name: recipe.sha256(p) for p in sorted(out.iterdir()) if p.is_file() and p.name != 'SHA256SUMS'}
    (out / 'SHA256SUMS').write_text(''.join(f'{digest}  {name}\n' for name, digest in sums.items()))
    print(out)


if __name__ == '__main__':
    main()
