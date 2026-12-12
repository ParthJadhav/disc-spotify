"""Opt-in smoke test using pinned diskOS tools and synthetic data. No firmware or USB."""
import argparse
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'installer'))
import disc_installer as cli
import package_release as package
from diskos_installer import bundle, imagebuild, platform_probe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cache', type=Path, default=ROOT / 'build/upstream/releases')
    args = parser.parse_args()
    tag = platform_probe.host_tag()
    if tag.startswith('windows-') and not platform_probe.windows_native_runtime():
        raise RuntimeError('Use native x86-64 Windows CPython')
    archive = package.download_tools(tag, args.cache)
    # Exercise paths with spaces and Windows drive letters through the same
    # pseudo-file pack and strict export used for the stock image.
    with tempfile.TemporaryDirectory(prefix='Installer test ') as temporary:
        stage = Path(temporary).resolve()
        tools = stage / 'firmware/image/upstream'
        package.unpack_tools(archive, tools)
        hashes = {p.relative_to(stage).as_posix(): cli.recipe.sha256(p)
                  for p in (tools / 'vendor').rglob('*') if p.is_file()}
        (stage / 'PACKAGE-SHA256.json').write_bytes(cli.recipe.encoded(hashes))
        with patch.object(cli, 'ROOT', stage), patch.object(bundle, 'resource_root', return_value=str(tools)):
            cli.check_portable_tools()
            pack, export = bundle.native('mksquashfs'), bundle.native('unsquashfs')
            if not all(map(bundle.is_vendored, (pack, export))):
                raise RuntimeError('Expected both tools from the installer')
            imagebuild.check_archive_squashfs_tools(pack, export, str(stage))
    print(f'{tag} bundled LZO pack and byte-for-byte export passed')


if __name__ == '__main__':
    main()
