//! Durable Yukon candidate freeze, exact-effect `ApprovalBindingV3`, at-most-once
//! single-dispatch lock, ambiguous-outcome reconciliation, and pure sanitized CLI
//! contract parsers (`Cloak-Yukon-Implementation-Plan` §5–§6).
//!
//! # Trust Boundaries
//! 1. **Zero live CLI execution:** This module never spawns `yukon` or any external binary.
//! 2. **Agents stage/propose only:** Agents can stage checkouts and propose scrubbed drafts,
//!    never approve or dispatch submissions.
//! 3. **Exact-effect approval (`ApprovalBindingV3`):** Changing a single byte of any outgoing
//!    file or note, letting TTL expire, or drifting `policy_epoch` / `posture_hash` invalidates
//!    approval fail-closed.
//! 4. **At-most-once dispatch:** `dispatch_count <= 1` persisted atomically before any external
//!    send; timeout/crash enters `CheckingSubmission` -> `NeedsAttention` and never auto-retries.

use crate::{
    PrivacyShieldPolicy, SecurityProfile,
    agent_home::{PolicyDimensions, PolicySnapshot},
    app_platform::{
        DEFAULT_GUARD_MAX_BYTES, OwnerOnlyJournal, guard_untrusted_text, reject_symlink_path,
    },
    approval_contract::{
        APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
        ExecutionRevalidationInput, verify_approval_binding_for_execution,
    },
    jcs::sha256_prefixed_jcs,
    taskmarket::collect_private_corpus_from_data_dir,
    yukon::{
        CHECKOUT_MAX_ENTRIES, PREFLIGHT_MAX_BYTES, YukonCheckoutEntry, YukonCheckoutInspectReply,
        YukonError, YukonReceipt,
    },
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

pub const YUKON_OPS_SCHEMA_VERSION: u32 = 1;
const MAX_YUKON_OPS: usize = 200;
const MIN_APPROVAL_TTL_SECS: i64 = 60;
const MAX_APPROVAL_TTL_SECS: i64 = 900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YukonOpPhase {
    Staged,
    PendingOwnerApproval,
    Approved,
    Dispatched,
    CheckingSubmission,
    NeedsAttention,
    Accepted,
    Rejected,
    Promoted,
    Cancelled,
    Withdrawn,
}

impl YukonOpPhase {
    pub const fn is_pending_review(self) -> bool {
        matches!(
            self,
            Self::Staged | Self::PendingOwnerApproval | Self::NeedsAttention
        )
    }

    pub const fn is_dispatched_or_later(self) -> bool {
        matches!(
            self,
            Self::Dispatched
                | Self::CheckingSubmission
                | Self::NeedsAttention
                | Self::Accepted
                | Self::Rejected
                | Self::Promoted
                | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonTracePolicyVerdict {
    pub cli_version: String,
    pub trace_capture_disabled: bool,
    pub cli_telemetry_disabled: Option<bool>,
    pub verified_off: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct YukonFrozenPayload<'a> {
    track_id: Uuid,
    track_name: &'a str,
    evaluation_id: Option<Uuid>,
    base_rev: Option<&'a str>,
    scope_label: &'a str,
    manifest_sha256: Option<&'a str>,
    manifest_verified: bool,
    model: Option<&'a str>,
    harness: Option<&'a str>,
    public_note: &'a str,
    reused_submission_ids: &'a [Uuid],
    coauthors: &'a [String],
    disclosures: &'a [String],
    files: &'a [YukonCheckoutEntry],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonSubmissionOp {
    pub op_id: Uuid,
    pub created_at: String,
    pub updated_at: String,
    pub phase: YukonOpPhase,
    pub proposed_by: String,
    pub track_id: Uuid,
    pub track_name: String,
    pub track_title: String,
    #[serde(default)]
    pub evaluation_id: Option<Uuid>,
    #[serde(default)]
    pub closes_at: Option<String>,
    #[serde(default)]
    pub base_rev: Option<String>,
    pub scope_label: String,
    #[serde(default)]
    pub manifest_sha256: Option<String>,
    pub manifest_verified: bool,
    pub total_bytes: usize,
    #[serde(default)]
    pub max_submission_bytes: Option<usize>,
    pub files: Vec<YukonCheckoutEntry>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub public_note: String,
    #[serde(default)]
    pub reused_submission_ids: Vec<Uuid>,
    #[serde(default)]
    pub coauthors: Vec<String>,
    #[serde(default)]
    pub disclosures: Vec<String>,
    pub candidate_sha256: String,
    #[serde(default)]
    pub approval: Option<ApprovalBindingV3>,
    #[serde(default)]
    pub approval_digest: Option<String>,
    #[serde(default)]
    pub dispatch_count: u32,
    #[serde(default)]
    pub remote_submission_id: Option<Uuid>,
    #[serde(default)]
    pub official_score: Option<String>,
    #[serde(default)]
    pub rejection_reason: Option<String>,
    #[serde(default)]
    pub promotion_status: Option<String>,
    #[serde(default)]
    pub status_note: Option<String>,
    #[serde(default)]
    pub native_cli_submit_enabled: bool,
}

impl YukonSubmissionOp {
    pub fn compute_candidate_sha256(&self) -> Result<String, YukonError> {
        let payload = YukonFrozenPayload {
            track_id: self.track_id,
            track_name: &self.track_name,
            evaluation_id: self.evaluation_id,
            base_rev: self.base_rev.as_deref(),
            scope_label: &self.scope_label,
            manifest_sha256: self.manifest_sha256.as_deref(),
            manifest_verified: self.manifest_verified,
            model: self.model.as_deref(),
            harness: self.harness.as_deref(),
            public_note: &self.public_note,
            reused_submission_ids: &self.reused_submission_ids,
            coauthors: &self.coauthors,
            disclosures: &self.disclosures,
            files: &self.files,
        };
        sha256_prefixed_jcs(&payload).map_err(|e| {
            YukonError::new(
                "yukon_hash_failed",
                format!("Could not hash frozen candidate: {e}"),
            )
        })
    }

    pub fn is_approval_expired(&self, now: DateTime<Utc>) -> bool {
        self.phase == YukonOpPhase::Approved
            && self.approval.as_ref().is_some_and(|b| {
                DateTime::parse_from_rfc3339(&b.expires_at_rfc3339)
                    .map(|dt| dt.with_timezone(&Utc) <= now)
                    .unwrap_or(true)
            })
    }

    pub fn deadline_block_reason(&self, now: DateTime<Utc>) -> Option<&'static str> {
        let raw = self
            .closes_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        match DateTime::parse_from_rfc3339(raw) {
            Ok(dt) if dt.with_timezone(&Utc) <= now => Some("Yukon track deadline has passed."),
            Ok(_) => None,
            Err(_) => Some("Yukon track deadline could not be verified — refresh challenges."),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonOpsJournal {
    #[serde(default = "default_schema_version")]
    pub version: u32,
    #[serde(default)]
    pub ops: Vec<YukonSubmissionOp>,
}

fn default_schema_version() -> u32 {
    YUKON_OPS_SCHEMA_VERSION
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonStageCandidateInput {
    pub track_id: Uuid,
    pub track_name: String,
    #[serde(default)]
    pub track_title: Option<String>,
    #[serde(default)]
    pub evaluation_id: Option<Uuid>,
    #[serde(default)]
    pub closes_at: Option<String>,
    #[serde(default)]
    pub base_rev: Option<String>,
    #[serde(default)]
    pub max_submission_bytes: Option<usize>,
    pub inspection: YukonCheckoutInspectReply,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonProposeSubmissionInput {
    pub op_id: Uuid,
    pub model: String,
    pub harness: String,
    #[serde(default)]
    pub public_note: String,
    #[serde(default)]
    pub reused_submission_ids: Vec<Uuid>,
    #[serde(default)]
    pub coauthors: Vec<String>,
    #[serde(default)]
    pub disclosures: Vec<String>,
}

pub fn ops_journal(data_dir: &Path) -> OwnerOnlyJournal<YukonOpsJournal> {
    OwnerOnlyJournal::new(data_dir.join("yukon").join("ops.json"))
}

pub fn yukon_submit_destination(track_id: Uuid) -> String {
    format!(
        "https://api.yukon.org/api/benchmarks/{}/submissions",
        track_id.hyphenated()
    )
}

pub fn policy_snapshot_from_posture(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    policy_epoch: u64,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, YukonError> {
    let dims = PolicyDimensions {
        security_profile: profile,
        offline_session_enforced,
        ..PolicyDimensions::default()
    };
    PolicySnapshot::build(policy_epoch, dims, now)
        .map_err(|e| YukonError::new("yukon_policy_error", e.to_string()))
}

fn err(code: &'static str, msg: impl Into<String>) -> YukonError {
    YukonError::new(code, msg)
}

fn check_online_posture(policy: &PolicySnapshot, msg: &str) -> Result<(), YukonError> {
    if policy.dimensions.offline_session_enforced
        || policy.dimensions.security_profile != SecurityProfile::PrivateCloud
    {
        return Err(err("yukon_policy_blocked", msg));
    }
    Ok(())
}

fn clean_short(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

pub(crate) fn load_effective_private_terms(data_dir: &Path, extra: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut push_raw = |raw: &str| {
        for parsed in PrivacyShieldPolicy::parse_private_terms(raw) {
            let trimmed = parsed.trim();
            if trimmed.len() >= 2 && seen.insert(trimmed.to_ascii_lowercase()) {
                out.push(trimmed.to_owned());
            }
        }
    };
    for term in extra {
        push_raw(term);
    }
    let cfg_path = data_dir.join("config.json");
    if reject_symlink_path(&cfg_path).is_ok()
        && let Ok(meta) = std::fs::symlink_metadata(&cfg_path)
        && meta.file_type().is_file()
        && meta.len() <= 1_048_576
        && let Ok(raw) = std::fs::read_to_string(&cfg_path)
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
    {
        let mut push_keys = |obj: &Value, keys: &[&str]| {
            for key in keys {
                if let Some(s) = obj.get(key).and_then(Value::as_str) {
                    push_raw(s);
                }
            }
        };
        push_keys(&v, &["privateWords", "private_words"]);
        if let Some(projects) = v.get("projects").and_then(Value::as_array) {
            for proj in projects {
                push_keys(proj, &["privateTerms", "private_terms"]);
            }
        }
    }
    out
}

fn check_deadline_open(closes_at: Option<&str>, now: DateTime<Utc>) -> Result<(), YukonError> {
    if let Some(raw) = closes_at.map(str::trim).filter(|s| !s.is_empty()) {
        let dt = DateTime::parse_from_rfc3339(raw).map_err(|_| {
            err(
                "yukon_deadline_unknown",
                "Track deadline could not be parsed. Refresh challenges first.",
            )
        })?;
        if dt.with_timezone(&Utc) <= now {
            return Err(err(
                "yukon_track_closed",
                "Selected Yukon track deadline has passed.",
            ));
        }
    }
    Ok(())
}

pub fn list_ops(
    data_dir: &Path,
    track_id: Option<Uuid>,
) -> Result<Vec<YukonSubmissionOp>, YukonError> {
    let journal = ops_journal(data_dir)
        .load_read_only()
        .map_err(|e| err("yukon_ops_storage", e.to_string()))?;
    Ok(journal
        .ops
        .into_iter()
        .filter(|o| track_id.is_none_or(|t| o.track_id == t))
        .collect())
}

pub fn stage_candidate(
    data_dir: &Path,
    req: YukonStageCandidateInput,
    proposed_by: Option<String>,
) -> Result<YukonSubmissionOp, YukonError> {
    let track_name = clean_short(&req.track_name, 160);
    if track_name.is_empty() {
        return Err(err("invalid_params", "trackName is required."));
    }
    if !req.inspection.preflight_findings.is_empty() {
        return Err(err(
            "secret_detected",
            format!(
                "Privacy Shield flagged {} secret(s) in the checkout. Remove secrets before staging.",
                req.inspection.preflight_findings.len()
            ),
        ));
    }
    if req.inspection.files.is_empty() {
        return Err(err(
            "yukon_inspect_failed",
            "Cannot stage an empty file inventory.",
        ));
    }
    let mut files = req.inspection.files;
    if files.len() > CHECKOUT_MAX_ENTRIES {
        return Err(err(
            "yukon_oversized",
            format!(
                "Candidate file count ({}) exceeds Cloak safety limit ({CHECKOUT_MAX_ENTRIES}).",
                files.len()
            ),
        ));
    }
    files.sort_by(|a, b| a.id.cmp(&b.id));
    let total_bytes = files
        .iter()
        .fold(0usize, |acc, f| acc.saturating_add(f.bytes));
    if total_bytes > PREFLIGHT_MAX_BYTES {
        return Err(err(
            "yukon_oversized",
            format!(
                "Candidate ({total_bytes} bytes) exceeds Cloak safety cap ({PREFLIGHT_MAX_BYTES} bytes)."
            ),
        ));
    }
    if let Some(limit) = req.max_submission_bytes
        && total_bytes > limit
    {
        return Err(err(
            "yukon_oversized",
            format!("Candidate ({total_bytes} bytes) exceeds track upload budget ({limit} bytes)."),
        ));
    }
    let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut op = YukonSubmissionOp {
        op_id: Uuid::new_v4(),
        created_at: now_iso.clone(),
        updated_at: now_iso,
        phase: YukonOpPhase::Staged,
        proposed_by: proposed_by
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Owner".into()),
        track_id: req.track_id,
        track_title: req
            .track_title
            .as_deref()
            .map(|s| clean_short(s, 160))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| track_name.clone()),
        track_name,
        evaluation_id: req.evaluation_id,
        closes_at: req
            .closes_at
            .map(|s| clean_short(&s, 64))
            .filter(|s| !s.is_empty()),
        base_rev: req
            .base_rev
            .map(|s| clean_short(&s, 80))
            .filter(|s| !s.is_empty()),
        scope_label: clean_short(&req.inspection.scope_label, 160),
        manifest_sha256: req.inspection.manifest_sha256,
        manifest_verified: req.inspection.manifest_verified,
        total_bytes,
        max_submission_bytes: req.max_submission_bytes,
        files,
        model: None,
        harness: None,
        public_note: String::new(),
        reused_submission_ids: Vec::new(),
        coauthors: Vec::new(),
        disclosures: Vec::new(),
        candidate_sha256: String::new(),
        approval: None,
        approval_digest: None,
        dispatch_count: 0,
        remote_submission_id: None,
        official_score: None,
        rejection_reason: None,
        promotion_status: None,
        status_note: Some(
            "Frozen locally. Add explicit model/harness and owner review before approval.".into(),
        ),
        native_cli_submit_enabled: false,
    };
    op.candidate_sha256 = op.compute_candidate_sha256()?;
    ops_journal(data_dir)
        .mutate(|j| {
            j.version = YUKON_OPS_SCHEMA_VERSION;
            j.ops.insert(0, op.clone());
            j.ops.truncate(MAX_YUKON_OPS);
            Ok(op)
        })
        .map_err(|e| err("yukon_ops_storage", e.to_string()))
}

fn mutate_op(
    data_dir: &Path,
    op_id: Uuid,
    not_found_msg: &str,
    f: impl FnOnce(&mut YukonSubmissionOp) -> Result<(), YukonError>,
) -> Result<YukonSubmissionOp, YukonError> {
    let mut out_err: Option<YukonError> = None;
    let res = ops_journal(data_dir).mutate(|j| {
        let Some(op) = j.ops.iter_mut().find(|o| o.op_id == op_id) else {
            out_err = Some(err("yukon_op_not_found", not_found_msg));
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "not found",
            ));
        };
        if let Err(e) = f(op) {
            out_err = Some(e);
            return Err(std::io::Error::other("op error"));
        }
        Ok(op.clone())
    });
    match (res, out_err) {
        (Ok(op), _) => Ok(op),
        (Err(_), Some(e)) => Err(e),
        (Err(e), None) => Err(err("yukon_ops_storage", e.to_string())),
    }
}

pub fn propose_submission(
    data_dir: &Path,
    req: YukonProposeSubmissionInput,
    private_terms: &[String],
    private_corpus: &[(String, String)],
    proposed_by: Option<String>,
) -> Result<YukonSubmissionOp, YukonError> {
    let (model, harness) = (clean_short(&req.model, 128), clean_short(&req.harness, 128));
    if model.is_empty()
        || harness.is_empty()
        || model.eq_ignore_ascii_case("unknown")
        || harness.eq_ignore_ascii_case("unknown")
    {
        return Err(err(
            "invalid_params",
            "Explicit model and harness attribution are required (cannot be empty or Unknown).",
        ));
    }
    let clean_list = |items: &[String], max: usize| -> Vec<String> {
        items
            .iter()
            .map(|s| clean_short(s, max))
            .filter(|s| !s.is_empty())
            .take(16)
            .collect()
    };
    let (coauthors, disclosures) = (
        clean_list(&req.coauthors, 80),
        clean_list(&req.disclosures, 200),
    );
    let note_raw = req.public_note.trim();
    let merged_terms = load_effective_private_terms(data_dir, private_terms);
    let mut probe_parts: Vec<&str> = coauthors
        .iter()
        .chain(disclosures.iter())
        .map(String::as_str)
        .collect();
    if !note_raw.is_empty() {
        probe_parts.push(note_raw);
    }
    let enriched_corpus = if probe_parts.is_empty() {
        private_corpus.to_vec()
    } else {
        let probe: String = probe_parts.join(" ").chars().take(8_000).collect();
        collect_private_corpus_from_data_dir(data_dir, &probe, private_corpus)
    };
    let guard_text = |text: &str, fallback: &str| -> Result<String, YukonError> {
        let v = guard_untrusted_text(
            text,
            DEFAULT_GUARD_MAX_BYTES,
            &merged_terms,
            &enriched_corpus,
        );
        if !v.allowed || !v.leak_scan.corpus_overlap_hits.is_empty() {
            return Err(err(
                "disclosure_guard_blocked",
                v.findings
                    .first()
                    .cloned()
                    .unwrap_or_else(|| fallback.into()),
            ));
        }
        Ok(v.scrubbed_text)
    };
    let clean_note = if note_raw.is_empty() {
        String::new()
    } else {
        guard_text(note_raw, "Public note blocked by Cloak Privacy Shield.")?
            .chars()
            .take(4_000)
            .collect()
    };
    if !coauthors.is_empty() || !disclosures.is_empty() {
        let meta = coauthors
            .iter()
            .chain(disclosures.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let _ = guard_text(
            &meta,
            "Submission metadata blocked by Cloak Privacy Shield.",
        )?;
    }
    let reused: Vec<Uuid> = req.reused_submission_ids.into_iter().take(16).collect();
    let now = Utc::now();
    let now_iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    mutate_op(data_dir, req.op_id, "Staged candidate not found.", |op| {
        if !matches!(
            op.phase,
            YukonOpPhase::Staged | YukonOpPhase::PendingOwnerApproval
        ) && !op.is_approval_expired(now)
        {
            return Err(err(
                "yukon_invalid_phase",
                "Only staged, pending, or expired approved proposals can be edited.",
            ));
        }
        op.model = Some(model);
        op.harness = Some(harness);
        op.public_note = clean_note;
        op.reused_submission_ids = reused;
        op.coauthors = coauthors;
        op.disclosures = disclosures;
        if let Some(caller) = proposed_by.filter(|s| !s.trim().is_empty()) {
            op.proposed_by = caller;
        }
        op.approval = None;
        op.approval_digest = None;
        op.phase = YukonOpPhase::PendingOwnerApproval;
        op.updated_at = now_iso;
        op.status_note =
            Some("Awaiting explicit owner review and Touch ID / local approval.".into());
        op.candidate_sha256 = op.compute_candidate_sha256()?;
        Ok(())
    })
}

pub fn approve_proposal(
    data_dir: &Path,
    op_id: Uuid,
    policy: &PolicySnapshot,
    approving_principal_id: Uuid,
    approving_device_id: &str,
    ttl_secs: i64,
    now: DateTime<Utc>,
) -> Result<YukonSubmissionOp, YukonError> {
    check_online_posture(
        policy,
        "Approving a Yukon submission requires All modes (PrivateCloud) with Offline Session off.",
    )?;
    if !policy.verify_hash() {
        return Err(err(
            "posture_hash_drift",
            "Live policy snapshot failed integrity verification.",
        ));
    }
    let device = clean_short(approving_device_id, 96);
    if device.is_empty() {
        return Err(err(
            "approval_invalid_field",
            "Approving device ID is required.",
        ));
    }
    let clamped_ttl = ttl_secs.clamp(MIN_APPROVAL_TTL_SECS, MAX_APPROVAL_TTL_SECS);
    let expires_at =
        (now + Duration::seconds(clamped_ttl)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let now_iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if op.phase != YukonOpPhase::PendingOwnerApproval {
            return Err(err(
                "yukon_invalid_phase",
                "Proposal must be in PendingOwnerApproval before approving.",
            ));
        }
        check_deadline_open(op.closes_at.as_deref(), now)?;
        if op.model.as_deref().unwrap_or("").is_empty()
            || op.harness.as_deref().unwrap_or("").is_empty()
        {
            return Err(err(
                "invalid_params",
                "Model and harness attribution are required before approval.",
            ));
        }
        if op.compute_candidate_sha256()? != op.candidate_sha256 {
            return Err(err(
                "artifact_digest_mismatch",
                "Frozen candidate digest drifted; re-stage before approving.",
            ));
        }
        let binding = ApprovalBindingV3 {
            schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: Uuid::new_v4(),
            operation_kind: "yukon.submit".into(),
            stage: ApprovalStage::FinalPublish,
            destination: yukon_submit_destination(op.track_id),
            artifact_or_args_sha256: op.candidate_sha256.clone(),
            max_cost_micro_usd: 0,
            currency: "USD".into(),
            expires_at_rfc3339: expires_at,
            policy_epoch: policy.policy_epoch,
            posture_hash: policy.posture_hash.clone(),
            challenge_nonce: Uuid::new_v4().to_string(),
            approving_principal_id,
            approving_device_id: device,
        };
        let digest = binding
            .canonical_sha256()
            .map_err(|e| err("yukon_hash_failed", e.to_string()))?;
        op.approval = Some(binding);
        op.approval_digest = Some(digest);
        op.phase = YukonOpPhase::Approved;
        op.updated_at = now_iso;
        op.native_cli_submit_enabled = false;
        op.status_note =
            Some("Approved locally. Use the reviewed checkout for the dry run.".into());
        Ok(())
    })
}

/// Persists the at-most-once `Dispatched` lock BEFORE any external submission send.
/// Revalidates `ApprovalBindingV3`, live posture, deadline, frozen SHA-256, and verified trace-off state.
pub fn begin_single_dispatch(
    data_dir: &Path,
    op_id: Uuid,
    live_policy: &PolicySnapshot,
    live_candidate_sha256: &str,
    trace_policy: Option<&YukonTracePolicyVerdict>,
    now: DateTime<Utc>,
) -> Result<YukonSubmissionOp, YukonError> {
    check_online_posture(
        live_policy,
        "Dispatch blocked: All modes (PrivateCloud) with Offline Session off is required.",
    )?;
    if !trace_policy.is_some_and(|t| t.verified_off) {
        return Err(err(
            "yukon_trace_unverified",
            "Dispatch blocked: Yukon CLI trace-capture must be verified off.",
        ));
    }
    let now_iso = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if op.dispatch_count > 0 || op.phase.is_dispatched_or_later() {
            return Err(err(
                "yukon_duplicate_dispatch",
                "Submission already dispatched. Never auto-retry; reconcile existing attempt.",
            ));
        }
        if op.phase != YukonOpPhase::Approved {
            return Err(err(
                "approval_required",
                "Explicit owner approval is required before dispatch.",
            ));
        }
        check_deadline_open(op.closes_at.as_deref(), now)?;
        let binding = op
            .approval
            .as_ref()
            .ok_or_else(|| err("approval_required", "Missing ApprovalBindingV3."))?;
        let dest = yukon_submit_destination(op.track_id);
        let input = ExecutionRevalidationInput {
            live_policy,
            expected_operation_kind: "yukon.submit",
            expected_stage: ApprovalStage::FinalPublish,
            expected_destination: &dest,
            live_artifact_or_args_sha256: live_candidate_sha256,
            actual_cost_micro_usd: 0,
            expected_currency: "USD",
            now,
        };
        verify_approval_binding_for_execution(binding, &input)
            .map_err(|e| err(e.code(), e.to_string()))?;
        op.dispatch_count = 1;
        op.phase = YukonOpPhase::Dispatched;
        op.updated_at = now_iso;
        op.status_note = Some("Dispatch locked. Check history if the outcome is unclear.".into());
        Ok(())
    })
}

pub fn record_dispatch_outcome(
    data_dir: &Path,
    op_id: Uuid,
    remote_submission_id: Option<Uuid>,
    ambiguous_reason: Option<String>,
) -> Result<YukonSubmissionOp, YukonError> {
    let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if op.phase != YukonOpPhase::Dispatched {
            return Err(err(
                "yukon_invalid_phase",
                "Outcome can only be recorded for a Dispatched attempt.",
            ));
        }
        if let Some(rid) = remote_submission_id {
            op.remote_submission_id = Some(rid);
            op.status_note =
                Some("Remote submission ID recorded. Checking official verdict.".into());
        } else {
            op.status_note = Some(
                ambiguous_reason
                    .map(|s| clean_short(&s, 240))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        "Dispatch response interrupted. Checking public history without retrying."
                            .into()
                    }),
            );
        }
        op.phase = YukonOpPhase::CheckingSubmission;
        op.updated_at = now_iso;
        Ok(())
    })
}

pub fn reconcile_submission(
    data_dir: &Path,
    op_id: Uuid,
    receipts: &[YukonReceipt],
    solver_account_id: Option<Uuid>,
) -> Result<YukonSubmissionOp, YukonError> {
    let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if !matches!(
            op.phase,
            YukonOpPhase::Dispatched
                | YukonOpPhase::CheckingSubmission
                | YukonOpPhase::NeedsAttention
                | YukonOpPhase::Accepted
                | YukonOpPhase::Rejected
        ) {
            return Err(YukonError::new(
                "yukon_invalid_phase",
                "Only dispatched or pending-reconciliation attempts can be reconciled.",
            ));
        }
        if op.phase == YukonOpPhase::Rejected {
            return Ok(());
        }
        let matches: Vec<&YukonReceipt> = if let Some(rid) = op.remote_submission_id {
            receipts
                .iter()
                .filter(|r| r.benchmark_id == op.track_id && r.id == rid)
                .collect()
        } else if let (Some(sid), Some(rev)) = (solver_account_id, op.base_rev.as_deref()) {
            receipts
                .iter()
                .filter(|r| {
                    r.benchmark_id == op.track_id
                        && r.solver_account_id == Some(sid)
                        && (r.evaluated_rev.as_deref() == Some(rev)
                            || r.submitted_rev.as_deref() == Some(rev))
                })
                .collect()
        } else {
            Vec::new()
        };
        if op.phase == YukonOpPhase::Accepted {
            if matches.len() == 1 {
                let row = matches[0];
                let status = row.status.as_deref().unwrap_or(row.decision.as_str());
                if status.eq_ignore_ascii_case("accepted")
                    && row
                        .promotion_status
                        .as_deref()
                        .unwrap_or("")
                        .eq_ignore_ascii_case("promoted")
                {
                    op.remote_submission_id = Some(row.id);
                    if row.score.is_some() {
                        op.official_score = row.score.clone();
                    }
                    op.promotion_status = row.promotion_status.clone();
                    op.phase = YukonOpPhase::Promoted;
                    op.status_note = Some(format!("Reconciled against Yukon receipt {}.", row.id));
                    op.updated_at = now_iso;
                }
            }
            return Ok(());
        }
        if matches.len() == 1 {
            let row = matches[0];
            op.remote_submission_id = Some(row.id);
            op.official_score = row.score.clone();
            op.promotion_status = row.promotion_status.clone();
            op.rejection_reason = row.rejection_reason.clone();
            let promo = row.promotion_status.as_deref().unwrap_or("");
            let status = row.status.as_deref().unwrap_or(row.decision.as_str());
            if promo.eq_ignore_ascii_case("promoted") && !status.eq_ignore_ascii_case("accepted") {
                op.phase = YukonOpPhase::NeedsAttention;
                op.status_note = Some(format!(
                    "Receipt {} reported promoted alongside non-accepted status '{}'; verify manually on Yukon.",
                    row.id, status
                ));
            } else {
                op.phase = if status.eq_ignore_ascii_case("accepted")
                    && promo.eq_ignore_ascii_case("promoted")
                {
                    YukonOpPhase::Promoted
                } else if status.eq_ignore_ascii_case("accepted") {
                    YukonOpPhase::Accepted
                } else if status.eq_ignore_ascii_case("rejected")
                    || status.eq_ignore_ascii_case("failed")
                {
                    YukonOpPhase::Rejected
                } else if status.eq_ignore_ascii_case("cancelled")
                    || status.eq_ignore_ascii_case("canceled")
                {
                    YukonOpPhase::Cancelled
                } else {
                    YukonOpPhase::CheckingSubmission
                };
                op.status_note = Some(format!("Reconciled against Yukon receipt {}.", row.id));
            }
        } else {
            op.phase = YukonOpPhase::NeedsAttention;
            op.status_note = Some(if matches.is_empty() {
                "No conclusive receipt found in public history. Verify on Yukon and resolve manually without re-sending.".into()
            } else {
                format!(
                    "Matched {} ambiguous receipts. Resolve manually using the exact remote submission ID.",
                    matches.len()
                )
            });
        }
        op.updated_at = now_iso;
        Ok(())
    })
}

