#!/usr/bin/env python3
"""List desktop UI dependencies on the window shell. Informational only.

Each number is a production source line, not a resolved Rust symbol. Separate
out methods of the shell itself while still showing their dependencies. Run
from any directory with python3 scripts/gpui/check_layer_inversions.py.
"""

from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check_cloak_guards import rust_cfg_test_line_numbers, strip_rust_non_code

SRC = Path(__file__).resolve().parents[2] / "desktop/crates/cloak-desktop/src"
REFERENCE = re.compile(r"\b(?:WorkspaceWindow|crate::(?:workspace|router|window_frame|window_menu|onboarding))\b")
OWNER = re.compile(r"\bimpl\s+(?:\w+\s+for\s+)?WorkspaceWindow\b")


def report(src: Path) -> None:
    groups = {"Standalone UI": {}, "Window implementations": {}}
    files = [src / name for name in ("state.rs", "integration_shell.rs", "preferences_ui.rs", "updater.rs", "runtime_packs.rs")]
    for folder in ("spheres", "shared_shell"):
        files.extend((src / folder).rglob("*.rs"))
    if (src / "shared_shell.rs").exists():
        files.append(src / "shared_shell.rs")
    for path in sorted(files):
        text = path.read_text(encoding="utf-8")
        if not REFERENCE.search(text):
            continue
        tests = rust_cfg_test_line_numbers(text)
        lines = strip_rust_non_code(text).splitlines()
        refs = [n for n, line in enumerate(lines, 1) if n not in tests and REFERENCE.search(line)]
        if refs:
            owner = any(OWNER.search(lines[n - 1]) for n in refs)
            group = "Window implementations" if owner else "Standalone UI"
            groups[group][path.relative_to(src)] = refs
    for label, paths in groups.items():
        print(f"{label} — {len(paths)} files, {sum(map(len, paths.values()))} referencing lines")
        for path, refs in paths.items():
            print(f"  {path}: {', '.join(map(str, refs))}")


if __name__ == "__main__":
    report(SRC)
