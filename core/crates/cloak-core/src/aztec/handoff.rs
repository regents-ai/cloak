//! Shared durable `OwnerOnlyJournal`, Frozen Wire Contract v1 QR codec, PII guard,
//! anti-replay nullifier ledger, and `ApprovalBindingV3` for Revolut → zkTLS → Aztec handoffs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::agent_home::{PolicyEpochStore, PolicySnapshot};
use crate::app_platform::OwnerOnlyJournal;
use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use crate::aztec::zktls_verifier::{
    VerifiedZkTlsProof, ZkTlsVerifyConfig, ZkTlsVerifyInput, verify_zktls_proof,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::trust_bundle::sha256_hex;

pub const ZERO_AZTEC_FINGERPRINT: &str = "0000000000000000";
pub const MAX_AZTEC_SESSIONS: usize = 64;
pub const MAX_AZTEC_NULLIFIERS_PER_NET: usize = 4096;
pub const MIN_FIAT_AMOUNT_MINOR: i64 = 100;
pub const MAX_FIAT_AMOUNT_MINOR: i64 = 500_000;
pub const HANDOFF_TTL_MINS: i64 = 15;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AztecHandoffError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    VerificationFailed(String),
    #[error("{0}")]
    ApprovalFailed(String),
    #[error("Aztec handoff storage error: {0}")]
    JournalIo(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AztecZkTlsAction {
    Fund,
    Claim,
    Status,
}

impl AztecZkTlsAction {
    pub const fn wire_str(self) -> &'static str {
        match self {
            Self::Fund => "fund",
            Self::Claim => "claim",
            Self::Status => "status",
        }
    }

    pub fn parse_wire(raw: &str) -> Option<Self> {
        [Self::Fund, Self::Claim, Self::Status]
            .into_iter()
            .find(|a| a.wire_str() == raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AztecZkTlsStatus {
    IntentReady,
    PaymentInitiated,
    ProofVerifiedLocally,
    AwaitingDesktopApproval,
    ProvingAztecNote,
    ApprovedPreviewStub,
    SettledShielded,
    Rejected,
    Expired,
}

impl AztecZkTlsStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::ApprovedPreviewStub | Self::SettledShielded | Self::Rejected | Self::Expired
        )
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::IntentReady => "Intent Ready",
            Self::PaymentInitiated => "Payment Initiated",
            Self::ProofVerifiedLocally => "Proof Verified",
            Self::AwaitingDesktopApproval => "Awaiting Approval",
            Self::ProvingAztecNote => "Claim pending",
            Self::ApprovedPreviewStub => "Approved (Preview Stub)",
            Self::SettledShielded => "Shielded",
            Self::Rejected => "Rejected",
            Self::Expired => "Expired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AztecZkTlsScheme {
    #[serde(rename = "peer_tee_nitro_v3")]
    PeerTeeNitroV3,
    #[serde(rename = "zktls_tlsnotary_v1")]
    ZkTlsNotaryV1,
    #[serde(rename = "zktls_primus_v1")]
    ZkTlsPrimusV1,
    #[serde(rename = "zkemail_dkim_v1")]
    ZkEmailDkimV1,
}

impl AztecZkTlsScheme {
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::PeerTeeNitroV3 => "Peer Nitro TEE v3",
            Self::ZkTlsNotaryV1 => "TLSNotary zkTLS",
            Self::ZkTlsPrimusV1 => "Primus zkTLS",
            Self::ZkEmailDkimV1 => "zkEmail DKIM",
        }
    }

    pub const fn default_notary_label(self) -> &'static str {
        match self {
            Self::PeerTeeNitroV3 => "AWS Nitro Enclave Attester",
            Self::ZkTlsNotaryV1 => "TLSNotary MPC Verifier",
            Self::ZkTlsPrimusV1 => "Primus zkTLS Attester",
            Self::ZkEmailDkimV1 => "Revolut DKIM Verifier",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AztecFiatCurrency {
    Eur,
    Gbp,
    Usd,
}

impl AztecFiatCurrency {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Eur => "EUR",
            Self::Gbp => "GBP",
            Self::Usd => "USD",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Eur => "€",
            Self::Gbp => "£",
            Self::Usd => "$",
        }
    }

    pub fn format_minor(self, minor: i64) -> String {
        let abs = minor.unsigned_abs();
        let sign = if minor < 0 { "-" } else { "" };
        format!(
            "{sign}{}{}.{:02} {}",
            self.symbol(),
            abs / 100,
            abs % 100,
            self.code()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AztecTargetAsset {
    #[default]
    Oxdai,
    Usdc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecCompanionSummary {
    pub status: String,
    pub network: String,
    pub is_preview_network: bool,
    pub pxe_ready: bool,
    pub tor_posture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shielded_balance_text: Option<String>,
    pub revolut_rail_enabled: bool,
    pub pending_handoff_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsHandoffListResponse {
    pub handoffs: Vec<AztecZkTlsHandoffSession>,
    pub network: String,
    pub is_preview_network: bool,
    pub pxe_ready: bool,
    pub tor_posture: String,
    pub revolut_rail_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsCreateRequest {
    pub action: AztecZkTlsAction,
    pub fiat_currency: AztecFiatCurrency,
    pub fiat_amount_minor: i64,
    #[serde(default)]
    pub target_asset: AztecTargetAsset,
    pub network: String,
    pub zk_tls_scheme: AztecZkTlsScheme,
    #[serde(default)]
    pub revolut_revtag: Option<String>,
    #[serde(default)]
    pub memo_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsPublicSignals {
    pub fiat_currency: AztecFiatCurrency,
    pub fiat_amount_minor: i64,
    pub intent_hash: String,
    pub recipient_commitment: String,
    pub timestamp_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsProofSubmission {
    pub session_id: String,
    pub proof_scheme: AztecZkTlsScheme,
    pub notary_label: String,
    pub proof_commitment: String,
    pub nullifier_hash: String,
    pub public_signals: AztecZkTlsPublicSignals,
    pub proof_payload_base64: String,
    #[serde(default)]
    pub local_proof_verified: bool,
    #[serde(default)]
    pub network_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsHandoffSession {
    pub session_id: String,
    pub status: AztecZkTlsStatus,
    pub action: AztecZkTlsAction,
    pub network: String,
    pub is_preview_network: bool,
    pub fiat_rail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revolut_revtag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revolut_pay_url: Option<String>,
    pub expected_amount_display: String,
    pub fiat_currency: AztecFiatCurrency,
    pub fiat_amount_minor: i64,
    pub target_asset: AztecTargetAsset,
    pub zk_tls_scheme: AztecZkTlsScheme,
    pub notary_label: String,
    pub intent_hash: String,
    pub recipient_commitment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aztec_recipient_short: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qr_url: Option<String>,
    pub tor_routed: bool,
    pub local_proof_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_trust_anchor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_commitment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nullifier_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deposit_nonce: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_hash_hex: Option<String>,
    #[serde(default)]
    pub claim_started: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_commitment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo_tag: Option<String>,
    pub revision: u64,
    pub created_at: String,
    pub expires_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

impl AztecZkTlsHandoffSession {
    pub fn effective_status(&self, now_unix: i64) -> AztecZkTlsStatus {
        // Older versions called preparation "Shielded" and stored a claim ID as a note.
        if self.status == AztecZkTlsStatus::SettledShielded && !self.has_claim_receipt() {
            return AztecZkTlsStatus::ProvingAztecNote;
        }
        if self.status == AztecZkTlsStatus::ProvingAztecNote {
            return self.status;
        }
        if !self.status.is_terminal()
            && chrono::DateTime::parse_from_rfc3339(&self.expires_at)
                .ok()
                .is_some_and(|dt| dt.timestamp() <= now_unix)
        {
            return AztecZkTlsStatus::Expired;
        }
        self.status
    }

    fn has_claim_receipt(&self) -> bool {
        self.claim_started
            && self
                .claim_id
                .as_ref()
                .is_some_and(|id| !id.trim().is_empty())
            && [self.tx_hash.as_deref(), self.note_commitment.as_deref()]
                .into_iter()
                .flatten()
                .any(is_receipt_hash)
    }

    pub fn can_claim(&self) -> bool {
        self.status == AztecZkTlsStatus::ProvingAztecNote
            && self.claim_id.is_some()
            && !self.claim_started
    }

    pub fn matches_account(&self, address: &str) -> bool {
        let expected = self
            .claim_account
            .as_ref()
            .unwrap_or(&self.recipient_commitment);
        *expected == recipient_digest(address, &self.session_id)
    }

    pub fn can_approve_for(&self, address: &str) -> bool {
        !address.trim().is_empty()
            && (self.matches_account(address)
                || self.recipient_commitment == recipient_digest("unbound", &self.session_id))
    }

    pub fn matches_claim(&self, record: &Value) -> bool {
        let same_id = self
            .claim_id
            .as_deref()
            .is_some_and(|id| record["claimId"].as_str() == Some(id));
        let same_session = record["handoffSessionId"].as_str() == Some(self.session_id.as_str());
        let hash = receipt_hash(&record["secretHashHex"]);
        let same_deposit = self.deposit_nonce.is_some()
            && self.deposit_nonce == record["depositNonce"].as_u64()
            && self.secret_hash_hex.is_some()
            && self.secret_hash_hex == hash;
        (same_id || same_session || same_deposit)
            && (self.claim_id.is_none() || same_id)
            && (record.get("handoffSessionId").is_none() || same_session)
            && (self.deposit_nonce.is_none()
                || record.get("depositNonce").is_none()
                || self.deposit_nonce == record["depositNonce"].as_u64())
            && (self.secret_hash_hex.is_none()
                || record.get("secretHashHex").is_none()
                || self.secret_hash_hex == hash)
    }
}

fn recipient_digest(address: &str, session_id: &str) -> String {
    format!(
        "sha256:{}",
        sha256_hex(format!("aztec-recipient-v1:{address}:{session_id}").as_bytes())
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AztecHandoffQRPointer {
    pub v: u32,
    pub session_id: String,
    pub action: AztecZkTlsAction,
    pub network: String,
    #[serde(rename = "fp")]
    pub fingerprint: String,
    pub expires_at: String,
}

pub struct AztecHandoffQRCodec;

impl AztecHandoffQRCodec {
    pub fn is_valid_fingerprint(fp: &str) -> bool {
        fp.len() == 16
            && fp.bytes().all(|b| b.is_ascii_hexdigit())
            && !fp.eq_ignore_ascii_case(ZERO_AZTEC_FINGERPRINT)
    }

    pub fn is_preview_network(network: &str) -> bool {
        matches!(network, "aztec-sandbox" | "aztec-testnet")
    }

    pub fn is_valid_sha256_prefixed(raw: &str) -> bool {
        raw.strip_prefix("sha256:").is_some_and(|h| {
            h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    }

    fn is_valid_fields(session_id: &str, network: &str, fp: &str, expires_at: &str) -> bool {
        session_id.len() == 36
            && Uuid::parse_str(session_id).is_ok()
            && Self::is_preview_network(network)
            && Self::is_valid_fingerprint(fp)
            && chrono::DateTime::parse_from_rfc3339(expires_at).is_ok()
    }

    pub fn encode_url(
        session_id: &str,
        action: AztecZkTlsAction,
        network: &str,
        fp: &str,
        expires_at: &str,
    ) -> Option<String> {
        if !Self::is_valid_fields(session_id, network, fp, expires_at) {
            return None;
        }
        let exp = expires_at.replace(':', "%3A").replace('+', "%2B");
        Some(format!(
            "regentsmobile://aztec-handoff?v=1&sessionId={}&action={}&network={network}&fp={}&expiresAt={exp}",
            session_id.to_ascii_lowercase(),
            action.wire_str(),
            fp.to_ascii_lowercase(),
        ))
    }

    pub fn parse_url(raw: &str) -> Option<AztecHandoffQRPointer> {
        if raw.len() > 1024 || raw.trim().is_empty() {
            return None;
        }
        let raw = raw.trim();
        let mut ptr = if raw.starts_with('{') {
            #[derive(Deserialize)]
            #[serde(tag = "type")]
            enum JsonQr {
                #[serde(rename = "aztec_handoff", alias = "aztec-handoff")]
                Handoff(AztecHandoffQRPointer),
            }
            let JsonQr::Handoff(p) = serde_json::from_str(raw).ok()?;
            p
        } else {
            if raw.contains('#') {
                return None;
            }
            let query = raw
                .strip_prefix("regentsmobile://aztec-handoff?")
                .or_else(|| raw.strip_prefix("cloak://aztec-handoff?"))
                .or_else(|| raw.strip_prefix("https://regents.sh/mobile/aztec-handoff?"))?;
            let mut fields = BTreeMap::new();
            for pair in query.split('&') {
                let (k, v) = pair.split_once('=')?;
                if k.is_empty() || v.is_empty() || v.contains('=') || fields.insert(k, v).is_some()
                {
                    return None;
                }
            }
            if fields.len() != 6 || *fields.get("v")? != "1" {
                return None;
            }
            AztecHandoffQRPointer {
                v: 1,
                session_id: fields.get("sessionId")?.to_string(),
                action: AztecZkTlsAction::parse_wire(fields.get("action")?)?,
                network: fields.get("network")?.to_string(),
                fingerprint: fields.get("fp")?.to_string(),
                expires_at: fields
                    .get("expiresAt")?
                    .replace("%3A", ":")
                    .replace("%2B", "+"),
            }
        };
        if ptr.v != 1
            || !Self::is_valid_fields(
                &ptr.session_id,
                &ptr.network,
                &ptr.fingerprint,
                &ptr.expires_at,
            )
        {
            return None;
        }
        ptr.session_id.make_ascii_lowercase();
        ptr.fingerprint.make_ascii_lowercase();
        Some(ptr)
    }
}

/// Checks for banking PII (IBAN/BIC/sort codes/16-digit PANs), secrets, or wire simulation flags.
pub fn contains_revolut_banking_pii(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    for forbidden in [
        "iban",
        "bic",
        "swift",
        "sort code",
        "routing",
        "simulate",
        "mock_proof",
        "fake_proof",
        "bearer ",
        "authorization:",
    ] {
        if lower.contains(forbidden) {
            return true;
        }
    }
    let compact: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if compact.len() >= 15
        && compact.len() <= 34
        && compact.as_bytes()[..2].iter().all(u8::is_ascii_alphabetic)
        && compact.as_bytes()[2..4].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    raw.bytes().filter(u8::is_ascii_digit).count() >= 16
}

pub fn validate_revolut_revtag(raw: &str) -> Result<Option<String>, AztecHandoffError> {
    if contains_revolut_banking_pii(raw) {
        return Err(AztecHandoffError::InvalidInput(
            "Blocked banking PII or forbidden flag in Revtag.".into(),
        ));
    }
    let clean = raw.trim().trim_start_matches('@').to_ascii_lowercase();
    if clean.is_empty() {
        return Ok(None);
    }
    let ok = (3..=32).contains(&clean.len())
        && !clean.starts_with('.')
        && !clean.ends_with('.')
        && !clean.contains("..")
        && clean.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if !ok {
        return Err(AztecHandoffError::InvalidInput(
            "Revtag must be 3–32 characters (a-z, 0-9, ., _, -) with no leading, trailing, or repeated dots.".into(),
        ));
    }
    Ok(Some(format!("@{clean}")))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecHandoffJournal {
    pub schema_version: u32,
    #[serde(default)]
    pub sessions: Vec<AztecZkTlsHandoffSession>,
    /// Anti-replay nullifiers isolated by network (`(network, sha256:...)`). Never FIFO-evicted.
    #[serde(default)]
    pub spent_nullifiers: BTreeSet<(String, String)>,
}

pub fn default_aztec_handoff_path(data_dir: &Path) -> PathBuf {
    data_dir.join("aztec").join("handoffs.json")
}

/// Strictly side-effect-free read of Revolut → zkTLS → Aztec handoff journal.
pub fn load_aztec_handoff_journal_read_only(
    data_dir: &Path,
) -> Result<AztecHandoffJournal, AztecHandoffError> {
    let mut journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir))
            .load_read_only()
            .map_err(|e| AztecHandoffError::JournalIo(e.to_string()))?;
    for item in &mut journal.sessions {
        if item.status == AztecZkTlsStatus::SettledShielded && !item.has_claim_receipt() {
            item.status = AztecZkTlsStatus::ProvingAztecNote;
            item.error_message = Some(
                "Earlier preparation did not confirm a claim. Check the original deposit.".into(),
            );
        }
    }
    Ok(journal)
}

fn check_nullifier_capacity(
    spent: &BTreeSet<(String, String)>,
    network: &str,
    nullifier: &str,
) -> Result<(), AztecHandoffError> {
    let key = (network.to_owned(), nullifier.to_owned());
    if spent.contains(&key) {
        return Err(AztecHandoffError::Conflict(
            "Replay refused: zkTLS nullifier already spent.".into(),
        ));
    }
    let count = spent.iter().filter(|(n, _)| n == network).count();
    if count >= MAX_AZTEC_NULLIFIERS_PER_NET {
        return Err(AztecHandoffError::Conflict(
            "Anti-replay nullifier log is full; refusing new proofs without eviction.".into(),
        ));
    }
    Ok(())
}

pub fn create_aztec_handoff_in_journal(
    data_dir: &Path,
    req: &AztecZkTlsCreateRequest,
    desktop_fingerprint: &str,
    recipient_address: Option<&str>,
    tor_routed: bool,
    now: DateTime<Utc>,
) -> Result<AztecZkTlsHandoffSession, AztecHandoffError> {
    if !AztecHandoffQRCodec::is_valid_fingerprint(desktop_fingerprint) {
        return Err(AztecHandoffError::InvalidInput(
            "Pair Regents Mobile in Phone Companion before creating an Aztec handoff QR.".into(),
        ));
    }
    if req.action == AztecZkTlsAction::Status {
        return Err(AztecHandoffError::InvalidInput(
            "Handoff action must be fund or claim.".into(),
        ));
    }
    if !AztecHandoffQRCodec::is_preview_network(&req.network) {
        return Err(AztecHandoffError::InvalidInput(
            "Aztec mainnet is compile-locked off; use aztec-sandbox or aztec-testnet.".into(),
        ));
    }
    if !(MIN_FIAT_AMOUNT_MINOR..=MAX_FIAT_AMOUNT_MINOR).contains(&req.fiat_amount_minor) {
        return Err(AztecHandoffError::InvalidInput(
            "Revolut zkTLS amount must be between 1.00 and 5,000.00.".into(),
        ));
    }
    let revtag = match req.revolut_revtag.as_deref() {
        Some(raw) => validate_revolut_revtag(raw)?,
        None => None,
    };
    let memo_tag = match req
        .memo_tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(m) => {
            if contains_revolut_banking_pii(m) || m.len() > 64 {
                return Err(AztecHandoffError::InvalidInput(
                    "Memo blocked by banking PII or 64-char limit.".into(),
                ));
            }
            Some(m.to_owned())
        }
        None => None,
    };

    let sid = Uuid::new_v4().to_string();
    let created_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let expires_at = (now + Duration::minutes(HANDOFF_TTL_MINS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let intent_json = json!({
        "action": req.action,
        "fiatCurrency": req.fiat_currency,
        "fiatAmountMinor": req.fiat_amount_minor,
        "targetAsset": req.target_asset,
        "network": req.network,
        "zkTlsScheme": req.zk_tls_scheme,
        "revolutRevtag": revtag,
        "memoTag": memo_tag,
    });
    let intent_hash = sha256_prefixed_jcs(&intent_json)
        .map_err(|e| AztecHandoffError::InvalidInput(format!("Intent digest failed: {e}")))?;
    let qr_url = AztecHandoffQRCodec::encode_url(
        &sid,
        req.action,
        &req.network,
        desktop_fingerprint,
        &expires_at,
    )
    .ok_or_else(|| AztecHandoffError::InvalidInput("Could not encode valid handoff QR.".into()))?;
    let recipient_commitment = recipient_digest(recipient_address.unwrap_or("unbound"), &sid);
    let aztec_recipient_short = recipient_address
        .map(str::trim)
        .filter(|a| a.len() >= 12)
        .map(|a| format!("{}…{}", &a[..6], &a[a.len() - 4..]));
    let session = AztecZkTlsHandoffSession {
        session_id: sid,
        status: AztecZkTlsStatus::IntentReady,
        action: req.action,
        network: req.network.clone(),
        is_preview_network: true,
        fiat_rail: "revolut".into(),
        revolut_revtag: revtag,
        revolut_pay_url: None,
        expected_amount_display: req.fiat_currency.format_minor(req.fiat_amount_minor),
        fiat_currency: req.fiat_currency,
        fiat_amount_minor: req.fiat_amount_minor,
        target_asset: req.target_asset,
        zk_tls_scheme: req.zk_tls_scheme,
        notary_label: req.zk_tls_scheme.default_notary_label().into(),
        intent_hash,
        recipient_commitment,
        aztec_recipient_short,
        qr_url: Some(qr_url),
        tor_routed,
        local_proof_verified: false,
        verified_trust_anchor: None,
        proof_commitment: None,
        nullifier_hash: None,
        approval_id: None,
        claim_account: None,
        claim_id: None,
        deposit_nonce: None,
        secret_hash_hex: None,
        claim_started: false,
        note_commitment: None,
        tx_hash: None,
        memo_tag,
        revision: 1,
        created_at: created_at.clone(),
        expires_at,
        updated_at: created_at,
        error_message: None,
    };

    let journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir));
    let now_ts = now.timestamp();
    journal
        .mutate(|j| {
            j.schema_version = 1;
            while j.sessions.len() >= MAX_AZTEC_SESSIONS {
                let Some(idx) = j
                    .sessions
                    .iter()
                    .rposition(|s| s.effective_status(now_ts).is_terminal())
                else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Maximum active handoff sessions (64) reached; decline or wait for expiry.",
                    ));
                };
                j.sessions.remove(idx);
            }
            j.sessions.insert(0, session.clone());
            Ok(session)
        })
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidInput {
                AztecHandoffError::Conflict(e.to_string())
            } else {
                AztecHandoffError::JournalIo(e.to_string())
            }
        })
}

/// Validates and cryptographically verifies a submitted Revolut zkTLS proof.
/// Sets `local_proof_verified = true` ONLY when `verify_zktls_proof` succeeds.
pub fn submit_aztec_handoff_proof_in_journal(
    data_dir: &Path,
    submission: &AztecZkTlsProofSubmission,
    verify_cfg: &ZkTlsVerifyConfig,
    tor_routed: bool,
    now: DateTime<Utc>,
) -> Result<(AztecZkTlsHandoffSession, VerifiedZkTlsProof), AztecHandoffError> {
    if !AztecHandoffQRCodec::is_valid_sha256_prefixed(&submission.proof_commitment)
        || !AztecHandoffQRCodec::is_valid_sha256_prefixed(&submission.nullifier_hash)
    {
        return Err(AztecHandoffError::InvalidInput(
            "proofCommitment and nullifierHash must be lowercase sha256:<64-hex> digests.".into(),
        ));
    }
    let current = load_aztec_handoff_journal_read_only(data_dir)?;
    let Some(existing) = current
        .sessions
        .iter()
        .find(|s| s.session_id.eq_ignore_ascii_case(&submission.session_id))
    else {
        return Err(AztecHandoffError::NotFound(
            "Aztec handoff session not found.".into(),
        ));
    };
    let eff = existing.effective_status(now.timestamp());
    if !matches!(
        eff,
        AztecZkTlsStatus::IntentReady | AztecZkTlsStatus::PaymentInitiated
    ) {
        return Err(AztecHandoffError::Conflict(
            "Proof intake requires an active IntentReady or PaymentInitiated handoff.".into(),
        ));
    }
    if submission.proof_scheme != existing.zk_tls_scheme {
        return Err(AztecHandoffError::VerificationFailed(
            "Submitted zkTLS scheme does not match the created handoff intent.".into(),
        ));
    }
    if submission.public_signals.fiat_currency != existing.fiat_currency
        || submission.public_signals.fiat_amount_minor != existing.fiat_amount_minor
        || !submission
            .public_signals
            .intent_hash
            .eq_ignore_ascii_case(&existing.intent_hash)
        || !submission
            .public_signals
            .recipient_commitment
            .eq_ignore_ascii_case(&existing.recipient_commitment)
    {
        return Err(AztecHandoffError::VerificationFailed(
            "Submitted public signals do not match the desktop handoff intent.".into(),
        ));
    }
    check_nullifier_capacity(
        &current.spent_nullifiers,
        &existing.network,
        &submission.nullifier_hash,
    )?;

    let verified = verify_zktls_proof(
        &ZkTlsVerifyInput {
            scheme: submission.proof_scheme,
            session_id: &existing.session_id,
            intent_hash: &existing.intent_hash,
            nullifier_hash: &submission.nullifier_hash,
            fiat_currency: existing.fiat_currency.code(),
            fiat_amount_minor: existing.fiat_amount_minor,
            proof_commitment: &submission.proof_commitment,
            proof_payload_base64: &submission.proof_payload_base64,
            now,
        },
        verify_cfg,
    )
    .map_err(|e| AztecHandoffError::VerificationFailed(e.to_string()))?;

    let sid = existing.session_id.clone();
    let journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir));
    let updated = journal
        .mutate(|j| {
            let Some(entry) = j.sessions.iter_mut().find(|s| s.session_id == sid) else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Aztec handoff session not found.",
                ));
            };
            if entry.revision != existing.revision {
                return Err(std::io::Error::other(
                    "The handoff changed while verifying proof.",
                ));
            }
            if let Err(e) = check_nullifier_capacity(
                &j.spent_nullifiers,
                &entry.network,
                &submission.nullifier_hash,
            ) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    e.to_string(),
                ));
            }
            entry.proof_commitment = Some(submission.proof_commitment.to_ascii_lowercase());
            entry.nullifier_hash = Some(submission.nullifier_hash.to_ascii_lowercase());
            entry.notary_label = submission.notary_label.trim().chars().take(80).collect();
            entry.local_proof_verified = true;
            entry.verified_trust_anchor = Some(verified.trust_anchor_id.clone());
            entry.tor_routed = tor_routed;
            entry.status = AztecZkTlsStatus::AwaitingDesktopApproval;
            entry.approval_id = Some(Uuid::new_v4().to_string());
            entry.revision = entry.revision.saturating_add(1);
            entry.updated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            entry.error_message = None;
            Ok(entry.clone())
        })
        .map_err(|e| AztecHandoffError::JournalIo(e.to_string()))?;

    Ok((updated, verified))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsApprovalIntent {
    pub session_id: String,
    pub network: String,
    pub intent_hash: String,
    pub proof_commitment: String,
    pub nullifier_hash: String,
    pub fiat_currency: AztecFiatCurrency,
    pub fiat_amount_minor: i64,
    pub max_cost_micro_usd: u64,
}

