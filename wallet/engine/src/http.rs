//! Hardened HTTP/TLS client construction for `cloak-wallet`.
//!
//! Every outbound HTTPS client built here:
//! - Disables TLS session resumption (`rustls::client::Resumption::disabled()`) so
//!   TLS session tickets cannot link separate operations across Tor circuits.
//! - Disables `Referer` headers and automatic HTTP redirects.
//! - Disables idle connection pooling across operations (`pool_max_idle_per_host(0)`).
//! - Tags `HTTPS_PROXY` with a fresh `Proxy-Authorization` credential scoped to the
//!   operation (`rpc`, `quote`, `broadcast`, `artifacts`, `poi`), which
//!   `ShieldedWalletTunnel` maps to isolated Tor `IsolateSOCKSAuth` circuits.

use std::time::Duration;

use alloy::transports::http::reqwest::{Client, NoProxy, Proxy, redirect};
use rand::RngExt;
use rustls::{ClientConfig, client::Resumption};
use rustls_platform_verifier::ConfigVerifierExt;

use crate::protocol::Failure;

/// Builds a hardened `reqwest::Client` isolated to `scope`.
pub fn build_client(scope: &str, timeout: Duration) -> Result<Client, Failure> {
    let mut tls =
        ClientConfig::with_platform_verifier().map_err(|_| Failure::internal("tls verifier"))?;
    // Disable TLS session resumption completely to prevent cross-circuit ticket linkage.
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
        let nonce: u64 = rand::rng().random();
        let tag = format!("{scope}-{nonce:016x}");
        let mut proxy = Proxy::all(proxy_url.trim())
            .map_err(|_| Failure::internal("https proxy"))?
            .basic_auth(&tag, "x");
        if let Ok(bypass) = std::env::var("CLOAK_WALLET_NO_PROXY")
            && !bypass.trim().is_empty()
            && let Some(no_proxy) = NoProxy::from_string(bypass.trim())
        {
            proxy = proxy.no_proxy(Some(no_proxy));
        }
        builder = builder.proxy(proxy);
    }

    builder
        .build()
        .map_err(|_| Failure::internal("http client"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_hardened_tls_client_without_resumption() {
        let client = build_client("test", Duration::from_secs(10));
        assert!(client.is_ok());
    }
}
