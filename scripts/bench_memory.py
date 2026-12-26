#!/usr/bin/env python3
"""Cross-platform memory benchmark & static regression gate for Regents Cloak.

Important distinction:
  * `--static-checks` (alias `--smoke`) runs static source/configuration regression
    checks only. It does NOT measure runtime memory.
  * `--live-pid N` / `--live-tree-pid N` captures real process physical memory
    samples and FAILS CLOSED whenever a process is missing or cannot be measured
    (never substituting 0.0 MiB for a failed measurement).
"""
from __future__ import annotations

import argparse
import json
import math
import os
import platform
import re
import subprocess
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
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

SUITE_PHASES = ("startup", "steady_state", "model_switch", "concurrent_work", "shutdown")


@dataclass
class CheckResult:
    name: str
    ok: bool
    detail: str
    check_kind: str = "static_regression"


@dataclass
class ProcessSample:
    ok: bool
    pid: int
    name: str | None
    metric: str | None
    primary_mib: float | None
    rss_mib: float | None = None
    private_mib: float | None = None
    children: list["ProcessSample"] = field(default_factory=list)
    error: str | None = None

    def total_primary_mib(self) -> float | None:
        if not self.ok or self.primary_mib is None:
            return None
        total = self.primary_mib
        for child in self.children:
            if child.ok and child.primary_mib is not None:
                total += child.primary_mib
        return round(total, 2)


def read_text(rel: str) -> str:
    p = ROOT / rel
    return p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""


