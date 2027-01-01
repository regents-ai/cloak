//! Generic cross-sphere app platform primitives shared across Cloud, Private, Work, Regents, and Connected Apps.
//!
//! Centralizes six invariants so adding new apps stays O(1) without duplicating security, storage,
//! egress, disclosure, MCP routing, or approval-queue plumbing:
//! 1. [`OwnerOnlyJournal`] — symlink-safe, size-bounded, `0600` atomic JSON journal (zero writes on clean read).
//! 2. [`evaluate_egress_policy`] — single fail-closed posture × transport evaluator.
//! 3. [`guard_untrusted_text`] — unified byte-cap, prompt-injection, disclosure, and secret-scrub gate.
//! 4. [`mint_two_step_jcs_digests`] — RFC 8785 JCS Step A (plan) + Step B (funding) approval binding.
//! 5. [`domain_mcp_registry`] & [`dispatch_domain_mcp_tool_sync`] — descriptor-driven MCP catalog & dispatcher.
//! 6. [`collect_pending_proposals`] — read-only cross-sphere approval queue aligned with Personal Agent Home.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::arkhai::{
    ArkhaiMcpContext, arkhai_mcp_tool_definitions, dispatch_arkhai_mcp_tool_with_tor,
};
use crate::imd::{
    REMOTE_MCP_IMD_PROPOSE_TOOLS, REMOTE_MCP_IMD_READ_TOOLS, imd_mcp_tool_definitions,
};
use crate::jcs::{JcsError, sha256_prefixed_jcs};
use crate::local_ai_wave2::{
    LoraTrainingJob, dispatch_local_ai_mcp_tool, local_ai_mcp_tool_definitions,
};
use crate::notebooks::{
    NotebookDocument, NotebookMcpContext, NotebookPublishStatus,
    dispatch_notebook_mcp_tool_with_context, notebook_mcp_tool_definitions,
};
use crate::pearl::{PEARL_MCP_READ_TOOLS, pearl_mcp_tool_definitions};
use crate::poidh::{REMOTE_MCP_POIDH_READ_TOOLS, poidh_mcp_tool_definitions};
use crate::regents_work::validate_tor_socks_proxy;
use crate::remote_mcp::{
    REMOTE_MCP_ARKHAI_PROPOSE_TOOLS, REMOTE_MCP_ARKHAI_READ_TOOLS, REMOTE_MCP_CONTEXT_TOOLS,
    REMOTE_MCP_NOTEBOOK_PROPOSE_TOOLS, REMOTE_MCP_NOTEBOOK_READ_TOOLS,
    REMOTE_MCP_SCIENCE_PROPOSE_TOOLS, REMOTE_MCP_SCIENCE_READ_TOOLS,
    REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS, REMOTE_MCP_TASKMARKET_READ_TOOLS,
};
use crate::science::{
    ScienceMcpContext, ScienceOpKind, ScienceOpPhase, ScienceOperation,
    dispatch_science_mcp_tool_with_context, science_mcp_tool_definitions,
};
use crate::scrub_engine::ScrubEngine;
use crate::security_profile::SecurityProfile;
use crate::taskmarket::{
    ArtifactLeakScan, BriefSafetyReport, OpPhase, TaskmarketOperation,
    scan_brief_for_prompt_injection, scan_for_disclosure, taskmarket_mcp_tool_definitions,
};

pub const DEFAULT_JOURNAL_MAX_BYTES: u64 = 4 * 1024 * 1024;
pub const DEFAULT_GUARD_MAX_BYTES: usize = 256 * 1024;
pub const MAX_GUARD_FINDINGS: usize = 128;

// ---------------------------------------------------------------------------
// 1. OwnerOnlyJournal<T> — symlink-safe, size-bounded, 0600 atomic JSON store
// ---------------------------------------------------------------------------

pub use crate::storage::reject_symlink_path;

/// Reads and parses a bounded, non-symlink JSON file without ever mutating disk.
/// Uses `O_NOFOLLOW` on Unix and validates open-fd metadata to prevent symlink-swap TOCTOU.
pub fn read_bounded_json<T: DeserializeOwned>(path: &Path, max_bytes: u64) -> io::Result<Option<T>> {
    crate::integration_kit::TypedStore::<T>::with_options(path, max_bytes, "journal")
        .load_opt_read_only()
}

/// Reusable owner-only (`0600`) atomic JSON journal with symlink rejection and bounded reads.
#[derive(Debug, Clone)]
pub struct OwnerOnlyJournal<T>(crate::integration_kit::TypedStore<T>);

impl<T: Serialize + DeserializeOwned + Default> OwnerOnlyJournal<T> {
    pub fn new(path: PathBuf) -> Self { Self::with_max_bytes(path, DEFAULT_JOURNAL_MAX_BYTES) }
    pub fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self(crate::integration_kit::TypedStore::with_options(path, max_bytes, "journal"))
    }
    pub fn path(&self) -> &Path { self.0.path() }
    /// Pure read-only load: never creates directories or writes disk.
    pub fn load_read_only(&self) -> io::Result<T> { self.0.load_read_only() }
    /// Reads without creating directories or lock files when clean; acquires lock and persists
    /// atomically (`0600`) ONLY when `reconcile` reports `dirty == true`.
    pub fn read_or_reconcile(&self, reconcile: impl FnMut(&mut T) -> bool) -> io::Result<(T, bool)> {
        self.0.read_or_reconcile(reconcile)
    }
    /// Atomically mutates and persists the journal under file lock with `0600` permissions.
    pub fn mutate<R>(&self, f: impl FnOnce(&mut T) -> io::Result<R>) -> io::Result<R> { self.0.mutate(f) }
    /// Atomically mutates the journal with a custom error type `E`, persisting only when
    /// `dirty == true`, and returns `(updated_state, output)`.
    pub fn mutate_typed<R, E>(
        &self, f: impl FnOnce(&mut T) -> Result<(bool, R), E>,
        map_symlink: impl Fn(io::Error) -> E, map_io: impl Fn(io::Error) -> E,
    ) -> Result<(T, R), E> {
        self.0.mutate_typed(f, map_symlink, map_io)
    }
}

/// Version-safe saved-record reconciliation (e.g. Yukon #26 saved receipts, Taskmarket/Arkhai records).
/// Prevents silent overwrites when an upstream row mutates after the owner pinned/saved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedRecordDrift { Unchanged, MutatedUpstream, RemovedUpstream }

pub fn reconcile_saved_record_digest(saved_digest: &str, live_digest: Option<&str>) -> SavedRecordDrift {
    let saved = saved_digest.trim();
    match live_digest.map(str::trim) {
        Some(live) if !saved.is_empty() && live == saved => SavedRecordDrift::Unchanged,
        Some(_) => SavedRecordDrift::MutatedUpstream,
        None => SavedRecordDrift::RemovedUpstream,
    }
}

/// Strips CR/LF, control characters, and Unicode bidi overrides from copy-only guarded shell comments.
pub fn sanitize_shell_comment(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
        })
        .take(max_chars).collect::<String>().trim().to_string()
}

// ---------------------------------------------------------------------------
// 2. EgressPolicy — single fail-closed SecurityProfile × Transport evaluator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EgressTransport {
    LocalOnly,
    HttpsTorCapable,
    TorOnionRequired,
    P2pClearnetUdp,
    DirectPrivateCloudOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressDecision {
    pub allowed: bool,
    pub use_tor: bool,
    pub code: String,
    pub reason: Option<String>,
}

/// Evaluates whether an app integration may make network egress under live Cloak posture.
pub fn evaluate_egress_policy(
    profile: SecurityProfile, offline_enforced: bool, prefer_tor: bool, has_tor_socket: bool, transport: EgressTransport,
) -> EgressDecision {
    let allow = |use_tor: bool| EgressDecision {
        allowed: true, use_tor, code: if use_tor { "allowed_tor" } else { "allowed_direct" }.into(), reason: None,
    };
    let deny = |code: &str, msg: &str| EgressDecision {
        allowed: false, use_tor: false, code: code.into(), reason: Some(msg.into()),
    };
    if transport == EgressTransport::LocalOnly {
        return EgressDecision { allowed: true, use_tor: false, code: "allowed_local".into(), reason: None };
    }
    if offline_enforced {
        return deny("offline_session_active", "Strict Offline Session is active — all external network egress is blocked.");
    }
    match profile {
        SecurityProfile::LocalOnly => {
            deny("local_only_profile", "Local only Security Profile blocks external network connections.")
        }
        SecurityProfile::AnonCloud => match transport {
            EgressTransport::P2pClearnetUdp => {
                deny("tor_required", "Clearnet P2P/UDP transports are blocked under Anon only (Tor-only posture).")
            }
            EgressTransport::DirectPrivateCloudOnly => {
                deny("profile_blocked", "This integration requires All modes (Private Cloud) and is disabled under Anon only.")
            }
            EgressTransport::HttpsTorCapable | EgressTransport::TorOnionRequired if has_tor_socket => allow(true),
            EgressTransport::HttpsTorCapable | EgressTransport::TorOnionRequired => {
                deny("tor_not_running", "Start Tor before connecting under Anon only.")
            }
            EgressTransport::LocalOnly => allow(false),
        },
        SecurityProfile::PrivateCloud => match transport {
            EgressTransport::TorOnionRequired if has_tor_socket => allow(true),
            EgressTransport::TorOnionRequired => deny("tor_not_running", "This service requires an active Tor circuit."),
            EgressTransport::HttpsTorCapable if prefer_tor && has_tor_socket => allow(true),
            EgressTransport::HttpsTorCapable if prefer_tor => deny("tor_not_running", "Tor routing is enabled, but Tor is not running."),
            EgressTransport::HttpsTorCapable | EgressTransport::P2pClearnetUdp
            | EgressTransport::DirectPrivateCloudOnly | EgressTransport::LocalOnly => allow(false),
        },
    }
}

/// Evaluates egress policy and validates any Tor SOCKS proxy string when Tor routing is required.
pub fn evaluate_egress_policy_with_proxy(
    profile: SecurityProfile, offline_enforced: bool, prefer_tor: bool,
    tor_socks_proxy: Option<&str>, transport: EgressTransport,
) -> EgressDecision {
    let valid_proxy = tor_socks_proxy
        .is_some_and(|raw| validate_tor_socks_proxy(true, Some(raw), "invalid_tor_proxy").is_ok());
    let decision = evaluate_egress_policy(profile, offline_enforced, prefer_tor, valid_proxy, transport);
    if !decision.allowed && decision.code == "tor_not_running" && tor_socks_proxy.is_some_and(|s| !s.trim().is_empty()) {
        return EgressDecision {
            allowed: false, use_tor: false, code: "invalid_tor_proxy".into(),
            reason: Some("Tor SOCKS proxy must be a loopback socks5/socks5h URL or safe unix socket path.".into()),
        };
    }
    decision
}

pub fn evaluate_egress_policy_with_tor_proxy(
    profile: SecurityProfile, offline: bool, prefer_tor: bool, proxy: Option<&str>, transport: EgressTransport,
) -> EgressDecision {
    evaluate_egress_policy_with_proxy(profile, offline, prefer_tor, proxy, transport)
}

// ---------------------------------------------------------------------------
// 3. DisclosureAndInjectionGuard — unified untrusted-text & secret gate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisclosureGuardVerdict {
    pub allowed: bool,
    pub disclosure_blocked: bool,
    pub byte_len: usize,
    pub max_bytes: usize,
    pub scrubbed_secret_count: usize,
    pub scrubbed_entity_count: usize,
    pub scrubbed_text: String,
    pub prompt_injection: BriefSafetyReport,
    pub leak_scan: ArtifactLeakScan,
    pub findings: Vec<String>,
}

