"""Offline HorizonKV experiment driver. No prompt option, downloads, submissions or app state."""

import argparse
import copy
import itertools
import json
import os
import re
import secrets
import signal
import subprocess
import sys
import threading
from pathlib import Path

from corpus import SUFFIX, TASKS, canonical, fingerprint
from execution import campaign, execute
from preflight import LAB, PLAN, SCHEMA, Stop, admit, check, digest, prepare


def parse():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--profile", choices=list(PLAN["profiles"]), default="smoke")
    parser.add_argument("--target", type=int)
    parser.add_argument("--workload")
    parser.add_argument("--model-lock", type=Path)
    parser.add_argument("--model-root", type=Path)
    parser.add_argument(
        "--output", type=Path, required=True, help="New private results directory."
    )
    parser.add_argument("--ram-gib", type=int)
    parser.add_argument("--disk-gib", type=int)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--prefill-timeout", type=int, default=1800)
    parser.add_argument("--total-timeout", type=int, default=5400)
    parser.add_argument("--accept-stress", action="store_true")
    parser.add_argument(
        "--mock", action="store_true", help="Fictional results only. No MLX or weights."
    )
    parser.add_argument(
        "--check-sandbox",
        action="store_true",
        help="Apply the Apple sandbox even to the fake worker.",
    )
    parser.add_argument(
        "--mock-fault",
        choices=[
            "fail",
            "exit",
            "wrong_answer",
            "early_eos",
            "bad_frame",
            "stall",
            "interrupt_save",
            "wrong_scope",
            "cleanup",
        ],
    )
    opts = parser.parse_args()
    profile = PLAN["profiles"][opts.profile]
    if (
        opts.profile == "stress"
        and not opts.accept_stress
        or opts.target is not None
        and opts.target not in profile["target_total_tokens"]
        or opts.workload is not None
        and opts.workload not in profile["workloads"]
        or opts.mock_fault
        and not opts.mock
        or opts.mock
        and (opts.model_lock or opts.model_root)
        or not all(
            1 <= n <= 86400
            for n in (opts.timeout, opts.total_timeout, opts.prefill_timeout)
        )
        or any(
            v is not None and not 1 <= v <= 8192 for v in (opts.ram_gib, opts.disk_gib)
        )
    ):
        parser.error("Invalid profile, budget or worker options.")
    return opts


def trials(group, profile, size, workload):
    p, d = PLAN["profiles"][profile], PLAN["defaults"]
    quality = workload in TASKS
    settings = [
        (arm, start)
        for arm in p["arms"]
        for start in p.get("starts_by_arm", {}).get(arm, ["fresh"])
    ]
    if quality and profile == "paired":
        grid = itertools.product(
            d["quality_seeds"], range(d["quality_cases_per_seed_per_task"]), [1]
        )
    else:
        grid = itertools.product(
            [17], [0], range(1, (1 if quality else p["repetitions"]) + 1)
        )
    for shift, (seed, number, index) in enumerate(grid):
        offset = shift % len(settings)
        for arm, start in settings[offset:] + settings[:offset]:
            budget = d["quality_output_budget"] if quality else p["output_budget"]
            case = {
                "workload": workload,
                "case_id": number,
                "seed": seed,
                "target_total_tokens": size,
                "prefix_tokens": size - budget - SUFFIX,
                "suffix_tokens": SUFFIX,
                "output_budget": budget,
                "sessions": p.get("sessions", 1),
                "active_decoders": p.get("active_decoders_by_workload", {}).get(
                    workload, 1
                ),
            }
            case["fixture_sha256"] = fingerprint([digest(LAB / "corpus.py"), case])
            case["start"] = start
            patched = arm == "hkv_disk"
            tuning = {
                "prefill_chunk": d["prefill_chunk"],
                "decode": d["decode"],
                "speculation": d["speculation"],
                "hot_tokens": d["hkv_hot_tokens"] if patched else 0,
                "refresh_every": d["hkv_refresh_every"] if patched else 0,
                "kv_format": {"hkv_disk": "mixed", "stock_quantized": "int8"}.get(
                    arm, "native"
                ),
            }
            quantized = (
                {"bits": 8, "group": 64, "activation": 0}
                if arm == "stock_quantized"
                else {}
            )
            tuning["profile_sha256"] = fingerprint([arm, tuning, quantized])
            yield {
                "schema": "cloak-hkv-trial/1",
                "group_id": group,
                "trial_index": index,
                "arm": arm,
                "status": "skipped",
                "reason": "missing_pin",
                "case": case,
                "identity": None,
                "tuning": tuning,
                "quality": None,
                "metrics": dict.fromkeys(SCHEMA["metrics"]["required"]),
                "cleanup": "not_started",
            }


def identity(row, env):
    if env:
        keys = [
            "cloak_commit",
            "host_os",
            "arch",
            "chip",
            "os_version",
            "memory_bytes",
            "model_sha256",
            "tokenizer_sha256",
            "template_sha256",
            "model_limit",
        ]
        data = {k: env[k] for k in keys}
        numeric = re.match(r"\d+\.\d+\.\d+", env["mlx_lm"])[0]
        data.update(
            engine="mlx_lm",
            engine_version=numeric,
            weight_format="mlx4",
            environment_sha256=fingerprint(env),
        )
    else:
        data = {
            "engine": "fixture",
            "engine_version": "0",
            "weight_format": "fixture",
            "host_os": "fixture",
            "arch": "fixture",
            "chip": "fixture",
            "memory_bytes": 1 << 30,
            "os_version": "0",
            "model_limit": 1048576,
            "cloak_commit": PLAN["cloak_base"],
            "model_sha256": fingerprint("fake"),
            "template_sha256": fingerprint("template"),
            "tokenizer_sha256": fingerprint("bytes"),
            "environment_sha256": fingerprint("example"),
        }
    data["hkv_commit"] = PLAN["hkv_commit"] if row["arm"] == "hkv_disk" else None
    return data


