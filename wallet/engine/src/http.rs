//! Hardened HTTP/TLS client construction for `cloak-wallet`.
//!
//! Security guarantees:
//! - Strictly offline TLS verification (`webpki-root-certs` + offline OS roots) so macOS `trustd`
//!   never leaks OCSP/CRL/AIA lookups outside Tor.
//! - TLS session resumption disabled (`Resumption::disabled()`) to prevent cross-circuit ticket linkage.
//! - Rejects unusable `HTTPS_PROXY` URLs that `http::Uri` cannot parse (preventing `reqwest`'s silent
//!   direct-clearnet fallback), disables `Referer`, redirects, and idle connection pooling, and attaches
//!   a fresh per-operation `Proxy-Authorization` credential for Tor `IsolateSOCKSAuth`.

use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use alloy::transports::http::reqwest::{Client, NoProxy, Proxy, Url, redirect};
use rand::RngExt;
use rustls::{ClientConfig, RootCertStore, client::Resumption};
use serde::{Serialize, de::DeserializeOwned};

use crate::protocol::{Code, Failure};

static OFFLINE_TLS_ROOTS: LazyLock<Arc<RootCertStore>> = LazyLock::new(|| {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    let _ = roots.add_parsable_certificates(native.certs);
    Arc::new(roots)
});

/// `reqwest` silently ignores a proxy URL that `http::Uri` cannot parse (e.g. non-ASCII host)
/// and falls back to a direct clearnet connection. Validate strictly before building a client.
pub fn proxy_url_is_usable(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Ok(url) = Url::parse(trimmed) else { return false };
    matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
        && url.host_str().is_some_and(|h| !h.is_empty())
        && trimmed.parse::<http::Uri>().is_ok()
}

pub fn has_active_proxy() -> bool { std::env::var("HTTPS_PROXY").ok().is_some_and(|v| proxy_url_is_usable(&v)) }

/// Builds a hardened `reqwest::Client` isolated to `scope`.
pub fn build_client(scope: &str, timeout: Duration) -> Result<Client, Failure> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    let mut tls = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .map_err(|_| Failure::internal("tls versions"))?
        .with_root_certificates(Arc::clone(&OFFLINE_TLS_ROOTS))
        .with_no_client_auth();
    tls.resumption = Resumption::disabled();

    let mut builder = Client::builder()
        .tls_backend_preconfigured(tls)
        .referer(false)
        .redirect(redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .timeout(timeout);

    if let Ok(proxy_url) = std::env::var("HTTPS_PROXY")
        && !proxy_url.trim().is_empty()
    {
        let trimmed = proxy_url.trim();
        if !proxy_url_is_usable(trimmed) {
            return Err(Failure::rejected(
                "Configured proxy URL cannot be parsed safely; refusing clearnet fallback.",
                "http proxy_unusable",
            ));
        }
        let nonce: u64 = rand::rng().random();
        let tag = format!("{scope}-{nonce:016x}");
        let mut proxy = Proxy::all(trimmed)
            .map_err(|_| Failure::rejected("Invalid HTTPS_PROXY URL.", "http proxy_unusable"))?
            .basic_auth(&tag, "x");
        if let Ok(bypass) = std::env::var("CLOAK_WALLET_NO_PROXY")
            && !bypass.trim().is_empty()
            && let Some(no_proxy) = NoProxy::from_string(bypass.trim())
        {
            proxy = proxy.no_proxy(Some(no_proxy));
        }
        builder = builder.proxy(proxy);
    }

    builder.build().map_err(|_| Failure::internal("http client"))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn post_json<Req: Serialize + ?Sized, Res: DeserializeOwned>(
    scope: &str,
    timeout: Duration,
    url: &str,
    body: &Req,
    net_msg: Option<&str>,
    net_place: &'static str,
    rej_msg: &str,
    rej_place: &'static str,
    dec_place: &'static str,
) -> Result<Res, Failure> {
    let resp = build_client(scope, timeout)?
        .post(url)
        .json(body)
        .send()
        .await
        .map_err(|_| match net_msg {
            Some(msg) => Failure::new(Code::Network, msg, net_place),
            None => Failure::network(net_place),
        })?;
    if !resp.status().is_success() {
        return Err(Failure::rejected(rej_msg, rej_place));
    }
    resp.json::<Res>().await.map_err(|_| Failure::network(dec_place))
}

pub(crate) async fn post_json_ok<Req: Serialize + ?Sized>(
    scope: &str,
    timeout: Duration,
    url: &str,
    body: &Req,
    net_place: &'static str,
    rej_msg: &str,
    rej_place: &'static str,
) -> Result<(), Failure> {
    let resp = build_client(scope, timeout)?
        .post(url)
        .json(body)
        .send()
        .await
        .map_err(|_| Failure::network(net_place))?;
    if !resp.status().is_success() {
        return Err(Failure::rejected(rej_msg, rej_place));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn get_json<Res: DeserializeOwned>(
    scope: &str,
    timeout: Duration,
    url: &str,
    net_msg: &str,
    net_place: &'static str,
    rej_msg: &str,
    rej_place: &'static str,
    dec_place: &'static str,
) -> Result<Res, Failure> {
    let resp = build_client(scope, timeout)?
        .get(url)
        .send()
        .await
        .map_err(|_| Failure::new(Code::Network, net_msg, net_place))?;
    if !resp.status().is_success() {
        return Err(Failure::rejected(rej_msg, rej_place));
    }
    resp.json::<Res>().await.map_err(|_| Failure::network(dec_place))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_tls_roots_load_and_unusable_proxy_urls_fail_closed() {
        assert!(!OFFLINE_TLS_ROOTS.is_empty());
        assert!(build_client("test", Duration::from_secs(10)).is_ok());
        assert!(proxy_url_is_usable("http://127.0.0.1:9050"));
        assert!(proxy_url_is_usable("socks5h://xn--bcher-kva.example:1080"));
        assert!(!proxy_url_is_usable("socks5h://bücher.example:1080"));
        assert!(!proxy_url_is_usable("http://a{b}:8080"));
        assert!(!proxy_url_is_usable("ftp://127.0.0.1:8080"));
    }
}