pub fn resolve_needs_attention(
    data_dir: &Path,
    op_id: Uuid,
    remote_submission_id: Option<Uuid>,
    resolution_note: &str,
) -> Result<YukonSubmissionOp, YukonError> {
    let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let note = clean_short(resolution_note, 240);
    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if op.phase != YukonOpPhase::NeedsAttention {
            return Err(err(
                "yukon_invalid_phase",
                "Only NeedsAttention attempts can be resolved manually.",
            ));
        }
        let default_msg = if let Some(rid) = remote_submission_id {
            op.remote_submission_id = Some(rid);
            op.phase = YukonOpPhase::CheckingSubmission;
            format!("Linked remote ID {rid}; refresh history to reconcile.")
        } else {
            op.phase = YukonOpPhase::Cancelled;
            "Resolved manually by owner as not submitted.".into()
        };
        op.status_note = Some(if note.is_empty() { default_msg } else { note });
        op.updated_at = now_iso;
        Ok(())
    })
}

pub fn withdraw_proposal(data_dir: &Path, op_id: Uuid) -> Result<YukonSubmissionOp, YukonError> {
    let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    mutate_op(data_dir, op_id, "Proposal not found.", |op| {
        if op.dispatch_count > 0 || op.phase.is_dispatched_or_later() {
            return Err(err(
                "yukon_already_dispatched",
                "A local withdraw cannot cancel an already-dispatched submission.",
            ));
        }
        if op.phase == YukonOpPhase::Withdrawn {
            return Err(err(
                "yukon_invalid_phase",
                "Proposal has already been withdrawn.",
            ));
        }
        op.phase = YukonOpPhase::Withdrawn;
        op.approval = None;
        op.approval_digest = None;
        op.updated_at = now_iso;
        op.status_note = Some("Withdrawn locally before dispatch.".into());
        Ok(())
    })
}