impl AztecZkTlsApprovalIntent {
    pub fn canonical_args_sha256(&self) -> Result<String, AztecHandoffError> {
        sha256_prefixed_jcs(self)
            .map_err(|e| AztecHandoffError::ApprovalFailed(format!("JCS digest failed: {e}")))
    }

    pub fn destination(&self) -> String {
        format!("aztec:{}:{}", self.network, self.session_id)
    }
}

pub fn mint_aztec_handoff_approval_binding(
    data_dir: &Path,
    intent: &AztecZkTlsApprovalIntent,
    policy: &PolicySnapshot,
    approving_principal_id: Uuid,
    approving_device_id: &str,
    ttl_seconds: i64,
    now: DateTime<Utc>,
) -> Result<ApprovalBindingV3, AztecHandoffError> {
    if approving_principal_id.is_nil() {
        return Err(AztecHandoffError::ApprovalFailed(
            "approvingPrincipalId must be a non-nil owner principal UUID".into(),
        ));
    }
    let live_epoch = PolicyEpochStore::open(data_dir)
        .current(now)
        .ok()
        .flatten()
        .map(|s| s.policy_epoch)
        .unwrap_or(policy.policy_epoch);
    let mut live_policy = policy.clone();
    live_policy.policy_epoch = live_epoch;
    let args_hash = intent.canonical_args_sha256()?;
    let expires = now + Duration::seconds(ttl_seconds.clamp(60, 900));
    Ok(ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: "aztec.revolut_zktls_settle".into(),
        stage: ApprovalStage::Execute,
        destination: intent.destination(),
        artifact_or_args_sha256: args_hash,
        max_cost_micro_usd: intent.max_cost_micro_usd,
        currency: intent.fiat_currency.code().into(),
        expires_at_rfc3339: expires.to_rfc3339(),
        policy_epoch: live_policy.policy_epoch,
        posture_hash: live_policy.posture_hash,
        challenge_nonce: Uuid::new_v4().to_string(),
        approving_principal_id,
        approving_device_id: approving_device_id.to_owned(),
    })
}

