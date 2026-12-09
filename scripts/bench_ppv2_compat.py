#!/usr/bin/env python3
"""Reproducible CPU & Colab compatibility benchmark for macOS Cloak x 0xbow PPv2."""
from __future__ import annotations
import argparse, json, os, platform, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKER_DIR, WALLET_DIR = ROOT / "wallet/privacy-pools-worker", ROOT / "wallet"


def cmd_out(cmd: list[str], cwd: Path | None = None) -> str | None:
    try:
        return subprocess.check_output(cmd, cwd=cwd, text=True, stderr=subprocess.DEVNULL).strip()
    except Exception:
        return None


def hardware_metadata() -> dict:
    sys_name = platform.system()
    cpu = (cmd_out(["sysctl", "-n", "machdep.cpu.brand_string"]) if sys_name == "Darwin" else None) or platform.processor() or platform.machine()
    ram = int(cmd_out(["sysctl", "-n", "hw.memsize"]) or 0) or None if sys_name == "Darwin" else None
    if ram is None and Path("/proc/meminfo").is_file():
        for ln in Path("/proc/meminfo").read_text(encoding="utf-8", errors="ignore").splitlines():
            if ln.startswith("MemTotal:"):
                ram = int(ln.split()[1]) * 1024
                break
    gpu_q = cmd_out(["nvidia-smi", "--query-gpu=name,memory.total,driver_version", "--format=csv,noheader"]) if shutil.which("nvidia-smi") else None
    return {
        "os": sys_name, "osRelease": platform.release(), "arch": platform.machine(), "cpu": cpu,
        "logicalCores": os.cpu_count() or 1, "ramBytes": ram, "pythonVersion": sys.version.split()[0],
        "gpu": {"available": bool(gpu_q), "device": gpu_q, "cudaVersion": os.environ.get("CUDA_VERSION") if gpu_q else None},
    }


def run_track1_ppv2_baseline(runs: int) -> dict:
    node = shutil.which("node")
    if not node:
        return {"status": "skipped", "reason": "node not found on PATH"}
    script = r"""
import { performance } from "node:perf_hooks";
import * as adapter from "./src/adapter.mjs";
import { privateKeyToAccount } from "viem/accounts";
import { bigintToHex, PoseidonHashService, COMMITMENT_LEAF_TAG } from "@0xbow/privacy-pools-v2-sdk";
const RUNS = Number(process.env.BENCH_RUNS || 5);
const sA = privateKeyToAccount("0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80");
const rA = privateKeyToAccount("0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d");
const derive = async (a) => { const p = adapter.buildReferenceSecretDerivationPayload(a.address); return adapter.deriveAccountFromSignature({ signature: await a.signTypedData(p), signerAddress: a.address, addressHash: p.addressHash }); };
const [sender, recipient] = await Promise.all([derive(sA), derive(rA)]);
const args = { volatileKeys: sender.volatileKeys, ownerAddress: sA.address, tokenId: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", inputValueHex: bigintToHex(10n**18n), output0ValueHex: bigintToHex(4n*10n**17n), output1ValueHex: bigintToHex(6n*10n**17n), amountOutHex: "0x0", inputLabelHex: "0x123456789abcdef0", inputNoteSecretHex: "0x"+"11".repeat(32), output0NoteSecretHex: "0x"+"22".repeat(32), output1NoteSecretHex: "0x"+"33".repeat(32), recipientAddress: rA.address, recipientViewingPublicKey: recipient.volatileKeys.viewingPublicKey, processorAddress: "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461", transactParamsDataHex: "0x", isWithdraw: false, createdAtTimestampHex: "0x67570000" };
const tC = performance.now(); const coldRes = await adapter.validateAndBuild1x2CompatibilityWitness(args); const coldMs = performance.now() - tC;
const warm = []; for (let i = 0; i < RUNS; i++) { const t0 = performance.now(); await adapter.validateAndBuild1x2CompatibilityWitness(args); warm.push(Number((performance.now() - t0).toFixed(3))); }
const h = new PoseidonHashService(); await h.initialize();
const leaf = h.hash([COMMITMENT_LEAF_TAG, coldRes.outputs[1].commitmentHex, "0x67570010"]);
const rest = []; for (let i = 0; i < RUNS; i++) { const t0 = performance.now(); await adapter.recoverRecipientNoteFromNoteData({ volatileKeys: recipient.volatileKeys, recipientAddress: rA.address, noteData: coldRes.noteData[1], stateLeavesHex: [coldRes.input.stateLeafHex, leaf], aspLeavesHex: [coldRes.input.labelHashHex], createdAtTimestampHex: "0x67570010" }); rest.push(Number((performance.now() - t0).toFixed(3))); }
console.log(JSON.stringify({ status: "measured", sdkPackage: "@0xbow/privacy-pools-v2-sdk@1.1.0", nodeVersion: process.version, workload: "ppv2-1x2-native-eth-witness-and-note-encryption-no-groth16", measurementScope: "Component baseline: SDK Poseidon/Merkle witness preparation + X25519 note encryption + recipient restore; Groth16 proof generation is NOT measured here.", hidingMode: "groth16_bn254_classical (witness + X25519 note encryption only; no Groth16 proof run)", groth16ProofExecuted: false, runs: RUNS, coldWitnessPrepMs: Number(coldMs.toFixed(3)), warmWitnessPrepRunsMs: warm, recipientRestoreRunsMs: rest, maxRssBytes: process.resourceUsage().maxRSS * 1024, sampledRssBytes: process.memoryUsage.rss(), noteDataCiphertextBytes: coldRes.noteData.map((nd) => (nd.data.length - 2) / 2) }));
"""
    proc = subprocess.run([node, "--input-type=module", "-e", script], cwd=WORKER_DIR, capture_output=True, text=True, env={**os.environ, "BENCH_RUNS": str(runs)})
    if proc.returncode != 0:
        return {"status": "failed", "error": proc.stderr.strip() or proc.stdout.strip()}
    data = json.loads(proc.stdout.strip().splitlines()[-1])
    data["warmWitnessPrepMedianMs"] = round(statistics.median(data["warmWitnessPrepRunsMs"]), 3)
    data["recipientRestoreMedianMs"] = round(statistics.median(data["recipientRestoreRunsMs"]), 3)
    return data


