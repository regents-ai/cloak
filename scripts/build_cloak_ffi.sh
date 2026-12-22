#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${1:-debug}"
DEV_PRIVATE_FUNDS=0
WITH_SHARE_WORKER=0
shift || true
for arg in "$@"; do
  case "$arg" in
    --dev-private-funds) DEV_PRIVATE_FUNDS=1 ;;
    --with-share-worker) WITH_SHARE_WORKER=1 ;;
    *) echo "error: unknown flag '$arg'" >&2; exit 2 ;;
  esac
done

CARGO_ARGS=(build --locked -p cloak-ffi --manifest-path "$ROOT/core/Cargo.toml")
if [[ "$WITH_SHARE_WORKER" == "1" ]]; then
  CARGO_ARGS+=(-p cloak-model-share --lib --bin cloak-share-worker)
fi
if [[ -n "${CLOAK_BUILD_JOBS:-}" ]]; then
  CARGO_ARGS+=(-j "$CLOAK_BUILD_JOBS")
fi
if [[ "$DEV_PRIVATE_FUNDS" == "1" ]]; then
  CARGO_ARGS+=(--features dev-private-funds)
fi
if [[ "$PROFILE" == "release" ]]; then
  CARGO_ARGS+=(--release)
  LIB_PATH="$ROOT/core/target/release/libcloak_ffi.a"
else
  LIB_PATH="$ROOT/core/target/debug/libcloak_ffi.a"
fi

if [[ "$(uname -s)" == "Darwin" ]]; then
  export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-26.0}"
  # macOS 27 ld64 misaligns LINKEDIT string pools in proc-macro dylibs when Cargo
  # strips debuginfo in release builds; SwiftPM strips the final linked binary.
  export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-none}"
fi
cargo "${CARGO_ARGS[@]}"

if [[ ! -f "$LIB_PATH" ]]; then
  echo "error: expected staticlib not found at $LIB_PATH" >&2
  exit 1
fi

# Verify zero forbidden prod symbols in the exported C-ABI staticlib.
# Capture nm output first: `nm | grep -q` under pipefail causes SIGPIPE (141) on early match.
NM_TMP="$(mktemp)"
trap 'rm -f "$NM_TMP"' EXIT
# Exclude rustc random base36 CGU archive headers (*.rcgu.o:) which can randomly contain
# short substrings like "whir" while still inspecting 100% of exported symbol lines.
nm -gU --no-llvm-bc "$LIB_PATH" | grep -v '\.rcgu\.o:$' > "$NM_TMP"
FORBIDDEN_RE='ShieldedWallet|RAILGUN|Railgun|ShieldedHardware|ShieldedMacUSB|PrivacyPools|PrivacyPoolV2|0xbow|LeanSphincs|LeanSPHINCS|lean_vm|FramesAccount|FramesEncoder|Eip8141|Eip8250|Eip8288|Daisugi|PqFrames|PqSigner|LeanPcs|Whir|PcsClaim|PrivacyRail'
if [[ "$DEV_PRIVATE_FUNDS" != "1" ]]; then
  # Public Aztec Sandbox/Testnet zkTLS verifier (`aztec_zktls_verifier` / `dispatch_aztec`) ships in PROD
  # (matching scripts/verify_prod_exclusion.py); optional runtime packs, provers, and mainnet unlocks stay forbidden.
  FORBIDDEN_RE="${FORBIDDEN_RE}|cloak_aztec_helper|cloak-aztec-helper|barretenberg|aztec_pxe|aztec-pxe|aztec_labs|aztec_foundation|anon_funds_aztec|dev_private_funds|cloak_aztec_mainnet_audited|aztec_mainnet_audited|cloak_seal_helper|cloak_seal_mainnet_audited|cloak_zama_mainnet_audited|zama_mainnet_audited"
fi
if grep -Eiq "$FORBIDDEN_RE" "$NM_TMP"; then
  echo "error: forbidden dev-only symbol leaked into $LIB_PATH" >&2
  grep -Ei "$FORBIDDEN_RE" "$NM_TMP" | head -n 10 >&2
  exit 1
fi

echo "cloak-ffi ready: $LIB_PATH ($(du -h "$LIB_PATH" | awk '{print $1}'))"
