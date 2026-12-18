//! Visa Trusted Agent Protocol (TAP) key vault, enrolment, and RFC 9421 HTTP message signing
//! for Taskmarket Tempo bounties (`verifiedBy: ["tap:identity:verified"]`).
//!
//! Uses `ring` ECDSA P-256 (`ECDSA_P256_SHA256_FIXED_SIGNING`) to produce exact 64-byte raw
//! `r || s` signatures required by RFC 9421 Section 3.3.4 (`alg="ecdsa-p256-sha256"`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use chrono::Utc;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use super::{
    CallerAuth, DirectApiAdapter, PaymentSigner, TASKMARKET_TEMPO_CHAIN_ID,
    TASKMARKET_TEMPO_TEST_CHAIN_ID, TaskmarketController, TaskmarketError,
    canonical_read_auth_message, j_str, j_u64, validate_taskmarket_path_id,
};
use crate::storage;
use crate::taskmarket_tempo::with_taskmarket_lock;

pub const TAP_ALGORITHM: &str = "ecdsa-p256-sha256";
pub const TAP_SIGNATURE_TAG: &str = "agent-browser-auth";
const TAP_KEYS_SEAL_FILE: &str = "tap-keys.seal";
const TAP_KEYS_SEAL_AAD: &[u8] = b"cloak-taskmarket-tap-keys-v1";
const MAX_TAP_VAULT_BYTES: u64 = 1024 * 1024;
const TAP_ENROL_EXPIRY_SECS: u64 = 300;
pub const TAP_SIG_LIFETIME_SECS: u64 = 300;

const P256_SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const P256_PKCS8_SCALAR_ONLY_PREFIX: [u8; 35] = [
    0x30, 0x41, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01,
    0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x27, 0x30, 0x25, 0x02, 0x01,
    0x01, 0x04, 0x20,
];
const P256_PKCS8_FULL_PREFIX: [u8; 29] = [
    0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02,
    0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x79,
];

pub fn is_tap_supported_chain(chain_id: u64) -> bool {
    matches!(
        chain_id,
        TASKMARKET_TEMPO_CHAIN_ID | TASKMARKET_TEMPO_TEST_CHAIN_ID
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TapReusableCard {
    pub brand: Option<String>,
    pub last4: Option<String>,
    pub exp_month: Option<u32>,
    pub exp_year: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TapEnrolmentSession {
    pub session_id: String,
    pub verification_url: String,
    pub expires_at: u64,
    pub chain_id: u64,
    pub status: String,
    #[serde(default)]
    pub reusable_card: Option<TapReusableCard>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TapKeyRecord {
    wallet_address: String,
    chain_id: u64,
    pkcs8_der_b64: String,
    public_key_pem: String,
    public_key_spki_b64url: String,
    #[serde(default)]
    key_id: Option<String>,
    #[serde(default = "default_tap_alg")]
    algorithm: String,
    #[serde(default)]
    signature_agent: Option<String>,
    #[serde(default)]
    verified: bool,
    #[serde(default)]
    pending_session: Option<TapEnrolmentSession>,
    updated_at: String,
}

impl std::fmt::Debug for TapKeyRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapKeyRecord")
            .field("wallet_address", &self.wallet_address)
            .field("chain_id", &self.chain_id)
            .field("pkcs8_der_b64", &"<redacted>")
            .field("key_id", &self.key_id)
            .field("verified", &self.verified)
            .finish()
    }
}

impl Drop for TapKeyRecord {
    fn drop(&mut self) {
        self.pkcs8_der_b64.zeroize();
    }
}

fn default_tap_alg() -> String {
    TAP_ALGORITHM.to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TapKeyVaultFile {
    #[serde(default)]
    records: BTreeMap<String, TapKeyRecord>,
}

/// Runtime TAP signing key material attached to `DirectApiAdapter` for automatic RFC 9421
/// signing on TAP-gated worker actions. Private DER bytes are zeroized on drop.
#[derive(Clone)]
pub struct TapSigningMaterial {
    pub key_id: String,
    pub signature_agent: Option<String>,
    pkcs8_der: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for TapSigningMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapSigningMaterial")
            .field("key_id", &self.key_id)
            .field("signature_agent", &self.signature_agent)
            .field("pkcs8_der", &"<redacted>")
            .finish()
    }
}

/// Public TAP status summary returned to macOS/Windows/Linux UIs and MCP tools.
/// Never contains private key material.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TapStatusSummary {
    pub chain_id: u64,
    pub tap_supported_on_chain: bool,
    pub wallet_address: Option<String>,
    pub has_local_key: bool,
    pub key_id: Option<String>,
    pub algorithm: String,
    pub signature_agent: Option<String>,
    pub local_key_verified: bool,
    pub wallet_verified_on_chain: Option<bool>,
    pub wallet_verification_state: Option<String>,
    pub wallet_verification_source: Option<String>,
    pub key_resolves: Option<bool>,
    pub key_matches_local: Option<bool>,
    pub reverification_required: bool,
    pub ready_to_sign: bool,
    pub pending_session: Option<TapEnrolmentSession>,
    pub public_key_fingerprint: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TapHttpSignInput<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub content_type: &'a str,
    pub body: &'a [u8],
    pub idempotency_key: Option<&'a str>,
    pub authorization: Option<&'a str>,
    pub created: u64,
    pub expires: u64,
    pub nonce_b64url: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapSignedHeaders {
    pub content_digest: String,
    pub signature_agent: Option<String>,
    pub signature_input: String,
    pub signature: String,
}

fn tap_vault_key(chain_id: u64, wallet_address: &str) -> String {
    format!("{chain_id}:{}", wallet_address.trim().to_ascii_lowercase())
}

fn new_tap_record(
    wallet: &str,
    chain_id: u64,
    pkcs8_der: &[u8],
    public_key_pem: String,
    public_key_spki_b64url: String,
    key_id: Option<String>,
    signature_agent: Option<String>,
) -> TapKeyRecord {
    TapKeyRecord {
        wallet_address: wallet.to_ascii_lowercase(),
        chain_id,
        pkcs8_der_b64: B64_STD.encode(pkcs8_der),
        public_key_pem,
        public_key_spki_b64url,
        key_id,
        algorithm: TAP_ALGORITHM.into(),
        signature_agent,
        verified: false,
        pending_session: None,
        updated_at: Utc::now().to_rfc3339(),
    }
}

fn encode_spki_from_uncompressed_pubkey(
    uncompressed: &[u8],
) -> Result<(String, String), TaskmarketError> {
    if uncompressed.len() != 65 || uncompressed[0] != 0x04 {
        return Err(TaskmarketError::InvalidState(
            "ECDSA P-256 public key must be 65-byte uncompressed SEC1 point".into(),
        ));
    }
    let mut spki = Vec::with_capacity(P256_SPKI_PREFIX.len() + uncompressed.len());
    spki.extend_from_slice(&P256_SPKI_PREFIX);
    spki.extend_from_slice(uncompressed);
    let b64 = B64_STD.encode(&spki);
    let mut pem = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            pem.push_str(line);
            pem.push('\n');
        }
    }
    pem.push_str("-----END PUBLIC KEY-----\n");
    Ok((pem, B64_URL.encode(&spki)))
}

