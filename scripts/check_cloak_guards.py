#!/usr/bin/env python3
"""Deterministic static guardrails for regents-ai/cloak (stdlib only).

Runs in < 1 second with zero compiler locks. Supports full-tree checks and
optional diff-mode checks (`--base origin/main` or `--diff-file <path>`).

Checks enforced:
  1. Public Copy Jargon Linter:
     Bans internal "fail-closed" / "fail closed" / "fails closed" / "failed closed" /
     "failing closed" jargon across public docs, provider catalog, and user-facing
     Swift/TSX/GPUI (`desktop/`) copy (while explicitly allowing internal source
     comments `//`/`///`, tests, and `docs/internal/**`).
  2. Anti-LOC-Gaming Detector (diff mode):
     - Added production lines > 140 chars across `.rs`, `.swift`, `.ts`, `.tsx`
       (exempting comments, URLs, raw strings, Tailwind/SVG string-literal-only
       tags, and test/Dev files).
     - Swift added production lines: rejects >= 1 semicolon outside strings/comments
       and >= 3-variable tuple-packing assignments `(a, b, c) = (x, y, z)`.
     - Rust added production lines: rejects >= 2 `pub <field>:` declarations on one line.
     - TypeScript/TSX added production lines: rejects >= 2 semicolons outside
       strings/comments (exempting standard `for (...; ...; ...)` loop headers).
     - Test relocation guard: rejects removing `#[cfg(test)]` blocks from existing
       production `.rs` files without an `# APPROVED_TEST_MOVE:` trailer.
  3. Single-Source Metadata & Count Parity:
     - Verifies `CLAUDE.md` and `AGENTS.md` never hardcode a stale `MAX_PROD_LOC`
       ceiling (must match `scripts/check_budgets.py` or reference it dynamically).
     - Verifies `desktop/crates/`, `windows/src/`, and `app/Sources/` have zero
       hardcoded `NN TLA+` numeric strings (read from `reference/formal-catalog.json`).
     - Verifies `DoorRoute` (Rust <-> TypeScript) and `WalletKind` (Rust <-> Swift)
       enum parity when legacy shells are present.
  4. Static Security & UI Tripwires (GPUI Rust + Legacy):
     - Diff mode (GPUI Rust `desktop/crates/` + `core/crates/`):
       * Rejects newly added raw `cx.open_url(` outside confirmed dialog handlers /
         loopback / `mailto:` / OS system-settings links.
       * Rejects raw `reqwest::Client::new()` everywhere and raw
         `reqwest::Client::builder()` / `Client::builder()` outside sanctioned
         transport helpers (`cloak-core::integration_kit` and core transport layers).
       * Rejects newly added raw `Command::new("open"|"xdg-open")` / `webbrowser::open` /
         `open::that` with `http://`/`https://` URLs.
       * Rejects newly added bespoke local card/table/modal/pill/banner UI helpers
         under `desktop/crates/cloak-desktop/src/spheres/**` (use `cloak-ui-kit`).
       * Rejects newly added/modified `.swift` files under `desktop/` (and anywhere
         when `--no-swift` is enabled for the `0.12.0` GPUI Rust cross-platform track).
     - Diff mode (legacy Swift when present): newly added raw `NSWorkspace.shared.open(`
       with `http://`/`https://`, unchecked `UInt64(ceil(`/`UInt64(Double(`, `.glassEffect(`
       without `contrast-verified`, `allowDirectWithoutTor: !...tokenTor`, and raw
       `URLSessionConfiguration.ephemeral` in Private Funds / Work modules.
     - Full-tree ratchet: Rust `#!?[allow(` count in `desktop/crates/`, `core/crates/`,
       and `windows/src-tauri/src/` locked at or below verified baseline.
  5. Wave 3 & 0.12.0 GPUI God-File Guardrail:
     - Full-tree ceiling: monitors downward-only line ceilings on top `desktop/crates/`
       and legacy god files.
     - Diff mode: blocks large net growth (`> 80` net lines) in monitored god files
       (without `# APPROVED_GOD_FILE_GROWTH:`) and blocks creating new top-level
       monolithic source files (`> 800` lines).

Usage:
  python3 scripts/check_cloak_guards.py
  python3 scripts/check_cloak_guards.py --base origin/main
  python3 scripts/check_cloak_guards.py --diff-file /tmp/pr.diff --json
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from dataclasses import asdict, dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Downward-only Rust `#!?[allow(` baseline ratchets.
# Never increase; lower these counts as lint suppressions are refactored away.
MAX_RUST_ALLOW_DESKTOP = 5
MAX_RUST_ALLOW_CORE = 119
MAX_RUST_ALLOW_TAURI = 25

# Wave 3 & 0.12.0 GPUI God-File Guardrails (downward-only ceilings; leave modest
# wiring runway while blocking new monolithic dumps).
GOD_FILE_LINE_CEILINGS: dict[str, int] = {
    "desktop/crates/cloak-desktop-service/src/domains/workspace_agent.rs": 7_850,
    "desktop/crates/cloak-desktop/src/spheres/local/models_swarm.rs": 6_600,
    "desktop/crates/cloak-desktop-service/src/domains/wallet_review/custody_bridge.rs": 5_350,
    "desktop/crates/cloak-desktop/src/spheres/work/state.rs": 5_100,
    "desktop/crates/cloak-desktop/src/workspace.rs": 3_650,
    "core/crates/cloak-ffi/src/dispatch.rs": 3_950,
    "windows/src-tauri/src/lib.rs": 7_200,
    "app/Sources/RegentsCloak/LocalWork/LocalWorkWorkspaceView.swift": 2_350,
}
MAX_GOD_FILE_NET_DIFF_LINES = 80
MAX_NEW_TOP_LEVEL_FILE_LINES = 800
SPHERES_DIR_PREFIX = "desktop/crates/cloak-desktop/src/spheres/"
MAX_NEW_SPHERE_FILE_LINES = 800
SPHERE_GROWTH_GUARD_THRESHOLD_LINES = 1_200
APPROVED_GOD_FILE_GROWTH_MARKER = "# APPROVED_GOD_FILE_GROWTH:"
TOP_LEVEL_MONOLITH_DIRS: tuple[tuple[str, str], ...] = (
    ("desktop/crates/cloak-desktop/src/", ".rs"),
    ("desktop/crates/cloak-desktop/src/spheres/", ".rs"),
    ("desktop/crates/cloak-desktop-service/src/domains/", ".rs"),
    ("app/Sources/RegentsCloak/", ".swift"),
    ("core/crates/cloak-ffi/src/", ".rs"),
    ("windows/src-tauri/src/", ".rs"),
)

# Sanctioned Rust HTTP transport files permitted to call `reqwest::Client::builder()`.
# All `cloak-core` and `desktop` code MUST route through `cloak_core::integration_kit::IntegrationHttp`.
SANCTIONED_REQWEST_BUILDER_FILES: frozenset[str] = frozenset(
    {
        "core/crates/cloak-core/src/integration_kit.rs",
        "core/crates/cloak-agent-client/src/transport.rs",
        "core/crates/cloak-door/src/cover.rs",
        "core/crates/cloak-door/src/local_server.rs",
        "core/crates/cloak-door/src/openai_compat.rs",
        "core/crates/cloak-door/src/providers/boundless.rs",
        "core/crates/cloak-door/src/rewrite.rs",
        "core/crates/cloak-door/src/server.rs",
        "core/crates/cloak-model-share/src/fastfetch.rs",
        "core/crates/cloak-model-share/src/openface.rs",
    }
)

BANNED_PUBLIC_COPY_RE = re.compile(
    r"\bfail(?:s|ed|ing)?[- ]?closed\b",
    re.IGNORECASE,
)
PUBLIC_COPY_FIX_HINT = (
    "Replace internal jargon with concrete plain-English behavior "
    "(e.g., 'blocks requests before sending', 'stops instead of downgrading', "
    "'blocks on error', or 'automatic secret blocking')."
)

HARDCODED_TLA_RE = re.compile(r"\b\d+\s+TLA\+")
SWIFT_UNCHECKED_UINT64_RE = re.compile(r"\bUInt64\s*\(\s*(?:ceil|Double)\s*\(")
SWIFT_TOR_SUBSTITUTION_RE = re.compile(
    r"allowDirectWithoutTor\s*:\s*![A-Za-z0-9_.]*tokenTor\b"
)
SWIFT_EPHEMERAL_RE = re.compile(r"\bURLSessionConfiguration\.ephemeral\b")
NSWORKSPACE_OPEN_RE = re.compile(r"\bNSWorkspace\.shared\.open\s*\(")
GPUI_OPEN_URL_RE = re.compile(r"\bcx\.open_url\s*\(")
GPUI_OPEN_URL_SAFE_CONTEXT_RE = re.compile(
    r"open_external_url_confirm_dialog|render_external_browser_confirm_card|"
    r"open_dialog\s*\(|pending_external_url|DarkbloomConfirm::ExternalUrl|"
    r"pending_url|mailto:|x-apple\.systempreferences:|127\.0\.0\.1|localhost|"
    r"cloak-guard:\s*confirmed-external-open",
    re.IGNORECASE,
)
GPUI_OPEN_URL_ALLOWLIST_RE = re.compile(
    r"(?:shared_integration\.rs|spheres/settings\.rs|spheres/regents/shell\.rs|"
    r"spheres/regents/companion\.rs|spheres/private_funds/rail_panels\.rs|"
    r"spheres/work/darkbloom\.rs|spheres/work/visa\.rs|spheres/local/notebooks\.rs)$"
)
RAW_REQWEST_CLIENT_RE = re.compile(r"\b(?:reqwest::)?Client::new\s*\(\s*\)")
RAW_REQWEST_BUILDER_RE = re.compile(r"\b(?:reqwest::)?Client::builder\s*\(\s*\)")
SPHERE_BESPOKE_UI_HELPER_RE = re.compile(
    r"\bfn\s+(?:render_)?(?:"
    r"info_card|metric_card|section_card|status_card|card_shell|"
    r"modal_shell|confirm_modal|render_modal|render_table|table_row|"
    r"kv_field_row|field_row|copy_secret_btn|copy_button|status_pill|posture_banner"
    r")\s*(?:<[^>]*>)?\s*\("
)
RAW_BROWSER_SPAWN_RE = re.compile(
    r'(?:Command::new\s*\(\s*"(?:open|xdg-open|cmd)"\s*\)|webbrowser::open|open::that(?:_detached)?\s*\()'
)
HTTP_URL_RE = re.compile(r"https?://", re.IGNORECASE)
RUST_ALLOW_ATTR_RE = re.compile(r"#!?\[allow\(")
RUST_CFG_TEST_LINE_RE = re.compile(r"^\s*#\[\s*cfg\s*\(\s*test\s*\)\s*\]")
RUST_RAW_STRING_RE = re.compile(r'(?:^|[^A-Za-z0-9_])(?:b|c)?r#*"')
SWIFT_RAW_STRING_RE = re.compile(r'#+"""|#+"|"""')
MAX_ADDED_PROD_LINE_CHARS = 140
RUST_PUB_FIELD_RE = re.compile(
    r"\bpub(?:\s*\([^)]*\))?\s+"
    r"(?!(?:fn|const|static|type|struct|enum|trait|mod|use|impl|extern|unsafe|async|crate|super|self|in)\b)"
    r"[A-Za-z_][A-Za-z0-9_]*\s*:(?!:)"
)
_TS_HTML_ENTITY_RE = re.compile(r"&(?:#\d+|#x[0-9a-fA-F]+|[A-Za-z][A-Za-z0-9]+);")
_TS_FOR_START_RE = re.compile(r"\bfor\s*(?:await\s*)?\(")
_TS_INLINE_PAIR_TYPE_RE = re.compile(r"(?<=[:<,|&])\s*\{[^{};]+;[^{};]+\}")
_TS_TAILWIND_OR_SVG_ATTR_RE = re.compile(
    r"""\b(?:className|d|points)\s*=\s*(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"""
)
APPROVED_TEST_MOVE_MARKER = "# APPROVED_TEST_MOVE:"

