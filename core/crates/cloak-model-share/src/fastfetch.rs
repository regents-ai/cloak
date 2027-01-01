//! Sprint 2 multi-socket parallel HTTP Range downloader (`openface/pkg/fastfetch` parity),
//! hardened with Cloak's SSRF + IPv6 (`GHSA-cwwp-h393-7c44`) redirect validation, resumable
//! chunk bitmaps, bounded retries, instant cancellation, EWMA speed telemetry, and mandatory
//! full-file SHA-256 verification before atomic commit.

use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read as _, Write as _};
#[cfg(not(unix))]
use std::io::{Seek as _, SeekFrom};
use std::net::{IpAddr, SocketAddr};
#[cfg(unix)]
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cloak_core::{
    ModelFileSpec, PinnedHostAddrs, SafePinnedDnsResolver, resolve_and_pin_host_addrs,
    validate_resolved_socket_addrs,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, watch};
use url::Url;

use crate::bencode::validate_safe_relative_path;
use crate::openface::{OpenFaceError, validate_control_plane_base_url};
use crate::storage_interop::{CowTransferMode, cow_clone_or_atomic_copy};

pub const FASTFETCH_RANGE_THRESHOLD_BYTES: u64 = 8 * 1024 * 1024;
pub const FASTFETCH_CHUNK_SIZE_BYTES: u64 = 8 * 1024 * 1024;
pub const FASTFETCH_MAX_WORKERS: usize = 8;
pub const FASTFETCH_MAX_RETRIES: usize = 4;
const FASTFETCH_MAX_REDIRECTS: usize = 8;
const FASTFETCH_IO_BUF_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct FastFetchProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartBitmap {
    sha256: String,
    total_size: u64,
    chunk_size: u64,
    completed: Vec<bool>,
}

/// Validates a download or redirect URL against Cloak's SSRF/IPv6 boundary (`GHSA-cwwp-h393-7c44`).
/// Public `https://` URLs are allowed; loopback `http://127.0.0.1`/`[::1]`/`localhost` is allowed
/// strictly when `allow_loopback` is true (local loopback tests).
pub fn validate_fastfetch_url(raw: &str, allow_loopback: bool) -> Result<Url, OpenFaceError> {
    let parsed = Url::parse(raw.trim()).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(OpenFaceError::InvalidMirror(format!(
            "unsupported download scheme '{}'",
            parsed.scheme()
        )));
    }
    if parsed.username() != "" || parsed.password().is_some() {
        return Err(OpenFaceError::InvalidMirror(
            "credentials in download URL are forbidden".into(),
        ));
    }
    let origin = format!(
        "{}://{}{}",
        parsed.scheme(),
        parsed.host_str().unwrap_or(""),
        parsed.port().map(|p| format!(":{p}")).unwrap_or_default()
    );
    let _ =
        validate_control_plane_base_url(Some(&origin), &origin, false, false, "Download mirror")?;
    if parsed.scheme() == "http" && !allow_loopback {
        return Err(OpenFaceError::InvalidMirror(
            "non-HTTPS download URL rejected".into(),
        ));
    }
    Ok(parsed)
}

/// Builds a post-DNS IP-pinned `reqwest::Client` for `url` using explicitly validated `resolved`
/// addresses (rejecting loopback for non-loopback domains, RFC 1918, link-local, CGNAT, cloud
/// metadata, 6to4/Teredo/ULA, and IPv4-mapped non-public ranges before any TCP dial).
pub fn build_pinned_fastfetch_client_with_addrs(
    url: &Url,
    resolved: &[SocketAddr],
    allow_loopback: bool,
) -> Result<reqwest::Client, OpenFaceError> {
    let host = url
        .host_str()
        .ok_or_else(|| OpenFaceError::InvalidMirror("download URL is missing a host".into()))?;
    let validated = validate_resolved_socket_addrs(host, resolved, allow_loopback)
        .map_err(OpenFaceError::InvalidMirror)?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .pool_max_idle_per_host(16)
        .user_agent("RegentsCloak-FastFetch/0.12")
        .dns_resolver(Arc::new(SafePinnedDnsResolver::new(allow_loopback)));
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.parse::<IpAddr>().is_err() {
        builder = builder.resolve_to_addrs(clean_host, &validated);
    }
    builder
        .build()
        .map_err(|e| OpenFaceError::Network(e.to_string()))
}

