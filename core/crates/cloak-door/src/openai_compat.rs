//! Shared origin-pinned, redirect-free OpenAI-compatible HTTP/SSE transport powering
//! Prime Inference, OpenRouter, Engy, DeepInfra, AkashML, and standard Chutes HTTPS.

use std::{collections::BTreeMap, sync::Arc, time::Duration};
use axum::http::StatusCode;
use cloak_core::{ProviderRegistry, RedactionMap};
use reqwest::{Client, redirect};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use crate::{chat_stream::{StreamedReply, read_chat_stream}, error::DoorFailure, provider_stream::{IncrementalSseTranslator, StreamEvent, failure_to_stream_event}, sender::{SenderSidecarClient, VeniceAnswer, VeniceStop, VeniceStopKind}};

/// Split-turn dispatch outcome distinguishing definitely unsent (`sent_to_upstream == false`) from potentially billed (`true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchOutcome { pub sent_to_upstream: bool, pub failure: DoorFailure }
impl DispatchOutcome { pub fn new(sent_to_upstream: bool, failure: DoorFailure) -> Self { Self { sent_to_upstream, failure } } }
impl From<DispatchOutcome> for DoorFailure { fn from(o: DispatchOutcome) -> Self { o.failure } }

pub trait OpenAiCompatHooks: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn base_url(&self) -> String;
    fn extra_headers(&self) -> BTreeMap<String, String> { BTreeMap::new() }
    fn prepare_chat_body(&self, _body: &mut Value) -> Result<(), DoorFailure> { Ok(()) }
    fn normalize_models(&self, raw: Vec<u8>) -> Result<Vec<u8>, DoorFailure> { Ok(raw) }
    fn inspect_completion(&self, _status: u16, _headers: &BTreeMap<String, String>, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> { Ok(body) }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure { default_http_error(self.provider_id(), status, body) }
}

pub fn default_http_error(provider: &str, status: u16, body: &[u8]) -> DoorFailure {
    let detail = serde_json::from_slice::<Value>(body).ok()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(240).collect());
    let (st, code, msg) = match status {
        401 | 403 => (StatusCode::UNAUTHORIZED, "provider_unauthorized", format!("{provider} rejected your API key.")),
        402 => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds", format!("{provider} account has insufficient balance.")),
        404 => (StatusCode::NOT_FOUND, "model_not_found", format!("{provider} does not serve the requested model.")),
        429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", format!("{provider} rate limit exceeded.")),
        503 => (StatusCode::SERVICE_UNAVAILABLE, "provider_unavailable", format!("{provider} has no eligible worker or is unavailable.")),
        500..=599 => (StatusCode::BAD_GATEWAY, "provider_upstream_error", format!("{provider} returned HTTP {status}.")),
        _ => (StatusCode::BAD_GATEWAY, "provider_request_failed", format!("{provider} returned HTTP {status}.")),
    };
    DoorFailure::new(st, code, if detail.trim().is_empty() { msg } else { format!("{msg} {detail}") })
}

pub fn build_pinned_direct_client(timeout: Duration) -> Result<Client, DoorFailure> {
    Client::builder().no_proxy().referer(false).redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20)).timeout(timeout).build()
        .map_err(|e| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "http_client_init_failed", e.to_string()))
}

pub enum CompatTransport {
    Direct { client: Client, allow_test_loopback: bool },
    Sender { sender: Arc<SenderSidecarClient>, identity: String, via_tor: bool },
}
impl CompatTransport {
    pub fn direct() -> Result<Self, DoorFailure> { Ok(Self::Direct { client: build_pinned_direct_client(Duration::from_secs(180))?, allow_test_loopback: false }) }
    #[cfg(test)] pub fn direct_for_tests() -> Self { Self::Direct { client: build_pinned_direct_client(Duration::from_secs(15)).unwrap(), allow_test_loopback: true } }
    pub fn via_sender(sender: Arc<SenderSidecarClient>, identity: impl Into<String>, via_tor: bool) -> Self { Self::Sender { sender, identity: identity.into(), via_tor } }
}

