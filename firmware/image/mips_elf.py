"""Pure Python deployment ABI gate, shared by builds, installer and OTA."""
import struct
from pathlib import Path


def check_artifact(path, *, payload=None):
    """The UI, art decoder and updater always use the stock soft-float ABI.
    For Rust binaries use the build's FLOAT label, never the packaging
    shell's DISC_FLOAT. Supply payload to validate the exact bytes to sign.

    Old hard-float installers omitted labels. Keep those usable, but still
    require the ELF to pass the hard-float gate when the label is absent.
    """
    path = Path(path)
    if path.name in ('mq_ui', 'diskos-artdec', 'disc-update'):
        return check(path, 'soft', payload=payload)
    label = path.with_name('FLOAT')
    mode = 'hard'
    if label.is_symlink() or (label.exists() and not label.is_file()):
        raise ValueError(f'{label}: FLOAT must be a regular non-symlink file')
    if label.exists():
        with label.open('rb') as stream:
            data = stream.read(7)
        modes = {b'hard': 'hard', b'hard\n': 'hard', b'hard\r\n': 'hard',
                 b'soft': 'soft', b'soft\n': 'soft', b'soft\r\n': 'soft'}
        if data not in modes:
            raise ValueError(f'{label}: FLOAT must contain soft or hard')
        mode = modes[data]
    return check(path, mode, payload=payload)


def check(path, mode, *, payload=None):
    path = Path(path)
    if mode not in ("soft", "hard"):
        raise ValueError("float mode must be soft or hard")
    data = path.read_bytes() if payload is None else payload
    def require(ok, message):
        if not ok:
            raise ValueError(f'{path}: {message}')
    require(len(data) >= 52, 'truncated ELF header')
    require(struct.unpack_from('<H', data, 16)[0] == 2, 'expected ET_EXEC')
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
    require(1 in types, 'missing PT_LOAD')
    for kind, offset, _, _, file_size, memory_size, _, _ in programs:
        if kind == 1:
            require(file_size <= memory_size, 'PT_LOAD exceeds memory extent')
            require(offset + file_size <= len(data), 'truncated PT_LOAD')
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
    require(abi[0][4] + 24 <= len(data), 'truncated ABI flags')
    version, isa, rev, gpr, cpr1, cpr2, fp = struct.unpack_from('<H6B', data, abi[0][4])
    require((version, isa, rev, gpr) == (0, 32, 2, 1), 'unexpected ISA/GPR ABI')
    require(fp == (6 if mode == 'hard' else 3), f'unexpected fp_abi={fp}')
    require(cpr1 == (2 if mode == 'hard' else 0), 'unexpected FPU register width')
    require(not path.stat().st_mode & 0o6000, 'setuid/setgid deployment artifact')
    return {'file': str(path), 'float': mode, 'e_flags': hex(flags), 'isa': isa,
            'revision': rev, 'fp_abi': fp, 'static': True, 'setuid_setgid': False}


