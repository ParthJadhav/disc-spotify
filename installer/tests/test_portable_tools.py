"""Portable archive checks use synthetic tools. No downloads or hardware."""
import json
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import disc_installer as cli


class PortableTools(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.tag = 'linux-x86_64'
        self.tools = self.root / 'firmware/image/upstream/vendor' / self.tag
        self.tools.mkdir(parents=True)
        (self.root / 'SOURCE_COMMIT').write_text('fixture')
        self.receipt = self.root / 'PACKAGE-SHA256.json'
        for name in ('mksquashfs', 'unsquashfs', 'usbboot', 'disc_spl_lpddr3.bin',
                     'my_write6_dram.bin', 'lib/libusb.so'):
            tool = self.tools / name
            tool.parent.mkdir(exist_ok=True)
            tool.write_bytes(b'fixture')
        self.receipt.write_text(json.dumps({
            p.relative_to(self.root).as_posix(): cli.recipe.sha256(p)
            for p in self.tools.rglob('*') if p.is_file()
        }))
        for target in (patch.object(cli, 'ROOT', self.root),
                       patch.object(cli.recipe.bundle.platform_probe, 'host', return_value=('linux', 'x86_64')),
                       patch.object(cli.recipe, 'component_manifest', return_value={})):
            target.start()
            self.addCleanup(target.stop)

    def refused(self):
        with patch.object(cli, 'obtain_firmware') as obtain, patch.object(cli, 'run_diskos') as run, \
                patch.object(cli.recipe, 'build') as build:
            for command in ('build', 'install', 'restore-stock', 'setup-driver'):
                with self.subTest(command=command), self.assertRaisesRegex(ValueError, 'installer'):
                    cli.main([command, '--download'])
            obtain.assert_not_called()
            build.assert_not_called()
            run.assert_not_called()

    def test_incomplete_extraction_stops_before_firmware_or_device(self):
        (self.tools / 'mksquashfs').unlink()
        self.refused()

    def test_guided_installer_also_checks_before_downloading(self):
        import guided_installer as guided
        (self.tools / 'usbboot').unlink()
        with patch.object(cli, 'obtain_firmware') as obtain, self.assertRaisesRegex(ValueError, 'installer'):
            guided.DiskOSBackend().obtain('install', None, True, threading.Event(), threading.Lock())
        obtain.assert_not_called()

    def test_damaged_shared_library_is_detected(self):
        (self.tools / 'lib/libusb.so').write_bytes(b'damaged')
        self.refused()

    def test_incorrect_host_archive_is_detected(self):
        with patch.object(cli.recipe.bundle.platform_probe, 'host_tag', return_value='macos-arm64'):
            self.refused()

    def test_incomplete_or_missing_transport_receipt_is_detected(self):
        for value in ('{}', '[]', 'invalid'):
            self.receipt.write_text(value)
            self.refused()
        self.receipt.unlink()
        self.refused()

    def test_symlinked_tool_is_refused_even_when_bytes_match(self):
        tool = self.tools / 'usbboot'
        tool.unlink()
        tool.symlink_to('mksquashfs')
        self.refused()

    def test_unlisted_library_is_refused(self):
        (self.tools / 'lib/another.so').write_bytes(b'mixed version')
        self.refused()

    def test_frozen_app_and_components_archive_have_separate_layouts(self):
        self.receipt.unlink()
        with patch.object(sys, 'frozen', True, create=True):
            cli.check_portable_tools()
        self.tools.parent.rename(self.root / 'removed')
        cli.check_portable_tools()

    def test_unpack_metadata_does_not_prevent_use(self):
        (self.tools / '.DS_Store').write_bytes(b'fixture')
        (self.tools / '._usbboot').write_bytes(b'fixture')
        cli.check_portable_tools()

    def test_stock_restore_does_not_require_app_payload_or_notice_files(self):
        with patch.object(cli, 'obtain_firmware', return_value=Path('fixture')), \
                patch.object(cli, 'run_diskos', return_value=0) as run:
            self.assertEqual(cli.main(['restore-stock', '--download']), 0)
            run.assert_called_once_with('restore-stock', Path('fixture'))
            cli.recipe.component_manifest.assert_not_called()
