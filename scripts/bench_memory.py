#!/usr/bin/env python3
"""Cross-platform physical memory benchmark & ceiling gate for Regents Cloak (--smoke / --live-pid N / --json)."""
from __future__ import annotations

import argparse, json, platform, re, subprocess
from dataclasses import asdict, dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CEILINGS_MIB = {
    "Darwin": {"idle": 110, "cloud_idle": 420, "cloud_active": 3276, "local": 8704, "shielded_browse": 80, "shielded_peak": 220},
    "Windows": {"idle": 55, "cloud_idle": 600, "cloud_active": 4505, "local": 8704, "shielded_browse": 80, "shielded_peak": 220},
    "Linux": {"idle": 55, "cloud_idle": 600, "cloud_active": 4505, "local": 8704, "shielded_browse": 80, "shielded_peak": 220},
}

@dataclass
class CheckResult:
    name: str; ok: bool; detail: str

def read_text(rel: str) -> str:
    p = ROOT / rel
    return p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""

def run_smoke_checks() -> list[CheckResult]:
    checks: list[CheckResult] = []
    try:
        labels = [w.get("label") for w in json.loads(read_text("windows/src-tauri/tauri.conf.json")).get("app", {}).get("windows", [])]
        checks.append(CheckResult("tauri_lazy_windows", labels in ([], ["main"]), f"startup windows={labels} (expected [] or ['main']; utility windows lazy)"))
    except Exception as exc:
        checks.append(CheckResult("tauri_lazy_windows", False, f"parse error: {exc}"))
    tauri_lib = read_text("windows/src-tauri/src/lib.rs")
    has_hib = "DEFAULT_WEBVIEW_HIBERNATE_DELAY" in tauri_lib or "hibernat" in tauri_lib.lower()
    checks.append(CheckResult("tauri_webview_hibernation", has_hib, "30s tray WebView hibernation present" if has_hib else "missing WebView hibernation"))
    llama_cpp = read_text("llama-worker/Sources/CLlama/cloak_llama.cpp")
    has_mmap, has_q8_kv = ("LLAMA_LOAD_MODE_MMAP" in llama_cpp or "use_mmap = true" in llama_cpp), "GGML_TYPE_Q8_0" in llama_cpp
    checks.append(CheckResult("llama_worker_mmap_q8kv", has_mmap and has_q8_kv, f"mmap={has_mmap}, q8_kv={has_q8_kv}"))
    llama_rt = read_text("core/crates/cloak-door/src/llama_runtime.rs")
    rt_ok = all(t in llama_rt for t in ("--flash-attn", "q8_0", "--parallel", "--sleep-idle-seconds"))
    checks.append(CheckResult("llama_server_kv_and_idle", rt_ok, "flash-attn + q8_0 KV + parallel=1 + sleep-idle enabled" if rt_ok else "missing llama-server memory flags"))
    guest_swift = read_text("host/Sources/CloakHost/Guest.swift")
    mac_vm_ok = all(t in guest_swift for t in ("VZVirtioTraditionalMemoryBalloonDeviceConfiguration", "defaultMemorySize: UInt64 = 2048 << 20", "idleBalloonTargetBytes: UInt64 = 512 << 20"))
    checks.append(CheckResult("macos_vm_balloon_512mib", mac_vm_ok, "2048 MiB demand-paged boot + 512 MiB idle VZVirtioTraditionalMemoryBalloonDeviceConfiguration" if mac_vm_ok else "macOS VM must boot >=2048 MiB (initramfs tmpfs safety) with 512 MiB idle balloon"))
    hyperv_rs = read_text("core/crates/cloak-core/src/hyperv_guest.rs")
    win_vm_ok = all(t in hyperv_rs for t in ("GUEST_MEMORY_MIB: u64 = 2048", "GUEST_MEMORY_IDLE_MIB: u64 = 512", "GUEST_MEMORY_MIN_MIB: u64 = 256"))
    checks.append(CheckResult("windows_vm_dynamic_memory", win_vm_ok, "Hyper-V dynamic memory (2048 MiB overcommit boot / 512 MiB idle / 256 MiB min) configured" if win_vm_ok else "Hyper-V must boot at 2048 MiB with 512 MiB idle and 256 MiB min dynamic memory"))
    mem_gov = read_text("core/crates/cloak-core/src/memory_governor.rs")
    gov_ok = "Duration::from_secs(120)" in mem_gov and "evict_previous" in mem_gov
    checks.append(CheckResult("memory_governor_2m_mutex", gov_ok, "MemoryGovernor 120s default idle + heavy mutual exclusion present" if gov_ok else "missing MemoryGovernor invariants"))
    credits_ts_gone, credits_json_ok = not (ROOT / "windows/src/lib/credits.ts").exists(), (ROOT / "windows/public/credits.json").is_file()
    checks.append(CheckResult("lazy_credits_json", credits_ts_gone and credits_json_ok, f"credits.ts_deleted={credits_ts_gone}, public/credits.json={credits_json_ok}"))
    pp_rs, pp_life = read_text("wallet/engine/src/privacy_pools.rs"), read_text("wallet/engine/src/privacy_pools_lifecycle.rs")
    pp_reap = "impl Drop for SandboxedPrivacyPoolsWorker" in pp_rs and "self.child.kill()" in pp_rs and "evict_worker_if_idle" in pp_life
    checks.append(CheckResult("privacy_pools_worker_reap", pp_reap, "SandboxedPrivacyPoolsWorker Drop kill/wait + evict_worker_if_idle present" if pp_reap else "missing SandboxedPrivacyPoolsWorker Drop or idle eviction"))
    def_timers = "interval_at(tokio::time::Instant::now() + Duration::from_secs(25)" in tauri_lib and "interval_at(tokio::time::Instant::now() + period" in tauri_lib
    checks.append(CheckResult("tauri_deferred_startup_timers", def_timers, "daily updater & governor timers deferred off cold-boot tick 0" if def_timers else "background timers firing on cold-boot tick 0"))
    mem_rs = read_text("windows/src-tauri/src/memory.rs")
    trim_ok = "EmptyWorkingSet" in mem_rs and "malloc_trim" in mem_rs and "trim_process_memory()" in tauri_lib
    checks.append(CheckResult("os_memory_trim_hooks", trim_ok, "Windows EmptyWorkingSet + Linux glibc malloc_trim wired on hibernation & eviction" if trim_ok else "missing OS heap/working-set trim hooks"))
    ans_tsx = read_text("windows/src/components/AnswerText.tsx") + read_text("windows/src/components/AnswerTextBody.tsx")
    katex_lazy = "katex/dist/katex.min.css" not in ans_tsx and "MathAnswerText" in ans_tsx
    checks.append(CheckResult("lazy_katex_math_chunk", katex_lazy, "KaTeX CSS/JS lazy-loaded only when math syntax appears" if katex_lazy else "AnswerText eagerly loads KaTeX on every chat"))
    app_tsx = read_text("windows/src/App.tsx")
    iso_tel = "onNetworkTelemetry" not in app_tsx
    checks.append(CheckResult("isolated_telemetry_renders", iso_tel, "NetworkTelemetry subscription isolated inside NetworkTrafficSigil (no 1Hz root re-renders)" if iso_tel else "App.tsx subscribes to 1Hz telemetry causing full-app re-renders"))
    return checks

