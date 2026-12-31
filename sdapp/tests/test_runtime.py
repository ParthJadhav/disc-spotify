"""Linux host fixtures. No device nodes, network, Spotify account or firmware."""
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import unittest

APP = Path(__file__).resolve().parents[1]


def compile_program(target, *sources):
    subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', *sources, '-o', target], check=True)


@unittest.skipUnless(sys.platform == 'linux', 'requires Linux peer credentials and prctl')
class Runtime(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run = self.root / 'run'
        self.data = self.root / 'data'

    def test_real_output_with_stub_dac(self):
        binary = self.root / "output"
        compile_program(binary, '-I', APP / 'tests', '-DVOLUME_PATH="volume"',
                        APP / "output.c", APP / "tests/test_output.c")
        subprocess.run([binary], cwd=self.root, check=True, timeout=3)


    def helper(self):
        fake = self.root / 'fake.c'
        fake.write_text("""
#include <stdint.h>
int output_start(void) { return 0; }
int output_write(const int16_t *pcm, unsigned frames) {
    return frames != 2 || pcm[0] != -100 || pcm[3] != 32000;
}
int output_flush(void) { return 0; }
int output_stop(int drain) { (void)drain; return 0; }
""")
        path = self.root / 'audio.sock'
        binary = self.root / 'audio'
        compile_program(binary, APP / 'audio.c', fake)
        child = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(child.stdout.close)
        self.addCleanup(child.wait, 3)
        self.addCleanup(child.kill)
        name = os.fsencode(path)
        child.stdin.write(struct.pack('>4sB3xIIQIIIH2x', b'DABR', 1, os.getpid(), os.geteuid(),
                                      1, 5000, 5000, 3, len(name)) + b'abc' + name)
        child.stdin.close()
        self.assertEqual(json.loads(child.stdout.readline())['state'], 1)
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        return child, path

    def connect(self, path):
        client = socket.socket(socket.AF_UNIX)
        self.addCleanup(client.close)
        client.settimeout(2)
        client.connect(str(path))
        return client

    def test_pcm_seek_stop_reuse_and_shutdown(self):
        child, path = self.helper()
        for _ in range(2):
            with self.connect(path) as client:
                for op, body in [(1, struct.pack('<IHH', 44100, 2, 1)),
                                 (2, struct.pack('<hhhh', -100, 0, 0, 32000)), (3, b''), (4, b'')]:
                    client.sendall(struct.pack('<4sBB2xI', b'DSCP', 2, op, len(body)) + body)
                    self.assertEqual(client.recv(12, socket.MSG_WAITALL),
                                     struct.pack('<4sBB2xI', b'DSCP', 2, op | 128, 0))
        child.terminate()
        self.assertEqual(child.wait(3), 0)
        self.assertTrue(json.loads(child.stdout.readline())['cleanup_confirmed'])
        self.assertFalse(path.exists())

    def test_malformed_start_never_acknowledged(self):
        child, path = self.helper()
        client = self.connect(path)
        client.sendall(struct.pack('<4sBB2xI', b'DSCP', 2, 1, 4097))
        self.assertEqual(client.recv(1), b'')
        self.assertNotEqual(child.wait(3), 0)
        self.assertFalse(path.exists())

    def launcher(self):
        manifest = json.loads((APP / 'manifest.json').read_text())
        self.assertEqual(manifest['schema_version'], 1)
        self.assertEqual(manifest['audio_mode'], 'self')
        launcher = self.root / manifest['executable']
        compile_program(launcher, f'-DAPP_RUN="{self.run}"', f'-DAPP_DATA="{self.data}"',
                        '-DWIFI_START="/nonexistent"', APP / 'launcher.c')
        for name in ('libdisc_hw.so.1', 'libtinyalsa.so.1', 'disc-audio'):
            (self.root / name).write_text('fixture')
        return launcher

    def test_exit_reaps_service_and_keeps_private_state_off_card(self):
        launcher = self.launcher()
        for name, body in {
            'disc-resident-service': """
test "$1" = --resident-service && test "$2" = --manage-audio-helper && test "$3" = --audio-helper || exit 3
test -x "$4" && test "$(stat -c %a "$4")" = 700 || exit 4
trap 'echo stopped > retired;exit 0' TERM
touch ready
while :; do sleep 0.05; done
""",
            'riffnook-ui': 'while [ ! -e ready ]; do sleep 0.05; done',
        }.items():
            tool = self.root / name
            tool.write_text('#!/bin/sh\n' + body)
            tool.chmod(0o755)
        subprocess.run([launcher], cwd='/', check=True, timeout=8)
        self.assertTrue((self.root / 'retired').exists())
        self.assertEqual((self.data / 'vault').stat().st_mode & 0o777, 0o700)
        self.assertEqual(sorted(p.name for p in self.run.iterdir()), ['sd.lock'])

    def test_refuse_symlink_state(self):
        launcher = self.launcher()
        self.data.symlink_to(self.root)
        self.assertNotEqual(subprocess.run([launcher], timeout=3).returncode, 0)
        self.assertFalse((self.root / 'vault').exists())
