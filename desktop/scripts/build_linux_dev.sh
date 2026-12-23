#!/usr/bin/env bash
# Builds, stages, pins (SHA-256 manifest.json), and verifies an isolated Linux GPUI
# AppDir bundle with strict dev/prod channel isolation and zero GTK3/WebKitGTK deps.
#
# Usage:
#   ./desktop/scripts/build_linux_dev.sh [--release|--debug] [--channel dev|prod] \
#       [--no-install] [--no-helpers] [--no-llama] [--llama-backend vulkan|cpu|cuda-12.8|rocm] \
#       [--output-dir <dir>] [<A-Z>]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

CHANNEL="${CLOAK_CHANNEL:-dev}"
DEV_LABEL="${CLOAK_DEV_LABEL:-}"
BUILD_PROFILE="release"
DO_INSTALL=1
BUNDLE_HELPERS=1
BUNDLE_LLAMA=1
if [ "${CLOAK_SKIP_LLAMA_SERVER:-0}" = "1" ]; then
  BUNDLE_LLAMA=0
fi
LLAMA_BACKEND="${CLOAK_LLAMA_BACKEND:-vulkan}"
OUTPUT_DIR=""
WALLET_MODE="auto"
SKIP_WALLET="${CLOAK_SKIP_WALLET:-0}"
RUNTIME_PACKS_MANIFEST="${CLOAK_RUNTIME_PACKS_MANIFEST:-}"

usage() {
  cat >&2 <<'EOF'
usage: desktop/scripts/build_linux_dev.sh [--release|--debug] [--channel dev|prod] [--no-install] [--no-helpers] [--no-llama] [--llama-backend <backend>] [--with-wallet|--no-wallet] [--runtime-packs-manifest <json>] [--output-dir <dir>] [<A-Z>]

Options:
  --release                  Build optimized release binaries (default)
  --debug                    Build unoptimized debug binaries for fast iteration
  --channel dev|prod         Select channel isolation (default: dev)
  --no-install               Stage and verify in a temp AppDir without installing
  --no-helpers               Skip building/staging bundled helper sidecars
  --no-llama                 Skip staging bundled llama-server (b13595; rocm uses b13468)
  --llama-backend <backend>  Linux llama-server backend: vulkan (default), cpu, cuda-12.8, rocm
  --with-wallet              Require building/staging cloak-wallet into usr/lib/regents-cloak/
  --no-wallet                Skip building/staging cloak-wallet
  --runtime-packs-manifest <json>  Merge signed runtimePacks + per-file pins into manifest.json
  --output-dir <dir>         Copy verified AppDir to <dir> (implies install target)
  <A-Z>                      Optional single uppercase dev label for side-by-side dev staging
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --release) BUILD_PROFILE="release" ;;
    --debug) BUILD_PROFILE="debug" ;;
    --no-install) DO_INSTALL=0 ;;
    --no-helpers) BUNDLE_HELPERS=0 ;;
    --no-llama) BUNDLE_LLAMA=0 ;;
    --llama-backend)
      shift
      [ "$#" -gt 0 ] || { echo "error: --llama-backend requires a value" >&2; exit 2; }
      LLAMA_BACKEND="$1"
      ;;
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
      DEV_LABEL="$1"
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
  if [[ "$DEV_LABEL" == [A-Za-z] ]]; then
    DEV_LABEL="$(printf '%s' "$DEV_LABEL" | tr '[:lower:]' '[:upper:]')"
    DEV_LOWER="$(printf '%s' "$DEV_LABEL" | tr '[:upper:]' '[:lower:]')"
    DEFAULT_INSTALL_DIR="${DEFAULT_INSTALL_DIR}-${DEV_LOWER}"
    DESKTOP_NAME="sh.regents.cloak-dev-$DEV_LOWER.desktop"
  else
    DEV_LABEL=""
  fi
else
  DESKTOP_SRC="$ROOT/desktop/packaging/linux/sh.regents.cloak.desktop"
  DESKTOP_NAME="sh.regents.cloak.desktop"
  ICON_BASENAME="sh.regents.cloak.png"
  SHORT_VERSION="0.12.0-beta.1"
  DEFAULT_INSTALL_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/regents-cloak-gpui"
fi

APPRUN_SRC="$ROOT/desktop/packaging/linux/AppRun.template"
ICON_SRC="$ROOT/desktop/packaging/assets/icons/128x128.png"
APPARMOR_SRC="$ROOT/desktop/packaging/assets/linux/apparmor-regents-cloak"
POLKIT_SRC="$ROOT/desktop/packaging/assets/linux/sh.regents.cloak.policy"
POSTINST_SRC="$ROOT/desktop/packaging/assets/linux/deb-postinst.sh"

