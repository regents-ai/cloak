# /// script
# requires-python = ">=3.12"
# dependencies = ["keyring==25.7.0"]
# ///
"""Sign the final Windows installers for in-app updates on the release Mac."""

import argparse
import hashlib
import json
import os
import subprocess
from pathlib import Path
from urllib.parse import quote

import keyring


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Windows prerelease tag")
    parser.add_argument("--output", required=True, type=Path, help="Update feed JSON")
    parser.add_argument(
        "installers",
        nargs="+",
        type=Path,
        help="Final Authenticode-signed setup or MSI files",
    )
    args = parser.parse_args()
    windows = Path(__file__).resolve().parents[1]
    config = json.loads((windows / "src-tauri/tauri.conf.json").read_text())
    saved = keyring.get_password("sh.regents.cloak.windows.updates", "release")
    if not saved:
        parser.error("The release Mac's Windows update signing key is unavailable.")
    keys = json.loads(saved)
    if keys["public"] != config["plugins"]["updater"]["pubkey"]:
        parser.error("The release key does not match the Windows app's update key.")
    manifest = {"version": config["version"], "platforms": {}}
    formats = {".exe": "nsis", ".msi": "msi"}
    for installer in args.installers:
        flavor = formats.get(installer.suffix.lower())
        if not flavor:
            parser.error("Use a setup executable or MSI.")
        subprocess.run(
            [
                str(windows / "node_modules/.bin/tauri"),
                "signer",
                "sign",
                "--app-version",
                config["version"],
                str(installer),
            ],
            env={
                **os.environ,
                "TAURI_SIGNING_PRIVATE_KEY": keys["private"],
                "TAURI_SIGNING_PRIVATE_KEY_PASSWORD": "",
            },
            check=True,
        )
        signature = Path(str(installer) + ".sig").read_text().strip()
        with installer.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        manifest["platforms"][f"windows-x86_64-{flavor}"] = {
            "url": f"https://github.com/regents-ai/cloak/releases/download/{quote(args.tag, safe='')}/{quote(installer.name)}",
            "signature": signature,
            "sha256": digest,
        }
    args.output.write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
