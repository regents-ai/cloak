//! Trust & Proofs on Windows: the NEAR hardware checks that passed in this
//! session, this copy's release facts, the zkAPI deposit expiry, and the redacted
//! receipt of each cloud Chat turn, saved and checked byte for byte in the Mac's
//! receipt format (`app/Sources/CloakChat/CloudReceiptBundle.swift`).

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, SubsecRound, Utc};
use cloak_core::{
    CloakConfig, ProofFreshness, TrustUsageSummary, format_diem, format_micro_usd,
    write_owner_only_atomically,
};
use cloak_door::{NearAttestationProof, VeniceCost, locate_near_sidecar};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::contract::{
    DoorRoute, NearSignatureDto, NearSignedDto, SecurityProfile, SentRequestDto, VenicePays,
};
use crate::{AppError, CloakRuntime, DEFAULT_NEAR_MODEL};

/// The Mac's `CloudReceiptBundle.redactionPolicy`, word for word.
const REDACTION_POLICY: &str =
    "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.";
/// The receipt format both apps write.
const SCHEMA_VERSION: i64 = 1;
/// The largest receipt file Cloak reads.
const MAX_RECEIPT_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// How long one Windows PowerShell check may run before Cloak ends it.
#[cfg_attr(not(windows), allow(dead_code))]
const POWERSHELL_LIMIT: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Session facts
// ---------------------------------------------------------------------------

/// A NEAR hardware check that passed, and whether it went through Tor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedCheck {
    proof: NearAttestationProof,
    via_tor: bool,
}

impl PassedCheck {
    fn checked_at(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(i64::try_from(self.proof.passed_at).ok()?, 0)
    }

    /// The Mac's `teeAttestation` for `model`, dated when the check passed.
    fn attestation(&self, model: &str) -> Option<AttestationSummary> {
        Some(AttestationSummary {
            checked_at: ReceiptTime::new(self.checked_at()?),
            is_hybrid_post_quantum_tls: self.proof.hybrid_pqc,
            model_id: model.to_string(),
            tls_key_exchange: self.proof.tls_key_exchange.clone(),
            tls_protocol: self.proof.tls_protocol.clone(),
        })
    }

    fn details(&self) -> Option<HardwareCheckDto> {
        Some(HardwareCheckDto {
            checked_at: self.checked_at()?,
            model_servers: self.proof.model_servers,
            gpus: self.proof.gpus,
            tls_protocol: self.proof.tls_protocol.clone(),
            tls_cipher_suite: self.proof.tls_cipher_suite.clone(),
            tls_key_exchange: self.proof.tls_key_exchange.clone(),
            post_quantum: self.proof.hybrid_pqc,
            via_tor: self.via_tor,
        })
    }
}

#[derive(Debug, Default)]
struct TrustSession {
    checks: HashMap<String, PassedCheck>,
    check_stop: Option<&'static str>,
    receipts: Vec<ReceiptEntry>,
    /// Newest first, at most `MAX_CRYPTO_SESSIONS`.
    sessions: VecDeque<CryptoSessionDto>,
}

/// The most NEAR sessions kept, as the Mac's `NearMode.maxCryptoSessions`.
const MAX_CRYPTO_SESSIONS: usize = 12;

/// What Trust & Proofs knows in this session, as the Mac's `NearMode` keeps it:
/// the hardware check that passed for each NEAR model, why the last one stopped,
/// and the redacted receipt of each cloud Chat turn. Never holds a message's text.
#[derive(Debug, Default)]
pub struct TrustState {
    session: Mutex<TrustSession>,
    release: OnceCell<ReleaseDto>,
}

impl TrustState {
    /// The facts, even after a panic elsewhere while they were held, so a check
    /// that passed is never lost to a failed lock.
    fn session(&self) -> MutexGuard<'_, TrustSession> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn check_passed(&self, model: &str, proof: &NearAttestationProof, via_tor: bool) {
        let mut session = self.session();
        session.checks.insert(
            model.to_string(),
            PassedCheck {
                proof: proof.clone(),
                via_tor,
            },
        );
        session.check_stop = None;
        // A session counts once its handshake names the key exchange, as the Mac's
        // `NearMode.recordCryptoSession`.
        if let Some(kex) = &proof.tls_key_exchange {
            session.sessions.push_front(CryptoSessionDto {
                recorded_at: Utc::now(),
                via_tor,
                tls_protocol: proof.tls_protocol.clone().unwrap_or_else(|| "TLS".to_string()),
                tls_key_exchange: kex.clone(),
            });
            session.sessions.truncate(MAX_CRYPTO_SESSIONS);
        }
    }

    /// The NEAR sessions of this run, newest first. They are held in memory only.
    fn sessions(&self) -> Vec<CryptoSessionDto> {
        self.session().sessions.iter().cloned().collect()
    }

    /// Forgets the check for `model`, keeping why it stopped from the stop's `code`.
    pub fn check_stopped(&self, model: &str, code: &str) {
        let mut session = self.session();
        session.checks.remove(model);
        session.check_stop = Some(stop_reason(code));
    }

    /// Forgets every check, as the Mac does once the Security Profile turns NEAR off.
    pub fn clear_checks(&self) {
        let mut session = self.session();
        session.checks.clear();
        session.check_stop = None;
    }

    /// Keeps `entry`, replacing an earlier receipt of the same turn.
    pub fn record_receipt(&self, entry: ReceiptEntry) {
        let mut session = self.session();
        session
            .receipts
            .retain(|kept| kept.receipt_id != entry.receipt_id);
        session.receipts.push(entry);
    }

    /// Removes session receipts matching any of `raw_ids` (e.g. when a chat is deleted).
    pub fn remove_receipts_by_str(&self, raw_ids: &[String]) {
        if raw_ids.is_empty() {
            return;
        }
        let parsed: Vec<ReceiptId> = raw_ids.iter().filter_map(|s| ReceiptId::parse(s)).collect();
        if parsed.is_empty() {
            return;
        }
        let mut session = self.session();
        session
            .receipts
            .retain(|kept| !parsed.contains(&kept.receipt_id));
    }

    fn receipt(&self, id: ReceiptId) -> Option<ReceiptEntry> {
        self.session()
            .receipts
            .iter()
            .find(|kept| kept.receipt_id == id)
            .cloned()
    }

    fn view(&self, model: &str) -> (Option<PassedCheck>, Option<&'static str>, Vec<ReceiptEntry>) {
        let session = self.session();
        (
            session.checks.get(model).cloned(),
            session.check_stop,
            session.receipts.clone(),
        )
    }
}

/// Whether a NEAR stop with this code ends the check that passed. The Mac drops
/// its proof when the check itself fails or its helper can't be reached or read
/// (`NearMode.swift`, `.fetch, .refused, .pin, .helper, .ended`), and keeps it when
/// NEAR or the model answered.
pub fn stop_drops_check(code: &str) -> bool {
    matches!(
        code,
        "attestation_failed"
            | "near_unreachable"
            | "near_sidecar_missing"
            | "near_sidecar_changed"
            | "near_sidecar_spawn_failed"
            | "near_sidecar_io"
            | "near_sidecar_empty"
            | "near_timed_out"
            | "invalid_upstream_response"
    )
}

/// Why a hardware check stopped, in plain words. The Mac shows the helper's own
/// text, which names its parts; the screen here says what happened instead.
fn stop_reason(code: &str) -> &'static str {
    match code {
        "attestation_failed" => "NEAR's hardware proof didn't pass Cloak's check.",
        "near_unreachable" => "Cloak couldn't reach NEAR to check its hardware.",
        "near_timed_out" => "NEAR didn't answer the hardware check in time.",
        "near_sidecar_missing" => "The part of Cloak that checks NEAR is missing. Reinstall Cloak.",
        "near_sidecar_changed" => "The part of Cloak that checks NEAR has changed. Reinstall Cloak.",
        "near_sidecar_spawn_failed"
        | "near_sidecar_io"
        | "near_sidecar_empty"
        | "invalid_upstream_response" => {
            "The part of Cloak that checks NEAR stopped before it finished."
        }
        _ => "The last hardware check didn't finish.",
    }
}

// ---------------------------------------------------------------------------
// Receipts in the Mac's format
// ---------------------------------------------------------------------------

/// A moment in a receipt: whole seconds in UTC, as the Mac's `.iso8601` dates
/// are written, so `2026-12-05T20:00:00Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReceiptTime(DateTime<Utc>);

impl ReceiptTime {
    fn new(at: DateTime<Utc>) -> Self {
        Self(at.trunc_subsecs(0))
    }

    fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let shaped = bytes.len() == 20
            && bytes.iter().enumerate().all(|(at, byte)| match at {
                4 | 7 => *byte == b'-',
                10 => *byte == b'T',
                13 | 16 => *byte == b':',
                19 => *byte == b'Z',
                _ => byte.is_ascii_digit(),
            });
        if !shaped {
            return None;
        }
        NaiveDateTime::parse_from_str(&text[..19], "%Y-%m-%dT%H:%M:%S")
            .ok()
            .map(|at| Self(at.and_utc()))
    }
}

impl Serialize for ReceiptTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0.format("%Y-%m-%dT%H:%M:%SZ"))
    }
}

impl<'de> Deserialize<'de> for ReceiptTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not a receipt time"))
    }
}

/// A turn's number, written in capitals as the Mac writes a `UUID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptId(Uuid);

impl ReceiptId {
    fn parse(text: &str) -> Option<Self> {
        if text.len() != 36 {
            return None;
        }
        Uuid::try_parse(text).ok().map(Self)
    }
}

impl Serialize for ReceiptId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.hyphenated().encode_upper(&mut Uuid::encode_buffer()))
    }
}

impl<'de> Deserialize<'de> for ReceiptId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not a receipt number"))
    }
}

// Every receipt struct lists its fields in the order the Mac's `.sortedKeys` writes them.

