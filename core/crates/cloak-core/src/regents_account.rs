//! Optional Regents Account Connection via Privy (QR Code + Browser PKCE Device Link).
//!
//! Connects Regents Web, Regents iOS, and Desktop Cloak under one optional Privy identity
//! while enforcing Cloak's fail-closed privacy and custody boundaries:
//! 1. Strictly optional & `All modes` (`SecurityProfile::PrivateCloud`) only.
//! 2. Zero Privy secrets in desktop binaries; device-bound session token sealed via [`SecretStore`].
//! 3. Single-use expiring QR challenges bound to Ed25519 + X25519 + PKCE S256 (300s TTL).
//! 4. Strict custody isolation: linked Privy wallets are read-only informational records in v1.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::{AtomicU64, Ordering}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url, redirect};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::{self, Ed25519KeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::{
    security_profile::SecurityProfile,
    storage::{SecretStore, StorageError, write_owner_only_atomically},
};

pub const DEFAULT_REGENTS_API_BASE: &str = "https://regents.sh";
pub const DEFAULT_REGENTS_LINK_TTL_SECS: i64 = 300;
pub const REGENTS_LINK_SIGN_DOMAIN: &str = "cloak-regents-link-v1";
const SEALED_ENTROPY: &[u8] = b"sh.regents.cloak.regents-account.v1";
const SESSION_FILENAME: &str = "regents-account.sealed";

/// Frozen v1 scopes requested during QR / browser device linking.
pub const DEFAULT_V1_SCOPES: &[&str] = &["identity:read", "devices:pair", "wallets:read"];

#[derive(Debug, Error)]
pub enum RegentsAccountError {
    #[error("{0}")]
    ProfileBlocked(String),
    #[error("Invalid Regents account API base URL: {0}")]
    InvalidEndpoint(String),
    #[error("HTTPS is required for Regents account connections (no clearnet HTTP or redirects).")]
    HttpsRequired,
    #[error("Device link challenge expired; start a new QR code to retry.")]
    ChallengeExpired,
    #[error("Device link challenge was denied or already consumed.")]
    ChallengeRejected(String),
    #[error("Cryptographic operation failed: {0}")]
    Crypto(String),
    #[error("Network error communicating with Regents backend: {0}")]
    Network(String),
    #[error("Unexpected response from Regents backend: {0}")]
    Protocol(String),
    #[error("Secret storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPrivyWallet {
    pub chain_type: String,
    pub address: String,
    pub wallet_client_type: String,
    /// Always `true` in v1 — read-only informational display, never signing authority.
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedRegentsDevice {
    pub device_id: String,
    pub platform: String,
    pub label: String,
    #[serde(default)]
    pub box_pub_key_b64_url: String,
    pub last_seen_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsAccountSummary {
    pub privy_user_id: String,
    pub handle: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub linked_wallets: Vec<LinkedPrivyWallet>,
    #[serde(default)]
    pub linked_devices: Vec<LinkedRegentsDevice>,
}

/// Active QR / browser PKCE challenge held in memory while waiting for iOS or web approval.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDeviceLink {
    pub link_id: String,
    pub short_code: String,
    pub qr_url: String,
    pub poll_interval_seconds: u64,
    pub expires_at_unix: i64,
    pub requested_scopes: Vec<String>,
    #[serde(skip_serializing)]
    pkce_verifier: Zeroizing<String>,
    #[serde(skip_serializing)]
    ed25519_pkcs8: Zeroizing<Vec<u8>>,
    #[serde(skip_serializing)]
    x25519_secret_key: Zeroizing<[u8; 32]>,
    pub device_signing_pub_key_b64_url: String,
    pub device_box_pub_key_b64_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceLinkPollStatus {
    Pending { expires_at_unix: i64 },
    Approved { device_id: String, account: RegentsAccountSummary },
    Denied,
    Expired,
    Consumed,
}

/// Public, secret-free UI snapshot returned over IPC to Swift / Tauri frontends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsAccountStatusDto {
    pub connected: bool,
    pub suspended_by_profile: bool,
    pub allowed_in_current_profile: bool,
    pub profile_notice: Option<String>,
    pub device_id: Option<String>,
    pub account: Option<RegentsAccountSummary>,
    pub session_expires_at_unix: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedRegentsSession {
    version: u32,
    device_id: String,
    device_session_token: String,
    session_expires_at_unix: i64,
    device_signing_pub_key_b64_url: String,
    device_box_pub_key_b64_url: String,
    #[serde(default)]
    device_signing_pkcs8_b64_url: Option<String>,
    #[serde(default)]
    device_box_secret_key_b64_url: Option<String>,
    account: RegentsAccountSummary,
}
fn validate_optional_tailscale_origin(raw: Option<&str>) -> Result<Option<String>, RegentsAccountError> {
    let Some(t) = raw.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None); };
    let u = reqwest::Url::parse(t).map_err(|e| RegentsAccountError::InvalidEndpoint(e.to_string()))?;
    let host_ok = u.host_str().is_some_and(|h| { let l = h.to_ascii_lowercase(); l.ends_with(".ts.net") && l.len() > ".ts.net".len() });
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() || !matches!(u.path(), "" | "/") || !host_ok {
        return Err(RegentsAccountError::InvalidEndpoint("tailscaleOrigin must be an https://*.ts.net origin.".into()));
    }
    Ok(Some(t.trim_end_matches('/').to_owned()))
}
fn de_flexible_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Ok(s), serde_json::Value::Number(n) => Ok(n.to_string()),
        _ => Ok(String::new()),
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsDirectoryEntry {
    pub device_id: String, pub platform: String, pub label: String,
    #[serde(default)] pub box_pub_key_b64_url: Option<String>,
    #[serde(default)] pub tailscale_origin: Option<String>,
    #[serde(default)] pub fingerprint: Option<String>,
    #[serde(default)] pub active_at_keyboard: bool,
    #[serde(default)] pub last_seen_at_unix: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsDirectorySprite {
    #[serde(default, deserialize_with = "de_flexible_id")] pub id: String,
    #[serde(default)] pub sprite_name: String, #[serde(default)] pub url: Option<String>,
    #[serde(default)] pub status: String, #[serde(default)] pub observed_at: Option<String>,
    #[serde(default)] pub wake_on_open_only: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsDirectoryAgent {
    #[serde(default, deserialize_with = "de_flexible_id")] pub id: String,
    #[serde(default)] pub name: String, #[serde(default)] pub harness: String,
    #[serde(default)] pub wallet: String, #[serde(default)] pub last_contact_at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsDirectoryResponse {
    #[serde(default)] pub privy_user_id: String,
    #[serde(default)] pub desktop_active_at_keyboard: bool,
    #[serde(default)] pub cloak_desktops: Vec<RegentsDirectoryEntry>,
    #[serde(default)] pub cloud_sprites: Vec<RegentsDirectorySprite>,
    #[serde(default)] pub siwa_agents: Vec<RegentsDirectoryAgent>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsInboxItem {
    pub id: String, pub kind: String, #[serde(default)] pub approval_kind: Option<String>,
    #[serde(default)] pub external_id: Option<String>, #[serde(default)] pub machine_id: Option<String>,
    #[serde(default)] pub machine_name: Option<String>, pub title: String, pub summary: String, pub status: String,
    #[serde(default)] pub push_suppressed_reason: Option<String>,
    #[serde(default)] pub created_at: String, #[serde(default)] pub expires_at: Option<String>,
    #[serde(default)] pub updated_at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsInboxResponse {
    #[serde(default)] pub desktop_active_at_keyboard: bool,
    #[serde(default)] pub items: Vec<RegentsInboxItem>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsInboxCreateResponse {
    pub item: RegentsInboxItem,
    #[serde(default)] pub suppress_mobile_push: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsInboxApprovalRequest {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub approval_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub external_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub machine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub machine_name: Option<String>,
    pub title: String, pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub metadata: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")] pub expires_at: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PresencePayload {
    active_at_keyboard: bool,
    #[serde(skip_serializing_if = "Option::is_none")] idle_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")] tailscale_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] fingerprint: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartDeviceLinkPayload {
    device_label: String,
    platform: String,
    cloak_version: String,
    device_signing_pub_key_b64_url: String,
    device_box_pub_key_b64_url: String,
    pkce_challenge_s256: String,
    requested_scopes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartDeviceLinkWireReply {
    link_id: String,
    short_code: String,
    qr_url: String,
    #[serde(default = "default_poll_interval")]
    poll_interval_seconds: u64,
    expires_at_unix: i64,
}

fn default_poll_interval() -> u64 {
    2
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PollDeviceLinkPayload {
    link_id: String,
    pkce_verifier: String,
    device_signature_b64_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollDeviceLinkWireReply {
    status: String,
    #[serde(default)]
    expires_at_unix: Option<i64>,
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    device_session_token: Option<String>,
    #[serde(default)]
    session_expires_at_unix: Option<i64>,
    #[serde(default)]
    account: Option<RegentsAccountSummary>,
}

fn force_read_only_wallets(account: &mut RegentsAccountSummary) {
    for w in &mut account.linked_wallets {
        w.read_only = true;
    }
}

/// Generates a fresh 32-byte URL-safe PKCE verifier and its `S256` challenge.
pub fn generate_pkce_pair() -> Result<(Zeroizing<String>, String), RegentsAccountError> {
    let mut raw = [0u8; 32];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| RegentsAccountError::Crypto("PKCE CSPRNG failed".to_owned()))?;
    let verifier = Zeroizing::new(URL_SAFE_NO_PAD.encode(raw));
    let challenge = compute_pkce_s256_challenge(&verifier);
    Ok((verifier, challenge))
}

/// Computes `BASE64URL_NOPAD(SHA256(verifier))` per RFC 7636.
pub fn compute_pkce_s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()).as_ref())
}

