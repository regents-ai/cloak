# /// script
# requires-python = ">=3.12"
# ///
"""Write the app's manifest, Contents/Resources/manifest.json, for app/build.sh.

The manifest names the release and the build, the memory all of Cloak needs
beside its models (from app/release.json, in GiB there and in bytes here), the
model that rewords (`model`, from app/release.json), and every model that can
answer Local Llama chats (`answer_models`: each entry of reference/models.json
with `answers`, the least memory first, with its label, the memory it needs in
bytes, its context in tokens, and its files, their sizes and sha256 pins, and
the URL the app downloads each from, the one scripts/fetch_model.py uses: a
file marked `from` comes from that model's repository and revision). The model
that rewords must be one of them. It pins every part the supervisor runs by its
sha256, each in the bundle: the guest's kernel and root,
tor and libevent, the worker as llama-worker/install.sh built and signed it,
which the app copies to its Application Support folder at each Start and runs
from there, and NEAR mode's helper, cloak-near, which the app checks against
its pin before each start of it.

    uv run app/manifest.py <Resources folder> <build>
"""

import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
from fetch_model import url  # noqa: E402

PARTS = [
    ("kernel", "guest/Image"),
    ("initrd", "guest/initrd.gz"),
    ("tor", "tor/tor"),
    ("libevent", "tor/libevent-2.1.7.dylib"),
    ("worker", "worker/cloak-rewriter-llama"),
    ("near", "near/cloak-near"),
    ("sender", "sender/cloak-sender"),
]

OPTIONAL_VMLX_PARTS = [
    ("vmlx_worker", "worker/cloak-worker-vmlx"),
    ("vmlx_metallib", "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib"),
]

OPTIONAL_NANO_PARTS = [
    ("nano_worker", "worker/cloak-worker-nano"),
    ("nano_engine", "worker/nano"),
    ("nano_preset", "worker/inkling-safe.json"),
]

OPTIONAL_PPV2_PARTS = [
    ("ppv2_node", "anon_funds_ppv2/node"),
    ("ppv2_worker", "anon_funds_ppv2/worker/src/worker.mjs"),
]

OPTIONAL_ZCASH_BASE_PARTS = [
    ("zcash_wallet", "anon_funds_zcash/cloak-zcash-wallet"),
]

OPTIONAL_ZCASH_SAPLING_PARTS = [
    ("zcash_sapling_spend", "anon_funds_zcash/params/sapling-spend.params"),
    ("zcash_sapling_output", "anon_funds_zcash/params/sapling-output.params"),
]


def digest(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while block := f.read(8 << 20):
            h.update(block)
    return h.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description="Write Contents/Resources/manifest.json for Cloak.")
    parser.add_argument("resources", type=Path)
    parser.add_argument("build", type=str)
    parser.add_argument("--runtime-packs", type=Path, default=None, help="JSON file describing on-demand runtime packs")
    args = parser.parse_args()

    resources, build = args.resources, args.build
    release = json.loads((ROOT / "app/release.json").read_text())
    models = {m["name"]: m for m in json.loads((ROOT / "reference/models.json").read_text())["models"]}

    pack_part_paths: dict[str, Path] = {}
    runtime_packs_out: list[dict] = []
    if args.runtime_packs and args.runtime_packs.is_file():
        raw_packs = json.loads(args.runtime_packs.read_text())
        for entry in raw_packs:
            archive = Path(entry["archive_path"])
            staging = Path(entry["staging_dir"])
            runtime_packs_out.append({
                "id": entry["id"],
                "title": entry["title"],
                "summary": entry["summary"],
                "archive_url": entry["archive_url"],
                "archive_size": archive.stat().st_size,
                "archive_sha256": digest(archive),
                "parts": entry["parts"],
            })
            for part_name, rel_path in entry["part_files"].items():
                pack_part_paths[part_name] = staging / rel_path

    def part_file(part_name: str, rel_path: str) -> Path:
        bundled = resources / rel_path
        if bundled.is_file():
            return bundled
        if part_name in pack_part_paths and pack_part_paths[part_name].is_file():
            return pack_part_paths[part_name]
        return bundled

    def file(model: dict, entry: dict) -> dict:
        source = models[entry.get("from", model["name"])]
        remote = entry.get("remote_path", entry["path"])
        return {"path": entry["path"], "size": entry["size"], "sha256": entry["sha256"],
                "url": url(source["repo"], source["revision"], remote)}

    def answer_model(model: dict) -> dict:
        answers = model["answers"]
        out = {
            "name": model["name"],
            "label": answers["label"],
            "engine": model.get("engine", "llama"),
            "memory": round(answers["memory_gib"] * 2**30),
            "context_tokens": answers["context_tokens"],
            "files": [file(model, entry) for entry in model["files"]],
        }
        if lora_name := model.get("unfiltered_lora"):
            lora = models[lora_name]
            out["unfiltered_lora"] = {
                "name": lora["name"],
                "label": lora.get("label", lora["name"]),
                "file": file(lora, lora["files"][0]),
            }
        return out

    has_vmlx = all(part_file(part, path).is_file() for part, path in OPTIONAL_VMLX_PARTS)
    has_nano = all(part_file(part, path).is_file() for part, path in OPTIONAL_NANO_PARTS)
    has_ppv2 = all(part_file(part, path).is_file() for part, path in OPTIONAL_PPV2_PARTS)
    has_zcash = all(part_file(part, path).is_file() for part, path in OPTIONAL_ZCASH_BASE_PARTS)
    has_zcash_sapling = has_zcash and all(part_file(part, path).is_file() for part, path in OPTIONAL_ZCASH_SAPLING_PARTS)
    answer_models = sorted(
        (
            answer_model(m)
            for m in models.values()
            if "answers" in m
            and (has_vmlx or m.get("engine", "llama") != "vmlx")
            and (has_nano or m.get("engine", "llama") != "nano")
        ),
        key=lambda m: m["memory"],
    )
    if release["model"] not in [m["name"] for m in answer_models]:
        raise SystemExit(f"{release['model']}, the model that rewords, is not a model that answers in reference/models.json")
    parts = (
        list(PARTS)
        + (list(OPTIONAL_VMLX_PARTS) if has_vmlx else [])
        + (list(OPTIONAL_NANO_PARTS) if has_nano else [])
        + (list(OPTIONAL_PPV2_PARTS) if has_ppv2 else [])
        + (list(OPTIONAL_ZCASH_BASE_PARTS) if has_zcash else [])
        + (list(OPTIONAL_ZCASH_SAPLING_PARTS) if has_zcash_sapling else [])
    )
    manifest = {
        "release": release["release"],
        "build": build,
        "cloak_memory": round(release["cloak_memory_gib"] * 2**30),
        "model": release["model"],
        "answer_models": answer_models,
        "pins": [{"part": part, "path": path, "sha256": digest(part_file(part, path))} for part, path in parts],
    }
    voice = next((m for m in models.values() if m.get("local_voice")), None)
    if voice is not None:
        manifest["local_voice"] = {
            "name": voice["name"],
            "label": voice["label"],
            "memory": 0,
            "files": [file(voice, entry) for entry in voice["files"]],
        }
    if runtime_packs_out:
        manifest["runtime_packs"] = runtime_packs_out
    (resources / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