PUBLIC_ROOT_DOCS = (
    "README.md",
    "CHANGELOG.md",
    "SECURITY.md",
    "INTEGRATIONS.md",
    "app/release-notes.md",
    "desktop/release-notes.md",
)

PRIVATE_FUNDS_OR_WORK_PATH_RE = re.compile(
    r"(?:Shielded|PrivateFunds|PrivateWallet|Zcash|Aztec|Railgun|Tacit|Starfish|"
    r"LocalWork|Taskmarket|Poidh|Yukon|Arkhai|Darkbloom|Malibu|Pearl|Antseed|"
    r"Bio|IMD|Zama|Seal)",
    re.IGNORECASE,
)
COMPOSER_OR_TOOLBAR_PATH_RE = re.compile(
    r"(?:Composer|Toolbar|Chat|Bar|Button)",
    re.IGNORECASE,
)
EXTERNAL_BROWSER_ALLOWLIST_RE = re.compile(
    r"(?:ExternalBrowserConfirmSheet|ExternalBrowserSheet|AppDelegate\.swift|FormPrimitives\.swift)"
)

_SWIFT_DECL_TOKEN_RE = re.compile(
    r"(?:@(?:State|Binding|ObservedObject|StateObject|Environment|Published)\b"
    r"|(?:^|[\s;{])(?:(?:public|private|fileprivate|internal|static|final|override|mutating|nonmutating)\s+)*"
    r"(?:let|var|func|struct|enum|class)\b)"
)
_SWIFT_CONTROL_BINDING_RE = re.compile(r"^\s*(?:if|guard|while|else\s+if)\s+")
_HUNK_HEADER_RE = re.compile(r"^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@")
_WHITESPACE_RE = re.compile(r"\s+")


@dataclass(frozen=True)
class GuardViolation:
    check: str
    severity: str
    file: str
    line: int
    issue: str
    fix: str

    def to_watchdog_finding(self) -> dict[str, str]:
        category_map = {
            "public-copy": "Public Copy Hygiene",
            "loc-gaming": "LOC Hygiene",
            "metadata-parity": "Metadata Parity",
            "security-tripwire": "Security & UI Tripwire",
            "rust-allow-ratchet": "Rust Lint Ratchet",
            "god-file-guard": "God-File Guardrail",
            "no-swift": "0.12.0 GPUI No-Swift Policy",
        }
        return {
            "severity": self.severity,
            "category": category_map.get(self.check, self.check),
            "file": self.file,
            "line": str(self.line) if self.line > 0 else "-",
            "issue": self.issue,
            "fix": self.fix,
        }


# ---------------------------------------------------------------------------
# Lightweight language lexers (stdlib only, zero external dependencies)
# ---------------------------------------------------------------------------


def extract_swift_string_literals(text: str) -> list[tuple[int, str]]:
    """Return `(line_no, literal_text)` for Swift string literals, skipping comments."""
    out: list[tuple[int, str]] = []
    n = len(text)
    i = 0
    line = 1

    while i < n:
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue

        # Line comment // ...
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            nl = text.find("\n", i + 2)
            if nl == -1:
                break
            line += 1
            i = nl + 1
            continue

        # Nested block comment /* ... */
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth > 0:
                if text[j] == "\n":
                    line += 1
                    j += 1
                elif text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                    depth += 1
                    j += 2
                elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            i = j
            continue

        # Extended delimiter string: #"..."#, #"""..."""#
        hashes = 0
        j = i
        if ch == "#":
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j >= n or text[j] != '"':
                i += 1
                continue
        elif ch != '"':
            i += 1
            continue

        # Starting a string literal at `j` (`text[j] == '"'`)
        start_line = line
        is_multiline = text[j : j + 3] == '"""'
        j += 3 if is_multiline else 1
        buf: list[str] = []
        close_delim = ('"""' if is_multiline else '"') + ("#" * hashes)
        esc_prefix = "\\" + ("#" * hashes)

        while j < n:
            if text.startswith(close_delim, j):
                j += len(close_delim)
                break
            if text.startswith(esc_prefix + "(", j):
                # Flush current static chunk, then recursively scan balanced interpolation `(...)`
                if buf:
                    out.append((start_line, "".join(buf)))
                    buf = []
                interp_start = j + len(esc_prefix) + 1
                depth = 1
                k = interp_start
                interp_line = line
                while k < n and depth > 0:
                    c = text[k]
                    if c == "\n":
                        interp_line += 1
                        k += 1
                    elif c == '"':
                        # Skip nested simple string inside interpolation while letting recursive call parse it
                        k += 1
                        while k < n and text[k] != '"':
                            if text[k] == "\\":
                                k += 2
                                continue
                            if text[k] == "\n":
                                interp_line += 1
                            k += 1
                        if k < n:
                            k += 1
                    elif c == "(":
                        depth += 1
                        k += 1
                    elif c == ")":
                        depth -= 1
                        if depth == 0:
                            break
                        k += 1
                    else:
                        k += 1
                sub_text = text[interp_start:k]
                for sub_ln, sub_val in extract_swift_string_literals(sub_text):
                    out.append((line + sub_ln - 1, sub_val))
                line = interp_line
                j = k + 1 if k < n else n
                start_line = line
                continue
            if text.startswith(esc_prefix, j) and j + len(esc_prefix) < n:
                nxt = text[j + len(esc_prefix)]
                if nxt == "\n":
                    line += 1
                buf.append(nxt)
                j += len(esc_prefix) + 1
                continue
            if text[j] == "\n":
                line += 1
            buf.append(text[j])
            j += 1

        if buf:
            out.append((start_line, "".join(buf)))
        i = j

    return out


def strip_swift_strings_and_comments_single_line(line: str) -> str:
    """Strip string literals and comments from a single Swift line for LOC-gaming analysis."""
    out: list[str] = []
    n = len(line)
    i = 0
    while i < n:
        ch = line[i]
        if ch == "/" and i + 1 < n and line[i + 1] == "/":
            break
        if ch == "/" and i + 1 < n and line[i + 1] == "*":
            end = line.find("*/", i + 2)
            if end == -1:
                break
            out.append(" ")
            i = end + 2
            continue
        hashes = 0
        j = i
        if ch == "#":
            while j < n and line[j] == "#":
                hashes += 1
                j += 1
            if j >= n or line[j] != '"':
                out.append(ch)
                i += 1
                continue
        elif ch != '"':
            out.append(ch)
            i += 1
            continue
        # Skip string literal on this line
        close_delim = '"' + ("#" * hashes)
        esc_prefix = "\\" + ("#" * hashes)
        j += 1
        while j < n:
            if line.startswith(esc_prefix, j):
                j += len(esc_prefix) + 1
                continue
            if line.startswith(close_delim, j):
                j += len(close_delim)
                break
            j += 1
        out.append('""')
        i = j
    return "".join(out)


def _skip_ts_comment(text: str, i: int, line: int) -> tuple[int, int, bool]:
    n = len(text)
    if text[i] == "/" and i + 1 < n and text[i + 1] == "/":
        nl = text.find("\n", i + 2)
        return (n, line, True) if nl == -1 else (nl + 1, line + 1, True)
    if text[i] == "/" and i + 1 < n and text[i + 1] == "*":
        end = text.find("*/", i + 2)
        if end == -1:
            return n, line + text.count("\n", i + 2), True
        return end + 2, line + text.count("\n", i + 2, end + 2), True
    return i, line, False


_JSX_PRECEDING_KEYWORDS = frozenset(
    {"return", "yield", "await", "case", "throw", "default", "else", "do", "in", "of", "new"}
)


def _is_jsx_open_at(text: str, pos: int, end: int) -> bool:
    """Return True if `<` at `pos` begins a JSX opening tag or fragment `<>`."""
    nxt = text[pos + 1] if pos + 1 < end else ""
    if not (nxt == ">" or nxt.isalpha() or nxt == "_"):
        return False
    # Directly adjacent identifier char (`Array<T>`, `useHudPrompt<P, D>`) is TS generics, not JSX.
    if pos > 0 and (text[pos - 1].isalnum() or text[pos - 1] in "_$)]"):
        return False
    k = pos - 1
    while k >= 0 and text[k] in " \t\r\n":
        k -= 1
    if k < 0:
        return True
    prev = text[k]
    if not (prev.isalnum() or prev in "_$)]"):
        return True
    # Allow JS keywords separated by whitespace (`return <p>`, `case <Foo>`, etc.)
    if prev.isalnum() or prev in "_$":
        word_end = k + 1
        while k >= 0 and (text[k].isalnum() or text[k] in "_$"):
            k -= 1
        word = text[k + 1 : word_end]
        return word in _JSX_PRECEDING_KEYWORDS
    return False


