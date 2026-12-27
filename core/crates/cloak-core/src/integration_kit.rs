//! Shared backend primitives for Regents Cloak integrations:
//! 1. [`IntegrationHttp`] — single Tor/Direct/Loopback/HTTPS/SSRF-pinned `reqwest::Client` factory,
//!    URL SSRF validator, bounded response reader, and cooldown retry helper.
//! 2. [`TypedStore`] — owner-only (`0600`) atomic JSON store with 16 MiB default cap,
//!    symlink rejection, and strictly side-effect-free read-only loading.
//! 3. [`EvmRpcClient`] — multi-RPC failover, `eth_call` / `eth_blockNumber` /
//!    `eth_getTransactionReceipt` polling, ABI/hex codecs, and checked u256/micro-USD parsing.
//! 4. [`McpToolSpec`] / [`McpArgs`] / [`JsonParams`] — declarative MCP tool schema,
//!    argument extraction, `ApprovalBindingV3` minting, and action-graph helpers.

use std::collections::HashMap;
use std::io;
use std::marker::PhantomData;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use thiserror::Error;
use url::{Host, Url};
use uuid::Uuid;

use crate::agent_home::PolicyEpochStore;
use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, compute_posture_hash, guard_untrusted_text,
};
use crate::approval_contract::{APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage};
use crate::credentials::keccak256;
use crate::net_transport::{
    PinnedHttpClientOptions, SafePinnedDnsResolver, TorSocksResolver,
    is_always_blocked_metadata_host, is_explicit_loopback_host, is_non_public_ip,
    isolate_socks5_url, resolve_and_pin_host_addrs,
};
use crate::security_profile::SecurityProfile;
use crate::storage::{self, read_bounded_regular_file_if_present, reject_symlink_path};
use crate::vault::is_valid_evm_address;
use crate::work_http::retry_after_seconds;

// ===========================================================================
// 1. IntegrationHttp — unified Tor / Direct / Loopback / SSRF-pinned transport
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BoundedHttpError {
    #[error("HTTP response exceeded safety size limit")]
    Oversized,
    #[error("HTTP response stream interrupted")]
    Transport,
}

#[derive(Debug, Clone, Copy)]
pub struct DirectHttpOptions<'a> {
    pub timeout: Duration,
    pub connect_timeout: Option<Duration>,
    pub user_agent: Option<&'a str>,
    pub pool_max_idle_per_host: Option<usize>,
    pub pool_idle_timeout: Option<Duration>,
    pub https_only: bool,
    pub referer: bool,
    pub no_proxy: bool,
}

impl Default for DirectHttpOptions<'_> {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            connect_timeout: Some(Duration::from_secs(10)),
            user_agent: None,
            pool_max_idle_per_host: None,
            pool_idle_timeout: None,
            https_only: false,
            referer: true,
            no_proxy: true,
        }
    }
}

pub struct IntegrationHttp;

type PooledClientKey = (u64, Option<u64>, Option<String>, Option<usize>, bool);
type PooledClientMap = Mutex<HashMap<PooledClientKey, reqwest::Client>>;

fn apply_common_builder(
    mut b: reqwest::ClientBuilder,
    connect_timeout: Option<Duration>,
    user_agent: Option<&str>,
    pool_max_idle_per_host: Option<usize>,
) -> reqwest::ClientBuilder {
    if let Some(ct) = connect_timeout {
        b = b.connect_timeout(ct);
    }
    if let Some(ua) = user_agent {
        b = b.user_agent(ua);
    }
    if let Some(max_idle) = pool_max_idle_per_host {
        b = b.pool_max_idle_per_host(max_idle);
    }
    b
}

impl IntegrationHttp {
    pub fn build_direct(opts: DirectHttpOptions<'_>) -> Result<reqwest::Client, reqwest::Error> {
        let mut b = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(opts.timeout);
        if opts.no_proxy {
            b = b.no_proxy();
        }
        if opts.https_only {
            b = b.https_only(true);
        }
        if !opts.referer {
            b = b.referer(false);
        }
        b = apply_common_builder(
            b,
            opts.connect_timeout,
            opts.user_agent,
            opts.pool_max_idle_per_host,
        );
        if let Some(idle_to) = opts.pool_idle_timeout {
            b = b.pool_idle_timeout(idle_to);
        }
        b.build()
    }

    pub fn pooled_direct(
        timeout: Duration,
        connect_timeout: Option<Duration>,
        user_agent: Option<&str>,
        pool_max_idle_per_host: Option<usize>,
        pool_idle_timeout: Option<Duration>,
    ) -> Result<reqwest::Client, reqwest::Error> {
        static POOL: OnceLock<PooledClientMap> = OnceLock::new();
        let key: PooledClientKey = (
            timeout.as_secs(),
            connect_timeout.map(|d| d.as_secs()),
            user_agent.map(str::to_string),
            pool_max_idle_per_host,
            pool_idle_timeout.is_some(),
        );
        let map = POOL.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = map.lock()
            && let Some(cached) = guard.get(&key)
        {
            return Ok(cached.clone());
        }
        let client = Self::build_direct(DirectHttpOptions {
            timeout,
            connect_timeout,
            user_agent,
            pool_max_idle_per_host,
            pool_idle_timeout,
            ..Default::default()
        })?;
        if let Ok(mut guard) = map.lock() {
            if guard.len() >= 16 {
                guard.clear();
            }
            guard.insert(key, client.clone());
        }
        Ok(client)
    }

