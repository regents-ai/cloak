"""Stage the official x64 llama.cpp server, CPU backends and optional Vulkan backend."""
import hashlib
import os
import shutil
import subprocess
import sys
import urllib.request
import zipfile
from pathlib import Path
from tempfile import TemporaryDirectory

TAG = "b12858"
ARCHIVE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}/llama-{TAG}-bin-win-vulkan-x64.zip"
ARCHIVE_SHA = "377280d58527a80449248cdacbdd556f4f92e735e3b0de375dc60adf7380f0ed"
LICENSE = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{TAG}/LICENSE"
LICENSE_SHA = "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"
SERVER = {"llama-server.exe", "llama-server-impl.dll", "llama-common.dll", "llama.dll",
          "ggml.dll", "ggml-base.dll", "mtmd.dll", "libomp.dll"}


def download(url, digest, path):
    with urllib.request.urlopen(url, timeout=90) as response, path.open("wb") as out:
        checksum = hashlib.sha256()
        while chunk := response.read(1024 * 1024):
            out.write(chunk)
            checksum.update(chunk)
    if checksum.hexdigest() != digest:
        raise ValueError(f"Unexpected SHA-256 for {url}")


def stage_visual_cpp(output):
    # App-local CRT from the licensed VS build tools, including on PCs without a system redist.
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    install = subprocess.check_output([
        str(vswhere), "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
        "-property", "installationPath",
    ], text=True).strip()
    root = Path(install) / "VC/Redist/MSVC"
    dirs = sorted(root.glob("[0-9]*/x64/Microsoft.VC*.CRT"),
                  key=lambda d: tuple(int(x) for x in d.parent.parent.name.split(".")))
    if not dirs:
        raise FileNotFoundError(f"Missing x64 Visual C++ redistributable under {root}")
    for name in ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
        shutil.copyfile(dirs[-1] / name, output / name)


def stage(output):
    output.mkdir(parents=True, exist_ok=True)
    (output / "vulkan").mkdir(exist_ok=True)
    with TemporaryDirectory() as tmp:
        archive = Path(tmp) / "llama.zip"
        download(ARCHIVE, ARCHIVE_SHA, archive)
        with zipfile.ZipFile(archive) as package:
            names = set(package.namelist())
            required = SERVER | {"ggml-cpu-x64.dll", "ggml-vulkan.dll", "LICENSE-LLVM-OpenMP"}
            if missing := required - names:
                raise ValueError(f"Missing llama.cpp files: {sorted(missing)}")
            for name in sorted(names):
                if name in SERVER or name.startswith(("ggml-cpu-", "LICENSE-")):
                    (output / name).write_bytes(package.read(name))
            # A CPU-only launch never loads a defective or unavailable Vulkan driver.
            (output / "vulkan" / "ggml-vulkan.dll").write_bytes(package.read("ggml-vulkan.dll"))
        license_file = Path(tmp) / "LICENSE"
        download(LICENSE, LICENSE_SHA, license_file)
        (output / "LICENSE-llama.cpp").write_bytes(license_file.read_bytes())
    if sys.platform == "win32":
        stage_visual_cpp(output)


if __name__ == "__main__":
    stage(Path(sys.argv[1]))
