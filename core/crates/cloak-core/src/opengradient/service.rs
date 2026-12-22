//! Unified cross-platform [`OpenGradientService`] coordinating both:
//! - Track 1 (`opengradient_private`): Confidential OHTTP (API key or CLI-auth session)
//! - Track 2 (`opengradient_verified`): Direct `$OPG` x402 with pinned TEE TLS + isolated wallet
//!
//! Plus pre-dispatch `OperationJournal`, `OpenGradientPaymentGuard`, and serialized refresh authority.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{
    OG_AMBIGUOUS_CHARGE_NOTICE, OG_BASE_MAINNET_RPC, OG_CHAT_OHTTP_PATH, OG_CLI_AUTH_URL,
    OG_DEFAULT_DEVELOPER_RELAY_URL, OG_DEFAULT_EXCLUDED_TEE_IDS, OG_REGISTRY_RPC_URL,
    OG_TEE_REGISTRY_ADDRESS, OG_UPSTREAM_DISCLOSURE, OG_X402_PLACEHOLDER_KEY,
    OpenGradientAuthKind, OpenGradientChatResult, OpenGradientError, OpenGradientMode,
    OpenGradientModelInfo, OpenGradientOpgWalletStatus, OpenGradientProofReceipt,
    OpenGradientSettlementMode, OpenGradientSuiteStatus, OpenGradientTeeSummary,
    curated_opengradient_models, opg_decimal_to_wei_string, opg_decimal_to_wei_string_allowing_zero,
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
    integration_kit::{JsonParams, TypedStore, checked_micro_usd_from_f64},
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{
        PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendPolicy, SpendQuote,
    },
    state::sha256,
    storage::{
        ReceiptHistory, SecretStore, read_json_opt, remove_file_if_exists,
        write_json_pretty_atomically,
    },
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

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn unsup(msg: impl Into<String>) -> OpenGradientError {
    OpenGradientError::UnsupportedRequest(msg.into())
}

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

pub use crate::spend_guard::SpendSink as OpenGradientSpendSink;

struct DispatchInit<'a> {
    provider_id: ProviderId,
    provider_slug: &'a str,
    recipient: Option<&'a str>,
    max_micro_usd: u64,
    call: &'a super::verify::PreparedCall,
    spend_policy: &'a SpendPolicy,
    spend_sink: Option<&'a dyn OpenGradientSpendSink>,
}

pub struct OpenGradientService {
    data_dir: PathBuf,
    settings_store: TypedStore<OpenGradientSettings>,
    secret_store: SecretStore,
    tor: crate::TorSocksResolver,
    settings: Mutex<OpenGradientSettings>,
    tee_cache: Mutex<TeeCache>,
    journal: Mutex<OperationJournal>,
    receipts: ReceiptHistory<OpenGradientProofReceipt>,
    payment_guard: Mutex<Option<OpenGradientPaymentGuard>>,
    refresh_lock: AsyncMutex<()>,
    x402_gate: AsyncMutex<()>,
}

impl OpenGradientService {
    pub fn new(data_dir: PathBuf, tor_socks_proxy: Option<String>) -> Self {
        let settings_store = TypedStore::new(data_dir.join(SETTINGS_FILENAME));
        let settings = settings_store.load_read_only().unwrap_or_default();
        let receipts = ReceiptHistory::load(data_dir.join(RECEIPTS_FILENAME), MAX_RECEIPTS);
        let guard = read_json_opt(&data_dir.join(GUARD_FILENAME));
        let journal = OperationJournal::open(data_dir.join(JOURNAL_FILENAME));
        Self {
            secret_store: SecretStore::new(data_dir.clone()),
            settings_store,
            data_dir,
            tor: crate::TorSocksResolver::new(tor_socks_proxy),
            settings: Mutex::new(settings),
            tee_cache: Mutex::new(TeeCache::default()),
            journal: Mutex::new(journal),
            receipts,
            payment_guard: Mutex::new(guard),
            refresh_lock: AsyncMutex::new(()),
            x402_gate: AsyncMutex::new(()),
        }
    }

    pub fn set_tor_socks_proxy(&self, tor_socks_proxy: Option<String>) { self.tor.set(tor_socks_proxy); }

