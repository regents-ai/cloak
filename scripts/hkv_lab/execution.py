"""Private process lifetime, sandbox, bounded messages and owned trial scratch."""

import contextlib
import os
import queue
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from corpus import canonical, decode
from preflight import CONTRACTS, LAB, SCHEMA, Stop, check
from sampler import Sampler
from worker import MAX_FRAME

SANDBOX = """(version 1)
(deny default)
(import "dyld-support.sb")
(allow process-exec process-info-pidinfo)
(deny process-fork)
(allow sysctl-read mach-lookup iokit-open ipc-posix-shm)
(allow file-read-metadata)
(allow file-read* file-map-executable
    (subpath "/System/Library") (subpath "/usr") (subpath "/Library/Apple") (subpath "/Library/Frameworks")
    (subpath "/private/var/db/dyld") (subpath "/private/var/db/timezone") (subpath "/dev")
    (subpath (param "PY")) (subpath (param "ENV")) (subpath (param "CODE")) (subpath (param "PLAN"))
    (subpath (param "MODEL")) (subpath (param "SCRATCH")))
(allow file-write* (subpath (param "SCRATCH")) (literal "/dev/null"))
(deny network*)
"""


def stop_reason(ok, reason="invalid_state"):
    if not ok:
        raise Stop(reason, "failed")


def private_dir(path):
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    check(stat.S_ISDIR(info.st_mode) and path == path.resolve(), "policy")
    if os.name == "posix":
        check(info.st_uid == os.getuid() and not info.st_mode & 0o077, "policy")


@contextlib.contextmanager
def campaign():
    uid = str(os.getuid()) if hasattr(os, "getuid") else "local"
    parent = Path(tempfile.gettempdir())
    if sys.platform == "darwin":
        # Keep Metal's compiler cache inside the same disposable tree as the KV files.
        location = subprocess.run(
            ["/usr/bin/getconf", "DARWIN_USER_CACHE_DIR"],
            check=False,
            env={},
            capture_output=True,
            text=True,
        )
        parent = Path(location.stdout.strip())
        check(
            location.returncode == 0 and parent.is_absolute() and parent.is_dir(),
            "policy",
        )
    root = parent.resolve() / ("cloak-hkv-lab-" + uid)
    private_dir(root)
    flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(root / "campaign.lock", flags, 0o600)
    try:
        try:
            if os.name == "nt":
                import msvcrt

                msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Stop("locked") from None
        for path in root.iterdir():
            if (
                not re.fullmatch("trial-[0-9a-f]{32}", path.name)
                or path.is_symlink()
                or not path.is_dir()
            ):
                continue
            owner = path / "owned"
            if owner.is_symlink() or not owner.is_file() or owner.stat().st_size > 96:
                continue
            if owner.read_bytes() == ("cloak-hkv-trial/1:" + path.name).encode():
                remove_trial(path)
        # A surviving Unix worker inherits this same lock until it exits.
        yield root, fd
    finally:
        os.close(fd)


def remove_trial(path):
    if path.is_symlink() or not path.is_dir():
        raise Stop("cleanup_failed", "failed")
    shutil.rmtree(path)
    stop_reason(not os.path.lexists(path), "cleanup_failed")


def scratch(root, scope):
    path = root / ("trial-" + scope)
    path.mkdir(mode=0o700)
    (path / "owned").write_bytes(("cloak-hkv-trial/1:" + path.name).encode())
    (path / "denied").write_bytes(b"not accessible to the worker")
    location = path / "worker"
    location.mkdir(mode=0o700)
    return location


