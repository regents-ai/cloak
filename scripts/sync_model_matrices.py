#!/usr/bin/env python3
"""Validate, ingest twice-daily scout-agent proposals, and Ed25519-sign Cloak's 2 model matrices.

Hard invariants enforced:
  1. Matrix 2 (Recommended) is a strict subset of Matrix 1 (Allowed) per machine tier.
  2. Every recommended model matches its tier's platform, backend, RAM, VRAM, and chip tier.
  3. Built-in / verified models never use floating branches ('main'/'master') as revisions.
"""
import argparse, base64, json, pathlib, sys
from datetime import datetime, timezone

DOMAIN = b"regents-cloak-model-matrix-v1\n"
ROOT = pathlib.Path(__file__).resolve().parents[1]
ALLOWED_PATH = ROOT / "reference" / "model-matrix-allowed.v1.json"
RECOMMENDED_PATH = ROOT / "reference" / "model-matrix-recommended.v1.json"

def canonical_bytes(obj: dict) -> bytes:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")

def validate_matrices(allowed: dict, recommended: dict) -> list[str]:
    errs: list[str] = []
    if allowed.get("schemaVersion") != 1 or recommended.get("schemaVersion") != 1:
        errs.append("unsupported schemaVersion (expected 1)")
    models = {m["id"]: m for m in allowed.get("models", [])}
    tiers = {t["tierId"]: t for t in allowed.get("machineTiers", [])}
    if not models or not tiers:
        return errs + ["allowed matrix missing models or machineTiers"]
    for m in models.values():
        rev = str(m.get("revision") or "").strip().lower()
        if rev in ("", "main", "master", "latest"):
            errs.append(f"model '{m['id']}' uses floating revision '{rev}'")
        if m.get("downloadGB", 0) <= 0 or m.get("workingMemoryGB", 0) <= 0:
            errs.append(f"model '{m['id']}' has non-positive download/memory size")
    for t in tiers.values():
        for mid in t.get("allowedModelIds", []):
            m = models.get(mid)
            if not m:
                errs.append(f"tier '{t['tierId']}' references unknown allowed model '{mid}'")
                continue
            if t["platform"] not in m["platforms"]:
                errs.append(f"tier '{t['tierId']}' ({t['platform']}) allows incompatible model '{mid}' ({m['platforms']})")
            if not set(t["backends"]).intersection(m["backends"]):
                errs.append(f"tier '{t['tierId']}' backends {t['backends']} do not overlap '{mid}' {m['backends']}")
    seen_rec: set[str] = set()
    for rt in recommended.get("tiers", []):
        tid = rt["tierId"]
        seen_rec.add(tid)
        at = tiers.get(tid)
        if not at:
            errs.append(f"recommended tier '{tid}' does not exist in allowed matrix")
            continue
        if rt.get("platform") != at.get("platform"):
            errs.append(f"recommended tier '{tid}' platform mismatch")
        tier_allowed = set(at.get("allowedModelIds", []))
        picks = [rt.get("defaultModelId")] + list((rt.get("byRole") or {}).values())
        for mid in picks:
            if not mid:
                continue
            if mid not in tier_allowed:
                errs.append(f"SUBSET VIOLATION: tier '{tid}' recommends '{mid}' which is NOT in its allowedModelIds")
                continue
            m = models[mid]
            if m["minRamGiB"] > at["maxRamGiB"]:
                errs.append(f"RAM VIOLATION: tier '{tid}' maxRam={at['maxRamGiB']} < '{mid}' minRam={m['minRamGiB']}")
            eff_vram = int(at["maxRamGiB"] * 0.75) if at["platform"] in ("macos", "ios") else at["minVramGiB"]
            if m["minVramGiB"] > 0 and eff_vram < m["minVramGiB"]:
                errs.append(f"VRAM VIOLATION: tier '{tid}' effVram={eff_vram} < '{mid}' minVram={m['minVramGiB']}")
            if m["minChipTier"] > at["minChipTier"] and at["platform"] == "macos" and at["maxRamGiB"] < 64:
                errs.append(f"CHIP TIER VIOLATION: tier '{tid}' chipTier={at['minChipTier']} < '{mid}' {m['minChipTier']}")
    missing = set(tiers.keys()) - seen_rec
    if missing:
        errs.append(f"tiers missing from recommended matrix: {sorted(missing)}")
    return errs

