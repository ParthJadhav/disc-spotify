"""Run the shipping restart/stop ownership and pending-parent blocks on fake time."""
from pathlib import Path
import subprocess
import tempfile
import unittest

SOURCE = (Path(__file__).resolve().parents[1] / 'init/S99disc_spotify').read_text()
STOP_OWNER = SOURCE[SOURCE.index('stop_owner() {'):SOURCE.index('# First resolve native custody;')]
WAIT_PARENT = SOURCE[SOURCE.index('# A prior STOP_PENDING'):SOURCE.index('\n[ -f "$DAEMON" ]')]


class Restart(unittest.TestCase):
    def run_shell(self, body):
        with tempfile.TemporaryDirectory(prefix='disc-restart-') as temporary:
            return subprocess.run(['/bin/sh', '-c', body, 'fixture', temporary], capture_output=True, timeout=10)

    def test_only_restart_escalates_after_term_and_rechecks_full_owner(self):
        for action, changed in [('stop', False), ('restart', False), ('restart', True)]:
            script = r'''
RUN=$1; OWNER=$RUN/owner; PIDFILE=$RUN/pid; STOP=$RUN/stop; LOCK=$RUN/lock
mkdir "$LOCK"; touch "$OWNER" "$PIDFILE" "$STOP"
BB=$RUN/bb; SSD=$RUN/ssd; ROOT_UID=0; DAEMON=synthetic
cat > "$BB" <<'SH'
#!/bin/sh
root=${0%/*}
n=0; [ ! -f "$root/waits" ] || n=$(cat "$root/waits")
printf '%s' "$((n + 1))" > "$root/waits"
SH
cat > "$SSD" <<'SH'
#!/bin/sh
root=${0%/*}
[ -d "$root/lock" ] && [ -f "$root/stop" ] || exit 5
printf '%s\n' "$3" >> "$root/signals"
if [ "$3" = KILL ]; then
    [ "$(cat "$root/waits")" = 20 ] || exit 6
    touch "$root/retired"
fi
SH
chmod 700 "$BB" "$SSD"
fail() { printf '%s\n' "$1"; exit 17; }
owned() {
    OWN_START=100
    [ "$changed" = 0 ] || [ ! -f "$RUN/waits" ] || [ "$(cat "$RUN/waits")" -lt 20 ]
}
process_start() { STARTTIME=100; [ ! -f "$RUN/retired" ] || return 2; }
remove_records() { rm "$OWNER" "$PIDFILE"; }
''' + f'ACTION={action}; changed={int(changed)}\n' + STOP_OWNER + r'''
stop_owner
[ ! -f "$OWNER" ] && [ ! -f "$PIDFILE" ] || exit 18
'''
            result = self.run_shell(script)
            self.assertEqual(result.returncode, 0 if action == 'restart' and not changed else 17, result.stderr)
            if action == 'stop':
                self.assertIn(b'STOP_PENDING', result.stdout)
            elif changed:
                self.assertIn(b'OWNER_REFUSED', result.stdout)
        self.assertEqual(SOURCE.count('control_lock || fail CONTROL_BUSY'), 1)

    def test_start_waits_past_twenty_seconds_and_is_bounded(self):
        for retire_at in [25, 61]:
            script = r'''
RUN=$1; STOP=$RUN/stop; WATCH=$RUN/watch; OWNER=$RUN/owner
BB=$RUN/bb; ACTION=start; touch "$STOP" "$WATCH"
cat > "$BB" <<'SH'
#!/bin/sh
root=${0%/*}
if [ "$1" = rm ]; then shift; exec rm "$@"; fi
n=0; [ ! -f "$root/waits" ] || n=$(cat "$root/waits")
printf '%s' "$((n + 1))" > "$root/waits"
SH
chmod 700 "$BB"
private_file() { [ -f "$1" ]; }
watch_alive() { n=0; [ ! -f "$RUN/waits" ] || n=$(cat "$RUN/waits"); [ "$n" -lt "$retire_at" ]; }
fail() { printf '%s\n' "$1"; exit 17; }
say() { exit 19; }
''' + f'retire_at={retire_at}\n' + WAIT_PARENT + r'''
[ "$(cat "$RUN/waits")" = 25 ] || exit 18
[ ! -e "$STOP" ] && [ ! -e "$WATCH" ] || exit 20
'''
            result = self.run_shell(script)
            self.assertEqual(result.returncode, 0 if retire_at == 25 else 17, result.stderr)
            if retire_at > 60:
                self.assertIn(b'WATCH_STOP_PENDING', result.stdout)


if __name__ == '__main__':
    unittest.main()
