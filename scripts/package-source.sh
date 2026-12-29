#!/usr/bin/env bash
# Run from the repository root. Only committed files belong in a source preview.
set -euo pipefail
out=${1:?usage: scripts/package-source.sh NEW_DIRECTORY}
commit=$(git rev-parse --verify HEAD)
prefix="riffnook-${commit:0:12}"
archive="$prefix.tar.gz"

mkdir "$out"
git archive --format=tar --prefix="$prefix/" "$commit" | gzip -n > "$out/$archive"
cd "$out"
tar -tzf "$archive" > files
for file in LICENSE THIRD_PARTY.md ui/COPYING helper/COPYING firmware/image/upstream/NOTICE.md; do
  grep -Fxq "$prefix/$file" files || { echo "Missing $file" >&2; exit 1; }
done
rm files
shasum -a 256 "$archive" > SHA256SUMS
shasum -a 256 -c SHA256SUMS
