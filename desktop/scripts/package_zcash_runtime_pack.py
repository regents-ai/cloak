#!/usr/bin/env python3
"""Package the native Zcash worker after signing. Omit --release-tag for local staging."""

import argparse
import gzip
import hashlib
import io
import json
import platform
import tarfile
from pathlib import Path
from urllib.parse import quote


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--notices", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--release-tag", help="Existing regents-ai/cloak release containing this archive")
    args = parser.parse_args()

    os_name = {"Darwin": "macos", "Windows": "windows", "Linux": "linux"}[platform.system()]
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(platform.machine().lower(), platform.machine().lower())
    target = f"{os_name}-{arch}"
    pack_id = "anon_funds_zcash"
    binary = "cloak-zcash-wallet.exe" if os_name == "windows" else "cloak-zcash-wallet"
    members = (
        ("zcash_wallet", binary, args.binary, 0o755),
        ("zcash_notices", "THIRD-PARTY-NOTICES.md", args.notices, 0o644),
    )

    # Hash the bytes we actually ship. Fixed ownership, permissions and timestamps
    # keep repackaging the same signed worker independent of the build directory.
    pins = []
    archive = io.BytesIO()
    with gzip.GzipFile(fileobj=archive, mode="wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for part, name, path, mode in members:
                data = path.read_bytes()
                info = tarfile.TarInfo(f"{pack_id}/{name}")
                info.mode, info.size = mode, len(data)
                tar.addfile(info, io.BytesIO(data))
                pins.append({"part": part, "path": info.name, "sha256": hashlib.sha256(data).hexdigest()})

    payload = archive.getvalue()
    digest = hashlib.sha256(payload).hexdigest()
    filename = f"Cloak-Runtime-anon-funds-zcash-{target}-{digest[:12]}.tar.gz"
    pack = {
        "id": pack_id,
        "targetOs": os_name,
        "targetArch": arch,
        "archiveSha256": digest,
        "archiveSize": len(payload),
        "parts": [pin["part"] for pin in pins],
    }
    if args.release_tag:
        tag = quote(args.release_tag, safe="")
        pack["archiveUrl"] = f"https://github.com/regents-ai/cloak/releases/download/{tag}/{filename}"
    args.out_dir.mkdir(parents=True, exist_ok=True)
    (args.out_dir / filename).write_bytes(payload)
    fragment = args.out_dir / f"{pack_id}-{target}.manifest-fragment.json"
    fragment.write_text(json.dumps({"pins": pins, "runtimePacks": [pack]}, indent=2) + "\n", encoding="utf-8")
    print(f"{digest}  {filename}")


if __name__ == "__main__":
    main()
