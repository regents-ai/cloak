"""Local-only preparation. Reading the plan never resolves a hub model or a file from a report."""

import hashlib
import platform
import re
import stat
import subprocess
import sys
from importlib import metadata
from pathlib import Path

from corpus import decode, fingerprint

LAB = Path(__file__).resolve().parent
BASE = LAB.parent.parent
CONTRACTS = BASE / "tests" / "hkv" / "contracts"
PLAN = decode((CONTRACTS / "hkv-plan-v1.json").read_bytes())
SCHEMA = decode((CONTRACTS / "hkv-trial-v1.schema.json").read_bytes())["properties"]
MLX_LM = "bd0c171d51c5791b9640688ae23b915cf3fdf4b5"
GIB = 1024**3


class Stop(Exception):
    """Only closed, non-sensitive status codes can leave the trial."""

    def __init__(self, reason, status="skipped"):
        self.reason, self.status = reason, status


def check(ok, reason="missing_pin"):
    if not ok:
        raise Stop(reason)


def checked_file(path, limit):
    check(
        path
        and path.absolute() == path.resolve(strict=True)
        and path.is_file()
        and path.stat().st_size <= limit
    )
    return decode(path.read_bytes())


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def validate_config(value):
    if isinstance(value, dict):
        for k, v in value.items():
            check(
                k
                not in {
                    "auto_map",
                    "custom_pipelines",
                    "trust_remote_code",
                    "model_file",
                    "model_code",
                },
                "policy",
            )
            validate_config(v)
    elif isinstance(value, list):
        for v in value:
            validate_config(v)


def verify_model(lock_path, root):
    check(root and root.is_dir() and root.absolute() == root.resolve(strict=True))
    lock = checked_file(lock_path, 128 * 1024)
    check(
        set(lock) == {"model", "revision", "files"}
        and lock["model"] == PLAN["model_reference"]
    )
    check(
        re.fullmatch("[0-9a-f]{40}", lock["revision"]) and 0 < len(lock["files"]) <= 256
    )
    hashes = {}
    total = 0
    for entry in lock["files"]:
        check(set(entry) == {"path", "bytes", "sha256"})
        name = entry["path"]
        check(
            re.fullmatch(
                r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}\.(json|jinja|safetensors|txt|model)",
                name,
            )
        )
        check(name not in hashes and type(entry["bytes"]) is int and entry["bytes"] > 0)
        path = root / name
        info = path.lstat()
        check(
            stat.S_ISREG(info.st_mode)
            and info.st_nlink == 1
            and info.st_size == entry["bytes"]
        )
        check(
            re.fullmatch("[0-9a-f]{64}", entry["sha256"])
            and digest(path) == entry["sha256"],
            "changed_identity",
        )
        hashes[name] = entry["sha256"]
        if name.endswith(".safetensors"):
            total += info.st_size
    check({p.name for p in root.iterdir()} == set(hashes))
    check(
        total > 0
        and {"config.json", "tokenizer.json", "tokenizer_config.json"} <= hashes.keys()
    )
    config = checked_file(root / "config.json", 1 << 20)
    tokenizer = checked_file(root / "tokenizer_config.json", 8 << 20)
    for values in (config, tokenizer):
        validate_config(values)
    for idx in root.glob("*.index.json"):
        files = checked_file(idx, 16 << 20)["weight_map"].values()
        check(all(name in hashes and name.endswith(".safetensors") for name in files))
    text = config.get("text_config", config)
    check(config["model_type"] in {"qwen4_exp", "qwen4_moe", "qwen4_moe_text"})
    check(
        config.get("quantization", config.get("quantization_config", {})).get("bits")
        == 4
    )
    check(
        text["num_hidden_layers"] == 40
        and text["layer_types"].count("full_attention") == 10
    )
    limit = text["max_position_embeddings"]
    check(type(limit) is int and 4096 <= limit <= 16777216)
    template = hashes.get("chat_template.jinja")
    if not template:
        check(
            isinstance(tokenizer.get("chat_template"), str)
            and tokenizer["chat_template"]
        )
        template = hashlib.sha256(tokenizer["chat_template"].encode()).hexdigest()
    token_files = {
        k: v
        for k, v in hashes.items()
        if k.startswith(("token", "special", "merge", "vocab"))
    }
    return {
        "model_revision": lock["revision"],
        "model_limit": limit,
        "model_sha256": fingerprint(hashes),
        "tokenizer_sha256": fingerprint(token_files),
        "template_sha256": template,
    }, total