    pub fn loopback(
        connect_timeout: Option<Duration>,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<reqwest::Client, reqwest::Error> {
        Self::build_direct(DirectHttpOptions {
            timeout,
            connect_timeout,
            user_agent,
            ..Default::default()
        })
    }

    /// Direct clearnet/loopback client with post-DNS SSRF blocking via `SafePinnedDnsResolver`,
    /// no proxy, and no HTTP redirects (reusable for multi-endpoint RPC clients).
    pub fn pinned_dns_direct(
        connect_timeout: Option<Duration>,
        timeout: Duration,
        allow_explicit_loopback: bool,
    ) -> Result<reqwest::Client, reqwest::Error> {
        let b = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .dns_resolver(Arc::new(SafePinnedDnsResolver::new(
                allow_explicit_loopback,
            )));
        apply_common_builder(b, connect_timeout, None, None).build()
    }

    pub fn https_download(
        connect_timeout: Duration,
        timeout: Option<Duration>,
        user_agent: Option<&str>,
        pool_max_idle_per_host: Option<usize>,
        max_redirects: usize,
    ) -> Result<reqwest::Client, reqwest::Error> {
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= max_redirects {
                attempt.error("too many redirects")
            } else if attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.error("refused non-HTTPS redirect")
            }
        });
        let mut b = reqwest::Client::builder().no_proxy().redirect(policy);
        if let Some(t) = timeout {
            b = b.timeout(t);
        }
        apply_common_builder(b, Some(connect_timeout), user_agent, pool_max_idle_per_host).build()
    }

    pub fn tor_from_proxy_url(
        socks_proxy_url: &str,
        timeout: Duration,
        connect_timeout: Option<Duration>,
        user_agent: Option<&str>,
        pool_max_idle_per_host: Option<usize>,
        referer: bool,
    ) -> Result<reqwest::Client, String> {
        let isolated = isolate_socks5_url(socks_proxy_url)?;
        let proxy =
            reqwest::Proxy::all(&isolated).map_err(|e| format!("invalid Tor proxy URL: {e}"))?;
        let mut b = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .proxy(proxy);
        if !referer {
            b = b.referer(false);
        }
        apply_common_builder(b, connect_timeout, user_agent, pool_max_idle_per_host)
            .build()
            .map_err(|e| format!("Tor HTTP client init failed: {e}"))
    }

    pub async fn pinned_direct_for_url(
        url: &Url,
        allow_explicit_loopback: bool,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<reqwest::Client, String> {
        let host = url
            .host_str()
            .ok_or_else(|| "target URL is missing a host".to_string())?;
        let port = url
            .port_or_known_default()
            .unwrap_or(if url.scheme() == "http" { 80 } else { 443 });
        let pinned = resolve_and_pin_host_addrs(host, port, allow_explicit_loopback).await?;
        let mut b = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .dns_resolver(Arc::new(SafePinnedDnsResolver::new(
                allow_explicit_loopback,
            )));
        b = apply_common_builder(b, Some(Duration::from_secs(15)), user_agent, None);
        if matches!(url.host(), Some(Host::Domain(_))) {
            b = b.resolve_to_addrs(&pinned.host, &pinned.addrs);
        }
        b.build().map_err(|e| e.to_string())
    }

    pub async fn pinned_or_tor_for_url<E>(
        resolver: &TorSocksResolver,
        url: &Url,
        opts: PinnedHttpClientOptions<'_>,
        map_tor_err: impl Fn(String) -> E,
        map_build_err: impl Fn(String) -> E,
    ) -> Result<reqwest::Client, E> {
        if opts.via_tor {
            let proxy = resolver
                .resolve_proxy_url(opts.missing_tor_msg)
                .map_err(&map_tor_err)?;
            return Self::tor_from_proxy_url(
                &proxy,
                opts.timeout,
                None,
                opts.user_agent,
                None,
                true,
            )
            .map_err(&map_build_err);
        }
        Self::pinned_direct_for_url(
            url,
            opts.allow_explicit_loopback,
            opts.timeout,
            opts.user_agent,
        )
        .await
        .map_err(map_build_err)
    }

    pub fn build_with_tls(
        tls_cfg: rustls::ClientConfig,
        tor_socks_proxy: Option<&str>,
        via_tor: bool,
        timeout: Duration,
    ) -> Result<reqwest::Client, String> {
        let mut b = reqwest::Client::builder()
            .no_proxy()
            .use_preconfigured_tls(tls_cfg)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout);
        if via_tor {
            let raw = tor_socks_proxy
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| "no active Tor SOCKS5 proxy".to_string())?;
            let proxy = reqwest::Proxy::all(&isolate_socks5_url(raw)?)
                .map_err(|e| format!("invalid Tor proxy: {e}"))?;
            b = b.proxy(proxy);
        }
        b.build()
            .map_err(|e| format!("TLS HTTP client init failed: {e}"))
    }

    /// Returns `true` if `host` is localhost, `.local`/`.internal`/`home.arpa`, metadata, or non-public IP.
    pub fn is_private_or_local_host(host: &str) -> bool {
        let clean = host.trim().trim_matches(['[', ']']).trim_end_matches('.');
        let low = clean.to_ascii_lowercase();
        if low.is_empty()
            || is_always_blocked_metadata_host(clean)
            || matches!(low.as_str(), "localhost" | "home.arpa")
            || [".localhost", ".local", ".internal", ".home.arpa"]
                .iter()
                .any(|s| low.ends_with(s))
        {
            return true;
        }
        clean.parse::<IpAddr>().is_ok_and(is_non_public_ip)
    }

    pub fn validate_https_url(raw: &str, allow_loopback_http: bool) -> Result<Url, String> {
        let url = Url::parse(raw.trim()).map_err(|_| "Invalid HTTPS URL.".to_string())?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("URL credentials are not allowed.".into());
        }
        let host = url
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "URL must include a host.".to_string())?;
        let clean = host.trim_matches(['[', ']']);
        if is_always_blocked_metadata_host(clean) {
            return Err(format!("Blocked connection to metadata host '{host}'."));
        }
        if allow_loopback_http && url.scheme() == "http" && is_explicit_loopback_host(clean) {
            return Ok(url);
        }
        if url.scheme() != "https" {
            return Err("Only HTTPS URLs are permitted.".into());
        }
        if Self::is_private_or_local_host(clean) {
            return Err("Private/loopback endpoints are blocked.".into());
        }
        Ok(url)
    }

    pub async fn read_bounded(
        response: &mut reqwest::Response,
        limit: usize,
    ) -> Result<Vec<u8>, BoundedHttpError> {
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(BoundedHttpError::Oversized);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| BoundedHttpError::Transport)?
        {
            if bytes.len().saturating_add(chunk.len()) > limit {
                return Err(BoundedHttpError::Oversized);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn read_bounded_truncated(
        response: &mut reqwest::Response,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            let take = limit.saturating_sub(out.len()).min(chunk.len());
            out.extend_from_slice(&chunk[..take]);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn retry_after_secs(headers: &HeaderMap) -> Option<u64> {
        retry_after_seconds(headers)
    }
}

// ===========================================================================
// 2. TypedStore<T> — owner-only (0600) atomic JSON store (16 MiB default cap)
// ===========================================================================

pub const TYPED_STORE_MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TypedStore<T> {
    path: PathBuf,
    max_bytes: u64,
    label: &'static str,
    _marker: PhantomData<fn() -> T>,
}

impl<T> TypedStore<T> {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_options(path, TYPED_STORE_MAX_BYTES, "store")
    }
    pub fn with_max_bytes(path: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self::with_options(path, max_bytes, "store")
    }
    pub fn with_options(path: impl Into<PathBuf>, max_bytes: u64, label: &'static str) -> Self {
        Self {
            path: path.into(),
            max_bytes,
            label,
            _marker: PhantomData,
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }
}

impl<T: DeserializeOwned> TypedStore<T> {
    pub fn load_opt_read_only(&self) -> io::Result<Option<T>> {
        let Some(bytes) =
            read_bounded_regular_file_if_present(&self.path, self.max_bytes, self.label)?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn load_or_quarantine(&self, quarantine_stem: &str) -> Result<Option<T>, String> {
        let Some(bytes) =
            read_bounded_regular_file_if_present(&self.path, self.max_bytes, self.label)
                .map_err(|e| format!("Could not read {}: {e}", self.label))?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            let note = storage::quarantine_corrupt_file(&self.path, &bytes, quarantine_stem)
                .map(|p| format!(" (quarantined to {})", p.display()))
                .unwrap_or_default();
            format!(
                "{} corrupted ({e}){note}; stopped to protect your saved data.",
                self.label
            )
        })
    }
}

impl<T: DeserializeOwned + Default> TypedStore<T> {
    pub fn load_read_only(&self) -> io::Result<T> {
        Ok(self.load_opt_read_only()?.unwrap_or_default())
    }
}

impl<T: Serialize> TypedStore<T> {
    pub fn save_atomic(&self, value: &T) -> io::Result<()> {
        let encoded = serde_json::to_vec_pretty(value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if encoded.len() as u64 > self.max_bytes {
            let msg = format!(
                "{} write exceeds {}-byte cap ({} bytes)",
                self.label,
                self.max_bytes,
                encoded.len()
            );
            return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
        }
        reject_symlink_path(&self.path)?;
        storage::write_owner_only_atomically(&self.path, &encoded)
    }
}

impl<T: Serialize + DeserializeOwned + Default> TypedStore<T> {
    pub fn read_or_reconcile(
        &self,
        mut reconcile: impl FnMut(&mut T) -> bool,
    ) -> io::Result<(T, bool)> {
        let mut preview = self.load_read_only()?;
        if !reconcile(&mut preview) {
            return Ok((preview, false));
        }
        reject_symlink_path(&self.path)?;
        if let Some(parent) = self.path.parent() {
            storage::make_owner_only_dir(parent)?;
        }
        storage::with_file_lock(&self.path, || {
            let mut value = self.load_read_only()?;
            let dirty = reconcile(&mut value);
            if dirty {
                self.save_atomic(&value)?;
            }
            Ok((value, dirty))
        })
    }

    pub fn mutate<R>(&self, f: impl FnOnce(&mut T) -> io::Result<R>) -> io::Result<R> {
        Ok(self
            .mutate_typed(|v| f(v).map(|r| (true, r)), |e| e, |e| e)?
            .1)
    }

    pub fn mutate_typed<R, E>(
        &self,
        f: impl FnOnce(&mut T) -> Result<(bool, R), E>,
        map_symlink: impl Fn(io::Error) -> E,
        map_io: impl Fn(io::Error) -> E,
    ) -> Result<(T, R), E> {
        reject_symlink_path(&self.path).map_err(&map_symlink)?;
        if let Some(parent) = self.path.parent() {
            storage::make_owner_only_dir(parent).map_err(&map_io)?;
        }
        let mut inner_err: Option<E> = None;
        let res = storage::with_file_lock::<Option<(T, R)>, io::Error>(&self.path, || {
            let mut value = self.load_read_only()?;
            match f(&mut value) {
                Ok((dirty, out)) => {
                    if dirty {
                        self.save_atomic(&value)?;
                    }
                    Ok(Some((value, out)))
                }
                Err(e) => {
                    inner_err = Some(e);
                    Ok(None)
                }
            }
        })
        .map_err(&map_io)?;
        if let Some(e) = inner_err {
            return Err(e);
        }
        res.ok_or_else(|| map_io(io::Error::other("store mutation aborted")))
    }
}

// ===========================================================================
// 3. EvmRpcClient — multi-RPC failover, ABI/hex codecs, receipt polling
// ===========================================================================

pub const DEFAULT_EVM_RPC_MAX_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EvmRpcError {
    #[error("{0}")]
    Blocked(String),
    #[error("{0}")]
    InvalidEndpoint(String),
    #[error("{0}")]
    Transport(String),
    #[error("{0}")]
    RpcError(String),
    #[error("{0}")]
    Decode(String),
    #[error("RPC chain ID mismatch: expected {expected}, got {actual}.")]
    ChainMismatch { expected: u64, actual: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxReceiptOutcome {
    Confirmed(Value),
    Reverted,
    Pending,
}

pub struct EvmRpcClient {
    endpoints: Vec<String>,
    client: reqwest::Client,
    _tor_resolver: Option<TorSocksResolver>,
    max_response_bytes: usize,
}

impl EvmRpcClient {
    pub fn new(
        endpoints: Vec<String>,
        client: reqwest::Client,
        tor_resolver: Option<TorSocksResolver>,
        max_response_bytes: usize,
    ) -> Result<Self, EvmRpcError> {
        if endpoints.is_empty() {
            return Err(EvmRpcError::InvalidEndpoint(
                "At least one EVM RPC endpoint is required.".into(),
            ));
        }
        Ok(Self {
            endpoints,
            client,
            _tor_resolver: tor_resolver,
            max_response_bytes,
        })
    }

    pub fn single(
        endpoint: impl Into<String>,
        client: reqwest::Client,
        tor_resolver: Option<TorSocksResolver>,
    ) -> Self {
        Self {
            endpoints: vec![endpoint.into()],
            client,
            _tor_resolver: tor_resolver,
            max_response_bytes: DEFAULT_EVM_RPC_MAX_BYTES,
        }
    }

    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }

    pub fn json_rpc_request(id: u64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    pub fn eth_call_request(id: u64, to: &str, data_hex: &str) -> Value {
        Self::json_rpc_request(
            id,
            "eth_call",
            json!([{ "to": to, "data": data_hex }, "latest"]),
        )
    }

    pub async fn post_raw(
        &self,
        payload: &Value,
        label: &str,
    ) -> Result<(String, Value), EvmRpcError> {
        let mut last_err = None;
        for ep in &self.endpoints {
            match self.post_one(ep, payload, label).await {
                Ok(val) => return Ok((ep.clone(), val)),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| EvmRpcError::Transport(format!("{label} failed."))))
    }

    async fn post_one(
        &self,
        endpoint: &str,
        payload: &Value,
        label: &str,
    ) -> Result<Value, EvmRpcError> {
        let mut resp = self
            .client
            .post(endpoint)
            .header("Accept", "application/json")
            .json(payload)
            .send()
            .await
            .map_err(|e| EvmRpcError::Transport(format!("{label} request failed: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(EvmRpcError::Transport(format!(
                "{label} returned HTTP {}.",
                status.as_u16()
            )));
        }
        let body = IntegrationHttp::read_bounded(&mut resp, self.max_response_bytes)
            .await
            .map_err(|e| match e {
                BoundedHttpError::Oversized => EvmRpcError::Decode(format!(
                    "{label} response exceeded {} bytes.",
                    self.max_response_bytes
                )),
                BoundedHttpError::Transport => {
                    EvmRpcError::Transport(format!("{label} stream interrupted."))
                }
            })?;
        serde_json::from_slice(&body)
            .map_err(|e| EvmRpcError::Decode(format!("{label} invalid JSON: {e}")))
    }

    pub async fn post_batch(
        &self,
        batch: &[Value],
        expected_chain_id: Option<u64>,
        label: &str,
    ) -> Result<(String, HashMap<u64, Value>), EvmRpcError> {
        let (ep, val) = self.post_raw(&Value::Array(batch.to_vec()), label).await?;
        let Value::Array(items) = val else {
            return Err(EvmRpcError::Decode(format!(
                "{label} did not return a JSON-RPC batch array."
            )));
        };
        let by_id: HashMap<u64, Value> = items
            .into_iter()
            .filter_map(|item| item.get("id").and_then(Value::as_u64).map(|id| (id, item)))
            .collect();
        if let Some(expected) = expected_chain_id {
            verify_rpc_chain_id_map(&by_id, expected)?;
        }
        Ok((ep, by_id))
    }

    pub async fn eth_call(
        &self,
        to: &str,
        calldata_hex: &str,
        expected_chain_id: Option<u64>,
        label: &str,
    ) -> Result<(String, Vec<u8>), EvmRpcError> {
        let (ep, raw_hex) = if let Some(cid) = expected_chain_id {
            let batch = [
                Self::json_rpc_request(1, "eth_chainId", json!([])),
                Self::eth_call_request(2, to, calldata_hex),
            ];
            let (ep, by_id) = self.post_batch(&batch, Some(cid), label).await?;
            (ep, extract_rpc_result_str(&by_id, 2, label)?.to_string())
        } else {
            let (ep, val) = self
                .post_raw(&Self::eth_call_request(1, to, calldata_hex), label)
                .await?;
            (ep, extract_single_rpc_str(&val, label)?.to_string())
        };
        Ok((ep, decode_hex_bytes(&raw_hex).map_err(EvmRpcError::Decode)?))
    }

    pub async fn eth_block_number(&self) -> Result<(String, u64), EvmRpcError> {
        let (ep, val) = self
            .post_raw(
                &Self::json_rpc_request(1, "eth_blockNumber", json!([])),
                "eth_blockNumber",
            )
            .await?;
        Ok((
            ep,
            parse_hex_u64(extract_single_rpc_str(&val, "eth_blockNumber")?)
                .map_err(EvmRpcError::Decode)?,
        ))
    }

    pub async fn eth_get_transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> Result<Option<Value>, EvmRpcError> {
        let req = Self::json_rpc_request(1, "eth_getTransactionReceipt", json!([tx_hash]));
        let (_, mut val) = self.post_raw(&req, "eth_getTransactionReceipt").await?;
        if let Some(err) = val.get("error")
            && !err.is_null()
        {
            return Err(EvmRpcError::RpcError(format!(
                "eth_getTransactionReceipt error: {err}"
            )));
        }
        let res = val["result"].take();
        Ok((!res.is_null()).then_some(res))
    }

    pub async fn eth_send_raw_transaction(
        &self,
        signed_tx_bytes: &[u8],
        label: &str,
    ) -> Result<String, EvmRpcError> {
        let req = Self::json_rpc_request(
            10,
            "eth_sendRawTransaction",
            json!([encode_hex_0x(signed_tx_bytes)]),
        );
        let (_, val) = self.post_raw(&req, label).await?;
        let hash = extract_single_rpc_str(&val, label)?;
        if !is_tx_hash_hex(hash) {
            return Err(EvmRpcError::Decode(format!(
                "{label} returned invalid tx hash"
            )));
        }
        Ok(hash.to_string())
    }

    pub async fn poll_tx_receipt(
        &self,
        tx_hash: &str,
        attempts: usize,
        poll_interval: Duration,
    ) -> TxReceiptOutcome {
        for _ in 0..attempts {
            tokio::time::sleep(poll_interval).await;
            if let Ok(Some(receipt)) = self.eth_get_transaction_receipt(tx_hash).await
                && let Some(ok) = classify_tx_receipt_status(&receipt)
            {
                return if ok {
                    TxReceiptOutcome::Confirmed(receipt)
                } else {
                    TxReceiptOutcome::Reverted
                };
            }
        }
        TxReceiptOutcome::Pending
    }
}

pub fn classify_tx_receipt_status(receipt_result: &Value) -> Option<bool> {
    match receipt_result.as_object()?.get("status")?.as_str()?.trim() {
        "0x1" | "0X1" | "1" => Some(true),
        "0x0" | "0X0" | "0" => Some(false),
        _ => None,
    }
}

pub fn is_tx_hash_hex(raw: &str) -> bool {
    raw.len() == 66 && raw.starts_with("0x") && raw[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn extract_single_rpc_str<'a>(val: &'a Value, label: &str) -> Result<&'a str, EvmRpcError> {
    if let Some(err) = val.get("error")
        && !err.is_null()
    {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| err.to_string());
        return Err(EvmRpcError::RpcError(format!("{label} RPC error: {msg}")));
    }
    val.get("result")
        .and_then(Value::as_str)
        .ok_or_else(|| EvmRpcError::Decode(format!("Missing hex result for {label}.")))
}

pub fn extract_rpc_result_str<'a>(
    by_id: &'a HashMap<u64, Value>,
    id: u64,
    label: &str,
) -> Result<&'a str, EvmRpcError> {
    let entry = by_id
        .get(&id)
        .ok_or_else(|| EvmRpcError::Decode(format!("Missing JSON-RPC response for {label}.")))?;
    extract_single_rpc_str(entry, label)
}

