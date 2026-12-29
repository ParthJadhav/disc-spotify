#!/usr/bin/env python3
"""Host-only diskOS image extension. No USB imports or device access."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import stat
import struct
import sys
import tempfile

HERE = (Path(sys._MEIPASS) / 'release/firmware/image' if getattr(sys, 'frozen', False)
        else Path(__file__).resolve().parent)
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE / 'upstream'))
from diskos_installer import bundle, imagebuild
from diskos_installer.pseudofs import quote
from mips_elf import check_artifact as check_mips_artifact
import update_trust

FIRMWARE_URL = 'https://fiio-firmware.fiio.net/DISC/SNOWSKY_DISC_update_20260909_v257.zip'
FIRMWARE_SHA256 = '2bfad000609440bcbf492468e9e5f8f3d5e0bade797323431a15b5755688bfcf'
# Pin the inventory separately from the payload it describes. S97 and
# the artwork decoder are our own replacements, covered by COMPONENTS.
DISKOS_INVENTORY_SHA256 = '530d909f00e0feb897a93e982e14a0a2f900d4ac8b64c27bd22b89d1010223fa'
DISKOS_PAYLOAD = {
    'etc/init.d/S96diskos_select': 'S96diskos_select',
    'opt/diskos/bin/diskos-bootprobe': 'diskos-bootprobe',
    'opt/diskos/bin/diskos-selected': 'diskos-selected',
    'opt/diskos/bin/diskos-launch': 'diskos-launch',
    'bin/rm': 'diskos-rmguard',
    'opt/diskos/bin/rm': 'diskos-rmguard',
    'usr/project/diskos-debug.sh': 'diskos-debug.sh',
    'usr/project/dropbearmulti': 'dropbearmulti',
}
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


def diskos_hashes(root):
    inventory = root / 'firmware/image/upstream/UPSTREAM.json'
    if inventory.is_symlink() or not inventory.is_file() or inventory.stat().st_size > 1024 * 1024:
        raise ValueError('Missing or invalid diskOS UPSTREAM.json. Extract a fresh installer.')
    data = inventory.read_bytes()
    if hashlib.sha256(data).hexdigest() != DISKOS_INVENTORY_SHA256:
        raise ValueError('Mismatched diskOS UPSTREAM.json. Extract a fresh installer.')
    return json.loads(data)['files']


def check_diskos_payload(root):
    hashes = diskos_hashes(root)
    payload = root / 'firmware/image/upstream/payload'
    for name in sorted(set(DISKOS_PAYLOAD.values())):
        path = payload / name
        if (payload.is_symlink() or path.is_symlink() or not path.is_file()
                or sha256(path) != hashes['payload/' + name]):
            raise ValueError(f'Missing or damaged diskOS file {name}. Extract a fresh installer.')


def component_manifest(root):
    check_diskos_payload(root)
    # Source builds generate the pin. Packaged builds must retain it even
    # when an external update key is supplied by the caller.
    pin = root / 'component-manifest.json'
    pinned = (getattr(sys, 'frozen', False) or os.path.lexists(root / 'SOURCE_COMMIT')
              or os.path.lexists(root / 'PACKAGE-SHA256.json') or os.path.lexists(pin))
    if pinned and (pin.is_symlink() or not pin.is_file()):
        raise ValueError('Missing or invalid component manifest. Extract a fresh copy of the installer.')
    version = (root / 'firmware/VERSION').read_text(encoding='utf-8').strip()
    files = {}
    for destination, source in COMPONENTS.items():
        path = root / source
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'missing regular component: {path}')
        data = path.read_bytes()
        files[destination] = {'source': source, 'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
        if not destination.startswith('etc/'):
            imagebuild._validate_ui_elf(str(path))
            mode = check_mips_artifact(path, payload=data)['float']
            if path.name in ('disc-resident-service', 'disc-audio'):
                files[destination]['float'] = mode
    keys = {name: sha256(p) for name, p in update_trust.public_keys(root).items()}
    epoch_file = root / 'firmware/update/base-epoch'
    epoch = os.environ.get('DISC_BASE_EPOCH', epoch_file.read_text().strip())
    if (epoch_file.is_symlink() or not epoch.isascii() or not epoch.isdecimal()
            or str(int(epoch)) != epoch or int(epoch) > 999999999
            or (not update_trust.development() and int(epoch) == 0)):
        raise ValueError('invalid base update epoch')
    result = {'version': version, 'components': files, 'update_public_keys': keys,
              'update_base_epoch': int(epoch),
              'diskos_commit': '4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9',
              'firmware_zip_sha256': FIRMWARE_SHA256}
    if update_trust.development():
        result['development_update_key'] = True
    if DEV_SSH:
        result['development_ssh_at_boot'] = True
    if pinned and update_trust.read_manifest(root) != result:
        raise ValueError('component bundle manifest mismatch')
    return result


@contextmanager
def shipping_components(root):
    """Adapt upstream's shared edit/validate phases; leave all base gates intact."""
    manifest = component_manifest(root)
    original_data, original_edit, original_validate = bundle.data, imagebuild.edit_image, imagebuild.validate_image
    original_build = imagebuild.build_image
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
                            update_trust.public_keys(root)[name].read_bytes(), 0o644)
        fs.replace_file(b'etc/disc-spotify-update/base-epoch',
                        (str(manifest['update_base_epoch']) + '\n').encode(), 0o644)
        print('Combined signed app updates: ON (read-only public keys: ' + ', '.join(manifest['update_public_keys']) + ')')
        fs.replace_file(b'opt/disc-spotify-resident/manifest.json', encoded(manifest), 0o644)
        # product name as in installer/product.py (the recipe also runs standalone inside the image builder)
        fs.replace_file(b'opt/disc-spotify-resident/README.txt',
                        b'Riffnook is an unofficial client for the SNOWSKY DISC. Requires Spotify Premium.\n'
                        b'Not affiliated with or endorsed by Spotify or FiiO.\n'
                        b'Source and licenses accompany the component release. No FiiO redistribution.\n'
                        b'Pair through spotify.com/pair. Restore using diskOS restore-stock.\n', 0o644)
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

    def audited_build(stock, ui, variant, output, work, *args, **kwargs):
        with stock_repack_modes(stock, work, manifest) as before:
            result = original_build(stock, ui, variant, output, work, *args, **kwargs)
        try:
            audit(stock, output, work, manifest, before, root=root)
        except Exception:
            Path(output).unlink(missing_ok=True)
            raise
        return result

    bundle.data, imagebuild.edit_image, imagebuild.validate_image = data, edit, validate
    imagebuild.build_image = audited_build
    try:
        yield manifest
    finally:
        bundle.data, imagebuild.edit_image, imagebuild.validate_image = original_data, original_edit, original_validate
        imagebuild.build_image = original_build