def native_versions():
    check(sys.platform == "darwin" and platform.machine() == "arm64", "unsupported")
    check(sys.version_info[:2] == (3, 12))
    for package, ref, url in (
        ("horizonkv", PLAN["hkv_commit"], "ashhart/HKV"),
        ("mlx-lm", MLX_LM, "ml-explore/mlx-lm"),
    ):
        source = decode(
            metadata.distribution(package).read_text("direct_url.json") or "{}"
        )
        check(
            source["vcs_info"]["commit_id"] == ref
            and source["url"] == f"https://github.com/{url}.git"
        )
    versions = {
        name: metadata.version(name.replace("_", "-"))
        for name in ("mlx", "mlx_lm", "numpy", "tokenizers", "transformers")
    }
    return dict(
        python=platform.python_version(),
        **versions,
        lock_sha256=digest(LAB / "uv.lock"),
    )


def command(*args):
    return subprocess.check_output(
        args,
        stdin=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=4,
        env={"PATH": "/usr/bin:/bin:/usr/sbin:/sbin"},
        text=True,
    ).strip()


def power():
    source = command("/usr/bin/pmset", "-g", "batt").splitlines()[0]
    mode = command("/usr/bin/pmset", "-g", "live")
    setting = re.search(r"(?:lowpowermode|powermode)\s+(\d+)", mode)
    supply = (
        "ac"
        if "AC Power" in source
        else "battery"
        if "Battery Power" in source
        else "unknown"
    )
    thermal = command("/usr/bin/pmset", "-g", "therm")
    return supply + "-" + (setting[1] if setting else "unknown"), (
        "nominal"
        if "No thermal warning" in thermal and "No performance warning" in thermal
        else "unknown"
    )


def prepare(opts):
    if opts.mock:
        return None, 0
    check(opts.model_lock and opts.model_root)
    check(opts.ram_gib and opts.disk_gib, "budget")
    versions = native_versions()
    model, size = verify_model(opts.model_lock, opts.model_root)
    chip = (
        command("/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string")
        .removeprefix("Apple ")
        .replace(" ", "-")
    )
    check(re.fullmatch(r"M[1-9][0-9]?(-Pro|-Max|-Ultra)?", chip), "unsupported")
    commit = command("/usr/bin/git", "-C", str(BASE), "rev-parse", "HEAD")
    check(re.fullmatch("[0-9a-f]{40}", commit))
    supply, heat = power()
    env = dict(
        cloak_commit=commit,
        hkv_commit=PLAN["hkv_commit"],
        host_os="macos",
        arch="aarch64",
        chip=chip,
        memory_bytes=int(command("/usr/sbin/sysctl", "-n", "hw.memsize")),
        os_version=platform.mac_ver()[0],
        **model,
        **versions,
        sampler="proc_pid_rusage/1",
        power=supply,
        thermal=heat,
        ram_budget_bytes=opts.ram_gib * GIB,
        disk_budget_bytes=opts.disk_gib * GIB,
    )
    return env, size


def admit(trial, env, size, scratch):
    if not env:
        return
    check(env["power"] != "unknown-unknown" and env["thermal"] == "nominal", "policy")
    check(power() == (env["power"], env["thermal"]), "policy")
    c = trial["case"]
    check(c["target_total_tokens"] <= env["model_limit"], "unsupported")
    count = c["target_total_tokens"] * c["sessions"]
    # Full-attention KV and index occupy 25 GiB per Mi-token before compression.
    cold = count * 25 * 1024
    disk = trial["arm"] == "hkv_disk"
    saved = trial["arm"] == "stock_saved"
    ram = (
        size
        + 4 * GIB
        + (2 * GIB * c["sessions"] if disk else cold * (2 if saved else 1))
    )
    need = (cold * 2 if disk or saved else 0) + GIB
    check(need <= env["disk_budget_bytes"] and ram <= env["ram_budget_bytes"], "budget")
    check(ram + 6 * GIB <= env["memory_bytes"], "budget")
    from sampler import available, disk_free, idle

    check(
        available() > ram + 3 * GIB and disk_free(scratch) > need + 15 * GIB and idle(),
        "budget",
    )
