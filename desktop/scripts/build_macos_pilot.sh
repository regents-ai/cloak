#!/usr/bin/env bash
set -euo pipefail

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR%/}/cloak-gpui-pilot}"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
nice -n 10 lockf -k /tmp/cloak-build.lock lockf -k /tmp/cloak-gpui-build.lock \
  cargo +1.100.1 build --frozen -j1 --manifest-path "$(dirname "$0")/../Cargo.toml" \
    -p cloak-desktop --bin cloak-desktop --features fixture-pilot,gpui-kit/driver
printf '%s\n' "$CARGO_TARGET_DIR/debug/cloak-desktop"
