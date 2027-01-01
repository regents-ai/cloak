#!/usr/bin/env bash
# Builds, signs, verifies, and installs an isolated macOS GPUI Dev bundle:
#   /Applications/Cloak Dev <Letter>.app  (sh.regents.cloak.dev.<letter>)
#
# Rules enforced:
# - Requires a single uppercase letter A-Z (refuses unlabeled Cloak Dev.app).
# - Never modifies /Applications/Cloak.app or any other letter's Cloak Dev app.
# - Uses shared CARGO_TARGET_DIR (/tmp/cloak-gpui-swarm-target) + lockf + sccache
#   so desktop/target/, core/target/, and agent-worker/target/ are never created.
# - Stages bundled helpers into exact discovery paths:
#     Contents/Helpers/{cloak-agent,cloak-share-worker,cloak-near,cloak-sender,cloak-dictate,cloak-check-host,cloak-wallet,llama-server}
#     Contents/MacOS/{cloak,cloak-handoff}
#     Contents/Resources/cloak-check-linux-arm64
#     Contents/Resources/web-tools/{cloak-web,firecrawl-local}
# - Signs inside-out (Helpers/sidecars first -> manifest.json SHA-256 pins -> outer .app)
#   and removes its temporary staging directory so Spotlight indexes only one copy.
#
# Usage:
#   ./desktop/scripts/build_macos_dev.sh <Letter>
#   ./desktop/scripts/build_macos_dev.sh --debug <Letter>
#   ./desktop/scripts/build_macos_dev.sh --no-install <Letter>
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

DEV_LABEL="${CLOAK_DEV_LABEL:-}"
DEV_TOPIC="${CLOAK_DEV_TOPIC:-}"
CLI_LABEL_SET=0
CHANNEL="dev"
SHORT_VERSION_OVERRIDE="${CLOAK_SHORT_VERSION:-}"
OUT_BUNDLE=""
BUILD_PROFILE="release"
DO_INSTALL=1
BUNDLE_HELPERS=1
SKIP_LLAMA_SERVER="${CLOAK_SKIP_LLAMA_SERVER:-0}"
SKIP_TOR_FETCH="${CLOAK_SKIP_TOR_FETCH:-0}"
SKIP_WEB_TOOLS="${CLOAK_SKIP_WEB_TOOLS:-0}"
WALLET_MODE="auto"
SKIP_WALLET="${CLOAK_SKIP_WALLET:-0}"
RUNTIME_PACKS_MANIFEST="${CLOAK_RUNTIME_PACKS_MANIFEST:-}"

usage() {
  cat >&2 <<'EOF'
usage: desktop/scripts/build_macos_dev.sh [--release|--debug] [--channel dev|prod] [--version <ver>] [--out-bundle <path>] [--no-install] [--no-helpers] [--no-web-tools] [--with-wallet|--no-wallet] [--runtime-packs-manifest <json>] [<A-Z>]

Options:
  --release            Build optimized release binaries (default)
  --debug              Build unoptimized debug binaries for fast iteration (dev channel only)
  --channel dev|prod   Bundle channel: dev (default, requires <A-Z>) or prod (Cloak.app, requires --no-install --out-bundle)
  --version <ver>      Override CFBundleShortVersionString (default: 0.12.0-dev[-<topic>] for dev, 0.12.0-beta.2 for prod)
  --topic <slug>       Short branch/feature tag recorded in Info.plist CloakDevMeta & dev version (default: inferred from git branch)
  --out-bundle <path>  Copy verified signed .app bundle to <path> before cleaning staging dir (with --no-install)
  --no-install         Stage, sign, and verify without writing to /Applications
  --no-helpers         Skip building/staging bundled helpers
  --no-llama           Skip staging bundled llama.cpp b13595 llama-server (same as CLOAK_SKIP_LLAMA_SERVER=1)
  --no-web-tools       Skip optional web-tools/build.py (cloak-web + firecrawl-local) build
  --with-wallet        Require building/staging cloak-wallet into Contents/Helpers/ (fail fast if unavailable)
  --no-wallet          Skip building/staging cloak-wallet (overrides --release default and CLOAK_WALLET_BIN)
  --runtime-packs-manifest <json>  Merge signed runtimePacks + per-file pins into Contents/Resources/manifest.json
  <A-Z>                Mandatory single uppercase letter label in dev mode (e.g. H -> Cloak Dev H.app)
EOF
}

while [ "$#" -gt 0 ]; do
  arg="$1"
  case "$arg" in
    --release) BUILD_PROFILE="release" ;;
    --debug) BUILD_PROFILE="debug" ;;
    --channel)
      shift
      [ "$#" -gt 0 ] || { echo "error: --channel requires dev or prod" >&2; exit 2; }
      CHANNEL="$1"
      ;;
    --version)
      shift
      [ "$#" -gt 0 ] || { echo "error: --version requires a version string" >&2; exit 2; }
      SHORT_VERSION_OVERRIDE="$1"
      ;;
    --topic)
      shift
      [ "$#" -gt 0 ] || { echo "error: --topic requires a short topic slug" >&2; exit 2; }
      DEV_TOPIC="$1"
      ;;
    --out-bundle)
      shift
      [ "$#" -gt 0 ] || { echo "error: --out-bundle requires a destination .app path" >&2; exit 2; }
      OUT_BUNDLE="$1"
      ;;
    --no-install) DO_INSTALL=0 ;;
    --no-helpers) BUNDLE_HELPERS=0 ;;
    --no-llama) SKIP_LLAMA_SERVER=1 ;;
    --no-web-tools) SKIP_WEB_TOOLS=1 ;;
    --with-wallet) WALLET_MODE="with" ;;
    --no-wallet) WALLET_MODE="no" ;;
    --runtime-packs-manifest)
      shift
      [ "$#" -gt 0 ] || { echo "error: --runtime-packs-manifest requires a JSON file path" >&2; exit 2; }
      RUNTIME_PACKS_MANIFEST="$1"
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    [A-Za-z])
      if [ "$CLI_LABEL_SET" -eq 1 ]; then
        echo "error: multiple dev letter labels supplied ('$DEV_LABEL' and '$arg'); provide exactly one A-Z." >&2
        usage
        exit 2
      fi
      DEV_LABEL="$(printf '%s' "$arg" | tr '[:lower:]' '[:upper:]')"
      CLI_LABEL_SET=1
      ;;
    *)
      echo "error: unrecognized argument '$arg'" >&2
      usage
      exit 2
      ;;
  esac
  shift
done

case "$CHANNEL" in
  dev|prod) ;;
  *)
    echo "error: --channel must be 'dev' or 'prod' (got '$CHANNEL')." >&2
    exit 2
    ;;
esac

