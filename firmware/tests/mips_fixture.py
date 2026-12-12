"""Synthetic static O32 ELF for packaging boundary tests; never executed."""
import struct


def hard_elf(size=4096):
    data = bytearray(size)
    data[:7] = b'\x7fELF\x01\x01\x01'
    struct.pack_into('<HH', data, 16, 2, 8)
    struct.pack_into('<III', data, 28, 52, 192, 0x70001400)
    struct.pack_into('<6H', data, 40, 52, 32, 2, 40, 3, 1)
    struct.pack_into('<8I', data, 52, 1, 0, 0, 0, size, size, 5, 4096)
    struct.pack_into('<8I', data, 84, 0x70000003, 116, 0, 0, 24, 24, 4, 8)
    struct.pack_into('<H6B', data, 116, 0, 32, 2, 1, 2, 0, 6)
    names = b'\0.shstrtab\0.MIPS.abiflags\0'
    data[140:140 + len(names)] = names
    struct.pack_into('<10I', data, 232, 1, 3, 0, 0, 140, len(names), 0, 0, 1, 0)
    struct.pack_into('<10I', data, 272, 11, 0x7000002a, 0, 0, 116, 24, 0, 0, 8, 24)
    return data


def component_elf(name, size=4096):
    data = hard_elf(size)
    if name in ('mq_ui', 'diskos-artdec', 'disc-update'):
        data[121], data[123] = 0, 3
    return data
