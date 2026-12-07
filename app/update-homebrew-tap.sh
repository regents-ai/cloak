#!/bin/sh
# Updates Casks/regents-cloak.rb in regents-ai/homebrew-tap to match a
# published Regents Cloak macOS GitHub Release.
#
# Called automatically by app/publish.sh after the GitHub Release and Sparkle
# appcast are live. Can also be run standalone for recovery or backfill:
#
#   app/update-homebrew-tap.sh                       # reads app/build/release/checksums.json
#   app/update-homebrew-tap.sh --latest              # reads latest GitHub Release on regents-ai/cloak
#   app/update-homebrew-tap.sh --tag 0.7.2-451       # reads release 0.7.2-451 from GitHub Releases
#   app/update-homebrew-tap.sh --tag 0.7.2-451 --sha256 <64-hex>
#   app/update-homebrew-tap.sh --latest --dry-run    # validates & prints diff without pushing
#
# Needs `gh` signed in with push access to regents-ai/homebrew-tap.
set -eu
cd "$(dirname "$0")/.."

source_repo=${CLOAK_RELEASE_REPO:-regents-ai/cloak}
tap_repo=${HOMEBREW_TAP_REPO:-regents-ai/homebrew-tap}
cask_path=Casks/regents-cloak.rb
out=app/build/release

tag=""
dmg_sha256=""
use_latest=0
dry_run=0

usage() {
	cat >&2 <<'EOF'
usage: app/update-homebrew-tap.sh [--latest | --tag <release>-<build>] [--sha256 <64-hex>] [--dry-run] [--tap-repo <owner/repo>] [--source-repo <owner/repo>]
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
	--latest)
		use_latest=1
		shift
		;;
	--tag)
		[ $# -ge 2 ] || { usage; exit 2; }
		tag=$2
		shift 2
		;;
	--sha256)
		[ $# -ge 2 ] || { usage; exit 2; }
		dmg_sha256=$2
		shift 2
		;;
	--tap-repo)
		[ $# -ge 2 ] || { usage; exit 2; }
		tap_repo=$2
		shift 2
		;;
	--source-repo)
		[ $# -ge 2 ] || { usage; exit 2; }
		source_repo=$2
		shift 2
		;;
	--dry-run)
		dry_run=1
		shift
		;;
	-h|--help)
		usage
		exit 0
		;;
	*)
		echo "Unknown option: $1" >&2
		usage
		exit 2
		;;
	esac
done

if [ "$use_latest" -eq 1 ] && [ -n "$tag" ]; then
	echo "Pass either --latest or --tag, not both." >&2
	exit 2
fi

if [ "$use_latest" -eq 1 ]; then
	tag=$(gh api "repos/$source_repo/releases/latest" --jq '.tag_name')
elif [ -z "$tag" ]; then
	if [ ! -f "$out/checksums.json" ]; then
		echo "$out/checksums.json not found. Run app/release.sh first or pass --tag / --latest." >&2
		exit 1
	fi
	tag=$(plutil -extract tag raw "$out/checksums.json")
	if [ -f "$out/tag" ]; then
		file_tag=$(cat "$out/tag")
		if [ "$file_tag" != "$tag" ]; then
			echo "$out/tag ($file_tag) does not match $out/checksums.json ($tag)." >&2
			exit 1
		fi
	fi
	if [ -z "$dmg_sha256" ]; then
		dmg_sha256=$(plutil -extract dmg_sha256 raw "$out/checksums.json")
	fi
fi

# Strictly require macOS release tag format <release>-<build> (e.g. 0.7.2-451)
# so Windows/Linux prerelease tags can never overwrite the macOS cask.
if ! printf '%s\n' "$tag" | grep -Eq '^[0-9]+(\.[0-9]+)+-[0-9]+$'; then
	echo "Invalid macOS release tag '$tag' (expected <release>-<build>, e.g. 0.7.2-451)." >&2
	exit 1