/// The Mac's `CloudReceiptBundle.BuildPosture`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildPosture {
    #[serde(rename = "appleCDHash", skip_serializing_if = "Option::is_none")]
    apple_cd_hash: Option<String>,
    #[serde(rename = "appleTeamID", skip_serializing_if = "Option::is_none")]
    apple_team_id: Option<String>,
    #[serde(rename = "binarySHA256", skip_serializing_if = "Option::is_none")]
    binary_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pq_key_fingerprint: Option<String>,
    release: String,
    security_profile: String,
}

impl BuildPosture {
    fn windows(release: String, security_profile: &str, binary_sha256: Option<String>) -> Self {
        Self {
            apple_cd_hash: None,
            apple_team_id: None,
            binary_sha256,
            pq_key_fingerprint: None,
            release,
            security_profile: security_profile.to_string(),
        }
    }
}

/// The Mac's `CloudReceiptBundle.AttestationSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttestationSummary {
    checked_at: ReceiptTime,
    #[serde(rename = "isHybridPostQuantumTLS")]
    is_hybrid_post_quantum_tls: bool,
    #[serde(rename = "modelID")]
    model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_key_exchange: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_protocol: Option<String>,
}

/// The Mac's `CloudReceiptBundle.SignatureSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_id: Option<String>,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_algo: Option<String>,
    verified: bool,
}

impl From<&NearSignatureDto> for SignatureSummary {
    fn from(signature: &NearSignatureDto) -> Self {
        let verified = |kind: &str, signed: &NearSignedDto| Self {
            chat_id: Some(signed.completion.clone()),
            kind: kind.to_string(),
            request_hash: Some(signed.request_hash.clone()),
            response_hash: Some(signed.response_hash.clone()),
            signing_address: Some(signed.signer_key.clone()),
            signing_algo: Some(signed.algorithm.clone()),
            verified: true,
        };
        let unverified = |chat_id: Option<String>| Self {
            chat_id,
            kind: "unverified".to_string(),
            request_hash: None,
            response_hash: None,
            signing_address: None,
            signing_algo: None,
            verified: false,
        };
        match signature {
            NearSignatureDto::ModelVerified(signed) => verified("provider_tee", signed),
            NearSignatureDto::GatewayVerified(signed) => verified("gateway", signed),
            NearSignatureDto::Unavailable { completion } => unverified(completion.clone()),
            NearSignatureDto::InvalidBlocked | NearSignatureDto::UnavailableBlocked => {
                unverified(None)
            }
        }
    }
}

/// The Mac's `CloudReceiptBundle.Entry`: what one cloud turn sent and where,
/// with a digest of the message as sent, never its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    degraded_notice: Option<String>,
    destination: String,
    model_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    near_signature: Option<SignatureSummary>,
    #[serde(rename = "outgoingTextSHA256")]
    outgoing_text_sha256: String,
    prior_turn_count: i64,
    provider_name: String,
    #[serde(rename = "receiptID")]
    receipt_id: ReceiptId,
    replaced_kinds: Vec<String>,
    replacement_count: i64,
    restored_placeholder_count: i64,
    rewritten_locally: bool,
    sent_at: ReceiptTime,
    spending_detail: String,
    spending_method: String,
    transport: String,
    /// Structured credit/usage receipt (added in Mac 0.6.13, omitted on legacy bundles).
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<TrustUsageSummary>,
}

impl ReceiptEntry {
    /// The receipt of the cloud turn `sent` describes, with `restored` masked
    /// details put back into its reply.
    pub fn from_sent(
        sent: &SentRequestDto,
        signature: Option<&NearSignatureDto>,
        restored: u32,
    ) -> Result<Self, AppError> {
        Self::from_sent_with_usage(sent, signature, restored, None)
    }

    /// Same as [`Self::from_sent`], attaching normalized structured credit/usage
    /// metadata (`CloudUsageReceipt`) hashed inside `bundleSHA256`.
    pub fn from_sent_with_usage(
        sent: &SentRequestDto,
        signature: Option<&NearSignatureDto>,
        restored: u32,
        usage: Option<TrustUsageSummary>,
    ) -> Result<Self, AppError> {
        let unreadable =
            || AppError::InvalidInput("Cloak couldn't read this turn's details.".to_string());
        let receipt_id = ReceiptId::parse(&sent.turn_id).ok_or_else(unreadable)?;
        let sent_at = ReceiptTime::parse(&sent.sent_at).ok_or_else(unreadable)?;
        let mut replaced_kinds = sent.masked_kinds.clone();
        replaced_kinds.sort();
        replaced_kinds.dedup();
        Ok(Self {
            degraded_notice: None,
            destination: sent.destination.clone(),
            model_name: sent.model.clone(),
            near_signature: signature.map(SignatureSummary::from),
            outgoing_text_sha256: sha256_hex(sent.message.as_bytes()),
            prior_turn_count: i64::from(sent.earlier_messages / 2),
            provider_name: sent.route.display_name().to_string(),
            receipt_id,
            replaced_kinds,
            replacement_count: i64::from(sent.masked_count),
            restored_placeholder_count: i64::from(restored),
            rewritten_locally: sent.rewritten_locally,
            sent_at,
            spending_detail: sent.spending_detail.clone(),
            spending_method: sent.spending_method.clone(),
            transport: if sent.via_tor { "Tor" } else { "Direct HTTPS" }.to_string(),
            usage,
        })
    }
}

