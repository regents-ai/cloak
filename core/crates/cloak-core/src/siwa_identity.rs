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
use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use rand::RngCore;
use rand::rngs::OsRng;
use reqwest::{Client, Url, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::security_profile::SecurityProfile;
use crate::storage::{
    SecretBacking, SecretStore, StorageError, append_owner_only_line, make_owner_only_dir,
    with_file_lock, write_owner_only_atomically,
};
use crate::task_grant::GrantCaller;

pub const DEFAULT_SIWA_BROKER_URL: &str = "https://siwa.regents.sh";
pub const DEFAULT_REGENTS_SERVICE_URL: &str = "https://regents.sh";
pub const DEFAULT_SIWA_CHAIN_ID: u64 = 8453;
pub const DEFAULT_SIWA_AUDIENCE: &str = "regents";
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
}

impl SiwaServiceAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RegentsCheckIn => "regents_check_in",
            Self::RegentsListAssignments => "regents_list_assignments",
            Self::RegentsPairWithCode => "regents_pair_with_code",
            Self::RegentsPublishProposal => "regents_publish_proposal",
            Self::RegentsSpendFunds => "regents_spend_funds",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "regents_check_in" | "check_in" | "checkin" | "me" => Some(Self::RegentsCheckIn),
            "regents_list_assignments" | "assignments" => Some(Self::RegentsListAssignments),
            "regents_pair_with_code" | "pair" => Some(Self::RegentsPairWithCode),
            "regents_publish_proposal" | "publish_proposal" | "publish" => {
                Some(Self::RegentsPublishProposal)
            }
            "regents_spend_funds" | "spend_funds" | "spend" => Some(Self::RegentsSpendFunds),
            _ => None,
        }
    }

    pub const fn http_method(self) -> &'static str {
        match self {
            Self::RegentsCheckIn | Self::RegentsListAssignments => "GET",
            Self::RegentsPairWithCode
            | Self::RegentsPublishProposal
            | Self::RegentsSpendFunds => "POST",
        }
    }

    pub const fn http_path(self) -> &'static str {
        match self {
            Self::RegentsCheckIn => "/api/agents/v1/me",
            Self::RegentsListAssignments => "/api/agents/v1/assignments",
            Self::RegentsPairWithCode => "/api/agents/v1/pair",
            Self::RegentsPublishProposal => "/api/agents/v1/proposals",
            Self::RegentsSpendFunds => "/api/agents/v1/spend",
        }
    }

    pub const fn service_audience(self) -> &'static str {
        DEFAULT_SIWA_AUDIENCE
    }

    pub const fn is_consequential_write(self) -> bool {
        matches!(self, Self::RegentsPublishProposal | Self::RegentsSpendFunds)
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::RegentsCheckIn => "Read agent check-in and permitted account status on Regents",
            Self::RegentsListAssignments => "List permitted assignments on Regents",
            Self::RegentsPairWithCode => "Pair agent with Regents account using one-time code",
            Self::RegentsPublishProposal => "Publish a proposal on Regents (consequential write)",
            Self::RegentsSpendFunds => "Execute a spend operation on Regents (financial write)",
        }
    }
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

        match agent.status {
            SiwaAgentStatus::Paused => {
                return deny(
                    "agent_paused",
                    "Agent signing is paused on this device; resume the agent before signing.",
                );
            }
            SiwaAgentStatus::Revoked => {
                return deny(
                    "agent_revoked",
                    "Agent identity was permanently revoked on this device.",
                );
            }
            SiwaAgentStatus::Active => {}
        }

        if self.agent_id != agent.agent_id {
            return deny(
                "agent_mismatch",
                "Grant is bound to a different Cloak SIWA agent identity.",
            );
        }
        if self.revoked_at.is_some() {
            return deny("grant_revoked", "SIWA action grant has been revoked.");
        }
        if self.expires_at.is_some_and(|exp| now >= exp) {
            return deny("grant_expired", "SIWA action grant has expired.");
        }
        if self.authenticated_caller != caller {
            return deny(
                "caller_mismatch",
                "Grant is bound to a different authenticated local caller.",
            );
        }
        if !self
            .service_audience
            .eq_ignore_ascii_case(action.service_audience())
        {
            return deny(
                "audience_mismatch",
                "Action's target service audience is outside this grant.",
            );
        }
        let norm_origin = normalize_origin(origin);
        if !self
            .allowed_origins
            .iter()
            .any(|allowed| normalize_origin(allowed) == norm_origin)
        {
            return deny(
                "origin_not_allowed",
                "Target service origin is not in this grant's allowlist.",
            );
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
            return deny(
                "max_calls_exceeded",
                "SIWA action grant call limit has been reached.",
            );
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
    receipts: Vec<CachedSiwaReceipt>,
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
}

impl SiwaIdentityManager {
    pub fn open(data_dir: impl Into<PathBuf>, endpoints: SiwaEndpointConfig) -> Self {
        let data_dir = data_dir.into();
        let secret_store = SecretStore::new(&data_dir);
        Self {
            data_dir,
            secret_store,
            endpoints,
        }
    }

