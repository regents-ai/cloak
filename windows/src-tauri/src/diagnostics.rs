//! Local-only redacted diagnostic report & full license notices.
#[cfg(not(target_os = "linux"))] use std::{fs, path::PathBuf};
use std::{path::Path, sync::Arc, time::{Duration, SystemTime}};
use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::{detect_gpu_backend, detect_system_memory_gib, redact_and_truncate_line, redact_diagnostic_text};
use tauri::{AppHandle, State};
use crate::{AppError, CloakRuntime, contract::{DoorRefusalDto, DoorStateDto}};

const CRASH_LOOKBACK: Duration = Duration::from_secs(7 * 24 * 3600);
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");
const THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");
fn rfc3339(dt: DateTime<Utc>) -> String { dt.to_rfc3339_opts(SecondsFormat::Secs, true) }

camel_struct!(pub struct CrashNoticeDto { pub filename: String, pub modified_at: String, pub size_bytes: u64 });
camel_struct!(pub struct DiagnosticReportDto { pub generated_at: String, pub has_crash: bool, pub text: String });

#[cfg(not(target_os = "linux"))]
fn find_latest_crash(dumps_dir: &Path) -> Option<CrashNoticeDto> {
    let cutoff = SystemTime::now().checked_sub(CRASH_LOOKBACK)?;
    let prefixes = ["regents cloak", "regents-cloak", "regentscloak", "cloak-", "llama", "tor.exe"];
    fs::read_dir(dumps_dir).ok()?.flatten().filter_map(|e| {
        let p = e.path();
        let name = p.is_file().then(|| p.file_name()?.to_str())??;
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".dmp") || !prefixes.iter().any(|pre| lower.starts_with(pre)) { return None; }
        let meta = fs::metadata(&p).ok()?;
        let modified = meta.modified().ok().filter(|&m| m >= cutoff)?;
        Some((modified, CrashNoticeDto { filename: name.into(), size_bytes: meta.len(), modified_at: rfc3339(DateTime::<Utc>::from(modified)) }))
    }).max_by_key(|(m, _)| *m).map(|(_, dto)| dto)
}