def launch(opts, cwd, restricted, fd):
    model = opts.model_root or cwd
    env = {
        "HOME": str(cwd),
        "TMPDIR": str(cwd),
        "TMP": str(cwd),
        "TEMP": str(cwd),
        "MODEL": str(model),
        "HF_HOME": str(cwd),
        "HF_HUB_OFFLINE": "1",
        "HF_HUB_DISABLE_TELEMETRY": "1",
        "HF_HUB_DISABLE_XET": "1",
        "TRANSFORMERS_OFFLINE": "1",
        "DO_NOT_TRACK": "1",
        "TOKENIZERS_PARALLELISM": "false",
        "PATH": os.defpath,
        "OMP_NUM_THREADS": "1",
        "OPENBLAS_NUM_THREADS": "1",
    }
    if os.name == "nt":
        env["SystemRoot"] = os.environ["SystemRoot"]
    cmd = [sys.executable, "-IBu", str(LAB / "worker.py")]
    if restricted:
        runner = Path("/usr/bin/sandbox-exec")
        check(sys.platform == "darwin" and runner.is_file(), "policy")
        env["DIRHELPER_USER_DIR_SUFFIX"] = str(cwd.relative_to(cwd.parents[2]))
        locations = {
            "PY": Path(sys.base_prefix),
            "ENV": Path(sys.prefix),
            "CODE": LAB,
            "PLAN": CONTRACTS,
            "MODEL": model,
            "SCRATCH": cwd,
        }
        params = [
            arg
            for key, value in locations.items()
            for arg in ("-D", f"{key}={value.resolve()}")
        ]
        cmd = [str(runner), *params, "-p", SANDBOX, *cmd]
    return subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        close_fds=True,
        pass_fds=(fd,) if os.name == "posix" else (),
        start_new_session=os.name == "posix",
    )


def finish(child):
    for sig in ("wait", "terminate", "kill"):
        if sig != "wait" and child.poll() is None:
            with contextlib.suppress(ProcessLookupError):
                getattr(child, sig)()
        try:
            return child.wait(timeout=0.45 if sig != "kill" else 2)
        except subprocess.TimeoutExpired:
            continue
    raise Stop("cleanup_failed", "failed")


def frames(pipe, channel):
    try:
        for _ in range(32):
            packet = pipe.readline(MAX_FRAME + 1)
            if not packet:
                channel.put(None)
                return
            if len(packet) > MAX_FRAME or not packet.endswith(b"\n"):
                break
            msg = decode(packet)
            if not isinstance(msg, dict):
                break
            channel.put(msg)
    except (OSError, ValueError, RecursionError):
        pass
    channel.put({"event": "invalid"})


def monitor(proc, req, opts, stop, end, sampler, identity):
    channel = queue.Queue(maxsize=34)
    if sampler:
        sampler.attach(proc.pid)
    reader = threading.Thread(target=frames, args=(proc.stdout, channel), daemon=True)
    reader.start()
    proc.stdin.write(canonical(req) + b"\n")
    proc.stdin.close()
    deadline = time.monotonic() + min(opts.timeout, 120)
    ready = inputs = False
    completed = None
    stages = set()
    next_sample = time.monotonic()
    host = None
    errors = []

    def check_host():
        try:
            sampler.host()
        except Stop as err:
            errors.append(err)
        except (
            OSError,
            subprocess.SubprocessError,
            ValueError,
            KeyError,
            RuntimeError,
        ):
            errors.append(Stop("missing_metric"))

    while True:
        now = time.monotonic()
        if stop.is_set():
            raise Stop("cancelled", "cancelled")
        if now >= min(end, deadline):
            raise Stop("timeout", "failed")
        if sampler and now >= next_sample:
            if sampler.sample() and (not host or not host.is_alive()):
                host = threading.Thread(target=check_host, daemon=True)
                host.start()
            next_sample = now + 0.02
        if errors:
            raise errors[0]
        try:
            packet = channel.get(timeout=0.015)
        except queue.Empty:
            continue
        if packet is None:
            break
        stop_reason(completed is None)
        tag = packet.get("event")
        if tag == "stop":
            valid = packet.get("status") in ("skipped", "truncated", "failed")
            stop_reason(
                valid
                and packet.get("reason")
                and packet["reason"] in SCHEMA["reason"]["enum"]
            )
            raise Stop(packet["reason"], packet["status"])
        if not ready:
            stop_reason(
                packet == {"event": "ready", "pid": proc.pid, "scope": req["scope"]},
                "changed_identity",
            )
            ready = True
        elif tag == "probed" and req.get("probe"):
            completed = packet
        elif tag == "inputs" and not inputs:
            value = packet["digest"]
            stop_reason(re.fullmatch("[a-f0-9]{64}", value))
            stop_reason(
                identity.setdefault("input_ids_sha256", value) == value,
                "changed_identity",
            )
            inputs = True
        elif tag == "stage" and inputs:
            name = packet["name"]
            stop_reason(
                name not in stages
                and name
                in ("control", "load", "save", "open", "reopening", "prefill", "decode")
                or name == "prefill"
                and "open" in stages
                and "decode" not in stages
            )
            stages.add(name)
            deadline = now + (
                opts.prefill_timeout if name in ("prefill", "control") else opts.timeout
            )
        elif inputs and tag in ("result", "saved"):
            stop_reason(("decode" in stages) if tag == "result" else ("save" in stages))
            completed = packet
        else:
            raise Stop("invalid_state", "failed")
    if host:
        host.join(timeout=1)
        stop_reason(not host.is_alive(), "missing_metric")
    if errors:
        raise errors[0]
    stop_reason(completed and finish(proc) == 0, "worker_failed")
    return completed


