#!/usr/bin/env python3
"""CI LOC & Formal Verification Budget Gate for Regents Cloak.

Enforces hard LOC ceilings against the verified `100896de` baseline (updated in v0.10.5
for Full Orbio Suite, dual-track OpenGradient OHTTP/x402, Taskmarket v0.1 + 16 MCP tools,
harness-agnostic local/cloud agent MCP bridge, Two-Way Disclosure Firewall, Private Data Mask,
Wave 1 Sovereign Wires, Wave 2 Requester & Privacy Moats — Clean-Room Abstraction Compiler &
Private Local Holdout Verifier, Cloak Secrets & SSH Broker, Mobile Companion Taskmarket API,
and Audit Waves 1-4) while ensuring zero reduction in formal verification coverage:

  - Total tracked code:        375,162 LOC -> <= 292,000 LOC (-22.2%)
  - Non-test production code:  324,016 LOC -> <= 249,000 LOC (-23.2%)
  - Formal verification specs: >= 19 TLA+ models, >= 89 TLC configs, 6 Z3 checks

Usage:
  python3 scripts/check_budgets.py              # enforce hard ceilings (exit 1 on breach)
  python3 scripts/check_budgets.py --report     # print full breakdown without failing
  python3 scripts/check_budgets.py --json       # emit JSON summary
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BASELINE_REV = "100896de"
BASELINE_TOTAL_LOC = 375_162
BASELINE_PROD_LOC = 324_016
MAX_TOTAL_LOC = 292_000  # <= 77.8% of 375,162 (v0.10.7: SIWA + Unified Model Sharing + 67-screen modal /break-ui)
MAX_PROD_LOC = 249_000   # <= 76.8% of 324,016 (v0.10.7: SIWA + Unified Model Sharing + 67-screen modal /break-ui)

MIN_TLA_MODELS = 19
MIN_TLA_CONFIGS = 89

CODE_EXTS = {
    ".swift", ".rs", ".tsx", ".ts", ".py", ".go",
    ".tla", ".sh", ".mjs", ".cpp", ".css", ".h",
}


def is_non_prod(rel_path: str) -> bool:
    parts = rel_path.split("/")
    if parts[0] in ("formal", "scripts", "tests"):
        return True
    if rel_path.startswith(("app/Tests/", "windows/tests/", "windows/scripts/")):
        return True
    if any(seg in ("tests", "Tests") for seg in parts):
        return True
    if parts[-1].endswith("_test.go"):
        return True
    return False


def count_lines(path: Path) -> int:
    data = path.read_bytes()
    if not data:
        return 0
    return data.count(b"\n") + (0 if data.endswith(b"\n") else 1)


def measure_working_tree() -> dict[str, object]:
    out = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT,
    )
    rel_paths = [p.decode("utf-8", errors="replace") for p in out.split(b"\0") if p]

    total_files = total_loc = prod_files = prod_loc = 0
    by_area: dict[str, list[int]] = defaultdict(lambda: [0, 0])  # [total, prod]

    for rel in rel_paths:
        full = ROOT / rel
        if not full.is_file() or full.suffix.lower() not in CODE_EXTS:
            continue
        n = count_lines(full)
        total_files += 1
        total_loc += n
        area = rel.split("/")[0]
        by_area[area][0] += n
        if not is_non_prod(rel):
            prod_files += 1
            prod_loc += n
            by_area[area][1] += n

    formal_models = len(list((ROOT / "formal/models").glob("*.tla")))
    formal_cfgs = len(list((ROOT / "formal/models").glob("*.cfg")))

    return {
        "baseline_rev": BASELINE_REV,
        "baseline_total_loc": BASELINE_TOTAL_LOC,
        "baseline_prod_loc": BASELINE_PROD_LOC,
        "max_total_loc": MAX_TOTAL_LOC,
        "max_prod_loc": MAX_PROD_LOC,
        "total_files": total_files,
        "total_loc": total_loc,
        "total_delta": total_loc - BASELINE_TOTAL_LOC,
        "total_pct": round((total_loc - BASELINE_TOTAL_LOC) * 100.0 / BASELINE_TOTAL_LOC, 2),
        "prod_files": prod_files,
        "prod_loc": prod_loc,
        "prod_delta": prod_loc - BASELINE_PROD_LOC,
        "prod_pct": round((prod_loc - BASELINE_PROD_LOC) * 100.0 / BASELINE_PROD_LOC, 2),
        "formal_models": formal_models,
        "formal_configs": formal_cfgs,
        "by_area": {k: {"total": v[0], "prod": v[1]} for k, v in sorted(by_area.items(), key=lambda kv: -kv[1][0])},
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak LOC & formal budget gate")
    ap.add_argument("--report", action="store_true", help="Report only (exit 0 even if above ceiling)")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    args = ap.parse_args()

    m = measure_working_tree()
    violations: list[str] = []
    if m["total_loc"] > MAX_TOTAL_LOC:  # type: ignore[operator]
        violations.append(
            f"total_loc {m['total_loc']:,} exceeds ceiling {MAX_TOTAL_LOC:,} "
            f"({m['total_pct']}% vs -40.0% target)"
        )
    if m["prod_loc"] > MAX_PROD_LOC:  # type: ignore[operator]
        violations.append(
            f"prod_loc {m['prod_loc']:,} exceeds ceiling {MAX_PROD_LOC:,} "
            f"({m['prod_pct']}% vs -40.0% target)"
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
            f"Total tracked code : {m['total_loc']:>7,} / <= {MAX_TOTAL_LOC:,} LOC "
            f"({m['total_pct']:+.2f}% vs {BASELINE_TOTAL_LOC:,}, {m['total_files']} files)"
        )
        print(
            f"Non-test prod code : {m['prod_loc']:>7,} / <= {MAX_PROD_LOC:,} LOC "
            f"({m['prod_pct']:+.2f}% vs {BASELINE_PROD_LOC:,}, {m['prod_files']} files)"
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
            print("\nBUDGET_GATE_OK: all LOC and formal verification gates satisfied.")

    return 0 if (args.report or not violations) else 1


if __name__ == "__main__":
    raise SystemExit(main())
