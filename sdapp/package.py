#!/usr/bin/env python3
"""Assemble the V2.73 app from an explicit list of outputs, outside the firmware pipeline."""
import hashlib
import json
from pathlib import Path
import shutil
import struct
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from firmware.image.mips_elf import check
from installer.art import render
from installer.product import PRODUCT_NAME
from scripts.build_receipt import clean_commit, verify_hashes
from scripts.notices.finish import stage_notices

BUILD = ROOT / 'build'
NATIVE = BUILD / 'native/disc-resident-service'


def native(revision):
    data = NATIVE.read_bytes()
    verify_hashes(BUILD, revision, {'native/' + NATIVE.name: hashlib.sha256(data).hexdigest()}, ['native'])
    check(NATIVE, 'hard', payload=data)
    return data


def package(work, revision):
    sdk = work / 'sdk'
    stage = work / 'package'
    app = stage / 'apps/riffnook'
    app.mkdir(parents=True)
    manifest = json.loads((ROOT / 'sdapp/manifest.json').read_text())
    manifest['name'] = PRODUCT_NAME
    (app / 'app.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (app / 'icon.png').write_bytes(render.png(render.tile_svg(), 144))
    (app / NATIVE.name).write_bytes(native(revision))
    for name in (manifest['executable'], 'riffnook-ui', 'diskos-artdec'):
        path = work / 'bin' / name
        check(path, 'soft')
        shutil.copyfile(path, app / name)
    # The SDK's glibc executable and its shared libraries use the vendor ABI,
    # unlike the static musl service and UI. Match the published example.
    for path, name in [(work / 'bin/disc-audio', 'disc-audio'),
                       (sdk / 'lib/libdisc_hw.so.1', 'libdisc_hw.so.1'),
                       (sdk / 'third_party/tinyalsa/lib/libtinyalsa.so.1.1.1', 'libtinyalsa.so.1')]:
        data = path.read_bytes()
        if data[:6] != b'\x7fELF\x01\x01' or struct.unpack_from('<H', data, 18)[0] != 8:
            raise ValueError(f'Expected little-endian MIPS32 in {path}')
        if name == 'disc-audio' and b'/lib/ld-linux-mipsn8.so.1\0' not in data:
            raise ValueError('Wrong DISC dynamic loader')
        (app / name).write_bytes(data)
    shutil.copyfile(ROOT / 'sdapp/wifi.sh', app / 'wifi.sh')
    for path in app.iterdir():
        if path.suffix not in ('.png', '.json'):
            path.chmod(0o755)
    notices = stage / 'notices'
    shutil.copytree(ROOT / 'ui/licenses', notices / 'ui')
    for path, name in [(ROOT / 'ui/COPYING', 'ui/COPYING'), (ROOT / 'LICENSE', 'LICENSE'),
                       (sdk / 'LICENSE', 'DISC-SDK-LICENSE'), (sdk / 'NOTICE', 'DISC-SDK-NOTICE'),
                       (sdk / 'third_party/tinyalsa/NOTICE', 'tinyalsa-NOTICE')]:
        shutil.copyfile(path, notices / name)
    stage_notices(ROOT, BUILD / 'dependency-notices', work / 'cargo')
    shutil.copyfile(work / 'cargo/native/THIRD_PARTY_NOTICES.txt', notices / 'native.txt')
    shutil.copytree(work / 'cargo/native/supplemental', notices / 'native')
    shutil.copyfile(ROOT / 'docs/PRIVACY.md', stage / 'Privacy.md')
    source = f'https://github.com/ParthJadhav/disc-spotify/tree/{revision}'
    guide = (ROOT / 'sdapp/README.md').read_text()
    (stage / 'README.txt').write_text(f'{guide}\nSource and build scripts: {source}\n')
    if clean_commit(ROOT) != revision:
        raise ValueError('Build inputs changed during packaging')
    target = ROOT / 'dist/riffnook-sd-preview.zip'
    archive = work / target.name
    with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED) as z:
        for path in sorted(stage.rglob('*')):
            if path.is_file():
                info = zipfile.ZipInfo(path.relative_to(stage).as_posix())
                info.external_attr = path.stat().st_mode << 16
                z.writestr(info, path.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(archive) as z:
        if z.testzip() is not None:
            raise ValueError('Corrupt app archive')
    archive.replace(target)
    print(hashlib.sha256(target.read_bytes()).hexdigest(), target)


if __name__ == '__main__':
    if sys.argv[1] == '--check-native':
        try:
            native(sys.argv[2])
        except (ValueError, OSError):
            sys.exit(1)
    else:
        package(Path(sys.argv[1]), sys.argv[2])
