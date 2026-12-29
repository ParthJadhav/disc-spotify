"""Freeze a native Windows installer using the already published device build."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

from package_release import (PRIVACY_NOTICE, PRODUCT_NAME, ROOT, build_receipt,
                             download_tools, make_source, recipe, unpack_tools)

# One immutable device release, including the matching source, notices and trust set.
VERSION = '0.1.0-alpha.2'
REVISION = '184d6c8808f6c7c1ab950be362e6c7375d7597a3'
COMPONENTS = f'disc-spotify-{VERSION}-components.tar.gz'
SHA256 = '758cd4e01685b1ffb49c760fea6f4baf8cd0b59b0b3f5a4bf80a244cd26fbf6f'
TAG = 'windows-x86_64'
NAME = f'{PRODUCT_NAME} Installer'
UPSTREAM = ROOT / 'firmware/image/upstream'


def stage_release(components, tools, work):
    if recipe.sha256(components) != SHA256:
        raise ValueError('Windows component archive checksum mismatch')
    with tarfile.open(components) as archive:
        archive.extractall(work, filter='data')
    stage = work / 'disc-spotify'
    if (stage / 'SOURCE_COMMIT').read_text().strip() != REVISION:
        raise ValueError('Unexpected device revision')
    manifest = recipe.component_manifest(stage)
    if manifest['version'] != VERSION or recipe.update_trust.development():
        raise ValueError('Expected the production device component set')
    recipe.update_trust.check_development_ssh(stage, manifest)
    # The executable embeds the current Python modules. Keep the original
    # source tarball but never import loose Python from the component archive.
    shutil.rmtree(stage / 'installer')
    (stage / 'installer').mkdir()
    shutil.copyfile(ROOT / 'installer/soft-orbit.png', stage / 'installer/soft-orbit.png')
    shutil.copyfile(ROOT / 'docs/INSTALL.md', stage / 'docs/INSTALL.md')
    for path in (stage / 'firmware').rglob('*.py'):
        path.unlink()
    (stage / 'README.txt').unlink()
    upstream = stage / 'firmware/image/upstream'
    unpack_tools(tools, upstream)
    return stage


def freeze(work, revision):
    # Use the pinned upstream frozen-build contract. No environment or CLI
    # switch can enable a source checkout or a non-native runtime.
    hook = work / 'capabilities.py'
    hook.write_text('from diskos_installer import _build_capabilities as capabilities\n'
                    'capabilities.WINDOWS_FLASH = True\n'
                    f'capabilities.SOURCE_COMMIT = {revision!r}\n', encoding='ascii')
    subprocess.run([
        sys.executable, '-I', '-m', 'PyInstaller', '--noconfirm', '--onedir', '--windowed',
        '--name', NAME, '--icon', str(ROOT / 'installer/art/record.ico'),
        '--specpath', str(work), '--workpath', str(work / 'freeze'), '--distpath', str(work / 'app'),
        '--paths', str(UPSTREAM), '--paths', str(UPSTREAM.parent), '--runtime-hook', str(hook),
        '--exclude-module', 'diskos_installer.gui', '--exclude-module', 'usb',
        '--hidden-import', 'diskos_installer.__main__', str(ROOT / 'installer/windows_entry.py')
    ], check=True)
    return work / 'app' / NAME


def check_app(executable, *args, expected=0):
    result = subprocess.run([executable, *args], input=b'', capture_output=True, timeout=900)
    if result.returncode != expected or (expected == 1 and b'assignment gate closed' not in result.stderr):
        raise RuntimeError(f'{args[0]} exited {result.returncode}: {result.stderr.decode(errors="replace")}')


def main():
    from diskos_installer import flash_child, platform_probe
    from disc_installer import obtain_firmware
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verify-image', action='store_true',
                        help='download the pinned official firmware and test the complete build without USB')
    args = parser.parse_args()
    if not platform_probe.windows_native_runtime():
        raise SystemExit('Build the Windows app with native x64 Windows Python')
    revision = build_receipt.clean_commit(ROOT)
    if not revision or (ROOT / 'firmware/VERSION').read_text().strip() != VERSION:
        raise SystemExit('A clean matching checkout is required')
    output = ROOT / 'dist'
    output.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        work = Path(tmp)
        url = f'https://github.com/ParthJadhav/disc-spotify/releases/download/v{VERSION}/{COMPONENTS}'
        components = work / COMPONENTS
        with urllib.request.urlopen(url, timeout=120) as src, components.open('xb') as dest:
            shutil.copyfileobj(src, dest)
        tools = download_tools(TAG, ROOT / 'build/upstream/releases')
        stage = stage_release(components, tools, work)
        app = freeze(work, revision)
        shutil.copyfile(stage / PRIVACY_NOTICE, app / PRIVACY_NOTICE)
        shutil.copyfile(ROOT / 'docs/INSTALL.md', app / 'INSTALL.md')
        (app / 'INSTALLER_COMMIT').write_text(revision + '\n', encoding='ascii')
        make_source(app / 'installer-source.tar.gz', revision)
        # Preserve the exact PE files, DLL layout, writer, source and notices.
        shutil.move(stage, app / '_internal/release')
        name = f'disc-spotify-{VERSION}-app-{TAG}'
        archive = Path(shutil.make_archive(str(work / name), 'zip', app.parent, app.name))
        extracted = work / 'Clean install'
        with zipfile.ZipFile(archive) as bundle:
            bundle.extractall(extracted)
        executable = extracted / NAME / f'{NAME}.exe'
        check_app(executable, '--self-check')
        check_app(executable, flash_child.CHILD_MODE, '0' * 64, expected=1)
        if args.verify_image:
            firmware = obtain_firmware(None, True, work / 'stock')
            check_app(executable, '--check-image', firmware)
            print('Verified the complete Windows image build without USB.')
        if build_receipt.clean_commit(ROOT) != revision:
            raise ValueError('Checkout changed during packaging')
        shutil.copyfile(archive, output / archive.name)
        print(f'{recipe.sha256(archive)}  {archive.name}')


if __name__ == '__main__':
    main()