pub fn extract_rpc_u128(
    by_id: &HashMap<u64, Value>,
    id: u64,
    label: &str,
) -> Result<u128, EvmRpcError> {
    parse_hex_u128(extract_rpc_result_str(by_id, id, label)?).map_err(EvmRpcError::Decode)
}

pub fn verify_rpc_chain_id_map(
    by_id: &HashMap<u64, Value>,
    expected: u64,
) -> Result<(), EvmRpcError> {
    let actual = parse_hex_u64(extract_rpc_result_str(by_id, 1, "eth_chainId")?)
        .map_err(EvmRpcError::Decode)?;
    if actual != expected {
        return Err(EvmRpcError::ChainMismatch { expected, actual });
    }
    Ok(())
}

// ---- Shared EVM ABI / Hex / u256 / Micro-USD Helpers ----

pub fn evm_selector(signature: &str) -> [u8; 4] {
    let h = keccak256(signature.as_bytes());
    [h[0], h[1], h[2], h[3]]
}

pub fn strip_0x(raw: &str) -> &str {
    let t = raw.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t)
}

pub fn encode_hex_0x(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

/// Validates a 32-byte `0x…` EVM transaction hash and returns `(explorer_label, canonical_https_url)`
/// for supported EVM chains so UI integrations never trust arbitrary explorer URLs.
pub fn evm_tx_explorer_url(chain_id: u64, tx_hash: &str) -> Option<(&'static str, String)> {
    let trimmed = tx_hash.trim();
    if !is_tx_hash_hex(trimmed) {
        return None;
    }
    let hex_body = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?
        .to_ascii_lowercase();
    let (label, base) = match chain_id {
        1 => ("Etherscan", "https://etherscan.io/tx/0x"),
        10 => ("Optimism Explorer", "https://optimistic.etherscan.io/tx/0x"),
        100 => ("GnosisScan", "https://gnosisscan.io/tx/0x"),
        137 => ("PolygonScan", "https://polygonscan.com/tx/0x"),
        8453 => ("BaseScan", "https://basescan.org/tx/0x"),
        84532 => ("Base Sepolia", "https://sepolia.basescan.org/tx/0x"),
        42161 => ("ArbiScan", "https://arbiscan.io/tx/0x"),
        11155111 => ("Sepolia Etherscan", "https://sepolia.etherscan.io/tx/0x"),
        4217 => ("Tempo Explorer", "https://explore.tempo.xyz/tx/0x"),
        42431 => ("Tempo Testnet", "https://explore.testnet.tempo.xyz/tx/0x"),
        _ => return None,
    };
    Some((label, format!("{base}{hex_body}")))
}

pub fn decode_hex_bytes(raw: &str) -> Result<Vec<u8>, String> {
    let t = raw.trim();
    let body = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .ok_or_else(|| "RPC result missing 0x prefix.".to_string())?;
    if !body.len().is_multiple_of(2) {
        return Err("RPC hex result has odd length.".into());
    }
    hex::decode(body).map_err(|_| "RPC result is not valid hex.".into())
}

pub fn decode_hex_fixed<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    let t = raw.trim();
    let body = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or_default();
    let mut out = [0u8; N];
    hex::decode_to_slice(body, &mut out).map_err(|_| format!("Invalid {label}."))?;
    Ok(out)
}