for req in "$DESKTOP_SRC" "$APPRUN_SRC" "$ICON_SRC" "$APPARMOR_SRC" "$POLKIT_SRC" "$POSTINST_SRC"; do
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
(cd "$ROOT/desktop" && CLOAK_APP_VERSION="$SHORT_VERSION" CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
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
install -m 0644 "$ICON_SRC" "$APPDIR/usr/share/icons/hicolor/128x128/apps/$ICON_BASENAME"
install -m 0644 "$ICON_SRC" "$APPDIR/$ICON_BASENAME"
install -m 0644 "$APPARMOR_SRC" "$APPDIR/etc/apparmor.d/regents-cloak"
install -m 0644 "$POLKIT_SRC" "$APPDIR/usr/share/polkit-1/actions/sh.regents.cloak.policy"
install -m 0755 "$POSTINST_SRC" "$APPDIR/usr/lib/regents-cloak/deb-postinst.sh"

# The default static x64 build of ONNX Runtime requires AVX even before main.
# Ship Microsoft's CPU build with its notices. Only the voice engine loads it.
if [ "$(uname -m)" = x86_64 ]; then
  ort=onnxruntime-linux-x64-1.31.0
  ort_sha=cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57
  archive="$CARGO_TARGET_DIR/$ort.tgz"
  if ! echo "$ort_sha  $archive" | sha256sum --check --status 2>/dev/null; then
    curl -fsSL --retry 3 "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/$ort.tgz" -o "$STAGE_ROOT/$ort.tgz"
    echo "$ort_sha  $STAGE_ROOT/$ort.tgz" | sha256sum --check --status
    mv "$STAGE_ROOT/$ort.tgz" "$archive"
  fi
  tar -xzf "$archive" -C "$STAGE_ROOT" "$ort/lib/libonnxruntime.so.1.31.0" "$ort/LICENSE" "$ort/ThirdPartyNotices.txt"
  install -m 0755 "$STAGE_ROOT/$ort/lib/libonnxruntime.so.1.31.0" "$APPDIR/usr/lib/regents-cloak/libonnxruntime.so.1"
  install -Dm 0644 -t "$APPDIR/usr/share/doc/regents-cloak/onnxruntime" "$STAGE_ROOT/$ort/"{LICENSE,ThirdPartyNotices.txt}
fi

TOR_STATUS="skipped (--no-helpers)"
if [ -d "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode" ]; then
  mkdir -p "$APPDIR/usr/lib/regents-cloak/Nanocode-Licenses"
  for lic in LICENSE-APACHE LICENSE-MIT; do
    if [ -f "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode/$lic" ]; then
      install -m 0644 "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode/$lic" \
        "$APPDIR/usr/lib/regents-cloak/Nanocode-Licenses/$lic"
    fi
  done
fi

STAGED_LLAMA_SERVER=0
if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  echo "==> Building cloak, cloak-share-worker, cloak-agent, cloak-near & cloak-sender (${BUILD_PROFILE})"
  (cd "$ROOT/core" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} \
      -p cloak-cli --bin cloak -p cloak-model-share --bin cloak-share-worker)
  (cd "$ROOT/agent-worker" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-agent)
  if [ -n "${CLOAK_NEAR_BIN:-}" ] && [ -f "$CLOAK_NEAR_BIN" ]; then
    NEAR_BIN="$CLOAK_NEAR_BIN"
  else
    (cd "$ROOT/guest/near" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
      "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-near)
    NEAR_BIN="${BIN_DIR}/cloak-near"
  fi
  if [ -n "${CLOAK_SENDER_BIN:-}" ] && [ -f "$CLOAK_SENDER_BIN" ]; then
    SENDER_BIN="$CLOAK_SENDER_BIN"
  else
    (cd "$ROOT/guest/sender" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
      "${CARGO_CMD[@]}" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-sender)
    SENDER_BIN="${BIN_DIR}/cloak-sender"
  fi
  install -m 0755 "${BIN_DIR}/cloak" "$APPDIR/usr/bin/cloak"
  install -m 0755 "${BIN_DIR}/cloak-share-worker" "$APPDIR/usr/bin/cloak-share-worker"
  install -m 0755 "${BIN_DIR}/cloak-agent" "$APPDIR/usr/lib/regents-cloak/cloak-agent"
  install -m 0755 "$NEAR_BIN" "$APPDIR/usr/lib/regents-cloak/cloak-near"
  install -m 0755 "$SENDER_BIN" "$APPDIR/usr/lib/regents-cloak/cloak-sender"

  TOR_STATUS="skipped (local tor binary not found)"
  TOR_CANDIDATES=()
  explicit_tor=""
  if [ -n "${CLOAK_TOR_DIR:-}" ]; then
    explicit_tor="${CLOAK_TOR_DIR%/}/tor"
    TOR_CANDIDATES+=("$explicit_tor")
  fi
  TOR_CANDIDATES+=(
    "$ROOT/desktop/packaging/assets/tor/tor"
    "$ROOT/host/.build/tor/tor"
  )
  if [ "${CLOAK_ALLOW_SYSTEM_TOR:-0}" = "1" ]; then
    TOR_CANDIDATES+=("/usr/bin/tor")
  fi
  for tor_src in "${TOR_CANDIDATES[@]}"; do
    if [[ -f "$tor_src" && ( -x "$tor_src" || "$tor_src" == "$explicit_tor" ) ]]; then
      install -m 0755 "$tor_src" "$APPDIR/usr/bin/tor"
      tor_dir="${tor_src%/*}"
      if [ "$tor_dir" != "/usr/bin" ]; then
        for lib in "$tor_dir"/lib{event*,ssl,crypto,z,zstd,lzma,seccomp}.so*; do
          if [ -f "$lib" ]; then
            install -m 0644 "$lib" "$APPDIR/usr/lib/regents-cloak/"
          fi
        done
      fi
      TOR_STATUS="staged from $tor_src -> usr/bin/tor"
      break
    fi
  done

  if [ "$BUNDLE_LLAMA" -eq 1 ]; then
    LLAMA_DEST="$APPDIR/usr/lib/regents-cloak/llama-runtime"
    if [ -n "${CLOAK_LLAMA_SERVER_DIR:-}" ] && [ -f "$CLOAK_LLAMA_SERVER_DIR/llama-server" ]; then
      echo "==> Staging llama-server from CLOAK_LLAMA_SERVER_DIR -> usr/lib/regents-cloak/llama-runtime/"
      mkdir -p "$LLAMA_DEST"
      cp -a "$CLOAK_LLAMA_SERVER_DIR"/. "$LLAMA_DEST/"
      chmod 0755 "$LLAMA_DEST/llama-server"
      STAGED_LLAMA_SERVER=1
    elif [ -f "$ROOT/scripts/linux/stage-llama.py" ]; then
      echo "==> Staging pinned llama-server b13595 (${LLAMA_BACKEND}) -> usr/lib/regents-cloak/llama-runtime/"
      python3 "$ROOT/scripts/linux/stage-llama.py" "$LLAMA_DEST" --backend "$LLAMA_BACKEND"
      STAGED_LLAMA_SERVER=1
    fi
  fi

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
fi

echo "    tor : ${TOR_STATUS}"
SOURCE_AFTER="$(source_snapshot)"

if [ -z "$RUNTIME_PACKS_MANIFEST" ]; then
  for manifest in "$ROOT/desktop/packaging/runtime-packs-linux-$(uname -m).json" "$ROOT/desktop/packaging/runtime-packs-linux.json"; do
    if [ -f "$manifest" ]; then
      RUNTIME_PACKS_MANIFEST="$manifest"
      break
    fi
  done
fi

# Generate SHA-256 manifest.json pinning every staged helper relative to usr/lib/regents-cloak/.
python3 - "$APPDIR" "$CHANNEL" "$SHORT_VERSION" "$BUILD_NUMBER" "$BUILD_PROFILE" \
  "$SOURCE_BEFORE" "$SOURCE_AFTER" "$RUNTIME_PACKS_MANIFEST" "$(uname -m)" "$DEV_LABEL" "$DESKTOP_NAME" <<'PY'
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
    appdir / "usr/bin/cloak",
    appdir / "usr/bin/cloak-share-worker",
    appdir / "usr/bin/tor",
    manifest_dir / "cloak-agent",
    manifest_dir / "cloak-near",
    manifest_dir / "cloak-sender",
    manifest_dir / "cloak-handoff",
    manifest_dir / "cloak-dictate",
    manifest_dir / "cloak-wallet",
    manifest_dir / "libonnxruntime.so.1",
    manifest_dir / "web-tools/cloak-web",
    manifest_dir / "web-tools/firecrawl-local",
    manifest_dir / "llama-runtime/llama-server",
]
llama_dir = manifest_dir / "llama-runtime"
if llama_dir.is_dir():
    for lib in sorted(llama_dir.rglob("*.so*")):
        if lib.is_file() and not lib.is_symlink():
            candidates.append(lib)