/// Canonical domain-separated message signed by the Desktop Ed25519 device key during `poll`.
pub fn canonical_link_poll_message(link_id: &str, pkce_verifier: &str) -> String {
    format!("{REGENTS_LINK_SIGN_DOMAIN}:{link_id}:{pkce_verifier}")
}

/// Verifies an Ed25519 device-link poll signature (used by tests & backend parity checks).
pub fn verify_link_poll_signature(
    device_signing_pub_key_b64_url: &str,
    link_id: &str,
    pkce_verifier: &str,
    signature_b64_url: &str,
) -> bool {
    let (Ok(pub_bytes), Ok(sig_bytes)) = (
        URL_SAFE_NO_PAD.decode(device_signing_pub_key_b64_url),
        URL_SAFE_NO_PAD.decode(signature_b64_url),
    ) else {
        return false;
    };
    let msg = canonical_link_poll_message(link_id, pkce_verifier);
    signature::UnparsedPublicKey::new(&signature::ED25519, pub_bytes)
        .verify(msg.as_bytes(), &sig_bytes)
        .is_ok()
}

/// Enforces Cloak's fail-closed `SecurityProfile` boundary before any Regents/Privy call.
pub fn assert_profile_allows_regents_account(
    profile: SecurityProfile,
) -> Result<(), RegentsAccountError> {
    if profile.allows_cloud_integrations() {
        Ok(())
    } else {
        Err(RegentsAccountError::ProfileBlocked(profile.refusal_message("Regents Account (Privy)")))
    }
}

fn validate_api_base(raw_base: &str, allow_loopback_http: bool) -> Result<Url, RegentsAccountError> {
    let url = Url::parse(raw_base.trim())
        .map_err(|e| RegentsAccountError::InvalidEndpoint(e.to_string()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RegentsAccountError::InvalidEndpoint("Embedded URL credentials are not allowed.".into()));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if allow_loopback_http && matches!(url.host_str(), Some("127.0.0.1" | "localhost")) => Ok(url),
        _ => Err(RegentsAccountError::HttpsRequired),
    }
}

