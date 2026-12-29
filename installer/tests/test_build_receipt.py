"""Exercise the build scripts' record lifecycle without Docker or device inputs."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from scripts import build_receipt as records


class BuildReceipt(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.src = self.root / 'ui'
        self.src.mkdir()
        (self.src / 'version').write_text('1')
        self.git('init', '-q')
        self.git('add', 'ui')
        self.git('commit', '-qm', 'initial')
        self.out = self.root / 'build/ui'
        self.out.mkdir(parents=True)
        for name in records.OUTPUTS['ui']:
            (self.out / name).write_text(name)
        self.path = records.receipt(self.out, 'ui')

    def git(self, *args):
        subprocess.run(['git', '-C', str(self.root), '-c', 'user.name=Test',
                        '-c', 'user.email=test@example.invalid', *args], check=True)

    def test_untracked_installer_module_rejects_release(self):
        (self.root / 'installer').mkdir()
        (self.root / 'installer/windows_entry.py').touch()
        self.assertIsNone(records.clean_commit(self.root))

    def test_interrupted_rebuild_invalidates_earlier_outputs(self):
        commit = records.begin(self.root, self.out, 'ui')
        records.finish(self.root, self.out, 'ui', commit)
        self.assertTrue(self.path.is_file())
        records.begin(self.root, self.out, 'ui')
        self.assertFalse(self.path.exists())
        (self.out / 'diskos-artdec').unlink()
        with self.assertRaisesRegex(ValueError, 'diskos-artdec'):
            records.finish(self.root, self.out, 'ui', commit)
        self.assertFalse(self.path.exists())

    def test_local_builds_cannot_become_releasable_by_cleaning_later(self):
        for source in (self.src / 'version', self.src / 'extra.c'):
            source.write_text('modified')
            commit = records.begin(self.root, self.out, 'ui')
            self.assertIsNone(commit)
            source.unlink()
            self.git('restore', 'ui')
            records.finish(self.root, self.out, 'ui', commit)
            self.assertFalse(self.path.exists())
        self.assertIsNone(records.clean_commit(self.src))

    def test_revision_change_invalidates_build_even_with_identical_outputs(self):
        commit = records.begin(self.root, self.out, 'ui')
        records.finish(self.root, self.out, 'ui', commit)
        self.git('commit', '--allow-empty', '-qm', 'different revision')
        ui = {'components': {name: {'source': 'build/ui/' + name, 'sha256': digest}
                             for name, digest in json.loads(self.path.read_text())['sha256'].items()}}
        with self.assertRaisesRegex(ValueError, 'build-ui.sh'):
            records.verify(self.root, records.clean_commit(self.root), ui)
        records.begin(self.root, self.out, 'ui')
        with self.assertRaisesRegex(ValueError, 'checkout changed'):
            records.finish(self.root, self.out, 'ui', commit)
        self.assertFalse(self.path.exists())

    def test_release_ui_mount_excludes_ignored_sources_and_cleans_up_on_failure(self):
        scripts = self.root / 'scripts'
        scripts.mkdir()
        for name in ('docker-common.sh', 'build-ui.sh', 'build_receipt.py'):
            (scripts / name).write_bytes((Path(records.__file__).parent / name).read_bytes())
        (self.root / 'firmware').mkdir()
        (self.root / 'firmware/VERSION').write_text('1')
        (self.root / '.gitignore').write_text('/build/\ntarget/\n')
        self.git('add', 'scripts', 'firmware', '.gitignore')
        self.git('commit', '-qm', 'fixture')
        ignored = self.src / 'lvgl/src/target/extra.c'
        ignored.parent.mkdir(parents=True)
        ignored.write_text('ignored')
        self.path.write_text('previous')
        # Intercept the actual source mount, then simulate a compiler failure.
        script = r'''
            docker() {
                if [[ $3 == info ]]; then echo 2; return; fi
                for arg in "$@"; do
                    if [[ $arg == *:/ui-source:ro ]]; then
                        ui=${arg%:/ui-source:ro}
                        echo "$ui"
                        cat "$ui/version"
                        test ! -e "$ui/lvgl/src/target/extra.c" || exit 9
                        return 42
                    fi
                done
                return 1
            }
            source scripts/build-ui.sh
        '''
        result = subprocess.run(['bash', '-c', script, 'scripts/build-ui.sh'], cwd=self.root, text=True, capture_output=True)
        self.assertEqual(result.returncode, 42, result.stderr)
        mount, version = result.stdout.splitlines()
        self.assertEqual(version, '1')
        self.assertFalse(Path(mount).exists())
        self.assertFalse(self.path.exists())
        self.assertTrue(ignored.is_file())