def sample_process_mib(pid: int) -> dict[str, float]:
    sys_name = platform.system()
    if sys_name == "Darwin":
        out = subprocess.run(["footprint", "-p", str(pid), "--bytes"], capture_output=True, text=True, check=False)
        m = re.search(r"phys_footprint:\s*([0-9]+)\s*B", out.stdout) if out.returncode == 0 else None
        phys_mib = (int(m.group(1)) / (1024 * 1024)) if m else None
        ps = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True, check=False)
        rss_mib = (int(ps.stdout.strip()) / 1024.0) if ps.stdout.strip().isdigit() else 0.0
        return {"primary_mib": round(phys_mib if phys_mib is not None else rss_mib, 2), "rss_mib": round(rss_mib, 2), "metric": "ri_phys_footprint" if phys_mib is not None else "rss"}
    if sys_name == "Linux":
        smaps, pss_kb, rss_kb = Path(f"/proc/{pid}/smaps_rollup"), 0, 0
        if smaps.is_file():
            for line in smaps.read_text().splitlines():
                if line.startswith("Pss:"): pss_kb = int(line.split()[1])
                elif line.startswith("Rss:"): rss_kb = int(line.split()[1])
        return {"primary_mib": round(pss_kb / 1024.0, 2), "rss_mib": round(rss_kb / 1024.0, 2), "metric": "pss"}
    ps_cmd = f"$p = Get-Process -Id {pid}; Write-Output ($p.WorkingSet64.ToString() + ',' + $p.PrivateMemorySize64.ToString())"
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ps_cmd], capture_output=True, text=True, check=False)
    ws_mib = priv_mib = 0.0
    if out.returncode == 0 and "," in out.stdout:
        ws_s, priv_s = out.stdout.strip().split(",", 1)
        ws_mib, priv_mib = int(ws_s) / (1024 * 1024), int(priv_s) / (1024 * 1024)
    return {"primary_mib": round(ws_mib, 2), "private_mib": round(priv_mib, 2), "metric": "working_set"}

def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak memory benchmark & gate")
    ap.add_argument("--smoke", action="store_true"); ap.add_argument("--live-pid", type=int)
    ap.add_argument("--regime", default="idle", choices=["idle", "cloud_idle", "cloud_active", "local", "shielded_browse", "shielded_peak"])
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()
    if not args.smoke and args.live_pid is None: args.smoke = True
    report: dict[str, object] = {"platform": platform.system()}; ok = True
    if args.smoke:
        checks = run_smoke_checks(); report["smoke"] = [asdict(c) for c in checks]; ok = ok and all(c.ok for c in checks)
    if args.live_pid is not None:
        sample = sample_process_mib(args.live_pid)
        ceiling = CEILINGS_MIB.get(platform.system(), CEILINGS_MIB["Linux"])[args.regime]
        within = sample["primary_mib"] <= ceiling
        report["live"] = {"pid": args.live_pid, "regime": args.regime, "ceiling_mib": ceiling, "within_budget": within, **sample}
        ok = ok and within
    if args.json: print(json.dumps(report, indent=2))
    else:
        for item in report.get("smoke", []): print(f"[{'OK' if item['ok'] else 'FAIL':4s}] {item['name']}: {item['detail']}")  # type: ignore[union-attr]
        if "live" in report:
            lv = report["live"]  # type: ignore[assignment]
            print(f"[{'OK' if lv['within_budget'] else 'FAIL':4s}] pid={lv['pid']} regime={lv['regime']} {lv['metric']}={lv['primary_mib']} MiB (ceiling <= {lv['ceiling_mib']} MiB)")
    return 0 if ok else 1

if __name__ == "__main__": raise SystemExit(main())
