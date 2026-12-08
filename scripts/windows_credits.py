# /// script
# requires-python = ">=3.12"
# ///
"""Generate windows/public/credits.json from local Cargo lockfiles, node_modules, model catalogs, and THIRD_PARTY_NOTICES.md."""
import json, os, re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS, OUT = ROOT / "windows", ROOT / "windows/public/credits.json"
REGISTRY = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
WINDOWS_TRIPLE, LINUX_TRIPLE = "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"
BUILT_IN, MODEL_LICENCES = ["tailwindcss", "vite"], {"apache-2.0": "Apache-2.0", "mit": "MIT"}

def first(pattern: str, path: Path) -> str:
    m = re.search(pattern, path.read_text())
    if m is None: sys.exit(f"{path} no longer names a version matching {pattern}")
    return m.group(1)

def registry_crate(name: str, version: str) -> Path:
    for idx in REGISTRY.iterdir():
        if (p := idx / f"{name}-{version}").is_dir(): return p
    sys.exit(f"{name} {version} is not in Cargo's registry on this machine; build web-tools first")

def rust_builds() -> list[tuple[Path, str]]:
    fc = first(r"firecrawl-local-(\d+(?:\.\d+)+)\.crate", ROOT / "web-tools/build.py")
    return [(WINDOWS / "src-tauri/Cargo.toml", WINDOWS_TRIPLE), (ROOT / "core/crates/cloak-cli/Cargo.toml", WINDOWS_TRIPLE),
            (ROOT / "guest/near/Cargo.toml", WINDOWS_TRIPLE), (ROOT / "guest/sender/Cargo.toml", WINDOWS_TRIPLE),
            (ROOT / "guest/sender/Cargo.toml", LINUX_TRIPLE), (registry_crate("firecrawl-local", fc) / "Cargo.toml", WINDOWS_TRIPLE)]

def rust_crates() -> dict[tuple[str, str], str | None]:
    crates: dict[tuple[str, str], str | None] = {}
    for manifest, triple in rust_builds():
        tree = subprocess.run(["cargo", "tree", "--manifest-path", str(manifest), "--locked", "--offline", "--target", triple,
                               "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}\t{l}"], capture_output=True, text=True)
        if tree.returncode != 0: sys.exit(f"cargo tree for {manifest} ({triple}) failed:\n{tree.stderr}")
        for line in tree.stdout.splitlines():
            pkg, lic = line.removesuffix(" (*)").split("\t")
            if " (" in pkg: continue
            name, ver = pkg.split(" ")
            crates[(name, ver.removeprefix("v"))] = lic or None
    return crates

def npm_packages() -> dict[tuple[str, str], str | None]:
    found: dict[tuple[str, str], str | None] = {}
    def resolve(start: Path, name: str) -> Path | None:
        for base in [start, *start.parents]:
            if base.name != "node_modules" and (base / "node_modules" / name / "package.json").is_file():
                return (base / "node_modules" / name).resolve()
            if base == WINDOWS: return None
        return None
    def visit(start: Path, name: str, walk: bool = True, optional: bool = False) -> None:
        if name.startswith("@types/"): return
        d = resolve(start, name)
        if d is None:
            if optional: return
            sys.exit(f"{name} is not installed below {start}; run pnpm install in windows/")
        meta = json.loads((d / "package.json").read_text())
        key = (meta["name"], meta["version"])
        if key in found: return
        lic = meta.get("license")
        found[key] = lic.get("type") if isinstance(lic, dict) else lic
        if walk:
            for dep in meta.get("dependencies", {}): visit(d, dep)
            for dep in meta.get("optionalDependencies", {}): visit(d, dep, optional=True)
    for n in json.loads((WINDOWS / "package.json").read_text())["dependencies"]: visit(WINDOWS, n)
    for n in BUILT_IN: visit(WINDOWS, n, walk=False)
    return found

