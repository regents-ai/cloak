//! Tor/offline-aware Blackthorn attestation fetcher, loopback `blackthorn serve`
//! prober, and managed `blackthorn` CLI installation and detection.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::{Client, Response, redirect::Policy};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::security_profile::SecurityProfile;
use crate::storage::{create_new_owner_only_file, make_owner_only_dir, reject_symlink_path};
use crate::taskmarket_tempo::TorSocksResolver;

use super::{
    BLACKTHORN_DIRECT_CVM_BASE_URL, BLACKTHORN_GATEWAY_ATTESTATION_URL, BLACKTHORN_HOST,
    BLACKTHORN_POLICY_URL, BLACKTHORN_TRANSPARENCY_RAW_BASE, BlackthornAttestationBundle,
    BlackthornCliVerifyReport, BlackthornError, BlackthornVerifyCheck, blackthorn_bridge_base_url,
    compute_policy_sha256, enforce_blackthorn_network_allowed, parse_blackthorn_cli_verify_report,
    validate_blackthorn_bridge_url, validate_blackthorn_direct_cvm_url, validate_blackthorn_port,
    verify_blackthorn_cli_sigstore_bundle, verify_policy_against_transparency,
};

pub const BLACKTHORN_CLI_DOWNLOAD_BASE: &str = "https://bin.arcium.com/download/blackthorn";
const MAX_ATTESTATION_BODY_BYTES: usize = 256 * 1024;
const ATTESTATION_TIMEOUT: Duration = Duration::from_secs(20);
const LOOPBACK_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornCliInfo {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub supports_full_attestation: bool,
    pub platform_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornBridgeProbe {
    pub reachable: bool,
    pub base_url: String,
    pub models: Vec<String>,
    pub checked_at: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornGatewayAttestationSummary {
    pub reachable: bool,
    pub nonce_matched: bool,
    pub platform: String,
    pub product: Option<String>,
    pub tls_spki_sha256: String,
    pub signer_ed25519_pubkey: String,
    pub issued_at: Option<String>,
    pub checked_at: String,
    pub via_tor: bool,
    pub cvm_models: Vec<String>,
    pub summary: String,
}

async fn read_bounded_bytes(
    mut resp: Response,
    cap: usize,
    label: &str,
) -> Result<Vec<u8>, BlackthornError> {
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| BlackthornError::NetworkError(format!("Reading body from {label}: {e}")))?
    {
        if out.len().saturating_add(chunk.len()) > cap {
            return Err(BlackthornError::VerificationFailed(format!(
                "Response from {label} exceeded the {cap}-byte limit."
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn fetch_bytes(client: &Client, url: &str, limit: usize) -> Result<Vec<u8>, BlackthornError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| BlackthornError::NetworkError(format!("Request to {url} failed: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(BlackthornError::NetworkError(format!(
            "Endpoint {url} returned HTTP {}",
            status.as_u16()
        )));
    }
    read_bounded_bytes(resp, limit, url).await
}

async fn fetch_bounded_text(client: &Client, url: &str) -> Result<String, BlackthornError> {
    let bytes = fetch_bytes(client, url, MAX_ATTESTATION_BODY_BYTES).await?;
    String::from_utf8(bytes).map_err(|_| {
        BlackthornError::VerificationFailed(format!("Response from {url} was not valid UTF-8."))
    })
}

/// Fetches the live gateway policy from `https://bt-api.arcium.com/v1/attestation/policy`
/// and cross-verifies it against `arcium-hq/blackthorn-transparency`'s `statement.json`
/// and `statement.sigstore.json` through Cloak's Tor/offline-aware client.
///
/// Accepts either a loopback SOCKS5 URL (`socks5h://127.0.0.1:...`) or a macOS/Linux
/// Tor Unix domain socket path via the shared [`TorSocksResolver`].
pub async fn fetch_and_verify_blackthorn_attestation(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<BlackthornAttestationBundle, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let _tor_resolver = TorSocksResolver::new(tor_socks_proxy.map(str::to_string));
    let client = _tor_resolver.build_http_client(
        via_tor,
        ATTESTATION_TIMEOUT,
        Some("Regents-Cloak/blackthorn-verifier"),
        "Tor is enabled for Blackthorn attestation checks, but Tor is not running.",
        BlackthornError::NetworkError,
        |e| BlackthornError::NetworkError(format!("Failed to build HTTP client: {e}")),
    )?;
    let policy_txt = fetch_bounded_text(&client, BLACKTHORN_POLICY_URL).await?;
    let policy_sha = compute_policy_sha256(policy_txt.as_bytes());
    let stmt_url = format!("{BLACKTHORN_TRANSPARENCY_RAW_BASE}/{policy_sha}/statement.json");
    let stmt_json = fetch_bounded_text(&client, &stmt_url).await?;
    let sigstore_url =
        format!("{BLACKTHORN_TRANSPARENCY_RAW_BASE}/{policy_sha}/statement.sigstore.json");
    let sigstore_json = fetch_bounded_text(&client, &sigstore_url).await?;
    let bundle = verify_policy_against_transparency(
        &policy_txt,
        &stmt_json,
        Some(&sigstore_json),
        BLACKTHORN_HOST,
        None,
        via_tor,
        Utc::now().to_rfc3339(),
    )?;
    if !bundle.sigstore_verified {
        let detail = bundle
            .checks
            .iter()
            .find(|check| check.name == "Sigstore Rekor bundle")
            .map(|check| check.detail.as_str())
            .unwrap_or("Blackthorn requires a verified Sigstore proof.");
        return Err(BlackthornError::VerificationFailed(detail.into()));
    }
    Ok(bundle)
}

/// Probes Blackthorn's Direct CVM OpenAI-compatible API (`https://bt-api.arcium.com/v1/models`)
/// and live SEV-SNP gateway attestation (`GET /v1/gateway/attestation?nonce=<64-hex>`) through
/// Cloak's Tor/offline-aware client.
pub async fn probe_blackthorn_direct_cvm(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<BlackthornGatewayAttestationSummary, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let _tor_resolver = TorSocksResolver::new(tor_socks_proxy.map(str::to_string));
    let client = _tor_resolver.build_http_client(
        via_tor,
        ATTESTATION_TIMEOUT,
        Some("Regents-Cloak/blackthorn-cvm-probe"),
        "Tor is enabled for Blackthorn, but Tor is not running.",
        BlackthornError::NetworkError,
        |e| BlackthornError::NetworkError(format!("Failed to build HTTP client: {e}")),
    )?;
    let mut nonce_raw = [0u8; 32];
    SystemRandom::new()
        .fill(&mut nonce_raw)
        .map_err(|_| BlackthornError::VerificationFailed("OS RNG unavailable.".into()))?;
    let nonce_hex = hex::encode(nonce_raw);
    let att_url = format!("{BLACKTHORN_GATEWAY_ATTESTATION_URL}?nonce={nonce_hex}");
    validate_blackthorn_direct_cvm_url(&att_url)?;
    let att_bytes = fetch_bytes(&client, &att_url, MAX_ATTESTATION_BODY_BYTES).await?;
    let att_json: Value = serde_json::from_slice(&att_bytes).map_err(|_| {
        BlackthornError::VerificationFailed(
            "Gateway attestation response was not valid JSON.".into(),
        )
    })?;
    let echoed = att_json.get("nonce").and_then(Value::as_str).unwrap_or("");
    let nonce_matched = echoed.eq_ignore_ascii_case(&nonce_hex);
    if !nonce_matched {
        return Err(BlackthornError::VerificationFailed(
            "Blackthorn gateway attestation nonce mismatch.".into(),
        ));
    }
    let platform = att_json
        .get("platform")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let product = att_json
        .pointer("/tee/product")
        .and_then(Value::as_str)
        .map(str::to_string);
    let tls_spki_sha256 = att_json
        .get("tls_spki_sha256")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let signer_ed25519_pubkey = att_json
        .get("signer_ed25519_pubkey")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if tls_spki_sha256.len() != 64 || signer_ed25519_pubkey.len() != 64 {
        return Err(BlackthornError::VerificationFailed(
            "Blackthorn gateway attestation omitted valid TLS SPKI or signer key.".into(),
        ));
    }
    let issued_at = att_json
        .get("issued_at")
        .and_then(Value::as_str)
        .map(str::to_string);
    let models_url = format!("{BLACKTHORN_DIRECT_CVM_BASE_URL}/models");
    validate_blackthorn_direct_cvm_url(&models_url)?;
    let models_bytes = fetch_bytes(&client, &models_url, MAX_ATTESTATION_BODY_BYTES).await?;
    let cvm_models = serde_json::from_slice::<Value>(&models_bytes)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .map(|arr| {
            arr.into_iter()
                .filter(|m| {
                    m.get("modes")
                        .and_then(Value::as_array)
                        .is_some_and(|modes| modes.iter().any(|x| x.as_str() == Some("cvm")))
                })
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let count = cvm_models.len();
    let prod_suffix = product
        .as_deref()
        .map(|p| format!(" ({p})"))
        .unwrap_or_default();
    let summary = format!(
        "Direct CVM API ready · gateway {platform}{prod_suffix} nonce verified · {count} CVM model{}.",
        if count == 1 { "" } else { "s" }
    );
    Ok(BlackthornGatewayAttestationSummary {
        reachable: true,
        nonce_matched,
        platform,
        product,
        tls_spki_sha256,
        signer_ed25519_pubkey,
        issued_at,
        checked_at: Utc::now().to_rfc3339(),
        via_tor,
        cvm_models,
        summary,
    })
}

/// Probes the local `blackthorn serve` loopback bridge (`http://127.0.0.1:<port>/v1/models`).
/// Never routes loopback traffic through Tor; hard-blocked under `LocalOnly`, `AnonCloud`,
/// and `OfflineSession`.
pub async fn probe_blackthorn_bridge(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    port: u16,
) -> Result<BlackthornBridgeProbe, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let safe_port = validate_blackthorn_port(port)?;
    let base_url = blackthorn_bridge_base_url(safe_port);
    let models_url = format!("{base_url}/models");
    validate_blackthorn_bridge_url(&models_url, safe_port)?;
    let client = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .timeout(LOOPBACK_PROBE_TIMEOUT)
        .build()
        .map_err(|e| BlackthornError::NetworkError(e.to_string()))?;
    let now = Utc::now().to_rfc3339();
    let resp = match client.get(&models_url).send().await {
        Ok(r) => r,
        Err(_) => {
            return Ok(BlackthornBridgeProbe {
                reachable: false,
                base_url,
                models: Vec::new(),
                checked_at: now,
                detail: format!(
                    "blackthorn serve is not listening on 127.0.0.1:{safe_port}. Run `blackthorn serve` to start local GPU-CC encryption."
                ),
            });
        }
    };
    if !resp.status().is_success() {
        return Ok(BlackthornBridgeProbe {
            reachable: false,
            base_url,
            models: Vec::new(),
            checked_at: now,
            detail: format!(
                "Local bridge on 127.0.0.1:{safe_port} returned HTTP {}.",
                resp.status().as_u16()
            ),
        });
    }
    let bytes = read_bounded_bytes(resp, MAX_ATTESTATION_BODY_BYTES, &models_url).await?;
    let models = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let detail = if models.is_empty() {
        format!("Connected to blackthorn serve on 127.0.0.1:{safe_port} (no models advertised).")
    } else {
        format!(
            "Connected to blackthorn serve on 127.0.0.1:{safe_port} ({} model{}).",
            models.len(),
            if models.len() == 1 { "" } else { "s" }
        )
    };
    Ok(BlackthornBridgeProbe {
        reachable: true,
        base_url,
        models,
        checked_at: now,
        detail,
    })
}

fn cli_filename() -> &'static str {
    if cfg!(windows) {
        "blackthorn.exe"
    } else {
        "blackthorn"
    }
}

pub fn managed_blackthorn_cli_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join("runtimes")
        .join("blackthorn")
        .join(cli_filename())
}

fn candidate_cli_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            paths.push(dir.join(cli_filename()));
        }
    }
    #[cfg(not(windows))]
    {
        paths.push(PathBuf::from("/usr/local/bin/blackthorn"));
        paths.push(PathBuf::from("/opt/homebrew/bin/blackthorn"));
        if let Ok(home) = std::env::var("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin/blackthorn"));
        }
    }
    paths
}

