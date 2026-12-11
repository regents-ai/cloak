//! Unified cross-platform [`OpenGradientService`] coordinating both:
//! - Track 1 (`opengradient_private`): Confidential OHTTP (API key or CLI-auth session)
//! - Track 2 (`opengradient_verified`): Direct `$OPG` x402 with pinned TEE TLS + isolated wallet
//!
//! Plus pre-dispatch `OperationJournal`, `OpenGradientPaymentGuard`, and serialized refresh authority.

use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::Duration,
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{
    OG_AMBIGUOUS_CHARGE_NOTICE, OG_BASE_MAINNET_RPC, OG_CHAT_OHTTP_PATH, OG_CLI_AUTH_URL,
    OG_DEFAULT_DEVELOPER_RELAY_URL, OG_DEFAULT_EXCLUDED_TEE_IDS, OG_REGISTRY_RPC_URL,
    OG_TEE_REGISTRY_ADDRESS, OG_UPSTREAM_DISCLOSURE, OG_X402_PLACEHOLDER_KEY,
    OpenGradientAuthKind, OpenGradientChatResult, OpenGradientError, OpenGradientMode,
    OpenGradientModelInfo, OpenGradientOpgWalletStatus, OpenGradientProofReceipt,
    OpenGradientSettlementMode, OpenGradientSuiteStatus, OpenGradientTeeSummary,
    curated_opengradient_models, opg_decimal_to_wei_string,
    ohttp::{
        OHTTP_CHUNKED_RESPONSE_MEDIA_TYPE, OHTTP_REQUEST_MEDIA_TYPE, OHTTP_RESPONSE_MEDIA_TYPE,
        decrypt_chunked_response, decrypt_single_response, encapsulate_request,
    },
    registry::{ResolvedTee, TeeCache, fetch_active_tees, select_tee},
    validate_opengradient_relay_url, validate_registry_rpc_url, validate_supabase_url, validate_tee_endpoint_url,
    verify::{parse_and_verify_sse_stream, prepare_chat_call, response_content_for_hash, verify_tee_response},
    x402::{
        OpenGradientPaymentGuard, build_pinned_tee_http_client, fetch_opg_wallet_status,
        parse_opg_x402_challenge, send_bounded_opg_permit2_approve, sign_opg_permit2_payment_header,
    },
};
use crate::{
    credentials::WalletSigningKey,
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{PaymentNetworkId, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote},
    state::sha256,
    storage::{SecretStore, write_owner_only_atomically},
    surplus::parse_decimal_uint256_be,
    task_grant::{CostStatus, OperationJournal, OperationState},
};

const SECRETS_FILENAME: &str = "opengradient-auth.sealed";
const SECRETS_ENTROPY: &[u8] = b"regents-cloak-opengradient-auth-v1";
const SETTINGS_FILENAME: &str = "opengradient-settings.json";
const RECEIPTS_FILENAME: &str = "opengradient-receipts.json";
const JOURNAL_FILENAME: &str = "opengradient-operations.json";
const GUARD_FILENAME: &str = "opengradient-payment-guard.json";
const MAX_RECEIPTS: usize = 60;
const DEFAULT_MAX_TURN_OPG: &str = "2.0";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientSettings {
    pub relay_url: String,
    pub registry_rpc_url: String,
    pub registry_address: String,
    pub base_rpc_url: String,
    pub expected_pcr_hash: Option<String>,
    pub settlement_mode: OpenGradientSettlementMode,
    pub send_model_hint: bool,
    pub verify_before_release: bool,
    pub max_turn_opg: String,
}

