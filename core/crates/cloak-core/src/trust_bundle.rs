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
    "Redacted observation audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted. Signed receipts prove record integrity, not upstream non-retention or absence of disclosure.";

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
    pub fn new(at: DateTime<Utc>) -> Self { Self(at.trunc_subsecs(0)) }
    pub fn parse(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        let shaped = b.len() == 20 && b.iter().enumerate().all(|(i, &c)| match i { 4 | 7 => c == b'-', 10 => c == b'T', 13 | 16 => c == b':', 19 => c == b'Z', _ => c.is_ascii_digit() });
        shaped.then(|| NaiveDateTime::parse_from_str(&text[..19], "%Y-%m-%dT%H:%M:%S").ok().map(|at| Self(at.and_utc()))).flatten()
    }
    pub fn as_datetime(self) -> DateTime<Utc> { self.0 }
}
impl Serialize for ReceiptTime { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.collect_str(&self.0.format("%Y-%m-%dT%H:%M:%SZ")) } }
impl<'de> Deserialize<'de> for ReceiptTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { Self::parse(&String::deserialize(d)?).ok_or_else(|| serde::de::Error::custom("not a receipt time")) }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptId(Uuid);
impl ReceiptId {
    pub fn new(id: Uuid) -> Self { Self(id) }
    pub fn parse(text: &str) -> Option<Self> { (text.len() == 36).then(|| Uuid::try_parse(text).ok().map(Self)).flatten() }
    pub fn as_uuid(self) -> Uuid { self.0 }
}
impl Serialize for ReceiptId { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.0.hyphenated().encode_upper(&mut Uuid::encode_buffer())) } }
impl<'de> Deserialize<'de> for ReceiptId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { Self::parse(&String::deserialize(d)?).ok_or_else(|| serde::de::Error::custom("not a receipt number")) }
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

/// `CloudReceiptBundle.PhalaSummary` in exact ASCII `.sortedKeys` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhalaSummary {
    pub app_id: String,
    pub compose_sha256: String,
    pub key_id: String,
    pub keyset_digest: String,
    pub passed_at: ReceiptTime,
    pub receipt_id: String,
    pub repo_commit: String,
    pub repo_url: String,
    pub request_sha256: String,
    pub response_sha256: String,
    pub served_at: ReceiptTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_key_exchange: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_protocol: Option<String>,
    pub upstream_hosts: Vec<String>,
}

/// Mac `CloudReceiptBundle.ObservationBounds` in exact ASCII `.sortedKeys` byte order so
/// canonical SHA-256 digests match Swift `JSONEncoder([.sortedKeys, .withoutEscapingSlashes])` byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationBoundsSummary {
    pub confined_execution: bool,
    pub coverage_caveat: String,
    pub observed_interfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_reported_model: Option<String>,
    pub requested_model: String,
    pub retention_caveat: String,
    pub scrubbing_detector_version: String,
    pub scrubbing_limitations_note: String,
    pub usage_provenance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_execution_scope: Option<String>,
}

/// `CloudReceiptBundle.Entry` in exact `.sortedKeys` field order (including optional `observationBounds`, `phala`, & `usage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_notice: Option<String>,
    pub destination: String,
    pub model_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near_signature: Option<SignatureSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_bounds: Option<ObservationBoundsSummary>,
    #[serde(rename = "outgoingTextSHA256")]
    pub outgoing_text_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phala: Option<PhalaSummary>,
    pub prior_turn_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_evidence_note: Option<String>,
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

fn canonical_digest(build: &BuildPosture, entries: &[ReceiptEntry], exported_at: ReceiptTime, schema_version: i64, tee_attestation: Option<&AttestationSummary>) -> serde_json::Result<String> {
    Ok(sha256_hex(&serde_json::to_vec(&CanonicalPayload { build, entries, exported_at, schema_version, tee_attestation })?))
}