pub struct OpenAiCompatAdapter<H: OpenAiCompatHooks> { pub hooks: H, pub transport: CompatTransport }
impl<H: OpenAiCompatHooks> OpenAiCompatAdapter<H> {
    pub fn new(hooks: H, transport: CompatTransport) -> Self { Self { hooks, transport } }
    fn validate_url(&self, url: &str) -> Result<(), DispatchOutcome> {
        if let CompatTransport::Direct { allow_test_loopback: true, .. } = &self.transport
            && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")) { return Ok(()); }
        ProviderRegistry::bundled().validate_url(self.hooks.provider_id(), url).map(|_| ())
            .map_err(|e| DispatchOutcome::new(false, DoorFailure::new(StatusCode::FORBIDDEN, "disallowed_provider_origin", e.to_string())))
    }
    fn build_headers(&self, api_key: Option<&str>, accept: &str) -> BTreeMap<String, String> {
        let mut h = self.hooks.extra_headers();
        if let Some(k) = api_key.filter(|s| !s.trim().is_empty()) { h.insert("authorization".into(), format!("Bearer {}", k.trim())); }
        h.insert("content-type".into(), "application/json".into());
        h.insert("accept".into(), accept.into());
        h
    }
    fn prepare_encoded(&self, raw: &[u8], stream: bool) -> Result<Vec<u8>, DispatchOutcome> {
        let mut body: Value = serde_json::from_slice(raw).map_err(|e| DispatchOutcome::new(false, DoorFailure::invalid(format!("invalid JSON body: {e}"))))?;
        body["stream"] = Value::Bool(stream);
        if stream { body["stream_options"] = json!({ "include_usage": true }); }
        self.hooks.prepare_chat_body(&mut body).map_err(|f| DispatchOutcome::new(false, f))?;
        serde_json::to_vec(&body).map_err(|e| DispatchOutcome::new(false, DoorFailure::invalid(e.to_string())))
    }
    fn check_status(&self, status: u16, body: &[u8]) -> Result<(), DispatchOutcome> {
        if (300..400).contains(&status) { return Err(DispatchOutcome::new(false, DoorFailure::new(StatusCode::BAD_GATEWAY, "redirect_refused", "Provider HTTP redirect refused (origin-pinned transport)."))); }
        if !(200..300).contains(&status) {
            let sent = !matches!(status, 400..=404 | 429 | 503);
            return Err(DispatchOutcome::new(sent, self.hooks.map_http_error(status, body)));
        }
        Ok(())
    }
    pub async fn discover_models(&self, api_key: Option<&str>) -> Result<Vec<u8>, DispatchOutcome> {
        let url = format!("{}/models", self.hooks.base_url().trim_end_matches('/'));
        self.validate_url(&url)?;
        let (st, _, body) = self.execute_whole("GET", &url, self.build_headers(api_key, "application/json"), None).await?;
        self.check_status(st, &body)?;
        self.hooks.normalize_models(body).map_err(|f| DispatchOutcome::new(true, f))
    }
    pub async fn complete_once(&self, api_key: &str, raw_openai_body: &[u8]) -> Result<Vec<u8>, DispatchOutcome> {
        let url = format!("{}/chat/completions", self.hooks.base_url().trim_end_matches('/'));
        self.validate_url(&url)?;
        let encoded = self.prepare_encoded(raw_openai_body, false)?;
        let (st, rh, body) = self.execute_whole("POST", &url, self.build_headers(Some(api_key), "application/json"), Some(&encoded)).await?;
        self.check_status(st, &body)?;
        self.hooks.inspect_completion(st, &rh, body).map_err(|f| DispatchOutcome::new(true, f))
    }
    pub async fn stream_completion(
        &self, api_key: &str, raw_openai_body: &[u8], expected_model: Option<String>,
        redaction_map: Option<RedactionMap>, tx: mpsc::Sender<StreamEvent>,
    ) -> Result<(), DispatchOutcome> {
        let url = format!("{}/chat/completions", self.hooks.base_url().trim_end_matches('/'));
        if let Err(err) = self.validate_url(&url) {
            let _ = tx.send(failure_to_stream_event(&err.failure)).await;
            return Err(err);
        }
        let encoded = match self.prepare_encoded(raw_openai_body, true) {
            Ok(b) => b,
            Err(err) => {
                let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                return Err(err);
            }
        };
        let headers = self.build_headers(Some(api_key), "text/event-stream");
        let host = reqwest::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let mut tr = IncrementalSseTranslator::new(host, expected_model, redaction_map);
        match &self.transport {
            CompatTransport::Direct { client, .. } => {
                let mut req = client.post(&url).body(encoded);
                for (k, v) in headers { req = req.header(k, v); }
                let mut resp = match req.send().await {
                    Ok(r) => r,
                    Err(e) => {
                        let err = DispatchOutcome::new(!e.is_connect(), DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "provider_unreachable", e.to_string()));
                        let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                        return Err(err);
                    }
                };
                let st = resp.status().as_u16();
                if !(200..300).contains(&st) {
                    let b = resp.bytes().await.unwrap_or_default();
                    let err = self.check_status(st, &b).unwrap_err();
                    let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                    return Err(err);
                }
                loop {
                    match resp.chunk().await {
                        Ok(Some(c)) => {
                            for ev in tr.push_bytes(&c) { if tx.send(ev).await.is_err() { return Ok(()); } }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            let err = DispatchOutcome::new(true, DoorFailure::new(StatusCode::BAD_GATEWAY, "provider_stream_failed", e.to_string()));
                            if !tr.is_finished() {
                                let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                            }
                            return Err(err);
                        }
                    }
                }
            }
            CompatTransport::Sender { sender, identity, via_tor } => {
                let mut ans: VeniceAnswer = match sender.provider_stream(self.hooks.provider_id(), identity, "POST", &url, headers, Some(&encoded)).await {
                    Ok(a) => a,
                    Err(s) => {
                        let err = map_sidecar_stop(s, *via_tor);
                        let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                        return Err(err);
                    }
                };
                let st = ans.status;
                if !(200..300).contains(&st) {
                    let b = match ans.whole().await {
                        Ok(b) => b,
                        Err(s) => {
                            let err = map_sidecar_stop(s, *via_tor);
                            let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                            return Err(err);
                        }
                    };
                    let err = self.check_status(st, &b).unwrap_err();
                    let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                    return Err(err);
                }
                loop {
                    match ans.piece().await {
                        Ok(Some(p)) => {
                            for ev in tr.push_bytes(&p) { if tx.send(ev).await.is_err() { return Ok(()); } }
                        }
                        Ok(None) => break,
                        Err(s) => {
                            let err = map_sidecar_stop(s, *via_tor);
                            if !tr.is_finished() {
                                let _ = tx.send(failure_to_stream_event(&err.failure)).await;
                            }
                            return Err(err);
                        }
                    }
                }
            }
        }
        if !tr.is_finished() {
            for ev in tr.finish_eof() {
                if tx.send(ev).await.is_err() { break; }
            }
            return Err(DispatchOutcome::new(true, DoorFailure::new(StatusCode::BAD_GATEWAY, "stream_unfinished", crate::chat_stream::ChatStreamError::Unfinished.to_string())));
        }
        Ok(())
    }
    pub async fn stream_text_reply(&self, api_key: &str, raw_openai_body: &[u8], expected_model: Option<&str>, on_text: impl FnMut(&str)) -> Result<StreamedReply, DispatchOutcome> {
        let url = format!("{}/chat/completions", self.hooks.base_url().trim_end_matches('/'));
        self.validate_url(&url)?;
        let (encoded, headers) = (self.prepare_encoded(raw_openai_body, true)?, self.build_headers(Some(api_key), "text/event-stream"));
        match &self.transport {
            CompatTransport::Direct { client, .. } => {
                let mut req = client.post(&url).body(encoded);
                for (k, v) in headers { req = req.header(k, v); }
                let resp = req.send().await.map_err(|e| DispatchOutcome::new(!e.is_connect(), DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "provider_unreachable", e.to_string())))?;
                let st = resp.status().as_u16();
                if !(200..300).contains(&st) { let b = resp.bytes().await.unwrap_or_default(); self.check_status(st, &b)?; unreachable!() }
                read_chat_stream(resp, expected_model, on_text).await.map_err(|e| DispatchOutcome::new(true, DoorFailure::new(StatusCode::BAD_GATEWAY, "provider_stream_failed", e.to_string())))
            }
            CompatTransport::Sender { sender, identity, via_tor } => {
                let ans = sender.provider_stream(self.hooks.provider_id(), identity, "POST", &url, headers, Some(&encoded)).await.map_err(|s| map_sidecar_stop(s, *via_tor))?;
                let st = ans.status;
                if !(200..300).contains(&st) { let b = ans.whole().await.map_err(|s| map_sidecar_stop(s, *via_tor))?; self.check_status(st, &b)?; unreachable!() }
                read_chat_stream(ans, expected_model, on_text).await.map_err(|e| DispatchOutcome::new(true, DoorFailure::new(StatusCode::BAD_GATEWAY, "provider_stream_failed", e.to_string())))
            }
        }
    }
    pub async fn execute_whole(&self, method: &'static str, url: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), DispatchOutcome> {
        match &self.transport {
            CompatTransport::Direct { client, .. } => {
                let mut req = client.request(if method == "POST" { reqwest::Method::POST } else { reqwest::Method::GET }, url);
                for (k, v) in headers { req = req.header(k, v); }
                if let Some(b) = body { req = req.body(b.to_vec()); }
                let resp = req.send().await.map_err(|e| DispatchOutcome::new(!e.is_connect(), DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "provider_unreachable", e.to_string())))?;
                let st = resp.status().as_u16();
                let rh = resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
                let bytes = resp.bytes().await.map_err(|e| DispatchOutcome::new(true, DoorFailure::new(StatusCode::BAD_GATEWAY, "provider_read_failed", e.to_string())))?.to_vec();
                Ok((st, rh, bytes))
            }
            CompatTransport::Sender { sender, identity, via_tor } => sender.provider_whole(self.hooks.provider_id(), identity, method, url, headers, body).await.map_err(|s| map_sidecar_stop(s, *via_tor)),
        }
    }
}

