#!/bin/sh
# Downloads and SHA-256-verifies the pinned nanoattention v0.3.89 MIT Metal engine
# (`nano`), builds the pure-Swift `cloak-worker-nano` bridge in Release mode,
# signs both into Cloak's offline App Sandbox with the Developer ID named in
# app/release.json, and installs them alongside `inkling-safe.json`.
set -eu
cd "$(dirname "$0")"

NANO_VERSION="v0.3.89"
NANO_URL="https://github.com/justrach/nanoattention/releases/download/${NANO_VERSION}/nano-aarch64-macos.tar.gz"
NANO_TARBALL_SHA256="c769cf70b318042361978747580a7d6c3fabcdcaea55ce939e973559cfbd01b4"
NANO_BIN_SHA256="9e3b10780ce6f12131dcd4c773988a2c170073b8576e4416cf1b34448576bf01"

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
echo "$target/cloak-worker-nano"