impl Default for OpenGradientSettings {
    fn default() -> Self {
        Self {
            relay_url: OG_DEFAULT_DEVELOPER_RELAY_URL.into(),
            registry_rpc_url: OG_REGISTRY_RPC_URL.into(),
            registry_address: OG_TEE_REGISTRY_ADDRESS.into(),
            base_rpc_url: OG_BASE_MAINNET_RPC.into(),
            expected_pcr_hash: None,
            settlement_mode: OpenGradientSettlementMode::Private,
            send_model_hint: false,
            verify_before_release: true,
            max_turn_opg: DEFAULT_MAX_TURN_OPG.into(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct SealedOpenGradientAuth {
    api_key: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
    #[zeroize(skip)]
    expires_at_unix: Option<i64>,
    #[zeroize(skip)]
    email: Option<String>,
    #[zeroize(skip)]
    supabase_url: Option<String>,
    #[zeroize(skip)]
    supabase_anon_key: Option<String>,
    #[zeroize(skip)]
    chat_api_base_url: Option<String>,
    #[zeroize(skip)]
    refresh_uncertain_reason: Option<String>,
}

/// Thread-safe spending sink so async OpenGradient calls never hold a `SpendLedger` lock across `.await`.
pub trait OpenGradientSpendSink: Send + Sync {
    fn authorize(&self, quote: &SpendQuote, policy: &SpendPolicy, now: chrono::DateTime<Utc>) -> SpendDecision;
    fn settle_detailed(
        &self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        tx_hash: Option<String>,
        cost_source: crate::spend_guard::SpendCostSource,
    );
    fn release(&self, reservation_id: Uuid, failed: bool);
    fn mark_ambiguous(&self, reservation_id: Uuid);
}

impl OpenGradientSpendSink for Mutex<SpendLedger> {
    fn authorize(&self, quote: &SpendQuote, policy: &SpendPolicy, now: chrono::DateTime<Utc>) -> SpendDecision {
        self.lock().unwrap_or_else(|e| e.into_inner()).authorize(quote, policy, None, None, None, now)
    }
    fn settle_detailed(
        &self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        tx_hash: Option<String>,
        cost_source: crate::spend_guard::SpendCostSource,
    ) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(cost_source), None, None);
    }
    fn release(&self, reservation_id: Uuid, failed: bool) {
        self.lock().unwrap_or_else(|e| e.into_inner()).release(reservation_id, failed);
    }
    fn mark_ambiguous(&self, reservation_id: Uuid) {
        self.lock().unwrap_or_else(|e| e.into_inner()).mark_ambiguous(reservation_id);
    }
}

pub struct OpenGradientService {
    data_dir: PathBuf,
    secret_store: SecretStore,
    tor_socks_proxy: Mutex<Option<String>>,
    #[cfg(unix)]
    unix_tor_bridge: Mutex<Option<(String, crate::taskmarket_tempo::UnixTorBridge)>>,
    settings: Mutex<OpenGradientSettings>,
    tee_cache: Mutex<TeeCache>,
    journal: Mutex<OperationJournal>,
    receipts: Mutex<Vec<OpenGradientProofReceipt>>,
    payment_guard: Mutex<Option<OpenGradientPaymentGuard>>,
    refresh_lock: AsyncMutex<()>,
    x402_gate: AsyncMutex<()>,
}

impl OpenGradientService {
    pub fn new(data_dir: PathBuf, tor_socks_proxy: Option<String>) -> Self {
        let settings: OpenGradientSettings = fs::read(data_dir.join(SETTINGS_FILENAME))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let receipts: Vec<OpenGradientProofReceipt> = fs::read(data_dir.join(RECEIPTS_FILENAME))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let guard: Option<OpenGradientPaymentGuard> = fs::read(data_dir.join(GUARD_FILENAME))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let journal = OperationJournal::open(data_dir.join(JOURNAL_FILENAME));
        Self {
            secret_store: SecretStore::new(data_dir.clone()),
            data_dir,
            tor_socks_proxy: Mutex::new(tor_socks_proxy.filter(|s| !s.trim().is_empty())),
            #[cfg(unix)]
            unix_tor_bridge: Mutex::new(None),
            settings: Mutex::new(settings),
            tee_cache: Mutex::new(TeeCache::default()),
            journal: Mutex::new(journal),
            receipts: Mutex::new(receipts),
            payment_guard: Mutex::new(guard),
            refresh_lock: AsyncMutex::new(()),
            x402_gate: AsyncMutex::new(()),
        }
    }

    pub fn set_tor_socks_proxy(&self, tor_socks_proxy: Option<String>) {
        let next = tor_socks_proxy.filter(|s| !s.trim().is_empty());
        #[cfg_attr(not(unix), allow(unused_variables))]
        let changed = if let Ok(mut g) = self.tor_socks_proxy.lock() {
            let c = *g != next;
            *g = next;
            c
        } else {
            false
        };
        #[cfg(unix)]
        if changed && let Ok(mut b) = self.unix_tor_bridge.lock() {
            *b = None;
        }
    }

    fn tor_socks_proxy_raw(&self) -> Option<String> {
        self.tor_socks_proxy.lock().ok().and_then(|g| g.clone())
    }

    fn resolve_tor_proxy_url(&self) -> Result<String, OpenGradientError> {
        let Some(raw) = self.tor_socks_proxy_raw() else {
            return Err(OpenGradientError::TorNotQualified("Tor required but SOCKS5 proxy is not active".into()));
        };
        let trimmed = raw.trim();
        #[cfg(unix)]
        {
            let unix_path = trimmed
                .strip_prefix("unix://")
                .or_else(|| trimmed.strip_prefix("socks5h://").filter(|rest| rest.starts_with('/')))
                .or_else(|| trimmed.strip_prefix("socks5://").filter(|rest| rest.starts_with('/')))
                .or_else(|| trimmed.starts_with('/').then_some(trimmed));
            if let Some(sock_path) = unix_path {
                let mut g = self.unix_tor_bridge.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((cached, bridge)) = g.as_ref()
                    && cached == sock_path
                {
                    return Ok(format!("socks5h://127.0.0.1:{}", bridge.loopback_port()));
                }
                let bridge = crate::taskmarket_tempo::UnixTorBridge::start(sock_path.to_string())
                    .map_err(|e| OpenGradientError::TorNotQualified(format!("Tor Unix socket bridge failed: {e}")))?;
                let port = bridge.loopback_port();
                *g = Some((sock_path.to_string(), bridge));
                return Ok(format!("socks5h://127.0.0.1:{port}"));
            }
        }
        if trimmed.contains("://") {
            Ok(trimmed.to_string())
        } else {
            Ok(format!("socks5h://{trimmed}"))
        }
    }

    pub fn settings(&self) -> OpenGradientSettings {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn save_settings(&self, s: &OpenGradientSettings) -> Result<(), OpenGradientError> {
        let bytes = serde_json::to_vec_pretty(s).map_err(|e| OpenGradientError::Registry(e.to_string()))?;
        write_owner_only_atomically(&self.data_dir.join(SETTINGS_FILENAME), &bytes)
            .map_err(|e| OpenGradientError::Registry(e.to_string()))?;
        Ok(())
    }

    fn load_auth(&self) -> SealedOpenGradientAuth {
        let path = self.data_dir.join(SECRETS_FILENAME);
        let Ok(raw) = fs::read(path) else { return SealedOpenGradientAuth::default(); };
        let Ok(plain) = self.secret_store.unprotect(&raw, SECRETS_ENTROPY) else {
            return SealedOpenGradientAuth::default();
        };
        serde_json::from_slice(&plain).unwrap_or_default()
    }

    fn save_auth(&self, auth: &SealedOpenGradientAuth) -> Result<(), OpenGradientError> {
        let plain = serde_json::to_vec(auth).map_err(|e| OpenGradientError::Registry(e.to_string()))?;
        let sealed = self.secret_store.protect(&plain, SECRETS_ENTROPY)?;
        write_owner_only_atomically(&self.data_dir.join(SECRETS_FILENAME), &sealed)
            .map_err(|e| OpenGradientError::Registry(e.to_string()))?;
        Ok(())
    }

    pub fn set_api_key(&self, api_key: Option<String>) -> Result<(), OpenGradientError> {
        let mut auth = self.load_auth();
        auth.api_key = api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        auth.refresh_uncertain_reason = None;
        self.save_auth(&auth)
    }

    pub fn disconnect(&self) -> Result<(), OpenGradientError> {
        let path = self.data_dir.join(SECRETS_FILENAME);
        if path.exists() { let _ = fs::remove_file(path); }
        Ok(())
    }

    pub fn set_pcr_pin(&self, pcr_hash: Option<String>) -> Result<OpenGradientSettings, OpenGradientError> {
        let cleaned = pcr_hash.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        if let Some(ref p) = cleaned {
            let h = p.strip_prefix("0x").unwrap_or(p);
            if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(OpenGradientError::UnsupportedRequest("expected_pcr_hash must be a 32-byte 0x hex string".into()));
            }
        }
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        s.expected_pcr_hash = cleaned.map(|p| if p.starts_with("0x") { p } else { format!("0x{p}") });
        let snap = s.clone();
        drop(s);
        self.save_settings(&snap)?;
        self.tee_cache.lock().unwrap_or_else(|e| e.into_inner()).invalidate(None);
        Ok(snap)
    }

    pub fn set_settlement_mode(&self, mode: OpenGradientSettlementMode) -> Result<OpenGradientSettings, OpenGradientError> {
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        s.settlement_mode = mode;
        let snap = s.clone();
        drop(s);
        self.save_settings(&snap)?;
        Ok(snap)
    }

    pub fn set_relay_url(&self, relay_url: &str) -> Result<OpenGradientSettings, OpenGradientError> {
        let valid = validate_opengradient_relay_url(relay_url)?;
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        s.relay_url = valid.to_string();
        let snap = s.clone();
        drop(s);
        self.save_settings(&snap)?;
        Ok(snap)
    }

    pub fn clear_expired_or_reconciled_guard(&self) {
        let mut g = self.payment_guard.lock().unwrap_or_else(|e| e.into_inner());
        *g = None;
        let _ = fs::remove_file(self.data_dir.join(GUARD_FILENAME));
    }

    fn set_payment_guard(&self, guard: Option<OpenGradientPaymentGuard>) {
        let mut g = self.payment_guard.lock().unwrap_or_else(|e| e.into_inner());
        *g = guard.clone();
        let path = self.data_dir.join(GUARD_FILENAME);
        if let Some(ref rec) = guard {
            if let Ok(bytes) = serde_json::to_vec_pretty(rec) {
                let _ = write_owner_only_atomically(&path, &bytes);
            }
        } else {
            let _ = fs::remove_file(path);
        }
    }

    fn clear_payment_guard_for(&self, operation_id: Uuid) {
        let mut g = self.payment_guard.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|rec| rec.operation_id == operation_id) {
            *g = None;
            let _ = fs::remove_file(self.data_dir.join(GUARD_FILENAME));
        }
    }

    pub fn has_pending_payment_guard(&self) -> bool {
        let now = Utc::now().timestamp().max(0) as u64;
        let mut g = self.payment_guard.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref rec) = *g {
            if rec.is_expired(now) {
                *g = None;
                let _ = fs::remove_file(self.data_dir.join(GUARD_FILENAME));
                return false;
            }
            return true;
        }
        false
    }

