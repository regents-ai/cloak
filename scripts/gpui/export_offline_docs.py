#!/usr/bin/env python3
"""Build both offline indexes from the pinned public guide and desktop pages.

Run with --regents-root PATH to refresh the public pages from a Regents Git checkout.
Use --supplement-only after editing the two desktop pages under docs/offline/pages.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OFFLINE_DIR = ROOT / "docs/offline"
PAGES_DIR = OFFLINE_DIR / "pages"
REGENTS_COMMIT = "72717edf9e036f24652cf19227aa1bd55c827acc"
VERSION = "0.11.5"
TOKEN_VALUES = {
    "{{origin}}": "https://regents.sh",
    "{{cloak_docs_release}}": VERSION,
    "{{cloak_version}}": VERSION,
    "{{cloak_tag}}": f"v{VERSION}",
    "{{cloak_dmg_filename}}": f"Regents-Cloak-{VERSION}.dmg",
    "{{cloak_release_url}}": f"https://github.com/regents-ai/cloak/releases/tag/v{VERSION}",
    "{{cloak_sums_url}}": f"https://github.com/regents-ai/cloak/releases/download/v{VERSION}/SHA256SUMS.txt",
}

SUPPLEMENTS = {
    "desktop-workflow": "Work offline, review file changes and recover a saved conversation.",
    "legacy": "Bring in earlier chats from an encrypted installation or a readable export.",
}
ALIASES = {
    "cloak/settings/security": ["turn off cloud", "local only", "offline mode", "strict offline"],
    "cloak/chat": ["delete a conversation", "saved chats", "history"],
    "cloak/desktop-workflow": [
        "turn off cloud", "where did my files go", "my changes disappeared",
        "linux checks unavailable", "delete a conversation", "ask vs agent",
        "onefold", "offline pack transfer", "waiting question", "recover partial reply",
        "context", "pins only", "switch model", "find earlier messages", "fork from here",
    ],
    "cloak/legacy": [
        "import chats", "earlier chats", "legacy chat history", "old conversations",
        "chat-history.sqlite3", "training trace", "chatml", "sharegpt", "locked history",
        "resume import", "missing drafts", "upgrade", "import history",
    ],
}


def slugify_heading(text: str) -> str:
    explicit = re.search(r"\{#([a-z0-9-]+)\}\s*$", text)
    if explicit:
        return explicit.group(1)
    cleaned = re.sub(r"[^a-z0-9\s-]", "", text.lower()).strip()
    return re.sub(r"[\s-]+", "-", cleaned) or "section"


def parse_pages_ex(txt: str) -> list[dict[str, str]]:
    m_start = re.search(r'id:\s*"cloak",', txt)
    if not m_start:
        raise RuntimeError("Could not locate Cloak product entry in pages.ex")
    m_end = re.search(r'id:\s*"techtree",', txt[m_start.start() :])
    block = txt[m_start.start() : m_start.start() + m_end.start()] if m_end else txt[m_start.start() :]

    entries: list[dict[str, str]] = []
    current_group = "Start"
    group_iter = list(re.finditer(r'\{"([^"]+)",\s*\[', block))
    entry_pat = re.compile(
        r'%\{\s*key:\s*"([^"]+)",\s*name:\s*"([^"]+)",(?:.*?description:\s*(?:"([^"]+)"|\n\s*"([^"]+)"))?.*?source:\s*\{:cloak_file,\s*"([^"]+)"\}',
        re.DOTALL,
    )
    for m in entry_pat.finditer(block):
        pos = m.start()
        for gm in group_iter:
            if gm.start() < pos:
                current_group = gm.group(1)
            else:
                break
        key, name, d1, d2, file_rel = m.groups()
        desc = (d1 or d2 or "").strip()
        entries.append(
            {
                "key": key,
                "group": current_group,
                "name": name,
                "description": desc,
                "file": file_rel,
                "path": f"/docs/{key}",
            }
        )
    return entries


def fill_tokens(markdown: str) -> str:
    # The desktop reader displays the running build in the article header.
    out = re.sub(r"^> \*\*Updated for Cloak [^\n]*\*\*\n\n", "", markdown, flags=re.M)
    for tok, val in TOKEN_VALUES.items():
        out = out.replace(tok, val)
    # Remove any accidental public-facing jargon if ever present
    out = re.sub(r"\bfail[- ]closed\b", "automatic blocking", out, flags=re.IGNORECASE)
    return out


def extract_headings(markdown: str) -> list[dict[str, str]]:
    headings: list[dict[str, str]] = []
    in_fence = False
    for line in markdown.splitlines():
        if line.strip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        m = re.match(r"^(#{1,3})\s+(.+)$", line)
        if m:
            raw = m.group(2).strip()
            anchor = slugify_heading(raw)
            title = re.sub(r"\s*\{#[a-z0-9-]+\}\s*$", "", raw).strip()
            headings.append({"anchor": anchor, "title": title})
    return headings


def plain_excerpt(markdown: str, limit: int = 1200) -> str:
    lines: list[str] = []
    in_fence = False
    for line in markdown.splitlines():
        if line.strip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        clean = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", line)
        clean = re.sub(r"[#>*`_|]", " ", clean)
        clean = re.sub(r"\s+", " ", clean).strip()
        if clean:
            lines.append(clean)
    joined = " ".join(lines)
    return joined[:limit]


def public_pages(root: Path) -> list[dict[str, str]]:
    def source(name: str) -> str:
        return subprocess.check_output(
            ["git", "-C", str(root), "show", f"{REGENTS_COMMIT}:platform/{name}"],
            encoding="utf-8",
        )

    pages = parse_pages_ex(source("lib/regents_web/docs/pages.ex"))
    if len(pages) != 51:
        raise RuntimeError(f"Expected 51 Cloak pages in pages.ex, parsed {len(pages)}")
    for page in pages:
        body = source(f"priv/public/docs/cloak/{page['file']}.md")
        page["text"] = f"# {page['name']}\n\n{page['description']}\n\n" + fill_tokens(body).lstrip()
    return pages


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--regents-root", type=Path, help="Checkout containing the pinned public guide")
    mode.add_argument("--supplement-only", action="store_true", help="Refresh desktop pages and search data")
    args = parser.parse_args()

    manifest_path = OFFLINE_DIR / "manifest.json"
    if args.supplement_only:
        old = json.loads(manifest_path.read_text(encoding="utf-8"))
        source_commit = old["sourceCommit"]
        pages = [p for p in old["pages"] if not p["supplement"]]
    else:
        source_commit = REGENTS_COMMIT
        pages = []
        for page in public_pages(args.regents_root):
            path = PAGES_DIR / f"{page['file']}.md"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(page["text"].encode("utf-8"))
            pages.append({
                "key": page["key"], "group": page["group"], "title": page["name"],
                "description": page["description"], "path": page["path"],
                "canonicalUrl": f"https://regents.sh{page['path']}",
                "relativeFile": path.relative_to(OFFLINE_DIR).as_posix(),
                "sourceCommit": source_commit, "language": "en",
                "applicableVersion": VERSION, "supplement": False,
            })

    canonical_count = len(pages)
    for slug, description in SUPPLEMENTS.items():
        key = f"cloak/{slug}"
        pages.append({
            "key": key, "group": "Start", "title": "", "description": description,
            "path": f"/docs/{key}", "canonicalUrl": f"/docs/{key}",
            "relativeFile": f"pages/{slug}.md", "sourceCommit": "desktop-supplement",
            "language": "en", "applicableVersion": "GPUI", "supplement": True,
        })

    # Each page supplies both its display headings and the matching search entry.
    entries = []
    for p in pages:
        data = (OFFLINE_DIR / p["relativeFile"]).read_bytes()
        body = data.decode("utf-8")
        p["sha256"] = hashlib.sha256(data).hexdigest()
        slug = Path(p["relativeFile"]).relative_to("pages").with_suffix("").as_posix()
        p["aliases"] = [p["path"], p["key"], slug, *ALIASES.get(p["key"], [])]
        p["headings"] = extract_headings(body)
        if p["supplement"]:
            p["title"] = p["headings"][0]["title"]
        entries.append({
            **{key: p[key] for key in ("key", "group", "title", "path", "aliases")},
            "headings": [h["title"] for h in p["headings"]],
            "bodyExcerpt": plain_excerpt(body, limit=3000 if p["supplement"] else 1200),
        })

    manifest: dict[str, Any] = {
        "schema": "cloak.offline-guide.manifest.v1", "sourceRepo": "regents-ai/regents",
        "sourceCommit": source_commit, "pageCount": len(pages),
        "canonicalPageCount": canonical_count, "supplementPageCount": len(SUPPLEMENTS),
        "pages": pages,
    }
    index = {
        "schema": "cloak.offline-guide.search-index.v1",
        "pageCount": len(entries), "entries": entries,
    }
    for path, value in [(OFFLINE_DIR / "search-index.json", index), (manifest_path, manifest)]:
        path.write_bytes((json.dumps(value, indent=2) + "\n").encode("utf-8"))
    print(f"EXPORT_OFFLINE_DOCS_OK: {len(pages)} pages ({canonical_count} public, {len(SUPPLEMENTS)} desktop)")


if __name__ == "__main__":
    main()
