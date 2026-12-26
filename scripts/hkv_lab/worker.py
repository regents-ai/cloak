"""Private trial protocol. Receives only preselected dimensions and a run-local recovery binding."""

import errno
import os
import socket
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
if __name__ == "__main__":
    sys.path.insert(0, str(HERE))

from corpus import (
    FakeTokenizer,
    build,
    canonical,
    decode,
    fingerprint,
    ids_hash,
    render,
    score,
)
from preflight import Stop, check

MAX_FRAME = 4096


def send(event, **data):
    packet = canonical({"event": event, **data}) + b"\n"
    check(len(packet) <= MAX_FRAME, "invalid_state")
    sys.stdout.buffer.write(packet)
    sys.stdout.buffer.flush()


def restricted():
    for probe in (
        lambda: Path("../denied").read_bytes(),
        lambda: Path("../write-denied").touch(exist_ok=False),
    ):
        try:
            probe()
        except OSError as exc:
            check(exc.errno in (errno.EPERM, errno.EACCES), "policy")
        else:
            raise Stop("policy")
    try:
        with socket.socket() as channel:
            channel.bind(("127.0.0.1", 0))
    except OSError as exc:
        check(exc.errno in (errno.EPERM, errno.EACCES), "policy")
    else:
        raise Stop("policy")


def bind(inputs, scope, prefix):
    return fingerprint([scope, [ids_hash(seq[:prefix]) for seq in inputs]])


def verify_checkpoint(request, inputs, key):
    scope = request["scope"]
    prefix = request["case"]["prefix_tokens"]
    check(key == bind(inputs, scope, prefix), "changed_identity")
    check(key != bind(inputs, scope + "x", prefix), "invalid_state")
    changed = [seq.copy() for seq in inputs]
    changed[0][0] ^= 1
    check(key != bind(changed, scope, prefix), "invalid_state")


def synthetic(request, inputs):
    """Use a file for the fake checkpoint to exercise actual process lifetimes and cleanup."""
    case, fault = request["case"], request["fault"]
    count = case["prefix_tokens"]
    source = inputs[0]
    marker = Path("checkpoint")
    key = bind(inputs, request["scope"], count)
    if fault == "bad_frame":
        sys.stdout.buffer.write(b"!" * (MAX_FRAME + 1))
        sys.stdout.buffer.flush()
        return
    if fault == "fail":
        sys.exit(1)
    if fault == "stall":
        time.sleep(60)
    if fault == "exit":
        os._exit(0)
    patched = request["arm"] == "hkv_disk"
    restored = case["start"] in ("restart", "reopen")
    send("stage", name="prefill")
    prefix = ids_hash(source[:count])
    reference = fingerprint([prefix, ids_hash(source[count:]), 32])
    if restored:
        if "checkpoint" not in request:
            send("stage", name="save")
            marker.write_bytes(canonical([key, prefix]))
            if case["start"] == "restart":
                send(
                    "saved",
                    checkpoint={"key": key, "reference": reference, "save_us": 150},
                )
                return
        send("stage", name="open")
        expected = request.get("checkpoint", {"key": key, "reference": reference})
        if fault == "wrong_scope":
            request["scope"] += "_"
        verify_checkpoint(request, inputs, expected["key"])
        check(
            not marker.is_symlink() and decode(marker.read_bytes()) == [key, prefix],
            "changed_identity",
        )
        check(reference == expected["reference"], "changed_identity")
    send("stage", name="decode")
    n = case["output_budget"]
    if fault == "early_eos":
        raise Stop("incomplete_output", "truncated")
    delay = 30_000 if patched else 25_000
    first = 3_000 if restored else 300_000
    stats = {
        "load_us": 1000,
        "prefill_us": first - 1,
        "first_generated_us": first,
        "first_visible_us": first + 1,
        "end_to_end_visible_us": first + 3000,
        "decode_span_us": (n - 1) * delay,
        "generated_tokens": n,
        "reused_prefix_tokens": count if restored else 0,
        "evaluated_prefix_tokens": 0 if restored else count,
        "gap_p95_us": delay,
        "gap_max_us": delay,
        "refresh_count": (n - 1 + 31) // 32 if patched else 0,
        "worker_peak_bytes": (12 if patched else 16) << 20,
        "worker_tree_peak_bytes": (14 if patched else 18) << 20,
        "disk_peak_bytes": marker.stat().st_size if restored else 0,
        "sample_interval_us": 20000,
    }
    if restored:
        stats.update(save_us=150, open_us=100)
    answer = canonical(build(case)[2]).decode()
    if fault == "wrong_answer":
        answer = "bad " + answer
    quality = score(case, answer, True if case["workload"] == "resume" else None)
    send("result", metrics=stats, quality=quality)


def watch_supervisor(parent):
    while os.getppid() == parent and parent != 1:
        time.sleep(1)
    os._exit(130)


def main():
    request = decode(sys.stdin.buffer.readline(MAX_FRAME + 1))
    if request["restricted"]:
        restricted()
    if os.name == "posix":
        threading.Thread(
            target=watch_supervisor, args=(os.getppid(),), daemon=True
        ).start()
    send("ready", pid=os.getpid(), scope=request["scope"])
    if request.get("probe"):
        if not request["mock"]:
            import mlx_worker

            mlx_worker.probe()
        send("probed")
        return
    if request["mock"]:
        tokenizer = FakeTokenizer()
    else:
        import mlx_worker

        tokenizer = mlx_worker.tokenizer()
    case = request["case"]
    inputs = [render(case, tokenizer, slot) for slot in range(case["sessions"])]
    send("inputs", digest=fingerprint([ids_hash(seq) for seq in inputs]))
    if request["mock"]:
        synthetic(request, inputs)
    else:
        mlx_worker.execute(request, inputs, tokenizer, send, bind, verify_checkpoint)


if __name__ == "__main__":
    try:
        main()
    except Stop as failure:
        send("stop", status=failure.status, reason=failure.reason)
    except (KeyboardInterrupt, BrokenPipeError):
        sys.exit(130)
    except (
        OSError,
        ImportError,
        RuntimeError,
        LookupError,
        ArithmeticError,
        AttributeError,
        TypeError,
        ValueError,
        AssertionError,
    ):
        send("stop", status="failed", reason="worker_failed")
