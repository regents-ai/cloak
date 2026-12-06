//! Local-only Clipboard Secret Guard (`ClipboardSecretGuard.swift`, plan row 34).
//!
//! When opted in (`firewall_snapshot.clipboard_secret_guard`), polls the local
//! clipboard every 1,200 ms, ignores text under 12 bytes or over 256 KB, runs
//! `PrivacyShield::detect_secrets`, never logs or stores the secret text, and
//! emits `cloak://clipboard-secret-detected` so the UI offers 1-click Scrub or Clear.
//! A copy its source marked as not for clipboard monitors, as password managers do, is
//! never read (plan row 126).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cloak_core::PrivacyShield;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::{AppError, CloakRuntime, session_log};

pub const EVENT_CLIPBOARD_SECRET: &str = "cloak://clipboard-secret-detected";
const MIN_CLIPBOARD_BYTES: usize = 12;
const MAX_CLIPBOARD_BYTES: usize = 262_144;

/// Words for the screen when the clipboard won't `what`. The clipboard's error goes to
/// this session's log; its text never does.
fn clipboard_failed<E: std::fmt::Debug>(what: &'static str) -> impl Fn(E) -> AppError {
    move |error| {
        session_log::note("clipboard", format!("could not {what}: {error:?}"));
        AppError::Runtime(format!("Cloak couldn't {what}. Try again."))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardSecretAlertDto {
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardScrubResultDto {
    pub scrubbed_count: usize,
}

#[derive(Default)]
pub struct ClipboardGuardState {
    last_hash: Mutex<Option<[u8; 32]>>,
}

impl ClipboardGuardState {
    fn hash_text(text: &str) -> [u8; 32] {
        let digest = Sha256::digest(text.as_bytes());
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    pub fn mark_seen(&self, text: &str) {
        if let Ok(mut guard) = self.last_hash.lock() {
            *guard = Some(Self::hash_text(text));
        }
    }

    pub fn clear_seen(&self) {
        if let Ok(mut guard) = self.last_hash.lock() {
            *guard = None;
        }
    }

    fn is_new(&self, text: &str) -> bool {
        let hash = Self::hash_text(text);
        if let Ok(mut guard) = self.last_hash.lock() {
            if *guard == Some(hash) {
                return false;
            }
            *guard = Some(hash);
            true
        } else {
            false
        }
    }
}

/// Detects secret kinds in clipboard text following Mac's exact 12 B – 256 KB bounds.
pub fn detect_clipboard_secret_kinds(text: &str) -> Vec<String> {
    let len = text.len();
    if !(MIN_CLIPBOARD_BYTES..=MAX_CLIPBOARD_BYTES).contains(&len) {
        return Vec::new();
    }
    let mut kinds: Vec<String> = PrivacyShield::detect_secrets(text)
        .into_iter()
        .map(|f| f.kind)
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

/// Whether the copy on the clipboard is marked as not for clipboard monitors: Windows'
/// `ExcludeClipboardContentFromMonitorProcessing` format, which password managers add to
/// what they copy, as they add `org.nspasteboard.ConcealedType` on the Mac
/// (`ClipboardSecretGuard.swift:19`). Asking whether a format is there reads no content.
#[cfg(windows)]
fn clipboard_is_concealed() -> bool {
    use windows_sys::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    let name = crate::win_registry::wide("ExcludeClipboardContentFromMonitorProcessing");
    // SAFETY: `name` ends in a zero; both calls only look up a format by its name or number.
    unsafe {
        let format = RegisterClipboardFormatW(name.as_ptr());
        format != 0 && IsClipboardFormatAvailable(format) != 0
    }
}

/// Only Windows has the mark.
#[cfg(not(windows))]
fn clipboard_is_concealed() -> bool {
    false
}

/// The clipboard's change count, which moves with every copy, as
/// `NSPasteboard.changeCount` does on the Mac.
#[cfg(windows)]
fn clipboard_change_count() -> u32 {
    // SAFETY: reads a counter; it takes nothing and touches no clipboard content.
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Puts a wallet key on the clipboard marked as not for clipboard history, the cloud
/// clipboard or clipboard monitors, as the Mac marks its copy concealed, transient and for
/// this Mac only. Cloak's own Clipboard Secret Guard skips a copy with that mark.
#[cfg(windows)]
fn write_key(_app: &AppHandle, key: String) -> Result<(), AppError> {
    use arboard::SetExtWindows;
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set().exclude_from_monitoring().text(key))
        .map_err(clipboard_failed("copy the key"))
}

/// Only Windows has the mark.
#[cfg(not(windows))]
fn write_key(app: &AppHandle, key: String) -> Result<(), AppError> {
    app.clipboard()
        .write_text(key)
        .map_err(clipboard_failed("copy the key"))
}

/// On non-Windows targets without a clipboard sequence counter, verifies by SHA-256 hash
/// that the clipboard still holds the exact private key we copied before clearing it.
#[cfg(any(not(windows), test))]
fn should_clear_clipboard_by_hash(current_text: Option<&str>, expected_hash: [u8; 32]) -> bool {
    current_text.is_some_and(|text| ClipboardGuardState::hash_text(text) == expected_hash)
}

/// Copies a wallet's private key, then clears it after 60 seconds if the
/// clipboard still holds that copy (the Mac's `ExportPrivateKeyButton`). The
/// wait keeps only the change count (Windows) or SHA-256 hash (Unix), never the key.
#[tauri::command]
pub async fn copy_private_key(
    private_key_hex: String,
    app: AppHandle,
    guard_state: State<'_, Arc<ClipboardGuardState>>,
) -> Result<(), AppError> {
    // Mark the key hash seen so Cloak's own Clipboard Secret Guard does not raise a false
    // self-alert on Linux/macOS where there is no ExcludeClipboardContentFromMonitorProcessing mark.
    guard_state.mark_seen(&private_key_hex);
    #[cfg(not(windows))]
    let expected_hash = ClipboardGuardState::hash_text(&private_key_hex);
    write_key(&app, private_key_hex)?;
    #[cfg(windows)]
    let copied = clipboard_change_count();
    let guard_after = Arc::clone(&guard_state);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        #[cfg(windows)]
        let should_clear = clipboard_change_count() == copied;
        #[cfg(not(windows))]
        let should_clear = {
            let current = app.clipboard().read_text().ok();
            should_clear_clipboard_by_hash(current.as_deref(), expected_hash)
        };
        if should_clear {
            guard_after.mark_seen("");
            let _ = app.clipboard().clear();
        }
    });
    Ok(())
}

/// Spawns the background clipboard watcher tied to `CloakRuntime`.
/// Snapshots the clipboard when first enabled so it never triggers retroactively.
pub fn spawn_clipboard_secret_guard(
    app: AppHandle,
    runtime: Arc<CloakRuntime>,
    guard_state: Arc<ClipboardGuardState>,
) {
    tauri::async_runtime::spawn(async move {
        let mut was_enabled = false;
        let mut interval = tokio::time::interval(Duration::from_millis(1_200));
        loop {
            interval.tick().await;
            let enabled = runtime.door_state.config().firewall_snapshot.clipboard_secret_guard;
            if !enabled {
                if was_enabled {
                    guard_state.clear_seen();
                    was_enabled = false;
                }
                continue;
            }
            if clipboard_is_concealed() {
                was_enabled = true;
                continue;
            }
            let Ok(text) = app.clipboard().read_text() else {
                was_enabled = true;
                continue;
            };
            if !was_enabled {
                // Snapshot existing clipboard without firing retroactively (`ClipboardSecretGuard.swift:100`).
                guard_state.mark_seen(&text);
                was_enabled = true;
                continue;
            }
            if !guard_state.is_new(&text) {
                continue;
            }
            let kinds = detect_clipboard_secret_kinds(&text);
            if !kinds.is_empty() {
                let _ = app.emit(EVENT_CLIPBOARD_SECRET, ClipboardSecretAlertDto { kinds });
            }
        }
    });
}

#[tauri::command]
pub async fn scrub_clipboard_secrets(
    app: AppHandle,
    guard_state: State<'_, Arc<ClipboardGuardState>>,
) -> Result<ClipboardScrubResultDto, AppError> {
    let text = app
        .clipboard()
        .read_text()
        .map_err(clipboard_failed("read the clipboard"))?;
    let (scrubbed, scrubbed_count) = PrivacyShield::scrub_secrets(&text);
    if scrubbed_count > 0 {
        guard_state.mark_seen(&scrubbed);
        app.clipboard()
            .write_text(scrubbed)
            .map_err(clipboard_failed("change the clipboard"))?;
    }
    Ok(ClipboardScrubResultDto { scrubbed_count })
}

#[tauri::command]
pub async fn clear_clipboard(
    app: AppHandle,
    guard_state: State<'_, Arc<ClipboardGuardState>>,
) -> Result<(), AppError> {
    guard_state.mark_seen("");
    app.clipboard()
        .clear()
        .map_err(clipboard_failed("clear the clipboard"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_clipboard_length_bounds_and_detects_api_keys() {
        assert!(detect_clipboard_secret_kinds("short").is_empty());
        let huge = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert!(detect_clipboard_secret_kinds(&huge).is_empty());

        let token = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
        let kinds = detect_clipboard_secret_kinds(&token);
        assert!(!kinds.is_empty());

        let state = ClipboardGuardState::default();
        state.mark_seen(&token);
        assert!(!state.is_new(&token));
        assert!(state.is_new("different text value"));
    }

    #[test]
    fn secret_alert_names_only_the_kinds_never_the_text() {
        let secrets = [
            format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"),
            "AKIAIOSFODNN7EXAMPLE".to_string(),
            format!("sk-{}", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe"),
        ];
        for secret in &secrets {
            let copied = format!("deploy with {secret} tonight");
            let kinds = detect_clipboard_secret_kinds(&copied);
            assert!(!kinds.is_empty(), "{secret} was not detected");
            let sent = serde_json::to_value(ClipboardSecretAlertDto { kinds }).unwrap();
            let fields: Vec<&String> = sent.as_object().unwrap().keys().collect();
            assert_eq!(fields, ["kinds"]);
            let text = sent.to_string();
            assert!(!text.contains(secret.as_str()), "{secret} reached the alert: {text}");
            assert!(!text.contains(&secret[secret.len() - 8..]));
        }
    }

    #[test]
    fn linux_private_key_auto_clear_only_clears_matching_hash_and_suppresses_self_alert() {
        let key_hex = format!("0x{}", "ab".repeat(32));
        let expected_hash = ClipboardGuardState::hash_text(&key_hex);

        assert!(should_clear_clipboard_by_hash(Some(&key_hex), expected_hash));
        assert!(!should_clear_clipboard_by_hash(
            Some("user copied something else within 60 seconds"),
            expected_hash
        ));
        assert!(!should_clear_clipboard_by_hash(None, expected_hash));

        // Marking the key seen prevents Clipboard Secret Guard from raising a false self-alert.
        let guard = ClipboardGuardState::default();
        guard.mark_seen(&key_hex);
        assert!(!guard.is_new(&key_hex));
    }
}
