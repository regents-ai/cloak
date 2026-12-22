#!/usr/bin/env bash
# Reproducible dev-preview builder for the optional `anon_funds_zama` runtime pack.
#
# Never bundled into shipped production `Cloak.app` (enforced by `scripts/verify_prod_exclusion.py`).
# Produces a SHA-256-pinned `Cloak-Runtime-anon-funds-zama-<sha8>.tar.gz` archive matching
# `RuntimePackManager` / `Manifest.Part` (`zama_node` + `zama_worker`) plus a manifest fragment
# and local `DEBUG` env-var exports for Seatbelt testing.
#
# Usage:
#   ./scripts/build_zama_runtime_pack.sh \
#     [--node-bin /path/to/standalone-arm64-node] \
#     [--allow-local-node] \
#     [--out-dir /path/to/out] \
#     [--archive-base-url https://github.com/regents-ai/cloak/releases/download/dev-zama] \
#     [--install-sdk <exact-version>] \
#     [--sign-identity "<Developer ID Application: ...>"]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NODE_BIN="${CLOAK_NODE_BIN:-${CLOAK_ZAMA_NODE_BIN:-}}"
ALLOW_LOCAL_NODE=0
OUT_DIR=""
ARCHIVE_BASE_URL="https://github.com/regents-ai/cloak/releases/download/dev-zama"
SDK_VERSION=""
SIGN_IDENTITY=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --node-bin) NODE_BIN="$2"; shift 2 ;;
    --allow-local-node) ALLOW_LOCAL_NODE=1; shift 1 ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    --archive-base-url) ARCHIVE_BASE_URL="$2"; shift 2 ;;
    --install-sdk) SDK_VERSION="$2"; shift 2 ;;
    --sign-identity) SIGN_IDENTITY="$2"; shift 2 ;;
    -h|--help)
      sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

if [ -z "$NODE_BIN" ]; then
  for cand in /opt/homebrew/bin/node /usr/local/bin/node "$(command -v node || true)"; do
    if [ -n "$cand" ] && [ -x "$cand" ]; then
      NODE_BIN="$cand"
      break
    fi
  done
fi

if [ -z "$NODE_BIN" ] || [ ! -x "$NODE_BIN" ]; then
  echo "ERROR: Could not locate an executable Node.js binary. Pass --node-bin /path/to/node." >&2
  exit 1
fi

REAL_NODE="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$NODE_BIN")"
if [ "$ALLOW_LOCAL_NODE" -ne 1 ] && command -v otool >/dev/null 2>&1; then
  if otool -L "$REAL_NODE" | grep -qE '/opt/homebrew|/usr/local'; then
    echo "ERROR: $REAL_NODE dynamically links Homebrew/usr-local dylibs and is NOT distributable." >&2
    echo "Pass a standalone arm64 Node binary via --node-bin / CLOAK_NODE_BIN, or --allow-local-node for local-only dev smoke testing." >&2
    exit 1
  fi
fi
WORKER_SRC="$ROOT/wallet/zama-worker/src/worker.mjs"
PKG_JSON="$ROOT/wallet/zama-worker/package.json"

if [ ! -f "$WORKER_SRC" ] || [ ! -f "$PKG_JSON" ]; then
  echo "ERROR: Missing wallet/zama-worker/src/worker.mjs or package.json under $ROOT" >&2
  exit 1
fi

if [ -z "$OUT_DIR" ]; then
  OUT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/cloak-zama-pack.XXXXXX")"
else
  mkdir -p "$OUT_DIR"
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/cloak-zama-stage.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

PACK_DIR="$STAGE/anon_funds_zama"
mkdir -p "$PACK_DIR/worker/src"

cp -L "$REAL_NODE" "$PACK_DIR/node"
chmod 755 "$PACK_DIR/node"
cp "$PKG_JSON" "$PACK_DIR/worker/package.json"
cp "$WORKER_SRC" "$PACK_DIR/worker/src/worker.mjs"
chmod 644 "$PACK_DIR/worker/package.json" "$PACK_DIR/worker/src/worker.mjs"

