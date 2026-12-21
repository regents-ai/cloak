#!/bin/sh
# Makes a release of Regents Cloak on this Mac; the chief alone runs it.
# Builds the app (app/build.sh, signed with the Developer ID), has Apple
# notarize it and staples the ticket to it, packs it in a disk image that
# is signed, notarized and stapled the same way, and checks that
# Gatekeeper accepts both. The image opens as a window with the app, an
# arrow and Applications (app/install-window.py lays it out over
# app/install-window.tiff, drawn by app/art.sh). Then writes the update feed with Sparkle's
# generate_appcast, which signs the image with the update key (in the
# login keychain under the account `cloak`; the Mac asks to allow it),
# embeds app/release-notes.md, and keeps the public feed's earlier
# releases. Leaves the image, appcast.xml and the tag in app/build/release/
# and uploads nothing: app/publish.sh does that.
#
# Needs a clean tree, the Developer ID in the keychain, the notary profile
# `cloak-notary` (saved once with `xcrun notarytool store-credentials`),
# and what app/build.sh needs.
set -eu
cd "$(dirname "$0")/.."

channel=stable
darkbloom=""
for option in "$@"; do
	case "$option" in
	--beta) channel=beta ;;
	darkbloom) darkbloom="" ;;
	no-darkbloom) darkbloom=no-darkbloom ;;
	*)
		echo "usage: app/release.sh [--beta] [no-darkbloom]" >&2
		exit 2
		;;
	esac
done

identity=$(plutil -extract identity raw app/release.json)
downloads=https://github.com/regents-ai/cloak/releases/download

if git status --porcelain | grep -qvx '?? app/.DS_Store'; then
	echo "A release is built from a clean tree. Commit or remove these first:" >&2
	git status --short >&2
	exit 1
fi

# Enforce concise in-app / Sparkle release notes, CHANGELOG.md completeness, and
# repo docs/formal parity before building or notarizing. Set CLOAK_REGENTS_DIR to
# also verify regents /changelog/cloak and /docs/cloak sync before cutting.
expected_release=$(plutil -extract release raw app/release.json)
python3 scripts/check_release_readiness.py --platform macos "$expected_release"

commit=$(git rev-parse HEAD)
pq_key=$(plutil -extract pq_release_public_key raw app/release.json 2>/dev/null || true)
# Upfront Keychain preflight: fail in <1s before building or notarizing if signing keys are unavailable.
if ! security find-generic-password -s "https://sparkle-project.org" -a "cloak" >/dev/null 2>&1; then
	echo "Missing Sparkle EdDSA Keychain item (service 'https://sparkle-project.org', account 'cloak')." >&2
	exit 1
fi
if [ -n "$pq_key" ]; then
	keychain_pq=$(swift app/pq-release-sign.swift public-key | tr -d '[:space:]')
	if [ "$keychain_pq" != "$pq_key" ]; then
		echo "Keychain ML-DSA-65 public key does not match pq_release_public_key in app/release.json." >&2
		exit 1
	fi
elif [ "${CLOAK_ALLOW_UNSIGNED_PQ:-0}" != "1" ]; then
	echo "pq_release_public_key is not set in app/release.json. Run app/scripts/setup-pq-release-key.sh (or set CLOAK_ALLOW_UNSIGNED_PQ=1 for dry-runs)." >&2
	exit 1
fi
app/build.sh $darkbloom
app="app/build/Cloak.app"
# Enforce strict production exclusion (0 Shielded Wallet / Privacy Pools symbols,
# zero JS SDK bundles, Node/Bun worker runtimes, or .zkey/.wasm proving artifacts)
# before notarizing or publishing.
python3 scripts/verify_prod_exclusion.py "$app"
release=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
build=$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")
tag="$release-$build"
generate_appcast=$(find app/.build/artifacts -type f -name generate_appcast -perm +111)
if [ ! -x "$generate_appcast" ]; then
	echo "Sparkle's generate_appcast should be under app/.build/artifacts exactly once." >&2
	exit 1
fi

out=app/build/release
history=app/build/release-history
work=app/build/notarize
mkdir -p "$history"
# Preserve previously released DMGs before clearing $out so Sparkle can build
# signed binary deltas from recent versions without re-downloading them.
for prev in "$out"/Regents-Cloak-*-*.dmg; do
	[ -f "$prev" ] && ln -f "$prev" "$history/$(basename "$prev")"
done
rm -rf "$out" "$work"
mkdir -p "$out" "$work/appcast"

