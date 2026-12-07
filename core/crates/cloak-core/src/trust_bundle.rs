//! Cross-platform `CloudReceiptBundle` verification, canonical Mac JSON formatting,
//! and reviewed formal-verification catalog (`formal/`).
//!
//! Keeps Mac (`app/Sources/CloakChat/CloudReceiptBundle.swift`), Windows
//! (`windows/src-tauri/src/trust_proofs.rs`), and the `cloak trust` CLI on a single
//! canonical schema — including `Entry.usage` (`CloudUsageReceipt`, added in Mac 0.6.13)
//! so bundles exported on any platform verify byte-for-byte on every other platform.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use chrono::{DateTime, NaiveDateTime, SubsecRound, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Exact redaction policy string written by Mac `CloudReceiptBundle` and Windows.
pub const REDACTION_POLICY: &str =
    "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.";

/// Current supported `CloudReceiptBundle.schemaVersion`.
pub const RECEIPT_SCHEMA_VERSION: i64 = 1;

/// Maximum receipt bundle file size Cloak will read from disk (25 MiB).
pub const MAX_RECEIPT_FILE_BYTES: u64 = 25 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Canonical receipt bundle types (fields listed in exact ASCII `.sortedKeys` order)
// ---------------------------------------------------------------------------

/// Whole-second UTC timestamp formatted identically to Swift `.iso8601` (`YYYY-MM-DDTHH:MM:SSZ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReceiptTime(DateTime<Utc>);

impl ReceiptTime {
    pub fn new(at: DateTime<Utc>) -> Self {
        Self(at.trunc_subsecs(0))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let shaped = bytes.len() == 20
            && bytes.iter().enumerate().all(|(at, b)| match at {
                4 | 7 => *b == b'-',
                10 => *b == b'T',
                13 | 16 => *b == b':',
                19 => *b == b'Z',
                _ => b.is_ascii_digit(),
            });
        if !shaped {
            return None;
        }
        NaiveDateTime::parse_from_str(&text[..19], "%Y-%m-%dT%H:%M:%S")
            .ok()
            .map(|at| Self(at.and_utc()))
    }

    pub fn as_datetime(self) -> DateTime<Utc> {
        self.0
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

/// Receipt turn identifier written in uppercase hyphenated form, matching Swift `UUID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptId(Uuid);

impl ReceiptId {
    pub fn new(id: Uuid) -> Self {
        Self(id)
    }

    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == 36).then(|| Uuid::try_parse(text).ok().map(Self)).flatten()
    }

    pub fn as_uuid(self) -> Uuid {
        self.0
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

/// `CloudReceiptBundle.BuildPosture` in exact `.sortedKeys` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildPosture {
    #[serde(rename = "appleCDHash", skip_serializing_if = "Option::is_none")]
    pub apple_cd_hash: Option<String>,
    #[serde(rename = "appleTeamID", skip_serializing_if = "Option::is_none")]
    pub apple_team_id: Option<String>,
    #[serde(rename = "binarySHA256", skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq_key_fingerprint: Option<String>,
    pub release: String,
    pub security_profile: String,
}

/// `CloudReceiptBundle.AttestationSummary` in exact `.sortedKeys` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttestationSummary {
    pub checked_at: ReceiptTime,
    #[serde(rename = "isHybridPostQuantumTLS")]
    pub is_hybrid_post_quantum_tls: bool,
    #[serde(rename = "modelID")]
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_key_exchange: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_protocol: Option<String>,
}

/// `CloudReceiptBundle.SignatureSummary` in exact `.sortedKeys` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_algo: Option<String>,
    pub verified: bool,
}

/// Mac `CloudUsageReceipt` in strict ASCII `.sortedKeys` byte order so canonical SHA-256 digests
/// match Swift `JSONEncoder([.sortedKeys, .withoutEscapingSlashes])` byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    #[serde(rename = "computeValueMicroUSD", skip_serializing_if = "Option::is_none")]
    pub compute_value_micro_usd: Option<u64>,
    pub cost_source: String,
    #[serde(rename = "diemCreditsMicroUSD", skip_serializing_if = "Option::is_none")]
    pub diem_credits_micro_usd: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eth_spent_gwei: Option<u64>,
    pub funding_kind: String,
    pub note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail_label: Option<String>,
    pub status: String,
    #[serde(rename = "usdCreditsMicroUSD", skip_serializing_if = "Option::is_none")]
    pub usd_credits_micro_usd: Option<u64>,
}

