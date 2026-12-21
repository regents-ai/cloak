#!/usr/bin/env python3
"""Cross-language contract metadata & JCS conformance verifier for Regents Cloak.

Maintains an explicit honesty boundary between:
  1. **Contract metadata validation** (`reference/contracts-manifest.v1.json` &
     `reference/mcp-authz-matrix.v1.json`): checks manifest schema, declared source paths,
     MCP prefix coverage, and that Rust/Go/TypeScript test suites reference the shared
     fixture file (`reference/fixtures/jcs-policy-vectors.v1.json`). Metadata validation
     alone does NOT prove cross-language runtime wire equivalence.
  2. **Real serializer conformance verification**:
     - Python reference check on `reference/fixtures/jcs-policy-vectors.v1.json`
       (including absent/null distinction, UTF-16BE key ordering, safe integer bounds,
       `ApprovalBindingV3` signing payloads, and negative `invalidPayloads`).
     - Real **TypeScript** runtime execution (`node --test windows/tests/jcsConformance.test.ts`
       against `windows/src/lib/jcs.ts`), enabled by default when `node` is available.
     - Optional `--run-go` and `--run-rust` flags to execute the real Go (`handoff/jcs.go`)
       and Rust (`core/crates/cloak-core/src/jcs.rs`) test targets in build/CI slots.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST_PATH = ROOT / "reference/contracts-manifest.v1.json"
VECTORS_PATH = ROOT / "reference/fixtures/jcs-policy-vectors.v1.json"
MCP_MATRIX_PATH = ROOT / "reference/mcp-authz-matrix.v1.json"
MAX_JS_SAFE_INTEGER = (1 << 53) - 1

CONFORMANCE_TEST_FILES = {
    "rust": "core/crates/cloak-core/src/approval_contract.rs",
    "typescript": "windows/tests/jcsConformance.test.ts",
    "go": "handoff/companion_v3_test.go",
}


def _jcs_str(s: str) -> str:
    out = ['"']
    for ch in s:
        o = ord(ch)
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif ch == "\b":
            out.append("\\b")
        elif ch == "\f":
            out.append("\\f")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif o < 0x20:
            out.append(f"\\u{o:04x}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def jcs_canonical(value: object) -> str:
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        if abs(value) > MAX_JS_SAFE_INTEGER:
            raise ValueError(f"unsafe integer outside JS safe range: {value}")
        return str(value)
    if isinstance(value, str):
        return _jcs_str(value)
    if isinstance(value, list):
        return "[" + ",".join(jcs_canonical(x) for x in value) + "]"
    if isinstance(value, dict):
        items = sorted(value.items(), key=lambda kv: kv[0].encode("utf-16-be"))
        return "{" + ",".join(f"{_jcs_str(k)}:{jcs_canonical(v)}" for k, v in items) + "}"
    raise TypeError(f"Unsupported JCS type: {type(value)}")


def _parse_json_no_dups(raw: str) -> object:
    def _pairs_hook(pairs: list[tuple[str, object]]) -> dict[str, object]:
        out: dict[str, object] = {}
        for k, v in pairs:
            if k in out:
                raise KeyError(f"duplicateKey:{k}")
            out[k] = v
        return out

    return json.loads(raw, object_pairs_hook=_pairs_hook)


def verify_jcs_vectors() -> list[str]:
    """Validate reference/fixtures/jcs-policy-vectors.v1.json using the Python reference serializer."""
    errors: list[str] = []
    if not VECTORS_PATH.is_file():
        return [f"missing JCS vector file: {VECTORS_PATH}"]
    doc = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))
    vectors = doc.get("vectors", [])
    if len(vectors) < 9:
        errors.append("jcs-policy-vectors.v1.json must contain at least 9 conformance vectors")

    by_name: dict[str, dict[str, object]] = {}
    for vec in vectors:
        name = str(vec.get("name", "<unnamed>"))
        by_name[name] = vec
        canon = jcs_canonical(vec["payload"])
        digest = "sha256:" + hashlib.sha256(canon.encode("utf-8")).hexdigest()
        if canon != vec.get("canonicalJson"):
            errors.append(f"JCS canonical mismatch for {name}: got {canon!r}")
        if digest != vec.get("sha256"):
            errors.append(f"JCS sha256 mismatch for {name}: got {digest!r}")
        signing_map = vec.get("decisionSigningPayloads")
        if isinstance(signing_map, dict):
            for decision, expected in signing_map.items():
                payload = f"v3|{decision}|{canon}"
                sig_digest = "sha256:" + hashlib.sha256(payload.encode("utf-8")).hexdigest()
                if payload != expected.get("payload"):
                    errors.append(f"JCS decision signing payload mismatch for {name}/{decision}")
                if sig_digest != expected.get("sha256"):
                    errors.append(f"JCS decision signing sha256 mismatch for {name}/{decision}")

    for required in (
        "absent_vs_null_absent",
        "absent_vs_null_explicit_null",
        "integer_safe_boundaries",
        "unicode_utf16be_key_ordering",
        "approval_binding_v3_claim_and_fund",
        "approval_binding_v3_final_publish_unicode",
    ):
        if required not in by_name:
            errors.append(f"missing required JCS conformance vector {required!r}")

    invalids = doc.get("invalidPayloads", [])
    if len(invalids) < 4:
        errors.append("jcs-policy-vectors.v1.json must include at least 4 negative invalidPayloads cases")
    for bad in invalids:
        name = bad.get("name", "<unnamed>")
        raw_json = bad.get("rawJson", "")
        expected_err = bad.get("expectedError")
        try:
            parsed = _parse_json_no_dups(raw_json)
            jcs_canonical(parsed)
            errors.append(f"invalidPayload {name} unexpectedly succeeded (expected {expected_err})")
        except KeyError:
            if expected_err != "duplicateKey":
                errors.append(f"invalidPayload {name} raised duplicateKey, expected {expected_err}")
        except ValueError:
            if expected_err != "unsupportedNumber":
                errors.append(f"invalidPayload {name} raised unsupportedNumber, expected {expected_err}")
    return errors


def verify_mcp_authz_matrix() -> list[str]:
    errors: list[str] = []
    if not MCP_MATRIX_PATH.is_file():
        return [f"missing MCP authz matrix: {MCP_MATRIX_PATH}"]
    matrix = json.loads(MCP_MATRIX_PATH.read_text(encoding="utf-8"))
    prefixes: list[str] = []
    for dom in matrix.get("domains", []):
        if dom.get("remoteAllowedByDefault") is not False:
            errors.append(f"domain {dom.get('domainId')} must keep remoteAllowedByDefault=false")
        prefixes.extend(dom.get("prefixes", []))

    app_platform_rs = (ROOT / "core/crates/cloak-core/src/app_platform.rs").read_text(encoding="utf-8")
    discovered_prefixes = set(re.findall(r'"(cloak_[a-z0-9_]+_)"', app_platform_rs))
    for pfx in sorted(discovered_prefixes):
        if pfx not in prefixes:
            errors.append(f"unreviewed MCP tool prefix {pfx!r} in app_platform.rs missing from reference/mcp-authz-matrix.v1.json")

    local_ctx_swift_path = ROOT / "app/Sources/CloakDoor/LocalContextAPI.swift"
    if local_ctx_swift_path.is_file():
        local_ctx_swift = local_ctx_swift_path.read_text(encoding="utf-8")
        discovered_swift_prefixes = set(re.findall(r'hasPrefix\("(cloak_[a-z0-9_]+_)"\)', local_ctx_swift))
        for pfx in sorted(discovered_swift_prefixes):
            if pfx not in prefixes:
                errors.append(f"unreviewed Swift MCP prefix {pfx!r} in LocalContextAPI.swift missing from reference/mcp-authz-matrix.v1.json")

    return errors


def verify_contract_metadata() -> list[str]:
    """Metadata-only check: verifies declared in-repo contract sources and conformance test hooks exist."""
    errors: list[str] = []
    required_sources = [
        "core/crates/cloak-core/src/jcs.rs",
        "core/crates/cloak-core/src/approval_contract.rs",
        "core/crates/cloak-core/src/observation_receipt.rs",
        "core/crates/cloak-core/src/route_eligibility.rs",
        "core/crates/cloak-ffi/src/handles.rs",
        "handoff/jcs.go",
        "handoff/companion.go",
    ]
    if (ROOT / "desktop/crates").is_dir():
        required_sources.extend([
            "desktop/crates/cloak-desktop-service/src/lib.rs",
            "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
        ])
    if (ROOT / "app/Sources").is_dir():
        required_sources.extend([
            "app/Sources/CloakControl/PersonalAgentHome.swift",
            "app/Sources/CloakChat/CloudReceiptBundle.swift",
        ])
    if (ROOT / "windows/src").is_dir():
        required_sources.append("windows/src/lib/jcs.ts")

    for rel in required_sources:
        if not (ROOT / rel).is_file():
            errors.append(f"declared contract source missing: {rel}")

    for lang, rel in CONFORMANCE_TEST_FILES.items():
        if lang == "typescript" and not (ROOT / "windows/src").is_dir():
            continue
        path = ROOT / rel
        if not path.is_file():
            errors.append(f"declared {lang} JCS conformance test missing: {rel}")
        elif "jcs-policy-vectors.v1.json" not in path.read_text(encoding="utf-8"):
            errors.append(f"{lang} conformance test {rel} does not load reference/fixtures/jcs-policy-vectors.v1.json")
    return errors


def verify_runtime_serializers(
    *,
    run_ts: bool = True,
    run_go: bool = False,
    run_rust: bool = False,
) -> tuple[list[str], list[str]]:
    """Execute real language JCS conformance suites (returns `(executed_runtimes, errors)`)."""
    executed: list[str] = ["python-reference"]
    errors: list[str] = []

    if run_ts and (ROOT / "windows/tests/jcsConformance.test.ts").is_file():
        node = shutil.which("node")
        if not node:
            errors.append("node not found on PATH; cannot execute real TypeScript JCS conformance test")
        else:
            proc = subprocess.run(
                [node, "--test", "tests/jcsConformance.test.ts"],
                cwd=ROOT / "windows",
                capture_output=True,
                text=True,
            )
            executed.append("typescript(windows/src/lib/jcs.ts)")
            if proc.returncode != 0:
                errors.append(
                    f"TypeScript JCS conformance failed (exit {proc.returncode}): "
                    f"{(proc.stderr or proc.stdout).strip()}"
                )

    if run_go:
        go_bin = shutil.which("go")
        if not go_bin:
            errors.append("go not found on PATH; cannot execute real Go JCS conformance test")
        else:
            proc = subprocess.run(
                [go_bin, "test", "-run", "TestAllSharedJcsVectorsMatchGoJcsImplementation|TestApprovalBindingV3MatchesSharedJcsVectors", "."],
                cwd=ROOT / "handoff",
                capture_output=True,
                text=True,
            )
            executed.append("go(handoff/jcs.go)")
            if proc.returncode != 0:
                errors.append(
                    f"Go JCS conformance failed (exit {proc.returncode}): "
                    f"{(proc.stderr or proc.stdout).strip()}"
                )

    if run_rust:
        cargo = shutil.which("cargo")
        if not cargo:
            errors.append("cargo not found on PATH; cannot execute real Rust JCS conformance test")
        else:
            proc = subprocess.run(
                [cargo, "test", "--manifest-path", "core/Cargo.toml", "-p", "cloak-core", "shared_cross_language_jcs_vectors_match_rust_jcs_exactly"],
                cwd=ROOT,
                capture_output=True,
                text=True,
            )
            executed.append("rust(core/crates/cloak-core/src/jcs.rs)")
            if proc.returncode != 0:
                errors.append(
                    f"Rust JCS conformance failed (exit {proc.returncode}): "
                    f"{(proc.stderr or proc.stdout).strip()}"
                )

    return executed, errors


def build_contracts_manifest() -> dict[str, object]:
    matrix = json.loads(MCP_MATRIX_PATH.read_text(encoding="utf-8"))
    vectors = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))
    return {
        "schemaVersion": 2,
        "validationScope": "metadata_validation_plus_selected_runtime_conformance",
        "verificationBoundary": (
            "Manifest metadata checks file/schema alignment only and does NOT by itself prove "
            "cross-language runtime wire equivalence. Runtime equivalence requires executing each "
            "language's conformance suite in canonicalHashAuthority.conformanceSuites against sharedFixtureFile."
        ),
        "abi": {
            "kind": "json_c_abi_synchronized_stateful_handles",
            "entrypoints": [
                "cloak_ffi_invoke",
                "cloak_ffi_handle_open",
                "cloak_ffi_handle_invoke",
                "cloak_ffi_handle_close",
                "cloak_ffi_string_free",
            ],
            "handleImplementation": "core/crates/cloak-ffi/src/handles.rs",
        },
        "canonicalHashAuthority": {
            "spec": "RFC 8785 JCS",
            "authoritativeProducer": "core/crates/cloak-core/src/agent_home.rs:PolicyDimensions::canonical_hash",
            "sharedFixtureFile": "reference/fixtures/jcs-policy-vectors.v1.json",
            "vectorCount": len(vectors.get("vectors", [])),
            "invalidPayloadCount": len(vectors.get("invalidPayloads", [])),
            "implementations": {
                "rust": "core/crates/cloak-core/src/jcs.rs",
                "desktopGpui": "consumes_rust_core_directly (desktop/crates/cloak-desktop-service/src/lib.rs)",
                "typescript": "windows/src/lib/jcs.ts",
                "go": "handoff/jcs.go",
                "swift": "consumes_rust_ffi_authoritative_hash (app/Sources/CloakControl/PersonalAgentHome.swift)",
            },
            "conformanceSuites": {
                "rust": {
                    "testFile": "core/crates/cloak-core/src/approval_contract.rs",
                    "command": "cargo test --manifest-path core/Cargo.toml -p cloak-core shared_cross_language_jcs_vectors_match_rust_jcs_exactly",
                },
                "typescript": {
                    "testFile": "windows/tests/jcsConformance.test.ts",
                    "command": "node --test windows/tests/jcsConformance.test.ts",
                },
                "go": {
                    "testFile": "handoff/companion_v3_test.go",
                    "command": "go test -run TestAllSharedJcsVectorsMatchGoJcsImplementation ./handoff",
                },
                "pythonReference": {
                    "testFile": "scripts/test_codegen_contracts.py",
                    "command": "python3 scripts/codegen_contracts.py --check",
                },
                "swift": {
                    "mode": "consumes_rust_ffi_authoritative_hash",
                    "note": "Swift never forges authoritative PolicySnapshot hashes; it consumes Rust FFI PolicyDimensions::canonical_hash.",
                },
                "mobileSiblingRepos": {
                    "ios": "Packages/RegentsKit/Sources/RegentsCore/CloakCompanionModels.swift",
                    "android": "core/src/main/kotlin/com/regentslabs/mobile/core/model/CloakCompanionModels.kt",
                    "note": "Verified in sibling regents-ai/ios and regents-ai/android repositories; not executed by this repo's script.",
                },
            },
        },
        "contracts": {
            "ApprovalBindingV3": {
                "schemaVersion": 3,
                "rustSource": "core/crates/cloak-core/src/approval_contract.rs",
                "desktopGpuiSource": "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
                "typescriptSource": "windows/src/lib/jcs.ts",
                "swiftSource": "app/Sources/CloakControl/PersonalAgentHome.swift",
                "goSource": "handoff/companion.go",
                "iosSource": "Packages/RegentsKit/Sources/RegentsCore/CloakCompanionModels.swift",
                "androidSource": "core/src/main/kotlin/com/regentslabs/mobile/core/model/CloakCompanionModels.kt",
                "requiredFields": [
                    "schemaVersion",
                    "approvalId",
                    "operationKind",
                    "stage",
                    "destination",
                    "artifactOrArgsSha256",
                    "maxCostMicroUsd",
                    "currency",
                    "expiresAtRfc3339",
                    "policyEpoch",
                    "postureHash",
                    "challengeNonce",
                    "approvingPrincipalId",
                    "approvingDeviceId",
                ],
                "stages": ["claimOrFund", "finalPublish", "execute", "configure"],
            },
            "ObservationReceiptV2": {
                "schemaVersion": 2,
                "rustSource": "core/crates/cloak-core/src/observation_receipt.rs",
                "swiftSource": "app/Sources/CloakChat/CloudReceiptBundle.swift",
                "requiredBoundedFields": [
                    "requestedModel",
                    "providerReportedModel",
                    "verifiedExecutionEvidence",
                    "usage",
                    "scrubbingResult",
                    "recordingCoverage",
                ],
            },
            "RouteEligibilityPolicyV1": {
                "schemaVersion": 1,
                "rustSource": "core/crates/cloak-core/src/route_eligibility.rs",
                "catalogSource": "reference/provider-catalog.v1.json",
            },
        },
        "mcpAuthzSummary": {
            "matrixFile": "reference/mcp-authz-matrix.v1.json",
            "domainCount": len(matrix.get("domains", [])),
            "hardBlockedScopes": matrix.get("hardBlockedScopes", []),
        },
    }


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Verify/generate Cloak contract metadata manifest and run real JCS serializer conformance checks"
    )
    ap.add_argument("--check", action="store_true", help="Fail if contracts manifest, metadata, JCS vectors, MCP authz matrix, or enabled runtime serializers fail")
    ap.add_argument("--skip-ts", action="store_true", help="Skip executing the real TypeScript JCS conformance test (metadata + Python reference only)")
    ap.add_argument("--run-go", action="store_true", help="Also execute the real Go JCS conformance test in handoff/")
    ap.add_argument("--run-rust", action="store_true", help="Also execute the real Rust JCS conformance test in core/")
    args = ap.parse_args()

    errors = verify_jcs_vectors() + verify_mcp_authz_matrix() + verify_contract_metadata()
    executed, rt_errors = verify_runtime_serializers(
        run_ts=not args.skip_ts,
        run_go=args.run_go,
        run_rust=args.run_rust,
    )
    errors.extend(rt_errors)

    if errors:
        for e in errors:
            print(f"CONTRACT_CHECK_FAIL: {e}", file=sys.stderr)
        return 1

    rendered = json.dumps(build_contracts_manifest(), indent=2) + "\n"
    if args.check:
        if not MANIFEST_PATH.is_file() or MANIFEST_PATH.read_text(encoding="utf-8") != rendered:
            print(
                f"CONTRACT_MANIFEST_DRIFT: {MANIFEST_PATH} is missing or out of date. "
                "Run `python3 scripts/codegen_contracts.py`.",
                file=sys.stderr,
            )
            return 1
        not_executed = [
            name
            for name, ran in (
                ("go(handoff/jcs.go)", args.run_go),
                ("rust(core/crates/cloak-core/src/jcs.rs)", args.run_rust),
                ("typescript(windows/src/lib/jcs.ts)", not args.skip_ts),
            )
            if not ran
        ]
        suffix = f"; metadata-only (run in build slot): {', '.join(not_executed)}" if not_executed else ""
        print(
            f"CONTRACT_CODEGEN_OK: metadata + MCP authz matrix + JCS vectors verified "
            f"(executed serializers: {', '.join(executed)}{suffix})."
        )
        return 0

    MANIFEST_PATH.write_text(rendered, encoding="utf-8")
    print(f"CONTRACT_MANIFEST_WRITTEN: {MANIFEST_PATH} (executed serializers: {', '.join(executed)})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
