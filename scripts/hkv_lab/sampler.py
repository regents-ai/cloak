"""macOS sampling of only the launched child and its descendants; synthetic runs use no OS metrics."""

import ctypes as c
import os
import shutil
import time

from preflight import GIB, Stop, check, command, power


def disk_free(path):
    return shutil.disk_usage(path).free


def idle():
    processes = command("/bin/ps", "-A", "-o", "comm=")
    tokens = (
        "llama-server",
        "mlx_lm.server",
        "mlx-serve",
        "rustc",
        "cargo",
        "ollama runner",
        "cloak-worker-",
        "tensorfold",
        "xcodebuild",
        "python3.12 -m mlx",
    )
    return not any(t in processes.lower() for t in tokens)


def available():
    # Don't count memory that the OS might reclaim by swapping the user's applications.
    usage = command("/usr/bin/vm_stat")
    counters = {
        k.strip(): int(v.strip().strip("."))
        for line in usage.splitlines()[1:]
        if ":" in line
        for k, v in [line.split(":", 1)]
        if v.strip().strip(".").isdigit()
    }
    pages = sum(
        counters[k] for k in ("Pages free", "Pages speculative", "Pages inactive")
    )
    return os.sysconf("SC_PAGE_SIZE") * pages


def allocated(scratch):
    total = 0
    for root, _, files in os.walk(scratch):
        for name in files:
            try:
                total += os.lstat(os.path.join(root, name)).st_blocks * 512
            except FileNotFoundError:
                continue
    return total


def swap_bytes():
    info = (c.c_uint64 * 4)()
    size = c.c_size_t(c.sizeof(info))
    check(
        c.CDLL(None).sysctlbyname(
            b"vm.swapusage", c.byref(info), c.byref(size), None, 0
        )
        == 0,
        "missing_metric",
    )
    return info[2]


class Usage(c.Structure):
    _fields_ = [("uuid", c.c_ubyte * 16), ("counters", c.c_uint64 * 18)]


class Sampler:
    def __init__(self, env, scratch):
        self.proc = c.CDLL("/usr/lib/libproc.dylib")
        self.env, self.scratch = env, scratch
        self.worker = self.tree = self.disk = self.interval = self.growth = 0
        self.previous = self.pressure_since = None
        self.baseline = swap_bytes()
        self.check_at = 0
        self.physical = {}

    def attach(self, pid):
        self.previous = None
        self.pid = pid

    def sample(self):
        now = time.monotonic_ns()
        if self.previous is not None:
            self.interval = max(self.interval, (now - self.previous) // 1000)
        self.previous = now
        family, total, seen = [self.pid], 0, set()
        for pid in family:
            if pid in seen:
                continue
            seen.add(pid)
            u = Usage()
            if self.proc.proc_pid_rusage(pid, 2, c.byref(u)) != 0:
                if pid == self.pid:
                    return
                continue
            r = u.counters
            if pid == self.pid:
                self.worker = max(self.worker, r[7])
            total += r[7]
            self.physical[(pid, r[8])] = (r[16], r[17])
            children = (c.c_int * 128)()
            count = self.proc.proc_listchildpids(pid, children, c.sizeof(children))
            check(0 <= count < len(children) and len(family) < 128, "missing_metric")
            family.extend(children[:count])
        self.tree = max(self.tree, total)
        self.disk = max(self.disk, allocated(self.scratch))
        if (
            total > self.env["ram_budget_bytes"]
            or self.disk > self.env["disk_budget_bytes"]
        ):
            raise Stop("budget", "failed")
        if disk_free(self.scratch) < 15 * GIB:
            raise Stop("budget", "failed")
        delta = max(0, swap_bytes() - self.baseline)
        self.growth = max(self.growth, delta)
        if delta >= 128 << 20:
            self.pressure_since = self.pressure_since or now
            if now - self.pressure_since > 2_000_000_000:
                raise Stop("budget", "failed")
        else:
            self.pressure_since = None
        if now >= self.check_at:
            # The slow host polls run outside the 50 ms sampling path.
            self.check_at = now + 5_000_000_000
            return True
        return False

    def host(self):
        check(idle() and available() > 2 * GIB, "budget")
        check(power() == (self.env["power"], self.env["thermal"]), "policy")

    def metrics(self):
        check(self.worker and self.interval, "missing_metric")
        return {
            "worker_peak_bytes": self.worker,
            "worker_tree_peak_bytes": self.tree,
            "disk_peak_bytes": self.disk,
            "physical_read_bytes": sum(v[0] for v in self.physical.values()),
            "physical_write_bytes": sum(v[1] for v in self.physical.values()),
            "swap_growth_bytes": self.growth,
            "sample_interval_us": self.interval,
        }
