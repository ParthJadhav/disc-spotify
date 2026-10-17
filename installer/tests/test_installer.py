"""No USB: external install/restore boundaries are mocked in every test."""
import importlib.util
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'installer'))
sys.path.insert(0, str(ROOT / 'firmware/tests'))
from mips_fixture import hard_elf
import disc_installer as cli
import package_release as package
recipe = cli.recipe


class Installer(unittest.TestCase):
    def make_components(self, root):
        for destination, source in recipe.COMPONENTS.items():
            path = root / source
            path.parent.mkdir(parents=True, exist_ok=True)
            if destination.startswith('etc/'):
                path.write_text('#!/bin/sh\nexit 0\n')
            else:
                path.write_bytes(hard_elf())

        keys = root / 'firmware/update/keys'
        keys.mkdir(parents=True, exist_ok=True)
        (keys / 'development.pem').write_bytes((ROOT / 'firmware/update/keys/development.pem').read_bytes())
        (keys.parent / 'base-epoch').write_text('0\n')

    def test_wrong_firmware_is_rejected_before_build_or_usb(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'bad.zip'
            path.write_bytes(b'wrong firmware')
            with self.assertRaisesRegex(ValueError, 'SHA-256 mismatch'):
                cli.obtain_firmware(path, False, Path(temporary))
            with patch.object(recipe.imagebuild, 'build_image') as build:
                with self.assertRaises(ValueError):
                    recipe.build(path, Path(temporary) / 'image.bin')
                build.assert_not_called()

    def test_component_bundle_rejects_tampering_and_missing_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            expected = recipe.component_manifest(root)
            (root / 'component-manifest.json').write_bytes(recipe.encoded(expected))
            self.assertEqual(recipe.component_manifest(root), expected)
            (root / 'build/helper/disc-audio').write_bytes(b'\x7fELF\x01\x01'+b'\0'*12+b'\x08\0changed')
            with self.assertRaises(ValueError):
                recipe.component_manifest(root)

    def test_packaging_rejects_wrong_float_abi(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            manifest = recipe.component_manifest(root)
            self.assertEqual(manifest['components']['opt/diskos/bin/disc-audio']['float'], 'hard')
            path = root / 'build/helper/disc-audio'
            elf = hard_elf()
            elf[123] = 3
            path.write_bytes(elf)
            with self.assertRaisesRegex(ValueError, 'fp_abi'):
                recipe.component_manifest(root)

    def test_shared_upstream_edit_layers_all_outputs_and_restores_hooks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            from diskos_installer.buildfs import TreeFS
            output = root / 'rootfs'
            output.mkdir()
            fs = TreeFS(output)
            if sys.platform == 'darwin':
                (output / 'test-link').symlink_to('/not-opened')
            with patch.object(recipe.imagebuild, 'edit_image', return_value=('boot', 'busybox', 'ui', 20)) as original:
                old_data = recipe.bundle.data
                with recipe.shipping_components(root) as manifest:
                    result = recipe.imagebuild.edit_image(fs, 'ui', 'public', None)
                    original.assert_called_once()
                    self.assertEqual(result[0], 'boot')
                    if sys.platform == 'darwin':
                        self.assertEqual((output / 'test-link').lstat().st_mode & 0o777, 0o777)
                    for destination, info in manifest['components'].items():
                        self.assertEqual(recipe.sha256(output / destination), info['sha256'])
                    self.assertEqual(json.loads((output / 'opt/disc-spotify-resident/manifest.json').read_text()), manifest)
                    self.assertEqual((output / 'etc/disc-spotify-update/keys/development.pem').read_bytes(),
                                     (ROOT / 'firmware/update/keys/development.pem').read_bytes())
                    self.assertEqual((output / 'etc/disc-spotify-update/base-epoch').read_text(), '0\n')
                    self.assertEqual(recipe.bundle.data('diskos-artdec'), str(root / 'build/ui/diskos-artdec'))
                    with self.assertRaises(ValueError):
                        recipe.imagebuild.edit_image(fs, 'ui', 'dev', None)
                self.assertIs(recipe.imagebuild.edit_image, original)
                self.assertIs(recipe.bundle.data, old_data)

    def test_release_retains_updater_source_keys_and_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / 'source'
            root.mkdir()
            self.make_components(root)
            for directory in ['firmware/image', 'installer', 'docs']:
                (root / directory).mkdir(parents=True, exist_ok=True)
            (root / 'firmware/image/mips_elf.py').write_bytes((ROOT / 'firmware/image/mips_elf.py').read_bytes())
            (root / 'firmware/update/updater.c').write_text('updater source\n')
            (root / 'firmware/VERSION').write_text('0.1.0-dev\n')
            for name in ['LICENSE', 'THIRD_PARTY.md']:
                (root / name).write_text('notice\n')
            source = Path(temporary) / 'source.tar.gz'
            source.write_bytes(b'source archive placeholder')
            stage = Path(temporary) / 'release'
            stage.mkdir()
            manifest = recipe.component_manifest(root)
            with patch.object(package, 'ROOT', root):
                package.stage_components(stage, manifest, source)
            self.assertTrue((stage / 'build/updater/disc-update').is_file())
            self.assertEqual((stage / 'firmware/image/mips_elf.py').read_bytes(),
                             (ROOT / 'firmware/image/mips_elf.py').read_bytes())
            self.assertEqual((stage / 'firmware/update/updater.c').read_text(), 'updater source\n')
            self.assertEqual((stage / 'firmware/update/keys/development.pem').read_bytes(),
                             (ROOT / 'firmware/update/keys/development.pem').read_bytes())
            self.assertEqual((stage / 'firmware/update/base-epoch').read_text(), '0\n')

    def test_upstream_install_and_restore_keep_prompts_and_no_overrides(self):
        from diskos_installer import __main__ as upstream
        with patch.object(upstream, 'main', return_value=0) as main, patch.object(recipe, 'component_manifest', return_value={'components': {}}):
            self.assertEqual(cli.run_diskos('install', Path('/official.zip')), 0)
            self.assertEqual(main.call_args.args[0], ['install', '--firmware', '/official.zip', '--no-ota'])
            cli.run_diskos('restore-stock', Path('/official.zip'))
            self.assertEqual(main.call_args.args[0], ['restore-stock', '--firmware', '/official.zip'])
            for call in main.call_args_list:
                self.assertNotIn('--yes', call.args[0])
                self.assertNotIn('--windows-dev-flash', call.args[0])

    def test_build_command_cannot_enter_upstream_usb_flow(self):
        with patch.object(recipe, 'component_manifest'), patch.object(cli, 'obtain_firmware', return_value=Path('/official.zip')), patch.object(recipe, 'build') as build, patch.object(cli, 'run_diskos', side_effect=AssertionError('USB flow')):
            self.assertEqual(cli.main(['build', '--download']), 0)
            build.assert_called_once()

    def test_restore_does_not_require_our_component_bundle(self):
        from diskos_installer import __main__ as upstream
        with patch.object(upstream, 'main', return_value=0), patch.object(recipe, 'shipping_components', side_effect=AssertionError('components required')):
            self.assertEqual(cli.run_diskos('restore-stock', Path('/official.zip')), 0)

    def test_tool_archive_paths_cannot_escape(self):
        for name in ['../bad', '/absolute', 'x/../../bad', 'x\\bad']:
            with self.assertRaises(ValueError):
                package.safe_name(name)
        self.assertEqual(str(package.safe_name('release/vendor/macos-arm64/usbboot')), 'release/vendor/macos-arm64/usbboot')

    def test_pinned_release_archives_match_downloads_when_present(self):
        config = json.loads((ROOT / 'installer/upstream-releases.json').read_text())
        for item in config['assets'].values():
            archive = ROOT / 'build/upstream/releases' / item['name']
            if archive.exists():
                self.assertEqual(recipe.sha256(archive), item['sha256'])


if __name__ == '__main__':
    unittest.main()
