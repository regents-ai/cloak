"""Optional Apple Silicon experiment. Imported only after the OS isolation probe succeeds."""

import gc
import itertools
import math
import os
import threading
import time
from pathlib import Path

import mlx.core as mx
from corpus import decode, fingerprint, ids_hash, score
from mlx_lm.models import cache as stock_cache
from mlx_lm.utils import load_model, load_tokenizer
from palimpsest.mlx_x0 import qwen4_hkv as qwen
from preflight import Stop, check, digest, native_versions


def micros():
    return time.monotonic_ns() // 1000


def probe():
    native_versions()
    from horizonkv import attach, load_session, save_session
    from mlx_lm.models import qwen4_exp

    check(
        all(callable(f) for f in (qwen4_exp.Model, attach, load_session, save_session)),
        "unsupported",
    )
    check(mx.metal.is_available(), "unsupported")
    check(int(mx.sum(mx.arange(3)).item()) == 3, "unsupported")
    mx.synchronize()


def tokenizer():
    probe()
    qwen.register_qwen4_mlx()
    return load_tokenizer(
        Path(os.environ["MODEL"]),
        {"trust_remote_code": False, "local_files_only": True},
    )


class Traffic:
    """Count transferred bytes, including partial calls retried by HorizonKV."""

    def __init__(self):
        self.read = self.written = 0
        self.lock = threading.Lock()

    def __getattr__(self, name):
        return getattr(os, name)

    def pread(self, fd, n, offset):
        data = os.pread(fd, n, offset)
        with self.lock:
            self.read += len(data)
        return data

    def pwrite(self, fd, data, offset):
        size = os.pwrite(fd, data, offset)
        with self.lock:
            self.written += size
        return size


def checkpoint_files(used, prefix):
    """The caller supplies no path. Verify every layer file before the upstream loader opens it."""
    base = Path.cwd()
    entries = [Path("prompt.safetensors")]
    if used:
        info = decode(Path("snapshot/meta.json").read_bytes())
        entries = [Path("snapshot/meta.json"), Path("snapshot/state.npz")]
        check(
            info["version"] == 2
            and info["format"] == "horizonkv_qwen4_session"
            and len(info["layers"]) == 40,
            "invalid_state",
        )
        for index, layer in enumerate(info["layers"]):
            check(layer["layer_idx"] == index, "invalid_state")
            if layer["type"] == "linear_arrays":
                continue
            check(
                layer["type"] == "hkv_full_attn" and layer["offset"] == prefix,
                "invalid_state",
            )
            # v2 snapshots own all three files, independently of the live block directory.
            block = f"L{index:02d}"
            check(layer["rel_disk_prefix"] == block, "invalid_state")
            entries.extend(
                Path("snapshot", block + ext) for ext in (".idx", ".kv", ".sbox")
            )
        check(len(entries) == 32, "invalid_state")
    facts = []
    for path in entries:
        path = base / path
        check(
            path.resolve(strict=True) == path
            and path.is_relative_to(base)
            and path.is_file(),
            "invalid_state",
        )
        meta = path.stat()
        # Short prefixes may end before the first complete super-box.
        check(
            meta.st_nlink == 1 and (meta.st_size > 0 or path.suffix == ".sbox"),
            "invalid_state",
        )
        facts.append([str(path.relative_to(base)), meta.st_size, digest(path)])
    return fingerprint(facts)


def disk_layers(cache):
    return [layer for layer in cache if isinstance(layer, qwen.HorizonQwen4LayerCache)]


def state_size(layer):
    return int(getattr(layer, "nbytes", 0))


def advance(model, cache, tokens):
    logits = model(mx.array([tokens]), cache=cache)
    mx.eval(logits, [layer.state for layer in cache])
    return logits


def feed(model, cache, seq, chunk):
    for offset in range(0, len(seq), chunk):
        logits = advance(model, cache, seq[offset : offset + chunk])
    mx.synchronize()
    return logits


