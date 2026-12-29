"""Windows onedir entry. A supervised flash child must never open a GUI."""
from pathlib import Path
import sys
import tempfile
import traceback

import guided_installer as gui
from diskos_installer import flash_child, gui_entry, service


def self_check(firmware=None):
    """Run on the extracted release without connecting or probing a player."""
    cli = gui.cli
    cli.require_flash_host()
    cli.check_install_components()
    service.require_firmware_dependencies()
    bundle = cli.recipe.bundle
    flash_child.bundled_tool()
    bundle.verify_windows_driver_bundle()
    with tempfile.TemporaryDirectory(prefix='Installer test ') as work:
        cli.recipe.imagebuild.check_archive_squashfs_tools(
            bundle.native('mksquashfs'), bundle.native('unsquashfs'), work)
        if firmware is not None:
            cli.recipe.build(firmware, Path(work) / 'test.bin')
    import tkinter
    root = tkinter.Tk()
    try:
        gui.App(root)
        root.update_idletasks()
    finally:
        root.destroy()


def main(argv):
    if argv and argv[0] == flash_child.CHILD_MODE:
        # Upstream reconstructs inherited pipes in windowed builds, then checks
        # the live parent, job, image, writer, plan and device before launch.
        return gui_entry.main(argv)
    if argv == ['--self-check'] or (len(argv) == 2 and argv[0] == '--check-image'):
        try:
            self_check(Path(argv[1]) if len(argv) == 2 else None)
        except Exception:
            with gui_entry._child_stream(-12, False) as errors:
                traceback.print_exc(file=errors)
            return 1
        return 0
    if argv:
        return 2
    return gui.main()


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