impl ReceiptBundle {
    /// Builds a `ReceiptBundle`, sorting entries newest-first and computing its unkeyed `bundleSHA256` integrity digest.
    pub fn build(mut entries: Vec<ReceiptEntry>, build: BuildPosture, tee_attestation: Option<AttestationSummary>, exported_at: DateTime<Utc>) -> serde_json::Result<Self> {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.sent_at));
        let exported_at = ReceiptTime::new(exported_at);
        let bundle_sha256 = canonical_digest(&build, &entries, exported_at, RECEIPT_SCHEMA_VERSION, tee_attestation.as_ref())?;
        Ok(Self { build, bundle_sha256, entries, exported_at, redaction_policy: REDACTION_POLICY.into(), schema_version: RECEIPT_SCHEMA_VERSION, tee_attestation })
    }
    pub fn recompute_digest(&self) -> serde_json::Result<String> { canonical_digest(&self.build, &self.entries, self.exported_at, self.schema_version, self.tee_attestation.as_ref()) }
    pub fn usage_totals(&self) -> ReceiptUsageTotals {
        let mut t = ReceiptUsageTotals::default();
        for u in self.entries.iter().filter_map(|e| e.usage.as_ref()) {
            t.usage_entry_count += 1;
            t.total_diem_micro_usd = t.total_diem_micro_usd.saturating_add(u.diem_credits_micro_usd.unwrap_or(0));
            t.total_usd_credits_micro_usd = t.total_usd_credits_micro_usd.saturating_add(u.usd_credits_micro_usd.unwrap_or(0));
            t.total_compute_value_micro_usd = t.total_compute_value_micro_usd.saturating_add(u.compute_value_micro_usd.unwrap_or(0));
            t.total_eth_spent_gwei = t.total_eth_spent_gwei.saturating_add(u.eth_spent_gwei.unwrap_or(0));
            if u.status == "unresolved" || u.cost_source == "unknown" { t.unresolved_usage_count += 1; }
        }
        t
    }
    pub fn to_mac_pretty_json(&self) -> serde_json::Result<Vec<u8>> { mac_pretty_json(self) }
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
    pub fn is_intact(&self) -> bool { matches!(self, Self::Intact { .. }) }
    /// Always `false`: `CloudReceiptBundle` v1 uses an unkeyed SHA-256 integrity digest, not a cryptographic signature (CRS-12).
    pub const fn is_cryptographically_signed(&self) -> bool { false }
    pub const fn honesty_summary(&self) -> &'static str {
        match self {
            Self::Intact { .. } => "SHA-256 integrity digest matches (unkeyed — detects accidental edits, NOT cryptographically signed against deliberate forgery).",
            Self::Altered => "SHA-256 integrity digest mismatch — file was modified after export.",
            Self::Unsupported { .. } => "Unsupported receipt bundle schema version.",
            Self::Unreadable => "Unreadable receipt bundle JSON.",
            Self::TooLarge => "Receipt bundle exceeds the 25 MiB safety cap.",
        }
    }
}

/// Pinned Tauri release-updater Minisign Ed25519 public key (`windows/src-tauri/tauri.conf.json`).
pub const PINNED_TAURI_UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDY4QUUzNjk0RjE5RDY1Q0YKUldUUFpaM3hsRGF1YUE5SGFEUFdQMDRMcEt3VGtkTzJaZTNGWkVaQXJEL0FIazFMWFRkZFdTNGUK";

