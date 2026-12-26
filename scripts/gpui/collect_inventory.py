#!/usr/bin/env python3
"""Collects the live Cloak desktop parity inventory directly from the repository checkout.

Recomputes the live desktop inventory from TypeScript, Rust, XML, and JSON
registries rather than trusting static counts. Compares the live checkout against
`reference/gpui/source-inventory.v1.json` (0.11.4 seed) and `reference/gpui/parity-matrix.v1.json`.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
SEED_PATH = ROOT / "reference/gpui/source-inventory.v1.json"
MATRIX_PATH = ROOT / "reference/gpui/parity-matrix.v1.json"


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
        if name in {"cfg", "target_os", "not", "all", "any"}:
            continue
        if name in seen:
            continue
        seen.add(name)
        line = text[: base_offset + match.start()].count("\n") + 1
        cmds.append((name, line))
    return cmds


def extract_ffi_inventory(text: str) -> tuple[list[tuple[str, int]], list[tuple[str, int]]]:
    namespaces: list[tuple[str, int]] = []
    literals: list[tuple[str, int]] = []
    seen_ns: set[str] = set()
    seen_lit: set[str] = set()

    # 1. Top-level router `pub fn dispatch(op: &str, ...)` namespaces and inline guarded ops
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

    # 2. All dotted `"namespace.op"` match arms across `dispatch.rs`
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
    base_line = text[:start].count("\n") + 1
    _scan_ffi_literals(body, base_line, seen_lit, literals)


def collect_live_rows(root: Path = ROOT) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []

    def add(row_id: str, source: str, line: int, **extra: Any) -> None:
        item: dict[str, Any] = {"id": row_id, "source": source, "line": line}
        item.update(extra)
        rows.append(item)

    # 1. Tauri navigation (`windows/src/lib/navigation.ts`)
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
                    add(f"tauri.regents.{ms.group(1)}", "nav", nav[: m_reg.start(1) + ms.start()].count("\n") + 1)
        for m in re.finditer(r'slug:\s*"([a-z0-9_-]+)"', nav):
            if m.group(1) not in seen_regents:
                seen_regents.add(m.group(1))
                add(f"tauri.regents.{m.group(1)}", "nav", nav[: m.start()].count("\n") + 1)

    # 2. Tauri wallet tabs & rails (`windows/src/views/ShieldedWalletView.tsx`)
    wallet_path = root / "windows/src/views/ShieldedWalletView.tsx"
    if wallet_path.exists():
        wtxt = read_text(wallet_path)
        ln, tabs = extract_ts_union(wtxt, "SubTab")
        for t in tabs:
            add(f"tauri.wallet.{t}", "wallet", ln)
        ln_r, rails = extract_ts_const_values(wtxt, "RAIL_OPTIONS")
        for r in rails:
            add(f"tauri.rail.{r}", "wallet", ln_r)

    # 3. Command wheel (`windows/src/lib/commandWheel.ts`)
    wheel_path = root / "windows/src/lib/commandWheel.ts"
    if wheel_path.exists():
        wh = read_text(wheel_path)
        ln, sectors = extract_ts_union(wh, "CommandWheelSector")
        if not sectors:
            ln, sectors = extract_ts_union(wh, "CommandWheelSectorId")
        for s in sectors:
            add(f"wheel.{s}", "wheel", ln)

    # Match historical Mac page IDs to actual GPUI navigation and route aliases.
    # Retired window implementation details remain in the frozen seed only.
    desktop = root / "desktop/crates"
    state = desktop / "cloak-desktop/src/state.rs"
    chrome = desktop / "cloak-platform/src/chrome.rs"
    routes: dict[tuple[str, str], int] = {}

    def token(value: str) -> str:
        return re.sub(r"[^a-z0-9]+", "", value.replace("&", "and").lower())

    if state.exists():
        in_spheres = False
        for ln, line in enumerate(read_text(state).splitlines(), 1):
            if line.startswith(("pub enum CloakSphere {", "impl CloakSphere {")):
                in_spheres = True
            elif line.startswith("}"):
                in_spheres = False
            elif not in_spheres:
                continue
            elif m := re.fullmatch(r"    (\w+),", line):
                routes["sphere", token(m[1])] = ln
            elif m := re.match(r'\s*Self::\w+ => "([^"]+)",', line):
                routes.setdefault(("sphere", token(m[1])), ln)

    if chrome.exists():
        section = ""
        for ln, line in enumerate(read_text(chrome).splitlines(), 1):
            if m := re.match(r"\s*pub enum (\w+)SubRoute \{", line):
                section = "wallet" if m[1] == "PrivateFunds" else m[1].lower()
            elif line.strip() == "}":
                section = ""
            elif section and re.match(r'\s*\w+ => "', line):
                for name in re.findall(r'"([^"]+)"', line.split("//", 1)[0]):
                    routes[section, token(name)] = ln
            elif 'if slug == "pearl" => Ok(Self::Cloud' in line:
                routes["work", "pearl"] = ln

    seed = json.loads(read_text(SEED_PATH))
    for row in seed["rows"]:
        match = re.fullmatch(r"mac\.(\w+)\.(\w+)", row["id"])
        if match and (ln := routes.get((match[1], token(match[2])))):
            add(row["id"], "gpuiState" if match[1] == "sphere" else "gpuiChrome", ln)

    # 5. Rust actions and the AppleScript dictionary. Mapping an intent name
    # does not mean a native Shortcuts extension is installed.
    mac = desktop / "cloak-platform/src/macos.rs"
    if mac.exists():
        for ln, line in enumerate(read_text(mac).splitlines(), 1):
            if m := re.match(r'\s*"(\w+Intent)"\s*=>', line):
                add(f"mac.intent.{m[1]}", "gpuiMacos", ln)

    mac_sdef = root / "app/RegentsCloak.sdef"
    if mac_sdef.exists():
        sdef_txt = read_text(mac_sdef)
        tree = ET.fromstring(sdef_txt)
        for cmd in tree.findall(".//command"):
            cname = cmd.attrib.get("name", "")
            if cname:
                m = re.search(rf'name="{re.escape(cname)}"', sdef_txt)
                ln = sdef_txt[: m.start()].count("\n") + 1 if m else 1
                add(f"mac.script.{cname}", "macAutomation", ln)

    # 6. Tauri commands (`windows/src-tauri/src/lib.rs`)
    cmd_path = root / "windows/src-tauri/src/lib.rs"
    if cmd_path.exists():
        for cname, ln in extract_tauri_commands(read_text(cmd_path)):
            add(f"tauri.command.{cname}", "cmd", ln)

    # 7. FFI namespaces & candidate literals (`core/crates/cloak-ffi/src/dispatch.rs`)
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

    # 8. Capability manifest, MCP matrix, Contracts ABI
    cap_path = root / "reference/capability-manifest.v1.json"
    if cap_path.exists():
        cap_json = json.loads(read_text(cap_path))
        for c in cap_json.get("capabilities", []):
            cid = c.get("id")
            if cid:
                add(f"capability.{cid}", "manifest", 1, platform=c.get("platform", ""))
        for r in cap_json.get("routes", []):
            rid = r.get("id")
            if rid:
                add(f"route.{rid}", "manifest", 1, label=r.get("label", ""))

    mcp_path = root / "reference/mcp-authz-matrix.v1.json"
    if mcp_path.exists():
        mcp_json = json.loads(read_text(mcp_path))
        domains = mcp_json.get("domains", [])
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
        abi_syms = abi_json.get("abi", {}).get("entrypoints", [])
        if not abi_syms:
            abi_syms = abi_json.get("cAbiSymbols", abi_json.get("symbols", []))
        for sym in abi_syms:
            name = sym.get("name") if isinstance(sym, dict) else sym
            if name:
                add(f"abi.{name}", "abi", 1)

    # 9. Preserve docs rows from offline manifest or frozen seed
    offline_manifest = root / "docs/offline/manifest.json"
    if offline_manifest.exists():
        om = json.loads(read_text(offline_manifest))
        for p in om.get("pages", []):
            key = p.get("key")
            if key:
                add(f"docs.{key}", "docs", 1, path=p.get("path", ""))
    else:
        for r in seed.get("rows", []):
            if r["id"].startswith("docs."):
                rows.append(r)

    return rows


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
        notes = []
        if rid == "mac.wallet.aztec":
            notes.append(
                "Public preview at 0.11.4 f09384b4e (ShieldedWalletView.swift:94,204); shared GPUI port pending WP-2G."
            )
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
                "notes": notes,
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
    parser.add_argument("--check", action="store_true", help="Verify no duplicate IDs and all live items exist in parity-matrix.v1.json")
    parser.add_argument("--sync-matrix", action="store_true", help="Initialize/sync reference/gpui/parity-matrix.v1.json with unverified cells")
    parser.add_argument("--write-live", type=Path, help="Write recomputed live inventory JSON to path")
    args = parser.parse_args()

    seed = json.loads(read_text(SEED_PATH))
    live_rows = collect_live_rows(ROOT)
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
                errors.append(f"{len(missing_seed)} seed IDs missing from parity matrix (first 5: {missing_seed[:5]})")
            if missing_live:
                errors.append(f"{len(missing_live)} live checkout IDs missing from parity matrix (first 5: {missing_live[:5]})")
        print(
            f"INVENTORY_CHECK: head={head_sha[:9]} seed_ids={len(seed_ids)} live_ids={len(live_id_set)} "
            f"live_only={len(live_id_set - seed_ids)} seed_only={len(seed_ids - live_id_set)}"
        )
        if errors:
            for e in errors:
                print(f"ERROR: {e}", file=sys.stderr)
            return 1
        print("INVENTORY_OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