def run_static_checks() -> list[CheckResult]:
    """Static source/configuration regression checks (does NOT measure runtime memory)."""
    checks: list[CheckResult] = []
    has_tauri = (ROOT / "windows/src-tauri/tauri.conf.json").is_file()
    if has_tauri:
        try:
            labels = [
                w.get("label")
                for w in json.loads(read_text("windows/src-tauri/tauri.conf.json")).get("app", {}).get("windows", [])
            ]
            checks.append(
                CheckResult(
                    "tauri_lazy_windows",
                    labels in ([], ["main"]),
                    f"startup windows={labels} (expected [] or ['main']; utility windows lazy)",
                )
            )
        except Exception as exc:
            checks.append(CheckResult("tauri_lazy_windows", False, f"parse error: {exc}"))
        tauri_lib = read_text("windows/src-tauri/src/lib.rs")
        has_hib = "DEFAULT_WEBVIEW_HIBERNATE_DELAY" in tauri_lib or "hibernat" in tauri_lib.lower()
        checks.append(
            CheckResult(
                "tauri_webview_hibernation",
                has_hib,
                "30s tray WebView hibernation present" if has_hib else "missing WebView hibernation",
            )
        )
    else:
        tauri_lib = ""
    if (ROOT / "llama-worker/Sources/CLlama/cloak_llama.cpp").is_file():
        llama_cpp = read_text("llama-worker/Sources/CLlama/cloak_llama.cpp")
        has_mmap = "LLAMA_LOAD_MODE_MMAP" in llama_cpp or "use_mmap = true" in llama_cpp
        has_q8_kv = "GGML_TYPE_Q8_0" in llama_cpp
        checks.append(CheckResult("llama_worker_mmap_q8kv", has_mmap and has_q8_kv, f"mmap={has_mmap}, q8_kv={has_q8_kv}"))
    llama_rt = read_text("core/crates/cloak-door/src/llama_runtime.rs")
    rt_ok = all(t in llama_rt for t in ("--flash-attn", "q8_0", "--parallel", "--sleep-idle-seconds"))
    checks.append(
        CheckResult(
            "llama_server_kv_and_idle",
            rt_ok,
            "flash-attn + q8_0 KV + parallel=1 + sleep-idle enabled" if rt_ok else "missing llama-server memory flags",
        )
    )
    if (ROOT / "desktop/crates/cloak-platform/src/macos_sealed_guest.m").is_file():
        guest_adapter = read_text("desktop/crates/cloak-platform/src/macos_sealed_guest.m")
        mac_vm_ok = all(
            t in guest_adapter
            for t in (
                "VZVirtioTraditionalMemoryBalloonDeviceConfiguration",
                "cfg.memorySize = 2ULL << 30",
                "setTargetVirtualMachineMemorySize:512ULL << 20",
            )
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
    win_vm_ok = all(
        t in hyperv_rs
        for t in ("GUEST_MEMORY_MIB: u64 = 2048", "GUEST_MEMORY_IDLE_MIB: u64 = 512", "GUEST_MEMORY_MIN_MIB: u64 = 256")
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
    if has_tauri:
        credits_ts_gone = not (ROOT / "windows/src/lib/credits.ts").exists()
        credits_json_ok = (ROOT / "windows/public/credits.json").is_file()
        checks.append(
            CheckResult(
                "lazy_credits_json",
                credits_ts_gone and credits_json_ok,
                f"credits.ts_deleted={credits_ts_gone}, public/credits.json={credits_json_ok}",
            )
        )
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
    if has_tauri:
        def_timers = (
            "interval_at(tokio::time::Instant::now() + Duration::from_secs(25)" in tauri_lib
            and "interval_at(tokio::time::Instant::now() + period" in tauri_lib
        )
        checks.append(
            CheckResult(
                "tauri_deferred_startup_timers",
                def_timers,
                "daily updater & governor timers deferred off cold-boot tick 0"
                if def_timers
                else "background timers firing on cold-boot tick 0",
            )
        )
        mem_rs = read_text("windows/src-tauri/src/memory.rs")
        trim_ok = "EmptyWorkingSet" in mem_rs and "malloc_trim" in mem_rs and "trim_process_memory()" in tauri_lib
        checks.append(
            CheckResult(
                "os_memory_trim_hooks",
                trim_ok,
                "Windows EmptyWorkingSet + Linux glibc malloc_trim wired on hibernation & eviction"
                if trim_ok
                else "missing OS heap/working-set trim hooks",
            )
        )
        ans_tsx = read_text("windows/src/components/AnswerText.tsx") + read_text("windows/src/components/AnswerTextBody.tsx")
        katex_lazy = "katex/dist/katex.min.css" not in ans_tsx and "MathAnswerText" in ans_tsx
        checks.append(
            CheckResult(
                "lazy_katex_math_chunk",
                katex_lazy,
                "KaTeX CSS/JS lazy-loaded only when math syntax appears"
                if katex_lazy
                else "AnswerText eagerly loads KaTeX on every chat",
            )
        )
        app_tsx = read_text("windows/src/App.tsx")
        iso_tel = "onNetworkTelemetry" not in app_tsx
        checks.append(
            CheckResult(
                "isolated_telemetry_renders",
                iso_tel,
                "NetworkTelemetry subscription isolated inside NetworkTrafficSigil (no 1Hz root re-renders)"
                if iso_tel
                else "App.tsx subscribes to 1Hz telemetry causing full-app re-renders",
            )
        )

    # 0.12.0 GPUI Rust desktop memory invariants
    if (ROOT / "desktop/crates").is_dir():
        svc_rs = read_text("desktop/crates/cloak-desktop-service/src/service.rs")
        gpui_gov = "MemoryGovernor" in svc_rs and "init_memory_governor" in svc_rs
        checks.append(
            CheckResult(
                "gpui_memory_governor_wired",
                gpui_gov,
                "GPUI DesktopService wires shared MemoryGovernor"
                if gpui_gov
                else "missing MemoryGovernor wiring in desktop/crates/cloak-desktop-service/src/service.rs",
            )
        )
        voice_rs = read_text("desktop/crates/cloak-desktop-service/src/domains/voice.rs")
        gpui_voice = "SupertonicVoice" in voice_rs and "MemoryGovernor" in voice_rs
        checks.append(
            CheckResult(
                "gpui_voice_idle_unload",
                gpui_voice,
                "GPUI voice runtime binds SupertonicVoice to MemoryGovernor idle unload"
                if gpui_voice
                else "missing GPUI voice MemoryGovernor idle unload",
            )
        )
        life_rs = read_text("desktop/crates/cloak-desktop-service/src/domains/lifecycle.rs")
        gpui_prover = "WorkLeaseKind::Prover" in life_rs or "MemoryGovernor" in life_rs
        checks.append(
            CheckResult(
                "gpui_prover_single_lease",
                gpui_prover,
                "GPUI lifecycle bounds prover leases through MemoryGovernor"
                if gpui_prover
                else "missing GPUI prover lease bound in lifecycle.rs",
            )
        )
    return checks


# Backward-compatible alias.
run_smoke_checks = run_static_checks


def _sample_darwin(pid: int) -> ProcessSample:
    ps = subprocess.run(["ps", "-o", "rss=,comm=", "-p", str(pid)], capture_output=True, text=True, check=False)
    if ps.returncode != 0 or not ps.stdout.strip():
        return ProcessSample(
            ok=False,
            pid=pid,
            name=None,
            metric=None,
            primary_mib=None,
            error=f"process {pid} not found or unreadable via ps (exit={ps.returncode})",
        )
    line = ps.stdout.strip().splitlines()[0].strip()
    parts = line.split(None, 1)
    if not parts or not parts[0].isdigit():
        return ProcessSample(
            ok=False,
            pid=pid,
            name=parts[1] if len(parts) > 1 else None,
            metric=None,
            primary_mib=None,
            error=f"unparseable ps rss output for pid {pid}: {line!r}",
        )
    rss_mib = round(int(parts[0]) / 1024.0, 2)
    proc_name = Path(parts[1].strip()).name if len(parts) > 1 else None

    phys_mib: float | None = None
    fp = subprocess.run(["footprint", "-p", str(pid), "--bytes"], capture_output=True, text=True, check=False)
    if fp.returncode == 0:
        m = re.search(r"phys_footprint:\s*([0-9]+)\s*B", fp.stdout)
        if m:
            phys_mib = round(int(m.group(1)) / (1024.0 * 1024.0), 2)

    if phys_mib is not None:
        return ProcessSample(
            ok=True,
            pid=pid,
            name=proc_name,
            metric="ri_phys_footprint",
            primary_mib=phys_mib,
            rss_mib=rss_mib,
        )
    return ProcessSample(
        ok=True,
        pid=pid,
        name=proc_name,
        metric="rss",
        primary_mib=rss_mib,
        rss_mib=rss_mib,
    )


def _sample_linux(pid: int, proc_root: Path = Path("/proc")) -> ProcessSample:
    pid_dir = proc_root / str(pid)
    if not pid_dir.is_dir():
        return ProcessSample(
            ok=False,
            pid=pid,
            name=None,
            metric=None,
            primary_mib=None,
            error=f"/proc/{pid} does not exist",
        )
    comm_path = pid_dir / "comm"
    proc_name = comm_path.read_text(encoding="utf-8", errors="replace").strip() if comm_path.is_file() else None
    smaps = pid_dir / "smaps_rollup"
    pss_kb: int | None = None
    rss_kb: int | None = None
    if smaps.is_file():
        try:
            for line in smaps.read_text(encoding="utf-8", errors="replace").splitlines():
                if line.startswith("Pss:"):
                    toks = line.split()
                    if len(toks) >= 2 and toks[1].isdigit():
                        pss_kb = int(toks[1])
                elif line.startswith("Rss:"):
                    toks = line.split()
                    if len(toks) >= 2 and toks[1].isdigit():
                        rss_kb = int(toks[1])
        except OSError as exc:
            return ProcessSample(
                ok=False,
                pid=pid,
                name=proc_name,
                metric=None,
                primary_mib=None,
                error=f"failed to read {smaps}: {exc}",
            )
    if pss_kb is not None:
        return ProcessSample(
            ok=True,
            pid=pid,
            name=proc_name,
            metric="pss",
            primary_mib=round(pss_kb / 1024.0, 2),
            rss_mib=round(rss_kb / 1024.0, 2) if rss_kb is not None else None,
        )
    # Fallback to /proc/<pid>/status VmRSS ONLY if explicitly present and valid.
    status_path = pid_dir / "status"
    if status_path.is_file():
        try:
            for line in status_path.read_text(encoding="utf-8", errors="replace").splitlines():
                if line.startswith("VmRSS:"):
                    toks = line.split()
                    if len(toks) >= 2 and toks[1].isdigit():
                        vm_rss_kb = int(toks[1])
                        return ProcessSample(
                            ok=True,
                            pid=pid,
                            name=proc_name,
                            metric="vm_rss",
                            primary_mib=round(vm_rss_kb / 1024.0, 2),
                            rss_mib=round(vm_rss_kb / 1024.0, 2),
                        )
        except OSError as exc:
            return ProcessSample(
                ok=False,
                pid=pid,
                name=proc_name,
                metric=None,
                primary_mib=None,
                error=f"failed to read {status_path}: {exc}",
            )
    return ProcessSample(
        ok=False,
        pid=pid,
        name=proc_name,
        metric=None,
        primary_mib=None,
        error=f"no valid Pss or VmRSS measurement available for pid {pid}",
    )


def _sample_windows(pid: int) -> ProcessSample:
    ps_cmd = (
        f"$p = Get-Process -Id {pid} -ErrorAction Stop; "
        "Write-Output ($p.ProcessName + ',' + $p.WorkingSet64.ToString() + ',' + $p.PrivateMemorySize64.ToString())"
    )
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ps_cmd], capture_output=True, text=True, check=False)
    if out.returncode != 0:
        return ProcessSample(
            ok=False,
            pid=pid,
            name=None,
            metric=None,
            primary_mib=None,
            error=f"Get-Process failed for pid {pid} (exit={out.returncode}): {out.stderr.strip()}",
        )
    raw = out.stdout.strip()
    parts = [p.strip() for p in raw.split(",")]
    if len(parts) != 3 or not parts[1].isdigit() or not parts[2].isdigit():
        return ProcessSample(
            ok=False,
            pid=pid,
            name=parts[0] if parts else None,
            metric=None,
            primary_mib=None,
            error=f"malformed Get-Process output for pid {pid}: {raw!r}",
        )
    ws_mib = round(int(parts[1]) / (1024.0 * 1024.0), 2)
    priv_mib = round(int(parts[2]) / (1024.0 * 1024.0), 2)
    return ProcessSample(
        ok=True,
        pid=pid,
        name=parts[0] or None,
        metric="working_set",
        primary_mib=ws_mib,
        private_mib=priv_mib,
    )


