//! Confined Swarm / Model Share service wrapper (`cloak_model_share::runtime::ShareRuntimeManager`).
//!
//! Enforces four strict boundaries:
//! 1. Ordinary curated downloads (`cloak_core::models`) stay completely separate from Swarm transfers.
//! 2. Transfer transport defaults to `DownloadTransportMode::HttpsOnly`; confined P2P requires
//!    explicit user consent plus an enforced OS sandbox (`Seatbelt` / `AppContainer` /
//!    `Landlock+seccomp`) and never falls back to unconfined transport.
//! 3. Optional seeding is strictly OFF by default, gated by stored `RedistributionRightsDecision`
//!    and `seed_blocks`, and unconditionally torn down via `sync_policy` + `stop_transfers`
//!    whenever security posture tightens to `LocalOnly`, `AnonCloud`, or `OfflineSession`.
//! 4. Adopted Swarm bundles (`adopt_install_for_local_chat`) register their verified runtime path
//!    and exact `model_id` / filename into `DesktopService`'s local picker model registry and
//!    refresh Wave 2A's off-lock `Arc<[LocalPickerModel]>` cache so `Local -> Models` and Chat
//!    see them immediately with zero disk scan during UI `render()`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cloak_core::local_models_studio::{
    ArtifactFileEntry, ArtifactProvenance, ModelArtifact, PinnedArtifactStore,
};
use cloak_core::models::detect_system_memory_gib;
use cloak_core::security_profile::SecurityProfile;
use cloak_model_share::nostrface::validate_nostrface_api_url_with_tor;