    fn require_private_cloud(profile: SecurityProfile, feature: &str) -> Result<(), OpenGradientError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OpenGradientError::ProfileBlocked(profile.refusal_message(feature)));
        }
        Ok(())
    }

    fn update_settings(&self, mutate: impl FnOnce(&mut OpenGradientSettings)) -> Result<OpenGradientSettings, OpenGradientError> {
        let snap = {
            let mut s = lock_unpoisoned(&self.settings);
            mutate(&mut s);
            s.clone()
        };
        self.settings_store.save_atomic(&snap).map_err(|e| OpenGradientError::Registry(e.to_string()))?;
        Ok(snap)
    }

    fn fail_refresh_uncertain(&self, auth: &SealedOpenGradientAuth, reason: String) -> OpenGradientError {
        let mut mutated = auth.clone();
        mutated.refresh_uncertain_reason = Some(reason.clone());
        let _ = self.save_auth(&mutated);
        OpenGradientError::RefreshUncertain(reason)
    }

    pub fn settings(&self) -> OpenGradientSettings { lock_unpoisoned(&self.settings).clone() }

    fn load_auth(&self) -> SealedOpenGradientAuth {
        self.secret_store.load_sealed_json(&self.data_dir.join(SECRETS_FILENAME), SECRETS_ENTROPY).ok().flatten().unwrap_or_default()
    }

    fn save_auth(&self, auth: &SealedOpenGradientAuth) -> Result<(), OpenGradientError> {
        self.secret_store.save_sealed_json(&self.data_dir.join(SECRETS_FILENAME), auth, SECRETS_ENTROPY)?;
        Ok(())
    }

    pub fn set_api_key(&self, api_key: Option<String>) -> Result<(), OpenGradientError> {
        let mut auth = self.load_auth();
        auth.api_key = api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        auth.refresh_uncertain_reason = None;
        self.save_auth(&auth)
    }

    pub fn disconnect(&self) -> Result<(), OpenGradientError> {
        let _ = remove_file_if_exists(&self.data_dir.join(SECRETS_FILENAME));
        Ok(())
    }

    pub fn set_pcr_pin(&self, pcr_hash: Option<String>) -> Result<OpenGradientSettings, OpenGradientError> {
        let cleaned = pcr_hash.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        if let Some(ref p) = cleaned {
            let h = p.strip_prefix("0x").unwrap_or(p);
            if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(unsup("expected_pcr_hash must be a 32-byte 0x hex string"));
            }
        }
        let snap = self.update_settings(|s| {
            s.expected_pcr_hash = cleaned.map(|p| if p.starts_with("0x") { p } else { format!("0x{p}") });
        })?;
        lock_unpoisoned(&self.tee_cache).invalidate(None);
        Ok(snap)
    }

    pub fn set_settlement_mode(&self, mode: OpenGradientSettlementMode) -> Result<OpenGradientSettings, OpenGradientError> {
        self.update_settings(|s| s.settlement_mode = mode)
    }

    pub fn set_relay_url(&self, relay_url: &str) -> Result<OpenGradientSettings, OpenGradientError> {
        let valid = validate_opengradient_relay_url(relay_url)?;
        self.update_settings(|s| s.relay_url = valid.to_string())
    }

    fn clear_guard_locked(&self, g: &mut Option<OpenGradientPaymentGuard>) {
        *g = None;
        let _ = remove_file_if_exists(&self.data_dir.join(GUARD_FILENAME));
    }
    pub fn clear_expired_or_reconciled_guard(&self) { self.clear_guard_locked(&mut lock_unpoisoned(&self.payment_guard)); }
    fn try_set_payment_guard(&self, rec: OpenGradientPaymentGuard) -> Result<(), OpenGradientError> {
        let mut g = lock_unpoisoned(&self.payment_guard);
        write_json_pretty_atomically(&self.data_dir.join(GUARD_FILENAME), &rec)
            .map_err(|e| OpenGradientError::Payment(format!("Could not persist x402 payment guard: {e}")))?;
        *g = Some(rec);
        Ok(())
    }
    fn clear_payment_guard_for(&self, operation_id: Uuid) {
        let mut g = lock_unpoisoned(&self.payment_guard);
        if g.as_ref().is_some_and(|rec| rec.operation_id == operation_id) { self.clear_guard_locked(&mut g); }
    }
    /// Strictly side-effect-free check for an unresolved x402 payment guard.
    pub fn has_pending_payment_guard(&self) -> bool {
        lock_unpoisoned(&self.payment_guard).is_some()
    }

    pub fn suite_status(&self, profile: SecurityProfile, wallet_address: Option<String>) -> OpenGradientSuiteStatus {
        let (s, auth) = (self.settings(), self.load_auth());
        let auth_kind = if auth.refresh_uncertain_reason.is_some() { OpenGradientAuthKind::RefreshUncertain }
            else if auth.api_key.as_deref().is_some_and(|k| !k.is_empty()) { OpenGradientAuthKind::DeveloperApiKey }
            else if auth.access_token.as_deref().is_some_and(|k| !k.is_empty()) { OpenGradientAuthKind::ChatSession }
            else { OpenGradientAuthKind::None };
        let allowed = profile == SecurityProfile::PrivateCloud;
        OpenGradientSuiteStatus {
            allowed_in_current_profile: allowed, profile_notice: (!allowed).then(|| profile.refusal_message("OpenGradient")),
            auth_kind, account_email: auth.email.clone(),
            relay_url: if auth_kind == OpenGradientAuthKind::ChatSession {
                Self::chat_relay_url(&auth, &s)
            } else {
                s.relay_url.clone()
            },
            registry_rpc_url: s.registry_rpc_url, registry_address: s.registry_address, expected_pcr_hash: s.expected_pcr_hash,
            settlement_mode: s.settlement_mode, send_model_hint: s.send_model_hint, verify_before_release: s.verify_before_release,
            tor_qualified: self.tor.is_configured(), wallet_address, payment_uncertain_pending: self.has_pending_payment_guard(),
            unresolved_operations: self.journal.lock().map(|j| j.unresolved_count()).unwrap_or(0),
            recent_receipts: self.recent_receipts(),
        }
    }

    pub fn recent_receipts(&self) -> Vec<OpenGradientProofReceipt> { self.receipts.recent() }
    pub fn list_models(&self) -> Vec<OpenGradientModelInfo> { curated_opengradient_models() }
    fn record_receipt(&self, receipt: OpenGradientProofReceipt) { self.receipts.record(receipt); }
    fn try_transition_journal(
        &self,
        op_id: Uuid,
        state: OperationState,
        cost: Option<CostStatus>,
    ) -> Result<(), OpenGradientError> {
        lock_unpoisoned(&self.journal)
            .transition(op_id, state, cost, Utc::now())
            .map(|_| ())
            .map_err(|e| OpenGradientError::Registry(format!("Could not persist operation journal: {e}")))
    }
    fn transition_journal(&self, op_id: Uuid, state: OperationState, cost: Option<CostStatus>) {
        let _ = lock_unpoisoned(&self.journal).transition(op_id, state, cost, Utc::now());
    }

    /// Starts loopback listener for `chat.opengradient.ai/cli-auth` browser sign-in and returns auth URL.
    pub fn build_cli_auth_url(callback_port: u16) -> String {
        format!("{OG_CLI_AUTH_URL}?callback=http%3A%2F%2F127.0.0.1%3A{callback_port}%2Fcallback&app=regents-cloak")
    }

    pub async fn bind_cli_auth_listener(port: u16) -> Result<(tokio::net::TcpListener, u16, String), String> {
        let err_msg = |e| format!("Could not listen on 127.0.0.1:{port} for OpenGradient sign-in: {e}");
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(_) if port != 0 => {
                tokio::time::sleep(Duration::from_millis(40)).await;
                tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(err_msg)?
            }
            Err(e) => return Err(err_msg(e)),
        };
        let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        Ok((listener, bound_port, Self::build_cli_auth_url(bound_port)))
    }

    /// Accepts loopback `/callback` browser sign-in requests with strict origin & `Sec-Fetch-Site` checks.
    /// Returns `true` if a valid `opengradient-cli-auth` bundle was ingested.
    pub async fn accept_cli_auth_loopback(listener: tokio::net::TcpListener, svc: Arc<Self>) -> bool {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        const ORIGINS: &[&str] = &[
            "https://chat.opengradient.ai", "https://app.opengradient.ai", "https://hub.opengradient.ai",
            "https://opengradient.ai", "https://chat.memchat.io", "https://memchat.io",
        ];
        async fn write_reply(s: &mut tokio::net::TcpStream, status: &str, extra: &str, body: &str) {
            let ct = if body.is_empty() { "" } else { "Content-Type: application/json\r\n" };
            let msg = format!("HTTP/1.1 {status}\r\n{extra}{ct}Content-Length: {}\r\n\r\n{body}", body.len());
            let _ = s.write_all(msg.as_bytes()).await;
        }
        for _ in 0..8 {
            let Ok((mut stream, _)) = listener.accept().await else { return false };
            let (mut buf, mut chunk, mut want) = (Vec::with_capacity(4096), [0u8; 4096], None::<usize>);
            while buf.len() < 32_768 {
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await else {
                    break;
                };
                if n == 0 { break; }
                buf.extend_from_slice(&chunk[..n]);
                if want.is_none()
                    && let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let h = String::from_utf8_lossy(&buf[..idx]);
                    let cl = if h.starts_with("OPTIONS ") {
                        0
                    } else {
                        h.lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                            })
                            .unwrap_or(0)
                    };
                    want = Some(idx + 4 + cl);
                }
                if want.is_some_and(|w| buf.len() >= w) { break; }
            }
            let req = String::from_utf8_lossy(&buf);
            let Some(idx) = req.find("\r\n\r\n") else { continue };
            let head = &req[..idx];
            let mut parts = head.lines().next().unwrap_or("").split_whitespace();
            let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("").split('?').next().unwrap_or(""));
            let hdr = |name: &str| {
                head.lines().skip(1).find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
                })
            };
            let cors = match hdr("origin") {
                Some(o) if ORIGINS.contains(&o.trim_end_matches('/').to_ascii_lowercase().as_str()) => {
                    format!("Access-Control-Allow-Origin: {o}\r\nVary: Origin\r\n")
                }
                Some(_) => {
                    write_reply(&mut stream, "403 Forbidden", "", "{\"error\":\"invalid_origin\"}").await;
                    continue;
                }
                None if hdr("sec-fetch-site").is_some_and(|s| s.eq_ignore_ascii_case("cross-site")) => {
                    write_reply(&mut stream, "403 Forbidden", "", "{\"error\":\"invalid_origin\"}").await;
                    continue;
                }
                None => String::new(),
            };
            if path != "/callback" {
                write_reply(&mut stream, "404 Not Found", &cors, "").await;
                continue;
            }
            if method == "OPTIONS" {
                let extra = format!(
                    "{cors}Access-Control-Allow-Methods: POST, OPTIONS\r\n\
                     Access-Control-Allow-Headers: Content-Type\r\n"
                );
                write_reply(&mut stream, "204 No Content", &extra, "").await;
                continue;
            }
            if method == "POST"
                && let Ok(bundle) = serde_json::from_str::<Value>(req[idx + 4..].trim())
                && svc.ingest_cli_auth_bundle(&bundle).is_ok()
            {
                write_reply(&mut stream, "200 OK", &cors, "{\"ok\":true}").await;
                return true;
            }
            write_reply(&mut stream, "400 Bad Request", &cors, "{\"ok\":false}").await;
        }
        false
    }

    /// Persists an `opengradient-cli-auth` JSON bundle received over the loopback listener.
    pub fn ingest_cli_auth_bundle(&self, bundle: &Value) -> Result<(), OpenGradientError> {
        let p = JsonParams(bundle);
        if p.opt_str_raw("type") != Some("opengradient-cli-auth") {
            return Err(unsup("invalid opengradient-cli-auth bundle type"));
        }
        let access_token = p
            .opt_str_raw("access_token")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| unsup("cli-auth bundle missing access_token"))?;
        let cfg = bundle.get("config").and_then(Value::as_object);
        let cfg_str = |k: &str| cfg.and_then(|c| c.get(k)).and_then(Value::as_str);
        let chat_api_base = cfg_str("chat_api_base_url").map(str::to_string);
        if let Some(ref base) = chat_api_base {
            validate_opengradient_relay_url(&format!("{}{}", base.trim_end_matches('/'), OG_CHAT_OHTTP_PATH))?;
        }
        if let Some(addr) = cfg_str("tee_registry_address")
            && !addr.trim().eq_ignore_ascii_case(OG_TEE_REGISTRY_ADDRESS)
        {
            return Err(OpenGradientError::DisallowedUrl(format!(
                "refused non-canonical tee_registry_address '{addr}'"
            )));
        }
        let supabase_url = cfg_str("supabase_url")
            .filter(|s| !s.trim().is_empty())
            .map(|raw| Ok::<_, OpenGradientError>(validate_supabase_url(raw)?.as_str().trim_end_matches('/').to_string()))
            .transpose()?;
        if let Some(rpc) = cfg_str("tee_registry_rpc_url") {
            validate_registry_rpc_url(rpc)?;
            let _ = self.update_settings(|s| {
                s.registry_rpc_url = rpc.to_string();
                s.registry_address = OG_TEE_REGISTRY_ADDRESS.to_string();
            });
        }
        let mut auth = self.load_auth();
        auth.api_key = None;
        auth.access_token = Some(access_token.to_string());
        auth.refresh_token = p.opt_str_raw("refresh_token").map(str::to_string);
        auth.expires_at_unix = bundle.get("expires_at").and_then(Value::as_i64);
        auth.email = bundle.pointer("/user/email").and_then(Value::as_str).map(str::to_string);
        auth.supabase_url = supabase_url;
        auth.supabase_anon_key = cfg_str("supabase_anon_key").map(str::to_string);
        auth.chat_api_base_url = chat_api_base;
        auth.refresh_uncertain_reason = None;
        self.save_auth(&auth)
    }

    fn chat_relay_url(auth: &SealedOpenGradientAuth, s: &OpenGradientSettings) -> String {
        auth.chat_api_base_url
            .as_deref()
            .map(|b| format!("{}{}", b.trim_end_matches('/'), OG_CHAT_OHTTP_PATH))
            .unwrap_or_else(|| s.relay_url.clone())
    }

    fn build_standard_http_client(&self, via_tor: bool) -> Result<reqwest::Client, OpenGradientError> {
        self.tor.build_http_client(
            via_tor,
            Duration::from_secs(120),
            None,
            "Tor required but SOCKS5 proxy is not active",
            OpenGradientError::TorNotQualified,
            OpenGradientError::Crypto,
        )
    }

    async fn resolve_bearer_and_relay(&self, via_tor: bool) -> Result<(String, String), OpenGradientError> {
        let _guard = self.refresh_lock.lock().await;
        let auth = self.load_auth();
        if let Some(ref reason) = auth.refresh_uncertain_reason {
            return Err(OpenGradientError::RefreshUncertain(reason.clone()));
        }
        let s = self.settings();
        if let Some(ref key) = auth.api_key
            && !key.is_empty()
        {
            return Ok((key.clone(), validate_opengradient_relay_url(&s.relay_url)?.to_string()));
        }
        let Some(ref tok) = auth.access_token else {
            return Err(OpenGradientError::NotConfigured);
        };
        let valid_relay = validate_opengradient_relay_url(&Self::chat_relay_url(&auth, &s))?.to_string();
        if auth.expires_at_unix.is_none_or(|exp| Utc::now().timestamp() + 60 < exp) {
            return Ok((tok.clone(), valid_relay));
        }
        let (Some(sb_url), Some(anon_key), Some(refresh_tok)) =
            (&auth.supabase_url, &auth.supabase_anon_key, &auth.refresh_token)
        else {
            return Err(OpenGradientError::RefreshUncertain("session expired and refresh config missing".into()));
        };
        let valid_sb = validate_supabase_url(sb_url)?;
        let client = self.build_standard_http_client(via_tor)?;
        let mut inflight = auth.clone();
        inflight.refresh_uncertain_reason = Some("refresh in flight (interrupted before response)".into());
        self.save_auth(&inflight)?;
        let endpoint = format!("{}/auth/v1/token?grant_type=refresh_token", valid_sb.as_str().trim_end_matches('/'));
        let resp = client
            .post(&endpoint)
            .header("apikey", anon_key)
            .json(&json!({ "refresh_token": refresh_tok }))
            .send()
            .await
            .map_err(|e| self.fail_refresh_uncertain(&auth, format!("refresh network interruption: {e}")))?;
        if !resp.status().is_success() {
            return Err(self.fail_refresh_uncertain(&auth, format!("HTTP {}", resp.status())));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| self.fail_refresh_uncertain(&auth, format!("refresh reply parse failed: {e}")))?;
        let Some(new_access) =
            body.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
        else {
            return Err(self.fail_refresh_uncertain(&auth, "missing access_token in refresh reply".into()));
        };
        let mut updated = auth;
        updated.access_token = Some(new_access.clone());
        updated.refresh_token =
            body.get("refresh_token").and_then(Value::as_str).map(str::to_string).or_else(|| updated.refresh_token.take());
        updated.expires_at_unix = body.get("expires_at").and_then(Value::as_i64).or_else(|| {
            body.get("expires_in").and_then(Value::as_i64).map(|d| Utc::now().timestamp() + d)
        });
        updated.refresh_uncertain_reason = None;
        self.save_auth(&updated)?;
        Ok((new_access, valid_relay))
    }

    pub async fn list_active_tees(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OpenGradientTeeSummary>, OpenGradientError> {
        Self::require_private_cloud(profile, "OpenGradient")?;
        Ok(self.load_or_fetch_tees(via_tor, true).await?.into_iter().map(|t| t.summary()).collect())
    }

    async fn load_or_fetch_tees(&self, via_tor: bool, force_refresh: bool) -> Result<Vec<ResolvedTee>, OpenGradientError> {
        if !force_refresh && let Some(fresh) = lock_unpoisoned(&self.tee_cache).get_fresh() {
            return Ok(fresh);
        }
        let s = self.settings();
        let client = self.build_standard_http_client(via_tor)?;
        let tees = fetch_active_tees(&client, &s.registry_rpc_url, &s.registry_address, OG_DEFAULT_EXCLUDED_TEE_IDS).await?;
        lock_unpoisoned(&self.tee_cache).put(tees.clone());
        Ok(tees)
    }

    pub async fn opg_wallet_status(
        &self,
        profile: SecurityProfile,
        address: &str,
        via_tor: bool,
    ) -> Result<OpenGradientOpgWalletStatus, OpenGradientError> {
        Self::require_private_cloud(profile, "OpenGradient")?;
        fetch_opg_wallet_status(&self.build_standard_http_client(via_tor)?, &self.settings().base_rpc_url, address).await
    }

    pub async fn approve_opg_permit2(
        &self,
        profile: SecurityProfile,
        wallet_key: &WalletSigningKey,
        wallet_address: &str,
        opg_cap_decimal: &str,
        via_tor: bool,
        spend_policy: &SpendPolicy,
    ) -> Result<Value, OpenGradientError> {
        Self::require_private_cloud(profile, "OpenGradient")?;
        let wei = opg_decimal_to_wei_string_allowing_zero(opg_cap_decimal)?;
        if wei != "0" && spend_policy.enabled && !spend_policy.allowed_networks.contains(&PaymentNetworkId::Base) {
            return Err(OpenGradientError::BudgetRejected("Base network is disabled in Spend Policy.".into()));
        }
        let _x402_lock = self.x402_gate.lock().await;
        if self.has_pending_payment_guard() {
            return Err(OpenGradientError::PaymentUncertainPending(
                "cannot modify Permit2 allowance while an x402 payment is pending".into(),
            ));
        }
        let (tx_hash, confirmed) = send_bounded_opg_permit2_approve(
            &self.build_standard_http_client(via_tor)?,
            &self.settings().base_rpc_url,
            wallet_key,
            wallet_address,
            &wei,
        )
        .await?;
        Ok(json!({ "txHash": tx_hash, "approvedOpgWei": wei, "confirmed": confirmed }))
    }

    pub async fn doctor(
        &self,
        profile: SecurityProfile,
        wallet_address: Option<&str>,
        via_tor: bool,
    ) -> Result<Value, OpenGradientError> {
        Self::require_private_cloud(profile, "OpenGradient")?;
        let s = self.settings();
        let tees = self.load_or_fetch_tees(via_tor, true).await?;
        let ohttp_ok = select_tee(&tees, true, false, s.expected_pcr_hash.as_deref()).ok();
        let x402_ok = select_tee(&tees, false, true, s.expected_pcr_hash.as_deref()).ok();
        let opg = match wallet_address {
            Some(addr) => self.opg_wallet_status(profile, addr, via_tor).await.ok(),
            None => None,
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
        self.run_private_ohttp_with_api_key(profile, openai_body, via_tor, spend_policy, spend_sink, None).await
    }

    /// Track 1 (`opengradient_private`) with an optional in-memory API key fallback (never persisted to disk).
    pub async fn run_private_ohttp_with_api_key(
        &self,
        profile: SecurityProfile,
        openai_body: &Value,
        via_tor: bool,
        spend_policy: &SpendPolicy,
        spend_sink: Option<&dyn OpenGradientSpendSink>,
        api_key_override: Option<&str>,
    ) -> Result<OpenGradientChatResult, OpenGradientError> {
        Self::require_private_cloud(profile, "OpenGradient Private")?;
        let call = prepare_chat_call(openai_body)?;
        let (bearer, relay_url) = match api_key_override.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) if self.suite_status(profile, None).auth_kind == OpenGradientAuthKind::None => {
                (key.to_string(), validate_opengradient_relay_url(&self.settings().relay_url)?.to_string())
            }
            _ => self.resolve_bearer_and_relay(via_tor).await?,
        };
        let (s, client, est_micro) = (self.settings(), self.build_standard_http_client(via_tor)?, 50_000u64);
        let dispatch = self.begin_dispatch(DispatchInit {
            provider_id: ProviderId::OpenGradientPrivate,
            provider_slug: "opengradient_private",
            recipient: None,
            max_micro_usd: est_micro,
            call: &call,
            spend_policy,
            spend_sink,
        })?;

        for attempt in 0..2 {
            let tees = self.load_or_fetch_tees(via_tor, attempt > 0).await.map_err(|e| dispatch.fail_pre(e))?;
            let tee = select_tee(&tees, true, false, s.expected_pcr_hash.as_deref()).map_err(|e| dispatch.fail_pre(e))?;
            let hpke_pk = tee.ohttp_public_key.ok_or_else(|| {
                dispatch.fail_pre(OpenGradientError::Registry("selected TEE missing OHTTP X25519 key".into()))
            })?;
            let wire_bytes = serde_json::to_vec(&call.wire)
                .map_err(|e| dispatch.fail_pre(OpenGradientError::Crypto(e.to_string())))?;
            let sealed = encapsulate_request(&hpke_pk, &wire_bytes, tee.ohttp_key_id).map_err(|e| dispatch.fail_pre(e))?;
            dispatch.try_mark_accepted().map_err(|e| dispatch.fail_pre(e))?;

            let accept = if call.stream { OHTTP_CHUNKED_RESPONSE_MEDIA_TYPE } else { OHTTP_RESPONSE_MEDIA_TYPE };
            let mut req = client
                .post(&relay_url)
                .header("content-type", OHTTP_REQUEST_MEDIA_TYPE)
                .header("accept", accept)
                .header("x-tee-id", &tee.tee_id)
                .header("authorization", format!("Bearer {bearer}"));
            if call.stream {
                req = req.header("x-ohttp-stream", "true");
            }
            if s.send_model_hint {
                req = req.header("x-ohttp-model", &call.bare_model).header("x-ohttp-provider", &call.upstream_provider);
            }
            let resp = req
                .body(sealed.wire.clone())
                .send()
                .await
                .map_err(|e| dispatch.fail_post(ambiguous_io_err("ohttp_relay_io", e)))?;
            let status = resp.status().as_u16();
            let raw_bytes = resp
                .bytes()
                .await
                .map_err(|e| dispatch.fail_post(ambiguous_io_err("ohttp_relay_body_io", e)))?
                .to_vec();
            if status >= 400 {
                let text = String::from_utf8_lossy(&raw_bytes).to_string();
                let is_inactive = text.contains("tee_not_active");
                if is_inactive && attempt == 0 {
                    lock_unpoisoned(&self.tee_cache).invalidate(Some(&tee.tee_id));
                    continue;
                }
                dispatch.finalize_failure(status >= 500);
                let code = if is_inactive { "tee_not_active".into() } else { format!("relay_http_{status}") };
                return Err(OpenGradientError::upstream(status, code, text));
            }
            let (inner_body, reply_text, proof) = if call.stream {
                let sse_plain = decrypt_chunked_response(&sealed.chunked_response_secret, &sealed.enc, &raw_bytes)
                    .map_err(|e| dispatch.fail_post(e))?;
                let (txt, tool_calls, last_finish, final_frame, prf) =
                    parse_and_verify_sse_stream(&call.canonical, &sse_plain, &tee.signing_key_der, &tee.tee_id)
                        .map_err(|e| dispatch.fail_post(e))?;
                let mut msg = json!({
                    "role": "assistant",
                    "content": if txt.is_empty() && !tool_calls.is_empty() { Value::Null } else { Value::String(txt.clone()) }
                });
                if !tool_calls.is_empty() {
                    msg["tool_calls"] = Value::Array(tool_calls);
                }
                let synthesized = json!({
                    "id": final_frame.get("id").cloned().unwrap_or_else(|| json!(format!("og-ohttp-{}", dispatch.operation_id))),
                    "object": "chat.completion", "model": call.bare_model,
                    "choices": [{"index": 0, "message": msg, "finish_reason": last_finish.as_deref().unwrap_or("stop")}],
                    "usage": final_frame.get("usage").cloned().unwrap_or(Value::Null),
                    "tee_id": prf.tee_id, "tee_signature": prf.signature_b64,
                    "tee_request_hash": prf.request_hash, "tee_output_hash": prf.output_hash,
                    "tee_timestamp": prf.timestamp,
                });
                (synthesized, txt, prf)
            } else {
                let plain = decrypt_single_response(&sealed.response_secret, &sealed.enc, &raw_bytes)
                    .map_err(|e| dispatch.fail_post(e))?;
                let decoded: Value = serde_json::from_slice(&plain).map_err(|_| {
                    dispatch.fail_post(OpenGradientError::VerificationFailed("decrypted OHTTP reply is not valid JSON".into()))
                })?;
                let inner = match (decoded.get("status").and_then(Value::as_u64), decoded.get("body")) {
                    (Some(st), Some(b)) if st >= 400 => {
                        return Err(dispatch.fail_post(OpenGradientError::upstream(st as u16, "tee_inner_error", b.to_string())));
                    }
                    (Some(_), Some(b)) => b.clone(),
                    _ => decoded,
                };
                let content = response_content_for_hash(&inner);
                let prf = verify_tee_response(&call.canonical, &inner, &content, &tee.signing_key_der, &tee.tee_id)
                    .map_err(|e| dispatch.fail_post(e))?;
                (inner, content, prf)
            };
            return Ok(dispatch.complete(
                &call,
                &tee,
                proof,
                inner_body,
                reply_text,
                DispatchCompletion {
                    mode: OpenGradientMode::ConfidentialOhttp,
                    settle_micro: est_micro,
                    settle_source: SpendCostSource::Estimated,
                    journal_cost_status: CostStatus::Estimated,
                    receipt_cost_status: CostStatus::Estimated,
                    ..Default::default()
                },
            ));
        }
        Err(dispatch.fail_pre(OpenGradientError::Registry("TEE rotated out during OHTTP retry".into())))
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
        Self::require_private_cloud(profile, "OpenGradient Verified")?;
        let _x402_lock = self.x402_gate.lock().await;
        if self.has_pending_payment_guard() {
            return Err(OpenGradientError::PaymentUncertainPending(
                "previous Base $OPG x402 authorization is still pending reconciliation".into(),
            ));
        }
        let mut body_non_stream = openai_body.clone();
        if let Some(m) = body_non_stream.as_object_mut() {
            m.insert("stream".into(), Value::Bool(false));
        }
        let call = prepare_chat_call(&body_non_stream)?;
        let s = self.settings();
        let settlement = settlement_override.unwrap_or(s.settlement_mode);
        let tee = select_tee(&self.load_or_fetch_tees(via_tor, false).await?, false, true, s.expected_pcr_hash.as_deref())?;
        let chat_url = format!("{}/v1/chat/completions", validate_tee_endpoint_url(&tee.endpoint)?.as_str().trim_end_matches('/'));
        let resolved_tor = via_tor
            .then(|| {
                self.tor.resolve_proxy_url("Tor required but SOCKS5 proxy is not active").map_err(OpenGradientError::TorNotQualified)
            })
            .transpose()?;
        let pinned_client = build_pinned_tee_http_client(&tee.tls_cert_der, resolved_tor.as_deref(), via_tor)?;
        let est_micro = 50_000u64;
        let dispatch = self.begin_dispatch(DispatchInit {
            provider_id: ProviderId::OpenGradientVerified,
            provider_slug: "opengradient_verified",
            recipient: Some(&tee.payment_address),
            max_micro_usd: est_micro,
            call: &call,
            spend_policy,
            spend_sink,
        })?;

        let build_req = || {
            pinned_client
                .post(&chat_url)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {OG_X402_PLACEHOLDER_KEY}"))
                .header("x-settlement-type", settlement.wire_value())
                .json(&call.wire)
        };
        let first = build_req().send().await.map_err(|e| {
            dispatch.fail_pre(OpenGradientError::upstream(503, "tee_tls_or_connect", e.to_string()))
        })?;
        let (final_resp, signed_nonce) = if first.status().as_u16() == 402 {
            let pr_header = first.headers().get("payment-required").and_then(|v| v.to_str().ok()).ok_or_else(|| {
                dispatch.fail_pre(OpenGradientError::Payment("402 response missing PAYMENT-REQUIRED header".into()))
            })?;
            let max_opg_wei = opg_decimal_to_wei_string(&s.max_turn_opg)
                .and_then(|w| Ok(parse_decimal_uint256_be(&w)?))
                .map_err(|e| dispatch.fail_pre(e))?;
            let challenge = parse_opg_x402_challenge(pr_header, &tee.payment_address, &max_opg_wei)
                .map_err(|e| dispatch.fail_pre(e))?;
            validate_x402_spend_policy(spend_policy, &challenge.pay_to).map_err(|e| dispatch.fail_pre(e))?;
            let now_unix = Utc::now().timestamp().max(0) as u64;
            let (sig_hdr, nonce_dec) = sign_opg_permit2_payment_header(wallet_key, wallet_address, &challenge, now_unix)
                .map_err(|e| dispatch.fail_pre(e))?;
            self.try_set_payment_guard(OpenGradientPaymentGuard {
                operation_id: dispatch.operation_id,
                wallet_address: wallet_address.to_string(),
                nonce_decimal: nonce_dec.clone(),
                amount_wei_decimal: challenge.amount_wei_decimal.clone(),
                tee_id: tee.tee_id.clone(),
                expires_at_unix: now_unix.saturating_add(challenge.max_timeout_seconds).saturating_add(30),
                recorded_at: Utc::now(),
            })
            .map_err(|e| dispatch.fail_pre(e))?;
            if let Err(e) = dispatch.try_mark_accepted() {
                self.clear_payment_guard_for(dispatch.operation_id);
                return Err(dispatch.fail_pre(e));
            }
            let paid = build_req()
                .header("payment-signature", sig_hdr)
                .send()
                .await
                .map_err(|e| dispatch.fail_post(ambiguous_io_err("x402_post_sign_lost", e)))?;
            (paid, Some(nonce_dec))
        } else {
            (first, None)
        };

        let status = final_resp.status().as_u16();
        let hdr = |name: &str| final_resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let (processing_hash, settlement_tx_hash, settlement_blob_id) =
            (hdr("x-processing-hash"), hdr("x-settlement-tx-hash"), hdr("x-settlement-walrus-blob-id"));
        let payment_response_tx = hdr("payment-response")
            .or_else(|| hdr("x-payment-response"))
            .and_then(|raw| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, raw.trim()).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("transaction").or_else(|| v.get("txHash")).and_then(Value::as_str).map(str::to_string));
        let body_bytes = final_resp.bytes().await.map_err(|e| {
            dispatch.finalize_failure(signed_nonce.is_some());
            ambiguous_io_err("x402_body_io", e)
        })?;
        if status >= 400 {
            dispatch.finalize_failure(signed_nonce.is_some());
            return Err(OpenGradientError::upstream(status, format!("x402_http_{status}"), String::from_utf8_lossy(&body_bytes)));
        }
        let inner: Value = serde_json::from_slice(&body_bytes).map_err(|_| {
            dispatch.fail_post(OpenGradientError::VerificationFailed("TEE response not valid JSON".into()))
        })?;
        let content = response_content_for_hash(&inner);
        let proof = verify_tee_response(&call.canonical, &inner, &content, &tee.signing_key_der, &tee.tee_id)
            .map_err(|e| dispatch.fail_post(e))?;
        self.clear_payment_guard_for(dispatch.operation_id);
        let cost_usd = inner.pointer("/opengradient/cost_usd").and_then(Value::as_f64);
        let actual_micro = cost_usd.and_then(checked_micro_usd_from_f64).map(|m| m.max(1)).unwrap_or(est_micro);
        Ok(dispatch.complete(
            &call,
            &tee,
            proof,
            inner,
            content,
            DispatchCompletion {
                mode: OpenGradientMode::WalletVerified,
                tls_cert_pinned: true,
                enclave_saw_client_ip: true,
                settlement_mode: Some(settlement),
                payment_tx_hash: payment_response_tx,
                processing_hash,
                settlement_tx_hash,
                settlement_blob_id,
                settle_micro: actual_micro,
                settle_source: if cost_usd.is_some() { SpendCostSource::Reported } else { SpendCostSource::Estimated },
                journal_cost_status: CostStatus::Settled,
                receipt_cost_status: if cost_usd.is_some() { CostStatus::Settled } else { CostStatus::Estimated },
            },
        ))
    }

    fn begin_dispatch<'a>(&'a self, init: DispatchInit<'a>) -> Result<OpenGradientDispatch<'a>, OpenGradientError> {
        let reservation_id = reserve_spend(
            init.spend_policy, init.spend_sink, init.provider_slug, init.recipient, init.max_micro_usd,
        )?;
        let prompt_hash = hex::encode(sha256(init.call.canonical.to_string().as_bytes()));
        let op_rec = lock_unpoisoned(&self.journal)
            .begin(None, init.provider_id, reservation_id, prompt_hash, Utc::now())
            .map_err(|e| {
            if let (Some(rid), Some(sink)) = (reservation_id, init.spend_sink) { sink.release(rid, true); }
            OpenGradientError::Registry(e)
        })?;
        Ok(OpenGradientDispatch { svc: self, spend_sink: init.spend_sink, reservation_id, operation_id: op_rec.operation_id })
    }
}

