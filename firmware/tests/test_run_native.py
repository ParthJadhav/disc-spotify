"""Exercise the remote shell with synthetic procfs, init and launch commands."""
import hashlib
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / 'tools/device/run-native.sh'
REMOTE = SCRIPT.read_text().split("<<'REMOTE'\n", 1)[1].split('\nREMOTE\n', 1)[0]
STUB = r'''
kill() {
    echo "signal $*" >>calls
    rm -rf "proc/$2"
}
sleep() { command sleep 0.01; }
free() { :; }
# macOS adds an xattr marker where BusyBox prints just the mode.
ls() { command ls "$@" | sed 's/^drwx------@/drwx------/'; }
setsid() {
    if [ "$MODE" = service ]; then echo "helper $6" >>calls; fi
    echo launch >>calls
    mkdir -p proc/421/fd
    ln -s "$d/disc-resident-service" proc/421/exe
    case "$MODE" in
        unpublished) return 0;;
        exit|second_exit) echo 1 >"$d/native.exit"; rm -rf proc/421;;
        other) ln -s 'socket:[777]' proc/421/fd/4;;
        *) ln -s 'socket:[888]' proc/421/fd/4;;
    esac
    echo 421 >"$d/native.pid"
}
'''
INIT = '''#!/bin/sh
echo "init $1" >>calls
if [ "$1" = stop ]; then
    [ "$MODE" != refused ] || exit 1
    touch run/disc-spotify/native.stop
    rm -rf proc/420
else
    [ "$DISC_SPOTIFY_START" = ui ] && [ ! -d tmp/disc-dev/current ] || echo premature_restore >>calls
    if [ "$MODE" = disabled ]; then echo DISABLED; exit 0; fi
    rm -f run/disc-spotify/native.stop
    mkdir -p proc/422/fd
    ln -s "$PWD/opt/diskos/bin/disc-resident-service" proc/422/exe
    echo 422 >run/disc-spotify/native.pid
    inode=$(ls -diL proc/422/exe | awk '{print $1}')
    echo "422 900 $inode" >run/disc-spotify/native.owner
    echo '422 (resident service) S 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 900' >proc/422/stat
    if [ "$MODE" = stale_owner ]; then echo "422 899 $inode" >run/disc-spotify/native.owner; fi
    if [ "$MODE" = stale_inode ]; then echo '422 900 0' >run/disc-spotify/native.owner; fi
    [ "$MODE" = no_listener ] || ln -s 'socket:[888]' proc/422/fd/5
fi
'''


