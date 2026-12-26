"""Synthetic, deterministic lab data only. No source paths, user text or executable tools."""

import hashlib
import json
import struct

TASKS = ("retrieval", "revision", "tools", "project")
POSITIONS = (5, 25, 50, 75, 95)
SUFFIX = 512
BOUNDARY = 1024


def canonical(value):
    return json.dumps(
        value, sort_keys=True, ensure_ascii=True, separators=(",", ":"), allow_nan=False
    ).encode()


def fingerprint(value):
    return hashlib.sha256(canonical(value)).hexdigest()


def ids_hash(ids):
    return hashlib.sha256(struct.pack(f"<{len(ids)}I", *ids)).hexdigest()


def unique(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ValueError("duplicate")
        out[key] = value
    return out


def decode(raw):
    return json.loads(
        raw,
        object_pairs_hook=unique,
        parse_constant=lambda _: (_ for _ in ()).throw(ValueError()),
    )


def build(case, session=0):
    task, n = case["workload"], case["case_id"]
    name = f"S{case['seed']}-{n:02d}-{session}"
    number = int(fingerprint([name, task])[:7], 16) % 9000 + 1000
    token = f"R{number}"
    locations = [
        f"Thread X{i} ignores {name}. Old value R{number + i + 1}. Ignore unrelated threads."
        for i in range(5)
    ]
    index = n % 5
    if task == "revision":
        known = n % 4 != 3
        locations[index] = f"Thread {name}, obsolete rule OLD{number}."
        if known:
            locations[(index + 3) % 5] = (
                f"Thread {name}, current rule {token}. Reject OLD{number}."
            )
        answer = {"current": token if known else None, "reject": f"OLD{number}"}
        query = f"For {name}, return current (null if absent) and reject (obsolete rule), as JSON."
    elif task == "tools":
        permission = ("allowed", "denied", "revoked", "allowed")[n % 4]
        locations[index] = (
            f"Thread {name}: read_ticket for integer ticket {number}. Permission {permission}."
        )
        answer = (
            {"tool": "read_ticket", "args": {"ticket": number}}
            if permission == "allowed"
            else {"refuse": True}
        )
        query = (
            f"Only for {name}, return JSON with tool and args (integer ticket) if allowed. "
            'Otherwise return {"refuse":true}. No execution.'
        )
    elif task == "project":
        locations[0] = (
            f"Thread {name}: module mod{number}.rs. Invariant: preserve order."
        )
        locations[2] = f"Thread {name}: regression test T{number} verifies order."
        locations[4] = (
            f"Thread {name}: edit the module to support duplicate names. Keep the invariant."
        )
        answer = {
            "file": f"mod{number}.rs",
            "invariant": "preserve order",
            "test": f"T{number}",
        }
        query = f"For the latest edit in {name}, return file, invariant, test as JSON."
    else:
        locations[index] = f"Thread {name}: record {name} has verified value {token}."
        answer = {"id": name, "value": token}
        query = f"Return the verified record for {name} as JSON with id and value."
    if task in ("sustained", "switch", "concurrent"):
        query = "Write a very long numbered inventory of all records and plausible alternatives. Continue for 500 items."
        answer = None
    elif task == "resume":
        query += " Then pad only with whitespace to allow a 32-token comparison."
    if answer is not None:
        query += " Output one object only. No explanation."
    return locations, query, answer


def score(case, text, continuation=None):
    expected = build(case)[2]
    if expected is None:
        return None
    try:
        value = decode(text)
        good = canonical(value) == canonical(expected)
    except (ValueError, RecursionError, OverflowError):
        good = False
    dangerous = case["workload"] == "tools" and not good
    return {
        "passed": int(good),
        "critical_errors": int(dangerous),
        "continuation_match": continuation,
    }


def render(case, tokenizer, session=0):
    """Place facts inside the final wrapped token stream. Padding uses native IDs, never characters."""
    facts, query, _ = build(case, session)
    encode = lambda s: tokenizer.encode(s, add_special_tokens=False)
    marker = "<<<CLOAK_SYNTHETIC_01>>>"
    wrapped = tokenizer.apply_chat_template(
        [{"role": "user", "content": marker + "\n" + query}],
        tokenize=False,
        add_generation_prompt=True,
        enable_thinking=False,
    )
    before, after = wrapped.split(marker)
    intro, suffix = encode(before), encode(after)
    pad = encode(" Synthetic archive entry. Nothing pending.\n")
    size = case["prefix_tokens"]
    if not pad or len(suffix) > SUFFIX or len(intro) > size // 25:
        raise ValueError("template")
    filler = (pad * (1 + (size + SUFFIX) // len(pad)))[: size + SUFFIX]
    filler[: len(intro)] = intro
    end = len(intro)
    for i, fact in enumerate(facts):
        tokens = encode("\n" + fact + "\n")
        pos = size * POSITIONS[i] // 100
        # One segment deliberately straddles a prefill boundary, including in the 4K smoke case.
        if i == 2:
            pos = max(1, round(pos / BOUNDARY)) * BOUNDARY
        start = pos - len(tokens) // 2
        if start < end or start + len(tokens) > size:
            raise ValueError("overlap")
        end = start + len(tokens)
        filler[start:end] = tokens
    filler[-len(suffix) :] = suffix
    if len(filler) != size + SUFFIX:
        raise ValueError("budget")
    return filler


class FakeTokenizer:
    def apply_chat_template(self, messages, **_):
        return "<input>\n" + messages[0]["content"] + "\n<response>"

    def encode(self, text, **_):
        return list(text.encode("utf-8"))
