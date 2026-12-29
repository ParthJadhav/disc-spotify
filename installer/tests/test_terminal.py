"""Exercise the standalone terminal download and dispatch without USB or network."""
import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import riffnook


class Terminal(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)
        self.bundle = self.home / 'local release.zip'
        with zipfile.ZipFile(self.bundle, 'w') as archive:
            archive.writestr('disc-spotify/install.sh', 'exit 3')
        for mock in (patch.object(riffnook.sys, 'platform', 'linux'),
                     patch.object(riffnook.platform, 'machine', return_value='x86_64'),
                     patch.object(riffnook.platform, 'release', return_value='microsoft-standard-WSL2'),
                     patch.object(riffnook.os, 'geteuid', return_value=1000, create=True),
                     patch.object(Path, 'home', return_value=self.home),
                     patch.object(riffnook, 'SHA256', hashlib.sha256(self.bundle.read_bytes()).hexdigest())):
            mock.start()
            self.addCleanup(mock.stop)

    def test_uses_verified_release_and_preserves_confirmation_and_exit_status(self):
        with patch.object(riffnook.urllib.request, 'urlopen', return_value=self.bundle.open('rb')), \
                patch.object(riffnook.subprocess, 'call', return_value=3) as call:
            self.assertEqual(riffnook.main([]), 3)
            self.assertEqual(call.call_args.args[0][2:], ['install', '--download'])
            self.assertEqual(riffnook.main(['restore-stock', '--bundle', str(self.bundle),
                                            '--firmware', 'my stock.zip']), 3)
            self.assertEqual(call.call_args.args[0][2:], ['restore-stock', '--firmware', 'my stock.zip'])
            self.assertEqual(riffnook.main(['build', '--bundle', str(self.bundle)]), 3)
            self.assertEqual(call.call_args.args[0][2:], ['build', '--download', '--output',
                                                         str(Path.cwd() / 'disc-spotify.bin')])
        self.assertEqual(list(self.home.iterdir()), [self.bundle])

    @unittest.skipIf(sys.platform == 'win32', 'needs a POSIX shell')
    def test_extracted_script_runs_from_a_private_directory(self):
        self.assertEqual(riffnook.main(['build', '--bundle', str(self.bundle)]), 3)
        self.assertEqual(list(self.home.iterdir()), [self.bundle])

    def test_root_cannot_download_or_install(self):
        with patch.object(riffnook.os, 'geteuid', return_value=0), \
                patch.object(riffnook.urllib.request, 'urlopen') as download, self.assertRaises(SystemExit):
            riffnook.main([])
        download.assert_not_called()

    def test_modified_zip_never_runs(self):
        self.bundle.write_bytes(b'corrupt')
        with patch.object(riffnook.subprocess, 'call') as call, self.assertRaises(SystemExit):
            riffnook.main(['--bundle', str(self.bundle)])
        call.assert_not_called()
