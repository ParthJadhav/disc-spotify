#!/usr/bin/env bash
# Package only our components/source and pinned diskOS tools. Never FiiO files.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
exec python3 "$ROOT/installer/package_release.py" "$@"
