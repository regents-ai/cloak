"""Adversarial unit tests for Linux sidecar staging & SHA-256 verification."""
from __future__ import annotations

import hashlib
import http.server
import importlib.util
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

LINUX_SCRIPTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(LINUX_SCRIPTS))
import _stage_common  # noqa: E402


def _load_module(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, LINUX_SCRIPTS / filename)
    mod = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(mod)
    return mod


class LinuxStagingSecurityTests(unittest.TestCase):
    def test_download_verified_enforces_sha256_fail_closed(self) -> None:
        payload = b"pinned-linux-sidecar-payload"
        expected = hashlib.sha256(payload).hexdigest()

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):  # noqa: N802
                self.send_response(200)
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *_args):
                return

        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        try:
            url = f"http://127.0.0.1:{srv.server_address[1]}/archive.tar.gz"
            with tempfile.TemporaryDirectory() as tmp:
                good = Path(tmp) / "good.bin"
                _stage_common.download_verified(url, expected, good, user_agent="cloak-test")
                self.assertEqual(good.read_bytes(), payload)

                bad = Path(tmp) / "bad.bin"
                with self.assertRaises(ValueError):
                    _stage_common.download_verified(url, "0" * 64, bad, user_agent="cloak-test")
                self.assertFalse(bad.exists(), "mismatched download must be deleted")
        finally:
            srv.shutdown()
            srv.server_close()

    def test_extract_tar_defends_against_symlink_clobber_and_escape(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            outside = root / "outside-secret.txt"
            outside.write_text("do-not-overwrite", encoding="utf-8")
            out_dir = root / "staged"
            out_dir.mkdir()
            (out_dir / "tor").symlink_to(outside)

            arc = root / "bundle.tar.gz"
            with tarfile.open(arc, "w:gz") as tf:
                f = tarfile.TarInfo("tor/tor")
                data = b"#!/bin/sh\necho tor\n"
                f.size, f.mode = len(data), 0o644
                tf.addfile(f, io.BytesIO(data))

                bad_sym = tarfile.TarInfo("tor/escape.so")
                bad_sym.type, bad_sym.linkname = tarfile.SYMTYPE, "../.."
                tf.addfile(bad_sym)

                good_sym = tarfile.TarInfo("tor/libevent.so")
                good_sym.type, good_sym.linkname = tarfile.SYMTYPE, "/abs/path/libevent.so.7"
                tf.addfile(good_sym)

            extracted = _stage_common.extract_tar_members(arc, out_dir, lambda _m, _b: out_dir, {"tor"})
            self.assertEqual(outside.read_text(encoding="utf-8"), "do-not-overwrite")
            self.assertFalse((out_dir / "tor").is_symlink())
            self.assertEqual((out_dir / "tor").stat().st_mode & 0o777, 0o755)
            self.assertFalse((out_dir / "escape.so").exists())
            self.assertEqual(os.readlink(out_dir / "libevent.so"), "libevent.so.7")
            self.assertIn("tor", extracted)

            with self.assertRaises(ValueError):
                _stage_common.extract_tar_members(arc, out_dir, lambda _m, _b: root, set())

    def test_stage_scripts_pin_https_urls_and_valid_sha256(self) -> None:
        tor_mod = _load_module("stage_tor", "stage-tor.py")
        llama_mod = _load_module("stage_llama", "stage-llama.py")
        self.assertTrue(tor_mod.ARCHIVE_BASE.startswith("https://"))
        self.assertTrue(llama_mod.RELEASE_BASE.startswith("https://"))
        self.assertTrue(llama_mod.LICENSE_URL.startswith("https://"))
        self.assertEqual(len(llama_mod.LICENSE_SHA), 64)
        for arch in ("x64", "arm64"):
            fname, sha = tor_mod.ASSETS[arch]
            self.assertTrue(fname.endswith(".tar.gz"))
            self.assertEqual(len(sha), 64)
            int(sha, 16)
        for key, entry in {**llama_mod.ASSETS, **llama_mod.CUDART_ASSETS}.items():
            tag, fname, sha = entry if len(entry) == 3 else (llama_mod.TAG, entry[0], entry[1])
            self.assertTrue(tag.startswith("b"), f"bad release tag for {key}")
            self.assertTrue(fname.endswith(".tar.gz"), f"bad filename for {key}")
            self.assertEqual(len(sha), 64, f"bad sha256 len for {key}")
            int(sha, 16)

    def test_rpm_verification_script_and_manual_update_channel_contract(self) -> None:
        rpm_script = LINUX_SCRIPTS / "verify-installed-rpm.sh"
        self.assertTrue(rpm_script.is_file(), "verify-installed-rpm.sh must exist")
        subprocess.run(["bash", "-n", str(rpm_script)], check=True)
        body = rpm_script.read_text(encoding="utf-8")
        for token in (
            "dnf install -y",
            "rpm -qp --qf '%{NAME}\\n'",
            'rpm -V --nomtime "${RPM_NAME}"',
            "runuser -u cloaktest",
            "/usr/bin/cloak-share-worker",
            "/usr/share/polkit-1/actions/sh.regents.cloak.policy",
            "/usr/bin/cloak doctor --json",
            'dnf remove -y "${RPM_NAME}"',
            '"updateChannel": "manual"',
        ):
            self.assertIn(token, body, f"verify-installed-rpm.sh missing expected check: {token}")

        repo_root = LINUX_SCRIPTS.parent.parent
        linux_conf = json.loads((repo_root / "windows/src-tauri/tauri.linux.conf.json").read_text(encoding="utf-8"))
        self.assertEqual(linux_conf["plugins"]["updater"]["endpoints"], [])
        updates_ui = (repo_root / "windows/src/components/WindowsUpdates.tsx").read_text(encoding="utf-8")
        self.assertIn("Linux updates are manual", updates_ui)


if __name__ == "__main__":
    unittest.main()
