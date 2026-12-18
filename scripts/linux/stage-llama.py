#!/usr/bin/env python3
"""Stage pinned official Linux llama.cpp server, CPU backends, and optional GPU backend."""
from __future__ import annotations

import argparse, stat, sys
from pathlib import Path
from tempfile import TemporaryDirectory

from _stage_common import default_arch, download_verified, extract_tar_members

TAG = "b13368"
RELEASE_BASE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}"
LICENSE_URL = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"

# Official SHA-256 digests published on the ggml-org/llama.cpp b13368 release.
ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-x64.tar.gz", "cf3808175fe69d93f2b5283a9585638603cb61a7b4e6bb7e03fc2f8994ebddd5"),
    ("arm64", "vulkan"): (f"llama-{TAG}-bin-ubuntu-vulkan-arm64.tar.gz", "fc115b1915440b027e787cbeb323afca71c79f461ac3e264f0df744b0c4f31be"),
    ("x64", "cpu"): (f"llama-{TAG}-bin-ubuntu-x64.tar.gz", "20bc773e5520fd593df1cd7f51d9845f4b7e565296fbda940db739727358ba83"),
    ("arm64", "cpu"): (f"llama-{TAG}-bin-ubuntu-arm64.tar.gz", "d8d87879ea308f4f3e6bfcd2ed2b913e39da20d1da890958607be6aa51494580"),
    ("x64", "cuda-12.8"): (f"llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "ded84158a9ea5af84349398dee449a17ab266584a2aa77ddfd1cf8dd7729cf82"),
    ("x64", "rocm"): (f"llama-{TAG}-bin-ubuntu-rocm-10.0-x64.tar.gz", "3f1557a2e9a5c19f4eebb2d43a8b5a3a98c82a89083e9e0b2ea7134480437ad0"),
}
CUDART_ASSETS: dict[tuple[str, str], tuple[str, str]] = {
    ("x64", "cuda-12.8"): (f"cudart-llama-{TAG}-bin-ubuntu-cuda-12.8-x64.tar.gz", "c9bd3c9415eecbd5295e160845264d153e6715977be83b3469130d2900f5bc22"),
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