    pub fn suite_status(&self, profile: SecurityProfile, wallet_address: Option<String>) -> OpenGradientSuiteStatus {
        let s = self.settings();
        let auth = self.load_auth();
        let auth_kind = if auth.refresh_uncertain_reason.is_some() {
            OpenGradientAuthKind::RefreshUncertain
        } else if auth.api_key.as_deref().is_some_and(|k| !k.is_empty()) {
            OpenGradientAuthKind::DeveloperApiKey
        } else if auth.access_token.as_deref().is_some_and(|k| !k.is_empty()) {
            OpenGradientAuthKind::ChatSession
        } else {
            OpenGradientAuthKind::None
        };
        let unresolved_operations = self
            .journal
            .lock()
            .map(|j| {
                j.records()
                    .iter()
                    .filter(|r| r.state == OperationState::OutcomeUnknown || r.cost_status == CostStatus::CostPending)
                    .count()
            })
            .unwrap_or(0);
        let allowed = profile == SecurityProfile::PrivateCloud;
        OpenGradientSuiteStatus {
            allowed_in_current_profile: allowed,
            profile_notice: (!allowed).then(|| profile.refusal_message("OpenGradient")),
            auth_kind,
            account_email: auth.email.clone(),
            relay_url: if auth_kind == OpenGradientAuthKind::ChatSession {
                auth.chat_api_base_url
                    .as_deref()
                    .map(|b| format!("{}{}", b.trim_end_matches('/'), OG_CHAT_OHTTP_PATH))
                    .unwrap_or_else(|| s.relay_url.clone())
            } else {
                s.relay_url.clone()
            },
            registry_rpc_url: s.registry_rpc_url,
            registry_address: s.registry_address,
            expected_pcr_hash: s.expected_pcr_hash,
            settlement_mode: s.settlement_mode,
            send_model_hint: s.send_model_hint,
            verify_before_release: s.verify_before_release,
            tor_qualified: self.tor_socks_proxy_raw().is_some(),
            wallet_address,
            payment_uncertain_pending: self.has_pending_payment_guard(),
            unresolved_operations,
            recent_receipts: self.recent_receipts(),
        }
    }

    pub fn recent_receipts(&self) -> Vec<OpenGradientProofReceipt> {
        self.receipts.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn list_models(&self) -> Vec<OpenGradientModelInfo> {
        curated_opengradient_models()
    }

    fn record_receipt(&self, receipt: OpenGradientProofReceipt) {
        if let Ok(mut g) = self.receipts.lock() {
            g.insert(0, receipt);
            g.truncate(MAX_RECEIPTS);
            if let Ok(bytes) = serde_json::to_vec_pretty(&*g) {
                let _ = write_owner_only_atomically(&self.data_dir.join(RECEIPTS_FILENAME), &bytes);
            }
        }
    }

    /// Starts loopback listener for `chat.opengradient.ai/cli-auth` browser sign-in and returns auth URL.
    pub fn build_cli_auth_url(callback_port: u16) -> String {
        format!("{OG_CLI_AUTH_URL}?callback=http%3A%2F%2F127.0.0.1%3A{callback_port}%2Fcallback&app=regents-cloak")
    }

    /// Persists an `opengradient-cli-auth` JSON bundle received over the loopback listener.
    pub fn ingest_cli_auth_bundle(&self, bundle: &Value) -> Result<(), OpenGradientError> {
        if bundle.get("type").and_then(Value::as_str) != Some("opengradient-cli-auth") {
            return Err(OpenGradientError::UnsupportedRequest("invalid opengradient-cli-auth bundle type".into()));
        }
        let access_token = bundle.get("access_token").and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OpenGradientError::UnsupportedRequest("cli-auth bundle missing access_token".into()))?;
        let refresh_token = bundle.get("refresh_token").and_then(Value::as_str).map(str::to_string);
        let cfg = bundle.get("config").and_then(Value::as_object);
        let chat_api_base = cfg.and_then(|c| c.get("chat_api_base_url")).and_then(Value::as_str).map(str::to_string);
        if let Some(ref base) = chat_api_base {
            let full = format!("{}{}", base.trim_end_matches('/'), OG_CHAT_OHTTP_PATH);
            validate_opengradient_relay_url(&full)?;
        }
        if let Some(addr) = cfg.and_then(|c| c.get("tee_registry_address")).and_then(Value::as_str)
            && !addr.trim().eq_ignore_ascii_case(OG_TEE_REGISTRY_ADDRESS)
        {
            return Err(OpenGradientError::DisallowedUrl(format!(
                "refused non-canonical tee_registry_address '{addr}'"
            )));
        }
        let supabase_url = match cfg.and_then(|c| c.get("supabase_url")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            Some(raw) => Some(validate_supabase_url(raw)?.as_str().trim_end_matches('/').to_string()),
            None => None,
        };
        if let Some(rpc) = cfg.and_then(|c| c.get("tee_registry_rpc_url")).and_then(Value::as_str) {
            validate_registry_rpc_url(rpc)?;
            let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            s.registry_rpc_url = rpc.to_string();
            s.registry_address = OG_TEE_REGISTRY_ADDRESS.to_string();
            let snap = s.clone();
            drop(s);
            let _ = self.save_settings(&snap);
        }

        let mut auth = self.load_auth();
        auth.api_key = None;
        auth.access_token = Some(access_token.to_string());
        auth.refresh_token = refresh_token;
        auth.expires_at_unix = bundle.get("expires_at").and_then(Value::as_i64);
        auth.email = bundle.pointer("/user/email").and_then(Value::as_str).map(str::to_string);
        auth.supabase_url = supabase_url;
        auth.supabase_anon_key = cfg.and_then(|c| c.get("supabase_anon_key")).and_then(Value::as_str).map(str::to_string);
        auth.chat_api_base_url = chat_api_base;
        auth.refresh_uncertain_reason = None;
        self.save_auth(&auth)
    }

