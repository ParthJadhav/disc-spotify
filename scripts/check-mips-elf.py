#!/usr/bin/env python3
"""Fail closed unless a deployment ELF is static MIPS32r2 O32 NaN2008."""
import argparse
import json
import struct
from pathlib import Path


def check(path, mode):
    data = path.read_bytes()
    def require(ok, message):
        if not ok:
            raise ValueError(f'{path}: {message}')
    require(data[:7] == b'\x7fELF\x01\x01\x01', 'expected ELF32 little endian')
    require(struct.unpack_from('<H', data, 18)[0] == 8, 'expected MIPS')
    flags = struct.unpack_from('<I', data, 36)[0]
    require(flags & 0xf0000000 == 0x70000000, 'expected EF_MIPS_ARCH_32R2')
    require(flags & 0xf000 == 0x1000 and not flags & 0x20, 'expected O32')
    require(flags & 0x400, 'missing EF_MIPS_NAN2008')
    phoff, shoff = struct.unpack_from('<II', data, 28)
    phsize, phnum, shsize, shnum, names = struct.unpack_from('<5H', data, 42)
    require(phsize == 32 and shsize == 40, 'invalid header sizes')
    require(phoff + phsize * phnum <= len(data), 'truncated program headers')
    programs = [struct.unpack_from('<8I', data, phoff + phsize * i) for i in range(phnum)]
    types = [row[0] for row in programs]
    require(0x70000003 in types, 'missing PT_MIPS_ABIFLAGS for kernel FP mode selection')
    require(3 not in types and 2 not in types, 'PT_INTERP/PT_DYNAMIC: not a static executable')
    require(shoff + shsize * shnum <= len(data) and names < shnum, 'invalid section table')
    rows = [struct.unpack_from('<10I', data, shoff + shsize * i) for i in range(shnum)]
    strings = rows[names]
    strings = data[strings[4]:strings[4] + strings[5]]
    abi = [r for r in rows if strings[r[0]:].split(b'\0', 1)[0] == b'.MIPS.abiflags']
    require(len(abi) == 1 and abi[0][5] == 24, 'missing/invalid .MIPS.abiflags')
    kernel_abi = [row for row in programs if row[0] == 0x70000003]
    require(len(kernel_abi) == 1 and (kernel_abi[0][1], kernel_abi[0][4]) ==
            (abi[0][4], abi[0][5]), 'kernel ABI header differs from section')
    version, isa, rev, gpr, cpr1, cpr2, fp = struct.unpack_from('<H6B', data, abi[0][4])
    require((version, isa, rev, gpr) == (0, 32, 2, 1), 'unexpected ISA/GPR ABI')
    require(fp == (6 if mode == 'hard' else 3), f'unexpected fp_abi={fp}')
    require(cpr1 == (2 if mode == 'hard' else 0), 'unexpected FPU register width')
    require(not path.stat().st_mode & 0o6000, 'setuid/setgid deployment artifact')
    return {'file': str(path), 'float': mode, 'e_flags': hex(flags), 'isa': isa,
            'revision': rev, 'fp_abi': fp, 'static': True, 'setuid_setgid': False}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--float', choices=['soft', 'hard'], required=True)
    parser.add_argument('elf', type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(check(args.elf, args.float), sort_keys=True))
    except (ValueError, IndexError, struct.error) as error:
        parser.exit(1, f'{error}\n')
