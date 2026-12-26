#!/usr/bin/env python3
"""Drift-guard unit tests for reference/formal-catalog.json and Trust & Proofs consumers."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(Path(__file__).resolve().parent))
import generate_formal_catalog as gfc  # noqa: E402


class FormalCatalogTests(unittest.TestCase):
    def test_committed_formal_catalog_matches_authoritative_generator(self) -> None:
        self.assertTrue(gfc.CATALOG_PATH.is_file(), "reference/formal-catalog.json must exist")
        self.assertEqual(
            gfc.CATALOG_PATH.read_text(encoding="utf-8"),
            gfc.render_catalog(),
            "reference/formal-catalog.json drifted from formal/CLAIMS.json + formal/check.py; run `python3 scripts/generate_formal_catalog.py`",
        )

    def test_catalog_aggregates_match_claims_and_disk_models(self) -> None:
        claims = json.loads(gfc.CLAIMS_PATH.read_text(encoding="utf-8"))["suiteSummary"]
        cat = gfc.build_catalog()
        tla_on_disk = len(list(gfc.MODELS_DIR.glob("*.tla")))
        cfg_on_disk = len(list(gfc.MODELS_DIR.glob("*.cfg")))

        self.assertEqual(cat["tlaModelCount"], claims["tlaModelCount"])
        self.assertEqual(cat["tlaModelCount"], tla_on_disk)
        self.assertEqual(len(cat["stateMachines"]), tla_on_disk)
        self.assertEqual(cat["tlaConfigCount"], claims["tlaConfigCount"])
        self.assertEqual(cat["tlaConfigCount"], cfg_on_disk)
        self.assertEqual(sum(m["configCount"] for m in cat["stateMachines"]), cfg_on_disk)
        self.assertEqual(cat["z3EvaluatedCount"], claims["z3PolicyCheckCount"])
        self.assertEqual(cat["z3UnsupportedCount"], claims["z3UnsupportedCount"])
        self.assertEqual(sum(p["configCount"] for p in cat["containmentPolicies"]), claims["z3PolicyCheckCount"])
        self.assertEqual(cat["lean4TheoremCount"], claims["lean4TheoremCount"])
        self.assertEqual(sum(m["configCount"] for m in cat["lean4Models"]), claims["lean4TheoremCount"])

    def test_catalog_preserves_honesty_distinction_and_platform_applicability(self) -> None:
        cat = gfc.build_catalog()
        legend = cat["statusLegend"]
        self.assertEqual(set(legend.keys()), {"modeled", "checked", "implemented"})
        self.assertIn("Modeled != checked != implemented", cat["scopeDisclaimer"])
        self.assertIn("not executed inside the installed app at runtime", cat["scopeDisclaimer"])

        by_id = {m["id"]: m for m in cat["stateMachines"]}
        self.assertEqual(by_id["KeychainKeySafety"]["platforms"], ["macOS"])
        self.assertEqual(by_id["MultiWindowHudAndHibernation"]["platforms"], ["Windows", "Linux"])
        self.assertEqual(by_id["SpendLedger"]["platforms"], ["macOS", "Windows", "Linux"])
        self.assertTrue(by_id["PqFramesAccountLifecycle"]["devOnly"])
        self.assertTrue(by_id["ShieldedWalletLeanPcs"]["devOnly"])
        self.assertFalse(by_id["PrivacyPoolsV2Lifecycle"]["devOnly"])

    def test_desktop_trust_proofs_uis_do_not_hardcode_stale_formal_aggregates(self) -> None:
        tsx = (ROOT / "windows/src/components/TrustProofsDialog.tsx").read_text(encoding="utf-8")
        self.assertNotIn("44 safety models", tsx)
        self.assertNotIn("205 configurations", tsx)
        self.assertNotIn("const FORMAL_CHECKS", tsx)
        self.assertIn("formalCatalog", tsx)

        tabs_rs = (ROOT / "desktop/crates/cloak-desktop/src/spheres/settings/tabs_system.rs").read_text(encoding="utf-8")
        schema_rs = (ROOT / "desktop/crates/cloak-desktop/src/spheres/settings/schema.rs").read_text(encoding="utf-8")
        for src in (tabs_rs, schema_rs):
            self.assertNotIn("44 safety models", src)
            self.assertNotIn("205 configurations", src)
            self.assertIn("formal_verification_catalog", src)


if __name__ == "__main__":
    unittest.main()
