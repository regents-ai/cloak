#!/usr/bin/env python3
"""Fast, repeatable 3-OS release orchestrator for Regents Cloak.

Maintains a single persistent warm macOS release worktree (retaining warm
Rust target/ and SwiftPM .build/ release caches plus pre-staged runtime pack
inputs and Sparkle delta history DMGs) so cutting a macOS Stable release takes
~4-6 minutes instead of a cold 45-minute build, without relaxing any signing,
notarization, PROD exclusion, or release-readiness checks.

Usage:
  python3 scripts/cut_release.py preflight [version]
  python3 scripts/cut_release.py warm-sync [--warm-dir PATH] [--ref origin/main] [--dry-run]
  python3 scripts/cut_release.py build-mac [--warm-dir PATH] [--beta] [--jobs 8] [--delta-compression lzfse]
  python3 scripts/cut_release.py publish-mac [--warm-dir PATH] [--allow-unsigned-pq]
  python3 scripts/cut_release.py trigger-desktop [--ref main] [--llama-backend vulkan] [--dry-run]
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_WARM_DIR = ROOT.parent.parent / "worktrees" / "cloak" / "release-warm"
DEFAULT_MAIN_REPO = ROOT.parent.parent / "repos" / "cloak"
DEFAULT_REPO = "regents-ai/cloak"

PREBUILT_REL_PATHS = [
    "guest/build/Image",
    "guest/build/initrd.gz",
    "host/.build/tor/tor",
    "host/.build/tor/libevent-2.1.7.dylib",
    "llama-worker/.xcode/Build/Products/Release/cloak-rewriter-llama",
    "nano-worker/.build/release/cloak-worker-nano",
    "nano-worker/.build/release/nano",
    "nano-worker/.build/release/inkling-safe.json",
]


def validate_semver(version: str, *, desktop: bool = False) -> str:
    clean = version.strip().lstrip("v")
    pattern = r"[0-9]+\.[0-9]+\.[0-9]+"
    if desktop:
        pattern += r"(?:-beta\.[1-9][0-9]*)?"
    if not re.fullmatch(pattern, clean):
        expected = "X.Y.Z or X.Y.Z-beta.N" if desktop else "X.Y.Z"
        raise ValueError(f"Expected {expected} release version, got {version!r}")
    return clean


def default_max_deltas() -> int:
    raw = os.environ.get("CLOAK_MAX_DELTAS", "1").strip()
    try:
        return max(0, int(raw))
    except ValueError:
        return 1


def select_recent_history_dmgs(
    history_dir: Path,
    exclude_tag: str | None = None,
    limit: int = 1,
) -> list[Path]:
    """Return up to `limit` newest-mtime release DMGs for Sparkle delta generation."""
    if not history_dir.is_dir() or limit <= 0:
        return []
    exclude_name = f"Regents-Cloak-{exclude_tag}.dmg" if exclude_tag else None
    candidates = [
        p
        for p in history_dir.glob("Regents-Cloak-*-*.dmg")
        if p.is_file() and p.name != exclude_name
    ]
    candidates.sort(key=lambda p: (p.stat().st_mtime, p.name), reverse=True)
    return candidates[:limit]


def default_build_jobs() -> int:
    cpus = os.cpu_count() or 4
    return max(2, min(8, cpus // 2))


def find_standalone_arm64_node(explicit: str | None = None) -> Path | None:
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    env_node = os.environ.get("CLOAK_NODE_BIN")
    if env_node:
        candidates.append(Path(env_node))
    home = Path.home()
    candidates.extend(
        [
            home / ".local/bin/node",
            home / ".hermes/node/bin/node",
        ]
    )
    which_node = shutil.which("node")
    if which_node:
        candidates.append(Path(which_node))

    seen: set[Path] = set()
    for cand in candidates:
        resolved = cand.expanduser()
        if resolved in seen or not resolved.is_file():
            continue
        seen.add(resolved)
        if sys.platform != "darwin":
            return resolved
        file_out = subprocess.run(
            ["file", "-L", str(resolved)],
            capture_output=True,
            text=True,
            check=False,
        )
        otool_out = subprocess.run(
            ["otool", "-L", str(resolved)],
            capture_output=True,
            text=True,
            check=False,
        )
        if (
            file_out.returncode == 0
            and "arm64" in file_out.stdout
            and otool_out.returncode == 0
            and "/opt/homebrew" not in otool_out.stdout
            and "/usr/local" not in otool_out.stdout
        ):
            return resolved
    return None


def build_release_handoff_payload(
    checksums_path: Path,
    commit: str,
    channel: str,
    repo: str = DEFAULT_REPO,
) -> dict[str, object]:
    """Assemble machine-readable release metadata for regents.sh / tracker sync."""
    data = json.loads(checksums_path.read_text(encoding="utf-8"))
    tag = str(data["tag"])
    dmg_filename = str(data["dmg_filename"])
    return {
        "repo": repo,
        "tag": tag,
        "release": str(data["release"]),
        "build": str(data["build"]),
        "channel": channel,
        "commit": commit.strip(),
        "dmgFilename": dmg_filename,
        "dmgUrl": f"https://github.com/{repo}/releases/download/{tag}/{dmg_filename}",
        "dmgSha256": str(data["dmg_sha256"]),
        "appBinarySha256": str(data["app_binary_sha256"]),
        "cdhash": str(data["cdhash"]),
        "cdhashFull": str(data.get("cdhash_full", "")),
        "teamId": str(data["team_id"]),
        "appcastUrl": (
            f"https://github.com/{repo}/releases/latest/download/appcast.xml"
            if channel == "stable"
            else f"https://raw.githubusercontent.com/{repo}/main/app/beta-appcast.xml"
        ),
    }


def _run(
    cmd: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    dry_run: bool = False,
) -> None:
    printable = " ".join(cmd)
    where = f" (cwd={cwd})" if cwd else ""
    if dry_run:
        print(f"[dry-run]{where}: {printable}")
        return
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def cmd_preflight(args: argparse.Namespace) -> int:
    rel_json = json.loads((ROOT / "app/release.json").read_text(encoding="utf-8"))
    version = validate_semver(args.version or str(rel_json["release"]))
    usage = shutil.disk_usage(ROOT)
    free_gib = usage.free / (1024**3)
    print(f"Release version : {version}")
    print(f"Free disk on /  : {free_gib:.1f} GiB (minimum recommended: {args.min_disk_gib:.1f} GiB)")
    if free_gib < args.min_disk_gib:
        print(f"PREFLIGHT_FAILED: free disk {free_gib:.1f} GiB < {args.min_disk_gib:.1f} GiB", file=sys.stderr)
        return 1

    node_bin = find_standalone_arm64_node(args.node_bin)
    print(f"Standalone Node : {node_bin or 'NOT FOUND'}")
    if sys.platform == "darwin" and node_bin is None:
        print("PREFLIGHT_FAILED: standalone arm64 node not found (set --node-bin or CLOAK_NODE_BIN).", file=sys.stderr)
        return 1

    for script_cmd in [
        [sys.executable, "scripts/check_release_readiness.py", "--platform", "macos", version],
        [sys.executable, "scripts/check_release_readiness.py", "--platform", "windows"],
        [sys.executable, "scripts/check_release_readiness.py", "--platform", "linux"],
        [sys.executable, "scripts/check_budgets.py"],
        [sys.executable, "scripts/generate_capability_manifest.py", "--check"],
        [sys.executable, "scripts/generate_formal_catalog.py", "--check"],
    ]:
        _run(script_cmd, cwd=ROOT, dry_run=args.dry_run)

    print(f"PREFLIGHT_OK: v{version}")
    return 0


def sync_prebuilt_file(src: Path, dst: Path, *, dry_run: bool = False) -> bool:
    """Copy `src` to `dst` if missing or if `src` is newer or changed in size."""
    if not src.exists():
        return False
    needs_copy = not dst.exists()
    if not needs_copy:
        s_stat = src.stat()
        d_stat = dst.stat()
        needs_copy = s_stat.st_mtime > d_stat.st_mtime or s_stat.st_size != d_stat.st_size
    if not needs_copy:
        return False
    if dry_run:
        print(f"[dry-run]: copy2 {src} -> {dst}")
    else:
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    return True


def cmd_warm_sync(args: argparse.Namespace) -> int:
    warm_dir = Path(args.warm_dir).expanduser().resolve()
    main_repo = Path(args.main_repo).expanduser().resolve()
    ref = args.ref

    _run(["git", "-C", str(main_repo), "fetch", "origin", "main", "beta", "--prune"], dry_run=args.dry_run)
    if not warm_dir.exists():
        _run(
            ["git", "-C", str(main_repo), "worktree", "add", "--detach", str(warm_dir), ref],
            dry_run=args.dry_run,
        )
    else:
        _run(["git", "-C", str(warm_dir), "checkout", "--detach", ref], dry_run=args.dry_run)

    for rel in PREBUILT_REL_PATHS:
        sync_prebuilt_file(main_repo / rel, warm_dir / rel, dry_run=args.dry_run)

    src_history = main_repo / "app/build/release-history"
    dst_history = warm_dir / "app/build/release-history"
    recent = select_recent_history_dmgs(src_history, limit=args.max_deltas)
    if args.dry_run:
        print(f"[dry-run]: stage {len(recent)} history DMGs into {dst_history}")
    else:
        dst_history.mkdir(parents=True, exist_ok=True)
        for dmg in recent:
            target = dst_history / dmg.name
            if not target.exists():
                os.link(dmg, target)

    if not args.dry_run:
        status = subprocess.run(
            ["git", "-C", str(warm_dir), "status", "--porcelain"],
            capture_output=True,
            text=True,
            check=True,
        )
        dirty = [line for line in status.stdout.splitlines() if line.strip() and line != "?? app/.DS_Store"]
        if dirty:
            print("WARM_SYNC_FAILED: worktree has dirty tracked/unignored files:", file=sys.stderr)
            for line in dirty:
                print(f"  {line}", file=sys.stderr)
            return 1

    print(f"WARM_SYNC_OK: {warm_dir} @ {ref}")
    return 0


def cmd_build_mac(args: argparse.Namespace) -> int:
    warm_dir = Path(args.warm_dir).expanduser().resolve()
    if not args.skip_sync:
        rc = cmd_warm_sync(args)
        if rc != 0:
            return rc

    node_bin = find_standalone_arm64_node(args.node_bin)
    if node_bin is None and not args.dry_run:
        print("BUILD_MAC_FAILED: standalone arm64 node not found.", file=sys.stderr)
        return 1

    env = os.environ.copy()
    env["CLOAK_BUILD_JOBS"] = str(args.jobs)
    env["CLOAK_DELTA_COMPRESSION"] = args.delta_compression
    env["CLOAK_MAX_DELTAS"] = str(args.max_deltas)
    if node_bin is not None:
        env["CLOAK_NODE_BIN"] = str(node_bin)
        env["PATH"] = f"{node_bin.parent}:{env.get('PATH', '')}"
    if args.zcash_bin:
        env["CLOAK_ZCASH_WALLET_BIN"] = str(Path(args.zcash_bin).expanduser().resolve())
    if args.allow_unsigned_pq:
        env["CLOAK_ALLOW_UNSIGNED_PQ"] = "1"

    cmd = ["./app/release.sh"]
    if args.beta:
        cmd.append("--beta")
    _run(cmd, cwd=warm_dir, env=env, dry_run=args.dry_run)
    return 0


def cmd_publish_mac(args: argparse.Namespace) -> int:
    warm_dir = Path(args.warm_dir).expanduser().resolve()
    main_repo = Path(args.main_repo).expanduser().resolve()
    env = os.environ.copy()
    if args.allow_unsigned_pq:
        env["CLOAK_ALLOW_UNSIGNED_PQ"] = "1"

    _run(["./app/publish.sh"], cwd=warm_dir, env=env, dry_run=args.dry_run)

    out_dir = warm_dir / "app/build/release"
    if args.dry_run:
        print(f"[dry-run]: emit handoff JSON from {out_dir / 'checksums.json'}")
        return 0

    tag = (out_dir / "tag").read_text(encoding="utf-8").strip()
    commit = (out_dir / "commit").read_text(encoding="utf-8").strip()
    channel = (out_dir / "channel").read_text(encoding="utf-8").strip()
    dmg_src = out_dir / f"Regents-Cloak-{tag}.dmg"
    history_dst = main_repo / "app/build/release-history" / dmg_src.name
    if dmg_src.is_file() and not history_dst.exists():
        history_dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(dmg_src, history_dst)

    payload = build_release_handoff_payload(out_dir / "checksums.json", commit=commit, channel=channel, repo=args.repo)
    print(json.dumps(payload, indent=2))
    return 0


def load_desktop_gpui_version(root: Path = ROOT) -> str:
    cargo_toml = root / "desktop/Cargo.toml"
    in_ws_pkg = False
    for line in cargo_toml.read_text(encoding="utf-8").splitlines():
        s = line.strip()
        if s.startswith("["):
            in_ws_pkg = s == "[workspace.package]"
            continue
        if in_ws_pkg:
            m = re.match(r'^version\s*=\s*"([^"]+)"', s)
            if m:
                return validate_semver(m.group(1), desktop=True)
    raise ValueError("desktop/Cargo.toml missing [workspace.package] version")


def cmd_preflight_gpui(args: argparse.Namespace) -> int:
    version = validate_semver(args.version, desktop=True) if args.version else load_desktop_gpui_version(ROOT)
    usage = shutil.disk_usage(ROOT)
    free_gib = usage.free / (1024**3)
    print(f"GPUI release version : {version}")
    print(f"Free disk on /       : {free_gib:.1f} GiB (minimum recommended: {args.min_disk_gib:.1f} GiB)")
    if free_gib < args.min_disk_gib:
        print(f"PREFLIGHT_GPUI_FAILED: free disk {free_gib:.1f} GiB < {args.min_disk_gib:.1f} GiB", file=sys.stderr)
        return 1

    cmds = [
        [sys.executable, "scripts/check_budgets.py"],
        [sys.executable, "scripts/check_cloak_guards.py", "--no-swift"],
        [sys.executable, "scripts/gpui/check_3os_unity.py", "--check"],
        [sys.executable, "scripts/gpui/collect_inventory.py", "--check"],
        [sys.executable, "scripts/gpui/check_parity.py"],
        [sys.executable, "scripts/gpui/check_offline_docs.py", "--all-platforms"],
        [sys.executable, "scripts/bench_memory.py", "--smoke"],
        [sys.executable, "scripts/generate_capability_manifest.py", "--check"],
        [sys.executable, "scripts/generate_formal_catalog.py", "--check"],
    ]
    if not args.skip_release_notes:
        cmds.append([sys.executable, "scripts/check_release_readiness.py", "--platform", "desktop", version])
    for script_cmd in cmds:
        _run(script_cmd, cwd=ROOT, dry_run=args.dry_run)

    print(f"PREFLIGHT_GPUI_OK: v{version}")
    return 0


def cmd_trigger_gpui_3os(args: argparse.Namespace) -> int:
    _run(
        ["gh", "workflow", "run", "desktop-gpui-3os.yml", "--repo", args.repo, "--ref", args.ref],
        dry_run=args.dry_run,
    )
    return 0


def cmd_trigger_desktop(args: argparse.Namespace) -> int:
    _run(
        ["gh", "workflow", "run", "windows-hyperv-boot.yml", "--repo", args.repo, "--ref", args.ref],
        dry_run=args.dry_run,
    )
    _run(
        [
            "gh",
            "workflow",
            "run",
            "linux-release.yml",
            "--repo",
            args.repo,
            "--ref",
            args.ref,
            "-f",
            f"llama_backend={args.llama_backend}",
        ],
        dry_run=args.dry_run,
    )
    return 0


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description="Fast 3-OS release orchestrator for Regents Cloak")
    sub = ap.add_subparsers(dest="command", required=True)

    p_pre = sub.add_parser("preflight", help="Run release readiness, budget, manifest, disk, and tool checks")
    p_pre.add_argument("version", nargs="?", help="Expected release version (defaults to app/release.json)")
    p_pre.add_argument("--min-disk-gib", type=float, default=15.0)
    p_pre.add_argument("--node-bin", default=None)
    p_pre.add_argument("--dry-run", action="store_true")
    p_pre.set_defaults(func=cmd_preflight)

    p_sync = sub.add_parser("warm-sync", help="Fast-forward and stage persistent warm macOS release worktree")
    p_sync.add_argument("--warm-dir", default=str(DEFAULT_WARM_DIR))
    p_sync.add_argument("--main-repo", default=str(DEFAULT_MAIN_REPO))
    p_sync.add_argument("--ref", default="origin/main")
    p_sync.add_argument("--max-deltas", type=int, default=default_max_deltas())
    p_sync.add_argument("--dry-run", action="store_true")
    p_sync.set_defaults(func=cmd_warm_sync)

    p_build = sub.add_parser("build-mac", help="Sync warm worktree and run fast parallel-notarized macOS release.sh")
    p_build.add_argument("--warm-dir", default=str(DEFAULT_WARM_DIR))
    p_build.add_argument("--main-repo", default=str(DEFAULT_MAIN_REPO))
    p_build.add_argument("--ref", default="origin/main")
    p_build.add_argument("--beta", action="store_true")
    p_build.add_argument("--jobs", type=int, default=default_build_jobs())
    p_build.add_argument("--delta-compression", choices=["lzfse", "lzma", "bzip2", "xz"], default="lzfse")
    p_build.add_argument("--max-deltas", type=int, default=default_max_deltas())
    p_build.add_argument("--node-bin", default=None)
    p_build.add_argument("--zcash-bin", default=None)
    p_build.add_argument("--allow-unsigned-pq", action="store_true")
    p_build.add_argument("--skip-sync", action="store_true")
    p_build.add_argument("--dry-run", action="store_true")
    p_build.set_defaults(func=cmd_build_mac)

    p_pub = sub.add_parser("publish-mac", help="Publish macOS release + signed Homebrew tap and print regents.sh JSON")
    p_pub.add_argument("--warm-dir", default=str(DEFAULT_WARM_DIR))
    p_pub.add_argument("--main-repo", default=str(DEFAULT_MAIN_REPO))
    p_pub.add_argument("--repo", default=DEFAULT_REPO)
    p_pub.add_argument("--allow-unsigned-pq", action="store_true")
    p_pub.add_argument("--dry-run", action="store_true")
    p_pub.set_defaults(func=cmd_publish_mac)

    p_trig = sub.add_parser("trigger-desktop", help="Dispatch Windows Hyper-V & Linux Release Bundles workflows")
    p_trig.add_argument("--repo", default=DEFAULT_REPO)
    p_trig.add_argument("--ref", default="main")
    p_trig.add_argument("--llama-backend", choices=["vulkan", "cpu"], default="vulkan")
    p_trig.add_argument("--dry-run", action="store_true")
    p_trig.set_defaults(func=cmd_trigger_desktop)

    p_gpre = sub.add_parser("preflight-gpui", help="Run zero-Swift 0.12.0 GPUI 3-OS release preflight checks")
    p_gpre.add_argument("version", nargs="?", help="Expected GPUI release version (defaults to desktop/Cargo.toml)")
    p_gpre.add_argument("--min-disk-gib", type=float, default=15.0)
    p_gpre.add_argument("--skip-release-notes", action="store_true", help="Skip CHANGELOG/release-notes version match during pre-cutover prep")
    p_gpre.add_argument("--dry-run", action="store_true")
    p_gpre.set_defaults(func=cmd_preflight_gpui)

    p_gtrig = sub.add_parser("trigger-gpui-3os", help="Dispatch 3-OS Desktop GPUI qualification & packaging workflow")
    p_gtrig.add_argument("--repo", default=DEFAULT_REPO)
    p_gtrig.add_argument("--ref", default="feat/gpui-unified")
    p_gtrig.add_argument("--dry-run", action="store_true")
    p_gtrig.set_defaults(func=cmd_trigger_gpui_3os)

    return ap


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    raise SystemExit(main())
