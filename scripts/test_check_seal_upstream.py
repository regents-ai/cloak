#!/usr/bin/env python3
"""Exercise the SEAL checker against local Git snapshots, without a network or build."""

from __future__ import annotations

import io
import json
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from pathlib import Path
from typing import Any
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_seal_upstream as checker

CONFIG = "sepolia/testnet-config.json"
RELAYER = "sepolia/relayer-pins.json"
RECEIPTS = "sepolia/deployment-receipts.json"
OTHER_POOL = "0x" + "12" * 20
BAD_HASH = "0x" + "00" * 32


def snapshot(branch: str, files: dict[str, Any], parent: str = "") -> str:
    """Describe a complete synthetic tree for Git's fast-import protocol."""
    data = f"commit refs/heads/{branch}\ncommitter Fixture <test@example.org> 1000000000 +0000\ndata 4\ntest\n"
    if parent:
        data += f"from refs/heads/{parent}\n"
    data += "deleteall\n"
    for path, doc in files.items():
        body = json.dumps(doc)
        data += f"M 100644 inline config/{path}\ndata {len(body)}\n{body}\n"
    return data + "\n"


class SealUpstreamTests(unittest.TestCase):
    def setUp(self) -> None:
        self.pins = p = json.loads(checker.PINS_JSON.read_text(encoding="utf-8"))
        common = {"chainId": p["chainId"], "pool": p["pool"]}
        fields = ("deploymentBlock", "aavePool", "intentAdapter", "rfqAdapter", "convertAdapter", "positions")
        pool = {**common, **{key: p[key] for key in fields}}
        pool["fromBlock"] = p["deploymentBlock"]
        pool["codeHashes"] = p["codeHashes"].copy()
        checkpoint = {"number": p["deploymentBlock"], "hash": p["checkpointHash"]}
        self.cfg = {
            **common,
            "deploymentId": p["deploymentId"],
            "aavePool": p["aavePool"],
            "sealPool": pool,
            "rpcPolicy": {"checkpoint": checkpoint},
            "rpcUrl": p["defaultRpcUrl"],
            "rpcFallbacks": ["https://" + host for host in p["allowedRpcHosts"][1:]],
            "relayerUrl": p["relayerUrl"],
            "codeHashes": p["codeHashes"].copy(),
        }
        self.relayer = {**common, "codeHashes": p["codeHashes"].copy()}
        self.contracts = [{"address": k, "codeHash": v} for k, v in p["codeHashes"].items()]
        self.files = {
            CONFIG: self.cfg,
            RELAYER: self.relayer,
            RECEIPTS: {**common, "contracts": self.contracts},
        }
        self.stale = deepcopy(self.files)

    def check(self, failure: str | None = None, *, pin_old: bool = False, bare: bool = False) -> dict[str, Any]:
        with tempfile.TemporaryDirectory() as tmp:
            remote = Path(tmp) / "remote.git"
            repo = Path(tmp) / "repo"
            subprocess.run(["git", "init", "-q", "--bare", "-b", "main", remote], check=True)
            history = snapshot("stale", self.stale) + snapshot("main", self.files, "stale")
            subprocess.run(["git", "-C", remote, "fast-import", "--quiet"], input=history, text=True, check=True)
            if bare:
                repo = remote  # No origin/main. HEAD must work without a checkout.
            else:
                subprocess.run(["git", "clone", "-q", "--local", "-b", "stale", remote, repo], check=True)
                actual = json.loads((repo / "config" / CONFIG).read_text(encoding="utf-8"))
                self.assertEqual(actual, self.stale[CONFIG])
            ref = "stale" if pin_old else "main"
            pin = subprocess.check_output(["git", "-C", remote, "rev-parse", ref], text=True).strip()
            pins_file = Path(tmp) / "pins.json"
            pins_file.write_text(json.dumps({**self.pins, "upstreamCommit": pin}), encoding="utf-8")
            stdout, stderr = io.StringIO(), io.StringIO()
            with (
                patch.object(checker, "PINS_JSON", pins_file),
                patch.object(checker, "read_pinned_commit", return_value=pin),
                redirect_stdout(stdout),
                redirect_stderr(stderr),
            ):
                status = checker.check_upstream(repo, False)
            report = json.loads(stdout.getvalue())
            self.assertEqual(status, 2 if failure else 0, (report, stderr.getvalue()))
            self.assertIs(report["sepoliaPinsMatch"], failure is None)
            self.assertIs(report["upToDate"], not pin_old)
            if failure:
                self.assertIs(report["checks"][failure], False)
                self.assertIn("SEAL_UPSTREAM_PIN_DRIFT_DETECTED", stderr.getvalue())
            return report

    def test_matching_origin_wins_over_stale_checkout(self) -> None:
        self.stale[CONFIG]["pool"] = self.stale[CONFIG]["sealPool"]["pool"] = OTHER_POOL
        self.assertFalse(self.check()["mainnetConfigPresent"])

    def test_rotated_origin_cannot_hide_behind_matching_checkout(self) -> None:
        self.cfg["pool"] = self.cfg["sealPool"]["pool"] = OTHER_POOL
        report = self.check("pool", pin_old=True)
        self.assertEqual(report["commitsBehindCount"], 1)

    def test_bare_head_and_informational_mainnet_config(self) -> None:
        self.files["ethereum/mainnet-config.json"] = {}
        self.assertTrue(self.check(bare=True)["mainnetConfigPresent"])

    def test_tampered_code_hashes(self) -> None:
        for table in (self.cfg, self.cfg["sealPool"]):
            with self.subTest(nested=table is self.cfg["sealPool"]):
                hashes = table["codeHashes"]
                hashes[self.pins["pool"]] = BAD_HASH
                self.check("codeHashes")
                hashes.update(self.pins["codeHashes"])

    def test_tampered_rfq_adapter(self) -> None:
        self.cfg["sealPool"]["rfqAdapter"] = OTHER_POOL
        self.check("rfqAdapter")

    def test_unlisted_rpc_fallback(self) -> None:
        self.cfg["rpcFallbacks"].append("https://unlisted.example.org")
        self.check("allowedRpcHosts")

    def test_missing_or_extra_position(self) -> None:
        positions = self.pins["positions"]
        for changed in (positions[:-1], positions + positions[:1]):
            with self.subTest(count=len(changed)):
                self.cfg["sealPool"]["positions"] = changed
                self.check("positions")

    def test_tampered_relayer_hash(self) -> None:
        self.relayer["codeHashes"][self.pins["pool"]] = BAD_HASH
        self.check("relayerCodeHashes")

    def test_missing_relayer_file(self) -> None:
        del self.files[RELAYER]
        self.check("relayerCodeHashes")

    def test_inconsistent_receipt(self) -> None:
        self.contracts[0]["codeHash"] = BAD_HASH
        self.check("receiptsConsistent")


if __name__ == "__main__":
    unittest.main()
