#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLIST="${SCRIPT_DIR}/Info.plist"
OUT="${1:-${SCRIPT_DIR}/cloak-dictate}"
ARCH="${CLOAK_DICTATE_ARCH:-$(uname -m)}"
MIN_MACOS="${CLOAK_DICTATE_MIN_MACOS:-13.0}"

mkdir -p "$(dirname "${OUT}")"

compile_arch() {
    local target_arch="$1"
    local dest="$2"
    bash "${SCRIPT_DIR}/../macos-native/build.sh" cloak-dictate "${target_arch}" "${MIN_MACOS}" "${dest}" \
        -C link-arg=-sectcreate -C link-arg=__TEXT -C link-arg=__info_plist -C "link-arg=${PLIST}"

}

if [[ "${ARCH}" == "universal" ]]; then
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "${TMP_DIR}"' EXIT
    compile_arch "arm64" "${TMP_DIR}/cloak-dictate-arm64"
    compile_arch "x86_64" "${TMP_DIR}/cloak-dictate-x86_64"
    lipo -create \
        "${TMP_DIR}/cloak-dictate-arm64" \
        "${TMP_DIR}/cloak-dictate-x86_64" \
        -output "${OUT}"
else
    compile_arch "${ARCH}" "${OUT}"
fi

chmod 0755 "${OUT}"
echo "Built ${OUT} (${ARCH}, macOS ${MIN_MACOS}+, on-device Apple Speech, embedded Info.plist)"
