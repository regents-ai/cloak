#!/usr/bin/env bash
# Builds, stages, pins (SHA-256 manifest.json), and verifies an isolated Linux GPUI
# AppDir bundle with strict dev/prod channel isolation and zero GTK3/WebKitGTK deps.
#
# Usage:
#   ./desktop/scripts/build_linux_dev.sh [--release|--debug] [--channel dev|prod] \
#       [--no-install] [--no-helpers] [--output-dir <dir>] [<A-Z>]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

CHANNEL="${CLOAK_CHANNEL:-dev}"
DEV_LABEL="${CLOAK_DEV_LABEL:-}"
BUILD_PROFILE="release"
DO_INSTALL=1
BUNDLE_HELPERS=1
OUTPUT_DIR=""
WALLET_MODE="auto"
SKIP_WALLET="${CLOAK_SKIP_WALLET:-0}"
RUNTIME_PACKS_MANIFEST="${CLOAK_RUNTIME_PACKS_MANIFEST:-}"

usage() {
  cat >&2 <<'EOF'
usage: desktop/scripts/build_linux_dev.sh [--release|--debug] [--channel dev|prod] [--no-install] [--no-helpers] [--with-wallet|--no-wallet] [--runtime-packs-manifest <json>] [--output-dir <dir>] [<A-Z>]

Options:
  --release           Build optimized release binaries (default)
  --debug             Build unoptimized debug binaries for fast iteration
  --channel dev|prod  Select channel isolation (default: dev)
  --no-install        Stage and verify in a temp AppDir without installing
  --no-helpers        Skip building/staging bundled helper sidecars
  --with-wallet       Require building/staging cloak-wallet into usr/lib/regents-cloak/
  --no-wallet         Skip building/staging cloak-wallet
  --runtime-packs-manifest <json>  Merge signed runtimePacks + per-file pins into manifest.json
  --output-dir <dir>  Copy verified AppDir to <dir> (implies install target)
  <A-Z>               Optional single uppercase dev label for side-by-side dev staging
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --release) BUILD_PROFILE="release" ;;
    --debug) BUILD_PROFILE="debug" ;;
    --no-install) DO_INSTALL=0 ;;
    --no-helpers) BUNDLE_HELPERS=0 ;;
    --with-wallet) WALLET_MODE="with" ;;
    --no-wallet) WALLET_MODE="no" ;;
    --runtime-packs-manifest)
      shift
      [ "$#" -gt 0 ] || { echo "error: --runtime-packs-manifest requires a JSON file path" >&2; exit 2; }
      RUNTIME_PACKS_MANIFEST="$1"
      ;;
    --channel)
      shift
      [ "$#" -gt 0 ] || { echo "error: --channel requires dev or prod" >&2; exit 2; }
      CHANNEL="$1"
      ;;
    --output-dir)
      shift
      [ "$#" -gt 0 ] || { echo "error: --output-dir requires a path" >&2; exit 2; }
      OUTPUT_DIR="$1"
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    [A-Za-z])
      DEV_LABEL="$(printf '%s' "$1" | tr '[:lower:]' '[:upper:]')"
      ;;
    *)
      echo "error: unrecognized argument '$1'" >&2
      usage
      exit 2
      ;;
  esac
  shift
done

case "$CHANNEL" in
  dev|prod) ;;
  *)
    echo "error: --channel must be 'dev' or 'prod' (got '$CHANNEL')" >&2
    exit 2
    ;;
esac

if [ "$CHANNEL" = "prod" ] && [ -n "$DEV_LABEL" ]; then
  echo "error: dev label '$DEV_LABEL' cannot be combined with --channel prod" >&2
  exit 2
fi

if [ "$CHANNEL" = "dev" ]; then
  DESKTOP_SRC="$ROOT/desktop/packaging/linux/sh.regents.cloak-dev.desktop"
  DESKTOP_NAME="sh.regents.cloak-dev.desktop"
  ICON_BASENAME="sh.regents.cloak-dev.png"
  SHORT_VERSION="0.12.0-dev"
  DEFAULT_INSTALL_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/regents-cloak-gpui-dev"
  if [ -n "$DEV_LABEL" ]; then
    DEV_LOWER="$(printf '%s' "$DEV_LABEL" | tr '[:upper:]' '[:lower:]')"
    DEFAULT_INSTALL_DIR="${DEFAULT_INSTALL_DIR}-${DEV_LOWER}"
  fi
