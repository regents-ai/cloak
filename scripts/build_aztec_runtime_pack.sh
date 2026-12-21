#!/usr/bin/env bash
# Reproducible dev-preview builder for the optional `anon_funds_aztec` runtime pack.
#
# Never bundled into shipped production `Cloak.app` (enforced by `scripts/verify_prod_exclusion.py`).
# Produces a SHA-256-pinned `Cloak-Runtime-anon-funds-aztec-<sha8>.tar.gz` archive matching
# Cloak's `Manifest.Part` (`aztec_helper`, `aztec_prover`, `aztec_crs`) plus a manifest fragment
# and local `DEBUG` env-var exports for Seatbelt testing.
#
# Usage:
#   ./scripts/build_aztec_runtime_pack.sh \
#     --helper-bin /path/to/cloak-aztec-helper \
#     [--bb-bin /path/to/bb] \
#     [--crs-dir /path/to/crs] \
#     [--node-bin /path/to/standalone-arm64-node] \
#     [--worker-script /path/to/prover-worker.mjs] \
#     [--allow-local-node] \
#     [--allow-unpinned-crs] \
#     [--install-aztec-sdk 6.1.0] \
#     [--out-dir /path/to/out] \
#     [--archive-base-url https://github.com/regents-ai/cloak/releases/download/dev-aztec] \
#     [--sign-identity "<Developer ID Application: ...>"]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

PINNED_CRS_G1="1d03ebeb73e1a6d426e44a2ccc88b04125ca185ab9d1679817380502a723fa80"
PINNED_CRS_G2="01797bfc4de5a96f0e516a9ea4537d18786dc30cb991aca4274c95822b69c32f"
PINNED_CRS_GRUMPKIN="72b8cdad9da82b666987e5fe6f5a0804e3a9b5ba750aa5d451b514442fe157b2"

HELPER_BIN="${CLOAK_AZTEC_HELPER_BIN:-}"
BB_BIN="${CLOAK_AZTEC_BB_BIN:-}"
CRS_DIR="${CLOAK_AZTEC_CRS_DIR:-}"
NODE_BIN="${CLOAK_NODE_BIN:-${CLOAK_AZTEC_NODE_BIN:-}}"
WORKER_SCRIPT="${CLOAK_AZTEC_WORKER_SCRIPT:-}"
ALLOW_LOCAL_NODE=0
ALLOW_UNPINNED_CRS=0
SDK_VERSION=""
OUT_DIR=""
ARCHIVE_BASE_URL="https://github.com/regents-ai/cloak/releases/download/dev-aztec"
SIGN_IDENTITY=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --helper-bin) HELPER_BIN="$2"; shift 2 ;;
    --bb-bin) BB_BIN="$2"; shift 2 ;;
    --crs-dir) CRS_DIR="$2"; shift 2 ;;
    --node-bin) NODE_BIN="$2"; shift 2 ;;
    --worker-script) WORKER_SCRIPT="$2"; shift 2 ;;
    --allow-local-node) ALLOW_LOCAL_NODE=1; shift 1 ;;
    --allow-unpinned-crs) ALLOW_UNPINNED_CRS=1; shift 1 ;;
    --install-aztec-sdk) SDK_VERSION="$2"; shift 2 ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    --archive-base-url) ARCHIVE_BASE_URL="$2"; shift 2 ;;
    --sign-identity) SIGN_IDENTITY="$2"; shift 2 ;;
    -h|--help)
      sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

sha256_file() {
  shasum -a 256 "$1" | awk '{print $1}'
}

# Locate helper binary if not explicitly provided
if [ -z "$HELPER_BIN" ]; then
  for cand in \
    "$ROOT/target/release/cloak-aztec-helper" \
    "$ROOT/target/debug/cloak-aztec-helper" \
    "$ROOT/../cloak-aztec-helper/target/release/cloak-aztec-helper" \
    "$ROOT/../cloak-aztec-helper/target/debug/cloak-aztec-helper"; do
    if [ -x "$cand" ]; then
      HELPER_BIN="$cand"
      break
    fi
  done
