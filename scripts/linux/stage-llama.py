#!/usr/bin/env python3
"""Stage pinned official Linux llama.cpp server, CPU backends, and optional GPU backend."""
from __future__ import annotations

import argparse
import hashlib
import platform
import shutil
import stat
import sys
import tarfile
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory

TAG = "b12858"
RELEASE_BASE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}"
LICENSE_URL = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"

# Official SHA-256 digests published on the ggml-org/llama.cpp b12858 release.
ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "vulkan"): (
        f"llama-{TAG}-bin-ubuntu-vulkan-x64.tar.gz",
        "b7ff62e5e1a005d7cd1fdd6dd3046d1f17a7dad7df65b6bb70b0a5b256cf0539",
    ),
    ("arm64", "vulkan"): (
        f"llama-{TAG}-bin-ubuntu-vulkan-arm64.tar.gz",
        "d751fbd4c7d254156f9308960ace79777e4e10644c08658668483474fed9b89f",
    ),
    ("x64", "cpu"): (
        f"llama-{TAG}-bin-ubuntu-x64.tar.gz",
        "ad3157ecc1cc5be078d3b3928b425bd57dfea1b180e5788cc11bf3571aa9ece6",
    ),
    ("arm64", "cpu"): (
        f"llama-{TAG}-bin-ubuntu-arm64.tar.gz",
        "634b54622a0e30adea1e1b602b8fadb5ef68f77b1a6e29c0d50f4f9db6d55e5c",
    ),
    ("x64", "cuda-12.8"): (
        f"llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz",
        "1fcf3e855342092dbecc4146a7f018a8825a521abb74182694dba1b2b983a844",
    ),
    ("x64", "rocm"): (
        f"llama-{TAG}-bin-ubuntu-rocm-10.0-x64.tar.gz",
        "4bc13318e0b043123d1e3c4bfd469e217ef825d9fb97fcbe657ef9b9733eefb8",
    ),
}

CUDART_ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "cuda-12.8"): (
        f"cudart-llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz",
        "8b5f8a33ff1987573b5aff6645aa4fab05e407322e9cc8cd8acf671c600e9a88",
    ),
}

KEEP_PREFIXES = (
    "llama-server",
    "libllama.so",
    "libggml.so",
    "libggml-base.so",
    "libggml-cpu",
    "libggml-cuda.so",
    "libggml-hip.so",
    "libggml-rpc.so",
    "libmtmd.so",
    "libcudart.so",
    "libcublas",
    "LICENSE",
)


def default_arch() -> str:
    machine = platform.machine().lower()
    if machine in ("aarch64", "arm64"):
        return "arm64"
    return "x64"


def download_verified(url: str, expected_sha256: str, dest: Path) -> None:
    req = urllib.request.Request(url, headers={"User-Agent": "RegentsCloak-Stage/0.6.4"})
    with urllib.request.urlopen(req, timeout=120) as response, dest.open("wb") as out:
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


def should_keep(basename: str) -> bool:
    return any(basename == prefix or basename.startswith(prefix) for prefix in KEEP_PREFIXES)


def extract_runtime(archive_path: Path, output: Path, isolate_vulkan: bool) -> list[str]:
    extracted: list[str] = []
    vulkan_dir = output / "vulkan"
    if isolate_vulkan:
        vulkan_dir.mkdir(parents=True, exist_ok=True)

    with tarfile.open(archive_path, "r:gz") as tar:
        members = tar.getmembers()
        for member in members:
            if not (member.isfile() or member.issym()):
                continue
            basename = Path(member.name).name
            if not basename or basename in (".", "..") or "/" in basename or "\\" in basename:
                continue

            is_vulkan_lib = basename.startswith("libggml-vulkan.so")
            if not (should_keep(basename) or is_vulkan_lib):
                continue

            target_dir = vulkan_dir if (isolate_vulkan and is_vulkan_lib) else output
            dest = target_dir / basename

            if member.issym():
                link_target = Path(member.linkname).name
                if dest.exists() or dest.is_symlink():
                    dest.unlink()
                dest.symlink_to(link_target)
                extracted.append(str(dest.relative_to(output)))
            else:
                src = tar.extractfile(member)
                if src is None:
                    continue
                with src, dest.open("wb") as out:
                    shutil.copyfileobj(src, out)
                mode = 0o755 if (basename == "llama-server" or (member.mode & 0o111)) else 0o644
                dest.chmod(mode)
                extracted.append(str(dest.relative_to(output)))
    return extracted


def stage(output: Path, arch: str, backend: str, include_cudart: bool) -> None:
    key = (arch, backend)
    if key not in ASSETS:
        supported = ", ".join(f"{a}/{b}" for a, b in sorted(ASSETS))
        raise ValueError(f"Unsupported arch/backend {arch}/{backend}. Supported: {supported}")

    filename, digest = ASSETS[key]
    output.mkdir(parents=True, exist_ok=True)

    with TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        archive = tmp_dir / filename
        print(f"Downloading {filename} (pinned SHA-256 verified)...")
        download_verified(f"{RELEASE_BASE}/{filename}", digest, archive)
        extracted = extract_runtime(archive, output, isolate_vulkan=(backend == "vulkan"))

        if include_cudart and key in CUDART_ASSETS:
            rt_name, rt_sha = CUDART_ASSETS[key]
            rt_archive = tmp_dir / rt_name
            print(f"Downloading {rt_name} (pinned SHA-256 verified)...")
            download_verified(f"{RELEASE_BASE}/{rt_name}", rt_sha, rt_archive)
            extracted.extend(extract_runtime(rt_archive, output, isolate_vulkan=False))

        license_path = tmp_dir / "LICENSE"
        download_verified(LICENSE_URL, LICENSE_SHA, license_path)
        (output / "LICENSE-llama.cpp").write_bytes(license_path.read_bytes())

    server_bin = output / "llama-server"
    if not server_bin.is_file():
        raise RuntimeError(f"Staged archive did not contain llama-server in {output}")
    server_bin.chmod(server_bin.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    print(f"Staged {len(extracted)} file(s) into {output} ({arch}/{backend}).")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Stage pinned llama.cpp Linux binaries with SHA-256 verification."
    )
    parser.add_argument("output", type=Path, help="Destination directory (e.g. windows/src-tauri/target/llama-runtime)")
    parser.add_argument(
        "--arch",
        choices=("x64", "arm64"),
        default=default_arch(),
        help="Target Linux architecture (default: host arch)",
    )
    parser.add_argument(
        "--backend",
        choices=("vulkan", "cpu", "cuda-12.8", "rocm"),
        default="vulkan",
        help="llama.cpp backend pack to stage (default: vulkan)",
    )
    parser.add_argument(
        "--include-cudart",
        action="store_true",
        help="Also stage matching cudart shared libraries when --backend cuda-12.8 is selected",
    )
    args = parser.parse_args()
    stage(args.output, args.arch, args.backend, args.include_cudart)
    return 0


if __name__ == "__main__":
    sys.exit(main())
