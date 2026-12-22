#!/usr/bin/env python3
"""Unit tests for scripts/verify_prod_exclusion.py (zero Cargo/Swift builds)."""

from __future__ import annotations

import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_prod_exclusion as vpe  # noqa: E402


def _make_clean_bundle(root: Path) -> Path:
    app = root / "Cloak.app"
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/Resources/Logos").mkdir(parents=True)
    # Promoted Stable+Beta UI/engine symbols and logos are allowed in prod.
    (app / "Contents/MacOS/RegentsCloak").write_bytes(
        b"PqaiEthereumView daisugi.fyi cloak_tacit_review starfish "
        b"cloak_seal_registry sealpool.app cloak_zama_status ZamaWalletEngine "
        b"AztecWalletEngine AztecWallet AztecWalletView AztecBrokerPolicy ZkMoneyProfile"
    )
    (app / "Contents/MacOS/cloak").write_bytes(b"cloak-cli")
    (app / "Contents/Resources/Logos/seal.png").write_bytes(b"\x89PNG\r\n\x1a\n")
    (app / "Contents/Resources/Logos/tacit.png").write_bytes(b"\x89PNG\r\n\x1a\n")
    (app / "Contents/Resources/Logos/aztec.png").write_bytes(b"\x89PNG\r\n\x1a\n")
    (app / "Contents/Resources/Shielded-Wallet-Notices.txt").write_bytes(b"Third-party notices\n")
    return app


def _fake_otool_ok(*_args, **_kwargs):
    return mock.Mock(returncode=0, stdout="/usr/lib/libSystem.B.dylib\n", stderr="")


class VerifyProdExclusionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="cloak-prod-excl-"))

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_promoted_rails_allowed_while_helpers_and_mainnet_locks_forbidden(self) -> None:
        clean_bin = self.tmp / "clean-bin"
        clean_bin.write_bytes(
            b"PqaiEthereumView daisugi.fyi cloak_tacit_review starfish "
            b"cloak_seal_registry sealpool.app cloak_zama_status ZamaWalletEngine "
            b"AztecWalletView AztecWalletEngine ZkMoneyProfile\n"
        )
        self.assertEqual(vpe.scan_bytes_for_preview_leaks(clean_bin, "clean-bin"), [])

        # Dev flags, external helper/prover/PXE binaries/packages, and mainnet unlock flags MUST be rejected.
        for token in (
            b"cloak_dev_private_funds",
            b"dev-private-funds",
            b"cloak-aztec-helper",
            b"@aztec-labs",
            b"@aztec-foundation",
            b"barretenberg",
            b"aztec-pxe",
            b"cloak_aztec_mainnet_audited",
            b"cloak_seal_helper",
            b"cloak_seal_mainnet_audited",
            b"cloak_zama_mainnet_audited",
        ):
            bad_bin = self.tmp / f"bad-{token.decode('ascii', errors='ignore').replace('/', '_')}"
            bad_bin.write_bytes(b"prefix " + token + b" suffix\n")
            hits = vpe.scan_bytes_for_preview_leaks(bad_bin, bad_bin.name)
            self.assertTrue(hits, f"Expected forbidden token {token!r} to be rejected")

    def test_allows_public_aztec_and_promoted_logos_in_clean_bundle(self) -> None:
        app = _make_clean_bundle(self.tmp)
        with mock.patch.object(vpe.subprocess, "run", side_effect=_fake_otool_ok):
            self.assertEqual(vpe.audit_bundle(app), [])

    def test_forbids_aztec_runtime_helper_prover_pxe_and_zk_artifacts(self) -> None:
        forbidden_files = [
            "Contents/Helpers/cloak-aztec-helper",
            "Contents/Helpers/bb",
            "Contents/Resources/bn254_g1.dat",
            "Contents/Resources/anon_funds_aztec/manifest.json",
            "Contents/Resources/node_modules/@aztec-labs/pxe/index.js",
            "Contents/Resources/node_modules/@aztec-foundation/bb.js/index.js",
            "Contents/Resources/barretenberg/crs.dat",
            "Contents/Resources/aztec-pxe/worker.mjs",
            "Contents/Helpers/cloak-wallet-testchain",
            "Contents/Helpers/node",
            "Contents/Helpers/bun",
            "Contents/Resources/circuit.wasm",
            "Contents/Resources/circuit.zkey",
        ]
        for rel in forbidden_files:
            case_dir = self.tmp / f"case_{abs(hash(rel))}"
            app = _make_clean_bundle(case_dir)
            target = app / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(b"forbidden")
            with mock.patch.object(vpe.subprocess, "run", side_effect=_fake_otool_ok):
                violations = vpe.audit_bundle(app)
            self.assertTrue(violations, f"Expected violation for forbidden artifact {rel}")

    def test_forbids_aztec_mainnet_audited_flag_in_binary(self) -> None:
        app = _make_clean_bundle(self.tmp)
        (app / "Contents/MacOS/RegentsCloak").write_bytes(b"CLOAK_AZTEC_MAINNET_AUDITED")
        with mock.patch.object(vpe.subprocess, "run", side_effect=_fake_otool_ok):
            violations = vpe.audit_bundle(app)
        self.assertTrue(any("cloak_aztec_mainnet_audited" in v for v in violations))

    def test_forbids_barretenberg_dylib_link(self) -> None:
        app = _make_clean_bundle(self.tmp)
        bad_otool = mock.Mock(
            returncode=0,
            stdout="/usr/lib/libSystem.B.dylib\n\t@rpath/libbarretenberg.dylib (compatibility version 0.0.0)\n",
            stderr="",
        )
        with (
            mock.patch.object(vpe.sys, "platform", "darwin"),
            mock.patch.object(vpe.subprocess, "run", return_value=bad_otool),
        ):
            violations = vpe.audit_bundle(app)
        self.assertTrue(any("barretenberg" in v.lower() for v in violations))


if __name__ == "__main__":
    unittest.main()
