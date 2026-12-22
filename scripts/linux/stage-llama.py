#!/usr/bin/env python3
"""Stage pinned official Linux llama.cpp server, CPU backends, and optional GPU backend."""
from __future__ import annotations

import argparse, stat, sys
from pathlib import Path
from tempfile import TemporaryDirectory

from _stage_common import default_arch, download_verified, extract_tar_members

TAG = "b13595"
ROCM_FALLBACK_TAG = "b13468"
RELEASE_BASE = "https://github.com/ggml-org/llama.cpp/releases/download"
LICENSE_URL = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"

# Official SHA-256 digests published on ggml-org/llama.cpp b13595 (commit 3f463db4).
# Ubuntu ROCm retains b13468 fallback because b13595 omits Ubuntu ROCm release tarballs.
ASSETS: dict[tuple[str, str], tuple[str, str, str]] = {
    ("x64", "vulkan"): (
        TAG,
        f"llama-{TAG}-bin-ubuntu-vulkan-x64.tar.gz",
        "6da533fbf3d2b75721c83e6cc47e0b2f358b5d9323d62fafb80b1206ff3415a6",
    ),
    ("arm64", "vulkan"): (
        TAG,
        f"llama-{TAG}-bin-ubuntu-vulkan-arm64.tar.gz",
        "f66d5aebad7c3af659aa7d8bd69206a995d214fcadc85c9a122160f840c9ca17",
    ),
    ("x64", "cpu"): (
        TAG,
        f"llama-{TAG}-bin-ubuntu-x64.tar.gz",
        "a7a16bb3e3af3a8a4e88c279bc6b7edcb3de1b3d1246dc021cc6a6b147eb03fc",
    ),
    ("arm64", "cpu"): (
        TAG,
        f"llama-{TAG}-bin-ubuntu-arm64.tar.gz",
        "c89b0fced0229d879a29b392ddb56dd1d384ea6c8ad441bde88175ddaec1af14",
    ),
    ("x64", "cuda-12.8"): (
        TAG,
        f"llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz",
        "81dc73a167603ab9ecbef374ab4ee0054f330e8a0f509aac84c44907e93e9297",
    ),
    ("x64", "rocm"): (
        ROCM_FALLBACK_TAG,
        f"llama-{ROCM_FALLBACK_TAG}-bin-ubuntu-rocm-10.0-x64.tar.gz",
        "edc8af6129f54553980025ff7c65c05a00298c6328b9cc5c8d794b13c5f66dda",
    ),
}
CUDART_ASSETS: dict[tuple[str, str], tuple[str, str, str]] = {
    ("x64", "cuda-12.8"): (
        TAG,
        f"cudart-llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz",
        "6076f9c926c24ca7ad6b4e69dd02927fa2dc8ecb50bd3aaa1f612a18500e969f",
    ),
}


def stage(output: Path, arch: str, backend: str, include_cudart: bool) -> None:
    key = (arch, backend)
    if key not in ASSETS:
        supported = ", ".join(f"{a}/{b}" for a, b in sorted(ASSETS))
        raise ValueError(f"Unsupported arch/backend {arch}/{backend}. Supported: {supported}")
    asset_tag, filename, digest = ASSETS[key]
    output.mkdir(parents=True, exist_ok=True)
    vulkan_dir = output / "vulkan"

    def pick(isolate_vulkan: bool):
        def _select(_name: str, base: str) -> Path | None:
            if base.startswith("libggml-vulkan.so"):
                return vulkan_dir if isolate_vulkan else output
            if base in ("llama-server", "LICENSE") or base.endswith(".so") or ".so." in base:
                return output
            return None
        return _select

    with TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        packs = [(asset_tag, filename, digest, backend == "vulkan")]
        if include_cudart and key in CUDART_ASSETS:
            packs.append((*CUDART_ASSETS[key], False))
        extracted: list[str] = []
        for pack_tag, pack_name, pack_sha, isolate_vk in packs:
            archive = tmp_dir / pack_name
            print(f"Downloading {pack_name} ({pack_tag}, pinned SHA-256 verified)...")
            download_verified(
                f"{RELEASE_BASE}/{pack_tag}/{pack_name}",
                pack_sha,
                archive,
                user_agent="RegentsCloak-Stage/0.9.4",
                timeout=120,
            )
            extracted.extend(extract_tar_members(archive, output, pick(isolate_vk), {"llama-server"}))
        license_path = tmp_dir / "LICENSE"
        download_verified(LICENSE_URL, LICENSE_SHA, license_path, user_agent="RegentsCloak-Stage/0.9.4", timeout=120)
        (output / "LICENSE-llama.cpp").write_bytes(license_path.read_bytes())

    server_bin = output / "llama-server"
    if not server_bin.is_file():
        raise RuntimeError(f"Staged archive did not contain llama-server in {output}")
    server_bin.chmod(server_bin.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    print(f"Staged {len(extracted)} file(s) into {output} ({arch}/{backend}).")


def main() -> int:
    parser = argparse.ArgumentParser(description="Stage pinned llama.cpp Linux binaries with SHA-256 verification.")
    parser.add_argument("output", type=Path, help="Destination directory (e.g. windows/src-tauri/target/llama-runtime)")
    parser.add_argument("--arch", choices=("x64", "arm64"), default=default_arch())
    parser.add_argument("--backend", choices=("vulkan", "cpu", "cuda-12.8", "rocm"), default="vulkan")
    parser.add_argument("--include-cudart", action="store_true", help="Also stage cudart shared libs for cuda-12.8")
    args = parser.parse_args()
    stage(args.output, args.arch, args.backend, args.include_cudart)
    return 0


if __name__ == "__main__":
    sys.exit(main())
