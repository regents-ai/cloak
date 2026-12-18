//! PR 5 Paid HTTP Requester Orchestrator, bounded research-only Goal proposal store,
//! 2-phase `402` challenge → dual EIP-712 checkout flow, crash-safe order reconciliation,
//! and bearer-less `.cloakvault` `paid-by` recovery for Cloak Work → IMD.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::credentials::{WalletSigningKey, to_eip55_checksum};
use crate::imd::ImdController;
use crate::imd::client::{BoxFuture, ImdClientError, ImdNetworkPolicy, parse_clamped_retry_after};
use crate::imd::eip712::{
    ImdPaidSubmissionRequest, ImdPaymentError, ReviewedPaymentInput, SignedImdSubmission,
    canonicalize_u256_decimal, parse_exact_402_challenge, parse_nonzero_address, parse_u256_be,
    sign_imd_paid_submission, u256_checked_add, u256_is_zero, u256_to_decimal,
};
use crate::imd::journal::{
    BeginImdOperationParams, ImdBearerCustody, ImdJournalEntry, ImdJournalError,
    ImdOperationJournal, ImdReconcileSnapshot, OrderAdmissionTrack, OrderPaymentTrack,
    PaidByIndexOrder,
};
use crate::imd::models::{IMD_API_BASE_URL, MAX_RESPONSE_BODY_BYTES};
use crate::imd::wallet::{ImdEvmRpcTransport, ImdWalletError, fetch_payer_account_kind};
use crate::jcs::parse_strict_json_no_dups;
use crate::storage::{FailClosedJsonStore, SecretStore, StorageError, with_file_lock};
use crate::taskmarket_tempo::TorSocksResolver;
use crate::work_http::{BoundedReadError, read_bounded_bytes};

pub const CLOAK_TESTED_MAX_GOAL_STEPS: u32 = 8;
pub const MAX_RETAINED_PROPOSALS: usize = 50;
const MAX_ORDER_ID_LEN: usize = 128;

