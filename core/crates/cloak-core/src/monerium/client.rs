//! Typed Monerium API v2 HTTP client & OAuth 2.0 PKCE (S256) session manager.
//!
//! Security invariants:
//! - Every request carries `Accept: application/vnd.monerium.api-v2+json`.
//! - Built strictly via `TorSocksResolver::build_http_client` (`no_proxy()`, `redirect::Policy::none()`,
//!   isolated Tor SOCKS5h credentials when Tor is active) — never raw `reqwest::Client::new()`.
//! - OAuth access/refresh tokens and PKCE verifiers are sealed via `SecretStore` (macOS Keychain /
//!   Windows DPAPI / Linux Secret Service) under `monerium/` — zero plaintext secrets on disk,
//!   and raw tokens are NEVER returned in any status DTO or error string.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rand::RngCore;
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::app_platform::OwnerOnlyJournal;
use crate::monerium::policy::{
    MONERIUM_API_V2_ACCEPT, MONERIUM_MAX_RESPONSE_BYTES, evaluate_monerium_egress,
    validate_monerium_api_url,
};
use crate::monerium::types::{
    MONERIUM_OWNERSHIP_MESSAGE, MoneriumAuthContext, MoneriumBalance, MoneriumChain,
    MoneriumCounterpart, MoneriumCounterpartDetails, MoneriumCounterpartIdentifier,
    MoneriumEnvironment, MoneriumError, MoneriumIban, MoneriumOrder, MoneriumOrderKind,
    MoneriumOrderState, MoneriumProfileSummary, MoneriumRecipientKind,
    build_counterpart_details_json, format_eur_decimal, parse_eur_to_cents,
    validate_and_normalize_iban, validate_evm_address,
};
use crate::regents_account::generate_pkce_pair;
use crate::security_profile::SecurityProfile;
use crate::state::constant_time_eq;
use crate::storage::{PathKeyedCache, SecretStore, remove_file_if_exists};
use crate::taskmarket_tempo::TorSocksResolver;

pub const MONERIUM_LOOPBACK_CALLBACK_PORT: u16 = 47_814;
pub const MONERIUM_LOOPBACK_REDIRECT_URI: &str = "http://127.0.0.1:47814/oauth/monerium/callback";
pub const MONERIUM_CLOAK_REDIRECT_URI: &str = "cloak://oauth/monerium/callback";
pub const MONERIUM_CONFIG_SCHEMA_VERSION: u32 = 1;
pub const MONERIUM_SANDBOX_CLIENT_ID_ENV: &str = "CLOAK_MONERIUM_SANDBOX_CLIENT_ID";
pub const MONERIUM_PRODUCTION_CLIENT_ID_ENV: &str = "CLOAK_MONERIUM_PRODUCTION_CLIENT_ID";

fn default_use_tor() -> bool {
    true
}

/// Persisted non-secret per-environment Monerium OAuth PKCE client configuration.
/// Never stores client secrets or bearer tokens (PKCE public client only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumConfig {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production_client_id: Option<String>,
    /// Explicit per-rail Tor preference (defaults to `true`, strictly independent of AI tokenTor).
    /// When `true`, missing/dropped Tor blocks with `tor_not_running` (zero silent downgrade).
    #[serde(default = "default_use_tor")]
    pub use_tor: bool,
}

impl Default for MoneriumConfig {
    fn default() -> Self {
        Self {
            schema_version: MONERIUM_CONFIG_SCHEMA_VERSION,
            sandbox_client_id: None,
            production_client_id: None,
            use_tor: true,
        }
    }
}

impl MoneriumConfig {
    pub fn client_id_for(&self, env: MoneriumEnvironment) -> Option<&str> {
        match env {
            MoneriumEnvironment::Sandbox => self.sandbox_client_id.as_deref(),
            MoneriumEnvironment::Production => self.production_client_id.as_deref(),
        }
        .map(str::trim)
        .filter(|s| !s.is_empty())
    }
}

/// Returns a compile-time or runtime-environment public PKCE `client_id` for `env`, if provided.
pub fn env_or_bundled_monerium_client_id(
    env: MoneriumEnvironment,
) -> Option<(String, &'static str)> {
    let var_name = match env {
        MoneriumEnvironment::Sandbox => MONERIUM_SANDBOX_CLIENT_ID_ENV,
        MoneriumEnvironment::Production => MONERIUM_PRODUCTION_CLIENT_ID_ENV,
    };
    if let Ok(raw) = std::env::var(var_name)
        && let Ok(valid) = validate_monerium_client_id(&raw)
    {
        return Some((valid, "env"));
    }
    let bundled = match env {
        MoneriumEnvironment::Sandbox => option_env!("CLOAK_MONERIUM_SANDBOX_CLIENT_ID"),
        MoneriumEnvironment::Production => option_env!("CLOAK_MONERIUM_PRODUCTION_CLIENT_ID"),
    };
    bundled
        .and_then(|raw| validate_monerium_client_id(raw).ok())
        .map(|valid| (valid, "bundled"))
}

/// Side-effect-free resolution of the active OAuth PKCE `client_id` and its source
/// (`"custom"`, `"env"`, or `"bundled"`).
pub fn resolved_monerium_client_id(
    data_dir: &Path,
    env: MoneriumEnvironment,
) -> Option<(String, &'static str)> {
    if let Ok(cfg) = load_monerium_config_read_only(data_dir)
        && let Some(cid) = cfg.client_id_for(env)
        && let Ok(valid) = validate_monerium_client_id(cid)
    {
        return Some((valid, "custom"));
    }
    env_or_bundled_monerium_client_id(env)
}

