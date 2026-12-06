#!/usr/bin/env python3
"""Stage pinned official Tor Project Linux Expert Bundle (tor + bundled .so* libraries)."""
from __future__ import annotations

import argparse
import hashlib
import os
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory

TOR_BUNDLE_VERSION = "16.0.1"
EXPECTED_TOR_VERSION = "0.4.9.16"
ARCHIVE_BASE = (
    f"https://archive.torproject.org/tor-package-archive/torbrowser/{TOR_BUNDLE_VERSION}"
)

# Official SHA-256 digests from sha256sums-signed-build.txt for Tor Browser 16.0.1.
ASSETS: dict[str, tuple[str, str]] = {
    "x64": (
        f"tor-expert-bundle-linux-x86_64-{TOR_BUNDLE_VERSION}.tar.gz",
        "7039cb16060ab22e669852e55774d894b55f25ea8bd0ab7194d3478429a58725",
    ),
    "arm64": (
        f"tor-expert-bundle-linux-aarch64-{TOR_BUNDLE_VERSION}.tar.gz",
        "67040520d44c87ccaaf5aa7df0dc1ff122eb938dbb600ae7722e8b6b75282a4b",
    ),
}


def default_arch() -> str:
    machine = platform.machine().lower()
    if machine in ("aarch64", "arm64"):
        return "arm64"
    return "x64"


def download_verified(url: str, expected_sha256: str, dest: Path) -> None:
    req = urllib.request.Request(url, headers={"User-Agent": "RegentsCloak-Stage/0.7.1"})
    with urllib.request.urlopen(req, timeout=180) as response, dest.open("wb") as out:
        digest = hashlib.sha256()
        while chunk := response.read(1024 * 1024):
            out.write(chunk)
            digest.update(chunk)
    actual = digest.hexdigest()
    if actual != expected_sha256:
        dest.unlink(missing_ok=True)
        raise ValueError(
            f"SHA-256 mismatch for {url}: expected {expected_sha256}, got {actual}"
        )


def is_bundled_tor_member(member_name: str) -> bool:
    normalized = member_name.lstrip("./")
    parts = Path(normalized).parts
    if len(parts) != 2 or parts[0] != "tor":
        return False
    basename = parts[1]
    if basename == "tor":
        return True
    return basename.endswith(".so") or ".so." in basename


def extract_tor(archive_path: Path, output: Path) -> list[str]:
    extracted: list[str] = []
    with tarfile.open(archive_path, "r:gz") as tar:
        for member in tar.getmembers():
            if not (member.isfile() or member.issym()):
                continue
            if not is_bundled_tor_member(member.name):
                continue
            basename = Path(member.name).name
            if not basename or basename in (".", "..") or "/" in basename or "\\" in basename:
                continue
            dest = output / basename
            if member.issym():
                link_target = Path(member.linkname).name
                if dest.exists() or dest.is_symlink():
                    dest.unlink()
                dest.symlink_to(link_target)
                extracted.append(basename)
            else:
                src = tar.extractfile(member)
                if src is None:
                    continue
                with src, dest.open("wb") as out:
                    shutil.copyfileobj(src, out)
                mode = 0o755 if (basename == "tor" or (member.mode & 0o111)) else 0o644
                dest.chmod(mode)
                extracted.append(basename)
    return extracted


def verify_staged_tor(output: Path) -> None:
    tor_bin = output / "tor"
    if not tor_bin.is_file():
        raise RuntimeError(f"Staged Tor archive did not contain tor in {output}")
    tor_bin.chmod(tor_bin.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    # Smoke-check native architecture binaries immediately via LD_LIBRARY_PATH.
    if platform.system().lower() == "linux" and default_arch() == CURRENT_TARGET_ARCH:
        env = os.environ.copy()
        prev = env.get("LD_LIBRARY_PATH", "")
        env["LD_LIBRARY_PATH"] = f"{output}:{prev}" if prev else str(output)
        res = subprocess.run(
            [str(tor_bin), "--version"],
            env=env,
            check=True,
            capture_output=True,
            text=True,
            timeout=15,
        )
        version_line = (res.stdout or res.stderr).strip().splitlines()[0]
        if EXPECTED_TOR_VERSION not in version_line:
            raise RuntimeError(
                f"Unexpected Tor version output: {version_line!r} (expected {EXPECTED_TOR_VERSION})"
            )
        print(f"Verified standalone Tor binary: {version_line}")


CURRENT_TARGET_ARCH = default_arch()


def stage(output: Path, arch: str) -> None:
    global CURRENT_TARGET_ARCH
    CURRENT_TARGET_ARCH = arch
    if arch not in ASSETS:
        raise ValueError(f"Unsupported Linux Tor arch {arch!r}. Supported: {', '.join(sorted(ASSETS))}")
    filename, digest = ASSETS[arch]
    output.mkdir(parents=True, exist_ok=True)

    with TemporaryDirectory() as tmp:
        archive = Path(tmp) / filename
        print(f"Downloading {filename} (pinned SHA-256 verified)...")
        download_verified(f"{ARCHIVE_BASE}/{filename}", digest, archive)
        extracted = extract_tor(archive, output)

    verify_staged_tor(output)
    print(f"Staged {len(extracted)} Tor file(s) into {output} ({arch}).")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Stage pinned Tor Project Linux Expert Bundle with SHA-256 verification."
    )
    parser.add_argument(
        "output",
        type=Path,
        help="Destination directory (e.g. windows/src-tauri/target/cloud-binaries)",
    )
    parser.add_argument(
        "--arch",
        choices=("x64", "arm64"),
        default=default_arch(),
        help="Target Linux architecture (default: host arch)",
    )
    args = parser.parse_args()
    stage(args.output, args.arch)
    return 0


if __name__ == "__main__":
    sys.exit(main())
