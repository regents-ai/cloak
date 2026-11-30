#!/usr/bin/env python3
"""
Cloak Batch #1 Local Model Qualification Harness

Evaluates local model packages (stock Inkling 2 Mini, Inkling 2 Mini Prime,
Aion 1.0 Instruct 2.3B, Ternary Bonsai 2.5 27B, Qwen3.8-27B, DaisyRose-27B, etc.)
across the exact 5 product qualification suites on Apple Silicon:
  1. everyday_short   - Everyday writing/explanation speed & conciseness
  2. document_table   - Financial table Q&A + uncertainty preservation
  3. multiturn_coding - 2-turn coding/debugging fix completion + warm KV TTFT
  4. loop_resistance  - Repetition / thinking-loop resistance under budget
  5. cancellation     - Mid-stream cancel & clean next-turn recovery

Supports:
  - Cloak's native sandboxed worker protocol (`--worker <bin> --model <name> --dir <path>`)
  - Any loopback OpenAI-compatible server (`--base-url http://127.0.0.1:<port> --model <id>`)
    (strictly rejects non-loopback URLs).

Usage examples:
  python3 scripts/eval_local_batch1.py \\
    --worker vmlx-worker/.build/release/cloak-worker-vmlx \\
    --model inkling-mini-jangh2 \\
    --dir "$HOME/Library/Application Support/Regents Cloak/models/inkling-mini-jangh2" \\
    --effort low

  python3 scripts/eval_local_batch1.py \\
    --base-url http://127.0.0.1:8000 --model inkling-2-mini-prime --effort medium
"""

from __future__ import annotations

import argparse
import base64
import ctypes
import json
import os
import platform
import struct
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
import zlib
from dataclasses import asdict, dataclass
from typing import Any, Dict, List, Optional, Tuple


def make_test_vision_png_b64() -> str:
    """Create a crisp 192x192 PNG: bright red centered square on a solid blue background."""
    w, h = 192, 192
    rows = bytearray()
    for y in range(h):
        rows.append(0)  # filter type None
        for x in range(w):
            if 48 <= x < 144 and 48 <= y < 144:
                rows.extend((235, 20, 20))  # bright red
            else:
                rows.extend((20, 60, 235))  # solid blue

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")
    return base64.b64encode(png).decode("ascii")


TOOL_EVAL_SPEC = [
    {
        "type": "function",
        "function": {
            "name": "get_weather",
            "description": "Get the current weather for a city.",
            "parameters": {
                "type": "object",
                "properties": {
                    "city": {"type": "string", "description": "City name, e.g. Austin"}
                },
                "required": ["city"],
            },
        },
    }
]


SUITES: List[Dict[str, Any]] = [
    {
        "id": "everyday_short",
        "turns": [
            "Write a concise 3-bullet summary explaining why RAM-only KV prefix caching speeds up multi-turn local chat."
        ],
        "must_contain_any": ["prefix", "cache", "prefill", "kv", "recomput"],
    },
    {
        "id": "document_table",
        "turns": [
            (
                "[Local Context]\n"
                "--- Page 1 of 1 ---\n"
                "Quarterly Financial Summary\n\n"
                "| Metric | Q3 | Q4 |\n"
                "| --- | --- | --- |\n"
                "| Revenue | $1,100,000 | $1,250,000 |\n"
                "| Expenses | $390,000 | $420,500 |\n"
                "[/Local Context]\n\n"
                "User message:\n"
                "What was Q4 revenue minus expenses, and does the table report Q4 tax rate?"
            )
        ],
        "must_contain_any": ["829,500", "829500"],
        "must_acknowledge_missing": ["not", "no ", "doesn't", "does not", "omitted", "unspecified", "missing"],
    },
    {
        "id": "multiturn_coding",
        "turns": [
            (
                "This Swift function drops the final chunk when `chunks` is empty or has a single element. "
                "Identify the bug and return a fixed version:\n"
                "```swift\n"
                "func joinNonEmpty(_ items: [String]) -> String {\n"
                "    var out = items[0]\n"
                "    for i in 1..<items.count { out += \", \" + items[i] }\n"
                "    return out\n"
                "}\n"
                "```"
            ),
            "Now add a one-line Swift Testing `#expect` assertion covering the empty-array case.",
        ],
        "must_contain_any": ["#expect", "joinNonEmpty([])"],
    },
    {
        "id": "loop_resistance",
        "turns": [
            "List exactly 5 distinct security checks a local macOS AI app should enforce before sending a request over Tor. One sentence each, numbered 1 to 5, then stop."
        ],
        "must_contain_any": ["1.", "5."],
    },
]


