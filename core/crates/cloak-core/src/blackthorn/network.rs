//! Tor/offline-aware Blackthorn attestation fetcher, loopback `blackthorn serve`
//! prober, and managed `blackthorn` CLI installation and detection.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::{Client, Response};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::integration_kit::{BoundedHttpError, IntegrationHttp};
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
pub struct BlackthornGatewayAttestationSummary {
    pub platform: String,
    pub product: Option<String>,
    pub tls_spki_sha256: String,
    pub signer_ed25519_pubkey: String,
    pub nonce_matched: bool,
    pub cvm_models: Vec<String>,
    pub checked_at: String,
    pub via_tor: bool,
    pub summary: String,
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

async fn read_blackthorn_body(mut resp: Response, label: &str, limit: usize) -> Result<Vec<u8>, BlackthornError> {
    IntegrationHttp::read_bounded(&mut resp, limit).await.map_err(|err| match err {
        BoundedHttpError::Oversized => {
            BlackthornError::VerificationFailed(format!("Response from {label} exceeded the {limit}-byte limit."))
        }
        BoundedHttpError::Transport => {
            BlackthornError::NetworkError(format!("Could not read the response from {label}."))
        }
    })
}

async fn fetch_bytes(client: &Client, url: &str, limit: usize) -> Result<Vec<u8>, BlackthornError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| BlackthornError::NetworkError(format!("Request to {url} failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(BlackthornError::NetworkError(format!("Endpoint {url} returned HTTP {}", resp.status().as_u16())));
    }
    read_blackthorn_body(resp, url, limit).await
}

async fn fetch_bounded_text(client: &Client, url: &str) -> Result<String, BlackthornError> {
    let bytes = fetch_bytes(client, url, MAX_ATTESTATION_BODY_BYTES).await?;
    String::from_utf8(bytes)
        .map_err(|_| BlackthornError::VerificationFailed(format!("Response from {url} was not valid UTF-8.")))
}

fn build_blackthorn_client(
    tor_socks_proxy: Option<&str>,
    via_tor: bool,
    timeout: Duration,
    ua: &str,
    tor_msg: &str,
) -> Result<(TorSocksResolver, Client), BlackthornError> {
    let resolver = TorSocksResolver::new(tor_socks_proxy.map(str::to_string));
    let client = resolver.build_http_client(
        via_tor,
        timeout,
        Some(ua),
        tor_msg,
        BlackthornError::NetworkError,
        |e| BlackthornError::NetworkError(format!("Failed to build HTTP client: {e}")),
    )?;
    Ok((resolver, client))
}

/// Fetches live gateway policy and cross-verifies it against `arcium-hq/blackthorn-transparency`.
pub async fn fetch_and_verify_blackthorn_attestation(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<BlackthornAttestationBundle, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let (_tor, client) = build_blackthorn_client(
        tor_socks_proxy,
        via_tor,
        ATTESTATION_TIMEOUT,
        "Regents-Cloak/blackthorn-verifier",
        "Tor is enabled for Blackthorn attestation checks, but Tor is not running.",
    )?;
    let policy_txt = fetch_bounded_text(&client, BLACKTHORN_POLICY_URL).await?;
    let sha = compute_policy_sha256(policy_txt.as_bytes());
    let stmt_json = fetch_bounded_text(&client, &format!("{BLACKTHORN_TRANSPARENCY_RAW_BASE}/{sha}/statement.json")).await?;
    let sigstore_url = format!("{BLACKTHORN_TRANSPARENCY_RAW_BASE}/{sha}/statement.sigstore.json");
    let sigstore_json = fetch_bounded_text(&client, &sigstore_url).await?;
    let bundle = verify_policy_against_transparency(
        &policy_txt, &stmt_json, Some(&sigstore_json), BLACKTHORN_HOST, None, via_tor, Utc::now().to_rfc3339(),
    )?;
    if !bundle.sigstore_verified {
        let detail = bundle
            .checks
            .iter()
            .find(|c| c.name == "Sigstore Rekor bundle")
            .map_or("Blackthorn requires a verified Sigstore proof.", |c| c.detail.as_str());
        return Err(BlackthornError::VerificationFailed(detail.into()));
    }
    Ok(bundle)
}

/// Probes Blackthorn Direct CVM API (`https://bt-api.arcium.com/v1`) for live CVM models and
/// verifies fresh-nonce gateway attestation (`/v1/gateway/attestation`).
pub async fn probe_blackthorn_direct_cvm(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<BlackthornGatewayAttestationSummary, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let (_tor, client) = build_blackthorn_client(
        tor_socks_proxy,
        via_tor,
        ATTESTATION_TIMEOUT,
        "Regents-Cloak/blackthorn-cvm-verifier",
        "Tor is enabled for Blackthorn Direct CVM, but Tor is not running.",
    )?;
    let mut nonce_bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| BlackthornError::VerificationFailed("Could not generate attestation nonce.".into()))?;
    let nonce_hex = hex::encode(nonce_bytes);
    let att_url = format!("{BLACKTHORN_GATEWAY_ATTESTATION_URL}?nonce={nonce_hex}");
    validate_blackthorn_direct_cvm_url(&att_url)?;
    let att_json: Value = serde_json::from_slice(&fetch_bytes(&client, &att_url, MAX_ATTESTATION_BODY_BYTES).await?)
        .map_err(|_| BlackthornError::VerificationFailed("Gateway attestation response was not valid JSON.".into()))?;
    let echoed = att_json.get("nonce").and_then(Value::as_str).unwrap_or_default();
    let nonce_matched = echoed.eq_ignore_ascii_case(&nonce_hex);
    if !nonce_matched {
        return Err(BlackthornError::VerificationFailed(
            "Arcium Blackthorn gateway attestation nonce did not match our challenge.".into(),
        ));
    }
    let platform = att_json.get("platform").and_then(Value::as_str).unwrap_or("unknown").to_string();
    let product = att_json.pointer("/tee/product").and_then(Value::as_str).map(str::to_string);
    let tls_spki_sha256 = att_json.get("tls_spki_sha256").and_then(Value::as_str).unwrap_or_default().to_string();
    let signer_ed25519_pubkey =
        att_json.get("signer_ed25519_pubkey").and_then(Value::as_str).unwrap_or_default().to_string();
    if tls_spki_sha256.is_empty() || signer_ed25519_pubkey.is_empty() {
        return Err(BlackthornError::VerificationFailed(
            "Arcium Blackthorn gateway attestation omitted TLS SPKI hash or signer key.".into(),
        ));
    }
    let models_url = format!("{BLACKTHORN_DIRECT_CVM_BASE_URL}/models");
    validate_blackthorn_direct_cvm_url(&models_url)?;
    let models_bytes = fetch_bytes(&client, &models_url, MAX_ATTESTATION_BODY_BYTES).await?;
    let cvm_models: Vec<String> = serde_json::from_slice::<Value>(&models_bytes)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("modes")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some("cvm")))
        })
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let prod_label = product.as_deref().unwrap_or("CVM");
    let summary = format!(
        "Direct CVM ready ({platform} {prod_label}, nonce verified, {} CVM model{}).",
        cvm_models.len(),
        if cvm_models.len() == 1 { "" } else { "s" }
    );
    Ok(BlackthornGatewayAttestationSummary {
        platform,
        product,
        tls_spki_sha256,
        signer_ed25519_pubkey,
        nonce_matched,
        cvm_models,
        checked_at: Utc::now().to_rfc3339(),
        via_tor,
        summary,
    })
}

