"""Run the support script on synthetic files only, never over SSH."""
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / 'installer/support-report.sh'


class SupportReport(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.folder = Path(work.name)
        self.run_dir = self.folder / 'runtime'
        self.run_dir.mkdir(mode=0o700)
        self.log = self.run_dir / 'native.log'
        self.log.touch(mode=0o600)
        (self.folder / 'operstate').write_text('dormant\n')
        (self.folder / 'route').write_text('Iface Destination Gateway Flags RefCnt Use Metric Mask\n'
            'wlan0 00000000 01020304 0003 0 0 0 00000000\n')
        (self.folder / 'meminfo').write_text('MemAvailable:  9876 kB\n')

    def collect(self, year='2020'):
        # Production paths and commands cannot be changed by remote input.
        source = SCRIPT.read_text()
        busybox = os.environ.get('DISC_TEST_BUSYBOX')
        runner = [busybox, 'sh'] if busybox else ['/bin/sh']
        source = source.replace('/bin/busybox', shlex.quote(busybox) if busybox else 'command')
        if sys.platform == 'darwin' and not busybox:
            # BSD ls appends @ to mode strings for extended attributes.
            source = source.replace('bb ls -ldn "$RUN"', 'bb ls -ldn "$RUN" | sed "s/@ / /"')
            source = source.replace('bb ls -ldn "$LOG"', 'bb ls -ldn "$LOG" | sed "s/@ / /"')
        source = source.replace('/run/disc-spotify', 'runtime').replace('/proc/net/route', 'route')
        source = source.replace('/sys/class/net/wlan0/operstate', 'operstate').replace('/proc/meminfo', 'meminfo')
        source = source.replace('ROOT_UID=0', f'ROOT_UID={os.getuid()}')
        source = source.replace('bb date +%Y', 'echo ' + shlex.quote(year))
        result = subprocess.run(runner, input=source.encode(), cwd=self.folder,
                                capture_output=True, check=True, timeout=10)
        self.assertEqual(result.stderr, b'')
        self.assertLess(len(result.stdout), 512)
        return result.stdout.decode('ascii')

    def test_uses_stock_applets(self):
        available = json.loads((ROOT / 'firmware/tests/stock-busybox-applets.json').read_bytes())
        commands = set(re.findall(r'\bbb ([a-z]+)', SCRIPT.read_text()))
        self.assertTrue(commands)
        self.assertFalse(commands - set(available['applet_names']))
        subprocess.run(['/bin/sh', '-n', str(SCRIPT)], check=True)

    def test_full_retained_log_and_no_synthetic_events_from_unknown_text(self):
        ready = b'{"event":"resident_service_ready","simulation_discard":false}\n'
        irrelevant = b'{"event":"disc_audio_alternative_v1","outcome":"key_accepted"}\n'
        rest = 65536 - len(ready)
        self.log.write_bytes(irrelevant * (rest // len(irrelevant)) +
                             b'\n' * (rest % len(irrelevant)) + ready)
        self.assertIn('Service ready: once', self.collect())
        self.assertEqual(self.log.stat().st_size, 65536)
        self.log.write_bytes(b'{"event":"unknown","entry":{"event":"resident_service_failed"}}\n')
        self.assertIn('Startup or service errors: none seen', self.collect())

    def test_current_log_only_fixed_fields_and_buckets(self):
        payload = b'{"event":"disc_playback_contained_v1","kind":10,"phase":"private-marker"}\n'
        self.log.write_bytes(b'{"event":"resident_service_ready","socket_ready":true}\n'
            b'{"cause":"timeout","event":"qualification_audio_key_diagnostic","kind":4}\n'
            b'{"bytes":999998,"event":"disc_scratch_refused_v1","stage":"advisory"}\n' + payload * 40)
        (self.run_dir / 'native.log.1').write_bytes(b'{"event":"resident_service_failed"}\n')
        self.assertEqual(self.collect(), """DISC support report v1
Wi-Fi link: down
Wi-Fi default route: present
Clock: before 2025
Available RAM: below 16 MiB
Current log: sampled
Service ready: once
Startup or service errors: none seen
Playback errors: repeated
Metadata errors: none seen
Audio key refusals: none seen
Other audio key errors: once
Scratch space refusals: once
""")

    def test_unknown_payloads_never_reach_the_report(self):
        baseline = self.collect()
        self.log.write_bytes(b'private-marker\n{"value":"private-marker","event":"unknown"}\n'
                            b'{"text":"\\"event\\":\\"resident_service_failed\\""}\n'
                            b'{"event":"resident_service_failed"\n' + b'\xff' * 20000 + b'\n')
        self.assertEqual(self.collect(), baseline)
        self.log.write_bytes(b'{"cause":"ap_refused","event":"qualification_audio_key_diagnostic",'
                             b'"refusal_code":4567}\n{"event":"resident_startup_failed","phase":"private-marker"}\n'
                             b'{"event":"qualification_metadata_diagnostic","cause":"private-marker"}\n')
        report = self.collect()
        self.assertIn('Audio key refusals: once', report)
        self.assertIn('Other audio key errors: none seen', report)
        self.assertIn('Metadata errors: once', report)
        self.assertIn('Startup or service errors: once', report)
        self.assertNotIn('private-marker', report)
        self.assertNotIn('4567', report)

    def test_missing_oversized_or_unsafe_log_is_unavailable(self):
        self.log.unlink()
        expected = self.collect()
        self.assertTrue(expected.endswith('Current log: unavailable\n'))
        self.log.write_bytes(b'X' * 65537)
        self.log.chmod(0o600)
        self.assertEqual(self.collect(), expected)
        self.log.write_bytes(b'{"event":"resident_service_ready"}\n')
        self.log.chmod(0o644)
        self.assertEqual(self.collect(), expected)
        self.log.chmod(0o600)
        self.run_dir.chmod(0o755)
        self.assertEqual(self.collect(), expected)
        self.run_dir.chmod(0o700)
        second = self.folder / 'second'
        os.link(self.log, second)
        self.assertEqual(self.collect(), expected)
        self.log.unlink()
        self.log.symlink_to(second)
        self.assertEqual(self.collect(), expected)
        self.log.unlink()
        os.mkfifo(self.log, 0o600)
        self.assertEqual(self.collect(), expected)

    def test_snapshot_handles_missing_fields_and_stale_routes(self):
        (self.folder / 'operstate').write_text('up\n')
        (self.folder / 'route').write_text('Iface\nwlan0 00000000 01020304 0002 0 0 0 00000000\n')
        (self.folder / 'meminfo').write_text('MemAvailable:  32768 kB\n')
        report = self.collect('2026')
        self.assertIn('Wi-Fi link: up\nWi-Fi default route: absent\nClock: 2025 or later', report)
        self.assertIn('Available RAM: at least 32 MiB', report)
        for name in ('route', 'operstate', 'meminfo'):
            (self.folder / name).unlink()
        self.assertEqual(self.collect('private-marker').count(': unknown\n'), 4)
