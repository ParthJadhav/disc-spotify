#!/usr/bin/env python3
"""Exercise the ABI gate against mutated real build outputs."""
import importlib.util
from pathlib import Path
import struct
import sys
import tempfile

spec = importlib.util.spec_from_file_location('check_mips_elf', Path(__file__).with_name('check-mips-elf.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
source, mode = Path(sys.argv[1]), sys.argv[2]
module.check(source, mode)
original = source.read_bytes()
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory) / 'mutant'
    def rejected(data):
        path.write_bytes(data)
        try:
            module.check(path, mode)
        except (ValueError, IndexError, struct.error):
            return
        raise AssertionError('invalid ELF accepted')
    data = bytearray(original)
    struct.pack_into('<H', data, 16, 3)
    rejected(data)
    data = bytearray(original)
    phoff = struct.unpack_from('<I', original, 28)[0]
    for i in range(struct.unpack_from('<H', original, 44)[0]):
        offset = phoff + i * 32
        if struct.unpack_from('<I', data, offset)[0] == 1:
            struct.pack_into('<I', data, offset, 0)
    rejected(data)
    for mask in (0x400, 0x1000, 0x10000000):
        data = bytearray(original)
        struct.pack_into('<I', data, 36, struct.unpack_from('<I', data, 36)[0] ^ mask)
        rejected(data)
    phoff = struct.unpack_from('<I', original, 28)[0]
    for kind in (2, 3):
        data = bytearray(original)
        struct.pack_into('<I', data, phoff, kind)
        rejected(data)
    data = bytearray(original)
    for i in range(struct.unpack_from('<H', original, 44)[0]):
        offset = phoff + i * 32
        if struct.unpack_from('<I', original, offset)[0] == 0x70000003:
            struct.pack_into('<I', data, offset + 4, 0)
            rejected(data)
            break
    shoff = struct.unpack_from('<I', original, 32)[0]
    size, count = struct.unpack_from('<HH', original, 46)
    for i in range(count):
        row = struct.unpack_from('<10I', original, shoff + i * size)
        if row[1] == 0x7000002a:  # SHT_MIPS_ABIFLAGS
            data = bytearray(original)
            data[row[4] + 7] = 3 if mode == 'hard' else 6
            rejected(data)
            break
    else:
        raise AssertionError('missing ABI section')
    for length in (0, 7, 40, len(original) // 2):
        rejected(original[:length])
    path.write_bytes(original)
    path.chmod(0o4755)
    try:
        module.check(path, mode)
    except ValueError:
        pass
    else:
        raise AssertionError('setuid ELF accepted')
print('ABI gate mutation checks passed')
