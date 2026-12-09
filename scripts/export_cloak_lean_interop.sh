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
      - name: Test (--no-default-features, fail-closed)
        run: cargo test --no-default-features -- --nocapture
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

# Emit deterministic export-manifest.json pinning commit SHA, Cargo.lock SHA-256,
# upstream revs, declared features, and sorted file checksums.
python3 - "$ROOT" "$DEST" <<'PY'
import hashlib, json, re, subprocess, sys
from pathlib import Path

root, dest = Path(sys.argv[1]), Path(sys.argv[2])
commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
lock_sha = hashlib.sha256((dest / "Cargo.lock").read_bytes()).hexdigest()
cargo_txt = (dest / "Cargo.toml").read_text(encoding="utf-8")

feat_sec = re.search(r'^\[features\]\s*\n(.*?)(?=^\[|\Z)', cargo_txt, flags=re.MULTILINE | re.DOTALL)
features = sorted(re.findall(r'^([a-z0-9_-]+)\s*=\s*\[', feat_sec.group(1), flags=re.MULTILINE)) if feat_sec else []
pinned_revs = {}
for dep, rev in re.findall(r'^([a-z0-9_]+)\s*=\s*\{[^}]*rev\s*=\s*"([0-9a-f]+)"', cargo_txt, flags=re.MULTILINE):
    pinned_revs[dep] = rev

checksums = {}
for p in sorted(dest.rglob("*")):
    if p.is_file() and p.name != "export-manifest.json":
        rel = p.relative_to(dest).as_posix()
        checksums[rel] = hashlib.sha256(p.read_bytes()).hexdigest()

manifest = {
    "schema": "cloak-lean-interop/export-manifest/v1",
    "sourceCommitSha": commit,
    "cargoLockSha256": lock_sha,
    "pinnedRevs": dict(sorted(pinned_revs.items())),
    "enabledFeatures": features,
    "fileChecksumsSha256": checksums,
}
(dest / "export-manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
PY

cat > "$DEST/.gitignore" <<'EOF'
/target
.DS_Store
EOF

echo "Exported standalone cloak-lean-interop repository to: $DEST (with export-manifest.json)"

if [ "$VERIFY" = "--verify" ]; then
  echo "Verifying standalone build & test (fail-closed --no-default-features + --all-features)..."
  (cd "$DEST" && nice -n 10 cargo test --no-default-features -j 6)
  (cd "$DEST" && nice -n 10 cargo test --release --all-features -j 6)
fi
