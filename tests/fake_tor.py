"""Stand-in tor binary for hermetic guest VM tests (ready, late, never, exits, hangs modes)."""
import hashlib, json, os, select, signal, socket, sys, threading, time
from pathlib import Path

LOG, START, LATE_S = Path(os.environ["FAKE_TOR_LOG"]) / "tor.jsonl", os.environ["FAKE_TOR_START"], 10
written, bootstrapped = threading.Lock(), threading.Event()
argument = lambda name: sys.argv[sys.argv.index(name) + 1]

def read_exactly(conn: socket.socket, count: int) -> bytes | None:
    data = b""
    while len(data) < count:
        if not (block := conn.recv(count - len(data))): return None
        data += block
    return data

def steps(conn: socket.socket, attempt: dict) -> None:
    head = read_exactly(conn, 2)
    if head is None or head[0] != 5 or (methods := read_exactly(conn, head[1])) is None: return
    if 2 in methods:
        conn.sendall(b"\x05\x02")
        ver = read_exactly(conn, 2)
        if ver is None or ver[0] != 1 or (user := read_exactly(conn, ver[1])) is None: return
        sz = read_exactly(conn, 1)
        if sz is None or (pw := read_exactly(conn, sz[0])) is None: return
        attempt["identity"] = hashlib.sha256(user + b"\0" + pw).hexdigest()[:16]
        conn.sendall(b"\x01\x00")
    else:
        conn.sendall(b"\x05\x00")
    req = read_exactly(conn, 4)
    if req is None: return
    if req[3] == 1 and (addr := read_exactly(conn, 4)) is not None: host = socket.inet_ntop(socket.AF_INET, addr)
    elif req[3] == 3 and (sz := read_exactly(conn, 1)) is not None and (name := read_exactly(conn, sz[0])) is not None: host = name.decode()
    elif req[3] == 4 and (addr := read_exactly(conn, 16)) is not None: host = f"[{socket.inet_ntop(socket.AF_INET6, addr)}]"
    else: return
    if (port := read_exactly(conn, 2)) is None: return
    attempt["destination"] = f"{host}:{int.from_bytes(port, 'big')}"
    reply = 0 if START == "late" and bootstrapped.is_set() else 1
    conn.sendall(bytes([5, reply, 0, 4]) + bytes(18))

def answer(conn: socket.socket) -> None:
    attempt = {"identity": "none", "destination": None}
    try: conn.settimeout(30); steps(conn, attempt)
    except OSError: pass
    finally:
        conn.close()
        with written, LOG.open("a") as log: log.write(json.dumps(attempt) + "\n")

def serve(server: socket.socket) -> None:
    while True:
        conn, _ = server.accept()
        threading.Thread(target=answer, args=(conn,), daemon=True).start()

def bootstrap(after_s: float) -> None:
    time.sleep(after_s); bootstrapped.set()
    print("[notice] Bootstrapped 100% (done): Done", flush=True)

def main() -> None:
    state = Path(argument("--DataDirectory")) / "state"
    with (LOG.parent / "starts.jsonl").open("a") as starts:
        found = state.read_text() if state.exists() else None
        starts.write(json.dumps({"data": str(state.parent), "found": found, "pid": os.getpid()}) + "\n")
    state.write_text(f"stand-in {os.getpid()}")
    if START == "hangs":
        (LOG.parent / "tor.pid").write_text(str(os.getpid())); signal.pause()
    owner = int(argument("--__OwningControllerProcess"))
    listener = argument("--SocksPort").removeprefix("unix:").split()[0]
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(listener); server.listen()
    print(f"[notice] Opened Socks listener connection (ready) on {listener}", flush=True)
    print("[notice] Bootstrapped 0% (starting): Starting", flush=True)
    if START == "exits": return
    threading.Thread(target=serve, args=(server,), daemon=True).start()
    if START == "ready": bootstrap(0)
    elif START == "late": threading.Thread(target=bootstrap, args=(LATE_S,), daemon=True).start()
    kq = select.kqueue()
    kq.control([select.kevent(owner, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT)], 0)
    kq.control(None, 1)

if __name__ == "__main__": main()
