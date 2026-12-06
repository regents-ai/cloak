//! Cover traffic on the PC: random public pages fetched over Tor while Cloak runs, and
//! the log of those fetches (the Mac's `CloakSupervisor/CoverTraffic.swift`).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::storage;
use rand::Rng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One finished cover fetch, in the Mac's `CoverEntry` layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverEntry {
    pub id: Uuid,
    /// When the fetch finished, as the Mac writes it: UTC to the second.
    pub timestamp: String,
    pub url: String,
    /// The page's answer; `None` when Tor or the network failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub bytes: u64,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CoverEntry {
    fn finished_at(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.timestamp)
            .ok()
            .map(|at| at.with_timezone(&Utc))
    }
}

/// Which entries Clear removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoverLogClear {
    LastHour,
    All,
}

/// The cover fetches kept on this PC: at most [`CoverLog::MAX_ENTRIES`], one JSON line
/// each in an owner-only file.
pub struct CoverLog {
    file: PathBuf,
    entries: Mutex<Vec<CoverEntry>>,
}

impl CoverLog {
    pub const MAX_ENTRIES: usize = 2_000;

    /// Reads the log kept in `file`, skipping lines that are not entries.
    pub fn open(file: PathBuf) -> Self {
        let mut entries: Vec<CoverEntry> = fs::read_to_string(&file)
            .map(|text| {
                text.lines()
                    .filter_map(|line| serde_json::from_str(line).ok())
                    .collect()
            })
            .unwrap_or_default();
        if entries.len() > Self::MAX_ENTRIES {
            entries.drain(..entries.len() - Self::MAX_ENTRIES);
        }
        Self {
            file,
            entries: Mutex::new(entries),
        }
    }

    pub fn entries(&self) -> Vec<CoverEntry> {
        self.lock().clone()
    }

    pub fn append(&self, entry: CoverEntry) -> io::Result<()> {
        let mut entries = self.lock();
        entries.push(entry);
        if entries.len() > Self::MAX_ENTRIES {
            let extra = entries.len() - Self::MAX_ENTRIES;
            entries.drain(..extra);
            return self.rewrite(&entries);
        }
        if !self.file.exists() {
            return self.rewrite(&entries);
        }
        let mut line = serde_json::to_vec(entries.last().expect("an entry was just added"))?;
        line.push(b'\n');
        OpenOptions::new()
            .append(true)
            .open(&self.file)?
            .write_all(&line)
    }

    pub fn clear(&self, which: CoverLogClear) -> io::Result<Vec<CoverEntry>> {
        let mut entries = self.lock();
        match which {
            CoverLogClear::All => entries.clear(),
            CoverLogClear::LastHour => {
                let cutoff = Utc::now() - chrono::Duration::hours(1);
                entries.retain(|entry| entry.finished_at().is_none_or(|at| at < cutoff));
            }
        }
        self.rewrite(&entries)?;
        Ok(entries.clone())
    }

    fn rewrite(&self, entries: &[CoverEntry]) -> io::Result<()> {
        if entries.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let mut data = Vec::new();
        for entry in entries {
            serde_json::to_writer(&mut data, entry)?;
            data.push(b'\n');
        }
        storage::write_owner_only_atomically(&self.file, &data)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<CoverEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// How many pages one run of cover traffic draws from, as on the Mac.
const PAGES_PER_RUN: usize = 16;

/// The pages one run of cover traffic fetches: a random sixteen of `pool`.
pub fn pick_cover_pages(pool: &[String]) -> Vec<String> {
    let mut pages = pool.to_vec();
    pages.shuffle(&mut rand::thread_rng());
    pages.truncate(PAGES_PER_RUN);
    pages
}

/// The next page to fetch: any one of this run's pages.
pub fn pick_cover_page(pages: &[String]) -> Option<String> {
    pages.choose(&mut rand::thread_rng()).cloned()
}

/// The wait before the first fetch after cover traffic comes on, and between looks
/// while it is off: two to four seconds, as on the Mac.
pub fn cover_idle_wait() -> Duration {
    Duration::from_millis(rand::thread_rng().gen_range(2_000..=4_000))
}

/// The wait between two fetches: twelve to twenty-eight seconds, about three a minute,
/// never on a regular beat.
pub fn cover_fetch_wait() -> Duration {
    Duration::from_millis(rand::thread_rng().gen_range(12_000..=28_000))
}

/// Fetches one page through Tor at `tor`, on a circuit of its own, and reports how it
/// went. Sends nothing but the request for the page: no cookies, no chat text, no keys.
pub async fn fetch_cover_page(tor: SocketAddr, url: &str) -> CoverEntry {
    let started = Instant::now();
    let outcome = fetch(tor, url).await;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (status, bytes, error) = match outcome {
        Ok((status, bytes)) => (Some(status), bytes, None),
        Err(error) => (None, 0, Some(describe(&error).to_string())),
    };
    CoverEntry {
        id: Uuid::new_v4(),
        timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        url: url.to_string(),
        status,
        bytes,
        duration_ms,
        error,
    }
}

async fn fetch(tor: SocketAddr, url: &str) -> reqwest::Result<(u16, u64)> {
    // Tor runs with IsolateSOCKSAuth, so a name used once gives this fetch its own circuit.
    let circuit = Uuid::new_v4().simple().to_string();
    let proxy = reqwest::Proxy::all(format!("socks5h://cover-{}:x@{tor}", &circuit[..12]))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .user_agent("Mozilla/5.0")
        .read_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(35))
        .build()?;
    let mut response = client.get(url).send().await?;
    let status = response.status().as_u16();
    let mut bytes = 0u64;
    while let Some(chunk) = response.chunk().await? {
        bytes += chunk.len() as u64;
    }
    Ok((status, bytes))
}

fn describe(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "unreachable"
    } else {
        "failed"
    }
}