fn blake2b_512(data: &[u8]) -> [u8; 64] {
    const IV: [u64; 8] = [0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179];
    const S: [[u8; 16]; 10] = [
        [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15],[14,10,4,8,9,15,13,6,1,12,0,2,11,7,5,3],
        [11,8,12,0,5,2,15,13,10,14,3,6,7,1,9,4],[7,9,3,1,13,12,11,14,2,6,5,10,4,0,15,8],
        [9,0,5,7,2,4,10,15,14,1,11,12,6,8,3,13],[2,12,6,10,0,11,8,3,4,13,7,5,15,14,1,9],
        [12,5,1,15,14,13,4,10,0,7,6,3,9,2,8,11],[13,11,7,14,12,1,3,9,5,0,15,4,8,6,2,10],
        [6,15,14,9,11,3,0,8,12,2,13,7,1,4,10,5],[10,2,8,4,7,6,1,5,15,11,9,14,3,12,13,0],
    ];
    let mut h = IV;
    h[0] ^= 0x0101_0040;
    let compress = |h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool| {
        let mut m = [0u64; 16];
        for i in 0..16 { m[i] = u64::from_le_bytes(block[i * 8..i * 8 + 8].try_into().unwrap()); }
        let mut v = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], IV[0], IV[1], IV[2], IV[3], IV[4] ^ (t as u64), IV[5] ^ ((t >> 64) as u64), if last { !IV[6] } else { IV[6] }, IV[7]];
        for r in 0..12 {
            let s = &S[r % 10];
            for &(a, b, c, d, si, sj) in &[(0,4,8,12,0,1),(1,5,9,13,2,3),(2,6,10,14,4,5),(3,7,11,15,6,7),(0,5,10,15,8,9),(1,6,11,12,10,11),(2,7,8,13,12,13),(3,4,9,14,14,15)] {
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[s[si] as usize]); v[d] = (v[d] ^ v[a]).rotate_right(32);
                v[c] = v[c].wrapping_add(v[d]); v[b] = (v[b] ^ v[c]).rotate_right(24);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[s[sj] as usize]); v[d] = (v[d] ^ v[a]).rotate_right(16);
                v[c] = v[c].wrapping_add(v[d]); v[b] = (v[b] ^ v[c]).rotate_right(63);
            }
        }
        for i in 0..8 { h[i] ^= v[i] ^ v[i + 8]; }
    };
    let mut off = 0usize;
    while data.len().saturating_sub(off) > 128 {
        compress(&mut h, data[off..off + 128].try_into().unwrap(), (off + 128) as u128, false);
        off += 128;
    }
    let mut last_block = [0u8; 128];
    let rem = data.len() - off;
    last_block[..rem].copy_from_slice(&data[off..]);
    compress(&mut h, &last_block, data.len() as u128, true);
    let mut out = [0u8; 64];
    for i in 0..8 { out[i * 8..i * 8 + 8].copy_from_slice(&h[i].to_le_bytes()); }
    out
}

/// Encodes `bytes` as standard padded Base64.
pub fn encode_standard_base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decodes standard padded Base64 after stripping ASCII whitespace, rejecting empty input.
pub fn decode_standard_base64(raw: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let clean: Vec<u8> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Err("Empty base64 input.".into());
    }
    base64::engine::general_purpose::STANDARD
        .decode(clean)
        .map_err(|e| format!("Invalid base64 input: {e}"))
}