pins = []
seen_parts = set()
for target in candidates:
    if target.is_file():
        part = target.name.replace("-", "_")
        if part in seen_parts:
            continue
        rel = os.path.relpath(target, manifest_dir).replace(os.sep, "/")
        pins.append({
            "part": part,
            "path": rel,
            "sha256": sha256_file(target),
        })
        seen_parts.add(part)

def normalize_pack(pack: dict) -> dict:
    norm = dict(pack)
    for src, dst in (
        ("archive_url", "archiveUrl"),
        ("archive_size", "archiveSize"),
        ("archive_sha256", "archiveSha256"),
        ("target_os", "targetOs"),
        ("target_arch", "targetArch"),
    ):
        if src in norm and dst not in norm:
            norm[dst] = norm.pop(src)
    return norm

runtime_packs = []
seen_packs = set()

def merge_runtime_doc(doc: dict) -> None:
    for extra_pin in doc.get("pins") or []:
        if isinstance(extra_pin, dict):
            part = extra_pin.get("part")
            if part and part not in seen_parts:
                pins.append(extra_pin)
                seen_parts.add(part)
    raw_packs = list(doc.get("runtimePacks") or []) + list(doc.get("runtime_packs") or [])
    for pack in raw_packs:
        if isinstance(pack, dict):
            pid = pack.get("id")
            if pid and pid not in seen_packs:
                runtime_packs.append(normalize_pack(pack))
                seen_packs.add(pid)