/// `CloudReceiptBundle.Entry` in exact `.sortedKeys` field order (including optional `usage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_notice: Option<String>,
    pub destination: String,
    pub model_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near_signature: Option<SignatureSummary>,
    #[serde(rename = "outgoingTextSHA256")]
    pub outgoing_text_sha256: String,
    pub prior_turn_count: i64,
    pub provider_name: String,
    #[serde(rename = "receiptID")]
    pub receipt_id: ReceiptId,
    pub replaced_kinds: Vec<String>,
    pub replacement_count: i64,
    pub restored_placeholder_count: i64,
    pub rewritten_locally: bool,
    pub sent_at: ReceiptTime,
    pub spending_detail: String,
    pub spending_method: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageSummary>,
}

/// Complete `CloudReceiptBundle` file representation in exact `.sortedKeys` order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptBundle {
    pub build: BuildPosture,
    #[serde(rename = "bundleSHA256")]
    pub bundle_sha256: String,
    pub entries: Vec<ReceiptEntry>,
    pub exported_at: ReceiptTime,
    pub redaction_policy: String,
    pub schema_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tee_attestation: Option<AttestationSummary>,
}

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

fn canonical_digest(
    build: &BuildPosture,
    entries: &[ReceiptEntry],
    exported_at: ReceiptTime,
    schema_version: i64,
    tee_attestation: Option<&AttestationSummary>,
) -> serde_json::Result<String> {
    let bytes = serde_json::to_vec(&CanonicalPayload {
        build,
        entries,
        exported_at,
        schema_version,
        tee_attestation,
    })?;
    Ok(sha256_hex(&bytes))
}

impl ReceiptBundle {
    /// Builds a signed `ReceiptBundle`, sorting entries newest-first and computing `bundleSHA256`.
    pub fn build(
        mut entries: Vec<ReceiptEntry>,
        build: BuildPosture,
        tee_attestation: Option<AttestationSummary>,
        exported_at: DateTime<Utc>,
    ) -> serde_json::Result<Self> {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.sent_at));
        let exported_at = ReceiptTime::new(exported_at);
        let bundle_sha256 = canonical_digest(
            &build,
            &entries,
            exported_at,
            RECEIPT_SCHEMA_VERSION,
            tee_attestation.as_ref(),
        )?;
        Ok(Self {
            build,
            bundle_sha256,
            entries,
            exported_at,
            redaction_policy: REDACTION_POLICY.to_string(),
            schema_version: RECEIPT_SCHEMA_VERSION,
            tee_attestation,
        })
    }

    /// Recomputes the canonical SHA-256 digest over the bundle's signed fields.
    pub fn recompute_digest(&self) -> serde_json::Result<String> {
        canonical_digest(
            &self.build,
            &self.entries,
            self.exported_at,
            self.schema_version,
            self.tee_attestation.as_ref(),
        )
    }

    /// Aggregates structured usage metadata across all entries in the bundle.
    pub fn usage_totals(&self) -> ReceiptUsageTotals {
        let mut t = ReceiptUsageTotals::default();
        for usage in self.entries.iter().filter_map(|e| e.usage.as_ref()) {
            t.usage_entry_count += 1;
            t.total_diem_micro_usd = t.total_diem_micro_usd.saturating_add(usage.diem_credits_micro_usd.unwrap_or(0));
            t.total_usd_credits_micro_usd = t.total_usd_credits_micro_usd.saturating_add(usage.usd_credits_micro_usd.unwrap_or(0));
            t.total_compute_value_micro_usd = t.total_compute_value_micro_usd.saturating_add(usage.compute_value_micro_usd.unwrap_or(0));
            t.total_eth_spent_gwei = t.total_eth_spent_gwei.saturating_add(usage.eth_spent_gwei.unwrap_or(0));
            if usage.status == "unresolved" || usage.cost_source == "unknown" {
                t.unresolved_usage_count += 1;
            }
        }
        t
    }

    /// Encodes the bundle in Swift `JSONEncoder([.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])` layout.
    pub fn to_mac_pretty_json(&self) -> serde_json::Result<Vec<u8>> {
        mac_pretty_json(self)
    }
}

/// Formatter matching Swift `JSONEncoder.OutputFormatting.prettyPrinted`:
/// two-space indents, `" : "` key-value separator, and a blank line inside empty arrays/objects.
#[derive(Default)]
struct MacPrettyFormatter {
    depth: usize,
    has_value: bool,
}