pub fn parse_hex_u128(raw: &str) -> Result<u128, String> {
    let clean = strip_0x(raw).trim_start_matches('0');
    if clean.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(clean, 16).map_err(|e| format!("hex u128 decode failed: {e}"))
}

pub fn parse_hex_u64(raw: &str) -> Result<u64, String> {
    let t = raw.trim();
    let body = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .ok_or_else(|| "Invalid hex u64 (missing 0x prefix).".to_string())?;
    let clean = body.trim_start_matches('0');
    if clean.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(clean, 16).map_err(|e| format!("Unparseable hex u64: {e}"))
}

pub fn checked_micro_usd_from_f64(usd: f64) -> Option<u64> {
    if !usd.is_finite() || usd < 0.0 {
        return None;
    }
    let scaled = (usd * 1_000_000.0).round();
    (scaled.is_finite() && scaled >= 0.0 && scaled <= (u64::MAX as f64)).then_some(scaled as u64)
}

pub fn u64_to_word(value: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..32].copy_from_slice(&value.to_be_bytes());
    w
}

pub fn u128_to_word(value: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..32].copy_from_slice(&value.to_be_bytes());
    w
}

pub fn addr_to_word(addr: &str, reject_zero: bool) -> Result<[u8; 32], String> {
    if !is_valid_evm_address(addr.trim()) {
        return Err("Invalid EVM address.".into());
    }
    let bytes = decode_hex_fixed::<20>(addr, "EVM address")?;
    if reject_zero && bytes == [0u8; 20] {
        return Err("zero EVM address is forbidden".into());
    }
    let mut w = [0u8; 32];
    w[12..32].copy_from_slice(&bytes);
    Ok(w)
}

