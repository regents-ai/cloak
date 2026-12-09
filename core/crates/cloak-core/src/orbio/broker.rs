//! Origin- and auth-partitioned Rust HTTP broker for the zero-network Orbio Incognito worker
//! and shared Orbio REST calls.
//!
//! Security guarantees:
//! 1. OAuth Bearer tokens are injected STRICTLY on `https://api.orbio.so` (`OrbioApi`).
//! 2. `Authorization`, `Cookie`, `Referer`, `Origin`, and forwarding headers are ALWAYS stripped
//!    on attestation/DCAP/GPU collateral hosts (`AttestationCollateral`).
//! 3. HTTP redirects are disabled (`redirect::Policy::none()`) to prevent host allowlist escape.
//! 4. Response bodies are hard-capped at `4 MiB`.
//! 5. Under `via_tor: true`, a verified SOCKS5 Tor proxy is required fail-closed (no clearnet fallback).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use reqwest::{Client, Method, Url, redirect};
use serde::{Deserialize, Serialize};

use super::OrbioError;
use crate::security_profile::SecurityProfile;

pub const ORBIO_BROKER_SENTINEL_TOKEN: &str = "__cloak_broker_injected__";
pub const MAX_BROKER_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const BROKER_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioBrokerClass {
    OrbioApi,
    OrbioOAuth,
    AttestationCollateral,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioBrokerTraceEntry {
    pub class: Option<OrbioBrokerClass>,
    pub host: String,
    pub path: String,
    pub auth_injected: bool,
    pub via_tor: bool,
    pub outcome: String,
}

const ORBIO_API_PATHS: &[&str] = &[
    "/api/v1/incognito/",
    "/api/v1/aci/receipts/",
    "/api/v1/aci/sessions/",
    "/api/v1/models",
    "/api/v1/chat/completions",
    "/api/v1/messages",
    "/api/v1/key",
    "/api/v1/tools",
    "/api/v1/infra/tools",
];

const ORBIO_OAUTH_PATHS: &[&str] = &[
    "/.well-known/openid-configuration",
    "/oauth/authorize",
    "/api/oauth/token",
    "/api/oauth/register",
    "/api/oauth/revoke",
    "/api/oauth/userinfo",
    "/api/oauth/jwks",
];

const COLLATERAL_ALLOWLIST: &[(&str, &[&str])] = &[
    ("inference.phala.com", &["/v1/aci/attestation"]),
    ("cloud-api.near.ai", &["/v1/attestation", "/v1/models"]),
    ("nras.attestation.nvidia.com", &["/v3/attest/gpu", "/.well-known/jwks.json"]),
    ("pccs.phala.network", &["/sgx/certification/v4/", "/tdx/certification/v4/"]),
    ("api.trustedservices.intel.com", &["/sgx/certification/v4/", "/tdx/certification/v4/"]),
    ("certificates.trustedservices.intel.com", &["/"]),
];

fn is_stripped_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "cookie"
            | "proxy-authorization"
            | "referer"
            | "origin"
            | "host"
            | "x-forwarded-for"
            | "x-real-ip"
    )
}

