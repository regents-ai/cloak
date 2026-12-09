//! Pre-warmed, SHA-256-pinned Kohaku/RAILGUN circuit artifact cache and
//! loopback artifact server.
//!
//! By default Kohaku fetches circuit files on demand from `raw.githubusercontent.com`
//! right before proving, which leaks the exact transaction shape (`01x02`, `02x03`, ...)
//! and timestamp. This module pre-fetches all common RAILGUN + POI circuits upfront
//! (over Tor when Tor is active), pins every `.br` file against its exact SHA-256
//! digest from commit `98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d`, stores them with
//! `0o700`/`0o600` permissions, and serves them locally over `127.0.0.1` after
//! re-verifying SHA-256 on every read.

use std::{
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rand::RngExt;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

use crate::{
    http,
    protocol::{ArtifactStatus, Code, Failure, Progress},
    session::Report,
    state::csw2,
    sync_cache::SyncCacheV2Store,
};

/// Pinned upstream Kohaku artifact commit (matching `kohaku-railgun` `RemoteArtifactLoader::default`).
pub const UPSTREAM_BASE_URL: &str = "https://raw.githubusercontent.com/kassandraoftroy/kohaku-artifacts/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts";

#[derive(Clone, Copy)]
pub struct PinnedArtifact {
    pub path: &'static str,
    pub size: usize,
    pub sha256: &'static str,
}

const fn pin(path: &'static str, size: usize, sha256: &'static str) -> PinnedArtifact {
    PinnedArtifact { path, size, sha256 }
}

/// Core transact (`01x01`..`03x03`, covering self-broadcast and 3-output gasless
/// broadcaster transactions) + both POI circuits (`poi/03x03`, `poi/13x13`).
pub const PINNED_ARTIFACTS: &[PinnedArtifact] = &[
    pin("railgun/01x01/wasm.br", 895_378, "00ac8c66483cd1c499e43005f11aa576bd26f6ada9121ded574acc4e06c799a0"),
    pin("railgun/01x01/proving_key.bin.br", 3_241_389, "3b8f3232df3d811cec125ea496398cf2e519b74dbd1065f11af710b81131305c"),
    pin("railgun/01x01/matrices.bin.br", 157_040, "a0b9dc56fc52ee95efae873983383291e4523f0e144aaf83727ba50390a3e1f7"),
    pin("railgun/01x02/wasm.br", 891_957, "10b8b9fa85df383f16b756094ead008e3c0e1ae728543c99ba40e51b4589f00d"),
    pin("railgun/01x02/proving_key.bin.br", 3_341_841, "67d71aab9494ef9458ab1a411e41d464cac569e486d300d1bebf6b063eca025f"),
    pin("railgun/01x02/matrices.bin.br", 141_046, "19168a0d3a23017a831d6987db70d18e69b5c46cbbfe5aa7222635517913df8e"),
    pin("railgun/01x03/wasm.br", 897_691, "dd2b93b9845e7b7f68c96b13f78580cba7fc652f350f7e87a4b7a6f357e7961e"),
    pin("railgun/01x03/proving_key.bin.br", 3_444_663, "f137709f89cd78c0b887458693f993ac486159b66869a80ea1af0eb71647084d"),
    pin("railgun/01x03/matrices.bin.br", 174_302, "08210baa4d27a8c28aa3c1d0b5a980ac11bb5653a9e95cd71e00d958e0b9b17d"),
    pin("railgun/02x01/wasm.br", 896_553, "7e7779753b77636c5b6cd4c0de10dbcebd9f4dc6f130277b2300249dde63e6c3"),
    pin("railgun/02x01/proving_key.bin.br", 4_390_299, "f1aa32a2d2fee8f109f8cc718de28acf3c1c59e599de0133f935e265c37012fd"),
    pin("railgun/02x01/matrices.bin.br", 162_957, "498e7bdbd4626de539409bc0e9da67fd29c4fe549d2ef7da3c6dc1f842e15099"),
    pin("railgun/02x02/wasm.br", 901_910, "6b13198e49d5c92df395e8b8fc0467ddce6aa64d4108df619519b89b75e90f97"),
    pin("railgun/02x02/proving_key.bin.br", 4_481_699, "659938621df969f3418b96eafe49897632c413e1abec88052dc56ed38a9613f6"),
    pin("railgun/02x02/matrices.bin.br", 196_536, "44906077af17b43c1d1bf187b16e9b7dc1ddabe4768efd78bf89a60fbd1bee72"),
    pin("railgun/02x03/wasm.br", 917_132, "622b156a8521a07d7c63b5e6c9cf4852ad77624cd3a395d51ef80f9b0d2315d9"),
    pin("railgun/02x03/proving_key.bin.br", 4_583_038, "d87e4588846790a4262006a55940fe46e57d565a664a318a34ba89d85dcde593"),
    pin("railgun/02x03/matrices.bin.br", 206_301, "f2b23d38da0955fa53b1bcf5fafc81d553fdbe7adc55f36abd952f439871cc1d"),
    pin("railgun/03x01/wasm.br", 914_507, "0573cda13a85604080d472591a64e3701ce70f4221ac020b2556b414f469c339"),
    pin("railgun/03x01/proving_key.bin.br", 6_567_901, "6b12a29ad2e1ffe9b43a2bf7f8e47a9a8e095801d94d338aca78bdfad903c885"),
    pin("railgun/03x01/matrices.bin.br", 220_353, "96ba7ef92727c270fe164613d46c3096980ba42a4198adea76cd8f79626ad0d2"),
    pin("railgun/03x02/wasm.br", 907_288, "175bb57e99e5bc91df7262edd1a1fa982d2f4f3e3d3a34e04b1152894c5cd70c"),
    pin("railgun/03x02/proving_key.bin.br", 6_669_163, "4049ef8d549ef2ee7b6b9410599a837681927b87ae41eb557557b1e2e1fc3436"),
    pin("railgun/03x02/matrices.bin.br", 227_929, "536063b69fc0fa3b241d1b120743cc6d5ee9618c2ed6c6f6ba3130612dec3f23"),
    pin("railgun/03x03/wasm.br", 907_213, "4833c05308c166d8ac84a75ab9385dc70ec30b0b6a95661c8ac7b40bd1cb57af"),
    pin("railgun/03x03/proving_key.bin.br", 6_768_680, "e27ba3d70a203e4d489451c4277ec0a657349a930ac03f5258413d8823fd41b4"),
    pin("railgun/03x03/matrices.bin.br", 237_236, "19f522cb856101a1538431e9e43218595c6b8e1b3f40ee53331690e518bf6260"),
    pin("railgun/poi/03x03/wasm.br", 921_691, "ff916dc7a95e593b70d0bdf6626bcba1104a22f33298fc1a2a64936325197493"),
    pin("railgun/poi/03x03/proving_key.bin.br", 7_470_379, "dcb2f6e793fe47a8e32ba457085834dc11aebaab3336783fb9af592b7455b7c9"),
    pin("railgun/poi/03x03/matrices.bin.br", 389_549, "0d306640d3e6783921facfb60bc01dfe20da5b86fc15258c07d85de0407da347"),
    pin("railgun/poi/13x13/wasm.br", 994_825, "96c8231557e0f990b0e6cb18fc45dae43f72c7d4c5638fd02753af7c80c2522a"),
    pin("railgun/poi/13x13/proving_key.bin.br", 27_871_160, "c676d692f4c6b15828ba55318f4ea905e2027a631b90befb7c5900911338bc9a"),
    pin("railgun/poi/13x13/matrices.bin.br", 900_123, "591a1853808f7e67c787e4b7531ce330b49e16cb7b540da402dce5ed89751b35"),
];

/// Default circuits pre-warmed by `prewarm`: covers single/double-input self-broadcast,
/// 3-output gasless broadcaster sends/unshields, and the standard 3x3 POI circuit.
pub const DEFAULT_PREWARM_CIRCUITS: &[&str] = &[
    "railgun/01x01",
    "railgun/01x02",
    "railgun/01x03",
    "railgun/02x01",
    "railgun/02x02",
    "railgun/02x03",
    "railgun/poi/03x03",
];

pub fn find_pin(rel_path: &str) -> Option<PinnedArtifact> {
    PINNED_ARTIFACTS
        .iter()
        .copied()
        .find(|entry| entry.path == rel_path)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

pub fn verify_bytes(pin: PinnedArtifact, bytes: &[u8]) -> Result<(), Failure> {
    if bytes.len() != pin.size || sha256_hex(bytes) != pin.sha256 {
        return Err(Failure::new(
            Code::StateUnreadable,
            "A cached proving file failed integrity verification.",
            "artifact sha256",
        ));
    }
    Ok(())
}

/// Owner-only artifact store (`0o700` dirs, `0o600` files) under `<state_dir>/artifacts`.
#[derive(Clone)]
pub struct ArtifactStore {
    root: PathBuf,
    upstream_base_url: String,
    require_prewarmed: bool,
}

impl ArtifactStore {
    pub fn new(state_directory: &Path, require_prewarmed: bool) -> Result<Self, Failure> {
        let root = state_directory.join("artifacts");
        csw2::prepare_owner_dir(&root, "artifact folder")?;
        Ok(Self {
            root,
            upstream_base_url: UPSTREAM_BASE_URL.to_owned(),
            require_prewarmed,
        })
    }

    #[cfg(test)]
    pub fn with_upstream(
        state_directory: &Path,
        upstream_base_url: String,
        require_prewarmed: bool,
    ) -> Result<Self, Failure> {
        let mut store = Self::new(state_directory, require_prewarmed)?;
        store.upstream_base_url = upstream_base_url.trim_end_matches('/').to_owned();
        Ok(store)
    }

    pub fn local_path(&self, rel_path: &str) -> Option<PathBuf> {
        // Only serve paths that exist verbatim in our pinned manifest (zero path traversal).
        let pin = find_pin(rel_path)?;
        Some(self.root.join(pin.path))
    }

    /// Reads an artifact from disk and verifies its exact SHA-256 digest before returning.
    pub fn read_verified(&self, rel_path: &str) -> Result<Option<Vec<u8>>, Failure> {
        let Some(pin) = find_pin(rel_path) else {
            return Err(Failure::invalid_request(
                "Unknown proving artifact.",
                "artifact path",
            ));
        };
        let path = self.root.join(pin.path);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(Failure::new(
                    Code::StateUnreadable,
                    "A cached proving file could not be read.",
                    "artifact read",
                ));
            }
        };
        verify_bytes(pin, &bytes)?;
        Ok(Some(bytes))
    }

    /// Actively re-hashes every cached pinned `.br` circuit file on disk against
    /// `PINNED_ARTIFACTS`, returning `(verified_files, total_pinned_files, tampered_paths)`.
    pub fn verify_all_cached(&self) -> (usize, usize, Vec<String>) {
        let mut verified = 0usize;
        let mut tampered = Vec::new();
        for pin in PINNED_ARTIFACTS {
            let path = self.root.join(pin.path);
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            if bytes.len() == pin.size && sha256_hex(&bytes) == pin.sha256 {
                verified += 1;
            } else {
                tampered.push(pin.path.to_owned());
            }
        }
        (verified, PINNED_ARTIFACTS.len(), tampered)
    }

    /// Writes verified artifact bytes atomically with `0o600` permissions.
    pub fn write_verified(&self, pin: PinnedArtifact, bytes: &[u8]) -> Result<(), Failure> {
        verify_bytes(pin, bytes)?;
        let target = self.root.join(pin.path);
        if let Some(parent) = target.parent() {
            csw2::prepare_owner_dir(parent, "artifact folder")?;
        }
        csw2::write_atomic(&target, bytes, "artifact write")
    }

    /// Fetches a single pinned artifact from upstream over the hardened client, verifies
    /// its SHA-256 digest, and persists it atomically (`0o600`).
    pub async fn fetch_and_pin(&self, rel_path: &str) -> Result<Vec<u8>, Failure> {
        let pin = find_pin(rel_path).ok_or_else(|| {
            Failure::invalid_request("That proving file is not in the pinned manifest.", "artifact")
        })?;
        match self.read_verified(pin.path) {
            Ok(Some(cached)) => return Ok(cached),
            Ok(None) => {}
            Err(_) => {
                // Self-heal corrupted or truncated cached artifact by removing it and refetching verified bytes.
                let path = self.root.join(pin.path);
                let _ = fs::remove_file(&path);
            }
        }
        let dl_err = |place| Failure::new(Code::Network, "The proving files could not be downloaded.", place);
        let client = http::build_client("artifacts", Duration::from_secs(120))?;
        let url = format!("{}/{}", self.upstream_base_url, pin.path);
        let resp = client.get(&url).send().await.map_err(|_| dl_err("artifact download"))?;
        if !resp.status().is_success() {
            return Err(dl_err("artifact status"));
        }
        let bytes = resp.bytes().await.map_err(|_| dl_err("artifact body"))?;
        self.write_verified(pin, &bytes)?;
        Ok(bytes.to_vec())
    }

    /// Pre-warms all requested circuits (defaulting to [`DEFAULT_PREWARM_CIRCUITS`]),
    /// verifying SHA-256 on every file and streaming progress lines.
    pub async fn prewarm(
        &self,
        circuits: Option<&[String]>,
        report: &Report,
    ) -> Result<ArtifactStatus, Failure> {
        let wanted: Vec<&str> = match circuits {
            Some(list) if !list.is_empty() => list.iter().map(String::as_str).collect(),
            _ => DEFAULT_PREWARM_CIRCUITS.to_vec(),
        };
        let files: Vec<PinnedArtifact> = PINNED_ARTIFACTS
            .iter()
            .copied()
            .filter(|entry| {
                wanted
                    .iter()
                    .any(|circuit| entry.path.starts_with(&format!("{circuit}/")))
            })
            .collect();
        let total = files.len() as u64;
        for (idx, pin) in files.iter().enumerate() {
            let circuit = pin
                .path
                .rsplit_once('/')
                .map_or(pin.path, |(dir, _)| dir)
                .to_owned();
            report(Progress::Artifact {
                circuit,
                done: idx as u64,
                total,
            });
            let _ = self.fetch_and_pin(pin.path).await?;
        }
        report(Progress::Artifact {
            circuit: "done".to_owned(),
            done: total,
            total,
        });
        Ok(self.status())
    }

    /// Summarizes which default circuits are present and SHA-256 verified on disk.
    pub fn status(&self) -> ArtifactStatus {
        let mut cached = Vec::new();
        let mut missing = Vec::new();
        for &circuit in DEFAULT_PREWARM_CIRCUITS {
            let prefix = format!("{circuit}/");
            let entries: Vec<PinnedArtifact> = PINNED_ARTIFACTS
                .iter()
                .copied()
                .filter(|entry| entry.path.starts_with(&prefix))
                .collect();
            let all_ok = !entries.is_empty()
                && entries
                    .iter()
                    .all(|entry| matches!(self.read_verified(entry.path), Ok(Some(_))));
            if all_ok {
                cached.push(circuit.to_owned());
            } else {
                missing.push(circuit.to_owned());
            }
        }
        let ready = missing.is_empty();
        ArtifactStatus {
            ready,
            cached_circuits: cached,
            missing_circuits: missing,
            pinned_commit: "98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d".to_owned(),
        }
    }
}

