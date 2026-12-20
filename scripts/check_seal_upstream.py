#!/usr/bin/env python3
"""Compare Cloak's SEAL pins with one committed upstream Sepolia deployment."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parent.parent
BUILD_SCRIPT = ROOT / "scripts" / "build_seal_dev_runtime.sh"
SEAL_RS = ROOT / "core" / "crates" / "cloak-core" / "src" / "seal.rs"
PINS_JSON = ROOT / "reference" / "seal-sepolia-pins.v1.json"


def read_pinned_commit() -> str:
    text = BUILD_SCRIPT.read_text(encoding="utf-8")
    m = re.search(r'^PINNED_COMMIT="([0-9a-f]{40})"$', text, re.MULTILINE)
    if not m:
        raise RuntimeError(f"Could not find PINNED_COMMIT in {BUILD_SCRIPT}")
    return m.group(1)


def git(repo: Path, *args: str) -> str:
    result = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=True)
    return result.stdout.strip()


def upstream_json(repo: Path, head: str, filename: str) -> dict[str, Any]:
    path = f"{head}:config/sepolia/{filename}"
    try:
        return json.loads(git(repo, "show", path))
    except (subprocess.CalledProcessError, json.JSONDecodeError) as exc:
        print(f"Cannot read {path}: {exc}", file=sys.stderr)
        return {}


def rust_constants_match(pins: dict[str, Any]) -> bool:
    text = SEAL_RS.read_text(encoding="utf-8")
    pattern = r'^pub const SEPOLIA_(\w+): (?:u64|&str) = ("[^"]*"|[0-9_]+);$'
    constants = {
        name: value[1:-1] if value.startswith('"') else int(value)
        for name, value in re.findall(pattern, text, re.MULTILINE)
    }
    return (
        constants.get("CHAIN_ID") == pins["chainId"]
        and constants.get("DEPLOYMENT_BLOCK") == pins["deploymentBlock"]
        and constants.get("POOL") == pins["pool"]
        and constants.get("RFQ_ADAPTER") == pins["rfqAdapter"]
        and constants.get("DEFAULT_RPC_URL") == pins["defaultRpcUrl"]
    )


def same_hex(expected: str, *values: str | None) -> bool:
    return all(value is not None and value.lower() == expected.lower() for value in values)


def positions(rows: list[dict[str, Any]]) -> list[tuple[str, str, str, int, str]]:
    return [(p["id"].lower(), p["token"].lower(), p["symbol"], p["decimals"], p["mode"]) for p in rows]


def code_hashes(doc: dict[str, Any]) -> dict[str, str]:
    hashes = doc.get("codeHashes", {})
    normalized = {addr.lower(): value.lower() for addr, value in hashes.items()}
    if len(normalized) != len(hashes):
        raise ValueError("Duplicate address in codeHashes")
    return normalized


def compare_pins(
    pins: dict[str, Any],
    pinned: str,
    cfg: dict[str, Any],
    relayer: dict[str, Any],
    receipts: dict[str, Any],
) -> dict[str, bool]:
    pool = cfg.get("sealPool", {})
    checkpoint = cfg.get("rpcPolicy", {}).get("checkpoint", {})
    rpc_urls = [cfg.get("rpcUrl", ""), *cfg.get("rpcFallbacks", [])]
    hashes = code_hashes(pins)
    relayer_hashes = code_hashes(relayer)
    contracts = receipts.get("contracts", [])
    deployed = {c["address"].lower(): c["codeHash"].lower() for c in contracts}
    return {
        "upstreamRepo": pins["upstreamRepo"] == "Polylog-Labs/seal-mono-repo",
        "pinsCommitMatchesScript": pins["upstreamCommit"] == pinned,
        "rustConstants": rust_constants_match(pins),
        "deploymentId": pins["deploymentId"] == cfg.get("deploymentId"),
        "chainId": all(pins["chainId"] == d.get("chainId") for d in (cfg, pool, relayer, receipts)),
        "deploymentBlock": (
            pins["deploymentBlock"] == pool.get("deploymentBlock") == pool.get("fromBlock") == checkpoint.get("number")
        ),
        "checkpointHash": same_hex(pins["checkpointHash"], checkpoint.get("hash")),
        "pool": same_hex(pins["pool"], cfg.get("pool"), pool.get("pool"), relayer.get("pool"), receipts.get("pool")),
        "aavePool": same_hex(pins["aavePool"], cfg.get("aavePool"), pool.get("aavePool")),
        "intentAdapter": same_hex(pins["intentAdapter"], pool.get("intentAdapter")),
        "rfqAdapter": same_hex(pins["rfqAdapter"], pool.get("rfqAdapter")),
        "convertAdapter": same_hex(pins["convertAdapter"], pool.get("convertAdapter")),
        "defaultRpcUrl": pins["defaultRpcUrl"] == cfg.get("rpcUrl"),
        "allowedRpcHosts": all(urlsplit(url).hostname in pins["allowedRpcHosts"] for url in rpc_urls),
        "relayerUrl": pins["relayerUrl"] == cfg.get("relayerUrl"),
        "allowedRelayerHosts": urlsplit(cfg.get("relayerUrl", "")).hostname in pins["allowedRelayerHosts"],
        "positions": positions(pins["positions"]) == positions(pool.get("positions", [])),
        "codeHashes": hashes == code_hashes(cfg) == code_hashes(pool),
        "relayerCodeHashes": hashes.items() <= relayer_hashes.items(),
        "receiptsConsistent": (
            len(deployed) == len(contracts)
            and hashes.items() <= deployed.items()
            and all(deployed[addr] == relayer_hashes[addr] for addr in deployed.keys() & relayer_hashes.keys())
        ),
    }


def check_upstream(repo: Path, do_fetch: bool) -> int:
    if do_fetch:
        subprocess.run(["git", "-C", str(repo), "fetch", "origin", "--prune"], check=True)
    pinned = read_pinned_commit()
    try:
        head = git(repo, "rev-parse", "--verify", "origin/main")
    except subprocess.CalledProcessError:
        head = git(repo, "rev-parse", "--verify", "HEAD")

    cfg = upstream_json(repo, head, "testnet-config.json")
    relayer = upstream_json(repo, head, "relayer-pins.json")
    receipts = upstream_json(repo, head, "deployment-receipts.json")
    ethereum = git(repo, "ls-tree", "--name-only", head, "config/ethereum/")
    mainnet = any(path.endswith(".json") for path in ethereum.splitlines())
    try:
        pins = json.loads(PINS_JSON.read_text(encoding="utf-8"))
        checks = compare_pins(pins, pinned, cfg, relayer, receipts)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        print(f"Invalid SEAL pin data: {exc}", file=sys.stderr)
        checks = {"validPinData": False}

    commits_behind: list[str] = []
    if head != pinned:
        try:
            commits_behind = git(repo, "log", "--oneline", f"{pinned}..{head}").splitlines()
        except subprocess.CalledProcessError:
            print(f"Cannot compare history for {pinned}..{head}", file=sys.stderr)

    report = {
        "pinnedCommit": pinned,
        "upstreamHead": head,
        "upToDate": head == pinned,
        "commitsBehindCount": len(commits_behind),
        "commitsBehindSample": commits_behind[:10],
        "mainnetConfigPresent": mainnet,
        "sepoliaPinsMatch": all(checks.values()),
        "checks": checks,
    }
    print(json.dumps(report, indent=2))
    if mainnet:
        print("Upstream Ethereum mainnet configuration detected. Cloak mainnet remains disabled.", file=sys.stderr)
    if not report["sepoliaPinsMatch"]:
        print("SEAL_UPSTREAM_PIN_DRIFT_DETECTED", file=sys.stderr)
        return 2
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Check Cloak SEAL pins against Polylog-Labs/seal-mono-repo.")
    parser.add_argument("--repo", type=Path, required=True, help="Local clone of Polylog-Labs/seal-mono-repo")
    parser.add_argument("--fetch", action="store_true", help="Run git fetch origin before comparing")
    args = parser.parse_args()
    return check_upstream(args.repo, args.fetch)


if __name__ == "__main__":
    raise SystemExit(main())
