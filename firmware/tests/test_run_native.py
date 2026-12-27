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
    echo launch >>calls
    mkdir -p proc/421/fd
    ln -s "$d/disc-resident-service" proc/421/exe
    case "$MODE" in
        unpublished) return 0;;
        exit) echo 1 >"$d/native.exit"; rm -rf proc/421;;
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
fi
'''


class NativeSwap(unittest.TestCase):
    def invoke(self, mode, *, watching=True, installed=True):
        with tempfile.TemporaryDirectory(dir='/tmp') as temporary:
            root = Path(temporary)
            stage = root/'tmp/disc-dev/current'
            run = root/'run/disc-spotify'
            data = root/'usr/data/disc-spotify'
            for path in [stage, run, data, root/'proc/net', root/'dev/mqueue', root/'etc/init.d']:
                path.mkdir(mode=0o700, parents=True)
            init = root/'etc/init.d/S99disc_spotify'
            init.write_text(INIT)
            init.chmod(0o700)
            if watching:
                (run/'native.watch').touch()
            if mode in ('staged', 'bound', 'wrong_pid'):
                prior = root/'tmp/disc-dev/prior'
                prior.mkdir()
                (prior/'disc-resident-service').touch()
                (prior/'native.pid').write_text('422' if mode == 'wrong_pid' else '420')
                old = root/'proc/420'
                old.mkdir()
                (old/'exe').symlink_to(prior/'disc-resident-service')
                (run/'native.stop').touch()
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
                (old/'exe').symlink_to('/opt/diskos/bin/disc-resident-service')
            (root/'proc/mounts').write_text(f'tmpfs {root}/run tmpfs rw 0 0\nmqueue {root}/dev/mqueue mqueue rw 0 0\n')
            catalog = data/'catalog.sock'
            # Linux MIPS assigns stream=2 and datagram=1, unlike the test host.
            kind = '0001' if mode == 'datagram' else '0002'
            (root/'proc/net/unix').write_text(f'0: 2 0 00010000 {kind} 01 888 {catalog}\n')
            for name in ['disc-resident-service', 'disc-audio']:
                (stage/name).write_bytes(b'fixture')
            digest = hashlib.sha256(b'fixture').hexdigest()
            shell = REMOTE
            if mode == 'bad_transfer':
                digest = '0' * 64
            for prefix in ['/tmp/disc-dev', '/usr/data', '/etc/init.d', '/dev/mqueue', '/proc', '/run']:
                shell = shell.replace(prefix, str(root)+prefix)
            with socket.socket(socket.AF_UNIX) as sock:
                sock.bind(str(catalog))
                result = subprocess.run(['/bin/sh', '-s', '--', stage, digest, digest],
                                        cwd=root, text=True, input=STUB+shell, capture_output=True,
                                        env=dict(os.environ, MODE=mode), timeout=6)
            if mode == 'staged':
                self.assertFalse(prior.exists())
            if mode == 'bound':
                self.assertTrue(helper.exists())
                self.assertFalse((prior/'disc-resident-service').exists())
            if result.returncode != 0:
                self.assertEqual(stage.exists(), mode == 'unpublished', result)
            return result, (root/'calls').read_text().splitlines() if (root/'calls').exists() else []

    def test_installed_service_and_watcher_between_restarts_use_init(self):
        for installed in [True, False]:
            result, calls = self.invoke('ok', installed=installed)
            self.assertEqual(result.returncode, 0, result)
            self.assertEqual(calls, ['init stop', 'launch'])
            self.assertIn('started native pid=421', result.stdout)

    def test_bad_transfer_is_rejected_before_shutdown(self):
        result, calls = self.invoke('bad_transfer')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])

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
