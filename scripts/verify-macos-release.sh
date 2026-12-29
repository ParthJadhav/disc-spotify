#!/usr/bin/env bash
# Check the final distribution archive, including relocation, without touching USB.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${DISC_UPDATE_PUBLIC_KEY:?Set the release public key used for packaging}"
: "${DISC_BASE_EPOCH:?Set the release base epoch}"
unset DISC_DEV_KEY DISC_DEV_SSH
version=$(cat firmware/VERSION)
name=$(python3 -B -c 'from installer.product import PRODUCT_NAME; print(PRODUCT_NAME)')' Installer'
zip="disc-spotify-$version-app-macos-arm64.zip"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
(
  cd dist
  shasum -a 256 -c SHA256SUMS
  for asset in "$zip" "disc-spotify-$version-installer-macos-arm64.zip" \
      "disc-spotify-$version-components.tar.gz" "disc-spotify-$version-source.tar.gz"; do
    digest=$(shasum -a 256 "$asset")
    grep -Fxq "$digest" SHA256SUMS || { echo "Missing checksum for $asset" >&2; exit 1; }
  done
  ditto -x -k "$zip" "$work"
)
app="$work/$name.app"
codesign --verify --deep --strict "$app"
xcrun stapler validate "$app"
spctl --assess --type execute "$app"
python3 -B - "$app/Contents/Resources/release" "$work" <<'PY'
from pathlib import Path
import sys
sys.path.insert(0, 'firmware/image')
import recipe
from scripts import build_receipt

root = Path.cwd()
release = Path(sys.argv[1])
commit = build_receipt.clean_commit(root)
if not commit or (release / 'SOURCE_COMMIT').read_text().strip() != commit:
    raise SystemExit('Installer must match the clean release checkout')
expected = recipe.component_manifest(root)
build_receipt.verify(root, commit, expected)
if recipe.update_trust.read_manifest(release) != expected:
    raise SystemExit('Installer does not match this release build')
recipe.update_trust.check_development_ssh(release, expected)

# Apple signing changes the bundled executables. Test these exact copies.
tools = release / 'firmware/image/upstream/vendor/macos-arm64'
recipe.imagebuild.check_archive_squashfs_tools(
    str(tools / 'mksquashfs'), str(tools / 'unsquashfs'), sys.argv[2])
PY
unset DISC_UPDATE_PUBLIC_KEY DISC_BASE_EPOCH
"$app/Contents/MacOS/$name" --self-check
