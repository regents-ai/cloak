#!/usr/bin/env bash
# Cuts a signed, notarized macOS GPUI release (Beta or Stable) into desktop/build/release/:
#   - Builds & inside-out signs Cloak.app (sh.regents.cloak, cloak://) via build_macos_dev.sh --channel prod
#   - Enforces verify_prod_exclusion.py, --bundle-probe-json, and isolated --smoke-window-json
#   - Notarizes & staples Cloak.app and packs branded Regents-Cloak-<ver>-<build>.dmg
#   - Signs SHA256SUMS.txt + checksums.json with ML-DSA-65 and builds Sparkle appcast.xml
#   - Never overwrites /Applications/Cloak.app and never publishes to GitHub automatically.
#
# Usage:
#   ./desktop/scripts/release_macos_gpui.sh --beta [--version 0.12.0-beta.10] [--dry-run] [--no-notarize]
#   ./desktop/scripts/release_macos_gpui.sh --stable [--version 0.12.0] [--dry-run]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT"

CHANNEL="beta"
VERSION=""
DRY_RUN=0
NO_NOTARIZE=0
SKIP_APPCAST=0
OUT_DIR=""
RUNTIME_PACKS_MANIFEST="${CLOAK_RUNTIME_PACKS_MANIFEST:-$ROOT/desktop/packaging/runtime-packs-macos-arm64.json}"
NOTES_FILE="${CLOAK_RELEASE_NOTES_FILE:-$ROOT/desktop/release-notes.md}"

usage() {
  cat >&2 <<'EOF'
usage: desktop/scripts/release_macos_gpui.sh [--beta|--stable] [--version <ver>] [--out-dir <dir>] [--runtime-packs-manifest <json>] [--notes <md>] [--dry-run] [--no-notarize] [--skip-appcast]
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --beta) CHANNEL="beta" ;;
    --stable) CHANNEL="stable" ;;
    --version)
      shift
      [ "$#" -gt 0 ] || { echo "error: --version requires a value" >&2; exit 2; }
      VERSION="$1"
      ;;
    --out-dir)
      shift
      [ "$#" -gt 0 ] || { echo "error: --out-dir requires a directory" >&2; exit 2; }
      OUT_DIR="$1"
      ;;
    --runtime-packs-manifest)
      shift
      [ "$#" -gt 0 ] || { echo "error: --runtime-packs-manifest requires a path" >&2; exit 2; }
      RUNTIME_PACKS_MANIFEST="$1"
      ;;
    --notes)
      shift
      [ "$#" -gt 0 ] || { echo "error: --notes requires a path" >&2; exit 2; }
      NOTES_FILE="$1"
      ;;
    --dry-run)
      DRY_RUN=1
      NO_NOTARIZE=1
      SKIP_APPCAST=1
      ;;
    --no-notarize) NO_NOTARIZE=1 ;;
    --skip-appcast) SKIP_APPCAST=1 ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unrecognized argument '$1'" >&2
      usage
      exit 2
      ;;
  esac
  shift
done

if [ -z "$VERSION" ]; then
  VERSION=$([ "$CHANNEL" = "beta" ] && echo "0.12.0-beta.10" || echo "0.12.0")
fi

if [ "$DRY_RUN" -eq 0 ] && git status --porcelain | grep -qvx '?? app/.DS_Store'; then
  echo "error: a release must be cut from a clean git tree (pass --dry-run to test a dirty tree)." >&2
  git status --short >&2
  exit 1
fi

IDENTITY="${CLOAK_SIGN_IDENTITY:-$(plutil -extract identity raw app/release.json)}"
DOWNLOADS="https://github.com/regents-ai/cloak/releases/download"
PQ_KEY="$(plutil -extract pq_release_public_key raw app/release.json 2>/dev/null || true)"
COMMIT="$(git rev-parse HEAD)"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/cloak-gpui-release.XXXXXX")"
DMG_STAGE=""
DMG_VOL=""
cleanup() {
  if [ -n "$DMG_VOL" ] && [ -d "$DMG_VOL" ]; then
    diskutil eject "$DMG_VOL" >/dev/null 2>&1 || true
  fi
  [ -n "$DMG_STAGE" ] && rm -rf "$DMG_STAGE"
  rm -rf "$WORK"
}
trap cleanup EXIT