    fn build_standard_http_client(&self, via_tor: bool) -> Result<reqwest::Client, OpenGradientError> {
        let mut b = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120));
        if via_tor {
            let proxy = self.resolve_tor_proxy_url()?;
            b = b.proxy(reqwest::Proxy::all(&proxy).map_err(|e| OpenGradientError::TorNotQualified(e.to_string()))?);
        }
        b.build().map_err(|e| OpenGradientError::Crypto(e.to_string()))
    }

    async fn resolve_bearer_and_relay(&self, via_tor: bool) -> Result<(String, String), OpenGradientError> {
        let _guard = self.refresh_lock.lock().await;
        let auth = self.load_auth();
        if let Some(ref reason) = auth.refresh_uncertain_reason {
            return Err(OpenGradientError::RefreshUncertain(reason.clone()));
        }
        let s = self.settings();
        if let Some(ref key) = auth.api_key && !key.is_empty() {
            let url = validate_opengradient_relay_url(&s.relay_url)?;
            return Ok((key.clone(), url.to_string()));
        }
        let Some(ref tok) = auth.access_token else {
            return Err(OpenGradientError::NotConfigured);
        };
        let relay = auth
            .chat_api_base_url
            .as_deref()
            .map(|b| format!("{}{}", b.trim_end_matches('/'), OG_CHAT_OHTTP_PATH))
            .unwrap_or_else(|| s.relay_url.clone());
        let valid_relay = validate_opengradient_relay_url(&relay)?.to_string();

        let now = Utc::now().timestamp();
        let needs_refresh = auth.expires_at_unix.is_some_and(|exp| now + 60 >= exp);
        if !needs_refresh {
            return Ok((tok.clone(), valid_relay));
        }
        // Serialized Supabase refresh with fail-closed RefreshUncertain recovery
        let (Some(sb_url), Some(anon_key), Some(refresh_tok)) =
            (&auth.supabase_url, &auth.supabase_anon_key, &auth.refresh_token)
        else {
            return Err(OpenGradientError::RefreshUncertain("session expired and refresh config missing".into()));
        };
        let valid_sb = validate_supabase_url(sb_url)?;
        let client = self.build_standard_http_client(via_tor)?;
        let endpoint = format!("{}/auth/v1/token?grant_type=refresh_token", valid_sb.as_str().trim_end_matches('/'));
        let resp = match client
            .post(&endpoint)
            .header("apikey", anon_key)
            .json(&json!({ "refresh_token": refresh_tok }))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let mut mutated = auth.clone();
                mutated.refresh_uncertain_reason = Some(format!("refresh network interruption: {e}"));
                let _ = self.save_auth(&mutated);
                return Err(OpenGradientError::RefreshUncertain(format!("refresh interrupted: {e}")));
            }
        };
        if !resp.status().is_success() {
            let mut mutated = auth.clone();
            mutated.refresh_uncertain_reason = Some(format!("HTTP {}", resp.status()));
            let _ = self.save_auth(&mutated);
            return Err(OpenGradientError::RefreshUncertain(format!("HTTP {}", resp.status())));
        }
        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                let mut mutated = auth.clone();
                mutated.refresh_uncertain_reason = Some(format!("refresh reply parse failed: {e}"));
                let _ = self.save_auth(&mutated);
                return Err(OpenGradientError::RefreshUncertain(e.to_string()));
            }
        };
        let Some(new_access) = body.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) else {
            let mut mutated = auth.clone();
            mutated.refresh_uncertain_reason = Some("missing access_token in refresh reply".into());
            let _ = self.save_auth(&mutated);
            return Err(OpenGradientError::RefreshUncertain("missing access_token in refresh reply".into()));
        };
        let new_refresh = body.get("refresh_token").and_then(Value::as_str).map(str::to_string).or(auth.refresh_token.clone());
        let mut updated = auth;
        updated.access_token = Some(new_access.clone());
        updated.refresh_token = new_refresh;
        updated.expires_at_unix = body.get("expires_at").and_then(Value::as_i64)
            .or_else(|| body.get("expires_in").and_then(Value::as_i64).map(|d| Utc::now().timestamp() + d));
        updated.refresh_uncertain_reason = None;
        self.save_auth(&updated)?;
        Ok((new_access, valid_relay))
    }

    pub async fn list_active_tees(&self, profile: SecurityProfile, via_tor: bool) -> Result<Vec<OpenGradientTeeSummary>, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient")));
        }
        let tees = self.load_or_fetch_tees(via_tor, true).await?;
        Ok(tees.into_iter().map(|t| t.summary()).collect())
    }

    async fn load_or_fetch_tees(&self, via_tor: bool, force_refresh: bool) -> Result<Vec<ResolvedTee>, OpenGradientError> {
        if !force_refresh && let Some(fresh) = self.tee_cache.lock().unwrap_or_else(|e| e.into_inner()).get_fresh() {
            return Ok(fresh);
        }
        let s = self.settings();
        let client = self.build_standard_http_client(via_tor)?;
        let tees = fetch_active_tees(&client, &s.registry_rpc_url, &s.registry_address, OG_DEFAULT_EXCLUDED_TEE_IDS).await?;
        self.tee_cache.lock().unwrap_or_else(|e| e.into_inner()).put(tees.clone());
        Ok(tees)
    }

    pub async fn opg_wallet_status(&self, profile: SecurityProfile, address: &str, via_tor: bool) -> Result<OpenGradientOpgWalletStatus, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient")));
        }
        let client = self.build_standard_http_client(via_tor)?;
        fetch_opg_wallet_status(&client, &self.settings().base_rpc_url, address).await
    }

    pub async fn approve_opg_permit2(
        &self,
        profile: SecurityProfile,
        wallet_key: &WalletSigningKey,
        wallet_address: &str,
        opg_cap_decimal: &str,
        via_tor: bool,
    ) -> Result<Value, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient")));
        }
        let _x402_lock = self.x402_gate.lock().await;
        if self.has_pending_payment_guard() {
            return Err(OpenGradientError::PaymentUncertainPending(
                "cannot modify Permit2 allowance while an x402 payment is pending".into(),
            ));
        }
        let wei = opg_decimal_to_wei_string(opg_cap_decimal)?;
        let client = self.build_standard_http_client(via_tor)?;
        let tx_hash = send_bounded_opg_permit2_approve(&client, &self.settings().base_rpc_url, wallet_key, wallet_address, &wei).await?;
        Ok(json!({ "txHash": tx_hash, "approvedOpgWei": wei }))
    }

    pub async fn doctor(&self, profile: SecurityProfile, wallet_address: Option<&str>, via_tor: bool) -> Result<Value, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient")));
        }
        let s = self.settings();
        let tees = self.load_or_fetch_tees(via_tor, true).await?;
        let ohttp_ok = select_tee(&tees, true, false, s.expected_pcr_hash.as_deref()).ok();
        let x402_ok = select_tee(&tees, false, true, s.expected_pcr_hash.as_deref()).ok();
        let opg = if let Some(addr) = wallet_address {
            self.opg_wallet_status(profile, addr, via_tor).await.ok()
        } else {
            None
        };
        Ok(json!({
            "activeTeeCount": tees.len(),
            "ohttpEligibleTee": ohttp_ok.as_ref().map(ResolvedTee::summary),
            "x402EligibleTee": x402_ok.as_ref().map(ResolvedTee::summary),
            "pcrPin": s.expected_pcr_hash,
            "settlementMode": s.settlement_mode,
            "opgWallet": opg,
            "disclosure": OG_UPSTREAM_DISCLOSURE,
        }))
    }

    /// Track 1 (`opengradient_private`): Confidential OHTTP over `chat-api` relay + local RSA-PSS verification.
    pub async fn run_private_ohttp(
        &self,
        profile: SecurityProfile,
        openai_body: &Value,
        via_tor: bool,
        spend_policy: &SpendPolicy,
        spend_sink: Option<&dyn OpenGradientSpendSink>,
    ) -> Result<OpenGradientChatResult, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient Private")));
        }
        let call = prepare_chat_call(openai_body)?;
        let (bearer, relay_url) = self.resolve_bearer_and_relay(via_tor).await?;
        let s = self.settings();
        let client = self.build_standard_http_client(via_tor)?;

        // SpendLedger reservation before dispatch (skipped when Cloak Incognito already holds outer reservation)
        let est_micro = 50_000u64;
        let prompt_hash = hex::encode(sha256(call.canonical.to_string().as_bytes()));
        let reservation_id = reserve_spend(spend_policy, spend_sink, "opengradient_private", None, est_micro)?;
        let op_rec = match self.journal.lock().unwrap_or_else(|e| e.into_inner())
            .begin(None, ProviderId::OpenGradientPrivate, reservation_id, prompt_hash, Utc::now())
        {
            Ok(r) => r,
            Err(e) => {
                if let (Some(rid), Some(sink)) = (reservation_id, spend_sink) { sink.release(rid, true); }
                return Err(OpenGradientError::Registry(e));
            }
        };

        for attempt in 0..2 {
            let tees = match self.load_or_fetch_tees(via_tor, attempt > 0).await {
                Ok(t) => t,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };
            let tee = match select_tee(&tees, true, false, s.expected_pcr_hash.as_deref()) {
                Ok(t) => t,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };
            let Some(hpke_pk) = tee.ohttp_public_key else {
                release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(OpenGradientError::Registry("selected TEE missing OHTTP X25519 key".into()));
            };
            let wire_bytes = match serde_json::to_vec(&call.wire) {
                Ok(b) => b,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(OpenGradientError::Crypto(e.to_string()));
                }
            };
            let sealed = match encapsulate_request(&hpke_pk, &wire_bytes, tee.ohttp_key_id) {
                Ok(s) => s,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };

            let _ = self.journal.lock().unwrap_or_else(|e| e.into_inner())
                .transition(op_rec.operation_id, OperationState::Accepted, None, Utc::now());

            let mut req = client
                .post(&relay_url)
                .header("content-type", OHTTP_REQUEST_MEDIA_TYPE)
                .header("accept", if call.stream { OHTTP_CHUNKED_RESPONSE_MEDIA_TYPE } else { OHTTP_RESPONSE_MEDIA_TYPE })
                .header("x-tee-id", &tee.tee_id)
                .header("authorization", format!("Bearer {bearer}"));
            if call.stream { req = req.header("x-ohttp-stream", "true"); }
            if s.send_model_hint {
                req = req.header("x-ohttp-model", &call.bare_model).header("x-ohttp-provider", &call.upstream_provider);
            }

            let resp = match req.body(sealed.wire.clone()).send().await {
                Ok(r) => r,
                Err(e) => {
                    mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(OpenGradientError::Upstream {
                        status: 502,
                        code: "ohttp_relay_io".into(),
                        message: format!("{OG_AMBIGUOUS_CHARGE_NOTICE} ({e})"),
                        retryable: false,
                    });
                }
            };
            let status = resp.status().as_u16();
            let raw_bytes = match resp.bytes().await {
                Ok(b) => b.to_vec(),
                Err(e) => {
                    mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(OpenGradientError::Upstream {
                        status: 502,
                        code: "ohttp_relay_body_io".into(),
                        message: format!("{OG_AMBIGUOUS_CHARGE_NOTICE} ({e})"),
                        retryable: false,
                    });
                }
            };
            if status >= 400 {
                let text = String::from_utf8_lossy(&raw_bytes).to_string();
                let is_tee_inactive = text.contains("tee_not_active");
                if is_tee_inactive && attempt == 0 {
                    self.tee_cache.lock().unwrap_or_else(|e| e.into_inner()).invalidate(Some(&tee.tee_id));
                    continue; // Relay did not forward or bill; reseal to fresh registry TEE
                }
                if status >= 500 {
                    mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                } else {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                }
                return Err(OpenGradientError::Upstream {
                    status,
                    code: if is_tee_inactive { "tee_not_active".into() } else { format!("relay_http_{status}") },
                    message: text,
                    retryable: false,
                });
            }

            let (inner_body, reply_text, proof) = if call.stream {
                let sse_plain = match decrypt_chunked_response(&sealed.chunked_response_secret, &sealed.enc, &raw_bytes) {
                    Ok(p) => p,
                    Err(e) => { mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id); return Err(e); }
                };
                match parse_and_verify_sse_stream(&call.canonical, &sse_plain, &tee.signing_key_der, &tee.tee_id) {
                    Ok((txt, tool_calls, last_finish, final_frame, prf)) => {
                        let mut message = json!({
                            "role": "assistant",
                            "content": if txt.is_empty() && !tool_calls.is_empty() { Value::Null } else { Value::String(txt.clone()) }
                        });
                        if !tool_calls.is_empty() {
                            message["tool_calls"] = Value::Array(tool_calls);
                        }
                        let finish_reason = last_finish.as_deref().unwrap_or("stop");
                        let synthesized = json!({
                            "id": final_frame.get("id").cloned().unwrap_or_else(|| json!(format!("og-ohttp-{}", op_rec.operation_id))),
                            "object": "chat.completion",
                            "model": call.bare_model,
                            "choices": [{"index": 0, "message": message, "finish_reason": finish_reason}],
                            "usage": final_frame.get("usage").cloned().unwrap_or(Value::Null),
                            "tee_id": prf.tee_id, "tee_signature": prf.signature_b64,
                            "tee_request_hash": prf.request_hash, "tee_output_hash": prf.output_hash,
                            "tee_timestamp": prf.timestamp,
                        });
                        (synthesized, txt, prf)
                    }
                    Err(e) => { mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id); return Err(e); }
                }
            } else {
                let plain = match decrypt_single_response(&sealed.response_secret, &sealed.enc, &raw_bytes) {
                    Ok(p) => p,
                    Err(e) => { mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id); return Err(e); }
                };
                let decoded: Value = match serde_json::from_slice(&plain) {
                    Ok(v) => v,
                    Err(_) => {
                        mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                        return Err(OpenGradientError::VerificationFailed("decrypted OHTTP reply is not valid JSON".into()));
                    }
                };
                let inner = if let (Some(st), Some(b)) = (decoded.get("status").and_then(Value::as_u64), decoded.get("body")) {
                    if st >= 400 {
                        mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                        return Err(OpenGradientError::Upstream { status: st as u16, code: "tee_inner_error".into(), message: b.to_string(), retryable: false });
                    }
                    b.clone()
                } else {
                    decoded
                };
                let content = response_content_for_hash(&inner);
                let prf = match verify_tee_response(&call.canonical, &inner, &content, &tee.signing_key_der, &tee.tee_id) {
                    Ok(p) => p,
                    Err(e) => { mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id); return Err(e); }
                };
                (inner, content, prf)
            };

            if let (Some(rid), Some(sink)) = (reservation_id, spend_sink) {
                sink.settle_detailed(rid, est_micro, None, crate::spend_guard::SpendCostSource::Estimated);
            }
            let _ = self.journal.lock().unwrap_or_else(|e| e.into_inner())
                .transition(op_rec.operation_id, OperationState::Completed, Some(CostStatus::Estimated), Utc::now());
            let receipt = OpenGradientProofReceipt {
                operation_id: op_rec.operation_id,
                mode: OpenGradientMode::ConfidentialOhttp,
                model: call.bare_model.clone(),
                upstream_provider: call.upstream_provider.clone(),
                tee_id: proof.tee_id,
                tee_endpoint: tee.endpoint,
                pcr_hash: tee.pcr_hash,
                request_hash: proof.request_hash,
                output_hash: proof.output_hash,
                timestamp: proof.timestamp,
                signature_b64: proof.signature_b64,
                verified_locally: true,
                tls_cert_pinned: false,
                relay_saw_plaintext: false,
                enclave_saw_client_ip: false,
                upstream_provider_received_plaintext: true,
                settlement_mode: None,
                payment_tx_hash: None,
                processing_hash: None,
                settlement_tx_hash: None,
                settlement_blob_id: None,
                cost_opg_wei: inner_body.pointer("/opengradient/cost_opg").map(Value::to_string),
                cost_usd: inner_body.pointer("/opengradient/cost_usd").and_then(Value::as_f64),
                cost_status: CostStatus::Estimated,
                charge_notice: None,
                disclosure: OG_UPSTREAM_DISCLOSURE.into(),
                recorded_at: Utc::now(),
            };
            self.record_receipt(receipt.clone());
            return Ok(OpenGradientChatResult { operation_id: op_rec.operation_id, body: inner_body, text: reply_text, receipt });
        }

        release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
        Err(OpenGradientError::Registry("TEE rotated out during OHTTP retry".into()))
    }

    /// Track 2 (`opengradient_verified`): Direct x402 Base `$OPG` Permit2 + pinned TEE TLS + local RSA-PSS verification.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_verified_x402(
        &self,
        profile: SecurityProfile,
        openai_body: &Value,
        wallet_key: &WalletSigningKey,
        wallet_address: &str,
        settlement_override: Option<OpenGradientSettlementMode>,
        via_tor: bool,
        spend_policy: &SpendPolicy,
        spend_sink: Option<&dyn OpenGradientSpendSink>,
    ) -> Result<OpenGradientChatResult, OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message("OpenGradient Verified")));
        }
        let _x402_lock = self.x402_gate.lock().await;
        if self.has_pending_payment_guard() {
            return Err(OpenGradientError::PaymentUncertainPending(
                "previous Base $OPG x402 authorization is still pending reconciliation".into(),
            ));
        }
        let mut body_non_stream = openai_body.clone();
        if let Some(m) = body_non_stream.as_object_mut() { m.insert("stream".into(), Value::Bool(false)); }
        let call = prepare_chat_call(&body_non_stream)?;
        let s = self.settings();
        let settlement = settlement_override.unwrap_or(s.settlement_mode);
        let tees = self.load_or_fetch_tees(via_tor, false).await?;
        let tee = select_tee(&tees, false, true, s.expected_pcr_hash.as_deref())?;
        let valid_endpoint = validate_tee_endpoint_url(&tee.endpoint)?;
        let chat_url = format!("{}/v1/chat/completions", valid_endpoint.as_str().trim_end_matches('/'));
        let resolved_tor = if via_tor { Some(self.resolve_tor_proxy_url()?) } else { None };
        let pinned_client = build_pinned_tee_http_client(&tee.tls_cert_der, resolved_tor.as_deref(), via_tor)?;

        let est_micro = 50_000u64;
        let prompt_hash = hex::encode(sha256(call.canonical.to_string().as_bytes()));
        let reservation_id = reserve_spend(
            spend_policy,
            spend_sink,
            "opengradient_verified",
            Some(&tee.payment_address),
            est_micro,
        )?;
        let op_rec = match self.journal.lock().unwrap_or_else(|e| e.into_inner())
            .begin(None, ProviderId::OpenGradientVerified, reservation_id, prompt_hash, Utc::now())
        {
            Ok(r) => r,
            Err(e) => {
                if let (Some(rid), Some(sink)) = (reservation_id, spend_sink) { sink.release(rid, true); }
                return Err(OpenGradientError::Registry(e));
            }
        };

        // Step 1: Probe for x402 402 Payment-Required challenge (zero payment signed yet)
        let first = match pinned_client
            .post(&chat_url)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {OG_X402_PLACEHOLDER_KEY}"))
            .header("x-settlement-type", settlement.wire_value())
            .json(&call.wire)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(OpenGradientError::Upstream { status: 503, code: "tee_tls_or_connect".into(), message: e.to_string(), retryable: false });
            }
        };

        let (final_resp, signed_nonce) = if first.status().as_u16() == 402 {
            let Some(pr_header) = first.headers().get("payment-required").and_then(|v| v.to_str().ok()) else {
                release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(OpenGradientError::Payment("402 response missing PAYMENT-REQUIRED header".into()));
            };
            let max_opg_wei = match opg_decimal_to_wei_string(&s.max_turn_opg).and_then(|w| Ok(parse_decimal_uint256_be(&w)?)) {
                Ok(w) => w,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };
            let challenge = match parse_opg_x402_challenge(pr_header, &tee.payment_address, &max_opg_wei) {
                Ok(c) => c,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };
            if spend_policy.enabled
                && !spend_policy.allowed_recipients.is_empty()
                && !spend_policy.allowed_recipients.contains(&challenge.pay_to.to_ascii_lowercase())
            {
                release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(OpenGradientError::BudgetRejected(format!(
                    "x402 recipient {} is not in SpendPolicy allowed_recipients",
                    challenge.pay_to
                )));
            }
            let now_unix = Utc::now().timestamp().max(0) as u64;
            let (payment_sig_header, nonce_dec) = match sign_opg_permit2_payment_header(wallet_key, wallet_address, &challenge, now_unix) {
                Ok(v) => v,
                Err(e) => {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(e);
                }
            };

            // Persist pre-dispatch payment guard + journal Accepted BEFORE transmitting signed x402 header
            self.set_payment_guard(Some(OpenGradientPaymentGuard {
                operation_id: op_rec.operation_id,
                wallet_address: wallet_address.to_string(),
                nonce_decimal: nonce_dec.clone(),
                amount_wei_decimal: challenge.amount_wei_decimal.clone(),
                tee_id: tee.tee_id.clone(),
                expires_at_unix: now_unix.saturating_add(challenge.max_timeout_seconds).saturating_add(30),
                recorded_at: Utc::now(),
            }));
            let _ = self.journal.lock().unwrap_or_else(|e| e.into_inner())
                .transition(op_rec.operation_id, OperationState::Accepted, None, Utc::now());

            let paid = match pinned_client
                .post(&chat_url)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {OG_X402_PLACEHOLDER_KEY}"))
                .header("x-settlement-type", settlement.wire_value())
                .header("payment-signature", payment_sig_header)
                .json(&call.wire)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                    return Err(OpenGradientError::Upstream {
                        status: 502,
                        code: "x402_post_sign_lost".into(),
                        message: format!("{OG_AMBIGUOUS_CHARGE_NOTICE} ({e})"),
                        retryable: false,
                    });
                }
            };
            (paid, Some(nonce_dec))
        } else {
            (first, None)
        };

        let status = final_resp.status().as_u16();
        let hdr = |name: &str| final_resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let processing_hash = hdr("x-processing-hash");
        let settlement_tx_hash = hdr("x-settlement-tx-hash");
        let settlement_blob_id = hdr("x-settlement-walrus-blob-id");
        let payment_response_tx = hdr("payment-response")
            .or_else(|| hdr("x-payment-response"))
            .and_then(|raw| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, raw.trim()).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("transaction").or_else(|| v.get("txHash")).and_then(Value::as_str).map(str::to_string));
        let body_bytes = match final_resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                if signed_nonce.is_some() {
                    mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                } else {
                    release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
                }
                return Err(OpenGradientError::Upstream {
                    status: 502,
                    code: "x402_body_io".into(),
                    message: format!("{OG_AMBIGUOUS_CHARGE_NOTICE} ({e})"),
                    retryable: false,
                });
            }
        };

        if status >= 400 {
            if signed_nonce.is_some() {
                mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
            } else {
                release_pre_dispatch(self, spend_sink, reservation_id, op_rec.operation_id);
            }
            return Err(OpenGradientError::Upstream {
                status,
                code: format!("x402_http_{status}"),
                message: String::from_utf8_lossy(&body_bytes).to_string(),
                retryable: false,
            });
        }

        let inner: Value = match serde_json::from_slice(&body_bytes) {
            Ok(v) => v,
            Err(_) => {
                mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(OpenGradientError::VerificationFailed("TEE response not valid JSON".into()));
            }
        };
        let content = response_content_for_hash(&inner);
        let proof = match verify_tee_response(&call.canonical, &inner, &content, &tee.signing_key_der, &tee.tee_id) {
            Ok(p) => p,
            Err(e) => {
                mark_ambiguous(self, spend_sink, reservation_id, op_rec.operation_id);
                return Err(e);
            }
        };

        self.clear_payment_guard_for(op_rec.operation_id);
        let cost_usd = inner.pointer("/opengradient/cost_usd").and_then(Value::as_f64);
        let cost_opg_wei = inner.pointer("/opengradient/cost_opg").map(Value::to_string);
        let actual_micro = cost_usd.map(|u| (u * 1_000_000.0).ceil().max(1.0) as u64).unwrap_or(est_micro);
        if let (Some(rid), Some(sink)) = (reservation_id, spend_sink) {
            let src = if cost_usd.is_some() { crate::spend_guard::SpendCostSource::Reported } else { crate::spend_guard::SpendCostSource::Estimated };
            sink.settle_detailed(rid, actual_micro, payment_response_tx.clone(), src);
        }
        let _ = self.journal.lock().unwrap_or_else(|e| e.into_inner())
            .transition(op_rec.operation_id, OperationState::Completed, Some(CostStatus::Settled), Utc::now());

        let receipt = OpenGradientProofReceipt {
            operation_id: op_rec.operation_id,
            mode: OpenGradientMode::WalletVerified,
            model: call.bare_model,
            upstream_provider: call.upstream_provider,
            tee_id: proof.tee_id,
            tee_endpoint: tee.endpoint,
            pcr_hash: tee.pcr_hash,
            request_hash: proof.request_hash,
            output_hash: proof.output_hash,
            timestamp: proof.timestamp,
            signature_b64: proof.signature_b64,
            verified_locally: true,
            tls_cert_pinned: true,
            relay_saw_plaintext: false,
            enclave_saw_client_ip: true,
            upstream_provider_received_plaintext: true,
            settlement_mode: Some(settlement),
            payment_tx_hash: payment_response_tx,
            processing_hash,
            settlement_tx_hash,
            settlement_blob_id,
            cost_opg_wei,
            cost_usd,
            cost_status: if cost_usd.is_some() { CostStatus::Settled } else { CostStatus::Estimated },
            charge_notice: None,
            disclosure: OG_UPSTREAM_DISCLOSURE.into(),
            recorded_at: Utc::now(),
        };
        self.record_receipt(receipt.clone());
        Ok(OpenGradientChatResult { operation_id: op_rec.operation_id, body: inner, text: content, receipt })
    }
}

