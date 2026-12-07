#!/usr/bin/env python3
"""Fail-closed production exclusion audit for shipped Regents Cloak macOS bundles.

Verifies that a production `Cloak.app` contains:
1. Zero Shielded Wallet / RAILGUN / Privacy Pools / USB Hardware Custody Mach-O
   symbols in `RegentsCloak` and `cloak` (`nm -gU`).
2. Zero dev-only helpers, JavaScript SDK bundles, Node/Bun worker runtimes,
   Groth16/ZK proving artifacts (`.zkey`, `.wasm`, `.r1cs`, `.ptau`), or
   shielded-wallet resource/notice files anywhere inside the bundle.
3. Zero unexpected dynamic library links (`otool -L`) to wallet/node runtimes.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

FORBIDDEN_SYMBOL_RE = re.compile(
    r"(ShieldedWallet|RAILGUN|Railgun|ShieldedHardware|ShieldedMacUSB|PrivacyPools|PrivacyPoolV2|0xbow|LeanSphincs|LeanSPHINCS|lean_vm|FramesAccount|FramesEncoder|Eip8141|Eip8250|Eip8288|Daisugi|PqFrames|PqSigner|LeanPcs|Whir|PcsClaim|PrivacyRail)",
    re.IGNORECASE,
)

FORBIDDEN_FILENAME_EXACT = {
    "cloak-wallet",
    "cloak-wallet-testchain",
    "cloak-privacy-pools",
    "cloak-pq-frames",
    "cloak-lean-bench",
    "shielded-wallet-notices.txt",
    "node",
    "bun",
    "deno",
    "rapidsnark",
    "snarkjs",
}

FORBIDDEN_PATH_SUBSTRINGS = (
    "shielded-wallet",
    "shielded_wallet",
    "privacy-pools",
    "privacy_pools",
    "@0xbow",
    "0xbow",
    "@kohaku-eth",
    "kohaku-railgun",
    "kohaku-privacy-pools",
    "leansphincs",
    "lean_vm",
    "daisugi",
    "eip8141",
    "pq-frames",
    "pq_frames",
    "lean-interop",
    "lean_interop",
    "lean-pcs",
    "lean_pcs",
    "privacy-rail",
    "privacy_rail",
    "snarkjs",
    "circomlib",
    "railgun",
)

FORBIDDEN_EXTENSIONS = {
    ".zkey",
    ".wasm",
    ".r1cs",
    ".ptau",
    ".circom",
}

FORBIDDEN_DYLIB_RE = re.compile(
    r"(libnode|libbun|cloak-wallet|privacy-pools|railgun|rapidsnark|lean_vm|leansphincs|lean[-_]interop|lean[-_]pcs|pcs_claim)",
    re.IGNORECASE,
)


def audit_bundle(app_path: Path) -> list[str]:
    violations: list[str] = []
    if not app_path.is_dir():
        return [f"Bundle path does not exist or is not a directory: {app_path}"]

    # 1. Mach-O global symbol check on main executables.
    for rel_bin in ("Contents/MacOS/RegentsCloak", "Contents/MacOS/cloak"):
        bin_path = app_path / rel_bin
        if not bin_path.is_file():
            violations.append(f"Missing expected executable: {rel_bin}")
            continue
        nm = subprocess.run(
            ["nm", "-gU", str(bin_path)],
            capture_output=True,
            text=True,
            check=False,
        )
        if nm.returncode != 0:
            violations.append(f"nm -gU failed on {rel_bin} (exit {nm.returncode}): {nm.stderr.strip()}")
        else:
            leaked = [line for line in nm.stdout.splitlines() if FORBIDDEN_SYMBOL_RE.search(line)]
            if leaked:
                sample = "; ".join(leaked[:5])
                violations.append(
                    f"{rel_bin} exports {len(leaked)} forbidden shielded-wallet/privacy-pools symbols (sample: {sample})"
                )

        otool = subprocess.run(
            ["otool", "-L", str(bin_path)],
            capture_output=True,
            text=True,
            check=False,
        )
        if otool.returncode != 0:
            violations.append(f"otool -L failed on {rel_bin} (exit {otool.returncode}): {otool.stderr.strip()}")
        else:
            for line in otool.stdout.splitlines()[1:]:
                if FORBIDDEN_DYLIB_RE.search(line):
                    violations.append(f"{rel_bin} links forbidden library: {line.strip()}")

    # 2. Recursive bundle-content audit (helpers, JS SDKs, worker runtimes, ZK artifacts).
    for root, dirs, files in os.walk(app_path):
        rel_root = Path(root).relative_to(app_path)
        for entry in list(dirs) + list(files):
            rel_entry = (rel_root / entry).as_posix()
            lower_rel = rel_entry.lower()
            lower_name = entry.lower()
            suffix = Path(entry).suffix.lower()

            if lower_name in FORBIDDEN_FILENAME_EXACT:
                violations.append(f"Forbidden helper/runtime file inside production bundle: {rel_entry}")
                continue
            if suffix in FORBIDDEN_EXTENSIONS:
                violations.append(f"Forbidden ZK/WASM artifact inside production bundle: {rel_entry}")
                continue
            matched_sub = next((s for s in FORBIDDEN_PATH_SUBSTRINGS if s in lower_rel), None)
            if matched_sub is not None:
                violations.append(
                    f"Forbidden shielded-wallet/SDK resource inside production bundle ({matched_sub}): {rel_entry}"
                )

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
    print(f"PROD_EXCLUSION_OK: {app_path} (0 forbidden symbols, 0 wallet/SDK/worker/ZK artifacts)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
