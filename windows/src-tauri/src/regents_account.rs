//! Thin Tauri v2 IPC bridge over `cloak_core::regents_account::RegentsAccountManager`.
use std::path::Path;
use std::sync::{Arc, Mutex};
use cloak_core::regents_account::{
    DEFAULT_REGENTS_API_BASE, DeviceLinkPollStatus, PendingDeviceLink, RegentsAccountError,
    RegentsAccountManager, RegentsAccountStatusDto, RegentsAccountSummary,
    RegentsDirectoryResponse, RegentsInboxApprovalRequest, RegentsInboxCreateResponse, RegentsInboxResponse,
    assert_profile_allows_regents_account,
};
use cloak_core::{SecretStore, SecurityProfile};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use crate::{AppError, CloakRuntime, lock_state};
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DeviceLinkPollOutcomeDto {
    #[serde(rename_all = "camelCase")] Pending { expires_at_unix: i64 },
    #[serde(rename_all = "camelCase")] Approved { device_id: String, account: RegentsAccountSummary },
    Denied, Expired, Consumed,
}
impl From<DeviceLinkPollStatus> for DeviceLinkPollOutcomeDto {
    fn from(s: DeviceLinkPollStatus) -> Self {
        match s {
            DeviceLinkPollStatus::Pending { expires_at_unix } => Self::Pending { expires_at_unix },
            DeviceLinkPollStatus::Approved { device_id, account } => Self::Approved { device_id, account },
            DeviceLinkPollStatus::Denied => Self::Denied,
            DeviceLinkPollStatus::Expired => Self::Expired,
            DeviceLinkPollStatus::Consumed => Self::Consumed,
        }
    }
}
camel_struct!(@ser pub struct RegentsAccountPollResultDto { pub poll: DeviceLinkPollOutcomeDto, pub status: RegentsAccountStatusDto });
pub struct RegentsAccountRuntime { manager: RegentsAccountManager, pending: Mutex<Option<PendingDeviceLink>> }
impl RegentsAccountRuntime {
    pub fn open(data_dir: &Path) -> Self {
        let api_base = std::env::var("CLOAK_REGENTS_API_BASE").ok().map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()).unwrap_or_else(|| DEFAULT_REGENTS_API_BASE.into());
        let manager = RegentsAccountManager::with_api_base(data_dir, SecretStore::new(data_dir), &api_base, false)
            .unwrap_or_else(|_| RegentsAccountManager::new(data_dir, SecretStore::new(data_dir)).expect("default HTTPS manager"));
        Self { manager, pending: Mutex::new(None) }
    }
    #[cfg(test)]
    pub(crate) fn with_test_api_base(data_dir: &Path, api_base: &str) -> Self {
        Self {
            manager: RegentsAccountManager::with_api_base(data_dir, SecretStore::with_local_key_file(data_dir), api_base, true).expect("test manager"),
            pending: Mutex::new(None),
        }
    }
    pub fn clear_pending(&self) { if let Ok(mut s) = self.pending.lock() { *s = None; } }
    pub fn status(&self, profile: SecurityProfile) -> Result<RegentsAccountStatusDto, AppError> {
        if !profile.allows_cloud_integrations() { self.clear_pending(); }
        self.manager.status(profile).map_err(map_account_error)
    }
    pub async fn start_link(&self, profile: SecurityProfile, cloak_version: &str) -> Result<PendingDeviceLink, AppError> {
        self.start_link_with_metadata(profile, cloak_version, None, None).await
    }
    pub async fn start_link_with_metadata(&self, profile: SecurityProfile, cloak_version: &str, tailscale_origin: Option<&str>, fingerprint: Option<&str>) -> Result<PendingDeviceLink, AppError> {
        let (platform, label) = device_platform_and_label();
        let pending = self.manager.start_device_link_with_metadata(profile, &label, platform, cloak_version, tailscale_origin, fingerprint).await.map_err(map_account_error)?;
        *lock_state(&self.pending)? = Some(pending.clone());
        Ok(pending)
    }
    #[allow(dead_code)]
    pub async fn report_presence(&self, profile: SecurityProfile, active_at_keyboard: bool, idle_seconds: Option<u64>, tailscale_origin: Option<&str>, fingerprint: Option<&str>) -> Result<(), AppError> {
        self.manager.report_presence(profile, active_at_keyboard, idle_seconds, tailscale_origin, fingerprint).await.map_err(map_account_error)
    }
    #[allow(dead_code)]
    pub async fn fetch_directory(&self, profile: SecurityProfile) -> Result<RegentsDirectoryResponse, AppError> {
        self.manager.fetch_directory(profile).await.map_err(map_account_error)
    }
    #[allow(dead_code)]
    pub async fn fetch_inbox(&self, profile: SecurityProfile) -> Result<RegentsInboxResponse, AppError> {
        self.manager.fetch_inbox(profile).await.map_err(map_account_error)
    }
    #[allow(dead_code)]
    pub async fn post_inbox_approval(&self, profile: SecurityProfile, req: &RegentsInboxApprovalRequest) -> Result<RegentsInboxCreateResponse, AppError> {
        self.manager.post_inbox_approval(profile, req).await.map_err(map_account_error)
    }
    pub async fn poll_link(&self, profile: SecurityProfile) -> Result<RegentsAccountPollResultDto, AppError> {
        if !profile.allows_cloud_integrations() { self.clear_pending(); }
        let pending = lock_state(&self.pending)?.clone().ok_or_else(|| {
            AppError::InvalidInput("No active Regents device link challenge. Start a new QR code.".into())
        })?;
        match self.manager.poll_device_link(profile, &pending).await {
            Ok(outcome) => {
                if !matches!(outcome, DeviceLinkPollStatus::Pending { .. }) { self.clear_pending(); }
                Ok(RegentsAccountPollResultDto { poll: outcome.into(), status: self.manager.status(profile).map_err(map_account_error)? })
            }
            Err(err @ RegentsAccountError::ChallengeExpired) => { self.clear_pending(); Err(map_account_error(err)) }
            Err(err) => Err(map_account_error(err)),
        }
    }
    pub fn active_qr_url(&self, profile: SecurityProfile) -> Result<String, AppError> {
        assert_profile_allows_regents_account(profile).map_err(map_account_error)?;
        Ok(lock_state(&self.pending)?.as_ref()
            .ok_or_else(|| AppError::InvalidInput("Start a Regents Account QR code first.".into()))?.qr_url.clone())
    }
    pub async fn refresh(&self, profile: SecurityProfile) -> Result<RegentsAccountStatusDto, AppError> {
        self.manager.refresh_summary(profile).await.map_err(map_account_error)?;
        self.manager.status(profile).map_err(map_account_error)
    }
    pub async fn disconnect(&self, profile: SecurityProfile) -> Result<RegentsAccountStatusDto, AppError> {
        self.clear_pending();
        let _ = self.manager.disconnect(profile).await.map_err(map_account_error)?;
        self.manager.status(profile).map_err(map_account_error)
    }
}
fn device_platform_and_label() -> (&'static str, String) {
    let (platform, os_pretty) = if cfg!(windows) { ("windows", "Windows") }
        else if cfg!(target_os = "linux") { ("linux", "Linux") } else { ("macos", "macOS") };
    (platform, format!("{} ({os_pretty})", crate::platform_io::host_device_name("This PC")))
}
fn map_account_error(err: RegentsAccountError) -> AppError {
    match err {
        RegentsAccountError::ProfileBlocked(m) => AppError::SecurityProfileBlocked(m),
        RegentsAccountError::ChallengeExpired | RegentsAccountError::HttpsRequired => AppError::InvalidInput(err.to_string()),
        RegentsAccountError::ChallengeRejected(m) | RegentsAccountError::InvalidEndpoint(m) => AppError::InvalidInput(m),
        RegentsAccountError::Storage(e) => AppError::Vault(e.to_string()),
        other => AppError::Runtime(other.to_string()),
    }
}
tauri_rt_cmd!(pub get_regents_account_state() -> RegentsAccountStatusDto, |rt| rt.regents_account.status(rt.door_state.config().security_profile()));
#[tauri::command]
pub async fn start_regents_device_link(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<PendingDeviceLink, AppError> {
    runtime.regents_account.start_link(runtime.door_state.config().security_profile(), &app.package_info().version.to_string()).await
}
tauri_rt_cmd!(pub poll_regents_device_link() -> RegentsAccountPollResultDto, |rt| rt.regents_account.poll_link(rt.door_state.config().security_profile()).await);
tauri_rt_cmd!(pub cancel_regents_device_link() -> (), |rt| { rt.regents_account.clear_pending(); Ok(()) });
#[tauri::command]
pub async fn open_regents_device_link_browser(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let url = runtime.regents_account.active_qr_url(runtime.door_state.config().security_profile())?;
    app.opener().open_url(&url, None::<&str>).map_err(|e| AppError::Runtime(format!("Couldn't open browser for Regents Account link: {e}")))
}
tauri_rt_cmd!(pub refresh_regents_account() -> RegentsAccountStatusDto, |rt| rt.regents_account.refresh(rt.door_state.config().security_profile()).await);
tauri_rt_cmd!(pub disconnect_regents_account() -> RegentsAccountStatusDto, |rt| rt.regents_account.disconnect(rt.door_state.config().security_profile()).await);
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn profile_gate_blocks_start_and_reports_disallowed_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let rt = RegentsAccountRuntime::with_test_api_base(dir.path(), "http://127.0.0.1:1");
        for restricted in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let status = rt.status(restricted).unwrap();
            assert!(!status.connected && !status.allowed_in_current_profile && status.profile_notice.is_some());
            assert!(matches!(rt.start_link(restricted, "0.7.1").await.unwrap_err(), AppError::SecurityProfileBlocked(_)));
            assert!(matches!(rt.active_qr_url(restricted).unwrap_err(), AppError::SecurityProfileBlocked(_)));
        }
        let allowed = rt.status(SecurityProfile::PrivateCloud).unwrap();
        assert!(!allowed.connected && allowed.allowed_in_current_profile && allowed.profile_notice.is_none());
    }
}