pub fn word_to_u64(word: &[u8]) -> Result<u64, String> {
    if word.len() != 32 || word[..24].iter().any(|&b| b != 0) {
        return Err("ABI uint256 overflows u64.".into());
    }
    let mut tail = [0u8; 8];
    tail.copy_from_slice(&word[24..32]);
    Ok(u64::from_be_bytes(tail))
}

pub fn word_to_addr(word: &[u8]) -> Result<String, String> {
    if word.len() != 32 || word[..12].iter().any(|&b| b != 0) {
        return Err("ABI address word has non-zero padding.".into());
    }
    Ok(encode_hex_0x(&word[12..32]))
}

pub fn word_to_bool(word: &[u8]) -> Result<bool, String> {
    if word.len() < 32 {
        return Err("Expected 32-byte bool ABI word.".into());
    }
    match word_to_u64(&word[..32])? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("Invalid ABI bool word (expected 0 or 1).".into()),
    }
}

pub fn u256_be_to_decimal(word: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0];
    for &byte in word {
        let mut carry = u16::from(byte);
        for d in &mut digits {
            let v = u16::from(*d) * 256 + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    digits.iter().rev().map(|d| (b'0' + *d) as char).collect()
}

pub fn abi_encode_dynamic_bytes(bytes: &[u8]) -> Vec<u8> {
    let padded = bytes.len().div_ceil(32) * 32;
    let mut out = Vec::with_capacity(32 + padded);
    out.extend_from_slice(&u64_to_word(bytes.len() as u64));
    out.extend_from_slice(bytes);
    out.resize(32 + padded, 0);
    out
}

pub fn encode_call_words(signature: &str, words: &[[u8; 32]]) -> String {
    let mut data = Vec::with_capacity(4 + words.len() * 32);
    data.extend_from_slice(&evm_selector(signature));
    for word in words {
        data.extend_from_slice(word);
    }
    encode_hex_0x(&data)
}

pub fn encode_erc20_balance_of(owner: &str) -> Result<Vec<u8>, String> {
    Ok([
        evm_selector("balanceOf(address)").as_slice(),
        &addr_to_word(owner, false)?,
    ]
    .concat())
}

pub fn encode_erc20_allowance(owner: &str, spender: &str) -> Result<Vec<u8>, String> {
    Ok([
        evm_selector("allowance(address,address)").as_slice(),
        &addr_to_word(owner, false)?,
        &addr_to_word(spender, true)?,
    ]
    .concat())
}

pub fn encode_erc20_approve(spender: &str, amount_be32: &[u8; 32]) -> Result<Vec<u8>, String> {
    if amount_be32 == &[0xff; 32] {
        return Err("unbounded uint256::MAX ERC-20 approval is forbidden".into());
    }
    Ok([
        evm_selector("approve(address,uint256)").as_slice(),
        &addr_to_word(spender, true)?,
        amount_be32,
    ]
    .concat())
}

pub fn decode_abi_string(
    bytes: &[u8],
    offset_word: &[u8],
    max_bytes: usize,
) -> Result<String, String> {
    let offset = usize::try_from(word_to_u64(offset_word)?)
        .map_err(|_| "ABI string offset overflow.".to_string())?;
    let len_end = offset
        .checked_add(32)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "ABI string offset out of bounds.".to_string())?;
    let str_len = usize::try_from(word_to_u64(&bytes[offset..len_end])?)
        .map_err(|_| "ABI string length overflow.".to_string())?;
    if str_len > max_bytes {
        return Err(format!("ABI string exceeds {max_bytes}-byte cap."));
    }
    let str_end = len_end
        .checked_add(str_len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "ABI string body truncated.".to_string())?;
    Ok(String::from_utf8_lossy(&bytes[len_end..str_end]).into_owned())
}

