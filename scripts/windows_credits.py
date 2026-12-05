# /// script
# requires-python = ">=3.12"
# ///
"""Write windows/src/lib/credits.ts: the open-source parts the Windows app ships, each with its licence.

Reads only this checkout and this machine, and downloads nothing:

- Rust: the lock files of the app and of its two cloud sidecars, walked through the
  dependencies each crate's own Cargo.toml in Cargo's registry declares for a normal
  x64 Windows build. Build-only and test-only crates are left out. A dependency behind a
  condition this script cannot decide is kept, and so is every optional one, since the
  script does not work out which features are on: the list errs on listing too much.
- npm: the packages the window's script is built from, read from windows/node_modules.
- Models: the Windows model catalog in cloak-core with its entries in reference/.
- Programs: the outside programs the installer stages, with the licence
  THIRD_PARTY_NOTICES.md states for each.

A crate whose Cargo.toml is not on this machine is listed with no licence and named on
the console. Run it after `pnpm install` in windows/ and a Cargo build of the app:

    uv run scripts/windows_credits.py
"""

import json
import os
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS = ROOT / "windows"
OUT = WINDOWS / "src/lib/credits.ts"
REGISTRY = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"

# The Rust programs the installer ships, each built from its own lock file.
RUST_PROGRAMS = [WINDOWS / "src-tauri", ROOT / "guest/near", ROOT / "guest/sender"]
# Cloak's own crates, which the credits leave out.
OWN_MANIFESTS = [*RUST_PROGRAMS, *sorted((ROOT / "core/crates").iterdir())]

TRIPLE = "x86_64-pc-windows-msvc"
TARGET = {
    "target_os": "windows",
    "target_family": "windows",
    "target_arch": "x86_64",
    "target_env": "msvc",
    "target_vendor": "pc",
    "target_pointer_width": "64",
    "target_endian": "little",
}
FLAGS = {"windows": True, "unix": False, "debug_assertions": False, "test": False}
ATOMICS = {"8", "16", "32", "64", "ptr"}

# Built into the window although they are build tools, so they are listed on their own.
BUILT_IN = ["tailwindcss", "vite"]  # Tailwind's base styles; Vite's module preload helper.

# How the model catalog spells two licences, shown the way the rest of the list does.
MODEL_LICENCES = {"apache-2.0": "Apache-2.0", "mit": "MIT"}


def cfg(expr: str) -> bool | None:
    """A `cfg(...)` predicate for an x64 Windows build: True, False, or None when undecidable."""
    tokens = re.findall(r'"[^"]*"|[\w-]+|[(),=]', expr)
    pos = 0

    def predicate() -> bool | None:
        nonlocal pos
        name = tokens[pos]
        pos += 1
        if pos < len(tokens) and tokens[pos] == "(":
            pos += 1
            args = []
            while tokens[pos] != ")":
                args.append(predicate())
                if tokens[pos] == ",":
                    pos += 1
            pos += 1
            if name == "not":
                return None if args[0] is None else not args[0]
            if name == "all":
                return False if False in args else None if None in args else True
            if name == "any":
                return True if True in args else None if None in args else False
            return None
        if pos < len(tokens) and tokens[pos] == "=":
            value = tokens[pos + 1].strip('"')
            pos += 2
            if name == "target_has_atomic":
                return value in ATOMICS
            return TARGET[name] == value if name in TARGET else None
        return FLAGS.get(name)

    return predicate()


def applies(spec: str | None) -> bool | None:
    if spec is None:
        return True
    if spec.startswith("cfg(") and spec.endswith(")"):
        return cfg(spec[4:-1])
    return spec == TRIPLE


def workspace_dependencies(manifest_dir: Path) -> dict:
    for parent in manifest_dir.parents:
        path = parent / "Cargo.toml"
        if path.is_file():
            return tomllib.loads(path.read_text()).get("workspace", {}).get("dependencies", {})
        if parent == ROOT:
            break
    return {}


