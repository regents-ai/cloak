//! Cohesive Bio Protocol & Molecule Labs core engine (Phases 1–4 & 6, macOS-first):
//! strict literature/evidence-only safety boundary, 5 isolated identities (owner-only 0600 custody),
//! Tor fail-closed gate, compiled 10-entry contract manifest, honest non-ZK Molecule Labs & fail-closed
//! envelope, persisted local labs/versions/provenance/roles, OpenLabs draft staging, Bio Launchpad
//! read-only discovery & unified IP/Tokenization inspector, crash-safe op journal (SM-1/SM-2/SM-3),
//! and all 20 strictly typed `cloak_bio_*` / `cloak_mol_*` / `cloak_science_*` MCP tools.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::app_platform::{read_bounded_json, reject_symlink_path};
use crate::integration_kit::{
    JsonParams, McpArgs, McpErr, McpProp as P, McpToolSpec as S, TypedStore, build_mcp_tools,
};
use crate::remote_mcp::redact_remote_mcp_json_secrets;
use crate::security_profile::SecurityProfile;
use crate::spend_guard::{
    PaymentNetworkId, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
};
use crate::storage;
use crate::taskmarket::{
    ArtifactLeakScan, MetadataScrubReport, read_safe_mcp_staging_bytes, scan_for_disclosure,
    scrub_deliverable_metadata, sha256_hex_bytes,
};
use crate::vault::is_valid_evm_address;

pub const MAX_REMOTE_SCIENCE_INLINE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LOCAL_SCIENCE_STAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_STAGED_SCIENCE_UPLOADS: usize = 100;
const MAX_LOCAL_RESEARCH_NOTES: usize = 200;
const MAX_OPENLABS_DRAFTS: usize = 50;
const MAX_LOCAL_LABS: usize = 50;
const MAX_IDENTITY_SECRET_BYTES: usize = 4_096;
pub const OPENLABS_ORIGIN: &str = "https://openlabs.bio.xyz";
pub const OPENLABS_HOST: &str = "openlabs.bio.xyz";
pub const LEGACY_OPENLABS_HOST: &str = "openlabs.bio";
const OPENLABS_DRAFT_DESTINATION: &str = "OpenLabs Public Post (https://openlabs.bio.xyz browser handoff)";
pub const RIGHTS_INTERPRETATION_NOT_COMPUTED: &str = "Rights interpretation: Not computed by Cloak";
pub const LEGAL_OWNERSHIP_WARNING: &str =
    "Holding a LabNFT or IP Token does not establish legal patent ownership.";
pub const MOLECULE_PRIVATE_ENCRYPTED_LABEL: &str =
    "Private · Encrypted locally · Key access: Contributors + Owner · Molecule key service involved";
pub const MOLECULE_PRIVATE_UNENCRYPTED_LABEL: &str =
    "Private label on server · Local encryption NOT verified (not zero-knowledge)";
pub const MOLECULE_LOCAL_CONFIDENTIAL_LABEL: &str = "Local confidential · Not uploaded";
pub const MOLECULE_PUBLIC_LABEL: &str = "Public · Plaintext visible to anyone";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ScienceError {
    #[error("Blocked by scientific safety boundary: {0}")]
    ScientificSafetyBoundaryViolation(String),
    #[error("Blocked by network or privacy policy: {0}")]
    NetworkGateBlocked(String),
    #[error("Tor SOCKS5 proxy is required (no clearnet fallback): {0}")]
    TorRequired(String),
    #[error("Unverified or unknown contract blocked: {0}")]
    UnverifiedContract(String),
    #[error("Legal authority cannot be delegated to agents: {0}")]
    LegalNonDelegable(String),
    #[error("Human approval required for exact immutable payload: {0}")]
    ApprovalRequired(String),
    #[error("Remote agent cannot access host filesystem paths: {0}")]
    RemoteHostPathForbidden(String),
    #[error("Symlink or unsafe path rejected: {0}")]
    UnsafePath(String),
    #[error("Disclosure firewall blocked staging: {0}")]
    DisclosureBlocked(String),
    #[error("Upstream encryption specification required: {0}")]
    UpstreamCryptoSpecRequired(String),
    #[error("Payment binding mismatch: {0}")]
    PaymentBindingMismatch(String),
    #[error("Operation journal persistence failed: {0}")]
    JournalPersistence(String),
    #[error("Invalid state or request: {0}")]
    InvalidState(String),
}

impl ScienceError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ScientificSafetyBoundaryViolation(_) => "scientific_safety_boundary_violation",
            Self::NetworkGateBlocked(_) => "network_gate_blocked",
            Self::TorRequired(_) => "tor_required",
            Self::UnverifiedContract(_) => "unverified_contract",
            Self::LegalNonDelegable(_) => "legal_non_delegable",
            Self::ApprovalRequired(_) => "approval_required",
            Self::RemoteHostPathForbidden(_) => "remote_host_path_forbidden",
            Self::UnsafePath(_) => "unsafe_path",
            Self::DisclosureBlocked(_) => "disclosure_blocked",
            Self::UpstreamCryptoSpecRequired(_) => "upstream_crypto_spec_required",
            Self::PaymentBindingMismatch(_) => "payment_binding_mismatch",
            Self::JournalPersistence(_) => "journal_persistence_failed",
            Self::InvalidState(_) => "invalid_state",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::UpstreamCryptoSpecRequired(_) => 501,
            Self::JournalPersistence(_) => 503,
            Self::PaymentBindingMismatch(_) | Self::InvalidState(_) => 400,
            _ => 403,
        }
    }
}

fn jerr(e: impl std::fmt::Display) -> ScienceError { ScienceError::JournalPersistence(e.to_string()) }
fn bad(m: impl Into<String>) -> ScienceError { ScienceError::InvalidState(m.into()) }
fn leak_clean(s: &ArtifactLeakScan) -> bool {
    s.secret_count == 0 && s.private_term_hits.is_empty() && s.corpus_overlap_hits.is_empty()
}
fn short_id(prefix: &str) -> String { format!("{prefix}-{}", &Uuid::new_v4().simple().to_string()[..12]) }

pub(crate) fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub(crate) fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), ScienceError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(jerr)?;
    storage::write_owner_only_atomically(path, &bytes).map_err(jerr)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceState { Documented, SourceObserved, LiveVerified }

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractManifestEntry {
    pub protocol: &'static str,
    pub name: &'static str,
    pub chain_id: u64,
    pub address: &'static str,
    pub evidence_state: EvidenceState,
    pub write_supported: bool,
    pub note: &'static str,
}

const fn manifest(
    protocol: &'static str,
    name: &'static str,
    chain_id: u64,
    address: &'static str,
    evidence_state: EvidenceState,
    note: &'static str,
) -> ContractManifestEntry {
    ContractManifestEntry { protocol, name, chain_id, address, evidence_state, write_supported: false, note }
}

/// Hard-compiled contract manifest; runtime input or remote APIs can never widen this list.
pub const COMPILED_SCIENCE_CONTRACTS: &[ContractManifestEntry] = &[
    manifest("legacy-ipnft", "IP-NFT", 1, "0xcaD88677CA87a7815728C72D74B4ff4982d54Fc1", EvidenceState::Documented, "Official Molecule repo; read-only"),
    manifest("legacy-ipnft", "SignedMintAuthorizer", 1, "0xBc5FbB45A2bbB64d9B2EeBFa327284a35d5C5865", EvidenceState::Documented, "Official Molecule repo; read-only"),
    manifest("legacy-ipnft", "Tokenizer", 1, "0x58EB89C69CB389DBef0c130C6296ee271b82f436", EvidenceState::Documented, "Official Molecule repo; read-only"),
    manifest("legacy-ipnft", "Permissioner", 1, "0xC837E02982992B701A1B5e4E21fA01cEB0a628fA", EvidenceState::Documented, "Official Molecule repo; read-only"),
    manifest("legacy-ipnft", "Crowdsale", 1, "0xf0a8d23f38e9cbbe01c4ed37f23bd519b65bc6c2", EvidenceState::Documented, "Official Molecule repo; checksum pending"),
    manifest("base-labs", "OnChainLabFactory", 8453, "0xECdF4f05384056507485C90aeAb0a83268760D6E", EvidenceState::SourceObserved, "Observed Nov 12, 2026; read-only"),
    manifest("base-labs", "LabNFT", 8453, "0x9F96027eeAFb9ad5F2b5d7043B36Ee96B2EeBE92", EvidenceState::SourceObserved, "Observed Nov 12, 2026; read-only"),
    manifest("base-labs", "OclTokenizer", 8453, "0x62F532C3f563D974deEc103AAb8cC597f4f9c84E", EvidenceState::SourceObserved, "Observed Nov 12, 2026; read-only"),
    manifest("base-usdc", "USDC", 8453, "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", EvidenceState::LiveVerified, "Canonical Base USDC (read-only)"),
    manifest("bios-x402", "x402GatewayPayee", 8453, "0xb016Eb733479874b67c6BeC2470e86a64b33AD76", EvidenceState::SourceObserved, "Observed Nov 12, 2026; pending BIOS pin"),
];

pub fn to_eip55_checksum(address: &str) -> Option<String> {
    let t = address.trim();
    let hex_part = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    (hex_part.len() == 40)
        .then(|| hex::decode(hex_part).ok().map(|b| crate::credentials::to_eip55_checksum(&b)))
        .flatten()
}

pub fn verify_manifest_contract(
    chain_id: u64,
    address: &str,
    require_write: bool,
) -> Result<&'static ContractManifestEntry, ScienceError> {
    let trimmed = address.trim();
    if !is_valid_evm_address(trimmed) {
        return Err(ScienceError::UnverifiedContract(format!("invalid EVM address '{trimmed}'")));
    }
    let entry = COMPILED_SCIENCE_CONTRACTS
        .iter()
        .find(|c| c.chain_id == chain_id && c.address.eq_ignore_ascii_case(trimmed))
        .ok_or_else(|| ScienceError::UnverifiedContract(format!("unknown contract {trimmed} on chain {chain_id}")))?;
    if require_write && (!entry.write_supported || entry.evidence_state != EvidenceState::LiveVerified) {
        return Err(ScienceError::UnverifiedContract(format!(
            "contract {} ({}) is {:?} (read-only); writes blocked until LiveVerified",
            entry.name, entry.address, entry.evidence_state
        )));
    }
    Ok(entry)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScienceIdentityKind {
    CloakUser,
    BioServiceIdentity,
    MoleculeApiCredential,
    MoleculeAgentContributor,
    CloakWallet,
}

impl ScienceIdentityKind {
    const ALL: [Self; 5] = [
        Self::CloakUser, Self::BioServiceIdentity, Self::MoleculeApiCredential,
        Self::MoleculeAgentContributor, Self::CloakWallet,
    ];

    pub fn parse(raw: &str) -> Result<Self, ScienceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cloakuser" | "cloak_user" => Ok(Self::CloakUser),
            "bioserviceidentity" | "bio_service_identity" => Ok(Self::BioServiceIdentity),
            "moleculeapicredential" | "molecule_api_credential" => Ok(Self::MoleculeApiCredential),
            "moleculeagentcontributor" | "molecule_agent_contributor" => Ok(Self::MoleculeAgentContributor),
            "cloakwallet" | "cloak_wallet" => Ok(Self::CloakWallet),
            other => Err(bad(format!("unknown science identity kind '{other}'"))),
        }
    }

    pub const fn seal_filename(self) -> Option<&'static str> {
        match self {
            Self::CloakUser => None,
            Self::BioServiceIdentity => Some("bio-service.seal"),
            Self::MoleculeApiCredential => Some("molecule-api.seal"),
            Self::MoleculeAgentContributor => Some("molecule-agent-contributor.seal"),
            Self::CloakWallet => Some("bio-wallet.seal"),
        }
    }

    pub const fn configurable_in_gui(self) -> bool {
        matches!(self, Self::BioServiceIdentity | Self::MoleculeApiCredential | Self::MoleculeAgentContributor)
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::CloakUser => "Cloak User (Touch ID / GUI)",
            Self::BioServiceIdentity => "Bio Service Identity",
            Self::MoleculeApiCredential => "Molecule Owner API",
            Self::MoleculeAgentContributor => "Molecule Agent Contributor",
            Self::CloakWallet => "Dedicated Bio Wallet",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedScienceIdentityRecord { kind: ScienceIdentityKind, secret: String, updated_at: DateTime<Utc> }

impl std::fmt::Debug for SealedScienceIdentityRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedScienceIdentityRecord")
            .field("kind", &self.kind).field("secret", &"[REDACTED]").field("updated_at", &self.updated_at).finish()
    }
}

