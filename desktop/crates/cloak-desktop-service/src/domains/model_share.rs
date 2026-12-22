//! Service-side Swarm / Model Share policy, teardown, and local-model adoption wrapper.
//!
//! Policy epochs, Tor endpoint discovery, lock checks, and adopted model registration stay in
//! `cloak-desktop-service`. The full `ModelShareService` catalog/transfer engine lives in
//! `cloak-pack-p2p-serving::model_share` when `pack-p2p-serving` is enabled, while absent-pack
//! builds retain minimal adoption and unconditional teardown support.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cloak_core::local_models_studio::{
    ArtifactFileEntry, ArtifactProvenance, ModelArtifact, PinnedArtifactStore,
};
#[cfg(not(feature = "pack-p2p-serving"))]
use cloak_core::models::detect_system_memory_gib;
use cloak_core::security_profile::SecurityProfile;
use cloak_model_share::runtime as cm_rt;

pub use cloak_model_share::contracts::TrustBadge;
pub use cloak_model_share::coordinator::CommittedInstallRecord;
pub use cloak_model_share::mcp::{
    SwarmDownloadProposal, list_swarm_proposals, resolve_swarm_proposal,
};
pub use cloak_model_share::nostrface::NostrFaceCatalogResponse;
pub use cloak_model_share::openface::{
    OPENFACE_TOR_ONION_MIRROR, OpenFaceAuditedItem, OpenFaceBrowseQuery, OpenFaceBrowseResponse,
    OpenFaceBrowseRow, OpenFaceEndangeredResponse, OpenFaceError, OpenFaceSelection,
    PACKING_VERSION_V1_0, PACKING_VERSION_V1_1, PackingProfile, is_auxiliary_gguf_path,
    is_runnable_gguf_weight_path,
};
pub use cloak_model_share::pirateface::{
    PirateFaceHomeResponse, PirateFaceRepoLookup, RemoteLookupStatus, Sha256ProvenanceResponse,
    find_sha256_provenance, lookup_pirateface_repo,
};
pub use cloak_model_share::runtime::{
    DownloadTransportMode, LiveTransferStatus, SeedingPolicyConfig, SeedingPolicyPreset,
    ShareRuntimeManager, ShareRuntimeSnapshot, adopt_install_for_local_chat,
    available_volume_bytes, load_seeding_policy, save_seeding_policy,
};
pub use cloak_model_share::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
pub use cloak_model_share::serverless::{VerifiedNostrFaceEvent, VerifiedServerlessPointer};
pub use cloak_model_share::snapshot::SnapshotSyncResult;
pub use cloak_model_share::storage_interop::{
    CrossSeedMatchedFile, CrossSeedScanResult, HfCacheExportResult, OllamaExportResult,
    WeightDedupeReport, export_install_to_hf_cache, export_install_to_ollama,
};

#[cfg(feature = "pack-p2p-serving")]
use cloak_pack_p2p_serving::model_share::direct_transfers_allowed;
#[cfg(feature = "pack-p2p-serving")]
pub use cloak_pack_p2p_serving::model_share::{
    ModelShareService, OfflineSha256LookupResult, SwarmInspectResult, SwarmNostrFaceStartInput,
    SwarmOpenFaceStartInput, SwarmPirateFaceStartInput, SwarmSeedStartInput,
    is_active_transfer_phase, sandbox_posture_short_label,
};

use crate::domains::workspace_agent::runtime::{
    OffRuntimeServiceHandle, imported_model_labels, inspect_imported_model,
};
use crate::domains::workspace_agent::{WorkspaceAgentSnapshot, sha256_hex};
use crate::service::{DesktopService, wire_to_profile};

const RUNTIME_VIEWS: &str = "model-share/runtime-views";

#[derive(Clone, Default)]
struct ServiceShareSlot {
    manager: Arc<ShareRuntimeManager>,
    policy_sync_lock: Arc<tokio::sync::Mutex<()>>,
    proposals_epoch: Arc<AtomicU64>,
}

static SERVICE_SHARE_MANAGERS: crate::service::ServiceSlotMap<ServiceShareSlot> =
    crate::service::ServiceSlotMap::new();

fn share_slot(svc: &DesktopService) -> ServiceShareSlot {
    SERVICE_SHARE_MANAGERS.get_or_init(svc, |_| ServiceShareSlot::default())
}

#[cfg(not(feature = "pack-p2p-serving"))]
fn direct_transfers_allowed(profile: SecurityProfile, offline: bool) -> bool {
    !offline && profile == SecurityProfile::PrivateCloud
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Clone)]
pub struct ModelShareService {
    data_dir: PathBuf,
    manager: Arc<ShareRuntimeManager>,
}

