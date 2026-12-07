#!/usr/bin/env python3
"""Generate WinGet 1.9 manifests for Regents Cloak from windows/beta-update.json.

Usage:
  python3 windows/scripts/generate-winget-manifest.py \
      --feed windows/beta-update.json \
      --output-dir dist/winget

Pass --check to validate the feed and print the generated manifests to stdout
without writing files. Only publish manifests to microsoft/winget-pkgs after
Authenticode signing the release installers.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

PACKAGE_ID = "Regents.Cloak"
MANIFEST_VERSION = "1.9.0"
SHA256_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$")


def load_feed(feed_path: Path) -> tuple[str, list[dict[str, str]]]:
    data = json.loads(feed_path.read_text(encoding="utf-8"))
    version = str(data.get("version", "")).strip()
    if not SEMVER_RE.match(version):
        raise ValueError(f"Invalid or missing semver version in feed: {version!r}")
    platforms = data.get("platforms")
    if not isinstance(platforms, dict) or not platforms:
        raise ValueError("Feed is missing a non-empty 'platforms' map.")

    installers: list[dict[str, str]] = []
    mapping = [
        ("windows-x86_64-nsis", "x64", "nullsoft", "user"),
        ("windows-x86_64-msi", "x64", "wix", "machine"),
        ("windows-aarch64-nsis", "arm64", "nullsoft", "user"),
        ("windows-aarch64-msi", "arm64", "wix", "machine"),
    ]
    for key, arch, installer_type, scope in mapping:
        entry = platforms.get(key)
        if not isinstance(entry, dict):
            continue
        url = str(entry.get("url", "")).strip()
        sha = str(entry.get("sha256", "")).strip()
        if not url.startswith("https://"):
            raise ValueError(f"Platform {key!r} must use an https:// URL, got {url!r}")
        if not SHA256_RE.match(sha):
            raise ValueError(f"Platform {key!r} has invalid sha256: {sha!r}")
        installers.append(
            {
                "Architecture": arch,
                "InstallerType": installer_type,
                "Scope": scope,
                "InstallerUrl": url,
                "InstallerSha256": sha.upper(),
            }
        )
    if not installers:
        raise ValueError("Feed contained no recognized Windows installer entries.")
    return version, installers


def render_manifests(version: str, installers: list[dict[str, str]]) -> dict[str, str]:
    version_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.{MANIFEST_VERSION}.schema.json\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"DefaultLocale: en-US\n"
        f"ManifestType: version\n"
        f"ManifestVersion: {MANIFEST_VERSION}\n"
    )

    installer_blocks = []
    for item in installers:
        installer_blocks.append(
            f"- Architecture: {item['Architecture']}\n"
            f"  InstallerType: {item['InstallerType']}\n"
            f"  Scope: {item['Scope']}\n"
            f"  InstallerUrl: {item['InstallerUrl']}\n"
            f"  InstallerSha256: {item['InstallerSha256']}"
        )
    installer_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.{MANIFEST_VERSION}.schema.json\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"Platform:\n"
        f"- Windows.Desktop\n"
        f"MinimumOSVersion: 10.0.19041.0\n"
        f"UpgradeBehavior: install\n"
        f"Commands:\n"
        f"- cloak\n"
        f"Installers:\n"
        + "\n".join(installer_blocks)
        + "\n"
        f"ManifestType: installer\n"
        f"ManifestVersion: {MANIFEST_VERSION}\n"
    )

    locale_yaml = (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.{MANIFEST_VERSION}.schema.json\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"PackageLocale: en-US\n"
        f"Publisher: Regents\n"
        f"PublisherUrl: https://regents.sh\n"
        f"PublisherSupportUrl: https://github.com/regents-ai/cloak/issues\n"
        f"PackageName: Regents Cloak\n"
        f"PackageUrl: https://regents.sh/cloak\n"
        f"License: MIT\n"
        f"LicenseUrl: https://github.com/regents-ai/cloak/blob/main/LICENSE\n"
        f"ShortDescription: Local-first AI privacy firewall, secret tripwire, and private cloud gateway for Windows.\n"
        f"Tags:\n"
        f"- ai\n"
        f"- privacy\n"
        f"- firewall\n"
        f"- local-llm\n"
        f"- tor\n"
        f"ManifestType: defaultLocale\n"
        f"ManifestVersion: {MANIFEST_VERSION}\n"
    )

    return {
        f"{PACKAGE_ID}.yaml": version_yaml,
        f"{PACKAGE_ID}.installer.yaml": installer_yaml,
        f"{PACKAGE_ID}.locale.en-US.yaml": locale_yaml,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--feed",
        type=Path,
        default=Path("windows/beta-update.json"),
        help="Path to windows/beta-update.json",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=None,
        help="Directory to write generated WinGet YAML manifests",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Validate the feed and render manifests without writing to disk",
    )
    args = parser.parse_args(argv)

    version, installers = load_feed(args.feed)
    manifests = render_manifests(version, installers)

    if args.check or args.output_dir is None:
        print(
            f"Validated WinGet {MANIFEST_VERSION} manifests for {PACKAGE_ID} {version} "
            f"({len(installers)} installer entries)."
        )
        return 0

    target_dir = args.output_dir / "manifests" / "r" / "Regents" / "Cloak" / version
    target_dir.mkdir(parents=True, exist_ok=True)
    for name, body in manifests.items():
        (target_dir / name).write_text(body, encoding="utf-8", newline="\n")
    print(f"Wrote {len(manifests)} WinGet manifests to {target_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
