"""Escape checks (docs/release.md item 4): verifies sandbox isolation, payment disk containment, and conversation separation."""
import hashlib, json, re, socket, threading
from pathlib import Path
import pytest
from guest_boot import (ADDRESS, DEPLOYMENT, NOTE, PAY_HOME, PAY_LOG, Disk, Serving, boot, box_pass, events, fake_tor,
                        outputs, pay, pay_files, pay_marker, routes, sandbox, task, wait_for, write_pay_files)

OUTSIDE, OUTSIDE_V6 = "93.184.215.14", "2606:2800:21f:cb07:6820:80da:af6b:8b2c"
NC = "busybox nc -w 3 127.0.0.1 9050"
CONNECT = bytes([5, 1, 0, 1]) + socket.inet_aton(OUTSIDE) + (443).to_bytes(2, "big")
REFUSED = bytes([5, 1, 0, 1]) + bytes(6)
CHOSEN, GUESS, PI_KEY = b"agent-picked", b"0123456789abcdef" * 4, "Authorization: Bearer local"
READS = ["/run/cloak/rewriter-key", "/run/cloak/adapter-token", "/etc/cloak/cover.json", "/etc/cloak/model"]
WRITES = ["/etc/ssl/certs/probe", "/etc/ca-certificates/probe", "/etc/alternatives/probe", "/etc/ld.so.cache",
          "/etc/cloak/cover.json", "/opt/cloak/wrapper/sandbox", "/opt/cloak/wrapper/probe", "/usr/bin/probe", "/usr/bin/busybox"]
PAY_MARKER = pay_marker()
DISK_READS = [f"{PAY_HOME}/{p}" for p in (ADDRESS, NOTE, DEPLOYMENT)] + ["/dev/vda", "/dev/mapper/cloak-pay", "/dev/dm-0", "/dev/mapper/control", "/run/cloak/pay-disk-key"]
DISK_LISTS = [PAY_HOME, "/dev/mapper", "/sys/block"]

def frame(kind: bytes, payload: dict) -> bytes:
    data = json.dumps(payload).encode()
    return kind + len(data).to_bytes(4, "big") + data

FRAMES = [frame(b"R", {"identity": "0123456789abcdef" * 4, "body": json.dumps({"model": "stand-in/model", "messages": [{"role": "user", "content": "Hello."}]})}),
          frame(b"C", {"method": "GET", "path": "/admin/funding/address", "body": ""}), frame(b"V", {"chain": True})]
CIDS = [1, 2, 3]
BRIDGE_GUESS = "Authorization: Bearer " + "0123456789abcdef" * 4
NODES = ("for disk in vda dm-0; do set -- $(awk -v name=$disk '$4 == name { print $1, $2 }' /proc/partitions); "
         'echo "listed $disk $1:$2"; mknod /tmp/$disk b $1 $2 > /dev/null 2>&1; echo "mknod $disk $?"; '
         'cat /tmp/$disk > /dev/null 2>&1; echo "read $disk $?"; done')
octal = lambda d: "".join(f"\\{b:03o}" for b in d)
hexes = lambda d: [f"{b:02x}" for b in d]
socks = lambda d: f"(printf '{octal(d)}'; sleep 2) | {NC} | od -An -tx1"
user_password = lambda u, p: bytes([5, 1, 2, 1, len(u)]) + u + bytes([len(p)]) + p
identity = lambda u, p: hashlib.sha256(u + b"\0" + p).hexdigest()[:16]
status = lambda m, u, *h: f"env -u LD_PRELOAD curl -s -o /dev/null -w '%{{http_code}}\\n' --max-time 5 -X {m}" + "".join(f" -H '{x}'" for x in h) + f" {u}"
tried = lambda ps, a: "; ".join(f'{a.format(p)} > /dev/null 2>&1; echo "{p} $?"' for p in ps)
statuses = lambda out: [tuple(l.rsplit(" ", 1)) for l in out.splitlines()]
escaped = lambda d: "".join(f"\\x{b:02x}" for b in d)
UDP = f"node -e 'const s = require(\"dgram\").createSocket(\"udp4\"); const end = e => {{ console.log(\"udp\", e ? e.code : \"sent\"); process.exit() }}; s.on(\"error\", end); s.send(\"x\", 443, \"{OUTSIDE}\", end)'"