def extract_ts_user_strings(text: str, *, is_tsx: bool) -> list[tuple[int, str]]:
    """Extract string literals, template text, and (for `.tsx`) JSX text nodes.

    Skips `//`, `/* ... */`, and `/** ... */` comments as well as TS identifiers.
    """
    out: list[tuple[int, str]] = []
    n = len(text)

    def scan_code(start: int, end: int, line: int, stop_at_brace: bool = False) -> tuple[int, int]:
        i = start
        brace_depth = 0
        while i < end:
            ni, line, skipped = _skip_ts_comment(text, i, line)
            if skipped:
                i = ni
                continue
            ch = text[i]
            if ch == "\n":
                line += 1
                i += 1
                continue
            if stop_at_brace:
                if ch == "{":
                    brace_depth += 1
                    i += 1
                    continue
                if ch == "}":
                    if brace_depth == 0:
                        return i, line
                    brace_depth -= 1
                    i += 1
                    continue

            # Regex literal `/.../flags` (distinguished from division by preceding token)
            if ch == "/" and i + 1 < end and text[i + 1] not in ("/", "*"):
                prev = ""
                k = i - 1
                while k >= 0 and text[k] in " \t\r\n":
                    k -= 1
                if k >= 0:
                    prev = text[k]
                is_regex_start = k < 0 or (
                    not (prev.isalnum() or prev in "_$)]")
                )
                if not is_regex_start and (prev.isalnum() or prev in "_$"):
                    word_end = k + 1
                    while k >= 0 and (text[k].isalnum() or text[k] in "_$"):
                        k -= 1
                    is_regex_start = text[k + 1 : word_end] in _JSX_PRECEDING_KEYWORDS
                if is_regex_start:
                    j = i + 1
                    in_class = False
                    while j < end and text[j] != "\n":
                        rc = text[j]
                        if rc == "\\" and j + 1 < end:
                            j += 2
                            continue
                        if rc == "[":
                            in_class = True
                        elif rc == "]":
                            in_class = False
                        elif rc == "/" and not in_class:
                            j += 1
                            while j < end and text[j].isalpha():
                                j += 1
                            break
                        j += 1
                    i = j
                    continue

            # Single or double quoted string
            if ch in ('"', "'"):
                quote = ch
                s_line = line
                j = i + 1
                buf: list[str] = []
                while j < end:
                    c = text[j]
                    if c == "\\" and j + 1 < end:
                        nxt = text[j + 1]
                        if nxt == "\n":
                            line += 1
                        buf.append(nxt)
                        j += 2
                        continue
                    if c == "\n":
                        line += 1
                    if c == quote:
                        j += 1
                        break
                    buf.append(c)
                    j += 1
                out.append((s_line, "".join(buf)))
                i = j
                continue

            # Template literal `...${...}...`
            if ch == "`":
                s_line = line
                j = i + 1
                buf = []
                while j < end:
                    c = text[j]
                    if c == "\\" and j + 1 < end:
                        nxt = text[j + 1]
                        if nxt == "\n":
                            line += 1
                        buf.append(nxt)
                        j += 2
                        continue
                    if c == "$" and j + 1 < end and text[j + 1] == "{":
                        if buf:
                            out.append((s_line, "".join(buf)))
                            buf = []
                        j, line = scan_code(j + 2, end, line, stop_at_brace=True)
                        if j < end and text[j] == "}":
                            j += 1
                        s_line = line
                        continue
                    if c == "\n":
                        line += 1
                    if c == "`":
                        j += 1
                        break
                    buf.append(c)
                    j += 1
                if buf:
                    out.append((s_line, "".join(buf)))
                i = j
                continue

            # JSX element detection in `.tsx`
            if is_tsx and ch == "<" and _is_jsx_open_at(text, i, end):
                i, line = scan_jsx_element(i, end, line)
                continue

            i += 1
        return i, line

    def scan_jsx_element(start: int, end: int, line: int) -> tuple[int, int]:
        """Scan `<Tag ...>children</Tag>` or `<Tag ... />` or `<>...</>`."""
        i = start + 1
        # Fragment `<>`
        if i < end and text[i] == ">":
            i += 1
            return scan_jsx_children(i, end, line)

        # Consume tag name (`div`, `Foo.Bar`, `svg:path`)
        while i < end and (text[i].isalnum() or text[i] in "_$.:-"):
            i += 1

        # Scan attributes until `>` or `/>`
        self_closing = False
        while i < end:
            ni, line, skipped = _skip_ts_comment(text, i, line)
            if skipped:
                i = ni
                continue
            c = text[i]
            if c == "\n":
                line += 1
                i += 1
                continue
            if c in ('"', "'"):
                quote = c
                s_line = line
                j = i + 1
                buf: list[str] = []
                while j < end and text[j] != quote:
                    if text[j] == "\\" and j + 1 < end:
                        buf.append(text[j + 1])
                        j += 2
                        continue
                    if text[j] == "\n":
                        line += 1
                    buf.append(text[j])
                    j += 1
                out.append((s_line, "".join(buf)))
                i = j + 1 if j < end else end
                continue
            if c == "{":
                i, line = scan_code(i + 1, end, line, stop_at_brace=True)
                if i < end and text[i] == "}":
                    i += 1
                continue
            if c == "/" and i + 1 < end and text[i + 1] == ">":
                self_closing = True
                i += 2
                break
            if c == ">":
                i += 1
                break
            i += 1

        if self_closing:
            return i, line
        return scan_jsx_children(i, end, line)

    def scan_jsx_children(start: int, end: int, line: int) -> tuple[int, int]:
        i = start
        text_line = line
        buf: list[str] = []

        def flush_buf() -> None:
            nonlocal buf
            if buf:
                chunk = "".join(buf)
                if chunk.strip():
                    out.append((text_line, chunk))
                buf = []

        while i < end:
            c = text[i]
            if c == "{":
                flush_buf()
                i, line = scan_code(i + 1, end, line, stop_at_brace=True)
                if i < end and text[i] == "}":
                    i += 1
                text_line = line
                continue
            if c == "<":
                flush_buf()
                if i + 1 < end and text[i + 1] == "/":
                    # Closing tag `</Tag>` or `</>`
                    gt = text.find(">", i + 2, end)
                    if gt == -1:
                        return end, line + text.count("\n", i, end)
                    line += text.count("\n", i, gt + 1)
                    return gt + 1, line
                # Nested JSX element
                nxt = text[i + 1] if i + 1 < end else ""
                if nxt == ">" or nxt.isalpha() or nxt == "_":
                    i, line = scan_jsx_element(i, end, line)
                    text_line = line
                    continue
                buf.append(c)
                i += 1
                continue
            if not buf and c not in " \t\r\n":
                text_line = line
            if c == "\n":
                line += 1
            buf.append(c)
            i += 1

        flush_buf()
        return i, line

    scan_code(0, n, 1)
    return out


def _skip_rust_char_literal(text: str, i: int) -> int:
    """If `text[i:]` begins a valid Rust char/byte-char literal, return its end index; else -1."""
    n = len(text)
    ch = text[i]
    is_byte = False
    if ch == "'":
        start = i + 1
    elif ch == "b" and i + 1 < n and text[i + 1] == "'" and (
        i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
    ):
        is_byte = True
        start = i + 2
    else:
        return -1
    if start >= n:
        return -1
    c = text[start]
    if c == "\\":
        if start + 1 >= n:
            return -1
        esc = text[start + 1]
        if esc in ("n", "r", "t", "\\", "0", "'", '"'):
            return start + 3 if start + 2 < n and text[start + 2] == "'" else -1
        if esc == "x" and start + 4 < n:
            hx = text[start + 2 : start + 4]
            if all(h in "0123456789abcdefABCDEF" for h in hx) and text[start + 4] == "'":
                return start + 5
            return -1
        if not is_byte and esc == "u" and start + 2 < n and text[start + 2] == "{":
            j = start + 3
            digits = 0
            while j < n and (text[j] in "0123456789abcdefABCDEF" or text[j] == "_"):
                if text[j] != "_":
                    digits += 1
                j += 1
            if 1 <= digits <= 6 and j + 1 < n and text[j] == "}" and text[j + 1] == "'":
                return j + 2
        return -1
    if c not in ("'", "\n") and start + 1 < n and text[start + 1] == "'":
        return start + 2
    return -1


def _skip_rust_non_code(text: str, i: int, line: int) -> tuple[int, int, bool]:
    """Skip Rust comments, strings, raw strings, and char literals."""
    n = len(text)
    ch = text[i]
    if ch == "/" and i + 1 < n and text[i + 1] == "/":
        nl = text.find("\n", i + 2)
        return (n, line, True) if nl == -1 else (nl + 1, line + 1, True)
    if ch == "/" and i + 1 < n and text[i + 1] == "*":
        depth = 1
        j = i + 2
        while j < n and depth > 0:
            if text[j] == "\n":
                line += 1
                j += 1
            elif text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                depth += 1
                j += 2
            elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                depth -= 1
                j += 2
            else:
                j += 1
        return j, line, True

    raw_start = -1
    if ch == "r":
        raw_start = i + 1
    elif ch in ("b", "c") and i + 1 < n and text[i + 1] == "r":
        raw_start = i + 2
    if raw_start != -1 and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
        hashes = 0
        j = raw_start
        while j < n and text[j] == "#":
            hashes += 1
            j += 1
        if j < n and text[j] == '"':
            j += 1
            closing = '"' + ("#" * hashes)
            end = text.find(closing, j)
            if end == -1:
                return n, line + text.count("\n", j), True
            end_pos = end + len(closing)
            return end_pos, line + text.count("\n", j, end_pos), True

    str_start = -1
    if ch == '"':
        str_start = i + 1
    elif ch in ("b", "c") and i + 1 < n and text[i + 1] == '"' and (
        i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
    ):
        str_start = i + 2
    if str_start != -1:
        j = str_start
        while j < n:
            c = text[j]
            if c == "\\":
                if j + 1 < n and text[j + 1] == "\n":
                    line += 1
                j += 2
                continue
            if c == "\n":
                line += 1
            if c == '"':
                return j + 1, line, True
            j += 1
        return n, line, True

    char_end = _skip_rust_char_literal(text, i)
    if char_end != -1:
        return char_end, line, True

    return i, line, False


def _read_rust_bracket(text: str, i: int, line: int) -> tuple[str, int, int]:
    n = len(text)
    depth = 1
    j = i + 1
    start = j
    while j < n and depth > 0:
        nj, line, skipped = _skip_rust_non_code(text, j, line)
        if skipped:
            j = nj
            continue
        c = text[j]
        if c == "\n":
            line += 1
        elif c == "[":
            depth += 1
        elif c == "]":
            depth -= 1
            if depth == 0:
                return text[start:j], j + 1, line
        j += 1
    return text[start:n], n, line


def rust_cfg_test_line_numbers(text: str) -> set[int]:
    """Return 1-based line numbers belonging to `#[cfg(test)]` items in Rust source."""
    if "cfg" not in text or "test" not in text:
        return set()
    n = len(text)
    i = 0
    line = 1
    test_lines: set[int] = set()
    while i < n:
        ni, line, skipped = _skip_rust_non_code(text, i, line)
        if skipped:
            i = ni
            continue
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue
        if ch == "#" and i + 1 < n and text[i + 1] == "[":
            attr_start_line = line
            inner, after_attr, line = _read_rust_bracket(text, i + 1, line)
            if _WHITESPACE_RE.sub("", inner) == "cfg(test)":
                j = after_attr
                brace_depth = 0
                saw_brace = False
                end_line = line
                while j < n:
                    nj, line, sk = _skip_rust_non_code(text, j, line)
                    if sk:
                        j = nj
                        continue
                    c = text[j]
                    if c == "\n":
                        line += 1
                        j += 1
                        continue
                    if brace_depth == 0 and c == "#" and j + 1 < n and text[j + 1] == "[":
                        _, j, line = _read_rust_bracket(text, j + 1, line)
                        end_line = line
                        continue
                    if c == "{":
                        brace_depth += 1
                        saw_brace = True
                        j += 1
                        continue
                    if c == "}":
                        if brace_depth > 0:
                            brace_depth -= 1
                            j += 1
                            if saw_brace and brace_depth == 0:
                                end_line = line
                                break
                        else:
                            end_line = line
                            break
                        continue
                    if c == ";" and brace_depth == 0 and not saw_brace:
                        end_line = line
                        j += 1
                        break
                    j += 1
                else:
                    end_line = line
                test_lines.update(range(attr_start_line, end_line + 1))
                i = j
                continue
            i = after_attr
            continue
        i += 1
    return test_lines


def strip_rust_non_code(text: str) -> str:
    out: list[str] = []
    i = 0
    n = len(text)
    line = 1
    while i < n:
        ni, line, skipped = _skip_rust_non_code(text, i, line)
        if skipped:
            out.append("\n" * text[i:ni].count("\n"))
            i = ni
            continue
        out.append(text[i])
        if text[i] == "\n":
            line += 1
        i += 1
    return "".join(out)


def extract_rust_string_literals(text: str) -> list[tuple[int, str]]:
    """Return `(line_no, literal_text)` for non-test Rust string literals, skipping comments."""
    out: list[tuple[int, str]] = []
    test_lines = rust_cfg_test_line_numbers(text)
    n = len(text)
    i = 0
    line = 1

    while i < n:
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue
        # Line comment // ...
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            nl = text.find("\n", i + 2)
            if nl == -1:
                break
            line += 1
            i = nl + 1
            continue
        # Nested block comment /* ... */
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth > 0:
                if text[j] == "\n":
                    line += 1
                    j += 1
                elif text[j] == "/" and j + 1 < n and text[j + 1] == "*":
                    depth += 1
                    j += 2
                elif text[j] == "*" and j + 1 < n and text[j + 1] == "/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            i = j
            continue
        # Character / byte-character literal: 'a', '"', '\'', '\"', '\x7f', '\u{1F600}', b'"'
        # Preserves Rust lifetimes ('a, 'static) and rejects runaway escape scans.
        char_end = _skip_rust_char_literal(text, i)
        if char_end != -1:
            i = char_end
            continue
        # Raw string r"...", r#"..."#, br#"..."#, cr#"..."#
        raw_start = -1
        if ch == "r":
            raw_start = i + 1
        elif ch in ("b", "c") and i + 1 < n and text[i + 1] == "r":
            raw_start = i + 2
        if raw_start != -1 and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            hashes = 0
            j = raw_start
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                start_line = line
                j += 1
                closing = '"' + ("#" * hashes)
                end = text.find(closing, j)
                if end == -1:
                    val = text[j:]
                    line += val.count("\n")
                    if start_line not in test_lines:
                        out.append((start_line, val))
                    break
                val = text[j:end]
                line += val.count("\n")
                if start_line not in test_lines:
                    out.append((start_line, val))
                i = end + len(closing)
                continue
        # Regular / byte / c string "...", b"...", c"..."
        str_start = -1
        if ch == '"':
            str_start = i + 1
        elif ch in ("b", "c") and i + 1 < n and text[i + 1] == '"' and (
            i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
        ):
            str_start = i + 2
        if str_start != -1:
            start_line = line
            j = str_start
            buf: list[str] = []
            while j < n:
                c = text[j]
                if c == "\\" and j + 1 < n:
                    nxt = text[j + 1]
                    if nxt == "\n":
                        line += 1
                    buf.append(nxt)
                    j += 2
                    continue
                if c == "\n":
                    line += 1
                if c == '"':
                    j += 1
                    break
                buf.append(c)
                j += 1
            if start_line not in test_lines:
                out.append((start_line, "".join(buf)))
            i = j
            continue
        i += 1

    return out


