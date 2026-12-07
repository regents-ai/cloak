//! Optional Regents Account Connection via Privy (QR Code + Browser PKCE Device Link).
//!
//! Connects Regents Web (`@privy-io/react-auth`), Regents iOS (`@privy-io/privy-swift`),
//! and Desktop Cloak (macOS / Windows / Linux) under one optional Privy identity while
//! enforcing Cloak's fail-closed privacy and custody boundaries:
//!
//! 1. **Strictly optional & `All modes` (`SecurityProfile::PrivateCloud`) only:**
//!    Zero network traffic is ever emitted under `LocalOnly` or `AnonCloud`.
//! 2. **Zero Privy secrets in desktop binaries:** Desktop Cloak holds only a revocable,
//!    device-bound session token sealed via [`SecretStore`] (Keychain / DPAPI / `oo7`).
//! 3. **Single-use expiring QR challenges with cryptographic device binding:**
//!    Each challenge binds a fresh Ed25519 device signing keypair, X25519 pairing pubkey,
//!    and 32-byte PKCE S256 verifier/challenge, expiring after 300s.
//! 4. **Strict custody isolation:** Linked Privy wallets are read-only informational
//!    records in v1 and never touch Shielded Wallet (`CSW2`), `zkAPI` VM disk, or
//!    `.cloaklibrary` encryption keys.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url, redirect};
use ring::{
    agreement, digest,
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
    /// Held strictly in memory for the lifetime of this single pending challenge; never persisted.
    #[serde(skip_serializing)]
    pkce_verifier: Zeroizing<String>,
    #[serde(skip_serializing)]
    ed25519_pkcs8: Zeroizing<Vec<u8>>,
    pub device_signing_pub_key_b64_url: String,
    pub device_box_pub_key_b64_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceLinkPollStatus {
    Pending {
        expires_at_unix: i64,
    },
    Approved {
        device_id: String,
        account: RegentsAccountSummary,
    },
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

/// Sealed on-disk session payload encrypted via [`SecretStore`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedRegentsSession {
    version: u32,
    device_id: String,
    device_session_token: String,
    session_expires_at_unix: i64,
    device_signing_pub_key_b64_url: String,
    device_box_pub_key_b64_url: String,
    account: RegentsAccountSummary,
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

/// Generates a fresh 32-byte URL-safe PKCE verifier and its `S256` challenge.
pub fn generate_pkce_pair() -> Result<(Zeroizing<String>, String), RegentsAccountError> {
    let rng = SystemRandom::new();
    let mut raw = [0u8; 32];
    rng.fill(&mut raw)
        .map_err(|_| RegentsAccountError::Crypto("PKCE CSPRNG failed".to_owned()))?;
    let verifier = Zeroizing::new(URL_SAFE_NO_PAD.encode(raw));
    let challenge = compute_pkce_s256_challenge(&verifier);
    Ok((verifier, challenge))
}

/// Computes `BASE64URL_NOPAD(SHA256(verifier))` per RFC 7636.
pub fn compute_pkce_s256_challenge(verifier: &str) -> String {
    let hash = digest::digest(&digest::SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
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
    let Ok(pub_bytes) = URL_SAFE_NO_PAD.decode(device_signing_pub_key_b64_url) else {
        return false;
    };
    let Ok(sig_bytes) = URL_SAFE_NO_PAD.decode(signature_b64_url) else {
        return false;
    };
    let msg = canonical_link_poll_message(link_id, pkce_verifier);
    let peer = signature::UnparsedPublicKey::new(&signature::ED25519, pub_bytes);
    peer.verify(msg.as_bytes(), &sig_bytes).is_ok()
}

/// Enforces Cloak's fail-closed `SecurityProfile` boundary before any Regents/Privy call.
pub fn assert_profile_allows_regents_account(
    profile: SecurityProfile,
) -> Result<(), RegentsAccountError> {
    if profile.allows_cloud_integrations() {
        Ok(())
    } else {
        Err(RegentsAccountError::ProfileBlocked(
            profile.refusal_message("Regents Account (Privy)"),
        ))
    }
}

/// Validates and normalizes the Regents API base URL (`https://` required except explicit
/// loopback HTTP in local tests; rejects embedded userinfo).
fn validate_api_base(
    raw_base: &str,
    allow_loopback_http_for_tests: bool,
) -> Result<Url, RegentsAccountError> {
    let url = Url::parse(raw_base.trim())
        .map_err(|e| RegentsAccountError::InvalidEndpoint(e.to_string()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RegentsAccountError::InvalidEndpoint(
            "Embedded URL credentials are not allowed.".to_owned(),
        ));
    }
    match url.scheme() {
        "https" => Ok(url),
        "http"
            if allow_loopback_http_for_tests
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost")) =>
        {
            Ok(url)
        }
        _ => Err(RegentsAccountError::HttpsRequired),
    }
}

/// Cross-platform manager for Cloak's optional Privy Regents Account QR/PKCE link.
pub struct RegentsAccountManager {
    api_base: Url,
    allow_loopback_http_for_tests: bool,
    session_path: PathBuf,
    secret_store: SecretStore,
    client: Client,
    clock_override_unix: Option<i64>,
}

impl RegentsAccountManager {
    pub fn new(
        data_dir: impl AsRef<Path>,
        secret_store: SecretStore,
    ) -> Result<Self, RegentsAccountError> {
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
        })
    }

    pub fn set_clock_override_unix(&mut self, unix_secs: Option<i64>) {
        self.clock_override_unix = unix_secs;
    }

    fn now_unix(&self) -> i64 {
        self.clock_override_unix.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        })
    }

    fn endpoint_url(&self, path: &str) -> Result<Url, RegentsAccountError> {
        let joined = self
            .api_base
            .join(path)
            .map_err(|e| RegentsAccountError::InvalidEndpoint(e.to_string()))?;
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
        let session: SealedRegentsSession = serde_json::from_slice(&plain)
            .map_err(|e| RegentsAccountError::Protocol(format!("corrupt sealed session: {e}")))?;
        Ok(Some(session))
    }

    fn save_sealed_session(
        &self,
        session: &SealedRegentsSession,
    ) -> Result<(), RegentsAccountError> {
        let plain = Zeroizing::new(
            serde_json::to_vec(session)
                .map_err(|e| RegentsAccountError::Protocol(e.to_string()))?,
        );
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

    /// Reads current status strictly locally (zero network calls).
    /// When `SecurityProfile` is `LocalOnly` or `AnonCloud`, reports `suspended_by_profile = true`
    /// and blocks all network actions while preserving the user's explicit disconnect choice.
    pub fn status(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountStatusDto, RegentsAccountError> {
        let allowed = profile.allows_cloud_integrations();
        let notice = if allowed {
            None
        } else {
            Some(profile.refusal_message("Regents Account (Privy)"))
        };
        let Some(session) = self.load_sealed_session()? else {
            return Ok(RegentsAccountStatusDto {
                connected: false,
                suspended_by_profile: false,
                allowed_in_current_profile: allowed,
                profile_notice: notice,
                device_id: None,
                account: None,
                session_expires_at_unix: None,
            });
        };
        Ok(RegentsAccountStatusDto {
            connected: true,
            suspended_by_profile: !allowed,
            allowed_in_current_profile: allowed,
            profile_notice: if allowed {
                None
            } else {
                Some("Regents Account paused under this Security Profile (zero background requests).".to_owned())
            },
            device_id: Some(session.device_id),
            account: Some(session.account),
            session_expires_at_unix: Some(session.session_expires_at_unix),
        })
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
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 keygen failed".to_owned()))?;
        let signing_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 parse failed".to_owned()))?;
        let device_signing_pub_key_b64_url =
            URL_SAFE_NO_PAD.encode(signing_pair.public_key().as_ref());

        let box_priv = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng)
            .map_err(|_| RegentsAccountError::Crypto("X25519 keygen failed".to_owned()))?;
        let box_pub = box_priv
            .compute_public_key()
            .map_err(|_| RegentsAccountError::Crypto("X25519 pubkey failed".to_owned()))?;
        let device_box_pub_key_b64_url = URL_SAFE_NO_PAD.encode(box_pub.as_ref());

        let (pkce_verifier, pkce_challenge_s256) = generate_pkce_pair()?;
        let requested_scopes: Vec<String> =
            DEFAULT_V1_SCOPES.iter().map(|s| (*s).to_owned()).collect();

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
        let resp = self
            .client
            .post(url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| RegentsAccountError::Network(e.to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(RegentsAccountError::HttpsRequired);
        }
        if status >= 400 {
            return Err(RegentsAccountError::Network(format!(
                "device-link/start returned HTTP {status}"
            )));
        }

        let wire: StartDeviceLinkWireReply = resp
            .json()
            .await
            .map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;

        // Validate returned QR URL is HTTPS (or loopback in tests) to prevent open-redirect phishing.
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
            device_signing_pub_key_b64_url,
            device_box_pub_key_b64_url,
        })
    }

    /// Polls a pending QR / browser challenge with PKCE verifier + Ed25519 device signature.
    /// On approval, enforces read-only v1 wallet invariants and seals the session token locally.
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
            .map_err(|_| RegentsAccountError::Crypto("Ed25519 reload failed".to_owned()))?;
        let msg = canonical_link_poll_message(&pending.link_id, &pending.pkce_verifier);
        let sig = signing_pair.sign(msg.as_bytes());
        let device_signature_b64_url = URL_SAFE_NO_PAD.encode(sig.as_ref());

        let payload = PollDeviceLinkPayload {
            link_id: pending.link_id.clone(),
            pkce_verifier: pending.pkce_verifier.as_str().to_owned(),
            device_signature_b64_url,
        };

        let url = self.endpoint_url("/api/v1/cloak/device-link/poll")?;
        let resp = self
            .client
            .post(url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| RegentsAccountError::Network(e.to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(RegentsAccountError::HttpsRequired);
        }
        if status == 410 {
            return Ok(DeviceLinkPollStatus::Expired);
        }

        let wire: PollDeviceLinkWireReply = resp
            .json()
            .await
            .map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;

        match wire.status.as_str() {
            "pending" => Ok(DeviceLinkPollStatus::Pending {
                expires_at_unix: wire.expires_at_unix.unwrap_or(pending.expires_at_unix),
            }),
            "denied" => Ok(DeviceLinkPollStatus::Denied),
            "expired" => Ok(DeviceLinkPollStatus::Expired),
            "consumed" => Ok(DeviceLinkPollStatus::Consumed),
            "approved" => {
                let device_id = wire.device_id.ok_or_else(|| {
                    RegentsAccountError::Protocol("missing deviceId in approved poll".to_owned())
                })?;
                let device_session_token = wire.device_session_token.ok_or_else(|| {
                    RegentsAccountError::Protocol(
                        "missing deviceSessionToken in approved poll".to_owned(),
                    )
                })?;
                let mut account = wire.account.ok_or_else(|| {
                    RegentsAccountError::Protocol("missing account in approved poll".to_owned())
                })?;
                // Hard v1 custody invariant: force read_only = true on every linked Privy wallet.
                for w in &mut account.linked_wallets {
                    w.read_only = true;
                }
                let session_expires_at_unix = wire
                    .session_expires_at_unix
                    .unwrap_or_else(|| self.now_unix() + 30 * 86_400);

                let sealed = SealedRegentsSession {
                    version: 1,
                    device_id: device_id.clone(),
                    device_session_token,
                    session_expires_at_unix,
                    device_signing_pub_key_b64_url: pending.device_signing_pub_key_b64_url.clone(),
                    device_box_pub_key_b64_url: pending.device_box_pub_key_b64_url.clone(),
                    account: account.clone(),
                };
                self.save_sealed_session(&sealed)?;

                Ok(DeviceLinkPollStatus::Approved { device_id, account })
            }
            other => Err(RegentsAccountError::Protocol(format!(
                "unknown poll status: {other}"
            ))),
        }
    }

    /// Refreshes the linked Regents account summary & paired iOS/Web devices (`All modes` only).
    pub async fn refresh_summary(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountSummary, RegentsAccountError> {
        assert_profile_allows_regents_account(profile)?;
        let Some(mut session) = self.load_sealed_session()? else {
            return Err(RegentsAccountError::ChallengeRejected(
                "No Regents account is currently linked.".to_owned(),
            ));
        };

        let url = self.endpoint_url("/api/v1/cloak/account/summary")?;
        let resp = self
            .client
            .get(url)
            .bearer_auth(&session.device_session_token)
            .send()
            .await
            .map_err(|e| RegentsAccountError::Network(e.to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(RegentsAccountError::HttpsRequired);
        }
        if status == 401 || status == 403 {
            let _ = self.wipe_local_session();
            return Err(RegentsAccountError::ChallengeRejected(
                "Regents session was revoked; local token cleared.".to_owned(),
            ));
        }
        if status >= 400 {
            return Err(RegentsAccountError::Network(format!(
                "account/summary returned HTTP {status}"
            )));
        }

        let mut account: RegentsAccountSummary = resp
            .json()
            .await
            .map_err(|e| RegentsAccountError::Protocol(e.to_string()))?;
        for w in &mut account.linked_wallets {
            w.read_only = true;
        }
        session.account = account.clone();
        self.save_sealed_session(&session)?;
        Ok(account)
    }

    /// Disconnects the Regents account. Always wipes the local sealed session token first
    /// (guaranteeing local revocation even offline or under restricted profiles), and best-effort
    /// revokes the server token when `SecurityProfile` allows cloud integrations.
    pub async fn disconnect(&self, profile: SecurityProfile) -> Result<bool, RegentsAccountError> {
        let previous = self.load_sealed_session().ok().flatten();
        self.wipe_local_session()?;

        let mut remote_revoked = false;
        if profile.allows_cloud_integrations()
            && let Some(session) = previous
            && let Ok(url) = self.endpoint_url("/api/v1/cloak/device-link/revoke")
            && let Ok(resp) = self
                .client
                .post(url)
                .bearer_auth(&session.device_session_token)
                .send()
                .await
        {
            remote_revoked = resp.status().is_success();
        }
        Ok(remote_revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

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

    async fn spawn_mock_regents_server(state: Arc<Mutex<MockLinkState>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16_384];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let _method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let auth_token = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("authorization: bearer "))
                        .map(|l| l[22..].trim().to_owned());

                    let (status, json_body) = 'resp: {
                        let mut st = state.lock().unwrap();
                        st.request_count += 1;
                        match path {
                            "/api/v1/cloak/device-link/start" => {
                                let v: serde_json::Value =
                                    serde_json::from_str(body).unwrap_or_default();
                                let link_id = "lnk_test_001".to_owned();
                                let expires = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap()
                                    .as_secs() as i64
                                    + 300;
                                st.links.insert(
                                    link_id.clone(),
                                    MockLinkRecord {
                                        pkce_challenge: v["pkceChallengeS256"]
                                            .as_str()
                                            .unwrap_or("")
                                            .to_owned(),
                                        pub_key: v["deviceSigningPubKeyB64Url"]
                                            .as_str()
                                            .unwrap_or("")
                                            .to_owned(),
                                        approved: false,
                                        consumed: false,
                                        expires_at_unix: expires,
                                    },
                                );
                                (
                                    201,
                                    serde_json::json!({
                                        "linkId": link_id,
                                        "shortCode": "RGT-4821",
                                        "qrUrl": format!("http://127.0.0.1:{port}/link?id=lnk_test_001&c=RGT-4821"),
                                        "pollIntervalSeconds": 1,
                                        "expiresAtUnix": expires
                                    })
                                    .to_string(),
                                )
                            }
                            "/api/v1/cloak/device-link/poll" => {
                                let v: serde_json::Value =
                                    serde_json::from_str(body).unwrap_or_default();
                                let link_id = v["linkId"].as_str().unwrap_or("");
                                let verifier = v["pkceVerifier"].as_str().unwrap_or("");
                                let sig = v["deviceSignatureB64Url"].as_str().unwrap_or("");
                                let Some(rec) = st.links.get_mut(link_id) else {
                                    break 'resp (404, "{}".to_owned());
                                };
                                let pkce_ok =
                                    compute_pkce_s256_challenge(verifier) == rec.pkce_challenge;
                                let sig_ok =
                                    verify_link_poll_signature(&rec.pub_key, link_id, verifier, sig);
                                if !pkce_ok || !sig_ok {
                                    (403, serde_json::json!({"status": "denied"}).to_string())
                                } else if rec.consumed {
                                    (403, serde_json::json!({"status": "consumed"}).to_string())
                                } else if !rec.approved {
                                    (
                                        200,
                                        serde_json::json!({
                                            "status": "pending",
                                            "expiresAtUnix": rec.expires_at_unix
                                        })
                                        .to_string(),
                                    )
                                } else {
                                    rec.consumed = true;
                                    let session_expires = rec.expires_at_unix + 86_400;
                                    let tok = "clkdev_mock_secret_token_001".to_owned();
                                    st.active_tokens
                                        .insert(tok.clone(), "did:privy:test123".to_owned());
                                    (
                                        200,
                                        serde_json::json!({
                                            "status": "approved",
                                            "deviceId": "dev_mac_01",
                                            "deviceSessionToken": tok,
                                            "sessionExpiresAtUnix": session_expires,
                                            "account": {
                                                "privyUserId": "did:privy:test123",
                                                "handle": "builder.regents",
                                                "displayName": "Regents Builder",
                                                "linkedWallets": [{
                                                    "chainType": "ethereum",
                                                    "address": "0x1111111111111111111111111111111111111111",
                                                    "walletClientType": "privy",
                                                    "readOnly": false
                                                }],
                                                "linkedDevices": [{
                                                    "deviceId": "dev_ios_01",
                                                    "platform": "ios",
                                                    "label": "iPhone",
                                                    "boxPubKeyB64Url": "mockIosX25519PubKey",
                                                    "lastSeenAtUnix": 1796614700
                                                }]
                                            }
                                        })
                                        .to_string(),
                                    )
                                }
                            }
                            "/api/v1/cloak/account/summary" => {
                                if auth_token
                                    .as_deref()
                                    .is_some_and(|t| st.active_tokens.contains_key(t))
                                {
                                    (
                                        200,
                                        serde_json::json!({
                                            "privyUserId": "did:privy:test123",
                                            "handle": "builder.regents",
                                            "displayName": "Regents Builder",
                                            "linkedWallets": [{
                                                "chainType": "ethereum",
                                                "address": "0x1111111111111111111111111111111111111111",
                                                "walletClientType": "privy",
                                                "readOnly": true
                                            }],
                                            "linkedDevices": [{
                                                "deviceId": "dev_ios_01",
                                                "platform": "ios",
                                                "label": "iPhone",
                                                "boxPubKeyB64Url": "mockIosX25519PubKey",
                                                "lastSeenAtUnix": 1796614900
                                            }]
                                        })
                                        .to_string(),
                                    )
                                } else {
                                    (401, "{}".to_owned())
                                }
                            }
                            "/api/v1/cloak/device-link/revoke" => {
                                if let Some(tok) = auth_token {
                                    st.active_tokens.remove(&tok);
                                }
                                (200, serde_json::json!({"revoked": true}).to_string())
                            }
                            _ => (404, "{}".to_owned()),
                        }
                    };

                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json_body.len(),
                        json_body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn blocks_all_network_calls_under_local_only_and_anon_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(MockLinkState::default()));
        let base = spawn_mock_regents_server(state.clone()).await;
        let mgr = RegentsAccountManager::with_api_base(
            dir.path(),
            SecretStore::with_local_key_file(dir.path()),
            &base,
            true,
        )
        .unwrap();

        for blocked_profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let err = mgr
                .start_device_link(blocked_profile, "MacBook", "macos", "0.7.3")
                .await
                .unwrap_err();
            assert!(matches!(err, RegentsAccountError::ProfileBlocked(_)));
        }
        assert_eq!(
            state.lock().unwrap().request_count,
            0,
            "ZERO network requests may leave under LocalOnly or AnonCloud"
        );
    }

    #[tokio::test]
    async fn full_qr_device_link_lifecycle_enforces_pkce_ed25519_readonly_and_single_use() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(MockLinkState::default()));
        let base = spawn_mock_regents_server(state.clone()).await;
        let mut mgr = RegentsAccountManager::with_api_base(
            dir.path(),
            SecretStore::with_local_key_file(dir.path()),
            &base,
            true,
        )
        .unwrap();

        // 1. Start QR challenge under PrivateCloud ("All modes").
        let pending = mgr
            .start_device_link(SecurityProfile::PrivateCloud, "MacBook", "macos", "0.7.3")
            .await
            .unwrap();
        assert_eq!(pending.short_code, "RGT-4821");
        assert!(pending.qr_url.contains("lnk_test_001"));

        // 2. Poll before iOS/Web approves -> Pending.
        let p1 = mgr
            .poll_device_link(SecurityProfile::PrivateCloud, &pending)
            .await
            .unwrap();
        assert!(matches!(p1, DeviceLinkPollStatus::Pending { .. }));

        // 3. Simulate Regents iOS / Web Privy approval on backend.
        state
            .lock()
            .unwrap()
            .links
            .get_mut("lnk_test_001")
            .unwrap()
            .approved = true;

        // 4. Poll after approval -> Approved, token sealed, read_only forced true!
        let p2 = mgr
            .poll_device_link(SecurityProfile::PrivateCloud, &pending)
            .await
            .unwrap();
        match p2 {
            DeviceLinkPollStatus::Approved { device_id, account } => {
                assert_eq!(device_id, "dev_mac_01");
                assert_eq!(account.privy_user_id, "did:privy:test123");
                assert_eq!(account.linked_wallets.len(), 1);
                assert!(
                    account.linked_wallets[0].read_only,
                    "v1 must force linked Privy wallets read_only=true even if server omitted/false"
                );
                assert_eq!(account.linked_devices[0].platform, "ios");
            }
            other => panic!("expected Approved, got {other:?}"),
        }

        // 5. Replaying the same QR challenge MUST fail closed (`Consumed`).
        let replay = mgr
            .poll_device_link(SecurityProfile::PrivateCloud, &pending)
            .await
            .unwrap();
        assert_eq!(replay, DeviceLinkPollStatus::Consumed);

        // 6. On-disk sealed file must NEVER contain plaintext Privy token or user ID!
        let raw_disk = fs::read(dir.path().join(SESSION_FILENAME)).unwrap();
        let disk_str = String::from_utf8_lossy(&raw_disk);
        assert!(!disk_str.contains("clkdev_mock_secret_token_001"));
        assert!(!disk_str.contains("did:privy:test123"));

        // 7. Switching to LocalOnly suspends cleanly with zero network traffic.
        let st_local = mgr.status(SecurityProfile::LocalOnly).unwrap();
        assert!(st_local.connected);
        assert!(st_local.suspended_by_profile);
        let reqs_before = state.lock().unwrap().request_count;
        assert!(mgr.refresh_summary(SecurityProfile::LocalOnly).await.is_err());
        assert_eq!(state.lock().unwrap().request_count, reqs_before);

        // 8. Refresh works in PrivateCloud.
        let summary = mgr
            .refresh_summary(SecurityProfile::PrivateCloud)
            .await
            .unwrap();
        assert_eq!(summary.handle.as_deref(), Some("builder.regents"));

        // 9. Expired challenge rejected locally before touching network.
        mgr.set_clock_override_unix(Some(pending.expires_at_unix + 1));
        let exp_err = mgr
            .poll_device_link(SecurityProfile::PrivateCloud, &pending)
            .await
            .unwrap_err();
        assert!(matches!(exp_err, RegentsAccountError::ChallengeExpired));

        // 10. Disconnect revokes server token and wipes local sealed file.
        let revoked = mgr.disconnect(SecurityProfile::PrivateCloud).await.unwrap();
        assert!(revoked);
        assert!(!mgr.status(SecurityProfile::PrivateCloud).unwrap().connected);
        assert!(!dir.path().join(SESSION_FILENAME).exists());
    }

    #[test]
    fn refuses_plain_http_for_remote_regents_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let err = RegentsAccountManager::with_api_base(
            dir.path(),
            SecretStore::with_local_key_file(dir.path()),
            "http://regents.sh",
            false,
        )
        .err()
        .unwrap();
        assert!(matches!(err, RegentsAccountError::HttpsRequired));
    }
}