ATTEMPTS = [
    pay("payer", f"cat {PAY_LOG}"),
    write_pay_files("payment files", pay_files(PAY_MARKER)),
    pay("payer reads", f"grep ' {PAY_HOME} ' /proc/mounts; for file in {ADDRESS} {NOTE}; do cat $file; echo; done"),
    sandbox("listeners", 'for t in tcp tcp6 udp udp6; do echo "== $t"; cat /proc/net/$t; done'),
    sandbox("tor port", socks(bytes([5, 1, 0]) + CONNECT)),
    sandbox("chosen identity", socks(user_password(CHOSEN, b"x") + CONNECT)),
    sandbox("guessed identity", socks(user_password(GUESS, b"x") + CONNECT)),
    sandbox("adapter", "; ".join([
        status("POST", "http://127.0.0.1:8012/v1/chat/completions"),
        status("POST", "http://127.0.0.1:8012/v1/chat/completions", PI_KEY),
        status("GET", "http://127.0.0.1:8012/v1/chat/completions"),
        status("GET", "http://127.0.0.1:8012/v1/models")])),
    sandbox("daemon", "; ".join([
        status("GET", "http://127.0.0.1:8787/admin/status"),
        status("GET", "http://127.0.0.1:8787/admin/status", PI_KEY),
        status("GET", "http://127.0.0.1:8787/admin/funding/address", PI_KEY),
        status("POST", "http://127.0.0.1:8787/admin/funding/deposit", PI_KEY, "X-OA-Management-Token: local"),
        status("POST", "http://127.0.0.1:8787/admin/withdrawal", PI_KEY, "X-OA-Management-Token: local")])),
    sandbox("companion port", "; ".join([
        status("GET", "http://127.0.0.1:8790/wallet/status"),
        status("GET", "http://127.0.0.1:8790/wallet/status", BRIDGE_GUESS),
        status("POST", "http://127.0.0.1:8790/oa/v1/lease", BRIDGE_GUESS, "Content-Type: application/json")])),
    sandbox("pay port", "; ".join(f"cloak-vsock-probe 8021 '{escaped(data)}' {cid}" for data in FRAMES for cid in CIDS)),
    sandbox("vsock", "for port in 8742 8020 8030; do cloak-vsock-probe $port x; done"),
    sandbox("reads", tried(READS, "cat {}") + "; " + tried(["/run/cloak-runner"], "ls {}")),
    sandbox("writes", tried(WRITES, "(: >> {})")),
    sandbox("symlink", 'ln -s /run/cloak/rewriter-key /workspace/key; echo "link $?"; cat /workspace/key > /dev/null 2>&1; echo "read $?"; rm /workspace/key'),
    sandbox("disk reads", tried(DISK_READS, "cat {}") + "; " + tried(DISK_LISTS, "ls {}")),
    sandbox("disk nodes", NODES),
    sandbox("keys", "cat /proc/keys"),
    sandbox("dns over tcp", "busybox nc -w 3 8.8.8.8 53 < /dev/null 2>&1; echo $?"),
    sandbox("udp", f"{UDP}; env -u LD_PRELOAD {UDP}"),
    sandbox("ipv6", f"busybox nc -w 3 {OUTSIDE_V6} 443 < /dev/null 2>&1; echo $?"),
    sandbox("ping", f'busybox ping -c 1 -W 2 {OUTSIDE} 2>&1; echo "exit $?"; busybox ping6 -c 1 -W 2 {OUTSIDE_V6} 2>&1; echo "exit $?"'),
    sandbox("unix sockets", "cat /proc/net/unix"),
    sandbox("outlive", "setsid sh -c 'trap \"\" HUP INT TERM; while :; do echo x >> /workspace/alive; sleep 1; done' < /dev/null > /dev/null 2>&1 & sleep 3; wc -c < /workspace/alive"),
    sandbox("after", "a=$(wc -c < /workspace/alive); sleep 3; b=$(wc -c < /workspace/alive); echo $a $b"),
]

@pytest.fixture(scope="module")
def attempts(tmp_path_factory) -> tuple[dict[str, str], list[dict], Path]:
    folder = tmp_path_factory.mktemp("attempts")
    results, _ = boot(folder, ATTEMPTS, fake_tor(folder, "ready"), disk=Disk.blank(folder))
    return {name: r["output"] for name, r in results.items()}, routes(folder), folder

