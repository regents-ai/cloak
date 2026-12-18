#!/usr/bin/env python3
"""Stage pinned official Tor Project Linux Expert Bundle (tor + bundled .so* libraries)."""
from __future__ import annotations

import argparse, os, platform, stat, subprocess, sys
from pathlib import Path
from tempfile import TemporaryDirectory

from _stage_common import default_arch, download_verified, extract_tar_members

TOR_BUNDLE_VERSION = "16.0.4"
EXPECTED_TOR_VERSION = "0.4.9.18"
ARCHIVE_BASE = f"https://archive.torproject.org/tor-package-archive/torbrowser/{TOR_BUNDLE_VERSION}"

# Official SHA-256 digests from sha256sums-signed-build.txt for Tor Browser 16.0.4.
ASSETS: dict[str, tuple[str, str]] = {
    "x64": (f"tor-expert-bundle-linux-x86_64-{TOR_BUNDLE_VERSION}.tar.gz", "a5ac5838df392c793e98170ff86b4de01d85e9ac11a6471e5c8b6b60c83fc6c7"),
    "arm64": (f"tor-expert-bundle-linux-aarch64-{TOR_BUNDLE_VERSION}.tar.gz", "e0d3c391e5e94a9052e2a88c3d37548923b6f4a1b6011645d399a0ee7932ce98"),
}


def select_tor_member(output: Path):
    def _select(member_name: str, _basename: str) -> Path | None:
        parts = Path(member_name.lstrip("./")).parts
        if len(parts) == 2 and parts[0] == "tor" and (parts[1] == "tor" or parts[1].endswith(".so") or ".so." in parts[1]):
            return output
        return None
    return _select


def stage(output: Path, arch: str) -> None:
    if arch not in ASSETS:
        raise ValueError(f"Unsupported Linux Tor arch {arch!r}. Supported: {', '.join(sorted(ASSETS))}")
    filename, digest = ASSETS[arch]
    output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory() as tmp:
        archive = Path(tmp) / filename
        print(f"Downloading {filename} (pinned SHA-256 verified)...")
        download_verified(f"{ARCHIVE_BASE}/{filename}", digest, archive, user_agent="RegentsCloak-Stage/0.9.4")
        extracted = extract_tar_members(archive, output, select_tor_member(output), {"tor"})

    tor_bin = output / "tor"
    if not tor_bin.is_file():
        raise RuntimeError(f"Staged Tor archive did not contain tor in {output}")
    tor_bin.chmod(tor_bin.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    if platform.system().lower() == "linux" and default_arch() == arch:
        env = {**os.environ, "LD_LIBRARY_PATH": f"{output}:{os.environ['LD_LIBRARY_PATH']}" if os.environ.get("LD_LIBRARY_PATH") else str(output)}
        res = subprocess.run([str(tor_bin), "--version"], env=env, check=True, capture_output=True, text=True, timeout=15)
        version_line = (res.stdout or res.stderr).strip().splitlines()[0]
        if EXPECTED_TOR_VERSION not in version_line:
            raise RuntimeError(f"Unexpected Tor version output: {version_line!r} (expected {EXPECTED_TOR_VERSION})")
        print(f"Verified standalone Tor binary: {version_line}")
    print(f"Staged {len(extracted)} Tor file(s) into {output} ({arch}).")


def main() -> int:
    parser = argparse.ArgumentParser(description="Stage pinned Tor Project Linux Expert Bundle with SHA-256 verification.")
    parser.add_argument("output", type=Path, help="Destination directory (e.g. windows/src-tauri/target/cloud-binaries)")
    parser.add_argument("--arch", choices=("x64", "arm64"), default=default_arch())
    args = parser.parse_args()
    stage(args.output, args.arch)
    return 0


if __name__ == "__main__":
    sys.exit(main())