# Sends a file to Apple's notary service and waits for its answer. Stops
# unless that is Accepted, printing Apple's log of why. Accepts an optional
# unique label ($2) so multiple notarizations can run safely in parallel.
notarize() {
	plist="$work/notary-${2:-single}.plist"
	xcrun notarytool submit "$1" --keychain-profile cloak-notary --wait --output-format plist > "$plist" || true
	id=$(plutil -extract id raw "$plist")
	status=$(plutil -extract status raw "$plist")
	if [ "$status" != Accepted ]; then
		xcrun notarytool log "$id" --keychain-profile cloak-notary >&2
		echo "Apple's notary service answered $status for $1." >&2
		exit 1
	fi
}

# Submit Cloak.app and all staged on-demand runtime pack binaries to Apple's
# notary service in parallel (each signed binary gets fresh notarization for its
# exact CDHash, without 5x serial wait latency).
notary_pids=""
ditto -c -k --keepParent "$app" "$work/Cloak.zip"
notarize "$work/Cloak.zip" app &
notary_pids="$notary_pids $!"

if [ -f "app/build/runtime-packs-staging/vmlx/worker/cloak-worker-vmlx" ]; then
	ditto -c -k "app/build/runtime-packs-staging/vmlx/worker/cloak-worker-vmlx" "$work/cloak-worker-vmlx.zip"
	notarize "$work/cloak-worker-vmlx.zip" vmlx &
	notary_pids="$notary_pids $!"
fi
if [ -f "app/build/runtime-packs-staging/anon_funds_ppv2/node" ]; then
	mkdir -p "$work/ppv2-notary"
	cp "app/build/runtime-packs-staging/anon_funds_ppv2/node" "$work/ppv2-notary/node"
	find "app/build/runtime-packs-staging/anon_funds_ppv2/worker/node_modules" -type f -name '*.node' -exec cp {} "$work/ppv2-notary/" \;
	ditto -c -k "$work/ppv2-notary" "$work/anon-funds-ppv2-notary.zip"
	notarize "$work/anon-funds-ppv2-notary.zip" ppv2 &
	notary_pids="$notary_pids $!"
fi
if [ -f "app/build/runtime-packs-staging/orbio_incognito/node" ]; then
	mkdir -p "$work/orbio-notary"
	cp "app/build/runtime-packs-staging/orbio_incognito/node" "$work/orbio-notary/node"
	find "app/build/runtime-packs-staging/orbio_incognito/worker/node_modules" -type f -name '*.node' -exec cp {} "$work/orbio-notary/" \;
	ditto -c -k "$work/orbio-notary" "$work/orbio-incognito-notary.zip"
	notarize "$work/orbio-incognito-notary.zip" orbio &
	notary_pids="$notary_pids $!"
fi
if [ -f "app/build/runtime-packs-staging/anon_funds_zcash/cloak-zcash-wallet" ]; then
	ditto -c -k "app/build/runtime-packs-staging/anon_funds_zcash/cloak-zcash-wallet" "$work/cloak-zcash-wallet.zip"
	notarize "$work/cloak-zcash-wallet.zip" zcash &
	notary_pids="$notary_pids $!"
fi
if [ -f "app/build/runtime-packs-staging/anon_funds_aztec/cloak-aztec-helper" ]; then
	mkdir -p "$work/aztec-notary"
	cp "app/build/runtime-packs-staging/anon_funds_aztec/cloak-aztec-helper" "$work/aztec-notary/"
	[ -f "app/build/runtime-packs-staging/anon_funds_aztec/bb" ] && cp "app/build/runtime-packs-staging/anon_funds_aztec/bb" "$work/aztec-notary/"
	[ -f "app/build/runtime-packs-staging/anon_funds_aztec/node" ] && cp "app/build/runtime-packs-staging/anon_funds_aztec/node" "$work/aztec-notary/"
	ditto -c -k "$work/aztec-notary" "$work/anon-funds-aztec-notary.zip"
	notarize "$work/anon-funds-aztec-notary.zip" aztec &
	notary_pids="$notary_pids $!"
fi
if [ -f "app/build/runtime-packs-staging/anon_funds_seal/seal" ]; then
	ditto -c -k "app/build/runtime-packs-staging/anon_funds_seal/seal" "$work/anon-funds-seal-notary.zip"
	notarize "$work/anon-funds-seal-notary.zip" seal &
	notary_pids="$notary_pids $!"
fi
notary_failed=0
for npid in $notary_pids; do
	wait "$npid" || notary_failed=1
