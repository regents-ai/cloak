#!/usr/bin/env python3
"""Fail-closed production exclusion audit for shipped Regents Cloak v0.9+ macOS bundles.

Verifies that a production `Cloak.app` contains:
1. Zero dev-only testchain helpers (`cloak-wallet-testchain`, `cloak-pq-frames`, `cloak-lean-bench`)
   or unshipped JS SDK bundles, Node/Bun worker runtimes, or Groth16/ZK proving artifacts
   (`.zkey`, `.wasm`, `.r1cs`, `.ptau`, `.circom`) anywhere inside the bundle.
2. Zero unexpected dynamic library links (`otool -L`) to node/bun/rapidsnark/lean dev runtimes.
Note: `cloak-wallet`, `Shielded-Wallet-Notices.txt`, and public Aztec Sandbox/Testnet UI/engine
symbols + `aztec.png` logo are intentionally shipped in v0.11.2+ Private; optional runtime packs
(`cloak-aztec-helper`, `barretenberg`, `aztec-pxe`, `@aztec-labs`, `@aztec-foundation`,
`anon_funds_aztec`, `bb`, `bn254_g1.dat`) and `cloak_aztec_mainnet_audited` remain strictly forbidden.
"""

from __future__ import annotations

import argparse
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
    "cloak-aztec-helper",
    "cloak-seal-helper",
    "seal",
    "seal-cli",
    "bb",
    "bn254_g1.dat",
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
    "anon_funds_aztec",
    "@aztec-labs",
    "@aztec-foundation",
    "barretenberg",
    "aztec-pxe",
    "cloak-seal-helper",
    "anon_funds_seal",
    "seal-cli",
    "seal-mono-repo",
    "sealpool.app",
    "anon_funds_zama",
    "zama-worker",
    "@zama-fhe",
    "tfhe_bg",
)

FORBIDDEN_EXTENSIONS = {
    ".zkey",
    ".wasm",
    ".r1cs",
    ".ptau",
    ".circom",
}

FORBIDDEN_DYLIB_RE = re.compile(
    r"(libnode|libbun|rapidsnark|lean_vm|leansphincs|lean[-_]interop|lean[-_]pcs|pcs_claim|barretenberg|libwebkit2gtk|libgtk-3)",
    re.IGNORECASE,
)

FORBIDDEN_PREVIEW_BYTES_RE = re.compile(
    rb"(cloak_dev_private_funds|dev-private-funds|cloak-aztec-helper|@aztec-labs|@aztec-foundation|barretenberg|aztec-pxe|cloak_aztec_mainnet_audited|cloak_seal_helper|cloak_seal_mainnet_audited|cloak_zama_mainnet_audited)",
    re.IGNORECASE,
)
DIST_SCAN_EXTS = {".js", ".mjs", ".cjs", ".html", ".css"}


def _is_oss_notice_file(path: Path) -> bool:
    name = path.name.lower()
    return (
        name == "shielded-wallet-notices.txt"
        or name.startswith("license")
        or name.startswith("third_party")
        or name.startswith("notices")
    )


def scan_bytes_for_preview_leaks(file_path: Path, label: str) -> list[str]:
    try:
        raw = file_path.read_bytes()
    except OSError as exc:
        return [f"Could not read {label} for dev-preview exclusion scan: {exc}"]
    hits = sorted({m.group(0).decode("utf-8", errors="replace").lower() for m in FORBIDDEN_PREVIEW_BYTES_RE.finditer(raw)})
    if not hits:
        return []
    return [f"Forbidden dev-only Private Funds preview token(s) in {label}: {', '.join(hits)}"]


def audit_dist_dir(dist_dir: Path) -> list[str]:
    if not dist_dir.is_dir():
        return [f"Dist directory does not exist: {dist_dir}"]
    violations: list[str] = []
    for root, _, files in os.walk(dist_dir):
        for fname in files:
            fpath = Path(root) / fname
            if fpath.suffix.lower() not in DIST_SCAN_EXTS:
                continue
            rel = fpath.relative_to(dist_dir).as_posix()
            violations.extend(scan_bytes_for_preview_leaks(fpath, f"dist/{rel}"))
    return violations


def _detect_platform_and_bins(app_path: Path, platform: str) -> tuple[str, list[str], bool]:
    """Return `(resolved_platform, required_rel_bins, is_gpui_bundle)`."""
    if platform == "auto":
        if (app_path / "Contents/MacOS/cloak-desktop").is_file() or (app_path / "Contents/MacOS/RegentsCloak").is_file():
            platform = "macos"
        elif (app_path / "usr/bin/cloak-desktop").is_file():
            platform = "linux"
        elif (app_path / "cloak-desktop.exe").is_file():
            platform = "windows"
        else:
            platform = "macos"

    if platform == "linux":
        return ("linux", ["usr/bin/cloak-desktop"], True)
    if platform == "windows":
        return ("windows", ["cloak-desktop.exe"], True)

    if (app_path / "Contents/MacOS/cloak-desktop").is_file():
        return ("macos", ["Contents/MacOS/cloak-desktop"], True)
    return ("macos", ["Contents/MacOS/RegentsCloak", "Contents/MacOS/cloak"], False)