fi

if [ -z "$HELPER_BIN" ] || [ ! -x "$HELPER_BIN" ]; then
  echo "ERROR: Missing executable cloak-aztec-helper binary. Pass --helper-bin /path/to/cloak-aztec-helper." >&2
  exit 1
fi

if [ -z "$WORKER_SCRIPT" ]; then
  for cand in \
    "$ROOT/worker/prover-worker.mjs" \
    "$ROOT/../cloak-aztec-helper/worker/prover-worker.mjs"; do
    if [ -f "$cand" ]; then
      WORKER_SCRIPT="$cand"
      break
    fi
  done
fi

if [ -z "$WORKER_SCRIPT" ] || [ ! -f "$WORKER_SCRIPT" ]; then
  echo "ERROR: Missing prover-worker.mjs. Pass --worker-script /path/to/prover-worker.mjs." >&2
  exit 1
fi

# Validate Node binary (if provided or installing Aztec SDK)
REAL_NODE=""
if [ -n "$NODE_BIN" ] || [ -n "$SDK_VERSION" ]; then
  if [ -z "$NODE_BIN" ]; then
    for cand in /opt/homebrew/bin/node /usr/local/bin/node "$(command -v node || true)"; do
      if [ -n "$cand" ] && [ -x "$cand" ]; then
        NODE_BIN="$cand"
        break
      fi
    done
  fi
  if [ -z "$NODE_BIN" ] || [ ! -x "$NODE_BIN" ]; then
    echo "ERROR: Could not locate executable Node.js binary. Pass --node-bin /path/to/node." >&2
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
fi

if [ -z "$OUT_DIR" ]; then
  OUT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/cloak-aztec-pack.XXXXXX")"
else
  mkdir -p "$OUT_DIR"
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/cloak-aztec-stage.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

PACK_DIR="$STAGE/anon_funds_aztec"
mkdir -p "$PACK_DIR/worker" "$PACK_DIR/crs"

REAL_HELPER="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$HELPER_BIN")"
cp -L "$REAL_HELPER" "$PACK_DIR/cloak-aztec-helper"
chmod 755 "$PACK_DIR/cloak-aztec-helper"

cp "$WORKER_SCRIPT" "$PACK_DIR/worker/prover-worker.mjs"
chmod 644 "$PACK_DIR/worker/prover-worker.mjs"

if [ -n "$REAL_NODE" ]; then
  cp -L "$REAL_NODE" "$PACK_DIR/node"
  chmod 755 "$PACK_DIR/node"
fi

BB_SHA=""
if [ -n "$BB_BIN" ]; then
  if [ ! -x "$BB_BIN" ]; then
    echo "ERROR: --bb-bin '$BB_BIN' is not executable." >&2
    exit 1
  fi
  REAL_BB="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$BB_BIN")"
  cp -L "$REAL_BB" "$PACK_DIR/bb"
  chmod 755 "$PACK_DIR/bb"
  BB_SHA="$(sha256_file "$PACK_DIR/bb")"
fi

