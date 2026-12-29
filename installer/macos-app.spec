"""Run through package_release.py --platform macos-arm64 --app on macOS."""
import os
import sys
import sysconfig
from pathlib import Path
from PyInstaller.utils.hooks import collect_submodules, copy_metadata

sys.path.insert(0, str(Path(SPECPATH).parent))
from scripts.notices.macos import add_notices, verify_notices

stage = Path(os.environ['SPOTIDISC_STAGE']).resolve()
installer = stage / 'installer'
image = stage / 'firmware/image'
upstream = image / 'upstream'
sys.path.insert(0, str(installer))
from product import PRODUCT_NAME
name = f'{PRODUCT_NAME} Installer'
# Retain licenses and complete corresponding source alongside the exact release
# components. Mach-O tools stay DATA: upstream's private @loader_path/lib layout
# is already closed and must not be flattened by dependency collection.
datas = [(str(p), str(Path('release') / p.relative_to(stage).parent))
         for p in sorted(stage.rglob('*')) if p.is_file()
         and '__pycache__' not in p.parts and p.name != 'PACKAGE-SHA256.json']
datas += copy_metadata('pyusb') + copy_metadata('pycryptodome')
datas += copy_metadata('pyinstaller')
python_license = Path(sysconfig.get_path('stdlib')) / 'LICENSE.txt'
if not python_license.is_file():
    raise ValueError('Build Python must include its lib/pythonX.Y/LICENSE.txt notice')
datas += [(str(python_license), 'runtime-licenses/python')]
hidden = ['usb.core', 'usb.backend.libusb1', 'diskos_installer.__main__']
hidden += collect_submodules('Crypto', filter=lambda n: not n.startswith('Crypto.SelfTest'))
a = Analysis([str(installer / 'guided_installer.py')],
             pathex=[str(installer), str(image), str(upstream)],
             datas=datas, hiddenimports=hidden,
             excludes=['diskos_installer.gui', 'diskos_installer.gui_theme', 'Crypto.SelfTest'])
expected = add_notices(a.datas, Path(workpath))
pyz = PYZ(a.pure)
exe = EXE(pyz, a.scripts, [], exclude_binaries=True, name=name,
          console=False, target_arch='arm64', strip=False, upx=False)
coll = COLLECT(exe, a.binaries, a.datas, name=name, strip=False, upx=False)
app = BUNDLE(coll, name=name + '.app', bundle_identifier='org.spotidisc.installer',
             icon=str(Path(SPECPATH) / 'art/record.icns'),
             info_plist={'NSHighResolutionCapable': True,
                         'CFBundleShortVersionString': (stage / 'firmware/VERSION').read_text().strip().split('-')[0]})
verify_notices(Path(DISTPATH) / (name + '.app') / 'Contents/Resources', expected)