/// Validates `raw`, resolves DNS upfront, rejects any non-public/rebound IP, and returns a
/// `reqwest::Client` pinned to the exact validated `SocketAddr`s.
pub async fn resolve_and_pin_fastfetch_target(
    raw: &str,
    allow_loopback: bool,
) -> Result<(Url, PinnedHostAddrs, reqwest::Client), OpenFaceError> {
    let url = validate_fastfetch_url(raw, allow_loopback)?;
    let host = url
        .host_str()
        .ok_or_else(|| OpenFaceError::InvalidMirror("download URL is missing a host".into()))?;
    let port = url
        .port_or_known_default()
        .unwrap_or(if url.scheme() == "http" { 80 } else { 443 });
    let pinned = resolve_and_pin_host_addrs(host, port, allow_loopback)
        .await
        .map_err(OpenFaceError::InvalidMirror)?;
    let client = build_pinned_fastfetch_client_with_addrs(&url, &pinned.addrs, allow_loopback)?;
    Ok((url, pinned, client))
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

async fn send_with_safe_redirects(
    pinned: Option<(&Url, &reqwest::Client)>,
    method: reqwest::Method,
    start_url: &str,
    range_header: Option<&str>,
    allow_loopback: bool,
) -> Result<(reqwest::Response, Url, reqwest::Client), OpenFaceError> {
    let mut cur = validate_fastfetch_url(start_url, allow_loopback)?;
    for _ in 0..=FASTFETCH_MAX_REDIRECTS {
        let client = if let Some((pinned_url, pinned_client)) = pinned
            && same_origin(pinned_url, &cur)
        {
            pinned_client.clone()
        } else {
            let (validated_url, _, hop_client) =
                resolve_and_pin_fastfetch_target(cur.as_str(), allow_loopback).await?;
            cur = validated_url;
            hop_client
        };
        let mut req = client.request(method.clone(), cur.clone());
        if let Some(rng) = range_header {
            req = req.header(reqwest::header::RANGE, rng);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| OpenFaceError::Network(e.to_string()))?;
        if resp.status().is_redirection()
            && let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
        {
            let next = cur.join(loc.trim()).map_err(|e| {
                OpenFaceError::InvalidMirror(format!("invalid redirect location: {e}"))
            })?;
            cur = validate_fastfetch_url(next.as_str(), allow_loopback)?;
            continue;
        }
        return Ok((resp, cur, client));
    }
    Err(OpenFaceError::Network(
        "too many redirects while downloading model file".into(),
    ))
}

#[derive(Debug, Clone)]
struct ProbeResult {
    resolved_url: Url,
    pinned_client: reqwest::Client,
    accepts_ranges: bool,
    content_length: Option<u64>,
}

async fn probe_best_source(
    candidates: &[String],
    expected_size: u64,
    allow_loopback: bool,
) -> Result<ProbeResult, OpenFaceError> {
    let mut best: Option<ProbeResult> = None;
    let mut last_err = None;
    for url in candidates {
        match send_with_safe_redirects(None, reqwest::Method::HEAD, url, None, allow_loopback).await
        {
            Ok((resp, resolved, pinned_client)) if resp.status().is_success() => {
                let accepts_ranges = resp
                    .headers()
                    .get(reqwest::header::ACCEPT_RANGES)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.to_ascii_lowercase().contains("bytes"));
                let content_length = resp
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok());
                let candidate = ProbeResult {
                    resolved_url: resolved,
                    pinned_client,
                    accepts_ranges,
                    content_length,
                };
                let score = |p: &ProbeResult| -> u8 {
                    let exact_len = p.content_length == Some(expected_size);
                    match (p.accepts_ranges, exact_len) {
                        (true, true) => 3,
                        (true, false) => 2,
                        (false, true) => 1,
                        (false, false) => 0,
                    }
                };
                if best.as_ref().is_none_or(|b| score(&candidate) > score(b)) {
                    let is_top = score(&candidate) == 3;
                    best = Some(candidate);
                    if is_top {
                        break;
                    }
                }
            }
            Ok((resp, _, _)) => {
                last_err = Some(format!("HEAD {url} returned HTTP {}", resp.status()));
            }
            Err(e) => {
                if matches!(e, OpenFaceError::InvalidMirror(_)) && candidates.len() == 1 {
                    return Err(e);
                }
                last_err = Some(e.to_string());
            }
        }
    }
    if let Some(b) = best {
        return Ok(b);
    }
    // Some CDNs disable HEAD while allowing GET; fall back to the first valid, DNS-pinned URL.
    if let Some(first) = candidates.first() {
        let (resolved, _, pinned_client) =
            resolve_and_pin_fastfetch_target(first, allow_loopback).await?;
        return Ok(ProbeResult {
            resolved_url: resolved,
            pinned_client,
            accepts_ranges: false,
            content_length: Some(expected_size),
        });
    }
    Err(OpenFaceError::Network(
        last_err.unwrap_or_else(|| "no download URLs available".into()),
    ))
}