/// Runs byte-cap, prompt-injection scan, private-corpus disclosure scan, and PrivacyShield + ScrubEngine scrubbing.
/// Fails closed whenever any secret is detected or scrubbed (`scrubbed_secret_count > 0`), retains zero raw secrets,
/// and caps findings at [`MAX_GUARD_FINDINGS`].
pub fn guard_untrusted_text(
    text: &str, max_bytes: usize, private_terms: &[String], private_corpus: &[(String, String)],
) -> DisclosureGuardVerdict {
    let byte_len = text.len();
    let mut findings = Vec::new();
    if byte_len > max_bytes {
        findings.push(format!("Input exceeds {max_bytes}-byte limit ({byte_len} bytes)."));
        return DisclosureGuardVerdict {
            allowed: false, disclosure_blocked: true, byte_len, max_bytes,
            scrubbed_secret_count: 0, scrubbed_entity_count: 0, scrubbed_text: String::new(),
            prompt_injection: BriefSafetyReport::default(),
            leak_scan: ArtifactLeakScan { passed: false, findings: findings.clone(), ..Default::default() },
            findings,
        };
    }
    let prompt_injection = scan_brief_for_prompt_injection(text);
    let mut leak_scan = scan_for_disclosure(text.as_bytes(), private_terms, private_corpus);
    let scrub_res = ScrubEngine::scrub_text(text, true, private_terms);
    let scrubbed_secret_count = scrub_res.secret_count;
    if scrubbed_secret_count > 0 {
        leak_scan.passed = false;
        leak_scan.secret_count = leak_scan.secret_count.max(scrubbed_secret_count);
        let msg = format!("Privacy Shield detected {scrubbed_secret_count} credential/secret pattern(s) — blocked automatically.");
        if !leak_scan.findings.iter().any(|f| f == &msg) { leak_scan.findings.push(msg); }
    }
    leak_scan.findings.truncate(MAX_GUARD_FINDINGS);
    findings.extend(leak_scan.findings.iter().cloned());
    if prompt_injection.flagged { findings.extend(prompt_injection.reasons.iter().cloned()); }
    findings.truncate(MAX_GUARD_FINDINGS);
    let disclosure_blocked = !leak_scan.passed || scrubbed_secret_count > 0;
    DisclosureGuardVerdict {
        allowed: !disclosure_blocked && !prompt_injection.flagged, disclosure_blocked, byte_len, max_bytes,
        scrubbed_secret_count, scrubbed_entity_count: scrub_res.entity_count, scrubbed_text: scrub_res.scrubbed,
        prompt_injection, leak_scan, findings,
    }
}

// ---------------------------------------------------------------------------
// 4. TwoStepApprovalDigests — RFC 8785 JCS Step A (plan) + Step B (funding)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoStepApprovalDigests {
    pub step_a_digest: String,
    pub step_b_digest: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
}

/// Deterministic RFC 8785 JCS posture fingerprint for `Proposal` stale-plan detection.
pub fn compute_posture_hash(profile: SecurityProfile, offline_enforced: bool, policy_epoch: u64) -> String {
    sha256_prefixed_jcs(&json!({
        "offlineSessionEnforced": offline_enforced, "policyEpoch": policy_epoch, "securityProfile": profile,
    }))
    .unwrap_or_else(|_| format!("sha256:fallback-{policy_epoch}"))
}

/// Mints cryptographically chained Step A (`authorizesFunds: false`) and Step B (`authorizesFunds: true`) JCS digests.
pub fn mint_two_step_jcs_digests(
    domain: &str, action: &str, policy_epoch: u64, posture_hash: &str, plan_payload: &Value, funding_envelope: &Value,
) -> Result<TwoStepApprovalDigests, JcsError> {
    let step_a_digest = sha256_prefixed_jcs(&json!({
        "action": action, "authorizesFunds": false, "domain": domain, "plan": plan_payload,
        "policyEpoch": policy_epoch, "postureHash": posture_hash, "schema": "cloak.approval.step-a.v1",
    }))?;
    let step_b_digest = sha256_prefixed_jcs(&json!({
        "action": action, "authorizesFunds": true, "domain": domain, "funding": funding_envelope,
        "policyEpoch": policy_epoch, "postureHash": posture_hash, "schema": "cloak.approval.step-b.v1",
        "stepADigest": step_a_digest,
    }))?;
    Ok(TwoStepApprovalDigests { step_a_digest, step_b_digest, policy_epoch, posture_hash: posture_hash.to_string() })
}

// ---------------------------------------------------------------------------
// 5. DomainMcpRegistry — single source of truth for MCP tools & remote grants
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainGrant {
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub propose: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainMcpDescriptor {
    pub domain_id: &'static str,
    pub display_name: &'static str,
    pub sphere: &'static str,
    pub tab_id: &'static str,
    pub posture_support: &'static str,
    pub prefixes: &'static [&'static str],
    pub read_tools: &'static [&'static str],
    pub propose_tools: &'static [&'static str],
    pub corpus_tools: &'static [&'static str],
    pub remote_safe: bool,
    pub remote_propose_safe: bool,
    pub remote_private_cloud_only: bool,
}

const LOCAL_AI_READ_TOOLS: &[&str] = &[
    "cloak_models_matrix", "cloak_sessions_import_scrub", "cloak_kv_cache_inspect", "cloak_speculative_check",
];
const LOCAL_AI_PROPOSE_TOOLS: &[&str] = &["cloak_models_adopt_scan", "cloak_lora_plan_or_propose", "cloak_routines_manage"];
const MALIBU_READ_TOOLS: &[&str] = &[
    "cloak_malibu_describe", "cloak_malibu_host_status", "cloak_malibu_pool_status", "cloak_malibu_agent_route_plan",
];
const GRAY_READ_TOOLS: &[&str] = &[
    "cloak_gray_describe", "cloak_gray_catalog_status",
    "cloak_gray_validate_provider_endpoint", "cloak_gray_agent_route_plan",
];

const fn dom(
    meta: (&'static str, &'static str, &'static str, &'static str, &'static str),
    tools: (&'static [&'static str], &'static [&'static str], &'static [&'static str], &'static [&'static str]),
    remote: (bool, bool, bool),
) -> DomainMcpDescriptor {
    DomainMcpDescriptor {
        domain_id: meta.0, display_name: meta.1, sphere: meta.2, tab_id: meta.3, posture_support: meta.4,
        prefixes: tools.0, read_tools: tools.1, propose_tools: tools.2, corpus_tools: tools.3,
        remote_safe: remote.0, remote_propose_safe: remote.1, remote_private_cloud_only: remote.2,
    }
}

const DOMAIN_REGISTRY: &[DomainMcpDescriptor] = &[
    dom(("taskmarket", "Taskmarket", "localWork", "taskmarket", "privateCloudOnly"),
        (&["cloak_tm_"], REMOTE_MCP_TASKMARKET_READ_TOOLS, REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS,
         &["cloak_tm_abstract_task", "cloak_tm_draft_task_request", "cloak_tm_stage_and_check"]), (true, true, true)),
    dom(("science", "Bio & Molecule", "localWork", "bio", "localFirst"),
        (&["cloak_bio_", "cloak_mol_", "cloak_science_"], REMOTE_MCP_SCIENCE_READ_TOOLS, REMOTE_MCP_SCIENCE_PROPOSE_TOOLS,
         &["cloak_bio_research", "cloak_mol_stage_upload", "cloak_bio_stage_openlabs_post"]), (true, true, true)),
    dom(("notebooks", "Notebooks", "local", "notebooks", "localFirst"),
        (&["cloak_notebook_"], REMOTE_MCP_NOTEBOOK_READ_TOOLS, REMOTE_MCP_NOTEBOOK_PROPOSE_TOOLS,
         &["cloak_notebook_publish_proposal"]), (true, true, true)),
    dom(("local_ai", "Local AI", "local", "models", "localFirst"),
        (&["cloak_models_", "cloak_sessions_", "cloak_kv_cache_", "cloak_lora_", "cloak_speculative_", "cloak_routines_"],
         LOCAL_AI_READ_TOOLS, LOCAL_AI_PROPOSE_TOOLS, &[]), (false, false, false)),
    dom(("imd", "IMD Swarm", "localWork", "imd", "torSupported"),
        (&["cloak_imd_"], REMOTE_MCP_IMD_READ_TOOLS, REMOTE_MCP_IMD_PROPOSE_TOOLS,
         &["cloak_imd_draft_request", "cloak_imd_propose_request"]), (true, true, true)),
    dom(("arkhai", "Arkhai SCM", "localWork", "arkhai", "torSupported"),
        (&["cloak_arkhai_"], REMOTE_MCP_ARKHAI_READ_TOOLS, REMOTE_MCP_ARKHAI_PROPOSE_TOOLS,
         &["cloak_arkhai_compare_quotes", "cloak_arkhai_propose_deal"]), (true, true, true)),
    dom(("pearl", "Pearl Inference", "cloud", "pearl", "privateCloudOnly"),
        (&["cloak_pearl_"], PEARL_MCP_READ_TOOLS, &["cloak_pearl_propose_run"], &[]), (true, false, true)),
    dom(("regents", "Regents", "regents", "gallery", "privateCloudOnly"),
        (&["cloak_regents_"], crate::regents_mcp::REGENTS_MCP_READ_TOOLS,
         crate::regents_mcp::REGENTS_MCP_PROPOSE_TOOLS, &["cloak_regents_propose_action"]),
        (false, false, true)),
    dom(("malibu", "Malibu", "localWork", "malibu", "privateCloudOnly"),
        (&["cloak_malibu_"], MALIBU_READ_TOOLS, &[], &[]), (false, false, true)),
    dom(("gray", "MegaETH Gray.ai", "localWork", "gray", "privateCloudOnly"),
        (&["cloak_gray_"], GRAY_READ_TOOLS, &[], &[]), (false, false, true)),
    dom(("yukon", "Yukon", "localWork", "yukon", "privateCloudOnly"),
        (&["cloak_yukon_"], crate::yukon::YUKON_MCP_READ_TOOLS, crate::yukon::YUKON_MCP_PROPOSE_TOOLS,
         &["cloak_yukon_propose_submission", "cloak_yukon_ledger"]), (false, false, true)),
    dom(("agent_home", "Agent Home", "connectedApps", "agentHome", "localFirst"),
        (&["cloak_pack_"], &["cloak_pack_get", "cloak_pack_list_handoffs"],
         &["cloak_pack_rehearse_handoff"], &[]), (true, false, true)),
    dom(("poidh", "POIDH", "localWork", "poidh", "torSupported"),
        (&["cloak_poidh_"], REMOTE_MCP_POIDH_READ_TOOLS, crate::poidh::REMOTE_MCP_POIDH_PROPOSE_TOOLS,
         &["cloak_poidh_preflight_proof", "cloak_poidh_propose_tx"]), (true, false, true)),
    #[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
    dom(("aztec_zkmoney", "Aztec Private & zk.money", "privateFunds", "aztec", "torSupported"),
        (&["cloak_aztec_"], crate::aztec::AZTEC_MCP_READ_TOOLS, crate::aztec::AZTEC_MCP_PROPOSE_TOOLS, &[]),
        (false, false, false)),
    dom(("zama", "Zama Confidential Tokens", "privateFunds", "zama", "privateCloudOnly"),
        (&[], crate::zama::ZAMA_MCP_READ_TOOLS, crate::zama::ZAMA_MCP_PROPOSE_TOOLS,
         &["cloak_zama_propose_payment"]), (false, false, true)),
    dom(("monerium", "Monerium EURe / SEPA", "privateFunds", "monerium", "privateCloudOnly"),
        (&["cloak_monerium_"], crate::monerium::MONERIUM_MCP_READ_TOOLS, crate::monerium::MONERIUM_MCP_PROPOSE_TOOLS,
         &["cloak_monerium_draft_sepa_order"]), (false, false, true)),
    dom(("gnosis_vpn", "Gnosis VPN (HOPR Mixnet)", "privateFunds", "gnosisVpn", "privateCloudOnly"),
        (&["cloak_gnosis_vpn_"], crate::gnosis_vpn::GNOSIS_VPN_MCP_READ_TOOLS,
         crate::gnosis_vpn::GNOSIS_VPN_MCP_PROPOSE_TOOLS, &["cloak_gnosis_vpn_propose_switch"]),
        (false, false, true)),
    dom(("coinbase", "Coinbase CLI", "privateFunds", "coinbase", "privateCloudOnly"),
        (&["cloak_coinbase_"], crate::coinbase_cli::COINBASE_MCP_READ_TOOLS,
         crate::coinbase_cli::COINBASE_MCP_PROPOSE_TOOLS, &["cloak_coinbase_propose_action"]),
        (false, false, true)),
    dom(("darkbloom", "Darkbloom", "localWork", "darkbloom", "privateCloudOnly"),
        (&["cloak_darkbloom_"], crate::darkbloom_mcp::DARKBLOOM_MCP_READ_TOOLS,
         crate::darkbloom_mcp::DARKBLOOM_MCP_PROPOSE_TOOLS, &[]), (false, false, true)),
    dom(("model_swarm", "OpenFace Swarm", "local", "swarm", "localFirst"),
        (&["cloak_swarm_"],
         &["cloak_swarm_search", "cloak_swarm_status", "cloak_swarm_inspect_sha256", "cloak_swarm_dedupe_scan"],
         &["cloak_swarm_propose_download", "cloak_swarm_export_hf_cache"], &[]), (false, false, false)),
    dom(("antseed", "Antseed", "localWork", "antseed", "privateCloudOnly"),
        (&["cloak_antseed_"], crate::antseed_mcp::ANTSEED_MCP_READ_TOOLS,
         crate::antseed_mcp::ANTSEED_MCP_PROPOSE_TOOLS, &[]), (false, false, true)),
    dom(("visa", "Visa", "localWork", "visa", "privateCloudOnly"),
        (&["cloak_visa_"], crate::visa::VISA_MCP_READ_TOOLS, crate::visa::VISA_MCP_PROPOSE_TOOLS,
         &["cloak_visa_draft_save", "cloak_visa_review_draft", "cloak_visa_propose_submission"]), (false, false, true)),
    dom(("siwa", "SIWA Agent Identity", "connectedApps", "agentHome", "localAndCloud"),
        (&["cloak_siwa_"], &["cloak_siwa_list_identities", "cloak_siwa_list_proposals", "cloak_siwa_audit_summary"],
         &["cloak_siwa_propose_grant"], &[]), (false, false, false)),
    dom(("blackthorn", "Arcium Blackthorn", "cloud", "blackthorn", "privateCloudOnly"),
        (&["cloak_blackthorn_"], crate::blackthorn::BLACKTHORN_MCP_READ_TOOLS, &[], &[]), (false, false, true)),
    dom(("private_funds", "Private Funds", "privateFunds", "privacyPools", "torSupported"),
        (&["cloak_wallet_"], crate::wallet_mcp::WALLET_MCP_READ_TOOLS, crate::wallet_mcp::WALLET_MCP_PROPOSE_TOOLS,
         &["cloak_wallet_propose_private_pay"]), (false, false, true)),
    dom(("peer_bridge", "Cloak Peer Bridge", "connectedApps", "agentHome", "localFirst"),
        (&["cloak_peer_"],
         &["cloak_peer_list", "cloak_peer_peek", "cloak_peer_read", "cloak_peer_usage", "cloak_peer_workers", "cloak_peer_wait"],
         &["cloak_peer_send", "cloak_peer_spawn", "cloak_peer_stop"], &[]), (false, false, false)),
];