// ===========================================================================
// 4. McpToolSpec, McpArgs, JsonParams & ApprovalBindingV3 Helpers
// ===========================================================================

pub type McpErr = (u16, &'static str, String);

#[derive(Debug, Clone, Copy)]
pub enum McpPropKind {
    String,
    StringLen { min: Option<u64>, max: Option<u64> },
    Bool,
    Integer { min: Option<i64>, max: Option<i64> },
    Number,
    Enum(&'static [&'static str]),
    StringArray,
    Object,
}

#[derive(Debug, Clone, Copy)]
pub struct McpProp {
    pub name: &'static str,
    pub kind: McpPropKind,
    pub description: Option<&'static str>,
}

impl McpProp {
    pub const fn str(name: &'static str, desc: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::String,
            description: Some(desc),
        }
    }
    pub const fn str_plain(name: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::String,
            description: None,
        }
    }
    pub const fn str_len(name: &'static str, min: Option<u64>, max: Option<u64>) -> Self {
        Self {
            name,
            kind: McpPropKind::StringLen { min, max },
            description: None,
        }
    }
    pub const fn bool(name: &'static str, desc: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::Bool,
            description: Some(desc),
        }
    }
    pub const fn bool_plain(name: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::Bool,
            description: None,
        }
    }
    pub const fn int(name: &'static str, desc: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::Integer {
                min: None,
                max: None,
            },
            description: Some(desc),
        }
    }
    pub const fn int_min(name: &'static str, min: i64, desc: Option<&'static str>) -> Self {
        Self {
            name,
            kind: McpPropKind::Integer {
                min: Some(min),
                max: None,
            },
            description: desc,
        }
    }
    pub const fn int_range(
        name: &'static str,
        min: i64,
        max: i64,
        desc: Option<&'static str>,
    ) -> Self {
        Self {
            name,
            kind: McpPropKind::Integer {
                min: Some(min),
                max: Some(max),
            },
            description: desc,
        }
    }
    pub const fn num(name: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::Number,
            description: None,
        }
    }
    pub const fn enum_str(
        name: &'static str,
        values: &'static [&'static str],
        desc: Option<&'static str>,
    ) -> Self {
        Self {
            name,
            kind: McpPropKind::Enum(values),
            description: desc,
        }
    }
    pub const fn str_array(name: &'static str, desc: Option<&'static str>) -> Self {
        Self {
            name,
            kind: McpPropKind::StringArray,
            description: desc,
        }
    }
    pub const fn obj(name: &'static str, desc: &'static str) -> Self {
        Self {
            name,
            kind: McpPropKind::Object,
            description: Some(desc),
        }
    }

    pub fn to_schema(&self) -> Value {
        let mut obj = Map::new();
        let ty = match self.kind {
            McpPropKind::String | McpPropKind::StringLen { .. } | McpPropKind::Enum(_) => "string",
            McpPropKind::Bool => "boolean",
            McpPropKind::Integer { .. } => "integer",
            McpPropKind::Number => "number",
            McpPropKind::StringArray => "array",
            McpPropKind::Object => "object",
        };
        obj.insert("type".into(), json!(ty));
        match self.kind {
            McpPropKind::StringLen { min, max } => {
                if let Some(m) = min {
                    obj.insert("minLength".into(), json!(m));
                }
                if let Some(m) = max {
                    obj.insert("maxLength".into(), json!(m));
                }
            }
            McpPropKind::Integer { min, max } => {
                if let Some(m) = min {
                    obj.insert("minimum".into(), json!(m));
                }
                if let Some(m) = max {
                    obj.insert("maximum".into(), json!(m));
                }
            }
            McpPropKind::Enum(vals) => {
                obj.insert("enum".into(), json!(vals));
            }
            McpPropKind::StringArray => {
                obj.insert("items".into(), json!({ "type": "string" }));
            }
            _ => {}
        }
        if let Some(d) = self.description {
            obj.insert("description".into(), json!(d));
        }
        Value::Object(obj)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct McpToolSpec<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub props: &'a [McpProp],
    pub required: &'a [&'a str],
    pub strict_additional: bool,
}

