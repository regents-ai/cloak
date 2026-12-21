#!/usr/bin/env bash
# Dev-only helper: builds or verifies a SHA-256-pinned `seal` (`seal-cli`) runtime binary
# from upstream `Polylog-Labs/seal-mono-repo` for Cloak's Sepolia testnet preview.
#
# NEVER bundled into production `Cloak.app` (enforced by `scripts/verify_prod_exclusion.py`).
set -euo pipefail

PINNED_REPO="Polylog-Labs/seal-mono-repo"
PINNED_COMMIT="88d78416b386df8015bc958e6c92d3acb9c9545c"
SEPOLIA_CHAIN_ID=11155111

usage() {
  cat <<'EOF'
Usage:
  scripts/build_seal_dev_runtime.sh --verify-only <binary-path> <expected-sha256> [--manifest <out.json>]
  scripts/build_seal_dev_runtime.sh --repo <seal-mono-repo-dir> --out-dir <owner-only-dir> [--allow-unpinned-dev] [--pack] [--archive-base-url <url>]

Notes:
  - Sepolia testnet preview only. Never ship `seal` inside production Cloak.app.
  - With `--pack`, also packages `anon_funds_seal.tar.gz` + `anon_funds_seal.manifest-fragment.json` for Cloak's on-demand Runtime Packs installer.
  - Refuses symlinks, world-writable files, and unpinned upstream commits unless --allow-unpinned-dev is set.
EOF
}

sha256_file() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    sha256sum "$1" | awk '{print $1}'
  fi
}

verify_regular_binary() {
  local bin_path="$1"
  local expected="$2"
  local manifest_out="${3:-}"
  if [[ -L "$bin_path" ]]; then
    echo "error: refused symbolic link binary: $bin_path" >&2
    exit 1
  fi
  if [[ ! -f "$bin_path" || ! -x "$bin_path" ]]; then
    echo "error: binary must be a regular executable file: $bin_path" >&2
    exit 1
  fi
  if ! python3 -c 'import os, stat, sys; m = stat.S_IMODE(os.lstat(sys.argv[1]).st_mode); sys.exit(1 if (m & 0o002) else 0)' "$bin_path"; then
    echo "error: refused world-writable binary: $bin_path" >&2
    exit 1
  fi
  local norm_expected
  norm_expected="$(printf '%s' "$expected" | tr '[:upper:]' '[:lower:]')"
  if [[ ! "$norm_expected" =~ ^[0-9a-f]{64}$ ]]; then
    echo "error: expected SHA-256 must be 64 hexadecimal characters" >&2
    exit 1
  fi
  local actual size
  actual="$(sha256_file "$bin_path")"
  if [[ "$actual" != "$norm_expected" ]]; then
    echo "error: SHA-256 mismatch (expected $norm_expected, got $actual)" >&2
    exit 1
  fi
  size="$(wc -c < "$bin_path" | tr -d ' ')"
  if [[ -n "$manifest_out" ]]; then
    write_manifest "$manifest_out" "$bin_path" "$actual" "$size" "$PINNED_COMMIT"
  fi
  echo "SEAL_BINARY_VERIFIED sha256=$actual bytes=$size path=$bin_path"
}

write_manifest() {
  local out="$1" bin_path="$2" sha="$3" size="$4" commit="$5"
  if [[ -L "$out" ]]; then
    echo "error: refused symbolic link manifest destination: $out" >&2
    exit 1
  fi
  local tmp="${out}.tmp.$$"
  umask 077
  python3 - "$tmp" "$bin_path" "$sha" "$size" "$commit" "$PINNED_REPO" "$SEPOLIA_CHAIN_ID" <<'PY'
import json, pathlib, sys
tmp, bin_path, sha, size, commit, repo, cid = sys.argv[1:]
doc = {
    "schema": "cloak-seal-dev-runtime/v1",
    "devOnly": True,
    "upstreamRepo": repo,
    "upstreamCommit": commit,
    "chainId": int(cid),
    "binaryPath": bin_path,
    "binarySha256": sha,
    "sizeBytes": int(size),
}
pathlib.Path(tmp).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
PY
  chmod 0600 "$tmp"
  mv -f "$tmp" "$out"
}

MODE=""
REPO_DIR=""
OUT_DIR=""
VERIFY_BIN=""
VERIFY_SHA=""
MANIFEST_OUT=""
ALLOW_UNPINNED=0
BUILD_PACK=0
ARCHIVE_BASE_URL="https://github.com/regents-ai/cloak/releases/latest/download"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --verify-only)
      MODE="verify"
      VERIFY_BIN="${2:-}"
      VERIFY_SHA="${3:-}"
      shift 3 || { usage >&2; exit 2; }
      ;;
    --manifest)
      MANIFEST_OUT="${2:-}"
      shift 2 || { usage >&2; exit 2; }
      ;;
    --repo)
      MODE="build"
      REPO_DIR="${2:-}"
      shift 2 || { usage >&2; exit 2; }
      ;;
    --out-dir)
      OUT_DIR="${2:-}"
      shift 2 || { usage >&2; exit 2; }
      ;;
    --allow-unpinned-dev)
      ALLOW_UNPINNED=1
      shift
      ;;
    --pack)
      BUILD_PACK=1
      shift
      ;;
    --archive-base-url)
      ARCHIVE_BASE_URL="${2:-}"
      shift 2 || { usage >&2; exit 2; }
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ "$MODE" == "verify" ]]; then
  verify_regular_binary "$VERIFY_BIN" "$VERIFY_SHA" "$MANIFEST_OUT"
  exit 0