/// Removes non-dispatched local staging/review records while preserving dispatched/reconciling recovery locks.
pub fn clear_local_ops(data_dir: &Path) -> Result<usize, YukonError> {
    ops_journal(data_dir)
        .mutate(|j| {
            let before = j.ops.len();
            j.ops
                .retain(|o| o.dispatch_count > 0 || o.phase.is_dispatched_or_later());
            Ok(before.saturating_sub(j.ops.len()))
        })
        .map_err(|e| err("yukon_ops_storage", e.to_string()))
}

// ---------------------------------------------------------------------------
// Change 0: Pure sanitized CLI contract parsers (zero subprocess invocation)
// ---------------------------------------------------------------------------

pub fn parse_yukon_cli_version(stdout: &str) -> Result<String, YukonError> {
    let first = stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let token = first
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches('v');
    let (base, suffix) = match token.split_once('-') {
        Some((b, s)) => (b, Some(s)),
        None => (token, None),
    };
    let parts: Vec<&str> = base.split('.').collect();
    let suffix_ok = suffix.is_none_or(|s| {
        !s.is_empty()
            && !s.ends_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    });
    if parts.len() == 3
        && suffix_ok
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(token.to_owned())
    } else {
        Err(err(
            "yukon_cli_unsupported",
            "Unsupported or unreadable Yukon CLI version output.",
        ))
    }
}

