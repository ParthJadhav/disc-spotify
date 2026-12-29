"""Public update trust policy shared by image and bundle packaging."""
import hashlib
import json
import os
from pathlib import Path
import base64
import binascii

# SHA-256 of SubjectPublicKeyInfo DER, independent of PEM formatting/name.
DEVELOPMENT_FINGERPRINT = 'b48e0db6a8719244bfabe5b0dc9b2e1030bb7a9790834cfb14df55603a97c8ec'


def development():
    return os.environ.get('DISC_DEV_KEY') == '1' or os.environ.get('DISC_DEV_SSH') == '1'


def validate_public(path, dev=None):
    path = Path(path)
    if path.is_symlink() or not path.is_file():
        raise ValueError('update public key must be a regular file')
    # Accept one canonical P-256 SPKI encoding. Alternate/compressed encodings
    # fail closed rather than evading the development fingerprint. No host
    # OpenSSL executable is needed by portable installers (notably Windows).
    try:
        lines = path.read_bytes().strip().splitlines()
        if lines[0] != b'-----BEGIN PUBLIC KEY-----' or lines[-1] != b'-----END PUBLIC KEY-----':
            raise ValueError('expected public SPKI PEM')
        der = base64.b64decode(b''.join(lines[1:-1]), validate=True)
        prefix = bytes.fromhex('3059301306072a8648ce3d020106082a8648ce3d03010703420004')
        if len(der) != len(prefix) + 64 or not der.startswith(prefix):
            raise ValueError('expected uncompressed P-256 SPKI')
        x, y = int.from_bytes(der[-64:-32], 'big'), int.from_bytes(der[-32:], 'big')
        prime = 2**256 - 2**224 + 2**192 + 2**96 - 1
        b = int('5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b', 16)
        if x >= prime or y >= prime or (y*y - (x*x*x - 3*x + b)) % prime:
            raise ValueError('invalid P-256 point')
    except (IndexError, ValueError, binascii.Error) as error:
        raise ValueError('invalid update public key: canonical P-256 SPKI PEM required') from error
    fingerprint = hashlib.sha256(der).hexdigest()
    if fingerprint == DEVELOPMENT_FINGERPRINT and not (development() if dev is None else dev):
        raise ValueError('release refuses the development update key fingerprint')
    return fingerprint


def signing_inputs(root, key, public, *, dev=None):
    fingerprint = validate_public(public, dev=dev)
    if fingerprint != DEVELOPMENT_FINGERPRINT and public.resolve().is_relative_to(root):
        raise ValueError("production public key input must stay outside the repository")
    if key.is_symlink() or not key.is_file() or key.stat().st_mode & 0o077:
        raise ValueError('signing key must be a private regular file (0600)')
    # Prevent accidental inclusion in source/release tarballs, even with an explicit override.
    if key.resolve().is_relative_to(root):
        raise ValueError('private key must stay outside the repository')
    return fingerprint


def read_manifest(root):
    try:
        manifest = json.loads((root / 'component-manifest.json').read_text(encoding='utf-8'))
    except (ValueError, RecursionError) as error:
        raise ValueError('invalid component bundle manifest') from error
    if not isinstance(manifest, dict):
        raise ValueError('invalid component bundle manifest')
    return manifest


def public_keys(root):
    external = os.environ.get('DISC_UPDATE_PUBLIC_KEY')
    if external:
        path = Path(external).expanduser()
        if path.resolve().is_relative_to(root.resolve()):
            raise ValueError('production public key input must stay outside the repository')
        keys = {'release.pem': path}
    elif (root / 'component-manifest.json').is_file():
        # Released installers carry the pinned public half, never the private key. A development bundle (packaged only
        # with the explicit dev opt-in and named -devkey/-devssh) records that in its manifest, so the double-clicked
        # app trusts its bundled dev key without DISC_DEV_SSH in the environment. Release bundles never carry that key.
        keys = {p.name: p for p in (root / 'firmware/update/keys').glob('*.pem')}
        manifest = read_manifest(root)
        bundled_dev = bool(manifest.get('development_update_key') or manifest.get('development_ssh_at_boot'))
        if not 1 <= len(keys) <= 8:
            raise ValueError('one to eight read-only update public keys required')
        for key in keys.values():
            validate_public(key, True if bundled_dev else None)
        return keys
    elif development():
        keys = {'development.pem': root / 'firmware/update/keys/development.pem'}
    else:
        raise ValueError('release requires DISC_UPDATE_PUBLIC_KEY outside the repository')
    if not 1 <= len(keys) <= 8:
        raise ValueError('one to eight read-only update public keys required')
    for key in keys.values():
        validate_public(key)
    return keys


def check_development_ssh(root, manifest=None):
    if (os.environ.get('DISC_DEV_SSH') == '1'
            or (manifest or {}).get('development_ssh_at_boot')
            or 'etc/init.d/S98disc_dev_ssh' in (manifest or {}).get('components', {})
            or ((root / 'component-manifest.json').exists()
                and (root / 'firmware/init/S98disc_dev_ssh').exists())):
        if os.environ.get('DISC_DEV_SSH') != '1':
            raise ValueError('dev-SSH bundle requires explicit DISC_DEV_SSH=1')
