#!/usr/bin/env python3
"""Validate `cloak-desktop --bundle-probe-json` output against required helper contracts."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any


def validate_probe(
    data: Any,
    *,
    platform: str | None = None,
    channel: str | None = None,
    require_commit: str | None = None,
    require_helpers: list[str] | None = None,
    require_verified_helpers: list[str] | None = None,
) -> list[str]:
    errors: list[str] = []
    if not isinstance(data, dict):
        return ["bundle probe root must be a JSON object"]
    if platform is not None and data.get("platform") != platform:
        errors.append(f"expected platform={platform!r}, got {data.get('platform')!r}")
    if channel is not None and data.get("channel") != channel:
        errors.append(f"expected channel={channel!r}, got {data.get('channel')!r}")
    if require_commit is not None:
        identity = data.get("buildIdentity")
        if not re.fullmatch(r"[0-9a-f]{40}", require_commit):
            errors.append("expected the full Git commit ID")
        elif not isinstance(identity, dict) or identity.get("commit") != require_commit:
            errors.append("missing or unexpected build revision")
        else:
            tree = subprocess.run(
                ["git", "rev-parse", "--verify", f"{require_commit}^{{tree}}"],
                cwd=Path(__file__).resolve().parents[2], capture_output=True, text=True,
            )
            if tree.returncode or identity.get("tree") != tree.stdout.strip():
                errors.append("could not match the build tree to the requested revision")
            if identity.get("sourceState") != "clean" or identity.get("sourceVerified") is not True:
                errors.append("source was dirty, changed during compilation or could not be identified")
            if identity.get("profile") != "release" or data.get("releaseBuild") is not True:
                errors.append("expected a release-profile build")
    helpers = data.get("helpers")
    if not isinstance(helpers, list):
        errors.append("bundle probe missing 'helpers' list")
        return errors
    by_name: dict[str, dict[str, Any]] = {}
    for entry in helpers:
        if isinstance(entry, dict) and isinstance(entry.get("name"), str):
            by_name[entry["name"]] = entry
    for name in require_helpers or []:
        entry = by_name.get(name)
        if entry is None:
            errors.append(f"missing required helper entry: {name}")
        elif entry.get("discoverable") is not True:
            errors.append(f"required helper not discoverable: {name} ({entry})")
    for name in require_verified_helpers or []:
        entry = by_name.get(name)
        if entry is None:
            errors.append(f"missing required verified helper entry: {name}")
        elif entry.get("discoverable") is not True:
            errors.append(f"required verified helper not discoverable: {name} ({entry})")
        elif entry.get("manifestVerified") is not True:
            errors.append(f"required helper failed manifest verification: {name} ({entry})")
    return errors


def run_self_test() -> int:
    ok_sample = {
        "platform": "linux",
        "channel": "prod",
        "helpers": [
            {"name": "cloak-handoff", "discoverable": True, "manifestVerified": True},
            {"name": "cloak-agent", "discoverable": True, "manifestVerified": False},
        ],
    }
    assert not validate_probe(
        ok_sample,
        platform="linux",
        channel="prod",
        require_helpers=["cloak-handoff"],
        require_verified_helpers=["cloak-handoff"],
    )
    missing = {**ok_sample, "helpers": []}
    assert validate_probe(missing, require_helpers=["cloak-handoff"])
    undiscoverable = {
        **ok_sample,
        "helpers": [{"name": "cloak-handoff", "discoverable": False, "manifestVerified": False}],
    }
    assert validate_probe(undiscoverable, require_helpers=["cloak-handoff"])
    assert validate_probe(ok_sample, require_verified_helpers=["cloak-agent"])
    assert validate_probe(ok_sample, platform="windows")
    assert validate_probe(ok_sample, channel="dev")
    print("BUNDLE_PROBE_SELF_TEST_OK")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", default="-", help="Path to probe JSON or '-' for stdin")
    parser.add_argument("--platform", help="Expected OS platform (macos, windows, linux)")
    parser.add_argument("--channel", help="Expected channel (dev, prod)")
    parser.add_argument("--require-commit", help="Require a clean release build of this full Git commit, available locally")
    parser.add_argument(
        "--require-helper",
        action="append",
        default=[],
        help="Helper name that must be present and discoverable (repeatable)",
    )
    parser.add_argument(
        "--require-verified-helper",
        action="append",
        default=[],
        help="Helper name that must be discoverable and manifestVerified (repeatable)",
    )
    parser.add_argument("--self-test", action="store_true", help="Run built-in negative/positive checks")
    args = parser.parse_args()
    if args.self_test:
        return run_self_test()
    raw = sys.stdin.read() if args.input == "-" else Path(args.input).read_text(encoding="utf-8")
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        print(f"BUNDLE_PROBE_FAIL: invalid JSON: {exc}", file=sys.stderr)
        return 1
    errors = validate_probe(
        data,
        platform=args.platform,
        channel=args.channel,
        require_commit=args.require_commit,
        require_helpers=args.require_helper,
        require_verified_helpers=args.require_verified_helper,
    )
    if errors:
        for err in errors:
            print(f"BUNDLE_PROBE_FAIL: {err}", file=sys.stderr)
        return 1
    print(
        f"BUNDLE_PROBE_OK: platform={data.get('platform')} channel={data.get('channel')} "
        f"helpers={len(data.get('helpers', []))}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