def _audit_dynamic_links(bin_path: Path, rel_bin: str, platform: str) -> list[str]:
    violations: list[str] = []
    if platform == "macos" and sys.platform == "darwin":
        otool = subprocess.run(["otool", "-L", str(bin_path)], capture_output=True, text=True, check=False)
        if otool.returncode != 0:
            violations.append(f"otool -L failed on {rel_bin} (exit {otool.returncode}): {otool.stderr.strip()}")
        else:
            for line in otool.stdout.splitlines()[1:]:
                if FORBIDDEN_DYLIB_RE.search(line):
                    violations.append(f"{rel_bin} links forbidden library: {line.strip()}")
    elif platform == "linux" and sys.platform.startswith("linux"):
        ldd = subprocess.run(["ldd", str(bin_path)], capture_output=True, text=True, check=False)
        if ldd.returncode == 0:
            for line in ldd.stdout.splitlines():
                if FORBIDDEN_DYLIB_RE.search(line):
                    violations.append(f"{rel_bin} links forbidden library: {line.strip()}")
    return violations


def audit_bundle(
    app_path: Path,
    *,
    platform: str = "auto",
    tauri_bin: Path | None = None,
    dist_dir: Path | None = None,
) -> list[str]:
    violations: list[str] = []
    if not app_path.is_dir():
        return [f"Bundle path does not exist or is not a directory: {app_path}"]

    resolved_platform, required_bins, is_gpui = _detect_platform_and_bins(app_path, platform)

    for rel_bin in required_bins:
        bin_path = app_path / rel_bin
        if not bin_path.is_file():
            violations.append(f"Missing expected executable: {rel_bin}")
            continue
        violations.extend(_audit_dynamic_links(bin_path, rel_bin, resolved_platform))
        violations.extend(scan_bytes_for_preview_leaks(bin_path, rel_bin))

    # Also scan staged GPUI helper binaries when present.
    if is_gpui:
        helper_dirs = (
            ("Contents/Helpers", "Contents/MacOS")
            if resolved_platform == "macos"
            else ("usr/lib/regents-cloak", "usr/bin")
            if resolved_platform == "linux"
            else ("binaries",)
        )
        scanned = set(required_bins)
        for hdir in helper_dirs:
            full_dir = app_path / hdir
            if not full_dir.is_dir():
                continue
            for entry in sorted(full_dir.iterdir()):
                if not entry.is_file():
                    continue
                rel = entry.relative_to(app_path).as_posix()
                if rel in scanned or entry.suffix.lower() in {".json", ".txt", ".md", ".plist"}:
                    continue
                scanned.add(rel)
                violations.extend(_audit_dynamic_links(entry, rel, resolved_platform))
                violations.extend(scan_bytes_for_preview_leaks(entry, rel))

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
        for fname in files:
            fpath = Path(root) / fname
            if _is_oss_notice_file(fpath):
                rel_entry = (rel_root / fname).as_posix()
                violations.extend(scan_bytes_for_preview_leaks(fpath, rel_entry))

    if tauri_bin is not None:
        if not tauri_bin.is_file():
            violations.append(f"Missing expected Tauri executable: {tauri_bin}")
        else:
            violations.extend(scan_bytes_for_preview_leaks(tauri_bin, str(tauri_bin)))

    if dist_dir is not None:
        violations.extend(audit_dist_dir(dist_dir))

    return violations


def main() -> int:
    parser = argparse.ArgumentParser(description="Strict production exclusion audit for Regents Cloak 3-OS release bundles (GPUI 0.12+ & legacy).")
    parser.add_argument("app_path", help="Path to production bundle (macOS Cloak.app, Linux AppDir, or Windows staged dir)")
    parser.add_argument(
        "--platform",
        choices=["auto", "macos", "linux", "windows"],
        default="auto",
        help="Target bundle platform layout (default: auto-detect)",
    )
    parser.add_argument("--tauri-bin", type=Path, default=None, help="Optional release Tauri binary to scan for dev preview leaks")
    parser.add_argument("--dist-dir", type=Path, default=None, help="Optional windows/dist directory to scan for dev preview leaks")
    args = parser.parse_args()

    app_path = Path(args.app_path).resolve()
    violations = audit_bundle(app_path, platform=args.platform, tauri_bin=args.tauri_bin, dist_dir=args.dist_dir)
    if violations:
        print(f"PROD_EXCLUSION_FAILED ({len(violations)} violation(s)) for {app_path}:", file=sys.stderr)
        for v in violations:
            print(f"  - {v}", file=sys.stderr)
        return 1
    print(f"PROD_EXCLUSION_OK: {app_path} (0 dev testchain/JS-worker/ZK/preview-rail artifacts)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
