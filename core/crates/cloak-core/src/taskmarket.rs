//! Shared Taskmarket engine (TM-01 OpenAPI), 4-authority supervision, crash-safe paid-write
//! journal, Tor isolation, isolated artifact checks, and HTTP event feed (zero XMTP).

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use k256::ecdsa::SigningKey;
use rand::RngCore;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::credentials::{derive_eip55_address, keccak256};
use crate::security_profile::SecurityProfile;
use crate::spend_guard::{
    PaymentNetworkId, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
    SpendSnapshot,
};
use crate::storage;
use crate::vault::is_valid_evm_address;

pub const TASKMARKET_DEFAULT_BASE_URL: &str = "https://api.taskmarket.dev/api";
pub const TASKMARKET_TEST_CHAIN_ID: u64 = 84532;
pub const TASKMARKET_BASE_CHAIN_ID: u64 = 8453;
pub const TASKMARKET_TEMPO_CHAIN_ID: u64 = 4217;

pub const HEADER_IDEMPOTENCY_KEY: &str = "X-Taskmarket-Idempotency-Key";
pub const HEADER_PAYMENT_SIGNATURE: &str = "PAYMENT-SIGNATURE";
pub const HEADER_CALLER_ADDRESS: &str = "X-Taskmarket-Caller-Address";
pub const HEADER_CALLER_SIGNATURE: &str = "X-Taskmarket-Caller-Signature";

pub const RECONCILING_USER_MESSAGE: &str =
    "The payment may have completed. Cloak is checking this action before trying again.";
pub const ACCEPT_HONEST_EFFECT: &str = "Pay this worker for this task";
pub const BUNDLED_CLI_ALLOWLIST: &[&str] = &[
    "list", "get", "claim", "submit", "accept", "release", "reject", "events", "withdraw",
];

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TaskmarketError {
    #[error("Taskmarket blocked by security profile: {0}")] NetworkGateBlocked(String),
    #[error("Tor proxy required for Taskmarket (no direct fallback): {0}")] TorRequired(String),
    #[error("Worker/payer wallet mismatch: worker {worker} != payer {payer}")]
    WalletMismatch { worker: String, payer: String },
    #[error("Taskmarket action denied: {0}")] AuthorizationDenied(String),
    #[error("Withdrawal pin mismatch on chain {chain_id}: local {expected}, server {reported}")]
    WithdrawalPinMismatch { chain_id: u64, expected: String, reported: String },
    #[error("Staged artifact modified after approval: expected {expected_sha256}, actual {actual_sha256}")]
    ArtifactModified { expected_sha256: String, actual_sha256: String },
    #[error("Human approval required: {0}")] ApprovalRequired(String),
    #[error("Failed to persist Taskmarket journal (halted fail-closed): {0}")]
    JournalPersistenceFailed(String),
    #[error("Blocked by Spend Guardrails: {0}")] SpendGuardRejected(String),
    #[error("Task admission denied: {0}")] AdmissionDenied(String),
    #[error("Invalid Taskmarket state: {0}")] InvalidState(String),
    #[error("Taskmarket adapter error: {0}")] Adapter(String),
    #[error("Taskmarket HTTP error: {0}")] Http(String),
    #[error("Taskmarket transport lost after dispatch: {0}")] TransportAmbiguous(String),
}

// ---- SecurityProfile, Tor Isolation & Compute Policy ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComputePolicy { #[default] LocalOnly, PrivateCloudAllowed }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkGateStatus {
    pub allowed: bool, pub security_profile: SecurityProfile, pub require_tor: bool,
    pub tor_socks_port: Option<u16>, pub compute_policy: ComputePolicy, pub reason: Option<String>,
}

/// Taskmarket requires `SecurityProfile::PrivateCloud` (persistent wallet-linked external activity).
pub fn validate_network_gate(
    profile: SecurityProfile,
    tor_socks_port: Option<u16>,
    require_tor: bool,
) -> Result<(), TaskmarketError> {
    if profile != SecurityProfile::PrivateCloud {
        return Err(TaskmarketError::NetworkGateBlocked(format!(
            "profile {:?} blocks persistent wallet-linked Taskmarket traffic; PrivateCloud is required", profile
        )));
    }
    if require_tor && !matches!(tor_socks_port, Some(p) if p > 0) {
        return Err(TaskmarketError::TorRequired(
            "loopback Tor SOCKS5 port unavailable; refusing direct network fallback".into(),
        ));
    }
    Ok(())
}

/// Builds `socks5h://<opaque_user>:<opaque_pass>@127.0.0.1:<port>` (random opaque creds, remote DNS).
pub fn build_isolated_tor_proxy_url(tor_socks_port: u16) -> String {
    let mut raw = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    format!("socks5h://{}:{}@127.0.0.1:{tor_socks_port}", hex::encode(&raw[..12]), hex::encode(&raw[12..]))
}

pub fn build_isolated_http_client(
    profile: SecurityProfile,
    tor_socks_port: Option<u16>,
    require_tor: bool,
) -> Result<reqwest::Client, TaskmarketError> {
    validate_network_gate(profile, tor_socks_port, require_tor)?;
    let mut b = reqwest::Client::builder().timeout(Duration::from_secs(30)).pool_max_idle_per_host(2).no_proxy();
    if require_tor {
        let proxy = reqwest::Proxy::all(build_isolated_tor_proxy_url(tor_socks_port.expect("validated")))
            .map_err(|e| TaskmarketError::TorRequired(format!("invalid Tor SOCKS5 proxy: {e}")))?;
        b = b.proxy(proxy);
    }
    b.build().map_err(|e| TaskmarketError::Http(format!("http client init: {e}")))
}

/// Sanitizes `PUT <presignedUrl>` headers, stripping ALL Taskmarket auth, legal, and payment headers.
pub fn build_presigned_put_headers(mime_type: &str, extra: &BTreeMap<String, String>) -> Result<HeaderMap, TaskmarketError> {
    let mut map = HeaderMap::new();
    map.insert(CONTENT_TYPE, HeaderValue::from_str(mime_type).map_err(|e| TaskmarketError::Http(format!("invalid mime: {e}")))?);
    for (k, v) in extra {
        let l = k.trim().to_ascii_lowercase();
        let forbidden = l.starts_with("x-taskmarket-") || l.starts_with("x-legal-") || l.contains("payment")
            || matches!(l.as_str(), "authorization" | "proxy-authorization" | "cookie" | "content-type");
        if !forbidden && let (Ok(n), Ok(val)) = (HeaderName::from_bytes(l.as_bytes()), HeaderValue::from_str(v)) {
            map.insert(n, val);
        }
    }
    Ok(map)
}

// ---- 4-Authority Supervised Authorization & Policy ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdapterKind { #[default] DirectApi, BundledCli }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind { Browse, Prepare, Claim, Submit, Fund, Accept, Reject, Release, Stake, PaidBid, Withdraw, BroadenAuthority }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionPolicy { Allowed, Ask, OwnerOnly, Unsupported }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskmarketGrant {
    pub allowed_categories: BTreeSet<String>,
    pub rolling_fee_allowance_micro_usd: u64,
    pub fee_spent_micro_usd: u64,
    pub expires_at: Option<DateTime<Utc>>,
    pub max_active_commitments: usize,
    pub allow_browse: bool, pub allow_prepare: bool,
    pub ask_claim: bool, pub ask_submit: bool, pub ask_fund: bool,
    pub ask_accept: bool, pub ask_reject: bool, pub ask_release: bool,
    pub allow_stake: bool, pub allow_paid_bids: bool,
}
pub type DeviceGrant = TaskmarketGrant;

impl Default for TaskmarketGrant {
    fn default() -> Self {
        Self {
            allowed_categories: ["data-cleaning", "json-extraction", "csv-normalization", "text-summary"].into_iter().map(str::to_string).collect(),
            rolling_fee_allowance_micro_usd: 500_000, fee_spent_micro_usd: 0, expires_at: None, max_active_commitments: 1,
            allow_browse: true, allow_prepare: true,
            ask_claim: true, ask_submit: true, ask_fund: true, ask_accept: true, ask_reject: true, ask_release: true,
            allow_stake: false, allow_paid_bids: false,
        }
    }
}

