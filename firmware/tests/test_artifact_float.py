"""Artifact labels choose the ABI; they never bypass ELF validation."""
import os
import struct
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'image'))
import mips_elf
from mips_fixture import hard_elf


class ArtifactFloat(unittest.TestCase):
    def test_legacy_unlabelled_hard_binary_ignores_environment(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'binary'
            path.write_bytes(hard_elf())
            with patch.dict(os.environ, {'DISC_FLOAT': 'soft'}):
                self.assertEqual(mips_elf.check_artifact(path)['float'], 'hard')

    def test_label_and_elf_must_agree(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'binary'
            label = path.with_name('FLOAT')
            for mode in ('soft', 'hard'):
                elf = hard_elf()
                if mode == 'soft':
                    elf[121], elf[123] = 0, 3
                path.write_bytes(elf)
                label.write_text(mode + '\n')
                self.assertEqual(mips_elf.check_artifact(path)['float'], mode)
                label.write_text(('hard' if mode == 'soft' else 'soft') + '\n')
                with self.assertRaisesRegex(ValueError, 'fp_abi'):
                    mips_elf.check_artifact(path)
            elf[121], elf[123] = 0, 3
            path.write_bytes(elf)
            label.unlink()
            with self.assertRaisesRegex(ValueError, 'fp_abi'):
                mips_elf.check_artifact(path)

    def test_invalid_load_ranges(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'binary'
            for filesz, memsz in [(4097, 4097), (4096, 4095)]:
                with self.subTest(filesz=filesz, memsz=memsz):
                    data = hard_elf()
                    struct.pack_into('<II', data, 52 + 16, filesz, memsz)
                    path.write_bytes(data)
                    with self.assertRaisesRegex(ValueError, 'PT_LOAD'):
                        mips_elf.check_artifact(path)

    def test_invalid_labels_are_not_treated_as_legacy(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'binary'
            path.write_bytes(hard_elf())
            label = path.with_name('FLOAT')
            for data in (b'', b'HARD\n', b'hard\nsoft\n', b'\xff', b' hard\n', b'x' * 4096):
                label.write_bytes(data)
                with self.assertRaisesRegex(ValueError, 'FLOAT'):
                    mips_elf.check_artifact(path)
            label.unlink()
            for target in (path, path.with_name('missing')):
                label.symlink_to(target)
                with self.assertRaisesRegex(ValueError, 'FLOAT'):
                    mips_elf.check_artifact(path)
                label.unlink()
            label.mkdir()
            with self.assertRaisesRegex(ValueError, 'FLOAT'):
                mips_elf.check_artifact(path)
