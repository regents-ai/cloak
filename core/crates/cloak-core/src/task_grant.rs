//! Bounded `TaskGrant` authority, crash-safe pre-dispatch `OperationJournal`,
//! and local `ExecutionReceipt` model shared across Chat and Cloak Incognito.

use std::{fs, path::PathBuf};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use crate::{cloud_usage::NormalizedTokenUsage, provider_registry::{PrivacyFactMatrix, ProviderId, RetentionPolicyKind, VerificationStatus}, storage::{make_owner_only_dir, write_owner_only_atomically}};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum EscalationPolicy { LocalOnly, #[default] AskBeforeCloud, AllowForProject, RequireVerifiedConfidential }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum TaskOperation { Chat, Tools, Compaction, Retrieval }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum RetentionRequirement { #[default] Any, ZeroRetentionContractOrBetter, ZeroRetentionVerifiedOnly }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum EvidenceRequirement { #[default] None, SignatureOrProof, HardwareAttestedVerified }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum GrantNetworkPolicy { #[default] AllowDirect, RequireTor }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum GrantCaller { NativeChat, App(Uuid) }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TaskGrant {
    pub grant_id: Uuid, pub authenticated_caller: GrantCaller, #[serde(default)] pub project_id: Option<Uuid>,
    #[serde(default)] pub permitted_operations: Vec<TaskOperation>, #[serde(default)] pub allowed_providers: Vec<ProviderId>,
    #[serde(default)] pub allowed_models: Vec<String>, #[serde(default)] pub allowed_hosts: Vec<String>,
    #[serde(default)] pub allowed_gateways: Vec<String>, #[serde(default)] pub allowed_regions: Vec<String>,
    #[serde(default)] pub retention_requirement: RetentionRequirement, #[serde(default)] pub evidence_requirement: EvidenceRequirement,
    #[serde(default)] pub network_policy: GrantNetworkPolicy, pub max_cost_micro_usd: u64, #[serde(default)] pub spent_micro_usd: u64,
    pub max_steps: u32, #[serde(default)] pub used_steps: u32, pub max_concurrency: u32,
    pub expires_at: Option<DateTime<Utc>>, pub revoked_at: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct GrantEvaluationRequest {
    pub caller: GrantCaller, pub project_id: Option<Uuid>, pub operation: TaskOperation, pub provider: ProviderId,
    pub model: String, pub host: Option<String>, pub gateway: Option<String>, pub region: Option<String>,
    pub via_tor: bool, pub estimated_cost_micro_usd: u64, pub active_concurrency: u32, pub privacy_matrix: PrivacyFactMatrix,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(tag = "decision", rename_all = "camelCase")]
pub enum GrantDecision { Allowed, Denied { code: String, reason: String } }

impl TaskGrant {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool { self.revoked_at.is_none() && self.expires_at.is_none_or(|e| now < e) }
    pub fn evaluate(&self, req: &GrantEvaluationRequest, now: DateTime<Utc>) -> GrantDecision {
        let deny = |c: &str, r: &str| GrantDecision::Denied { code: c.into(), reason: r.into() };
        let opt_match = |allow: &[String], got: Option<&str>| allow.is_empty() || got.is_some_and(|v| allow.iter().any(|a| a.eq_ignore_ascii_case(v)));
        if self.revoked_at.is_some() { return deny("grant_revoked", "Task grant was revoked."); }
        if self.expires_at.is_some_and(|e| now >= e) { return deny("grant_expired", "Task grant expired."); }
        if self.authenticated_caller != req.caller { return deny("caller_mismatch", "Grant is bound to a different authenticated caller UUID."); }
        if let Some(pid) = self.project_id && req.project_id != Some(pid) { return deny("project_mismatch", "Grant is restricted to a different project."); }
        if !self.permitted_operations.is_empty() && !self.permitted_operations.contains(&req.operation) { return deny("operation_not_permitted", "Operation is outside this task grant."); }
        if !self.allowed_providers.is_empty() && !self.allowed_providers.contains(&req.provider) { return deny("provider_not_allowed", "Provider is not in the grant's allowlist."); }
        if !opt_match(&self.allowed_models, Some(&req.model)) { return deny("model_not_allowed", "Model is not in the grant's allowlist."); }
        if !opt_match(&self.allowed_hosts, req.host.as_deref()) { return deny("host_not_allowed", "Serving host is outside approved host allowlist."); }
        if !opt_match(&self.allowed_gateways, req.gateway.as_deref()) { return deny("gateway_not_allowed", "Gateway is outside approved gateway allowlist."); }
        if !opt_match(&self.allowed_regions, req.region.as_deref()) { return deny("region_not_allowed", "Region is outside approved regions."); }
        if self.network_policy == GrantNetworkPolicy::RequireTor && !req.via_tor { return deny("tor_required", "Task grant requires Tor transport."); }
        let ret_min = match self.retention_requirement { RetentionRequirement::Any => 0, RetentionRequirement::ZeroRetentionContractOrBetter => RetentionPolicyKind::ZeroRetentionContract.strength_rank(), RetentionRequirement::ZeroRetentionVerifiedOnly => RetentionPolicyKind::ZeroRetentionVerified.strength_rank() };
        if req.privacy_matrix.retention_policy.kind.strength_rank() < ret_min { return deny("retention_insufficient", "Provider retention policy does not satisfy this grant."); }
        let ev_min = match self.evidence_requirement { EvidenceRequirement::None => 0, EvidenceRequirement::SignatureOrProof => VerificationStatus::ProofReceivedUnverified.assurance_rank(), EvidenceRequirement::HardwareAttestedVerified => VerificationStatus::HardwareAttestedVerified.assurance_rank() };
        if req.privacy_matrix.verification_status.assurance_rank() < ev_min { return deny("evidence_insufficient", "Provider verification status does not satisfy this grant."); }
        if self.used_steps >= self.max_steps { return deny("max_steps_exceeded", "Task grant step limit reached."); }
        if req.active_concurrency >= self.max_concurrency { return deny("max_concurrency_exceeded", "Task grant concurrency limit reached."); }
        if self.spent_micro_usd.saturating_add(req.estimated_cost_micro_usd) > self.max_cost_micro_usd { return deny("max_cost_exceeded", "Task grant cost ceiling would be exceeded."); }
        GrantDecision::Allowed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum OperationState { NotSent, Accepted, Streaming, Completed, CancellationRequested, Cancelled, OutcomeUnknown }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum CostStatus { Settled, Estimated, CostPending, OutcomeUnknown }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct OperationRecord {
    pub operation_id: Uuid, pub grant_id: Option<Uuid>, pub provider: ProviderId, pub state: OperationState,
    pub cost_status: CostStatus, pub reservation_id: Option<Uuid>, pub prompt_sha256: String,
    pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc>,
}

/// Persisted pre-dispatch journal: crash/restart promotes in-flight rows to `OutcomeUnknown` + `CostPending`.
pub struct OperationJournal { path: Option<PathBuf>, records: Vec<OperationRecord> }
impl OperationJournal {
    pub fn in_memory() -> Self { Self { path: None, records: Vec::new() } }
    pub fn open(path: PathBuf) -> Self {
        let mut records: Vec<OperationRecord> = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let (now, mut changed) = (Utc::now(), false);
        for rec in &mut records {
            if matches!(rec.state, OperationState::Accepted | OperationState::Streaming | OperationState::CancellationRequested) {
                rec.state = OperationState::OutcomeUnknown; rec.cost_status = CostStatus::CostPending; rec.updated_at = now; changed = true;
            }
        }
        let j = Self { path: Some(path), records };
        if changed { let _ = j.persist(); }
        j
    }
    pub fn active_count_for_grant(&self, grant_id: Uuid) -> u32 {
        self.records.iter().filter(|r| r.grant_id == Some(grant_id) && matches!(r.state, OperationState::NotSent | OperationState::Accepted | OperationState::Streaming | OperationState::CancellationRequested)).count() as u32
    }
    pub fn begin(&mut self, grant_id: Option<Uuid>, provider: ProviderId, reservation_id: Option<Uuid>, prompt_sha256: String, now: DateTime<Utc>) -> Result<OperationRecord, String> {
        let rec = OperationRecord { operation_id: Uuid::new_v4(), grant_id, provider, state: OperationState::NotSent, cost_status: CostStatus::CostPending, reservation_id, prompt_sha256, created_at: now, updated_at: now };
        self.records.insert(0, rec.clone()); self.records.truncate(500); self.persist()?; Ok(rec)
    }
    pub fn transition(&mut self, operation_id: Uuid, state: OperationState, cost_status: Option<CostStatus>, now: DateTime<Utc>) -> Result<bool, String> {
        let Some(rec) = self.records.iter_mut().find(|r| r.operation_id == operation_id) else { return Ok(false); };
        rec.state = state; if let Some(cs) = cost_status { rec.cost_status = cs; } rec.updated_at = now; self.persist()?; Ok(true)
    }
    pub fn records(&self) -> &[OperationRecord] { &self.records }
    fn persist(&self) -> Result<(), String> {
        let Some(ref path) = self.path else { return Ok(()); };
        if let Some(p) = path.parent() { let _ = make_owner_only_dir(p); }
        write_owner_only_atomically(path, &serde_json::to_vec_pretty(&self.records).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(tag = "status", rename_all = "camelCase")]
pub enum EvidenceStatus { Verified { kind: String, detail: String }, ProofReceivedUnverified { kind: String, note: String }, None }
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DataReleaseSummary { pub masked_entity_count: usize, pub masked_kinds: Vec<String>, pub rewritten_locally: bool, pub included_attachments: bool, pub included_tools: bool }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ExecutionReceipt {
    pub operation_id: Uuid, pub grant_id: Option<Uuid>, pub caller: GrantCaller, pub project_id: Option<Uuid>,
    pub provider: ProviderId, pub requested_model: String, pub served_model_version: Option<String>,
    pub gateway_id: Option<String>, pub serving_host: String, pub policy_decision: String,
    pub privacy_facts: PrivacyFactMatrix, pub data_release_summary: DataReleaseSummary, pub evidence_status: EvidenceStatus,
    pub usage: NormalizedTokenUsage, pub cost_micro_usd: Option<u64>, pub cost_status: CostStatus,
    pub upstream_request_id: Option<String>, pub completion_status: OperationState, pub recorded_at: DateTime<Utc>,
}

/// Settlement-receipt visibility boundary separating legacy public x402/MPP streams from private rails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ReceiptVisibilityPolicy { PublicStreamAllowed, #[default] PrivateLocalEncryptedOnly, MerchantScopedRedacted }

/// Private-rail settlements MUST NEVER be emitted to a public payment stream, even with truncated addresses.
pub const fn may_emit_to_public_payment_stream(rail_is_private: bool, policy: ReceiptVisibilityPolicy) -> bool {
    !rail_is_private && matches!(policy, ReceiptVisibilityPolicy::PublicStreamAllowed)
}

/// Bounded stateless policy bridge from a `TaskGrant` to a scoped private-payment request.
/// Note: `evaluate_spend` evaluates caller-supplied budget/approval fields only; atomic budget
/// reservation/decrement and plan-bound owner-approval authentication belong in the execution ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ShieldedAuthorityScope {
    pub grant_id: Uuid, pub rail_id: String, pub asset_symbol: String, pub max_single_spend_atomic: u128,
    pub remaining_budget_atomic: u128, pub allowed_merchants: Vec<String>, pub requires_host_owner_approval: bool,
    pub receipt_visibility: ReceiptVisibilityPolicy, pub expires_at: Option<DateTime<Utc>>, pub revoked_at: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ShieldedSpendRequest {
    pub merchant_id: String, pub asset_symbol: String, pub amount_atomic: u128, pub host_owner_approved: bool,
    pub requests_note_secret_or_witness: bool, pub requested_receipt_visibility: ReceiptVisibilityPolicy,
}
impl ShieldedAuthorityScope {
    pub fn evaluate_spend(&self, req: &ShieldedSpendRequest, now: DateTime<Utc>) -> GrantDecision {
        let deny = |c: &str, r: &str| GrantDecision::Denied { code: c.into(), reason: r.into() };
        if self.revoked_at.is_some() { return deny("shielded_scope_revoked", "Shielded authority scope was revoked."); }
        if self.expires_at.is_some_and(|e| now >= e) { return deny("shielded_scope_expired", "Shielded authority scope expired."); }
        if req.requests_note_secret_or_witness { return deny("note_secret_egress_forbidden", "Hosted agents may never access note secrets, nullifying keys, or raw witnesses."); }
        if may_emit_to_public_payment_stream(true, req.requested_receipt_visibility)
            || matches!(req.requested_receipt_visibility, ReceiptVisibilityPolicy::PublicStreamAllowed)
            || matches!(self.receipt_visibility, ReceiptVisibilityPolicy::PublicStreamAllowed)
        { return deny("private_receipt_public_stream_forbidden", "Private-rail receipts may never flow into a public payment stream."); }
        if !self.asset_symbol.eq_ignore_ascii_case(&req.asset_symbol) { return deny("asset_mismatch", "Requested asset does not match shielded authority scope."); }
        if !self.allowed_merchants.is_empty() && !self.allowed_merchants.iter().any(|m| m.eq_ignore_ascii_case(&req.merchant_id)) { return deny("merchant_not_allowed", "Merchant is outside shielded authority allowlist."); }
        if req.amount_atomic == 0 || req.amount_atomic > self.max_single_spend_atomic { return deny("single_spend_cap_exceeded", "Spend exceeds per-payment shielded ceiling."); }
        if req.amount_atomic > self.remaining_budget_atomic { return deny("budget_exceeded", "Spend exceeds remaining shielded authority budget."); }
        if self.requires_host_owner_approval && !req.host_owner_approved { return deny("owner_approval_required", "Host owner confirmation is required before shielded execution."); }
        GrantDecision::Allowed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ShieldedReservationStatus { PendingOwnerApproval, Reserved, OutcomeUnknown, Settled, Released }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ShieldedReservation { pub reservation_id: Uuid, pub grant_id: Uuid, pub caller_label: String, pub merchant_id: String, pub asset_symbol: String, pub amount_atomic: u128, pub plan_sha256: String, pub visibility: ReceiptVisibilityPolicy, pub status: ShieldedReservationStatus, pub receipt_ref: Option<String>, pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc> }
/// Zero-secret receipt returned to Connected Apps (no viewing keys, note secrets, commitments, or pool balances).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ShieldedReservationReceipt { pub reservation_id: Uuid, pub grant_id: Uuid, pub merchant_id: String, pub asset_symbol: String, pub amount_atomic: u128, pub plan_sha256: String, pub visibility: ReceiptVisibilityPolicy, pub status: ShieldedReservationStatus, pub receipt_ref: Option<String> }
#[derive(Debug, Clone, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
struct ShieldedGrantStoreData { scopes: Vec<ShieldedAuthorityScope>, reservations: Vec<ShieldedReservation> }
const MAX_PENDING_PROPOSALS: usize = 64;
const MAX_RESERVATION_HISTORY: usize = 200;
const RESERVED_STALE_RECOVERY_SECS: i64 = 15 * 60;
/// Host-owned persistent atomic ledger for Connected Apps private-payment proposals & bounded budgets.
pub struct ShieldedGrantLedger { path: Option<PathBuf>, data: ShieldedGrantStoreData, corrupt: bool }
impl ShieldedGrantLedger {
    pub fn in_memory() -> Self { Self { path: None, data: ShieldedGrantStoreData::default(), corrupt: false } }
    pub fn open(path: PathBuf) -> Self {
        let mut corrupt = false;
        let data = match fs::read(&path) {
            Ok(raw) => match serde_json::from_slice::<ShieldedGrantStoreData>(&raw) {
                Ok(d) => d,
                Err(_) => { let _ = crate::storage::quarantine_corrupt_file(&path, &raw, "shielded-grants"); corrupt = true; ShieldedGrantStoreData::default() }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => ShieldedGrantStoreData::default(),
            Err(_) => { corrupt = true; ShieldedGrantStoreData::default() }
        };
        let mut s = Self { path: Some(path), data, corrupt };
        if !s.corrupt { let now = Utc::now(); let _ = s.recover_stale_reserved(now - chrono::Duration::seconds(RESERVED_STALE_RECOVERY_SECS), now); }
        s
    }
    pub fn with_locked<T>(path: PathBuf, f: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        crate::storage::with_file_lock(&path, || -> Result<T, std::io::Error> { let mut l = Self::open(path.clone()); Ok(f(&mut l)) }).map_err(|e| e.to_string())
    }
    pub fn is_corrupt(&self) -> bool { self.corrupt }
    pub fn recover_stale_reserved(&mut self, stale_before: DateTime<Utc>, now: DateTime<Utc>) -> Result<usize, String> {
        let mut n = 0;
        for r in &mut self.data.reservations { if r.status == ShieldedReservationStatus::Reserved && r.updated_at <= stale_before { r.status = ShieldedReservationStatus::OutcomeUnknown; r.updated_at = now; n += 1; } }
        if n > 0 { self.persist()?; }
        Ok(n)
    }
    pub fn upsert_scope(&mut self, scope: ShieldedAuthorityScope) -> Result<(), String> {
        if self.corrupt { return Err("ledger_corrupt".into()); }
        if matches!(scope.receipt_visibility, ReceiptVisibilityPolicy::PublicStreamAllowed) { return Err("private_receipt_public_stream_forbidden".into()); }
        if let Some(s) = self.data.scopes.iter_mut().find(|s| s.grant_id == scope.grant_id) { *s = scope; } else { self.data.scopes.push(scope); }
        self.persist()
    }
    pub fn scopes(&self) -> &[ShieldedAuthorityScope] { &self.data.scopes }
    pub fn reservations(&self) -> &[ShieldedReservation] { &self.data.reservations }
    #[allow(clippy::too_many_arguments)]
    pub fn propose_or_reserve(&mut self, grant_id: Uuid, caller_label: &str, req: &ShieldedSpendRequest, plan_sha256: String, guard_input: Option<&crate::privacy_guardrails::GuardrailInput>, allow_high_risk_ack: bool, now: DateTime<Utc>) -> Result<ShieldedReservationReceipt, GrantDecision> {
        let deny = |c: &str, r: &str| GrantDecision::Denied { code: c.into(), reason: r.into() };
        if self.corrupt { return Err(deny("ledger_corrupt", "Shielded grant ledger is quarantined after corruption; recover before new spends.")); }
        if req.merchant_id.trim().is_empty() || req.merchant_id.len() > 128 || caller_label.len() > 128 || req.asset_symbol.trim().is_empty() || req.asset_symbol.len() > 24 { return Err(deny("invalid_request_bounds", "Merchant, caller, or asset field exceeds safe bounds.")); }
        if !(16..=128).contains(&plan_sha256.trim().len()) { return Err(deny("invalid_plan_digest", "Canonical planSha256 digest (16-128 chars) is required.")); }
        let idx = self.data.scopes.iter().position(|s| s.grant_id == grant_id).ok_or_else(|| deny("grant_not_found", "No shielded authority scope registered."))?;
        let propose_only = !req.host_owner_approved && self.data.scopes[idx].requires_host_owner_approval;
        if propose_only && self.data.reservations.iter().filter(|r| r.status == ShieldedReservationStatus::PendingOwnerApproval).count() >= MAX_PENDING_PROPOSALS {
            return Err(deny("pending_queue_full", "Too many pending owner-approval proposals; resolve or release existing entries first."));
        }
        let mut eval_req = req.clone(); if propose_only { eval_req.host_owner_approved = true; }
        if let GrantDecision::Denied { code, reason } = self.data.scopes[idx].evaluate_spend(&eval_req, now) { return Err(GrantDecision::Denied { code, reason }); }
        if let Some(gi) = guard_input && crate::privacy_guardrails::evaluate_privacy_guardrails(gi).requires_explicit_ack && !(req.host_owner_approved && allow_high_risk_ack) { return Err(deny("privacy_guardrail_blocked", "Blocked by anti-footgun privacy guardrails.")); }
        if !propose_only {
            let scope = &mut self.data.scopes[idx];
            if req.amount_atomic > scope.remaining_budget_atomic { return Err(deny("budget_exceeded", "Spend exceeds remaining shielded authority budget.")); }
            scope.remaining_budget_atomic -= req.amount_atomic;
        }
        let vis = if matches!(req.requested_receipt_visibility, ReceiptVisibilityPolicy::MerchantScopedRedacted) { ReceiptVisibilityPolicy::MerchantScopedRedacted } else { ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly };
        let rec = ShieldedReservation { reservation_id: Uuid::new_v4(), grant_id, caller_label: caller_label.into(), merchant_id: req.merchant_id.clone(), asset_symbol: req.asset_symbol.clone(), amount_atomic: req.amount_atomic, plan_sha256, visibility: vis, status: if propose_only { ShieldedReservationStatus::PendingOwnerApproval } else { ShieldedReservationStatus::Reserved }, receipt_ref: None, created_at: now, updated_at: now };
        self.data.reservations.insert(0, rec.clone());
        self.prune_reservations();
        self.persist().map_err(|e| deny("ledger_persist_failed", &e))?;
        Ok(Self::to_receipt(&rec))
    }
    pub fn approve_pending(&mut self, reservation_id: Uuid, expected_plan_sha256: &str, now: DateTime<Utc>) -> Result<ShieldedReservationReceipt, GrantDecision> {
        let deny = |c: &str, r: &str| GrantDecision::Denied { code: c.into(), reason: r.into() };
        if self.corrupt { return Err(deny("ledger_corrupt", "Shielded grant ledger is quarantined after corruption.")); }
        let i = self.data.reservations.iter().position(|r| r.reservation_id == reservation_id).ok_or_else(|| deny("reservation_not_found", "Reservation not found."))?;
        if self.data.reservations[i].status != ShieldedReservationStatus::PendingOwnerApproval { return Err(deny("invalid_state", "Reservation is not awaiting approval.")); }
        if self.data.reservations[i].plan_sha256 != expected_plan_sha256 { return Err(deny("plan_digest_mismatch", "Approval digest does not match proposed plan.")); }
        let r_snap = self.data.reservations[i].clone();
        let scope = self.data.scopes.iter_mut().find(|s| s.grant_id == r_snap.grant_id).ok_or_else(|| deny("grant_not_found", "Shielded grant missing."))?;
        let recheck = ShieldedSpendRequest { merchant_id: r_snap.merchant_id, asset_symbol: r_snap.asset_symbol, amount_atomic: r_snap.amount_atomic, host_owner_approved: true, requests_note_secret_or_witness: false, requested_receipt_visibility: r_snap.visibility };
        if let GrantDecision::Denied { code, reason } = scope.evaluate_spend(&recheck, now) { return Err(GrantDecision::Denied { code, reason }); }
        scope.remaining_budget_atomic -= r_snap.amount_atomic;
        let rec = &mut self.data.reservations[i]; rec.status = ShieldedReservationStatus::Reserved; rec.updated_at = now;
        let out = Self::to_receipt(rec); self.persist().map_err(|e| deny("ledger_persist_failed", &e))?; Ok(out)
    }
    pub fn settle_reservation(&mut self, reservation_id: Uuid, receipt_ref: String, now: DateTime<Utc>) -> Result<ShieldedReservationReceipt, String> {
        if self.corrupt { return Err("ledger_corrupt".into()); }
        let rec = self.data.reservations.iter_mut().find(|r| r.reservation_id == reservation_id).ok_or("reservation not found")?;
        if !matches!(rec.status, ShieldedReservationStatus::Reserved | ShieldedReservationStatus::OutcomeUnknown) { return Err("only Reserved or OutcomeUnknown entries may settle".into()); }
        rec.status = ShieldedReservationStatus::Settled; rec.receipt_ref = Some(receipt_ref); rec.updated_at = now;
        let out = Self::to_receipt(rec); self.persist()?; Ok(out)
    }
    pub fn release_reservation(&mut self, reservation_id: Uuid, now: DateTime<Utc>) -> Result<ShieldedReservationReceipt, String> {
        if self.corrupt { return Err("ledger_corrupt".into()); }
        let i = self.data.reservations.iter().position(|r| r.reservation_id == reservation_id).ok_or("reservation not found")?;
        if matches!(self.data.reservations[i].status, ShieldedReservationStatus::Settled | ShieldedReservationStatus::Released) { return Err("reservation already finalized".into()); }
        if matches!(self.data.reservations[i].status, ShieldedReservationStatus::Reserved | ShieldedReservationStatus::OutcomeUnknown) {
            let (gid, amt) = (self.data.reservations[i].grant_id, self.data.reservations[i].amount_atomic);
            if let Some(s) = self.data.scopes.iter_mut().find(|s| s.grant_id == gid) { s.remaining_budget_atomic = s.remaining_budget_atomic.saturating_add(amt); }
        }
        let rec = &mut self.data.reservations[i]; rec.status = ShieldedReservationStatus::Released; rec.updated_at = now;
        let out = Self::to_receipt(rec); self.persist()?; Ok(out)
    }
    fn prune_reservations(&mut self) {
        if self.data.reservations.len() <= MAX_RESERVATION_HISTORY { return; }
        let mut kept_final = 0usize;
        let max_final = MAX_RESERVATION_HISTORY.saturating_sub(self.data.reservations.iter().filter(|r| !matches!(r.status, ShieldedReservationStatus::Settled | ShieldedReservationStatus::Released)).count());
        self.data.reservations.retain(|r| if matches!(r.status, ShieldedReservationStatus::Settled | ShieldedReservationStatus::Released) { kept_final += 1; kept_final <= max_final } else { true });
    }
    fn to_receipt(r: &ShieldedReservation) -> ShieldedReservationReceipt { ShieldedReservationReceipt { reservation_id: r.reservation_id, grant_id: r.grant_id, merchant_id: r.merchant_id.clone(), asset_symbol: r.asset_symbol.clone(), amount_atomic: r.amount_atomic, plan_sha256: r.plan_sha256.clone(), visibility: r.visibility, status: r.status, receipt_ref: r.receipt_ref.clone() } }
    fn persist(&self) -> Result<(), String> {
        let Some(ref p) = self.path else { return Ok(()); };
        if let Some(par) = p.parent() { let _ = make_owner_only_dir(par); }
        write_owner_only_atomically(p, &serde_json::to_vec_pretty(&self.data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_registry::ProviderRegistry;
    #[test]
    fn task_grant_enforces_caller_uuid_hosts_retention_concurrency_and_cost() {
        let (now, app_id) = (Utc::now(), Uuid::new_v4());
        let or_matrix = ProviderRegistry::bundled().get("openrouter").unwrap().privacy_matrix.clone();
        let grant = TaskGrant {
            grant_id: Uuid::new_v4(), authenticated_caller: GrantCaller::App(app_id), project_id: None,
            permitted_operations: vec![TaskOperation::Chat], allowed_providers: vec![ProviderId::OpenRouter],
            allowed_models: vec!["anthropic/claude-sonnet-4.5".into()], allowed_hosts: vec!["anthropic".into()],
            allowed_gateways: vec!["openrouter".into()], allowed_regions: vec![], retention_requirement: RetentionRequirement::Any,
            evidence_requirement: EvidenceRequirement::None, network_policy: GrantNetworkPolicy::AllowDirect,
            max_cost_micro_usd: 500_000, spent_micro_usd: 100_000, max_steps: 5, used_steps: 0, max_concurrency: 2, expires_at: None, revoked_at: None,
        };
        let req = GrantEvaluationRequest {
            caller: GrantCaller::App(app_id), project_id: None, operation: TaskOperation::Chat, provider: ProviderId::OpenRouter,
            model: "anthropic/claude-sonnet-4.5".into(), host: Some("anthropic".into()), gateway: Some("openrouter".into()), region: None,
            via_tor: false, estimated_cost_micro_usd: 100_000, active_concurrency: 1, privacy_matrix: or_matrix,
        };
        assert_eq!(grant.evaluate(&req, now), GrantDecision::Allowed);
        let mut wrong = req.clone(); wrong.caller = GrantCaller::App(Uuid::new_v4());
        assert!(matches!(grant.evaluate(&wrong, now), GrantDecision::Denied { code, .. } if code == "caller_mismatch"));
        let mut par = req.clone(); par.active_concurrency = 2;
        assert!(matches!(grant.evaluate(&par, now), GrantDecision::Denied { code, .. } if code == "max_concurrency_exceeded"));
        let mut strict = grant.clone(); strict.retention_requirement = RetentionRequirement::ZeroRetentionVerifiedOnly;
        assert!(matches!(strict.evaluate(&req, now), GrantDecision::Denied { code, .. } if code == "retention_insufficient"));
    }
    #[test]
    fn operation_journal_recovers_in_flight_rows_to_outcome_unknown_without_replay() {
        let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("ops.json"); let now = Utc::now();
        { let mut j = OperationJournal::open(path.clone()); let r = j.begin(None, ProviderId::PrimeInference, None, "abc".into(), now).unwrap(); j.transition(r.operation_id, OperationState::Streaming, None, now).unwrap(); }
        let rec = OperationJournal::open(path);
        assert_eq!((rec.records()[0].state, rec.records()[0].cost_status), (OperationState::OutcomeUnknown, CostStatus::CostPending));
    }
    #[test]
    fn shielded_authority_scope_forbids_public_stream_and_note_secret_egress() {
        let now = Utc::now();
        assert!(!may_emit_to_public_payment_stream(true, ReceiptVisibilityPolicy::PublicStreamAllowed));
        assert!(!may_emit_to_public_payment_stream(true, ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly));
        assert!(may_emit_to_public_payment_stream(false, ReceiptVisibilityPolicy::PublicStreamAllowed));

        let scope = ShieldedAuthorityScope {
            grant_id: Uuid::new_v4(), rail_id: "privacy-pools-v2".into(), asset_symbol: "ETH".into(),
            max_single_spend_atomic: 100_000_000_000_000_000, remaining_budget_atomic: 200_000_000_000_000_000,
            allowed_merchants: vec!["merchant.0xbow.example".into()], requires_host_owner_approval: true,
            receipt_visibility: ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly, expires_at: None, revoked_at: None,
        };
        let valid = ShieldedSpendRequest {
            merchant_id: "merchant.0xbow.example".into(), asset_symbol: "ETH".into(), amount_atomic: 50_000_000_000_000_000,
            host_owner_approved: true, requests_note_secret_or_witness: false,
            requested_receipt_visibility: ReceiptVisibilityPolicy::MerchantScopedRedacted,
        };
        assert_eq!(scope.evaluate_spend(&valid, now), GrantDecision::Allowed);
        let mut pub_leak = valid.clone(); pub_leak.requested_receipt_visibility = ReceiptVisibilityPolicy::PublicStreamAllowed;
        assert!(matches!(scope.evaluate_spend(&pub_leak, now), GrantDecision::Denied { code, .. } if code == "private_receipt_public_stream_forbidden"));
        let mut witness_req = valid.clone(); witness_req.requests_note_secret_or_witness = true;
        assert!(matches!(scope.evaluate_spend(&witness_req, now), GrantDecision::Denied { code, .. } if code == "note_secret_egress_forbidden"));
        let mut unapproved = valid.clone(); unapproved.host_owner_approved = false;
        assert!(matches!(scope.evaluate_spend(&unapproved, now), GrantDecision::Denied { code, .. } if code == "owner_approval_required"));
    }
}