def payload_modes(manifest):
    files = {name: 0o755 for name in COMPONENTS}
    # bin/rm must replace the stock BusyBox link, never appear as an addition.
    files.update({name: 0o755 for name in DISKOS_PAYLOAD if name != 'bin/rm'})
    files.update({name: 0o644 for name in (
        'etc/diskos_manifest', 'etc/disc-spotify-update/base-epoch',
        'opt/disc-spotify-resident/manifest.json', 'opt/disc-spotify-resident/README.txt')})
    files.update({'etc/disc-spotify-update/keys/' + name: 0o644
                  for name in manifest['update_public_keys']})
    directories = {str(parent) for name in files for parent in PurePosixPath(name).parents if str(parent) != '.'}
    return files, directories


@contextmanager
def stock_repack_modes(stock, work, manifest):
    """Restore modes lost during unprivileged extraction without changing host permissions."""
    if sys.platform == 'win32':
        # The Windows editor works on Linux inodes in memory. Simulating
        # unprivileged extraction here strips BusyBox's stock setuid bit.
        original = imagebuild.archive_extraction_fs
        imagebuild.archive_extraction_fs = imagebuild.ArchiveFS
        try:
            yield
        finally:
            imagebuild.archive_extraction_fs = original
        return
    if sys.platform not in ('darwin', 'linux'):
        yield
        return
    rows = inventory(stock, work)
    original_run = imagebuild._run

    def run(command, **kwargs):
        # Only the final tree repack, never capability probes or audit exports.
        if (len(command) > 2 and command[0] == bundle.native('mksquashfs')
                and command[2] == os.path.join(work, 'out.squashfs')):
            with tempfile.NamedTemporaryFile(dir=work, suffix='.pf') as pseudo:
                for name, row in sorted(rows.items()):
                    # /bin/rm deliberately changes from a symlink to our 0755 guard.
                    if name in ('/', 'bin/rm'):
                        continue
                    # Keep upstream's cross-platform -all-root ownership policy.
                    pseudo.write(quote(name.encode()) + f" m {row['mode']} 0 0\n".encode())
                # TreeFS creates directories and diskOS writes its manifest
                # with the host umask. Normalize only additions in the image.
                files, directories = payload_modes(manifest)
                for name in sorted((directories | {'etc/diskos_manifest'}) - rows.keys()):
                    if (Path(command[1]) / name).exists():
                        mode = files.get(name, 0o755)
                        pseudo.write(quote(name.encode()) + f" m {mode:04o} 0 0\n".encode())
                pseudo.flush()
                command = [*command, '-pf', pseudo.name, '-root-mode', rows['/']['mode']]
                return original_run(command, **kwargs)
        return original_run(command, **kwargs)

    imagebuild._run = run
    try:
        yield rows
    finally:
        imagebuild._run = original_run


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