if [ "$CHANNEL" = "prod" ]; then
  if [ "$DO_INSTALL" -ne 0 ] || [ -z "$OUT_BUNDLE" ]; then
    echo "error: --channel prod requires --no-install and --out-bundle <path> (never installs directly to /Applications/Cloak.app)." >&2
    exit 2
  fi
  if [ "$BUILD_PROFILE" != "release" ]; then
    echo "error: --channel prod requires --release." >&2
    exit 2
  fi
  case "$OUT_BUNDLE" in
    /Applications|/Applications/*)
      echo "error: refusing --out-bundle inside /Applications ('$OUT_BUNDLE')." >&2
      exit 2
      ;;
  esac
  DEV_LABEL=""
  DEV_LABEL_LOWER=""
  DISPLAY_NAME="Cloak"
  BUNDLE_ID="sh.regents.cloak"
  INSTALL_APP=""
  URL_SCHEME="cloak"
else
  DEV_LABEL="$(printf '%s' "$DEV_LABEL" | tr '[:lower:]' '[:upper:]')"
  case "$DEV_LABEL" in
    [A-Z]) ;;
    *)
      echo "error: single uppercase letter A-Z is required (unlabeled Cloak Dev.app is refused)." >&2
      usage
      exit 2
      ;;
  esac

  # Protocol Rev 1: T is occupied by 0.11.6 build 1526; W is reserved for Orbit (codex/cloak-orbit);
  # V is reserved for the joint feat/gpui-unified branch (opt-in via CLOAK_ALLOW_JOINT_LABEL=1).
  case "$DEV_LABEL" in
    T)
      echo "error: dev label 'T' is off-limits (occupied by 0.11.6 build 1526)." >&2
      exit 2
      ;;
    W)
      echo "error: dev label 'W' is reserved for Orbit (codex/cloak-orbit)." >&2
      exit 2
      ;;
    V)
      if [ "${CLOAK_ALLOW_JOINT_LABEL:-0}" != "1" ]; then
        echo "error: dev label 'V' is reserved for feat/gpui-unified (set CLOAK_ALLOW_JOINT_LABEL=1)." >&2
        exit 2
      fi
      ;;
  esac

  DEV_LABEL_LOWER="$(printf '%s' "$DEV_LABEL" | tr '[:upper:]' '[:lower:]')"
  DISPLAY_NAME="Cloak Dev ${DEV_LABEL}"
  BUNDLE_ID="sh.regents.cloak.dev.${DEV_LABEL_LOWER}"
  INSTALL_APP="/Applications/${DISPLAY_NAME}.app"
  URL_SCHEME="cloak-dev-${DEV_LABEL_LOWER}"

  # Hard safety guard: never touch production Cloak.app or an unlabeled Cloak Dev.app.
  if [ "$INSTALL_APP" = "/Applications/Cloak.app" ] || [ "$INSTALL_APP" = "/Applications/Cloak Dev.app" ]; then
    echo "error: refusing unsafe install target '$INSTALL_APP'" >&2
    exit 2
  fi
fi

# Prevent Spotlight/Launchpad pollution: refuse exporting throwaway bundles into indexed user folders
# unless placed inside a *.noindex parent directory.
if [ -n "$OUT_BUNDLE" ]; then
  case "$OUT_BUNDLE" in
    *.noindex/*|*.noindex) ;;
    "$HOME/Documents/"*|"$HOME/Desktop/"*|"$HOME/Downloads/"*|"$HOME/Applications/"*)
      echo "error: refusing --out-bundle in Spotlight-indexed folder '$OUT_BUNDLE'; use a *.noindex dir under /tmp" >&2
      exit 2
      ;;
  esac
fi

if [ -n "${CLOAK_DICTATION_BIN:-}" ] && [ ! -f "$CLOAK_DICTATION_BIN" ]; then
  echo "error: CLOAK_DICTATION_BIN points to missing file '$CLOAK_DICTATION_BIN'" >&2
  exit 1
fi
if [ -n "${CLOAK_APPLE_FM_BIN:-}" ] && [ ! -f "$CLOAK_APPLE_FM_BIN" ]; then
  echo "error: CLOAK_APPLE_FM_BIN points to missing file '$CLOAK_APPLE_FM_BIN'" >&2
  exit 1
fi
if [ -n "${CLOAK_HANDOFF_BIN:-}" ] && [ ! -f "$CLOAK_HANDOFF_BIN" ]; then
  echo "error: CLOAK_HANDOFF_BIN points to missing file '$CLOAK_HANDOFF_BIN'" >&2
  exit 1
fi
if [ -n "${CLOAK_WEB_TOOLS_DIR:-}" ]; then
  if [ ! -f "$CLOAK_WEB_TOOLS_DIR/cloak-web" ] || [ ! -f "$CLOAK_WEB_TOOLS_DIR/firecrawl-local" ]; then
    echo "error: CLOAK_WEB_TOOLS_DIR must contain both cloak-web and firecrawl-local ('$CLOAK_WEB_TOOLS_DIR')" >&2
    exit 1
  fi
fi

CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/cloak-gpui-swarm-target}"
WALLET_TARGET_DIR="${CLOAK_WALLET_TARGET_DIR:-/tmp/cloak-gpui-wallet-target}"
BUILD_LOCK="${CLOAK_GPUI_BUILD_LOCK:-/tmp/cloak-gpui-build.lock}"
TOOLCHAIN="${CLOAK_GPUI_TOOLCHAIN:-1.100.1}"

BUNDLE_WALLET=0
WALLET_REQUIRED=0
WALLET_STATUS="pending"
if [ "$WALLET_MODE" = "no" ]; then
  WALLET_STATUS="skipped (--no-wallet)"
elif [ "$WALLET_MODE" = "auto" ] && [ "$SKIP_WALLET" = "1" ]; then
  WALLET_STATUS="skipped (CLOAK_SKIP_WALLET=1)"
elif [ -n "${CLOAK_WALLET_BIN:-}" ]; then
  BUNDLE_WALLET=1
  WALLET_REQUIRED=1
elif [ "$WALLET_MODE" = "with" ]; then
  BUNDLE_WALLET=1
  WALLET_REQUIRED=1
elif [ "$BUNDLE_HELPERS" -eq 0 ]; then
  WALLET_STATUS="skipped (--no-helpers)"
elif [ "$BUILD_PROFILE" = "release" ]; then
  BUNDLE_WALLET=1
  WALLET_REQUIRED=0
else
  WALLET_STATUS="skipped (--debug; pass --with-wallet or set CLOAK_WALLET_BIN)"
fi

if [ "$BUNDLE_WALLET" -eq 1 ]; then
  if [ -n "${CLOAK_WALLET_BIN:-}" ]; then
    if [ ! -f "$CLOAK_WALLET_BIN" ]; then
      echo "error: CLOAK_WALLET_BIN points to missing file '$CLOAK_WALLET_BIN'" >&2
      exit 1
    fi
  else
    WALLET_TARGET_REAL="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$WALLET_TARGET_DIR")"
    CARGO_TARGET_REAL="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$CARGO_TARGET_DIR")"
    ROOT_REAL="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$ROOT")"
    if [ "$WALLET_TARGET_REAL" = "$CARGO_TARGET_REAL" ]; then
      echo "error: CLOAK_WALLET_TARGET_DIR must differ from CARGO_TARGET_DIR ('$CARGO_TARGET_DIR')" >&2
      exit 1
    fi
    case "$WALLET_TARGET_REAL" in
      "$ROOT_REAL"|"$ROOT_REAL"/*)
        echo "error: CLOAK_WALLET_TARGET_DIR must not point inside the worktree ('$WALLET_TARGET_DIR')" >&2
        exit 1
        ;;
    esac
  fi
fi

if [ -z "${RUSTC_WRAPPER+x}" ] && command -v sccache >/dev/null 2>&1; then
  export RUSTC_WRAPPER=sccache
fi

CARGO_CMD=(cargo)
if command -v rustup >/dev/null 2>&1 && rustup toolchain list 2>/dev/null | grep -q "^${TOOLCHAIN}"; then
  CARGO_CMD=(cargo "+${TOOLCHAIN}")
fi

run_cargo() {
  local workdir="$1"
  shift
  local -a env_cmd=(env "CARGO_TARGET_DIR=${CARGO_TARGET_DIR}")
  if [ -n "${RUSTC_WRAPPER:-}" ]; then
    env_cmd+=("RUSTC_WRAPPER=${RUSTC_WRAPPER}")
  fi
  if command -v lockf >/dev/null 2>&1; then
    (cd "$workdir" && lockf -k "$BUILD_LOCK" "${env_cmd[@]}" "${CARGO_CMD[@]}" "$@")
  else
    (cd "$workdir" && "${env_cmd[@]}" "${CARGO_CMD[@]}" "$@")
  fi
}

PROFILE_ARGS=()
if [ "$BUILD_PROFILE" = "release" ]; then
  PROFILE_ARGS=(--release)
fi

# Record only object IDs and the checkout state, never paths from git status.
source_snapshot() {
  local top commit tree changes
  if top="$(git -C "$ROOT" rev-parse --show-toplevel)" && [ "$top" -ef "$ROOT" ] &&
     commit="$(git -C "$ROOT" rev-parse --verify HEAD)" &&
     tree="$(git -C "$ROOT" rev-parse --verify "$commit^{tree}")" &&
     changes="$(git -C "$ROOT" status --porcelain=v1 -unormal --ignore-submodules=none)"; then
    printf '%s %s %s\n' "$commit" "$tree" "$([ -z "$changes" ] && echo clean || echo dirty)"
  else
    echo "unknown unknown unknown"
  fi
}
SOURCE_BEFORE="$(source_snapshot 2>/dev/null)"
BUILD_NUMBER="$(git -C "$ROOT" rev-list --count "${SOURCE_BEFORE%% *}" 2>/dev/null || echo 1)"
GIT_BRANCH="$(git -C "$ROOT" symbolic-ref --quiet --short HEAD 2>/dev/null || echo detached)"
if [ "$CHANNEL" = "dev" ] && [ -z "$DEV_TOPIC" ] && [ "$GIT_BRANCH" != "detached" ]; then
  DEV_TOPIC="${GIT_BRANCH##*/}"
fi
DEV_TOPIC="$(printf '%s' "$DEV_TOPIC" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9-]+/-/g; s/^-+//; s/-+$//' | cut -c1-16)"
if [ -n "$SHORT_VERSION_OVERRIDE" ]; then
  SHORT_VERSION="$SHORT_VERSION_OVERRIDE"
elif [ "$CHANNEL" = "prod" ]; then
  SHORT_VERSION="0.12.0-beta.2"
elif [ -n "$DEV_TOPIC" ]; then
  SHORT_VERSION="0.12.0-dev-${DEV_TOPIC}"
else
  SHORT_VERSION="0.12.0-dev"
fi

if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  echo "==> Building cloak and cloak-share-worker (${BUILD_PROFILE})"
  run_cargo "$ROOT/core" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} \
    -p cloak-cli --bin cloak -p cloak-model-share --bin cloak-share-worker
  echo "==> Building cloak-agent (${BUILD_PROFILE})"
  run_cargo "$ROOT/agent-worker" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-agent
  if [ -z "${CLOAK_NEAR_BIN:-}" ]; then
    echo "==> Building cloak-near (${BUILD_PROFILE})"
    run_cargo "$ROOT/guest/near" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-near
  fi
  if [ -z "${CLOAK_SENDER_BIN:-}" ]; then
    echo "==> Building cloak-sender (${BUILD_PROFILE})"
    run_cargo "$ROOT/guest/sender" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-sender
  fi
fi

BIN_DIR="${CARGO_TARGET_DIR}/${BUILD_PROFILE}"
DESKTOP_BIN="${BIN_DIR}/cloak-desktop"
SHARE_BIN="${BIN_DIR}/cloak-share-worker"
AGENT_BIN="${BIN_DIR}/cloak-agent"
NEAR_BIN="${CLOAK_NEAR_BIN:-${BIN_DIR}/cloak-near}"
SENDER_BIN="${CLOAK_SENDER_BIN:-${BIN_DIR}/cloak-sender}"

if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  for req_bin in "$AGENT_BIN" "$SHARE_BIN" "$NEAR_BIN" "$SENDER_BIN"; do
    if [ ! -f "$req_bin" ]; then
      echo "error: expected built helper binary at '$req_bin'" >&2
      exit 1
    fi
  done
fi

ICON_SRC="$ROOT/desktop/packaging/assets/icons/AppIcon.icns"
PLIST_TEMPLATE="$ROOT/desktop/packaging/macos/Info.plist.template"
ENTITLEMENTS="$ROOT/desktop/packaging/macos/CloakGPUI.entitlements"
PROD_ENTITLEMENTS="$ROOT/app/RegentsCloak.entitlements"
WIDGET_ENTITLEMENTS="$ROOT/app/CloakWidgets.entitlements"
WIDGET_PLIST_SRC="$ROOT/app/CloakWidgets.Info.plist"

for req in "$ICON_SRC" "$PLIST_TEMPLATE" "$ENTITLEMENTS" "$PROD_ENTITLEMENTS"; do
  if [ ! -f "$req" ]; then
    echo "error: missing required packaging asset '$req'" >&2
    exit 1
  fi
done

