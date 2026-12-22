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
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};

use super::OrbioError;
use crate::{
    integration_kit::{BoundedHttpError, IntegrationHttp},
    security_profile::SecurityProfile,
};

pub const ORBIO_BROKER_SENTINEL_TOKEN: &str = "__cloak_broker_injected__";
pub const MAX_BROKER_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const BROKER_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioBrokerClass { OrbioApi, OrbioOAuth, AttestationCollateral }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)] pub headers: BTreeMap<String, String>,
    #[serde(default)] pub body_base64: Option<String>,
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
    "/api/v1/incognito/", "/api/v1/aci/receipts/", "/api/v1/aci/sessions/", "/api/v1/models",
    "/api/v1/chat/completions", "/api/v1/messages", "/api/v1/key", "/api/v1/tools", "/api/v1/infra/tools",
];
const ORBIO_OAUTH_PATHS: &[&str] = &[
    "/.well-known/openid-configuration", "/oauth/authorize", "/api/oauth/token",
    "/api/oauth/register", "/api/oauth/revoke", "/api/oauth/userinfo", "/api/oauth/jwks",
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
        "authorization" | "cookie" | "proxy-authorization" | "referer" | "origin" | "host" | "x-forwarded-for" | "x-real-ip"
    )
}

fn has_path_traversal(raw: &str) -> bool {
    if raw.contains('\0') { return true; }
    let before_query = raw.split(&['?', '#'][..]).next().unwrap_or(raw);
    let path_part = match before_query.find("://") {
        Some(se) => before_query[se + 3..].find('/').map_or("", |s| &before_query[se + 3 + s..]),
        None => before_query,
    };
    let lower = path_part.to_ascii_lowercase();
    ["..", "%2e", "%2f", "%5c", "\\"].iter().any(|p| lower.contains(p))
}

fn path_matches(path: &str, prefixes: &[&str]) -> bool { prefixes.iter().any(|p| path == *p || path.starts_with(p)) }

