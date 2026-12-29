#!/usr/bin/env python3
"""Publish or check an advisory for the player. Never contacts a service or changes a DISC."""
import argparse
import datetime as dt
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'firmware/image'))
import update_trust


def version(value):
    # Player versions only. A Windows packaging suffix is not a firmware version.
    match = re.fullmatch(r'(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(alpha|beta|rc)\.(0|[1-9]\d*))?',
                         value, re.ASCII)
    if not match or len(value) > 32:
        raise ValueError('expected a player version such as 0.1.0-alpha.2')
    major, minor, patch, stage, number = match.groups()
    return int(major), int(minor), int(patch), ('alpha', 'beta', 'rc', None).index(stage), int(number or 0)


def manifest(latest, minimum, broken, issued):
    if version(minimum) > version(latest) or type(broken) is not bool:
        raise ValueError('invalid minimum version or outage flag')
    notice = dict(format='riffnook-status-1', latest=latest, minimum=minimum,
                  spotify_broken=broken, issued=issued.isoformat(),
                  expires=(issued + dt.timedelta(days=30)).isoformat())
    return (json.dumps(notice, sort_keys=True) + '\n').encode('ascii')


def verify(public, data, signature):
    update_trust.validate_public(public, dev=False)
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / 'signature'
        path.write_bytes(signature)
        subprocess.run(['openssl', 'dgst', '-sha256', '-verify', public, '-signature', path],
                       input=data, check=True, stdout=subprocess.DEVNULL)


def publish(folder, key, public, latest, minimum, broken, today):
    data = manifest(latest, minimum, broken, today)
    update_trust.signing_inputs(ROOT, key, public, dev=False)
    signature = subprocess.check_output(['openssl', 'dgst', '-sha256', '-sign', key], input=data)
    verify(public, data, signature)
    # Only publish both assets together after checking the signature.
    folder.mkdir(parents=True)
    (folder / 'status.json').write_bytes(data)
    (folder / 'status.sig').write_bytes(signature)


def check(folder, public, installed, today):
    with (folder / 'status.json').open('rb') as source, (folder / 'status.sig').open('rb') as sig:
        data, signature = source.read(1025), sig.read(81)
    if len(data) > 1024 or len(signature) > 80:
        raise ValueError('oversized status notice')
    verify(public, data, signature)
    info = json.loads(data)
    issued = dt.date.fromisoformat(info['issued'])
    if data != manifest(info['latest'], info['minimum'], info['spotify_broken'], issued):
        raise ValueError('unknown status format')
    if not issued <= today < dt.date.fromisoformat(info['expires']):
        raise ValueError('status expired or not yet valid')
    current = version(installed)
    if info['spotify_broken']:
        return 'Playback outage reported. Check the support page before reinstalling.'
    if current < version(info['minimum']):
        return f"Unsupported version. Update to {info['latest']}."
    if current < version(info['latest']):
        return f"Update available: {info['latest']}."
    return 'No update or outage announced in this notice.'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest='command')
    sign = commands.add_parser('sign')
    read = commands.add_parser('check')
    for command in (sign, read):
        command.add_argument('folder', type=Path)
        command.add_argument('--public-key', type=Path, required=True)
    sign.add_argument('--key', type=Path, required=True)
    sign.add_argument('--latest', required=True)
    sign.add_argument('--minimum', required=True)
    sign.add_argument('--broken', choices=['yes', 'no'], required=True)
    read.add_argument('--installed', required=True)
    args = parser.parse_args()
    today = dt.datetime.now(dt.timezone.utc).date()
    try:
        if args.command == 'sign':
            publish(args.folder, args.key, args.public_key, args.latest, args.minimum, args.broken == 'yes', today)
        else:
            print(check(args.folder, args.public_key, args.installed, today))
    except (OSError, ValueError, KeyError, TypeError, OverflowError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'Status unavailable: {error}\n')


if __name__ == '__main__':
    main()
