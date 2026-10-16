"""Select the cross GCC unwinder when rebuilding Rust's musl stdlib.

The toolchain is C-only and provides libgcc_eh.a, not LLVM libunwind.a.
This selects a real implementation; it does not stub unwinding symbols.
Applied only inside the pinned Rust Docker image, never to the host toolchain.
"""
from pathlib import Path
import subprocess
sysroot = subprocess.check_output(['rustc', '--print', 'sysroot'], text=True).strip()
version = subprocess.check_output(['rustc', '--version'], text=True).split()[1]
if version != '1.96.1':
    raise SystemExit('Expected pinned rustc 1.96.1')
path = Path(sysroot) / 'lib/rustlib/src/rust/library/unwind/src/lib.rs'
original = path.read_text()
needle = '''    _ => {
        #[link(name = "unwind", kind = "static", modifiers = "-bundle", cfg(target_feature = "crt-static"))]
        #[link(name = "gcc_s", cfg(all(not(target_feature = "crt-static"), not(target_arch = "hexagon"))))]'''
replacement = needle.replace('name = "unwind"', 'name = "gcc_eh"')
if replacement in original:
    raise SystemExit(0)  # The pinned build image already applies this patch.
if original.count(needle) != 1:
    raise SystemExit('Pinned Rust musl unwind selection no longer matches')
path.write_text(original.replace(needle, replacement))