fn reserve_spend(
    policy: &SpendPolicy,
    sink: Option<&dyn OpenGradientSpendSink>,
    provider: &str,
    recipient: Option<&str>,
    max_micro_usd: u64,
) -> Result<Option<Uuid>, OpenGradientError> {
    let Some(sink) = sink else { return Ok(None); };
    if !policy.enabled { return Ok(None); }
    let is_verified = provider == "opengradient_verified";
    let quote = SpendQuote {
        idempotency_key: Uuid::new_v4().to_string(),
        app_id: None,
        service: "OpenGradient".into(),
        provider: provider.into(),
        network: is_verified.then_some(PaymentNetworkId::Base),
        expected_chain_id: is_verified.then_some(super::OG_BASE_CHAIN_ID),
        asset: if is_verified { "OPG".into() } else { "USD".into() },
        max_micro_usd,
        leaves_this_device: "OpenGradient TEE request".into(),
        recipient: recipient.map(str::to_string),
        funding_kind: if is_verified { SpendFundingKind::WalletPayment } else { SpendFundingKind::AccountCredit },
    };
    match sink.authorize(&quote, policy, Utc::now()) {
        SpendDecision::Approved { reservation_id } => Ok(Some(reservation_id)),
        SpendDecision::IdempotentReplay { .. } => Err(OpenGradientError::BudgetRejected("duplicate spend authorization".into())),
        SpendDecision::Rejected(reason) => Err(OpenGradientError::BudgetRejected(format!("{reason:?}"))),
    }
}

