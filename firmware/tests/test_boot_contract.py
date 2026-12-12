"""Host-only shell and stock applet contract checks."""
import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SOURCE = (HERE.parent / 'init/S99disc_spotify').read_text()


class BootContract(unittest.TestCase):
    def test_only_stock_applets(self):
        available = set(json.loads((HERE / 'stock-busybox-applets.json').read_text())['applet_names'])
        explicit = set(re.findall(r'"\$BB" ([a-z][a-z0-9-]*)', SOURCE))
        implicit = {'mkdir', 'rmdir', 'printf', 'test', 'start-stop-daemon'}
        self.assertFalse((explicit | implicit) - available)
        self.assertNotIn('stat', explicit)
        subprocess.run(['/bin/sh', '-n', str(HERE.parent / 'init/S99disc_spotify')], check=True)

    def test_log_is_bounded_during_one_long_run(self):
        function = SOURCE[SOURCE.index('bounded_log() {'):SOURCE.index('( exec < "$PIPE"')]
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'native.log'
            script = 'LC_ALL=C; export LC_ALL; LOG="$1"\n' + function + '\nbounded_log\n'
            incoming = ('a' * 100000 + '\n' + ('b' * 1500 + '\n') * 200 + 'last line without newline').encode()
            subprocess.run(['/bin/sh', '-c', script, 'log-test', str(log)], input=incoming, check=True, timeout=10)
            self.assertLessEqual(log.stat().st_size, 65536)
            self.assertTrue(log.read_text().endswith('last line without newline\n'))
            self.assertLessEqual(max(map(len, log.read_text().splitlines())), 2048)

    def test_log_truncates_bytes_and_rotates_on_the_exact_boundary(self):
        function = SOURCE[SOURCE.index('bounded_log() {'):SOURCE.index('( exec < "$PIPE"')]
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'native.log'
            script = 'LC_ALL=C; export LC_ALL; LOG="$1"\n' + function + '\nbounded_log\n'
            # A long line contributes exactly 2049 bytes, including the newline.
            data = b'x' * 2047 + b'\xc3\xa9' * 1000 + b'\n' + (b'z' * 2047 + b'\n') * 30
            data += b' ' * 2046 + b'\n'
            expected = data[:2048] + data[data.index(b'\n'):]
            self.assertEqual(len(expected), 65536)
            for extra in (b'', b'\n', b'  %s\\end  '):
                log.write_bytes(b'')
                subprocess.run(['/bin/sh', '-c', script, 'log-test', str(log)],
                               input=data + extra, check=True, timeout=10)
                self.assertEqual(log.read_bytes(), expected if not extra else extra.rstrip(b'\n') + b'\n')

    def test_log_uses_no_per_line_command_substitution(self):
        function = SOURCE[SOURCE.index('bounded_log() {'):SOURCE.index('( exec < "$PIPE"')]
        self.assertNotRegex(function, r'\$\((?!\()')

    def test_disappearance_during_proc_read_is_retirement(self):
        functions = SOURCE[SOURCE.index('proc_failure() {'):SOURCE.index('snapshot() {')]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            process = root / '42'
            process.mkdir()
            # Metadata lookup observes an owner, then the process retires before
            # the stat read. A real captured QEMU shutdown exposed this race.
            bb = root / 'bb'
            bb.write_text('#!/bin/sh\nrm -rf "$(dirname "$2")"\nexit 1\n')
            bb.chmod(0o700)
            script = ('PROC="$1"; BB="$2"; ROOT_UID=0; PID=42\n'
                      'metadata() { META_UID=0; return 0; }\n' + functions +
                      '\nprocess_start; test "$?" = 2\n')
            subprocess.run(['/bin/sh', '-c', script, 'retire-test', str(root), str(bb)], check=True, timeout=5)

    def test_paths_and_features(self):
        self.assertIn('DISC_SPOTIFY_ART=1', SOURCE)
        self.assertIn('DISC_SPOTIFY_QUEUE=1', SOURCE)
        self.assertIn('unset DISC_PLAYBACK_DIAGNOSTIC', SOURCE)
        self.assertIn('--audio-helper "$HELPER"', SOURCE)
        self.assertNotIn(' -b ', SOURCE.split('"$SSD" -S', 1)[1])


if __name__ == '__main__':
    unittest.main()