pub fn parse_yukon_trace_policy(
    cli_version: &str,
    json_str: &str,
) -> Result<YukonTracePolicyVerdict, YukonError> {
    let ver = parse_yukon_cli_version(cli_version)?;
    let v: Value = serde_json::from_str(json_str).map_err(|_| {
        err(
            "yukon_trace_unverified",
            "Trace policy output must be structured JSON.",
        )
    })?;
    let enabled = v
        .get("traceCapture")
        .or_else(|| v.get("trace_capture"))
        .and_then(Value::as_bool)
        .or_else(|| {
            let key = v.get("key").and_then(Value::as_str)?;
            (key == "trace-capture" || key == "traceCapture")
                .then(|| v.get("value").and_then(Value::as_bool))
                .flatten()
        })
        .ok_or_else(|| {
            err(
                "yukon_trace_unverified",
                "Trace capture status is missing; blocking dispatch.",
            )
        })?;
    let tel_disabled = v
        .get("telemetry")
        .and_then(Value::as_bool)
        .map(|b| !b)
        .or_else(|| v.get("telemetryDisabled").and_then(Value::as_bool));
    Ok(YukonTracePolicyVerdict {
        cli_version: ver,
        trace_capture_disabled: !enabled,
        cli_telemetry_disabled: tel_disabled,
        verified_off: !enabled,
    })
}

