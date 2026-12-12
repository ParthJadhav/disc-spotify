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
from unittest.mock import patch
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'firmware/tests'))
from mips_fixture import component_elf, hard_elf
spec = importlib.util.spec_from_file_location('package_update', ROOT / 'firmware/update/package.py')
packager = importlib.util.module_from_spec(spec)
spec.loader.exec_module(packager)


class SigningInputs(unittest.TestCase):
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
            elf = component_elf(path.name, 4096 + index)
            path.write_bytes(elf)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()


class ReleaseSigning(SigningInputs):
    """Run the shipping CLI from a temporary checkout, without a device or real keys."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(dir=self.folder)
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name) / 'source'
        for name in ('scripts/package-update.sh', 'scripts/build_receipt.py',
                     'firmware/image/mips_elf.py', 'firmware/image/update_trust.py',
                     'firmware/update/package.py'):
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, path)
        (self.repo / 'firmware/VERSION').write_text('1.1\n')
        (self.repo / '.gitignore').write_text('__pycache__/\n')
        self.git('init', '-q')
        self.git('add', '.')
        self.git('commit', '-qm', 'release')
        self.artifacts = self.repo.parent / 'offline build'
        shutil.copytree(self.build, self.artifacts)
        for name in ('ui', 'helper', 'native'):
            out = self.artifacts / name
            record = [sys.executable, 'scripts/build_receipt.py', name, str(out)]
            revision = subprocess.check_output(record, cwd=self.repo, text=True).strip()
            self.assertTrue(revision)
            subprocess.run([*record, revision], cwd=self.repo, check=True)
        self.output = self.repo.parent / 'update.dspu'

    def git(self, *args):
        subprocess.run(['git', '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
                        *args], cwd=self.repo, check=True)

    def sign(self, version='1.1', **env):
        return subprocess.run(['bash', 'scripts/package-update.sh', '--version', version,
                               '--epoch', '2', '--build', self.artifacts, '--out', self.output,
                               '--key', self.key, '--public-key', self.public],
                              cwd=self.repo, capture_output=True, text=True,
                              env={**os.environ, 'DISC_DEV_KEY': '0', 'DISC_DEV_SSH': '0', **env})

    def rejected(self, result, reason):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(reason, result.stderr)
        self.assertFalse(self.output.exists())
        self.assertFalse(self.output.with_suffix('.dspu.partial').exists())

    def test_release_cli_rejects_swaps_before_accessing_private_key(self):
        path = self.artifacts / 'ui/diskos-artdec'
        path.write_bytes(path.read_bytes() + b'changed')
        # A development environment alone must never waive production-key checks.
        self.rejected(self.sign(DISC_DEV_KEY='1'), 'build-ui.sh')
        # Make any accidental key access observable, even before signing.
        fake = self.repo / 'openssl'
        fake.write_text('#!/bin/sh\nexit 42\n')
        fake.chmod(0o755)
        self.rejected(self.sign(PATH=str(self.repo) + os.pathsep + os.environ['PATH']), 'build-ui.sh')

    def test_release_cli_rejects_stale_commit_and_wrong_version(self):
        self.rejected(self.sign('1.2'), 'firmware/VERSION')
        self.git('commit', '--allow-empty', '-qm', 'next')
        self.rejected(self.sign(), 'build-ui.sh')

    def test_release_cli_discards_partial_on_edit_during_signing(self):
        fake = self.repo / 'openssl'
        fake.write_text('#!/bin/sh\n'
                        'if [ "$1" = dgst ] && [ "$3" = -verify ]; then echo edited > firmware/VERSION; fi\n'
                        'exec ' + shlex.quote(shutil.which('openssl')) + ' "$@"\n')
        fake.chmod(0o755)
        self.rejected(self.sign(PATH=str(self.repo) + os.pathsep + os.environ['PATH']), 'clean checkout')

    def test_release_cli_rejects_an_unmatched_signing_key(self):
        self.key = self.repo.parent / 'alternate'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256',
                        '-out', self.key], check=True)
        self.key.chmod(0o600)
        self.rejected(self.sign(), 'does not match')

    def test_release_cli_signs_only_the_four_verified_outputs(self):
        result = self.sign()
        self.assertEqual(result.returncode, 0, result.stderr)
        data = self.output.read_bytes()
        magic, size, signature = struct.unpack('>8sII', data[:16])
        self.assertEqual(magic, b'DSPU0001')
        self.assertEqual(data[16 + size + signature:], b''.join(
            (self.artifacts / relative).read_bytes() for relative in packager.COMPONENTS.values()))


class Updates(SigningInputs):
    def setUp(self):
        # These device-side fixtures intentionally sign synthetic ELF sets,
        # including obsolete versions. ReleaseSigning covers the real CLI gate.
        provenance = patch.object(packager, 'release_commit', return_value=None)
        provenance.start()
        self.addCleanup(provenance.stop)
        self.testdir = tempfile.TemporaryDirectory(dir=self.folder)
        self.exe = Path(self.testdir.name) / 'updater'
        self.prepare_root(Path(self.testdir.name))

    def prepare_root(self, root):
        self.root = root
        for relative in ['usr/data', 'tmp', 'proc', 'etc/disc-spotify-update/keys', 'mnt/external_sd']:
            (self.root / relative).mkdir(parents=True, exist_ok=True)
        shutil.copy2(self.public, self.root / 'etc/disc-spotify-update/keys/test.pem')
        (self.root / 'etc/disc-spotify-update/base-epoch').write_text('0\n')
        self.data = self.root / 'usr/data/disc-spotify'
        self.compile()
        self.source = self.root / 'mnt/external_sd/disc-spotify-update.dspu'

    def tearDown(self):
        self.testdir.cleanup()

    def compile(self, space=None, stage_fault=False, state_fault=None, verifier=None, trial_fault=False, source=None, hasher=None,
                reclaim_percent=None, compressed=False):
        flags = [os.environ.get('DISC_TEST_CC', 'cc'), '-std=c11', '-O1', '-g', '-Wall', '-Wextra', '-Werror',
                 '-DDISC_ROOT="' + str(self.root) + '"',
                 '-DOPENSSL="' + str(verifier or os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))) + '"',
                 '-DSHA256SUM="' + str(hasher or os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum'))) + '"']
        if space is not None:
            flags.append('-DDISC_TEST_SPACE=' + str(space))
        if stage_fault:
            flags.append("-DDISC_TEST_STAGE_IO=1")
        if state_fault:
            flags.append("-DDISC_TEST_STATE_" + state_fault + "=1")
        if trial_fault:
            flags.append('-DDISC_TEST_TRIAL_IO=1')
        if reclaim_percent is not None:
            flags.append('-DDISC_TEST_RECLAIM_PERCENT=' + str(reclaim_percent))
        if compressed:
            flags.append('-DDISC_TEST_FS_TYPE=0x24051905UL')  # UBIFS_SUPER_MAGIC
        target = self.exe
        qemu = os.environ.get('DISC_TEST_QEMU')
        if qemu:
            target = self.exe.with_suffix('.mips')
            flags += ['-static', '-mips32r2', '-msoft-float', '-mnan=2008']
        subprocess.run(flags + [str(source or ROOT / 'firmware/update/updater.c'), '-o', str(target)], check=True)
        if qemu:
            self.exe.write_text('#!/bin/sh\nexec ' + shlex.quote(qemu) + ' ' + shlex.quote(str(target)) + ' "$@"\n')
            self.exe.chmod(0o700)

    def bundle(self, version='1.1', epoch=1, required_free=None):
        self.source.unlink(missing_ok=True)
        packager.package(self.build, self.source, self.key, self.public, version, epoch, required_free=required_free)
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

    def test_packaging_checks_ui_and_decoder(self):
        build = self.root / 'wrong-abi'
        shutil.copytree(self.build, build)
        for name in ('mq_ui', 'diskos-artdec'):
            with self.subTest(component=name):
                path = build / 'ui' / name
                original = path.read_bytes()
                path.with_name('FLOAT').write_text('hard')
                path.write_bytes(hard_elf())
                output = self.root / (name + '.dspu')
                with self.assertRaisesRegex(ValueError, 'fp_abi'):
                    packager.package(build, output, self.key, self.public, 'test', 1)
                self.assertFalse(output.exists())
                path.write_bytes(original)

    def test_packaging_preserves_another_writers_files(self):
        partial = self.source.with_suffix('.dspu.partial')
        partial.write_bytes(b'other build')
        with self.assertRaises(FileExistsError):
            packager.package(self.build, self.source, self.key, self.public, 'test', 1)
        self.assertTrue(partial.exists())
        self.assertEqual(partial.read_bytes(), b'other build')
        partial.unlink()
        self.source.symlink_to(self.root / 'missing')
        with self.assertRaisesRegex(ValueError, 'output exists'):
            packager.package(self.build, self.source, self.key, self.public, 'test', 1)
        self.assertTrue(self.source.is_symlink())
        self.assertFalse(partial.exists())

    def test_another_build_wins_the_output_name_during_publication(self):
        partial = self.source.with_suffix('.dspu.partial')
        real_link = os.link

        def competing_build(staged, destination):
            self.assertTrue(partial.exists())
            destination.write_bytes(b'winner')
            real_link(staged, destination)

        with patch.object(packager.os, 'link', side_effect=competing_build):
            with self.assertRaisesRegex(ValueError, 'output exists'):
                packager.package(self.build, self.source, self.key, self.public, 'test', 1)
        self.assertEqual(self.source.read_bytes(), b'winner')
        self.assertFalse(partial.exists())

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

    def test_packaging_uses_artifact_labels_and_keeps_installed_parser_compatible(self):
        path = self.build / 'helper/disc-audio'
        label = path.with_name('FLOAT')
        original = path.read_bytes()
        try:
            elf = bytearray(original)
            elf[121], elf[123] = 0, 3
            path.write_bytes(elf)
            label.write_text('soft\n')
            # Native stays unlabelled hard: mixed modes must be checked separately.
            with patch.dict(os.environ, {'DISC_FLOAT': 'invalid'}):
                self.bundle()
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
            label.write_text('hard\n')
            with self.assertRaisesRegex(ValueError, 'fp_abi'):
                self.bundle()
        finally:
            path.write_bytes(original)
            label.unlink(missing_ok=True)

    def run_update(self, command='boot', success=True, owner=None):
        args = [str(self.exe), command]
        if owner is not None:
            args.append(owner)
        result = subprocess.run(args, capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result.stdout

    def state(self):
        return dict(line.split('=', 1) for line in (self.data / 'active').read_text().splitlines())

    def attempt(self):
        return dict(line.split('=', 1) for line in (self.data / 'attempted-external').read_text().splitlines())

    def stage_processes(self, keep_ui=False):
        version = self.state()['version']
        # S97 can retain the existing equal-hash UI inode on its fast path.
        installed_ui = self.root / 'usr/data/mq_ui'
        if not keep_ui:
            shutil.copyfile(self.data / 'app' / version / 'mq_ui', installed_ui)
        for index, name in enumerate(list(packager.COMPONENTS)[:3]):
            folder = self.root / 'proc' / str(100 + index)
            folder.mkdir(exist_ok=True)
            (folder / 'exe').unlink(missing_ok=True)
            (folder / 'exe').symlink_to(installed_ui if index == 0 else self.data / 'app' / version / name)
        run = self.root / 'run/disc-spotify'
        run.mkdir(parents=True, exist_ok=True)
        inode = (self.root / 'proc/101/exe').stat().st_ino
        # Linux field 22 follows a parenthesized name that can contain spaces and ')'.
        suffix = ' '.join(['S'] + ['0'] * 18 + ['125', '0', '0'])
        (self.root / 'proc/101/stat').write_text(f'101 (disc ) service) {suffix}\n')
        owner = f'101 125 {inode}'
        (run / 'native.owner').write_text(owner + '\n')
        return owner

    def fake_healthy(self, command='healthy'):
        owner = self.stage_processes()
        self.run_update(command, owner=owner if command == 'confirm-trial' else None)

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

    def test_reserve_floor_and_scaling_boundaries(self):
        pin = ''
        for required in (8 * 1024**2, 160 * 1024**2):
            with self.subTest(required=required):
                reserve = max(8 * 1024**2, required // 16)
                self.bundle(f'space{required}', required // 1024**2, required_free=required)
                self.compile(space=required + reserve - 1)
                self.assertEqual(self.run_update(), pin)
                self.assertEqual(self.attempt()['final'], '0')
                self.compile(space=required + reserve)
                pin = self.run_update()
                self.assertTrue(pin)
                self.fake_healthy()

    def test_packager_required_free_minimum(self):
        with self.assertRaisesRegex(ValueError, 'at least 8 MiB'):
            self.bundle(required_free=8 * 1024**2 - 1)
        manifest = packager.package(self.build, self.source, self.key, self.public, 'minimum', 1)
        self.assertIn(b'required_free=8388608\n', manifest)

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

    def count_hashes(self):
        sha = os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum'))
        calls = self.root / 'hash-calls'
        hasher = self.root / 'hasher'
        hasher.write_text('#!/bin/sh\nprintf "%s\\n" "$1" >> ' + shlex.quote(str(calls))
                          + '\nexec ' + shlex.quote(sha) + ' "$@"\n')
        hasher.chmod(0o700)
        self.compile(hasher=hasher)
        calls.touch()
        return calls

    def test_confirmed_card_boot_verifies_once_and_still_detects_corruption(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.run_update()  # Same epoch now has a final downgrade verdict.
        self.assertEqual(self.attempt()['final'], '1')
        installed = self.data / 'app/1.1'
        calls = self.count_hashes()
        self.assertTrue(self.run_update().startswith(str(installed)))
        self.assertCountEqual(calls.read_text().splitlines(),
                              [str(installed / name) for name in packager.COMPONENTS] +
                              [str(self.root / 'etc/disc-spotify-update/keys/test.pem')])
        self.assertTrue(self.source.is_file())
        decoder = installed / 'diskos-artdec'
        data = bytearray(decoder.read_bytes())
        data[-1] ^= 1
        decoder.write_bytes(data)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')
        self.assertEqual(self.state()['highest'], '1')

    def test_replacement_during_confirmation_cannot_save_a_crashing_trial(self):
        self.bundle()
        self.run_update()
        self.source.unlink()
        owner = self.stage_processes()
        # Simulate the supervisor replacing the service during the last hash.
        # All three binaries still run, including the exact same native inode.
        hasher = self.root / 'replace-native'
        sha = os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum'))
        hasher.write_text('#!/bin/sh\nset -eu\ncd ' + shlex.quote(str(self.root)) + """