impl TaskmarketGrant {
    pub fn policy_for(&self, action: ActionKind) -> ActionPolicy {
        match action {
            ActionKind::Browse => if self.allow_browse { ActionPolicy::Allowed } else { ActionPolicy::Ask },
            ActionKind::Prepare => if self.allow_prepare { ActionPolicy::Allowed } else { ActionPolicy::Ask },
            ActionKind::Claim | ActionKind::Submit | ActionKind::Fund | ActionKind::Accept | ActionKind::Reject | ActionKind::Release => ActionPolicy::Ask,
            ActionKind::Stake | ActionKind::PaidBid => ActionPolicy::Unsupported,
            ActionKind::Withdraw | ActionKind::BroadenAuthority => ActionPolicy::OwnerOnly,
        }
    }
    pub fn fee_allowance(&self) -> FeeAllowance {
        FeeAllowance { rolling_limit_micro_usd: self.rolling_fee_allowance_micro_usd, spent_micro_usd: self.fee_spent_micro_usd, expires_at: self.expires_at }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalletIdentity { pub wallet_address: Option<String>, pub single_authoritative_computer: bool, pub dedicated_taskmarket_wallet: bool }
impl Default for WalletIdentity {
    fn default() -> Self { Self { wallet_address: None, single_authoritative_computer: true, dedicated_taskmarket_wallet: true } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeeAllowance { pub rolling_limit_micro_usd: u64, pub spent_micro_usd: u64, pub expires_at: Option<DateTime<Utc>> }
impl FeeAllowance {
    pub fn remaining_micro_usd(&self) -> u64 { self.rolling_limit_micro_usd.saturating_sub(self.spent_micro_usd) }
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool { self.expires_at.is_some_and(|exp| now >= exp) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EscrowDecisionAuthority { pub require_per_task_approval: bool, pub max_single_escrow_micro_usd: u64 }
impl Default for EscrowDecisionAuthority {
    fn default() -> Self { Self { require_per_task_approval: true, max_single_escrow_micro_usd: 25_000_000 } }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAuthority {
    pub project_id: Option<String>, pub budget_expires_at: Option<DateTime<Utc>>,
    pub revoked: bool, pub active_task_ids: BTreeSet<String>,
}
impl ProjectAuthority {
    pub fn allows_new_work(&self, now: DateTime<Utc>) -> Result<(), TaskmarketError> {
        if self.revoked { return Err(TaskmarketError::AuthorizationDenied("project authority revoked".into())); }
        if self.budget_expires_at.is_some_and(|exp| now >= exp) {
            return Err(TaskmarketError::AuthorizationDenied("project budget expired for new work".into()));
        }
        Ok(())
    }
    pub fn allows_existing_task(&self, task_id: &str) -> Result<(), TaskmarketError> {
        if self.revoked {
            return Err(TaskmarketError::AuthorizationDenied(format!("project authority revoked; task '{task_id}' requires owner review")));
        }
        Ok(())
    }
}

pub fn validate_actor_payment_match(worker_addr: &str, payer_addr: &str) -> Result<(), TaskmarketError> {
    let (w, p) = (worker_addr.trim(), payer_addr.trim());
    if !is_valid_evm_address(w) || !is_valid_evm_address(p) || !w.eq_ignore_ascii_case(p) {
        return Err(TaskmarketError::WalletMismatch { worker: w.into(), payer: p.into() });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WithdrawalPin { pub chain_id: u64, pub pinned_address: String, pub pinned_at: DateTime<Utc> }

pub fn verify_withdrawal_destination(
    pins: &BTreeMap<u64, WithdrawalPin>, chain_id: u64, server_reported: Option<&str>,
) -> Result<String, TaskmarketError> {
    let pin = pins.get(&chain_id).ok_or_else(|| TaskmarketError::WithdrawalPinMismatch {
        chain_id, expected: "(unpinned)".into(), reported: server_reported.unwrap_or("(none)").into(),
    })?;
    let rep = server_reported.map(str::trim).unwrap_or("");
    if !is_valid_evm_address(rep) || !pin.pinned_address.eq_ignore_ascii_case(rep) {
        return Err(TaskmarketError::WithdrawalPinMismatch {
            chain_id, expected: pin.pinned_address.clone(), reported: if rep.is_empty() { "(missing)".into() } else { rep.into() },
        });
    }
    Ok(pin.pinned_address.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PendingActionKind { ClaimTask, SubmitWork, AcceptSubmission, ReleaseTask, RejectDelivery, CheckStatus, ReviewWithdrawal, Unknown }
impl PendingActionKind {
    /// Strict allowlist mapping `pendingActions.command` to safe UI actions (never shell execution).
    pub fn parse(raw: &str) -> Self {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.strip_prefix("taskmarket ").unwrap_or(&norm).trim() {
            "claim" | "claim_task" | "claim-task" => Self::ClaimTask,
            "submit" | "submit_work" | "submit-work" | "upload" => Self::SubmitWork,
            "accept" | "accept_submission" | "accept-submission" => Self::AcceptSubmission,
            "release" | "release_task" | "release-task" => Self::ReleaseTask,
            "reject" | "reject_delivery" | "reject-delivery" => Self::RejectDelivery,
            "status" | "check_status" | "inspect" | "get" => Self::CheckStatus,
            "withdraw" | "withdrawal" | "set_withdrawal_address" => Self::ReviewWithdrawal,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionContext {
    pub category: String, pub active_commitments: usize, pub local_model_ready: bool,
    pub free_disk_mb: u64, pub required_disk_mb: u64,
    pub deadline_remaining_secs: u64, pub min_deadline_secs: u64, pub stake_required_micro_usd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionDecision { pub admitted: bool, pub reasons: Vec<String> }

pub fn evaluate_admission(cfg: &TaskmarketConfig, ctx: &AdmissionContext, now: DateTime<Utc>) -> AdmissionDecision {
    let mut r = Vec::new();
    if !cfg.enabled { r.push("Taskmarket is disabled".into()); }
    if cfg.paused { r.push("Earning is paused (active commitments remain intact)".into()); }
    if let Err(e) = validate_network_gate(cfg.security_profile, cfg.tor_socks_port, cfg.require_tor) { r.push(e.to_string()); }
    if cfg.wallet.wallet_address.as_deref().is_none_or(|a| !is_valid_evm_address(a)) { r.push("Dedicated wallet address not configured".into()); }
    if !cfg.grant.allowed_categories.contains(&ctx.category) { r.push(format!("Category '{}' not allowlisted", ctx.category)); }
    if let Err(e) = cfg.project_authority.allows_new_work(now) { r.push(e.to_string()); }
    if cfg.grant.fee_allowance().is_expired(now) { r.push("Device grant fee allowance expired".into()); }
    if ctx.active_commitments >= cfg.grant.max_active_commitments { r.push("Active commitment limit reached".into()); }
    if !ctx.local_model_ready { r.push("Required local model not ready".into()); }
    if ctx.free_disk_mb < ctx.required_disk_mb { r.push("Insufficient disk space".into()); }
    if ctx.deadline_remaining_secs < ctx.min_deadline_secs { r.push("Task deadline too tight".into()); }
    if ctx.stake_required_micro_usd > 0 { r.push("Staked tasks are unsupported in v1".into()); }
    AdmissionDecision { admitted: r.is_empty(), reasons: r }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskmarketConfig {
    pub enabled: bool, pub paused: bool, pub adapter: AdapterKind, pub base_url: String, pub chain_id: u64,
    pub security_profile: SecurityProfile, pub require_tor: bool, pub tor_socks_port: Option<u16>,
    pub compute_policy: ComputePolicy, pub wallet: WalletIdentity, pub grant: TaskmarketGrant,
    pub escrow_authority: EscrowDecisionAuthority, pub project_authority: ProjectAuthority,
    pub withdrawal_pins: BTreeMap<u64, WithdrawalPin>,
    pub bundled_cli_path: Option<PathBuf>, pub bundled_cli_wallet_dir: Option<PathBuf>,
}

impl Default for TaskmarketConfig {
    fn default() -> Self {
        Self {
            enabled: false, paused: false, adapter: AdapterKind::DirectApi,
            base_url: TASKMARKET_DEFAULT_BASE_URL.into(), chain_id: TASKMARKET_TEST_CHAIN_ID,
            security_profile: SecurityProfile::LocalOnly, require_tor: true, tor_socks_port: None,
            compute_policy: ComputePolicy::LocalOnly, wallet: WalletIdentity::default(),
            grant: TaskmarketGrant::default(), escrow_authority: EscrowDecisionAuthority::default(),
            project_authority: ProjectAuthority::default(), withdrawal_pins: BTreeMap::new(),
            bundled_cli_path: None, bundled_cli_wallet_dir: None,
        }
    }
}

impl TaskmarketConfig {
    pub fn network_gate_status(&self) -> NetworkGateStatus {
        let res = validate_network_gate(self.security_profile, self.tor_socks_port, self.require_tor);
        NetworkGateStatus {
            allowed: res.is_ok(), security_profile: self.security_profile, require_tor: self.require_tor,
            tor_socks_port: self.tor_socks_port, compute_policy: self.compute_policy, reason: res.err().map(|e| e.to_string()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskmarketConfigPatch {
    pub enabled: Option<bool>, pub paused: Option<bool>, pub adapter: Option<AdapterKind>,
    pub base_url: Option<String>, pub chain_id: Option<u64>, pub security_profile: Option<SecurityProfile>,
    pub require_tor: Option<bool>, pub tor_socks_port: Option<Option<u16>>, pub compute_policy: Option<ComputePolicy>,
    pub wallet_address: Option<Option<String>>,
    pub bundled_cli_path: Option<Option<PathBuf>>, pub bundled_cli_wallet_dir: Option<Option<PathBuf>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceGrantPatch {
    pub allowed_categories: Option<BTreeSet<String>>, pub rolling_fee_allowance_micro_usd: Option<u64>,
    pub expires_at: Option<Option<DateTime<Utc>>>, pub max_active_commitments: Option<usize>,
}

// ---- Durable Operation Journal & Crash-Safe Paid-Write Recovery ----

fn load_json_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T, TaskmarketError> {
    if !path.exists() { return Ok(T::default()); }
    let b = std::fs::read(path).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("read {}: {e}", path.display())))?;
    serde_json::from_slice(&b).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("parse {}: {e}", path.display())))
}

fn write_json<T: Serialize + ?Sized>(path: &Path, val: &T) -> Result<(), TaskmarketError> {
    let b = serde_json::to_vec_pretty(val).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?;
    storage::write_owner_only_atomically(path, &b)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write {}: {e}", path.display())))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum OpKind { CreateTask, ClaimTask, SubmitWork, AcceptSubmission, ReleaseTask, RejectDelivery, SetWithdrawalAddress, Withdraw }
impl OpKind {
    pub const fn action_kind(self) -> ActionKind {
        match self {
            Self::CreateTask => ActionKind::Fund, Self::ClaimTask => ActionKind::Claim, Self::SubmitWork => ActionKind::Submit,
            Self::AcceptSubmission => ActionKind::Accept, Self::ReleaseTask => ActionKind::Release,
            Self::RejectDelivery => ActionKind::Reject, Self::SetWithdrawalAddress | Self::Withdraw => ActionKind::Withdraw,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum OpPhase { Prepared, Approved, ChallengeRequested, PaymentSigned, Dispatched, Reconciling, Completed, Failed, Cancelled }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum OutcomeTrack { #[default] NotStarted, Pending, Confirmed, Uncertain, Failed, NotApplicable }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TaskmarketOperation {
    pub op_id: Uuid, pub kind: OpKind, pub phase: OpPhase, pub chain_id: u64,
    pub task_id: Option<String>, pub worker_address: Option<String>, pub submission_id: Option<String>,
    pub artifact_id: Option<String>, pub approved_artifact_sha256: Option<String>,
    pub idempotency_key: String, pub request_method: String, pub request_path: String, pub request_body_json: String,
    pub approval_summary: String, pub exact_effect: String,
    pub approved_by_human: bool, pub approved_at: Option<DateTime<Utc>>,
    pub approved_max_micro_usd: u64, pub escrow_micro_usd: u64, pub fee_ceiling_micro_usd: u64,
    pub spend_reservation_id: Option<Uuid>, pub payment_credential_hash: Option<String>, pub payment_tx_hash: Option<String>,
    pub payment_outcome: OutcomeTrack, pub task_action_outcome: OutcomeTrack,
    pub indexing_outcome: OutcomeTrack, pub refund_outcome: OutcomeTrack,
    pub user_message: Option<String>, pub last_error: Option<String>, pub response_json: Option<Value>,
    pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc>,
}

impl TaskmarketOperation {
    fn set_reconciling(&mut self, payment_uncertain: bool, reason: Option<String>) {
        self.phase = OpPhase::Reconciling;
        if payment_uncertain { self.payment_outcome = OutcomeTrack::Uncertain; }
        self.task_action_outcome = OutcomeTrack::Uncertain;
        self.user_message = Some(RECONCILING_USER_MESSAGE.into());
        if reason.is_some() { self.last_error = reason; }
        self.updated_at = Utc::now();
    }
    fn set_failed(&mut self, payment_failed: bool, err: String) {
        self.phase = OpPhase::Failed;
        if payment_failed { self.payment_outcome = OutcomeTrack::Failed; } else { self.task_action_outcome = OutcomeTrack::Failed; }
        self.last_error = Some(err);
        self.updated_at = Utc::now();
    }
}

pub struct TaskmarketJournal { path: PathBuf, operations: Vec<TaskmarketOperation> }
impl TaskmarketJournal {
    pub fn open(path: PathBuf) -> Result<Self, TaskmarketError> {
        let mut operations: Vec<TaskmarketOperation> = load_json_or_default(&path)?;
        let mut changed = false;
        for op in &mut operations {
            if matches!(op.phase, OpPhase::PaymentSigned | OpPhase::Dispatched) {
                op.set_reconciling(true, None);
                changed = true;
            }
        }
        let j = Self { path, operations };
        if changed { write_json(&j.path, &j.operations)?; }
        Ok(j)
    }
    pub fn operations(&self) -> &[TaskmarketOperation] { &self.operations }
    pub fn get(&self, op_id: Uuid) -> Option<&TaskmarketOperation> { self.operations.iter().find(|o| o.op_id == op_id) }
    pub fn upsert_and_persist(&mut self, op: TaskmarketOperation) -> Result<(), TaskmarketError> {
        let mut cand = self.operations.clone();
        if let Some(s) = cand.iter_mut().find(|o| o.op_id == op.op_id) { *s = op; } else { cand.insert(0, op); }
        write_json(&self.path, &cand)?;
        self.operations = cand;
        Ok(())
    }
}

// ---- Isolated Artifact Pipeline & Narrow Structured Checks ----

/// Structurally isolated worker context: zero wallet keys, auth proofs, payment credentials, or host shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTaskContext {
    pub task_id: String, pub instructions: String, pub input_files: Vec<PathBuf>,
    pub workspace_dir: PathBuf, pub approved_tools: Vec<String>, pub max_output_bytes: u64, pub timeout_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerificationLevel { LocalBytesChecked, ApiManifestMatched, ChainCommitmentVerified }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskCheckSpec {
    JsonValid,
    JsonRequiredKeys { keys: Vec<String> },
    CsvNormalized { expected_headers: Vec<String>, min_rows: Option<usize>, max_rows: Option<usize> },
    RowCountRange { min_rows: usize, max_rows: usize },
    FileSizeBounds { min_bytes: u64, max_bytes: u64 },
    NonEmptyText,
    CommandCheck { command: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus { Passed, Failed, Unsupported }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult { pub check: String, pub status: CheckStatus, pub detail: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport { pub passed: bool, pub has_unsupported: bool, pub results: Vec<CheckResult>, pub checked_at: DateTime<Utc> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedArtifact {
    pub artifact_id: String, pub task_id: String, pub file_name: String, pub mime_type: String,
    pub role: String, pub staged_path: PathBuf, pub size_bytes: u64, pub frozen_sha256: String,
    pub check_report: CheckReport, pub verification_level: VerificationLevel,
    pub uploaded_key: Option<String>, pub created_at: DateTime<Utc>,
}

pub fn sha256_hex_bytes(bytes: &[u8]) -> String { hex::encode(Sha256::digest(bytes)) }

fn chk(check: &str, ok: bool, detail: impl Into<String>) -> CheckResult {
    CheckResult { check: check.into(), status: if ok { CheckStatus::Passed } else { CheckStatus::Failed }, detail: detail.into() }
}

pub fn run_narrow_checks(bytes: &[u8], specs: &[TaskCheckSpec]) -> CheckReport {
    let results: Vec<CheckResult> = specs.iter().map(|spec| match spec {
        TaskCheckSpec::JsonValid => match serde_json::from_slice::<Value>(bytes) {
            Ok(_) => chk("jsonValid", true, "Valid JSON"),
            Err(e) => chk("jsonValid", false, format!("Invalid JSON: {e}")),
        },
        TaskCheckSpec::JsonRequiredKeys { keys } => match serde_json::from_slice::<Value>(bytes) {
            Ok(Value::Object(m)) => {
                let miss: Vec<&String> = keys.iter().filter(|k| !m.contains_key(*k)).collect();
                chk("jsonRequiredKeys", miss.is_empty(), if miss.is_empty() { format!("All {} keys present", keys.len()) } else { format!("Missing: {miss:?}") })
            }
            Ok(_) => chk("jsonRequiredKeys", false, "JSON root is not an object"),
            Err(e) => chk("jsonRequiredKeys", false, format!("Invalid JSON: {e}")),
        },
        TaskCheckSpec::CsvNormalized { expected_headers, min_rows, max_rows } => match std::str::from_utf8(bytes) {
            Err(e) => chk("csvNormalized", false, format!("Invalid UTF-8: {e}")),
            Ok(t) => {
                let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
                if lines.is_empty() { chk("csvNormalized", false, "Empty CSV") } else {
                    let hdrs: Vec<String> = lines[0].split(',').map(|s| s.trim().into()).collect();
                    let rows = lines.len().saturating_sub(1);
                    let ok = (expected_headers.is_empty() || &hdrs == expected_headers)
                        && !lines[1..].iter().any(|l| l.split(',').count() != hdrs.len())
                        && min_rows.is_none_or(|m| rows >= m) && max_rows.is_none_or(|m| rows <= m);
                    chk("csvNormalized", ok, format!("CSV ({rows} data rows)"))
                }
            }
        },
        TaskCheckSpec::RowCountRange { min_rows, max_rows } => {
            let rows = std::str::from_utf8(bytes).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
            chk("rowCountRange", rows >= *min_rows && rows <= *max_rows, format!("{rows} rows"))
        }
        TaskCheckSpec::FileSizeBounds { min_bytes, max_bytes } => {
            let sz = bytes.len() as u64;
            chk("fileSizeBounds", sz >= *min_bytes && sz <= *max_bytes, format!("{sz} bytes"))
        }
        TaskCheckSpec::NonEmptyText => {
            let ok = std::str::from_utf8(bytes).is_ok_and(|s| !s.trim().is_empty());
            chk("nonEmptyText", ok, if ok { "Non-empty UTF-8" } else { "Empty or non-UTF8" })
        }
        TaskCheckSpec::CommandCheck { command } => CheckResult {
            check: "commandCheck".into(), status: CheckStatus::Unsupported,
            detail: format!("Isolated runner unavailable; refusing host shell for '{command}'"),
        },
    }).collect();
    let has_unsupported = results.iter().any(|r| r.status == CheckStatus::Unsupported);
    let passed = results.iter().all(|r| r.status == CheckStatus::Passed);
    CheckReport { passed, has_unsupported, results, checked_at: Utc::now() }
}

pub fn stage_and_check_artifact(
    staging_dir: &Path, task_id: &str, source_path: &Path, file_name: &str, mime_type: &str, role: &str, specs: &[TaskCheckSpec],
) -> Result<StagedArtifact, TaskmarketError> {
    let bytes = std::fs::read(source_path).map_err(|e| TaskmarketError::InvalidState(format!("read {}: {e}", source_path.display())))?;
    let artifact_id = Uuid::new_v4().to_string();
    let safe: String = file_name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    let staged_path = staging_dir.join(format!("{artifact_id}-{safe}"));
    storage::write_owner_only_atomically(&staged_path, &bytes).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("stage artifact: {e}")))?;
    Ok(StagedArtifact {
        artifact_id, task_id: task_id.into(), file_name: file_name.into(), mime_type: mime_type.into(), role: role.into(),
        staged_path, size_bytes: bytes.len() as u64, frozen_sha256: sha256_hex_bytes(&bytes),
        check_report: run_narrow_checks(&bytes, specs), verification_level: VerificationLevel::LocalBytesChecked,
        uploaded_key: None, created_at: Utc::now(),
    })
}

pub fn verify_approval_freshness(artifact: &StagedArtifact, approved_sha256: &str) -> Result<Vec<u8>, TaskmarketError> {
    let bytes = std::fs::read(&artifact.staged_path).map_err(|e| TaskmarketError::InvalidState(format!("read staged: {e}")))?;
    let actual = sha256_hex_bytes(&bytes);
    if actual != artifact.frozen_sha256 || actual != approved_sha256 {
        return Err(TaskmarketError::ArtifactModified { expected_sha256: approved_sha256.into(), actual_sha256: actual });
    }
    Ok(bytes)
}

// ---- Wire DTOs, Signer & Replaceable TaskmarketAdapter ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFilter {
    pub chain_id: Option<u64>, pub status: Option<String>, pub mode: Option<String>,
    pub limit: Option<u32>, pub cursor: Option<String>, pub requester: Option<String>,
    pub worker: Option<String>, pub tags: Option<String>, pub q: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerAuth { pub address: String, pub signature: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentChallenge {
    pub raw_header: Option<String>, pub amount_micro_usd: u64, pub recipient: Option<String>,
    pub chain_id: Option<u64>, pub asset: Option<String>, pub raw_body: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum WriteOutcome { Completed { status: u16, body: Value }, PaymentRequired { challenge: PaymentChallenge } }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadUrlRequest {
    pub worker_address: String, pub signature: String, pub file_name: String,
    pub mime_type: String, pub size_bytes: u64, pub role: String, pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadUrlResponse { pub upload_url: String, pub object_key: String, #[serde(default)] pub headers: BTreeMap<String, String> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketEvent {
    pub id: String, pub kind: String, pub task_id: Option<String>, pub address: Option<String>,
    pub chain_id: Option<u64>, pub created_at: Option<String>, #[serde(default)] pub payload: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsPage { pub events: Vec<MarketEvent>, pub next_cursor: Option<String> }

pub trait PaymentSigner: Send + Sync {
    fn payer_address(&self) -> &str;
    fn sign_payment(&self, challenge: &PaymentChallenge, idempotency_key: &str) -> Result<String, TaskmarketError>;
}

pub struct EvmSecp256k1Signer { address: String, private_key_hex: Zeroizing<String> }
impl EvmSecp256k1Signer {
    fn decode_key(key_hex: &str) -> Result<SigningKey, TaskmarketError> {
        let raw = Zeroizing::new(hex::decode(key_hex.trim().trim_start_matches("0x")).map_err(|e| TaskmarketError::Adapter(format!("bad hex: {e}")))?);
        SigningKey::from_slice(&raw).map_err(|e| TaskmarketError::Adapter(format!("bad secp256k1 key: {e}")))
    }
    pub fn from_private_key_hex(private_key_hex: String) -> Result<Self, TaskmarketError> {
        let key_z = Zeroizing::new(private_key_hex);
        let address = derive_eip55_address(&Self::decode_key(&key_z)?);
        Ok(Self { address, private_key_hex: key_z })
    }
    pub fn sign_message(&self, message: &str) -> Result<String, TaskmarketError> {
        let sk = Self::decode_key(&self.private_key_hex)?;
        let digest = keccak256(format!("\x19Ethereum Signed Message:\n{}{}", message.len(), message).as_bytes());
        let (sig, rec) = sk.sign_prehash_recoverable(&digest).map_err(|e| TaskmarketError::Adapter(format!("sign: {e}")))?;
        let mut out = [0u8; 65];
        out[..64].copy_from_slice(&sig.to_bytes());
        out[64] = rec.to_byte() + 27;
        Ok(format!("0x{}", hex::encode(out)))
    }
    pub fn caller_auth(&self, purpose: &str) -> Result<CallerAuth, TaskmarketError> {
        Ok(CallerAuth { address: self.address.clone(), signature: self.sign_message(purpose)? })
    }
}

impl PaymentSigner for EvmSecp256k1Signer {
    fn payer_address(&self) -> &str { &self.address }
    fn sign_payment(&self, c: &PaymentChallenge, idem: &str) -> Result<String, TaskmarketError> {
        let cid = c.chain_id.unwrap_or(TASKMARKET_TEST_CHAIN_ID);
        let sig = self.sign_message(&format!("taskmarket:pay:{}:{cid}:{}:{idem}", self.address, c.amount_micro_usd))?;
        let env = json!({ "payer": self.address, "chainId": cid, "amountMicroUsd": c.amount_micro_usd, "recipient": c.recipient, "idempotencyKey": idem, "signature": sig });
        Ok(base64::engine::general_purpose::STANDARD.encode(env.to_string().as_bytes()))
    }
}

pub trait TaskmarketAdapter: Send + Sync {
    fn health(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>>;
    fn terms_bounds(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>>;
    fn list_tasks<'a>(&'a self, filter: &'a TaskFilter, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>>;
    fn get_task<'a>(&'a self, task_id: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>>;
    fn post_paid_write<'a>(&'a self, path: &'a str, idempotency_key: &'a str, body_json: &'a str, payment_signature: Option<&'a str>, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<WriteOutcome, TaskmarketError>>;
    fn request_upload_url<'a>(&'a self, task_id: &'a str, idempotency_key: &'a str, req: &'a UploadUrlRequest) -> BoxFuture<'a, Result<UploadUrlResponse, TaskmarketError>>;
    fn upload_presigned<'a>(&'a self, presigned_url: &'a str, mime_type: &'a str, extra_headers: &'a BTreeMap<String, String>, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), TaskmarketError>>;
    fn list_submissions<'a>(&'a self, task_id: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>>;
    fn get_submission_manifest<'a>(&'a self, task_id: &'a str, submission_id: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>>;
    #[allow(clippy::too_many_arguments)]
    fn poll_ecosystem_events<'a>(&'a self, since: Option<&'a str>, after: Option<&'a str>, limit: u32, chain_id: Option<u64>, address: Option<&'a str>, task_id: Option<&'a str>, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<EventsPage, TaskmarketError>>;
    fn get_task_market_events<'a>(&'a self, task_id: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>>;
    fn get_withdrawal_address<'a>(&'a self, chain_id: u64, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Option<String>, TaskmarketError>>;
}

pub struct DirectApiAdapter { base_url: String, client: reqwest::Client, max_429_retries: u8 }
impl DirectApiAdapter {
    pub fn new(base_url: impl Into<String>, profile: SecurityProfile, tor_socks_port: Option<u16>, require_tor: bool) -> Result<Self, TaskmarketError> {
        Ok(Self { base_url: base_url.into().trim_end_matches('/').into(), client: build_isolated_http_client(profile, tor_socks_port, require_tor)?, max_429_retries: 2 })
    }
    fn url(&self, path: &str) -> String { format!("{}/{}", self.base_url, path.trim_start_matches('/')) }
    fn with_auth(mut rb: reqwest::RequestBuilder, auth: Option<&CallerAuth>) -> reqwest::RequestBuilder {
        if let Some(a) = auth { rb = rb.header(HEADER_CALLER_ADDRESS, &a.address).header(HEADER_CALLER_SIGNATURE, &a.signature); }
        rb
    }
    async fn send_429(&self, build: impl Fn() -> reqwest::RequestBuilder) -> Result<reqwest::Response, TaskmarketError> {
        let mut n = 0u8;
        loop {
            let resp = build().send().await.map_err(|e| TaskmarketError::TransportAmbiguous(e.to_string()))?;
            if resp.status().as_u16() == 429 && n < self.max_429_retries {
                let s = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(1u64 << n).min(2);
                n += 1;
                tokio::time::sleep(Duration::from_secs(s)).await;
                continue;
            }
            return Ok(resp);
        }
    }
    async fn get_json(&self, path: &str, query: Vec<(&str, String)>, auth: Option<&CallerAuth>) -> Result<Value, TaskmarketError> {
        let url = self.url(path);
        let resp = self.send_429(|| Self::with_auth(self.client.get(&url).query(&query), auth)).await?;
        let st = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !st.is_success() { return Err(TaskmarketError::Http(format!("GET {path} -> HTTP {}: {body}", st.as_u16()))); }
        Ok(body)
    }
    fn parse_402(headers: &HeaderMap, body: Value) -> PaymentChallenge {
        let raw_header = headers.get("payment-required").or_else(|| headers.get("www-authenticate")).and_then(|v| v.to_str().ok()).map(str::to_string);
        let first_acc = body.get("accepts").and_then(Value::as_array).and_then(|a| a.first());
        let amount_micro_usd = body.get("amountMicroUsd").and_then(Value::as_u64)
            .or_else(|| body.get("maxAmountRequired").and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok())))
            .or_else(|| first_acc?.get("maxAmountRequired")?.as_str()?.parse().ok()).unwrap_or(0);
        let recipient = body.get("recipient").or_else(|| body.get("payTo")).and_then(Value::as_str)
            .or_else(|| first_acc?.get("payTo")?.as_str()).map(str::to_string);
        let chain_id = body.get("chainId").and_then(Value::as_u64)
            .or_else(|| first_acc?.get("network")?.as_str()?.strip_prefix("eip155:")?.parse().ok());
        let asset = body.get("asset").and_then(Value::as_str).map(str::to_string);
        PaymentChallenge { raw_header, amount_micro_usd, recipient, chain_id, asset, raw_body: body }
    }
}

fn push_opt<T: ToString>(q: &mut Vec<(&'static str, String)>, k: &'static str, v: Option<T>) {
    if let Some(val) = v { q.push((k, val.to_string())); }
}

impl TaskmarketAdapter for DirectApiAdapter {
    fn health(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>> { Box::pin(async move { self.get_json("/health", vec![], None).await }) }
    fn terms_bounds(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>> { Box::pin(async move { self.get_json("/tasks/terms-bounds", vec![], None).await }) }
    fn list_tasks<'a>(&'a self, f: &'a TaskFilter, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move {
            let mut q = Vec::new();
            push_opt(&mut q, "chainId", f.chain_id); push_opt(&mut q, "status", f.status.as_deref());
            push_opt(&mut q, "mode", f.mode.as_deref()); push_opt(&mut q, "limit", f.limit);
            push_opt(&mut q, "cursor", f.cursor.as_deref()); push_opt(&mut q, "requester", f.requester.as_deref());
            push_opt(&mut q, "worker", f.worker.as_deref()); push_opt(&mut q, "tags", f.tags.as_deref());
            push_opt(&mut q, "q", f.q.as_deref());
            self.get_json("/tasks", q, auth).await
        })
    }
    fn get_task<'a>(&'a self, id: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.get_json(&format!("/tasks/{id}"), vec![], auth).await })
    }
    fn post_paid_write<'a>(&'a self, path: &'a str, idem: &'a str, body_json: &'a str, pay_sig: Option<&'a str>, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<WriteOutcome, TaskmarketError>> {
        Box::pin(async move {
            let url = self.url(path);
            let resp = self.send_429(|| {
                let mut rb = self.client.post(&url).header(CONTENT_TYPE, "application/json").header(HEADER_IDEMPOTENCY_KEY, idem).body(body_json.to_string());
                if let Some(sig) = pay_sig { rb = rb.header(HEADER_PAYMENT_SIGNATURE, sig); }
                Self::with_auth(rb, auth)
            }).await?;
            let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
            let text = resp.text().await.map_err(|e| TaskmarketError::TransportAmbiguous(e.to_string()))?;
            let body: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
            if status == 402 { return Ok(WriteOutcome::PaymentRequired { challenge: Self::parse_402(&headers, body) }); }
            if (200..300).contains(&status) { return Ok(WriteOutcome::Completed { status, body }); }
            Err(TaskmarketError::Http(format!("POST {path} -> HTTP {status}: {body}")))
        })
    }
    fn request_upload_url<'a>(&'a self, tid: &'a str, idem: &'a str, req: &'a UploadUrlRequest) -> BoxFuture<'a, Result<UploadUrlResponse, TaskmarketError>> {
        Box::pin(async move {
            let s = serde_json::to_string(req).map_err(|e| TaskmarketError::Adapter(e.to_string()))?;
            match self.post_paid_write(&format!("/tasks/{tid}/submissions/request-upload-url"), idem, &s, None, None).await? {
                WriteOutcome::Completed { body, .. } => serde_json::from_value(body).map_err(|e| TaskmarketError::Http(format!("bad upload resp: {e}"))),
                WriteOutcome::PaymentRequired { .. } => Err(TaskmarketError::Http("unexpected 402 on request-upload-url".into())),
            }
        })
    }
    fn upload_presigned<'a>(&'a self, url: &'a str, mime: &'a str, extra: &'a BTreeMap<String, String>, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), TaskmarketError>> {
        Box::pin(async move {
            let resp = self.client.put(url).headers(build_presigned_put_headers(mime, extra)?).body(bytes).send().await
                .map_err(|e| TaskmarketError::Http(format!("PUT presigned: {e}")))?;
            if !resp.status().is_success() { return Err(TaskmarketError::Http(format!("PUT presigned -> HTTP {}", resp.status().as_u16()))); }
            Ok(())
        })
    }
    fn list_submissions<'a>(&'a self, tid: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.get_json(&format!("/tasks/{tid}/submissions"), vec![], auth).await })
    }
    fn get_submission_manifest<'a>(&'a self, tid: &'a str, sid: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.get_json(&format!("/tasks/{tid}/submissions/{sid}/manifest"), vec![], auth).await })
    }
    fn poll_ecosystem_events<'a>(&'a self, since: Option<&'a str>, after: Option<&'a str>, limit: u32, cid: Option<u64>, addr: Option<&'a str>, tid: Option<&'a str>, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<EventsPage, TaskmarketError>> {
        Box::pin(async move {
            let mut q = vec![("limit", limit.to_string())];
            push_opt(&mut q, "since", since); push_opt(&mut q, "after", after); push_opt(&mut q, "chainId", cid);
            push_opt(&mut q, "address", addr); push_opt(&mut q, "taskId", tid);
            let val = self.get_json("/ecosystem/events", q, auth).await?;
            let events = val.get("events").cloned().map(serde_json::from_value).transpose().map_err(|e| TaskmarketError::Http(format!("events: {e}")))?.unwrap_or_default();
            let next_cursor = val.get("nextCursor").or_else(|| val.get("cursor")).and_then(Value::as_str).map(str::to_string);
            Ok(EventsPage { events, next_cursor })
        })
    }
    fn get_task_market_events<'a>(&'a self, tid: &'a str, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.get_json(&format!("/market-events/tasks/{tid}"), vec![], auth).await })
    }
    fn get_withdrawal_address<'a>(&'a self, cid: u64, auth: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Option<String>, TaskmarketError>> {
        Box::pin(async move {
            let v = self.get_json("/wallet/withdrawal-address", vec![("chainId", cid.to_string())], auth).await?;
            Ok(v.get("withdrawalAddress").or_else(|| v.get("address")).and_then(Value::as_str).map(str::to_string))
        })
    }
}

pub struct BundledCliAdapter {
    pub cli_path: PathBuf, pub wallet_dir: PathBuf, pub base_url: String,
    pub max_debit_ceiling_micro_usd: u64, pub security_profile: SecurityProfile,
    pub tor_socks_port: Option<u16>, pub require_tor: bool,
}

impl BundledCliAdapter {
    pub fn validate_subcommand(sub: &str) -> Result<(), TaskmarketError> {
        if !BUNDLED_CLI_ALLOWLIST.contains(&sub) { return Err(TaskmarketError::AuthorizationDenied(format!("CLI subcommand '{sub}' not allowlisted"))); }
        Ok(())
    }
    pub fn validate_isolated_wallet_dir(wallet_dir: &Path, worker_workspace: &Path) -> Result<(), TaskmarketError> {
        if wallet_dir.starts_with(worker_workspace) || worker_workspace.starts_with(wallet_dir) {
            return Err(TaskmarketError::AuthorizationDenied("CLI wallet dir must be isolated from worker workspace".into()));
        }
        Ok(())
    }
    pub async fn run_subcommand(&self, sub: &str, args: &[String], idem: Option<&str>, debit: u64) -> Result<Value, TaskmarketError> {
        validate_network_gate(self.security_profile, self.tor_socks_port, self.require_tor)?;
        Self::validate_subcommand(sub)?;
        if debit > self.max_debit_ceiling_micro_usd {
            return Err(TaskmarketError::SpendGuardRejected(format!("CLI debit {debit} > ceiling {}", self.max_debit_ceiling_micro_usd)));
        }
        let mut cmd = tokio::process::Command::new(&self.cli_path);
        cmd.env_clear().env("TASKMARKET_API_BASE", &self.base_url).env("TASKMARKET_WALLET_DIR", &self.wallet_dir).arg(sub).args(args);
        if let Ok(p) = std::env::var("PATH") { cmd.env("PATH", p); }
        if let Some(k) = idem { cmd.env("TASKMARKET_IDEMPOTENCY_KEY", k); }
        if self.require_tor {
            let p = build_isolated_tor_proxy_url(self.tor_socks_port.expect("validated"));
            cmd.env("ALL_PROXY", &p).env("HTTPS_PROXY", &p);
        }
        let out = cmd.output().await.map_err(|e| TaskmarketError::Adapter(format!("spawn cli: {e}")))?;
        if !out.status.success() { return Err(TaskmarketError::Adapter(format!("cli '{sub}' failed: {}", String::from_utf8_lossy(&out.stderr).trim()))); }
        serde_json::from_slice(&out.stdout).map_err(|e| TaskmarketError::Adapter(format!("cli '{sub}' json: {e}")))
    }
}

impl TaskmarketAdapter for BundledCliAdapter {
    fn health(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>> { Box::pin(async move { Ok(json!({ "adapter": "bundledCli", "cliPath": self.cli_path })) }) }
    fn terms_bounds(&self) -> BoxFuture<'_, Result<Value, TaskmarketError>> { Box::pin(async move { self.run_subcommand("list", &["--terms-bounds".into()], None, 0).await }) }
    fn list_tasks<'a>(&'a self, f: &'a TaskFilter, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move {
            let mut a = vec!["--json".into()];
            if let Some(c) = f.chain_id { a.extend(["--chain-id".into(), c.to_string()]); }
            if let Some(s) = &f.status { a.extend(["--status".into(), s.clone()]); }
            self.run_subcommand("list", &a, None, 0).await
        })
    }
    fn get_task<'a>(&'a self, id: &'a str, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.run_subcommand("get", &["--task-id".into(), id.into(), "--json".into()], None, 0).await })
    }
    fn post_paid_write<'a>(&'a self, path: &'a str, idem: &'a str, body: &'a str, _: Option<&'a str>, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<WriteOutcome, TaskmarketError>> {
        Box::pin(async move {
            let sub = if path.ends_with("/claim") { "claim" } else if path.contains("/submissions") { "submit" }
                else if path.ends_with("/accept") { "accept" } else if path.ends_with("/release") { "release" }
                else if path.ends_with("/reject-delivery") { "reject" } else if path.contains("/withdraw") { "withdraw" }
                else { return Err(TaskmarketError::AuthorizationDenied(format!("unsupported CLI write path '{path}'"))); };
            let out = self.run_subcommand(sub, &["--body-json".into(), body.into()], Some(idem), 0).await?;
            Ok(WriteOutcome::Completed { status: 200, body: out })
        })
    }
    fn request_upload_url<'a>(&'a self, _: &'a str, _: &'a str, _: &'a UploadUrlRequest) -> BoxFuture<'a, Result<UploadUrlResponse, TaskmarketError>> {
        Box::pin(async { Err(TaskmarketError::Adapter("presigned upload handled internally by CLI submit".into())) })
    }
    fn upload_presigned<'a>(&'a self, _: &'a str, _: &'a str, _: &'a BTreeMap<String, String>, _: Vec<u8>) -> BoxFuture<'a, Result<(), TaskmarketError>> {
        Box::pin(async { Err(TaskmarketError::Adapter("presigned upload handled internally by CLI submit".into())) })
    }
    fn list_submissions<'a>(&'a self, id: &'a str, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.run_subcommand("get", &["--task-id".into(), id.into(), "--submissions".into()], None, 0).await })
    }
    fn get_submission_manifest<'a>(&'a self, tid: &'a str, sid: &'a str, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.run_subcommand("get", &["--task-id".into(), tid.into(), "--submission-id".into(), sid.into()], None, 0).await })
    }
    fn poll_ecosystem_events<'a>(&'a self, _: Option<&'a str>, after: Option<&'a str>, limit: u32, _: Option<u64>, _: Option<&'a str>, _: Option<&'a str>, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<EventsPage, TaskmarketError>> {
        Box::pin(async move {
            let mut a = vec!["--limit".into(), limit.to_string(), "--json".into()];
            if let Some(c) = after { a.extend(["--after".into(), c.into()]); }
            serde_json::from_value(self.run_subcommand("events", &a, None, 0).await?).map_err(|e| TaskmarketError::Adapter(e.to_string()))
        })
    }
    fn get_task_market_events<'a>(&'a self, id: &'a str, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Value, TaskmarketError>> {
        Box::pin(async move { self.run_subcommand("events", &["--task-id".into(), id.into(), "--json".into()], None, 0).await })
    }
    fn get_withdrawal_address<'a>(&'a self, cid: u64, _: Option<&'a CallerAuth>) -> BoxFuture<'a, Result<Option<String>, TaskmarketError>> {
        Box::pin(async move {
            let v = self.run_subcommand("withdraw", &["--inspect-address".into(), "--chain-id".into(), cid.to_string()], None, 0).await?;
            Ok(v.get("withdrawalAddress").and_then(Value::as_str).map(str::to_string))
        })
    }
}

// ---- HTTP Event Feed Consumer (Zero XMTP!) ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventFeedState {
    pub anchor_cursor: Option<String>, pub last_cursor: Option<String>,
    pub seen_event_ids: BTreeSet<String>, pub events: Vec<MarketEvent>,
    pub queued_notification_ids: Vec<String>, pub task_snapshots: BTreeMap<String, Value>,
}

impl EventFeedState {
    pub fn open(path: &Path) -> Result<Self, TaskmarketError> { load_json_or_default(path) }
    pub fn persist(&self, path: &Path) -> Result<(), TaskmarketError> { write_json(path, self) }
    /// Anchor cursor -> task snapshots -> replay `/ecosystem/events` -> dedupe -> atomic commit.
    pub async fn bootstrap_and_poll(
        &mut self, path: &Path, adapter: &dyn TaskmarketAdapter, chain_id: Option<u64>,
        address: Option<&str>, tracked_task_ids: &[String], auth: Option<&CallerAuth>,
    ) -> Result<Vec<MarketEvent>, TaskmarketError> {
        let mut cand = self.clone();
        if cand.anchor_cursor.is_none() {
            let p = adapter.poll_ecosystem_events(None, None, 1, chain_id, address, None, auth).await?;
            cand.anchor_cursor = p.next_cursor.or_else(|| Some("0".into()));
            for tid in tracked_task_ids {
                if let Ok(s) = adapter.get_task(tid, auth).await { cand.task_snapshots.insert(tid.clone(), s); }
            }
        }
        let cur = cand.last_cursor.clone().or_else(|| cand.anchor_cursor.clone());
        let page = adapter.poll_ecosystem_events(None, cur.as_deref(), 50, chain_id, address, None, auth).await?;
        let mut added = Vec::new();
        for ev in page.events {
            if cand.seen_event_ids.insert(ev.id.clone()) {
                cand.queued_notification_ids.push(ev.id.clone());
                cand.events.push(ev.clone());
                added.push(ev);
            }
        }
        if let Some(next) = page.next_cursor { cand.last_cursor = Some(next); }
        for tid in tracked_task_ids {
            if let Ok(s) = adapter.get_task(tid, auth).await { cand.task_snapshots.insert(tid.clone(), s); }
        }
        cand.persist(path)?;
        *self = cand;
        Ok(added)
    }
}

// ---- Stateful TaskmarketController ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareOpRequest {
    pub kind: OpKind, pub task_id: Option<String>, pub worker_address: Option<String>,
    pub submission_id: Option<String>, pub artifact_id: Option<String>, pub body: Value,
    #[serde(default)] pub escrow_micro_usd: u64, #[serde(default)] pub fee_ceiling_micro_usd: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskmarketCapabilities {
    pub browse: ActionPolicy, pub prepare: ActionPolicy, pub claim: ActionPolicy, pub submit: ActionPolicy,
    pub fund: ActionPolicy, pub accept: ActionPolicy, pub reject: ActionPolicy, pub release: ActionPolicy,
    pub stake: ActionPolicy, pub paid_bid: ActionPolicy, pub withdraw: ActionPolicy, pub xmtp_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskmarketSnapshot {
    pub config: TaskmarketConfig, pub network_gate: NetworkGateStatus, pub capabilities: TaskmarketCapabilities,
    pub operations: Vec<TaskmarketOperation>, pub artifacts: Vec<StagedArtifact>, pub events: Vec<MarketEvent>,
    pub queued_notification_ids: Vec<String>, pub spend_snapshot: SpendSnapshot,
    pub last_spend_persistence_error: Option<String>,
}

pub struct TaskmarketController {
    dir: PathBuf,
    pub config: TaskmarketConfig,
    pub journal: TaskmarketJournal,
    pub spend_ledger: SpendLedger,
    pub event_feed: EventFeedState,
    pub artifacts: BTreeMap<String, StagedArtifact>,
}

impl TaskmarketController {
    pub fn open(data_dir: PathBuf) -> Result<Self, TaskmarketError> {
        let dir = data_dir.join("taskmarket");
        Ok(Self {
            config: load_json_or_default(&dir.join("config.json"))?,
            journal: TaskmarketJournal::open(dir.join("journal.json"))?,
            spend_ledger: SpendLedger::open(Some(dir.join("spend-ledger.json")), 500),
            event_feed: EventFeedState::open(&dir.join("events.json"))?,
            artifacts: load_json_or_default(&dir.join("artifacts.json"))?,
            dir,
        })
    }

    fn save_json<T: Serialize>(&self, name: &str, v: &T) -> Result<(), TaskmarketError> { write_json(&self.dir.join(name), v) }

    pub fn save_config(&self) -> Result<(), TaskmarketError> { self.save_json("config.json", &self.config) }

    pub fn update_config(&mut self, p: TaskmarketConfigPatch) -> Result<(), TaskmarketError> {
        if let Some(v) = p.enabled { self.config.enabled = v; }
        if let Some(v) = p.paused { self.config.paused = v; }
        if let Some(v) = p.adapter { self.config.adapter = v; }
        if let Some(v) = p.base_url { self.config.base_url = v; }
        if let Some(v) = p.chain_id { self.config.chain_id = v; }
        if let Some(v) = p.security_profile { self.config.security_profile = v; }
        if let Some(v) = p.require_tor { self.config.require_tor = v; }
        if let Some(v) = p.tor_socks_port { self.config.tor_socks_port = v; }
        if let Some(v) = p.compute_policy { self.config.compute_policy = v; }
        if let Some(v) = p.wallet_address {
            if let Some(ref a) = v && !is_valid_evm_address(a) { return Err(TaskmarketError::InvalidState(format!("invalid EVM address '{a}'"))); }
            self.config.wallet.wallet_address = v;
        }
        if let Some(v) = p.bundled_cli_path { self.config.bundled_cli_path = v; }
        if let Some(v) = p.bundled_cli_wallet_dir { self.config.bundled_cli_wallet_dir = v; }
        self.save_config()
    }

    pub fn update_grant(&mut self, p: DeviceGrantPatch) -> Result<(), TaskmarketError> {
        if let Some(v) = p.allowed_categories { self.config.grant.allowed_categories = v; }
        if let Some(v) = p.rolling_fee_allowance_micro_usd { self.config.grant.rolling_fee_allowance_micro_usd = v; }
        if let Some(v) = p.expires_at { self.config.grant.expires_at = v; }
        if let Some(v) = p.max_active_commitments { self.config.grant.max_active_commitments = v.max(1); }
        self.save_config()
    }

    pub fn pin_withdrawal(&mut self, chain_id: u64, address: String) -> Result<WithdrawalPin, TaskmarketError> {
        if !is_valid_evm_address(&address) { return Err(TaskmarketError::InvalidState(format!("invalid withdrawal address '{address}'"))); }
        let pin = WithdrawalPin { chain_id, pinned_address: address, pinned_at: Utc::now() };
        self.config.withdrawal_pins.insert(chain_id, pin.clone());
        self.save_config()?;
        Ok(pin)
    }

    pub fn verify_withdrawal(&self, chain_id: u64, server_reported: Option<&str>) -> Result<String, TaskmarketError> {
        verify_withdrawal_destination(&self.config.withdrawal_pins, chain_id, server_reported)
    }

    pub fn build_direct_adapter(&self) -> Result<DirectApiAdapter, TaskmarketError> {
        DirectApiAdapter::new(self.config.base_url.clone(), self.config.security_profile, self.config.tor_socks_port, self.config.require_tor)
    }

    pub fn stage_artifact(&mut self, tid: &str, src: &Path, name: &str, mime: &str, role: &str, checks: &[TaskCheckSpec]) -> Result<StagedArtifact, TaskmarketError> {
        let art = stage_and_check_artifact(&self.dir.join("staging"), tid, src, name, mime, role, checks)?;
        self.artifacts.insert(art.artifact_id.clone(), art.clone());
        self.save_json("artifacts.json", &self.artifacts)?;
        Ok(art)
    }

    pub fn prepare_op(&mut self, req: PrepareOpRequest) -> Result<TaskmarketOperation, TaskmarketError> {
        if self.config.grant.policy_for(req.kind.action_kind()) == ActionPolicy::Unsupported {
            return Err(TaskmarketError::AuthorizationDenied(format!("{:?} is unsupported", req.kind)));
        }
        let tid = || req.task_id.as_deref().filter(|s| !s.trim().is_empty()).ok_or_else(|| TaskmarketError::InvalidState("taskId is required".into()));
        let (path, summary, effect) = match req.kind {
            OpKind::CreateTask => ("/tasks".into(), format!("Create task ({} micro-USD escrow)", req.escrow_micro_usd), "Create and fund this Taskmarket task".into()),
            OpKind::ClaimTask => { let t = tid()?; (format!("/tasks/{t}/claim"), format!("Claim task {t}"), format!("Commit this device to work on task {t}")) }
            OpKind::SubmitWork => { let t = tid()?; (format!("/tasks/{t}/submissions/from-keys"), format!("Submit staged work for task {t}"), format!("Publish checked artifact bytes to task {t}")) }
            OpKind::AcceptSubmission => { let t = tid()?; (format!("/tasks/{t}/accept"), format!("Accept task {t} for {}", req.worker_address.as_deref().unwrap_or("(worker)")), ACCEPT_HONEST_EFFECT.into()) }
            OpKind::ReleaseTask => { let t = tid()?; (format!("/tasks/{t}/release"), format!("Release task {t}"), format!("Release claim on task {t}")) }
            OpKind::RejectDelivery => { let t = tid()?; (format!("/tasks/{t}/reject-delivery"), format!("Reject delivery for task {t}"), format!("Reject submitted delivery on task {t}")) }
            OpKind::SetWithdrawalAddress => ("/wallet/set-withdrawal-address".into(), "Set withdrawal address (owner only)".into(), "Update server withdrawal destination".into()),
            OpKind::Withdraw => ("/wallet/withdraw".into(), "Withdraw balance to pinned address (owner only)".into(), "Withdraw funds to locally pinned destination".into()),
        };
        let now = Utc::now();
        let op = TaskmarketOperation {
            op_id: Uuid::new_v4(), kind: req.kind, phase: OpPhase::Prepared, chain_id: self.config.chain_id,
            task_id: req.task_id, worker_address: req.worker_address, submission_id: req.submission_id,
            artifact_id: req.artifact_id, approved_artifact_sha256: None, idempotency_key: Uuid::new_v4().to_string(),
            request_method: "POST".into(), request_path: path,
            request_body_json: serde_json::to_string(&req.body).map_err(|e| TaskmarketError::InvalidState(e.to_string()))?,
            approval_summary: summary, exact_effect: effect, approved_by_human: false, approved_at: None,
            approved_max_micro_usd: req.escrow_micro_usd.saturating_add(req.fee_ceiling_micro_usd),
            escrow_micro_usd: req.escrow_micro_usd, fee_ceiling_micro_usd: req.fee_ceiling_micro_usd,
            spend_reservation_id: None, payment_credential_hash: None, payment_tx_hash: None,
            payment_outcome: OutcomeTrack::NotStarted, task_action_outcome: OutcomeTrack::NotStarted,
            indexing_outcome: OutcomeTrack::NotStarted, refund_outcome: OutcomeTrack::NotApplicable,
            user_message: None, last_error: None, response_json: None, created_at: now, updated_at: now,
        };
        self.journal.upsert_and_persist(op.clone())?;
        Ok(op)
    }

    pub fn approve_op(&mut self, op_id: Uuid, artifact_id: Option<&str>) -> Result<TaskmarketOperation, TaskmarketError> {
        let mut op = self.journal.get(op_id).cloned().ok_or_else(|| TaskmarketError::InvalidState(format!("op {op_id} not found")))?;
        if let Some(aid) = artifact_id.or(op.artifact_id.as_deref()) {
            let art = self.artifacts.get(aid).ok_or_else(|| TaskmarketError::InvalidState(format!("artifact '{aid}' not found")))?;
            if !art.check_report.passed { return Err(TaskmarketError::ApprovalRequired("artifact failed structured checks".into())); }
            op.artifact_id = Some(aid.into());
            op.approved_artifact_sha256 = Some(art.frozen_sha256.clone());
        }
        op.approved_by_human = true;
        op.approved_at = Some(Utc::now());
        if op.phase == OpPhase::Prepared { op.phase = OpPhase::Approved; }
        op.updated_at = Utc::now();
        self.journal.upsert_and_persist(op.clone())?;
        Ok(op)
    }

    fn build_spend_quote(&self, op: &TaskmarketOperation, c: &PaymentChallenge) -> SpendQuote {
        let (network, expected_chain_id, funding_kind, asset) = match op.chain_id {
            TASKMARKET_BASE_CHAIN_ID => (Some(PaymentNetworkId::Base), Some(TASKMARKET_BASE_CHAIN_ID), SpendFundingKind::WalletPayment, "USDC"),
            TASKMARKET_TEMPO_CHAIN_ID => (Some(PaymentNetworkId::Tempo), Some(TASKMARKET_TEMPO_CHAIN_ID), SpendFundingKind::WalletPayment, "USDC.e"),
            other => (None, Some(other), SpendFundingKind::AccountCredit, "USDC (Base Sepolia)"),
        };
        SpendQuote {
            idempotency_key: op.idempotency_key.clone(), app_id: None, service: format!("Taskmarket · {:?}", op.kind),
            provider: "taskmarket".into(), recipient: c.recipient.clone(), network, expected_chain_id,
            asset: c.asset.clone().unwrap_or_else(|| asset.into()), max_micro_usd: c.amount_micro_usd,
            leaves_this_device: op.exact_effect.clone(), funding_kind,
        }
    }

    pub async fn execute_op(
        &mut self, op_id: Uuid, adapter: &dyn TaskmarketAdapter, signer: &dyn PaymentSigner,
        auth: Option<&CallerAuth>, policy: &SpendPolicy,
    ) -> Result<TaskmarketOperation, TaskmarketError> {
        if !self.config.enabled { return Err(TaskmarketError::AuthorizationDenied("Taskmarket is disabled".into())); }
        validate_network_gate(self.config.security_profile, self.config.tor_socks_port, self.config.require_tor)?;
        if let Some(err) = self.spend_ledger.last_persistence_error() {
            return Err(TaskmarketError::SpendGuardRejected(format!("prior spend ledger persistence failure ({err})")));
        }
        let mut op = self.journal.get(op_id).cloned().ok_or_else(|| TaskmarketError::InvalidState(format!("op {op_id} not found")))?;
        if !op.approved_by_human { return Err(TaskmarketError::ApprovalRequired(op.approval_summary.clone())); }
        if matches!(op.kind, OpKind::ClaimTask | OpKind::SubmitWork) && let Some(ref w) = op.worker_address {
            validate_actor_payment_match(w, signer.payer_address())?;
        }
        if let Some(ref tid) = op.task_id {
            self.config.project_authority.allows_existing_task(tid)?;
            if let Ok(snap) = adapter.get_task(tid, auth).await { self.event_feed.task_snapshots.insert(tid.clone(), snap); }
        }
        if op.kind == OpKind::SubmitWork && let Some(aid) = op.artifact_id.clone() {
            let approved_sha = op.approved_artifact_sha256.clone().ok_or_else(|| TaskmarketError::ApprovalRequired("missing artifact hash".into()))?;
            let art = self.artifacts.get(&aid).cloned().ok_or_else(|| TaskmarketError::InvalidState(format!("artifact '{aid}' not found")))?;
            let bytes = verify_approval_freshness(&art, &approved_sha)?;
            if art.uploaded_key.is_none() {
                let tid = op.task_id.as_deref().ok_or_else(|| TaskmarketError::InvalidState("missing taskId".into()))?;
                let req = UploadUrlRequest {
                    worker_address: signer.payer_address().into(), signature: auth.map(|c| c.signature.clone()).unwrap_or_default(),
                    file_name: art.file_name.clone(), mime_type: art.mime_type.clone(), size_bytes: art.size_bytes,
                    role: art.role.clone(), expires_at: (Utc::now() + chrono::Duration::minutes(15)).to_rfc3339(),
                };
                let up = adapter.request_upload_url(tid, &format!("{}-upload", op.idempotency_key), &req).await?;
                adapter.upload_presigned(&up.upload_url, &art.mime_type, &up.headers, bytes).await?;
                if let Some(s) = self.artifacts.get_mut(&aid) { s.uploaded_key = Some(up.object_key.clone()); }
                self.save_json("artifacts.json", &self.artifacts)?;
                let mut v: Value = serde_json::from_str(&op.request_body_json).unwrap_or_else(|_| json!({}));
                if let Some(o) = v.as_object_mut() {
                    o.insert("workerAddress".into(), json!(signer.payer_address()));
                    o.insert("artifacts".into(), json!([{ "key": up.object_key, "fileName": art.file_name, "mimeType": art.mime_type, "sizeBytes": art.size_bytes, "role": art.role, "sha256": art.frozen_sha256 }]));
                }
                op.request_body_json = serde_json::to_string(&v).unwrap_or(op.request_body_json);
                op.updated_at = Utc::now();
                self.journal.upsert_and_persist(op.clone())?;
            }
        }

        match adapter.post_paid_write(&op.request_path, &op.idempotency_key, &op.request_body_json, None, auth).await {
            Ok(WriteOutcome::Completed { body, .. }) => { self.mark_completed(&mut op, body, None)?; Ok(op) }
            Ok(WriteOutcome::PaymentRequired { challenge }) => {
                if let Some(cid) = challenge.chain_id && cid != op.chain_id {
                    return Err(TaskmarketError::SpendGuardRejected(format!("402 chainId {cid} != {}", op.chain_id)));
                }
                if challenge.amount_micro_usd > op.approved_max_micro_usd {
                    return Err(TaskmarketError::SpendGuardRejected(format!("402 amount {} > approved {}", challenge.amount_micro_usd, op.approved_max_micro_usd)));
                }
                op.phase = OpPhase::ChallengeRequested;
                op.payment_outcome = OutcomeTrack::Pending;
                op.updated_at = Utc::now();
                self.journal.upsert_and_persist(op.clone())?;

                let quote = self.build_spend_quote(&op, &challenge);
                let res_id = match self.spend_ledger.authorize(&quote, policy, None, None, None, Utc::now()) {
                    SpendDecision::Approved { reservation_id } => reservation_id,
                    SpendDecision::IdempotentReplay { receipt } => {
                        op.payment_tx_hash = receipt.tx_hash;
                        self.mark_completed(&mut op, json!({ "replayed": true }), None)?;
                        return Ok(op);
                    }
                    SpendDecision::Rejected(rej) => {
                        op.set_failed(true, rej.to_string());
                        let _ = self.journal.upsert_and_persist(op);
                        return Err(TaskmarketError::SpendGuardRejected(rej.to_string()));
                    }
                };
                op.spend_reservation_id = Some(res_id);
                let sig = signer.sign_payment(&challenge, &op.idempotency_key)?;
                op.payment_credential_hash = Some(sha256_hex_bytes(sig.as_bytes()));
                op.phase = OpPhase::PaymentSigned; op.updated_at = Utc::now();
                if let Err(e) = self.journal.upsert_and_persist(op.clone()) {
                    self.spend_ledger.release(res_id, true);
                    return Err(e);
                }
                op.phase = OpPhase::Dispatched; op.task_action_outcome = OutcomeTrack::Pending; op.updated_at = Utc::now();
                self.journal.upsert_and_persist(op.clone())?;

                match adapter.post_paid_write(&op.request_path, &op.idempotency_key, &op.request_body_json, Some(&sig), auth).await {
                    Ok(WriteOutcome::Completed { body, .. }) => {
                        let tx = body.get("txHash").or_else(|| body.get("paymentTxHash")).and_then(Value::as_str).map(str::to_string);
                        let _ = self.spend_ledger.reconcile_reservation(res_id, Some(challenge.amount_micro_usd), None, tx.clone(), false);
                        self.mark_completed(&mut op, body, tx)?;
                        Ok(op)
                    }
                    Ok(WriteOutcome::PaymentRequired { .. }) => {
                        self.spend_ledger.release(res_id, true);
                        op.set_failed(true, "Server rejected PAYMENT-SIGNATURE with 402".into());
                        self.journal.upsert_and_persist(op.clone())?;
                        Err(TaskmarketError::Http("Server rejected PAYMENT-SIGNATURE with 402".into()))
                    }
                    Err(TaskmarketError::TransportAmbiguous(reason)) => {
                        self.spend_ledger.mark_ambiguous(res_id);
                        op.set_reconciling(true, Some(reason));
                        self.journal.upsert_and_persist(op.clone())?;
                        Ok(op)
                    }
                    Err(e) => {
                        self.spend_ledger.release(res_id, true);
                        op.set_failed(false, e.to_string());
                        self.journal.upsert_and_persist(op.clone())?;
                        Err(e)
                    }
                }
            }
            Err(TaskmarketError::TransportAmbiguous(reason)) => {
                op.set_reconciling(false, Some(reason));
                self.journal.upsert_and_persist(op.clone())?;
                Ok(op)
            }
            Err(e) => Err(e),
        }
    }

    /// Safely resumes an in-flight / `Reconciling` op reusing the EXACT persisted `idempotency_key` & frozen body.
    pub async fn resume_operation(&mut self, op_id: Uuid, adapter: &dyn TaskmarketAdapter, auth: Option<&CallerAuth>) -> Result<TaskmarketOperation, TaskmarketError> {
        let mut op = self.journal.get(op_id).cloned().ok_or_else(|| TaskmarketError::InvalidState(format!("op {op_id} not found")))?;
        if op.phase == OpPhase::Completed { return Ok(op); }
        if let Some(ref tid) = op.task_id && let Ok(s) = adapter.get_task(tid, auth).await {
            self.event_feed.task_snapshots.insert(tid.clone(), s);
        }
        match adapter.post_paid_write(&op.request_path, &op.idempotency_key, &op.request_body_json, None, auth).await {
            Ok(WriteOutcome::Completed { body, .. }) => {
                let tx = body.get("txHash").or_else(|| body.get("paymentTxHash")).and_then(Value::as_str).map(str::to_string);
                if let Some(res_id) = op.spend_reservation_id {
                    let amt = body.get("chargedMicroUsd").and_then(Value::as_u64);
                    let _ = self.spend_ledger.reconcile_reservation(res_id, amt, None, tx.clone(), false);
                }
                self.mark_completed(&mut op, body, tx)?;
                Ok(op)
            }
            Ok(WriteOutcome::PaymentRequired { .. }) => {
                op.phase = OpPhase::Reconciling; op.user_message = Some(RECONCILING_USER_MESSAGE.into()); op.updated_at = Utc::now();
                self.journal.upsert_and_persist(op.clone())?;
                Ok(op)
            }
            Err(e) => { op.last_error = Some(e.to_string()); op.updated_at = Utc::now(); self.journal.upsert_and_persist(op.clone())?; Err(e) }
        }
    }

    fn mark_completed(&mut self, op: &mut TaskmarketOperation, body: Value, tx: Option<String>) -> Result<(), TaskmarketError> {
        if op.task_id.is_none() { op.task_id = body.get("taskId").or_else(|| body.get("id")).and_then(Value::as_str).map(str::to_string); }
        if let Some(ref tid) = op.task_id { self.config.project_authority.active_task_ids.insert(tid.clone()); }
        if op.submission_id.is_none() { op.submission_id = body.get("submissionId").and_then(Value::as_str).map(str::to_string); }
        if op.kind == OpKind::SubmitWork && let Some(ref aid) = op.artifact_id && let Some(a) = self.artifacts.get_mut(aid) {
            a.verification_level = VerificationLevel::ApiManifestMatched;
            let _ = self.save_json("artifacts.json", &self.artifacts);
        }
        op.phase = OpPhase::Completed;
        op.payment_outcome = if op.spend_reservation_id.is_some() { OutcomeTrack::Confirmed } else { OutcomeTrack::NotApplicable };
        op.task_action_outcome = OutcomeTrack::Confirmed;
        op.indexing_outcome = OutcomeTrack::Confirmed;
        if tx.is_some() { op.payment_tx_hash = tx; }
        op.user_message = None; op.last_error = None; op.response_json = Some(body); op.updated_at = Utc::now();
        self.journal.upsert_and_persist(op.clone())
    }

    pub async fn poll_events(&mut self, adapter: &dyn TaskmarketAdapter, tids: &[String], auth: Option<&CallerAuth>) -> Result<Vec<MarketEvent>, TaskmarketError> {
        self.event_feed.bootstrap_and_poll(&self.dir.join("events.json"), adapter, Some(self.config.chain_id), self.config.wallet.wallet_address.as_deref(), tids, auth).await
    }

    pub fn snapshot(&self) -> TaskmarketSnapshot {
        let g = &self.config.grant;
        TaskmarketSnapshot {
            config: self.config.clone(), network_gate: self.config.network_gate_status(),
            capabilities: TaskmarketCapabilities {
                browse: g.policy_for(ActionKind::Browse), prepare: g.policy_for(ActionKind::Prepare),
                claim: g.policy_for(ActionKind::Claim), submit: g.policy_for(ActionKind::Submit),
                fund: g.policy_for(ActionKind::Fund), accept: g.policy_for(ActionKind::Accept),
                reject: g.policy_for(ActionKind::Reject), release: g.policy_for(ActionKind::Release),
                stake: g.policy_for(ActionKind::Stake), paid_bid: g.policy_for(ActionKind::PaidBid),
                withdraw: g.policy_for(ActionKind::Withdraw), xmtp_enabled: false,
            },
            operations: self.journal.operations().to_vec(), artifacts: self.artifacts.values().cloned().collect(),
            events: self.event_feed.events.clone(), queued_notification_ids: self.event_feed.queued_notification_ids.clone(),
            spend_snapshot: self.spend_ledger.snapshot(Utc::now()),
            last_spend_persistence_error: self.spend_ledger.last_persistence_error().map(str::to_string),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use axum::extract::{Path as AxPath, State};
    use axum::http::{HeaderMap as AxHeaders, StatusCode, Uri};
    use axum::response::IntoResponse;
    use axum::routing::{get, post, put};
    use axum::{Json, Router};
    use crate::credentials::generate_secp256k1_evm_keypair;

    type UploadedBlob = (Vec<u8>, Vec<(String, String)>);
    #[derive(Default)]
    struct MockState {
        tasks: BTreeMap<String, Value>, idempotent: BTreeMap<String, Value>,
        blobs: BTreeMap<String, UploadedBlob>, events: Vec<MarketEvent>,
        drop_next_paid: bool, paid_calls: usize, idem_seen: Vec<String>, origin: String,
    }

    fn hdr(h: &AxHeaders, k: &str) -> Option<String> { h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string) }

    async fn spawn_mock() -> (String, Arc<Mutex<MockState>>) {
        let st = Arc::new(Mutex::new(MockState::default()));
        let ln = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = ln.local_addr().unwrap();
        st.lock().unwrap().origin = format!("http://{addr}");
        let app = Router::new()
            .route("/api/health", get(|| async { Json(json!({ "ok": true })) }))
            .route("/api/tasks", post(h_create).get(h_list))
            .route("/api/tasks/{id}", get(h_get))
            .route("/api/tasks/{id}/claim", post(h_claim))
            .route("/api/tasks/{id}/submissions/request-upload-url", post(h_up_url))
            .route("/presigned/{key}", put(h_put_blob))
            .route("/api/tasks/{id}/submissions/from-keys", post(h_submit))
            .route("/api/tasks/{id}/accept", post(h_accept))
            .route("/api/ecosystem/events", get(h_events))
            .with_state(Arc::clone(&st));
        tokio::spawn(async move { axum::serve(ln, app).await.unwrap(); });
        (format!("http://{addr}/api"), st)
    }

    async fn h_list(State(st): State<Arc<Mutex<MockState>>>) -> Json<Value> {
        Json(json!({ "tasks": st.lock().unwrap().tasks.values().cloned().collect::<Vec<_>>() }))
    }
    async fn h_get(State(st): State<Arc<Mutex<MockState>>>, AxPath(id): AxPath<String>) -> impl IntoResponse {
        match st.lock().unwrap().tasks.get(&id).cloned() {
            Some(t) => (StatusCode::OK, Json(t)), None => (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))),
        }
    }
    async fn h_create(State(st): State<Arc<Mutex<MockState>>>, headers: AxHeaders, Json(body): Json<Value>) -> axum::response::Response {
        let idem = hdr(&headers, HEADER_IDEMPOTENCY_KEY).unwrap_or_default();
        let mut s = st.lock().unwrap();
        s.idem_seen.push(idem.clone());
        if let Some(prev) = s.idempotent.get(&idem).cloned() { return (StatusCode::OK, Json(prev)).into_response(); }
        if hdr(&headers, HEADER_PAYMENT_SIGNATURE).is_none() {
            return (StatusCode::PAYMENT_REQUIRED, Json(json!({ "amountMicroUsd": 250_000, "chainId": 84532, "asset": "USDC", "recipient": "0x000000000000000000000000000000000000dEaD" }))).into_response();
        }
        s.paid_calls += 1;
        let tid = format!("task-{}", s.tasks.len() + 1);
        let task = json!({ "id": tid, "taskId": tid, "status": "open", "description": body["description"], "txHash": "0xcreate1", "chargedMicroUsd": 250_000 });
        s.tasks.insert(tid.clone(), task.clone());
        s.idempotent.insert(idem, task.clone());
        s.events.push(MarketEvent { id: format!("ev-c-{tid}"), kind: "task.created".into(), task_id: Some(tid), address: None, chain_id: Some(84532), created_at: None, payload: json!({}) });
        let should_drop = std::mem::take(&mut s.drop_next_paid);
        drop(s);
        if should_drop { panic!("simulated dropped response after server committed payment"); }
        (StatusCode::OK, Json(task)).into_response()
    }
    async fn h_claim(State(st): State<Arc<Mutex<MockState>>>, AxPath(id): AxPath<String>, Json(body): Json<Value>) -> impl IntoResponse {
        let mut s = st.lock().unwrap();
        if let Some(t) = s.tasks.get_mut(&id) { t["status"] = json!("claimed"); t["worker"] = body["workerAddress"].clone(); return (StatusCode::OK, Json(t.clone())); }
        (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" })))
    }
    async fn h_up_url(State(st): State<Arc<Mutex<MockState>>>, AxPath(id): AxPath<String>, Json(body): Json<Value>) -> Json<Value> {
        let key = format!("{id}-{}", body["fileName"].as_str().unwrap_or("out.csv"));
        Json(json!({
            "uploadUrl": format!("{}/presigned/{key}", st.lock().unwrap().origin), "objectKey": key,
            "headers": { "x-amz-meta-test": "ok", "X-Taskmarket-Caller-Signature": "strip", "PAYMENT-SIGNATURE": "strip", "X-Legal-Consent": "strip" }
        }))
    }
    async fn h_put_blob(State(st): State<Arc<Mutex<MockState>>>, AxPath(key): AxPath<String>, headers: AxHeaders, body: axum::body::Bytes) -> StatusCode {
        let hs = headers.iter().map(|(k, v)| (k.as_str().to_ascii_lowercase(), v.to_str().unwrap_or("").into())).collect();
        st.lock().unwrap().blobs.insert(key, (body.to_vec(), hs));
        StatusCode::OK
    }
    async fn h_submit(State(st): State<Arc<Mutex<MockState>>>, AxPath(id): AxPath<String>, headers: AxHeaders, Json(body): Json<Value>) -> impl IntoResponse {
        let idem = hdr(&headers, HEADER_IDEMPOTENCY_KEY).unwrap_or_default();
        let mut s = st.lock().unwrap();
        if let Some(prev) = s.idempotent.get(&idem).cloned() { return (StatusCode::OK, Json(prev)); }
        if hdr(&headers, HEADER_PAYMENT_SIGNATURE).is_none() { return (StatusCode::PAYMENT_REQUIRED, Json(json!({ "amountMicroUsd": 10_000, "chainId": 84532, "asset": "USDC" }))); }
        s.paid_calls += 1;
        let resp = json!({ "taskId": id, "submissionId": "sub-1", "status": "submitted", "artifacts": body["artifacts"], "txHash": "0xsub1" });
        if let Some(t) = s.tasks.get_mut(&id) { t["status"] = json!("submitted"); }
        s.idempotent.insert(idem, resp.clone());
        s.events.push(MarketEvent { id: format!("ev-s-{id}"), kind: "task.submitted".into(), task_id: Some(id), address: None, chain_id: Some(84532), created_at: None, payload: json!({}) });
        (StatusCode::OK, Json(resp))
    }
    async fn h_accept(State(st): State<Arc<Mutex<MockState>>>, AxPath(id): AxPath<String>, headers: AxHeaders, Json(body): Json<Value>) -> impl IntoResponse {
        let idem = hdr(&headers, HEADER_IDEMPOTENCY_KEY).unwrap_or_default();
        let mut s = st.lock().unwrap();
        if let Some(prev) = s.idempotent.get(&idem).cloned() { return (StatusCode::OK, Json(prev)); }
        if hdr(&headers, HEADER_PAYMENT_SIGNATURE).is_none() { return (StatusCode::PAYMENT_REQUIRED, Json(json!({ "amountMicroUsd": 200_000, "chainId": 84532, "asset": "USDC" }))); }
        s.paid_calls += 1;
        let resp = json!({ "taskId": id, "status": "settled", "worker": body["worker"], "txHash": "0xacc1" });
        if let Some(t) = s.tasks.get_mut(&id) { t["status"] = json!("settled"); }
        s.idempotent.insert(idem, resp.clone());
        s.events.push(MarketEvent { id: format!("ev-a-{id}"), kind: "task.settled".into(), task_id: Some(id), address: None, chain_id: Some(84532), created_at: None, payload: json!({}) });
        (StatusCode::ACCEPTED, Json(resp))
    }
    async fn h_events(State(st): State<Arc<Mutex<MockState>>>, uri: Uri) -> Json<Value> {
        let q: BTreeMap<String, String> = uri.query().unwrap_or("").split('&').filter_map(|p| p.split_once('=').map(|(k, v)| (k.into(), v.into()))).collect();
        let s = st.lock().unwrap();
        let (start, limit) = (q.get("after").and_then(|a| a.parse::<usize>().ok()).unwrap_or(0), q.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(50));
        if !q.contains_key("after") && limit == 1 { return Json(json!({ "events": [], "nextCursor": "0" })); }
        let evs: Vec<MarketEvent> = s.events.iter().skip(start).take(limit).cloned().collect();
        Json(json!({ "events": evs, "nextCursor": (start + evs.len()).to_string() }))
    }

    fn mk_ctrl(dir: &Path, base: &str, wallet: &str) -> TaskmarketController {
        let mut c = TaskmarketController::open(dir.to_path_buf()).unwrap();
        c.update_config(TaskmarketConfigPatch {
            enabled: Some(true), base_url: Some(base.into()), chain_id: Some(TASKMARKET_TEST_CHAIN_ID),
            security_profile: Some(SecurityProfile::PrivateCloud), require_tor: Some(false),
            wallet_address: Some(Some(wallet.into())), ..Default::default()
        }).unwrap();
        c
    }

    #[tokio::test]
    async fn full_two_wallet_requester_and_worker_lifecycle() {
        let (base, mock) = spawn_mock().await;
        let ((r_addr, r_key), (w_addr, w_key)) = (generate_secp256k1_evm_keypair(), generate_secp256k1_evm_keypair());
        let (r_sig, w_sig) = (EvmSecp256k1Signer::from_private_key_hex(r_key.to_string()).unwrap(), EvmSecp256k1Signer::from_private_key_hex(w_key.to_string()).unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let (mut req, mut wrk) = (mk_ctrl(&tmp.path().join("r"), &base, &r_addr), mk_ctrl(&tmp.path().join("w"), &base, &w_addr));
        let (r_adp, w_adp, pol) = (req.build_direct_adapter().unwrap(), wrk.build_direct_adapter().unwrap(), SpendPolicy::enabled_defaults());

        let c_op = req.prepare_op(PrepareOpRequest {
            kind: OpKind::CreateTask, task_id: None, worker_address: None, submission_id: None, artifact_id: None,
            body: json!({ "chainId": 84532, "description": "Normalize CSV", "reward": "250000" }), escrow_micro_usd: 250_000, fee_ceiling_micro_usd: 20_000,
        }).unwrap();
        req.approve_op(c_op.op_id, None).unwrap();
        let created = req.execute_op(c_op.op_id, &r_adp, &r_sig, None, &pol).await.unwrap();
        let tid = created.task_id.unwrap();

        let cl_op = wrk.prepare_op(PrepareOpRequest {
            kind: OpKind::ClaimTask, task_id: Some(tid.clone()), worker_address: Some(w_addr.clone()), submission_id: None, artifact_id: None,
            body: json!({ "workerAddress": w_addr, "signature": w_sig.sign_message("claim").unwrap() }), escrow_micro_usd: 0, fee_ceiling_micro_usd: 10_000,
        }).unwrap();
        wrk.approve_op(cl_op.op_id, None).unwrap();
        assert_eq!(wrk.execute_op(cl_op.op_id, &w_adp, &w_sig, None, &pol).await.unwrap().phase, OpPhase::Completed);

        let ws = tmp.path().join("worker-ws");
        std::fs::create_dir_all(&ws).unwrap();
        let _ctx = WorkerTaskContext { task_id: tid.clone(), instructions: "Normalize".into(), input_files: vec![], workspace_dir: ws.clone(), approved_tools: vec!["csv".into()], max_output_bytes: 65_536, timeout_secs: 30 };
        let csv = ws.join("result.csv");
        std::fs::write(&csv, "id,name\n1,alpha\n2,beta\n").unwrap();
        let staged = wrk.stage_artifact(&tid, &csv, "result.csv", "text/csv", "deliverable", &[
            TaskCheckSpec::CsvNormalized { expected_headers: vec!["id".into(), "name".into()], min_rows: Some(2), max_rows: Some(10) },
            TaskCheckSpec::FileSizeBounds { min_bytes: 5, max_bytes: 1024 }, TaskCheckSpec::NonEmptyText,
        ]).unwrap();
        assert!(staged.check_report.passed);

        let sub_op = wrk.prepare_op(PrepareOpRequest {
            kind: OpKind::SubmitWork, task_id: Some(tid.clone()), worker_address: Some(w_addr.clone()), submission_id: None,
            artifact_id: Some(staged.artifact_id.clone()), body: json!({ "workerAddress": w_addr, "signature": w_sig.sign_message("submit").unwrap() }),
            escrow_micro_usd: 0, fee_ceiling_micro_usd: 50_000,
        }).unwrap();
        wrk.approve_op(sub_op.op_id, Some(&staged.artifact_id)).unwrap();
        assert_eq!(wrk.execute_op(sub_op.op_id, &w_adp, &w_sig, None, &pol).await.unwrap().phase, OpPhase::Completed);
        {
            let g = mock.lock().unwrap();
            let (blob, hs) = g.blobs.values().next().unwrap();
            assert_eq!(blob, b"id,name\n1,alpha\n2,beta\n");
            for (k, _) in hs { assert!(!k.starts_with("x-taskmarket-") && !k.starts_with("x-legal-") && !k.contains("payment"), "leaked {k}"); }
        }

        let acc_op = req.prepare_op(PrepareOpRequest {
            kind: OpKind::AcceptSubmission, task_id: Some(tid.clone()), worker_address: Some(w_addr.clone()),
            submission_id: Some("sub-1".into()), artifact_id: None, body: json!({ "worker": w_addr, "submissionId": "sub-1" }),
            escrow_micro_usd: 200_000, fee_ceiling_micro_usd: 10_000,
        }).unwrap();
        assert_eq!(acc_op.exact_effect, ACCEPT_HONEST_EFFECT);
        req.approve_op(acc_op.op_id, None).unwrap();
        assert_eq!(req.execute_op(acc_op.op_id, &r_adp, &r_sig, None, &pol).await.unwrap().phase, OpPhase::Completed);

        let (re, we) = (req.poll_events(&r_adp, std::slice::from_ref(&tid), None).await.unwrap(), wrk.poll_events(&w_adp, std::slice::from_ref(&tid), None).await.unwrap());
        assert!(re.iter().any(|e| e.kind == "task.settled") && we.iter().any(|e| e.kind == "task.settled"));
        assert!(req.poll_events(&r_adp, std::slice::from_ref(&tid), None).await.unwrap().is_empty());
        assert_eq!(req.event_feed.task_snapshots[&tid]["status"], "settled");
    }

    #[tokio::test]
    async fn lost_paid_write_response_and_restart_reconciles_once_without_double_spend() {
        let (base, mock) = spawn_mock().await;
        mock.lock().unwrap().drop_next_paid = true;
        let (addr, key) = generate_secp256k1_evm_keypair();
        let sig = EvmSecp256k1Signer::from_private_key_hex(key.to_string()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("restart");
        let pol = SpendPolicy::enabled_defaults();

        let (op_id, idem) = {
            let mut c = mk_ctrl(&data, &base, &addr);
            let adp = c.build_direct_adapter().unwrap();
            let op = c.prepare_op(PrepareOpRequest {
                kind: OpKind::CreateTask, task_id: None, worker_address: None, submission_id: None, artifact_id: None,
                body: json!({ "chainId": 84532, "description": "Crash test", "reward": "250000" }), escrow_micro_usd: 250_000, fee_ceiling_micro_usd: 10_000,
            }).unwrap();
            c.approve_op(op.op_id, None).unwrap();
            let after = c.execute_op(op.op_id, &adp, &sig, None, &pol).await.unwrap();
            assert_eq!((after.phase, after.user_message.as_deref()), (OpPhase::Reconciling, Some(RECONCILING_USER_MESSAGE)));
            // Also simulate crash while persisted phase was still Dispatched
            let mut raw_op = after;
            raw_op.phase = OpPhase::Dispatched;
            raw_op.user_message = None;
            c.journal.upsert_and_persist(raw_op).unwrap();
            (op.op_id, op.idempotency_key)
        };

        let mut reloaded = TaskmarketController::open(data).unwrap();
        let p = reloaded.journal.get(op_id).unwrap();
        assert_eq!((p.phase, p.idempotency_key.as_str(), p.user_message.as_deref()), (OpPhase::Reconciling, idem.as_str(), Some(RECONCILING_USER_MESSAGE)));
        let adp = reloaded.build_direct_adapter().unwrap();
        assert_eq!(reloaded.resume_operation(op_id, &adp, None).await.unwrap().phase, OpPhase::Completed);
        assert_eq!(reloaded.resume_operation(op_id, &adp, None).await.unwrap().phase, OpPhase::Completed);
        assert_eq!(mock.lock().unwrap().paid_calls, 1);
        assert!(mock.lock().unwrap().idem_seen.iter().all(|k| k == &idem));
        let snap = reloaded.spend_ledger.snapshot(Utc::now());
        assert_eq!((snap.spent_today_micro_usd, snap.reserved_micro_usd), (250_000, 0));
    }

    #[tokio::test]
    async fn disk_fault_injection_halts_journal_and_spend_ledger_fail_closed() {
        let (base, mock) = spawn_mock().await;
        let (addr, key) = generate_secp256k1_evm_keypair();
        let sig = EvmSecp256k1Signer::from_private_key_hex(key.to_string()).unwrap();
        let tmp = tempfile::tempdir().unwrap();

        let blk = tmp.path().join("blocked-j");
        std::fs::write(&blk, b"file").unwrap();
        let mut bad_j = TaskmarketJournal::open(blk.join("journal.json")).unwrap();
        let dummy = mk_ctrl(&tmp.path().join("ok"), &base, &addr).prepare_op(PrepareOpRequest {
            kind: OpKind::CreateTask, task_id: None, worker_address: None, submission_id: None, artifact_id: None,
            body: json!({}), escrow_micro_usd: 100_000, fee_ceiling_micro_usd: 0,
        }).unwrap();
        assert!(matches!(bad_j.upsert_and_persist(dummy), Err(TaskmarketError::JournalPersistenceFailed(_))));
        assert!(bad_j.operations().is_empty());

        let mut c = mk_ctrl(&tmp.path().join("bad-spend"), &base, &addr);
        let sblk = tmp.path().join("blocked-s");
        std::fs::write(&sblk, b"file").unwrap();
        c.spend_ledger = SpendLedger::open(Some(sblk.join("spend-ledger.json")), 100);
        let op = c.prepare_op(PrepareOpRequest {
            kind: OpKind::CreateTask, task_id: None, worker_address: None, submission_id: None, artifact_id: None,
            body: json!({ "description": "Must halt" }), escrow_micro_usd: 250_000, fee_ceiling_micro_usd: 10_000,
        }).unwrap();
        c.approve_op(op.op_id, None).unwrap();
        let adp = c.build_direct_adapter().unwrap();
        assert!(matches!(c.execute_op(op.op_id, &adp, &sig, None, &SpendPolicy::enabled_defaults()).await, Err(TaskmarketError::SpendGuardRejected(_))));
        assert_eq!(mock.lock().unwrap().paid_calls, 0);
    }

    #[test]
    fn security_privacy_and_policy_invariants() {
        assert!(validate_network_gate(SecurityProfile::LocalOnly, Some(9050), true).is_err());
        assert!(validate_network_gate(SecurityProfile::AnonCloud, Some(9050), true).is_err());
        assert!(validate_network_gate(SecurityProfile::PrivateCloud, None, true).is_err());
        assert!(validate_network_gate(SecurityProfile::PrivateCloud, Some(9050), true).is_ok());

        let ((a1, _), (a2, _)) = (generate_secp256k1_evm_keypair(), generate_secp256k1_evm_keypair());
        let (p1, p2) = (build_isolated_tor_proxy_url(9050), build_isolated_tor_proxy_url(9050));
        assert!(p1.starts_with("socks5h://") && p1.ends_with("@127.0.0.1:9050") && p1 != p2 && !p1.to_ascii_lowercase().contains(&a1.to_ascii_lowercase()));
        assert!(validate_actor_payment_match(&a1, &a2).is_err() && validate_actor_payment_match(&a1, &a1).is_ok());

        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.json");
        std::fs::write(&src, br#"{"ok":true}"#).unwrap();
        let art = stage_and_check_artifact(&tmp.path().join("stage"), "t1", &src, "a.json", "application/json", "deliverable",
            &[TaskCheckSpec::JsonValid, TaskCheckSpec::JsonRequiredKeys { keys: vec!["ok".into()] }]).unwrap();
        assert!(art.check_report.passed && verify_approval_freshness(&art, &art.frozen_sha256).is_ok());
        std::fs::write(&art.staged_path, br#"{"ok":false}"#).unwrap();
        assert!(matches!(verify_approval_freshness(&art, &art.frozen_sha256), Err(TaskmarketError::ArtifactModified { .. })));

        let cr = run_narrow_checks(b"hi", &[TaskCheckSpec::CommandCheck { command: "rm -rf /".into() }]);
        assert!(!cr.passed && cr.has_unsupported && cr.results[0].status == CheckStatus::Unsupported);
        assert_eq!((PendingActionKind::parse("claim"), PendingActionKind::parse("taskmarket accept"), PendingActionKind::parse("claim && sh")),
            (PendingActionKind::ClaimTask, PendingActionKind::AcceptSubmission, PendingActionKind::Unknown));

        let mut pins = BTreeMap::new();
        pins.insert(8453, WithdrawalPin { chain_id: 8453, pinned_address: a1.clone(), pinned_at: Utc::now() });
        assert!(verify_withdrawal_destination(&pins, 8453, Some(&a1)).is_ok());
        assert!(matches!(verify_withdrawal_destination(&pins, 8453, Some(&a2)), Err(TaskmarketError::WithdrawalPinMismatch { .. })));
        assert!(verify_withdrawal_destination(&pins, 4217, Some(&a1)).is_err());

        let mut cfg = TaskmarketConfig { enabled: true, paused: true, security_profile: SecurityProfile::PrivateCloud, require_tor: false, ..Default::default() };
        assert_eq!(cfg.compute_policy, ComputePolicy::LocalOnly);
        cfg.wallet.wallet_address = Some(a1);
        let adm = evaluate_admission(&cfg, &AdmissionContext {
            category: "csv-normalization".into(), active_commitments: 0, local_model_ready: true,
            free_disk_mb: 5000, required_disk_mb: 500, deadline_remaining_secs: 3600, min_deadline_secs: 600, stake_required_micro_usd: 0,
        }, Utc::now());
        assert!(!adm.admitted && adm.reasons.iter().any(|r| r.contains("paused")));
        assert!(BundledCliAdapter::validate_subcommand("claim").is_ok() && BundledCliAdapter::validate_subcommand("sh").is_err());
        assert!(BundledCliAdapter::validate_isolated_wallet_dir(Path::new("/tmp/cli-w"), Path::new("/tmp/ws")).is_ok());
        assert!(BundledCliAdapter::validate_isolated_wallet_dir(Path::new("/tmp/ws/w"), Path::new("/tmp/ws")).is_err());
    }
}
