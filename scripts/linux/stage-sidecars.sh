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
CLOUD_BIN_DIR="${TARGET_DIR}/cloud-binaries"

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

mkdir -p "${BIN_DIR}" "${TARGET_DIR}" "${CLOUD_BIN_DIR}"

stage_external_bin() {
  local src="$1"
  local name="$2"
  if [[ ! -f "${src}" ]]; then
    echo "External binary not found: ${src}" >&2
    exit 1
  fi
  local dst="${BIN_DIR}/${name}-${TARGET_TRIPLE}"
  install -m 0755 "${src}" "${dst}"
  echo "[staged] ${dst}"
}

stage_pinned_bin() {
  local src="$1"
  local name="$2"
  if [[ ! -f "${src}" ]]; then
    echo "Pinned sidecar binary not found: ${src}" >&2
    exit 1
  fi
  local dst="${CLOUD_BIN_DIR}/${name}"
  install -m 0755 "${src}" "${dst}"
  echo "[staged] ${dst}"
}

echo "Staging Regents Cloak Linux binaries into ${CLOUD_BIN_DIR} & ${BIN_DIR} (${TARGET_TRIPLE})..."

# 1. Build and stage cloak CLI onto PATH via Tauri externalBin (`/usr/bin/cloak`).
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building cloak CLI (release)..."
  cargo build --release --manifest-path "${REPO_ROOT}/core/Cargo.toml" -p cloak-cli
fi
stage_external_bin "${REPO_ROOT}/core/target/release/cloak" "cloak"

# 2. Build and stage cloak-near (guest/near) into pinned target/cloud-binaries/
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building cloak-near (release)..."
  cargo build --release --manifest-path "${REPO_ROOT}/guest/near/Cargo.toml"
fi
stage_pinned_bin "${REPO_ROOT}/guest/near/target/release/cloak-near" "cloak-near"

# 3. Build and stage cloak-sender (guest/sender) into pinned target/cloud-binaries/
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "Building cloak-sender (release)..."
  cargo build --release --manifest-path "${REPO_ROOT}/guest/sender/Cargo.toml"
fi
stage_pinned_bin "${REPO_ROOT}/guest/sender/target/release/cloak-sender" "cloak-sender"

# 4. Build and stage cloak-handoff (iOS Companion sidecar) into pinned target/cloud-binaries/
if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  if command -v go >/dev/null 2>&1; then
    echo "Building cloak-handoff (Go static binary for ${DEFAULT_GUEST_ARCH})..."
    (
      cd "${REPO_ROOT}/handoff"
      CGO_ENABLED=0 GOOS=linux GOARCH="${DEFAULT_GUEST_ARCH}" \
        go build -trimpath -o "${CLOUD_BIN_DIR}/cloak-handoff" .
    )
    chmod 0755 "${CLOUD_BIN_DIR}/cloak-handoff"
    echo "[staged] ${CLOUD_BIN_DIR}/cloak-handoff"
  else
    echo "[warn] go toolchain not found; skipping cloak-handoff sidecar staging." >&2
  fi
elif [[ -f "${REPO_ROOT}/handoff/cloak-handoff" ]]; then
  stage_pinned_bin "${REPO_ROOT}/handoff/cloak-handoff" "cloak-handoff"
fi

# 5. Stage standalone pinned Tor Expert Bundle (`tor` + bundled `.so*`) into target/cloud-binaries/
if [[ -n "${TOR_PATH}" ]]; then
  stage_pinned_bin "${TOR_PATH}" "tor"
  TOR_DIR="$(dirname -- "${TOR_PATH}")"
  shopt -s nullglob
  for lib in "${TOR_DIR}"/*.so "${TOR_DIR}"/*.so.*; do
    cp -a "${lib}" "${CLOUD_BIN_DIR}/"
  done
  shopt -u nullglob
else
  python3 "${SCRIPT_DIR}/stage-tor.py" "${CLOUD_BIN_DIR}" --arch "${DEFAULT_LLAMA_ARCH}"
fi

# 5. Optional Firecracker static VMM binary (Phase 2 KVM microVM)
if [[ -z "${FIRECRACKER_PATH}" ]]; then
  if command -v firecracker >/dev/null 2>&1; then
    FIRECRACKER_PATH="$(command -v firecracker)"
  fi
fi
if [[ -n "${FIRECRACKER_PATH}" && -f "${FIRECRACKER_PATH}" ]]; then
  stage_pinned_bin "${FIRECRACKER_PATH}" "firecracker"
else
  echo "[info] firecracker binary not present; pass --firecracker-path when staging Phase 2 KVM bundles." >&2
fi

# 6. Optional guest kernel + initrd staging
GUEST_SRC="${REPO_ROOT}/guest/build/${DEFAULT_GUEST_ARCH}"
if [[ -f "${GUEST_SRC}/Image" && -f "${GUEST_SRC}/initrd.gz" ]]; then
  mkdir -p "${TARGET_DIR}/installer-guest"
  install -m 0644 "${GUEST_SRC}/Image" "${TARGET_DIR}/installer-guest/Image"
  install -m 0644 "${GUEST_SRC}/initrd.gz" "${TARGET_DIR}/installer-guest/initrd.gz"
  echo "[staged] ${TARGET_DIR}/installer-guest/{Image,initrd.gz}"
fi

# 7. Optional llama-runtime staging via pinned SHA-256 downloader
if [[ "${STAGE_LLAMA}" -eq 1 ]]; then
  python3 "${SCRIPT_DIR}/stage-llama.py" \
    "${TARGET_DIR}/llama-runtime" \
    --arch "${DEFAULT_LLAMA_ARCH}" \
    --backend "${LLAMA_BACKEND}"
fi

echo ""
echo "Linux sidecar staging complete. Build release bundles with:"
echo "  pnpm --dir windows tauri build --config src-tauri/tauri.linux.conf.json --config src-tauri/tauri.linux.release.conf.json"
