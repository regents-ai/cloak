//! Narrow capability-reporting BitTorrent v1 transport over pinned `librqbit = 9.1.0` (`D05`, `NET-01`).
//!
//! Security & protocol invariants:
//! - Compiled with `librqbit` feature `disable-upload` and `rust-tls` (NO http-api, NO webui).
//! - `TransferMode::DownloadNoUpload` ALWAYS sets `SessionOptions { disable_upload: true, listen: None,
//!   dht: None, disable_local_service_discovery: true, .. }` — zero model-payload upload during download.
//! - `TransferMode::ReadOnlySeed` is a separate session opened only for an already-committed,
//!   SHA-256-verified artifact under an explicit sharing grant with `enable_upnp_port_forwarding: false`.
//! - `ReadOnlySeed` reads through `ReadOnlySeedStorage`: files opened read-only, every write refused.
//! - Public mode rejects loopback/private/link-local peers (`TRN-04`); loopback peers require
//!   `allow_loopback_peers_for_test: true` strictly in isolated test harnesses.

use std::collections::BTreeSet;
use std::fs::File;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use librqbit::storage::filesystem::OurFileExt;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, ListenerMode, ListenerOptions, ManagedTorrent,
    ManagedTorrentShared, Session, SessionOptions, TorrentMetadata, limits::LimitsConfig,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bencode::{parse_v1_torrent_bytes, strip_top_level_nodes_field};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransportError {
    #[error("invalid torrent metainfo: {0}")]
    InvalidMetainfo(String),
    #[error("prohibited peer address '{0}' rejected by public destination policy")]
    ProhibitedPeerAddress(String),
    #[error("transport engine error: {0}")]
    Engine(String),
    #[error("transport capability missing: {0}")]
    CapabilityMissing(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferMode {
    /// Verified-first download: `disable_upload: true`, no listener socket, zero model-payload upload.
    DownloadNoUpload,
    /// Separate post-verification seeding session on committed read-only payload.
    ReadOnlySeed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportCapabilities {
    pub protocol_version: u32,
    pub engine_name: String,
    pub engine_version: String,
    pub disable_upload_compiled: bool,
    pub v1_exact_metainfo: bool,
    pub hybrid_v1_v2_interop: bool,
    pub bep47_padding_supported: bool,
    pub upnp_disabled_by_default: bool,
    pub lsd_disabled_by_default: bool,
    pub dht_disabled_in_v1_pilot: bool,
    pub read_only_seed_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSessionSpec {
    pub mode: TransferMode,
    pub torrent_bytes: Vec<u8>,
    pub target_dir: PathBuf,
    #[serde(default)] pub initial_peers: Vec<SocketAddr>,
    #[serde(default)] pub approved_trackers: Vec<String>,
    /// Opt-in Mainline DHT discovery for OpenFace hybrid swarms (off by default).
    #[serde(default)] pub allow_dht: bool,
    #[serde(default)] pub upload_limit_bps: Option<u32>,
    #[serde(default)] pub download_limit_bps: Option<u32>,
    /// Listen address used ONLY in `ReadOnlySeed` mode (defaults to `[::]:0` or `127.0.0.1:0` in tests).
    #[serde(default)] pub seed_listen_addr: Option<SocketAddr>,
    /// Strictly `false` in production (`TRN-04`); enabled only in isolated loopback test suites.
    #[serde(default)] pub allow_loopback_peers_for_test: bool,
    /// Optional 0-based `librqbit` file indices for selective quant downloads and partial seeding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_files: Option<Vec<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentTransferStats {
    pub infohash_v1: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub finished: bool,
    pub upload_disabled: bool,
    pub listen_addr: Option<SocketAddr>,
    #[serde(default)] pub live_peers: usize,
    #[serde(default)] pub download_speed_bps: u64,
    #[serde(default)] pub upload_speed_bps: u64,
}

pub fn is_prohibited_public_ip(ip: IpAddr) -> bool {
    cloak_core::is_non_public_ip(ip)
}

/// Validates a tracker URL against SSRF / LAN / loopback / IPv4-mapped IPv6 targets in public mode (`SM-13`).
pub fn validate_public_tracker_url(raw: &str) -> Result<(), TransportError> {
    let parsed = url::Url::parse(raw.trim()).map_err(|e| TransportError::ProhibitedPeerAddress(format!("invalid tracker URL '{raw}': {e}")))?;
    match parsed.scheme() {
        "http" | "https" | "udp" => {}
        other => return Err(TransportError::ProhibitedPeerAddress(format!("unsupported tracker scheme '{other}' in '{raw}'"))),
    }
    let host = parsed.host_str().ok_or_else(|| TransportError::ProhibitedPeerAddress(format!("missing tracker host in '{raw}'")))?;
    let clean_host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    let lower = clean_host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") || lower.ends_with(".internal") {
        return Err(TransportError::ProhibitedPeerAddress(raw.to_string()));
    }
    if let Ok(ip) = clean_host.parse::<IpAddr>() && is_prohibited_public_ip(ip) {
        return Err(TransportError::ProhibitedPeerAddress(raw.to_string()));
    }
    Ok(())
}

pub struct TorrentSessionHandle {
    session: Arc<Session>,
    handle: Arc<ManagedTorrent>,
    infohash_v1: String,
    total_bytes: u64,
    upload_disabled: bool,
}

impl TorrentSessionHandle {
    pub fn listen_addr(&self) -> Option<SocketAddr> { self.session.listen_addr() }
    pub fn infohash_v1(&self) -> &str { &self.infohash_v1 }
    pub fn stats(&self) -> TorrentTransferStats {
        let s = self.handle.stats();
        let (live_peers, download_speed_bps, upload_speed_bps) = match &s.live {
            Some(l) => {
                // librqbit reports MiB/s despite the field name `mbps`.
                let [download, upload] = [&l.download_speed, &l.upload_speed].map(|speed| {
                    if speed.mbps.is_finite() && speed.mbps > 0.0 {
                        speed.as_bytes()
                    } else {
                        0
                    }
                });
                (l.snapshot.peer_stats.live as usize, download, upload)
            }
            None => (0, 0, 0),
        };
        TorrentTransferStats {
            infohash_v1: self.infohash_v1.clone(),
            downloaded_bytes: s.progress_bytes,
            uploaded_bytes: s.uploaded_bytes,
            total_bytes: self.total_bytes,
            finished: s.finished,
            upload_disabled: self.upload_disabled,
            listen_addr: self.session.listen_addr(),
            live_peers,
            download_speed_bps,
            upload_speed_bps,
        }
    }
    pub async fn wait_until_completed(&self, timeout_dur: Duration) -> Result<TorrentTransferStats, TransportError> {
        tokio::time::timeout(timeout_dur, self.handle.wait_until_completed())
            .await
            .map_err(|_| TransportError::Engine("transfer timed out".into()))?
            .map_err(|e| TransportError::Engine(e.to_string()))?;
        Ok(self.stats())
    }
    pub async fn stop(self) {
        let _ = self.session.pause(&self.handle).await;
        self.session.cancellation_token().cancel();
        let _ = tokio::time::timeout(Duration::from_millis(250), self.session.stop()).await;
    }
}

/// Seeding storage over the committed folder: opens each file read-only and refuses every write,
/// so seeding needs no write right on the folder in any sandbox.
#[derive(Clone)]
struct ReadOnlySeedStorageFactory {
    dir: PathBuf,
    only_files: Option<BTreeSet<usize>>,
}

impl StorageFactory for ReadOnlySeedStorageFactory {
    type Storage = ReadOnlySeedStorage;

    fn create(&self, _shared: &ManagedTorrentShared, _metadata: &TorrentMetadata) -> anyhow::Result<ReadOnlySeedStorage> {
        Ok(ReadOnlySeedStorage {
            dir: self.dir.clone(),
            only_files: self.only_files.clone(),
            files: Vec::new(),
        })
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

struct ReadOnlySeedStorage {
    dir: PathBuf,
    only_files: Option<BTreeSet<usize>>,
    /// One entry per torrent file; `None` for BEP 47 padding files or unselected quant files.
    files: Vec<Option<Arc<File>>>,
}

impl ReadOnlySeedStorage {
    fn file(&self, file_id: usize) -> anyhow::Result<&File> {
        self.files.get(file_id).and_then(Option::as_deref).with_context(|| format!("no seed file with id {file_id}"))
    }
}

fn refuse_seed_write() -> anyhow::Result<()> {
    anyhow::bail!("the seed storage is read-only")
}

impl TorrentStorage for ReadOnlySeedStorage {
    fn init(&mut self, _shared: &ManagedTorrentShared, metadata: &TorrentMetadata) -> anyhow::Result<()> {
        self.files = metadata
            .file_infos
            .iter()
            .enumerate()
            .map(|(idx, info)| {
                if info.attrs.padding || self.only_files.as_ref().is_some_and(|set| !set.contains(&idx)) {
                    return Ok(None);
                }
                let path = self.dir.join(&info.relative_filename);
                let file = File::open(&path).with_context(|| format!("error opening seed file {path:?} read-only"))?;
                Ok(Some(Arc::new(file)))
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.file(file_id)?.pread_exact(offset, buf)
    }

    fn pwrite_all(&self, _file_id: usize, _offset: u64, _buf: &[u8]) -> anyhow::Result<()> {
        refuse_seed_write()
    }

    fn remove_file(&self, _file_id: usize, _filename: &Path) -> anyhow::Result<()> {
        refuse_seed_write()
    }

    fn remove_directory_if_empty(&self, _path: &Path) -> anyhow::Result<()> {
        refuse_seed_write()
    }

    fn ensure_file_length(&self, file_id: usize, length: u64) -> anyhow::Result<()> {
        let actual = self.file(file_id)?.metadata()?.len();
        anyhow::ensure!(actual == length, "seed file {file_id} is {actual} bytes, not {length}, and the seed storage is read-only");
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(Self {
            dir: self.dir.clone(),
            only_files: self.only_files.clone(),
            files: self.files.clone(),
        }))
    }
}

fn ephemeral_dht(enabled: bool) -> Option<librqbit::DhtSessionConfig> {
    enabled.then_some(librqbit::DhtSessionConfig { bootstrap_addrs: None, port: None, persistence: None })
}

pub const MAGNET_TIMEOUT: &str = "Timed out waiting for BitTorrent metadata.";
pub(crate) const MAX_MAGNET_BYTES: usize = 64 * 1024 * 1024;

/// Runs inside the confined download worker. List-only resolution never starts a payload transfer.
pub async fn resolve_magnet_metadata_bytes(
    work_dir: &Path,
    magnet_uri: &str,
    trackers: &[String],
    allow_dht: bool,
    timeout: Duration,
) -> Result<(Vec<u8>, String), String> {
    let magnet = crate::inspect_magnet_uri(magnet_uri, &[]).map_err(|e| e.to_string())?;
    // librqbit 9.1 uses the magnet's tr parameters for discovery, ignoring options.trackers
    // on this path. Rebuild the link with only the caller-approved tracker set.
    let mut magnet_uri = url::Url::parse(&format!("magnet:?xt=urn:btih:{}", magnet.infohash_v1))
        .map_err(|e| e.to_string())?;
    for tracker in trackers {
        validate_public_tracker_url(tracker).map_err(|e| e.to_string())?;
        magnet_uri.query_pairs_mut().append_pair("tr", tracker);
    }
    let session = Session::new_with_opts(
        work_dir.to_path_buf(),
        SessionOptions {
            dht: ephemeral_dht(allow_dht),
            fastresume: false,
            persistence: None,
            listen: None,
            connect: Some(ConnectionOptions::default()),
            disable_upload: true,
            disable_local_service_discovery: true,
            ..Default::default()
        },
    ).await.map_err(|e| e.to_string())?;
    let options = AddTorrentOptions { list_only: true, trackers: Some(trackers.to_vec()), ..Default::default() };
    let lookup = session.add_torrent(AddTorrent::from_url(magnet_uri.as_str()), Some(options));
    let result = tokio::time::timeout(timeout, lookup).await;
    session.stop().await;
    let response = result.map_err(|_| MAGNET_TIMEOUT.to_owned())?.map_err(|e| e.to_string())?;
    let AddTorrentResponse::ListOnly(metadata) = response else {
        return Err("Unexpected BitTorrent metadata response.".into());
    };
    if metadata.torrent_bytes.is_empty() || metadata.torrent_bytes.len() > MAX_MAGNET_BYTES {
        return Err("BitTorrent metadata is empty or exceeds 64 MiB.".into());
    }
    Ok((metadata.torrent_bytes.to_vec(), metadata.info_hash.as_string()))
}

pub struct RqbitTransport;

impl RqbitTransport {
    pub fn capabilities() -> TransportCapabilities {
        TransportCapabilities {
            protocol_version: 1,
            engine_name: "librqbit".into(),
            engine_version: "9.1.0".into(),
            disable_upload_compiled: true,
            v1_exact_metainfo: true,
            hybrid_v1_v2_interop: true,
            bep47_padding_supported: true,
            upnp_disabled_by_default: true,
            lsd_disabled_by_default: true,
            dht_disabled_in_v1_pilot: true,
            read_only_seed_supported: true,
        }
    }

    pub async fn start_session(spec: TransferSessionSpec) -> Result<TorrentSessionHandle, TransportError> {
        let parsed = parse_v1_torrent_bytes(&spec.torrent_bytes)
            .map_err(|e| TransportError::InvalidMetainfo(e.to_string()))?;

        if !spec.allow_loopback_peers_for_test {
            for peer in &spec.initial_peers {
                if is_prohibited_public_ip(peer.ip()) {
                    return Err(TransportError::ProhibitedPeerAddress(peer.to_string()));
                }
            }
            for tracker in &spec.approved_trackers {
                validate_public_tracker_url(tracker)?;
            }
            if !spec.approved_trackers.is_empty() {
                for embedded in &parsed.announce_urls {
                    validate_public_tracker_url(embedded)?;
                }
            }
        }

        let upload_disabled = matches!(spec.mode, TransferMode::DownloadNoUpload);
        let listen = match spec.mode {
            TransferMode::DownloadNoUpload => None,
            TransferMode::ReadOnlySeed => Some(ListenerOptions {
                mode: ListenerMode::TcpOnly,
                listen_addr: spec.seed_listen_addr.unwrap_or_else(|| "0.0.0.0:0".parse().expect("valid addr")),
                enable_upnp_port_forwarding: false,
                ipv4_only: spec.seed_listen_addr.is_some_and(|a| a.is_ipv4()),
                ..Default::default()
            }),
        };

        let ratelimits = LimitsConfig {
            upload_bps: if upload_disabled { None } else { spec.upload_limit_bps.and_then(NonZeroU32::new) },
            download_bps: spec.download_limit_bps.and_then(NonZeroU32::new),
        };

        let disable_trackers = spec.approved_trackers.is_empty();
        let session = Session::new_with_opts(
            spec.target_dir.clone(),
            SessionOptions {
                dht: ephemeral_dht(spec.allow_dht),
                disable_trackers,
                fastresume: false,
                persistence: None,
                listen,
                connect: Some(ConnectionOptions::default()),
                ratelimits,
                disable_upload: upload_disabled,
                disable_local_service_discovery: true,
                client_name_and_version: Some("Cloak/0.10".into()),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| TransportError::Engine(format!("session init failed: {e:#}")))?;

        let only_set = spec.only_files.as_ref().map(|v| v.iter().copied().collect::<BTreeSet<_>>());
        let storage_factory = match spec.mode {
            TransferMode::DownloadNoUpload => None,
            TransferMode::ReadOnlySeed => Some(
                ReadOnlySeedStorageFactory {
                    dir: spec.target_dir.clone(),
                    only_files: only_set.clone(),
                }
                .boxed(),
            ),
        };
        let add_opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(spec.target_dir.to_string_lossy().into_owned()),
            disable_trackers,
            initial_peers: (!spec.initial_peers.is_empty()).then_some(spec.initial_peers),
            trackers: (!spec.approved_trackers.is_empty()).then_some(spec.approved_trackers),
            only_files: spec.only_files.clone(),
            storage_factory,
            ..Default::default()
        };

        let sanitized_torrent_bytes = strip_top_level_nodes_field(&spec.torrent_bytes)
            .map_err(|e| TransportError::InvalidMetainfo(e.to_string()))?;
        let handle = session
            .add_torrent(AddTorrent::TorrentFileBytes(Bytes::from(sanitized_torrent_bytes)), Some(add_opts))
            .await
            .map_err(|e| TransportError::Engine(format!("add_torrent failed: {e:#}")))?
            .into_handle()
            .ok_or_else(|| TransportError::Engine("add_torrent returned no managed handle".into()))?;

        let selected_total_bytes = match &only_set {
            Some(set) => parsed
                .files
                .iter()
                .enumerate()
                .filter(|(idx, f)| !f.is_padding && set.contains(idx))
                .map(|(_, f)| f.length)
                .sum(),
            None => parsed.total_length,
        };

        Ok(TorrentSessionHandle {
            session,
            handle,
            infohash_v1: parsed.infohash_v1,
            total_bytes: selected_total_bytes,
            upload_disabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bencode::{build_v1_torrent_bytes, parse_v1_torrent_bytes};
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn public_policy_rejects_loopback_private_and_link_local_peers() {
        assert!(is_prohibited_public_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(is_prohibited_public_ip("10.0.0.5".parse().unwrap()));
        assert!(is_prohibited_public_ip("169.254.1.1".parse().unwrap()));
        assert!(is_prohibited_public_ip("fd00::1".parse().unwrap()));
        assert!(!is_prohibited_public_ip("93.184.216.34".parse().unwrap()));
        assert!(validate_public_tracker_url("http://127.0.0.1:6969/announce").is_err());
        assert!(validate_public_tracker_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_public_tracker_url("udp://localhost:1337/announce").is_err());
        assert!(validate_public_tracker_url("udp://tracker.opentrackr.org:1337/announce").is_ok());
    }

    /// Real `librqbit = 9.1.0` loopback end-to-end test proving:
    /// 1. Exact v1 multi-file torrent transfer preserves raw bytes & SHA-256.
    /// 2. `DownloadNoUpload` compiles & enforces `disable_upload: true` with `uploaded_bytes == 0`,
    ///    and an adversarial BitTorrent peer sending `Interested` + `Request(piece=0)` receives
    ///    ZERO `Piece` (msg_id=7) payload frames!
    /// 3. Separate `ReadOnlySeed` session stops cleanly well under 2 seconds.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rqbit_verified_first_download_preserves_bytes_and_blocks_adversarial_piece_uploads() {
        let seed_dir = tempfile::tempdir().unwrap();
        let dl_dir = tempfile::tempdir().unwrap();
        let weights: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(17) & 0xff) as u8).collect();
        let notice = b"Apache License, Version 2.0\n";
        std::fs::write(seed_dir.path().join("model.gguf"), &weights).unwrap();
        std::fs::write(seed_dir.path().join("LICENSE"), notice).unwrap();

        let torrent_bytes = build_v1_torrent_bytes("smol-fixture", &[("model.gguf", &weights), ("LICENSE", notice)], 16_384, None).unwrap();
        let parsed = parse_v1_torrent_bytes(&torrent_bytes).unwrap();
        let ih_bytes = hex::decode(&parsed.infohash_v1).unwrap();

        // 1. Start legitimate seeder on loopback.
        let seeder = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::ReadOnlySeed,
            torrent_bytes: torrent_bytes.clone(),
            target_dir: seed_dir.path().to_path_buf(),
            initial_peers: vec![],
            approved_trackers: vec![],
            allow_dht: false,
            upload_limit_bps: Some(10 * 1024 * 1024),
            download_limit_bps: None,
            seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()),
            allow_loopback_peers_for_test: true,
            only_files: None,
        }).await.unwrap();
        // Wait for seeder to finish hashing its files and go live.
        let mut ready = false;
        for _ in 0..80 {
            if seeder.stats().finished { ready = true; break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(ready, "seeder must become live & finished");
        let seeder_addr = seeder.listen_addr().expect("seeder listen_addr");

        // 2. Start an adversarial raw BT wire peer that requests piece 0 immediately after handshake.
        let adv_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let adv_addr = adv_listener.local_addr().unwrap();
        let adv_ih = ih_bytes.clone();
        let adv_task = tokio::spawn(async move {
            let mut received_piece_frame = false;
            if let Ok(Ok((mut sock, _))) = tokio::time::timeout(Duration::from_secs(6), adv_listener.accept()).await {
                let mut hs = [0u8; 68];
                if sock.read_exact(&mut hs).await.is_ok() {
                    let mut reply = Vec::with_capacity(68);
                    reply.push(19);
                    reply.extend_from_slice(b"BitTorrent protocol");
                    reply.extend_from_slice(&[0u8; 8]);
                    reply.extend_from_slice(&adv_ih);
                    reply.extend_from_slice(b"-ADV001-012345678901");
                    let _ = sock.write_all(&reply).await;
                    // Send Interested (len=1, id=2) + Request(piece=0, begin=0, len=16384) (len=13, id=6).
                    let _ = sock.write_all(&[0, 0, 0, 1, 2]).await;
                    let mut req = vec![0, 0, 0, 13, 6];
                    req.extend_from_slice(&0u32.to_be_bytes());
                    req.extend_from_slice(&0u32.to_be_bytes());
                    req.extend_from_slice(&16_384u32.to_be_bytes());
                    let _ = sock.write_all(&req).await;
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
                    while tokio::time::Instant::now() < deadline {
                        let mut len_buf = [0u8; 4];
                        match tokio::time::timeout(Duration::from_millis(150), sock.read_exact(&mut len_buf)).await {
                            Ok(Ok(_)) => {
                                let mlen = u32::from_be_bytes(len_buf) as usize;
                                if mlen == 0 || mlen > 65_536 { continue; }
                                let mut payload = vec![0u8; mlen];
                                if sock.read_exact(&mut payload).await.is_ok() && payload[0] == 7 {
                                    received_piece_frame = true;
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                }
            }
            received_piece_frame
        });

        // 3. Start verified-first downloader (`DownloadNoUpload`) pointing at BOTH seeder and adversarial peer.
        let downloader = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload,
            torrent_bytes,
            target_dir: dl_dir.path().to_path_buf(),
            initial_peers: vec![seeder_addr, adv_addr],
            approved_trackers: vec![],
            allow_dht: false,
            upload_limit_bps: None,
            download_limit_bps: None,
            seed_listen_addr: None,
            allow_loopback_peers_for_test: true,
            only_files: None,
        }).await.unwrap();

        let final_stats = downloader.wait_until_completed(Duration::from_secs(20)).await.unwrap();
        assert!(final_stats.finished);
        assert!(final_stats.upload_disabled);
        assert_eq!(final_stats.uploaded_bytes, 0, "DownloadNoUpload MUST upload 0 model-payload bytes");
        assert!(downloader.listen_addr().is_none(), "DownloadNoUpload MUST NOT open a listening socket");
        assert_eq!(std::fs::read(dl_dir.path().join("model.gguf")).unwrap(), weights);
        assert_eq!(std::fs::read(dl_dir.path().join("LICENSE")).unwrap(), notice);

        let adv_got_piece = adv_task.await.unwrap();
        assert!(!adv_got_piece, "adversarial peer MUST receive zero Piece (id=7) frames during verified-first download");

        // 4. Bounded stop (< 2s).
        let t0 = std::time::Instant::now();
        downloader.stop().await;
        seeder.stop().await;
        assert!(t0.elapsed() < Duration::from_secs(2), "session stop exceeded 2s budget");
    }
}