pub fn validate_x402_spend_policy(spend_policy: &SpendPolicy, recipient: &str) -> Result<(), OpenGradientError> {
    if !spend_policy.enabled { return Ok(()); }
    if !spend_policy.allowed_networks.contains(&PaymentNetworkId::Base) {
        return Err(OpenGradientError::BudgetRejected("Base network is disabled in SpendPolicy".into()));
    }
    if !spend_policy.allowed_providers.is_empty()
        && !spend_policy
            .allowed_providers
            .iter()
            .any(|p| p.eq_ignore_ascii_case("opengradient_verified") || p.eq_ignore_ascii_case("opengradient"))
    {
        return Err(OpenGradientError::BudgetRejected("opengradient_verified is not in SpendPolicy allowed_providers".into()));
    }
    if !spend_policy.allowed_recipients.is_empty()
        && !spend_policy.allowed_recipients.iter().any(|r| r.eq_ignore_ascii_case(recipient))
    {
        return Err(OpenGradientError::BudgetRejected(format!("x402 recipient {recipient} is not in SpendPolicy allowed_recipients")));
    }
    if spend_policy.per_call_limit_micro_usd == 0 {
        return Err(OpenGradientError::BudgetRejected("SpendPolicy per-call limit is $0.00".into()));
    }
    Ok(())
}

