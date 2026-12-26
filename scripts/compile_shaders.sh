#!/bin/sh
# Compiles Cloak's single-source WGSL shaders (`shaders/*.wgsl`) into
# `desktop/packaging/assets/CloakShaders.metallib` via Rust `naga` + `xcrun metal`.
set -eu
cd "$(dirname "$0")/.."

OUT_DIR="${TMPDIR:-/tmp}/cloak-shaders-build"
METAL_DIR="$OUT_DIR/metal"
AIR_DIR="$OUT_DIR/air"
DEST="desktop/packaging/assets/CloakShaders.metallib"

rm -rf "$OUT_DIR"
mkdir -p "$METAL_DIR" "$AIR_DIR" "$(dirname "$DEST")"

# Build the small Rust naga WGSL -> MSL translator (zero Node.js dependency).
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-none}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-26.0}"
NAGA_BIN="scripts/naga-shader-gen/target/release/naga-shader-gen"
if [ ! -x "$NAGA_BIN" ] || [ "scripts/naga-shader-gen/src/main.rs" -nt "$NAGA_BIN" ] || [ "scripts/naga-shader-gen/Cargo.toml" -nt "$NAGA_BIN" ]; then
    cargo build --manifest-path scripts/naga-shader-gen/Cargo.toml --release -j "${CLOAK_BUILD_JOBS:-2}"
fi

AIR_FILES=""
for wgsl in shaders/*.wgsl; do
    name=$(basename "$wgsl" .wgsl)
    metal_file="$METAL_DIR/$name.metal"
    air_file="$AIR_DIR/$name.air"
    "$NAGA_BIN" "$wgsl" "$metal_file"
    xcrun metal -O2 -std=macos-metal2.4 -mmacosx-version-min=26.0 -c "$metal_file" -o "$air_file"
    AIR_FILES="$AIR_FILES $air_file"
done

# shellcheck disable=SC2086
xcrun metallib $AIR_FILES -o "$DEST"
rm -rf "$OUT_DIR" scripts/naga-shader-gen/target
echo "COMPILED_METALLIB_OK: $DEST"