STAGE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/cloak-gpui-stage.XXXXXX.noindex")"
TMP_INSTALL=""
OLD_INSTALL=""
LSREG="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
unregister_bundle() {
  local p="${1:-}"
  if [ -n "$p" ] && [ -e "$p" ] && [ -x "$LSREG" ]; then
    "$LSREG" -u "$p" >/dev/null 2>&1 || true
  fi
}
cleanup() {
  unregister_bundle "${STAGE_APP:-}"
  rm -rf "$STAGE_ROOT"
  if [ -n "$TMP_INSTALL" ] && [ -e "$TMP_INSTALL" ]; then
    unregister_bundle "$TMP_INSTALL"
    rm -rf "$TMP_INSTALL"
  fi
  if [ -n "$OLD_INSTALL" ] && [ -e "$OLD_INSTALL" ]; then
    if [ ! -e "$INSTALL_APP" ]; then
      mv "$OLD_INSTALL" "$INSTALL_APP" 2>/dev/null || true
    else
      unregister_bundle "$OLD_INSTALL"
      rm -rf "$OLD_INSTALL"
    fi
  fi
}
trap cleanup EXIT

STAGE_APP="${STAGE_ROOT}/${DISPLAY_NAME}.app"
mkdir -p "$STAGE_APP/Contents/MacOS" "$STAGE_APP/Contents/Helpers" "$STAGE_APP/Contents/Resources"

# GPUI Kit requires macOS 15. Keep Swift, Rust, Shortcuts and the bundle in sync.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}"
if [ "${MACOSX_DEPLOYMENT_TARGET%%.*}" -lt 15 ]; then
  MACOSX_DEPLOYMENT_TARGET=15.0
fi

build_desktop_with_automation() {
  local sdk swiftc toolchain triple xcode_build
  local src="$ROOT/app/Sources/RegentsCloak" res="$STAGE_APP/Contents/Resources"
  local auto_cache="${CARGO_TARGET_DIR}/macos-automation"
  local obj="$auto_cache/RegentsCloak.o" values="$auto_cache/RegentsCloak.swiftconstvalues"
  local -a sources=("$src/CloakIntents.swift" "$src/Scripting.swift")
  mkdir -p "$auto_cache"
  sdk="$(xcrun --sdk macosx --show-sdk-path)"
  swiftc="$(xcrun --sdk macosx --find swiftc)"
  toolchain="${swiftc%/usr/bin/swiftc}"
  triple="$(uname -m)-apple-macos${MACOSX_DEPLOYMENT_TARGET}"
  xcode_build="$(xcodebuild -version | awk '/Build version/ {print $3}')"

  cat > "$auto_cache/Automation.h" <<'HEADER'
#include <stdint.h>
typedef void (*CloakReply)(void * _Nonnull, uint64_t, int32_t, const char * _Nonnull);
void cloak_automation_dispatch(int32_t, const char * _Nonnull, const char * _Nullable, uint64_t,
                               CloakReply _Nonnull, void * _Nonnull);
HEADER
  printf '%s\n' "${sources[@]}" > "$auto_cache/sources.txt"
  printf '%s\n' "$values" > "$auto_cache/values.txt"
  printf '%s\n' '["AppIntent","AppEnum","AppShortcutsProvider"]' > "$auto_cache/protocols.json"
  local swift_sig="${triple}|${xcode_build}|${MACOSX_DEPLOYMENT_TARGET}"
  local rebuild_swift=0
  if [ ! -f "$obj" ] || [ ! -f "$values" ] ||
     [ "$(cat "$auto_cache/swift.sig" 2>/dev/null || true)" != "$swift_sig" ] ||
     [ "$src/CloakIntents.swift" -nt "$obj" ] || [ "$src/Scripting.swift" -nt "$obj" ]; then
    rebuild_swift=1
  fi
  if [ "$rebuild_swift" -eq 1 ]; then
    "$swiftc" -swift-version 6 -module-name RegentsCloak -sdk "$sdk" -target "$triple" \
      -DCLOAK_GPUI_BRIDGE -parse-as-library -whole-module-optimization -emit-object \
      -import-objc-header "$auto_cache/Automation.h" \
      -Xfrontend -const-gather-protocols-file -Xfrontend "$auto_cache/protocols.json" \
      -Xfrontend -emit-const-values-path -Xfrontend "$values" \
      "${sources[@]}" -o "$obj"
    printf '%s\n' "$swift_sig" > "$auto_cache/swift.sig"
  fi

  SDKROOT="$sdk" run_cargo "$ROOT/desktop" rustc --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} \
    -p cloak-desktop --bin cloak-desktop -- \
    -C "link-arg=$obj" -C link-arg=-Wl,-u,_cloak_macos_automation_link_anchor \
    -C link-arg=-Wl,-u,_cloak_automation_dispatch -C link-arg=-Wl,-framework,AppIntents \
    -L "native=$sdk/usr/lib/swift" -L "native=$toolchain/usr/lib/swift/macosx" \
    -C link-arg=-Wl,-rpath,/usr/lib/swift -C link-arg=-Wl,-rpath,@executable_path/../Frameworks
  install -m 0755 "$DESKTOP_BIN" "$STAGE_APP/Contents/MacOS/cloak-desktop"
  install -m 0644 "$ROOT/app/RegentsCloak.sdef" "$res/RegentsCloak.sdef"
  xcrun --sdk macosx appintentsmetadataprocessor \
    --output "$res" --toolchain-dir "$toolchain" --module-name RegentsCloak \
    --bundle-identifier "$BUNDLE_ID" --sdk-root "$sdk" --xcode-version "$xcode_build" \
    --platform-family macOS --deployment-target "$MACOSX_DEPLOYMENT_TARGET" --target-triple "$triple" \
    --source-file-list "$auto_cache/sources.txt" --swift-const-vals-list "$auto_cache/values.txt" \
    --compile-time-extraction --no-app-shortcuts-localization --force
  if [ ! -d "$res/Metadata.appintents" ]; then
    echo "error: missing Shortcuts metadata in $res/Metadata.appintents" >&2
    exit 1
  fi
}

echo "==> Building cloak-desktop with macOS automation (${BUILD_PROFILE}, target=${CARGO_TARGET_DIR})"
build_desktop_with_automation
if [ "$BUILD_PROFILE" = "release" ]; then
  strip -x "$STAGE_APP/Contents/MacOS/cloak-desktop"
fi

STAGED_HELPERS=()
STAGED_LLAMA_SERVER=0
STAGED_HANDOFF=0
STAGED_DICTATE=0
STAGED_CHECK_HOST=0
STAGED_CHECK_GUEST=0
STAGED_WEB_TOOLS=0
STAGED_TOR=0
STAGED_WALLET=0
STAGED_WIDGETS=0
STAGED_APPLE_FM=0
LLAMA_SERVER_STATUS="skipped (--no-helpers)"
TOR_STATUS="skipped (local tor binary not found)"
HANDOFF_STATUS="skipped (--no-helpers)"
DICTATE_STATUS="skipped (--no-helpers)"
CHECK_HOST_STATUS="skipped (--no-helpers)"
WEB_TOOLS_STATUS="skipped (--no-helpers)"
WIDGETS_STATUS="skipped (dev channel; prod builds embed CloakWidgets.appex)"
APPLE_FM_STATUS="skipped (requires helpers and the Apple Silicon macOS 26 SDK)"

build_and_stage_widgets() {
  local sdk swiftc toolchain widget_min_macos widget_triple xcode_build
  local bridge_src="$ROOT/app/Sources/CloakWidgetBridge/WidgetBridge.swift"
  local widget_src="$ROOT/app/Sources/CloakWidgets/CloakWidgetBundle.swift"
  local widget_cache="${STAGE_ROOT}/macos-widgets"
  local bridge_obj="$widget_cache/CloakWidgetBridge.o"
  local bridge_mod="$widget_cache/CloakWidgetBridge.swiftmodule"
  local widget_bin="$widget_cache/CloakWidgets"
  local widget_values="$widget_cache/CloakWidgets.swiftconstvalues"
  local widget_bundle_id="${BUNDLE_ID}.widgets"
  local appex="$STAGE_APP/Contents/PlugIns/CloakWidgets.appex"

  for req in "$bridge_src" "$widget_src" "$WIDGET_PLIST_SRC" "$WIDGET_ENTITLEMENTS"; do
    if [ ! -f "$req" ]; then
      echo "error: missing required 0.11.12 widget source/asset '$req'" >&2
      exit 1
    fi
  done

  mkdir -p "$widget_cache"
  sdk="$(xcrun --sdk macosx --show-sdk-path)"
  swiftc="$(xcrun --sdk macosx --find swiftc)"
  toolchain="${swiftc%/usr/bin/swiftc}"
  widget_min_macos="${CLOAK_WIDGET_MIN_MACOS:-26.0}"
  widget_triple="$(uname -m)-apple-macos${widget_min_macos}"
  xcode_build="$(xcodebuild -version | awk '/Build version/ {print $3}')"

  printf '%s\n' "$widget_src" > "$widget_cache/sources.txt"
  printf '%s\n' "$widget_values" > "$widget_cache/values.txt"
  printf '%s\n' '["AppIntent","AppEnum","AppShortcutsProvider","SetValueIntent","WidgetConfigurationIntent","ControlConfigurationIntent"]' \
    > "$widget_cache/protocols.json"

  echo "==> Building existing 0.11.12 CloakWidgets.appex (${widget_triple})"
  "$swiftc" -swift-version 6 -O -module-name CloakWidgetBridge -sdk "$sdk" -target "$widget_triple" \
    -parse-as-library -whole-module-optimization -emit-module -emit-object \
    -emit-module-path "$bridge_mod" "$bridge_src" -o "$bridge_obj"
  "$swiftc" -swift-version 6 -O -module-name CloakWidgets -sdk "$sdk" -target "$widget_triple" \
    -parse-as-library -whole-module-optimization -I "$widget_cache" \
    -Xfrontend -const-gather-protocols-file -Xfrontend "$widget_cache/protocols.json" \
    -Xfrontend -emit-const-values-path -Xfrontend "$widget_values" \
    "$widget_src" "$bridge_obj" \
    -framework WidgetKit -framework SwiftUI -framework AppIntents -framework AppKit \
    -Xlinker -rpath -Xlinker /usr/lib/swift -o "$widget_bin"

  mkdir -p "$appex/Contents/MacOS" "$appex/Contents/Resources"
  install -m 0755 "$widget_bin" "$appex/Contents/MacOS/CloakWidgets"
  if [ "$BUILD_PROFILE" = "release" ]; then
    strip -x "$appex/Contents/MacOS/CloakWidgets"
  fi
  python3 - "$WIDGET_PLIST_SRC" "$appex/Contents/Info.plist" \
    "$widget_bundle_id" "$SHORT_VERSION" "$BUILD_NUMBER" "$widget_min_macos" <<'PY'
import plistlib, sys
from pathlib import Path

src, dst, bundle_id, short_ver, build_num, min_os = sys.argv[1:7]
parsed = plistlib.loads(Path(src).read_bytes())
parsed["CFBundleIdentifier"] = bundle_id
parsed["CFBundleShortVersionString"] = short_ver
parsed["CFBundleVersion"] = build_num
parsed["LSMinimumSystemVersion"] = min_os
Path(dst).write_bytes(plistlib.dumps(parsed, sort_keys=False))
PY
  plutil -lint "$appex/Contents/Info.plist" >/dev/null

  xcrun --sdk macosx appintentsmetadataprocessor \
    --output "$appex/Contents/Resources" --toolchain-dir "$toolchain" --module-name CloakWidgets \
    --bundle-identifier "$widget_bundle_id" --sdk-root "$sdk" --xcode-version "$xcode_build" \
    --platform-family macOS --deployment-target "$widget_min_macos" --target-triple "$widget_triple" \
    --source-file-list "$widget_cache/sources.txt" --swift-const-vals-list "$widget_cache/values.txt" \
    --compile-time-extraction --no-app-shortcuts-localization --force
  if [ ! -d "$appex/Contents/Resources/Metadata.appintents" ]; then
    echo "error: missing WidgetKit AppIntents metadata in $appex/Contents/Resources/Metadata.appintents" >&2
    exit 1
  fi
  STAGED_WIDGETS=1
  WIDGETS_STATUS="staged 0.11.12 CloakWidgets.appex (${widget_bundle_id}) -> Contents/PlugIns/"
}

