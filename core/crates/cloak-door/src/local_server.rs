use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cloak_core::storage::{default_data_dir, write_owner_only_atomically};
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
    pub kind: String, pub base_url: String, pub models: Vec<String>,
    #[serde(default)] pub model_capabilities: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshPeerConfig {
    pub id: String, pub name: String, pub base_url: String, pub spki_sha256_pin: String,
    pub ed25519_pubkey_hex: String, #[serde(default)] pub hmac_secret_hex: Option<String>,
    #[serde(default)] pub tailscale_host: Option<String>, #[serde(default = "default_peer_enabled")] pub enabled: bool,
}
fn default_peer_enabled() -> bool { true }

impl MeshPeerConfig {
    pub fn validate(&self) -> Result<(), LocalServerError> {
        let url = Url::parse(&self.base_url).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peers require credential-free https:// with pinned TLS 1.3 SPKI.".into()));
        }
        if !hex64(&self.spki_sha256_pin) || !hex64(&self.ed25519_pubkey_hex) || self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(LocalServerError::MeshConfigInvalid("Mesh peer requires non-empty id/name and 64-hex SPKI pin + Ed25519 key.".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct MeshPeerRegistry { path: PathBuf }

impl MeshPeerRegistry {
    pub fn default_path() -> PathBuf { default_data_dir().join("mesh-peers.json") }
    pub fn open(path: impl Into<PathBuf>) -> Self { Self { path: path.into() } }
    pub fn path(&self) -> &Path { &self.path }
    pub fn list(&self) -> Vec<MeshPeerConfig> {
        fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn pair(&self, peer: MeshPeerConfig) -> Result<MeshPeerConfig, LocalServerError> {
        peer.validate()?;
        let mut peers = self.list();
        peers.retain(|p| p.id != peer.id);
        peers.push(peer.clone());
        self.save(&peers)?;
        Ok(peer)
    }
    pub fn unpair(&self, peer_id: &str) -> Result<bool, LocalServerError> {
        let mut peers = self.list();
        let before = peers.len();
        peers.retain(|p| p.id != peer_id);
        if peers.len() == before { return Ok(false); }
        self.save(&peers)?;
        Ok(true)
    }
    fn save(&self, peers: &[MeshPeerConfig]) -> Result<(), LocalServerError> {
        let bytes = serde_json::to_vec_pretty(peers).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))?;
        write_owner_only_atomically(&self.path, &bytes).map_err(|e| LocalServerError::MeshConfigInvalid(e.to_string()))
    }
}

#[derive(Debug, Clone)]
pub struct CloakMeshClient { peer: MeshPeerConfig, http: Client }

impl CloakMeshClient {
    pub fn new(peer: MeshPeerConfig) -> Result<Self, LocalServerError> {
        peer.validate()?;
        let http = Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy()
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(180))
            .build().map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        Ok(Self { peer, http })
    }
    pub fn peer(&self) -> &MeshPeerConfig { &self.peer }
    pub fn auth_headers(&self, method: &str, path: &str, body: &[u8]) -> Vec<(&'static str, String)> {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let key = self.peer.hmac_secret_hex.as_deref().unwrap_or(&self.peer.ed25519_pubkey_hex);
        let sig = hex::encode(cloak_core::sha256(&[key.as_bytes(), format!("|{ts}|{method}|{path}|").as_bytes(), body].concat()));
        vec![("X-Cloak-Mesh-Peer", self.peer.id.clone()), ("X-Cloak-Mesh-Pin", self.peer.spki_sha256_pin.clone()), ("X-Cloak-Mesh-Ts", ts.to_string()), ("X-Cloak-Mesh-Sig", sig)]
    }
    pub async fn post_json(&self, path: &str, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        let mut req = self.http.post(format!("{}{path}", self.peer.base_url.trim_end_matches('/'))).header("Content-Type", "application/json");
        for (k, v) in self.auth_headers("POST", path, body) { req = req.header(k, v); }
        let resp = req.body(body.to_vec()).send().await.map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
    }
}

#[derive(Debug, Error)]
pub enum LocalServerError {
    #[error(
        "Refused non-loopback local server address '{0}'. External local servers must listen on 127.0.0.1 only."
    )]
    NonLoopbackRejected(String),
    #[error("Invalid Cloak Mesh peer configuration: {0}")]
    MeshConfigInvalid(String),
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

    pub async fn embeddings(&self, body: &[u8]) -> Result<Vec<u8>, LocalServerError> {
        if !is_loopback_url(&self.base_url) { return Err(LocalServerError::NonLoopbackRejected(self.base_url.clone())); }
        let resp = self.http.post(format!("{}/v1/embeddings", self.base_url))
            .header("Content-Type", "application/json").body(body.to_vec()).send().await
            .map_err(|e| LocalServerError::Unreachable(e.to_string()))?;
        if !resp.status().is_success() { return Err(LocalServerError::InvalidStatus(resp.status().as_u16())); }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| LocalServerError::Unreachable(e.to_string()))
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
            let mut models = Vec::new();
            let mut model_capabilities = BTreeMap::new();
            for item in items {
                let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let caps = classify_discovered_model_capabilities(id);
                models.push(id.to_string());
                model_capabilities.insert(id.to_string(), caps);
            }
            if models.is_empty() {
                return None;
            }
            Some(DiscoveredLocalServer {
                kind: kind.to_string(),
                base_url: base.to_string(),
                models,
                model_capabilities,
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

pub fn classify_discovered_model_capabilities(model_id: &str) -> Vec<String> {
    let low = model_id.to_ascii_lowercase();
    let mut caps: Vec<String> = [
        (["embed", "bge-", "nomic", "e5-"].iter().any(|k| low.contains(k)), "embeddings"),
        (["decision", "systemone", "jev"].iter().any(|k| low.contains(k)), "decision"),
        (low.contains("rerank"), "rerank"),
        (["vl", "vision", "inkling"].iter().any(|k| low.contains(k)), "vision"),
    ].into_iter().filter(|(on, _)| *on).map(|(_, c)| c.into()).collect();
    if caps.is_empty() || caps == ["vision"] { caps.push("chat".into()); }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_validator_strictly_rejects_non_loopback_urls() {
        for ok in ["http://127.0.0.1:11434", "http://localhost:1234", "http://[::1]:8080"] { assert!(is_loopback_url(ok)); }
        for bad in ["https://127.0.0.1:11434", "http://0.0.0.0:11434", "http://192.168.1.50:11434", "http://10.0.0.5:11434", "http://api.openai.com/v1", "http://user:pass@127.0.0.1:11434", "not-a-url"] {
            assert!(!is_loopback_url(bad));
        }
        assert!(matches!(LocalLoopbackClient::new("http://192.168.1.10:11434"), Err(LocalServerError::NonLoopbackRejected(_))));
    }

    #[test]
    fn capability_tagging_and_mesh_peer_registry_pinning() {
        assert!(classify_discovered_model_capabilities("nomic-embed-text-v1.5").contains(&"embeddings".to_string()));
        assert!(classify_discovered_model_capabilities("jev-systemone-0.6b").contains(&"decision".to_string()));
        assert!(classify_discovered_model_capabilities("qwen3-8b").contains(&"chat".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let reg = MeshPeerRegistry::open(dir.path().join("mesh-peers.json"));
        let mut peer = MeshPeerConfig {
            id: "home-rig".into(), name: "Home 4090".into(), base_url: "http://100.64.0.1:9443".into(),
            spki_sha256_pin: "a".repeat(64), ed25519_pubkey_hex: "b".repeat(64),
            hmac_secret_hex: Some("c".repeat(64)), tailscale_host: Some("home-rig.ts.net".into()), enabled: true,
        };
        assert!(matches!(reg.pair(peer.clone()), Err(LocalServerError::MeshConfigInvalid(_))));
        peer.base_url = "https://home-rig.ts.net:9443".into();
        reg.pair(peer.clone()).unwrap();
        assert_eq!(CloakMeshClient::new(peer).unwrap().auth_headers("POST", "/v1/chat/stream", b"{}").len(), 4);
        assert!(reg.list().len() == 1 && reg.unpair("home-rig").unwrap() && reg.list().is_empty());
    }
}
