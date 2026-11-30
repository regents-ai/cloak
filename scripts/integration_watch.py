#!/usr/bin/env python3
"""
Stage-1 automated upstream watcher for Cloak's INTEGRATIONS.md.

Read-only, zero external dependencies (Python 3 stdlib only).
Monitors four classes of primary sources so protocol/doc upgrades (such as NEAR E2EE v3
in docs.near.ai/cloud/guides/e2ee-chat-completions.md or nearai/inference-proxy/docs/e2ee.md)
are discovered automatically before a human stumbles across them:

  1. llms_txt        — /llms.txt page-index diffs (new or removed guide/API pages)
  2. sitemap         — /sitemap.xml <lastmod> diffs on filtered high-signal URL prefixes
  3. doc_md          — conditional ETag / Last-Modified + SHA-256 hash of critical protocol docs
  4. github_releases / github_commits — release tags or path-scoped commit SHAs

Persists cursors and dispositions in git-ignored `var/integration-review/state.json`
with strict separation of `fetched_cursor` vs `evaluated_cursor` per INTEGRATIONS.md.

Usage:
  python3 scripts/integration_watch.py                 # run Stage-1 check, print summary
  python3 scripts/integration_watch.py --json          # machine-readable report
  python3 scripts/integration_watch.py --mark-evaluated # advance evaluated_cursor after Stage-2 analysis
  python3 scripts/integration_watch.py --only near-ai  # check one integration
  python3 scripts/integration_watch.py --self-test     # verify all 4 INTEGRATIONS.md acceptance cases
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import tempfile
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable


REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_STATE_PATH = REPO_ROOT / "var" / "integration-review" / "state.json"
USER_AGENT = "Cloak-Integration-Watch/1.0 (+https://github.com/regents-ai/cloak)"


@dataclass(frozen=True)
class SourceSpec:
    id: str
    integration_id: str
    kind: str  # "llms_txt" | "sitemap" | "doc_md" | "github_releases" | "github_commits"
    url: str
    include_patterns: tuple[str, ...] = ()
    exclude_patterns: tuple[str, ...] = ()
    note: str = ""


# Curated high-signal primary sources mapped directly to INTEGRATIONS.md entries.
SOURCES: tuple[SourceSpec, ...] = (
    # --- NEAR AI Cloud and Gateway ---
    SourceSpec(
        id="near-ai:llms-txt",
        integration_id="near-ai",
        kind="llms_txt",
        url="https://docs.near.ai/llms.txt",
        include_patterns=(r"/cloud/", r"/api-reference/(attestation|chat|models)/"),
        exclude_patterns=(r"/api-reference/admin/",),
        note="NEAR docs index — catches new guides, endpoints, and deprecations",
    ),
    SourceSpec(
        id="near-ai:sitemap",
        integration_id="near-ai",
        kind="sitemap",
        url="https://docs.near.ai/sitemap.xml",
        include_patterns=(
            r"/cloud/guides/e2ee",
            r"/cloud/guides/direct-to-gateway",
            r"/cloud/guides/stateless-responses",
            r"/cloud/guides/prompt-caching",
            r"/cloud/verification",
            r"/cloud/models",
            r"/cloud/inference-sdk",
        ),
        note="NEAR docs sitemap <lastmod> for E2EE, verification, models, and SDK pages",
    ),
    SourceSpec(
        id="near-ai:e2ee-guide",
        integration_id="near-ai",
        kind="doc_md",
        url="https://docs.near.ai/cloud/guides/e2ee-chat-completions.md",
        note="Canonical NEAR E2EE chat completions guide (protocol version, headers, AAD)",
    ),
    SourceSpec(
        id="near-ai:proxy-e2ee-spec",
        integration_id="near-ai",
        kind="github_commits",
        url="https://api.github.com/repos/nearai/inference-proxy/commits?path=docs/e2ee.md&per_page=5",
        note="Wire protocol spec commits in nearai/inference-proxy (docs/e2ee.md)",
    ),
    SourceSpec(
        id="near-ai:sdk-releases",
        integration_id="near-ai",
        kind="github_releases",
        url="https://api.github.com/repos/nearai/inference-sdk/releases?per_page=5",
        note="nearai/inference-sdk releases",
    ),
    # --- Venice ---
    SourceSpec(
        id="venice:llms-txt",
        integration_id="venice",
        kind="llms_txt",
        url="https://docs.venice.ai/llms.txt",
        include_patterns=(r"privacy|model|x402|tee|e2ee|chat|completion|price|pricing|auth",),
        note="Venice docs index",
    ),
    SourceSpec(
        id="venice:sitemap",
        integration_id="venice",
        kind="sitemap",
        url="https://docs.venice.ai/sitemap.xml",
        include_patterns=(r"overview/privacy|models|api-reference/endpoint/chat|x402",),
        note="Venice docs sitemap <lastmod>",
    ),
    # --- Boundless ---
    SourceSpec(
        id="boundless:llms-txt",
        integration_id="boundless",
        kind="llms_txt",
        url="https://inference.boundless.network/llms.txt",
        note="Boundless docs index (MPP, API compatibility, models)",
    ),
    SourceSpec(
        id="boundless:sitemap",
        integration_id="boundless",
        kind="sitemap",
        url="https://inference.boundless.network/sitemap.xml",
        include_patterns=(r"/docs/",),
        note="Boundless docs sitemap <lastmod>",
    ),
    # --- zkAPI ---
    SourceSpec(
        id="zkapi:llms-txt",
        integration_id="zkapi",
        kind="llms_txt",
        url="https://zkapi.openanonymity.ai/llms.txt",
        note="zkAPI docs index",
    ),
    # --- Darkbloom ---
    SourceSpec(
        id="darkbloom:releases",
        integration_id="darkbloom",
        kind="github_releases",
        url="https://api.github.com/repos/Layr-Labs/d-inference/releases?per_page=5",
        note="Layr-Labs/d-inference releases",
    ),
    SourceSpec(
        id="darkbloom:desktop-control",
        integration_id="darkbloom",
        kind="github_commits",
        url="https://api.github.com/repos/Layr-Labs/d-inference/commits?path=docs/reference/desktop-control.md&per_page=5",
        note="Darkbloom desktop-control.md contract commits",
    ),
    # --- Local inference runtimes ---
    SourceSpec(
        id="local-engines:splash-releases",
        integration_id="local-inference-engines",
        kind="github_releases",
        url="https://api.github.com/repos/incoai/splash/releases?per_page=5",
        note="incoai/splash releases",
    ),
    SourceSpec(
        id="local-engines:tensorfold-releases",
        integration_id="local-inference-engines",
        kind="github_releases",
        url="https://api.github.com/repos/ashhart/TensorFold/releases?per_page=5",
        note="ashhart/TensorFold releases",
    ),
    SourceSpec(
        id="local-engines:vmlx-commits",
        integration_id="local-inference-engines",
        kind="github_commits",
        url="https://api.github.com/repos/osaurus-ai/vmlx-swift/commits?per_page=5",
        note="osaurus-ai/vmlx-swift commits (watch for JANGH2 regression fix)",
    ),
    SourceSpec(
        id="local-engines:mlx-serve-releases",
        integration_id="local-inference-engines",
        kind="github_releases",
        url="https://api.github.com/repos/ddalcu/mlx-serve/releases?per_page=5",
        note="ddalcu/mlx-serve releases",
    ),
    # --- Arc & Circle ---
    SourceSpec(
        id="arc-circle:arc-llms",
        integration_id="arc-circle",
        kind="llms_txt",
        url="https://docs.arc.io/llms.txt",
        include_patterns=(r"privacy|gas|usdc|cctp|gateway|x402|connect|mainnet",),
        note="Arc docs index (watch Arc Privacy Sector & USDC gas/events)",
    ),
    SourceSpec(
        id="arc-circle:circle-llms",
        integration_id="arc-circle",
        kind="llms_txt",
        url="https://developers.circle.com/llms.txt",
        include_patterns=(r"gateway|cctp|agent-stack|x402|nanopayment|supported-blockchains",),
        note="Circle developer docs index",
    ),
    # --- Tempo & Base ---
    SourceSpec(
        id="tempo:releases",
        integration_id="tempo",
        kind="github_releases",
        url="https://api.github.com/repos/tempoxyz/tempo/releases?per_page=5",
        note="tempoxyz/tempo releases",
    ),
    # --- Connected coding apps & utilities ---
    SourceSpec(
        id="connected-apps:claude-code-changelog",
        integration_id="connected-apps",
        kind="github_commits",
        url="https://api.github.com/repos/anthropics/claude-code/commits?path=CHANGELOG.md&per_page=5",
        note="Claude Code CHANGELOG.md commits",
    ),
    SourceSpec(
        id="connected-apps:opencode-llms",
        integration_id="connected-apps",
        kind="llms_txt",
        url="https://opencode.ai/llms.txt",
        include_patterns=(r"provider|model|mcp|acp|config",),
        note="OpenCode docs index",
    ),
    SourceSpec(
        id="connected-apps:zed-acp-llms",
        integration_id="connected-apps",
        kind="llms_txt",
        url="https://zed.dev/docs/llms.txt",
        include_patterns=(r"external-agents|acp|assistant|ai",),
        note="Zed docs index (ACP / external agents)",
    ),
    SourceSpec(
        id="firecrawl-local:llms-txt",
        integration_id="firecrawl-local",
        kind="llms_txt",
        url="https://docs.firecrawl.dev/llms.txt",
        include_patterns=(r"local|mcp|self-host|quickstart",),
        note="Firecrawl docs index",
    ),
    SourceSpec(
        id="privacy-detectors:newmean-pii",
        integration_id="privacy-detectors",
        kind="github_releases",
        url="https://api.github.com/repos/newmean-ai/pii/releases?per_page=5",
        note="newmean-ai/pii releases",
    ),
)


@dataclass
class HttpResult:
    status: int
    body: str = ""
    etag: str | None = None
    last_modified: str | None = None
    error: str | None = None


def default_http_fetch(url: str, etag: str | None, last_modified: str | None) -> HttpResult:
    headers = {"User-Agent": USER_AGENT, "Accept": "*/*"}
    if etag:
        headers["If-None-Match"] = etag
    if last_modified:
        headers["If-Modified-Since"] = last_modified
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token and url.startswith("https://api.github.com/"):
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            body = resp.read().decode("utf-8", errors="replace")
            return HttpResult(
                status=resp.status,
                body=body,
                etag=resp.headers.get("ETag"),
                last_modified=resp.headers.get("Last-Modified"),
            )
    except urllib.error.HTTPError as exc:
        if exc.code == 304:
            return HttpResult(status=304, etag=etag, last_modified=last_modified)
        return HttpResult(status=exc.code, error=f"HTTP {exc.code}: {exc.reason}")
    except Exception as exc:
        return HttpResult(status=0, error=str(exc))


def _matches_filters(text: str, include: tuple[str, ...], exclude: tuple[str, ...]) -> bool:
    if exclude and any(re.search(p, text, re.I) for p in exclude):
        return False
    if include and not any(re.search(p, text, re.I) for p in include):
        return False
    return True


def parse_source_snapshot(spec: SourceSpec, body: str) -> tuple[str, dict[str, Any]]:
    """Returns `(cursor, summary_payload)` normalized so harmless noise does not trigger false diffs."""
    if spec.kind == "llms_txt":
        lines = []
        for raw in body.splitlines():
            s = raw.strip()
            if not s or s.startswith(">"):
                continue
            if _matches_filters(s, spec.include_patterns, spec.exclude_patterns):
                lines.append(s)
        unique_sorted = sorted(set(lines))
        digest = hashlib.sha256("\n".join(unique_sorted).encode("utf-8")).hexdigest()[:16]
        return f"llms:{digest}", {"matched_lines": len(unique_sorted), "lines": unique_sorted}

    if spec.kind == "sitemap":
        entries: dict[str, str] = {}
        for m in re.finditer(
            r"<url>\s*<loc>([^<]+)</loc>\s*(?:<lastmod>([^<]+)</lastmod>)?", body, flags=re.S
        ):
            loc = m.group(1).strip()
            lastmod = (m.group(2) or "").strip()
            if _matches_filters(loc, spec.include_patterns, spec.exclude_patterns):
                entries[loc] = lastmod
        canonical = "\n".join(f"{k}|{entries[k]}" for k in sorted(entries))
        digest = hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:16]
        return f"sitemap:{digest}", {"pages": entries}

    if spec.kind == "doc_md":
        normalized = "\n".join(line.rstrip() for line in body.splitlines()).strip()
        digest = hashlib.sha256(normalized.encode("utf-8")).hexdigest()[:16]
        title = next((l.lstrip("# ").strip() for l in normalized.splitlines() if l.startswith("# ")), "")
        return f"sha256:{digest}", {"title": title, "bytes": len(normalized)}

    if spec.kind == "github_releases":
        items = json.loads(body)
        if not isinstance(items, list) or not items:
            return "release:none", {"latest_tag": None}
        latest = items[0]
        tag = latest.get("tag_name") or latest.get("name") or "unknown"
        pub = latest.get("published_at") or latest.get("created_at") or ""
        return f"tag:{tag}", {
            "latest_tag": tag,
            "published_at": pub,
            "html_url": latest.get("html_url", ""),
        }

    if spec.kind == "github_commits":
        items = json.loads(body)
        if not isinstance(items, list) or not items:
            return "commit:none", {"latest_sha": None}
        latest = items[0]
        sha = str(latest.get("sha", ""))[:12]
        commit = latest.get("commit", {})
        msg = (commit.get("message") or "").splitlines()[0]
        dt = (commit.get("committer") or {}).get("date") or ""
        return f"sha:{sha}", {
            "latest_sha": sha,
            "date": dt,
            "message": msg,
            "html_url": latest.get("html_url", ""),
        }

    raise ValueError(f"Unknown source kind: {spec.kind}")


def describe_delta(spec: SourceSpec, prev_payload: dict[str, Any] | None, new_payload: dict[str, Any]) -> dict[str, Any]:
    if not prev_payload:
        return {"kind": "baseline"}
    if spec.kind == "llms_txt":
        old_set = set(prev_payload.get("lines", []))
        new_set = set(new_payload.get("lines", []))
        return {
            "kind": "llms_diff",
            "added": sorted(new_set - old_set)[:20],
            "removed": sorted(old_set - new_set)[:20],
        }
    if spec.kind == "sitemap":
        old_pages = prev_payload.get("pages", {})
        new_pages = new_payload.get("pages", {})
        changed = []
        for url, mod in sorted(new_pages.items()):
            if url not in old_pages:
                changed.append({"url": url, "change": "added", "lastmod": mod})
            elif old_pages[url] != mod:
                changed.append({"url": url, "change": "updated", "from": old_pages[url], "to": mod})
        removed = [url for url in sorted(old_pages) if url not in new_pages]
        return {"kind": "sitemap_diff", "changed": changed[:25], "removed": removed[:25]}
    return {"kind": "cursor_changed", "previous": prev_payload, "current": new_payload}


def load_state(path: Path) -> tuple[dict[str, Any], str | None]:
    if not path.exists():
        return {"schema_version": 1, "sources": {}, "dispositions": {}}, "missing"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict) or not isinstance(data.get("sources"), dict):
            return {"schema_version": 1, "sources": {}, "dispositions": {}}, "corrupt"
        return data, None
    except Exception:
        return {"schema_version": 1, "sources": {}, "dispositions": {}}, "corrupt"


def save_state(path: Path, state: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(state, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def run_watch(
    sources: tuple[SourceSpec, ...],
    state_path: Path,
    fetcher: Callable[[str, str | None, str | None], HttpResult] = default_http_fetch,
    mark_evaluated: bool = False,
    now_iso: str | None = None,
) -> dict[str, Any]:
    now = now_iso or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    state, state_issue = load_state(state_path)
    src_state: dict[str, Any] = state.setdefault("sources", {})

    is_rebaseline = state_issue in ("missing", "corrupt")
    changes: list[dict[str, Any]] = []
    pending_evaluation: list[dict[str, Any]] = []
    failed: list[dict[str, Any]] = []
    checked_ok = 0

    for spec in sources:
        entry = src_state.setdefault(spec.id, {})
        entry["integration_id"] = spec.integration_id
        entry["kind"] = spec.kind
        entry["url"] = spec.url
        entry["last_attempt_at"] = now

        prev_fetched = entry.get("fetched_cursor")
        prev_evaluated = entry.get("evaluated_cursor")
        prev_payload = entry.get("payload")

        res = fetcher(spec.url, entry.get("etag"), entry.get("last_modified"))
        if res.status == 304:
            checked_ok += 1
            entry["last_success_at"] = now
            entry["last_error"] = None
            if prev_fetched and prev_fetched != prev_evaluated:
                if mark_evaluated:
                    entry["evaluated_cursor"] = prev_fetched
                else:
                    pending_evaluation.append(
                        {
                            "source_id": spec.id,
                            "integration_id": spec.integration_id,
                            "url": spec.url,
                            "fetched_cursor": prev_fetched,
                            "evaluated_cursor": prev_evaluated,
                            "reason": "previously fetched but not yet evaluated",
                        }
                    )
            continue

        if res.status != 200 or res.error:
            # Rule 2: Leave last_success_cursor / fetched_cursor unchanged on failure.
            entry["last_error"] = res.error or f"HTTP {res.status}"
            failed.append(
                {
                    "source_id": spec.id,
                    "integration_id": spec.integration_id,
                    "url": spec.url,
                    "error": entry["last_error"],
                }
            )
            continue

        try:
            new_cursor, new_payload = parse_source_snapshot(spec, res.body)
        except Exception as exc:
            entry["last_error"] = f"parse error: {exc}"
            failed.append(
                {
                    "source_id": spec.id,
                    "integration_id": spec.integration_id,
                    "url": spec.url,
                    "error": entry["last_error"],
                }
            )
            continue

        checked_ok += 1
        entry["last_success_at"] = now
        entry["last_error"] = None
        if res.etag:
            entry["etag"] = res.etag
        if res.last_modified:
            entry["last_modified"] = res.last_modified

        # Advance fetched_cursor immediately on verified fetch.
        entry["fetched_cursor"] = new_cursor
        entry["payload"] = new_payload

        if prev_fetched is None:
            # First run / rebaseline: record baseline without spamming every historical item as new.
            if mark_evaluated or is_rebaseline:
                entry["evaluated_cursor"] = new_cursor
            continue

        if new_cursor != prev_evaluated:
            delta = describe_delta(spec, prev_payload, new_payload)
            item = {
                "source_id": spec.id,
                "integration_id": spec.integration_id,
                "url": spec.url,
                "note": spec.note,
                "previous_cursor": prev_evaluated,
                "fetched_cursor": new_cursor,
                "delta": delta,
            }
            changes.append(item)
            if mark_evaluated:
                entry["evaluated_cursor"] = new_cursor
        else:
            entry["evaluated_cursor"] = new_cursor

    state["last_run_at"] = now
    save_state(state_path, state)

    all_actionable = changes + pending_evaluation
    if state_issue == "corrupt":
        status_line = f"State was corrupt; rebaselined {checked_ok} sources ({len(failed)} failed). Coverage gap disclosed."
    elif state_issue == "missing":
        status_line = f"Initialized baseline across {checked_ok} sources ({len(failed)} failed)."
    elif all_actionable:
        status_line = f"Found {len(all_actionable)} upstream source change(s) needing Stage-2 review ({len(failed)} failed)."
    elif failed:
        status_line = f"No material changes found in checked sources; {len(failed)} sources could not be checked."
    else:
        status_line = "No material integration changes"

    return {
        "run_at": now,
        "state_issue": state_issue,
        "checked_ok": checked_ok,
        "failed_count": len(failed),
        "status_line": status_line,
        "changes": changes,
        "pending_evaluation": pending_evaluation,
        "failed": failed,
    }


def run_self_test() -> int:
    """Verifies all 4 required acceptance cases from INTEGRATIONS.md."""
    test_sources = (
        SourceSpec(
            id="near-ai:e2ee-guide",
            integration_id="near-ai",
            kind="doc_md",
            url="https://docs.near.ai/cloud/guides/e2ee-chat-completions.md",
        ),
        SourceSpec(
            id="near-ai:sitemap",
            integration_id="near-ai",
            kind="sitemap",
            url="https://docs.near.ai/sitemap.xml",
            include_patterns=(r"/cloud/guides/e2ee",),
        ),
    )

    with tempfile.TemporaryDirectory() as td:
        state_path = Path(td) / "state.json"

        # Case 4: Missing state -> rebaseline & disclose
        v1_doc = "# E2EE\nVersion 2\n"
        v1_map = "<urlset><url><loc>https://docs.near.ai/cloud/guides/e2ee-chat-completions</loc><lastmod>2026-11-19</lastmod></url></urlset>"
        r0 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(200, v1_doc if u.endswith(".md") else v1_map),
        )
        assert r0["state_issue"] == "missing", r0
        assert r0["checked_ok"] == 2 and not r0["changes"], r0

        # Case 1: Deduplication -> unchanged cursor emits "No material integration changes"
        r1 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(200, v1_doc if u.endswith(".md") else v1_map),
        )
        assert r1["status_line"] == "No material integration changes", r1

        # Case 2: Failed source -> preserves last_success_cursor & reports partial coverage
        r2 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(503, error="HTTP 503") if u.endswith(".md") else HttpResult(304),
        )
        assert r2["failed_count"] == 1, r2
        assert "1 sources could not be checked" in r2["status_line"], r2
        saved = json.loads(state_path.read_text())
        assert saved["sources"]["near-ai:e2ee-guide"]["evaluated_cursor"] is not None

        # Case 3: Interrupted review -> fetched_cursor advances while evaluated_cursor stays behind
        v2_doc = "# E2EE\nVersion 3 with AAD reply-key binding\n"
        r3 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(200, v2_doc) if u.endswith(".md") else HttpResult(304),
            mark_evaluated=False,
        )
        assert len(r3["changes"]) == 1, r3
        # Next run returns 304 (no new HTTP change), yet pending_evaluation MUST still surface the unevaluated fetch!
        r4 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(304),
            mark_evaluated=False,
        )
        assert len(r4["pending_evaluation"]) == 1, r4
        # Once marked evaluated, subsequent replay is deduplicated cleanly.
        r5 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(304),
            mark_evaluated=True,
        )
        assert not r5["pending_evaluation"] and r5["status_line"] == "No material integration changes", r5

        # Corrupt state -> rebaseline & disclose coverage gap
        state_path.write_text("{corrupt-json", encoding="utf-8")
        r6 = run_watch(
            test_sources,
            state_path,
            fetcher=lambda u, e, lm: HttpResult(200, v2_doc if u.endswith(".md") else v1_map),
        )
        assert r6["state_issue"] == "corrupt" and "Coverage gap disclosed" in r6["status_line"], r6

    print("SELF-TEST PASSED: all 4 INTEGRATIONS.md acceptance cases verified (dedup, failed source, interrupted review, missing/corrupt state).")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Stage-1 upstream watcher for Cloak INTEGRATIONS.md")
    parser.add_argument("--state", type=Path, default=DEFAULT_STATE_PATH)
    parser.add_argument("--only", help="Filter to a single integration_id (e.g. near-ai)")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    parser.add_argument(
        "--mark-evaluated",
        action="store_true",
        help="Advance evaluated_cursor to fetched_cursor after analysis completes",
    )
    parser.add_argument("--self-test", action="store_true", help="Run the 4 runner-state acceptance tests")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    selected = tuple(s for s in SOURCES if not args.only or s.integration_id == args.only)
    if not selected:
        print(f"No sources match integration_id={args.only!r}", file=sys.stderr)
        return 2

    report = run_watch(selected, args.state, mark_evaluated=args.mark_evaluated)
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(report["status_line"])
        for item in report["changes"]:
            print(f"  [CHANGED] {item['source_id']} ({item['integration_id']}): {item['previous_cursor']} -> {item['fetched_cursor']}")
            print(f"            {item['url']}")
        for item in report["pending_evaluation"]:
            print(f"  [PENDING] {item['source_id']}: fetched={item['fetched_cursor']} evaluated={item['evaluated_cursor']}")
        for item in report["failed"]:
            print(f"  [FAILED]  {item['source_id']}: {item['error']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
