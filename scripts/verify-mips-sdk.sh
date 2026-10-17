#!/bin/sh
# Runs inside the build container; compiler defaults must match the SDK mode.
set -eu
compiler=/stage/sdk/bin/$SDK_TRIPLE-gcc
"$compiler" -dM -E - </dev/null > "$1/sdk-macros.txt"
if [ "$DISC_FLOAT" = hard ]; then
  grep -qx '#define __mips_fpr 64' "$1/sdk-macros.txt"
  grep -qx '#define __mips_nan2008 1' "$1/sdk-macros.txt"
fi
: > "$1/sdk-sha256.txt"
for name in libc.a libgcc.a crt1.o; do
  path=$("$compiler" -print-file-name="$name")
  test -f "$path"
  sha256sum "$path" >> "$1/sdk-sha256.txt"
done
