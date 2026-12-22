#!/bin/sh
# Builds the app, app/build/Cloak.app: the menu-bar app and `cloak`
# (SwiftPM, release, two jobs, low priority, and one build at a time on
# this Mac through /tmp/cloak-build.lock), Sparkle.framework, the app's
# AppleScript dictionary (app/RegentsCloak.sdef), its icon (app/AppIcon.icns,
# drawn by app/art.sh), the guest from
# guest/build, tor and libevent from host/.build/tor, NEAR mode's helper
# cloak-near (built here from guest/near with cargo, two jobs, low priority,
# through the same lock; rustup takes the Rust version from
# guest/near/rust-toolchain.toml), the worker as llama-worker/install.sh
# built and signed it, and the manifest that pins them all. The update feed
# and its public key go from app/release.json into Info.plist.
#
# Signed inside out, the app with the virtualization entitlement, every
# part with the Developer ID that app/release.json names (in the login
# keychain), under the hardened runtime and with a secure timestamp, as
# notarization requires: every build on this Mac is signed as a release is
# (decision 8a, 20 November 2026). Needs rustup, and guest/build.sh,
# host/build.sh and llama-worker/install.sh to have run first.
#
#     app/build.sh                  builds slim Cloak.app (~35 MB DMG) + SHA-256-pinned on-demand runtime packs
#     app/build.sh full             builds self-contained full Cloak.app (bundles guest VM + vMLX)
#     app/build.sh no-darkbloom     builds without Darkbloom's window
#     app/build.sh dev [A-Z]        builds isolated Cloak Dev[ A-Z].app (sh.regents.cloak.dev[.<letter>], full by default)
#     app/build.sh dev [A-Z] slim   builds isolated slim Cloak Dev[ A-Z].app + local runtime packs
set -eu
cd "$(dirname "$0")/.."

dev=""
dev_label="${CLOAK_DEV_LABEL:-}"
pack_mode=""
darkbloom="-Xswiftc -DDARKBLOOM"
for arg in "$@"; do
	case "$arg" in
	""|darkbloom) darkbloom="-Xswiftc -DDARKBLOOM" ;;
	no-darkbloom) darkbloom="" ;;
	dev) dev="1" ;;
	slim) pack_mode="slim" ;;
	full) pack_mode="full" ;;
	[A-Za-z]) dev_label="$(printf '%s' "$arg" | tr '[:lower:]' '[:upper:]')" ;;
	*)
		echo "usage: app/build.sh [dev [A-Z]] [slim|full] [no-darkbloom]" >&2
		exit 2
		;;
	esac
done
if [ -n "$dev_label" ]; then
	dev_label=$(printf '%s' "$dev_label" | tr '[:lower:]' '[:upper:]')
	case "$dev_label" in
	[A-Z]) ;;
	*) echo "error: dev label must be a single letter A-Z (got '$dev_label')" >&2; exit 2 ;;
	esac
fi

# Production builds default to slim (on-demand SHA-256-pinned runtime packs);
# local dev builds default to full unless `slim` is explicitly requested.
if [ -z "$pack_mode" ]; then
	if [ -n "$dev" ]; then
		pack_mode="full"
	else
		pack_mode="slim"
	fi
fi

identity=$(plutil -extract identity raw app/release.json)
sign() {
	codesign -s "$identity" -f -o runtime --timestamp "$@"
}

worker=llama-worker/.xcode/Build/Products/Release/cloak-rewriter-llama
vmlx_worker=vmlx-worker/.build/release/cloak-worker-vmlx
sign_vmlx() {
	if [ -n "$dev" ]; then
		sign --identifier sh.regents.cloak.dev.worker-vmlx --entitlements vmlx-worker/cloak-vmlx-dev.entitlements "$1"
	else
		sign --entitlements vmlx-worker/cloak-vmlx.entitlements "$1"
	fi
}
vmlx_bundle=vmlx-worker/.build/release/mlx-swift_Cmlx.bundle
nano_worker=nano-worker/.build/release/cloak-worker-nano
nano_engine=nano-worker/.build/release/nano
nano_preset=nano-worker/.build/release/inkling-safe.json
ls guest/build/Image guest/build/initrd.gz host/.build/tor/tor host/.build/tor/libevent-2.1.7.dylib "$worker" > /dev/null
if [ -z "$dev" ] && [ "$pack_mode" = "slim" ] && [ "${CLOAK_ALLOW_PARTIAL_PACKS:-0}" != "1" ]; then
	ppv2_node="${CLOAK_NODE_BIN:-$(command -v node || true)}"
	[ -f "$vmlx_worker" ] && [ -f "$vmlx_bundle/Contents/Resources/default.metallib" ] || { echo "ERROR: slim release requires vMLX worker & default.metallib." >&2; exit 1; }
	[ -n "$ppv2_node" ] && [ -f "$ppv2_node" ] && file -L "$ppv2_node" | grep -q 'arm64' && ! otool -L "$ppv2_node" | grep -qE '/opt/homebrew|/usr/local' || { echo "ERROR: slim release requires standalone arm64 node (CLOAK_NODE_BIN; got '${ppv2_node:-none}')." >&2; exit 1; }
	[ -f "wallet/privacy-pools-worker/src/worker.mjs" ] && [ -d "wallet/privacy-pools-worker/node_modules" ] || { echo "ERROR: slim release requires wallet/privacy-pools-worker/node_modules." >&2; exit 1; }
	[ -f "workers/orbio-incognito/src/worker.mjs" ] && [ -d "workers/orbio-incognito/node_modules" ] || { echo "ERROR: slim release requires workers/orbio-incognito/node_modules." >&2; exit 1; }
fi

# Default build parallelism to half the host's logical cores (clamped 2..8),
# overrideable with CLOAK_BUILD_JOBS=N (e.g. 2 for low-priority background runs).
build_jobs="${CLOAK_BUILD_JOBS:-}"
if [ -z "$build_jobs" ]; then
	ncpu=$(sysctl -n hw.ncpu 2>/dev/null || echo 4)
	build_jobs=$((ncpu / 2))
	[ "$build_jobs" -lt 2 ] && build_jobs=2
	[ "$build_jobs" -gt 8 ] && build_jobs=8
fi
case "$build_jobs" in
''|*[!0-9]*) echo "error: CLOAK_BUILD_JOBS must be a positive integer (got '$build_jobs')" >&2; exit 2 ;;
esac
[ "$build_jobs" -ge 1 ] || { echo "error: CLOAK_BUILD_JOBS must be >= 1" >&2; exit 2; }
if [ -z "${RUSTC_WRAPPER+x}" ] && command -v sccache >/dev/null 2>&1; then
	export RUSTC_WRAPPER=sccache
