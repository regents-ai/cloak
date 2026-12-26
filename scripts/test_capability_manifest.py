#!/usr/bin/env python3
"""Unit tests for scripts/generate_capability_manifest.py."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import generate_capability_manifest as gcm  # noqa: E402


class CapabilityManifestTests(unittest.TestCase):
    def test_manifest_counts_match_provider_catalog(self) -> None:
        manifest = gcm.build_manifest()
        summary = manifest["providerSummary"]
        self.assertEqual(summary["localRouteCount"], 1)
        self.assertEqual(
            summary["totalRouteDefinitions"],
            summary["localRouteCount"] + summary["cloudRouteCount"],
        )
        self.assertGreaterEqual(summary["cloudProviderGroupCount"], 15)
        self.assertLessEqual(summary["cloudProviderGroupCount"], summary["cloudRouteCount"])

    def test_enforced_requires_matching_behavioral_evidence_not_just_source_wiring(self) -> None:
        manifest = gcm.build_manifest()
        by_id = {c["id"]: c for c in manifest["capabilities"]}
        # Python bench_memory suite has live passing behavioral evidence -> enforced.
        self.assertEqual(by_id["memory_benchmark_live_gate"]["statusTier"], "enforced")
        self.assertEqual(
            by_id["memory_benchmark_live_gate"]["behavioralVerification"]["overallStatus"],
            "passed",
        )
        # Source-wired Rust+macOS capabilities MUST stay "implemented" until compiled behavioral
        # evidence for BOTH rust_core and macos is recorded for the exact live source SHA-256.
        for cap_id in (
            "authoritative_policy_hash",
            "exact_effect_approval_binding_v3",
            "universal_memory_governor",
        ):
            cap = by_id[cap_id]
            self.assertEqual(cap["platform"], "macos_and_rust_core")
            self.assertEqual(cap["sourceImplementation"], "present")
            self.assertEqual(cap["callerWiring"]["macos"], "wired")
            self.assertEqual(cap["callerWiring"]["windows"], "pending")
            self.assertEqual(cap["callerWiring"]["linux"], "pending")
            self.assertEqual(cap["statusTier"], "implemented")
            self.assertEqual(cap["behavioralVerification"]["overallStatus"], "awaiting_behavioral_verification")
            self.assertFalse(cap["releasedArtifactAvailability"]["released"])

        # Unwired contract modules remain "implemented".
        for cap_id in (
            "property_matched_route_failover",
            "tuf_signed_attestation_pin_updates",
            "bounded_observation_receipts_v2",
        ):
            self.assertEqual(by_id[cap_id]["statusTier"], "implemented")

    def test_desktop_wallet_routes_require_fresh_evidence_for_every_desktop_os(self) -> None:
        caps = {c["id"]: c for c in gcm.build_manifest(evidence_records=[])["capabilities"]}
        for name in ("shared_wallet_accounts", "shared_wallet_agent_access", "starfish_native_wallet"):
            with self.subTest(name=name):
                cap = caps[name]
                self.assertEqual(cap["sourceImplementation"], "present")
                self.assertFalse(cap["releasedArtifactAvailability"]["released"])
                self.assertEqual(cap["statusTier"], "implemented")
                evidence = cap["behavioralVerification"]
                self.assertIn("core/crates/cloak-core/src/shared_wallet.rs", evidence["trackedFiles"])
                self.assertEqual(set(evidence["requiredPlatforms"]), {"macos", "windows", "linux"})
                for os in evidence["requiredPlatforms"]:
                    self.assertEqual(cap["callerWiring"][os], "wired")
                    self.assertNotEqual(evidence["platforms"][os]["status"], "passed")
        self.assertEqual(caps["shared_wallet_agent_access"]["defaultState"], "denied_until_owner_grant")

    def test_compute_files_sha256_normalizes_crlf_line_endings(self) -> None:
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            lf_dir = root / "lf"
            crlf_dir = root / "crlf"
            lf_dir.mkdir()
            crlf_dir.mkdir()
            (lf_dir / "sample.rs").write_bytes(b"fn main() {\n    println!(\"ok\");\n}\n")
            (crlf_dir / "sample.rs").write_bytes(b"fn main() {\r\n    println!(\"ok\");\r\n}\r\n")
            self.assertEqual(
                gcm.compute_files_sha256(["sample.rs"], root=lf_dir),
                gcm.compute_files_sha256(["sample.rs"], root=crlf_dir),
            )

    def test_missing_failed_stale_or_wrong_platform_evidence_cannot_promote(self) -> None:
        tracked = [
            "core/crates/cloak-core/src/agent_home.rs",
            "desktop/crates/cloak-desktop-service/src/service.rs",
            "desktop/crates/cloak-desktop-service/src/domains/agent_home.rs",
            "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
        ]
        live_sha = gcm.compute_files_sha256(tracked)

        # 1. Wrong/partial platform (macos passed, rust_core missing) MUST NOT promote.
        partial = [
            {
                "capabilityId": "authoritative_policy_hash",
                "platform": "macos",
                "status": "passed",
                "verifiedFiles": tracked,
                "verifiedFilesSha256": live_sha,
            }
        ]
        by_id = {c["id"]: c for c in gcm.build_manifest(evidence_records=partial)["capabilities"]}
        self.assertEqual(by_id["authoritative_policy_hash"]["statusTier"], "implemented")

        # 2. Stale file SHA MUST NOT promote.
        stale = [
            {
                "capabilityId": "authoritative_policy_hash",
                "platform": p,
                "status": "passed",
                "verifiedFiles": tracked,
                "verifiedFilesSha256": "sha256:" + "0" * 64,
            }
            for p in ("rust_core", "macos")
        ]
        by_id = {c["id"]: c for c in gcm.build_manifest(evidence_records=stale)["capabilities"]}
        self.assertEqual(by_id["authoritative_policy_hash"]["statusTier"], "implemented")
        self.assertEqual(by_id["authoritative_policy_hash"]["behavioralVerification"]["overallStatus"], "stale")

        # 3. Failed status MUST NOT promote.
        failed = [
            {
                "capabilityId": "authoritative_policy_hash",
                "platform": p,
                "status": "failed" if p == "macos" else "passed",
                "verifiedFiles": tracked,
                "verifiedFilesSha256": live_sha,
            }
            for p in ("rust_core", "macos")
        ]
        by_id = {c["id"]: c for c in gcm.build_manifest(evidence_records=failed)["capabilities"]}
        self.assertEqual(by_id["authoritative_policy_hash"]["statusTier"], "implemented")
        self.assertEqual(by_id["authoritative_policy_hash"]["behavioralVerification"]["overallStatus"], "failed")

        # 4. Exact live SHA + passing status on ALL required platforms promotes cleanly to enforced.
        passing = [
            {
                "capabilityId": "authoritative_policy_hash",
                "platform": p,
                "status": "passed",
                "verifiedFiles": tracked,
                "verifiedFilesSha256": live_sha,
                "command": "cargo test",
                "suite": "authoritative_policy_hash",
            }
            for p in ("rust_core", "macos")
        ]
        by_id = {c["id"]: c for c in gcm.build_manifest(evidence_records=passing)["capabilities"]}
        self.assertEqual(by_id["authoritative_policy_hash"]["statusTier"], "enforced")
        self.assertEqual(by_id["authoritative_policy_hash"]["behavioralVerification"]["overallStatus"], "passed")

    def test_near_orbio_and_phala_preserve_distinct_privacy_properties(self) -> None:
        manifest = gcm.build_manifest()
        routes = {r["id"]: r for r in manifest["routes"]}
        self.assertEqual(routes["near"]["plaintextAccess"], "enclaveAfterAttestedE2ee")
        self.assertEqual(routes["phala"]["plaintextAccess"], "gatewayAndServingHost")
        self.assertNotEqual(routes["near"]["plaintextAccess"], routes["phala"]["plaintextAccess"])
        self.assertEqual(routes["malibu"]["verificationStatus"], "none")

    def test_formal_summary_contains_honesty_boundary(self) -> None:
        manifest = gcm.build_manifest()
        formal = manifest["formalSummary"]
        self.assertGreaterEqual(formal["tlaModels"], 46)
        self.assertGreaterEqual(formal["tlaConfigs"], 214)
        self.assertIn("no full-implementation", formal["honestyScope"])


if __name__ == "__main__":
    unittest.main()