fi

release=${tag%-*}
build=${tag##*-}
cask_version="$release,$build"
dmg_name="Regents-Cloak-$tag.dmg"
dmg_url="https://github.com/$source_repo/releases/download/$tag/$dmg_name"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/cloak-homebrew-tap.XXXXXX")
cleanup() {
	rm -f \
		"$tmp/release.json" \
		"$tmp/SHA256SUMS.txt" \
		"$tmp/cask_meta.json" \
		"$tmp/old.rb" \
		"$tmp/new.rb" \
		"$tmp/payload.json" \
		"$tmp/put_resp.json" \
		"$tmp/verify_meta.json" \
		"$tmp/verify.rb"
	rmdir "$tmp" 2>/dev/null || true
}
trap cleanup EXIT

# Fetch the published release metadata and verify the macOS DMG asset and checksum.
gh api "repos/$source_repo/releases/tags/$tag" > "$tmp/release.json"

has_sums=$(python3 - "$tmp/release.json" "$dmg_name" <<'PY'
import json, sys

rel = json.load(open(sys.argv[1], "r", encoding="utf-8"))
dmg_name = sys.argv[2]
if rel.get("draft"):
    sys.exit(f"Release {rel.get('tag_name')} is still a draft; refusing to update Homebrew tap.")
if rel.get("prerelease"):
    sys.exit(f"Release {rel.get('tag_name')} is marked prerelease; refusing to update stable Homebrew cask.")
assets = {a["name"]: a for a in rel.get("assets", [])}
if dmg_name not in assets:
    sys.exit(f"Release {rel.get('tag_name')} is missing expected asset {dmg_name}.")
print("1" if "SHA256SUMS.txt" in assets else "0")
PY
)

if [ "$has_sums" = "1" ]; then
	gh release download "$tag" -R "$source_repo" -p "SHA256SUMS.txt" -O "$tmp/SHA256SUMS.txt" >/dev/null
fi

dmg_sha256=$(python3 - "$tmp/release.json" "$dmg_name" "$dmg_sha256" "$tmp/SHA256SUMS.txt" <<'PY'
import json, os, re, sys

rel = json.load(open(sys.argv[1], "r", encoding="utf-8"))
dmg_name = sys.argv[2]
provided = sys.argv[3].strip().lower()
sums_path = sys.argv[4]

hex64 = re.compile(r"^[0-9a-f]{64}$")
candidates = {}

if provided:
    if not hex64.match(provided):
        sys.exit(f"Provided --sha256 is not a 64-char hex digest: {provided!r}")
    candidates["provided"] = provided

asset = next(a for a in rel.get("assets", []) if a["name"] == dmg_name)
digest = (asset.get("digest") or "").strip().lower()
if digest.startswith("sha256:"):
    api_sha = digest.split(":", 1)[1]
    if not hex64.match(api_sha):
        sys.exit(f"Unexpected GitHub asset digest format: {digest!r}")
    candidates["github_asset_digest"] = api_sha

if os.path.isfile(sums_path):
    for line in open(sums_path, "r", encoding="utf-8"):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) >= 2 and parts[1] == dmg_name:
            sums_sha = parts[0].lower()
            if not hex64.match(sums_sha):
                sys.exit(f"Malformed SHA-256 in SHA256SUMS.txt: {line!r}")
            candidates["SHA256SUMS.txt"] = sums_sha
            break

if not candidates:
    sys.exit(
        f"Could not determine SHA-256 for {dmg_name} (no --sha256, GitHub digest, or SHA256SUMS.txt entry)."
    )

unique = set(candidates.values())
if len(unique) != 1:
    details = ", ".join(f"{k}={v}" for k, v in candidates.items())
    sys.exit(f"SHA-256 mismatch for {dmg_name}: {details}")

print(next(iter(unique)))
PY
)