pub fn verify_aztec_handoff_approval(
    binding: &ApprovalBindingV3,
    intent: &AztecZkTlsApprovalIntent,
    live_policy: &PolicySnapshot,
    now: DateTime<Utc>,
) -> Result<(), AztecHandoffError> {
    let args_hash = intent.canonical_args_sha256()?;
    verify_approval_binding_for_execution(
        binding,
        &ExecutionRevalidationInput {
            live_policy,
            expected_operation_kind: "aztec.revolut_zktls_settle",
            expected_stage: ApprovalStage::Execute,
            expected_destination: &intent.destination(),
            live_artifact_or_args_sha256: &args_hash,
            actual_cost_micro_usd: intent.max_cost_micro_usd,
            expected_currency: intent.fiat_currency.code(),
            now,
        },
    )
    .map_err(|e| AztecHandoffError::ApprovalFailed(e.to_string()))
}

/// Atomically verifies `local_proof_verified == true`, revalidates `ApprovalBindingV3`,
/// consumes the network-isolated nullifier without FIFO eviction, and marks the session
/// `ProvingAztecNote` ready for live PXE settlement.
pub fn approve_aztec_handoff_in_journal(
    data_dir: &Path,
    session_id: &str,
    account: &str,
    binding: &ApprovalBindingV3,
    live_policy: &PolicySnapshot,
    tor_routed: bool,
    now: DateTime<Utc>,
) -> Result<AztecZkTlsHandoffSession, AztecHandoffError> {
    let current = load_aztec_handoff_journal_read_only(data_dir)?;
    let Some(entry) = current
        .sessions
        .iter()
        .find(|s| s.session_id.eq_ignore_ascii_case(session_id))
    else {
        return Err(AztecHandoffError::NotFound(
            "Aztec handoff session not found.".into(),
        ));
    };
    if entry.effective_status(now.timestamp()) != AztecZkTlsStatus::AwaitingDesktopApproval {
        return Err(AztecHandoffError::Conflict(
            "Handoff session is not awaiting desktop approval.".into(),
        ));
    }
    if !entry.local_proof_verified {
        return Err(AztecHandoffError::VerificationFailed(
            "Refusing settlement: cryptographic zkTLS verification has not passed.".into(),
        ));
    }
    let proof_commitment = entry
        .proof_commitment
        .as_deref()
        .filter(|h| AztecHandoffQRCodec::is_valid_sha256_prefixed(h))
        .ok_or_else(|| {
            AztecHandoffError::VerificationFailed("Missing valid proof commitment.".into())
        })?;
    let nullifier = entry
        .nullifier_hash
        .as_deref()
        .filter(|h| AztecHandoffQRCodec::is_valid_sha256_prefixed(h))
        .ok_or_else(|| {
            AztecHandoffError::VerificationFailed("Missing valid nullifier hash.".into())
        })?;

    let intent = AztecZkTlsApprovalIntent {
        session_id: entry.session_id.clone(),
        network: entry.network.clone(),
        intent_hash: entry.intent_hash.clone(),
        proof_commitment: proof_commitment.to_owned(),
        nullifier_hash: nullifier.to_owned(),
        fiat_currency: entry.fiat_currency,
        fiat_amount_minor: entry.fiat_amount_minor,
        max_cost_micro_usd: (entry.fiat_amount_minor.max(0) as u64).saturating_mul(10_000),
    };
    verify_aztec_handoff_approval(binding, &intent, live_policy, now)?;

    let sid = entry.session_id.clone();
    if !entry.can_approve_for(account) {
        return Err(AztecHandoffError::Conflict(
            "Open the original Aztec account.".into(),
        ));
    }
    let nullifier_owned = nullifier.to_owned();
    let journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir));
    journal
        .mutate(|j| {
            let Some(item) = j.sessions.iter_mut().find(|s| s.session_id == sid) else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Aztec handoff session not found.",
                ));
            };
            if item.revision != entry.revision
                || item.status != AztecZkTlsStatus::AwaitingDesktopApproval
            {
                return Err(std::io::Error::other(
                    "The handoff changed during approval.",
                ));
            }
            if let Err(e) =
                check_nullifier_capacity(&j.spent_nullifiers, &item.network, &nullifier_owned)
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    e.to_string(),
                ));
            }
            j.spent_nullifiers
                .insert((item.network.clone(), nullifier_owned));
            item.tor_routed = tor_routed;
            item.status = AztecZkTlsStatus::ProvingAztecNote;
            item.claim_account = Some(recipient_digest(account, &sid));
            item.revision = item.revision.saturating_add(1);
            item.updated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            item.error_message = None;
            Ok(item.clone())
        })
        .map_err(|e| AztecHandoffError::JournalIo(e.to_string()))
}