def models() -> list[dict]:
    curated = re.findall(r'manifest_name: "([^"]+)",\s*display_name: "([^"]+)"', (ROOT / "core/crates/cloak-core/src/models.rs").read_text())
    entries = {m["name"]: m for n in ("reference/models.json", "reference/windows-models.json") for m in json.loads((ROOT / n).read_text())["models"]}
    out = [{"name": (entries[m].get("answers") or {}).get("label") or d, "version": entries[m]["repo"],
            "licence": MODEL_LICENCES.get(l := (entries[m].get("license_name") if entries[m].get("license") == "other" else entries[m].get("license")), l)}
           for m, d in curated]
    sr = first(r'pub const SUPERTONIC_REPO: &str = "([^"]+)"', WINDOWS / "src-tauri/src/supertonic.rs")
    sv = first(r'pub const SUPERTONIC_REVISION: &str = "([^"]+)"', WINDOWS / "src-tauri/src/supertonic.rs")
    return out + [{"name": "Newmean PII Medium (Smart masking)", "version": "newmean-ai/pii-medium", "licence": "Apache-2.0"},
                  {"name": "Supertonic 3 (Offline Voice · ONNX)", "version": f"{sr}@{sv[:8]}", "licence": "OpenRAIL-M"}]

def programs() -> list[dict]:
    notices, wt = ROOT / "THIRD_PARTY_NOTICES.md", ROOT / "web-tools/build.py"
    tor = first(r"`tor (\d+(?:\.\d+)+)`", notices)
    return [{"name": "llama.cpp", "version": first(r'TAG = "([^"]+)"', WINDOWS / "scripts/stage-llama.py"), "licence": "MIT"},
            {"name": "Tor", "version": tor, "licence": "BSD-3-Clause"}, {"name": "libevent", "version": f"with Tor {tor}", "licence": "BSD-3-Clause"},
            {"name": "Firecrawl Local", "version": first(r"firecrawl-local-(\d+(?:\.\d+)+)\.crate", wt), "licence": "AGPL-3.0"},
            {"name": "Browser Use", "version": first(r"browser_use-(\d+(?:\.\d+)+)-", wt), "licence": "MIT"}]

def sealed_vm() -> list[dict]:
    s = {x["name"]: x for x in json.loads((ROOT / "reference/sources.json").read_text())["sources"]}
    nm = re.search(r"node-v(\d+(?:\.\d+)+)-linux", s["node"]["url"])
    if nm is None: sys.exit(f"reference/sources.json node url no longer names a version: {s['node']['url']}")
    return [{"name": "Node.js", "version": nm.group(1), "licence": "MIT"}, {"name": "Pi", "version": s["pi"]["version"], "licence": "MIT"},
            {"name": "SoL-Pi", "version": s["sol-pi"]["commit"][:8], "licence": "MIT"}, {"name": "Everystate", "version": s["everystate"]["version"], "licence": "MIT"},
            {"name": "zkapi-clientd", "version": s["zkapi"]["commit"][:8], "licence": "MIT"}, {"name": "zkapi-clientd", "version": s["zkapi-mainnet"]["commit"][:8], "licence": "MIT"},
            {"name": "zkapi-walletd", "version": s["zkapi-walletd"]["commit"][:8], "licence": "MIT"}, {"name": "zkAPI protocol", "version": s["zkapi-walletd-protocol"]["commit"][:8], "licence": "MIT"}]

rows = lambda entries: [{"name": n, "version": v, "licence": l} for (n, v), l in sorted(entries.items(), key=lambda e: (e[0][0].lower(), e[0][1]))]

def main() -> None:
    crates, npm = rust_crates(), npm_packages()
    for (n, v), l in crates.items():
        if l is None: print(f"crate {n} {v} names no licence", file=sys.stderr)
    for (n, v), l in npm.items():
        if l is None: print(f"npm {n} {v} names no licence", file=sys.stderr)
    data = {"programs": programs(), "sealed_vm": sealed_vm(), "models": models(), "npm": rows(npm), "rust": rows(crates)}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(data, separators=(",", ":"), ensure_ascii=False) + "\n")
    print(f"{OUT.relative_to(ROOT)}: {len(data['programs'])} programs, {len(data['sealed_vm'])} sealed VM parts, "
          f"{len(data['models'])} models, {len(data['npm'])} npm packages, {len(data['rust'])} Rust crates")

if __name__ == "__main__": main()
