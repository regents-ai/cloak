#!/usr/bin/env python3
"""Generate and verify Cloak's release-specific, provenance-backed Capability Manifest.

Separates four distinct claims for every capability:
  1. sourceImplementation       (static source inspection)
  2. callerWiring               (per-platform live caller presence: rustCore/macos/windows/linux/ios/android)
  3. behavioralVerification     (compiled/runtime test record bound to exact file-tree SHA-256 + platform)
  4. releasedArtifactAvailability (explicit release artifact reference — never inferred from version strings)

A capability reaches statusTier == "enforced" ONLY when source implementation, caller wiring,
AND passing, non-stale behavioral verification evidence exist for its declared target platform(s).
Missing, failed, stale, or wrong-platform evidence keeps statusTier honestly at "implemented".

Usage:
  python3 scripts/generate_capability_manifest.py          # write reference/capability-manifest.v1.json
  python3 scripts/generate_capability_manifest.py --check  # fail if on-disk manifest is stale
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUTPUT_PATH = ROOT / "reference/capability-manifest.v1.json"
EVIDENCE_PATH = ROOT / "reference/verification-evidence.v1.json"


def _read(rel: str) -> str:
    p = ROOT / rel
    return p.read_text(encoding="utf-8") if p.is_file() else ""


def compute_files_sha256(rel_paths: list[str], root: Path = ROOT) -> str:
    h = hashlib.sha256()
    for rel in sorted(set(rel_paths)):
        p = root / rel
        h.update(rel.encode("utf-8"))
        h.update(b"\0")
        if p.is_file():
            # Normalize CRLF -> LF so Windows core.autocrlf checkouts hash identically to macOS/Linux.
            h.update(p.read_bytes().replace(b"\r\n", b"\n"))
        else:
            h.update(b"<MISSING>")
        h.update(b"\0")
    return "sha256:" + h.hexdigest()


def load_verification_evidence(evidence_path: Path = EVIDENCE_PATH) -> list[dict[str, object]]:
    if not evidence_path.is_file():
        return []
    raw = json.loads(evidence_path.read_text(encoding="utf-8"))
    records = raw.get("records", [])
    return records if isinstance(records, list) else []


def evaluate_behavioral_verification(
    capability_id: str,
    required_platforms: list[str],
    tracked_files: list[str],
    records: list[dict[str, object]],
    root: Path = ROOT,
) -> tuple[bool, dict[str, object]]:
    live_sha = compute_files_sha256(tracked_files, root=root)
    per_platform: dict[str, dict[str, object]] = {}
    all_passed = True

    for plat in required_platforms:
        matching = [
            r for r in records
            if r.get("capabilityId") == capability_id and r.get("platform") == plat
        ]
        if not matching:
            all_passed = False
            per_platform[plat] = {
                "status": "awaiting_behavioral_verification",
                "expectedFilesSha256": live_sha,
                "command": None,
                "suite": None,
                "configuration": None,
                "candidateCommitSha": None,
            }
            continue

        rec = matching[-1]
        rec_status = str(rec.get("status", "not_run"))
        rec_sha = str(rec.get("verifiedFilesSha256", ""))
        rec_files = sorted(set(str(x) for x in rec.get("verifiedFiles", [])))
        expected_files = sorted(set(tracked_files))
        if rec_status != "passed":
            all_passed = False
            eff_status = "failed" if rec_status == "failed" else "awaiting_behavioral_verification"
        elif rec_files != expected_files or rec_sha != live_sha:
            all_passed = False
            eff_status = "stale"
        else:
            eff_status = "passed"

        per_platform[plat] = {
            "status": eff_status,
            "verifiedFilesSha256": rec_sha or None,
            "expectedFilesSha256": live_sha,
            "command": rec.get("command"),
            "suite": rec.get("suite"),
            "configuration": rec.get("configuration"),
            "candidateCommitSha": rec.get("candidateCommitSha"),
            "recordedAt": rec.get("recordedAt"),
        }

    overall = "passed" if (all_passed and required_platforms) else (
        "failed"
        if any(v["status"] == "failed" for v in per_platform.values())
        else ("stale" if any(v["status"] == "stale" for v in per_platform.values()) else "awaiting_behavioral_verification")
    )
    return all_passed and bool(required_platforms), {
        "overallStatus": overall,
        "requiredPlatforms": required_platforms,
        "trackedFiles": sorted(set(tracked_files)),
        "liveFilesSha256": live_sha,
        "platforms": per_platform,
    }


def _provider_group_key(entry: dict[str, object]) -> str:
    pid = str(entry.get("id", ""))
    if pid.startswith("orbio_"):
        return "orbio"
    return pid


def _unreleased_artifact_note(note: str | None = None) -> dict[str, object]:
    return {
        "released": False,
        "artifact": None,
        "note": note
        or "Not yet bound to a signed shipped release artifact; source-tree version strings do not establish release availability.",
    }


def _read_json_or_empty(rel: str) -> dict[str, object]:
    raw = _read(rel)
    if not raw.strip():
        return {}
    parsed = json.loads(raw)
    return parsed if isinstance(parsed, dict) else {}


def _read_desktop_gpui_version() -> str | None:
    raw = _read("desktop/Cargo.toml")
    if not raw:
        return None
    m = re.search(
        r"(?ms)^\[workspace\.package\]\s*.*?^version\s*=\s*\"([^\"]+)\"",
        raw,
    )
    return m.group(1).strip() if m else None


def build_manifest(evidence_records: list[dict[str, object]] | None = None) -> dict[str, object]:
    records = load_verification_evidence() if evidence_records is None else evidence_records
    mac_release = _read_json_or_empty("app/release.json")
    tauri_conf = _read_json_or_empty("windows/src-tauri/tauri.conf.json")
    desktop_gpui_ver = _read_desktop_gpui_version()
    catalog = json.loads(_read("reference/provider-catalog.v1.json"))
    providers = catalog.get("providers", [])

    local_routes = [p for p in providers if p.get("id") == "local" or p.get("doorRoute") == "local"]
    cloud_routes = [p for p in providers if p not in local_routes]
    cloud_groups = sorted({_provider_group_key(p) for p in cloud_routes})

    tla_models = len(list((ROOT / "formal/models").glob("*.tla")))
    tla_cfgs = len(list((ROOT / "formal/models").glob("*.cfg")))

    platform_lib_rs = _read("desktop/crates/cloak-platform/src/lib.rs")
    updater_rs = _read("desktop/crates/cloak-desktop/src/updater.rs")
    strict_offline_pauses_updates = (
        "pub fn evaluate_signed_updater_gate(" in platform_lib_rs
        and "if offline_session_enforced {" in platform_lib_rs
        and "evaluate_signed_updater_gate(" in updater_rs
        and "sess.offline_session_enforced" in updater_rs
    )

    bench_py = _read("scripts/bench_memory.py")
    live_mem_fail_closed = "measurement_failed" in bench_py and "valid_samples" in bench_py

    mem_gov_rs = _read("core/crates/cloak-core/src/memory_governor.rs")
    handles_rs = _read("core/crates/cloak-ffi/src/handles.rs")
    desktop_service_rs = _read("desktop/crates/cloak-desktop-service/src/service.rs")
    desktop_lifecycle_rs = _read("desktop/crates/cloak-desktop-service/src/domains/lifecycle.rs")
    desktop_antseed_rs = _read("desktop/crates/cloak-desktop-service/src/domains/antseed.rs")
    desktop_voice_rs = _read("desktop/crates/cloak-desktop-service/src/domains/voice.rs")
    gov_unified_admission = (
        "try_acquire_auxiliary" in mem_gov_rs
        and "try_acquire_work_lease" in mem_gov_rs
        and "release_work_lease_with_token" in mem_gov_rs
        and "abort_work_lease_preemption" in mem_gov_rs
    )
    gov_desktop_wired = (
        gov_unified_admission
        and '"try_acquire_work_lease"' in handles_rs
        and '"abort_work_lease_preemption"' in handles_rs
        and "try_acquire_auxiliary" in handles_rs
        and "init_memory_governor" in desktop_service_rs
        and "set_memory_budget(" in desktop_service_rs
        and "try_acquire_work_lease(" in desktop_lifecycle_rs
        and "release_work_lease_with_token(WorkLeaseKind::Prover" in desktop_lifecycle_rs
        and "try_acquire_work_lease(" in desktop_antseed_rs
        and "release_work_lease_with_token(WorkLeaseKind::Antseed" in desktop_antseed_rs
        and "stop_and_confirm(" in desktop_antseed_rs
        and "try_acquire_auxiliary(" in desktop_voice_rs
    )

    agent_home_rs = _read("core/crates/cloak-core/src/agent_home.rs")
    approval_contract_rs = _read("core/crates/cloak-core/src/approval_contract.rs")
    has_jcs_policy_hash = "sha256_prefixed_jcs" in agent_home_rs

    desktop_agent_home_svc_rs = _read("desktop/crates/cloak-desktop-service/src/domains/agent_home.rs")
    desktop_agent_home_ui_rs = _read("desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs")
    gpui_consumes_authoritative = (
        "sha256_prefixed_jcs(&dims)" in desktop_service_rs
        and "canonical_hash()" in desktop_agent_home_svc_rs
        and "compute_posture_hash(" in desktop_agent_home_ui_rs
    )
    authoritative_hash_wired = has_jcs_policy_hash and gpui_consumes_authoritative

    route_elig_exists = (ROOT / "core/crates/cloak-core/src/route_eligibility.rs").is_file()
    approval_v3_exists = (ROOT / "core/crates/cloak-core/src/approval_contract.rs").is_file()
    approval_v3_wired = (
        approval_v3_exists
        and "requires_approval_binding_v3" in approval_contract_rs
        and "verify_approval_binding_for_execution" in agent_home_rs
        and "recover_handoff_commit" in agent_home_rs
        and "upgrade_legacy_handoff_proposal" in agent_home_rs
        and "approve_staged_handoff_proposal(" in desktop_agent_home_svc_rs
        and "recover_handoff_commit_authorized(" in desktop_agent_home_svc_rs
        and "upgrade_legacy_handoff_proposal(" in desktop_agent_home_svc_rs
        and "requires_approval_binding_v3(&p.op_id)" in desktop_agent_home_ui_rs
    )
    obs_receipt_exists = (ROOT / "core/crates/cloak-core/src/observation_receipt.rs").is_file()
    pin_updates_exists = (ROOT / "core/crates/cloak-core/src/pin_updates.rs").is_file()
    local_server_door_rs = _read("core/crates/cloak-door/src/local_server.rs")
    local_engines_svc_rs = _read("desktop/crates/cloak-desktop-service/src/domains/local_runtime/engines.rs")
    local_engines_ui_rs = _read("desktop/crates/cloak-desktop/src/spheres/local/engines.rs")
    local_discovery_present = (
        "pub fn discover_local_servers_blocking(" in local_engines_svc_rs
        and "pub fn is_numeric_loopback_url(" in local_server_door_rs
    )
    local_discovery_wired = (
        local_discovery_present and "discover_local_servers_blocking(" in local_engines_ui_rs
    )
    paranoid_rs = _read("core/crates/cloak-core/src/paranoid.rs")
    paranoid_door_rs = _read("core/crates/cloak-door/src/server.rs")
    door_gateway_rs = _read("desktop/crates/cloak-desktop-service/src/domains/door_gateway.rs")
    workspace_rs = _read("desktop/crates/cloak-desktop/src/workspace.rs")
    paranoid_win_tsx = _read("windows/src/views/ChatView.tsx")
    paranoid_impl = (
        "evaluate_paranoid_status" in paranoid_rs
        and "verify_final_outbound_payload" in paranoid_rs
        and "/v1/cloak/paranoid/status" in paranoid_door_rs
    )
    paranoid_gpui_wired = (
        "evaluate_paranoid_status(" in door_gateway_rs
        and "door.paranoid.status.pill_label" in workspace_rs
    )
    paranoid_wired = paranoid_impl and paranoid_gpui_wired and "paranoidAction" in paranoid_win_tsx

    visa_core_rs = _read("core/crates/cloak-core/src/visa/mod.rs")
    visa_tasks_rs = _read("core/crates/cloak-core/src/visa/tasks.rs")
    visa_mcp_rs = _read("core/crates/cloak-core/src/visa/mcp.rs")
    visa_ffi_rs = _read("core/crates/cloak-ffi/src/dispatch/visa.rs")
    visa_gpui_rs = _read("desktop/crates/cloak-desktop/src/spheres/work/visa.rs")
    visa_win_rs = _read("windows/src-tauri/src/visa.rs")
    visa_win_tsx = _read("windows/src/views/VisaView.tsx")
    visa_impl = (
        "pub async fn run_in(" in visa_core_rs
        and "verify_approval_binding_for_execution" in visa_tasks_rs
        and "cloak_visa_propose_submission" in visa_mcp_rs
        and "pub(super) fn dispatch(" in visa_ffi_rs
    )
    visa_gpui_wired = (
        "work_subview_visible" in visa_gpui_rs
        and "VirtualList" in visa_gpui_rs
        and "visa_local_action" in visa_gpui_rs
    )
    visa_win_wired = "visa_action" in visa_win_rs and "VirtualList" in visa_win_tsx and "isVisible" in visa_win_tsx
    visa_wired = visa_impl and visa_gpui_wired and visa_win_wired

    notable_routes = []
    for p in providers:
        pm = p.get("privacyMatrix", {})
        ret = pm.get("retentionPolicy", {}) if isinstance(pm, dict) else {}
        notable_routes.append(
            {
                "id": p.get("id"),
                "displayName": p.get("displayName"),
                "doorRoute": p.get("doorRoute"),
                "protocol": p.get("protocol"),
                "requiredProfile": p.get("requiredProfile"),
                "torSupport": p.get("torSupport"),
                "plaintextAccess": pm.get("plaintextAccess"),
                "verificationStatus": pm.get("verificationStatus"),
                "executionLocation": pm.get("executionLocation"),
                "accountLinkage": pm.get("accountLinkage"),
                "retentionKind": ret.get("kind") if isinstance(ret, dict) else None,
                "cancellationSemantics": p.get("cancellationSemantics"),
                "supportedPlatforms": p.get("supportedPlatforms"),
            }
        )

    mac_ver = str(mac_release.get("release", "retired"))
    tauri_ver = str(tauri_conf.get("version", "retired"))

    def status_tier(impl_present: bool, wired: bool, behav_ok: bool) -> str:
        if impl_present and wired and behav_ok:
            return "enforced"
        if impl_present:
            return "implemented"
        return "documented"

    bench_ok, bench_behav = evaluate_behavioral_verification(
        "memory_benchmark_live_gate",
        ["cross_platform"],
        ["scripts/bench_memory.py", "scripts/test_bench_memory.py"],
        records,
    )
    auth_hash_ok, auth_hash_behav = evaluate_behavioral_verification(
        "authoritative_policy_hash",
        ["rust_core", "macos"],
        [
            "core/crates/cloak-core/src/agent_home.rs",
            "desktop/crates/cloak-desktop-service/src/service.rs",
            "desktop/crates/cloak-desktop-service/src/domains/agent_home.rs",
            "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
        ],
        records,
    )
    v3_ok, v3_behav = evaluate_behavioral_verification(
        "exact_effect_approval_binding_v3",
        ["rust_core", "macos"],
        [
            "core/crates/cloak-core/src/approval_contract.rs",
            "core/crates/cloak-core/src/agent_home.rs",
            "desktop/crates/cloak-desktop-service/src/domains/agent_home.rs",
            "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
        ],
        records,
    )
    gov_ok, gov_behav = evaluate_behavioral_verification(
        "universal_memory_governor",
        ["rust_core", "macos"],
        [
            "core/crates/cloak-core/src/memory_governor.rs",
            "core/crates/cloak-ffi/src/handles.rs",
            "desktop/crates/cloak-desktop-service/src/service.rs",
            "desktop/crates/cloak-desktop-service/src/domains/lifecycle.rs",
            "desktop/crates/cloak-desktop-service/src/domains/antseed.rs",
            "desktop/crates/cloak-desktop-service/src/domains/voice.rs",
        ],
        records,
    )
    offline_ok, offline_behav = evaluate_behavioral_verification(
        "strict_offline_pauses_updates",
        ["macos"],
        [
            "desktop/crates/cloak-platform/src/lib.rs",
            "desktop/crates/cloak-desktop/src/updater.rs",
        ],
        records,
    )
    paranoid_ok, paranoid_behav = evaluate_behavioral_verification(
        "paranoid_local_first_consultation",
        ["rust_core", "macos", "windows", "linux"],
        [
            "core/crates/cloak-core/src/paranoid.rs",
            "core/crates/cloak-door/src/server.rs",
            "desktop/crates/cloak-desktop-service/src/domains/door_gateway.rs",
            "desktop/crates/cloak-desktop/src/workspace.rs",
            "windows/src/views/ChatView.tsx",
        ],
        records,
    )
    visa_ok, visa_behav = evaluate_behavioral_verification(
        "visa_local_workspace",
        ["rust_core", "macos", "windows", "linux"],
        [
            "core/crates/cloak-core/src/visa/mod.rs",
            "core/crates/cloak-core/src/visa/files.rs",
            "core/crates/cloak-core/src/visa/runtime.rs",
            "core/crates/cloak-core/src/visa/tasks.rs",
            "core/crates/cloak-core/src/visa/mcp.rs",
            "core/crates/cloak-ffi/src/dispatch/visa.rs",
            "desktop/crates/cloak-desktop/src/spheres/work/visa.rs",
            "desktop/crates/cloak-desktop/src/spheres/work/schema.rs",
            "windows/src-tauri/src/visa.rs",
            "windows/src/views/VisaView.tsx",
        ],
        records,
    )

    # The desktop shells share the same Rust callers. Behavioral evidence still
    # belongs to one exact source snapshot and one target OS at a time.
    def wallet_capability(
        capability_id: str, files: list[str], site: str, implemented: bool, wired: bool,
        default_state: str, delta: str, gate: str = "none",
    ) -> dict[str, object]:
        platforms = ["macos", "windows", "linux"]
        present = implemented and all(_read(path) for path in files)
        passed, verification = evaluate_behavioral_verification(capability_id, platforms, files, records)
        return {
            "id": capability_id,
            "pillar": "Private Funds",
            "platform": "cross_platform_desktop",
            "release": "source",
            "featureGate": gate,
            "runtimePackDependency": None,
            "defaultState": default_state,
            "enforcementSite": site,
            "sourceImplementation": "present" if present else "absent",
            "callerWiring": {
                platform: "wired" if present and wired else "pending"
                for platform in ("rustCore", *platforms)
            },
            "behavioralVerification": verification,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": files,
            "statusTier": status_tier(present, wired, passed),
            "releaseDeltaNote": delta,
        }

    core = "core/crates/cloak-core/src"
    door = "core/crates/cloak-door/src"
    service = "desktop/crates/cloak-desktop-service/src/domains"
    panel = "desktop/crates/cloak-desktop/src/spheres"
    center = f"{panel}/cloud/overview/wallet_center"
    shared_files = [
        "desktop/Cargo.lock",
        *(f"{core}/{name}.rs" for name in (
            "credentials", "storage", "shared_wallet", "shared_wallet/backup", "shared_wallet/tests",
        )),
    ]
    account_files = [
        *shared_files,
        f"{service}/shared_wallet.rs",
        f"{service}/shared_wallet/activity.rs",
        f"{panel}/cloud.rs",
        f"{center}.rs",
        f"{center}/accounts.rs",
        f"{center}/activity.rs",
        f"{center}/editor.rs",
    ]
    wallet_rs = _read(f"{core}/shared_wallet.rs")
    service_rs = _read(f"{service}/shared_wallet.rs")
    account_wiring = all((
        "self.render_wallet_center(" in _read(f"{panel}/cloud.rs"),
        "service.shared_wallet_apply(" in _read(f"{center}.rs"),
        "self.verify_wallet_owner(" in service_rs,
        "shared_wallet::apply(" in service_rs,
    ))
    access_files = [
        *account_files,
        f"{center}/permissions.rs",
        f"{service}/context_backend.rs",
        f"{core}/wallet_access.rs",
        f"{door}/server/connected_apps.rs",
        f"{door}/context_api.rs",
        f"{door}/context_api/shared_wallet.rs",
        f"{door}/context_api/tests/wallet_access.rs",
    ]
    access_rs = _read(f"{core}/wallet_access.rs")
    access_wiring = account_wiring and all((
        "Access::Propose" in _read(f"{center}/permissions.rs"),
        "access.grant_checked(" in service_rs,
        "access.revoke(" in service_rs,
        "fn wallet_access_epoch(" in _read(f"{service}/context_backend.rs"),
        "shared_wallet::dispatch(" in _read(f"{door}/context_api.rs"),
        "CONTEXT_CALL.try_with(" in _read(f"{door}/context_api/shared_wallet.rs"),
    ))
    sf_crate = "wallet/starfish-native/src"
    sf_service = f"{service}/wallet_review/starfish_wallet.rs"
    sf_panel = f"{panel}/private_funds/tacit"
    sf_files = [
        *shared_files,
        "wallet/starfish-native/Cargo.toml",
        *(f"{sf_crate}/{name}.rs" for name in ("lib", "replay", "spend", "recovery", "backup", "vault")),
        sf_service,
        f"{sf_panel}/wallet.rs",
        f"{sf_panel}/wallet/native.rs",
        f"{core}/starfish_live/history.rs",
    ]
    sf_wiring = all((
        "service.starfish_wallet(" in "".join(_read(f"{sf_panel}/wallet/native.rs").split()),
        "Action::UseEvm(" in _read(f"{sf_panel}/wallet/native.rs"),
        "shared_wallet::tacit_signature(" in _read(sf_service),
        "spend::prove_while_active(" in _read(sf_service),
        "self.verify_wallet_owner(" in _read(sf_service),
    ))

    pay_core = "core/crates/cloak-core/src/tacit_pay.rs"
    pay_scopes = "core/crates/cloak-core/src/permissions.rs"
    pay_door = "core/crates/cloak-door/src/context_api.rs"
    pay_tools = "core/crates/cloak-door/src/context_api/tacit_pay.rs"
    pay_ui = "desktop/crates/cloak-desktop/src/spheres/private_funds/tacit.rs"
    pay_state = "desktop/crates/cloak-desktop/src/spheres/private_funds/state.rs"
    pay_tests = [
        "core/crates/cloak-core/tests/tacit_pay.rs",
        "core/crates/cloak-door/tests/tacit_review_gate.rs",
        "reference/fixtures/tacit-pay.v1.json",
    ]
    pay_impl = "pub fn review(" in _read(pay_core) and all(
        scope in _read(pay_scopes) for scope in ("CheckTacitPay", "DraftTacitPay")
    )
    pay_local = "tacit_pay::dispatch(" in _read(pay_door) and all(
        tool in _read(pay_tools) for tool in ("cloak_tacit_check_pay", "cloak_tacit_draft_pay")
    )
    pay_wired = pay_impl and pay_local and "tacit_pay::review(" in _read(pay_ui) and "edit_pay_eth" in _read(pay_state)
    pay_ok, pay_behav = evaluate_behavioral_verification(
        "tacit_pay_review",
        ["rust_core", "macos", "windows", "linux"],
        [pay_core, pay_scopes, pay_door, pay_tools, pay_ui, pay_state, *pay_tests],
        records,
    )

    quick_bar = "desktop/crates/cloak-desktop/src/router/command_wheel.rs"
    quick_panel = "desktop/crates/cloak-desktop/src/router/command_wheel/quick_bar.rs"
    voice_call = "desktop/crates/cloak-desktop/src/router/command_wheel/conversation.rs"
    voice_service = "desktop/crates/cloak-desktop-service/src/domains/voice.rs"
    dictate_helper = "desktop/helpers/macos-dictate/cloak-dictate.rs"
    quick_impl = "voice_dictate_in" in _read(voice_service)
    quick_mac = (
        quick_impl and "quick-bar-mic" in _read(quick_bar)
        and "quick-bar-mic" in _read(quick_panel) and "PARTIAL:" in _read(dictate_helper)
    )
    quick_ok, quick_behav = evaluate_behavioral_verification(
        "quick_bar_dictation",
        ["macos"],
        [quick_bar, quick_panel, voice_call, voice_service, dictate_helper, "desktop/scripts/build_macos_dev.sh"],
        records,
    )

    capabilities = [
        wallet_capability(
            "shared_wallet_accounts", account_files, f"{service}/shared_wallet.rs:shared_wallet_apply",
            "pub fn apply(" in wallet_rs and "pub fn signer_for_app(" in wallet_rs,
            account_wiring, "existing_accounts_preserved",
            "Source only. Owner-reviewed address creation, backup, recovery and per-app EVM account selection.",
        ),
        wallet_capability(
            "shared_wallet_agent_access", access_files, f"{door}/context_api/shared_wallet.rs:dispatch",
            "pub fn grant_checked(" in access_rs and "pub fn propose(" in access_rs,
            access_wiring, "denied_until_owner_grant",
            "Source only. Expiring local app grants expose selected Base addresses and optional unsigned USDC drafts. No agent signing or execution.",
        ),
        wallet_capability(
            "starfish_native_wallet", sf_files, f"{sf_service}:starfish_wallet",
            ".prove(" in _read(f"{sf_crate}/spend.rs") and "pub fn evm_root(" in _read(f"{sf_crate}/lib.rs"),
            sf_wiring, "owner_setup_required",
            "Source only. Native note scans, spend proofs and recovery preparation require user setup. The owner can initialize Starfish from a selected EVM account. No submission.",
            gate="pack-private-crypto",
        ),
        {
            "id": "strict_offline_pauses_updates",
            "pillar": "Security & Updates",
            "platform": "macos",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "enabled_when_offline_session_active",
            "enforcementSite": "desktop/crates/cloak-platform/src/lib.rs:evaluate_signed_updater_gate",
            "sourceImplementation": "present" if strict_offline_pauses_updates else "absent",
            "callerWiring": {"macos": "wired" if strict_offline_pauses_updates else "absent"},
            "behavioralVerification": offline_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": ["source_inspection", "scripts/test_capability_manifest.py"],
            "statusTier": status_tier(strict_offline_pauses_updates, strict_offline_pauses_updates, offline_ok),
            "releaseDeltaNote": "0.10.x Stable README documented Strict Offline Session as separate from Sparkle updates; GPUI desktop source pauses clearnet update checks while Strict Offline Session is enforced (awaits compiled macOS behavioral record to graduate beyond implemented).",
        },
        {
            "id": "memory_benchmark_live_gate",
            "pillar": "Verification & Resource Control",
            "platform": "cross_platform",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "fail_closed_on_missing_sample",
            "enforcementSite": "scripts/bench_memory.py:sample_process",
            "sourceImplementation": "present" if live_mem_fail_closed else "absent",
            "callerWiring": {"cross_platform": "wired" if live_mem_fail_closed else "absent"},
            "behavioralVerification": bench_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note("Developer/CI benchmark gate; not a shipped end-user binary."),
            "verificationEvidence": ["scripts/test_bench_memory.py"],
            "statusTier": status_tier(live_mem_fail_closed, live_mem_fail_closed, bench_ok),
            "releaseDeltaNote": "Static source checks (--static-checks / --smoke) are explicitly separated from runtime memory sampling (--live-pid / --live-tree-pid), which fails closed on missing samples and is behaviorally verified by scripts/test_bench_memory.py.",
        },
        {
            "id": "authoritative_policy_hash",
            "pillar": "Personal Agent Home & Policy",
            "platform": "macos_and_rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "rust_jcs_authoritative_wired_awaiting_compiled_verification",
            "enforcementSite": "core/crates/cloak-core/src/agent_home.rs:PolicyDimensions::canonical_hash",
            "sourceImplementation": "present" if (has_jcs_policy_hash and gpui_consumes_authoritative) else "absent",
            "callerWiring": {
                "rustCore": "wired" if has_jcs_policy_hash else "absent",
                "macos": "wired" if authoritative_hash_wired else "pending",
                "windows": "pending",
                "linux": "pending",
                "ios": "pending",
                "android": "pending",
            },
            "behavioralVerification": auth_hash_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/jcs.rs",
                "reference/fixtures/jcs-policy-vectors.v1.json",
                "desktop/crates/cloak-desktop-service/src/domains/agent_home.rs",
                "desktop/crates/cloak-desktop/src/spheres/apps/agent_home.rs",
            ],
            "statusTier": status_tier(has_jcs_policy_hash and gpui_consumes_authoritative, authoritative_hash_wired, auth_hash_ok),
            "releaseDeltaNote": "Rust RFC 8785 JCS produces authoritative posture hashes and GPUI desktop Agent Home wires PolicyDimensions::canonical_hash and compute_posture_hash(); legacy Windows/Linux Tauri and mobile callers remain pending, and enforced promotion requires passing rust_core + macos compiled verification bound to the live source hash.",
        },
        {
            "id": "exact_effect_approval_binding_v3",
            "pillar": "Approvals & Mobile Companion",
            "platform": "macos_and_rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "handoff_v3_required_and_recoverable_awaiting_compiled_verification",
            "enforcementSite": "core/crates/cloak-core/src/agent_home.rs:Proposal::verify_approval_binding_v3",
            "sourceImplementation": "present" if approval_v3_exists else "absent",
            "callerWiring": {
                "rustCore": "wired" if approval_v3_wired else "pending",
                "macos": "wired" if approval_v3_wired else "pending",
                "windows": "pending",
                "linux": "pending",
                "ios": "pending",
                "android": "pending",
            },
            "behavioralVerification": v3_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/agent_home.rs#approval_binding_v3_enforcement_tests",
                "core/crates/cloak-core/src/approval_contract.rs#tests",
                "handoff/companion_v3_test.go",
                "reference/fixtures/jcs-policy-vectors.v1.json",
            ],
            "statusTier": status_tier(approval_v3_exists, approval_v3_wired, v3_ok),
            "releaseDeltaNote": "Explicit V3 requirement enforced in Rust + GPUI desktop preflight for cloak_pack_save_handoff (legacy pre-V3 drafts preserved for re-rehearsal; recoverable durable handoff commits via JobJournal). Non-handoff domains (Taskmarket/Arkhai/Science/Mobile dispatch) remain separate follow-ups, and enforced promotion requires compiled rust_core + macos behavioral evidence.",
        },
        {
            "id": "universal_memory_governor",
            "pillar": "Local AI & Work Serving",
            "platform": "macos_and_rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "in_process_governor_with_prover_antseed_voice_leases_wired",
            "enforcementSite": "core/crates/cloak-core/src/memory_governor.rs:MemoryGovernor",
            "sourceImplementation": "present" if gov_unified_admission else "absent",
            "callerWiring": {
                "rustCore": "wired" if gov_unified_admission else "pending",
                "macos": "wired" if gov_desktop_wired else "pending",
                "windows": "pending",
                "linux": "pending",
            },
            "behavioralVerification": gov_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/memory_governor.rs#tests",
                "core/crates/cloak-ffi/src/handles.rs#work_lease_tests",
                "desktop/crates/cloak-desktop-service/src/service.rs",
            ],
            "statusTier": status_tier(gov_unified_admission, gov_desktop_wired, gov_ok),
            "releaseDeltaNote": "MemoryGovernor retains preempted Work reservations until confirmed stop with monotonic lease tokens. GPUI desktop owns MemoryGovernor in-process across Prover, Antseed Colony (confirmed stop), and Voice auxiliary leases; Darkbloom/Malibu work leases, legacy Windows/Linux Tauri leases, and other unmanaged auxiliaries remain pending, and enforced promotion requires compiled rust_core + macos verification.",
        },
        {
            "id": "property_matched_route_failover",
            "pillar": "Private Cloud & Cloak Incognito",
            "platform": "rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "contract_implemented_pending_router_wiring",
            "enforcementSite": "core/crates/cloak-core/src/route_eligibility.rs",
            "sourceImplementation": "present" if route_elig_exists else "absent",
            "callerWiring": {"rustCore": "pending", "macos": "pending", "windows": "pending", "linux": "pending"},
            "behavioralVerification": {
                "overallStatus": "awaiting_caller_wiring",
                "requiredPlatforms": ["rust_core"],
                "trackedFiles": ["core/crates/cloak-core/src/route_eligibility.rs"],
                "liveFilesSha256": compute_files_sha256(["core/crates/cloak-core/src/route_eligibility.rs"]),
                "platforms": {},
            },
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": ["reference/provider-catalog.v1.json", "core/crates/cloak-core/src/route_eligibility.rs#tests"],
            "statusTier": "implemented" if route_elig_exists else "documented",
            "releaseDeltaNote": "Two-stage property-matched eligibility & pre/post-accept retry engine implemented in cloak-core (preventing NEAR E2EE -> Phala gateway downgrade); runtime SmartPrivateRouter/cloak-door wiring is queued.",
        },
        {
            "id": "bounded_observation_receipts_v2",
            "pillar": "Trust, Receipts & Research",
            "platform": "macos_and_rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "cross_platform_bounds_implemented",
            "enforcementSite": "core/crates/cloak-core/src/trust_bundle.rs:ObservationBoundsSummary",
            "sourceImplementation": "present" if obs_receipt_exists else "absent",
            "callerWiring": {"rustCore": "pending", "macos": "pending", "windows": "pending", "linux": "pending"},
            "behavioralVerification": {
                "overallStatus": "awaiting_caller_wiring",
                "requiredPlatforms": ["rust_core", "macos"],
                "trackedFiles": [
                    "core/crates/cloak-core/src/observation_receipt.rs",
                    "core/crates/cloak-core/src/trust_bundle.rs",
                    "desktop/crates/cloak-desktop/src/spheres/chat/receipt_evidence.rs",
                ],
                "liveFilesSha256": compute_files_sha256([
                    "core/crates/cloak-core/src/observation_receipt.rs",
                    "core/crates/cloak-core/src/trust_bundle.rs",
                    "desktop/crates/cloak-desktop/src/spheres/chat/receipt_evidence.rs",
                ]),
                "platforms": {},
            },
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/trust_bundle.rs",
                "core/crates/cloak-core/src/observation_receipt.rs",
                "desktop/crates/cloak-desktop/src/spheres/chat/receipt_evidence.rs",
            ],
            "statusTier": "implemented" if obs_receipt_exists else "documented",
            "releaseDeltaNote": "Added bounded ObservationBoundsSummary in Rust trust_bundle.rs plus standalone ObservationReceiptV2 / hardware-probe / sanitized-media schemas and GPUI receipt evidence views; awaiting full caller wiring and compiled verification.",
        },
        {
            "id": "tuf_signed_attestation_pin_updates",
            "pillar": "Trust & Verification",
            "platform": "rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "metadata_validator_implemented_pending_crypto_root_wiring",
            "enforcementSite": "core/crates/cloak-core/src/pin_updates.rs",
            "sourceImplementation": "present" if pin_updates_exists else "absent",
            "callerWiring": {"rustCore": "pending", "macos": "pending", "windows": "pending", "linux": "pending"},
            "behavioralVerification": {
                "overallStatus": "awaiting_caller_wiring",
                "requiredPlatforms": ["rust_core"],
                "trackedFiles": ["core/crates/cloak-core/src/pin_updates.rs"],
                "liveFilesSha256": compute_files_sha256(["core/crates/cloak-core/src/pin_updates.rs"]),
                "platforms": {},
            },
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": ["core/crates/cloak-core/src/pin_updates.rs#tests"],
            "statusTier": "implemented" if pin_updates_exists else "documented",
            "releaseDeltaNote": "Metadata rollback, expiry/freshness, root-epoch rotation, min verifier version, and append-only measurement log validator implemented; cryptographic threshold signature verification awaits TUF root key provisioning.",
        },
        {
            "id": "local_server_discovery_read_only",
            "pillar": "Local AI",
            "platform": "macos",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "read_only_discovery",
            "enforcementSite": "desktop/crates/cloak-desktop-service/src/domains/local_runtime/engines.rs:discover_local_servers_blocking",
            "sourceImplementation": "present" if local_discovery_present else "absent",
            "callerWiring": {"macos": "wired" if local_discovery_wired else "absent"},
            "behavioralVerification": {
                "overallStatus": "awaiting_behavioral_verification",
                "requiredPlatforms": ["macos"],
                "trackedFiles": [
                    "core/crates/cloak-door/src/local_server.rs",
                    "desktop/crates/cloak-desktop-service/src/domains/local_runtime/engines.rs",
                    "desktop/crates/cloak-desktop/src/spheres/local/engines.rs",
                ],
                "liveFilesSha256": compute_files_sha256([
                    "core/crates/cloak-door/src/local_server.rs",
                    "desktop/crates/cloak-desktop-service/src/domains/local_runtime/engines.rs",
                    "desktop/crates/cloak-desktop/src/spheres/local/engines.rs",
                ]),
                "platforms": {},
            },
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-door/src/local_server.rs",
                "desktop/crates/cloak-desktop-service/src/domains/local_runtime/engines.rs",
            ],
            "statusTier": "implemented" if local_discovery_present else "documented",
            "releaseDeltaNote": "Probes 127.0.0.1 read-only by default; loopback binding does not prove an external local server keeps traffic on-device.",
        },
        {
            "id": "model_artifact_clone_reuse",
            "pillar": "Local AI & Work Serving",
            "platform": "rust_core",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "apfs_clone_or_reflink_with_copy_fallback",
            "enforcementSite": "core/crates/cloak-core/src/models.rs",
            "sourceImplementation": "present",
            "callerWiring": {"rustCore": "wired"},
            "behavioralVerification": {
                "overallStatus": "awaiting_behavioral_verification",
                "requiredPlatforms": ["rust_core"],
                "trackedFiles": ["core/crates/cloak-core/src/models.rs"],
                "liveFilesSha256": compute_files_sha256(["core/crates/cloak-core/src/models.rs"]),
                "platforms": {},
            },
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": ["core/crates/cloak-core/src/models.rs#tests"],
            "statusTier": "implemented",
            "releaseDeltaNote": "APFS clones / Linux reflinks share unmodified blocks on the same volume with SHA-256 verification; additional storage allocates on divergence and resident/GPU memory is not shared.",
        },
        {
            "id": "paranoid_local_first_consultation",
            "pillar": "Local AI & Private Cloud",
            "platform": "cross_platform_desktop",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "local_first_single_abstract_question_with_review",
            "enforcementSite": "core/crates/cloak-core/src/paranoid.rs:evaluate_paranoid_status",
            "sourceImplementation": "present" if paranoid_impl else "absent",
            "callerWiring": {
                "rustCore": "wired" if paranoid_impl else "absent",
                "macos": "wired" if paranoid_gpui_wired else "pending",
                "windows": "wired" if "paranoidAction" in paranoid_win_tsx else "pending",
                "linux": "wired" if "paranoidAction" in paranoid_win_tsx else "pending",
                "ios": "pending",
                "android": "pending",
            },
            "behavioralVerification": paranoid_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/paranoid.rs#tests",
                "core/crates/cloak-door/tests/paranoid_mode_e2e.rs",
                "scripts/bench_paranoid_comparison.py",
            ],
            "statusTier": status_tier(paranoid_impl, paranoid_wired, paranoid_ok),
            "releaseDeltaNote": "Shared local-first Paranoid Mode status, single abstract question consultation, quasi-identifier disclosure review with interactive fact removal, single-worker bounded cover traffic, ApprovalBindingV3 spend lifecycle, and ObservationReceiptV2 local receipts wired across Rust, macOS, Windows 11, and Linux. Anonymous zkAPI payments remain macOS-only with no weaker substitute on Windows or Linux.",
        },
        {
            "id": "tacit_pay_review",
            "pillar": "Private Funds",
            "platform": "cross_platform_desktop",
            "release": "source",
            "featureGate": "pack-private-crypto (desktop panel)",
            "runtimePackDependency": None,
            "defaultState": "offline_review_only",
            "enforcementSite": pay_tools,
            "sourceImplementation": "present" if pay_impl else "absent",
            "callerWiring": {
                "rustCore": "wired" if pay_impl and pay_local else "pending",
                **{os: "wired" if pay_wired else "pending" for os in ("macos", "windows", "linux")},
            },
            "behavioralVerification": pay_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": pay_tests,
            "statusTier": status_tier(pay_impl, pay_wired, pay_ok),
            "releaseDeltaNote": "Offline ETH draft comparison only. Separate local check and inbox grants confer no wallet access.",
        },
        {
            "id": "visa_local_workspace",
            "pillar": "Local Work & Agent Approvals",
            "platform": "cross_platform_desktop",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": None,
            "defaultState": "local_drafting_and_v3_zero_fee_approval_wired",
            "enforcementSite": "core/crates/cloak-core/src/visa/tasks.rs:revalidate_free_submission_v3",
            "sourceImplementation": "present" if visa_impl else "absent",
            "callerWiring": {
                "rustCore": "wired" if visa_impl else "absent",
                "macos": "wired" if visa_gpui_wired else "pending",
                "windows": "wired" if visa_win_wired else "pending",
                "linux": "wired" if visa_win_wired else "pending",
                "ios": "pending",
                "android": "pending",
            },
            "behavioralVerification": visa_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [
                "core/crates/cloak-core/src/visa/mod.rs#tests",
                "core/crates/cloak-core/src/visa/mcp.rs#tests",
                "windows/src-tauri/src/visa.rs#tests",
                "windows/tests/visa.test.ts",
            ],
            "statusTier": status_tier(visa_impl, visa_wired, visa_ok),
            "releaseDeltaNote": "Work supports Visa drafts and review on Mac, Windows and Linux. Live Visa CLI connection, screened task search and owner-reviewed free submissions require an Apple silicon Mac with a verified installation. Purchases are off.",
        },
        {
            "id": "quick_bar_dictation",
            "pillar": "Local Voice",
            "platform": "macos",
            "release": "source",
            "featureGate": "none",
            "runtimePackDependency": "macos_on_device_speech",
            "defaultState": "user_initiated",
            "enforcementSite": voice_service + ":voice_dictate_in",
            "sourceImplementation": "present" if quick_impl else "absent",
            "callerWiring": {
                "macos": "wired" if quick_mac else "absent",
                "windows": "pending",
                "linux": "pending",
            },
            "behavioralVerification": quick_behav,
            "releasedArtifactAvailability": _unreleased_artifact_note(),
            "verificationEvidence": [quick_bar, quick_panel, voice_call, voice_service, dictate_helper],
            "statusTier": status_tier(quick_impl, quick_mac, quick_ok),
            "releaseDeltaNote": (
                "Mac dictation needs an installed speech language and microphone access. "
                "Live conversation needs the Mac beta 4 build 2682 speech helper and macOS 26 or later. "
                "Hold Control-Shift-Space to dictate for review. Cloud requires Send. "
                "The Windows and Linux builds do not bundle a live microphone helper."
            ),
        },
    ]

    source_targets: dict[str, str] = {"macos": mac_ver, "windows": tauri_ver, "linux": tauri_ver}
    if desktop_gpui_ver:
        source_targets["desktopGpui"] = desktop_gpui_ver

    return {
        "schemaVersion": 2,
        "generatedBy": "scripts/generate_capability_manifest.py",
        "evidenceSource": "reference/verification-evidence.v1.json",
        "sourceTargets": source_targets,
        # Update each entry only after verifying its published tag and downloads.
        "releases": {
            "macos": {
                "version": "0.11.12",
                "tag": "0.11.12-1772",
                "channel": "stable",
                "betaUpdateFeed": mac_release.get("beta_update_feed"),
                "stableUpdateFeed": mac_release.get("update_feed"),
            },
            "macosBeta": {"version": "0.12.0-beta.4", "channel": "beta", "tag": "0.12.0-beta.4-2682"},
            "windows": {"version": "0.11.5", "channel": "beta", "tag": "windows-0.11.5"},
            "linux": {"version": "0.11.5", "channel": "beta", "tag": "linux-0.11.5"},
        },
        "providerSummary": {
            "catalogSchemaVersion": catalog.get("schemaVersion"),
            "catalogRevision": catalog.get("catalogRevision"),
            "totalRouteDefinitions": len(providers),
            "localRouteCount": len(local_routes),
            "cloudRouteCount": len(cloud_routes),
            "cloudProviderGroupCount": len(cloud_groups),
            "cloudProviderGroups": cloud_groups,
        },
        "formalSummary": {
            "tlaModels": tla_models,
            "tlaConfigs": tla_cfgs,
            "statusDoc": "formal/STATUS.md",
            "honestyScope": "Bounded TLA+ models, partial trace conformance, and scoped Lean 4 abstract theorems; no full-implementation or shipped-binary proof.",
        },
        "capabilities": capabilities,
        "routes": notable_routes,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Generate or verify Cloak's provenance-backed Capability Manifest")
    ap.add_argument("--check", action="store_true", help="Fail if reference/capability-manifest.v1.json is stale")
    ap.add_argument("--output", default=str(OUTPUT_PATH), help="Output JSON path")
    args = ap.parse_args()

    manifest = build_manifest()
    rendered = json.dumps(manifest, indent=2) + "\n"
    out_path = Path(args.output)

    if args.check:
        if not out_path.is_file():
            print(f"CAPABILITY_MANIFEST_MISSING: {out_path}", file=sys.stderr)
            return 1
        existing = out_path.read_text(encoding="utf-8")
        if existing != rendered:
            print(
                f"CAPABILITY_MANIFEST_DRIFT: {out_path} is out of date. Run: python3 scripts/generate_capability_manifest.py",
                file=sys.stderr,
            )
            return 1
        print(f"CAPABILITY_MANIFEST_OK: {out_path.relative_to(ROOT)} matches source revision and verification evidence.")
        return 0

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(rendered, encoding="utf-8")
    print(f"CAPABILITY_MANIFEST_WRITTEN: {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