impl MacPrettyFormatter {
    fn open<W: ?Sized + io::Write>(&mut self, w: &mut W, b: &[u8]) -> io::Result<()> {
        self.depth += 1;
        self.has_value = false;
        w.write_all(b)
    }
    fn close<W: ?Sized + io::Write>(&mut self, w: &mut W, b: &[u8]) -> io::Result<()> {
        self.depth -= 1;
        if !self.has_value {
            w.write_all(b"\n")?;
        }
        w.write_all(b"\n")?;
        self.indent(w)?;
        w.write_all(b)
    }
    fn item<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        w.write_all(if first { b"\n" } else { b",\n" })?;
        self.indent(w)
    }
    fn indent<W: ?Sized + io::Write>(&self, w: &mut W) -> io::Result<()> {
        (0..self.depth).try_for_each(|_| w.write_all(b"  "))
    }
}

impl serde_json::ser::Formatter for MacPrettyFormatter {
    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> { self.open(w, b"[") }
    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> { self.close(w, b"]") }
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> { self.item(w, first) }
    fn end_array_value<W: ?Sized + io::Write>(&mut self, _: &mut W) -> io::Result<()> { self.has_value = true; Ok(()) }
    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> { self.open(w, b"{") }
    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> { self.close(w, b"}") }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> { self.item(w, first) }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> { w.write_all(b" : ") }
    fn end_object_value<W: ?Sized + io::Write>(&mut self, _: &mut W) -> io::Result<()> { self.has_value = true; Ok(()) }
}

/// Serializes any `Serialize` value using Swift `JSONEncoder` `.prettyPrinted` formatting.
pub fn mac_pretty_json<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut bytes, MacPrettyFormatter::default());
    value.serialize(&mut ser)?;
    Ok(bytes)
}

/// Aggregated usage summary extracted from a verified `CloudReceiptBundle`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptUsageTotals {
    pub usage_entry_count: usize,
    pub total_diem_micro_usd: u64,
    pub total_usd_credits_micro_usd: u64,
    pub total_compute_value_micro_usd: u64,
    pub total_eth_spent_gwei: u64,
    pub unresolved_usage_count: usize,
}

/// Outcome of verifying a `CloudReceiptBundle` byte slice or file on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReceiptBundleCheck {
    Intact {
        entry_count: usize,
        release: String,
        security_profile: String,
        bundle_sha256: String,
        verified_near_signatures: usize,
        tee_attested_model: Option<String>,
        usage_totals: ReceiptUsageTotals,
    },
    Altered,
    Unsupported {
        schema_version: i64,
    },
    Unreadable,
    TooLarge,
}

impl ReceiptBundleCheck {
    pub fn is_intact(&self) -> bool {
        matches!(self, Self::Intact { .. })
    }
}

/// Computes lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Computes lowercase hex SHA-256 of a file by streaming it in chunks.
pub fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Reads at most `cap` bytes from `reader`; returns `Ok(None)` when the stream exceeds `cap`.
pub fn read_capped(reader: impl Read, cap: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= cap).then_some(bytes))
}

/// Verifies a `CloudReceiptBundle` JSON payload in memory (supports both legacy v1 and
/// Mac `0.6.13+` bundles carrying `Entry.usage`).
pub fn verify_receipt_bundle_bytes(bytes: &[u8]) -> ReceiptBundleCheck {
    let Ok(bundle) = serde_json::from_slice::<ReceiptBundle>(bytes) else {
        return ReceiptBundleCheck::Unreadable;
    };
    if bundle.schema_version != RECEIPT_SCHEMA_VERSION {
        return ReceiptBundleCheck::Unsupported { schema_version: bundle.schema_version };
    }
    match bundle.recompute_digest() {
        Ok(digest) if digest == bundle.bundle_sha256 => {
            let verified_near_signatures = bundle
                .entries
                .iter()
                .filter(|e| e.near_signature.as_ref().is_some_and(|s| s.verified))
                .count();
            let usage_totals = bundle.usage_totals();
            ReceiptBundleCheck::Intact {
                entry_count: bundle.entries.len(),
                release: bundle.build.release,
                security_profile: bundle.build.security_profile,
                bundle_sha256: bundle.bundle_sha256,
                verified_near_signatures,
                tee_attested_model: bundle.tee_attestation.map(|att| att.model_id),
                usage_totals,
            }
        }
        _ => ReceiptBundleCheck::Altered,
    }
}

