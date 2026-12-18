//! Native Cloak SIWA (Sign-in with Agent) identity creation, owner pairing,
//! and grant-controlled typed service signing (Steps 1–2).
//!
//! Security & product invariants:
//! 1. **Stable internal identity separate from keys**: Every Cloak agent has a
//!    stable `agent_id: Uuid`. Its secp256k1 signing keypair (`subject =
//!    eip155:<chain_id>:<lowercase_address>`) is sealed inside `SecretStore`
//!    with owner-only permissions and zeroized on drop. Raw private keys never
//!    appear in DTOs, `Debug`, CLI output, or audit logs.
//! 2. **Honest custody labeling**: Every agent carries a `SiwaCustodyKind`
//!    (`LocalSealedVault`, `ExternalSigner`, `HostedRegents`,
//!    `ExternalWorkloadIssuer`) plus the actual `SecretBacking` protecting the
//!    local key on this device.
//! 3. **Privacy-profile alignment (8C)**: Local key creation works offline in
//!    `LocalOnly` and `AnonCloud`, while outbound SIWA broker and Regents
//!    service requests fail closed unless `SecurityProfile::PrivateCloud`
//!    ("All modes") is active.
//! 4. **Typed action interface — never raw "sign any bytes"**: Callers request
//!    a typed [`SiwaServiceAction`] under a [`SiwaActionGrant`] bound to
//!    [`GrantCaller`], `agent_id`, allowed actions, allowed origins, call cap,
//!    and expiry. Cloak evaluates the grant first, visibly refuses any action
//!    outside the grant (or when the agent is paused/revoked), records every
//!    decision to a secret-free owner-only JSONL audit log, and constructs +
//!    RFC 9421 signs the exact HTTP request itself.
//! 5. **Honest pairing labels (8D)**: A pairing record reports "Paired with a
//!    Regents account" and never implies per-action human consent.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use chrono::{DateTime, Utc};
use k256::ecdsa::SigningKey;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::security_profile::SecurityProfile;
use crate::storage::{
    SecretBacking, SecretStore, StorageError, append_owner_only_line, make_owner_only_dir,
    remove_file_if_exists, with_file_lock, write_json_pretty_atomically,
    write_owner_only_atomically,
};
use crate::task_grant::GrantCaller;

pub const DEFAULT_SIWA_BROKER_URL: &str = "https://siwa.regents.sh";
pub const DEFAULT_REGENTS_SERVICE_URL: &str = "https://regents.sh";
pub const DEFAULT_SIWA_CHAIN_ID: u64 = 8453;
pub const DEFAULT_SIWA_AUDIENCE: &str = "regents";
const SIWA_WALL_AUDIENCE: &str = "siwa-wall";
pub const DEFAULT_REQUEST_LIFETIME_SECS: i64 = 120;

const SIWA_KEY_ENTROPY: &[u8] = b"sh.regents.cloak.siwa-identity-key.v1";
const SIWA_STATE_REL: &str = "siwa/state.json";
const SIWA_AUDIT_REL: &str = "siwa/audit.jsonl";
const SIWA_KEYS_DIR_REL: &str = "siwa/keys";
const MAX_HTTP_TIMEOUT_SECS: u64 = 15;
const MAX_RECEIPT_SKEW_SECS: i64 = 30;

#[derive(Debug, Error)]
pub enum SiwaError {
    #[error("{0}")]
    ProfileBlocked(String),
    #[error("SIWA agent '{0}' not found.")]
    AgentNotFound(Uuid),
    #[error("SIWA action grant '{0}' not found.")]
    GrantNotFound(Uuid),
    #[error("SIWA grant proposal '{0}' not found.")]
    ProposalNotFound(Uuid),
    #[error("Action refused ({code}): {reason}")]
    ActionRefused { code: String, reason: String },
    #[error("Invalid endpoint URL '{0}': {1}")]
    InvalidEndpoint(String, String),
    #[error("HTTPS is required for SIWA endpoints unless loopback HTTP is explicitly allowed for testing.")]
    HttpsRequired,
    #[error("Cryptographic operation failed: {0}")]
    Crypto(String),
    #[error("Network error calling {0}: {1}")]
    Network(String, String),
    #[error("Protocol error from {0}: {1}")]
    Protocol(String, String),
    #[error("Secret storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

/// Honest custody classification for a managed agent identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SiwaCustodyKind {
    LocalSealedVault,
    ExternalSigner,
    HostedRegents,
    ExternalWorkloadIssuer,
}

impl SiwaCustodyKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LocalSealedVault => "Key managed locally in Cloak sealed vault",
            Self::ExternalSigner => "Key managed by your external signer",
            Self::HostedRegents => "Key managed by Regents hosting",
            Self::ExternalWorkloadIssuer => "Identity issued by an external agent platform",
        }
    }
}

/// Lifecycle state of a local SIWA agent identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SiwaAgentStatus {
    /// Active: may produce signatures when an active [`SiwaActionGrant`] permits the action.
    Active,
    /// Paused: Cloak refuses all new signatures on this device until resumed.
    /// Does not revoke remote permissions already issued outside Cloak.
    Paused,
    /// Revoked: permanently disabled on this device; sealed private key is erased.
    Revoked,
}

/// Pairing record proving this agent was paired with a Regents account via a one-time code.
/// Labeled accurately as "Paired with a Regents account" — never implies approval of a specific action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaPairingRecord {
    pub audience: String,
    pub service_origin: String,
    pub pairing_label: String,
    pub agent_name: Option<String>,
    pub account_handle: Option<String>,
    pub paired_at: DateTime<Utc>,
}

/// Public, secret-free agent identity record stored in Cloak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaAgentRecord {
    /// Stable internal Cloak identifier (remains stable across future key rotations).
    pub agent_id: Uuid,
    pub name: String,
    /// EIP-55 checksummed EVM address representing the dedicated SIWA identity key.
    pub address: String,
    pub chain_id: u64,
    /// Canonical SIWA caller ID (`eip155:<chain_id>:<lowercase_address>`).
    pub subject: String,
    pub custody: SiwaCustodyKind,
    pub custody_label: String,
    pub secret_backing: SecretBacking,
    pub status: SiwaAgentStatus,
    #[serde(default)]
    pub pairings: Vec<SiwaPairingRecord>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Strictly typed service actions that Cloak will construct and RFC 9421 sign.
/// Cloak NEVER exposes a raw "sign any bytes" primitive to agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiwaServiceAction {
    /// Check pairing without recording contact.
    RegentsWhoAmI,
    /// `GET /api/agents/v1/me` — check in and read permitted account/agent pairing state.
    RegentsCheckIn,
    /// `GET /api/agents/v1/assignments` — read permitted agent task assignments.
    RegentsListAssignments,
    /// `POST /api/agents/v1/pair` — exchange a one-time owner pairing code.
    RegentsPairWithCode,
    /// `POST /api/agents/v1/proposals` — consequential write: submit a proposal for review.
    RegentsPublishProposal,
    /// `POST /api/agents/v1/spend` — consequential financial write: request spend execution.
    RegentsSpendFunds,
    /// `POST /api/shared/siwa/wall/sign-in` — check into the public SIWA Verified Agent Wall.
    SiwaWallCheckIn,
    /// `POST /mcp` — invoke a SIWA-protected remote MCP server approved in `allowed_origins`.
    McpToolCall,
}

impl SiwaServiceAction {
    const fn meta(self) -> (&'static str, &'static str, &'static str, bool, &'static str) {
        match self {
            Self::RegentsWhoAmI => ("regents_whoami", "GET", "/api/agents/v1/whoami", false, "Check Regents pairing status"),
            Self::RegentsCheckIn => ("regents_check_in", "GET", "/api/agents/v1/me", false, "Read agent check-in and permitted account status on Regents"),
            Self::RegentsListAssignments => ("regents_list_assignments", "GET", "/api/agents/v1/assignments", false, "List permitted assignments on Regents"),
            Self::RegentsPairWithCode => ("regents_pair_with_code", "POST", "/api/agents/v1/pair", false, "Pair agent with Regents account using one-time code"),
            Self::RegentsPublishProposal => ("regents_publish_proposal", "POST", "/api/agents/v1/proposals", true, "Publish a proposal on Regents (consequential write)"),
            Self::RegentsSpendFunds => ("regents_spend_funds", "POST", "/api/agents/v1/spend", true, "Execute a spend operation on Regents (financial write)"),
            Self::SiwaWallCheckIn => (
                "siwa_wall_check_in",
                "POST",
                "/api/shared/siwa/wall/sign-in",
                false,
                "Check into the public SIWA Verified Agent Wall",
            ),
            Self::McpToolCall => (
                "mcp_tool_call",
                "POST",
                "/mcp",
                true,
                "Call a SIWA-protected remote MCP server",
            ),
        }
    }

    pub const fn as_str(self) -> &'static str { self.meta().0 }
    pub const fn http_method(self) -> &'static str { self.meta().1 }
    pub const fn http_path(self) -> &'static str { self.meta().2 }

    pub const fn service_audience(self) -> &'static str {
        match self {
            Self::SiwaWallCheckIn => SIWA_WALL_AUDIENCE,
            _ => DEFAULT_SIWA_AUDIENCE,
        }
    }

    /// Fixed required audience for first-party actions; `None` for third-party `McpToolCall`,
    /// where the owner approves the explicit target `service_audience` in the grant proposal.
    pub const fn required_audience(self) -> Option<&'static str> {
        match self {
            Self::SiwaWallCheckIn => Some(SIWA_WALL_AUDIENCE),
            Self::McpToolCall => None,
            _ => Some(DEFAULT_SIWA_AUDIENCE),
        }
    }

    /// Default audience when a caller omits `--audience` for a proposed action slice.
    /// Returns `None` for `McpToolCall`, which requires an explicit non-reserved audience.
    pub fn default_audience(actions: &[Self]) -> Option<&'static str> {
        if actions.contains(&Self::McpToolCall) {
            None
        } else if actions == [Self::SiwaWallCheckIn] {
            Some(SIWA_WALL_AUDIENCE)
        } else {
            Some(DEFAULT_SIWA_AUDIENCE)
        }
    }

    pub const fn summary(self) -> &'static str { self.meta().4 }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "regents_whoami" | "whoami" => Some(Self::RegentsWhoAmI),
            "regents_check_in" | "check_in" | "checkin" | "me" => Some(Self::RegentsCheckIn),
            "regents_list_assignments" | "assignments" => Some(Self::RegentsListAssignments),
            "regents_pair_with_code" | "pair" => Some(Self::RegentsPairWithCode),
            "regents_publish_proposal" | "publish_proposal" | "publish" => Some(Self::RegentsPublishProposal),
            "regents_spend_funds" | "spend_funds" | "spend" => Some(Self::RegentsSpendFunds),
            "siwa_wall_check_in" | "wall_check_in" | "wall" => Some(Self::SiwaWallCheckIn),
            "mcp_tool_call" | "mcp" => Some(Self::McpToolCall),
            _ => None,
        }
    }
}

/// Lifecycle state of a CLI/agent-requested SIWA action grant awaiting owner approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SiwaGrantProposalStatus {
    Pending,
    Approved,
    Denied,
}

/// Pending SIWA grant proposal staged by CLI or local agents; never grants live signing
/// authority until the human owner approves it via OS authentication in desktop Cloak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaGrantProposal {
    pub proposal_id: Uuid,
    pub agent_id: Uuid,
    pub agent_name: String,
    pub authenticated_caller: GrantCaller,
    pub service_audience: String,
    pub allowed_origins: Vec<String>,
    pub allowed_actions: Vec<SiwaServiceAction>,
    pub max_calls: u32,
    pub ttl_minutes: Option<u64>,
    #[serde(default)]
    pub task_label: Option<String>,
    pub policy_epoch: u64,
    pub proposal_hash: String,
    pub status: SiwaGrantProposalStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub approved_grant_id: Option<Uuid>,
    #[serde(default)]
    pub denial_reason: Option<String>,
}

/// Scoped Cloak grant controlling which caller may invoke which typed SIWA
/// service actions on behalf of an agent identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaActionGrant {
    pub grant_id: Uuid,
    pub agent_id: Uuid,
    pub authenticated_caller: GrantCaller,
    pub service_audience: String,
    pub allowed_origins: Vec<String>,
    pub allowed_actions: Vec<SiwaServiceAction>,
    pub max_calls: u32,
    #[serde(default)]
    pub used_calls: u32,
    #[serde(default)]
    pub task_label: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum SiwaGrantDecision {
    Allowed,
    Denied { code: String, reason: String },
}

