# /// script
# requires-python = ">=3.12,<3.14"
# dependencies = ["pyinstaller==6.22.3", "websockets==15.0.1"]
# ///
"""Build the local helpers for this host. Run through uv on the packaging machine."""

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import sysconfig
import urllib.request
import zipfile
from importlib.metadata import distribution
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILD = HERE / "build"
WHEEL = "https://files.pythonhosted.org/packages/d7/72/224a3dba907073e34d53a3a864624916cf5b823c54324ec9c48a38a2c2db/browser_use-1.0.9-py3-none-any.whl"
CRATE = "https://static.crates.io/crates/firecrawl-local/firecrawl-local-0.1.1.crate"


def download(url, digest, name):
    path = BUILD / name
    if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        with urllib.request.urlopen(url, timeout=90) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"Checksum mismatch for {name}")
        path.write_bytes(data)
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--codesign-identity", help="Existing macOS release build identity"
    )
    args = parser.parse_args()
    dest = args.output.resolve()
    dest.mkdir(parents=True, exist_ok=True)
    BUILD.mkdir(exist_ok=True)
    wheel = download(
        WHEEL,
        "1f0ed29cb3640257e3aca98d3d317b939f948b42e1a21f79b1b631f6131c9c18",
        "browser-use-1.0.9.whl",
    )
    source = download(
        CRATE,
        "5a0f837d8b3687aab45c6d4ad5c2dddf21849c883501e24145df4c32787be964",
        "firecrawl-local-0.1.1.crate",
    )
    license_file = download(
        "https://raw.githubusercontent.com/firecrawl/firecrawl/6e271214211ef7a9f248f64326ee169475955d79/LICENSE",
        "9b4649365c4f29d8f41301f4cda1e5bd9da51cf1bbb19ab9d568ff57d56e3b33",
        "Firecrawl-LICENSE",
    )
    for package, filename in (
        ("websockets", "LICENSE"),
        ("pyinstaller", "COPYING.txt"),
    ):
        dist = distribution(package)
        notice = next(f for f in dist.files if f.name == filename)
        shutil.copyfile(dist.locate_file(notice), dest / (package + "-LICENSE"))
    python_licenses = [
        Path(sysconfig.get_path("stdlib")) / "LICENSE.txt",
        Path(sys.base_prefix) / "LICENSE.txt",
    ]
    shutil.copyfile(
        next(p for p in python_licenses if p.is_file()), dest / "Python-LICENSE"
    )

    # Bundle Browser Use's local Chrome lifecycle only. Its account, model and agent
    # modules are unnecessary for a person browsing and explicitly capturing a page.
    lib = BUILD / "browser-lib"
    with zipfile.ZipFile(wheel) as package:
        for name in (
            "browser_use/browser/local.py",
            "browser_use/exceptions.py",
            "browser_use/legacy.py",
        ):
            module = lib / name
            module.parent.mkdir(parents=True, exist_ok=True)
            module.write_bytes(package.read(name))
        for name in ("browser_use/__init__.py", "browser_use/browser/__init__.py"):
            (lib / name).touch()
        license_name = next(
            n for n in package.namelist() if n.endswith(("/LICENSE", "/LICENSE.txt"))
        )
        (dest / "Browser-Use-LICENSE").write_bytes(package.read(license_name))

    subprocess.run(
        [
            "cargo",
            "install",
            "--locked",
            "--version",
            "0.1.1",
            "--root",
            str(BUILD / "firecrawl"),
            "--target-dir",
            str(BUILD / "cargo-target"),
            "-j",
            "3",
            "firecrawl-local",
        ],
        check=True,
    )
    exe = ".exe" if os.name == "nt" else ""
    shutil.copy2(BUILD / "firecrawl/bin" / ("firecrawl-local" + exe), dest)
    shutil.copy2(source, dest)
    shutil.copy2(license_file, dest)
    spec = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--onefile",
        "--noconfirm",
        "--name",
        "cloak-web",
        "--paths",
        str(lib),
        "--workpath",
        str(BUILD / "freeze"),
        "--specpath",
        str(BUILD),
        "--distpath",
        str(dest),
    ]
    if args.codesign_identity:
        spec += ["--codesign-identity", args.codesign_identity]
    subprocess.run([*spec, str(HERE / "cloak_web.py")], check=True)
    if args.codesign_identity:
        subprocess.run(
            [
                "codesign",
                "--force",
                "--options",
                "runtime",
                "--timestamp",
                "--sign",
                args.codesign_identity,
                str(dest / "firecrawl-local"),
            ],
            check=True,
        )


if __name__ == "__main__":
    main()
