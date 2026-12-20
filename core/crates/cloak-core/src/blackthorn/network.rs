//! Tor/offline-aware Blackthorn attestation fetcher, loopback `blackthorn serve`
//! prober, and local `blackthorn` CLI detector.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::{Client, Response, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::security_profile::SecurityProfile;
use crate::taskmarket_tempo::TorSocksResolver;

use super::{
    BLACKTHORN_HOST, BLACKTHORN_POLICY_URL, BLACKTHORN_TRANSPARENCY_RAW_BASE,
    BlackthornAttestationBundle, BlackthornError, BlackthornVerifyCheck,
    blackthorn_bridge_base_url, compute_policy_sha256, enforce_blackthorn_network_allowed,
    parse_blackthorn_cli_verify_json, validate_blackthorn_bridge_url, validate_blackthorn_port,
    verify_policy_against_transparency,
};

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
                "Response from {label} exceeded {} KiB safety cap.",
                cap / 1024
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn fetch_bounded_text(client: &Client, url: &str) -> Result<String, BlackthornError> {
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
    let bytes = read_bounded_bytes(resp, MAX_ATTESTATION_BODY_BYTES, url).await?;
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
    let sigstore_json = fetch_bounded_text(&client, &sigstore_url).await.ok();
    verify_policy_against_transparency(
        &policy_txt,
        &stmt_json,
        sigstore_json.as_deref(),
        BLACKTHORN_HOST,
        None,
        via_tor,
        Utc::now().to_rfc3339(),
    )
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

fn candidate_cli_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let bin_name = if cfg!(windows) {
        "blackthorn.exe"
    } else {
        "blackthorn"
    };
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            paths.push(dir.join(bin_name));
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

fn version_at_least(raw: &str, min_major: u32, min_minor: u32, min_patch: u32) -> bool {
    let token = raw
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or("");
    let nums: Vec<u32> = token
        .trim_start_matches('v')
        .split('.')
        .take(3)
        .filter_map(|p| {
            let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().ok()
        })
        .collect();
    if nums.len() < 2 {
        return false;
    }
    let maj = nums[0];
    let min = nums[1];
    let pat = nums.get(2).copied().unwrap_or(0);
    (maj, min, pat) >= (min_major, min_minor, min_patch)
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

/// Detects whether Arcium's official `blackthorn` CLI is installed locally.
pub fn detect_blackthorn_cli() -> BlackthornCliInfo {
    let platform_note = if cfg!(windows) {
        "Arcium publishes prebuilt blackthorn binaries for macOS and Linux; on Windows, run `blackthorn serve` in WSL2 on 127.0.0.1:8000."
            .to_string()
    } else {
        "Prebuilt Arcium blackthorn CLI is available for macOS and Linux (bin.arcium.com/download/blackthorn)."
            .to_string()
    };
    for candidate in candidate_cli_paths() {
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
    enforce_blackthorn_network_allowed(profile, offline_session_enforced)?;
    let info = detect_blackthorn_cli();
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
    parse_blackthorn_cli_verify_json(&stdout)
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