/// Preparation creates a receipt to look up. Only an explicit completed claim can settle it.
pub enum AztecClaimUpdate<'a> {
    Prepared(&'a Value),
    Start,
    Report(&'a Value),
}

fn is_receipt_hash(text: &str) -> bool {
    let hex = text.strip_prefix("0x").unwrap_or(text);
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) && hex.bytes().any(|b| b != b'0')
}

fn receipt_hash(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| is_receipt_hash(text))
        .map(str::to_ascii_lowercase)
}

pub fn record_aztec_handoff_settlement(
    data_dir: &Path,
    session: &AztecZkTlsHandoffSession,
    update: AztecClaimUpdate<'_>,
    now: DateTime<Utc>,
) -> Result<AztecZkTlsHandoffSession, AztecHandoffError> {
    let journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir));
    journal.mutate(|j| {
        let Some(index) = j.sessions.iter().position(|s| s.session_id == session.session_id) else {
            return Err(std::io::Error::other("Handoff not found."));
        };
        let item = &j.sessions[index];
        if item.status != AztecZkTlsStatus::ProvingAztecNote || item.revision != session.revision
            || item.claim_account.is_none()
        {
            return Err(std::io::Error::other("The handoff changed. Check its current status."));
        }
        let mut next = item.clone();
        let claim_id = |v: &Value| v["claimId"].as_str().filter(|id| !id.is_empty() && *id == id.trim()).map(str::to_owned);
        match update {
            AztecClaimUpdate::Prepared(value) => {
                if item.claim_id.is_some() || item.claim_started || item.deposit_nonce.is_some()
                    || value.get("handoffSessionId").is_some_and(|id| id.as_str() != Some(item.session_id.as_str()))
                {
                    return Err(std::io::Error::other("Preparation does not match this handoff."));
                }
                next.claim_id = claim_id(value);
                next.deposit_nonce = value["depositNonce"].as_u64();
                next.secret_hash_hex = receipt_hash(&value["secretHashHex"]);
            }
            AztecClaimUpdate::Start => {
                if !item.can_claim() {
                    return Err(std::io::Error::other("Check the existing claim before taking further action."));
                }
                next.claim_started = true;
            }
            AztecClaimUpdate::Report(value) => {
                if !item.matches_claim(value) || claim_id(value).is_none() {
                    return Err(std::io::Error::other("Claim evidence does not match this handoff."));
                }
                next.claim_id = claim_id(value);
                let status = value["status"].as_str();
                if matches!(status, Some("claiming" | "claimed" | "outcome_unknown")) {
                    next.claim_started = true;
                    if let Some(hash) = receipt_hash(&value["txHash"]) {
                        if item.tx_hash.as_ref().is_some_and(|previous| *previous != hash) {
                            return Err(std::io::Error::other("The reported transaction changed. Check the original claim."));
                        }
                        next.tx_hash = Some(hash);
                    }
                }
                if status == Some("claimed") {
                    next.note_commitment = receipt_hash(&value["noteCommitment"]);
                    if next.has_claim_receipt() {
                        next.status = AztecZkTlsStatus::SettledShielded;
                    }
                }
            }
        }
        if let Some(id) = &next.claim_id
            && j.sessions.iter().any(|s| s.session_id != item.session_id && s.network == item.network && s.claim_id.as_ref() == Some(id))
        {
            return Err(std::io::Error::other("More than one handoff refers to this claim."));
        }
        next.error_message = if next.status == AztecZkTlsStatus::SettledShielded || next.can_claim() {
            None
        } else {
            Some("Claim completion is unconfirmed. Check the original deposit before taking further action.".into())
        };
        if &next != item {
            next.revision = next.revision.saturating_add(1);
            next.updated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            j.sessions[index] = next.clone();
        }
        Ok(next)
    }).map_err(|e| AztecHandoffError::JournalIo(e.to_string()))
}

pub fn decline_aztec_handoff_in_journal(
    data_dir: &Path,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<AztecZkTlsHandoffSession, AztecHandoffError> {
    let journal =
        OwnerOnlyJournal::<AztecHandoffJournal>::new(default_aztec_handoff_path(data_dir));
    journal
        .mutate(|j| {
            let Some(item) = j
                .sessions
                .iter_mut()
                .find(|s| s.session_id.eq_ignore_ascii_case(session_id))
            else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Aztec handoff session not found.",
                ));
            };
            if item.status == AztecZkTlsStatus::ProvingAztecNote
                || item.status.is_terminal()
                || item.effective_status(now.timestamp()).is_terminal()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Handoff session is already terminal.",
                ));
            }
            item.status = AztecZkTlsStatus::Rejected;
            item.error_message = Some("Declined by desktop owner.".into());
            item.revision = item.revision.saturating_add(1);
            item.updated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            Ok(item.clone())
        })
        .map_err(|e| AztecHandoffError::JournalIo(e.to_string()))
}