impl SiwaActionGrant {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none()
            && self.expires_at.is_none_or(|exp| now < exp)
            && self.used_calls < self.max_calls
    }

    pub fn evaluate(
        &self,
        agent: &SiwaAgentRecord,
        caller: GrantCaller,
        action: SiwaServiceAction,
        origin: &str,
        now: DateTime<Utc>,
    ) -> SiwaGrantDecision {
        let deny = |code: &str, reason: &str| SiwaGrantDecision::Denied {
            code: code.to_string(),
            reason: reason.to_string(),
        };

        let norm_origin = normalize_origin(origin);
        let rules = [
            (
                agent.status == SiwaAgentStatus::Paused,
                "agent_paused",
                "Agent signing is paused on this device; resume the agent before signing.",
            ),
            (
                agent.status == SiwaAgentStatus::Revoked,
                "agent_revoked",
                "Agent identity was permanently revoked on this device.",
            ),
            (
                self.agent_id != agent.agent_id,
                "agent_mismatch",
                "Grant is bound to a different Cloak SIWA agent identity.",
            ),
            (
                self.revoked_at.is_some(),
                "grant_revoked",
                "SIWA action grant has been revoked.",
            ),
            (
                self.expires_at.is_some_and(|exp| now >= exp),
                "grant_expired",
                "SIWA action grant has expired.",
            ),
            (
                self.authenticated_caller != caller,
                "caller_mismatch",
                "Grant is bound to a different authenticated local caller.",
            ),
            (
                action.required_audience().map_or_else(
                    || {
                        !is_valid_audience_syntax(&self.service_audience)
                            || is_reserved_first_party_audience(&self.service_audience)
                    },
                    |req| !self.service_audience.eq_ignore_ascii_case(req),
                ),
                "audience_mismatch",
                "Action's target service audience is outside this grant.",
            ),
            (
                norm_origin.as_deref().is_none_or(|target| {
                    !self
                        .allowed_origins
                        .iter()
                        .any(|a| normalize_origin(a).as_deref() == Some(target))
                }),
                "origin_not_allowed",
                "Target service origin is not in this grant's allowlist.",
            ),
        ];
        if let Some((_, code, reason)) = rules.into_iter().find(|(failed, _, _)| *failed) {
            return deny(code, reason);
        }
        if !self.allowed_actions.contains(&action) {
            return deny(
                "action_not_permitted",
                &format!(
                    "Action '{}' is outside this grant's permitted actions (requires a new owner approval).",
                    action.as_str()
                ),
            );
        }
        if self.used_calls >= self.max_calls {
            return deny("max_calls_exceeded", "SIWA action grant call limit has been reached.");
        }
        SiwaGrantDecision::Allowed
    }
}

/// Secret-free audit log entry written for every SIWA signing attempt (allowed or refused).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaSigningAuditEntry {
    pub entry_id: Uuid,
    pub recorded_at: DateTime<Utc>,
    pub agent_id: Uuid,
    pub subject: String,
    pub grant_id: Option<Uuid>,
    pub caller: GrantCaller,
    pub action: String,
    pub method: String,
    pub path: String,
    pub authority: String,
    pub decision: String,
    #[serde(default)]
    pub refusal_code: Option<String>,
    #[serde(default)]
    pub http_status: Option<u16>,
    pub summary: String,
}

/// Outcome returned when executing a typed service action through Cloak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwaActionExecutionResult {
    pub agent_id: Uuid,
    pub subject: String,
    pub grant_id: Uuid,
    pub action: SiwaServiceAction,
    pub method: String,
    pub url: String,
    pub http_status: u16,
    pub response_body: Value,
    pub remaining_calls: u32,
}

/// Cached SIWA broker receipt bound to `(agent_id, audience, chain_id)`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedSiwaReceipt {
    agent_id: Uuid,
    audience: String,
    chain_id: u64,
    key_id: String,
    receipt: String,
    expires_at: DateTime<Utc>,
}

