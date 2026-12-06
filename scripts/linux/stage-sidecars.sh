#!/usr/bin/env bash
# Stage Linux release sidecar binaries and runtime resources for Tauri v2 bundling
# (`windows/src-tauri/tauri.linux.release.conf.json`).
#
# Usage:
#   ./scripts/linux/stage-sidecars.sh [--target x86_64-unknown-linux-gnu] [--skip-build]
#                                     [--tor-path /path/to/tor] [--firecracker-path /path/to/firecracker]
#                                     [--stage-llama] [--llama-backend vulkan|cpu|cuda-12.8]
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"
BIN_DIR="${REPO_ROOT}/windows/src-tauri/binaries"
TARGET_DIR="${REPO_ROOT}/windows/src-tauri/target"

HOST_ARCH="$(uname -m)"
case "${HOST_ARCH}" in
  x86_64|amd64)
    DEFAULT_TRIPLE="x86_64-unknown-linux-gnu"
    DEFAULT_LLAMA_ARCH="x64"
    DEFAULT_GUEST_ARCH="amd64"
    ;;
  aarch64|arm64)
    DEFAULT_TRIPLE="aarch64-unknown-linux-gnu"
    DEFAULT_LLAMA_ARCH="arm64"
    DEFAULT_GUEST_ARCH="arm64"
    ;;
  *)
    echo "Unsupported Linux architecture: ${HOST_ARCH}" >&2
    exit 1
    ;;
esac

TARGET_TRIPLE="${DEFAULT_TRIPLE}"
SKIP_BUILD=0
TOR_PATH=""
FIRECRACKER_PATH=""
STAGE_LLAMA=0
LLAMA_BACKEND="vulkan"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET_TRIPLE="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --tor-path)
      TOR_PATH="$2"
      shift 2
      ;;
    --firecracker-path)
      FIRECRACKER_PATH="$2"
      shift 2
      ;;
    --stage-llama)
      STAGE_LLAMA=1
      shift
      ;;
    --llama-backend)
      LLAMA_BACKEND="$2"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

mkdir -p "${BIN_DIR}" "${TARGET_DIR}"

stage_bin() {
  local src="$1"
  local name="$2"
  if [[ ! -f "${src}" ]]; then
    echo "Sidecar binary not found: ${src}" >&2
    exit 1
  fi
  local dst="${BIN_DIR}/${name}-${TARGET_TRIPLE}"
  install -m 0755 "${src}" "${dst}"
  echo "[staged] ${dst}"
}

echo "Staging Regents Cloak Linux sidecars into ${BIN_DIR} (${TARGET_TRIPLE})..."

# 1. Build and stage cloak-near (guest/near)
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building cloak-near (release)..."
  cargo build --release --manifest-path "${REPO_ROOT}/guest/near/Cargo.toml"
fi
stage_bin "${REPO_ROOT}/guest/near/target/release/cloak-near" "cloak-near"

# 2. Build and stage cloak-sender (guest/sender)
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building cloak-sender (release)..."
  cargo build --release --manifest-path "${REPO_ROOT}/guest/sender/Cargo.toml"
fi
stage_bin "${REPO_ROOT}/guest/sender/target/release/cloak-sender" "cloak-sender"

# 3. Optional Tor binary
if [[ -z "${TOR_PATH}" ]]; then
  if command -v tor >/dev/null 2>&1; then
    TOR_PATH="$(command -v tor)"
  elif [[ -f "/usr/bin/tor" ]]; then
    TOR_PATH="/usr/bin/tor"
  fi
fi
if [[ -n "${TOR_PATH}" && -f "${TOR_PATH}" ]]; then
  stage_bin "${TOR_PATH}" "tor"
else
  echo "[warn] tor binary not found; pass --tor-path /path/to/tor to bundle Tor." >&2
fi

# 4. Optional Firecracker static VMM binary (Phase 2 KVM microVM)
if [[ -z "${FIRECRACKER_PATH}" ]]; then
  if command -v firecracker >/dev/null 2>&1; then
    FIRECRACKER_PATH="$(command -v firecracker)"
  fi
fi
if [[ -n "${FIRECRACKER_PATH}" && -f "${FIRECRACKER_PATH}" ]]; then
  stage_bin "${FIRECRACKER_PATH}" "firecracker"
else
  echo "[warn] firecracker binary not found; pass --firecracker-path /path/to/firecracker when staging Phase 2 KVM bundles." >&2
fi

# 5. Optional guest kernel + initrd staging
GUEST_SRC="${REPO_ROOT}/guest/build/${DEFAULT_GUEST_ARCH}"
if [[ -f "${GUEST_SRC}/Image" && -f "${GUEST_SRC}/initrd.gz" ]]; then
  mkdir -p "${TARGET_DIR}/installer-guest"
  install -m 0644 "${GUEST_SRC}/Image" "${TARGET_DIR}/installer-guest/Image"
  install -m 0644 "${GUEST_SRC}/initrd.gz" "${TARGET_DIR}/installer-guest/initrd.gz"
  echo "[staged] ${TARGET_DIR}/installer-guest/{Image,initrd.gz}"
fi

# 6. Optional llama-runtime staging via pinned SHA-256 downloader
if [[ "${STAGE_LLAMA}" -eq 1 ]]; then
  python3 "${SCRIPT_DIR}/stage-llama.py" \
    "${TARGET_DIR}/llama-runtime" \
    --arch "${DEFAULT_LLAMA_ARCH}" \
    --backend "${LLAMA_BACKEND}"
fi

echo ""
echo "Linux sidecar staging complete. Build release bundles with:"
echo "  pnpm --dir windows tauri build --config src-tauri/tauri.linux.conf.json --config src-tauri/tauri.linux.release.conf.json"
