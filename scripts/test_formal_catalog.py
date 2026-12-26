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


if __name__ == "__main__":
    unittest.main()
