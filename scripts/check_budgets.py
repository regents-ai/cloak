#!/usr/bin/env python3
"""CI Production LOC & Formal Verification Budget Gate for Regents Cloak.

Enforces a production-code LOC ceiling while keeping tests, formal specs, and
debug-only UI harnesses completely uncapped:

  - Production code (`prod_loc`): excludes `formal/`, `scripts/`, `tests/`,
    `app/Tests/`, `app/Sources/RegentsCloak/Dev/`, `windows/tests/`,
    `windows/scripts/`, `*_test.go`, and Rust inline `#[cfg(test)]` blocks.
  - Total tracked code (`total_loc`): reported for visibility only — NEVER
    capped, so writing thorough tests or TLA+ specs never hits a budget wall.
  - Working headroom policy: maintain ~3-5% (~8k-12k prod LOC) working headroom
    during major integration waves, then ratchet `MAX_PROD_LOC` down cleanly
    after each simplification wave.
  - Formal verification specs: >= 19 TLA+ models, >= 89 TLC configs.

Usage:
  python3 scripts/check_budgets.py              # enforce prod LOC & formal gates
  python3 scripts/check_budgets.py --report     # print full breakdown without failing
  python3 scripts/check_budgets.py --json       # emit JSON summary
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BASELINE_REV = "100896de"
BASELINE_TOTAL_LOC = 375_162
BASELINE_PROD_LOC = 324_016
# 0.11.6 pre-GPUI code-freeze split budget (19 verified freeze lanes incl. Gray.ai):
#   - MAX_LEGACY_PROD_LOC is tightened to the exact measured 0.11.6 freeze total
#     (490,383 legacy prod LOC rounded up to the next 500 = 490_500, +117 headroom)
#     across app/core/windows/wallet/guest/handoff/workers, avoiding artificial
#     LOC compression. MAX_PROD_LOC tracks the exact sum
#     MAX_LEGACY_PROD_LOC + MAX_DESKTOP_PROD_LOC (490_500 + 65_000 = 555_500);
#     MAX_DESKTOP_PROD_LOC, MIN_TLA_MODELS, and MIN_TLA_CONFIGS remain unchanged.
#   - MAX_DESKTOP_PROD_LOC provides a dedicated 65,000 LOC runway for `desktop/`
#     and `desktop-gpui/` during the GPUI rebuild before legacy deletion ratchets
#     total production LOC <= 200,000.
#   - MAX_PROD_LOC tracks the combined ceiling (legacy + desktop).
# Discipline remains strict: zero LOC gaming / line compression is enforced by
# scripts/check_cloak_guards.py. Tests, formal specs, and Dev harnesses remain
# uncapped; MIN_TLA_MODELS and MIN_TLA_CONFIGS remain strict.
# Boundless x402 route (AI-1987): +60 legacy prod LOC over the 490_500 freeze (new cloud provider, idiomatically wrapped).
MAX_LEGACY_PROD_LOC = 490_560
MAX_DESKTOP_PROD_LOC = 65_000
MAX_PROD_LOC = 555_500

MIN_TLA_MODELS = 19
MIN_TLA_CONFIGS = 89

DESKTOP_PROD_PREFIXES = (
    "desktop/",
    "desktop-gpui/",
)

CODE_EXTS = {
    ".swift", ".rs", ".tsx", ".ts", ".py", ".go",
    ".tla", ".sh", ".mjs", ".cpp", ".css", ".h",
}

NON_PROD_PREFIXES = (
    "app/Tests/",
    "app/Sources/RegentsCloak/Dev/",
    "windows/tests/",
    "windows/scripts/",
)

_WHITESPACE_RE = re.compile(r"\s+")


def is_non_prod(rel_path: str) -> bool:
    parts = rel_path.split("/")
    if parts[0] in ("formal", "scripts", "tests"):
        return True
    if rel_path.startswith(NON_PROD_PREFIXES):
        return True
    if any(seg in ("tests", "Tests") for seg in parts):
        return True
    if parts[-1].endswith("_test.go"):
        return True
    return False


def is_desktop_prod(rel_path: str) -> bool:
    return not is_non_prod(rel_path) and rel_path.startswith(DESKTOP_PROD_PREFIXES)


def count_lines(path: Path) -> int:
    data = path.read_bytes()
    if not data:
        return 0
    return data.count(b"\n") + (0 if data.endswith(b"\n") else 1)


def _skip_rust_non_code(text: str, i: int, line: int) -> tuple[int, int, bool]:
    """Skip comments, string literals, raw strings, and char literals in Rust.

    Returns `(new_index, new_line, skipped)`.
    """
    n = len(text)
    ch = text[i]

    # Line comment: // ...
    if ch == "/" and i + 1 < n and text[i + 1] == "/":
        nl = text.find("\n", i + 2)
        return (n, line, True) if nl == -1 else (nl + 1, line + 1, True)

    # Nested block comment: /* ... */
    if ch == "/" and i + 1 < n and text[i + 1] == "*":
        depth = 1
        j = i + 2
        while j < n and depth > 0:
            if text[j] == "\n":
                line += 1
                j += 1
            elif text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                depth += 1
                j += 2
            elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                depth -= 1
                j += 2
            else:
                j += 1
        return j, line, True

    # Raw string: r"...", r#"..."#, br#"..."#, cr#"..."#
    raw_start = -1
    if ch == "r":
        raw_start = i + 1
    elif ch in ("b", "c") and i + 1 < n and text[i + 1] == "r":
        raw_start = i + 2
    if raw_start != -1 and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
        hashes = 0
        j = raw_start
        while j < n and text[j] == "#":
            hashes += 1
            j += 1
        if j < n and text[j] == '"':
            j += 1
            closing = '"' + ("#" * hashes)
            end = text.find(closing, j)
            if end == -1:
                return n, line + text.count("\n", j), True
            end_pos = end + len(closing)
            return end_pos, line + text.count("\n", j, end_pos), True

    # Regular / byte / c string: "...", b"...", c"..."
    str_start = -1
    if ch == '"':
        str_start = i + 1
    elif ch in ("b", "c") and i + 1 < n and text[i + 1] == '"' and (
        i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
    ):
        str_start = i + 2
    if str_start != -1:
        j = str_start
        while j < n:
            c = text[j]
            if c == "\\":
                if j + 1 < n and text[j + 1] == "\n":
                    line += 1
                j += 2
                continue
            if c == "\n":
                line += 1
            if c == '"':
                return j + 1, line, True
            j += 1
        return n, line, True

    # Char literal ('a', '\'', '\u{7FFF}') — avoid Rust lifetimes ('a, 'static)
    char_start = -1
    if ch == "'":
        char_start = i + 1
    elif ch == "b" and i + 1 < n and text[i + 1] == "'" and (
        i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
    ):
        char_start = i + 2
    if char_start != -1 and char_start < n:
        if text[char_start] == "\\":
            j = char_start + 2
            while j < n and text[j] not in ("'", "\n"):
                j += 1
            if j < n and text[j] == "'":
                return j + 1, line, True
        elif char_start + 1 < n and text[char_start] not in ("'", "\n") and text[char_start + 1] == "'":
            return char_start + 2, line, True

    return i, line, False


def _read_rust_bracket(text: str, i: int, line: int) -> tuple[str, int, int]:
    """Read balanced `[...]` starting at `text[i] == '['`."""
    n = len(text)
    depth = 1
    j = i + 1
    start = j
    while j < n and depth > 0:
        nj, line, skipped = _skip_rust_non_code(text, j, line)
        if skipped:
            j = nj
            continue
        c = text[j]
        if c == "\n":
            line += 1
        elif c == "[":
            depth += 1
        elif c == "]":
            depth -= 1
            if depth == 0:
                return text[start:j], j + 1, line
        j += 1
    return text[start:n], n, line


def count_rust_cfg_test_lines(text: str) -> int:
    """Count lines belonging to exact `#[cfg(test)]` items in a Rust source file.

    Excludes `#[cfg(test)]` test modules, functions, imports, and helpers while
    keeping `#[cfg(any(test, debug_assertions))]` and `#[cfg(not(test))]` in prod.
    """
    if "cfg" not in text or "test" not in text:
        return 0

    n = len(text)
    i = 0
    line = 1
    test_lines: set[int] = set()

    while i < n:
        ni, line, skipped = _skip_rust_non_code(text, i, line)
        if skipped:
            i = ni
            continue

        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue

        if ch == "#" and i + 1 < n and text[i + 1] == "[":
            attr_start_line = line
            inner, after_attr, line = _read_rust_bracket(text, i + 1, line)
            norm = _WHITESPACE_RE.sub("", inner)
            if norm == "cfg(test)":
                # Advance past stacked outer attributes (`#[allow(...)]`, etc.)
                # and scan the annotated item until its balanced `{...}` or `;`.
                j = after_attr
                brace_depth = 0
                saw_brace = False
                end_line = line
                while j < n:
                    nj, line, sk = _skip_rust_non_code(text, j, line)
                    if sk:
                        j = nj
                        continue
                    c = text[j]
                    if c == "\n":
                        line += 1
                        j += 1
                        continue
                    if brace_depth == 0 and c == "#" and j + 1 < n and text[j + 1] == "[":
                        _, j, line = _read_rust_bracket(text, j + 1, line)
                        end_line = line
                        continue
                    if c == "{":
                        brace_depth += 1
                        saw_brace = True
                        j += 1
                        continue
                    if c == "}":
                        if brace_depth > 0:
                            brace_depth -= 1
                            j += 1
                            if saw_brace and brace_depth == 0:
                                end_line = line
                                break
                        else:
                            end_line = line
                            break
                        continue
                    if c == ";" and brace_depth == 0 and not saw_brace:
                        end_line = line
                        j += 1
                        break
                    j += 1
                else:
                    end_line = line

                test_lines.update(range(attr_start_line, end_line + 1))
                i = j
                continue
            i = after_attr
            continue

        i += 1

    return len(test_lines)


def measure_working_tree(root: Path = ROOT) -> dict[str, object]:
    out = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=root,
    )
    rel_paths = [p.decode("utf-8", errors="replace") for p in out.split(b"\0") if p]

    total_files = total_loc = prod_files = prod_loc = 0
    legacy_prod_files = legacy_prod_loc = 0
    desktop_prod_files = desktop_prod_loc = 0
    rust_inline_test_loc = dev_harness_loc = 0
    by_area: dict[str, list[int]] = defaultdict(lambda: [0, 0])  # [total, prod]

    for rel in rel_paths:
        full = root / rel
        if not full.is_file() or full.suffix.lower() not in CODE_EXTS:
            continue
        n = count_lines(full)
        total_files += 1
        total_loc += n
        area = rel.split("/")[0]
        by_area[area][0] += n
        if rel.startswith("app/Sources/RegentsCloak/Dev/"):
            dev_harness_loc += n
        if not is_non_prod(rel):
            excluded = 0
            if full.suffix.lower() == ".rs":
                excluded = count_rust_cfg_test_lines(full.read_text(encoding="utf-8", errors="replace"))
                rust_inline_test_loc += excluded
            effective_prod = max(0, n - excluded)
            prod_files += 1
            prod_loc += effective_prod
            if rel.startswith(DESKTOP_PROD_PREFIXES):
                desktop_prod_files += 1
                desktop_prod_loc += effective_prod
            else:
                legacy_prod_files += 1
                legacy_prod_loc += effective_prod
            by_area[area][1] += effective_prod

    formal_models = len(list((root / "formal/models").glob("*.tla")))
    formal_cfgs = len(list((root / "formal/models").glob("*.cfg")))

    return {
        "baseline_rev": BASELINE_REV,
        "baseline_total_loc": BASELINE_TOTAL_LOC,
        "baseline_prod_loc": BASELINE_PROD_LOC,
        "max_total_loc": None,
        "max_prod_loc": MAX_PROD_LOC,
        "max_legacy_prod_loc": MAX_LEGACY_PROD_LOC,
        "max_desktop_prod_loc": MAX_DESKTOP_PROD_LOC,
        "total_files": total_files,
        "total_loc": total_loc,
        "total_delta": total_loc - BASELINE_TOTAL_LOC,
        "total_pct": round((total_loc - BASELINE_TOTAL_LOC) * 100.0 / BASELINE_TOTAL_LOC, 2),
        "prod_files": prod_files,
        "prod_loc": prod_loc,
        "prod_delta": prod_loc - BASELINE_PROD_LOC,
        "prod_pct": round((prod_loc - BASELINE_PROD_LOC) * 100.0 / BASELINE_PROD_LOC, 2),
        "prod_headroom": MAX_PROD_LOC - prod_loc,
        "legacy_prod_files": legacy_prod_files,
        "legacy_prod_loc": legacy_prod_loc,
        "legacy_prod_headroom": MAX_LEGACY_PROD_LOC - legacy_prod_loc,
        "desktop_prod_files": desktop_prod_files,
        "desktop_prod_loc": desktop_prod_loc,
        "desktop_prod_headroom": MAX_DESKTOP_PROD_LOC - desktop_prod_loc,
        "rust_inline_test_loc": rust_inline_test_loc,
        "dev_harness_loc": dev_harness_loc,
        "formal_models": formal_models,
        "formal_configs": formal_cfgs,
        "by_area": {
            k: {"total": v[0], "prod": v[1]}
            for k, v in sorted(by_area.items(), key=lambda kv: -kv[1][0])
        },
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak production LOC & formal budget gate")
    ap.add_argument("--report", action="store_true", help="Report only (exit 0 even if above ceiling)")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    args = ap.parse_args()

    m = measure_working_tree()
    violations: list[str] = []
    if m["legacy_prod_loc"] > MAX_LEGACY_PROD_LOC:  # type: ignore[operator]
        violations.append(
            f"legacy_prod_loc {m['legacy_prod_loc']:,} exceeds frozen legacy ceiling "
            f"{MAX_LEGACY_PROD_LOC:,}"
        )
    if m["desktop_prod_loc"] > MAX_DESKTOP_PROD_LOC:  # type: ignore[operator]
        violations.append(
            f"desktop_prod_loc {m['desktop_prod_loc']:,} exceeds desktop GPUI ceiling "
            f"{MAX_DESKTOP_PROD_LOC:,}"
        )
    if m["prod_loc"] > MAX_PROD_LOC:  # type: ignore[operator]
        violations.append(
            f"prod_loc {m['prod_loc']:,} exceeds ceiling {MAX_PROD_LOC:,} "
            f"({m['prod_pct']}% vs baseline {BASELINE_PROD_LOC:,})"
        )
    if m["formal_models"] < MIN_TLA_MODELS:  # type: ignore[operator]
        violations.append(f"formal_models {m['formal_models']} < {MIN_TLA_MODELS}")
    if m["formal_configs"] < MIN_TLA_CONFIGS:  # type: ignore[operator]
        violations.append(f"formal_configs {m['formal_configs']} < {MIN_TLA_CONFIGS}")

    m["within_budget"] = len(violations) == 0
    m["violations"] = violations

    if args.json:
        print(json.dumps(m, indent=2))
    else:
        print(
            f"Total tracked code : {m['total_loc']:>7,} LOC (uncapped — tests & formal specs never capped; "
            f"{m['total_pct']:+.2f}% vs {BASELINE_TOTAL_LOC:,}, {m['total_files']} files)"
        )
        print(
            f"Legacy prod code   : {m['legacy_prod_loc']:>7,} / <= {MAX_LEGACY_PROD_LOC:,} LOC "
            f"(headroom: {m['legacy_prod_headroom']:+,}, {m['legacy_prod_files']} files)"
        )
        print(
            f"Desktop GPUI code  : {m['desktop_prod_loc']:>7,} / <= {MAX_DESKTOP_PROD_LOC:,} LOC "
            f"(headroom: {m['desktop_prod_headroom']:+,}, {m['desktop_prod_files']} files)"
        )
        print(
            f"Combined prod code : {m['prod_loc']:>7,} / <= {MAX_PROD_LOC:,} LOC "
            f"(headroom: {m['prod_headroom']:+,}, {m['prod_pct']:+.2f}% vs {BASELINE_PROD_LOC:,}, {m['prod_files']} files)"
        )
        print(
            f"Excluded from prod : {m['rust_inline_test_loc']:>7,} Rust #[cfg(test)] LOC | "
            f"{m['dev_harness_loc']:,} Dev harness LOC"
        )
        print(
            f"Formal specs       : {m['formal_models']} TLA+ models, {m['formal_configs']} configs"
        )
        print("\nTop areas (total / prod):")
        for area, counts in list(m["by_area"].items())[:12]:  # type: ignore[union-attr]
            print(f"  {area:18s} {counts['total']:>7,} total  |  {counts['prod']:>7,} prod")
        if violations:
            print("\nBUDGET VIOLATIONS:")
            for v in violations:
                print(f"  - {v}")
        else:
            print("\nBUDGET_GATE_OK: production LOC and formal verification gates satisfied.")

    return 0 if (args.report or not violations) else 1


if __name__ == "__main__":
    raise SystemExit(main())
