//! Shared bounded HTTP, `Retry-After` parsing, and race-free per-request
//! cancellation primitives for Cloak Work providers (`regents_work`, `yukon`).

use chrono::Utc;
use reqwest::header::HeaderMap;
use std::{
    collections::HashMap,
    sync::{Mutex, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// Use the same offline trust anchors and HTTP/1.1 as our previous client.
/// Clients own their TLS sessions. Redirects require an explicit caller policy.
pub fn http_client_builder() -> reqwest::ClientBuilder {
    use std::sync::{Arc, LazyLock};
    use rustls::crypto::CryptoProvider;

    static ROOTS: LazyLock<Arc<rustls::RootCertStore>> = LazyLock::new(|| {
        Arc::new(webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect())
    });
    let provider = CryptoProvider::get_default().cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .expect("Cloak TLS provider must support a Rustls protocol version")
        .with_root_certificates(Arc::clone(&ROOTS))
        .with_no_client_auth();
    tls.alpn_protocols.push(b"http/1.1".to_vec());
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
}

const MAX_TOMBSTONES: usize = 64;
const TOMBSTONE_TTL: Duration = Duration::from_secs(30);
pub const MAX_RETRY_AFTER_SECS: u64 = 3600;

enum CancelSlot { Active(u64, oneshot::Sender<()>), Tombstone(Instant) }

pub(crate) struct InFlightRegistry {
    slots: Mutex<HashMap<String, CancelSlot>>,
    next_token: AtomicU64,
}

pub(crate) struct CancelGuard<'a> { registry: &'a InFlightRegistry, key: String, token: u64 }

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        let mut g = self.registry.slots.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.get(&self.key), Some(CancelSlot::Active(t, _)) if *t == self.token) {
            g.remove(&self.key);
        }
    }
}

impl InFlightRegistry {
    pub(crate) fn new() -> Self { Self { slots: Mutex::new(HashMap::new()), next_token: AtomicU64::new(1) } }

    pub(crate) fn valid_key(id: &str) -> Option<&str> {
        let k = id.trim();
        (!k.is_empty() && k.len() <= 128).then_some(k)
    }

    fn prune(g: &mut HashMap<String, CancelSlot>, now: Instant) {
        g.retain(|_, v| !matches!(v, CancelSlot::Tombstone(ts) if now.saturating_duration_since(*ts) > TOMBSTONE_TTL));
    }

    pub(crate) fn cancel(&self, id: &str) {
        let Some(key) = Self::valid_key(id) else { return };
        let mut g = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(CancelSlot::Active(_, tx)) = g.remove(key) {
            let _ = tx.send(());
            return;
        }
        let now = Instant::now();
        Self::prune(&mut g, now);
        let (mut count, mut oldest): (usize, Option<(String, Instant)>) = (0, None);
        for (k, v) in g.iter() {
            if let CancelSlot::Tombstone(ts) = v {
                count += 1;
                if oldest.as_ref().is_none_or(|(_, old)| ts < old) { oldest = Some((k.clone(), *ts)) }
            }
        }
        if count >= MAX_TOMBSTONES
            && let Some((k, _)) = oldest
        {
            g.remove(&k);
        }
        g.insert(key.to_owned(), CancelSlot::Tombstone(now));
    }

    pub(crate) fn register(
        &self, request_id: Option<&str>, canceled_msg: &'static str, in_progress_msg: &'static str,
    ) -> Result<(oneshot::Receiver<()>, CancelGuard<'_>), &'static str> {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        let key = request_id.and_then(Self::valid_key).map(ToOwned::to_owned).unwrap_or_else(|| format!("anon-{token}"));
        let mut g = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune(&mut g, Instant::now());
        match g.get(&key) {
            Some(CancelSlot::Tombstone(_)) => {
                g.remove(&key);
                return Err(canceled_msg);
            }
            Some(CancelSlot::Active(_, _)) => return Err(in_progress_msg),
            None => {}
        }
        let (tx, rx) = oneshot::channel();
        g.insert(key.clone(), CancelSlot::Active(token, tx));
        Ok((rx, CancelGuard { registry: self, key, token }))
    }
}

/// Parses HTTP `Retry-After` (integer seconds or GMT RFC-2822 date) clamped to `1..=3600`s.
pub fn parse_retry_after_seconds(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return None }
    let parsed = trimmed.parse::<u64>().ok().or_else(|| {
        let delta = chrono::DateTime::parse_from_rfc2822(trimmed).ok()?.signed_duration_since(Utc::now()).num_seconds();
        (delta > 0).then_some(delta as u64)
    })?;
    Some(parsed.clamp(1, MAX_RETRY_AFTER_SECS))
}

pub(crate) fn retry_after_seconds(headers: &HeaderMap) -> Option<u64> {
    headers.get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(parse_retry_after_seconds)
}

