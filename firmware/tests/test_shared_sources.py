"""The audio helper compiles some native/service sources via #[path]; those must not need service-only crates.

A shared file that names librespot_core (or another service crate) builds in the native service and breaks only the
helper's MIPS build, which host tests don't run (2b3594e: fp_mode.rs used librespot_core::disc_eprintln!)."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SERVICE_ONLY = ('librespot_core', 'librespot_playback', 'librespot_metadata', 'librespot_audio', 'disc_trust')


class SharedHelperSources(unittest.TestCase):
    def test_shared_files_use_no_service_only_crates(self):
        shared = set()
        for source in (ROOT / 'helper/src').rglob('*.rs'):
            for rel in re.findall(r'#\[path\s*=\s*"([^"]+)"\]', source.read_text()):
                shared.add((source.parent / rel).resolve())
        self.assertTrue(shared, 'expected the helper to share at least fp_mode.rs')
        for path in sorted(shared):
            text = path.read_text()
            for crate in SERVICE_ONLY:
                with self.subTest(file=str(path.relative_to(ROOT)), crate=crate):
                    self.assertNotIn(crate + '::', text)


if __name__ == '__main__':
    unittest.main()
