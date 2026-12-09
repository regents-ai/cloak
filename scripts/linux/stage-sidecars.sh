#!/usr/bin/env bash
# Stage Linux release sidecar binaries and runtime resources for Tauri v2 bundling
# (`windows/src-tauri/tauri.linux.release.conf.json`).
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"
BIN_DIR="${REPO_ROOT}/windows/src-tauri/binaries"
TARGET_DIR="${REPO_ROOT}/windows/src-tauri/target"
CLOUD_BIN_DIR="${TARGET_DIR}/cloud-binaries"

case "$(uname -m)" in
  x86_64|amd64)   DEFAULT_TRIPLE="x86_64-unknown-linux-gnu";  ARCH="x64";   GO_ARCH="amd64" ;;
  aarch64|arm64)  DEFAULT_TRIPLE="aarch64-unknown-linux-gnu"; ARCH="arm64"; GO_ARCH="arm64" ;;
  *) echo "Unsupported Linux architecture: $(uname -m)" >&2; exit 1 ;;
esac

TARGET_TRIPLE="${DEFAULT_TRIPLE}"
SKIP_BUILD=0; TOR_PATH=""; FIRECRACKER_PATH=""; ZCASH_WALLET_PATH="${CLOAK_ZCASH_WALLET_BIN:-}"; STAGE_LLAMA=0; LLAMA_BACKEND="vulkan"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)           TARGET_TRIPLE="$2"; shift 2 ;;
    --skip-build)       SKIP_BUILD=1; shift ;;
    --tor-path)         TOR_PATH="$2"; shift 2 ;;
    --firecracker-path) FIRECRACKER_PATH="$2"; shift 2 ;;
    --zcash-wallet-path) ZCASH_WALLET_PATH="$2"; shift 2 ;;
    --stage-llama)      STAGE_LLAMA=1; shift ;;
    --llama-backend)    LLAMA_BACKEND="$2"; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

mkdir -p "${BIN_DIR}" "${TARGET_DIR}" "${CLOUD_BIN_DIR}"

stage_bin() {
  local src="$1" dst="$2"
  [[ -f "${src}" ]] || { echo "Binary not found: ${src}" >&2; exit 1; }
  install -m 0755 "${src}" "${dst}"
  echo "[staged] ${dst}"
}

build_and_stage_rust() {
  local manifest="$1" src="$2" dst="$3"; shift 3
  if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    (cd "$(dirname -- "${REPO_ROOT}/${manifest}")" && cargo build --release "$@")
  fi
  stage_bin "${REPO_ROOT}/${src}" "${dst}"
}

echo "Staging Regents Cloak Linux binaries (${TARGET_TRIPLE})..."
build_and_stage_rust "core/Cargo.toml"         "core/target/release/cloak"                "${BIN_DIR}/cloak-${TARGET_TRIPLE}" -p cloak-cli
build_and_stage_rust "guest/near/Cargo.toml"   "guest/near/target/release/cloak-near"     "${CLOUD_BIN_DIR}/cloak-near"
build_and_stage_rust "guest/sender/Cargo.toml" "guest/sender/target/release/cloak-sender" "${CLOUD_BIN_DIR}/cloak-sender"
build_and_stage_rust "wallet/Cargo.toml"       "wallet/target/release/cloak-wallet"       "${CLOUD_BIN_DIR}/cloak-wallet" --locked -p cloak-wallet --bin cloak-wallet

# Optional isolated Zcash wallet worker (`cloak-zcash-wallet`, pinned by build.rs + pins::ZCASH_WALLET when staged)
if [[ -n "${ZCASH_WALLET_PATH}" && -f "${ZCASH_WALLET_PATH}" ]]; then
  stage_bin "${ZCASH_WALLET_PATH}" "${CLOUD_BIN_DIR}/cloak-zcash-wallet"
elif [[ -f "${REPO_ROOT}/wallet-zcash/target/release/cloak-zcash-wallet" ]]; then
  stage_bin "${REPO_ROOT}/wallet-zcash/target/release/cloak-zcash-wallet" "${CLOUD_BIN_DIR}/cloak-zcash-wallet"
else
  echo "[info] cloak-zcash-wallet not staged (pass --zcash-wallet-path or CLOAK_ZCASH_WALLET_BIN to include)."
fi

# iOS Companion handoff sidecar (static Go binary)
if [[ "${SKIP_BUILD}" -eq 0 ]] && command -v go >/dev/null 2>&1; then
  (cd "${REPO_ROOT}/handoff" && CGO_ENABLED=0 GOOS=linux GOARCH="${GO_ARCH}" go build -trimpath -o "${CLOUD_BIN_DIR}/cloak-handoff" .)
  chmod 0755 "${CLOUD_BIN_DIR}/cloak-handoff" && echo "[staged] ${CLOUD_BIN_DIR}/cloak-handoff"
elif [[ -f "${REPO_ROOT}/handoff/cloak-handoff" ]]; then
  stage_bin "${REPO_ROOT}/handoff/cloak-handoff" "${CLOUD_BIN_DIR}/cloak-handoff"
else
  echo "[warn] go toolchain not found; skipping cloak-handoff sidecar staging." >&2
fi

# Standalone SHA-256-pinned Tor Expert Bundle (`tor` + bundled `.so*`)
if [[ -n "${TOR_PATH}" ]]; then
  stage_bin "${TOR_PATH}" "${CLOUD_BIN_DIR}/tor"
  shopt -s nullglob
  for lib in "$(dirname -- "${TOR_PATH}")"/*.so "$(dirname -- "${TOR_PATH}")"/*.so.*; do cp -a "${lib}" "${CLOUD_BIN_DIR}/"; done
  shopt -u nullglob
else
  python3 "${SCRIPT_DIR}/stage-tor.py" "${CLOUD_BIN_DIR}" --arch "${ARCH}"
fi

# Optional Firecracker VMM + guest kernel/initrd
FIRECRACKER_PATH="${FIRECRACKER_PATH:-$(command -v firecracker 2>/dev/null || true)}"
[[ -n "${FIRECRACKER_PATH}" && -f "${FIRECRACKER_PATH}" ]] && stage_bin "${FIRECRACKER_PATH}" "${CLOUD_BIN_DIR}/firecracker" || true
GUEST_SRC="${REPO_ROOT}/guest/build/${GO_ARCH}"
if [[ -f "${GUEST_SRC}/Image" && -f "${GUEST_SRC}/initrd.gz" ]]; then
  mkdir -p "${TARGET_DIR}/installer-guest"
  install -m 0644 "${GUEST_SRC}/Image" "${GUEST_SRC}/initrd.gz" "${TARGET_DIR}/installer-guest/"
  echo "[staged] ${TARGET_DIR}/installer-guest/{Image,initrd.gz}"
fi

# Optional pinned llama-runtime
if [[ "${STAGE_LLAMA}" -eq 1 ]]; then
  python3 "${SCRIPT_DIR}/stage-llama.py" "${TARGET_DIR}/llama-runtime" --arch "${ARCH}" --backend "${LLAMA_BACKEND}"
fi

echo "Linux sidecar staging complete."