fn has_path_traversal(raw: &str) -> bool {
    if raw.contains('\0') {
        return true;
    }
    // Check path-traversal sequences ONLY on the path component (before `?` or `#`) so legitimate
    // URL-encoded slashes (`%2F`) in query parameters such as `?model=deepseek-ai%2F...` are not
    // falsely rejected while encoded slashes/dot-segments in the path remain blocked.
    let before_query = raw.split(&['?', '#'][..]).next().unwrap_or(raw);
    let path_part = match before_query.find("://") {
        Some(scheme_end) => {
            let rest = &before_query[scheme_end + 3..];
            match rest.find('/') {
                Some(slash) => &rest[slash..],
                None => "",
            }
        }
        None => before_query,
    };
    let lower = path_part.to_ascii_lowercase();
    lower.contains("..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains('\\')
}

/// Classifies an outbound URL against Cloak's compiled Orbio allowlists.
pub fn classify_url(
    raw_url: &str,
    test_api_origin: Option<&str>,
    test_collateral_origin: Option<&str>,
) -> Result<(Url, OrbioBrokerClass), OrbioError> {
    if has_path_traversal(raw_url) {
        return Err(OrbioError::BrokerBlocked(format!("path traversal rejected in '{raw_url}'")));
    }
    let url = Url::parse(raw_url)
        .map_err(|_| OrbioError::BrokerBlocked(format!("malformed URL '{raw_url}'")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(OrbioError::BrokerBlocked("embedded URL userinfo credentials rejected".into()));
    }
    let path = url.path();
    let origin = url.origin().ascii_serialization();

    if let Some(test_api) = test_api_origin
        && origin == test_api
        && ORBIO_API_PATHS.iter().any(|p| path == *p || path.starts_with(p))
    {
        return Ok((url, OrbioBrokerClass::OrbioApi));
    }
    if let Some(test_col) = test_collateral_origin
        && origin == test_col
    {
        return Ok((url, OrbioBrokerClass::AttestationCollateral));
    }

    if url.scheme() != "https" {
        return Err(OrbioError::BrokerBlocked(format!(
            "HTTPS required for Orbio broker target '{raw_url}'"
        )));
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if url.port().is_some_and(|p| p != 443) {
        return Err(OrbioError::BrokerBlocked("non-standard HTTPS port rejected".into()));
    }

    if host == "api.orbio.so" && ORBIO_API_PATHS.iter().any(|p| path == *p || path.starts_with(p)) {
        return Ok((url, OrbioBrokerClass::OrbioApi));
    }
    if host == "www.orbio.so" && ORBIO_OAUTH_PATHS.iter().any(|p| path == *p || path.starts_with(p)) {
        return Ok((url, OrbioBrokerClass::OrbioOAuth));
    }
    for (allowed_host, prefixes) in COLLATERAL_ALLOWLIST {
        if host == *allowed_host && prefixes.iter().any(|p| path == *p || path.starts_with(p)) {
            return Ok((url, OrbioBrokerClass::AttestationCollateral));
        }
    }

    Err(OrbioError::BrokerBlocked(format!(
        "URL '{host}{path}' is outside the compiled Orbio API & attestation collateral allowlist"
    )))
}

#[derive(Clone)]
pub struct OrbioNetworkBroker {
    tor_socks_proxy: Arc<Mutex<Option<String>>>,
    #[cfg(unix)]
    unix_tor_bridge: Arc<Mutex<Option<(String, crate::taskmarket_tempo::UnixTorBridge)>>>,
    test_api_origin: Option<String>,
    test_collateral_origin: Option<String>,
    trace: Arc<Mutex<Vec<OrbioBrokerTraceEntry>>>,
}

impl OrbioNetworkBroker {
    pub fn new(tor_socks_proxy: Option<String>) -> Self {
        Self {
            tor_socks_proxy: Arc::new(Mutex::new(tor_socks_proxy.filter(|s| !s.trim().is_empty()))),
            #[cfg(unix)]
            unix_tor_bridge: Arc::new(Mutex::new(None)),
            test_api_origin: None,
            test_collateral_origin: None,
            trace: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[cfg(test)]
    pub fn with_test_origins(api_origin: Option<String>, collateral_origin: Option<String>) -> Self {
        Self {
            tor_socks_proxy: Arc::new(Mutex::new(None)),
            #[cfg(unix)]
            unix_tor_bridge: Arc::new(Mutex::new(None)),
            test_api_origin: api_origin,
            test_collateral_origin: collateral_origin,
            trace: Arc::new(Mutex::new(Vec::new())),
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

    pub fn tor_socks_proxy(&self) -> Option<String> {
        self.tor_socks_proxy.lock().ok().and_then(|g| g.clone())
    }

    pub fn tor_qualified(&self) -> bool {
        self.tor_socks_proxy().is_some()
    }

    pub fn trace(&self) -> Vec<OrbioBrokerTraceEntry> {
        self.trace.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn record_trace(
        &self,
        class: Option<OrbioBrokerClass>,
        host: impl Into<String>,
        path: impl Into<String>,
        auth_injected: bool,
        via_tor: bool,
        outcome: impl Into<String>,
    ) {
        if let Ok(mut g) = self.trace.lock() {
            if g.len() >= 200 {
                g.remove(0);
            }
            g.push(OrbioBrokerTraceEntry {
                class,
                host: host.into(),
                path: path.into(),
                auth_injected,
                via_tor,
                outcome: outcome.into(),
            });
        }
    }

    fn resolve_tor_proxy_url(&self) -> Result<String, OrbioError> {
        let Some(raw) = self.tor_socks_proxy() else {
            return Err(OrbioError::TorNotQualified(
                "Tor routing was requested, but Cloak's managed Tor proxy is not running.".into(),
            ));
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
                let mut g = self
                    .unix_tor_bridge
                    .lock()
                    .map_err(|_| OrbioError::TorNotQualified("Tor bridge lock poisoned".into()))?;
                if let Some((cached, bridge)) = g.as_ref()
                    && cached == sock_path
                {
                    return Ok(format!("socks5h://127.0.0.1:{}", bridge.loopback_port()));
                }
                let bridge = crate::taskmarket_tempo::UnixTorBridge::start(sock_path.to_string())
                    .map_err(|e| OrbioError::TorNotQualified(format!("Tor Unix socket bridge failed: {e}")))?;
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

    pub fn build_http_client(&self, via_tor: bool) -> Result<Client, OrbioError> {
        let mut builder = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(BROKER_TIMEOUT)
            .user_agent("RegentsCloak-Orbio/0.9");
        if via_tor {
            let proxy_url = self.resolve_tor_proxy_url()?;
            let proxy = reqwest::Proxy::all(&proxy_url)
                .map_err(|e| OrbioError::TorNotQualified(format!("invalid Tor proxy URL: {e}")))?;
            builder = builder.proxy(proxy);
        }
        builder
            .build()
            .map_err(|e| OrbioError::BrokerBlocked(format!("failed to build HTTP client: {e}")))
    }

    /// Executes an HTTP request on behalf of the sandboxed Incognito worker.
    /// Injects `access_token` STRICTLY when the validated destination is `OrbioBrokerClass::OrbioApi`,
    /// and strips all auth/cookie headers on `AttestationCollateral`.
    pub async fn execute_worker_request(
        &self,
        profile: SecurityProfile,
        req: &WorkerHttpRequest,
        access_token: Option<&str>,
        via_tor: bool,
    ) -> Result<WorkerHttpResponse, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            self.record_trace(None, "<blocked>", "<blocked>", false, via_tor, "blocked:profile");
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }

        let (url, class) = match classify_url(
            &req.url,
            self.test_api_origin.as_deref(),
            self.test_collateral_origin.as_deref(),
        ) {
            Ok(v) => v,
            Err(err) => {
                self.record_trace(None, &req.url, "", false, via_tor, "blocked:allowlist");
                return Err(err);
            }
        };

        let host = url.host_str().unwrap_or("").to_string();
        let path = url.path().to_string();
        let method = match req.method.to_ascii_uppercase().as_str() {
            "GET" => Method::GET,
            "POST" => Method::POST,
            "HEAD" => Method::HEAD,
            other => {
                self.record_trace(Some(class), &host, &path, false, via_tor, "blocked:method");
                return Err(OrbioError::BrokerBlocked(format!("HTTP method '{other}' not permitted")));
            }
        };

        let client = self.build_http_client(via_tor)?;
        let mut builder = client.request(method, url.clone());
        for (k, v) in &req.headers {
            if !is_stripped_header(k) {
                builder = builder.header(k.as_str(), v.as_str());
            }
        }

        let auth_injected = if class == OrbioBrokerClass::OrbioApi {
            if let Some(tok) = access_token.filter(|t| !t.trim().is_empty()) {
                builder = builder.header("authorization", format!("Bearer {tok}"));
                true
            } else {
                false
            }
        } else {
            false
        };

        if let Some(ref b64) = req.body_base64 {
            let bytes = BASE64
                .decode(b64)
                .map_err(|_| OrbioError::BrokerBlocked("invalid base64 request body".into()))?;
            builder = builder.body(bytes);
        }

        let mut resp = builder.send().await.map_err(|e| {
            self.record_trace(Some(class), &host, &path, auth_injected, via_tor, "failed:network");
            OrbioError::UpstreamError {
                status: 502,
                code: "network_error".into(),
                message: e.to_string(),
                retryable: false,
            }
        })?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            self.record_trace(
                Some(class),
                &host,
                &path,
                auth_injected,
                via_tor,
                format!("blocked:redirect_{status}"),
            );
            return Err(OrbioError::BrokerBlocked(format!(
                "HTTP redirect {status} blocked to prevent host allowlist escape"
            )));
        }

        if resp.content_length().is_some_and(|n| n > MAX_BROKER_RESPONSE_BYTES as u64) {
            self.record_trace(Some(class), &host, &path, auth_injected, via_tor, "blocked:too_large");
            return Err(OrbioError::BrokerBlocked("response exceeded 4 MiB safety limit".into()));
        }

        let mut headers = BTreeMap::new();
        for (k, v) in resp.headers() {
            if let Ok(val) = v.to_str() {
                headers.insert(k.as_str().to_ascii_lowercase(), val.to_string());
            }
        }

        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| OrbioError::UpstreamError {
            status: 502,
            code: "stream_read_error".into(),
            message: e.to_string(),
            retryable: false,
        })? {
            if body.len().saturating_add(chunk.len()) > MAX_BROKER_RESPONSE_BYTES {
                self.record_trace(Some(class), &host, &path, auth_injected, via_tor, "blocked:too_large");
                return Err(OrbioError::BrokerBlocked("response body exceeded 4 MiB limit".into()));
            }
            body.extend_from_slice(&chunk);
        }

        self.record_trace(Some(class), &host, &path, auth_injected, via_tor, format!("ok:http_{status}"));
        Ok(WorkerHttpResponse {
            status,
            headers,
            body_base64: BASE64.encode(&body),
        })
    }
}