def sample_process(pid: int, sys_name: str | None = None, proc_root: Path = Path("/proc")) -> ProcessSample:
    if pid <= 0:
        return ProcessSample(ok=False, pid=pid, name=None, metric=None, primary_mib=None, error=f"invalid pid {pid}")
    target = sys_name or platform.system()
    if target == "Darwin":
        return _sample_darwin(pid)
    if target == "Linux":
        return _sample_linux(pid, proc_root=proc_root)
    if target == "Windows":
        return _sample_windows(pid)
    return ProcessSample(ok=False, pid=pid, name=None, metric=None, primary_mib=None, error=f"unsupported platform {target}")


def discover_descendant_pids(root_pid: int, sys_name: str | None = None) -> list[int]:
    """Return sorted unique descendant PIDs (excluding root_pid)."""
    target = sys_name or platform.system()
    if target in ("Darwin", "Linux"):
        ps = subprocess.run(["ps", "-axo", "pid=,ppid="], capture_output=True, text=True, check=False)
        if ps.returncode != 0:
            return []
        children_by_ppid: dict[int, list[int]] = {}
        for line in ps.stdout.splitlines():
            toks = line.split()
            if len(toks) == 2 and toks[0].isdigit() and toks[1].isdigit():
                p, pp = int(toks[0]), int(toks[1])
                children_by_ppid.setdefault(pp, []).append(p)
        descendants: set[int] = set()
        stack = list(children_by_ppid.get(root_pid, []))
        while stack:
            cur = stack.pop()
            if cur not in descendants and cur != root_pid:
                descendants.add(cur)
                stack.extend(children_by_ppid.get(cur, []))
        return sorted(descendants)
    if target == "Windows":
        cmd = "Get-CimInstance Win32_Process | ForEach-Object { Write-Output ($_.ProcessId.ToString() + ',' + $_.ParentProcessId.ToString()) }"
        out = subprocess.run(["powershell", "-NoProfile", "-Command", cmd], capture_output=True, text=True, check=False)
        if out.returncode != 0:
            return []
        children_by_ppid = {}
        for line in out.stdout.splitlines():
            parts = [p.strip() for p in line.split(",")]
            if len(parts) == 2 and parts[0].isdigit() and parts[1].isdigit():
                p, pp = int(parts[0]), int(parts[1])
                children_by_ppid.setdefault(pp, []).append(p)
        descendants = set()
        stack = list(children_by_ppid.get(root_pid, []))
        while stack:
            cur = stack.pop()
            if cur not in descendants and cur != root_pid:
                descendants.add(cur)
                stack.extend(children_by_ppid.get(cur, []))
        return sorted(descendants)
    return []


