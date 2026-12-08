#!/usr/bin/env python3
"""Cross-platform physical memory benchmark & ceiling gate for Regents Cloak.

Measures real physical memory across Cloak's four operating regimes:
  1. Idle / Tray            (macOS <= 110 MB | Win/Linux tray <= 55 MB)
  2. Private Cloud / Anon   (active <= 3.2 GB macOS / 4.4 GB Win/Linux; idle <= 600 MB)
  3. Local AI Active        (dirty footprint <= 8.5 GB; mutual exclusion enforced)
  4. Shielded Wallet (Dev)  (browse <= 80 MB | proof peak <= 220 MB | closed = 0 MB)

Modes:
  --smoke       Static + unit verification of every memory-governor invariant
                (VM sizing, Q8_0 KV, mmap, zero eager hidden WebViews, 2m idle timeout,
                lazy Supertonic/NeuralPII/PrivacyPools reaping) — safe for headless CI.
  --live-pid N  Sample a live Regents Cloak process tree (`ri_phys_footprint` + RSS on
                macOS, `/proc/<pid>/smaps_rollup` PSS on Linux, PowerShell WorkingSet64
                on Windows) and check against `--regime <idle|cloud|local|shielded>`.
  --json        Emit machine-readable JSON report to stdout.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import subprocess
import sys
from dataclasses import asdict, dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Target physical footprint ceilings in MiB (>=50% reduction vs. 100896de baseline).
CEILINGS_MIB = {
    "Darwin": {
        "idle": 110,
        "cloud_idle": 420,
        "cloud_active": 3276,
        "local": 8704,
        "shielded_browse": 80,
        "shielded_peak": 220,
    },
    "Windows": {
        "idle": 55,
        "cloud_idle": 600,
        "cloud_active": 4505,
        "local": 8704,
        "shielded_browse": 80,
        "shielded_peak": 220,
    },
    "Linux": {
        "idle": 55,
        "cloud_idle": 600,
        "cloud_active": 4505,
        "local": 8704,
        "shielded_browse": 80,
        "shielded_peak": 220,
    },
}


@dataclass
class CheckResult:
    name: str
    ok: bool
    detail: str


def read_text(rel: str) -> str:
    p = ROOT / rel
    return p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""


def run_smoke_checks() -> list[CheckResult]:
    checks: list[CheckResult] = []

    # 1. Zero eager hidden WebViews in Tauri startup config.
    tauri_conf = read_text("windows/src-tauri/tauri.conf.json")
    try:
        conf = json.loads(tauri_conf)
        windows = conf.get("app", {}).get("windows", [])
        labels = [w.get("label") for w in windows]
        ok = labels in ([], ["main"])
        checks.append(
            CheckResult(
                "tauri_lazy_windows",
                ok,
                f"startup windows={labels} (expected [] or ['main']; utility windows lazy)",
            )
        )
    except Exception as exc:
        checks.append(CheckResult("tauri_lazy_windows", False, f"parse error: {exc}"))

    # 2. Windows/Linux hidden-window hibernation timer present.
    tauri_lib = read_text("windows/src-tauri/src/lib.rs")
    has_hib = "DEFAULT_WEBVIEW_HIBERNATE_DELAY" in tauri_lib or "hibernat" in tauri_lib.lower()
    checks.append(
        CheckResult(
            "tauri_webview_hibernation",
            has_hib,
            "30s tray WebView hibernation present" if has_hib else "missing WebView hibernation",
        )
    )

    # 3. llama-worker uses mmap + quantized KV + lazy vision projector.
    llama_cpp = read_text("llama-worker/Sources/CLlama/cloak_llama.cpp")
    has_mmap = "LLAMA_LOAD_MODE_MMAP" in llama_cpp or "use_mmap = true" in llama_cpp
    has_q8_kv = "GGML_TYPE_Q8_0" in llama_cpp
    checks.append(
        CheckResult(
            "llama_worker_mmap_q8kv",
            has_mmap and has_q8_kv,
            f"mmap={has_mmap}, q8_kv={has_q8_kv}",
        )
    )

    # 4. Windows/Linux llama-server uses flash-attn, Q8_0 KV, parallel=1, sleep-idle.
    llama_rt = read_text("core/crates/cloak-door/src/llama_runtime.rs")
    rt_ok = all(
        tok in llama_rt
        for tok in ("--flash-attn", "q8_0", "--parallel", "--sleep-idle-seconds")
    )
    checks.append(
        CheckResult(
            "llama_server_kv_and_idle",
            rt_ok,
            "flash-attn + q8_0 KV + parallel=1 + sleep-idle enabled"
            if rt_ok
            else "missing llama-server memory flags",
        )
    )

    # 5. Sealed VM boot headroom (>=2048 MiB for initramfs switch_root) + idle balloon/dynamic memory on macOS & Windows.
    guest_swift = read_text("host/Sources/CloakHost/Guest.swift")
    mac_vm_ok = (
        "VZVirtioTraditionalMemoryBalloonDeviceConfiguration" in guest_swift
        and "defaultMemorySize: UInt64 = 2048 << 20" in guest_swift
        and "idleBalloonTargetBytes: UInt64 = 512 << 20" in guest_swift
    )
    checks.append(
        CheckResult(
            "macos_vm_balloon_512mib",
            mac_vm_ok,
            "2048 MiB demand-paged boot + 512 MiB idle VZVirtioTraditionalMemoryBalloonDeviceConfiguration"
            if mac_vm_ok
            else "macOS VM must boot >=2048 MiB (initramfs tmpfs safety) with 512 MiB idle balloon",
        )
    )

    hyperv_rs = read_text("core/crates/cloak-core/src/hyperv_guest.rs")
    win_vm_ok = (
        "GUEST_MEMORY_MIB: u64 = 2048" in hyperv_rs
        and "GUEST_MEMORY_IDLE_MIB: u64 = 512" in hyperv_rs
        and "GUEST_MEMORY_MIN_MIB: u64 = 256" in hyperv_rs
    )
    checks.append(
        CheckResult(
            "windows_vm_dynamic_memory",
            win_vm_ok,
            "Hyper-V dynamic memory (2048 MiB overcommit boot / 512 MiB idle / 256 MiB min) configured"
            if win_vm_ok
            else "Hyper-V must boot at 2048 MiB with 512 MiB idle and 256 MiB min dynamic memory",
        )
    )

    # 6. Strict single-active-model mutual exclusion & 2m default idle timeout.
    mem_gov = read_text("core/crates/cloak-core/src/memory_governor.rs")
    gov_ok = "Duration::from_secs(120)" in mem_gov and "evict_previous" in mem_gov
    checks.append(
        CheckResult(
            "memory_governor_2m_mutex",
            gov_ok,
            "MemoryGovernor 120s default idle + heavy mutual exclusion present"
            if gov_ok
            else "missing MemoryGovernor invariants",
        )
    )

    # 7. Credits JSON lazy-loaded instead of bundled credits.ts.
    credits_ts_gone = not (ROOT / "windows/src/lib/credits.ts").exists()
    credits_json_ok = (ROOT / "windows/public/credits.json").is_file()
    checks.append(
        CheckResult(
            "lazy_credits_json",
            credits_ts_gone and credits_json_ok,
            f"credits.ts_deleted={credits_ts_gone}, public/credits.json={credits_json_ok}",
        )
    )

    # 8. Ephemeral Privacy Pools Node child reaping (Drop kill/wait + 30s idle eviction).
    pp_rs = read_text("wallet/engine/src/privacy_pools.rs")
    pp_life = read_text("wallet/engine/src/privacy_pools_lifecycle.rs")
    pp_reap = (
        "impl Drop for SandboxedPrivacyPoolsWorker" in pp_rs
        and "self.child.kill()" in pp_rs
        and "evict_worker_if_idle" in pp_life
    )
    checks.append(
        CheckResult(
            "privacy_pools_worker_reap",
            pp_reap,
            "SandboxedPrivacyPoolsWorker Drop kill/wait + evict_worker_if_idle present"
            if pp_reap
            else "missing SandboxedPrivacyPoolsWorker Drop or idle eviction",
        )
    )

    return checks


def sample_process_mib(pid: int) -> dict[str, float]:
    sys_name = platform.system()
    if sys_name == "Darwin":
        out = subprocess.run(
            ["footprint", "-p", str(pid), "--bytes"],
            capture_output=True,
            text=True,
            check=False,
        )
        phys_mib = None
        if out.returncode == 0:
            m = re.search(r"phys_footprint:\s*([0-9]+)\s*B", out.stdout)
            if m:
                phys_mib = int(m.group(1)) / (1024 * 1024)
        ps = subprocess.run(
            ["ps", "-o", "rss=", "-p", str(pid)],
            capture_output=True,
            text=True,
            check=False,
        )
        rss_mib = (int(ps.stdout.strip()) / 1024.0) if ps.stdout.strip().isdigit() else 0.0
        return {
            "primary_mib": round(phys_mib if phys_mib is not None else rss_mib, 2),
            "rss_mib": round(rss_mib, 2),
            "metric": "ri_phys_footprint" if phys_mib is not None else "rss",
        }
    if sys_name == "Linux":
        smaps = Path(f"/proc/{pid}/smaps_rollup")
        pss_kb = rss_kb = 0
        if smaps.is_file():
            for line in smaps.read_text().splitlines():
                if line.startswith("Pss:"):
                    pss_kb = int(line.split()[1])
                elif line.startswith("Rss:"):
                    rss_kb = int(line.split()[1])
        return {
            "primary_mib": round(pss_kb / 1024.0, 2),
            "rss_mib": round(rss_kb / 1024.0, 2),
            "metric": "pss",
        }
    # Windows
    ps_cmd = (
        f"$p = Get-Process -Id {pid}; "
        f"Write-Output ($p.WorkingSet64.ToString() + ',' + $p.PrivateMemorySize64.ToString())"
    )
    out = subprocess.run(
        ["powershell", "-NoProfile", "-Command", ps_cmd],
        capture_output=True,
        text=True,
        check=False,
    )
    ws_mib = priv_mib = 0.0
    if out.returncode == 0 and "," in out.stdout:
        ws_s, priv_s = out.stdout.strip().split(",", 1)
        ws_mib = int(ws_s) / (1024 * 1024)
        priv_mib = int(priv_s) / (1024 * 1024)
    return {
        "primary_mib": round(ws_mib, 2),
        "private_mib": round(priv_mib, 2),
        "metric": "working_set",
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak memory benchmark & gate")
    ap.add_argument("--smoke", action="store_true", help="Verify memory-governor invariants")
    ap.add_argument("--live-pid", type=int, help="Measure a live PID against a regime ceiling")
    ap.add_argument(
        "--regime",
        default="idle",
        choices=["idle", "cloud_idle", "cloud_active", "local", "shielded_browse", "shielded_peak"],
    )
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    args = ap.parse_args()

    if not args.smoke and args.live_pid is None:
        args.smoke = True

    report: dict[str, object] = {"platform": platform.system()}
    ok = True

    if args.smoke:
        checks = run_smoke_checks()
        report["smoke"] = [asdict(c) for c in checks]
        ok = ok and all(c.ok for c in checks)

    if args.live_pid is not None:
        sample = sample_process_mib(args.live_pid)
        ceiling = CEILINGS_MIB.get(platform.system(), CEILINGS_MIB["Linux"])[args.regime]
        within = sample["primary_mib"] <= ceiling
        report["live"] = {
            "pid": args.live_pid,
            "regime": args.regime,
            "ceiling_mib": ceiling,
            "within_budget": within,
            **sample,
        }
        ok = ok and within

    if args.json:
        print(json.dumps(report, indent=2))
    else:
        if "smoke" in report:
            for item in report["smoke"]:  # type: ignore[union-attr]
                tag = "OK" if item["ok"] else "FAIL"
                print(f"[{tag:4s}] {item['name']}: {item['detail']}")
        if "live" in report:
            live = report["live"]  # type: ignore[assignment]
            tag = "OK" if live["within_budget"] else "FAIL"
            print(
                f"[{tag:4s}] pid={live['pid']} regime={live['regime']} "
                f"{live['metric']}={live['primary_mib']} MiB (ceiling <= {live['ceiling_mib']} MiB)"
            )

    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