fn reserve_spend(
    policy: &SpendPolicy,
    sink: Option<&dyn OpenGradientSpendSink>,
    provider: &str,
    recipient: Option<&str>,
    max_micro_usd: u64,
) -> Result<Option<Uuid>, OpenGradientError> {
    let Some(sink) = sink.filter(|_| policy.enabled) else { return Ok(None) };
    let is_verified = provider == "opengradient_verified";
    let quote = SpendQuote {
        idempotency_key: Uuid::new_v4().to_string(), app_id: None, service: "OpenGradient".into(), provider: provider.into(),
        network: is_verified.then_some(PaymentNetworkId::Base), expected_chain_id: is_verified.then_some(super::OG_BASE_CHAIN_ID),
        asset: if is_verified { "OPG".into() } else { "USD".into() }, max_micro_usd,
        leaves_this_device: "OpenGradient TEE request".into(), recipient: recipient.map(str::to_string),
        funding_kind: if is_verified { SpendFundingKind::WalletPayment } else { SpendFundingKind::AccountCredit },
    };
    match sink.authorize(&quote, policy, Utc::now()) {
        SpendDecision::Approved { reservation_id } => Ok(Some(reservation_id)),
        SpendDecision::IdempotentReplay { .. } => Err(OpenGradientError::BudgetRejected("duplicate spend authorization".into())),
        SpendDecision::Rejected(reason) => Err(OpenGradientError::BudgetRejected(format!("{reason:?}"))),
    }
}

