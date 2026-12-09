//! Local-only Clipboard Secret Guard + sequence-number/hash-guarded secret auto-clear.
//!
//! Polls the local clipboard every 1,200 ms when opted in, ignores concealed copies
//! (`ExcludeClipboardContentFromMonitorProcessing`), never logs or stores secret text,
//! and provides `AutoClearClipboard` for timed secret copies (private keys & Shielded Wallet).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cloak_core::PrivacyShield;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::{AppError, CloakRuntime, session_log};

pub const EVENT_CLIPBOARD_SECRET: &str = "cloak://clipboard-secret-detected";
const MIN_CLIPBOARD_BYTES: usize = 12;
const MAX_CLIPBOARD_BYTES: usize = 262_144;

fn clipboard_failed<E: std::fmt::Debug>(what: &'static str) -> impl Fn(E) -> AppError {
    move |error| {
        session_log::note("clipboard", format!("could not {what}: {error:?}"));
        AppError::Runtime(format!("Cloak couldn't {what}. Try again."))
    }
}

camel_struct!(pub struct ClipboardSecretAlertDto { pub kinds: Vec<String> });
camel_struct!(pub struct ClipboardScrubResultDto { pub scrubbed_count: usize });

#[derive(Default)]
pub struct ClipboardGuardState { last_hash: Mutex<Option<[u8; 32]>> }

impl ClipboardGuardState {
    fn hash_text(text: &str) -> [u8; 32] { Sha256::digest(text.as_bytes()).into() }
    pub fn mark_seen(&self, text: &str) { if let Ok(mut g) = self.last_hash.lock() { *g = Some(Self::hash_text(text)); } }
    pub fn clear_seen(&self) { if let Ok(mut g) = self.last_hash.lock() { *g = None; } }
    fn is_new(&self, text: &str) -> bool {
        let hash = Self::hash_text(text);
        self.last_hash.lock().is_ok_and(|mut g| if *g == Some(hash) { false } else { *g = Some(hash); true })
    }
}