fn release_version(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.');
    let mut number = || {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<u32>().ok()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

fn version_at_least(raw: &str, min_major: u32, min_minor: u32, min_patch: u32) -> bool {
    raw.split_whitespace()
        .map(|word| word.strip_prefix('v').unwrap_or(word))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(release_version)
        .is_some_and(|version| version >= (min_major, min_minor, min_patch))
}

struct CliOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_cli_with_timeout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<CliOutput, String> {
    fn read_pipe(pipe: Option<impl Read>, max_bytes: usize) -> io::Result<Vec<u8>> {
        let mut pipe = pipe.ok_or_else(|| io::Error::other("missing output pipe"))?;
        let mut bytes = Vec::with_capacity(max_bytes);
        pipe.by_ref()
            .take(max_bytes as u64)
            .read_to_end(&mut bytes)?;
        // Drain excess output so the child can finish writing without blocking.
        io::copy(&mut pipe, &mut io::sink())?;
        Ok(bytes)
    }

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch blackthorn: {e}"))?;
    let deadline = Instant::now() + timeout;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout = thread::spawn(move || read_pipe(stdout, max_bytes));
    let stderr = thread::spawn(move || read_pipe(stderr, max_bytes));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            Ok(None) => break Err(format!("blackthorn command timed out after {timeout:?}.")),
            Err(e) => break Err(format!("Failed to wait for blackthorn: {e}")),
        }
    };
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let join = |reader: thread::JoinHandle<io::Result<Vec<u8>>>| {
        reader
            .join()
            .map_err(|_| "blackthorn output reader panicked.")?
            .map_err(|e| format!("Failed to read blackthorn output: {e}"))
    };
    let stdout = join(stdout);
    let stderr = join(stderr);
    Ok(CliOutput {
        success: status?.success(),
        stdout: stdout?,
        stderr: stderr?,
    })
}