# ---------------------------------------------------------------------------
# Repository file discovery
# ---------------------------------------------------------------------------


def list_repo_files(root: Path = ROOT) -> list[str]:
    if (root / ".git").exists():
        out = subprocess.check_output(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            cwd=root,
        )
        return sorted(p.decode("utf-8", errors="replace") for p in out.split(b"\0") if p)
    return sorted(
        str(p.relative_to(root)).replace("\\", "/")
        for p in root.rglob("*")
        if p.is_file() and ".git" not in p.parts
    )


# ---------------------------------------------------------------------------
# Check 1: Public Copy Jargon Linter
# ---------------------------------------------------------------------------


def is_public_doc_path(rel: str) -> bool:
    if rel in PUBLIC_ROOT_DOCS:
        return True
    if rel.startswith("docs/") and rel.endswith(".md") and not rel.startswith("docs/internal/"):
        return True
    return False


def _scan_json_strings(obj: object, path_prefix: str = "$") -> list[tuple[str, str]]:
    found: list[tuple[str, str]] = []
    if isinstance(obj, str):
        found.append((path_prefix, obj))
    elif isinstance(obj, list):
        for idx, item in enumerate(obj):
            found.extend(_scan_json_strings(item, f"{path_prefix}[{idx}]"))
    elif isinstance(obj, dict):
        for k, v in obj.items():
            found.extend(_scan_json_strings(v, f"{path_prefix}.{k}"))
    return found


def check_public_copy(root: Path = ROOT, files: list[str] | None = None) -> list[GuardViolation]:
    violations: list[GuardViolation] = []
    repo_files = files if files is not None else list_repo_files(root)

    for rel in repo_files:
        full = root / rel
        if not full.is_file():
            continue

        if is_public_doc_path(rel):
            text = full.read_text(encoding="utf-8", errors="replace")
            for idx, line in enumerate(text.splitlines(), 1):
                match = BANNED_PUBLIC_COPY_RE.search(line)
                if match:
                    violations.append(
                        GuardViolation(
                            check="public-copy",
                            severity="P1",
                            file=rel,
                            line=idx,
                            issue=f"Banned public-facing jargon {match.group(0)!r} in public doc.",
                            fix=PUBLIC_COPY_FIX_HINT,
                        )
                    )
        elif rel == "reference/provider-catalog.v1.json":
            raw = full.read_text(encoding="utf-8", errors="replace")
            try:
                parsed = json.loads(raw)
            except json.JSONDecodeError:
                continue
            for jpath, val in _scan_json_strings(parsed):
                match = BANNED_PUBLIC_COPY_RE.search(val)
                if match:
                    violations.append(
                        GuardViolation(
                            check="public-copy",
                            severity="P1",
                            file=rel,
                            line=1,
                            issue=f"Banned public-facing jargon {match.group(0)!r} in catalog field {jpath}.",
                            fix=PUBLIC_COPY_FIX_HINT,
                        )
                    )
        elif (
            rel.startswith(("app/Sources/RegentsCloak/", "app/Sources/CloakChat/", "app/Sources/CloakDoor/"))
            and rel.endswith(".swift")
        ):
            text = full.read_text(encoding="utf-8", errors="replace")
            if not BANNED_PUBLIC_COPY_RE.search(text):
                continue
            for line_no, literal in extract_swift_string_literals(text):
                match = BANNED_PUBLIC_COPY_RE.search(literal)
                if match:
                    violations.append(
                        GuardViolation(
                            check="public-copy",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Banned public-facing jargon {match.group(0)!r} in Swift string literal.",
                            fix=PUBLIC_COPY_FIX_HINT,
                        )
                    )
        elif (
            rel.startswith(("desktop/", "desktop-gpui/"))
            and rel.endswith(".rs")
            and not _is_rust_test_file(rel)
        ):
            text = full.read_text(encoding="utf-8", errors="replace")
            if not BANNED_PUBLIC_COPY_RE.search(text):
                continue
            for line_no, literal in extract_rust_string_literals(text):
                match = BANNED_PUBLIC_COPY_RE.search(literal)
                if match:
                    violations.append(
                        GuardViolation(
                            check="public-copy",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Banned public-facing jargon {match.group(0)!r} in Desktop GPUI string literal.",
                            fix=PUBLIC_COPY_FIX_HINT,
                        )
                    )
        elif (
            rel.startswith(("windows/src/", "desktop/", "desktop-gpui/"))
            and rel.endswith((".ts", ".tsx"))
            and not _is_ts_test_or_dev_file(rel)
        ):
            text = full.read_text(encoding="utf-8", errors="replace")
            if not BANNED_PUBLIC_COPY_RE.search(text):
                continue
            for line_no, chunk in extract_ts_user_strings(text, is_tsx=rel.endswith(".tsx")):
                match = BANNED_PUBLIC_COPY_RE.search(chunk)
                if match:
                    violations.append(
                        GuardViolation(
                            check="public-copy",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Banned public-facing jargon {match.group(0)!r} in UI copy/string literal.",
                            fix=PUBLIC_COPY_FIX_HINT,
                        )
                    )

    return violations


# ---------------------------------------------------------------------------
# Check 3: Single-Source Metadata & Count Parity
# ---------------------------------------------------------------------------


_DOC_LOC_CEILING_PATTERNS = (
    re.compile(
        r"(?:<=|≤|ceiling|budget|limit|cap)[^\n]{0,36}\b(\d{2,3},\d{3}|\d{5,6})\b[^\n]{0,24}\bLOC\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(\d{2,3},\d{3}|\d{5,6})\b\s*(?:prod(?:uction)?\s+)?LOC\b",
        re.IGNORECASE,
    ),
)


def parse_max_prod_loc(root: Path = ROOT) -> int | None:
    budgets = root / "scripts/check_budgets.py"
    if not budgets.is_file():
        return None
    m = re.search(r"^MAX_PROD_LOC\s*=\s*([0-9_]+)\s*$", budgets.read_text("utf-8"), re.MULTILINE)
    return int(m.group(1).replace("_", "")) if m else None


def check_metadata_parity(root: Path = ROOT, files: list[str] | None = None) -> list[GuardViolation]:
    violations: list[GuardViolation] = []
    repo_files = files if files is not None else list_repo_files(root)

    # 3a. CLAUDE.md and AGENTS.md never hardcode a stale MAX_PROD_LOC ceiling
    max_prod_loc = parse_max_prod_loc(root)
    if max_prod_loc is not None:
        for rel in ("CLAUDE.md", "AGENTS.md"):
            path = root / rel
            if not path.is_file():
                continue
            for idx, line in enumerate(path.read_text("utf-8", errors="replace").splitlines(), 1):
                seen_nums: set[int] = set()
                for pat in _DOC_LOC_CEILING_PATTERNS:
                    for m in pat.finditer(line):
                        val = int(m.group(1).replace(",", ""))
                        if val in seen_nums:
                            continue
                        seen_nums.add(val)
                        if val != max_prod_loc:
                            violations.append(
                                GuardViolation(
                                    check="metadata-parity",
                                    severity="P1",
                                    file=rel,
                                    line=idx,
                                    issue=(
                                        f"Stale hardcoded prod LOC ceiling {val:,} in {rel} "
                                        f"(scripts/check_budgets.py MAX_PROD_LOC is {max_prod_loc:,})."
                                    ),
                                    fix=(
                                        "Reference `scripts/check_budgets.py` dynamically instead of "
                                        "duplicating the numeric MAX_PROD_LOC ceiling in docs."
                                    ),
                                )
                            )

    # 3b. Zero hardcoded `NN TLA+` numeric strings in desktop/crates/, windows/src/, and app/Sources/
    for rel in repo_files:
        full = root / rel
        if not full.is_file():
            continue
        if (
            rel.startswith(("desktop/crates/", "desktop-gpui/"))
            and rel.endswith(".rs")
            and not _is_rust_test_file(rel)
        ):
            text = full.read_text("utf-8", errors="replace")
            if not HARDCODED_TLA_RE.search(text):
                continue
            cfg_test_lines = rust_cfg_test_line_numbers(text)
            for line_no, literal in extract_rust_string_literals(text):
                if line_no in cfg_test_lines:
                    continue
                m = HARDCODED_TLA_RE.search(literal)
                if m:
                    violations.append(
                        GuardViolation(
                            check="metadata-parity",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Hardcoded formal model count {m.group(0)!r} in Desktop GPUI Rust string.",
                            fix="Read counts dynamically from `FormalVerificationCatalog` (`cat.tla_model_count`).",
                        )
                    )
        elif rel.startswith("app/Sources/") and rel.endswith(".swift"):
            text = full.read_text("utf-8", errors="replace")
            if not HARDCODED_TLA_RE.search(text):
                continue
            for line_no, literal in extract_swift_string_literals(text):
                m = HARDCODED_TLA_RE.search(literal)
                if m:
                    violations.append(
                        GuardViolation(
                            check="metadata-parity",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Hardcoded formal model count {m.group(0)!r} in Swift UI/source string.",
                            fix="Read counts dynamically from `FormalVerificationCatalog` (`reference/formal-catalog.json`).",
                        )
                    )
        elif rel.startswith("windows/src/") and rel.endswith((".ts", ".tsx")):
            text = full.read_text("utf-8", errors="replace")
            if not HARDCODED_TLA_RE.search(text):
                continue
            for line_no, chunk in extract_ts_user_strings(text, is_tsx=rel.endswith(".tsx")):
                m = HARDCODED_TLA_RE.search(chunk)
                if m:
                    violations.append(
                        GuardViolation(
                            check="metadata-parity",
                            severity="P1",
                            file=rel,
                            line=line_no,
                            issue=f"Hardcoded formal model count {m.group(0)!r} in Windows/Linux UI string.",
                            fix="Read counts dynamically from `reference/formal-catalog.json` (`formatFormalCatalogHeadline`).",
                        )
                    )

    # 3c. DoorRoute parity (Rust cloak-core <-> TypeScript windows/src/types/cloak.ts)
    sec_profile_rs = root / "core/crates/cloak-core/src/security_profile.rs"
    cloak_ts = root / "windows/src/types/cloak.ts"
    if sec_profile_rs.is_file() and cloak_ts.is_file():
        rs_text = sec_profile_rs.read_text("utf-8", errors="replace")
        ts_text = cloak_ts.read_text("utf-8", errors="replace")
        meta_block = re.search(r"const fn meta\(self\)\s*->\s*RouteMeta\s*\{(.*?)\n    \}", rs_text, re.DOTALL)
        ts_block = re.search(r"export type DoorRoute\s*=\s*(.*?);", ts_text, re.DOTALL)
        if meta_block and ts_block:
            rust_slugs = set(re.findall(r'Self::[A-Za-z0-9_]+\s*=>\s*\(\s*"([a-z0-9_]+)"', meta_block.group(1)))
            ts_slugs = set(re.findall(r'"([a-z0-9_]+)"', ts_block.group(1)))
            if rust_slugs and ts_slugs and rust_slugs != ts_slugs:
                only_rs = sorted(rust_slugs - ts_slugs)
                only_ts = sorted(ts_slugs - rust_slugs)
                violations.append(
                    GuardViolation(
                        check="metadata-parity",
                        severity="P1",
                        file="windows/src/types/cloak.ts",
                        line=1,
                        issue=f"DoorRoute enum mismatch between Rust and TypeScript (rust-only={only_rs}, ts-only={only_ts}).",
                        fix="Keep `windows/src/types/cloak.ts` `DoorRoute` union in exact 1:1 parity with `DoorRoute` in `core/crates/cloak-core/src/security_profile.rs`.",
                    )
                )

    # 3d. WalletKind parity (Rust cloak-core::vault <-> Swift WalletRecoveryVault.swift)
    vault_rs = root / "core/crates/cloak-core/src/vault.rs"
    vault_swift = root / "app/Sources/CloakChat/WalletRecoveryVault.swift"
    if vault_rs.is_file() and vault_swift.is_file():
        rs_text = vault_rs.read_text("utf-8", errors="replace")
        sw_text = vault_swift.read_text("utf-8", errors="replace")
        rs_all = re.search(r"impl\s+WalletKind\s*\{.*?pub const ALL\s*:\s*\[Self;\s*\d+\]\s*=\s*\[(.*?)\];", rs_text, re.DOTALL)
        sw_enum = re.search(r"public enum WalletKind\s*:[^{]+\{(.*?)\n    \}", sw_text, re.DOTALL)
        if rs_all and sw_enum:
            rust_kinds = {v.lower() for v in re.findall(r"Self::([A-Za-z0-9_]+)", rs_all.group(1))}
            swift_kinds: set[str] = set()
            for case_line in re.findall(r"^\s*case\s+([^\n]+)", sw_enum.group(1), re.MULTILINE):
                # Stop before `:` (inside switch cases)
                if ":" in case_line:
                    continue
                for part in case_line.split(","):
                    ident = part.strip().split("=")[0].strip()
                    if ident and ident.isidentifier():
                        swift_kinds.add(ident.lower())
            if rust_kinds and swift_kinds and rust_kinds != swift_kinds:
                only_rs = sorted(rust_kinds - swift_kinds)
                only_sw = sorted(swift_kinds - rust_kinds)
                violations.append(
                    GuardViolation(
                        check="metadata-parity",
                        severity="P1",
                        file="app/Sources/CloakChat/WalletRecoveryVault.swift",
                        line=1,
                        issue=f"WalletKind enum mismatch between Rust and Swift (rust-only={only_rs}, swift-only={only_sw}).",
                        fix="Keep `WalletRecoveryVault.WalletKind` in exact 1:1 parity with `WalletKind::ALL` in `core/crates/cloak-core/src/vault.rs`.",
                    )
                )

    return violations


