"""Exercise the foreground Wi-Fi supervisor with local stubs only."""
import shutil
from pathlib import Path
import subprocess
import tempfile
import time
import unittest


class Wifi(unittest.TestCase):
    def test_late_dhcp_and_first_clock_sync_failure(self):
        self.check_sync('ntpdate', '-b -u pool.ntp.org')

    def test_firmware_time_server_fallback(self):
        self.check_sync('ntpd', '-n -g -q')

    def check_sync(self, tool, arguments):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = Path(__file__).resolve().parents[1] / 'wifi.sh'
            script = source.read_text().replace('/usr/data/wpa_supplicant.conf', 'config')
            script = script.replace('/sys/class/net/wlan0/operstate', 'link')
            script = script.replace('/usr/share/udhcpc/default.script', 'lease')
            (root / 'config').touch()
            (root / 'link').write_text('up\n')
            (root / 'wifi.sh').write_text(script)
            # The host's real network and time tools must never run, even as a fallback.
            for name in ('cat', 'wc', 'touch', 'grep'):
                (root / name).symlink_to(shutil.which(name))
            for name, body in {
                'pidof': 'exit 1', 'rfkill': 'exit 0', 'ifconfig': 'echo "$@" >> interfaces',
                'lease': 'echo "$@" >> leases',
                'wpa_supplicant': 'exec /bin/sleep 10', 'udhcpc': 'exec /bin/sleep 10',
                'date': 'if [ -f synced ]; then echo 2026; else echo 2020; fi',
                'sleep': 'echo "$1" >> delays; exec /bin/sleep 0.01',
                'ip': 'echo check >> routes; if [ "$(wc -l < routes)" -gt 5 ]; then echo "default via wlan0"; fi',
                tool: 'printf "%s\\n" "$*" >> requests; if [ -f attempted ]; then touch synced; else touch attempted; exit 1; fi',
            }.items():
                stub = root / name
                stub.write_text('#!/bin/sh\n' + body + '\n')
                stub.chmod(0o755)
            with subprocess.Popen(['/bin/sh', 'wifi.sh'], cwd=root,
                                  env={'PATH': tmp}) as child:
                try:
                    deadline = time.monotonic() + 4
                    while not (root / 'synced').exists() and time.monotonic() < deadline:
                        time.sleep(0.02)
                    self.assertTrue((root / 'synced').exists())
                    self.assertEqual((root / 'requests').read_text().splitlines(), [arguments] * 2)
                    self.assertEqual((root / 'delays').read_text().split(), ['2', '4', '8', '16', '32', '32'])
                finally:
                    child.terminate()
                    child.wait(3)
            self.assertEqual((root / 'leases').read_text().strip(), 'deconfig')
            self.assertEqual((root / 'interfaces').read_text().splitlines(), ['wlan0 up', 'wlan0 down'])
