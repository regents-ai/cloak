#!/usr/bin/env bash
# Keep the existing stable default and output path used by app/publish.sh.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
if [[ -n "${CLOAK_BUILD_JOBS:-}" ]]; then
    export CARGO_BUILD_JOBS="$CLOAK_BUILD_JOBS"
fi
exec "$root/desktop/scripts/release_macos_gpui.sh" --stable --out-dir "$root/app/build/release" \
    --notes "$root/app/release-notes.md" "$@"
