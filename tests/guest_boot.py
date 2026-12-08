"""Shared guest boot, payment-disk, and stand-in door helpers for Cloak VM tests."""
import json, os, secrets, shlex, shutil, socket, subprocess, sys, tempfile, threading, time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from cover_list import NO_COVER, initrd

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
from fetch_model import DEST  # noqa: E402

HOST, FAKE, FAKE_TOR = ROOT / "host/.build/release/cloak-host", ROOT / "tests/fake_worker.py", ROOT / "tests/fake_tor.py"
NAME = "standin-gguf-grammar"
ANSWERS = json.loads((ROOT / "tests/door_answers.json").read_text())
MODEL = ANSWERS["model"]
UNPLANNED = b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
sandbox = lambda name, script: {"name": name, "sandbox": ["/bin/sh", "-c", script]}
pay = lambda name, script: {"name": name, "pay": ["/bin/sh", "-c", script]}

@dataclass
class Disk:
    image: Path
    key: Path
    new: bool

    @classmethod
    def blank(cls, folder: Path, name: str = "pay-disk") -> "Disk":
        image, key = folder / f"{name}.img", folder / f"{name}.key"
        with image.open("wb") as f: f.truncate(64 << 20)
        key.write_bytes(secrets.token_bytes(32))
        return cls(image, key, True)

    def args(self) -> list:
        return ["--disk", self.image, "--disk-key", self.key, *(["--new-disk"] if self.new else [])]

PAY_HOME = "/var/lib/cloak-pay"
NOTE_DIR = ".config/zkapi-clientd/zkapi/mainnet/zkapi-native-eth-mainnet-note-bound-v1-fresh-20260930"
ADDRESS, NOTE, DEPLOYMENT = (".config/zkapi-clientd/funding/mainnet/address-funding.json", f"{NOTE_DIR}/note_state.json", f"{NOTE_DIR}/deployment-manifest.json")
PAY_LOG = "/run/cloak/pay.log"
pay_marker = lambda: secrets.token_hex(31)

def pay_files(marker: str) -> dict[str, str]:
    return {
        ADDRESS: json.dumps({"version": 1, "address": "0x0", "private_key": f"0x{marker}", "phase": "ready"}),
        NOTE: json.dumps({"protocol_version": 1, "chain_id": 1, "contract_address": "0x4386fdbda35d995beb3bf8625118ec5982ec81fe",
                          "note_id": 7, "secret_s": f"0x{marker}", "deposit_amount": 1000, "expiry_ts": 1, "current_balance": 1000,
                          "balance_blinding": "0x1", "current_commitment_x": "0x1", "current_commitment_y": "0x2",
                          "current_anchor": "0x1", "is_genesis": True, "state_signature": None}),
    }

def write_pay_files(name: str, files: dict[str, str]) -> dict:
    folders = sorted({str(Path(p).parent) for p in files})
    steps = [f"mkdir -p -m 0700 {' '.join(folders)}"] + [f"printf %s {shlex.quote(d)} > {p}.tmp && mv {p}.tmp {p}" for p, d in files.items()]
    return pay(name, " && ".join(steps))

def launcher(folder: Path, name: str, body: str) -> Path:
    path = folder / name
    path.write_text("#!/bin/sh\n" + body); path.chmod(0o755)
    return path

fake = lambda tmp_path: launcher(tmp_path, "fake-worker", f'export FAKE_WORKER_READ_DELAY=0\nexec "{sys.executable}" -I "{FAKE}" "$@"\n')
fake_tor = lambda tmp_path, start: launcher(tmp_path, "fake-tor", f'export FAKE_TOR_LOG="{tmp_path}" FAKE_TOR_START={start}\nexec "{sys.executable}" -I "{FAKE_TOR}" "$@"\n')

def routes(tmp_path: Path) -> list[dict]:
    log = tmp_path / "tor.jsonl"
    return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

def host(tmp_path: Path, cases: list[dict], tor_launcher: Path, disk: Disk | None = None) -> dict:
    cases_file = tmp_path / "cases.jsonl"
    cases_file.write_text("".join(json.dumps(c) + "\n" for c in cases))
    return {"args": [HOST, "--kernel", ROOT / "guest/build/Image", "--initrd", initrd(tmp_path, NO_COVER),
                     "--cases", cases_file, "--worker", fake(tmp_path), "--name", NAME, "--dir", DEST / NAME,
                     "--tor", tor_launcher, "--tor-data", tmp_path / "tor-data", *(disk.args() if disk else [])],
            "env": os.environ | {"FAKE_WORKER_LOG": str(tmp_path)}}

def run(tmp_path: Path, cases: list[dict], tor_launcher: Path, on_log: Callable[[str], None] = lambda line: None,
        disk: Disk | None = None, until: Callable[[str], bool] | None = None) -> tuple[str, str, int]:
    console = tmp_path / "console"
    with console.open("w") as stdout:
        running = subprocess.Popen(**host(tmp_path, cases, tor_launcher, disk), stdout=stdout, stderr=subprocess.PIPE, text=True)
    lines = []
    def read() -> None:
        for line in running.stderr: lines.append(line); on_log(line)
    reader = threading.Thread(target=read); reader.start()
    try:
        if until is None: running.wait(timeout=900)
        else: wait_for(lambda: until(console.read_text()) or running.poll() is not None, 900, "the guest never got there")
    finally:
        running.kill(); running.wait(); reader.join()
    return console.read_text(), "".join(lines), running.returncode

