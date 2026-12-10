//! Single-authority Orbio OAuth 2.1 PKCE (S256) manager with rotating refresh token
//! protection, RFC 7591 dynamic registration fallback, `GET /api/v1/key` balance inspection,
//! and separate offline `disconnect_local()` vs upstream `revoke_upstream()`.

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::Duration,
};

use chrono::{DateTime, Utc};
use rand::RngCore;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};
use zeroize::Zeroizing;

use super::{
    DEFAULT_ORBIO_CLIENT_ID, DEFAULT_ORBIO_SCOPES, ORBIO_ALLOWED_REDIRECT_URIS, ORBIO_API_V1_BASE,
    ORBIO_ISSUER, ORBIO_LOOPBACK_CALLBACK_PORT, OrbioAccountKeyInfo, OrbioConnectionState,
    OrbioConnectionStatus, OrbioError, OrbioPendingOAuth, broker::OrbioNetworkBroker,
};
use crate::{
    regents_account::generate_pkce_pair,
    security_profile::SecurityProfile,
    state::constant_time_eq,
    storage::{SecretStore, write_owner_only_atomically},
};

const SEALED_ENTROPY: &[u8] = b"sh.regents.cloak.orbio-oauth.v1";
const SESSION_FILENAME: &str = "orbio-oauth.sealed";
const PENDING_FILENAME: &str = "orbio-oauth-pending.sealed";
const PENDING_TTL_SECS: i64 = 600;
const REFRESH_LEAD_SECS: i64 = 60;

const LOOPBACK_CALLBACK_PATH: &str = "/oauth/orbio/callback";