#[derive(Debug, Error)]
pub enum ImdPaidFlowError {
    #[error("{0}")]
    Blocked(String),
    #[error("Connection settings changed during IMD request. Retry to refresh.")]
    PolicyChanged,
    #[error("Blocked by Two-Way Disclosure Firewall: {summary}")]
    DisclosureBlocked {
        findings: Vec<String>,
        summary: String,
    },
    #[error("Draft changed after local disclosure check; re-run local check before continuing")]
    DraftMutationDetected,
    #[error("{0}")]
    UnsupportedInV1(String),
    #[error("IMD quote expired before payment submission; request a fresh quote")]
    QuoteExpired,
    #[error("IMD 402 payment challenge does not match reviewed quote: {0}")]
    ChallengeMismatch(String),
    #[error("IMD proposal '{0}' not found")]
    ProposalNotFound(String),
    #[error("invalid IMD proposal state transition: {0}")]
    InvalidProposalTransition(String),
    #[error("IMD proposal store is corrupted and kept intact without overwriting: {0}")]
    CorruptedProposalStore(String),
    #[error("sealed IMD bearer secret '{0}' is unavailable on this device")]
    MissingBearerSecret(String),
    #[error("IMD operation '{0}' has no remote order ID yet")]
    MissingOrderId(String),
    #[error("IMD rate-limited requests; retry after {retry_after_secs}s")]
    RateLimited {
        retry_after_secs: u64,
        retry_after_rfc3339: String,
    },
    #[error("IMD returned HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("IMD returned an incompatible paid-flow payload: {0}")]
    Incompatible(String),
    #[error("Can't reach IMD: {0}")]
    Unreachable(String),
    #[error("IMD payment error: {0}")]
    Payment(#[from] ImdPaymentError),
    #[error("IMD journal error: {0}")]
    Journal(#[from] ImdJournalError),
    #[error("IMD wallet error: {0}")]
    Wallet(#[from] ImdWalletError),
    #[error("IMD storage error: {0}")]
    Storage(String),
}

impl From<StorageError> for ImdPaidFlowError {
    fn from(value: StorageError) -> Self {
        Self::Storage(value.to_string())
    }
}

impl From<std::io::Error> for ImdPaidFlowError {
    fn from(value: std::io::Error) -> Self {
        Self::Storage(value.to_string())
    }
}

impl From<ImdClientError> for ImdPaidFlowError {
    fn from(value: ImdClientError) -> Self {
        match value {
            ImdClientError::Blocked(m) => Self::Blocked(m),
            ImdClientError::PolicyChanged => Self::PolicyChanged,
            ImdClientError::RateLimited {
                retry_after_secs,
                retry_after_rfc3339,
            } => Self::RateLimited {
                retry_after_secs,
                retry_after_rfc3339,
            },
            other => Self::Unreachable(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdGoalBounds {
    pub max_steps: u32,
    pub allow_purchased_child_jobs: bool,
}

impl ImdGoalBounds {
    /// Enforces Cloak v1 bounded research-only Goal limits (`min(server, 8)` steps,
    /// purchased child jobs strictly forbidden).
    pub fn validate_v1(
        requested_steps: Option<u32>,
        allow_purchased_child_jobs: bool,
        server_max_steps: Option<u32>,
    ) -> Result<Self, ImdPaidFlowError> {
        if allow_purchased_child_jobs {
            return Err(ImdPaidFlowError::UnsupportedInV1(
                "Purchased child jobs are disabled in Cloak v1.".into(),
            ));
        }
        let ceiling = server_max_steps
            .filter(|&s| s > 0)
            .map_or(CLOAK_TESTED_MAX_GOAL_STEPS, |s| {
                s.min(CLOAK_TESTED_MAX_GOAL_STEPS)
            });
        let steps = requested_steps.unwrap_or(ceiling);
        if steps == 0 || steps > ceiling {
            return Err(ImdPaidFlowError::UnsupportedInV1(format!(
                "Research goal steps must be between 1 and {ceiling} in Cloak v1."
            )));
        }
        Ok(Self {
            max_steps: steps,
            allow_purchased_child_jobs: false,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ImdProposalState {
    Prepared,
    ApprovedByHuman { operation_id: String },
    Dismissed { reason: String },
}

impl ImdProposalState {
    pub const fn is_terminal(&self) -> bool {
        matches!(self, Self::ApprovedByHuman { .. } | Self::Dismissed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdRequestProposal {
    pub proposal_id: String,
    pub output_kind: String,
    pub brief: String,
    pub public_source_url: Option<String>,
    pub goal_bounds: Option<ImdGoalBounds>,
    pub draft_check_token: String,
    pub boundary_notice: String,
    pub state: ImdProposalState,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImdProposalStoreData {
    proposals: Vec<ImdRequestProposal>,
}

pub struct CreateImdProposalParams<'a> {
    pub output_kind: &'a str,
    pub brief: &'a str,
    pub public_source_url: Option<&'a str>,
    pub requested_goal_steps: Option<u32>,
    pub allow_purchased_child_jobs: bool,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
}

/// Fail-closed local proposal store (`<data_dir>/imd/proposals.json`, `0o600`).
/// Agents can only create `Prepared` proposals requiring human GUI + `OwnerAuth` review.
pub struct ImdProposalStore;

impl ImdProposalStore {
    pub fn proposals_path(data_dir: &Path) -> PathBuf {
        data_dir.join("imd").join("proposals.json")
    }

    fn load_store(
        data_dir: &Path,
    ) -> Result<FailClosedJsonStore<ImdProposalStoreData>, ImdPaidFlowError> {
        let store = FailClosedJsonStore::<ImdProposalStoreData>::open(
            Self::proposals_path(data_dir),
            "IMD proposal store",
        );
        if let Some(reason) = store.corruption_error() {
            return Err(ImdPaidFlowError::CorruptedProposalStore(reason.to_string()));
        }
        Ok(store)
    }

    fn with_store<R>(
        data_dir: &Path,
        f: impl FnOnce(&mut FailClosedJsonStore<ImdProposalStoreData>) -> Result<R, ImdPaidFlowError>,
    ) -> Result<R, ImdPaidFlowError> {
        let path = Self::proposals_path(data_dir);
        with_file_lock::<R, ImdPaidFlowError>(&path, || f(&mut Self::load_store(data_dir)?))
    }

    pub fn load_all(data_dir: &Path) -> Result<Vec<ImdRequestProposal>, ImdPaidFlowError> {
        Ok(Self::load_store(data_dir)?.data().proposals.clone())
    }

    pub fn pending_count(data_dir: &Path) -> Result<usize, ImdPaidFlowError> {
        Ok(Self::load_all(data_dir)?
            .iter()
            .filter(|p| !p.state.is_terminal())
            .count())
    }

    pub fn ensure_prepared(data_dir: &Path, proposal_id: &str) -> Result<(), ImdPaidFlowError> {
        let proposals = Self::load_all(data_dir)?;
        let Some(p) = proposals.iter().find(|p| p.proposal_id == proposal_id) else {
            return Err(ImdPaidFlowError::ProposalNotFound(proposal_id.into()));
        };
        if p.state.is_terminal() {
            return Err(ImdPaidFlowError::InvalidProposalTransition(
                "proposal was already approved or dismissed".into(),
            ));
        }
        Ok(())
    }

    pub fn create_proposal(
        data_dir: &Path,
        params: &CreateImdProposalParams<'_>,
    ) -> Result<ImdRequestProposal, ImdPaidFlowError> {
        if params.allow_purchased_child_jobs {
            return Err(ImdPaidFlowError::UnsupportedInV1(
                "Purchased child jobs are disabled in Cloak v1.".into(),
            ));
        }
        let check = ImdController::check_draft_disclosure(
            params.output_kind,
            params.brief,
            params.public_source_url,
            params.private_terms,
            params.private_corpus,
        )
        .map_err(ImdPaidFlowError::UnsupportedInV1)?;
        if !check.disclosure_scan.passed {
            let summary = format!(
                "{} finding(s): {}",
                check.disclosure_scan.findings.len(),
                check.disclosure_scan.findings.join("; ")
            );
            return Err(ImdPaidFlowError::DisclosureBlocked {
                findings: check.disclosure_scan.findings,
                summary,
            });
        }
        let goal_bounds = if check.output_kind == "research_goal" {
            Some(ImdGoalBounds::validate_v1(
                params.requested_goal_steps,
                false,
                None,
            )?)
        } else {
            None
        };
        let now = Utc::now().to_rfc3339();
        let proposal = ImdRequestProposal {
            proposal_id: Uuid::new_v4().hyphenated().to_string(),
            output_kind: check.output_kind,
            brief: params.brief.trim().to_string(),
            public_source_url: check.public_source_url,
            goal_bounds,
            draft_check_token: check.draft_check_token,
            boundary_notice: check.boundary_notice,
            state: ImdProposalState::Prepared,
            created_at: now.clone(),
            updated_at: now,
        };
        Self::with_store(data_dir, |store| {
            Ok(store.mutate_and_persist("IMD proposal store", |data| {
                data.proposals.insert(0, proposal.clone());
                while data.proposals.len() > MAX_RETAINED_PROPOSALS {
                    if let Some(pos) = data.proposals.iter().rposition(|p| p.state.is_terminal()) {
                        data.proposals.remove(pos);
                    } else {
                        data.proposals.pop();
                    }
                }
                proposal
            })?)
        })
    }

    fn transition_proposal(
        data_dir: &Path,
        proposal_id: &str,
        next_state: ImdProposalState,
    ) -> Result<ImdRequestProposal, ImdPaidFlowError> {
        Self::with_store(data_dir, |store| {
            let mut inner_err = None;
            let updated = store.try_mutate_and_persist("IMD proposal store", |data| {
                let idx = data
                    .proposals
                    .iter()
                    .position(|p| p.proposal_id == proposal_id)?;
                if data.proposals[idx].state.is_terminal() {
                    inner_err = Some(ImdPaidFlowError::InvalidProposalTransition(
                        "cannot modify terminal proposal state".into(),
                    ));
                    return None;
                }
                data.proposals[idx].state = next_state;
                data.proposals[idx].updated_at = Utc::now().to_rfc3339();
                Some(data.proposals[idx].clone())
            })?;
            if let Some(err) = inner_err {
                return Err(err);
            }
            updated.ok_or_else(|| ImdPaidFlowError::ProposalNotFound(proposal_id.into()))
        })
    }

    pub fn mark_approved(
        data_dir: &Path,
        proposal_id: &str,
        operation_id: &str,
    ) -> Result<ImdRequestProposal, ImdPaidFlowError> {
        let op = operation_id.trim();
        if op.is_empty() {
            return Err(ImdPaidFlowError::InvalidProposalTransition(
                "operationId must be non-empty".into(),
            ));
        }
        Self::transition_proposal(
            data_dir,
            proposal_id,
            ImdProposalState::ApprovedByHuman {
                operation_id: op.to_string(),
            },
        )
    }

    pub fn dismiss(
        data_dir: &Path,
        proposal_id: &str,
        reason: &str,
    ) -> Result<ImdRequestProposal, ImdPaidFlowError> {
        Self::transition_proposal(
            data_dir,
            proposal_id,
            ImdProposalState::Dismissed {
                reason: reason.trim().to_string(),
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdPaidRawResponse {
    pub status: u16,
    pub retry_after: Option<String>,
    pub payment_required: Option<String>,
    pub body: Vec<u8>,
}

/// Abstract HTTP transport for authenticated & public IMD paid-requester routes.
pub trait ImdPaidHttpTransport: Send + Sync {
    fn get<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>>;

    fn post<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
        payment_signature: Option<&'a str>,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>>;
}

/// Privacy-gated reqwest transport retaining its Tor bridge and capping responses at 4 MiB.
pub struct ReqwestImdPaidTransport {
    _resolver: TorSocksResolver,
    client: reqwest::Client,
    base_url: String,
}

impl ReqwestImdPaidTransport {
    pub fn new(via_tor: bool, tor_proxy: Option<String>) -> Result<Self, ImdPaidFlowError> {
        let resolver = TorSocksResolver::new(tor_proxy);
        let client = resolver.build_http_client(
            via_tor,
            Duration::from_secs(30),
            Some("Regents-Cloak-IMD/1"),
            "Tor proxy unavailable. Start Tor to send IMD requests.",
            ImdPaidFlowError::Blocked,
            ImdPaidFlowError::Unreachable,
        )?;
        Ok(Self {
            _resolver: resolver,
            client,
            base_url: IMD_API_BASE_URL.into(),
        })
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        bearer_token: Option<&str>,
        payment_signature: Option<&str>,
        body: Option<&Value>,
    ) -> Result<ImdPaidRawResponse, ImdPaidFlowError> {
        if !path.starts_with('/')
            || path.contains("://")
            || path.contains("..")
            || path.bytes().any(|b| b.is_ascii_control() || b == b' ')
        {
            return Err(ImdPaidFlowError::Incompatible("invalid IMD path".into()));
        }
        let mut req = self
            .client
            .request(method, format!("{}{path}", self.base_url));
        if let Some(json_body) = body {
            req = req.json(json_body);
        }
        if let Some(tok) = bearer_token {
            req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {tok}"));
        }
        if let Some(sig) = payment_signature {
            req = req.header("PAYMENT-SIGNATURE", sig);
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| ImdPaidFlowError::Unreachable(e.to_string()))?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let payment_required = resp
            .headers()
            .get("payment-required")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = read_bounded_bytes(&mut resp, MAX_RESPONSE_BODY_BYTES)
            .await
            .map_err(|e| match e {
                BoundedReadError::Oversized => {
                    ImdPaidFlowError::Incompatible("IMD response exceeds 4 MiB cap".into())
                }
                BoundedReadError::Transport => {
                    ImdPaidFlowError::Unreachable("failed reading IMD response body".into())
                }
            })?;
        Ok(ImdPaidRawResponse {
            status,
            retry_after,
            payment_required,
            body: bytes,
        })
    }
}

impl ImdPaidHttpTransport for ReqwestImdPaidTransport {
    fn get<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>> {
        Box::pin(async move {
            self.send(reqwest::Method::GET, path, bearer_token, None, None)
                .await
        })
    }

    fn post<'a>(
        &'a self,
        path: &'a str,
        bearer_token: Option<&'a str>,
        payment_signature: Option<&'a str>,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<ImdPaidRawResponse, ImdPaidFlowError>> {
        Box::pin(async move {
            self.send(
                reqwest::Method::POST,
                path,
                bearer_token,
                payment_signature,
                Some(body),
            )
            .await
        })
    }
}

pub struct PreflightCheckParams<'a> {
    pub output_kind: &'a str,
    pub brief: &'a str,
    pub public_source_url: Option<&'a str>,
    pub draft_check_token: &'a str,
    pub requested_goal_steps: Option<u32>,
    pub allow_purchased_child_jobs: bool,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdRemotePreflightResult {
    pub kind: String,
    pub normalized_input_hash: String,
    pub blockers: Vec<String>,
    pub suggestions: Vec<String>,
    pub plan_summary: Option<String>,
    pub effective_max_steps: Option<u32>,
    pub proposes_purchased_child_jobs: bool,
}

pub struct QuoteRequestParams<'a> {
    pub output_kind: &'a str,
    pub brief: &'a str,
    pub public_source_url: Option<&'a str>,
    pub normalized_input_hash: &'a str,
    pub payer_address: &'a str,
    pub requested_goal_steps: Option<u32>,
    pub allow_purchased_child_jobs: bool,
    pub mainnet_opt_in: bool,
}

/// Prepared quote ready for human GUI + `OwnerAuth` review. Never holds raw bearer tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdPreparedQuote {
    pub operation_id: String,
    pub request_key: String,
    pub order_id: String,
    pub bearer_secret_id: String,
    pub resource: String,
    pub requester_scope_hash: String,
    pub policy_version: String,
    pub valid_after: u64,
    pub review: ReviewedPaymentInput,
    pub reviewed_payload_hash: String,
}

pub struct ApprovedSubmitContext<'a> {
    pub data_dir: &'a Path,
    pub secret_store: &'a SecretStore,
    pub http_transport: &'a dyn ImdPaidHttpTransport,
    pub rpc_transport: &'a dyn ImdEvmRpcTransport,
    pub wallet_key: &'a WalletSigningKey,
    pub initial_policy: &'a ImdNetworkPolicy,
}

pub struct ApprovedSubmitParams<'a> {
    pub prepared: &'a ImdPreparedQuote,
    pub expected_reviewed_payload_hash: &'a str,
    pub mainnet_opt_in: bool,
    pub proposal_id: Option<&'a str>,
    pub now: DateTime<Utc>,
}

/// Sanitized order summary safe for UI and read/reconcile MCP tools (strips bearer_secret_id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdOrderStatusSummary {
    pub operation_id: String,
    pub order_id: Option<String>,
    pub chain_id: u64,
    pub token_address: String,
    pub amount_atomic: String,
    pub pay_to: String,
    pub payment_track: OrderPaymentTrack,
    pub admission_track: OrderAdmissionTrack,
    pub created_at: String,
    pub updated_at: String,
}

fn check_live_policy<F: Fn() -> ImdNetworkPolicy>(
    initial: &ImdNetworkPolicy,
    live_policy: &F,
) -> Result<(), ImdPaidFlowError> {
    initial.check_allowed()?;
    let current = live_policy();
    if current != *initial {
        return Err(ImdPaidFlowError::PolicyChanged);
    }
    current.check_allowed()?;
    Ok(())
}

fn validate_v1_output_kind(raw: &str) -> Result<String, ImdPaidFlowError> {
    match raw.trim() {
        k @ ("report" | "website" | "research_goal") => Ok(k.to_string()),
        _ => Err(ImdPaidFlowError::UnsupportedInV1(
            "Cloak v1 supports only report, website, or bounded research_goal requests.".into(),
        )),
    }
}

fn validate_optional_https_url(raw: Option<&str>) -> Result<Option<String>, ImdPaidFlowError> {
    let Some(u) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = reqwest::Url::parse(u).map_err(|_| {
        ImdPaidFlowError::UnsupportedInV1("Public source URL must be a valid https:// URL.".into())
    })?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ImdPaidFlowError::UnsupportedInV1(
            "Public source URL must be https:// without credentials.".into(),
        ));
    }
    Ok(Some(parsed.to_string()))
}

fn build_request_body(
    kind: &str,
    brief: &str,
    source_url: Option<&str>,
    bounds: Option<&ImdGoalBounds>,
) -> Value {
    let mut body = json!({ "kind": kind, "brief": brief.trim() });
    if let Some(url) = source_url {
        body["sourceUrl"] = json!(url);
    }
    if let Some(b) = bounds {
        body["goal"] = json!({ "maxSteps": b.max_steps, "allowPurchasedChildJobs": false });
    }
    body
}

fn validate_order_id(raw: &str) -> Result<String, ImdPaidFlowError> {
    let clean = raw.trim();
    let ok = !clean.is_empty()
        && clean.len() <= MAX_ORDER_ID_LEN
        && clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !ok {
        return Err(ImdPaidFlowError::Incompatible("invalid IMD orderId".into()));
    }
    Ok(clean.to_string())
}

fn rate_limit_error(raw: &ImdPaidRawResponse, now: DateTime<Utc>) -> Option<ImdPaidFlowError> {
    if raw.status == 429 || (raw.status == 503 && raw.retry_after.is_some()) {
        let (secs, until) = parse_clamped_retry_after(raw.retry_after.as_deref(), now);
        return Some(ImdPaidFlowError::RateLimited {
            retry_after_secs: secs,
            retry_after_rfc3339: until.to_rfc3339(),
        });
    }
    None
}

fn check_rate_limit_or_http(
    raw: &ImdPaidRawResponse,
    now: DateTime<Utc>,
) -> Result<(), ImdPaidFlowError> {
    if let Some(err) = rate_limit_error(raw, now) {
        return Err(err);
    }
    if !(200..300).contains(&raw.status) {
        let msg = extract_error_message(&raw.body)
            .unwrap_or_else(|| format!("request rejected (HTTP {})", raw.status));
        return Err(ImdPaidFlowError::Http {
            status: raw.status,
            message: msg,
        });
    }
    Ok(())
}

fn extract_error_message(body: &[u8]) -> Option<String> {
    let val = parse_strict_json_no_dups(body).ok()?;
    opt_str(&val, &["message", "error", "reason", "detail"]).map(|s| s.chars().take(240).collect())
}

fn opt_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        v.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn req_str<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a str, ImdPaidFlowError> {
    opt_str(v, keys).ok_or_else(|| {
        ImdPaidFlowError::Incompatible(format!(
            "missing required field {}",
            keys.first().copied().unwrap_or("field")
        ))
    })
}

fn parse_string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| opt_str(item, &["message", "reason"]))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.chars().take(300).collect())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_u64_field(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| {
        v.get(*k).and_then(Value::as_u64).or_else(|| {
            v.get(*k)
                .and_then(Value::as_str)
                .and_then(|s| s.trim().parse().ok())
        })
    })
}

fn parse_chain_id(v: &Value) -> Result<u64, ImdPaidFlowError> {
    if let Some(cid) = parse_u64_field(v, &["chainId", "chain_id"]).filter(|&c| c > 0) {
        return Ok(cid);
    }
    if let Some(raw) = opt_str(v, &["network"]).and_then(|n| n.strip_prefix("eip155:"))
        && let Ok(cid) = raw.parse::<u64>()
        && cid > 0
    {
        return Ok(cid);
    }
    Err(ImdPaidFlowError::Incompatible(
        "missing valid chainId or eip155 network".into(),
    ))
}

fn parse_opt_uuid(v: &Value, keys: &[&str]) -> Option<Uuid> {
    opt_str(v, keys).and_then(|s| Uuid::parse_str(s).ok())
}

fn decode_402_challenge_bytes(raw: &ImdPaidRawResponse) -> Result<Vec<u8>, ImdPaidFlowError> {
    let Some(hdr) = raw
        .payment_required
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(raw.body.clone());
    };
    if hdr.starts_with('{') {
        return Ok(hdr.as_bytes().to_vec());
    }
    base64::engine::general_purpose::STANDARD
        .decode(hdr)
        .map_err(|e| {
            ImdPaidFlowError::Incompatible(format!("invalid base64 PAYMENT-REQUIRED: {e}"))
        })
}

fn generate_csprng_u256_nonce() -> String {
    loop {
        let mut bytes = [0u8; 32];
        crate::state::fill_os_random(&mut bytes);
        if !u256_is_zero(&bytes) {
            return u256_to_decimal(&bytes);
        }
    }
}

fn parse_order_status_snapshot(
    body: &[u8],
    fallback_order_id: &str,
) -> Result<ImdReconcileSnapshot, ImdPaidFlowError> {
    let val = parse_strict_json_no_dups(body)
        .map_err(|e| ImdPaidFlowError::Incompatible(format!("invalid order status JSON: {e}")))?;
    let order_id = opt_str(&val, &["orderId", "requestId", "id"])
        .map(validate_order_id)
        .transpose()?
        .unwrap_or_else(|| fallback_order_id.to_string());
    let status = opt_str(&val, &["status", "state", "admissionStatus"])
        .unwrap_or("")
        .to_ascii_lowercase();
    let payment_status = opt_str(&val, &["paymentStatus", "settlementStatus"])
        .unwrap_or("")
        .to_ascii_lowercase();
    let refund_status_raw = opt_str(&val, &["refundStatus", "refund_status"]);
    let refund_tx_hash = opt_str(&val, &["refundTxHash", "refund_tx_hash"]).map(str::to_string);
    let tx_hash =
        opt_str(&val, &["txHash", "paymentTxHash", "settlementTxHash"]).map(str::to_string);
    let payment_settled = val
        .get("paymentSettled")
        .or_else(|| val.get("settled"))
        .and_then(Value::as_bool);
    let job_id = parse_opt_uuid(&val, &["jobId", "job_id"]);
    let goal_id = parse_opt_uuid(&val, &["goalId", "goal_id"]);

    if status == "refunded"
        || payment_status == "refunded"
        || refund_status_raw.is_some_and(|s| s.eq_ignore_ascii_case("refunded"))
    {
        return Ok(ImdReconcileSnapshot::Refunded {
            order_id,
            tx_hash: refund_tx_hash.or(tx_hash),
        });
    }
    if matches!(
        status.as_str(),
        "refused_after_payment" | "refused" | "rejected_after_payment"
    ) && (payment_settled == Some(true)
        || matches!(payment_status.as_str(), "confirmed" | "settled")
        || tx_hash.is_some())
    {
        return Ok(ImdReconcileSnapshot::RefusedAfterPayment {
            order_id,
            tx_hash,
            reason: opt_str(&val, &["refusalReason", "reason", "error", "message"])
                .unwrap_or("Admission refused after payment settlement.")
                .to_string(),
            refund_status: refund_status_raw
                .unwrap_or("Not verified by IMD")
                .to_string(),
        });
    }
    if (matches!(
        status.as_str(),
        "accepted" | "admitted" | "queued" | "running" | "completed"
    ) || job_id.is_some()
        || goal_id.is_some())
        && payment_settled != Some(false)
    {
        return Ok(ImdReconcileSnapshot::Accepted {
            order_id,
            tx_hash,
            job_id,
            goal_id,
        });
    }
    if status == "expired" && payment_settled != Some(true) && tx_hash.is_none() {
        return Ok(ImdReconcileSnapshot::Expired);
    }
    if matches!(status.as_str(), "payment_failed" | "failed" | "rejected")
        && payment_settled == Some(false)
        && tx_hash.is_none()
    {
        return Ok(ImdReconcileSnapshot::PaymentFailed {
            reason: opt_str(&val, &["reason", "error", "message"])
                .unwrap_or("Payment failed before settlement.")
                .to_string(),
        });
    }
    Ok(ImdReconcileSnapshot::StillUncertain {
        reason: opt_str(&val, &["reason", "message"])
            .unwrap_or("Order settlement is still pending confirmation.")
            .to_string(),
    })
}

fn is_definitively_unsettled_4xx(body: &[u8]) -> Option<ImdReconcileSnapshot> {
    let val = parse_strict_json_no_dups(body).ok()?;
    let settled = val
        .get("paymentSettled")
        .or_else(|| val.get("settled"))
        .and_then(Value::as_bool)?;
    if settled || opt_str(&val, &["txHash", "paymentTxHash", "settlementTxHash"]).is_some() {
        return None;
    }
    if opt_str(&val, &["status", "code", "error"])
        .is_some_and(|s| s.eq_ignore_ascii_case("expired"))
    {
        return Some(ImdReconcileSnapshot::Expired);
    }
    Some(ImdReconcileSnapshot::PaymentFailed {
        reason: opt_str(&val, &["message", "reason", "error"])
            .unwrap_or("IMD rejected payment prior to settlement.")
            .to_string(),
    })
}

pub struct ImdPaidController;

impl ImdPaidController {
    pub fn sanitized_order_summary(entry: &ImdJournalEntry) -> ImdOrderStatusSummary {
        ImdOrderStatusSummary {
            operation_id: entry.operation_id.clone(),
            order_id: entry.order_id.clone(),
            chain_id: entry.review.chain_id,
            token_address: entry.review.token_address.clone(),
            amount_atomic: entry.review.amount_atomic.clone(),
            pay_to: entry.review.pay_to.clone(),
            payment_track: entry.payment_track.clone(),
            admission_track: entry.admission_track.clone(),
            created_at: entry.created_at.clone(),
            updated_at: entry.updated_at.clone(),
        }
    }

    /// Step 1 (`POST /requests/check`): verifies unmodified local disclosure token, enforces
    /// bounded research-only Goal rules, and parses server plan/blockers/normalizedInputHash.
    pub async fn check_request_preflight<F>(
        transport: &dyn ImdPaidHttpTransport,
        params: &PreflightCheckParams<'_>,
        initial_policy: &ImdNetworkPolicy,
        live_policy: F,
        now: DateTime<Utc>,
    ) -> Result<ImdRemotePreflightResult, ImdPaidFlowError>
    where
        F: Fn() -> ImdNetworkPolicy + Send + Sync,
    {
        if params.allow_purchased_child_jobs {
            return Err(ImdPaidFlowError::UnsupportedInV1(
                "Purchased child jobs are disabled in Cloak v1.".into(),
            ));
        }
        let local = ImdController::check_draft_disclosure(
            params.output_kind,
            params.brief,
            params.public_source_url,
            params.private_terms,
            params.private_corpus,
        )
        .map_err(ImdPaidFlowError::UnsupportedInV1)?;
        if !local.disclosure_scan.passed {
            let summary = format!(
                "{} finding(s): {}",
                local.disclosure_scan.findings.len(),
                local.disclosure_scan.findings.join("; ")
            );
            return Err(ImdPaidFlowError::DisclosureBlocked {
                findings: local.disclosure_scan.findings,
                summary,
            });
        }
        if !local
            .draft_check_token
            .eq_ignore_ascii_case(params.draft_check_token.trim())
        {
            return Err(ImdPaidFlowError::DraftMutationDetected);
        }
        let bounds = if local.output_kind == "research_goal" {
            Some(ImdGoalBounds::validate_v1(
                params.requested_goal_steps,
                false,
                None,
            )?)
        } else {
            None
        };

        check_live_policy(initial_policy, &live_policy)?;
        let body = build_request_body(
            &local.output_kind,
            params.brief,
            local.public_source_url.as_deref(),
            bounds.as_ref(),
        );
        let raw = transport.post("/requests/check", None, None, &body).await?;
        check_live_policy(initial_policy, &live_policy)?;
        check_rate_limit_or_http(&raw, now)?;

        let val = parse_strict_json_no_dups(&raw.body)
            .map_err(|e| ImdPaidFlowError::Incompatible(format!("invalid /check JSON: {e}")))?;
        let normalized_input_hash =
            req_str(&val, &["normalizedInputHash", "inputHash"])?.to_string();
        let kind = validate_v1_output_kind(opt_str(&val, &["kind"]).unwrap_or(&local.output_kind))?;
        let proposes_children = val
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
            || val
                .get("purchasedChildJobs")
                .or_else(|| val.get("goal").and_then(|g| g.get("purchasedChildJobs")))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if proposes_children {
            return Err(ImdPaidFlowError::UnsupportedInV1(
                "IMD plan proposes purchased child jobs, which are disabled in Cloak v1.".into(),
            ));
        }
        let server_max = val
            .get("goal")
            .and_then(|g| g.get("maxSteps"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let effective_max_steps = if kind == "research_goal" || bounds.is_some() {
            Some(
                ImdGoalBounds::validate_v1(params.requested_goal_steps, false, server_max)?
                    .max_steps,
            )
        } else {
            None
        };
        let plan_summary = opt_str(&val, &["planSummary", "summary"])
            .or_else(|| {
                val.get("plan")
                    .and_then(|p| opt_str(p, &["summary", "title"]))
            })
            .map(str::to_string);
        Ok(ImdRemotePreflightResult {
            kind,
            normalized_input_hash,
            blockers: parse_string_list(&val, "blockers"),
            suggestions: parse_string_list(&val, "suggestions"),
            plan_summary,
            effective_max_steps,
            proposes_purchased_child_jobs: false,
        })
    }

    /// Step 2 (`POST /requests/quote`): seals a fresh 64-hex CSPRNG bearer token, requests a
    /// quote, validates caps including in-flight pending spend, and binds `ReviewedPaymentInput`.
    pub async fn request_quote<F>(
        data_dir: &Path,
        secret_store: &SecretStore,
        transport: &dyn ImdPaidHttpTransport,
        params: &QuoteRequestParams<'_>,
        initial_policy: &ImdNetworkPolicy,
        live_policy: F,
        now: DateTime<Utc>,
    ) -> Result<ImdPreparedQuote, ImdPaidFlowError>
    where
        F: Fn() -> ImdNetworkPolicy + Send + Sync,
    {
        if params.allow_purchased_child_jobs {
            return Err(ImdPaidFlowError::UnsupportedInV1(
                "Purchased child jobs are disabled in Cloak v1.".into(),
            ));
        }
        let output_kind = validate_v1_output_kind(params.output_kind)?;
        let brief_len = params.brief.trim().chars().count();
        if brief_len == 0 || brief_len > 8_000 {
            return Err(ImdPaidFlowError::Blocked(
                "IMD request brief must be 1..=8000 characters.".into(),
            ));
        }
        let clean_url = validate_optional_https_url(params.public_source_url)?;
        let payer = to_eip55_checksum(&parse_nonzero_address(params.payer_address)?);
        let bounds = if output_kind == "research_goal" {
            Some(ImdGoalBounds::validate_v1(
                params.requested_goal_steps,
                false,
                None,
            )?)
        } else {
            None
        };
        check_live_policy(initial_policy, &live_policy)?;

        let operation_id = Uuid::new_v4().hyphenated().to_string();
        let request_key = format!("imd-req-{}", Uuid::new_v4().hyphenated());
        let (bearer_secret_id, raw_bearer) =
            ImdBearerCustody::create_and_seal(data_dir, secret_store)?;

        let result: Result<ImdPreparedQuote, ImdPaidFlowError> = async {
            let mut body = build_request_body(
                &output_kind,
                params.brief,
                clean_url.as_deref(),
                bounds.as_ref(),
            );
            body["requestKey"] = json!(request_key);
            body["payer"] = json!(payer);
            body["normalizedInputHash"] = json!(params.normalized_input_hash.trim());
            let raw = transport
                .post("/requests/quote", Some(raw_bearer.as_str()), None, &body)
                .await?;
            check_live_policy(initial_policy, &live_policy)?;
            check_rate_limit_or_http(&raw, now)?;

            let val = parse_strict_json_no_dups(&raw.body)
                .map_err(|e| ImdPaidFlowError::Incompatible(format!("invalid /quote JSON: {e}")))?;
            let order_id = validate_order_id(req_str(&val, &["orderId", "requestId", "id"])?)?;
            let chain_id = parse_chain_id(&val)?;
            let token_address = to_eip55_checksum(&parse_nonzero_address(req_str(
                &val,
                &["asset", "tokenAddress", "token"],
            )?)?);
            let pay_to = to_eip55_checksum(&parse_nonzero_address(req_str(
                &val,
                &["payTo", "pay_to", "recipient"],
            )?)?);
            let amount_atomic =
                canonicalize_u256_decimal(req_str(&val, &["amount", "amountAtomic"])?)?;
            let expires_at = parse_u64_field(&val, &["expiresAt", "expires_at"])
                .ok_or_else(|| ImdPaidFlowError::Incompatible("missing quote expiresAt".into()))?;
            let now_secs = u64::try_from(now.timestamp()).unwrap_or(0);
            if expires_at <= now_secs {
                return Err(ImdPaidFlowError::QuoteExpired);
            }

            let state = ImdOperationJournal::load_state(data_dir)?;
            let mut pending = [0u8; 32];
            for e in &state.entries {
                if !e.spend_accounted
                    && e.payment_track.reserves_spend_cap()
                    && e.review.chain_id == chain_id
                    && e.review.token_address.eq_ignore_ascii_case(&token_address)
                {
                    pending = u256_checked_add(pending, parse_u256_be(&e.review.amount_atomic)?)
                        .ok_or(ImdPaymentError::Uint256Overflow)?;
                }
            }
            state.policy.check_spend_with_pending(
                chain_id,
                &token_address,
                &pay_to,
                &amount_atomic,
                pending,
                params.mainnet_opt_in,
            )?;

            let review = ReviewedPaymentInput {
                normalized_input_hash: params.normalized_input_hash.trim().to_string(),
                payer,
                quote_id: req_str(&val, &["quoteId", "quote_id"])?.to_string(),
                quote_hash: req_str(&val, &["quoteHash", "quote_hash"])?.to_string(),
                action: req_str(&val, &["action"])?.to_string(),
                chain_id,
                token_address,
                amount_atomic,
                pay_to,
                expires_at,
            };
            let reviewed_payload_hash = review.reviewed_payload_hash_hex()?;
            Ok(ImdPreparedQuote {
                operation_id,
                request_key,
                order_id: order_id.clone(),
                bearer_secret_id: bearer_secret_id.clone(),
                resource: opt_str(&val, &["resource", "resourceUrl"])
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{IMD_API_BASE_URL}/requests/{order_id}/submit")),
                requester_scope_hash: req_str(
                    &val,
                    &["requesterScopeHash", "requester_scope_hash"],
                )?
                .to_string(),
                policy_version: opt_str(&val, &["policyVersion", "policy_version"])
                    .unwrap_or("1")
                    .to_string(),
                valid_after: parse_u64_field(&val, &["validAfter", "valid_after"])
                    .unwrap_or_else(|| now_secs.saturating_sub(60)),
                review,
                reviewed_payload_hash,
            })
        }
        .await;

        if result.is_err() {
            let _ = ImdBearerCustody::delete(data_dir, &bearer_secret_id);
        }
        result
    }

    async fn fetch_402_and_sign<F: Fn() -> ImdNetworkPolicy + Send + Sync>(
        ctx: &ApprovedSubmitContext<'_>,
        params: &ApprovedSubmitParams<'_>,
        submit_path: &str,
        raw_bearer: &str,
        permit2_nonce: &str,
        max_deadline: u64,
        live_policy: &F,
    ) -> Result<SignedImdSubmission, ImdPaidFlowError> {
        let prepared = params.prepared;
        let challenge_raw = ctx
            .http_transport
            .post(submit_path, Some(raw_bearer), None, &json!({}))
            .await?;
        check_live_policy(ctx.initial_policy, live_policy)?;
        if challenge_raw.status != 402 {
            if let Some(err) = rate_limit_error(&challenge_raw, params.now) {
                return Err(err);
            }
            return Err(ImdPaidFlowError::Http {
                status: challenge_raw.status,
                message: format!(
                    "expected HTTP 402 challenge before signing, got HTTP {}",
                    challenge_raw.status
                ),
            });
        }
        let challenge = parse_exact_402_challenge(&decode_402_challenge_bytes(&challenge_raw)?)?;
        if challenge.chain_id != prepared.review.chain_id
            || !challenge
                .asset
                .eq_ignore_ascii_case(&prepared.review.token_address)
            || !challenge
                .pay_to
                .eq_ignore_ascii_case(&prepared.review.pay_to)
            || challenge.amount_atomic != prepared.review.amount_atomic
        {
            return Err(ImdPaidFlowError::ChallengeMismatch(
                "402 challenge chain/asset/payTo/amount differed from reviewed quote".into(),
            ));
        }
        let now_secs = u64::try_from(params.now.timestamp()).unwrap_or(0);
        let permit2_deadline =
            max_deadline.min(now_secs.saturating_add(challenge.max_timeout_seconds));
        if permit2_deadline <= prepared.valid_after {
            return Err(ImdPaidFlowError::QuoteExpired);
        }
        let signed = sign_imd_paid_submission(
            ctx.wallet_key,
            &ImdPaidSubmissionRequest {
                review: &prepared.review,
                expected_review_hash: params.expected_reviewed_payload_hash,
                challenge: &challenge,
                resource: &prepared.resource,
                requester_scope_hash: &prepared.requester_scope_hash,
                nonce_decimal: permit2_nonce,
                valid_after: prepared.valid_after,
                deadline: permit2_deadline,
            },
        )?;
        check_live_policy(ctx.initial_policy, live_policy)?;
        Ok(signed)
    }

    /// Step 3 (`POST /requests/:id/submit` 2-phase): enforces review binding, EOA/EIP-7702 check,
    /// pre-dispatch journal reservation, exact `402` challenge equality, dual EIP-712 signing,
    /// pre-broadcast `SignedPending` Permit2 lock, and fail-closed settlement reconciliation.
    pub async fn submit_approved_quote<F>(
        ctx: &ApprovedSubmitContext<'_>,
        params: &ApprovedSubmitParams<'_>,
        live_policy: F,
    ) -> Result<ImdJournalEntry, ImdPaidFlowError>
    where
        F: Fn() -> ImdNetworkPolicy + Send + Sync,
    {
        check_live_policy(ctx.initial_policy, &live_policy)?;
        let prepared = params.prepared;
        let order_id = validate_order_id(&prepared.order_id)?;
        if let Some(pid) = params.proposal_id {
            ImdProposalStore::ensure_prepared(ctx.data_dir, pid)?;
        }
        if !prepared
            .review
            .reviewed_payload_hash_hex()?
            .eq_ignore_ascii_case(params.expected_reviewed_payload_hash.trim())
        {
            return Err(ImdPaymentError::ReviewMutationDetected.into());
        }
        let now_secs = u64::try_from(params.now.timestamp()).unwrap_or(0);
        let max_deadline = prepared.review.expires_at.saturating_sub(1);
        if now_secs >= prepared.review.expires_at || max_deadline <= prepared.valid_after {
            return Err(ImdPaidFlowError::QuoteExpired);
        }

        // Pre-submit EOA / EIP-7702 verification (rejects Safe / contract wallets fail-closed).
        let _payer_kind = fetch_payer_account_kind(
            ctx.rpc_transport,
            &prepared.review.payer,
            ctx.initial_policy,
            &live_policy,
        )
        .await?;
        let raw_bearer =
            ImdBearerCustody::load(ctx.data_dir, ctx.secret_store, &prepared.bearer_secret_id)?
                .ok_or_else(|| {
                    ImdPaidFlowError::MissingBearerSecret(prepared.bearer_secret_id.clone())
                })?;

        let permit2_nonce = generate_csprng_u256_nonce();
        ImdOperationJournal::begin_operation(
            ctx.data_dir,
            &BeginImdOperationParams {
                operation_id: &prepared.operation_id,
                request_key: &prepared.request_key,
                order_id: Some(&order_id),
                bearer_secret_id: &prepared.bearer_secret_id,
                review: &prepared.review,
                policy_version: &prepared.policy_version,
                permit2_nonce: &permit2_nonce,
                deadline: max_deadline,
                mainnet_opt_in: params.mainnet_opt_in,
            },
        )?;

        let rollback_payment_failed = |reason: String| {
            let _ = ImdOperationJournal::reconcile_order(
                ctx.data_dir,
                &prepared.operation_id,
                ImdReconcileSnapshot::PaymentFailed { reason },
            );
        };
        let submit_path = format!("/requests/{order_id}/submit");
        let signed = match Self::fetch_402_and_sign(
            ctx,
            params,
            &submit_path,
            raw_bearer.as_str(),
            &permit2_nonce,
            max_deadline,
            &live_policy,
        )
        .await
        {
            Ok(s) => s,
            Err(err) => {
                // Nothing left the device yet; release in-flight cap reservation cleanly.
                rollback_payment_failed(err.to_string());
                return Err(err);
            }
        };

        // Pre-broadcast SignedPending locks Permit2 and syncs exact signed deadline before
        // consuming any linked proposal or broadcasting the signed payload.
        if let Err(err) = ImdOperationJournal::mark_signed_pending(
            ctx.data_dir,
            &prepared.operation_id,
            Some(&order_id),
            &signed.payment_hash_hex,
            Some(signed.permit2_deadline),
        ) {
            rollback_payment_failed(err.to_string());
            return Err(err.into());
        }

        // Atomically consume linked proposal BEFORE broadcast so concurrent approvals cannot
        // double-buy; roll back SignedPending cleanly if proposal was already consumed/dismissed.
        if let Some(pid) = params.proposal_id
            && let Err(err) =
                ImdProposalStore::mark_approved(ctx.data_dir, pid, &prepared.operation_id)
        {
            rollback_payment_failed(err.to_string());
            return Err(err);
        }

        let mark_uncertain = |msg: String| {
            let _ = ImdOperationJournal::mark_uncertain(ctx.data_dir, &prepared.operation_id, &msg);
        };
        let submit_body = json!({ "quoteSignature": signed.quote_signature_hex });
        let raw = match ctx
            .http_transport
            .post(
                &submit_path,
                Some(raw_bearer.as_str()),
                Some(&signed.payment_signature_header),
                &submit_body,
            )
            .await
        {
            Ok(r) => r,
            Err(err) => {
                mark_uncertain(format!("Signed submit interrupted; reconcile before retrying: {err}"));
                return Err(err);
            }
        };

        if (200..300).contains(&raw.status) {
            let snapshot = match parse_order_status_snapshot(&raw.body, &order_id) {
                Ok(s) => s,
                Err(err) => {
                    mark_uncertain(format!("Unparseable 2xx submit response; reconcile via GET: {err}"));
                    return Err(err);
                }
            };
            return Ok(ImdOperationJournal::reconcile_order(
                ctx.data_dir,
                &prepared.operation_id,
                snapshot,
            )?);
        }
        if matches!(raw.status, 400 | 402 | 409 | 422)
            && let Some(unsettled) = is_definitively_unsettled_4xx(&raw.body)
        {
            let _ = ImdOperationJournal::reconcile_order(
                ctx.data_dir,
                &prepared.operation_id,
                unsettled,
            );
            return Err(ImdPaidFlowError::Http {
                status: raw.status,
                message: extract_error_message(&raw.body).unwrap_or_else(|| {
                    format!("IMD rejected unsettled payment (HTTP {})", raw.status)
                }),
            });
        }
        mark_uncertain(format!(
            "Ambiguous HTTP {} after signed submit; reconcile via GET",
            raw.status
        ));
        check_rate_limit_or_http(&raw, params.now)?;
        Err(ImdPaidFlowError::Http {
            status: raw.status,
            message: "Ambiguous submit response".into(),
        })
    }

    /// Step 4 (`GET /requests/:id`): reconciles an existing journal operation without creating
    /// or signing anything. Already-terminal `Confirmed`/`Refunded` entries return cleanly as-is.
    pub async fn reconcile_operation_remote<F>(
        data_dir: &Path,
        secret_store: &SecretStore,
        transport: &dyn ImdPaidHttpTransport,
        operation_id: &str,
        initial_policy: &ImdNetworkPolicy,
        live_policy: F,
        now: DateTime<Utc>,
    ) -> Result<ImdJournalEntry, ImdPaidFlowError>
    where
        F: Fn() -> ImdNetworkPolicy + Send + Sync,
    {
        let entry = ImdOperationJournal::load_state(data_dir)?
            .entries
            .into_iter()
            .find(|e| e.operation_id == operation_id)
            .ok_or_else(|| ImdJournalError::OperationNotFound(operation_id.into()))?;
        let fully_settled_terminal =
            matches!(entry.payment_track, OrderPaymentTrack::Refunded { .. })
                || (matches!(entry.payment_track, OrderPaymentTrack::Confirmed { .. })
                    && matches!(
                        entry.admission_track,
                        OrderAdmissionTrack::Accepted { job_id, goal_id }
                            if job_id.is_some() || goal_id.is_some()
                    ));
        if fully_settled_terminal {
            return Ok(entry);
        }
        let order_id = entry
            .order_id
            .as_deref()
            .ok_or_else(|| ImdPaidFlowError::MissingOrderId(operation_id.into()))
            .and_then(validate_order_id)?;
        let raw_bearer = ImdBearerCustody::load(data_dir, secret_store, &entry.bearer_secret_id)?
            .ok_or_else(|| {
            ImdPaidFlowError::MissingBearerSecret(entry.bearer_secret_id.clone())
        })?;

        check_live_policy(initial_policy, &live_policy)?;
        let raw = transport
            .get(&format!("/requests/{order_id}"), Some(raw_bearer.as_str()))
            .await?;
        check_live_policy(initial_policy, &live_policy)?;
        check_rate_limit_or_http(&raw, now)?;
        let snapshot = parse_order_status_snapshot(&raw.body, &order_id)?;
        Ok(ImdOperationJournal::reconcile_order(
            data_dir,
            operation_id,
            snapshot,
        )?)
    }

    /// Step 5 (`GET /requests/paid-by/:address`): public bearer-less order discovery after
    /// `.cloakvault` wallet restore on a fresh machine.
    pub async fn recover_orders_by_payer_remote<F>(
        data_dir: &Path,
        transport: &dyn ImdPaidHttpTransport,
        payer_address: &str,
        initial_policy: &ImdNetworkPolicy,
        live_policy: F,
        now: DateTime<Utc>,
    ) -> Result<usize, ImdPaidFlowError>
    where
        F: Fn() -> ImdNetworkPolicy + Send + Sync,
    {
        let payer_lower = format!("0x{}", hex::encode(parse_nonzero_address(payer_address)?));
        check_live_policy(initial_policy, &live_policy)?;
        let raw = transport
            .get(&format!("/requests/paid-by/{payer_lower}"), None)
            .await?;
        check_live_policy(initial_policy, &live_policy)?;
        check_rate_limit_or_http(&raw, now)?;

        let val = parse_strict_json_no_dups(&raw.body)
            .map_err(|e| ImdPaidFlowError::Incompatible(format!("invalid paid-by JSON: {e}")))?;
        let arr = val
            .as_array()
            .or_else(|| val.get("orders").and_then(Value::as_array))
            .or_else(|| val.get("requests").and_then(Value::as_array))
            .ok_or_else(|| {
                ImdPaidFlowError::Incompatible("paid-by response missing orders array".into())
            })?;

        let mut orders = Vec::with_capacity(arr.len());
        for item in arr {
            let (Ok(order_id), Ok(chain_id), Ok(token), Ok(pay_to), Ok(amount)) = (
                req_str(item, &["orderId", "requestId", "id"]).and_then(validate_order_id),
                parse_chain_id(item),
                req_str(item, &["asset", "tokenAddress", "token"]),
                req_str(item, &["payTo", "pay_to", "recipient"]),
                req_str(item, &["amount", "amountAtomic"]),
            ) else {
                continue;
            };
            orders.push(PaidByIndexOrder {
                order_id,
                payer: opt_str(item, &["payer", "from"])
                    .unwrap_or(&payer_lower)
                    .to_string(),
                chain_id,
                token_address: token.to_string(),
                pay_to: pay_to.to_string(),
                amount_atomic: amount.to_string(),
                tx_hash: opt_str(item, &["txHash", "paymentTxHash", "settlementTxHash"])
                    .map(str::to_string),
                job_id: parse_opt_uuid(item, &["jobId", "job_id"]),
                goal_id: parse_opt_uuid(item, &["goalId", "goal_id"]),
                refused_reason: opt_str(item, &["refusalReason", "refusedReason"])
                    .map(str::to_string),
                refund_status: opt_str(item, &["refundStatus", "refund_status"])
                    .map(str::to_string),
            });
        }
        Ok(ImdOperationJournal::merge_paid_by_index(data_dir, &orders)?)
    }
}
