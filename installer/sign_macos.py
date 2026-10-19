#!/usr/bin/env python3
"""Optional Developer ID signing + notarization. Secrets stay in the Keychain."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


MACHO = {b'\xfe\xed\xfa\xce', b'\xce\xfa\xed\xfe', b'\xfe\xed\xfa\xcf', b'\xcf\xfa\xed\xfe',
         b'\xca\xfe\xba\xbe', b'\xbe\xba\xfe\xca', b'\xca\xfe\xba\xbf', b'\xbf\xba\xfe\xca'}


def sign(app, env=None):
    env = os.environ if env is None else env
    identity, profile = env.get('SPOTIDISC_CODESIGN_IDENTITY'), env.get('SPOTIDISC_NOTARY_PROFILE')
    if bool(identity) != bool(profile):
        raise ValueError('Provide both SPOTIDISC_CODESIGN_IDENTITY and SPOTIDISC_NOTARY_PROFILE, or neither')
    if not identity:
        print('No signing credentials supplied: ad-hoc app only; Gatekeeper override required.')
        return
    if not identity.startswith('Developer ID Application:'):
        raise ValueError('Expected a Developer ID Application identity in the login Keychain')
    # Sign all nested Mach-O first (including DATA host tools), then framework
    # containers, then the app. Never use --deep as a substitute for inside-out signing.
    files = set()
    for path in app.rglob('*'):
        if path.is_file() and not path.is_symlink():
            with path.open('rb') as stream:
                if stream.read(4) in MACHO:
                    files.add(path)
    frameworks = [p for p in app.rglob('*.framework') if not p.is_symlink()]
    for path in sorted(files, key=str) + sorted(frameworks, key=lambda p: len(p.parts), reverse=True) + [app]:
        subprocess.run(['codesign', '--force', '--sign', identity, '--options', 'runtime',
                        '--timestamp', str(path)], check=True)
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)
    with tempfile.TemporaryDirectory(prefix='spotidisc-notary-') as temporary:
        archive = Path(temporary) / 'app.zip'
        subprocess.run(['/usr/bin/ditto', '-c', '-k', '--keepParent', str(app), str(archive)], check=True)
        result = subprocess.run(['xcrun', 'notarytool', 'submit', str(archive), '--keychain-profile', profile,
                                 '--wait', '--output-format', 'json'], check=True, capture_output=True, text=True)
        if json.loads(result.stdout).get('status') != 'Accepted':
            raise ValueError('Apple did not accept notarization; inspect the notarytool submission log')
    subprocess.run(['xcrun', 'stapler', 'staple', str(app)], check=True)
    subprocess.run(['xcrun', 'stapler', 'validate', str(app)], check=True)
    subprocess.run(['spctl', '--assess', '--type', 'execute', str(app)], check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('app', type=Path)
    sign(parser.parse_args().app.resolve())