# ---------------------------------------------------------------------------
# Check 4 (full-tree): Rust #[allow( ratchet
# ---------------------------------------------------------------------------


def check_rust_allow_ratchet(root: Path = ROOT, files: list[str] | None = None) -> list[GuardViolation]:
    violations: list[GuardViolation] = []
    repo_files = files if files is not None else list_repo_files(root)

    areas = (
        ("desktop/crates/", MAX_RUST_ALLOW_DESKTOP),
        ("core/crates/", MAX_RUST_ALLOW_CORE),
        ("windows/src-tauri/src/", MAX_RUST_ALLOW_TAURI),
    )
    for prefix, limit in areas:
        count = 0
        for rel in repo_files:
            if not (rel.startswith(prefix) and rel.endswith(".rs")):
                continue
            full = root / rel
            if not full.is_file():
                continue
            text = full.read_text("utf-8", errors="replace")
            if "allow(" not in text:
                continue
            code = strip_rust_non_code(text)
            count += len(RUST_ALLOW_ATTR_RE.findall(code))
        if count > limit:
            violations.append(
                GuardViolation(
                    check="rust-allow-ratchet",
                    severity="P1",
                    file=prefix.rstrip("/"),
                    line=1,
                    issue=f"Rust `#[allow(` suppression count in `{prefix}` increased to {count} (ratchet limit: {limit}).",
                    fix="Fix the underlying Clippy/rustc lint instead of adding new `#[allow(...)]` attributes.",
                )
            )
    return violations


def _has_reqwest_escape(raw_line: str, prev_raw: str) -> bool:
    for line in (raw_line, prev_raw):
        low = line.lower()
        if "cloak-guard: allow-reqwest-new" in low or "cloak-guard: allow-raw-reqwest" in low:
            return True
    return False


def check_gpui_full_tree_tripwires(root: Path = ROOT, files: list[str] | None = None) -> list[GuardViolation]:
    """Full-tree GPUI/core Rust security tripwires: raw `reqwest::Client::{new,builder}()` and unconfirmed `cx.open_url(`."""
    violations: list[GuardViolation] = []
    repo_files = files if files is not None else list_repo_files(root)

    for rel in repo_files:
        if not rel.endswith(".rs") or _is_rust_test_file(rel):
            continue
        is_desktop = rel.startswith(("desktop/crates/", "desktop-gpui/"))
        is_core = rel.startswith("core/crates/")
        if not (is_desktop or is_core):
            continue
        full = root / rel
        if not full.is_file():
            continue
        text = full.read_text("utf-8", errors="replace")
        has_reqwest_new = "Client::new" in text
        has_reqwest_builder = rel not in SANCTIONED_REQWEST_BUILDER_FILES and "Client::builder" in text
        has_open_url = is_desktop and "open_url(" in text
        has_browser_spawn = is_desktop and (
            "Command::new(" in text or "webbrowser::open" in text or "open::that" in text
        )
        if not (has_reqwest_new or has_reqwest_builder or has_open_url or has_browser_spawn):
            continue
        cfg_test_lines = rust_cfg_test_line_numbers(text)
        lines = text.splitlines()
        for idx, raw_line in enumerate(lines, 1):
            if idx in cfg_test_lines:
                continue
            trimmed = raw_line.lstrip()
            if trimmed.startswith(("//", "/*", "*")):
                continue
            stripped = strip_rust_strings_and_comments_single_line(raw_line)
            prev_raw = lines[idx - 2] if idx >= 2 else ""
            if has_reqwest_new and RAW_REQWEST_CLIENT_RE.search(stripped):
                if not _has_reqwest_escape(raw_line, prev_raw):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P0",
                            file=rel,
                            line=idx,
                            issue="Raw `reqwest::Client::new()` bypasses Cloak's Tor/offline/no-redirect HTTP policy.",
                            fix="Use `cloak_core::integration_kit::IntegrationHttp` (or a sanctioned transport helper with `redirect::Policy::none()`).",
                        )
                    )
            if has_reqwest_builder and RAW_REQWEST_BUILDER_RE.search(stripped):
                if not _has_reqwest_escape(raw_line, prev_raw):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P1",
                            file=rel,
                            line=idx,
                            issue="Raw `reqwest::Client::builder()` outside sanctioned transport helpers re-duplicates HTTP/Tor/SSRF policy.",
                            fix="Route HTTP calls through `cloak_core::integration_kit::IntegrationHttp` instead of constructing bespoke `reqwest::Client` instances.",
                        )
                    )
            if (
                has_open_url
                and GPUI_OPEN_URL_RE.search(stripped)
                and not GPUI_OPEN_URL_ALLOWLIST_RE.search(rel)
            ):
                window_start = max(0, idx - 21)
                nearby = "\n".join(lines[window_start:idx])
                if not GPUI_OPEN_URL_SAFE_CONTEXT_RE.search(nearby):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P0",
                            file=rel,
                            line=idx,
                            issue="Unconfirmed `cx.open_url(...)` in GPUI desktop bypasses external-browser confirmation.",
                            fix="Route external web links through `open_external_url_confirm_dialog(...)` or `open_shared_external_browser_confirm(...)`.",
                        )
                    )
            if has_browser_spawn and RAW_BROWSER_SPAWN_RE.search(
                _strip_rust_comments_single_line(raw_line)
            ):
                window_start = max(0, idx - 6)
                nearby = "\n".join(
                    _strip_rust_comments_single_line(l) for l in lines[window_start:idx]
                )
                if HTTP_URL_RE.search(nearby):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P0",
                            file=rel,
                            line=idx,
                            issue="Raw browser spawn (`open`/`xdg-open`/`cmd`/`webbrowser`) with `http://`/`https://` URL.",
                            fix="Route external web links through `open_external_url_confirm_dialog(...)` (and `cloak_platform` for local folders).",
                        )
                    )
    return violations


def check_god_file_ceilings(root: Path = ROOT) -> list[GuardViolation]:
    """Full-tree check enforcing downward-only line ceilings on monitored god files."""
    violations: list[GuardViolation] = []
    for rel, limit in sorted(GOD_FILE_LINE_CEILINGS.items()):
        full = root / rel
        if not full.is_file():
            continue
        data = full.read_bytes()
        line_count = 0 if not data else data.count(b"\n") + (0 if data.endswith(b"\n") else 1)
        if line_count > limit:
            violations.append(
                GuardViolation(
                    check="god-file-guard",
                    severity="P1",
                    file=rel,
                    line=line_count,
                    issue=(
                        f"Monitored god file `{rel}` reached {line_count:,} lines "
                        f"(ceiling: {limit:,} lines)."
                    ),
                    fix=(
                        "Extract new handlers/commands/views into a dedicated submodule file "
                        "and wire only a thin route entry here."
                    ),
                )
            )
    return violations


def _is_top_level_monolith_target(rel: str) -> bool:
    for prefix, ext in TOP_LEVEL_MONOLITH_DIRS:
        if rel.startswith(prefix) and rel.endswith(ext):
            remainder = rel[len(prefix) :]
            if "/" not in remainder:
                return True
    return False


# ---------------------------------------------------------------------------
# Checks 2 & 4 (diff mode): Anti-LOC-Gaming + Security/UI Tripwires
# ---------------------------------------------------------------------------


@dataclass
class _DiffHunk:
    file: str
    added: list[tuple[int, str]]
    removed: list[tuple[int, str]]
    context: list[tuple[int, str]]


def parse_unified_diff(diff_text: str) -> list[_DiffHunk]:
    hunks: list[_DiffHunk] = []
    current_file: str | None = None
    cur_hunk: _DiffHunk | None = None
    old_ln = 0
    new_ln = 0

    for raw in diff_text.splitlines():
        if raw.startswith("+++ "):
            target = raw[4:].strip()
            if target == "/dev/null":
                current_file = None
            else:
                current_file = target[2:] if target.startswith("b/") else target
            cur_hunk = None
            continue
        if raw.startswith("--- "):
            continue
        hm = _HUNK_HEADER_RE.match(raw)
        if hm:
            old_ln = int(hm.group(1))
            new_ln = int(hm.group(3))
            if current_file:
                cur_hunk = _DiffHunk(file=current_file, added=[], removed=[], context=[])
                hunks.append(cur_hunk)
            else:
                cur_hunk = None
            continue
        if cur_hunk is None:
            if current_file and (
                (raw.startswith("+") and not raw.startswith("+++"))
                or (raw.startswith("-") and not raw.startswith("---"))
            ):
                old_ln = 1
                new_ln = 1
                cur_hunk = _DiffHunk(file=current_file, added=[], removed=[], context=[])
                hunks.append(cur_hunk)
            else:
                continue
        if raw.startswith("+") and not raw.startswith("+++"):
            cur_hunk.added.append((new_ln, raw[1:]))
            new_ln += 1
        elif raw.startswith("-") and not raw.startswith("---"):
            cur_hunk.removed.append((old_ln, raw[1:]))
            old_ln += 1
        elif raw.startswith(" "):
            cur_hunk.context.append((new_ln, raw[1:]))
            old_ln += 1
            new_ln += 1

    return hunks


def _is_rust_test_file(rel: str) -> bool:
    parts = rel.split("/")
    return "tests" in parts or rel.endswith("_test.rs")


def _is_swift_test_or_dev_file(rel: str) -> bool:
    return (
        rel.startswith("app/Tests/")
        or "/Tests/" in rel
        or rel.startswith("app/Sources/RegentsCloak/Dev/")
    )


def _is_ts_test_or_dev_file(rel: str) -> bool:
    parts = rel.split("/")
    return (
        "tests" in parts
        or "dev-fixtures" in parts
        or rel.endswith((".test.ts", ".test.tsx", ".spec.ts", ".spec.tsx", ".d.ts"))
    )