struct DispatchCompletion {
    mode: OpenGradientMode,
    tls_cert_pinned: bool,
    enclave_saw_client_ip: bool,
    settlement_mode: Option<OpenGradientSettlementMode>,
    payment_tx_hash: Option<String>,
    processing_hash: Option<String>,
    settlement_tx_hash: Option<String>,
    settlement_blob_id: Option<String>,
    settle_micro: u64,
    settle_source: SpendCostSource,
    journal_cost_status: CostStatus,
    receipt_cost_status: CostStatus,
}

impl Default for DispatchCompletion {
    fn default() -> Self {
        Self {
            mode: OpenGradientMode::ConfidentialOhttp, tls_cert_pinned: false, enclave_saw_client_ip: false,
            settlement_mode: None, payment_tx_hash: None, processing_hash: None, settlement_tx_hash: None,
            settlement_blob_id: None, settle_micro: 0, settle_source: SpendCostSource::Estimated,
            journal_cost_status: CostStatus::Estimated, receipt_cost_status: CostStatus::Estimated,
        }
    }
}

struct OpenGradientDispatch<'a> {
    svc: &'a OpenGradientService,
    spend_sink: Option<&'a dyn OpenGradientSpendSink>,
    reservation_id: Option<Uuid>,
    operation_id: Uuid,
}