def run_track2_leanpcs_candidate(runs: int) -> dict:
    with tempfile.NamedTemporaryFile(suffix=".json", delete=False) as tf:
        tmp = Path(tf.name)
    try:
        t0 = time.perf_counter()
        proc = subprocess.run(["cargo", "run", "--release", "-p", "cloak-lean-interop", "--features", "bench-harness", "--bin", "cloak-lean-bench", "--", "--runs", str(runs), "--out", str(tmp)], cwd=WALLET_DIR, capture_output=True, text=True)
        wall_s = round(time.perf_counter() - t0, 3)
        if proc.returncode != 0:
            return {"status": "failed", "wallSeconds": wall_s, "error": proc.stderr[-1500:]}
        return {
            "status": "measured", "wallSeconds": wall_s,
            "evidenceNote": "Component baselines only (NOT full PPv2 relation proving): leanPCS WHIR n=15 is EvidenceLevel::PcsOpeningVerified (NOT hiding, NOT ApplicationRelationVerified; 442 B is PCS_claim wire bytes, not full opening proof bytes); leanSPHINCS is real upstream leanVM 5e77be1c",
            "leanBenchReport": json.loads(tmp.read_text(encoding="utf-8")),
            "hashTrackDecomposition": {
                "trackA_preservePoseidonOverBn254": {
                    "stateCompatibility": "Preserves existing PPv2 commitments, LeanIMT state/keystore/ASP trees, and canonical nullifiers",
                    "dominantBottleneckHypothesis": "Unmeasured hypothesis to benchmark: non-native 254-bit prime modular multiplication inside binary-field GF(2^128) PIOP constraints vs. native BN254 R1CS",
                    "binaryFieldArithmeticNote": "Modeled in CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition: 1x2 amounts require explicit bit/carry integer constraints rather than native XOR",
                },
                "trackB_conservativeKeccak256": {
                    "stateCompatibility": "Requires new versioned note profile or new deployment (cannot preserve Poseidon commitments/nullifiers directly)",
                    "alignment": "Aligned with EF Nov 24 2026 PQAI-1 preference for Keccak-256 and native binary-field / Binius-style lookup tables",
                },
            },
        }
    finally:
        tmp.unlink(missing_ok=True)


def main() -> int:
    ap = argparse.ArgumentParser(description="Reproducible Cloak x 0xbow PPv2 compatibility benchmark")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", type=Path, default=None)
    args = ap.parse_args()
    hw = hardware_metadata()
    t1, t2 = run_track1_ppv2_baseline(args.runs), run_track2_leanpcs_candidate(args.runs)
    t3 = {
        "gpuDetected": bool(hw["gpu"]["available"]), "gpuInfo": hw["gpu"], "track2Status": t2.get("status"),
        "recommendedAction": "Profile single-payment CPU flamegraph first; evaluate Colab GPU acceleration only where measured NTT/WHIR-folding dominates end-to-end latency over non-native field emulation and host-to-device transfer.",
        "referenceKernelRepo": "https://github.com/IrreducibleOSS/binius-gpu/blob/293cd240f0f73b37fa03f3082d616dc81d8cb3e5/README.md",
        "compatibilityCaveat": "IrreducibleOSS/binius-gpu is NOT an integrated leanPCS GPU backend; any accelerator must match leanPCS GF(2^128) basis/encoding and pass CPU verification.",
    }
    payload = {
        "schema": "cloak-ppv2-compat/benchmark-report/v1", "generatedAtUnix": int(time.time()), "sourceCommitSha": cmd_out(["git", "rev-parse", "HEAD"], ROOT) or "unknown",
        "pinnedRefs": {"ppv2Monorepo": "0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493", "ppv2Sdk": "@0xbow/privacy-pools-v2-sdk@1.1.0", "leanPcsPr15": "leanEthereum/leanPCS@db77697f4c3308ff182c6b7ee11f7b525db2f937", "leanVm": "leanEthereum/leanVM@5e77be1c5fc2d4dbade2092993260b10bae593ae"},
        "hardware": hw, "track1_ppv2BaselineCpu": t1, "track2_leanPcsCandidateCpu": t2, "track3_colabGpuPilotGate": t3,
    }
    encoded = json.dumps(payload, indent=2) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(encoded, encoding="utf-8")
        print(f"Wrote {args.out}")
    else:
        print(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