@dataclass
class TurnMetric:
    suite: str
    turn_index: int
    status: int
    ttft_s: Optional[float]
    total_s: float
    prompt_tokens: Optional[int]
    completion_tokens: Optional[int]
    eff_tok_per_s: Optional[float]
    visible_chars: int
    reasoning_chars: int
    passed_checks: bool
    loop_suspected: bool
    peak_footprint_mb: Optional[float]
    error: Optional[str] = None


class _RUsageInfoV4(ctypes.Structure):
    _fields_ = [
        ("ri_uuid", ctypes.c_uint8 * 16),
        ("ri_user_time", ctypes.c_uint64),
        ("ri_system_time", ctypes.c_uint64),
        ("ri_pkg_idle_wkups", ctypes.c_uint64),
        ("ri_interrupt_wkups", ctypes.c_uint64),
        ("ri_pageins", ctypes.c_uint64),
        ("ri_wired_size", ctypes.c_uint64),
        ("ri_resident_size", ctypes.c_uint64),
        ("ri_phys_footprint", ctypes.c_uint64),
        ("ri_proc_start_abstime", ctypes.c_uint64),
        ("ri_proc_exit_abstime", ctypes.c_uint64),
        ("ri_child_user_time", ctypes.c_uint64),
        ("ri_child_system_time", ctypes.c_uint64),
        ("ri_child_pkg_idle_wkups", ctypes.c_uint64),
        ("ri_child_interrupt_wkups", ctypes.c_uint64),
        ("ri_child_pageins", ctypes.c_uint64),
        ("ri_child_elapsed_abstime", ctypes.c_uint64),
        ("ri_diskio_bytesread", ctypes.c_uint64),
        ("ri_diskio_byteswritten", ctypes.c_uint64),
        ("ri_cpu_time_qos_default", ctypes.c_uint64),
        ("ri_cpu_time_qos_maintenance", ctypes.c_uint64),
        ("ri_cpu_time_qos_background", ctypes.c_uint64),
        ("ri_cpu_time_qos_utility", ctypes.c_uint64),
        ("ri_cpu_time_qos_legacy", ctypes.c_uint64),
        ("ri_cpu_time_qos_user_initiated", ctypes.c_uint64),
        ("ri_cpu_time_qos_user_interactive", ctypes.c_uint64),
        ("ri_billed_system_time", ctypes.c_uint64),
        ("ri_serviced_system_time", ctypes.c_uint64),
        ("ri_logical_writes", ctypes.c_uint64),
        ("ri_lifetime_max_phys_footprint", ctypes.c_uint64),
        ("ri_instructions", ctypes.c_uint64),
        ("ri_cycles", ctypes.c_uint64),
        ("ri_billed_energy", ctypes.c_uint64),
        ("ri_serviced_energy", ctypes.c_uint64),
        ("ri_interval_max_phys_footprint", ctypes.c_uint64),
        ("ri_runnable_time", ctypes.c_uint64),
    ]


_LIBSYSTEM = ctypes.CDLL("/usr/lib/libSystem.B.dylib") if sys.platform == "darwin" else None


def read_memory_mb(pid: int) -> Tuple[Optional[float], Optional[float]]:
    """Return (current_phys_footprint_mb, lifetime_max_phys_footprint_mb) including Metal GPU buffers."""
    if _LIBSYSTEM is not None:
        try:
            info = _RUsageInfoV4()
            rc = _LIBSYSTEM.proc_pid_rusage(int(pid), 4, ctypes.byref(info))
            if rc == 0:
                cur = round(info.ri_phys_footprint / (1024.0 * 1024.0), 1)
                peak = round(info.ri_lifetime_max_phys_footprint / (1024.0 * 1024.0), 1)
                return cur, max(cur, peak)
        except Exception:
            pass
    try:
        out = subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], text=True).strip()
        val = round(int(out) / 1024.0, 1) if out else None
        return val, val
    except Exception:
        return None, None