/// Maximum request body accepted by the authenticated Kohaku loopback relay (4 MiB).
const MAX_RELAY_REQUEST_BYTES: usize = 4 * 1024 * 1024;
/// Maximum response body forwarded back by the authenticated Kohaku loopback relay (32 MiB).
const MAX_RELAY_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum HTTP header block read on a loopback connection (16 KiB).
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
/// Per-read timeout on loopback artifact/relay sockets to prevent wedged handler tasks.
const LOOPBACK_READ_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Default)]
struct RelayConfig {
    token: String,
    subsquid_endpoint: Option<String>,
    poi_endpoint: Option<String>,
    sync_cache: Option<(Arc<SyncCacheV2Store>, u64)>,
}

/// In-process loopback HTTP/1.1 server passed to `RailgunBuilder::with_artifact_base_url`
/// and (on live POI networks) to `SubsquidSyncer` / `PoiProvider`.
/// - `GET /<pinned-artifact>` serves SHA-256-verified cached artifacts with zero outbound calls.
/// - `GET /_cloak_relay/<128-bit-token>/sync-cache/<path>` serves locally verified
///   `sync-cache-v2` snapshot objects re-hashed on every read with zero outbound traffic.
/// - `POST /_cloak_relay/<128-bit-token>/{subsquid,poi}` forwards Kohaku GraphQL / JSON-RPC
///   traffic strictly to pinned upstream endpoints via a fresh `crate::http::build_client(...)`
///   (`Resumption::disabled()`, `pool_max_idle_per_host(0)`, `redirect::Policy::none()`,
///   `referer(false)`, and per-request `IsolateSOCKSAuth` scope tagging), all inside the single
///   macOS Seatbelt-allowed `CLOAK_WALLET_ARTIFACT_PORT` loopback port.
pub struct ArtifactServer {
    base_url: String,
    subsquid_relay_url: Option<String>,
    poi_relay_url: Option<String>,
    sync_cache_relay_url: Option<String>,
    task: JoinHandle<()>,
    handlers: Arc<std::sync::Mutex<Vec<tokio::task::AbortHandle>>>,
}