else
  DESKTOP_SRC="$ROOT/desktop/packaging/linux/sh.regents.cloak.desktop"
  DESKTOP_NAME="sh.regents.cloak.desktop"
  ICON_BASENAME="sh.regents.cloak.png"
  SHORT_VERSION="0.12.0"
  DEFAULT_INSTALL_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/regents-cloak-gpui"
fi

APPRUN_SRC="$ROOT/desktop/packaging/linux/AppRun.template"
ICON_SRC="$ROOT/desktop/packaging/assets/icons/128x128.png"
APPARMOR_SRC="$ROOT/desktop/packaging/assets/linux/apparmor-regents-cloak"
POLKIT_SRC="$ROOT/desktop/packaging/assets/linux/sh.regents.cloak.policy"

for req in "$DESKTOP_SRC" "$APPRUN_SRC" "$ICON_SRC" "$APPARMOR_SRC" "$POLKIT_SRC"; do
  if [ ! -f "$req" ]; then
    echo "error: missing required Linux packaging asset '$req'" >&2
    exit 1
  fi
done

CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/desktop/target}"
TOOLCHAIN="${CLOAK_GPUI_TOOLCHAIN:-1.100.1}"
CARGO_CMD=(cargo)
if command -v rustup >/dev/null 2>&1 && rustup toolchain list 2>/dev/null | grep -q "^${TOOLCHAIN}"; then
  CARGO_CMD=(cargo "+${TOOLCHAIN}")
fi

PROFILE_ARGS=()
if [ "$BUILD_PROFILE" = "release" ]; then
  PROFILE_ARGS=(--release)
fi

source_snapshot() {
  local commit tree state
  if commit="$(git -C "$ROOT" rev-parse --verify HEAD 2>/dev/null)" &&
     tree="$(git -C "$ROOT" rev-parse --verify "$commit^{tree}" 2>/dev/null)"; then
    state="$(git -C "$ROOT" status --porcelain=v1 -unormal 2>/dev/null)"
    printf '%s %s %s\n' "$commit" "$tree" "$([ -z "$state" ] && echo clean || echo dirty)"
  else
    echo "unknown unknown unknown"
  fi
}

SOURCE_BEFORE="$(source_snapshot)"
BUILD_NUMBER="$(git -C "$ROOT" rev-list --count "${SOURCE_BEFORE%% *}" 2>/dev/null || echo 1)"

