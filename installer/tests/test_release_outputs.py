"""Release transport tests with synthetic archives. No host tool or USB access."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import package_release as package


class ReleaseOutputs(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / 'installer').mkdir()
        (self.root / 'installer/install.sh').write_text('#!/bin/sh\n')
        self.dist = self.root / 'dist'
        self.dist.mkdir()
        self.sums = self.dist / 'SHA256SUMS'
        self.source = self.dist / 'disc-spotify-1-source.tar.gz'
        self.component = self.dist / 'disc-spotify-1-components.tar.gz'
        self.installer = self.dist / 'disc-spotify-1-installer-macos-arm64.zip'
        self.app = self.dist / 'disc-spotify-1-app-macos-arm64.zip'
        self.source.write_bytes(b'earlier')
        self.sums.write_text(f'{package.recipe.sha256(self.source)}  {self.source.name}\n')
        for mock in (
            patch.object(package, 'ROOT', self.root),
            patch.object(package.recipe, 'component_manifest', return_value={'version': '1'}),
            patch.object(package.build_receipt, 'clean_commit', return_value='first'),
            patch.object(package.build_receipt, 'verify'),
            patch.object(package, 'check_app_host'),
            patch.object(package, 'make_source', side_effect=lambda path, commit: path.write_bytes(b'new')),
            patch.object(package, 'stage_components', side_effect=lambda stage, *_:
                         (stage / 'README.txt').write_text('Release notes')),
            patch.object(package, 'stage_notices'),
            patch.object(package.subprocess, 'run'),
            patch.object(package, 'download_tools'),
            patch.object(package, 'unpack_tools', side_effect=self.tools),
            patch.object(package, 'build_app', side_effect=lambda stage, out, name: (out/name).write_bytes(b'app')),
            patch.object(sys, 'argv', ['package_release', '--platform', 'macos-arm64', '--app']),
        ):
            mock.start()
            self.addCleanup(mock.stop)

    @staticmethod
    def tools(archive, target):
        tag = target.parents[2].name
        vendor = target / 'vendor' / tag
        vendor.mkdir(parents=True)
        for name in ('usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin'):
            if tag == 'windows-x86_64' and not name.endswith('.bin'):
                name += '.exe'
            (vendor / name).write_bytes(b'tool')

    def snapshot(self):
        return {p.name: p.read_bytes() for p in self.dist.iterdir()}

    def test_explicit_notices_must_verify_before_publish(self):
        before = self.snapshot()
        package.stage_notices.side_effect = ValueError('stale notices')
        with patch.object(sys, 'argv', ['package_release', '--notices', 'reports']):
            with self.assertRaisesRegex(ValueError, 'stale notices'):
                package.main()
        self.assertEqual(package.stage_notices.call_args.args[1], Path('reports'))
        package.subprocess.run.assert_not_called()
        package.download_tools.assert_not_called()
        self.assertEqual(self.snapshot(), before)

    def test_sums_only_include_outputs_from_this_invocation(self):
        old = self.dist / 'disc-spotify-1-installer-linux-x86_64-devssh.zip'
        old.write_bytes(b'earlier development build')
        (self.dist / 'unrelated.bin').write_bytes(b'private')
        package.main()
        expected = sorted([self.source, self.component, self.installer, self.app])
        self.assertEqual(self.sums.read_text(), ''.join(
            f'{package.recipe.sha256(path)}  {path.name}\n' for path in expected))
        self.assertEqual(old.read_bytes(), b'earlier development build')

    def test_complete_release_freezes_only_mac_and_lists_all_six_outputs(self):
        with patch.object(sys, 'argv', ['package_release', '--app']):
            package.main()
        package.subprocess.run.assert_called_once()
        command = package.subprocess.run.call_args.args[0]
        self.assertEqual(command[0], str(self.root / 'scripts/generate-dependency-notices.sh'))
        self.assertEqual(Path(command[1]), self.root / 'build/dependency-notices')
        self.assertTrue(Path(command[1]).is_dir())
        self.assertEqual(package.stage_notices.call_args.args[1], Path(command[1]))
        package.build_app.assert_called_once()
        self.assertEqual(package.build_app.call_args.args[0].name, 'macos-arm64')
        expected = sorted([self.source, self.component, self.installer, self.app,
                           self.dist / 'disc-spotify-1-installer-linux-x86_64.zip',
                           self.dist / 'disc-spotify-1-installer-windows-x86_64.zip'])
        self.assertEqual(self.sums.read_text(), ''.join(
            f'{package.recipe.sha256(path)}  {path.name}\n' for path in expected))

    def test_mac_app_can_ship_alongside_linux_without_windows(self):
        with patch.object(sys, 'argv', ['package_release', '--app', '--platform', 'macos-arm64',
                                        '--platform', 'linux-x86_64']):
            package.main()
        self.assertIn(self.app.name, self.sums.read_text())
        self.assertIn('installer-linux-x86_64.zip', self.sums.read_text())
        self.assertNotIn('windows', self.sums.read_text())

    def test_checkout_change_during_assembly_keeps_previous_release(self):
        before = self.snapshot()
        for revision in (None, 'second'):
            with self.subTest(revision=revision):
                package.build_receipt.clean_commit.side_effect = ['first', revision]
                with self.assertRaisesRegex(ValueError, 'checkout changed'):
                    package.main()
                self.assertEqual(package.make_source.call_args.args[1], 'first')
                self.assertEqual(package.stage_components.call_args.args[-1], 'first')
                self.assertEqual(self.snapshot(), before)

    def test_app_failure_preserves_previous_complete_set(self):
        before = self.snapshot()
        package.build_app.side_effect = RuntimeError('freeze failed')
        with self.assertRaisesRegex(RuntimeError, 'freeze failed'):
            package.main()
        self.assertEqual(self.snapshot(), before)

    def test_failed_publication_drops_completion_marker(self):
        self.source.unlink()
        self.source.mkdir()
        with self.assertRaises(OSError):
            package.main()
        self.assertFalse(self.sums.exists())
        self.assertTrue(self.source.is_dir())
        self.assertFalse((self.dist / '.publishing').exists())

    def test_competing_publisher_keeps_ownership(self):
        lock = self.dist / '.publishing'
        lock.mkdir()
        before = self.sums.read_bytes()
        with self.assertRaises(FileExistsError):
            package.main()
        self.assertTrue(lock.is_dir())
        self.assertEqual(self.sums.read_bytes(), before)
        self.assertEqual(self.source.read_bytes(), b'earlier')

    def test_output_links_do_not_redirect_writes(self):
        outside = self.root / 'outside'
        outside.write_bytes(b'untouched')
        for path in (self.source, self.component, self.installer, self.app, self.sums):
            path.unlink(missing_ok=True)
            path.symlink_to(outside)
        package.main()
        self.assertEqual(outside.read_bytes(), b'untouched')
        self.assertFalse(any(p.is_symlink() for p in self.dist.iterdir()))