impl ArtifactServer {
    pub async fn start(store: ArtifactStore) -> Result<Self, Failure> {
        Self::start_with_relay(store, None, None).await
    }

    pub async fn start_with_relay(
        store: ArtifactStore,
        subsquid_endpoint: Option<String>,
        poi_endpoint: Option<String>,
    ) -> Result<Self, Failure> {
        Self::start_with_relay_and_sync_cache(store, subsquid_endpoint, poi_endpoint, None).await
    }

    pub async fn start_with_relay_and_sync_cache(
        store: ArtifactStore,
        subsquid_endpoint: Option<String>,
        poi_endpoint: Option<String>,
        sync_cache: Option<(SyncCacheV2Store, u64)>,
    ) -> Result<Self, Failure> {
        let port_hint = std::env::var("CLOAK_WALLET_ARTIFACT_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(0);
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port_hint));
        let listener = if port_hint != 0 {
            let sock = tokio::net::TcpSocket::new_v4()
                .map_err(|_| Failure::internal("artifact server socket"))?;
            let _ = sock.set_reuseaddr(true);
            sock.bind(addr)
                .map_err(|_| Failure::internal("artifact server bind"))?;
            sock.listen(64)
                .map_err(|_| Failure::internal("artifact server listen"))?
        } else {
            TcpListener::bind(addr)
                .await
                .map_err(|_| Failure::internal("artifact server bind"))?
        };
        let port = listener
            .local_addr()
            .map_err(|_| Failure::internal("artifact server addr"))?
            .port();
        let base_url = format!("http://127.0.0.1:{port}");
        let token_bytes: [u8; 16] = rand::rng().random();
        let token = hex::encode(token_bytes);
        let subsquid_endpoint = subsquid_endpoint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let poi_endpoint = poi_endpoint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let subsquid_relay_url = subsquid_endpoint
            .as_ref()
            .map(|_| format!("{base_url}/_cloak_relay/{token}/subsquid"));
        let poi_relay_url = poi_endpoint
            .as_ref()
            .map(|_| format!("{base_url}/_cloak_relay/{token}/poi"));
        let sync_cache_relay_url = sync_cache
            .as_ref()
            .map(|_| format!("{base_url}/_cloak_relay/{token}/sync-cache"));
        let sync_cache = sync_cache.map(|(s, cid)| (Arc::new(s), cid));