# Discover signing identity before staging optional helpers so web-tools/build.py
# receives --codesign-identity when building with a Developer ID certificate.
SIGN_IDENTITY="${CLOAK_SIGN_IDENTITY:-}"
SIGN_MODE="adhoc"
AVAILABLE_IDS="$(security find-identity -v -p codesigning 2>/dev/null || true)"

if [ -z "$SIGN_IDENTITY" ] && [ -f "$ROOT/app/release.json" ]; then
  RELEASE_ID="$(plutil -extract identity raw "$ROOT/app/release.json" 2>/dev/null || true)"
  if [ -n "$RELEASE_ID" ] && printf '%s\n' "$AVAILABLE_IDS" | grep -Fq "$RELEASE_ID"; then
    SIGN_IDENTITY="$RELEASE_ID"
  fi
fi
if [ -z "$SIGN_IDENTITY" ]; then
  SIGN_IDENTITY="$(printf '%s\n' "$AVAILABLE_IDS" \
    | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -n 1)"
fi
if [ -z "$SIGN_IDENTITY" ]; then
  SIGN_IDENTITY="$(printf '%s\n' "$AVAILABLE_IDS" \
    | sed -n 's/.*"\(Apple Development: [^"]*\)".*/\1/p' | head -n 1)"
fi
if [ -z "$SIGN_IDENTITY" ]; then
  SIGN_IDENTITY="-"
fi

# CI may select a certificate by fingerprint. Use its name only for deciding
# which signing options and app group apply. Let codesign keep the exact selector.
SIGN_NAME="$(printf '%s\n' "$AVAILABLE_IDS" | awk -F'"' -v id="$SIGN_IDENTITY" '
  length(id) == 40 {
    split($1, fields, " ")
    if (toupper(fields[2]) == toupper(id)) {print $2; exit}
  }')"
SIGN_NAME="${SIGN_NAME:-$SIGN_IDENTITY}"
case "$SIGN_NAME" in
  "Developer ID Application:"*) SIGN_MODE="developer_id" ;;
  "Apple Development:"*) SIGN_MODE="apple_dev" ;;
  "-") SIGN_MODE="adhoc" ;;
  *) SIGN_MODE="custom" ;;
esac

sign_target() {
  case "$SIGN_MODE" in
    developer_id)
      codesign --force --sign "$SIGN_IDENTITY" --options runtime --timestamp "$@"
      ;;
    apple_dev|custom)
      codesign --force --sign "$SIGN_IDENTITY" --options runtime "$@"
      ;;
    adhoc)
      codesign --force --sign - "$@"
      ;;
  esac
}

# Widgets share the signed app's Team ID group. Dev slots keep separate identities.
if [ "$CHANNEL" = "prod" ]; then
  case "$SIGN_NAME" in
    *"(367G3Z7G3J)") build_and_stage_widgets ;;
    *) WIDGETS_STATUS="skipped (requires the Regents signing team)" ;;
  esac
fi

if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  install -m 0755 "$AGENT_BIN" "$STAGE_APP/Contents/Helpers/cloak-agent"
  install -m 0755 "$BIN_DIR/cloak" "$STAGE_APP/Contents/MacOS/cloak"
  install -m 0755 "$SHARE_BIN" "$STAGE_APP/Contents/Helpers/cloak-share-worker"
  install -m 0755 "$NEAR_BIN" "$STAGE_APP/Contents/Helpers/cloak-near"
  install -m 0755 "$SENDER_BIN" "$STAGE_APP/Contents/Helpers/cloak-sender"
  if [ "$BUILD_PROFILE" = "release" ]; then
    strip -x \
      "$STAGE_APP/Contents/MacOS/cloak" \
      "$STAGE_APP/Contents/Helpers/cloak-agent" \
      "$STAGE_APP/Contents/Helpers/cloak-share-worker" \
      "$STAGE_APP/Contents/Helpers/cloak-near" \
      "$STAGE_APP/Contents/Helpers/cloak-sender"
  fi
  STAGED_HELPERS+=("cloak-agent" "cloak-share-worker" "cloak-near" "cloak-sender")

  # Stage pinned llama.cpp b13595 into Contents/Helpers/ (never loose dylibs in Contents/MacOS/).
  # CI-safe offline controls: CLOAK_SKIP_LLAMA_SERVER=1 skips staging; CLOAK_LLAMA_SERVER_DIR stages pre-fetched files.
  LLAMA_TAG="b13595"
  LLAMA_ARM64_SHA="a533f85387d54eb7c6a60b0c056f82ff2a04c7f5dc95d72944014eef29c89517"
  LLAMA_RUNTIME_DYLIBS=(
    libllama-server-impl.dylib
    libllama-common.1.dylib
    libmtmd.1.dylib
    libllama.1.dylib
    libggml.1.dylib
    libggml-cpu.1.dylib
    libggml-blas.1.dylib
    libggml-metal.1.dylib
    libggml-rpc.1.dylib
    libggml-base.1.dylib
  )
  if [ "$SKIP_LLAMA_SERVER" = "1" ]; then
    LLAMA_SERVER_STATUS="skipped (CLOAK_SKIP_LLAMA_SERVER=1 / --no-llama)"
  elif [ -n "${CLOAK_LLAMA_SERVER_DIR:-}" ]; then
    if [ ! -f "$CLOAK_LLAMA_SERVER_DIR/llama-server" ]; then
      echo "error: CLOAK_LLAMA_SERVER_DIR missing llama-server ('$CLOAK_LLAMA_SERVER_DIR')" >&2
      exit 1
    fi
    install -m 0755 "$CLOAK_LLAMA_SERVER_DIR/llama-server" "$STAGE_APP/Contents/Helpers/llama-server"
    for lib in "${LLAMA_RUNTIME_DYLIBS[@]}"; do
      if [ -f "$CLOAK_LLAMA_SERVER_DIR/$lib" ]; then
        install -m 0755 "$CLOAK_LLAMA_SERVER_DIR/$lib" "$STAGE_APP/Contents/Helpers/$lib"
      fi
    done
    if [ -f "$CLOAK_LLAMA_SERVER_DIR/LICENSE" ]; then
      install -m 0644 "$CLOAK_LLAMA_SERVER_DIR/LICENSE" "$STAGE_APP/Contents/Resources/LICENSE-llama.cpp"
    fi
    STAGED_LLAMA_SERVER=1
    LLAMA_SERVER_STATUS="staged from CLOAK_LLAMA_SERVER_DIR -> Contents/Helpers/llama-server"
  elif [ "$(uname -m)" = "arm64" ]; then
    echo "==> Staging llama.cpp ${LLAMA_TAG} into Contents/Helpers/llama-server"
    LLAMA_CACHE_DIR="${CARGO_TARGET_DIR}/cache"
    LLAMA_ARCHIVE="${LLAMA_CACHE_DIR}/llama-${LLAMA_TAG}-bin-macos-arm64.tar.gz"
    LLAMA_SRC="$STAGE_ROOT/llama-${LLAMA_TAG}"
    mkdir -p "$LLAMA_CACHE_DIR"
    if [ ! -f "$LLAMA_ARCHIVE" ] ||
       ! printf '%s  %s\n' "$LLAMA_ARM64_SHA" "$LLAMA_ARCHIVE" | shasum -a 256 -c - >/dev/null 2>&1; then
      curl -q -fsSL --retry 2 -o "${LLAMA_ARCHIVE}.tmp.$$" \
        "https://github.com/ggml-org/llama.cpp/releases/download/${LLAMA_TAG}/llama-${LLAMA_TAG}-bin-macos-arm64.tar.gz"
      printf '%s  %s\n' "$LLAMA_ARM64_SHA" "${LLAMA_ARCHIVE}.tmp.$$" | shasum -a 256 -c -
      mv -f "${LLAMA_ARCHIVE}.tmp.$$" "$LLAMA_ARCHIVE"
    fi
    tar -xzf "$LLAMA_ARCHIVE" -C "$STAGE_ROOT"
    install -m 0755 "$LLAMA_SRC/llama-server" "$STAGE_APP/Contents/Helpers/llama-server"
    for lib in "${LLAMA_RUNTIME_DYLIBS[@]}"; do
      install -m 0755 "$LLAMA_SRC/$lib" "$STAGE_APP/Contents/Helpers/$lib"
    done
    install -m 0644 "$LLAMA_SRC/LICENSE" "$STAGE_APP/Contents/Resources/LICENSE-llama.cpp"
    STAGED_LLAMA_SERVER=1
    LLAMA_SERVER_STATUS="staged pinned ${LLAMA_TAG} -> Contents/Helpers/llama-server"
  else
    LLAMA_SERVER_STATUS="skipped (unsupported macOS arch $(uname -m) for pinned arm64 ${LLAMA_TAG})"
  fi