/// Reads up to `MAX_RECEIPT_FILE_BYTES` from `path` and verifies the receipt bundle's digest.
pub fn verify_receipt_bundle_file(path: &Path) -> ReceiptBundleCheck {
    match File::open(path).and_then(|file| read_capped(file, MAX_RECEIPT_FILE_BYTES)) {
        Ok(Some(bytes)) => verify_receipt_bundle_bytes(&bytes),
        Ok(None) => ReceiptBundleCheck::TooLarge,
        Err(_) => ReceiptBundleCheck::Unreadable,
    }
}

// ---------------------------------------------------------------------------
// Canonical Formal Verification Catalog (`formal/`, aligned with Mac 0.6.13)
// ---------------------------------------------------------------------------

/// One reviewed formal specification in Cloak's repository `formal/` suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalSpecItem {
    pub id: &'static str,
    pub name: &'static str,
    pub engine: &'static str,
    pub scope: &'static str,
    pub mapped_code: &'static str,
    pub invariants: &'static [&'static str],
}

/// Reviewed summary of Cloak's design-time Everystate TLA+ and OpenShell Z3 specs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalVerificationCatalog {
    pub tla_model_count: usize,
    pub tla_config_count: usize,
    pub z3_evaluated_count: usize,
    pub z3_unsupported_count: usize,
    pub z3_summary_note: &'static str,
    pub scope_disclaimer: &'static str,
    pub state_machines: Vec<FormalSpecItem>,
    pub containment_policies: Vec<FormalSpecItem>,
}

const fn spec(
    id: &'static str,
    name: &'static str,
    engine: &'static str,
    scope: &'static str,
    mapped_code: &'static str,
    invariants: &'static [&'static str],
) -> FormalSpecItem {
    FormalSpecItem { id, name, engine, scope, mapped_code, invariants }
}

const TLA: &str = "Everystate TLA+";
const TLA_SL: &str = "Everystate TLA+ (safety + liveness)";
const Z3: &str = "OpenShell Z3 SMT";