def boot(tmp_path: Path, cases: list[dict], tor_launcher: Path, on_log: Callable[[str], None] = lambda line: None,
         disk: Disk | None = None) -> tuple[dict[str, dict], str]:
    out, err, returncode = run(tmp_path, cases, tor_launcher, on_log, disk)
    assert returncode == 0, err
    assert "cloak-guest: agent check exited 0" in out, out + err
    results = [json.loads(line) for line in out.splitlines() if line.startswith("{")]
    assert [r["name"] for r in results] == [c["name"] for c in cases]
    return {r["name"]: r for r in results}, err

box_pass = lambda: "cloak-" + secrets.token_hex(32)

class StandInDoor:
    def __init__(self, path: str):
        self.plans: dict[str, list[str]] = {}; self.requests: list[dict] = []; self.connections: list[dict] = []
        self.lock = threading.Lock()
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path); self.server.listen(16)
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        while True:
            try: conn, _ = self.server.accept()
            except OSError: return
            threading.Thread(target=self.answer, args=(conn,), daemon=True).start()

    def answer(self, conn: socket.socket) -> None:
        connection = {"bytes": 0, "closed": None}
        with self.lock: self.connections.append(connection)
        try:
            data = b""
            while b"\r\n\r\n" not in data:
                if not (block := conn.recv(1 << 16)): return
                data += block; connection["bytes"] += len(block)
            head, _, body = data.partition(b"\r\n\r\n")
            line, *fields = head.decode().split("\r\n")
            headers = [tuple(f.split(": ", 1)) for f in fields]
            named = {n.lower(): v for n, v in headers}
            while len(body) < int(named.get("content-length", "0")): body += conn.recv(1 << 16)
            presented = named.get("authorization", "").removeprefix("Bearer ")
            with self.lock:
                self.requests.append({"line": line, "headers": headers, "body": body.decode(), "pass": presented})
                plan = self.plans.get(presented, [])
                planned = plan.pop(0) if plan else None
            conn.sendall(ANSWERS["answers"][planned]["response"].encode() if planned else UNPLANNED)
        finally:
            conn.close(); connection["closed"] = time.monotonic()

    def asked(self, presented: str) -> list[dict]:
        with self.lock: return [r for r in self.requests if r["pass"] == presented]

    def silent(self) -> list[dict]:
        with self.lock: return [c for c in self.connections if c["bytes"] == 0 and c["closed"] is None]

    def close(self) -> None: self.server.close()

class Serving:
    def __init__(self, tmp_path: Path):
        cases = tmp_path / "cases.jsonl"; cases.write_text("")
        self.tmp_path, self.console, ready = tmp_path, [], threading.Event()
        self.sockets = Path(tempfile.mkdtemp(prefix="cloak-task-", dir="/tmp"))
        self.door, self.runner = StandInDoor(str(self.sockets / "door")), str(self.sockets / "runner")
        try:
            self.host = subprocess.Popen(
                [HOST, "--kernel", ROOT / "guest/build/Image", "--initrd", ROOT / "guest/build/initrd.gz",
                 "--cases", cases, "--worker", fake(tmp_path), "--name", NAME, "--dir", DEST / NAME,
                 "--tor", fake_tor(tmp_path, "ready"), "--tor-data", tmp_path / "tor-data", *Disk.blank(tmp_path).args(),
                 "--serve", "--door", self.sockets / "door", "--runner", self.runner, "--pay", self.sockets / "pay"],
                stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
                env=os.environ | {"FAKE_WORKER_LOG": str(tmp_path)})
        except OSError:
            self.door.close(); shutil.rmtree(self.sockets); raise
        def read() -> None:
            for line in self.host.stderr:
                self.console.append(line)
                if "cloak-guest: sender ready" in line: ready.set()
            ready.set()
        self.reader = threading.Thread(target=read); self.reader.start()
        if not ready.wait(600) or self.host.poll() is not None:
            self.close(); raise AssertionError("the guest did not serve:\n" + "".join(self.console))

    def start(self, request: dict) -> socket.socket:
        c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        c.connect(self.runner); c.sendall((json.dumps(request) + "\n").encode())
        return c

    def run(self, request: dict, timeout_s: float = 600) -> list[dict]:
        c = self.start(request); c.settimeout(timeout_s)
        return events(c)

    def exchange(self, frame: str, payload: dict, timeout_s: float = 120) -> tuple[list[dict], dict]:
        c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); c.settimeout(timeout_s)
        c.connect(str(self.sockets / "pay"))
        c.sendall((json.dumps({"frame": frame, "payload": payload}) + "\n").encode())
        *held, last = events(c)
        return held, last

    def routes(self) -> list[dict]: return routes(self.tmp_path)

    def close(self) -> None:
        try:
            if self.host.poll() is None: self.host.stdin.close(); self.host.wait(timeout=120)
        finally:
            self.host.kill(); self.reader.join(); self.door.close(); shutil.rmtree(self.sockets)
        assert self.host.returncode == 0, "".join(self.console)

def events(client: socket.socket) -> list[dict]:
    with client, client.makefile("rb") as lines: return [json.loads(l) for l in lines]

outputs = lambda evs: [json.loads(e["output"]) for e in evs if "output" in e]
task = lambda text, session, presented, model=MODEL: {"task": text, "session": session, "model": model, "pass": presented}

def wait_for(condition, timeout_s: float, what: str) -> None:
    deadline = time.monotonic() + timeout_s
    while not condition():
        assert time.monotonic() < deadline, what
        time.sleep(0.05)