pub(crate) fn canonical_data_dir_key(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

fn shared_refresh_lock_for(session_path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = session_path
        .parent()
        .map(canonical_data_dir_key)
        .map(|p| p.join(SESSION_FILENAME))
        .unwrap_or_else(|| session_path.to_path_buf());
    let mut g = LOCKS
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(g.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

type PendingOAuthMap = HashMap<PathBuf, Arc<Mutex<Option<OrbioPendingOAuth>>>>;

fn shared_pending_for(session_path: &Path) -> Arc<Mutex<Option<OrbioPendingOAuth>>> {
    static PENDING: OnceLock<StdMutex<PendingOAuthMap>> = OnceLock::new();
    let key = session_path
        .parent()
        .map(canonical_data_dir_key)
        .map(|p| p.join(SESSION_FILENAME))
        .unwrap_or_else(|| session_path.to_path_buf());
    let mut g = PENDING
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(g.entry(key).or_insert_with(|| Arc::new(Mutex::new(None))))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedOrbioSession {
    version: u32,
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at_unix: i64,
    granted_scopes: Vec<String>,
    refresh_uncertain: bool,
    #[serde(default)]
    revoked: bool,
    uncertain_reason: Option<String>,
    key_info: Option<OrbioAccountKeyInfo>,
}

pub struct OrbioOAuthManager {
    session_path: PathBuf,
    secret_store: SecretStore,
    broker: OrbioNetworkBroker,
    issuer_base: String,
    api_v1_base: String,
    client_id: String,
    pending: Arc<Mutex<Option<OrbioPendingOAuth>>>,
    /// Single serialized refresh authority: shared process-wide per `session_path` so rotating
    /// refresh tokens are NEVER replayed concurrently and new tokens are durably persisted
    /// before releasing the lock.
    refresh_lock: Arc<Mutex<()>>,
}

impl OrbioOAuthManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_broker(data_dir, OrbioNetworkBroker::new(None))
    }

    pub fn with_broker(data_dir: PathBuf, broker: OrbioNetworkBroker) -> Self {
        let secret_store = SecretStore::new(data_dir.clone());
        let session_path = data_dir.join(SESSION_FILENAME);
        let pending = shared_pending_for(&session_path);
        let refresh_lock = shared_refresh_lock_for(&session_path);
        Self {
            session_path,
            secret_store,
            broker,
            issuer_base: ORBIO_ISSUER.to_string(),
            api_v1_base: ORBIO_API_V1_BASE.to_string(),
            client_id: DEFAULT_ORBIO_CLIENT_ID.to_string(),
            pending,
            refresh_lock,
        }
    }

    #[cfg(test)]
    pub fn with_endpoints(data_dir: PathBuf, issuer_base: String, api_v1_base: String) -> Self {
        let mut mgr = Self::new(data_dir);
        mgr.issuer_base = issuer_base.trim_end_matches('/').to_string();
        mgr.api_v1_base = api_v1_base.trim_end_matches('/').to_string();
        mgr
    }

    pub fn client_id(&self) -> &str { &self.client_id }

    fn http_client(&self, via_tor: bool) -> Result<Client, OrbioError> {
        self.broker.build_http_client(via_tor)
    }

    fn pending_path(&self) -> PathBuf { self.session_path.with_file_name(PENDING_FILENAME) }
    fn save_pending(&self, pending: &OrbioPendingOAuth) {
        #[derive(Serialize)]
        struct SealedPending<'a> {
            state: &'a str, redirect_uri: &'a str, auth_url: &'a str,
            requested_scopes: &'a [String], expires_at_unix: i64, pkce_verifier: &'a str,
        }
        let rec = SealedPending {
            state: &pending.state, redirect_uri: &pending.redirect_uri, auth_url: &pending.auth_url,
            requested_scopes: &pending.requested_scopes, expires_at_unix: pending.expires_at_unix,
            pkce_verifier: &pending.pkce_verifier,
        };
        if let Ok(plain) = serde_json::to_vec(&rec) && let Ok(sealed) = self.secret_store.protect(&plain, SEALED_ENTROPY) {
            let _ = write_owner_only_atomically(&self.pending_path(), &sealed);
        }
    }
    fn load_pending_from_disk(&self) -> Option<OrbioPendingOAuth> {
        #[derive(Deserialize)]
        struct SealedPendingOwned {
            state: String, redirect_uri: String, auth_url: String,
            requested_scopes: Vec<String>, expires_at_unix: i64, pkce_verifier: String,
        }
        let raw = fs::read(self.pending_path()).ok()?;
        let plain = self.secret_store.unprotect(&raw, SEALED_ENTROPY).ok()?;
        let rec: SealedPendingOwned = serde_json::from_slice(&plain).ok()?;
        Some(OrbioPendingOAuth {
            state: rec.state, redirect_uri: rec.redirect_uri, auth_url: rec.auth_url,
            requested_scopes: rec.requested_scopes, expires_at_unix: rec.expires_at_unix,
            pkce_verifier: Zeroizing::new(rec.pkce_verifier),
        })
    }
    fn clear_pending_disk(&self) { let _ = fs::remove_file(self.pending_path()); }

    fn load_session(&self) -> Result<Option<SealedOrbioSession>, OrbioError> {
        let raw = match fs::read(&self.session_path) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(OrbioError::Io(e)),
        };
        let plain = self.secret_store.unprotect(&raw, SEALED_ENTROPY)?;
        let sess: SealedOrbioSession = serde_json::from_slice(&plain)
            .map_err(|e| OrbioError::OAuthFailed(format!("corrupt sealed Orbio session: {e}")))?;
        Ok(Some(sess))
    }

    fn save_session(&self, sess: &SealedOrbioSession) -> Result<(), OrbioError> {
        let plain = serde_json::to_vec(sess)
            .map_err(|e| OrbioError::OAuthFailed(format!("serialize session: {e}")))?;
        let sealed = self.secret_store.protect(&plain, SEALED_ENTROPY)?;
        write_owner_only_atomically(&self.session_path, &sealed)?;
        Ok(())
    }

    /// Secret-free connection status safe for Swift / Tauri UIs and logs.
    pub fn status(&self, profile: SecurityProfile) -> OrbioConnectionStatus {
        let allowed = profile == SecurityProfile::PrivateCloud;
        let notice = (!allowed).then(|| profile.refusal_message("Orbio"));
        match self.load_session() {
            Ok(Some(sess)) => {
                let state = if sess.revoked {
                    OrbioConnectionState::Revoked
                } else if sess.refresh_uncertain {
                    OrbioConnectionState::RefreshUncertain
                } else if !allowed {
                    OrbioConnectionState::SuspendedByProfile
                } else {
                    OrbioConnectionState::Connected
                };
                OrbioConnectionStatus {
                    state,
                    allowed_in_current_profile: allowed,
                    profile_notice: notice,
                    client_id: sess.client_id,
                    granted_scopes: sess.granted_scopes,
                    expires_at_unix: Some(sess.expires_at_unix),
                    key_info: sess.key_info,
                    uncertain_reason: sess.uncertain_reason,
                }
            }
            _ => OrbioConnectionStatus {
                state: OrbioConnectionState::Disconnected,
                allowed_in_current_profile: allowed,
                profile_notice: notice,
                client_id: self.client_id.clone(),
                granted_scopes: Vec::new(),
                expires_at_unix: None,
                key_info: None,
                uncertain_reason: None,
            },
        }
    }

    pub fn has_scope(&self, scope: &str) -> bool {
        self.load_session()
            .ok()
            .flatten()
            .is_some_and(|s| s.granted_scopes.iter().any(|g| g == scope))
    }

    /// Starts a browser PKCE S256 authorization flow. Rejects restricted security profiles and
    /// unapproved redirect URIs (Orbio enforces exact redirect URI matching).
    pub async fn start_oauth(
        &self,
        profile: SecurityProfile,
        redirect_uri: &str,
        extra_scopes: &[String],
        now: DateTime<Utc>,
    ) -> Result<OrbioPendingOAuth, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }
        if !ORBIO_ALLOWED_REDIRECT_URIS.contains(&redirect_uri) {
            return Err(OrbioError::OAuthFailed(format!(
                "Redirect URI '{redirect_uri}' is not in Cloak's exact registered Orbio redirect URI list."
            )));
        }

        let (verifier, challenge) =
            generate_pkce_pair().map_err(|e| OrbioError::OAuthFailed(e.to_string()))?;
        let mut raw_state = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut raw_state);
        let state = hex::encode(raw_state);

        let mut scopes: Vec<String> = DEFAULT_ORBIO_SCOPES.iter().map(|s| (*s).to_string()).collect();
        for s in extra_scopes {
            let trimmed = s.trim();
            if !trimmed.is_empty() && !scopes.iter().any(|e| e == trimmed) {
                scopes.push(trimmed.to_string());
            }
        }
        let scope_str = scopes.join(" ");

        let mut auth_url = Url::parse(&format!("{}/oauth/authorize", self.issuer_base))
            .map_err(|e| OrbioError::OAuthFailed(e.to_string()))?;
        auth_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", &scope_str)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");

        let pending = OrbioPendingOAuth {
            state,
            redirect_uri: redirect_uri.to_string(),
            auth_url: auth_url.to_string(),
            requested_scopes: scopes,
            expires_at_unix: now.timestamp() + PENDING_TTL_SECS,
            pkce_verifier: verifier,
        };
        *self.pending.lock().await = Some(pending.clone());
        self.save_pending(&pending);
        Ok(pending)
    }

    /// Completes OAuth PKCE callback: requires RFC 9207 `iss` (Orbio advertises
    /// `authorization_response_iss_parameter_supported: true`), verifies constant-time `state`
    /// and single-use expiry, exchanges the authorization code over the brokered HTTP transport,
    /// saves the sealed session atomically, and immediately inspects `GET /api/v1/key`.
    pub async fn complete_oauth(
        &self,
        profile: SecurityProfile,
        returned_state: &str,
        code: &str,
        returned_iss: Option<&str>,
        via_tor: bool,
        now: DateTime<Utc>,
    ) -> Result<OrbioConnectionStatus, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }
        let iss = returned_iss
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                OrbioError::OAuthFailed(format!(
                    "OAuth callback missing required RFC 9207 issuer ('iss') parameter (expected '{}').",
                    self.issuer_base
                ))
            })?;
        if iss.trim_end_matches('/') != self.issuer_base {
            return Err(OrbioError::OAuthFailed(format!(
                "OAuth issuer mismatch: expected '{}', got '{iss}'.",
                self.issuer_base
            )));
        }

        let code = code.trim();
        if code.is_empty() {
            return Err(OrbioError::OAuthFailed("Missing OAuth authorization code.".into()));
        }

        // Validate transport (including fail-closed Tor proxy check) BEFORE consuming the single-use
        // PKCE challenge so a local preflight failure never destroys an active sign-in session.
        let client = self.http_client(via_tor)?;

        let pending = {
            let mut guard = self.pending.lock().await;
            if guard.is_none() { *guard = self.load_pending_from_disk(); }
            let Some(p) = guard.as_ref() else {
                return Err(OrbioError::OAuthFailed("No active Orbio sign-in session (sign-in expired or already used). Click Connect Orbio… to try again.".into()));
            };
            if now.timestamp() > p.expires_at_unix {
                *guard = None;
                self.clear_pending_disk();
                return Err(OrbioError::OAuthFailed("Orbio sign-in challenge expired; click Connect Orbio… to try again.".into()));
            }
            if !constant_time_eq(p.state.as_bytes(), returned_state.as_bytes()) {
                return Err(OrbioError::OAuthFailed("Orbio OAuth state mismatch (CSRF check failed).".into()));
            }
            // Consume single-use challenge immediately before transmitting the code.
            self.clear_pending_disk();
            guard.take().unwrap()
        };
        let token_url = format!("{}/api/oauth/token", self.issuer_base);
        let resp = client
            .post(&token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", self.client_id.as_str()),
                ("code", code),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("code_verifier", pending.pkce_verifier.as_str()),
            ])
            .send()
            .await
            .map_err(|e| OrbioError::OAuthFailed(format!("token exchange failed: {e}")))?;

        let status = resp.status().as_u16();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| OrbioError::OAuthFailed(format!("invalid token JSON: {e}")))?;
        if !(200..300).contains(&status) {
            let msg = body.get("error_description").or_else(|| body.get("error")).and_then(Value::as_str).unwrap_or("token exchange rejected");
            return Err(OrbioError::OAuthFailed(format!("HTTP {status}: {msg}")));
        }

        let access_token = body.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty())
            .ok_or_else(|| OrbioError::OAuthFailed("token response missing access_token".into()))?;
        let refresh_token = body.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty())
            .ok_or_else(|| OrbioError::OAuthFailed("token response missing refresh_token".into()))?;
        let expires_in = body.get("expires_in").and_then(Value::as_i64).unwrap_or(3600).max(60);
        let granted_scopes = body
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| s.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .unwrap_or(pending.requested_scopes);

        let key_info = self.fetch_key_info_with_token(access_token, via_tor).await.ok();
        let _guard = self.refresh_lock.lock().await;
        let session = SealedOrbioSession {
            version: 1,
            client_id: self.client_id.clone(),
            access_token: access_token.to_string(),
            refresh_token: refresh_token.to_string(),
            expires_at_unix: now.timestamp() + expires_in,
            granted_scopes,
            refresh_uncertain: false,
            revoked: false,
            uncertain_reason: None,
            key_info,
        };
        self.save_session(&session)?;
        Ok(self.status(profile))
    }

    /// Returns a current OAuth access token through Cloak's single serialized refresh authority.
    /// - Refuses immediately if `Revoked` or `RefreshUncertain` (never replays a rotated refresh token).
    /// - Requires a fresh replacement `refresh_token` and persists it atomically BEFORE releasing the lock.
    /// - Transitions to `Revoked` on `invalid_grant` / `401`, and `RefreshUncertain` on network/5xx/truncated replies.
    pub async fn access_token(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
        now: DateTime<Utc>,
    ) -> Result<Zeroizing<String>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }

        let _guard = self.refresh_lock.lock().await;
        let mut sess = self.load_session()?.ok_or(OrbioError::NotConnected)?;
        if sess.revoked {
            return Err(OrbioError::OAuthFailed(
                sess.uncertain_reason
                    .unwrap_or_else(|| "Orbio session was revoked upstream; reconnect your account.".into()),
            ));
        }
        if sess.refresh_uncertain {
            return Err(OrbioError::RefreshUncertain(
                sess.uncertain_reason.unwrap_or_else(|| "previous refresh response was lost".into()),
            ));
        }
        if now.timestamp() + REFRESH_LEAD_SECS < sess.expires_at_unix {
            return Ok(Zeroizing::new(sess.access_token));
        }

        // Validate HTTP client (including fail-closed Tor qualification) BEFORE marking session uncertain
        // so a missing local Tor proxy never permanently bricks a valid refresh token.
        let client = self.http_client(via_tor)?;

        // Persist uncertainty marker BEFORE dispatching rotating refresh so a crash mid-flight
        // cannot replay the old refresh token on next launch.
        let old_refresh = Zeroizing::new(sess.refresh_token.clone());
        sess.refresh_uncertain = true;
        sess.uncertain_reason = Some("Token refresh interrupted before replacement token was saved.".into());
        self.save_session(&sess)?;

        let token_url = format!("{}/api/oauth/token", self.issuer_base);
        let resp = match client
            .post(&token_url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", sess.client_id.as_str()),
                ("refresh_token", old_refresh.as_str()),
            ])
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                sess.uncertain_reason = Some(format!("Network error during refresh: {e}"));
                let _ = self.save_session(&sess);
                return Err(OrbioError::RefreshUncertain(format!("network error: {e}")));
            }
        };

        let status = resp.status().as_u16();
        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                sess.uncertain_reason = Some(format!("Truncated refresh response: {e}"));
                let _ = self.save_session(&sess);
                return Err(OrbioError::RefreshUncertain(format!("truncated response: {e}")));
            }
        };

        if !(200..300).contains(&status) {
            let err_code = body.get("error").and_then(Value::as_str).unwrap_or("");
            let err_msg = body
                .get("error_description")
                .or_else(|| body.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("refresh rejected");
            if err_code.eq_ignore_ascii_case("invalid_grant") || status == 401 {
                sess.revoked = true;
                sess.refresh_uncertain = false;
                sess.uncertain_reason = Some(format!("Orbio session revoked (HTTP {status}: {err_msg}). Reconnect your account."));
                let _ = self.save_session(&sess);
                return Err(OrbioError::OAuthFailed(format!(
                    "Orbio session revoked (HTTP {status}: {err_msg}). Reconnect your account."
                )));
            }
            sess.uncertain_reason = Some(format!("HTTP {status}: {err_msg}"));
            let _ = self.save_session(&sess);
            return Err(OrbioError::RefreshUncertain(format!("HTTP {status}: {err_msg}")));
        }

        let Some(new_access) = body.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            sess.uncertain_reason = Some("Refresh response missing access_token.".into());
            let _ = self.save_session(&sess);
            return Err(OrbioError::RefreshUncertain("refresh response missing access_token".into()));
        };
        let Some(new_refresh) = body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && *s != old_refresh.as_str())
        else {
            sess.uncertain_reason = Some(
                "Refresh response omitted a rotated single-use refresh_token; refusing to retain consumed token.".into(),
            );
            let _ = self.save_session(&sess);
            return Err(OrbioError::RefreshUncertain(
                "refresh response missing rotated refresh_token".into(),
            ));
        };
        let expires_in = body.get("expires_in").and_then(Value::as_i64).unwrap_or(3600).max(60);

        sess.access_token = new_access.to_string();
        sess.refresh_token = new_refresh.to_string();
        sess.expires_at_unix = now.timestamp() + expires_in;
        sess.refresh_uncertain = false;
        sess.revoked = false;
        sess.uncertain_reason = None;
        if let Some(scope_str) = body.get("scope").and_then(Value::as_str) {
            let parsed: Vec<String> = scope_str.split_whitespace().map(str::to_string).collect();
            if !parsed.is_empty() {
                sess.granted_scopes = parsed;
            }
        }
        // Atomic persist BEFORE releasing refresh_lock.
        self.save_session(&sess)?;
        Ok(Zeroizing::new(sess.access_token))
    }

    pub async fn refresh_key_info(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
        now: DateTime<Utc>,
    ) -> Result<OrbioAccountKeyInfo, OrbioError> {
        let token = self.access_token(profile, via_tor, now).await?;
        let info = self.fetch_key_info_with_token(&token, via_tor).await?;
        let _guard = self.refresh_lock.lock().await;
        if let Ok(Some(mut sess)) = self.load_session() {
            sess.key_info = Some(info.clone());
            let _ = self.save_session(&sess);
        }
        Ok(info)
    }

    async fn fetch_key_info_with_token(
        &self,
        access_token: &str,
        via_tor: bool,
    ) -> Result<OrbioAccountKeyInfo, OrbioError> {
        let client = self.http_client(via_tor)?;
        let resp = client
            .get(format!("{}/key", self.api_v1_base))
            .header("authorization", format!("Bearer {access_token}"))
            .send()
            .await
            .map_err(|e| OrbioError::UpstreamError {
                status: 502,
                code: "key_info_network".into(),
                message: e.to_string(),
                retryable: true,
            })?;
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.map_err(|e| OrbioError::UpstreamError {
            status,
            code: "key_info_parse".into(),
            message: e.to_string(),
            retryable: false,
        })?;
        if !(200..300).contains(&status) {
            return Err(OrbioError::UpstreamError {
                status,
                code: "key_info_rejected".into(),
                message: v.to_string(),
                retryable: false,
            });
        }
        Ok(parse_orbio_key_info(&v))
    }

    fn delete_session_file(&self) -> Result<(), OrbioError> {
        match fs::remove_file(&self.session_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(OrbioError::Io(e)),
        }
    }

    /// Offline local disconnect: serializes against `refresh_lock` so an in-flight refresh cannot
    /// re-create the sealed file, then wipes sealed credentials on this device without network calls.
    pub async fn disconnect_local(&self) -> Result<(), OrbioError> {
        let _guard = self.refresh_lock.lock().await;
        *self.pending.lock().await = None;
        self.delete_session_file()
    }

    /// Upstream revocation (`POST /api/oauth/revoke`) serialized under `refresh_lock`, checking
    /// HTTP 2xx responses, followed by local sealed credential wipe.
    pub async fn revoke_upstream(&self, profile: SecurityProfile, via_tor: bool) -> Result<bool, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }
        let _guard = self.refresh_lock.lock().await;
        *self.pending.lock().await = None;
        let revoked = if let Some(sess) = self.load_session()? {
            let client = self.http_client(via_tor)?;
            let revoke_url = format!("{}/api/oauth/revoke", self.issuer_base);
            let mut ok = true;
            for (tok, hint) in [
                (sess.refresh_token.as_str(), "refresh_token"),
                (sess.access_token.as_str(), "access_token"),
            ] {
                if !tok.is_empty() {
                    let res = client
                        .post(&revoke_url)
                        .form(&[
                            ("client_id", sess.client_id.as_str()),
                            ("token", tok),
                            ("token_type_hint", hint),
                        ])
                        .send()
                        .await;
                    match res {
                        Ok(r) if r.status().is_success() => {}
                        _ => ok = false,
                    }
                }
            }
            ok
        } else {
            false
        };
        self.delete_session_file()?;
        Ok(revoked)
    }

    /// RFC 7591 dynamic public-client registration fallback (when a custom issuer requires registration).
    pub async fn register_dynamic_client(
        &self,
        profile: SecurityProfile,
        client_name: &str,
        via_tor: bool,
    ) -> Result<String, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }
        let client = self.http_client(via_tor)?;
        let resp = client
            .post(format!("{}/api/oauth/register", self.issuer_base))
            .json(&json!({
                "client_name": client_name,
                "redirect_uris": ORBIO_ALLOWED_REDIRECT_URIS,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            }))
            .send()
            .await
            .map_err(|e| OrbioError::OAuthFailed(format!("RFC 7591 registration failed: {e}")))?;
        let status = resp.status().as_u16();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| OrbioError::OAuthFailed(format!("RFC 7591 parse failed: {e}")))?;
        if !(200..300).contains(&status) {
            return Err(OrbioError::OAuthFailed(format!("RFC 7591 HTTP {status}: {body}")));
        }
        body.get("client_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| OrbioError::OAuthFailed("RFC 7591 response missing client_id".into()))
    }

    /// Binds `127.0.0.1:17659` synchronously BEFORE launching the user's browser so fast redirects
    /// never race ahead of listener setup.
    pub async fn bind_loopback_callback() -> Result<TcpListener, OrbioError> {
        TcpListener::bind(("127.0.0.1", ORBIO_LOOPBACK_CALLBACK_PORT))
            .await
            .map_err(|e| {
                OrbioError::OAuthFailed(format!(
                    "Failed to bind localhost:{ORBIO_LOOPBACK_CALLBACK_PORT}: {e}"
                ))
            })
    }

    /// Accepts connections on a pre-bound loopback listener until `/oauth/orbio/callback` arrives
    /// or `timeout` elapses, ignoring stray browser requests such as `/favicon.ico` or preconnects.
    pub async fn await_loopback_callback_on(
        listener: TcpListener,
        timeout: Duration,
    ) -> Result<(String, String, Option<String>), OrbioError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(OrbioError::OAuthFailed(
                    "Timed out waiting for Orbio browser callback.".into(),
                ));
            }
            let (mut stream, _) = tokio::time::timeout(remaining, listener.accept())
                .await
                .map_err(|_| {
                    OrbioError::OAuthFailed("Timed out waiting for Orbio browser callback.".into())
                })?
                .map_err(|e| OrbioError::OAuthFailed(format!("Callback accept failed: {e}")))?;

            let mut buf = [0u8; 8192];
            let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => n,
                _ => continue,
            };
            let req_line = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            let mut parts = req_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("/");
            let Ok(parsed) =
                Url::parse(&format!("http://localhost:{ORBIO_LOOPBACK_CALLBACK_PORT}{target}"))
            else {
                let _ = stream
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            };
            if method != "GET" || parsed.path() != LOOPBACK_CALLBACK_PATH {
                let _ = stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }

            let mut code = None;
            let mut state = None;
            let mut iss = None;
            let mut err = None;
            for (k, v) in parsed.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "iss" => iss = Some(v.into_owned()),
                    "error" => err = Some(v.into_owned()),
                    _ => {}
                }
            }
            let html = if err.is_some() {
                "<html><body><h3>Orbio sign-in cancelled.</h3><p>You can close this tab and return to Regents Cloak.</p></body></html>"
            } else {
                "<html><body><h3>Orbio connected to Regents Cloak.</h3><p>You can close this tab and return to Cloak.</p></body></html>"
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            if let Some(e) = err {
                return Err(OrbioError::OAuthFailed(format!("Authorization denied: {e}")));
            }
            return match (code, state) {
                (Some(c), Some(s)) => Ok((c, s, iss)),
                _ => Err(OrbioError::OAuthFailed("Callback missing code or state parameters.".into())),
            };
        }
    }

    /// Listens on `127.0.0.1:17659` (`http://localhost:17659/oauth/orbio/callback`) for desktop
    /// loopback OAuth callbacks on Windows/Linux (or macOS fallback), returning `(code, state, iss)`.
    pub async fn await_loopback_callback(
        timeout: Duration,
    ) -> Result<(String, String, Option<String>), OrbioError> {
        let listener = Self::bind_loopback_callback().await?;
        Self::await_loopback_callback_on(listener, timeout).await
    }
}

pub fn parse_orbio_key_info(v: &Value) -> OrbioAccountKeyInfo {
    let d = v.get("data").unwrap_or(v);
    let num = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| d.get(*k).and_then(Value::as_f64).filter(|x| x.is_finite()))
    };
    let app_fee_bps = d
        .get("app")
        .and_then(|a| a.get("fee_bps").or_else(|| a.get("feeBps")))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let scopes = d
        .get("scopes")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    OrbioAccountKeyInfo {
        balance_usd: num(&["balance_usd", "balance", "remaining", "credits"]),
        usage_usd: num(&["usage_usd", "usage"]),
        limit_usd: num(&["limit_usd", "limit"]),
        app_fee_bps,
        label: d.get("label").and_then(Value::as_str).map(str::to_string),
        scopes,
        checked_at: Utc::now(),
    }
}
