"""The offline manual may describe unavailable previews without admitting code."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


SPEC = importlib.util.spec_from_file_location("verify_prod_exclusion", Path(__file__).resolve().parents[1] / "scripts/verify_prod_exclusion.py")
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


class DocumentationExclusionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dist = Path(self.temp.name) / "dist"
        self.guide = self.dist / "user-guide"
        self.guide.mkdir(parents=True)
        self.data = {
            "entry": "/docs/cloak/inference", "docs_release": "0.11.0", "snapshot_date": "2026-12-14", "provenance": "Test fixture",
            "pages": [{"id": "/docs/cloak/inference", "title": "Unavailable previews", "group": "Guide", "html": "<p>STARFISH is excluded from production.</p>", "text": "STARFISH is excluded from production."}],
        }

    def write_snapshot(self, raw=None):
        if raw is None:
            raw = audit.GUIDE_DATA_PREFIX + json.dumps(self.data, separators=(",", ":")).replace("<", "\\u003c").encode() + audit.GUIDE_DATA_SUFFIX
        (self.guide / "content.js").write_bytes(raw)
        manifest = {
            "schema_version": 1, "generated_by": "cloak-user-guide-v1",
            "entry": self.data["entry"], "docs_release": self.data["docs_release"], "snapshot_date": self.data["snapshot_date"],
            "pages": [{"id": page["id"]} for page in self.data["pages"]],
            "files": [{"path": "content.js", "sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw)}],
        }
        self.write_manifest(manifest)
        return raw, manifest

    def write_manifest(self, manifest):
        (self.guide / "manifest.json").write_text(json.dumps(manifest))

    def test_preview_mentions_are_data_only_at_the_verified_guide_path(self):
        raw, _ = self.write_snapshot()
        self.assertEqual(audit.audit_dist_dir(self.dist), [])
        (self.dist / "app.js").write_bytes(raw)
        violations = audit.audit_dist_dir(self.dist)
        self.assertEqual(len(violations), 1)
        self.assertIn("dist/app.js", violations[0])
        self.assertIn("starfish", violations[0])

    def test_extra_code_is_rejected_even_with_a_matching_hash(self):
        raw, _ = self.write_snapshot()
        self.write_snapshot(raw + b"window.preview = 'starfish';\n")
        self.assertTrue(any("Invalid bundled documentation data" in error for error in audit.audit_dist_dir(self.dist)))

    def test_corrupt_hash_or_size_is_rejected(self):
        _, manifest = self.write_snapshot()
        manifest["files"][0]["sha256"] = "0" * 64
        self.write_manifest(manifest)
        self.assertTrue(any("SHA-256" in error for error in audit.audit_dist_dir(self.dist)))
        _, manifest = self.write_snapshot()
        manifest["files"][0]["bytes"] += 1
        self.write_manifest(manifest)
        self.assertTrue(any("size" in error for error in audit.audit_dist_dir(self.dist)))

    def test_unknown_format_and_missing_manifest_fail_without_preview_tokens(self):
        self.write_snapshot(b"window.CLOAK_GUIDE = {};\n")
        self.assertTrue(audit.audit_dist_dir(self.dist))
        self.write_snapshot()
        (self.guide / "manifest.json").unlink()
        self.assertTrue(audit.audit_dist_dir(self.dist))

    def test_page_ids_and_schema_must_match(self):
        _, manifest = self.write_snapshot()
        manifest["pages"][0]["id"] = "/docs/cloak/other"
        self.write_manifest(manifest)
        self.assertTrue(any("page IDs" in error for error in audit.audit_dist_dir(self.dist)))
        self.data["pages"][0]["html"] = {"unexpected": "object"}
        self.write_snapshot()
        self.assertTrue(any("string fields" in error for error in audit.audit_dist_dir(self.dist)))

    def test_executable_guide_files_keep_their_preview_scan(self):
        self.write_snapshot()
        for name in ("guide.js", "index.html", "guide.css"):
            with self.subTest(name=name):
                target = self.guide / name
                target.write_text("cloak_tacit_review")
                errors = audit.audit_dist_dir(self.dist)
                self.assertTrue(any(f"user-guide/{name}" in error and "cloak_tacit_review" in error for error in errors))
                target.unlink()


if __name__ == "__main__":
    unittest.main()