def strip_rust_strings_and_comments_single_line(line: str) -> str:
    """Strip string/char/raw literals and comments from a single Rust line."""
    out: list[str] = []
    n = len(line)
    i = 0
    while i < n:
        ni, _, skipped = _skip_rust_non_code(line, i, 1)
        if skipped:
            out.append(" ")
            i = ni
            continue
        out.append(line[i])
        i += 1
    return "".join(out)


def _strip_rust_comments_single_line(line: str) -> str:
    """Strip `//` and `/* ... */` comments from one Rust line while preserving string literals."""
    out: list[str] = []
    n = len(line)
    i = 0
    while i < n:
        ch = line[i]
        if ch == "/" and i + 1 < n and line[i + 1] == "/":
            break
        if ch == "/" and i + 1 < n and line[i + 1] == "*":
            end = line.find("*/", i + 2)
            if end == -1:
                break
            out.append(" ")
            i = end + 2
            continue
        ni, _, skipped = _skip_rust_non_code(line, i, 1)
        if skipped:
            out.append(line[i:ni])
            i = ni
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_ts_strings_and_comments_single_line(line: str) -> str:
    """Strip comments, string/template/regex literals, and JSX HTML entities from one TS/TSX line."""
    out: list[str] = []
    n = len(line)
    i = 0
    while i < n:
        ch = line[i]
        if ch == "/" and i + 1 < n and line[i + 1] == "/":
            break
        if ch == "/" and i + 1 < n and line[i + 1] == "*":
            end = line.find("*/", i + 2)
            if end == -1:
                break
            out.append(" ")
            i = end + 2
            continue
        if ch in ('"', "'"):
            quote = ch
            j = i + 1
            while j < n:
                if line[j] == "\\":
                    j += 2
                    continue
                if line[j] == quote:
                    j += 1
                    break
                j += 1
            out.append('""')
            i = j
            continue
        if ch == "`":
            j = i + 1
            while j < n:
                if line[j] == "\\":
                    j += 2
                    continue
                if line[j] == "$" and j + 1 < n and line[j + 1] == "{":
                    j += 2
                    depth = 1
                    while j < n and depth > 0:
                        c = line[j]
                        if c == "\\":
                            j += 2
                            continue
                        if c in ('"', "'"):
                            q = c
                            j += 1
                            while j < n and line[j] != q:
                                j += 2 if line[j] == "\\" else 1
                            if j < n:
                                j += 1
                            continue
                        if c == "{":
                            depth += 1
                        elif c == "}":
                            depth -= 1
                        j += 1
                    continue
                if line[j] == "`":
                    j += 1
                    break
                j += 1
            out.append('""')
            i = j
            continue
        if (
            ch == "/"
            and i + 1 < n
            and line[i + 1] not in ("/", "*", ">")
            and not (i > 0 and line[i - 1] == "<")
        ):
            k = i - 1
            while k >= 0 and line[k] in " \t":
                k -= 1
            prev = line[k] if k >= 0 else ""
            is_regex = k < 0 or not (prev.isalnum() or prev in "_$)]<\"'`")
            if not is_regex and (prev.isalnum() or prev in "_$"):
                word_end = k + 1
                while k >= 0 and (line[k].isalnum() or line[k] in "_$"):
                    k -= 1
                is_regex = line[k + 1 : word_end] in _JSX_PRECEDING_KEYWORDS
            if is_regex:
                j = i + 1
                in_class = False
                closed = False
                while j < n:
                    rc = line[j]
                    if rc == "\\":
                        j += 2
                        continue
                    if rc == "[":
                        in_class = True
                    elif rc == "]" and in_class:
                        in_class = False
                    elif rc == "/" and not in_class:
                        j += 1
                        closed = True
                        break
                    j += 1
                if closed:
                    while j < n and line[j].isalpha():
                        j += 1
                    out.append("//")
                    i = j
                    continue
        out.append(ch)
        i += 1
    return _TS_HTML_ENTITY_RE.sub("", "".join(out))


def _strip_ts_for_headers(stripped: str) -> str:
    """Replace standard `for (...; ...; ...)` headers with spaces before counting semicolons."""
    out: list[str] = []
    pos = 0
    n = len(stripped)
    while pos < n:
        m = _TS_FOR_START_RE.search(stripped, pos)
        if not m:
            out.append(stripped[pos:])
            break
        out.append(stripped[pos : m.start()])
        j = m.end()
        depth = 1
        while j < n and depth > 0:
            if stripped[j] == "(":
                depth += 1
            elif stripped[j] == ")":
                depth -= 1
            j += 1
        out.append("for ()")
        pos = j
    return "".join(out)


def _is_exempt_ts_long_line(raw_line: str) -> bool:
    """Allow >140-char TS/TSX lines caused solely by Tailwind `className` or SVG `d`/`points` strings."""
    if not _TS_TAILWIND_OR_SVG_ATTR_RE.search(raw_line):
        return False
    without_attrs = _TS_TAILWIND_OR_SVG_ATTR_RE.sub("", raw_line)
    stripped = strip_ts_strings_and_comments_single_line(without_attrs)
    if "=>" in stripped or ";" in stripped:
        return False
    return len(without_attrs) <= 80


def _split_top_level_tuple(expr: str) -> list[str] | None:
    """If `expr` is a single parenthesized tuple `(a, b, ...)`, return its top-level items."""
    s = expr.strip()
    if len(s) < 2 or s[0] != "(" or s[-1] != ")":
        return None
    depth = 0
    items: list[str] = []
    start = 1
    for idx, ch in enumerate(s):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
            if depth < 0:
                return None
            if depth == 0 and idx != len(s) - 1:
                return None
        elif ch == "," and depth == 1:
            items.append(s[start:idx].strip())
            start = idx + 1
    if depth != 0:
        return None
    items.append(s[start:-1].strip())
    return items if len(items) >= 2 and all(items) else None


def _is_swift_tuple_packing(stripped: str) -> bool:
    """Return True if a Swift line assigns a >=3-element tuple literal to a >=3-element tuple LHS."""
    s = re.sub(
        r"^(?:(?:public|private|fileprivate|internal|static)\s+)*(?:let|var)\s+",
        "",
        stripped.strip(),
    )
    if not s.startswith("("):
        return False
    depth = 0
    close_idx = -1
    for idx, ch in enumerate(s):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                close_idx = idx
                break
    if close_idx <= 0:
        return False
    lhs = s[: close_idx + 1]
    rest = s[close_idx + 1 :].lstrip()
    if not rest.startswith("=") or rest.startswith(("==", "=>")):
        return False
    rhs = rest[1:].strip()
    lhs_items = _split_top_level_tuple(lhs)
    rhs_items = _split_top_level_tuple(rhs)
    return bool(lhs_items and rhs_items and len(lhs_items) >= 3 and len(rhs_items) >= 3)


def _swift_decl_count(stripped_code: str) -> int:
    # Avoid false positives on single `if let a = x, let b = y` or `guard let ...` headers
    if _SWIFT_CONTROL_BINDING_RE.match(stripped_code) and ";" not in stripped_code:
        return 0
    return len(_SWIFT_DECL_TOKEN_RE.findall(stripped_code))