fn decode_minisign_text(raw: &str) -> Result<Vec<String>, String> {
    use base64::Engine as _;
    let t = raw.trim();
    let decoded = if t.contains('\n') { t.to_string() } else {
        base64::engine::general_purpose::STANDARD.decode(t).ok()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|s| s.contains('\n') || s.starts_with("untrusted comment:"))
            .unwrap_or_else(|| t.to_string())
    };
    Ok(decoded.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// Cryptographically verifies a Minisign Ed25519 signature (`"Ed"` pure or `"ED"` BLAKE2b-512 prehashed)
/// over `data` against `pubkey_b64` (Tauri updater format or raw Minisign public key) (CRS-11).
pub fn verify_minisign_signature(pubkey_b64: &str, sig_b64: &str, data: &[u8]) -> Result<(), String> {
    let _ = verify_minisign_inner(pubkey_b64, sig_b64, data)?;
    Ok(())
}

/// Verifies a full 4-line Minisign signature and returns its cryptographically verified `trusted comment:`.
pub fn verify_minisign_signature_with_trusted_comment(
    pubkey_b64: &str,
    sig_b64: &str,
    data: &[u8],
) -> Result<String, String> {
    verify_minisign_inner(pubkey_b64, sig_b64, data)?
        .ok_or_else(|| "minisign signature is missing a verified trusted comment".to_string())
}

fn verify_minisign_inner(pubkey_b64: &str, sig_b64: &str, data: &[u8]) -> Result<Option<String>, String> {
    use base64::Engine as _;
    let b64 = |s: &str, lbl: &str| base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|e| format!("invalid {lbl} base64: {e}"));
    let pk_lines = decode_minisign_text(pubkey_b64)?;
    let pk_b64 = if pk_lines.len() >= 2 && pk_lines[0].starts_with("untrusted comment:") { &pk_lines[1] } else { pk_lines.first().ok_or("empty minisign pubkey")? };
    let pk = b64(pk_b64, "minisign pubkey")?;
    if pk.len() != 42 || &pk[..2] != b"Ed" { return Err("malformed minisign Ed25519 public key".into()); }
    let (key_id, pub_bytes) = (&pk[2..10], &pk[10..42]);
    let sig_lines = decode_minisign_text(sig_b64)?;
    let sig_b64_line = if sig_lines.len() >= 2 && sig_lines[0].starts_with("untrusted comment:") { &sig_lines[1] } else { sig_lines.first().ok_or("empty minisign signature")? };
    let sig = b64(sig_b64_line, "minisign signature")?;
    if sig.len() != 74 { return Err("malformed minisign signature length".into()); }
    if &sig[2..10] != key_id { return Err("minisign signature key ID does not match pinned release key".into()); }
    let verifier = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, pub_bytes);
    match &sig[..2] {
        b"Ed" => verifier.verify(data, &sig[10..74]).map_err(|_| "Ed25519 release signature verification failed".to_string())?,
        b"ED" => {
            let digest = blake2b_512(data);
            verifier.verify(&digest, &sig[10..74]).map_err(|_| "Ed25519 prehashed release signature verification failed".to_string())?;
        }
        _ => return Err("unsupported minisign algorithm".into()),
    }
    if sig_lines.len() >= 4 && let Some(tc) = sig_lines[2].strip_prefix("trusted comment:") {
        let gsig = b64(&sig_lines[3], "minisign global signature")?;
        let trimmed = tc.trim_start();
        let mut msg = Vec::with_capacity(64 + trimmed.len());
        msg.extend_from_slice(&sig[10..74]);
        msg.extend_from_slice(trimmed.as_bytes());
        verifier.verify(&msg, &gsig).map_err(|_| "minisign trusted comment global signature verification failed".to_string())?;
        return Ok(Some(trimmed.to_string()));
    }
    Ok(None)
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
    if !(1..=2).contains(&bundle.schema_version) {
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalSpecItem {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub name: String,
    pub engine: String,
    pub scope: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub config_count: usize,
    #[serde(default)]
    pub evidence_status: String,
    #[serde(default)]
    pub trace_conformance_checked: bool,
    #[serde(default)]
    pub dev_only: bool,
    pub mapped_code: String,
    #[serde(default)]
    pub summary: String,
    pub invariants: Vec<String>,
}

/// Explicit honesty legend separating modeled, checked, and implemented claims.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalStatusLegend {
    #[serde(default)]
    pub modeled: String,
    #[serde(default)]
    pub checked: String,
    #[serde(default)]
    pub implemented: String,
}

/// Reviewed summary of Cloak's design-time Everystate TLA+, OpenShell Z3, and Lean 4 specs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalVerificationCatalog {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub source_manifest: String,
    #[serde(default)]
    pub checker: String,
    pub tla_model_count: usize,
    pub tla_config_count: usize,
    pub z3_evaluated_count: usize,
    pub z3_unsupported_count: usize,
    #[serde(default)]
    pub lean4_theorem_count: usize,
    #[serde(default)]
    pub lean4_toolchain: String,
    #[serde(default)]
    pub trace_conformance_check_count: usize,
    pub z3_summary_note: String,
    pub scope_disclaimer: String,
    #[serde(default)]
    pub status_legend: FormalStatusLegend,
    pub state_machines: Vec<FormalSpecItem>,
    pub containment_policies: Vec<FormalSpecItem>,
    #[serde(default)]
    pub lean4_models: Vec<FormalSpecItem>,
}

const FORMAL_CATALOG_JSON: &str = include_str!("../../../../reference/formal-catalog.json");

/// Returns the canonical formal verification catalog matching `formal/check.py` and
/// `app/Sources/CloakChat/CloudReceiptBundle.swift`.
pub fn formal_verification_catalog() -> FormalVerificationCatalog {
    serde_json::from_str(FORMAL_CATALOG_JSON).expect("valid bundled reference/formal-catalog.json")
}