done
[ "$notary_failed" -eq 0 ] || exit 1
xcrun stapler staple "$app"
xcrun stapler validate "$app"
for pack in app/build/runtime-packs/Cloak-Runtime-*.tar.gz; do [ -f "$pack" ] && cp "$pack" "$out/"; done
python3 -c 'import json,os,sys; m=json.load(open(sys.argv[1])); d=sys.argv[2]; req={"linux_vm","vmlx","anon_funds_ppv2","orbio_incognito"}; p={x["id"]:os.path.basename(x["archive_url"]) for x in m.get("runtime_packs",[])}; miss=sorted(req-set(p)); assert not miss, f"Missing runtime packs: {miss}"; [sys.exit(f"Missing pack archive: {p[k]}") for k in sorted(req) if not os.path.isfile(os.path.join(d,p[k]))]; print("RUNTIME_PACKS_OK:", ",".join(sorted(req)))' "$app/Contents/Resources/manifest.json" "$out"

# A writable image first, mounted where Finder does not show it: the
# window's layout names its picture by an alias that is only right when
# made on the volume itself. Then the compressed, read-only image from it.
# Stage the blank APFS image and mountpoint outside ~/Documents so macOS
# iCloud/FileProvider monitors cannot deadlock open() on the mounted volume.
dmg_tmp_root="${TMPDIR:-/tmp}"
dmg_stage=$(mktemp -d "${dmg_tmp_root%/}/cloak-dmg.XXXXXX")
dmg_vol="$dmg_stage/volume"
mkdir -p "$dmg_vol"
trap 'diskutil eject "$dmg_vol" >/dev/null 2>&1 || true; rm -rf "$dmg_stage"' EXIT
diskutil image create blank --size "$(($(du -sm "$app" | cut -f1) + 60))m" --volumeName Cloak --fs APFS "$dmg_stage/image.dmg"
diskutil image attach --nobrowse --mountPoint "$dmg_vol" "$dmg_stage/image.dmg"
ditto "$app" "$dmg_vol/Cloak.app"
ln -s /Applications "$dmg_vol/Applications"
mkdir "$dmg_vol/.background"
cp app/install-window.tiff "$dmg_vol/.background/"
cp app/AppIcon.icns "$dmg_vol/.VolumeIcon.icns"
# Set kHasCustomIcon (0x0400) in com.apple.FinderInfo directly via xattr;
# deprecated Carbon SetFile (-a C) can deadlock in __setattrlist on macOS APFS DMGs.
xattr -wx com.apple.FinderInfo 0000000000000000040000000000000000000000000000000000000000000000 "$dmg_vol"
PYTHONDONTWRITEBYTECODE=1 uv run app/install-window.py "$dmg_vol"
diskutil eject "$dmg_vol"
dmg="$out/Regents-Cloak-$tag.dmg"
diskutil image create from --format UDZO "$dmg_stage/image.dmg" "$dmg"
trap - EXIT
rm -rf "$dmg_stage"
codesign -s "$identity" --timestamp "$dmg"
notarize "$dmg"
xcrun stapler staple "$dmg"
xcrun stapler validate "$dmg"
spctl --assess --type open --context context:primary-signature -v "$dmg"
spctl --assess --type execute -v "$app"

# generate_appcast adds to the appcast.xml in the folder it is given, so
# the public feed goes there first. None yet (404) means this is the first
# release. --maximum-versions 0 keeps every earlier release in it, while
# staging the 3 newest previous DMGs lets Sparkle build tiny EdDSA-signed
# binary deltas (--maximum-deltas 3) for existing users.
set --
if [ "$channel" = beta ]; then
	feed=$(plutil -extract beta_update_feed raw app/release.json)
	set -- --channel beta
else
	feed=$(plutil -extract update_feed raw app/release.json)
fi
code=$(curl --silent --show-error --location --output "$work/appcast/appcast.xml" --write-out '%{http_code}' "$feed")
case $code in
200) ;;
404) rm "$work/appcast/appcast.xml" ;;
*)
	echo "$feed answered $code." >&2
	exit 1
	;;
