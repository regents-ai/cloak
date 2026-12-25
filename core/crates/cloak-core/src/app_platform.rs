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
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::arkhai::{
    ArkhaiMcpContext, arkhai_mcp_tool_definitions, dispatch_arkhai_mcp_tool_with_context,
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
use crate::storage;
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
    let Some(bytes) = storage::read_bounded_regular_file_if_present(path, max_bytes, "journal")?
    else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Reusable owner-only (`0600`) atomic JSON journal with symlink rejection and bounded reads.
#[derive(Debug, Clone)]
pub struct OwnerOnlyJournal<T> {
    path: PathBuf,
    max_bytes: u64,
    _marker: PhantomData<fn() -> T>,
}

impl<T: Serialize + DeserializeOwned + Default> OwnerOnlyJournal<T> {
    pub fn new(path: PathBuf) -> Self {
        Self::with_max_bytes(path, DEFAULT_JOURNAL_MAX_BYTES)
    }

    pub fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self { path, max_bytes, _marker: PhantomData }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Pure read-only load: never creates directories or writes disk.
    pub fn load_read_only(&self) -> io::Result<T> {
        Ok(read_bounded_json(&self.path, self.max_bytes)?.unwrap_or_default())
    }

    fn write_locked(&self, value: &T) -> io::Result<()> {
        let encoded = serde_json::to_vec_pretty(value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if encoded.len() as u64 > self.max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("journal write exceeds {}-byte cap ({} bytes)", self.max_bytes, encoded.len()),
            ));
        }
        reject_symlink_path(&self.path)?;
        storage::write_owner_only_atomically(&self.path, &encoded)
    }

    /// Reads without creating directories or lock files when clean; acquires lock and persists
    /// atomically (`0600`) ONLY when `reconcile` reports `dirty == true`.
    pub fn read_or_reconcile(&self, mut reconcile: impl FnMut(&mut T) -> bool) -> io::Result<(T, bool)> {
        let mut preview: T = read_bounded_json(&self.path, self.max_bytes)?.unwrap_or_default();
        if !reconcile(&mut preview) {
            return Ok((preview, false));
        }
        reject_symlink_path(&self.path)?;
        if let Some(parent) = self.path.parent() {
            storage::make_owner_only_dir(parent)?;
        }
        storage::with_file_lock(&self.path, || {
            let mut value: T = read_bounded_json(&self.path, self.max_bytes)?.unwrap_or_default();
            let dirty = reconcile(&mut value);
            if dirty {
                self.write_locked(&value)?;
            }
            Ok((value, dirty))
        })
    }

    /// Atomically mutates and persists the journal under file lock with `0600` permissions.
    pub fn mutate<R>(&self, f: impl FnOnce(&mut T) -> io::Result<R>) -> io::Result<R> {
        let (_, out) = self.mutate_typed(|v| f(v).map(|r| (true, r)), |e| e, |e| e)?;
        Ok(out)
    }

    /// Atomically mutates the journal with a custom error type `E`, persisting only when
    /// `dirty == true`, and returns `(updated_state, output)`.
    pub fn mutate_typed<R, E>(
        &self,
        f: impl FnOnce(&mut T) -> Result<(bool, R), E>,
        map_symlink: impl Fn(io::Error) -> E,
        map_io: impl Fn(io::Error) -> E,
    ) -> Result<(T, R), E> {
        reject_symlink_path(&self.path).map_err(&map_symlink)?;
        if let Some(parent) = self.path.parent() {
            storage::make_owner_only_dir(parent).map_err(&map_io)?;
        }
        let mut inner_err: Option<E> = None;
        let res = storage::with_file_lock::<Option<(T, R)>, io::Error>(&self.path, || {
            let mut value: T = read_bounded_json(&self.path, self.max_bytes)?.unwrap_or_default();
            match f(&mut value) {
                Ok((dirty, out)) => {
                    if dirty {
                        self.write_locked(&value)?;
                    }
                    Ok(Some((value, out)))
                }
                Err(e) => {
                    inner_err = Some(e);
                    Ok(None)
                }
            }
        })
        .map_err(&map_io)?;
        if let Some(e) = inner_err {
            return Err(e);
        }
        res.ok_or_else(|| map_io(io::Error::other("journal mutation aborted")))
    }
}

/// Version-safe saved-record reconciliation (e.g. Yukon #26 saved receipts, Taskmarket/Arkhai records).
/// Prevents silent overwrites when an upstream row mutates after the owner pinned/saved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedRecordDrift {
    Unchanged,
    MutatedUpstream,
    RemovedUpstream,
}

pub fn reconcile_saved_record_digest(
    saved_digest: &str,
    live_digest: Option<&str>,
) -> SavedRecordDrift {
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
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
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
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    has_tor_socket: bool,
    transport: EgressTransport,
) -> EgressDecision {
    let allow = |use_tor: bool| EgressDecision {
        allowed: true,
        use_tor,
        code: if use_tor { "allowed_tor" } else { "allowed_direct" }.into(),
        reason: None,
    };
    let deny = |code: &str, msg: &str| EgressDecision {
        allowed: false,
        use_tor: false,
        code: code.into(),
        reason: Some(msg.into()),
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
            EgressTransport::P2pClearnetUdp => deny("tor_required", "Clearnet P2P/UDP transports are blocked under Anon only (Tor-only posture)."),
            EgressTransport::DirectPrivateCloudOnly => deny("profile_blocked", "This integration requires All modes (Private Cloud) and is disabled under Anon only."),
            EgressTransport::HttpsTorCapable | EgressTransport::TorOnionRequired if has_tor_socket => allow(true),
            EgressTransport::HttpsTorCapable | EgressTransport::TorOnionRequired => deny("tor_not_running", "Start Tor before connecting under Anon only."),
            EgressTransport::LocalOnly => allow(false),
        },
        SecurityProfile::PrivateCloud => match transport {
            EgressTransport::TorOnionRequired if has_tor_socket => allow(true),
            EgressTransport::TorOnionRequired => deny("tor_not_running", "This service requires an active Tor circuit."),
            EgressTransport::HttpsTorCapable if prefer_tor && has_tor_socket => allow(true),
            EgressTransport::HttpsTorCapable if prefer_tor => deny("tor_not_running", "Tor routing is enabled, but Tor is not running."),
            EgressTransport::HttpsTorCapable | EgressTransport::P2pClearnetUdp | EgressTransport::DirectPrivateCloudOnly | EgressTransport::LocalOnly => allow(false),
        },
    }
}

