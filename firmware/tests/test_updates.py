"""Exercise the actual updater/parser/state machine; no mounts, USB or device access.

Set DISC_TEST_OPENSSL / DISC_TEST_SHA256SUM to QEMU wrappers around the stock
binaries to repeat the same tests with the firmware's actual crypto/applets.
"""
import hashlib
import importlib.util
import os
from pathlib import Path
import shutil
import shlex
import struct
import subprocess
import tempfile
import unittest
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'firmware/tests'))
from mips_fixture import hard_elf
spec = importlib.util.spec_from_file_location('package_update', ROOT / 'firmware/update/package.py')
packager = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packager)


class Updates(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix='disc-update-tests-')
        cls.folder = Path(cls.temp.name)
        cls.key = cls.folder / 'key'
        cls.public = cls.folder / 'public.pem'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256',
                        '-out', str(cls.key)], check=True)
        cls.key.chmod(0o600)
        subprocess.run(['openssl', 'pkey', '-in', str(cls.key), '-pubout', '-out', str(cls.public)], check=True)
        cls.build = cls.folder / 'build'
        for index, relative in enumerate(packager.COMPONENTS.values()):
            path = cls.build / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            elf = hard_elf(4096 + index)
            path.write_bytes(elf)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def setUp(self):
        self.testdir = tempfile.TemporaryDirectory(dir=self.folder)
        self.root = Path(self.testdir.name)
        for relative in ['usr/data', 'tmp', 'proc', 'etc/disc-spotify-update/keys', 'mnt/external_sd']:
            (self.root / relative).mkdir(parents=True, exist_ok=True)
        shutil.copy2(self.public, self.root / 'etc/disc-spotify-update/keys/test.pem')
        (self.root / 'etc/disc-spotify-update/base-epoch').write_text('0\n')
        self.data = self.root / 'usr/data/disc-spotify'
        self.exe = self.root / 'updater'
        self.compile()
        self.source = self.root / 'mnt/external_sd/disc-spotify-update.dspu'

    def tearDown(self):
        self.testdir.cleanup()

    def compile(self, space=None, stage_fault=False, state_fault=None):
        flags = [os.environ.get('DISC_TEST_CC', 'cc'), '-std=c11', '-O1', '-g', '-Wall', '-Wextra', '-Werror',
                 '-DDISC_ROOT="' + str(self.root) + '"',
                 '-DOPENSSL="' + os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl')) + '"',
                 '-DSHA256SUM="' + os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum')) + '"']
        if space is not None:
            flags.append('-DDISC_TEST_SPACE=' + str(space))
        if stage_fault:
            flags.append("-DDISC_TEST_STAGE_IO=1")
        if state_fault:
            flags.append("-DDISC_TEST_STATE_" + state_fault + "=1")
        target = self.exe
        qemu = os.environ.get('DISC_TEST_QEMU')
        if qemu:
            target = self.exe.with_suffix('.mips')
            flags += ['-static', '-mips32r2', '-msoft-float', '-mnan=2008']
        subprocess.run(flags + [str(ROOT / 'firmware/update/updater.c'), '-o', str(target)], check=True)
        if qemu:
            self.exe.write_text('#!/bin/sh\nexec ' + shlex.quote(qemu) + ' ' + shlex.quote(str(target)) + ' "$@"\n')
            self.exe.chmod(0o700)

    def bundle(self, version='1.1', epoch=1):
        self.source.unlink(missing_ok=True)
        packager.package(self.build, self.source, self.key, self.public, version, epoch)
        return self.source

    def test_signing_cli_has_no_implicit_private_key_and_release_rejects_dev_public(self):
        result = subprocess.run([sys.executable, str(ROOT / 'firmware/update/package.py'),
                                 '--version', '1.1', '--epoch', '1'], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('--key', result.stderr)
        self.assertIn('--public-key', result.stderr)
        with self.assertRaisesRegex(ValueError, 'development update key fingerprint'):
            packager.package(self.build, self.source, self.key,
                             ROOT / 'firmware/update/keys/development.pem', '1.1', 1)

    def test_packaging_rejects_wrong_float_abi(self):
        path = self.build / 'helper/disc-audio'
        original = path.read_bytes()
        try:
            elf = bytearray(original)
            elf[123] = 3
            path.write_bytes(elf)
            with self.assertRaisesRegex(ValueError, 'fp_abi'):
                self.bundle()
        finally:
            path.write_bytes(original)

    def run_update(self, command='boot', success=True):
        result = subprocess.run([str(self.exe), command], capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result.stdout

    def state(self):
        return dict(line.split('=', 1) for line in (self.data / 'active').read_text().splitlines())

    def fake_healthy(self):
        version = self.state()['version']
        # S97 can retain the existing equal-hash UI inode on its fast path.
        installed_ui = self.root / 'usr/data/mq_ui'
        shutil.copyfile(self.data / 'app' / version / 'mq_ui', installed_ui)
        for index, name in enumerate(list(packager.COMPONENTS)[:3]):
            folder = self.root / 'proc' / str(100 + index)
            folder.mkdir(exist_ok=True)
            (folder / 'exe').unlink(missing_ok=True)
            (folder / 'exe').symlink_to(installed_ui if index == 0 else self.data / 'app' / version / name)
        self.run_update('healthy')

    def test_accept_boot_pin_hashes_and_health(self):
        self.bundle()
        pin = self.run_update().split()
        self.assertEqual(pin, [str(self.data / 'app/1.1'), hashlib.sha256((self.build / 'ui/mq_ui').read_bytes()).hexdigest(), '4096'])
        self.assertEqual(self.state()['attempts'], '1')
        self.assertEqual(os.readlink(self.root / 'tmp/disc-spotify-app'), str(self.data / 'app/1.1'))
        self.run_update('healthy', success=False)
        self.fake_healthy()
        self.assertEqual(self.state()['healthy'], '1')
        for _ in range(3):
            self.assertTrue(self.run_update())
            self.fake_healthy()
        self.assertEqual(self.state()['attempts'], '0')
        self.assertEqual((self.data / 'update.log').read_text().count('INSTALLED_TRIAL'), 1)

    def test_base_image_floor_rejects_older_apps(self):
        (self.root / 'etc/disc-spotify-update/base-epoch').write_text('2\n')
        self.bundle()
        self.assertEqual(self.run_update(), '')
        self.bundle('1.3', 3)
        self.assertTrue(self.run_update())
        self.fake_healthy()
        # A later base image revokes older app sets while retaining its floor.
        (self.root / 'etc/disc-spotify-update/base-epoch').write_text('4\n')
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['highest'], '4')

    def test_s97_pin_and_s99_use_same_boot_selection(self):
        self.bundle()
        source = (ROOT / 'firmware/init/S97diskos_install').read_text()
        block = source[source.index('# Combined Spotify updates'):source.index('rm -f /usr/data/.mq_ui.tmp')]
        block = block.replace('/tmp/', str(self.root / 'tmp') + '/')
        block = block.replace('/opt/diskos/bin/disc-update', str(self.exe))
        script = 'BUILD=flashed; log() { :; };\n' + block + '\nprintf "%s %s %s %s" "$OTA_SRC" "$MSHA" "$MSIZE" "$BUILD"\n'
        result = subprocess.run(['/bin/sh', '-c', script], capture_output=True, text=True, check=True)
        pin = result.stdout.split()
        self.assertEqual(pin, [str(self.data / 'app/1.1/mq_ui'),
                              hashlib.sha256((self.build / 'ui/mq_ui').read_bytes()).hexdigest(), '4096', 'flashed'])
        source = (ROOT / 'firmware/init/S99disc_spotify').read_text()
        block = source[source.index('APP_SELECTION='):source.index('say() {')]
        block = block.replace('/tmp/', str(self.root / 'tmp') + '/')
        script = 'BB=true; DATA="' + str(self.data) + '";\n'
        # Run the actual variable-selection block. BB cat is the only applet;
        # use a dispatch wrapper to stay independent of host BusyBox installs.
        wrapper = self.root / 'bb'
        wrapper.write_text('#!/bin/sh\nexec "$@"\n')
        wrapper.chmod(0o700)
        script = 'BB="' + str(wrapper) + '"; DATA="' + str(self.data) + '";\n' + block
        script += '\nprintf "%s %s" "$DAEMON" "$HELPER"\n'
        result = subprocess.run(['/bin/sh', '-c', script], capture_output=True, text=True, check=True)
        self.assertEqual(result.stdout.split(), [str(self.data / 'app/1.1/disc-resident-service'),
                                                str(self.data / 'app/1.1/disc-audio')])

    def test_bad_signature_hash_and_truncation(self):
        for mutation in ('signature', 'hash', 'truncation', 'trailing'):
            with self.subTest(mutation=mutation):
                data = bytearray(self.bundle().read_bytes())
                ml, _ = struct.unpack('>II', data[8:16])
                if mutation == 'signature':
                    data[16 + ml + 8] ^= 1
                elif mutation == 'hash':
                    data[-1] ^= 1
                elif mutation == 'truncation':
                    data = data[:-100]
                else:
                    data += b'unexpected'
                self.source.write_bytes(data)
                self.assertEqual(self.run_update(), '')
                self.assertFalse((self.root / 'tmp/.disc_spotify_selection').exists())
                self.assertFalse((self.data / 'app/1.1').exists())

    def test_insufficient_space_keeps_scaled_reserve(self):
        self.compile(space=2 * 1024 * 1024)
        self.bundle()
        self.assertEqual(self.run_update(), '')
        self.assertIn('SPACE_REJECTED', (self.data / 'update.log').read_text())

    def test_two_failed_starts_roll_back_and_high_water_survives(self):
        self.bundle()
        self.run_update()
        self.run_update()
        self.assertEqual(self.state()['attempts'], '2')
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')
        self.assertEqual(self.state()['highest'], '1')
        self.assertEqual(self.run_update(), '')
        self.assertIn('ROLLED_BACK', (self.data / 'update.log').read_text())
        self.bundle('1.2', 2)
        self.assertTrue(self.run_update())

    def test_confirmed_version_survives_short_boots_without_health_reconfirmation(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        for _ in range(4):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
            self.assertEqual(self.state()['healthy'], '1')
            self.assertEqual(self.state()['attempts'], '0')
            self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        self.assertEqual(self.state()['highest'], '2')

    def test_unconfirmed_trial_rolls_back_to_confirmed_previous(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.run_update()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(self.state()['highest'], '2')
        self.assertFalse((self.data / 'app/1.2').exists())

    def test_19_mb_updates_fit_50_mb_then_31_mb_free(self):
        # Independent payload files rather than a second full bundle copy on userdata.
        build = self.root / 'large-build'
        for relative in packager.COMPONENTS.values():
            path = build / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(hard_elf(4_750_000))
        self.compile(space=50_000_000)
        packager.package(build, self.source, self.key, self.public, 'large1', 1)
        self.assertTrue(self.run_update())
        self.fake_healthy()
        self.compile(space=31_000_000)
        self.source.unlink()
        packager.package(build, self.source, self.key, self.public, 'large2', 2)
        self.assertTrue(self.run_update())
        self.assertEqual(self.state()['previous'], 'large1')
        self.assertTrue((self.data / 'app/large1').exists())

    def test_staging_io_failure_keeps_current_and_is_not_retried(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.compile(stage_fault=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(self.state()['highest'], '1')
        self.assertFalse((self.data / 'app/.install').exists())
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual((self.data / 'update.log').read_text().count('STAGING_IO_FAILED'), 1)
        self.bundle('1.2', 2)  # Sender replaces the file to explicitly retry.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))

    def test_state_publication_io_failure_keeps_confirmed_selection(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        for fault in ('IO', 'SYNC'):
            with self.subTest(fault=fault):
                self.bundle('1.2', 2)
                self.compile(state_fault=fault)
                self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
                self.assertEqual(self.state()['version'], '1.1')
                self.assertEqual(self.state()['healthy'], '1')
                self.assertEqual(self.state()['highest'], '1')
                self.compile()
                self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.bundle('1.2', 2)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))

    def test_indeterminate_publication_and_failed_restore_keep_old_boot_pin(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.compile(state_fault='RESTORE')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        # Candidate rename is visible; its directory fsync and the attempted
        # restoration failed. Both complete sets survive this boot's GC.
        self.assertEqual(self.state()['version'], '1.2')
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        self.assertEqual((self.root / 'tmp/.disc_spotify_selection').read_text(), '1.1\n')
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertEqual(self.state()['attempts'], '1')

    def test_pending_cleanup_recovers_interruption_after_state_commit(self):
        self.run_update()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        shutil.copy2(self.bundle(), pending)
        self.source.unlink()
        saved = pending.read_bytes()
        self.assertTrue(self.run_update())
        self.assertFalse(pending.exists())
        # Reconstruct loss after pointer commit but before unlink, with the
        # attempted identity matching: ordinary install must skip this file.
        pending.write_bytes(saved)
        st = pending.stat()
        identity = f'{st.st_dev} {st.st_ino} {st.st_size} {st.st_mtime_ns // 10**9} {st.st_mtime_ns % 10**9} {st.st_ctime_ns // 10**9} {st.st_ctime_ns % 10**9}\n'
        (self.data / 'attempted-pending').write_text(identity)
        self.assertTrue(self.run_update())
        self.assertFalse(pending.exists())
        self.fake_healthy()
        shutil.copy2(self.bundle('1.2', 2), pending)
        self.source.unlink()
        self.compile(stage_fault=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertTrue(pending.exists())  # A rejected new download is retained.

    def test_short_metadata_read_keeps_confirmed_selection_and_is_not_retried(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.source.write_bytes(b'DSPU0001' + struct.pack('>II', 2047, 128))
        for _ in range(3):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual((self.data / 'update.log').read_text().count('STAGING_IO_FAILED'), 1)

    def test_previous_good_version_and_corruption_fallback(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        (self.data / 'app/1.2/disc-audio').write_bytes(b'corrupt')
        pin = self.run_update()
        self.assertTrue(pin.startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['highest'], '2')
        (self.data / 'app/1.1/mq_ui').unlink()
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')

    def test_partial_install_and_power_loss_before_pointer(self):
        self.run_update()
        stage = self.data / 'app/.install'
        stage.mkdir()
        (stage / 'mq_ui').write_bytes(b'partial')
        self.bundle()
        self.assertTrue(self.run_update())
        self.assertFalse(stage.exists())
        # Model rename(app/.install, app/version) having persisted but the
        # active record rename not having happened. Sender replaces the file
        # to retry the interrupted attempt; until then baseline stays bootable.
        (self.data / 'active').unlink()
        self.assertEqual(self.run_update(), '')
        self.bundle()
        self.assertTrue(self.run_update())
        self.assertEqual(self.state()['version'], '1.1')

    def test_pending_hook_and_readonly_public_key_rotation(self):
        self.run_update()
        shutil.copy2(self.bundle(), self.data / 'updates/pending/disc-spotify-update.dspu')
        self.source.unlink()
        self.assertTrue(self.run_update())
        self.assertFalse((self.data / 'updates/pending/disc-spotify-update.dspu').exists())
        # Reject an otherwise authentic bundle if the baked trust root changes.
        (self.root / 'etc/disc-spotify-update/keys/test.pem').unlink()
        self.assertEqual(self.run_update(), '')

    def test_symlinks_fifo_and_corrupt_state_fail_closed(self):
        self.run_update()
        target = self.data / 'update.log'
        target.unlink()
        victim = self.root / 'victim'
        victim.write_text('untouched')
        target.symlink_to(victim)
        self.run_update(success=False)
        self.assertEqual(victim.read_text(), 'untouched')
        target.unlink()
        os.mkfifo(self.source)
        self.assertEqual(self.run_update(), '')
        (self.data / 'active').write_text('version=../../escape\n')
        self.run_update(success=False)

    def test_signed_bad_schema_compat_downgrade_and_base(self):
        original = self.bundle().read_bytes()
        ml, sl = struct.unpack('>II', original[8:16])
        manifest = original[16:16+ml]
        payload = original[16+ml+sl:]
        variants = [manifest.replace(b'disc-spotify-v2-', b'disc-spotify-v1-'), manifest + b'epoch=2\n', manifest.replace(b'min_base=1', b'min_base=2'),
                    manifest.replace(b'fiio257', b'fiio999'), manifest.replace(b'version=1.1', b'version=../bad'),
                    manifest.replace(b'epoch=1', b'epoch=01'), manifest.replace(b'epoch=1', b'epoch=0'),
                    manifest.replace(b'format=dspu-1', b'format=dspu-2'), manifest.replace(b'\n', b'\r\n'),
                    manifest.replace(b'format=dspu-1', b'format=dspu-1\0')]
        for modified in variants:
            with self.subTest(manifest=modified[:100]):
                man = self.root / 'manifest'
                sig = self.root / 'signature'
                man.write_bytes(modified)
                subprocess.run(['openssl', 'dgst', '-sha256', '-sign', str(self.key), '-out', str(sig), str(man)], check=True)
                signature = sig.read_bytes()
                self.source.write_bytes(b'DSPU0001' + struct.pack('>II', len(modified), len(signature)) + modified + signature + payload)
                self.assertEqual(self.run_update(), '')
                if b'disc-spotify-v1-' in modified or b'fiio999' in modified:
                    self.assertIn('COMPAT_REJECTED', (self.data / 'update.log').read_text())
        self.source.write_bytes(original)
        self.run_update()
        self.fake_healthy()
        self.bundle('1.0', 1)
        self.run_update()
        self.assertEqual(self.state()['version'], '1.1')


if __name__ == '__main__':
    unittest.main()