const STATE_MACHINE_SPECS: &[FormalSpecItem] = &[
    spec("ModeIsolation", "ModeIsolation.tla", TLA, "Mac app",
        "Conversation.swift · LocalContext.swift",
        &["ModeLockedAfterFirstTurn", "NoLocalAccessToCloud"]),
    spec("CloakDoorFailClosed", "CloakDoorFailClosed.tla", TLA, "Both apps",
        "CloakDoor/Door.swift · core/crates/cloak-door",
        &["NoSecretLeakOrSpend", "NoRawFallbackOnRewriterError", "NeuralPiiFailClosed", "NoAliasRestoreInToolArgs"]),
    spec("ZkApiExpiryGuard", "ZkApiExpiryGuard.tla", TLA, "Both apps",
        "CloakChat/ExpiryGuard.swift · windows/src-tauri/src/expiry_care.rs",
        &["NoGasShortfallFreeze", "NoWithdrawWhileTurnActive", "NoActiveEscrowWhenWithdrawn"]),
    spec("TempoChannel", "TempoChannel.tla", TLA, "Both apps",
        "guest/sender · mpp 0.20.0",
        &["WithinDeposit", "SingleSettlement", "GracePeriodRespected", "NoSpendAfterClose"]),
    spec("SessionHistoryIsolation", "SessionHistoryIsolation.tla", TLA, "Both apps",
        "guest/runner · cloak-session-guard.ts",
        &["NoRawSecretInSessionStore", "NoEncodedRedactionBypass"]),
    spec("GuestFilesystemIsolation", "GuestFilesystemIsolation.tla", TLA, "Both apps",
        "reference/wrapper/sandbox · guest/image/init · guest/runner/main.go",
        &["WrapperReadOnlyPreserved", "PayDiskIsolatedFromSandbox", "NoSymlinkEscapeToProtectedPath"]),
    spec("SpendLedger", "SpendLedger.tla", TLA_SL, "Both apps",
        "CloakChat/SpendGuard.swift · core/crates/cloak-core/src/spend_guard.rs",
        &["NoSpendPastDailyCap", "NoSpendWhileCorrupt", "NoPostDispatchReleaseBypass", "NoDoubleChargeOnIdempotencyReplay", "EveryReservationTerminates"]),
    spec("ArcBridgeJournal", "ArcBridgeJournal.tla", TLA_SL, "Both apps",
        "CloakChat/ArcWallet.swift · core/crates/cloak-core/src/bridge.rs",
        &["NoDoubleClaim", "NoLostPendingBurnOnCorruptJournal", "NoLostPendingBurnOnOverflow", "NoMintWithoutReadyAttestation", "PersistedBurnEventuallyClaimed"]),
    spec("SecurityProfileGate", "SecurityProfileGate.tla", TLA_SL, "Both apps",
        "SecurityProfile.swift · core/crates/cloak-core/src/security_profile.rs",
        &["NoNewCloudStartUnderLocalOnly", "NoDirectCloudOutsidePrivateCloud", "LocalOnlyEventuallyStopsCloud", "NonPrivateEventuallyStopsDirectSender"]),
    spec("ShieldedWallet", "ShieldedWallet.tla", TLA_SL, "Shared engine",
        "wallet/engine/src/{session,chain,state}.rs · ShieldedWallet.swift",
        &["NoDoubleBroadcastPerQuote", "NoBroadcastWhenFeeChanged", "NoBroadcastWithoutFullSimulation", "NoBroadcastWhenViewOnlyOrOffline", "NoBroadcastOnDamagedState", "NoLeakedPendingOpsOnFailure", "ActiveActionEventuallyCompletes"]),
    spec("KeychainKeySafety", "KeychainKeySafety.tla", TLA_SL, "Mac app",
        "CloakControl/KeychainStore.swift · ConversationStore.swift · ShieldedWalletVault.swift",
        &["NoOverwriteOfExistingKey", "NoKeyMintOverSealedData", "NoLegacyKeychainTouchInIsolatedDev", "KeyLookupEventuallyResolves"]),
    spec("ShieldedWalletBroadcast", "ShieldedWalletBroadcast.tla", TLA_SL, "Shared engine",
        "wallet/engine/src/{broadcast,artifacts,session}.rs · ShieldedWalletPhase1Core.swift",
        &["NoDoublePaymentOnBroadcasterRetry", "BroadcasterFeeCapRespected", "NoClearnetLeakUnderTorPolicy", "NoUnverifiedArtifactInProver", "BroadcastAttemptEventuallyResolves"]),
    spec("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund.tla", TLA_SL, "Shared engine",
        "wallet/engine/src/{phase3_swap_ai,keys,state,session}.rs · ShieldedWalletMultiChain.swift",
        &["NoReplayOrTamperedQuoteExecution", "NoEphemeralReuseOrEOALinkage", "NoExecutionOnStaleOracleOrExcessSlippage", "NoClearnetSwapOrAIFundUnderAnon", "NoEphemeralSweepToMainEOA", "Phase3QuoteEventuallyResolves"]),
    spec("SurplusPaymentAndPrivacy", "SurplusPaymentAndPrivacy.tla", TLA, "Shared core",
        "CloakChat/{Surplus,SurplusWallet}.swift · core/crates/cloak-core/src/surplus.rs · guest/sender/src/lib.rs",
        &["NoSurplusOutsidePrivateCloud", "NoZdrSilentDowngrade", "NoDoubleSignWhileUncertain", "NeverExceedsTurnSpendCap", "Permit2UptoRequiresAllowance"]),
    spec("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareCustody.tla", TLA_SL, "Shared engine",
        "wallet/engine/src/hardware.rs · ShieldedWalletHardwareCustody.swift · windows/src-tauri/src/shielded_hw.rs",
        &["NoBluetoothOrWirelessDerivation", "NoUnsafeFirmwareOrAppDerivation", "NoUnverifiedSignatureDerivation", "NoUndisclosedOrUnwrappedKeyPersistence", "HardwareDerivationEventuallyResolves"]),
    spec("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle.tla", TLA_SL, "Shared engine",
        "wallet/engine/src/{privacy_pools,privacy_pools_lifecycle,privacy_pools_live}.rs · wallet/privacy-pools-worker",
        &["NoProvingWithMismatchedVerifier", "NoSpendOfPendingAspNote", "NoSubmitWithExpiredQuoteOrStaleAspRoot", "NoSilentSelfRelayOrRagequitFallback", "NoDoubleSpendAfterTimeoutOrCrash", "InFlightOpEventuallyReconciles"]),
    spec("RegentsAccountLink", "RegentsAccountLink.tla", TLA_SL, "Shared core",
        "core/crates/cloak-core/src/regents_account.rs · app/Sources/CloakChat/RegentsAccount.swift · windows/src-tauri/src/regents_account.rs",
        &["NoNetworkInRestrictedProfiles", "NoReplayOrExpiredApproval", "DisconnectClearsLocalToken", "StrictCustodyIsolation", "PendingChallengeEventuallyResolves"]),
    spec("PqFramesAccountLifecycle", "PqFramesAccountLifecycle.tla", "Everystate TLA+ (safety + liveness · experimental dev-only)", "Shared engine",
        "wallet/engine/src/{pq_frames,lean_sphincs,frames_account}.rs · ShieldedWalletPqFrames.swift",
        &["NoSigningWithMismatchedProfileOrVersion", "FullIntentApprovalCoversAllFrames", "NoFalseSuccessOnPartialFrameRevert", "NoDoubleSubmitOrSilentIntentMutation", "NoClearnetBrokerBypass", "PendingFramesOpEventuallyReconciles"]),
    spec("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcs.tla", "Everystate TLA+ (safety + liveness · experimental dev-only · synthetic non-ZK prototype)", "Shared engine",
        "wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,verifier,aggregator,daisugi_rlp}.rs · wallet/engine/src/{lean_pcs,privacy_rail}.rs",
        &["NoUnboundOrMutatedReviewApproval", "NoUnverifiedAggregateTrustedAsFinal", "NoSpecOrHidingModeViolation", "NoWitnessOrClearnetLeakAcrossInventory", "NoStatefulKeyReuseOrIncompleteRecoverySpend", "LeanPcsSubmissionEventuallyResolves"]),
];