/// Evaluates egress policy and validates any Tor SOCKS proxy string when Tor routing is required.
pub fn evaluate_egress_policy_with_proxy(
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    transport: EgressTransport,
) -> EgressDecision {
    let valid_proxy = tor_socks_proxy
        .map(|raw| validate_tor_socks_proxy(true, Some(raw), "invalid_tor_proxy").is_ok())
        .unwrap_or(false);
    let decision = evaluate_egress_policy(profile, offline_enforced, prefer_tor, valid_proxy, transport);
    if !decision.allowed && decision.code == "tor_not_running" && tor_socks_proxy.is_some_and(|s| !s.trim().is_empty()) {
        return EgressDecision {
            allowed: false,
            use_tor: false,
            code: "invalid_tor_proxy".into(),
            reason: Some("Tor SOCKS proxy must be a loopback socks5/socks5h URL or safe unix socket path.".into()),
        };
    }
    decision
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
    text: &str,
    max_bytes: usize,
    private_terms: &[String],
    private_corpus: &[(String, String)],
) -> DisclosureGuardVerdict {
    let byte_len = text.len();
    let mut findings = Vec::new();
    if byte_len > max_bytes {
        findings.push(format!("Input exceeds {max_bytes}-byte limit ({byte_len} bytes)."));
        return DisclosureGuardVerdict {
            allowed: false,
            disclosure_blocked: true,
            byte_len,
            max_bytes,
            scrubbed_secret_count: 0,
            scrubbed_entity_count: 0,
            scrubbed_text: String::new(),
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
        if leak_scan.secret_count < scrubbed_secret_count {
            leak_scan.secret_count = scrubbed_secret_count;
        }
        let msg = format!(
            "Privacy Shield detected {scrubbed_secret_count} credential/secret pattern(s) — blocked automatically."
        );
        if !leak_scan.findings.iter().any(|f| f == &msg) {
            leak_scan.findings.push(msg);
        }
    }
    leak_scan.findings.truncate(MAX_GUARD_FINDINGS);
    findings.extend(leak_scan.findings.iter().cloned());
    if prompt_injection.flagged {
        findings.extend(prompt_injection.reasons.iter().cloned());
    }
    findings.truncate(MAX_GUARD_FINDINGS);
    let disclosure_blocked = !leak_scan.passed || scrubbed_secret_count > 0;
    let allowed = !disclosure_blocked && !prompt_injection.flagged;
    DisclosureGuardVerdict {
        allowed,
        disclosure_blocked,
        byte_len,
        max_bytes,
        scrubbed_secret_count,
        scrubbed_entity_count: scrub_res.entity_count,
        scrubbed_text: scrub_res.scrubbed,
        prompt_injection,
        leak_scan,
        findings,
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
pub fn compute_posture_hash(
    profile: SecurityProfile,
    offline_enforced: bool,
    policy_epoch: u64,
) -> String {
    sha256_prefixed_jcs(&json!({
        "offlineSessionEnforced": offline_enforced,
        "policyEpoch": policy_epoch,
        "securityProfile": profile,
    }))
    .unwrap_or_else(|_| format!("sha256:fallback-{policy_epoch}"))
}

/// Mints cryptographically chained Step A (`authorizesFunds: false`) and Step B (`authorizesFunds: true`) JCS digests.
pub fn mint_two_step_jcs_digests(
    domain: &str,
    action: &str,
    policy_epoch: u64,
    posture_hash: &str,
    plan_payload: &Value,
    funding_envelope: &Value,
) -> Result<TwoStepApprovalDigests, JcsError> {
    let step_a_digest = sha256_prefixed_jcs(&json!({
        "action": action,
        "authorizesFunds": false,
        "domain": domain,
        "plan": plan_payload,
        "policyEpoch": policy_epoch,
        "postureHash": posture_hash,
        "schema": "cloak.approval.step-a.v1",
    }))?;
    let step_b_digest = sha256_prefixed_jcs(&json!({
        "action": action,
        "authorizesFunds": true,
        "domain": domain,
        "funding": funding_envelope,
        "policyEpoch": policy_epoch,
        "postureHash": posture_hash,
        "schema": "cloak.approval.step-b.v1",
        "stepADigest": step_a_digest,
    }))?;
    Ok(TwoStepApprovalDigests {
        step_a_digest,
        step_b_digest,
        policy_epoch,
        posture_hash: posture_hash.to_string(),
    })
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
    "cloak_models_matrix",
    "cloak_sessions_import_scrub",
    "cloak_kv_cache_inspect",
    "cloak_speculative_check",
];
const LOCAL_AI_PROPOSE_TOOLS: &[&str] = &[
    "cloak_models_adopt_scan",
    "cloak_lora_plan_or_propose",
    "cloak_routines_manage",
];
const REGENTS_READ_TOOLS: &[&str] = &[
    "cloak_regents_describe",
    "cloak_regents_prepare",
    "cloak_regents_skill_check",
];
const MALIBU_READ_TOOLS: &[&str] = &[
    "cloak_malibu_describe",
    "cloak_malibu_host_status",
    "cloak_malibu_pool_status",
    "cloak_malibu_agent_route_plan",
];
const GRAY_READ_TOOLS: &[&str] = &[
    "cloak_gray_describe",
    "cloak_gray_catalog_status",
    "cloak_gray_validate_provider_endpoint",
    "cloak_gray_agent_route_plan",
];

const DOMAIN_REGISTRY: &[DomainMcpDescriptor] = &[
    DomainMcpDescriptor {
        domain_id: "taskmarket",
        display_name: "Taskmarket",
        sphere: "localWork",
        tab_id: "taskmarket",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_tm_"],
        read_tools: REMOTE_MCP_TASKMARKET_READ_TOOLS,
        propose_tools: REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS,
        corpus_tools: &[
            "cloak_tm_abstract_task",
            "cloak_tm_draft_task_request",
            "cloak_tm_stage_and_check",
        ],
        remote_safe: true,
        remote_propose_safe: true,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "science",
        display_name: "Bio & Molecule",
        sphere: "localWork",
        tab_id: "bio",
        posture_support: "localFirst",
        prefixes: &["cloak_bio_", "cloak_mol_", "cloak_science_"],
        read_tools: REMOTE_MCP_SCIENCE_READ_TOOLS,
        propose_tools: REMOTE_MCP_SCIENCE_PROPOSE_TOOLS,
        corpus_tools: &[
            "cloak_bio_research",
            "cloak_mol_stage_upload",
            "cloak_bio_stage_openlabs_post",
        ],
        remote_safe: true,
        remote_propose_safe: true,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "notebooks",
        display_name: "Notebooks",
        sphere: "local",
        tab_id: "notebooks",
        posture_support: "localFirst",
        prefixes: &["cloak_notebook_"],
        read_tools: REMOTE_MCP_NOTEBOOK_READ_TOOLS,
        propose_tools: REMOTE_MCP_NOTEBOOK_PROPOSE_TOOLS,
        corpus_tools: &["cloak_notebook_publish_proposal"],
        remote_safe: true,
        remote_propose_safe: true,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "local_ai",
        display_name: "Local AI",
        sphere: "local",
        tab_id: "models",
        posture_support: "localFirst",
        prefixes: &[
            "cloak_models_",
            "cloak_sessions_",
            "cloak_kv_cache_",
            "cloak_lora_",
            "cloak_speculative_",
            "cloak_routines_",
        ],
        read_tools: LOCAL_AI_READ_TOOLS,
        propose_tools: LOCAL_AI_PROPOSE_TOOLS,
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: false,
    },
    DomainMcpDescriptor {
        domain_id: "imd",
        display_name: "IMD Swarm",
        sphere: "localWork",
        tab_id: "imd",
        posture_support: "torSupported",
        prefixes: &["cloak_imd_"],
        read_tools: REMOTE_MCP_IMD_READ_TOOLS,
        propose_tools: REMOTE_MCP_IMD_PROPOSE_TOOLS,
        corpus_tools: &["cloak_imd_draft_request", "cloak_imd_propose_request"],
        remote_safe: true,
        remote_propose_safe: true,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "arkhai",
        display_name: "Arkhai SCM",
        sphere: "localWork",
        tab_id: "arkhai",
        posture_support: "torSupported",
        prefixes: &["cloak_arkhai_"],
        read_tools: REMOTE_MCP_ARKHAI_READ_TOOLS,
        propose_tools: REMOTE_MCP_ARKHAI_PROPOSE_TOOLS,
        corpus_tools: &["cloak_arkhai_compare_quotes", "cloak_arkhai_propose_deal"],
        remote_safe: true,
        remote_propose_safe: true,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "pearl",
        display_name: "Pearl Inference",
        sphere: "localWork",
        tab_id: "pearl",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_pearl_"],
        read_tools: PEARL_MCP_READ_TOOLS,
        propose_tools: &["cloak_pearl_propose_run"],
        corpus_tools: &[],
        remote_safe: true,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "regents",
        display_name: "Regents",
        sphere: "regents",
        tab_id: "gallery",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_regents_"],
        read_tools: REGENTS_READ_TOOLS,
        propose_tools: &[],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "malibu",
        display_name: "Malibu",
        sphere: "localWork",
        tab_id: "malibu",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_malibu_"],
        read_tools: MALIBU_READ_TOOLS,
        propose_tools: &[],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "gray",
        display_name: "MegaETH Gray.ai",
        sphere: "localWork",
        tab_id: "gray",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_gray_"],
        read_tools: GRAY_READ_TOOLS,
        propose_tools: &[],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "yukon",
        display_name: "Yukon",
        sphere: "localWork",
        tab_id: "yukon",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_yukon_"],
        read_tools: crate::yukon::YUKON_MCP_READ_TOOLS,
        propose_tools: crate::yukon::YUKON_MCP_PROPOSE_TOOLS,
        corpus_tools: &["cloak_yukon_propose_submission", "cloak_yukon_ledger"],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "agent_home",
        display_name: "Agent Home",
        sphere: "connectedApps",
        tab_id: "agentHome",
        posture_support: "localFirst",
        prefixes: &["cloak_pack_"],
        read_tools: &["cloak_pack_get", "cloak_pack_list_handoffs"],
        propose_tools: &["cloak_pack_rehearse_handoff"],
        corpus_tools: &[],
        remote_safe: true,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "poidh",
        display_name: "POIDH",
        sphere: "localWork",
        tab_id: "poidh",
        posture_support: "torSupported",
        prefixes: &["cloak_poidh_"],
        read_tools: REMOTE_MCP_POIDH_READ_TOOLS,
        propose_tools: crate::poidh::REMOTE_MCP_POIDH_PROPOSE_TOOLS,
        corpus_tools: &["cloak_poidh_preflight_proof", "cloak_poidh_propose_tx"],
        remote_safe: true,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "zama",
        display_name: "Zama Confidential Tokens",
        sphere: "privateFunds",
        tab_id: "zama",
        posture_support: "privateCloudOnly",
        prefixes: &[],
        read_tools: crate::zama::ZAMA_MCP_READ_TOOLS,
        propose_tools: crate::zama::ZAMA_MCP_PROPOSE_TOOLS,
        corpus_tools: &["cloak_zama_propose_payment"],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "monerium",
        display_name: "Monerium EURe / SEPA",
        sphere: "privateFunds",
        tab_id: "monerium",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_monerium_"],
        read_tools: crate::monerium::MONERIUM_MCP_READ_TOOLS,
        propose_tools: crate::monerium::MONERIUM_MCP_PROPOSE_TOOLS,
        corpus_tools: &["cloak_monerium_draft_sepa_order"],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "darkbloom",
        display_name: "Darkbloom",
        sphere: "localWork",
        tab_id: "darkbloom",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_darkbloom_"],
        read_tools: crate::darkbloom_mcp::DARKBLOOM_MCP_READ_TOOLS,
        propose_tools: crate::darkbloom_mcp::DARKBLOOM_MCP_PROPOSE_TOOLS,
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "model_swarm",
        display_name: "OpenFace Swarm",
        sphere: "local",
        tab_id: "swarm",
        posture_support: "localFirst",
        prefixes: &["cloak_swarm_"],
        read_tools: &[
            "cloak_swarm_search",
            "cloak_swarm_status",
            "cloak_swarm_inspect_sha256",
            "cloak_swarm_dedupe_scan",
        ],
        propose_tools: &[
            "cloak_swarm_propose_download",
            "cloak_swarm_export_hf_cache",
        ],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: false,
    },
    DomainMcpDescriptor {
        domain_id: "antseed",
        display_name: "Antseed",
        sphere: "localWork",
        tab_id: "antseed",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_antseed_"],
        read_tools: crate::antseed_mcp::ANTSEED_MCP_READ_TOOLS,
        propose_tools: crate::antseed_mcp::ANTSEED_MCP_PROPOSE_TOOLS,
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "visa",
        display_name: "Visa",
        sphere: "localWork",
        tab_id: "visa",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_visa_"],
        read_tools: crate::visa::VISA_MCP_READ_TOOLS,
        propose_tools: crate::visa::VISA_MCP_PROPOSE_TOOLS,
        corpus_tools: &[
            "cloak_visa_draft_save",
            "cloak_visa_review_draft",
            "cloak_visa_propose_submission",
        ],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "siwa",
        display_name: "SIWA Agent Identity",
        sphere: "connectedApps",
        tab_id: "agentHome",
        posture_support: "localAndCloud",
        prefixes: &["cloak_siwa_"],
        read_tools: &[
            "cloak_siwa_list_identities",
            "cloak_siwa_list_proposals",
            "cloak_siwa_audit_summary",
        ],
        propose_tools: &["cloak_siwa_propose_grant"],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: false,
    },
    DomainMcpDescriptor {
        domain_id: "blackthorn",
        display_name: "Arcium Blackthorn",
        sphere: "cloud",
        tab_id: "blackthorn",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_blackthorn_"],
        read_tools: crate::blackthorn::BLACKTHORN_MCP_READ_TOOLS,
        propose_tools: &[],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "gnosis_vpn",
        display_name: "Gnosis VPN (HOPR)",
        sphere: "privateFunds",
        tab_id: "gnosisVpn",
        posture_support: "privateCloudOnly",
        prefixes: &["cloak_gnosis_vpn_"],
        read_tools: crate::gnosis_vpn::GNOSIS_VPN_MCP_READ_TOOLS,
        propose_tools: crate::gnosis_vpn::GNOSIS_VPN_MCP_PROPOSE_TOOLS,
        corpus_tools: &["cloak_gnosis_vpn_propose_switch"],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: true,
    },
    DomainMcpDescriptor {
        domain_id: "wallet_signer",
        display_name: "Private Funds · Clear-Sign Wallet",
        sphere: "privateFunds",
        tab_id: "allowances",
        posture_support: "localAndCloud",
        prefixes: &["cloak_wallet_"],
        read_tools: &[],
        propose_tools: &["cloak_wallet_propose_tx"],
        corpus_tools: &[],
        remote_safe: false,
        remote_propose_safe: false,
        remote_private_cloud_only: false,
    },
];

pub fn domain_mcp_registry() -> &'static [DomainMcpDescriptor] {
    DOMAIN_REGISTRY
}

pub fn find_domain_for_tool(name: &str) -> Option<&'static DomainMcpDescriptor> {
    DOMAIN_REGISTRY.iter().find(|d| {
        d.read_tools.contains(&name)
            || d.propose_tools.contains(&name)
            || d.prefixes.iter().any(|p| name.starts_with(p))
    })
}

pub fn is_registered_remote_safe_tool(name: &str) -> bool {
    if REMOTE_MCP_CONTEXT_TOOLS.contains(&name) {
        return true;
    }
    DOMAIN_REGISTRY.iter().any(|d| {
        d.remote_safe
            && (d.read_tools.contains(&name)
                || (d.remote_propose_safe && d.propose_tools.contains(&name)))
    })
}

pub fn domain_needs_private_corpus(name: &str) -> bool {
    DOMAIN_REGISTRY.iter().any(|d| d.corpus_tools.contains(&name))
}

/// Returns every domain MCP tool definition once so `capabilities` and `tools/list` stay in 1:1 parity.
pub fn all_domain_mcp_tool_definitions() -> Vec<Value> {
    let mut out = taskmarket_mcp_tool_definitions();
    out.extend(imd_mcp_tool_definitions());
    out.extend(local_ai_mcp_tool_definitions());
    out.extend(science_mcp_tool_definitions());
    out.extend(notebook_mcp_tool_definitions());
    out.extend(arkhai_mcp_tool_definitions());
    out.extend(pearl_mcp_tool_definitions());
    out.extend(malibu_mcp_tool_definitions());
    out.extend(gray_mcp_tool_definitions());
    out.extend(crate::yukon::yukon_mcp_tool_definitions());
    out.extend(poidh_mcp_tool_definitions());
    out.extend(crate::zama::zama_mcp_tool_definitions());
    out.extend(crate::monerium::monerium_mcp_tool_definitions());
    out.extend(crate::gnosis_vpn::gnosis_vpn_mcp_tool_definitions());
    out.extend(crate::darkbloom_mcp::darkbloom_mcp_tool_definitions());
    out.extend(crate::antseed_mcp::antseed_mcp_tool_definitions());
    out.extend(crate::visa::visa_mcp_tool_definitions());
    out.extend(crate::blackthorn::blackthorn_mcp_tool_definitions());
    out.extend(crate::agent_home::agent_home_mcp_tool_definitions());
    out.extend(crate::siwa_identity::siwa_mcp_tool_definitions());
    out.extend(swarm_mcp_tool_definitions());
    out.extend(wallet_signer_mcp_tool_definitions());
    out
}

pub fn wallet_signer_mcp_tool_definitions() -> Vec<Value> {
    vec![mcp_tool_def(
        "cloak_wallet_propose_tx",
        concat!(
            "Queue an ERC-7730 Clear-Sign wallet proposal (ERC-20 revoke, Gnosis Safe v1.4.1 execTransaction, ",
            "or EVM call) into Cloak Agent Home -> Wallet Review for owner biometric approval. ",
            "Never accesses private keys or broadcasts autonomously."
        ),
        json!({
            "kind": {"type": "string", "enum": ["erc20_revoke", "safe_exec", "evm_call"]},
            "chainId": {"type": "integer", "minimum": 1},
            "targetAddress": {"type": "string"},
            "spenderAddress": {"type": "string"},
            "safeAddress": {"type": "string"},
            "safeNonce": {"type": "integer", "minimum": 0},
            "safeOperation": {"type": "integer", "enum": [0, 1]},
            "valueWei": {"type": "string"},
            "calldataHex": {"type": "string"},
            "tokenSymbol": {"type": "string"},
            "tokenDecimals": {"type": "integer", "minimum": 0, "maximum": 18},
            "summary": {"type": "string"},
            "idempotencyKey": {"type": "string"}
        }),
        &["kind", "targetAddress"],
        false,
    )]
}

pub fn swarm_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_swarm_search",
            "Search the locally cached, Ed25519-witness-verified OpenFace model catalog using SQLite FTS5 (zero network egress).",
            json!({
                "query": { "type": "string", "description": "Search keywords (model family, org, quant, task)." },
                "category": { "type": "string", "enum": ["all", "chat", "coding", "vision", "audio", "embeddings", "image", "dataset"] },
                "sortBy": { "type": "string", "enum": ["recommended", "most_seeded", "endangered", "smallest", "newest"] },
                "maxSizeBytes": { "type": "integer", "minimum": 1 },
                "safeOnly": { "type": "boolean" },
                "officialOnly": { "type": "boolean" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_swarm_status",
            concat!(
                "Read-only status of Cloak OpenFace & ModelTorrent Swarm: ",
                "verified local bundles, active transfers, seeding policy preset, and sandbox posture."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_swarm_inspect_sha256",
            "Offline reverse SHA-256 provenance lookup against the verified OpenFace catalog snapshot (zero network egress).",
            json!({
                "sha256": { "type": "string", "description": "64-character lowercase hex SHA-256 digest of a local weight file." }
            }),
            &["sha256"],
            true,
        ),
        mcp_tool_def(
            "cloak_swarm_propose_download",
            concat!(
                "Create a pending owner-review proposal in Cloak's Proposals inbox to download ",
                "a verified OpenFace model or quant (never downloads without owner approval)."
            ),
            json!({
                "repoId": { "type": "string", "description": "OpenFace repository org/name (e.g. Qwen/Qwen3-8B-GGUF)." },
                "infohashV2": { "type": "string", "description": "Optional 64-hex BEP-52 infohash_v2 pin." },
                "includePatterns": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional selective quant patterns (e.g. [\"*Q4_K_M*.gguf\"])."
                },
                "rationale": { "type": "string", "description": "Short reason shown to the owner in Cloak's Proposals inbox." }
            }),
            &["repoId"],
            true,
        ),
        mcp_tool_def(
            "cloak_swarm_export_hf_cache",
            concat!(
                "Export an already-committed, SHA-256-verified Cloak Swarm bundle ",
                "into the standard Hugging Face Hub cache using Copy-on-Write clones."
            ),
            json!({
                "installId": { "type": "string", "description": "Committed installId from cloak_swarm_status." },
                "preserveExistingRef": { "type": "boolean" }
            }),
            &["installId"],
            true,
        ),
        mcp_tool_def(
            "cloak_swarm_dedupe_scan",
            concat!(
                "Dry-run scan of opt-in local AI model caches (Hugging Face, Ollama, LM Studio, ",
                "llama.cpp, ComfyUI) to report byte-identical duplicate weights and reclaimable GB (never mutates files)."
            ),
            json!({
                "dirs": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional directory overrides; omits to scan standard AI cache roots."
                }
            }),
            &[],
            true,
        ),
    ]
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
    vec![
        mcp_tool_def(
            "cloak_malibu_describe",
            "Describe Malibu Apple Silicon host/client posture, honest weight-hash vs compute-integrity disclosures, and live egress allowance (read-only; cannot alter Security Profile).",
            json!({ "note": { "type": "string", "description": "Optional caller note checked through Cloak's untrusted-text & secret guard." } }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_malibu_host_status",
            "Read-only local Malibu host inspection (CLI/LaunchAgent presence and owner-only journal summary; never returns secrets or executes shell commands).",
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_malibu_pool_status",
            concat!(
                "Read-only Malibu pool capacity, model catalog, and honest disclosures ",
                "from Cloak's local cache plus cross-OS platform boundaries."
            ),
            json!({ "model": { "type": "string", "description": "Optional model ID filter." } }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_malibu_agent_route_plan",
            concat!(
                "Build a secret-free Cloak Incognito (127.0.0.1:8742) coding-agent routing ",
                "plan targeting Malibu with Privacy Shield active."
            ),
            json!({
                "model": { "type": "string", "description": "Optional Malibu model ID." },
                "harness": { "type": "string", "description": "Optional harness filter (codex, cline, cursor, openai)." },
                "doorPort": { "type": "integer", "description": "Optional local Cloak Incognito port (default 8742)." }
            }),
            &[],
            true,
        ),
    ]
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

fn guard_malibu_mcp_text(raw: &str) -> Result<(), (u16, &'static str, String)> {
    if raw.contains("MAL1-") || raw.contains("mp_") {
        return Err((
            400,
            "disclosure_guard_blocked",
            "Malibu credentials (MAL1- / mp_) are blocked from MCP tool inputs.".into(),
        ));
    }
    let verdict = guard_untrusted_text(raw, DEFAULT_GUARD_MAX_BYTES, &[], &[]);
    if !verdict.allowed {
        return Err((
            400,
            "disclosure_guard_blocked",
            verdict
                .findings
                .first()
                .cloned()
                .unwrap_or_else(|| "Input blocked by Cloak disclosure guard.".into()),
        ));
    }
    Ok(())
}

fn dispatch_malibu_mcp_tool(
    data_dir: &Path,
    home_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let egress = evaluate_egress_policy(
        eff_profile,
        ctx.offline_session_enforced,
        false,
        false,
        EgressTransport::DirectPrivateCloudOnly,
    );
    match name {
        "cloak_malibu_describe" => {
            let note_checked = if let Some(raw) = args.get("note").and_then(Value::as_str) {
                guard_malibu_mcp_text(raw)?;
                true
            } else {
                false
            };
            Ok(json!({
                "domain": "malibu",
                "postureSupport": "privateCloudOnly",
                "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": egress,
                "apiBase": "https://api.malibu.tech/v1",
                "defaultModel": "glm-5.3-flash-uncensored",
                "disclosures": {
                    "creditsNotice": "USDC earnings are recorded per served work on Base Mainnet (chain 8453) with payouts gated by coordinator beta flag; MALIBU beta points have no withdrawals yet and no ROI claims.",
                    "usdcEarningsNotice": "USDC earnings are recorded per served work on Base Mainnet (chain 8453); payouts remain gated by coordinator beta flag (payoutsEnabled).",
                    "malibuPointsNotice": "MALIBU beta points track Provisional/Trusted tier progress; held points are not released and have no withdrawals yet. No ROI or $/time claims.",
                    "plaintextBoundary": "Serving Apple Silicon hosts see request plaintext; Cloak Privacy Shield scrubs PII/secrets before prompts leave your Mac.",
                    "verificationBoundary": "Weight hashes are verified (all_verified), which is NOT cryptographic compute-integrity proof or hardware TEE attestation.",
                    "appAttestBoundary": "macOS 27+ Apple App Attest binds to Malibu.app's bundle ID; Cloak never forges another app's attestation."
                },
                "noteChecked": note_checked,
            }))
        }
        "cloak_malibu_host_status" => {
            let journal_path = data_dir.join("malibu").join("journal.json");
            let journal = OwnerOnlyJournal::<MalibuHostJournal>::new(journal_path)
                .load_read_only()
                .map_err(|e| (500, "malibu_journal_error", e.to_string()))?;
            let home_cli_candidates = [
                home_dir.join("macprovider/macprovider-cli"),
                home_dir.join(".local/bin/macprovider-cli"),
                home_dir.join(".local/bin/malibu-cli"),
            ];
            let system_cli_candidates = [
                PathBuf::from("/Applications/Malibu.app/Contents/MacOS/macprovider-cli"),
                PathBuf::from("/opt/homebrew/bin/malibu-cli"),
                PathBuf::from("/usr/local/bin/malibu-cli"),
            ];
            let plist_path = home_dir.join("Library/LaunchAgents/live.malibu.provider.plist");
            let config_path = home_dir.join(".config/macprovider/config.yaml");
            let manifest_path =
                home_dir.join("Library/Application Support/macprovider/install_manifest.json");
            let safe_exists = |p: &Path| {
                reject_symlink_path(p).is_ok()
                    && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
            };
            let home_cli_present = home_cli_candidates.iter().any(|p| safe_exists(p));
            let cli_present =
                home_cli_present || system_cli_candidates.iter().any(|p| safe_exists(p));
            let pending_proposals = journal
                .proposals
                .iter()
                .filter(|p| p.status == "pending")
                .count();
            Ok(json!({
                "domain": "malibu",
                "postureSupport": "privateCloudOnly",
                "egress": egress,
                "localHost": {
                    "cliBinaryPresent": cli_present,
                    "homeCliBinaryPresent": home_cli_present,
                    "launchAgentPresent": safe_exists(&plist_path),
                    "configPresent": safe_exists(&config_path),
                    "installManifestPresent": safe_exists(&manifest_path),
                    "lastCliVersion": journal.last_cli_version,
                    "lastPoolStatus": journal.last_pool_status,
                    "lastObservedAt": journal.last_observed_at,
                },
                "pendingProposalCount": pending_proposals,
            }))
        }
        "cloak_malibu_pool_status" => {
            if let Some(raw) = args.get("model").and_then(Value::as_str) {
                guard_malibu_mcp_text(raw)?;
            }
            let cached = crate::malibu::load_cached_malibu_pool_snapshot(data_dir);
            let filter = args
                .get("model")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let filtered_models = cached.as_ref().map(|snap| {
                snap.models
                    .iter()
                    .filter(|m| {
                        filter.as_ref().is_none_or(|f| {
                            m.id.to_ascii_lowercase().contains(f)
                                || m.status_id
                                    .as_deref()
                                    .is_some_and(|s| s.to_ascii_lowercase().contains(f))
                                || m.aliases.iter().any(|a| a.to_ascii_lowercase().contains(f))
                        })
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            });
            Ok(json!({
                "domain": "malibu",
                "postureSupport": "privateCloudOnly",
                "egress": egress,
                "clientPlatforms": ["macos", "windows", "linux"],
                "hostingPlatforms": ["macos-apple-silicon"],
                "endpoints": {
                    "status": crate::malibu::MALIBU_STATUS_URL,
                    "stats": crate::malibu::MALIBU_MODEL_STATS_URL,
                    "models": crate::malibu::MALIBU_MODELS_URL,
                },
                "cachedSnapshotPresent": cached.is_some(),
                "fetchedAt": cached.as_ref().map(|s| s.fetched_at.clone()),
                "pool": cached.as_ref().map(|s| s.pool.clone()),
                "models": filtered_models.unwrap_or_default(),
                "disclosures": cached
                    .as_ref()
                    .map(|s| s.disclosures.clone())
                    .unwrap_or_default(),
            }))
        }
        "cloak_malibu_agent_route_plan" => {
            for field in ["model", "harness"] {
                if let Some(raw) = args.get(field).and_then(Value::as_str) {
                    guard_malibu_mcp_text(raw)?;
                }
            }
            let port = args
                .get("doorPort")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p >= 1024)
                .unwrap_or(8742);
            let via_tor = ctx.require_tor.unwrap_or(false);
            let tor_running = ctx.tor_socks_port.is_some()
                || ctx
                    .tor_socks_unix_path
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
            let plan = crate::malibu::build_malibu_agent_route_plan(
                crate::malibu::MalibuRoutePlanInput {
                    door_port: port,
                    model_id: args.get("model").and_then(Value::as_str),
                    profile: eff_profile,
                    offline_session_enforced: ctx.offline_session_enforced,
                    via_tor,
                    tor_running,
                    privacy_shield_enabled: None,
                    api_key_configured: None,
                    harness_filter: args.get("harness").and_then(Value::as_str),
                },
            );
            Ok(json!({
                "domain": "malibu",
                "postureSupport": "privateCloudOnly",
                "egress": egress,
                "plan": plan,
            }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Malibu MCP tool '{name}'."))),
    }
}

pub fn gray_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_gray_describe",
            concat!(
                "Describe MegaETH Gray.ai Cloud & Work posture, Intel TDX gateway vs serving-host ",
                "trust boundary, MegaETH chain 4326 USDm/gCREDIT settlement, and Direct API vs BYOC economics (read-only)."
            ),
            json!({
                "note": {
                    "type": "string",
                    "description": "Optional note checked by Cloak's secret & untrusted-text guard."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_gray_catalog_status",
            concat!(
                "Read-only snapshot of cached MegaETH Gray.ai live catalog models, protocols, ",
                "provider counts, buyer/supplier pricing, and active incidents (never writes disk or triggers network)."
            ),
            json!({
                "query": {
                    "type": "string",
                    "description": "Optional substring filter over model IDs or protocols."
                },
                "refHex": {
                    "type": "string",
                    "description": "Optional 64-hex provider_ref or supplier_ref to inspect your own live routes."
                }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_gray_validate_provider_endpoint",
            concat!(
                "Validate a Direct API endpoint offline against Gray Inference API Standard v2.9 ",
                "(Clauses 1.1–1.8, 3.1–3.2, 7.1, 8.x, 9.1–9.4, AWS Bedrock ARN/region rules). Never pass raw API keys."
            ),
            json!({
                "baseUrl": {
                    "type": "string",
                    "description": "Public HTTPS base URL (port 443) or AWS Bedrock application inference profile ARN."
                },
                "protocol": {
                    "type": "string",
                    "description": concat!(
                        "Protocol: open_ai_chat, open_ai_responses, anthropic_messages, gemini, ",
                        "aws_bedrock, open_ai_videos, embeddings, images, speech, transcriptions, translations, rerank."
                    )
                },
                "authHeader": {
                    "type": "string",
                    "description": "Header: authorization, x-api-key, or x-goog-api-key."
                },
                "customModelPath": {
                    "type": "string",
                    "description": "Optional fixed request path under the base URL path."
                },
                "bedrockProfileArn": {
                    "type": "string",
                    "description": "Optional AWS Bedrock inference profile ARN for region check."
                }
            }),
            &["baseUrl"],
            true,
        ),
        mcp_tool_def(
            "cloak_gray_agent_route_plan",
            concat!(
                "Generate secret-free Cloak Incognito (127.0.0.1:8742) + x-gray-routing coding-agent ",
                "recipes and gray-lane-verify commands for MegaETH Gray.ai (never exposes gray_key_... secrets)."
            ),
            json!({
                "model": {
                    "type": "string",
                    "description": "Optional <vendor>/<model> ID (defaults to deepseek/deepseek-v4.1-flash)."
                },
                "mode": {
                    "type": "string",
                    "description": "Optional routing mode: standard, interactive, autonomous, flex."
                },
                "trustedHosts": {
                    "type": "boolean",
                    "description": "Pin TLS-verified official vendors & AWS Bedrock (default true)."
                },
                "pinRef": {
                    "type": "string",
                    "description": "Optional 64-hex provider_ref or supplier_ref."
                },
                "harness": {
                    "type": "string",
                    "description": "Optional filter: cloak-incognito, claude-code, codex, verify-receipt."
                }
            }),
            &[],
            true,
        ),
    ]
}

fn dispatch_gray_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let egress = evaluate_egress_policy(
        eff_profile,
        ctx.offline_session_enforced,
        false,
        false,
        EgressTransport::DirectPrivateCloudOnly,
    );
    let serialized = serde_json::to_string(args).unwrap_or_default();
    if crate::gray::contains_gray_secret(&serialized) {
        return Err((
            400,
            "disclosure_guard_blocked",
            "Gray / Bedrock credentials (gray_key_ / GSC- / bedrock-api-key-) are blocked from MCP tool inputs.".into(),
        ));
    }
    match name {
        "cloak_gray_describe" => {
            if let Some(raw) = args.get("note").and_then(Value::as_str) {
                let v = guard_untrusted_text(raw, DEFAULT_GUARD_MAX_BYTES, &[], &[]);
                if !v.allowed {
                    return Err((
                        400,
                        "disclosure_guard_blocked",
                        v.findings
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "Input blocked by Cloak disclosure guard.".into()),
                    ));
                }
            }
            Ok(json!({
                "domain": "gray",
                "displayName": "MegaETH Gray.ai",
                "postureSupport": "privateCloudOnly",
                "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": egress,
                "apiBase": crate::gray::GRAY_API_BASE,
                "defaultModel": crate::gray::GRAY_DEFAULT_MODEL,
                "megaethChainId": crate::gray::GRAY_MEGAETH_CHAIN_ID,
                "usdmTokenAddress": crate::gray::GRAY_MEGAETH_USDM_ADDRESS,
                "gcreditContract": crate::gray::GRAY_GCREDIT_CONTRACT,
                "disclosures": crate::gray::GrayDisclosureFacts::default(),
            }))
        }
        "cloak_gray_catalog_status" => {
            let cached = crate::gray::load_cached_gray_catalog_snapshot(data_dir);
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let ref_hex = args.get("refHex").and_then(Value::as_str);
            let (models, incidents, matched_routes, fetched_at) = match cached {
                Some(snap) => {
                    let matched = match ref_hex {
                        Some(r) if !r.trim().is_empty() => {
                            Some(crate::gray::find_routes_for_ref(&snap, r).map_err(|e| {
                                (400, "invalid_gray_ref", e)
                            })?)
                        }
                        _ => None,
                    };
                    let filtered: Vec<_> = snap
                        .models
                        .into_iter()
                        .filter(|m| {
                            query.as_ref().is_none_or(|q| {
                                m.id.to_ascii_lowercase().contains(q)
                                    || m.display_name.to_ascii_lowercase().contains(q)
                                    || m.protocols.iter().any(|p| p.to_ascii_lowercase().contains(q))
                            })
                        })
                        .take(40)
                        .collect();
                    (filtered, snap.incidents, matched, Some(snap.fetched_at))
                }
                None => (Vec::new(), Vec::new(), None, None),
            };
            Ok(json!({
                "domain": "gray",
                "cached": fetched_at.is_some(),
                "fetchedAt": fetched_at,
                "egress": egress,
                "modelCount": models.len(),
                "models": models,
                "incidents": incidents,
                "matchedSelfRoutes": matched_routes,
            }))
        }
        "cloak_gray_validate_provider_endpoint" => {
            let base_url = args
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let protocol = args
                .get("protocol")
                .and_then(Value::as_str)
                .map(crate::gray::GrayProviderProtocol::parse)
                .unwrap_or_default();
            let auth_header = args
                .get("authHeader")
                .and_then(Value::as_str)
                .map(crate::gray::GrayProviderAuthHeader::parse)
                .unwrap_or_default();
            let report = crate::gray::validate_gray_provider_endpoint(
                &crate::gray::GrayEndpointValidationInput {
                    base_url,
                    protocol,
                    auth_header,
                    custom_model_path: args
                        .get("customModelPath")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    bedrock_profile_arn: args
                        .get("bedrockProfileArn")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                },
            );
            Ok(json!({
                "domain": "gray",
                "standardVersion": "2.9",
                "report": report,
            }))
        }
        "cloak_gray_agent_route_plan" => {
            let mut routing = crate::gray::GrayRoutingHeaderConfig {
                mode: args
                    .get("mode")
                    .and_then(Value::as_str)
                    .map(crate::gray::GrayRoutingMode::parse)
                    .unwrap_or_default(),
                trusted_hosts: args
                    .get("trustedHosts")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                ..Default::default()
            };
            if let Some(pin) = args
                .get("pinRef")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !crate::gray::is_valid_gray_ref_hex(pin) {
                    return Err((
                        400,
                        "invalid_gray_ref",
                        "pinRef must be exactly 64 hex characters.".into(),
                    ));
                }
                routing.only_refs.push(pin.to_ascii_lowercase());
                routing.allow_fallbacks = false;
            }
            let plan = crate::gray::build_gray_agent_route_plan(crate::gray::GrayRoutePlanInput {
                door_port: crate::state::DEFAULT_DOOR_PORT,
                model_id: args.get("model").and_then(Value::as_str),
                routing,
                profile: eff_profile,
                offline_session_enforced: ctx.offline_session_enforced,
                via_tor: ctx.require_tor.unwrap_or(false),
                tor_running: ctx.tor_socks_port.is_some()
                    || ctx
                        .tor_socks_unix_path
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty()),
                privacy_shield_enabled: None,
                api_key_configured: false,
                harness_filter: args.get("harness").and_then(Value::as_str),
            });
            Ok(json!({
                "domain": "gray",
                "plan": plan,
            }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Gray MCP tool '{name}'."))),
    }
}

pub fn domain_catalog_json() -> Value {
    json!({
        "domains": DOMAIN_REGISTRY.iter().map(|d| json!({
            "domainId": d.domain_id,
            "displayName": d.display_name,
            "sphere": d.sphere,
            "tabId": d.tab_id,
            "postureSupport": d.posture_support,
            "toolCount": d.read_tools.len() + d.propose_tools.len(),
            "readToolCount": d.read_tools.len(),
            "proposeToolCount": d.propose_tools.len(),
            "remoteSafe": d.remote_safe,
            "remoteProposeSafe": d.remote_propose_safe,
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
    name: &str,
    is_remote: bool,
    security_profile: Option<SecurityProfile>,
    offline_session_enforced: bool,
) -> Result<&'static DomainMcpDescriptor, (u16, &'static str, String)> {
    let desc = find_domain_for_tool(name)
        .ok_or_else(|| (404, "unknown_tool", format!("Unknown domain MCP tool '{name}'.")))?;
    if is_remote {
        if !desc.remote_safe || !is_registered_remote_safe_tool(name) {
            return Err((
                403,
                "remote_mcp_tool_forbidden",
                format!("Tool '{name}' is not permitted over Remote MCP Bridge."),
            ));
        }
        if desc.remote_private_cloud_only
            && (offline_session_enforced || security_profile != Some(SecurityProfile::PrivateCloud))
        {
            return Err((
                403,
                "network_gate_blocked",
                "Remote MCP domain tools require All modes (PrivateCloud) with Offline Session off.".into(),
            ));
        }
    }
    Ok(desc)
}

/// Dispatches synchronous domain MCP tools (`science`, `notebooks`, `local_ai`, `regents`)
/// with uniform fail-closed remote posture enforcement.
pub fn dispatch_domain_mcp_tool_sync(
    data_dir: &Path,
    home_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let desc = validate_remote_domain_mcp_call(
        name,
        ctx.is_remote,
        ctx.security_profile,
        ctx.offline_session_enforced,
    )?;
    match desc.domain_id {
        "science" => {
            let sctx = ScienceMcpContext {
                caller_label: ctx.caller_label.clone(),
                is_remote: ctx.is_remote,
                security_profile: ctx.security_profile,
                offline_session_enforced: Some(ctx.offline_session_enforced),
                require_tor: ctx.require_tor,
                tor_socks_port: ctx.tor_socks_port,
                tor_socks_unix_path: ctx.tor_socks_unix_path.clone(),
                private_terms: ctx.private_terms.clone(),
                private_corpus: ctx.private_corpus.clone(),
            };
            dispatch_science_mcp_tool_with_context(data_dir, name, args, &sctx)
        }
        "notebooks" => {
            let nctx = NotebookMcpContext {
                caller_label: ctx.caller_label.clone(),
                is_remote: ctx.is_remote,
                security_profile: ctx.security_profile,
                offline_session_enforced: Some(ctx.offline_session_enforced),
                private_terms: ctx.private_terms.clone(),
                private_corpus: ctx.private_corpus.clone(),
            };
            dispatch_notebook_mcp_tool_with_context(data_dir, name, args, &nctx)
        }
        "arkhai" => {
            let actx = ArkhaiMcpContext {
                caller_label: ctx.caller_label.clone(),
                is_remote: ctx.is_remote,
                security_profile: ctx.security_profile,
                offline_session_enforced: Some(ctx.offline_session_enforced),
                has_tor_socket: ctx.tor_socks_port.is_some()
                    || ctx.tor_socks_unix_path.as_deref().is_some_and(|s| !s.trim().is_empty()),
                private_terms: ctx.private_terms.clone(),
                private_corpus: ctx.private_corpus.clone(),
            };
            dispatch_arkhai_mcp_tool_with_context(data_dir, name, args, &actx)
        }
        "local_ai" | "regents" => {
            let eff_profile = if ctx.offline_session_enforced || desc.domain_id == "regents" {
                SecurityProfile::LocalOnly
            } else {
                ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly)
            };
            dispatch_local_ai_mcp_tool(data_dir, home_dir, name, args, eff_profile)
                .map_err(|msg| (400, "local_ai_mcp_error", msg))
        }
        "malibu" => dispatch_malibu_mcp_tool(data_dir, home_dir, name, args, ctx),
        "gray" => dispatch_gray_mcp_tool(data_dir, name, args, ctx),
        "antseed" => crate::antseed_mcp::dispatch_antseed_mcp_tool(data_dir, name, args, ctx),
        "visa" => crate::visa::dispatch_visa_mcp_tool(data_dir, name, args, ctx),
        "yukon" => crate::yukon::dispatch_yukon_mcp_tool(data_dir, home_dir, name, args, ctx),
        "zama" => crate::zama::dispatch_zama_mcp_tool(data_dir, name, args, ctx),
        "monerium" => crate::monerium::dispatch_monerium_mcp_tool(data_dir, name, args, ctx),
        "gnosis_vpn" => crate::gnosis_vpn::dispatch_gnosis_vpn_mcp_tool(data_dir, name, args, ctx),
        "darkbloom" => crate::darkbloom_mcp::dispatch_darkbloom_mcp_tool(data_dir, home_dir, name, args, ctx),
        "agent_home" => {
            let actx = crate::agent_home::AgentHomeMcpContext {
                principal_id: None,
                caller_label: ctx.caller_label.clone().unwrap_or_else(|| "Connected Agent".into()),
                harness_id: None,
                is_remote: ctx.is_remote,
                security_profile: ctx.security_profile,
                offline_session_enforced: ctx.offline_session_enforced,
            };
            crate::agent_home::dispatch_agent_home_mcp_tool(data_dir, name, args, &actx)
                .map_err(|e| (e.http_status(), e.code(), e.to_string()))
        }
        "siwa" => crate::siwa_identity::dispatch_siwa_mcp_tool(data_dir, name, args),
        "wallet_signer" => dispatch_wallet_signer_mcp_tool(data_dir, name, args, ctx),
        other => Err((
            400,
            "async_domain_required",
            format!("Domain '{other}' must be dispatched through the async MCP path."),
        )),
    }
}

fn is_valid_nonzero_evm_hex(raw: &str) -> bool {
    let Some(hex) = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X")) else {
        return false;
    };
    hex.len() == 40
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
        && !hex.bytes().all(|b| b == b'0')
}

fn dispatch_wallet_signer_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    const PINNED_MULTISEND_CALL_ONLY_V141: &str = "0x9641d764fc13c8B624c04430C7356C1C7C8102e2";
    if name != "cloak_wallet_propose_tx" {
        return Err((404, "unknown_tool", format!("Unknown wallet MCP tool '{name}'.")));
    }
    let bad = |code: &'static str, msg: &str| (400u16, code, msg.to_owned());
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim);
    let kind = str_arg("kind").unwrap_or("");
    if !matches!(kind, "erc20_revoke" | "safe_exec" | "evm_call") {
        return Err(bad("invalid_kind", "kind must be erc20_revoke, safe_exec, or evm_call."));
    }
    let chain_id = args.get("chainId").and_then(Value::as_u64).unwrap_or(1);
    if chain_id == 0 {
        return Err(bad("invalid_chain_id", "chainId must be >= 1."));
    }
    let target = str_arg("targetAddress").unwrap_or("");
    if !is_valid_nonzero_evm_hex(target) {
        return Err(bad("invalid_target", "targetAddress must be a valid non-zero 0x EVM address."));
    }
    let spender = str_arg("spenderAddress");
    if kind == "erc20_revoke" && !spender.is_some_and(is_valid_nonzero_evm_hex) {
        return Err(bad("invalid_spender", "erc20_revoke requires a non-zero spenderAddress."));
    }
    let safe_addr = str_arg("safeAddress");
    let safe_op = args.get("safeOperation").and_then(Value::as_u64).unwrap_or(0);
    if kind == "safe_exec" {
        if !safe_addr.is_some_and(is_valid_nonzero_evm_hex) {
            return Err(bad("invalid_safe", "safe_exec requires a non-zero safeAddress."));
        }
        if safe_op > 1 {
            return Err(bad("invalid_safe_op", "safeOperation must be 0 (CALL) or 1 (MultiSendCallOnly)."));
        }
        if safe_op == 1 && !target.eq_ignore_ascii_case(PINNED_MULTISEND_CALL_ONLY_V141) {
            return Err(bad(
                "delegatecall_blocked",
                "Safe DELEGATECALL is blocked except to pinned MultiSendCallOnly v1.4.1.",
            ));
        }
    }
    let value_wei = str_arg("valueWei").unwrap_or("0");
    if value_wei.is_empty() || value_wei.len() > 78 || !value_wei.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("invalid_value", "valueWei must be a canonical non-negative base-10 integer string."));
    }
    let calldata = str_arg("calldataHex").unwrap_or("0x");
    let cd_hex = calldata
        .strip_prefix("0x")
        .or_else(|| calldata.strip_prefix("0X"))
        .ok_or_else(|| bad("invalid_calldata", "calldataHex must start with 0x."))?;
    if cd_hex.len() > 32_768 || cd_hex.len() % 2 != 0 || !cd_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("invalid_calldata", "calldataHex must be valid even-length hex <= 16 KiB."));
    }

    let wallet_dir = data_dir.join("wallet");
    storage::reject_symlink_path(&wallet_dir).map_err(|e| bad("symlink_blocked", &e.to_string()))?;
    let path = wallet_dir.join("agent-proposals.json");
    storage::reject_symlink_path(&path).map_err(|e| bad("symlink_blocked", &e.to_string()))?;

    let mut rows: Vec<Value> = read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES)
        .ok()
        .flatten()
        .unwrap_or_default();

    let proposal_id = format!("mcp-wallet-{}", uuid::Uuid::new_v4().simple());
    let caller_label = ctx
        .caller_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Connected Agent");
    let caller_id = format!("mcp.app.{}", caller_label.to_ascii_lowercase());
    let idem = str_arg("idempotencyKey")
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| proposal_id.clone());
    if let Some(existing) = rows.iter().find(|r| {
        r.get("callerId").and_then(Value::as_str) == Some(caller_id.as_str())
            && r.get("idempotencyKey").and_then(Value::as_str) == Some(idem.as_str())
    }) {
        let existing_id = existing.get("proposalId").and_then(Value::as_str).unwrap_or(&proposal_id);
        return Ok(json!({
            "queued": true,
            "deduplicated": true,
            "proposalId": existing_id,
            "requiresOwnerReview": true,
        }));
    }

    let record = json!({
        "proposalId": proposal_id,
        "status": "pending",
        "callerId": caller_id,
        "callerLabel": caller_label,
        "idempotencyKey": idem,
        "kind": kind,
        "chainId": chain_id,
        "targetAddress": target,
        "spenderAddress": spender,
        "safeAddress": safe_addr,
        "safeNonce": args.get("safeNonce").and_then(Value::as_u64).unwrap_or(0),
        "safeOperation": safe_op,
        "valueWei": value_wei,
        "calldataHex": calldata,
        "tokenSymbol": str_arg("tokenSymbol").map(|s| s.chars().take(24).collect::<String>()),
        "tokenDecimals": args.get("tokenDecimals").and_then(Value::as_u64).map(|d| d.min(18)),
        "summary": str_arg("summary").map(|s| s.chars().take(240).collect::<String>()),
        "createdAt": Utc::now().to_rfc3339(),
    });
    rows.push(record);
    if rows.len() > 64 {
        let drop_n = rows.len() - 64;
        rows.drain(0..drop_n);
    }
    let bytes = serde_json::to_vec_pretty(&rows)
        .map_err(|e| (500u16, "encode_failed", e.to_string()))?;
    storage::write_owner_only_atomically(&path, &bytes)
        .map_err(|e| (500u16, "write_failed", e.to_string()))?;
    Ok(json!({
        "queued": true,
        "proposalId": proposal_id,
        "requiresOwnerReview": true,
        "note": concat!(
            "Queued in Cloak Agent Home -> Wallet Review. Private keys are never accessible ",
            "to agents; the owner must review ERC-7730 effects and verify with OS biometrics before signing."
        )
    }))
}

/// Read-only list of pending agent wallet proposals queued via `cloak_wallet_propose_tx`.
pub fn list_wallet_agent_proposals(data_dir: &Path) -> Vec<Value> {
    let path = data_dir.join("wallet").join("agent-proposals.json");
    let Some(rows) = load_proposal_json::<Vec<Value>>(&path) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter(|r| r.get("status").and_then(Value::as_str).unwrap_or("pending") == "pending")
        .collect()
}

/// Updates a queued agent wallet proposal's status (`dismissed` or `executed`) atomically (`0600`).
pub fn update_wallet_agent_proposal_status(
    data_dir: &Path,
    proposal_id: &str,
    new_status: &str,
) -> Result<bool, String> {
    let pid = proposal_id.trim();
    if pid.is_empty() {
        return Err("proposalId is required.".into());
    }
    if !matches!(new_status, "dismissed" | "executed") {
        return Err("status must be 'dismissed' or 'executed'.".into());
    }
    let wallet_dir = data_dir.join("wallet");
    storage::reject_symlink_path(&wallet_dir).map_err(|e| e.to_string())?;
    let path = wallet_dir.join("agent-proposals.json");
    storage::reject_symlink_path(&path).map_err(|e| e.to_string())?;
    let mut rows: Vec<Value> = read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let mut changed = false;
    for row in &mut rows {
        if row.get("proposalId").and_then(Value::as_str) == Some(pid)
            && let Some(obj) = row.as_object_mut()
        {
            obj.insert("status".into(), Value::String(new_status.to_owned()));
            obj.insert("updatedAt".into(), Value::String(Utc::now().to_rfc3339()));
            changed = true;
        }
    }
    if !changed {
        return Ok(false);
    }
    let bytes = serde_json::to_vec_pretty(&rows).map_err(|e| e.to_string())?;
    storage::write_owner_only_atomically(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(true)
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

#[allow(clippy::too_many_arguments)]
fn proposal_item(
    id: impl Into<String>, domain: (&str, &str, &str, &str), target_id: Option<String>,
    title: impl Into<String>, exact_effect: impl Into<String>, proposed_by: impl Into<String>,
    status: PendingProposalStatus, created_at: impl Into<String>,
    cost_micro_usd: Option<u64>, stale_reason: Option<String>,
) -> PendingProposalItem {
    PendingProposalItem {
        id: id.into(),
        domain_id: domain.0.into(),
        domain_title: domain.1.into(),
        sphere: domain.2.into(),
        tab_id: domain.3.into(),
        target_id,
        title: title.into(),
        exact_effect: exact_effect.into(),
        proposed_by: proposed_by.into(),
        status,
        created_at: created_at.into(),
        cost_micro_usd,
        stale_reason,
    }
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

    // 1. Taskmarket prepared operations
    if let Some(ops) = load_proposal_json::<Vec<TaskmarketOperation>>(&data_dir.join("taskmarket").join("journal.json")) {
        for op in ops.into_iter().filter(|o| o.phase == OpPhase::Prepared) {
            let (status, stale_reason) = status_from_stale(if op.approval_expires_at.is_some_and(|exp| exp <= now) {
                Some("Approval window expired — re-prepare before executing.".into())
            } else if private_cloud_blocked {
                Some("Taskmarket requires All modes (PrivateCloud) with Offline Session off.".into())
            } else {
                None
            });
            let title = if op.approval_summary.trim().is_empty() {
                format!("Taskmarket {:?}", op.kind)
            } else {
                op.approval_summary.clone()
            };
            items.push(proposal_item(
                op.op_id.to_string(), ("taskmarket", "Taskmarket", "localWork", "taskmarket"),
                op.task_id.clone(), title, op.exact_effect.clone(), op.proposed_by.unwrap_or_else(|| "Agent".into()),
                status, op.created_at.to_rfc3339(),
                (op.approved_max_micro_usd > 0).then_some(op.approved_max_micro_usd), stale_reason,
            ));
        }
    }

    // 2. Bio / Molecule prepared science operations
    if let Some(ops) = load_proposal_json::<Vec<ScienceOperation>>(&data_dir.join("science").join("ops-journal.json")) {
        for op in ops.into_iter().filter(|o| o.phase == ScienceOpPhase::Prepared) {
            let req_pc = matches!(
                op.kind,
                ScienceOpKind::MoleculeStageUpload
                    | ScienceOpKind::MoleculeRoleChange
                    | ScienceOpKind::StageOpenLabsPost
                    | ScienceOpKind::LaunchpadAction
                    | ScienceOpKind::MoleculeTokenizationProposal
            );
            let local_draft = op.target_lab_id.as_deref().is_some_and(|id| id.starts_with("mol-local-"));
            let blocked = !(local_draft
                && matches!(op.kind, ScienceOpKind::MoleculeStageUpload | ScienceOpKind::MoleculeRoleChange))
                && (offline_enforced
                    || profile == SecurityProfile::LocalOnly
                    || (req_pc && profile != SecurityProfile::PrivateCloud));
            let reason = if req_pc && profile != SecurityProfile::PrivateCloud && !offline_enforced {
                "Bio & Molecule writes require All modes (PrivateCloud) with Offline Session off."
            } else {
                "Blocked by Local only / Offline posture."
            };
            let (status, stale_reason) = status_from_stale(blocked.then(|| reason.into()));
            items.push(proposal_item(
                op.op_id.to_string(), ("science", "Bio & Molecule", "localWork", "bio"), op.target_lab_id.clone(),
                op.summary.clone(), op.exact_effect.clone(),
                op.proposed_by.clone().unwrap_or_else(|| "Connected Agent".into()),
                status, op.updated_at.to_rfc3339(),
                op.payment_binding.as_ref().map(|b| b.max_cost_micro_usd), stale_reason,
            ));
        }
    }

    // 3. Marimo Notebook uncommitted proposed cell edits
    if let Some(docs) = load_proposal_json::<Vec<NotebookDocument>>(&data_dir.join("notebooks").join("index.json")) {
        for doc in docs {
            for edit in doc.proposed_edits.into_iter().filter(|e| !e.committed) {
                let effect = if edit.rationale.trim().is_empty() {
                    format!("Update cell {} (local reversible edit)", edit.cell_id)
                } else {
                    edit.rationale
                };
                items.push(proposal_item(
                    edit.proposal_id, ("notebooks", "Notebooks", "local", "notebooks"), Some(doc.document_id.clone()),
                    format!("Cell edit in {}", doc.title), effect, edit.proposed_by,
                    PendingProposalStatus::Pending, "", None, None,
                ));
            }
            for prop in doc.publish_proposals.into_iter().filter(|p| p.status == NotebookPublishStatus::Prepared) {
                let (status, stale_reason) = status_from_stale(private_cloud_blocked.then(|| {
                    "Self-hosted marimoHub sync requires All modes (PrivateCloud) with Strict Offline Session off.".into()
                }));
                let effect = format!(
                    "Review {} file(s) (sha256:{}) before uploading to {} ({})",
                    prop.disclosure.included_files.len(),
                    &prop.payload_sha256[..12.min(prop.payload_sha256.len())],
                    prop.hub_url, prop.remote_project
                );
                items.push(proposal_item(
                    prop.proposal_id, ("notebooks", "Notebooks", "local", "notebooks"), Some(doc.document_id.clone()),
                    format!("Publish '{}' to marimoHub", doc.title), effect, prop.proposed_by,
                    status, prop.created_at.to_rfc3339(), None, stale_reason,
                ));
            }
        }
    }

    // 4. Local AI MLX LoRA training plans awaiting approval
    if let Some(jobs) = load_proposal_json::<Vec<LoraTrainingJob>>(&data_dir.join("lora-jobs.json")) {
        for job in jobs.into_iter().filter(|j| j.status == "awaiting_approval") {
            items.push(proposal_item(
                job.job_id, ("local_ai", "Local AI", "local", "models"), None,
                format!("LoRA training ({} iters, rank {})", job.spec.iters, job.spec.lora_rank),
                format!("Train local adapter from {} on this Mac", job.spec.model_repo_or_path),
                "Connected Agent", PendingProposalStatus::Pending, job.created_at, None, None,
            ));
        }
    }

    // 5. Arkhai SCM agent proposals (`arkhai_deals.json` -> `proposals[]`) and pending deals/drafts
    let mut seen_arkhai_ids: BTreeSet<String> = BTreeSet::new();
    for rel in ["arkhai_deals.json", "arkhai/deals.json"] {
        let Some(val) = load_proposal_json::<Value>(&data_dir.join(rel)) else { continue };
        if let Some(proposals) = val.get("proposals").and_then(Value::as_array) {
            for prop in proposals.iter().filter(|p| p.get("status").and_then(Value::as_str) == Some("pendingOwnerApproval")) {
                let id = prop.get("proposalId").or_else(|| prop.get("id"))
                    .and_then(Value::as_str).unwrap_or("arkhai-proposal").to_string();
                if !seen_arkhai_ids.insert(id.clone()) { continue; }
                let gpu = prop.get("gpu").and_then(Value::as_str).unwrap_or("GPU");
                let count = prop.get("gpuCount").and_then(Value::as_u64).unwrap_or(1);
                let hours = prop.get("hours").and_then(Value::as_u64).unwrap_or(1);
                let title = prop.get("reference").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                    .map(|r| format!("Arkhai · {r} ({count} × {gpu}, {hours} h)"))
                    .unwrap_or_else(|| format!("Arkhai SCM · {count} × {gpu} ({hours} h)"));
                let effect = prop.get("rationale").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                    .unwrap_or("Review escrowed Arkhai SCM compute terms before owner approval.");
                let expired = prop.get("reclaimDeadlineUtc").and_then(Value::as_str)
                    .is_some_and(|s| is_rfc3339_expired(s, now, false));
                let stale_epoch = policy_epoch > 0
                    && prop.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != policy_epoch);
                let (status, stale_reason) = status_from_stale(if expired {
                    Some("Proposal reclaim deadline expired — request a fresh quote.".into())
                } else if stale_epoch {
                    Some(posture_changed.into())
                } else if private_cloud_blocked {
                    Some("Arkhai SCM requires All modes with Offline Session off.".into())
                } else {
                    None
                });
                let cost = prop.get("escrowMicroUsd").and_then(Value::as_u64)
                    .or_else(|| prop.get("totalCents").and_then(Value::as_u64).and_then(|c| c.checked_mul(10_000)));
                let by = prop.get("callerLabel").or_else(|| prop.get("proposedBy")).and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty()).unwrap_or("Connected Agent");
                let created = prop.get("createdAt").or_else(|| prop.get("createdAtUtc"))
                    .and_then(Value::as_str).unwrap_or("");
                items.push(proposal_item(
                    id, ("arkhai", "Arkhai SCM", "localWork", "arkhai"), None,
                    title, effect, by, status, created, cost, stale_reason,
                ));
            }
        }
        let Some(entries) = val.as_array().or_else(|| val.get("deals").and_then(Value::as_array)) else { continue };
        for entry in entries {
            let phase = entry.get("status").or_else(|| entry.get("phase")).or_else(|| entry.get("stage"))
                .and_then(Value::as_str).unwrap_or("");
            if !(entry.get("pendingApproval").and_then(Value::as_bool).unwrap_or(false)
                || matches!(phase, "proposed" | "prepared" | "pendingApproval" | "awaitingApproval"))
            {
                continue;
            }
            let id = entry.get("id").or_else(|| entry.get("dealId"))
                .and_then(Value::as_str).unwrap_or("arkhai-proposal").to_string();
            if !seen_arkhai_ids.insert(id.clone()) { continue; }
            let stale_epoch = policy_epoch > 0
                && entry.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != policy_epoch);
            let (status, stale_reason) = status_from_stale(if stale_epoch {
                Some(posture_changed.into())
            } else if private_cloud_blocked {
                Some("Arkhai SCM requires All modes with Offline Session off.".into())
            } else {
                None
            });
            let cost = entry.get("escrowMicroUsd").and_then(Value::as_u64)
                .or_else(|| entry.get("totalCents").and_then(Value::as_u64).and_then(|c| c.checked_mul(10_000)));
            items.push(proposal_item(
                id, ("arkhai", "Arkhai SCM", "localWork", "arkhai"), None,
                entry.get("title").or_else(|| entry.get("reference")).and_then(Value::as_str).unwrap_or("Arkhai SCM Proposal"),
                entry.get("exactEffect").or_else(|| entry.get("summary"))
                    .and_then(Value::as_str).unwrap_or("Review escrowed contract terms before approval."),
                entry.get("proposedBy").or_else(|| entry.get("proposalSource"))
                    .and_then(Value::as_str).unwrap_or("Connected Agent"),
                status, entry.get("updatedAt").or_else(|| entry.get("createdAt")).and_then(Value::as_str).unwrap_or(""),
                cost, stale_reason,
            ));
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
            let st_raw = p.get("status").and_then(Value::as_str).unwrap_or("");
            if !matches!(st_raw, "pending" | "stale") { continue; }
            let id = p.get("proposalId").or_else(|| p.get("id")).and_then(Value::as_str).unwrap_or("proposal").to_string();
            if !seen_ah_ids.insert(id.clone()) { continue; }
            let expired = p.get("expiresAt").and_then(Value::as_str)
                .is_some_and(|s| is_rfc3339_expired(s, now, false));
            let drifted = effective_ah_epoch > 0
                && p.get("policyEpoch").and_then(Value::as_u64).is_some_and(|e| e != effective_ah_epoch);
            let (status, stale_reason) = status_from_stale(if expired {
                Some("Proposal expired — ask the agent to rehearse a fresh handoff.".into())
            } else if st_raw == "stale" || drifted {
                Some(posture_changed.into())
            } else {
                None
            });
            let dom_id = if wrapped { "agent_home" } else { p.get("domain").and_then(Value::as_str).unwrap_or("agent_home") };
            let default_effect = if wrapped {
                "Save verified handoff file (0600, non-overwriting)."
            } else {
                "Review proposed agent action."
            };
            items.push(proposal_item(
                id.clone(), (dom_id, "Agent Home", "connectedApps", "agentHome"), Some(id),
                p.get("plainEnglishSummary").or_else(|| p.get("title")).and_then(Value::as_str)
                    .unwrap_or(if wrapped { "Project Handoff Proposal" } else { "Agent Proposal" }),
                p.get("exactEffect").and_then(Value::as_str).unwrap_or(default_effect),
                p.get("principalLabel").or_else(|| p.get("destinationLabel"))
                    .and_then(Value::as_str).unwrap_or("Connected Agent"),
                status, p.get("createdAt").or_else(|| p.get("expiresAt")).and_then(Value::as_str).unwrap_or(""),
                p.get("costCeilingMicroUsd").and_then(Value::as_u64).filter(|&c| c > 0), stale_reason,
            ));
        }
    }

    if let Some(val) = load_proposal_json::<Value>(&data_dir.join("yukon").join("state.json"))
        && let Some(pending) = val.get("pendingReceipts").and_then(Value::as_object)
    {
        for (track_id, row) in pending {
            let title = row.get("trackName").and_then(Value::as_str)
                .map(|n| format!("Saved receipt update ({n})"))
                .unwrap_or_else(|| "Yukon receipt pending review".into());
            items.push(proposal_item(
                format!("yukon-receipt-{track_id}"), ("yukon", "Yukon", "localWork", "yukon"), Some(track_id.clone()),
                title, "Review changed or unsaved Yukon benchmark receipt before committing.", "Yukon Workbench",
                PendingProposalStatus::Pending, row.get("savedAt").and_then(Value::as_str).unwrap_or(""), None, None,
            ));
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
            let reason = if let Some(r) = op.deadline_block_reason(now) {
                Some(r.into())
            } else if op.is_approval_expired(now) {
                Some("Local approval expired — re-open in Yukon Submissions for fresh owner review.".into())
            } else if epoch_drifted(&op) {
                Some("Security posture changed after approval — re-open in Yukon Submissions.".into())
            } else if private_cloud_blocked && op.phase != YP::Staged {
                Some("Yukon submission review requires All modes (PrivateCloud) with Offline Session off.".into())
            } else {
                None
            };
            let (status, stale_reason) = status_from_stale(reason);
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
            items.push(proposal_item(
                op.op_id.to_string(), ("yukon", "Yukon", "localWork", "yukon"), Some(op.track_id.to_string()),
                title, effect, op.proposed_by, status, op.updated_at, Some(0), stale_reason,
            ));
        }
    }

    if let Some(journal) = load_proposal_json::<MalibuHostJournal>(&data_dir.join("malibu").join("journal.json")) {
        let non_empty = |s: String, fallback: String| if s.trim().is_empty() { fallback } else { s };
        for prop in journal.proposals.into_iter().filter(|p| matches!(p.status.as_str(), "pending" | "stale")) {
            let epoch_drifted = policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
            let (status, stale_reason) = status_from_stale(if private_cloud_blocked {
                Some("Malibu requires All modes (PrivateCloud) with Offline Session off.".into())
            } else if prop.status == "stale" || epoch_drifted {
                Some("Security posture changed after verification — re-inspect before running.".into())
            } else {
                None
            });
            items.push(proposal_item(
                prop.id, ("malibu", "Malibu", "localWork", "malibu"), None,
                non_empty(prop.title, format!("Malibu host {}", prop.kind)),
                non_empty(prop.exact_effect, "Review verified SHA-256 Malibu host installer script before executing.".into()),
                non_empty(prop.proposed_by, "Malibu Workbench".into()),
                status, prop.created_at, None, stale_reason,
            ));
        }
    }

    if let Some(ops) = load_proposal_json::<Vec<crate::poidh::PoidhOpRecord>>(&data_dir.join("poidh").join("ops.json")) {
        for op in ops.into_iter().filter(|o| o.status == crate::poidh::PoidhOpStatus::Prepared && o.proposed_by.is_some()) {
            let expired = is_rfc3339_expired(&op.expires_at_utc, now, false);
            let epoch_drifted = op.policy_epoch.is_none_or(|e| e == 0 || (effective_ah_epoch > 0 && e != effective_ah_epoch));
            let (status, stale_reason) = status_from_stale(if expired {
                Some("Prepared quote expired — ask the agent to prepare a fresh proposal.".into())
            } else if epoch_drifted {
                Some("Security posture changed after preparation — re-prepare before signing.".into())
            } else if private_cloud_blocked {
                Some("POIDH transactions require All modes with Offline Session off.".into())
            } else {
                None
            });
            let effect = op.proposal_rationale.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                op.summary_lines.first().cloned()
                    .unwrap_or_else(|| "Review simulated POIDH v3 transaction before Touch ID signing.".into())
            });
            items.push(proposal_item(
                op.op_id.clone(), ("poidh", "POIDH", "localWork", "poidh"), Some(op.op_id),
                format!("POIDH · {} ({})", op.action_label, op.network.display_name()),
                effect, op.proposed_by.unwrap_or_else(|| "Connected Agent".into()),
                status, op.created_at_utc, None, stale_reason,
            ));
        }
    }

    let swarm_props_path = data_dir.join("model-share").join("openface-cache").join("swarm-proposals.json");
    if let Some(rows) = load_proposal_json::<Vec<Value>>(&swarm_props_path) {
        for row in rows.into_iter().filter(|r| r.get("status").and_then(Value::as_str) == Some("pending")) {
            let id = row.get("id").and_then(Value::as_str).unwrap_or("swarm-prop").to_string();
            let repo = row.get("repoId").and_then(Value::as_str).unwrap_or("OpenFace model");
            let quant = row.get("includePatterns").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            let title = if quant.is_empty() { format!("Download {repo}") } else { format!("Download {repo} ({quant})") };
            let effect = row.get("rationale").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
                .unwrap_or("Review verified OpenFace manifest & SHA-256 pins before starting download.");
            let (status, stale_reason) = status_from_stale(private_cloud_blocked.then(|| {
                "Requires Cloud Allowed (All modes) with Offline Session off to download.".into()
            }));
            items.push(proposal_item(
                id, ("model_swarm", "OpenFace Swarm", "local", "swarm"), Some(repo.to_string()),
                title, effect, row.get("proposedBy").and_then(Value::as_str).unwrap_or("Connected Agent"),
                status, row.get("createdAt").and_then(Value::as_str).unwrap_or(""), None, stale_reason,
            ));
        }
    }

    // 7. IMD paid-request proposals (`imd/proposals.json`) awaiting human GUI + Touch ID review.
    if let Some(raw) = load_proposal_json::<Value>(&data_dir.join("imd").join("proposals.json"))
        && let Some(props) = raw.get("proposals").and_then(Value::as_array)
    {
        for p in props.iter().filter(|p| p.pointer("/state/state").and_then(Value::as_str) == Some("prepared")) {
            let id = p.get("proposalId").and_then(Value::as_str).unwrap_or("imd-proposal").to_string();
            let kind = p.get("outputKind").and_then(Value::as_str).unwrap_or("report");
            let preview: String = p.get("brief").and_then(Value::as_str).unwrap_or("").trim().chars().take(90).collect();
            let (status, stale_reason) = status_from_stale(private_cloud_blocked.then(|| {
                "IMD requires All modes (PrivateCloud) with Offline Session off.".into()
            }));
            items.push(proposal_item(
                id.clone(), ("imd", "IMD Swarm", "localWork", "imd"), Some(id),
                format!("IMD {kind} request proposal"),
                if preview.is_empty() { "Review disclosure-checked IMD request before quoting or paying.".into() } else { preview },
                "Connected Agent", status, p.get("createdAt").and_then(Value::as_str).unwrap_or(""), None, stale_reason,
            ));
        }
    }

    if let Some(state) = load_proposal_json::<Value>(&data_dir.join("siwa").join("state.json"))
        && let Some(rows) = state.get("grantProposals").and_then(Value::as_array)
    {
        for row in rows.iter().filter(|r| r.get("status").and_then(Value::as_str) == Some("pending")) {
            let pid = row.get("proposalId").and_then(Value::as_str).unwrap_or("").to_string();
            if pid.is_empty() { continue; }
            let prop_epoch = row.get("policyEpoch").and_then(Value::as_u64).unwrap_or(0);
            let epoch_drifted = policy_epoch > 0 && prop_epoch > 0 && prop_epoch != policy_epoch;
            let agent_name = row.get("agentName").and_then(Value::as_str).unwrap_or("SIWA Agent");
            let actions: Vec<&str> = row.get("allowedActions").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let max_calls = row.get("maxCalls").and_then(Value::as_u64).unwrap_or(1);
            let audience = row.get("serviceAudience").and_then(Value::as_str).unwrap_or("regents");
            let origins: Vec<&str> = row
                .get("allowedOrigins")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let target = if origins.is_empty() {
                format!("audience {audience}")
            } else {
                format!("{audience} @ {}", origins.join(", "))
            };
            let (status, stale_reason) = status_from_stale(epoch_drifted.then(|| {
                "Security posture changed since this grant was proposed — re-propose it to review.".into()
            }));
            items.push(proposal_item(
                pid.clone(),
                ("siwa", "SIWA Agents", "connectedApps", "agentHome"),
                Some(pid),
                format!("Grant access for {agent_name}"),
                format!(
                    "Allow {} on {} (up to {} calls) after OS owner verification.",
                    actions.join(", "),
                    target,
                    max_calls,
                ),
                "SIWA grant request (CLI / local MCP)",
                status,
                row.get("createdAt").and_then(Value::as_str).unwrap_or(""),
                None,
                stale_reason,
            ));
        }
    }

    if let Some(zama_journal) = load_proposal_json::<crate::zama::ZamaJournal>(&crate::zama::default_zama_journal_path(data_dir)) {
        for prop in zama_journal.proposals.into_iter().filter(|p| {
            matches!(p.status, crate::zama::ZamaProposalStatus::PendingOwnerApproval | crate::zama::ZamaProposalStatus::Stale)
        }) {
            let expired = is_rfc3339_expired(&prop.expires_at, now, true);
            let epoch_drifted = policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
            let (status, stale_reason) = status_from_stale(if expired {
                Some("Zama payment proposal expired — ask the agent to prepare a fresh proposal.".into())
            } else if private_cloud_blocked {
                Some("Zama requires All modes (PrivateCloud) with Offline Session off.".into())
            } else if prop.status == crate::zama::ZamaProposalStatus::Stale || epoch_drifted {
                Some("Security posture changed after preparation — re-prepare before signing.".into())
            } else {
                None
            });
            let effect = format!(
                "Send {} atomic units of {} to {} (max fee {} wei)",
                prop.amount_atomic, prop.asset_symbol, prop.recipient, prop.max_fee_wei
            );
            items.push(proposal_item(
                prop.proposal_id, ("zama", "Zama Confidential Tokens", "privateFunds", "zama"),
                Some(prop.wrapper_address.clone()),
                format!("Confidential transfer of {} ({})", prop.asset_symbol, prop.network.display_name()),
                effect, prop.proposed_by, status, prop.created_at,
                (prop.max_cost_micro_usd > 0).then_some(prop.max_cost_micro_usd), stale_reason,
            ));
        }
    }
    items.extend(crate::antseed_mcp::collect_antseed_pending_proposals(
        data_dir,
        private_cloud_blocked,
        policy_epoch,
        now,
    ));
    items.extend(crate::visa::collect_visa_pending_proposals(
        data_dir,
        private_cloud_blocked,
        effective_ah_epoch,
        now,
    ));
    items.extend(crate::monerium::collect_monerium_pending_proposals(
        data_dir,
        private_cloud_blocked,
        effective_ah_epoch,
        now,
    ));
    items.extend(crate::gnosis_vpn::collect_gnosis_vpn_pending_proposals(
        data_dir,
        private_cloud_blocked,
        effective_ah_epoch,
        now,
    ));

    let pp_blocked = offline_enforced || profile == SecurityProfile::LocalOnly;
    let pp_stale = pp_blocked.then(|| "Private Funds execution requires Anon only (Tor) or All modes with Offline Session off.".into());
    for prop in crate::task_grant::ShieldedGrantLedger::read_only_pending_proposals(&data_dir.join("wallet").join("shielded-grants.json")) {
        items.push(PendingProposalItem {
            id: prop.reservation_id.to_string(), domain_id: "private_funds".into(),
            domain_title: "Private Funds · Privacy Pools v2".into(), sphere: "privateFunds".into(),
            tab_id: "privacyPools".into(), target_id: Some(prop.merchant_id.clone()),
            title: format!("Private payment proposal: {} ({})", prop.asset_symbol, prop.merchant_id),
            exact_effect: format!(
                "Spend {} atomic {} for {} (plan {}…)",
                prop.amount_atomic,
                prop.asset_symbol,
                prop.merchant_id,
                prop.plan_sha256.chars().take(12).collect::<String>(),
            ),
            proposed_by: prop.caller_label,
            status: if pp_blocked { PendingProposalStatus::Stale } else { PendingProposalStatus::Pending },
            created_at: prop.created_at.to_rfc3339(), cost_micro_usd: None, stale_reason: pp_stale.clone(),
        });
    }

    if let Some(rows) = load_proposal_json::<Vec<Value>>(&data_dir.join("wallet").join("agent-proposals.json")) {
        for row in rows {
            let st = row.get("status").and_then(Value::as_str).unwrap_or("pending");
            if st != "pending" {
                continue;
            }
            let pid = row.get("proposalId").and_then(Value::as_str).unwrap_or("mcp-wallet").to_string();
            let kind = row.get("kind").and_then(Value::as_str).unwrap_or("evm_call");
            let chain_id = row.get("chainId").and_then(Value::as_u64).unwrap_or(1);
            let target = row.get("targetAddress").and_then(Value::as_str).unwrap_or("0x");
            let title = match kind {
                "erc20_revoke" => format!("Revoke token approval (Chain {chain_id})"),
                "safe_exec" => format!("Safe v1.4.1 transaction proposal (Chain {chain_id})"),
                _ => format!("Clear-Sign wallet call proposal (Chain {chain_id})"),
            };
            let effect = row
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Review {kind} targeting {target} in Private Funds before signing."));
            items.push(proposal_item(
                pid,
                ("private_funds", "Private Funds · Clear-Sign Wallet", "privateFunds", "allowances"),
                Some(target.to_owned()),
                title,
                effect,
                row.get("callerLabel").and_then(Value::as_str).unwrap_or("Connected Agent"),
                if pp_blocked { PendingProposalStatus::Stale } else { PendingProposalStatus::Pending },
                row.get("createdAt").and_then(Value::as_str).unwrap_or(""),
                None,
                pp_stale.clone(),
            ));
        }
    }

    let mut counts_by_domain: BTreeMap<String, usize> = BTreeMap::new();
    let mut pending_count = 0usize;
    let mut stale_count = 0usize;
    for item in &items {
        *counts_by_domain.entry(item.domain_id.clone()).or_insert(0) += 1;
        match item.status {
            PendingProposalStatus::Pending => pending_count += 1,
            PendingProposalStatus::Stale => stale_count += 1,
            PendingProposalStatus::Approved | PendingProposalStatus::Denied => {}
        }
    }

    PendingProposalsSnapshot {
        policy_epoch,
        posture_hash,
        pending_count,
        stale_count,
        counts_by_domain,
        items,
    }
}