esac
ln -f "$dmg" "$work/appcast/$(basename "$dmg")"
# Stage up to CLOAK_MAX_DELTAS (default 1) most recent previous DMGs for fast delta generation.
delta_compression="${CLOAK_DELTA_COMPRESSION:-lzfse}"
case "$delta_compression" in
lzfse|lzma|bzip2|xz) ;;
*) echo "error: unsupported CLOAK_DELTA_COMPRESSION '$delta_compression'" >&2; exit 2 ;;
esac
max_deltas="${CLOAK_MAX_DELTAS:-1}"
case "$max_deltas" in
''|*[!0-9]*) echo "error: CLOAK_MAX_DELTAS must be a non-negative integer (got '$max_deltas')" >&2; exit 2 ;;
esac
delta_sources=0
for prev in $(ls -t "$history"/Regents-Cloak-*-*.dmg 2>/dev/null || true); do
	prev_base=$(basename "$prev")
	[ "$prev_base" = "Regents-Cloak-$tag.dmg" ] && continue
	ln -f "$prev" "$work/appcast/$prev_base"
	delta_sources=$((delta_sources + 1))
	[ "$delta_sources" -ge "$max_deltas" ] && break
done
# Release notes are read from a file named as the image; .txt is plain text.
cp app/release-notes.md "$work/appcast/Regents-Cloak-$tag.txt"
appcast_log="$work/generate_appcast.log"
if ! "$generate_appcast" "$@" --account cloak --embed-release-notes --maximum-versions 0 \
	--maximum-deltas "$max_deltas" --delta-compression "$delta_compression" --versions "$build" \
	--full-release-notes-url "https://github.com/regents-ai/cloak/releases" \
	--link "https://regents.sh/cloak" \
	--download-url-prefix "$downloads/$tag/" "$work/appcast" >"$appcast_log" 2>&1; then
	cat "$appcast_log" >&2
	exit 1
fi
cat "$appcast_log"
if grep -q "lack of private EdDSA key" "$appcast_log"; then
	echo "Sparkle generate_appcast could not read the 'cloak' EdDSA key from Keychain (approve Keychain access for $generate_appcast)." >&2
	exit 1