if [ -n "$SDK_VERSION" ]; then
  if [[ ! "$SDK_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$ ]]; then
    echo "ERROR: --install-sdk requires an exact pinned SemVer version (got '$SDK_VERSION')." >&2
    exit 1
  fi
  echo "Installing pinned @zama-fhe/sdk@$SDK_VERSION (telemetry off, scripts disabled)..."
  (
    cd "$PACK_DIR/worker"
    ZAMA_SDK_TELEMETRY=off npm install --no-audit --no-fund --ignore-scripts --save-exact "@zama-fhe/sdk@$SDK_VERSION"
  )
  # Match anon_funds_ppv2 hygiene: strip symlinks and non-host platform binaries.
  find "$PACK_DIR/worker/node_modules" -type l -delete
  find "$PACK_DIR/worker/node_modules" -type d \( -name 'darwin-x64' -o -name 'win32-*' -o -name 'linux-*' \) -prune -exec rm -rf {} +
fi

if [ -n "$SIGN_IDENTITY" ] && command -v codesign >/dev/null 2>&1; then
  ENT="$ROOT/app/CloakNode.entitlements"
  if [ -f "$ENT" ]; then
    codesign --force --options runtime --timestamp --entitlements "$ENT" --sign "$SIGN_IDENTITY" "$PACK_DIR/node"
  else
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$PACK_DIR/node"
  fi
  if [ -d "$PACK_DIR/worker/node_modules" ]; then
    find "$PACK_DIR/worker/node_modules" -type f -name '*.node' -print0 | while IFS= read -r -d '' addon; do
      codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$addon"
    done
  fi
fi

sha256_file() {
  shasum -a 256 "$1" | awk '{print $1}'
}

NODE_SHA="$(sha256_file "$PACK_DIR/node")"
WORKER_SHA="$(sha256_file "$PACK_DIR/worker/src/worker.mjs")"

TMP_TAR="$STAGE/anon_funds_zama.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$TMP_TAR" -C "$STAGE" anon_funds_zama
ARCHIVE_SHA="$(sha256_file "$TMP_TAR")"
ARCHIVE_SIZE="$(stat -f '%z' "$TMP_TAR" 2>/dev/null || stat -c '%s' "$TMP_TAR")"
ARCHIVE_NAME="Cloak-Runtime-anon-funds-zama-${ARCHIVE_SHA:0:8}.tar.gz"
ARCHIVE_PATH="$OUT_DIR/$ARCHIVE_NAME"
mv "$TMP_TAR" "$ARCHIVE_PATH"

MANIFEST_FRAGMENT="$OUT_DIR/anon_funds_zama.manifest-fragment.json"
python3 - "$MANIFEST_FRAGMENT" "$ARCHIVE_BASE_URL/$ARCHIVE_NAME" "$ARCHIVE_SIZE" "$ARCHIVE_SHA" "$NODE_SHA" "$WORKER_SHA" <<'PY'
import json, sys

out_path, archive_url, archive_size, archive_sha, node_sha, worker_sha = sys.argv[1:7]
fragment = {
    "pins": [
        {"part": "zama_node", "path": "anon_funds_zama/node", "sha256": node_sha},
        {"part": "zama_worker", "path": "anon_funds_zama/worker/src/worker.mjs", "sha256": worker_sha},
    ],
    "runtime_packs": [
        {
            "id": "anon_funds_zama",
            "title": "Zama Confidential Tokens Runtime (Dev Preview)",
            "summary": "Sandboxed Node.js runtime and SHA-256-pinned Zama worker (telemetry off, memory-only balance cache, keys stay in Cloak).",
            "archive_url": archive_url,
            "archive_size": int(archive_size),
            "archive_sha256": archive_sha,
            "parts": ["zama_node", "zama_worker"],
        }
    ],
}
with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(fragment, fh, indent=2)
    fh.write("\n")
PY

echo "ZAMA_PACK_OK"
echo "  archive  : $ARCHIVE_PATH ($ARCHIVE_SIZE bytes, sha256=$ARCHIVE_SHA)"
echo "  manifest : $MANIFEST_FRAGMENT"
echo "  zama_node   sha256=$NODE_SHA"
echo "  zama_worker sha256=$WORKER_SHA"
echo ""
echo "Local DEBUG env exports (for Seatbelt dev preview without manifest edit):"
echo "  export CLOAK_ZAMA_NODE_BIN=\"$REAL_NODE\""
echo "  export CLOAK_ZAMA_NODE_SHA256=\"$NODE_SHA\""
echo "  export CLOAK_ZAMA_WORKER_SCRIPT=\"$WORKER_SRC\""
echo "  export CLOAK_ZAMA_WORKER_SHA256=\"$WORKER_SHA\""