OUT="${OUT_DIR:-$ROOT/desktop/build/release}"
HISTORY="$ROOT/desktop/build/release-history"
mkdir -p "$OUT" "$HISTORY"

APP="$WORK/Cloak.app"
BUILD_ARGS=(
  --release
  --channel prod
  --version "$VERSION"
  --no-install
  --out-bundle "$APP"
  --with-wallet
)
if [ -n "$RUNTIME_PACKS_MANIFEST" ] && [ -f "$RUNTIME_PACKS_MANIFEST" ]; then
  BUILD_ARGS+=(--runtime-packs-manifest "$RUNTIME_PACKS_MANIFEST")
fi

echo "==> Building signed macOS GPUI Cloak.app (${VERSION}, channel=${CHANNEL})"
CLOAK_SIGN_IDENTITY="$IDENTITY" bash "$SCRIPT_DIR/build_macos_dev.sh" "${BUILD_ARGS[@]}"

RELEASE="$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")"
BUILD="$(plutil -extract CFBundleVersion raw "$APP/Contents/Info.plist")"
TAG="${RELEASE}-${BUILD}"

echo "==> Running isolated --smoke-window-json verification on Cloak.app"
SMOKE_DATA="$WORK/smoke-data"
mkdir -p "$SMOKE_DATA"
# Keep the disposable profile out of the signed app's live WidgetKit group.
SMOKE_JSON="$(CLOAK_DEV=1 CLOAK_DATA_DIR="$SMOKE_DATA" "$APP/Contents/MacOS/cloak-desktop" --smoke-window-json -)"
printf '%s\n' "$SMOKE_JSON"
python3 - "$SMOKE_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get("firstRenderEntryObserved") is True, f"smoke render failed: {d}"
assert d.get("cleanClose") is True, f"smoke close failed: {d}"
PY

notarize() {
  local target="$1"
  local label="${2:-single}"
  local plist="$WORK/notary-${label}.plist"
  xcrun notarytool submit "$target" --keychain-profile cloak-notary --wait --output-format plist > "$plist" || true
  local nid status
  nid="$(plutil -extract id raw "$plist" 2>/dev/null || true)"
  status="$(plutil -extract status raw "$plist" 2>/dev/null || echo Failed)"
  if [ "$status" != "Accepted" ]; then
    [ -n "$nid" ] && xcrun notarytool log "$nid" --keychain-profile cloak-notary >&2 || true
    echo "error: Apple notary service answered '$status' for $target." >&2
    exit 1
  fi
}

if [ "$NO_NOTARIZE" -eq 0 ]; then
  echo "==> Submitting Cloak.app to Apple notary service"
  ditto -c -k --keepParent "$APP" "$WORK/Cloak.zip"
  notarize "$WORK/Cloak.zip" app
  xcrun stapler staple "$APP"
  xcrun stapler validate "$APP"
else
  echo "==> Skipping Apple notarization (--no-notarize / --dry-run)"
fi

echo "==> Packing branded DMG Regents-Cloak-${TAG}.dmg"
DMG_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/cloak-gpui-dmg.XXXXXX")"
DMG_VOL="$DMG_STAGE/volume"
mkdir -p "$DMG_VOL"
APP_MB="$(du -sm "$APP" | cut -f1)"
diskutil image create blank --size "$((APP_MB + 80))m" --volumeName Cloak --fs APFS "$DMG_STAGE/image.dmg"
diskutil image attach --nobrowse --mountPoint "$DMG_VOL" "$DMG_STAGE/image.dmg"
ditto "$APP" "$DMG_VOL/Cloak.app"
ln -s /Applications "$DMG_VOL/Applications"
mkdir -p "$DMG_VOL/.background"
cp "$ROOT/app/install-window.tiff" "$DMG_VOL/.background/"
cp "$ROOT/desktop/packaging/assets/icons/AppIcon.icns" "$DMG_VOL/.VolumeIcon.icns"
xattr -wx com.apple.FinderInfo 0000000000000000040000000000000000000000000000000000000000000000 "$DMG_VOL"
PYTHONDONTWRITEBYTECODE=1 uv run "$ROOT/app/install-window.py" "$DMG_VOL"
diskutil eject "$DMG_VOL"
DMG_VOL=""