fn verify_regular_file_size(path: &Path, expected_size: u64) -> Result<bool, OpenFaceError> {
    let meta = fs::symlink_metadata(path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    Ok(!meta.file_type().is_symlink() && meta.is_file() && meta.len() == expected_size)
}

fn verify_file_sha256(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<bool, OpenFaceError> {
    if !verify_regular_file_size(path, expected_size)? {
        return Ok(false);
    }
    let mut f = File::open(path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; FASTFETCH_IO_BUF_BYTES];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected_sha256))
}

fn try_reuse_local_file(
    reuse_roots: &[PathBuf],
    rel_path: &str,
    expected_size: u64,
    expected_sha256: &str,
    dst: &Path,
) -> bool {
    let base_name = Path::new(rel_path).file_name();
    for root in reuse_roots {
        let mut checks = vec![root.join(rel_path)];
        if let Some(name) = base_name {
            checks.push(root.join(name));
        }
        for candidate in checks {
            let Ok(meta) = fs::symlink_metadata(&candidate) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != expected_size {
                continue;
            }
            if verify_file_sha256(&candidate, expected_size, expected_sha256).unwrap_or(false) {
                if let Ok(mode) = cow_clone_or_atomic_copy(&candidate, dst, 0o600) {
                    let _ = mode as u8;
                    if matches!(
                        mode,
                        CowTransferMode::ApfsClonefile
                            | CowTransferMode::LinuxFiclone
                            | CowTransferMode::AtomicCopy
                    ) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

struct SharedRangeFile {
    #[cfg(unix)]
    file: File,
    #[cfg(not(unix))]
    file: std::sync::Mutex<File>,
}

impl SharedRangeFile {
    fn new(file: File) -> Self {
        Self {
            #[cfg(unix)]
            file,
            #[cfg(not(unix))]
            file: std::sync::Mutex::new(file),
        }
    }

    fn write_all_at(&self, offset: u64, data: &[u8]) -> Result<(), OpenFaceError> {
        #[cfg(unix)]
        {
            self.file
                .write_all_at(data, offset)
                .map_err(|e| OpenFaceError::Io(e.to_string()))
        }
        #[cfg(not(unix))]
        {
            let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
            f.seek(SeekFrom::Start(offset))
                .and_then(|_| f.write_all(data))
                .map_err(|e| OpenFaceError::Io(e.to_string()))
        }
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), OpenFaceError> {
        #[cfg(unix)]
        {
            self.file
                .read_exact_at(buf, offset)
                .map_err(|e| OpenFaceError::Io(e.to_string()))
        }
        #[cfg(not(unix))]
        {
            let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
            f.seek(SeekFrom::Start(offset))
                .and_then(|_| f.read_exact(buf))
                .map_err(|e| OpenFaceError::Io(e.to_string()))
        }
    }

    fn flush(&self) -> Result<(), OpenFaceError> {
        #[cfg(unix)]
        {
            let mut f = &self.file;
            f.flush().map_err(|e| OpenFaceError::Io(e.to_string()))
        }
        #[cfg(not(unix))]
        {
            self.file
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .flush()
                .map_err(|e| OpenFaceError::Io(e.to_string()))
        }
    }
}

struct InlineRangeHasher {
    hasher: Sha256,
    next_chunk: usize,
    num_chunks: usize,
    chunk_size: u64,
    expected_size: u64,
    ready_on_disk: BTreeSet<usize>,
    scratch: Vec<u8>,
}

impl InlineRangeHasher {
    fn new(num_chunks: usize, chunk_size: u64, expected_size: u64) -> Self {
        Self {
            hasher: Sha256::new(),
            next_chunk: 0,
            num_chunks,
            chunk_size,
            expected_size,
            ready_on_disk: BTreeSet::new(),
            scratch: Vec::new(),
        }
    }

    fn chunk_len(&self, idx: usize) -> usize {
        let start = idx as u64 * self.chunk_size;
        let end = (start + self.chunk_size).min(self.expected_size);
        (end - start) as usize
    }

    fn record_chunk(
        &mut self,
        idx: usize,
        buf: &[u8],
        file: &SharedRangeFile,
    ) -> Result<(), OpenFaceError> {
        if idx == self.next_chunk {
            self.hasher.update(buf);
            self.next_chunk += 1;
        } else {
            self.ready_on_disk.insert(idx);
            return Ok(());
        }
        while self.ready_on_disk.remove(&self.next_chunk) {
            let offset = self.next_chunk as u64 * self.chunk_size;
            let len = self.chunk_len(self.next_chunk);
            if self.scratch.len() < len {
                self.scratch.resize(len, 0);
            }
            file.read_exact_at(offset, &mut self.scratch[..len])?;
            self.hasher.update(&self.scratch[..len]);
            self.next_chunk += 1;
        }
        Ok(())
    }

    fn finalize_if_complete(self) -> Option<String> {
        (self.next_chunk == self.num_chunks).then(|| hex::encode(self.hasher.finalize()))
    }
}

fn bitmap_path_for(part_path: &Path) -> PathBuf {
    let mut s = part_path.as_os_str().to_os_string();
    s.push(".bitmap");
    PathBuf::from(s)
}

fn part_path_for(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn load_valid_bitmap(
    path: &Path,
    expected_sha: &str,
    total_size: u64,
    chunk_size: u64,
    num_chunks: usize,
) -> Option<PartBitmap> {
    let raw = fs::read(path).ok()?;
    let bm: PartBitmap = serde_json::from_slice(&raw).ok()?;
    if bm.sha256.eq_ignore_ascii_case(expected_sha)
        && bm.total_size == total_size
        && bm.chunk_size == chunk_size
        && bm.completed.len() == num_chunks
    {
        Some(bm)
    } else {
        None
    }
}

fn persist_bitmap(path: &Path, bm: &PartBitmap) {
    if let Ok(bytes) = serde_json::to_vec(bm) {
        let _ = cloak_core::storage::write_owner_only_atomically(path, &bytes);
    }
}

async fn wait_flag(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

async fn sleep_or_stop(
    duration: Duration,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), OpenFaceError> {
    tokio::select! {
        biased;
        _ = wait_flag(stop) => Err(OpenFaceError::Stopped),
        () = tokio::time::sleep(duration) => Ok(()),
    }
}

async fn sleep_or_stop_or_abort(
    duration: Duration,
    stop: &mut watch::Receiver<bool>,
    abort: &mut watch::Receiver<bool>,
) -> Result<bool, OpenFaceError> {
    tokio::select! {
        biased;
        _ = wait_flag(stop) => Err(OpenFaceError::Stopped),
        _ = wait_flag(abort) => Ok(true),
        () = tokio::time::sleep(duration) => Ok(false),
    }
}

async fn download_single_stream(
    pinned_client: &reqwest::Client,
    resolved_url: &Url,
    part_path: &Path,
    expected_size: u64,
    allow_loopback: bool,
    stop: &mut watch::Receiver<bool>,
    on_delta: impl Fn(i64) + Send + Sync,
) -> Result<String, OpenFaceError> {
    let mut last_err = None;
    for attempt in 0..FASTFETCH_MAX_RETRIES {
        if *stop.borrow() {
            return Err(OpenFaceError::Stopped);
        }
        let send_fut = send_with_safe_redirects(
            Some((resolved_url, pinned_client)),
            reqwest::Method::GET,
            resolved_url.as_str(),
            None,
            allow_loopback,
        );
        let send_res = tokio::select! {
            biased;
            _ = wait_flag(stop) => return Err(OpenFaceError::Stopped),
            res = send_fut => res,
        };
        let resp = match send_res {
            Ok((r, _, _)) => r,
            Err(err @ OpenFaceError::InvalidMirror(_)) => return Err(err),
            Err(e) => {
                last_err = Some(e.to_string());
                sleep_or_stop(Duration::from_millis(250 * (attempt as u64 + 1)), stop).await?;
                continue;
            }
        };
        if !resp.status().is_success() {
            last_err = Some(format!("HTTP {}", resp.status()));
            sleep_or_stop(Duration::from_millis(250 * (attempt as u64 + 1)), stop).await?;
            continue;
        }
        let mut resp = resp;
        let f = File::create(part_path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let mut writer = BufWriter::with_capacity(FASTFETCH_IO_BUF_BYTES, f);
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut failed = false;
        loop {
            let next = tokio::select! {
                biased;
                _ = wait_flag(stop) => {
                    if written > 0 {
                        on_delta(-(written.min(i64::MAX as u64) as i64));
                    }
                    return Err(OpenFaceError::Stopped);
                }
                c = resp.chunk() => c,
            };
            match next {
                Ok(Some(chunk)) => {
                    let next_written = written.saturating_add(chunk.len() as u64);
                    if next_written > expected_size {
                        if written > 0 {
                            on_delta(-(written.min(i64::MAX as u64) as i64));
                        }
                        drop(writer);
                        let _ = fs::remove_file(part_path);
                        return Err(OpenFaceError::VerificationFailed(format!(
                            "download stream exceeded expected size ({expected_size} bytes)"
                        )));
                    }
                    writer
                        .write_all(&chunk)
                        .map_err(|e| OpenFaceError::Io(e.to_string()))?;
                    hasher.update(&chunk);
                    written = next_written;
                    on_delta(chunk.len().min(i64::MAX as usize) as i64);
                }
                Ok(None) => break,
                Err(e) => {
                    last_err = Some(e.to_string());
                    failed = true;
                    break;
                }
            }
        }
        if !failed && written == expected_size {
            writer
                .flush()
                .map_err(|e| OpenFaceError::Io(e.to_string()))?;
            return Ok(hex::encode(hasher.finalize()));
        }
        if written > 0 {
            on_delta(-(written.min(i64::MAX as u64) as i64));
        }
        if !failed && written != expected_size {
            last_err = Some(format!(
                "truncated response: got {written} of {expected_size} bytes"
            ));
        }
        sleep_or_stop(Duration::from_millis(300 * (attempt as u64 + 1)), stop).await?;
    }
    let _ = fs::remove_file(part_path);
    Err(OpenFaceError::Network(
        last_err.unwrap_or_else(|| "single-stream download failed".into()),
    ))
}

#[derive(Debug, Clone, Copy)]
pub struct FastFetchSources<'a> {
    pub base_url: &'a str,
    pub extra_webseed_bases: &'a [String],
    pub reuse_roots: &'a [PathBuf],
}

#[derive(Debug, Clone, Copy)]
pub struct FastFetchTuning {
    pub range_threshold: u64,
    pub chunk_size: u64,
    pub max_workers: usize,
    pub allow_loopback: bool,
}

impl Default for FastFetchTuning {
    fn default() -> Self {
        Self {
            range_threshold: FASTFETCH_RANGE_THRESHOLD_BYTES,
            chunk_size: FASTFETCH_CHUNK_SIZE_BYTES,
            max_workers: FASTFETCH_MAX_WORKERS,
            allow_loopback: false,
        }
    }
}

async fn download_parallel_ranges(
    client: &reqwest::Client,
    resolved_url: &Url,
    part_path: &Path,
    spec: &ModelFileSpec,
    tuning: FastFetchTuning,
    stop: watch::Receiver<bool>,
    on_delta: Arc<dyn Fn(i64) + Send + Sync>,
) -> Result<Option<String>, OpenFaceError> {
    let expected_size = spec.size;
    let expected_sha256 = spec.sha256.as_str();
    let chunk_size = tuning.chunk_size;
    let max_workers = tuning.max_workers;
    let allow_loopback = tuning.allow_loopback;
    let num_chunks = expected_size.div_ceil(chunk_size) as usize;
    let bm_path = bitmap_path_for(part_path);
    let bitmap = if part_path.is_file()
        && fs::metadata(part_path).is_ok_and(|m| m.len() == expected_size)
        && let Some(existing) = load_valid_bitmap(
            &bm_path,
            expected_sha256,
            expected_size,
            chunk_size,
            num_chunks,
        ) {
        existing
    } else {
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        f.set_len(expected_size)
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let fresh = PartBitmap {
            sha256: expected_sha256.to_ascii_lowercase(),
            total_size: expected_size,
            chunk_size,
            completed: vec![false; num_chunks],
        };
        persist_bitmap(&bm_path, &fresh);
        fresh
    };

    let mut resumed_bytes = 0u64;
    let mut pending_indices = VecDeque::new();
    for (idx, done) in bitmap.completed.iter().enumerate() {
        let start = idx as u64 * chunk_size;
        let end = (start + chunk_size).min(expected_size);
        if *done {
            resumed_bytes = resumed_bytes.saturating_add(end - start);
        } else {
            pending_indices.push_back(idx);
        }
    }
    if resumed_bytes > 0 {
        on_delta(resumed_bytes.min(i64::MAX as u64) as i64);
    }
    if pending_indices.is_empty() {
        return Ok(None);
    }

    let queue = Arc::new(Mutex::new(pending_indices));
    let bitmap_arc = Arc::new(std::sync::Mutex::new(bitmap));
    let shared_file = Arc::new(SharedRangeFile::new(
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(part_path)
            .map_err(|e| OpenFaceError::Io(e.to_string()))?,
    ));
    let inline_hasher = (resumed_bytes == 0).then(|| {
        Arc::new(std::sync::Mutex::new(InlineRangeHasher::new(
            num_chunks,
            chunk_size,
            expected_size,
        )))
    });
    let (abort_tx, abort_rx) = watch::channel(false);
    let worker_count = max_workers
        .clamp(1, FASTFETCH_MAX_WORKERS)
        .min(num_chunks.max(1));
    let mut handles = Vec::with_capacity(worker_count);
    let worker_buf_cap = usize::try_from(chunk_size.min(expected_size)).unwrap_or(0);

    for _ in 0..worker_count {
        let client = client.clone();
        let pinned_url = resolved_url.clone();
        let url_str = resolved_url.to_string();
        let queue = Arc::clone(&queue);
        let bitmap_arc = Arc::clone(&bitmap_arc);
        let bm_path = bm_path.clone();
        let shared_file = Arc::clone(&shared_file);
        let inline_hasher = inline_hasher.as_ref().map(Arc::clone);
        let mut stop_rx = stop.clone();
        let abort_tx = abort_tx.clone();
        let mut abort_rx = abort_rx.clone();
        let on_delta = Arc::clone(&on_delta);

        handles.push(tokio::spawn(async move {
            let mut buf = Vec::with_capacity(worker_buf_cap);
            loop {
                if *stop_rx.borrow() {
                    return Err(OpenFaceError::Stopped);
                }
                if *abort_rx.borrow() {
                    return Ok(());
                }
                let next_idx = {
                    let mut q = queue.lock().await;
                    q.pop_front()
                };
                let Some(idx) = next_idx else {
                    return Ok(());
                };
                let start = idx as u64 * chunk_size;
                let end_exclusive = (start + chunk_size).min(expected_size);
                let expected_len = (end_exclusive - start) as usize;
                let range_hdr = format!("bytes={start}-{}", end_exclusive - 1);

                let mut chunk_ok = false;
                let mut last_err = None;
                for attempt in 0..FASTFETCH_MAX_RETRIES {
                    if *stop_rx.borrow() {
                        return Err(OpenFaceError::Stopped);
                    }
                    if *abort_rx.borrow() {
                        return Ok(());
                    }
                    let req_fut = send_with_safe_redirects(
                        Some((&pinned_url, &client)),
                        reqwest::Method::GET,
                        &url_str,
                        Some(&range_hdr),
                        allow_loopback,
                    );
                    let req_res = tokio::select! {
                        biased;
                        _ = wait_flag(&mut stop_rx) => return Err(OpenFaceError::Stopped),
                        _ = wait_flag(&mut abort_rx) => return Ok(()),
                        r = req_fut => r,
                    };
                    let resp = match req_res {
                        Ok((r, _, _)) => r,
                        Err(err @ OpenFaceError::InvalidMirror(_)) => {
                            let _ = abort_tx.send(true);
                            return Err(err);
                        }
                        Err(e) => {
                            last_err = Some(e.to_string());
                            if sleep_or_stop_or_abort(
                                Duration::from_millis(200 * (attempt as u64 + 1)),
                                &mut stop_rx,
                                &mut abort_rx,
                            )
                            .await?
                            {
                                return Ok(());
                            }
                            continue;
                        }
                    };
                    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                        last_err = Some(format!(
                            "expected HTTP 206 Partial Content, got {}",
                            resp.status()
                        ));
                        if sleep_or_stop_or_abort(
                            Duration::from_millis(200 * (attempt as u64 + 1)),
                            &mut stop_rx,
                            &mut abort_rx,
                        )
                        .await?
                        {
                            return Ok(());
                        }
                        continue;
                    }
                    let mut resp = resp;
                    buf.clear();
                    let mut stream_err = None;
                    let mut reported = 0u64;
                    loop {
                        let c = tokio::select! {
                            biased;
                            _ = wait_flag(&mut stop_rx) => {
                                if reported > 0 {
                                    on_delta(-(reported.min(i64::MAX as u64) as i64));
                                }
                                return Err(OpenFaceError::Stopped);
                            }
                            _ = wait_flag(&mut abort_rx) => {
                                if reported > 0 {
                                    on_delta(-(reported.min(i64::MAX as u64) as i64));
                                }
                                return Ok(());
                            }
                            item = resp.chunk() => item,
                        };
                        match c {
                            Ok(Some(b)) => {
                                if buf.len().saturating_add(b.len()) > expected_len {
                                    stream_err =
                                        Some("range response exceeded chunk length".to_string());
                                    break;
                                }
                                buf.extend_from_slice(&b);
                                reported = reported.saturating_add(b.len() as u64);
                                on_delta(b.len().min(i64::MAX as usize) as i64);
                            }
                            Ok(None) => break,
                            Err(e) => {
                                stream_err = Some(e.to_string());
                                break;
                            }
                        }
                    }
                    if stream_err.is_none() && buf.len() == expected_len {
                        let file_w = Arc::clone(&shared_file);
                        let hasher_w = inline_hasher.as_ref().map(Arc::clone);
                        let bitmap_w = Arc::clone(&bitmap_arc);
                        let bm_path_w = bm_path.clone();
                        let write_res = tokio::task::spawn_blocking(move || {
                            file_w.write_all_at(start, &buf)?;
                            if let Some(h) = hasher_w {
                                let mut guard = h.lock().unwrap_or_else(|e| e.into_inner());
                                guard.record_chunk(idx, &buf, &file_w)?;
                            }
                            let mut bm = bitmap_w.lock().unwrap_or_else(|e| e.into_inner());
                            if idx < bm.completed.len() {
                                bm.completed[idx] = true;
                            }
                            persist_bitmap(&bm_path_w, &bm);
                            Ok::<Vec<u8>, OpenFaceError>(buf)
                        })
                        .await
                        .map_err(|e| {
                            OpenFaceError::Transfer(format!("fastfetch disk write join error: {e}"))
                        });
                        match write_res {
                            Ok(Ok(returned)) => {
                                buf = returned;
                                chunk_ok = true;
                                break;
                            }
                            Ok(Err(e)) | Err(e) => {
                                let _ = abort_tx.send(true);
                                return Err(e);
                            }
                        }
                    }
                    // Roll back progress from this failed chunk attempt before retrying.
                    if reported > 0 {
                        on_delta(-(reported.min(i64::MAX as u64) as i64));
                    }
                    last_err = stream_err.or_else(|| {
                        Some(format!(
                            "short range read ({} != {expected_len})",
                            buf.len()
                        ))
                    });
                    if sleep_or_stop_or_abort(
                        Duration::from_millis(250 * (attempt as u64 + 1)),
                        &mut stop_rx,
                        &mut abort_rx,
                    )
                    .await?
                    {
                        return Ok(());
                    }
                }
                if !chunk_ok {
                    let _ = abort_tx.send(true);
                    return Err(OpenFaceError::Network(
                        last_err.unwrap_or_else(|| format!("chunk {idx} failed")),
                    ));
                }
            }
        }));
    }

    let mut first_err: Option<OpenFaceError> = None;
    for h in handles {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(OpenFaceError::Transfer(format!(
                        "fastfetch worker join error: {e}"
                    )));
                }
            }
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    let file_flush = Arc::clone(&shared_file);
    tokio::task::spawn_blocking(move || file_flush.flush())
        .await
        .map_err(|e| OpenFaceError::Transfer(format!("fastfetch flush join error: {e}")))??;
    let inline_sha = inline_hasher.and_then(|h| {
        Arc::try_unwrap(h)
            .ok()?
            .into_inner()
            .ok()?
            .finalize_if_complete()
    });
    Ok(inline_sha)
}

/// Downloads a set of SHA-256-pinned model files into `staging_dir` using parallel HTTP Range
/// requests for large files (`>= 8 MiB`), resumable `.part` + bitmap tracking, SSRF-hardened
/// redirect resolution, live EWMA download speed reporting, and mandatory SHA-256 verification.
pub async fn download_files_fastfetch(
    staging_dir: &Path,
    specs: &[ModelFileSpec],
    sources: FastFetchSources<'_>,
    stop: &mut watch::Receiver<bool>,
    allow_loopback: bool,
    on_progress: impl Fn(FastFetchProgress) + Send + Sync + 'static,
) -> Result<(), OpenFaceError> {
    download_files_fastfetch_tuned(
        staging_dir,
        specs,
        sources,
        FastFetchTuning {
            allow_loopback,
            ..FastFetchTuning::default()
        },
        stop,
        on_progress,
    )
    .await
}

pub async fn download_files_fastfetch_tuned(
    staging_dir: &Path,
    specs: &[ModelFileSpec],
    sources: FastFetchSources<'_>,
    tuning: FastFetchTuning,
    stop: &mut watch::Receiver<bool>,
    on_progress: impl Fn(FastFetchProgress) + Send + Sync + 'static,
) -> Result<(), OpenFaceError> {
    let FastFetchSources {
        base_url,
        extra_webseed_bases,
        reuse_roots,
    } = sources;
    let FastFetchTuning {
        range_threshold,
        chunk_size,
        max_workers: _,
        allow_loopback,
    } = tuning;
    fs::create_dir_all(staging_dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let total_bytes: u64 = specs.iter().map(|s| s.size).sum();
    let downloaded = Arc::new(AtomicU64::new(0));
    let on_progress = Arc::new(on_progress);
    let meter = Arc::new(std::sync::Mutex::new((Instant::now(), 0u64, 0u64)));
    let report = {
        let downloaded = Arc::clone(&downloaded);
        let on_progress = Arc::clone(&on_progress);
        let meter = Arc::clone(&meter);
        Arc::new(move |delta: i64| {
            let cur = if delta >= 0 {
                downloaded
                    .fetch_add(delta as u64, Ordering::Relaxed)
                    .saturating_add(delta as u64)
            } else {
                let sub = delta.unsigned_abs();
                let mut prev = downloaded.load(Ordering::Relaxed);
                loop {
                    let next = prev.saturating_sub(sub);
                    match downloaded.compare_exchange_weak(
                        prev,
                        next,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break next,
                        Err(actual) => prev = actual,
                    }
                }
            }
            .min(total_bytes);
            if let Ok(mut guard) = meter.try_lock() {
                let (last_t, last_b, ewma_bps) = *guard;
                if delta < 0 {
                    *guard = (last_t, cur.min(last_b), ewma_bps);
                    return;
                }
                let dt = last_t.elapsed();
                if dt >= Duration::from_millis(150) || cur >= total_bytes {
                    let elapsed_ns = dt.as_nanos().max(50_000_000);
                    let delta_bytes = u128::from(cur.saturating_sub(last_b));
                    let inst =
                        u64::try_from(delta_bytes.saturating_mul(1_000_000_000) / elapsed_ns)
                            .unwrap_or(u64::MAX);
                    let next_bps = if ewma_bps == 0 {
                        inst
                    } else {
                        u64::try_from((u128::from(ewma_bps) * 65 + u128::from(inst) * 35) / 100)
                            .unwrap_or(u64::MAX)
                    };
                    *guard = (Instant::now(), cur, next_bps);
                    on_progress(FastFetchProgress {
                        downloaded_bytes: cur,
                        total_bytes,
                        speed_bps: next_bps,
                    });
                }
            }
        })
    };

    for spec in specs {
        if *stop.borrow() {
            return Err(OpenFaceError::Stopped);
        }
        validate_safe_relative_path(&spec.path)
            .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
        let dst = staging_dir.join(&spec.path);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        }

        if spec.size == 0 {
            fs::write(&dst, b"").map_err(|e| OpenFaceError::Io(e.to_string()))?;
            if !verify_file_sha256(&dst, 0, &spec.sha256)? {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "SHA-256 mismatch on empty file '{}'",
                    spec.path
                )));
            }
            continue;
        }

        // Skip already-staged verified file or reuse local verified copy (CoW/copy).
        if dst.is_file() && verify_file_sha256(&dst, spec.size, &spec.sha256).unwrap_or(false) {
            report(spec.size.min(i64::MAX as u64) as i64);
            continue;
        }
        if try_reuse_local_file(reuse_roots, &spec.path, spec.size, &spec.sha256, &dst) {
            report(spec.size.min(i64::MAX as u64) as i64);
            continue;
        }

        let mut candidates = vec![spec.download_url(base_url)];
        for ws in extra_webseed_bases {
            let trimmed = ws.trim();
            if !trimmed.is_empty() {
                let candidate = spec.download_url(trimmed);
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }

        let probe = probe_best_source(&candidates, spec.size, allow_loopback).await?;
        let part_path = part_path_for(&dst);
        let bm_path = bitmap_path_for(&part_path);
        let before_file = downloaded.load(Ordering::Relaxed);

        let use_parallel = probe.accepts_ranges && spec.size >= range_threshold && chunk_size > 0;
        let dl_res = if use_parallel {
            download_parallel_ranges(
                &probe.pinned_client,
                &probe.resolved_url,
                &part_path,
                spec,
                tuning,
                stop.clone(),
                report.clone(),
            )
            .await
        } else {
            download_single_stream(
                &probe.pinned_client,
                &probe.resolved_url,
                &part_path,
                spec.size,
                allow_loopback,
                stop,
                |d| report(d),
            )
            .await
            .map(Some)
        };

        // Fallback to single stream if a mirror claimed Accept-Ranges but failed range transfer.
        let inline_sha = match dl_res {
            Ok(sha) => sha,
            Err(err) => {
                if matches!(
                    err,
                    OpenFaceError::Stopped | OpenFaceError::InvalidMirror(_)
                ) {
                    return Err(err);
                }
                if use_parallel {
                    let _ = fs::remove_file(&bm_path);
                    downloaded.store(before_file, Ordering::Relaxed);
                    let sha = download_single_stream(
                        &probe.pinned_client,
                        &probe.resolved_url,
                        &part_path,
                        spec.size,
                        allow_loopback,
                        stop,
                        |d| report(d),
                    )
                    .await?;
                    Some(sha)
                } else {
                    return Err(err);
                }
            }
        };

        let verified = if let Some(actual_sha) = inline_sha {
            actual_sha.eq_ignore_ascii_case(&spec.sha256)
                && verify_regular_file_size(&part_path, spec.size)?
        } else {
            let verify_path = part_path.clone();
            let expected_size = spec.size;
            let expected_sha = spec.sha256.clone();
            tokio::task::spawn_blocking(move || {
                verify_file_sha256(&verify_path, expected_size, &expected_sha)
            })
            .await
            .map_err(|e| OpenFaceError::Transfer(format!("fastfetch verify join error: {e}")))??
        };
        let _ = fs::remove_file(&bm_path);
        if !verified {
            let _ = fs::remove_file(&part_path);
            return Err(OpenFaceError::VerificationFailed(format!(
                "SHA-256 verification failed for downloaded file '{}'",
                spec.path
            )));
        }
        fs::rename(&part_path, &dst).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    }

    on_progress(FastFetchProgress {
        downloaded_bytes: total_bytes,
        total_bytes,
        speed_bps: 0,
    });
    Ok(())
}