impl fmt::Debug for CachedSiwaReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedSiwaReceipt")
            .field("agent_id", &self.agent_id)
            .field("audience", &self.audience)
            .field("chain_id", &self.chain_id)
            .field("receipt", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SiwaPersistedState {
    version: u32,
    #[serde(default)]
    agents: Vec<SiwaAgentRecord>,
    #[serde(default)]
    grants: Vec<SiwaActionGrant>,
    #[serde(default)]
    grant_proposals: Vec<SiwaGrantProposal>,
    #[serde(default)]
    receipts: Vec<CachedSiwaReceipt>,
}

impl SiwaPersistedState {
    fn agent(&self, agent_id: Uuid) -> Result<&SiwaAgentRecord, SiwaError> {
        self.agents.iter().find(|a| a.agent_id == agent_id).ok_or(SiwaError::AgentNotFound(agent_id))
    }
    fn agent_mut(&mut self, agent_id: Uuid) -> Result<&mut SiwaAgentRecord, SiwaError> {
        self.agents.iter_mut().find(|a| a.agent_id == agent_id).ok_or(SiwaError::AgentNotFound(agent_id))
    }
    fn grant_mut(&mut self, grant_id: Uuid) -> Result<&mut SiwaActionGrant, SiwaError> {
        self.grants.iter_mut().find(|g| g.grant_id == grant_id).ok_or(SiwaError::GrantNotFound(grant_id))
    }
    fn proposal_mut(&mut self, proposal_id: Uuid) -> Result<&mut SiwaGrantProposal, SiwaError> {
        self.grant_proposals
            .iter_mut()
            .find(|p| p.proposal_id == proposal_id)
            .ok_or(SiwaError::ProposalNotFound(proposal_id))
    }
}

impl SiwaAgentRecord {
    fn require_not_revoked(&self, reason: impl Into<String>) -> Result<(), SiwaError> {
        if self.status == SiwaAgentStatus::Revoked {
            return Err(SiwaError::ActionRefused { code: "agent_revoked".into(), reason: reason.into() });
        }
        Ok(())
    }
}

/// Network endpoints & transport options for Cloak SIWA operations.
#[derive(Debug, Clone)]
pub struct SiwaEndpointConfig {
    pub broker_url: String,
    pub regents_url: String,
    /// Only enabled for local loopback tests (`http://127.0.0.1:<port>`). Production requires HTTPS.
    pub allow_loopback_http: bool,
}

impl Default for SiwaEndpointConfig {
    fn default() -> Self {
        Self {
            broker_url: DEFAULT_SIWA_BROKER_URL.to_string(),
            regents_url: DEFAULT_REGENTS_SERVICE_URL.to_string(),
            allow_loopback_http: false,
        }
    }
}

/// Owner-only manager for native Cloak SIWA identities, owner pairing, scoped
/// typed signing grants, and secret-free signing audit logs.
pub struct SiwaIdentityManager {
    data_dir: PathBuf,
    secret_store: SecretStore,
    endpoints: SiwaEndpointConfig,
    via_tor: bool,
    tor_socks_proxy: Option<String>,
    tor: crate::taskmarket_tempo::TorSocksResolver,
}

impl SiwaIdentityManager {
    fn from_store(data_dir: PathBuf, secret_store: SecretStore, endpoints: SiwaEndpointConfig) -> Self {
        Self { data_dir, secret_store, endpoints, via_tor: false, tor_socks_proxy: None, tor: crate::taskmarket_tempo::TorSocksResolver::new(None) }
    }

    pub fn with_tor(mut self, via_tor: bool, tor_socks_proxy: Option<String>) -> Self {
        self.via_tor = via_tor;
        self.tor_socks_proxy = tor_socks_proxy.clone();
        self.tor.set(tor_socks_proxy);
        self
    }

    pub fn open(data_dir: impl Into<PathBuf>, endpoints: SiwaEndpointConfig) -> Self {
        let dir = data_dir.into();
        let store = SecretStore::new(&dir);
        Self::from_store(dir, store, endpoints)
    }

    pub fn with_local_key_store(data_dir: impl Into<PathBuf>, endpoints: SiwaEndpointConfig) -> Self {
        let dir = data_dir.into();
        let store = SecretStore::with_local_key_file(&dir);
        Self::from_store(dir, store, endpoints)
    }

    fn state_path(&self) -> PathBuf {
        self.data_dir.join(SIWA_STATE_REL)
    }

    fn audit_path(&self) -> PathBuf {
        self.data_dir.join(SIWA_AUDIT_REL)
    }

    fn key_path(&self, agent_id: Uuid) -> PathBuf {
        self.data_dir
            .join(SIWA_KEYS_DIR_REL)
            .join(format!("{agent_id}.sealed"))
    }

    fn load_state(&self) -> Result<SiwaPersistedState, SiwaError> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(SiwaPersistedState {
                version: 1,
                ..Default::default()
            });
        }
        let bytes = fs::read(&path)?;
        serde_json::from_slice(&bytes).map_err(|err| {
            SiwaError::Storage(StorageError::Crypto(format!(
                "SIWA state file is unreadable (stopped to protect your saved data): {err}"
            )))
        })
    }

    fn save_state(&self, state: &SiwaPersistedState) -> Result<(), SiwaError> {
        let mut s = state.clone();
        s.version = 1;
        write_json_pretty_atomically(&self.state_path(), &s)?;
        Ok(())
    }

    /// Serializes read-modify-write updates to `siwa/state.json` across both
    /// in-process async tasks and concurrent OS processes (`cloak siwa exec`).
    fn mutate_state<T>(
        &self,
        f: impl FnOnce(&mut SiwaPersistedState) -> Result<T, SiwaError>,
    ) -> Result<T, SiwaError> {
        let state_path = self.state_path();
        with_file_lock::<T, SiwaError>(&state_path, || {
            let mut state = self.load_state()?;
            let out = f(&mut state)?;
            self.save_state(&state)?;
            Ok(out)
        })
    }

    fn append_audit(&self, entry: &SiwaSigningAuditEntry) {
        if let Ok(line) = serde_json::to_vec(entry) {
            let _ = append_owner_only_line(&self.audit_path(), &line);
        }
    }

    /// **Step 1a**: Creates a dedicated native SIWA secp256k1 identity on this
    /// device and seals its private key inside Cloak's [`SecretStore`].
    ///
    /// Works completely offline (allowed in `LocalOnly`, `AnonCloud`, and
    /// `PrivateCloud`). Requires zero wallet balance or onchain registration.
    pub fn create_identity(
        &self,
        name: impl Into<String>,
        chain_id: Option<u64>,
    ) -> Result<SiwaAgentRecord, SiwaError> {
        let clean_name = name.into().trim().to_string();
        let label = if clean_name.is_empty() {
            "Cloak Agent".to_string()
        } else {
            clean_name
        };
        let chain_id = chain_id.unwrap_or(DEFAULT_SIWA_CHAIN_ID);
        if chain_id == 0 {
            return Err(SiwaError::Crypto("chain_id must be > 0".into()));
        }

        let signing_key = <SigningKey as k256::elliptic_curve::Generate>::generate();
        let raw_priv = Zeroizing::new(signing_key.to_bytes().to_vec());
        let address = derive_eip55_address(&signing_key);
        let subject = format!("eip155:{chain_id}:{}", address.to_ascii_lowercase());
        let agent_id = Uuid::new_v4();

        make_owner_only_dir(&self.data_dir.join(SIWA_KEYS_DIR_REL))?;
        let sealed = self.secret_store.protect(&raw_priv, SIWA_KEY_ENTROPY)?;
        write_owner_only_atomically(&self.key_path(agent_id), &sealed)?;

        let now = Utc::now();
        let backing = self.secret_store.backing();
        let record = SiwaAgentRecord {
            agent_id,
            name: label,
            address,
            chain_id,
            subject,
            custody: SiwaCustodyKind::LocalSealedVault,
            custody_label: format!(
                "{} ({})",
                SiwaCustodyKind::LocalSealedVault.label(),
                backing.label()
            ),
            secret_backing: backing,
            status: SiwaAgentStatus::Active,
            pairings: Vec::new(),
            created_at: now,
            updated_at: now,
        };

        self.mutate_state(|state| {
            state.agents.push(record.clone());
            Ok(())
        })?;
        Ok(record)
    }

    pub fn list_identities(&self) -> Result<Vec<SiwaAgentRecord>, SiwaError> {
        Ok(self.load_state()?.agents)
    }

    pub fn get_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        Ok(self.load_state()?.agent(agent_id)?.clone())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_audit(
        &self,
        recorded_at: DateTime<Utc>,
        agent: &SiwaAgentRecord,
        grant_id: Option<Uuid>,
        caller: GrantCaller,
        action: SiwaServiceAction,
        authority: String,
        decision: &str,
        refusal_code: Option<String>,
        http_status: Option<u16>,
        summary: String,
    ) {
        self.append_audit(&SiwaSigningAuditEntry {
            entry_id: Uuid::new_v4(), recorded_at, agent_id: agent.agent_id, subject: agent.subject.clone(),
            grant_id, caller, action: action.as_str().into(), method: action.http_method().into(),
            path: action.http_path().into(), authority, decision: decision.into(), refusal_code, http_status, summary,
        });
    }

    fn set_identity_status(&self, agent_id: Uuid, next: SiwaAgentStatus, verb: &str) -> Result<SiwaAgentRecord, SiwaError> {
        self.mutate_state(|state| {
            let agent = state.agent_mut(agent_id)?;
            agent.require_not_revoked(format!("Cannot {verb} a permanently revoked agent identity."))?;
            agent.status = next;
            agent.updated_at = Utc::now();
            let out = agent.clone();
            if next == SiwaAgentStatus::Paused { state.receipts.retain(|r| r.agent_id != agent_id); }
            Ok(out)
        })
    }

    /// Pauses local signing for this agent on this device and purges any cached
    /// SIWA receipts for it (does not revoke remote grants).
    pub fn pause_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.set_identity_status(agent_id, SiwaAgentStatus::Paused, "pause")
    }

    pub fn resume_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.set_identity_status(agent_id, SiwaAgentStatus::Active, "resume")
    }

    /// Permanently revokes the local signing key (erases sealed key material,
    /// revokes active local grants, and drops cached receipts).
    pub fn revoke_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.mutate_state(|state| {
            let now = Utc::now();
            let agent = state.agent_mut(agent_id)?;
            agent.status = SiwaAgentStatus::Revoked;
            agent.updated_at = now;
            let out = agent.clone();

            for grant in &mut state.grants {
                if grant.agent_id == agent_id && grant.revoked_at.is_none() {
                    grant.revoked_at = Some(now);
                }
            }
            for prop in &mut state.grant_proposals {
                if prop.agent_id == agent_id && prop.status == SiwaGrantProposalStatus::Pending {
                    prop.status = SiwaGrantProposalStatus::Denied;
                    prop.resolved_at = Some(now);
                    prop.denial_reason = Some("Agent identity revoked.".into());
                }
            }
            state.receipts.retain(|r| r.agent_id != agent_id);
            let _ = remove_file_if_exists(&self.key_path(agent_id));
            Ok(out)
        })
    }

    fn resolve_grant_origins(
        &self,
        allowed_origins: Vec<String>,
        actions: &[SiwaServiceAction],
    ) -> Result<Vec<String>, SiwaError> {
        let mut origins = Vec::new();
        for raw in allowed_origins {
            if raw.trim().is_empty() {
                continue;
            }
            let canon = validate_endpoint(&raw, self.endpoints.allow_loopback_http)?;
            if !origins.contains(&canon) {
                origins.push(canon);
            }
        }
        if actions.contains(&SiwaServiceAction::McpToolCall) && origins.len() != 1 {
            return Err(SiwaError::ActionRefused {
                code: "invalid_origins".into(),
                reason: "mcp_tool_call grants must specify exactly one explicit target origin.".into(),
            });
        }
        if actions.contains(&SiwaServiceAction::SiwaWallCheckIn) {
            let broker = validate_endpoint(&self.endpoints.broker_url, self.endpoints.allow_loopback_http)?;
            if origins.is_empty() {
                return Ok(vec![broker]);
            }
            if origins.iter().any(|o| o != &broker) {
                return Err(SiwaError::ActionRefused {
                    code: "invalid_origins".into(),
                    reason: format!("siwa_wall_check_in grants may only target {broker}."),
                });
            }
            return Ok(origins);
        }
        if origins.is_empty() {
            Ok(vec![validate_endpoint(
                &self.endpoints.regents_url,
                self.endpoints.allow_loopback_http,
            )?])
        } else {
            Ok(origins)
        }
    }

    /// Issues a bounded [`SiwaActionGrant`] allowing `caller` to execute ONLY
    /// `allowed_actions` on `allowed_origins` for `agent_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_action_grant(
        &self,
        agent_id: Uuid,
        caller: GrantCaller,
        service_audience: impl Into<String>,
        allowed_origins: Vec<String>,
        allowed_actions: Vec<SiwaServiceAction>,
        max_calls: u32,
        ttl_minutes: Option<u64>,
        task_label: Option<String>,
    ) -> Result<SiwaActionGrant, SiwaError> {
        let deduped = dedupe_actions(allowed_actions);
        let service_audience = service_audience.into();
        let bounded_calls = max_calls.clamp(1, 10_000);
        validate_siwa_grant_proposal_fields(&service_audience, &deduped, bounded_calls, ttl_minutes)?;
        let origins = self.resolve_grant_origins(allowed_origins, &deduped)?;
        self.mutate_state(|state| {
            state.agent(agent_id)?.require_not_revoked("Cannot grant actions to a revoked agent identity.")?;

            let now = Utc::now();
            let grant = SiwaActionGrant {
                grant_id: Uuid::new_v4(),
                agent_id,
                authenticated_caller: caller,
                service_audience,
                allowed_origins: origins,
                allowed_actions: deduped,
                max_calls: bounded_calls,
                used_calls: 0,
                task_label,
                created_at: now,
                expires_at: ttl_minutes.map(|m| now + chrono::Duration::minutes(m as i64)),
                revoked_at: None,
            };
            state.grants.push(grant.clone());
            Ok(grant)
        })
    }

    /// Stages a pending [`SiwaGrantProposal`] for owner OS-authenticated approval
    /// in desktop Cloak (Personal Agent Home). Never creates a live grant directly.
    #[allow(clippy::too_many_arguments)]
    pub fn propose_action_grant(
        &self,
        agent_id: Uuid,
        caller: GrantCaller,
        service_audience: impl Into<String>,
        allowed_origins: Vec<String>,
        allowed_actions: Vec<SiwaServiceAction>,
        max_calls: u32,
        ttl_minutes: Option<u64>,
        task_label: Option<String>,
    ) -> Result<SiwaGrantProposal, SiwaError> {
        let deduped = dedupe_actions(allowed_actions);
        let service_audience = service_audience.into();
        let bounded_calls = max_calls.clamp(1, 10_000);
        validate_siwa_grant_proposal_fields(&service_audience, &deduped, bounded_calls, ttl_minutes)?;
        let now = Utc::now();
        let mut epoch_store = crate::agent_home::PolicyEpochStore::open(&self.data_dir);
        let policy_epoch = match epoch_store.current(now) {
            Ok(Some(snap)) => snap.policy_epoch,
            Ok(None) => epoch_store
                .observe(crate::agent_home::PolicyDimensions::default(), now)
                .map(|s| s.policy_epoch)
                .map_err(|e| SiwaError::Io(std::io::Error::other(format!("policy epoch init: {e}"))))?,
            Err(e) => return Err(SiwaError::Io(std::io::Error::other(format!("policy epoch read: {e}")))),
        };
        let clean_label = task_label
            .map(|s| s.trim().chars().take(120).collect::<String>())
            .filter(|s| !s.is_empty());

        self.mutate_state(|state| {
            let agent = state.agent(agent_id)?;
            agent.require_not_revoked("Cannot propose a grant for a revoked agent identity.")?;
            let agent_name = agent.name.clone();
            let origins = self.resolve_grant_origins(allowed_origins, &deduped)?;
            let proposal_id = Uuid::new_v4();
            let proposal_hash = compute_siwa_proposal_hash(
                proposal_id,
                agent_id,
                caller,
                &service_audience,
                &origins,
                &deduped,
                bounded_calls,
                ttl_minutes,
                clean_label.as_deref(),
                policy_epoch,
            )?;
            let proposal = SiwaGrantProposal {
                proposal_id,
                agent_id,
                agent_name,
                authenticated_caller: caller,
                service_audience,
                allowed_origins: origins,
                allowed_actions: deduped,
                max_calls: bounded_calls,
                ttl_minutes,
                task_label: clean_label,
                policy_epoch,
                proposal_hash,
                status: SiwaGrantProposalStatus::Pending,
                created_at: now,
                resolved_at: None,
                approved_grant_id: None,
                denial_reason: None,
            };
            state.grant_proposals.push(proposal.clone());
            if state.grant_proposals.len() > 100 {
                let drop_n = state.grant_proposals.len() - 100;
                state.grant_proposals.drain(0..drop_n);
            }
            Ok(proposal)
        })
    }

    pub fn list_grant_proposals(&self, agent_id: Option<Uuid>) -> Result<Vec<SiwaGrantProposal>, SiwaError> {
        let mut list: Vec<SiwaGrantProposal> = self
            .load_state()?
            .grant_proposals
            .into_iter()
            .filter(|p| agent_id.is_none_or(|id| p.agent_id == id))
            .collect();
        list.reverse();
        Ok(list)
    }

    /// Owner-approves a staged [`SiwaGrantProposal`] bound to exact recomputed
    /// JCS `proposal_hash` and live `policy_epoch`, minting a live [`SiwaActionGrant`].
    pub fn approve_grant_proposal(
        &self,
        proposal_id: Uuid,
        expected_proposal_hash: &str,
        live_policy_epoch: u64,
    ) -> Result<(SiwaGrantProposal, SiwaActionGrant), SiwaError> {
        self.mutate_state(|state| {
            let now = Utc::now();
            let snapshot = state.proposal_mut(proposal_id)?.clone();
            if snapshot.status != SiwaGrantProposalStatus::Pending {
                return Err(SiwaError::ActionRefused {
                    code: "proposal_not_pending".into(),
                    reason: format!("SIWA grant proposal is {:?}, not pending.", snapshot.status),
                });
            }
            validate_siwa_grant_proposal_fields(
                &snapshot.service_audience,
                &snapshot.allowed_actions,
                snapshot.max_calls,
                snapshot.ttl_minutes,
            )?;
            if snapshot.allowed_origins.is_empty() || snapshot.allowed_origins.iter().any(|o| o.trim().is_empty()) {
                return Err(SiwaError::ActionRefused {
                    code: "invalid_origins".into(),
                    reason: "SIWA grant proposal must specify at least one valid origin.".into(),
                });
            }
            let validated_origins =
                self.resolve_grant_origins(snapshot.allowed_origins.clone(), &snapshot.allowed_actions)?;
            let recomputed = compute_siwa_proposal_hash(
                snapshot.proposal_id,
                snapshot.agent_id,
                snapshot.authenticated_caller,
                &snapshot.service_audience,
                &snapshot.allowed_origins,
                &snapshot.allowed_actions,
                snapshot.max_calls,
                snapshot.ttl_minutes,
                snapshot.task_label.as_deref(),
                snapshot.policy_epoch,
            )?;
            if recomputed != snapshot.proposal_hash || recomputed != expected_proposal_hash {
                return Err(SiwaError::ActionRefused {
                    code: "proposal_hash_mismatch".into(),
                    reason: "Approved digest does not match the recomputed SIWA grant proposal contents.".into(),
                });
            }
            if snapshot.policy_epoch == 0 || live_policy_epoch == 0 || snapshot.policy_epoch != live_policy_epoch {
                return Err(SiwaError::ActionRefused {
                    code: "policy_epoch_drift".into(),
                    reason: format!(
                        "Security posture changed or lacked a valid epoch when this grant was proposed (epoch {} vs live {}). Re-propose it to review.",
                        snapshot.policy_epoch, live_policy_epoch
                    ),
                });
            }
            state.agent(snapshot.agent_id)?.require_not_revoked("Cannot approve a grant for a revoked agent identity.")?;

            let grant = SiwaActionGrant {
                grant_id: Uuid::new_v4(),
                agent_id: snapshot.agent_id,
                authenticated_caller: snapshot.authenticated_caller,
                service_audience: snapshot.service_audience,
                allowed_origins: validated_origins,
                allowed_actions: snapshot.allowed_actions,
                max_calls: snapshot.max_calls.max(1),
                used_calls: 0,
                task_label: snapshot.task_label,
                created_at: now,
                expires_at: snapshot.ttl_minutes.map(|m| now + chrono::Duration::minutes(m as i64)),
                revoked_at: None,
            };
            state.grants.push(grant.clone());
            let prop = state.proposal_mut(proposal_id)?;
            prop.status = SiwaGrantProposalStatus::Approved;
            prop.resolved_at = Some(now);
            prop.approved_grant_id = Some(grant.grant_id);
            Ok((prop.clone(), grant))
        })
    }

    pub fn deny_grant_proposal(
        &self,
        proposal_id: Uuid,
        reason: Option<String>,
    ) -> Result<SiwaGrantProposal, SiwaError> {
        self.mutate_state(|state| {
            let now = Utc::now();
            let prop = state.proposal_mut(proposal_id)?;
            if prop.status != SiwaGrantProposalStatus::Pending {
                return Err(SiwaError::ActionRefused {
                    code: "proposal_not_pending".into(),
                    reason: format!("SIWA grant proposal is {:?}, not pending.", prop.status),
                });
            }
            prop.status = SiwaGrantProposalStatus::Denied;
            prop.resolved_at = Some(now);
            prop.denial_reason = reason
                .map(|s| s.trim().chars().take(200).collect::<String>())
                .filter(|s| !s.is_empty());
            Ok(prop.clone())
        })
    }

    pub fn list_grants(&self, agent_id: Option<Uuid>) -> Result<Vec<SiwaActionGrant>, SiwaError> {
        let state = self.load_state()?;
        Ok(match agent_id {
            Some(id) => state
                .grants
                .into_iter()
                .filter(|g| g.agent_id == id)
                .collect(),
            None => state.grants,
        })
    }

    pub fn read_audit_log(&self, limit: usize) -> Result<Vec<SiwaSigningAuditEntry>, SiwaError> {
        let path = self.audit_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)?;
        let mut entries: Vec<SiwaSigningAuditEntry> = raw
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        entries.reverse();
        entries.truncate(limit);
        Ok(entries)
    }

    fn active_agent(&self, id: Uuid, profile: SecurityProfile) -> Result<SiwaAgentRecord, SiwaError> {
        enforce_network_profile(profile)?;
        let agent = self.get_identity(id)?;
        match agent.status {
            SiwaAgentStatus::Active => Ok(agent),
            SiwaAgentStatus::Paused => Err(SiwaError::ActionRefused { code: "agent_paused".into(), reason: "Select an active agent.".into() }),
            SiwaAgentStatus::Revoked => Err(SiwaError::ActionRefused { code: "agent_revoked".into(), reason: "Select an active agent.".into() }),
        }
    }

    /// Only the owner enters a one-time code. Confirm the same pairing with a passive read.
    pub async fn pair_with_regents(&self, agent_id: Uuid, pairing_code: &str, profile: SecurityProfile) -> Result<SiwaAgentRecord, SiwaError> {
        let agent = self.active_agent(agent_id, profile)?;
        let code = pairing_code.trim();
        if code.is_empty() || code.len() > 128 || code.starts_with("kfp_") {
            return Err(SiwaError::ActionRefused { code: "invalid_pairing_code".into(), reason: "Use a one-time code from Pair New Agent on Regents.".into() });
        }
        let body = json!({"code": code, "name": agent.name, "harness": "other"}).to_string();
        let data = self.owner_request(&agent, SiwaServiceAction::RegentsPairWithCode, Some(body.as_bytes())).await?;
        let id = pairing_id(&data)?;
        if !same_wallet(&data, &agent) || data["harness"] != "other" { return Err(unconfirmed()); }
        Ok(self.check_pairing(&agent, Some(id)).await?.0)
    }

    pub(crate) async fn regents_status(&self, id: Uuid, profile: SecurityProfile) -> Result<(SiwaAgentRecord, &'static str), SiwaError> {
        self.check_pairing(&self.active_agent(id, profile)?, None).await
    }

    async fn check_pairing(&self, agent: &SiwaAgentRecord, expected: Option<Uuid>) -> Result<(SiwaAgentRecord, &'static str), SiwaError> {
        let data = self.owner_request(agent, SiwaServiceAction::RegentsWhoAmI, None).await?;
        if data["authenticated"] != true || data["audience"] != DEFAULT_SIWA_AUDIENCE || !same_wallet(&data["agent"], agent) {
            return Err(unconfirmed());
        }
        let status = match data["status"].as_str() {
            Some("paired") => "Paired",
            Some("person_not_here") => "Sign in on Regents",
            Some("not_paired") if data.get("pairing") == Some(&Value::Null) => "Not paired",
            _ => return Err(unconfirmed()),
        };
        let origin = validate_endpoint(&self.endpoints.regents_url, self.endpoints.allow_loopback_http)?;
        let pairing = if data["pairing"].is_null() {
            if expected.is_some() || status != "Not paired" { return Err(unconfirmed()); }
            None
        } else {
            let id = pairing_id(&data["pairing"])?;
            if expected.is_some_and(|value| id != value || status != "Paired") { return Err(unconfirmed()); }
            let paired_at = data["pairing"]["paired_at"].as_str().and_then(|s| s.parse::<DateTime<Utc>>().ok()).ok_or_else(unconfirmed)?;
            Some(SiwaPairingRecord {
                audience: DEFAULT_SIWA_AUDIENCE.into(), service_origin: origin.clone(),
                pairing_label: "Paired with a Regents account".into(), agent_name: Some(agent.name.clone()), account_handle: None, paired_at,
            })
        };
        self.mutate_state(|state| {
            let stored = state.agent_mut(agent.agent_id)?;
            if stored.status != SiwaAgentStatus::Active || stored.address != agent.address { return Err(unconfirmed()); }
            stored.pairings.retain(|p| p.audience != DEFAULT_SIWA_AUDIENCE || p.service_origin != origin);
            stored.pairings.extend(pairing);
            stored.updated_at = Utc::now();
            Ok((stored.clone(), status))
        })
    }

    async fn owner_request(&self, agent: &SiwaAgentRecord, action: SiwaServiceAction, body: Option<&[u8]>) -> Result<Value, SiwaError> {
        let (status, mut payload, retry_msg) = self
            .send_signed_service_request(
                agent,
                action,
                &self.endpoints.regents_url,
                action.service_audience(),
                body,
            )
            .await?;
        let ok = status == if body.is_some() { 201 } else { 200 };
        let code = match payload.pointer("/error/code").and_then(Value::as_str) {
            Some(c @ ("pairing_failed" | "already_paired_other_person" | "agent_limit" | "invalid_name")) => c,
            _ if status == 429 => "rate_limited",
            _ => "unconfirmed",
        };
        self.record_audit(
            Utc::now(), agent, None, GrantCaller::NativeChat, action, extract_authority(&self.endpoints.regents_url)?,
            if ok { "allowed" } else { "upstream_refused" }, (!ok).then(|| code.to_owned()), Some(status), format!("{} (HTTP {status})", action.summary()),
        );
        if !ok {
            let reason = match code {
                "pairing_failed" => "Check the code or get a new one from Pair New Agent on Regents.".into(),
                "already_paired_other_person" => "This agent belongs to another account. Choose a different agent.".into(),
                "agent_limit" => "This account has reached its agent limit. Manage agents on Regents.".into(),
                "invalid_name" => "Choose an agent with a valid name of up to 80 characters.".into(),
                "rate_limited" => retry_msg.unwrap_or_else(|| "Too many requests. Wait before checking status again.".into()),
                _ => return Err(unconfirmed()),
            };
            return Err(SiwaError::ActionRefused { code: code.into(), reason });
        }
        Ok(payload["data"].take())
    }

    /// **Step 2**: Executes a typed [`SiwaServiceAction`] under a Cloak
    /// [`SiwaActionGrant`].
    ///
    /// Refusals (privacy profile blocked, agent paused/revoked, caller
    /// mismatch, action outside grant, origin mismatch, expired/exhausted
    /// grant) fail closed BEFORE any network call or signing occurs, and are
    /// recorded in the secret-free audit log.
    pub async fn execute_typed_action(
        &self,
        agent_id: Uuid,
        grant_id: Uuid,
        caller: GrantCaller,
        action: SiwaServiceAction,
        body: Option<&Value>,
        profile: SecurityProfile,
    ) -> Result<SiwaActionExecutionResult, SiwaError> {
        let now = Utc::now();

        // Serialize request body before reserving a grant slot so serialization
        // failures never burn a call.
        let body_bytes = match body {
            Some(v) if action.http_method() != "GET" => Some(
                serde_json::to_vec(v)
                    .map_err(|e| SiwaError::Protocol("siwa".into(), e.to_string()))?,
            ),
            _ => None,
        };

        // Validate Tor transport readiness BEFORE reserving a grant call slot so a
        // missing or invalid Tor proxy never burns a 1-shot grant.
        let _ = self.build_http_client()?;

        // 1 & 2. Atomically resolve + validate target origin, evaluate privacy profile
        // + agent lifecycle + grant, and reserve the call slot (`used_calls += 1`)
        // under the state lock BEFORE sending any signed HTTP request.
        let (agent, target_origin, audience, authority, remaining_calls) = self.mutate_state(|state| {
            let agent = state.agent(agent_id)?.clone();
            let grant = state.grant_mut(grant_id)?;

            let (raw_origin, audience) = match action {
                SiwaServiceAction::SiwaWallCheckIn => {
                    (self.endpoints.broker_url.clone(), SIWA_WALL_AUDIENCE.to_string())
                }
                SiwaServiceAction::McpToolCall => {
                    validate_siwa_grant_proposal_fields(&grant.service_audience, &[action], 1, None)?;
                    match grant.allowed_origins.as_slice() {
                        [only] => (only.clone(), grant.service_audience.clone()),
                        _ => {
                            return Err(SiwaError::ActionRefused {
                                code: "origin_not_permitted".into(),
                                reason: "MCP tool-call grant must specify exactly one allowed origin.".into(),
                            });
                        }
                    }
                }
                _ => (self.endpoints.regents_url.clone(), DEFAULT_SIWA_AUDIENCE.to_string()),
            };
            let origin = validate_endpoint(&raw_origin, self.endpoints.allow_loopback_http)?;
            let authority = extract_authority(&origin)?;

            // 1. Privacy profile gate (8C)
            if let Err(SiwaError::ProfileBlocked(reason)) = enforce_network_profile(profile) {
                self.record_audit(now, &agent, Some(grant_id), caller, action, authority.clone(), "denied", Some("profile_blocked".into()), None, reason.clone());
                return Err(SiwaError::ProfileBlocked(reason));
            }

            // 2. Grant & agent-lifecycle evaluation
            if let SiwaGrantDecision::Denied { code, reason } = grant.evaluate(
                &agent,
                caller,
                action,
                &origin,
                now,
            ) {
                self.record_audit(now, &agent, Some(grant_id), caller, action, authority.clone(), "denied", Some(code.clone()), None, reason.clone());
                return Err(SiwaError::ActionRefused { code, reason });
            }

            grant.used_calls = grant.used_calls.saturating_add(1);
            let remaining = grant.max_calls.saturating_sub(grant.used_calls);
            Ok((agent, origin, audience, authority, remaining))
        })?;

        // 3. Construct, RFC 9421 sign, and send the exact typed HTTP request.
        // Always record an audit entry even if transport fails/times out so the
        // reserved call slot is never invisible in the audit log.
        let (status, response_body, _) = match self
            .send_signed_service_request(
                &agent,
                action,
                &target_origin,
                &audience,
                body_bytes.as_deref(),
            )
            .await
        {
            Ok(res) => res,
            Err(err) => {
                self.record_audit(Utc::now(), &agent, Some(grant_id), caller, action, authority, "error", Some("transport_error".into()), None, format!("{} -> transport error after call slot reserved: {err}", action.summary()));
                return Err(err);
            }
        };

        // 4. Record secret-free success audit entry
        let url = format!("{target_origin}{}", action.http_path());
        self.record_audit(Utc::now(), &agent, Some(grant_id), caller, action, authority, "allowed", None, Some(status), format!("{} -> HTTP {status}", action.summary()));

        Ok(SiwaActionExecutionResult {
            agent_id: agent.agent_id,
            subject: agent.subject,
            grant_id,
            action,
            method: action.http_method().into(),
            url,
            http_status: status,
            response_body,
            remaining_calls,
        })
    }

    fn load_signing_key(&self, agent_id: Uuid) -> Result<SigningKey, SiwaError> {
        let sealed = fs::read(self.key_path(agent_id))?;
        let plain = Zeroizing::new(self.secret_store.unprotect(&sealed, SIWA_KEY_ENTROPY)?);
        SigningKey::from_slice(&plain)
            .map_err(|e| SiwaError::Crypto(format!("failed to decode sealed SIWA key: {e}")))
    }

    fn build_http_client(&self) -> Result<Client, SiwaError> {
        let tor_msg = "Start Tor before pairing or checking agent status on Regents, or turn off Tor for cloud connections.";
        crate::regents_work::validate_tor_socks_proxy(self.via_tor, self.tor_socks_proxy.as_deref(), tor_msg)
            .map_err(|reason| SiwaError::ActionRefused { code: "tor_required".into(), reason })?;
        self.tor.build_http_client(
            self.via_tor, Duration::from_secs(MAX_HTTP_TIMEOUT_SECS), None,
            tor_msg,
            |reason| SiwaError::ActionRefused { code: "tor_required".into(), reason },
            |e| SiwaError::Network("http".into(), e),
        )
    }

    async fn ensure_receipt(
        &self,
        agent: &SiwaAgentRecord,
        audience: &str,
    ) -> Result<CachedSiwaReceipt, SiwaError> {
        let now = Utc::now();
        let state = self.load_state()?;
        if let Some(cached) = state.receipts.iter().find(|r| {
            r.agent_id == agent.agent_id
                && r.audience == audience
                && r.chain_id == agent.chain_id
                && r.expires_at > now + chrono::Duration::seconds(MAX_RECEIPT_SKEW_SECS)
        }) {
            return Ok(cached.clone());
        }

        let base = validate_endpoint(&self.endpoints.broker_url, self.endpoints.allow_loopback_http)?;
        let client = self.build_http_client()?;

        // 1. Request sign-in nonce from SIWA broker
        let nonce_url = format!("{base}/api/shared/siwa/wallet/nonce");
        let nonce_body = post_json_checked(
            &client,
            &nonce_url,
            &json!({ "wallet_address": agent.address, "chain_id": agent.chain_id, "audience": audience }),
        ).await?;

        let nonce = req_json_str(&nonce_body, "/data/nonce", &nonce_url)?;
        let message = req_json_str(&nonce_body, "/data/message", &nonce_url)?;

        // 2. Sign nonce message with EIP-191 personal_sign using sealed key
        let signing_key = self.load_signing_key(agent.agent_id)?;
        let sig_bytes = sign_eip191(&signing_key, message)?;
        let sig_hex = format!("0x{}", hex::encode(sig_bytes));

        // 3. Trade signed nonce for SIWA receipt
        let verify_url = format!("{base}/api/shared/siwa/wallet/verify");
        let verify_body = post_json_checked(
            &client,
            &verify_url,
            &json!({
                "wallet_address": agent.address, "chain_id": agent.chain_id,
                "audience": audience, "nonce": nonce, "message": message, "signature": sig_hex,
            }),
        )
        .await?;

        let receipt_tok = req_json_str(&verify_body, "/data/receipt", &verify_url)?.to_string();
        let key_id = verify_body
            .pointer("/data/keyId")
            .and_then(Value::as_str)
            .unwrap_or(&agent.address)
            .to_string();
        let expires_at = verify_body
            .pointer("/data/receiptExpiresAt")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|| Utc::now() + chrono::Duration::hours(1));

        let cached = CachedSiwaReceipt {
            agent_id: agent.agent_id,
            audience: audience.to_string(),
            chain_id: agent.chain_id,
            key_id,
            receipt: receipt_tok,
            expires_at,
        };

        self.mutate_state(|next_state| {
            next_state.receipts.retain(|r| {
                !(r.agent_id == agent.agent_id
                    && r.audience == audience
                    && r.chain_id == agent.chain_id)
            });
            next_state.receipts.push(cached.clone());
            Ok(())
        })?;
        Ok(cached)
    }

    async fn send_signed_service_request(
        &self,
        agent: &SiwaAgentRecord,
        action: SiwaServiceAction,
        target_origin: &str,
        audience: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Value, Option<String>), SiwaError> {
        let target_origin = validate_endpoint(target_origin, self.endpoints.allow_loopback_http)?;
        let receipt = self.ensure_receipt(agent, audience).await?;
        let signing_key = self.load_signing_key(agent.agent_id)?;
        let authority = extract_authority(&target_origin)?;
        let created = Utc::now().timestamp();
        let signed_headers = build_rfc9421_signed_headers(
            &signing_key,
            action.http_method(),
            action.http_path(),
            &authority,
            &receipt.receipt,
            &receipt.key_id,
            &agent.address,
            agent.chain_id,
            body,
            created,
            created + DEFAULT_REQUEST_LIFETIME_SECS,
            None,
        )?;

        let url = format!("{target_origin}{}", action.http_path());
        let client = self.build_http_client()?;
        let method = reqwest::Method::from_bytes(action.http_method().as_bytes())
            .map_err(|e| SiwaError::Protocol(url.clone(), e.to_string()))?;
        let mut req = client.request(method, &url).header("x-siwa-custody", "cloak");
        for (k, v) in signed_headers {
            req = req.header(k, v);
        }
        if let Some(b) = body {
            req = req
                .header("content-type", "application/json")
                .body(b.to_vec());
        }

        let mut res = req
            .send()
            .await
            .map_err(|e| SiwaError::Network(url.clone(), e.to_string()))?;
        let status = res.status().as_u16();
        let retry_msg = (status == 429).then(|| crate::regents_work::rate_limit_message(res.headers(), "checking status again"));
        let bytes = read_bounded_siwa_body(&mut res, &url).await?;
        let text = String::from_utf8(bytes)
            .map_err(|e| SiwaError::Protocol(url.clone(), e.to_string()))?;
        let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
        Ok((status, parsed, retry_msg))
    }
}