impl Drop for SealedScienceIdentityRecord {
    fn drop(&mut self) { use zeroize::Zeroize; self.secret.zeroize(); }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScienceIdentityStatus {
    pub kind: ScienceIdentityKind,
    pub label: String,
    pub configured: bool,
    pub isolated: bool,
    pub agent_accessible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_hint: Option<String>,
    #[serde(default)]
    pub configurable_in_gui: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SciencePrivacyProfile { #[default] LocalOnly, ResearchNetwork, Publish, Financial, Legal }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScienceRuntimeConfig {
    pub privacy_profile: SciencePrivacyProfile,
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    #[serde(default)]
    pub require_tor: bool,
    #[serde(default)]
    pub allow_anon_public_reads: bool,
    pub tor_socks_port: Option<u16>,
    pub tor_socks_unix_path: Option<String>,
    #[serde(default)]
    pub private_terms: Vec<String>,
}

impl Default for ScienceRuntimeConfig {
    fn default() -> Self {
        Self {
            privacy_profile: SciencePrivacyProfile::LocalOnly, security_profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false, require_tor: false, allow_anon_public_reads: false,
            tor_socks_port: None, tor_socks_unix_path: None, private_terms: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScienceNetworkGate {
    pub allowed: bool,
    pub via_tor: bool,
    pub reason: Option<String>,
}

impl ScienceNetworkGate {
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        security_profile: SecurityProfile,
        offline_session_enforced: bool,
        privacy_profile: SciencePrivacyProfile,
        require_tor: bool,
        tor_socks_port: Option<u16>,
        tor_socks_unix_path: Option<&str>,
        allow_anon_public_reads: bool,
    ) -> Self {
        let block = |msg: &str| Self { allowed: false, via_tor: false, reason: Some(msg.into()) };
        if offline_session_enforced {
            return block("Strict Offline Session is active — zero Bio/Molecule outbound traffic allowed.");
        }
        if privacy_profile == SciencePrivacyProfile::LocalOnly || security_profile == SecurityProfile::LocalOnly {
            return block("Local-only mode active — zero Bio/Molecule outbound traffic allowed.");
        }
        let has_tor = matches!(tor_socks_port, Some(p) if p > 0)
            || tor_socks_unix_path.map(str::trim).is_some_and(|p| !p.is_empty() && Path::new(p).exists());
        match security_profile {
            SecurityProfile::LocalOnly => unreachable!(),
            SecurityProfile::AnonCloud => {
                if !allow_anon_public_reads || privacy_profile != SciencePrivacyProfile::ResearchNetwork {
                    return block("Anon only blocks Bio/Molecule unless Tor-routed public reads are opted in.");
                }
                if !has_tor {
                    return block("Anon only requires active Tor SOCKS5 — blocked with zero clearnet fallback.");
                }
                Self { allowed: true, via_tor: true, reason: None }
            }
            SecurityProfile::PrivateCloud => {
                if require_tor && !has_tor {
                    return block("Tor routing is required for Bio/Molecule but no active Tor SOCKS5 proxy was found.");
                }
                Self { allowed: true, via_tor: require_tor, reason: None }
            }
        }
    }

    pub fn ensure_allowed(&self) -> Result<(), ScienceError> {
        if self.allowed { return Ok(()); }
        let msg = self.reason.clone().unwrap_or_else(|| "Outbound network blocked.".into());
        if msg.to_ascii_lowercase().contains("tor") {
            Err(ScienceError::TorRequired(msg))
        } else {
            Err(ScienceError::NetworkGateBlocked(msg))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScienceOpKind {
    BiosLiteratureResearch, StageOpenLabsPost, MoleculeStageUpload,
    MoleculeRoleChange, LaunchpadAction, MoleculeTokenizationProposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScienceOpPhase {
    Prepared, Approved, ChallengeRequested, PaymentSigned, Dispatched,
    Reconciling, Completed, Failed, Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScienceOutcomeTrack { #[default] NotStarted, Confirmed, Uncertain, Failed, NotApplicable }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SciencePaymentBinding {
    pub protocol: String,
    pub chain_id: u64,
    pub asset: String,
    pub atomic_amount: String,
    pub payee: String,
    pub request_digest: String,
    pub max_cost_micro_usd: u64,
    pub expires_at: DateTime<Utc>,
}

impl SciencePaymentBinding {
    #[allow(clippy::too_many_arguments)]
    pub fn verify_against_challenge(
        &self, protocol: &str, chain_id: u64, asset: &str, atomic_amount: &str,
        payee: &str, request_digest: &str, now: DateTime<Utc>,
    ) -> Result<(), ScienceError> {
        for (ok, msg) in [
            (now < self.expires_at, "payment approval expired"),
            (self.protocol.eq_ignore_ascii_case(protocol.trim()), "protocol mismatch"),
            (self.chain_id == chain_id, "chain mismatch"),
            (self.asset.eq_ignore_ascii_case(asset.trim()), "asset mismatch"),
            (self.atomic_amount == atomic_amount.trim(), "atomic amount mismatch"),
            (self.payee.eq_ignore_ascii_case(payee.trim()), "payee mismatch"),
            (self.request_digest.eq_ignore_ascii_case(request_digest.trim()), "request digest mismatch"),
        ] {
            if !ok { return Err(ScienceError::PaymentBindingMismatch(msg.into())); }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScienceOperation {
    pub op_id: Uuid,
    pub kind: ScienceOpKind,
    pub phase: ScienceOpPhase,
    pub privacy_profile: SciencePrivacyProfile,
    pub actor_identity: ScienceIdentityKind,
    pub idempotency_key: String,
    pub payload_sha256: String,
    pub summary: String,
    pub exact_effect: String,
    pub approved_by_human: bool,
    pub payment_binding: Option<SciencePaymentBinding>,
    pub spend_reservation_id: Option<Uuid>,
    pub payment_outcome: ScienceOutcomeTrack,
    pub action_outcome: ScienceOutcomeTrack,
    pub tx_hash: Option<String>,
    pub last_error: Option<String>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_lab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_visibility: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_role: Option<MoleculeRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_by: Option<String>,
}

impl ScienceOperation {
    #[allow(clippy::too_many_arguments)]
    pub fn new_prepared(
        kind: ScienceOpKind, privacy_profile: SciencePrivacyProfile, actor_identity: ScienceIdentityKind,
        idempotency_key: String, payload_sha256: String, summary: String, exact_effect: String,
        payment_binding: Option<SciencePaymentBinding>,
    ) -> Self {
        let payment_outcome = if payment_binding.is_some() {
            ScienceOutcomeTrack::NotStarted
        } else {
            ScienceOutcomeTrack::NotApplicable
        };
        Self {
            op_id: Uuid::new_v4(), kind, phase: ScienceOpPhase::Prepared, privacy_profile, actor_identity,
            idempotency_key, payload_sha256, summary, exact_effect, approved_by_human: false,
            payment_binding, spend_reservation_id: None, payment_outcome,
            action_outcome: ScienceOutcomeTrack::NotStarted, tx_hash: None, last_error: None,
            updated_at: Utc::now(), target_lab_id: None, stage_id: None, target_visibility: None,
            target_member_id: None, target_role: None, proposed_by: None,
        }
    }
}

/// Authorizes an immutable [`SciencePaymentBinding`] against Cloak's shared [`SpendLedger`].
pub fn authorize_science_payment_quote(
    op: &ScienceOperation, binding: &SciencePaymentBinding, spend_policy: &SpendPolicy,
    spend_ledger: &mut SpendLedger, now: DateTime<Utc>,
) -> Result<Uuid, ScienceError> {
    let network = match binding.chain_id {
        8453 => PaymentNetworkId::Base,
        1 => PaymentNetworkId::Ethereum,
        other => return Err(ScienceError::PaymentBindingMismatch(format!("unsupported science payment chain {other}"))),
    };
    let quote = SpendQuote {
        idempotency_key: op.idempotency_key.clone(), app_id: None, service: "bio-science".into(),
        provider: binding.protocol.clone(), recipient: Some(binding.payee.clone()),
        network: Some(network), expected_chain_id: Some(binding.chain_id), asset: binding.asset.clone(),
        max_micro_usd: binding.max_cost_micro_usd, leaves_this_device: op.summary.clone(),
        funding_kind: SpendFundingKind::WalletPayment,
    };
    match spend_ledger.authorize(&quote, spend_policy, None, None, None, now) {
        SpendDecision::Approved { reservation_id } => Ok(reservation_id),
        SpendDecision::IdempotentReplay { .. } => {
            Err(bad("payment already settled for this operation idempotency key"))
        }
        SpendDecision::Rejected(rej) => Err(ScienceError::PaymentBindingMismatch(rej.to_string())),
    }
}

fn validate_approve_preconditions(
    op: &ScienceOperation, expected_sha: &str, human_ok: bool, via_agent: bool,
) -> Result<(), ScienceError> {
    if via_agent || !human_ok {
        return Err(ScienceError::ApprovalRequired("Human review of exact immutable payload is required.".into()));
    }
    if op.privacy_profile == SciencePrivacyProfile::Legal {
        return Err(ScienceError::LegalNonDelegable("Legal acts require human browser handoff.".into()));
    }
    if op.phase != ScienceOpPhase::Prepared {
        return Err(bad(format!("cannot approve op in phase {:?}", op.phase)));
    }
    if !op.payload_sha256.eq_ignore_ascii_case(expected_sha.trim()) {
        return Err(ScienceError::ApprovalRequired("Staged payload hash changed; re-review first.".into()));
    }
    Ok(())
}

pub struct ScienceOpJournal { path: PathBuf, ops: Vec<ScienceOperation> }
static SCIENCE_BOOT_RECOVERED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

impl ScienceOpJournal {
    fn store(path: PathBuf) -> TypedStore<Vec<ScienceOperation>> { TypedStore::new(path) }
    fn journal_path(data_dir: &Path) -> PathBuf { data_dir.join("science").join("ops-journal.json") }

    fn recover_interrupted_ops(ops: &mut [ScienceOperation]) -> bool {
        let now = Utc::now();
        let mut changed = false;
        for op in ops.iter_mut() {
            match op.phase {
                ScienceOpPhase::PaymentSigned | ScienceOpPhase::Dispatched => {
                    op.phase = ScienceOpPhase::Reconciling;
                    op.payment_outcome = ScienceOutcomeTrack::Uncertain;
                    op.action_outcome = ScienceOutcomeTrack::Uncertain;
                    op.last_error = Some("Interrupted in flight; reconciling before retry.".into());
                    op.updated_at = now;
                    changed = true;
                }
                ScienceOpPhase::ChallengeRequested => {
                    op.phase = if op.spend_reservation_id.is_some() {
                        op.payment_outcome = ScienceOutcomeTrack::Uncertain;
                        ScienceOpPhase::Reconciling
                    } else {
                        op.last_error = Some("Interrupted before signing; safe to cancel.".into());
                        ScienceOpPhase::Failed
                    };
                    op.updated_at = now;
                    changed = true;
                }
                ScienceOpPhase::Prepared
                | ScienceOpPhase::Approved
                | ScienceOpPhase::Reconciling
                | ScienceOpPhase::Completed
                | ScienceOpPhase::Failed
                | ScienceOpPhase::Cancelled => {}
            }
        }
        changed
    }

    pub fn recover_once_per_boot(data_dir: &Path) -> Result<(), ScienceError> {
        storage::recover_once_per_boot(&SCIENCE_BOOT_RECOVERED, data_dir, || Self::open(data_dir).map(|_| ()))
    }

    pub fn open(data_dir: &Path) -> Result<Self, ScienceError> {
        let path = Self::journal_path(data_dir);
        let (ops, _) = Self::store(path.clone())
            .read_or_reconcile(|ops| Self::recover_interrupted_ops(ops))
            .map_err(jerr)?;
        storage::mark_boot_recovered(&SCIENCE_BOOT_RECOVERED, data_dir);
        Ok(Self { path, ops })
    }

    pub fn open_live(data_dir: &Path) -> Result<Self, ScienceError> {
        let path = Self::journal_path(data_dir);
        let ops = Self::store(path.clone()).load_read_only().map_err(jerr)?;
        Ok(Self { path, ops })
    }

    pub fn list(&self) -> &[ScienceOperation] { &self.ops }
    pub fn get(&self, op_id: Uuid) -> Option<&ScienceOperation> { self.ops.iter().find(|o| o.op_id == op_id) }
    fn require_op(&self, op_id: Uuid) -> Result<ScienceOperation, ScienceError> {
        self.get(op_id).cloned().ok_or_else(|| bad(format!("op {op_id} not found")))
    }

    fn mutate_locked<R>(
        &mut self,
        f: impl FnOnce(&mut Vec<ScienceOperation>) -> Result<(bool, R), ScienceError>,
    ) -> Result<R, ScienceError> {
        let (merged, saved) = Self::store(self.path.clone())
            .mutate_typed(f, |e| ScienceError::UnsafePath(e.to_string()), jerr)?;
        self.ops = merged;
        Ok(saved)
    }

    fn mutate_op_locked(
        &mut self,
        op_id: Uuid,
        f: impl FnOnce(&mut ScienceOperation) -> Result<bool, ScienceError>,
    ) -> Result<ScienceOperation, ScienceError> {
        self.mutate_locked(|cur| {
            let slot = cur.iter_mut().find(|x| x.op_id == op_id).ok_or_else(|| bad(format!("op {op_id} not found")))?;
            let changed = f(slot)?;
            Ok((changed, slot.clone()))
        })
    }

    pub fn upsert(&mut self, op: ScienceOperation) -> Result<ScienceOperation, ScienceError> {
        self.mutate_locked(|cur| {
            if let Some(slot) = cur.iter_mut().find(|x| x.op_id == op.op_id) {
                *slot = op.clone();
            } else if let Some(existing) = cur.iter().find(|x| {
                x.idempotency_key == op.idempotency_key
                    && !matches!(x.phase, ScienceOpPhase::Failed | ScienceOpPhase::Cancelled)
            }) {
                return Ok((false, existing.clone()));
            } else {
                cur.insert(0, op.clone());
            }
            Ok((true, op))
        })
    }

    pub fn approve_op(
        &mut self, op_id: Uuid, expected_sha: &str, human_ok: bool, via_agent: bool,
    ) -> Result<ScienceOperation, ScienceError> {
        if via_agent || !human_ok {
            return Err(ScienceError::ApprovalRequired("Human review of exact immutable payload is required.".into()));
        }
        let expected_clean = expected_sha.trim().to_string();
        self.mutate_op_locked(op_id, |op| {
            validate_approve_preconditions(op, &expected_clean, human_ok, via_agent)?;
            op.approved_by_human = true;
            op.phase = ScienceOpPhase::Approved;
            op.updated_at = Utc::now();
            Ok(true)
        })
    }

    pub fn cancel_op(&mut self, op_id: Uuid, spend_ledger: Option<&mut SpendLedger>) -> Result<ScienceOperation, ScienceError> {
        self.mutate_op_locked(op_id, |op| {
            if matches!(op.phase, ScienceOpPhase::Completed | ScienceOpPhase::Failed | ScienceOpPhase::Cancelled) {
                return Ok(false);
            }
            if matches!(op.phase, ScienceOpPhase::PaymentSigned | ScienceOpPhase::Dispatched) {
                return Err(bad("cannot cancel in-flight operation; reconcile first"));
            }
            if let (Some(res_id), Some(ledger)) = (op.spend_reservation_id, spend_ledger) {
                let _ = ledger.reconcile_reservation(res_id, None, None, None, true);
            }
            op.phase = ScienceOpPhase::Cancelled;
            op.action_outcome = ScienceOutcomeTrack::Failed;
            op.updated_at = Utc::now();
            Ok(true)
        })
    }

    pub fn reconcile_op(
        &mut self, op_id: Uuid, remote_completed: Option<bool>, tx_hash: Option<String>,
        via_mcp: bool, spend_ledger: Option<&mut SpendLedger>,
    ) -> Result<ScienceOperation, ScienceError> {
        self.mutate_op_locked(op_id, |op| {
            if op.phase == ScienceOpPhase::Prepared {
                return Err(ScienceError::ApprovalRequired("cannot reconcile unapproved Prepared op".into()));
            }
            if via_mcp && !matches!(
                op.phase,
                ScienceOpPhase::ChallengeRequested | ScienceOpPhase::PaymentSigned
                    | ScienceOpPhase::Dispatched | ScienceOpPhase::Reconciling
            ) {
                return Err(ScienceError::ApprovalRequired(format!("cannot reconcile op in {:?} via MCP", op.phase)));
            }
            if matches!(op.phase, ScienceOpPhase::Completed | ScienceOpPhase::Failed | ScienceOpPhase::Cancelled) {
                return Ok(false);
            }
            let pay = |t| if op.payment_binding.is_some() { t } else { ScienceOutcomeTrack::NotApplicable };
            match remote_completed {
                Some(true) => {
                    if let (Some(res_id), Some(ledger)) = (op.spend_reservation_id, spend_ledger) {
                        let amt = op.payment_binding.as_ref().map(|b| b.max_cost_micro_usd);
                        let _ = ledger.reconcile_reservation(res_id, amt, None, tx_hash.clone(), false);
                    }
                    op.phase = ScienceOpPhase::Completed;
                    op.payment_outcome = pay(ScienceOutcomeTrack::Confirmed);
                    op.action_outcome = ScienceOutcomeTrack::Confirmed;
                    op.tx_hash = tx_hash.or(op.tx_hash.clone());
                    op.last_error = None;
                }
                Some(false) => {
                    if let (Some(res_id), Some(ledger)) = (op.spend_reservation_id, spend_ledger) {
                        let _ = ledger.reconcile_reservation(res_id, None, None, None, true);
                    }
                    op.phase = ScienceOpPhase::Failed;
                    op.payment_outcome = pay(ScienceOutcomeTrack::Failed);
                    op.action_outcome = ScienceOutcomeTrack::Failed;
                }
                None => {
                    op.phase = ScienceOpPhase::Reconciling;
                    op.payment_outcome = pay(ScienceOutcomeTrack::Uncertain);
                    op.action_outcome = ScienceOutcomeTrack::Uncertain;
                }
            }
            op.updated_at = Utc::now();
            Ok(true)
        })
    }
}

pub fn reject_any_symlink_in_path(path: &Path) -> Result<(), ScienceError> {
    reject_symlink_path(path).map_err(|e| ScienceError::UnsafePath(e.to_string()))?;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| ScienceError::UnsafePath(format!("cannot inspect {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(ScienceError::UnsafePath(format!("symlink rejected at {}", path.display())));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisclosurePreview {
    pub destination: String,
    pub privacy_profile: SciencePrivacyProfile,
    pub payload_sha256: String,
    pub byte_len: usize,
    pub exact_preview: String,
    pub leak_scan: ArtifactLeakScan,
    pub metadata_scrubbed: Option<MetadataScrubReport>,
    pub reversible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedSciencePayload {
    pub stage_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lab_id: Option<String>,
    pub file_name: String,
    pub staged_path: PathBuf,
    pub size_bytes: usize,
    pub frozen_sha256: String,
    pub disclosure: DisclosurePreview,
    pub ready_for_review: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn stage_science_payload(
    data_dir: &Path, destination: &str, privacy_profile: SciencePrivacyProfile,
    source_path: Option<&Path>, inline_bytes: Option<&[u8]>, file_name: &str, mime_type: &str,
    is_remote: bool, private_terms: &[String], private_corpus: &[(String, String)], reversible: bool,
) -> Result<StagedSciencePayload, ScienceError> {
    if is_remote && source_path.is_some() {
        return Err(ScienceError::RemoteHostPathForbidden(
            "Remote MCP leases cannot pass host sourcePath; use inlineContent.".into(),
        ));
    }
    let raw = match (source_path, inline_bytes) {
        (Some(path), None) => {
            reject_any_symlink_in_path(path)?;
            read_safe_mcp_staging_bytes(data_dir, path, MAX_LOCAL_SCIENCE_STAGE_BYTES, false)
                .map_err(|e| match e {
                    crate::taskmarket::TaskmarketError::AuthorizationDenied(m) => ScienceError::UnsafePath(m),
                    other => bad(other.to_string()),
                })?.1
        }
        (None, Some(bytes)) if bytes.len() <= MAX_REMOTE_SCIENCE_INLINE_BYTES => bytes.to_vec(),
        (None, Some(_)) => return Err(bad(format!("inline payload exceeds {MAX_REMOTE_SCIENCE_INLINE_BYTES} byte cap"))),
        _ => return Err(bad("provide sourcePath or inlineContent")),
    };
    let (clean, scrub_report) = scrub_deliverable_metadata(&raw, mime_type, file_name);
    let leak_scan = scan_for_disclosure(&clean, private_terms, private_corpus);
    let frozen_sha256 = sha256_hex_bytes(&clean);
    let stage_id = Uuid::new_v4().to_string();
    let safe_name: String = file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let staged_path = data_dir.join("science").join("staging").join(format!("{stage_id}-{safe_name}"));
    storage::write_owner_only_atomically(&staged_path, &clean).map_err(jerr)?;
    let exact_preview = String::from_utf8(clean.iter().copied().take(4_000).collect())
        .unwrap_or_else(|_| format!("<binary {} bytes · sha256:{frozen_sha256}>", clean.len()));
    Ok(StagedSciencePayload {
        stage_id, lab_id: None, file_name: file_name.into(), staged_path, size_bytes: clean.len(),
        frozen_sha256: frozen_sha256.clone(), ready_for_review: leak_clean(&leak_scan),
        disclosure: DisclosurePreview {
            destination: destination.into(), privacy_profile, payload_sha256: frozen_sha256,
            byte_len: clean.len(), exact_preview, leak_scan, metadata_scrubbed: Some(scrub_report), reversible,
        },
    })
}

// --- Bio Literature Safety Boundary & OpenLabs Read-Only Discovery ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BiosResearchMode { LiteratureEvidenceOnly }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LiteratureQueryKind { Papers, Patents, ClinicalTrials, PublicDatabase, EvidenceSynthesis }

impl LiteratureQueryKind {
    pub fn parse(raw: &str) -> Result<Self, ScienceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "papers" | "literature" => Ok(Self::Papers),
            "patents" => Ok(Self::Patents),
            "clinicaltrials" | "clinical_trials" | "trials" => Ok(Self::ClinicalTrials),
            "publicdatabase" | "public_database" => Ok(Self::PublicDatabase),
            "evidencesynthesis" | "evidence_synthesis" | "synthesis" => Ok(Self::EvidenceSynthesis),
            other => Err(ScienceError::ScientificSafetyBoundaryViolation(format!(
                "unsupported BIOS queryKind '{other}'; literature/evidence only"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BioResearchRequest {
    pub question: String,
    pub query_kind: String,
    #[serde(default)]
    pub raw_capability_override: Option<String>,
}

const DISALLOWED_BIO_CAPABILITIES: &[&str] = &[
    "binder design", "design_binder", "protein design", "de novo protein",
    "sequence optimization", "optimize_sequence", "wet-lab", "wet lab", "wetlab",
    "protocol execution", "synthesis order", "dna synthesis", "rna synthesis",
    "pathogen", "virulence", "gain of function", "run_bios_tool", "execute_contract", "bio-design",
];

fn check_disallowed_bio_text(text: &str) -> Result<(), ScienceError> {
    let low = text.to_ascii_lowercase();
    if let Some(term) = DISALLOWED_BIO_CAPABILITIES.iter().find(|t| low.contains(**t)) {
        return Err(ScienceError::ScientificSafetyBoundaryViolation(format!(
            "blocked by strict literature-only safety boundary (matched '{term}')"
        )));
    }
    Ok(())
}

pub fn validate_scientific_safety_request(req: &BioResearchRequest) -> Result<LiteratureQueryKind, ScienceError> {
    if let Some(ref raw) = req.raw_capability_override && !raw.trim().is_empty() {
        return Err(ScienceError::ScientificSafetyBoundaryViolation(format!(
            "generic BIOS tool/capability override '{raw}' is permanently forbidden"
        )));
    }
    let kind = LiteratureQueryKind::parse(&req.query_kind)?;
    let q = req.question.trim();
    if q.is_empty() { return Err(bad("research question is required")); }
    check_disallowed_bio_text(q)?;
    Ok(kind)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenLabsProject {
    pub project_id: String,
    pub title: String,
    pub hypothesis_summary: String,
    pub evidence_state: EvidenceState,
    pub citation_count: u32,
    pub browser_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosResearchResult {
    pub research_id: String,
    pub mode: BiosResearchMode,
    pub query_kind: LiteratureQueryKind,
    pub question: String,
    pub synthesis_markdown: String,
    pub author_identity: String,
    pub peer_review_status: String,
    pub correctness_assessment: String,
    pub citations: Vec<String>,
}

pub fn build_research_disclosure_preview(
    req: &BioResearchRequest, private_terms: &[String],
) -> Result<DisclosurePreview, ScienceError> {
    let kind = validate_scientific_safety_request(req)?;
    let exact = format!("mode=literatureEvidenceOnly\nqueryKind={kind:?}\nquestion={}", req.question.trim());
    let payload_sha256 = sha256_hex_bytes(exact.as_bytes());
    let byte_len = exact.len();
    let leak_scan = scan_for_disclosure(exact.as_bytes(), private_terms, &[]);
    Ok(DisclosurePreview {
        destination: "BIOS Literature Evidence API (Phase 2 — preview only in Release Cut 1)".into(),
        privacy_profile: SciencePrivacyProfile::ResearchNetwork,
        payload_sha256, byte_len, exact_preview: exact, leak_scan, metadata_scrubbed: None, reversible: false,
    })
}

pub trait BioAdapter: Send + Sync {
    fn fetch_openlabs(&self, query: &str) -> Result<Vec<OpenLabsProject>, ScienceError>;
}

pub struct CachedReadOnlyBioAdapter;

impl BioAdapter for CachedReadOnlyBioAdapter {
    fn fetch_openlabs(&self, query: &str) -> Result<Vec<OpenLabsProject>, ScienceError> {
        let q = query.trim().to_ascii_lowercase();
        Ok(baseline_openlabs_catalog().into_iter().filter(|p| {
            q.is_empty() || p.title.to_ascii_lowercase().contains(&q) || p.hypothesis_summary.to_ascii_lowercase().contains(&q)
        }).collect())
    }
}

/// Validates an OpenLabs browser handoff URL against exact verified origin `https://openlabs.bio.xyz`.
/// Rejects legacy `openlabs.bio`, lookalike hosts, embedded credentials, custom ports, fragments,
/// and path traversal without following redirects.
pub fn validate_openlabs_browser_url(raw: &str) -> Result<reqwest::Url, ScienceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2_048 || trimmed.bytes().any(|b| b.is_ascii_control()) || trimmed.contains('\\') {
        return Err(bad("OpenLabs URL is empty, too long, or contains disallowed characters."));
    }
    let lowered = trimmed.to_ascii_lowercase();
    if ["%2e", "%2f", "%5c"].iter().any(|p| lowered.contains(p)) {
        return Err(bad("OpenLabs URL contains disallowed percent-encoded path characters."));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| bad(format!("OpenLabs URL could not be parsed: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(bad("OpenLabs URL must use https://."));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(bad("OpenLabs URL must not include embedded credentials."));
    }
    if parsed.port().is_some() {
        return Err(bad("OpenLabs URL must not specify a custom port."));
    }
    if parsed.fragment().is_some() {
        return Err(bad("OpenLabs URL must not include a fragment."));
    }
    match parsed.host_str() {
        Some(host) if host == OPENLABS_HOST => {}
        Some(host) if host.eq_ignore_ascii_case(LEGACY_OPENLABS_HOST) || host.eq_ignore_ascii_case("www.openlabs.bio") => {
            return Err(bad(
                "Legacy openlabs.bio destination is obsolete; review and update to https://openlabs.bio.xyz.",
            ));
        }
        other => {
            return Err(bad(format!(
                "OpenLabs URL host {:?} is not the verified origin {OPENLABS_HOST}.",
                other.unwrap_or("")
            )));
        }
    }
    let path = parsed.path();
    if !path.starts_with('/') || path.contains("..") || path.contains("//") {
        return Err(bad("OpenLabs URL path is not permitted."));
    }
    Ok(parsed)
}

/// Returns true when `raw` points to the obsolete `openlabs.bio` host.
pub fn is_legacy_openlabs_url(raw: &str) -> bool {
    reqwest::Url::parse(raw.trim()).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).is_some_and(
        |h| h == LEGACY_OPENLABS_HOST || h == "www.openlabs.bio",
    )
}

/// Returns human-readable `(status, counts, metadata_note)` lines for a `DisclosurePreview`.
pub fn format_disclosure_summary(p: &DisclosurePreview) -> (&'static str, String, Option<String>) {
    let s = &p.leak_scan;
    let status = if s.binary_unscanned {
        "Binary content could not be scanned. Keep this file local."
    } else if leak_clean(s) {
        "No matches found. Review the contents before sharing."
    } else {
        "Remove flagged content and scan again."
    };
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let bytes = if p.byte_len < 1_024 {
        format!("{} B", p.byte_len)
    } else if p.byte_len < 1_048_576 {
        format!("{:.1} KiB", p.byte_len as f64 / 1_024.0)
    } else {
        format!("{:.1} MiB", p.byte_len as f64 / 1_048_576.0)
    };
    let counts = format!(
        "{bytes} · {} · {} · {}",
        plural(s.secret_count, "secret", "secrets"),
        plural(s.pii_count, "personal detail", "personal details"),
        plural(s.private_term_hits.len(), "private term match", "private term matches"),
    );
    let meta = p.metadata_scrubbed.as_ref().map(|m| {
        if let Some(w) = &m.warning {
            w.clone()
        } else if m.scrubbed {
            format!("Removed metadata · {}", m.removed_fields.join(", "))
        } else {
            format!("No metadata removed · {}", m.format)
        }
    });
    (status, counts, meta)
}

/// Returns true when a persisted OpenLabs operation matches a clean draft bound to `https://openlabs.bio.xyz`.
pub fn openlabs_op_is_verified(op: &ScienceOperation, drafts: &[OpenLabsPostDraft]) -> bool {
    op.exact_effect.contains(OPENLABS_ORIGIN)
        && drafts.iter().any(|d| {
            op.stage_id.as_ref() == Some(&d.draft_id)
                && d.frozen_sha256 == op.payload_sha256
                && d.ready_for_review
                && leak_clean(&d.disclosure.leak_scan)
                && validate_openlabs_browser_url(&d.browser_url).is_ok()
        })
}

/// Returns true when `draft_id` already has a non-terminal review operation queued.
pub fn openlabs_draft_has_active_op(draft_id: &str, ops: &[ScienceOperation]) -> bool {
    ops.iter().any(|op| {
        op.stage_id.as_deref() == Some(draft_id)
            && !matches!(op.phase, ScienceOpPhase::Cancelled | ScienceOpPhase::Failed)
    })
}

/// Validates external Bio/Molecule/OpenLabs browser URLs: requires HTTPS, no embedded
/// credentials, no custom port, no fragments, and rejects legacy `openlabs.bio` / lookalikes.
pub fn is_safe_bio_browser_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2_048 || trimmed.bytes().any(|b| b.is_ascii_control()) || trimmed.contains('\\') {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else { return false };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some()
        || parsed.port().is_some() || parsed.fragment().is_some()
    {
        return false;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else { return false };
    if host.contains("openlabs") && host != OPENLABS_HOST {
        return false;
    }
    let path = parsed.path();
    path.starts_with('/') && !path.contains("..") && !path.contains("//")
}

/// Returns true when a persisted OpenLabs draft still carries a legacy or unverified browser URL.
pub fn openlabs_draft_needs_destination_review(draft: &OpenLabsPostDraft) -> bool {
    validate_openlabs_browser_url(&draft.browser_url).is_err()
}

pub fn baseline_openlabs_catalog() -> Vec<OpenLabsProject> {
    [
        ("ol-longevity-senolytics-2026", "Comparative Senolytic Biomarker Meta-Analysis",
         "Systematic literature synthesis comparing phase-2 clinical trial biomarker endpoints across open cohorts.", 14),
        ("ol-neuro-proteomics-index", "Open Proteomics Reproducibility Index",
         "Bibliographic audit of open-access mass-spectrometry datasets and metadata provenance standards.", 9),
    ].into_iter().map(|(id, title, hyp, cites)| OpenLabsProject {
        project_id: id.into(), title: title.into(), hypothesis_summary: hyp.into(),
        evidence_state: EvidenceState::Documented, citation_count: cites, browser_url: OPENLABS_ORIGIN.into(),
    }).collect()
}

// --- Molecule Labs Honest Non-ZK Data Room & Legal/Onchain Separation ---

pub trait MoleculeEnvelope: Send + Sync {
    fn scheme_id(&self) -> &'static str;
    fn is_upstream_verified(&self) -> bool;
    fn seal_for_lab(&self, plaintext: &[u8], lab_id: &str, recipients: &[String]) -> Result<Vec<u8>, ScienceError>;
    fn open_from_lab(&self, ciphertext: &[u8], credential_id: &str) -> Result<Zeroizing<Vec<u8>>, ScienceError>;
}

pub struct UnverifiedProtocolEnvelope;

impl MoleculeEnvelope for UnverifiedProtocolEnvelope {
    fn scheme_id(&self) -> &'static str { "unverified-molecule-envelope-pending-upstream-spec" }
    fn is_upstream_verified(&self) -> bool { false }
    fn seal_for_lab(&self, _: &[u8], _: &str, _: &[String]) -> Result<Vec<u8>, ScienceError> {
        Err(ScienceError::UpstreamCryptoSpecRequired(
            "Molecule Labs upstream envelope cipher & key-service spec not verified; refusing to invent encryption.".into(),
        ))
    }
    fn open_from_lab(&self, _: &[u8], _: &str) -> Result<Zeroizing<Vec<u8>>, ScienceError> {
        Err(ScienceError::UpstreamCryptoSpecRequired(
            "Molecule Labs upstream envelope decryption requires verified protocol specification.".into(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileVisibility { #[default] LocalConfidential, Public, PrivateEncryptedLocally }

impl FileVisibility {
    pub fn from_remote_metadata(remote_vis: Option<&str>, enc_verified: bool, scheme: Option<&str>) -> (Self, &'static str, bool) {
        match remote_vis.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("public") => (Self::Public, MOLECULE_PUBLIC_LABEL, false),
            Some("private" | "privateencryptedlocally") if enc_verified && scheme.is_some_and(|s| !s.trim().is_empty()) => {
                (Self::PrivateEncryptedLocally, MOLECULE_PRIVATE_ENCRYPTED_LABEL, true)
            }
            Some("private" | "privateencryptedlocally") => (Self::LocalConfidential, MOLECULE_PRIVATE_UNENCRYPTED_LABEL, false),
            _ => (Self::LocalConfidential, MOLECULE_LOCAL_CONFIDENTIAL_LABEL, false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoleculeRole { Owner, Contributor, Viewer, AgentContributor }

impl MoleculeRole {
    pub fn parse_delegable_target(raw: &str) -> Result<Self, ScienceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "contributor" => Ok(Self::Contributor),
            "viewer" => Ok(Self::Viewer),
            "agentcontributor" | "agent_contributor" => Ok(Self::AgentContributor),
            "owner" => Err(ScienceError::LegalNonDelegable("Lab ownership transfer is strictly non-delegable to agents.".into())),
            other => Err(bad(format!("unknown Molecule role '{other}'"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoleculeLab {
    pub lab_id: String,
    pub name: String,
    pub category: String,
    pub summary: String,
    pub chain_id: u64,
    pub contract_address: String,
    pub evidence_state: EvidenceState,
    pub privacy_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabFileEntry {
    pub file_id: String,
    pub lab_id: String,
    pub path: String,
    pub version: u32,
    pub size_bytes: u64,
    pub content_sha256: String,
    pub visibility: FileVisibility,
    pub encrypted_locally: bool,
    pub is_zero_knowledge: bool,
    pub encryption_label: String,
    pub agent_contribution_badge: Option<String>,
}

pub fn baseline_molecule_labs() -> Vec<MoleculeLab> {
    [
        ("mol-local-draft-lab", "Local Research Data Room (Draft)", "localDraft",
         "Local confidential research bibliography and staged upload room (zero outbound in LocalOnly).",
         "0xECdF4f05384056507485C90aeAb0a83268760D6E",
         "Unknown files default to Local confidential. Private encrypted files involve Molecule's key service and are NOT zero-knowledge."),
        ("mol-watched-base-lab-01", "Watched Public Base Lab (Observed)", "watchedPublic",
         "Read-only observation of Base Labs contracts observed Nov 12, 2026 (uncorroborated registry).",
         "0x9F96027eeAFb9ad5F2b5d7043B36Ee96B2EeBE92",
         "Read-only contract observation until corroborated against an official Molecule deployment registry."),
    ].into_iter().map(|(id, name, cat, sum, addr, note)| MoleculeLab {
        lab_id: id.into(), name: name.into(), category: cat.into(), summary: sum.into(),
        chain_id: 8453, contract_address: addr.into(), evidence_state: EvidenceState::SourceObserved, privacy_note: note.into(),
    }).collect()
}

pub fn baseline_lab_files(lab_id: &str) -> Vec<LabFileEntry> {
    let mk = |fid: &str, p: &str, sz: u64, sha: &str, vis: Option<&str>, badge: Option<&str>| {
        let (visibility, label, encrypted_locally) = FileVisibility::from_remote_metadata(vis, false, None);
        LabFileEntry {
            file_id: fid.into(), lab_id: lab_id.into(), path: p.into(), version: 1, size_bytes: sz,
            content_sha256: sha.into(), visibility, encrypted_locally, is_zero_knowledge: false,
            encryption_label: label.into(), agent_contribution_badge: badge.map(str::to_string),
        }
    };
    if lab_id == "mol-local-draft-lab" {
        return vec![
            mk("file-bib-001", "bibliography/senolytics-evidence-table.md", 1_420,
               "b1946ac92492d2347c6235b4d2611184b1946ac92492d2347c6235b4d2611184",
               None, Some("Agent Contribution · Literature Synthesis Agent")),
            mk("file-notes-002", "notes/unverified-private-example.md", 512,
               "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae", Some("private"), None),
        ];
    }
    vec![mk("file-pub-001", "README.md", 256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", Some("public"), None)]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenLabsPostDraft {
    pub draft_id: String,
    pub title: String,
    pub body: String,
    pub citations: Vec<String>,
    pub frozen_sha256: String,
    pub ready_for_review: bool,
    pub disclosure: DisclosurePreview,
    pub browser_url: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BioLaunchListing {
    pub launch_id: String,
    pub name: String,
    pub thesis_summary: String,
    pub funding_status: String,
    pub chain_id: u64,
    pub contract_address: String,
    pub evidence_state: EvidenceState,
    pub write_supported: bool,
    pub watched: bool,
    pub browser_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabRoleAssignment {
    pub lab_id: String,
    pub member_id: String,
    pub role: MoleculeRole,
    pub assigned_by: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabFileRevision {
    pub version: u32,
    pub content_sha256: String,
    pub size_bytes: u64,
    pub author_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_contribution_badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_model_provenance: Option<String>,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabProvenanceRecord {
    pub file_id: String,
    pub lab_id: String,
    pub path: String,
    pub latest_version: u32,
    pub author_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_contribution_badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_model_provenance: Option<String>,
    pub citations: Vec<String>,
    pub revisions: Vec<LabFileRevision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnchainIpState {
    pub protocol: String,
    pub chain_id: u64,
    pub chain_name: String,
    pub contract_name: String,
    pub contract_address: String,
    pub eip55_verified: bool,
    pub evidence_state: EvidenceState,
    pub write_supported: bool,
    pub observed_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegalRightsNotice {
    pub rights_interpretation: String,
    pub computes_patent_ownership_pct: bool,
    pub agent_can_accept_legal_terms: bool,
    pub ownership_warning: String,
    pub browser_handoff_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoleculeTokenizationInspection {
    pub target_id: String,
    pub title: String,
    pub onchain_state: OnchainIpState,
    pub legal_rights: LegalRightsNotice,
}

pub fn baseline_launch_listings() -> Vec<BioLaunchListing> {
    [
        ("bio-launch-senolytics-meta", "Senolytic Biomarker Replication Initiative",
         "Open meta-analysis & biomarker harmonization for published senolytic phase-2 clinical endpoints (science-first discovery).",
         "Read-only preview · Funding writes disabled until contracts are Live-verified",
         "0xECdF4f05384056507485C90aeAb0a83268760D6E"),
        ("bio-launch-proteomics-open", "Open Proteomics Reference Commons",
         "Public bibliographic index and open-access mass-spectrometry reproducibility benchmarks.",
         "Read-only preview · Browser handoff only",
         "0x9F96027eeAFb9ad5F2b5d7043B36Ee96B2EeBE92"),
    ].into_iter().map(|(id, name, thesis, status, addr)| BioLaunchListing {
        launch_id: id.into(), name: name.into(), thesis_summary: thesis.into(), funding_status: status.into(),
        chain_id: 8453, contract_address: addr.into(), evidence_state: EvidenceState::SourceObserved,
        write_supported: false, watched: false, browser_url: "https://app.bio.xyz".into(),
    }).collect()
}

pub fn baseline_tokenization_inspections() -> Vec<MoleculeTokenizationInspection> {
    [
        ("mol-base-labs-8453", "Molecule Base Labs (OclTokenizer · Chain 8453)", "base-labs", 8453, "Base",
         "OclTokenizer", "0x62F532C3f563D974deEc103AAb8cC597f4f9c84E", true, EvidenceState::SourceObserved,
         "Third-party observed Base Labs tokenizer (Nov 12, 2026); strictly read-only \
          until corroborated by an official Molecule deployment registry."),
        ("mol-legacy-ipnft-1", "Legacy Molecule IP-NFT (Ethereum · Chain 1)", "legacy-ipnft", 1, "Ethereum",
         "IP-NFT", "0xcaD88677CA87a7815728C72D74B4ff4982d54Fc1", true, EvidenceState::Documented,
         "Documented in official Molecule repository; read-only inspection with human browser handoff for legal/tokenization actions."),
        ("mol-legacy-crowdsale-1", "Legacy Molecule Crowdsale (Ethereum · Chain 1)", "legacy-ipnft", 1, "Ethereum",
         "Crowdsale", "0xf0a8d23f38e9cbbe01c4ed37f23bd519b65bc6c2", false, EvidenceState::Documented,
         "Documented lowercase address pending official EIP-55 checksum corroboration; read-only."),
    ].into_iter().map(|(id, title, proto, cid, cname, contract, addr, eip55, ev, summary)| MoleculeTokenizationInspection {
        target_id: id.into(), title: title.into(),
        onchain_state: OnchainIpState {
            protocol: proto.into(), chain_id: cid, chain_name: cname.into(), contract_name: contract.into(),
            contract_address: addr.into(), eip55_verified: eip55, evidence_state: ev,
            write_supported: false, observed_summary: summary.into(),
        },
        legal_rights: LegalRightsNotice {
            rights_interpretation: RIGHTS_INTERPRETATION_NOT_COMPUTED.into(),
            computes_patent_ownership_pct: false, agent_can_accept_legal_terms: false,
            ownership_warning: LEGAL_OWNERSHIP_WARNING.into(), browser_handoff_url: "https://app.molecule.xyz".into(),
        },
    }).collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScienceWorkspaceSnapshot {
    pub network_gate: ScienceNetworkGate,
    pub bios_mode: BiosResearchMode,
    pub envelope_verified: bool,
    pub rights_interpretation: &'static str,
    pub computes_patent_ownership_pct: bool,
    pub identities: Vec<ScienceIdentityStatus>,
    pub openlabs: Vec<OpenLabsProject>,
    pub openlabs_drafts: Vec<OpenLabsPostDraft>,
    pub cached_research: Vec<BiosResearchResult>,
    pub labs: Vec<MoleculeLab>,
    pub launches: Vec<BioLaunchListing>,
    pub tokenization: Vec<MoleculeTokenizationInspection>,
    pub contracts: Vec<ContractManifestEntry>,
    pub operations: Vec<ScienceOperation>,
}

pub struct ScienceController {
    data_dir: PathBuf,
    pub config: ScienceRuntimeConfig,
    adapter: Arc<dyn BioAdapter>,
}

impl ScienceController {
    pub fn open(data_dir: &Path) -> Result<Self, ScienceError> {
        let config = load_json_or_default(&data_dir.join("science").join("config.json"));
        Ok(Self { data_dir: data_dir.to_path_buf(), config, adapter: Arc::new(CachedReadOnlyBioAdapter) })
    }

    pub fn with_adapter(mut self, adapter: Arc<dyn BioAdapter>) -> Self { self.adapter = adapter; self }
    fn store<T: Serialize + DeserializeOwned + Default>(&self, file: &str) -> TypedStore<T> {
        TypedStore::new(self.data_dir.join("science").join(file))
    }
    fn load_store<T: Serialize + DeserializeOwned + Default>(&self, file: &str) -> T {
        self.store::<T>(file).load_read_only().unwrap_or_default()
    }
    fn mutate_store<T: Serialize + DeserializeOwned + Default, R>(
        &self, file: &str, f: impl FnOnce(&mut T) -> R,
    ) -> Result<R, ScienceError> {
        self.store::<T>(file).mutate(|v| Ok(f(v))).map_err(jerr)
    }
    fn clean_actor(raw: Option<&str>) -> Option<String> {
        raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
    }
    fn clean_citations(citations: Vec<String>) -> Vec<String> {
        citations.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).take(50).collect()
    }
    fn find_identity(&self, kind: ScienceIdentityKind) -> Result<ScienceIdentityStatus, ScienceError> {
        self.identities().into_iter().find(|i| i.kind == kind).ok_or_else(|| bad("identity status missing"))
    }

    pub fn sync_runtime_gate(&mut self, sp: SecurityProfile, offline: bool, port: Option<u16>, unix: Option<String>) {
        self.config.security_profile = sp;
        self.config.offline_session_enforced = offline;
        self.config.tor_socks_port = port;
        self.config.tor_socks_unix_path = unix;
    }

    pub fn network_gate(&self) -> ScienceNetworkGate {
        ScienceNetworkGate::evaluate(
            self.config.security_profile, self.config.offline_session_enforced, self.config.privacy_profile,
            self.config.require_tor, self.config.tor_socks_port, self.config.tor_socks_unix_path.as_deref(),
            self.config.allow_anon_public_reads,
        )
    }

    pub fn save_config(&self) -> Result<(), ScienceError> {
        save_json_atomic(&self.data_dir.join("science").join("config.json"), &self.config)
    }

    pub fn identities(&self) -> Vec<ScienceIdentityStatus> {
        ScienceIdentityKind::ALL.into_iter().map(|kind| {
            let (configured, configured_hint) = match kind.seal_filename() {
                None => (true, Some("Touch ID / macOS user".into())),
                Some(file) => {
                    let path = self.data_dir.join("science").join(file);
                    if reject_symlink_path(&path).is_ok() && path.is_file() {
                        let hint = read_bounded_json::<SealedScienceIdentityRecord>(&path, 16_384)
                            .ok().flatten()
                            .map(|r| format!("Saved {}", r.updated_at.format("%Y-%m-%d")))
                            .unwrap_or_else(|| "Saved locally".into());
                        (true, Some(hint))
                    } else { (false, None) }
                }
            };
            ScienceIdentityStatus {
                kind, label: kind.display_label().into(), configured, isolated: true,
                agent_accessible: false, configured_hint, configurable_in_gui: kind.configurable_in_gui(),
            }
        }).collect()
    }

    pub fn configure_identity(&self, kind: ScienceIdentityKind, raw_secret: &str) -> Result<ScienceIdentityStatus, ScienceError> {
        if !kind.configurable_in_gui() {
            return Err(bad(format!("{} cannot be configured via credential key slot.", kind.display_label())));
        }
        let secret = Zeroizing::new(raw_secret.trim().to_string());
        if secret.is_empty() || secret.len() > MAX_IDENTITY_SECRET_BYTES {
            return Err(bad("credential secret must be 1..=4096 bytes"));
        }
        if secret.chars().any(char::is_control) {
            return Err(bad("credential secret must not contain control characters"));
        }
        let file = kind.seal_filename().ok_or_else(|| bad("missing seal path"))?;
        let sci_dir = self.data_dir.join("science");
        storage::make_owner_only_dir(&sci_dir).map_err(jerr)?;
        let path = sci_dir.join(file);
        reject_symlink_path(&path).map_err(|e| ScienceError::UnsafePath(e.to_string()))?;
        let record = SealedScienceIdentityRecord { kind, secret: secret.as_str().to_string(), updated_at: Utc::now() };
        let encoded = Zeroizing::new(serde_json::to_vec_pretty(&record).map_err(jerr)?);
        storage::write_owner_only_atomically(&path, encoded.as_slice()).map_err(jerr)?;
        self.find_identity(kind)
    }

    pub fn clear_identity(&self, kind: ScienceIdentityKind) -> Result<ScienceIdentityStatus, ScienceError> {
        if !kind.configurable_in_gui() {
            return Err(bad(format!("{} cannot be cleared via credential key slot.", kind.display_label())));
        }
        if let Some(file) = kind.seal_filename() {
            let path = self.data_dir.join("science").join(file);
            reject_symlink_path(&path).map_err(|e| ScienceError::UnsafePath(e.to_string()))?;
            if path.exists() { fs::remove_file(&path).map_err(jerr)?; }
        }
        self.find_identity(kind)
    }

    pub fn snapshot(&self) -> Result<ScienceWorkspaceSnapshot, ScienceError> {
        Ok(ScienceWorkspaceSnapshot {
            network_gate: self.network_gate(), bios_mode: BiosResearchMode::LiteratureEvidenceOnly,
            envelope_verified: UnverifiedProtocolEnvelope.is_upstream_verified(),
            rights_interpretation: RIGHTS_INTERPRETATION_NOT_COMPUTED, computes_patent_ownership_pct: false,
            identities: self.identities(), openlabs: baseline_openlabs_catalog(),
            openlabs_drafts: self.list_openlabs_drafts(), cached_research: self.load_research_cache(),
            labs: self.list_labs(), launches: self.list_launches(),
            tokenization: baseline_tokenization_inspections(), contracts: COMPILED_SCIENCE_CONTRACTS.to_vec(),
            operations: ScienceOpJournal::open_live(&self.data_dir)?.list().to_vec(),
        })
    }

    pub fn search_research(&self, query: &str, limit: usize) -> Result<Vec<OpenLabsProject>, ScienceError> {
        let mut items = if self.network_gate().allowed {
            self.adapter.fetch_openlabs(query)?
        } else {
            CachedReadOnlyBioAdapter.fetch_openlabs(query)?
        };
        items.truncate(limit.clamp(1, 50));
        Ok(items)
    }

    pub fn get_project(&self, project_id: &str) -> Result<OpenLabsProject, ScienceError> {
        self.search_research("", 50)?.into_iter().find(|p| p.project_id == project_id)
            .ok_or_else(|| bad(format!("OpenLabs project '{project_id}' not found")))
    }

    pub fn preview_literature_research(&self, req: &BioResearchRequest) -> Result<Value, ScienceError> {
        let preview = build_research_disclosure_preview(req, &self.config.private_terms)?;
        self.network_gate().ensure_allowed()?;
        Ok(json!({
            "phase": "phase2ReadOnlyDisclosurePreview", "mode": BiosResearchMode::LiteratureEvidenceOnly,
            "disclosurePreview": preview, "remoteExecutionAllowed": false,
            "note": "Exact outgoing query previewed. Live BIOS remote dispatch activates once upstream literature-only endpoints & x402 payee are pinned."
        }))
    }

    pub fn save_research_note(
        &self, question: &str, query_kind: &str, synthesis_markdown: &str,
        citations: Vec<String>, peer_review_status: Option<&str>,
    ) -> Result<BiosResearchResult, ScienceError> {
        let kind = validate_scientific_safety_request(&BioResearchRequest {
            question: question.into(), query_kind: query_kind.into(), raw_capability_override: None,
        })?;
        let synth = synthesis_markdown.trim();
        if synth.len() > 64 * 1024 { return Err(bad("research note synthesis exceeds 64 KiB cap")); }
        check_disallowed_bio_text(synth)?;
        let entry = BiosResearchResult {
            research_id: short_id("bio-res"), mode: BiosResearchMode::LiteratureEvidenceOnly, query_kind: kind,
            question: question.trim().into(),
            synthesis_markdown: if synth.is_empty() {
                "Saved local literature question (pending BIOS synthesis or local review).".into()
            } else { synth.into() },
            author_identity: "Cloak User (Local Notebook)".into(),
            peer_review_status: Self::clean_actor(peer_review_status)
                .unwrap_or_else(|| "Local Draft (Not Peer-Reviewed)".into()),
            correctness_assessment: "Not Evaluated by Cloak".into(),
            citations: Self::clean_citations(citations),
        };
        self.mutate_store::<Vec<BiosResearchResult>, _>("research-cache.json", |list| {
            list.insert(0, entry.clone());
            list.truncate(MAX_LOCAL_RESEARCH_NOTES);
        })?;
        Ok(entry)
    }

    pub fn delete_research_note(&self, research_id: &str) -> Result<bool, ScienceError> {
        self.mutate_store::<Vec<BiosResearchResult>, _>("research-cache.json", |list| {
            let before = list.len();
            list.retain(|r| r.research_id != research_id);
            list.len() < before
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn verify_payment_challenge(
        &self, op_id: Uuid, protocol: &str, chain_id: u64, asset: &str, atomic_amount: &str,
        payee: &str, request_digest: &str, spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger,
        now: DateTime<Utc>,
    ) -> Result<Uuid, ScienceError> {
        let op = ScienceOpJournal::open_live(&self.data_dir)?.require_op(op_id)?;
        if op.phase != ScienceOpPhase::Approved || !op.approved_by_human {
            return Err(ScienceError::ApprovalRequired("Payment execution requires prior human approval.".into()));
        }
        let binding = op.payment_binding.as_ref().ok_or_else(|| {
            ScienceError::PaymentBindingMismatch("operation has no immutable payment binding".into())
        })?;
        binding.verify_against_challenge(protocol, chain_id, asset, atomic_amount, payee, request_digest, now)?;
        verify_manifest_contract(chain_id, payee, true)?;
        authorize_science_payment_quote(&op, binding, spend_policy, spend_ledger, now)
    }

    pub fn get_research_result(&self, research_id: &str) -> Result<BiosResearchResult, ScienceError> {
        self.load_research_cache().into_iter().find(|r| r.research_id == research_id)
            .ok_or_else(|| bad(format!("research result '{research_id}' not found")))
    }

    pub fn list_labs(&self) -> Vec<MoleculeLab> {
        let mut labs = baseline_molecule_labs();
        for lab in self.load_store::<Vec<MoleculeLab>>("local-labs.json") {
            if !labs.iter().any(|x| x.lab_id == lab.lab_id) { labs.push(lab); }
        }
        labs
    }

    pub fn create_local_lab(&self, name: &str, summary: &str) -> Result<MoleculeLab, ScienceError> {
        let (clean_name, clean_summary) = (name.trim(), summary.trim());
        if clean_name.is_empty() || clean_name.len() > 120 { return Err(bad("lab name must be 1..=120 characters")); }
        if clean_summary.len() > 500 { return Err(bad("lab summary must be <= 500 characters")); }
        check_disallowed_bio_text(clean_name)?;
        check_disallowed_bio_text(clean_summary)?;
        let lab = MoleculeLab {
            lab_id: short_id("mol-local"), name: clean_name.into(), category: "localDraft".into(),
            summary: if clean_summary.is_empty() {
                "Local confidential research data room on this Mac (zero outbound in LocalOnly).".into()
            } else { clean_summary.into() },
            chain_id: 8453, contract_address: "0xECdF4f05384056507485C90aeAb0a83268760D6E".into(),
            evidence_state: EvidenceState::SourceObserved,
            privacy_note: "Local confidential room. Private encrypted sync stays blocked until upstream MoleculeEnvelope is verified (never zero-knowledge).".into(),
        };
        self.mutate_store::<Vec<MoleculeLab>, _>("local-labs.json", |list| {
            list.insert(0, lab.clone());
            list.truncate(MAX_LOCAL_LABS);
        })?;
        Ok(lab)
    }

    fn ensure_lab_writable(&self, lab: &MoleculeLab, action: &str) -> Result<(), ScienceError> {
        if lab.category == "localDraft" { return Ok(()); }
        verify_manifest_contract(lab.chain_id, &lab.contract_address, true).map_err(|_| {
            ScienceError::UnverifiedContract(format!(
                "Lab '{}' is a read-only observed Base contract until verified against an official Molecule deployment registry. {action}",
                lab.name
            ))
        })?;
        Ok(())
    }

    pub fn get_lab(&self, lab_id: &str) -> Result<MoleculeLab, ScienceError> {
        self.list_labs().into_iter().find(|l| l.lab_id == lab_id)
            .ok_or_else(|| bad(format!("Molecule Lab '{lab_id}' not found")))
    }

    pub fn list_files(&self, lab_id: &str) -> Result<Vec<LabFileEntry>, ScienceError> {
        let _ = self.get_lab(lab_id)?;
        let mut merged: Vec<LabFileEntry> = self.load_store::<Vec<LabFileEntry>>("lab-files.json")
            .into_iter().filter(|f| f.lab_id == lab_id).collect();
        for base in baseline_lab_files(lab_id) {
            if !merged.iter().any(|f| f.path.eq_ignore_ascii_case(&base.path)) { merged.push(base); }
        }
        Ok(merged)
    }

    pub fn list_roles(&self, lab_id: &str) -> Result<Vec<LabRoleAssignment>, ScienceError> {
        let _ = self.get_lab(lab_id)?;
        let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_else(Utc::now);
        let mut roles = vec![LabRoleAssignment {
            lab_id: lab_id.into(), member_id: "Cloak User (Human Owner)".into(),
            role: MoleculeRole::Owner, assigned_by: "Desktop Owner Authority".into(), updated_at: epoch,
        }];
        for entry in self.load_store::<Vec<LabRoleAssignment>>("lab-roles.json").into_iter().filter(|r| r.lab_id == lab_id) {
            if !roles.iter().any(|x| x.member_id.eq_ignore_ascii_case(&entry.member_id)) { roles.push(entry); }
        }
        Ok(roles)
    }

    pub fn get_provenance(&self, lab_id: &str, file_id: Option<&str>) -> Result<Vec<LabProvenanceRecord>, ScienceError> {
        let files = self.list_files(lab_id)?;
        let mut out: Vec<LabProvenanceRecord> = self.load_store::<Vec<LabProvenanceRecord>>("lab-provenance.json")
            .into_iter().filter(|p| p.lab_id == lab_id).collect();
        let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_else(Utc::now);
        for f in files {
            if out.iter().any(|p| p.file_id == f.file_id) { continue; }
            let author = if f.agent_contribution_badge.is_some() {
                "Molecule Agent Contributor (Human-Reviewed)"
            } else { "Cloak User (Human Author)" }.to_string();
            out.push(LabProvenanceRecord {
                file_id: f.file_id, lab_id: f.lab_id, path: f.path, latest_version: f.version,
                author_identity: author.clone(), agent_contribution_badge: f.agent_contribution_badge.clone(),
                service_model_provenance: None, citations: vec![format!("sha256:{}", f.content_sha256)],
                revisions: vec![LabFileRevision {
                    version: f.version, content_sha256: f.content_sha256, size_bytes: f.size_bytes,
                    author_identity: author, agent_contribution_badge: f.agent_contribution_badge,
                    service_model_provenance: None, recorded_at: epoch,
                }],
            });
        }
        if let Some(target) = file_id.map(str::trim).filter(|s| !s.is_empty()) {
            out.retain(|p| p.file_id == target);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_upload(
        &self, lab_id: &str, file_name: &str, mime_type: &str, source_path: Option<&Path>,
        inline_bytes: Option<&[u8]>, is_remote: bool, private_corpus: &[(String, String)],
    ) -> Result<StagedSciencePayload, ScienceError> {
        let _ = self.get_lab(lab_id)?;
        let mut staged = stage_science_payload(
            &self.data_dir, &format!("Molecule Lab {lab_id}"), SciencePrivacyProfile::Publish,
            source_path, inline_bytes, file_name, mime_type, is_remote, &self.config.private_terms, private_corpus, false,
        )?;
        staged.lab_id = Some(lab_id.to_string());
        let active_ids: HashSet<String> = ScienceOpJournal::open_live(&self.data_dir)
            .map(|j| {
                j.list().iter()
                    .filter(|op| matches!(op.phase, ScienceOpPhase::Prepared | ScienceOpPhase::Approved))
                    .filter_map(|op| op.stage_id.clone()).collect()
            })
            .unwrap_or_default();
        let evicted_paths = self.mutate_store::<Vec<StagedSciencePayload>, _>("staged-uploads.json", |all| {
            all.insert(0, staged.clone());
            let mut evicted = Vec::new();
            if all.len() > MAX_STAGED_SCIENCE_UPLOADS {
                let (mut kept, mut non_ref) = (Vec::with_capacity(all.len()), 0usize);
                for entry in all.drain(..) {
                    if active_ids.contains(&entry.stage_id) {
                        kept.push(entry);
                    } else if non_ref < MAX_STAGED_SCIENCE_UPLOADS {
                        non_ref += 1;
                        kept.push(entry);
                    } else {
                        evicted.push(entry.staged_path);
                    }
                }
                *all = kept;
            }
            evicted
        })?;
        for path in evicted_paths { self.remove_staged_file_if_owned(&path); }
        Ok(staged)
    }

    pub fn propose_upload(&self, lab_id: &str, stage_id: &str, visibility: &str) -> Result<ScienceOperation, ScienceError> {
        self.propose_upload_with_actor(lab_id, stage_id, visibility, None)
    }

    pub fn propose_upload_with_actor(
        &self, lab_id: &str, stage_id: &str, visibility: &str, proposed_by: Option<&str>,
    ) -> Result<ScienceOperation, ScienceError> {
        let lab = self.get_lab(lab_id)?;
        let staged = self.load_store::<Vec<StagedSciencePayload>>("staged-uploads.json")
            .into_iter().find(|s| s.stage_id == stage_id)
            .ok_or_else(|| bad(format!("staged upload '{stage_id}' not found")))?;
        if let Some(staged_lab) = staged.lab_id.as_deref() && staged_lab != lab_id {
            return Err(bad(format!("staged upload '{stage_id}' belongs to lab '{staged_lab}', not '{lab_id}'")));
        }
        if !staged.ready_for_review {
            return Err(ScienceError::DisclosureBlocked(
                "Staged Lab artifact blocked by PrivacyShield. Remove flagged secrets, \
                 personal info, or private terms and re-stage before proposing.".into(),
            ));
        }
        self.ensure_lab_writable(
            &lab, "Switch to or create a local room (e.g. 'mol-local-draft-lab') to stage and commit files.",
        )?;
        if visibility.eq_ignore_ascii_case("privateEncryptedLocally") && !UnverifiedProtocolEnvelope.is_upstream_verified() {
            return Err(ScienceError::UpstreamCryptoSpecRequired(
                "Cannot publish PrivateEncryptedLocally until upstream MoleculeEnvelope \
                 spec is verified. Use visibility 'localConfidential' for local rooms \
                 or 'public' for intentionally public artifacts.".into(),
            ));
        }
        let actor_id = if proposed_by.is_some() {
            ScienceIdentityKind::MoleculeAgentContributor
        } else { ScienceIdentityKind::CloakUser };
        let mut op = ScienceOperation::new_prepared(
            ScienceOpKind::MoleculeStageUpload, SciencePrivacyProfile::Publish, actor_id,
            format!("mol-upload-{stage_id}-{}", visibility.trim().to_ascii_lowercase()),
            staged.frozen_sha256.clone(),
            format!("Molecule upload · {} -> {} ({visibility})", staged.file_name, lab_id),
            format!("Publish {} (sha256:{}) to Lab {lab_id} ({visibility})", staged.file_name, staged.frozen_sha256),
            None,
        );
        op.target_lab_id = Some(lab_id.into());
        op.stage_id = Some(stage_id.into());
        op.target_visibility = Some(visibility.into());
        op.proposed_by = Self::clean_actor(proposed_by);
        ScienceOpJournal::open_live(&self.data_dir)?.upsert(op)
    }

    pub fn propose_role_change(&self, lab_id: &str, member_id: &str, role: &str) -> Result<ScienceOperation, ScienceError> {
        self.propose_role_change_with_actor(lab_id, member_id, role, None)
    }

    pub fn propose_role_change_with_actor(
        &self, lab_id: &str, member_id: &str, role: &str, proposed_by: Option<&str>,
    ) -> Result<ScienceOperation, ScienceError> {
        let lab = self.get_lab(lab_id)?;
        self.ensure_lab_writable(&lab, "Role updates are only enabled on local rooms (e.g. 'mol-local-draft-lab').")?;
        let clean_member = member_id.trim();
        if clean_member.is_empty() || clean_member.len() > 120 {
            return Err(bad("memberId must be 1..=120 characters"));
        }
        let target = MoleculeRole::parse_delegable_target(role)?;
        let mut op = ScienceOperation::new_prepared(
            ScienceOpKind::MoleculeRoleChange, SciencePrivacyProfile::Publish, ScienceIdentityKind::MoleculeApiCredential,
            format!("mol-role-{}", Uuid::new_v4()),
            sha256_hex_bytes(format!("{lab_id}|{clean_member}|{target:?}").as_bytes()),
            format!("Molecule role proposal · {clean_member} -> {target:?} in {lab_id}"),
            format!("Owner approval required to set role {target:?} for {clean_member} in Lab {lab_id}"),
            None,
        );
        op.target_lab_id = Some(lab_id.into());
        op.target_member_id = Some(clean_member.into());
        op.target_role = Some(target);
        op.proposed_by = Self::clean_actor(proposed_by);
        ScienceOpJournal::open_live(&self.data_dir)?.upsert(op)
    }

    fn remove_staged_file_if_owned(&self, path: &Path) {
        let staging_root = self.data_dir.join("science").join("staging");
        if path.starts_with(&staging_root) && reject_any_symlink_in_path(path).is_ok() && path.is_file() {
            let _ = fs::remove_file(path);
        }
    }

    fn cleanup_consumed_stage(&self, stage_id: &str) {
        if let Ok(removed) = self.mutate_store::<Vec<StagedSciencePayload>, _>("staged-uploads.json", |all| {
            let mut paths = Vec::new();
            all.retain(|e| if e.stage_id == stage_id { paths.push(e.staged_path.clone()); false } else { true });
            paths
        }) {
            for path in removed { self.remove_staged_file_if_owned(&path); }
        }
    }

    fn cleanup_stage_if_unreferenced(&self, journal: &ScienceOpJournal, exclude_op_id: Uuid, stage_id: &str) {
        let still_ref = journal.list().iter().any(|o| {
            o.op_id != exclude_op_id && o.stage_id.as_deref() == Some(stage_id)
                && matches!(o.phase, ScienceOpPhase::Prepared | ScienceOpPhase::Approved)
        });
        if !still_ref { self.cleanup_consumed_stage(stage_id); }
    }

    fn open_op_journal_and_ledger(&self, op_id: Uuid) -> Result<(ScienceOpJournal, Option<SpendLedger>), ScienceError> {
        let journal = ScienceOpJournal::open_live(&self.data_dir)?;
        let needs = journal.get(op_id).and_then(|o| o.spend_reservation_id).is_some();
        let ledger = needs.then(|| SpendLedger::open_live(Some(self.data_dir.join("spend-ledger.json")), 200));
        Ok((journal, ledger))
    }

    fn mark_op_completed(journal: &mut ScienceOpJournal, op_id: Uuid, now: DateTime<Utc>) -> Result<ScienceOperation, ScienceError> {
        journal.mutate_op_locked(op_id, |slot| {
            slot.phase = ScienceOpPhase::Completed;
            slot.action_outcome = ScienceOutcomeTrack::Confirmed;
            slot.updated_at = now;
            Ok(true)
        })
    }

    pub fn cancel_op_with_ledger(&self, op_id: Uuid) -> Result<ScienceOperation, ScienceError> {
        let (mut journal, mut ledger) = self.open_op_journal_and_ledger(op_id)?;
        let op = journal.cancel_op(op_id, ledger.as_mut())?;
        if op.kind == ScienceOpKind::MoleculeStageUpload && let Some(ref sid) = op.stage_id {
            self.cleanup_stage_if_unreferenced(&journal, op.op_id, sid);
        }
        Ok(op)
    }

    pub fn reconcile_op_with_ledger(
        &self, op_id: Uuid, remote_completed: Option<bool>, tx_hash: Option<String>, via_mcp: bool,
    ) -> Result<ScienceOperation, ScienceError> {
        let (mut journal, mut ledger) = self.open_op_journal_and_ledger(op_id)?;
        journal.reconcile_op(op_id, remote_completed, tx_hash, via_mcp, ledger.as_mut())
    }

    fn commit_local_stage_upload(
        &self, journal: &mut ScienceOpJournal, op: &ScienceOperation, lab_id: &str, staged: &StagedSciencePayload,
    ) -> Result<ScienceOperation, ScienceError> {
        let (visibility, enc_label, encrypted_locally) =
            FileVisibility::from_remote_metadata(op.target_visibility.as_deref(), false, None);
        let badge = op.proposed_by.as_ref().map(|p| format!("Agent Contribution · {p}"));
        let author = if op.proposed_by.is_some() {
            "Molecule Agent Contributor (Owner-Approved)"
        } else { "Cloak User (Human Owner)" }.to_string();
        let now = Utc::now();
        let base_ver = baseline_lab_files(lab_id).into_iter()
            .find(|b| b.path.eq_ignore_ascii_case(&staged.file_name)).map_or(0, |b| b.version);
        let committed = self.mutate_store::<Vec<LabFileEntry>, _>("lab-files.json", |files| {
            if let Some(ex) = files.iter_mut().find(|f| f.lab_id == lab_id && f.path.eq_ignore_ascii_case(&staged.file_name)) {
                ex.version = ex.version.saturating_add(1);
                ex.size_bytes = staged.size_bytes as u64;
                ex.content_sha256 = staged.frozen_sha256.clone();
                ex.visibility = visibility;
                ex.encrypted_locally = encrypted_locally;
                ex.is_zero_knowledge = false;
                ex.encryption_label = enc_label.into();
                ex.agent_contribution_badge = badge.clone();
                ex.clone()
            } else {
                let entry = LabFileEntry {
                    file_id: short_id("file"), lab_id: lab_id.into(), path: staged.file_name.clone(),
                    version: base_ver.saturating_add(1), size_bytes: staged.size_bytes as u64,
                    content_sha256: staged.frozen_sha256.clone(), visibility, encrypted_locally,
                    is_zero_knowledge: false, encryption_label: enc_label.into(), agent_contribution_badge: badge.clone(),
                };
                files.insert(0, entry.clone());
                entry
            }
        })?;
        self.mutate_store::<Vec<LabProvenanceRecord>, _>("lab-provenance.json", |records| {
            let rev = LabFileRevision {
                version: committed.version, content_sha256: committed.content_sha256.clone(),
                size_bytes: committed.size_bytes, author_identity: author.clone(),
                agent_contribution_badge: badge.clone(), service_model_provenance: op.proposed_by.clone(),
                recorded_at: now,
            };
            if let Some(rec) = records.iter_mut().find(|r| r.file_id == committed.file_id) {
                rec.latest_version = committed.version;
                rec.author_identity = author;
                rec.agent_contribution_badge = badge;
                rec.service_model_provenance = op.proposed_by.clone();
                rec.revisions.insert(0, rev);
            } else {
                records.insert(0, LabProvenanceRecord {
                    file_id: committed.file_id, lab_id: lab_id.into(), path: committed.path,
                    latest_version: committed.version, author_identity: author, agent_contribution_badge: badge,
                    service_model_provenance: op.proposed_by.clone(),
                    citations: vec![format!("sha256:{}", committed.content_sha256)], revisions: vec![rev],
                });
            }
        })?;
        let done = Self::mark_op_completed(journal, op.op_id, now)?;
        self.cleanup_stage_if_unreferenced(journal, op.op_id, &staged.stage_id);
        Ok(done)
    }

    /// Human-only approval binding exact SHA-256, then applying local-draft data-room or role changes.
    /// Runs ALL pre-checks BEFORE mutating `ops-journal.json` so rejected calls never leave `Approved`.
    pub fn approve_and_apply_op(
        &self, op_id: Uuid, expected_sha: &str, human_ok: bool, via_agent: bool,
    ) -> Result<ScienceOperation, ScienceError> {
        let mut journal = ScienceOpJournal::open_live(&self.data_dir)?;
        let preview = journal.require_op(op_id)?;
        validate_approve_preconditions(&preview, expected_sha, human_ok, via_agent)?;
        let (mut verified_stage, mut verified_role) = (None, None);
        match preview.kind {
            ScienceOpKind::MoleculeStageUpload => {
                if preview.target_visibility.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("privateEncryptedLocally"))
                    && !UnverifiedProtocolEnvelope.is_upstream_verified()
                {
                    return Err(ScienceError::UpstreamCryptoSpecRequired(
                        "Cannot apply PrivateEncryptedLocally upload before MoleculeEnvelope spec is verified.".into(),
                    ));
                }
                if let (Some(lab_id), Some(stage_id)) = (preview.target_lab_id.clone(), preview.stage_id.clone()) {
                    let lab = self.get_lab(&lab_id)?;
                    if lab.category == "localDraft" {
                        let staged = self.load_store::<Vec<StagedSciencePayload>>("staged-uploads.json")
                            .into_iter().find(|s| s.stage_id == stage_id)
                            .ok_or_else(|| bad(format!("staged upload '{stage_id}' missing during commit")))?;
                        if !staged.frozen_sha256.eq_ignore_ascii_case(&preview.payload_sha256) {
                            return Err(ScienceError::ApprovalRequired("Staged payload hash drifted before local commit.".into()));
                        }
                        reject_any_symlink_in_path(&staged.staged_path)?;
                        let disk_bytes = fs::read(&staged.staged_path)
                            .map_err(|e| bad(format!("staged payload file missing or unreadable during commit: {e}")))?;
                        if !sha256_hex_bytes(&disk_bytes).eq_ignore_ascii_case(&preview.payload_sha256) {
                            return Err(ScienceError::ApprovalRequired(
                                "Staged file bytes on disk changed since review; re-stage before approving.".into(),
                            ));
                        }
                        verified_stage = Some((lab_id, staged));
                    } else {
                        self.ensure_lab_writable(&lab, "Use a local room to commit files.")?;
                    }
                }
            }
            ScienceOpKind::MoleculeRoleChange => {
                if let (Some(lab_id), Some(member_id), Some(role)) =
                    (preview.target_lab_id.clone(), preview.target_member_id.clone(), preview.target_role)
                {
                    if role == MoleculeRole::Owner {
                        return Err(ScienceError::LegalNonDelegable("Lab ownership transfer is strictly non-delegable.".into()));
                    }
                    if self.get_lab(&lab_id)?.category != "localDraft" {
                        return Err(ScienceError::UnverifiedContract(
                            "Remote Molecule lab role updates are read-only until verified against an official Molecule deployment registry.".into(),
                        ));
                    }
                    verified_role = Some((lab_id, member_id, role));
                }
            }
            ScienceOpKind::StageOpenLabsPost => {
                let stage_id = preview.stage_id.as_deref().ok_or_else(|| {
                    ScienceError::ApprovalRequired("OpenLabs operation is missing its staged draft reference.".into())
                })?;
                let draft = self.list_openlabs_drafts().into_iter().find(|d| d.draft_id == stage_id).ok_or_else(|| {
                    ScienceError::ApprovalRequired(format!("Staged OpenLabs draft '{stage_id}' is missing."))
                })?;
                if !draft.frozen_sha256.eq_ignore_ascii_case(&preview.payload_sha256) {
                    return Err(ScienceError::ApprovalRequired(
                        "OpenLabs draft content hash changed since review; queue a fresh review before approving.".into(),
                    ));
                }
                if !draft.ready_for_review {
                    return Err(ScienceError::DisclosureBlocked(
                        "OpenLabs draft blocked by Two-Way Disclosure Firewall.".into(),
                    ));
                }
                if validate_openlabs_browser_url(&draft.browser_url).is_err()
                    || !preview.exact_effect.contains(OPENLABS_ORIGIN)
                {
                    return Err(ScienceError::ApprovalRequired(
                        "OpenLabs operation points to a legacy or unverified destination; review and update to https://openlabs.bio.xyz before approving.".into(),
                    ));
                }
            }
            ScienceOpKind::BiosLiteratureResearch
            | ScienceOpKind::LaunchpadAction
            | ScienceOpKind::MoleculeTokenizationProposal => {}
        }
        let op = journal.approve_op(op_id, expected_sha, human_ok, via_agent)?;
        if let Some((lab_id, staged)) = verified_stage {
            return self.commit_local_stage_upload(&mut journal, &op, &lab_id, &staged);
        }
        if let Some((lab_id, member_id, role)) = verified_role {
            let now = Utc::now();
            self.mutate_store::<Vec<LabRoleAssignment>, _>("lab-roles.json", |roles| {
                if let Some(slot) = roles.iter_mut().find(|r| r.lab_id == lab_id && r.member_id.eq_ignore_ascii_case(&member_id)) {
                    slot.role = role;
                    slot.updated_at = now;
                } else {
                    roles.push(LabRoleAssignment {
                        lab_id, member_id, role, assigned_by: "Cloak User (Human Owner)".into(), updated_at: now,
                    });
                }
            })?;
            return Self::mark_op_completed(&mut journal, op_id, now);
        }
        Ok(op)
    }

    pub fn stage_openlabs_post(
        &self, title: &str, body: &str, citations: Vec<String>, private_corpus: &[(String, String)],
    ) -> Result<OpenLabsPostDraft, ScienceError> {
        let (clean_title, clean_body) = (title.trim(), body.trim());
        if clean_title.is_empty() || clean_body.is_empty() {
            return Err(bad("OpenLabs post title and body are required"));
        }
        if clean_title.len() + clean_body.len() > 256 * 1024 {
            return Err(bad("OpenLabs post draft exceeds 256 KiB cap"));
        }
        validate_scientific_safety_request(&BioResearchRequest {
            question: format!("{clean_title}\n{clean_body}"),
            query_kind: "evidenceSynthesis".into(), raw_capability_override: None,
        })?;
        let clean_cites = Self::clean_citations(citations);
        let cite_section = if clean_cites.is_empty() {
            String::new()
        } else { format!("\n\nReferences:\n- {}", clean_cites.join("\n- ")) };
        let canonical = format!("# {clean_title}\n\n{clean_body}{cite_section}");
        let leak_scan = scan_for_disclosure(canonical.as_bytes(), &self.config.private_terms, private_corpus);
        let frozen_sha256 = sha256_hex_bytes(canonical.as_bytes());
        let draft = OpenLabsPostDraft {
            draft_id: short_id("ol-draft"), title: clean_title.into(), body: clean_body.into(),
            citations: clean_cites, frozen_sha256: frozen_sha256.clone(), ready_for_review: leak_clean(&leak_scan),
            disclosure: DisclosurePreview {
                destination: OPENLABS_DRAFT_DESTINATION.into(),
                privacy_profile: SciencePrivacyProfile::Publish, payload_sha256: frozen_sha256,
                byte_len: canonical.len(), exact_preview: canonical.chars().take(4_000).collect(),
                leak_scan, metadata_scrubbed: None, reversible: false,
            },
            browser_url: OPENLABS_ORIGIN.into(), created_at: Utc::now(),
        };
        self.mutate_store::<Vec<OpenLabsPostDraft>, _>("staged-openlabs.json", |all| {
            all.insert(0, draft.clone());
            all.truncate(MAX_OPENLABS_DRAFTS);
        })?;
        Ok(draft)
    }

    pub fn list_openlabs_drafts(&self) -> Vec<OpenLabsPostDraft> { self.load_store("staged-openlabs.json") }

    /// Explicitly updates a persisted legacy OpenLabs draft's destination to `https://openlabs.bio.xyz`
    /// after human review while preserving frozen content and SHA-256 unchanged, and invalidates any
    /// prior legacy-destination prepared/approved operations for that draft.
    pub fn review_openlabs_draft_destination(&self, draft_id: &str) -> Result<OpenLabsPostDraft, ScienceError> {
        let mut updated: Option<OpenLabsPostDraft> = None;
        self.mutate_store::<Vec<OpenLabsPostDraft>, _>("staged-openlabs.json", |all| {
            if let Some(slot) = all.iter_mut().find(|d| d.draft_id == draft_id) {
                slot.browser_url = OPENLABS_ORIGIN.into();
                slot.disclosure.destination = OPENLABS_DRAFT_DESTINATION.into();
                updated = Some(slot.clone());
            }
        })?;
        let draft = updated.ok_or_else(|| bad(format!("OpenLabs draft '{draft_id}' not found")))?;
        let mut journal = ScienceOpJournal::open_live(&self.data_dir)?;
        let stale_ids: Vec<Uuid> = journal
            .list()
            .iter()
            .filter(|op| {
                op.kind == ScienceOpKind::StageOpenLabsPost
                    && op.stage_id.as_deref() == Some(draft_id)
                    && matches!(op.phase, ScienceOpPhase::Prepared | ScienceOpPhase::Approved)
                    && !op.exact_effect.contains(OPENLABS_ORIGIN)
            })
            .map(|op| op.op_id)
            .collect();
        for op_id in stale_ids {
            let _ = journal.cancel_op(op_id, None);
        }
        Ok(draft)
    }

    pub fn propose_openlabs_post(&self, draft_id: &str, proposed_by: Option<&str>) -> Result<ScienceOperation, ScienceError> {
        let draft = self.list_openlabs_drafts().into_iter().find(|d| d.draft_id == draft_id)
            .ok_or_else(|| bad(format!("OpenLabs draft '{draft_id}' not found")))?;
        if !draft.ready_for_review {
            return Err(ScienceError::DisclosureBlocked("OpenLabs draft blocked by Two-Way Disclosure Firewall.".into()));
        }
        validate_openlabs_browser_url(&draft.browser_url).map_err(|_| {
            ScienceError::ApprovalRequired(format!(
                "OpenLabs draft '{draft_id}' still targets legacy or unverified URL '{}'. \
                 Review and confirm {OPENLABS_ORIGIN} before queueing.",
                draft.browser_url
            ))
        })?;
        let mut op = ScienceOperation::new_prepared(
            ScienceOpKind::StageOpenLabsPost, SciencePrivacyProfile::Publish, ScienceIdentityKind::BioServiceIdentity,
            format!("openlabs-post-{draft_id}"), draft.frozen_sha256.clone(),
            format!("OpenLabs post draft · {}", draft.title),
            format!(
                "Human review required before browser handoff to {OPENLABS_ORIGIN} for frozen draft (sha256:{}).",
                draft.frozen_sha256
            ),
            None,
        );
        op.stage_id = Some(draft_id.into());
        op.proposed_by = Self::clean_actor(proposed_by);
        ScienceOpJournal::open_live(&self.data_dir)?.upsert(op)
    }

    pub fn list_launches(&self) -> Vec<BioLaunchListing> {
        let watched: Vec<String> = self.load_store("launch-watchlist.json");
        baseline_launch_listings().into_iter().map(|mut item| {
            item.watched = watched.iter().any(|id| id == &item.launch_id);
            item
        }).collect()
    }

    pub fn toggle_launch_watchlist(&self, launch_id: &str) -> Result<Vec<BioLaunchListing>, ScienceError> {
        if !baseline_launch_listings().iter().any(|l| l.launch_id == launch_id) {
            return Err(bad(format!("Bio Launchpad listing '{launch_id}' not found")));
        }
        self.mutate_store::<Vec<String>, _>("launch-watchlist.json", |list| {
            if let Some(pos) = list.iter().position(|x| x == launch_id) { list.remove(pos); }
            else { list.push(launch_id.to_string()); }
        })?;
        Ok(self.list_launches())
    }

    pub fn propose_launch_action(
        &self, launch_id: &str, action: &str, contract_override: Option<&str>, chain_id_override: Option<u64>,
    ) -> Result<ScienceOperation, ScienceError> {
        let clean_action = action.trim();
        if clean_action.is_empty() { return Err(bad("launch action is required")); }
        if let Some(addr) = contract_override {
            verify_manifest_contract(chain_id_override.unwrap_or(8453), addr, true)?;
        }
        let listing = self.list_launches().into_iter().find(|l| l.launch_id == launch_id)
            .ok_or_else(|| bad(format!("Bio Launchpad listing '{launch_id}' not found")))?;
        verify_manifest_contract(listing.chain_id, &listing.contract_address, true)?;
        let op = ScienceOperation::new_prepared(
            ScienceOpKind::LaunchpadAction, SciencePrivacyProfile::Financial, ScienceIdentityKind::CloakWallet,
            format!("bio-launch-{launch_id}-{clean_action}"),
            sha256_hex_bytes(format!("{launch_id}|{clean_action}|{}", listing.contract_address).as_bytes()),
            format!("Bio Launchpad · {clean_action} on {}", listing.name),
            format!("Human Touch ID + SpendGuard approval required for {clean_action}."),
            None,
        );
        ScienceOpJournal::open_live(&self.data_dir)?.upsert(op)
    }

    pub fn inspect_tokenization(&self, target_id: Option<&str>) -> Result<Vec<MoleculeTokenizationInspection>, ScienceError> {
        let mut all = baseline_tokenization_inspections();
        if let Some(id) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
            all.retain(|t| t.target_id.eq_ignore_ascii_case(id));
            if all.is_empty() { return Err(bad(format!("tokenization target '{id}' not found"))); }
        }
        Ok(all)
    }

    pub fn propose_tokenization(
        &self, lab_id: &str, summary: &str, accept_legal_terms: bool, proposed_by: Option<&str>,
    ) -> Result<ScienceOperation, ScienceError> {
        if accept_legal_terms {
            return Err(ScienceError::LegalNonDelegable(
                "Agents cannot accept legal terms, assign IP, or execute tokenization.".into(),
            ));
        }
        let lab = self.get_lab(lab_id)?;
        let clean = summary.trim();
        let label: String = if clean.is_empty() {
            format!("Browser handoff review for {}", lab.name)
        } else { clean.chars().take(240).collect() };
        let mut op = ScienceOperation::new_prepared(
            ScienceOpKind::MoleculeTokenizationProposal, SciencePrivacyProfile::Legal, ScienceIdentityKind::CloakUser,
            format!("mol-tokenize-{lab_id}-{}", Uuid::new_v4()),
            sha256_hex_bytes(format!("{lab_id}|{label}").as_bytes()),
            format!("Molecule tokenization handoff · {}", lab.name),
            format!("{RIGHTS_INTERPRETATION_NOT_COMPUTED}. Open https://app.molecule.xyz in your browser to review legal documents directly."),
            None,
        );
        op.target_lab_id = Some(lab_id.into());
        op.proposed_by = Self::clean_actor(proposed_by);
        ScienceOpJournal::open_live(&self.data_dir)?.upsert(op)
    }

    pub fn action_graph_readiness(&self) -> Value {
        let gate = self.network_gate();
        let labs = self.list_labs();
        let (writable, readonly): (Vec<_>, Vec<_>) = labs.iter().partition(|l| l.category == "localDraft");
        let ops = ScienceOpJournal::open_live(&self.data_dir).map(|j| j.list().to_vec()).unwrap_or_default();
        let is_legal = |o: &ScienceOperation| o.privacy_profile == SciencePrivacyProfile::Legal;
        let pending_approval = ops.iter().filter(|o| o.phase == ScienceOpPhase::Prepared && !is_legal(o)).count();
        let pending_legal = ops.iter().filter(|o| o.phase == ScienceOpPhase::Prepared && is_legal(o)).count();
        let reconciling = ops
            .iter()
            .filter(|o| matches!(o.phase, ScienceOpPhase::Reconciling | ScienceOpPhase::ChallengeRequested))
            .count();
        let idents = self.identities();
        let configured: Vec<&str> = idents.iter().filter(|i| i.configured).map(|i| i.label.as_str()).collect();
        let missing: Vec<Value> = idents.iter().filter(|i| !i.configured).map(|i| {
            let unblock = match i.kind {
                ScienceIdentityKind::CloakWallet => "Create or fund a wallet in Cloud & Funds when live paid writes open.",
                ScienceIdentityKind::CloakUser => "Uses macOS Touch ID / owner sign-in.",
                _ => "Optional: set in Work → Bio → Setup, Keys & Activity when live remote sync is needed.",
            };
            json!({ "kind": i.kind, "label": i.label, "unblock": unblock })
        }).collect();
        let mut next_steps = Vec::new();
        if !gate.allowed {
            let why = gate.reason.as_deref().unwrap_or("Local-only mode");
            next_steps.push(format!("Outbound research preview paused ({why}). Open Settings → General → Security, or continue offline."));
        }
        if pending_approval > 0 {
            next_steps.push(format!("{pending_approval} operation(s) awaiting human Touch ID approval in Work → Bio."));
        }
        if pending_legal > 0 {
            next_steps.push(format!("{pending_legal} legal handoff item(s) require browser review at https://app.molecule.xyz."));
        }
        if reconciling > 0 {
            next_steps.push(format!(
                "{reconciling} interrupted operation(s) need reconciliation in Work → Bio or cloak_science_reconcile_op."
            ));
        }
        json!({
            "networkGate": gate, "envelopeVerified": UnverifiedProtocolEnvelope.is_upstream_verified(),
            "envelopeHint": "Use 'localConfidential' or 'public' for local rooms; \
                'privateEncryptedLocally' awaits upstream MoleculeEnvelope verification.",
            "writableLabIds": writable.iter().map(|l| l.lab_id.as_str()).collect::<Vec<_>>(),
            "readOnlyLabIds": readonly.iter().map(|l| l.lab_id.as_str()).collect::<Vec<_>>(),
            "pendingApprovalCount": pending_approval, "pendingLegalHandoffCount": pending_legal,
            "reconcilingCount": reconciling, "configuredIdentities": configured, "missingIdentities": missing,
            "worksOfflineWithZeroAccountOrFunds": [
                "cloak_bio_search_research", "cloak_bio_stage_openlabs_post", "cloak_mol_list_labs",
                "cloak_mol_stage_upload", "cloak_mol_propose_upload", "cloak_mol_propose_role_change",
                "cloak_bio_list_launches", "cloak_mol_get_tokenization"
            ],
            "nextSteps": next_steps,
        })
    }

    pub fn get_op(&self, op_id: Uuid) -> Result<ScienceOperation, ScienceError> {
        ScienceOpJournal::open_live(&self.data_dir)?.require_op(op_id)
    }

    fn load_research_cache(&self) -> Vec<BiosResearchResult> {
        let cached: Vec<BiosResearchResult> = self.load_store("research-cache.json");
        if !cached.is_empty() { return cached; }
        vec![BiosResearchResult {
            research_id: "bio-res-sample-001".into(), mode: BiosResearchMode::LiteratureEvidenceOnly,
            query_kind: LiteratureQueryKind::EvidenceSynthesis,
            question: "Summarize open-access clinical biomarker concordance in published senolytic trials.".into(),
            synthesis_markdown: "Cached local research notebook entry. Save your own local literature notes or configure ResearchNetwork to preview BIOS queries.".into(),
            author_identity: "Cloak User (Local Notebook)".into(),
            peer_review_status: "Preprint (Not Peer-Reviewed)".into(),
            correctness_assessment: "Not Evaluated by Cloak".into(),
            citations: vec!["DOI:10.0000/cloak-local-placeholder".into()],
        }]
    }
}

// --- Strictly Typed Science MCP Tools (All 20 PRD Tools; Zero Arbitrary Sign/Tx Tools) ---

#[derive(Debug, Clone, Default)]
pub struct ScienceMcpContext {
    pub caller_label: Option<String>,
    pub is_remote: bool,
    pub security_profile: Option<SecurityProfile>,
    pub offline_session_enforced: Option<bool>,
    pub require_tor: Option<bool>,
    pub tor_socks_port: Option<u16>,
    pub tor_socks_unix_path: Option<String>,
    pub private_terms: Vec<String>,
    pub private_corpus: Vec<(String, String)>,
}

pub(crate) fn mcp_req_str<'a>(args: &'a Value, k: &str) -> Result<&'a str, McpErr> {
    McpArgs(args).opt_str(k).ok_or_else(|| (400, "invalid_request", format!("missing required string '{k}'")))
}

pub(crate) fn extend_unique_terms<S: AsRef<str>>(dst: &mut Vec<String>, src: impl IntoIterator<Item = S>) {
    for raw in src {
        let t = raw.as_ref().trim();
        if !t.is_empty() && !dst.iter().any(|x| x.eq_ignore_ascii_case(t)) { dst.push(t.into()); }
    }
}

pub fn science_mcp_tool_definitions() -> Vec<Value> {
    const QKINDS: &[&str] = &["papers", "patents", "clinicalTrials", "publicDatabase", "evidenceSynthesis"];
    const VIS: &[&str] = &["localConfidential", "public", "privateEncryptedLocally"];
    const ROLES: &[&str] = &["contributor", "viewer", "agentContributor"];
    const S_LAB: &[P] = &[P::str_plain("labId")];
    const S_OP: &[P] = &[P::str_plain("opId")];
    build_mcp_tools(&[
        S::open("cloak_bio_search_research", "Search OpenLabs & local literature.", &[P::str_plain("query")], &["query"]),
        S::open("cloak_bio_get_project", "Inspect an OpenLabs project.", &[P::str_plain("projectId")], &["projectId"]),
        S::open("cloak_bio_get_research_result", "Fetch cached literature synthesis.", &[P::str_plain("researchId")], &["researchId"]),
        S::open("cloak_bio_list_launches", "List Bio Launchpad studies (science thesis first; read-only).", &[], &[]),
        S::open(
            "cloak_bio_propose_openlabs_post",
            "Queue staged OpenLabs draft for human review & browser handoff.",
            &[P::str_plain("draftId")],
            &["draftId"],
        ),
        S::open("cloak_mol_list_labs", "List Molecule Labs.", &[], &[]),
        S::open("cloak_mol_get_lab", "Inspect Molecule Lab, roles & contract evidence.", S_LAB, &["labId"]),
        S::open("cloak_mol_list_files", "List Molecule Lab files with honest non-ZK labels.", S_LAB, &["labId"]),
        S::open(
            "cloak_mol_get_provenance",
            "Inspect human vs agent contributor provenance, citations & version hashes.",
            &[P::str_plain("labId"), P::str_plain("fileId")],
            &["labId"],
        ),
        S::open(
            "cloak_mol_get_tokenization",
            "Inspect Base Labs & Legacy IPNFT onchain state separately from legal rights.",
            &[P::str_plain("targetId")],
            &[],
        ),
        S::open("cloak_science_list_ops", "List durable Bio/Molecule operations.", &[], &[]),
        S::open("cloak_science_get_op", "Inspect one durable Bio/Molecule operation without secrets.", S_OP, &["opId"]),
        S::open("cloak_science_reconcile_op", "Reconcile in-flight op without duplicate retry.", S_OP, &["opId"]),
        S::open(
            "cloak_bio_research",
            "Literature/evidence ONLY (never design or wet-lab).",
            &[P::str_plain("question"), P::enum_str("queryKind", QKINDS, None)],
            &["question"],
        ),
        S::open(
            "cloak_bio_stage_openlabs_post",
            "Stage OpenLabs post draft with Two-Way Disclosure scan & frozen SHA-256.",
            &[P::str_plain("title"), P::str_plain("body"), P::str_array("citations", None), P::str_array("privateTerms", None)],
            &["title", "body"],
        ),
        S::open(
            "cloak_bio_propose_launch_action",
            "Prepare Launchpad intent (blocks unverified contracts automatically; never signs).",
            &[P::str_plain("launchId"), P::str_plain("action"), P::str_plain("contractAddress"), P::int_min("chainId", 0, None)],
            &["launchId", "action"],
        ),
        S::open(
            "cloak_mol_stage_upload",
            "Stage upload: reject symlinks, scan secrets/privateTerms, freeze SHA-256.",
            &[
                P::str_plain("labId"), P::str_plain("fileName"), P::str_plain("mimeType"),
                P::str_plain("sourcePath"), P::str_plain("inlineContent"), P::str_array("privateTerms", None),
            ],
            &["labId", "fileName"],
        ),
        S::open(
            "cloak_mol_propose_upload",
            "Queue staged Molecule upload for human review.",
            &[P::str_plain("labId"), P::str_plain("stageId"), P::enum_str("visibility", VIS, None)],
            &["labId", "stageId"],
        ),
        S::open(
            "cloak_mol_propose_role_change",
            "Propose Contributor/Viewer/AgentContributor role (Owner non-delegable).",
            &[P::str_plain("labId"), P::str_plain("memberId"), P::enum_str("role", ROLES, None)],
            &["labId", "memberId", "role"],
        ),
        S::open(
            "cloak_mol_propose_tokenization",
            "Queue human browser-handoff tokenization proposal (cannot accept legal terms).",
            &[P::str_plain("labId"), P::str_plain("summary"), P::bool_plain("acceptLegalTerms")],
            &["labId"],
        ),
    ])
}

pub fn sanitize_mcp_json(val: Value) -> Value {
    let raw = serde_json::to_vec(&val).unwrap_or_default();
    let (clean, _) = redact_remote_mcp_json_secrets(&raw);
    serde_json::from_slice(&clean).unwrap_or(val)
}

pub fn dispatch_science_mcp_tool_with_context(
    data_dir: &Path, name: &str, args: &Value, ctx: &ScienceMcpContext,
) -> Result<Value, McpErr> {
    let err = |e: ScienceError| (e.http_status(), e.code(), e.to_string());
    let a = McpArgs(args);
    let req = |k: &str| mcp_req_str(args, k);
    let parse_op = || Uuid::parse_str(req("opId")?).map_err(|e| (400, "invalid_request", e.to_string()));
    ScienceOpJournal::recover_once_per_boot(data_dir).map_err(err)?;
    let mut ctrl = ScienceController::open(data_dir).map_err(err)?;
    let eff_sp = ctx.security_profile.unwrap_or(ctrl.config.security_profile);
    let eff_off = ctx.offline_session_enforced.unwrap_or(ctrl.config.offline_session_enforced);
    ctrl.sync_runtime_gate(
        eff_sp, eff_off, ctx.tor_socks_port.or(ctrl.config.tor_socks_port),
        ctx.tor_socks_unix_path.clone().or_else(|| ctrl.config.tor_socks_unix_path.clone()),
    );
    if ctx.security_profile.is_some() || ctx.offline_session_enforced.is_some() || ctx.require_tor.is_some() {
        if ctx.security_profile.is_some() || ctx.offline_session_enforced.is_some() {
            ctrl.config.privacy_profile = if eff_off || eff_sp == SecurityProfile::LocalOnly {
                SciencePrivacyProfile::LocalOnly
            } else { SciencePrivacyProfile::ResearchNetwork };
            ctrl.config.allow_anon_public_reads = !eff_off && eff_sp != SecurityProfile::LocalOnly;
        }
        ctrl.config.require_tor = (eff_sp != SecurityProfile::PrivateCloud)
            || eff_off || ctx.require_tor.unwrap_or(ctrl.config.require_tor);
    }
    let actor = ctx.caller_label.as_deref();
    extend_unique_terms(&mut ctrl.config.private_terms, &ctx.private_terms);
    let out = match name {
        "cloak_bio_search_research" => {
            let lim = a.opt_u64("limit").unwrap_or(10) as usize;
            json!({"results": ctrl.search_research(req("query")?, lim).map_err(err)?})
        }
        "cloak_bio_get_project" => json!({"project": ctrl.get_project(req("projectId")?).map_err(err)?}),
        "cloak_bio_research" => {
            extend_unique_terms(&mut ctrl.config.private_terms, a.str_vec("privateTerms"));
            let r = BioResearchRequest {
                question: req("question")?.into(),
                query_kind: a.opt_str_raw("queryKind").unwrap_or("papers").into(),
                raw_capability_override: a.opt_str_raw("tool").or_else(|| a.opt_str_raw("capability"))
                    .or_else(|| a.opt_str_raw("workflow")).map(str::to_string),
            };
            validate_scientific_safety_request(&r).map_err(err)?;
            ctrl.preview_literature_research(&r).map_err(err)?
        }
        "cloak_bio_get_research_result" => json!({"result": ctrl.get_research_result(req("researchId")?).map_err(err)?}),
        "cloak_bio_list_launches" => json!({"launches": ctrl.list_launches()}),
        "cloak_bio_stage_openlabs_post" => {
            extend_unique_terms(&mut ctrl.config.private_terms, a.str_vec("privateTerms"));
            let d = ctrl
                .stage_openlabs_post(req("title")?, req("body")?, a.str_vec("citations"), &ctx.private_corpus)
                .map_err(err)?;
            json!({"draft": d})
        }
        "cloak_bio_propose_openlabs_post" => json!({"operation": ctrl.propose_openlabs_post(req("draftId")?, actor).map_err(err)?}),
        "cloak_bio_propose_launch_action" => {
            let op = ctrl
                .propose_launch_action(req("launchId")?, req("action")?, a.opt_str_raw("contractAddress"), a.opt_u64("chainId"))
                .map_err(err)?;
            json!({"operation": op})
        }
        "cloak_mol_list_labs" => {
            let labs = ctrl.list_labs();
            let writable: Vec<&str> = labs.iter().filter(|l| l.category == "localDraft").map(|l| l.lab_id.as_str()).collect();
            json!({ "labs": labs, "writableLabIds": writable, "envelopeVerified": UnverifiedProtocolEnvelope.is_upstream_verified() })
        }
        "cloak_mol_get_lab" => {
            let lab_id = req("labId")?;
            let lab = ctrl.get_lab(lab_id).map_err(err)?;
            let writable = lab.category == "localDraft";
            let blocked: &[&str] = if writable {
                &["privateEncryptedLocally upload (awaiting upstream MoleculeEnvelope verification)",
                  "owner role transfer (legal non-delegable)"]
            } else {
                &["propose_upload (observed Base contract is read-only)",
                  "propose_role_change (observed Base contract is read-only)",
                  "owner role transfer (legal non-delegable)"]
            };
            json!({
                "lab": lab, "roles": ctrl.list_roles(lab_id).map_err(err)?, "writableLocally": writable,
                "envelopeVerified": UnverifiedProtocolEnvelope.is_upstream_verified(), "blockedActions": blocked,
            })
        }
        "cloak_mol_list_files" => json!({"files": ctrl.list_files(req("labId")?).map_err(err)?}),
        "cloak_mol_get_provenance" => json!({"provenance": ctrl.get_provenance(req("labId")?, a.opt_str_raw("fileId")).map_err(err)?}),
        "cloak_mol_get_tokenization" => json!({"inspections": ctrl.inspect_tokenization(a.opt_str_raw("targetId")).map_err(err)?}),
        "cloak_mol_stage_upload" => {
            extend_unique_terms(&mut ctrl.config.private_terms, a.str_vec("privateTerms"));
            let sp = a.opt_str_raw("sourcePath").map(PathBuf::from);
            let inline = a.opt_str_raw("inlineContent").map(str::as_bytes);
            let mime = a.opt_str_raw("mimeType").unwrap_or("text/plain");
            let stg = ctrl
                .stage_upload(req("labId")?, req("fileName")?, mime, sp.as_deref(), inline, ctx.is_remote, &ctx.private_corpus)
                .map_err(err)?;
            json!({"staged": stg})
        }
        "cloak_mol_propose_upload" => {
            let vis = a.opt_str_raw("visibility").unwrap_or("localConfidential");
            json!({"operation": ctrl.propose_upload_with_actor(req("labId")?, req("stageId")?, vis, actor).map_err(err)?})
        }
        "cloak_mol_propose_role_change" => {
            json!({"operation": ctrl.propose_role_change_with_actor(req("labId")?, req("memberId")?, req("role")?, actor).map_err(err)?})
        }
        "cloak_mol_propose_tokenization" => {
            let sum = a.opt_str_raw("summary").unwrap_or("");
            let op = ctrl
                .propose_tokenization(req("labId")?, sum, a.bool_or("acceptLegalTerms", false), actor)
                .map_err(err)?;
            json!({"operation": op})
        }
        "cloak_science_list_ops" => {
            let ops = ScienceOpJournal::open_live(data_dir).map_err(err)?.list().to_vec();
            json!({ "operations": ops, "readiness": ctrl.action_graph_readiness() })
        }
        "cloak_science_get_op" => json!({"operation": ctrl.get_op(parse_op()?).map_err(err)?}),
        "cloak_science_reconcile_op" => json!({"operation": ctrl.reconcile_op_with_ledger(parse_op()?, None, None, true).map_err(err)?}),
        _ => return Err((400, "unknown_tool", format!("Unknown science MCP tool '{name}'"))),
    };
    Ok(sanitize_mcp_json(out))
}

// --- Shared Cross-OS Action Dispatcher (macOS FFI + Windows/Linux Tauri) ---

#[derive(Debug, Clone)]
pub struct ScienceActionPolicy {
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub require_tor: Option<bool>,
    pub allow_anon_public_reads: Option<bool>,
    pub tor_socks_port: Option<u16>,
    pub tor_socks_unix_path: Option<String>,
    pub private_terms: Vec<String>,
    pub private_corpus: Vec<(String, String)>,
    pub allow_param_gate: bool,
    pub allow_param_corpus: bool,
    pub human_confirmed_override: Option<bool>,
}

impl Default for ScienceActionPolicy {
    fn default() -> Self {
        Self {
            security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false,
            require_tor: None, allow_anon_public_reads: None, tor_socks_port: None, tor_socks_unix_path: None,
            private_terms: Vec::new(), private_corpus: Vec::new(), allow_param_gate: false,
            allow_param_corpus: false, human_confirmed_override: None,
        }
    }
}

pub(crate) fn action_json_val<T: Serialize>(value: T) -> Result<Value, ScienceError> { serde_json::to_value(value).map_err(jerr) }

pub(crate) fn action_private_corpus(params: &Value, policy: &ScienceActionPolicy) -> Vec<(String, String)> {
    let mut out = policy.private_corpus.clone();
    if policy.allow_param_corpus && let Some(arr) = params.get("privateCorpus").and_then(Value::as_array) {
        for pair in arr {
            if let Some(items) = pair.as_array()
                && let (Some(l), Some(t)) = (items.first().and_then(Value::as_str), items.get(1).and_then(Value::as_str))
            {
                out.push((l.to_string(), t.to_string()));
            }
        }
    }
    out
}

pub fn dispatch_science_action(
    data_dir: &Path, op: &str, params: &Value, policy: &ScienceActionPolicy,
) -> Result<Value, ScienceError> {
    let _ = ScienceOpJournal::recover_once_per_boot(data_dir);
    let p = JsonParams(params);
    let req = |k: &str| p.req_str(k, bad);
    let open_ctrl = || ScienceController::open(data_dir);
    let merge_terms = |ctrl: &mut ScienceController| {
        extend_unique_terms(&mut ctrl.config.private_terms, &policy.private_terms);
        extend_unique_terms(&mut ctrl.config.private_terms, p.str_vec("privateTerms"));
    };
    let apply_gate = |cfg: &mut ScienceRuntimeConfig| {
        cfg.security_profile = policy.security_profile;
        cfg.offline_session_enforced = policy.offline_session_enforced;
        if let Some(v) = policy.require_tor { cfg.require_tor = v; }
        if let Some(v) = policy.allow_anon_public_reads { cfg.allow_anon_public_reads = v; }
        cfg.tor_socks_port = policy.tor_socks_port;
        cfg.tor_socks_unix_path = policy.tor_socks_unix_path.clone();
        if policy.allow_param_gate {
            if let Some(pp) = p.opt_from_json("privacyProfile") { cfg.privacy_profile = pp; }
            if let Some(v) = params.get("requireTor").and_then(Value::as_bool) { cfg.require_tor = v; }
            if let Some(v) = params.get("allowAnonPublicReads").and_then(Value::as_bool) { cfg.allow_anon_public_reads = v; }
            if let Some(port) = p.opt_u64("torSocksPort").and_then(|v| u16::try_from(v).ok()) { cfg.tor_socks_port = Some(port); }
            if let Some(unix) = p.opt_str("torSocksUnixPath") { cfg.tor_socks_unix_path = Some(unix.to_string()); }
        } else {
            let allowed = !cfg.offline_session_enforced && cfg.security_profile != SecurityProfile::LocalOnly;
            cfg.privacy_profile = if allowed { SciencePrivacyProfile::ResearchNetwork } else { SciencePrivacyProfile::LocalOnly };
            cfg.allow_anon_public_reads = allowed;
        }
    };
    let parse_op_id = || Uuid::parse_str(req("opId")?).map_err(|e| bad(e.to_string()));
    match op {
        "science.snapshot" | "science.update_config" => {
            let mut ctrl = open_ctrl()?;
            apply_gate(&mut ctrl.config);
            if op == "science.update_config" { ctrl.save_config()?; }
            action_json_val(ctrl.snapshot()?)
        }
        "bio.preview_research" => {
            let mut ctrl = open_ctrl()?;
            apply_gate(&mut ctrl.config);
            merge_terms(&mut ctrl);
            ctrl.preview_literature_research(&BioResearchRequest {
                question: req("question")?.into(),
                query_kind: p.opt_str("queryKind").unwrap_or("papers").into(),
                raw_capability_override: p.opt_str("tool").or_else(|| p.opt_str("capability")).map(str::to_string),
            })
        }
        "bio.save_research_note" => action_json_val(open_ctrl()?.save_research_note(
            req("question")?, p.opt_str("queryKind").unwrap_or("papers"),
            p.opt_str("synthesisMarkdown").unwrap_or(""), p.str_vec("citations"), p.opt_str("peerReviewStatus"),
        )?),
        "bio.delete_research_note" => Ok(json!({ "deleted": open_ctrl()?.delete_research_note(req("researchId")?)? })),
        "bio.stage_openlabs_post" => {
            let mut ctrl = open_ctrl()?;
            merge_terms(&mut ctrl);
            let corpus = action_private_corpus(params, policy);
            action_json_val(ctrl.stage_openlabs_post(req("title")?, req("body")?, p.str_vec("citations"), &corpus)?)
        }
        "bio.propose_openlabs_post" => action_json_val(open_ctrl()?.propose_openlabs_post(req("draftId")?, None)?),
        "bio.toggle_launch_watchlist" => Ok(json!({ "launches": open_ctrl()?.toggle_launch_watchlist(req("launchId")?)? })),
        "molecule.create_local_lab" => action_json_val(open_ctrl()?.create_local_lab(req("name")?, p.opt_str("summary").unwrap_or(""))?),
        "molecule.list_files" => {
            let (ctrl, lab_id) = (open_ctrl()?, req("labId")?);
            Ok(json!({
                "files": ctrl.list_files(lab_id)?, "roles": ctrl.list_roles(lab_id)?,
                "provenance": ctrl.get_provenance(lab_id, None)?,
            }))
        }
        "molecule.get_provenance" => Ok(json!({ "provenance": open_ctrl()?.get_provenance(req("labId")?, p.opt_str("fileId"))? })),
        "molecule.get_tokenization" => Ok(json!({ "inspections": open_ctrl()?.inspect_tokenization(p.opt_str("targetId"))? })),
        "molecule.stage_upload" => {
            let mut ctrl = open_ctrl()?;
            merge_terms(&mut ctrl);
            let corpus = action_private_corpus(params, policy);
            let is_remote = policy.allow_param_gate && p.bool_or("isRemote", false);
            let sp = p.opt_str("sourcePath").map(PathBuf::from);
            let inline = p.opt_str_raw("inlineContent").map(str::as_bytes);
            action_json_val(ctrl.stage_upload(
                req("labId")?, req("fileName")?, p.opt_str("mimeType").unwrap_or("text/plain"),
                sp.as_deref(), inline, is_remote, &corpus,
            )?)
        }
        "molecule.propose_upload" => action_json_val(open_ctrl()?.propose_upload(
            req("labId")?, req("stageId")?, p.opt_str("visibility").unwrap_or("localConfidential"),
        )?),
        "molecule.propose_role_change" => action_json_val(open_ctrl()?.propose_role_change(
            req("labId")?, req("memberId")?, req("role")?,
        )?),
        "science.configure_identity" => {
            let kind = ScienceIdentityKind::parse(req("kind")?)?;
            action_json_val(open_ctrl()?.configure_identity(kind, req("secret")?)?)
        }
        "science.clear_identity" => action_json_val(open_ctrl()?.clear_identity(ScienceIdentityKind::parse(req("kind")?)?)?),
        "science.mcp_tools" => Ok(json!({ "tools": science_mcp_tool_definitions() })),
        "science.approve_op" => {
            let human_ok = policy.human_confirmed_override.unwrap_or_else(|| p.bool_or("humanConfirmed", false));
            action_json_val(open_ctrl()?.approve_and_apply_op(parse_op_id()?, req("expectedPayloadSha256")?, human_ok, false)?)
        }
        "science.cancel_op" => action_json_val(open_ctrl()?.cancel_op_with_ledger(parse_op_id()?)?),
        "science.reconcile_op" => action_json_val(open_ctrl()?.reconcile_op_with_ledger(
            parse_op_id()?, params.get("remoteCompleted").and_then(Value::as_bool),
            p.opt_str("txHash").map(str::to_string), false,
        )?),
        "science.verify_contract" => {
            let chain_id = p.opt_u64("chainId").ok_or_else(|| bad("chainId is required"))?;
            action_json_val(verify_manifest_contract(chain_id, req("address")?, p.bool_or("requireWrite", false))?)
        }
        _ => Err(bad(format!("unsupported science op: {op}"))),
    }
}