def generate(model, cache, logits, tok, limit, continuation_only=False):
    ids, times = [], []
    layers = disk_layers(cache)
    visible = None
    before = [layer._refresh_count for layer in layers]
    for _ in range(limit):
        token = int(mx.argmax(logits[0, -1]).item())
        mx.synchronize()
        ts = micros()
        if token in tok.eos_token_ids:
            break
        ids.append(token)
        times.append(ts)
        if visible is None:
            text = tok.decode(ids, skip_special_tokens=True)
            if text.strip().strip("\ufffd").strip():
                visible = micros()
        if len(ids) == limit:
            break
        logits = advance(model, cache, [token])
    # Each attention layer refreshes on the same step. Count the step once, outside the timed loop.
    refreshes = {layer._refresh_count - start for layer, start in zip(layers, before)}
    check(len(refreshes) <= 1, "invalid_state")
    if continuation_only:
        check(len(ids) == 32, "incomplete_output")
        return ids_hash(ids)
    if not times or not visible:
        raise Stop("incomplete_output", "truncated")
    gaps = sorted(b - a for a, b in itertools.pairwise(times))
    return ids, {
        "first_generated_us": times[0],
        "first_visible_us": visible,
        "decode_span_us": times[-1] - times[0],
        "generated_tokens": len(ids),
        "refresh_count": next(iter(refreshes), 0),
        "gap_p95_us": gaps[math.ceil(0.95 * len(gaps)) - 1] if gaps else None,
        "gap_max_us": gaps[-1] if gaps else None,
    }