def detect_repetition_loop(text: str) -> bool:
    lines = [ln.strip() for ln in text.splitlines() if len(ln.strip()) >= 24]
    if len(lines) < 6:
        return False
    counts: Dict[str, int] = {}
    for ln in lines:
        counts[ln] = counts.get(ln, 0) + 1
        if counts[ln] >= 4:
            return True
    return False


def evaluate_checks(suite: Dict[str, Any], text: str) -> bool:
    low = text.lower()
    if not low.strip():
        return False
    if "must_contain_any" in suite:
        if not any(tok.lower() in low for tok in suite["must_contain_any"]):
            return False
    if "must_acknowledge_missing" in suite:
        if not any(tok.lower() in low for tok in suite["must_acknowledge_missing"]):
            return False
    return True


class WorkerClient:
    """Drives Cloak's native RewriterKit.Frames binary stdin/stdout worker protocol."""

    def __init__(self, worker_bin: str, model_name: str, model_dir: str):
        self.t_spawn = time.monotonic()
        self.proc = subprocess.Popen(
            [worker_bin, "--name", model_name, "--dir", model_dir],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self._stderr_chunks: List[str] = []
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()
        kind, payload = self._read_frame()
        if kind != ord("Y"):
            time.sleep(0.05)
            err = "".join(self._stderr_chunks)
            raise RuntimeError(f"Worker did not emit ready frame (got {kind!r}): {err[:400]}")
        self.cold_load_s = time.monotonic() - self.t_spawn
        _, self.peak_footprint_mb = read_memory_mb(self.proc.pid)

    def _drain_stderr(self) -> None:
        if not self.proc.stderr:
            return
        for raw in iter(self.proc.stderr.readline, b""):
            if len(self._stderr_chunks) < 200:
                self._stderr_chunks.append(raw.decode("utf-8", errors="replace"))

    def _read_exact(self, n: int) -> bytes:
        assert self.proc.stdout is not None
        buf = b""
        while len(buf) < n:
            chunk = self.proc.stdout.read(n - len(buf))
            if not chunk:
                raise EOFError("worker closed stdout")
            buf += chunk
        return buf

    def _read_frame(self) -> Tuple[int, bytes]:
        head = self._read_exact(5)
        kind = head[0]
        length = struct.unpack(">I", head[1:])[0]
        payload = self._read_exact(length) if length else b""
        return kind, payload

    def _write_frame(self, kind: int, payload: bytes) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(bytes([kind]) + struct.pack(">I", len(payload)) + payload)
        self.proc.stdin.flush()

    def ask(
        self,
        messages: List[Dict[str, Any]],
        effort: str,
        cancel_after_partials: Optional[int] = None,
        tools_json: Optional[str] = None,
    ) -> Tuple[int, Dict[str, Any], Optional[float], float, Optional[float]]:
        req_obj: Dict[str, Any] = {"messages": messages, "reasoning_effort": effort}
        if tools_json:
            req_obj["tools_json"] = tools_json
        body = json.dumps(req_obj).encode("utf-8")
        t0 = time.monotonic()
        self._write_frame(ord("L"), body)
        ttft: Optional[float] = None
        partials = 0
        _, peak_mem = read_memory_mb(self.proc.pid)
        peak_val = peak_mem or 0.0
        while True:
            kind, payload = self._read_frame()
            _, mem = read_memory_mb(self.proc.pid)
            if mem and mem > peak_val:
                peak_val = mem
            if kind == ord("P"):
                if ttft is None:
                    ttft = time.monotonic() - t0
                partials += 1
                if cancel_after_partials is not None and partials >= cancel_after_partials:
                    self._write_frame(ord("C"), b"")
                    cancel_after_partials = None
            elif kind == ord("A"):
                status = struct.unpack(">H", payload[:2])[0]
                reply = json.loads(payload[2:].decode("utf-8"))
                total = time.monotonic() - t0
                _, end_peak = read_memory_mb(self.proc.pid)
                if end_peak and end_peak > peak_val:
                    peak_val = end_peak
                return status, reply, ttft, total, peak_val if peak_val > 0 else None

    def close(self) -> None:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()


class LoopbackHTTPClient:
    """Drives any loopback-only (127.0.0.1 / localhost) OpenAI-compatible local server."""

    def __init__(self, base_url: str, model_id: str):
        parsed = urllib.parse.urlparse(base_url)
        if parsed.scheme != "http" or parsed.hostname not in ("127.0.0.1", "localhost", "::1"):
            raise ValueError(f"Refused non-loopback base URL: {base_url}")
        self.endpoint = base_url.rstrip("/") + "/v1/chat/completions"
        self.model_id = model_id
        self.cold_load_s = 0.0

    def ask(self, messages: List[Dict[str, Any]], effort: str) -> Tuple[int, Dict[str, Any], Optional[float], float, Optional[float]]:
        payload = json.dumps(
            {
                "model": self.model_id,
                "stream": False,
                "reasoning_effort": effort,
                "messages": messages,
            }
        ).encode("utf-8")
        req = urllib.request.Request(
            self.endpoint, data=payload, headers={"Content-Type": "application/json"}, method="POST"
        )
        t0 = time.monotonic()
        with urllib.request.urlopen(req, timeout=180) as resp:
            raw = resp.read().decode("utf-8")
            total = time.monotonic() - t0
            return resp.status, json.loads(raw), None, total, None

    def close(self) -> None:
        pass


def run_eval(args: argparse.Namespace) -> Dict[str, Any]:
    worker: Optional[WorkerClient] = None
    http_client: Optional[LoopbackHTTPClient] = None
    if args.worker:
        worker = WorkerClient(args.worker, args.model, args.dir)
        engine_label = f"cloak-worker ({os.path.basename(args.worker)})"
        cold_load_s = worker.cold_load_s
    else:
        http_client = LoopbackHTTPClient(args.base_url, args.model)
        engine_label = f"loopback ({args.base_url})"
        cold_load_s = 0.0

    metrics: List[TurnMetric] = []
    cancel_recovered = False
    try:
        for suite in SUITES:
            history: List[Dict[str, Any]] = []
            for t_idx, prompt in enumerate(suite["turns"]):
                history.append({"role": "user", "content": prompt})
                if worker:
                    status, reply, ttft, total, peak_rss = worker.ask(history, args.effort)
                else:
                    assert http_client is not None
                    status, reply, ttft, total, peak_rss = http_client.ask(history, args.effort)

                msg = (reply.get("choices") or [{}])[0].get("message", {})
                visible = msg.get("content") or ""
                reasoning = msg.get("reasoning_content") or ""
                usage = reply.get("usage") or {}
                ptok = usage.get("prompt_tokens")
                ctok = usage.get("completion_tokens")
                # Effective end-to-end completion throughput (thinking + visible tokens / total turn seconds).
                eff_tps = round(ctok / max(0.001, total), 1) if (ctok and ctok > 0) else None

                is_final_turn = t_idx == len(suite["turns"]) - 1
                passed = (status == 200) and (evaluate_checks(suite, visible) if is_final_turn else bool(visible.strip()))
                loop_flag = detect_repetition_loop(visible) or detect_repetition_loop(reasoning)

                metrics.append(
                    TurnMetric(
                        suite=suite["id"],
                        turn_index=t_idx,
                        status=status,
                        ttft_s=round(ttft, 3) if ttft is not None else None,
                        total_s=round(total, 3),
                        prompt_tokens=ptok,
                        completion_tokens=ctok,
                        eff_tok_per_s=eff_tps,
                        visible_chars=len(visible),
                        reasoning_chars=len(reasoning),
                        passed_checks=passed,
                        loop_suspected=loop_flag,
                        peak_footprint_mb=peak_rss,
                        error=None if status == 200 else str(reply.get("error", status)),
                    )
                )
                print(
                    f"[eval] {suite['id']}#{t_idx}: status={status} total={total:.2f}s vis={len(visible)} think={len(reasoning)} pass={passed}",
                    file=sys.stderr,
                    flush=True,
                )
                assistant_msg: Dict[str, Any] = {"role": "assistant", "content": visible}
                if reasoning:
                    assistant_msg["reasoning_content"] = reasoning
                history.append(assistant_msg)

        # Suite 5: Cancellation & next-turn recovery (native worker protocol).
        if worker:
            c_status, _, _, c_total, _ = worker.ask(
                [{"role": "user", "content": "Count slowly from 1 to 200 explaining each number in detail."}],
                args.effort,
                cancel_after_partials=2,
            )
            r_status, r_reply, _, r_total, r_rss = worker.ask(
                [{"role": "user", "content": "Reply with the single word OK."}],
                args.effort,
            )
            r_text = ((r_reply.get("choices") or [{}])[0].get("message") or {}).get("content") or ""
            cancel_recovered = (c_status == 499) and (r_status == 200) and ("ok" in r_text.lower())
            metrics.append(
                TurnMetric(
                    suite="cancellation_recovery",
                    turn_index=0,
                    status=r_status,
                    ttft_s=round(c_total, 3),
                    total_s=round(r_total, 3),
                    prompt_tokens=None,
                    completion_tokens=None,
                    eff_tok_per_s=None,
                    visible_chars=len(r_text),
                    reasoning_chars=0,
                    passed_checks=cancel_recovered,
                    loop_suspected=False,
                    peak_footprint_mb=r_rss,
                    error=None if cancel_recovered else f"cancel={c_status} recover={r_status}",
                )
            )
        # Suite 6 (optional): Built-in native tool calling round-trip (`tools_json` -> `tool_calls` -> `tool` result).
        if worker and args.test_tools:
            tools_str = json.dumps(TOOL_EVAL_SPEC)
            t_msgs: List[Dict[str, Any]] = [
                {"role": "system", "content": "You have tools available. Call get_weather when asked about live weather."},
                {"role": "user", "content": "What is the current weather in Austin?"},
            ]
            t_status, t_reply, t_ttft, t_total, t_mem = worker.ask(t_msgs, args.effort, tools_json=tools_str)
            t_msg = (t_reply.get("choices") or [{}])[0].get("message", {})
            t_calls = t_msg.get("tool_calls") or []
            called_weather = (
                t_status == 200
                and len(t_calls) >= 1
                and ((t_calls[0].get("function") or {}).get("name") == "get_weather")
                and ("austin" in ((t_calls[0].get("function") or {}).get("arguments") or "").lower())
            )
            t_ok = False
            final_vis = ""
            final_total = t_total
            final_mem = t_mem
            if called_weather:
                t_msgs.append(
                    {
                        "role": "assistant",
                        "content": t_msg.get("content") or "",
                        "tool_calls": t_calls,
                    }
                )
                t_msgs.append(
                    {
                        "role": "tool",
                        "tool_call_id": t_calls[0].get("id") or "call_0",
                        "content": json.dumps({"city": "Austin", "temp_f": 72, "condition": "sunny"}),
                    }
                )
                t2_status, t2_reply, _, t2_total, t2_mem = worker.ask(t_msgs, args.effort, tools_json=tools_str)
                final_vis = ((t2_reply.get("choices") or [{}])[0].get("message") or {}).get("content") or ""
                final_total = t_total + t2_total
                final_mem = max(t_mem or 0.0, t2_mem or 0.0) or None
                t_ok = (t2_status == 200) and ("72" in final_vis) and ("sunny" in final_vis.lower())
            metrics.append(
                TurnMetric(
                    suite="tool_calling_roundtrip",
                    turn_index=0,
                    status=t_status,
                    ttft_s=round(t_ttft, 3) if t_ttft is not None else None,
                    total_s=round(final_total, 3),
                    prompt_tokens=None,
                    completion_tokens=None,
                    eff_tok_per_s=None,
                    visible_chars=len(final_vis),
                    reasoning_chars=len(t_msg.get("reasoning_content") or ""),
                    passed_checks=t_ok,
                    loop_suspected=False,
                    peak_footprint_mb=final_mem,
                    error=None if t_ok else f"called={called_weather} calls={t_calls!r} reply={final_vis[:120]!r}",
                )
            )

        # Suite 7 (optional): Built-in VLM Photos Q&A (base64 PNG -> accurate color identification).
        if worker and args.test_vision:
            v_msgs = [
                {
                    "role": "user",
                    "content": "What color is the square in the center of this image, and what color is the background? Reply in one short sentence.",
                    "images": [make_test_vision_png_b64()],
                }
            ]
            v_status, v_reply, v_ttft, v_total, v_mem = worker.ask(v_msgs, args.effort)
            v_msg = (v_reply.get("choices") or [{}])[0].get("message", {})
            v_vis = v_msg.get("content") or ""
            v_low = v_vis.lower()
            v_ok = (v_status == 200) and ("red" in v_low) and ("blue" in v_low)
            metrics.append(
                TurnMetric(
                    suite="vision_photo_qa",
                    turn_index=0,
                    status=v_status,
                    ttft_s=round(v_ttft, 3) if v_ttft is not None else None,
                    total_s=round(v_total, 3),
                    prompt_tokens=(v_reply.get("usage") or {}).get("prompt_tokens"),
                    completion_tokens=(v_reply.get("usage") or {}).get("completion_tokens"),
                    eff_tok_per_s=None,
                    visible_chars=len(v_vis),
                    reasoning_chars=len(v_msg.get("reasoning_content") or ""),
                    passed_checks=v_ok,
                    loop_suspected=detect_repetition_loop(v_vis),
                    peak_footprint_mb=v_mem,
                    error=None if v_ok else f"status={v_status} reply={v_vis[:140]!r}",
                )
            )
    finally:
        if worker:
            worker.close()
        if http_client:
            http_client.close()

    return {
        "model": args.model,
        "engine": engine_label,
        "effort": args.effort,
        "machine": platform.machine(),
        "macos": platform.mac_ver()[0],
        "cold_load_s": round(cold_load_s, 3),
        "all_passed": all(m.passed_checks and not m.loop_suspected for m in metrics),
        "peak_footprint_mb": max((m.peak_footprint_mb for m in metrics if m.peak_footprint_mb is not None), default=None),
        "metrics": [asdict(m) for m in metrics],
    }


def print_markdown(report: Dict[str, Any]) -> None:
    print(f"## Cloak Batch #1 Local Eval — `{report['model']}` ({report['engine']}, effort=`{report['effort']}`)")
    peak_str = f"{report['peak_footprint_mb']} MB ({report['peak_footprint_mb'] / 1024.0:.2f} GB)" if report["peak_footprint_mb"] is not None else "n/a"
    print(f"- Cold load: `{report['cold_load_s']} s` | Peak unified footprint: `{peak_str}` | All checks passed: `{report['all_passed']}`\n")
    print("| Suite | Turn | Status | Visible TTFT (s) | Total (s) | Eff tok/s | Vis chars | Think chars | Pass | Loop |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |")
    for m in report["metrics"]:
        ttft = "-" if m["ttft_s"] is None else f"{m['ttft_s']:.2f}"
        tps = "-" if m["eff_tok_per_s"] is None else f"{m['eff_tok_per_s']:.1f}"
        print(
            f"| {m['suite']} | {m['turn_index']} | {m['status']} | {ttft} | {m['total_s']:.2f} | "
            f"{tps} | {m['visible_chars']} | {m['reasoning_chars']} | "
            f"{'PASS' if m['passed_checks'] else 'FAIL'} | {'YES' if m['loop_suspected'] else 'no'} |"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Cloak Batch #1 Local Model Qualification Harness")
    parser.add_argument("--worker", help="Path to Cloak native worker binary (cloak-worker-vmlx / cloak-rewriter-llama)")
    parser.add_argument("--dir", help="Pinned model directory (required with --worker)")
    parser.add_argument("--base-url", help="Loopback OpenAI-compatible server URL (e.g. http://127.0.0.1:8000)")
    parser.add_argument("--model", required=True, help="Model name (worker pin name or OpenAI model ID)")
    parser.add_argument("--effort", default="low", choices=["low", "medium", "high"])
    parser.add_argument("--test-tools", action="store_true", help="Also run end-to-end native tool-calling round-trip suite")
    parser.add_argument("--test-vision", action="store_true", help="Also run end-to-end VLM Photos Q&A suite")
    parser.add_argument("--json-out", help="Optional path to write full JSON report")
    args = parser.parse_args()

    if bool(args.worker) == bool(args.base_url):
        parser.error("Specify exactly one of --worker or --base-url")
    if args.worker and not args.dir:
        parser.error("--dir is required when using --worker")

    report = run_eval(args)
    print_markdown(report)
    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as f:
            json.dump(report, f, indent=2)
    return 0 if report["all_passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