echo "==> Building cloak-desktop (${BUILD_PROFILE}, channel=${CHANNEL})"
(cd "$ROOT/desktop" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
  "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p cloak-desktop --bin cloak-desktop)

BIN_DIR="${CARGO_TARGET_DIR}/${BUILD_PROFILE}"
DESKTOP_BIN="${BIN_DIR}/cloak-desktop"
if [ ! -f "$DESKTOP_BIN" ]; then
  echo "error: expected cloak-desktop binary at '$DESKTOP_BIN'" >&2
  exit 1
fi

STAGE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/cloak-gpui-linux-stage.XXXXXX")"
cleanup() { rm -rf "$STAGE_ROOT"; }
trap cleanup EXIT

APPDIR="$STAGE_ROOT/RegentsCloak.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/lib/regents-cloak" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/128x128/apps" \
  "$APPDIR/usr/share/polkit-1/actions" \
  "$APPDIR/etc/apparmor.d"

install -m 0755 "$APPRUN_SRC" "$APPDIR/AppRun"
install -m 0755 "$DESKTOP_BIN" "$APPDIR/usr/bin/cloak-desktop"
install -m 0644 "$DESKTOP_SRC" "$APPDIR/usr/share/applications/$DESKTOP_NAME"
install -m 0644 "$DESKTOP_SRC" "$APPDIR/$DESKTOP_NAME"
install -m 0644 "$ICON_SRC" "$APPDIR/usr/share/icons/hicolor/128x128/apps/$ICON_BASENAME"
install -m 0644 "$ICON_SRC" "$APPDIR/$ICON_BASENAME"
install -m 0644 "$APPARMOR_SRC" "$APPDIR/etc/apparmor.d/regents-cloak"
install -m 0644 "$POLKIT_SRC" "$APPDIR/usr/share/polkit-1/actions/sh.regents.cloak.policy"

if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  echo "==> Building cloak-share-worker & cloak-agent (${BUILD_PROFILE})"
  (cd "$ROOT/core" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p cloak-model-share --bin cloak-share-worker)
  (cd "$ROOT/agent-worker" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-agent)
  install -m 0755 "${BIN_DIR}/cloak-share-worker" "$APPDIR/usr/bin/cloak-share-worker"
  install -m 0755 "${BIN_DIR}/cloak-agent" "$APPDIR/usr/lib/regents-cloak/cloak-agent"

  if [ -n "${CLOAK_HANDOFF_BIN:-}" ] && [ -f "$CLOAK_HANDOFF_BIN" ]; then
    install -m 0755 "$CLOAK_HANDOFF_BIN" "$APPDIR/usr/lib/regents-cloak/cloak-handoff"
  elif command -v go >/dev/null 2>&1 && [ -f "$ROOT/handoff/go.mod" ]; then
    echo "==> Building cloak-handoff (Go static sidecar)"
    (cd "$ROOT/handoff" && CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" \
      -o "$APPDIR/usr/lib/regents-cloak/cloak-handoff" .)
    chmod 0755 "$APPDIR/usr/lib/regents-cloak/cloak-handoff"
  fi

  if [ -n "${CLOAK_WEB_TOOLS_DIR:-}" ] &&
     [ -f "$CLOAK_WEB_TOOLS_DIR/cloak-web" ] &&
     [ -f "$CLOAK_WEB_TOOLS_DIR/firecrawl-local" ]; then
    mkdir -p "$APPDIR/usr/lib/regents-cloak/web-tools"
    install -m 0755 "$CLOAK_WEB_TOOLS_DIR/cloak-web" "$APPDIR/usr/lib/regents-cloak/web-tools/cloak-web"
    install -m 0755 "$CLOAK_WEB_TOOLS_DIR/firecrawl-local" "$APPDIR/usr/lib/regents-cloak/web-tools/firecrawl-local"
  fi

  BUNDLE_WALLET=0
  WALLET_REQUIRED=0
  if [ "$WALLET_MODE" = "no" ]; then
    BUNDLE_WALLET=0
  elif [ "$WALLET_MODE" = "auto" ] && [ "$SKIP_WALLET" = "1" ]; then
    BUNDLE_WALLET=0
  elif [ -n "${CLOAK_WALLET_BIN:-}" ] || [ "$WALLET_MODE" = "with" ]; then
    BUNDLE_WALLET=1
    WALLET_REQUIRED=1
  elif [ "$BUILD_PROFILE" = "release" ]; then
    BUNDLE_WALLET=1
  fi

  if [ "$BUNDLE_WALLET" -eq 1 ]; then
    if [ -n "${CLOAK_WALLET_BIN:-}" ]; then
      if [ ! -f "$CLOAK_WALLET_BIN" ]; then
        echo "error: CLOAK_WALLET_BIN points to missing file '$CLOAK_WALLET_BIN'" >&2
        exit 1
      fi
      install -m 0755 "$CLOAK_WALLET_BIN" "$APPDIR/usr/lib/regents-cloak/cloak-wallet"
    elif [ -f "$ROOT/wallet/Cargo.toml" ]; then
      WALLET_TARGET_DIR="${CLOAK_WALLET_TARGET_DIR:-${CARGO_TARGET_DIR}-wallet}"
      echo "==> Building cloak-wallet (${BUILD_PROFILE})"
      if (cd "$ROOT/wallet" && CARGO_TARGET_DIR="$WALLET_TARGET_DIR" \
        "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-wallet); then
        install -m 0755 "${WALLET_TARGET_DIR}/${BUILD_PROFILE}/cloak-wallet" \
          "$APPDIR/usr/lib/regents-cloak/cloak-wallet"
      elif [ "$WALLET_REQUIRED" -eq 1 ]; then
        echo "error: required cloak-wallet build failed" >&2
        exit 1
      else
        echo "warning: optional cloak-wallet build failed; continuing without bundled wallet sidecar." >&2
      fi
    fi
  fi

  if [ -n "${CLOAK_TOR_DIR:-}" ] && [ -f "$CLOAK_TOR_DIR/tor" ]; then
    mkdir -p "$APPDIR/usr/lib/regents-cloak/tor"
    install -m 0755 "$CLOAK_TOR_DIR/tor" "$APPDIR/usr/lib/regents-cloak/tor/tor"
    for lib in "$CLOAK_TOR_DIR/"*.so*; do
      if [ -f "$lib" ]; then
        install -m 0755 "$lib" "$APPDIR/usr/lib/regents-cloak/tor/$(basename "$lib")"
      fi
    done
  fi
fi

SOURCE_AFTER="$(source_snapshot)"

if [ -z "$RUNTIME_PACKS_MANIFEST" ] && [ -f "$ROOT/desktop/packaging/runtime-packs-linux.json" ]; then
  RUNTIME_PACKS_MANIFEST="$ROOT/desktop/packaging/runtime-packs-linux.json"
fi

# Generate SHA-256 manifest.json pinning every staged helper relative to usr/lib/regents-cloak/.
python3 - "$APPDIR" "$CHANNEL" "$SHORT_VERSION" "$BUILD_NUMBER" "$BUILD_PROFILE" \
  "$SOURCE_BEFORE" "$SOURCE_AFTER" "$RUNTIME_PACKS_MANIFEST" "$(uname -m)" <<'PY'
import hashlib, json, os, sys
from pathlib import Path

appdir = Path(sys.argv[1])
channel, version, build_num, profile, before, after, packs_manifest_arg, raw_arch = sys.argv[2:10]
target_arch = "aarch64" if raw_arch.strip().lower() in ("arm64", "aarch64") else "x86_64"
commit, tree, state = before.split()
manifest_dir = appdir / "usr" / "lib" / "regents-cloak"
manifest_out = manifest_dir / "manifest.json"

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()

candidates = [
    appdir / "usr/bin/cloak-share-worker",
    manifest_dir / "cloak-agent",
    manifest_dir / "cloak-handoff",
    manifest_dir / "cloak-dictate",
    manifest_dir / "cloak-wallet",
    manifest_dir / "web-tools/cloak-web",
    manifest_dir / "web-tools/firecrawl-local",
    manifest_dir / "tor/tor",
]
pins = []
for target in candidates:
    if target.is_file():
        rel = os.path.relpath(target, manifest_dir).replace(os.sep, "/")
        pins.append({
            "part": target.name.replace("-", "_"),
            "path": rel,
            "sha256": sha256_file(target),
        })

runtime_packs = []
if packs_manifest_arg.strip():
    pm_path = Path(packs_manifest_arg.strip())
    if not pm_path.is_file():
        raise SystemExit(f"missing --runtime-packs-manifest file: {pm_path}")
    pm = json.loads(pm_path.read_text(encoding="utf-8"))
    seen_parts = {p["part"] for p in pins}
    for extra_pin in pm.get("pins", []):
        if isinstance(extra_pin, dict) and extra_pin.get("part") not in seen_parts:
            pins.append(extra_pin)
            seen_parts.add(extra_pin.get("part"))
    for pack in pm.get("runtimePacks", pm.get("runtime_packs", [])):
        if isinstance(pack, dict):
            runtime_packs.append(pack)

manifest = {
    "channel": channel,
    "release": version,
    "build": build_num,
    "targetOs": "linux",
    "targetArch": target_arch,
    "buildIdentity": {
        "commit": commit,
        "tree": tree,
        "sourceState": state,
        "sourceVerified": state == "clean" and before == after,
        "profile": profile,
        "version": version,
        "build": build_num,
    },
    "pins": pins,
    "runtimePacks": runtime_packs,
}
manifest_out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
PY

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPDIR/usr/share/applications/$DESKTOP_NAME"
fi

if [ "$(uname -s)" = "Linux" ]; then
  echo "==> Probing staged Linux AppDir bundle"
  PROBE_JSON="$(env -u CLOAK_HANDOFF_BIN -u CLOAK_WEB_HELPER_BIN CLOAK_CHANNEL="$CHANNEL" \
    "$APPDIR/usr/bin/cloak-desktop" --bundle-probe-json -)"
  printf '%s\n' "$PROBE_JSON"
  PROBE_ARGS=(--platform linux --channel "$CHANNEL")
  if [ "$BUNDLE_HELPERS" -eq 1 ]; then
    PROBE_ARGS+=(--require-verified-helper cloak-agent --require-verified-helper cloak-share-worker)
    if [ -f "$APPDIR/usr/lib/regents-cloak/cloak-handoff" ]; then
      PROBE_ARGS+=(--require-verified-helper cloak-handoff)
    fi
  fi
  printf '%s\n' "$PROBE_JSON" | python3 "$ROOT/scripts/gpui/check_bundle_probe.py" "${PROBE_ARGS[@]}"
fi

if [ "$DO_INSTALL" -eq 1 ]; then
  TARGET_DIR="${OUTPUT_DIR:-$DEFAULT_INSTALL_DIR}"
  echo "==> Installing Linux AppDir to ${TARGET_DIR}"
  rm -rf "$TARGET_DIR"
  mkdir -p "$(dirname "$TARGET_DIR")"
  cp -a "$APPDIR" "$TARGET_DIR"
  echo "==> Installed and verified: ${TARGET_DIR} (channel=${CHANNEL})"
else
  echo "==> Verified staged Linux AppDir (--no-install, channel=${CHANNEL})"
fi
