"""Synthetic installer cache tests. No network, firmware or device access."""
import hashlib
from http.client import HTTPResponse
import io
from pathlib import Path
import sys
import tempfile
from threading import Event
import unittest
from unittest.mock import Mock, patch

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

    def test_terminal_default_downloads_without_prompt_and_offers_file_only_on_failure(self):
        with patch.object(cli, 'require_flash_host'), patch.object(cli, 'check_portable_tools'), \
             patch.object(cli, 'check_install_components'), patch.object(cli, 'run_diskos', return_value=0) as run, \
             patch('builtins.input', side_effect=AssertionError('unexpected firmware prompt')), \
             patch('urllib.request.urlopen', side_effect=[TimeoutError('offline'), io.BytesIO(self.data)]) as fetch:
            with self.assertRaisesRegex(ValueError, 'offline.*--firmware'):
                cli.main(['install', '--cache', str(self.cache)])
            run.assert_not_called()
            self.assertEqual(cli.main(['restore-stock', '--cache', str(self.cache)]), 0)
            self.assertEqual(fetch.call_count, 2)
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0], 'restore-stock')
            self.assertEqual(run.call_args.args[1].read_bytes(), self.data)

    def test_explicit_input_is_never_replaced_or_downloaded(self):
        source = self.cache/'provided.zip'
        source.write_bytes(b'user file')
        with patch('urllib.request.urlopen') as fetch, self.assertRaises(ValueError):
            cli.obtain_firmware(source, False, self.cache)
        fetch.assert_not_called()
        self.assertEqual(source.read_bytes(), b'user file')


class FirmwareResume(unittest.TestCase):
    """Exercise HTTPResponse.read1, including a quiet EOF before Content-Length."""
    data = b'0123456789abcdef'

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.cache = Path(temporary.name)
        self.target = self.cache / 'SNOWSKY_DISC_update_20260909_v257.zip'
        self.target.write_bytes(b'previous')
        pin = patch.object(cli.recipe, 'FIRMWARE_SHA256', hashlib.sha256(self.data).hexdigest())
        pin.start()
        self.addCleanup(pin.stop)

    def response(self, body, size=16, status=200, span=None):
        headers = [f'HTTP/1.1 {status} OK', 'Accept-Ranges: bytes', f'Content-Length: {size}']
        if span:
            headers.append('Content-Range: bytes ' + span)
        socket = Mock()
        socket.makefile.return_value = io.BytesIO(('\r\n'.join(headers) + '\r\n\r\n').encode() + body)
        response = HTTPResponse(socket)
        response.begin()
        self.addCleanup(response.close)
        return response

    def test_silent_truncation_resumes_at_first_missing_byte(self):
        first = self.response(self.data[:14])
        last = self.response(self.data[14:], 2, 206, '14-15/16')
        with patch('urllib.request.urlopen', side_effect=[first, last]) as fetch:
            result = cli.obtain_firmware(None, True, self.cache)
        self.assertEqual(result.read_bytes(), self.data)
        self.assertEqual(fetch.call_count, 2)
        request = fetch.call_args.args[0]
        self.assertEqual(request.full_url, cli.recipe.FIRMWARE_URL)
        self.assertEqual(request.get_header('Range'), 'bytes=14-')
        self.assertEqual(list(self.cache.iterdir()), [self.target])

    def test_read_failure_and_server_ignoring_range(self):
        for error in (TimeoutError, ConnectionResetError):
            with self.subTest(error=error):
                self.target.write_bytes(b'previous')
                first = self.response(self.data[:3])
                with patch.object(first, 'read1', side_effect=[self.data[:3], error()]), \
                     patch('urllib.request.urlopen', side_effect=[first, self.response(self.data)]) as fetch:
                    result = cli.obtain_firmware(None, True, self.cache)
                self.assertEqual(result.read_bytes(), self.data)
                self.assertEqual(fetch.call_args.args[0].get_header('Range'), 'bytes=3-')

    def test_one_retry_only_and_no_mixed_or_unverified_cache(self):
        for tail, size, span in [(b'e', 2, '14-15/16'), (b'ef', 2, '13-14/16'),
                                 (b'ef', 2, '14-15/17'), (b'ef', 2, None),
                                 (b'ef', 3, '14-15/16'), (b'no', 2, '14-15/16')]:
            with self.subTest(tail=tail, size=size, span=span):
                replies = [self.response(self.data[:14]), self.response(tail, size, 206, span)]
                with patch('urllib.request.urlopen', side_effect=replies) as fetch:
                    with self.assertRaises(ValueError):
                        cli.obtain_firmware(None, True, self.cache)
                self.assertEqual(fetch.call_count, 2)
                self.assertEqual(self.target.read_bytes(), b'previous')
                self.assertEqual(list(self.cache.iterdir()), [self.target])

    def test_cancellation_at_eof_prevents_resume(self):
        cancelled = Event()
        first = self.response(self.data[:14])
        read1 = first.read1

        def read(size):
            block = read1(size)
            if not block:
                cancelled.set()
            return block

        with patch.object(first, 'read1', side_effect=read), patch('urllib.request.urlopen', return_value=first) as fetch:
            with self.assertRaises(InterruptedError):
                cli.obtain_firmware(None, True, self.cache, cancelled)
        fetch.assert_called_once()
        self.assertEqual(self.target.read_bytes(), b'previous')

    def test_zero_bytes_or_oversized_response_never_retries(self):
        for size in (16, 512 * 1024 * 1024 + 1):
            with patch('urllib.request.urlopen', return_value=self.response(b'', size)) as fetch:
                with self.assertRaises(ValueError):
                    cli.obtain_firmware(None, True, self.cache)
            fetch.assert_called_once()
            self.assertEqual(self.target.read_bytes(), b'previous')

    def test_cancel_after_resume_notice_does_not_open_another_socket(self):
        cancelled = Event()

        def report(message):
            if 'Resuming' in message:
                cancelled.set()

        with patch('urllib.request.urlopen', return_value=self.response(self.data[:5])) as fetch:
            with self.assertRaises(InterruptedError):
                cli.obtain_firmware(None, True, self.cache, cancelled, report=report)
        fetch.assert_called_once()
        self.assertEqual(self.target.read_bytes(), b'previous')