# Confirm the download URL is live over HTTPS before pointing Homebrew at it.
tries=0
until curl --head --silent --fail --location "$dmg_url" >/dev/null 2>&1; do
	tries=$((tries + 1))
	if [ "$tries" -ge 6 ]; then
		echo "DMG URL is not reachable: $dmg_url" >&2
		exit 1
	fi
	sleep 5
done

# Fetch current Casks/regents-cloak.rb from regents-ai/homebrew-tap.
gh api "repos/$tap_repo/contents/$cask_path" > "$tmp/cask_meta.json"

blob_sha=$(python3 - "$tmp/cask_meta.json" "$tmp/old.rb" "$tmp/new.rb" "$cask_version" "$dmg_sha256" <<'PY'
import base64, json, re, sys

meta = json.load(open(sys.argv[1], "r", encoding="utf-8"))
old_path, new_path, cask_version, sha256 = sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]

old_text = base64.b64decode(meta["content"]).decode("utf-8")
open(old_path, "w", encoding="utf-8").write(old_text)

new_text, v_count = re.subn(
    r'^(\s*version\s+)"[^"]+"(\s*)$',
    rf'\1"{cask_version}"\2',
    old_text,
    flags=re.MULTILINE,
)
if v_count != 1:
    sys.exit(f"Expected exactly 1 version line in Casks/regents-cloak.rb, found {v_count}.")

new_text, s_count = re.subn(
    r'^(\s*sha256\s+)"[^"]+"(\s*)$',
    rf'\1"{sha256}"\2',
    new_text,
    flags=re.MULTILINE,
)
if s_count != 1:
    sys.exit(f"Expected exactly 1 sha256 line in Casks/regents-cloak.rb, found {s_count}.")

open(new_path, "w", encoding="utf-8").write(new_text)
print(meta["sha"])
PY
)

ruby -c "$tmp/new.rb" >/dev/null

if cmp -s "$tmp/old.rb" "$tmp/new.rb"; then
	echo "$tap_repo:$cask_path is already at $cask_version ($dmg_sha256)."
	exit 0
fi

if [ "$dry_run" -eq 1 ]; then
	diff -u "$tmp/old.rb" "$tmp/new.rb" || true
	echo "Dry run OK: $tap_repo:$cask_path would update to $cask_version ($dmg_sha256)."
	exit 0
fi

python3 - "$tmp/new.rb" "$blob_sha" "$release" "$build" "$tmp/payload.json" <<'PY'
import base64, json, sys

new_bytes = open(sys.argv[1], "rb").read()
blob_sha, release, build, out_path = sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
payload = {
    "message": f"Update Regents Cloak cask to {release} ({build})",
    "content": base64.b64encode(new_bytes).decode("ascii"),
    "sha": blob_sha,
    "branch": "main",
}
open(out_path, "w", encoding="utf-8").write(json.dumps(payload))
PY

gh api --method PUT "repos/$tap_repo/contents/$cask_path" --input "$tmp/payload.json" > "$tmp/put_resp.json"

commit_sha=$(python3 - "$tmp/put_resp.json" <<'PY'
import json, sys
resp = json.load(open(sys.argv[1], "r", encoding="utf-8"))
print(resp["commit"]["sha"][:7])
PY
)

# Read back the live cask from GitHub to confirm the committed bytes match exactly.
gh api "repos/$tap_repo/contents/$cask_path" > "$tmp/verify_meta.json"
python3 - "$tmp/verify_meta.json" "$tmp/verify.rb" <<'PY'
import base64, json, sys
meta = json.load(open(sys.argv[1], "r", encoding="utf-8"))
open(sys.argv[2], "wb").write(base64.b64decode(meta["content"]))
PY
if ! cmp -s "$tmp/new.rb" "$tmp/verify.rb"; then
	echo "Verification failed: live $tap_repo:$cask_path does not match uploaded content." >&2
	exit 1
fi

echo "Updated $tap_repo ($commit_sha): regents-cloak -> $cask_version ($dmg_sha256)"
