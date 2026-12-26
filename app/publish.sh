#!/bin/sh
# Publishes what app/release.sh left in app/build/release/ directly to
# regents-ai/cloak Releases, tagging the exact source commit (`HEAD`) that
# produced the build. Attaches the signed/notarized disk images (versioned and
# unversioned Regents-Cloak.dmg for /releases/latest/download/), the Sparkle
# appcast.xml, SHA256SUMS.txt, and checksums.json atomically to the release
# with no auto-commits to main. Only stable releases update Homebrew.
#
# Needs `gh` signed in with write access to regents-ai/cloak and
# regents-ai/homebrew-tap, and HEAD already pushed to origin/main.
set -eu
cd "$(dirname "$0")/.."

repo=regents-ai/cloak
out=app/build/release
tag=$(cat "$out/tag")
commit=$(cat "$out/commit")
channel=$(cat "$out/channel")
if [ "$commit" != "$(git rev-parse HEAD)" ] || [ -n "$(git status --porcelain)" ]; then
	echo "Publish from the clean checkout used to build $tag ($commit)." >&2
	exit 1
fi
case "$channel" in
beta) title="Beta" ;;
stable) title="Stable" ;;
*) echo "Unknown build channel: $channel" >&2; exit 1 ;;
esac
# The tag is <release>-<build>, and the build is a number with no hyphen.
release=${tag%-*}
build=${tag##*-}

ln -f "$out/Regents-Cloak-$tag.dmg" "$out/Regents-Cloak.dmg"

# Append release checksums and built-in macOS verification commands to the GitHub Release body.
dmg_sha256=$(plutil -extract dmg_sha256 raw "$out/checksums.json")
app_bin_sha256=$(plutil -extract app_binary_sha256 raw "$out/checksums.json")
cdhash=$(plutil -extract cdhash raw "$out/checksums.json")
team_id=$(plutil -extract team_id raw "$out/checksums.json")
notes_out="$out/release-notes-with-checksums.md"
{
	cat app/release-notes.md
	cat <<EOF

---

## Checksums & Verification

Use the checksums for this build. In **Settings → Status & Proofs**, compare **Fingerprint** with the app binary SHA-256 and **Apple Signature** with the CDHash.

- **DMG (\`Regents-Cloak-$tag.dmg\` / \`Regents-Cloak.dmg\`) SHA-256:**
  \`$dmg_sha256\`
- **Installed App Binary (\`Cloak.app/Contents/MacOS/cloak-desktop\`) SHA-256:**
  \`$app_bin_sha256\`
- **Apple Code Signature \`CDHash\`:** \`$cdhash\` (Team \`$team_id\`)

Verify independently using macOS built-in tools in Terminal:

\`\`\`sh
# 1. Verify downloaded DMG before opening
shasum -a 256 ~/Downloads/Regents-Cloak-$tag.dmg
codesign --verify --strict --verbose=2 ~/Downloads/Regents-Cloak-$tag.dmg
codesign -dvv ~/Downloads/Regents-Cloak-$tag.dmg
spctl --assess --type open --context context:primary-signature -vv ~/Downloads/Regents-Cloak-$tag.dmg

# 2. Verify installed app binary after dragging to Applications
shasum -a 256 "/Applications/Cloak.app/Contents/MacOS/cloak-desktop"

# 3. Verify Apple Developer ID signature & CDHash (Team $team_id)
codesign --verify --deep --strict --verbose=2 "/Applications/Cloak.app"
codesign -dvv "/Applications/Cloak.app"

# 4. Verify Apple Notarization & Gatekeeper
spctl --assess --type execute -vv "/Applications/Cloak.app"
EOF
	if [ -f "$out/checksums.json.mldsa65.sig" ]; then
		cat <<EOF
# 5. Verify the additional ML-DSA-65 checksum signature
"/Applications/Cloak.app/Contents/MacOS/cloak" verify-release --checksums ~/Downloads/checksums.json --signature ~/Downloads/checksums.json.mldsa65.sig --dmg ~/Downloads/Regents-Cloak-$tag.dmg
EOF
	fi
	echo '```'
} > "$notes_out"

set -- \
	"$out/Regents-Cloak-$tag.dmg" \
	"$out/Regents-Cloak.dmg" \
	"$out/appcast.xml" \
	"$out/SHA256SUMS.txt" \
	"$out/checksums.json"
pq_key=$(plutil -extract pq_release_public_key raw app/release.json 2>/dev/null || true)
if [ -n "$pq_key" ]; then
	for pq_base in "$out/checksums.json" "$out/SHA256SUMS.txt"; do
		pq_sig="$pq_base.mldsa65.sig"
		if [ ! -f "$pq_sig" ]; then
			echo "Missing required ML-DSA-65 sidecar: $pq_sig (pq_release_public_key is set in app/release.json)." >&2
			exit 1
		fi
		app/scripts/pq-release-sign.sh verify "$pq_base" "$pq_sig" "$pq_key"
		set -- "$@" "$pq_sig"
	done
elif [ "${CLOAK_ALLOW_UNSIGNED_PQ:-0}" != "1" ]; then
	echo "pq_release_public_key is not set in app/release.json. Refusing to publish unsigned PQ release (set CLOAK_ALLOW_UNSIGNED_PQ=1 only for dry-runs)." >&2
	exit 1
fi
for delta in "$out"/*.delta; do
	[ -f "$delta" ] && set -- "$@" "$delta"
done
for pack in "$out"/Cloak-Runtime-*.tar.gz; do
	[ -f "$pack" ] && set -- "$@" "$pack"
done

if [ "$channel" = beta ]; then
	set -- --prerelease --latest=false "$@"
fi
gh release create "$tag" "$@" \
	--repo "$repo" \
	--target "$commit" \
	--title "Regents Cloak $release $title ($build)" --notes-file "$notes_out"

if [ "$channel" = beta ]; then
	# Offer the beta only after its versioned assets are available.
	curl --fail --silent --show-error --location "https://github.com/$repo/releases/download/$tag/appcast.xml" -o "$out/published-appcast.xml"
	cmp "$out/appcast.xml" "$out/published-appcast.xml"
	cp "$out/appcast.xml" app/beta-appcast.xml
	echo "Beta $tag published. Review and push app/beta-appcast.xml to main to enable beta updates."
	exit 0
fi

feed=$(plutil -extract update_feed raw app/release.json)
tries=0
until curl --silent --fail --location "$feed" | grep -qF "/releases/download/$tag/"; do
	tries=$((tries + 1))
	if [ "$tries" -ge 20 ]; then
		echo "$feed still does not name $tag after ten minutes." >&2
		exit 1
	fi
	sleep 10
done

if ! app/update-homebrew-tap.sh --tag "$tag" --sha256 "$dmg_sha256"; then
	echo "GitHub release $tag is live, but updating regents-ai/homebrew-tap failed." >&2
	echo "Retry once fixed: app/update-homebrew-tap.sh --tag $tag --sha256 $dmg_sha256" >&2
	exit 1
fi

# Also promote the Stable release into app/beta-appcast.xml so Beta channel
# users never stay stranded on an older Beta build behind a newer Stable cut.
python3 scripts/sync_beta_appcast.py "$out/appcast.xml" app/beta-appcast.xml

echo "Published $tag on $repo (commit ${commit}); $feed and regents-ai/homebrew-tap name it."
echo "Next: push updated app/beta-appcast.xml to main so Beta users also receive $tag, and sync regents /changelog/cloak + /docs/cloak."
