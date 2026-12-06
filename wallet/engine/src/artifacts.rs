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
    fs::{self, File, OpenOptions},
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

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
};

/// Pinned upstream Kohaku artifact commit (matching `kohaku-railgun` `RemoteArtifactLoader::default`).
pub const UPSTREAM_BASE_URL: &str = "https://raw.githubusercontent.com/kassandraoftroy/kohaku-artifacts/98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d/artifacts";

#[derive(Clone, Copy)]
pub struct PinnedArtifact {
    pub path: &'static str,
    pub size: usize,
    pub sha256: &'static str,
}

/// Core transact (`01x01`..`03x03`, covering self-broadcast and 3-output gasless
/// broadcaster transactions) + both POI circuits (`poi/03x03`, `poi/13x13`).
pub const PINNED_ARTIFACTS: &[PinnedArtifact] = &[
    PinnedArtifact {
        path: "railgun/01x01/wasm.br",
        size: 895_378,
        sha256: "00ac8c66483cd1c499e43005f11aa576bd26f6ada9121ded574acc4e06c799a0",
    },
    PinnedArtifact {
        path: "railgun/01x01/proving_key.bin.br",
        size: 3_241_389,
        sha256: "3b8f3232df3d811cec125ea496398cf2e519b74dbd1065f11af710b81131305c",
    },
    PinnedArtifact {
        path: "railgun/01x01/matrices.bin.br",
        size: 157_040,
        sha256: "a0b9dc56fc52ee95efae873983383291e4523f0e144aaf83727ba50390a3e1f7",
    },
    PinnedArtifact {
        path: "railgun/01x02/wasm.br",
        size: 891_957,
        sha256: "10b8b9fa85df383f16b756094ead008e3c0e1ae728543c99ba40e51b4589f00d",
    },
    PinnedArtifact {
        path: "railgun/01x02/proving_key.bin.br",
        size: 3_341_841,
        sha256: "67d71aab9494ef9458ab1a411e41d464cac569e486d300d1bebf6b063eca025f",
    },
    PinnedArtifact {
        path: "railgun/01x02/matrices.bin.br",
        size: 141_046,
        sha256: "19168a0d3a23017a831d6987db70d18e69b5c46cbbfe5aa7222635517913df8e",
    },
    PinnedArtifact {
        path: "railgun/01x03/wasm.br",
        size: 897_691,
        sha256: "dd2b93b9845e7b7f68c96b13f78580cba7fc652f350f7e87a4b7a6f357e7961e",
    },
    PinnedArtifact {
        path: "railgun/01x03/proving_key.bin.br",
        size: 3_444_663,
        sha256: "f137709f89cd78c0b887458693f993ac486159b66869a80ea1af0eb71647084d",
    },
    PinnedArtifact {
        path: "railgun/01x03/matrices.bin.br",
        size: 174_302,
        sha256: "08210baa4d27a8c28aa3c1d0b5a980ac11bb5653a9e95cd71e00d958e0b9b17d",
    },
    PinnedArtifact {
        path: "railgun/02x01/wasm.br",
        size: 896_553,
        sha256: "7e7779753b77636c5b6cd4c0de10dbcebd9f4dc6f130277b2300249dde63e6c3",
    },
    PinnedArtifact {
        path: "railgun/02x01/proving_key.bin.br",
        size: 4_390_299,
        sha256: "f1aa32a2d2fee8f109f8cc718de28acf3c1c59e599de0133f935e265c37012fd",
    },
    PinnedArtifact {
        path: "railgun/02x01/matrices.bin.br",
        size: 162_957,
        sha256: "498e7bdbd4626de539409bc0e9da67fd29c4fe549d2ef7da3c6dc1f842e15099",
    },
    PinnedArtifact {
        path: "railgun/02x02/wasm.br",
        size: 901_910,
        sha256: "6b13198e49d5c92df395e8b8fc0467ddce6aa64d4108df619519b89b75e90f97",
    },
    PinnedArtifact {
        path: "railgun/02x02/proving_key.bin.br",
        size: 4_481_699,
        sha256: "659938621df969f3418b96eafe49897632c413e1abec88052dc56ed38a9613f6",
    },
    PinnedArtifact {
        path: "railgun/02x02/matrices.bin.br",
        size: 196_536,
        sha256: "44906077af17b43c1d1bf187b16e9b7dc1ddabe4768efd78bf89a60fbd1bee72",
    },
    PinnedArtifact {
        path: "railgun/02x03/wasm.br",
        size: 917_132,
        sha256: "622b156a8521a07d7c63b5e6c9cf4852ad77624cd3a395d51ef80f9b0d2315d9",
    },
    PinnedArtifact {
        path: "railgun/02x03/proving_key.bin.br",
        size: 4_583_038,
        sha256: "d87e4588846790a4262006a55940fe46e57d565a664a318a34ba89d85dcde593",
    },
    PinnedArtifact {
        path: "railgun/02x03/matrices.bin.br",
        size: 206_301,
        sha256: "f2b23d38da0955fa53b1bcf5fafc81d553fdbe7adc55f36abd952f439871cc1d",
    },
    PinnedArtifact {
        path: "railgun/03x01/wasm.br",
        size: 914_507,
        sha256: "0573cda13a85604080d472591a64e3701ce70f4221ac020b2556b414f469c339",
    },
    PinnedArtifact {
        path: "railgun/03x01/proving_key.bin.br",
        size: 6_567_901,
        sha256: "6b12a29ad2e1ffe9b43a2bf7f8e47a9a8e095801d94d338aca78bdfad903c885",
    },
    PinnedArtifact {
        path: "railgun/03x01/matrices.bin.br",
        size: 220_353,
        sha256: "96ba7ef92727c270fe164613d46c3096980ba42a4198adea76cd8f79626ad0d2",
    },
    PinnedArtifact {
        path: "railgun/03x02/wasm.br",
        size: 907_288,
        sha256: "175bb57e99e5bc91df7262edd1a1fa982d2f4f3e3d3a34e04b1152894c5cd70c",
    },
    PinnedArtifact {
        path: "railgun/03x02/proving_key.bin.br",
        size: 6_669_163,
        sha256: "4049ef8d549ef2ee7b6b9410599a837681927b87ae41eb557557b1e2e1fc3436",
    },
    PinnedArtifact {
        path: "railgun/03x02/matrices.bin.br",
        size: 227_929,
        sha256: "536063b69fc0fa3b241d1b120743cc6d5ee9618c2ed6c6f6ba3130612dec3f23",
    },
    PinnedArtifact {
        path: "railgun/03x03/wasm.br",
        size: 907_213,
        sha256: "4833c05308c166d8ac84a75ab9385dc70ec30b0b6a95661c8ac7b40bd1cb57af",
    },
    PinnedArtifact {
        path: "railgun/03x03/proving_key.bin.br",
        size: 6_768_680,
        sha256: "e27ba3d70a203e4d489451c4277ec0a657349a930ac03f5258413d8823fd41b4",
    },
    PinnedArtifact {
        path: "railgun/03x03/matrices.bin.br",
        size: 237_236,
        sha256: "19f522cb856101a1538431e9e43218595c6b8e1b3f40ee53331690e518bf6260",
    },
    PinnedArtifact {
        path: "railgun/poi/03x03/wasm.br",
        size: 921_691,
        sha256: "ff916dc7a95e593b70d0bdf6626bcba1104a22f33298fc1a2a64936325197493",
    },
    PinnedArtifact {
        path: "railgun/poi/03x03/proving_key.bin.br",
        size: 7_470_379,
        sha256: "dcb2f6e793fe47a8e32ba457085834dc11aebaab3336783fb9af592b7455b7c9",
    },
    PinnedArtifact {
        path: "railgun/poi/03x03/matrices.bin.br",
        size: 389_549,
        sha256: "0d306640d3e6783921facfb60bc01dfe20da5b86fc15258c07d85de0407da347",
    },
    PinnedArtifact {
        path: "railgun/poi/13x13/wasm.br",
        size: 994_825,
        sha256: "96c8231557e0f990b0e6cb18fc45dae43f72c7d4c5638fd02753af7c80c2522a",
    },
    PinnedArtifact {
        path: "railgun/poi/13x13/proving_key.bin.br",
        size: 27_871_160,
        sha256: "c676d692f4c6b15828ba55318f4ea905e2027a631b90befb7c5900911338bc9a",
    },
    PinnedArtifact {
        path: "railgun/poi/13x13/matrices.bin.br",
        size: 900_123,
        sha256: "591a1853808f7e67c787e4b7531ce330b49e16cb7b540da402dce5ed89751b35",
    },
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
        ensure_owner_only_dir(&root)?;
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
            ensure_owner_only_dir(parent)?;
        }
        let mut tmp = target.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let err_write = |_| Failure::internal("artifact write");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(err_write)?;
        file.write_all(bytes).map_err(err_write)?;
        file.sync_all().map_err(err_write)?;
        fs::rename(&tmp, &target).map_err(err_write)?;
        if let Some(parent) = target.parent() {
            let _ = File::open(parent).and_then(|dir| dir.sync_all());
        }
        Ok(())
    }

    /// Fetches a single pinned artifact from upstream over the hardened client, verifies
    /// its SHA-256 digest, and persists it atomically (`0o600`).
    pub async fn fetch_and_pin(&self, rel_path: &str) -> Result<Vec<u8>, Failure> {
        let pin = find_pin(rel_path).ok_or_else(|| {
            Failure::invalid_request(
                "That proving file is not in the pinned manifest.",
                "artifact",
            )
        })?;
        if let Some(cached) = self.read_verified(pin.path)? {
            return Ok(cached);
        }
        let client = http::build_client("artifacts", Duration::from_secs(120))?;
        let url = format!("{}/{}", self.upstream_base_url, pin.path);
        let resp = client.get(&url).send().await.map_err(|_| {
            Failure::new(
                Code::Network,
                "The proving files could not be downloaded.",
                "artifact download",
            )
        })?;
        if !resp.status().is_success() {
            return Err(Failure::new(
                Code::Network,
                "The proving files could not be downloaded.",
                "artifact status",
            ));
        }
        let bytes = resp.bytes().await.map_err(|_| {
            Failure::new(
                Code::Network,
                "The proving files could not be downloaded.",
                "artifact body",
            )
        })?;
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

/// In-process loopback HTTP/1.1 server passed to `RailgunBuilder::with_artifact_base_url`.
/// Serves SHA-256-verified cached artifacts with zero outbound network calls.
pub struct ArtifactServer {
    base_url: String,
    task: JoinHandle<()>,
}

impl ArtifactServer {
    pub async fn start(store: ArtifactStore) -> Result<Self, Failure> {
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
        let store = Arc::new(store);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let store = Arc::clone(&store);
                tokio::spawn(async move {
                    let _ = handle_connection(stream, store).await;
                });
            }
        });
        Ok(Self {
            base_url: format!("http://127.0.0.1:{port}"),
            task,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

impl Drop for ArtifactServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    store: Arc<ArtifactStore>,
) -> std::io::Result<()> {
    let mut buf = [0u8; 2048];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let Some(first_line) = head.lines().next() else {
        return write_response(&mut stream, "400 Bad Request", b"").await;
    };
    let mut parts = first_line.split_whitespace();
    let (Some("GET"), Some(raw_path)) = (parts.next(), parts.next()) else {
        return write_response(&mut stream, "405 Method Not Allowed", b"").await;
    };
    let rel_path = raw_path.trim_start_matches('/');
    if find_pin(rel_path).is_none() {
        // Strictly reject any unpinned or traversal path.
        return write_response(&mut stream, "404 Not Found", b"").await;
    }

    match store.read_verified(rel_path) {
        Ok(Some(bytes)) => write_response(&mut stream, "200 OK", &bytes).await,
        Ok(None) if !store.require_prewarmed => match store.fetch_and_pin(rel_path).await {
            Ok(bytes) => write_response(&mut stream, "200 OK", &bytes).await,
            Err(_) => write_response(&mut stream, "502 Bad Gateway", b"").await,
        },
        Ok(None) => write_response(&mut stream, "404 Not Found", b"").await,
        Err(_) => write_response(&mut stream, "500 Internal Server Error", b"").await,
    }
}

async fn write_response(stream: &mut TcpStream, status: &str, body: &[u8]) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

fn ensure_owner_only_dir(dir: &Path) -> Result<(), Failure> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|_| Failure::internal("artifact folder"))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| Failure::internal("artifact chmod"))?;
    Ok(())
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
}