def execute(opts, root, row, env, identity, stop, probe=False):
    root, fd = root
    scope = secrets.token_hex(16)
    restricted = not opts.mock or opts.check_sandbox
    request = {
        "mock": opts.mock,
        "restricted": restricted,
        "probe": probe,
        "scope": scope,
        "fault": opts.mock_fault,
        "arm": row["arm"],
        "case": row["case"],
        "tuning": row["tuning"],
    }
    end = time.monotonic() + opts.total_timeout
    cwd = scratch(root, scope)
    try:
        sampler = Sampler(env, cwd) if env and not probe else None
        old_pid = None
        for _ in range(2):
            request["start_us"] = time.monotonic_ns() // 1000
            proc = launch(opts, cwd, restricted, fd)
            try:
                stop_reason(proc.pid != old_pid, "changed_identity")
                packet = monitor(proc, request, opts, stop, end, sampler, identity)
            finally:
                finish(proc)
                proc.stdin.close()
                proc.stdout.close()
            if stop.is_set():
                raise Stop("cancelled", "cancelled")
            if packet["event"] == "probed" and probe:
                return
            restart = row["case"]["start"] == "restart" and old_pid is None
            if not restart:
                stop_reason(packet["event"] == "result" and not probe)
                metrics = packet["metrics"]
                stop_reason(set(metrics) <= row["metrics"].keys())
                stop_reason(
                    all(
                        v is None or (type(v) is int and 0 <= v < 2**53)
                        for v in metrics.values()
                    )
                )
                quality = packet["quality"]
                if quality is not None:
                    stop_reason(type(quality) is dict)
                    stop_reason(
                        set(quality)
                        == {"passed", "critical_errors", "continuation_match"}
                    )
                    stop_reason(
                        type(quality["passed"]) is int
                        and quality["passed"] in (0, 1)
                        and type(quality["critical_errors"]) is int
                        and 0 <= quality["critical_errors"] <= 10
                        and (
                            quality["continuation_match"] is None
                            or type(quality["continuation_match"]) is bool
                        )
                    )
                if sampler:
                    metrics.update(sampler.metrics())
                row["metrics"].update(metrics)
                row.update(status="ok", reason=None, quality=quality)
                return
            stop_reason(packet["event"] == "saved")
            old_pid = proc.pid
            checkpoint = packet["checkpoint"]
            allowed = {"key", "reference", "files", "read", "written", "save_us"}
            stop_reason(set(checkpoint) <= allowed)
            for name in checkpoint:
                value = checkpoint[name]
                stop_reason(
                    re.fullmatch("[a-f0-9]{64}", value)
                    if name in ("key", "reference", "files")
                    else type(value) is int and 0 <= value < 2**53
                )
            request["checkpoint"] = checkpoint
            if stop.is_set() or opts.mock_fault == "interrupt_save":
                raise Stop("cancelled", "cancelled")
        raise Stop("invalid_state", "failed")
    finally:
        try:
            remove_trial(cwd.parent)
            if opts.mock_fault == "cleanup":
                raise Stop("cleanup_failed", "failed")
            row["cleanup"] = "clean"
        except (OSError, Stop):
            row["cleanup"] = "failed"
            raise Stop("cleanup_failed", "failed") from None
