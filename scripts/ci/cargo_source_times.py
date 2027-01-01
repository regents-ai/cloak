"""Let Cargo recognize byte-identical files on a fresh verification checkout."""
import hashlib
import json
import os
from pathlib import Path
import subprocess


def sources():
    paths = subprocess.check_output(["git", "ls-files", "-z"])
    for name in os.fsdecode(paths).split("\0"):
        path = Path(name)
        if any(part.startswith(".env") for part in path.parts):
            continue
        if not path.is_symlink() and path.is_file():
            yield path


def main():
    cache = Path(os.environ["RUNNER_TEMP"]) / "cloak-build"
    cache.mkdir(exist_ok=True)
    manifest = cache / "sources.json"
    previous = json.loads(manifest.read_text()) if manifest.exists() else {}
    snapshot = {}
    reused = 0
    # Look up only paths from this checkout. Changed and newly added files
    # keep their checkout times, so normal Cargo invalidation still applies.
    for path in sources():
        stat = path.stat()
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        name = path.as_posix()
        entry = previous.get(name)
        if entry and entry[0] == digest and entry[1] == stat.st_mode:
            os.utime(path, ns=(stat.st_atime_ns, entry[2]))
            reused += 1
        snapshot[name] = [digest, stat.st_mode, path.stat().st_mtime_ns]

    manifest.write_text(json.dumps(snapshot))
    print(f"Retained timestamps for {reused} of {len(snapshot)} tracked files.")
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as env:
        build = cache / "intermediates"
        print(f"CARGO_BUILD_BUILD_DIR={build}", file=env)
        if os.environ.get("RUNNER_OS") == "Windows":
            print(f"ORT_CACHE_DIR={build / 'ort'}", file=env)
        # These jobs regenerate shell resources even when the Rust source is unchanged.
        job = os.environ.get("JOB_KEY", "")
        incremental = job == "windows-tauri-shell" or job.startswith(("linux-tauri-", "linux-installed-"))
        print(f"CARGO_INCREMENTAL={int(incremental)}", file=env)
        print("CARGO_NET_GIT_FETCH_WITH_CLI=true", file=env)


if __name__ == "__main__":
    main()
