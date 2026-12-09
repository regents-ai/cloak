#!/usr/bin/env bash
# Interactive wizard: provisions FIPS 204 ML-DSA-65 release signing key in Keychain & pins public key in app/release.json.
set -euo pipefail
cd "$(dirname "$0")/../.."
stage() { printf '\n▸ Stage %s/4 · %s\n' "$1" "$2"; }
confirm() { local a=""; printf '  ? %s [y/N] ' "$1"; read -r a || true; [[ "$a" =~ ^[Yy] ]]; }

printf '\n  Regents Cloak · ML-DSA-65 Release Key Setup (4 stages)\n  Press Enter to start... '; read -r _ || true

stage 1 "Check macOS Keychain & app/release.json"
existing_pub=$(plutil -extract pq_release_public_key raw app/release.json 2>/dev/null || true)
if security find-generic-password -s sh.regents.cloak.pq-release-key -a cloak-mldsa65 >/dev/null 2>&1; then
  echo "  ✓ Keychain already contains sh.regents.cloak.pq-release-key (cloak-mldsa65)."
  pub_b64=$(swift app/pq-release-sign.swift public-key)
else
  [[ -n "$existing_pub" ]] && echo "  ⚠ app/release.json has pq_release_public_key but Keychain item is missing!"
  confirm "Generate a new FIPS 204 ML-DSA-65 signing key in login Keychain?" || exit 1
  pub_b64=$(swift app/pq-release-sign.swift keygen | awk 'NF{line=$0} END{print line}')
fi
pub_fp=$(printf '%s' "$pub_b64" | base64 -d | shasum -a 256 | awk '{print $1}')
echo "  ✓ Public key SHA-256 fingerprint: $pub_fp"

stage 2 "Verify offline backup of the Keychain signing seed"
echo "  • Open Keychain Access -> login -> sh.regents.cloak.pq-release-key (cloak-mldsa65) and back up the 32-byte seed offline."
confirm "Confirmed offline backup of this Keychain item?" || exit 1

stage 3 "Pin pq_release_public_key in app/release.json"
if [[ "$existing_pub" != "$pub_b64" ]]; then
  confirm "Write pq_release_public_key into app/release.json?" || exit 1
  python3 -c 'import json,pathlib,sys; p=pathlib.Path("app/release.json"); d=json.loads(p.read_text()); d["pq_release_public_key"]=sys.argv[1].strip(); p.write_text(json.dumps(d,indent=2)+"\n")' "$pub_b64"
  echo "  ✓ Updated app/release.json"
else
  echo "  ✓ app/release.json already matches this public key."
fi

stage 4 "Round-trip sign & verify smoke check"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
printf '{"probe":"regents-cloak-mldsa65"}\n' > "$tmp/p.json"
swift app/pq-release-sign.swift sign "$tmp/p.json" "$tmp/p.sig" >/dev/null
swift app/pq-release-sign.swift verify "$tmp/p.json" "$tmp/p.sig" "$pub_b64"
echo "  ✓ Ready. Next: git diff app/release.json -> commit -> cut release with app/release.sh"