fn spki_fingerprint(spki_b64url: &str) -> String {
    let raw = B64_URL
        .decode(spki_b64url)
        .unwrap_or_else(|_| spki_b64url.as_bytes().to_vec());
    hex::encode(&Sha256::digest(&raw)[..8])
}

/// Generates a fresh ECDSA P-256 keypair in PKCS#8 DER plus SPKI PEM and base64url SPKI DER.
pub fn generate_tap_p256_keypair() -> Result<(Zeroizing<Vec<u8>>, String, String), TaskmarketError>
{
    let rng = SystemRandom::new();
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).map_err(|_| {
            TaskmarketError::InvalidState("failed to generate P-256 TAP keypair".into())
        })?;
    let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
        .map_err(|_| {
            TaskmarketError::InvalidState("failed to load generated P-256 keypair".into())
        })?;
    let (pem, spki_b64url) = encode_spki_from_uncompressed_pubkey(kp.public_key().as_ref())?;
    Ok((Zeroizing::new(pkcs8.as_ref().to_vec()), pem, spki_b64url))
}

fn decode_pem_der(pem: &str) -> Result<(String, Vec<u8>), TaskmarketError> {
    let (mut label, mut b64, mut inside) = (String::new(), String::new(), false);
    for l in pem.trim().lines().map(str::trim) {
        if let Some(lbl) = l
            .strip_prefix("-----BEGIN ")
            .and_then(|r| r.strip_suffix("-----"))
        {
            label = lbl.trim().to_string();
            inside = true;
        } else if l.starts_with("-----END ") {
            break;
        } else if inside && !l.is_empty() {
            b64.push_str(l);
        }
    }
    if label.is_empty() || b64.is_empty() {
        return Err(TaskmarketError::InvalidState(
            "Invalid PEM private key (expected BEGIN PRIVATE KEY or BEGIN EC PRIVATE KEY)".into(),
        ));
    }
    let der = B64_STD
        .decode(b64.as_bytes())
        .map_err(|e| TaskmarketError::InvalidState(format!("Invalid PEM base64: {e}")))?;
    Ok((label, der))
}

fn sec1_p256_to_pkcs8_der(sec1: &[u8]) -> Result<Vec<u8>, TaskmarketError> {
    if sec1.len() < 39 || sec1[0] != 0x30 {
        return Err(TaskmarketError::InvalidState(
            "Invalid SEC1 EC private key header".into(),
        ));
    }
    let mut i = if sec1[1] & 0x80 != 0 {
        2 + (sec1[1] & 0x7f) as usize
    } else {
        2
    };
    if sec1.get(i..i + 3) != Some(&[0x02, 0x01, 0x01]) {
        return Err(TaskmarketError::InvalidState(
            "Unsupported SEC1 EC private key version".into(),
        ));
    }
    i += 3;
    if sec1.get(i..i + 2) != Some(&[0x04, 0x20]) || sec1.len() < i + 34 {
        return Err(TaskmarketError::InvalidState(
            "SEC1 EC key does not contain a 32-byte P-256 scalar".into(),
        ));
    }
    let scalar = &sec1[i + 2..i + 34];
    if let Some(pos) = sec1[i + 34..]
        .windows(6)
        .position(|w| w == [0xa1, 0x44, 0x03, 0x42, 0x00, 0x04])
        && sec1.len() >= i + 39 + pos + 65
    {
        let pub_point = &sec1[i + 39 + pos..i + 39 + pos + 65];
        let mut pkcs8 = Vec::with_capacity(138);
        pkcs8.extend_from_slice(&P256_PKCS8_FULL_PREFIX);
        pkcs8.extend_from_slice(&[0x30, 0x77, 0x02, 0x01, 0x01, 0x04, 0x20]);
        pkcs8.extend_from_slice(scalar);
        pkcs8.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
        pkcs8.extend_from_slice(pub_point);
        return Ok(pkcs8);
    }
    let mut pkcs8 = Vec::with_capacity(67);
    pkcs8.extend_from_slice(&P256_PKCS8_SCALAR_ONLY_PREFIX);
    pkcs8.extend_from_slice(scalar);
    Ok(pkcs8)
}

/// Imports an ECDSA P-256 private key PEM (`PRIVATE KEY` PKCS#8 or `EC PRIVATE KEY` SEC1).
pub fn import_tap_p256_private_pem(
    pem: &str,
) -> Result<(Zeroizing<Vec<u8>>, String, String), TaskmarketError> {
    let (label, der) = decode_pem_der(pem)?;
    let pkcs8 = match label.as_str() {
        "PRIVATE KEY" => Zeroizing::new(der),
        "EC PRIVATE KEY" => Zeroizing::new(sec1_p256_to_pkcs8_der(&der)?),
        other => {
            return Err(TaskmarketError::InvalidState(format!(
                "Unsupported PEM label '{other}' (expected PRIVATE KEY or EC PRIVATE KEY)"
            )));
        }
    };
    let rng = SystemRandom::new();
    let kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &rng).map_err(|_| {
            TaskmarketError::InvalidState(
                "PEM key is not a valid ECDSA P-256 (secp256r1) PKCS#8 private key".into(),
            )
        })?;
    let (pub_pem, spki_b64url) = encode_spki_from_uncompressed_pubkey(kp.public_key().as_ref())?;
    Ok((pkcs8, pub_pem, spki_b64url))
}