pub(crate) fn rate_limit_message(headers: &HeaderMap, suffix: &str) -> String {
    match retry_after_seconds(headers) {
        Some(s) if s >= 60 && s % 60 == 0 => format!("Too many requests. Wait {} {} before {suffix}.", s / 60, if s == 60 { "minute" } else { "minutes" }),
        Some(s) => format!("Too many requests. Wait {s} {} before {suffix}.", if s == 1 { "second" } else { "seconds" }),
        None => format!("Too many requests. Wait before {suffix}."),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoundedReadError { Oversized, Transport }

pub(crate) async fn read_bounded_bytes(response: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>, BoundedReadError> {
    if response.content_length().is_some_and(|n| n > limit as u64) { return Err(BoundedReadError::Oversized) }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BoundedReadError::Transport)? {
        if bytes.len().saturating_add(chunk.len()) > limit { return Err(BoundedReadError::Oversized) }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Builds a loopback-only HTTP client that bypasses system proxies and refuses all HTTP redirects.
pub fn build_strict_loopback_client(
    connect_timeout: Option<Duration>,
    timeout: Duration,
) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = http_client_builder()
        .no_proxy()
        .timeout(timeout);
    if let Some(ct) = connect_timeout {
        builder = builder.connect_timeout(ct);
    }
    builder.build()
}

/// Builds a clearnet download/metadata HTTP client that bypasses system proxies and
/// refuses any HTTP redirect targeting a non-HTTPS scheme (blocking HTTPS->HTTP downgrades).
pub fn build_https_download_client(
    connect_timeout: Duration,
    timeout: Option<Duration>,
    user_agent: Option<&str>,
    pool_max_idle_per_host: Option<usize>,
) -> Result<reqwest::Client, reqwest::Error> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() == "https" {
            attempt.follow()
        } else {
            attempt.error("refused non-HTTPS redirect")
        }
    });
    let mut builder = http_client_builder()
        .no_proxy()
        .redirect(policy)
        .connect_timeout(connect_timeout);
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    if let Some(max_idle) = pool_max_idle_per_host {
        builder = builder.pool_max_idle_per_host(max_idle);
    }
    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};
    use axum::{
        Router,
        http::{StatusCode, header::LOCATION},
        routing::{get, post},
    };

    #[tokio::test]
    async fn strict_loopback_client_refuses_307_and_308_redirects_and_disclosure_review_blocks() {
        let followed_hits = Arc::new(AtomicUsize::new(0));
        let hits_post = Arc::clone(&followed_hits);
        let hits_get = Arc::clone(&followed_hits);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let target_url = format!("http://{addr}/followed");
        let loc_307 = target_url.clone();
        let loc_308 = target_url.clone();
        let loc_disc = target_url.clone();

        let app = Router::new()
            .route(
                "/r307",
                post(move || {
                    let loc = loc_307.clone();
                    async move { (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/r308",
                post(move || {
                    let loc = loc_308.clone();
                    async move { (StatusCode::PERMANENT_REDIRECT, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/v1/chat/completions",
                post(move || {
                    let loc = loc_disc.clone();
                    async move { (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/followed",
                post(move || {
                    let hits = Arc::clone(&hits_post);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                })
                .get(move || {
                    let hits = Arc::clone(&hits_get);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = build_strict_loopback_client(Some(Duration::from_millis(500)), Duration::from_secs(5)).unwrap();
        let r307 = client.post(format!("http://{addr}/r307")).send().await.unwrap();
        assert_eq!(r307.status().as_u16(), 307);
        let r308 = client.post(format!("http://{addr}/r308")).send().await.unwrap();
        assert_eq!(r308.status().as_u16(), 308);

        let disc_err = crate::run_local_disclosure_review(
            &format!("http://{addr}"),
            "local-model",
            "Draft text to audit",
            "No secrets",
        )
        .await
        .unwrap_err();
        assert!(disc_err.to_string().contains("307"), "expected HTTP 307 refusal, got: {disc_err}");
        assert_eq!(followed_hits.load(Ordering::SeqCst), 0, "loopback redirect MUST NOT be followed");
        server.abort();
    }

    #[tokio::test]
    async fn https_download_client_refuses_downgrade_redirect_to_http() {
        let followed_hits = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&followed_hits);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let downgrade_target = format!("http://{addr}/downgraded");

        let app = Router::new()
            .route(
                "/download",
                get(move || {
                    let loc = downgrade_target.clone();
                    async move { (StatusCode::FOUND, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/downgraded",
                get(move || {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = build_https_download_client(
            Duration::from_secs(2),
            Some(Duration::from_secs(5)),
            Some("cloak-test"),
            Some(1),
        )
        .unwrap();
        let res = client.get(format!("http://{addr}/download")).send().await;
        assert!(res.is_err(), "expected non-HTTPS redirect to be refused");
        assert_eq!(followed_hits.load(Ordering::SeqCst), 0, "downgraded HTTP redirect MUST NOT be followed");
        server.abort();
    }
}