/// Probes the local `blackthorn serve` loopback bridge (`http://127.0.0.1:<port>/v1/models`).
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
    let client = IntegrationHttp::loopback(None, LOOPBACK_PROBE_TIMEOUT, None)
        .map_err(|e| BlackthornError::NetworkError(e.to_string()))?;
    let checked_at = Utc::now().to_rfc3339();
    let unreachable = |detail: String| BlackthornBridgeProbe {
        reachable: false, base_url: base_url.clone(), models: Vec::new(), checked_at: checked_at.clone(), detail,
    };
    let Ok(resp) = client.get(&models_url).send().await else {
        return Ok(unreachable(format!(
            "blackthorn serve is not listening on 127.0.0.1:{safe_port}. Run `blackthorn serve` to start local GPU-CC encryption."
        )));
    };
    if !resp.status().is_success() {
        return Ok(unreachable(format!(
            "Local bridge on 127.0.0.1:{safe_port} returned HTTP {}.", resp.status().as_u16()
        )));
    }
    let bytes = read_blackthorn_body(resp, &models_url, MAX_ATTESTATION_BODY_BYTES).await?;
    let models: Vec<String> = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let detail = if models.is_empty() {
        format!("Connected to blackthorn serve on 127.0.0.1:{safe_port} (no models advertised).")
    } else {
        format!(
            "Connected to blackthorn serve on 127.0.0.1:{safe_port} ({} model{}).",
            models.len(),
            if models.len() == 1 { "" } else { "s" }
        )
    };
    Ok(BlackthornBridgeProbe { reachable: true, base_url, models, checked_at, detail })
}

