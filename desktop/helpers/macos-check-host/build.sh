#!/usr/bin/env bash
# Builds the macOS Apple Virtualization.framework check host (`cloak-check-host`)
# and static arm64 Linux PID-1 guest init (`cloak-check-linux-arm64`).
#
# Usage:
#   ./desktop/helpers/macos-check-host/build.sh [output_dir]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="${1:-${SCRIPT_DIR}/build}"
MIN_MACOS="${CLOAK_CHECK_HOST_MIN_MACOS:-14.0}"

mkdir -p "${OUT_DIR}"

built_any=0

if [ "$(uname -s)" = "Darwin" ] && command -v cargo >/dev/null 2>&1; then
    HOST_OUT="${OUT_DIR}/cloak-check-host"
    ARCH="$(uname -m)"
    bash "${SCRIPT_DIR}/../macos-native/build.sh" cloak-check-host "${ARCH}" "${MIN_MACOS}" "${HOST_OUT}"
    if [ "${CLOAK_CHECK_HOST_ADHOC_SIGN:-0}" = "1" ]; then
        codesign --force --sign - \
            --entitlements "${SCRIPT_DIR}/CheckHost.entitlements" \
            "${HOST_OUT}"
    fi
    echo "Built ${HOST_OUT} (${ARCH}, macOS ${MIN_MACOS}+, Virtualization.framework)"
    built_any=1
else
    echo "Skipping cloak-check-host (requires macOS with cargo)." >&2
fi

if command -v go >/dev/null 2>&1; then
    GUEST_OUT="${OUT_DIR}/cloak-check-linux-arm64"
    (
        cd "${SCRIPT_DIR}/guest"
        CGO_ENABLED=0 GOOS=linux GOARCH=arm64 \
            go build -trimpath -buildvcs=false -ldflags="-s -w -buildid=" -o "${GUEST_OUT}" .
    )
    chmod 0644 "${GUEST_OUT}"
    echo "Built ${GUEST_OUT} (linux/arm64 static guest init)"
    built_any=1
else
    echo "Skipping cloak-check-linux-arm64 (go toolchain not installed)." >&2
fi

if [ "${built_any}" -eq 0 ]; then
    echo "No check-host artifacts were built (neither cargo nor go available)." >&2
fi
