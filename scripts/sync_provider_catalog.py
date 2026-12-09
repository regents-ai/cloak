#!/usr/bin/env python3
"""Off-device CI generator & Ed25519 signer for reference/provider-catalog.v1.json.

Never bundled into Cloak desktop binaries (verified by scripts/verify_prod_exclusion.py).
Requires Python 3.10+; signing uses optional `cryptography` in CI with an offline Ed25519 key.
"""
import argparse, base64, json, pathlib, sys, urllib.request
from datetime import datetime, timezone

DOMAIN = b"regents-cloak-catalog-v1\n"
ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_CATALOG = ROOT / "reference" / "provider-catalog.v1.json"

def canonical_bytes(obj: dict) -> bytes:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")

def fetch_json(url: str, headers: dict[str, str]) -> dict:
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=20) as resp:
        return json.loads(resp.read().decode("utf-8"))

def main() -> int:
    ap = argparse.ArgumentParser(description="Validate, optionally sync, and Ed25519-sign provider-catalog.v1.json")
    ap.add_argument("--catalog", type=pathlib.Path, default=DEFAULT_CATALOG)
    ap.add_argument("--sign-key-pem", type=pathlib.Path, default=None)
    ap.add_argument("--sig-out", type=pathlib.Path, default=None)
    ap.add_argument("--revision", default=None)
    ap.add_argument("--fetch-prime-models", action="store_true")
    args = ap.parse_args()

    data = json.loads(args.catalog.read_text(encoding="utf-8"))
    if data.get("schemaVersion") != 1 or not data.get("providers"):
        print("ERROR: invalid catalog schemaVersion or empty providers", file=sys.stderr)
        return 1
    if args.revision:
        data["catalogRevision"] = args.revision
        data["generatedAt"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    if args.fetch_prime_models:
        live = fetch_json("https://api.pinference.ai/api/v1/models", {"Accept": "application/json"})
        print(f"Fetched {len(live.get('data', []))} live Prime Inference models")

    payload = canonical_bytes(data)
    if args.sign_key_pem:
        from cryptography.hazmat.primitives.serialization import load_pem_private_key
        key = load_pem_private_key(args.sign_key_pem.read_bytes(), password=None)
        sig = base64.b64encode(key.sign(DOMAIN + payload)).decode("ascii")
        out = args.sig_out or args.catalog.with_suffix(".sig")
        out.write_text(sig + "\n", encoding="utf-8")
        print(f"CATALOG_SIGNED {args.catalog.name} rev={data['catalogRevision']} sig={out}")
    else:
        print(f"CATALOG_VALID {args.catalog.name} rev={data['catalogRevision']} providers={len(data['providers'])} models={len(data.get('models', []))}")
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