impl<'a> McpToolSpec<'a> {
    pub(crate) const fn no_args(name: &'a str, description: &'a str) -> Self {
        Self::strict(name, description, &[], &[])
    }

    pub const fn strict(
        name: &'a str,
        description: &'a str,
        props: &'a [McpProp],
        required: &'a [&'a str],
    ) -> Self {
        Self {
            name,
            description,
            props,
            required,
            strict_additional: true,
        }
    }
    pub const fn open(
        name: &'a str,
        description: &'a str,
        props: &'a [McpProp],
        required: &'a [&'a str],
    ) -> Self {
        Self {
            name,
            description,
            props,
            required,
            strict_additional: false,
        }
    }
    pub fn to_value(&self) -> Value {
        let props: Map<String, Value> = self
            .props
            .iter()
            .map(|p| (p.name.into(), p.to_schema()))
            .collect();
        crate::app_platform::mcp_tool_def(
            self.name,
            self.description,
            Value::Object(props),
            self.required,
            self.strict_additional,
        )
    }
}

pub fn build_mcp_tools(specs: &[McpToolSpec<'_>]) -> Vec<Value> {
    specs.iter().map(McpToolSpec::to_value).collect()
}

#[derive(Debug, Clone, Copy)]
pub struct McpArgs<'a>(pub &'a Value);