pub fn blackthorn_cli_platform_asset() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        (arch @ ("aarch64" | "x86_64"), os @ ("macos" | "linux")) => Some((arch, os)),
        _ => None,
    }
}

fn install_cli_bytes(data_dir: &Path, bytes: &[u8]) -> Result<BlackthornCliInfo, BlackthornError> {
    let io_error =
        |e: io::Error| BlackthornError::IoError(format!("Could not install Blackthorn: {e}"));
    let runtimes = data_dir.join("runtimes");
    let dir = runtimes.join("blackthorn");
    let dest = managed_blackthorn_cli_path(data_dir);
    for path in [&runtimes, &dir] {
        reject_symlink_path(path).map_err(io_error)?;
        make_owner_only_dir(path).map_err(io_error)?;
    }
    reject_symlink_path(&dest).map_err(io_error)?;
    let mut nonce = [0u8; 16];
    SystemRandom::new().fill(&mut nonce).map_err(|_| {
        BlackthornError::IoError("Could not choose a temporary Blackthorn filename.".into())
    })?;
    let tmp_path = dir.join(format!(".blackthorn-{}.tmp", hex::encode(nonce)));
    let mut file = create_new_owner_only_file(&tmp_path).map_err(io_error)?;
    // Only remove a file that this installation created. Keep the previous CLI until rename.
    let result = (|| {
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o700))
                .map_err(io_error)?;
        }
        drop(file);
        let output = run_cli_with_timeout(
            &tmp_path,
            &["--version"],
            Duration::from_secs(10),
            16 * 1024,
        )
        .map_err(BlackthornError::VerificationFailed)?;
        if !output.success || !version_at_least(&String::from_utf8_lossy(&output.stdout), 0, 9, 1) {
            return Err(BlackthornError::VerificationFailed(
                "The downloaded Blackthorn CLI could not confirm version 0.9.1 or later.".into(),
            ));
        }
        reject_symlink_path(&dest).map_err(io_error)?;
        fs::rename(&tmp_path, &dest).map_err(io_error)
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(detect_blackthorn_cli_in(Some(data_dir)))
}

