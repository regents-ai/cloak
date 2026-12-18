"""Writes THIRD-PARTY-NOTICES.txt for the crates linked into cloak-wallet.

Run from this folder after any dependency change: uv run --no-project python notices.py
"""

import hashlib
import json
import re
import subprocess
from pathlib import Path

WALLET = Path(__file__).resolve().parent
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|notice|unlicense)", re.IGNORECASE)
RULE = "-" * 78


def cargo(*arguments: str) -> str:
    return subprocess.run(["cargo", *arguments, "--locked", "--offline"], cwd=WALLET,
                          check=True, capture_output=True, text=True).stdout


def linked_crates() -> dict[tuple[str, str], str]:
    """(name, version) of every crate linked into the engine, with its declared licence."""
    tree = cargo("tree", "-p", "cloak-wallet", "-e", "normal,no-proc-macro", "--target",
                 "aarch64-apple-darwin", "--prefix", "none", "--format", "{p}|{l}")
    crates = {}
    for line in tree.splitlines():
        package, licence = re.sub(r" \(\*\)$", "", line.strip()).split("|", 1)
        name, version = package.split(" ")[:2]
        if name != "cloak-wallet":
            crates[(name, version.lstrip("v"))] = licence
    return crates


def licence_files(folder: Path) -> list[Path]:
    """The package's own licence files; for a git package without any, its repository's."""
    while True:
        found = sorted(f for f in folder.iterdir() if f.is_file() and LICENCE_FILE.match(f.name))
        if found or "/registry/src/" in str(folder):
            return found
        if (folder / ".git").exists() or folder.parent == folder:
            return []
        folder = folder.parent


def used_licence(declared: str) -> str:
    """The licence a crate without a licence file is used under: MIT where it is offered."""
    offered = [name.strip() for name in re.split(r" OR |/", declared)]
    for name in ["MIT", "Apache-2.0 WITH LLVM-exception", "Apache-2.0", "BSD-3-Clause", "0BSD"]:
        if name in offered:
            return name
    raise SystemExit(f"no standard text for {declared}")


def main() -> None:
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", "aarch64-apple-darwin"))
    folders = {(p["name"], p["version"]): Path(p["manifest_path"]).parent
               for p in metadata["packages"]}

    def text(name: str, version: str, file: str) -> str:
        return (folders[(name, version)] / file).read_text().strip()

    standard = {
        "MIT": text("serde", "1.0.230", "LICENSE-MIT"),
        "Apache-2.0": text("serde", "1.0.230", "LICENSE-APACHE"),
        "Apache-2.0 WITH LLVM-exception": text("cranelift-codegen-shared", "0.110.3", "LICENSE"),
        # alloc-stdlib comes from the same repository and authors as alloc-no-stdlib.
        "BSD-3-Clause": text("alloc-no-stdlib", "3.0.0", "LICENSE"),
        "0BSD": "\n".join(line for line in text("adler2", "2.0.1", "LICENSE-0BSD").splitlines()
                          if not line.startswith("Copyright")).strip(),
    }

    texts, users, missing = {}, {}, {}
    for (name, version), declared in sorted(linked_crates().items()):
        files = licence_files(folders[(name, version)])
        if not files:
            missing.setdefault(used_licence(declared), []).append(
                f"{name} {version} (declared: {declared})")
        for file in files:
            content = file.read_text(errors="replace").strip()
            digest = hashlib.sha256(content.encode()).hexdigest()
            texts[digest] = content
            users.setdefault(digest, []).append(f"{name} {version} / {file.name}")

    out = [
        "Cloak shielded wallet engine (cloak-wallet)",
        "Third-party software notices for the Apple Silicon build",
        "",
        "The engine links the crates listed below, from the committed Cargo.lock. Each group of",
        "crates is followed by the licence text shipped with them.",
        "",
        RULE,
        "railgun-rust (MIT), f5b18218b59f040b611ff6fe7bc14fd34423c412",
        "Adapted: unpacking a packed spending public key, in engine/src/keys.rs.",
        "",
        (WALLET / "engine" / "LICENSE-railgun-rust").read_text().strip(),
        "",
    ]
    for digest in sorted(users, key=lambda d: users[d][0]):
        out += [RULE, *users[digest], "", texts[digest], ""]
    out += [RULE, "These crates ship no licence file. Each is used under the licence named",
            "before its group, whose standard text follows.", ""]
    for licence, crates in missing.items():
        out += [RULE, f"{licence}:", *crates, "", standard[licence], ""]
    (WALLET / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(out))


main()
