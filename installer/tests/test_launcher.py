"""Exercise the shipped shell entry point without pip, firmware or USB."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


@unittest.skipUnless(os.name == 'posix', 'Mac and Linux portable archives')
class Launcher(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = Path(directory.name)
        self.bundle = self.work / 'extracted zip'
        self.bundle.mkdir()
        self.launcher = self.bundle / 'install.sh'
        shutil.copyfile(Path(__file__).resolve().parents[1] / 'install.sh', self.launcher)
        (self.bundle / 'PACKAGE-SHA256.json').write_text('{}')
        # Stub the venv creation and pip step. Keep real shell path handling and exit codes.
        python = self.work / 'python3'
        python.write_text("""#!/bin/sh
set -eu
case "$*" in
    *'-m venv '*) mkdir "$4/bin"; cp "$0" "$4/bin/python" ;;
    *'-m pip install '*) echo "$*" > pip-args; exit "${PIP_RESULT:-0}" ;;
    '-B '*) printf '%s\\n' "$@" > invocation; exit 3 ;;
esac
""")
        python.chmod(0o755)

    def launch(self, *args, pip_result=0):
        env = dict(os.environ, PATH=str(self.work) + os.pathsep + os.environ['PATH'],
                   TMPDIR=str(self.work), PIP_RESULT=str(pip_result))
        return subprocess.run(['sh', str(self.launcher), *args], cwd=self.work, env=env,
                              capture_output=True, text=True)

    def test_default_install_and_explicit_alternatives_preserve_arguments(self):
        for args in [(), ('build', '--firmware', 'my file.zip'), ('restore-stock', '--download')]:
            with self.subTest(args=args):
                result = self.launch(*args)
                self.assertEqual(result.returncode, 3, result.stderr)
                self.assertIn('--require-hashes', (self.work / 'pip-args').read_text())
                self.assertEqual((self.work / 'invocation').read_text().splitlines(),
                                 ['-B', str(self.bundle / 'installer/disc_installer.py'), *(args or ['install'])])
                self.assertFalse(list(self.work.glob('tmp.*')))

    def test_setup_failure_or_missing_archive_never_starts_cli(self):
        self.assertEqual(self.launch(pip_result=17).returncode, 17)
        (self.bundle / 'PACKAGE-SHA256.json').unlink()
        self.assertNotEqual(self.launch().returncode, 0)
        self.assertFalse((self.work / 'invocation').exists())