fi

# The cd matters: rustup reads rust-toolchain.toml from the working folder.
(cd guest/near && lockf /tmp/cloak-build.lock nice -n 10 cargo build --locked --release -j "$build_jobs" --bin cloak-near)
(cd guest/sender && lockf /tmp/cloak-build.lock nice -n 10 cargo build --locked --release -j "$build_jobs" --bin cloak-sender)
wallet_flags=""
ffi_extra_flags=""
if [ -n "$dev" ]; then
	# From inside wallet/, so its pinned Rust version is the one used.
	(cd wallet && lockf /tmp/cloak-build.lock nice -n 10 cargo build --locked --release -j "$build_jobs" \
		--bin cloak-wallet --bin cloak-wallet-testchain)
	wallet_flags="-Xswiftc -DCLOAK_SHIELDED_WALLET_DEV -Xswiftc -DCLOAK_DEV_PRIVATE_FUNDS"
	ffi_extra_flags="--dev-private-funds"
else
	(cd wallet && lockf /tmp/cloak-build.lock nice -n 10 cargo build --locked --release -j "$build_jobs" \
		--bin cloak-wallet)
fi
# Build the shared Rust core staticlib and confined model-share helper in one Cargo pass
# so cloak-core is never compiled twice with mismatched env fingerprints.
# shellcheck disable=SC2086
lockf /tmp/cloak-build.lock nice -n 10 env CLOAK_BUILD_JOBS="$build_jobs" ./scripts/build_cloak_ffi.sh release --with-share-worker $ffi_extra_flags
(cd agent-worker && lockf /tmp/cloak-build.lock nice -n 10 cargo build --locked --release -j "$build_jobs" --bin cloak-agent)
# Auto-evict stale Sparkle explicit PCM caches if Sparkle headers updated (e.g. after a Sparkle bump).
sparkle_hdr="app/.build/out/Products/Release/Sparkle.framework/Headers/SPUUpdaterDelegate.h"
if [ -f "$sparkle_hdr" ]; then
	for pcm in app/.build/out/Intermediates.noindex/SwiftExplicitPrecompiledModules/Sparkle-*.pcm; do
		[ -f "$pcm" ] && [ "$sparkle_hdr" -nt "$pcm" ] && rm -f "$pcm"
	done
fi
# Unquoted: two words or none.
# shellcheck disable=SC2086
lockf /tmp/cloak-build.lock nice -n 10 env CLOAK_FFI_PROFILE=release swift build --package-path app -c release -j "$build_jobs" -Xlinker -dead_strip $darkbloom $wallet_flags
bin=$(CLOAK_FFI_PROFILE=release swift build --package-path app -c release --show-bin-path)

if [ -n "$dev" ]; then
	if [ -n "$dev_label" ]; then
		dev_label_lower=$(printf '%s' "$dev_label" | tr '[:upper:]' '[:lower:]')
		dev_display="Cloak Dev $dev_label"
		dev_bundle_id="sh.regents.cloak.dev.$dev_label_lower"
	else
		dev_display="Cloak Dev"
		dev_bundle_id="sh.regents.cloak.dev"
	fi
	app="app/build/$dev_display.app"
else
	app="app/build/Cloak.app"
fi
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/PlugIns" "$app/Contents/Resources/guest" \
	"$app/Contents/Resources/tor" "$app/Contents/Resources/near" "$app/Contents/Resources/sender" "$app/Contents/Resources/worker" \
	"$app/Contents/Resources/Logos"