def execute(req, inputs, tok, send, bind, verify):
    from horizonkv import attach, cache_stats, close_cache, load_session, save_session

    case = req["case"]
    if case["active_decoders"] > 1:
        # The pinned attention adapter is B=1. Serial loops cannot establish simultaneous throughput.
        raise Stop("unsupported")
    used = req["arm"] == "hkv_disk"
    traffic = Traffic()
    if used:
        qwen.os = traffic
    chunk = req["tuning"]["prefill_chunk"]
    root = Path.cwd()
    send("stage", name="load")
    mx.synchronize()
    mx.reset_peak_memory()
    start = micros()
    model, _ = load_model(Path(os.environ["MODEL"]))
    mx.eval(model.parameters())
    check(
        len(model.layers) == 40 and not hasattr(model, "_horizonkv_info"), "unsupported"
    )
    if used:
        attach(model, nvme_dir=root / "blocks", hot_window=512, refresh_interval=32)
        info = model._horizonkv_info
        check(info["family"] == "qwen4" and info["patched_layers"] == 10, "unsupported")
    mx.synchronize()
    metrics = {"load_us": micros() - start}

    def fresh():
        state = stock_cache.make_prompt_cache(model)
        if used:
            layers = disk_layers(state)
            check(
                len(layers) == 10 and all(layer.is_disk for layer in layers),
                "unsupported",
            )
        elif req["arm"] == "stock_quantized":
            # Native quantization only. Never quantize the indexer or flat-map an unsupported hybrid cache.
            for i, layer in enumerate(model.layers):
                if layer.layer_type == "full_attention":
                    pair = state[i]
                    check(
                        isinstance(pair, stock_cache.CacheList)
                        and len(pair.caches) == 2
                        and isinstance(pair[0], stock_cache.KVCache),
                        "unsupported",
                    )
                    state[i] = stock_cache.CacheList(
                        pair[0].to_quantized(group_size=64, bits=8), pair[1]
                    )
        return state

    prefix = case["prefix_tokens"]
    restored = case["start"] in ("restart", "reopen")
    checkpoint = req.get("checkpoint")
    reference = None
    if case["workload"] == "resume" and checkpoint is None:
        send("stage", name="control")
        uninterrupted = fresh()
        feed(model, uninterrupted, inputs[0][:prefix], chunk)
        logits = feed(model, uninterrupted, inputs[0][prefix:], chunk)
        reference = generate(model, uninterrupted, logits, tok, 32, True)
        if used:
            close_cache(uninterrupted)
        del logits, uninterrupted
        gc.collect()
        mx.clear_cache()
    if restored and checkpoint is None:
        send("stage", name="prefill")
        state = fresh()
        feed(model, state, inputs[0][:prefix], chunk)
        send("stage", name="save")
        started = micros()
        if used:
            save_session(state, root / "snapshot")
            close_cache(state)
        else:
            try:
                stock_cache.save_prompt_cache("prompt.safetensors", state)
            except (ValueError, TypeError, AttributeError, NotImplementedError):
                raise Stop("unsupported") from None
        del state
        gc.collect()
        mx.clear_cache()
        mx.synchronize()
        checkpoint = {
            "key": bind(inputs, req["scope"], prefix),
            "reference": reference,
            "files": checkpoint_files(used, prefix),
            "save_us": micros() - started,
            "written": traffic.written,
            "read": traffic.read,
        }
        if case["start"] == "restart":
            send("saved", checkpoint=checkpoint)
            return
        req["start_us"] = micros()
        send("stage", name="reopening")
    if restored:
        send("stage", name="open")
        started = micros()
        verify(req, inputs, checkpoint["key"])
        check(checkpoint_files(used, prefix) == checkpoint["files"], "changed_identity")
        state = (
            load_session(root / "snapshot", refresh_interval=32)
            if used
            else stock_cache.load_prompt_cache("prompt.safetensors")
        )
        check(len(state) == 40, "invalid_state")
        if used:
            layers = disk_layers(state)
            check(
                len(layers) == 10
                and all(c.offset == prefix and c.is_disk for c in layers),
                "invalid_state",
            )
        else:
            check(
                all(
                    state[i][0].offset == prefix
                    for i, layer in enumerate(model.layers)
                    if layer.layer_type == "full_attention"
                ),
                "invalid_state",
            )
        mx.eval([layer.state for layer in state])
        mx.synchronize()
        reference = checkpoint["reference"]
        metrics.update(save_us=checkpoint["save_us"], open_us=micros() - started)
        if case["start"] == "restart":
            traffic.read, traffic.written = checkpoint["read"], checkpoint["written"]
        caches = [state]
    else:
        caches = [fresh() for _ in inputs]
    send("stage", name="prefill")
    mx.synchronize()
    accepted = micros()
    pending = []
    for seq, state in zip(inputs, caches, strict=True):
        if not restored:
            feed(model, state, seq[:prefix], chunk)
        pending.append(feed(model, state, seq[prefix:], chunk)[:, -1:, :])
    metrics.update(
        prefill_us=micros() - accepted,
        reused_prefix_tokens=prefix if restored else 0,
        evaluated_prefix_tokens=0 if restored else prefix,
    )
    send("stage", name="decode")
    for i, (state, logits) in enumerate(zip(caches, pending, strict=True)):
        ids, timing = generate(model, state, logits, tok, case["output_budget"])
        if (
            case["workload"] in ("sustained", "switch")
            and len(ids) < case["output_budget"]
        ):
            raise Stop("incomplete_output", "truncated")
        if i == 0:
            answer = tok.decode(ids, skip_special_tokens=True)
            continuation = (
                None
                if not reference
                else len(ids) >= 32 and ids_hash(ids[:32]) == reference
            )
            if reference and len(ids) < 32:
                raise Stop("incomplete_output", "truncated")
            quality = score(case, answer, continuation)
            timing["end_to_end_visible_us"] = (
                timing["first_visible_us"] - req["start_us"]
            )
            for field in ("first_generated_us", "first_visible_us"):
                timing[field] -= accepted
            metrics.update(timing)
    mx.synchronize()
    metrics.update(
        mlx_active_bytes=mx.get_active_memory(), mlx_peak_bytes=mx.get_peak_memory()
    )
    flat = [layer for cache in caches for layer in cache]
    if used:
        layers = disk_layers(flat)
        check(
            all(c.is_disk and c.n_blocks > 0 for c in layers) and traffic.written > 0,
            "missing_metric",
        )
        check(
            case["workload"] != "sustained" or metrics["refresh_count"] >= 2,
            "missing_metric",
        )
        # In v0.2.1 gpu_kv_bytes already includes the live decode working set.
        stats = cache_stats(layers)
        metrics.update(
            hot_kv_bytes=stats["hot_kv_bytes"],
            decode_kv_bytes=stats["working_set_bytes"],
            index_ram_bytes=stats["l4_host_bytes"],
            other_state_bytes=sum(
                state_size(c)
                for c in flat
                if not isinstance(c, qwen.HorizonQwen4LayerCache)
            ),
            logical_read_bytes=traffic.read,
            logical_write_bytes=traffic.written,
        )
        for state in caches:
            close_cache(state)
    else:
        metrics["hot_kv_bytes"] = sum(
            state_size(c) for c in flat if isinstance(c, stock_cache.CacheList)
        )
        metrics["other_state_bytes"] = sum(
            state_size(c) for c in flat if not isinstance(c, stock_cache.CacheList)
        )
    send("result", metrics=metrics, quality=quality)
