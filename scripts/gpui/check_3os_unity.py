#!/usr/bin/env python3
"""3-OS Unity Guard for the Regents Cloak GPUI desktop shell (`desktop/`).

Prevents raw OS forks (`#[cfg(target_os = ...)]`, `#[cfg(windows)]`,
`cfg!(target_os = ...)`, `cfg!(windows)`) from creeping into shared UI code
under `desktop/crates/cloak-desktop/src/`.

All UI, shortcut, file-manager, updater-channel, and optional-pack capability
decisions must flow through `cloak_platform::PlatformCapabilities`. Raw `#[cfg]`
attributes are permitted ONLY in an explicit minimal allowlist of true OS FFI /
`std::os::*` / hardware-backend module seams, and runtime `cfg!(target_os /
windows)` macros are banned everywhere in `cloak-desktop/src/`.

Also verifies that `desktop/packaging/` and `desktop/scripts/` remain
self-contained with zero path dependencies on legacy `windows/src-tauri/` or
`app/AppIcon.icns`.

Usage:
  python3 -B scripts/gpui/check_3os_unity.py --check
  python3 -B scripts/gpui/check_3os_unity.py --report
  python3 -B scripts/gpui/check_3os_unity.py --json
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DESKTOP_SRC = ROOT / "desktop" / "crates" / "cloak-desktop" / "src"

# Explicit minimal allowlist of true OS FFI / `std::os::*` / hardware-backend
# compile-time seams inside `desktop/crates/cloak-desktop/src/`.
# Ratchet downward only — never add UI files here.
ALLOWED_CFG_ATTR_SEAMS: dict[str, tuple[int, str]] = {
    "main.rs": (
        4,
        "macOS `cloak_platform::macos::automation` FFI bridge and Keychain unit test",
    ),
    "runtime_packs.rs": (
        5,
        "Windows SystemRoot/System32/tar.exe, CommandExt::creation_flags, and ACL",
    ),
    "updater.rs": (
        7,
        "Windows GetSystemDirectoryW Win32 FFI, Windows ACL, and atomic rename",
    ),
    "spheres/local/content_tools.rs": (
        2,
        "Windows std::os::windows::fs::MetadataExt reparse-point guard",
    ),
    "spheres/local/library.rs": (
        4,
        "Windows-only AppContainer offline media pack module (`media.rs`) gate",
    ),
    "spheres/local/mlx_backend.rs": (
        2,
        "Single bounded Apple Silicon MLX hardware backend + cross-OS stub seam",
    ),
    "spheres/local/notebooks.rs": (
        9,
        "OS process-group/job-object FFI and Windows child process environment",
    ),
    "spheres/local/websites.rs": (
        3,
        "Linux bwrap sandbox API, Unix CommandExt::process_group, Windows creation_flags",
    ),
    "spheres/regents/handoff_bridge.rs": (
        2,
        "Windows CommandExt::creation_flags and MetadataExt reparse-point guard",
    ),
}

CFG_ATTR_RE = re.compile(r"#!?\s*\[\s*cfg\s*\(")
CFG_MACRO_RE = re.compile(r"\bcfg!\s*\(")
OS_PREDICATE_RE = re.compile(
    r'\btarget_os\s*=\s*"[^"]+"|\b(?:windows|macos)\b'
)
LEGACY_PACKAGING_RE = re.compile(r"windows/src-tauri/|app/AppIcon\.icns")


def strip_rust_comments_and_strings(text: str) -> str:
    """Replace Rust comments and string contents with spaces while preserving line numbers."""
    out: list[str] = []
    n = len(text)
    i = 0
    while i < n:
        ch = text[i]
        # Line comment // ...
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] != "\n":
                out.append(" ")
                i += 1
            continue
        # Nested block comment /* ... */
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            out.extend((" ", " "))
            i += 2
            while i < n and depth > 0:
                if text[i] == "\n":
                    out.append("\n")
                    i += 1
                elif text[i] == "/" and i + 1 < n and text[i + 1] == "*":
                    depth += 1
                    out.extend((" ", " "))
                    i += 2
                elif text[i] == "*" and i + 1 < n and text[i + 1] == "/":
                    depth -= 1
                    out.extend((" ", " "))
                    i += 2
                else:
                    out.append(" ")
                    i += 1
            continue
        # Raw string r#"..."#
        raw_start = -1
        if ch == "r":
            raw_start = i + 1
        elif ch in ("b", "c") and i + 1 < n and text[i + 1] == "r":
            raw_start = i + 2
        if raw_start != -1 and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            j = raw_start
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                closing = '"' + ("#" * hashes)
                end = text.find(closing, j + 1)
                end_pos = n if end == -1 else end + len(closing)
                for k in range(i, end_pos):
                    out.append("\n" if text[k] == "\n" else " ")
                i = end_pos
                continue
        # Standard string literal — keep `"macos"` / `"windows"` / `"linux"` intact inside cfg(...)
        if ch == '"':
            j = i + 1
            buf = ['"']
            while j < n:
                c = text[j]
                if c == "\\" and j + 1 < n:
                    buf.append("\n" if text[j + 1] == "\n" else " ")
                    buf.append(" ")
                    j += 2
                    continue
                if c == "\n":
                    buf.append("\n")
                    j += 1
                    continue
                if c == '"':
                    buf.append('"')
                    j += 1
                    break
                buf.append(c)
                j += 1
            literal = "".join(buf)
            if literal in ('"macos"', '"windows"', '"linux"', '"aarch64"', '"x86_64"'):
                out.append(literal)
            else:
                out.append("".join("\n" if c == "\n" else " " for c in literal))
            i = j
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def read_balanced_parens(text: str, open_paren_idx: int) -> tuple[str, int]:
    """Read balanced `(...)` starting at `open_paren_idx` (`text[open_paren_idx] == '('`)."""
    depth = 1
    j = open_paren_idx + 1
    n = len(text)
    while j < n and depth > 0:
        c = text[j]
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return text[open_paren_idx + 1 : j], j + 1
        j += 1
    return text[open_paren_idx + 1 : n], n


def scan_file(path: Path) -> tuple[list[tuple[int, str]], list[tuple[int, str]]]:
    """Return `(cfg_attr_hits, cfg_macro_hits)` for OS-specific predicates in `path`."""
    raw = path.read_text(encoding="utf-8")
    cleaned = strip_rust_comments_and_strings(raw)

    attr_hits: list[tuple[int, str]] = []
    for match in CFG_ATTR_RE.finditer(cleaned):
        inner, _ = read_balanced_parens(cleaned, match.end() - 1)
        if OS_PREDICATE_RE.search(inner):
            line_no = cleaned.count("\n", 0, match.start()) + 1
            snippet = " ".join(inner.split())
            attr_hits.append((line_no, f"#[cfg({snippet})]"))

    macro_hits: list[tuple[int, str]] = []
    for match in CFG_MACRO_RE.finditer(cleaned):
        inner, _ = read_balanced_parens(cleaned, match.end() - 1)
        if OS_PREDICATE_RE.search(inner):
            line_no = cleaned.count("\n", 0, match.start()) + 1
            snippet = " ".join(inner.split())
            macro_hits.append((line_no, f"cfg!({snippet})"))

    return attr_hits, macro_hits


def check_packaging_self_containment() -> list[dict[str, object]]:
    violations: list[dict[str, object]] = []
    for rel_dir in ("desktop/packaging", "desktop/scripts"):
        base = ROOT / rel_dir
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*")):
            if not path.is_file() or path.suffix.lower() in (".png", ".ico", ".icns"):
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            rel = path.relative_to(ROOT).as_posix()
            for idx, line in enumerate(text.splitlines(), start=1):
                if LEGACY_PACKAGING_RE.search(line):
                    violations.append(
                        {
                            "file": rel,
                            "line": idx,
                            "kind": "legacy-packaging-path",
                            "detail": line.strip(),
                            "fix": "Use self-contained assets under desktop/packaging/assets/.",
                        }
                    )
    return violations


def run_audit() -> dict[str, object]:
    per_file: dict[str, dict[str, object]] = {}
    violations: list[dict[str, object]] = []
    total_attrs = 0
    total_macros = 0

    for rs_path in sorted(DESKTOP_SRC.rglob("*.rs")):
        rel = rs_path.relative_to(DESKTOP_SRC).as_posix()
        attr_hits, macro_hits = scan_file(rs_path)
        total_attrs += len(attr_hits)
        total_macros += len(macro_hits)
        if attr_hits or macro_hits:
            per_file[rel] = {
                "cfg_attrs": len(attr_hits),
                "cfg_macros": len(macro_hits),
                "allowlisted_max": ALLOWED_CFG_ATTR_SEAMS.get(rel, (0, ""))[0],
            }

        for line_no, expr in macro_hits:
            violations.append(
                {
                    "file": f"desktop/crates/cloak-desktop/src/{rel}",
                    "line": line_no,
                    "kind": "disallowed-cfg-macro",
                    "detail": expr,
                    "fix": "Query `cloak_platform::PlatformCapabilities` instead of runtime `cfg!(...)`.",
                }
            )

        if attr_hits:
            if rel not in ALLOWED_CFG_ATTR_SEAMS:
                for line_no, expr in attr_hits:
                    violations.append(
                        {
                            "file": f"desktop/crates/cloak-desktop/src/{rel}",
                            "line": line_no,
                            "kind": "unallowlisted-cfg-attr",
                            "detail": expr,
                            "fix": "Move OS differences behind `cloak_platform::PlatformCapabilities` or a bounded platform seam.",
                        }
                    )
            else:
                max_allowed, reason = ALLOWED_CFG_ATTR_SEAMS[rel]
                if len(attr_hits) > max_allowed:
                    violations.append(
                        {
                            "file": f"desktop/crates/cloak-desktop/src/{rel}",
                            "line": attr_hits[-1][0],
                            "kind": "allowlist-ceiling-exceeded",
                            "detail": f"{len(attr_hits)} OS #[cfg] attrs exceed allowlisted max {max_allowed} ({reason})",
                            "fix": "Keep OS-specific #[cfg] count at or below the allowlisted seam ceiling.",
                        }
                    )

    for rel in ALLOWED_CFG_ATTR_SEAMS:
        if not (DESKTOP_SRC / rel).is_file():
            violations.append(
                {
                    "file": f"desktop/crates/cloak-desktop/src/{rel}",
                    "line": 0,
                    "kind": "stale-allowlist-entry",
                    "detail": "Allowlisted file no longer exists",
                    "fix": "Remove stale entry from ALLOWED_CFG_ATTR_SEAMS.",
                }
            )

    violations.extend(check_packaging_self_containment())

    return {
        "total_cfg_attrs": total_attrs,
        "total_cfg_macros": total_macros,
        "allowlisted_files": len(ALLOWED_CFG_ATTR_SEAMS),
        "files_with_os_cfg": len(per_file),
        "per_file": per_file,
        "violations": violations,
        "ok": len(violations) == 0,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="Enforce 3-OS unity guard (default mode; exit 1 on violation)",
    )
    parser.add_argument(
        "--report",
        action="store_true",
        help="Print per-file breakdown and exit 0",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON report",
    )
    args = parser.parse_args()

    result = run_audit()
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        print(
            f"3OS_UNITY_AUDIT: files={result['files_with_os_cfg']} "
            f"cfg_attrs={result['total_cfg_attrs']} "
            f"cfg_macros={result['total_cfg_macros']} "
            f"violations={len(result['violations'])}"
        )
        if args.report:
            for rel, info in result["per_file"].items():  # type: ignore[union-attr]
                print(
                    f"  {rel:40s} attrs={info['cfg_attrs']:2d}/{info['allowlisted_max']:2d} "
                    f"macros={info['cfg_macros']:2d}"
                )
        for v in result["violations"]:  # type: ignore[union-attr]
            print(
                f"FAIL [{v['kind']}] {v['file']}:{v['line']} — {v['detail']}\n"
                f"  Fix: {v['fix']}",
                file=sys.stderr,
            )
        if result["ok"]:
            print("3OS_UNITY_OK")

    return 0 if (args.report or result["ok"]) else 1


if __name__ == "__main__":
    raise SystemExit(main())