/// Field-scoped atomic update of Monerium's explicit Tor routing preference.
pub fn save_monerium_use_tor(
    data_dir: &Path,
    use_tor: bool,
) -> Result<MoneriumConfig, MoneriumError> {
    let store = OwnerOnlyJournal::<MoneriumConfig>::new(default_monerium_config_path(data_dir));
    let (updated, ()) = store.mutate_typed(
        |cfg| {
            cfg.schema_version = MONERIUM_CONFIG_SCHEMA_VERSION;
            cfg.use_tor = use_tor;
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

pub fn default_monerium_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("monerium").join("config.json")
}

/// Validates a user-supplied Monerium OAuth PKCE public `client_id` (never a secret).
pub fn validate_monerium_client_id(raw: &str) -> Result<String, MoneriumError> {
    let trimmed = raw.trim();
    if trimmed.len() < 3 || trimmed.len() > 128 {
        return Err(MoneriumError::InvalidInput(
            "Monerium OAuth client_id must be 3–128 characters.".into(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(MoneriumError::InvalidInput(
            "Monerium OAuth client_id may only contain ASCII letters, digits, '-', '_', or '.'."
                .into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Strictly side-effect-free read of persisted Monerium OAuth client configuration.
pub fn load_monerium_config_read_only(data_dir: &Path) -> Result<MoneriumConfig, MoneriumError> {
    OwnerOnlyJournal::<MoneriumConfig>::new(default_monerium_config_path(data_dir))
        .load_read_only()
        .map_err(|e| MoneriumError::StorageError(e.to_string()))
}

/// Field-scoped atomic update of the user-supplied Monerium OAuth `client_id` for `env`.
pub fn save_monerium_client_id(
    data_dir: &Path,
    env: MoneriumEnvironment,
    client_id: Option<&str>,
) -> Result<MoneriumConfig, MoneriumError> {
    let validated = match client_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_monerium_client_id(raw)?),
        None => None,
    };
    let store = OwnerOnlyJournal::<MoneriumConfig>::new(default_monerium_config_path(data_dir));
    let (updated, ()) = store.mutate_typed(
        |cfg| {
            cfg.schema_version = MONERIUM_CONFIG_SCHEMA_VERSION;
            match env {
                MoneriumEnvironment::Sandbox => cfg.sandbox_client_id = validated,
                MoneriumEnvironment::Production => cfg.production_client_id = validated,
            }
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

const SEALED_ENTROPY: &[u8] = b"sh.regents.cloak.monerium-oauth.v2";
const PENDING_TTL_SECS: i64 = 600;
const REFRESH_LEAD_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const LOOPBACK_CALLBACK_PATH: &str = "/oauth/monerium/callback";

// One connection per data directory and environment, shared by all windows.
struct Connection {
    revision: Mutex<u64>,
    refresh: Semaphore,
}

impl Connection {
    fn revision(&self) -> std::sync::MutexGuard<'_, u64> {
        self.revision.lock().expect("Monerium connection")
    }

    fn changed() -> MoneriumError {
        MoneriumError::OAuthError("Monerium connection changed. Reopen the account.".into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct SealedMoneriumPending {
    #[zeroize(skip)]
    environment: MoneriumEnvironment,
    client_id: String,
    state: String,
    redirect_uri: String,
    code_verifier: String,
    expires_at_unix: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct SealedMoneriumSession {
    version: u32,
    #[zeroize(skip)]
    environment: MoneriumEnvironment,
    client_id: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at_unix: i64,
    #[serde(default)]
    #[zeroize(skip)]
    auth_context: Option<MoneriumAuthContext>,
}

/// Public, secret-free OAuth authorization start response returned to desktop shells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumOAuthStart {
    pub environment: MoneriumEnvironment,
    pub auth_url: String,
    pub state: String,
    pub redirect_uri: String,
    pub expires_at_unix: i64,
}

/// Public, secret-free session status safe for UI, FFI, Tauri IPC, and MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumSessionStatus {
    #[serde(skip)]
    pub revision: u64,
    pub environment: MoneriumEnvironment,
    pub connected: bool,
    pub has_pending_oauth: bool,
    pub client_id: String,
    pub expires_at_unix: Option<i64>,
    pub user_id: Option<String>,
    pub email: Option<String>,
    pub name: Option<String>,
    pub default_profile: Option<String>,
    pub profile_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumSyncSnapshot {
    pub environment: MoneriumEnvironment,
    pub auth_context: Option<MoneriumAuthContext>,
    pub ibans: Vec<MoneriumIban>,
    pub balances: Vec<MoneriumBalance>,
    pub orders: Vec<MoneriumOrder>,
    pub synced_at: String,
}

/// Shared Cloak posture context passed into Monerium API client operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoneriumCallPosture {
    pub profile: SecurityProfile,
    pub offline_enforced: bool,
    pub prefer_tor: bool,
    pub production_opted_in: bool,
}

/// Request parameters for starting a PKCE OAuth flow.
#[derive(Debug, Clone, Default)]
pub struct StartOAuthRequest<'a> {
    pub client_id: Option<&'a str>,
    pub redirect_uri: Option<&'a str>,
    pub prefill_email: Option<&'a str>,
    pub skip_kyc_sandbox: bool,
}

/// Request parameters for submitting a signed outgoing SEPA redeem order.
#[derive(Debug, Clone)]
pub struct SubmitRedeemOrderRequest<'a> {
    pub chain: MoneriumChain,
    pub address: &'a str,
    pub amount_cents: u64,
    pub recipient_iban: &'a str,
    pub recipient_name: &'a str,
    pub recipient_kind: MoneriumRecipientKind,
    pub recipient_country: Option<&'a str>,
    pub memo: Option<&'a str>,
    pub message: &'a str,
    pub signature: &'a str,
}

#[derive(Debug, Clone, Deserialize)]
struct TokenExchangeResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

pub struct MoneriumClient {
    data_dir: PathBuf,
    environment: MoneriumEnvironment,
    secret_store: SecretStore,
    tor: Arc<TorSocksResolver>,
    api_base: String,
    loopback_override_origin: Option<String>,
    connection: Arc<Connection>,
}

impl MoneriumClient {
    pub fn new(
        data_dir: PathBuf,
        environment: MoneriumEnvironment,
        tor_socks_proxy: Option<String>,
    ) -> Self {
        let session_path = Self::session_path_for(&data_dir, environment);
        static CONNECTIONS: PathKeyedCache<Connection> = PathKeyedCache::new();
        let connection = CONNECTIONS.get_or_init(&session_path, || Connection {
            revision: Mutex::new(0),
            refresh: Semaphore::new(1),
        });
        Self {
            secret_store: SecretStore::new(data_dir.clone()),
            data_dir,
            environment,
            tor: Arc::new(TorSocksResolver::new(tor_socks_proxy)),
            api_base: environment.api_base().to_string(),
            loopback_override_origin: None,
            connection,
        }
    }

    /// Test-only loopback override pointing strictly to `http://127.0.0.1:<port>`.
    pub fn with_loopback_base(
        data_dir: PathBuf,
        environment: MoneriumEnvironment,
        loopback_base: String,
    ) -> Result<Self, MoneriumError> {
        let parsed = Url::parse(loopback_base.trim())
            .map_err(|_| MoneriumError::DisallowedUrl("invalid loopback test URL".into()))?;
        if parsed.scheme() != "http" || parsed.host_str() != Some("127.0.0.1") {
            return Err(MoneriumError::DisallowedUrl(
                "test override must use http://127.0.0.1:<port>".into(),
            ));
        }
        let origin = parsed.origin().ascii_serialization();
        let mut client = Self::new(data_dir, environment, None);
        client.api_base = origin.clone();
        client.loopback_override_origin = Some(origin);
        Ok(client)
    }

    fn session_path_for(data_dir: &Path, env: MoneriumEnvironment) -> PathBuf {
        data_dir
            .join("monerium")
            .join(format!("session-{}.sealed", env.as_str()))
    }

    fn pending_path_for(data_dir: &Path, env: MoneriumEnvironment) -> PathBuf {
        data_dir
            .join("monerium")
            .join(format!("pending-oauth-{}.sealed", env.as_str()))
    }

    fn session_path(&self) -> PathBuf {
        Self::session_path_for(&self.data_dir, self.environment)
    }

    fn pending_path(&self) -> PathBuf {
        Self::pending_path_for(&self.data_dir, self.environment)
    }

    fn load_session(&self) -> Result<Option<SealedMoneriumSession>, MoneriumError> {
        self.secret_store
            .load_sealed_json(&self.session_path(), SEALED_ENTROPY)
            .map_err(|e| MoneriumError::StorageError(e.to_string()))
    }

    fn save_session(&self, sess: &SealedMoneriumSession) -> Result<(), MoneriumError> {
        self.secret_store
            .save_sealed_json(&self.session_path(), sess, SEALED_ENTROPY)
            .map_err(|e| MoneriumError::StorageError(e.to_string()))
    }

    fn load_pending(&self) -> Result<Option<SealedMoneriumPending>, MoneriumError> {
        self.secret_store
            .load_sealed_json(&self.pending_path(), SEALED_ENTROPY)
            .map_err(|e| MoneriumError::StorageError(e.to_string()))
    }

    pub fn connection_revision(&self) -> u64 {
        *self.connection.revision()
    }

    /// Apply a local change only to the connection that supplied the evidence.
    pub fn with_current_connection<T>(
        &self,
        expected: u64,
        commit: impl FnOnce() -> Result<T, MoneriumError>,
    ) -> Result<T, MoneriumError> {
        let revision = self.connection.revision();
        if *revision != expected {
            return Err(Connection::changed());
        }
        commit()
    }

    pub fn session_status(&self, now: DateTime<Utc>) -> MoneriumSessionStatus {
        self.session_status_at(now, *self.connection.revision())
    }

    fn session_status_at(&self, now: DateTime<Utc>, revision: u64) -> MoneriumSessionStatus {
        let pending = self
            .load_pending()
            .ok()
            .flatten()
            .is_some_and(|p| p.expires_at_unix > now.timestamp());
        match self.load_session().ok().flatten() {
            Some(sess) => {
                let ctx = sess.auth_context.as_ref();
                let profile_state = ctx.and_then(|c| {
                    c.default_profile
                        .as_deref()
                        .and_then(|id| c.profiles.iter().find(|p| p.id == id))
                        .or_else(|| c.profiles.first())
                        .map(|p| p.state.clone())
                });
                MoneriumSessionStatus {
                    revision,
                    environment: self.environment,
                    connected: !sess.access_token.trim().is_empty(),
                    has_pending_oauth: pending,
                    client_id: sess.client_id.clone(),
                    expires_at_unix: Some(sess.expires_at_unix),
                    user_id: ctx.map(|c| c.user_id.clone()),
                    email: ctx.map(|c| c.email.clone()).filter(|s| !s.is_empty()),
                    name: ctx.map(|c| c.name.clone()).filter(|s| !s.is_empty()),
                    default_profile: ctx.and_then(|c| c.default_profile.clone()),
                    profile_state,
                }
            }
            None => {
                let configured_cid = resolved_monerium_client_id(&self.data_dir, self.environment)
                    .map(|(cid, _)| cid)
                    .unwrap_or_default();
                MoneriumSessionStatus {
                    revision,
                    environment: self.environment,
                    connected: false,
                    has_pending_oauth: pending,
                    client_id: configured_cid,
                    expires_at_unix: None,
                    user_id: None,
                    email: None,
                    name: None,
                    default_profile: None,
                    profile_state: None,
                }
            }
        }
    }

    /// Removes sealed OAuth session and pending PKCE state locally (works offline).
    pub async fn disconnect_local(&self) -> Result<(), MoneriumError> {
        self.disconnect_if_current(self.connection_revision())
    }

    pub fn disconnect_if_current(&self, expected: u64) -> Result<(), MoneriumError> {
        let mut revision = self.connection.revision();
        if *revision != expected {
            return Err(Connection::changed());
        }
        *revision += 1;
        remove_file_if_exists(&self.session_path())
            .map_err(|e| MoneriumError::StorageError(e.to_string()))?;
        remove_file_if_exists(&self.pending_path())
            .map_err(|e| MoneriumError::StorageError(e.to_string()))?;
        Ok(())
    }

    fn build_http_client(&self, use_tor: bool) -> Result<Client, MoneriumError> {
        self.tor.build_http_client(
            use_tor,
            HTTP_TIMEOUT,
            Some("RegentsCloak-Monerium/0.12"),
            "Tor routing is required, but Cloak's Tor proxy is not running.",
            |msg| MoneriumError::PolicyBlocked {
                code: "tor_not_running".into(),
                message: msg,
            },
            |msg| MoneriumError::NetworkError(format!("HTTP client setup failed: {msg}")),
        )
    }

    fn require_egress(
        &self,
        profile: SecurityProfile,
        offline_enforced: bool,
        prefer_tor: bool,
        production_opted_in: bool,
        is_write: bool,
    ) -> Result<bool, MoneriumError> {
        let tor_raw = self.tor.raw();
        let decision = evaluate_monerium_egress(
            profile,
            offline_enforced,
            prefer_tor,
            tor_raw.as_deref(),
            self.environment,
            production_opted_in,
            is_write,
        );
        if !decision.allowed {
            if decision.code == "production_opt_in_required" {
                return Err(MoneriumError::ProductionOptInRequired);
            }
            return Err(MoneriumError::PolicyBlocked {
                code: decision.code,
                message: decision
                    .reason
                    .unwrap_or_else(|| "Monerium network access blocked by Cloak posture.".into()),
            });
        }
        Ok(decision.use_tor)
    }

    /// Starts an OAuth 2.0 PKCE (S256) authorization flow and seals the PKCE verifier locally.
    pub fn start_pkce_oauth(
        &self,
        posture: MoneriumCallPosture,
        req: &StartOAuthRequest<'_>,
        now: DateTime<Utc>,
    ) -> Result<MoneriumOAuthStart, MoneriumError> {
        let _ = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            self.environment.is_production(),
        )?;
        let resolved_cid =
            resolved_monerium_client_id(&self.data_dir, self.environment).map(|(cid, _)| cid);
        let raw_cid = req
            .client_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(resolved_cid.as_deref())
            .ok_or_else(|| {
                MoneriumError::InvalidInput(format!(
                    "Configure your Monerium {} OAuth client_id before starting sign-in.",
                    self.environment.display_name()
                ))
            })?;
        let cid = validate_monerium_client_id(raw_cid)?;
        let redir = req
            .redirect_uri
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(MONERIUM_CLOAK_REDIRECT_URI);
        validate_redirect_uri(redir)?;

        let (verifier, challenge) =
            generate_pkce_pair().map_err(|e| MoneriumError::OAuthError(e.to_string()))?;
        let mut raw_state = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut raw_state);
        let state = hex::encode(raw_state);

        let mut url = validate_monerium_api_url(
            &format!("{}/auth", self.api_base),
            self.environment,
            self.loopback_override_origin.as_deref(),
        )?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("response_type", "code");
            pairs.append_pair("client_id", &cid);
            pairs.append_pair("code_challenge", &challenge);
            pairs.append_pair("code_challenge_method", "S256");
            pairs.append_pair("redirect_uri", redir);
            pairs.append_pair("state", &state);
            if let Some(email) = req.prefill_email.map(str::trim).filter(|s| !s.is_empty()) {
                pairs.append_pair("email", email);
            }
            if !self.environment.is_production() && req.skip_kyc_sandbox {
                pairs.append_pair("skip_kyc", "true");
            }
        }

        let expires_at_unix = now.timestamp() + PENDING_TTL_SECS;
        let pending = SealedMoneriumPending {
            environment: self.environment,
            client_id: cid,
            state: state.clone(),
            redirect_uri: redir.to_string(),
            code_verifier: verifier.to_string(),
            expires_at_unix,
        };
        let _revision = self.connection.revision();
        self.secret_store
            .save_sealed_json(&self.pending_path(), &pending, SEALED_ENTROPY)
            .map_err(|e| MoneriumError::StorageError(e.to_string()))?;

        Ok(MoneriumOAuthStart {
            environment: self.environment,
            auth_url: url.to_string(),
            state,
            redirect_uri: redir.to_string(),
            expires_at_unix,
        })
    }

    /// Exchanges an authorization code + state for OAuth bearer tokens, verifies `/auth/context`,
    /// and seals the session via `SecretStore`.
    pub async fn exchange_oauth_code(
        &self,
        posture: MoneriumCallPosture,
        state: &str,
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<MoneriumSessionStatus, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            self.environment.is_production(),
        )?;
        let Some(pending) = self.load_pending()? else {
            return Err(MoneriumError::OAuthError(
                "no pending Monerium OAuth sign-in session found".into(),
            ));
        };
        if pending.expires_at_unix <= now.timestamp() {
            return Err(MoneriumError::OAuthError(
                "Monerium sign-in session expired; start sign-in again".into(),
            ));
        }
        if !constant_time_eq(pending.state.as_bytes(), state.trim().as_bytes()) {
            return Err(MoneriumError::OAuthError(
                "OAuth state mismatch (possible CSRF); sign-in rejected".into(),
            ));
        }
        let clean_code = code.trim();
        if clean_code.is_empty() || clean_code.len() > 2048 {
            return Err(MoneriumError::OAuthError(
                "missing or invalid OAuth authorization code".into(),
            ));
        }

        let token_url = validate_monerium_api_url(
            &format!("{}/auth/token", self.api_base),
            self.environment,
            self.loopback_override_origin.as_deref(),
        )?;
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", pending.client_id.as_str()),
            ("code", clean_code),
            ("code_verifier", pending.code_verifier.as_str()),
            ("redirect_uri", pending.redirect_uri.as_str()),
        ];
        let body = self.send_form_post(token_url, &form, use_tor).await?;
        let token_resp: TokenExchangeResponse = serde_json::from_slice(&body)
            .map_err(|e| MoneriumError::OAuthError(format!("invalid token response: {e}")))?;

        let expires_in = token_resp.expires_in.unwrap_or(3_600).clamp(60, 86_400);
        let access_token = Zeroizing::new(token_resp.access_token);
        let auth_context = self
            .fetch_auth_context_with_token(&access_token, use_tor)
            .await
            .ok();

        let sess = SealedMoneriumSession {
            version: 1,
            environment: self.environment,
            client_id: pending.client_id.clone(),
            access_token: access_token.to_string(),
            refresh_token: token_resp.refresh_token,
            expires_at_unix: now.timestamp() + expires_in,
            auth_context,
        };
        let mut revision = self.connection.revision();
        if !self
            .load_pending()?
            .is_some_and(|current| current.state == pending.state)
        {
            return Err(Connection::changed());
        }
        self.save_session(&sess)?;
        *revision += 1;
        let _ = remove_file_if_exists(&self.pending_path());
        Ok(self.session_status_at(now, *revision))
    }

    async fn ensure_fresh_access_token(
        &self,
        use_tor: bool,
        now: DateTime<Utc>,
    ) -> Result<Zeroizing<String>, MoneriumError> {
        // Serialize refresh requests without delaying Disconnect behind network I/O.
        let revision = self.connection_revision();
        let _permit = self
            .connection
            .refresh
            .acquire()
            .await
            .expect("refresh queue");
        let Some(mut sess) = self.with_current_connection(revision, || self.load_session())? else {
            return Err(MoneriumError::NotConnected(
                self.environment.display_name().into(),
            ));
        };
        if sess.expires_at_unix > now.timestamp() + REFRESH_LEAD_SECS {
            return Ok(Zeroizing::new(sess.access_token.clone()));
        }
        let Some(refresh_tok) = sess.refresh_token.clone().filter(|s| !s.trim().is_empty()) else {
            return Err(MoneriumError::OAuthError(
                "Monerium session expired; sign in again".into(),
            ));
        };
        let token_url = validate_monerium_api_url(
            &format!("{}/auth/token", self.api_base),
            self.environment,
            self.loopback_override_origin.as_deref(),
        )?;
        let form = [
            ("grant_type", "refresh_token"),
            ("client_id", sess.client_id.as_str()),
            ("refresh_token", refresh_tok.as_str()),
        ];
        let body = self.send_form_post(token_url, &form, use_tor).await?;
        let refreshed: TokenExchangeResponse = serde_json::from_slice(&body)
            .map_err(|e| MoneriumError::OAuthError(format!("invalid refresh response: {e}")))?;
        let expires_in = refreshed.expires_in.unwrap_or(3_600).clamp(60, 86_400);
        sess.access_token = refreshed.access_token;
        if let Some(next_rt) = refreshed.refresh_token.filter(|s| !s.trim().is_empty()) {
            sess.refresh_token = Some(next_rt);
        }
        sess.expires_at_unix = now.timestamp() + expires_in;
        self.with_current_connection(revision, || self.save_session(&sess))?;
        Ok(Zeroizing::new(sess.access_token.clone()))
    }

    async fn fetch_auth_context_with_token(
        &self,
        token: &str,
        use_tor: bool,
    ) -> Result<MoneriumAuthContext, MoneriumError> {
        let bytes = self
            .send_api_json(Method::GET, "/auth/context", None, token, use_tor)
            .await?;
        let raw: Value = serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: e.to_string(),
        })?;
        Ok(parse_auth_context(&raw))
    }

    /// Links a self-custody EVM or Safe address (`POST /addresses`) using a signed ownership proof.
    pub async fn link_address(
        &self,
        posture: MoneriumCallPosture,
        profile_id: &str,
        address: &str,
        chain: MoneriumChain,
        signature: &str,
        now: DateTime<Utc>,
    ) -> Result<Value, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            true,
        )?;
        let addr = validate_evm_address(address, "address")?;
        let sig = validate_hex_signature(signature)?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        let payload = json!({
            "profile": profile_id.trim(),
            "address": addr,
            "chain": chain.wire_name_for(self.environment),
            "message": MONERIUM_OWNERSHIP_MESSAGE,
            "signature": sig,
        });
        let (_, bytes) = self
            .send_api_json_with_status(Method::POST, "/addresses", Some(&payload), &token, use_tor)
            .await?;
        if bytes.is_empty() {
            return Ok(json!({ "linked": true, "address": addr, "chain": chain.api_name() }));
        }
        serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid /addresses response: {e}"),
        })
    }

    /// Requests a dedicated SEPA Instant IBAN (`POST /ibans`) for a linked wallet address & chain.
    /// Recognizes `304 Not Modified` so callers can offer `move_iban` (`PATCH /ibans/{iban}`).
    pub async fn provision_iban(
        &self,
        posture: MoneriumCallPosture,
        address: &str,
        chain: MoneriumChain,
        now: DateTime<Utc>,
    ) -> Result<Value, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            true,
        )?;
        let addr = validate_evm_address(address, "address")?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        let wire_chain = chain.wire_name_for(self.environment);
        let payload = json!({
            "address": addr,
            "chain": wire_chain,
        });
        let (status, bytes) = self
            .send_api_json_with_status(Method::POST, "/ibans", Some(&payload), &token, use_tor)
            .await?;
        if status == 304 {
            return Ok(json!({
                "status": "already_provisioned",
                "movedRequired": true,
                "address": addr,
                "chain": wire_chain,
            }));
        }
        if bytes.is_empty() {
            return Ok(json!({
                "status": "provisioning",
                "address": addr,
                "chain": wire_chain,
            }));
        }
        serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid /ibans response: {e}"),
        })
    }

    /// Re-associates an existing dedicated SEPA IBAN (`PATCH /ibans/{iban}`) to a linked wallet
    /// address and chain when the profile already owns an IBAN.
    pub async fn move_iban(
        &self,
        posture: MoneriumCallPosture,
        iban: &str,
        address: &str,
        chain: MoneriumChain,
        now: DateTime<Utc>,
    ) -> Result<Value, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            true,
        )?;
        let norm_iban = validate_and_normalize_iban(iban)?;
        let addr = validate_evm_address(address, "address")?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        let wire_chain = chain.wire_name_for(self.environment);
        let path = format!("/ibans/{norm_iban}");
        let payload = json!({
            "address": addr,
            "chain": wire_chain,
        });
        let (_, bytes) = self
            .send_api_json_with_status(Method::PATCH, &path, Some(&payload), &token, use_tor)
            .await?;
        if bytes.is_empty() {
            return Ok(json!({
                "status": "moved",
                "iban": norm_iban,
                "address": addr,
                "chain": wire_chain,
            }));
        }
        serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid PATCH /ibans response: {e}"),
        })
    }

    /// Fetches `/ibans` for the authorized profile.
    pub async fn list_ibans(
        &self,
        posture: MoneriumCallPosture,
        now: DateTime<Utc>,
    ) -> Result<Vec<MoneriumIban>, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            false,
        )?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        self.fetch_ibans_with_token(&token, use_tor).await
    }

    async fn fetch_ibans_with_token(
        &self,
        token: &str,
        use_tor: bool,
    ) -> Result<Vec<MoneriumIban>, MoneriumError> {
        let bytes = self
            .send_api_json(Method::GET, "/ibans", None, token, use_tor)
            .await?;
        let raw: Value = serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid /ibans JSON: {e}"),
        })?;
        let list = raw
            .as_array()
            .or_else(|| raw.get("ibans").and_then(Value::as_array))
            .cloned()
            .unwrap_or_default();
        Ok(list.iter().filter_map(parse_iban).collect())
    }

    /// Fetches `GET /balances/{chain}/{address}?currency=eur`.
    pub async fn get_eure_balance(
        &self,
        posture: MoneriumCallPosture,
        chain: MoneriumChain,
        address: &str,
        now: DateTime<Utc>,
    ) -> Result<MoneriumBalance, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            false,
        )?;
        let addr = validate_evm_address(address, "address")?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        self.fetch_balance_with_token(chain, &addr, &token, use_tor)
            .await
    }

    async fn fetch_balance_with_token(
        &self,
        chain: MoneriumChain,
        address: &str,
        token: &str,
        use_tor: bool,
    ) -> Result<MoneriumBalance, MoneriumError> {
        let path = format!(
            "/balances/{}/{}?currency=eur",
            chain.wire_name_for(self.environment),
            address
        );
        let bytes = self
            .send_api_json(Method::GET, &path, None, token, use_tor)
            .await?;
        let raw: Value = serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid /balances JSON: {e}"),
        })?;
        let amount_str = raw
            .get("balances")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find(|b| {
                    b.get("currency")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.eq_ignore_ascii_case("eur"))
                })
            })
            .and_then(|b| b.get("amount").and_then(Value::as_str))
            .unwrap_or("0.00");
        let cents = parse_eur_to_cents(amount_str).unwrap_or(0);
        Ok(MoneriumBalance {
            chain,
            address: address.to_string(),
            currency: "eur".into(),
            amount: format_eur_decimal(cents),
            amount_cents: cents,
        })
    }

    /// Fetches `GET /orders` (incoming SEPA Instant mints + outgoing EURe redeems).
    pub async fn list_orders(
        &self,
        posture: MoneriumCallPosture,
        now: DateTime<Utc>,
    ) -> Result<Vec<MoneriumOrder>, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            false,
        )?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        self.fetch_orders_with_token(&token, use_tor).await
    }

    async fn fetch_orders_with_token(
        &self,
        token: &str,
        use_tor: bool,
    ) -> Result<Vec<MoneriumOrder>, MoneriumError> {
        let bytes = self
            .send_api_json(Method::GET, "/orders", None, token, use_tor)
            .await?;
        let raw: Value = serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
            status: 502,
            message: format!("invalid /orders JSON: {e}"),
        })?;
        let malformed = || MoneriumError::ApiError {
            status: 502,
            message: "Monerium returned an incomplete order list.".into(),
        };
        raw.as_array()
            .or_else(|| raw.get("orders").and_then(Value::as_array))
            .ok_or_else(malformed)?
            .iter()
            .map(|row| parse_order(row).ok_or_else(malformed))
            .collect()
    }

    /// Refreshes auth context, IBANs, balances for linked IBAN addresses, and orders in one call.
    pub async fn sync_snapshot(
        &self,
        posture: MoneriumCallPosture,
        fallback_address: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<MoneriumSyncSnapshot, MoneriumError> {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            false,
        )?;
        let revision = self.connection_revision();
        let token = self.ensure_fresh_access_token(use_tor, now).await?;
        let auth_context = self
            .fetch_auth_context_with_token(&token, use_tor)
            .await
            .ok();
        self.with_current_connection(revision, || {
            if let Some(ref ctx) = auth_context {
                let mut sess = self.load_session()?.ok_or_else(Connection::changed)?;
                sess.auth_context = Some(ctx.clone());
                self.save_session(&sess)?;
            }
            Ok(())
        })?;
        let ibans = self.fetch_ibans_with_token(&token, use_tor).await?;
        let orders = self.fetch_orders_with_token(&token, use_tor).await?;

        let mut balances = Vec::new();
        let mut unique_addrs: Vec<String> = Vec::new();
        for iban in &ibans {
            if let Ok(addr) = validate_evm_address(&iban.address, "address")
                && !unique_addrs.iter().any(|a| a.eq_ignore_ascii_case(&addr))
                && unique_addrs.len() < 8
            {
                unique_addrs.push(addr);
            }
        }
        if let Some(fb) = fallback_address.and_then(|a| validate_evm_address(a, "address").ok())
            && !unique_addrs.iter().any(|a| a.eq_ignore_ascii_case(&fb))
            && unique_addrs.len() < 8
        {
            unique_addrs.push(fb);
        }
        for addr in &unique_addrs {
            for &chain in MoneriumChain::ALL {
                if let Ok(bal) = self
                    .fetch_balance_with_token(chain, addr, &token, use_tor)
                    .await
                {
                    balances.push(bal);
                }
            }
        }

        if revision != self.connection_revision() {
            return Err(Connection::changed());
        }
        Ok(MoneriumSyncSnapshot {
            environment: self.environment,
            auth_context,
            ibans,
            balances,
            orders,
            synced_at: now.to_rfc3339(),
        })
    }

    /// Submits a signed outgoing EURe -> SEPA Instant redeem order (`POST /orders`).
    pub async fn submit_redeem_order(
        &self,
        posture: MoneriumCallPosture,
        req: &SubmitRedeemOrderRequest<'_>,
        now: DateTime<Utc>,
    ) -> Result<MoneriumOrder, MoneriumError> {
        self.prepare_redeem_submission(posture, req, now)
            .await?
            .await
    }

    /// Validate and refresh the session first. Only polling the returned request can send an order.
    pub async fn prepare_redeem_submission<'a>(
        &'a self,
        posture: MoneriumCallPosture,
        req: &SubmitRedeemOrderRequest<'_>,
        now: DateTime<Utc>,
    ) -> Result<impl Future<Output = Result<MoneriumOrder, MoneriumError>> + use<'a>, MoneriumError>
    {
        let use_tor = self.require_egress(
            posture.profile,
            posture.offline_enforced,
            posture.prefer_tor,
            posture.production_opted_in,
            true,
        )?;
        let addr = validate_evm_address(req.address, "address")?;
        let iban = validate_and_normalize_iban(req.recipient_iban)?;
        let msg = req.message.trim();
        if msg.is_empty() {
            return Err(MoneriumError::InvalidInput(
                "signed placeOrderMessage is required".into(),
            ));
        }
        let sig = validate_hex_signature(req.signature)?;
        let token = self.ensure_fresh_access_token(use_tor, now).await?;

        let details = build_counterpart_details_json(
            req.recipient_kind,
            req.recipient_name,
            req.recipient_country,
            &iban,
        )?;
        let mut body = json!({
            "kind": "redeem",
            "amount": format_eur_decimal(req.amount_cents),
            "currency": "eur",
            "chain": req.chain.wire_name_for(self.environment),
            "address": addr,
            "message": msg,
            "signature": sig,
            "counterpart": {
                "identifier": {
                    "standard": "iban",
                    "iban": iban,
                },
                "details": details,
            }
        });
        if let Some(m) = req.memo.map(str::trim).filter(|s| !s.is_empty())
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("memo".into(), Value::String(m.to_string()));
        }

        Ok(async move {
            let bytes = self
                .send_api_json(Method::POST, "/orders", Some(&body), &token, use_tor)
                .await?;
            let raw: Value =
                serde_json::from_slice(&bytes).map_err(|e| MoneriumError::ApiError {
                    status: 502,
                    message: format!("invalid POST /orders response: {e}"),
                })?;
            parse_order(&raw).ok_or_else(|| MoneriumError::ApiError {
                status: 502,
                message: "Monerium returned an unrecognized order object".into(),
            })
        })
    }

    async fn send_form_post(
        &self,
        url: Url,
        form: &[(&str, &str)],
        use_tor: bool,
    ) -> Result<Vec<u8>, MoneriumError> {
        let client = self.build_http_client(use_tor)?;
        let resp = client
            .post(url)
            .header("Accept", MONERIUM_API_V2_ACCEPT)
            .form(form)
            .send()
            .await
            .map_err(|e| MoneriumError::NetworkError(e.to_string()))?;
        read_checked_response(resp, use_tor).await.map(|(_, b)| b)
    }

    async fn send_api_json(
        &self,
        method: Method,
        path_and_query: &str,
        json_body: Option<&Value>,
        bearer_token: &str,
        use_tor: bool,
    ) -> Result<Vec<u8>, MoneriumError> {
        self.send_api_json_with_status(method, path_and_query, json_body, bearer_token, use_tor)
            .await
            .map(|(_, b)| b)
    }

    async fn send_api_json_with_status(
        &self,
        method: Method,
        path_and_query: &str,
        json_body: Option<&Value>,
        bearer_token: &str,
        use_tor: bool,
    ) -> Result<(u16, Vec<u8>), MoneriumError> {
        let full = format!("{}{}", self.api_base, path_and_query);
        let url = validate_monerium_api_url(
            &full,
            self.environment,
            self.loopback_override_origin.as_deref(),
        )?;
        let client = self.build_http_client(use_tor)?;
        let mut req = client
            .request(method, url)
            .header("Accept", MONERIUM_API_V2_ACCEPT)
            .header("Authorization", format!("Bearer {bearer_token}"));
        if let Some(body) = json_body {
            req = req.json(body);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| MoneriumError::NetworkError(e.to_string()))?;
        read_checked_response(resp, use_tor).await
    }

    /// Binds a loopback-only OAuth callback listener on `127.0.0.1:47814` before opening browser.
    pub async fn bind_loopback_callback() -> Result<TcpListener, MoneriumError> {
        TcpListener::bind(("127.0.0.1", MONERIUM_LOOPBACK_CALLBACK_PORT))
            .await
            .map_err(|e| {
                MoneriumError::OAuthError(format!(
                    "could not bind Monerium OAuth loopback port {MONERIUM_LOOPBACK_CALLBACK_PORT}: {e}"
                ))
            })
    }

    /// Waits for an OAuth callback GET request on an already-bound loopback listener,
    /// ignoring stray browser probes (e.g. `/favicon.ico`) until the deadline expires.
    pub async fn await_loopback_callback(
        listener: TcpListener,
        timeout: Duration,
    ) -> Result<(String, String), MoneriumError> {
        let deadline = tokio::time::Instant::now() + timeout;
        for _ in 0..16 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (mut stream, _) = tokio::time::timeout(remaining, listener.accept())
                .await
                .map_err(|_| {
                    MoneriumError::OAuthError("timed out waiting for Monerium sign-in".into())
                })?
                .map_err(|e| MoneriumError::OAuthError(format!("callback accept failed: {e}")))?;

            let mut buf = [0u8; 8_192];
            let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await
            else {
                continue;
            };
            let req_text = String::from_utf8_lossy(&buf[..n]);
            let first_line = req_text.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            if method != "GET" || !target.starts_with('/') || target.starts_with("//") {
                let _ =
                    write_callback_html(&mut stream, 405, "Method or target not allowed.").await;
                continue;
            }
            let Ok(parsed) = Url::parse(&format!("http://127.0.0.1{target}")) else {
                let _ = write_callback_html(&mut stream, 400, "Malformed request.").await;
                continue;
            };
            if parsed.path() == "/favicon.ico" || parsed.path() != LOOPBACK_CALLBACK_PATH {
                let _ = write_callback_html(&mut stream, 404, "Not found.").await;
                continue;
            }

            let mut code = None;
            let mut state = None;
            let mut oauth_error = None;
            for (k, v) in parsed.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "error_description" | "error" => {
                        if oauth_error.is_none() {
                            oauth_error = Some(v.into_owned());
                        }
                    }
                    _ => {}
                }
            }
            if let Some(err) = oauth_error {
                let _ =
                    write_callback_html(&mut stream, 400, "Monerium sign-in was cancelled.").await;
                return Err(MoneriumError::OAuthError(format!(
                    "Monerium OAuth error: {err}"
                )));
            }
            let (Some(code), Some(state)) = (code, state) else {
                let _ = write_callback_html(&mut stream, 400, "Missing OAuth code or state.").await;
                return Err(MoneriumError::OAuthError(
                    "OAuth callback missing code or state".into(),
                ));
            };
            let _ = write_callback_html(
                &mut stream,
                200,
                "Monerium sign-in received. You can return to Regents Cloak.",
            )
            .await;
            return Ok((code, state));
        }
        Err(MoneriumError::OAuthError(
            "timed out waiting for Monerium sign-in".into(),
        ))
    }
}

