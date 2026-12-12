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
