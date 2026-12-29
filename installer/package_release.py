#!/usr/bin/env python3
"""Release assembly; downloads tool archives, never executes their programs."""
import argparse
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / 'firmware/image'))
from scripts import build_receipt
from scripts.notices.finish import stage_notices
import recipe
from update_trust import check_development_ssh
from product import DISCLAIMER, PRODUCT_NAME

PRIVACY_NOTICE = 'Privacy and support.txt'


def check_app_host(tags):
    if (tags is not None and 'macos-arm64' not in tags) or sys.platform != 'darwin' or platform.machine() != 'arm64':
        raise ValueError('--app requires native arm64 macOS Python and the macos-arm64 target')
    import tkinter  # Fail before downloading/staging if the build Python has no Tk.
    if sys.version_info < (3, 10):
        raise ValueError('app packaging needs Python 3.10+ with Tcl/Tk (not system Python)')


def build_app(stage, out, archive_name):
    """Freeze only the already allowlisted portable stage; never the checkout."""
    with tempfile.TemporaryDirectory(dir=out, prefix='freeze-') as temporary:
        work = Path(temporary)
        python = work / 'venv/bin/python'
        subprocess.run([sys.executable, '-m', 'venv', str(work / 'venv')], check=True)
        subprocess.run([str(python), '-m', 'pip', 'install', '--require-hashes', '--only-binary=:all:',
                        '-r', str(ROOT / 'installer/requirements.txt'),
                        '-r', str(ROOT / 'installer/requirements-build.txt')], check=True)
        env = dict(os.environ, SPOTIDISC_STAGE=str(stage), PYTHONNOUSERSITE='1')
        subprocess.run([str(python), '-m', 'PyInstaller', '--clean', '--noconfirm',
                        '--distpath', str(work / 'dist'), '--workpath', str(work / 'work'),
                        str(ROOT / 'installer/macos-app.spec')], env=env, check=True)
        app = work / 'dist' / f'{PRODUCT_NAME} Installer.app'
        # Refuses incomplete credentials. With no credentials this is ad-hoc only.
        subprocess.run([str(python), str(ROOT / 'installer/sign_macos.py'), str(app)], check=True)
        # Keep the guide outside the signed bundle. dist also contains PyInstaller's
        # unbundled executable tree, so archive only these two entries.
        delivery = work / 'delivery'
        delivery.mkdir()
        app.rename(delivery / app.name)
        shutil.copyfile(stage / PRIVACY_NOTICE, delivery / PRIVACY_NOTICE)
        subprocess.run(['/usr/bin/ditto', '-c', '-k', '--sequesterRsrc',
                        str(delivery), str(out / archive_name)], check=True)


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
    if archive.is_symlink() or (archive.exists() and not archive.is_file()):
        raise ValueError('tool cache entry must be a regular file')
    if not archive.exists() or recipe.sha256(archive) != item['sha256']:
        with tempfile.TemporaryDirectory(dir=cache) as work:
            temporary = Path(work) / archive.name
            with urllib.request.urlopen(config['url_prefix'] + item['name'], timeout=60) as response, temporary.open('xb') as output:
                shutil.copyfileobj(response, output)
            if recipe.sha256(temporary) != item['sha256']:
                raise ValueError('diskOS tool download hash mismatch')
            temporary.replace(archive)
        if recipe.sha256(archive) != item['sha256']:
            raise ValueError('diskOS release archive hash mismatch: ' + str(archive))
    return archive


def source_files(commit):
    output = subprocess.check_output(['git', '-C', str(ROOT), 'ls-tree', '-rz', '--name-only', commit])
    return sorted({Path(p.decode()) for p in output.split(b'\0') if p})


def make_source(destination, commit):
    # Read committed bytes, including modes/links, rather than the working tree.
    committed = subprocess.check_output(['git', '-C', str(ROOT), 'archive', commit])
    with tarfile.open(fileobj=io.BytesIO(committed)) as source, tarfile.open(destination, 'w:gz') as archive:
        for member in source:
            if (member.name == 'docs/DEVICE-LOG.md'
                    or (member.name == 'firmware/init/S98disc_dev_ssh'
                        and not recipe.DEV_SSH)):
                continue
            incoming = source.extractfile(member) if member.isfile() else None
            member.name = 'disc-spotify-source/' + member.name
            archive.addfile(member, incoming)