class Upload(unittest.TestCase):
    def invoke(self, mode):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ssh = root / 'ssh'
            ssh.write_text(r'''#!/bin/sh
case "$*" in
    *"rm /tmp/disc-dev/.upload"*) echo unlock >>calls;;
    *"command -v gunzip"*) [ "$UPLOAD_CASE" != plain ];;
    *"gunzip -c > "*)
        echo compressed >>calls
        [ "$UPLOAD_CASE" != interrupted ] || exit 1
        gunzip -c >>received;;
    *"cat > "*) echo plain >>calls; cat >>received;;
    *"mkdir /tmp/disc-dev/"*) echo create >>calls;;
    *"rm -rf "*) echo discard >>calls;;
    *"rmdir /tmp/disc-dev/"*) echo unlock >>calls;;
    *"sh -s -- "*) cat >/dev/null; echo "$*" | awk '{print $(NF-2)}' >>calls;;
    *"sh -s") cat >/dev/null;;
    *) exit 9;;
esac
''')
            ssh.chmod(0o700)
            payload = b'test\x00' * 24000
            (root/'native').write_bytes(payload)
            (root/'helper').write_bytes(b'helper')
            args = ['--restore', 'test'] if mode == 'restore' else ['test', 'native', 'helper']
            boot = '-'
            if mode == 'service':
                boot = '3' * 64
                args = ['--installed-helper', '2' * 64, 'trial_' + '1' * 16, 'native']
                (root/'helper').unlink()
            if mode in ('trial', 'active', 'service'):
                args = ['--from-idle', '1' * 64, *args]
                probe = root/'python3'
                probe.write_text('''#!/bin/sh
case "$*" in *"check_player.py idle 3") echo idle >>calls;; *) exit 9;; esac
[ "$UPLOAD_CASE" != active ]
''')
                probe.chmod(0o700)
            result = subprocess.run(['bash', SCRIPT, *args], cwd=root, capture_output=True,
                                    env=dict(os.environ, UPLOAD_CASE=mode, DISC_CONTROL='/tmp/test',
                                             DISC_TRIAL_BOOT=boot,
                                             DISC_HOST='root@fixture', PATH=directory + ':' + os.environ['PATH']),
                                    timeout=6)
            self.assertEqual(result.returncode == 0, mode not in ('interrupted', 'active'), result)
            if mode in ('compressed', 'plain'):
                self.assertEqual((root/'received').read_bytes(), payload + b'helper')
            if mode == 'service':
                self.assertEqual((root/'received').read_bytes(), payload)
            return (root/'calls').read_text().splitlines()

    def test_only_uploads_for_run_and_discards_a_partial_transfer(self):
        for mode in ('compressed', 'plain'):
            with self.subTest(mode=mode):
                self.assertEqual(self.invoke(mode), ['create', mode, mode, 'run', 'unlock'])
        self.assertEqual(self.invoke('interrupted'), ['create', 'compressed', 'discard', 'unlock'])
        self.assertEqual(self.invoke('restore'), ['restore', 'unlock'])

    def test_trial_rechecks_idle_between_upload_and_ownership_change(self):
        sent = ['create', 'compressed', 'compressed', 'idle']
        self.assertEqual(self.invoke('trial'), sent + ['run', 'unlock'])
        self.assertEqual(self.invoke('active'), sent + ['discard', 'unlock'])
        self.assertEqual(self.invoke('service'), ['create', 'compressed', 'idle', 'service', 'unlock'])

    def test_trial_needs_both_decompressed_capacity_and_memory_headroom(self):
        check = SCRIPT.read_text().split("<<'SPACE'\n", 1)[1].split("\nSPACE\n", 1)[0]
        check = check.replace("/proc/mounts", "mounts").replace("/proc/meminfo", "memory")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'mounts').write_text("tmpfs /tmp tmpfs rw 0 0\n")
            (root/'foreign').write_bytes(b"other stage")
            for available, space, allowed in [(32000, 26000, False), (40000, 14000, False),
                                               (40000, 26000, True)]:
                (root/'memory').write_text(f"MemAvailable: {available} kB\n")
                setup = 'need=12500\ndf() { echo fs; echo tmpfs size used ' + str(space) + '; }\n'
                result = subprocess.run(["sh"], text=True, input=setup + check,
                                        cwd=root, capture_output=True, timeout=2)
                self.assertEqual(result.returncode == 0, allowed, result)
                self.assertEqual((root/'foreign').read_bytes(), b"other stage")


