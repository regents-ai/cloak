#!/usr/bin/env python3
"""Unit tests for scripts/cut_release.py and release-pipeline invariants."""
from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cut_release as cr  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent


class CutReleaseTests(unittest.TestCase):
    def test_validate_semver_accepts_clean_and_v_prefix_rejects_bad(self) -> None:
        self.assertEqual(cr.validate_semver("0.11.2"), "0.11.2")
        self.assertEqual(cr.validate_semver("v0.12.0"), "0.12.0")
        for bad in ("0.11", "0.11.1-1277", "beta", ""):
            with self.assertRaises(ValueError):
                cr.validate_semver(bad)

    def test_select_recent_history_dmgs_orders_newest_mtime_and_excludes_current(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            hist = Path(tmp)
            names = [
                ("Regents-Cloak-0.10.5-722.dmg", 100),
                ("Regents-Cloak-0.10.8-774.dmg", 200),
                ("Regents-Cloak-0.10.10-919.dmg", 300),
                ("Regents-Cloak-0.11.0-1188.dmg", 400),
                ("Regents-Cloak-0.11.1-1277.dmg", 500),
                ("unrelated.txt", 999),
            ]
            for name, mtime in names:
                p = hist / name
                p.write_bytes(b"dmg")
                os.utime(p, (mtime, mtime))

            picked = cr.select_recent_history_dmgs(hist, exclude_tag="0.11.1-1277", limit=3)
            self.assertEqual(
                [p.name for p in picked],
                [
                    "Regents-Cloak-0.11.0-1188.dmg",
                    "Regents-Cloak-0.10.10-919.dmg",
                    "Regents-Cloak-0.10.8-774.dmg",
                ],
            )

    def test_build_release_handoff_payload_maps_stable_and_beta_feeds(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            csum = Path(tmp) / "checksums.json"
            csum.write_text(
                json.dumps(
                    {
                        "tag": "0.11.1-1277",
                        "release": "0.11.1",
                        "build": "1277",
                        "dmg_filename": "Regents-Cloak-0.11.1-1277.dmg",
                        "dmg_sha256": "a" * 64,
                        "app_binary_sha256": "b" * 64,
                        "cdhash": "c" * 40,
                        "cdhash_full": "d" * 64,
                        "team_id": "367G3Z7G3J",
                    }
                ),
                encoding="utf-8",
            )
            stable = cr.build_release_handoff_payload(csum, commit="36f9fc40", channel="stable")
            self.assertEqual(
                stable["appcastUrl"],
                "https://github.com/regents-ai/cloak/releases/latest/download/appcast.xml",
            )
            self.assertEqual(
                stable["dmgUrl"],
                "https://github.com/regents-ai/cloak/releases/download/0.11.1-1277/Regents-Cloak-0.11.1-1277.dmg",
            )
            beta = cr.build_release_handoff_payload(csum, commit="36f9fc40", channel="beta")
            self.assertEqual(
                beta["appcastUrl"],
                "https://raw.githubusercontent.com/regents-ai/cloak/main/app/beta-appcast.xml",
            )

    def test_release_scripts_enforce_notarization_lzfse_and_signed_homebrew(self) -> None:
        build_sh = (ROOT / "desktop/scripts/build_macos_dev.sh").read_text(encoding="utf-8")
        release_sh = (ROOT / "desktop/scripts/release_macos_gpui.sh").read_text(encoding="utf-8")
        homebrew_sh = (ROOT / "app/update-homebrew-tap.sh").read_text(encoding="utf-8")
        win_yml = (ROOT / ".github/workflows/windows-hyperv-boot.yml").read_text(encoding="utf-8")

        self.assertIn("CLOAK_BUILD_JOBS", (ROOT / "app/release.sh").read_text(encoding="utf-8"))
        self.assertIn('notarize "$WORK/Cloak.zip" app', release_sh)
        self.assertIn('--delta-compression "${CLOAK_DELTA_COMPRESSION:-lzfse}"', release_sh)
        self.assertIn("git -C \"$tap_dir\" commit -S", homebrew_sh)
        self.assertIn("git -C \"$tap_dir\" verify-commit HEAD", homebrew_sh)
        self.assertNotIn("gh api --method PUT", homebrew_sh)
        self.assertIn("actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830", win_yml)
        self.assertIn("cloak-guest-amd64-", win_yml)
        self.assertIn("reference/cover.json", win_yml)
        self.assertIn("reference/host/probe/**", win_yml)
        self.assertIn("reference/wrapper/**", win_yml)
        self.assertIn('notarize "$DMG" dmg', release_sh)
        self.assertIn('RUSTC_WRAPPER+x', build_sh)

    def test_sync_prebuilt_file_refreshes_stale_mtime_or_size(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "src/Image"
            dst = root / "dst/Image"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"v1-kernel")
            os.utime(src, (1000, 1000))

            self.assertTrue(cr.sync_prebuilt_file(src, dst))
            self.assertEqual(dst.read_bytes(), b"v1-kernel")
            # Unchanged file is skipped.
            self.assertFalse(cr.sync_prebuilt_file(src, dst))

            # Newer mtime with same size overwrites stale dst.
            src.write_bytes(b"v2-kernel")
            os.utime(src, (2000, 2000))
            self.assertTrue(cr.sync_prebuilt_file(src, dst))
            self.assertEqual(dst.read_bytes(), b"v2-kernel")

            # Different size even with older mtime overwrites stale dst.
            src.write_bytes(b"v3-kernel-longer")
            os.utime(src, (1500, 1500))
            self.assertTrue(cr.sync_prebuilt_file(src, dst))
            self.assertEqual(dst.read_bytes(), b"v3-kernel-longer")


if __name__ == "__main__":
    unittest.main()