fn map_sidecar_stop(stop: VeniceStop, via_tor: bool) -> DispatchOutcome {
    let (st, code) = match stop.kind {
        VeniceStopKind::TorExitBlocked => (StatusCode::SERVICE_UNAVAILABLE, "tor_exit_blocked"),
        VeniceStopKind::Unreachable => (StatusCode::SERVICE_UNAVAILABLE, if via_tor { "tor_down" } else { "provider_unreachable" }),
        VeniceStopKind::Refused | VeniceStopKind::SignIn => (StatusCode::UNAUTHORIZED, "provider_unauthorized"),
        VeniceStopKind::Gone => (StatusCode::NOT_FOUND, "model_not_found"),
        VeniceStopKind::RateLimit => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        VeniceStopKind::NoBalance | VeniceStopKind::SpendLimit => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds"),
        _ => (StatusCode::BAD_GATEWAY, "provider_failed"),
    };
    DispatchOutcome::new(stop.sent, DoorFailure::new(st, code, stop.kind.words(via_tor)).with_detail(stop.detail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::post};
    struct TestHooks(String);
    impl OpenAiCompatHooks for TestHooks { fn provider_id(&self) -> &'static str { "openrouter" } fn base_url(&self) -> String { self.0.clone() } }
    #[tokio::test]
    async fn refuses_http_redirects_without_leaking_bearer_key() {
        let app = Router::new().route("/chat/completions", post(|| async { (StatusCode::FOUND, [(axum::http::header::LOCATION, "https://evil.example/steal")]) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = l.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(l, app).await; });
        let err = OpenAiCompatAdapter::new(TestHooks(format!("http://{addr}")), CompatTransport::direct_for_tests())
            .complete_once("sk-secret-key", br#"{"model":"m","messages":[]}"#).await.unwrap_err();
        assert_eq!((err.sent_to_upstream, err.failure.code), (false, "redirect_refused"));
    }

    #[tokio::test]
    async fn premature_eof_emits_single_stream_unfinished_and_flushes_aliases() {
        let app = Router::new().route("/chat/completions", post(|| async {
            (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/event-stream")], "data: {\"choices\":[{\"delta\":{\"content\":\"Hi [EM\"}}]}\n\n")
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(l, app).await; });
        let mut map = RedactionMap::new();
        let _ = map.mask("alice@example.com", &[]);
        let (tx, mut rx) = mpsc::channel(16);
        let err = OpenAiCompatAdapter::new(TestHooks(format!("http://{addr}")), CompatTransport::direct_for_tests())
            .stream_completion("sk-k", br#"{"model":"m","messages":[]}"#, None, Some(map), tx).await.unwrap_err();
        assert_eq!(err.failure.code, "stream_unfinished");
        let mut evs = Vec::new();
        while let Some(e) = rx.recv().await { evs.push(e); }
        let failed: Vec<_> = evs.iter().filter(|e| matches!(e, StreamEvent::Failed { .. })).collect();
        assert_eq!(failed.len(), 1);
        assert!(matches!(failed[0], StreamEvent::Failed { code, .. } if code == "stream_unfinished"));
    }
}
