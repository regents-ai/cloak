#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(cd "$1" && pwd)"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
target="${CARGO_TARGET_DIR:-$root/desktop/target}"
"$root/desktop/helpers/macos-dictate/build.sh" "$out/cloak-dictate"
cargo build --locked --manifest-path "$root/desktop/Cargo.toml" --target-dir "$target" \
  -p cloak-desktop-service --example media_text_baseline
/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)' \
  "$target/debug/examples/media_text_baseline" "$work" "$out/cloak-dictate"