/// Exact canonical EIP-191 message signed for `POST /api/tap/keys`.
pub fn canonical_tap_enrol_message(
    wallet: &str,
    chain_id: u64,
    public_key_pem: &str,
    nonce: &str,
    expires_at: u64,
) -> Result<String, TaskmarketError> {
    let escaped_pem = serde_json::to_string(public_key_pem)
        .map_err(|e| TaskmarketError::InvalidState(format!("encode publicKey PEM: {e}")))?;
    let change =
        format!("{{\"action\":\"enrol\",\"chainId\":{chain_id},\"publicKey\":{escaped_pem}}}");
    Ok(format!(
        "Taskmarket: TAP key enrolment v1\nWallet: {}\nAction: enrol\nNonce: {}\nExpires: {}\nChange: {}",
        wallet.trim().to_ascii_lowercase(),
        nonce.trim().to_ascii_lowercase(),
        expires_at,
        change
    ))
}

fn fresh_random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    crate::state::fill_os_random(&mut b);
    b
}

/// Computes RFC 9421 HTTP Message Signature headers (`Content-Digest`, optional `Signature-Agent`,
/// `Signature-Input`, `Signature`) using the sealed ECDSA P-256 TAP key.
pub fn sign_tap_http_request(
    material: &TapSigningMaterial,
    input: &TapHttpSignInput<'_>,
) -> Result<TapSignedHeaders, TaskmarketError> {
    let parsed = reqwest::Url::parse(input.url)
        .map_err(|e| TaskmarketError::InvalidState(format!("invalid TAP sign URL: {e}")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| TaskmarketError::InvalidState("TAP sign URL missing host".into()))?
        .to_ascii_lowercase();
    let authority = parsed
        .port()
        .map_or(host.clone(), |p| format!("{host}:{p}"));
    let query = match parsed.query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => "?".to_string(),
    };
    let content_digest = format!("sha-256=:{}:", B64_STD.encode(Sha256::digest(input.body)));
    let valid_key_id = validate_taskmarket_path_id("keyId", &material.key_id)?;
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let sig_agent_header = match material
        .signature_agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => Some(format!(
            "\"{}\"",
            quote(&validate_tap_header_token("signatureAgent", s)?)
        )),
        None => None,
    };

    let mut components: Vec<(&str, String)> = vec![
        ("@method", input.method.trim().to_ascii_uppercase()),
        ("@scheme", parsed.scheme().to_ascii_lowercase()),
        ("@authority", authority),
        ("@path", parsed.path().to_string()),
        ("@query", query),
        ("content-digest", content_digest.clone()),
        ("content-type", input.content_type.trim().to_string()),
    ];
    if let Some(ref sa) = sig_agent_header {
        components.push(("signature-agent", sa.clone()));
    }
    if let Some(idem) = input
        .idempotency_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        components.push(("x-taskmarket-idempotency-key", idem.to_string()));
    }
    if let Some(auth) = input.authorization.map(str::trim).filter(|s| !s.is_empty()) {
        components.push(("authorization", auth.to_string()));
    }

    let covered = components
        .iter()
        .map(|(n, _)| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let nonce = match input.nonce_b64url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => validate_tap_header_token("nonce", s)?,
        None => B64_URL.encode(fresh_random_bytes::<16>()),
    };
    let sig_params = format!(
        "({covered});created={};expires={};keyid=\"{}\";alg=\"{TAP_ALGORITHM}\";nonce=\"{}\";tag=\"{TAP_SIGNATURE_TAG}\"",
        input.created,
        input.expires,
        quote(valid_key_id),
        quote(&nonce),
    );
    let mut sig_base = String::with_capacity(512);
    for (name, val) in &components {
        sig_base.push_str(&format!("\"{name}\": {val}\n"));
    }
    sig_base.push_str("\"@signature-params\": ");
    sig_base.push_str(&sig_params);

    let rng = SystemRandom::new();
    let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &material.pkcs8_der, &rng)
        .map_err(|_| {
            TaskmarketError::InvalidState("failed to decode sealed TAP signing key".into())
        })?;
    let sig = kp
        .sign(&rng, sig_base.as_bytes())
        .map_err(|_| TaskmarketError::InvalidState("ECDSA P-256 TAP signing failed".into()))?;
    Ok(TapSignedHeaders {
        content_digest,
        signature_agent: sig_agent_header,
        signature_input: format!("sig1={sig_params}"),
        signature: format!("sig1=:{}:", B64_STD.encode(sig.as_ref())),
    })
}

/// Returns `true` if the bytes begin with a verified raster image header (GIF87a/89a, PNG,
/// JPEG, or WebP) matching a safe raster image MIME type or filename extension.
pub fn is_verified_raster_media_bytes(mime_type: &str, file_name: &str, bytes: &[u8]) -> bool {
    let (m, f) = (
        mime_type.trim().to_ascii_lowercase(),
        file_name.trim().to_ascii_lowercase(),
    );
    let is_gif = bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a");
    let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let is_jpg = bytes.starts_with(&[0xff, 0xd8, 0xff]);
    let is_webp = bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
    (is_gif && (m == "image/gif" || f.ends_with(".gif")))
        || (is_png && (m == "image/png" || f.ends_with(".png")))
        || (is_jpg
            && (m == "image/jpeg"
                || m == "image/jpg"
                || f.ends_with(".jpg")
                || f.ends_with(".jpeg")))
        || (is_webp && (m == "image/webp" || f.ends_with(".webp")))
}

/// Returns `true` for Taskmarket worker write endpoints that honor Visa TAP RFC 9421 signing.
pub fn is_tap_signable_write_path(path: &str) -> bool {
    matches!(
        path.trim(),
        p if p.ends_with("/claim")
            || p.ends_with("/submissions/from-keys")
            || p.ends_with("/bids")
            || p.ends_with("/pitches")
            || p.ends_with("/entries")
    )
}

fn validate_tap_header_token(field: &str, raw: &str) -> Result<String, TaskmarketError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || !trimmed.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err(TaskmarketError::InvalidState(format!(
            "invalid TAP {field}: must be printable ASCII (0x20..=0x7e) without control chars"
        )));
    }
    Ok(trimmed.to_string())
}

fn validate_tap_verification_url(raw: &str) -> Result<String, TaskmarketError> {
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|e| TaskmarketError::Http(format!("invalid TAP verificationUrl: {e}")))?;
    let blocked_host = match parsed.host() {
        None => true,
        Some(url::Host::Domain(d)) => {
            let low = d.to_ascii_lowercase();
            low == "localhost" || low.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified() || ip.is_private(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local()
        }
    };
    if parsed.scheme() != "https"
        || blocked_host
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return Err(TaskmarketError::Http(
            "TAP verificationUrl must use https:// on a public host without credentials or custom port"
                .into(),
        ));
    }
    Ok(parsed.to_string())
}

