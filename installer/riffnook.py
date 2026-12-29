#!/usr/bin/env python3
"""Run the portable Linux installer in WSL 2 without a Windows app."""
import argparse
import hashlib
import http.client
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import urllib.request
import zipfile

ARCHIVE = 'disc-spotify-0.1.0-alpha.2-installer-linux-x86_64.zip'
URL = 'https://github.com/ParthJadhav/disc-spotify/releases/download/v0.1.0-alpha.2/' + ARCHIVE
SHA256 = 'eade9e5ac579123ac56442c5b0200fa80b85455ba5df9a186c53e7bd6c368d2a'


def run(args, work):
    bundle = work / ARCHIVE
    # Verify a private copy before extracting or executing anything.
    print('Verifying the local installer…' if args.bundle else 'Downloading the Linux installer (65 MiB)…',
          flush=True)
    source = args.bundle.open('rb') if args.bundle else urllib.request.urlopen(URL, timeout=90)
    digest = hashlib.sha256()
    with source, bundle.open('xb') as output:
        while block := source.read(1024 * 1024):
            if output.tell() + len(block) > 128 * 1024 * 1024:
                raise ValueError('Unexpected installer ZIP size.')
            digest.update(block)
            output.write(block)
    if digest.hexdigest() != SHA256:
        raise ValueError('Installer ZIP checksum mismatch. Download a fresh copy.')
    with zipfile.ZipFile(bundle) as archive:
        for entry in archive.infolist():
            path = Path(archive.extract(entry, work))
            if entry.external_attr >> 16 & 0o100:
                path.chmod(0o755)
    launcher = work / 'disc-spotify/install.sh'
    command = ['sh', str(launcher), args.operation]
    command.extend(['--firmware', str(args.firmware)] if args.firmware else ['--download'])
    if args.operation == 'build':
        command.extend(['--output', str(args.output or Path.cwd() / 'disc-spotify.bin')])
    return subprocess.call(command)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', nargs='?', default='install', choices=['install', 'restore-stock', 'build'])
    parser.add_argument('--firmware', type=Path, help='official FiiO V2.57 ZIP instead of downloading it')
    parser.add_argument('--bundle', type=Path, help='local Linux x86-64 installer ZIP')
    parser.add_argument('--output', type=Path, help='new image path for build only')
    args = parser.parse_args(argv)
    if args.output and args.operation != 'build':
        parser.error('--output requires build')
    if sys.platform != 'linux' or platform.machine() != 'x86_64' or sys.version_info < (3, 10):
        parser.error('Run this in x86-64 Linux or Ubuntu on WSL 2 with Python 3.10+.')
    if os.geteuid() == 0:
        parser.error('Run as your normal Linux user, without sudo.')
    if args.operation != 'build' and 'microsoft' in platform.release().lower():
        print('Attach the DISC to WSL in flash mode before continuing. Keep WSL and USB connected.')
    try:
        with tempfile.TemporaryDirectory(dir=Path.home(), prefix='.disc-installer-') as temp:
            return run(args, Path(temp))
    except (OSError, ValueError, http.client.HTTPException, zipfile.BadZipFile) as error:
        parser.exit(1, f'Installer stopped: {error}\n')


if __name__ == '__main__':
    sys.exit(main())