/// Domain prefix matching `PostQuantumReleaseSignature.domainPrefix` (`ML-DSA-65` FIPS 204).
pub const MLDSA65_RELEASE_DOMAIN_PREFIX: &[u8] = b"regents-cloak-release-mldsa65-v1\n";

/// Pinned FIPS 204 `ML-DSA-65` release signing public key (1,952 bytes, base64-encoded).
pub const PINNED_MLDSA65_RELEASE_PUBKEY: &str = concat!(
    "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"
);

/// Validates a pinned FIPS 204 `ML-DSA-65` public key (1,952 raw bytes) and returns
/// `(public_key_bytes, sha256_fingerprint_hex)`.
pub fn require_pinned_mldsa65_public_key(raw_b64: &str) -> Result<([u8; 1952], String), String> {
    use base64::Engine as _;
    use fips204::traits::SerDes as _;
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() {
        return Err("This build is missing a pinned ML-DSA-65 release signing key.".into());
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| "Pinned ML-DSA-65 release signing key is not valid base64.".to_owned())?;
    let bytes: [u8; 1952] = decoded.try_into().map_err(|v: Vec<u8>| {
        format!(
            "Invalid ML-DSA-65 public key length: expected 1952 bytes, got {}.",
            v.len()
        )
    })?;
    let _ = fips204::ml_dsa_65::PublicKey::try_from_bytes(bytes)
        .map_err(|_| "Pinned ML-DSA-65 release signing key failed FIPS 204 validation.".to_owned())?;
    Ok((bytes, sha256_hex(&bytes)))
}

/// Verifies a base64-encoded FIPS 204 `ML-DSA-65` release signature over
/// `MLDSA65_RELEASE_DOMAIN_PREFIX || payload` (empty context, matching `PostQuantumReleaseSignature`).
pub fn verify_mldsa65_release_signature(
    payload: &[u8],
    signature_b64: &str,
    pubkey_b64: &str,
) -> Result<(), String> {
    use base64::Engine as _;
    use fips204::traits::{SerDes as _, Verifier as _};
    let (pk_bytes, _) = require_pinned_mldsa65_public_key(pubkey_b64)?;
    let sig_decoded = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim())
        .map_err(|_| "ML-DSA-65 release signature is not valid base64.".to_owned())?;
    let sig_bytes: [u8; 3309] = sig_decoded.try_into().map_err(|v: Vec<u8>| {
        format!(
            "Invalid ML-DSA-65 signature length: expected 3309 bytes, got {}.",
            v.len()
        )
    })?;
    let pk = fips204::ml_dsa_65::PublicKey::try_from_bytes(pk_bytes)
        .map_err(|_| "Pinned ML-DSA-65 release signing key failed FIPS 204 validation.".to_owned())?;
    let mut message = Vec::with_capacity(MLDSA65_RELEASE_DOMAIN_PREFIX.len() + payload.len());
    message.extend_from_slice(MLDSA65_RELEASE_DOMAIN_PREFIX);
    message.extend_from_slice(payload);
    if !pk.verify(&message, &sig_bytes, &[]) {
        return Err("ML-DSA-65 signature verification failed against pinned release key.".into());
    }
    Ok(())
}

