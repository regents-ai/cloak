//! Stage 1: Non-shell local CLI detection, read-only `agy usage` / `agy models`
//! quota parsing, quota-aware Gemini tier recommendations, and Astra delegation
//! prompt generation.
//!
//! Security boundaries:
//! - Never invokes a shell (`sh -c`).
//! - Never touches, reads, proxies, or spoofs Antigravity / Google OAuth tokens.
//! - Network-reaching quota checks (`agy usage`, `agy models`) are strictly gated
//!   by the caller's live `PrivateCloud` + online posture.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::shield::sanitize_inbound_preview;

pub const CLI_AGY_ID: &str = "agy";
pub const CLI_AGY_LINK_TARGET: &str = "cli:agy";

const MAX_CLI_PROBE_BYTES: usize = 256 * 1024;
const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskTier {
    Deep,
    Standard,
    Fast,
}

impl TaskTier {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "deep" | "hard" | "xhigh" | "neon" => Some(Self::Deep),
            "standard" | "normal" | "medium" | "carbon" | "hydrogen" => Some(Self::Standard),
            "fast" | "light" | "low" | "helium" | "scan" => Some(Self::Fast),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Deep => "deep",
            Self::Standard => "standard",
            Self::Fast => "fast",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledCliInfo {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub supports_managed_spawn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliQuotaBucket {
    pub bucket: String,
    pub window: String,
    pub remaining_pct: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliModelEntry {
    pub id: String,
    pub display_name: String,
    pub family: String,
    pub tier: TaskTier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TierRecommendations {
    pub deep: String,
    pub standard: String,
    pub fast: String,
    pub gemini_exhausted: bool,
    pub low_headroom: bool,
    pub advisory: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliUsageReport {
    pub cli: String,
    pub installed: bool,
    pub network_checked: bool,
    #[serde(default)]
    pub buckets: Vec<CliQuotaBucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_weekly_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_five_hour_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_weekly_resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_five_hour_resets_at: Option<String>,
    #[serde(default)]
    pub models: Vec<CliModelEntry>,
    pub recommended_tiers: TierRecommendations,
    pub fetched_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Locates an allowlisted local CLI binary without invoking a shell.
pub fn locate_cli_binary(name: &str) -> Option<PathBuf> {
    if !matches!(name, "agy" | "claude" | "codex" | "pi" | "ocs") {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(home) = cloak_core::user_home_dir() {
        candidates.push(home.join(".local/bin").join(name));
        #[cfg(windows)]
        candidates.push(home.join(".local/bin").join(format!("{name}.exe")));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
    candidates.push(PathBuf::from("/usr/local/bin").join(name));
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(name));
            #[cfg(windows)]
            candidates.push(dir.join(format!("{name}.exe")));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Detects installed local coding CLIs without spawning any subprocesses or network calls.
pub fn detect_installed_clis() -> Vec<InstalledCliInfo> {
    const SPECS: &[(&str, &str, bool)] = &[
        ("agy", "Antigravity CLI (Gemini)", true),
        ("codex", "Codex CLI", false),
        ("claude", "Claude Code CLI", false),
        ("pi", "Pi CLI", false),
        ("ocs", "OCS Peer Wake Bus", false),
    ];
    SPECS
        .iter()
        .map(|&(id, label, managed)| InstalledCliInfo {
            id: id.to_owned(),
            label: label.to_owned(),
            installed: locate_cli_binary(id).is_some(),
            supports_managed_spawn: managed,
        })
        .collect()
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_CLI_PROBE_BYTES {
            break;
        }
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(MAX_CLI_PROBE_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
    buf
}

fn run_cli_probe(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(i32, String, String), String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not launch CLI probe: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || stdout_pipe.map(read_bounded).unwrap_or_default());
    let err_handle = std::thread::spawn(move || stderr_pipe.map(read_bounded).unwrap_or_default());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("CLI probe timed out after {}s.", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for CLI probe: {e}"));
            }
        }
    };

    let stdout = String::from_utf8_lossy(&out_handle.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap_or_default()).into_owned();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

/// Parses `agy usage` TSV output:
/// `<bucket>\t<window>\t<pct>%\t[iso-timestamp]`
pub fn parse_agy_usage_tsv(stdout: &str) -> Vec<CliQuotaBucket> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.contains('\t') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let pct_str = cols[2].trim_end_matches('%').trim();
        let Ok(pct) = pct_str.parse::<u8>() else {
            continue;
        };
        let resets_at = cols
            .get(3)
            .copied()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(CliQuotaBucket {
            bucket: cols[0].to_owned(),
            window: cols[1].to_owned(),
            remaining_pct: pct.min(100),
            resets_at,
        });
    }
    out
}

fn classify_model(id: &str) -> (&'static str, TaskTier) {
    let lower = id.to_ascii_lowercase();
    let family = if lower.contains("neon") {
        "gemini-neon"
    } else if lower.contains("carbon") {
        "gemini-carbon"
    } else if lower.contains("hydrogen") {
        "gemini-hydrogen"
    } else if lower.contains("helium") {
        "gemini-helium"
    } else if lower.contains("claude") {
        "claude"
    } else if lower.contains("gemini") {
        "gemini"
    } else {
        "other"
    };
    let tier = if lower.contains("neon-xhigh")
        || lower.contains("neon-high")
        || lower.contains("opus")
        || lower.contains("orchestrator")
    {
        TaskTier::Deep
    } else if lower.contains("helium") || lower.ends_with("-low") {
        TaskTier::Fast
    } else {
        TaskTier::Standard
    };
    (family, tier)
}

/// Parses `agy models` TSV output (`<id>\t<display name>`), skipping status banner lines.
pub fn parse_agy_models_tsv(stdout: &str) -> Vec<CliModelEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.contains('\t') {
            continue;
        }
        let mut parts = line.splitn(2, '\t');
        let id = parts.next().unwrap_or("").trim();
        let display_name = parts.next().unwrap_or("").trim();
        if !is_safe_model_id(id) {
            continue;
        }
        let (family, tier) = classify_model(id);
        out.push(CliModelEntry {
            id: id.to_owned(),
            display_name: if display_name.is_empty() {
                id.to_owned()
            } else {
                display_name.to_owned()
            },
            family: family.to_owned(),
            tier,
        });
    }
    out
}

pub fn is_safe_model_id(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn pick_available(models: &[CliModelEntry], preferred: &[&str]) -> String {
    if !models.is_empty() {
        for &cand in preferred {
            if models.iter().any(|m| m.id.eq_ignore_ascii_case(cand)) {
                return cand.to_owned();
            }
        }
    }
    preferred[0].to_owned()
}

pub fn recommend_gemini_tiers(
    gemini_weekly: Option<u8>,
    gemini_five_hour: Option<u8>,
    models: &[CliModelEntry],
) -> TierRecommendations {
    let exhausted = gemini_five_hour == Some(0) || gemini_weekly == Some(0);
    let low_headroom = !exhausted
        && (gemini_five_hour.is_some_and(|p| p <= 15) || gemini_weekly.is_some_and(|p| p <= 15));
    let deep_order: &[&str] = if low_headroom {
        &[
            "gemini-4-neon-high",
            "gemini-4-carbon-high",
            "gemini-4-neon-medium",
        ]
    } else {
        &[
            "gemini-4-neon-xhigh",
            "gemini-4-neon-high",
            "gemini-4-carbon-high",
        ]
    };
    let standard_order: &[&str] = &[
        "gemini-4-carbon-high",
        "gemini-4-hydrogen-high",
        "gemini-4-neon-medium",
    ];
    let fast_order: &[&str] = &[
        "gemini-helium-medium",
        "gemini-4-carbon-low",
        "gemini-4-neon-low",
    ];

    let deep = pick_available(models, deep_order);
    let standard = pick_available(models, standard_order);
    let fast = pick_available(models, fast_order);
    let advisory = if exhausted {
        concat!(
            "Gemini quota is at 0%. Pause agy spawns until reset or use Cloak Local ($0) / ",
            "Cloud waterfall via cloak_delegate; do not retry on 429."
        )
        .to_owned()
    } else if low_headroom {
        format!(
            "Low Gemini headroom — stepped deep tier down to {deep}; route routine scans to {fast} or Cloak Local ($0)."
        )
    } else if gemini_weekly.is_some() || gemini_five_hour.is_some() {
        format!(
            "Healthy Gemini quota — reserve {deep} for hard architecture/bugs, {standard} for routine diffs, and {fast} for scans."
        )
    } else {
        format!(
            "Default tier map: deep={deep}, standard={standard}, fast={fast}. Refresh quota in Normal Web before fanning out."
        )
    };

    TierRecommendations {
        deep,
        standard,
        fast,
        gemini_exhausted: exhausted,
        low_headroom,
        advisory,
    }
}

fn extract_gemini_limits(
    buckets: &[CliQuotaBucket],
) -> (Option<u8>, Option<u8>, Option<String>, Option<String>) {
    let mut weekly_pct = None;
    let mut five_h_pct = None;
    let mut weekly_reset = None;
    let mut five_h_reset = None;
    for b in buckets {
        if !b.bucket.to_ascii_lowercase().contains("gemini") {
            continue;
        }
        let w = b.window.to_ascii_lowercase();
        if w.contains("weekly") {
            weekly_pct = Some(b.remaining_pct);
            weekly_reset = b.resets_at.clone();
        } else if w.contains("five hour") || w.contains("5h") || w.contains("5-hour") {
            five_h_pct = Some(b.remaining_pct);
            five_h_reset = b.resets_at.clone();
        }
    }
    (weekly_pct, five_h_pct, weekly_reset, five_h_reset)
}

/// Offline-safe usage report when posture does not allow direct external cloud calls.
pub fn offline_agy_usage_report(reason: Option<String>) -> CliUsageReport {
    let installed = locate_cli_binary(CLI_AGY_ID).is_some();
    CliUsageReport {
        cli: CLI_AGY_ID.to_owned(),
        installed,
        network_checked: false,
        buckets: Vec::new(),
        gemini_weekly_pct: None,
        gemini_five_hour_pct: None,
        gemini_weekly_resets_at: None,
        gemini_five_hour_resets_at: None,
        models: Vec::new(),
        recommended_tiers: recommend_gemini_tiers(None, None, &[]),
        fetched_at: Utc::now(),
        error: reason,
    }
}

/// Fetches live `agy usage` and `agy models` (caller must verify `PrivateCloud` + online posture).
pub fn fetch_agy_usage_and_models(include_models: bool) -> CliUsageReport {
    let Some(bin) = locate_cli_binary(CLI_AGY_ID) else {
        return CliUsageReport {
            cli: CLI_AGY_ID.to_owned(),
            installed: false,
            network_checked: false,
            buckets: Vec::new(),
            gemini_weekly_pct: None,
            gemini_five_hour_pct: None,
            gemini_weekly_resets_at: None,
            gemini_five_hour_resets_at: None,
            models: Vec::new(),
            recommended_tiers: recommend_gemini_tiers(None, None, &[]),
            fetched_at: Utc::now(),
            error: Some("Antigravity CLI (`agy`) is not installed on this device.".into()),
        };
    };

    let mut errors = Vec::new();
    let buckets = match run_cli_probe(&bin, &["usage"], CLI_PROBE_TIMEOUT) {
        Ok((0, stdout, _)) => parse_agy_usage_tsv(&stdout),
        Ok((code, stdout, stderr)) => {
            let detail = if stderr.trim().is_empty() {
                &stdout
            } else {
                &stderr
            };
            errors.push(format!(
                "agy usage exited {code}: {}",
                sanitize_inbound_preview(detail)
            ));
            Vec::new()
        }
        Err(err) => {
            errors.push(err);
            Vec::new()
        }
    };

    let models = if include_models {
        match run_cli_probe(&bin, &["models"], CLI_PROBE_TIMEOUT) {
            Ok((0, stdout, _)) => parse_agy_models_tsv(&stdout),
            Ok((code, stdout, stderr)) => {
                let detail = if stderr.trim().is_empty() {
                    &stdout
                } else {
                    &stderr
                };
                errors.push(format!(
                    "agy models exited {code}: {}",
                    sanitize_inbound_preview(detail)
                ));
                Vec::new()
            }
            Err(err) => {
                errors.push(err);
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    let (w_pct, h_pct, w_reset, h_reset) = extract_gemini_limits(&buckets);
    let recommended_tiers = recommend_gemini_tiers(w_pct, h_pct, &models);
    CliUsageReport {
        cli: CLI_AGY_ID.to_owned(),
        installed: true,
        network_checked: true,
        buckets,
        gemini_weekly_pct: w_pct,
        gemini_five_hour_pct: h_pct,
        gemini_weekly_resets_at: w_reset,
        gemini_five_hour_resets_at: h_reset,
        models,
        recommended_tiers,
        fetched_at: Utc::now(),
        error: (!errors.is_empty()).then(|| errors.join(" · ")),
    }
}

/// Builds a concise, copy-ready prompt for Astra 6.3 Persistent Mode (Codex / ChatGPT)
/// to delegate cleanly to Gemini CLI subagents through Cloak's governed MCP tools.
pub fn build_astra_gemini_prompt(report: Option<&CliUsageReport>) -> String {
    let tiers = report
        .map(|r| r.recommended_tiers.clone())
        .unwrap_or_else(|| recommend_gemini_tiers(None, None, &[]));
    let quota_line = match report {
        Some(r) if r.gemini_weekly_pct.is_some() || r.gemini_five_hour_pct.is_some() => {
            format!(
                "Live Gemini quota snapshot: Weekly {}%, 5-hour {}%.",
                r.gemini_weekly_pct
                    .map_or_else(|| "?".into(), |p| p.to_string()),
                r.gemini_five_hour_pct
                    .map_or_else(|| "?".into(), |p| p.to_string()),
            )
        }
        _ => "Check live quota first with `cloak_peer_usage` before spawning workers.".into(),
    };

    format!(
        "Use the local Cloak MCP server to orchestrate sandboxed Gemini (`agy`) subagents:\n\
         1. Call `cloak_peer_usage` first to check live Gemini Weekly & 5-hour quota and active worker slots.\n\
            {quota_line}\n\
         2. Partition work into file-disjoint tasks and spawn up to 6 concurrent workers \
            with `cloak_peer_spawn`:\n\
            - Hard architecture / root-cause bugs -> tier \"deep\" ({deep})\n\
            - Routine refactors / diffs / reviews -> tier \"standard\" ({standard})\n\
            - Fast repo scans / triage / checklists -> tier \"fast\" ({fast})\n\
            Use `accessMode: \"read_only\"` for audits, or `accessMode: \"scoped_edits\"` \
            with `isolateWorktree: true` for isolated parallel edits.\n\
         3. Block at zero tokens with `cloak_peer_wait` (`waitFor`: \"any\" or \"all\") \
            instead of polling; redacted results auto-post to the Peer Bus (`cloak_peer_read`). \
            Cancel stale runs with `cloak_peer_stop`.\n\
         4. Never retry loops on 429 / quota exhaustion — step down one tier or fall back \
            to `cloak_delegate` (`cloak-local` $0 / Cloud waterfall).\n\
         5. Never use `--dangerously-skip-permissions` or modify `~/.gemini/settings.json`; \
            Cloak enforces `--sandbox` and Privacy Shield secret blocking automatically.",
        deep = tiers.deep,
        standard = tiers.standard,
        fast = tiers.fast,
    )
}
