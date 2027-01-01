#!/usr/bin/env bash
set -euo pipefail
export CARGO_BUILD_BUILD_DIR="${CARGO_BUILD_BUILD_DIR:-${CARGO_TARGET_DIR:-$(getconf DARWIN_USER_TEMP_DIR)cloak-gpui-pilot}}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(cd "$(dirname "$0")/.." && pwd -P)/target/pilot}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false
nice -n 10 lockf -k /tmp/cloak-build.lock lockf -k /tmp/cloak-gpui-build.lock env -u CARGO_INCREMENTAL \
  cargo +1.100.1 build --frozen -j1 -p cloak-desktop --manifest-path "$(dirname "$0")/../Cargo.toml" \
    --config profile.dev.package.cloak-desktop.incremental=true --bin cloak-desktop --features fixture-pilot,gpui-kit/driver
printf '%s\n' "$CARGO_TARGET_DIR/debug/cloak-desktop"