cp "$bin/RegentsCloak" "$bin/cloak" "$app/Contents/MacOS/"
strip -x "$app/Contents/MacOS/RegentsCloak" "$app/Contents/MacOS/cloak"
mkdir -p "$app/Contents/Helpers"
install -m 0755 wallet/target/release/cloak-wallet "$app/Contents/Helpers/"
cp wallet/THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/Shielded-Wallet-Notices.txt"
sign "$app/Contents/Helpers/cloak-wallet"
install -m 0755 core/target/release/cloak-share-worker "$app/Contents/Helpers/"
strip -x "$app/Contents/Helpers/cloak-share-worker"
sign "$app/Contents/Helpers/cloak-share-worker"
install -m 0755 agent-worker/target/release/cloak-agent "$app/Contents/Helpers/"
strip -x "$app/Contents/Helpers/cloak-agent"
sign "$app/Contents/Helpers/cloak-agent"
mkdir -p "$app/Contents/Resources/Nanocode-Licenses"
cp agent-worker/THIRD_PARTY_LICENSES/nanocode/LICENSE-APACHE agent-worker/THIRD_PARTY_LICENSES/nanocode/LICENSE-MIT "$app/Contents/Resources/Nanocode-Licenses/"
if [ -n "$dev" ]; then
	install -m 0755 wallet/target/release/cloak-wallet-testchain "$app/Contents/Helpers/"
	sign "$app/Contents/Helpers/cloak-wallet-testchain"
	if compgen -G "app/Sources/RegentsCloak/Dev/Logos/*.png" >/dev/null; then
		cp app/Sources/RegentsCloak/Dev/Logos/*.png "$app/Contents/Resources/Logos/"
	fi
fi
(cd handoff && CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o "../$app/Contents/MacOS/cloak-handoff" .)
sign "$app/Contents/MacOS/cloak-handoff"
ditto "$bin/Sparkle.framework" "$app/Contents/Frameworks/Sparkle.framework"
# SwiftPM's run path is the binary's own folder; the framework is in Frameworks.
install_name_tool -add_rpath @executable_path/../Frameworks "$app/Contents/MacOS/RegentsCloak"
cp app/AppIcon.icns "$app/Contents/Resources/"
cp app/Sources/RegentsCloak/Resources/Logos/*.png "$app/Contents/Resources/Logos/"
if [ -f app/Assets.car ]; then
	cp app/Assets.car "$app/Contents/Resources/"
fi
cp app/Credits.html "$app/Contents/Resources/"
cp app/ReadinessVoice.m4a "$app/Contents/Resources/"
cp app/Sources/RegentsCloak/Resources/CloakShaders.metallib "$app/Contents/Resources/"
cp THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
# The release's own notes, which Chat shows once after an update (`ReleaseNotes`).
cp app/release-notes.md "$app/Contents/Resources/"
# The dictionary names `show darkbloom` only where the app has the window.
if [ -n "$darkbloom" ]; then
	cp app/RegentsCloak.sdef "$app/Contents/Resources/"
else
	sed '/<command name="show darkbloom"/,/<\/command>/d' app/RegentsCloak.sdef > "$app/Contents/Resources/RegentsCloak.sdef"
fi
# A shared Applications install must also run for users other than its owner.
install -m 0755 host/.build/tor/tor host/.build/tor/libevent-2.1.7.dylib "$app/Contents/Resources/tor/"
cp guest/near/target/release/cloak-near "$app/Contents/Resources/near/"
cp guest/sender/target/release/cloak-sender "$app/Contents/Resources/sender/"
# Signed into its sandbox by llama-worker/install.sh. The app copies it to
# its Application Support folder at each Start and runs it from there: the
# sandbox cannot start a program kept under ~/Documents or ~/Downloads.
ditto "$worker" "$app/Contents/Resources/worker/cloak-rewriter-llama"
if [ -n "$dev" ]; then
	# Match the Dev model folder without giving this copy access to Stable's models.
	sign --identifier sh.regents.cloak.dev.worker-llama --entitlements llama-worker/cloak-rewriter-dev.entitlements \
		"$app/Contents/Resources/worker/cloak-rewriter-llama"
fi
if [ -f "$nano_worker" ] && [ -f "$nano_engine" ] && [ -f "$nano_preset" ]; then
	ditto "$nano_worker" "$app/Contents/Resources/worker/cloak-worker-nano"
	ditto "$nano_engine" "$app/Contents/Resources/worker/nano"
	cp "$nano_preset" "$app/Contents/Resources/worker/inkling-safe.json"
	sign --entitlements nano-worker/cloak-nano-engine.entitlements "$app/Contents/Resources/worker/nano"
	sign --entitlements nano-worker/cloak-nano.entitlements "$app/Contents/Resources/worker/cloak-worker-nano"
fi
if [ "$pack_mode" = "full" ]; then
	cp guest/build/Image guest/build/initrd.gz "$app/Contents/Resources/guest/"
	if [ -f "$vmlx_worker" ] && [ -d "$vmlx_bundle" ]; then
		ditto "$vmlx_worker" "$app/Contents/Resources/worker/cloak-worker-vmlx"
		ditto "$vmlx_bundle" "$app/Contents/Resources/worker/mlx-swift_Cmlx.bundle"
		sign_vmlx "$app/Contents/Resources/worker/cloak-worker-vmlx"
	fi
	zcash_bin="${CLOAK_ZCASH_WALLET_BIN:-wallet-zcash/target/release/cloak-zcash-wallet}"
	if [ -f "$zcash_bin" ]; then
		mkdir -p "$app/Contents/Resources/anon_funds_zcash"
		install -m 0755 "$zcash_bin" "$app/Contents/Resources/anon_funds_zcash/cloak-zcash-wallet"
		sign "$app/Contents/Resources/anon_funds_zcash/cloak-zcash-wallet"
	fi
else
	rmdir "$app/Contents/Resources/guest" 2>/dev/null || true
fi
# Signed before the manifest pins them: signing rewrites the file. The
# worker is already signed so, into its sandbox, by llama-worker/install.sh.
sign "$app/Contents/Resources/near/cloak-near"
sign "$app/Contents/Resources/sender/cloak-sender"
sign "$app/Contents/Resources/tor/libevent-2.1.7.dylib"
sign "$app/Contents/Resources/tor/tor"

build=$(git describe --always --dirty)
# The bundle's version is the commit count, a number that grows, which is
# how Sparkle tells a newer build; the manifest and the menu keep `build`.
version=$(git rev-list --count HEAD)
release=$(plutil -extract release raw app/release.json)
sed -e "s/RELEASE/$release/" -e "s/BUILD/$version/" app/Info.plist > "$app/Contents/Info.plist"
if [ -n "$dev" ]; then
	plutil -replace CFBundleIdentifier -string "$dev_bundle_id" "$app/Contents/Info.plist"
	plutil -replace CFBundleDisplayName -string "$dev_display" "$app/Contents/Info.plist"
	plutil -replace CFBundleName -string "$dev_display" "$app/Contents/Info.plist"
	plutil -replace CFBundleURLTypes.0.CFBundleURLName -string "${dev_bundle_id}.action" "$app/Contents/Info.plist"
	plutil -replace CFBundleURLTypes.0.CFBundleURLSchemes -json '["cloak-dev"]' "$app/Contents/Info.plist"
else
	plutil -insert RegentsBetaFeedURL -string "$(plutil -extract beta_update_feed raw app/release.json)" "$app/Contents/Info.plist"
	plutil -insert SUFeedURL -string "$(plutil -extract update_feed raw app/release.json)" "$app/Contents/Info.plist"
	plutil -insert SUPublicEDKey -string "$(plutil -extract update_key raw app/release.json)" "$app/Contents/Info.plist"
	pq_key=$(plutil -extract pq_release_public_key raw app/release.json 2>/dev/null || true)
	if [ -n "$pq_key" ]; then
		plutil -insert RegentsPQReleasePublicKey -string "$pq_key" "$app/Contents/Info.plist"
	elif [ "${CLOAK_ALLOW_UNSIGNED_PQ:-0}" != "1" ]; then
		echo "ERROR: pq_release_public_key is not set in app/release.json (set CLOAK_ALLOW_UNSIGNED_PQ=1 for dry-runs)." >&2
		exit 1
	fi
fi

# Embed Control Center & Desktop WidgetKit extension (CloakWidgets.appex) in
# production builds only so Cloak Dev never registers duplicate system widgets.
if [ -z "$dev" ] && [ -f "$bin/CloakWidgets" ]; then
	appex="$app/Contents/PlugIns/CloakWidgets.appex"
	mkdir -p "$appex/Contents/MacOS"
	cp "$bin/CloakWidgets" "$appex/Contents/MacOS/CloakWidgets"
	strip -x "$appex/Contents/MacOS/CloakWidgets"
	sed -e "s/RELEASE/$release/" -e "s/BUILD/$version/" app/CloakWidgets.Info.plist > "$appex/Contents/Info.plist"
fi

# Extract App Intents metadata for Spotlight Actions, Shortcuts, Control Center & Widgets.
ai_tool="/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/appintentsmetadataprocessor"
if [ -x "$ai_tool" ]; then
	ai_work=$(mktemp -d)
	ai_sdk="$(xcrun --show-sdk-path)"
	ai_xcode="$(xcodebuild -version | awk '/Build version/ {print $3}')"
	find app/Sources/RegentsCloak -name "*.swift" > "$ai_work/app-sources.txt"
	find app/.build -ipath "*release*RegentsCloak-p.build*" -name "*.swiftconstvalues" > "$ai_work/app-constvals.txt" 2>/dev/null || true
	if [ ! -s "$ai_work/app-constvals.txt" ]; then
		find app/.build -ipath "*release*" -name "*.swiftconstvalues" > "$ai_work/app-constvals.txt" 2>/dev/null || true
	fi
	if [ -s "$ai_work/app-constvals.txt" ]; then
		"$ai_tool" \
			--output "$app/Contents/Resources" \
			--toolchain-dir "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain" \
			--module-name RegentsCloak \
			--sdk-root "$ai_sdk" \
			--xcode-version "$ai_xcode" \
			--platform-family macOS \
			--deployment-target 26.0 \
			--target-triple arm64-apple-macos26.0 \
			--source-file-list "$ai_work/app-sources.txt" \
			--swift-const-vals-list "$ai_work/app-constvals.txt" \
			--no-app-shortcuts-localization \
			--force --quiet-warnings || true
	fi
	if [ -d "$app/Contents/PlugIns/CloakWidgets.appex" ]; then
		mkdir -p "$app/Contents/PlugIns/CloakWidgets.appex/Contents/Resources"
		find app/Sources/CloakWidgets -name "*.swift" > "$ai_work/widget-sources.txt"
		find app/.build -ipath "*release*CloakWidgets*" -name "*.swiftconstvalues" > "$ai_work/widget-constvals.txt" 2>/dev/null || true
		if [ -s "$ai_work/widget-constvals.txt" ]; then
			"$ai_tool" \
				--output "$app/Contents/PlugIns/CloakWidgets.appex/Contents/Resources" \
				--toolchain-dir "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain" \
				--module-name CloakWidgets \
				--sdk-root "$ai_sdk" \
				--xcode-version "$ai_xcode" \
				--platform-family macOS \
				--deployment-target 26.0 \
				--target-triple arm64-apple-macos26.0 \
				--source-file-list "$ai_work/widget-sources.txt" \
				--swift-const-vals-list "$ai_work/widget-constvals.txt" \
				--no-app-shortcuts-localization \
				--force --quiet-warnings || true
		fi
	fi
	rm -rf "$ai_work"
fi

runtime_packs_manifest=""
if [ "$pack_mode" = "slim" ]; then
	packs_out="app/build/runtime-packs"
	packs_stage="app/build/runtime-packs-staging"
	rm -rf "$packs_out" "$packs_stage"
	mkdir -p "$packs_out" "$packs_stage/linux_vm/guest"
	tag="$release-$version"
	downloads_base="${CLOAK_RUNTIME_BASE_URL:-https://github.com/regents-ai/cloak/releases/download/$tag}"

	# Pack 1: Sealed Linux MicroVM (guest/Image + guest/initrd.gz)
	cp guest/build/Image guest/build/initrd.gz "$packs_stage/linux_vm/guest/"
	vm_tmp="$packs_out/linux_vm.tar.gz"
	COPYFILE_DISABLE=1 tar -czf "$vm_tmp" -C "$packs_stage/linux_vm" guest/Image guest/initrd.gz
	vm_sha8=$(shasum -a 256 "$vm_tmp" | awk '{print substr($1, 1, 8)}')
	vm_archive="$packs_out/Cloak-Runtime-linux-vm-$vm_sha8.tar.gz"
	mv "$vm_tmp" "$vm_archive"

	# Pack 2: Apple Silicon MLX Engine (vMLX) — signed with Developer ID & sandbox entitlements
	vmlx_archive=""
	if [ -f "$vmlx_worker" ] && [ -d "$vmlx_bundle" ]; then
		mkdir -p "$packs_stage/vmlx/worker/mlx-swift_Cmlx.bundle/Contents/Resources"
		ditto "$vmlx_worker" "$packs_stage/vmlx/worker/cloak-worker-vmlx"
		cp "$vmlx_bundle/Contents/Resources/default.metallib" "$packs_stage/vmlx/worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib"
		sign_vmlx "$packs_stage/vmlx/worker/cloak-worker-vmlx"
		vmlx_tmp="$packs_out/vmlx.tar.gz"
		COPYFILE_DISABLE=1 tar -czf "$vmlx_tmp" -C "$packs_stage/vmlx" \
			worker/cloak-worker-vmlx \
			worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib
		vmlx_sha8=$(shasum -a 256 "$vmlx_tmp" | awk '{print substr($1, 1, 8)}')
		vmlx_archive="$packs_out/Cloak-Runtime-vmlx-$vmlx_sha8.tar.gz"
		mv "$vmlx_tmp" "$vmlx_archive"
	fi

	# Pack 3: Privacy Pools v2 Runtime (standalone arm64 Node.js + @0xbow/privacy-pools-v2-sdk worker)
	# Never bundled inside Cloak.app (preserves PROD_EXCLUSION_OK); fetched on demand with SHA-256 verification.
	ppv2_archive=""
	ppv2_node="${CLOAK_NODE_BIN:-$(command -v node || true)}"
	if [ -n "$ppv2_node" ] && [ -f "$ppv2_node" ] && [ -f "wallet/privacy-pools-worker/src/worker.mjs" ] && [ -d "wallet/privacy-pools-worker/node_modules" ]; then
		if file -L "$ppv2_node" | grep -q 'arm64' && ! otool -L "$ppv2_node" | grep -qE '/opt/homebrew|/usr/local'; then
			mkdir -p "$packs_stage/anon_funds_ppv2/worker"
			cp -L "$ppv2_node" "$packs_stage/anon_funds_ppv2/node"
			chmod 755 "$packs_stage/anon_funds_ppv2/node"
			sign --entitlements app/CloakNode.entitlements "$packs_stage/anon_funds_ppv2/node"
			cp wallet/privacy-pools-worker/package.json "$packs_stage/anon_funds_ppv2/worker/"
			cp -R wallet/privacy-pools-worker/src "$packs_stage/anon_funds_ppv2/worker/src"
			cp -R wallet/privacy-pools-worker/node_modules "$packs_stage/anon_funds_ppv2/worker/node_modules"
			find "$packs_stage/anon_funds_ppv2/worker/node_modules" -type l -delete
			find "$packs_stage/anon_funds_ppv2/worker/node_modules" -type d \( -name 'darwin-x64' -o -name 'win32-*' -o -name 'linux-*' \) -prune -exec rm -rf {} +
			find "$packs_stage/anon_funds_ppv2/worker/node_modules" -type f -name '*.node' | while IFS= read -r addon; do
				if file "$addon" | grep -q 'arm64'; then sign "$addon"; else rm -f "$addon"; fi
			done
			ppv2_tmp="$packs_out/anon_funds_ppv2.tar.gz"
			COPYFILE_DISABLE=1 tar -czf "$ppv2_tmp" -C "$packs_stage" anon_funds_ppv2
			ppv2_sha8=$(shasum -a 256 "$ppv2_tmp" | awk '{print substr($1, 1, 8)}')
			ppv2_archive="$packs_out/Cloak-Runtime-anon-funds-ppv2-$ppv2_sha8.tar.gz"
			mv "$ppv2_tmp" "$ppv2_archive"
		fi
	fi
	# Pack 4 (optional): Zcash Shielded Wallet Helper (`anon_funds_zcash`) — never bundled in slim Cloak.app
	zcash_archive=""
	zcash_bin="${CLOAK_ZCASH_WALLET_BIN:-wallet-zcash/target/release/cloak-zcash-wallet}"
	if [ -f "$zcash_bin" ]; then
		mkdir -p "$packs_stage/anon_funds_zcash"
		install -m 0755 "$zcash_bin" "$packs_stage/anon_funds_zcash/cloak-zcash-wallet"
		sign "$packs_stage/anon_funds_zcash/cloak-zcash-wallet"
		if [ -n "${CLOAK_ZCASH_SAPLING_DIR:-}" ] && [ -f "$CLOAK_ZCASH_SAPLING_DIR/sapling-spend.params" ] && [ -f "$CLOAK_ZCASH_SAPLING_DIR/sapling-output.params" ]; then
			mkdir -p "$packs_stage/anon_funds_zcash/params"
			install -m 0644 "$CLOAK_ZCASH_SAPLING_DIR/sapling-spend.params" "$CLOAK_ZCASH_SAPLING_DIR/sapling-output.params" "$packs_stage/anon_funds_zcash/params/"
		fi
		zcash_tmp="$packs_out/anon_funds_zcash.tar.gz"
		COPYFILE_DISABLE=1 tar -czf "$zcash_tmp" -C "$packs_stage" anon_funds_zcash
		zcash_sha8=$(shasum -a 256 "$zcash_tmp" | awk '{print substr($1, 1, 8)}')
		zcash_archive="$packs_out/Cloak-Runtime-anon-funds-zcash-$zcash_sha8.tar.gz"
		mv "$zcash_tmp" "$zcash_archive"
	fi
	# Pack 5: Orbio Incognito Runtime (standalone arm64 Node.js + @orbiodotso/incognito worker)
	# Never bundled inside Cloak.app (preserves PROD_EXCLUSION_OK); fetched on demand with SHA-256 verification.
	orbio_archive=""
	if [ -n "$ppv2_node" ] && [ -f "$ppv2_node" ] && [ -f "workers/orbio-incognito/src/worker.mjs" ] && [ -d "workers/orbio-incognito/node_modules" ]; then
		if file -L "$ppv2_node" | grep -q 'arm64' && ! otool -L "$ppv2_node" | grep -qE '/opt/homebrew|/usr/local'; then
			mkdir -p "$packs_stage/orbio_incognito/worker"
			cp -L "$ppv2_node" "$packs_stage/orbio_incognito/node"
			chmod 755 "$packs_stage/orbio_incognito/node"
			sign --entitlements app/CloakNode.entitlements "$packs_stage/orbio_incognito/node"
			cp workers/orbio-incognito/package.json "$packs_stage/orbio_incognito/worker/"
			cp -R workers/orbio-incognito/src "$packs_stage/orbio_incognito/worker/src"
			cp -R workers/orbio-incognito/node_modules "$packs_stage/orbio_incognito/worker/node_modules"
			find "$packs_stage/orbio_incognito/worker/node_modules" -type l -delete
			find "$packs_stage/orbio_incognito/worker/node_modules" -type d \( -name 'darwin-x64' -o -name 'win32-*' -o -name 'linux-*' \) -prune -exec rm -rf {} +
			find "$packs_stage/orbio_incognito/worker/node_modules" -type f -name '*.node' | while IFS= read -r addon; do
				if file "$addon" | grep -q 'arm64'; then sign "$addon"; else rm -f "$addon"; fi
			done
			orbio_tmp="$packs_out/orbio_incognito.tar.gz"
			COPYFILE_DISABLE=1 tar -czf "$orbio_tmp" -C "$packs_stage" orbio_incognito
			orbio_sha8=$(shasum -a 256 "$orbio_tmp" | awk '{print substr($1, 1, 8)}')
			orbio_archive="$packs_out/Cloak-Runtime-orbio-incognito-$orbio_sha8.tar.gz"
			mv "$orbio_tmp" "$orbio_archive"
		fi
	fi
	# Pack 6 (optional, Apple Silicon macOS 26.2+): Regents-repackaged mlx-serve v26.12.4+ runtime pack
	# Upstream source: ddalcu/mlx-serve v26.12.5 mlx-serve-bin-macos-arm64.tar.gz (MIT + Apache-2.0/BSD NOTICE).
	# Repackaged symlink-free and signed with Regents Developer ID hardened runtime; never bundled in slim Cloak.app.
	mlx_serve_archive=""
	if [ -n "${CLOAK_MLX_SERVE_DIR:-}" ] && [ -f "$CLOAK_MLX_SERVE_DIR/mlx-serve" ] && [ -f "$CLOAK_MLX_SERVE_DIR/lib/mlx.metallib" ]; then
		if file -L "$CLOAK_MLX_SERVE_DIR/mlx-serve" | grep -q 'arm64'; then
			mkdir -p "$packs_stage/mlx_serve/lib"
			cp -L "$CLOAK_MLX_SERVE_DIR/mlx-serve" "$packs_stage/mlx_serve/mlx-serve"
			chmod 755 "$packs_stage/mlx_serve/mlx-serve"
			for lic in LICENSE LICENSE-APACHE-2.0 NOTICE; do
				[ -f "$CLOAK_MLX_SERVE_DIR/$lic" ] && install -m 0644 "$CLOAK_MLX_SERVE_DIR/$lic" "$packs_stage/mlx_serve/$lic"
			done
			for f in "$CLOAK_MLX_SERVE_DIR/lib/"*.dylib "$CLOAK_MLX_SERVE_DIR/lib/"*.metallib; do
				[ -f "$f" ] || continue
				base_f=$(basename "$f")
				cp -L "$f" "$packs_stage/mlx_serve/lib/$base_f"
				chmod 644 "$packs_stage/mlx_serve/lib/$base_f"
			done
			find "$packs_stage/mlx_serve" -type l -delete
			for dylib in "$packs_stage/mlx_serve/lib/"*.dylib; do
				[ -f "$dylib" ] && sign "$dylib"
			done
			sign "$packs_stage/mlx_serve/mlx-serve"
			mlx_serve_tmp="$packs_out/mlx_serve.tar.gz"
			COPYFILE_DISABLE=1 tar -czf "$mlx_serve_tmp" -C "$packs_stage" mlx_serve
			mlx_serve_sha8=$(shasum -a 256 "$mlx_serve_tmp" | awk '{print substr($1, 1, 8)}')
			mlx_serve_archive="$packs_out/Cloak-Runtime-mlx-serve-$mlx_serve_sha8.tar.gz"
			mv "$mlx_serve_tmp" "$mlx_serve_archive"
		fi
	fi
	# Pack 7 (optional): Aztec Private Runtime (`anon_funds_aztec`) — never bundled in slim Cloak.app
	aztec_archive=""
	aztec_bin="${CLOAK_AZTEC_HELPER_BIN:-}"
	if [ -z "$aztec_bin" ]; then
		for cand in "app/build/staging/anon_funds_aztec/cloak-aztec-helper" "../cloak-aztec-helper/target/release/cloak-aztec-helper"; do
			if [ -f "$cand" ]; then aztec_bin="$cand"; break; fi
		done
	fi
	if [ -n "$aztec_bin" ] && [ -f "$aztec_bin" ]; then
		mkdir -p "$packs_stage/anon_funds_aztec"
		install -m 0755 "$aztec_bin" "$packs_stage/anon_funds_aztec/cloak-aztec-helper"
		sign "$packs_stage/anon_funds_aztec/cloak-aztec-helper"
		if [ -n "${CLOAK_AZTEC_BB_BIN:-}" ] && [ -f "$CLOAK_AZTEC_BB_BIN" ]; then
			install -m 0755 "$CLOAK_AZTEC_BB_BIN" "$packs_stage/anon_funds_aztec/bb"
			sign "$packs_stage/anon_funds_aztec/bb"
		fi
		if [ -n "${CLOAK_AZTEC_CRS_DIR:-}" ] && [ -f "$CLOAK_AZTEC_CRS_DIR/bn254_g1_compressed.dat" ]; then
			mkdir -p "$packs_stage/anon_funds_aztec/crs"
			for crs_f in bn254_g1_compressed.dat bn254_g2.dat grumpkin_g1_v2.flat.dat; do
				[ -f "$CLOAK_AZTEC_CRS_DIR/$crs_f" ] && install -m 0644 "$CLOAK_AZTEC_CRS_DIR/$crs_f" "$packs_stage/anon_funds_aztec/crs/$crs_f"
			done
		fi
		aztec_node="${CLOAK_AZTEC_NODE_BIN:-$ppv2_node}"
		aztec_worker="${CLOAK_AZTEC_WORKER_SCRIPT:-../cloak-aztec-helper/worker/prover-worker.mjs}"
		if [ -n "$aztec_node" ] && [ -f "$aztec_node" ] && [ -f "$aztec_worker" ]; then
			if file -L "$aztec_node" | grep -q 'arm64' && ! otool -L "$aztec_node" | grep -qE '/opt/homebrew|/usr/local'; then
				mkdir -p "$packs_stage/anon_funds_aztec/worker"
				cp -L "$aztec_node" "$packs_stage/anon_funds_aztec/node"
				chmod 755 "$packs_stage/anon_funds_aztec/node"
				sign --entitlements app/CloakNode.entitlements "$packs_stage/anon_funds_aztec/node"
				install -m 0644 "$aztec_worker" "$packs_stage/anon_funds_aztec/worker/prover-worker.mjs"
			fi
		fi
		aztec_tmp="$packs_out/anon_funds_aztec.tar.gz"
		COPYFILE_DISABLE=1 tar -czf "$aztec_tmp" -C "$packs_stage" anon_funds_aztec
		aztec_sha8=$(shasum -a 256 "$aztec_tmp" | awk '{print substr($1, 1, 8)}')
		aztec_archive="$packs_out/Cloak-Runtime-anon-funds-aztec-$aztec_sha8.tar.gz"
		mv "$aztec_tmp" "$aztec_archive"
	fi
	# Pack 8 (optional): SEAL Sepolia Worker (`anon_funds_seal`) — never bundled in slim Cloak.app
	seal_archive=""
	seal_bin="${CLOAK_SEAL_BIN:-}"
	if [ -z "$seal_bin" ] && [ -f "app/build/staging/anon_funds_seal/seal" ]; then
		seal_bin="app/build/staging/anon_funds_seal/seal"
	fi
	if [ -n "$seal_bin" ] && [ -f "$seal_bin" ]; then
		mkdir -p "$packs_stage/anon_funds_seal"
		install -m 0755 "$seal_bin" "$packs_stage/anon_funds_seal/seal"
		sign "$packs_stage/anon_funds_seal/seal"
		seal_tmp="$packs_out/anon_funds_seal.tar.gz"
		COPYFILE_DISABLE=1 tar -czf "$seal_tmp" -C "$packs_stage" anon_funds_seal
		seal_sha8=$(shasum -a 256 "$seal_tmp" | awk '{print substr($1, 1, 8)}')
		seal_archive="$packs_out/Cloak-Runtime-anon-funds-seal-$seal_sha8.tar.gz"
		mv "$seal_tmp" "$seal_archive"
	fi
	# Pack 9 (optional): Zama Confidential Runtime (`anon_funds_zama`) — never bundled in slim Cloak.app
	zama_archive=""
	zama_node="${CLOAK_ZAMA_NODE_BIN:-$ppv2_node}"
	if [ -n "$zama_node" ] && [ -f "$zama_node" ] && [ -f "wallet/zama-worker/src/worker.mjs" ]; then
		if file -L "$zama_node" | grep -q 'arm64' && ! otool -L "$zama_node" | grep -qE '/opt/homebrew|/usr/local'; then
			mkdir -p "$packs_stage/anon_funds_zama/worker/src"
			cp -L "$zama_node" "$packs_stage/anon_funds_zama/node"
			chmod 755 "$packs_stage/anon_funds_zama/node"
			sign --entitlements app/CloakNode.entitlements "$packs_stage/anon_funds_zama/node"
			install -m 0644 "wallet/zama-worker/package.json" "$packs_stage/anon_funds_zama/worker/package.json"
			install -m 0644 "wallet/zama-worker/src/worker.mjs" "$packs_stage/anon_funds_zama/worker/src/worker.mjs"
			if [ -d "wallet/zama-worker/node_modules/@zama-fhe/sdk" ]; then
				ditto "wallet/zama-worker/node_modules" "$packs_stage/anon_funds_zama/worker/node_modules"
			elif command -v npm >/dev/null 2>&1; then
				zama_sdk_ver="$(python3 -c 'import json; p=json.load(open("wallet/zama-worker/package.json")); print(p.get("optionalDependencies",{}).get("@zama-fhe/sdk") or p.get("dependencies",{}).get("@zama-fhe/sdk",""))')"
				if [ -n "$zama_sdk_ver" ]; then
					(cd "$packs_stage/anon_funds_zama/worker" && ZAMA_SDK_TELEMETRY=off npm install --no-audit --no-fund --ignore-scripts --save-exact "@zama-fhe/sdk@$zama_sdk_ver")
				fi
			fi
			if [ -d "$packs_stage/anon_funds_zama/worker/node_modules/@zama-fhe/sdk" ]; then
				find "$packs_stage/anon_funds_zama/worker/node_modules" -type l -delete
				find "$packs_stage/anon_funds_zama/worker/node_modules" -type d \( -name 'darwin-x64' -o -name 'win32-*' -o -name 'linux-*' \) -prune -exec rm -rf {} +
				find "$packs_stage/anon_funds_zama/worker/node_modules" -type f -name '*.node' -print0 | while IFS= read -r -d '' addon; do
					sign "$addon"
				done
				zama_tmp="$packs_out/anon_funds_zama.tar.gz"
				COPYFILE_DISABLE=1 tar -czf "$zama_tmp" -C "$packs_stage" anon_funds_zama
				zama_sha8=$(shasum -a 256 "$zama_tmp" | awk '{print substr($1, 1, 8)}')
				zama_archive="$packs_out/Cloak-Runtime-anon-funds-zama-$zama_sha8.tar.gz"
				mv "$zama_tmp" "$zama_archive"
			else
				rm -rf "$packs_stage/anon_funds_zama"
			fi
		fi
	fi
	[ -n "$dev" ] || [ "${CLOAK_ALLOW_PARTIAL_PACKS:-0}" = "1" ] || { [ -f "$vm_archive" ] && [ -f "$vmlx_archive" ] && [ -f "$ppv2_archive" ] && [ -f "$orbio_archive" ]; } || { echo "ERROR: incomplete slim runtime packs (vm='$vm_archive' vmlx='$vmlx_archive' ppv2='$ppv2_archive' orbio='$orbio_archive')." >&2; exit 1; }

	runtime_packs_manifest="$packs_out/packs.json"
	python3 - "$runtime_packs_manifest" "$downloads_base" "$packs_stage" "$vmlx_archive" "$vm_archive" "$ppv2_archive" "$zcash_archive" "$orbio_archive" "$mlx_serve_archive" "$aztec_archive" "$seal_archive" "$zama_archive" <<'PY'
import json, os, sys
out_path, base_url, stage_root, vmlx_archive, vm_archive, ppv2_archive, zcash_archive, orbio_archive, mlx_serve_archive, aztec_archive, seal_archive, zama_archive = sys.argv[1:13]
packs = []
if vmlx_archive:
    packs.append({
        "id": "vmlx",
        "title": "Apple Silicon MLX Engine (vMLX)",
        "summary": "Fast local engine for Inkling 2 Mini, Qwen 3.5 4B, Qwen 3.8 27B, and Qwen 3.8 Flash Next.",
        "archive_path": vmlx_archive,
        "archive_url": f"{base_url}/{os.path.basename(vmlx_archive)}",
        "staging_dir": os.path.join(stage_root, "vmlx"),
        "parts": ["vmlx_worker", "vmlx_metallib"],
        "part_files": {
            "vmlx_worker": "worker/cloak-worker-vmlx",
            "vmlx_metallib": "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib",
        },
    })
packs.append({
    "id": "linux_vm",
    "title": "Sealed Linux MicroVM",
    "summary": "NIC-less Linux VM for Tor-routed zkAPI, Token Inference over Tor, and Sealed Agent Box.",
    "archive_path": vm_archive,
    "archive_url": f"{base_url}/{os.path.basename(vm_archive)}",
    "staging_dir": os.path.join(stage_root, "linux_vm"),
    "parts": ["kernel", "initrd"],
    "part_files": {
        "kernel": "guest/Image",
        "initrd": "guest/initrd.gz",
    },
})
if ppv2_archive:
    packs.append({
        "id": "anon_funds_ppv2",
        "title": "Privacy Pools v2 Runtime",
        "summary": "Sandboxed Node.js runtime and Privacy Pools v2 SDK worker for local proving and bulk ASP sync.",
        "archive_path": ppv2_archive,
        "archive_url": f"{base_url}/{os.path.basename(ppv2_archive)}",
        "staging_dir": stage_root,
        "parts": ["ppv2_node", "ppv2_worker"],
        "part_files": {
            "ppv2_node": "anon_funds_ppv2/node",
            "ppv2_worker": "anon_funds_ppv2/worker/src/worker.mjs",
        },
    })
if zcash_archive:
    z_parts = ["zcash_wallet"]
    z_files = {"zcash_wallet": "anon_funds_zcash/cloak-zcash-wallet"}
    spend_p = os.path.join(stage_root, "anon_funds_zcash/params/sapling-spend.params")
    out_p = os.path.join(stage_root, "anon_funds_zcash/params/sapling-output.params")
    if os.path.isfile(spend_p) and os.path.isfile(out_p):
        z_parts.extend(["zcash_sapling_spend", "zcash_sapling_output"])
        z_files["zcash_sapling_spend"] = "anon_funds_zcash/params/sapling-spend.params"
        z_files["zcash_sapling_output"] = "anon_funds_zcash/params/sapling-output.params"
    packs.append({
        "id": "anon_funds_zcash",
        "title": "Zcash Shielded Wallet Runtime",
        "summary": "Isolated Rust Zcash shielded wallet worker (SQLCipher + Ironwood/Orchard proving) downloaded over Tor.",
        "archive_path": zcash_archive,
        "archive_url": f"{base_url}/{os.path.basename(zcash_archive)}",
        "staging_dir": stage_root,
        "parts": z_parts,
        "part_files": z_files,
    })
if orbio_archive:
    packs.append({
        "id": "orbio_incognito",
        "title": "Orbio Incognito Runtime",
        "summary": "Sandboxed zero-network Node.js runtime and @orbiodotso/incognito worker for attested private text.",
        "archive_path": orbio_archive,
        "archive_url": f"{base_url}/{os.path.basename(orbio_archive)}",
        "staging_dir": stage_root,
        "parts": ["orbio_node", "orbio_worker"],
        "part_files": {
            "orbio_node": "orbio_incognito/node",
            "orbio_worker": "orbio_incognito/worker/src/worker.mjs",
        },
    })
if mlx_serve_archive:
    packs.append({
        "id": "mlx_serve",
        "title": "mlx-serve Native Engine (macOS 26.2+)",
        "summary": "Optional zero-Python Apple Silicon server (v26.12.4+, MIT) for batched Qwen4/oQ4e and multi-agent local chat.",
        "archive_path": mlx_serve_archive,
        "archive_url": f"{base_url}/{os.path.basename(mlx_serve_archive)}",
        "staging_dir": stage_root,
        "parts": ["mlx_serve_bin", "mlx_serve_metallib"],
        "part_files": {
            "mlx_serve_bin": "mlx_serve/mlx-serve",
            "mlx_serve_metallib": "mlx_serve/lib/mlx.metallib",
        },
    })
if aztec_archive:
    a_parts = ["aztec_helper"]
    a_files = {"aztec_helper": "anon_funds_aztec/cloak-aztec-helper"}
    bb_p = os.path.join(stage_root, "anon_funds_aztec/bb")
    crs_p = os.path.join(stage_root, "anon_funds_aztec/crs/bn254_g1_compressed.dat")
    if os.path.isfile(bb_p):
        a_parts.append("aztec_prover")
        a_files["aztec_prover"] = "anon_funds_aztec/bb"
    if os.path.isfile(crs_p):
        a_parts.append("aztec_crs")
        a_files["aztec_crs"] = "anon_funds_aztec/crs/bn254_g1_compressed.dat"
    packs.append({
        "id": "anon_funds_aztec",
        "title": "Aztec Private Runtime (Testnet & Sandbox)",
        "summary": "Sandboxed Aztec helper, native Apple Silicon UltraHonk prover, and BN254 CRS downloaded over Tor.",
        "archive_path": aztec_archive,
        "archive_url": f"{base_url}/{os.path.basename(aztec_archive)}",
        "staging_dir": stage_root,
        "parts": a_parts,
        "part_files": a_files,
    })
if seal_archive:
    packs.append({
        "id": "anon_funds_seal",
        "title": "SEAL Sepolia Worker",
        "summary": "Confined seal-cli prover and wallet binary downloaded over Tor (Sepolia testnet preview).",
        "archive_path": seal_archive,
        "archive_url": f"{base_url}/{os.path.basename(seal_archive)}",
        "staging_dir": stage_root,
        "parts": ["seal_cli"],
        "part_files": {"seal_cli": "anon_funds_seal/seal"},
    })
if zama_archive:
    packs.append({
        "id": "anon_funds_zama",
        "title": "Zama Confidential Tokens Runtime",
        "summary": "Sandboxed Node.js runtime and SHA-256-pinned Zama FHE worker (telemetry off, host-only keys) downloaded over Tor.",
        "archive_path": zama_archive,
        "archive_url": f"{base_url}/{os.path.basename(zama_archive)}",
        "staging_dir": stage_root,
        "parts": ["zama_node", "zama_worker"],
        "part_files": {
            "zama_node": "anon_funds_zama/node",
            "zama_worker": "anon_funds_zama/worker/src/worker.mjs",
        },
    })
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(packs, f, indent=2)
PY
fi

if [ -n "$runtime_packs_manifest" ]; then
	PYTHONDONTWRITEBYTECODE=1 uv run app/manifest.py "$app/Contents/Resources" "$build" --runtime-packs "$runtime_packs_manifest"
else
	PYTHONDONTWRITEBYTECODE=1 uv run app/manifest.py "$app/Contents/Resources" "$build"
fi

# Inside out, as Sparkle's documentation orders it for an app signed
# outside Xcode: its helpers, the framework, the widget extension, `cloak`, then the app.
sparkle="$app/Contents/Frameworks/Sparkle.framework"
sign "$sparkle/Versions/B/XPCServices/Installer.xpc"
sign --preserve-metadata=entitlements "$sparkle/Versions/B/XPCServices/Downloader.xpc"
sign "$sparkle/Versions/B/Autoupdate"
sign "$sparkle/Versions/B/Updater.app"
sign "$sparkle"
if [ -d "$app/Contents/PlugIns/CloakWidgets.appex" ]; then
	sign --entitlements app/CloakWidgets.entitlements "$app/Contents/PlugIns/CloakWidgets.appex"
fi
sign "$app/Contents/MacOS/cloak"
# Embed the Developer ID provisioning profile in production builds when present
# so macOS authorizes the Data Protection Keychain with zero password prompts.
# Dev builds use a separate bundle ID (`sh.regents.cloak.dev`) and minimal
# virtualization-only entitlements so they stay completely isolated from production.
profile="${CLOAK_PROVISION_PROFILE:-app/RegentsCloak.provisionprofile}"
if [ -n "$dev" ]; then
	sign --entitlements app/RegentsCloak.dev.entitlements "$app"
elif [ -f "$profile" ]; then
	cp "$profile" "$app/Contents/embedded.provisionprofile"
	sign --entitlements app/RegentsCloak.profiled.entitlements "$app"
else
	sign --entitlements app/RegentsCloak.entitlements "$app"
fi
codesign --verify --deep --strict "$app"
# Apple's notary refuses a bundle with any program in it that lacks the
# hardened runtime or a secure timestamp; find one here instead.
find "$app" -type f -perm +111 | while IFS= read -r part; do
	details=$(codesign -dvv "$part" 2>&1)
	if ! printf '%s\n' "$details" | grep -q '^CodeDirectory .*flags=0x[0-9a-f]*([^)]*runtime' ||
		! printf '%s\n' "$details" | grep -q '^Timestamp='; then
		echo "$part: not signed with the hardened runtime and a secure timestamp." >&2
		exit 1
	fi
done
if [ -z "$dev" ]; then
	python3 scripts/verify_prod_exclusion.py "$app"
fi
echo "$app"