/// Parses a signed `SHA256SUMS.txt` file into `filename -> lowercase_64_hex_sha256`.
pub fn parse_signed_sha256sums(
    text: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut map = std::collections::BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hex = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let name = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('*')
            .to_owned();
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) || name.is_empty() {
            return Err("Malformed entry in signed SHA256SUMS.txt.".into());
        }
        map.insert(name, hex);
    }
    if map.is_empty() {
        return Err("Signed SHA256SUMS.txt has no entries.".into());
    }
    Ok(map)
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
        BuildPosture { apple_cd_hash: Some("e8d1d885569167f2fcd6e93217f4d66f3e9cf35d".into()), apple_team_id: Some("367G3Z7G3J".into()), binary_sha256: Some("6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed".into()), pq_key_fingerprint: None, release: "0.6.13".into(), security_profile: "Cloud allowed".into() }
    }
    fn sample_entry_with_usage() -> ReceiptEntry {
        ReceiptEntry {
            degraded_notice: None, destination: "Venice AI · llama-3.3-70b".into(), model_name: "llama-3.3-70b".into(),
            near_signature: None, observation_bounds: None, outgoing_text_sha256: sha256_hex(b"Summarize [PERSON 1]'s draft"), phala: None, prior_turn_count: 1,
            provider_evidence_note: None, provider_name: "Venice AI".into(), receipt_id: ReceiptId::parse("11111111-2222-4333-8444-55555555aaaa").unwrap(),
            replaced_kinds: vec!["PERSON".into()], replacement_count: 1, restored_placeholder_count: 1, rewritten_locally: true,
            sent_at: ReceiptTime::parse("2026-12-06T15:30:00Z").unwrap(), spending_detail: "0.0125 DIEM · Venice account".into(),
            spending_method: "Venice API key".into(), transport: "Tor · Venice AI".into(),
            usage: Some(UsageSummary { compute_value_micro_usd: Some(12_500), cost_source: "reported".into(), diem_credits_micro_usd: Some(12_500), eth_spent_gwei: None, funding_kind: "account_credit".into(), note: "Reported by Venice API key.".into(), rail_label: Some("Venice account — DIEM / credits".into()), status: "settled".into(), usd_credits_micro_usd: Some(250) }),
        }
    }
    fn build_at(entries: Vec<ReceiptEntry>, ts: &str) -> ReceiptBundle {
        ReceiptBundle::build(entries, sample_build(), None, ReceiptTime::parse(ts).unwrap().as_datetime()).unwrap()
    }
    #[test]
    fn mac_0613_bundle_with_usage_verifies_intact_and_detects_usage_tampering() {
        let mut zkapi = sample_entry_with_usage();
        zkapi.destination = "Anon Inference · deepseek-v3".into(); zkapi.model_name = "deepseek-v3".into();
        zkapi.outgoing_text_sha256 = sha256_hex(b"hello"); zkapi.prior_turn_count = 0; zkapi.provider_name = "Anon Inference".into();
        zkapi.receipt_id = ReceiptId::parse("22222222-2222-4333-8444-55555555bbbb").unwrap();
        zkapi.replaced_kinds = vec![]; zkapi.replacement_count = 0; zkapi.restored_placeholder_count = 0;
        zkapi.sent_at = ReceiptTime::parse("2026-12-06T15:25:00Z").unwrap(); zkapi.spending_detail = "0.00012 ETH".into();
        zkapi.spending_method = "zkAPI deposit".into(); zkapi.transport = "Tor · Sealed VM".into();
        zkapi.usage = Some(UsageSummary { compute_value_micro_usd: None, cost_source: "unknown".into(), diem_credits_micro_usd: None, eth_spent_gwei: Some(120_000), funding_kind: "wallet_payment".into(), note: "Observed ETH deducted from zkAPI deposit.".into(), rail_label: Some("Ethereum ETH deposit (zkAPI)".into()), status: "unresolved".into(), usd_credits_micro_usd: None });
        let bundle = build_at(vec![zkapi, sample_entry_with_usage()], "2026-12-06T15:35:00Z");
        let pretty_bytes = bundle.to_mac_pretty_json().unwrap();
        let pretty_text = String::from_utf8(pretty_bytes.clone()).unwrap();
        let keys = ["\"transport\" : ", "\"usage\" : {", "\"computeValueMicroUSD\"", "\"costSource\"", "\"diemCreditsMicroUSD\"", "\"fundingKind\"", "\"note\"", "\"railLabel\"", "\"status\"", "\"usdCreditsMicroUSD\""];
        let pos: Vec<usize> = keys.iter().map(|k| pretty_text.find(k).unwrap()).collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]), "keys must stay in .sortedKeys order");
        assert_eq!(verify_receipt_bundle_bytes(&pretty_bytes), ReceiptBundleCheck::Intact {
            entry_count: 2, release: "0.6.13".into(), security_profile: "Cloud allowed".into(), bundle_sha256: bundle.bundle_sha256.clone(),
            verified_near_signatures: 0, tee_attested_model: None,
            usage_totals: ReceiptUsageTotals { usage_entry_count: 2, total_diem_micro_usd: 12_500, total_usd_credits_micro_usd: 250, total_compute_value_micro_usd: 12_500, total_eth_spent_gwei: 120_000, unresolved_usage_count: 1 },
        });
        for (from, to) in [
            ("\"diemCreditsMicroUSD\" : 12500", "\"diemCreditsMicroUSD\" : 12501"), ("\"usdCreditsMicroUSD\" : 250", "\"usdCreditsMicroUSD\" : 251"),
            ("\"computeValueMicroUSD\" : 12500", "\"computeValueMicroUSD\" : 0"), ("\"ethSpentGwei\" : 120000", "\"ethSpentGwei\" : 120001"),
            ("\"fundingKind\" : \"account_credit\"", "\"fundingKind\" : \"wallet_payment\""), ("\"costSource\" : \"reported\"", "\"costSource\" : \"estimated\""),
            ("\"status\" : \"settled\"", "\"status\" : \"estimated\""), ("\"railLabel\" : \"Venice account — DIEM / credits\"", "\"railLabel\" : \"Other\""),
            ("\"note\" : \"Reported by Venice API key.\"", "\"note\" : \"Tampered.\""),
        ] {
            assert!(pretty_text.contains(from) && verify_receipt_bundle_bytes(pretty_text.replace(from, to).as_bytes()) == ReceiptBundleCheck::Altered);
        }
    }
    #[test]
    fn observation_bounds_preserve_sorted_keys_and_detect_tampering() {
        let mut entry = sample_entry_with_usage();
        entry.observation_bounds = Some(ObservationBoundsSummary {
            confined_execution: false,
            coverage_caveat: "Covers only interfaces routed through Cloak.".into(),
            observed_interfaces: vec!["cloak-chat".into()],
            provider_reported_model: None,
            requested_model: "llama-3.3-70b".into(),
            retention_caveat: "Client flags do not prove upstream non-retention.".into(),
            scrubbing_detector_version: "privacy-shield-v2".into(),
            scrubbing_limitations_note: "No detected secret does not prove zero disclosure.".into(),
            usage_provenance: "providerReported".into(),
            verified_execution_scope: None,
        });
        let bundle = build_at(vec![entry], "2026-12-14T00:00:00Z");
        let pretty = bundle.to_mac_pretty_json().unwrap();
        let text = String::from_utf8(pretty.clone()).unwrap();
        let keys = [
            "\"observationBounds\" : {", "\"confinedExecution\"", "\"coverageCaveat\"",
            "\"observedInterfaces\"", "\"requestedModel\"", "\"retentionCaveat\"",
            "\"scrubbingDetectorVersion\"", "\"scrubbingLimitationsNote\"", "\"usageProvenance\"",
            "\"outgoingTextSHA256\"",
        ];
        let pos: Vec<usize> = keys.iter().map(|k| text.find(k).unwrap()).collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]), "observationBounds keys must stay in ASCII .sortedKeys order");
        assert!(verify_receipt_bundle_bytes(&pretty).is_intact());
        let tampered = text.replace("\"confinedExecution\" : false", "\"confinedExecution\" : true");
        assert_eq!(verify_receipt_bundle_bytes(tampered.as_bytes()), ReceiptBundleCheck::Altered);
    }
    #[test]
    fn legacy_mac_v1_bundle_hostile_inputs_catalog_and_minisign_verify() {
        let mut entry = sample_entry_with_usage();
        entry.usage = None;
        let pretty = build_at(vec![entry], "2026-12-05T23:48:14Z").to_mac_pretty_json().unwrap();
        assert!(!String::from_utf8_lossy(&pretty).contains("\"usage\""));
        assert!(matches!(verify_receipt_bundle_bytes(&pretty), ReceiptBundleCheck::Intact { entry_count: 1, usage_totals: ReceiptUsageTotals { usage_entry_count: 0, .. }, .. }));
        assert_eq!((verify_receipt_bundle_bytes(b""), verify_receipt_bundle_bytes(b"null")), (ReceiptBundleCheck::Unreadable, ReceiptBundleCheck::Unreadable));
        let text = String::from_utf8(build_at(vec![sample_entry_with_usage()], "2026-12-06T15:35:00Z").to_mac_pretty_json().unwrap()).unwrap();
        assert_eq!(verify_receipt_bundle_bytes(text.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : 3").as_bytes()), ReceiptBundleCheck::Unsupported { schema_version: 3 });
        let deep = "[".repeat(10_000) + &"]".repeat(10_000);
        assert_eq!(verify_receipt_bundle_bytes(text.replace("\"usage\" : {", &format!("\"usage\" : {deep}, \"x\" : {{")).as_bytes()), ReceiptBundleCheck::Unreadable);
        let c = formal_verification_catalog();
        assert_eq!(
            (
                c.tla_model_count,
                c.state_machines.len(),
                c.tla_config_count,
                c.z3_evaluated_count,
                c.z3_unsupported_count,
                c.containment_policies.len(),
                c.lean4_theorem_count,
                c.lean4_models.len(),
            ),
            (50, 50, 233, 6, 0, 2, 21, 3)
        );
        assert_eq!(
            c.state_machines.iter().map(|s| s.config_count).sum::<usize>(),
            c.tla_config_count
        );
        assert!(!c.status_legend.modeled.is_empty() && !c.status_legend.checked.is_empty() && !c.status_legend.implemented.is_empty());
        for expected in ["GuestFilesystemIsolation", "ShieldedWalletHardwareCustody", "PrivacyPoolsV2Lifecycle", "RegentsAccountLink", "PqFramesAccountLifecycle", "ShieldedWalletLeanPcs", "AgentHomeAuthority", "PoidhReadAndIsolation"] {
            assert!(c.state_machines.iter().any(|i| i.id == expected));
        }
        let dto = |connected, suspended, allowed, notice: Option<&str>| crate::RegentsAccountStatusDto { connected, suspended_by_profile: suspended, allowed_in_current_profile: allowed, profile_notice: notice.map(str::to_string), device_id: connected.then(|| "dev_1".into()), account: None, session_expires_at_unix: connected.then_some(1_800_000_000) };
        assert_eq!(regents_account_trust_line(&dto(false, false, true, None)), "Not linked (Cloak needs no Regents account)");
        assert_eq!(regents_account_trust_line(&dto(true, false, true, None)), "Regents account linked (All modes only) — Disconnect");
        assert!(regents_account_trust_line(&dto(true, true, false, Some("paused"))).contains("paused outside All modes"));
        assert_eq!(hex::encode(&blake2b_512(b"abc")[..8]), "ba80a53f981c4d0d");
        assert!(verify_minisign_signature(PINNED_TAURI_UPDATER_PUBKEY, "bad", b"x").is_err());
        use base64::Engine as _;
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let (kp, kid, msg) = (Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap(), [1u8, 2, 3, 4, 5, 6, 7, 8], b"cloak-release-installer-bytes");
        let pk_raw = [b"Ed".as_slice(), &kid, kp.public_key().as_ref()].concat();
        let pk_tauri = base64::engine::general_purpose::STANDARD.encode(format!("untrusted comment: test\n{}\n", base64::engine::general_purpose::STANDARD.encode(&pk_raw)));
        for (alg, payload) in [(b"Ed", msg.as_slice()), (b"ED", blake2b_512(msg).as_slice())] {
            let s_raw = [alg.as_slice(), &kid, kp.sign(payload).as_ref()].concat();
            let s_b64 = base64::engine::general_purpose::STANDARD.encode(format!("untrusted comment: sig\n{}\n", base64::engine::general_purpose::STANDARD.encode(&s_raw)));
            assert!(verify_minisign_signature(&pk_tauri, &s_b64, msg).is_ok() && verify_minisign_signature(&pk_tauri, &s_b64, b"tampered").is_err());
        }
        assert!(!ReceiptBundleCheck::Altered.is_cryptographically_signed());
    }
}