    pub fn with_local_key_store(data_dir: impl Into<PathBuf>, endpoints: SiwaEndpointConfig) -> Self {
        let data_dir = data_dir.into();
        let secret_store = SecretStore::with_local_key_file(&data_dir);
        Self {
            data_dir,
            secret_store,
            endpoints,
        }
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
                "SIWA state file is unreadable (fail-closed): {err}"
            )))
        })
    }

    fn save_state(&self, state: &SiwaPersistedState) -> Result<(), SiwaError> {
        let mut s = state.clone();
        s.version = 1;
        let bytes = serde_json::to_vec_pretty(&s)
            .map_err(|e| SiwaError::Storage(StorageError::Crypto(e.to_string())))?;
        write_owner_only_atomically(&self.state_path(), &bytes)?;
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

        let signing_key = SigningKey::random(&mut OsRng);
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
        self.load_state()?
            .agents
            .into_iter()
            .find(|a| a.agent_id == agent_id)
            .ok_or(SiwaError::AgentNotFound(agent_id))
    }

    /// Pauses local signing for this agent on this device and purges any cached
    /// SIWA receipts for it (does not revoke remote grants).
    pub fn pause_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.mutate_state(|state| {
            let agent = state
                .agents
                .iter_mut()
                .find(|a| a.agent_id == agent_id)
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            if agent.status == SiwaAgentStatus::Revoked {
                return Err(SiwaError::ActionRefused {
                    code: "agent_revoked".into(),
                    reason: "Cannot pause a permanently revoked agent identity.".into(),
                });
            }
            agent.status = SiwaAgentStatus::Paused;
            agent.updated_at = Utc::now();
            let out = agent.clone();
            state.receipts.retain(|r| r.agent_id != agent_id);
            Ok(out)
        })
    }

    pub fn resume_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.mutate_state(|state| {
            let agent = state
                .agents
                .iter_mut()
                .find(|a| a.agent_id == agent_id)
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            if agent.status == SiwaAgentStatus::Revoked {
                return Err(SiwaError::ActionRefused {
                    code: "agent_revoked".into(),
                    reason: "Cannot resume a permanently revoked agent identity.".into(),
                });
            }
            agent.status = SiwaAgentStatus::Active;
            agent.updated_at = Utc::now();
            Ok(agent.clone())
        })
    }

    /// Permanently revokes the local signing key (erases sealed key material,
    /// revokes active local grants, and drops cached receipts).
    pub fn revoke_identity(&self, agent_id: Uuid) -> Result<SiwaAgentRecord, SiwaError> {
        self.mutate_state(|state| {
            let now = Utc::now();
            let agent = state
                .agents
                .iter_mut()
                .find(|a| a.agent_id == agent_id)
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            agent.status = SiwaAgentStatus::Revoked;
            agent.updated_at = now;
            let out = agent.clone();

            for grant in &mut state.grants {
                if grant.agent_id == agent_id && grant.revoked_at.is_none() {
                    grant.revoked_at = Some(now);
                }
            }
            state.receipts.retain(|r| r.agent_id != agent_id);
            let key_path = self.key_path(agent_id);
            if key_path.exists() {
                let _ = fs::remove_file(&key_path);
            }
            Ok(out)
        })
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
        if allowed_actions.is_empty() {
            return Err(SiwaError::ActionRefused {
                code: "empty_action_set".into(),
                reason: "A SIWA action grant must allow at least one typed action.".into(),
            });
        }
        let service_audience = service_audience.into();
        self.mutate_state(|state| {
            let agent = state
                .agents
                .iter()
                .find(|a| a.agent_id == agent_id)
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            if agent.status == SiwaAgentStatus::Revoked {
                return Err(SiwaError::ActionRefused {
                    code: "agent_revoked".into(),
                    reason: "Cannot grant actions to a revoked agent identity.".into(),
                });
            }

            let now = Utc::now();
            let origins = if allowed_origins.is_empty() {
                vec![normalize_origin(&self.endpoints.regents_url)]
            } else {
                allowed_origins
                    .into_iter()
                    .map(|o| normalize_origin(&o))
                    .collect()
            };
            let grant = SiwaActionGrant {
                grant_id: Uuid::new_v4(),
                agent_id,
                authenticated_caller: caller,
                service_audience,
                allowed_origins: origins,
                allowed_actions,
                max_calls: max_calls.max(1),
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

    pub fn revoke_grant(&self, grant_id: Uuid) -> Result<SiwaActionGrant, SiwaError> {
        self.mutate_state(|state| {
            let grant = state
                .grants
                .iter_mut()
                .find(|g| g.grant_id == grant_id)
                .ok_or(SiwaError::GrantNotFound(grant_id))?;
            grant.revoked_at = Some(Utc::now());
            Ok(grant.clone())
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

    /// **Step 1b**: Pairs a local SIWA agent identity with the user's Regents
    /// account using a one-time pairing code (`POST /api/agents/v1/pair`).
    ///
    /// Enforces `SecurityProfile::PrivateCloud` (8C) and active agent status.
    pub async fn pair_with_regents(
        &self,
        agent_id: Uuid,
        pairing_code: &str,
        profile: SecurityProfile,
    ) -> Result<SiwaAgentRecord, SiwaError> {
        enforce_network_profile(profile)?;
        let clean_code = pairing_code.trim();
        if clean_code.is_empty() {
            return Err(SiwaError::ActionRefused {
                code: "invalid_pairing_code".into(),
                reason: "Pairing code cannot be empty.".into(),
            });
        }

        let agent = self.get_identity(agent_id)?;
        if agent.status != SiwaAgentStatus::Active {
            let code = match agent.status {
                SiwaAgentStatus::Paused => "agent_paused",
                SiwaAgentStatus::Revoked => "agent_revoked",
                SiwaAgentStatus::Active => unreachable!(),
            };
            return Err(SiwaError::ActionRefused {
                code: code.into(),
                reason: "Only an active agent identity can be paired.".into(),
            });
        }

        let action = SiwaServiceAction::RegentsPairWithCode;
        let body = serde_json::to_vec(&json!({
            "code": clean_code,
            "name": agent.name,
        }))
        .map_err(|e| SiwaError::Protocol("regents".into(), e.to_string()))?;

        let (status, payload) = self
            .send_signed_service_request(&agent, action, Some(&body))
            .await?;

        let now = Utc::now();
        let authority = extract_authority(&self.endpoints.regents_url)?;
        if !(200..300).contains(&status) {
            self.append_audit(&SiwaSigningAuditEntry {
                entry_id: Uuid::new_v4(),
                recorded_at: now,
                agent_id: agent.agent_id,
                subject: agent.subject.clone(),
                grant_id: None,
                caller: GrantCaller::NativeChat,
                action: action.as_str().into(),
                method: action.http_method().into(),
                path: action.http_path().into(),
                authority,
                decision: "upstream_refused".into(),
                refusal_code: payload
                    .get("code")
                    .or_else(|| payload.pointer("/error/code"))
                    .and_then(Value::as_str)
                    .map(String::from),
                http_status: Some(status),
                summary: format!("Regents rejected pairing with HTTP {status}"),
            });
            return Err(SiwaError::Protocol(
                "regents".into(),
                format!("pairing failed with HTTP {status}: {payload}"),
            ));
        }

        let account_handle = payload
            .pointer("/data/account")
            .or_else(|| payload.pointer("/data/person"))
            .or_else(|| payload.get("account"))
            .and_then(Value::as_str)
            .map(String::from);
        let agent_name = payload
            .pointer("/data/name")
            .or_else(|| payload.get("name"))
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| Some(agent.name.clone()));

        let pairing = SiwaPairingRecord {
            audience: DEFAULT_SIWA_AUDIENCE.into(),
            service_origin: normalize_origin(&self.endpoints.regents_url),
            pairing_label: "Paired with a Regents account".into(),
            agent_name,
            account_handle,
            paired_at: now,
        };

        let updated = self.mutate_state(|state| {
            let stored = state
                .agents
                .iter_mut()
                .find(|a| a.agent_id == agent_id)
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            stored
                .pairings
                .retain(|p| p.audience != pairing.audience || p.service_origin != pairing.service_origin);
            stored.pairings.push(pairing);
            stored.updated_at = now;
            Ok(stored.clone())
        })?;

        self.append_audit(&SiwaSigningAuditEntry {
            entry_id: Uuid::new_v4(),
            recorded_at: now,
            agent_id: updated.agent_id,
            subject: updated.subject.clone(),
            grant_id: None,
            caller: GrantCaller::NativeChat,
            action: action.as_str().into(),
            method: action.http_method().into(),
            path: action.http_path().into(),
            authority,
            decision: "allowed".into(),
            refusal_code: None,
            http_status: Some(status),
            summary: "Paired with a Regents account via one-time code".into(),
        });

        Ok(updated)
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
        let authority = extract_authority(&self.endpoints.regents_url)?;

        // Serialize request body before reserving a grant slot so serialization
        // failures never burn a call.
        let body_bytes = match body {
            Some(v) if action.http_method() != "GET" => Some(
                serde_json::to_vec(v)
                    .map_err(|e| SiwaError::Protocol("regents".into(), e.to_string()))?,
            ),
            _ => None,
        };

        // 1 & 2. Atomically evaluate privacy profile + agent lifecycle + grant
        // and reserve the call slot (`used_calls += 1`) under the state lock
        // BEFORE sending any signed HTTP request. This prevents TOCTOU races
        // across concurrent tasks/processes on `max_calls` grants and ensures
        // a mid-flight network timeout never grants an uncounted retry.
        let (agent, remaining_calls) = self.mutate_state(|state| {
            let agent = state
                .agents
                .iter()
                .find(|a| a.agent_id == agent_id)
                .cloned()
                .ok_or(SiwaError::AgentNotFound(agent_id))?;
            let grant_idx = state
                .grants
                .iter()
                .position(|g| g.grant_id == grant_id)
                .ok_or(SiwaError::GrantNotFound(grant_id))?;

            // 1. Privacy profile gate (8C)
            if let Err(SiwaError::ProfileBlocked(reason)) = enforce_network_profile(profile) {
                self.append_audit(&SiwaSigningAuditEntry {
                    entry_id: Uuid::new_v4(),
                    recorded_at: now,
                    agent_id: agent.agent_id,
                    subject: agent.subject.clone(),
                    grant_id: Some(grant_id),
                    caller,
                    action: action.as_str().into(),
                    method: action.http_method().into(),
                    path: action.http_path().into(),
                    authority: authority.clone(),
                    decision: "denied".into(),
                    refusal_code: Some("profile_blocked".into()),
                    http_status: None,
                    summary: reason.clone(),
                });
                return Err(SiwaError::ProfileBlocked(reason));
            }

            // 2. Grant & agent-lifecycle evaluation
            if let SiwaGrantDecision::Denied { code, reason } = state.grants[grant_idx].evaluate(
                &agent,
                caller,
                action,
                &self.endpoints.regents_url,
                now,
            ) {
                self.append_audit(&SiwaSigningAuditEntry {
                    entry_id: Uuid::new_v4(),
                    recorded_at: now,
                    agent_id: agent.agent_id,
                    subject: agent.subject.clone(),
                    grant_id: Some(grant_id),
                    caller,
                    action: action.as_str().into(),
                    method: action.http_method().into(),
                    path: action.http_path().into(),
                    authority: authority.clone(),
                    decision: "denied".into(),
                    refusal_code: Some(code.clone()),
                    http_status: None,
                    summary: reason.clone(),
                });
                return Err(SiwaError::ActionRefused { code, reason });
            }

            let g = &mut state.grants[grant_idx];
            g.used_calls = g.used_calls.saturating_add(1);
            let remaining = g.max_calls.saturating_sub(g.used_calls);
            Ok((agent, remaining))
        })?;

        // 3. Construct, RFC 9421 sign, and send the exact typed HTTP request.
        // Always record an audit entry even if transport fails/times out so the
        // reserved call slot is never invisible in the audit log.
        let (status, response_body) = match self
            .send_signed_service_request(&agent, action, body_bytes.as_deref())
            .await
        {
            Ok(res) => res,
            Err(err) => {
                self.append_audit(&SiwaSigningAuditEntry {
                    entry_id: Uuid::new_v4(),
                    recorded_at: Utc::now(),
                    agent_id: agent.agent_id,
                    subject: agent.subject.clone(),
                    grant_id: Some(grant_id),
                    caller,
                    action: action.as_str().into(),
                    method: action.http_method().into(),
                    path: action.http_path().into(),
                    authority,
                    decision: "error".into(),
                    refusal_code: Some("transport_error".into()),
                    http_status: None,
                    summary: format!(
                        "{} -> transport error after call slot reserved: {err}",
                        action.summary()
                    ),
                });
                return Err(err);
            }
        };

        // 4. Record secret-free success audit entry
        let url = format!(
            "{}{}",
            self.endpoints.regents_url.trim_end_matches('/'),
            action.http_path()
        );
        self.append_audit(&SiwaSigningAuditEntry {
            entry_id: Uuid::new_v4(),
            recorded_at: Utc::now(),
            agent_id: agent.agent_id,
            subject: agent.subject.clone(),
            grant_id: Some(grant_id),
            caller,
            action: action.as_str().into(),
            method: action.http_method().into(),
            path: action.http_path().into(),
            authority,
            decision: "allowed".into(),
            refusal_code: None,
            http_status: Some(status),
            summary: format!("{} -> HTTP {status}", action.summary()),
        });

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
        Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(MAX_HTTP_TIMEOUT_SECS))
            .build()
            .map_err(|e| SiwaError::Network("http".into(), e.to_string()))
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

        validate_endpoint(&self.endpoints.broker_url, self.endpoints.allow_loopback_http)?;
        let client = self.build_http_client()?;
        let base = self.endpoints.broker_url.trim_end_matches('/');

        // 1. Request sign-in nonce from SIWA broker
        let nonce_url = format!("{base}/api/shared/siwa/wallet/nonce");
        let nonce_res = client
            .post(&nonce_url)
            .json(&json!({
                "wallet_address": agent.address,
                "chain_id": agent.chain_id,
                "audience": audience,
            }))
            .send()
            .await
            .map_err(|e| SiwaError::Network(nonce_url.clone(), e.to_string()))?;

        let nonce_status = nonce_res.status().as_u16();
        let nonce_body: Value = nonce_res
            .json()
            .await
            .map_err(|e| SiwaError::Protocol(nonce_url.clone(), e.to_string()))?;
        if !(200..300).contains(&nonce_status) {
            return Err(SiwaError::Protocol(
                nonce_url,
                format!("HTTP {nonce_status}: {nonce_body}"),
            ));
        }

        let nonce = nonce_body
            .pointer("/data/nonce")
            .and_then(Value::as_str)
            .ok_or_else(|| SiwaError::Protocol(nonce_url.clone(), "missing data.nonce".into()))?;
        let message = nonce_body
            .pointer("/data/message")
            .and_then(Value::as_str)
            .ok_or_else(|| SiwaError::Protocol(nonce_url.clone(), "missing data.message".into()))?;

        // 2. Sign nonce message with EIP-191 personal_sign using sealed key
        let signing_key = self.load_signing_key(agent.agent_id)?;
        let sig_bytes = sign_eip191(&signing_key, message)?;
        let sig_hex = format!("0x{}", hex::encode(sig_bytes));

        // 3. Trade signed nonce for SIWA receipt
        let verify_url = format!("{base}/api/shared/siwa/wallet/verify");
        let verify_res = client
            .post(&verify_url)
            .json(&json!({
                "wallet_address": agent.address,
                "chain_id": agent.chain_id,
                "audience": audience,
                "nonce": nonce,
                "message": message,
                "signature": sig_hex,
            }))
            .send()
            .await
            .map_err(|e| SiwaError::Network(verify_url.clone(), e.to_string()))?;

        let verify_status = verify_res.status().as_u16();
        let verify_body: Value = verify_res
            .json()
            .await
            .map_err(|e| SiwaError::Protocol(verify_url.clone(), e.to_string()))?;
        if !(200..300).contains(&verify_status) {
            return Err(SiwaError::Protocol(
                verify_url,
                format!("HTTP {verify_status}: {verify_body}"),
            ));
        }

        let receipt_tok = verify_body
            .pointer("/data/receipt")
            .and_then(Value::as_str)
            .ok_or_else(|| SiwaError::Protocol(verify_url.clone(), "missing data.receipt".into()))?
            .to_string();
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
        body: Option<&[u8]>,
    ) -> Result<(u16, Value), SiwaError> {
        validate_endpoint(&self.endpoints.regents_url, self.endpoints.allow_loopback_http)?;
        let receipt = self
            .ensure_receipt(agent, action.service_audience())
            .await?;
        let signing_key = self.load_signing_key(agent.agent_id)?;
        let authority = extract_authority(&self.endpoints.regents_url)?;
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

        let url = format!(
            "{}{}",
            self.endpoints.regents_url.trim_end_matches('/'),
            action.http_path()
        );
        let client = self.build_http_client()?;
        let method = reqwest::Method::from_bytes(action.http_method().as_bytes())
            .map_err(|e| SiwaError::Protocol(url.clone(), e.to_string()))?;
        let mut req = client.request(method, &url);
        for (k, v) in signed_headers {
            req = req.header(k, v);
        }
        if let Some(b) = body {
            req = req
                .header("content-type", "application/json")
                .body(b.to_vec());
        }

        let res = req
            .send()
            .await
            .map_err(|e| SiwaError::Network(url.clone(), e.to_string()))?;
        let status = res.status().as_u16();
        let text = res
            .text()
            .await
            .map_err(|e| SiwaError::Protocol(url.clone(), e.to_string()))?;
        let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
        Ok((status, parsed))
    }
}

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

fn validate_endpoint(raw: &str, allow_loopback_http: bool) -> Result<Url, SiwaError> {
    let url = Url::parse(raw.trim())
        .map_err(|e| SiwaError::InvalidEndpoint(raw.to_string(), e.to_string()))?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if allow_loopback_http && is_loopback_host(url.host_str()) => Ok(url),
        _ => Err(SiwaError::HttpsRequired),
    }
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1") | Some("localhost") | Some("::1") | Some("[::1]"))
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

fn normalize_origin(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Derives an EIP-55 checksummed Ethereum address from a secp256k1 [`SigningKey`].
pub fn derive_eip55_address(signing_key: &SigningKey) -> String {
    let verifying_key = signing_key.verifying_key();
    let encoded = verifying_key.to_encoded_point(false);
    let bytes = encoded.as_bytes(); // 65 bytes: 0x04 || x || y
    let mut keccak = Keccak::v256();
    keccak.update(&bytes[1..]);
    let mut hash = [0u8; 32];
    keccak.finalize(&mut hash);
    let lower_hex = hex::encode(&hash[12..]);
    to_eip55_checksum(&lower_hex)
}

fn to_eip55_checksum(lower_hex_40: &str) -> String {
    let mut keccak = Keccak::v256();
    keccak.update(lower_hex_40.as_bytes());
    let mut hash = [0u8; 32];
    keccak.finalize(&mut hash);
    let hash_hex = hex::encode(hash);

    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (ch, h) in lower_hex_40.chars().zip(hash_hex.chars()) {
        if ch.is_ascii_alphabetic() && h.to_digit(16).unwrap_or(0) >= 8 {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Computes EIP-191 `personal_sign` Keccak-256 digest.
pub fn eip191_digest(message: &str) -> [u8; 32] {
    let msg_bytes = message.as_bytes();
    let prefix = format!("\x19Ethereum Signed Message:\n{}", msg_bytes.len());
    let mut keccak = Keccak::v256();
    keccak.update(prefix.as_bytes());
    keccak.update(msg_bytes);
    let mut digest = [0u8; 32];
    keccak.finalize(&mut digest);
    digest
}

/// Signs `message` with EIP-191 `personal_sign`, returning a 65-byte `(r || s || v)` signature (`v` = 27 or 28).
pub fn sign_eip191(signing_key: &SigningKey, message: &str) -> Result<[u8; 65], SiwaError> {
    let digest = eip191_digest(message);
    let (sig, recid) = signing_key
        .sign_prehash_recoverable(&digest)
        .map_err(|e| SiwaError::Crypto(format!("EIP-191 signing failed: {e}")))?;
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&sig.to_bytes());
    out[64] = recid.to_byte() + 27;
    Ok(out)
}

/// Recovers the lowercase `0x...` address from an EIP-191 65-byte signature.
pub fn recover_eip191_address(message: &str, sig_bytes: &[u8]) -> Result<String, SiwaError> {
    if sig_bytes.len() != 65 {
        return Err(SiwaError::Crypto("invalid 65-byte signature length".into()));
    }
    let sig = Signature::from_slice(&sig_bytes[..64])
        .map_err(|e| SiwaError::Crypto(format!("invalid secp256k1 signature: {e}")))?;
    let v = match sig_bytes[64] {
        27 | 28 => sig_bytes[64] - 27,
        0 | 1 => sig_bytes[64],
        other => {
            return Err(SiwaError::Crypto(format!(
                "invalid EIP-191 recovery id: {other}"
            )));
        }
    };
    let recid = RecoveryId::from_byte(v)
        .ok_or_else(|| SiwaError::Crypto("invalid recovery byte".into()))?;
    let digest = eip191_digest(message);
    let vk = VerifyingKey::recover_from_prehash(&digest, &sig, recid)
        .map_err(|e| SiwaError::Crypto(format!("ecrecover failed: {e}")))?;
    let encoded = vk.to_encoded_point(false);
    let mut keccak = Keccak::v256();
    keccak.update(&encoded.as_bytes()[1..]);
    let mut hash = [0u8; 32];
    keccak.finalize(&mut hash);
    Ok(format!("0x{}", hex::encode(&hash[12..])))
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
            OsRng.fill_bytes(&mut rnd);
            let enc = B64_URL.encode(rnd);
            format!("sig-nonce-{}", &enc[..16])
        }
    };

    let mut headers = BTreeMap::new();
    headers.insert("x-siwa-receipt".to_string(), receipt.to_string());
    headers.insert("x-key-id".to_string(), key_id.to_string());
    headers.insert("x-timestamp".to_string(), created.to_string());
    headers.insert(
        "x-agent-wallet-address".to_string(),
        wallet_address.to_string(),
    );
    headers.insert("x-agent-chain-id".to_string(), chain_id.to_string());

    let mut components: Vec<&str> = vec![
        "@method",
        "@path",
        "@authority",
        "x-siwa-receipt",
        "x-key-id",
        "x-timestamp",
        "x-agent-wallet-address",
        "x-agent-chain-id",
    ];

    if let Some(b) = body
        && !b.is_empty()
    {
        let digest_b64 = B64_STD.encode(Sha256::digest(b));
        headers.insert("content-digest".to_string(), format!("sha-256=:{digest_b64}:"));
        components.push("content-digest");
    }

    let comp_list = components
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let sig_params =
        format!("({comp_list});created={created};expires={expires};nonce=\"{nonce}\";keyid=\"{key_id}\"");

    let mut base_lines = Vec::with_capacity(components.len() + 1);
    for comp in &components {
        let val = match *comp {
            "@method" => method.to_ascii_lowercase(),
            "@path" => path.to_string(),
            "@authority" => authority.to_ascii_lowercase(),
            hdr => headers.get(hdr).cloned().unwrap_or_default(),
        };
        base_lines.push(format!("\"{comp}\": {val}"));
    }
    base_lines.push(format!("\"@signature-params\": {sig_params}"));
    let signing_base = base_lines.join("\n");

    let sig_bytes = sign_eip191(signing_key, &signing_base)?;
    headers.insert(
        "x-siwa-signature-input".to_string(),
        format!("sig1={sig_params}"),
    );
    headers.insert(
        "x-siwa-signature".to_string(),
        format!("sig1=:{}:", B64_STD.encode(sig_bytes)),
    );
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::net::TcpListener;

    #[test]
    fn native_identity_creates_sealed_key_offline_and_never_leaks_private_key() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), SiwaEndpointConfig::default());

        let agent = mgr.create_identity("Research Assistant", Some(8453)).unwrap();
        assert!(agent.address.starts_with("0x") && agent.address.len() == 42);
        assert_eq!(
            agent.subject,
            format!("eip155:8453:{}", agent.address.to_ascii_lowercase())
        );
        assert_eq!(agent.custody, SiwaCustodyKind::LocalSealedVault);
        assert_eq!(agent.status, SiwaAgentStatus::Active);

        // Sealed key file exists and is NOT raw plaintext JSON
        let sealed_path = dir
            .path()
            .join(SIWA_KEYS_DIR_REL)
            .join(format!("{}.sealed", agent.agent_id));
        assert!(sealed_path.exists());
        let state_json = fs::read_to_string(dir.path().join(SIWA_STATE_REL)).unwrap();
        let sk = mgr.load_signing_key(agent.agent_id).unwrap();
        let priv_hex = hex::encode(sk.to_bytes());
        assert!(!state_json.contains(&priv_hex), "state.json must never contain private key");

        // EIP-191 + RFC 9421 signing round-trips with exact address recovery
        let hdrs = build_rfc9421_signed_headers(
            &sk,
            "GET",
            "/api/agents/v1/me",
            "regents.sh",
            "test.receipt",
            &agent.address,
            &agent.address,
            8453,
            None,
            1_750_000_000,
            1_750_000_120,
            Some("sig-nonce-fixed"),
        )
        .unwrap();
        let sig_hdr = hdrs.get("x-siwa-signature").unwrap();
        let b64 = sig_hdr
            .strip_prefix("sig1=:")
            .and_then(|s| s.strip_suffix(':'))
            .unwrap();
        let raw_sig = B64_STD.decode(b64).unwrap();
        let sig_params = hdrs
            .get("x-siwa-signature-input")
            .unwrap()
            .strip_prefix("sig1=")
            .unwrap();
        let base = format!(
            "\"@method\": get\n\"@path\": /api/agents/v1/me\n\"@authority\": regents.sh\n\"x-siwa-receipt\": test.receipt\n\"x-key-id\": {}\n\"x-timestamp\": 1750000000\n\"x-agent-wallet-address\": {}\n\"x-agent-chain-id\": 8453\n\"@signature-params\": {}",
            agent.address, agent.address, sig_params
        );
        let recovered = recover_eip191_address(&base, &raw_sig).unwrap();
        assert_eq!(recovered, agent.address.to_ascii_lowercase());
    }

    #[tokio::test]
    async fn end_to_end_step1_and_step2_pair_allow_checked_in_refuse_outside_grant_and_audit() {
        #[derive(Clone, Default)]
        struct MockState {
            pair_hits: Arc<AtomicUsize>,
            me_hits: Arc<AtomicUsize>,
            publish_hits: Arc<AtomicUsize>,
            expected_addr: Arc<std::sync::Mutex<String>>,
        }

        async fn handle_nonce(Json(body): Json<Value>) -> Json<Value> {
            let addr = body["wallet_address"].as_str().unwrap_or_default();
            Json(json!({
                "code": "wallet_nonce_issued",
                "data": {
                    "nonce": "nonce_mock_1",
                    "message": format!("regents.sh wants you to sign in with {addr} nonce=nonce_mock_1"),
                }
            }))
        }

        async fn handle_verify(
            State(st): State<MockState>,
            Json(body): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            let addr = body["wallet_address"].as_str().unwrap_or_default();
            let msg = body["message"].as_str().unwrap_or_default();
            let sig_hex = body["signature"]
                .as_str()
                .unwrap_or_default()
                .trim_start_matches("0x");
            let sig_bytes = hex::decode(sig_hex).unwrap();
            let recovered = recover_eip191_address(msg, &sig_bytes).unwrap();
            assert_eq!(recovered, addr.to_ascii_lowercase());
            *st.expected_addr.lock().unwrap() = recovered;

            (
                StatusCode::OK,
                Json(json!({
                    "code": "wallet_verified",
                    "data": {
                        "receipt": "mock.siwa.receipt.token",
                        "keyId": addr,
                        "receiptExpiresAt": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                    }
                })),
            )
        }

        async fn handle_pair(
            State(st): State<MockState>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            assert_eq!(
                headers.get("x-siwa-receipt").and_then(|v| v.to_str().ok()),
                Some("mock.siwa.receipt.token")
            );
            assert!(headers.contains_key("x-siwa-signature"));
            assert!(headers.contains_key("content-digest"));
            assert_eq!(body["code"].as_str(), Some("PAIR-1234"));
            st.pair_hits.fetch_add(1, Ordering::SeqCst);
            (
                StatusCode::OK,
                Json(json!({
                    "code": "agent_paired",
                    "data": {
                        "account": "@sean",
                        "name": body["name"],
                    }
                })),
            )
        }

        async fn handle_me(
            State(st): State<MockState>,
            headers: HeaderMap,
        ) -> (StatusCode, Json<Value>) {
            assert_eq!(
                headers.get("x-siwa-receipt").and_then(|v| v.to_str().ok()),
                Some("mock.siwa.receipt.token")
            );
            let wallet = headers
                .get("x-agent-wallet-address")
                .and_then(|v| v.to_str().ok())
                .unwrap()
                .to_ascii_lowercase();
            assert_eq!(wallet, *st.expected_addr.lock().unwrap());
            st.me_hits.fetch_add(1, Ordering::SeqCst);
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "account": "@sean",
                    "agent": "Project Assistant",
                    "paired": true,
                })),
            )
        }

        async fn handle_publish(State(st): State<MockState>) -> StatusCode {
            st.publish_hits.fetch_add(1, Ordering::SeqCst);
            StatusCode::OK
        }

        let mock = MockState::default();
        let app = Router::new()
            .route("/api/shared/siwa/wallet/nonce", post(handle_nonce))
            .route("/api/shared/siwa/wallet/verify", post(handle_verify))
            .route("/api/agents/v1/pair", post(handle_pair))
            .route("/api/agents/v1/me", get(handle_me))
            .route("/api/agents/v1/proposals", post(handle_publish))
            .with_state(mock.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_url = format!("http://{addr}");
        let dir = tempfile::tempdir().unwrap();
        let mgr = SiwaIdentityManager::with_local_key_store(
            dir.path(),
            SiwaEndpointConfig {
                broker_url: base_url.clone(),
                regents_url: base_url.clone(),
                allow_loopback_http: true,
            },
        );

        // Step 1a: Create native SIWA agent (works offline)
        let agent = mgr.create_identity("Project Assistant", Some(8453)).unwrap();

        // 8C privacy check: pairing MUST fail closed in LocalOnly and AnonCloud
        assert!(matches!(
            mgr.pair_with_regents(agent.agent_id, "PAIR-1234", SecurityProfile::LocalOnly)
                .await,
            Err(SiwaError::ProfileBlocked(_))
        ));
        assert!(matches!(
            mgr.pair_with_regents(agent.agent_id, "PAIR-1234", SecurityProfile::AnonCloud)
                .await,
            Err(SiwaError::ProfileBlocked(_))
        ));

        // Step 1b: Pair with Regents in All modes (PrivateCloud)
        let paired = mgr
            .pair_with_regents(agent.agent_id, "PAIR-1234", SecurityProfile::PrivateCloud)
            .await
            .unwrap();
        assert_eq!(mock.pair_hits.load(Ordering::SeqCst), 1);
        assert_eq!(paired.pairings.len(), 1);
        assert_eq!(paired.pairings[0].pairing_label, "Paired with a Regents account");
        assert_eq!(paired.pairings[0].account_handle.as_deref(), Some("@sean"));

        // Step 2: Create a scoped grant allowing ONLY RegentsCheckIn for one specific local caller
        let caller_app_id = Uuid::new_v4();
        let grant = mgr
            .create_action_grant(
                agent.agent_id,
                GrantCaller::App(caller_app_id),
                "regents",
                vec![base_url.clone()],
                vec![SiwaServiceAction::RegentsCheckIn],
                5,
                Some(30),
                Some("Implementation review".into()),
            )
            .unwrap();

        // Allowed operation succeeds end-to-end!
        let ok_res = mgr
            .execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                GrantCaller::App(caller_app_id),
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            )
            .await
            .unwrap();
        assert_eq!(ok_res.http_status, 200);
        assert_eq!(ok_res.response_body["account"], "@sean");
        assert_eq!(ok_res.remaining_calls, 4);
        assert_eq!(mock.me_hits.load(Ordering::SeqCst), 1);

        // Operation OUTSIDE the grant is visibly refused BEFORE any HTTP request!
        let err_outside = mgr
            .execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                GrantCaller::App(caller_app_id),
                SiwaServiceAction::RegentsPublishProposal,
                Some(&json!({ "title": "Unauthorized" })),
                SecurityProfile::PrivateCloud,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err_outside, SiwaError::ActionRefused { ref code, .. } if code == "action_not_permitted"),
            "expected action_not_permitted, got {err_outside:?}"
        );
        assert_eq!(mock.publish_hits.load(Ordering::SeqCst), 0);

        // Impostor local caller is visibly refused!
        let err_caller = mgr
            .execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                GrantCaller::App(Uuid::new_v4()),
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_caller,
            SiwaError::ActionRefused { ref code, .. } if code == "caller_mismatch"
        ));

        // Pausing the agent stops further local signing immediately!
        mgr.pause_identity(agent.agent_id).unwrap();
        let err_paused = mgr
            .execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                GrantCaller::App(caller_app_id),
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_paused,
            SiwaError::ActionRefused { ref code, .. } if code == "agent_paused"
        ));
        assert_eq!(mock.me_hits.load(Ordering::SeqCst), 1);

        // Audit log captured pair + allow + all 3 refusals without leaking private key
        let audit = mgr.read_audit_log(20).unwrap();
        assert_eq!(audit.len(), 5);
        assert_eq!(audit[0].refusal_code.as_deref(), Some("agent_paused"));
        assert_eq!(audit[1].refusal_code.as_deref(), Some("caller_mismatch"));
        assert_eq!(audit[2].refusal_code.as_deref(), Some("action_not_permitted"));
        assert_eq!(audit[3].decision, "allowed");

        // Pausing the agent also purges cached SIWA receipts from persisted state.
        let state_after_pause = mgr.load_state().unwrap();
        assert!(
            state_after_pause
                .receipts
                .iter()
                .all(|r| r.agent_id != agent.agent_id),
            "cached receipts must be evicted when pausing an agent"
        );
    }

    #[tokio::test]
    async fn execute_typed_action_serializes_max_calls_and_audits_transport_errors() {
        use axum::extract::State;
        use axum::http::StatusCode;
        use axum::routing::{get, post};
        use axum::{Json, Router};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::net::TcpListener;

        let me_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&me_hits);

        async fn handle_nonce() -> Json<Value> {
            Json(json!({
                "data": { "nonce": "race-nonce-1", "message": "Sign in to Regents\nNonce: race-nonce-1" }
            }))
        }
        async fn handle_verify() -> Json<Value> {
            Json(json!({
                "data": {
                    "receipt": "race-receipt-tok",
                    "keyId": "0xracekey",
                    "receiptExpiresAt": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                }
            }))
        }
        async fn handle_slow_me(State(hits): State<Arc<AtomicUsize>>) -> (StatusCode, Json<Value>) {
            tokio::time::sleep(Duration::from_millis(60)).await;
            hits.fetch_add(1, Ordering::SeqCst);
            (StatusCode::OK, Json(json!({ "ok": true })))
        }

        let app = Router::new()
            .route("/api/shared/siwa/wallet/nonce", post(handle_nonce))
            .route("/api/shared/siwa/wallet/verify", post(handle_verify))
            .route("/api/agents/v1/me", get(handle_slow_me))
            .with_state(hits_clone);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_url = format!("http://{addr}");
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SiwaIdentityManager::with_local_key_store(
            dir.path(),
            SiwaEndpointConfig {
                broker_url: base_url.clone(),
                regents_url: base_url.clone(),
                allow_loopback_http: true,
            },
        ));
        let agent = mgr.create_identity("Concurrent Tester", Some(8453)).unwrap();
        let caller = GrantCaller::App(Uuid::new_v4());
        let grant = mgr
            .create_action_grant(
                agent.agent_id,
                caller,
                "regents",
                vec![base_url.clone()],
                vec![SiwaServiceAction::RegentsCheckIn],
                1,
                Some(30),
                Some("single-shot".into()),
            )
            .unwrap();

        // Fire two concurrent executions against a max_calls=1 grant.
        let m1 = Arc::clone(&mgr);
        let m2 = Arc::clone(&mgr);
        let (r1, r2) = tokio::join!(
            m1.execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                caller,
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            ),
            m2.execute_typed_action(
                agent.agent_id,
                grant.grant_id,
                caller,
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            ),
        );

        let oks = [r1.is_ok(), r2.is_ok()].into_iter().filter(|b| *b).count();
        assert_eq!(oks, 1, "exactly one call may succeed on max_calls=1");
        let err = r1.err().or_else(|| r2.err()).unwrap();
        assert!(
            matches!(err, SiwaError::ActionRefused { ref code, .. } if code == "max_calls_exceeded"),
            "second concurrent call must fail with max_calls_exceeded, got {err:?}"
        );
        assert_eq!(me_hits.load(Ordering::SeqCst), 1);

        // Transport error after call reservation still consumes the call slot AND writes an audit entry.
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);
        let dead_url = format!("http://{dead_addr}");
        let dead_dir = tempfile::tempdir().unwrap();
        let dead_mgr = SiwaIdentityManager::with_local_key_store(
            dead_dir.path(),
            SiwaEndpointConfig {
                broker_url: dead_url.clone(),
                regents_url: dead_url.clone(),
                allow_loopback_http: true,
            },
        );
        let dead_agent = dead_mgr.create_identity("Timeout Tester", Some(8453)).unwrap();
        let dead_grant = dead_mgr
            .create_action_grant(
                dead_agent.agent_id,
                caller,
                "regents",
                vec![dead_url.clone()],
                vec![SiwaServiceAction::RegentsCheckIn],
                1,
                Some(30),
                None,
            )
            .unwrap();
        let net_err = dead_mgr
            .execute_typed_action(
                dead_agent.agent_id,
                dead_grant.grant_id,
                caller,
                SiwaServiceAction::RegentsCheckIn,
                None,
                SecurityProfile::PrivateCloud,
            )
            .await
            .unwrap_err();
        assert!(matches!(net_err, SiwaError::Network(_, _)));

        // Call slot stayed consumed (cannot silently retry past max_calls=1).
        let grants = dead_mgr.list_grants(Some(dead_agent.agent_id)).unwrap();
        assert_eq!(grants[0].used_calls, 1);

        // Audit log recorded the transport error.
        let audit = dead_mgr.read_audit_log(10).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].decision, "error");
        assert_eq!(audit[0].refusal_code.as_deref(), Some("transport_error"));
    }
}
