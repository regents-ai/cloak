#!/usr/bin/env python3
"""Collects the live Cloak desktop parity inventory directly from the repository checkout.

Reads live sources from the active Rust GPUI app (`desktop/crates/`), shared Rust core,
reference manifests, offline guide manifest, and remaining Tauri sources while present.
Treats `reference/gpui/source-inventory.v1.json` (0.11.4 seed) as a frozen historical
migration baseline without scraping retired Swift sources, and verifies the live checkout
and current Rust GPUI implementation against the baseline and `parity-matrix.v1.json`.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
SEED_PATH = ROOT / "reference/gpui/source-inventory.v1.json"
MATRIX_PATH = ROOT / "reference/gpui/parity-matrix.v1.json"

GPUI_CHROME_REL = "desktop/crates/cloak-platform/src/chrome.rs"
GPUI_MACOS_REL = "desktop/crates/cloak-platform/src/macos.rs"
GPUI_STATE_REL = "desktop/crates/cloak-desktop/src/state.rs"

GPUI_SUB_ROUTE_ENUMS: tuple[tuple[str, str], ...] = (
    ("quill", "QuillSubRoute"),
    ("local", "LocalSubRoute"),
    ("cloud", "CloudSubRoute"),
    ("apps", "AppsSubRoute"),
    ("private_funds", "PrivateFundsSubRoute"),
    ("work", "WorkSubRoute"),
    ("regents", "RegentsSubRoute"),
    ("settings", "SettingsSubRoute"),
)

_RUST_CHAR_LIT_RE = re.compile(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'")
_RUST_TOKEN_RE = re.compile(
    r'r(#*)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|\'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\'\\])\'|//[^\n]*|/\*[\s\S]*?\*/'
)


def git_head(root: Path = ROOT) -> str:
    try:
        return (
            subprocess.check_output(
                ["git", "-C", str(root), "rev-parse", "HEAD"],
                stderr=subprocess.DEVNULL,
                text=True,
            )
            .strip()
        )
    except Exception:
        return "unknown"


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def _norm_token(value: str) -> str:
    return re.sub(r"[^a-z0-9]+", "", value.replace("&", "and").lower())


def _strip_rust_comments(text: str) -> str:
    """Replace Rust comments with spaces while keeping literals and line numbers."""
    return _RUST_TOKEN_RE.sub(
        lambda m: re.sub(r"[^\n]", " ", m.group(0)) if m.group(0).startswith("/") else m.group(0),
        text,
    )


def _extract_delimited_body(cleaned: str, open_idx: int, open_ch: str, close_ch: str) -> str:
    """Return balanced substring inside `open_ch...close_ch` from comment-stripped Rust text."""
    depth = 1
    i = open_idx + 1
    n = len(cleaned)
    while i < n and depth > 0:
        ch = cleaned[i]
        if ch == "'":
            m_ch = _RUST_CHAR_LIT_RE.match(cleaned, i)
            if m_ch:
                i = m_ch.end()
                continue
        if ch == '"':
            i += 1
            while i < n:
                if cleaned[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                if cleaned[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return cleaned[open_idx + 1 : i]
        i += 1
    return cleaned[open_idx + 1 :]


def extract_ts_union(text: str, type_name: str) -> tuple[int, list[str]]:
    pattern = re.compile(
        rf"(?:export\s+)?type\s+{re.escape(type_name)}\s*=\s*([^;]+);",
        re.MULTILINE | re.DOTALL,
    )
    m = pattern.search(text)
    if not m:
        return (0, [])
    line = text[: m.start()].count("\n") + 1
    values = re.findall(r'"([^"]+)"', m.group(1))
    return (line, values)


def extract_ts_inline_union(text: str, field_name: str) -> tuple[int, list[str]]:
    pattern = re.compile(rf"\b{re.escape(field_name)}\??\s*:\s*([^;,\n}}]+)")
    m = pattern.search(text)
    if not m:
        return (0, [])
    line = text[: m.start()].count("\n") + 1
    values = re.findall(r'"([^"]+)"', m.group(1))
    return (line, values)


def extract_ts_const_values(text: str, const_name: str) -> tuple[int, list[str]]:
    pattern = re.compile(
        rf"const\s+{re.escape(const_name)}\b[^=]*=\s*\[(.*?)\];",
        re.MULTILINE | re.DOTALL,
    )
    m = pattern.search(text)
    if not m:
        return (0, [])
    line = text[: m.start()].count("\n") + 1
    values = re.findall(r'value:\s*"([^"]+)"', m.group(1))
    if not values:
        values = re.findall(r'id:\s*"([^"]+)"', m.group(1))
    return (line, values)


def extract_rust_enum_variants(cleaned: str, enum_name: str) -> list[tuple[str, int]]:
    m = re.search(rf"\bpub(?:\([^)]*\))?\s+enum\s+{re.escape(enum_name)}\b[^{{]*\{{", cleaned)
    if not m:
        return []
    open_idx = m.end() - 1
    body = _extract_delimited_body(cleaned, open_idx, "{", "}")
    base_line = cleaned[: open_idx + 1].count("\n") + 1
    variants: list[tuple[str, int]] = []
    depth = 0
    expect_variant = True
    i = 0
    n = len(body)
    while i < n:
        ch = body[i]
        if ch == "'":
            m_ch = _RUST_CHAR_LIT_RE.match(body, i)
            if m_ch:
                i = m_ch.end()
                continue
        if ch == '"':
            i += 1
            while i < n:
                if body[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                if body[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        if ch in "{([":
            depth += 1
        elif ch in "})]":
            depth = max(0, depth - 1)
        elif depth == 0:
            if ch == ",":
                expect_variant = True
            elif expect_variant and ch.isupper():
                j = i + 1
                while j < n and (body[j].isalnum() or body[j] == "_"):
                    j += 1
                variants.append((body[i:j], base_line + body[:i].count("\n")))
                expect_variant = False
                i = j
                continue
        i += 1
    return variants


def extract_rust_sub_route_enum(
    cleaned: str, enum_name: str
) -> list[tuple[str, int, str, list[str]]]:
    m = re.search(rf"\bpub(?:\([^)]*\))?\s+enum\s+{re.escape(enum_name)}\b[^{{]*\{{", cleaned)
    if not m:
        return []
    open_idx = m.end() - 1
    body = _extract_delimited_body(cleaned, open_idx, "{", "}")
    base_line = cleaned[: open_idx + 1].count("\n") + 1
    entries: list[tuple[str, int, str, list[str]]] = []
    for match in re.finditer(
        r'\b([A-Z][A-Za-z0-9_]*)\s*=>\s*"([^"]+)"(?:\s*\|\s*\[([^\]]*)\])?',
        body,
        re.DOTALL,
    ):
        entries.append(
            (
                match.group(1),
                base_line + body[: match.start(1)].count("\n"),
                match.group(2),
                re.findall(r'"([^"]+)"', match.group(3) or ""),
            )
        )
    return entries


def extract_rust_wheel_sectors(cleaned: str) -> list[tuple[str, int]]:
    m_impl = re.search(r"\bimpl\s+WheelSector\b[^{]*\{", cleaned)
    if not m_impl:
        return []
    impl_open = m_impl.end() - 1
    impl_body = _extract_delimited_body(cleaned, impl_open, "{", "}")
    m_meta = re.search(r"\bfn\s+meta\b[^{]*\{", impl_body)
    if not m_meta:
        return []
    meta_open = impl_open + 1 + m_meta.end() - 1
    meta_body = _extract_delimited_body(cleaned, meta_open, "{", "}")
    base_line = cleaned[: meta_open + 1].count("\n") + 1
    sectors: list[tuple[str, int]] = []
    seen: set[str] = set()
    for match in re.finditer(
        r'Self::[A-Z][A-Za-z0-9_]*\s*=>\s*\(\s*"([a-z][a-z0-9_-]*)"',
        meta_body,
    ):
        slug = match.group(1)
        if slug not in seen:
            seen.add(slug)
            sectors.append((slug, base_line + meta_body[: match.start(1)].count("\n")))
    return sectors


def extract_rust_sphere_tokens(cleaned: str) -> tuple[list[tuple[str, int]], set[str]]:
    variants = extract_rust_enum_variants(cleaned, "CloakSphere")
    tokens = {_norm_token(name) for name, _ in variants}
    m_impl = re.search(r"\bimpl\s+CloakSphere\b[^{]*\{", cleaned)
    if m_impl:
        impl_body = _extract_delimited_body(cleaned, m_impl.end() - 1, "{", "}")
        m_title = re.search(r"\bfn\s+full_title\b[^{]*\{", impl_body)
        if m_title:
            title_body = _extract_delimited_body(impl_body, m_title.end() - 1, "{", "}")
            for label in re.findall(r'"([^"]+)"', title_body):
                tokens.add(_norm_token(label))
    return variants, tokens


def extract_macos_rust_automation(
    cleaned: str,
) -> tuple[list[tuple[str, int]], list[tuple[str, int]]]:
    intents: list[tuple[str, int]] = []
    scripts: list[tuple[str, int]] = []

    # Preserve the migration inventory by reading the Rust action mapping.
    # These names do not imply that a macOS Shortcuts extension is installed.
    function = re.search(r"\bpub\s+fn\s+map_intent\([^{}]*\)\s*->[^{]+\{", cleaned)
    if function:
        body = _extract_delimited_body(cleaned, function.end() - 1, "{", "}")
        base_line = cleaned[: function.end()].count("\n") + 1
        for match in re.finditer(r'"([A-Za-z0-9_]+Intent)"\s*=>', body):
            intents.append((match.group(1), base_line + body[: match.start()].count("\n")))

    m_scripts = re.search(r"\bpub\s+const\s+MACOS_APPLESCRIPT_COMMANDS\b[^=]*=\s*&\[", cleaned)
    if m_scripts:
        open_idx = m_scripts.end() - 1
        body = _extract_delimited_body(cleaned, open_idx, "[", "]")
        base_line = cleaned[: open_idx + 1].count("\n") + 1
        seen_s: set[str] = set()
        for match in re.finditer(
            r'as_cmd!\(\s*"([^"]+)"|command_name\s*:\s*"([^"]+)"',
            body,
            re.DOTALL,
        ):
            cmd = match.group(1) or match.group(2)
            if cmd and cmd not in seen_s:
                seen_s.add(cmd)
                scripts.append((cmd, base_line + body[: match.start()].count("\n")))

    return intents, scripts


def collect_gpui_surface(root: Path = ROOT) -> dict[str, Any]:
    chrome_path = root / GPUI_CHROME_REL
    macos_path = root / GPUI_MACOS_REL
    state_path = root / GPUI_STATE_REL

    spheres: list[tuple[str, int]] = []
    sphere_tokens: set[str] = set()
    if state_path.exists():
        spheres, sphere_tokens = extract_rust_sphere_tokens(_strip_rust_comments(read_text(state_path)))

    wheel_variants: list[tuple[str, int]] = []
    wheel_sectors: list[tuple[str, int]] = []
    shell_commands: list[tuple[str, int]] = []
    transient_surfaces: list[tuple[str, int]] = []
    sub_routes: dict[str, list[tuple[str, int, str, list[str]]]] = {}
    route_tokens: dict[str, set[str]] = {}
    work_pearl_redirect = False
    if chrome_path.exists():
        cleaned = _strip_rust_comments(read_text(chrome_path))
        wheel_variants = extract_rust_enum_variants(cleaned, "WheelSector")
        wheel_sectors = extract_rust_wheel_sectors(cleaned)
        shell_commands = extract_rust_enum_variants(cleaned, "ShellCommand")
        transient_surfaces = extract_rust_enum_variants(cleaned, "TransientSurfaceKind")
        for key, enum_name in GPUI_SUB_ROUTE_ENUMS:
            entries = extract_rust_sub_route_enum(cleaned, enum_name)
            sub_routes[key] = entries
            route_tokens[key] = {
                _norm_token(tok)
                for _, _, canonical, aliases in entries
                for tok in (canonical, *aliases)
            }
        work_pearl_redirect = bool(
            re.search(r'slug\s*==\s*"pearl"[\s\S]{0,120}CloudSubRoute::Pearl', cleaned)
        )

    mac_intents: list[tuple[str, int]] = []
    mac_scripts: list[tuple[str, int]] = []
    if macos_path.exists():
        mac_intents, mac_scripts = extract_macos_rust_automation(
            _strip_rust_comments(read_text(macos_path))
        )

    return {
        "chrome_exists": chrome_path.exists(),
        "macos_exists": macos_path.exists(),
        "state_exists": state_path.exists(),
        "spheres": spheres,
        "sphere_tokens": sphere_tokens,
        "wheel_variants": wheel_variants,
        "wheel_sectors": wheel_sectors,
        "shell_commands": shell_commands,
        "transient_surfaces": transient_surfaces,
        "sub_routes": sub_routes,
        "route_tokens": route_tokens,
        "work_pearl_redirect": work_pearl_redirect,
        "mac_intents": mac_intents,
        "mac_scripts": mac_scripts,
    }


def extract_tauri_commands(text: str) -> list[tuple[str, int]]:
    m = re.search(r"tauri::generate_handler!\[(.*?)\]", text, re.DOTALL)
    if not m:
        return []
    block = m.group(1)
    base_offset = m.start(1)
    cmds: list[tuple[str, int]] = []
    seen: set[str] = set()
    for match in re.finditer(r"([A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*)", block):
        name = match.group(1)
        if name in {"cfg", "target_os", "not", "all", "any"} or name in seen:
            continue
        seen.add(name)
        cmds.append((name, text[: base_offset + match.start()].count("\n") + 1))
    return cmds


def extract_ffi_inventory(text: str) -> tuple[list[tuple[str, int]], list[tuple[str, int]]]:
    namespaces: list[tuple[str, int]] = []
    literals: list[tuple[str, int]] = []
    seen_ns: set[str] = set()
    seen_lit: set[str] = set()

    m_dispatch = re.search(r"pub\s+fn\s+dispatch\s*\(", text)
    if m_dispatch:
        start = m_dispatch.start()
        m_next = re.search(r"\n(?:pub\s+)?fn\s+", text[start + 10 :])
        body = text[start : start + 10 + m_next.start()] if m_next else text[start:]
        base_line = text[:start].count("\n") + 1
        for offset, line in enumerate(body.splitlines()):
            if "=>" not in line:
                continue
            lhs = line.split("=>", 1)[0]
            pat_part = lhs.split(" if ", 1)[0]
            for ns in re.findall(r'"([a-z][a-z0-9_]*)"', pat_part):
                if ns not in seen_ns:
                    seen_ns.add(ns)
                    namespaces.append((ns, base_line + offset))
            for lit in re.findall(r'op\s*==\s*"([a-z][a-z0-9_]*\.[a-z0-9_]+)"', lhs):
                if lit not in seen_lit:
                    seen_lit.add(lit)
                    literals.append((lit, base_line + offset))

    _scan_ffi_literals(text, 1, seen_lit, literals)
    return namespaces, literals


def _scan_ffi_literals(
    text: str, base_line: int, seen_lit: set[str], literals: list[tuple[str, int]]
) -> None:
    for offset, line in enumerate(text.splitlines()):
        lineno = base_line + offset
        if "=>" not in line:
            for lit in re.findall(r'\bif\s+op\s*==\s*"([a-z][a-z0-9_]*\.[a-z0-9_]+)"', line):
                if lit not in seen_lit:
                    seen_lit.add(lit)
                    literals.append((lit, lineno))
            continue
        lhs = line.split("=>", 1)[0]
        if "Err(" in lhs or "Ok(" in lhs:
            continue
        for lit in re.findall(r'"([a-z][a-z0-9_]*\.[a-z0-9_]+)"', lhs):
            if lit not in seen_lit:
                seen_lit.add(lit)
                literals.append((lit, lineno))


def _scan_pub_fn_literals(
    path: Path, fn_name: str, seen_lit: set[str], literals: list[tuple[str, int]]
) -> None:
    if not path.exists():
        return
    text = read_text(path)
    m = re.search(rf"pub\s+fn\s+{re.escape(fn_name)}\s*\(", text)
    if not m:
        return
    start = m.start()
    m_next = re.search(
        r"\n(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+|\n#\[cfg\(test\)\]|$",
        text[start + 10 :],
    )
    body = text[start : start + 10 + m_next.start()] if m_next else text[start:]
    _scan_ffi_literals(body, text[:start].count("\n") + 1, seen_lit, literals)


def collect_live_rows(root: Path = ROOT, gpui: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    gpui_surface = gpui if gpui is not None else collect_gpui_surface(root)

    def add(row_id: str, source: str, line: int, **extra: Any) -> None:
        item: dict[str, Any] = {"id": row_id, "source": source, "line": line}
        item.update(extra)
        rows.append(item)

    # 1. Tauri navigation (`windows/src/lib/navigation.ts`, while present)
    nav_path = root / "windows/src/lib/navigation.ts"
    if nav_path.exists():
        nav = read_text(nav_path)
        for prefix, ts_type in [
            ("tauri.sphere", "CloakSphere"),
            ("tauri.work", "LocalWorkTab"),
            ("tauri.local", "LocalPage"),
            ("tauri.cloud", "CloudProviderTab"),
            ("tauri.settings", "SettingsTab"),
        ]:
            ln, vals = extract_ts_union(nav, ts_type)
            for v in vals:
                add(f"{prefix}.{v}", "nav", ln)
        ln_apps, apps_vals = extract_ts_inline_union(nav, "appsTab")
        for v in apps_vals:
            add(f"tauri.apps.{v}", "nav", ln_apps)
        seen_regents: set[str] = set()
        m_reg = re.search(r"const\s+REGENTS_SLUGS\b[^=]*=\s*\[(.*?)\]", nav, re.DOTALL)
        if m_reg:
            for ms in re.finditer(r'"([a-z0-9_-]+)"', m_reg.group(1)):
                if ms.group(1) not in seen_regents:
                    seen_regents.add(ms.group(1))
                    add(
                        f"tauri.regents.{ms.group(1)}",
                        "nav",
                        nav[: m_reg.start(1) + ms.start()].count("\n") + 1,
                    )
        for m in re.finditer(r'slug:\s*"([a-z0-9_-]+)"', nav):
            if m.group(1) not in seen_regents:
                seen_regents.add(m.group(1))
                add(f"tauri.regents.{m.group(1)}", "nav", nav[: m.start()].count("\n") + 1)

    # 2. Tauri wallet tabs & rails (`windows/src/views/ShieldedWalletView.tsx`, while present)
    wallet_path = root / "windows/src/views/ShieldedWalletView.tsx"
    if wallet_path.exists():
        wtxt = read_text(wallet_path)
        ln, tabs = extract_ts_union(wtxt, "SubTab")
        for t in tabs:
            add(f"tauri.wallet.{t}", "wallet", ln)
        ln_r, rails = extract_ts_const_values(wtxt, "RAIL_OPTIONS")
        for r in rails:
            add(f"tauri.rail.{r}", "wallet", ln_r)

    # 3. Rust GPUI Command Wheel & macOS automation (`desktop/crates/cloak-platform/`)
    for slug, ln in gpui_surface["wheel_sectors"]:
        add(f"wheel.{slug}", "gpuiChrome", ln)
    for intent_name, ln in gpui_surface["mac_intents"]:
        add(f"mac.intent.{intent_name}", "gpuiMacos", ln)
    for script_cmd, ln in gpui_surface["mac_scripts"]:
        add(f"mac.script.{script_cmd}", "gpuiMacos", ln)

    # 4. Tauri commands (`windows/src-tauri/src/lib.rs`, while present)
    cmd_path = root / "windows/src-tauri/src/lib.rs"
    if cmd_path.exists():
        for cname, ln in extract_tauri_commands(read_text(cmd_path)):
            add(f"tauri.command.{cname}", "cmd", ln)

    # 5. FFI namespaces & candidate literals (`core/crates/cloak-ffi/src/dispatch.rs`)
    ffi_path = root / "core/crates/cloak-ffi/src/dispatch.rs"
    if ffi_path.exists():
        nss, lits = extract_ffi_inventory(read_text(ffi_path))
        seen_lit = {lit for lit, _ in lits}
        for rel, fn_name in [
            ("core/crates/cloak-core/src/science.rs", "dispatch_science_action"),
            ("core/crates/cloak-core/src/notebooks/mod.rs", "dispatch_notebooks_action"),
        ]:
            _scan_pub_fn_literals(root / rel, fn_name, seen_lit, lits)
        for ns, ln in nss:
            add(f"ffi.namespace.{ns}", "ffi", ln)
        for lit, ln in lits:
            add(f"ffi.literal.{lit}", "ffi", ln)

    # 6. Capability manifest, MCP matrix, Contracts ABI, Offline guide manifest
    cap_path = root / "reference/capability-manifest.v1.json"
    if cap_path.exists():
        cap_json = json.loads(read_text(cap_path))
        for c in cap_json.get("capabilities", []):
            if c.get("id"):
                add(f"capability.{c['id']}", "manifest", 1, platform=c.get("platform", ""))
        for r in cap_json.get("routes", []):
            if r.get("id"):
                add(f"route.{r['id']}", "manifest", 1, label=r.get("label", ""))

    mcp_path = root / "reference/mcp-authz-matrix.v1.json"
    if mcp_path.exists():
        domains = json.loads(read_text(mcp_path)).get("domains", [])
        if isinstance(domains, list):
            for dom in domains:
                did = dom.get("domainId") or dom.get("id") or dom.get("domain")
                if did:
                    add(f"mcp.domain.{did}", "mcp", 1)
        elif isinstance(domains, dict):
            for did in domains:
                add(f"mcp.domain.{did}", "mcp", 1)

    abi_path = root / "reference/contracts-manifest.v1.json"
    if abi_path.exists():
        abi_json = json.loads(read_text(abi_path))
        abi_syms = abi_json.get("abi", {}).get("entrypoints", []) or abi_json.get(
            "cAbiSymbols", abi_json.get("symbols", [])
        )
        for sym in abi_syms:
            name = sym.get("name") if isinstance(sym, dict) else sym
            if name:
                add(f"abi.{name}", "abi", 1)

    offline_manifest = root / "docs/offline/manifest.json"
    if offline_manifest.exists():
        for p in json.loads(read_text(offline_manifest)).get("pages", []):
            if p.get("key"):
                add(f"docs.{p['key']}", "docs", 1, path=p.get("path", ""))

    return rows


def validate_gpui_implementation(
    root: Path,
    seed: dict[str, Any],
    live_rows: list[dict[str, Any]],
    matrix: dict[str, Any],
    gpui: dict[str, Any],
) -> list[str]:
    errors: list[str] = []

    for label, exists, items in [
        (f"{GPUI_STATE_REL} (CloakSphere)", gpui["state_exists"], gpui["spheres"]),
        (f"{GPUI_CHROME_REL} (WheelSector)", gpui["chrome_exists"], gpui["wheel_sectors"]),
        (f"{GPUI_CHROME_REL} (ShellCommand)", gpui["chrome_exists"], gpui["shell_commands"]),
        (f"{GPUI_CHROME_REL} (TransientSurfaceKind)", gpui["chrome_exists"], gpui["transient_surfaces"]),
        (f"{GPUI_MACOS_REL} (MacOsAutomationBridge::map_intent)", gpui["macos_exists"], gpui["mac_intents"]),
        (f"{GPUI_MACOS_REL} (MACOS_APPLESCRIPT_COMMANDS)", gpui["macos_exists"], gpui["mac_scripts"]),
    ]:
        if not exists:
            errors.append(f"Missing active Rust GPUI source: {label}")
        elif not items:
            errors.append(f"Active Rust GPUI source parsed zero items: {label}")

    for key, enum_name in GPUI_SUB_ROUTE_ENUMS:
        if gpui["chrome_exists"] and not gpui["sub_routes"].get(key):
            errors.append(f"Active Rust GPUI enum {enum_name} parsed zero routes in {GPUI_CHROME_REL}")

    wheel_variant_slugs = {v.lower() for v, _ in gpui["wheel_variants"]}
    wheel_meta_slugs = {s for s, _ in gpui["wheel_sectors"]}
    if wheel_variant_slugs and wheel_meta_slugs and wheel_variant_slugs != wheel_meta_slugs:
        errors.append(
            f"WheelSector enum/meta mismatch in {GPUI_CHROME_REL}: "
            f"enum={sorted(wheel_variant_slugs)} meta={sorted(wheel_meta_slugs)}"
        )

    wheel_ts = root / "windows/src/lib/commandWheel.ts"
    if wheel_ts.exists():
        _, ts_sectors = extract_ts_union(read_text(wheel_ts), "CommandWheelSector")
        if not ts_sectors:
            _, ts_sectors = extract_ts_union(read_text(wheel_ts), "CommandWheelSectorId")
        if set(ts_sectors) != wheel_meta_slugs:
            errors.append(
                f"Cross-platform CommandWheelSector drift: rust={sorted(wheel_meta_slugs)} "
                f"tauri={sorted(set(ts_sectors))}"
            )

    live_cats = {category_of(r["id"]) for r in live_rows}
    for req_cat, rel in [
        ("capability", "reference/capability-manifest.v1.json"),
        ("route", "reference/capability-manifest.v1.json"),
        ("mcp", "reference/mcp-authz-matrix.v1.json"),
        ("docs", "docs/offline/manifest.json"),
    ]:
        if req_cat not in live_cats:
            errors.append(f"Live registry yielded zero '{req_cat}' rows ({rel})")

    combined_ids = {r["id"] for r in seed.get("rows", [])} | {r["id"] for r in live_rows}

    def suffixes(prefix: str) -> list[str]:
        return sorted(rid[len(prefix) :] for rid in combined_ids if rid.startswith(prefix))

    route_tokens = gpui["route_tokens"]
    work_tokens = set(route_tokens.get("work", set()))
    if gpui["work_pearl_redirect"] and "pearl" in route_tokens.get("cloud", set()):
        work_tokens.add("pearl")

    checks: list[tuple[str, list[str], set[str], bool]] = [
        ("mac.sphere -> CloakSphere", suffixes("mac.sphere."), gpui["sphere_tokens"], True),
        ("tauri.sphere -> CloakSphere", suffixes("tauri.sphere."), gpui["sphere_tokens"], True),
        ("wheel -> WheelSector", suffixes("wheel."), wheel_meta_slugs, False),
        ("mac.local -> LocalSubRoute", suffixes("mac.local."), route_tokens.get("local", set()), True),
        ("tauri.local -> LocalSubRoute", suffixes("tauri.local."), route_tokens.get("local", set()), True),
        ("mac.cloud -> CloudSubRoute", suffixes("mac.cloud."), route_tokens.get("cloud", set()), True),
        ("tauri.cloud -> CloudSubRoute", suffixes("tauri.cloud."), route_tokens.get("cloud", set()), True),
        ("mac.apps -> AppsSubRoute", suffixes("mac.apps."), route_tokens.get("apps", set()), True),
        ("tauri.apps -> AppsSubRoute", suffixes("tauri.apps."), route_tokens.get("apps", set()), True),
        ("mac.wallet -> PrivateFundsSubRoute", suffixes("mac.wallet."), route_tokens.get("private_funds", set()), True),
        ("mac.work -> WorkSubRoute", suffixes("mac.work."), work_tokens, True),
        ("tauri.work -> WorkSubRoute", suffixes("tauri.work."), work_tokens, True),
        ("tauri.regents -> RegentsSubRoute", suffixes("tauri.regents."), route_tokens.get("regents", set()), True),
        ("mac.settings -> SettingsSubRoute", suffixes("mac.settings."), route_tokens.get("settings", set()), True),
        ("tauri.settings -> SettingsSubRoute", suffixes("tauri.settings."), route_tokens.get("settings", set()), True),
        ("mac.intent -> MacOsAutomationBridge::map_intent", suffixes("mac.intent."), {n for n, _ in gpui["mac_intents"]}, False),
        ("mac.script -> MACOS_APPLESCRIPT_COMMANDS", suffixes("mac.script."), {c for c, _ in gpui["mac_scripts"]}, False),
    ]
    for label, expected, actual, normalize in checks:
        missing = [item for item in expected if (_norm_token(item) if normalize else item) not in actual]
        if missing:
            errors.append(f"Rust GPUI parity gap ({label}): {len(missing)} missing (first 5: {missing[:5]})")

    missing_routes = [
        r for r in suffixes("route.") if r != "local" and _norm_token(r) not in route_tokens.get("cloud", set())
    ]
    if missing_routes:
        errors.append(f"Rust GPUI CloudSubRoute missing capability-manifest routes: {missing_routes[:5]}")
    if "route.local" in combined_ids and "models" not in route_tokens.get("local", set()):
        errors.append("Rust GPUI LocalSubRoute missing 'models' for route.local")

    checked_owners: set[str] = set()
    for outcome in matrix.get("outcomes", []):
        owner = str(outcome.get("destinationOwner") or "").strip()
        if not owner:
            continue
        owner_path = owner.split()[0]
        if owner_path in checked_owners:
            continue
        checked_owners.add(owner_path)
        if not owner_path.startswith("desktop/crates/") or not (root / owner_path).exists():
            errors.append(f"Parity matrix destinationOwner path missing in checkout: {owner_path}")

    return errors


def category_of(row_id: str) -> str:
    parts = row_id.split(".")
    if parts[0] in {"tauri", "mac", "ffi"} and len(parts) >= 2:
        return f"{parts[0]}.{parts[1]}"
    return parts[0]


def default_destination_owner(row_id: str) -> str:
    if row_id.startswith(("tauri.sphere.chat", "mac.sphere.chat", "docs.cloak/chat")):
        return "desktop/crates/cloak-desktop/src/spheres/chat.rs (WP-2A)"
    if row_id.startswith(("tauri.local.", "mac.local.", "docs.cloak/local/")):
        return "desktop/crates/cloak-desktop/src/spheres/local.rs (WP-2B/WP-2C)"
    if row_id.startswith(("tauri.cloud.", "mac.cloud.", "route.", "docs.cloak/cloud")):
        return "desktop/crates/cloak-desktop/src/spheres/cloud.rs (WP-2D)"
    if row_id.startswith(("tauri.apps.", "mac.apps.", "mcp.", "docs.cloak/apps", "docs.cloak/claude-code", "docs.cloak/firewall")):
        return "desktop/crates/cloak-desktop/src/spheres/apps.rs (WP-2E)"
    if row_id.startswith(("tauri.wallet.", "tauri.rail.", "mac.wallet.", "docs.cloak/private", "docs.cloak/wallets")):
        return "desktop/crates/cloak-desktop/src/spheres/private_funds.rs (WP-2F/WP-2G)"
    if row_id.startswith(("tauri.work.", "mac.work.", "docs.cloak/work/")):
        return "desktop/crates/cloak-desktop/src/spheres/work.rs (WP-2H/WP-2I)"
    if row_id.startswith(("tauri.regents.", "mac.sphere.regents", "tauri.sphere.regents")):
        return "desktop/crates/cloak-desktop/src/spheres/regents.rs (WP-2J)"
    if row_id.startswith(("tauri.settings.", "mac.settings.", "docs.cloak/settings", "docs.cloak/trust-and-receipts", "docs.cloak/reference")):
        return "desktop/crates/cloak-desktop/src/spheres/settings.rs (WP-1D)"
    if row_id.startswith(("wheel.", "mac.window.", "mac.intent.", "mac.script.", "docs.cloak/quick-controls", "docs.cloak/install", "docs.cloak/devices-and-mobile", "docs.cloak")):
        return "desktop/crates/cloak-desktop/src/router.rs + WP-1A/WP-1B"
    if row_id.startswith(("tauri.command.", "ffi.", "abi.", "capability.")):
        return "desktop/crates/cloak-desktop-service + cloak-host-runtime (WP-0C/Wave 1-2)"
    return "desktop/crates/cloak-desktop (WP-2-INT)"


def sync_parity_matrix(seed: dict[str, Any], live_rows: list[dict[str, Any]], head_sha: str) -> dict[str, Any]:
    existing: dict[str, dict[str, Any]] = {}
    if MATRIX_PATH.exists():
        cur = json.loads(read_text(MATRIX_PATH))
        for entry in cur.get("outcomes", []):
            existing[entry["id"]] = entry

    combined_by_id: dict[str, dict[str, Any]] = {}
    for row in seed.get("rows", []):
        combined_by_id[row["id"]] = {**row, "origin": "seed-0.11.4"}
    for row in live_rows:
        rid = row["id"]
        if rid not in combined_by_id:
            combined_by_id[rid] = {**row, "origin": f"live-{head_sha[:9]}"}

    outcomes: list[dict[str, Any]] = []
    for rid in sorted(combined_by_id):
        src = combined_by_id[rid]
        if rid in existing:
            outcomes.append(existing[rid])
            continue
        outcomes.append(
            {
                "id": rid,
                "category": category_of(rid),
                "source": src["source"],
                "line": src["line"],
                "origin": src["origin"],
                "destinationOwner": default_destination_owner(rid),
                "platforms": {
                    "macos": {"status": "unverified", "evidence": None},
                    "windows": {"status": "unverified", "evidence": None},
                    "linux": {"status": "unverified", "evidence": None},
                },
                "notes": [],
            }
        )

    return {
        "schema": "cloak.gpui.parity-matrix.v1",
        "seedCommit": seed["revisions"]["c"]["rev"],
        "lastCollectedCommit": head_sha,
        "totalOutcomes": len(outcomes),
        "outcomes": outcomes,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Collect live Cloak GPUI parity inventory.")
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify frozen baseline, live checkout IDs, and current Rust GPUI parity",
    )
    parser.add_argument(
        "--sync-matrix",
        action="store_true",
        help="Initialize/sync reference/gpui/parity-matrix.v1.json with unverified cells",
    )
    parser.add_argument("--write-live", type=Path, help="Write recomputed live inventory JSON to path")
    args = parser.parse_args()

    seed = json.loads(read_text(SEED_PATH))
    gpui = collect_gpui_surface(ROOT)
    live_rows = collect_live_rows(ROOT, gpui=gpui)
    head_sha = git_head(ROOT)

    live_ids = [r["id"] for r in live_rows]
    dupes = [rid for rid, cnt in Counter(live_ids).items() if cnt > 1]
    seed_ids = {r["id"] for r in seed.get("rows", [])}
    live_id_set = set(live_ids)

    if args.write_live:
        counts = Counter(category_of(rid) for rid in live_id_set)
        payload = {
            "schema": "cloak.gpui.live-inventory.v1",
            "commit": head_sha,
            "seedCommit": seed["revisions"]["c"]["rev"],
            "counts": dict(sorted(counts.items())),
            "gpui": {
                "spheres": [name for name, _ in gpui["spheres"]],
                "wheelSectors": [slug for slug, _ in gpui["wheel_sectors"]],
                "shellCommands": [name for name, _ in gpui["shell_commands"]],
                "transientSurfaces": [name for name, _ in gpui["transient_surfaces"]],
                "subRoutes": {
                    key: [canonical for _, _, canonical, _ in entries]
                    for key, entries in sorted(gpui["sub_routes"].items())
                },
                "macIntents": [name for name, _ in gpui["mac_intents"]],
                "macScripts": [cmd for cmd, _ in gpui["mac_scripts"]],
            },
            "rows": live_rows,
        }
        args.write_live.parent.mkdir(parents=True, exist_ok=True)
        args.write_live.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    if args.sync_matrix:
        matrix = sync_parity_matrix(seed, live_rows, head_sha)
        MATRIX_PATH.parent.mkdir(parents=True, exist_ok=True)
        MATRIX_PATH.write_text(json.dumps(matrix, indent=2) + "\n", encoding="utf-8")
        print(
            f"SYNC_OK: wrote {matrix['totalOutcomes']} outcomes to {MATRIX_PATH.relative_to(ROOT)} "
            f"(seed={len(seed_ids)}, live={len(live_id_set)}, added_vs_seed={len(live_id_set - seed_ids)}, "
            f"seed_only_not_on_head={len(seed_ids - live_id_set)})"
        )

    if args.check or not (args.sync_matrix or args.write_live):
        errors: list[str] = []
        if dupes:
            errors.append(f"Duplicate live reference IDs: {dupes[:10]}")
        if not MATRIX_PATH.exists():
            errors.append(f"Missing {MATRIX_PATH.relative_to(ROOT)}; run --sync-matrix first.")
        else:
            matrix = json.loads(read_text(MATRIX_PATH))
            matrix_ids = {o["id"] for o in matrix.get("outcomes", [])}
            missing_seed = sorted(seed_ids - matrix_ids)
            missing_live = sorted(live_id_set - matrix_ids)
            if missing_seed:
                errors.append(
                    f"{len(missing_seed)} seed IDs missing from parity matrix (first 5: {missing_seed[:5]})"
                )
            if missing_live:
                errors.append(
                    f"{len(missing_live)} live checkout IDs missing from parity matrix (first 5: {missing_live[:5]})"
                )
            errors.extend(validate_gpui_implementation(ROOT, seed, live_rows, matrix, gpui))

        gpui_subroute_count = sum(len(v) for v in gpui["sub_routes"].values())
        print(
            f"INVENTORY_CHECK: head={head_sha[:9]} seed_ids={len(seed_ids)} live_ids={len(live_id_set)} "
            f"live_only={len(live_id_set - seed_ids)} seed_only={len(seed_ids - live_id_set)} "
            f"gpui_spheres={len(gpui['spheres'])} gpui_subroutes={gpui_subroute_count} "
            f"gpui_wheel={len(gpui['wheel_sectors'])} "
            f"gpui_macos_auto={len(gpui['mac_intents']) + len(gpui['mac_scripts'])}"
        )
        if errors:
            for e in errors:
                print(f"ERROR: {e}", file=sys.stderr)
            return 1
        print("INVENTORY_OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