fn release_pre_dispatch(
    svc: &OpenGradientService,
    sink: Option<&dyn OpenGradientSpendSink>,
    reservation_id: Option<Uuid>,
    operation_id: Uuid,
) {
    if let (Some(rid), Some(s)) = (reservation_id, sink) { s.release(rid, true); }
    let _ = svc.journal.lock().unwrap_or_else(|e| e.into_inner())
        .transition(operation_id, OperationState::NotSent, Some(CostStatus::Settled), Utc::now());
}

fn mark_ambiguous(
    svc: &OpenGradientService,
    sink: Option<&dyn OpenGradientSpendSink>,
    reservation_id: Option<Uuid>,
    operation_id: Uuid,
) {
    if let (Some(rid), Some(s)) = (reservation_id, sink) { s.mark_ambiguous(rid); }
    let _ = svc.journal.lock().unwrap_or_else(|e| e.into_inner())
        .transition(operation_id, OperationState::OutcomeUnknown, Some(CostStatus::CostPending), Utc::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opengradient::{
        OG_BASE_NETWORK, OG_BASE_OPG_ADDRESS,
        ohttp::{KEY_CONFIG_ID, test_helpers::{encrypt_chunked_response_for_test, encrypt_single_response_for_test}},
        registry::decode_tee_info_array,
        verify::python_json_dumps_sorted,
        x402::{PinnedDerCertVerifier, encode_opg_permit2_approve_calldata},
    };
    use rustls::client::danger::ServerCertVerifier;
    use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

    #[test]
    fn ohttp_single_and_chunked_roundtrip_and_tamper_detection() {
        let recipient_pk = [0x42u8; 32];
        let prompt_bytes = br#"{"model":"claude-haiku-4-5","messages":[{"role":"user","content":"secret-canary"}]}"#;
        let enc = encapsulate_request(&recipient_pk, prompt_bytes, KEY_CONFIG_ID).unwrap();
        // Relay sees ciphertext only: canary must NEVER appear in outer wire bytes
        assert!(!enc.wire.windows(13).any(|w| w == b"secret-canary"));
        assert_eq!(&enc.wire[..7], &[0x01, 0x00, 0x20, 0x00, 0x01, 0x00, 0x03]);

        // Single-shot response roundtrip + tamper fail-closed
        let resp_nonce = [0x11u8; 32];
        let sealed_single = encrypt_single_response_for_test(&enc.response_secret, &enc.enc, resp_nonce, br#"{"ok":true}"#);
        let opened = decrypt_single_response(&enc.response_secret, &enc.enc, &sealed_single).unwrap();
        assert_eq!(opened, br#"{"ok":true}"#);
        let mut tampered = sealed_single.clone();
        *tampered.last_mut().unwrap() ^= 0xff;
        assert!(decrypt_single_response(&enc.response_secret, &enc.enc, &tampered).is_err());

        // Chunked OHTTP stream roundtrip + truncation fail-closed
        let sealed_chunked = encrypt_chunked_response_for_test(
            &enc.chunked_response_secret, &enc.enc, [0x22u8; 32],
            &[b"data: {\"a\":1}\n\n", b"data: {\"b\":2}\n\n"], b"data: [DONE]\n\n",
        );
        let opened_stream = decrypt_chunked_response(&enc.chunked_response_secret, &enc.enc, &sealed_chunked).unwrap();
        assert_eq!(opened_stream, b"data: {\"a\":1}\n\ndata: {\"b\":2}\n\ndata: [DONE]\n\n");
        assert!(decrypt_chunked_response(&enc.chunked_response_secret, &enc.enc, &sealed_chunked[..sealed_chunked.len() - 5]).is_err());
    }

    #[test]
    fn python_canonical_json_matches_gateway_hashing_contract() {
        let req = json!({
            "model": "anthropic/claude-haiku-4-5",
            "max_completion_tokens": 256,
            "messages": [{"role": "developer", "content": "Be brief"}, {"role": "user", "content": "café ☕"}],
            "tool_choice": "auto"
        });
        let prep = prepare_chat_call(&req).unwrap();
        assert_eq!(prep.bare_model, "claude-haiku-4-5");
        assert_eq!(prep.upstream_provider, "anthropic");
        let dumped = python_json_dumps_sorted(&prep.canonical);
        // Sorted keys, Python spaces, developer->system, max_completion_tokens->max_tokens, ASCII \u escapes, 0.0 float
        assert_eq!(
            dumped,
            r#"{"max_tokens": 256, "messages": [{"content": "Be brief", "role": "system"}, {"content": "caf\u00e9 \u2615", "role": "user"}], "model": "claude-haiku-4-5", "temperature": 0.0}"#
        );
        // n > 1 rejected fail-closed
        assert!(prepare_chat_call(&json!({"model": "gpt-5", "n": 2, "messages": [{"role": "user", "content": "hi"}]})).is_err());
    }

    #[test]
    fn x402_opg_18_decimal_permit2_and_pinned_tls_and_profile_guards() {
        let (addr, sk_hex) = crate::credentials::generate_secp256k1_evm_keypair();
        let sk = WalletSigningKey::new(sk_hex);
        let tee_pay = "0x1111111111111111111111111111111111111111";
        // 25 OPG > u64::MAX (25 * 10^18 = 25000000000000000000) — proves 256-bit uint256 math works!
        let challenge_json = json!({
            "x402Version": 2,
            "accepts": [{
                "scheme": "upto",
                "network": OG_BASE_NETWORK,
                "asset": OG_BASE_OPG_ADDRESS,
                "payTo": tee_pay,
                "amount": "25000000000000000000",
                "maxTimeoutSeconds": 120
            }]
        });
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, serde_json::to_vec(&challenge_json).unwrap());
        let cap_30 = parse_decimal_uint256_be("30000000000000000000").unwrap();
        let cap_10 = parse_decimal_uint256_be("10000000000000000000").unwrap();
        assert!(parse_opg_x402_challenge(&b64, tee_pay, &cap_10).is_err());
        // Mismatched payTo vs registry paymentAddress fails closed!
        assert!(parse_opg_x402_challenge(&b64, "0x2222222222222222222222222222222222222222", &cap_30).is_err());
        let ch = parse_opg_x402_challenge(&b64, tee_pay, &cap_30).unwrap();
        let (header, nonce) = sign_opg_permit2_payment_header(&sk, &addr, &ch, 1_760_000_000).unwrap();
        assert!(!header.is_empty() && !nonce.is_empty());

        // Unbounded uint256::MAX Permit2 approval rejected fail-closed
        assert!(encode_opg_permit2_approve_calldata("115792089237316195423570985008687907853269984665640564039457584007913129639935").is_err());
        assert_eq!(encode_opg_permit2_approve_calldata("5000000000000000000").unwrap().len(), 68);

        // PinnedDerCertVerifier accepts exact leaf DER and rejects any other DER
        let verifier = PinnedDerCertVerifier::new(vec![1, 2, 3, 4]);
        let sn = ServerName::try_from("tee.example.com").unwrap();
        assert!(verifier.verify_server_cert(&CertificateDer::from(vec![1, 2, 3, 4]), &[], &sn, &[], UnixTime::now()).is_ok());
        assert!(verifier.verify_server_cert(&CertificateDer::from(vec![9, 9, 9, 9]), &[], &sn, &[], UnixTime::now()).is_err());

        // Profile and allowlist checks
        let dir = tempfile::tempdir().unwrap();
        let svc = OpenGradientService::new(dir.path().to_path_buf(), None);
        assert!(!svc.suite_status(SecurityProfile::LocalOnly, None).allowed_in_current_profile);
        assert!(!svc.suite_status(SecurityProfile::AnonCloud, None).allowed_in_current_profile);
        assert!(svc.suite_status(SecurityProfile::PrivateCloud, None).allowed_in_current_profile);
        assert_eq!(svc.settings().settlement_mode, OpenGradientSettlementMode::Private);
        assert!(validate_opengradient_relay_url("https://chat-api.memchat.io/api/v1/developer/ohttp").is_ok());
        assert!(validate_opengradient_relay_url("https://chat-api.opengradient.ai/api/v1/chat/ohttp").is_ok());
        assert!(validate_opengradient_relay_url("https://evil.example/api/v1/developer/ohttp").is_err());
        assert!(validate_tee_endpoint_url("https://127.0.0.1:443").is_err());
        assert!(validate_tee_endpoint_url("https://10.0.0.5:443").is_err());
        assert!(validate_tee_endpoint_url("https://[::ffff:127.0.0.1]:443").is_err());
        assert!(validate_tee_endpoint_url("https://100.64.0.1:443").is_err());
        assert!(validate_tee_endpoint_url("https://255.255.255.255:443").is_err());
        assert!(decode_tee_info_array(&[0u8; 10], &[]).is_err());

        // H1 regression: Track 2 SpendLedger::authorize passes under default SpendPolicy (network=Base, recipient=payTo)
        let ledger = Mutex::new(SpendLedger::in_memory());
        let def_pol = SpendPolicy::enabled_defaults();
        let rid = reserve_spend(&def_pol, Some(&ledger), "opengradient_verified", Some(tee_pay), 50_000)
            .expect("Track 2 reserve_spend must succeed under default SpendPolicy");
        assert!(rid.is_some());

        // H2 regression: rogue extra.spender and empty expected_tee_payment_address fail closed
        let rogue_challenge = json!({
            "x402Version": 2,
            "accepts": [{
                "scheme": "upto",
                "network": OG_BASE_NETWORK,
                "asset": OG_BASE_OPG_ADDRESS,
                "payTo": tee_pay,
                "amount": "1000000000000000000",
                "extra": { "spender": "0x9999999999999999999999999999999999999999" }
            }]
        });
        let rogue_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, serde_json::to_vec(&rogue_challenge).unwrap());
        assert!(parse_opg_x402_challenge(&rogue_b64, tee_pay, &cap_30).is_err());
        assert!(parse_opg_x402_challenge(&b64, "", &cap_30).is_err());

        // H3 regression: non-canonical tee_registry_address & non-allowlisted supabase_url rejected; api_key cleared on CLI-Auth
        svc.set_api_key(Some("df_sk_old".into())).unwrap();
        assert!(svc.ingest_cli_auth_bundle(&json!({
            "type": "opengradient-cli-auth", "access_token": "tok",
            "config": { "tee_registry_address": "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef" }
        })).is_err());
        assert!(svc.ingest_cli_auth_bundle(&json!({
            "type": "opengradient-cli-auth", "access_token": "tok",
            "config": { "supabase_url": "https://evil.example" }
        })).is_err());
        svc.ingest_cli_auth_bundle(&json!({
            "type": "opengradient-cli-auth", "access_token": "tok_new",
            "user": { "email": "alice@example.com" },
            "config": { "supabase_url": "https://abc.supabase.co" }
        })).unwrap();
        assert_eq!(svc.suite_status(SecurityProfile::PrivateCloud, None).auth_kind, OpenGradientAuthKind::ChatSession);
    }
}