if packs_manifest_arg.strip():
    pm_path = Path(packs_manifest_arg.strip())
    if not pm_path.is_file():
        raise SystemExit(f"missing --runtime-packs-manifest file: {pm_path}")
    merge_runtime_doc(json.loads(pm_path.read_text(encoding="utf-8")))

fragments = (os.environ.get("CLOAK_RUNTIME_PACK_FRAGMENTS_DIR") or "").strip()
if fragments:
    for frag_path in sorted(Path(fragments).glob("*.manifest-fragment.json")):
        if frag_path.is_file():
            merge_runtime_doc(json.loads(frag_path.read_text(encoding="utf-8")))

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
label, desktop_name = sys.argv[10:12]
if label:
    manifest["devLabel"] = label
    desktop = appdir / "usr/share/applications" / desktop_name
    entry = desktop.read_text().replace("Name=Regents Cloak Dev", f"Name=Regents Cloak Dev {label}")
    entry = entry.replace("x-scheme-handler/cloak-dev;", f"x-scheme-handler/cloak-dev-{label.lower()};")
    entry = entry.replace("StartupWMClass=sh.regents.cloak-dev", f"StartupWMClass=sh.regents.cloak.dev.{label.lower()}")
    desktop.write_text(entry)
manifest_out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
PY
install -m 0644 "$APPDIR/usr/share/applications/$DESKTOP_NAME" "$APPDIR/$DESKTOP_NAME"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPDIR/usr/share/applications/$DESKTOP_NAME"
fi

if [ "$(uname -s)" = "Linux" ]; then
  echo "==> Probing staged Linux AppDir bundle"
  PROBE_JSON="$(env -u CLOAK_HANDOFF_BIN -u CLOAK_WEB_HELPER_BIN -u CLOAK_NEAR_BIN -u CLOAK_SENDER_BIN \
    -u CLOAK_CHANNEL -u CLOAK_DEV_LABEL \
    "$APPDIR/usr/bin/cloak-desktop" --bundle-probe-json -)"
  printf '%s\n' "$PROBE_JSON"
  PROBE_ARGS=(--platform linux --channel "$CHANNEL")
  if [ "$BUNDLE_HELPERS" -eq 1 ]; then
    PROBE_ARGS+=(
      --require-verified-helper cloak-agent
      --require-verified-helper cloak-share-worker
      --require-verified-helper cloak-near
      --require-verified-helper cloak-sender
    )
    if [ -f "$APPDIR/usr/lib/regents-cloak/cloak-handoff" ]; then
      PROBE_ARGS+=(--require-verified-helper cloak-handoff)
    fi
    if [ "$STAGED_LLAMA_SERVER" -eq 1 ]; then
      PROBE_ARGS+=(--require-verified-helper llama-server)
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
