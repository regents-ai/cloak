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
# Confined peer-to-peer transfer helper; Tauri installs it beside the app as `/usr/bin/cloak-share-worker`.
build_and_stage_rust "core/Cargo.toml"         "core/target/release/cloak-share-worker"   "${BIN_DIR}/cloak-share-worker-${TARGET_TRIPLE}" -p cloak-model-share --bin cloak-share-worker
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

# Website import (`cloak-web`) & Library helper (`cloak-workspace-agent`) (LNX-6)
if [[ "${SKIP_BUILD}" -eq 0 ]] && command -v uv >/dev/null 2>&1; then
  uv run --python 3.13 "${REPO_ROOT}/web-tools/build.py" "${TARGET_DIR}/web-tools"
elif [[ ! -f "${TARGET_DIR}/web-tools/cloak-web" ]]; then echo "[warn] uv not found; skipping web-tools." >&2; fi
if [[ "${SKIP_BUILD}" -eq 0 ]] && command -v deno >/dev/null 2>&1; then
  mkdir -p "${TARGET_DIR}/workspace-agent"
  python3 - "${REPO_ROOT}/windows/workspace-agent" "${TARGET_DIR}/workspace-agent" "${TARGET_TRIPLE}" <<'PY'
import pathlib, shutil, subprocess, sys, tarfile, tempfile
src, out, triple = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]).resolve(), sys.argv[3]
sys.path.insert(0, str(src)); import build as wb
with tempfile.TemporaryDirectory() as tmp:
    root, vendor = pathlib.Path(tmp), pathlib.Path(tmp) / "upstream"
    for n, d in wb.SOURCES.items(): wb.download(f"https://raw.githubusercontent.com/nanocodexyz/nanocode-ts/{wb.SOURCE}/{n}", vendor / n.removeprefix("src/") if n.startswith("src/") else out / n, d)
    for url, d, arc, files in [(f"https://github.com/nanocodexyz/nanocode-ts/releases/download/wasm-{wb.WASM_BUILD}/nanocode-wasm-{wb.WASM_BUILD}.tgz", "c3e78ec63583c1de83778f7308321df2976e209ab43696538b7f7dfd06d7b4c7", root / "n.tgz", [("nanocode_wasm.wasm", vendor / "nanocode.wasm")]), ("https://registry.npmjs.org/sql.js/-/sql.js-1.17.0.tgz", "0764479cba502816fe07510a9499a941899fe3bd71c51ccf56bb8a7afdc293bc", root / "s.tgz", [("package/dist/sql-wasm-browser.js", vendor / "sql.cjs"), ("package/dist/sql-wasm-browser.wasm", vendor / "sql.wasm"), ("package/LICENSE", out / "LICENSE-sql.js")])]:
        wb.download(url, arc, d)
        with tarfile.open(arc) as pkg:
            for m, dst in files: wb.extract(pkg, m, dst)
    shutil.copyfile(src / "main.ts", root / "main.ts")
    subprocess.run(["deno", "compile", "--target", triple, "--no-config", "--no-npm", "--no-check", "--no-code-cache", "--unstable-raw-imports", "--no-prompt", "--deny-read", "--deny-write", "--deny-net", "--deny-run", "--deny-env", "--deny-sys", "--deny-ffi", "--output", str(out / "cloak-workspace-agent"), str(root / "main.ts")], cwd=root, check=True)
PY
elif [[ ! -f "${TARGET_DIR}/workspace-agent/cloak-workspace-agent" ]]; then echo "[warn] deno not found; skipping workspace-agent." >&2; fi

echo "Linux sidecar staging complete."
