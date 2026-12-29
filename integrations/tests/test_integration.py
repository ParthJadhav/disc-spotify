# SPDX-License-Identifier: MIT
import copy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


PREPARE = load('prepare-integration')
BUILD = load('build-integration')


class IntegrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / 'upstream'
        self.source.mkdir()
        (self.source / 'ui/tools').mkdir(parents=True)
        (self.source / 'ui/main.c').write_text('old\n')
        (self.source / 'ui/tools/diskos_artdec.c').write_text('host decoder stays unchanged\n')
        self.git('init', '-q')
        self.git('add', '.')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture')
        self.flavor_dir = self.root / 'flavor'
        self.flavor_dir.mkdir()
        patch_bytes = b'--- a/ui/main.c\n+++ b/ui/main.c\n@@ -1 +1 @@\n-old\n+new\n'
        (self.flavor_dir / 'hooks.patch').write_bytes(patch_bytes)
        self.flavor = {
            'schema': 1, 'id': 'fixture', 'base': 'fiio-disc-v2.57', 'compat': 'fixture',
            'status': 'source-build-only', 'runtime_contract': 'fixture.json',
            'upstream': {'commit': self.git('rev-parse', 'HEAD').decode().strip(),
                         'ui_tree': self.git('rev-parse', 'HEAD:ui').decode().strip()},
            'preimages': {'ui/main.c': PREPARE.sha(b'old\n')},
            'postimages': {'ui/main.c': PREPARE.sha(b'new\n')},
            'patch_sha256': PREPARE.sha(patch_bytes),
        }
        self.write_flavor()
        self.modules = {'ui/module.c': b'fixture module\n'}

    def git(self, *args):
        return PREPARE.git(self.source, *args)

    def write_flavor(self):
        (self.flavor_dir / 'flavor.json').write_text(json.dumps(self.flavor))

    def prepare(self, name='out'):
        output = self.root / name
        with patch.object(PREPARE, 'module_files', return_value=self.modules):
            PREPARE.prepare(self.source, output, self.flavor_dir)
        return output

    def test_pinned_overlay_preserves_host_decoder_and_source(self):
        output = self.prepare()
        self.assertEqual((output / 'ui/main.c').read_text(), 'new\n')
        self.assertEqual((self.source / 'ui/main.c').read_text(), 'old\n')
        self.assertEqual((output / 'ui/tools/diskos_artdec.c').read_bytes(),
                         (self.source / 'ui/tools/diskos_artdec.c').read_bytes())
        BUILD.validate_prepared(output)
        with tarfile.open(output / 'overlay.tar') as tar:
            self.assertNotIn('ui/tools/diskos_artdec.c', tar.getnames())
            self.assertEqual(tar.extractfile('ui/main.c').read(), b'new\n')
        self.assertFalse(json.loads((output / 'integration.json').read_text())['qualification']['device'])

    def test_overlay_reproducible(self):
        one = self.prepare('one')
        two = self.prepare('two')
        self.assertEqual((one / 'overlay.tar').read_bytes(), (two / 'overlay.tar').read_bytes())

    def test_dirty_or_untracked_source_rejected(self):
        for path in ['ui/main.c', 'ui/extra.c']:
            with self.subTest(path=path):
                target = self.source / path
                original = target.read_bytes() if target.exists() else None
                target.write_text('dirty\n')
                with self.assertRaisesRegex(ValueError, 'clean'):
                    self.prepare()
                self.assertFalse((self.root / 'out').exists())
                if original is None:
                    target.unlink()
                else:
                    target.write_bytes(original)

    def test_wrong_commit_rejected(self):
        self.flavor['upstream']['commit'] = '0' * 40
        self.write_flavor()
        with self.assertRaisesRegex(ValueError, 'commit'):
            self.prepare()

    def test_pin_tampering_rejected(self):
        for key in ('preimages', 'postimages'):
            original = copy.deepcopy(self.flavor)
            self.flavor[key]['ui/main.c'] = '0' * 64
            self.write_flavor()
            with self.assertRaisesRegex(ValueError, 'image mismatch'):
                self.prepare()
            self.assertFalse((self.root / 'out').exists())
            self.flavor = original
        self.write_flavor()
        (self.flavor_dir / 'hooks.patch').write_text('changed')
        with self.assertRaisesRegex(ValueError, 'patch hash'):
            self.prepare()

    def test_no_overwrite(self):
        self.prepare()
        with self.assertRaisesRegex(ValueError, 'must not exist'):
            self.prepare()

    def test_module_collision_rejected(self):
        self.modules = {'ui/main.c': b'cannot replace host'}
        with self.assertRaisesRegex(ValueError, 'overwrite upstream'):
            self.prepare()

    def test_prepared_mutation_rejected(self):
        output = self.prepare()
        (output / 'ui/module.c').write_text('changed')
        with self.assertRaisesRegex(ValueError, 'changed'):
            BUILD.validate_prepared(output)

    def test_tar_paths_and_links_rejected(self):
        for name, kind in [('../escape', tarfile.REGTYPE), ('ui/link', tarfile.SYMTYPE)]:
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode='w') as tar:
                entry = tarfile.TarInfo(name)
                entry.type = kind
                entry.linkname = '/etc/passwd' if kind == tarfile.SYMTYPE else ''
                tar.addfile(entry)
            with self.assertRaises(ValueError):
                PREPARE.unpack_ui(buf.getvalue(), self.root / 'unpack')

    def test_real_module_export_and_flavor_integrity(self):
        modules = PREPARE.module_files(ROOT)
        self.assertEqual(modules['ui/spotify_catalog.c'], (ROOT / 'ui/spotify_catalog.c').read_bytes())
        self.assertEqual(modules['ui/tools/disc_spotify_artdec.c'], (ROOT / 'ui/tools/diskos_artdec.c').read_bytes())
        self.assertIn('ui/spotidisc_catalog.c', modules)
        self.assertIn('ui/spotify_gate.c', modules)
        self.assertIn('ui/spotify_gate.h', modules)
        self.assertIn('ui/spotify/trouble.h', modules)
        for flavor in ('diskos', 'disco'):
            directory = ROOT / 'integrations/flavors' / flavor
            manifest = json.loads((directory / 'flavor.json').read_text())
            content = (directory / 'hooks.patch').read_bytes()
            self.assertEqual(hashlib.sha256(content).hexdigest(), manifest['patch_sha256'])
            self.assertNotIn('ui/tools/diskos_artdec.c', manifest['postimages'])
            self.assertIn(b'SCR_SPOTIFY', content)
            self.assertIn(b'if(spotify_scrubbing()) scrub_touch = 1;', content)
            self.assertIn(b'spotify_scrub_release();', content)
            self.assertIn(b'sp_host_can_acquire', content)
        disco = (ROOT / 'integrations/flavors/disco/hooks.patch').read_text()
        self.assertIn('ui/spotify/product_mark.h', modules)
        self.assertIn('spotify_shelf_mark(t, true);', disco)
        self.assertIn('spotify_shelf_mark(icon, false);', disco)
        self.assertIn('spotify_landing_mark(g_land_art);', disco)
        self.assertIn('#define SPOTIFY_BACK_RIGHT() disco_mirror()', disco)
        self.assertIn('!scrub_touch && BACK_EDGE(sx)', disco)
        self.assertIn('ma_receiver_busy()', disco)
        self.assertIn('g_dying > 0', disco)
        self.assertIn('spotify_audio_observed_free()', disco)

    def test_flavor_launcher_and_theme_hooks(self):
        def added(flavor, path):
            # '+' lines of one file's hunks in a flavor hook patch
            lines, inside = [], False
            for line in (ROOT / 'integrations/flavors' / flavor / 'hooks.patch').read_text().splitlines():
                if line.startswith('--- '):
                    inside = line == f'--- a/{path}'
                elif inside and line.startswith('+') and not line.startswith('+++'):
                    lines.append(line[1:])
            return lines
        # diskOS: the Apps grid must actually create the SpotiDisc tile (a defined, never-used callback left first-use
        # users with no way in)
        apps = added('diskos', 'ui/apps.c')
        self.assertTrue(any('spotify_row_cb' in l and 'static void' in l for l in apps))
        self.assertTrue(any(l.strip().startswith('spotify_launcher_tile(g_list, spotify_row_cb,') for l in apps))
        # Disco: forced Ring/Squash and Null styling passes must skip the SpotiDisc tree (kit_keep() alone is bypassed)
        kit = added('disco', 'ui/theme_kit.c')
        self.assertIn('    if(o == media_scope || o == screen_get_root(SCR_SPOTIFY)) return;', kit)
        manifest = json.loads((ROOT / 'integrations/flavors/disco/flavor.json').read_text())
        self.assertIn('ui/theme_kit.c', manifest['preimages'])
        self.assertIn('ui/theme_kit.c', manifest['postimages'])

    def test_catalog_waits_for_queue_after_stopped_status(self):
        # Compile the real adapter wrapper with a tiny catalog state fixture.
        # INFO -> stopped STATUS -> delayed armed queue -> retired queue.
        (self.root / 'spotidisc_catalog.c').write_bytes((ROOT / 'integrations/host/spotidisc_catalog.c').read_bytes())
        (self.root / 'spotify_catalog.c').write_text("""
#include <stddef.h>
static bool valid, owns, have_queue;
static struct { bool native_pinned, queue_capable; } client;
static bool spotify_owns_audio(void) { return owns; }
static const void *queue_view(void) { return have_queue ? &client : NULL; }
""")
        (self.root / 'queue-test.c').write_text("""
#include <assert.h>
#include "spotidisc_catalog.c"
int main(void) {
    assert(!spotify_audio_observed_free());
    client.native_pinned = client.queue_capable = true;
    valid = true;  /* stopped STATUS, queue still unknown */
    assert(!spotify_audio_observed_free());
    have_queue = owns = true;  /* armed/pending queue observed */
    assert(!spotify_audio_observed_free());
    owns = false; /* stopped and queue positively retired */
    assert(spotify_audio_observed_free());
    have_queue = false; /* generation changed: queue observation invalid */
    assert(!spotify_audio_observed_free());
    valid = false;
    assert(!spotify_audio_observed_free());
    return 0;
}
""")
        executable = self.root / 'queue-test'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-I', str(ROOT / 'integrations/host'),
                        str(ROOT / 'integrations/host/spotidisc_host.c'),
                        str(self.root / 'queue-test.c'), '-o', str(executable)], check=True)
        subprocess.run([str(executable)], check=True)

    def test_surviving_sendspin_process_excludes_fresh_ui(self):
        # No real process/device access: /proc is a directory fixture. Globals
        # ma_on/g_pid/g_dying may all be zero after exec, but argv0 survives.
        proc = self.root / 'proc'
        (proc / '41').mkdir(parents=True)
        (proc / '41/cmdline').write_bytes(b'ma-sendspin\x00--sendspin\x00')
        (self.root / 'probe.c').write_text("""
#include "spotidisc_host.h"
int main(int argc, char **argv) {
    (void)argc;
    return sp_host_process_present(argv[1], "ma-sendspin") ? 1 : 0;
}
""")
        executable = self.root / 'probe'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-I', str(ROOT / 'integrations/host'),
                        str(ROOT / 'integrations/host/spotidisc_host.c'),
                        str(self.root / 'probe.c'), '-o', str(executable)], check=True)
        def busy():
            return subprocess.run([str(executable), str(proc)]).returncode
        self.assertEqual(busy(), 1)
        (proc / '41/cmdline').write_bytes(b'ma-sendspin-other\x00')
        self.assertEqual(busy(), 0)  # full argv0 match, not a prefix
        (proc / '41/cmdline').unlink()
        (proc / '41').rmdir()
        self.assertEqual(busy(), 0)  # stopped, no longer excludes
        proc.rmdir()
        self.assertEqual(busy(), 1)  # unreadable ownership observation

    def test_host_audio_matrix(self):
        executable = self.root / 'host-test'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                        '-I', str(ROOT / 'integrations/host'),
                        str(ROOT / 'integrations/host/spotidisc_host.c'),
                        str(ROOT / 'integrations/tests/host_policy_test.c'), '-o', str(executable)], check=True)
        subprocess.run([str(executable)], check=True)


if __name__ == '__main__':
    unittest.main()
