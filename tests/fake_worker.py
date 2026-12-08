"""Stand-in native rewriter worker injecting fault modes selected by `case:<name>` for guest VM checks."""
import json, os, select, signal, struct, sys, time
from pathlib import Path

LOG, READ_DELAY = Path(os.environ["FAKE_WORKER_LOG"]), float(os.environ["FAKE_WORKER_READ_DELAY"])
IN, OUT = sys.stdin.buffer.raw, sys.stdout.buffer

def send(kind: bytes, payload: bytes = b"") -> None:
    OUT.write(kind + struct.pack(">I", len(payload)) + payload); OUT.flush()

answer = lambda status, body: send(b"A", struct.pack(">H", status) + body)

def read_exactly(count: int) -> bytes:
    data = b""
    while len(data) < count and (block := IN.read(count - len(data))): data += block
    return data

def read_frame() -> tuple[bytes, bytes] | None:
    header = read_exactly(5)
    if len(header) < 5: return None
    return header[:1], read_exactly(struct.unpack(">I", header[1:])[0])

def completion(content: str, finish: str = "stop", **message) -> bytes:
    return json.dumps({"object": "chat.completion", "choices": [{"index": 0, "finish_reason": finish,
                        "message": {"role": "assistant", "content": content} | message}]}).encode()

def wait_for_cancel(seconds: float | None) -> bool:
    if select.select([IN], [], [], seconds)[0]:
        f = read_frame(); return f is not None and f[0] == b"C"
    return False

def next_request() -> tuple[bytes, bytes] | None:
    if READ_DELAY: select.select([IN], [], []); time.sleep(READ_DELAY)
    return read_frame()

def main() -> None:
    send(b"Y"); count = 0
    while frame := next_request():
        kind, body = frame
        if kind == b"C": continue
        count += 1; (LOG / f"{count}.json").write_bytes(body)
        msg = json.loads(json.loads(body)["messages"][1]["content"])
        texts = [msg["draft"]] if "draft" in msg else msg["texts"]
        case, rew = texts[0].split()[0].removeprefix("case:"), [t.upper() for t in texts]
        match case:
            case "ok": answer(200, completion(json.dumps({"texts": rew})))
            case "fenced": answer(200, completion("```json\n" + json.dumps({"texts": rew}) + "\n```"))
            case "extra-field": answer(200, completion(json.dumps({"texts": rew, "note": "x"})))
            case "wrong-count": answer(200, completion(json.dumps({"texts": rew + ["more"]})))
            case "length": answer(200, completion(json.dumps({"texts": rew}), finish="length"))
            case "tool-call": answer(200, completion(json.dumps({"texts": rew}), tool_calls=[{"id": "1", "type": "function", "function": {"name": "f", "arguments": "{}"}}]))
            case "refusal": answer(200, completion(json.dumps({"texts": rew}), refusal="no"))
            case "status-500": answer(500, b'{"error":{"message":"rewrite failed"}}')
            case "not-json": answer(200, b"not json")
            case "oversized": answer(200, completion(json.dumps({"texts": rew}) + " " * (1 << 20)))
            case "hold":
                if wait_for_cancel(None): (LOG / f"{count}.cancel").touch()
                answer(499, b'{"error":{"message":"cancelled"}}')
            case "slow": time.sleep(100); answer(200, completion(json.dumps({"texts": rew})))
            case "exit": time.sleep(0.5); sys.exit(3)
            case "bad-frame":
                def exit_slowly(_s, _f):
                    time.sleep(2); (LOG / "exited").write_text(str(len((LOG / "starts").read_text().splitlines()))); os._exit(0)
                signal.signal(signal.SIGTERM, exit_slowly); send(b"X")
            case "exit-after-answer":
                os.close(IN.fileno()); answer(200, completion(json.dumps({"texts": rew}))); sys.exit(3)

if __name__ == "__main__": main()