fi

dir_newer_than() {
  local dir="$1" ref_file="$2"
  [ ! -f "$ref_file" ] || [ -n "$(find "$dir" -maxdepth 3 -type f -newer "$ref_file" 2>/dev/null | head -n 1)" ]
}

# Build or stage Phone Companion sidecar (`cloak-handoff`) into Contents/MacOS/cloak-handoff,
# matching app/build.sh:172, HandoffBridge::locate_sidecar(), and cloak_door::locate_handoff_sidecar().
if [ -n "${CLOAK_HANDOFF_BIN:-}" ]; then
  install -m 0755 "$CLOAK_HANDOFF_BIN" "$STAGE_APP/Contents/MacOS/cloak-handoff"
  STAGED_HANDOFF=1
  HANDOFF_STATUS="staged from CLOAK_HANDOFF_BIN -> Contents/MacOS/cloak-handoff"
elif [ "$BUNDLE_HELPERS" -eq 1 ]; then
  if command -v go >/dev/null 2>&1 && [ -f "$ROOT/handoff/go.mod" ]; then
    HANDOFF_CACHE="${BIN_DIR}/cloak-handoff"
    mkdir -p "$BIN_DIR"
    if dir_newer_than "$ROOT/handoff" "$HANDOFF_CACHE"; then
      echo "==> Building cloak-handoff (Go static sidecar)"
      (
        cd "$ROOT/handoff"
        CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o "$HANDOFF_CACHE" .
      )
    fi
    install -m 0755 "$HANDOFF_CACHE" "$STAGE_APP/Contents/MacOS/cloak-handoff"
    STAGED_HANDOFF=1
    HANDOFF_STATUS="built via go -> Contents/MacOS/cloak-handoff"
  elif [ -f "$ROOT/handoff/cloak-handoff" ]; then
    install -m 0755 "$ROOT/handoff/cloak-handoff" "$STAGE_APP/Contents/MacOS/cloak-handoff"
    STAGED_HANDOFF=1
    HANDOFF_STATUS="staged prebuilt handoff/cloak-handoff -> Contents/MacOS/cloak-handoff"
  else
    HANDOFF_STATUS="skipped (go toolchain not installed and no prebuilt handoff/cloak-handoff)"
    echo "warning: $HANDOFF_STATUS" >&2
  fi
fi

# Build or stage the native macOS Apple Speech dictation helper (`cloak-dictate`).
DICTATE_CANDIDATE=""
if [ -n "${CLOAK_DICTATION_BIN:-}" ]; then
  DICTATE_CANDIDATE="$CLOAK_DICTATION_BIN"
  DICTATE_STATUS="staged from CLOAK_DICTATION_BIN -> Contents/Helpers/cloak-dictate"
elif [ "$BUNDLE_HELPERS" -eq 1 ] && [ -x "$ROOT/desktop/helpers/macos-dictate/build.sh" ]; then
  DICTATE_BUILT="${BIN_DIR}/cloak-dictate"
  mkdir -p "$BIN_DIR"
  if dir_newer_than "$ROOT/desktop/helpers/macos-dictate" "$DICTATE_BUILT"; then
    echo "==> Building macOS on-device dictation helper (cloak-dictate)"
    "$ROOT/desktop/helpers/macos-dictate/build.sh" "$DICTATE_BUILT"
  fi
  DICTATE_CANDIDATE="$DICTATE_BUILT"
  DICTATE_STATUS="built via macos-dictate/build.sh -> Contents/Helpers/cloak-dictate"
elif [ "$BUNDLE_HELPERS" -eq 1 ]; then
  for cand in "${BIN_DIR}/cloak-dictate" "$ROOT/desktop/build/cloak-dictate"; do
    if [ -f "$cand" ]; then
      DICTATE_CANDIDATE="$cand"
      DICTATE_STATUS="staged prebuilt $cand -> Contents/Helpers/cloak-dictate"
      break
    fi
  done
  if [ -z "$DICTATE_CANDIDATE" ]; then
    DICTATE_STATUS="skipped (macos-dictate builder/prebuilt not found)"
  fi
fi
if [ -n "$DICTATE_CANDIDATE" ] && [ -f "$DICTATE_CANDIDATE" ]; then
  install -m 0755 "$DICTATE_CANDIDATE" "$STAGE_APP/Contents/Helpers/cloak-dictate"
  if [ "$BUILD_PROFILE" = "release" ]; then
    strip -x "$STAGE_APP/Contents/Helpers/cloak-dictate" 2>/dev/null || true
  fi
  STAGED_HELPERS+=("cloak-dictate")
  STAGED_DICTATE=1
fi

# Optional non-fatal build/stage of macOS Virtualization check host + arm64 Linux guest init.
if [ "$BUNDLE_HELPERS" -eq 1 ] && [ -x "$ROOT/desktop/helpers/macos-check-host/build.sh" ]; then
  CHECK_HOST_STAGE="${BIN_DIR}/check-host-out"
  mkdir -p "$CHECK_HOST_STAGE"
  CHECK_HOST_OK=1
  if dir_newer_than "$ROOT/desktop/helpers/macos-check-host" "$CHECK_HOST_STAGE/cloak-check-host"; then
    if ! "$ROOT/desktop/helpers/macos-check-host/build.sh" "$CHECK_HOST_STAGE"; then
      CHECK_HOST_OK=0
    fi
  fi
  if [ "$CHECK_HOST_OK" -eq 1 ]; then
    if [ -f "$CHECK_HOST_STAGE/cloak-check-host" ]; then
      install -m 0755 "$CHECK_HOST_STAGE/cloak-check-host" \
        "$STAGE_APP/Contents/Helpers/cloak-check-host"
      if [ "$BUILD_PROFILE" = "release" ]; then
        strip -x "$STAGE_APP/Contents/Helpers/cloak-check-host" 2>/dev/null || true
      fi
      STAGED_CHECK_HOST=1
    fi
    if [ -f "$CHECK_HOST_STAGE/cloak-check-linux-arm64" ]; then
      install -m 0644 "$CHECK_HOST_STAGE/cloak-check-linux-arm64" \
        "$STAGE_APP/Contents/Resources/cloak-check-linux-arm64"
      STAGED_CHECK_GUEST=1
    fi
    CHECK_HOST_STATUS="staged (host=${STAGED_CHECK_HOST}, linux-arm64=${STAGED_CHECK_GUEST})"
  else
    CHECK_HOST_STATUS="skipped (macos-check-host build failed)"
    echo "warning: optional macos-check-host build failed; continuing without check host." >&2
  fi
elif [ "$BUNDLE_HELPERS" -eq 1 ]; then
  CHECK_HOST_STATUS="skipped (macos-check-host builder not found)"
fi

# Build or stage offline website capture helpers (`cloak-web` + `firecrawl-local`) into
# Contents/Resources/web-tools/, matching find_cloak_web_helper() and web-tools/cloak_web.py.
# Never run `strip` on PyInstaller --onefile binaries (`cloak-web`) or the embedded archive breaks.
WEB_TOOLS_SRC=""
if [ -n "${CLOAK_WEB_TOOLS_DIR:-}" ]; then
  WEB_TOOLS_SRC="$CLOAK_WEB_TOOLS_DIR"
  WEB_TOOLS_STATUS="staged from CLOAK_WEB_TOOLS_DIR -> Contents/Resources/web-tools/"
elif [ "$BUNDLE_HELPERS" -eq 1 ]; then
  for cand_dir in "$ROOT/web-tools/build/dist" "$ROOT/web-tools/dist"; do
    if [ -f "$cand_dir/cloak-web" ] && [ -f "$cand_dir/firecrawl-local" ]; then
      WEB_TOOLS_SRC="$cand_dir"
      WEB_TOOLS_STATUS="staged prebuilt ${cand_dir} -> Contents/Resources/web-tools/"
      break
    fi
  done
  if [ -z "$WEB_TOOLS_SRC" ]; then
    if [ "$SKIP_WEB_TOOLS" = "1" ]; then
      WEB_TOOLS_STATUS="skipped (--no-web-tools / CLOAK_SKIP_WEB_TOOLS=1)"
    elif [ -f "$ROOT/web-tools/build.py" ] && command -v uv >/dev/null 2>&1 && command -v cargo >/dev/null 2>&1; then
      echo "==> Building cloak-web + firecrawl-local via web-tools/build.py"
      WEB_TOOLS_STAGE="$STAGE_ROOT/web-tools-out"
      WEB_TOOLS_ARGS=("$ROOT/web-tools/build.py" "$WEB_TOOLS_STAGE")
      if [ "$SIGN_MODE" = "developer_id" ]; then
        WEB_TOOLS_ARGS+=(--codesign-identity "$SIGN_IDENTITY")
      fi
      # Keep build-time proc macros loadable by dyld. Only strip staged executables.
      if CARGO_PROFILE_RELEASE_STRIP=none uv run "${WEB_TOOLS_ARGS[@]}"; then
        if [ -f "$WEB_TOOLS_STAGE/cloak-web" ] && [ -f "$WEB_TOOLS_STAGE/firecrawl-local" ]; then
          WEB_TOOLS_SRC="$WEB_TOOLS_STAGE"
          WEB_TOOLS_STATUS="built via web-tools/build.py -> Contents/Resources/web-tools/"
        else
          WEB_TOOLS_STATUS="skipped (web-tools/build.py completed without cloak-web + firecrawl-local)"
        fi
      else
        WEB_TOOLS_STATUS="skipped (web-tools/build.py prerequisites/cache unavailable)"
        echo "warning: optional web-tools/build.py failed; continuing without cloak-web." >&2
      fi
    else
      WEB_TOOLS_STATUS="skipped (requires uv + cargo for web-tools/build.py or CLOAK_WEB_TOOLS_DIR)"
    fi
  fi