class NativeSwap(unittest.TestCase):
    def invoke(self, mode, *, watching=True, installed=True, restore=None, inherited=False, expected="-"):
        with tempfile.TemporaryDirectory(dir='/tmp') as temporary:
            root = Path(temporary).resolve()
            stage = root/'tmp/disc-dev/current'
            run = root/'run/disc-spotify'
            data = root/'usr/data/disc-spotify'
            for path in [stage, run, data, root/'proc/net', root/'dev/mqueue', root/'etc/init.d']:
                path.mkdir(mode=0o700, parents=True)
            init = root/'etc/init.d/S99disc_spotify'
            init.write_text(INIT)
            init.chmod(0o700)
            binaries = root/'opt/diskos/bin'
            binaries.mkdir(parents=True)
            selector = binaries/'diskos-selected'
            selector.write_text('#!/bin/sh\n[ "$MODE" != unselected ]\n')
            selector.chmod(0o700)
            if mode != 'not_ready':
                (root/'tmp/.diskos_ready').touch()
            (root/'tmp/disc-spotify-app').symlink_to(binaries if mode != 'updated' else data)
            (binaries/'disc-resident-service').touch(mode=0o700)
            if watching:
                (run/'native.watch').touch()
            if mode in ('staged', 'bound', 'wrong_pid', 'second_exit', 'disabled',
                        'no_listener', 'stale_owner', 'stale_inode', 'unselected', 'not_ready', 'updated'):
                prior = root/'tmp/disc-dev/prior'
                prior.mkdir()
                (prior/'disc-resident-service').touch()
                (prior/'native.pid').write_text('422' if mode == 'wrong_pid' else '420')
                old = root/'proc/420'
                old.mkdir()
                (old/'exe').symlink_to(prior/'disc-resident-service')
                (run/'native.stop').touch()
                if inherited:
                    (prior/'restore-init').touch()
                if mode == 'bound':
                    ui = root/'proc/419'
                    ui.mkdir()
                    (ui/'exe').symlink_to(root/'usr/data/mq_ui')
                    helper = prior/'disc-audio'
                    helper.touch()
                    (ui/'environ').write_bytes(f'DISC_AUDIO_HELPER_PATH={helper}\0'.encode())
            elif installed:
                old = root/'proc/420'
                old.mkdir()
                (old/'exe').symlink_to(binaries/'disc-resident-service')
                if expected != "-":
                    (old/'fd').mkdir()
                    (old/'fd/3').symlink_to("socket:[888]")
                    (old/'stat').write_text("420 (native) S " + "0 " * 18 + "700\n")
                    (run/'native.pid').write_text("420\n")
                    (run/'native.owner').write_text(f"420 700 {(old/'exe').stat().st_ino}\n")
            (root/'proc/mounts').write_text(f'tmpfs {root}/run tmpfs rw 0 0\nmqueue {root}/dev/mqueue mqueue rw 0 0\n')
            catalog = data/'catalog.sock'
            # Linux MIPS assigns stream=2 and datagram=1, unlike the test host.
            kind = '0001' if mode == 'datagram' else '0002'
            (root/'proc/net/unix').write_text(f'0: 2 0 00010000 {kind} 01 888 {catalog}\n')
            if restore:
                stage.rmdir()
                stage = stage.parent / restore
            else:
                for name in ['disc-resident-service', 'disc-audio']:
                    (stage/name).write_bytes(b'fixture')
            digest = hashlib.sha256(b'fixture').hexdigest()
            shell = REMOTE
            service = mode in ('service', 'wrong_helper', 'wrong_binding', 'absent_ui',
                               'orphan_helper', 'absent_helper')
            trial = '-'
            if service:
                (stage/'disc-audio').unlink()
                (binaries/'disc-audio').write_bytes(b'wrong' if mode == 'wrong_helper' else b'fixture')
                (binaries/'disc-audio').chmod(0o755)
                if mode != 'absent_helper':
                    child = root/'proc/423'
                    child.mkdir()
                    (child/'exe').symlink_to(binaries/'disc-audio')
                    (child/'cmdline').write_bytes(b'disc-audio\0')
                    parent = 1 if mode == 'orphan_helper' else 420
                    (child/'stat').write_text(f'423 (disc-audio) S {parent}\n')
                publisher = root/'proc/424'
                publisher.mkdir()
                (publisher/'exe').symlink_to(binaries/'disc-audio')
                (publisher/'cmdline').write_bytes(b'disc-audio\0--dacp-publish\0')
                (root/'usr/data/mq_ui').touch()
                if mode != 'absent_ui':
                    ui = root/'proc/419'
                    ui.mkdir()
                    (ui/'exe').symlink_to(root/'usr/data/mq_ui')
                    alias = root/'tmp/disc-spotify-app'
                    path = stage if mode == 'wrong_binding' else alias
                    (ui/'environ').write_bytes((f'DISC_AUDIO_HELPER_PATH={path}/disc-audio\0'
                                                f'DISC_SPOTIFY_ARTDEC_PATH={alias}/diskos-artdec\0').encode())
                trial = digest
                (stage/'trial').write_text(trial + '\n')
                (stage.parent/'.upload').write_text(str(stage) + '\n')
                (root/'proc/sys/kernel/random').mkdir(parents=True)
                (root/'proc/sys/kernel/random/boot_id').write_bytes(b'fixture')
                shell = 'flock() { :; }\n' + shell
            if mode == 'bad_transfer':
                digest = '0' * 64
            for prefix in ['/tmp/disc-dev', '/tmp/disc-spotify-app', '/tmp/.diskos_ready', '/opt/diskos/bin',
                           '/usr/data', '/etc/init.d', '/dev/mqueue', '/proc', '/run']:
                shell = shell.replace(prefix, str(root)+prefix)
            with socket.socket(socket.AF_UNIX) as sock:
                sock.bind(str(catalog))
                result = subprocess.run(['/bin/sh', '-s', '--', stage, digest, digest,
                                         'restore' if restore else 'service' if service else 'run', expected, trial],
                                        cwd=root, text=True, input=STUB+shell, capture_output=True,
                                        env=dict(os.environ, MODE=mode), timeout=6)
            if mode == 'staged' and result.returncode == 0:
                self.assertFalse(prior.exists())
            if mode == 'bound':
                self.assertTrue(helper.exists())
                self.assertFalse((prior/'disc-resident-service').exists())
            if restore and result.returncode != 0 and mode in ('staged', 'wrong_pid', 'unselected', 'not_ready', 'updated'):
                self.assertTrue((prior/'disc-resident-service').exists())
            elif not restore and result.returncode != 0:
                self.assertEqual(stage.exists(), service or mode == 'unpublished', result)
            if service:
                self.assertFalse((stage/'disc-audio').exists())
                self.assertEqual((binaries/'disc-audio').stat().st_mode & 0o777, 0o755)
                if result.returncode == 0:
                    self.assertIn(f'helper {binaries}/disc-audio', (root/'calls').read_text().splitlines())
            if not restore and result.returncode == 0:
                self.assertEqual((stage/'restore-init').exists(),
                                 inherited if mode in ('bound', 'staged') else installed or watching)
            return result, (root/'calls').read_text().splitlines() if (root/'calls').exists() else []

    def test_installed_service_and_watcher_between_restarts_use_init(self):
        for installed in [True, False]:
            result, calls = self.invoke('ok', installed=installed)
            self.assertEqual(result.returncode, 0, result)
            self.assertEqual(calls, ['init stop', 'launch'])
            self.assertIn('started native pid=421', result.stdout)

    def test_service_trial_pins_the_helper_and_live_ui_before_stopping_init(self):
        expected = hashlib.sha256(b"").hexdigest()
        for mode in ('wrong_helper', 'wrong_binding', 'absent_ui', 'orphan_helper', 'absent_helper'):
            result, calls = self.invoke(mode, expected=expected)
            self.assertNotEqual(result.returncode, 0, result)
            self.assertEqual(calls, [])
        result, calls = self.invoke('service', expected=expected)
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(calls[0], 'init stop')
        self.assertEqual(calls[-1], 'launch')

    def test_trial_requires_exact_installed_owner_after_upload(self):
        digest = hashlib.sha256(b"").hexdigest()
        for installed, expected in ((False, digest), (True, "0" * 64)):
            result, calls = self.invoke("ok", installed=installed, expected=expected)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(calls)
        result, calls = self.invoke("ok", expected=digest)
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(calls, ["init stop", "launch"])

    def test_bad_transfer_is_rejected_before_shutdown(self):
        result, calls = self.invoke('bad_transfer')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])

    def test_restore_only_retires_the_named_running_stage_and_preserves_ui_binding(self):
        for mode in ('staged', 'bound'):
            with self.subTest(mode=mode):
                result, calls = self.invoke(mode, restore='prior')
                self.assertEqual(result.returncode, 0, result)
                self.assertEqual(calls, ['signal -TERM 420', 'init start'])
        for mode, label in [('staged', 'another'), ('wrong_pid', 'prior'), ('ok', 'prior')]:
            with self.subTest(mode=mode, label=label):
                result, calls = self.invoke(mode, restore=label)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls, [])

    def test_failed_successor_only_restores_init_if_the_original_run_stopped_it(self):
        for inherited in [True, False]:
            with self.subTest(inherited=inherited):
                result, calls = self.invoke('staged', inherited=inherited)
                self.assertEqual(result.returncode, 0, result)
                result, calls = self.invoke('second_exit', inherited=inherited)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('init_restore_failed', result.stdout)
                self.assertEqual(calls, ['signal -TERM 420', 'launch'] + (['init start'] if inherited else []))

    def test_restore_requires_enabled_firmware_and_a_verified_installed_listener(self):
        for mode in ('not_ready', 'unselected', 'updated', 'disabled', 'no_listener', 'stale_owner', 'stale_inode'):
            with self.subTest(mode=mode):
                result, calls = self.invoke(mode, restore='prior')
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('installed service started', result.stdout)
                self.assertEqual(calls, [] if mode in ('not_ready', 'unselected', 'updated')
                                 else ['signal -TERM 420', 'init start'])

    def test_only_stop_a_verified_previous_ram_run(self):
        result, calls = self.invoke('staged')
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(calls, ['signal -TERM 420', 'launch'])
        result, calls = self.invoke('bound')
        self.assertEqual(result.returncode, 0, result)
        self.assertIn('WARNING', result.stdout)
        result, calls = self.invoke('wrong_pid')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])

    def test_stop_refusal_never_signals_or_launches(self):
        result, calls = self.invoke('refused')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, ['init stop'])

    def test_unpublished_live_candidate_blocks_rollback(self):
        result, calls = self.invoke('unpublished')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('candidate_still_active', result.stdout)
        self.assertEqual(calls, ['init stop', 'launch'])

    def test_foreign_listener_does_not_prove_readiness(self):
        for mode in ('other', 'datagram'):
            with self.subTest(mode=mode):
                result, calls = self.invoke(mode)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('started native', result.stdout)
                self.assertEqual(calls, ['init stop', 'launch', 'signal -TERM 421', 'init start'])

    def test_failed_launch_restores_only_a_previously_managed_service(self):
        for watching in [True, False]:
            result, calls = self.invoke('exit', watching=watching, installed=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(calls, ['init stop', 'launch', 'init start'] if watching else ['launch'])
