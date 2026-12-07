//! Thin Tauri v2 IPC bridge over `cloak_core::regents_account::RegentsAccountManager`.
//!
//! Shared identically across Windows and Linux:
//! - Enforces `SecurityProfile::PrivateCloud` (`All modes`) fail-closed via `cloak-core`.
//! - Keeps PKCE verifier and Ed25519 signing keys strictly in Rust memory inside
//!   `PendingDeviceLink` (never serialized to the WebView or written to disk).
//! - Opens ONLY the backend-returned, HTTPS-validated `qr_url` of the active pending
//!   challenge when the user clicks "Open in Browser".

use std::path::Path;
use std::sync::{Arc, Mutex};

use cloak_core::regents_account::{
    DEFAULT_REGENTS_API_BASE, DeviceLinkPollStatus, PendingDeviceLink, RegentsAccountError,
    RegentsAccountManager, RegentsAccountStatusDto, RegentsAccountSummary,
    assert_profile_allows_regents_account,
};
use cloak_core::{SecretStore, SecurityProfile};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::{AppError, CloakRuntime};

/// Secret-free QR / browser challenge metadata returned to the WebView.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDeviceLinkDto {
    pub link_id: String,
    pub short_code: String,
    pub qr_url: String,
    pub poll_interval_seconds: u64,
    pub expires_at_unix: i64,
    pub requested_scopes: Vec<String>,
}

impl From<&PendingDeviceLink> for PendingDeviceLinkDto {
    fn from(p: &PendingDeviceLink) -> Self {
        Self {
            link_id: p.link_id.clone(),
            short_code: p.short_code.clone(),
            qr_url: p.qr_url.clone(),
            poll_interval_seconds: p.poll_interval_seconds,
            expires_at_unix: p.expires_at_unix,
            requested_scopes: p.requested_scopes.clone(),
        }
    }
}

/// Normalized tagged poll outcome returned to the WebView alongside the latest account status.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DeviceLinkPollOutcomeDto {
    #[serde(rename_all = "camelCase")]
    Pending { expires_at_unix: i64 },
    #[serde(rename_all = "camelCase")]
    Approved {
        device_id: String,
        account: RegentsAccountSummary,
    },
    Denied,
    Expired,
    Consumed,
}