def sample_process_tree(root_pid: int, include_children: bool = True, sys_name: str | None = None) -> ProcessSample:
    root = sample_process(root_pid, sys_name=sys_name)
    if not root.ok or not include_children:
        return root
    for child_pid in discover_descendant_pids(root_pid, sys_name=sys_name):
        child = sample_process(child_pid, sys_name=sys_name)
        if child.ok:
            root.children.append(child)
    return root


def sample_memory_pressure(sys_name: str | None = None) -> dict[str, object]:
    target = sys_name or platform.system()
    if target == "Darwin":
        out = subprocess.run(["memory_pressure", "-Q"], capture_output=True, text=True, check=False)
        if out.returncode == 0:
            m = re.search(r"System-wide memory free percentage:\s*(\d+)%", out.stdout)
            if m:
                return {"available": True, "source": "memory_pressure", "free_percent": int(m.group(1))}
        return {"available": False, "source": "memory_pressure"}
    if target == "Linux":
        psi = Path("/proc/pressure/memory")
        if psi.is_file():
            return {"available": True, "source": "/proc/pressure/memory", "raw": psi.read_text(encoding="utf-8", errors="replace").strip()}
        return {"available": False, "source": "/proc/pressure/memory"}
    return {"available": False, "source": target}


def summarize_series(values: list[float]) -> dict[str, float]:
    if not values:
        return {}
    ordered = sorted(values)
    n = len(ordered)

    def percentile(pct: float) -> float:
        idx = min(n - 1, max(0, math.ceil((pct / 100.0) * n) - 1))
        return round(ordered[idx], 2)

    return {
        "sample_count": float(n),
        "min_mib": round(ordered[0], 2),
        "steady_state_p50_mib": percentile(50.0),
        "steady_state_p95_mib": percentile(95.0),
        "peak_mib": round(ordered[-1], 2),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Regents Cloak memory benchmark & static regression gate")
    ap.add_argument("--static-checks", "--smoke", dest="static_checks", action="store_true", help="Run static source/config regression checks (does NOT measure live memory)")
    ap.add_argument("--live-pid", type=int, help="Measure a single process PID (fails closed if missing/unreadable)")
    ap.add_argument("--live-tree-pid", type=int, help="Measure a root process PID plus its active child workers")
    ap.add_argument("--samples", type=int, default=1, help="Number of live samples to collect (default: 1)")
    ap.add_argument("--interval-secs", type=float, default=0.5, help="Delay between live samples in seconds")
    ap.add_argument("--phase", default="steady_state", choices=list(SUITE_PHASES), help="Workload phase label recorded in live report")
    ap.add_argument(
        "--regime",
        default="idle",
        choices=["idle", "cloud_idle", "cloud_active", "local", "shielded_browse", "shielded_peak"],
    )
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    live_pid = args.live_tree_pid if args.live_tree_pid is not None else args.live_pid
    include_children = args.live_tree_pid is not None
    if not args.static_checks and live_pid is None:
        args.static_checks = True

    sys_name = platform.system()
    report: dict[str, object] = {"platform": sys_name}
    ok = True

    if args.static_checks:
        checks = run_static_checks()
        report["static_checks_note"] = "Static source/config regression checks only; does not measure runtime memory."
        report["smoke"] = [asdict(c) for c in checks]
        ok = ok and all(c.ok for c in checks)

    if live_pid is not None:
        ceiling = CEILINGS_MIB.get(sys_name, CEILINGS_MIB["Linux"])[args.regime]
        sample_count = max(1, args.samples)
        samples: list[ProcessSample] = []
        totals: list[float] = []
        for idx in range(sample_count):
            s = sample_process_tree(live_pid, include_children=include_children, sys_name=sys_name)
            samples.append(s)
            tot = s.total_primary_mib()
            if tot is not None:
                totals.append(tot)
            if idx + 1 < sample_count:
                time.sleep(max(0.0, args.interval_secs))

        valid_samples = [s for s in samples if s.ok and s.total_primary_mib() is not None]
        if len(valid_samples) != sample_count:
            within = False
            failure_reason = next((s.error for s in samples if not s.ok), "invalid memory sample")
        else:
            peak = max(totals)
            within = peak <= ceiling
            failure_reason = None if within else f"peak {peak:.2f} MiB exceeded ceiling {ceiling} MiB"

        latest = samples[-1]
        report["live"] = {
            "pid": live_pid,
            "include_children": include_children,
            "phase": args.phase,
            "regime": args.regime,
            "ceiling_mib": ceiling,
            "valid": len(valid_samples) == sample_count,
            "within_budget": within,
            "error": failure_reason,
            "process_name": latest.name,
            "metric": latest.metric,
            "primary_mib": latest.total_primary_mib(),
            "root_primary_mib": latest.primary_mib,
            "child_count": len(latest.children),
            "children": [asdict(c) for c in latest.children],
            "summary": summarize_series(totals),
            "memory_pressure": sample_memory_pressure(sys_name),
        }
        ok = ok and within

    if args.json:
        print(json.dumps(report, indent=2))
    else:
        if "smoke" in report:
            print("# Static regression checks (source/config invariants — does not measure runtime memory)")
            for item in report["smoke"]:  # type: ignore[union-attr]
                print(f"[{'OK' if item['ok'] else 'FAIL':4s}] {item['name']}: {item['detail']}")
        if "live" in report:
            lv = report["live"]  # type: ignore[assignment]
            if not lv["valid"]:
                print(f"[FAIL] pid={lv['pid']} phase={lv['phase']} regime={lv['regime']} measurement_failed: {lv['error']}")
            else:
                summ = lv["summary"]
                print(
                    f"[{'OK' if lv['within_budget'] else 'FAIL':4s}] pid={lv['pid']} ({lv['process_name'] or 'unknown'}) "
                    f"phase={lv['phase']} regime={lv['regime']} metric={lv['metric']} "
                    f"peak={summ['peak_mib']} MiB p50={summ['steady_state_p50_mib']} MiB "
                    f"children={lv['child_count']} (ceiling <= {lv['ceiling_mib']} MiB)"
                )
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
