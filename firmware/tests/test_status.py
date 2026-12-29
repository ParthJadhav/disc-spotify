"""Exercise the release status commands with temporary signing keys."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / 'firmware/update/status.py'


class StatusNotice(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / 'build' / 'notice'
        self.public = self.root / 'public.pem'
        self.key = self.root / 'private.pem'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256',
                        '-out', self.key], check=True)
        self.key.chmod(0o600)
        subprocess.run(['openssl', 'pkey', '-in', self.key, '-pubout', '-out', self.public], check=True)

    def cli(self, action, *args, ok=True):
        result = subprocess.run([sys.executable, '-B', CLI, action, self.out, '--public-key', self.public, *args],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0 if ok else 1, result.stderr)
        if not ok:
            self.assertIn('Status unavailable', result.stderr)
            self.assertFalse(result.stdout)
        return result.stdout

    def sign(self, broken='no', minimum='0.1.0-alpha.2', ok=True):
        self.cli('sign', '--key', self.key, '--latest', '0.1.0-alpha.10', '--minimum', minimum,
                 '--broken', broken, ok=ok)

    def test_ordering_and_minimum(self):
        self.sign()
        self.sign('yes', ok=False)  # never replace an earlier release notice
        self.assertIn('Unsupported', self.cli('check', '--installed', '0.1.0-alpha.1'))
        self.assertIn('Update available', self.cli('check', '--installed', '0.1.0-alpha.2'))
        for installed in ('0.1.0-alpha.10', '0.1.0-beta.1', '0.1.0'):
            self.assertIn('No update', self.cli('check', '--installed', installed))
        self.cli('check', '--installed', '0.1.0-alpha.2-windows.1', ok=False)

    def test_outage_precedes_installer_advice_and_tampering_fails(self):
        self.sign('yes')
        self.assertIn('outage reported', self.cli('check', '--installed', '0.1.0-alpha.1'))
        path = self.out / 'status.json'
        path.write_bytes(path.read_bytes().replace(b'true', b'false'))
        self.cli('check', '--installed', '0.1.0', ok=False)

    def test_rejects_future_expired_or_malformed_even_when_signed(self):
        self.sign()
        path = self.out / 'status.json'
        original = json.loads(path.read_bytes())
        for days in (-30, 1, 0):
            issued = dt.datetime.now(dt.timezone.utc).date() + dt.timedelta(days=days)
            data = dict(original, issued=issued.isoformat(), expires=(issued + dt.timedelta(days=30)).isoformat())
            if days == 0:
                data['spotify_broken'] = 'false'
            path.write_text(json.dumps(data, sort_keys=True) + '\n')
            subprocess.run(['openssl', 'dgst', '-sha256', '-sign', self.key, '-out', self.out / 'status.sig', path],
                           check=True)
            self.cli('check', '--installed', '0.1.0', ok=False)

    def test_rejects_invalid_range_unsafe_key_and_dev_key(self):
        self.sign(minimum='0.1.0', ok=False)
        self.key.chmod(0o644)
        self.sign(ok=False)
        self.key.chmod(0o600)
        self.public = ROOT / 'firmware/update/keys/development.pem'
        self.sign(ok=False)
        self.assertFalse(self.out.exists())