def stage_components(stage, manifest, source, commit):
    for info in manifest['components'].values():
        relative = info['source']
        destination = stage / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)
        if 'float' in info:
            mode = info['float']
            if mode not in ('soft', 'hard'):
                raise ValueError('invalid component float mode')
            (destination.parent / 'FLOAT').write_text(mode + '\n')
    check_development_ssh(stage, manifest)
    for relative in source_files(commit):
        if relative in (Path('ui/COPYING'), Path('helper/COPYING')) or relative.parts[:2] == ('ui', 'licenses'):
            destination = stage / 'notices' / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / relative, destination)
            continue
        if relative.parts[0] not in {'firmware', 'installer', 'docs'}:
            continue
        if relative.parts[0] == 'firmware' and relative.parts[1] not in {'image', 'update'}:
            continue
        if 'tests' in relative.parts or relative == Path('docs/DEVICE-LOG.md'):
            continue
        if relative == Path('installer/install.sh') or relative.parts[:2] == ('installer', 'art'):
            continue
        if relative.parts[:3] == ('firmware', 'update', 'keys'):
            continue  # Only the exact selected trust set is delivered below.
        destination = stage / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)
    guide = stage / 'docs/PRIVACY.md'
    if not guide.is_file() or not guide.read_bytes().strip():
        raise ValueError('missing or empty privacy and support guide')
    shutil.copyfile(guide, stage / PRIVACY_NOTICE)
    keys = stage / 'firmware/update/keys'
    keys.mkdir(parents=True, exist_ok=True)
    for name, path in recipe.update_trust.public_keys(ROOT).items():
        shutil.copy2(path, keys / name)
    (stage / 'firmware/update/base-epoch').write_text(str(manifest['update_base_epoch']) + '\n')
    shutil.copy2(ROOT / 'firmware/VERSION', stage / 'firmware/VERSION')
    if (stage / 'firmware/VERSION').read_text().strip() != manifest['version']:
        raise ValueError('version changed during packaging')
    # A concurrent rebuild or key rotation may have changed the inputs
    # between preflight and the final staged copy.
    recipe.check_diskos_payload(stage)
    for info in manifest['components'].values():
        if recipe.sha256(stage / info['source']) != info['sha256']:
            raise ValueError('component changed during packaging: ' + info['source'])
    if {p.name: recipe.sha256(p) for p in keys.iterdir()} != manifest['update_public_keys']:
        raise ValueError('update key set changed during packaging')
    (stage / 'component-manifest.json').write_bytes(recipe.encoded(manifest))
    check_development_ssh(stage, manifest)
    for name in ['LICENSE', 'THIRD_PARTY.md']:
        shutil.copy2(ROOT / name, stage / name)
    shutil.copy2(source, stage / source.name)
    (stage / 'SOURCE_COMMIT').write_text(commit + '\n')
    (stage / 'README.txt').write_text(f'{PRODUCT_NAME} pre-release installer.\n{DISCLAIMER}\n'
        f'Read {PRIVACY_NOTICE} before installing or signing in.\n'
        'See notices/ for UI and helper licenses and native/helper Cargo dependency reports.\n'
        'See docs/INSTALL.md. Python 3.10+ required; Docker is not required.\n'
        'Firmware images and the official FiiO zip must never be redistributed.\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cache', type=Path, default=ROOT / 'build/upstream/releases')
    parser.add_argument('--notices', type=Path, help='completed local Cargo notice directory')
    parser.add_argument('--platform', action='append', choices=['linux-x86_64', 'macos-arm64', 'windows-x86_64'])
    parser.add_argument('--app', action='store_true', help='also freeze a double-click macOS app (native arm64 macOS only)')
    args = parser.parse_args()
    if args.app:
        check_app_host(args.platform)
    commit = build_receipt.clean_commit(ROOT)
    if not commit:
        raise ValueError('release packaging requires a clean tracked tree at HEAD and no untracked build sources')
    manifest = recipe.component_manifest(ROOT)
    build_receipt.verify(ROOT, commit, manifest)
    out = ROOT / 'dist'
    out.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out, prefix='release-') as temporary:
        work = Path(temporary)
        outputs = assemble(args, manifest, work, commit)
        sums = work / 'SHA256SUMS'
        sums.write_text(''.join(f'{recipe.sha256(p)}  {p.name}\n' for p in sorted(outputs)))
        # Only one writer can replace the archives and publish the completion
        # marker. A failed assembly above leaves the previous release intact.
        lock = out / '.publishing'
        lock.mkdir()
        try:
            if build_receipt.clean_commit(ROOT) != commit:
                raise ValueError('checkout changed during packaging; restore a clean tracked tree and retry')
            (out / sums.name).unlink(missing_ok=True)
            for path in outputs:
                path.replace(out / path.name)
            sums.replace(out / sums.name)
        finally:
            lock.rmdir()
    print(out)