/// Downloads the official platform binary over HTTPS and verifies its Sigstore Fulcio + Rekor
/// signature, executable format, and reported version before installing.
pub async fn install_blackthorn_cli(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<BlackthornCliInfo, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let Some((arch, os)) = blackthorn_cli_platform_asset() else {
        return Err(BlackthornError::InvalidConfig(
            concat!(
                "Arcium publishes prebuilt blackthorn binaries for macOS and Linux (x86_64/aarch64). ",
                "On Windows, install blackthorn inside WSL2 and run `blackthorn serve` on 127.0.0.1:8000."
            )
            .into(),
        ));
    };
    let resolver = TorSocksResolver::new(tor_socks_proxy.map(str::to_string));
    let client = resolver.build_http_client(
        via_tor,
        Duration::from_secs(120),
        Some("Regents-Cloak/blackthorn-installer"),
        "Tor is enabled for Blackthorn, but Tor is not running.",
        BlackthornError::NetworkError,
        |e| BlackthornError::NetworkError(format!("Failed to build HTTP client: {e}")),
    )?;
    let latest = fetch_bytes(
        &client,
        &format!("{BLACKTHORN_CLI_DOWNLOAD_BASE}/latest"),
        256,
    )
    .await?;
    let ver = std::str::from_utf8(&latest).unwrap_or_default().trim();
    if ver.len() > 32 || release_version(ver).is_none_or(|v| v < (0, 9, 1)) {
        return Err(BlackthornError::VerificationFailed(
            "Arcium did not return a valid Blackthorn release version of 0.9.1 or later.".into(),
        ));
    }

    let url = format!("{BLACKTHORN_CLI_DOWNLOAD_BASE}/blackthorn_{arch}_{os}_{ver}");
    let bytes = fetch_bytes(&client, &url, 64 * 1024 * 1024).await?;
    let valid_magic = match os {
        "macos" => [0xfeedfacfu32, 0xcffaedfe, 0xcafebabe, 0xbebafeca]
            .iter()
            .any(|magic| bytes.starts_with(&magic.to_be_bytes())),
        "linux" => bytes.starts_with(b"\x7fELF"),
        _ => false,
    };
    if bytes.len() < 1024 || !valid_magic {
        return Err(BlackthornError::VerificationFailed(
            "The Blackthorn download is incomplete or has the wrong executable format.".into(),
        ));
    }
    let sigstore_url = format!("{url}.sigstore.json");
    let sigstore_json = fetch_bounded_text(&client, &sigstore_url).await?;
    verify_blackthorn_cli_sigstore_bundle(&bytes, &sigstore_json, ver).map_err(|e| {
        BlackthornError::VerificationFailed(format!("Blackthorn CLI signature check failed: {e}"))
    })?;
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || install_cli_bytes(&data_dir, &bytes))
        .await
        .map_err(|e| {
            BlackthornError::IoError(format!("Blackthorn installation interrupted: {e}"))
        })?
}