// Constant-time RFC 7748 Curve25519 scalar multiplication so Desktop retains
// its X25519 box private key inside `SealedRegentsSession` rather than dropping
// a single-use `ring::agreement::EphemeralPrivateKey`.
type Gf25519 = [i64; 16];
fn car25519(o: &mut Gf25519) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        o[(i + 1) * usize::from(i < 15)] += c - 1 + 37 * (c - 1) * i64::from(i == 15);
        o[i] -= c << 16;
    }
}
fn sel25519(p: &mut Gf25519, q: &mut Gf25519, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}
fn pack25519(o: &mut [u8; 32], n: &Gf25519) {
    let mut t = *n;
    car25519(&mut t);
    car25519(&mut t);
    car25519(&mut t);
    let mut m = [0i64; 16];
    for _ in 0..2 {
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        sel25519(&mut t, &mut m, 1 - b);
    }
    for i in 0..16 {
        o[2 * i] = (t[i] & 0xff) as u8;
        o[2 * i + 1] = ((t[i] >> 8) & 0xff) as u8;
    }
}
fn unpack25519(n: &[u8; 32]) -> Gf25519 {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = i64::from(n[2 * i]) + (i64::from(n[2 * i + 1]) << 8);
    }
    o[15] &= 0x7fff;
    o
}
fn gf_add(a: &Gf25519, b: &Gf25519) -> Gf25519 {
    let mut o = [0i64; 16];
    for i in 0..16 { o[i] = a[i] + b[i]; }
    o
}
fn gf_sub(a: &Gf25519, b: &Gf25519) -> Gf25519 {
    let mut o = [0i64; 16];
    for i in 0..16 { o[i] = a[i] - b[i]; }
    o
}
fn gf_mul(a: &Gf25519, b: &Gf25519) -> Gf25519 {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 { t[i] += 38 * t[i + 16]; }
    let mut o = [0i64; 16];
    o.copy_from_slice(&t[..16]);
    car25519(&mut o);
    car25519(&mut o);
    o
}
fn gf_inv(i: &Gf25519) -> Gf25519 {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = gf_mul(&c, &c);
        if a != 2 && a != 4 { c = gf_mul(&c, i); }
    }
    c
}
fn x25519_scalar_mult(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    let mut z = *scalar;
    z[31] = (scalar[31] & 127) | 64;
    z[0] &= 248;
    let x = unpack25519(point);
    let mut a = [0i64; 16]; a[0] = 1;
    let mut b = x;
    let mut c = [0i64; 16];
    let mut d = [0i64; 16]; d[0] = 1;
    let mut a24 = [0i64; 16]; a24[0] = 0xdb41; a24[1] = 1;
    for i in (0..255).rev() {
        let r = i64::from((z[i >> 3] >> (i & 7)) & 1);
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
        let e = gf_add(&a, &c);
        a = gf_sub(&a, &c);
        c = gf_add(&b, &d);
        b = gf_sub(&b, &d);
        d = gf_mul(&e, &e);
        let f = gf_mul(&a, &a);
        a = gf_mul(&c, &a);
        c = gf_mul(&b, &e);
        let e2 = gf_add(&a, &c);
        a = gf_sub(&a, &c);
        b = gf_mul(&a, &a);
        c = gf_sub(&d, &f);
        a = gf_mul(&c, &a24);
        a = gf_add(&a, &d);
        c = gf_mul(&c, &a);
        a = gf_mul(&d, &f);
        d = gf_mul(&b, &x);
        b = gf_mul(&e2, &e2);
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
    }
    let inv_c = gf_inv(&c);
    let res = gf_mul(&a, &inv_c);
    let mut out = [0u8; 32];
    pack25519(&mut out, &res);
    out
}
fn x25519_public_key(secret: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519_scalar_mult(secret, &base)
}

/// Cross-platform manager for Cloak's optional Privy Regents Account QR/PKCE link.
pub struct RegentsAccountManager {
    api_base: Url,
    allow_loopback_http_for_tests: bool,
    session_path: PathBuf,
    secret_store: SecretStore,
    client: Client,
    clock_override_unix: Option<i64>,
    session_epoch: AtomicU64,
    session_lock: Mutex<()>,
}

impl RegentsAccountManager {
    pub fn new(data_dir: impl AsRef<Path>, secret_store: SecretStore) -> Result<Self, RegentsAccountError> {
        Self::with_api_base(data_dir, secret_store, DEFAULT_REGENTS_API_BASE, false)
    }

