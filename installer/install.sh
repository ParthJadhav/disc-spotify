#!/bin/sh
# Portable release entry point. Keep the caller's working directory for relative zip paths.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
if [ ! -f "$root/PACKAGE-SHA256.json" ]; then
    echo "Extract the complete installer zip and run install.sh from there." >&2
    exit 1
fi
case ${1:-} in
    -h|--help)
        echo 'Usage: sh install.sh [install | restore-stock | build] [--download | --firmware FILE.zip]'
        exit 0 ;;
    install|restore-stock|build) ;;
    ''|--*) set -- install "$@" ;;
    *) echo 'Choose install, restore-stock or build. See sh install.sh --help.' >&2; exit 2 ;;
esac
if ! python3 -I -c 'import sys, venv; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; then
    echo "Install Python 3.10 or newer with venv, then try again." >&2
    exit 1
fi
if [ "$1" != build ]; then
    echo "Back up your files and charge the DISC."
    if [ "$1" = install ]; then
        echo "The DISC must already run full official FiiO V2.57, including kernel and recovery."
    else
        echo "Restore keeps your files and Spotify login. Sign out on the DISC first to remove it."
    fi
    echo "Power it off, hold Volume Down and connect USB. You will confirm before writing."
fi
echo "Preparing the installer in a temporary Python environment…"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 -I -m venv "$work"
"$work/bin/python" -I -m pip install --quiet --disable-pip-version-check --only-binary=:all: \
    --require-hashes -r "$root/installer/requirements.txt"
"$work/bin/python" -B "$root/installer/disc_installer.py" "$@"
