#!/usr/bin/env bash
# Exports `wallet/lean-interop` as a completely standalone, self-contained
# `cloak-lean-interop` MIT OR Apache-2.0 open-source repository (zero dependency
# on the parent Cloak workspace) and optionally runs `cargo test --all-features`
# inside the exported directory to prove standalone buildability.
#
# Usage:
#   ./scripts/export_cloak_lean_interop.sh /path/to/export/cloak-lean-interop [--verify]

set -euo pipefail

if [ $# -lt 1 ]; then
  echo "usage: $0 <target-dir> [--verify]" >&2
  exit 2
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/wallet/lean-interop"
DEST="$1"
VERIFY="${2:-}"

rm -rf "$DEST"
mkdir -p "$DEST"

cp -R "$SRC/src" "$DEST/src"
cp -R "$SRC/tests" "$DEST/tests"
cp -R "$SRC/fixtures" "$DEST/fixtures"
if [ -d "$SRC/benchmarks" ]; then
  cp -R "$SRC/benchmarks" "$DEST/benchmarks"
fi
cp "$SRC/README.md" "$DEST/README.md"
cp "$SRC/LICENSE-MIT" "$DEST/LICENSE-MIT"
cp "$SRC/LICENSE-APACHE" "$DEST/LICENSE-APACHE"
cp "$ROOT/wallet/rust-toolchain.toml" "$DEST/rust-toolchain.toml"

mkdir -p "$DEST/.github/workflows"
cat > "$DEST/.github/workflows/ci.yml" <<'EOF'
name: CI & Cross-Platform Benchmarks

on:
  push:
    branches: [main]
  pull_request:
  workflow_dispatch:

jobs:
  test-and-bench:
    name: ${{ matrix.label }}
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        include:
          - label: linux-x86_64
            os: ubuntu-latest
            rustflags: ""
          - label: windows-x86_64-avx2
            os: windows-latest
            rustflags: "-C target-feature=+avx2"
          - label: macos-apple-silicon
            os: macos-latest
            rustflags: ""
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@master
        with:
          toolchain: 1.97.1
      - name: Test (--release --all-features)
        env:
          RUSTFLAGS: ${{ matrix.rustflags }}
        run: cargo test --release --all-features -- --nocapture
      - name: Benchmark (csp-benchmarks + leanBench JSON)
        env:
          RUSTFLAGS: ${{ matrix.rustflags }}
        run: cargo run --release --features bench-harness --bin cloak-lean-bench -- --runs 5 --out bench-${{ matrix.label }}.json
EOF

# Rewrite workspace-inherited dependency specs into explicit standalone pins.
sed \
  -e 's/alloy = { workspace = true, features = \["std", "eips", "signer-mnemonic"\] }/alloy = { version = "2.4.1", default-features = false, features = ["std", "eips", "signer-mnemonic"] }/' \
  -e 's/serde_json = { workspace = true }/serde_json = "1.0.151"/' \
  -e 's/tokio = { workspace = true, features = \["macros", "rt-multi-thread", "time"\] }/tokio = { version = "1.53.1", features = ["macros", "rt-multi-thread", "time"] }/' \
  -e 's/tokio = { workspace = true, features = \["io-util", "macros", "net", "rt-multi-thread", "time"\] }/tokio = { version = "1.53.1", features = ["io-util", "macros", "net", "rt-multi-thread", "time"] }/' \
  "$SRC/Cargo.toml" > "$DEST/Cargo.toml"

# Copy workspace Cargo.lock so standalone builds remain reproducible.
cp "$ROOT/wallet/Cargo.lock" "$DEST/Cargo.lock"

cat > "$DEST/.gitignore" <<'EOF'
/target
.DS_Store
EOF

echo "Exported standalone cloak-lean-interop repository to: $DEST"

if [ "$VERIFY" = "--verify" ]; then
  echo "Verifying standalone build & test (zero parent workspace)..."
  (cd "$DEST" && nice -n 10 cargo test --release --all-features -j 6)
fi