impl OpenGradientDispatch<'_> {
    fn try_mark_accepted(&self) -> Result<(), OpenGradientError> {
        self.svc.try_transition_journal(self.operation_id, OperationState::Accepted, None)
    }
    fn fail_pre(&self, err: OpenGradientError) -> OpenGradientError { self.finalize_failure(false); err }
    fn fail_post(&self, err: OpenGradientError) -> OpenGradientError { self.finalize_failure(true); err }
    fn finalize_failure(&self, ambiguous: bool) {
        if let (Some(rid), Some(sink)) = (self.reservation_id, self.spend_sink) {
            if ambiguous { sink.mark_ambiguous(rid, None); } else { sink.release(rid, true); }
        }
        let (state, cost) = if ambiguous {
            (OperationState::OutcomeUnknown, CostStatus::CostPending)
        } else {
            (OperationState::NotSent, CostStatus::Settled)
        };
        self.svc.transition_journal(self.operation_id, state, Some(cost));
    }
    fn complete(
        self,
        call: &super::verify::PreparedCall,
        tee: &ResolvedTee,
        proof: super::verify::VerifiedTeeProof,
        body: Value,
        text: String,
        c: DispatchCompletion,
    ) -> OpenGradientChatResult {
        if let (Some(rid), Some(sink)) = (self.reservation_id, self.spend_sink) {
            sink.settle(rid, c.settle_micro, c.settle_source, c.payment_tx_hash.clone());
        }
        self.svc.transition_journal(self.operation_id, OperationState::Completed, Some(c.journal_cost_status));
        let receipt = OpenGradientProofReceipt {
            operation_id: self.operation_id, mode: c.mode, model: call.bare_model.clone(),
            upstream_provider: call.upstream_provider.clone(), tee_id: proof.tee_id,
            tee_endpoint: tee.endpoint.clone(), pcr_hash: tee.pcr_hash.clone(),
            request_hash: proof.request_hash, output_hash: proof.output_hash, timestamp: proof.timestamp,
            signature_b64: proof.signature_b64, verified_locally: true, tls_cert_pinned: c.tls_cert_pinned,
            relay_saw_plaintext: false, enclave_saw_client_ip: c.enclave_saw_client_ip,
            upstream_provider_received_plaintext: true, settlement_mode: c.settlement_mode,
            payment_tx_hash: c.payment_tx_hash, processing_hash: c.processing_hash,
            settlement_tx_hash: c.settlement_tx_hash, settlement_blob_id: c.settlement_blob_id,
            cost_opg_wei: body.pointer("/opengradient/cost_opg").map(Value::to_string),
            cost_usd: body.pointer("/opengradient/cost_usd").and_then(Value::as_f64),
            cost_status: c.receipt_cost_status, charge_notice: None,
            disclosure: OG_UPSTREAM_DISCLOSURE.into(), recorded_at: Utc::now(),
        };
        self.svc.record_receipt(receipt.clone());
        OpenGradientChatResult { operation_id: self.operation_id, body, text, receipt }
    }
}

