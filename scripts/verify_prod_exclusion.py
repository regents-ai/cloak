#!/usr/bin/env python3
"""Fail-closed production exclusion audit for shipped Regents Cloak v0.9+ macOS bundles.

Verifies that a production `Cloak.app` contains:
1. Zero dev-only testchain helpers (`cloak-wallet-testchain`, `cloak-pq-frames`, `cloak-lean-bench`)
   or unshipped JS SDK bundles, Node/Bun worker runtimes, or Groth16/ZK proving artifacts
   (`.zkey`, `.wasm`, `.r1cs`, `.ptau`, `.circom`) anywhere inside the bundle.
2. Zero unexpected dynamic library links (`otool -L`) to node/bun/rapidsnark/lean dev runtimes.
Note: `cloak-wallet` and `Shielded-Wallet-Notices.txt` are intentionally shipped in v0.9.0+ Anon Funds.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

FORBIDDEN_FILENAME_EXACT = {
    "cloak-wallet-testchain",
    "cloak-privacy-pools",
    "cloak-pq-frames",
    "cloak-lean-bench",
    "node",
    "bun",
    "deno",
    "rapidsnark",
    "snarkjs",
}

FORBIDDEN_PATH_SUBSTRINGS = (
    "testchain",
    "@0xbow",
    "@kohaku-eth",
    "kohaku-railgun",
    "kohaku-privacy-pools",
    "snarkjs",
    "circomlib",
    "lean-interop",
    "lean_interop",
    "lean-pcs",
    "lean_pcs",
)

FORBIDDEN_EXTENSIONS = {
    ".zkey",
    ".wasm",
    ".r1cs",
    ".ptau",
    ".circom",
}

FORBIDDEN_DYLIB_RE = re.compile(
    r"(libnode|libbun|rapidsnark|lean_vm|leansphincs|lean[-_]interop|lean[-_]pcs|pcs_claim)",
    re.IGNORECASE,
)


def audit_bundle(app_path: Path) -> list[str]:
    violations: list[str] = []
    if not app_path.is_dir():
        return [f"Bundle path does not exist or is not a directory: {app_path}"]

    for rel_bin in ("Contents/MacOS/RegentsCloak", "Contents/MacOS/cloak"):
        bin_path = app_path / rel_bin
        if not bin_path.is_file():
            violations.append(f"Missing expected executable: {rel_bin}")
            continue
        otool = subprocess.run(["otool", "-L", str(bin_path)], capture_output=True, text=True, check=False)
        if otool.returncode != 0:
            violations.append(f"otool -L failed on {rel_bin} (exit {otool.returncode}): {otool.stderr.strip()}")
        else:
            for line in otool.stdout.splitlines()[1:]:
                if FORBIDDEN_DYLIB_RE.search(line):
                    violations.append(f"{rel_bin} links forbidden library: {line.strip()}")

    for root, dirs, files in os.walk(app_path):
        rel_root = Path(root).relative_to(app_path)
        for entry in list(dirs) + list(files):
            rel_entry = (rel_root / entry).as_posix()
            lower_rel = rel_entry.lower()
            lower_name = entry.lower()
            suffix = Path(entry).suffix.lower()
            if lower_name in FORBIDDEN_FILENAME_EXACT:
                violations.append(f"Forbidden dev helper/runtime inside production bundle: {rel_entry}")
            elif suffix in FORBIDDEN_EXTENSIONS:
                violations.append(f"Forbidden ZK/WASM artifact inside production bundle: {rel_entry}")
            else:
                matched_sub = next((s for s in FORBIDDEN_PATH_SUBSTRINGS if s in lower_rel), None)
                if matched_sub is not None:
                    violations.append(f"Forbidden dev/SDK resource inside production bundle ({matched_sub}): {rel_entry}")

    return violations


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: verify_prod_exclusion.py <path/to/Cloak.app>", file=sys.stderr)
        return 2
    app_path = Path(sys.argv[1]).resolve()
    violations = audit_bundle(app_path)
    if violations:
        print(f"PROD_EXCLUSION_FAILED ({len(violations)} violation(s)) for {app_path}:", file=sys.stderr)
        for v in violations:
            print(f"  - {v}", file=sys.stderr)
        return 1
    print(f"PROD_EXCLUSION_OK: {app_path} (0 dev testchain/JS-worker/ZK artifacts)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