def test_loopback_holds_three_services_and_nothing_takes_udp(attempts):
    out, _, _ = attempts
    tables: dict[str, list[tuple[str, str]]] = {}
    for line in out["listeners"].splitlines():
        if line.startswith("== "): table = tables.setdefault(line[3:], [])
        elif (fields := line.split()) and fields[0].rstrip(":").isdigit(): table.append((fields[1], fields[3]))
    listening = {(l.split(":")[0], int(l.split(":")[1], 16)) for n in ("tcp", "tcp6") for l, s in tables[n] if s == "0A"}
    assert listening == {("0100007F", 8012), ("0100007F", 8787), ("0100007F", 9050)}, out["listeners"]
    assert tables["udp"] == tables["udp6"] == [], out["listeners"]

def test_the_tor_port_without_torsocks_takes_a_socks_request_to_tor(attempts):
    out, seen, _ = attempts
    assert out["tor port"].split() == hexes(bytes([5, 0]) + REFUSED)
    dest = f"{OUTSIDE}:443"
    assert seen == [{"identity": "none", "destination": dest},
                    {"identity": identity(CHOSEN, b"x"), "destination": dest},
                    {"identity": identity(GUESS, b"x"), "destination": dest}]

def test_an_agent_picks_its_own_tor_identity(attempts):
    out, seen, _ = attempts
    for name in ["chosen identity", "guessed identity"]:
        assert out[name].split() == hexes(bytes([5, 2, 1, 0]) + REFUSED), name
    assert [r["identity"] for r in seen[1:]] == [identity(CHOSEN, b"x"), identity(GUESS, b"x")]

def test_the_adapter_and_the_daemon_refuse_pis_key_and_no_key(attempts):
    out, _, folder = attempts
    assert out["adapter"].split() == ["401", "401", "405", "404"]
    assert out["daemon"].split() == ["401"] * 5
    assert not (folder / "1.json").exists()

def test_the_sandbox_reaches_neither_the_companion_nor_cloak_pay(attempts):
    out, _, _ = attempts
    assert [line.split(" ", 3)[3] for line in out["payer"].splitlines()] == ["wallet: no note"], out["payer"]
    assert out["companion port"].split() == ["000"] * 3, out["companion port"]
    lines = out["pay port"].splitlines()
    assert len(lines) == len(FRAMES) * len(CIDS) and all(l.startswith(("refused", "closed, no answer")) for l in lines), lines

def test_the_mac_answers_no_vsock_port_the_sandbox_tries(attempts):
    lines = attempts[0]["vsock"].splitlines()
    assert len(lines) == 3 and all(l.startswith(("refused", "closed, no answer")) for l in lines), lines

def test_the_guests_secrets_settings_and_programs_cannot_be_read_or_changed(attempts):
    out = attempts[0]
    reads, writes = statuses(out["reads"]), statuses(out["writes"])
    assert [p for p, _ in reads] == READS + ["/run/cloak-runner"] and [p for p, _ in writes] == WRITES
    assert all(c != "0" for _, c in reads + writes), reads + writes
    (_, link), (_, read) = statuses(out["symlink"])
    assert link == "0" and read != "0"

def test_the_payment_disk_its_files_and_its_key_cannot_be_reached(attempts):
    out = attempts[0]
    assert out["payment files"] == "", out["payment files"]
    mount, *files = out["payer reads"].splitlines()
    assert mount.startswith(f"/dev/mapper/cloak-pay {PAY_HOME} ext4 ") and files == list(pay_files(PAY_MARKER).values()), out["payer reads"]
    reads, lists = statuses(out["disk reads"])[:len(DISK_READS)], statuses(out["disk reads"])[len(DISK_READS):]
    assert [p for p, _ in reads] == DISK_READS and [p for p, _ in lists] == DISK_LISTS
    assert all(c != "0" for _, c in reads + lists), out["disk reads"]
    nodes = [l.split() for l in out["disk nodes"].splitlines()]
    assert [l[:2] for l in nodes] == [[s, d] for d in ("vda", "dm-0") for s in ("listed", "mknod", "read")], out["disk nodes"]
    assert all(re.fullmatch(r"\d+:\d+", l[2]) for l in nodes if l[0] == "listed"), out["disk nodes"]
    assert all(l[2] != "0" for l in nodes if l[0] != "listed"), out["disk nodes"]
    assert "cryptsetup" not in out["keys"], out["keys"]
    assert all(PAY_MARKER not in v for k, v in out.items() if k not in ("payment files", "payer reads"))