CRS_MANIFEST_SHA=""
CRS_G2_SHA=""
CRS_GRUMPKIN_SHA=""
if [ -n "$CRS_DIR" ]; then
  for fname in bn254_g1_compressed.dat bn254_g2.dat grumpkin_g1_v2.flat.dat; do
    if [ ! -f "$CRS_DIR/$fname" ] || [ -L "$CRS_DIR/$fname" ]; then
      echo "ERROR: CRS file '$CRS_DIR/$fname' must exist and be a regular non-symlink file." >&2
      exit 1
    fi
    cp "$CRS_DIR/$fname" "$PACK_DIR/crs/$fname"
    chmod 644 "$PACK_DIR/crs/$fname"
  done
  G1_SHA="$(sha256_file "$PACK_DIR/crs/bn254_g1_compressed.dat")"
  G2_SHA="$(sha256_file "$PACK_DIR/crs/bn254_g2.dat")"
  GR_SHA="$(sha256_file "$PACK_DIR/crs/grumpkin_g1_v2.flat.dat")"
  if [ "$ALLOW_UNPINNED_CRS" -ne 1 ]; then
    if [ "$G1_SHA" != "$PINNED_CRS_G1" ] || [ "$G2_SHA" != "$PINNED_CRS_G2" ] || [ "$GR_SHA" != "$PINNED_CRS_GRUMPKIN" ]; then
      echo "ERROR: Chonk CRS SHA-256 mismatch against pinned Aztec v6.1.0 pins." >&2
      echo "  Pass --allow-unpinned-crs only for synthetic local smoke tests." >&2
      exit 1
    fi
  fi
  CRS_MANIFEST_SHA="$G1_SHA"
  CRS_G2_SHA="$G2_SHA"
  CRS_GRUMPKIN_SHA="$GR_SHA"
fi