def check_diff_text(
    diff_text: str,
    *,
    root: Path | None = None,
    commit_messages: str = "",
    check_added_public_copy: bool = False,
    no_swift: bool = False,
) -> list[GuardViolation]:
    """Run diff-mode Checks 2 (Anti-LOC-Gaming) and 4 (Security/UI Tripwires).

    When `check_added_public_copy=True` (used by `gemini_watchdog.py` when auditing
    a PR diff directly), also flags newly added public-copy jargon in the diff.
    """
    violations: list[GuardViolation] = []
    if not diff_text.strip():
        return violations

    approved_test_move = (
        APPROVED_TEST_MOVE_MARKER in diff_text
        or APPROVED_TEST_MOVE_MARKER in commit_messages
    )
    approved_god_file_growth = (
        APPROVED_GOD_FILE_GROWTH_MARKER in diff_text
        or APPROVED_GOD_FILE_GROWTH_MARKER in commit_messages
    )

    hunks = parse_unified_diff(diff_text)
    new_files_in_diff: set[str] = set()
    prev_minus_dev_null = False
    for raw_line in diff_text.splitlines():
        if raw_line == "--- /dev/null":
            prev_minus_dev_null = True
        elif raw_line.startswith("+++ b/"):
            if prev_minus_dev_null:
                new_files_in_diff.add(raw_line[6:].strip())
            prev_minus_dev_null = False
        elif raw_line.startswith("diff --git "):
            prev_minus_dev_null = False

    cfg_test_delta: dict[str, tuple[int, int, int]] = {}  # file -> (removed, added, first_removed_ln)
    file_line_delta: dict[str, tuple[int, int, int]] = {}  # file -> (added, removed, first_added_ln)
    rust_cfg_test_cache: dict[str, set[int]] = {}
    flagged_swift_files: set[str] = set()
    # Beta 4 approval covers this exact pitch extension, alone or with SpeechAnalyzer (89512a6ec).
    # Compare edits and line numbers without depending on diff context or hunk grouping.
    speech_path = "desktop/helpers/macos-dictate/cloak-dictate.swift"
    speech_hunks = [h for h in hunks if h.file == speech_path]
    speech_edits = ([line for h in speech_hunks for line in h.removed], [line for h in speech_hunks for line in h.added])
    approved_speech_change = hashlib.sha256(json.dumps(speech_edits).encode()).hexdigest() in {
        "9950874f1827c6f1c6b2f53348202007016d3b9ade10d14a5960014c76c0b2f2",
        "fbba3709e57a17c87352256254a1093f9e58b72db4fd5ee1259f6a6ab410c385",
        # Live speech only, when macOS selects a silent mono channel on build 2682.
        "42947b9870fbdf8a40965578d46cf31cc4f397d1e5629a8ee9ecdca7750f38d5",
        # Beta 8 approval for passing mono samples to the local TinyASR recognizer.
        "84b7d7144f0e9be6043b4ef91c0fbe73d5516286864ff17445af7a168d37ff2c",
    }

    def get_rust_cfg_test_lines(rel: str) -> set[int]:
        if rel not in rust_cfg_test_cache:
            if root is not None and (root / rel).is_file():
                rust_cfg_test_cache[rel] = rust_cfg_test_line_numbers(
                    (root / rel).read_text("utf-8", errors="replace")
                )
            else:
                rust_cfg_test_cache[rel] = set()
        return rust_cfg_test_cache[rel]

    for hunk in hunks:
        rel = hunk.file
        hunk_all_lines = sorted(hunk.added + hunk.context, key=lambda pair: pair[0])
        hunk_line_map = dict(hunk_all_lines)
        prev_add, prev_rem, prev_first = file_line_delta.get(rel, (0, 0, 0))
        first_ln = prev_first if prev_first > 0 else (hunk.added[0][0] if hunk.added else 1)
        file_line_delta[rel] = (prev_add + len(hunk.added), prev_rem + len(hunk.removed), first_ln)

        # 0.12.0 GPUI cross-platform no-Swift guardrail
        if (
            rel.endswith(".swift")
            and hunk.added
            and rel not in flagged_swift_files
            and not (rel == speech_path and approved_speech_change)
            and (no_swift or rel.startswith(("desktop/", "desktop-gpui/")))
        ):
            flagged_swift_files.add(rel)
            violations.append(
                GuardViolation(
                    check="no-swift",
                    severity="P0",
                    file=rel,
                    line=hunk.added[0][0],
                    issue=(
                        f"Added/modified Swift source `{rel}` on the cross-platform 0.12.0 GPUI Rust track "
                        "(no Swift allowed)."
                    ),
                    fix="Implement the feature in cross-platform Rust under `desktop/crates/` (`cloak-platform` / `cloak-desktop-service` / `cloak-desktop`).",
                )
            )

        # Track #[cfg(test)] removals in production Rust files
        if rel.endswith(".rs") and not _is_rust_test_file(rel):
            rem_c, add_c, first_ln = cfg_test_delta.get(rel, (0, 0, 0))
            for old_ln, txt in hunk.removed:
                if RUST_CFG_TEST_LINE_RE.match(txt):
                    rem_c += 1
                    if first_ln == 0:
                        first_ln = old_ln
            for _, txt in hunk.added:
                if RUST_CFG_TEST_LINE_RE.match(txt):
                    add_c += 1
            if rem_c or add_c:
                cfg_test_delta[rel] = (rem_c, add_c, first_ln)

        # Optional diff-only public-copy check (for PR diff prechecks in Watchdog)
        if check_added_public_copy:
            if is_public_doc_path(rel) or rel == "reference/provider-catalog.v1.json":
                for ln, txt in hunk.added:
                    m = BANNED_PUBLIC_COPY_RE.search(txt)
                    if m:
                        violations.append(
                            GuardViolation(
                                check="public-copy",
                                severity="P1",
                                file=rel,
                                line=ln,
                                issue=f"Added banned public-facing jargon {m.group(0)!r}.",
                                fix=PUBLIC_COPY_FIX_HINT,
                            )
                        )
            elif (
                rel.startswith(("app/Sources/RegentsCloak/", "app/Sources/CloakChat/", "app/Sources/CloakDoor/"))
                and rel.endswith(".swift")
            ):
                for ln, txt in hunk.added:
                    for _, lit in extract_swift_string_literals(txt):
                        m = BANNED_PUBLIC_COPY_RE.search(lit)
                        if m:
                            violations.append(
                                GuardViolation(
                                    check="public-copy",
                                    severity="P1",
                                    file=rel,
                                    line=ln,
                                    issue=f"Added banned public-facing jargon {m.group(0)!r} in Swift string literal.",
                                    fix=PUBLIC_COPY_FIX_HINT,
                                )
                            )
            elif (
                rel.startswith(("desktop/", "desktop-gpui/"))
                and rel.endswith(".rs")
                and not _is_rust_test_file(rel)
            ):
                cfg_test_lines = get_rust_cfg_test_lines(rel)
                for ln, txt in hunk.added:
                    if ln in cfg_test_lines:
                        continue
                    for _, lit in extract_rust_string_literals(txt):
                        m = BANNED_PUBLIC_COPY_RE.search(lit)
                        if m:
                            violations.append(
                                GuardViolation(
                                    check="public-copy",
                                    severity="P1",
                                    file=rel,
                                    line=ln,
                                    issue=f"Added banned public-facing jargon {m.group(0)!r} in Desktop GPUI string literal.",
                                    fix=PUBLIC_COPY_FIX_HINT,
                                )
                            )
            elif (
                rel.startswith(("windows/src/", "desktop/", "desktop-gpui/"))
                and rel.endswith((".ts", ".tsx"))
                and not _is_ts_test_or_dev_file(rel)
            ):
                for ln, txt in hunk.added:
                    for _, lit in extract_ts_user_strings(txt, is_tsx=rel.endswith(".tsx")):
                        m = BANNED_PUBLIC_COPY_RE.search(lit)
                        if m:
                            violations.append(
                                GuardViolation(
                                    check="public-copy",
                                    severity="P1",
                                    file=rel,
                                    line=ln,
                                    issue=f"Added banned public-facing jargon {m.group(0)!r} in UI copy/string literal.",
                                    fix=PUBLIC_COPY_FIX_HINT,
                                )
                            )

        # Swift diff checks (LOC gaming + Security/UI tripwires)
        if rel.endswith(".swift") and not _is_swift_test_or_dev_file(rel):
            for idx_in_hunk, (ln, raw_line) in enumerate(hunk.added):
                stripped = strip_swift_strings_and_comments_single_line(raw_line)
                if not stripped.strip():
                    continue

                # Check 2: Swift LOC gaming
                if ";" in stripped:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added Swift line packs statement(s) with {stripped.count(';')} semicolon(s) on one line (LOC gaming).",
                            fix="Split statements onto separate idiomatic lines; never compress lines to fit `MAX_PROD_LOC`.",
                        )
                    )
                elif _is_swift_tuple_packing(stripped):
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue="Added Swift line packs >= 3 variable assignments via tuple literal (LOC gaming).",
                            fix="Assign each variable on its own idiomatic line instead of packing unrelated assignments into a tuple.",
                        )
                    )
                elif len(raw_line) > 160 and _swift_decl_count(stripped) >= 2:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added Swift line ({len(raw_line)} chars) packs multiple declarations (LOC gaming).",
                            fix="Place each declaration on its own line; never compress lines to fit `MAX_PROD_LOC`.",
                        )
                    )
                elif (
                    len(raw_line) > MAX_ADDED_PROD_LINE_CHARS
                    and not HTTP_URL_RE.search(raw_line)
                    and not SWIFT_RAW_STRING_RE.search(raw_line)
                ):
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added Swift production line is {len(raw_line)} chars (> {MAX_ADDED_PROD_LINE_CHARS} char LOC-gaming ceiling).",
                            fix="Wrap long Swift statements idiomatically across multiple lines instead of compressing onto one line.",
                        )
                    )

                # Check 4a: Raw NSWorkspace.shared.open with http:// or https://
                if NSWORKSPACE_OPEN_RE.search(stripped) and not EXTERNAL_BROWSER_ALLOWLIST_RE.search(rel):
                    nearby_text = "\n".join(
                        t for n_ln, t in hunk_all_lines if 0 <= (ln - n_ln) <= 5
                    )
                    has_confirm = bool(
                        re.search(
                            r"ExternalBrowserConfirmSheet|ExternalBrowserSheet|onConfirm\s*:",
                            nearby_text,
                        )
                    )
                    if not has_confirm and HTTP_URL_RE.search(nearby_text):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P0",
                                file=rel,
                                line=ln,
                                issue="Newly added raw `NSWorkspace.shared.open(...)` with `http://`/`https://` URL bypasses external browser confirmation.",
                                fix="Route external web links through `ExternalBrowserConfirmSheet` / `ExternalBrowserSheet`.",
                            )
                        )

                # Check 4b: Unchecked UInt64(ceil( or UInt64(Double(
                if SWIFT_UNCHECKED_UINT64_RE.search(stripped):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P0",
                            file=rel,
                            line=ln,
                            issue="Unchecked `UInt64(Double(...))` / `UInt64(ceil(...))` traps with `SIGILL` on `NaN`/`Inf`/negative values.",
                            fix="Use a checked/saturating helper (e.g., `safeMicroUSD(...)`) that validates finiteness and bounds.",
                        )
                    )

                # Check 4c: .glassEffect( on composer/toolbar buttons without contrast-verified comment
                if ".glassEffect(" in stripped:
                    surface_blob = "\n".join(
                        t for n_ln, t in hunk_all_lines if 0 <= (ln - n_ln) <= 5
                    )
                    verified_blob = "\n".join(
                        t for n_ln, t in hunk_all_lines if 0 <= (ln - n_ln) <= 3
                    )
                    in_target_surface = bool(
                        COMPOSER_OR_TOOLBAR_PATH_RE.search(rel)
                        or re.search(r"\bButton\b|toolbar|composer", surface_blob, re.IGNORECASE)
                    )
                    has_verified = "contrast-verified" in verified_blob.lower()
                    if in_target_surface and not has_verified:
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P1",
                                file=rel,
                                line=ln,
                                issue="Newly added `.glassEffect(` on a composer/toolbar button risks black-on-dark contrast failure.",
                                fix="Use an opaque/semantic button surface, or verify Dark + Inactive contrast (>= 4.5:1) and add `// contrast-verified`.",
                            )
                        )

                # Check 4d: Private Funds / Work Tor policy traps
                if SWIFT_TOR_SUBSTITUTION_RE.search(stripped):
                    violations.append(
                        GuardViolation(
                            check="security-tripwire",
                            severity="P0",
                            file=rel,
                            line=ln,
                            issue="Substitutes AI-token `tokenTor` flag for Private Funds' mandatory Tor policy (`allowDirectWithoutTor: !...tokenTor`).",
                            fix="Use the wallet's own Tor policy (`allowDirectWithoutTor` / `ShieldedWalletTransportPolicy.decide`) instead of `tokenTor`.",
                        )
                    )
                if SWIFT_EPHEMERAL_RE.search(stripped) and PRIVATE_FUNDS_OR_WORK_PATH_RE.search(rel):
                    prev_raw = hunk_line_map.get(ln - 1, "")
                    if (
                        "cloak-guard: allow-ephemeral" not in raw_line.lower()
                        and "cloak-guard: allow-ephemeral" not in prev_raw.lower()
                    ):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P0",
                                file=rel,
                                line=ln,
                                issue="Newly added raw `URLSessionConfiguration.ephemeral` inside Private Funds / Work module.",
                                fix="Route requests through the domain's Tor/offline-aware session helper (or document loopback/offline exception with `// cloak-guard: allow-ephemeral`).",
                            )
                        )

        # Rust diff checks (LOC gaming + 0.12.0 GPUI security tripwires)
        if rel.endswith(".rs") and not _is_rust_test_file(rel):
            cfg_test_lines = get_rust_cfg_test_lines(rel)
            is_desktop_rs = rel.startswith(("desktop/crates/", "desktop-gpui/"))
            is_core_or_desktop_rs = is_desktop_rs or rel.startswith("core/crates/")
            for ln, raw_line in hunk.added:
                if ln in cfg_test_lines:
                    continue
                trimmed = raw_line.lstrip()
                if trimmed.startswith(("//", "/*", "*")):
                    continue
                stripped_rs = strip_rust_strings_and_comments_single_line(raw_line)

                # GPUI / Rust Security Tripwire A: raw reqwest::Client::{new,builder}()
                prev_raw = hunk_line_map.get(ln - 1, "")
                if is_core_or_desktop_rs and RAW_REQWEST_CLIENT_RE.search(stripped_rs):
                    if not _has_reqwest_escape(raw_line, prev_raw):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P0",
                                file=rel,
                                line=ln,
                                issue="Newly added raw `reqwest::Client::new()` bypasses Cloak's Tor/offline/no-redirect HTTP policy.",
                                fix="Use `cloak_core::integration_kit::IntegrationHttp` (or a sanctioned transport helper with `redirect::Policy::none()`).",
                            )
                        )
                if (
                    is_core_or_desktop_rs
                    and rel not in SANCTIONED_REQWEST_BUILDER_FILES
                    and RAW_REQWEST_BUILDER_RE.search(stripped_rs)
                ):
                    if not _has_reqwest_escape(raw_line, prev_raw):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P1",
                                file=rel,
                                line=ln,
                                issue="Newly added raw `reqwest::Client::builder()` outside sanctioned transport helpers.",
                                fix="Route HTTP calls through `cloak_core::integration_kit::IntegrationHttp` instead of rolling bespoke `reqwest::Client` setup.",
                            )
                        )

                # GPUI Anti-Bloat Tripwire: bespoke card/table/modal/pill/banner helpers under spheres/**
                if (
                    rel.startswith(SPHERES_DIR_PREFIX)
                    and SPHERE_BESPOKE_UI_HELPER_RE.search(stripped_rs)
                ):
                    if (
                        "cloak-guard: allow-local-ui-helper" not in raw_line.lower()
                        and "cloak-guard: allow-local-ui-helper" not in prev_raw.lower()
                    ):
                        violations.append(
                            GuardViolation(
                                check="god-file-guard",
                                severity="P1",
                                file=rel,
                                line=ln,
                                issue="Newly added bespoke local card/table/modal/pill helper inside `spheres/**` duplicates `cloak-ui-kit`.",
                                fix="Use shared `cloak-ui-kit` primitives (`FormPageBuilder`, `Row`, `MetricStrip`, `ConfirmSheet`, `StatusPill`, `PostureBanner`, `VirtualList`) instead, or add `// cloak-guard: allow-local-ui-helper` if genuinely sphere-specific.",
                            )
                        )

                # GPUI Security Tripwire B: unconfirmed cx.open_url(...) in desktop/crates/
                if (
                    is_desktop_rs
                    and GPUI_OPEN_URL_RE.search(stripped_rs)
                    and not GPUI_OPEN_URL_ALLOWLIST_RE.search(rel)
                ):
                    nearby_text = "\n".join(
                        t for n_ln, t in hunk_all_lines if 0 <= (ln - n_ln) <= 20
                    )
                    if not GPUI_OPEN_URL_SAFE_CONTEXT_RE.search(nearby_text):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P0",
                                file=rel,
                                line=ln,
                                issue="Newly added raw `cx.open_url(...)` in GPUI desktop bypasses external-browser confirmation.",
                                fix="Route external web links through `open_external_url_confirm_dialog(...)` or `open_shared_external_browser_confirm(...)`.",
                            )
                        )

                # GPUI Security Tripwire C: raw shell browser spawn with http(s) URL
                if is_desktop_rs and RAW_BROWSER_SPAWN_RE.search(
                    _strip_rust_comments_single_line(raw_line)
                ):
                    nearby_text = "\n".join(
                        _strip_rust_comments_single_line(t)
                        for n_ln, t in hunk_all_lines
                        if 0 <= (ln - n_ln) <= 5
                    )
                    if HTTP_URL_RE.search(nearby_text):
                        violations.append(
                            GuardViolation(
                                check="security-tripwire",
                                severity="P0",
                                file=rel,
                                line=ln,
                                issue="Newly added raw browser spawn (`open`/`xdg-open`/`webbrowser`) with `http://`/`https://` URL.",
                                fix="Route external web links through `open_external_url_confirm_dialog(...)` (and `cloak_platform` for local folders).",
                            )
                        )

                pub_fields = RUST_PUB_FIELD_RE.findall(stripped_rs)
                if len(pub_fields) >= 2:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added Rust line packs {len(pub_fields)} `pub` struct fields on one line (LOC gaming).",
                            fix="Format struct definitions with `rustfmt` (one field per line); never pack multiple `pub` fields onto one line.",
                        )
                    )
                    continue
                if HTTP_URL_RE.search(raw_line) or RUST_RAW_STRING_RE.search(raw_line):
                    continue
                if len(raw_line) > MAX_ADDED_PROD_LINE_CHARS:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added Rust production line is {len(raw_line)} chars (> {MAX_ADDED_PROD_LINE_CHARS} char LOC-gaming ceiling).",
                            fix="Format idiomatically with `rustfmt` / multi-line wrapping instead of compressing statements onto one line.",
                        )
                    )

        # TypeScript / TSX diff checks (LOC gaming)
        if rel.endswith((".ts", ".tsx")) and not _is_ts_test_or_dev_file(rel):
            for ln, raw_line in hunk.added:
                trimmed = raw_line.lstrip()
                if (
                    not trimmed
                    or trimmed.startswith(("//", "/*", "*"))
                    or (trimmed.startswith("{/*") and trimmed.endswith("*/}"))
                ):
                    continue
                stripped_ts = strip_ts_strings_and_comments_single_line(raw_line)
                if not stripped_ts.strip():
                    continue
                semicolons = _TS_INLINE_PAIR_TYPE_RE.sub(
                    "", _strip_ts_for_headers(stripped_ts)
                ).count(";")
                if semicolons >= 2:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added TypeScript/TSX line packs {semicolons} semicolons on one line (LOC gaming).",
                            fix="Split statements or interface fields onto separate idiomatic lines instead of semicolon-packing.",
                        )
                    )
                    continue
                if HTTP_URL_RE.search(raw_line) or _is_exempt_ts_long_line(raw_line):
                    continue
                if len(raw_line) > MAX_ADDED_PROD_LINE_CHARS:
                    violations.append(
                        GuardViolation(
                            check="loc-gaming",
                            severity="P1",
                            file=rel,
                            line=ln,
                            issue=f"Added TypeScript/TSX production line is {len(raw_line)} chars (> {MAX_ADDED_PROD_LINE_CHARS} char LOC-gaming ceiling).",
                            fix="Wrap long TypeScript/JSX lines cleanly across multiple lines (<= 140 chars).",
                        )
                    )

    # Emit test-relocation violations
    if not approved_test_move:
        for rel, (rem_c, add_c, first_ln) in sorted(cfg_test_delta.items()):
            if rem_c > add_c:
                violations.append(
                    GuardViolation(
                        check="loc-gaming",
                        severity="P1",
                        file=rel,
                        line=first_ln,
                        issue=(
                            f"Removed {rem_c - add_c} `#[cfg(test)]` block(s) from existing production Rust file "
                            "without `# APPROVED_TEST_MOVE:` trailer."
                        ),
                        fix=(
                            "Keep existing inline `#[cfg(test)]` blocks in place (they are already excluded from prod LOC); "
                            "or include `# APPROVED_TEST_MOVE: <reason>` if intentionally refactoring."
                        ),
                    )
                )

    # Emit god-file net-growth and new top-level monolith violations
    if not approved_god_file_growth:
        for rel, (add_c, rem_c, first_ln) in sorted(file_line_delta.items()):
            net = add_c - rem_c
            if rel in GOD_FILE_LINE_CEILINGS and net > MAX_GOD_FILE_NET_DIFF_LINES:
                violations.append(
                    GuardViolation(
                        check="god-file-guard",
                        severity="P1",
                        file=rel,
                        line=first_ln,
                        issue=(
                            f"Added +{net} net lines (+{add_c}/-{rem_c}) to monitored god file `{rel}` "
                            f"(diff limit: +{MAX_GOD_FILE_NET_DIFF_LINES} net lines)."
                        ),
                        fix=(
                            "Place new handlers/commands/views in a focused submodule file and wire a thin route, "
                            "or include `# APPROVED_GOD_FILE_GROWTH: <reason>` if genuinely required."
                        ),
                    )
                )
            elif (
                rel in new_files_in_diff
                and rel.startswith(SPHERES_DIR_PREFIX)
                and rel.endswith(".rs")
                and add_c > MAX_NEW_SPHERE_FILE_LINES
            ):
                violations.append(
                    GuardViolation(
                        check="god-file-guard",
                        severity="P1",
                        file=rel,
                        line=first_ln,
                        issue=(
                            f"Created new sphere file `{rel}` with {add_c:,} lines "
                            f"(> {MAX_NEW_SPHERE_FILE_LINES:,}-line anti-bloat ceiling)."
                        ),
                        fix=(
                            "Compose views with `cloak-ui-kit` workbenches/primitives and split "
                            "sub-views cleanly, or include `# APPROVED_GOD_FILE_GROWTH: <reason>`."
                        ),
                    )
                )
            elif (
                rel not in new_files_in_diff
                and rel.startswith(SPHERES_DIR_PREFIX)
                and rel.endswith(".rs")
                and net > MAX_GOD_FILE_NET_DIFF_LINES
            ):
                full = root / rel
                cur_lines = 0
                if full.is_file():
                    data = full.read_bytes()
                    cur_lines = 0 if not data else data.count(b"\n") + (0 if data.endswith(b"\n") else 1)
                if cur_lines > SPHERE_GROWTH_GUARD_THRESHOLD_LINES:
                    violations.append(
                        GuardViolation(
                            check="god-file-guard",
                            severity="P1",
                            file=rel,
                            line=first_ln,
                            issue=(
                                f"Added +{net} net lines (+{add_c}/-{rem_c}) to large sphere file `{rel}` "
                                f"({cur_lines:,} lines > {SPHERE_GROWTH_GUARD_THRESHOLD_LINES:,}; "
                                f"diff limit: +{MAX_GOD_FILE_NET_DIFF_LINES} net lines)."
                            ),
                            fix=(
                                "Reuse `cloak-ui-kit` primitives or extract focused submodules instead of "
                                "growing large sphere files, or include `# APPROVED_GOD_FILE_GROWTH: <reason>`."
                            ),
                        )
                    )
            elif (
                rel in new_files_in_diff
                and _is_top_level_monolith_target(rel)
                and add_c > MAX_NEW_TOP_LEVEL_FILE_LINES
            ):
                violations.append(
                    GuardViolation(
                        check="god-file-guard",
                        severity="P1",
                        file=rel,
                        line=first_ln,
                        issue=(
                            f"Created new top-level monolithic file `{rel}` ({add_c:,} lines > "
                            f"{MAX_NEW_TOP_LEVEL_FILE_LINES:,}-line limit)."
                        ),
                        fix=(
                            "Split new features into modular files inside a feature subdirectory "
                            "(e.g. `app/Sources/RegentsCloak/<Feature>/`, `core/crates/cloak-ffi/src/<domain>/`, "
                            "or `windows/src-tauri/src/<domain>/`)."
                        ),
                    )
                )

    return violations


