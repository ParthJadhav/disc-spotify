"""Build-only preflight. Never fetch, build a real image or touch USB."""
import errno
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import disc_installer as cli


class ImageDestination(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.output = self.root / 'player.bin'
        self.report = self.root / 'player.manifest.json'

    def refused(self, reason):
        with (patch.object(cli.recipe, 'component_manifest', return_value={}),
              patch.object(cli, 'obtain_firmware') as obtain,
              patch.object(cli.recipe, 'build') as build):
            for args in ([], ['--download']):
                with self.subTest(args=args), self.assertRaisesRegex(ValueError, reason):
                    cli.main(['build', '--output', str(self.output), *args])
            obtain.assert_not_called()
            build.assert_not_called()

    def test_existing_image_or_manifest_stops_before_prompt_or_download(self):
        for path in (self.output, self.report):
            with self.subTest(path=path.name):
                path.write_bytes(b'existing')
                self.refused('output exists')
                self.assertEqual(path.read_bytes(), b'existing')
                self.assertEqual(list(self.root.iterdir()), [path])
                path.unlink()

    def test_full_destination_stops_before_download(self):
        usage = shutil.disk_usage(self.root)._replace(free=cli.recipe.imagebuild.IMG_SIZE - 1)
        with patch.object(shutil, 'disk_usage', return_value=usage):
            self.refused('free space.*--output')
        self.assertEqual(list(self.root.iterdir()), [])

    def test_destination_without_hard_links_stops_before_download(self):
        with patch.object(os, 'link', side_effect=OSError(errno.EPERM, 'unsupported')):
            self.refused('hard links.*--output')
        self.assertEqual(list(self.root.iterdir()), [])

    def test_recheck_space_if_download_fills_destination_volume(self):
        usage = shutil.disk_usage(self.root)
        size = cli.recipe.imagebuild.IMG_SIZE
        with (patch.object(cli.recipe, 'component_manifest', return_value={}),
              patch.object(cli, 'obtain_firmware', return_value=Path('fixture.zip')) as obtain,
              patch.object(cli.recipe, 'verify_firmware'),
              patch.object(shutil, 'disk_usage', side_effect=[usage._replace(free=size),
                                                            usage._replace(free=size - 1)]),
              patch.object(cli.recipe.imagebuild, 'extract_stock_rootfs') as extract):
            with self.assertRaisesRegex(ValueError, 'free space'):
                cli.main(['build', '--output', str(self.output), '--download'])
            obtain.assert_called_once()
            extract.assert_not_called()
        self.assertEqual(list(self.root.iterdir()), [])

    def test_direct_build_also_stops_before_extracting(self):
        with (patch.object(cli.recipe, 'verify_firmware'),
              patch.object(cli.recipe, 'component_manifest', return_value={}),
              patch.object(os, 'link', side_effect=OSError(errno.EPERM, 'unsupported')),
              patch.object(cli.recipe.imagebuild, 'extract_stock_rootfs', side_effect=AssertionError('extracted'))):
            with self.assertRaisesRegex(ValueError, 'hard links'):
                cli.recipe.build('fixture.zip', self.output)
        self.assertEqual(list(self.root.iterdir()), [])
