"""Compile Nanocode's pinned Rust/Wasm agent and its permissionless stdio host for x64 Windows."""
import hashlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

SOURCE = "8afb98b21293e3c69fadfeee98802b948fec7338"
WASM_BUILD = "e908940992107132daa2"
DENO = "2.9.7"
SOURCES = {
    "src/AgentRuntime.ts": "e36a761bf626e65184d6ab30835a9946a54c27dd1c7cddf98aeae00fac5984bc",
    "src/Contracts.ts": "fa8919b5d8353486faa3f385d17f3054f9226294fe76e3fc6ed945d0e2f14be8",
    "src/Mcp.ts": "bf5b2f3aa893496ef39595726df877d5208820f18e343d6a86fe404b8ac2ced4",
    "src/Timing.ts": "335a5bf9183f7b52f3e9e87c77459e7334ff5c0100d7071924d060918ca2c80d",
    "src/internal/Resume.ts": "ecb97052395b90dc48a742c23e1945ff91391c291943d7f08b1a7461bf900077",
    "src/internal/Utf8.ts": "d363ab8c6ec53c2a2e0a78f57cb5f6ec82baefdb4aa3b0ad001a7ecadc61a1a2",
    "LICENSE-APACHE": "c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4",
    "LICENSE-MIT": "de4d3ce7f649935c4e8e05ff11b9118aed42a4d9c04c259000752de6bbf26b81",
}


def download(url, destination, digest):
    destination.parent.mkdir(parents=True, exist_ok=True)
    with urllib.request.urlopen(url, timeout=120) as response, destination.open("wb") as stream:
        shutil.copyfileobj(response, stream)
    with destination.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError(f"Unexpected SHA-256 for {url}")


def extract(package, name, output):
    with package.extractfile(name) as source, output.open("wb") as target:
        shutil.copyfileobj(source, target)


def build(output):
    output.mkdir(parents=True, exist_ok=True)
    version = subprocess.check_output(["deno", "--version"], text=True).split()[1]
    if version != DENO:
        raise RuntimeError(f"Build with Deno {DENO} (found {version})")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        vendor = root / "upstream"
        for name, digest in SOURCES.items():
            dest = vendor / name.removeprefix("src/") if name.startswith("src/") else output / name
            download(f"https://raw.githubusercontent.com/nanocodexyz/nanocode-ts/{SOURCE}/{name}", dest, digest)
        archive = root / "nanocode.tgz"
        download(f"https://github.com/nanocodexyz/nanocode-ts/releases/download/wasm-{WASM_BUILD}/nanocode-wasm-{WASM_BUILD}.tgz",
                 archive, "c3e78ec63583c1de83778f7308321df2976e209ab43696538b7f7dfd06d7b4c7")
        with tarfile.open(archive) as package:
            extract(package, "nanocode_wasm.wasm", vendor / "nanocode.wasm")
        archive = root / "sql.tgz"
        download("https://registry.npmjs.org/sql.js/-/sql.js-1.17.0.tgz", archive,
                 "0764479cba502816fe07510a9499a941899fe3bd71c51ccf56bb8a7afdc293bc")
        with tarfile.open(archive) as package:
            extract(package, "package/dist/sql-wasm-browser.js", vendor / "sql.cjs")
            extract(package, "package/dist/sql-wasm-browser.wasm", vendor / "sql.wasm")
            extract(package, "package/LICENSE", output / "LICENSE-sql.js")
        download(f"https://raw.githubusercontent.com/denoland/deno/v{DENO}/LICENSE.md", output / "LICENSE-Deno.md",
                 "f62497fffecc0852960c8d3e6934b9db86d16396e9b604072e923892cae3a588")
        shutil.copyfile(Path(__file__).with_name("main.ts"), root / "main.ts")
        subprocess.run(["deno", "compile", "--target", "x86_64-pc-windows-msvc", "--no-config", "--no-npm",
                        "--no-check", "--no-code-cache", "--unstable-raw-imports", "--no-prompt", "--deny-read",
                        "--deny-write", "--deny-net", "--deny-run", "--deny-env", "--deny-sys", "--deny-ffi",
                        "--output", str(output / "cloak-workspace-agent.exe"), str(root / "main.ts")], cwd=root, check=True)


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve())