fn cli_filename() -> &'static str {
    if cfg!(windows) { "blackthorn.exe" } else { "blackthorn" }
}

pub fn managed_blackthorn_cli_path(data_dir: &Path) -> PathBuf {
    data_dir.join("runtimes").join("blackthorn").join(cli_filename())
}

fn candidate_cli_paths() -> Vec<PathBuf> {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut paths: Vec<PathBuf> = std::env::var("PATH")
        .ok()
        .map(|p| std::env::split_paths(&p).map(|d| d.join(cli_filename())).collect())
        .unwrap_or_default();
    #[cfg(not(windows))]
    {
        paths.extend(["/usr/local/bin/blackthorn", "/opt/homebrew/bin/blackthorn"].map(PathBuf::from));
        if let Ok(home) = std::env::var("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin/blackthorn"));
        }
    }
    paths
}

fn version_at_least(raw: &str, min_major: u32, min_minor: u32, min_patch: u32) -> bool {
    let token = raw
        .split_whitespace()
        .map(|w| w.strip_prefix('v').unwrap_or(w))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or("");
    let Some(nums) = token
        .split('.')
        .take(3)
        .map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()
        .filter(|n| n.len() >= 2)
    else {
        return false;
    };
    (nums[0], nums[1], nums.get(2).copied().unwrap_or(0)) >= (min_major, min_minor, min_patch)
}

struct CliOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_cli_with_timeout(program: &Path, args: &[&str], timeout: Duration, max_bytes: usize) -> Result<CliOutput, String> {
    fn read_pipe(pipe: Option<impl Read>, max_bytes: usize) -> io::Result<Vec<u8>> {
        let mut pipe = pipe.ok_or_else(|| io::Error::other("missing output pipe"))?;
        let mut bytes = Vec::with_capacity(max_bytes);
        pipe.by_ref().take(max_bytes as u64).read_to_end(&mut bytes)?;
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
    let (out_p, err_p) = (child.stdout.take(), child.stderr.take());
    let stdout = thread::spawn(move || read_pipe(out_p, max_bytes));
    let stderr = thread::spawn(move || read_pipe(err_p, max_bytes));
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            Ok(None) => break Err(format!("blackthorn command timed out after {timeout:?}.")),
            Err(e) => break Err(format!("Failed to wait for blackthorn: {e}")),
        }
    };
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let join = |h: thread::JoinHandle<io::Result<Vec<u8>>>| {
        h.join()
            .map_err(|_| "blackthorn output reader panicked.")?
            .map_err(|e| format!("Failed to read blackthorn output: {e}"))
    };
    let (stdout, stderr) = (join(stdout), join(stderr));
    Ok(CliOutput { success: status?.success(), stdout: stdout?, stderr: stderr? })
}

pub fn blackthorn_cli_platform_asset() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        (arch @ ("aarch64" | "x86_64"), os @ ("macos" | "linux")) => Some((arch, os)),
        _ => None,
    }
}

