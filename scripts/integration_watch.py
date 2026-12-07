#!/usr/bin/env python3
"""Stage-1 automated upstream watcher for Cloak's INTEGRATIONS.md (stdlib-only, read-only).

Monitors llms_txt, sitemap, doc_md, github_releases, and github_commits; persists
separate `fetched_cursor` / `evaluated_cursor` state in `var/integration-review/state.json`.
"""

from __future__ import annotations

import argparse, hashlib, json, os, re, sys, tempfile, urllib.error, urllib.request
from dataclasses import dataclass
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


def _s(sid: str, integ: str, kind: str, url: str, note: str = "", inc: tuple[str, ...] = (), exc: tuple[str, ...] = ()) -> SourceSpec:
    return SourceSpec(id=sid, integration_id=integ, kind=kind, url=url, include_patterns=inc, exclude_patterns=exc, note=note)


def _gh(sid: str, integ: str, repo: str, kind: str, note: str, path: str = "") -> SourceSpec:
    ep = "releases?per_page=5" if kind == "github_releases" else f"commits?{'path=' + path + '&' if path else ''}per_page=5"
    return _s(sid, integ, kind, f"https://api.github.com/repos/{repo}/{ep}", note)


SOURCES: tuple[SourceSpec, ...] = (
    # NEAR AI Cloud and Gateway
    _s("near-ai:llms-txt", "near-ai", "llms_txt", "https://docs.near.ai/llms.txt",
       "NEAR docs index — catches new guides, endpoints, and deprecations",
       (r"/cloud/", r"/api-reference/(attestation|chat|models)/"), (r"/api-reference/admin/",)),
    _s("near-ai:sitemap", "near-ai", "sitemap", "https://docs.near.ai/sitemap.xml",
       "NEAR docs sitemap <lastmod> for E2EE, verification, models, and SDK pages",
       (r"/cloud/guides/e2ee", r"/cloud/guides/direct-to-gateway", r"/cloud/guides/stateless-responses",
        r"/cloud/guides/prompt-caching", r"/cloud/verification", r"/cloud/models", r"/cloud/inference-sdk")),
    _s("near-ai:e2ee-guide", "near-ai", "doc_md", "https://docs.near.ai/cloud/guides/e2ee-chat-completions.md",
       "Canonical NEAR E2EE chat completions guide (protocol version, headers, AAD)"),
    _gh("near-ai:proxy-e2ee-spec", "near-ai", "nearai/inference-proxy", "github_commits",
        "Wire protocol spec commits in nearai/inference-proxy (docs/e2ee.md)", "docs/e2ee.md"),
    _gh("near-ai:sdk-releases", "near-ai", "nearai/inference-sdk", "github_releases", "nearai/inference-sdk releases"),
    # Venice
    _s("venice:llms-txt", "venice", "llms_txt", "https://docs.venice.ai/llms.txt", "Venice docs index",
       (r"privacy|model|x402|tee|e2ee|chat|completion|price|pricing|auth",)),
    _s("venice:sitemap", "venice", "sitemap", "https://docs.venice.ai/sitemap.xml", "Venice docs sitemap <lastmod>",
       (r"overview/privacy|models|api-reference/endpoint/chat|x402",)),
    # Boundless & zkAPI
    _s("boundless:llms-txt", "boundless", "llms_txt", "https://inference.boundless.network/llms.txt",
       "Boundless docs index (MPP, API compatibility, models)"),
    _s("boundless:sitemap", "boundless", "sitemap", "https://inference.boundless.network/sitemap.xml",
       "Boundless docs sitemap <lastmod>", (r"/docs/",)),
    _s("zkapi:llms-txt", "zkapi", "llms_txt", "https://zkapi.openanonymity.ai/llms.txt", "zkAPI docs index"),
    # Darkbloom
    _gh("darkbloom:releases", "darkbloom", "Layr-Labs/d-inference", "github_releases", "Layr-Labs/d-inference releases"),
    _gh("darkbloom:desktop-control", "darkbloom", "Layr-Labs/d-inference", "github_commits",
        "Darkbloom desktop-control.md contract commits", "docs/reference/desktop-control.md"),
    # Local inference runtimes
    _gh("local-engines:splash-releases", "local-inference-engines", "incoai/splash", "github_releases", "incoai/splash releases"),
    _gh("local-engines:tensorfold-releases", "local-inference-engines", "ashhart/TensorFold", "github_releases", "ashhart/TensorFold releases"),
    _gh("local-engines:vmlx-commits", "local-inference-engines", "osaurus-ai/vmlx-swift", "github_commits",
        "osaurus-ai/vmlx-swift commits (watch for JANGH2 regression fix)"),
    _gh("local-engines:mlx-serve-releases", "local-inference-engines", "ddalcu/mlx-serve", "github_releases", "ddalcu/mlx-serve releases"),
    # Arc, Circle & Tempo
    _s("arc-circle:arc-llms", "arc-circle", "llms_txt", "https://docs.arc.io/llms.txt",
       "Arc docs index (watch Arc Privacy Sector & USDC gas/events)",
       (r"privacy|gas|usdc|cctp|gateway|x402|connect|mainnet",)),
    _s("arc-circle:circle-llms", "arc-circle", "llms_txt", "https://developers.circle.com/llms.txt",
       "Circle developer docs index", (r"gateway|cctp|agent-stack|x402|nanopayment|supported-blockchains",)),
    _gh("tempo:releases", "tempo", "tempoxyz/tempo", "github_releases", "tempoxyz/tempo releases"),
    # Connected coding apps & utilities
    _gh("connected-apps:claude-code-changelog", "connected-apps", "anthropics/claude-code", "github_commits",
        "Claude Code CHANGELOG.md commits", "CHANGELOG.md"),
    _s("connected-apps:opencode-llms", "connected-apps", "llms_txt", "https://opencode.ai/llms.txt",
       "OpenCode docs index", (r"provider|model|mcp|acp|config",)),
    _s("connected-apps:zed-acp-llms", "connected-apps", "llms_txt", "https://zed.dev/docs/llms.txt",
       "Zed docs index (ACP / external agents)", (r"external-agents|acp|assistant|ai",)),
    _s("firecrawl-local:llms-txt", "firecrawl-local", "llms_txt", "https://docs.firecrawl.dev/llms.txt",
       "Firecrawl docs index", (r"local|mcp|self-host|quickstart",)),
    _gh("privacy-detectors:newmean-pii", "privacy-detectors", "newmean-ai/pii", "github_releases", "newmean-ai/pii releases"),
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
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=15) as resp:
            return HttpResult(
                status=resp.status, body=resp.read().decode("utf-8", errors="replace"),
                etag=resp.headers.get("ETag"), last_modified=resp.headers.get("Last-Modified"),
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
    return not include or any(re.search(p, text, re.I) for p in include)


def _sha16(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def parse_source_snapshot(spec: SourceSpec, body: str) -> tuple[str, dict[str, Any]]:
    """Returns `(cursor, summary_payload)` normalized so harmless noise does not trigger false diffs."""
    if spec.kind == "llms_txt":
        unique_sorted = sorted({
            s for raw in body.splitlines()
            if (s := raw.strip()) and not s.startswith(">") and _matches_filters(s, spec.include_patterns, spec.exclude_patterns)
        })
        return f"llms:{_sha16(chr(10).join(unique_sorted))}", {"matched_lines": len(unique_sorted), "lines": unique_sorted}

    if spec.kind == "sitemap":
        entries = {
            m.group(1).strip(): (m.group(2) or "").strip()
            for m in re.finditer(r"<url>\s*<loc>([^<]+)</loc>\s*(?:<lastmod>([^<]+)</lastmod>)?", body, flags=re.S)
            if _matches_filters(m.group(1).strip(), spec.include_patterns, spec.exclude_patterns)
        }
        canonical = "\n".join(f"{k}|{entries[k]}" for k in sorted(entries))
        return f"sitemap:{_sha16(canonical)}", {"pages": entries}

    if spec.kind == "doc_md":
        normalized = "\n".join(line.rstrip() for line in body.splitlines()).strip()
        title = next((ln.lstrip("# ").strip() for ln in normalized.splitlines() if ln.startswith("# ")), "")
        return f"sha256:{_sha16(normalized)}", {"title": title, "bytes": len(normalized)}

    if spec.kind == "github_releases":
        items = json.loads(body)
        if not isinstance(items, list) or not items:
            return "release:none", {"latest_tag": None}
        latest = items[0]
        tag = latest.get("tag_name") or latest.get("name") or "unknown"
        pub = latest.get("published_at") or latest.get("created_at") or ""
        return f"tag:{tag}", {"latest_tag": tag, "published_at": pub, "html_url": latest.get("html_url", "")}

    if spec.kind == "github_commits":
        items = json.loads(body)
        if not isinstance(items, list) or not items:
            return "commit:none", {"latest_sha": None}
        latest = items[0]
        sha = str(latest.get("sha", ""))[:12]
        commit = latest.get("commit", {})
        msg = (commit.get("message") or "").splitlines()[0]
        dt = (commit.get("committer") or {}).get("date") or ""
        return f"sha:{sha}", {"latest_sha": sha, "date": dt, "message": msg, "html_url": latest.get("html_url", "")}

    raise ValueError(f"Unknown source kind: {spec.kind}")


def describe_delta(spec: SourceSpec, prev_payload: dict[str, Any] | None, new_payload: dict[str, Any]) -> dict[str, Any]:
    if not prev_payload:
        return {"kind": "baseline"}
    if spec.kind == "llms_txt":
        old_set, new_set = set(prev_payload.get("lines", [])), set(new_payload.get("lines", []))
        return {"kind": "llms_diff", "added": sorted(new_set - old_set)[:20], "removed": sorted(old_set - new_set)[:20]}
    if spec.kind == "sitemap":
        old_pages, new_pages = prev_payload.get("pages", {}), new_payload.get("pages", {})
        changed = [
            {"url": url, "change": "added", "lastmod": mod} if url not in old_pages
            else {"url": url, "change": "updated", "from": old_pages[url], "to": mod}
            for url, mod in sorted(new_pages.items()) if url not in old_pages or old_pages[url] != mod
        ]
        removed = [url for url in sorted(old_pages) if url not in new_pages]
        return {"kind": "sitemap_diff", "changed": changed[:25], "removed": removed[:25]}
    return {"kind": "cursor_changed", "previous": prev_payload, "current": new_payload}


def load_state(path: Path) -> tuple[dict[str, Any], str | None]:
    empty = {"schema_version": 1, "sources": {}, "dispositions": {}}
    if not path.exists():
        return empty, "missing"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if isinstance(data, dict) and isinstance(data.get("sources"), dict):
            return data, None
    except Exception:
        pass
    return empty, "corrupt"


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
        entry.update({"integration_id": spec.integration_id, "kind": spec.kind, "url": spec.url, "last_attempt_at": now})
        prev_fetched, prev_evaluated, prev_payload = entry.get("fetched_cursor"), entry.get("evaluated_cursor"), entry.get("payload")

        def record_fail(err: str) -> None:
            entry["last_error"] = err
            failed.append({"source_id": spec.id, "integration_id": spec.integration_id, "url": spec.url, "error": err})

        res = fetcher(spec.url, entry.get("etag"), entry.get("last_modified"))
        if res.status == 304:
            checked_ok += 1
            entry["last_success_at"], entry["last_error"] = now, None
            if prev_fetched and prev_fetched != prev_evaluated:
                if mark_evaluated:
                    entry["evaluated_cursor"] = prev_fetched
                else:
                    pending_evaluation.append({
                        "source_id": spec.id, "integration_id": spec.integration_id, "url": spec.url,
                        "fetched_cursor": prev_fetched, "evaluated_cursor": prev_evaluated,
                        "reason": "previously fetched but not yet evaluated",
                    })
            continue

        if res.status != 200 or res.error:
            record_fail(res.error or f"HTTP {res.status}")
            continue

        try:
            new_cursor, new_payload = parse_source_snapshot(spec, res.body)
        except Exception as exc:
            record_fail(f"parse error: {exc}")
            continue

        checked_ok += 1
        entry["last_success_at"], entry["last_error"] = now, None
        if res.etag:
            entry["etag"] = res.etag
        if res.last_modified:
            entry["last_modified"] = res.last_modified
        entry["fetched_cursor"], entry["payload"] = new_cursor, new_payload

        if prev_fetched is None:
            if mark_evaluated or is_rebaseline:
                entry["evaluated_cursor"] = new_cursor
            continue

        if new_cursor != prev_evaluated:
            changes.append({
                "source_id": spec.id, "integration_id": spec.integration_id, "url": spec.url, "note": spec.note,
                "previous_cursor": prev_evaluated, "fetched_cursor": new_cursor,
                "delta": describe_delta(spec, prev_payload, new_payload),
            })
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
        "run_at": now, "state_issue": state_issue, "checked_ok": checked_ok, "failed_count": len(failed),
        "status_line": status_line, "changes": changes, "pending_evaluation": pending_evaluation, "failed": failed,
    }


def run_self_test() -> int:
    """Verifies all 4 required acceptance cases from INTEGRATIONS.md."""
    test_sources = (
        SourceSpec("near-ai:e2ee-guide", "near-ai", "doc_md", "https://docs.near.ai/cloud/guides/e2ee-chat-completions.md"),
        SourceSpec("near-ai:sitemap", "near-ai", "sitemap", "https://docs.near.ai/sitemap.xml", (r"/cloud/guides/e2ee",)),
    )
    with tempfile.TemporaryDirectory() as td:
        state_path = Path(td) / "state.json"
        v1_doc = "# E2EE\nVersion 2\n"
        v1_map = "<urlset><url><loc>https://docs.near.ai/cloud/guides/e2ee-chat-completions</loc><lastmod>2026-11-19</lastmod></url></urlset>"
        v2_doc = "# E2EE\nVersion 3 with AAD reply-key binding\n"

        # Case 4: Missing state -> rebaseline & disclose
        r0 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(200, v1_doc if u.endswith(".md") else v1_map))
        assert r0["state_issue"] == "missing" and r0["checked_ok"] == 2 and not r0["changes"], r0

        # Case 1: Deduplication -> unchanged cursor emits "No material integration changes"
        r1 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(200, v1_doc if u.endswith(".md") else v1_map))
        assert r1["status_line"] == "No material integration changes", r1

        # Case 2: Failed source -> preserves last_success_cursor & reports partial coverage
        r2 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(503, error="HTTP 503") if u.endswith(".md") else HttpResult(304))
        assert r2["failed_count"] == 1 and "1 sources could not be checked" in r2["status_line"], r2
        assert json.loads(state_path.read_text())["sources"]["near-ai:e2ee-guide"]["evaluated_cursor"] is not None

        # Case 3: Interrupted review -> fetched_cursor advances while evaluated_cursor stays behind
        r3 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(200, v2_doc) if u.endswith(".md") else HttpResult(304), mark_evaluated=False)
        assert len(r3["changes"]) == 1, r3
        r4 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(304), mark_evaluated=False)
        assert len(r4["pending_evaluation"]) == 1, r4
        r5 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(304), mark_evaluated=True)
        assert not r5["pending_evaluation"] and r5["status_line"] == "No material integration changes", r5

        # Corrupt state -> rebaseline & disclose coverage gap
        state_path.write_text("{corrupt-json", encoding="utf-8")
        r6 = run_watch(test_sources, state_path, fetcher=lambda u, e, lm: HttpResult(200, v2_doc if u.endswith(".md") else v1_map))
        assert r6["state_issue"] == "corrupt" and "Coverage gap disclosed" in r6["status_line"], r6

    print("SELF-TEST PASSED: all 4 INTEGRATIONS.md acceptance cases verified (dedup, failed source, interrupted review, missing/corrupt state).")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Stage-1 upstream watcher for Cloak INTEGRATIONS.md")
    parser.add_argument("--state", type=Path, default=DEFAULT_STATE_PATH)
    parser.add_argument("--only", help="Filter to a single integration_id (e.g. near-ai)")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    parser.add_argument("--mark-evaluated", action="store_true", help="Advance evaluated_cursor to fetched_cursor after analysis completes")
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
            print(f"  [CHANGED] {item['source_id']} ({item['integration_id']}): {item['previous_cursor']} -> {item['fetched_cursor']}\n            {item['url']}")
        for item in report["pending_evaluation"]:
            print(f"  [PENDING] {item['source_id']}: fetched={item['fetched_cursor']} evaluated={item['evaluated_cursor']}")
        for item in report["failed"]:
            print(f"  [FAILED]  {item['source_id']}: {item['error']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
