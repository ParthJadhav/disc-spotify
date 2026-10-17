#!/usr/bin/env bash
# Compatibility entry point: preserve the historical soft SDK selection.
set -euo pipefail
export DISC_FLOAT=${DISC_FLOAT:-soft}
exec "$(dirname "$0")/build-mips-sdk.sh" "$@"
