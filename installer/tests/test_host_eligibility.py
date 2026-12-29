"""Host checks must run before requesting firmware or looking for a DISC."""
import os
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import disc_installer as cli
import guided_installer as guided
from diskos_installer import platform_probe


class HostEligibility(unittest.TestCase):
    def setUp(self):
        def replace(module, name, **kwargs):
            mock = patch.object(module, name, **kwargs)
            self.addCleanup(mock.stop)
            return mock.start()

        self.host = replace(platform_probe, 'host', return_value=('windows', 'x86_64'))
        self.obtain = replace(cli, 'obtain_firmware', return_value=Path('fixture.zip'))
        self.run_diskos = replace(cli, 'run_diskos', return_value=0)
        self.build = replace(cli.recipe, 'build')
        self.components = replace(cli.recipe, 'component_manifest', return_value={})
        replace(cli, 'check_development_ssh')

    @patch.dict(os.environ, DISKOS_WINDOWS_DEV_FLASH='1')
    def test_windows_refuses_before_prompt_download_or_device(self):
        for command in ('install', 'restore-stock'):
            for flags in ([], ['--download'], ['--firmware', 'fixture.zip']):
                with self.subTest(command=command, flags=flags), self.assertRaisesRegex(
                        ValueError, 'packaged Windows x64 app.*build'):
                    cli.main([command, *flags])
        self.components.assert_not_called()
        self.obtain.assert_not_called()
        self.run_diskos.assert_not_called()

    def test_guided_refuses_before_file_selection_or_download(self):
        for download in (False, True):
            with self.subTest(download=download), self.assertRaisesRegex(ValueError, 'packaged Windows x64 app'):
                guided.DiskOSBackend().obtain('install', None, download, threading.Event(), threading.Lock())
        self.obtain.assert_not_called()

    def test_windows_build_still_available_without_usb(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(platform_probe, 'maskrom_count') as count:
            output = Path(tmp) / 'test.bin'
            self.assertEqual(cli.main(['build', '--firmware', 'fixture.zip', '--output', str(output)]), 0)
            self.build.assert_called_once_with(Path('fixture.zip'), output)
            self.run_diskos.assert_not_called()
            count.assert_not_called()

    def test_supported_hosts_continue_to_upstream(self):
        for host in [('linux', 'x86_64'), ('macos', 'arm64')]:
            self.host.return_value = host
            for command in ('install', 'restore-stock'):
                with self.subTest(host=host, command=command):
                    self.assertEqual(cli.main([command, '--download']), 0)
                    self.run_diskos.assert_called_with(command, Path('fixture.zip'))
