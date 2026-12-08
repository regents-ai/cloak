#!/usr/bin/env python3
"""Stage pinned official Linux llama.cpp server, CPU backends, and optional GPU backend."""
from __future__ import annotations

import argparse, stat, sys
from pathlib import Path
from tempfile import TemporaryDirectory

from _stage_common import default_arch, download_verified, extract_tar_members

TAG = "b12858"
RELEASE_BASE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}"
LICENSE_URL = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"

# Official SHA-256 digests published on the ggml-org/llama.cpp b12858 release.
ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-x64.tar.gz", "b7ff62e5e1a005d7cd1fdd6dd3046d1f17a7dad7df65b6bb70b0a5b256cf0539"),
    ("arm64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-arm64.tar.gz", "d751fbd4c7d254156f9308960ace79777e4e10644c08658668483474fed9b89f"),
    ("x64", "cpu"): (f"llama-{TAG}-bin-ubuntu-x64.tar.gz", "ad3157ecc1cc5be078d3b3928b425bd57dfea1b180e5788cc11bf3571aa9ece6"),
    ("arm64", "cpu"): (f"llama-{TAG}-bin-ubuntu-arm64.tar.gz", "634b54622a0e30adea1e1b602b8fadb5ef68f77b1a6e29c0d50f4f9db6d55e5c"),
    ("x64", "cuda-12.8"): (f"llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "1fcf3e855342092dbecc4146a7f018a8825a521abb74182694dba1b2b983a844"),
    ("x64", "rocm"): (f"llama-{TAG}-bin-ubuntu-rocm-10.0-x64.tar.gz", "4bc13318e0b043123d1e3c4bfd469e217ef825d9fb97fcbe657ef9b9733eefb8"),
}
CUDART_ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "cuda-12.8"): (f"cudart-llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "8b5f8a33ff1987573b5aff6645aa4fab05e407322e9cc8cd8acf671c600e9a88"),
}
KEEP_PREFIXES = (
    "llama-server", "libllama.so", "libggml.so", "libggml-base.so", "libggml-cpu",
    "libggml-cuda.so", "libggml-hip.so", "libggml-rpc.so", "libmtmd.so", "libcudart.so", "libcublas", "LICENSE",
)


def stage(output: Path, arch: str, backend: str, include_cudart: bool) -> None:
    key = (arch, backend)
    if key not in ASSETS:
        raise ValueError(f"Unsupported arch/backend {arch}/{backend}. Supported: {', '.join(f'{a}/{b}' for a, b in sorted(ASSETS))}")
    filename, digest = ASSETS[key]
    output.mkdir(parents=True, exist_ok=True)
    vulkan_dir = output / "vulkan"

    def pick(isolate_vulkan: bool):
        def _select(_name: str, base: str) -> Path | None:
            is_vk = base.startswith("libggml-vulkan.so")
            if is_vk:
                return vulkan_dir if isolate_vulkan else output
            return output if any(base == p or base.startswith(p) for p in KEEP_PREFIXES) else None
        return _select

    with TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        packs = [(filename, digest, backend == "vulkan")]
        if include_cudart and key in CUDART_ASSETS:
            packs.append((*CUDART_ASSETS[key], False))
        extracted: list[str] = []
        for pack_name, pack_sha, isolate_vk in packs:
            archive = tmp_dir / pack_name
            print(f"Downloading {pack_name} (pinned SHA-256 verified)...")
            download_verified(f"{RELEASE_BASE}/{pack_name}", pack_sha, archive, user_agent="RegentsCloak-Stage/0.9.0", timeout=120)
            extracted.extend(extract_tar_members(archive, output, pick(isolate_vk), {"llama-server"}))
        license_path = tmp_dir / "LICENSE"
        download_verified(LICENSE_URL, LICENSE_SHA, license_path, user_agent="RegentsCloak-Stage/0.9.0", timeout=120)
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
