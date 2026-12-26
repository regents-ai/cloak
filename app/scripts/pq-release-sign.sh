#!/usr/bin/env bash
# Same signing commands and login Keychain entry as earlier Mac releases.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
exec cargo run --quiet --locked --manifest-path "$root/core/Cargo.toml" -p cloak-release-sign -- "$@"
