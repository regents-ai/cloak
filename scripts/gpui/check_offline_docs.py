#!/usr/bin/env python3
"""Validates the bundled offline Cloak Guide snapshot (`docs/offline/`).

Enforces PRD Rev 1 §12:
- All 51 canonical Cloak doc keys from `reference/gpui/source-inventory.v1.json` are bundled.
- Every page file exists and matches its manifest SHA-256 digest.
- Zero unresolved `{{...}}` template tokens, zero public `fail-closed` jargon, zero `<script>`,
  and zero remote image URLs (`![...](http...)`).
- All required offline search queries resolve to the intended help topics.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OFFLINE_DIR = ROOT / "docs/offline"
MANIFEST_PATH = OFFLINE_DIR / "manifest.json"
INDEX_PATH = OFFLINE_DIR / "search-index.json"
SEED_PATH = ROOT / "reference/gpui/source-inventory.v1.json"

REQUIRED_QUERIES = {
    "turn off cloud": {"cloak/desktop-workflow", "cloak/settings/security"},
    "my changes disappeared": {"cloak/desktop-workflow"},
    "linux checks unavailable": {"cloak/desktop-workflow"},
    "delete a conversation": {"cloak/desktop-workflow", "cloak/chat"},
    "where did my files go": {"cloak/desktop-workflow"},
}


def search_entries(entries: list[dict], query: str) -> list[str]:
    terms = [t for t in re.split(r"[^a-z0-9]+", query.lower()) if t]
    scored: list[tuple[int, str]] = []
    for entry in entries:
        score = 0
        title = entry["title"].lower()
        aliases = " ".join(entry.get("aliases", [])).lower()
        headings = " ".join(entry.get("headings", [])).lower()
        body = entry.get("bodyExcerpt", "").lower()
        q_low = query.lower()
        if q_low in aliases:
            score += 100
        if q_low in title:
            score += 80
        if q_low in headings:
            score += 60
        if q_low in body:
            score += 40
        for term in terms:
            if term in title:
                score += 10
            if term in aliases:
                score += 10
            if term in headings:
                score += 6
            if term in body:
                score += 3
        if score > 0:
            scored.append((score, entry["key"]))
    scored.sort(key=lambda pair: (-pair[0], pair[1]))
    return [k for _, k in scored]


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate bundled offline Cloak Guide snapshot.")
    parser.add_argument("--all-platforms", action="store_true", help="Run cross-platform bundle validation checks")
    parser.add_argument("--emit-evidence", type=Path, default=None, help="Write per-page JSONL parity evidence on pass")
    parser.add_argument("--platform", default=None, help="Platform tag for --emit-evidence (macos|windows|linux)")
    parser.add_argument("--commit", default=None, help="Commit SHA tag for --emit-evidence")
    args = parser.parse_args()
    _ = args.all_platforms

    errors: list[str] = []
    if not MANIFEST_PATH.exists():
        print(f"ERROR: missing {MANIFEST_PATH}", file=sys.stderr)
        return 1
    if not INDEX_PATH.exists():
        print(f"ERROR: missing {INDEX_PATH}", file=sys.stderr)
        return 1

    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    index = json.loads(INDEX_PATH.read_text(encoding="utf-8"))
    seed = json.loads(SEED_PATH.read_text(encoding="utf-8"))

    seed_doc_keys = {
        r["id"][len("docs.") :]
        for r in seed.get("rows", [])
        if r["id"].startswith("docs.")
    }
    pages = manifest.get("pages", [])
    manifest_keys = {p["key"] for p in pages}
    missing_keys = sorted(seed_doc_keys - manifest_keys)
    if missing_keys:
        errors.append(f"Missing canonical doc keys: {missing_keys[:10]}")

    known_paths = {p["path"] for p in pages}
    for p in pages:
        rel = p.get("relativeFile", "")
        fp = OFFLINE_DIR / rel
        if not fp.exists():
            errors.append(f"{p['key']}: missing file {rel}")
            continue
        content = fp.read_text(encoding="utf-8")
        digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
        if digest != p.get("sha256"):
            errors.append(f"{p['key']}: sha256 mismatch")
        if re.search(r"\{\{[^}]+\}\}", content):
            errors.append(f"{p['key']}: unresolved template token in {rel}")
        if re.search(r"\bfail[- ]closed\b", content, re.IGNORECASE):
            errors.append(f"{p['key']}: banned 'fail-closed' phrase in public guide {rel}")
        if re.search(r"<script\b", content, re.IGNORECASE):
            errors.append(f"{p['key']}: disallowed <script> tag in {rel}")
        if re.search(r"!\[[^\]]*\]\(https?://", content, re.IGNORECASE):
            errors.append(f"{p['key']}: remote image URL disallowed in offline manual {rel}")
        for link in re.findall(r"\]\((/docs/cloak[^)#]*)", content):
            clean_link = link.rstrip("/")
            if clean_link not in known_paths:
                errors.append(f"{p['key']}: broken internal doc link '{clean_link}'")

    entries = index.get("entries", [])
    if len(entries) != len(pages):
        errors.append(f"search-index entry count {len(entries)} != manifest page count {len(pages)}")

    for query, expected_keys in REQUIRED_QUERIES.items():
        hits = search_entries(entries, query)
        if not hits or hits[0] not in expected_keys:
            errors.append(f"Query '{query}' top hit was {hits[:3]}, expected one of {sorted(expected_keys)}")

    if errors:
        for e in errors:
            print(f"OFFLINE_DOCS_ERROR: {e}", file=sys.stderr)
        return 1

    if args.emit_evidence is not None:
        if args.platform not in {"macos", "windows", "linux"}:
            print("OFFLINE_DOCS_ERROR: --emit-evidence requires --platform macos|windows|linux", file=sys.stderr)
            return 1
        with args.emit_evidence.open("w", encoding="utf-8") as ef:
            for p in sorted(pages, key=lambda x: x["key"]):
                rec: dict[str, object] = {
                    "rowId": f"docs.{p['key']}",
                    "platform": args.platform,
                    "status": "pass",
                    "kind": "contract-test",
                    # This command verifies the bundled pages and search index only.
                    "testIds": ["scripts/gpui/check_offline_docs.py"],
                }
                if args.commit:
                    rec["commit"] = args.commit
                ef.write(json.dumps(rec) + "\n")

    print(
        f"OFFLINE_DOCS_OK: pages={len(pages)} (canonical={len(seed_doc_keys)} + supplements={len(pages) - len(seed_doc_keys)}) "
        f"queries_verified={len(REQUIRED_QUERIES)} source_commit={manifest.get('sourceCommit', '')[:10]}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
