#!/usr/bin/env python3
"""Host-only diskOS image extension. No USB imports or device access."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import stat
import struct
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE / 'upstream'))
from diskos_installer import bundle, imagebuild
from mips_elf import check as check_mips_elf

FIRMWARE_URL = 'https://fiio-firmware.fiio.net/DISC/SNOWSKY_DISC_update_20260909_v257.zip'
FIRMWARE_SHA256 = '2bfad000609440bcbf492468e9e5f8f3d5e0bade797323431a15b5755688bfcf'
COMPONENTS = {
    'opt/diskos/mq_ui': 'build/ui/mq_ui',
    'opt/diskos/bin/diskos-artdec': 'build/ui/diskos-artdec',
    'opt/diskos/bin/disc-resident-service': 'build/native/disc-resident-service',
    'opt/diskos/bin/disc-audio': 'build/helper/disc-audio',
    'etc/init.d/S97diskos_install': 'firmware/init/S97diskos_install',
    'etc/init.d/S99disc_spotify': 'firmware/init/S99disc_spotify',
    'opt/diskos/bin/disc-update': 'build/updater/disc-update',
    'etc/profile.d/disc-spotify-update.sh': 'firmware/update/profile.sh',
}
# Development images only (DISC_DEV_SSH=1): Debug SSH at every boot with a developer-provisioned
# password hash kept on the device's /usr/data, never in the image. Release builds leave this unset.
DEV_SSH = os.environ.get('DISC_DEV_SSH') == '1'
if DEV_SSH:
    COMPONENTS['etc/init.d/S98disc_dev_ssh'] = 'firmware/init/S98disc_dev_ssh'
VERSION = (ROOT / 'firmware/VERSION').read_text().strip()


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def encoded(data):
    return (json.dumps(data, indent=2, sort_keys=True) + '\n').encode()


def verify_firmware(path):
    if sha256(path) != FIRMWARE_SHA256:
        raise ValueError('FiiO V2.57 zip SHA-256 mismatch; refusing modified firmware')


def component_manifest(root):
    files = {}
    for destination, source in COMPONENTS.items():
        path = root / source
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'missing regular component: {path}')
        if not destination.startswith('etc/'):
            imagebuild._validate_ui_elf(str(path))
        mode = os.environ.get('DISC_FLOAT', 'hard')
        if path.name in ('disc-resident-service', 'disc-audio'):
            check_mips_elf(path, mode)
        files[destination] = {'source': source, 'bytes': path.stat().st_size, 'sha256': sha256(path)}
        if path.name in ('disc-resident-service', 'disc-audio'):
            files[destination]['float'] = mode
    keys = {p.name: sha256(p) for p in sorted((root / 'firmware/update/keys').glob('*.pem'))
            if p.is_file() and not p.is_symlink()}
    if not keys or len(keys) > 8:
        raise ValueError('one to eight read-only update public keys required')
    epoch_file = root / 'firmware/update/base-epoch'
    epoch = epoch_file.read_text().strip()
    if (epoch_file.is_symlink() or not epoch.isascii() or not epoch.isdecimal()
            or str(int(epoch)) != epoch or int(epoch) > 999999999):
        raise ValueError('invalid base update epoch')
    result = {'version': VERSION, 'components': files, 'update_public_keys': keys,
              'update_base_epoch': int(epoch),
              'diskos_commit': '4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9',
              'firmware_zip_sha256': FIRMWARE_SHA256}
    if DEV_SSH:
        result['development_ssh_at_boot'] = True
    pin = root / 'component-manifest.json'
    if pin.exists() and json.loads(pin.read_text()) != result:
        raise ValueError('component bundle manifest mismatch')
    return result


@contextmanager
def shipping_components(root):
    """Adapt upstream's shared edit/validate phases; leave all base gates intact."""
    manifest = component_manifest(root)
    original_data, original_edit, original_validate = bundle.data, imagebuild.edit_image, imagebuild.validate_image
    overrides = {'mq_ui': root / COMPONENTS['opt/diskos/mq_ui'],
                 'diskos-artdec': root / COMPONENTS['opt/diskos/bin/diskos-artdec'],
                 'S97diskos_install': root / COMPONENTS['etc/init.d/S97diskos_install']}

    def data(name, required=True):
        return str(overrides[name]) if name in overrides else original_data(name, required)

    def edit(fs, ui_binary, variant, ota_cfg, rep=None):
        if variant != 'public' or ota_cfg is not None:
            raise ValueError('shipping images require public variant with UI-only OTA disabled')
        result = original_edit(fs, ui_binary, variant, ota_cfg, rep)
        for destination, source in COMPONENTS.items():
            imagebuild._edit_install(fs, str(root / source), destination.encode(), 0o755)
        for name, digest in manifest['update_public_keys'].items():
            fs.replace_file(('etc/disc-spotify-update/keys/' + name).encode(),
                            (root / 'firmware/update/keys' / name).read_bytes(), 0o644)
        fs.replace_file(b'etc/disc-spotify-update/base-epoch',
                        (str(manifest['update_base_epoch']) + '\n').encode(), 0o644)
        print('Combined signed app updates: ON (read-only public keys: ' + ', '.join(manifest['update_public_keys']) + ')')
        fs.replace_file(b'opt/disc-spotify-resident/manifest.json', encoded(manifest), 0o644)
        fs.replace_file(b'opt/disc-spotify-resident/README.txt',
                        b'DISC Spotify: unofficial; Spotify Premium required.\n'
                        b'Source and licenses accompany the component release. No FiiO redistribution.\n'
                        b'Pair through spotify.com/pair. Restore using diskOS restore-stock.\n', 0o644)
        # APFS creates symlinks as 0755 even though stock's Linux symlinks are
        # 0777. macOS squashfs-tools preserves that host mode on repack. Restore
        # the Linux symlink mode without following or opening any target.
        if sys.platform == 'darwin' and isinstance(fs, imagebuild.TreeFS):
            for directory, names, files in os.walk(fs.root, followlinks=False):
                for name in names + files:
                    path = Path(directory) / name
                    if path.is_symlink():
                        os.lchmod(path, 0o777)
        return result

    def validate(fs, *args, **kwargs):
        original_validate(fs, *args, **kwargs)
        for destination, info in manifest['components'].items():
            path = destination.encode()
            metadata = fs.lstat(path)
            if (not stat.S_ISREG(metadata.st_mode) or metadata.st_mode & 0o777 != 0o755
                    or metadata.st_size != info['bytes'] or imagebuild._fs_sha256(fs, path) != info['sha256']):
                raise ValueError(f'output component mismatch: {destination}')
        for name, digest in manifest['update_public_keys'].items():
            keypath = ('etc/disc-spotify-update/keys/' + name).encode()
            if (not stat.S_ISREG(fs.lstat(keypath).st_mode)
                    or stat.S_IMODE(fs.lstat(keypath).st_mode) != 0o644
                    or imagebuild._fs_sha256(fs, keypath) != digest):
                raise ValueError('output update trust key mismatch')
        floor = b'etc/disc-spotify-update/base-epoch'
        if (fs.read_bytes(floor) != (str(manifest['update_base_epoch']) + '\n').encode()
                or not stat.S_ISREG(fs.lstat(floor).st_mode)
                or stat.S_IMODE(fs.lstat(floor).st_mode) != 0o644):
            raise ValueError('output base update epoch mismatch')
        if fs.read_bytes(b'opt/disc-spotify-resident/manifest.json') != encoded(manifest):
            raise ValueError('output component manifest mismatch')

    bundle.data, imagebuild.edit_image, imagebuild.validate_image = data, edit, validate
    try:
        yield manifest
    finally:
        bundle.data, imagebuild.edit_image, imagebuild.validate_image = original_data, original_edit, original_validate