def validate_stock_deltas(delta, manifest):
    """Fail closed: named payload additions and three precise stock edits only."""
    files, directories = payload_modes(manifest)
    for row in delta:
        name, old, new = row['path'], row['stock'], row['image']
        allowed = False
        if old is None and new is not None and name in files.keys() | directories:
            mode = files.get(name, 0o755)
            allowed = (new['type'] == ('R' if name in files else 'D')
                       and int(new['mode'], 8) == mode and new['uid'] == new['gid'] == 0
                       and not new['xattrs'] and new['links'] == [name])
        elif name in {'run/dbus', 'var/www'} and old and new:
            owner = 1001 if name == 'run/dbus' else 33
            allowed = (old['uid'] == old['gid'] == owner and old['type'] == 'D'
                       and new == dict(old, uid=0, gid=0))
        elif name == 'usr/project/fiio_init.sh' and old and new:
            allowed = (old['type'] == new['type'] == 'R'
                       and {k: v for k, v in old.items() if k not in {'sha256', 'bytes'}}
                       == {k: v for k, v in new.items() if k not in {'sha256', 'bytes'}})
        elif name == 'bin/rm' and old and new:
            allowed = (old['type'] == 'S' and old.get('target') == 'busybox'
                       and new['type'] == 'R' and new['mode'] == '0755'
                       and new['uid'] == new['gid'] == 0 and not new['xattrs']
                       and new['links'] == [name])
        if not allowed:
            raise ValueError('unexpected stock filesystem delta: ' + name)


def audit(stock, output, work, manifest, before=None, *, root=ROOT):
    if before is None:
        before = inventory(stock, work)
    after = inventory(output, work)
    # Check the exported bytes independently of the local files used by
    # diskOS to build and verify the image, including both copies of rm.
    hashes = diskos_hashes(root)
    for path, name in DISKOS_PAYLOAD.items():
        if after.get(path, {}).get('sha256') != hashes['payload/' + name]:
            raise ValueError('Missing or damaged diskOS image file: ' + path)
    delta = []
    for path in sorted(before.keys() | after.keys()):
        if before.get(path) != after.get(path):
            delta.append({'path': path, 'change': 'added' if path not in before else 'removed' if path not in after else 'changed',
                          'stock': before.get(path), 'image': after.get(path)})
    validate_stock_deltas(delta, manifest)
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
    return result


def output_conflict(output, report):
    return ValueError(f'image or manifest output exists ({output} or {report}). Choose a new name with --output')


def check_image_destination(output):
    """Catch unusable destinations before a download and again before extraction."""
    output = Path(output).absolute()
    report = output.with_suffix('.manifest.json')
    if os.path.lexists(output) or os.path.lexists(report):
        raise output_conflict(output, report)
    output.parent.mkdir(parents=True, exist_ok=True)
    # Lower bound for the final image alone. Cache, manifest and temporary
    # files can take more room, possibly on this same volume.
    if shutil.disk_usage(output.parent).free < imagebuild.IMG_SIZE:
        raise ValueError(f'Not enough free space in {output.parent} for the image. '
                         'Free up space or choose another disk with --output.')
    # Test the same filesystem used for no-overwrite publication. Keep both
    # names private so a failed probe cannot leave a completion marker.
    with tempfile.TemporaryDirectory(dir=output.parent, prefix='.disc-check-') as tmp:
        source = Path(tmp) / 'source'
        source.touch()
        try:
            os.link(source, Path(tmp) / 'link')
        except OSError as error:
            raise ValueError(f'Cannot create hard links in {output.parent}. '
                             'Choose a local filesystem with hard link support using --output.') from error
    return report


def build(firmware, output, root=ROOT):
    verify_firmware(firmware)
    root, output = Path(root).resolve(), Path(output).absolute()
    component_manifest(root)
    report = check_image_destination(output)
    with (tempfile.TemporaryDirectory(prefix='disc-image-') as temporary,
          tempfile.TemporaryDirectory(prefix='.disc-build-', dir=output.parent) as stage):
        work = Path(temporary)
        stock = work / 'stock.squashfs'
        image = Path(stage) / 'image.bin'
        audit_file = image.with_suffix('.manifest.json')
        imagebuild.extract_stock_rootfs(str(firmware), str(stock), str(work))
        if sys.platform == 'win32':
            # Exercise the same stock input gate as install and restore, including
            # the native Windows path passed to the bundled MSYS extractor.
            imagebuild.validate_stock_rootfs(str(stock), allow_override=False)
        with shipping_components(root):
            imagebuild.build_image(str(stock), str(root / 'build/ui/mq_ui'), 'public',
                                   str(image), str(work), no_ota=True)
        result = json.loads(audit_file.read_bytes())
        # The image is the completion marker. A second builder can finish
        # during the repack, so neither name may replace an existing file.
        try:
            os.link(audit_file, report)
            try:
                os.link(image, output)
            except OSError:
                if os.path.samestat(report.lstat(), audit_file.stat()):
                    report.unlink()
                raise
        except FileExistsError as error:
            raise output_conflict(output, report) from error
    print(f"Image: {output}\nHeadroom: {result['image']['headroom_bytes']} bytes\nManifest SHA256: {sha256(report)}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('firmware', type=Path)
    parser.add_argument('output', nargs='?', type=Path, default=ROOT / 'build/image/disc-spotify.bin')
    parser.add_argument('--components', type=Path, default=ROOT)
    args = parser.parse_args()
    build(args.firmware, args.output, args.components)


if __name__ == '__main__':
    main()