    pub fn with_api_base(
        data_dir: impl AsRef<Path>,
        secret_store: SecretStore,
        raw_api_base: &str,
        allow_loopback_http_for_tests: bool,
    ) -> Result<Self, RegentsAccountError> {
        let api_base = validate_api_base(raw_api_base, allow_loopback_http_for_tests)?;
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| RegentsAccountError::Network(e.to_string()))?;
        Ok(Self {
            api_base,
            allow_loopback_http_for_tests,
            session_path: data_dir.as_ref().join(SESSION_FILENAME),
            secret_store,
            client,
            clock_override_unix: None,
            session_epoch: AtomicU64::new(0),
            session_lock: Mutex::new(()),
        })
    }

    pub fn set_clock_override_unix(&mut self, unix_secs: Option<i64>) {
        self.clock_override_unix = unix_secs;
    }

    fn now_unix(&self) -> i64 {
        self.clock_override_unix.unwrap_or_else(|| {
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
        })
    }

    fn endpoint_url(&self, path: &str) -> Result<Url, RegentsAccountError> {
        let joined = self.api_base.join(path).map_err(|e| RegentsAccountError::InvalidEndpoint(e.to_string()))?;
        validate_api_base(joined.as_str(), self.allow_loopback_http_for_tests)?;
        Ok(joined)
    }

    fn load_sealed_session(&self) -> Result<Option<SealedRegentsSession>, RegentsAccountError> {
        let bytes = match fs::read(&self.session_path) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(RegentsAccountError::Io(e)),
        };
        let plain = Zeroizing::new(self.secret_store.unprotect(&bytes, SEALED_ENTROPY)?);
        let session = serde_json::from_slice(&plain)
            .map_err(|e| RegentsAccountError::Protocol(format!("corrupt sealed session: {e}")))?;
        Ok(Some(session))
    }

    fn save_sealed_session(&self, session: &SealedRegentsSession) -> Result<(), RegentsAccountError> {
        let plain = Zeroizing::new(serde_json::to_vec(session).map_err(|e| RegentsAccountError::Protocol(e.to_string()))?);
        let sealed = self.secret_store.protect(&plain, SEALED_ENTROPY)?;
        write_owner_only_atomically(&self.session_path, &sealed)?;
        Ok(())
    }

    fn wipe_local_session(&self) -> Result<(), RegentsAccountError> {
        match fs::remove_file(&self.session_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(RegentsAccountError::Io(e)),
        }
    }

    async fn send_checked(&self, req: reqwest::RequestBuilder) -> Result<(u16, reqwest::Response), RegentsAccountError> {
        let resp = req.send().await.map_err(|e| RegentsAccountError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(RegentsAccountError::HttpsRequired);
        }
        Ok((status, resp))
    }

    /// Reads current status strictly locally (zero network calls).
    pub fn status(&self, profile: SecurityProfile) -> Result<RegentsAccountStatusDto, RegentsAccountError> {
        let allowed = profile.allows_cloud_integrations();
        match self.load_sealed_session()? {
            None => Ok(RegentsAccountStatusDto {
                connected: false,
                suspended_by_profile: false,
                allowed_in_current_profile: allowed,
                profile_notice: (!allowed).then(|| profile.refusal_message("Regents Account (Privy)")),
                device_id: None,
                account: None,
                session_expires_at_unix: None,
            }),
            Some(s) if self.now_unix() >= s.session_expires_at_unix => Ok(RegentsAccountStatusDto {
                connected: false,
                suspended_by_profile: false,
                allowed_in_current_profile: allowed,
                profile_notice: Some("Regents Account session expired; reconnect to refresh.".to_owned()),
                device_id: None,
                account: None,
                session_expires_at_unix: Some(s.session_expires_at_unix),
            }),
            Some(s) => Ok(RegentsAccountStatusDto {
                connected: true,
                suspended_by_profile: !allowed,
                allowed_in_current_profile: allowed,
                profile_notice: (!allowed).then(|| {
                    "Regents Account paused under this Security Profile (zero background requests).".to_owned()
                }),
                device_id: Some(s.device_id),
                account: Some(s.account),
                session_expires_at_unix: Some(s.session_expires_at_unix),
            }),
        }
    }

    /// Starts a new 5-minute QR / browser PKCE device-link challenge (`All modes` only).
    pub async fn start_device_link(
        &self,
        profile: SecurityProfile,
        device_label: &str,
        platform: &str,
        cloak_version: &str,
    ) -> Result<PendingDeviceLink, RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 keygen failed".into()))?;
        let signing_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 parse failed".into()))?;
        let device_signing_pub_key_b64_url = URL_SAFE_NO_PAD.encode(signing_pair.public_key().as_ref());

        let mut box_secret = Zeroizing::new([0u8; 32]);
        rng.fill(box_secret.as_mut())
            .map_err(|_| RegentsAccountError::Crypto("X25519 keygen failed".into()))?;
        let box_pub = x25519_public_key(&box_secret);
        let device_box_pub_key_b64_url = URL_SAFE_NO_PAD.encode(box_pub);

        let (pkce_verifier, pkce_challenge_s256) = generate_pkce_pair()?;
        let requested_scopes: Vec<String> = DEFAULT_V1_SCOPES.iter().map(|s| (*s).to_owned()).collect();

        let payload = StartDeviceLinkPayload {
            device_label: device_label.trim().to_owned(),
            platform: platform.trim().to_owned(),
            cloak_version: cloak_version.trim().to_owned(),
            device_signing_pub_key_b64_url: device_signing_pub_key_b64_url.clone(),
            device_box_pub_key_b64_url: device_box_pub_key_b64_url.clone(),
            pkce_challenge_s256,
            requested_scopes: requested_scopes.clone(),
        };

        let url = self.endpoint_url("/api/v1/cloak/device-link/start")?;
        let (status, resp) = self.send_checked(self.client.post(url).json(&payload)).await?;
        if status >= 400 {
            return Err(RegentsAccountError::Network(format!("device-link/start returned HTTP {status}")));
        }

        let wire: StartDeviceLinkWireReply = resp.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;
        validate_api_base(&wire.qr_url, self.allow_loopback_http_for_tests)?;

        Ok(PendingDeviceLink {
            link_id: wire.link_id,
            short_code: wire.short_code,
            qr_url: wire.qr_url,
            poll_interval_seconds: wire.poll_interval_seconds.clamp(1, 30),
            expires_at_unix: wire.expires_at_unix,
            requested_scopes,
            pkce_verifier,
            ed25519_pkcs8: Zeroizing::new(pkcs8.as_ref().to_vec()),
            x25519_secret_key: box_secret,
            device_signing_pub_key_b64_url,
            device_box_pub_key_b64_url,
        })
    }

    /// Polls a pending QR / browser challenge with PKCE verifier + Ed25519 device signature.
    pub async fn poll_device_link(
        &self,
        profile: SecurityProfile,
        pending: &PendingDeviceLink,
    ) -> Result<DeviceLinkPollStatus, RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;
        if self.now_unix() >= pending.expires_at_unix {
            return Err(RegentsAccountError::ChallengeExpired);
        }

        let signing_pair = Ed25519KeyPair::from_pkcs8(&pending.ed25519_pkcs8)
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 reload failed".into()))?;
        let msg = canonical_link_poll_message(&pending.link_id, &pending.pkce_verifier);
        let payload = PollDeviceLinkPayload {
            link_id: pending.link_id.clone(),
            pkce_verifier: pending.pkce_verifier.as_str().to_owned(),
            device_signature_b64_url: URL_SAFE_NO_PAD.encode(signing_pair.sign(msg.as_bytes()).as_ref()),
        };

        let epoch_before = self.session_epoch.load(Ordering::SeqCst);
        let url = self.endpoint_url("/api/v1/cloak/device-link/poll")?;
        let (status, resp) = self.send_checked(self.client.post(url).json(&payload)).await?;
        if status == 410 {
            return Ok(DeviceLinkPollStatus::Expired);
        }

        let wire: PollDeviceLinkWireReply = resp.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;
        match wire.status.as_str() {
            "pending" => Ok(DeviceLinkPollStatus::Pending {
                expires_at_unix: wire.expires_at_unix.unwrap_or(pending.expires_at_unix),
            }),
            "denied" => Ok(DeviceLinkPollStatus::Denied),
            "expired" => Ok(DeviceLinkPollStatus::Expired),
            "consumed" => Ok(DeviceLinkPollStatus::Consumed),
            "approved" => {
                let device_id = wire.device_id.ok_or_else(|| RegentsAccountError::Protocol("missing deviceId in approved poll".into()))?;
                let device_session_token = wire.device_session_token.ok_or_else(|| RegentsAccountError::Protocol("missing deviceSessionToken in approved poll".into()))?;
                let mut account = wire.account.ok_or_else(|| RegentsAccountError::Protocol("missing account in approved poll".into()))?;
                force_read_only_wallets(&mut account);
                let sealed = SealedRegentsSession {
                    version: 1,
                    device_id: device_id.clone(),
                    device_session_token,
                    session_expires_at_unix: wire.session_expires_at_unix.unwrap_or_else(|| self.now_unix() + 30 * 86_400),
                    device_signing_pub_key_b64_url: pending.device_signing_pub_key_b64_url.clone(),
                    device_box_pub_key_b64_url: pending.device_box_pub_key_b64_url.clone(),
                    device_signing_pkcs8_b64_url: Some(URL_SAFE_NO_PAD.encode(pending.ed25519_pkcs8.as_slice())),
                    device_box_secret_key_b64_url: Some(URL_SAFE_NO_PAD.encode(pending.x25519_secret_key.as_slice())),
                    account: account.clone(),
                };
                let _lock = self.session_lock.lock().unwrap_or_else(|e| e.into_inner());
                if self.session_epoch.load(Ordering::SeqCst) != epoch_before {
                    return Err(RegentsAccountError::ChallengeRejected("Regents account was disconnected while linking.".into()));
                }
                self.save_sealed_session(&sealed)?;
                Ok(DeviceLinkPollStatus::Approved { device_id, account })
            }
            other => Err(RegentsAccountError::Protocol(format!("unknown poll status: {other}"))),
        }
    }

    /// Refreshes the linked Regents account summary & paired iOS/Web devices (`All modes` only).
    pub async fn refresh_summary(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountSummary, RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;
        let (epoch_before, mut session) = {
            let _lock = self.session_lock.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = self.session_epoch.load(Ordering::SeqCst);
            let Some(session) = self.load_sealed_session()? else {
                return Err(RegentsAccountError::ChallengeRejected("No Regents account is currently linked.".into()));
            };
            if self.now_unix() >= session.session_expires_at_unix {
                let _ = self.wipe_local_session();
                return Err(RegentsAccountError::ChallengeExpired);
            }
            (epoch, session)
        };

        let url = self.endpoint_url("/api/v1/cloak/account/summary")?;
        let (status, resp) = self.send_checked(self.client.get(url).bearer_auth(&session.device_session_token)).await?;
        if status == 401 || status == 403 {
            let _lock = self.session_lock.lock().unwrap_or_else(|e| e.into_inner());
            if self.session_epoch.load(Ordering::SeqCst) == epoch_before {
                let _ = self.wipe_local_session();
            }
            return Err(RegentsAccountError::ChallengeRejected("Regents session was revoked; local token cleared.".into()));
        }
        if status >= 400 {
            return Err(RegentsAccountError::Network(format!("account/summary returned HTTP {status}")));
        }

        let mut account: RegentsAccountSummary = resp.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;
        force_read_only_wallets(&mut account);
        {
            let _lock = self.session_lock.lock().unwrap_or_else(|e| e.into_inner());
            if self.session_epoch.load(Ordering::SeqCst) != epoch_before {
                return Err(RegentsAccountError::ChallengeRejected("Regents session was disconnected during refresh.".into()));
            }
            match self.load_sealed_session()? {
                Some(current) if current.device_session_token == session.device_session_token => {
                    session.account = account.clone();
                    self.save_sealed_session(&session)?;
                }
                _ => {
                    return Err(RegentsAccountError::ChallengeRejected("Regents session changed or was removed during refresh.".into()));
                }
            }
        }
        Ok(account)
    }
    async fn authed_request(&self, profile: SecurityProfile, method: reqwest::Method, path: &str, body: Option<serde_json::Value>) -> Result<reqwest::Response, RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;
        let Some(session) = self.load_sealed_session()? else {
            return Err(RegentsAccountError::ChallengeRejected("No Regents account is currently linked.".into()));
        };
        let mut req = self.client.request(method, self.endpoint_url(path)?).bearer_auth(&session.device_session_token);
        if let Some(b) = body { req = req.json(&b); }
        let (status, resp) = self.send_checked(req).await?;
        if status == 401 || status == 403 {
            let _ = self.wipe_local_session();
            return Err(RegentsAccountError::ChallengeRejected("Regents session was revoked; local token cleared.".into()));
        }
        if status >= 400 { return Err(RegentsAccountError::Network(format!("{path} returned HTTP {status}"))); }
        Ok(resp)
    }
    pub async fn report_presence(
        &self, profile: SecurityProfile, active_at_keyboard: bool, idle_seconds: Option<u64>,
        tailscale_origin: Option<&str>, fingerprint: Option<&str>,
    ) -> Result<(), RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;
        let payload = PresencePayload {
            active_at_keyboard, idle_seconds,
            tailscale_origin: validate_optional_tailscale_origin(tailscale_origin)?,
            fingerprint: fingerprint.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        };
        let _ = self.authed_request(profile, reqwest::Method::POST, "/api/v1/cloak/presence", Some(serde_json::to_value(payload).map_err(|e| RegentsAccountError::Protocol(e.to_string()))?)).await?;
        Ok(())
    }
    pub async fn fetch_directory(&self, profile: SecurityProfile) -> Result<RegentsDirectoryResponse, RegentsAccountError> {
        self.authed_request(profile, reqwest::Method::GET, "/api/v1/cloak/directory", None).await?.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))
    }
    pub async fn fetch_inbox(&self, profile: SecurityProfile) -> Result<RegentsInboxResponse, RegentsAccountError> {
        self.authed_request(profile, reqwest::Method::GET, "/api/v1/cloak/inbox", None).await?.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))
    }
    pub async fn post_inbox_approval(&self, profile: SecurityProfile, req: &RegentsInboxApprovalRequest) -> Result<RegentsInboxCreateResponse, RegentsAccountError> {
        let body = serde_json::to_value(req).map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;
        self.authed_request(profile, reqwest::Method::POST, "/api/v1/cloak/inbox", Some(body)).await?.json().await.map_err(|e| RegentsAccountError::Protocol(e.to_string()))
    }
    /// Disconnects the Regents account. Always wipes the local sealed session token first,
    /// and best-effort revokes the server token when `SecurityProfile` allows cloud integrations.
    pub async fn disconnect(&self, profile: SecurityProfile) -> Result<bool, RegentsAccountError> {
        let previous = {
            let _lock = self.session_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.session_epoch.fetch_add(1, Ordering::SeqCst);
            let prev = self.load_sealed_session().ok().flatten();
            self.wipe_local_session()?;
            prev
        };
        let mut remote_revoked = false;
        if profile.allows_cloud_integrations()
            && let Some(session) = previous
            && let Ok(url) = self.endpoint_url("/api/v1/cloak/device-link/revoke")
            && let Ok(resp) = self.client.post(url).bearer_auth(&session.device_session_token).send().await
        {
            remote_revoked = resp.status().is_success();
        }
        Ok(remote_revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, sync::{Arc, Mutex}};
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    #[derive(Default)]
    struct MockLinkState {
        links: HashMap<String, MockLinkRecord>,
        active_tokens: HashMap<String, String>,
        request_count: usize,
    }

    struct MockLinkRecord {
        pkce_challenge: String,
        pub_key: String,
        approved: bool,
        consumed: bool,
        expires_at_unix: i64,
    }

    fn mock_account_json(read_only: bool, last_seen: i64) -> serde_json::Value {
        serde_json::json!({
            "privyUserId": "did:privy:test123",
            "handle": "builder.regents",
            "displayName": "Regents Builder",
            "linkedWallets": [{
                "chainType": "ethereum",
                "address": "0x1111111111111111111111111111111111111111",
                "walletClientType": "privy",
                "readOnly": read_only
            }],
            "linkedDevices": [{
                "deviceId": "dev_ios_01",
                "platform": "ios",
                "label": "iPhone",
                "boxPubKeyB64Url": "mockIosX25519PubKey",
                "lastSeenAtUnix": last_seen
            }]
        })
    }

    async fn spawn_mock_regents_server(state: Arc<Mutex<MockLinkState>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16_384];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let auth = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("authorization: bearer "))
                        .map(|l| l[22..].trim().to_owned());

                    let (status, json_body) = 'resp: {
                        let mut st = state.lock().unwrap();
                        st.request_count += 1;
                        let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
                        match path {
                            "/api/v1/cloak/device-link/start" => {
                                let link_id = "lnk_test_001".to_owned();
                                let expires = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 + 300;
                                st.links.insert(link_id.clone(), MockLinkRecord {
                                    pkce_challenge: v["pkceChallengeS256"].as_str().unwrap_or("").into(),
                                    pub_key: v["deviceSigningPubKeyB64Url"].as_str().unwrap_or("").into(),
                                    approved: false,
                                    consumed: false,
                                    expires_at_unix: expires,
                                });
                                (201, serde_json::json!({
                                    "linkId": link_id, "shortCode": "RGT-4821",
                                    "qrUrl": format!("http://127.0.0.1:{port}/link?id=lnk_test_001&c=RGT-4821"),
                                    "pollIntervalSeconds": 1, "expiresAtUnix": expires
                                }).to_string())
                            }
                            "/api/v1/cloak/device-link/poll" => {
                                let (lid, ver, sig) = (v["linkId"].as_str().unwrap_or(""), v["pkceVerifier"].as_str().unwrap_or(""), v["deviceSignatureB64Url"].as_str().unwrap_or(""));
                                let Some(rec) = st.links.get_mut(lid) else { break 'resp (404, "{}".into()); };
                                if compute_pkce_s256_challenge(ver) != rec.pkce_challenge || !verify_link_poll_signature(&rec.pub_key, lid, ver, sig) {
                                    (403, serde_json::json!({"status": "denied"}).to_string())
                                } else if rec.consumed {
                                    (403, serde_json::json!({"status": "consumed"}).to_string())
                                } else if !rec.approved {
                                    (200, serde_json::json!({"status": "pending", "expiresAtUnix": rec.expires_at_unix}).to_string())
                                } else {
                                    rec.consumed = true;
                                    let session_expires = rec.expires_at_unix + 86_400;
                                    let tok = "clkdev_mock_secret_token_001".to_owned();
                                    st.active_tokens.insert(tok.clone(), "did:privy:test123".into());
                                    (200, serde_json::json!({
                                        "status": "approved", "deviceId": "dev_mac_01",
                                        "deviceSessionToken": tok, "sessionExpiresAtUnix": session_expires,
                                        "account": mock_account_json(false, 1796614700)
                                    }).to_string())
                                }
                            }
                            "/api/v1/cloak/account/summary" => {
                                if auth.as_deref().is_some_and(|t| st.active_tokens.contains_key(t)) {
                                    (200, mock_account_json(true, 1796614900).to_string())
                                } else {
                                    (401, "{}".into())
                                }
                            }
                            "/api/v1/cloak/presence" if auth.as_deref().is_some_and(|t| st.active_tokens.contains_key(t)) => {
                                (200, serde_json::json!({"ok": true, "activeAtKeyboard": v["activeAtKeyboard"]}).to_string())
                            }
                            "/api/v1/cloak/directory" if auth.as_deref().is_some_and(|t| st.active_tokens.contains_key(t)) => {
                                (200, serde_json::json!({"privyUserId": "did:privy:test123", "desktopActiveAtKeyboard": true, "cloakDesktops": [{"deviceId": "dev_mac_01", "platform": "macos", "label": "MacBook", "boxPubKeyB64Url": "mockBox", "tailscaleOrigin": "https://mac.tailnet.ts.net:8443", "fingerprint": "0123456789abcdef", "activeAtKeyboard": true, "lastSeenAtUnix": 1796614900}], "cloudSprites": [{"id": 7, "spriteName": "dev-sprite", "url": "https://dev.sprites.dev", "status": "stopped", "observedAt": "2026-12-09T14:00:00Z", "wakeOnOpenOnly": true}], "siwaAgents": [{"id": "agt_1", "name": "Hermes", "harness": "hermes", "wallet": "0x1111111111111111111111111111111111111111", "lastContactAt": null}]}).to_string())
                            }
                            "/api/v1/cloak/inbox" if auth.as_deref().is_some_and(|t| st.active_tokens.contains_key(t)) => {
                                let item = serde_json::json!({"id": "inb_01", "kind": v["kind"].as_str().unwrap_or("cloak_approval"), "approvalKind": v["approvalKind"].as_str().or(Some("secret_tripwire")), "machineId": "dev_mac_01", "machineName": "MacBook", "title": v["title"].as_str().unwrap_or("Private Data Mask"), "summary": v["summary"].as_str().unwrap_or("Blocked key"), "status": "pending", "pushSuppressedReason": "desktop_keyboard_active", "createdAt": "2026-12-09T14:00:00Z"});
                                if req.starts_with("POST ") { (201, serde_json::json!({"item": item, "suppressMobilePush": true}).to_string()) } else { (200, serde_json::json!({"desktopActiveAtKeyboard": true, "items": [item]}).to_string()) }
                            }
                            "/api/v1/cloak/device-link/revoke" => {
                                if let Some(tok) = auth { st.active_tokens.remove(&tok); }
                                (200, serde_json::json!({"revoked": true}).to_string())
                            }
                            _ => (404, "{}".into()),
                        }
                    };
                    let resp = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}", json_body.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn test_mgr(dir: &Path, base: &str) -> RegentsAccountManager {
        RegentsAccountManager::with_api_base(dir, SecretStore::with_local_key_file(dir), base, true).unwrap()
    }

    #[tokio::test]
    async fn blocks_all_network_calls_under_local_only_and_anon_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(MockLinkState::default()));
        let mgr = test_mgr(dir.path(), &spawn_mock_regents_server(state.clone()).await);
        for blocked in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let err = mgr.start_device_link(blocked, "MacBook", "macos", "0.7.3").await.unwrap_err();
            assert!(matches!(err, RegentsAccountError::ProfileBlocked(_)));
        }
        assert_eq!(state.lock().unwrap().request_count, 0, "ZERO network requests may leave under LocalOnly or AnonCloud");
    }

    #[tokio::test]
    async fn full_qr_device_link_lifecycle_enforces_pkce_ed25519_readonly_and_single_use() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(MockLinkState::default()));
        let mut mgr = test_mgr(dir.path(), &spawn_mock_regents_server(state.clone()).await);

        let pending = mgr.start_device_link(SecurityProfile::PrivateCloud, "MacBook", "macos", "0.7.3").await.unwrap();
        assert_eq!(pending.short_code, "RGT-4821");
        assert!(pending.qr_url.contains("lnk_test_001"));
        assert!(matches!(mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.unwrap(), DeviceLinkPollStatus::Pending { .. }));

        state.lock().unwrap().links.get_mut("lnk_test_001").unwrap().approved = true;
        match mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.unwrap() {
            DeviceLinkPollStatus::Approved { device_id, account } => {
                assert_eq!(device_id, "dev_mac_01");
                assert_eq!(account.privy_user_id, "did:privy:test123");
                assert_eq!(account.linked_wallets.len(), 1);
                assert!(account.linked_wallets[0].read_only, "v1 must force linked Privy wallets read_only=true");
                assert_eq!(account.linked_devices[0].platform, "ios");
            }
            other => panic!("expected Approved, got {other:?}"),
        }

        assert_eq!(mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.unwrap(), DeviceLinkPollStatus::Consumed);

        let raw_disk = fs::read(dir.path().join(SESSION_FILENAME)).unwrap();
        let disk_str = String::from_utf8_lossy(&raw_disk);
        assert!(!disk_str.contains("clkdev_mock_secret_token_001"));
        assert!(!disk_str.contains("did:privy:test123"));

        let st_local = mgr.status(SecurityProfile::LocalOnly).unwrap();
        assert!(st_local.connected && st_local.suspended_by_profile);
        let reqs_before = state.lock().unwrap().request_count;
        assert!(mgr.refresh_summary(SecurityProfile::LocalOnly).await.is_err());
        assert_eq!(state.lock().unwrap().request_count, reqs_before);

        assert_eq!(mgr.refresh_summary(SecurityProfile::PrivateCloud).await.unwrap().handle.as_deref(), Some("builder.regents"));
        // Presence, directory & inbox strictly enforce PrivateCloud & https://*.ts.net origin validation.
        assert!(mgr.report_presence(SecurityProfile::PrivateCloud, true, Some(5), Some("https://evil.example.com"), None).await.is_err());
        mgr.report_presence(SecurityProfile::PrivateCloud, true, Some(5), Some("https://mac.tailnet.ts.net:8443"), Some("0123456789abcdef")).await.unwrap();
        let directory = mgr.fetch_directory(SecurityProfile::PrivateCloud).await.unwrap();
        assert!(directory.desktop_active_at_keyboard && directory.cloak_desktops.len() == 1 && directory.cloud_sprites.len() == 1 && directory.siwa_agents.len() == 1);
        let posted = mgr.post_inbox_approval(SecurityProfile::PrivateCloud, &RegentsInboxApprovalRequest { kind: "cloak_approval".into(), approval_kind: Some("secret_tripwire".into()), external_id: None, machine_id: Some("dev_mac_01".into()), machine_name: Some("MacBook".into()), title: "Blocked AWS Key".into(), summary: "Hermes prompt".into(), metadata: None, expires_at: None }).await.unwrap();
        assert!(posted.suppress_mobile_push && posted.item.kind == "cloak_approval" && posted.item.approval_kind.as_deref() == Some("secret_tripwire"));
        let inbox = mgr.fetch_inbox(SecurityProfile::PrivateCloud).await.unwrap();
        assert!(inbox.desktop_active_at_keyboard && inbox.items.len() == 1);
        let reqs_before_gate = state.lock().unwrap().request_count;
        for blocked in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            assert!(matches!(mgr.report_presence(blocked, true, Some(0), None, None).await, Err(RegentsAccountError::ProfileBlocked(_))));
            assert!(matches!(mgr.fetch_directory(blocked).await, Err(RegentsAccountError::ProfileBlocked(_))));
            assert!(matches!(mgr.fetch_inbox(blocked).await, Err(RegentsAccountError::ProfileBlocked(_))));
        }
        assert_eq!(state.lock().unwrap().request_count, reqs_before_gate);
        mgr.set_clock_override_unix(Some(pending.expires_at_unix + 1));
        assert!(matches!(mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.unwrap_err(), RegentsAccountError::ChallengeExpired));

        assert!(mgr.disconnect(SecurityProfile::PrivateCloud).await.unwrap());
        assert!(!mgr.status(SecurityProfile::PrivateCloud).unwrap().connected);
        assert!(!dir.path().join(SESSION_FILENAME).exists());
    }

    #[test]
    fn refuses_plain_http_for_remote_regents_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let err = RegentsAccountManager::with_api_base(dir.path(), SecretStore::with_local_key_file(dir.path()), "http://regents.sh", false).err().unwrap();
        assert!(matches!(err, RegentsAccountError::HttpsRequired));
    }

    #[tokio::test]
    async fn enforces_session_expiry_retains_x25519_keys_matching_rfc7748_and_prevents_disconnect_resurrection() {
        // RFC 7748 Section 6.1 test vector + cross-verification with ring::agreement::X25519.
        let alice_sk: [u8; 32] = hex::decode("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a").unwrap().try_into().unwrap();
        let alice_pk = x25519_public_key(&alice_sk);
        assert_eq!(hex::encode(alice_pk), "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_ephem = ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::X25519, &SystemRandom::new()).unwrap();
        let bob_pk: [u8; 32] = bob_ephem.compute_public_key().unwrap().as_ref().try_into().unwrap();
        let shared_ours = x25519_scalar_mult(&alice_sk, &bob_pk);
        let shared_ring = ring::agreement::agree_ephemeral(
            bob_ephem,
            &ring::agreement::UnparsedPublicKey::new(&ring::agreement::X25519, alice_pk),
            |k| k.to_vec(),
        ).unwrap();
        assert_eq!(shared_ours.as_slice(), shared_ring.as_slice());

        // Link a session, verify both private keys are persisted inside the sealed session,
        // and verify expired sessions fail closed in status() and refresh_summary().
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(MockLinkState::default()));
        let mut mgr = test_mgr(dir.path(), &spawn_mock_regents_server(state.clone()).await);
        let pending = mgr.start_device_link(SecurityProfile::PrivateCloud, "MacBook", "macos", "0.9.0").await.unwrap();
        state.lock().unwrap().links.get_mut("lnk_test_001").unwrap().approved = true;
        assert!(matches!(mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.unwrap(), DeviceLinkPollStatus::Approved { .. }));

        let sealed = mgr.load_sealed_session().unwrap().unwrap();
        assert!(sealed.device_signing_pkcs8_b64_url.is_some());
        let saved_box_sk: [u8; 32] = URL_SAFE_NO_PAD.decode(sealed.device_box_secret_key_b64_url.as_deref().unwrap()).unwrap().try_into().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.encode(x25519_public_key(&saved_box_sk)), sealed.device_box_pub_key_b64_url);

        // Advance clock past session_expires_at_unix -> status() reports disconnected and refresh_summary() makes 0 requests.
        mgr.set_clock_override_unix(Some(sealed.session_expires_at_unix + 10));
        let st_exp = mgr.status(SecurityProfile::PrivateCloud).unwrap();
        assert!(!st_exp.connected);
        assert!(st_exp.profile_notice.as_deref().is_some_and(|n| n.contains("expired")));
        let reqs_before = state.lock().unwrap().request_count;
        assert!(matches!(mgr.refresh_summary(SecurityProfile::PrivateCloud).await, Err(RegentsAccountError::ChallengeExpired)));
        assert_eq!(state.lock().unwrap().request_count, reqs_before);
        assert!(!dir.path().join(SESSION_FILENAME).exists());
    }
}