def shipped_dependencies(manifest: dict, inherited: dict) -> dict[str, bool]:
    """Each dependency the manifest declares, by package name: whether a normal Windows build may use it."""
    shipped: dict[str, bool] = {}
    tables = [(None, manifest), *manifest.get("target", {}).items()]
    for spec, table in tables:
        condition = applies(spec)
        for kind in ("dependencies", "build-dependencies", "dev-dependencies"):
            for key, value in table.get(kind, {}).items():
                if isinstance(value, dict) and value.get("workspace"):
                    value = inherited.get(key, {})
                package = value.get("package", key) if isinstance(value, dict) else key
                normal = kind == "dependencies" and condition is not False
                shipped[package] = shipped.get(package, False) or normal
    return shipped


def registry_manifest(name: str, version: str) -> Path | None:
    for index in REGISTRY.iterdir():
        path = index / f"{name}-{version}" / "Cargo.toml"
        if path.is_file():
            return path
    return None


def rust_crates() -> tuple[dict[tuple[str, str], str | None], list[str]]:
    own = {tomllib.loads((d / "Cargo.toml").read_text())["package"]["name"]: d for d in OWN_MANIFESTS}
    crates: dict[tuple[str, str], str | None] = {}
    unread: list[str] = []
    for program in RUST_PROGRAMS:
        lock = tomllib.loads((program / "Cargo.lock").read_text())["package"]
        by_name: dict[str, list[dict]] = {}
        for package in lock:
            by_name.setdefault(package["name"], []).append(package)

        def find(entry: str) -> dict:
            name, *rest = entry.split(" ")
            matches = by_name[name]
            return matches[0] if not rest else next(p for p in matches if p["version"] == rest[0])

        root = next(p for p in lock if p["name"] == tomllib.loads((program / "Cargo.toml").read_text())["package"]["name"])
        seen: set[tuple[str, str]] = set()
        queue = [root]
        while queue:
            package = queue.pop()
            key = (package["name"], package["version"])
            if key in seen:
                continue
            seen.add(key)
            if package.get("source") is None:
                manifest_dir = own[package["name"]]
                manifest = tomllib.loads((manifest_dir / "Cargo.toml").read_text())
                inherited = workspace_dependencies(manifest_dir)
            else:
                path = registry_manifest(*key)
                manifest = tomllib.loads(path.read_text()) if path else None
                inherited = {}
                if key not in crates:
                    crates[key] = manifest["package"].get("license") if manifest else None
                    if manifest is None:
                        unread.append(f"{key[0]} {key[1]}")
            shipped = shipped_dependencies(manifest, inherited) if manifest else {}
            for entry in package.get("dependencies", []):
                dependency = find(entry)
                # A dependency the manifest does not name, or a crate not on disk, is kept.
                if shipped.get(dependency["name"], True):
                    queue.append(dependency)
    return crates, sorted(set(unread))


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
    return out


def first(pattern: str, path: Path) -> str:
    match = re.search(pattern, path.read_text())
    if match is None:
        sys.exit(f"{path} no longer names a version matching {pattern}")
    return match.group(1)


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


def rows(entries: dict[tuple[str, str], str | None]) -> list[dict]:
    return [{"name": n, "version": v, "licence": l} for (n, v), l in sorted(entries.items(), key=lambda e: (e[0][0].lower(), e[0][1]))]


def main() -> None:
    crates, unread = rust_crates()
    npm = npm_packages()
    for line in unread:
        print(f"No Cargo.toml on this machine for {line}: listed with no licence", file=sys.stderr)
    for (name, version), licence in crates.items():
        if licence is None and f"{name} {version}" not in unread:
            print(f"crate {name} {version} names no licence", file=sys.stderr)
    for (name, version), licence in npm.items():
        if licence is None:
            print(f"npm {name} {version} names no licence", file=sys.stderr)
    data = {
        "programs": programs(),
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
        "// windows/node_modules and the model catalog. Run it again instead of editing.\n\n"
        "export interface CreditEntry {\n"
        "  name: string;\n"
        "  /** A version, or a model's Hugging Face repository. */\n"
        "  version: string;\n"
        "  /** `null` when the part's licence was not on the machine that wrote this file. */\n"
        "  licence: string | null;\n"
        "}\n\n" + body
    )
    print(f"{OUT.relative_to(ROOT)}: {len(data['programs'])} programs, {len(data['models'])} models, "
          f"{len(data['npm'])} npm packages, {len(data['rust'])} Rust crates")


if __name__ == "__main__":
    main()
