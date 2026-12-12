#!/usr/bin/env python3
"""Portable installer CLI; the product's display name is in product.py. 'build' never enumerates or opens USB devices."""
import argparse
import http.client
import json
from contextlib import nullcontext
from pathlib import Path
import sys
import tempfile
import urllib.request

from release_layout import release_root

ROOT = release_root()
sys.path.insert(0, str(ROOT / 'firmware/image'))
import recipe
if getattr(sys, 'frozen', False):
    # The app retains the portable release layout inside its read-only resources.
    recipe.bundle.resource_root = lambda: str(recipe.HERE / 'upstream')
from update_trust import check_development_ssh
from diskos_installer.errors import DiskOSError
from product import DISCLAIMER, PRODUCT_NAME


def require_flash_host():
    """Use diskOS's host check before asking for firmware or waiting for USB."""
    from diskos_installer import flasher
    if not flasher.flash_eligible(dev_requested=False):
        raise ValueError('Install and restore require macOS or Linux. '
                         'On Windows x86-64, use the installer CLI build command with your own firmware zip.')


def check_install_components():
    """Check before obtaining firmware and again when entering the install flow."""
    check_development_ssh(ROOT, recipe.component_manifest(ROOT))


def check_portable_tools():
    """Detect incomplete or mixed portable zips before using the host tools."""
    # The frozen app has a separate bundle layout. A plain source checkout
    # and the components archive may use system squashfs tools.
    if getattr(sys, 'frozen', False):
        return
    receipt = ROOT / 'PACKAGE-SHA256.json'
    vendor = ROOT / 'firmware/image/upstream/vendor'
    if not receipt.exists() and not receipt.is_symlink() and not (
            (ROOT / 'SOURCE_COMMIT').exists() and vendor.exists()):
        return
    tag = recipe.bundle.platform_probe.host_tag()
    tools = vendor / tag
    prefix = tools.relative_to(ROOT).as_posix() + '/'
    error = (f'Incomplete or damaged installer for {tag}. Check the zip checksum '
             'and extract the matching installer into a new folder.')
    try:
        if receipt.is_symlink() or not receipt.is_file():
            raise ValueError
        hashes = json.loads(receipt.read_text(encoding='utf-8'))
        if not isinstance(hashes, dict):
            raise ValueError
        expected = {name: digest for name, digest in hashes.items() if name.startswith(prefix)}
        suffix = '.exe' if tag.startswith('windows-') else ''
        required = ('mksquashfs' + suffix, 'unsquashfs' + suffix, 'usbboot' + suffix,
                    'my_write6_dram.bin', 'disc_spl_lpddr3.bin')
        if any(prefix + name not in expected for name in required):
            raise ValueError
        # Only read files found under this host's tool directory. Never use
        # a manifest entry as a path. Include adjacent libraries and blobs.
        if not tools.is_dir() or tools.resolve() != ROOT.resolve() / tools.relative_to(ROOT):
            raise ValueError
        for path in tools.rglob('*'):
            if path.is_symlink():
                raise ValueError
            if path.is_dir() or path.name == '.DS_Store' or path.name.startswith('._'):
                continue
            digest = expected.pop(path.relative_to(ROOT).as_posix(), None)
            if not digest or not path.is_file() or recipe.sha256(path) != digest:
                raise ValueError
        if expected:
            raise ValueError
    except (OSError, ValueError, RuntimeError) as exc:
        raise ValueError(error) from exc


def _download_firmware(output, check_cancelled, report):
    """Keep a partial transfer only for one in-process retry of the pinned ZIP."""
    limit = 512 * 1024 * 1024
    interrupted = ('The FiiO download stopped early. Check your connection and try again, '
                   'or choose the official V2.57 zip.')
    request = recipe.FIRMWARE_URL
    expected = None
    total = 0
    last_step = 0
    for attempt in range(2):
        check_cancelled()
        with urllib.request.urlopen(request, timeout=60) as response:
            status = getattr(response, 'status', 200)
            length = getattr(response, 'length', None)
            if status == 200:
                if attempt:
                    # A server or proxy may ignore Range. Never append a full ZIP.
                    report('The server restarted the FiiO download from the beginning.')
                    output.seek(0)
                    output.truncate()
                    total = last_step = 0
                expected = length
                if expected is not None and expected > limit:
                    raise ValueError('firmware download exceeds 512 MiB')
            elif status == 206 and attempt and expected is not None:
                span = f'bytes {total}-{expected - 1}/{expected}'
                if response.getheader('Content-Range') != span or length != expected - total:
                    raise ValueError(interrupted)
            else:
                raise ValueError(interrupted)

            while True:
                check_cancelled()
                try:
                    block = response.read1(1024 * 1024)
                except (TimeoutError, ConnectionError, http.client.IncompleteRead) as exc:
                    check_cancelled()
                    if expected is None:
                        raise
                    if attempt or not 0 < total < expected:
                        raise ValueError(interrupted) from exc
                    break
                check_cancelled()
                if not block:
                    # HTTPResponse.read1 may return EOF before Content-Length.
                    if expected is None or total == expected:
                        return
                    if attempt or not total:
                        raise ValueError(interrupted)
                    break
                total += len(block)
                if total > limit:
                    raise ValueError('firmware download exceeds 512 MiB')
                if expected is not None and total > expected:
                    raise ValueError(interrupted)
                output.write(block)
                if expected and total * 10 // expected > last_step:
                    last_step = total * 10 // expected
                    report(f'Downloading FiiO V2.57... {100 * total // expected}%')
        check_cancelled()
        report(f'Download interrupted. Resuming once at {100 * total // expected}%.')
        request = urllib.request.Request(recipe.FIRMWARE_URL, headers={'Range': f'bytes={total}-'})