impl From<DeviceLinkPollStatus> for DeviceLinkPollOutcomeDto {
    fn from(status: DeviceLinkPollStatus) -> Self {
        match status {
            DeviceLinkPollStatus::Pending { expires_at_unix } => {
                Self::Pending { expires_at_unix }
            }
            DeviceLinkPollStatus::Approved { device_id, account } => {
                Self::Approved { device_id, account }
            }
            DeviceLinkPollStatus::Denied => Self::Denied,
            DeviceLinkPollStatus::Expired => Self::Expired,
            DeviceLinkPollStatus::Consumed => Self::Consumed,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsAccountPollResultDto {
    pub poll: DeviceLinkPollOutcomeDto,
    pub status: RegentsAccountStatusDto,
}

pub struct RegentsAccountRuntime {
    manager: RegentsAccountManager,
    pending: Mutex<Option<PendingDeviceLink>>,
}

impl RegentsAccountRuntime {
    pub fn open(data_dir: &Path) -> Self {
        let api_base = std::env::var("CLOAK_REGENTS_API_BASE")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_REGENTS_API_BASE.to_string());
        let manager = RegentsAccountManager::with_api_base(
            data_dir,
            SecretStore::new(data_dir),
            &api_base,
            false,
        )
        .unwrap_or_else(|_| {
            RegentsAccountManager::new(data_dir, SecretStore::new(data_dir))
                .expect("default HTTPS RegentsAccountManager must construct")
        });
        Self {
            manager,
            pending: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_api_base(data_dir: &Path, api_base: &str) -> Self {
        let manager = RegentsAccountManager::with_api_base(
            data_dir,
            SecretStore::with_local_key_file(data_dir),
            api_base,
            true,
        )
        .expect("test RegentsAccountManager must construct");
        Self {
            manager,
            pending: Mutex::new(None),
        }
    }

    pub fn clear_pending(&self) {
        if let Ok(mut slot) = self.pending.lock() {
            *slot = None;
        }
    }

    pub fn status(&self, profile: SecurityProfile) -> Result<RegentsAccountStatusDto, AppError> {
        if !profile.allows_cloud_integrations() {
            self.clear_pending();
        }
        self.manager.status(profile).map_err(map_account_error)
    }

    pub async fn start_link(
        &self,
        profile: SecurityProfile,
        cloak_version: &str,
    ) -> Result<PendingDeviceLinkDto, AppError> {
        let (platform, label) = device_platform_and_label();
        let pending = self
            .manager
            .start_device_link(profile, &label, platform, cloak_version)
            .await
            .map_err(map_account_error)?;
        let dto = PendingDeviceLinkDto::from(&pending);
        let mut slot = self.pending.lock().map_err(|_| AppError::StateLock)?;
        *slot = Some(pending);
        Ok(dto)
    }

    pub async fn poll_link(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountPollResultDto, AppError> {
        if !profile.allows_cloud_integrations() {
            self.clear_pending();
        }
        let pending = {
            let slot = self.pending.lock().map_err(|_| AppError::StateLock)?;
            slot.clone().ok_or_else(|| {
                AppError::InvalidInput(
                    "No active Regents device link challenge. Start a new QR code.".to_string(),
                )
            })?
        };
        let poll_res = self.manager.poll_device_link(profile, &pending).await;
        match poll_res {
            Ok(outcome) => {
                if !matches!(outcome, DeviceLinkPollStatus::Pending { .. }) {
                    self.clear_pending();
                }
                let status = self.manager.status(profile).map_err(map_account_error)?;
                Ok(RegentsAccountPollResultDto {
                    poll: DeviceLinkPollOutcomeDto::from(outcome),
                    status,
                })
            }
            Err(err @ RegentsAccountError::ChallengeExpired) => {
                self.clear_pending();
                Err(map_account_error(err))
            }
            Err(err) => Err(map_account_error(err)),
        }
    }

    pub fn active_qr_url(&self, profile: SecurityProfile) -> Result<String, AppError> {
        assert_profile_allows_regents_account(profile).map_err(map_account_error)?;
        let slot = self.pending.lock().map_err(|_| AppError::StateLock)?;
        let pending = slot.as_ref().ok_or_else(|| {
            AppError::InvalidInput("Start a Regents Account QR code first.".to_string())
        })?;
        Ok(pending.qr_url.clone())
    }

    pub async fn refresh(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountStatusDto, AppError> {
        self.manager
            .refresh_summary(profile)
            .await
            .map_err(map_account_error)?;
        self.manager.status(profile).map_err(map_account_error)
    }

    pub async fn disconnect(
        &self,
        profile: SecurityProfile,
    ) -> Result<RegentsAccountStatusDto, AppError> {
        self.clear_pending();
        let _ = self
            .manager
            .disconnect(profile)
            .await
            .map_err(map_account_error)?;
        self.manager.status(profile).map_err(map_account_error)
    }
}

fn device_platform_and_label() -> (&'static str, String) {
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "macos"
    };
    let os_pretty = if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        "macOS"
    };
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "This PC".to_string());
    (platform, format!("{host} ({os_pretty})"))
}

fn map_account_error(err: RegentsAccountError) -> AppError {
    match err {
        RegentsAccountError::ProfileBlocked(msg) => AppError::SecurityProfileBlocked(msg),
        RegentsAccountError::ChallengeExpired => AppError::InvalidInput(err.to_string()),
        RegentsAccountError::ChallengeRejected(msg) => AppError::InvalidInput(msg),
        RegentsAccountError::InvalidEndpoint(msg) => AppError::InvalidInput(msg),
        RegentsAccountError::HttpsRequired => AppError::InvalidInput(err.to_string()),
        RegentsAccountError::Storage(e) => AppError::Vault(e.to_string()),
        other => AppError::Runtime(other.to_string()),
    }
}

#[tauri::command]
pub async fn get_regents_account_state(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RegentsAccountStatusDto, AppError> {
    let profile = runtime.door_state.config().security_profile();
    runtime.regents_account.status(profile)
}

#[tauri::command]
pub async fn start_regents_device_link(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PendingDeviceLinkDto, AppError> {
    let profile = runtime.door_state.config().security_profile();
    let version = app.package_info().version.to_string();
    runtime.regents_account.start_link(profile, &version).await
}

#[tauri::command]
pub async fn poll_regents_device_link(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RegentsAccountPollResultDto, AppError> {
    let profile = runtime.door_state.config().security_profile();
    runtime.regents_account.poll_link(profile).await
}

#[tauri::command]
pub async fn cancel_regents_device_link(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    runtime.regents_account.clear_pending();
    Ok(())
}

#[tauri::command]
pub async fn open_regents_device_link_browser(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let profile = runtime.door_state.config().security_profile();
    let qr_url = runtime.regents_account.active_qr_url(profile)?;
    app.opener()
        .open_url(&qr_url, None::<&str>)
        .map_err(|e| AppError::Runtime(format!("Couldn't open browser for Regents Account link: {e}")))
}

#[tauri::command]
pub async fn refresh_regents_account(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RegentsAccountStatusDto, AppError> {
    let profile = runtime.door_state.config().security_profile();
    runtime.regents_account.refresh(profile).await
}

#[tauri::command]
pub async fn disconnect_regents_account(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RegentsAccountStatusDto, AppError> {
    let profile = runtime.door_state.config().security_profile();
    runtime.regents_account.disconnect(profile).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn profile_gate_blocks_start_and_reports_disallowed_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let rt = RegentsAccountRuntime::with_test_api_base(dir.path(), "http://127.0.0.1:1");

        for restricted in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            let status = rt.status(restricted).unwrap();
            assert!(!status.connected);
            assert!(!status.allowed_in_current_profile);
            assert!(status.profile_notice.is_some());

            let err = rt.start_link(restricted, "0.7.1").await.unwrap_err();
            assert!(matches!(err, AppError::SecurityProfileBlocked(_)));

            let open_err = rt.active_qr_url(restricted).unwrap_err();
            assert!(matches!(open_err, AppError::SecurityProfileBlocked(_)));
        }

        // In PrivateCloud, status succeeds locally with zero network and reports allowed.
        let allowed = rt.status(SecurityProfile::PrivateCloud).unwrap();
        assert!(!allowed.connected);
        assert!(allowed.allowed_in_current_profile);
        assert!(allowed.profile_notice.is_none());
    }
}
