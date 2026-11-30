"""Run all Regents Cloak TLA+ models and trace conformance suites via Everystate.

Checks the three safety domains required by AGENTS.md (money, sandbox/mode
isolation, and fail-closed proof before sending):
  1. ModeIsolation        — turn-1 mode lock + zero Local Access leakage to cloud
  2. CloakDoorFailClosed  — Secret Tripwire, Neural PII fail-closed, Rewriter REF04, tool-arg aliases
  3. ZkApiExpiryGuard     — single-deposit escrow + gas-checked idle auto-withdraw
  4. TempoChannel         — Boundless/Tempo cooperative close vs 15-min unilateral grace
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
MODELS = HERE / "models"
CONFORMANCE = HERE / "conformance"
EVERYSTATE = HERE / "node_modules" / ".bin" / "everystate"

MODEL_CHECKS = [
    ("ModeIsolation", "ModeIsolation", 0, "ok", None),
    ("ModeIsolation", "ModeIsolationUnsafeLeak", 12, "invariant", "NoLocalAccessToCloud"),
    ("ModeIsolation", "ModeIsolationUnsafeSwitch", 12, "invariant", "ModeLockedAfterFirstTurn"),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", 0, "ok", None),
    ("CloakDoorFailClosed", "CloakDoorUnsafeFallback", 12, "invariant", "NoRawFallbackOnRewriterError"),
    ("CloakDoorFailClosed", "CloakDoorUnsafeNeuralPii", 12, "invariant", "NeuralPiiFailClosed"),
    ("CloakDoorFailClosed", "CloakDoorUnsafeToolAlias", 12, "invariant", "NoAliasRestoreInToolArgs"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", 0, "ok", None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeGas", 12, "invariant", "NoGasShortfallFreeze"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeBusy", 12, "invariant", "NoWithdrawWhileTurnActive"),
    ("TempoChannel", "TempoChannel", 0, "ok", None),
    ("TempoChannel", "TempoChannelUnsafeGrace", 12, "invariant", "GracePeriodRespected"),
    ("TempoChannel", "TempoChannelUnsafeSpend", 12, "invariant", "NoSpendAfterClose"),
]

CONFORM_CHECKS = [
    ("ModeIsolation", "ModeIsolation", "mode-isolation-valid.jsonl", 0, None),
    ("ModeIsolation", "ModeIsolation", "mode-isolation-leak.jsonl", 20, None),
    ("ModeIsolation", "ModeIsolationUnsafeLeak", "mode-isolation-leak.jsonl", 12, "NoLocalAccessToCloud"),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", "cloakdoor-failclosed-valid.jsonl", 0, None),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", "cloakdoor-fallback-bug.jsonl", 20, None),
    ("CloakDoorFailClosed", "CloakDoorUnsafeFallback", "cloakdoor-fallback-bug.jsonl", 12, "NoRawFallbackOnRewriterError"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", "zkapi-expiry-valid.jsonl", 0, None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", "zkapi-expiry-gas-bug.jsonl", 20, None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeGas", "zkapi-expiry-gas-bug.jsonl", 12, "NoGasShortfallFreeze"),
    ("TempoChannel", "TempoChannel", "tempo-channel-valid.jsonl", 0, None),
    ("TempoChannel", "TempoChannel", "tempo-channel-early-bug.jsonl", 20, None),
    ("TempoChannel", "TempoChannelUnsafeGrace", "tempo-channel-early-bug.jsonl", 12, "GracePeriodRespected"),
]


def resolve_everystate() -> Path:
    env_bin = os.environ.get("EVERYSTATE_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    if EVERYSTATE.is_file():
        return EVERYSTATE
    raise SystemExit(
        f"everystate binary not found at {EVERYSTATE}; run `npm ci --ignore-scripts` in {HERE}"
    )


def run_json(cmd: list[str], cwd: Path) -> tuple[int, dict, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    dt = time.perf_counter() - t0
    lines = [ln for ln in (proc.stdout + "\n" + proc.stderr).splitlines() if ln.strip()]
    if not lines:
        raise RuntimeError(f"everystate returned no output (exit {proc.returncode}): {cmd}")
    return proc.returncode, json.loads(lines[-1]), dt


def main() -> int:
    bin_path = resolve_everystate()
    failures: list[str] = []

    print("Regents Cloak — Everystate TLA+ model checking (13 configs across 4 state machines)")
    for spec, cfg, wanted_exit, wanted_status, wanted_prop in MODEL_CHECKS:
        code, res, dt = run_json(
            [str(bin_path), "-json", "-workers", "1", "-config", f"{cfg}.cfg", f"{spec}.tla"],
            cwd=MODELS,
        )
        broken = res.get("name", "-") if res.get("status") != "ok" else "-"
        print(
            f"  {cfg:<30} exit={code:<2} status={res.get('status'):<10} "
            f"broken={broken:<29} distinct={res.get('distinct', '-'):<4} {dt:.3f}s"
        )
        if code != wanted_exit or res.get("status") != wanted_status:
            failures.append(f"{cfg}: expected {wanted_status} ({wanted_exit}), got {res} ({code})")
        if wanted_prop and res.get("name") != wanted_prop:
            failures.append(f"{cfg}: expected invariant {wanted_prop}, got {res.get('name')}")

    print("\nRegents Cloak — Everystate trace conformance (12 checks across 8 fixtures)")
    for spec, cfg, fname, wanted_exit, wanted_prop in CONFORM_CHECKS:
        code, res, dt = run_json(
            [
                str(bin_path),
                "conform",
                "-json",
                "-trace",
                str(CONFORMANCE / fname),
                "-config",
                str(MODELS / f"{cfg}.cfg"),
                str(MODELS / f"{spec}.tla"),
            ],
            cwd=HERE,
        )
        print(
            f"  {fname:<34} cfg={cfg:<26} exit={code:<2} status={res.get('status'):<10} "
            f"line={res.get('line', '-')} {dt:.3f}s"
        )
        if code != wanted_exit:
            failures.append(f"{fname} ({cfg}): expected exit {wanted_exit}, got {code}: {res}")
        if wanted_prop and res.get("name") != wanted_prop:
            failures.append(f"{fname} ({cfg}): expected invariant {wanted_prop}, got {res.get('name')}")

    if failures:
        print("\nFAILURES:", file=sys.stderr)
        for item in failures:
            print(f"  - {item}", file=sys.stderr)
        return 1
    print("\nEVERYSTATE_CLOAK_FORMAL_PASSED")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