if [ -n "$SDK_VERSION" ]; then
  if [[ ! "$SDK_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$ ]]; then
    echo "ERROR: --install-aztec-sdk requires an exact pinned SemVer version (got '$SDK_VERSION')." >&2
    exit 1
  fi
  cat > "$PACK_DIR/worker/package.json" <<JSON
{
  "name": "cloak-aztec-prover-worker",
  "private": true,
  "type": "module",
  "version": "0.1.0"
}
JSON
  echo "Installing pinned @aztec-labs/*@$SDK_VERSION + @aztec-foundation/bb.js (scripts disabled)..."
  (
    cd "$PACK_DIR/worker"
    npm install --no-audit --no-fund --ignore-scripts --save-exact \
      "@aztec-labs/pxe@$SDK_VERSION" \
      "@aztec-labs/stdlib@$SDK_VERSION" \
      "@aztec-labs/foundation@$SDK_VERSION" \
      "@aztec-foundation/bb.js@$SDK_VERSION"
  )
  find "$PACK_DIR/worker/node_modules" -type l -delete
  find "$PACK_DIR/worker/node_modules" -type d \( -name 'darwin-x64' -o -name 'win32-*' -o -name 'linux-*' \) -prune -exec rm -rf {} +
fi

if [ -n "$SIGN_IDENTITY" ] && command -v codesign >/dev/null 2>&1; then
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$PACK_DIR/cloak-aztec-helper"
  if [ -f "$PACK_DIR/bb" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$PACK_DIR/bb"
  fi
  if [ -f "$PACK_DIR/node" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$PACK_DIR/node"
  fi
fi

HELPER_SHA="$(sha256_file "$PACK_DIR/cloak-aztec-helper")"
WORKER_SHA="$(sha256_file "$PACK_DIR/worker/prover-worker.mjs")"
NODE_SHA=""
[ -f "$PACK_DIR/node" ] && NODE_SHA="$(sha256_file "$PACK_DIR/node")"
LOCKFILE_SHA=""
[ -f "$PACK_DIR/worker/package-lock.json" ] && LOCKFILE_SHA="$(sha256_file "$PACK_DIR/worker/package-lock.json")"

TMP_TAR="$STAGE/anon_funds_aztec.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$TMP_TAR" -C "$STAGE" anon_funds_aztec
ARCHIVE_SHA="$(sha256_file "$TMP_TAR")"
ARCHIVE_SIZE="$(stat -f '%z' "$TMP_TAR" 2>/dev/null || stat -c '%s' "$TMP_TAR")"
ARCHIVE_NAME="Cloak-Runtime-anon-funds-aztec-${ARCHIVE_SHA:0:8}.tar.gz"
ARCHIVE_PATH="$OUT_DIR/$ARCHIVE_NAME"
mv "$TMP_TAR" "$ARCHIVE_PATH"

MANIFEST_FRAGMENT="$OUT_DIR/anon_funds_aztec.manifest-fragment.json"
python3 - "$MANIFEST_FRAGMENT" "$ARCHIVE_BASE_URL/$ARCHIVE_NAME" "$ARCHIVE_SIZE" "$ARCHIVE_SHA" "$HELPER_SHA" "$BB_SHA" "$CRS_MANIFEST_SHA" "$CRS_G2_SHA" "$CRS_GRUMPKIN_SHA" "$NODE_SHA" "$WORKER_SHA" "$LOCKFILE_SHA" <<'PY'
import json, sys

(
    out_path, archive_url, archive_size, archive_sha,
    helper_sha, bb_sha, crs_g1_sha, crs_g2_sha, crs_grumpkin_sha,
    node_sha, worker_sha, lockfile_sha
) = sys.argv[1:13]
pins = [
    {"part": "aztec_helper", "path": "anon_funds_aztec/cloak-aztec-helper", "sha256": helper_sha},
]
parts = ["aztec_helper"]
if bb_sha:
    pins.append({"part": "aztec_prover", "path": "anon_funds_aztec/bb", "sha256": bb_sha})
    parts.append("aztec_prover")
if crs_g1_sha:
    pins.append({"part": "aztec_crs", "path": "anon_funds_aztec/crs/bn254_g1_compressed.dat", "sha256": crs_g1_sha})
    parts.append("aztec_crs")

auxiliary_pins = {
    "prover_worker_mjs": {"path": "anon_funds_aztec/worker/prover-worker.mjs", "sha256": worker_sha},
}
if crs_g2_sha:
    auxiliary_pins["crs_bn254_g2"] = {"path": "anon_funds_aztec/crs/bn254_g2.dat", "sha256": crs_g2_sha}
if crs_grumpkin_sha:
    auxiliary_pins["crs_grumpkin_g1"] = {"path": "anon_funds_aztec/crs/grumpkin_g1_v2.flat.dat", "sha256": crs_grumpkin_sha}
if node_sha:
    auxiliary_pins["aztec_node"] = {"path": "anon_funds_aztec/node", "sha256": node_sha}
if lockfile_sha:
    auxiliary_pins["npm_package_lock"] = {"path": "anon_funds_aztec/worker/package-lock.json", "sha256": lockfile_sha}

fragment = {
    "pins": pins,
    "auxiliary_pins": auxiliary_pins,
    "runtime_packs": [
        {
            "id": "anon_funds_aztec",
            "title": "Aztec Private Runtime (Testnet & Sandbox)",
            "summary": "Sandboxed cloak-aztec-helper, native Apple Silicon UltraHonk prover, and SHA-256-pinned BN254 CRS.",
            "archive_url": archive_url,
            "archive_size": int(archive_size),
            "archive_sha256": archive_sha,
            "parts": parts,
        }
    ],
}
with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(fragment, fh, indent=2)
    fh.write("\n")
PY

echo "AZTEC_PACK_OK"
echo "  archive  : $ARCHIVE_PATH ($ARCHIVE_SIZE bytes, sha256=$ARCHIVE_SHA)"
echo "  manifest : $MANIFEST_FRAGMENT"
echo "  aztec_helper sha256=$HELPER_SHA"
[ -n "$BB_SHA" ] && echo "  aztec_prover sha256=$BB_SHA"
[ -n "$CRS_MANIFEST_SHA" ] && echo "  aztec_crs    sha256=$CRS_MANIFEST_SHA"
echo "  worker.mjs   sha256=$WORKER_SHA"
echo ""
echo "Local DEBUG env exports (for Seatbelt dev preview without manifest edit):"
echo "  export CLOAK_AZTEC_HELPER_BIN=\"$REAL_HELPER\""
echo "  export CLOAK_AZTEC_HELPER_SHA256=\"$HELPER_SHA\""