fn ambiguous_io_err(code: &str, e: impl std::fmt::Display) -> OpenGradientError {
    OpenGradientError::upstream(502, code, format!("{OG_AMBIGUOUS_CHARGE_NOTICE} ({e})"))
}

/// Host-supplied trust boundary for shared cross-host OpenGradient action dispatch.
///
/// Untrusted WebView hosts (Tauri) MUST use [`Self::fail_closed`] so incoming JSON params
/// can never override host `profile`, `tor_socks_proxy`, `via_tor`, `spend_policy`, or wallet keys.
pub struct OpenGradientDispatchCtx<'a> {
    pub profile: SecurityProfile,
    pub via_tor: bool,
    pub wallet_address: Option<&'a str>,
    pub wallet_key: Option<&'a str>,
    pub spend_policy: &'a SpendPolicy,
    pub spend_sink: Option<&'a dyn crate::SpendSink>,
    pub allow_param_via_tor: bool,
    pub allow_param_spend_policy: bool,
    pub allow_param_wallet: bool,
}

impl<'a> OpenGradientDispatchCtx<'a> {
    pub fn fail_closed(
        profile: SecurityProfile,
        via_tor: bool,
        wallet_address: Option<&'a str>,
        wallet_key: Option<&'a str>,
        spend_policy: &'a SpendPolicy,
        spend_sink: Option<&'a dyn crate::SpendSink>,
    ) -> Self {
        Self {
            profile, via_tor, wallet_address, wallet_key, spend_policy, spend_sink,
            allow_param_via_tor: false, allow_param_spend_policy: false, allow_param_wallet: false,
        }
    }
}