fi

if [[ "$MODE" != "build" || -z "$REPO_DIR" || -z "$OUT_DIR" ]]; then
  usage >&2
  exit 2
fi

if [[ ! -f "$REPO_DIR/seal-cli/Cargo.toml" ]]; then
  echo "error: expected seal-cli/Cargo.toml under $REPO_DIR" >&2
  exit 1
fi

ACTUAL_COMMIT="$(git -C "$REPO_DIR" rev-parse HEAD 2>/dev/null || true)"
if [[ "$ALLOW_UNPINNED" != "1" && "$ACTUAL_COMMIT" != "$PINNED_COMMIT" ]]; then
  echo "error: $REPO_DIR HEAD ($ACTUAL_COMMIT) != pinned commit $PINNED_COMMIT (pass --allow-unpinned-dev to override for local testing)" >&2
  exit 1
fi

if [[ -L "$OUT_DIR" ]]; then
  echo "error: refused symbolic link output directory: $OUT_DIR" >&2
  exit 1
fi
mkdir -p "$OUT_DIR"
chmod 0700 "$OUT_DIR"

if command -v lockf >/dev/null 2>&1; then
  lockf /tmp/cloak-heavy-build.lock cargo build --release --manifest-path "$REPO_DIR/seal-cli/Cargo.toml"
else
  cargo build --release --manifest-path "$REPO_DIR/seal-cli/Cargo.toml"
fi

BUILT_BIN="$REPO_DIR/seal-cli/target/release/seal"
if [[ ! -x "$BUILT_BIN" ]]; then
  BUILT_BIN="$REPO_DIR/target/release/seal"
fi
if [[ ! -x "$BUILT_BIN" ]]; then
  echo "error: compiled seal binary not found" >&2
  exit 1
fi

DEST_BIN="$OUT_DIR/seal"
if [[ -L "$DEST_BIN" ]]; then
  echo "error: refused symbolic link destination binary: $DEST_BIN" >&2
  exit 1
fi
umask 077
TMP_BIN="${DEST_BIN}.tmp.$$"
cp "$BUILT_BIN" "$TMP_BIN"
chmod 0500 "$TMP_BIN"
mv -f "$TMP_BIN" "$DEST_BIN"
SHA="$(sha256_file "$DEST_BIN")"
SIZE="$(wc -c < "$DEST_BIN" | tr -d ' ')"
MANIFEST_PATH="${MANIFEST_OUT:-$OUT_DIR/seal-dev-runtime.manifest.json}"
write_manifest "$MANIFEST_PATH" "$DEST_BIN" "$SHA" "$SIZE" "${ACTUAL_COMMIT:-unpinned}"

echo "SEAL_DEV_RUNTIME_READY"
echo "  binary:   $DEST_BIN (mode 0500, $SIZE bytes)"
echo "  sha256:   $SHA"
echo "  manifest: $MANIFEST_PATH (mode 0600)"

if [[ "$BUILD_PACK" == "1" ]]; then
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/cloak-seal-pack.XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  PACK_DIR="$STAGE/anon_funds_seal"
  mkdir -p "$PACK_DIR"
  cp "$DEST_BIN" "$PACK_DIR/seal"
  chmod 0755 "$PACK_DIR/seal"
  ARCHIVE_NAME="anon_funds_seal.tar.gz"
  ARCHIVE_PATH="$OUT_DIR/$ARCHIVE_NAME"
  TMP_TAR="$STAGE/$ARCHIVE_NAME"
  COPYFILE_DISABLE=1 tar -czf "$TMP_TAR" -C "$STAGE" anon_funds_seal
  chmod 0600 "$TMP_TAR"
  mv -f "$TMP_TAR" "$ARCHIVE_PATH"
  ARCHIVE_SHA="$(sha256_file "$ARCHIVE_PATH")"
  ARCHIVE_SIZE="$(wc -c < "$ARCHIVE_PATH" | tr -d ' ')"
  FRAGMENT="$OUT_DIR/anon_funds_seal.manifest-fragment.json"
  python3 - "$FRAGMENT" "$ARCHIVE_BASE_URL/$ARCHIVE_NAME" "$ARCHIVE_SIZE" "$ARCHIVE_SHA" "$SHA" "${ACTUAL_COMMIT:-unpinned}" <<'PY'
import json, pathlib, sys
out, url, size, arch_sha, bin_sha, commit = sys.argv[1:]
doc = {
    "pins": [{"part": "seal_cli", "path": "anon_funds_seal/seal", "sha256": bin_sha}],
    "runtime_packs": [{
        "id": "anon_funds_seal",
        "title": "SEAL Sepolia Worker",
        "summary": f"Confined seal-cli binary from Polylog-Labs/seal-mono-repo @ {commit[:12]}.",
        "archive_url": url,
        "archive_size": int(size),
        "archive_sha256": arch_sha,
        "parts": ["seal_cli"],
    }],
}
pathlib.Path(out).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
PY
  chmod 0600 "$FRAGMENT"
  echo "SEAL_RUNTIME_PACK_READY"
  echo "  archive:  $ARCHIVE_PATH ($ARCHIVE_SIZE bytes, sha256=$ARCHIVE_SHA)"
  echo "  fragment: $FRAGMENT"
fi
echo "Paste the sha256 above into Cloak -> Private -> SEAL -> Account, Signer & Worker Details -> Verify SEAL Binary..."