def obtain_firmware(path, download, cache, cancelled=None, publish_lock=nullcontext(), report=print):
    def check_cancelled():
        if cancelled is not None and cancelled.is_set():
            raise InterruptedError('Download cancelled')

    check_cancelled()
    if path is None and not download:
        answer = input('Path to official FiiO V2.57 zip (Enter to download from FiiO): ').strip().strip('"')
        path = Path(answer) if answer else None
        download = path is None
    if download:
        if path is not None:
            raise ValueError('choose --firmware or --download')
        cache.mkdir(parents=True, exist_ok=True)
        path = cache / 'SNOWSKY_DISC_update_20260909_v257.zip'
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise ValueError('firmware cache entry must be a regular file')
        if path.exists() and recipe.sha256(path) == recipe.FIRMWARE_SHA256:
            return path.resolve()
        # Publish only a verified replacement. A concurrent installer owns
        # its own temporary directory on this same filesystem.
        check_cancelled()
        with tempfile.TemporaryDirectory(dir=cache) as work:
            temporary = Path(work) / path.name
            with temporary.open('xb') as output:
                try:
                    _download_firmware(output, check_cancelled, report)
                except http.client.HTTPException as exc:
                    raise ValueError('FiiO download interrupted. Try again or choose the official V2.57 zip.') from exc
            check_cancelled()
            report('Checking the FiiO V2.57 zip checksum...')
            recipe.verify_firmware(temporary)
            # Serialize the final check and rename with guided cancellation.
            with publish_lock:
                check_cancelled()
                temporary.replace(path)
    path = path.expanduser().resolve()
    recipe.verify_firmware(path)
    return path


def run_diskos(command, firmware=None):
    # No auto-yes, custom writer, base override, or Windows development opt-in.
    # The upstream CLI owns the machine-wide lock, preflight, summary, explicit
    # confirmation, backup generations, base checks, flash and readback/restore.
    from diskos_installer import __main__ as upstream
    argv = [command]
    if firmware is not None:
        argv += ['--firmware', str(firmware)]
    if command == 'install':
        argv += ['--no-ota']
        check_install_components()
        with recipe.shipping_components(ROOT):
            return upstream.main(argv)
    return upstream.main(argv)


def main(argv=None):
    parser = argparse.ArgumentParser(description=f"Portable {PRODUCT_NAME} installer. 'build' never enumerates or opens USB devices. {DISCLAIMER}")
    parser.add_argument('command', choices=['build', 'install', 'restore-stock', 'setup-driver'])
    inputs = parser.add_mutually_exclusive_group()
    inputs.add_argument('--firmware', type=Path, help='your official FiiO V2.57 zip')
    inputs.add_argument('--download', action='store_true', help='download the pinned official zip from FiiO')
    parser.add_argument('--cache', type=Path, default=Path.home() / '.disc-spotify/firmware')
    parser.add_argument('--output', type=Path, default=ROOT / 'build/image/disc-spotify.bin')
    args = parser.parse_args(argv)
    if args.command in ('install', 'restore-stock'):
        require_flash_host()
    check_portable_tools()
    # Check the complete released set before firmware extraction or any USB flow.
    if args.command in ('build', 'install'):
        check_install_components()
    if args.command == 'build':
        recipe.check_image_destination(args.output)
    if args.command == 'setup-driver':
        return run_diskos(args.command)
    if args.command in ('build', 'install'):
        print(DISCLAIMER)
    firmware = obtain_firmware(args.firmware, args.download, args.cache)
    if args.command == 'build':
        recipe.build(firmware, args.output)
        return 0
    if args.command == 'install':
        print(f'{PRODUCT_NAME} (unofficial); Spotify Premium required. This command will ask before flashing.')
    return run_diskos(args.command, firmware)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (ValueError, OSError, DiskOSError) as error:
        print(f'Error: {error}', file=sys.stderr)
        sys.exit(1)
