#!/usr/bin/env bash
# Build one macOS helper with the deployment target of its host app.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bin="$1"
arch="$2"
export MACOSX_DEPLOYMENT_TARGET="$3"
dest="$4"
shift 4

case "${arch}" in
    arm64|aarch64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) echo "Unsupported macOS architecture: ${arch}" >&2; exit 1 ;;
esac

out="${CARGO_TARGET_DIR:-${here}/target}"
cargo rustc --manifest-path "${here}/Cargo.toml" --locked --release \
    --target "${target}" --target-dir "${out}" --bin "${bin}" -- "$@"
install -m 0755 "${out}/${target}/release/${bin}" "${dest}"