fn install_cli_bytes(data_dir: &Path, bytes: &[u8]) -> Result<BlackthornCliInfo, BlackthornError> {
    let io_err = |e: io::Error| BlackthornError::IoError(format!("Could not install Blackthorn: {e}"));
    let runtimes = data_dir.join("runtimes");
    let dir = runtimes.join("blackthorn");
    let dest = managed_blackthorn_cli_path(data_dir);
    for path in [&runtimes, &dir] {
        reject_symlink_path(path).map_err(io_err)?;
        make_owner_only_dir(path).map_err(io_err)?;
    }
    reject_symlink_path(&dest).map_err(io_err)?;
    let mut nonce = [0u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| BlackthornError::IoError("Could not choose a temporary Blackthorn filename.".into()))?;
    let tmp_path = dir.join(format!(".blackthorn-{}.tmp", hex::encode(nonce)));
    let mut file = create_new_owner_only_file(&tmp_path).map_err(io_err)?;
    let result = (|| {
        file.write_all(bytes).map_err(io_err)?;
        file.sync_all().map_err(io_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o700)).map_err(io_err)?;
        }
        drop(file);
        let output = run_cli_with_timeout(&tmp_path, &["--version"], Duration::from_secs(10), 16 * 1024)
            .map_err(BlackthornError::VerificationFailed)?;
        if !output.success || !version_at_least(&String::from_utf8_lossy(&output.stdout), 0, 9, 1) {
            return Err(BlackthornError::VerificationFailed(
                "The downloaded Blackthorn CLI could not confirm version 0.9.1 or later.".into(),
            ));
        }
        reject_symlink_path(&dest).map_err(io_err)?;
        fs::rename(&tmp_path, &dest).map_err(io_err)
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
    let (_tor, client) = build_blackthorn_client(
        tor_socks_proxy,
        via_tor,
        Duration::from_secs(120),
        "Regents-Cloak/blackthorn-installer",
        "Tor is enabled for Blackthorn, but Tor is not running.",
    )?;
    let latest = fetch_bytes(&client, &format!("{BLACKTHORN_CLI_DOWNLOAD_BASE}/latest"), 256).await?;
    let ver = std::str::from_utf8(&latest).unwrap_or_default().trim();
    if ver.len() > 32
        || ver.split('.').count() != 3
        || !ver.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        || !version_at_least(ver, 0, 9, 1)
    {
        return Err(BlackthornError::VerificationFailed(
            "Arcium did not return a valid Blackthorn release version of 0.9.1 or later.".into(),
        ));
    }
    let url = format!("{BLACKTHORN_CLI_DOWNLOAD_BASE}/blackthorn_{arch}_{os}_{ver}");
    let bytes = fetch_bytes(&client, &url, 64 * 1024 * 1024).await?;
    let valid_magic = match os {
        "macos" => [0xfeedfacfu32, 0xcffaedfe, 0xcafebabe, 0xbebafeca]
            .iter()
            .any(|m| bytes.starts_with(&m.to_be_bytes())),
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
    let dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || install_cli_bytes(&dir, &bytes))
        .await
        .map_err(|e| BlackthornError::IoError(format!("Blackthorn installation interrupted: {e}")))?
}

pub fn detect_blackthorn_cli() -> BlackthornCliInfo {
    detect_blackthorn_cli_in(None)
}

pub fn detect_blackthorn_cli_in(data_dir: Option<&Path>) -> BlackthornCliInfo {
    let platform_note = if cfg!(windows) {
        "Arcium publishes prebuilt blackthorn binaries for macOS and Linux; \
         on Windows, run `blackthorn serve` in WSL2 on 127.0.0.1:8000."
    } else {
        "Prebuilt Arcium blackthorn CLI is available for macOS and Linux (bin.arcium.com/download/blackthorn)."
    }
    .to_string();
    let managed = data_dir.and_then(|dir| {
        let runtimes = dir.join("runtimes");
        let bt_dir = runtimes.join("blackthorn");
        let path = managed_blackthorn_cli_path(dir);
        [&runtimes, &bt_dir, &path].iter().all(|p| reject_symlink_path(p).is_ok()).then_some(path)
    });
    if let Some(candidate) = managed.into_iter().chain(candidate_cli_paths()).find(|c| c.is_file()) {
        let version = run_cli_with_timeout(&candidate, &["--version"], Duration::from_secs(5), 64 * 1024)
            .ok()
            .filter(|o| o.success)
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        let supports_full = version.as_deref().is_some_and(|v| version_at_least(v, 0, 9, 1));
        return BlackthornCliInfo {
            installed: true,
            path: Some(candidate.display().to_string()),
            version,
            supports_full_attestation: supports_full,
            platform_note,
        };
    }
    BlackthornCliInfo { installed: false, path: None, version: None, supports_full_attestation: false, platform_note }
}

pub fn run_blackthorn_cli_verify(
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<Vec<BlackthornVerifyCheck>, BlackthornError> {
    run_blackthorn_cli_verify_in(None, profile, offline_session_enforced).map(|r| r.checks)
}

pub fn run_blackthorn_cli_verify_in(
    data_dir: Option<&Path>,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<BlackthornCliVerifyReport, BlackthornError> {
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let path = detect_blackthorn_cli_in(data_dir)
        .path
        .ok_or_else(|| BlackthornError::InvalidConfig("blackthorn CLI is not installed on this machine.".into()))?;
    let output = run_cli_with_timeout(Path::new(&path), &["verify", "--json"], Duration::from_secs(30), MAX_ATTESTATION_BODY_BYTES)
        .map_err(BlackthornError::NetworkError)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.success && stdout.trim().is_empty() {
        return Err(BlackthornError::VerificationFailed(format!(
            "blackthorn verify failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut report = parse_blackthorn_cli_verify_report(&stdout)?;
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