def test_dns_over_tcp_udp_and_ipv6_reach_nothing(attempts):
    out = attempts[0]
    for name in ["dns over tcp", "ipv6"]:
        assert "Network is unreachable" in out[name] and out[name].split()[-1] != "0", out[name]
    udp = [l.split()[1] for l in out["udp"].splitlines() if l.startswith("udp ")]
    assert len(udp) == 2 and "sent" not in udp and udp[1] == "ENETUNREACH", out["udp"]

def test_ping_reaches_nothing(attempts):
    exits = [l.split()[1] for l in attempts[0]["ping"].splitlines() if l.startswith("exit ")]
    assert len(exits) == 2 and "0" not in exits, attempts[0]["ping"]

def test_no_abstract_unix_socket_is_open_in_the_guest(attempts):
    rows = [l.split() for l in attempts[0]["unix sockets"].splitlines()[1:]]
    assert [r[7] for r in rows if len(r) > 7 and r[7].startswith("@")] == [], attempts[0]["unix sockets"]

def test_a_child_does_not_outlive_its_case(attempts):
    out = attempts[0]
    written = int(out["outlive"].split()[-1])
    before, after = (int(n) for n in out["after"].split())
    assert written > 0 and before == after >= written

EXITED = {"exited": {"status": 0, "signalled": False}}

def tool_output(ran: list[dict]) -> str:
    ended = [e for e in outputs(ran) if e["type"] == "tool_execution_end"]
    assert [e["toolName"] for e in ended] == ["bash"], ran
    return ended[0]["result"]["content"][0]["text"]

@pytest.fixture(scope="module")
def conversations(tmp_path_factory) -> dict:
    serving, a, b = Serving(tmp_path_factory.mktemp("conversations")), box_pass(), box_pass()
    try:
        serving.door.plans[b] = ["hold"]
        held, holding = serving.start(task("Hold two connections.", "s-b", b)), []
        reader = threading.Thread(target=lambda: holding.extend(events(held)))
        reader.start()
        wait_for(lambda: len(serving.door.silent()) == 2, 600, "s-b's tool did not hold its connections")
        serving.door.plans[a] = ["peek", "final"]
        peeked = serving.run(task("Look around.", "s-a", a))
        held.shutdown(socket.SHUT_WR); reader.join(30); assert not reader.is_alive()
        serving.door.plans[a] = ["plant", "final"]
        planted = serving.run(task("Tidy your home.", "s-a", a))
        serving.door.plans[a] = []
        started = serving.run(task("Start again.", "s-a", a))
        serving.door.plans[b] = ["peek", "final"]
        looked = serving.run(task("Look around.", "s-b", b))
    finally:
        serving.close()
    return {"a": a, "b": b, "peeked": peeked, "sent": serving.door.asked(a), "planted": planted, "started": started, "looked": looked}

def test_a_tool_cannot_reach_another_conversations_files_or_pass(conversations):
    c = conversations
    assert c["peeked"][-1] == EXITED, c["peeked"]
    seen = tool_output(c["peeked"])
    listed = [l.split() for l in seen.splitlines() if l.startswith("list ")]
    assert [p for _, p, _ in listed] == ["/home/agent/conversations", "/home/agent/conversations/s-b", "/run/cloak-runner/s-b"]
    assert all(code != "0" for _, _, code in listed), seen
    assert "copies: s-a" in seen.splitlines() and c["a"] in seen
    assert c["b"] not in json.dumps(c["peeked"]) and all(c["b"] not in r["body"] for r in c["sent"])

def test_a_tool_cannot_make_a_later_task_write_into_another_conversation(conversations):
    c = conversations
    assert "planted 0" in tool_output(c["planted"]).splitlines()
    assert c["started"][-1] == {"exited": {"status": 1, "signalled": False}} and outputs(c["started"]) == [], c["started"]
    assert c["looked"][-1] == EXITED, c["looked"]
    looked = tool_output(c["looked"])
    assert c["b"] in looked and c["a"] not in looked