const CONTAINMENT_SPECS: &[FormalSpecItem] = &[
    spec("GuestBoundaryZ3", "cloak-guest-boundary.yaml (4 Z3 checks)", Z3, "Both apps",
        "guest/image/init · guest/runner/main.go · reference/wrapper/sandbox",
        &["ValidCandidateWithinBoundary", "UnsafeEgressExceedsBoundary", "UnsafeL4ExfilExceedsBoundary", "UnsafeRootExceedsBoundary"]),
    spec("GuestReadOnlyBoundaryZ3", "cloak-guest-readonly-boundary.yaml (2 Z3 filesystem checks)", Z3, "Both apps",
        "reference/wrapper/sandbox · guest/image/init (read_write: [])",
        &["UnsafeWrapperWriteExceedsBoundary", "UnsafePayDiskWriteExceedsBoundary"]),
];

/// Returns the canonical formal verification catalog matching `formal/check.py` and
/// `app/Sources/CloakChat/CloudReceiptBundle.swift`.
pub fn formal_verification_catalog() -> FormalVerificationCatalog {
    FormalVerificationCatalog {
        tla_model_count: STATE_MACHINE_SPECS.len(),
        tla_config_count: 89,
        z3_evaluated_count: 6,
        z3_unsupported_count: 0,
        z3_summary_note: "6 OpenShell Z3 checks pass in repo CI with zero unsupported outcomes: 4 against cloak-guest-boundary.yaml (valid candidate + network/L4/root rejections) and 2 read-only filesystem write-denial checks against cloak-guest-readonly-boundary.yaml (/opt/cloak/wrapper and /var/lib/cloak-pay). Writable /workspace + /tmp isolation with symlink canonicalization is modeled in GuestFilesystemIsolation.tla.",
        scope_disclaimer: "These Everystate TLA+ and OpenShell Z3 specs are verified in the repository's formal/ suite at build/review time, not executed inside the installed app at runtime. Bounded checks verify stated invariants inside each spec's model bounds; they do not prove the Swift/Rust/Linux code bug-free or replace a security audit.",
        state_machines: STATE_MACHINE_SPECS.to_vec(),
        containment_policies: CONTAINMENT_SPECS.to_vec(),
    }
}

