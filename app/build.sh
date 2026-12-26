#!/usr/bin/env bash
# Compatibility entry point for the Rust desktop builder.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
builder="$root/desktop/scripts/build_macos_dev.sh"
if [[ -n "${CLOAK_BUILD_JOBS:-}" ]]; then
    export CARGO_BUILD_JOBS="$CLOAK_BUILD_JOBS"
fi
if [[ "${1:-}" == dev ]]; then
    shift
    exec "$builder" "$@"
fi
if [[ "$#" == 0 ]]; then
    exec "$builder" --release --channel prod --no-install --out-bundle "$root/app/build/Cloak.app" --with-wallet
fi
exec "$builder" "$@"
