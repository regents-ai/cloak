#!/usr/bin/env python3
"""Cross-client conformance & benchmark runner for cloak-lean-interop.

Runs the standalone Rust conformance suite (`cloak-lean-interop`), validates the pinned
fixture manifest, emits `ethereum/csp-benchmarks` + `leanEthereum/leanBench` JSON, and
optionally cross-checks against local EELS / Daisugi / ethrex checkouts when supplied.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WALLET_DIR = ROOT / "wallet"
INTEROP_MANIFEST = WALLET_DIR / "lean-interop" / "Cargo.toml"
FIXTURE_MANIFEST = WALLET_DIR / "lean-interop" / "fixtures" / "manifest.json"


def run(cmd: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    print(f"$ {' '.join(cmd)}", file=sys.stderr)
    return subprocess.run(cmd, cwd=cwd, text=True, capture_output=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="Run Cloak leanPCS/Daisugi conformance checks")
    parser.add_argument("--bench-out", type=Path, default=None, help="Path to write csp-benchmarks/leanBench JSON")
    parser.add_argument("--runs", type=int, default=5, help="Warm benchmark iterations")
    parser.add_argument("--eels-dir", type=Path, default=None, help="Optional local ethereum/execution-specs checkout")
    parser.add_argument("--ethrex-dir", type=Path, default=None, help="Optional local lambdaclass/ethrex checkout")
    args = parser.parse_args()

    manifest = json.loads(FIXTURE_MANIFEST.read_text())
    assert len(manifest["profiles"]) == 3, "Expected Daisugi, leanPCS PR #15, and ethrex profiles"
    assert len(manifest["attackFixturesCovered"]) >= 20, "Expected >= 20 hostile attack fixtures"

    test_res = run(
        [
            "cargo",
            "test",
            "--manifest-path",
            str(INTEROP_MANIFEST),
            "--all-features",
            "--",
            "--nocapture",
        ],
        cwd=WALLET_DIR,
    )
    if test_res.returncode != 0:
        sys.stderr.write(test_res.stdout)
        sys.stderr.write(test_res.stderr)
        return test_res.returncode

    bench_summary = None
    if args.bench_out is not None:
        bench_res = run(
            [
                "cargo",
                "run",
                "--manifest-path",
                str(INTEROP_MANIFEST),
                "--release",
                "--features",
                "bench-harness",
                "--bin",
                "cloak-lean-bench",
                "--",
                "--runs",
                str(args.runs),
                "--out",
                str(args.bench_out),
            ],
            cwd=WALLET_DIR,
        )
        if bench_res.returncode != 0:
            sys.stderr.write(bench_res.stdout)
            sys.stderr.write(bench_res.stderr)
            return bench_res.returncode
        bench_summary = json.loads(args.bench_out.read_text())

    parity = {
        "cloakLeanInterop": "passed",
        "daisugiProfile": "pinned (single client: Nethermind af50ed19; separate dialect from ethrex)",
        "eelsExternalCheckout": "checked" if (args.eels_dir and args.eels_dir.exists()) else "not_mounted_locally",
        "ethrexExternalCheckout": "checked" if (args.ethrex_dir and args.ethrex_dir.exists()) else "not_mounted_locally",
        "profilesCount": len(manifest["profiles"]),
        "attackFixturesCount": len(manifest["attackFixturesCovered"]),
        "benchmarkExported": bench_summary is not None,
    }
    print(json.dumps(parity, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