fi

if [ -n "$WEB_TOOLS_SRC" ]; then
  mkdir -p "$STAGE_APP/Contents/Resources/web-tools"
  install -m 0755 "$WEB_TOOLS_SRC/cloak-web" "$STAGE_APP/Contents/Resources/web-tools/cloak-web"
  install -m 0755 "$WEB_TOOLS_SRC/firecrawl-local" "$STAGE_APP/Contents/Resources/web-tools/firecrawl-local"
  for extra in "$WEB_TOOLS_SRC"/*-LICENSE "$WEB_TOOLS_SRC"/firecrawl-local-*.crate; do
    if [ -f "$extra" ]; then
      install -m 0644 "$extra" "$STAGE_APP/Contents/Resources/web-tools/"
    fi
  done
  STAGED_WEB_TOOLS=1
fi

TOR_SRC=""
if [ "$SKIP_TOR_FETCH" = "1" ]; then
  TOR_STATUS="skipped (CLOAK_SKIP_TOR_FETCH=1)"
else
  for tor_cand in "${CLOAK_TOR_DIR:-}" "$ROOT/host/.build/tor" "/Applications/Cloak.app/Contents/Resources/tor"; do
    if [ -n "$tor_cand" ] && [ -f "$tor_cand/tor" ] && [ -f "$tor_cand/libevent-2.1.7.dylib" ]; then
      TOR_SRC="$tor_cand"
      break
    fi
  done
  if [ -n "$TOR_SRC" ]; then
    mkdir -p "$STAGE_APP/Contents/Resources/tor"
    install -m 0755 "$TOR_SRC/libevent-2.1.7.dylib" "$STAGE_APP/Contents/Resources/tor/libevent-2.1.7.dylib"
    install -m 0755 "$TOR_SRC/tor" "$STAGE_APP/Contents/Resources/tor/tor"
    STAGED_TOR=1
    TOR_STATUS="staged from ${TOR_SRC} -> Contents/Resources/tor/"
  fi
fi

# Build or stage custody wallet sidecar (`cloak-wallet`) into Contents/Helpers/cloak-wallet.
# Uses its own target dir and `env -u RUSTUP_TOOLCHAIN` so wallet/rust-toolchain.toml (1.97.1)
# never mixes artifacts into CARGO_TARGET_DIR (1.100.1).
WALLET_CANDIDATE=""
if [ "$BUNDLE_WALLET" -eq 1 ]; then
  if [ -n "${CLOAK_WALLET_BIN:-}" ]; then
    WALLET_CANDIDATE="$CLOAK_WALLET_BIN"
    WALLET_STATUS="staged from CLOAK_WALLET_BIN -> Contents/Helpers/cloak-wallet"
  elif [ ! -f "$ROOT/wallet/Cargo.toml" ]; then
    if [ "$WALLET_REQUIRED" -eq 1 ]; then
      echo "error: missing '$ROOT/wallet/Cargo.toml' required for --with-wallet" >&2
      exit 1
    fi
    WALLET_STATUS="skipped (wallet/Cargo.toml not found)"
    echo "warning: $WALLET_STATUS" >&2
  else
    WALLET_TOOLCHAIN=""
    if [ -f "$ROOT/wallet/rust-toolchain.toml" ]; then
      WALLET_TOOLCHAIN="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' \
        "$ROOT/wallet/rust-toolchain.toml" | head -n 1)"
    fi
    WALLET_TOOLCHAIN="${WALLET_TOOLCHAIN:-1.97.1}"
    if ! command -v rustup >/dev/null 2>&1 ||
       ! rustup toolchain list 2>/dev/null | awk -v tc="$WALLET_TOOLCHAIN" \
         '{t=$1} t==tc || index(t, tc "-")==1 {found=1} END{exit !found}'; then
      if [ "$WALLET_REQUIRED" -eq 1 ]; then
        echo "error: rustup toolchain '${WALLET_TOOLCHAIN}' is required for cloak-wallet (--with-wallet)" >&2
        exit 1
      fi
      WALLET_STATUS="skipped (rustup toolchain ${WALLET_TOOLCHAIN} not installed)"
      echo "warning: $WALLET_STATUS" >&2
    else
      echo "==> Building cloak-wallet (release, toolchain=${WALLET_TOOLCHAIN}, target=${WALLET_TARGET_DIR})"
      WALLET_ENV=(env -u RUSTUP_TOOLCHAIN "CARGO_TARGET_DIR=${WALLET_TARGET_DIR}" CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_STRIP=none)
      if [ -n "${RUSTC_WRAPPER:-}" ]; then
        WALLET_ENV+=("RUSTC_WRAPPER=${RUSTC_WRAPPER}")
      fi
      if command -v lockf >/dev/null 2>&1; then
        (cd "$ROOT/wallet" && lockf -k "$BUILD_LOCK" "${WALLET_ENV[@]}" cargo build --locked --release --bin cloak-wallet)
      else
        (cd "$ROOT/wallet" && "${WALLET_ENV[@]}" cargo build --locked --release --bin cloak-wallet)
      fi
      WALLET_CANDIDATE="${WALLET_TARGET_DIR}/release/cloak-wallet"
      if [ ! -f "$WALLET_CANDIDATE" ]; then
        echo "error: expected built wallet binary at '$WALLET_CANDIDATE'" >&2
        exit 1
      fi
      WALLET_STATUS="built via wallet/ (${WALLET_TOOLCHAIN}) -> Contents/Helpers/cloak-wallet"
    fi
  fi
fi

if [ -n "$WALLET_CANDIDATE" ]; then
  install -m 0755 "$WALLET_CANDIDATE" "$STAGE_APP/Contents/Helpers/cloak-wallet"
  if [ "$BUILD_PROFILE" = "release" ]; then
    strip -x "$STAGE_APP/Contents/Helpers/cloak-wallet" 2>/dev/null || true
  fi
  if [ -f "$ROOT/wallet/THIRD-PARTY-NOTICES.txt" ]; then
    install -m 0644 "$ROOT/wallet/THIRD-PARTY-NOTICES.txt" \
      "$STAGE_APP/Contents/Resources/Shielded-Wallet-Notices.txt"
  fi
  STAGED_HELPERS+=("cloak-wallet")
  STAGED_WALLET=1
fi

if [ -z "${CLOAK_APPLE_FM_BIN:-}" ] && [ "$BUNDLE_HELPERS" -eq 1 ] && [ "$(uname -m)" = arm64 ]; then
  sdk_major="$(xcrun --sdk macosx --show-sdk-version | cut -d. -f1)"
  if [ "$sdk_major" -ge 26 ]; then
    echo "==> Building on-device Apple Intelligence helper"
    MACOSX_DEPLOYMENT_TARGET=26.0 SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" \
      run_cargo "$ROOT/desktop/helpers/apple-fm" build --locked ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} --bin cloak-apple-fm
    CLOAK_APPLE_FM_BIN="$BIN_DIR/cloak-apple-fm"
  fi
fi
if [ -n "${CLOAK_APPLE_FM_BIN:-}" ]; then
  install -m 0644 "$ROOT/desktop/helpers/apple-fm/NOTICE.txt" "$STAGE_APP/Contents/Resources/Apple-FM-Notices.txt"
  install -m 0755 "$CLOAK_APPLE_FM_BIN" "$STAGE_APP/Contents/Helpers/cloak-apple-fm"
  if [ "$BUILD_PROFILE" = "release" ]; then
    strip -x "$STAGE_APP/Contents/Helpers/cloak-apple-fm" 2>/dev/null || true
  fi
  STAGED_HELPERS+=("cloak-apple-fm")
  STAGED_APPLE_FM=1
  APPLE_FM_STATUS="staged -> Contents/Helpers/cloak-apple-fm"
fi

echo "==> Helper staging summary:"
echo "    cloak-agent / cloak-share-worker : $([ "$BUNDLE_HELPERS" -eq 1 ] && echo 'staged -> Contents/Helpers/' || echo 'skipped (--no-helpers)')"
echo "    cloak-near / cloak-sender        : $([ "$BUNDLE_HELPERS" -eq 1 ] && echo 'staged -> Contents/Helpers/' || echo 'skipped (--no-helpers)')"
echo "    llama-server (b13595)            : ${LLAMA_SERVER_STATUS}"
echo "    tor                              : ${TOR_STATUS}"
echo "    cloak-wallet                     : ${WALLET_STATUS}"
echo "    cloak-handoff                    : ${HANDOFF_STATUS}"
echo "    cloak-dictate                    : ${DICTATE_STATUS}"
echo "    cloak-apple-fm                   : ${APPLE_FM_STATUS}"
echo "    cloak-check-host                 : ${CHECK_HOST_STATUS}"
echo "    cloak-web + firecrawl-local      : ${WEB_TOOLS_STATUS}"
echo "    CloakWidgets.appex               : ${WIDGETS_STATUS}"

cp "$ICON_SRC" "$STAGE_APP/Contents/Resources/AppIcon.icns"
if [ -d "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode" ]; then
  mkdir -p "$STAGE_APP/Contents/Resources/Nanocode-Licenses"
  for lic in LICENSE-APACHE LICENSE-MIT; do
    if [ -f "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode/$lic" ]; then
      cp "$ROOT/agent-worker/THIRD_PARTY_LICENSES/nanocode/$lic" \
        "$STAGE_APP/Contents/Resources/Nanocode-Licenses/"
    fi
  done
fi

SOURCE_AFTER="$(source_snapshot 2>/dev/null)"
SPARKLE_PUBKEY="$(plutil -extract update_key raw "$ROOT/app/release.json" 2>/dev/null || echo "Dw2edhocMd1y+8c+Q5Lm0kG15miKI4TX+zj7tYuomjk=")"

python3 - "$PLIST_TEMPLATE" "$STAGE_APP/Contents/Info.plist" \
  "$DISPLAY_NAME" "$BUNDLE_ID" "$SHORT_VERSION" "$BUILD_NUMBER" "$URL_SCHEME" "$CHANNEL" "$DEV_LABEL_LOWER" \
  "$SPARKLE_PUBKEY" "$SOURCE_BEFORE" "$SOURCE_AFTER" "$BUILD_PROFILE" "$GIT_BRANCH" "$DEV_TOPIC" <<'PY'
import os, plistlib, sys
from pathlib import Path

(
    tpl_path, out_path, display_name, bundle_id, short_ver, build_num,
    url_scheme, channel, label_lower, sparkle_pubkey, before, after, profile,
    git_branch, dev_topic,
) = sys.argv[1:16]
expected_scheme = "cloak" if channel == "prod" else f"cloak-dev-{label_lower}"
if url_scheme != expected_scheme:
    raise SystemExit(f"refusing URL scheme '{url_scheme}' for channel={channel} (expected '{expected_scheme}')")
xml = Path(tpl_path).read_text(encoding="utf-8")
replacements = {
    "__BUNDLE_DISPLAY_NAME__": display_name,
    "__BUNDLE_NAME__": display_name,
    "__BUNDLE_IDENTIFIER__": bundle_id,
    "__MACOSX_DEPLOYMENT_TARGET__": os.environ["MACOSX_DEPLOYMENT_TARGET"],
    "__BUNDLE_SHORT_VERSION__": short_ver,
    "__BUNDLE_VERSION__": build_num,
    "__URL_SCHEME_NAME__": f"{bundle_id}.action",
    "__URL_SCHEME__": url_scheme,
}
for key, val in replacements.items():
    xml = xml.replace(key, val)
if "__" in xml:
    raise SystemExit("rendered Info.plist still contains unreplaced '__' template placeholder")
parsed = plistlib.loads(xml.encode())
commit, tree, state = before.split()
parsed["CloakBuildIdentity"] = {
    "commit": commit, "tree": tree, "sourceState": state,
    "sourceVerified": state == "clean" and before == after,
    "profile": profile, "version": short_ver, "build": build_num,
}
if channel == "prod":
    parsed["SUPublicEDKey"] = sparkle_pubkey
else:
    parsed["CloakDevMeta"] = {"branch": git_branch, "topic": dev_topic or label_lower}
Path(out_path).write_bytes(plistlib.dumps(parsed, sort_keys=False))
if parsed.get("CFBundleDisplayName") != display_name:
    raise SystemExit(f"CFBundleDisplayName mismatch: {parsed.get('CFBundleDisplayName')!r}")
if parsed.get("CFBundleName") != display_name:
    raise SystemExit(f"CFBundleName mismatch: {parsed.get('CFBundleName')!r}")
if parsed.get("CFBundleIdentifier") != bundle_id:
    raise SystemExit(f"CFBundleIdentifier mismatch: {parsed.get('CFBundleIdentifier')!r}")
schemes = [
    s
    for entry in parsed.get("CFBundleURLTypes", [])
    for s in entry.get("CFBundleURLSchemes", [])
]
if schemes != [expected_scheme]:
    raise SystemExit(f"expected CFBundleURLSchemes == [{expected_scheme!r}], got {schemes!r}")
PY

plutil -lint "$STAGE_APP/Contents/Info.plist" >/dev/null
if [ "$CHANNEL" = "prod" ]; then
  # The 0.11.x updater checks the staged executable by its original name before installing.
  ln -s cloak-desktop "$STAGE_APP/Contents/MacOS/RegentsCloak"
fi

echo "==> Signing bundle inside-out (identity=${SIGN_IDENTITY}, mode=${SIGN_MODE})"
if [ "$BUNDLE_HELPERS" -eq 1 ]; then
  sign_target "$STAGE_APP/Contents/MacOS/cloak"
fi
for helper in ${STAGED_HELPERS[@]+"${STAGED_HELPERS[@]}"}; do
  if [ "$helper" = cloak-dictate ]; then
    sign_target --entitlements "$ROOT/desktop/helpers/macos-dictate/Dictate.entitlements" \
      "$STAGE_APP/Contents/Helpers/$helper"
  else
    sign_target "$STAGE_APP/Contents/Helpers/$helper"
  fi
done
if [ "$STAGED_LLAMA_SERVER" -eq 1 ]; then
  for lib in "$STAGE_APP/Contents/Helpers/"*.dylib; do
    if [ -f "$lib" ]; then
      sign_target "$lib"
    fi
  done
  sign_target "$STAGE_APP/Contents/Helpers/llama-server"
fi
if [ "$STAGED_CHECK_HOST" -eq 1 ]; then
  sign_target --entitlements "$ROOT/desktop/helpers/macos-check-host/CheckHost.entitlements" \
    "$STAGE_APP/Contents/Helpers/cloak-check-host"
fi
if [ "$STAGED_HANDOFF" -eq 1 ]; then
  sign_target "$STAGE_APP/Contents/MacOS/cloak-handoff"
fi
if [ "$STAGED_WEB_TOOLS" -eq 1 ]; then
  sign_target "$STAGE_APP/Contents/Resources/web-tools/firecrawl-local"
  sign_target "$STAGE_APP/Contents/Resources/web-tools/cloak-web"
fi
if [ "$STAGED_TOR" -eq 1 ]; then
  sign_target "$STAGE_APP/Contents/Resources/tor/libevent-2.1.7.dylib"
  sign_target "$STAGE_APP/Contents/Resources/tor/tor"
fi
if [ "$STAGED_WIDGETS" -eq 1 ] && [ -d "$STAGE_APP/Contents/PlugIns/CloakWidgets.appex" ]; then
  sign_target --entitlements "$WIDGET_ENTITLEMENTS" "$STAGE_APP/Contents/PlugIns/CloakWidgets.appex"
fi

# Pin SHA-256 digests AFTER helper/sidecar signing (codesign rewrites Mach-O headers)
# and BEFORE sealing the outer .app bundle.
if [ -z "$RUNTIME_PACKS_MANIFEST" ]; then
  if [ -f "$ROOT/desktop/packaging/runtime-packs-macos.json" ]; then
    RUNTIME_PACKS_MANIFEST="$ROOT/desktop/packaging/runtime-packs-macos.json"
  elif [ "$(uname -m)" = arm64 ] && [ -f "$ROOT/desktop/packaging/runtime-packs-macos-arm64.json" ]; then
    RUNTIME_PACKS_MANIFEST="$ROOT/desktop/packaging/runtime-packs-macos-arm64.json"
  fi
fi
python3 - "$STAGE_APP/Contents" "$RUNTIME_PACKS_MANIFEST" "$(uname -m)" "$CHANNEL" <<'PY'
import hashlib, json, os, plistlib, sys
from pathlib import Path

contents_dir = Path(sys.argv[1])
packs_manifest_arg = sys.argv[2].strip()
raw_arch = sys.argv[3].strip().lower()
bundle_channel = sys.argv[4].strip()
target_arch = "aarch64" if raw_arch in ("arm64", "aarch64") else "x86_64"
manifest_out = contents_dir / "Resources" / "manifest.json"
identity = plistlib.loads((contents_dir / "Info.plist").read_bytes())["CloakBuildIdentity"]

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()

targets = sorted(contents_dir.glob("Helpers/*"))
targets.extend(contents_dir / rel for rel in (
    "MacOS/cloak",
    "MacOS/cloak-handoff",
    "Resources/cloak-check-linux-arm64",
    "Resources/web-tools/cloak-web",
    "Resources/web-tools/firecrawl-local",
    "Resources/tor/tor",
    "Resources/tor/libevent-2.1.7.dylib",
))

pins = [
    {
        "part": path.name.replace("-", "_"),
        "path": path.relative_to(contents_dir).as_posix(),
        "sha256": sha256_file(path),
    }
    for path in targets if path.is_file()
]

runtime_packs = []
if packs_manifest_arg:
    pm_path = Path(packs_manifest_arg)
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
    "channel": bundle_channel,
    "release": identity["version"],
    "build": identity["build"],
    "targetOs": "macos",
    "targetArch": target_arch,
    "buildIdentity": identity,
    "pins": pins,
    "runtimePacks": runtime_packs,
}
fragments = os.environ.get("CLOAK_RUNTIME_PACK_FRAGMENTS_DIR")
if fragments:
    seen_parts = {p["part"] for p in manifest["pins"]}
    seen_packs = {p.get("id") for p in runtime_packs}
    for frag_path in sorted(Path(fragments).glob("*.manifest-fragment.json")):
        frag = json.loads(frag_path.read_text(encoding="utf-8"))
        for pin in frag.get("pins", []):
            if pin.get("part") and pin["part"] not in seen_parts:
                manifest["pins"].append(pin)
                seen_parts.add(pin["part"])
        for pack in frag.get("runtimePacks", []) + frag.get("runtime_packs", []):
            pid = pack.get("id")
            if pid and pid not in seen_packs:
                norm = dict(pack)
                if "archive_url" in norm and "archiveUrl" not in norm:
                    norm["archiveUrl"] = norm.pop("archive_url")
                if "archive_size" in norm and "archiveSize" not in norm:
                    norm["archiveSize"] = norm.pop("archive_size")
                if "archive_sha256" in norm and "archiveSha256" not in norm:
                    norm["archiveSha256"] = norm.pop("archive_sha256")
                manifest["runtimePacks"].append(norm)
                seen_packs.add(pid)
manifest_out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
PY

OUTER_ENTITLEMENTS="$ENTITLEMENTS"
if [ "$STAGED_WIDGETS" -eq 1 ]; then
  OUTER_ENTITLEMENTS="$PROD_ENTITLEMENTS"
fi
sign_target --entitlements "$OUTER_ENTITLEMENTS" "$STAGE_APP"
codesign --verify --deep --strict --verbose=2 "$STAGE_APP"

if [ "$SIGN_MODE" = "developer_id" ]; then
  while IFS= read -r part; do
    details="$(codesign -dvv "$part" 2>&1)"
    if ! printf '%s\n' "$details" | grep -q '^CodeDirectory .*flags=0x[0-9a-f]*([^)]*runtime' ||
       ! printf '%s\n' "$details" | grep -q '^Timestamp='; then
      echo "error: $part lacks hardened runtime or secure timestamp" >&2
      exit 1
    fi
  done < <(find "$STAGE_APP" -type f -perm +111)
fi

if [ "$CHANNEL" = "prod" ]; then
  echo "==> Enforcing production exclusion gate on ${STAGE_APP}"
  python3 "$ROOT/scripts/verify_prod_exclusion.py" "$STAGE_APP"
fi

echo "==> Probing staged bundle helper discovery & manifest verification"
PROBE_JSON="$(env -u CLOAK_HANDOFF_BIN -u CLOAK_WEB_HELPER_BIN -u CLOAK_WALLET_BIN -u CLOAK_NEAR_BIN -u CLOAK_SENDER_BIN "$STAGE_APP/Contents/MacOS/cloak-desktop" --bundle-probe-json -)"
printf '%s\n' "$PROBE_JSON"

python3 - "$DISPLAY_NAME" "$BUNDLE_ID" "$CHANNEL" "$DEV_LABEL" "$BUNDLE_HELPERS" \
  "$STAGED_LLAMA_SERVER" "$STAGED_HANDOFF" "$STAGED_DICTATE" "$STAGED_CHECK_HOST" "$STAGED_CHECK_GUEST" \
  "$STAGED_WEB_TOOLS" "$STAGED_WALLET" "$STAGED_APPLE_FM" \
  "$STAGE_APP/Contents" "$PROBE_JSON" <<'PY'
import hashlib, json, os, plistlib, sys
from pathlib import Path

(
    display_name,
    bundle_id,
    bundle_channel,
    dev_label,
    bundle_helpers_flag,
    staged_llama_server,
    staged_handoff,
    staged_dictate,
    staged_check_host,
    staged_check_guest,
    staged_web_tools,
    staged_wallet,
    staged_apple_fm,
    contents_str,
    raw,
) = sys.argv[1:17]
contents = Path(contents_str)
data = json.loads(raw)
assert data["channel"] == bundle_channel, f"expected {bundle_channel} channel: {data}"
assert data["displayName"] == display_name, f"displayName mismatch: {data}"
assert data["bundleId"] == bundle_id, f"bundleId mismatch: {data}"
if bundle_channel == "prod":
    assert data["defaultDataDir"].endswith("Regents Cloak"), (
        f"unexpected prod defaultDataDir: {data}"
    )
else:
    assert data["defaultDataDir"].endswith(f"Regents Cloak GPUI Dev {dev_label}"), (
        f"unexpected dev defaultDataDir: {data}"
    )
assert data["appIconExists"] is True, f"AppIcon.icns missing: {data}"
assert data["manifestPath"], f"manifest.json not discovered: {data}"

manifest = json.loads((contents / "Resources" / "manifest.json").read_text(encoding="utf-8"))
identity = plistlib.loads((contents / "Info.plist").read_bytes())["CloakBuildIdentity"]
if data.get("buildIdentity") != identity or manifest["buildIdentity"] != identity:
    raise SystemExit("Signed build identity mismatch")
if data.get("executableSha256") != hashlib.sha256((contents / "MacOS/cloak-desktop").read_bytes()).hexdigest():
    raise SystemExit("Signed executable hash mismatch")
if not identity["sourceVerified"]:
    print("Development only. Source was dirty, changed during compilation or could not be identified.")
pins_by_path = {entry["path"]: entry["sha256"] for entry in manifest["pins"]}

def assert_pinned(rel: str, require_exec: bool = True) -> None:
    path = contents / rel
    assert path.is_file(), f"expected staged helper at {path}"
    if require_exec:
        assert os.access(path, os.X_OK), f"expected executable helper at {path}"
    assert rel in pins_by_path, f"{rel} missing from manifest.json pins: {sorted(pins_by_path)}"
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == pins_by_path[rel], f"SHA-256 mismatch for {rel}: {actual} != {pins_by_path[rel]}"

if bundle_helpers_flag == "1":
    by_name = {h["name"]: h for h in data["helpers"]}
    for req in ("cloak-agent", "cloak-share-worker", "cloak-near", "cloak-sender"):
        assert req in by_name, f"missing probe entry for {req}"
        h = by_name[req]
        assert h["discoverable"] is True, f"{req} not discoverable: {h}"
        assert h["manifestVerified"] is True, f"{req} manifest check failed: {h}"
    if staged_dictate == "1":
        h = by_name["cloak-dictate"]
        assert h["discoverable"] is True and h["manifestVerified"] is True, f"cloak-dictate failed: {h}"
    assert_pinned("Helpers/cloak-sender", require_exec=True)
if staged_llama_server == "1":
    assert_pinned("Helpers/llama-server", require_exec=True)
    by_name = {h["name"]: h for h in data["helpers"]}
    h = by_name.get("llama-server")
    assert h is not None and h["discoverable"] is True and h["manifestVerified"] is True, (
        f"llama-server bundle probe failed: {h}"
    )
    assert not list((contents / "MacOS").glob("*.dylib")), "loose .dylibs must never be staged in Contents/MacOS/"
if staged_handoff == "1":
    assert_pinned("MacOS/cloak-handoff", require_exec=True)
if staged_check_host == "1":
    assert_pinned("Helpers/cloak-check-host", require_exec=True)
if staged_check_guest == "1":
    assert_pinned("Resources/cloak-check-linux-arm64", require_exec=False)
if staged_web_tools == "1":
    assert_pinned("Resources/web-tools/cloak-web", require_exec=True)
    assert_pinned("Resources/web-tools/firecrawl-local", require_exec=True)
if staged_wallet == "1":
    assert_pinned("Helpers/cloak-wallet", require_exec=True)
if staged_apple_fm == "1":
    assert_pinned("Helpers/cloak-apple-fm", require_exec=True)
PY

if [ "$DO_INSTALL" -eq 1 ]; then
  echo "==> Installing atomically to ${INSTALL_APP}"
  TMP_INSTALL="/Applications/.${DISPLAY_NAME}.app.staging.$$"
  OLD_INSTALL="/Applications/.${DISPLAY_NAME}.app.previous.$$"
  rm -rf "$TMP_INSTALL" "$OLD_INSTALL"
  ditto "$STAGE_APP" "$TMP_INSTALL"
  diff -qr "$STAGE_APP/Contents" "$TMP_INSTALL/Contents"
  if [ -e "$INSTALL_APP" ]; then
    mv "$INSTALL_APP" "$OLD_INSTALL"
  fi
  mv "$TMP_INSTALL" "$INSTALL_APP"
  TMP_INSTALL=""
  if [ -e "$OLD_INSTALL" ]; then
    unregister_bundle "$OLD_INSTALL"
    rm -rf "$OLD_INSTALL"
  fi
  OLD_INSTALL=""

  # Unregister and remove staged copy immediately so Spotlight/LaunchServices only tracks /Applications/Cloak Dev <Letter>.app.
  unregister_bundle "$STAGE_APP"
  rm -rf "$STAGE_ROOT"

  codesign --verify --deep --strict --verbose=2 "$INSTALL_APP"
  ACTUAL_NAME="$(plutil -extract CFBundleDisplayName raw "$INSTALL_APP/Contents/Info.plist")"
  ACTUAL_ID="$(plutil -extract CFBundleIdentifier raw "$INSTALL_APP/Contents/Info.plist")"
  ACTUAL_SCHEMES="$(python3 -c 'import plistlib,sys; p=plistlib.loads(open(sys.argv[1],"rb").read()); print(",".join(s for e in p.get("CFBundleURLTypes",[]) for s in e.get("CFBundleURLSchemes",[])))' "$INSTALL_APP/Contents/Info.plist")"
  if [ "$ACTUAL_NAME" != "$DISPLAY_NAME" ] || [ "$ACTUAL_ID" != "$BUNDLE_ID" ] || [ "$ACTUAL_SCHEMES" != "$URL_SCHEME" ]; then
    echo "error: installed Info.plist mismatch ($ACTUAL_NAME / $ACTUAL_ID / schemes=$ACTUAL_SCHEMES)" >&2
    exit 1
  fi
  echo "==> Installed and verified: ${INSTALL_APP} (${ACTUAL_ID}, scheme=${ACTUAL_SCHEMES})"
  du -sh "$INSTALL_APP" "$INSTALL_APP/Contents/MacOS/cloak-desktop"
  if [ -x "$HOME/.local/bin/cloak-app-gc" ]; then
    "$HOME/.local/bin/cloak-app-gc" --prune-merged || true
  fi
elif [ -n "$OUT_BUNDLE" ]; then
  echo "==> Exporting verified signed bundle to ${OUT_BUNDLE}"
  mkdir -p "$(dirname "$OUT_BUNDLE")"
  rm -rf "$OUT_BUNDLE"
  ditto "$STAGE_APP" "$OUT_BUNDLE"
  diff -qr "$STAGE_APP/Contents" "$OUT_BUNDLE/Contents"
  codesign --verify --deep --strict --verbose=2 "$OUT_BUNDLE"
  echo "==> Exported and verified: ${OUT_BUNDLE} (${BUNDLE_ID}, channel=${CHANNEL}, version=${SHORT_VERSION}-${BUILD_NUMBER})"
  du -sh "$OUT_BUNDLE" "$OUT_BUNDLE/Contents/MacOS/cloak-desktop"
else
  echo "==> Verified staged bundle (--no-install); cleaning up ${STAGE_ROOT}"
fi
