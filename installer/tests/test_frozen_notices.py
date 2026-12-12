"""Exercise the same DATA list and Resources layout as the macOS app on any host."""
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from scripts.notices import macos


class FrozenNotices(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        self.resources = self.work / 'Resources'
        self.data = []
        self.add('_tcl_data/init.tcl', 'package require -exact Tcl 8.6.13\n')
        self.add('_tk_data/tk.tcl', 'package require -exact tk  9.0.3\n')
        self.add('runtime-licenses/python/LICENSE.txt')
        self.add('pyusb-1.3.1.dist-info/LICENSE')
        self.add('pycryptodome-3.23.0.dist-info/LICENSE.rst')
        self.add('pyinstaller-6.16.0.dist-info/licenses/COPYING.txt')

    def add(self, name, text='sample notice'):
        path = self.work / 'input' / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        self.data.append((name, str(path), 'DATA'))

    def freeze(self):
        expected = macos.add_notices(self.data, self.work)
        for name, source, _ in self.data:
            target = self.resources / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        macos.verify_notices(self.resources, expected)
        return expected

    def test_stripped_distribution_uses_distinct_pinned_terms(self):
        self.freeze()
        data = (self.resources / 'runtime-licenses/index.json').read_text()
        self.assertNotIn(str(self.work), data)
        index = json.loads(data)
        self.assertEqual(set(index), {'python', 'pyusb', 'pycryptodome', 'pyinstaller', 'tcl', 'tk'})
        self.assertEqual(index['tcl']['version'], '8.6.13')
        self.assertEqual(index['tk']['version'], '9.0.3')
        self.assertEqual(index['pyinstaller']['version'], '6.16.0')
        self.assertNotEqual(index['tcl']['sha256'], index['tk']['sha256'])
        self.assertIn('Apple Inc.', (self.resources / '_tk_data/license.terms').read_text())

    def test_preserve_installed_notice_even_for_newer_release(self):
        Path(self.data[1][1]).write_text('package require -exact Tk 9.2.0\n')
        self.add('_tk_data/license.terms', 'custom Tk terms')
        self.freeze()
        self.assertEqual((self.resources / '_tk_data/license.terms').read_text(), 'custom Tk terms')
        self.assertEqual(sum(row[0] == '_tk_data/license.terms' for row in self.data), 1)

    def test_do_not_guess_missing_terms_for_other_releases(self):
        for version in ('9.0.30', '9.0.3b1', '8.6.7'):
            with self.subTest(version=version):
                Path(self.data[1][1]).write_text('package require -exact tk ' + version)
                with self.assertRaisesRegex(ValueError, 'tk'):
                    macos.add_notices(list(self.data), self.work)

    def test_reject_mismatched_fallback(self):
        with patch.dict(macos.TERMS, tk=macos.TERMS['tcl']):
            with self.assertRaisesRegex(ValueError, 'tk'):
                macos.add_notices(self.data, self.work)

    def test_incomplete_freeze_inputs_are_refused(self):
        for row in self.data:
            with self.subTest(removed=row[0]), self.assertRaises(ValueError):
                macos.add_notices([item for item in self.data if item != row], self.work)
        Path(self.data[2][1]).write_text('')
        with self.assertRaises(ValueError):
            macos.add_notices(self.data, self.work)

    def test_check_actual_bundle_against_original_inputs(self):
        expected = self.freeze()
        for name in ('runtime-licenses/index.json', '_tk_data/license.terms',
                     'pyinstaller-6.16.0.dist-info/licenses/COPYING.txt'):
            path = self.resources / name
            original = path.read_bytes()
            for change in ('missing', 'modified'):
                with self.subTest(name=name, change=change):
                    if change == 'missing':
                        path.unlink()
                    else:
                        path.write_bytes(b'changed')
                    with self.assertRaisesRegex(ValueError, 'notice'):
                        macos.verify_notices(self.resources, expected)
                    path.write_bytes(original)
