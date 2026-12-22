//! Local masking is lazy. An offline session never needs to load the model.
use super::{DesktopService, GATEWAY_CLOSED, SecurityProfile, lock_unpoison};
use cloak_core::storage::reject_symlink_path;
use cloak_core::{
    NeuralDetectionError, NeuralPiiManager, NeuralPiiStatus, NeuralPiiStatusSnapshot, NeuralSpan,
    NeuralSpanDetector, PrivacyShield, PrivacyShieldError, RedactionMap, RequestProtection,
};
use cloak_door::DoorFailure;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PinnedFileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
}

/// One manager per desktop profile. Chat, Nanocode and Connected Apps all call
/// check_ready on a blocking worker before scanning the request's individual fields.
pub(super) struct DesktopNeuralPii {
    mgr: NeuralPiiManager,
    generation: AtomicU64,
    loaded: Mutex<Option<[PinnedFileStamp; 2]>>,
}

impl DesktopNeuralPii {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            mgr: NeuralPiiManager::new(dir),
            generation: AtomicU64::new(0),
            loaded: Mutex::new(None),
        }
    }

    fn check_paths(&self) -> Result<(), String> {
        let dir = self.mgr.model_directory();
        reject_symlink_path(&dir)
            .map_err(|e| format!("Cannot open the masking model folder: {e}"))?;
        for file in self.mgr.pinned_files() {
            reject_symlink_path(&dir.join(file.path))
                .map_err(|e| format!("Cannot open the masking model: {e}"))?;
        }
        Ok(())
    }

    fn disk_stamp(&self) -> Result<[PinnedFileStamp; 2], String> {
        self.check_paths()?;
        let dir = self.mgr.model_directory();
        let [first, second] = self.mgr.pinned_files().map(|file| {
            let meta = fs::symlink_metadata(dir.join(file.path))
                .map_err(|_| "Download the masking model first.")?;
            if !meta.is_file() || meta.len() != file.bytes {
                return Err("The masking model is incomplete.");
            }
            Ok(PinnedFileStamp {
                len: meta.len(),
                modified: meta.modified().ok(),
                #[cfg(unix)]
                ino: meta.ino(),
            })
        });
        Ok([first?, second?])
    }

    pub(super) fn invalidate(&self) -> bool {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if self.mgr.is_loaded() {
            self.mgr.unload_model();
            true
        } else {
            false
        }
    }

    fn load_if_needed(&self) -> Result<(), String> {
        let generation = self.generation.load(Ordering::Acquire);
        let mut loaded = lock_unpoison(&self.loaded);
        let stamp = self.disk_stamp()?;
        if *loaded != Some(stamp) || !self.mgr.is_loaded() {
            self.mgr.unload_model();
            let status = self.mgr.refresh_install_state(true);
            if !matches!(status, NeuralPiiStatus::Ready) {
                return Err(status.summary());
            }
            *loaded = Some(stamp);
        }
        if generation != self.generation.load(Ordering::Acquire) {
            self.mgr.unload_model();
            return Err("Masking settings changed during loading.".into());
        }
        Ok(())
    }

    async fn download(&self) -> Result<NeuralPiiStatusSnapshot, String> {
        self.check_paths()?;
        let generation = self.generation.load(Ordering::Acquire);
        let snapshot = self.mgr.download_and_load().await?;
        let mut loaded = lock_unpoison(&self.loaded);
        if self.generation.load(Ordering::Acquire) != generation {
            self.mgr.unload_model();
            return Err("Masking settings changed during the download.".into());
        }
        *loaded = Some(self.disk_stamp()?);
        Ok(snapshot)
    }

    fn remove(&self) -> Result<NeuralPiiStatusSnapshot, String> {
        let mut loaded = lock_unpoison(&self.loaded);
        self.check_paths()?;
        let status = self.mgr.remove_model();
        if let NeuralPiiStatus::Failed { message } = status {
            return Err(message);
        }
        if status.is_busy() {
            return Err("Finish or cancel the masking model download first.".into());
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        *loaded = None;
        if self
            .mgr
            .model_directory()
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Err("Could not remove the masking model.".into());
        }
        Ok(self.mgr.snapshot())
    }
}

impl NeuralSpanDetector for DesktopNeuralPii {
    fn check_ready(&self) -> Result<(), NeuralDetectionError> {
        self.load_if_needed()
            .map_err(|status| NeuralDetectionError::ModelNotLoaded { status })
    }

    fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError> {
        self.mgr.detect_spans(text)
    }
}

impl DesktopService {
    pub(in crate::domains) async fn protect_cloud_body(
        &self,
        body: Vec<u8>,
    ) -> Result<(RequestProtection, RedactionMap), DoorFailure> {
        let rt = self.door_rt();
        tokio::task::spawn_blocking(move || {
            let policy = rt.door_state.config().privacy_shield_policy();
            let mut map = RedactionMap::new();
            PrivacyShield::protect_request_json_with_neural(
                &body,
                &mut map,
                &policy,
                Some(rt.neural_pii.as_ref()),
            )
            .map(|protected| (protected, map))
            .map_err(|error| match error {
                PrivacyShieldError::SecretBlocked { message, .. } => {
                    DoorFailure::secret_blocked(message)
                }
                PrivacyShieldError::NeuralPiiUnavailable { message, .. } => DoorFailure::new(
                    503u16.try_into().expect("valid HTTP status"),
                    "neural_pii_unavailable",
                    message,
                ),
                other => DoorFailure::invalid(other.to_string()),
            })
        })
        .await
        .map_err(|_| {
            DoorFailure::new(
                500u16.try_into().expect("valid HTTP status"),
                "shield_task_failed",
                "Privacy Shield failed before sending.",
            )
        })?
    }

    pub async fn download_neural_pii_model(&self) -> Result<NeuralPiiStatusSnapshot, String> {
        let rt = self.door_rt();
        if rt.closed.load(Ordering::Acquire) {
            return Err(GATEWAY_CLOSED.into());
        }
        {
            let state = lock_unpoison(&rt.state);
            if rt.fixture_mode
                || rt.has_external_readonly_host
                || state.suspended_by_lock
                || state.security_profile != SecurityProfile::PrivateCloud
                || state.offline
            {
                return Err(
                    "Unlock Cloak and use Normal Web to download the masking model.".into(),
                );
            }
        }
        let snap = rt.neural_pii.download().await?;
        if rt.closed.load(Ordering::Acquire) {
            rt.neural_pii.invalidate();
            return Err(GATEWAY_CLOSED.into());
        }
        Ok(snap)
    }

    pub fn remove_neural_pii_model(&self) -> Result<NeuralPiiStatusSnapshot, String> {
        let rt = self.door_rt();
        if rt.closed.load(Ordering::Acquire) {
            return Err(GATEWAY_CLOSED.into());
        }
        if rt.fixture_mode
            || rt.has_external_readonly_host
            || lock_unpoison(&rt.state).suspended_by_lock
        {
            return Err("The masking model cannot be removed in this session.".into());
        }
        rt.neural_pii.remove()
    }
}