if [ "$1" = "$PWD/usr/data/mq_ui" ]; then
    mv proc/101 proc/109
    sed 's/^101 125 /109 130 /' run/disc-spotify/native.owner > replacement
    mv replacement run/disc-spotify/native.owner
fi
exec """ + shlex.quote(sha) + ' "$@"\n')
        hasher.chmod(0o700)
        self.compile(hasher=hasher)
        self.run_update('confirm-trial', success=False, owner=owner)
        self.assertTrue((self.root / 'proc/109/exe').exists())
        self.assertEqual(self.state()['healthy'], '0')
        self.assertEqual(self.state()['attempts'], '1')
        self.compile()
        self.assertTrue(self.run_update())
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')

    def test_confirmation_requires_the_original_live_owner_and_no_stop_request(self):
        self.bundle()
        self.run_update()
        owner = self.stage_processes()
        run = self.root / 'run/disc-spotify'
        record = run / 'native.owner'
        self.run_update('confirm-trial', success=False)
        # A changed start time with the same executable and PID is a replacement.
        record.write_text(owner.replace(' 125 ', ' 126 ') + '\n')
        self.run_update('confirm-trial', success=False, owner=owner)
        record.write_text(owner + '\n')
        # PID reuse before the supervisor has cleared its old record.
        stat = self.root / 'proc/101/stat'
        original = stat.read_text()
        stat.write_text(original.replace(' 125 ', ' 126 '))
        self.run_update('confirm-trial', success=False, owner=owner)
        stat.write_text(original)
        (run / 'native.stop').touch()
        self.run_update('confirm-trial', success=False, owner=owner)
        (run / 'native.stop').unlink()
        # The old owner record may still be present during backoff.
        (self.root / 'proc/101').rename(self.root / 'proc/109')
        self.run_update('confirm-trial', success=False, owner=owner)
        self.assertEqual(self.state()['healthy'], '0')
        (self.root / 'proc/109').rename(self.root / 'proc/101')
        self.run_update('confirm-trial', owner=owner)
        self.assertEqual(self.state()['healthy'], '1')

    def test_startup_confirmation_does_not_recheck_or_rewrite_a_confirmed_set(self):
        command = 'confirm-trial'
        self.bundle()
        self.run_update()
        self.source.unlink()
        self.run_update(command, success=False, owner='101 125 200')  # No running trial processes.
        self.assertEqual(self.state()['healthy'], '0')
        calls = self.count_hashes()
        self.fake_healthy(command)
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(len(calls.read_text().splitlines()), 5)
        self.run_update()
        calls.write_text('')
        record = self.data / 'active'
        owner = (self.root / 'run/disc-spotify/native.owner').read_text().strip()
        with record.open() as prior:
            self.run_update(command, owner=owner)
            self.assertEqual(calls.read_text(), '')
            self.assertEqual(record.stat().st_ino, os.fstat(prior.fileno()).st_ino)
            self.assertEqual((self.data / 'update.log').read_text().count('STARTUP_HEALTHY'), 1)
            self.run_update('healthy')  # Explicit checks still check the entire running set.
            self.assertEqual(len(calls.read_text().splitlines()), 5)
            self.assertEqual(record.stat().st_ino, os.fstat(prior.fileno()).st_ino)
        (self.root / 'proc/101/exe').unlink()
        self.run_update('healthy', success=False)
        (self.root / 'tmp/.disc_spotify_selection').write_text('other\n')
        self.run_update(command, success=False, owner=owner)

    def test_new_card_update_never_preserves_a_damaged_confirmed_set_as_previous(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        (self.data / 'app/1.2/disc-audio').write_bytes(b'corrupt')
        self.bundle('1.3', 3)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertEqual(self.state()['attempts'], '1')
        self.run_update()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['highest'], '3')

    def test_new_card_update_waits_for_confirmed_verification_without_losing_retry(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        before = self.attempt()
        self.bundle('1.2', 2)
        verifier = self.root / 'verifier'
        openssl = os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))
        verifier.write_text('#!/bin/sh\ncase "$*" in *"/app/1.1/manifest"*) exit 2;; esac\n'
                            + 'exec ' + shlex.quote(openssl) + ' "$@"\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], '1.1')
        self.assertEqual(self.attempt(), before)
        self.assertFalse((self.data / 'app/1.2').exists())
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.attempt()['tries'], '1')
        self.assertEqual(self.state()['previous'], '1.1')

    def test_boot_without_update_verifies_each_installed_component_once(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.source.unlink()
        calls = self.count_hashes()
        installed = self.data / 'app/1.1'
        for _ in range(2):
            calls.write_text('')
            self.assertTrue(self.run_update().startswith(str(installed)))
            self.assertCountEqual(calls.read_text().splitlines(),
                                  [str(installed / name) for name in packager.COMPONENTS])
        # A later change still invalidates the selection on the next boot.
        decoder = installed / 'diskos-artdec'
        payload = bytearray(decoder.read_bytes())
        payload[-1] ^= 1
        decoder.write_bytes(payload)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')

    def test_new_bundle_rolls_back_failed_trial_before_install(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.run_update()
        self.bundle('1.3', 3)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertFalse((self.data / 'app/1.2').exists())

    def test_pending_trial_cannot_be_superseded_by_a_second_source(self):
        self.run_update()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        shutil.copy2(self.bundle(), pending)
        self.bundle('1.2', 2)
        for attempt in ('1', '2'):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
            self.assertEqual(self.state()['attempts'], attempt)
            self.assertFalse(pending.exists())
            self.assertFalse((self.data / 'app/1.2').exists())
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], 'baseline')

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

    def test_legacy_confirmation_survives_short_boots_and_new_trials_still_expire(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        state = (self.data / 'active').read_text()
        (self.data / 'state-format').unlink()
        (self.data / 'active').write_text(state)  # Old updater: healthy=0, attempts=1.
        for _ in range(4):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertIn('LEGACY_CONFIRMED', (self.data / 'update.log').read_text())
        self.bundle('1.3', 3)
        self.run_update()
        self.assertNotIn('format', self.state())
        self.assertEqual((self.data / 'state-format').read_text(), '2\n')
        self.run_update()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))

    def test_trial_counter_enospc_selects_verified_previous(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.compile(trial_fault=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual((self.root / 'tmp/.disc_spotify_selection').read_text(), '1.1\n')
        self.assertTrue((self.data / 'app/1.2').exists())
        self.assertIn('TRIAL_RECORD_FAILED', (self.data / 'update.log').read_text())

    def test_initial_trial_counter_enospc_selects_baseline(self):
        self.bundle()
        self.compile(trial_fault=True)
        self.assertEqual(self.run_update(), '')
        self.assertFalse((self.root / 'tmp/.disc_spotify_selection').exists())
        self.assertTrue((self.data / 'app/1.1').exists())

    def test_legacy_attempt_one_with_baseline_previous_is_migrated(self):
        self.bundle()
        self.run_update()
        (self.data / 'state-format').unlink()
        # This also models the inherently indistinguishable unconfirmed old
        # trial at attempts=1: migration deliberately treats it as confirmed.
        self.assertEqual(self.state()['previous'], 'baseline')
        for _ in range(4):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(self.state()['attempts'], '0')
        self.assertIn('LEGACY_CONFIRMED', (self.data / 'update.log').read_text())

    def test_inline_format_two_migrates_without_confirming_trial(self):
        self.bundle()
        self.run_update()
        active = self.data / 'active'
        active.write_text('format=2\n' + active.read_text())
        (self.data / 'state-format').unlink()
        self.assertTrue(self.run_update())
        self.assertEqual(self.state()['attempts'], '2')
        # Exact schema accepted by the original updater's ordered parser.
        self.assertEqual(list(self.state()), ['version', 'previous', 'highest', 'attempts', 'healthy'])
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')

    def test_rollback_enospc_is_boot_only_and_retries_next_boot(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.run_update()
        durable = (self.data / 'active').read_bytes()
        self.compile(state_fault='IO')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual((self.data / 'active').read_bytes(), durable)
        self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        self.assertIn('ROLLBACK_RECORD_FAILED', (self.data / 'update.log').read_text())
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['version'], '1.1')
        self.assertFalse((self.data / 'app/1.2').exists())

    def test_trial_enospc_and_fallback_verifier_error_select_baseline(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        durable = (self.data / 'active').read_bytes()
        verifier = self.root / 'verifier'
        openssl = os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))
        verifier.write_text('#!/bin/sh\ncase "$*" in *"/app/1.1/manifest"*) exit 2;; esac\n'
                            + 'exec ' + shlex.quote(openssl) + ' "$@"\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier, trial_fault=True)
        self.assertEqual(self.run_update(), '')
        self.assertEqual((self.data / 'active').read_bytes(), durable)
        self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))

    @staticmethod
    def install_threshold(build):
        size = sum((build / path).stat().st_size for path in packager.COMPONENTS.values())
        required = max(8 * 1024**2, size + 1024**2)
        return required + max(8 * 1024**2, required // 16)

    def _rehearse_upgrade(self, confirm):
        # The stock ZIP run supplies a real, receipt-checked CLI bundle. Keep
        # the same assertions in regular CI with distinct synthetic binaries.
        candidate = os.environ.get('DISC_TEST_CANDIDATE')
        version = (ROOT / 'firmware/VERSION').read_text().strip() if candidate else 'candidate'
        previous = 'prior' if version != 'prior' else 'earlier'
        self.bundle(previous, 1)
        self.assertTrue(self.run_update())
        self.fake_healthy()
        if candidate:
            build = ROOT / 'build'
            shutil.copyfile(Path(candidate) / 'public.pem',
                            self.root / 'etc/disc-spotify-update/keys/candidate.pem')
            shutil.copyfile(Path(candidate) / 'update.dspu', self.source)
        else:
            build = self.root / 'new'
            for relative in packager.COMPONENTS.values():
                path = build / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(component_elf(path.name, 8192))
            self.source.unlink()
            packager.package(build, self.source, self.key, self.public, version, 2)

        def verify(selected, expected):
            self.assertEqual(self.state()['version'], selected)
            app = self.data / 'app' / selected
            self.assertEqual(os.readlink(self.root / 'tmp/disc-spotify-app'), str(app))
            for name, relative in packager.COMPONENTS.items():
                self.assertTrue((app / name).read_bytes() == (expected / relative).read_bytes(), name)

        threshold = self.install_threshold(build)
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update())
        verify(previous, self.build)
        self.assertIn('SPACE_REJECTED', (self.data / 'update.log').read_text())
        self.assertFalse((self.data / 'app' / version).exists())

        self.compile(space=threshold)
        self.assertTrue(self.run_update())
        verify(version, build)
        self.assertEqual(self.state()['healthy'], '0')
        self.source.unlink()
        if confirm:
            self.fake_healthy('confirm-trial')
            for _ in range(3):
                self.assertTrue(self.run_update())
                verify(version, build)
        else:
            self.assertTrue(self.run_update())
            verify(version, build)
            self.assertTrue(self.run_update())
            verify(previous, self.build)
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(self.state()['highest'], '2')

    def test_candidate_confirmation_at_space_boundary(self):
        self._rehearse_upgrade(confirm=True)

    def test_candidate_rollback_at_space_boundary(self):
        self._rehearse_upgrade(confirm=False)

    @unittest.skipUnless(os.environ.get('DISC_TEST_USERDATA'), 'requires the stock test volume')
    def test_pending_candidate_shares_space_with_installed_files(self):
        # Unlike DISC_TEST_SPACE, this exercises the updater's actual statvfs
        # call on a private filesystem sized to the observed free-space budget.
        volume = tempfile.TemporaryDirectory(dir=os.environ['DISC_TEST_USERDATA'])
        self.addCleanup(volume.cleanup)
        self.prepare_root(Path(volume.name))
        candidate = Path(os.environ['DISC_TEST_CANDIDATE'])
        version = (ROOT / 'firmware/VERSION').read_text().strip()
        shutil.copyfile(candidate / 'public.pem', self.root / 'etc/disc-spotify-update/keys/candidate.pem')
        self.assertEqual(self.run_update(), '')
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        free = shutil.disk_usage(self.data).free
        self.assertLessEqual(free, 51_000_000 + os.statvfs(self.data).f_frsize)
        shutil.copyfile(candidate / 'update.dspu', pending)
        after_download = shutil.disk_usage(self.data).free
        self.assertGreaterEqual(free - after_download, pending.stat().st_size)

        # Keep the downloaded bytes in place while a competing allocation
        # brings free space below the install threshold. Then release it.
        build = ROOT / 'build'
        threshold = self.install_threshold(build)
        self.assertGreaterEqual(after_download, threshold)
        with tempfile.TemporaryFile(dir=self.data) as busy:
            os.posix_fallocate(busy.fileno(), 0, after_download - threshold + 65536)
            self.assertLess(shutil.disk_usage(self.data).free, threshold)
            self.assertEqual(self.run_update(), '')
            self.assertIn('SPACE_REJECTED', (self.data / 'update.log').read_text())
            self.assertTrue(pending.read_bytes() == (candidate / 'update.dspu').read_bytes())
            self.assertFalse((self.data / 'app' / version).exists())
            self.assertFalse((self.data / 'app/.install').exists())

        app = self.data / 'app' / version
        self.assertTrue(self.run_update().startswith(str(app)))
        self.assertFalse(pending.exists())
        self.assertEqual(self.state()['healthy'], '0')
        for name, rel in packager.COMPONENTS.items():
            self.assertTrue((app / name).read_bytes() == (build / rel).read_bytes(), name)
        self.fake_healthy('confirm-trial')
        self.assertTrue(self.run_update().startswith(str(app)))
        self.assertEqual(self.state()['healthy'], '1')
        print(f'Pending update had {free} bytes free before download, {after_download} after, '
              f'{threshold} required for installation', flush=True)

    def two_confirmed_releases(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        self.bundle('1.3', 3)
        required = 8 * 1024**2
        return required + 8 * 1024**2  # Admission threshold of these small sets.

    def events(self):
        return (self.data / 'update.log').read_text()

    def blocks(self, version, names=tuple(packager.COMPONENTS) + ('manifest', 'signature')):
        return sum((self.data / 'app' / version / name).lstat().st_blocks * 512 for name in names)

    def write_state(self, version, previous, highest):
        (self.data / 'active').write_text(
            f'version={version}\nprevious={previous}\nhighest={highest}\nattempts=0\nhealthy=1\n')

    def test_third_update_retires_the_older_rollback_set_to_make_room(self):
        threshold = self.two_confirmed_releases()
        # One byte short until the files of 1.1 are released.
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state(), {'version': '1.3', 'previous': '1.2', 'highest': '3',
                                        'attempts': '1', 'healthy': '0'})
        self.assertFalse((self.data / 'app/1.1').exists())
        self.assertIn('PREVIOUS_RETIRED', self.events())
        self.assertNotIn('SPACE_REJECTED', self.events())
        # The unconfirmed third release still rolls back to the second.
        self.run_update()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['version'], '1.2')

    def test_rollback_set_is_kept_when_removing_it_would_not_make_room(self):
        threshold = self.two_confirmed_releases()
        self.compile(space=threshold - 1024**2)
        for _ in range(2):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        self.assertIn('SPACE_REJECTED', self.events())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        # Corrupting the current set still reaches the retained older one.
        (self.data / 'app/1.2/disc-audio').write_bytes(b'broken')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))

    def test_shared_ui_file_is_not_counted_as_reclaimable(self):
        threshold = self.two_confirmed_releases()
        installed = self.root / 'usr/data/mq_ui'
        installed.unlink()
        os.link(self.data / 'app/1.1/mq_ui', installed)  # S97 kept the unchanged UI inode.
        others = self.blocks('1.1', [n for n in packager.COMPONENTS if n != 'mq_ui'] + ['manifest', 'signature'])
        # Enough only if the shared UI were wrongly counted.
        self.compile(space=threshold - others - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertIn('SPACE_REJECTED', self.events())
        self.bundle('1.3', 3)
        self.compile(space=threshold - others)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertFalse((self.data / 'app/1.1').exists())
        self.assertEqual(installed.read_bytes(), (self.build / 'ui/mq_ui').read_bytes())

    def test_damaged_third_update_after_retirement_keeps_current_release(self):
        threshold = self.two_confirmed_releases()
        with self.source.open('r+b') as bundle:
            bundle.seek(-1, 2)
            last = bundle.read(1)[0]
            bundle.seek(-1, 2)
            bundle.write(bytes([last ^ 1]))
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertIn('PAYLOAD_REJECTED', self.events())
        self.assertEqual(self.state(), {'version': '1.2', 'previous': 'baseline', 'highest': '2',
                                        'attempts': '0', 'healthy': '1'})
        self.assertFalse((self.data / 'app/.install').exists())
        # A repaired copy installs, and the flashed baseline remains the last resort.
        self.bundle('1.3', 3)
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.2')
        for version in ('1.3', '1.2'):
            (self.data / 'app' / version / 'disc-audio').write_bytes(b'broken')
        self.assertEqual(self.run_update(), '')
        self.assertFalse((self.root / 'tmp/.disc_spotify_selection').exists())

    def test_rollback_set_survives_a_failed_retirement_record(self):
        threshold = self.two_confirmed_releases()
        for fault in ('IO', 'SYNC'):
            with self.subTest(fault=fault):
                self.compile(space=threshold - 1, state_fault=fault)
                self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
                self.assertEqual(self.state()['version'], '1.2')
                self.assertEqual(self.state()['healthy'], '1')
                self.assertEqual(self.state()['previous'], '1.1')
                self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
                self.assertNotIn('PREVIOUS_RETIRED', self.events())
                self.assertEqual(self.events().count('STATE_PUBLICATION_FAILED'), 1 + ('IO', 'SYNC').index(fault))
        self.bundle('1.3', 3)
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))

    def test_unrestored_retirement_record_leaves_every_set_in_place(self):
        threshold = self.two_confirmed_releases()
        # The shorter record is renamed, reported as failed, and cannot be restored.
        self.compile(space=threshold - 1, state_fault='RESTORE')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertIn('STATE_RESTORE_FAILED', self.events())
        self.assertEqual(self.state()['previous'], 'baseline')
        for version in ('1.1', '1.2'):
            for name in list(packager.COMPONENTS) + ['manifest', 'signature']:
                self.assertTrue((self.data / 'app' / version / name).is_file(), (version, name))
        self.assertFalse((self.data / 'app/1.3').exists())
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.2')

    def test_failed_trial_record_after_retirement_names_only_installed_sets(self):
        threshold = self.two_confirmed_releases()
        # The retirement record succeeds, the trial record fails, the restore succeeds.
        self.compile(space=threshold - 1, state_fault='SECOND')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertIn('PREVIOUS_RETIRED', self.events())
        self.assertIn('STATE_PUBLICATION_FAILED', self.events())
        self.assertNotIn('STATE_RESTORE_FAILED', self.events())
        self.assertEqual(self.state(), {'version': '1.2', 'previous': 'baseline', 'highest': '2',
                                        'attempts': '0', 'healthy': '1'})
        self.assertFalse((self.data / 'app/1.1').exists())
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.2')

    def test_space_is_measured_again_after_retirement(self):
        threshold = self.two_confirmed_releases()
        apparent = self.blocks('1.1')
        # The estimate admits the update, but only half of it comes back.
        self.compile(space=threshold - apparent, reclaim_percent=50)
        for _ in range(2):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.events().count('PREVIOUS_RETIRED'), 1)
        self.assertEqual(self.events().count('SPACE_REJECTED'), 2)
        self.assertEqual(self.state(), {'version': '1.2', 'previous': 'baseline', 'highest': '2',
                                        'attempts': '0', 'healthy': '1'})
        self.assertFalse((self.data / 'app/1.3').exists())
        self.assertFalse((self.data / 'app/.install').exists())

    def test_compressed_volume_expects_half_and_keeps_the_rollback_set(self):
        threshold = self.two_confirmed_releases()
        apparent = self.blocks('1.1')
        self.compile(space=threshold - apparent, reclaim_percent=50, compressed=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        self.assertNotIn('RETIREMENT_EXPECTS_HALF', self.events())
        # Half is enough here, and half is what the volume returns.
        self.bundle('1.3', 3)
        self.compile(space=threshold - apparent // 2, reclaim_percent=50, compressed=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.2')
        self.assertIn('RETIREMENT_EXPECTS_HALF', self.events())

    def test_other_filesystems_get_full_credit(self):
        threshold = self.two_confirmed_releases()
        self.compile(space=threshold - self.blocks('1.1'))
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertNotIn('RETIREMENT_EXPECTS_HALF', self.events())

    def test_space_is_measured_again_after_clearing_a_leftover(self):
        threshold = self.two_confirmed_releases()
        leftover = self.data / 'app/leftover'
        leftover.mkdir(mode=0o700)
        shutil.copyfile(self.data / 'app/1.1/manifest', leftover / 'manifest')
        short = self.blocks('1.1') + self.blocks('leftover', ['manifest'])
        # The leftover alone is not enough, so the rollback set still has to go.
        self.compile(space=threshold - short)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertFalse(leftover.exists())
        self.assertIn('PREVIOUS_RETIRED', self.events())

    def test_leftovers_wait_on_a_boot_that_rolled_back_for_verification(self):
        threshold = self.two_confirmed_releases()
        (self.data / 'app/1.2/disc-audio').write_bytes(b'broken')
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertIn('ROLLED_BACK', self.events())
        self.assertIn('SPACE_REJECTED', self.events())
        self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        # A later boot clears the damaged set and installs.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertNotIn('PREVIOUS_RETIRED', self.events())

    def test_retirement_that_cannot_remove_the_directory_says_so(self):
        threshold = self.two_confirmed_releases()
        (self.data / 'app/1.1/unexpected').write_bytes(b'x')
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertIn('PREVIOUS_RETIRE_INCOMPLETE', self.events())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        self.assertEqual(self.state()['previous'], '1.2')

    def test_leftover_set_is_removed_before_the_rollback_set(self):
        threshold = self.two_confirmed_releases()
        # Power was lost after an earlier retirement was recorded and before its files went.
        self.write_state('1.2', 'baseline', 2)
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertNotIn('SPACE_REJECTED', self.events())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        self.assertEqual(self.attempt()['tries'], '1')

        # With a leftover present, the real rollback set is not the one given up.
        self.fake_healthy()
        shutil.copytree(self.data / 'app/1.2', self.data / 'app/leftover')
        self.bundle('1.4', 4)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.4')))
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        self.assertEqual(self.state()['previous'], '1.3')

    def test_current_set_is_never_retired_by_a_record_that_repeats_it(self):
        threshold = self.two_confirmed_releases()
        shutil.rmtree(self.data / 'app/1.1')
        self.write_state('1.2', '1.2', 2)
        self.compile(space=threshold - 1)
        for _ in range(2):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertIn('SPACE_REJECTED', self.events())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())

    def test_rollback_directory_that_is_a_link_is_left_alone(self):
        threshold = self.two_confirmed_releases()
        elsewhere = self.root / 'elsewhere'
        (self.data / 'app/1.1').rename(elsewhere)
        (self.data / 'app/1.1').symlink_to(elsewhere, target_is_directory=True)
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertIn('SPACE_REJECTED', self.events())
        self.assertEqual(sorted(p.name for p in elsewhere.iterdir()),
                         sorted(list(packager.COMPONENTS) + ['manifest', 'signature']))

    def test_damaged_download_retires_and_card_copy_installs_on_the_same_boot(self):
        threshold = self.two_confirmed_releases()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        shutil.copyfile(self.source, pending)
        with pending.open('r+b') as bundle:
            bundle.seek(-1, 2)
            last = bundle.read(1)[0]
            bundle.seek(-1, 2)
            bundle.write(bytes([last ^ 1]))
        self.compile(space=threshold - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertEqual(self.events().count('PREVIOUS_RETIRED'), 1)
        self.assertEqual(self.events().count('PAYLOAD_REJECTED'), 1)
        self.assertNotIn('SPACE_REJECTED', self.events())
        self.assertEqual(self.state()['previous'], '1.2')
        # Its signed header matches the installed set, so the next boot reclaims the download.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertFalse(pending.exists())

    def test_unconfirmed_release_keeps_its_rollback_set(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()  # 1.2 is still on trial.
        self.bundle('1.3', 3)
        self.compile(space=16 * 1024**2 - 1)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        # The trial runs out and is rolled back. Its files make room at once,
        # and the confirmed 1.1 becomes the rollback target of the new trial.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.3')))
        self.assertIn('ROLLED_BACK', self.events())
        self.assertNotIn('PREVIOUS_RETIRED', self.events())
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertFalse((self.data / 'app/1.2').exists())

    @unittest.skipUnless(os.environ.get('DISC_TEST_USERDATA'), 'requires the stock test volume')
    def test_four_full_size_upgrades_fit_the_observed_free_space(self):
        # Real statvfs on a volume sized to the observed 51 MB budget. The
        # update source stands in for the card, outside that budget.
        volume = tempfile.TemporaryDirectory(dir=os.environ['DISC_TEST_USERDATA'])
        self.addCleanup(volume.cleanup)
        self.prepare_root(Path(volume.name))
        self.source.parent.rmdir()
        self.source.parent.symlink_to(self.folder)
        self.addCleanup(self.source.unlink, missing_ok=True)
        build = ROOT / 'build'
        threshold = self.install_threshold(build)
        installed = self.root / 'usr/data/mq_ui'
        for epoch in range(1, 5):
            ver = f'full{epoch}'
            packager.package(build, self.source, self.key, self.public, ver, epoch)
            if epoch >= 3:
                self.assertLess(shutil.disk_usage(self.data).free, threshold)
            self.assertTrue(self.run_update().startswith(str(self.data / 'app' / ver)), self.events())
            self.source.unlink()
            if epoch == 1:
                os.link(self.data / 'app/full1/mq_ui', installed)
            if epoch < 4:
                self.run_update('confirm-trial', owner=self.stage_processes(keep_ui=True))
        # S97 kept the unchanged UI inode throughout, including after its set was retired.
        self.assertEqual(installed.stat().st_nlink, 1)
        self.assertEqual(self.events().count('PREVIOUS_RETIRED'), 2)
        self.assertEqual(sorted(p.name for p in (self.data / 'app').iterdir()), ['full3', 'full4'])
        free = shutil.disk_usage(self.data).free
        self.assertLess(free, threshold)
        # The fourth release is unconfirmed, so two more boots return to the third.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/full4')))
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/full3')))
        self.assertEqual(self.state()['highest'], '4')
        print(f'{free} bytes free with two sets installed, '
              f'{threshold} required per installation', flush=True)

    def test_19_mb_updates_fit_50_mb_then_31_mb_free(self):
        # Independent payload files rather than a second full bundle copy on userdata.
        build = self.root / 'large-build'
        for relative in packager.COMPONENTS.values():
            path = build / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(component_elf(path.name, 4_750_000))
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

    def test_staging_io_failure_keeps_current_and_has_bounded_retries(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.compile(stage_fault=True)
        for _ in range(5):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['healthy'], '1')
        self.assertEqual(self.state()['highest'], '1')
        self.assertFalse((self.data / 'app/.install').exists())
        self.assertEqual((self.data / 'update.log').read_text().count('STAGING_IO_FAILED'), 3)
        self.assertEqual(self.attempt()['tries'], '3')
        self.assertEqual(self.attempt()['final'], '0')
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())
        self.compile()
        self.bundle('1.2', 2)  # Sender replaces the file to explicitly retry.
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))

    def test_state_publication_io_failure_keeps_confirmed_selection(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        for epoch, fault in enumerate(('IO', 'SYNC'), 2):
            with self.subTest(fault=fault):
                current = self.state()['version']
                version = f'1.{epoch}'
                self.bundle(version, epoch)
                self.compile(state_fault=fault)
                self.assertTrue(self.run_update().startswith(str(self.data / 'app' / current)))
                self.assertEqual(self.state()['version'], current)
                self.assertEqual(self.state()['healthy'], '1')
                self.assertEqual(self.state()['highest'], str(epoch - 1))
                self.compile()
                self.assertTrue(self.run_update().startswith(str(self.data / 'app' / version)))
                self.fake_healthy()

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

    def test_exhausted_pending_download_does_not_triple_hash_the_installed_app(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        self.bundle('1.2', 2)
        self.source.rename(pending)
        self.compile(space=0)
        for _ in range(3):
            self.assertTrue(self.run_update())
        self.assertEqual((self.data / 'update.log').read_text().count('SPACE_REJECTED'), 3)
        calls = self.count_hashes()
        installed = self.data / 'app/1.1'
        self.assertTrue(self.run_update().startswith(str(installed)))
        self.assertTrue(pending.is_file())
        self.assertCountEqual(calls.read_text().splitlines(),
                              [str(installed / name) for name in packager.COMPONENTS] +
                              [str(self.root / 'etc/disc-spotify-update/keys/test.pem')])
        decoder = installed / 'diskos-artdec'
        data = bytearray(decoder.read_bytes())
        data[-1] ^= 1
        decoder.write_bytes(data)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')
        self.assertTrue(pending.is_file())

    def test_pending_cleanup_follows_verified_rollback_on_the_same_boot(self):
        old = self.bundle().read_bytes()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        self.source.unlink()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        pending.write_bytes(old)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertTrue(pending.exists())  # The fallback alone cannot authorize cleanup.
        (self.data / 'app/1.2/disc-audio').write_bytes(b'corrupt')
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['version'], '1.1')
        self.assertEqual(self.state()['highest'], '2')
        self.assertFalse(pending.exists())

    def test_pending_cleanup_requires_a_verified_installed_release(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        self.source.rename(pending)
        (self.data / 'app/1.1/disc-audio').write_bytes(b'corrupt')
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.state()['version'], 'baseline')
        self.assertTrue(pending.is_file())

    def test_pending_replacement_during_install_survives_for_next_boot(self):
        self.run_update()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        self.bundle().rename(pending)
        replacement = pending.with_suffix('.next')
        self.bundle('1.2', 2).rename(replacement)
        expected = replacement.read_bytes()
        # Publish the next download during the last staging hash, when the
        # updater already holds the first bundle open and has copied its bytes.
        hasher = self.root / 'replace-pending'
        sha = os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum'))
        hasher.write_text('#!/bin/sh\nset -eu\ncd ' + shlex.quote(str(pending.parent)) + """