/// Detects whether Arcium's official `blackthorn` CLI is installed locally.
pub fn detect_blackthorn_cli() -> BlackthornCliInfo {
    detect_blackthorn_cli_in(None)
}

pub fn detect_blackthorn_cli_in(data_dir: Option<&Path>) -> BlackthornCliInfo {
    let platform_note = if cfg!(windows) {
        "Arcium publishes prebuilt blackthorn binaries for macOS and Linux; on Windows, run `blackthorn serve` in WSL2 on 127.0.0.1:8000."
            .to_string()
    } else {
        "Prebuilt Arcium blackthorn CLI is available for macOS and Linux (bin.arcium.com/download/blackthorn)."
            .to_string()
    };
    let managed = data_dir.and_then(|dir| {
        let runtimes = dir.join("runtimes");
        let bt_dir = runtimes.join("blackthorn");
        let path = managed_blackthorn_cli_path(dir);
        let safe = [&runtimes, &bt_dir, &path]
            .iter()
            .all(|p| reject_symlink_path(p).is_ok());
        safe.then_some(path)
    });
    for candidate in managed.into_iter().chain(candidate_cli_paths()) {
        if !candidate.is_file() {
            continue;
        }
        let version = run_cli_with_timeout(
            &candidate,
            &["--version"],
            Duration::from_secs(5),
            64 * 1024,
        )
        .ok()
        .filter(|o| o.success)
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
        let supports_full = version
            .as_deref()
            .is_some_and(|v| version_at_least(v, 0, 9, 1));
        return BlackthornCliInfo {
            installed: true,
            path: Some(candidate.display().to_string()),
            version,
            supports_full_attestation: supports_full,
            platform_note,
        };
    }
    BlackthornCliInfo {
        installed: false,
        path: None,
        version: None,
        supports_full_attestation: false,
        platform_note,
    }
}