async fn write_callback_html(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    msg: &str,
) -> std::io::Result<()> {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let body = format!(
        "<!doctype html><html><body style=\"font-family:-apple-system,sans-serif;padding:32px;\">\
         <h2>Regents Cloak · Monerium</h2><p>{msg}</p></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await
}

async fn read_checked_response(
    mut resp: reqwest::Response,
    use_tor: bool,
) -> Result<(u16, Vec<u8>), MoneriumError> {
    let status = resp.status().as_u16();
    if (300..400).contains(&status) && status != 304 {
        return Err(MoneriumError::DisallowedUrl(format!(
            "HTTP redirect {status} blocked to prevent host allowlist escape"
        )));
    }
    if resp
        .content_length()
        .is_some_and(|n| n > MONERIUM_MAX_RESPONSE_BYTES as u64)
    {
        return Err(MoneriumError::ApiError {
            status: 502,
            message: "Monerium response exceeded 4 MiB safety cap".into(),
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| MoneriumError::NetworkError(e.to_string()))?
    {
        if bytes.len().saturating_add(chunk.len()) > MONERIUM_MAX_RESPONSE_BYTES {
            return Err(MoneriumError::ApiError {
                status: 502,
                message: "Monerium response exceeded 4 MiB safety cap".into(),
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    if status == 304 || (200..300).contains(&status) {
        return Ok((status, bytes));
    }
    let detail = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("error_description"))
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            if status == 403 && use_tor {
                concat!(
                    "HTTP 403: Monerium blocked this Tor exit node (common on Production). ",
                    "Retry with a fresh circuit or turn off 'Route Monerium over Tor' for this KYC rail."
                )
                .into()
            } else {
                format!("HTTP {status}")
            }
        });
    Err(MoneriumError::ApiError {
        status,
        message: detail,
    })
}

fn validate_redirect_uri(raw: &str) -> Result<(), MoneriumError> {
    if raw != MONERIUM_LOOPBACK_REDIRECT_URI && raw != MONERIUM_CLOAK_REDIRECT_URI {
        return Err(MoneriumError::InvalidInput(format!(
            "OAuth redirect URI must be exactly '{MONERIUM_LOOPBACK_REDIRECT_URI}' or '{MONERIUM_CLOAK_REDIRECT_URI}'"
        )));
    }
    let url = Url::parse(raw)
        .map_err(|_| MoneriumError::InvalidInput("invalid OAuth redirect URI".into()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(MoneriumError::InvalidInput(
            "OAuth redirect URI must not include userinfo, query, or fragment".into(),
        ));
    }
    Ok(())
}

fn validate_hex_signature(raw: &str) -> Result<String, MoneriumError> {
    let trimmed = raw.trim();
    let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    else {
        return Err(MoneriumError::InvalidInput(
            "signature must be a 0x-prefixed hex string".into(),
        ));
    };
    if hex_part.len() < 130
        || hex_part.len() > 4_096
        || hex_part.len() % 2 != 0
        || !hex_part.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(MoneriumError::InvalidInput(
            "signature hex has invalid length or characters".into(),
        ));
    }
    Ok(format!("0x{}", hex_part.to_ascii_lowercase()))
}

fn parse_auth_context(v: &Value) -> MoneriumAuthContext {
    let profiles = v
        .get("profiles")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let id = p.get("id").and_then(Value::as_str)?.to_string();
                    Some(MoneriumProfileSummary {
                        id,
                        kind: p.get("kind").and_then(Value::as_str).unwrap_or("").into(),
                        name: p.get("name").and_then(Value::as_str).unwrap_or("").into(),
                        state: p.get("state").and_then(Value::as_str).unwrap_or("").into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    MoneriumAuthContext {
        user_id: v
            .get("userId")
            .or_else(|| v.get("user_id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        email: v.get("email").and_then(Value::as_str).unwrap_or("").into(),
        name: v.get("name").and_then(Value::as_str).unwrap_or("").into(),
        roles: v
            .get("roles")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        default_profile: v
            .get("defaultProfile")
            .or_else(|| v.get("default_profile"))
            .and_then(Value::as_str)
            .map(str::to_string),
        profiles,
    }
}

fn parse_iban(v: &Value) -> Option<MoneriumIban> {
    let iban = v.get("iban").and_then(Value::as_str)?.trim().to_string();
    if iban.is_empty() {
        return None;
    }
    Some(MoneriumIban {
        iban,
        bic: v.get("bic").and_then(Value::as_str).unwrap_or("").into(),
        address: v
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        chain: v.get("chain").and_then(Value::as_str).unwrap_or("").into(),
        profile: v
            .get("profile")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        state: v.get("state").and_then(Value::as_str).unwrap_or("").into(),
        name: v.get("name").and_then(Value::as_str).unwrap_or("").into(),
        email_notifications: v
            .get("emailNotifications")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_order(v: &Value) -> Option<MoneriumOrder> {
    let id = v.get("id").and_then(Value::as_str)?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let kind = match v.get("kind")?.as_str()?.to_ascii_lowercase().as_str() {
        "issue" => MoneriumOrderKind::Issue,
        "redeem" => MoneriumOrderKind::Redeem,
        _ => return None,
    };
    let state = match v
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("pending")
        .to_ascii_lowercase()
        .as_str()
    {
        "placed" => MoneriumOrderState::Placed,
        "processed" => MoneriumOrderState::Processed,
        "rejected" => MoneriumOrderState::Rejected,
        _ => MoneriumOrderState::Pending,
    };
    let counterpart = v.get("counterpart").and_then(|cp| {
        let iban = cp
            .pointer("/identifier/iban")
            .and_then(Value::as_str)?
            .to_string();
        let name = cp
            .pointer("/details/companyName")
            .or_else(|| cp.pointer("/details/name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let first = cp
                    .pointer("/details/firstName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let last = cp
                    .pointer("/details/lastName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                [first, last]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        let standard = cp
            .pointer("/identifier/standard")
            .and_then(Value::as_str)
            .unwrap_or("iban")
            .to_string();
        Some(MoneriumCounterpart {
            identifier: MoneriumCounterpartIdentifier { standard, iban },
            details: MoneriumCounterpartDetails { name },
        })
    });
    if kind == MoneriumOrderKind::Redeem
        && v.get("counterpart").is_some_and(|v| !v.is_null())
        && counterpart.is_none()
    {
        return None;
    }
    Some(MoneriumOrder {
        id,
        profile: v
            .get("profile")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        kind,
        state,
        amount: v.get("amount")?.as_str()?.into(),
        currency: v.get("currency")?.as_str()?.into(),
        chain: v.get("chain").and_then(Value::as_str).unwrap_or("").into(),
        address: v
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        counterpart,
        memo: v.get("memo").and_then(Value::as_str).map(str::to_string),
        tx_hash: v
            .get("txHash")
            .into_iter()
            .chain(
                v.get("txHashes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Value::as_str)
            .find(|h| !h.trim().is_empty())
            .map(str::to_string),
        placed_at: v
            .pointer("/meta/placedAt")
            .or_else(|| v.get("placedAt"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        updated_at: v
            .get("updatedAt")
            .or_else(|| v.pointer("/meta/processedAt"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode, header::LOCATION};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn spawn_mock_monerium_v2() -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let v2_header_hits = Arc::new(AtomicUsize::new(0));
        let hits_tok = Arc::clone(&v2_header_hits);
        let hits_ctx = Arc::clone(&v2_header_hits);
        let hits_ibans = Arc::clone(&v2_header_hits);
        let hits_bal = Arc::clone(&v2_header_hits);
        let hits_ord = Arc::clone(&v2_header_hits);

        let check_accept = |headers: &HeaderMap, counter: &AtomicUsize| -> bool {
            let ok =
                headers.get("accept").and_then(|v| v.to_str().ok()) == Some(MONERIUM_API_V2_ACCEPT);
            if ok {
                counter.fetch_add(1, Ordering::SeqCst);
            }
            ok
        };

        let app = Router::new()
            .route(
                "/auth/token",
                post(move |headers: HeaderMap, body: String| {
                    let c = Arc::clone(&hits_tok);
                    async move {
                        assert!(check_accept(&headers, &c));
                        assert!(body.contains("grant_type=authorization_code"));
                        assert!(body.contains("code_verifier="));
                        Json(json!({
                            "access_token": "monerium_test_access_secret_token",
                            "refresh_token": "monerium_test_refresh_secret_token",
                            "token_type": "Bearer",
                            "expires_in": 3600
                        }))
                    }
                }),
            )
            .route(
                "/auth/context",
                get(move |headers: HeaderMap| {
                    let c = Arc::clone(&hits_ctx);
                    async move {
                        assert!(check_accept(&headers, &c));
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some("Bearer monerium_test_access_secret_token")
                        );
                        Json(json!({
                            "userId": "usr-001",
                            "email": "alice@example.org",
                            "name": "Alice Tester",
                            "roles": ["admin"],
                            "defaultProfile": "prof-001",
                            "profiles": [{"id": "prof-001", "kind": "personal", "name": "Alice", "state": "approved"}]
                        }))
                    }
                }),
            )
            .route(
                "/ibans",
                get(move |headers: HeaderMap| {
                    let c = Arc::clone(&hits_ibans);
                    async move {
                        assert!(check_accept(&headers, &c));
                        Json(json!([{
                            "iban": "IS140159260076545510730339",
                            "bic": "EAPFISR2",
                            "address": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                            "chain": "chiado",
                            "profile": "prof-001",
                            "state": "active",
                            "name": "Alice Tester",
                            "emailNotifications": true
                        }]))
                    }
                })
                .post(move || async move { (StatusCode::ACCEPTED, Json(json!({"state": "pending"}))) }),
            )
            .route(
                "/balances/{chain}/{address}",
                get(move |headers: HeaderMap| {
                    let c = Arc::clone(&hits_bal);
                    async move {
                        assert!(check_accept(&headers, &c));
                        Json(json!({
                            "balances": [{"currency": "eur", "amount": "420.50"}]
                        }))
                    }
                }),
            )
            .route(
                "/orders",
                get(move |headers: HeaderMap| {
                    let c = Arc::clone(&hits_ord);
                    async move {
                        assert!(check_accept(&headers, &c));
                        Json(json!([{
                            "id": "ord-in-1",
                            "profile": "prof-001",
                            "kind": "issue",
                            "state": "processed",
                            "amount": "250.00",
                            "currency": "eur",
                            "chain": "chiado",
                            "address": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                            "placedAt": "2026-12-16T08:00:00Z",
                            "updatedAt": "2026-12-16T08:00:12Z"
                        }]))
                    }
                })
                .post(|Json(body): Json<Value>| async move {
                    let msg = body.get("message").and_then(Value::as_str).unwrap_or("");
                    assert!(msg.starts_with("Send EUR "));
                    (
                        StatusCode::CREATED,
                        Json(json!({
                            "id": "ord-out-99",
                            "profile": "prof-001",
                            "kind": "redeem",
                            "state": "placed",
                            "amount": "75.00",
                            "currency": "eur",
                            "chain": "chiado",
                            "address": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                            "memo": "Rent Dec",
                            "placedAt": "2026-12-16T10:00:00Z",
                            "updatedAt": "2026-12-16T10:00:00Z"
                        })),
                    )
                }),
            )
            .route(
                "/profiles",
                get(|| async move {
                    (
                        StatusCode::TEMPORARY_REDIRECT,
                        [(LOCATION, "https://evil.example/steal")],
                    )
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), v2_header_hits, handle)
    }

    #[tokio::test]
    async fn oauth_pkce_sealed_storage_v2_header_and_redirect_refusal_work_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let (base_url, header_hits, server) = spawn_mock_monerium_v2().await;
        let client = MoneriumClient::with_loopback_base(
            tmp.path().to_path_buf(),
            MoneriumEnvironment::Sandbox,
            base_url,
        )
        .unwrap();
        let now = Utc::now();

        let posture = MoneriumCallPosture {
            profile: SecurityProfile::PrivateCloud,
            offline_enforced: false,
            prefer_tor: false,
            production_opted_in: false,
        };
        // Starting OAuth without configuring a user-supplied client_id must fail cleanly.
        assert!(
            client
                .start_pkce_oauth(posture, &StartOAuthRequest::default(), now)
                .is_err()
        );
        // Invalid client_id characters (query/URL smuggling) must be rejected.
        assert!(validate_monerium_client_id("bad&secret=1").is_err());
        assert!(validate_monerium_client_id("ab").is_err());
        // Saving Sandbox client_id is field-scoped and never leaks into Production.
        let cfg = save_monerium_client_id(
            tmp.path(),
            MoneriumEnvironment::Sandbox,
            Some("user-sandbox-app-123"),
        )
        .unwrap();
        assert_eq!(
            cfg.client_id_for(MoneriumEnvironment::Sandbox),
            Some("user-sandbox-app-123")
        );
        assert_eq!(cfg.client_id_for(MoneriumEnvironment::Production), None);
        assert_eq!(client.session_status(now).client_id, "user-sandbox-app-123");

        let started = client
            .start_pkce_oauth(
                posture,
                &StartOAuthRequest {
                    client_id: None,
                    redirect_uri: None,
                    prefill_email: Some("alice@example.org"),
                    skip_kyc_sandbox: true,
                },
                now,
            )
            .unwrap();
        assert!(started.auth_url.contains("client_id=user-sandbox-app-123"));
        assert!(started.auth_url.contains("code_challenge_method=S256"));
        assert!(started.auth_url.contains("skip_kyc=true"));
        assert_eq!(started.redirect_uri, MONERIUM_CLOAK_REDIRECT_URI);

        // Mismatched state is refused
        assert!(
            client
                .exchange_oauth_code(posture, "wrong-state", "auth-code-123", now)
                .await
                .is_err()
        );

        let status = client
            .exchange_oauth_code(posture, &started.state, "auth-code-123", now)
            .await
            .unwrap();
        assert!(status.connected);
        assert_eq!(status.default_profile.as_deref(), Some("prof-001"));

        // Verify zero plaintext token on disk!
        let sealed_bytes =
            std::fs::read(tmp.path().join("monerium").join("session-sandbox.sealed")).unwrap();
        let sealed_str = String::from_utf8_lossy(&sealed_bytes);
        assert!(!sealed_str.contains("monerium_test_access_secret_token"));
        assert!(!sealed_str.contains("monerium_test_refresh_secret_token"));

        let snap = client.sync_snapshot(posture, None, now).await.unwrap();
        assert_eq!(snap.ibans.len(), 1);
        assert_eq!(snap.ibans[0].iban, "IS140159260076545510730339");
        assert_eq!(snap.orders.len(), 1);
        assert_eq!(snap.orders[0].kind, MoneriumOrderKind::Issue);
        assert_eq!(snap.balances.len(), 4);
        assert_eq!(snap.balances[0].amount_cents, 42_050);
        assert!(header_hits.load(Ordering::SeqCst) >= 6);

        // Redirect must be refused (never follow 307 to external host!)
        let token = client.ensure_fresh_access_token(false, now).await.unwrap();
        let redirect_err = client
            .send_api_json(Method::GET, "/profiles", None, &token, false)
            .await
            .unwrap_err();
        assert_eq!(redirect_err.code(), "disallowed_url");

        // Submit redeem order
        let sig = format!("0x{}", "ab".repeat(65));
        let order = client
            .submit_redeem_order(
                posture,
                &SubmitRedeemOrderRequest {
                    chain: MoneriumChain::Gnosis,
                    address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                    amount_cents: 7_500,
                    recipient_iban: "DE89370400440532013000",
                    recipient_name: "Landlord GmbH",
                    recipient_kind: MoneriumRecipientKind::Company,
                    recipient_country: Some("DE"),
                    memo: Some("Rent Dec"),
                    message: "Send EUR 75.00 to DE89370400440532013000 at 2026-12-16T10:00:00Z",
                    signature: &sig,
                },
                now,
            )
            .await
            .unwrap();
        assert_eq!(order.id, "ord-out-99");
        assert_eq!(order.kind, MoneriumOrderKind::Redeem);

        client.disconnect_local().await.unwrap();
        assert!(!client.session_status(now).connected);

        // Redirect URI must strictly reject arbitrary ports, paths, userinfo, query, or cloak hosts.
        assert!(validate_redirect_uri(MONERIUM_LOOPBACK_REDIRECT_URI).is_ok());
        assert!(validate_redirect_uri(MONERIUM_CLOAK_REDIRECT_URI).is_ok());
        assert!(validate_redirect_uri("http://127.0.0.1:8742/oauth/monerium/callback").is_err());
        assert!(validate_redirect_uri("http://127.0.0.1:47814/other").is_err());
        assert!(
            validate_redirect_uri("http://127.0.0.1:47814/oauth/monerium/callback?x=1").is_err()
        );
        assert!(validate_redirect_uri("cloak://evil/callback").is_err());
        assert!(validate_redirect_uri("https://evil.example/callback").is_err());
        server.abort();
    }
}