pub fn detect_clipboard_secret_kinds(text: &str) -> Vec<String> {
    if !(MIN_CLIPBOARD_BYTES..=MAX_CLIPBOARD_BYTES).contains(&text.len()) { return Vec::new(); }
    let mut kinds: Vec<String> = PrivacyShield::detect_secrets(text).into_iter().map(|f| f.kind).collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

#[cfg(windows)]
fn clipboard_is_concealed() -> bool {
    use windows_sys::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
    let name = crate::platform_io::win_registry::wide("ExcludeClipboardContentFromMonitorProcessing");
    unsafe {
        let fmt = RegisterClipboardFormatW(name.as_ptr());
        fmt != 0 && IsClipboardFormatAvailable(fmt) != 0
    }
}
#[cfg(not(windows))]
fn clipboard_is_concealed() -> bool { false }

#[cfg(windows)]
fn clipboard_change_count() -> u32 {
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

#[cfg(windows)]
fn write_text_raw(_app: &AppHandle, text: String, sensitive: bool) -> Result<(), String> {
    use arboard::SetExtWindows;
    arboard::Clipboard::new().and_then(|mut cb| {
        if sensitive { cb.set().exclude_from_monitoring().text(text) } else { cb.set_text(text) }
    }).map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn write_text_raw(app: &AppHandle, text: String, _sensitive: bool) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

#[cfg(any(not(windows), test))]
fn hash_marker(text: &str) -> u64 {
    let d = ClipboardGuardState::hash_text(text);
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

#[cfg(any(not(windows), test))]
fn should_clear_clipboard_by_hash(current_text: Option<&str>, expected_hash: [u8; 32]) -> bool {
    current_text.is_some_and(|text| ClipboardGuardState::hash_text(text) == expected_hash)
}

// ---------------------------------------------------------------------------
// Shared Auto-Clear Clipboard Backing (used by Shielded Wallet & tests)
// ---------------------------------------------------------------------------

pub trait ClipboardBacking: Send + Sync {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String>;
    fn current_marker(&self) -> u64;
    fn clear(&self) -> Result<(), String>;
}

pub struct SystemClipboardBacking { app: AppHandle }
impl SystemClipboardBacking { pub fn new(app: AppHandle) -> Self { Self { app } } }

impl ClipboardBacking for SystemClipboardBacking {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String> {
        write_text_raw(&self.app, text.to_string(), sensitive)?;
        #[cfg(windows)] { Ok(u64::from(clipboard_change_count())) }
        #[cfg(not(windows))] { Ok(hash_marker(text)) }
    }
    fn current_marker(&self) -> u64 {
        #[cfg(windows)] { u64::from(clipboard_change_count()) }
        #[cfg(not(windows))] { self.app.clipboard().read_text().map(|t| hash_marker(&t)).unwrap_or(0) }
    }
    fn clear(&self) -> Result<(), String> { self.app.clipboard().clear().map_err(|e| e.to_string()) }
}

struct TrackedCopy { generation: u64, marker: u64 }

pub struct AutoClearClipboard {
    backing: Arc<dyn ClipboardBacking>, clear_delay: Duration, generation: AtomicU64, tracked: Mutex<Option<TrackedCopy>>,
}

impl AutoClearClipboard {
    pub fn new(backing: Arc<dyn ClipboardBacking>, clear_delay: Duration) -> Self {
        Self { backing, clear_delay, generation: AtomicU64::new(0), tracked: Mutex::new(None) }
    }
    pub fn copy_with_auto_clear(self: &Arc<Self>, text: &str, sensitive: bool) -> Result<u64, AppError> {
        let marker = self.backing.write_secret(text, sensitive).map_err(AppError::Runtime)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.tracked.lock() { *g = Some(TrackedCopy { generation, marker }); }
        let (this, delay) = (Arc::clone(self), self.clear_delay);
        tokio::spawn(async move { tokio::time::sleep(delay).await; this.clear_if_match(generation); });
        Ok(self.clear_delay.as_secs())
    }
    pub fn clear_now_if_owned(&self) -> bool {
        let Some(e) = self.tracked.lock().ok().and_then(|mut g| g.take()) else { return false; };
        if self.backing.current_marker() == e.marker { let _ = self.backing.clear(); return true; }
        false
    }
    fn clear_if_match(&self, expected_gen: u64) {
        let entry = self.tracked.lock().ok().and_then(|mut g| g.as_ref().is_some_and(|c| c.generation == expected_gen).then(|| g.take()).flatten());
        if let Some(e) = entry && self.backing.current_marker() == e.marker { let _ = self.backing.clear(); }
    }
}

#[tauri::command]
pub async fn copy_private_key(
    private_key_hex: String, app: AppHandle, guard_state: State<'_, Arc<ClipboardGuardState>>,
) -> Result<(), AppError> {
    guard_state.mark_seen(&private_key_hex);
    #[cfg(not(windows))] let expected_hash = ClipboardGuardState::hash_text(&private_key_hex);
    write_text_raw(&app, private_key_hex, true).map_err(clipboard_failed("copy the key"))?;
    #[cfg(windows)] let copied = clipboard_change_count();
    let guard_after = Arc::clone(&guard_state);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        #[cfg(windows)] let should_clear = clipboard_change_count() == copied;
        #[cfg(not(windows))] let should_clear = should_clear_clipboard_by_hash(app.clipboard().read_text().ok().as_deref(), expected_hash);
        if should_clear { guard_after.mark_seen(""); let _ = app.clipboard().clear(); }
    });
    Ok(())
}

pub fn spawn_clipboard_secret_guard(app: AppHandle, runtime: Arc<CloakRuntime>, guard_state: Arc<ClipboardGuardState>) {
    tauri::async_runtime::spawn(async move {
        let (mut was_enabled, mut interval) = (false, tokio::time::interval(Duration::from_millis(1_200)));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if !runtime.door_state.config().firewall_snapshot.clipboard_secret_guard {
                if was_enabled { guard_state.clear_seen(); was_enabled = false; }
                continue;
            }
            if clipboard_is_concealed() { was_enabled = true; continue; }
            let app_read = app.clone();
            let Ok(Ok(text)) = tokio::task::spawn_blocking(move || app_read.clipboard().read_text()).await else { was_enabled = true; continue; };
            if !was_enabled { guard_state.mark_seen(&text); was_enabled = true; continue; }
            if !guard_state.is_new(&text) { continue; }
            let kinds = detect_clipboard_secret_kinds(&text);
            if !kinds.is_empty() { let _ = app.emit(EVENT_CLIPBOARD_SECRET, ClipboardSecretAlertDto { kinds }); }
        }
    });
}

#[tauri::command]
pub async fn scrub_clipboard_secrets(app: AppHandle, guard_state: State<'_, Arc<ClipboardGuardState>>) -> Result<ClipboardScrubResultDto, AppError> {
    let text = app.clipboard().read_text().map_err(clipboard_failed("read the clipboard"))?;
    let (scrubbed, scrubbed_count) = PrivacyShield::scrub_secrets(&text);
    if scrubbed_count > 0 {
        guard_state.mark_seen(&scrubbed);
        app.clipboard().write_text(scrubbed).map_err(clipboard_failed("change the clipboard"))?;
    }
    Ok(ClipboardScrubResultDto { scrubbed_count })
}

#[tauri::command]
pub async fn clear_clipboard(app: AppHandle, guard_state: State<'_, Arc<ClipboardGuardState>>) -> Result<(), AppError> {
    guard_state.mark_seen("");
    app.clipboard().clear().map_err(clipboard_failed("clear the clipboard"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_clipboard_length_bounds_and_detects_api_keys() {
        assert!(detect_clipboard_secret_kinds("short").is_empty());
        assert!(detect_clipboard_secret_kinds(&"a".repeat(MAX_CLIPBOARD_BYTES + 1)).is_empty());
        let token = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
        assert!(!detect_clipboard_secret_kinds(&token).is_empty());
        let state = ClipboardGuardState::default();
        state.mark_seen(&token);
        assert!(!state.is_new(&token) && state.is_new("different text value"));
    }

    #[test]
    fn secret_alert_names_only_the_kinds_never_the_text() {
        for secret in [
            format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"),
            "AKIAIOSFODNN7EXAMPLE".into(),
            format!("sk-{}", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe"),
        ] {
            let kinds = detect_clipboard_secret_kinds(&format!("deploy with {secret} tonight"));
            assert!(!kinds.is_empty(), "{secret} was not detected");
            let sent = serde_json::to_value(ClipboardSecretAlertDto { kinds }).unwrap();
            assert_eq!(sent.as_object().unwrap().keys().collect::<Vec<_>>(), ["kinds"]);
            let text = sent.to_string();
            assert!(!text.contains(secret.as_str()) && !text.contains(&secret[secret.len() - 8..]));
        }
    }

    #[test]
    fn linux_private_key_auto_clear_only_clears_matching_hash_and_suppresses_self_alert() {
        let key_hex = format!("0x{}", "ab".repeat(32));
        let expected_hash = ClipboardGuardState::hash_text(&key_hex);
        assert!(should_clear_clipboard_by_hash(Some(&key_hex), expected_hash));
        assert!(!should_clear_clipboard_by_hash(Some("user copied something else within 60 seconds"), expected_hash));
        assert!(!should_clear_clipboard_by_hash(None, expected_hash));
        let guard = ClipboardGuardState::default();
        guard.mark_seen(&key_hex);
        assert!(!guard.is_new(&key_hex));
    }
}
