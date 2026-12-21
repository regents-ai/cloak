#!/usr/bin/env python3
"""Release Changelog & Changelog-Driven Docs Readiness Gate for Regents Cloak.

Enforces on every macOS, Windows, and Linux release (and in CI):
  1. `app/release-notes.md` format & conciseness (macOS / CI): version on line 1,
     1-3 plain-English bullets, <= 120 chars each, <= 360 chars combined.
  2. `CHANGELOG.md` completeness: non-empty `## v<VERSION>` section with ISO date
     and substantive release bullets.
  3. `cloak` repo docs & formal count parity: core docs reflect `<VERSION>` and
     the live on-disk `formal/models/*.tla` + `*.cfg` counts (zero silent drift).
  4. Optional cross-repo `regents` verification (`--regents-dir` or
     `CLOAK_REGENTS_DIR`): verifies `/changelog/cloak` (`changelog.json`) includes
     `<VERSION>` with zero skipped `v0.10+` versions, `@cloak_docs_release`
     tracks macOS, Windows and Linux match their own download metadata, and every
     `/docs/cloak` page stamps `{{cloak_docs_release}}`.
  5. `--audit-checklist` prints every bullet in `CHANGELOG.md` for `<VERSION>`
     alongside the exact `cloak` and `regents` docs files to inspect and update.

Usage:
  python3 scripts/check_release_readiness.py --platform macos [version]
  python3 scripts/check_release_readiness.py --platform windows
  python3 scripts/check_release_readiness.py --platform linux
  python3 scripts/check_release_readiness.py --ci
  python3 scripts/check_release_readiness.py --audit-checklist --regents-dir ../regents
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

CLOAK_VERSION_DOCS = [
    "README.md",
    "AGENTS.md",
    "docs/dev-runbook.md",
    "docs/release.md",
    "docs/tech-stack.md",
    "docs/wallet-security.md",
    "formal/README.md",
]

CLOAK_FORMAL_COUNT_DOCS = [
    "README.md",
    "AGENTS.md",
    "CLAUDE.md",
    "docs/dev-runbook.md",
    "docs/release.md",
    "docs/tech-stack.md",
    "formal/README.md",
    "formal/STATUS.md",
    "formal/TRUST.md",
]


def _load_desktop_cargo_version() -> str:
    cargo_toml = ROOT / "desktop/Cargo.toml"
    text = cargo_toml.read_text("utf-8")
    in_ws_pkg = False
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("["):
            in_ws_pkg = s == "[workspace.package]"
            continue
        if in_ws_pkg:
            m = re.match(r'^version\s*=\s*"([^"]+)"', s)
            if m:
                return m.group(1)
    raise ValueError("desktop/Cargo.toml missing [workspace.package] version")


def load_release_version(platform: str, explicit: str | None) -> str:
    if explicit:
        return explicit.lstrip("v")
    if platform == "desktop":
        return _load_desktop_cargo_version()
    if platform in ("windows", "linux"):
        tauri_path = ROOT / "windows/src-tauri/tauri.conf.json"
        if tauri_path.is_file():
            tauri = json.loads(tauri_path.read_text("utf-8"))
            return str(tauri["version"])
        return _load_desktop_cargo_version()
    rel_path = ROOT / "app/release.json"
    if rel_path.is_file():
        rel = json.loads(rel_path.read_text("utf-8"))
        return str(rel["release"])
    return _load_desktop_cargo_version()


def check_mac_release_notes(version: str) -> list[str]:
    desktop_notes = ROOT / "desktop/release-notes.md"
    legacy_notes = ROOT / "app/release-notes.md"
    path = desktop_notes if desktop_notes.is_file() else legacy_notes
    if not path.is_file():
        return ["Missing release notes file (expected desktop/release-notes.md or app/release-notes.md)."]
    raw = path.read_text("utf-8")
    rows = [line for line in raw.splitlines() if line.strip()]
    if not rows:
        return [f"{path.relative_to(ROOT)} is empty."]

    errors: list[str] = []
    title = rows[0].strip()
    if version not in title.split():
        errors.append(
            f"{path.relative_to(ROOT)}: line 1 ({title!r}) must include release version {version!r} "
            "so Cloak displays it in-app."
        )

    bullets: list[str] = []
    for row in rows[1:]:
        if row.startswith("- "):
            bullets.append(row[2:].strip())
        elif bullets:
            bullets[-1] += " " + row.strip()
        else:
            errors.append(f"app/release-notes.md: expected '- ' bullet lines after title, got {row!r}.")

    if not (1 <= len(bullets) <= 3):
        errors.append(
            f"app/release-notes.md: found {len(bullets)} bullets; keep 1-3 bullets "
            "(in-app What's New only renders the first 3)."
        )
    for idx, bullet in enumerate(bullets, 1):
        if len(bullet) > 120:
            errors.append(f"app/release-notes.md: bullet {idx} is {len(bullet)} chars (max 120): {bullet[:60]}...")
    total_chars = sum(len(b) for b in bullets)
    if total_chars > 360:
        errors.append(f"app/release-notes.md: combined bullet text is {total_chars} chars (max 360).")
    return errors


def parse_changelog_section(version: str) -> tuple[str | None, list[str]]:
    text = (ROOT / "CHANGELOG.md").read_text("utf-8")
    heading_re = re.compile(
        rf"^##\s+v{re.escape(version)}\b[^\n]*?(?:—|--|-)\s*(\d{{4}}-\d{{2}}-\d{{2}})\s*$",
        re.MULTILINE,
    )
    match = heading_re.search(text)
    if not match:
        return None, []
    date_str = match.group(1)
    start = match.end()
    next_h = re.search(r"^##\s+", text[start:], re.MULTILINE)
    body = text[start : start + next_h.start()] if next_h else text[start:]
    bullets: list[str] = []
    for line in body.splitlines():
        s = line.strip()
        if s.startswith("- "):
            bullets.append(s[2:].strip())
    return date_str, bullets


def check_cloak_docs_and_formal(version: str) -> list[str]:
    errors: list[str] = []
    tla_models = len(list((ROOT / "formal/models").glob("*.tla")))
    tla_cfgs = len(list((ROOT / "formal/models").glob("*.cfg")))

    for rel in CLOAK_VERSION_DOCS:
        content = (ROOT / rel).read_text("utf-8")
        if version not in content:
            errors.append(
                f"{rel}: does not reference release {version!r}; audit against CHANGELOG.md and update for {version}."
            )

    for rel in CLOAK_FORMAL_COUNT_DOCS:
        content = (ROOT / rel).read_text("utf-8")
        if str(tla_models) not in content or str(tla_cfgs) not in content:
            errors.append(
                f"{rel}: formal counts drifted (expected {tla_models} TLA+ models and {tla_cfgs} configs)."
            )

    claims = json.loads((ROOT / "formal/CLAIMS.json").read_text("utf-8"))
    summary = claims.get("suiteSummary", {})
    if summary.get("tlaModelCount") != tla_models or summary.get("tlaConfigCount") != tla_cfgs:
        errors.append(
            f"formal/CLAIMS.json: suiteSummary ({summary.get('tlaModelCount')}/{summary.get('tlaConfigCount')}) "
            f"!= on-disk formal/models ({tla_models}/{tla_cfgs})."
        )
    return errors


def check_regents_sync(regents_dir: Path, version: str, platform: str) -> list[str]:
    errors: list[str] = []
    changelog_path = regents_dir / "platform/priv/public/changelog.json"
    pub_docs_path = regents_dir / "platform/lib/regents_web/public_documents.ex"
    cloak_docs_dir = regents_dir / "platform/priv/public/docs/cloak"

    if not changelog_path.is_file():
        return [f"regents changelog not found at {changelog_path}"]

    data = json.loads(changelog_path.read_text("utf-8"))
    cloak_entries = next((p["releases"] for p in data["products"] if p["slug"] == "cloak"), [])
    versions_text = [str(r.get("version", "")) for r in cloak_entries]

    if not any(version in v for v in versions_text):
        errors.append(f"regents changelog.json (/changelog/cloak): missing release entry for {version!r}.")

    # Ensure zero skipped v0.10+ versions between cloak/CHANGELOG.md and regents changelog.json.
    cloak_v010 = re.findall(r"^##\s+v(0\.1\d+\.\d+)\b", (ROOT / "CHANGELOG.md").read_text("utf-8"), re.MULTILINE)
    for ver in cloak_v010:
        if not any(ver in v for v in versions_text):
            errors.append(f"regents changelog.json (/changelog/cloak): skipped Cloak version {ver!r}.")

    # The shared guide follows macOS. The two Tauri downloads can ship later.
    guide_version = version
    if platform in ("windows", "linux"):
        guide_version = load_release_version("macos", None)
        downloads = pub_docs_path.with_name("cloak.ex").read_text("utf-8")
        release = re.search(rf'@{platform}_beta_release\s+%\{{\s*version:\s*"([^"]+)"', downloads)
        if not release or release[1] != version:
            errors.append(f"regents cloak.ex: {platform} download version is not {version!r}.")

    if pub_docs_path.is_file():
        pub_src = pub_docs_path.read_text("utf-8")
        if f'@cloak_docs_release "{guide_version}"' not in pub_src:
            errors.append(
                f"regents public_documents.ex: @cloak_docs_release is not {guide_version!r}."
            )

    if cloak_docs_dir.is_dir():
        for md in sorted(cloak_docs_dir.rglob("*.md")):
            first_line = md.read_text("utf-8").splitlines()[0] if md.stat().st_size else ""
            if "{{cloak_docs_release}}" not in first_line:
                errors.append(f"regents {md.relative_to(regents_dir)}: missing {{{{cloak_docs_release}}}} stamp on line 1.")

    regents_manifest = regents_dir / "platform/priv/cloak/capability-manifest.v1.json"
    local_manifest = ROOT / "reference/capability-manifest.v1.json"
    if regents_manifest.is_file() and local_manifest.is_file():
        if regents_manifest.read_text("utf-8") != local_manifest.read_text("utf-8"):
            errors.append(
                "regents platform/priv/cloak/capability-manifest.v1.json drifted from cloak/reference/capability-manifest.v1.json."
            )
    return errors


def check_capability_manifest() -> list[str]:
    manifest_path = ROOT / "reference/capability-manifest.v1.json"
    if not manifest_path.is_file():
        return ["reference/capability-manifest.v1.json is missing; run `python3 scripts/generate_capability_manifest.py`."]
    sys.path.insert(0, str(ROOT / "scripts"))
    import generate_capability_manifest as gcm  # noqa: PLC0415

    expected = json.dumps(gcm.build_manifest(), indent=2, sort_keys=False) + "\n"
    actual = manifest_path.read_text("utf-8")
    if actual != expected:
        return ["reference/capability-manifest.v1.json drifted from source; run `python3 scripts/generate_capability_manifest.py`."]
    return []


def check_formal_catalog() -> list[str]:
    catalog_path = ROOT / "reference/formal-catalog.json"
    if not catalog_path.is_file():
        return ["reference/formal-catalog.json is missing; run `python3 scripts/generate_formal_catalog.py`."]
    sys.path.insert(0, str(ROOT / "scripts"))
    import generate_formal_catalog as gfc  # noqa: PLC0415

    expected = gfc.render_catalog()
    actual = catalog_path.read_text("utf-8")
    if actual != expected:
        return ["reference/formal-catalog.json drifted from formal/CLAIMS.json + formal/check.py; run `python3 scripts/generate_formal_catalog.py`."]
    return []


def print_audit_checklist(version: str, date_str: str | None, bullets: list[str], regents_dir: Path | None) -> None:
    print(f"\n=== Changelog -> Docs Audit Checklist (v{version}, {date_str or 'MISSING'}) ===")
    print("Verify EVERY changelog bullet below against both cloak and regents /docs/cloak docs")
    print("and update or add helpful documentation for the version they are valid for:\n")
    for idx, bullet in enumerate(bullets, 1):
        print(f"  [{idx}] {bullet}")
    print("\nCloak repo docs targets:")
    for rel in sorted(set(CLOAK_VERSION_DOCS + CLOAK_FORMAL_COUNT_DOCS + ["docs/zcash-wallet.md", "docs/shielded-wallet-privacy-model.md", "formal/CLAIMS.json"])):
        print(f"  - {rel}")
    if regents_dir:
        docs_count = len(list((regents_dir / "platform/priv/public/docs/cloak").rglob("*.md")))
        print(f"\nRegents web targets ({regents_dir}):")
        print("  - platform/priv/public/changelog.json (/changelog/cloak)")
        print("  - platform/lib/regents_web/public_documents.ex (@cloak_docs_release)")
        print("  - platform/lib/regents_web/cloak.ex (checksums & platform metadata)")
        print(f"  - platform/priv/public/docs/cloak/**/*.md ({docs_count} pages)")
        print("  - mix test test/regents_web/cloak_hardening_test.exs test/regents_web/cloak_docs_v010_test.exs")
    else:
        print("\nTip: pass --regents-dir <path-to-regents> (or set CLOAK_REGENTS_DIR) to verify regents /changelog/cloak & /docs/cloak automatically.")


def check_gpui_desktop_readiness() -> list[str]:
    """Run GPUI 3-OS unity and offline docs checks for the 0.12.0 cross-platform Rust shell."""
    import subprocess  # noqa: PLC0415

    errors: list[str] = []
    for rel_script, extra in (
        ("scripts/gpui/check_3os_unity.py", ["--check"]),
        ("scripts/gpui/check_offline_docs.py", ["--all-platforms"]),
    ):
        script_path = ROOT / rel_script
        if not script_path.is_file():
            errors.append(f"Missing GPUI readiness script: {rel_script}")
            continue
        proc = subprocess.run(
            [sys.executable, str(script_path), *extra],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout).strip().splitlines()[:3]
            errors.append(f"{rel_script} failed: {' | '.join(detail)}")
    return errors


def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak release changelog & docs readiness gate")
    ap.add_argument("version", nargs="?", help="Optional explicit release version (e.g. 0.12.0)")
    ap.add_argument("--platform", choices=["macos", "windows", "linux", "desktop", "ci"], default="ci")
    ap.add_argument("--ci", action="store_true", help="Alias for --platform ci")
    ap.add_argument("--regents-dir", default=os.environ.get("CLOAK_REGENTS_DIR", ""), help="Optional path to regents checkout/worktree")
    ap.add_argument("--audit-checklist", action="store_true", help="Print full changelog-to-docs audit checklist")
    args = ap.parse_args()

    platform = "ci" if args.ci else args.platform
    version = load_release_version(platform, args.version)
    errors: list[str] = []

    if platform in ("macos", "desktop", "ci"):
        errors.extend(check_mac_release_notes(version))

    if platform == "desktop":
        errors.extend(check_gpui_desktop_readiness())

    date_str, bullets = parse_changelog_section(version)
    if not date_str:
        errors.append(
            f"CHANGELOG.md: missing dated release heading '## v{version} (Beta) — YYYY-MM-DD'."
        )
    elif not bullets or all(len(b) < 40 for b in bullets):
        errors.append(f"CHANGELOG.md: section v{version} must contain at least one substantive '- ' bullet.")

    errors.extend(check_cloak_docs_and_formal(version))
    errors.extend(check_capability_manifest())
    errors.extend(check_formal_catalog())

    regents_path = Path(args.regents_dir).expanduser().resolve() if args.regents_dir else None
    if regents_path:
        errors.extend(check_regents_sync(regents_path, version, platform))

    if args.audit_checklist:
        print_audit_checklist(version, date_str, bullets, regents_path)

    if errors:
        print(f"RELEASE_READINESS_FAILED (v{version}, platform={platform}):", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    scope = "cloak+regents" if regents_path else "cloak"
    print(f"RELEASE_READINESS_OK: v{version} ({platform}, {scope}, {len(bullets)} CHANGELOG bullets verified).")
    if not regents_path and platform != "ci":
        print("Reminder: sync regents /changelog/cloak + /docs/cloak and verify with --regents-dir <path> --audit-checklist.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