async fn latest_crash_for_platform() -> Option<CrashNoticeDto> {
    #[cfg(target_os = "linux")] { find_linux_latest_crash().await }
    #[cfg(not(target_os = "linux"))] {
        tokio::task::spawn_blocking(|| std::env::var_os("LOCALAPPDATA").and_then(|d| find_latest_crash(&PathBuf::from(d).join("CrashDumps")))).await.ok().flatten()
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_coredumpctl_json(raw: &str, cutoff_micros: u64) -> Option<CrashNoticeDto> {
    let prefixes = ["regents-cloak", "cloak-", "llama-server", "tor"];
    serde_json::from_str::<Vec<serde_json::Value>>(raw).ok()?.into_iter().filter_map(|row| {
        let exe = row.get("exe")?.as_str()?;
        let name = Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or(exe);
        let ts = row.get("time")?.as_u64().filter(|&t| t >= cutoff_micros)?;
        if !prefixes.iter().any(|p| name.to_ascii_lowercase().starts_with(p)) { return None; }
        let modified_at = DateTime::<Utc>::from_timestamp((ts / 1_000_000) as i64, 0).map(rfc3339).unwrap_or_default();
        Some((ts, CrashNoticeDto { filename: format!("coredump-{name}-{}", row.get("pid").and_then(|v| v.as_u64()).unwrap_or(0)), modified_at, size_bytes: 0 }))
    }).max_by_key(|(ts, _)| *ts).map(|(_, dto)| dto)
}

#[cfg(target_os = "linux")]
async fn find_linux_latest_crash() -> Option<CrashNoticeDto> {
    let cutoff = SystemTime::now().checked_sub(CRASH_LOOKBACK)?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_micros() as u64;
    let mut cmd = tokio::process::Command::new("coredumpctl");
    cmd.args(["list", "--no-pager", "--no-legend", "--json=short"]);
    let out = crate::platform_io::run_bounded(cmd, Duration::from_secs(5)).await.ok()?;
    out.status.success().then(|| parse_coredumpctl_json(&String::from_utf8_lossy(&out.stdout), cutoff)).flatten()
}

tauri_async_cmd!(pub check_latest_crash() -> Result<Option<CrashNoticeDto>, AppError> => Ok(latest_crash_for_platform().await));
tauri_async_cmd!(pub read_license_notices() -> Result<String, AppError> => Ok(format!("# Regents Cloak License\n\n{}\n\n---\n\n{}", LICENSE_TEXT.trim(), THIRD_PARTY_NOTICES.trim())));

#[tauri::command]
pub async fn generate_diagnostic_report(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<DiagnosticReportDto, AppError> {
    let (now, version) = (rfc3339(Utc::now()), app.package_info().version.to_string());
    let (snap, managed, tor, vm, activity) = (
        runtime.snapshot(), runtime.managed_llama.status(), runtime.tor_manager.status(),
        runtime.hyperv_supervisor.status(), runtime.door_state.list_recent_activity(),
    );
    let (crash, cores, ram) = (
        latest_crash_for_platform().await,
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        detect_system_memory_gib().map_or_else(|| "Unknown".into(), |gb| format!("{gb} GB")),
    );
    let door_word = match snap.door {
        _ if snap.door_paused => "paused",
        DoorStateDto::Open { .. } => "open",
        DoorStateDto::Closed => "closed",
        DoorStateDto::Refused { refusal: DoorRefusalDto::PortTaken { .. } } => "refused, another app holds the port",
        DoorStateDto::Refused { refusal: DoorRefusalDto::Address } => "refused",
    };
    let os_label = if cfg!(windows) { "Windows" } else if cfg!(target_os = "linux") { "Linux" } else { "macOS" };
    let local_model = if managed.running { managed.model_name.unwrap_or_else(|| "running".into()) } else { "stopped".into() };
    let f = &snap.firewall_snapshot;
    let activity_block = if activity.is_empty() { "(none in current session)".into() } else {
        activity.iter().take(120).map(|e| format!("{} {}", rfc3339(e.timestamp), redact_and_truncate_line(&format!("[{}] {} {} HTTP {}: {}", e.stage, e.route.as_str(), e.endpoint, e.status_code, e.summary), 240)))
            .collect::<Vec<_>>().join("\n")
    };
    let (has_crash, crash_block) = match crash {
        Some(n) => (true, format!("File: {} ({} bytes, modified {})\nThe crash dump itself stays on this PC.", redact_diagnostic_text(&n.filename), n.size_bytes, n.modified_at)),
        None => (false, if cfg!(windows) { "None found in the Windows crash dumps folder." } else { "None found in the system crash store." }.into()),
    };
    let text = redact_diagnostic_text(&format!(
        "=== Regents Cloak Diagnostic Report ===\nGenerated: {now}\nTelemetry: none (local user-initiated export)\n\n\
        [System & App]\nRelease: {version} ({os_label})\nOS: {} ({})\nHardware: {cores} cores · {ram} · GPU backend: {}\n\
        Door: {door_word} on 127.0.0.1:{}\nBuilt-in Local Model: {local_model}\nTor: {:?} ({}%)\nSealed VM: {:?}\n\n\
        [Hardware & Posture (redacted)]\nSecurity Profile: {}\nFirewall Level: {}\n\
        Flags: blockSecrets={} maskEntities={} nearTor={} tokenTor={} nearRequireSig={} clipboardGuard={}\n\n\
        [Recent Activity (redacted, up to 120 entries)]\n{activity_block}\n\n\
        [Latest Crash Report (last 7 days, redacted)]\n{crash_block}",
        std::env::consts::OS, std::env::consts::ARCH, detect_gpu_backend().label(), snap.door_port,
        tor.state, tor.bootstrap_percent, vm.state, snap.security_profile.short_title(), snap.firewall_level.title(),
        f.block_secrets, f.mask_entities, f.near_tor, f.token_tor, f.near_require_signature, f.clipboard_secret_guard,
    ));
    Ok(DiagnosticReportDto { generated_at: now, has_crash, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coredumpctl_parser_matches_cloak_binaries_within_cutoff() {
        let json = r#"[{"time":1700000000000000,"pid":10,"exe":"/usr/bin/bash"},{"time":1800000000000000,"pid":42,"exe":"/usr/bin/regents-cloak"}]"#;
        assert_eq!(parse_coredumpctl_json(json, 1_750_000_000_000_000).unwrap().filename, "coredump-regents-cloak-42");
        assert!(parse_coredumpctl_json(json, 1_900_000_000_000_000).is_none());
    }
}