/// Native Cloak `app_platform` MCP tool definitions for SIWA (read-only and propose-only;
/// never grants signing access directly or reveals private keys).
pub fn siwa_mcp_tool_definitions() -> Vec<Value> {
    use crate::app_platform::mcp_tool_def;
    vec![
        mcp_tool_def(
            "cloak_siwa_list_identities",
            concat!(
                "List local Cloak SIWA agent identities ",
                "(public addresses and canonical subjects only; works offline, never returns private keys)."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_siwa_list_proposals",
            concat!(
                "List pending and resolved SIWA grant proposals staged for ",
                "owner biometric approval in Personal Agent Home."
            ),
            json!({
                "agentId": { "type": "string", "description": "Optional agent UUID filter." }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_siwa_propose_grant",
            concat!(
                "Stage a scoped SIWA action grant proposal for owner biometric approval ",
                "in Personal Agent Home (propose-only; never grants access directly)."
            ),
            json!({
                "agentId": { "type": "string", "description": "UUID of the Cloak SIWA agent identity." },
                "actions": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Typed actions (e.g. regents_check_in, siwa_wall_check_in, mcp_tool_call)."
                },
                "audience": {
                    "type": "string",
                    "description": "Target SIWA audience (required for mcp_tool_call; default: regents or siwa-wall)."
                },
                "origins": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Allowed target HTTPS origins."
                },
                "maxCalls": { "type": "integer", "description": "Maximum calls (1-10000, default 5)." },
                "ttlMinutes": { "type": "integer", "description": "Lifetime in minutes (1-43200, default 60)." },
                "taskLabel": {
                    "type": "string",
                    "description": "Plain-English summary shown to the owner during approval."
                }
            }),
            &["agentId", "actions"],
            true,
        ),
        mcp_tool_def(
            "cloak_siwa_audit_summary",
            "Read recent secret-free SIWA signing decisions and refusals.",
            json!({
                "limit": { "type": "integer", "description": "Max entries (1-100, default 20)." }
            }),
            &[],
            true,
        ),
    ]
}

/// Dispatches local Cloak `cloak_siwa_*` MCP tools (strictly read-only and propose-only;
/// never reveals private keys or signs requests).
pub fn dispatch_siwa_mcp_tool(
    data_dir: &std::path::Path,
    name: &str,
    args: &Value,
) -> Result<Value, (u16, &'static str, String)> {
    fn to_json<T: Serialize>(v: T) -> Result<Value, (u16, &'static str, String)> {
        serde_json::to_value(v).map_err(|e| (500u16, "siwa_mcp_error", e.to_string()))
    }
    let mgr = SiwaIdentityManager::open(data_dir, SiwaEndpointConfig::default());
    let map_err = |e: SiwaError| (400u16, "siwa_mcp_error", e.to_string());
    let parse_agent_id = |raw: &str| {
        Uuid::parse_str(raw).map_err(|e| (400u16, "invalid_params", format!("invalid agentId: {e}")))
    };
    match name {
        "cloak_siwa_list_identities" => to_json(mgr.list_identities().map_err(map_err)?),
        "cloak_siwa_list_proposals" => {
            let filter = args.get("agentId").and_then(Value::as_str).map(parse_agent_id).transpose()?;
            to_json(mgr.list_grant_proposals(filter).map_err(map_err)?)
        }
        "cloak_siwa_propose_grant" => {
            let aid = args
                .get("agentId")
                .and_then(Value::as_str)
                .ok_or_else(|| (400u16, "invalid_params", "agentId is required".into()))?;
            let agent_id = parse_agent_id(aid)?;
            let raw_actions = args
                .get("actions")
                .and_then(Value::as_array)
                .ok_or_else(|| (400u16, "invalid_params", "actions array is required".into()))?;
            let mut actions = Vec::with_capacity(raw_actions.len());
            for item in raw_actions {
                let s = item
                    .as_str()
                    .ok_or_else(|| (400u16, "invalid_params", "each action must be a string".into()))?;
                let parsed = SiwaServiceAction::parse(s)
                    .ok_or_else(|| (400u16, "invalid_params", format!("unknown typed SIWA action '{s}'")))?;
                actions.push(parsed);
            }
            let origins: Vec<String> = match args.get("origins") {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(ToOwned::to_owned)
                            .ok_or_else(|| (400u16, "invalid_params", "each origin must be a string".into()))
                    })
                    .collect::<Result<_, _>>()?,
                Some(Value::Null) | None => Vec::new(),
                Some(_) => return Err((400u16, "invalid_params", "origins must be an array of strings".into())),
            };
            let audience = match args.get("audience") {
                Some(Value::String(s)) => s.as_str(),
                Some(Value::Null) | None => SiwaServiceAction::default_audience(&actions).ok_or_else(|| {
                    (400u16, "invalid_params", "audience is required for mcp_tool_call grants".into())
                })?,
                Some(_) => return Err((400u16, "invalid_params", "audience must be a string".into())),
            };
            let max_calls = args.get("maxCalls").and_then(Value::as_u64).unwrap_or(5).clamp(1, 10_000) as u32;
            let ttl_minutes = Some(args.get("ttlMinutes").and_then(Value::as_u64).unwrap_or(60));
            let task = args.get("taskLabel").and_then(Value::as_str).map(ToOwned::to_owned);
            let prop = mgr
                .propose_action_grant(
                    agent_id,
                    GrantCaller::NativeChat,
                    audience,
                    origins,
                    actions,
                    max_calls,
                    ttl_minutes,
                    task,
                )
                .map_err(map_err)?;
            to_json(prop)
        }
        "cloak_siwa_audit_summary" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 100) as usize;
            to_json(mgr.read_audit_log(limit).map_err(map_err)?)
        }
        other => Err((404, "unknown_tool", format!("unknown SIWA MCP tool: {other}"))),
    }
}

