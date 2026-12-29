"""Windows image and release invariants. No device, driver access or network."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import disc_installer as cli
from diskos_installer import _build_capabilities, imagebuild, platform_probe
from diskos_installer.pseudofs import Archive, MARK


class WindowsImage(unittest.TestCase):
    def test_archive_preserves_stock_modes_before_and_after_edits(self):
        original = imagebuild.archive_extraction_fs
        with Archive(b'/ D 1 755 0 0\nbin D 1 755 0 0\n' + MARK) as stock:
            stock.file(b'bin/busybox', b'stock', 0o4755)
            with patch.object(cli.recipe, 'sys', platform='win32'), cli.recipe.stock_repack_modes('', '', {}):
                fs = imagebuild.archive_extraction_fs(stock)
                fs.replace_file(b'etc/diskos_manifest', b'manifest')
                self.assertEqual(fs.lstat(b'bin/busybox').st_mode & 0o7777, 0o4755)
                self.assertEqual(fs.lstat(b'etc/diskos_manifest').st_mode & 0o777, 0o644)
        self.assertIs(imagebuild.archive_extraction_fs, original)

    def test_image_directory_names_are_posix_even_on_windows(self):
        _, directories = cli.recipe.payload_modes({'update_public_keys': {'release.pem': 'digest'}})
        self.assertIn('etc/disc-spotify-update/keys', directories)

    def test_only_frozen_native_x64_with_embedded_capability_is_eligible(self):
        with patch.object(platform_probe, 'host', return_value=('windows', 'x86_64')):
            for frozen, native, enabled in [(False, True, True), (True, False, True),
                                             (True, True, False), (True, True, True)]:
                with (self.subTest(frozen=frozen, native=native, enabled=enabled),
                      patch.object(sys, 'frozen', frozen, create=True),
                      patch.object(platform_probe, 'windows_native_runtime', return_value=native),
                      patch.object(_build_capabilities, 'WINDOWS_FLASH', enabled)):
                    if frozen and native and enabled:
                        cli.require_flash_host()
                    else:
                        with self.assertRaises(ValueError):
                            cli.require_flash_host()


class WindowsEntry(unittest.TestCase):
    def test_private_child_never_opens_the_gui(self):
        import windows_entry as entry
        args = [entry.flash_child.CHILD_MODE, 'invalid']
        with (patch.object(entry.gui_entry, 'main', return_value=2) as dispatch,
              patch.object(entry.gui, 'main') as window):
            self.assertEqual(entry.main(args), 2)
            dispatch.assert_called_once_with(args)
            self.assertEqual(entry.main(['--windows-dev-flash']), 2)
            window.assert_not_called()

    def test_self_check_never_probes_usb_or_calls_the_installer(self):
        import windows_entry as entry
        with (patch.object(entry, 'self_check') as check,
              patch.object(entry.gui, 'main') as window):
            self.assertEqual(entry.main(['--self-check']), 0)
            check.assert_called_once_with(None)
            self.assertEqual(entry.main(['--check-image', 'fixture.zip']), 0)
            check.assert_called_with(Path('fixture.zip'))
            window.assert_not_called()

    def test_damaged_device_release_fails_before_extraction(self):
        import package_windows as package
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            package.stage_release(Path(__file__), None, None)
