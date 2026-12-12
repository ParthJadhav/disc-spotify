"""Preserve and check runtime notices as part of the PyInstaller build."""
from hashlib import sha256
import json
from pathlib import Path
import platform
import re


# license.terms at github.com/tcltk/{tcl,tk}/blob/core-9-0-3/license.terms.
# Compared byte for byte against the core tags for every version in VERIFIED.
TERMS = {
    'tcl': 'c0a69a2bfd757361ec7e6143973b103c90409316b49e9c88db26ad6388e79f16',
    'tk': '2cde822b93ca16ae535c954b7dfe658b4ad10df2a193628d1b358f1765e8b198',
}
VERIFIED = {f'8.6.{n}' for n in range(8, 19)} | {f'9.0.{n}' for n in range(5)} | {'9.1.0'}


def add_notices(data, work):
    """Read the actual Analysis DATA entries before COLLECT and BUNDLE."""
    sources = {name: Path(source) for name, source, kind in data if kind == 'DATA'}
    index = {}

    def record(component, version, name):
        if name not in sources or not sources[name].is_file() or not sources[name].stat().st_size:
            raise ValueError(f'Missing or empty runtime notice for {component}: {name}')
        digest = sha256(sources[name].read_bytes()).hexdigest()
        index[component] = {'path': name, 'version': version, 'sha256': digest}

    record('python', platform.python_version(), 'runtime-licenses/python/LICENSE.txt')
    for package, license_name in [('pyusb', 'LICENSE'), ('pycryptodome', 'LICENSE.rst'),
                                  ('pyinstaller', 'licenses/COPYING.txt')]:
        pattern = re.compile(rf'{package}-([0-9.]+)\.dist-info/{re.escape(license_name)}')
        matches = [match for name in sources if (match := pattern.fullmatch(name))]
        if len(matches) != 1:
            raise ValueError(f'Expected one runtime notice for {package}')
        record(package, matches[0][1], matches[0][0])

    for package, script in [('tcl', 'init.tcl'), ('tk', 'tk.tcl')]:
        folder = f'_{package}_data'
        entry = sources.get(f'{folder}/{script}')
        if not entry:
            raise ValueError(f'Missing {package} startup script in frozen application')
        # Tk and Tcl can have different patch versions. Read the bundled scripts
        # without running them or trying to create a Tk window on the builder.
        match = re.search(rb'^package require -exact +' + package.encode() + rb' +([0-9.]+) *\r?$',
                          entry.read_bytes(), re.M | re.I)
        if not match:
            raise ValueError(f'Unknown {package} version in {script}')
        version = match[1].decode()
        name = f'{folder}/license.terms'
        if name not in sources:
            fallback = Path(__file__).parent / 'upstream' / f'{package}-license.terms'
            if version not in VERIFIED or sha256(fallback.read_bytes()).hexdigest() != TERMS[package]:
                raise ValueError(f'No verified {package} {version} notice. Supply license.terms '
                                 f'beside {script} or review the upstream terms.')
            sources[name] = fallback
            data.append((name, str(fallback), 'DATA'))
        record(package, version, name)

    path = work / 'index.json'
    path.write_text(json.dumps(index, indent=2, sort_keys=True) + '\n')
    name = 'runtime-licenses/index.json'
    data.append((name, str(path), 'DATA'))
    return {name: sha256(path.read_bytes()).hexdigest(),
            **{item['path']: item['sha256'] for item in index.values()}}


def verify_notices(resources, expected):
    """Fail before signing if bundle assembly dropped or altered any notice."""
    for name, digest in expected.items():
        path = resources / name
        if not path.is_file() or path.is_symlink() or sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f'Missing or changed frozen app notice: {name}')