fn norm_rel_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_owned()
}

pub fn parse_yukon_dry_run_manifest(
    json_str: &str,
    expected_files: &[YukonCheckoutEntry],
) -> Result<(), YukonError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DryRunFile {
        path: String,
        sha256: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LiveDryRunWire {
        dry_run: bool,
        entries: Vec<String>,
        archive_sha256: String,
        #[serde(default)]
        large_files: Vec<DryRunFile>,
    }
    let val: Value = serde_json::from_str(json_str).map_err(|_| {
        err(
            "yukon_dry_run_mismatch",
            "Unparseable Yukon dry-run manifest.",
        )
    })?;
    if let Some(files_val) = val.get("files") {
        let files: Vec<DryRunFile> = serde_json::from_value(files_val.clone()).map_err(|_| {
            err(
                "yukon_dry_run_mismatch",
                "Unparseable Yukon dry-run manifest.",
            )
        })?;
        let mut actual: Vec<(String, String)> = files
            .into_iter()
            .map(|f| (f.path, f.sha256.to_ascii_lowercase()))
            .collect();
        let mut expected: Vec<(String, String)> = expected_files
            .iter()
            .map(|f| (f.id.clone(), f.digest.to_ascii_lowercase()))
            .collect();
        actual.sort();
        expected.sort();
        if actual != expected {
            return Err(err(
                "yukon_dry_run_mismatch",
                "Dry-run archive file set does not match the frozen candidate.",
            ));
        }
        return Ok(());
    }
    let wire: LiveDryRunWire = serde_json::from_value(val).map_err(|_| {
        err(
            "yukon_dry_run_mismatch",
            "Unparseable Yukon dry-run manifest.",
        )
    })?;
    let valid_sha = wire.archive_sha256.len() == 64
        && wire.archive_sha256.bytes().all(|b| b.is_ascii_hexdigit());
    let entries: Vec<String> = wire
        .entries
        .iter()
        .map(|e| norm_rel_path(e))
        .filter(|e| !e.is_empty())
        .collect();
    if !wire.dry_run || !valid_sha || entries.is_empty() || expected_files.is_empty() {
        return Err(err(
            "yukon_dry_run_mismatch",
            "Dry-run output was incomplete or did not match the frozen candidate.",
        ));
    }
    let expected: Vec<(String, String)> = expected_files
        .iter()
        .map(|f| (norm_rel_path(&f.id), f.digest.to_ascii_lowercase()))
        .collect();
    let covers = |entry: &str, file: &str| {
        file == entry || file.strip_prefix(entry).is_some_and(|r| r.starts_with('/'))
    };
    let all_covered = expected
        .iter()
        .all(|(f, _)| entries.iter().any(|e| covers(e, f)));
    let no_extra = entries
        .iter()
        .all(|e| expected.iter().any(|(f, _)| covers(e, f)));
    let large_ok = wire.large_files.iter().all(|lf| {
        let lp = norm_rel_path(&lf.path);
        let ld = lf.sha256.to_ascii_lowercase();
        expected.iter().any(|(f, d)| f == &lp && d == &ld)
    });
    if !all_covered || !no_extra || !large_ok {
        return Err(err(
            "yukon_dry_run_mismatch",
            "Dry-run archive scope does not match the frozen candidate.",
        ));
    }
    Ok(())
}