DMG="$OUT/Regents-Cloak-${TAG}.dmg"
rm -f "$DMG"
diskutil image create from --format UDZO "$DMG_STAGE/image.dmg" "$DMG"
rm -rf "$DMG_STAGE"
DMG_STAGE=""

if [ "$IDENTITY" = "-" ]; then
  codesign --force --sign - "$DMG"
else
  codesign --force -s "$IDENTITY" --timestamp "$DMG"
fi

if [ "$NO_NOTARIZE" -eq 0 ]; then
  echo "==> Notarizing and stapling DMG"
  notarize "$DMG" dmg
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
  spctl --assess --type open --context context:primary-signature -v "$DMG"
  spctl --assess --type execute -v "$APP"
fi

if [ "$SKIP_APPCAST" -eq 0 ]; then
  GEN_APPCAST="${CLOAK_GENERATE_APPCAST:-}"
  if [ -z "$GEN_APPCAST" ]; then
    for search_root in "${CLOAK_SPARKLE_ARTIFACTS_DIR:-}" "$ROOT/app/.build/artifacts" "$ROOT/../release-warm/app/.build/artifacts"; do
      [ -n "$search_root" ] && [ -d "$search_root" ] || continue
      GEN_APPCAST="$(find "$search_root" -type f -name generate_appcast -perm +111 2>/dev/null | head -n 1 || true)"
      [ -x "$GEN_APPCAST" ] && break
    done
  fi
  if [ ! -x "$GEN_APPCAST" ]; then
    echo "error: Sparkle generate_appcast not found (set CLOAK_GENERATE_APPCAST or pass --skip-appcast)." >&2
    exit 1
  fi
  mkdir -p "$WORK/appcast"
  APPCAST_ARGS=()
  if [ "$CHANNEL" = "beta" ]; then
    FEED="$(plutil -extract beta_update_feed raw app/release.json)"
    APPCAST_ARGS+=(--channel beta)
  else
    FEED="$(plutil -extract update_feed raw app/release.json)"
  fi
  CODE="$(curl --silent --show-error --location --output "$WORK/appcast/appcast.xml" --write-out '%{http_code}' "$FEED")"
  case "$CODE" in
    200) ;;
    404) rm -f "$WORK/appcast/appcast.xml" ;;
    *) echo "error: $FEED answered HTTP $CODE" >&2; exit 1 ;;
  esac
  ln -f "$DMG" "$WORK/appcast/$(basename "$DMG")"
  MAX_DELTAS="${CLOAK_MAX_DELTAS:-1}"
  [ -f "$NOTES_FILE" ] && cp "$NOTES_FILE" "$WORK/appcast/Regents-Cloak-${TAG}.txt"
  "$GEN_APPCAST" "${APPCAST_ARGS[@]}" --account cloak --embed-release-notes --maximum-versions 0 \
    --maximum-deltas "$MAX_DELTAS" --delta-compression "${CLOAK_DELTA_COMPRESSION:-lzfse}" --versions "$BUILD" \
    --full-release-notes-url "https://github.com/regents-ai/cloak/releases" \
    --link "https://regents.sh/cloak" \
    --download-url-prefix "$DOWNLOADS/$TAG/" "$WORK/appcast"
  python3 - "$WORK/appcast/appcast.xml" "$DOWNLOADS" <<'PY'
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
  cp "$WORK/appcast/appcast.xml" "$OUT/appcast.xml"
  PUBKEY="$(plutil -extract SUPublicEDKey raw "$APP/Contents/Info.plist")"
  swift - "$OUT/appcast.xml" "$DMG" "$DOWNLOADS/$TAG/$(basename "$DMG")" "$CHANNEL" "$PUBKEY" <<'SWIFT'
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
fi