pub fn domain_mcp_registry() -> &'static [DomainMcpDescriptor] { DOMAIN_REGISTRY }

pub fn find_domain_for_tool(name: &str) -> Option<&'static DomainMcpDescriptor> {
    DOMAIN_REGISTRY.iter().find(|d| {
        d.read_tools.contains(&name) || d.propose_tools.contains(&name) || d.prefixes.iter().any(|p| name.starts_with(p))
    })
}

pub fn is_registered_remote_safe_tool(name: &str) -> bool {
    REMOTE_MCP_CONTEXT_TOOLS.contains(&name)
        || DOMAIN_REGISTRY.iter().any(|d| {
            d.remote_safe && (d.read_tools.contains(&name) || (d.remote_propose_safe && d.propose_tools.contains(&name)))
        })
}

pub fn domain_needs_private_corpus(name: &str) -> bool {
    DOMAIN_REGISTRY.iter().any(|d| d.corpus_tools.contains(&name))
}

/// Returns every domain MCP tool definition once so `capabilities` and `tools/list` stay in 1:1 parity.
pub fn all_domain_mcp_tool_definitions() -> Vec<Value> {
    let groups: &[fn() -> Vec<Value>] = &[
        taskmarket_mcp_tool_definitions, imd_mcp_tool_definitions, local_ai_mcp_tool_definitions,
        science_mcp_tool_definitions, notebook_mcp_tool_definitions, arkhai_mcp_tool_definitions,
        pearl_mcp_tool_definitions, malibu_mcp_tool_definitions, gray_mcp_tool_definitions,
        crate::yukon::yukon_mcp_tool_definitions, poidh_mcp_tool_definitions,
        #[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
        crate::aztec::aztec_mcp_tool_definitions,
        crate::zama::zama_mcp_tool_definitions,
        crate::monerium::monerium_mcp_tool_definitions,
        crate::gnosis_vpn::gnosis_vpn_mcp_tool_definitions,
        crate::coinbase_cli::coinbase_mcp_tool_definitions,
        crate::darkbloom_mcp::darkbloom_mcp_tool_definitions,
        crate::antseed_mcp::antseed_mcp_tool_definitions, crate::visa::visa_mcp_tool_definitions,
        crate::blackthorn::blackthorn_mcp_tool_definitions, crate::agent_home::agent_home_mcp_tool_definitions,
        crate::siwa_identity::siwa_mcp_tool_definitions, crate::wallet_mcp::wallet_mcp_tool_definitions,
        crate::regents_mcp::regents_mcp_tool_definitions, swarm_mcp_tool_definitions, peer_mcp_tool_definitions,
    ];
    groups.iter().flat_map(|f| f()).collect()
}

pub fn swarm_mcp_tool_definitions() -> Vec<Value> {
    use crate::integration_kit::{McpProp as P, McpToolSpec as S, build_mcp_tools};
    const CATS: &[&str] = &["all", "chat", "coding", "vision", "audio", "embeddings", "image", "dataset"];
    const SORTS: &[&str] = &["recommended", "most_seeded", "endangered", "smallest", "newest"];
    build_mcp_tools(&[
        S::strict(
            "cloak_swarm_search",
            "Search the locally cached, Ed25519-witness-verified OpenFace model catalog using SQLite FTS5 (zero network egress).",
            &[
                P::str("query", "Search keywords (model family, org, quant, task)."),
                P::enum_str("category", CATS, None),
                P::enum_str("sortBy", SORTS, None),
                P::int_min("maxSizeBytes", 1, None),
                P::bool_plain("safeOnly"),
                P::bool_plain("officialOnly"),
                P::int_range("limit", 1, 50, None),
            ],
            &[],
        ),
        S::no_args(
            "cloak_swarm_status",
            "Read-only status of Cloak OpenFace & ModelTorrent Swarm: \
             local model installs, verified bundles, active downloads and transfers, seeding policy and sandbox posture.",
        ),
        S::strict(
            "cloak_swarm_inspect_sha256",
            "Offline reverse SHA-256 provenance lookup against the verified OpenFace catalog snapshot (zero network egress).",
            &[P::str("sha256", "64-character lowercase hex SHA-256 digest of a local weight file.")],
            &["sha256"],
        ),
        S::strict(
            "cloak_swarm_propose_download",
            "Propose a download under Local → Swarm → Agent Download Proposals for \
             a verified OpenFace model or quant (never downloads without owner approval).",
            &[
                P::str("repoId", "OpenFace repository org/name (e.g. Qwen/Qwen3-8B-GGUF)."),
                P::str("infohashV2", "Optional 64-hex BEP-52 infohash_v2 pin."),
                P::str_array(
                    "includePatterns",
                    Some("Optional selective quant patterns (e.g. [\"*Q4_K_M*.gguf\"])."),
                ),
                P::str("rationale", "Short reason shown in Agent Download Proposals."),
            ],
            &["repoId"],
        ),
        S::strict(
            "cloak_swarm_export_hf_cache",
            "Export an already-committed, SHA-256-verified Cloak Swarm bundle \
             into the standard Hugging Face Hub cache using Copy-on-Write clones.",
            &[
                P::str("installId", "Committed installId from cloak_swarm_status."),
                P::bool_plain("preserveExistingRef"),
            ],
            &["installId"],
        ),
        S::strict(
            "cloak_swarm_dedupe_scan",
            "Dry-run scan of opt-in local AI model caches (Hugging Face, Ollama, LM Studio, \
             llama.cpp, ComfyUI) to report byte-identical duplicate weights and reclaimable GB (never mutates files).",
            &[P::str_array("dirs", Some("Optional directory overrides; omits to scan standard AI cache roots."))],
            &[],
        ),
    ])
}