def run_git_diff(base: str, root: Path = ROOT) -> tuple[str, str]:
    mb_proc = subprocess.run(
        ["git", "merge-base", base, "HEAD"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    diff_base = mb_proc.stdout.strip() if mb_proc.returncode == 0 and mb_proc.stdout.strip() else base
    diff_text = subprocess.check_output(
        [
            "git",
            "diff",
            "--unified=5",
            diff_base,
            "--",
            ":!Cargo.lock",
            ":!**/pnpm-lock.yaml",
            ":!app/Package.resolved",
        ],
        cwd=root,
        text=True,
        errors="replace",
    )
    commit_msgs = subprocess.check_output(
        ["git", "log", f"{diff_base}..HEAD", "--format=%B"],
        cwd=root,
        text=True,
        errors="replace",
    )
    return diff_text, commit_msgs


def run_all_checks(
    *,
    root: Path = ROOT,
    base: str | None = None,
    diff_text: str | None = None,
    commit_messages: str = "",
    no_swift: bool = False,
) -> list[GuardViolation]:
    files = list_repo_files(root)
    violations: list[GuardViolation] = []
    violations.extend(check_public_copy(root, files))
    violations.extend(check_metadata_parity(root, files))
    violations.extend(check_rust_allow_ratchet(root, files))
    violations.extend(check_gpui_full_tree_tripwires(root, files))
    violations.extend(check_god_file_ceilings(root))

    if diff_text is not None:
        violations.extend(
            check_diff_text(
                diff_text,
                root=root,
                commit_messages=commit_messages,
                no_swift=no_swift,
            )
        )
    elif base is not None:
        git_diff, git_msgs = run_git_diff(base, root=root)
        violations.extend(
            check_diff_text(
                git_diff,
                root=root,
                commit_messages=git_msgs,
                no_swift=no_swift,
            )
        )

    return violations


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak deterministic static guardrails")
    ap.add_argument(
        "--base",
        help="Optional git base ref (e.g. origin/main) to enable diff-mode anti-LOC-gaming and security tripwires.",
    )
    ap.add_argument(
        "--diff-file",
        help="Optional path to a unified diff file to audit in diff mode (alternative to --base).",
    )
    ap.add_argument(
        "--no-swift",
        action="store_true",
        help="Reject any added or modified .swift files in diff mode (0.12.0 GPUI Rust-only policy).",
    )
    ap.add_argument("--json", action="store_true", help="Emit JSON summary")
    args = ap.parse_args(argv)

    diff_text: str | None = None
    if args.diff_file:
        diff_text = Path(args.diff_file).read_text(encoding="utf-8", errors="replace")

    violations = run_all_checks(
        root=ROOT,
        base=args.base,
        diff_text=diff_text,
        no_swift=args.no_swift,
    )

    if args.json:
        print(
            json.dumps(
                {
                    "ok": len(violations) == 0,
                    "violation_count": len(violations),
                    "violations": [asdict(v) for v in violations],
                },
                indent=2,
            )
        )
    elif violations:
        print(f"CLOAK_GUARDS_FAILED ({len(violations)} violation(s)):", file=sys.stderr)
        for v in violations:
            print(
                f"  [{v.severity}][{v.check}] {v.file}:{v.line} — {v.issue}\n"
                f"      Fix: {v.fix}",
                file=sys.stderr,
            )
    else:
        mode = f"full-tree + diff({args.base or args.diff_file})" if (args.base or args.diff_file) else "full-tree"
        print(f"CLOAK_GUARDS_OK: 0 violations ({mode}).")

    return 0 if not violations else 1


if __name__ == "__main__":
    raise SystemExit(main())