#[cfg(not(feature = "pack-p2p-serving"))]
impl ModelShareService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            manager: Arc::default(),
        }
    }

    pub fn with_runtime(
        data_dir: PathBuf,
        manager: Arc<ShareRuntimeManager>,
        _tor_socks_proxy: Option<String>,
    ) -> Self {
        Self { data_dir, manager }
    }

    pub fn snapshot(&self) -> Result<ShareRuntimeSnapshot, String> {
        self.manager.snapshot(&self.data_dir)
    }

    pub fn pack_local_dir_for_sharing(
        &self,
        src: &Path,
        repo: &str,
        rev: &str,
        lic: &str,
    ) -> Result<CommittedInstallRecord, String> {
        self.manager
            .pack_local_dir_for_sharing(&self.data_dir, src, repo, rev, lic)
    }

    pub async fn stop_transfers(&self, target_id: Option<&str>) -> Result<usize, String> {
        self.manager.stop_transfers(&self.data_dir, target_id).await
    }

    pub async fn enforce_policy_teardown(
        &self,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<cm_rt::PolicySyncOutcome, String> {
        let mut out = self
            .manager
            .sync_policy(&self.data_dir, profile, offline)
            .await?;
        if !direct_transfers_allowed(profile, offline) {
            out.stopped_live = out
                .stopped_live
                .saturating_add(self.stop_transfers(None).await?);
        }
        Ok(out)
    }

    pub fn adopt_install_for_local_chat(
        &self,
        install_id: &str,
        set_active: bool,
    ) -> Result<cm_rt::AdoptInstallForChatResult, String> {
        let ram = detect_system_memory_gib()
            .unwrap_or(16)
            .saturating_mul(1024 * 1024 * 1024);
        adopt_install_for_local_chat(
            &self.data_dir,
            install_id,
            ram,
            available_volume_bytes(&self.data_dir),
            set_active,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedLocalModelEntry {
    pub model_id: String,
    pub display_name: String,
    pub file_path: PathBuf,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedSwarmModel {
    pub install_id: String,
    pub artifact_id: String,
    pub model_id: String,
    pub filename: String,
    pub display_name: String,
    pub picker_display_name: String,
    pub format: String,
    pub runtime_path: String,
    pub total_bytes: u64,
    pub activated: bool,
}

pub fn compute_imported_model_key(existing: &BTreeMap<String, PathBuf>, canon: &Path) -> String {
    if let Some((k, _)) = existing.iter().find(|(_, p)| *p == canon) {
        return k.clone();
    }
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "swarm-model.gguf".into());
    let base = format!("imported:{name}");
    match existing.get(&base) {
        Some(other) if other != canon => format!(
            "imported:{name}#{}",
            &sha256_hex(canon.to_string_lossy().as_bytes())[..8]
        ),
        _ => base,
    }
}

fn path_is_inside_runtime_views(path: &Path, data_dir: &Path, canon_views: Option<&Path>) -> bool {
    path.starts_with(data_dir.join(RUNTIME_VIEWS))
        || canon_views.is_some_and(|r| path.starts_with(r))
        || fs::canonicalize(data_dir).is_ok_and(|r| path.starts_with(r.join(RUNTIME_VIEWS)))
}

fn runnable_import(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink())
        && inspect_imported_model(path).installed
}

fn pinned_artifact_files_intact(canon: &Path, files: &[ArtifactFileEntry]) -> bool {
    if files.is_empty() {
        return true;
    }
    let Some(base) = (if canon.is_file() {
        canon.parent()
    } else {
        Some(canon)
    }) else {
        return false;
    };
    files.iter().all(|e| {
        let n = e.path.trim();
        !matches!(n, "" | "." | "..")
            && !n.contains(['/', '\\'])
            && fs::symlink_metadata(base.join(n)).is_ok_and(|m| {
                !m.file_type().is_symlink()
                    && m.is_file()
                    && e.size_bytes.is_none_or(|s| m.len() == s)
            })
    })
}

fn pinned_runtime_path(art: &ModelArtifact, views_root: &Path) -> Option<PathBuf> {
    if !art.files_verified {
        return None;
    }
    let path = match &art.provenance {
        ArtifactProvenance::LocalFile { path } => path.as_str(),
        ArtifactProvenance::HuggingFace { .. } => art.local_dir.as_deref()?,
    };
    if fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
        return None;
    }
    fs::canonicalize(path)
        .ok()
        .filter(|c| c.starts_with(views_root))
}

pub fn load_valid_adopted_local_models_readonly(data_dir: &Path) -> Vec<AdoptedLocalModelEntry> {
    let (mut assigned, mut entries) = (BTreeMap::new(), Vec::new());
    if let Ok(m) = fs::symlink_metadata(PinnedArtifactStore::default_path(data_dir))
        && !m.file_type().is_symlink()
        && m.is_file()
        && let Ok(views_root) = fs::canonicalize(data_dir.join(RUNTIME_VIEWS))
    {
        for art in &PinnedArtifactStore::open(data_dir).data.artifacts {
            let Some(canon) = pinned_runtime_path(art, &views_root) else {
                continue;
            };
            if assigned.values().any(|p| p == &canon) {
                continue;
            }
            let insp = inspect_imported_model(&canon);
            if !insp.installed || !pinned_artifact_files_intact(&canon, &art.files) {
                continue;
            }
            let model_id = compute_imported_model_key(&assigned, &canon);
            assigned.insert(model_id.clone(), canon.clone());
            let (_, display_name) = imported_model_labels(&model_id, &canon);
            let pinned_bytes: u64 = art.files.iter().filter_map(|f| f.size_bytes).sum();
            let sha256 = art
                .files
                .iter()
                .find(|f| f.role == "weights" || f.role == "shard")
                .and_then(|f| f.sha256.clone())
                .or_else(|| art.files.iter().find_map(|f| f.sha256.clone()));
            entries.push(AdoptedLocalModelEntry {
                model_id,
                display_name,
                file_path: canon,
                size_bytes: if pinned_bytes > 0 {
                    pinned_bytes
                } else {
                    insp.total_bytes
                },
                sha256,
            });
        }
    }
    entries.extend(
        crate::domains::kv_cache::load_valid_persisted_imported_entries_readonly(
            data_dir,
            &mut assigned,
        ),
    );
    entries
}

impl DesktopService {
    pub(crate) fn model_share_manager(&self) -> Arc<ShareRuntimeManager> {
        share_slot(self).manager
    }
    pub(crate) fn model_share_proposals_epoch_counter(&self) -> Arc<AtomicU64> {
        share_slot(self).proposals_epoch
    }
    pub fn model_share_proposals_epoch(&self) -> u64 {
        share_slot(self).proposals_epoch.load(Ordering::Acquire)
    }

    pub fn model_share_service(&self) -> ModelShareService {
        let (_, profile, offline, _) = self.model_share_live_policy_with_epoch();
        let tor = (!offline && profile != SecurityProfile::LocalOnly)
            .then(|| self.discover_managed_tor_endpoint(true))
            .flatten();
        ModelShareService::with_runtime(self.data_dir(), share_slot(self).manager, tor)
    }

    pub fn model_share_live_policy(&self) -> (SecurityProfile, bool) {
        let (_, p, o, _) = self.model_share_live_policy_with_epoch();
        (p, o)
    }

    pub fn model_share_live_policy_with_epoch(&self) -> (u64, SecurityProfile, bool, bool) {
        let g = self.lock_inner();
        (
            g.meta.policy_epoch,
            wire_to_profile(&g.meta.security_profile),
            g.meta.offline_session_enforced,
            g.meta.locked,
        )
    }

    pub fn model_share_sandbox_posture(&self) -> WorkerSandboxPosture {
        probe_worker_sandbox_posture()
    }
    pub fn model_share_snapshot(&self) -> Result<ShareRuntimeSnapshot, String> {
        self.model_share_service().snapshot()
    }

    pub async fn model_share_sync_live_policy(&self) -> Result<cm_rt::PolicySyncOutcome, String> {
        let slot = share_slot(self);
        let _guard = slot.policy_sync_lock.lock().await;
        let share = ModelShareService::with_runtime(self.data_dir(), slot.manager, None);
        let mut total = 0usize;
        for _ in 0..8 {
            let pol = self.model_share_live_policy_with_epoch();
            let (_, profile, offline, locked) = pol;
            let mut out = share.enforce_policy_teardown(profile, offline).await?;
            if locked && direct_transfers_allowed(profile, offline) {
                out.stopped_live = out
                    .stopped_live
                    .saturating_add(share.stop_transfers(None).await?);
            }
            total = total.saturating_add(out.stopped_live);
            if self.model_share_live_policy_with_epoch() == pol {
                out.stopped_live = total;
                return Ok(out);
            }
        }
        Err("Model Share policy sync did not converge.".into())
    }

    pub fn model_share_enforce_policy_teardown_async(
        &self,
        _profile: SecurityProfile,
        _offline: bool,
    ) {
        let svc = OffRuntimeServiceHandle::new(self.clone());
        drop(self.runtime_bridge().spawn(async move {
            if let Err(err) = svc.get().model_share_sync_live_policy().await {
                eprintln!("Model Share policy sync failed: {err}");
            }
        }));
    }

    pub fn model_share_use_adopted_in_chat(
        &self,
        adopted: &AdoptedSwarmModel,
    ) -> WorkspaceAgentSnapshot {
        self.workspace_request_route_change_with_id(
            "local",
            Some(&adopted.model_id),
            &adopted.picker_display_name,
            false,
        )
    }

    pub fn model_share_sync_pinned_adopted_models(&self) -> usize {
        let dir = self.data_dir();
        let valid = load_valid_adopted_local_models_readonly(&dir);
        let canon_views = fs::canonicalize(dir.join(RUNTIME_VIEWS)).ok();
        let valid_paths: BTreeSet<_> = valid.iter().map(|e| e.file_path.as_path()).collect();
        let added = {
            let mut g = self.lock_inner();
            let ws = &mut g.workspace_agent;
            let models = &mut ws.imported_local_models;
            let before = models.len();
            models.retain(|_, p| {
                if path_is_inside_runtime_views(p, &dir, canon_views.as_deref()) {
                    valid_paths.contains(p.as_path())
                } else {
                    runnable_import(p)
                }
            });
            let pruned = models.len() < before;
            let mut added = 0;
            for entry in valid {
                if models.values().any(|p| p == &entry.file_path) {
                    continue;
                }
                let key = if models.contains_key(&entry.model_id) {
                    compute_imported_model_key(models, &entry.file_path)
                } else {
                    entry.model_id
                };
                models.insert(key, entry.file_path);
                added += 1;
            }
            if added == 0 && !pruned {
                return 0;
            }
            if added > 0 {
                ws.missing_local_model_override = None;
            }
            ws.local_models_refresh_gen = ws.local_models_refresh_gen.saturating_add(1);
            added
        };
        let _ = self.workspace_refresh_local_models();
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_model_share::bencode::parse_v1_torrent_bytes;
    use cloak_model_share::openface::verify_torrent_packing_profile;
    use tempfile::TempDir;

    fn minimal_test_gguf() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&1u64.to_le_bytes());
        b.extend_from_slice(&1u64.to_le_bytes());
        let key = b"general.architecture";
        b.extend_from_slice(&(key.len() as u64).to_le_bytes());
        b.extend_from_slice(key);
        b.extend_from_slice(&8u32.to_le_bytes());
        let val = b"qwen2";
        b.extend_from_slice(&(val.len() as u64).to_le_bytes());
        b.extend_from_slice(val);
        b.resize(4096, 0);
        b
    }

    #[test]
    fn service_pack_local_dir_uses_packing_v1_1_and_filters_auxiliary_imatrix_gguf() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("model-src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("qwen-Q4_K_M-imatrix.gguf"), minimal_test_gguf()).unwrap();
        fs::write(src.join("qwen-BF16-imatrix.gguf"), minimal_test_gguf()).unwrap();
        fs::write(src.join("LICENSE"), b"Apache-2.0\n").unwrap();

        let service = ModelShareService::new(tmp.path().join("data"));
        let inst = service
            .pack_local_dir_for_sharing(&src, "org/svc-v11", &"a".repeat(40), "Apache-2.0")
            .unwrap();
        let raw_torrent = fs::read(&inst.metainfo_path).unwrap();
        let parsed = parse_v1_torrent_bytes(&raw_torrent).unwrap();
        verify_torrent_packing_profile(&parsed, PackingProfile::V1_1).unwrap();
        let names: Vec<&str> = parsed
            .real_files()
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        assert_eq!(names, vec!["LICENSE", "qwen-Q4_K_M-imatrix.gguf"]);

        let adopted = service
            .adopt_install_for_local_chat(&inst.install_id, true)
            .unwrap();
        assert_eq!(adopted.format, "gguf");
        assert!(adopted.runtime_path.ends_with("qwen-Q4_K_M-imatrix.gguf"));
        assert!(is_auxiliary_gguf_path("qwen-BF16-imatrix.gguf"));
        assert!(is_runnable_gguf_weight_path("qwen-Q4_K_M-imatrix.gguf"));
    }
}