fn parse_reusable_card(v: &Value) -> Option<TapReusableCard> {
    let obj = v.get("reusableCard").filter(|c| c.is_object())?;
    Some(TapReusableCard {
        brand: j_str(obj, &["brand"]),
        last4: j_str(obj, &["last4"]),
        exp_month: j_u64(obj, &["expMonth"]).and_then(|n| u32::try_from(n).ok()),
        exp_year: j_u64(obj, &["expYear"]).and_then(|n| u32::try_from(n).ok()),
    })
}

fn tap_seal_err(ctx: &str, e: impl std::fmt::Display) -> TaskmarketError {
    TaskmarketError::JournalPersistenceFailed(format!("{ctx}: {e}"))
}

impl TaskmarketController {
    fn tap_seal_path(&self) -> PathBuf {
        self.dir.join(TAP_KEYS_SEAL_FILE)
    }

    fn load_tap_vault_file_unlocked(&self) -> Result<TapKeyVaultFile, TaskmarketError> {
        let p = self.tap_seal_path();
        match std::fs::symlink_metadata(&p) {
            Ok(meta) => {
                storage::reject_symlink_path(&p)
                    .map_err(|e| tap_seal_err("reject tap key symlink", e))?;
                if meta.len() > MAX_TAP_VAULT_BYTES {
                    return Err(tap_seal_err(
                        "read tap key seal",
                        format!("file exceeds {MAX_TAP_VAULT_BYTES} bytes"),
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(TapKeyVaultFile::default());
            }
            Err(e) => return Err(tap_seal_err("stat tap key seal", e)),
        }
        let ct = std::fs::read(&p).map_err(|e| tap_seal_err("read tap key seal", e))?;
        let pt = Zeroizing::new(
            storage::SecretStore::new(&self.dir)
                .unprotect(&ct, TAP_KEYS_SEAL_AAD)
                .map_err(|e| tap_seal_err("unseal tap key vault", e))?,
        );
        serde_json::from_slice(&pt).map_err(|e| tap_seal_err("parse tap key vault", e))
    }

    fn save_tap_vault_file_unlocked(&self, vault: &TapKeyVaultFile) -> Result<(), TaskmarketError> {
        let pt = Zeroizing::new(
            serde_json::to_vec(vault).map_err(|e| tap_seal_err("encode tap key vault", e))?,
        );
        let ct = storage::SecretStore::new(&self.dir)
            .protect(&pt, TAP_KEYS_SEAL_AAD)
            .map_err(|e| tap_seal_err("seal tap key vault", e))?;
        storage::write_owner_only_atomically(&self.tap_seal_path(), &ct)
            .map_err(|e| tap_seal_err("write tap key seal", e))
    }

    /// Strictly side-effect free read (atomic via `write_owner_only_atomically` in mutators;
    /// never creates or deletes a lockfile on disk during read-only inspection).
    fn load_tap_vault_file(&self) -> Result<TapKeyVaultFile, TaskmarketError> {
        self.load_tap_vault_file_unlocked()
    }

    fn upsert_tap_record(&self, key: String, rec: &TapKeyRecord) -> Result<(), TaskmarketError> {
        with_taskmarket_lock(&self.dir, || {
            let mut vault = self.load_tap_vault_file_unlocked()?;
            vault.records.insert(key, rec.clone());
            self.save_tap_vault_file_unlocked(&vault)
        })
    }

    fn update_tap_record_if(
        &self,
        key: &str,
        expected_spki: &str,
        expected_session_id: Option<&str>,
        f: impl FnOnce(&mut TapKeyRecord) -> Result<(), TaskmarketError>,
    ) -> Result<Option<TapKeyRecord>, TaskmarketError> {
        with_taskmarket_lock(&self.dir, || {
            let mut vault = self.load_tap_vault_file_unlocked()?;
            let Some(entry) = vault.records.get_mut(key) else {
                return Ok(None);
            };
            if entry.public_key_spki_b64url != expected_spki {
                return Ok(None);
            }
            if let Some(sid) = expected_session_id
                && entry
                    .pending_session
                    .as_ref()
                    .is_none_or(|s| s.session_id != sid)
            {
                return Ok(None);
            }
            f(entry)?;
            entry.updated_at = Utc::now().to_rfc3339();
            let updated = entry.clone();
            self.save_tap_vault_file_unlocked(&vault)?;
            Ok(Some(updated))
        })
    }

    fn current_tap_record(&self) -> Option<TapKeyRecord> {
        let wallet = self.config.wallet.wallet_address.as_deref()?;
        self.load_tap_vault_file()
            .ok()?
            .records
            .remove(&tap_vault_key(self.config.chain_id, wallet))
    }

    /// Loads verified TAP signing material for the active `(chain_id, wallet)` if present.
    /// Strictly side-effect free (read-only).
    pub fn load_tap_signing_material(&self) -> Option<TapSigningMaterial> {
        if !is_tap_supported_chain(self.config.chain_id) {
            return None;
        }
        let rec = self.current_tap_record()?;
        let key_id = rec
            .key_id
            .clone()
            .filter(|s| rec.verified && !s.trim().is_empty())?;
        let pkcs8_der = B64_STD.decode(rec.pkcs8_der_b64.as_bytes()).ok()?;
        Some(TapSigningMaterial {
            key_id,
            signature_agent: rec.signature_agent.clone(),
            pkcs8_der: Zeroizing::new(pkcs8_der),
        })
    }

    /// Fast local-only check used during eligibility and Action-Graph evaluation (no network I/O).
    pub fn local_tap_state(&self) -> (bool, bool) {
        if !is_tap_supported_chain(self.config.chain_id) {
            return (false, false);
        }
        let Some(rec) = self.current_tap_record() else {
            return (false, false);
        };
        let verified = rec.verified && rec.key_id.as_deref().is_some_and(|s| !s.is_empty());
        let now = Utc::now().timestamp().max(0) as u64;
        let pending = !verified
            && rec.pending_session.as_ref().is_some_and(|s| {
                matches!(
                    s.status.as_str(),
                    "pending" | "pending_bank_check" | "card_verification_required"
                ) && s.expires_at > now
            });
        (verified, pending)
    }

    /// Synchronous local-only TAP summary (no network I/O, strictly side-effect free).
    pub fn tap_local_summary(&self) -> TapStatusSummary {
        self.build_tap_status_summary(self.current_tap_record().as_ref())
    }

    fn build_tap_status_summary(&self, rec: Option<&TapKeyRecord>) -> TapStatusSummary {
        let cid = self.config.chain_id;
        let supported = is_tap_supported_chain(cid);
        let local_ok =
            rec.is_some_and(|r| r.verified && r.key_id.as_deref().is_some_and(|s| !s.is_empty()));
        TapStatusSummary {
            chain_id: cid,
            tap_supported_on_chain: supported,
            wallet_address: self
                .config
                .wallet
                .wallet_address
                .clone()
                .or_else(|| rec.map(|r| r.wallet_address.clone())),
            has_local_key: rec.is_some(),
            key_id: rec.and_then(|r| r.key_id.clone()),
            algorithm: rec.map_or_else(default_tap_alg, |r| r.algorithm.clone()),
            signature_agent: rec.and_then(|r| r.signature_agent.clone()),
            local_key_verified: local_ok,
            ready_to_sign: supported && local_ok,
            pending_session: rec.and_then(|r| r.pending_session.clone()),
            public_key_fingerprint: rec.map(|r| spki_fingerprint(&r.public_key_spki_b64url)),
            ..TapStatusSummary::default()
        }
    }

    /// Reads local TAP status and, when `refresh_remote` is true and network is permitted,
    /// queries live wallet verification and TAP directory resolution.
    pub async fn tap_status(
        &mut self,
        refresh_remote: bool,
        auth: Option<&CallerAuth>,
    ) -> Result<TapStatusSummary, TaskmarketError> {
        let mut rec = self.current_tap_record();
        let mut summary = self.build_tap_status_summary(rec.as_ref());
        let Some(wallet) = summary.wallet_address.clone() else {
            return Ok(summary);
        };
        if !refresh_remote || !summary.tap_supported_on_chain || self.check_network_gate().is_err()
        {
            return Ok(summary);
        }
        let adp = self.build_direct_adapter()?;
        let eff = self.resolve_read_auth(auth);

        if let Ok(v) = adp
            .get_raw_json(
                &format!("/agents/{wallet}/verification"),
                vec![("chainId", self.config.chain_id.to_string())],
                eff.as_ref(),
            )
            .await
            && let Some(tap_item) =
                v.get("verifications")
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        arr.iter().find(|it| {
                            it.get("provider")
                                .and_then(Value::as_str)
                                .is_some_and(|p| p.eq_ignore_ascii_case("tap"))
                        })
                    })
        {
            let state = j_str(tap_item, &["state"]);
            summary.wallet_verified_on_chain = Some(state.as_deref() == Some("verified"));
            summary.wallet_verification_state = state;
            summary.wallet_verification_source = j_str(tap_item, &["source"]);
        }

        if let Some(ref a) = eff
            && let Ok(vr) = adp
                .get_raw_json("/tap/verification-required", vec![], Some(a))
                .await
            && vr.get("required").and_then(Value::as_bool) == Some(true)
        {
            summary.reverification_required = true;
        }

        if let Some(ref mut r) = rec
            && let Some(ref kid) = r.key_id
            && !kid.trim().is_empty()
        {
            let safe_kid = validate_taskmarket_path_id("keyId", kid)?;
            match adp
                .get_raw_json(
                    &format!("/tap/keys/{safe_kid}/status"),
                    vec![
                        ("chainId", self.config.chain_id.to_string()),
                        ("publicKey", r.public_key_spki_b64url.clone()),
                    ],
                    None,
                )
                .await
            {
                Ok(ks) => {
                    let resolves = ks.get("resolves").and_then(Value::as_bool);
                    let matches = ks.get("matches").and_then(Value::as_bool);
                    summary.key_resolves = resolves;
                    summary.key_matches_local = matches;
                    let remote_ok = resolves == Some(true)
                        && j_str(&ks, &["trust"]).as_deref() == Some("verified")
                        && matches != Some(false);
                    let vkey = tap_vault_key(self.config.chain_id, &wallet);
                    let expected_spki = r.public_key_spki_b64url.clone();
                    if remote_ok != r.verified {
                        let applied =
                            self.update_tap_record_if(&vkey, &expected_spki, None, |cur| {
                                cur.verified = remote_ok;
                                Ok(())
                            })?;
                        if applied.is_none() {
                            return Ok(self.tap_local_summary());
                        }
                    } else if self
                        .current_tap_record()
                        .is_none_or(|cur| cur.public_key_spki_b64url != expected_spki)
                    {
                        return Ok(self.tap_local_summary());
                    }
                    summary.local_key_verified = remote_ok;
                    summary.ready_to_sign = remote_ok && !summary.reverification_required;
                }
                Err(e) => summary.error = Some(e.to_string()),
            }
        }
        Ok(summary)
    }

    fn require_tap_wallet(&self) -> Result<(u64, String), TaskmarketError> {
        let cid = self.config.chain_id;
        if !is_tap_supported_chain(cid) {
            return Err(TaskmarketError::InvalidState(
                "Visa TAP runs on Tempo networks (4217 or 42431). Switch network first.".into(),
            ));
        }
        let wallet = self.config.wallet.wallet_address.clone().ok_or_else(|| {
            TaskmarketError::InvalidState("Configure a Taskmarket wallet first.".into())
        })?;
        Ok((cid, wallet))
    }

    fn apply_verified_enrolment(
        rec: &mut TapKeyRecord,
        resp: &Value,
        preserve_existing: bool,
    ) -> Result<(), TaskmarketError> {
        let kid = match j_str(resp, &["keyId"]) {
            Some(k) => Some(validate_taskmarket_path_id("keyId", &k)?.to_string()),
            None => None,
        };
        let agent = match j_str(resp, &["signatureAgent"]) {
            Some(a) => Some(validate_tap_header_token("signatureAgent", &a)?),
            None => None,
        };
        rec.key_id = if preserve_existing {
            kid.or(rec.key_id.take())
        } else {
            kid
        };
        rec.algorithm = j_str(resp, &["algorithm"]).unwrap_or_else(default_tap_alg);
        rec.signature_agent = if preserve_existing {
            agent.or(rec.signature_agent.take())
        } else {
            agent
        };
        rec.verified = rec.key_id.is_some();
        rec.pending_session = None;
        Ok(())
    }

    fn finalize_tap_summary(&self, rec: &TapKeyRecord) -> TapStatusSummary {
        let mut summary = self.build_tap_status_summary(Some(rec));
        if rec.verified {
            summary.wallet_verified_on_chain = Some(true);
            summary.wallet_verification_state = Some("verified".into());
        }
        summary
    }

    /// Generates (or reuses) a sealed ECDSA P-256 keypair and enrols it via `POST /api/tap/keys`.
    pub async fn tap_enrol(
        &mut self,
        signer: &dyn PaymentSigner,
        auth: Option<&CallerAuth>,
    ) -> Result<TapStatusSummary, TaskmarketError> {
        if !self.config.enabled {
            return Err(TaskmarketError::AuthorizationDenied(
                "Enable Taskmarket before enrolling a Visa TAP key.".into(),
            ));
        }
        self.check_network_gate()?;
        let cid = self.config.chain_id;
        if !is_tap_supported_chain(cid) {
            return Err(TaskmarketError::InvalidState(
                "Visa TAP runs on Tempo networks (4217 or 42431). Switch network first.".into(),
            ));
        }
        let wallet = signer.payer_address().trim().to_string();
        let vkey = tap_vault_key(cid, &wallet);
        let rec = with_taskmarket_lock(&self.dir, || {
            let mut vault = self.load_tap_vault_file_unlocked()?;
            if let Some(existing) = vault.records.get(&vkey).cloned() {
                return Ok(existing);
            }
            let (pkcs8_der, pub_pem, spki_b64url) = generate_tap_p256_keypair()?;
            let created =
                new_tap_record(&wallet, cid, &pkcs8_der, pub_pem, spki_b64url, None, None);
            vault.records.insert(vkey.clone(), created.clone());
            self.save_tap_vault_file_unlocked(&vault)?;
            Ok(created)
        })?;
        let expected_spki = rec.public_key_spki_b64url.clone();

        let nonce = format!("0x{}", hex::encode(fresh_random_bytes::<32>()));
        let expires_at =
            (Utc::now().timestamp().max(0) as u64).saturating_add(TAP_ENROL_EXPIRY_SECS);
        let msg =
            canonical_tap_enrol_message(&wallet, cid, &rec.public_key_pem, &nonce, expires_at)?;
        let sig = signer.sign_personal_message(&msg)?.ok_or_else(|| {
            TaskmarketError::Adapter("signer could not produce EIP-191 signature".into())
        })?;
        let read_auth = match auth {
            Some(a) => Some(a.clone()),
            None => signer
                .sign_personal_message(&canonical_read_auth_message(&wallet))?
                .map(|s| CallerAuth {
                    address: wallet.clone(),
                    signature: s,
                }),
        };
        let body = json!({
            "chainId": cid, "publicKey": rec.public_key_pem,
            "nonce": nonce, "expiresAt": expires_at, "signature": sig,
        });
        let resp = self
            .build_direct_adapter()?
            .post_raw_json("/tap/keys", &body, read_auth.as_ref())
            .await?;
        let updated = self.update_tap_record_if(&vkey, &expected_spki, None, |cur| {
            match j_str(&resp, &["status"]).unwrap_or_default().as_str() {
                "enrolled" => Self::apply_verified_enrolment(cur, &resp, false)?,
                "card_verification_required" => {
                    let sid = j_str(&resp, &["sessionId"]).ok_or_else(|| {
                        TaskmarketError::Http("TAP response missing sessionId".into())
                    })?;
                    let safe_sid = validate_taskmarket_path_id("sessionId", &sid)?.to_string();
                    let raw_url = j_str(&resp, &["verificationUrl"]).ok_or_else(|| {
                        TaskmarketError::Http("TAP response missing verificationUrl".into())
                    })?;
                    cur.pending_session = Some(TapEnrolmentSession {
                        session_id: safe_sid,
                        verification_url: validate_tap_verification_url(&raw_url)?,
                        expires_at: j_u64(&resp, &["expiresAt"]).unwrap_or(expires_at + 900),
                        chain_id: cid,
                        status: "pending".into(),
                        reusable_card: parse_reusable_card(&resp),
                        code: None,
                        message: None,
                    });
                }
                other => {
                    return Err(TaskmarketError::Http(format!(
                        "Unexpected TAP status '{other}'"
                    )));
                }
            }
            Ok(())
        })?;
        match updated {
            Some(ref saved) => Ok(self.finalize_tap_summary(saved)),
            None => Ok(self.tap_local_summary()),
        }
    }

    /// Polls `GET /api/tap/enrolments/{sessionId}` and persists `keyId` / `signatureAgent`.
    pub async fn tap_poll_enrolment(
        &mut self,
        session_id_override: Option<&str>,
        auth: Option<&CallerAuth>,
    ) -> Result<TapStatusSummary, TaskmarketError> {
        self.check_network_gate()?;
        let (cid, wallet) = self.require_tap_wallet()?;
        let vkey = tap_vault_key(cid, &wallet);
        let rec = self
            .load_tap_vault_file()?
            .records
            .remove(&vkey)
            .ok_or_else(|| {
                TaskmarketError::InvalidState(
                    "No pending Visa TAP key enrolment found for this wallet on the active chain."
                        .into(),
                )
            })?;
        let expected_spki = rec.public_key_spki_b64url.clone();
        let override_sid = session_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expected_sid = if override_sid.is_some() {
            None
        } else {
            rec.pending_session.as_ref().map(|s| s.session_id.clone())
        };
        let sid = override_sid
            .or_else(|| expected_sid.clone())
            .ok_or_else(|| {
                TaskmarketError::InvalidState("No pending TAP enrolment sessionId.".into())
            })?;
        let safe_sid = validate_taskmarket_path_id("sessionId", &sid)?;
        let eff = self.resolve_read_auth(auth);
        let resp = self
            .build_direct_adapter()?
            .get_raw_json(&format!("/tap/enrolments/{safe_sid}"), vec![], eff.as_ref())
            .await?;
        let status = j_str(&resp, &["status"]).unwrap_or_else(|| "pending".into());
        let updated =
            self.update_tap_record_if(&vkey, &expected_spki, expected_sid.as_deref(), |cur| {
                match status.as_str() {
                    "completed" => Self::apply_verified_enrolment(cur, &resp, true)?,
                    "expired" => cur.pending_session = None,
                    other => {
                        if let Some(ref mut sess) = cur.pending_session {
                            sess.status = other.to_string();
                            sess.code = j_str(&resp, &["code"]);
                            sess.message = j_str(&resp, &["message"]);
                            if let Some(exp) = j_u64(&resp, &["expiresAt"]) {
                                sess.expires_at = exp;
                            }
                        }
                    }
                }
                Ok(())
            })?;
        let Some(saved) = updated else {
            return Ok(self.tap_local_summary());
        };
        let mut summary = self.finalize_tap_summary(&saved);
        if !saved.verified && status == "expired" {
            summary.error = Some(
                "Visa TAP verification session expired. Start a fresh enrolment to continue."
                    .into(),
            );
        } else if !saved.verified
            && let Some(msg) = j_str(&resp, &["message"])
        {
            summary.error = Some(msg);
        }
        Ok(summary)
    }

    /// Imports an existing ECDSA P-256 TAP key + `keyId` into Cloak's sealed vault.
    pub async fn tap_import_key(
        &mut self,
        private_key_pem: &str,
        key_id: &str,
        signature_agent: Option<&str>,
        auth: Option<&CallerAuth>,
    ) -> Result<TapStatusSummary, TaskmarketError> {
        let (cid, wallet) = self.require_tap_wallet()?;
        let kid = validate_taskmarket_path_id("keyId", key_id)?.to_string();
        let (pkcs8_der, pub_pem, spki_b64url) = import_tap_p256_private_pem(private_key_pem)?;
        let agent = match signature_agent.map(str::trim).filter(|s| !s.is_empty()) {
            Some(a) => Some(validate_tap_header_token("signatureAgent", a)?),
            None => None,
        };
        let rec = new_tap_record(
            &wallet,
            cid,
            &pkcs8_der,
            pub_pem,
            spki_b64url,
            Some(kid),
            agent,
        );
        self.upsert_tap_record(tap_vault_key(cid, &wallet), &rec)?;
        self.tap_status(true, auth).await
    }

    /// Removes the locally sealed TAP key for the active `(chain_id, wallet)`.
    pub fn tap_remove_key(&mut self) -> Result<TapStatusSummary, TaskmarketError> {
        if let Some(wallet) = self.config.wallet.wallet_address.clone() {
            let vkey = tap_vault_key(self.config.chain_id, &wallet);
            with_taskmarket_lock(&self.dir, || {
                let mut vault = self.load_tap_vault_file_unlocked()?;
                if vault.records.remove(&vkey).is_some() {
                    self.save_tap_vault_file_unlocked(&vault)?;
                }
                Ok(())
            })?;
        }
        Ok(self.build_tap_status_summary(None))
    }

    /// Attaches verified TAP signing material to a `DirectApiAdapter` if present for this chain.
    pub(crate) fn attach_tap_signer(&self, adp: DirectApiAdapter) -> DirectApiAdapter {
        match self.load_tap_signing_material() {
            Some(mat) => adp.with_tap_signer(mat),
            None => adp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    #[test]
    fn p256_keygen_produces_valid_91_byte_spki_and_verifiable_rfc9421_signature() {
        let (pkcs8, pub_pem, spki_b64url) = generate_tap_p256_keypair().expect("keygen");
        assert!(pub_pem.starts_with("-----BEGIN PUBLIC KEY-----\n"));
        assert!(pub_pem.ends_with("-----END PUBLIC KEY-----\n"));
        let spki_der = B64_URL.decode(&spki_b64url).expect("decode spki");
        assert_eq!(spki_der.len(), 91);
        assert_eq!(&spki_der[..26], &P256_SPKI_PREFIX);
        let uncompressed_pub = &spki_der[26..];
        assert_eq!(uncompressed_pub.len(), 65);
        assert_eq!(uncompressed_pub[0], 0x04);

        let mat = TapSigningMaterial {
            key_id: "key_test_123".into(),
            signature_agent: Some("https://taskmarket.dev".into()),
            pkcs8_der: pkcs8,
        };
        let body = br#"{"workerAddress":"0xabc","artifacts":[]}"#;
        let headers = sign_tap_http_request(
            &mat,
            &TapHttpSignInput {
                method: "POST",
                url: "https://api.taskmarket.dev/api/tasks/0x123/submissions/from-keys",
                content_type: "application/json",
                body,
                idempotency_key: Some("11111111-2222-4333-8444-555555555555"),
                authorization: Some("Payment eyJ0ZXN0IjoxfQ"),
                created: 1_760_000_000,
                expires: 1_760_000_300,
                nonce_b64url: Some("fixed-test-nonce"),
            },
        )
        .expect("sign");

        assert!(headers.content_digest.starts_with("sha-256=:"));
        assert_eq!(
            headers.signature_agent.as_deref(),
            Some("\"https://taskmarket.dev\"")
        );
        assert!(
            headers
                .signature_input
                .contains("tag=\"agent-browser-auth\"")
        );
        assert!(
            headers
                .signature_input
                .contains("alg=\"ecdsa-p256-sha256\"")
        );
        assert!(headers.signature_input.contains("\"authorization\""));
        assert!(
            headers
                .signature_input
                .contains("\"x-taskmarket-idempotency-key\"")
        );

        let sig_b64 = headers
            .signature
            .strip_prefix("sig1=:")
            .and_then(|s| s.strip_suffix(':'))
            .expect("sig1 format");
        let sig_bytes = B64_STD.decode(sig_b64).expect("decode sig");
        assert_eq!(
            sig_bytes.len(),
            64,
            "RFC 9421 ecdsa-p256-sha256 is 64-byte raw r||s"
        );

        let sig_params = headers
            .signature_input
            .strip_prefix("sig1=")
            .expect("sig1=");
        let expected_base = format!(
            "\"@method\": POST\n\
             \"@scheme\": https\n\
             \"@authority\": api.taskmarket.dev\n\
             \"@path\": /api/tasks/0x123/submissions/from-keys\n\
             \"@query\": ?\n\
             \"content-digest\": {}\n\
             \"content-type\": application/json\n\
             \"signature-agent\": \"https://taskmarket.dev\"\n\
             \"x-taskmarket-idempotency-key\": 11111111-2222-4333-8444-555555555555\n\
             \"authorization\": Payment eyJ0ZXN0IjoxfQ\n\
             \"@signature-params\": {sig_params}",
            headers.content_digest
        );
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, uncompressed_pub)
            .verify(expected_base.as_bytes(), &sig_bytes)
            .expect("RFC 9421 ECDSA P-256 signature must verify cleanly");
    }

    #[test]
    fn rfc9421_omits_optional_headers_when_absent_and_uses_fresh_nonce() {
        let (pkcs8, _, _) = generate_tap_p256_keypair().expect("keygen");
        let mat = TapSigningMaterial {
            key_id: "key_minimal".into(),
            signature_agent: None,
            pkcs8_der: pkcs8,
        };
        let input = TapHttpSignInput {
            method: "post",
            url: "https://api.taskmarket.dev/api/tasks/0x1/claim?foo=bar",
            content_type: "application/json",
            body: b"{}",
            idempotency_key: None,
            authorization: None,
            created: 1_760_000_000,
            expires: 1_760_000_300,
            nonce_b64url: None,
        };
        let h1 = sign_tap_http_request(&mat, &input).expect("sign 1");
        let h2 = sign_tap_http_request(&mat, &input).expect("sign 2");
        assert!(h1.signature_agent.is_none());
        assert!(!h1.signature_input.contains("\"signature-agent\""));
        assert!(!h1.signature_input.contains("\"authorization\""));
        assert_ne!(
            h1.signature_input, h2.signature_input,
            "fresh nonce each call"
        );
    }

    #[test]
    fn canonical_tap_enrol_message_matches_protocol_spec() {
        let pem = "-----BEGIN PUBLIC KEY-----\nMFkwEwYH\n-----END PUBLIC KEY-----\n";
        let msg = canonical_tap_enrol_message(
            "0xAbCdEf0000000000000000000000000000000001",
            4217,
            pem,
            "0xAABBCC",
            1_760_000_300,
        )
        .expect("canonical message");
        assert_eq!(
            msg,
            "Taskmarket: TAP key enrolment v1\n\
             Wallet: 0xabcdef0000000000000000000000000000000001\n\
             Action: enrol\n\
             Nonce: 0xaabbcc\n\
             Expires: 1760000300\n\
             Change: {\"action\":\"enrol\",\"chainId\":4217,\"publicKey\":\"-----BEGIN PUBLIC KEY-----\\nMFkwEwYH\\n-----END PUBLIC KEY-----\\n\"}"
        );
    }

    #[test]
    fn import_pkcs8_pem_round_trips_pubkey() {
        let (pkcs8, orig_pem, orig_spki) = generate_tap_p256_keypair().expect("keygen");
        let priv_pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            B64_STD.encode(pkcs8.as_slice())
        );
        let (_, imported_pem, imported_spki) =
            import_tap_p256_private_pem(&priv_pem).expect("import pkcs8");
        assert_eq!(imported_pem, orig_pem);
        assert_eq!(imported_spki, orig_spki);
    }

    #[test]
    fn verification_url_rejects_non_https_schemes() {
        assert!(validate_tap_verification_url("https://taskmarket.dev/tap/verify/abc").is_ok());
        assert!(validate_tap_verification_url("http://taskmarket.dev/tap/verify/abc").is_err());
        assert!(validate_tap_verification_url("javascript:alert(1)").is_err());
        assert!(validate_tap_verification_url("https://user:pass@taskmarket.dev/x").is_err());
        assert!(validate_tap_verification_url("https://taskmarket.dev:8443/x").is_err());
        assert!(validate_tap_verification_url("https://127.0.0.1/x").is_err());
        assert!(validate_tap_verification_url("https://localhost/x").is_err());
    }

    #[test]
    fn rfc9421_and_record_reject_control_chars_and_redact_debug() {
        let (pkcs8, pem, spki) = generate_tap_p256_keypair().expect("keygen");
        let rec = new_tap_record("0x01", 4217, &pkcs8, pem, spki, Some("k1".into()), None);
        assert!(!format!("{rec:?}").contains(&rec.pkcs8_der_b64));
        assert!(format!("{rec:?}").contains("<redacted>"));
        let bad_agent = TapSigningMaterial {
            key_id: "key_1".into(),
            signature_agent: Some("https://ok.dev\r\nX-Evil: 1".into()),
            pkcs8_der: pkcs8.clone(),
        };
        let input = TapHttpSignInput {
            method: "POST",
            url: "https://api.taskmarket.dev/api/tasks/t1/claim",
            content_type: "application/json",
            body: b"{}",
            idempotency_key: None,
            authorization: None,
            created: 1_760_000_000,
            expires: 1_760_000_300,
            nonce_b64url: None,
        };
        assert!(sign_tap_http_request(&bad_agent, &input).is_err());
        let bad_nonce = TapHttpSignInput {
            nonce_b64url: Some("abc\ndef"),
            ..input
        };
        let good_mat = TapSigningMaterial {
            key_id: "key_1".into(),
            signature_agent: Some("https://taskmarket.dev".into()),
            pkcs8_der: pkcs8,
        };
        assert!(sign_tap_http_request(&good_mat, &bad_nonce).is_err());
        let mut r2 = rec.clone();
        assert!(
            TaskmarketController::apply_verified_enrolment(
                &mut r2,
                &json!({"keyId": "../evil", "signatureAgent": "https://ok.dev"}),
                false,
            )
            .is_err()
        );
        assert!(
            TaskmarketController::apply_verified_enrolment(
                &mut r2,
                &json!({"keyId": "key_ok", "signatureAgent": "https://ok.dev\r\nInject: 1"}),
                false,
            )
            .is_err()
        );
    }

    #[test]
    fn tap_vault_rejects_symlink_and_oversized_and_prevents_resurrection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ctrl = TaskmarketController::open(dir.path().to_path_buf()).expect("open");
        let seal = ctrl.tap_seal_path();
        #[cfg(unix)]
        {
            let target = dir.path().join("real");
            std::fs::write(&target, b"x").unwrap();
            std::os::unix::fs::symlink(&target, &seal).unwrap();
            assert!(ctrl.load_tap_vault_file().is_err());
            std::fs::remove_file(&seal).unwrap();
        }
        let oversized = vec![0u8; (MAX_TAP_VAULT_BYTES as usize) + 1];
        std::fs::write(&seal, &oversized).unwrap();
        assert!(ctrl.load_tap_vault_file().is_err());
        std::fs::remove_file(&seal).unwrap();

        let (pkcs8, pem, spki) = generate_tap_p256_keypair().expect("keygen");
        let rec = new_tap_record("0x01", 4217, &pkcs8, pem, spki.clone(), None, None);
        ctrl.upsert_tap_record("4217:0x01".into(), &rec)
            .expect("upsert");
        assert!(
            ctrl.update_tap_record_if("4217:0x01", "other-spki", None, |r| {
                r.verified = true;
                Ok(())
            })
            .expect("cas")
            .is_none()
        );
        std::fs::remove_file(&seal).unwrap();
        assert!(
            ctrl.update_tap_record_if("4217:0x01", &spki, None, |r| {
                r.verified = true;
                Ok(())
            })
            .expect("cas missing")
            .is_none()
        );
        assert!(!seal.exists());
    }
}
