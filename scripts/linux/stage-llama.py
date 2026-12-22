#!/usr/bin/env python3
"""Stage pinned official Linux llama.cpp server, CPU backends, and optional GPU backend."""
from __future__ import annotations

import argparse, stat, sys
from pathlib import Path
from tempfile import TemporaryDirectory

from _stage_common import default_arch, download_verified, extract_tar_members

TAG = "b13468"
RELEASE_BASE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}"
LICENSE_URL = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"

# Official SHA-256 digests published on the ggml-org/llama.cpp b13468 release.
ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-x64.tar.gz", "a8fc6238ae7864d6b7ad700f2da635add4c841b894db6b954c8ef7cc860344c9"),
    ("arm64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-arm64.tar.gz", "e2ebbf2b99a0e6a04efeb03f8d82c5fb15e13cfd9dfda6ec9da57c9a5308d084"),
    ("x64", "cpu"): (f"llama-{TAG}-bin-ubuntu-x64.tar.gz", "2f6ea9c46364f656f37def5a3ca20ff08b6cc9bda67b5551cdf0d6ac48f4a126"),
    ("arm64", "cpu"): (f"llama-{TAG}-bin-ubuntu-arm64.tar.gz", "5c621ff49278ff72c5f925353b0055b0c29e8c1248bbd18d9eea1b0fb1936eb7"),
    ("x64", "cuda-12.8"): (f"llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "c09ce103b527ce6692c755b1bb18e17556d17de6c0bed94c7421fb743fff3c4d"),
    ("x64", "rocm"): (f"llama-{TAG}-bin-ubuntu-rocm-10.0-x64.tar.gz", "edc8af6129f54553980025ff7c65c05a00298c6328b9cc5c8d794b13c5f66dda"),
}
CUDART_ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "cuda-12.8"): (f"cudart-llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "a948f26ea9c8696c548778de76bd15af3680e74b0de7e2a71484aa1fe0c70531"),
}


def stage(output: Path, arch: str, backend: str, include_cudart: bool) -> None:
    key = (arch, backend)
    if key not in ASSETS:
        raise ValueError(f"Unsupported arch/backend {arch}/{backend}. Supported: {', '.join(f'{a}/{b}' for a, b in sorted(ASSETS))}")
    filename, digest = ASSETS[key]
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
        packs = [(filename, digest, backend == "vulkan")]
        if include_cudart and key in CUDART_ASSETS:
            packs.append((*CUDART_ASSETS[key], False))
        extracted: list[str] = []
        for pack_name, pack_sha, isolate_vk in packs:
            archive = tmp_dir / pack_name
            print(f"Downloading {pack_name} (pinned SHA-256 verified)...")
            download_verified(f"{RELEASE_BASE}/{pack_name}", pack_sha, archive, user_agent="RegentsCloak-Stage/0.9.4", timeout=120)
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