fi
# Keep every older DMG item pointing at its own release tag (not $tag), while
# leaving the new $tag item and its delta files pointing at $downloads/$tag/.
python3 - "$work/appcast/appcast.xml" "$downloads" <<'PY'
import re, sys
path, base = sys.argv[1], sys.argv[2]
text = open(path, "r", encoding="utf-8").read()
fixed = re.sub(
    re.escape(base) + r"/[^/]+/(Regents-Cloak-([0-9][^\"/]+)\.dmg)",
    lambda m: f"{base}/{m.group(2)}/{m.group(1)}",
    text,
)
open(path, "w", encoding="utf-8").write(fixed)
PY
cp "$work/appcast/appcast.xml" "$out/appcast.xml"
for delta in "$work/appcast"/*.delta; do
	[ -f "$delta" ] && cp "$delta" "$out/"
done
# Check the exact enclosure against the key that ships in the app. Sparkle can
# warn about a signing mismatch and still return success.
public_key=$(plutil -extract SUPublicEDKey raw "$app/Contents/Info.plist")
swift - "$out/appcast.xml" "$dmg" "$downloads/$tag/$(basename "$dmg")" "$channel" "$public_key" <<'SWIFT'
import Foundation
import CryptoKit

let args = CommandLine.arguments
let feed = try XMLDocument(contentsOf: URL(fileURLWithPath: args[1]), options: .nodeLoadExternalEntitiesNever)
let items = try feed.nodes(forXPath: "/rss/channel/item[enclosure/@url='\(args[3])']")
guard items.count == 1, let item = items.first as? XMLElement,
      item.elements(forName: "sparkle:channel").first?.stringValue == (args[4] == "beta" ? "beta" : nil),
      let enclosure = item.elements(forName: "enclosure").first,
      let signature = enclosure.attribute(forName: "sparkle:edSignature")?.stringValue,
      let bytes = Data(base64Encoded: signature), let key = Data(base64Encoded: args[5]),
      try Curve25519.Signing.PublicKey(rawRepresentation: key).isValidSignature(
          bytes, for: Data(contentsOf: URL(fileURLWithPath: args[2]), options: .mappedIfSafe)) else {
    fputs("Sparkle channel, enclosure URL or DMG signature does not match this build.\n", stderr)
    exit(1)
}
SWIFT

# Keep this DMG in local release history (pruned to newest 5) for future deltas.
ln -f "$dmg" "$history/Regents-Cloak-$tag.dmg"
ls -t "$history"/Regents-Cloak-*-*.dmg 2>/dev/null | tail -n +6 | while IFS= read -r stale; do
	rm -f "$stale"
done

# Compute independent release checksums (DMG + installed Mach-O binary + Apple CDHash)
# so users can verify both the download and the installed app with built-in macOS tools.
dmg_sha256=$(shasum -a 256 "$dmg" | awk '{print $1}')
app_bin_sha256=$(shasum -a 256 "$app/Contents/MacOS/RegentsCloak" | awk '{print $1}')
codesign_info=$(codesign -dvvv "$app" 2>&1)
cdhash=$(printf '%s\n' "$codesign_info" | awk -F= '/^CDHash=/{print $2; exit}')
cdhash_full=$(printf '%s\n' "$codesign_info" | awk -F= '/^CandidateCDHashFull sha256=/{print $2; exit}')
team_id=$(printf '%s\n' "$codesign_info" | awk -F= '/^TeamIdentifier=/{print $2; exit}')

cat > "$out/SHA256SUMS.txt" <<EOF
# Regents Cloak $release ($build) — Release Checksums
# Verify DMG:        shasum -a 256 -c SHA256SUMS.txt --ignore-missing
# Verify installed:  shasum -a 256 "/Applications/Cloak.app/Contents/MacOS/RegentsCloak"
# Verify signature:  codesign -dvv --strict "/Applications/Cloak.app"
# Verify notarized:  spctl --assess --type execute -vv "/Applications/Cloak.app"
#
# Apple Developer ID Team: $team_id
# App Code Directory Hash (CDHash): $cdhash
# Installed App Binary SHA-256: $app_bin_sha256  Cloak.app/Contents/MacOS/RegentsCloak
$dmg_sha256  Regents-Cloak-$tag.dmg
$dmg_sha256  Regents-Cloak.dmg
EOF
for delta in "$out"/*.delta; do
	[ -f "$delta" ] || continue
	delta_sha256=$(shasum -a 256 "$delta" | awk '{print $1}')
	printf '%s  %s\n' "$delta_sha256" "$(basename "$delta")" >> "$out/SHA256SUMS.txt"
done
for pack in "$out"/Cloak-Runtime-*.tar.gz; do
	[ -f "$pack" ] || continue
	pack_sha256=$(shasum -a 256 "$pack" | awk '{print $1}')
	printf '%s  %s\n' "$pack_sha256" "$(basename "$pack")" >> "$out/SHA256SUMS.txt"
done

cat > "$out/checksums.json" <<EOF
{
  "tag": "$tag",
  "release": "$release",
  "build": "$build",
  "dmg_filename": "Regents-Cloak-$tag.dmg",
  "dmg_sha256": "$dmg_sha256",
  "app_binary_sha256": "$app_bin_sha256",
  "cdhash": "$cdhash",
  "cdhash_full": "$cdhash_full",
  "team_id": "$team_id"
}
EOF

if [ -n "$pq_key" ]; then
	keychain_pq=$(swift app/pq-release-sign.swift public-key | tr -d '[:space:]')
	if [ "$keychain_pq" != "$pq_key" ]; then
		echo "Keychain ML-DSA-65 public key does not match pq_release_public_key in app/release.json." >&2
		exit 1
	fi
	swift app/pq-release-sign.swift sign "$out/checksums.json" "$out/checksums.json.mldsa65.sig"
	swift app/pq-release-sign.swift verify "$out/checksums.json" "$out/checksums.json.mldsa65.sig" "$pq_key"
	swift app/pq-release-sign.swift sign "$out/SHA256SUMS.txt" "$out/SHA256SUMS.txt.mldsa65.sig"
	swift app/pq-release-sign.swift verify "$out/SHA256SUMS.txt" "$out/SHA256SUMS.txt.mldsa65.sig" "$pq_key"
elif [ "${CLOAK_ALLOW_UNSIGNED_PQ:-0}" != "1" ]; then
	echo "pq_release_public_key is not set in app/release.json. Run app/scripts/setup-pq-release-key.sh (or set CLOAK_ALLOW_UNSIGNED_PQ=1 for dry-runs)." >&2
	exit 1
fi

# Record the build only after every configured signing step has succeeded.
printf '%s\n' "$commit" > "$out/commit"
printf '%s\n' "$channel" > "$out/channel"
printf '%s\n' "$tag" > "$out/tag"

rm -rf "$work"

echo "$dmg"
echo "$out/appcast.xml"
echo "$out/SHA256SUMS.txt"
echo "$out/checksums.json"
[ -f "$out/checksums.json.mldsa65.sig" ] && echo "$out/checksums.json.mldsa65.sig"
[ -f "$out/SHA256SUMS.txt.mldsa65.sig" ] && echo "$out/SHA256SUMS.txt.mldsa65.sig"
echo "$out/tag"
