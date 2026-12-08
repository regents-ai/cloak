//! Local-only redacted diagnostic report & full license notices.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::{detect_gpu_backend, detect_system_memory_gib, redact_and_truncate_line, redact_diagnostic_text};
use tauri::{AppHandle, State};

use crate::contract::{DoorRefusalDto, DoorStateDto};
use crate::{AppError, CloakRuntime};

const CRASH_LOOKBACK: Duration = Duration::from_secs(7 * 24 * 3600);
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");
const THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

camel_struct!(pub struct CrashNoticeDto { pub filename: String, pub modified_at: String, pub size_bytes: u64 });
camel_struct!(pub struct DiagnosticReportDto { pub generated_at: String, pub has_crash: bool, pub text: String });

fn crash_dumps_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("CrashDumps"))
}

fn find_latest_crash(dumps_dir: &Path) -> Option<CrashNoticeDto> {
    let cutoff = SystemTime::now().checked_sub(CRASH_LOOKBACK)?;
    let prefixes = ["regents cloak", "regents-cloak", "regentscloak", "cloak-", "llama", "tor.exe"];
    let mut newest: Option<(SystemTime, CrashNoticeDto)> = None;
    for entry in fs::read_dir(dumps_dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() { continue; }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue; };
        let lower = name.to_ascii_lowercase();
        if !prefixes.iter().any(|p| lower.starts_with(p)) || !lower.ends_with(".dmp") { continue; }
        let Ok(meta) = fs::metadata(&path) else { continue; };
        let Ok(modified) = meta.modified() else { continue; };
        if modified < cutoff { continue; }
        let dto = CrashNoticeDto {
            filename: name.to_string(), size_bytes: meta.len(),
            modified_at: DateTime::<Utc>::from(modified).to_rfc3339_opts(SecondsFormat::Secs, true),
        };
        if newest.as_ref().is_none_or(|(prev, _)| modified > *prev) { newest = Some((modified, dto)); }
    }
    newest.map(|(_, dto)| dto)
}

#[tauri::command]
pub async fn check_latest_crash() -> Result<Option<CrashNoticeDto>, AppError> {
    tokio::task::spawn_blocking(|| crash_dumps_dir().and_then(|d| find_latest_crash(&d))).await.map_err(AppError::from)
}

#[tauri::command]
pub async fn generate_diagnostic_report(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<DiagnosticReportDto, AppError> {
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let version = app.package_info().version.to_string();
    let (snap, managed, tor, vm, activity) = (
        runtime.snapshot(), runtime.managed_llama.status(), runtime.tor_manager.status(),
        runtime.hyperv_supervisor.status(), runtime.door_state.list_recent_activity(),
    );
    let crash = tokio::task::spawn_blocking(|| crash_dumps_dir().and_then(|d| find_latest_crash(&d))).await?;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let ram = detect_system_memory_gib().map_or_else(|| "Unknown".into(), |gb| format!("{gb} GB"));
    let door_word = match snap.door {
        _ if snap.door_paused => "paused",
        DoorStateDto::Open { .. } => "open",
        DoorStateDto::Closed => "closed",
        DoorStateDto::Refused { refusal: DoorRefusalDto::PortTaken { .. } } => "refused, another app holds the port",
        DoorStateDto::Refused { refusal: DoorRefusalDto::Address } => "refused",
    };
    let f = &snap.firewall_snapshot;
    let mut out = vec![
        "=== Regents Cloak Diagnostic Report ===".to_string(),
        format!("Generated: {now}"),
        "Telemetry: none (local user-initiated export)".to_string(),
        String::new(), "[System & App]".to_string(),
        format!("Release: {version} (Windows)"),
        format!("OS: {} ({})", std::env::consts::OS, std::env::consts::ARCH),
        format!("Hardware: {cores} cores · {ram} · GPU backend: {}", detect_gpu_backend().label()),
        format!("Door: {door_word} on 127.0.0.1:{}", snap.door_port),
        format!("Built-in Local Model: {}", if managed.running { managed.model_name.unwrap_or_else(|| "running".into()) } else { "stopped".into() }),
        format!("Tor: {:?} ({}%)", tor.state, tor.bootstrap_percent),
        format!("Sealed VM: {:?}", vm.state),
        String::new(), "[Hardware & Posture (redacted)]".to_string(),
        format!("Security Profile: {}", snap.security_profile.short_title()),
        format!("Firewall Level: {}", snap.firewall_level.title()),
        format!("Flags: blockSecrets={} maskEntities={} nearTor={} tokenTor={} nearRequireSig={} clipboardGuard={}", f.block_secrets, f.mask_entities, f.near_tor, f.token_tor, f.near_require_signature, f.clipboard_secret_guard),
        String::new(), "[Recent Activity (redacted, up to 120 entries)]".to_string(),
    ];
    if activity.is_empty() {
        out.push("(none in current session)".to_string());
    } else {
        for e in activity.iter().take(120) {
            let line = format!("[{}] {} {} HTTP {}: {}", e.stage, e.route.as_str(), e.endpoint, e.status_code, e.summary);
            out.push(format!("{} {}", e.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true), redact_and_truncate_line(&line, 240)));
        }
    }
    out.extend([String::new(), "[Latest Crash Report (last 7 days, redacted)]".to_string()]);
    let has_crash = if let Some(n) = crash {
        out.push(format!("File: {} ({} bytes, modified {})", redact_diagnostic_text(&n.filename), n.size_bytes, n.modified_at));
        out.push("The crash dump itself stays on this PC.".to_string());
        true
    } else {
        out.push("None found in the Windows crash dumps folder.".to_string());
        false
    };
    Ok(DiagnosticReportDto { generated_at: now, has_crash, text: out.join("\n") })
}

tauri_async_cmd!(pub read_license_notices() -> Result<String, AppError> => Ok(format!("# Regents Cloak License\n\n{}\n\n---\n\n{}", LICENSE_TEXT.trim(), THIRD_PARTY_NOTICES.trim())));