/// Runs `blackthorn verify --json` (no API key needed) when the CLI is installed.
pub fn run_blackthorn_cli_verify(
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<Vec<BlackthornVerifyCheck>, BlackthornError> {
    run_blackthorn_cli_verify_in(None, profile, offline_session_enforced)
        .map(|report| report.checks)
}

pub fn run_blackthorn_cli_verify_in(
    data_dir: Option<&Path>,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<BlackthornCliVerifyReport, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let info = detect_blackthorn_cli_in(data_dir);
    let Some(path) = info.path else {
        return Err(BlackthornError::InvalidConfig(
            "blackthorn CLI is not installed on this machine.".into(),
        ));
    };
    let output = run_cli_with_timeout(
        Path::new(&path),
        &["verify", "--json"],
        Duration::from_secs(30),
        MAX_ATTESTATION_BODY_BYTES,
    )
    .map_err(BlackthornError::NetworkError)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.success && stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(BlackthornError::VerificationFailed(format!(
            "blackthorn verify failed: {}",
            stderr.trim()
        )));
    }
    let mut report = parse_blackthorn_cli_verify_report(&stdout)?;
    // Preserve failed checks for diagnostics even when the process exits unsuccessfully.
    report.verified &= output.success;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn cli_timeout_stops_sleep_early() {
        let started = Instant::now();
        let result = run_cli_with_timeout(
            Path::new("/bin/sleep"),
            &["5"],
            Duration::from_millis(80),
            1024,
        );
        assert_eq!(
            result.err().as_deref(),
            Some("blackthorn command timed out after 80ms.")
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn cli_drains_both_streams_and_caps_captured_output() -> Result<(), String> {
        let output = run_cli_with_timeout(
            Path::new("/bin/sh"),
            &["-c", "printf 'out%131072s' ''; printf 'err%131072s' '' >&2"],
            Duration::from_secs(2),
            3,
        )?;
        assert!(output.success);
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
        Ok(())
    }

    #[test]
    fn parses_cli_version_thresholds_cleanly() {
        assert!(version_at_least("blackthorn 0.9.9", 0, 9, 1));
        assert!(version_at_least("0.9.1", 0, 9, 1));
        assert!(!version_at_least("blackthorn 0.8.2", 0, 9, 1));
        assert!(!version_at_least("unknown", 0, 9, 1));
    }
}
