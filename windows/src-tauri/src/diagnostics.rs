//! Local-only Redacted Diagnostic Report & Full License Notices
//! (`CloakControl/DiagnosticReport.swift`, `CreditsView.swift`, plan rows 60 & 100).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::{detect_gpu_backend, detect_system_memory_gib, redact_and_truncate_line};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::{AppError, CloakRuntime};

const CRASH_LOOKBACK: Duration = Duration::from_secs(7 * 24 * 3600);
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");
const THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashNoticeDto {
    pub filename: String,
    pub modified_at: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReportDto {
    pub generated_at: String,
    pub has_crash: bool,
    pub text: String,
}

fn crash_dirs(data_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.join("crashes")];
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local_app_data).join("CrashDumps"));
    }
    if let Some(home) = cloak_core::user_home_dir() {
        dirs.push(home.join("Library/Logs/DiagnosticReports"));
    }
    dirs
}

fn find_latest_crash(data_dir: &Path) -> Option<(PathBuf, CrashNoticeDto)> {
    let cutoff = SystemTime::now().checked_sub(CRASH_LOOKBACK)?;
    let prefixes = ["regentscloak", "regents-cloak", "cloak-", "llama", "tor-"];
    let exts = ["dmp", "ips", "crash", "log", "txt"];

    let mut newest: Option<(SystemTime, PathBuf, CrashNoticeDto)> = None;
    for dir in crash_dirs(data_dir) {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !prefixes.iter().any(|p| lower.starts_with(p)) || !exts.contains(&ext.as_str()) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified < cutoff {
                continue;
            }
            let dto = CrashNoticeDto {
                filename: name.to_string(),
                modified_at: DateTime::<Utc>::from(modified)
                    .to_rfc3339_opts(SecondsFormat::Secs, true),
                size_bytes: meta.len(),
            };
            if newest.as_ref().is_none_or(|(prev, _, _)| modified > *prev) {
                newest = Some((modified, path, dto));
            }
        }
    }
    newest.map(|(_, path, dto)| (path, dto))
}

#[tauri::command]
pub async fn check_latest_crash(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<CrashNoticeDto>, AppError> {
    let data_dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || find_latest_crash(&data_dir).map(|(_, dto)| dto))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))
}

#[tauri::command]
pub async fn generate_diagnostic_report(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<DiagnosticReportDto, AppError> {
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let version = app.package_info().version.to_string();
    let snap = runtime.snapshot();
    let managed = runtime.managed_llama.status();
    let tor = runtime.tor_manager.status();
    let vm = runtime.hyperv_supervisor.status();
    let activity = runtime.door_state.list_recent_activity();
    let data_dir = runtime.data_dir.clone();

    let crash = tokio::task::spawn_blocking(move || find_latest_crash(&data_dir))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))?;

    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let ram = detect_system_memory_gib()
        .map(|gb| format!("{gb} GB"))
        .unwrap_or_else(|| "Unknown".to_string());
    let gpu = detect_gpu_backend().label();

    let mut out = Vec::new();
    out.push("=== Regents Cloak Diagnostic Report ===".to_string());
    out.push(format!("Generated: {now}"));
    out.push("Telemetry: none (local user-initiated export)".to_string());
    out.push(String::new());
    out.push("[System & App]".to_string());
    out.push(format!("Release: {version} (Windows Tauri)"));
    out.push(format!("OS: {} ({})", std::env::consts::OS, std::env::consts::ARCH));
    out.push(format!("Hardware: {cores} cores · {ram} · GPU backend: {gpu}"));
    out.push(format!(
        "Door: {} on 127.0.0.1:{}",
        if snap.door_paused {
            "paused"
        } else if snap.door_running {
            "running"
        } else {
            "stopped"
        },
        snap.door_port
    ));
    out.push(format!(
        "Built-in Local Model: {}",
        if managed.running {
            managed.model_name.unwrap_or_else(|| "running".to_string())
        } else {
            "stopped".to_string()
        }
    ));
    out.push(format!("Tor: {:?} ({}%)", tor.state, tor.bootstrap_percent));
    out.push(format!("Sealed VM: {:?}", vm.state));
    out.push(String::new());
    out.push("[Hardware & Posture (redacted)]".to_string());
    out.push(format!("Security Profile: {}", snap.security_profile.short_title()));
    out.push(format!("Firewall Level: {}", snap.firewall_level.title()));
    out.push(format!(
        "Flags: blockSecrets={} maskEntities={} nearTor={} tokenTor={} nearRequireSig={} clipboardGuard={}",
        snap.firewall_snapshot.block_secrets,
        snap.firewall_snapshot.mask_entities,
        snap.firewall_snapshot.near_tor,
        snap.firewall_snapshot.token_tor,
        snap.firewall_snapshot.near_require_signature,
        snap.firewall_snapshot.clipboard_secret_guard
    ));
    out.push(String::new());
    out.push("[Recent Activity (redacted, up to 120 entries)]".to_string());
    if activity.is_empty() {
        out.push("(none in current session)".to_string());
    } else {
        for entry in activity.iter().take(120) {
            let line = format!(
                "{} [{}] {} {} HTTP {} — {}",
                entry.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true),
                entry.stage,
                entry.route.as_str(),
                entry.endpoint,
                entry.status_code,
                entry.summary
            );
            out.push(redact_and_truncate_line(&line, 240));
        }
    }

    let has_crash = if let Some((path, notice)) = crash {
        out.push(String::new());
        out.push("[Latest Crash Report (last 7 days, redacted)]".to_string());
        out.push(format!(
            "File: {} ({} bytes, modified {})",
            notice.filename, notice.size_bytes, notice.modified_at
        ));
        if let Ok(raw) = fs::read_to_string(&path) {
            for line in raw.lines().take(50) {
                out.push(redact_and_truncate_line(line, 240));
            }
        } else {
            out.push("(binary crash dump; metadata recorded above)".to_string());
        }
        true
    } else {
        false
    };

    Ok(DiagnosticReportDto {
        generated_at: now,
        has_crash,
        text: out.join("\n"),
    })
}

/// Returns the bundled license & third-party notices text (`CreditsView.swift:275`, plan row 100).
#[tauri::command]
pub async fn read_license_notices() -> Result<String, AppError> {
    Ok(format!(
        "# Regents Cloak License\n\n{}\n\n---\n\n{}",
        LICENSE_TEXT.trim(),
        THIRD_PARTY_NOTICES.trim()
    ))
}