impl<'a> McpArgs<'a> {
    pub fn opt_str(&self, key: &str) -> Option<&'a str> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    pub fn opt_str_raw(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).and_then(Value::as_str)
    }
    pub fn str_or(&self, key: &str, default: &'a str) -> &'a str {
        self.opt_str(key).unwrap_or(default)
    }
    pub fn req_str(&self, key: &str) -> Result<&'a str, McpErr> {
        self.opt_str(key)
            .ok_or_else(|| (400, "invalid_params", format!("Field '{key}' is required.")))
    }
    pub fn req_u64(&self, key: &str) -> Result<u64, McpErr> {
        self.opt_u64(key)
            .ok_or_else(|| (400, "invalid_params", format!("Field '{key}' is required.")))
    }
    pub fn req_uuid(&self, key: &str) -> Result<Uuid, McpErr> {
        Uuid::parse_str(self.req_str(key)?).map_err(|_| {
            (
                400,
                "invalid_params",
                format!("Field '{key}' must be a valid UUID."),
            )
        })
    }
    pub fn opt_uuid(&self, key: &str) -> Option<Uuid> {
        self.opt_str(key).and_then(|s| Uuid::parse_str(s).ok())
    }
    pub fn opt_bool(&self, key: &str) -> Option<bool> {
        self.0.get(key).and_then(Value::as_bool)
    }
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        self.opt_bool(key).unwrap_or(default)
    }
    pub fn opt_u64(&self, key: &str) -> Option<u64> {
        self.0.get(key).and_then(Value::as_u64)
    }
    pub fn clamped_usize(&self, key: &str, default: u64, min: u64, max: u64) -> usize {
        self.opt_u64(key).unwrap_or(default).clamp(min, max) as usize
    }
    pub fn opt_f64_pos(&self, key: &str) -> Option<f64> {
        self.0
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
    }
    pub fn str_vec(&self, key: &str) -> Vec<String> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn deserialize<T: DeserializeOwned>(&self, label: &str) -> Result<T, McpErr> {
        serde_json::from_value(self.0.clone())
            .map_err(|e| (400, "invalid_params", format!("Invalid {label}: {e}")))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct JsonParams<'a>(pub &'a Value);

impl<'a> JsonParams<'a> {
    pub fn opt_str(&self, key: &str) -> Option<&'a str> {
        McpArgs(self.0).opt_str(key)
    }
    pub fn opt_str_raw(&self, key: &str) -> Option<&'a str> {
        McpArgs(self.0).opt_str_raw(key)
    }
    pub fn req_str<E>(&self, key: &str, mk_err: impl FnOnce(String) -> E) -> Result<&'a str, E> {
        self.opt_str(key)
            .ok_or_else(|| mk_err(format!("{key} is required")))
    }
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        McpArgs(self.0).bool_or(key, default)
    }
    pub fn opt_u64(&self, key: &str) -> Option<u64> {
        McpArgs(self.0).opt_u64(key)
    }
    pub fn str_vec(&self, key: &str) -> Vec<String> {
        McpArgs(self.0).str_vec(key)
    }
    pub fn opt_from_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.0
            .get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }
}

pub fn mcp_to_json<T: Serialize>(value: T) -> Result<Value, McpErr> {
    serde_json::to_value(value).map_err(|e| (500, "serialize_error", e.to_string()))
}

pub fn mcp_reject_remote(ctx: &DomainMcpCallContext, msg: impl Into<String>) -> Result<(), McpErr> {
    if ctx.is_remote {
        return Err((403, "remote_mcp_tool_forbidden", msg.into()));
    }
    Ok(())
}

pub fn mcp_resolve_tor_proxy(ctx: &DomainMcpCallContext) -> Option<String> {
    ctx.tor_socks_unix_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            ctx.tor_socks_port
                .map(|p| format!("socks5h://127.0.0.1:{p}"))
        })
}

pub fn mcp_has_tor(ctx: &DomainMcpCallContext) -> bool {
    ctx.tor_socks_port.is_some()
        || ctx
            .tor_socks_unix_path
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

pub fn mcp_caller_label(ctx: &DomainMcpCallContext) -> &str {
    ctx.caller_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Connected Agent")
}

pub fn current_policy_epoch_and_hash(
    data_dir: &Path,
    profile: SecurityProfile,
    offline: bool,
    now: DateTime<Utc>,
) -> (u64, String) {
    if let Ok(Some(snap)) = PolicyEpochStore::open(data_dir).current(now) {
        return (snap.policy_epoch, snap.posture_hash);
    }
    (1, compute_posture_hash(profile, offline, 1))
}

pub struct ApprovalBindingDraft<'a> {
    pub approval_id: Uuid,
    pub operation_kind: &'a str,
    pub stage: ApprovalStage,
    pub destination: &'a str,
    pub artifact_or_args_sha256: &'a str,
    pub max_cost_micro_usd: u64,
    pub currency: &'a str,
    pub expires_at: DateTime<Utc>,
    pub policy_epoch: u64,
    pub posture_hash: &'a str,
}

pub fn mint_pending_approval_binding(draft: ApprovalBindingDraft<'_>) -> ApprovalBindingV3 {
    ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: draft.approval_id,
        operation_kind: draft.operation_kind.into(),
        stage: draft.stage,
        destination: draft.destination.into(),
        artifact_or_args_sha256: draft.artifact_or_args_sha256.into(),
        max_cost_micro_usd: draft.max_cost_micro_usd,
        currency: draft.currency.into(),
        expires_at_rfc3339: draft.expires_at.to_rfc3339(),
        policy_epoch: draft.policy_epoch,
        posture_hash: draft.posture_hash.into(),
        challenge_nonce: Uuid::new_v4().simple().to_string(),
        approving_principal_id: Uuid::nil(),
        approving_device_id: "pending-owner-approval".into(),
    }
}

pub fn guard_mcp_text(
    text: &str,
    ctx: &DomainMcpCallContext,
    fallback_msg: &str,
) -> Result<(), McpErr> {
    let verdict = guard_untrusted_text(
        text,
        DEFAULT_GUARD_MAX_BYTES,
        &ctx.private_terms,
        &ctx.private_corpus,
    );
    if !verdict.allowed {
        let msg = verdict
            .findings
            .first()
            .cloned()
            .unwrap_or_else(|| fallback_msg.into());
        return Err((400, "disclosure_guard_blocked", msg));
    }
    Ok(())
}

pub fn action_graph_node(
    status: &str,
    blocked_by: &[&str],
    owner_step: Option<&str>,
    agent_next_action: Option<&str>,
) -> Value {
    json!({ "status": status, "blockedBy": blocked_by, "ownerStep": owner_step, "agentNextAction": agent_next_action })
}

pub fn blocked_action_graph_node(code: &str, owner_step: &str) -> Value {
    action_graph_node("blocked", &[code], Some(owner_step), None)
}
