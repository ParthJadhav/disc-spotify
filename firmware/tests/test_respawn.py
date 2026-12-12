"""Execute the shipping sh respawn loop against private synthetic children."""
from pathlib import Path
import subprocess
import os
import signal
import sys
import tempfile
import unittest

SOURCE = (Path(__file__).resolve().parents[1] / 'init/S99disc_spotify').read_text()
SUPERVISE = SOURCE[SOURCE.index('supervise() {'):SOURCE.index('\n( exec > "$PIPE"')]


def function(name, following):
    return SOURCE[SOURCE.index(name + '() {'):SOURCE.index(following + '() {')]


class ControlAndHealth(unittest.TestCase):
    def shell(self, script):
        with tempfile.TemporaryDirectory(prefix='disc-respawn-control-') as temporary:
            return subprocess.run(['/bin/sh', '-c', script, 'fixture', temporary],
                                  capture_output=True, timeout=10)

    def test_health_requires_original_first_launch_identity(self):
        script = function('trial_healthy', 'retired') + r'''
SNAPSHOT='41 100 200'
owned() { SNAPSHOT=$current; return "$result"; }
first=$SNAPSHOT
current=$SNAPSHOT; result=0
trial_healthy "$first" || exit 1
# Same PID after respawn/reuse, and a new PID, both fail the trial.
for current in '41 101 200' '42 100 200' '41 100 201'; do
    trial_healthy "$first" && exit 2
done
current=$first; result=2
trial_healthy "$first" && exit 3
exit 0
'''
        result = self.shell(script)
        self.assertEqual(result.returncode, 0, result.stderr)
        # The only health launch is inside first-owner publication, before any
        # respawn can replace native.owner. No parent poll can adopt a retry.
        self.assertEqual(SOURCE.count('disc-update confirm-trial'), 1)

    def test_actual_supervisor_never_marks_a_respawned_trial_healthy(self):
        # app=False: a baseline image (no trial app selected, APP_DIR empty) never schedules a health verdict.
        for crash, ui, app, sleep_failed in (
            (False, False, True, False), (True, False, True, False), (False, True, True, False),
            (False, False, False, False), (False, False, True, True),
        ):
            with tempfile.TemporaryDirectory(prefix='disc-trial-health-') as temporary:
                root = Path(temporary)
                (root/'uptime').write_text('100.00 0.00\n')
                daemon = root/'daemon'
                daemon.write_text('#!/bin/sh\n' + r'''
root=${0%/*}
n=0; [ ! -f "$root/count" ] || n=$(cat "$root/count")
n=$((n + 1)); printf '%s' "$n" > "$root/count"
[ ! -f "$root/ui" ] || touch "$root/health-checked"
# baseline: give a wrongly scheduled health subshell time to run once custody is published (a miss only weakens it)
[ ! -f "$root/baseline" ] || { while [ ! -f "$root/owner" ]; do sleep .01; done; sleep .5; }
if [ "$n" = 1 ] && [ -f "$root/crash" ]; then
    while [ ! -f "$root/health-scheduled" ]; do sleep .01; done
    exit 1
fi
[ "$n" = 1 ] || touch "$root/second-launched"
while [ ! -f "$root/health-checked" ]; do sleep .01; done
touch "$root/stop"
''')
                daemon.chmod(0o700)
                bb = root/'bb'
                bb.write_text('#!/bin/sh\n' + r'''
root=${0%/*}
if [ "$2" = 30 ]; then
    touch "$root/health-scheduled"
    if [ -f "$root/sleep-failed" ]; then touch "$root/health-checked"; exit 1; fi
    if [ -f "$root/crash" ]; then
        while [ ! -f "$root/second-launched" ]; do sleep .01; done
    fi
else
    while [ ! -f "$root/count" ]; do sleep .01; done
    sleep .01
fi
''')
                bb.chmod(0o700)
                if sleep_failed:
                    (root/'sleep-failed').touch()
                if crash:
                    (root/'crash').touch()
                if ui or not app:
                    (root/'ui').touch()   # no health check is coming: the daemon must not wait for one
                if not app:
                    (root/'baseline').touch()
                script = r'''
RUN=$1; PROC=$RUN; STOP=$RUN/stop; LOCK=$RUN/lock
OWNER=$RUN/owner; PIDFILE=$RUN/pid; SSD=$RUN/daemon; BB=$RUN/bb
ROOT_UID=0; DAEMON=synthetic; HELPER=synthetic; APP_DIR=''' + ('/trial' if app else '') + r'''
say() { :; }
confirm() { [ "$#" = 1 ] && printf '%s\n' "$1" > "$RUN/healthy"; }
read_pid() { [ -f "$RUN/count" ] || return 1; n=$(cat "$RUN/count"); [ -n "$n" ] || return 1; SNAPSHOT="$n $n 200"; }
snapshot() { return 0; }
owned() { read_pid && snapshot && [ "$(cat "$OWNER")" = "$SNAPSHOT" ]; result=$?; touch "$RUN/health-checked"; return "$result"; }
retired() { return 0; }
remove_records() { rm -f "$OWNER" "$PIDFILE"; }
''' + ('DISC_SPOTIFY_START=ui\n' if ui else '') + function('trial_healthy', 'retired') + SUPERVISE.replace(
                    '/opt/diskos/bin/disc-update confirm-trial', 'confirm') + '\nsupervise\n'
                process = subprocess.Popen(['/bin/sh', '-c', script, 'fixture', str(root)],
                                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
                try:
                    stdout, stderr = process.communicate(timeout=10)
                    self.assertEqual(process.returncode, 0, stdout + stderr)
                finally:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    process.wait()
                self.assertEqual((root/'count').read_text(), '2' if crash else '1')
                should_confirm = not crash and not ui and app and not sleep_failed
                self.assertEqual((root/'healthy').exists(), should_confirm)
                if should_confirm:
                    self.assertEqual((root/'healthy').read_text(), '1 1 200\n')
                self.assertEqual((root/'health-scheduled').exists(), not ui and app)

    def test_reused_pid_is_retired_but_uncertain_owner_is_refused(self):
        script = function('retired', 'control_lock') + r'''
BB=/bin/sh; OWNER=$1/owner; PID=41
# This small bb implements cat only; all process evidence is synthetic.
printf '#!/bin/sh\ncat "$2"\n' > "$1/bb"; chmod 700 "$1/bb"; BB=$1/bb
printf '41 100 200\n' > "$OWNER"
owned() { return "$result"; }
private_file() { return 0; }
read_pid() { PID=41; return 0; }
process_start() { STARTTIME=$current; return "$proc_result"; }
result=1; proc_result=0; current=101
retired || exit 1
current=100
retired && exit 2
current=101; proc_result=1
retired && exit 3
result=0
retired && exit 4
result=2
retired || exit 5
exit 0
'''
        result = self.shell(script)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('retired && remove_records', SUPERVISE)

    def test_stop_during_launched_child_publication_preserves_custody(self):
        script = r'''
RUN=$1; PROC=$RUN; STOP=$RUN/stop; LOCK=$RUN/lock
OWNER=$RUN/owner; PIDFILE=$RUN/pid; SSD=/usr/bin/true; BB=$RUN/bb
ROOT_UID=0; DAEMON=synthetic; HELPER=synthetic; APP_DIR=
printf '100.00 0.00\n' > "$PROC/uptime"
printf '#!/bin/sh\nexit 0\n' > "$BB"; chmod 700 "$BB"
say() { :; }
read_pid() {
    if [ ! -f "$STOP" ]; then touch "$STOP"; return 1; fi
    SNAPSHOT='41 100 200'
}
snapshot() { return 0; }
''' + SUPERVISE + r'''
supervise
[ "$(cat "$OWNER")" = '41 100 200' ] || exit 1
'''
        result = self.shell(script)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_stop_publishes_before_bounded_lock_wait_and_start_retries(self):
        begin = SOURCE.index('# Publish stop before waiting:')
        end = SOURCE.index("trap 'rmdir", begin)
        block = SOURCE[begin:end]
        for action in ('stop', 'start'):
            for release in (True, False):
                script = function('control_lock', 'remove_records') + r'''
RUN=$1; LOCK=$RUN/lock; STOP=$RUN/stop; BB=$RUN/bb
mkdir "$LOCK"
printf '#!/bin/sh\nexit 0\n' > "$BB"; chmod 700 "$BB"
private_file() { [ -f "$1" ]; }
fail() { [ "$(cat "$RUN/waits")" = 10 ] || exit 20; exit 17; }
''' + f'expected={action}; release={int(release)}\n' + r'''
# Intercept sleeps to inspect each retry without sleeping on the host.
cat > "$BB" <<'SH'
#!/bin/sh
root=${0%/*}
n=0; [ ! -f "$root/waits" ] || n=$(cat "$root/waits")
n=$((n + 1)); printf '%s' "$n" > "$root/waits"
if [ -f "$root/expect-stop" ]; then [ -f "$root/stop" ] || exit 1; fi
if [ -f "$root/release" ] && [ "$n" = 2 ]; then rmdir "$root/lock"; fi
SH
[ "$expected" != stop ] || touch "$RUN/expect-stop"
[ "$release" = 0 ] || touch "$RUN/release"
set -- "$expected"
''' + block + r'''
[ "$(cat "$RUN/waits")" = 2 ] || exit 18
[ -d "$LOCK" ] || exit 19
'''
                result = self.shell(script)
                self.assertEqual(result.returncode, 0 if release else 17, result.stderr)
        self.assertIn('[ "$count" -lt 10 ]', function('control_lock', 'remove_records'))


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
ROOT_UID=0; DAEMON=synthetic; HELPER=synthetic; APP_DIR=
say() { printf '%s\\n' "$1"; }
read_pid() { SNAPSHOT=synthetic; return 0; }
snapshot() { return 0; }
owned() { return 2; }
retired() { return 0; }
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