def inventory(image, work):
    """Full extraction to the upstream inode archive, including content hashes."""
    with imagebuild._export_archive(str(image), bundle.native('unsquashfs'), str(work)) as archive:
        rows = {}
        for name, (meta, detail, links, attrs) in archive.manifest().items():
            kind, mtime, mode, uid, gid = meta
            row = {'type': kind.decode(), 'mode': format(mode, '04o'), 'uid': uid, 'gid': gid,
                   'links': [p.decode() for p in links],
                   'xattrs': {k.decode(): v.hex() for k, v in attrs.items()}}
            if kind == b'R':
                row.update(bytes=detail[0], sha256=detail[1])
            elif kind == b'S':
                row['target'] = detail[0].decode()
            elif detail:
                row['device'] = [x.decode() if isinstance(x, bytes) else x for x in detail]
            # Pack times differ; content, type, permissions, ownership and links matter.
            rows[name.decode()] = row
        return rows


def audit(stock, output, work, manifest):
    before, after = inventory(stock, work), inventory(output, work)
    delta = []
    for path in sorted(before.keys() | after.keys()):
        if before.get(path) != after.get(path):
            delta.append({'path': path, 'change': 'added' if path not in before else 'removed' if path not in after else 'changed',
                          'stock': before.get(path), 'image': after.get(path)})
    with open(output, 'rb') as stream:
        header = stream.read(96)
    used = struct.unpack_from('<Q', header, 40)[0]
    packed = (used + 4095) // 4096 * 4096
    if packed > imagebuild.IMG_SIZE or Path(output).stat().st_size != imagebuild.IMG_SIZE:
        raise ValueError('image exceeds NAND writer size budget')
    result = dict(manifest, image={'bytes': Path(output).stat().st_size, 'squashfs_bytes_used': used,
                                  'squashfs_padded_bytes': packed,
                                  'headroom_bytes': imagebuild.IMG_SIZE-packed, 'sha256': sha256(output)},
                  rootfs_delta=delta, hardware_access=False)
    path = Path(output).with_suffix('.manifest.json')
    path.write_bytes(encoded(result))
    print(f'Image: {output}\nHeadroom: {imagebuild.IMG_SIZE-packed} bytes\nManifest SHA256: {sha256(path)}')
    return result


def build(firmware, output, root=ROOT):
    verify_firmware(firmware)
    root, output = Path(root).resolve(), Path(output).resolve()
    component_manifest(root)
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists():
        raise ValueError('output exists; choose a fresh image path')
    with tempfile.TemporaryDirectory(prefix='disc-image-') as temporary:
        work = Path(temporary)
        stock = work / 'stock.squashfs'
        imagebuild.extract_stock_rootfs(str(firmware), str(stock), str(work))
        with shipping_components(root) as manifest:
            imagebuild.build_image(str(stock), str(root / 'build/ui/mq_ui'), 'public',
                                   str(output), str(work), no_ota=True)
            try:
                return audit(stock, output, work, manifest)
            except Exception:
                output.unlink(missing_ok=True)
                raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('firmware', type=Path)
    parser.add_argument('output', nargs='?', type=Path, default=ROOT / 'build/image/disc-spotify.bin')
    parser.add_argument('--components', type=Path, default=ROOT)
    args = parser.parse_args()
    build(args.firmware, args.output, args.components)


if __name__ == '__main__':
    main()