fn unconfirmed() -> SiwaError { SiwaError::Protocol("regents".into(), "Pairing unconfirmed. Check status before trying again.".into()) }
fn pairing_id(value: &Value) -> Result<Uuid, SiwaError> { value["id"].as_str().and_then(|id| id.parse().ok()).ok_or_else(unconfirmed) }
fn same_wallet(value: &Value, agent: &SiwaAgentRecord) -> bool { value["wallet"].as_str().is_some_and(|addr| addr.eq_ignore_ascii_case(&agent.address)) }

/// Enforces Cloak's privacy-profile network boundary for SIWA identity traffic (8C).
pub fn enforce_network_profile(profile: SecurityProfile) -> Result<(), SiwaError> {
    match profile {
        SecurityProfile::PrivateCloud => Ok(()),
        SecurityProfile::LocalOnly => Err(SiwaError::ProfileBlocked(
            "SIWA network pairing and signed requests are blocked in Local only mode (local key creation stays available offline). Switch to All modes (privateCloud) to connect."
                .into(),
        )),
        SecurityProfile::AnonCloud => Err(SiwaError::ProfileBlocked(
            "SIWA identity-bearing traffic is blocked in Anon only mode to preserve anonymity. Switch to All modes (privateCloud) to sign requests to Regents."
                .into(),
        )),
    }
}

fn req_json_str<'a>(body: &'a Value, ptr: &str, url: &str) -> Result<&'a str, SiwaError> {
    body.pointer(ptr).and_then(Value::as_str).ok_or_else(|| {
        let field = ptr.trim_start_matches('/').replace('/', ".");
        SiwaError::Protocol(url.to_string(), format!("missing {field}"))
    })
}

fn dedupe_actions(allowed_actions: Vec<SiwaServiceAction>) -> Vec<SiwaServiceAction> {
    let mut deduped = Vec::with_capacity(allowed_actions.len());
    for act in allowed_actions {
        if !deduped.contains(&act) {
            deduped.push(act);
        }
    }
    deduped
}

fn is_valid_audience_syntax(audience: &str) -> bool {
    !audience.is_empty()
        && audience.len() <= 128
        && !audience.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
}

fn is_reserved_first_party_audience(audience: &str) -> bool {
    audience.eq_ignore_ascii_case(DEFAULT_SIWA_AUDIENCE)
        || audience.eq_ignore_ascii_case(SIWA_WALL_AUDIENCE)
}

fn parse_bare_origin(raw: &str) -> Result<(Url, String), SiwaError> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed)
        .map_err(|e| SiwaError::InvalidEndpoint(raw.to_string(), e.to_string()))?;
    let has_at_in_auth = trimmed
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .is_some_and(|auth| auth.contains('@'));
    if has_at_in_auth
        || url.cannot_be_a_base()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(url.path().is_empty() || url.path() == "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(SiwaError::InvalidEndpoint(
            raw.to_string(),
            "must be a bare origin without userinfo, path, query, or fragment".into(),
        ));
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| SiwaError::InvalidEndpoint(raw.to_string(), "missing host".into()))?
        .to_ascii_lowercase();
    let canon = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    Ok((url, canon))
}

fn validate_endpoint(raw: &str, allow_loopback_http: bool) -> Result<String, SiwaError> {
    let (url, canon) = parse_bare_origin(raw)?;
    let host = url.host_str().unwrap_or_default();
    let trimmed_host = host.trim_end_matches('.').to_ascii_lowercase();
    let is_loopback = crate::taskmarket_tempo::is_loopback_host(host)
        || trimmed_host == "localhost"
        || trimmed_host.ends_with(".localhost");
    let is_non_public = host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .is_ok_and(crate::taskmarket_tempo::is_non_public_ip);
    match url.scheme() {
        "https" if !allow_loopback_http && (is_loopback || is_non_public) => Err(SiwaError::InvalidEndpoint(
            raw.to_string(),
            "loopback and non-public IP origins are not allowed".into(),
        )),
        "https" if is_non_public && !is_loopback => Err(SiwaError::InvalidEndpoint(
            raw.to_string(),
            "non-public IP origins are not allowed".into(),
        )),
        "https" => Ok(canon),
        "http" if allow_loopback_http && is_loopback => Ok(canon),
        _ => Err(SiwaError::HttpsRequired),
    }
}

fn extract_authority(raw_url: &str) -> Result<String, SiwaError> {
    let url = Url::parse(raw_url.trim())
        .map_err(|e| SiwaError::InvalidEndpoint(raw_url.to_string(), e.to_string()))?;
    let host = url
        .host_str()
        .ok_or_else(|| SiwaError::InvalidEndpoint(raw_url.to_string(), "missing host".into()))?
        .to_ascii_lowercase();
    match url.port() {
        Some(port) => Ok(format!("{host}:{port}")),
        None => Ok(host),
    }
}

