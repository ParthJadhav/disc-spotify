"""Synthetic installer cache tests. No network, firmware or device access."""
import hashlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'installer'))
import disc_installer as cli
import package_release as package


class DownloadTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.cache = Path(temporary.name)
        self.data = b'synthetic package'
        digest = hashlib.sha256(self.data).hexdigest()
        for mock in [patch.object(cli.recipe, 'FIRMWARE_SHA256', digest),
                     patch.object(package.json, 'loads', return_value={
                         'url_prefix': 'https://fixture.invalid/',
                         'assets': {'fixture': {'name': 'host.zip', 'sha256': digest}}
                     })]:
            mock.start()
            self.addCleanup(mock.stop)

    def downloads(self):
        yield self.cache/'SNOWSKY_DISC_update_20260909_v257.zip', lambda: cli.obtain_firmware(None, True, self.cache)
        yield self.cache/'host.zip', lambda: package.download_tools('fixture', self.cache)

    def test_repair_corrupt_cache_and_reuse_verified_result(self):
        for target, obtain in self.downloads():
            with self.subTest(file=target.name):
                target.write_bytes(b'interrupted')
                with patch('urllib.request.urlopen', return_value=io.BytesIO(self.data)) as fetch:
                    self.assertTrue(obtain().samefile(target))
                    self.assertEqual(target.read_bytes(), self.data)
                    self.assertTrue(obtain().samefile(target))
                    fetch.assert_called_once()

    def test_rejected_download_preserves_prior_files(self):
        for target, obtain in self.downloads():
            with self.subTest(file=target.name):
                target.write_bytes(b'interrupted')
                old = target.with_suffix('.zip.partial')
                old.write_bytes(b'other writer')
                before = set(self.cache.iterdir())
                with patch('urllib.request.urlopen', return_value=io.BytesIO(b'invalid')) as fetch:
                    with self.assertRaises(ValueError):
                        obtain()
                    fetch.assert_called_once()
                self.assertEqual(set(self.cache.iterdir()), before)
                self.assertEqual(target.read_bytes(), b'interrupted')
                self.assertEqual(old.read_bytes(), b'other writer')

    def test_fresh_download_leaves_other_writers_partial_alone(self):
        for target, obtain in self.downloads():
            with self.subTest(file=target.name):
                old = target.with_suffix('.zip.partial')
                old.write_bytes(b'other writer')
                with patch('urllib.request.urlopen', return_value=io.BytesIO(self.data)):
                    self.assertTrue(obtain().samefile(target))
                self.assertEqual(old.read_bytes(), b'other writer')

    def test_interrupted_transfer_is_removed_and_retry_works(self):
        class Interrupted(io.BytesIO):
            def read(self, length):
                if self.tell():
                    raise TimeoutError
                return super().read(2)

            read1 = read

        for target, obtain in self.downloads():
            with self.subTest(file=target.name):
                before = set(self.cache.iterdir())
                with patch('urllib.request.urlopen', return_value=Interrupted(self.data)):
                    with self.assertRaises(TimeoutError):
                        obtain()
                self.assertEqual(set(self.cache.iterdir()), before)
                with patch('urllib.request.urlopen', return_value=io.BytesIO(self.data)):
                    self.assertEqual(obtain().read_bytes(), self.data)

    def test_cache_links_are_refused_without_altering_the_target(self):
        original = self.cache/'original'
        original.write_bytes(b'existing')
        for target, obtain in self.downloads():
            with self.subTest(file=target.name):
                target.symlink_to(original)
                with patch('urllib.request.urlopen') as fetch, self.assertRaises(ValueError):
                    obtain()
                fetch.assert_not_called()
                self.assertTrue(target.is_symlink())
                self.assertEqual(original.read_bytes(), b'existing')

    def test_explicit_input_is_never_replaced_or_downloaded(self):
        source = self.cache/'provided.zip'
        source.write_bytes(b'user file')
        with patch('urllib.request.urlopen') as fetch, self.assertRaises(ValueError):
            cli.obtain_firmware(source, False, self.cache)
        fetch.assert_not_called()
        self.assertEqual(source.read_bytes(), b'user file')
