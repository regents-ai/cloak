# /// script
# requires-python = ">=3.12"
# ///
"""Write windows/src/lib/credits.ts: the open-source parts the Windows app ships, each with its licence.

Reads only this checkout and this machine, and downloads nothing:

- Rust: what `cargo tree` resolves from the lock file of each Rust program the installer
  ships, for the target it is built for: the app, the `cloak` command and the two cloud
  sidecars for x64 Windows, the sealed VM's sender for x64 Linux, and Firecrawl Local for
  x64 Windows from the crate `cargo install` left in Cargo's registry. Each licence is the
  one the crate's Cargo.toml states. Crates only used to build (build scripts and
  procedural macros) or to test are left out.
- npm: the packages the window's script is built from, read from windows/node_modules.
- Models: the Windows model catalog in cloak-core with its entries in reference/.
- Programs and the sealed VM: the outside programs the installer stages and the parts
  guest/build.sh builds into the sealed VM, with the licence THIRD_PARTY_NOTICES.md
  states for each.

Run it after `pnpm install` in windows/, a build of web-tools, and, for the sealed VM's
sender, `cargo fetch --locked --target x86_64-unknown-linux-gnu` in guest/sender (the
crates guest/build.sh downloads into its own build):

    uv run scripts/windows_credits.py
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS = ROOT / "windows"
OUT = WINDOWS / "src/lib/credits.ts"
REGISTRY = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"

WINDOWS_TRIPLE = "x86_64-pc-windows-msvc"
LINUX_TRIPLE = "x86_64-unknown-linux-gnu"

# Built into the window although they are build tools, so they are listed on their own.
BUILT_IN = ["tailwindcss", "vite"]  # Tailwind's base styles; Vite's module preload helper.

# How the model catalog spells two licences, shown the way the rest of the list does.
MODEL_LICENCES = {"apache-2.0": "Apache-2.0", "mit": "MIT"}


def first(pattern: str, path: Path) -> str:
    match = re.search(pattern, path.read_text())
    if match is None:
        sys.exit(f"{path} no longer names a version matching {pattern}")
    return match.group(1)


def registry_crate(name: str, version: str) -> Path:
    for index in REGISTRY.iterdir():
        path = index / f"{name}-{version}"
        if path.is_dir():
            return path
    sys.exit(f"{name} {version} is not in Cargo's registry on this machine; build web-tools first")


def rust_builds() -> list[tuple[Path, str]]:
    """Each Rust program the installer ships: its manifest and the target it is built for."""
    firecrawl = first(r"firecrawl-local-(\d+(?:\.\d+)+)\.crate", ROOT / "web-tools/build.py")
    return [
        (WINDOWS / "src-tauri/Cargo.toml", WINDOWS_TRIPLE),
        (ROOT / "core/crates/cloak-cli/Cargo.toml", WINDOWS_TRIPLE),
        (ROOT / "guest/near/Cargo.toml", WINDOWS_TRIPLE),
        (ROOT / "guest/sender/Cargo.toml", WINDOWS_TRIPLE),
        (ROOT / "guest/sender/Cargo.toml", LINUX_TRIPLE),
        (registry_crate("firecrawl-local", firecrawl) / "Cargo.toml", WINDOWS_TRIPLE),
    ]


def rust_crates() -> dict[tuple[str, str], str | None]:
    crates: dict[tuple[str, str], str | None] = {}
    for manifest, triple in rust_builds():
        tree = subprocess.run(
            ["cargo", "tree", "--manifest-path", str(manifest), "--locked", "--offline", "--target", triple,
             "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}\t{l}"],
            capture_output=True, text=True,
        )
        if tree.returncode != 0:
            sys.exit(f"cargo tree for {manifest} ({triple}) failed:\n{tree.stderr}")
        for line in tree.stdout.splitlines():
            package, licence = line.removesuffix(" (*)").split("\t")
            if " (" in package:
                continue  # Built from a path: Cloak's own crates, and Firecrawl Local, listed with the programs.
            name, version = package.split(" ")
            crates[(name, version.removeprefix("v"))] = licence or None
    return crates


def npm_packages() -> dict[tuple[str, str], str | None]:
    found: dict[tuple[str, str], str | None] = {}

    def resolve(start: Path, name: str) -> Path | None:
        for base in [start, *start.parents]:
            if base.name != "node_modules" and (base / "node_modules" / name / "package.json").is_file():
                return (base / "node_modules" / name).resolve()
            if base == WINDOWS:
                return None
        return None

    def licence(meta: dict) -> str | None:
        value = meta.get("license")
        if isinstance(value, dict):
            value = value.get("type")
        return value

    def visit(start: Path, name: str, walk: bool = True, optional: bool = False) -> None:
        if name.startswith("@types/"):
            return  # Type descriptions only; nothing of them is built into the window.
        directory = resolve(start, name)
        if directory is None:
            if optional:
                return
            sys.exit(f"{name} is not installed below {start}; run pnpm install in windows/")
        meta = json.loads((directory / "package.json").read_text())
        key = (meta["name"], meta["version"])
        if key in found:
            return
        found[key] = licence(meta)
        if walk:
            for dependency in meta.get("dependencies", {}):
                visit(directory, dependency)
            for dependency in meta.get("optionalDependencies", {}):
                visit(directory, dependency, optional=True)

    for name in json.loads((WINDOWS / "package.json").read_text())["dependencies"]:
        visit(WINDOWS, name)
    for name in BUILT_IN:
        visit(WINDOWS, name, walk=False)
    return found


def models() -> list[dict]:
    catalog = (ROOT / "core/crates/cloak-core/src/models.rs").read_text()
    curated = re.findall(r'manifest_name: "([^"]+)",\s*display_name: "([^"]+)"', catalog)
    entries = {
        m["name"]: m
        for name in ("reference/models.json", "reference/windows-models.json")
        for m in json.loads((ROOT / name).read_text())["models"]
    }
    out = []
    for manifest_name, display_name in curated:
        entry = entries[manifest_name]
        licence = entry.get("license_name") if entry.get("license") == "other" else entry.get("license")
        out.append({
            "name": (entry.get("answers") or {}).get("label") or display_name,
            "version": entry["repo"],
            "licence": MODEL_LICENCES.get(licence, licence),
        })
    # Optional on-demand Windows helper models outside the LLM GGUF catalog (rows 42 & 36).
    supertonic_repo = first(r'pub const SUPERTONIC_REPO: &str = "([^"]+)"', WINDOWS / "src-tauri/src/supertonic.rs")
    supertonic_rev = first(r'pub const SUPERTONIC_REVISION: &str = "([^"]+)"', WINDOWS / "src-tauri/src/supertonic.rs")
    out.extend([
        {
            "name": "Newmean PII Medium (Smart masking)",
            "version": "newmean-ai/pii-medium",
            "licence": "Apache-2.0",
        },
        {
            "name": "Supertonic 3 (Offline Voice · ONNX)",
            "version": f"{supertonic_repo}@{supertonic_rev[:8]}",
            "licence": "OpenRAIL-M",
        },
    ])
    return out


def programs() -> list[dict]:
    """The outside programs the installer stages; each licence is the one THIRD_PARTY_NOTICES.md states."""
    notices = ROOT / "THIRD_PARTY_NOTICES.md"
    web_tools = ROOT / "web-tools/build.py"
    tor = first(r"`tor (\d+(?:\.\d+)+)`", notices)
    return [
        {"name": "llama.cpp", "version": first(r'TAG = "([^"]+)"', WINDOWS / "scripts/stage-llama.py"), "licence": "MIT"},
        {"name": "Tor", "version": tor, "licence": "BSD-3-Clause"},
        {"name": "libevent", "version": f"with Tor {tor}", "licence": "BSD-3-Clause"},
        {"name": "Firecrawl Local", "version": first(r"firecrawl-local-(\d+(?:\.\d+)+)\.crate", web_tools), "licence": "AGPL-3.0"},
        {"name": "Browser Use", "version": first(r"browser_use-(\d+(?:\.\d+)+)-", web_tools), "licence": "MIT"},
    ]


def sealed_vm() -> list[dict]:
    """The parts guest/build.sh builds into the sealed VM; each licence is the one THIRD_PARTY_NOTICES.md states."""
    sources = {s["name"]: s for s in json.loads((ROOT / "reference/sources.json").read_text())["sources"]}
    node_match = re.search(r"node-v(\d+(?:\.\d+)+)-linux", sources["node"]["url"])
    if node_match is None:
        sys.exit(f"reference/sources.json node url no longer names a version: {sources['node']['url']}")
    return [
        {"name": "Node.js", "version": node_match.group(1), "licence": "MIT"},
        {"name": "Pi", "version": sources["pi"]["version"], "licence": "MIT"},
        {"name": "SoL-Pi", "version": sources["sol-pi"]["commit"][:8], "licence": "MIT"},
        {"name": "Everystate", "version": sources["everystate"]["version"], "licence": "MIT"},
        # The guest daemon, the payer, the payer's companion and the protocol the companion proves with.
        {"name": "zkapi-clientd", "version": sources["zkapi"]["commit"][:8], "licence": "MIT"},
        {"name": "zkapi-clientd", "version": sources["zkapi-mainnet"]["commit"][:8], "licence": "MIT"},
        {"name": "zkapi-walletd", "version": sources["zkapi-walletd"]["commit"][:8], "licence": "MIT"},
        {"name": "zkAPI protocol", "version": sources["zkapi-walletd-protocol"]["commit"][:8], "licence": "MIT"},
    ]


def rows(entries: dict[tuple[str, str], str | None]) -> list[dict]:
    return [{"name": n, "version": v, "licence": l} for (n, v), l in sorted(entries.items(), key=lambda e: (e[0][0].lower(), e[0][1]))]


def main() -> None:
    crates = rust_crates()
    npm = npm_packages()
    for (name, version), licence in crates.items():
        if licence is None:
            print(f"crate {name} {version} names no licence", file=sys.stderr)
    for (name, version), licence in npm.items():
        if licence is None:
            print(f"npm {name} {version} names no licence", file=sys.stderr)
    data = {
        "programs": programs(),
        "sealed_vm": sealed_vm(),
        "models": models(),
        "npm": rows(npm),
        "rust": rows(crates),
    }
    body = "\n".join(
        f"export const {key.upper()}: CreditEntry[] = {json.dumps(value, indent=2, ensure_ascii=False)};\n"
        for key, value in data.items()
    )
    OUT.write_text(
        "// Written by scripts/windows_credits.py from the lock files, Cargo's registry,\n"
        "// windows/node_modules, the model catalog and the pinned sources. Run it again instead of editing.\n\n"
        "export interface CreditEntry {\n"
        "  name: string;\n"
        "  /** A version, a pinned commit, or a model's Hugging Face repository. */\n"
        "  version: string;\n"
        "  /** `null` when the part's own Cargo.toml or package.json states no licence. */\n"
        "  licence: string | null;\n"
        "}\n\n" + body
    )
    print(f"{OUT.relative_to(ROOT)}: {len(data['programs'])} programs, {len(data['sealed_vm'])} sealed VM parts, "
          f"{len(data['models'])} models, {len(data['npm'])} npm packages, {len(data['rust'])} Rust crates")


if __name__ == "__main__":
    main()