def assemble(args, manifest, out, commit):
    version = manifest['version']
    suffix = '-devssh' if manifest.get('development_ssh_at_boot') else '-devkey' if manifest.get('development_update_key') else ''
    source = out / f'disc-spotify-{version}{suffix}-source.tar.gz'
    make_source(source, commit)
    outputs = [source]
    with tempfile.TemporaryDirectory(dir=out, prefix='package-') as temp:
        stage = Path(temp) / 'disc-spotify'
        stage.mkdir()
        stage_components(stage, manifest, source, commit)
        reports = args.notices or ROOT / 'build/dependency-notices'
        if args.notices is None and not reports.exists():
            # Reserve the normal cache for one generator. Docker may write
            # root-owned directories that a host temporary cleanup cannot remove.
            reports.mkdir(parents=True)
            subprocess.run([str(ROOT / 'scripts/generate-dependency-notices.sh'), str(reports)], check=True)
        (stage / 'notices').mkdir(exist_ok=True)
        stage_notices(ROOT, reports, stage / 'notices/cargo')
        component = out / f'disc-spotify-{version}{suffix}-components.tar.gz'
        with tarfile.open(component, 'w:gz') as archive:
            archive.add(stage, arcname='disc-spotify')
        outputs.append(component)
        for tag in args.platform or ['linux-x86_64', 'macos-arm64', 'windows-x86_64']:
            hoststage = Path(temp) / tag
            shutil.copytree(stage, hoststage)
            if not tag.startswith('windows'):
                shutil.copy2(ROOT / 'installer/install.sh', hoststage / 'install.sh')
                guide = hoststage / 'README.txt'
                guide.write_text('Open a terminal here and run: sh install.sh\n'
                                 'Build without USB: sh install.sh build --download\n\n' + guide.read_text())
            tools = hoststage / 'firmware/image/upstream'
            unpack_tools(download_tools(tag, args.cache), tools)
            vendor = tools / 'vendor' / tag
            for name in ['usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin']:
                executable = name + '.exe' if tag.startswith('windows') and not name.endswith('.bin') else name
                if not (vendor / executable).is_file():
                    raise ValueError(f'missing release tool: {tag}/{executable}')
            # Full per-file transport manifest, including native DLLs/dylibs.
            hashes = {p.relative_to(hoststage).as_posix(): recipe.sha256(p) for p in sorted(hoststage.rglob('*')) if p.is_file()}
            (hoststage / 'PACKAGE-SHA256.json').write_bytes(recipe.encoded(hashes))
            installer = out / f'disc-spotify-{version}-installer-{tag}{suffix}.zip'
            with zipfile.ZipFile(installer, 'w', zipfile.ZIP_DEFLATED) as archive:
                for path in sorted(hoststage.rglob('*')):
                    if path.is_file():
                        archive.write(path, str(Path('disc-spotify') / path.relative_to(hoststage)))
            outputs.append(installer)
            if args.app and tag == 'macos-arm64':
                app = out / f'disc-spotify-{version}-app-{tag}{suffix}.zip'
                build_app(hoststage, out, app.name)
                outputs.append(app)
    return outputs


if __name__ == '__main__':
    main()
