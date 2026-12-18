"""Stage the Tor Project's own x64 Windows tor, the release the Mac app ships."""
import hashlib
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory

BUNDLE = "16.0.4"
TOR = "0.4.9.18"
ARCHIVE = (f"https://archive.torproject.org/tor-package-archive/torbrowser/{BUNDLE}/"
           f"tor-expert-bundle-windows-x86_64-{BUNDLE}.tar.gz")
# Verified the Tor Project’s signed checksum list for 16.0.4.
ARCHIVE_SHA = "a604c095282582fb7a466a47c945715f0ea148cbe8bbfe71a070970c702dbbd9"


def download(url, digest, path):
    with urllib.request.urlopen(url, timeout=90) as response, path.open("wb") as out:
        checksum = hashlib.sha256()
        while chunk := response.read(1024 * 1024):
            out.write(chunk)
            checksum.update(chunk)
    if checksum.hexdigest() != digest:
        raise ValueError(f"Unexpected SHA-256 for {url}")


def stage(output):
    output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory() as tmp:
        archive = Path(tmp) / "tor.tar.gz"
        download(ARCHIVE, ARCHIVE_SHA, archive)
        with tarfile.open(archive) as package:
            # tor.exe and any library the bundle puts beside it; nothing else is run.
            beside = [m for m in package.getmembers()
                      if m.isfile() and m.name.startswith("tor/") and m.name.count("/") == 1
                      and (m.name == "tor/tor.exe" or m.name.endswith(".dll"))]
            if "tor/tor.exe" not in {m.name for m in beside}:
                raise ValueError("Missing tor/tor.exe in the Tor expert bundle")
            for member in beside:
                (output / Path(member.name).name).write_bytes(package.extractfile(member).read())
    if sys.platform == "win32":
        version = subprocess.check_output([str(output / "tor.exe"), "--version"], text=True)
        if f"Tor version {TOR}" not in version:
            raise ValueError(f"Expected tor {TOR}: {version.strip()}")


if __name__ == "__main__":
    stage(Path(sys.argv[1]))