DMG_SHA256="$(shasum -a 256 "$DMG" | awk '{print $1}')"
BIN_SHA256="$(shasum -a 256 "$APP/Contents/MacOS/cloak-desktop" | awk '{print $1}')"
CS_INFO="$(codesign -dvvv "$APP" 2>&1)"
CDHASH="$(printf '%s\n' "$CS_INFO" | awk -F= '/^CDHash=/{print $2; exit}')"
CDHASH_FULL="$(printf '%s\n' "$CS_INFO" | awk -F= '/^CandidateCDHashFull sha256=/{print $2; exit}')"
TEAM_ID="$(printf '%s\n' "$CS_INFO" | awk -F= '/^TeamIdentifier=/{print $2; exit}')"

cat > "$OUT/SHA256SUMS.txt" <<EOF
# Regents Cloak ${RELEASE} (${BUILD}) — macOS GPUI Release Checksums
# Verify DMG:        shasum -a 256 -c SHA256SUMS.txt --ignore-missing
# Verify installed:  shasum -a 256 "/Applications/Cloak.app/Contents/MacOS/cloak-desktop"
# Verify signature:  codesign -dvv --strict "/Applications/Cloak.app"
# Verify notarized:  spctl --assess --type execute -vv "/Applications/Cloak.app"
#
# Apple Developer ID Team: ${TEAM_ID}
# App Code Directory Hash (CDHash): ${CDHASH}
# Installed App Binary SHA-256: ${BIN_SHA256}  Cloak.app/Contents/MacOS/cloak-desktop
${DMG_SHA256}  Regents-Cloak-${TAG}.dmg
${DMG_SHA256}  Regents-Cloak.dmg
EOF

cat > "$OUT/checksums.json" <<EOF
{
  "tag": "${TAG}",
  "release": "${RELEASE}",
  "build": "${BUILD}",
  "shell": "gpui",
  "dmg_filename": "Regents-Cloak-${TAG}.dmg",
  "dmg_sha256": "${DMG_SHA256}",
  "app_binary_sha256": "${BIN_SHA256}",
  "cdhash": "${CDHASH}",
  "cdhash_full": "${CDHASH_FULL}",
  "team_id": "${TEAM_ID}"
}
EOF

if [ "$DRY_RUN" -eq 0 ] && [ -n "$PQ_KEY" ]; then
  KEYCHAIN_PQ="$(swift "$ROOT/app/pq-release-sign.swift" public-key | tr -d '[:space:]')"
  if [ "$KEYCHAIN_PQ" != "$PQ_KEY" ]; then
    echo "error: Keychain ML-DSA-65 public key does not match pq_release_public_key in app/release.json." >&2
    exit 1
  fi
  swift "$ROOT/app/pq-release-sign.swift" sign "$OUT/checksums.json" "$OUT/checksums.json.mldsa65.sig"
  swift "$ROOT/app/pq-release-sign.swift" verify "$OUT/checksums.json" "$OUT/checksums.json.mldsa65.sig" "$PQ_KEY"
  swift "$ROOT/app/pq-release-sign.swift" sign "$OUT/SHA256SUMS.txt" "$OUT/SHA256SUMS.txt.mldsa65.sig"
  swift "$ROOT/app/pq-release-sign.swift" verify "$OUT/SHA256SUMS.txt" "$OUT/SHA256SUMS.txt.mldsa65.sig" "$PQ_KEY"
elif [ "$DRY_RUN" -eq 0 ] && [ "${CLOAK_ALLOW_UNSIGNED_PQ:-0}" != "1" ]; then
  echo "error: pq_release_public_key is not set in app/release.json (set CLOAK_ALLOW_UNSIGNED_PQ=1 or use --dry-run)." >&2
  exit 1
fi

printf '%s\n' "$COMMIT" > "$OUT/commit"
printf '%s\n' "$CHANNEL" > "$OUT/channel"
printf '%s\n' "$TAG" > "$OUT/tag"

echo "==> GPUI macOS release artifacts ready (${TAG}, channel=${CHANNEL}, dry_run=${DRY_RUN}):"
ls -lh "$DMG" "$OUT/SHA256SUMS.txt" "$OUT/checksums.json"
