"""Shared helpers for SHA-256-verified Linux sidecar staging scripts."""
from __future__ import annotations

import hashlib, platform, shutil, tarfile, urllib.request
from pathlib import Path
from typing import Callable


def default_arch() -> str:
    return "arm64" if platform.machine().lower() in ("aarch64", "arm64") else "x64"


def download_verified(url: str, expected_sha256: str, dest: Path, *, user_agent: str, timeout: int = 180) -> None:
    req = urllib.request.Request(url, headers={"User-Agent": user_agent})
    with urllib.request.urlopen(req, timeout=timeout) as response, dest.open("wb") as out:
        digest = hashlib.sha256()
        while chunk := response.read(1024 * 1024):
            out.write(chunk)
            digest.update(chunk)
    actual = digest.hexdigest()
    if actual != expected_sha256:
        dest.unlink(missing_ok=True)
        raise ValueError(f"SHA-256 mismatch for {url}: expected {expected_sha256}, got {actual}")


def extract_tar_members(
    archive_path: Path, output: Path, select: Callable[[str, str], Path | None], exec_names: set[str],
) -> list[str]:
    extracted: list[str] = []
    with tarfile.open(archive_path, "r:gz") as tar:
        for member in tar.getmembers():
            if not (member.isfile() or member.issym()):
                continue
            basename = Path(member.name).name
            if not basename or basename in (".", "..") or "/" in basename or "\\" in basename:
                continue
            target_dir = select(member.name, basename)
            if target_dir is None:
                continue
            target_dir.mkdir(parents=True, exist_ok=True)
            dest = target_dir / basename
            if member.issym():
                if dest.exists() or dest.is_symlink():
                    dest.unlink()
                dest.symlink_to(Path(member.linkname).name)
            else:
                src = tar.extractfile(member)
                if src is None:
                    continue
                with src, dest.open("wb") as out:
                    shutil.copyfileobj(src, out)
                dest.chmod(0o755 if (basename in exec_names or (member.mode & 0o111)) else 0o644)
            extracted.append(str(dest.relative_to(output)))
    return extracted