pub fn peer_mcp_tool_definitions() -> Vec<Value> {
    use crate::integration_kit::{McpProp as P, McpToolSpec as S, build_mcp_tools};
    build_mcp_tools(&[
        S::strict(
            "cloak_peer_list",
            "List project-scoped local coding harnesses (Claude Code, Codex, Pi, OpenCode, agy, Hermes), \
             active peer links, and Cloak Peer Bus channel status.",
            &[P::str(
                "projectPath",
                "Optional approved Cloak project folder path; defaults to the first saved project.",
            )],
            &[],
        ),
        S::strict(
            "cloak_peer_peek",
            "Read-only peek of the last N turns of a project-matched peer harness or cloak-nanocode \
             (wrapped as untrusted peer data; never wakes or disturbs the peer).",
            &[
                P::str("target", "Peer target ID from cloak_peer_list (or `cloak-nanocode`)."),
                P::int_range("turns", 1, 10, Some("Number of recent turns to inspect (1-10, default 3).")),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &["target"],
        ),
        S::strict(
            "cloak_peer_read",
            "Read unread Privacy-Shield-masked messages from the project's local Cloak Peer Bus channel.",
            &[
                P::int_min("since", 0, Some("Optional sequence cursor override.")),
                P::bool_plain("peek"),
                P::int_range("limit", 1, 100, Some("Maximum messages to return (default 20).")),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &[],
        ),
        S::strict(
            "cloak_peer_send",
            "Send a Privacy-Shield-checked handoff message into the project's Cloak Peer Bus for `cloak-nanocode`, \
             or stage an owner-review proposal in Agent Home when targeting another external harness.",
            &[
                P::str("message", "Handoff text (raw secrets are blocked; PII/private terms are masked)."),
                P::str("target", "Optional peer target (defaults to `cloak-nanocode`)."),
                P::int_min("replyTo", 1, Some("Optional channel sequence number being replied to.")),
                P::bool_plain("notifyWhenIdle"),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &["message"],
        ),
        S::strict(
            "cloak_peer_usage",
            "Inspect installed local CLIs (`agy`, `codex`, `claude`, `pi`, `ocs`), live Gemini quota remaining \
             (`agy usage` in Normal Web), quota-aware tier recommendations, active worker slots, and a ready Astra prompt.",
            &[
                P::bool_plain("refresh"),
                P::bool_plain("includeModels"),
                P::str("projectPath", "Optional approved Cloak project folder path to check active CLI link."),
            ],
            &[],
        ),
        S::strict(
            "cloak_peer_workers",
            "Inspect active and recent governed CLI subagent workers spawned in the approved project folder \
             (status, model, live step, token usage, worktree diff summary, and redacted output preview wrapped as untrusted data).",
            &[
                P::str("workerId", "Optional worker UUID to inspect a single worker's preview and diff."),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &[],
        ),
        S::strict(
            "cloak_peer_wait",
            "Zero-token wait until one (`any`) or all (`all`) running CLI subagent workers in the approved project \
             finish, hit quota, or time out (returns redacted worker summaries and worktree diff stats).",
            &[
                P::str_array(
                    "workerIds",
                    Some("Optional list of worker UUIDs to wait for; defaults to all currently active workers in the project."),
                ),
                P::enum_str("waitFor", &["any", "all"], Some("Return when `any` worker finishes (default) or when `all` finish.")),
                P::int_range("timeoutSeconds", 1, 300, Some("Maximum seconds to wait (1-300, default 60).")),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &[],
        ),
        S::strict(
            "cloak_peer_spawn",
            "Launch a sandboxed, Privacy-Shield-checked Gemini CLI (`agy`) subagent in an approved project folder \
             (requires Normal Web + online; stages a 1-click Agent Home approval unless the project has an active 4h Gemini link).",
            &[
                P::str("prompt", "Task prompt for the subagent (raw secrets are blocked; PII/private terms are masked)."),
                P::str("title", "Optional short task title displayed in Agent Home."),
                P::enum_str("runtime", &["agy"], Some("Managed CLI runtime (default `agy`).")),
                P::enum_str("tier", &["deep", "standard", "fast"], Some("Quota-aware Gemini tier when `model` is omitted.")),
                P::str("model", "Optional explicit `agy` model ID (e.g. `gemini-4-neon-xhigh`, `gemini-4-carbon-high`)."),
                P::enum_str("effort", &["none", "low", "medium", "high", "xhigh", "max"], None),
                P::enum_str(
                    "accessMode",
                    &["read_only", "scoped_edits"],
                    Some("`read_only` (default, --mode plan) or `scoped_edits` (--mode accept-edits)."),
                ),
                P::bool_plain("isolateWorktree"),
                P::bool_plain("autoPostToBus"),
                P::str("notifyCallerPeer", "Optional project-matched `ocs` peer target to ping on completion."),
                P::int_range("timeoutSeconds", 30, 1800, Some("Hard print-timeout in seconds (default 600).")),
                P::str("resumeConversationId", "Optional `agy` conversation UUID from a prior worker run."),
                P::str("jsonSchema", "Optional JSON schema string to structure final output."),
                P::str("subdir", "Optional subdirectory or worktree path strictly inside `projectPath`."),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &["prompt"],
        ),
        S::strict(
            "cloak_peer_stop",
            "Cleanly stop one running CLI subagent (`workerId`) or all active workers in the project (`stopAll: true`).",
            &[
                P::str("workerId", "Worker UUID to stop (omit when `stopAll` is true)."),
                P::bool_plain("stopAll"),
                P::str("projectPath", "Optional approved Cloak project folder path."),
            ],
            &[],
        ),
    ])
}

/// Shared JSON-Schema builder for domain MCP tool definitions.
pub fn mcp_tool_def(name: &str, desc: &str, props: Value, required: &[&str], strict_additional: bool) -> Value {
    let mut schema = json!({ "type": "object", "properties": props });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    if strict_additional {
        schema["additionalProperties"] = json!(false);
    }
    json!({ "name": name, "description": desc, "inputSchema": schema })
}

/// Shorthand MCP tool schema builder for flat `(fieldName, jsonType)` property lists.
pub fn mcp_typed_tool_def(
    name: &str,
    desc: &str,
    fields: &[(&str, &str)],
    required: &[&str],
    strict_additional: bool,
) -> Value {
    let props: serde_json::Map<String, Value> = fields
        .iter()
        .map(|(k, t)| ((*k).into(), json!({ "type": t })))
        .collect();
    mcp_tool_def(name, desc, Value::Object(props), required, strict_additional)
}

pub fn malibu_mcp_tool_definitions() -> Vec<Value> {
    use crate::integration_kit::{McpProp as P, McpToolSpec as S, build_mcp_tools};
    build_mcp_tools(&[
        S::strict(
            "cloak_malibu_describe",
            "Describe Malibu Apple Silicon host/client posture, honest weight-hash vs compute-integrity \
             disclosures, and live egress allowance (read-only; cannot alter Security Profile).",
            &[P::str("note", "Optional caller note checked through Cloak's untrusted-text & secret guard.")],
            &[],
        ),
        S::no_args(
            "cloak_malibu_host_status",
            "Read-only local Malibu host inspection (CLI/LaunchAgent presence and owner-only journal \
             summary; never returns secrets or executes shell commands).",
        ),
        S::strict(
            "cloak_malibu_pool_status",
            "Read-only Malibu pool capacity, model catalog, and honest disclosures \
             from Cloak's local cache plus cross-OS platform boundaries.",
            &[P::str("model", "Optional model ID filter.")],
            &[],
        ),
        S::strict(
            "cloak_malibu_agent_route_plan",
            "Build a secret-free Cloak Incognito (127.0.0.1:8742) coding-agent routing \
             plan targeting Malibu with Privacy Shield active.",
            &[
                P::str("model", "Optional Malibu model ID."),
                P::str("harness", "Optional harness filter (codex, cline, cursor, openai)."),
                P::int("doorPort", "Optional local Cloak Incognito port (default 8742)."),
            ],
            &[],
        ),
    ])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MalibuHostProposal {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub exact_effect: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub proposed_by: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub policy_epoch: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MalibuHostJournal {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub last_cli_version: Option<String>,
    #[serde(default)]
    pub last_pool_status: Option<String>,
    #[serde(default)]
    pub last_observed_at: Option<String>,
    #[serde(default)]
    pub proposals: Vec<MalibuHostProposal>,
}

fn direct_pc_egress(ctx: &DomainMcpCallContext) -> (SecurityProfile, EgressDecision) {
    let eff = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    (eff, evaluate_egress_policy(eff, ctx.offline_session_enforced, false, false, EgressTransport::DirectPrivateCloudOnly))
}

fn guard_malibu_mcp_text(raw: &str, ctx: &DomainMcpCallContext) -> Result<(), (u16, &'static str, String)> {
    if raw.contains("MAL1-") || raw.contains("mp_") {
        return Err((400, "disclosure_guard_blocked", "Malibu credentials (MAL1- / mp_) are blocked from MCP tool inputs.".into()));
    }
    crate::integration_kit::guard_mcp_text(raw, ctx, "Malibu MCP input blocked by disclosure guard.")
}

fn dispatch_malibu_mcp_tool(
    data_dir: &Path, home_dir: &Path, name: &str, args: &Value, ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let a = crate::integration_kit::McpArgs(args);
    let (eff_profile, egress) = direct_pc_egress(ctx);
    match name {
        "cloak_malibu_describe" => {
            let note_checked = a.opt_str_raw("note").map(|r| guard_malibu_mcp_text(r, ctx)).transpose()?.is_some();
            Ok(json!({
                "domain": "malibu", "postureSupport": "privateCloudOnly", "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced, "egress": egress,
                "apiBase": "https://api.malibu.tech/v1", "defaultModel": "glm-5.3-flash-uncensored",
                "disclosures": {
                    "creditsNotice": "USDC earnings are recorded per served work on Base Mainnet (chain 8453) with payouts gated by coordinator beta flag; MALIBU beta points have no withdrawals yet and no ROI claims.",
                    "usdcEarningsNotice": "USDC earnings are recorded per served work on Base Mainnet (chain 8453); payouts remain gated by coordinator beta flag (payoutsEnabled).",
                    "malibuPointsNotice": "MALIBU beta points track Provisional/Trusted tier progress; held points are not released and have no withdrawals yet. No ROI or $/time claims.",
                    "plaintextBoundary": concat!(
                        "Serving hosts and coordinator see request plaintext; any coordinator-to-provider ",
                        "leg encryption is partial and NOT client-to-provider E2EE. ",
                        "Cloak Privacy Shield scrubs PII/secrets before prompts leave your computer."
                    ),
                    "verificationBoundary": concat!(
                        "Weight hash verification is model-specific (unreported on routed models) ",
                        "and is NOT cryptographic compute-integrity proof or hardware TEE attestation."
                    ),
                    "appAttestBoundary": "macOS 27+ Apple App Attest binds to Malibu.app's bundle ID; Cloak never forges another app's attestation."
                },
                "noteChecked": note_checked,
            }))
        }
        "cloak_malibu_host_status" => {
            let journal = OwnerOnlyJournal::<MalibuHostJournal>::new(data_dir.join("malibu").join("journal.json"))
                .load_read_only().map_err(|e| (500, "malibu_journal_error", e.to_string()))?;
            let safe_exists = |p: &Path| {
                reject_symlink_path(p).is_ok() && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
            };
            let home_cli_present = ["macprovider/macprovider-cli", ".local/bin/macprovider-cli", ".local/bin/malibu-cli"]
                .iter().any(|rel| safe_exists(&home_dir.join(rel)));
            let cli_present = home_cli_present
                || ["/Applications/Malibu.app/Contents/MacOS/macprovider-cli",
                    "/opt/homebrew/bin/malibu-cli", "/usr/local/bin/malibu-cli"]
                .iter().any(|p| safe_exists(Path::new(p)));
            Ok(json!({
                "domain": "malibu", "postureSupport": "privateCloudOnly", "egress": egress,
                "localHost": {
                    "cliBinaryPresent": cli_present, "homeCliBinaryPresent": home_cli_present,
                    "launchAgentPresent": safe_exists(&home_dir.join("Library/LaunchAgents/live.malibu.provider.plist")),
                    "configPresent": safe_exists(&home_dir.join(".config/macprovider/config.yaml")),
                    "installManifestPresent": safe_exists(&home_dir.join("Library/Application Support/macprovider/install_manifest.json")),
                    "lastCliVersion": journal.last_cli_version, "lastPoolStatus": journal.last_pool_status,
                    "lastObservedAt": journal.last_observed_at,
                },
                "pendingProposalCount": journal.proposals.iter().filter(|p| p.status == "pending").count(),
            }))
        }
        "cloak_malibu_pool_status" => {
            if let Some(raw) = a.opt_str_raw("model") { guard_malibu_mcp_text(raw, ctx)?; }
            let cached = crate::malibu::load_cached_malibu_pool_snapshot(data_dir);
            let filter = a.opt_str("model").map(str::to_ascii_lowercase);
            let models: Vec<_> = cached.as_ref().map(|snap| {
                snap.models.iter().filter(|m| filter.as_ref().is_none_or(|f| {
                    m.id.to_ascii_lowercase().contains(f)
                        || m.status_id.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(f))
                        || m.aliases.iter().any(|x| x.to_ascii_lowercase().contains(f))
                })).cloned().collect()
            }).unwrap_or_default();
            let exact_model_disclosures = a
                .opt_str("model")
                .zip(cached.as_ref())
                .filter(|(m, snap)| snap.models.iter().any(|row| row.id.eq_ignore_ascii_case(m)))
                .map(|(m, snap)| snap.disclosures_for_model(m));
            Ok(json!({
                "domain": "malibu", "postureSupport": "privateCloudOnly", "egress": egress,
                "clientPlatforms": ["macos", "windows", "linux"], "hostingPlatforms": ["macos-apple-silicon"],
                "endpoints": {
                    "status": crate::malibu::MALIBU_STATUS_URL, "stats": crate::malibu::MALIBU_MODEL_STATS_URL,
                    "models": crate::malibu::MALIBU_MODELS_URL,
                },
                "cachedSnapshotPresent": cached.is_some(),
                "fetchedAt": cached.as_ref().map(|s| s.fetched_at.clone()),
                "pool": cached.as_ref().map(|s| s.pool.clone()), "models": models,
                "disclosures": cached.as_ref().map(|s| s.disclosures.clone()).unwrap_or_default(),
                "selectedModelDisclosures": exact_model_disclosures,
            }))
        }
        "cloak_malibu_agent_route_plan" => {
            for field in ["model", "harness"] {
                if let Some(raw) = a.opt_str_raw(field) { guard_malibu_mcp_text(raw, ctx)?; }
            }
            let port = a.opt_u64("doorPort").and_then(|p| u16::try_from(p).ok()).filter(|&p| p >= 1024).unwrap_or(8742);
            let plan = crate::malibu::build_malibu_agent_route_plan(crate::malibu::MalibuRoutePlanInput {
                door_port: port, model_id: a.opt_str_raw("model"), profile: eff_profile,
                offline_session_enforced: ctx.offline_session_enforced, via_tor: ctx.require_tor.unwrap_or(false),
                tor_running: crate::integration_kit::mcp_has_tor(ctx), privacy_shield_enabled: None,
                api_key_configured: None, harness_filter: a.opt_str_raw("harness"),
            });
            Ok(json!({ "domain": "malibu", "postureSupport": "privateCloudOnly", "egress": egress, "plan": plan }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Malibu MCP tool '{name}'."))),
    }
}

pub fn gray_mcp_tool_definitions() -> Vec<Value> {
    use crate::integration_kit::{McpProp as P, McpToolSpec as S, build_mcp_tools};
    build_mcp_tools(&[
        S::strict("cloak_gray_describe",
            "Describe MegaETH Gray.ai Cloud & Work posture, Intel TDX gateway vs serving-host \
             trust boundary, MegaETH chain 4326 USDm/gCREDIT settlement, and Direct API vs BYOC economics (read-only).",
            &[P::str("note", "Optional note checked by Cloak's secret & untrusted-text guard.")], &[]),
        S::strict("cloak_gray_catalog_status",
            "Read-only snapshot of cached MegaETH Gray.ai live catalog models, protocols, \
             provider counts, buyer/supplier pricing, and active incidents (never writes disk or triggers network).",
            &[P::str("query", "Optional substring filter over model IDs or protocols."),
              P::str("refHex", "Optional 64-hex provider_ref or supplier_ref to inspect your own live routes.")], &[]),
        S::strict("cloak_gray_validate_provider_endpoint",
            "Validate a Direct API endpoint offline against Gray Inference API Standard v2.9 \
             (Clauses 1.1–1.8, 3.1–3.2, 7.1, 8.x, 9.1–9.4, AWS Bedrock ARN/region rules). Never pass raw API keys.",
            &[P::str("baseUrl", "Public HTTPS base URL (port 443) or AWS Bedrock application inference profile ARN."),
              P::str("protocol",
                  "Protocol: open_ai_chat, open_ai_responses, anthropic_messages, gemini, \
                   aws_bedrock, open_ai_videos, embeddings, images, speech, transcriptions, translations, rerank."),
              P::str("authHeader", "Header: authorization, x-api-key, or x-goog-api-key."),
              P::str("customModelPath", "Optional fixed request path under the base URL path."),
              P::str("bedrockProfileArn", "Optional AWS Bedrock inference profile ARN for region check.")], &["baseUrl"]),
        S::strict("cloak_gray_agent_route_plan",
            "Generate secret-free Cloak Incognito (127.0.0.1:8742) + x-gray-routing coding-agent \
             recipes and gray-lane-verify commands for MegaETH Gray.ai (never exposes gray_key_... secrets).",
            &[P::str("model", "Optional <vendor>/<model> ID (defaults to deepseek/deepseek-v4.1-flash)."),
              P::str("mode", "Optional routing mode: standard, interactive, autonomous, flex."),
              P::bool("trustedHosts", "Pin TLS-verified official vendors & AWS Bedrock (default true)."),
              P::str("pinRef", "Optional 64-hex provider_ref or supplier_ref."),
              P::str("harness", "Optional filter: cloak-incognito, claude-code, codex, verify-receipt.")], &[]),
    ])
}

fn dispatch_gray_mcp_tool(
    data_dir: &Path, name: &str, args: &Value, ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let a = crate::integration_kit::McpArgs(args);
    let (eff_profile, egress) = direct_pc_egress(ctx);
    if crate::gray::contains_gray_secret(&serde_json::to_string(args).unwrap_or_default()) {
        return Err((400, "disclosure_guard_blocked",
            "Gray / Bedrock credentials (gray_key_ / GSC- / bedrock-api-key-) are blocked from MCP tool inputs.".into()));
    }
    match name {
        "cloak_gray_describe" => {
            if let Some(raw) = a.opt_str_raw("note") {
                crate::integration_kit::guard_mcp_text(raw, ctx, "Gray MCP input blocked by disclosure guard.")?;
            }
            Ok(json!({
                "domain": "gray", "displayName": "MegaETH Gray.ai",
                "postureSupport": "privateCloudOnly", "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced, "egress": egress,
                "apiBase": crate::gray::GRAY_API_BASE, "defaultModel": crate::gray::GRAY_DEFAULT_MODEL,
                "megaethChainId": crate::gray::GRAY_MEGAETH_CHAIN_ID,
                "usdmTokenAddress": crate::gray::GRAY_MEGAETH_USDM_ADDRESS,
                "gcreditContract": crate::gray::GRAY_GCREDIT_CONTRACT,
                "disclosures": crate::gray::GrayDisclosureFacts::default(),
            }))
        }
        "cloak_gray_catalog_status" => {
            let query = a.opt_str("query").map(str::to_ascii_lowercase);
            let ref_hex = a.opt_str("refHex");
            let (models, incidents, matched_routes, disclosures, fetched_at) =
                match crate::gray::load_cached_gray_catalog_snapshot(data_dir) {
                Some(snap) => {
                    let matched = ref_hex
                        .map(|r| crate::gray::find_routes_for_ref(&snap, r).map_err(|e| (400, "invalid_gray_ref", e)))
                        .transpose()?;
                    let filtered: Vec<_> = snap.models.into_iter().filter(|m| query.as_ref().is_none_or(|q| {
                        m.id.to_ascii_lowercase().contains(q)
                            || m.display_name.to_ascii_lowercase().contains(q)
                            || m.protocols.iter().any(|p| p.to_ascii_lowercase().contains(q))
                    })).take(40).collect();
                    (filtered, snap.incidents, matched, snap.disclosures, Some(snap.fetched_at))
                }
                None => (Vec::new(), Vec::new(), None, crate::gray::GrayDisclosureFacts::default(), None),
            };
            Ok(json!({
                "domain": "gray", "cached": fetched_at.is_some(), "fetchedAt": fetched_at, "egress": egress,
                "modelCount": models.len(), "models": models, "incidents": incidents,
                "matchedSelfRoutes": matched_routes, "disclosures": disclosures,
            }))
        }
        "cloak_gray_validate_provider_endpoint" => {
            let report = crate::gray::validate_gray_provider_endpoint(&crate::gray::GrayEndpointValidationInput {
                base_url: a.opt_str_raw("baseUrl").unwrap_or("").into(),
                protocol: a.opt_str_raw("protocol").map(crate::gray::GrayProviderProtocol::parse).unwrap_or_default(),
                auth_header: a.opt_str_raw("authHeader").map(crate::gray::GrayProviderAuthHeader::parse).unwrap_or_default(),
                custom_model_path: a.opt_str_raw("customModelPath").map(str::to_string),
                bedrock_profile_arn: a.opt_str_raw("bedrockProfileArn").map(str::to_string),
                ..Default::default()
            });
            Ok(json!({ "domain": "gray", "standardVersion": "2.9", "report": report }))
        }
        "cloak_gray_agent_route_plan" => {
            let mut routing = crate::gray::GrayRoutingHeaderConfig {
                mode: a.opt_str_raw("mode").map(crate::gray::GrayRoutingMode::parse).unwrap_or_default(),
                trusted_hosts: a.bool_or("trustedHosts", true),
                ..Default::default()
            };
            if let Some(pin) = a.opt_str("pinRef") {
                if !crate::gray::is_valid_gray_ref_hex(pin) {
                    return Err((400, "invalid_gray_ref", "pinRef must be exactly 64 hex characters.".into()));
                }
                routing.only_refs.push(pin.to_ascii_lowercase());
                routing.allow_fallbacks = false;
            }
            let plan = crate::gray::build_gray_agent_route_plan(crate::gray::GrayRoutePlanInput {
                door_port: crate::state::DEFAULT_DOOR_PORT, model_id: a.opt_str_raw("model"), routing,
                profile: eff_profile, offline_session_enforced: ctx.offline_session_enforced,
                via_tor: ctx.require_tor.unwrap_or(false), tor_running: crate::integration_kit::mcp_has_tor(ctx),
                privacy_shield_enabled: true, api_key_configured: false, harness_filter: a.opt_str_raw("harness"),
            });
            Ok(json!({ "domain": "gray", "plan": plan }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Gray MCP tool '{name}'."))),
    }
}

pub fn domain_catalog_json() -> Value {
    json!({
        "domains": DOMAIN_REGISTRY.iter().map(|d| json!({
            "domainId": d.domain_id, "displayName": d.display_name, "sphere": d.sphere, "tabId": d.tab_id,
            "postureSupport": d.posture_support, "toolCount": d.read_tools.len() + d.propose_tools.len(),
            "readToolCount": d.read_tools.len(), "proposeToolCount": d.propose_tools.len(),
            "remoteSafe": d.remote_safe, "remoteProposeSafe": d.remote_propose_safe,
        })).collect::<Vec<_>>()
    })
}

#[derive(Debug, Clone)]
pub struct DomainMcpCallContext {
    pub caller_label: Option<String>,
    pub is_remote: bool,
    pub security_profile: Option<SecurityProfile>,
    pub offline_session_enforced: bool,
    pub require_tor: Option<bool>,
    pub tor_socks_port: Option<u16>,
    pub tor_socks_unix_path: Option<String>,
    pub private_terms: Vec<String>,
    pub private_corpus: Vec<(String, String)>,
}

/// Shared fail-closed remote MCP domain security gate enforced across ALL domains
/// (including `cloak_tm_*` async dispatch and synchronous domain dispatchers).
pub fn validate_remote_domain_mcp_call(
    name: &str, is_remote: bool, security_profile: Option<SecurityProfile>, offline_session_enforced: bool,
) -> Result<&'static DomainMcpDescriptor, (u16, &'static str, String)> {
    let desc = find_domain_for_tool(name)
        .ok_or_else(|| (404, "unknown_tool", format!("Unknown domain MCP tool '{name}'.")))?;
    if is_remote {
        if !desc.remote_safe || !is_registered_remote_safe_tool(name) {
            return Err((403, "remote_mcp_tool_forbidden", format!("Tool '{name}' is not permitted over Remote MCP Bridge.")));
        }
        if desc.remote_private_cloud_only
            && (offline_session_enforced || security_profile != Some(SecurityProfile::PrivateCloud))
        {
            return Err((403, "network_gate_blocked",
                "Remote MCP domain tools require All modes (PrivateCloud) with Offline Session off.".into()));
        }
    }
    Ok(desc)
}

/// Dispatches synchronous domain MCP tools (`science`, `notebooks`, `local_ai`, `regents`)
/// with uniform fail-closed remote posture enforcement.
pub fn dispatch_domain_mcp_tool_sync(
    data_dir: &Path, home_dir: &Path, name: &str, args: &Value, ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let desc = validate_remote_domain_mcp_call(name, ctx.is_remote, ctx.security_profile, ctx.offline_session_enforced)?;
    match desc.domain_id {
        "science" => dispatch_science_mcp_tool_with_context(data_dir, name, args, &ScienceMcpContext {
            caller_label: ctx.caller_label.clone(), is_remote: ctx.is_remote, security_profile: ctx.security_profile,
            offline_session_enforced: Some(ctx.offline_session_enforced), require_tor: ctx.require_tor,
            tor_socks_port: ctx.tor_socks_port, tor_socks_unix_path: ctx.tor_socks_unix_path.clone(),
            private_terms: ctx.private_terms.clone(), private_corpus: ctx.private_corpus.clone(),
        }),
        "notebooks" => dispatch_notebook_mcp_tool_with_context(data_dir, name, args, &NotebookMcpContext {
            caller_label: ctx.caller_label.clone(), is_remote: ctx.is_remote, security_profile: ctx.security_profile,
            offline_session_enforced: Some(ctx.offline_session_enforced),
            private_terms: ctx.private_terms.clone(), private_corpus: ctx.private_corpus.clone(),
        }),
        "arkhai" => {
            let tor_proxy = crate::integration_kit::mcp_resolve_tor_proxy(ctx);
            let actx = ArkhaiMcpContext {
                caller_label: ctx.caller_label.clone(), is_remote: ctx.is_remote, security_profile: ctx.security_profile,
                offline_session_enforced: Some(ctx.offline_session_enforced), has_tor_socket: tor_proxy.is_some(),
                private_terms: ctx.private_terms.clone(), private_corpus: ctx.private_corpus.clone(),
            };
            dispatch_arkhai_mcp_tool_with_tor(data_dir, name, args, &actx, tor_proxy.as_deref())
        }
        "local_ai" => {
            let eff_profile = if ctx.offline_session_enforced {
                SecurityProfile::LocalOnly
            } else {
                ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly)
            };
            dispatch_local_ai_mcp_tool(data_dir, home_dir, name, args, eff_profile)
                .map_err(|msg| (400, "local_ai_mcp_error", msg))
        }
        "regents" => match name {
            "cloak_regents_describe" | "cloak_regents_prepare" | "cloak_regents_skill_check" => {
                crate::regents_work::preview(name, args).map_err(|msg| (400, "regents_mcp_error", msg))
            }
            _ => Err((
                400,
                "async_domain_required",
                format!("Regents MCP tool '{name}' must be dispatched through the async MCP path."),
            )),
        },
        "malibu" => dispatch_malibu_mcp_tool(data_dir, home_dir, name, args, ctx),
        "gray" => dispatch_gray_mcp_tool(data_dir, name, args, ctx),
        "blackthorn" => {
            if ctx.offline_session_enforced && ctx.is_remote {
                return Err((403, "network_gate_blocked",
                    "Strict Offline Session blocks remote MCP access to Blackthorn tools.".into()));
            }
            let bt_ctx = crate::blackthorn::BlackthornMcpDispatchContext {
                data_dir,
                security_profile: if ctx.offline_session_enforced {
                    SecurityProfile::LocalOnly
                } else {
                    ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly)
                },
                has_api_key: crate::blackthorn::has_stored_blackthorn_api_key(data_dir),
                is_remote_lease: ctx.is_remote, offline_session_enforced: ctx.offline_session_enforced,
                tor_running: crate::integration_kit::mcp_has_tor(ctx),
            };
            crate::blackthorn::dispatch_blackthorn_mcp_tool(&bt_ctx, name, args)
                .map_err(|e| (e.http_status(), e.code(), e.to_string()))
        }
        "antseed" => crate::antseed_mcp::dispatch_antseed_mcp_tool(data_dir, name, args, ctx),
        "visa" => crate::visa::dispatch_visa_mcp_tool(data_dir, name, args, ctx),
        "yukon" => crate::yukon::dispatch_yukon_mcp_tool(data_dir, home_dir, name, args, ctx),
        #[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
        "aztec_zkmoney" => crate::aztec::dispatch_aztec_mcp_tool(data_dir, name, args, ctx),
        "zama" => crate::zama::dispatch_zama_mcp_tool(data_dir, name, args, ctx),
        "monerium" => crate::monerium::dispatch_monerium_mcp_tool(data_dir, name, args, ctx),
        "gnosis_vpn" => crate::gnosis_vpn::dispatch_gnosis_vpn_mcp_tool(data_dir, name, args, ctx),
        "coinbase" => crate::coinbase_cli::dispatch_coinbase_mcp_tool(data_dir, name, args, ctx),
        "darkbloom" => crate::darkbloom_mcp::dispatch_darkbloom_mcp_tool(data_dir, home_dir, name, args, ctx),
        "agent_home" => {
            let actx = crate::agent_home::AgentHomeMcpContext {
                principal_id: None, caller_label: ctx.caller_label.clone().unwrap_or_else(|| "Connected Agent".into()),
                harness_id: None, is_remote: ctx.is_remote, security_profile: ctx.security_profile,
                offline_session_enforced: ctx.offline_session_enforced,
            };
            crate::agent_home::dispatch_agent_home_mcp_tool(data_dir, name, args, &actx)
                .map_err(|e| (e.http_status(), e.code(), e.to_string()))
        }
        "siwa" => crate::siwa_identity::dispatch_siwa_mcp_tool(data_dir, name, args),
        "private_funds" => crate::wallet_mcp::dispatch_wallet_mcp_tool(data_dir, name, args, ctx),
        other => Err((400, "async_domain_required", format!("Domain '{other}' must be dispatched through the async MCP path."))),
    }
}

// ---------------------------------------------------------------------------
// 6. UnifiedProposalQueue — read-only cross-sphere pending approval inbox
// ---------------------------------------------------------------------------

/// Proposal status aligned with `cloak-personal-agent-home-architecture.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PendingProposalStatus {
    Pending,
    Approved,
    Denied,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingProposalItem {
    pub id: String,
    pub domain_id: String,
    pub domain_title: String,
    pub sphere: String,
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    pub title: String,
    pub exact_effect: String,
    pub proposed_by: String,
    pub status: PendingProposalStatus,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingProposalsSnapshot {
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub pending_count: usize,
    pub stale_count: usize,
    pub counts_by_domain: BTreeMap<String, usize>,
    pub items: Vec<PendingProposalItem>,
}

fn first_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str))
}

fn first_nonempty_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
}

fn str_list<'a>(v: &'a Value, key: &str) -> Vec<&'a str> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn arkhai_cost_micro_usd(v: &Value) -> Option<u64> {
    v.get("escrowMicroUsd")
        .and_then(Value::as_u64)
        .or_else(|| v.get("totalCents").and_then(Value::as_u64).and_then(|c| c.checked_mul(10_000)))
}

fn push_proposal(
    items: &mut Vec<PendingProposalItem>,
    id: impl Into<String>,
    domain: (&str, &str, &str, &str),
    target_id: Option<String>,
    copy: (impl Into<String>, impl Into<String>, impl Into<String>),
    meta: (impl Into<String>, Option<u64>, Option<String>),
) {
    let (status, stale_reason) = status_from_stale(meta.2);
    items.push(PendingProposalItem {
        id: id.into(),
        domain_id: domain.0.into(),
        domain_title: domain.1.into(),
        sphere: domain.2.into(),
        tab_id: domain.3.into(),
        target_id,
        title: copy.0.into(),
        exact_effect: copy.1.into(),
        proposed_by: copy.2.into(),
        status,
        created_at: meta.0.into(),
        cost_micro_usd: meta.1,
        stale_reason,
    });
}

fn status_from_stale(stale_reason: Option<String>) -> (PendingProposalStatus, Option<String>) {
    match stale_reason {
        Some(reason) => (PendingProposalStatus::Stale, Some(reason)),
        None => (PendingProposalStatus::Pending, None),
    }
}

fn is_rfc3339_expired(raw: &str, now: DateTime<Utc>, default_if_invalid: bool) -> bool {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc) <= now)
        .unwrap_or(default_if_invalid)
}

fn load_proposal_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES).ok().flatten()
}

/// Scans all local domain journals read-only (symlink-safe, 4 MiB-bounded) for proposals awaiting owner review.
pub fn collect_pending_proposals(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_enforced: bool,
    policy_epoch: u64,
) -> PendingProposalsSnapshot {
    let now = Utc::now();
    let posture_hash = compute_posture_hash(profile, offline_enforced, policy_epoch);
    let mut items: Vec<PendingProposalItem> = Vec::new();
    let private_cloud_blocked = offline_enforced || profile != SecurityProfile::PrivateCloud;
    let posture_changed = "Security posture changed after rehearsal — re-prepare.";
    let opt_str = |s: &str| Some(s.to_string());

    // 1. Taskmarket prepared operations
    if let Some(ops) = load_proposal_json::<Vec<TaskmarketOperation>>(&data_dir.join("taskmarket").join("journal.json")) {
        for op in ops.into_iter().filter(|o| o.phase == OpPhase::Prepared) {
            let stale = if op.approval_expires_at.is_some_and(|exp| exp <= now) {
                opt_str("Approval window expired — re-prepare before executing.")
            } else if private_cloud_blocked {
                opt_str("Taskmarket requires All modes (PrivateCloud) with Offline Session off.")
            } else {
                None
            };
            let title = if op.approval_summary.trim().is_empty() {
                format!("Taskmarket {:?}", op.kind)
            } else {
                op.approval_summary
            };
            push_proposal(
                &mut items, op.op_id.to_string(), ("taskmarket", "Taskmarket", "localWork", "taskmarket"),
                op.task_id, (title, op.exact_effect, op.proposed_by.unwrap_or_else(|| "Agent".into())),
                (op.created_at.to_rfc3339(), (op.approved_max_micro_usd > 0).then_some(op.approved_max_micro_usd), stale),
            );
        }
    }

    // 2. Bio / Molecule prepared science operations
    if let Some(ops) = load_proposal_json::<Vec<ScienceOperation>>(&data_dir.join("science").join("ops-journal.json")) {
        for op in ops.into_iter().filter(|o| o.phase == ScienceOpPhase::Prepared) {
            let req_pc = matches!(
                op.kind,
                ScienceOpKind::MoleculeStageUpload | ScienceOpKind::MoleculeRoleChange
                    | ScienceOpKind::StageOpenLabsPost | ScienceOpKind::LaunchpadAction
                    | ScienceOpKind::MoleculeTokenizationProposal
            );
            let local_draft = op.target_lab_id.as_deref().is_some_and(|id| id.starts_with("mol-local-"));
            let blocked = !(local_draft
                && matches!(op.kind, ScienceOpKind::MoleculeStageUpload | ScienceOpKind::MoleculeRoleChange))
                && (offline_enforced || profile == SecurityProfile::LocalOnly || (req_pc && profile != SecurityProfile::PrivateCloud));
            let reason = if req_pc && profile != SecurityProfile::PrivateCloud && !offline_enforced {
                "Bio & Molecule writes require All modes (PrivateCloud) with Offline Session off."
            } else {
                "Blocked by Local only / Offline posture."
            };
            push_proposal(
                &mut items, op.op_id.to_string(), ("science", "Bio & Molecule", "localWork", "bio"),
                op.target_lab_id, (op.summary, op.exact_effect, op.proposed_by.unwrap_or_else(|| "Connected Agent".into())),
                (op.updated_at.to_rfc3339(), op.payment_binding.map(|b| b.max_cost_micro_usd), blocked.then(|| reason.into())),
            );
        }
    }

    // 3. Marimo Notebook uncommitted proposed cell edits & publish proposals
    if let Some(docs) = load_proposal_json::<Vec<NotebookDocument>>(&data_dir.join("notebooks").join("index.json")) {
        for doc in docs {
            for edit in doc.proposed_edits.into_iter().filter(|e| !e.committed) {
                let effect = if edit.rationale.trim().is_empty() {
                    format!("Update cell {} (local reversible edit)", edit.cell_id)
                } else {
                    edit.rationale
                };
                push_proposal(
                    &mut items, edit.proposal_id, ("notebooks", "Notebooks", "local", "notebooks"),
                    Some(doc.document_id.clone()), (format!("Cell edit in {}", doc.title), effect, edit.proposed_by),
                    ("", None, None),
                );
            }
            for prop in doc.publish_proposals.into_iter().filter(|p| p.status == NotebookPublishStatus::Prepared) {
                let stale = private_cloud_blocked.then(|| {
                    "Self-hosted marimoHub sync requires All modes (PrivateCloud) with Strict Offline Session off.".into()
                });
                let effect = format!(
                    "Review {} file(s) (sha256:{}) before uploading to {} ({})",
                    prop.disclosure.included_files.len(),
                    &prop.payload_sha256[..12.min(prop.payload_sha256.len())],
                    prop.hub_url, prop.remote_project
                );
                push_proposal(
                    &mut items, prop.proposal_id, ("notebooks", "Notebooks", "local", "notebooks"),
                    Some(doc.document_id.clone()),
                    (format!("Publish '{}' to marimoHub", doc.title), effect, prop.proposed_by),
                    (prop.created_at.to_rfc3339(), None, stale),
                );
            }
        }
    }

    // 4. Local AI MLX LoRA training plans awaiting approval
    if let Some(jobs) = load_proposal_json::<Vec<LoraTrainingJob>>(&data_dir.join("lora-jobs.json")) {
        for job in jobs.into_iter().filter(|j| j.status == "awaiting_approval") {
            push_proposal(
                &mut items, job.job_id, ("local_ai", "Local AI", "local", "models"), None,
                (
                    format!("LoRA training ({} iters, rank {})", job.spec.iters, job.spec.lora_rank),
                    format!("Train local adapter from {} on this Mac", job.spec.model_repo_or_path),
                    "Connected Agent",
                ),
                (job.created_at, None, None),
            );
        }
    }

    // 5. Arkhai SCM agent proposals (`arkhai_deals.json` -> `proposals[]`) and pending deals/drafts
    let mut seen_arkhai_ids: BTreeSet<String> = BTreeSet::new();
    for rel in ["arkhai_deals.json", "arkhai/deals.json"] {
        let Some(val) = load_proposal_json::<Value>(&data_dir.join(rel)) else { continue };
        if let Some(proposals) = val.get("proposals").and_then(Value::as_array) {
            for prop in proposals.iter().filter(|p| first_str(p, &["status"]) == Some("pendingOwnerApproval")) {
                let id = first_str(prop, &["proposalId", "id"]).unwrap_or("arkhai-proposal").to_string();
                if !seen_arkhai_ids.insert(id.clone()) { continue; }
                let (gpu, count, hours) = (
                    first_str(prop, &["gpu"]).unwrap_or("GPU"),
                    prop.get("gpuCount").and_then(Value::as_u64).unwrap_or(1),
                    prop.get("hours").and_then(Value::as_u64).unwrap_or(1),
                );
                let title = first_nonempty_str(prop, &["reference"])
                    .map(|r| format!("Arkhai · {r} ({count} × {gpu}, {hours} h)"))
                    .unwrap_or_else(|| format!("Arkhai SCM · {count} × {gpu} ({hours} h)"));
                let effect = first_nonempty_str(prop, &["rationale"])
                    .unwrap_or("Review escrowed Arkhai SCM compute terms before owner approval.");
                let expired = first_str(prop, &["reclaimDeadlineUtc"]).is_some_and(|s| is_rfc3339_expired(s, now, false));
                let stale_epoch = policy_epoch > 0 && prop.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != policy_epoch);
                let stale = if expired {
                    opt_str("Proposal reclaim deadline expired — request a fresh quote.")
                } else if stale_epoch {
                    opt_str(posture_changed)
                } else if private_cloud_blocked {
                    opt_str("Arkhai SCM requires All modes with Offline Session off.")
                } else {
                    None
                };
                push_proposal(
                    &mut items, id, ("arkhai", "Arkhai SCM", "localWork", "arkhai"), None,
                    (title, effect, first_nonempty_str(prop, &["callerLabel", "proposedBy"]).unwrap_or("Connected Agent")),
                    (first_str(prop, &["createdAt", "createdAtUtc"]).unwrap_or(""), arkhai_cost_micro_usd(prop), stale),
                );
            }
        }
        let Some(entries) = val.as_array().or_else(|| val.get("deals").and_then(Value::as_array)) else { continue };
        for entry in entries {
            let phase = first_str(entry, &["status", "phase", "stage"]).unwrap_or("");
            if !(entry.get("pendingApproval").and_then(Value::as_bool).unwrap_or(false)
                || matches!(phase, "proposed" | "prepared" | "pendingApproval" | "awaitingApproval"))
            {
                continue;
            }
            let id = first_str(entry, &["id", "dealId"]).unwrap_or("arkhai-proposal").to_string();
            if !seen_arkhai_ids.insert(id.clone()) { continue; }
            let stale_epoch = policy_epoch > 0 && entry.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != policy_epoch);
            let stale = if stale_epoch {
                opt_str(posture_changed)
            } else if private_cloud_blocked {
                opt_str("Arkhai SCM requires All modes with Offline Session off.")
            } else {
                None
            };
            push_proposal(
                &mut items, id, ("arkhai", "Arkhai SCM", "localWork", "arkhai"), None,
                (
                    first_str(entry, &["title", "reference"]).unwrap_or("Arkhai SCM Proposal"),
                    first_str(entry, &["exactEffect", "summary"]).unwrap_or("Review escrowed contract terms before approval."),
                    first_str(entry, &["proposedBy", "proposalSource"]).unwrap_or("Connected Agent"),
                ),
                (first_str(entry, &["updatedAt", "createdAt"]).unwrap_or(""), arkhai_cost_micro_usd(entry), stale),
            );
        }
    }

    // 6. Personal Agent Home proposals (`agent-home/packs.json` -> `proposals[]`, plus legacy `proposals.json`)
    let mut seen_ah_ids: BTreeSet<String> = BTreeSet::new();
    let persisted_ah_epoch = crate::agent_home::PolicyEpochStore::open(data_dir)
        .current(now).ok().flatten().map(|s| s.policy_epoch).unwrap_or(0);
    let effective_ah_epoch = policy_epoch.max(persisted_ah_epoch);
    for (ah_path, wrapped) in [
        (data_dir.join("agent-home").join("packs.json"), true),
        (data_dir.join("agent-home").join("proposals.json"), false),
    ] {
        let Some(raw) = load_proposal_json::<Value>(&ah_path) else { continue };
        let Some(props) = (if wrapped { raw.get("proposals").and_then(Value::as_array) } else { raw.as_array() }) else { continue };
        for p in props {
            let st_raw = first_str(p, &["status"]).unwrap_or("");
            if !matches!(st_raw, "pending" | "stale") { continue; }
            let id = first_str(p, &["proposalId", "id"]).unwrap_or("proposal").to_string();
            if !seen_ah_ids.insert(id.clone()) { continue; }
            let expired = first_str(p, &["expiresAt"]).is_some_and(|s| is_rfc3339_expired(s, now, false));
            let drifted = effective_ah_epoch > 0 && p.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != effective_ah_epoch);
            let stale = if expired {
                opt_str("Proposal expired — ask the agent to rehearse a fresh handoff.")
            } else if st_raw == "stale" || drifted {
                opt_str(posture_changed)
            } else {
                None
            };
            let dom_id = if wrapped { "agent_home" } else { first_str(p, &["domain"]).unwrap_or("agent_home") };
            let def_effect = if wrapped { "Save verified handoff file (0600, non-overwriting)." } else { "Review proposed agent action." };
            let def_title = if wrapped { "Project Handoff Proposal" } else { "Agent Proposal" };
            push_proposal(
                &mut items, id.clone(), (dom_id, "Agent Home", "connectedApps", "agentHome"), Some(id),
                (
                    first_str(p, &["plainEnglishSummary", "title"]).unwrap_or(def_title),
                    first_str(p, &["exactEffect"]).unwrap_or(def_effect),
                    first_str(p, &["principalLabel", "destinationLabel"]).unwrap_or("Connected Agent"),
                ),
                (
                    first_str(p, &["createdAt", "expiresAt"]).unwrap_or(""),
                    p.get("costCeilingMicroUsd").and_then(Value::as_u64).filter(|&c| c > 0),
                    stale,
                ),
            );
        }
    }

    if let Some(val) = load_proposal_json::<Value>(&data_dir.join("yukon").join("state.json"))
        && let Some(pending) = val.get("pendingReceipts").and_then(Value::as_object)
    {
        for (track_id, row) in pending {
            let title = first_str(row, &["trackName"])
                .map(|n| format!("Saved receipt update ({n})"))
                .unwrap_or_else(|| "Yukon receipt pending review".into());
            push_proposal(
                &mut items, format!("yukon-receipt-{track_id}"), ("yukon", "Yukon", "localWork", "yukon"),
                Some(track_id.clone()),
                (title, "Review changed or unsaved Yukon benchmark receipt before committing.", "Yukon Workbench"),
                (first_str(row, &["savedAt"]).unwrap_or(""), None, None),
            );
        }
    }

    if let Some(journal) = load_proposal_json::<crate::yukon_ops::YukonOpsJournal>(&data_dir.join("yukon").join("ops.json")) {
        use crate::yukon_ops::YukonOpPhase as YP;
        let epoch_drifted = |op: &crate::yukon_ops::YukonSubmissionOp| {
            op.phase == YP::Approved
                && op.approval.as_ref().is_some_and(|b| {
                    effective_ah_epoch > 0 && b.policy_epoch > 0 && b.policy_epoch != effective_ah_epoch
                })
        };
        for op in journal.ops.into_iter().filter(|o| o.phase.is_pending_review() || o.is_approval_expired(now) || epoch_drifted(o)) {
            let stale = if let Some(r) = op.deadline_block_reason(now) {
                Some(r.into())
            } else if op.is_approval_expired(now) {
                opt_str("Local approval expired — re-open in Yukon Submissions for fresh owner review.")
            } else if epoch_drifted(&op) {
                opt_str("Security posture changed after approval — re-open in Yukon Submissions.")
            } else if private_cloud_blocked && op.phase != YP::Staged {
                opt_str("Yukon submission review requires All modes (PrivateCloud) with Offline Session off.")
            } else {
                None
            };
            let title = match op.phase {
                YP::NeedsAttention => format!("Reconcile Yukon attempt · {}", op.track_title),
                YP::PendingOwnerApproval => format!("Review Yukon proposal · {}", op.track_title),
                YP::Approved => format!("Re-open expired Yukon approval · {}", op.track_title),
                _ => format!("Staged Yukon candidate · {}", op.track_title),
            };
            let word = if op.files.len() == 1 { "file" } else { "files" };
            let effect = format!(
                "{} · {} {word} ({} B) · {}",
                op.scope_label, op.files.len(), op.total_bytes,
                op.candidate_sha256.chars().take(19).collect::<String>()
            );
            push_proposal(
                &mut items, op.op_id.to_string(), ("yukon", "Yukon", "localWork", "yukon"),
                Some(op.track_id.to_string()), (title, effect, op.proposed_by), (op.updated_at, Some(0), stale),
            );
        }
    }

    if let Some(journal) = load_proposal_json::<MalibuHostJournal>(&data_dir.join("malibu").join("journal.json")) {
        let non_empty = |s: String, fallback: String| if s.trim().is_empty() { fallback } else { s };
        for prop in journal.proposals.into_iter().filter(|p| matches!(p.status.as_str(), "pending" | "stale")) {
            let epoch_drifted = policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
            let stale = if private_cloud_blocked {
                opt_str("Malibu requires All modes (PrivateCloud) with Offline Session off.")
            } else if prop.status == "stale" || epoch_drifted {
                opt_str("Security posture changed after verification — re-inspect before running.")
            } else {
                None
            };
            push_proposal(
                &mut items, prop.id, ("malibu", "Malibu", "localWork", "malibu"), None,
                (
                    non_empty(prop.title, format!("Malibu host {}", prop.kind)),
                    non_empty(prop.exact_effect, "Review verified SHA-256 Malibu host installer script before executing.".into()),
                    non_empty(prop.proposed_by, "Malibu Workbench".into()),
                ),
                (prop.created_at, None, stale),
            );
        }
    }

    if let Some(ops) = load_proposal_json::<Vec<crate::poidh::PoidhOpRecord>>(&data_dir.join("poidh").join("ops.json")) {
        for op in ops.into_iter().filter(|o| o.status == crate::poidh::PoidhOpStatus::Prepared && o.proposed_by.is_some()) {
            let expired = is_rfc3339_expired(&op.expires_at_utc, now, false);
            let epoch_drifted = op.policy_epoch.is_none_or(|e| e == 0 || (effective_ah_epoch > 0 && e != effective_ah_epoch));
            let stale = if expired {
                opt_str("Prepared quote expired — ask the agent to prepare a fresh proposal.")
            } else if epoch_drifted {
                opt_str("Security posture changed after preparation — re-prepare before signing.")
            } else if private_cloud_blocked {
                opt_str("POIDH transactions require All modes with Offline Session off.")
            } else {
                None
            };
            let effect = op.proposal_rationale.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                op.summary_lines.into_iter().next()
                    .unwrap_or_else(|| "Review simulated POIDH v3 transaction before Touch ID signing.".into())
            });
            push_proposal(
                &mut items, op.op_id.clone(), ("poidh", "POIDH", "localWork", "poidh"), Some(op.op_id),
                (
                    format!("POIDH · {} ({})", op.action_label, op.network.display_name()),
                    effect,
                    op.proposed_by.unwrap_or_else(|| "Connected Agent".into()),
                ),
                (op.created_at_utc, None, stale),
            );
        }
    }

    let swarm_props_path = data_dir.join("model-share").join("openface-cache").join("swarm-proposals.json");
    if let Some(rows) = load_proposal_json::<Vec<Value>>(&swarm_props_path) {
        for row in rows.into_iter().filter(|r| first_str(r, &["status"]) == Some("pending")) {
            let repo = first_str(&row, &["repoId"]).unwrap_or("OpenFace model");
            let quant = str_list(&row, "includePatterns").join(", ");
            let title = if quant.is_empty() { format!("Download {repo}") } else { format!("Download {repo} ({quant})") };
            let effect = first_nonempty_str(&row, &["rationale"])
                .unwrap_or("Review verified OpenFace manifest & SHA-256 pins before starting download.");
            let stale = private_cloud_blocked.then(|| "Requires Cloud Allowed (All modes) with Offline Session off to download.".into());
            push_proposal(
                &mut items, first_str(&row, &["id"]).unwrap_or("swarm-prop"),
                ("model_swarm", "OpenFace Swarm", "local", "swarm"), Some(repo.to_string()),
                (title, effect, first_str(&row, &["proposedBy"]).unwrap_or("Connected Agent")),
                (first_str(&row, &["createdAt"]).unwrap_or(""), None, stale),
            );
        }
    }

    // 7. IMD paid-request proposals (`imd/proposals.json`) awaiting human GUI + Touch ID review.
    if let Some(raw) = load_proposal_json::<Value>(&data_dir.join("imd").join("proposals.json"))
        && let Some(props) = raw.get("proposals").and_then(Value::as_array)
    {
        for p in props.iter().filter(|p| p.pointer("/state/state").and_then(Value::as_str) == Some("prepared")) {
            let id = first_str(p, &["proposalId"]).unwrap_or("imd-proposal").to_string();
            let kind = first_str(p, &["outputKind"]).unwrap_or("report");
            let preview: String = first_str(p, &["brief"]).unwrap_or("").trim().chars().take(90).collect();
            let stale = private_cloud_blocked.then(|| "IMD requires All modes (PrivateCloud) with Offline Session off.".into());
            push_proposal(
                &mut items, id.clone(), ("imd", "IMD Swarm", "localWork", "imd"), Some(id),
                (
                    format!("IMD {kind} request proposal"),
                    if preview.is_empty() { "Review disclosure-checked IMD request before quoting or paying.".into() } else { preview },
                    "Connected Agent",
                ),
                (first_str(p, &["createdAt"]).unwrap_or(""), None, stale),
            );
        }
    }

    if let Some(state) = load_proposal_json::<Value>(&data_dir.join("siwa").join("state.json"))
        && let Some(rows) = state.get("grantProposals").and_then(Value::as_array)
    {
        for row in rows.iter().filter(|r| first_str(r, &["status"]) == Some("pending")) {
            let pid = first_str(row, &["proposalId"]).unwrap_or("").to_string();
            if pid.is_empty() { continue; }
            let prop_epoch = row.get("policyEpoch").and_then(Value::as_u64).unwrap_or(0);
            let epoch_drifted = policy_epoch > 0 && prop_epoch > 0 && prop_epoch != policy_epoch;
            let agent_name = first_str(row, &["agentName"]).unwrap_or("SIWA Agent");
            let actions = str_list(row, "allowedActions");
            let max_calls = row.get("maxCalls").and_then(Value::as_u64).unwrap_or(1);
            let audience = first_str(row, &["serviceAudience"]).unwrap_or("regents");
            let origins = str_list(row, "allowedOrigins");
            let target = if origins.is_empty() { format!("audience {audience}") } else { format!("{audience} @ {}", origins.join(", ")) };
            let stale = epoch_drifted.then(|| "Security posture changed since this grant was proposed — re-propose it to review.".into());
            push_proposal(
                &mut items, pid.clone(), ("siwa", "SIWA Agents", "connectedApps", "agentHome"), Some(pid),
                (
                    format!("Grant access for {agent_name}"),
                    format!("Allow {} on {} (up to {} calls) after OS owner verification.", actions.join(", "), target, max_calls),
                    "SIWA grant request (CLI / local MCP)",
                ),
                (first_str(row, &["createdAt"]).unwrap_or(""), None, stale),
            );
        }
    }

    if let Some(zama_journal) = load_proposal_json::<crate::zama::ZamaJournal>(&crate::zama::default_zama_journal_path(data_dir)) {
        for prop in zama_journal.proposals.into_iter().filter(|p| {
            matches!(p.status, crate::zama::ZamaProposalStatus::PendingOwnerApproval | crate::zama::ZamaProposalStatus::Stale)
        }) {
            let expired = is_rfc3339_expired(&prop.expires_at, now, true);
            let epoch_drifted = policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
            let stale = if expired {
                opt_str("Zama payment proposal expired — ask the agent to prepare a fresh proposal.")
            } else if private_cloud_blocked {
                opt_str("Zama requires All modes (PrivateCloud) with Offline Session off.")
            } else if prop.status == crate::zama::ZamaProposalStatus::Stale || epoch_drifted {
                opt_str("Security posture changed after preparation — re-prepare before signing.")
            } else {
                None
            };
            let effect = format!(
                "Send {} atomic units of {} to {} (max fee {} wei)",
                prop.amount_atomic, prop.asset_symbol, prop.recipient, prop.max_fee_wei
            );
            push_proposal(
                &mut items, prop.proposal_id, ("zama", "Zama Confidential Tokens", "privateFunds", "zama"),
                Some(prop.wrapper_address),
                (format!("Confidential transfer of {} ({})", prop.asset_symbol, prop.network.display_name()), effect, prop.proposed_by),
                (prop.created_at, (prop.max_cost_micro_usd > 0).then_some(prop.max_cost_micro_usd), stale),
            );
        }
    }
    items.extend(crate::antseed_mcp::collect_antseed_pending_proposals(data_dir, private_cloud_blocked, policy_epoch, now));
    items.extend(crate::visa::collect_visa_pending_proposals(data_dir, private_cloud_blocked, effective_ah_epoch, now));
    items.extend(crate::monerium::collect_monerium_pending_proposals(data_dir, private_cloud_blocked, effective_ah_epoch, now));
    items.extend(crate::regents_mcp::collect_regents_pending_proposals(data_dir, private_cloud_blocked, effective_ah_epoch));
    items.extend(crate::gnosis_vpn::collect_gnosis_vpn_pending_proposals(data_dir, private_cloud_blocked, effective_ah_epoch, now));
    items.extend(crate::coinbase_cli::collect_coinbase_pending_proposals(data_dir, private_cloud_blocked, effective_ah_epoch, now));

    let pp_blocked = offline_enforced || profile == SecurityProfile::LocalOnly;
    let pp_stale = pp_blocked.then(|| "Private Funds execution requires Anon only (Tor) or All modes with Offline Session off.".into());
    for prop in crate::task_grant::ShieldedGrantLedger::read_only_pending_proposals(&data_dir.join("wallet").join("shielded-grants.json")) {
        push_proposal(
            &mut items, prop.reservation_id.to_string(),
            ("private_funds", "Private Funds · Privacy Pools v2", "privateFunds", "privacyPools"),
            Some(prop.merchant_id.clone()),
            (
                format!("Private payment proposal: {} ({})", prop.asset_symbol, prop.merchant_id),
                format!(
                    "Spend {} atomic {} for {} (plan {}…)",
                    prop.amount_atomic, prop.asset_symbol, prop.merchant_id,
                    prop.plan_sha256.chars().take(12).collect::<String>(),
                ),
                prop.caller_label,
            ),
            (prop.created_at.to_rfc3339(), None, pp_stale.clone()),
        );
    }

    let mut counts_by_domain: BTreeMap<String, usize> = BTreeMap::new();
    let (mut pending_count, mut stale_count) = (0usize, 0usize);
    for item in &items {
        *counts_by_domain.entry(item.domain_id.clone()).or_insert(0) += 1;
        match item.status {
            PendingProposalStatus::Pending => pending_count += 1,
            PendingProposalStatus::Stale => stale_count += 1,
            PendingProposalStatus::Approved | PendingProposalStatus::Denied => {}
        }
    }

    PendingProposalsSnapshot { policy_epoch, posture_hash, pending_count, stale_count, counts_by_domain, items }
}