/// Classifies an outbound URL against Cloak's compiled Orbio allowlists.
pub fn classify_url(
    raw_url: &str, test_api_origin: Option<&str>, test_collateral_origin: Option<&str>,
) -> Result<(Url, OrbioBrokerClass), OrbioError> {
    if has_path_traversal(raw_url) {
        return Err(OrbioError::BrokerBlocked(format!("path traversal rejected in '{raw_url}'")));
    }
    let url = Url::parse(raw_url).map_err(|_| OrbioError::BrokerBlocked(format!("malformed URL '{raw_url}'")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(OrbioError::BrokerBlocked("embedded URL userinfo credentials rejected".into()));
    }
    let (path, origin) = (url.path(), url.origin().ascii_serialization());
    if test_api_origin.is_some_and(|o| o == origin) && path_matches(path, ORBIO_API_PATHS) {
        return Ok((url, OrbioBrokerClass::OrbioApi));
    }
    if test_collateral_origin.is_some_and(|o| o == origin) {
        return Ok((url, OrbioBrokerClass::AttestationCollateral));
    }
    if url.scheme() != "https" {
        return Err(OrbioError::BrokerBlocked(format!("HTTPS required for Orbio broker target '{raw_url}'")));
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if url.port().is_some_and(|p| p != 443) {
        return Err(OrbioError::BrokerBlocked("non-standard HTTPS port rejected".into()));
    }
    if host == "api.orbio.so" && path_matches(path, ORBIO_API_PATHS) { return Ok((url, OrbioBrokerClass::OrbioApi)); }
    if host == "www.orbio.so" && path_matches(path, ORBIO_OAUTH_PATHS) { return Ok((url, OrbioBrokerClass::OrbioOAuth)); }
    if COLLATERAL_ALLOWLIST.iter().any(|(h, pfxs)| host == *h && path_matches(path, pfxs)) {
        return Ok((url, OrbioBrokerClass::AttestationCollateral));
    }
    Err(OrbioError::BrokerBlocked(format!("URL '{host}{path}' is outside the compiled Orbio API & attestation collateral allowlist")))
}

#[derive(Clone)]
pub struct OrbioNetworkBroker {
    tor: Arc<crate::taskmarket_tempo::TorSocksResolver>,
    test_api_origin: Option<String>,
    test_collateral_origin: Option<String>,
    trace: Arc<Mutex<Vec<OrbioBrokerTraceEntry>>>,
}

impl OrbioNetworkBroker {
    pub fn new(tor_socks_proxy: Option<String>) -> Self {
        Self {
            tor: Arc::new(crate::taskmarket_tempo::TorSocksResolver::new(tor_socks_proxy)),
            test_api_origin: None, test_collateral_origin: None, trace: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[cfg(test)]
    pub fn with_test_origins(api_origin: Option<String>, collateral_origin: Option<String>) -> Self {
        Self {
            tor: Arc::new(crate::taskmarket_tempo::TorSocksResolver::new(None)),
            test_api_origin: api_origin,
            test_collateral_origin: collateral_origin,
            trace: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn set_tor_socks_proxy(&self, tor_socks_proxy: Option<String>) { self.tor.set(tor_socks_proxy); }
    pub fn tor_socks_proxy(&self) -> Option<String> { self.tor.raw() }
    pub fn tor_qualified(&self) -> bool { self.tor.is_configured() }
    pub fn trace(&self) -> Vec<OrbioBrokerTraceEntry> { self.trace.lock().map(|g| g.clone()).unwrap_or_default() }

    fn record_trace(
        &self, class: Option<OrbioBrokerClass>, host: impl Into<String>, path: impl Into<String>,
        auth_injected: bool, via_tor: bool, outcome: impl Into<String>,
    ) {
        if let Ok(mut g) = self.trace.lock() {
            if g.len() >= 200 { g.remove(0); }
            g.push(OrbioBrokerTraceEntry {
                class, host: host.into(), path: path.into(), auth_injected, via_tor, outcome: outcome.into(),
            });
        }
    }

    pub fn build_http_client(&self, via_tor: bool) -> Result<Client, OrbioError> {
        self.tor.build_http_client(
            via_tor, BROKER_TIMEOUT, Some("RegentsCloak-Orbio/0.9"),
            "Tor routing was requested, but Cloak's managed Tor proxy is not running.",
            OrbioError::TorNotQualified, |e| OrbioError::BrokerBlocked(format!("failed to build HTTP client: {e}")),
        )
    }

    /// Executes an HTTP request on behalf of the sandboxed Incognito worker.
    /// Injects `access_token` STRICTLY on `OrbioApi` and strips auth/cookie headers on `AttestationCollateral`.
    pub async fn execute_worker_request(
        &self, profile: SecurityProfile, req: &WorkerHttpRequest, access_token: Option<&str>, via_tor: bool,
    ) -> Result<WorkerHttpResponse, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            self.record_trace(None, "<blocked>", "<blocked>", false, via_tor, "blocked:profile");
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio")));
        }
        let (url, class) = match classify_url(&req.url, self.test_api_origin.as_deref(), self.test_collateral_origin.as_deref()) {
            Ok(v) => v,
            Err(err) => { self.record_trace(None, &req.url, "", false, via_tor, "blocked:allowlist"); return Err(err); }
        };
        let (host, path) = (url.host_str().unwrap_or("").to_string(), url.path().to_string());
        let method = match req.method.to_ascii_uppercase().as_str() {
            "GET" => Method::GET, "POST" => Method::POST, "HEAD" => Method::HEAD,
            other => {
                self.record_trace(Some(class), &host, &path, false, via_tor, "blocked:method");
                return Err(OrbioError::BrokerBlocked(format!("HTTP method '{other}' not permitted")));
            }
        };
        let mut builder = self.build_http_client(via_tor)?.request(method, url.clone());
        for (k, v) in req.headers.iter().filter(|(k, _)| !is_stripped_header(k)) {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let mut auth_injected = false;
        if class == OrbioBrokerClass::OrbioApi && let Some(tok) = access_token.filter(|t| !t.trim().is_empty()) {
            builder = builder.header("authorization", format!("Bearer {tok}"));
            auth_injected = true;
        }
        let trace = |outcome: String| self.record_trace(Some(class), &host, &path, auth_injected, via_tor, outcome);
        if let Some(ref b64) = req.body_base64 {
            let bytes = BASE64.decode(b64).map_err(|_| OrbioError::BrokerBlocked("invalid base64 request body".into()))?;
            builder = builder.body(bytes);
        }
        let mut resp = builder.send().await.map_err(|e| {
            trace("failed:network".into());
            OrbioError::UpstreamError { status: 502, code: "network_error".into(), message: e.to_string(), retryable: false }
        })?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            trace(format!("blocked:redirect_{status}"));
            return Err(OrbioError::BrokerBlocked(format!("HTTP redirect {status} blocked to prevent host allowlist escape")));
        }
        let headers: BTreeMap<String, String> = resp.headers().iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|val| (k.as_str().to_ascii_lowercase(), val.to_string())))
            .collect();
        let body = IntegrationHttp::read_bounded(&mut resp, MAX_BROKER_RESPONSE_BYTES).await.map_err(|e| match e {
            BoundedHttpError::Oversized => {
                trace("blocked:too_large".into());
                OrbioError::BrokerBlocked("response body exceeded 4 MiB limit".into())
            }
            BoundedHttpError::Transport => OrbioError::UpstreamError {
                status: 502, code: "stream_read_error".into(), message: "response stream read failed".into(), retryable: false,
            },
        })?;
        trace(format!("ok:http_{status}"));
        Ok(WorkerHttpResponse { status, headers, body_base64: BASE64.encode(&body) })
    }
}
