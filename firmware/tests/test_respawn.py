"""Execute the shipping sh respawn loop against private synthetic children."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SOURCE = (Path(__file__).resolve().parents[1] / 'init/S99disc_spotify').read_text()
SUPERVISE = SOURCE[SOURCE.index('supervise() ('):SOURCE.index('\nsupervise >')]


class Respawn(unittest.TestCase):
    def exercise(self, stop_during_backoff=False):
        with tempfile.TemporaryDirectory(prefix='disc-respawn-') as temporary:
            root = Path(temporary)
            (root / 'uptime').write_text('100.00 0.00\n')
            daemon = root / 'daemon'
            daemon.write_text('#!' + sys.executable + '\n' + r'''
import os,pathlib,signal,sys
root=pathlib.Path(__file__).parent
count=root/'count'; n=int(count.read_text())+1 if count.exists() else 1;count.write_text(str(n))
if n==8:(root/'stop').touch();sys.exit(0)
if n%2:sys.exit(1)
os.kill(os.getpid(),signal.SIGKILL)
''')
            daemon.chmod(0o700)
            bb = root / 'bb'
            bb.write_text('#!' + sys.executable + '\n' + r'''
import pathlib,sys,time
root=pathlib.Path(__file__).parent
assert sys.argv[1:] == ['sleep','1']
with (root/'sleeps').open('a') as f:f.write((root/'count').read_text()+'\n')
if (root/'stop-backoff').exists():(root/'stop').touch()
time.sleep(.005)
''')
            bb.chmod(0o700)
            if stop_during_backoff:
                (root / 'stop-backoff').touch()
            script = root / 'test.sh'
            script.write_text('''#!/bin/sh
RUN=$1; PROC=$RUN; STOP=$RUN/stop; LOCK=$RUN/lock
OWNER=$RUN/owner; PIDFILE=$RUN/pid; SSD=$RUN/daemon; BB=$RUN/bb
ROOT_UID=0; DAEMON=synthetic; HELPER=synthetic
say() { printf '%s\\n' "$1"; }
read_pid() { SNAPSHOT=synthetic; return 0; }
snapshot() { return 0; }
owned() { return 2; }
remove_records() { rm -f "$OWNER" "$PIDFILE"; }
''' + SUPERVISE + '\nsupervise\n')
            result = subprocess.run(['/bin/sh', str(script), str(root)], capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            sleeps = list(map(int, (root / 'sleeps').read_text().splitlines()))
            if stop_during_backoff:
                self.assertEqual((root / 'count').read_text(), '1')
                self.assertEqual(sleeps, [1])
            else:
                self.assertEqual((root / 'count').read_text(), '8')
                self.assertEqual([sleeps.count(n) for n in range(1, 8)], [1, 2, 4, 8, 16, 30, 30])
                self.assertIn(b'NATIVE_EXIT_1', result.stdout)
                self.assertIn(b'NATIVE_EXIT_137', result.stdout)
            self.assertFalse((root / 'lock').exists())

    def test_exit_one_and_kill_respawn_with_capped_backoff(self):
        self.exercise()

    def test_init_stop_marker_during_backoff_prevents_respawn(self):
        self.exercise(stop_during_backoff=True)


if __name__ == '__main__':
    unittest.main()