pub use cloak_model_share::contracts::{
    LocalMagnetInspection, LocalTorrentInspection, RedistributionRightsDecision, TrustBadge,
    inspect_local_torrent_bytes, inspect_magnet_uri,
};
pub use cloak_model_share::coordinator::{
    ActiveShareRecord, CommittedInstallRecord, SharingState, TransferJobPhase,
};
pub use cloak_model_share::mcp::{
    SwarmDownloadProposal, list_swarm_proposals, resolve_swarm_proposal,
};
pub use cloak_model_share::nostrface::{
    DEFAULT_NOSTRFACE_API, NOSTRFACE_TOR_ONION_MIRROR, NostrFaceCatalogEntry,
    NostrFaceCatalogResponse, fetch_nostrface_catalog,
};
pub use cloak_model_share::openface::{
    ControlPlaneContext, DEFAULT_OPENFACE_MIRROR, LocalPackCollectionReport,
    OPENFACE_HTTPS_MIRRORS, OPENFACE_TOR_ONION_MIRROR, OpenFaceAuditedItem, OpenFaceBrowseQuery,
    OpenFaceBrowseResponse, OpenFaceBrowseRow, OpenFaceDownloadFile, OpenFaceEndangeredItem,
    OpenFaceEndangeredResponse, OpenFaceError, OpenFaceSelection, PACKING_VERSION_V1_0,
    PACKING_VERSION_V1_1, PackingProfile, fetch_openface_browse_with_options,
    fetch_openface_endangered_slim, is_auxiliary_gguf_path, is_runnable_gguf_weight_path,
    mirror_url_is_tor_onion, select_files_for_include_patterns,
};
pub use cloak_model_share::pirateface::{
    DEFAULT_PIRATEFACE_API, PirateFaceHomeResponse, PirateFaceMakerModel, PirateFaceNeedsSeeder,
    PirateFaceQuantSummary, PirateFaceRepoLookup, PirateFaceSha256Hit, PirateFaceSpotlight,
    RemoteLookupStatus, Sha256ProvenanceResponse, fetch_pirateface_home, find_sha256_provenance,
    lookup_pirateface_repo,
};
pub use cloak_model_share::runtime::{
    AdoptInstallForChatResult, DownloadTransportMode, LiveTransferStatus, NostrFaceDownloadRequest,
    OpenFaceDownloadRequest, PirateFaceDownloadRequest, PolicySyncOutcome, SeedingPolicyConfig,
    SeedingPolicyPreset, ShareRuntimeManager, ShareRuntimeSnapshot, adopt_install_for_local_chat,
    available_volume_bytes, load_seeding_policy, save_seeding_policy,
};
pub use cloak_model_share::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
pub use cloak_model_share::serverless::{
    NOSTRFACE_OFFICIAL_PUBKEY_HEX, VerifiedNostrFaceEvent, VerifiedServerlessPointer,
    verify_serverless_pointer_json,
};
pub use cloak_model_share::snapshot::{
    SnapshotFileHit, SnapshotSyncResult, find_in_local_snapshot_by_sha256, search_local_snapshot,
    snapshot_local_status, sync_openface_snapshot,
};
pub use cloak_model_share::storage_interop::{
    CowTransferMode, CrossSeedIngestResult, CrossSeedMatchedFile, CrossSeedRepoMatch,
    CrossSeedScanResult, DiscoveredModelRoot, HfCacheExportResult, OllamaExportResult,
    WeightDedupeReport, discover_default_model_dirs, export_install_to_hf_cache,
    export_install_to_ollama, scan_and_dedupe_local_weights, scan_local_dirs_for_cross_seed,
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

fn share_slot_for_service(svc: &DesktopService) -> ServiceShareSlot {
    SERVICE_SHARE_MANAGERS.get_or_init(svc, |_| ServiceShareSlot::default())
}

/// Returns true only when external direct model transfers (HTTPS / confined P2P / seeding)
/// are permitted under the active security profile and offline session posture.
pub fn direct_model_transfers_allowed(
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> bool {
    !offline_session_enforced && profile == SecurityProfile::PrivateCloud
}

/// Plain-English explanation when direct Swarm transfers or seeding are blocked by policy.
pub fn blocked_swarm_transfer_reason(
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> String {
    match profile {
        _ if offline_session_enforced => concat!(
            "Offline Session is enforced. All Swarm downloads, catalog syncs, ",
            "and P2P seeding are blocked."
        ),
        SecurityProfile::LocalOnly => concat!(
            "Local only blocks all external Swarm transfers and seeding. ",
            "Switch to Private cloud to fetch verified bundles."
        ),
        SecurityProfile::AnonCloud => concat!(
            "Anonymous cloud pauses direct HTTPS and P2P Swarm transfers so your IP ",
            "is not exposed. Switch to Private cloud to transfer bundles."
        ),
        SecurityProfile::PrivateCloud => "",
    }
    .to_owned()
}

/// Returns true when a `LiveTransferStatus::phase` represents an in-flight transfer or seed.
pub fn is_active_transfer_phase(phase: &str) -> bool {
    matches!(
        phase,
        "checking" | "starting" | "downloading" | "verifying" | "seeding" | "stopping"
    )
}

/// Human-readable short badge for the detected OS confinement posture.
pub fn sandbox_posture_short_label(posture: &WorkerSandboxPosture) -> &'static str {
    if !posture.sandbox_enforced {
        return "P2P Disabled (No OS Sandbox)";
    }
    match posture.sandbox_mode.as_str() {
        "macos-seatbelt" => "Seatbelt",
        "windows-appcontainer" => "AppContainer",
        "linux-landlock-seccomp" => "Landlock+seccomp",
        _ => "Confined Worker",
    }
}

/// Enforces Boundary #2: `HttpsOnly` never silently enables P2P, and `P2pConfined` requires
/// both explicit user IP-disclosure consent and an enforced OS confinement sandbox.
pub fn validate_transport_boundary(
    transport: DownloadTransportMode,
    explicit_p2p_consent: bool,
    posture: &WorkerSandboxPosture,
) -> Result<(), String> {
    use DownloadTransportMode::{AutoHybrid, HttpsOnly, P2pConfined};
    match transport {
        P2pConfined if !explicit_p2p_consent => Err(concat!(
            "Explicit user consent is required before starting a confined P2P ",
            "download (exposes your IP address to peers)."
        )
        .into()),
        P2pConfined if !posture.p2p_allowed() => Err(format!(
            "Confined P2P requires an active OS sandbox: {}",
            posture.detail
        )),
        AutoHybrid if !explicit_p2p_consent => Err(concat!(
            "Explicit user consent is required before enabling hybrid P2P ",
            "downloads (exposes your IP address to peers)."
        )
        .into()),
        HttpsOnly | P2pConfined | AutoHybrid => Ok(()),
    }
}

fn require_direct_transfer(profile: SecurityProfile, offline: bool) -> Result<(), String> {
    if direct_model_transfers_allowed(profile, offline) {
        Ok(())
    } else {
        Err(blocked_swarm_transfer_reason(profile, offline))
    }
}

/// Result of offline zero-network inspection of a local `.torrent` file or `magnet:?` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmInspectResult {
    Magnet(LocalMagnetInspection),
    Torrent(LocalTorrentInspection),
}

fn catalog_context_with_tor<'a>(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    offline_only: bool,
    tor_socks_proxy: Option<&'a str>,
    via_tor: bool,
) -> Result<ControlPlaneContext<'a>, OpenFaceError> {
    if !offline_only {
        if via_tor {
            if offline_session_enforced || profile == SecurityProfile::LocalOnly {
                return Err(OpenFaceError::PolicyDenied(blocked_swarm_transfer_reason(
                    profile,
                    offline_session_enforced,
                )));
            }
            if tor_socks_proxy.is_none() {
                return Err(OpenFaceError::PolicyDenied(
                    "Cloak's Tor proxy is not running. Start Tor before using Tor or .onion mirrors."
                        .into(),
                ));
            }
        } else {
            require_direct_transfer(profile, offline_session_enforced)
                .map_err(OpenFaceError::PolicyDenied)?;
        }
    }
    Ok(ControlPlaneContext {
        tor_socks_proxy: via_tor.then_some(tor_socks_proxy).flatten(),
        via_tor,
        profile,
        offline_session_enforced,
    })
}
fn download_uses_p2p(
    profile: SecurityProfile,
    offline: bool,
    mode: DownloadTransportMode,
    consent: bool,
) -> Result<bool, OpenFaceError> {
    require_direct_transfer(profile, offline).map_err(OpenFaceError::PolicyDenied)?;
    validate_transport_boundary(mode, consent, &probe_worker_sandbox_posture())
        .map_err(OpenFaceError::PolicyDenied)?;
    Ok(matches!(
        mode,
        DownloadTransportMode::P2pConfined | DownloadTransportMode::AutoHybrid
    ))
}

/// Input parameters for starting a real OpenFace verified download.
#[derive(Debug, Clone)]
pub struct SwarmOpenFaceStartInput {
    pub selection: OpenFaceSelection,
    pub include_patterns: Vec<String>,
    pub transport_mode: DownloadTransportMode,
    pub allow_dht: bool,
    pub via_tor: bool,
    pub explicit_p2p_consent: bool,
}

