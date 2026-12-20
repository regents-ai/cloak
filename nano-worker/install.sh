#!/bin/sh
# Downloads and SHA-256-verifies the pinned nanoattention v0.3.4 MIT Metal engine
# (`nano`), builds the pure-Swift `cloak-worker-nano` bridge in Release mode,
# signs both into Cloak's offline App Sandbox with the Developer ID named in
# app/release.json, and installs them alongside `inkling-safe.json`.
set -eu
cd "$(dirname "$0")"

NANO_VERSION="v0.3.4"
NANO_URL="https://github.com/justrach/nanoattention/releases/download/${NANO_VERSION}/nano-aarch64-macos.tar.gz"
NANO_TARBALL_SHA256="862d38bbbed9844865847c9c72a9eaa272ba608bd17d89e13c23f899573b3e87"
NANO_BIN_SHA256="8367fff7c5be0f1293aa563a8d1c36eda6b6d97974c453235ea71e34ccb0e4af"

mkdir -p .build/nano-dist
tarball=".build/nano-dist/nano-aarch64-macos-${NANO_VERSION}.tar.gz"
raw_nano=".build/nano-dist/nano-raw"

if [ ! -f "$raw_nano" ] || [ "$(shasum -a 256 "$raw_nano" | awk '{print $1}')" != "$NANO_BIN_SHA256" ]; then
	if [ ! -f "$tarball" ] || [ "$(shasum -a 256 "$tarball" | awk '{print $1}')" != "$NANO_TARBALL_SHA256" ]; then
		echo "Downloading nanoattention ${NANO_VERSION}..."
		curl -fsSL -o "$tarball" "$NANO_URL"
	fi
	printf '%s  %s\n' "$NANO_TARBALL_SHA256" "$tarball" | shasum -a 256 -c -
	tmp=$(mktemp -d)
	tar -xzf "$tarball" -C "$tmp"
	cp "$tmp/nano" "$raw_nano"
	rm -rf "$tmp"
	printf '%s  %s\n' "$NANO_BIN_SHA256" "$raw_nano" | shasum -a 256 -c -
fi

nice -n 10 swift build -c release -j 2
built=.build/release
cp "$raw_nano" "$built/nano"
chmod 0755 "$built/nano"
cp presets/inkling-safe.json "$built/inkling-safe.json"
cp presets/qwen4-35b-dflash2.json "$built/qwen4-35b-dflash2.json"
cp presets/muse-glimmer-1.5-dflash2.json "$built/muse-glimmer-1.5-dflash2.json"

identity=$(plutil -extract identity raw ../app/release.json)
codesign -s "$identity" -o runtime --timestamp \
	--entitlements cloak-nano-engine.entitlements -f "$built/nano"
codesign -s "$identity" -o runtime --timestamp \
	--entitlements cloak-nano.entitlements -f "$built/cloak-worker-nano"

target="$HOME/Library/Application Support/Regents Cloak/worker"
mkdir -p "$target"
ditto "$built/cloak-worker-nano" "$target/cloak-worker-nano"
ditto "$built/nano" "$target/nano"
cp "$built/inkling-safe.json" "$target/inkling-safe.json"
cp "$built/qwen4-35b-dflash2.json" "$target/qwen4-35b-dflash2.json"
cp "$built/muse-glimmer-1.5-dflash2.json" "$target/muse-glimmer-1.5-dflash2.json"
echo "$target/cloak-worker-nano"