def attempt(row, opts, root, env, weight_size, stop, failure):
    row["source"] = "fixture" if opts.mock else "lab"
    info = identity(row, env)
    try:
        if failure:
            raise Stop(failure.reason, failure.status)
        admit(row, env, weight_size, root[0])
        execute(opts, root, row, env, info, stop)
    except Stop as exc:
        row.update(reason=exc.reason, status=exc.status)
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        RuntimeError,
        OverflowError,
        subprocess.SubprocessError,
    ):
        row.update(reason="worker_failed", status="failed")
    if "input_ids_sha256" in info:
        row["identity"] = info
    else:
        # Startup stopped before input identity was established. No model trial started.
        row["cleanup"] = "not_started"
    return row


def write_new(path, value):
    with path.open("xb") as f:
        f.write(canonical(value) + b"\n")
        f.flush()
        os.fsync(f.fileno())


def measure(opts, root, stop):
    p = PLAN["profiles"][opts.profile]
    workloads = [opts.workload] if opts.workload else p["workloads"]
    sizes = [opts.target] if opts.target else p["target_total_tokens"]
    group = secrets.token_hex(16)
    env, weights, failure = None, 0, None
    try:
        env, weights = prepare(opts)
        if not opts.mock or opts.check_sandbox:
            probe = next(trials(group, opts.profile, sizes[0], workloads[0]))
            execute(opts, root, probe, None, {}, stop, probe=True)
    except Stop as reason:
        failure = reason
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        LookupError,
        ImportError,
        RuntimeError,
        subprocess.SubprocessError,
    ):
        failure = Stop("missing_pin")
    write_new(opts.output / "plan.json", dict(PLAN, profiles={opts.profile: p}))
    for size in sizes:
        sequence = itertools.chain.from_iterable(
            trials(group, opts.profile, size, workload) for workload in workloads
        )
        report = opts.output / f"{opts.profile}-{size}.ndjson"
        flags = {
            "budget_exceeded": False,
            "power_changed": False,
            "sustained_swap": False,
        }
        warmed, unavailable, counts, written = set(), {}, {}, 0
        with report.open("xb", buffering=0) as file:
            for row in sequence:
                if stop.is_set():
                    row.update(
                        source="fixture" if opts.mock else "lab",
                        status="cancelled",
                        reason="cancelled",
                    )
                else:
                    arm = row["arm"]
                    if (
                        p["warmups"]
                        and arm not in (warmed | unavailable.keys())
                        and not failure
                        and not opts.mock_fault
                    ):
                        warm = attempt(
                            copy.deepcopy(row), opts, root, env, weights, stop, failure
                        )
                        if warm["status"] == "ok":
                            warmed.add(arm)
                        else:
                            unavailable[arm] = Stop(warm["reason"], warm["status"])
                    attempt(
                        row,
                        opts,
                        root,
                        env,
                        weights,
                        stop,
                        failure or unavailable.get(arm),
                    )
                code = row["reason"] or row["status"]
                counts[code] = counts.get(code, 0) + 1
                flags["budget_exceeded"] |= code == "budget"
                flags["power_changed"] |= code == "policy"
                flags["sustained_swap"] |= row["metrics"].get(
                    "swap_growth_bytes"
                ) is not None and (row["metrics"]["swap_growth_bytes"] >= 128 << 20)
                blob = canonical(row) + b"\n"
                written += len(blob)
                limits = PLAN["defaults"]
                check(
                    len(blob) <= limits["trial_max_bytes"]
                    and written <= limits["report_max_bytes"]
                    and sum(counts.values()) <= limits["max_rows"],
                    "io_error",
                )
                check(file.write(blob) == len(blob), "io_error")
                os.fsync(file.fileno())
                if (
                    stop.is_set()
                    or row["status"] == "cancelled"
                    or code == "cleanup_failed"
                ):
                    stop.set()
                    break
                if code in (
                    "worker_failed",
                    "timeout",
                    "invalid_state",
                    "policy",
                    "changed_identity",
                    "missing_metric",
                ):
                    unavailable[arm] = Stop(code)
        if env:
            write_new(
                report.with_suffix(".evidence.json"),
                dict(
                    schema="cloak-hkv-run/1",
                    group_id=group,
                    profile=opts.profile,
                    report_sha256=digest(report),
                    environment=env,
                    completed_warmups=len(warmed),
                    **flags,
                ),
            )
        print(
            json.dumps(
                {
                    "report": report.name,
                    "source": "fixture" if opts.mock else "lab",
                    "counts": counts,
                },
                sort_keys=True,
            ),
            flush=True,
        )
        if stop.is_set():
            return 130
    return 0


def main():
    opts = parse()
    stop = threading.Event()
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: stop.set())
    os.umask(0o077)
    with campaign() as root:
        opts.output.mkdir(mode=0o700)
        return measure(opts, root, stop)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, Stop) as exc:
        print(
            json.dumps({"error": exc.reason if isinstance(exc, Stop) else "io_error"})
        )
        sys.exit(4)
