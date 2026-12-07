use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use url::{Host, Url};

use crate::chat_stream::{ChatStreamError, read_chat_stream};

/// Strictly validates that `raw_url` is plain HTTP targeting ONLY loopback
/// (`127.0.0.1`, `localhost`, or `[::1]`) with no credentials/userinfo.
/// Fail-closed: rejects HTTPS, remote IPs, RFC1918 LAN IPs, and malformed URLs.
pub fn is_loopback_url(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredLocalServer {
    pub kind: String,
    pub base_url: String,
    pub models: Vec<String>,
}

#[derive(Debug, Error)]
pub enum LocalServerError {
    #[error(
        "Refused non-loopback local server address '{0}'. External local servers must listen on 127.0.0.1 only."
    )]
    NonLoopbackRejected(String),
    #[error("Local server unreachable: {0}")]
    Unreachable(String),
    #[error("Local server returned HTTP {0}.")]
    InvalidStatus(u16),
    #[error("{message}")]
    ClientError { status: u16, message: String },
    #[error("Local server reply failed: {0}")]
    Stream(#[from] ChatStreamError),
}

/// Loopback-only HTTP client for local OpenAI-compatible inference servers
/// (`Ollama`, `LM Studio`, `llama-server`, `Jan`). Never follows redirects and
/// never uses system HTTP proxies so local prompts cannot be diverted off-device.
#[derive(Debug, Clone)]
pub struct LocalLoopbackClient {
    base_url: String,
    http: Client,
}

impl LocalLoopbackClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, LocalServerError> {
        let raw = base_url.into();
        let trimmed = raw.trim().trim_end_matches('/').to_string();
        if !is_loopback_url(&trimmed) {
            return Err(LocalServerError::NonLoopbackRejected(trimmed));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        Ok(Self {
            base_url: trimmed,
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn fetch_models(&self) -> Result<Vec<u8>, LocalServerError> {
        if !is_loopback_url(&self.base_url) {
            return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone()));
        }
        let endpoint = format!("{}/v1/models", self.base_url);
        let resp = self
            .http
            .get(&endpoint)
            .send()
            .await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(LocalServerError::InvalidStatus(resp.status().as_u16()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }

    pub async fn chat_completions(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        self.post_chat(body)
            .await?
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }

    /// Asks for a streamed reply (`body` sets `"stream": true`), hands each
    /// piece of its text to `on_text` as it arrives, and returns the whole text.
    /// Dropping the future closes the connection, which ends the reply.
    pub async fn stream_chat_completions(
        &self,
        body: &[u8],
        on_text: impl FnMut(&str),
    ) -> Result<String, LocalServerError> {
        let resp = self.post_chat(body).await?;
        Ok(read_chat_stream(resp, None, on_text).await?.text)
    }

    async fn post_chat(&self, body: &[u8]) -> Result<reqwest::Response, LocalServerError> {
        if !is_loopback_url(&self.base_url) {
            return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone()));
        }
        let endpoint = format!("{}/v1/chat/completions", self.base_url);
        let resp = self
            .http
            .post(&endpoint)
            .header("Content-Type", "application/json")
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            if (400..500).contains(&status) {
                let text = resp.text().await.unwrap_or_default();
                let message = extract_local_error_message(&text)
                    .unwrap_or_else(|| format!("Local server rejected the request (HTTP {status})."));
                return Err(LocalServerError::ClientError { status, message });
            }
            return Err(LocalServerError::InvalidStatus(status));
        }
        Ok(resp)
    }
}

fn extract_local_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = v.get("error").and_then(|e| e.get("message").or(Some(e))).and_then(Value::as_str)
            && !msg.trim().is_empty()
        {
            return Some(msg.trim().chars().take(400).collect());
        }
        if let Some(msg) = v.get("message").and_then(Value::as_str)
            && !msg.trim().is_empty()
        {
            return Some(msg.trim().chars().take(400).collect());
        }
    }
    Some(trimmed.chars().take(400).collect())
}

/// Probes standard loopback OpenAI-compatible local AI servers (`127.0.0.1` only).
pub async fn discover_loopback_servers(timeout: Duration) -> Vec<DiscoveredLocalServer> {
    let targets = [
        ("Ollama", "http://127.0.0.1:11434"),
        ("LM Studio", "http://127.0.0.1:1234"),
        ("llama-server", "http://127.0.0.1:8080"),
        ("Splash", "http://127.0.0.1:8000"),
        ("Jan", "http://127.0.0.1:1337"),
    ];
    let Ok(client) = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(timeout)
        .build()
    else {
        return Vec::new();
    };

    let mut handles = Vec::with_capacity(targets.len());
    for (kind, base) in targets {
        let http = client.clone();
        handles.push(tokio::spawn(async move {
            let endpoint = format!("{base}/v1/models");
            let resp = http.get(&endpoint).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let bytes = resp.bytes().await.ok()?;
            let root = serde_json::from_slice::<Value>(&bytes).ok()?;
            let items = root.get("data")?.as_array()?;
            let models: Vec<String> = items
                .iter()
                .filter_map(|i| i.get("id")?.as_str())
                .filter(|id| {
                    let low = id.to_ascii_lowercase();
                    !id.trim().is_empty() && !low.contains("embed") && !low.contains("rerank")
                })
                .map(str::to_string)
                .collect();
            if models.is_empty() {
                return None;
            }
            Some(DiscoveredLocalServer {
                kind: kind.to_string(),
                base_url: base.to_string(),
                models,
            })
        }));
    }

    let mut discovered = Vec::new();
    for handle in handles {
        if let Ok(Some(item)) = handle.await {
            discovered.push(item);
        }
    }
    discovered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_validator_strictly_rejects_non_loopback_urls() {
        assert!(is_loopback_url("http://127.0.0.1:11434"));
        assert!(is_loopback_url("http://localhost:1234"));
        assert!(is_loopback_url("http://[::1]:8080"));

        assert!(!is_loopback_url("https://127.0.0.1:11434"));
        assert!(!is_loopback_url("http://0.0.0.0:11434"));
        assert!(!is_loopback_url("http://192.168.1.50:11434"));
        assert!(!is_loopback_url("http://10.0.0.5:11434"));
        assert!(!is_loopback_url("http://api.openai.com/v1"));
        assert!(!is_loopback_url("http://user:pass@127.0.0.1:11434"));
        assert!(!is_loopback_url("not-a-url"));

        assert!(matches!(
            LocalLoopbackClient::new("http://192.168.1.10:11434"),
            Err(LocalServerError::NonLoopbackRejected(_))
        ));
    }
}
