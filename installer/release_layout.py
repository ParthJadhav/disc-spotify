"""Location of the installer data, separate from native host executables."""
from pathlib import Path
import sys


def release_root():
    if not getattr(sys, 'frozen', False):
        return Path(__file__).resolve().parents[1]
    base = Path(sys._MEIPASS)
    # In a macOS .app, PyInstaller mirrors data into Frameworks with
    # symlinks. Validate the original regular files in Resources instead.
    if sys.platform == 'darwin' and base.name == 'Frameworks':
        base = base.parent / 'Resources'
    return base / 'release'
