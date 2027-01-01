//! Cover traffic over isolated Tor circuits + bounded owner-only JSONL log.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::storage;
use rand::Rng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverEntry {
    pub id: Uuid,
    pub timestamp: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub bytes: u64,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CoverEntry {
    fn finished_at(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.timestamp).ok().map(|at| at.with_timezone(&Utc))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoverLogClear { LastHour, All }

struct CoverLogState {
    entries: Vec<CoverEntry>,
    disk_lines: usize,
}

pub struct CoverLog {
    file: PathBuf,
    state: Mutex<CoverLogState>,
}

impl CoverLog {
    pub const MAX_ENTRIES: usize = 2_000;
    const COMPACTION_SLACK: usize = 500;

    pub fn open(file: PathBuf) -> Self {
        let (mut entries, disk_lines) = match fs::read_to_string(&file) {
            Ok(text) => {
                let mut entries = Vec::new();
                let mut disk_lines = 0usize;
                for line in text.lines() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    disk_lines += 1;
                    if let Ok(entry) = serde_json::from_str::<CoverEntry>(line) {
                        entries.push(entry);
                    }
                }
                (entries, disk_lines)
            }
            Err(_) => (Vec::new(), 0),
        };
        if entries.len() > Self::MAX_ENTRIES {
            let extra = entries.len() - Self::MAX_ENTRIES;
            entries.drain(..extra);
        }
        Self {
            file,
            state: Mutex::new(CoverLogState { entries, disk_lines }),
        }
    }

    pub fn entries(&self) -> Vec<CoverEntry> {
        self.lock().entries.clone()
    }

    pub fn append(&self, entry: CoverEntry) -> io::Result<()> {
        let mut state = self.lock();
        state.entries.push(entry);
        if state.entries.len() > Self::MAX_ENTRIES {
            let extra = state.entries.len() - Self::MAX_ENTRIES;
            state.entries.drain(..extra);
        }
        let next_disk_lines = state.disk_lines.saturating_add(1);
        if !self.file.exists() || next_disk_lines >= Self::MAX_ENTRIES + Self::COMPACTION_SLACK {
            self.rewrite(&state.entries)?;
            state.disk_lines = state.entries.len();
            return Ok(());
        }
        let line = serde_json::to_vec(state.entries.last().expect("entry added"))?;
        storage::append_owner_only_line(&self.file, &line)?;
        state.disk_lines = next_disk_lines;
        Ok(())
    }

    pub fn clear(&self, which: CoverLogClear) -> io::Result<Vec<CoverEntry>> {
        let mut state = self.lock();
        match which {
            CoverLogClear::All => state.entries.clear(),
            CoverLogClear::LastHour => {
                let cutoff = Utc::now() - chrono::Duration::hours(1);
                state.entries.retain(|e| e.finished_at().is_none_or(|at| at < cutoff));
            }
        }
        self.rewrite(&state.entries)?;
        state.disk_lines = state.entries.len();
        Ok(state.entries.clone())
    }

    fn rewrite(&self, entries: &[CoverEntry]) -> io::Result<()> {
        if entries.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let mut data = Vec::new();
        for e in entries {
            serde_json::to_writer(&mut data, e)?;
            data.push(b'\n');
        }
        storage::write_owner_only_atomically(&self.file, &data)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CoverLogState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

const PAGES_PER_RUN: usize = 16;

pub fn pick_cover_pages(pool: &[String]) -> Vec<String> {
    let mut pages = pool.to_vec();
    pages.shuffle(&mut rand::thread_rng());
    pages.truncate(PAGES_PER_RUN);
    pages
}
pub fn pick_cover_page(pages: &[String]) -> Option<String> { pages.choose(&mut rand::thread_rng()).cloned() }
pub fn cover_idle_wait() -> Duration { Duration::from_millis(rand::thread_rng().gen_range(2_000..=4_000)) }
pub fn cover_fetch_wait() -> Duration { Duration::from_millis(rand::thread_rng().gen_range(12_000..=28_000)) }

pub async fn fetch_cover_page(tor: SocketAddr, url: &str) -> CoverEntry {
    let started = Instant::now();
    let (status, bytes, duration_ms, error) = if !cloak_core::is_allowed_cover_url(url) {
        (None, 0, 0, Some("disallowed cover target".into()))
    } else {
        let (s, b, err) = match fetch(tor, url).await {
            Ok((s, b)) => (Some(s), b, None),
            Err(e) => (
                None, 0,
                Some((if e.is_timeout() { "timed out" } else if e.is_connect() { "unreachable" } else { "failed" }).to_string()),
            ),
        };
        (s, b, u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX), err)
    };
    CoverEntry {
        id: Uuid::new_v4(), timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        url: url.to_string(), status, bytes, duration_ms, error,
    }
}

static COVER_OFFLINE_ROOTS: LazyLock<Arc<rustls::RootCertStore>> = LazyLock::new(|| {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(roots)
});

static COVER_OFFLINE_TLS: LazyLock<rustls::ClientConfig> = LazyLock::new(|| {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .expect("rustls protocol versions")
        .with_root_certificates(Arc::clone(&COVER_OFFLINE_ROOTS))
        .with_no_client_auth();
    tls.resumption = rustls::client::Resumption::disabled();
    tls
});

/// Strictly offline WebPKI TLS configuration with session resumption disabled
/// so cover-traffic requests never invoke OS certificate AIA/OCSP clearnet
/// verifiers or share TLS session tickets across Tor circuits.
pub(crate) fn offline_cover_tls_config() -> rustls::ClientConfig {
    COVER_OFFLINE_TLS.clone()
}

async fn fetch(tor: SocketAddr, url: &str) -> reqwest::Result<(u16, u64)> {
    let circuit = Uuid::new_v4().simple().to_string();
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(offline_cover_tls_config()).no_proxy().referer(false)
        .redirect(reqwest::redirect::Policy::none()).pool_max_idle_per_host(0)
        .proxy(reqwest::Proxy::all(format!("socks5h://cover-{}:x@{tor}", &circuit[..12]))?)
        .user_agent("Mozilla/5.0").read_timeout(Duration::from_secs(25)).timeout(Duration::from_secs(35)).build()?;
    let mut resp = client.get(url).send().await?;
    let (status, mut bytes) = (resp.status().as_u16(), 0u64);
    while let Some(chunk) = resp.chunk().await? { bytes += chunk.len() as u64; }
    Ok((status, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_tls_uses_offline_webpki_roots() {
        assert!(!COVER_OFFLINE_ROOTS.is_empty());
        let _ = offline_cover_tls_config();
    }
}