case "$1" in
    */.install/diskos-artdec) mv disc-spotify-update.next disc-spotify-update.dspu ;;
esac
exec """ + shlex.quote(sha) + ' "$@"\n')
        hasher.chmod(0o700)
        self.compile(hasher=hasher)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertFalse(replacement.exists())
        self.assertTrue(pending.is_file())
        self.assertEqual(pending.read_bytes(), expected)
        self.assertIn('PENDING_CHANGED', (self.data / 'update.log').read_text())
        self.compile()
        self.fake_healthy()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertEqual(self.state()['previous'], '1.1')
        self.assertFalse(pending.exists())

    def test_pending_cleanup_recovers_interruption_after_state_commit(self):
        self.run_update()
        pending = self.data / 'updates/pending/disc-spotify-update.dspu'
        shutil.copy2(self.bundle(), pending)
        self.source.unlink()
        saved = pending.read_bytes()
        self.assertTrue(self.run_update())
        self.assertFalse(pending.exists())
        # Reconstruct loss after pointer commit but before unlink. Cleanup
        # recognizes the signed metadata independently of the retry record.
        pending.write_bytes(saved)
        self.assertTrue(self.run_update())
        self.assertFalse(pending.exists())
        self.fake_healthy()
        shutil.copy2(self.bundle('1.2', 2), pending)
        self.source.unlink()
        self.compile(stage_fault=True)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertTrue(pending.exists())  # A rejected new download is retained.

    def test_short_metadata_length_is_a_final_rejection(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.source.write_bytes(b'DSPU0001' + struct.pack('>II', 2047, 128))
        for _ in range(3):
            self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual((self.data / 'update.log').read_text().count('LENGTH_REJECTED'), 1)
        self.assertEqual(self.attempt()['tries'], '1')
        self.assertEqual(self.attempt()['final'], '1')
        self.assertEqual((self.data / 'update.log').read_text().count('ALREADY_ATTEMPTED'), 2)

    def test_attempt_identity_changes_with_base_epoch_and_trust_contents(self):
        key = self.root / 'etc/disc-spotify-update/keys/test.pem'
        key.write_bytes((ROOT / 'firmware/update/keys/development.pem').read_bytes())
        # Isolate identity bookkeeping from host OpenSSL's version-specific
        # mismatch spelling; the stock binary is checked separately below.
        verifier = self.root / 'verifier'
        verifier.write_text('#!/bin/sh\nprintf "Verification Failure\\n"\nexit 1\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier)
        self.bundle(epoch=2)
        self.assertEqual(self.run_update(), '')
        first = self.attempt()
        self.assertEqual(first['final'], '1')
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt(), first)
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())
        (key.parent.parent / 'base-epoch').write_text('1\n')
        self.assertEqual(self.run_update(), '')
        second = self.attempt()
        self.assertNotEqual(first['identity'], second['identity'])
        self.assertEqual((second['tries'], second['final']), ('1', '1'))
        key.write_bytes(self.public.read_bytes())  # Same path, different trust root.
        self.compile()
        self.assertTrue(self.run_update())
        third = self.attempt()
        self.assertNotEqual(second['identity'], third['identity'])
        self.assertEqual((third['tries'], third['final']), ('1', '0'))
        self.assertEqual(self.state()['highest'], '2')

    def test_verifier_execution_errors_are_bounded_and_recoverable(self):
        verifier = self.root / 'verifier'
        self.bundle()
        for body in ('exit 2', 'kill -ALRM $$', 'exec /no/such/verifier'):
            with self.subTest(body=body):
                verifier.write_text('#!/bin/sh\n' + body + '\n')
                verifier.chmod(0o700)
                self.compile(verifier=verifier)
                self.assertEqual(self.run_update(), '')
                self.assertEqual(self.attempt()['final'], '0')
        self.assertEqual(self.attempt()['tries'], '3')
        self.compile()
        self.assertEqual(self.run_update(), '')
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())
        self.bundle()  # Explicit replacement resets the exhausted budget.
        verifier.unlink()
        self.compile(verifier=verifier)  # execve itself fails, rather than a shell.
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '0')
        self.compile()
        self.assertTrue(self.run_update())  # Same source recovers on boot two.

    def test_fork_enomem_is_an_execution_error(self):
        harness = self.root / 'fork-failure.c'
        harness.write_text('#define _GNU_SOURCE\n#include <unistd.h>\n'
                           '#define fork failed_fork\n#define main updater_main\n'
                           '#include "' + str(ROOT / 'firmware/update/updater.c') + '"\n'
                           '#undef main\n#undef fork\n'
                           'pid_t failed_fork(void) {errno=ENOMEM;return -1;}\n'
                           'int main(void) {char *args[]={"/unused",NULL};'
                           'return run(args,NULL,0)==RUN_ERROR && errno==ENOMEM ? 0 : 1;}\n')
        # Declare before replacing fork in the updater; the system header has
        # already been read and its include guard prevents a second declaration.
        text = harness.read_text().replace('#define fork failed_fork', 'pid_t failed_fork(void);\n#define fork failed_fork')
        harness.write_text(text)
        self.compile(source=harness)
        self.run_update()

    def test_staged_manifest_metadata_io_is_not_a_final_verdict(self):
        self.bundle()
        harness = self.root / 'metadata-failure.c'
        harness.write_text('#define _GNU_SOURCE\n#include <sys/stat.h>\n'
                           'int failed_lstat(const char *,struct stat *);\n'
                           '#define lstat failed_lstat\n'
                           '#include "' + str(ROOT / 'firmware/update/updater.c') + '"\n'
                           '#undef lstat\n'
                           'int failed_lstat(const char *p,struct stat *s) {'
                           'if(!strcmp(p,STAGE "/manifest")){errno=EIO;return -1;}'
                           'return lstat(p,s);}\n')
        self.compile(source=harness)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '0')
        self.assertIn('STAGING_IO_FAILED', (self.data / 'update.log').read_text())
        harness.write_text(harness.read_text().replace('STAGE "/manifest"', 'DATA "/attempted-external"'))
        self.compile(source=harness)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['tries'], '1')  # Unreadable ledger is never reset.
        self.compile()
        self.assertTrue(self.run_update())

    def test_one_transient_key_verifier_prevents_a_final_rejection(self):
        self.bundle()
        keys = self.root / 'etc/disc-spotify-update/keys'
        (keys / 'other.pem').write_bytes((ROOT / 'firmware/update/keys/development.pem').read_bytes())
        verifier = self.root / 'verifier'
        openssl = os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))
        verifier.write_text('#!/bin/sh\ncase "$*" in *"/test.pem"*) exit 2;; esac\n'
                            + 'exec ' + shlex.quote(openssl) + ' "$@"\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '0')
        self.compile()
        self.assertTrue(self.run_update())

    def test_trust_digest_failures_have_a_bounded_budget(self):
        self.bundle()
        hasher = self.root / 'hasher'
        calls = self.root / 'hash-calls'
        hasher.write_text('#!/bin/sh\nprintf ".\\n" >> ' + shlex.quote(str(calls)) + '\nexit 2\n')
        hasher.chmod(0o700)
        self.compile(hasher=hasher)
        for _ in range(5):
            self.assertEqual(self.run_update(), '')
        self.assertEqual(len(calls.read_text().splitlines()), 3)
        self.assertEqual((self.data / 'update.log').read_text().count('TRUST_DIGEST_FAILED'), 3)
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())
        self.compile()
        self.assertEqual(self.run_update(), '')
        key = self.root / 'etc/disc-spotify-update/keys/test.pem'
        key.write_bytes(key.read_bytes())  # Changed trust metadata unlocks digest recomputation.
        self.assertTrue(self.run_update())

    def test_verifier_exit_one_without_exact_failure_output_is_transient(self):
        verifier = self.root / 'verifier'
        for output in ('', 'Verification Failure', 'Verification Failure\nextra',
                       'prefix Verification Failure\n', 'x' * 512, 'Verification Failure\0\n'):
            with self.subTest(output=output):
                self.bundle()
                # printf format is fixed; escape the data including NUL.
                escaped = output.replace('\\', '\\\\').replace('\n', '\\n').replace('\0', '\\000')
                verifier.write_text('#!/bin/sh\nprintf ' + shlex.quote(escaped) + '\nexit 1\n')
                verifier.chmod(0o700)
                self.compile(verifier=verifier)
                self.assertEqual(self.run_update(), '')
                self.assertEqual(self.attempt()['final'], '0')
                self.compile()
                self.assertTrue(self.run_update())
                # Reset the accepted set/state for the next subtest.
                self.source.unlink()
                shutil.rmtree(self.data)

    def test_real_openssl_verification_failure_classification(self):
        data = self.bundle().read_bytes()
        ml, sl = struct.unpack('>II', data[8:16])
        manifest = data[16:16 + ml].replace(b'version=1.1', b'version=1.9')
        man, sig = self.root / 'manifest', self.root / 'signature'
        man.write_bytes(manifest)
        sig.write_bytes(data[16 + ml:16 + ml + sl])
        openssl = os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))
        result = subprocess.run([openssl, 'dgst', '-sha256', '-verify', str(self.public),
                                 '-signature', str(sig), str(man)], capture_output=True)
        self.assertEqual(result.returncode, 1)
        if os.environ.get('DISC_TEST_QEMU'):
            self.assertEqual(result.stdout, b'Verification Failure\n')
        exact = result.stdout == b'Verification Failure\n'
        self.source.write_bytes(data[:16] + manifest + data[16 + ml:])
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '1' if exact else '0')
        self.assertIn('AUTH_REJECTED' if exact else 'VERIFIER_FAILED', (self.data / 'update.log').read_text())

    def test_real_openssl_key_load_failure_is_transient(self):
        self.bundle()
        key = self.root / 'etc/disc-spotify-update/keys/test.pem'
        key.write_text('invalid public key\n')
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '0')
        self.assertIn('VERIFIER_FAILED', (self.data / 'update.log').read_text())
        key.write_bytes(self.public.read_bytes())
        self.assertTrue(self.run_update())

    def test_card_attempt_identity_survives_recreated_inode(self):
        self.source.write_bytes(b'invalid bundle contents')
        self.run_update()
        first = self.attempt()
        self.assertEqual(first['final'], '1')
        st = self.source.stat()
        replacement = self.source.with_suffix('.replacement')
        replacement.write_bytes(self.source.read_bytes())
        os.utime(replacement, ns=(st.st_atime_ns, st.st_mtime_ns))
        self.assertNotEqual(replacement.stat().st_ino, st.st_ino)
        replacement.replace(self.source)
        self.run_update()
        self.assertEqual(self.attempt(), first)
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())

    def test_card_attempt_identity_samples_head_and_tail_with_fixed_metadata(self):
        original = b'x' * 200_000
        self.source.write_bytes(original)
        self.run_update()
        prior = self.attempt()
        st = self.source.stat()
        for index in (100, len(original) - 100):
            data = bytearray(original)
            data[index] = ord('y')
            self.source.write_bytes(data)
            os.utime(self.source, ns=(st.st_atime_ns, st.st_mtime_ns))
            self.run_update()
            current = self.attempt()
            self.assertNotEqual(current['identity'], prior['identity'])
            self.assertEqual(current['tries'], '1')
            prior = current

    def test_final_record_trust_recheck_does_not_rewrite_trust_budget(self):
        self.source.write_bytes(b'invalid bundle contents')
        self.run_update()
        first = self.attempt()
        harness = self.root / 'no-trust-writes.c'
        source = (ROOT / 'firmware/update/updater.c').read_text()
        source = source.replace('static int try_atomic_text(const char *p, const char *text, const char *parent) {',
                                'static int try_atomic_text(const char *p, const char *text, const char *parent) {'
                                'if(strstr(p,"-trust"))return 0;')
        harness.write_text(source)
        self.compile(source=harness)
        for _ in range(3):
            self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt(), first)
        log = (self.data / 'update.log').read_text()
        self.assertEqual(log.count('ALREADY_ATTEMPTED'), 3)
        self.assertNotIn('ATTEMPT_RECORD_FAILED', log)

    def test_verifier_exit_one_persists_a_final_verdict(self):
        self.bundle()
        verifier = self.root / 'verifier'
        verifier.write_text('#!/bin/sh\nprintf \"Verification Failure\\n\"\nexit 1\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier)
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['final'], '1')
        self.compile()
        self.assertEqual(self.run_update(), '')
        self.assertEqual(self.attempt()['tries'], '1')
        self.assertIn('ALREADY_ATTEMPTED', (self.data / 'update.log').read_text())

    def test_verification_rollback_preserves_confirmed_set_for_this_boot(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        verifier = self.root / 'verifier'
        openssl = os.environ.get('DISC_TEST_OPENSSL', shutil.which('openssl'))
        verifier.write_text('#!/bin/sh\ncase "$*" in *"/app/1.2/manifest"*) exit 2;; esac\n'
                            + 'exec ' + shlex.quote(openssl) + ' "$@"\n')
        verifier.chmod(0o700)
        self.compile(verifier=verifier)
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.1')))
        self.assertEqual(self.state()['highest'], '2')
        self.assertTrue((self.data / 'app/1.2/mq_ui').exists())
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())
        self.assertEqual(self.state()['version'], '1.2')
        self.compile()
        self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
        self.assertTrue((self.data / 'app/1.1/mq_ui').exists())

    def test_confirmed_hash_execution_errors_preserve_both_sets_across_next_boot(self):
        self.bundle()
        self.run_update()
        self.fake_healthy()
        self.bundle('1.2', 2)
        self.run_update()
        self.fake_healthy()
        durable = (self.data / 'active').read_bytes()
        hasher = self.root / 'hasher'
        sha = os.environ.get('DISC_TEST_SHA256SUM', shutil.which('sha256sum'))
        for failure, fallback in [('exit 2', ''),
                                  ('case "$*" in *"/app/1.2/"*) exit 2;; esac', '1.1')]:
            with self.subTest(failure=failure):
                hasher.write_text('#!/bin/sh\n' + failure + '\nexec ' + shlex.quote(sha) + ' "$@"\n')
                hasher.chmod(0o700)
                self.compile(hasher=hasher)
                pin = self.run_update()
                self.assertTrue(pin.startswith(str(self.data / 'app' / fallback)) if fallback else pin == '')
                self.assertEqual((self.data / 'active').read_bytes(), durable)
                self.compile()
                self.assertTrue(self.run_update().startswith(str(self.data / 'app/1.2')))
                self.assertEqual((self.data / 'active').read_bytes(), durable)
                for version in ('1.1', '1.2'):
                    self.assertTrue((self.data / 'app' / version / 'mq_ui').exists())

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
        # Model three interrupted publications exhausting the retry budget.
        # The sender can replace the source to retry; baseline stays bootable.
        (self.data / 'active').unlink()
        attempted = self.data / 'attempted-external'
        attempted.write_text(attempted.read_text().replace('tries=1', 'tries=3'))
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