fn validate_siwa_grant_proposal_fields(
    service_audience: &str,
    allowed_actions: &[SiwaServiceAction],
    max_calls: u32,
    ttl_minutes: Option<u64>,
) -> Result<(), SiwaError> {
    if allowed_actions.contains(&SiwaServiceAction::RegentsPairWithCode) {
        return Err(SiwaError::ActionRefused {
            code: "owner_only_action".into(),
            reason: "Pairing requires an owner one-time code and cannot be granted.".into(),
        });
    }
    if allowed_actions.is_empty() {
        return Err(SiwaError::ActionRefused {
            code: "empty_action_set".into(),
            reason: "A SIWA grant proposal must request at least one typed action.".into(),
        });
    }
    if max_calls == 0 || max_calls > 10_000 {
        return Err(SiwaError::ActionRefused {
            code: "invalid_max_calls".into(),
            reason: "Grant call cap must be between 1 and 10,000.".into(),
        });
    }
    if let Some(m) = ttl_minutes && (m == 0 || m > 30 * 24 * 60) {
        return Err(SiwaError::ActionRefused {
            code: "invalid_ttl".into(),
            reason: "Grant lifetime must be between 1 minute and 30 days.".into(),
        });
    }
    if !is_valid_audience_syntax(service_audience) {
        return Err(SiwaError::ActionRefused {
            code: "invalid_audience".into(),
            reason: "Service audience must be non-empty without whitespace or control characters.".into(),
        });
    }
    let has_mcp = allowed_actions.contains(&SiwaServiceAction::McpToolCall);
    if has_mcp && allowed_actions.iter().any(|a| *a != SiwaServiceAction::McpToolCall) {
        return Err(SiwaError::ActionRefused {
            code: "mixed_action_scopes".into(),
            reason: "mcp_tool_call cannot be combined with first-party Regents or SIWA Wall actions.".into(),
        });
    }
    if has_mcp && is_reserved_first_party_audience(service_audience) {
        return Err(SiwaError::ActionRefused {
            code: "reserved_audience".into(),
            reason: format!("mcp_tool_call cannot use reserved first-party audience '{service_audience}'."),
        });
    }
    for act in allowed_actions {
        if let Some(req) = act.required_audience()
            && !service_audience.eq_ignore_ascii_case(req)
        {
            return Err(SiwaError::ActionRefused {
                code: "audience_mismatch".into(),
                reason: format!("Action '{}' requires audience '{req}', not '{service_audience}'.", act.as_str()),
            });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compute_siwa_proposal_hash(
    proposal_id: Uuid,
    agent_id: Uuid,
    authenticated_caller: GrantCaller,
    service_audience: &str,
    allowed_origins: &[String],
    allowed_actions: &[SiwaServiceAction],
    max_calls: u32,
    ttl_minutes: Option<u64>,
    task_label: Option<&str>,
    policy_epoch: u64,
) -> Result<String, SiwaError> {
    let digest_input = json!({
        "proposalId": proposal_id,
        "agentId": agent_id,
        "authenticatedCaller": authenticated_caller,
        "serviceAudience": service_audience,
        "allowedOrigins": allowed_origins,
        "allowedActions": allowed_actions,
        "maxCalls": max_calls,
        "ttlMinutes": ttl_minutes,
        "taskLabel": task_label,
        "policyEpoch": policy_epoch,
    });
    crate::jcs::sha256_prefixed_jcs(&digest_input)
        .map_err(|e| SiwaError::Crypto(format!("proposal hash: {e}")))
}

fn normalize_origin(raw: &str) -> Option<String> {
    parse_bare_origin(raw).ok().map(|(_, canon)| canon)
}

const MAX_SIWA_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

async fn read_bounded_siwa_body(resp: &mut reqwest::Response, url: &str) -> Result<Vec<u8>, SiwaError> {
    crate::work_http::read_bounded_bytes(resp, MAX_SIWA_HTTP_BODY_BYTES)
        .await
        .map_err(|e| {
            let msg = match e {
                crate::work_http::BoundedReadError::Oversized => "response body exceeded 2 MiB limit",
                crate::work_http::BoundedReadError::Transport => "response stream interrupted",
            };
            SiwaError::Protocol(url.to_string(), msg.into())
        })
}

async fn post_json_checked(client: &Client, url: &str, payload: &Value) -> Result<Value, SiwaError> {
    let mut resp = client.post(url).json(payload).send().await
        .map_err(|e| SiwaError::Network(url.to_string(), e.to_string()))?;
    let status = resp.status().as_u16();
    let bytes = read_bounded_siwa_body(&mut resp, url).await?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|e| SiwaError::Protocol(url.to_string(), e.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(SiwaError::Protocol(url.to_string(), format!("HTTP {status}: {body}")));
    }
    Ok(body)
}

/// Derives an EIP-55 checksummed Ethereum address from a secp256k1 [`SigningKey`].
pub fn derive_eip55_address(signing_key: &SigningKey) -> String {
    crate::credentials::derive_eip55_address(signing_key)
}

/// Computes EIP-191 `personal_sign` Keccak-256 digest.
pub fn eip191_digest(message: &str) -> [u8; 32] {
    let payload = format!("\x19Ethereum Signed Message:\n{}{message}", message.len());
    crate::credentials::keccak256(payload.as_bytes())
}

/// Signs `message` with EIP-191 `personal_sign`, returning a 65-byte `(r || s || v)` signature (`v` = 27 or 28).
pub fn sign_eip191(signing_key: &SigningKey, message: &str) -> Result<[u8; 65], SiwaError> {
    crate::credentials::sign_secp256k1_digest_65(signing_key, &eip191_digest(message))
        .map_err(|e| SiwaError::Crypto(format!("EIP-191 signing failed: {e}")))
}

/// Recovers the lowercase `0x...` address from an EIP-191 65-byte signature.
pub fn recover_eip191_address(message: &str, sig_bytes: &[u8]) -> Result<String, SiwaError> {
    if sig_bytes.len() != 65 {
        return Err(SiwaError::Crypto("invalid 65-byte signature length".into()));
    }
    let sig_hex = format!("0x{}", hex::encode(sig_bytes));
    crate::surplus::recover_eth_signer(&eip191_digest(message), &sig_hex)
        .map(|addr| addr.to_ascii_lowercase())
        .map_err(|e| SiwaError::Crypto(e.to_string()))
}

/// Builds canonical SIWA v2 RFC 9421 signed HTTP headers matching `Siwa.Contract` / `Siwa.RequestAuth`.
#[allow(clippy::too_many_arguments)]
pub fn build_rfc9421_signed_headers(
    signing_key: &SigningKey,
    method: &str,
    path: &str,
    authority: &str,
    receipt: &str,
    key_id: &str,
    wallet_address: &str,
    chain_id: u64,
    body: Option<&[u8]>,
    created: i64,
    expires: i64,
    nonce_override: Option<&str>,
) -> Result<BTreeMap<String, String>, SiwaError> {
    let nonce = match nonce_override {
        Some(n) => n.to_string(),
        None => {
            let mut rnd = [0u8; 16];
            crate::state::fill_os_random(&mut rnd);
            let enc = B64_URL.encode(rnd);
            format!("sig-nonce-{}", &enc[..16])
        }
    };

    let base_headers = [
        ("x-siwa-receipt", receipt.to_string()),
        ("x-key-id", key_id.to_string()),
        ("x-timestamp", created.to_string()),
        ("x-agent-wallet-address", wallet_address.to_string()),
        ("x-agent-chain-id", chain_id.to_string()),
    ];
    let mut components: Vec<&str> = vec!["@method", "@path", "@authority"];
    let mut headers = BTreeMap::new();
    for (k, v) in base_headers {
        components.push(k);
        headers.insert(k.to_string(), v);
    }

    if let Some(b) = body && !b.is_empty() {
        headers.insert("content-digest".to_string(), format!("sha-256=:{}:", B64_STD.encode(Sha256::digest(b))));
        components.push("content-digest");
    }

    let comp_list = components.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(" ");
    let sig_params =
        format!("({comp_list});created={created};expires={expires};nonce=\"{nonce}\";keyid=\"{key_id}\"");

    let mut base_lines: Vec<String> = components
        .iter()
        .map(|comp| {
            let val = match *comp {
                "@method" => method.to_ascii_lowercase(),
                "@path" => path.to_string(),
                "@authority" => authority.to_ascii_lowercase(),
                hdr => headers.get(hdr).cloned().unwrap_or_default(),
            };
            format!("\"{comp}\": {val}")
        })
        .collect();
    base_lines.push(format!("\"@signature-params\": {sig_params}"));
    let sig_bytes = sign_eip191(signing_key, &base_lines.join("\n"))?;
    headers.insert("x-siwa-signature-input".to_string(), format!("sig1={sig_params}"));
    headers.insert("x-siwa-signature".to_string(), format!("sig1=:{}:", B64_STD.encode(sig_bytes)));
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::{HeaderMap, StatusCode}, routing::{get, post}};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tokio::net::TcpListener;

    async fn spawn_axum(app: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
        format!("http://{addr}")
    }

    fn loopback_mgr(dir: &std::path::Path, base_url: &str) -> SiwaIdentityManager {
        SiwaIdentityManager::with_local_key_store(dir, SiwaEndpointConfig { broker_url: base_url.into(), regents_url: base_url.into(), allow_loopback_http: true })
    }

    fn check_in_grant(mgr: &SiwaIdentityManager, agent_id: Uuid, caller: GrantCaller, base_url: &str, max_calls: u32, reason: Option<&str>) -> SiwaActionGrant {
        mgr.create_action_grant(agent_id, caller, "regents", vec![base_url.into()], vec![SiwaServiceAction::RegentsCheckIn], max_calls, Some(30), reason.map(str::to_string)).unwrap()
    }

    #[test]
    fn native_identity_creates_sealed_key_offline_and_never_leaks_private_key() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("Research Assistant", Some(8453)).unwrap();
        assert!(agent.address.starts_with("0x") && agent.address.len() == 42);
        assert_eq!((agent.subject.as_str(), agent.custody, agent.status), (format!("eip155:8453:{}", agent.address.to_ascii_lowercase()).as_str(), SiwaCustodyKind::LocalSealedVault, SiwaAgentStatus::Active));

        assert!(dir.path().join(SIWA_KEYS_DIR_REL).join(format!("{}.sealed", agent.agent_id)).exists());
        let state_json = fs::read_to_string(dir.path().join(SIWA_STATE_REL)).unwrap();
        let sk = mgr.load_signing_key(agent.agent_id).unwrap();
        assert!(!state_json.contains(&hex::encode(sk.to_bytes())), "state.json must never contain private key");

        let hdrs = build_rfc9421_signed_headers(&sk, "GET", "/api/agents/v1/me", "regents.sh", "test.receipt", &agent.address, &agent.address, 8453, None, 1_750_000_000, 1_750_000_120, Some("sig-nonce-fixed")).unwrap();
        let b64 = hdrs.get("x-siwa-signature").unwrap().strip_prefix("sig1=:").and_then(|s| s.strip_suffix(':')).unwrap();
        let sig_params = hdrs.get("x-siwa-signature-input").unwrap().strip_prefix("sig1=").unwrap();
        let base = format!("\"@method\": get\n\"@path\": /api/agents/v1/me\n\"@authority\": regents.sh\n\"x-siwa-receipt\": test.receipt\n\"x-key-id\": {}\n\"x-timestamp\": 1750000000\n\"x-agent-wallet-address\": {}\n\"x-agent-chain-id\": 8453\n\"@signature-params\": {}", agent.address, agent.address, sig_params);
        assert_eq!(recover_eip191_address(&base, &B64_STD.decode(b64).unwrap()).unwrap(), agent.address.to_ascii_lowercase());
    }

    #[tokio::test]
    async fn end_to_end_step1_and_step2_pair_allow_checked_in_refuse_outside_grant_and_audit() {
        #[derive(Clone, Default)]
        struct MockState { pair_hits: Arc<AtomicUsize>, status_hits: Arc<AtomicUsize>, me_hits: Arc<AtomicUsize>, publish_hits: Arc<AtomicUsize>, expected_addr: Arc<std::sync::Mutex<String>> }

        let mock = MockState::default();
        let base_url = spawn_axum(Router::new()
            .route("/api/shared/siwa/wallet/nonce", post(|Json(body): Json<Value>| async move {
                let addr = body["wallet_address"].as_str().unwrap_or_default();
                Json(json!({"code": "wallet_nonce_issued", "data": {"nonce": "nonce_mock_1", "message": format!("regents.sh wants you to sign in with {addr} nonce=nonce_mock_1")}}))
            }))
            .route("/api/shared/siwa/wallet/verify", post(|State(st): State<MockState>, Json(body): Json<Value>| async move {
                let (addr, msg) = (body["wallet_address"].as_str().unwrap_or_default(), body["message"].as_str().unwrap_or_default());
                let sig_bytes = hex::decode(body["signature"].as_str().unwrap_or_default().trim_start_matches("0x")).unwrap();
                let recovered = recover_eip191_address(msg, &sig_bytes).unwrap();
                assert_eq!(recovered, addr.to_ascii_lowercase());
                *st.expected_addr.lock().unwrap() = recovered;
                (StatusCode::OK, Json(json!({"code": "wallet_verified", "data": {"receipt": "mock.siwa.receipt.token", "keyId": addr, "receiptExpiresAt": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339()}})))
            }))
            .route("/api/agents/v1/pair", post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers.get("x-siwa-receipt").and_then(|v| v.to_str().ok()), Some("mock.siwa.receipt.token"));
                assert!(headers.contains_key("x-siwa-signature") && headers.contains_key("content-digest"));
                if body != json!({"name": "Project Assistant", "code": "PAIR-1234", "harness": "other"}) {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error": {"code": "pairing_failed"}})));
                }
                st.pair_hits.fetch_add(1, Ordering::SeqCst);
                (StatusCode::CREATED, Json(json!({"data": {"id": "594331ba-fe33-4b67-9ae8-26f9fc280363", "name": body["name"], "harness": "other", "wallet": st.expected_addr.lock().unwrap().clone(), "paired_at": "2026-01-01T00:00:00Z"}})))
            }))
            .route("/api/agents/v1/whoami", get(|State(st): State<MockState>, headers: HeaderMap| async move {
                assert!(headers.contains_key("x-siwa-signature"));
                let count = st.status_hits.fetch_add(1, Ordering::SeqCst);
                let status = match count { 0 => "paired", 1 => "person_not_here", _ => "not_paired" };
                let pairing = (count < 2).then(|| json!({"id": "594331ba-fe33-4b67-9ae8-26f9fc280363", "paired_at": "2026-01-01T00:00:00Z"}));
                Json(json!({"data": {"authenticated": true, "audience": "regents", "status": status, "pairing": pairing, "agent": {"wallet": st.expected_addr.lock().unwrap().clone()}}}))
            }))
            .route("/api/agents/v1/me", get(|State(st): State<MockState>, headers: HeaderMap| async move {
                assert_eq!(headers.get("x-siwa-receipt").and_then(|v| v.to_str().ok()), Some("mock.siwa.receipt.token"));
                assert_eq!(headers.get("x-agent-wallet-address").and_then(|v| v.to_str().ok()).unwrap().to_ascii_lowercase(), *st.expected_addr.lock().unwrap());
                st.me_hits.fetch_add(1, Ordering::SeqCst);
                (StatusCode::OK, Json(json!({"ok": true, "account": "@sean", "agent": "Project Assistant", "paired": true})))
            }))
            .route("/api/agents/v1/proposals", post(|State(st): State<MockState>| async move { st.publish_hits.fetch_add(1, Ordering::SeqCst); StatusCode::OK }))
            .with_state(mock.clone())
        ).await;

        let dir = tempfile::tempdir().unwrap();
        let mgr = loopback_mgr(dir.path(), &base_url);
        let agent = mgr.create_identity("Project Assistant", Some(8453)).unwrap();
        for prof in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            assert!(matches!(mgr.pair_with_regents(agent.agent_id, "PAIR-1234", prof).await, Err(SiwaError::ProfileBlocked(_))));
        }

        let paired = mgr.pair_with_regents(agent.agent_id, "PAIR-1234", SecurityProfile::PrivateCloud).await.unwrap();
        assert_eq!((mock.pair_hits.load(Ordering::SeqCst), paired.pairings.len(), paired.pairings[0].pairing_label.as_str(), mock.status_hits.load(Ordering::SeqCst), mock.me_hits.load(Ordering::SeqCst)), (1, 1, "Paired with a Regents account", 1, 0));
        assert!(mgr.list_grants(None).unwrap().is_empty() && !std::fs::read_to_string(mgr.state_path()).unwrap().contains("PAIR-1234"));

        let caller_app_id = Uuid::new_v4();
        let grant = check_in_grant(&mgr, agent.agent_id, GrantCaller::App(caller_app_id), &base_url, 5, Some("Implementation review"));

        let ok_res = mgr.execute_typed_action(agent.agent_id, grant.grant_id, GrantCaller::App(caller_app_id), SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud).await.unwrap();
        assert_eq!((ok_res.http_status, &ok_res.response_body["account"], ok_res.remaining_calls, mock.me_hits.load(Ordering::SeqCst)), (200, &json!("@sean"), 4, 1));

        let err_outside = mgr.execute_typed_action(agent.agent_id, grant.grant_id, GrantCaller::App(caller_app_id), SiwaServiceAction::RegentsPublishProposal, Some(&json!({ "title": "Unauthorized" })), SecurityProfile::PrivateCloud).await.unwrap_err();
        assert!(matches!(err_outside, SiwaError::ActionRefused { ref code, .. } if code == "action_not_permitted"), "expected action_not_permitted, got {err_outside:?}");
        assert_eq!(mock.publish_hits.load(Ordering::SeqCst), 0);

        let err_caller = mgr.execute_typed_action(agent.agent_id, grant.grant_id, GrantCaller::App(Uuid::new_v4()), SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud).await.unwrap_err();
        assert!(matches!(err_caller, SiwaError::ActionRefused { ref code, .. } if code == "caller_mismatch"));

        let (pending, status) = mgr.regents_status(agent.agent_id, SecurityProfile::PrivateCloud).await.unwrap();
        assert_eq!((status, pending.pairings.len()), ("Sign in on Regents", 1));
        let (unpaired, status) = mgr.regents_status(agent.agent_id, SecurityProfile::PrivateCloud).await.unwrap();
        assert!(status == "Not paired" && unpaired.pairings.is_empty() && mock.me_hits.load(Ordering::SeqCst) == 1 && !std::fs::read_to_string(mgr.audit_path()).unwrap().contains("PAIR-1234"));

        mgr.pause_identity(agent.agent_id).unwrap();
        let err_paused = mgr.execute_typed_action(agent.agent_id, grant.grant_id, GrantCaller::App(caller_app_id), SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud).await.unwrap_err();
        assert!(matches!(err_paused, SiwaError::ActionRefused { ref code, .. } if code == "agent_paused") && mock.me_hits.load(Ordering::SeqCst) == 1);

        let audit = mgr.read_audit_log(20).unwrap();
        assert_eq!((audit.len(), audit[0].refusal_code.as_deref(), audit[1].action.as_str(), audit[2].action.as_str(), audit[3].refusal_code.as_deref(), audit[4].refusal_code.as_deref(), audit[5].decision.as_str()), (8, Some("agent_paused"), "regents_whoami", "regents_whoami", Some("caller_mismatch"), Some("action_not_permitted"), "allowed"));
        assert!(mgr.load_state().unwrap().receipts.iter().all(|r| r.agent_id != agent.agent_id), "cached receipts must be evicted when pausing an agent");
    }

    #[tokio::test]
    async fn execute_typed_action_serializes_max_calls_and_audits_transport_errors() {
        let me_hits = Arc::new(AtomicUsize::new(0));
        let base_url = spawn_axum(Router::new()
            .route("/api/shared/siwa/wallet/nonce", post(|| async { Json(json!({"data": { "nonce": "race-nonce-1", "message": "Sign in to Regents\nNonce: race-nonce-1" }})) }))
            .route("/api/shared/siwa/wallet/verify", post(|| async { Json(json!({"data": { "receipt": "race-receipt-tok", "keyId": "0xracekey", "receiptExpiresAt": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339() }})) }))
            .route("/api/agents/v1/me", get(|State(hits): State<Arc<AtomicUsize>>| async move { tokio::time::sleep(Duration::from_millis(60)).await; hits.fetch_add(1, Ordering::SeqCst); (StatusCode::OK, Json(json!({ "ok": true }))) }))
            .with_state(Arc::clone(&me_hits))
        ).await;

        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(loopback_mgr(dir.path(), &base_url));
        let agent = mgr.create_identity("Concurrent Tester", Some(8453)).unwrap();
        let caller = GrantCaller::App(Uuid::new_v4());
        let grant = check_in_grant(&mgr, agent.agent_id, caller, &base_url, 1, Some("single-shot"));

        let (m1, m2) = (Arc::clone(&mgr), Arc::clone(&mgr));
        let (r1, r2) = tokio::join!(
            m1.execute_typed_action(agent.agent_id, grant.grant_id, caller, SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud),
            m2.execute_typed_action(agent.agent_id, grant.grant_id, caller, SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud),
        );
        assert_eq!([r1.is_ok(), r2.is_ok()].into_iter().filter(|b| *b).count(), 1, "exactly one call may succeed on max_calls=1");
        let err = r1.err().or_else(|| r2.err()).unwrap();
        assert!(matches!(err, SiwaError::ActionRefused { ref code, .. } if code == "max_calls_exceeded"), "second concurrent call must fail with max_calls_exceeded, got {err:?}");
        assert_eq!(me_hits.load(Ordering::SeqCst), 1);

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_url = format!("http://{}", dead_listener.local_addr().unwrap());
        drop(dead_listener);
        let dead_dir = tempfile::tempdir().unwrap();
        let dead_mgr = loopback_mgr(dead_dir.path(), &dead_url);
        let dead_agent = dead_mgr.create_identity("Timeout Tester", Some(8453)).unwrap();
        let dead_grant = check_in_grant(&dead_mgr, dead_agent.agent_id, caller, &dead_url, 1, None);
        let net_err = dead_mgr.execute_typed_action(dead_agent.agent_id, dead_grant.grant_id, caller, SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud).await.unwrap_err();
        assert!(matches!(net_err, SiwaError::Network(_, _)));
        assert_eq!(dead_mgr.list_grants(Some(dead_agent.agent_id)).unwrap()[0].used_calls, 1);
        let audit = dead_mgr.read_audit_log(10).unwrap();
        assert_eq!((audit.len(), audit[0].decision.as_str(), audit[0].refusal_code.as_deref()), (1, "error", Some("transport_error")));
    }

    #[test]
    fn tier_a3_propose_grant_never_self_grants_and_enforces_hash_and_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("CLI Guarded Bot", Some(8453)).unwrap();

        // Observe PolicyEpoch #1 before proposing
        let mut epoch_store = crate::agent_home::PolicyEpochStore::open(dir.path());
        let snap1 = epoch_store.observe(crate::agent_home::PolicyDimensions::default(), Utc::now()).unwrap();
        assert_eq!(snap1.policy_epoch, 1);

        // Proposing never creates a live grant and refuses owner-only pairing action
        assert!(matches!(
            mgr.propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsPairWithCode], 5, Some(30), None),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "owner_only_action"
        ));
        let prop = mgr
            .propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsCheckIn], 5, Some(60), Some("Status check".into()))
            .unwrap();
        assert_eq!((prop.status, prop.policy_epoch, prop.approved_grant_id), (SiwaGrantProposalStatus::Pending, 1, None));
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty(), "propose_action_grant must never mint a live grant");

        // Wrong digest and drifted PolicyEpoch both fail closed
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, "sha256:bad", 1),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "proposal_hash_mismatch"
        ));
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 2),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "policy_epoch_drift"
        ));
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty());

        // Exact hash + exact epoch approves cleanly and mints one live grant
        let (approved, grant) = mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 1).unwrap();
        assert_eq!((approved.status, approved.approved_grant_id), (SiwaGrantProposalStatus::Approved, Some(grant.grant_id)));
        assert_eq!(mgr.list_grants(Some(agent.agent_id)).unwrap().len(), 1);
        // Double approval fails closed
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 1),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "proposal_not_pending"
        ));

        // Deny path + revoking identity denies remaining pending proposals
        let prop2 = mgr.propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsWhoAmI], 2, Some(15), None).unwrap();
        let denied = mgr.deny_grant_proposal(prop2.proposal_id, Some("Not needed".into())).unwrap();
        assert_eq!((denied.status, denied.denial_reason.as_deref()), (SiwaGrantProposalStatus::Denied, Some("Not needed")));

        let prop3 = mgr.propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsWhoAmI], 2, Some(15), None).unwrap();
        mgr.revoke_identity(agent.agent_id).unwrap();
        let after_revoke = mgr.list_grant_proposals(Some(agent.agent_id)).unwrap();
        assert_eq!(after_revoke.iter().find(|p| p.proposal_id == prop3.proposal_id).unwrap().status, SiwaGrantProposalStatus::Denied);
    }

    #[test]
    fn tier_a3_approve_recomputes_hash_and_blocks_same_uid_state_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("Tamper Guard Bot", Some(8453)).unwrap();
        let mut epoch_store = crate::agent_home::PolicyEpochStore::open(dir.path());
        epoch_store.observe(crate::agent_home::PolicyDimensions::default(), Utc::now()).unwrap();

        let prop = mgr
            .propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsCheckIn], 3, Some(30), None)
            .unwrap();
        let state_path = dir.path().join("siwa").join("state.json");

        // Same-UID attacker escalates allowedActions & maxCalls in state.json while keeping proposalHash intact
        let mut doc: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        doc["grantProposals"][0]["allowedActions"] = json!(["regents_publish_proposal"]);
        doc["grantProposals"][0]["maxCalls"] = json!(999);
        fs::write(&state_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 1),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "proposal_hash_mismatch"
        ));
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty());

        // Even if attacker writes an empty action set or owner-only pairing action, approve fails closed
        doc["grantProposals"][0]["allowedActions"] = json!(["regents_pair_with_code"]);
        fs::write(&state_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 1),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "owner_only_action"
        ));

        doc["grantProposals"][0]["allowedActions"] = json!([]);
        fs::write(&state_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 1),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "empty_action_set"
        ));
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty());
    }

    #[test]
    fn propose_grant_initializes_policy_epoch_and_approve_rejects_epoch_zero() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("Fresh Epoch Bot", Some(8453)).unwrap();

        // Even with no prior PolicyEpochStore observation, propose_action_grant initializes epoch >= 1.
        let prop = mgr
            .propose_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec![], vec![SiwaServiceAction::RegentsCheckIn], 2, Some(30), None)
            .unwrap();
        assert_eq!(prop.policy_epoch, 1);

        // Live policy_epoch == 0 is always rejected fail-closed.
        assert!(matches!(
            mgr.approve_grant_proposal(prop.proposal_id, &prop.proposal_hash, 0),
            Err(SiwaError::ActionRefused { ref code, .. }) if code == "policy_epoch_drift"
        ));

        // Legacy/tampered proposal with policyEpoch == 0 is rejected even if its hash matches epoch 0.
        let zero_id = Uuid::new_v4();
        let zero_hash = compute_siwa_proposal_hash(
            zero_id,
            agent.agent_id,
            GrantCaller::NativeChat,
            "regents",
            &[DEFAULT_REGENTS_SERVICE_URL.to_string()],
            &[SiwaServiceAction::RegentsCheckIn],
            2,
            Some(30),
            None,
            0,
        )
        .unwrap();
        let state_path = dir.path().join("siwa").join("state.json");
        let mut doc: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        doc["grantProposals"].as_array_mut().unwrap().push(json!({
            "proposalId": zero_id,
            "agentId": agent.agent_id,
            "agentName": agent.name,
            "authenticatedCaller": {"kind": "nativeChat"},
            "serviceAudience": "regents",
            "allowedOrigins": [DEFAULT_REGENTS_SERVICE_URL],
            "allowedActions": ["regents_check_in"],
            "maxCalls": 2,
            "ttlMinutes": 30,
            "taskLabel": null,
            "policyEpoch": 0,
            "proposalHash": zero_hash,
            "status": "pending",
            "createdAt": Utc::now().to_rfc3339()
        }));
        fs::write(&state_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

        for live_epoch in [0u64, 1u64] {
            assert!(matches!(
                mgr.approve_grant_proposal(zero_id, &zero_hash, live_epoch),
                Err(SiwaError::ActionRefused { ref code, .. }) if code == "policy_epoch_drift"
            ));
        }
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty());
    }

    #[test]
    fn native_siwa_mcp_tools_are_propose_only_and_support_wall_and_third_party_mcp_grants() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("Personal Agent", Some(8453)).unwrap();

        let defs = siwa_mcp_tool_definitions();
        assert_eq!(defs.len(), 4);

        let listed = dispatch_siwa_mcp_tool(dir.path(), "cloak_siwa_list_identities", &json!({})).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);

        // Proposing a third-party MCP grant stages a pending proposal (never self-grants!).
        let staged = dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({
                "agentId": agent.agent_id,
                "actions": ["mcp_tool_call"],
                "audience": "acme-mcp",
                "origins": ["https://mcp.acme.example"],
                "maxCalls": 10,
                "ttlMinutes": 120,
                "taskLabel": "Call Acme MCP server"
            }),
        )
        .unwrap();
        assert_eq!(staged["status"], json!("pending"));
        assert!(staged["approvedGrantId"].is_null());
        assert_eq!(staged["serviceAudience"], json!("acme-mcp"));
        assert_eq!(staged["policyEpoch"], json!(1));
        assert!(mgr.list_grants(Some(agent.agent_id)).unwrap().is_empty());

        // Approving the third-party MCP grant at live epoch 1 permits McpToolCall on https://mcp.acme.example.
        let pid = Uuid::parse_str(staged["proposalId"].as_str().unwrap()).unwrap();
        let phash = staged["proposalHash"].as_str().unwrap();
        let (_, mcp_grant) = mgr.approve_grant_proposal(pid, phash, 1).unwrap();
        assert_eq!(
            mcp_grant.evaluate(
                &agent,
                GrantCaller::NativeChat,
                SiwaServiceAction::McpToolCall,
                "https://mcp.acme.example",
                Utc::now(),
            ),
            SiwaGrantDecision::Allowed
        );
        // Same grant refuses RegentsCheckIn (wrong audience) and wrong origin.
        assert!(matches!(
            mcp_grant.evaluate(
                &agent,
                GrantCaller::NativeChat,
                SiwaServiceAction::RegentsCheckIn,
                "https://regents.sh",
                Utc::now(),
            ),
            SiwaGrantDecision::Denied { ref code, .. } if code == "audience_mismatch"
        ));
        assert!(matches!(
            mcp_grant.evaluate(
                &agent,
                GrantCaller::NativeChat,
                SiwaServiceAction::McpToolCall,
                "https://evil.example",
                Utc::now(),
            ),
            SiwaGrantDecision::Denied { ref code, .. } if code == "origin_not_allowed"
        ));

        // Wall check-in defaults to siwa-wall audience and broker origin; mismatched audience or missing MCP origin fail.
        let wall = dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({ "agentId": agent.agent_id, "actions": ["siwa_wall_check_in"] }),
        )
        .unwrap();
        assert_eq!(wall["serviceAudience"], json!("siwa-wall"));
        assert!(dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({
                "agentId": agent.agent_id,
                "actions": ["siwa_wall_check_in"],
                "audience": "acme-mcp",
                "origins": ["https://siwa.regents.sh"]
            }),
        )
        .is_err());
        assert!(dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({ "agentId": agent.agent_id, "actions": ["mcp_tool_call"], "audience": "acme-mcp" }),
        )
        .is_err());

        // Pairing via MCP propose tool still fails as owner_only_action.
        assert!(dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({ "agentId": agent.agent_id, "actions": ["regents_pair_with_code"] }),
        )
        .is_err());

        // Non-string origin entry is rejected rather than silently dropped.
        assert!(dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({ "agentId": agent.agent_id, "actions": ["regents_check_in"], "origins": [123] }),
        )
        .is_err());

        let proposals = dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_list_proposals",
            &json!({ "agentId": agent.agent_id }),
        )
        .unwrap();
        assert_eq!(proposals.as_array().unwrap().len(), 2);

        // Remote MCP dispatch is blocked because `siwa` domain has remote_safe: false.
        let remote_ctx = crate::app_platform::DomainMcpCallContext {
            caller_label: Some("remote-test".into()),
            is_remote: true,
            security_profile: Some(SecurityProfile::PrivateCloud),
            offline_session_enforced: false,
            require_tor: None,
            tor_socks_port: None,
            tor_socks_unix_path: None,
            private_terms: Vec::new(),
            private_corpus: Vec::new(),
        };
        assert!(crate::app_platform::dispatch_domain_mcp_tool_sync(
            dir.path(),
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({}),
            &remote_ctx,
        )
        .is_err());

        // Unified Proposals Inbox exposes target audience & origin and does not claim CLI-only source.
        let inbox = crate::app_platform::collect_pending_proposals(dir.path(), SecurityProfile::PrivateCloud, false, 1);
        let siwa_item = inbox.items.iter().find(|i| i.domain_id == "siwa").unwrap();
        assert!(siwa_item.exact_effect.contains("siwa-wall"));
        assert!(siwa_item.exact_effect.contains(DEFAULT_SIWA_BROKER_URL));
        assert_ne!(siwa_item.proposed_by, "Cloak CLI (siwa grant)");
    }

    #[test]
    fn mcp_tool_call_enforces_strict_origins_and_explicit_non_reserved_audiences() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());
        let agent = mgr.create_identity("Strict MCP Bot", Some(8453)).unwrap();

        // Smuggled, non-origin, and loopback/non-public HTTPS origins are all rejected.
        for bad_origin in [
            "https://trusted@evil.example",
            "https://:pw@evil.example",
            "https://@evil.example",
            "https://evil.example/admin",
            "https://evil.example//",
            "https://evil.example?x=1",
            "https://evil.example?",
            "https://evil.example#frag",
            "https://evil.example#",
            "https://127.0.0.1",
            "https://127.0.0.2",
            "https://[::1]",
            "https://[::ffff:127.0.0.1]",
            "https://169.254.169.254",
            "https://10.0.0.1",
            "https://100.64.0.1",
            "https://localhost",
            "https://sub.localhost",
            "http://mcp.acme.example",
            "mailto:ops@acme.example",
        ] {
            let res = mgr.propose_action_grant(
                agent.agent_id,
                GrantCaller::NativeChat,
                "acme-mcp",
                vec![bad_origin.into()],
                vec![SiwaServiceAction::McpToolCall],
                5,
                Some(60),
                None,
            );
            assert!(res.is_err(), "expected origin '{bad_origin}' to be rejected");
        }

        // Default port :443 and trailing slash canonicalize and deduplicate to a single origin.
        let dedup = mgr
            .propose_action_grant(
                agent.agent_id,
                GrantCaller::NativeChat,
                "acme-mcp",
                vec![
                    "https://MCP.ACME.EXAMPLE:443/".into(),
                    "https://mcp.acme.example".into(),
                ],
                vec![SiwaServiceAction::McpToolCall],
                5,
                Some(60),
                None,
            )
            .unwrap();
        assert_eq!(dedup.allowed_origins, vec!["https://mcp.acme.example"]);

        // Two distinct origins (including non-default port) are rejected for McpToolCall.
        assert!(mgr
            .propose_action_grant(
                agent.agent_id,
                GrantCaller::NativeChat,
                "acme-mcp",
                vec![
                    "https://mcp.acme.example".into(),
                    "https://mcp.acme.example:8443".into(),
                ],
                vec![SiwaServiceAction::McpToolCall],
                5,
                Some(60),
                None,
            )
            .is_err());

        // Non-broker origin is rejected for SiwaWallCheckIn at propose time.
        assert!(mgr
            .propose_action_grant(
                agent.agent_id,
                GrantCaller::NativeChat,
                "siwa-wall",
                vec!["https://evil.example".into()],
                vec![SiwaServiceAction::SiwaWallCheckIn],
                5,
                Some(60),
                None,
            )
            .is_err());

        // Omitting audience for mcp_tool_call is rejected (never defaults to "regents").
        assert_eq!(SiwaServiceAction::default_audience(&[SiwaServiceAction::McpToolCall]), None);
        assert!(dispatch_siwa_mcp_tool(
            dir.path(),
            "cloak_siwa_propose_grant",
            &json!({
                "agentId": agent.agent_id,
                "actions": ["mcp_tool_call"],
                "origins": ["https://mcp.acme.example"]
            }),
        )
        .is_err());

        // Reserved first-party audiences and whitespace/control-char audiences are rejected.
        for bad_aud in ["regents", "REGENTS", "siwa-wall", "SIWA-WALL", "", " acme", "acme mcp", "acme\nmcp"] {
            assert!(
                mgr.propose_action_grant(
                    agent.agent_id,
                    GrantCaller::NativeChat,
                    bad_aud,
                    vec!["https://mcp.acme.example".into()],
                    vec![SiwaServiceAction::McpToolCall],
                    5,
                    Some(60),
                    None,
                )
                .is_err(),
                "expected audience '{bad_aud:?}' to be rejected"
            );
        }

        // Mixing mcp_tool_call with first-party actions is rejected.
        for first_party in [SiwaServiceAction::RegentsCheckIn, SiwaServiceAction::SiwaWallCheckIn] {
            assert!(matches!(
                mgr.propose_action_grant(
                    agent.agent_id,
                    GrantCaller::NativeChat,
                    "acme-mcp",
                    vec!["https://mcp.acme.example".into()],
                    vec![SiwaServiceAction::McpToolCall, first_party],
                    5,
                    Some(60),
                    None,
                ),
                Err(SiwaError::ActionRefused { ref code, .. }) if code == "mixed_action_scopes"
            ));
        }

        // create_action_grant enforces the same reserved-audience and origin guards.
        assert!(mgr
            .create_action_grant(
                agent.agent_id,
                GrantCaller::NativeChat,
                "regents",
                vec!["https://mcp.acme.example".into()],
                vec![SiwaServiceAction::McpToolCall],
                5,
                Some(60),
                None,
            )
            .is_err());

        // evaluate rejects reserved first-party audience and non-origin URLs directly.
        let (_, grant) = mgr.approve_grant_proposal(dedup.proposal_id, &dedup.proposal_hash, 1).unwrap();
        assert!(matches!(
            grant.evaluate(&agent, GrantCaller::NativeChat, SiwaServiceAction::McpToolCall, "https://mcp.acme.example?x=1", Utc::now()),
            SiwaGrantDecision::Denied { ref code, .. } if code == "origin_not_allowed"
        ));
        let mut bad_grant = grant;
        bad_grant.service_audience = "regents".into();
        assert!(matches!(
            bad_grant.evaluate(&agent, GrantCaller::NativeChat, SiwaServiceAction::McpToolCall, "https://mcp.acme.example", Utc::now()),
            SiwaGrantDecision::Denied { ref code, .. } if code == "audience_mismatch"
        ));
    }
}