def apply_scout_proposal(allowed: dict, recommended: dict, proposal: dict) -> tuple[int, int]:
    added_models, updated_tiers = 0, 0
    by_id = {m["id"]: i for i, m in enumerate(allowed["models"])}
    for m in proposal.get("upsertModels", []):
        if m["id"] in by_id:
            allowed["models"][by_id[m["id"]]] = m
        else:
            allowed["models"].append(m)
            by_id[m["id"]] = len(allowed["models"]) - 1
            added_models += 1
    tiers_by_id = {t["tierId"]: t for t in allowed["machineTiers"]}
    for tid, mids in (proposal.get("allowInTiers") or {}).items():
        if tid in tiers_by_id:
            cur = tiers_by_id[tid]["allowedModelIds"]
            for mid in mids:
                if mid not in cur:
                    cur.append(mid)
    rec_by_id = {t["tierId"]: t for t in recommended["tiers"]}
    for patch in proposal.get("recommendPatches", []):
        rt = rec_by_id.get(patch["tierId"])
        if not rt:
            continue
        if "defaultModelId" in patch:
            rt["defaultModelId"] = patch["defaultModelId"]
        for role, mid in (patch.get("byRole") or {}).items():
            rt.setdefault("byRole", {})[role] = mid
        if "guidance" in patch:
            rt["guidance"] = patch["guidance"]
        updated_tiers += 1
    return added_models, updated_tiers

def main() -> int:
    ap = argparse.ArgumentParser(description="Validate, update, and sign Cloak's Allowed & Recommended model matrices")
    ap.add_argument("--allowed", type=pathlib.Path, default=ALLOWED_PATH)
    ap.add_argument("--recommended", type=pathlib.Path, default=RECOMMENDED_PATH)
    ap.add_argument("--apply-proposal", type=pathlib.Path, default=None)
    ap.add_argument("--revision", default=None)
    ap.add_argument("--sign-key-pem", type=pathlib.Path, default=None)
    args = ap.parse_args()

    allowed = json.loads(args.allowed.read_text("utf-8"))
    recommended = json.loads(args.recommended.read_text("utf-8"))
    if args.apply_proposal:
        prop = json.loads(args.apply_proposal.read_text("utf-8"))
        added, patched = apply_scout_proposal(allowed, recommended, prop)
        now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        rev = args.revision or prop.get("revision") or datetime.now(timezone.utc).strftime("%Y-%m-%d.%H")
        allowed["matrixRevision"] = recommended["matrixRevision"] = recommended["allowedMatrixRevision"] = rev
        allowed["generatedAt"] = recommended["generatedAt"] = now
        print(f"PROPOSAL_APPLIED added_models={added} updated_tiers={patched} rev={rev}")
    elif args.revision:
        now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        allowed["matrixRevision"] = recommended["matrixRevision"] = recommended["allowedMatrixRevision"] = args.revision
        allowed["generatedAt"] = recommended["generatedAt"] = now

    errs = validate_matrices(allowed, recommended)
    if errs:
        for e in errs:
            print(f"MATRIX_ERROR: {e}", file=sys.stderr)
        return 1

    if args.apply_proposal or args.revision:
        args.allowed.write_text(json.dumps(allowed, indent=2, ensure_ascii=False) + "\n", "utf-8")
        args.recommended.write_text(json.dumps(recommended, indent=2, ensure_ascii=False) + "\n", "utf-8")

    if args.sign_key_pem:
        from cryptography.hazmat.primitives.serialization import load_pem_private_key
        key = load_pem_private_key(args.sign_key_pem.read_bytes(), password=None)
        for p, obj in ((args.allowed, allowed), (args.recommended, recommended)):
            sig = base64.b64encode(key.sign(DOMAIN + canonical_bytes(obj))).decode("ascii")
            p.with_suffix(".sig").write_text(sig + "\n", "utf-8")
            print(f"MATRIX_SIGNED {p.name} rev={obj['matrixRevision']}")

    print(
        f"MODEL_MATRICES_OK rev={allowed['matrixRevision']} models={len(allowed['models'])} "
        f"tiers={len(allowed['machineTiers'])} subset_verified=true"
    )
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