        let relay = Arc::new(RelayConfig {
            token,
            subsquid_endpoint,
            poi_endpoint,
            sync_cache,
        });
        let store = Arc::new(store);
        let handlers: Arc<std::sync::Mutex<Vec<tokio::task::AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let accept_handlers = Arc::clone(&handlers);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let store = Arc::clone(&store);
                let relay = Arc::clone(&relay);
                let handle = tokio::spawn(async move {
                    let _ = handle_connection(stream, store, relay).await;
                });
                if let Ok(mut list) = accept_handlers.lock() {
                    list.retain(|h| !h.is_finished());
                    list.push(handle.abort_handle());
                }
            }
        });
        Ok(Self {
            base_url,
            subsquid_relay_url,
            poi_relay_url,
            sync_cache_relay_url,
            task,
            handlers,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn subsquid_relay_url(&self) -> Option<&str> {
        self.subsquid_relay_url.as_deref()
    }

    pub fn poi_relay_url(&self) -> Option<&str> {
        self.poi_relay_url.as_deref()
    }

    pub fn sync_cache_relay_url(&self) -> Option<&str> {
        self.sync_cache_relay_url.as_deref()
    }
}

impl Drop for ArtifactServer {
    fn drop(&mut self) {
        self.task.abort();
        if let Ok(mut list) = self.handlers.lock() {
            for handle in list.drain(..) {
                handle.abort();
            }
        }
    }
}

async fn read_with_timeout(stream: &mut TcpStream, buf: &mut [u8]) -> std::io::Result<usize> {
    tokio::time::timeout(LOOPBACK_READ_TIMEOUT, stream.read(buf))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "loopback socket read timed out"))?
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn classify_poi_scope(body: &[u8]) -> &'static str {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
        return "poi-sync";
    };
    let is_submit = |obj: &serde_json::Value| {
        obj.get("method")
            .and_then(|m| m.as_str())
            .is_some_and(|m| m.to_ascii_lowercase().contains("submit"))
    };
    if is_submit(&val) {
        return "poi-submit";
    }
    if let Some(arr) = val.as_array()
        && arr.iter().any(is_submit)
    {
        return "poi-submit";
    }
    "poi-sync"
}

