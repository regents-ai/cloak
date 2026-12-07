#!/usr/bin/env python3
"""Cloak Batch #1 local model qualification harness (5 core suites + optional tool/vision suites).

Supports native worker protocol (`--worker <bin> --model <name> --dir <path>`) or loopback
OpenAI-compatible HTTP server (`--base-url http://127.0.0.1:<port> --model <id>`).
"""

from __future__ import annotations

import argparse, base64, ctypes, json, os, platform, struct, subprocess, sys
import threading, time, urllib.parse, urllib.request, zlib
from collections import Counter
from dataclasses import asdict, dataclass
from typing import Any


def make_test_vision_png_b64() -> str:
    """192x192 PNG: bright red centered square on a solid blue background."""
    red, blue = bytes((235, 20, 20)), bytes((20, 60, 235))
    rows = b"".join(
        b"\x00" + (blue * 48 + red * 96 + blue * 48 if 48 <= y < 144 else blue * 192)
        for y in range(192)
    )
    chunk = lambda tag, data: struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    ihdr = struct.pack(">IIBBBBB", 192, 192, 8, 2, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    return base64.b64encode(png).decode("ascii")


TOOL_EVAL_SPEC = [{
    "type": "function",
    "function": {
        "name": "get_weather",
        "description": "Get the current weather for a city.",
        "parameters": {
            "type": "object",
            "properties": {"city": {"type": "string", "description": "City name, e.g. Austin"}},
            "required": ["city"],
        },
    },
}]

SUITES: list[dict[str, Any]] = [
    {
        "id": "everyday_short",
        "turns": ["Write a concise 3-bullet summary explaining why RAM-only KV prefix caching speeds up multi-turn local chat."],
        "must_contain_any": ["prefix", "cache", "prefill", "kv", "recomput"],
    },
    {
        "id": "document_table",
        "turns": [(
            "[Local Context]\n--- Page 1 of 1 ---\nQuarterly Financial Summary\n\n"
            "| Metric | Q3 | Q4 |\n| --- | --- | --- |\n"
            "| Revenue | $1,100,000 | $1,250,000 |\n| Expenses | $390,000 | $420,500 |\n"
            "[/Local Context]\n\nUser message:\n"
            "What was Q4 revenue minus expenses, and does the table report Q4 tax rate?"
        )],
        "must_contain_any": ["829,500", "829500"],
        "must_acknowledge_missing": ["not", "no ", "doesn't", "does not", "omitted", "unspecified", "missing"],
    },
    {
        "id": "multiturn_coding",
        "turns": [
            (
                "This Swift function drops the final chunk when `chunks` is empty or has a single element. "
                "Identify the bug and return a fixed version:\n```swift\n"
                "func joinNonEmpty(_ items: [String]) -> String {\n    var out = items[0]\n"
                "    for i in 1..<items.count { out += \", \" + items[i] }\n    return out\n}\n```"
            ),
            "Now add a one-line Swift Testing `#expect` assertion covering the empty-array case.",
        ],
        "must_contain_any": ["#expect", "joinNonEmpty([])"],
    },
    {
        "id": "loop_resistance",
        "turns": ["List exactly 5 distinct security checks a local macOS AI app should enforce before sending a request over Tor. One sentence each, numbered 1 to 5, then stop."],
        "must_contain_any": ["1.", "5."],
    },
]


@dataclass
class TurnMetric:
    suite: str
    turn_index: int
    status: int
    ttft_s: float | None
    total_s: float
    prompt_tokens: int | None
    completion_tokens: int | None
    eff_tok_per_s: float | None
    visible_chars: int
    reasoning_chars: int
    passed_checks: bool
    loop_suspected: bool
    peak_footprint_mb: float | None
    error: str | None = None


_RUSAGE_FIELDS = (
    "user_time system_time pkg_idle_wkups interrupt_wkups pageins wired_size resident_size "
    "phys_footprint proc_start_abstime proc_exit_abstime child_user_time child_system_time "
    "child_pkg_idle_wkups child_interrupt_wkups child_pageins child_elapsed_abstime "
    "diskio_bytesread diskio_byteswritten cpu_time_qos_default cpu_time_qos_maintenance "
    "cpu_time_qos_background cpu_time_qos_utility cpu_time_qos_legacy "
    "cpu_time_qos_user_initiated cpu_time_qos_user_interactive billed_system_time "
    "serviced_system_time logical_writes lifetime_max_phys_footprint instructions cycles "
    "billed_energy serviced_energy interval_max_phys_footprint runnable_time"
).split()


class _RUsageInfoV4(ctypes.Structure):
    _fields_ = [("ri_uuid", ctypes.c_uint8 * 16)] + [(f"ri_{n}", ctypes.c_uint64) for n in _RUSAGE_FIELDS]


_LIBSYSTEM = ctypes.CDLL("/usr/lib/libSystem.B.dylib") if sys.platform == "darwin" else None


def read_memory_mb(pid: int) -> tuple[float | None, float | None]:
    """Return (current_phys_footprint_mb, lifetime_max_phys_footprint_mb) including Metal GPU buffers."""
    if _LIBSYSTEM is not None:
        try:
            info = _RUsageInfoV4()
            if _LIBSYSTEM.proc_pid_rusage(int(pid), 4, ctypes.byref(info)) == 0:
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
    return len(lines) >= 6 and max(Counter(lines).values()) >= 4


def evaluate_checks(suite: dict[str, Any], text: str) -> bool:
    low = text.lower()
    if not low.strip():
        return False
    return all(
        any(tok.lower() in low for tok in suite[k])
        for k in ("must_contain_any", "must_acknowledge_missing")
        if k in suite
    )


def _first_msg(reply: dict[str, Any]) -> dict[str, Any]:
    return (reply.get("choices") or [{}])[0].get("message") or {}


def _metric(
    suite: str, status: int, total_s: float, visible_chars: int, passed_checks: bool,
    peak_footprint_mb: float | None, *, turn_index: int = 0, ttft_s: float | None = None,
    prompt_tokens: int | None = None, completion_tokens: int | None = None,
    eff_tok_per_s: float | None = None, reasoning_chars: int = 0,
    loop_suspected: bool = False, error: str | None = None,
) -> TurnMetric:
    return TurnMetric(
        suite=suite, turn_index=turn_index, status=status,
        ttft_s=round(ttft_s, 3) if ttft_s is not None else None, total_s=round(total_s, 3),
        prompt_tokens=prompt_tokens, completion_tokens=completion_tokens, eff_tok_per_s=eff_tok_per_s,
        visible_chars=visible_chars, reasoning_chars=reasoning_chars, passed_checks=passed_checks,
        loop_suspected=loop_suspected, peak_footprint_mb=peak_footprint_mb, error=error,
    )


class WorkerClient:
    """Drives Cloak's native RewriterKit.Frames binary stdin/stdout worker protocol."""

    def __init__(self, worker_bin: str, model_name: str, model_dir: str):
        self.t_spawn = time.monotonic()
        self.proc = subprocess.Popen(
            [worker_bin, "--name", model_name, "--dir", model_dir],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self._stderr_chunks: list[str] = []
        threading.Thread(target=self._drain_stderr, daemon=True).start()
        kind, _ = self._read_frame()
        if kind != ord("Y"):
            time.sleep(0.05)
            raise RuntimeError(f"Worker did not emit ready frame (got {kind!r}): {''.join(self._stderr_chunks)[:400]}")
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

    def _read_frame(self) -> tuple[int, bytes]:
        head = self._read_exact(5)
        length = struct.unpack(">I", head[1:])[0]
        return head[0], self._read_exact(length) if length else b""

    def _write_frame(self, kind: int, payload: bytes) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(bytes([kind]) + struct.pack(">I", len(payload)) + payload)
        self.proc.stdin.flush()

    def ask(
        self, messages: list[dict[str, Any]], effort: str,
        cancel_after_partials: int | None = None, tools_json: str | None = None,
    ) -> tuple[int, dict[str, Any], float | None, float, float | None]:
        req_obj: dict[str, Any] = {"messages": messages, "reasoning_effort": effort}
        if tools_json:
            req_obj["tools_json"] = tools_json
        t0 = time.monotonic()
        self._write_frame(ord("L"), json.dumps(req_obj).encode("utf-8"))
        ttft: float | None = None
        partials = 0
        peak_val = read_memory_mb(self.proc.pid)[1] or 0.0
        while True:
            kind, payload = self._read_frame()
            peak_val = max(peak_val, read_memory_mb(self.proc.pid)[1] or 0.0)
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
                peak_val = max(peak_val, read_memory_mb(self.proc.pid)[1] or 0.0)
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

    def ask(self, messages: list[dict[str, Any]], effort: str) -> tuple[int, dict[str, Any], float | None, float, float | None]:
        payload = json.dumps({"model": self.model_id, "stream": False, "reasoning_effort": effort, "messages": messages}).encode("utf-8")
        req = urllib.request.Request(self.endpoint, data=payload, headers={"Content-Type": "application/json"}, method="POST")
        t0 = time.monotonic()
        with urllib.request.urlopen(req, timeout=180) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8")), None, time.monotonic() - t0, None

    def close(self) -> None:
        pass


def run_eval(args: argparse.Namespace) -> dict[str, Any]:
    worker: WorkerClient | None = WorkerClient(args.worker, args.model, args.dir) if args.worker else None
    client: WorkerClient | LoopbackHTTPClient = worker or LoopbackHTTPClient(args.base_url, args.model)
    engine_label = f"cloak-worker ({os.path.basename(args.worker)})" if worker else f"loopback ({args.base_url})"
    metrics: list[TurnMetric] = []
    try:
        for suite in SUITES:
            history: list[dict[str, Any]] = []
            for t_idx, prompt in enumerate(suite["turns"]):
                history.append({"role": "user", "content": prompt})
                status, reply, ttft, total, peak_rss = client.ask(history, args.effort)
                msg = _first_msg(reply)
                visible, reasoning = msg.get("content") or "", msg.get("reasoning_content") or ""
                usage = reply.get("usage") or {}
                ptok, ctok = usage.get("prompt_tokens"), usage.get("completion_tokens")
                eff_tps = round(ctok / max(0.001, total), 1) if (ctok and ctok > 0) else None
                is_final = t_idx == len(suite["turns"]) - 1
                passed = (status == 200) and (evaluate_checks(suite, visible) if is_final else bool(visible.strip()))
                loop_flag = detect_repetition_loop(visible) or detect_repetition_loop(reasoning)
                metrics.append(_metric(
                    suite["id"], status, total, len(visible), passed, peak_rss,
                    turn_index=t_idx, ttft_s=ttft, prompt_tokens=ptok, completion_tokens=ctok,
                    eff_tok_per_s=eff_tps, reasoning_chars=len(reasoning), loop_suspected=loop_flag,
                    error=None if status == 200 else str(reply.get("error", status)),
                ))
                print(
                    f"[eval] {suite['id']}#{t_idx}: status={status} total={total:.2f}s vis={len(visible)} think={len(reasoning)} pass={passed}",
                    file=sys.stderr, flush=True,
                )
                assistant_msg: dict[str, Any] = {"role": "assistant", "content": visible}
                if reasoning:
                    assistant_msg["reasoning_content"] = reasoning
                history.append(assistant_msg)

        # Suite 5: Cancellation & next-turn recovery (native worker protocol).
        if worker:
            c_status, _, _, c_total, _ = worker.ask(
                [{"role": "user", "content": "Count slowly from 1 to 200 explaining each number in detail."}],
                args.effort, cancel_after_partials=2,
            )
            r_status, r_reply, _, r_total, r_rss = worker.ask(
                [{"role": "user", "content": "Reply with the single word OK."}], args.effort,
            )
            r_text = _first_msg(r_reply).get("content") or ""
            cancel_ok = (c_status == 499) and (r_status == 200) and ("ok" in r_text.lower())
            metrics.append(_metric(
                "cancellation_recovery", r_status, r_total, len(r_text), cancel_ok, r_rss,
                ttft_s=c_total, error=None if cancel_ok else f"cancel={c_status} recover={r_status}",
            ))

        # Suite 6 (optional): Native tool calling round-trip (`tools_json` -> `tool_calls` -> `tool`).
        if worker and args.test_tools:
            tools_str = json.dumps(TOOL_EVAL_SPEC)
            t_msgs: list[dict[str, Any]] = [
                {"role": "system", "content": "You have tools available. Call get_weather when asked about live weather."},
                {"role": "user", "content": "What is the current weather in Austin?"},
            ]
            t_status, t_reply, t_ttft, t_total, t_mem = worker.ask(t_msgs, args.effort, tools_json=tools_str)
            t_msg = _first_msg(t_reply)
            t_calls = t_msg.get("tool_calls") or []
            fn0 = (t_calls[0].get("function") or {}) if t_calls else {}
            called_weather = t_status == 200 and fn0.get("name") == "get_weather" and "austin" in (fn0.get("arguments") or "").lower()
            t_ok, final_vis, final_total, final_mem = False, "", t_total, t_mem
            if called_weather:
                t_msgs.extend([
                    {"role": "assistant", "content": t_msg.get("content") or "", "tool_calls": t_calls},
                    {"role": "tool", "tool_call_id": t_calls[0].get("id") or "call_0",
                     "content": json.dumps({"city": "Austin", "temp_f": 72, "condition": "sunny"})},
                ])
                t2_status, t2_reply, _, t2_total, t2_mem = worker.ask(t_msgs, args.effort, tools_json=tools_str)
                final_vis = _first_msg(t2_reply).get("content") or ""
                final_total = t_total + t2_total
                final_mem = max(t_mem or 0.0, t2_mem or 0.0) or None
                t_ok = (t2_status == 200) and ("72" in final_vis) and ("sunny" in final_vis.lower())
            metrics.append(_metric(
                "tool_calling_roundtrip", t_status, final_total, len(final_vis), t_ok, final_mem,
                ttft_s=t_ttft, reasoning_chars=len(t_msg.get("reasoning_content") or ""),
                error=None if t_ok else f"called={called_weather} calls={t_calls!r} reply={final_vis[:120]!r}",
            ))

        # Suite 7 (optional): VLM Photos Q&A (base64 PNG -> color identification).
        if worker and args.test_vision:
            v_msgs = [{"role": "user",
                       "content": "What color is the square in the center of this image, and what color is the background? Reply in one short sentence.",
                       "images": [make_test_vision_png_b64()]}]
            v_status, v_reply, v_ttft, v_total, v_mem = worker.ask(v_msgs, args.effort)
            v_msg = _first_msg(v_reply)
            v_vis = v_msg.get("content") or ""
            v_ok = (v_status == 200) and ("red" in v_vis.lower()) and ("blue" in v_vis.lower())
            v_usage = v_reply.get("usage") or {}
            metrics.append(_metric(
                "vision_photo_qa", v_status, v_total, len(v_vis), v_ok, v_mem,
                ttft_s=v_ttft, prompt_tokens=v_usage.get("prompt_tokens"),
                completion_tokens=v_usage.get("completion_tokens"),
                reasoning_chars=len(v_msg.get("reasoning_content") or ""),
                loop_suspected=detect_repetition_loop(v_vis),
                error=None if v_ok else f"status={v_status} reply={v_vis[:140]!r}",
            ))
    finally:
        client.close()

    return {
        "model": args.model, "engine": engine_label, "effort": args.effort,
        "machine": platform.machine(), "macos": platform.mac_ver()[0],
        "cold_load_s": round(client.cold_load_s, 3),
        "all_passed": all(m.passed_checks and not m.loop_suspected for m in metrics),
        "peak_footprint_mb": max((m.peak_footprint_mb for m in metrics if m.peak_footprint_mb is not None), default=None),
        "metrics": [asdict(m) for m in metrics],
    }


def print_markdown(report: dict[str, Any]) -> None:
    print(f"## Cloak Batch #1 Local Eval — `{report['model']}` ({report['engine']}, effort=`{report['effort']}`)")
    peak = report["peak_footprint_mb"]
    peak_str = f"{peak} MB ({peak / 1024.0:.2f} GB)" if peak is not None else "n/a"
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