/// Input parameters for starting a real Pirate Face verified download.
#[derive(Debug, Clone, Default)]
pub struct SwarmPirateFaceStartInput {
    pub api_base: Option<String>,
    pub repo_id: String,
    pub quant: Option<String>,
    pub include_patterns: Vec<String>,
    pub license_hint: Option<String>,
    pub expected_revision: Option<String>,
    pub expected_infohash: Option<String>,
    pub expected_manifest_fingerprint: Option<String>,
    pub transport_mode: DownloadTransportMode,
    pub allow_dht: bool,
    pub via_tor: bool,
    pub explicit_p2p_consent: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SwarmNostrFaceStartInput {
    pub preverified_event: Option<VerifiedNostrFaceEvent>,
    pub api_base: Option<String>,
    pub repo_id: String,
    pub include_patterns: Vec<String>,
    pub expected_revision: Option<String>,
    pub expected_infohash_v2: Option<String>,
    pub transport_mode: DownloadTransportMode,
    pub allow_dht: bool,
    pub via_tor: bool,
    pub explicit_p2p_consent: bool,
}

#[derive(Debug, Clone, Default)]
pub struct OfflineSha256LookupResult {
    pub query_sha256: String,
    pub openface_matches: Vec<SnapshotFileHit>,
    pub nostrface_matches: Vec<NostrFaceCatalogEntry>,
}

/// Input parameters for starting an explicitly authorized read-only confined seeding session.
#[derive(Debug, Clone)]
pub struct SwarmSeedStartInput {
    pub install_id: String,
    pub upload_cap_bps: Option<u64>,
    pub allow_dht: bool,
    pub explicit_seed_consent: bool,
}

/// Verified, intact on-disk Swarm-adopted local model ready for `WorkspaceAgentState`,
/// `LocalPickerModel`, and `resolve_builtin_local_endpoint` on cold relaunch (zero writes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedLocalModelEntry {
    pub model_id: String,
    pub display_name: String,
    pub file_path: PathBuf,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

/// Verified Swarm bundle adopted into Cloak's local Chat / Models inventory.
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

/// Thin real service wrapper around `ShareRuntimeManager` bound to one Cloak `data_dir`.
#[derive(Clone)]
pub struct ModelShareService {
    data_dir: PathBuf,
    manager: Arc<ShareRuntimeManager>,
    tor_socks_proxy: Option<String>,
}

// Each catalog supplies its own selection and pins. Transport and consent stay identical.
macro_rules! verified_download {
    ($method:ident($input:ident: $ty:ty, $onion_hint:expr) => $start:ident($request:ident) {
        $($field:ident: $value:expr,)+
    }) => {
        pub async fn $method(
            &self,
            $input: $ty,
            profile: SecurityProfile,
            offline_session_enforced: bool,
        ) -> Result<LiveTransferStatus, OpenFaceError> {
            let use_p2p = download_uses_p2p(
                profile,
                offline_session_enforced,
                $input.transport_mode,
                $input.explicit_p2p_consent,
            )?;
            let via_tor = $input.via_tor || mirror_url_is_tor_onion($onion_hint);
            if via_tor && self.tor_socks_proxy.is_none() {
                return Err(OpenFaceError::PolicyDenied(
                    "Cloak's Tor proxy is not running. Start Tor before using Tor or .onion mirrors."
                        .into(),
                ));
            }
            let request = $request {
                data_dir: self.data_dir.clone(),
                $($field: $value,)+
                include_patterns: $input.include_patterns,
                use_p2p,
                transport_mode: Some($input.transport_mode),
                allow_dht: use_p2p && $input.allow_dht,
                tor_socks_proxy: via_tor.then(|| self.tor_socks_proxy.clone()).flatten(),
                via_tor,
                profile,
                offline_session_enforced,
                explicit_p2p_consent: use_p2p && $input.explicit_p2p_consent,
            };
            self.manager.$start(request).await
        }
    };
}

impl ModelShareService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_manager(data_dir, Arc::default())
    }

    pub fn with_manager(data_dir: PathBuf, manager: Arc<ShareRuntimeManager>) -> Self {
        Self {
            data_dir,
            manager,
            tor_socks_proxy: None,
        }
    }

    pub fn with_tor_proxy(mut self, tor_socks_proxy: Option<String>) -> Self {
        self.tor_socks_proxy = tor_socks_proxy;
        self
    }

    pub fn tor_socks_proxy(&self) -> Option<&str> {
        self.tor_socks_proxy.as_deref()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn manager(&self) -> &Arc<ShareRuntimeManager> {
        &self.manager
    }

    pub fn probe_worker_sandbox_posture() -> WorkerSandboxPosture {
        probe_worker_sandbox_posture()
    }

    pub fn snapshot(&self) -> Result<ShareRuntimeSnapshot, String> {
        self.manager.snapshot(&self.data_dir)
    }

    pub fn local_snapshot_status(&self) -> Option<SnapshotSyncResult> {
        snapshot_local_status(&self.data_dir)
    }

    pub fn search_offline_catalog(
        &self,
        query: &OpenFaceBrowseQuery,
    ) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
        search_local_snapshot(&self.data_dir, query)
    }

    pub fn find_sha256_provenance_offline(
        &self,
        sha256_hex: &str,
    ) -> Result<OfflineSha256LookupResult, OpenFaceError> {
        let norm = sha256_hex.trim().to_ascii_lowercase();
        if norm.len() != 64 || !norm.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(OpenFaceError::PolicyDenied(
                "Enter a SHA-256 hash with 64 hexadecimal digits.".into(),
            ));
        }
        if self.data_dir.as_os_str().is_empty()
            || !self.data_dir.is_dir()
            || fs::read_dir(&self.data_dir).is_ok_and(|mut entries| entries.next().is_none())
        {
            return Ok(OfflineSha256LookupResult {
                query_sha256: norm,
                ..Default::default()
            });
        }
        // Do not open the SQLite index on a profile with no OpenFace snapshot.
        let openface_matches = if snapshot_local_status(&self.data_dir).is_some() {
            find_in_local_snapshot_by_sha256(&self.data_dir, &norm)?
        } else {
            Vec::new()
        };
        let nostrface_matches =
            cloak_model_share::find_in_cached_nostrface_by_sha256(&self.data_dir, &norm);
        Ok(OfflineSha256LookupResult {
            query_sha256: norm,
            openface_matches,
            nostrface_matches,
        })
    }

    pub async fn sync_offline_snapshot(
        &self,
        mirror_url: Option<&str>,
        force_refresh: bool,
        offline_only: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<SnapshotSyncResult, OpenFaceError> {
        let via_tor = mirror_url_is_tor_onion(mirror_url)
            || (profile == SecurityProfile::AnonCloud && !offline_session_enforced);
        self.sync_offline_snapshot_with_tor(
            mirror_url,
            force_refresh,
            offline_only,
            via_tor,
            profile,
            offline_session_enforced,
        )
        .await
    }

    pub async fn sync_offline_snapshot_with_tor(
        &self,
        mirror_url: Option<&str>,
        force_refresh: bool,
        offline_only: bool,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<SnapshotSyncResult, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(mirror_url);
        let eff_mirror = if tor_routed && mirror_url.is_none() {
            Some(OPENFACE_TOR_ONION_MIRROR)
        } else {
            mirror_url
        };
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            offline_only,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        sync_openface_snapshot(
            &self.data_dir,
            eff_mirror,
            force_refresh,
            offline_only,
            context,
        )
        .await
    }

    pub async fn browse_openface_live(
        &self,
        mut query: OpenFaceBrowseQuery,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(query.mirror_url.as_deref());
        if tor_routed && query.mirror_url.is_none() {
            query.mirror_url = Some(OPENFACE_TOR_ONION_MIRROR.into());
        }
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            false,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        fetch_openface_browse_with_options(
            &query,
            context.profile,
            context.offline_session_enforced,
            context.tor_socks_proxy,
            context.via_tor,
        )
        .await
    }

    pub async fn fetch_openface_endangered(
        &self,
        mirror_url: Option<&str>,
        limit: Option<u32>,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<OpenFaceEndangeredResponse, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(mirror_url);
        let eff_mirror = if tor_routed && mirror_url.is_none() {
            Some(OPENFACE_TOR_ONION_MIRROR)
        } else {
            mirror_url
        };
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            false,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        fetch_openface_endangered_slim(eff_mirror, limit, context).await
    }

    pub async fn fetch_pirateface_home(
        &self,
        api_base: Option<&str>,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<PirateFaceHomeResponse, OpenFaceError> {
        let via_tor = mirror_url_is_tor_onion(api_base)
            || (profile == SecurityProfile::AnonCloud && !offline_session_enforced);
        self.fetch_pirateface_home_with_tor(api_base, via_tor, profile, offline_session_enforced)
            .await
    }

    pub async fn fetch_pirateface_home_with_tor(
        &self,
        api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<PirateFaceHomeResponse, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(api_base);
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            false,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        fetch_pirateface_home(Some(&self.data_dir), api_base, context).await
    }

    pub fn load_cached_nostrface_catalog(&self) -> Option<NostrFaceCatalogResponse> {
        cloak_model_share::load_cached_nostrface_catalog(&self.data_dir)
    }

    pub async fn fetch_nostrface_catalog(
        &self,
        api_base: Option<&str>,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        self.sync_nostrface_catalog(api_base, false, false, profile, offline_session_enforced)
            .await
    }

    pub async fn fetch_nostrface_catalog_with_tor(
        &self,
        api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        self.sync_nostrface_catalog_with_tor(
            api_base,
            false,
            false,
            via_tor,
            profile,
            offline_session_enforced,
        )
        .await
    }

    pub async fn sync_nostrface_catalog(
        &self,
        api_base: Option<&str>,
        force_refresh: bool,
        offline_only: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let via_tor = !offline_only
            && (mirror_url_is_tor_onion(api_base)
                || (profile == SecurityProfile::AnonCloud && !offline_session_enforced));
        self.sync_nostrface_catalog_with_tor(
            api_base,
            force_refresh,
            offline_only,
            via_tor,
            profile,
            offline_session_enforced,
        )
        .await
    }

    pub async fn sync_nostrface_catalog_with_tor(
        &self,
        api_base: Option<&str>,
        force_refresh: bool,
        offline_only: bool,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let tor_routed = !offline_only && (via_tor || mirror_url_is_tor_onion(api_base));
        if !tor_routed
            && !offline_only
            && api_base.is_some()
            && direct_model_transfers_allowed(profile, offline_session_enforced)
        {
            validate_nostrface_api_url_with_tor(api_base, false)?;
        }
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            offline_only,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        cloak_model_share::sync_nostrface_catalog(
            Some(&self.data_dir),
            api_base,
            force_refresh,
            offline_only,
            context,
        )
        .await
    }

    pub async fn fetch_nostrface_from_relays(
        &self,
        relays: Option<&[String]>,
        limit: usize,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let via_tor = profile == SecurityProfile::AnonCloud && !offline_session_enforced;
        self.fetch_nostrface_from_relays_with_tor(
            relays,
            limit,
            via_tor,
            profile,
            offline_session_enforced,
        )
        .await
    }

    pub async fn fetch_nostrface_from_relays_with_tor(
        &self,
        relays: Option<&[String]>,
        limit: usize,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            false,
            self.tor_socks_proxy.as_deref(),
            via_tor || (profile == SecurityProfile::AnonCloud && !offline_session_enforced),
        )?;
        cloak_model_share::fetch_nostrface_catalog_from_relays(
            Some(&self.data_dir),
            relays,
            limit,
            context,
        )
        .await
    }

    pub async fn lookup_pirateface_repo(
        &self,
        api_base: Option<&str>,
        repo_id: &str,
        quant: Option<&str>,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<PirateFaceRepoLookup, OpenFaceError> {
        let via_tor = mirror_url_is_tor_onion(api_base)
            || (profile == SecurityProfile::AnonCloud && !offline_session_enforced);
        self.lookup_pirateface_repo_with_tor(
            api_base,
            repo_id,
            quant,
            via_tor,
            profile,
            offline_session_enforced,
        )
        .await
    }

    pub async fn lookup_pirateface_repo_with_tor(
        &self,
        api_base: Option<&str>,
        repo_id: &str,
        quant: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<PirateFaceRepoLookup, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(api_base);
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            false,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        lookup_pirateface_repo(Some(&self.data_dir), api_base, repo_id, quant, context).await
    }

    pub async fn find_sha256_provenance(
        &self,
        sha256_hex: &str,
        include_pirateface: bool,
        pirateface_api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<Sha256ProvenanceResponse, OpenFaceError> {
        let tor_routed = via_tor || mirror_url_is_tor_onion(pirateface_api_base);
        let context = catalog_context_with_tor(
            profile,
            offline_session_enforced,
            !include_pirateface,
            self.tor_socks_proxy.as_deref(),
            tor_routed,
        )?;
        find_sha256_provenance(
            &self.data_dir,
            sha256_hex,
            include_pirateface,
            pirateface_api_base,
            context,
        )
        .await
    }

    /// Zero-network local inspection of a `magnet:?` URI or local `.torrent` file path.
    pub fn inspect_torrent_or_magnet(&self, raw_input: &str) -> Result<SwarmInspectResult, String> {
        let trimmed = raw_input.trim();
        if trimmed.is_empty() {
            return Err("Enter a magnet:? URI or local .torrent file path to inspect.".into());
        }
        if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("magnet:") {
            return inspect_magnet_uri(trimmed, &[])
                .map(SwarmInspectResult::Magnet)
                .map_err(|e| e.to_string());
        }
        let path = Path::new(trimmed);
        let meta = fs::symlink_metadata(path)
            .map_err(|e| format!("Could not read '{}': {e}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(
                "Refused: path must be a regular local .torrent file (no symlinks).".into(),
            );
        }
        let max_bytes = cloak_model_share::bencode::MAX_METAINFO_BYTES as u64;
        if meta.len() > max_bytes {
            return Err(format!(
                "Torrent file exceeds maximum inspectable size ({max_bytes} bytes)."
            ));
        }
        let bytes = fs::read(path).map_err(|e| format!("Failed to read torrent file: {e}"))?;
        inspect_local_torrent_bytes(&bytes, &[])
            .map(SwarmInspectResult::Torrent)
            .map_err(|e| e.to_string())
    }

    /// Zero-network Ed25519 verification of a BEP-44 DHT JSON record or Nostr NIP-35 event.
    pub fn verify_serverless_pointer(
        &self,
        raw_json: &str,
    ) -> Result<VerifiedServerlessPointer, OpenFaceError> {
        verify_serverless_pointer_json(raw_json, None)
    }

    pub fn list_swarm_proposals(&self) -> Result<Vec<SwarmDownloadProposal>, String> {
        list_swarm_proposals(&self.data_dir)
    }

    pub fn resolve_swarm_proposal(
        &self,
        proposal_id: &str,
        new_status: &str,
    ) -> Result<bool, String> {
        resolve_swarm_proposal(&self.data_dir, proposal_id, new_status)
    }

    verified_download! {
        start_openface_download(input: SwarmOpenFaceStartInput, Some(&input.selection.mirror_url)) =>
        start_openface_download_with_options(OpenFaceDownloadRequest) {
            selection: input.selection,
        }
    }

    verified_download! {
        start_pirateface_download(input: SwarmPirateFaceStartInput, input.api_base.as_deref()) =>
        start_pirateface_download(PirateFaceDownloadRequest) {
            api_base: input.api_base,
            repo_id: input.repo_id,
            quant: input.quant,
            license_hint: input.license_hint,
            expected_revision: input.expected_revision,
            expected_infohash: input.expected_infohash,
            expected_manifest_fingerprint: input.expected_manifest_fingerprint,
        }
    }

    verified_download! {
        start_nostrface_download(input: SwarmNostrFaceStartInput, input.api_base.as_deref()) =>
        start_nostrface_download(NostrFaceDownloadRequest) {
            preverified_event: input.preverified_event,
            api_base: input.api_base
                .map(|base| validate_nostrface_api_url_with_tor(Some(&base), input.via_tor || mirror_url_is_tor_onion(Some(&base))))
                .transpose()?,
            repo_id: input.repo_id,
            expected_revision: input.expected_revision,
            expected_infohash_v2: input.expected_infohash_v2,
        }
    }

    /// Starts optional read-only confined seeding strictly gated by explicit consent,
    /// active OS sandbox, live policy, and stored `RedistributionRightsDecision` / `seed_blocks`.
    pub async fn start_seed_for_install(
        &self,
        input: SwarmSeedStartInput,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<LiveTransferStatus, String> {
        require_direct_transfer(profile, offline_session_enforced)?;
        if !input.explicit_seed_consent {
            return Err(concat!(
                "Seeding is off by default. Enable seeding explicitly before sharing ",
                "verified model weights."
            )
            .into());
        }
        let posture = probe_worker_sandbox_posture();
        if !posture.p2p_allowed() {
            return Err(format!(
                "Confined seeding requires an active OS sandbox: {}",
                posture.detail
            ));
        }
        let snap = self.snapshot()?;
        if !snap.coordinator.installs.contains_key(&input.install_id) {
            return Err(format!(
                "Committed bundle '{}' was not found on this device.",
                input.install_id
            ));
        }
        if let Some(reason) = snap.seed_blocks.get(&input.install_id) {
            return Err(format!(
                "Seeding blocked for '{}': {reason}",
                input.install_id
            ));
        }
        self.manager
            .start_seed_for_install(
                self.data_dir.clone(),
                input.install_id,
                input.upload_cap_bps,
                input.allow_dht,
                profile,
                offline_session_enforced,
                input.explicit_seed_consent,
            )
            .await
    }

    pub async fn stop_transfers(&self, target_id: Option<&str>) -> Result<usize, String> {
        self.manager.stop_transfers(&self.data_dir, target_id).await
    }

    /// Queries the live runtime manager (never a cached UI snapshot) and stops every active
    /// seeding session, surfacing any unconfirmed stop error honestly.
    pub async fn stop_active_seeds(&self) -> Result<usize, String> {
        let seeds = self
            .snapshot()?
            .live_transfers
            .into_iter()
            .filter(|transfer| {
                transfer.kind == "seed" && is_active_transfer_phase(&transfer.phase)
            });
        let mut stopped = 0usize;
        let mut first_err = None;
        for seed in seeds {
            match self.stop_transfers(Some(&seed.id)).await {
                Ok(count) => stopped = stopped.saturating_add(count),
                Err(err) => {
                    first_err.get_or_insert(err);
                }
            }
        }
        first_err.map_or(Ok(stopped), Err)
    }

    /// Unconditionally syncs policy to `ShareRuntimeManager` and stops every live transfer/seed
    /// whenever posture tightens to `LocalOnly`, `AnonCloud`, or `OfflineSession`.
    pub async fn enforce_policy_teardown(
        &self,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<PolicySyncOutcome, String> {
        let mut outcome = self
            .manager
            .sync_policy(&self.data_dir, profile, offline_session_enforced)
            .await?;
        if !direct_model_transfers_allowed(profile, offline_session_enforced) {
            let extra = self.stop_transfers(None).await?;
            outcome.stopped_live = outcome.stopped_live.saturating_add(extra);
        }
        Ok(outcome)
    }

    pub fn adopt_install_for_local_chat(
        &self,
        install_id: &str,
        set_active: bool,
    ) -> Result<AdoptInstallForChatResult, String> {
        let host_ram_bytes = detect_system_memory_gib()
            .unwrap_or(16)
            .saturating_mul(1024 * 1024 * 1024);
        let free_disk = available_volume_bytes(&self.data_dir);
        adopt_install_for_local_chat(
            &self.data_dir,
            install_id,
            host_ram_bytes,
            free_disk,
            set_active,
        )
    }

    pub fn dedupe_local_weights(
        &self,
        dirs: &[PathBuf],
        apply_cow: bool,
    ) -> Result<WeightDedupeReport, OpenFaceError> {
        scan_and_dedupe_local_weights(&self.data_dir, dirs, apply_cow)
    }

    pub fn discover_model_cache_dirs(&self) -> Vec<DiscoveredModelRoot> {
        discover_default_model_dirs()
    }

    pub fn scan_cross_seed_dirs(
        &self,
        dirs: &[PathBuf],
    ) -> Result<CrossSeedScanResult, OpenFaceError> {
        scan_local_dirs_for_cross_seed(&self.data_dir, dirs, None)
    }

    pub fn ingest_cross_seed_repo(
        &self,
        infohash_v2: &str,
        matched_files: &[CrossSeedMatchedFile],
    ) -> Result<CrossSeedIngestResult, OpenFaceError> {
        self.manager
            .ingest_cross_seed_repo(&self.data_dir, infohash_v2, matched_files)
    }

    pub fn export_install_to_hf_cache(
        &self,
        install_id: &str,
        hub_dir_override: Option<&Path>,
        preserve_existing_ref: bool,
    ) -> Result<HfCacheExportResult, OpenFaceError> {
        export_install_to_hf_cache(
            &self.data_dir,
            install_id,
            hub_dir_override,
            preserve_existing_ref,
        )
    }

    pub fn export_install_to_ollama(
        &self,
        install_id: &str,
        model_name_override: Option<&str>,
        invoke_cli: bool,
    ) -> Result<OllamaExportResult, OpenFaceError> {
        export_install_to_ollama(&self.data_dir, install_id, model_name_override, invoke_cli)
    }

    pub fn load_seeding_policy(&self) -> SeedingPolicyConfig {
        load_seeding_policy(&self.data_dir)
    }

    pub fn save_seeding_policy(
        &self,
        cfg: SeedingPolicyConfig,
    ) -> Result<SeedingPolicyConfig, String> {
        save_seeding_policy(&self.data_dir, cfg)
    }

    pub fn pack_local_dir_for_sharing(
        &self,
        source_dir: &Path,
        repo_id: &str,
        revision_sha: &str,
        license_spdx: &str,
    ) -> Result<CommittedInstallRecord, String> {
        self.manager.pack_local_dir_for_sharing(
            &self.data_dir,
            source_dir,
            repo_id,
            revision_sha,
            license_spdx,
        )
    }

    pub fn telemetry_flags(&self) -> (bool, bool, bool) {
        self.manager.telemetry_flags()
    }
}

pub fn compute_imported_model_key(existing: &BTreeMap<String, PathBuf>, canon: &Path) -> String {
    if let Some((key, _)) = existing.iter().find(|(_, p)| *p == canon) {
        return key.clone();
    }
    let filename = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "swarm-model.gguf".into());
    let base_key = format!("imported:{filename}");
    match existing.get(&base_key) {
        Some(other) if other != canon => {
            let tag = &sha256_hex(canon.to_string_lossy().as_bytes())[..8];
            format!("imported:{filename}#{tag}")
        }
        _ => base_key,
    }
}

fn path_is_inside_runtime_views(path: &Path, data_dir: &Path, canon_views: Option<&Path>) -> bool {
    path.starts_with(data_dir.join(RUNTIME_VIEWS))
        || canon_views.is_some_and(|root| path.starts_with(root))
        || fs::canonicalize(data_dir).is_ok_and(|root| path.starts_with(root.join(RUNTIME_VIEWS)))
}

fn runnable_import(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink())
        && inspect_imported_model(path).installed
}

fn pinned_artifact_files_intact(canon_target: &Path, files: &[ArtifactFileEntry]) -> bool {
    if files.is_empty() {
        return true;
    }
    let base_dir = if canon_target.is_file() {
        let Some(parent) = canon_target.parent() else {
            return false;
        };
        parent
    } else {
        canon_target
    };
    files.iter().all(|entry| {
        let name = entry.path.trim();
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\'])
            && fs::symlink_metadata(base_dir.join(name)).is_ok_and(|meta| {
                !meta.file_type().is_symlink()
                    && meta.is_file()
                    && entry.size_bytes.is_none_or(|size| meta.len() == size)
            })
    })
}

fn pinned_runtime_path(artifact: &ModelArtifact, views_root: &Path) -> Option<PathBuf> {
    if !artifact.files_verified {
        return None;
    }
    let path = match &artifact.provenance {
        ArtifactProvenance::LocalFile { path } => path.as_str(),
        ArtifactProvenance::HuggingFace { .. } => artifact.local_dir.as_deref()?,
    };
    if fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
        return None;
    }
    let canon = fs::canonicalize(path).ok()?;
    canon.starts_with(views_root).then_some(canon)
}

/// Pure, side-effect-free loader returning every verified, intact on-disk Swarm-adopted local
/// model pinned inside `data_dir/local-model-pins.json` and living under
/// `data_dir/model-share/runtime-views/` (ZERO disk writes on blank profiles).
///
/// Single source of truth shared by `DesktopService::model_share_sync_pinned_adopted_models`,
/// `Local -> Models` / `Local -> Swarm`, and `WorkspaceAgentState` cold relaunch hydration.
pub fn load_valid_adopted_local_models_readonly(data_dir: &Path) -> Vec<AdoptedLocalModelEntry> {
    let mut assigned = BTreeMap::new();
    let mut entries = Vec::new();

    if let Ok(pins_meta) = fs::symlink_metadata(PinnedArtifactStore::default_path(data_dir))
        && !pins_meta.file_type().is_symlink()
        && pins_meta.is_file()
        && let Ok(views_root) = fs::canonicalize(data_dir.join(RUNTIME_VIEWS))
    {
        let store = PinnedArtifactStore::open(data_dir);
        for art in &store.data.artifacts {
            let Some(canon) = pinned_runtime_path(art, &views_root) else {
                continue;
            };
            if assigned.values().any(|path| path == &canon) {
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
            let size_bytes = if pinned_bytes > 0 {
                pinned_bytes
            } else {
                insp.total_bytes
            };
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
                size_bytes,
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

fn register_verified_path_in_workspace(
    svc: &DesktopService,
    runtime_path: &Path,
) -> Result<(String, String, String, u64), String> {
    let display = runtime_path.display();
    let raw_meta = fs::symlink_metadata(runtime_path)
        .map_err(|err| format!("Adopted runtime path '{display}' is unavailable on disk: {err}"))?;
    if raw_meta.file_type().is_symlink() {
        return Err(format!("Refusing symlinked runtime path '{display}'."));
    }
    let insp = inspect_imported_model(runtime_path);
    if !insp.installed {
        return Err(format!(
            "Adopted runtime path '{display}' is not a runnable GGUF file or MLX directory."
        ));
    }
    let canon = fs::canonicalize(runtime_path).unwrap_or_else(|_| runtime_path.to_path_buf());
    let data_dir = svc.data_dir();
    let canon_views = fs::canonicalize(data_dir.join(RUNTIME_VIEWS)).ok();
    let mut guard = svc.inner.lock().expect("service lock");
    let workspace = &mut guard.workspace_agent;
    let models = &mut workspace.imported_local_models;
    models.retain(|_, path| {
        !path_is_inside_runtime_views(path, &data_dir, canon_views.as_deref())
            || runnable_import(path)
    });
    let model_id = compute_imported_model_key(models, &canon);
    models.insert(model_id.clone(), canon.clone());
    workspace.missing_local_model_override = None;
    workspace.local_models_refresh_gen = workspace.local_models_refresh_gen.saturating_add(1);
    let (manifest_name, picker_display_name) = imported_model_labels(&model_id, &canon);
    Ok((
        model_id,
        manifest_name,
        picker_display_name,
        insp.total_bytes,
    ))
}

impl DesktopService {
    pub(crate) fn model_share_manager(&self) -> Arc<ShareRuntimeManager> {
        share_slot_for_service(self).manager
    }

    pub(crate) fn model_share_proposals_epoch_counter(&self) -> Arc<AtomicU64> {
        share_slot_for_service(self).proposals_epoch
    }

    /// Lock-free monotonic epoch bumped whenever a connected agent queues a Swarm MCP proposal.
    pub fn model_share_proposals_epoch(&self) -> u64 {
        share_slot_for_service(self)
            .proposals_epoch
            .load(Ordering::Acquire)
    }

    /// Discovers Cloak's live Tor SOCKS5 proxy for Swarm control-plane `.onion`/Tor queries.
    /// Always returns `None` when `LocalOnly` or `OfflineSession` is active (zero socket probe).
    pub fn model_share_tor_proxy(&self) -> Option<String> {
        let (_, profile, offline, _) = self.model_share_live_policy_with_epoch();
        if offline || profile == SecurityProfile::LocalOnly {
            return None;
        }
        self.discover_managed_tor_endpoint(true)
    }

    /// Returns this service instance's isolated `ModelShareService` bound to `self.data_dir()`,
    /// wired with Cloak's live Tor SOCKS5 proxy whenever permitted by the active posture.
    pub fn model_share_service(&self) -> ModelShareService {
        let slot = share_slot_for_service(self);
        ModelShareService::with_manager(self.data_dir(), slot.manager)
            .with_tor_proxy(self.model_share_tor_proxy())
    }

    /// Reads the live `(SecurityProfile, offline_session_enforced)` posture for Swarm gating.
    pub fn model_share_live_policy(&self) -> (SecurityProfile, bool) {
        let (_, profile, offline, _) = self.model_share_live_policy_with_epoch();
        (profile, offline)
    }

    /// Read the epoch, profile, offline setting and lock state together.
    pub fn model_share_live_policy_with_epoch(&self) -> (u64, SecurityProfile, bool, bool) {
        let g = self.inner.lock().expect("service lock");
        (
            g.meta.policy_epoch,
            wire_to_profile(&g.meta.security_profile),
            g.meta.offline_session_enforced,
            g.meta.locked,
        )
    }

    pub fn model_share_sandbox_posture(&self) -> WorkerSandboxPosture {
        ModelShareService::probe_worker_sandbox_posture()
    }

    pub fn model_share_snapshot(&self) -> Result<ShareRuntimeSnapshot, String> {
        self.model_share_service().snapshot()
    }

    pub fn model_share_search_offline_catalog(
        &self,
        query: &OpenFaceBrowseQuery,
    ) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
        self.model_share_service().search_offline_catalog(query)
    }

    /// Serialized, monotonic live-policy convergence for `ShareRuntimeManager`: always reads the
    /// authoritative `(policy_epoch, SecurityProfile, offline_session_enforced)` from `self.inner`
    /// under a per-service async lock so concurrent rapid profile toggles can NEVER regress
    /// `LocalOnly` or `OfflineSession` back to `PrivateCloud`.
    pub async fn model_share_sync_live_policy(&self) -> Result<PolicySyncOutcome, String> {
        let slot = share_slot_for_service(self);
        let _guard = slot.policy_sync_lock.lock().await;
        let share = ModelShareService::with_manager(self.data_dir(), slot.manager);
        let mut total_stopped = 0usize;
        for _ in 0..8 {
            let policy = self.model_share_live_policy_with_epoch();
            let (_, profile, offline, locked) = policy;
            let mut outcome = share.enforce_policy_teardown(profile, offline).await?;
            if locked && direct_model_transfers_allowed(profile, offline) {
                let extra = share.manager.stop_transfers(&self.data_dir(), None).await?;
                outcome.stopped_live = outcome.stopped_live.saturating_add(extra);
            }
            total_stopped = total_stopped.saturating_add(outcome.stopped_live);
            if self.model_share_live_policy_with_epoch() == policy {
                outcome.stopped_live = total_stopped;
                return Ok(outcome);
            }
        }
        Err("Model Share policy sync did not converge.".into())
    }

    /// Triggers an immediate serialized off-thread live-policy sync & teardown (`sync_policy` +
    /// `stop_transfers`) on the shared Tokio runtime whenever security posture changes.
    pub fn model_share_enforce_policy_teardown_async(
        &self,
        _profile: SecurityProfile,
        _offline_session_enforced: bool,
    ) {
        let svc = OffRuntimeServiceHandle::new(self.clone());
        drop(self.runtime_bridge().spawn(async move {
            if let Err(err) = svc.get().model_share_sync_live_policy().await {
                eprintln!("Model Share policy sync failed: {err}");
            }
        }));
    }

    /// Adopts a committed, SHA-256-verified Swarm bundle into Cloak's local models inventory,
    /// registers its verified runtime path for Chat's off-lock picker cache, and immediately
    /// refreshes Wave 2A's off-lock `Arc<[LocalPickerModel]>` cache on the caller's thread.
    pub fn model_share_adopt_install_for_chat(
        &self,
        install_id: &str,
        set_active: bool,
    ) -> Result<AdoptedSwarmModel, String> {
        if self.inner.lock().expect("service lock").meta.locked {
            return Err("Unlock Cloak before adopting a Swarm model.".into());
        }
        let adopted = self
            .model_share_service()
            .adopt_install_for_local_chat(install_id, set_active)?;
        let runtime_path = PathBuf::from(&adopted.runtime_path);
        let (model_id, filename, picker_display_name, total_bytes) =
            register_verified_path_in_workspace(self, &runtime_path)?;
        let _ = self.workspace_refresh_local_models();
        Ok(AdoptedSwarmModel {
            install_id: adopted.install_id,
            artifact_id: adopted.artifact.artifact_id,
            model_id,
            filename,
            display_name: adopted.artifact.display_name,
            picker_display_name,
            format: adopted.format,
            runtime_path: adopted.runtime_path,
            total_bytes,
            activated: adopted.activated,
        })
    }

    /// Selects an adopted Swarm model on the Local Chat route while honoring First-Turn Route Lock.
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

    /// Reconciles `WorkspaceAgentState::imported_local_models` against the single-source-of-truth
    /// `load_valid_adopted_local_models_readonly(data_dir)` list strictly off-lock: adds intact
    /// pinned Swarm bundles, prunes externally deleted `runtime-views/` entries, and refreshes
    /// Wave 2A's off-lock `Arc<[LocalPickerModel]>` cache whenever anything changed.
    pub fn model_share_sync_pinned_adopted_models(&self) -> usize {
        let data_dir = self.data_dir();
        let valid = load_valid_adopted_local_models_readonly(&data_dir);
        let canon_views = fs::canonicalize(data_dir.join(RUNTIME_VIEWS)).ok();
        let valid_paths: BTreeSet<_> = valid
            .iter()
            .map(|entry| entry.file_path.as_path())
            .collect();
        let added = {
            let mut guard = self.inner.lock().expect("service lock");
            let workspace = &mut guard.workspace_agent;
            let models = &mut workspace.imported_local_models;
            let before = models.len();
            models.retain(|_, path| {
                if path_is_inside_runtime_views(path, &data_dir, canon_views.as_deref()) {
                    valid_paths.contains(path.as_path())
                } else {
                    runnable_import(path)
                }
            });
            let pruned = models.len() < before;
            let mut added = 0;
            for entry in valid {
                if models.values().any(|path| path == &entry.file_path) {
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
                workspace.missing_local_model_override = None;
            }
            workspace.local_models_refresh_gen =
                workspace.local_models_refresh_gen.saturating_add(1);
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