async fn read_chunked_body(
    stream: &mut TcpStream,
    initial: &[u8],
    max_bytes: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut raw = initial.to_vec();
    let mut decoded = Vec::new();
    let mut cursor = 0usize;
    loop {
        while find_subslice_crlf(&raw[cursor..]).is_none() {
            let mut chunk = [0u8; 4096];
            let n = read_with_timeout(stream, &mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            raw.extend_from_slice(&chunk[..n]);
            if raw.len() > max_bytes.saturating_add(64 * 1024) {
                return Ok(None);
            }
        }
        let rel_crlf = find_subslice_crlf(&raw[cursor..]).expect("crlf checked");
        let size_line = String::from_utf8_lossy(&raw[cursor..cursor + rel_crlf]);
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            return Ok(None);
        };
        cursor += rel_crlf + 2;
        if chunk_len == 0 {
            return Ok(Some(decoded));
        }
        if decoded.len().saturating_add(chunk_len) > max_bytes {
            return Ok(None);
        }
        while raw.len() < cursor + chunk_len + 2 {
            let mut chunk = [0u8; 4096];
            let n = read_with_timeout(stream, &mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            raw.extend_from_slice(&chunk[..n]);
            if raw.len() > max_bytes.saturating_add(64 * 1024) {
                return Ok(None);
            }
        }
        decoded.extend_from_slice(&raw[cursor..cursor + chunk_len]);
        cursor += chunk_len + 2;
    }
}

fn find_subslice_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

async fn handle_connection(
    mut stream: TcpStream,
    store: Arc<ArtifactStore>,
    relay: Arc<RelayConfig>,
) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity(2048);
    let header_end = loop {
        let mut tmp = [0u8; 2048];
        let n = read_with_timeout(&mut stream, &mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        raw.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_header_end(&raw) {
            break pos;
        }
        if raw.len() > MAX_HTTP_HEADER_BYTES {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                None,
                b"",
            )
            .await;
        }
    };

    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let Some(first_line) = lines.next() else {
        return write_response(&mut stream, "400 Bad Request", None, b"").await;
    };
    let mut parts = first_line.split_whitespace();
    let (Some(method), Some(raw_path)) = (parts.next(), parts.next()) else {
        return write_response(&mut stream, "400 Bad Request", None, b"").await;
    };

    if method == "GET" {
        let path_only = raw_path.split('?').next().unwrap_or(raw_path);
        let sync_cache_prefix = format!("/_cloak_relay/{}/sync-cache/", relay.token);
        if let Some(cache_rel) = path_only.strip_prefix(&sync_cache_prefix) {
            let Some((ref cache_store, chain_id)) = relay.sync_cache else {
                return write_response(&mut stream, "404 Not Found", None, b"").await;
            };
            return match cache_store.read_verified_by_path(chain_id, cache_rel) {
                Ok(Some(bytes)) => {
                    write_response(&mut stream, "200 OK", Some("application/octet-stream"), &bytes)
                        .await
                }
                Ok(None) => write_response(&mut stream, "404 Not Found", None, b"").await,
                Err(_) => {
                    write_response(&mut stream, "500 Internal Server Error", None, b"").await
                }
            };
        }

        let rel_path = path_only.trim_start_matches('/');
        if find_pin(rel_path).is_none() {
            // Strictly reject any unpinned or traversal path.
            return write_response(&mut stream, "404 Not Found", None, b"").await;
        }

        return match store.read_verified(rel_path) {
            Ok(Some(bytes)) => write_response(&mut stream, "200 OK", None, &bytes).await,
            Ok(None) if !store.require_prewarmed => match store.fetch_and_pin(rel_path).await {
                Ok(bytes) => write_response(&mut stream, "200 OK", None, &bytes).await,
                Err(_) => write_response(&mut stream, "502 Bad Gateway", None, b"").await,
            },
            Ok(None) => write_response(&mut stream, "404 Not Found", None, b"").await,
            Err(_) => write_response(&mut stream, "500 Internal Server Error", None, b"").await,
        };
    }

    if method != "POST" {
        return write_response(&mut stream, "405 Method Not Allowed", None, b"").await;
    }

    // Authenticated Kohaku loopback relay: POST /_cloak_relay/<token>/{subsquid,poi}
    let path_only = raw_path.split('?').next().unwrap_or(raw_path);
    let subsquid_path = format!("/_cloak_relay/{}/subsquid", relay.token);
    let poi_path = format!("/_cloak_relay/{}/poi", relay.token);
    let (is_poi, upstream_url) = if path_only == subsquid_path {
        let Some(ref url) = relay.subsquid_endpoint else {
            return write_response(&mut stream, "404 Not Found", None, b"").await;
        };
        (false, url.clone())
    } else if path_only == poi_path {
        let Some(ref url) = relay.poi_endpoint else {
            return write_response(&mut stream, "404 Not Found", None, b"").await;
        };
        (true, url.clone())
    } else {
        return write_response(&mut stream, "404 Not Found", None, b"").await;
    };

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut content_type = "application/json".to_owned();
    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            content_length = val.trim().parse::<usize>().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && val.to_ascii_lowercase().contains("chunked")
        {
            is_chunked = true;
        } else if name.eq_ignore_ascii_case("content-type") {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed.len() <= 128 && !trimmed.contains(['\r', '\n']) {
                content_type = trimmed.to_owned();
            }
        }
    }

    let body_start = header_end + 4;
    let body = if is_chunked {
        let Some(decoded) =
            read_chunked_body(&mut stream, &raw[body_start..], MAX_RELAY_REQUEST_BYTES).await?
        else {
            return write_response(&mut stream, "400 Bad Request", None, b"").await;
        };
        decoded
    } else {
        let len = content_length.unwrap_or(0);
        if len > MAX_RELAY_REQUEST_BYTES {
            return write_response(&mut stream, "413 Payload Too Large", None, b"").await;
        }
        let mut body = raw[body_start..].to_vec();
        while body.len() < len {
            let mut chunk = vec![0u8; (len - body.len()).min(16_384)];
            let n = read_with_timeout(&mut stream, &mut chunk).await?;
            if n == 0 {
                return write_response(&mut stream, "400 Bad Request", None, b"").await;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
        body
    };

    let scope = if is_poi {
        classify_poi_scope(&body)
    } else {
        "subsquid-sync"
    };
    let Ok(client) = http::build_client(scope, Duration::from_secs(30)) else {
        return write_response(&mut stream, "502 Bad Gateway", None, b"").await;
    };
    let Ok(mut resp) = client
        .post(&upstream_url)
        .header("content-type", content_type)
        .body(body)
        .send()
        .await
    else {
        return write_response(&mut stream, "502 Bad Gateway", None, b"").await;
    };

    let status_code = resp.status();
    let status_line = format!(
        "{} {}",
        status_code.as_u16(),
        status_code.canonical_reason().unwrap_or("OK")
    );
    let resp_ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.contains(['\r', '\n']))
        .map(str::to_owned);

    let mut resp_body = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if resp_body.len().saturating_add(chunk.len()) > MAX_RELAY_RESPONSE_BYTES {
            return write_response(&mut stream, "502 Bad Gateway", None, b"").await;
        }
        resp_body.extend_from_slice(&chunk);
    }

    write_response(&mut stream, &status_line, resp_ct.as_deref(), &resp_body).await
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    let ct_header = content_type.map(|ct| format!("Content-Type: {ct}\r\n")).unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {status}\r\n{ct_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tampered_artifact_bytes_are_rejected() {
        let pin = PINNED_ARTIFACTS[0];
        let bad = vec![0u8; pin.size];
        assert!(verify_bytes(pin, &bad).is_err());
    }

    #[test]
    fn path_traversal_is_not_in_pinned_manifest() {
        assert!(find_pin("../etc/passwd").is_none());
        assert!(find_pin("railgun/01x01/../../secret").is_none());
        assert!(find_pin("railgun/01x01/wasm.br").is_some());
        assert!(find_pin("railgun/poi/03x03/wasm.br").is_some());
    }

    #[test]
    fn poi_relay_scope_separates_submit_from_sync() {
        assert_eq!(
            classify_poi_scope(
                br#"{"jsonrpc":"2.0","method":"ppoi_poi_merkletree_leaves","id":1}"#
            ),
            "poi-sync"
        );
        assert_eq!(
            classify_poi_scope(
                br#"{"jsonrpc":"2.0","method":"ppoi_submit_transact_proof","id":2}"#
            ),
            "poi-submit"
        );
        assert_eq!(
            classify_poi_scope(
                br#"[{"jsonrpc":"2.0","method":"ppoi_validated_txid"},{"jsonrpc":"2.0","method":"ppoi_submit_legacy_transact_proof"}]"#
            ),
            "poi-submit"
        );
    }

    #[tokio::test]
    async fn authenticated_loopback_relay_enforces_token_and_forwards_post() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream.local_addr().unwrap().port();
        let up_task = tokio::spawn(async move {
            let (mut sock, _) = upstream.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = br#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.write_all(body).await.unwrap();
        });

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "cloak-artifact-relay-test-{}-{nanos}",
            std::process::id()
        ));
        let store = ArtifactStore::new(&dir, true).unwrap();
        let server = ArtifactServer::start_with_relay(
            store,
            None,
            Some(format!("http://127.0.0.1:{up_port}")),
        )
        .await
        .unwrap();

        let client = alloy::transports::http::reqwest::Client::new();
        // Wrong token must be rejected with 404.
        let wrong = client
            .post(format!(
                "{}/_cloak_relay/00000000000000000000000000000000/poi",
                server.base_url()
            ))
            .body(r#"{"jsonrpc":"2.0","method":"ppoi_poi_merkletree_leaves","id":1}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status().as_u16(), 404);

        // Valid authenticated relay URL forwards cleanly through http::build_client.
        let poi_url = server.poi_relay_url().unwrap();
        let ok = client
            .post(poi_url)
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","method":"ppoi_poi_merkletree_leaves","id":1}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status().as_u16(), 200);
        let text = ok.text().await.unwrap();
        assert!(text.contains("\"ok\":true"));

        up_task.await.unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn artifact_server_drop_aborts_idle_connection_handlers() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "cloak-artifact-drop-test-{}-{nanos}",
            std::process::id()
        ));
        let store = ArtifactStore::new(&dir, true).unwrap();
        let server = ArtifactServer::start(store).await.unwrap();
        let addr = server
            .base_url()
            .strip_prefix("http://")
            .unwrap()
            .to_owned();
        let mut idle_conn = tokio::net::TcpStream::connect(&addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(server);
        let mut buf = [0u8; 16];
        let n = tokio::time::timeout(Duration::from_secs(2), idle_conn.read(&mut buf))
            .await
            .expect("peer should observe EOF quickly on ArtifactServer::Drop")
            .unwrap();
        assert_eq!(n, 0);
        let _ = fs::remove_dir_all(dir);
    }
}
