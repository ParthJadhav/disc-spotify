#!/usr/bin/env python3
"""Make a combined signed update; no firmware or device operations."""
import argparse
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / 'firmware/image'))
from mips_elf import check_artifact as check_mips_artifact
import update_trust

COMPAT = 'disc-spotify-v2-fiio257-mipsel'
COMPONENTS = {'mq_ui': 'ui/mq_ui', 'disc-resident-service': 'native/disc-resident-service',
              'disc-audio': 'helper/disc-audio', 'diskos-artdec': 'ui/diskos-artdec'}


def release_commit(build, hashes, version, fingerprint):
    # validate_public already requires explicit opt-in for the development key.
    # Setting a development flag alone never relaxes checks for other keys.
    if fingerprint == update_trust.DEVELOPMENT_FINGERPRINT:
        return None
    if not (ROOT / '.git').exists():
        raise ValueError('sign releases from the clean Git checkout used for the build')
    from scripts import build_receipt
    commit = build_receipt.clean_commit(ROOT)
    if not commit:
        raise ValueError('release signing requires a clean checkout with no untracked build sources')
    expected = subprocess.check_output(['git', '-C', str(ROOT), 'show', f'{commit}:firmware/VERSION'])
    if expected.strip() != version.encode('ascii'):
        raise ValueError('--version must match the committed firmware/VERSION')
    build_receipt.verify_hashes(build, commit, hashes, ('ui', 'native', 'helper'))
    return commit


def package(build, output, key, public, version, epoch, min_base=1, required_free=None):
    if (not 1 <= epoch <= 999999999 or not 0 <= min_base <= 1 or not version or len(version) > 32
            or not version[0].isascii() or not version[0].isalnum() or version == 'baseline'
            or any(c not in 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-' for c in version)):
        raise ValueError('invalid version, epoch or base ABI')
    fingerprint = update_trust.validate_public(public)
    if fingerprint != update_trust.DEVELOPMENT_FINGERPRINT and public.resolve().is_relative_to(ROOT):
        raise ValueError("production public key input must stay outside the repository")
    if key.is_symlink() or not key.is_file() or key.stat().st_mode & 0o077:
        raise ValueError('signing key must be a private regular file (0600)')
    # Prevent accidental inclusion in source/release tarballs, even with an explicit override.
    if key.resolve().is_relative_to(ROOT):
        raise ValueError('private key must stay outside the repository')
    payload = []
    for relative in COMPONENTS.values():
        path = build / relative
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'missing regular build output: {relative}')
        data = path.read_bytes()
        check_mips_artifact(path, payload=data)
        payload.append(data)
    size = sum(map(len, payload))
    if size > 96 * 1024 * 1024:
        raise ValueError('component set exceeds 96 MiB')
    required_free = required_free if required_free is not None else max(8 * 1024 * 1024, size + 1024 * 1024)
    if not max(8 * 1024 * 1024, size + 65536) <= required_free <= 192 * 1024 * 1024:
        raise ValueError('required_free must cover payload + metadata and be at least 8 MiB')
    fields = [f'format=dspu-1', f'version={version}', f'epoch={epoch}', f'compat={COMPAT}',
              f'min_base={min_base}', f'required_free={required_free}']
    hashes = {}
    for (name, relative), data in zip(COMPONENTS.items(), payload):
        hashes[relative] = hashlib.sha256(data).hexdigest()
        fields += [f'{name}.size={len(data)}', f'{name}.sha256={hashes[relative]}']
    commit = release_commit(build, hashes, version, fingerprint)
    subprocess.run(['openssl', 'pkey', '-in', str(key), '-check', '-noout'],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # Compare only public material to the validated P-256 key before signing.
    derived = subprocess.check_output(['openssl', 'pkey', '-in', str(key), '-pubout', '-outform', 'DER'])
    if hashlib.sha256(derived).hexdigest() != fingerprint:
        raise ValueError('signing key does not match the P-256 public key')
    manifest = ('\n'.join(fields) + '\n').encode('ascii')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temporary:
        folder = Path(temporary)
        (folder / 'manifest').write_bytes(manifest)
        subprocess.run(['openssl', 'dgst', '-sha256', '-sign', str(key), '-out', str(folder / 'signature'),
                        str(folder / 'manifest')], check=True)
        subprocess.run(['openssl', 'dgst', '-sha256', '-verify', str(public), '-signature',
                        str(folder / 'signature'), str(folder / 'manifest')], check=True, stdout=subprocess.DEVNULL)
        signature = (folder / 'signature').read_bytes()
        # An interrupted package is never handed out under its final name.
        temporary_output = output.with_suffix(output.suffix + '.partial')
        # A failed exclusive open leaves another build's partial untouched.
        stream = temporary_output.open('xb')
        try:
            with stream:
                stream.write(b'DSPU0001' + struct.pack('>II', len(manifest), len(signature)))
                stream.write(manifest)
                stream.write(signature)
                for data in payload:
                    stream.write(data)
                stream.flush()
                os.fsync(stream.fileno())
            if commit is not None and release_commit(build, hashes, version, fingerprint) != commit:
                raise ValueError('checkout changed during signing; rebuild and retry')
            # Atomically publish without replacing an existing output. Keep
            # our partial name reserved until the final unlink below.
            try:
                os.link(temporary_output, output)
            except FileExistsError as error:
                raise ValueError('output exists; choose a fresh path') from error
        finally:
            temporary_output.unlink(missing_ok=True)
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version', required=True)
    parser.add_argument('--epoch', type=int, required=True, help='strictly increasing release sequence')
    parser.add_argument('--build', type=Path, default=ROOT / 'build')
    parser.add_argument('--out', type=Path, default=ROOT / 'build/disc-spotify-update.dspu')
    parser.add_argument('--key', type=Path, required=True)
    parser.add_argument('--public-key', type=Path, required=True)
    parser.add_argument('--min-base', type=int, default=1)
    parser.add_argument('--required-free', type=int, help='at least 8 MiB and payload + metadata, excluding reserve: max(8 MiB, required_free / 16)')
    args = parser.parse_args()
    package(args.build, args.out, args.key, args.public_key, args.version, args.epoch, args.min_base, args.required_free)
    print(args.out)


if __name__ == '__main__':
    main()