/// Normalizes a completed or interrupted cloud Chat turn into the Mac's
/// `CloudUsageReceipt` schema without ever fabricating a zero cost when a
/// provider omits usage or fails mid-turn.
pub fn build_turn_usage(
    route: DoorRoute,
    venice_pays: VenicePays,
    venice_cost: Option<&VeniceCost>,
    failed_or_stopped: bool,
) -> TrustUsageSummary {
    match route {
        DoorRoute::Venice => {
            let (funding_kind, rail_label) = match venice_pays {
                VenicePays::Key => ("account_credit", "Venice account — DIEM / credits"),
                VenicePays::Wallet => ("wallet_payment", "Base USDC wallet (Venice x402)"),
            };
            if !failed_or_stopped
                && let Some(cost) = venice_cost
                && cost.has_reported_component()
            {
                let note = match venice_pays {
                    VenicePays::Key => "Reported by Venice API key.",
                    VenicePays::Wallet => "Reported by Venice wallet payment.",
                };
                return TrustUsageSummary {
                    compute_value_micro_usd: cost.total_compute_micro_usd(),
                    cost_source: "reported".to_string(),
                    diem_credits_micro_usd: cost.diem_micro_units(),
                    eth_spent_gwei: None,
                    funding_kind: funding_kind.to_string(),
                    note: note.to_string(),
                    rail_label: Some(rail_label.to_string()),
                    status: "settled".to_string(),
                    usd_credits_micro_usd: cost.usd_micro_units(),
                };
            }
            TrustUsageSummary {
                compute_value_micro_usd: None,
                cost_source: "unknown".to_string(),
                diem_credits_micro_usd: None,
                eth_spent_gwei: None,
                funding_kind: funding_kind.to_string(),
                note: if failed_or_stopped {
                    "Turn stopped or failed before Venice reported usage."
                } else {
                    "Venice omitted usage cost in this response."
                }
                .to_string(),
                rail_label: Some(rail_label.to_string()),
                status: "unresolved".to_string(),
                usd_credits_micro_usd: None,
            }
        }
        DoorRoute::Near => TrustUsageSummary {
            compute_value_micro_usd: None,
            cost_source: "unknown".to_string(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: None,
            funding_kind: "account_credit".to_string(),
            note: if failed_or_stopped {
                "Turn stopped or failed before NEAR AI completed."
            } else {
                "Billed to your NEAR AI account; per-turn USD cost was not returned."
            }
            .to_string(),
            rail_label: Some("NEAR AI account (API key)".to_string()),
            status: "unresolved".to_string(),
            usd_credits_micro_usd: None,
        },
        DoorRoute::Tempo => TrustUsageSummary {
            compute_value_micro_usd: None,
            cost_source: "unknown".to_string(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: None,
            funding_kind: "wallet_payment".to_string(),
            note: if failed_or_stopped {
                "Turn stopped or failed before Boundless settled."
            } else {
                "Paid from your Tempo USDC.e channel."
            }
            .to_string(),
            rail_label: Some("Tempo USDC.e wallet (Boundless)".to_string()),
            status: "unresolved".to_string(),
            usd_credits_micro_usd: None,
        },
        DoorRoute::Surplus => TrustUsageSummary {
            compute_value_micro_usd: None,
            cost_source: "unknown".to_string(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: None,
            funding_kind: "wallet_payment".to_string(),
            note: if failed_or_stopped {
                "Turn stopped or failed before Surplus Intelligence settled."
            } else {
                "Routed through Surplus Intelligence (see per-turn routing receipt)."
            }
            .to_string(),
            rail_label: Some("Surplus Intelligence (Base USDC / API key)".to_string()),
            status: "unresolved".to_string(),
            usd_credits_micro_usd: None,
        },
        DoorRoute::Zkapi => TrustUsageSummary {
            compute_value_micro_usd: None,
            cost_source: "unknown".to_string(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: None,
            funding_kind: "wallet_payment".to_string(),
            note: if failed_or_stopped {
                "Turn stopped or failed before zkAPI settled."
            } else {
                "Deducted from your 30-day zkAPI ETH deposit."
            }
            .to_string(),
            rail_label: Some("Ethereum ETH deposit (zkAPI)".to_string()),
            status: "unresolved".to_string(),
            usd_credits_micro_usd: None,
        },
        DoorRoute::Local => TrustUsageSummary {
            compute_value_micro_usd: Some(0),
            cost_source: "reported".to_string(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: None,
            funding_kind: "account_credit".to_string(),
            note: "Local inference on this PC.".to_string(),
            rail_label: Some("Local AI".to_string()),
            status: "settled".to_string(),
            usd_credits_micro_usd: None,
        },
    }
}

/// Concise human-readable usage summary across entries carrying `Entry.usage`,
/// matching Mac `CloudReceiptBundle.usageSummaryLine`.
fn usage_summary_line(entries: &[ReceiptEntry]) -> Option<String> {
    if !entries.iter().any(|entry| entry.usage.is_some()) {
        return None;
    }
    let mut diem_micro: u64 = 0;
    let mut usd_micro: u64 = 0;
    let mut compute_micro: u64 = 0;
    let mut eth_gwei: u64 = 0;
    let mut unresolved: usize = 0;
    for usage in entries.iter().filter_map(|entry| entry.usage.as_ref()) {
        diem_micro = diem_micro.saturating_add(usage.diem_credits_micro_usd.unwrap_or(0));
        usd_micro = usd_micro.saturating_add(usage.usd_credits_micro_usd.unwrap_or(0));
        compute_micro = compute_micro.saturating_add(usage.compute_value_micro_usd.unwrap_or(0));
        eth_gwei = eth_gwei.saturating_add(usage.eth_spent_gwei.unwrap_or(0));
        if usage.status == "unresolved" || usage.cost_source == "unknown" {
            unresolved += 1;
        }
    }
    let mut parts = Vec::new();
    if diem_micro > 0 {
        parts.push(format!("{} DIEM", format_diem(diem_micro)));
    }
    if usd_micro > 0 {
        parts.push(format!("{} credits", format_micro_usd(usd_micro)));
    }
    if eth_gwei > 0 {
        let eth = eth_gwei as f64 / 1_000_000_000.0;
        parts.push(format!("{eth:.6} ETH"));
    }
    if compute_micro > 0 {
        parts.push(format!("{} compute", format_micro_usd(compute_micro)));
    }
    if unresolved > 0 {
        parts.push(format!("{unresolved} unresolved"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The Mac's `CloudReceiptBundle` as a file holds it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiptBundle {
    build: BuildPosture,
    #[serde(rename = "bundleSHA256")]
    bundle_sha256: String,
    entries: Vec<ReceiptEntry>,
    exported_at: ReceiptTime,
    redaction_policy: String,
    schema_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    tee_attestation: Option<AttestationSummary>,
}

impl ReceiptBundle {
    fn payload(&self) -> CanonicalPayload<'_> {
        CanonicalPayload {
            build: &self.build,
            entries: &self.entries,
            exported_at: self.exported_at,
            schema_version: self.schema_version,
            tee_attestation: self.tee_attestation.as_ref(),
        }
    }
}

/// What the Mac's `computeDigest` hashes: the bundle without its policy and
/// digest, as compact JSON with sorted keys and unescaped slashes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CanonicalPayload<'a> {
    build: &'a BuildPosture,
    entries: &'a [ReceiptEntry],
    exported_at: ReceiptTime,
    schema_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    tee_attestation: Option<&'a AttestationSummary>,
}

impl CanonicalPayload<'_> {
    fn digest(&self) -> serde_json::Result<String> {
        Ok(sha256_hex(&serde_json::to_vec(self)?))
    }
}

/// Writes JSON as the Mac's `JSONEncoder` `.prettyPrinted` does: two-space
/// indents, `" : "` between a key and its value, and a blank line inside an
/// empty list.
#[derive(Default)]
struct MacPretty {
    depth: usize,
    has_value: bool,
}

impl MacPretty {
    fn open<W: ?Sized + io::Write>(&mut self, writer: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth += 1;
        self.has_value = false;
        writer.write_all(bracket)
    }

    fn close<W: ?Sized + io::Write>(&mut self, writer: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth -= 1;
        if !self.has_value {
            writer.write_all(b"\n")?;
        }
        writer.write_all(b"\n")?;
        self.indent(writer)?;
        writer.write_all(bracket)
    }

    fn item<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        writer.write_all(if first { b"\n" } else { b",\n" })?;
        self.indent(writer)
    }

    fn indent<W: ?Sized + io::Write>(&self, writer: &mut W) -> io::Result<()> {
        (0..self.depth).try_for_each(|_| writer.write_all(b"  "))
    }
}

impl serde_json::ser::Formatter for MacPretty {
    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open(writer, b"[")
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.close(writer, b"]")
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.item(writer, first)
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open(writer, b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.close(writer, b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.item(writer, first)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

fn mac_pretty(bundle: &ReceiptBundle) -> serde_json::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, MacPretty::default());
    bundle.serialize(&mut serializer)?;
    Ok(bytes)
}

/// A receipt file ready to save.
#[derive(Debug)]
struct SavedReceipts {
    bytes: Vec<u8>,
    digest: String,
    entry_count: usize,
}

/// Builds a receipt file as the Mac's `CloudReceiptBundleExporter` does: entries
/// newest first, the digest over the canonical payload, written `.prettyPrinted`.
fn receipt_bundle(
    mut entries: Vec<ReceiptEntry>,
    build: BuildPosture,
    tee_attestation: Option<AttestationSummary>,
    exported_at: DateTime<Utc>,
) -> serde_json::Result<SavedReceipts> {
    entries.sort_by_key(|a| std::cmp::Reverse(a.sent_at));
    let exported_at = ReceiptTime::new(exported_at);
    let digest = CanonicalPayload {
        build: &build,
        entries: &entries,
        exported_at,
        schema_version: SCHEMA_VERSION,
        tee_attestation: tee_attestation.as_ref(),
    }
    .digest()?;
    let bundle = ReceiptBundle {
        build,
        bundle_sha256: digest.clone(),
        entries,
        exported_at,
        redaction_policy: REDACTION_POLICY.to_string(),
        schema_version: SCHEMA_VERSION,
        tee_attestation,
    };
    Ok(SavedReceipts {
        bytes: mac_pretty(&bundle)?,
        digest,
        entry_count: bundle.entries.len(),
    })
}

/// What checking a receipt file found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReceiptCheck {
    /// The digest matches what the file holds.
    Intact {
        entry_count: usize,
        release: String,
        bundle_sha256: String,
    },
    /// The file changed after it was saved.
    Altered,
    /// A receipt format this copy of Cloak doesn't know.
    Unsupported,
    /// Not a receipt file, or one Cloak couldn't open.
    Unreadable,
    TooLarge,
}

fn check_receipt_bytes(bytes: &[u8]) -> ReceiptCheck {
    let Ok(bundle) = serde_json::from_slice::<ReceiptBundle>(bytes) else {
        return ReceiptCheck::Unreadable;
    };
    if bundle.schema_version != SCHEMA_VERSION {
        return ReceiptCheck::Unsupported;
    }
    let digest = bundle.payload().digest();
    match digest {
        Ok(digest) if digest == bundle.bundle_sha256 => ReceiptCheck::Intact {
            entry_count: bundle.entries.len(),
            release: bundle.build.release,
            bundle_sha256: bundle.bundle_sha256,
        },
        _ => ReceiptCheck::Altered,
    }
}

/// Reads at most `cap` bytes; `None` when there are more.
fn read_capped(reader: impl Read, cap: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= cap).then_some(bytes))
}

fn check_receipt_file_with_usage(path: &Path) -> (ReceiptCheck, Option<String>) {
    match File::open(path).and_then(|file| read_capped(file, MAX_RECEIPT_FILE_BYTES)) {
        Ok(Some(bytes)) => {
            let check = check_receipt_bytes(&bytes);
            let summary = if matches!(check, ReceiptCheck::Intact { .. }) {
                serde_json::from_slice::<ReceiptBundle>(&bytes)
                    .ok()
                    .and_then(|bundle| usage_summary_line(&bundle.entries))
            } else {
                None
            };
            (check, summary)
        }
        Ok(None) => (ReceiptCheck::TooLarge, None),
        Err(_) => (ReceiptCheck::Unreadable, None),
    }
}

/// The receipt of one Chat turn: the one kept when it was sent, or one built
/// from its details when nothing masked could have come back in the reply.
fn chat_receipt(
    state: &TrustState,
    request: &SentRequestDto,
    signature: Option<&NearSignatureDto>,
    restored_count: Option<u32>,
) -> Result<ReceiptEntry, AppError> {
    let id = ReceiptId::parse(&request.turn_id).ok_or_else(|| {
        AppError::InvalidInput("Cloak couldn't read this turn's details.".to_string())
    })?;
    if let Some(kept) = state.receipt(id) {
        return Ok(kept);
    }
    if let Some(restored) = restored_count {
        return ReceiptEntry::from_sent(request, signature, restored);
    }
    if request.masked_count > 0 {
        return Err(AppError::NotFound(
            "Cloak can't rebuild this receipt after a restart, because it no longer knows how many masked details came back in the reply."
                .to_string(),
        ));
    }
    ReceiptEntry::from_sent(request, signature, 0)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

// ---------------------------------------------------------------------------
// The screen
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareCheckDto {
    checked_at: DateTime<Utc>,
    model_servers: usize,
    gpus: usize,
    tls_protocol: Option<String>,
    tls_cipher_suite: Option<String>,
    tls_key_exchange: Option<String>,
    post_quantum: bool,
    via_tor: bool,
}

/// One NEAR connection's TLS, as the Mac's `NearMode.CryptoSessionEntry` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoSessionDto {
    recorded_at: DateTime<Utc>,
    via_tor: bool,
    tls_protocol: String,
    tls_key_exchange: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDto {
    allows_near: bool,
    model: String,
    near_tor: bool,
    tor_running: bool,
    helper_installed: bool,
    require_signature: bool,
    freshness: ProofFreshness,
    /// The check that passed for `model` in this session.
    check: Option<HardwareCheckDto>,
    /// Why the last check stopped, until one passes.
    check_stop: Option<&'static str>,
    /// This run's NEAR sessions, newest first.
    sessions: Vec<CryptoSessionDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SignatureStatus {
    Signed,
    Unsigned,
    Altered,
    Untrusted,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSignatureDto {
    status: SignatureStatus,
    detail: String,
    signer: Option<String>,
    thumbprint: Option<String>,
}

impl CodeSignatureDto {
    fn unverified(detail: String) -> Self {
        Self {
            status: SignatureStatus::Unverified,
            detail,
            signer: None,
            thumbprint: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationCommandDto {
    label: &'static str,
    command: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseDto {
    version: String,
    binary_sha256: Option<String>,
    signature: CodeSignatureDto,
    /// The minisign key ID updates must be signed with.
    update_key_id: Option<String>,
    commands: Vec<VerificationCommandDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExpiryDto {
    /// The Security Profile doesn't allow zkAPI.
    Off,
    /// The Sealed VM isn't running, so the deposit can't be read.
    NotRunning,
    NoDeposit,
    Deposit {
        expires_at: DateTime<Utc>,
    },
    Unreadable {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustProofsSnapshotDto {
    profile: SecurityProfile,
    hardware: HardwareDto,
    release: ReleaseDto,
    expiry: ExpiryDto,
    expiry_care: crate::expiry_care::ExpiryCareDto,
    /// Newest first.
    receipts: Vec<ReceiptEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportTrustBundleResultDto {
    file_name: String,
    bundle_sha256: String,
    entry_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReceiptBundleResultDto {
    file_name: String,
    #[serde(flatten)]
    check: ReceiptCheck,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryTestAlertResultDto {
    ok: bool,
    message: String,
}

fn selected_near_model(cfg: &CloakConfig) -> String {
    cfg.chat_models
        .get(&cloak_core::DoorRoute::Near)
        .filter(|model| !model.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string())
}

#[derive(Deserialize)]
struct DepositView {
    wallet: WalletView,
}

#[derive(Deserialize)]
struct WalletView {
    note: Option<WalletNote>,
}

#[derive(Deserialize)]
struct WalletNote {
    expiry_ts: i64,
}

/// The expiry in the Sealed VM's deposit view (`guest/pay`, `{"wallet":{"note":{"expiry_ts":…}}}`).
fn expiry_from_view(view: serde_json::Value) -> ExpiryDto {
    let unreadable = || ExpiryDto::Unreadable {
        reason: "Cloak couldn't read the deposit details.".to_string(),
    };
    match serde_json::from_value::<DepositView>(view) {
        Ok(DepositView {
            wallet: WalletView { note: None },
        }) => ExpiryDto::NoDeposit,
        Ok(DepositView {
            wallet: WalletView { note: Some(note) },
        }) => DateTime::from_timestamp(note.expiry_ts, 0)
            .map_or_else(unreadable, |expires_at| ExpiryDto::Deposit { expires_at }),
        Err(_) => unreadable(),
    }
}

async fn deposit_expiry(runtime: &CloakRuntime, allows_zkapi: bool) -> ExpiryDto {
    if !allows_zkapi {
        return ExpiryDto::Off;
    }
    let Some(zkapi) = runtime.current_zkapi_client() else {
        return ExpiryDto::NotRunning;
    };
    match zkapi.view_deposit(false).await {
        Ok(view) => expiry_from_view(view),
        Err(failure) => {
            crate::note_failure("zkapi", &failure);
            ExpiryDto::Unreadable {
                reason: failure.message,
            }
        }
    }
}

/// This copy's release facts. They can't change while it runs, so they are read once.
async fn release_facts(app: &AppHandle) -> ReleaseDto {
    let version = app.package_info().version.to_string();
    let update_key_id = update_key_id(app);
    let Ok(exe) = std::env::current_exe() else {
        return ReleaseDto {
            version,
            binary_sha256: None,
            signature: CodeSignatureDto::unverified(
                "Cloak couldn't find its own program file.".to_string(),
            ),
            update_key_id,
            commands: Vec::new(),
        };
    };
    let hashed = exe.clone();
    let binary_sha256 = tokio::task::spawn_blocking(move || sha256_file(&hashed))
        .await
        .ok()
        .and_then(Result::ok);
    let signature = code_signature(&exe).await;
    let commands = verification_commands(&version, &exe);
    ReleaseDto {
        version,
        binary_sha256,
        signature,
        update_key_id,
        commands,
    }
}

fn update_key_id(app: &AppHandle) -> Option<String> {
    let pubkey = app
        .config()
        .plugins
        .0
        .get("updater")?
        .get("pubkey")?
        .as_str()?;
    minisign_key_id(pubkey)
}

/// The key ID of a minisign public key as Tauri keeps it (the key file's text
/// in base64): the eight bytes after `Ed` on the key line, as minisign prints them.
fn minisign_key_id(pubkey: &str) -> Option<String> {
    let text = String::from_utf8(base64_decode(pubkey)?).ok()?;
    let key = base64_decode(text.lines().nth(1)?)?;
    if key.len() != 42 || !key.starts_with(b"Ed") {
        return None;
    }
    Some(
        key[2..10]
            .iter()
            .rev()
            .map(|byte| format!("{byte:02X}"))
            .collect(),
    )
}

/// Standard base64 with optional padding.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for char in text.trim().trim_end_matches('=').bytes() {
        let value = match char {
            b'A'..=b'Z' => char - b'A',
            b'a'..=b'z' => char - b'a' + 26,
            b'0'..=b'9' => char - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(bytes)
}

/// Commands that check this copy, and the installer in Downloads, without Cloak.
fn verification_commands(version: &str, exe: &Path) -> Vec<VerificationCommandDto> {
    let app = powershell_literal(&exe.to_string_lossy());
    let installer = format!("\"$HOME\\Downloads\\Regents Cloak_{version}_x64-setup.exe\"");
    let fingerprint = |path: &str| format!("Get-FileHash -Algorithm SHA256 -LiteralPath {path}");
    let signature = |path: &str| {
        format!(
            "Get-AuthenticodeSignature -LiteralPath {path} | Format-List Status, SignerCertificate"
        )
    };
    vec![
        VerificationCommandDto {
            label: "App fingerprint",
            command: fingerprint(&app),
        },
        VerificationCommandDto {
            label: "App signature",
            command: signature(&app),
        },
        VerificationCommandDto {
            label: "Installer fingerprint",
            command: fingerprint(&installer),
        },
        VerificationCommandDto {
            label: "Installer signature",
            command: signature(&installer),
        },
    ]
}

/// `text` as a PowerShell single-quoted string, which expands nothing.
fn powershell_literal(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for char in text.chars() {
        if matches!(
            char,
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}'
        ) {
            quoted.push(char);
        }
        quoted.push(char);
    }
    quoted.push('\'');
    quoted
}

// ---------------------------------------------------------------------------
// Windows checks
// ---------------------------------------------------------------------------

/// Runs `command` with no input, collecting what it writes, and ends it once
/// `limit` passes.
#[cfg_attr(not(windows), allow(dead_code))]
async fn run_bounded(
    mut command: tokio::process::Command,
    limit: Duration,
) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|_| "Windows PowerShell didn't start.".to_string())?;
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(_)) => Err("Windows PowerShell stopped answering.".to_string()),
        Err(_) => Err(format!(
            "Windows PowerShell didn't answer within {} seconds.",
            limit.as_secs()
        )),
    }
}

/// Runs a fixed `script` in a hidden Windows PowerShell. Nothing from outside is
/// put into a script: what it reads arrives in one environment variable, `input`.
#[cfg(windows)]
pub(crate) async fn run_powershell(
    script: &'static str,
    input: Option<(&'static str, &std::ffi::OsStr)>,
) -> Result<String, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = tokio::process::Command::new(crate::workspace_voice::system_powershell()?);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW);
    if let Some((name, value)) = input {
        command.env(name, value);
    }
    let output = run_bounded(command, POWERSHELL_LIMIT).await?;
    if !output.status.success() {
        return Err("Windows PowerShell stopped before it finished.".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .trim_start_matches('\u{feff}')
        .to_string())
}

#[cfg(windows)]
const AUTHENTICODE_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
$s = Get-AuthenticodeSignature -LiteralPath $env:CLOAK_VERIFY_TARGET; \
$subject = $null; $thumbprint = $null; \
if ($null -ne $s.SignerCertificate) { \
  $subject = [string]$s.SignerCertificate.Subject; \
  $thumbprint = [string]$s.SignerCertificate.Thumbprint \
}; \
[PSCustomObject]@{ \
  status = [string]$s.Status; \
  message = [string]$s.StatusMessage; \
  subject = $subject; \
  thumbprint = $thumbprint \
} | ConvertTo-Json -Compress";

/// Shows a test alert when Windows allows alerts from Cloak, and prints one line:
/// `Accepted`, the Windows setting that stops alerts, or `Error: ` and the reason.
#[cfg(windows)]
const TOAST_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
try { \
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
  [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
  $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak'); \
  $setting = [string]$notifier.Setting; \
  if ($setting -in @('DisabledForApplication','DisabledForUser','DisabledByGroupPolicy','DisabledByManifest')) { \
    $setting \
  } else { \
    $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
    $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text>Test alert</text><text>Windows can show alerts from Cloak.</text></binding></visual></toast>'); \
    $notifier.Show([Windows.UI.Notifications.ToastNotification]::new($xml)); \
    'Accepted' \
  } \
} catch { \
  'Error: ' + $_.Exception.Message \
}";

#[cfg(windows)]
async fn code_signature(exe: &Path) -> CodeSignatureDto {
    let target = Some(("CLOAK_VERIFY_TARGET", exe.as_os_str()));
    match run_powershell(AUTHENTICODE_SCRIPT, target).await {
        Ok(answer) => authenticode_signature(&answer),
        Err(reason) => CodeSignatureDto::unverified(reason),
    }
}

#[cfg(not(windows))]
async fn code_signature(_exe: &Path) -> CodeSignatureDto {
    CodeSignatureDto::unverified("Signature checks run on Windows.".to_string())
}

#[derive(Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
struct AuthenticodeAnswer {
    status: String,
    message: Option<String>,
    subject: Option<String>,
    thumbprint: Option<String>,
}

/// What `Get-AuthenticodeSignature` found, in plain words.
#[cfg_attr(not(windows), allow(dead_code))]
fn authenticode_signature(answer: &str) -> CodeSignatureDto {
    let Ok(answer) = serde_json::from_str::<AuthenticodeAnswer>(answer) else {
        return CodeSignatureDto::unverified("Windows couldn't check the signature.".to_string());
    };
    let filled =
        |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let (status, detail) = match answer.status.as_str() {
        "Valid" => (
            SignatureStatus::Signed,
            "Windows checked the signature on this copy of Cloak.".to_string(),
        ),
        "NotSigned" => (
            SignatureStatus::Unsigned,
            "This copy of Cloak isn't signed.".to_string(),
        ),
        "HashMismatch" => (
            SignatureStatus::Altered,
            "This copy of Cloak changed after it was signed.".to_string(),
        ),
        "NotTrusted" => (
            SignatureStatus::Untrusted,
            "Windows doesn't trust the certificate that signed this copy.".to_string(),
        ),
        _ => (
            SignatureStatus::Unverified,
            filled(answer.message)
                .unwrap_or_else(|| "Windows couldn't check the signature.".to_string()),
        ),
    };
    CodeSignatureDto {
        status,
        detail,
        signer: filled(answer.subject),
        thumbprint: filled(answer.thumbprint),
    }
}

/// What Windows did with the test alert, in plain words.
#[cfg_attr(not(windows), allow(dead_code))]
fn toast_outcome(answer: &str) -> ExpiryTestAlertResultDto {
    let refused = |message: &str| ExpiryTestAlertResultDto {
        ok: false,
        message: message.to_string(),
    };
    match answer {
        "Accepted" => ExpiryTestAlertResultDto {
            ok: true,
            message: "Windows accepted the test alert.".to_string(),
        },
        "DisabledForApplication" => refused("Alerts from Cloak are off in Windows Settings."),
        "DisabledForUser" => refused("Alerts are off for this Windows account."),
        "DisabledByGroupPolicy" => refused("Your organization turned off alerts on this PC."),
        "DisabledByManifest" => refused("Windows doesn't allow alerts from this copy of Cloak."),
        other => match other.strip_prefix("Error: ") {
            Some(reason) => refused(&format!("Windows didn't show the test alert: {reason}")),
            None => refused("Windows gave no clear answer about the test alert."),
        },
    }
}

#[cfg(windows)]
async fn test_alert() -> ExpiryTestAlertResultDto {
    match run_powershell(TOAST_SCRIPT, None).await {
        Ok(answer) => toast_outcome(&answer),
        Err(reason) => ExpiryTestAlertResultDto {
            ok: false,
            message: reason,
        },
    }
}

#[cfg(not(windows))]
async fn test_alert() -> ExpiryTestAlertResultDto {
    ExpiryTestAlertResultDto {
        ok: false,
        message: "Test alerts run on Windows.".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Asks where to save `bytes`, offering `file_name`, and writes them readable by
/// this Windows account only. Returns the name saved, or `None` on cancel.
async fn save_receipt_file(
    app: AppHandle,
    title: &'static str,
    file_name: String,
    bytes: Vec<u8>,
) -> Result<Option<String>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .set_title(title)
            .set_file_name(file_name)
            .add_filter("Receipt", &["json"])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|_| AppError::Storage("Cloak can't save to that place.".to_string()))?;
        write_owner_only_atomically(&path, &bytes)
            .map_err(|err| AppError::Storage(format!("Cloak couldn't save the file: {err}")))?;
        Ok(Some(
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ))
    })
    .await
    .map_err(|_| AppError::Storage("Saving stopped before it finished.".to_string()))?
}

fn unwritable(_: serde_json::Error) -> AppError {
    AppError::Storage("Cloak couldn't write the receipt.".to_string())
}

#[tauri::command]
pub async fn get_trust_proofs_snapshot(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<TrustProofsSnapshotDto, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let model = selected_near_model(&cfg);
    let (check, check_stop, mut receipts) = runtime.trust_state.view(&model);
    receipts.sort_by_key(|a| std::cmp::Reverse(a.sent_at));
    let hardware = HardwareDto {
        allows_near: profile.allows_near(),
        model,
        near_tor: cfg.firewall_snapshot.near_tor,
        tor_running: runtime.tor_manager.socks_addr().is_some(),
        helper_installed: locate_near_sidecar().is_some(),
        require_signature: cfg.firewall_snapshot.near_require_signature,
        freshness: cfg.proof_freshness,
        check: check.as_ref().and_then(PassedCheck::details),
        check_stop,
        sessions: runtime.trust_state.sessions(),
    };
    let release = runtime
        .trust_state
        .release
        .get_or_init(|| release_facts(&app))
        .await
        .clone();
    let expiry = deposit_expiry(&runtime, profile.allows_zkapi()).await;
    let observed_expiry = match &expiry {
        ExpiryDto::Deposit { expires_at } => {
            let ts = u64::try_from(expires_at.timestamp()).ok();
            if ts.is_some() {
                crate::expiry_care::sync_observed_expiry(&runtime, ts);
            }
            ts
        }
        ExpiryDto::NoDeposit => {
            crate::expiry_care::sync_observed_expiry(&runtime, None);
            None
        }
        _ => None,
    };
    let expiry_care = crate::expiry_care::care_snapshot(&runtime, observed_expiry);
    Ok(TrustProofsSnapshotDto {
        profile: profile.into(),
        hardware,
        release,
        expiry,
        expiry_care,
        receipts,
    })
}

/// Saves every receipt of this session as the Mac's Trust & Proofs export does,
/// with the check that passed for the selected NEAR model.
#[tauri::command]
pub async fn export_trust_receipt_bundle(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<ExportTrustBundleResultDto>, AppError> {
    let cfg = runtime.door_state.config();
    let model = selected_near_model(&cfg);
    let (check, _, receipts) = runtime.trust_state.view(&model);
    let release = runtime
        .trust_state
        .release
        .get_or_init(|| release_facts(&app))
        .await;
    let build = BuildPosture::windows(
        release.version.clone(),
        cfg.security_profile().title(),
        release.binary_sha256.clone(),
    );
    let exported_at = Utc::now();
    let saved = receipt_bundle(
        receipts,
        build,
        check.and_then(|check| check.attestation(&model)),
        exported_at,
    )
    .map_err(unwritable)?;
    let file_name = format!(
        "cloak-trust-receipts-{}.json",
        exported_at.format("%Y-%m-%dT%H-%M-%SZ")
    );
    let saved_name = save_receipt_file(app, "Export Receipts", file_name, saved.bytes).await?;
    Ok(saved_name.map(|file_name| ExportTrustBundleResultDto {
        file_name,
        bundle_sha256: saved.digest,
        entry_count: saved.entry_count,
    }))
}

/// Saves one Chat turn's receipt as the Mac's single receipt export does.
/// Returns the start of its digest, or `None` on cancel.
#[tauri::command]
pub async fn export_chat_receipt(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    request: SentRequestDto,
    signature: Option<NearSignatureDto>,
    restored_count: Option<u32>,
) -> Result<Option<String>, AppError> {
    let entry = chat_receipt(
        &runtime.trust_state,
        &request,
        signature.as_ref(),
        restored_count,
    )?;
    let file_name = format!(
        "cloak-receipt-{}.json",
        &entry.receipt_id.0.to_string()[..8]
    );
    let build = BuildPosture::windows(
        app.package_info().version.to_string(),
        runtime.door_state.config().security_profile().title(),
        None,
    );
    let saved = receipt_bundle(vec![entry], build, None, Utc::now()).map_err(unwritable)?;
    let digest_start = saved.digest[..10].to_string();
    let saved_name = save_receipt_file(app, "Export Receipt", file_name, saved.bytes).await?;
    Ok(saved_name.map(|_| digest_start))
}

#[tauri::command]
pub async fn verify_trust_receipt_file(
    app: AppHandle,
) -> Result<Option<VerifyReceiptBundleResultDto>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .set_title("Verify Receipt")
            .add_filter("Receipt", &["json"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = path.into_path().map_err(|_| {
            AppError::Storage("Cloak can't open files from that place.".to_string())
        })?;
        let (check, usage_summary) = check_receipt_file_with_usage(&path);
        Ok(Some(VerifyReceiptBundleResultDto {
            file_name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            check,
            usage_summary,
        }))
    })
    .await
    .map_err(|_| AppError::Storage("Checking stopped before it finished.".to_string()))?
}

#[tauri::command]
pub async fn send_expiry_test_alert(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ExpiryTestAlertResultDto, AppError> {
    let result = test_alert().await;
    if result.ok {
        runtime.expiry_schedule.request_retry();
        runtime.expiry_nudge.notify_one();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::DoorRoute;

    fn sent(turn_id: &str, sent_at: &str, masked_count: u32) -> SentRequestDto {
        SentRequestDto {
            turn_id: turn_id.to_string(),
            sent_at: sent_at.to_string(),
            route: DoorRoute::Near,
            model: "Qwen/Qwen3.8-27B".to_string(),
            destination: "cloud-api.near.ai (Intel TDX + GPU TEE)".to_string(),
            via_tor: true,
            message: "Email [EMAIL 1] about [PERSON 1]".to_string(),
            rewritten_locally: false,
            masked_count,
            masked_kinds: vec![
                "PERSON".to_string(),
                "EMAIL".to_string(),
                "EMAIL".to_string(),
            ],
            secrets_scrubbed: 0,
            secret_kinds: Vec::new(),
            earlier_messages: 2,
            note_files: Vec::new(),
            spending_method: "NEAR API key".to_string(),
            spending_detail: "Billed to your NEAR AI account.".to_string(),
        }
    }

    fn model_signature() -> NearSignatureDto {
        NearSignatureDto::ModelVerified(NearSignedDto {
            completion: "chatcmpl-123".to_string(),
            algorithm: "ecdsa".to_string(),
            signer_key: "0xAbC".to_string(),
            request_hash: "reqhash".to_string(),
            response_hash: "resphash".to_string(),
        })
    }

    fn proof(passed_at: u64) -> NearAttestationProof {
        NearAttestationProof {
            passed_at,
            model_servers: 2,
            gpus: 8,
            model_key: "key".to_string(),
            gateway_tls_key_sha256: "tls".to_string(),
            tls_protocol: Some("TLSv1.3".to_string()),
            tls_cipher_suite: Some("TLS_AES_256_GCM_SHA384".to_string()),
            tls_key_exchange: Some("X25519MLKEM768".to_string()),
            hybrid_pqc: true,
        }
    }

    fn at(text: &str) -> DateTime<Utc> {
        ReceiptTime::parse(text).unwrap().0
    }

    fn fixture_bundle() -> SavedReceipts {
        let entry = ReceiptEntry::from_sent(
            &sent(
                "11111111-2222-3333-4444-55555555aaaa",
                "2026-12-05T20:00:00Z",
                2,
            ),
            Some(&model_signature()),
            2,
        )
        .unwrap();
        let build = BuildPosture::windows(
            "0.6.4".to_string(),
            "Private Cloud",
            Some("6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed".to_string()),
        );
        let check = PassedCheck {
            proof: proof(1_796_500_740),
            via_tor: true,
        };
        let exported_at = at("2026-12-05T20:01:00Z") + chrono::Duration::milliseconds(750);
        receipt_bundle(
            vec![entry],
            build,
            check.attestation("Qwen/Qwen3.8-27B"),
            exported_at,
        )
        .unwrap()
    }

    /// The canonical bytes of the fixture, derived by hand from the Mac's rules
    /// (`CloudReceiptBundle.swift` `computeDigest`):
    /// - keys sorted by byte, compact, `/` unescaped; `redactionPolicy` and
    ///   `bundleSHA256` left out; absent optionals (`appleCDHash`, `appleTeamID`,
    ///   `pqKeyFingerprint`, `degradedNotice`) left out;
    /// - dates in whole seconds: 20:01:00.750 is written 20:01:00, and the check
    ///   that passed at 1796500740 is 19:59:00;
    /// - the receipt number in capitals; `replacedKinds` distinct and sorted;
    ///   `priorTurnCount` 2 earlier messages / 2; `outgoingTextSHA256` the SHA-256
    ///   of "Email [EMAIL 1] about [PERSON 1]".
    ///
    /// The Mac's own encoder, given the same input, wrote these bytes too.
    const FIXTURE_CANONICAL: &str = concat!(
        r#"{"build":{"binarySHA256":"6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed","release":"0.6.4","securityProfile":"Private Cloud"},"#,
        r#""entries":[{"destination":"cloud-api.near.ai (Intel TDX + GPU TEE)","modelName":"Qwen/Qwen3.8-27B","#,
        r#""nearSignature":{"chatId":"chatcmpl-123","kind":"provider_tee","requestHash":"reqhash","responseHash":"resphash","signingAddress":"0xAbC","signingAlgo":"ecdsa","verified":true},"#,
        r#""outgoingTextSHA256":"448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4","priorTurnCount":1,"providerName":"NEAR TEE","#,
        r#""receiptID":"11111111-2222-3333-4444-55555555AAAA","replacedKinds":["EMAIL","PERSON"],"replacementCount":2,"restoredPlaceholderCount":2,"#,
        r#""rewrittenLocally":false,"sentAt":"2026-12-05T20:00:00Z","spendingDetail":"Billed to your NEAR AI account.","spendingMethod":"NEAR API key","transport":"Tor"}],"#,
        r#""exportedAt":"2026-12-05T20:01:00Z","schemaVersion":1,"#,
        r#""teeAttestation":{"checkedAt":"2026-12-05T19:59:00Z","isHybridPostQuantumTLS":true,"modelID":"Qwen/Qwen3.8-27B","tlsKeyExchange":"X25519MLKEM768","tlsProtocol":"TLSv1.3"}}"#,
    );
    const FIXTURE_DIGEST: &str = "8bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29";

    #[test]
    fn receipt_digest_matches_the_hand_derived_canonical_bytes() {
        assert_eq!(
            sha256_hex(b"Email [EMAIL 1] about [PERSON 1]"),
            "448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4"
        );
        assert_eq!(sha256_hex(FIXTURE_CANONICAL.as_bytes()), FIXTURE_DIGEST);

        let saved = fixture_bundle();
        assert_eq!(saved.digest, FIXTURE_DIGEST);
        assert_eq!(saved.entry_count, 1);
        let bundle: ReceiptBundle = serde_json::from_slice(&saved.bytes).unwrap();
        assert_eq!(bundle.bundle_sha256, FIXTURE_DIGEST);
        assert_eq!(bundle.redaction_policy, REDACTION_POLICY);
        assert_eq!(
            String::from_utf8(serde_json::to_vec(&bundle.payload()).unwrap()).unwrap(),
            FIXTURE_CANONICAL
        );
        assert_eq!(
            check_receipt_bytes(&saved.bytes),
            ReceiptCheck::Intact {
                entry_count: 1,
                release: "0.6.4".to_string(),
                bundle_sha256: FIXTURE_DIGEST.to_string(),
            }
        );
    }

    #[test]
    fn receipt_file_never_holds_the_message() {
        let saved = fixture_bundle();
        let text = String::from_utf8(saved.bytes).unwrap();
        assert!(!text.contains("Email [EMAIL 1]"));
        assert!(!text.contains("[PERSON 1]"));
    }

    #[test]
    fn receipts_are_saved_newest_first() {
        let older = ReceiptEntry::from_sent(
            &sent(
                "11111111-2222-3333-4444-555555555555",
                "2026-12-05T19:00:00Z",
                0,
            ),
            None,
            0,
        )
        .unwrap();
        let newer = ReceiptEntry::from_sent(
            &sent(
                "22222222-2222-3333-4444-555555555555",
                "2026-12-05T20:00:00Z",
                0,
            ),
            None,
            0,
        )
        .unwrap();
        let build = BuildPosture::windows("0.6.4".to_string(), "Private Cloud", None);
        let saved =
            receipt_bundle(vec![older.clone(), newer.clone()], build, None, Utc::now()).unwrap();
        let bundle: ReceiptBundle = serde_json::from_slice(&saved.bytes).unwrap();
        assert_eq!(bundle.entries, vec![newer, older]);
    }

    #[test]
    fn a_changed_receipt_file_is_refused() {
        let saved = fixture_bundle();
        let text = String::from_utf8(saved.bytes).unwrap();
        for (from, to) in [
            ("\"replacementCount\" : 2", "\"replacementCount\" : 1"),
            (
                "\"transport\" : \"Tor\"",
                "\"transport\" : \"Direct HTTPS\"",
            ),
            (
                "\"exportedAt\" : \"2026-12-05T20:01:00Z\"",
                "\"exportedAt\" : \"2026-12-05T20:01:01Z\"",
            ),
            (
                "\"isHybridPostQuantumTLS\" : true",
                "\"isHybridPostQuantumTLS\" : false",
            ),
            (
                FIXTURE_DIGEST,
                "0bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29",
            ),
        ] {
            assert!(text.contains(from), "{from}");
            assert_eq!(
                check_receipt_bytes(text.replace(from, to).as_bytes()),
                ReceiptCheck::Altered,
                "{from}"
            );
        }
    }

    /// A bundle written by the Mac's own encoder (`JSONEncoder` `.prettyPrinted`,
    /// `.sortedKeys`, `.withoutEscapingSlashes`), with every optional key, an
    /// empty list, and a string holding each kind of character the encoders escape
    /// or leave alone. `{DEL}` and `{LS}` stand for U+007F and U+2028.
    const MAC_FILE: &str = r##"{
  "build" : {
    "appleCDHash" : "e8d1d885569167f2fcd6e93217f4d66f3e9cf35d",
    "appleTeamID" : "367G3Z7G3J",
    "binarySHA256" : "6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed",
    "pqKeyFingerprint" : "f00d",
    "release" : "0.6.11",
    "securityProfile" : "All modes"
  },
  "bundleSHA256" : "4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108",
  "entries" : [
    {
      "degradedNotice" : "Neural PII detector unavailable; pattern masking only.",
      "destination" : "NEAR AI · deepseek-ai/DeepSeek-V3.1",
      "modelName" : "deepseek-ai/DeepSeek-V3.1",
      "nearSignature" : {
        "chatId" : "chatcmpl-9",
        "kind" : "gateway",
        "requestHash" : "aa",
        "responseHash" : "bb",
        "signingAddress" : "0x1234abcd",
        "signingAlgo" : "ecdsa",
        "verified" : true
      },
      "outgoingTextSHA256" : "b68919aff001d8366249403a2544fba2d833084f1ad22839b6310aadacb6a138",
      "priorTurnCount" : 4,
      "providerName" : "NEAR AI",
      "receiptID" : "C0FFEE00-1234-4ABC-8DEF-001122334455",
      "replacedKinds" : [
        "EMAIL",
        "PERSON"
      ],
      "replacementCount" : 3,
      "restoredPlaceholderCount" : 1,
      "rewrittenLocally" : true,
      "sentAt" : "2026-12-05T23:40:12Z",
      "spendingDetail" : "Billed to your configured NEAR AI account.",
      "spendingMethod" : "NEAR API key",
      "transport" : "Tor · hardware-attested NEAR enclave · \"E2EE\" \\ v4/x\nline\ttab \u0001 \b\f\r\u000b\u001b\u001f{DEL}{LS} é 🔒"
    },
    {
      "destination" : "Venice AI · venice-uncensored",
      "modelName" : "venice-uncensored",
      "outgoingTextSHA256" : "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
      "priorTurnCount" : 0,
      "providerName" : "Venice AI",
      "receiptID" : "0BADF00D-0000-4000-8000-00000000BEEF",
      "replacedKinds" : [

      ],
      "replacementCount" : 0,
      "restoredPlaceholderCount" : 0,
      "rewrittenLocally" : false,
      "sentAt" : "2026-12-05T23:01:00Z",
      "spendingDetail" : "Billed to your configured Venice key.",
      "spendingMethod" : "Venice API key",
      "transport" : "Direct HTTPS · Venice AI"
    }
  ],
  "exportedAt" : "2026-12-05T23:48:14Z",
  "redactionPolicy" : "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.",
  "schemaVersion" : 1,
  "teeAttestation" : {
    "checkedAt" : "2026-12-05T23:39:00Z",
    "isHybridPostQuantumTLS" : true,
    "modelID" : "deepseek-ai/DeepSeek-V3.1",
    "tlsKeyExchange" : "X25519MLKEM768",
    "tlsProtocol" : "TLSv1.3"
  }
}"##;

    fn mac_file() -> String {
        MAC_FILE
            .replace("{DEL}", "\u{7f}")
            .replace("{LS}", "\u{2028}")
    }

    #[test]
    fn a_mac_receipt_file_checks_intact_and_writes_back_byte_for_byte() {
        let file = mac_file();
        assert_eq!(
            check_receipt_bytes(file.as_bytes()),
            ReceiptCheck::Intact {
                entry_count: 2,
                release: "0.6.11".to_string(),
                bundle_sha256: "4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108"
                    .to_string(),
            }
        );
        let bundle: ReceiptBundle = serde_json::from_str(&file).unwrap();
        assert_eq!(mac_pretty(&bundle).unwrap(), file.as_bytes());
    }

    #[test]
    fn mac_0613_receipt_file_with_usage_checks_intact_and_detects_tampering() {
        let mut bundle: ReceiptBundle = serde_json::from_str(&mac_file()).unwrap();
        bundle.build.release = "0.6.13".to_string();
        bundle.entries[0].usage = Some(TrustUsageSummary {
            compute_value_micro_usd: Some(12_500),
            cost_source: "reported".to_string(),
            diem_credits_micro_usd: Some(12_500),
            eth_spent_gwei: None,
            funding_kind: "account_credit".to_string(),
            note: "Reported by Venice API key.".to_string(),
            rail_label: Some("Venice account — DIEM / credits".to_string()),
            status: "settled".to_string(),
            usd_credits_micro_usd: Some(250),
        });
        bundle.bundle_sha256 = bundle.payload().digest().unwrap();
        let pretty = mac_pretty(&bundle).unwrap();
        let text = String::from_utf8(pretty.clone()).unwrap();

        assert_eq!(
            check_receipt_bytes(&pretty),
            ReceiptCheck::Intact {
                entry_count: 2,
                release: "0.6.13".to_string(),
                bundle_sha256: bundle.bundle_sha256.clone(),
            }
        );

        let decoded: ReceiptBundle = serde_json::from_slice(&pretty).unwrap();
        assert_eq!(mac_pretty(&decoded).unwrap(), pretty);

        let tampered = text.replace(
            "\"diemCreditsMicroUSD\" : 12500",
            "\"diemCreditsMicroUSD\" : 12501",
        );
        assert_eq!(
            check_receipt_bytes(tampered.as_bytes()),
            ReceiptCheck::Altered
        );

        // Structured usage summary line surfaces reported DIEM + USD credits + compute.
        let summary = usage_summary_line(&decoded.entries).expect("usage summary");
        assert!(summary.contains("DIEM"), "{summary}");
        assert!(summary.contains("credits"), "{summary}");
        assert!(summary.contains("compute"), "{summary}");
    }

    #[test]
    fn build_turn_usage_records_reported_venice_cost_and_never_fabricates_zero() {
        let reported = VeniceCost {
            diem: Some(0.014),
            usd: Some(0.0005),
        };
        let key_usage = build_turn_usage(DoorRoute::Venice, VenicePays::Key, Some(&reported), false);
        assert_eq!(key_usage.funding_kind, "account_credit");
        assert_eq!(key_usage.cost_source, "reported");
        assert_eq!(key_usage.status, "settled");
        assert_eq!(key_usage.diem_credits_micro_usd, Some(14_000));
        assert_eq!(key_usage.usd_credits_micro_usd, Some(500));
        assert_eq!(key_usage.compute_value_micro_usd, Some(14_500));

        // Missing provider cost stays explicitly unresolved/unknown, never 0.
        let missing = build_turn_usage(DoorRoute::Venice, VenicePays::Key, None, false);
        assert_eq!(missing.status, "unresolved");
        assert_eq!(missing.cost_source, "unknown");
        assert_eq!(missing.compute_value_micro_usd, None);

        // Interrupted turn never claims reported settlement even if partial cost was attached.
        let failed = build_turn_usage(DoorRoute::Venice, VenicePays::Wallet, Some(&reported), true);
        assert_eq!(failed.funding_kind, "wallet_payment");
        assert_eq!(failed.status, "unresolved");
        assert_eq!(failed.compute_value_micro_usd, None);

        // Exporting a Windows receipt with `build_turn_usage` verifies intact byte for byte.
        let entry = ReceiptEntry::from_sent_with_usage(
            &sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-06T12:00:00Z", 1),
            None,
            1,
            Some(key_usage),
        )
        .unwrap();
        let saved = receipt_bundle(
            vec![entry],
            BuildPosture::windows("0.7.1".to_string(), "Cloud allowed", None),
            None,
            at("2026-12-06T12:01:00Z"),
        )
        .unwrap();
        assert!(matches!(
            check_receipt_bytes(&saved.bytes),
            ReceiptCheck::Intact { entry_count: 1, .. }
        ));
    }

    #[test]
    fn hostile_receipt_files_are_refused_without_a_panic() {
        let file = mac_file();
        let deep = "[".repeat(10_000) + &"]".repeat(10_000);
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"null".to_vec(),
            b"[]".to_vec(),
            b"\"receipt\"".to_vec(),
            vec![0xff, 0xfe, 0x7b],
            file.replacen(
                "\"build\" : {",
                &format!("\"build\" : {deep}, \"was\" : {{"),
                1,
            )
            .into_bytes(),
            file.replace(
                "\"priorTurnCount\" : 4",
                "\"priorTurnCount\" : 99999999999999999999",
            )
            .into_bytes(),
            file.replace("\"priorTurnCount\" : 4", "\"priorTurnCount\" : 4.5")
                .into_bytes(),
            file.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : \"1\"")
                .into_bytes(),
            file.replace("\"verified\" : true", "\"verified\" : \"yes\"")
                .into_bytes(),
            file.replace(
                "\"sentAt\" : \"2026-12-05T23:01:00Z\"",
                "\"sentAt\" : \"2026-12-05T23:01:00.5Z\"",
            )
            .into_bytes(),
            file.replace(
                "\"sentAt\" : \"2026-12-05T23:01:00Z\"",
                "\"sentAt\" : \"2026-13-05T23:01:00Z\"",
            )
            .into_bytes(),
            file.replace(
                "\"receiptID\" : \"0BADF00D-0000-4000-8000-00000000BEEF\"",
                "\"receiptID\" : \"0BADF00D000040008000-00000000BEEF\"",
            )
            .into_bytes(),
            file.replace(
                "\"release\" : \"0.6.11\",",
                "\"release\" : \"0.6.11\", \"release\" : \"9\",",
            )
            .into_bytes(),
            file.replace(
                "\"bundleSHA256\" : \"4ae8",
                "\"bundleSHA256\" : null, \"x\" : \"",
            )
            .into_bytes(),
        ];
        for case in cases {
            assert_eq!(check_receipt_bytes(&case), ReceiptCheck::Unreadable);
        }
        assert_eq!(
            check_receipt_bytes(
                file.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : 2")
                    .as_bytes()
            ),
            ReceiptCheck::Unsupported
        );
        // A key neither app knows is outside the digest, so it is passed over,
        // however deep it nests.
        let extra = file.replacen("{\n", &format!("{{\n  \"extra\" : {deep},\n"), 1);
        assert!(matches!(
            check_receipt_bytes(extra.as_bytes()),
            ReceiptCheck::Intact { .. }
        ));
    }

    #[test]
    fn a_receipt_number_is_read_back_in_capitals() {
        // A file whose digest covers a lowercase receipt number: the Mac writes
        // capitals, so both apps find it altered.
        let lowercase = mac_file().replace(
            "C0FFEE00-1234-4ABC-8DEF-001122334455",
            "c0ffee00-1234-4abc-8def-001122334455",
        );
        let mut value: serde_json::Value = serde_json::from_str(&lowercase).unwrap();
        let mut payload = value.as_object().unwrap().clone();
        payload.remove("redactionPolicy");
        payload.remove("bundleSHA256");
        let digest = sha256_hex(&serde_json::to_vec(&payload).unwrap());
        value["bundleSHA256"] = serde_json::Value::String(digest);
        assert_eq!(
            check_receipt_bytes(&serde_json::to_vec(&value).unwrap()),
            ReceiptCheck::Altered
        );
    }

    #[test]
    fn receipt_files_over_the_cap_are_not_read() {
        assert_eq!(
            read_capped(&[7u8; 10][..], 10).unwrap(),
            Some(vec![7u8; 10])
        );
        assert_eq!(read_capped(&[7u8; 11][..], 10).unwrap(), None);
    }

    #[test]
    fn checks_pass_stop_and_clear_as_on_the_mac() {
        let state = TrustState::default();
        state.check_passed("a", &proof(1_796_500_740), true);
        state.check_passed("b", &proof(1_796_500_000), false);
        assert_eq!(state.view("a").0.map(|check| check.via_tor), Some(true));

        state.check_stopped("a", "attestation_failed");
        let (check, stop, _) = state.view("a");
        assert_eq!(
            (check, stop),
            (None, Some(stop_reason("attestation_failed")))
        );
        assert!(state.view("b").0.is_some());

        state.check_passed("a", &proof(1_796_500_800), true);
        assert_eq!(state.view("a").1, None);

        state.check_stopped("a", "near_unreachable");
        state.clear_checks();
        let (a, stop, _) = state.view("a");
        assert_eq!((a, stop, state.view("b").0), (None, None, None));
    }

    #[test]
    fn a_failed_lock_keeps_the_check_that_passed() {
        let state = TrustState::default();
        state.check_passed("a", &proof(1_796_500_740), true);
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = state.session();
            panic!("a panic while the facts are held");
        }));
        assert!(poisoned.is_err());
        assert!(state.session.is_poisoned());
        assert!(state.view("a").0.is_some());
        state.check_passed("b", &proof(1_796_500_740), false);
        assert!(state.view("b").0.is_some());
    }

    #[test]
    fn a_turn_keeps_one_receipt() {
        let state = TrustState::default();
        let request = sent(
            "11111111-2222-3333-4444-55555555aaaa",
            "2026-12-05T20:00:00Z",
            2,
        );
        state.record_receipt(ReceiptEntry::from_sent(&request, None, 0).unwrap());
        state.record_receipt(ReceiptEntry::from_sent(&request, None, 2).unwrap());
        let receipts = state.view("a").2;
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].restored_placeholder_count, 2);
    }

    #[test]
    fn a_chat_receipt_is_rebuilt_only_when_exact() {
        let state = TrustState::default();
        let masked = sent(
            "11111111-2222-3333-4444-55555555aaaa",
            "2026-12-05T20:00:00Z",
            2,
        );
        assert!(matches!(
            chat_receipt(&state, &masked, None, None),
            Err(AppError::NotFound(_))
        ));

        // When the caller passes the persisted restored_count (e.g. after app restart),
        // the receipt can be rebuilt faithfully even for masked turns.
        let rebuilt = chat_receipt(&state, &masked, Some(&model_signature()), Some(2)).unwrap();
        assert_eq!(rebuilt.restored_placeholder_count, 2);
        assert!(rebuilt.near_signature.is_some());

        state
            .record_receipt(ReceiptEntry::from_sent(&masked, Some(&model_signature()), 2).unwrap());
        let kept = chat_receipt(&state, &masked, None, None).unwrap();
        assert_eq!(kept.restored_placeholder_count, 2);
        assert!(kept.near_signature.is_some());

        // Pruning a deleted chat's turn removes its receipt from session memory.
        state.remove_receipts_by_str(std::slice::from_ref(&masked.turn_id));
        assert!(matches!(
            chat_receipt(&state, &masked, None, None),
            Err(AppError::NotFound(_))
        ));

        let plain = sent(
            "22222222-2222-3333-4444-55555555aaaa",
            "2026-12-05T20:00:00Z",
            0,
        );
        assert_eq!(
            chat_receipt(&state, &plain, None, None)
                .unwrap()
                .restored_placeholder_count,
            0
        );

        let unreadable = sent("not-a-turn", "2026-12-05T20:00:00Z", 0);
        assert!(matches!(
            chat_receipt(&state, &unreadable, None, None),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn signatures_map_to_the_mac_kinds() {
        let summary = SignatureSummary::from(&model_signature());
        assert_eq!(
            (summary.kind.as_str(), summary.verified),
            ("provider_tee", true)
        );
        let NearSignatureDto::ModelVerified(signed) = model_signature() else {
            unreachable!()
        };
        let gateway = SignatureSummary::from(&NearSignatureDto::GatewayVerified(signed));
        assert_eq!((gateway.kind.as_str(), gateway.verified), ("gateway", true));
        let unavailable = SignatureSummary::from(&NearSignatureDto::Unavailable {
            completion: Some("chatcmpl-1".to_string()),
        });
        assert_eq!(
            (
                unavailable.kind.as_str(),
                unavailable.verified,
                unavailable.chat_id.as_deref()
            ),
            ("unverified", false, Some("chatcmpl-1"))
        );
        for blocked in [
            NearSignatureDto::InvalidBlocked,
            NearSignatureDto::UnavailableBlocked,
        ] {
            let summary = SignatureSummary::from(&blocked);
            assert_eq!((summary.verified, summary.chat_id), (false, None));
        }
    }

    #[test]
    fn stops_that_end_a_check() {
        for code in [
            "attestation_failed",
            "near_unreachable",
            "near_sidecar_missing",
            "near_sidecar_io",
            "invalid_upstream_response",
        ] {
            assert!(stop_drops_check(code), "{code}");
        }
        for code in [
            "near_failed",
            "near_unauthorized",
            "insufficient_funds",
            "rate_limited",
            "invalid_request_error",
        ] {
            assert!(!stop_drops_check(code), "{code}");
        }
    }

    #[test]
    fn deposit_expiry_is_read_from_the_wallet_note() {
        use serde_json::json;
        assert_eq!(
            expiry_from_view(json!({"wallet": {"has_note": false, "pending_request": false}})),
            ExpiryDto::NoDeposit
        );
        assert_eq!(
            expiry_from_view(
                json!({"wallet": {"has_note": true, "note": {"note_id": 1, "expiry_ts": 1_795_000_000}}})
            ),
            ExpiryDto::Deposit {
                expires_at: DateTime::from_timestamp(1_795_000_000, 0).unwrap()
            }
        );
        for unreadable in [
            json!({}),
            json!({"wallet": "x"}),
            json!({"wallet": {"note": {"expiry_ts": "soon"}}}),
            json!({"wallet": {"note": {"expiry_ts": i64::MAX}}}),
        ] {
            assert!(matches!(
                expiry_from_view(unreadable),
                ExpiryDto::Unreadable { .. }
            ));
        }
    }

    #[test]
    fn authenticode_statuses_map_to_signature_states() {
        let read = |status: &str| {
            authenticode_signature(&format!(
                r#"{{"status":"{status}","message":"","subject":" CN=Regents ","thumbprint":"AB12"}}"#
            ))
        };
        assert_eq!(read("Valid").status, SignatureStatus::Signed);
        assert_eq!(read("Valid").signer.as_deref(), Some("CN=Regents"));
        assert_eq!(read("NotSigned").status, SignatureStatus::Unsigned);
        assert_eq!(read("HashMismatch").status, SignatureStatus::Altered);
        assert_eq!(read("NotTrusted").status, SignatureStatus::Untrusted);
        assert_eq!(read("UnknownError").status, SignatureStatus::Unverified);
        assert_eq!(
            authenticode_signature("not json").status,
            SignatureStatus::Unverified
        );
        let nulls = authenticode_signature(
            r#"{"status":"NotSigned","message":null,"subject":null,"thumbprint":null}"#,
        );
        assert_eq!((nulls.signer, nulls.thumbprint), (None, None));
    }

    #[test]
    fn the_update_key_id_comes_from_the_key_itself() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let pubkey = config["plugins"]["updater"]["pubkey"].as_str().unwrap();
        let text = String::from_utf8(base64_decode(pubkey).unwrap()).unwrap();
        let commented = text.lines().next().unwrap().rsplit(' ').next().unwrap();
        assert_eq!(minisign_key_id(pubkey).as_deref(), Some(commented));
        assert_eq!(minisign_key_id("bm90IGEga2V5"), None);
        assert_eq!(base64_decode("aGk="), Some(b"hi".to_vec()));
        assert_eq!(base64_decode("a$"), None);
    }

    #[test]
    fn powershell_literals_expand_nothing() {
        assert_eq!(
            powershell_literal("C:\\Users\\O'Brien\u{2019}s $HOME\\Cloak.exe"),
            "'C:\\Users\\O''Brien\u{2019}\u{2019}s $HOME\\Cloak.exe'"
        );
    }

    #[test]
    fn test_alert_answers_map_to_outcomes() {
        assert!(toast_outcome("Accepted").ok);
        for refused in [
            "DisabledForApplication",
            "DisabledForUser",
            "DisabledByGroupPolicy",
            "DisabledByManifest",
            "Error: Element not found.",
            "",
        ] {
            assert!(!toast_outcome(refused).ok, "{refused}");
        }
    }

    #[test]
    fn hardware_details_carry_the_check_time() {
        let check = PassedCheck {
            proof: proof(1_796_500_740),
            via_tor: true,
        };
        assert_eq!(
            check.details().map(|details| details.checked_at),
            Some(at("2026-12-05T19:59:00Z"))
        );
        let far = PassedCheck {
            proof: proof(u64::MAX),
            via_tor: true,
        };
        assert!(far.details().is_none());
        assert!(far.attestation("m").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bounded_runs_end_at_the_limit() {
        let started = std::time::Instant::now();
        let mut sleep = tokio::process::Command::new("sleep");
        sleep.arg("5");
        assert!(
            run_bounded(sleep, Duration::from_millis(200))
                .await
                .is_err()
        );
        assert!(started.elapsed() < Duration::from_secs(2));

        let mut echo = tokio::process::Command::new("echo");
        echo.arg("hi");
        let output = run_bounded(echo, Duration::from_secs(5)).await.unwrap();
        assert_eq!(output.stdout, b"hi\n");
    }
}
