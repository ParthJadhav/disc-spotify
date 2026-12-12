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

    def test_concurrent_stop_wins_during_live_watcher_or_queue_cleanup(self):
        lock = SOURCE[SOURCE.index('control_lock() {'):SOURCE.index('remove_records() {')]
        dispatch = SOURCE[SOURCE.index('# Publish stop before waiting'):SOURCE.index('stop_owner() {')]
        queues = SOURCE[SOURCE.index('queue_view || fail'):SOURCE.index('# Runtime-only logs')]
        for live in (0, 1):
            with self.subTest(live=live):
                result = self.run_shell('live=' + str(live) + r"""
RUN=$1; STOP=$RUN/stop; LOCK=$RUN/lock; OWNER=$RUN/owner; WATCH=$RUN/watch
BB=bb; QUEUES=$RUN/queues
fail() { printf '%s %s\n' "$ACTION" "$1"; exit 17; }
private_file() { [ -f "$1" ] && [ ! -L "$1" ]; }
watch_alive() { [ -f "$WATCH" ]; }
queue_view() { return 0; }
queue_exists() { [ "$ticks" -ge 12 ]; }
bb() {
    if [ "$1" = rm ]; then rm "$2"; return; fi
    ticks=$((ticks+1))
    if [ "$ACTION" = stop ]; then
        : > "$RUN/stop-waiting"
        if [ "$ticks" = 1 ] && [ "$live" = 0 ]; then
            n=0
            while [ ! -f "$RUN/cleared" ] && [ -d "$LOCK" ]; do
                n=$((n+1)); [ "$n" -lt 150 ] || exit 24; sleep 0.01
            done
        fi
    fi
    sleep 0.02
}
""" + lock + r"""
mkdir "$LOCK"
if [ "$live" = 1 ]; then touch "$WATCH" "$OWNER"; fi
(
    ACTION=stop; ticks=0; set -- stop
""" + dispatch + r"""
    [ -f "$STOP" ] || exit 25
    printf 'stop acquired\n'
) &
other=$!
(
    ACTION=start; ticks=0
    trap 'rmdir "$LOCK"' EXIT
    n=0
    while [ ! -f "$RUN/stop-waiting" ]; do
        n=$((n+1)); [ "$n" -lt 150 ] || exit 26; sleep 0.01
    done
    if [ "$live" = 1 ]; then
""" + WAIT_PARENT + r"""
        exit 27
    fi
    # Force the marker removal race with an already-approved cleanup.
    rm "$STOP"
    : > "$RUN/cleared"
""" + queues + r"""
    exit 28
)
started=$?
wait "$other" || exit 29
[ "$started" = 17 ] && [ -f "$STOP" ]
""")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(b'start STOP_PENDING', result.stdout)
                self.assertIn(b'stop acquired', result.stdout)

    def test_restart_does_not_clear_stop_after_slow_child_retirement(self):
        script = r"""
RUN=$1; STOP=$RUN/stop; WATCH=$RUN/watch; OWNER=$RUN/owner
ACTION=restart; BB=bb
# A waiting stop can time out before the 25-second retirement deadline.
printf 'waiting\n' > "$STOP"
private_file() { [ -f "$1" ]; }
watch_alive() { return 1; }
fail() { printf '%s' "$1"; exit 17; }
bb() { rm "$2"; }
""" + WAIT_PARENT + 'exit 0'
        result = self.run_shell(script)
        self.assertEqual(result.returncode, 17)
        self.assertEqual(result.stdout, b'STOP_PENDING')

    def test_stop_rechecks_marker_after_competing_start_clears_it(self):
        preamble = SOURCE[SOURCE.index('# Publish stop before waiting'):SOURCE.index('stop_owner() {')]
        for link in (0, 1):
            with self.subTest(link=link):
                result = self.run_shell('link=' + str(link) + r"""
RUN=$1; STOP=$RUN/native.stop; LOCK=$RUN/lock; ACTION=stop; set -- stop
fail() { printf '%s' "$1"; exit 17; }
private_file() { [ -f "$1" ] && [ ! -L "$1" ]; }
control_lock() {
    [ -f "$STOP" ] || exit 22
    rm "$STOP" || exit 23
    if [ "$link" = 1 ]; then ln -s "$RUN/other" "$STOP"; fi
    mkdir "$LOCK"
}
""" + preamble + '[ -f "$STOP" ] && [ ! -L "$STOP" ] && [ ! -e "$RUN/other" ]')
                self.assertEqual(result.returncode, 17 if link else 0)
                if link:
                    self.assertEqual(result.stdout, b'STOP_RECORD_REFUSED')

    def test_stop_interrupts_stock_queue_wait_even_as_queues_appear(self):
        wait = SOURCE[SOURCE.index('queue_view || fail'):SOURCE.index('# Runtime-only logs')]
        for ready in (0, 1):
            with self.subTest(ready=ready):
                result = self.run_shell('ready=' + str(ready) + r"""
STOP=$1/native.stop; QUEUES=$1/queues; BB=clock; ticks=0
queue_view() { return 0; }
queue_exists() { [ "$ready" = 1 ] && [ "$ticks" -gt 0 ]; }
clock() { ticks=$((ticks+1)); : > "$STOP"; }
fail() { printf '%s %s' "$1" "$ticks"; exit 17; }
""" + wait + 'exit 0')
                self.assertEqual(result.returncode, 17)
                self.assertEqual(result.stdout, b'STOP_PENDING 1')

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