fn verify_dry_run_for_op(json_str: &str, op: &YukonSubmissionOp) -> Result<(), YukonError> {
    parse_yukon_dry_run_manifest(json_str, &op.files)?;
    if let Ok(val) = serde_json::from_str::<Value>(json_str)
        && let Some(raw_id) = val.get("benchmarkId").and_then(Value::as_str)
        && Uuid::parse_str(raw_id.trim()).ok() != Some(op.track_id)
    {
        return Err(err(
            "yukon_dry_run_mismatch",
            "Dry-run benchmark ID does not match this staged proposal.",
        ));
    }
    Ok(())
}

pub fn parse_yukon_submit_receipt_id(json_str: &str) -> Result<Uuid, YukonError> {
    let v: Value = serde_json::from_str(json_str)
        .map_err(|_| err("yukon_submit_parse", "Submit response was not valid JSON."))?;
    v.get("submissionId")
        .or_else(|| v.get("submission_id"))
        .or_else(|| v.get("id"))
        .or_else(|| v.get("submission").and_then(|s| s.get("id")))
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            err(
                "yukon_submit_parse",
                "Submit response did not contain a valid submission UUID.",
            )
        })
}

/// Unified typed dispatcher shared by `cloak-ffi` (`"yukon.ops"`) and Tauri (`yukon_ops`).
/// Stages and reviews candidates, verifies trace policy and dry-run manifests, persists the
/// at-most-once dispatch lock, and records and reconciles outcomes. Never spawns `yukon`.
pub fn dispatch_yukon_ops_action(
    data_dir: &Path,
    action: &str,
    params: Value,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    policy_epoch: u64,
    private_terms: &[String],
) -> Result<Value, YukonError> {
    let opt = |key: &str| params.get(key).and_then(Value::as_str);
    let opt_uuid = |key: &str| opt(key).and_then(|s| Uuid::parse_str(s).ok());
    let parse_uuid = |key: &str| -> Result<Uuid, YukonError> {
        opt_uuid(key).ok_or_else(|| {
            YukonError::new("invalid_params", format!("Valid UUID '{key}' is required."))
        })
    };
    let op_json = |op: YukonSubmissionOp| Ok(serde_json::json!({ "op": op }));
    match action {
        "list" => Ok(serde_json::json!({ "ops": list_ops(data_dir, opt_uuid("trackId"))? })),
        "stage" => {
            let input: YukonStageCandidateInput =
                serde_json::from_value(params.clone()).map_err(|e| {
                    YukonError::new("invalid_params", format!("Invalid stage payload: {e}"))
                })?;
            op_json(stage_candidate(
                data_dir,
                input,
                opt("proposedBy").map(ToOwned::to_owned),
            )?)
        }
        "propose" => {
            let input: YukonProposeSubmissionInput = serde_json::from_value(params.clone())
                .map_err(|e| {
                    YukonError::new("invalid_params", format!("Invalid propose payload: {e}"))
                })?;
            op_json(propose_submission(
                data_dir,
                input,
                private_terms,
                &[],
                opt("proposedBy").map(ToOwned::to_owned),
            )?)
        }
        "approve" => {
            let op_id = parse_uuid("opId")?;
            let principal = opt_uuid("approvingPrincipalId").unwrap_or_else(Uuid::new_v4);
            let device = opt("approvingDeviceId").unwrap_or("cloak-local-owner");
            let ttl = params.get("ttlSecs").and_then(Value::as_i64).unwrap_or(300);
            let now = Utc::now();
            let policy =
                policy_snapshot_from_posture(profile, offline_session_enforced, policy_epoch, now)?;
            op_json(approve_proposal(
                data_dir, op_id, &policy, principal, device, ttl, now,
            )?)
        }
        "verify_trace_policy" => {
            let verdict = parse_yukon_trace_policy(
                opt("cliVersion").unwrap_or_default(),
                opt("policyJson").unwrap_or_default(),
            )?;
            Ok(serde_json::json!({ "verdict": verdict }))
        }
        "verify_dry_run" => {
            let op_id = parse_uuid("opId")?;
            let op = list_ops(data_dir, None)?
                .into_iter()
                .find(|op| op.op_id == op_id)
                .ok_or_else(|| err("yukon_op_not_found", "Proposal not found."))?;
            let raw = opt("dryRunJson").unwrap_or_default();
            verify_dry_run_for_op(raw, &op)?;
            Ok(serde_json::json!({ "ok": true, "opId": op_id }))
        }
        "begin_dispatch" => {
            let op_id = parse_uuid("opId")?;
            let live_sha = opt("liveCandidateSha256")
                .ok_or_else(|| err("invalid_params", "Candidate SHA-256 is required."))?;
            let verdict = parse_yukon_trace_policy(
                opt("cliVersion").unwrap_or_default(),
                opt("policyJson").unwrap_or_default(),
            )?;
            let op = list_ops(data_dir, None)?
                .into_iter()
                .find(|op| op.op_id == op_id)
                .ok_or_else(|| err("yukon_op_not_found", "Proposal not found."))?;
            verify_dry_run_for_op(opt("dryRunJson").unwrap_or_default(), &op)?;
            let policy = policy_snapshot_from_posture(
                profile,
                offline_session_enforced,
                policy_epoch,
                Utc::now(),
            )?;
            op_json(begin_single_dispatch(
                data_dir,
                op_id,
                &policy,
                live_sha,
                Some(&verdict),
                policy.captured_at,
            )?)
        }
        "reconcile" => {
            let op_id = parse_uuid("opId")?;
            let receipts: Vec<YukonReceipt> = params
                .get("receipts")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| {
                    YukonError::new("invalid_params", format!("Invalid receipts array: {e}"))
                })?
                .unwrap_or_default();
            op_json(reconcile_submission(
                data_dir,
                op_id,
                &receipts,
                opt_uuid("solverAccountId"),
            )?)
        }
        "resolve" | "record_outcome" => {
            let op_id = parse_uuid("opId")?;
            let remote_id = match params.get("remoteSubmissionId") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) if raw.trim().is_empty() => None,
                Some(Value::String(raw)) => Some(Uuid::parse_str(raw.trim()).map_err(|_| {
                    YukonError::new("invalid_params", "remoteSubmissionId must be a valid UUID.")
                })?),
                Some(_) => {
                    return Err(YukonError::new(
                        "invalid_params",
                        "remoteSubmissionId must be a UUID string or null.",
                    ));
                }
            };
            if action == "record_outcome" {
                let raw = opt("rawSubmitOutput").unwrap_or_default().trim();
                let remote_id = match remote_id {
                    None if !raw.is_empty() => {
                        Some(Uuid::parse_str(raw).or_else(|_| parse_yukon_submit_receipt_id(raw))?)
                    }
                    id => id,
                };
                let reason = opt("ambiguousReason").map(str::to_owned);
                return op_json(record_dispatch_outcome(data_dir, op_id, remote_id, reason)?);
            }
            op_json(resolve_needs_attention(
                data_dir,
                op_id,
                remote_id,
                opt("resolutionNote").unwrap_or(""),
            )?)
        }
        "withdraw" => op_json(withdraw_proposal(data_dir, parse_uuid("opId")?)?),
        "clear_local" => {
            let cleared = clear_local_ops(data_dir)?;
            let _ = crate::yukon::clear_shared_ledger(data_dir);
            Ok(serde_json::json!({ "cleared": cleared }))
        }
        "ledger_list" => {
            let entries = crate::yukon::list_shared_ledger(data_dir, opt("trackId"))?;
            Ok(serde_json::json!({ "entries": entries }))
        }
        "ledger_upsert" => {
            let entry: crate::yukon::YukonLedgerEntry =
                serde_json::from_value(params).map_err(|e| {
                    YukonError::new("invalid_params", format!("Invalid ledger entry: {e}"))
                })?;
            let saved = crate::yukon::upsert_shared_ledger(data_dir, entry)?;
            Ok(serde_json::json!({ "entry": saved }))
        }
        "ledger_delete" => {
            let deleted = crate::yukon::delete_shared_ledger(data_dir, parse_uuid("entryId")?)?;
            Ok(serde_json::json!({ "deleted": deleted }))
        }
        _ => Err(YukonError::new(
            "invalid_params",
            format!("Unsupported yukon.ops action '{action}'."),
        )),
    }
}