fn og_to_val<T: Serialize>(v: T) -> Result<Value, OpenGradientError> {
    serde_json::to_value(v).map_err(|e| unsup(e.to_string()))
}

impl OpenGradientService {
    /// Shared cross-host dispatcher for OpenGradient actions used by `cloak-ffi` and `windows/src-tauri`.
    /// Returns `Ok(None)` for host-specific actions (`set_api_key`, `disconnect`, `start_cli_auth`,
    /// `ingest_cli_auth`, `create_wallet`) that emit OS tray/browser side effects.
    pub async fn dispatch_shared_action(
        &self,
        action: &str,
        params: &Value,
        ctx: &OpenGradientDispatchCtx<'_>,
    ) -> Result<Option<Value>, OpenGradientError> {
        let p = JsonParams(params);
        let via_tor = crate::storage::resolve_param_override(ctx.allow_param_via_tor, params, "viaTor", ctx.via_tor);
        let eff_policy = || {
            crate::storage::resolve_param_override(ctx.allow_param_spend_policy, params, "spendPolicy", ctx.spend_policy.clone())
        };
        let wallet_addr = |k: &str| {
            (if ctx.allow_param_wallet { p.opt_str_raw(k).or(ctx.wallet_address) } else { ctx.wallet_address })
                .map(str::to_string)
        };
        let wallet_pair = |addr_key: &str| -> Result<(String, Zeroizing<String>), OpenGradientError> {
            let key = if ctx.allow_param_wallet { p.opt_str_raw("privateKeyHex").or(ctx.wallet_key) } else { ctx.wallet_key };
            match (wallet_addr(addr_key), key) {
                (Some(a), Some(k)) => Ok((a, Zeroizing::new(k.to_string()))),
                (None, _) if ctx.allow_param_wallet => Err(unsup(format!("{addr_key} is required"))),
                (_, None) if ctx.allow_param_wallet => Err(unsup("privateKeyHex is required")),
                _ => Err(OpenGradientError::WalletMissing),
            }
        };
        let req_body = || params.get("body").ok_or_else(|| unsup("body JSON is required"));

        let out = match action {
            "status" => og_to_val(self.suite_status(ctx.profile, wallet_addr("walletAddress")))?,
            "list_models" => og_to_val(self.list_models())?,
            "list_active_tees" => og_to_val(self.list_active_tees(ctx.profile, via_tor).await?)?,
            "set_pcr_pin" => og_to_val(self.set_pcr_pin(p.opt_str_raw("pcrHash").map(str::to_string))?)?,
            "set_settlement_mode" => {
                let raw = p.opt_str_raw("settlementMode").unwrap_or("private");
                let mode = OpenGradientSettlementMode::parse(raw)
                    .ok_or_else(|| unsup(format!("Invalid settlementMode '{raw}'")))?;
                og_to_val(self.set_settlement_mode(mode)?)?
            }
            "set_relay_url" => {
                let raw = p.opt_str_raw("relayUrl").ok_or_else(|| unsup("relayUrl is required"))?;
                og_to_val(self.set_relay_url(raw)?)?
            }
            "opg_status" => {
                let addr = wallet_addr("address").ok_or(OpenGradientError::WalletMissing)?;
                og_to_val(self.opg_wallet_status(ctx.profile, &addr, via_tor).await?)?
            }
            "opg_approve_permit2" => {
                let (addr, key) = wallet_pair("address")?;
                let cap = p.opt_str_raw("opgCap").unwrap_or("5.0");
                self.approve_opg_permit2(ctx.profile, &key, &addr, cap, via_tor, &eff_policy()).await?
            }
            "doctor" => self.doctor(ctx.profile, wallet_addr("walletAddress").as_deref(), via_tor).await?,
            "run_private_chat" => {
                og_to_val(self.run_private_ohttp(ctx.profile, req_body()?, via_tor, &eff_policy(), ctx.spend_sink).await?)?
            }
            "run_verified_chat" => {
                let (addr, key) = wallet_pair("walletAddress")?;
                let sm = p.opt_str_raw("settlementMode").and_then(OpenGradientSettlementMode::parse);
                og_to_val(
                    self.run_verified_x402(ctx.profile, req_body()?, &key, &addr, sm, via_tor, &eff_policy(), ctx.spend_sink)
                        .await?,
                )?
            }
            "recent_receipts" => og_to_val(self.recent_receipts())?,
            "clear_payment_guard" => {
                self.clear_expired_or_reconciled_guard();
                json!({ "cleared": true })
            }
            _ => return Ok(None),
        };
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use crate::SpendLedger;
    use crate::opengradient::{
        OG_BASE_NETWORK, OG_BASE_OPG_ADDRESS,
        ohttp::{KEY_CONFIG_ID, test_helpers::{encrypt_chunked_response_for_test, encrypt_single_response_for_test}},
        registry::decode_tee_info_array,
        verify::python_json_dumps_sorted,
        x402::{PinnedDerCertVerifier, encode_opg_permit2_approve_calldata},
    };
    use rustls::client::danger::ServerCertVerifier;
    use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

    #[tokio::test]
    async fn dispatch_opengradient_fail_closed_blocks_param_via_tor_override() {
        let dir = std::env::temp_dir().join(format!("cloak-og-fc-{}", Uuid::new_v4()));
        let svc = OpenGradientService::new(dir.clone(), None);
        let pol = SpendPolicy::default();
        let ctx = OpenGradientDispatchCtx::fail_closed(
            SecurityProfile::PrivateCloud,
            true,
            None,
            None,
            &pol,
            None,
        );
        // Untrusted JSON attempts to downgrade viaTor to false; fail-closed host ctx must reject without Tor.
        let err = svc
            .dispatch_shared_action("list_active_tees", &json!({ "viaTor": false }), &ctx)
            .await
            .unwrap_err();
        assert!(matches!(err, OpenGradientError::TorNotQualified(_)));
        let _ = fs::remove_dir_all(&dir);
    }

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
