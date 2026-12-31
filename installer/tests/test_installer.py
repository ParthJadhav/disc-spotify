"""No USB: external install/restore boundaries are mocked in every test."""
import importlib.util
import io
import json
import os
import shutil
import subprocess
import base64
from contextlib import nullcontext
import zipfile
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'installer'))
sys.path.insert(0, str(ROOT / 'firmware/tests'))
from mips_fixture import component_elf, hard_elf
import disc_installer as cli
import product
import package_release as package
recipe = cli.recipe


class Installer(unittest.TestCase):
    def setUp(self):
        self.trust = tempfile.TemporaryDirectory()
        self.addCleanup(self.trust.cleanup)
        self.public = Path(self.trust.name) / 'release.pem'
        # P-256 generator point: public test fixture, no private signing key.
        point = bytes.fromhex('3059301306072a8648ce3d020106082a8648ce3d03010703420004'
            '6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296'
            '4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5')
        self.public.write_bytes(b'-----BEGIN PUBLIC KEY-----\n' + base64.encodebytes(point)
                                + b'-----END PUBLIC KEY-----\n')
        env = patch.dict(os.environ, {'DISC_UPDATE_PUBLIC_KEY': str(self.public), 'DISC_BASE_EPOCH': '1',
                                    'DISC_DEV_KEY': '0', 'DISC_DEV_SSH': '0'})
        env.start()
        self.addCleanup(env.stop)

    def make_components(self, root):
        upstream = root / 'firmware/image/upstream'
        shutil.copytree(ROOT / 'firmware/image/upstream/payload', upstream / 'payload')
        shutil.copyfile(ROOT / 'firmware/image/upstream/UPSTREAM.json', upstream / 'UPSTREAM.json')
        for destination, source in recipe.COMPONENTS.items():
            path = root / source
            path.parent.mkdir(parents=True, exist_ok=True)
            if destination.startswith('etc/'):
                path.write_text('#!/bin/sh\nexit 0\n')
            else:
                path.write_bytes(component_elf(path.name))

        (root / 'firmware/VERSION').write_text('0.1.0-dev\n')
        keys = root / 'firmware/update/keys'
        keys.mkdir(parents=True, exist_ok=True)
        (keys / 'development.pem').write_bytes((ROOT / 'firmware/update/keys/development.pem').read_bytes())
        (keys.parent / 'base-epoch').write_text('0\n')

    def test_damaged_diskos_payload_stops_before_download_but_preserves_restore(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            upstream = root / 'firmware/image/upstream'
            payload = upstream / 'payload/diskos-launch'
            payload.write_bytes(b'wrong release')
            with (patch.object(cli, 'ROOT', root), patch.object(cli, 'require_flash_host'),
                  patch.object(recipe, 'build', return_value=None),
                  patch.object(cli, 'obtain_firmware', return_value=Path('fixture')) as obtain,
                  patch.object(cli, 'run_diskos', return_value=0) as run):
                for command in ('build', 'install'):
                    with self.assertRaisesRegex(ValueError, 'diskOS.*diskos-launch'):
                        cli.main([command, '--download'])
                obtain.assert_not_called()
                run.assert_not_called()
                self.assertEqual(cli.main(['restore-stock', '--download']), 0)
                run.assert_called_once_with('restore-stock', Path('fixture'))
            # A different set of payload files and its own matching inventory
            # cannot silently substitute for the diskOS revision we package.
            inventory = upstream / 'UPSTREAM.json'
            data = json.loads(inventory.read_bytes())
            data['files']['payload/diskos-launch'] = recipe.sha256(payload)
            inventory.write_bytes(recipe.encoded(data))
            with self.assertRaisesRegex(ValueError, 'diskOS.*UPSTREAM.json'):
                recipe.component_manifest(root)

    def test_diskos_payload_preflight_checks_each_shipped_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            for name in ('S96diskos_select', 'diskos-launch', 'diskos-bootprobe', 'diskos-selected',
                         'diskos-rmguard', 'diskos-debug.sh', 'dropbearmulti'):
                with self.subTest(name=name):
                    path = root / 'firmware/image/upstream/payload' / name
                    original = path.read_bytes()
                    path.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
                    with self.assertRaisesRegex(ValueError, 'diskOS.*' + name):
                        recipe.component_manifest(root)
                    path.write_bytes(original)
            path.unlink()
            with self.assertRaisesRegex(ValueError, 'diskOS.*dropbearmulti'):
                recipe.component_manifest(root)
            path.symlink_to(ROOT / 'firmware/image/upstream/payload/dropbearmulti')
            with self.assertRaisesRegex(ValueError, 'diskOS.*dropbearmulti'):
                recipe.component_manifest(root)

    def diskos_inventory(self):
        files = {}
        for path in ('etc/init.d/S96diskos_select', 'opt/diskos/bin/diskos-launch',
                     'opt/diskos/bin/diskos-selected', 'opt/diskos/bin/diskos-bootprobe',
                     'bin/rm', 'opt/diskos/bin/rm', 'usr/project/dropbearmulti',
                     'usr/project/diskos-debug.sh'):
            name = 'diskos-rmguard' if path.endswith('/rm') else Path(path).name
            digest = recipe.sha256(ROOT / 'firmware/image/upstream/payload' / name)
            files[path] = dict(type='R', mode='0755', uid=0, gid=0, xattrs={}, links=[path], sha256=digest)
        stock = {'bin/rm': {'type': 'S', 'target': 'busybox'}}
        return stock, files

    def test_repacked_image_must_contain_the_pinned_diskos_bytes(self):
        stock, files = self.diskos_inventory()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / 'image.bin'
            output.write_bytes(bytes(4096))
            with (patch.object(recipe, 'inventory', return_value=files),
                  patch.object(recipe.imagebuild, 'IMG_SIZE', 4096)):
                def audit():
                    return recipe.audit(None, output, root, {'update_public_keys': {}}, before=stock)
                audit()
                for path, row in files.items():
                    with self.subTest(path=path), patch.dict(row, sha256='damaged'):
                        with self.assertRaisesRegex(ValueError, 'diskOS.*' + path):
                            audit()
                del files['usr/project/dropbearmulti']
                with self.assertRaisesRegex(ValueError, 'diskOS.*dropbearmulti'):
                    audit()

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

    def build_local_image(self, output, during_build=None):
        # Keep the shipping adapter, size check, audit and publication real.
        def pack(stock, ui, variant, destination, work, **kwargs):
            Path(destination).write_bytes(bytes(4096))
            if during_build:
                during_build()

        stock_files, packed_files = self.diskos_inventory()

        def inventory(path, work):
            return stock_files if Path(path).name == 'stock.squashfs' else packed_files

        with (patch.object(recipe, 'verify_firmware'),
              patch.object(recipe, 'component_manifest', return_value={'update_public_keys': {}}),
              patch.object(recipe.imagebuild, 'extract_stock_rootfs'),
              patch.object(recipe.imagebuild, 'IMG_SIZE', 4096),
              patch.object(recipe.imagebuild, 'build_image', side_effect=pack),
              patch.object(recipe, 'inventory', side_effect=inventory)):
            return recipe.build('fixture.zip', output)

    def test_local_image_preserves_existing_report_and_dangling_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            output = folder / 'player.bin'
            report = folder / 'player.manifest.json'
            report.write_bytes(b'earlier build')
            with self.assertRaisesRegex(ValueError, 'output exists'):
                self.build_local_image(output)
            self.assertEqual(report.read_bytes(), b'earlier build')
            self.assertFalse(output.exists())
            report.unlink()
            for path in (output, report):
                path.symlink_to('absent')
                with self.assertRaisesRegex(ValueError, 'output exists'):
                    self.build_local_image(output)
                self.assertEqual(list(folder.iterdir()), [path])
                self.assertTrue(path.is_symlink())
                path.unlink()

    def test_local_image_does_not_overwrite_a_competing_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            output = folder / 'player.bin'
            report = folder / 'player.manifest.json'
            for path in (output, report):
                with self.subTest(path=path.name):
                    with self.assertRaisesRegex(ValueError, 'output exists'):
                        self.build_local_image(output, lambda: path.write_bytes(b'winner'))
                    self.assertEqual(path.read_bytes(), b'winner')
                    self.assertEqual(list(folder.iterdir()), [path])
                    path.unlink()

    def test_local_image_is_hidden_until_complete_and_retryable_on_failure(self):
        def interrupted():
            raise OSError('disk full')

        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            output = folder / 'my player.bin'
            report = folder / 'my player.manifest.json'
            with self.assertRaisesRegex(OSError, 'disk full'):
                self.build_local_image(output, interrupted)
            self.assertEqual(list(folder.iterdir()), [])
            result = self.build_local_image(output, lambda: self.assertFalse(output.exists()))
            self.assertEqual(result, json.loads(report.read_bytes()))
            self.assertEqual(result['image']['sha256'], recipe.sha256(output))
            self.assertEqual(set(folder.iterdir()), {output, report})

    def test_packaged_components_require_a_regular_manifest_even_with_external_trust(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            expected = recipe.component_manifest(root)
            pin = root / 'component-manifest.json'
            with patch.object(sys, 'frozen', True, create=True), self.assertRaisesRegex(ValueError, 'manifest'):
                recipe.component_manifest(root)
            for marker in ('SOURCE_COMMIT', 'PACKAGE-SHA256.json'):
                (root / marker).write_text('fixture')
                with self.subTest(marker=marker), self.assertRaisesRegex(ValueError, 'manifest'):
                    recipe.component_manifest(root)
                (root / marker).unlink()
            other = root / 'other.json'
            other.write_bytes(recipe.encoded(expected))
            pin.symlink_to(other)
            with self.assertRaisesRegex(ValueError, 'manifest'):
                recipe.component_manifest(root)
            pin.unlink()
            for data in ('[]', 'null', '{', '[' * 2000 + ']' * 2000):
                pin.write_text(data)
                with self.assertRaisesRegex(ValueError, 'manifest'):
                    recipe.component_manifest(root)
            pin.write_bytes(recipe.encoded(expected))
            self.assertEqual(recipe.component_manifest(root), expected)

    def test_component_bundle_rejects_tampering_and_missing_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            expected = recipe.component_manifest(root)
            (root / 'component-manifest.json').write_bytes(recipe.encoded(expected))
            self.assertEqual(recipe.component_manifest(root), expected)
            path = root / 'build/helper/disc-audio'
            altered = hard_elf()
            altered[-1] ^= 1  # Keep the ABI valid: exercise the pinned hash check.
            path.write_bytes(altered)
            with self.assertRaisesRegex(ValueError, 'component bundle manifest mismatch'):
                recipe.component_manifest(root)
            path.unlink()
            with self.assertRaisesRegex(ValueError, 'missing regular component'):
                recipe.component_manifest(root)

    def test_image_checks_fixed_soft_float_components(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            for name in ['ui/mq_ui', 'ui/diskos-artdec', 'updater/disc-update']:
                with self.subTest(component=name):
                    path = root / 'build' / name
                    path.with_name('FLOAT').write_text('hard')
                    path.write_bytes(hard_elf())
                    with self.assertRaisesRegex(ValueError, 'fp_abi'):
                        recipe.component_manifest(root)
                    path.write_bytes(component_elf(path.name))
                    recipe.component_manifest(root)

    def test_component_float_labels_override_packaging_environment(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            helper = root / 'build/helper/disc-audio'
            soft = hard_elf()
            soft[121], soft[123] = 0, 3
            helper.write_bytes(soft)
            helper.with_name('FLOAT').write_text('soft\n')
            (root / 'build/native/FLOAT').write_text('hard\n')
            for environment in ('hard', 'soft', 'invalid'):
                with patch.dict(os.environ, {'DISC_FLOAT': environment}):
                    manifest = recipe.component_manifest(root)
                self.assertEqual(manifest['components']['opt/diskos/bin/disc-audio']['float'], 'soft')
                self.assertEqual(manifest['components']['opt/diskos/bin/disc-resident-service']['float'], 'hard')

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
            with patch.object(recipe.imagebuild, 'edit_image', return_value=('boot', 'busybox', 'ui', 20)) as original:
                old_data = recipe.bundle.data
                with recipe.shipping_components(root) as manifest:
                    result = recipe.imagebuild.edit_image(fs, 'ui', 'public', None)
                    original.assert_called_once()
                    self.assertEqual(result[0], 'boot')
                    for destination, info in manifest['components'].items():
                        self.assertEqual(recipe.sha256(output / destination), info['sha256'])
                    self.assertEqual(json.loads((output / 'opt/disc-spotify-resident/manifest.json').read_text()), manifest)
                    self.assertEqual((output / 'etc/disc-spotify-update/keys/release.pem').read_bytes(), self.public.read_bytes())
                    self.assertFalse((output / 'etc/disc-spotify-update/keys/development.pem').exists())
                    self.assertEqual((output / 'etc/disc-spotify-update/base-epoch').read_text(), '1\n')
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
            soft = hard_elf()
            soft[121], soft[123] = 0, 3
            (root / 'build/helper/disc-audio').write_bytes(soft)
            (root / 'build/helper/FLOAT').write_text('soft\n')
            for directory in ['firmware/image', 'installer', 'docs']:
                (root / directory).mkdir(parents=True, exist_ok=True)
            (root / 'firmware/image/mips_elf.py').write_bytes((ROOT / 'firmware/image/mips_elf.py').read_bytes())
            (root / 'firmware/update/updater.c').write_text('updater source\n')
            for name in ['LICENSE', 'THIRD_PARTY.md']:
                (root / name).write_text('notice\n')
            source = Path(temporary) / 'source.tar.gz'
            source.write_bytes(b'source archive placeholder')
            stage = Path(temporary) / 'release'
            stage.mkdir()
            manifest = recipe.component_manifest(root)
            (root / 'docs/DEVICE-LOG.md').write_text('private device history')
            (root / 'docs/PRIVACY.md').write_text('Offline guide')
            tracked = [p.relative_to(root) for p in root.rglob('*') if p.is_file()]
            with patch.object(package, 'ROOT', root), patch.object(package, 'source_files', return_value=tracked):
                package.stage_components(stage, manifest, source, 'fixture-commit')
                (root / 'docs/PRIVACY.md').write_text('  ')
                with self.assertRaisesRegex(ValueError, 'privacy and support guide'):
                    package.stage_components(Path(temporary) / 'empty-guide', manifest, source, 'fixture-commit')
                (root / 'docs/PRIVACY.md').write_text('Offline guide')
            self.assertTrue((stage / 'build/updater/disc-update').is_file())
            self.assertEqual((stage / 'firmware/image/mips_elf.py').read_bytes(),
                             (ROOT / 'firmware/image/mips_elf.py').read_bytes())
            self.assertEqual((stage / 'build/native/FLOAT').read_text(), 'hard\n')
            self.assertEqual((stage / 'build/helper/FLOAT').read_text(), 'soft\n')
            self.assertEqual((stage / 'firmware/update/updater.c').read_text(), 'updater source\n')
            self.assertEqual((stage / 'firmware/update/keys/release.pem').read_bytes(), self.public.read_bytes())
            self.assertFalse((stage / 'firmware/update/keys/development.pem').exists())
            self.assertFalse((stage / 'docs/DEVICE-LOG.md').exists())
            self.assertEqual((stage / 'firmware/update/base-epoch').read_text(), '1\n')
            with patch.object(package, 'ROOT', root), patch.object(package, 'source_files', return_value=[
                    path for path in tracked if path.name != 'diskos-bootprobe']):
                with self.assertRaisesRegex(ValueError, 'diskOS.*diskos-bootprobe'):
                    package.stage_components(stage.parent / 'incomplete', manifest, source, 'fixture-commit')
            with patch.dict(os.environ):
                os.environ.pop('DISC_UPDATE_PUBLIC_KEY', None)
                os.environ.pop('DISC_BASE_EPOCH', None)
                self.assertEqual(recipe.component_manifest(stage), manifest)
            # An overlapping rebuild after manifest creation must not make it
            # into an archive that claims to carry the validated bytes.
            (root / 'firmware/VERSION').write_text('different')
            mismatch = stage.parent / 'wrong-version'
            mismatch.mkdir()
            with patch.object(package, 'ROOT', root), patch.object(package, 'source_files', return_value=tracked):
                with self.assertRaisesRegex(ValueError, 'version changed'):
                    package.stage_components(mismatch, manifest, source, 'fixture-commit')
            (root / 'firmware/VERSION').write_text(manifest['version'])
            (root / 'build/native/disc-resident-service').write_bytes(b'new build')
            changed = stage.parent / 'changed'
            changed.mkdir()
            with patch.object(package, 'ROOT', root), patch.object(package, 'source_files', return_value=tracked):
                with self.assertRaisesRegex(ValueError, 'component changed'):
                    package.stage_components(changed, manifest, source, 'fixture-commit')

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
        with patch.object(recipe, 'component_manifest', return_value={}), patch.object(cli, 'obtain_firmware', return_value=Path('/official.zip')), patch.object(recipe, 'build') as build, patch.object(cli, 'run_diskos', side_effect=AssertionError('USB flow')):
            with patch('sys.stdout', new_callable=io.StringIO) as out:
                self.assertEqual(cli.main(['build', '--download', '--output', str(self.public.parent / 'image.bin')]), 0)
            build.assert_called_once()
            self.assertNotIn(product.DISCLAIMER, out.getvalue())

    @patch.object(recipe.bundle.platform_probe, 'host', lambda: ('macos', 'arm64'))
    def test_install_shows_requirements_and_confirmation_without_the_disclaimer(self):
        self.assertEqual(product.PRODUCT_NAME, 'Riffnook')
        self.assertIn('Not affiliated with or endorsed by Spotify or FiiO.', product.DISCLAIMER)
        with patch.object(recipe, 'component_manifest', return_value={}), patch.object(cli, 'obtain_firmware', return_value=Path('/official.zip')), patch.object(cli, 'run_diskos', return_value=0) as run, patch('sys.stdout', new_callable=io.StringIO) as out:
            self.assertEqual(cli.main(['install', '--download']), 0)
        run.assert_called_once_with('install', Path('/official.zip'))
        self.assertNotIn(product.DISCLAIMER, out.getvalue())
        self.assertIn('Riffnook requires Spotify Premium.', out.getvalue())
        self.assertIn('confirm before', out.getvalue())
        self.assertNotIn('DISC Spotify', out.getvalue())

    def test_restore_does_not_require_our_component_bundle(self):
        from diskos_installer import __main__ as upstream
        with patch.object(upstream, 'main', return_value=0), patch.object(recipe, 'shipping_components', side_effect=AssertionError('components required')):
            self.assertEqual(cli.run_diskos('restore-stock', Path('/official.zip')), 0)

    def test_release_trust_requires_external_key_epoch_and_rejects_renamed_dev_key(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            with patch.dict(os.environ, {'DISC_UPDATE_PUBLIC_KEY': ''}):
                with self.assertRaisesRegex(ValueError, 'requires DISC_UPDATE_PUBLIC_KEY'):
                    recipe.component_manifest(root)
            with patch.dict(os.environ, {'DISC_BASE_EPOCH': '0'}):
                with self.assertRaisesRegex(ValueError, 'epoch'):
                    recipe.component_manifest(root)
            # Renaming/reformatting PEM cannot evade the DER fingerprint gate.
            self.public.write_bytes((ROOT / 'firmware/update/keys/development.pem').read_bytes().replace(b'\n', b'\r\n'))
            with self.assertRaisesRegex(ValueError, 'development update key fingerprint'):
                recipe.component_manifest(root)
            with patch.dict(os.environ, {'DISC_DEV_KEY': '1', 'DISC_BASE_EPOCH': '0'}):
                self.assertTrue(recipe.component_manifest(root)['development_update_key'])
            with patch.dict(os.environ, {'DISC_DEV_KEY': '1', 'DISC_UPDATE_PUBLIC_KEY': '', 'DISC_BASE_EPOCH': '0'}):
                manifest = recipe.component_manifest(root)
                self.assertEqual(set(manifest['update_public_keys']), {'development.pem'})
                self.assertEqual(manifest['update_base_epoch'], 0)
            with patch.dict(os.environ, {'DISC_DEV_SSH': '1'}):
                self.assertTrue(recipe.update_trust.development())

    def test_installer_refuses_dev_manifest_or_unlisted_ssh_hook(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'component-manifest.json').write_text('{}')
            hook = root / 'firmware/init/S98disc_dev_ssh'
            hook.parent.mkdir(parents=True)
            hook.write_text('hook')
            for manifest in ({'development_ssh_at_boot': True}, {}):
                with self.assertRaisesRegex(ValueError, 'dev-SSH'):
                    recipe.update_trust.check_development_ssh(root, manifest)
                with patch.dict(os.environ, {'DISC_DEV_SSH': '1'}):
                    recipe.update_trust.check_development_ssh(root, manifest)
            with patch.object(cli, 'ROOT', root), patch.object(recipe, 'component_manifest', return_value={}), patch.object(cli, 'obtain_firmware') as obtain:
                with self.assertRaisesRegex(ValueError, 'dev-SSH'):
                    cli.main(['build', '--download'])
                obtain.assert_not_called()

    def test_source_archive_uses_only_committed_bytes_and_omits_device_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / 'docs').mkdir()
            (root / 'docs/DEVICE-LOG.md').write_text('private')
            (root / 'tracked').write_text('committed')
            subprocess.run(['git', '-C', str(root), 'add', '.'], check=True)
            subprocess.run(['git', '-C', str(root), '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qm', 'fixture'], check=True)
            (root / 'tracked').write_text('dirty')
            (root / 'untracked').write_text('scratch')
            archive = root / 'source.tar.gz'
            with patch.object(package, 'ROOT', root):
                self.assertNotIn(Path('untracked'), package.source_files('HEAD'))
                package.make_source(archive, 'HEAD')
            with tarfile.open(archive) as source:
                self.assertEqual(source.extractfile('disc-spotify-source/tracked').read(), b'committed')
                self.assertFalse(any('DEVICE-LOG.md' in n or 'untracked' in n for n in source.getnames()))

    def test_stock_delta_gate_rejects_modes_owners_setuid_and_unexpected_files(self):
        stock = {'type': 'R', 'mode': '4755', 'uid': 0, 'gid': 0,
                 'links': ['bin/busybox'], 'xattrs': {}, 'sha256': 'stock', 'bytes': 20}
        manifest = {'update_public_keys': {'release.pem': 'hash'}}
        for field, value in [('mode', '0755'), ('uid', 1000), ('gid', 1000), ('sha256', 'modified')]:
            new = dict(stock, **{field: value})
            with self.assertRaisesRegex(ValueError, 'unexpected stock'):
                recipe.validate_stock_deltas([{'path': 'bin/busybox', 'stock': stock, 'image': new}], manifest)
        owner = dict(stock, type='D', mode='0755', uid=1001, gid=1001, links=['run/dbus'])
        recipe.validate_stock_deltas([{'path': 'run/dbus', 'stock': owner, 'image': dict(owner, uid=0, gid=0)}], manifest)
        with self.assertRaises(ValueError):
            recipe.validate_stock_deltas([{'path': 'run/dbus', 'stock': owner, 'image': dict(owner, uid=0, gid=0, mode='0777')}], manifest)
        with self.assertRaises(ValueError):
            recipe.validate_stock_deltas([{'path': 'etc/unexpected', 'stock': None, 'image': stock}], manifest)

    def test_install_build_runs_audit_and_removes_rejected_image(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.make_components(root)
            output = root / 'image.bin'
            output.write_bytes(b'rejected')
            original = recipe.imagebuild.build_image
            with patch.object(recipe, 'stock_repack_modes', return_value=nullcontext()) as modes, patch.object(recipe.imagebuild, 'build_image') as build, patch.object(recipe, 'audit', side_effect=ValueError('stock metadata')) as audit:
                with recipe.shipping_components(root):
                    with self.assertRaisesRegex(ValueError, 'stock metadata'):
                        recipe.imagebuild.build_image('stock', 'ui', 'public', output, root)
                audit.assert_called_once()
                build.assert_called_once()
                modes.assert_called_once_with('stock', root, recipe.component_manifest(root))
            self.assertFalse(output.exists())
            self.assertIs(recipe.imagebuild.build_image, original)

    def test_macos_repack_uses_stock_modes_and_restores_runner_on_failure(self):
        rows = {name: {'mode': mode} for name, mode in (
            ('/', '0755'), ('bin/busybox', '4755'), ('bin/rm', '0777'),
            ('group write', '0775'), ('data', '0664'), ('link', '0777'))}
        with tempfile.TemporaryDirectory() as temporary:
            work = Path(temporary)
            pack = ['/mksquashfs', '/rf', str(work / 'out.squashfs'), '-all-root']

            def run(command, **kwargs):
                if command[2] == pack[2]:
                    pf = Path(command[command.index('-pf') + 1])
                    self.assertEqual(pf.read_bytes(), b'bin/busybox m 4755 0 0\n'
                                     b'data m 0664 0 0\ngroup\\ write m 0775 0 0\n'
                                     b'link m 0777 0 0\n')
                    self.assertEqual(command[-2:], ['-root-mode', '0755'])
                    self.assertIn('-all-root', command)
                    raise RuntimeError('pack failed')
                self.assertEqual(command, ['/mksquashfs', '/probe', '/probe.sq'])

            with patch.object(recipe.sys, 'platform', 'darwin'), patch.object(recipe, 'inventory', return_value=rows), patch.object(recipe.bundle, 'native', return_value='/mksquashfs'), patch.object(recipe.imagebuild, '_run', side_effect=run) as original:
                with self.assertRaisesRegex(RuntimeError, 'pack failed'):
                    with recipe.stock_repack_modes('stock', work, {'update_public_keys': {}}):
                        recipe.imagebuild._run(['/mksquashfs', '/probe', '/probe.sq'])
                        recipe.imagebuild._run(pack)
                self.assertIs(recipe.imagebuild._run, original)
            self.assertFalse(list(work.glob('*.pf')))

    @unittest.skipUnless(sys.platform in ('darwin', 'linux'), 'POSIX squashfs regression')
    def test_native_repack_preserves_stock_setuid_group_write_and_symlinks(self):
        mksq = recipe.bundle.native('mksquashfs', required=False)
        unsq = recipe.bundle.native('unsquashfs', required=False)
        if not mksq or not unsq:
            self.skipTest('squashfs tools not installed')
        with tempfile.TemporaryDirectory() as temporary:
            work = Path(temporary)
            source = work / 'source'
            (source / 'bin').mkdir(parents=True)
            for name in ('bin/busybox', 'group write', 'data'):
                (source / name).write_bytes(b'unchanged content')
            (source / 'link').symlink_to('data')
            (source / 'bin/rm').symlink_to('busybox')
            pseudo = work / 'stock.pf'
            pseudo.write_text('bin/busybox m 4755 0 0\ngroup\\ write m 0775 0 0\n'
                              'data m 0664 0 0\nlink m 0777 0 0\nbin/rm m 0777 0 0\n')
            stock = work / 'stock.squashfs'

            def run(command):
                result = recipe.imagebuild._run(command, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)

            run([mksq, str(source), str(stock), '-pf', str(pseudo), '-comp', 'lzo',
                 '-noappend', '-all-root', '-no-xattrs', '-root-mode', '755'])
            tree = work / 'rf'
            run([unsq, '-d', str(tree), str(stock)])
            # Model the ordinary-user extraction losses even if tests run as root.
            for name, mode in (('bin/busybox', 0o755), ('group write', 0o755), ('data', 0o644)):
                (tree / name).chmod(mode)
            if sys.platform == 'darwin':
                os.lchmod(tree / 'link', 0o755)
            (tree / 'bin/rm').unlink()
            (tree / 'bin/rm').write_bytes(b'our guard')
            (tree / 'bin/rm').chmod(0o755)
            # New image directories inherit the user's umask during tree editing.
            added = tree / 'etc/disc-spotify-update/keys'
            added.mkdir(parents=True)
            added.chmod(0o700)
            manifest = tree / 'etc/diskos_manifest'
            manifest.write_bytes(b'manifest')
            manifest.chmod(0o600)
            output = work / 'out.squashfs'
            with recipe.stock_repack_modes(stock, work, {'update_public_keys': {'release.pem': 'hash'}}):
                run([mksq, str(tree), str(output), '-comp', 'lzo', '-all-root', '-noappend', '-no-xattrs'])
            before, after = recipe.inventory(stock, work), recipe.inventory(output, work)
            for name in before.keys() - {'bin/rm'}:
                self.assertEqual(before[name], after[name], name)
            self.assertEqual(after['etc/disc-spotify-update/keys']['mode'], '0755')
            self.assertEqual(after['etc/diskos_manifest']['mode'], '0644')
            self.assertEqual(manifest.stat().st_mode & 0o777, 0o600)
            self.assertEqual(added.stat().st_mode & 0o777, 0o700)
            self.assertEqual(after['bin/rm']['type'], 'R')
            self.assertEqual(after['bin/rm']['mode'], '0755')

    def test_public_trust_validation_needs_no_host_openssl(self):
        with patch.object(subprocess, 'check_output', side_effect=FileNotFoundError('openssl')):
            self.assertNotEqual(recipe.update_trust.validate_public(self.public), recipe.update_trust.DEVELOPMENT_FINGERPRINT)
        self.public.write_text('-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n')
        with self.assertRaisesRegex(ValueError, 'canonical P-256'):
            recipe.update_trust.validate_public(self.public)

    def test_release_and_devssh_archives_are_separate_and_private_log_is_absent(self):
        for dev in (False, True):
            with self.subTest(dev=dev), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.make_components(root)
                for directory in ['firmware/image', 'installer', 'docs']:
                    (root / directory).mkdir(parents=True, exist_ok=True)
                (root / 'ui/licenses').mkdir(parents=True)
                (root / 'helper').mkdir()
                for name in ['ui/COPYING', 'ui/licenses/example.txt', 'helper/COPYING', 'LICENSE', 'THIRD_PARTY.md', 'docs/DEVICE-LOG.md']:
                    (root / name).write_text('notice')
                shutil.copy2(ROOT / 'installer/install.sh', root / 'installer/install.sh')
                (root / 'docs/PRIVACY.md').write_text('Offline guide')
                hook = root / 'firmware/init/S98disc_dev_ssh'
                hook.write_text('dev hook')
                (root / '.gitignore').write_text('/build/\n/dist/\n')
                subprocess.run(['git', 'init', '-q', str(root)], check=True)
                subprocess.run(['git', '-C', str(root), 'add', '.'], check=True)
                subprocess.run(['git', '-C', str(root), '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qm', 'fixture'], check=True)
                (root / 'docs/untracked.txt').write_text('scratch')
                components = dict(recipe.COMPONENTS)
                if dev:
                    components['etc/init.d/S98disc_dev_ssh'] = 'firmware/init/S98disc_dev_ssh'
                def notices(source, reports, destination):
                    destination.mkdir()
                    (destination / 'SHA256SUMS').write_text('synthetic marker')

                def tools(archive, target):
                    vendor = target / 'vendor/linux-x86_64'
                    vendor.mkdir(parents=True)
                    for name in ['usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin']:
                        (vendor / name).write_bytes(b'tool')
                with patch.dict(os.environ, {'DISC_DEV_SSH': '1' if dev else '0'}), patch.object(recipe, 'DEV_SSH', dev), patch.object(recipe, 'COMPONENTS', components), patch.object(package, 'ROOT', root), patch.object(package, 'download_tools', return_value=Path('unused')), patch.object(package, 'unpack_tools', side_effect=tools), patch.object(sys, 'argv', ['package_release', '--platform', 'linux-x86_64']):
                    (root / 'build/dependency-notices').mkdir()
                    with patch.object(package, 'stage_notices', side_effect=notices):
                        with self.assertRaisesRegex(ValueError, 'build-ui.sh'):
                            package.main()
                        package.download_tools.assert_not_called()
                        self.assertFalse((root / 'dist').exists())
                        records = package.build_receipt
                        for component in records.OUTPUTS:
                            out = root / 'build' / component
                            revision = records.begin(root, out, component)
                            records.finish(root, out, component, revision)
                        # A valid replacement ELF passes component_manifest and
                        # gets a new transport hash, but the build didn't make it.
                        decoder = root / 'build/ui/diskos-artdec'
                        original = decoder.read_bytes()
                        decoder.write_bytes(original + b'changed')
                        with self.assertRaisesRegex(ValueError, 'build-ui.sh'):
                            package.main()
                        decoder.write_bytes(original)
                        package.download_tools.assert_not_called()
                        package.main()
                archives = list((root / 'dist').glob('*.zip'))
                self.assertEqual(len(archives), 1)
                self.assertEqual(archives[0].name.endswith('-devssh.zip'), dev)
                with zipfile.ZipFile(archives[0]) as archive:
                    names = archive.namelist()
                    self.assertEqual(archive.read('disc-spotify/install.sh'), (ROOT / 'installer/install.sh').read_bytes())
                    self.assertEqual(archive.read('disc-spotify/SOURCE_COMMIT').decode().strip(), revision)
                    self.assertFalse(any(n.startswith('disc-spotify/build/') and n.endswith('.json') for n in names))
                    for license_path in ('ui/COPYING', 'ui/licenses/example.txt', 'helper/COPYING', 'cargo/SHA256SUMS'):
                        self.assertIn('disc-spotify/notices/' + license_path, names)
                    self.assertEqual('disc-spotify/firmware/init/S98disc_dev_ssh' in names, dev)
                    self.assertFalse(any('DEVICE-LOG' in n or 'untracked.txt' in n for n in names))
                    manifest = json.loads(archive.read('disc-spotify/component-manifest.json'))
                    readme = archive.read('disc-spotify/README.txt').decode()
                    self.assertIn(product.DISCLAIMER, readme)
                    self.assertIn('Privacy and support.txt', readme)
                    self.assertEqual(archive.read('disc-spotify/Privacy and support.txt'),
                                     archive.read('disc-spotify/docs/PRIVACY.md'))
                    self.assertEqual(manifest.get('development_ssh_at_boot', False), dev)
                    source_name = next(n for n in names if n.endswith('-source.tar.gz'))
                    import io
                    with tarfile.open(fileobj=io.BytesIO(archive.read(source_name))) as source:
                        self.assertFalse(any('DEVICE-LOG' in n for n in source.getnames()))
                        self.assertEqual(any('S98disc_dev_ssh' in n for n in source.getnames()), dev)
                    extracted = root / 'extracted'
                    archive.extractall(extracted)
                # Exercise the actual extracted installer adaptation and its
                # image edits, with USB/upstream build isolated. The shipped
                # public production key must work without the packaging input.
                released = extracted / 'disc-spotify'
                with patch.object(cli, 'ROOT', released), patch.object(
                        recipe.bundle.platform_probe, 'host_tag', return_value='linux-x86_64'):
                    cli.check_portable_tools()
                from diskos_installer.buildfs import TreeFS
                output = root / 'installed-rootfs'
                output.mkdir()
                with patch.dict(os.environ, {'DISC_DEV_SSH': '1' if dev else '0'}), patch.object(recipe, 'DEV_SSH', dev), patch.object(recipe, 'COMPONENTS', components), patch.object(cli, 'ROOT', released), patch.object(recipe.imagebuild, 'edit_image', return_value=('boot', 'busybox', 'ui', 20)):
                    os.environ.pop('DISC_UPDATE_PUBLIC_KEY', None)
                    os.environ.pop('DISC_BASE_EPOCH', None)
                    from diskos_installer import __main__ as upstream
                    def install(argv):
                        self.assertEqual(argv, ['install', '--firmware', '/official.zip', '--no-ota'])
                        recipe.imagebuild.edit_image(TreeFS(output), 'ui', 'public', None)
                        return 0
                    with patch.object(upstream, 'main', side_effect=install):
                        self.assertEqual(cli.run_diskos('install', Path('/official.zip')), 0)
                    self.assertEqual((output / 'etc/disc-spotify-update/keys/release.pem').read_bytes(), self.public.read_bytes())
                    self.assertFalse((output / 'etc/disc-spotify-update/keys/development.pem').exists())

    @unittest.skipUnless(ROOT.is_relative_to(Path.home()), 'build-image.sh only accepts a checkout under $HOME')
    def test_docker_recipe_preserves_epoch_default_and_checks_host_key_path(self):
        # Copy the invocation into an isolated fake project; no Docker/build runs. build-image.sh refuses inputs outside
        # $HOME (Colima's mount), so the project lives in this checkout's ignored build/ directory.
        (ROOT / 'build').mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT / 'build') as temporary:
            root = Path(temporary)
            (root / 'scripts').mkdir()
            script = root / 'scripts/build-image.sh'
            for name in ('build-image.sh', 'docker-common.sh'):
                (root / 'scripts' / name).write_bytes((ROOT / 'scripts' / name).read_bytes())
            (root / 'scripts/build-updater.sh').write_text('#!/bin/sh\nexit 0\n')
            (root / 'scripts/build-updater.sh').chmod(0o700)
            binpath = root / 'bin'
            binpath.mkdir()
            docker = binpath / 'docker'
            log = root / 'docker.log'
            docker.write_text('#!/bin/sh\nprintf "%s\\n" "$@" >> "' + str(log) + '"\n')
            docker.chmod(0o700)
            firmware = root / 'official.zip'
            firmware.write_bytes(b'fixture')
            env = dict(os.environ, PATH=str(binpath) + os.pathsep + os.environ['PATH'])
            public = root.parent / (root.name + '-release.pem')
            public.write_bytes(self.public.read_bytes())
            self.addCleanup(public.unlink, missing_ok=True)
            env['DISC_UPDATE_PUBLIC_KEY'] = str(public)
            env.pop('DISC_BASE_EPOCH', None)
            subprocess.run(['/bin/bash', str(script), str(firmware)], env=env, check=True, capture_output=True)
            self.assertNotIn('DISC_BASE_EPOCH=', log.read_text())
            env['DISC_BASE_EPOCH'] = '8'
            subprocess.run(['/bin/bash', str(script), str(firmware)], env=env, check=True, capture_output=True)
            self.assertIn('DISC_BASE_EPOCH=8', log.read_text())
            log.unlink()
            key = root / 'inside.pem'
            key.write_bytes(self.public.read_bytes())
            env['DISC_UPDATE_PUBLIC_KEY'] = str(key)
            result = subprocess.run(['/bin/bash', str(script), str(firmware)], env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b'outside the repository', result.stderr)
            self.assertFalse(log.exists())
            # /tmp is outside $HOME even though Colima accepts other project
            # inputs. Reject this key before invoking Docker or the SDK build.
            with tempfile.TemporaryDirectory(dir='/tmp') as outside:
                key = Path(outside) / 'public.pem'
                key.write_bytes(self.public.read_bytes())
                env['DISC_UPDATE_PUBLIC_KEY'] = str(key)
                result = subprocess.run(['/bin/bash', str(script), str(firmware)], env=env, capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b'public key input must be under $HOME', result.stderr)
                self.assertFalse(log.exists())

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


class BundledTrust(unittest.TestCase):
    """A double-clicked app has no DISC_DEV_SSH: its manifest alone decides whether the bundled dev key is trusted."""
    def bundle(self, directory, manifest):
        root = Path(directory)
        (root / 'firmware/update/keys').mkdir(parents=True)
        (root / 'firmware/update/keys/development.pem').write_bytes(
            (ROOT / 'firmware/update/keys/development.pem').read_bytes())
        (root / 'component-manifest.json').write_text(json.dumps(manifest))
        return root

    def test_dev_bundle_trusts_its_dev_key_without_env(self):
        env = {k: v for k, v in os.environ.items() if k not in ('DISC_DEV_SSH', 'DISC_DEV_KEY', 'DISC_UPDATE_PUBLIC_KEY')}
        with tempfile.TemporaryDirectory() as d, patch.dict(os.environ, env, clear=True):
            for flag in ('development_ssh_at_boot', 'development_update_key'):
                with self.subTest(flag=flag):
                    root = self.bundle(Path(d) / flag, {flag: True})
                    self.assertEqual(set(recipe.update_trust.public_keys(root)), {'development.pem'})

    def test_release_bundle_still_refuses_the_dev_key(self):
        env = {k: v for k, v in os.environ.items() if k not in ('DISC_DEV_SSH', 'DISC_DEV_KEY', 'DISC_UPDATE_PUBLIC_KEY')}
        with tempfile.TemporaryDirectory() as d, patch.dict(os.environ, env, clear=True):
            root = self.bundle(d, {})
            with self.assertRaisesRegex(ValueError, 'development update key'):
                recipe.update_trust.public_keys(root)


if __name__ == '__main__':
    unittest.main()