/// Honest single-line Regents Account summary for Trust & Proofs and `cloak trust status`.
pub fn regents_account_trust_line(status: &crate::RegentsAccountStatusDto) -> String {
    if !status.connected {
        "Not linked (Cloak needs no Regents account)".to_string()
    } else if status.suspended_by_profile {
        "Regents account linked (paused outside All modes) — Disconnect".to_string()
    } else {
        "Regents account linked (All modes only) — Disconnect".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_build() -> BuildPosture {
        BuildPosture {
            apple_cd_hash: Some("e8d1d885569167f2fcd6e93217f4d66f3e9cf35d".into()),
            apple_team_id: Some("367G3Z7G3J".into()),
            binary_sha256: Some("6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed".into()),
            pq_key_fingerprint: None,
            release: "0.6.13".into(),
            security_profile: "Cloud allowed".into(),
        }
    }

    fn sample_entry_with_usage() -> ReceiptEntry {
        ReceiptEntry {
            degraded_notice: None,
            destination: "Venice AI · llama-3.3-70b".into(),
            model_name: "llama-3.3-70b".into(),
            near_signature: None,
            outgoing_text_sha256: sha256_hex(b"Summarize [PERSON 1]'s draft"),
            prior_turn_count: 1,
            provider_name: "Venice AI".into(),
            receipt_id: ReceiptId::parse("11111111-2222-4333-8444-55555555aaaa").unwrap(),
            replaced_kinds: vec!["PERSON".into()],
            replacement_count: 1,
            restored_placeholder_count: 1,
            rewritten_locally: true,
            sent_at: ReceiptTime::parse("2026-12-06T15:30:00Z").unwrap(),
            spending_detail: "0.0125 DIEM · Venice account".into(),
            spending_method: "Venice API key".into(),
            transport: "Tor · Venice AI".into(),
            usage: Some(UsageSummary {
                compute_value_micro_usd: Some(12_500),
                cost_source: "reported".into(),
                diem_credits_micro_usd: Some(12_500),
                eth_spent_gwei: None,
                funding_kind: "account_credit".into(),
                note: "Reported by Venice API key.".into(),
                rail_label: Some("Venice account — DIEM / credits".into()),
                status: "settled".into(),
                usd_credits_micro_usd: Some(250),
            }),
        }
    }

    fn build_at(entries: Vec<ReceiptEntry>, ts: &str) -> ReceiptBundle {
        ReceiptBundle::build(entries, sample_build(), None, ReceiptTime::parse(ts).unwrap().as_datetime()).unwrap()
    }

    #[test]
    fn mac_0613_bundle_with_usage_verifies_intact_and_detects_usage_tampering() {
        let mut zkapi = sample_entry_with_usage();
        zkapi.destination = "Anon Inference · deepseek-v3".into();
        zkapi.model_name = "deepseek-v3".into();
        zkapi.outgoing_text_sha256 = sha256_hex(b"hello");
        zkapi.prior_turn_count = 0;
        zkapi.provider_name = "Anon Inference".into();
        zkapi.receipt_id = ReceiptId::parse("22222222-2222-4333-8444-55555555bbbb").unwrap();
        zkapi.replaced_kinds = vec![];
        zkapi.replacement_count = 0;
        zkapi.restored_placeholder_count = 0;
        zkapi.sent_at = ReceiptTime::parse("2026-12-06T15:25:00Z").unwrap();
        zkapi.spending_detail = "0.00012 ETH".into();
        zkapi.spending_method = "zkAPI deposit".into();
        zkapi.transport = "Tor · Sealed VM".into();
        zkapi.usage = Some(UsageSummary {
            compute_value_micro_usd: None,
            cost_source: "unknown".into(),
            diem_credits_micro_usd: None,
            eth_spent_gwei: Some(120_000),
            funding_kind: "wallet_payment".into(),
            note: "Observed ETH deducted from zkAPI deposit.".into(),
            rail_label: Some("Ethereum ETH deposit (zkAPI)".into()),
            status: "unresolved".into(),
            usd_credits_micro_usd: None,
        });

        let bundle = build_at(vec![zkapi, sample_entry_with_usage()], "2026-12-06T15:35:00Z");
        let pretty_bytes = bundle.to_mac_pretty_json().unwrap();
        let pretty_text = String::from_utf8(pretty_bytes.clone()).unwrap();

        let keys = [
            "\"transport\" : ", "\"usage\" : {", "\"computeValueMicroUSD\"", "\"costSource\"",
            "\"diemCreditsMicroUSD\"", "\"fundingKind\"", "\"note\"", "\"railLabel\"",
            "\"status\"", "\"usdCreditsMicroUSD\"",
        ];
        let positions: Vec<usize> = keys.iter().map(|k| pretty_text.find(k).unwrap()).collect();
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "keys must stay in .sortedKeys order");

        assert_eq!(
            verify_receipt_bundle_bytes(&pretty_bytes),
            ReceiptBundleCheck::Intact {
                entry_count: 2,
                release: "0.6.13".into(),
                security_profile: "Cloud allowed".into(),
                bundle_sha256: bundle.bundle_sha256.clone(),
                verified_near_signatures: 0,
                tee_attested_model: None,
                usage_totals: ReceiptUsageTotals {
                    usage_entry_count: 2,
                    total_diem_micro_usd: 12_500,
                    total_usd_credits_micro_usd: 250,
                    total_compute_value_micro_usd: 12_500,
                    total_eth_spent_gwei: 120_000,
                    unresolved_usage_count: 1,
                },
            }
        );

        for (from, to) in [
            ("\"diemCreditsMicroUSD\" : 12500", "\"diemCreditsMicroUSD\" : 12501"),
            ("\"usdCreditsMicroUSD\" : 250", "\"usdCreditsMicroUSD\" : 251"),
            ("\"computeValueMicroUSD\" : 12500", "\"computeValueMicroUSD\" : 0"),
            ("\"ethSpentGwei\" : 120000", "\"ethSpentGwei\" : 120001"),
            ("\"fundingKind\" : \"account_credit\"", "\"fundingKind\" : \"wallet_payment\""),
            ("\"costSource\" : \"reported\"", "\"costSource\" : \"estimated\""),
            ("\"status\" : \"settled\"", "\"status\" : \"estimated\""),
            ("\"railLabel\" : \"Venice account — DIEM / credits\"", "\"railLabel\" : \"Other\""),
            ("\"note\" : \"Reported by Venice API key.\"", "\"note\" : \"Tampered.\""),
        ] {
            assert!(pretty_text.contains(from), "missing test needle {from}");
            assert_eq!(
                verify_receipt_bundle_bytes(pretty_text.replace(from, to).as_bytes()),
                ReceiptBundleCheck::Altered,
                "tampering {from} must fail verification"
            );
        }
    }

    #[test]
    fn legacy_mac_v1_bundle_without_usage_still_verifies_intact() {
        let mut entry = sample_entry_with_usage();
        entry.usage = None;
        let pretty = build_at(vec![entry], "2026-12-05T23:48:14Z").to_mac_pretty_json().unwrap();
        assert!(!String::from_utf8_lossy(&pretty).contains("\"usage\""));
        assert!(matches!(
            verify_receipt_bundle_bytes(&pretty),
            ReceiptBundleCheck::Intact { entry_count: 1, usage_totals: ReceiptUsageTotals { usage_entry_count: 0, .. }, .. }
        ));
    }

    #[test]
    fn hostile_and_unsupported_inputs_never_panic() {
        assert_eq!(verify_receipt_bundle_bytes(b""), ReceiptBundleCheck::Unreadable);
        assert_eq!(verify_receipt_bundle_bytes(b"null"), ReceiptBundleCheck::Unreadable);

        let text = String::from_utf8(build_at(vec![sample_entry_with_usage()], "2026-12-06T15:35:00Z").to_mac_pretty_json().unwrap()).unwrap();
        assert_eq!(
            verify_receipt_bundle_bytes(text.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : 2").as_bytes()),
            ReceiptBundleCheck::Unsupported { schema_version: 2 }
        );
        let deep = "[".repeat(10_000) + &"]".repeat(10_000);
        let hostile = text.replace("\"usage\" : {", &format!("\"usage\" : {deep}, \"x\" : {{"));
        assert_eq!(verify_receipt_bundle_bytes(hostile.as_bytes()), ReceiptBundleCheck::Unreadable);
    }

    #[test]
    fn formal_verification_catalog_matches_repo_suite() {
        let c = formal_verification_catalog();
        assert_eq!((c.tla_model_count, c.state_machines.len(), c.tla_config_count, c.z3_evaluated_count, c.z3_unsupported_count, c.containment_policies.len()), (19, 19, 89, 6, 0, 2));
        for expected in [
            "GuestFilesystemIsolation", "ShieldedWalletHardwareCustody", "PrivacyPoolsV2Lifecycle",
            "RegentsAccountLink", "PqFramesAccountLifecycle", "ShieldedWalletLeanPcs",
        ] {
            assert!(c.state_machines.iter().any(|i| i.id == expected), "missing expected formal spec {expected}");
        }
    }

    #[test]
    fn regents_account_trust_line_is_honest_for_every_state() {
        let dto = |connected, suspended, allowed, notice: Option<&str>| crate::RegentsAccountStatusDto {
            connected,
            suspended_by_profile: suspended,
            allowed_in_current_profile: allowed,
            profile_notice: notice.map(str::to_string),
            device_id: connected.then(|| "dev_1".into()),
            account: None,
            session_expires_at_unix: connected.then_some(1_800_000_000),
        };
        assert_eq!(regents_account_trust_line(&dto(false, false, true, None)), "Not linked (Cloak needs no Regents account)");
        assert_eq!(regents_account_trust_line(&dto(true, false, true, None)), "Regents account linked (All modes only) — Disconnect");
        assert!(regents_account_trust_line(&dto(true, true, false, Some("paused"))).contains("paused outside All modes"));
    }
}
