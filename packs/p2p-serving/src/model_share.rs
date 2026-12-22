//! Pure-Rust Swarm / Model Share service engine (`cloak_model_share::runtime::ShareRuntimeManager`).
//!
//! Curated downloads stay separate from Swarm transfers, confined P2P requires explicit consent +
//! OS sandbox, and seeding stays off by default with unconditional teardown on posture tightening.
//! `cloak-desktop-service` owns live policy epochs, Tor endpoint discovery, lock checks, and
//! adopted local model registration.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cloak_core::models::detect_system_memory_gib;
use cloak_core::security_profile::SecurityProfile;
use cloak_model_share::coordinator::CommittedInstallRecord;
use cloak_model_share::mcp::{SwarmDownloadProposal, list_swarm_proposals, resolve_swarm_proposal};
use cloak_model_share::nostrface::NostrFaceCatalogResponse;
use cloak_model_share::openface::{
    OPENFACE_TOR_ONION_MIRROR, OpenFaceBrowseQuery, OpenFaceBrowseResponse,
    OpenFaceEndangeredResponse, OpenFaceError, OpenFaceSelection,
};
use cloak_model_share::pirateface::{
    PirateFaceHomeResponse, PirateFaceRepoLookup, Sha256ProvenanceResponse, find_sha256_provenance,
    lookup_pirateface_repo,
};
use cloak_model_share::runtime::{
    DownloadTransportMode, LiveTransferStatus, SeedingPolicyConfig, ShareRuntimeManager,
    ShareRuntimeSnapshot, adopt_install_for_local_chat, available_volume_bytes,
    load_seeding_policy, save_seeding_policy,
};
use cloak_model_share::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
use cloak_model_share::serverless::{VerifiedNostrFaceEvent, VerifiedServerlessPointer};
use cloak_model_share::snapshot::SnapshotSyncResult;
use cloak_model_share::storage_interop::{
    CrossSeedMatchedFile, CrossSeedScanResult, HfCacheExportResult, OllamaExportResult,
    WeightDedupeReport, export_install_to_hf_cache, export_install_to_ollama,
};
use cloak_model_share::{
    contracts as cm_con, nostrface as cm_nf, openface as cm_of, pirateface as cm_pf,
    runtime as cm_rt, serverless as cm_sl, snapshot as cm_sn, storage_interop as cm_si,
};

const TOR_PROXY_REQUIRED_MSG: &str =
    "Cloak's Tor proxy is not running. Start Tor before using Tor or .onion mirrors.";

pub fn direct_transfers_allowed(profile: SecurityProfile, offline: bool) -> bool {
    !offline && profile == SecurityProfile::PrivateCloud
}

pub fn blocked_transfer_reason(profile: SecurityProfile, offline: bool) -> String {
    match profile {
        _ if offline => {
            "Offline Session is enforced. All Swarm downloads, catalog syncs, and P2P seeding are blocked."
        }
        SecurityProfile::LocalOnly => concat!(
            "Local only blocks all external Swarm transfers and seeding. ",
            "Switch to Private cloud to fetch verified bundles."
        ),
        SecurityProfile::AnonCloud => concat!(
            "Anonymous cloud pauses direct HTTPS and P2P Swarm transfers so your IP is not ",
            "exposed. Switch to Private cloud to transfer bundles."
        ),
        SecurityProfile::PrivateCloud => "",
    }
    .to_owned()
}

pub fn is_active_transfer_phase(phase: &str) -> bool {
    matches!(
        phase,
        "checking" | "starting" | "downloading" | "verifying" | "seeding" | "stopping"
    )
}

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

fn require_direct_transfer(profile: SecurityProfile, offline: bool) -> Result<(), String> {
    direct_transfers_allowed(profile, offline)
        .then_some(())
        .ok_or_else(|| blocked_transfer_reason(profile, offline))
}

fn download_uses_p2p(
    profile: SecurityProfile,
    offline: bool,
    mode: DownloadTransportMode,
    consent: bool,
) -> Result<bool, OpenFaceError> {
    require_direct_transfer(profile, offline).map_err(OpenFaceError::PolicyDenied)?;
    let posture = probe_worker_sandbox_posture();
    match mode {
        DownloadTransportMode::P2pConfined if !consent => Err(OpenFaceError::PolicyDenied(
            "Explicit user consent is required before starting a confined P2P download (exposes your IP address to peers)."
                .into(),
        )),
        DownloadTransportMode::P2pConfined if !posture.p2p_allowed() => {
            Err(OpenFaceError::PolicyDenied(format!(
                "Confined P2P requires an active OS sandbox: {}",
                posture.detail
            )))
        }
        DownloadTransportMode::AutoHybrid if !consent => Err(OpenFaceError::PolicyDenied(
            "Explicit user consent is required before enabling hybrid P2P downloads (exposes your IP address to peers)."
                .into(),
        )),
        DownloadTransportMode::HttpsOnly => Ok(false),
        DownloadTransportMode::P2pConfined | DownloadTransportMode::AutoHybrid => Ok(true),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmInspectResult {
    Magnet(cm_con::LocalMagnetInspection),
    Torrent(cm_con::LocalTorrentInspection),
}

#[derive(Debug, Clone)]
pub struct SwarmOpenFaceStartInput {
    pub selection: OpenFaceSelection,
    pub include_patterns: Vec<String>,
    pub transport_mode: DownloadTransportMode,
    pub allow_dht: bool,
    pub via_tor: bool,
    pub explicit_p2p_consent: bool,
}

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
    pub openface_matches: Vec<cm_sn::SnapshotFileHit>,
    pub nostrface_matches: Vec<cm_nf::NostrFaceCatalogEntry>,
}

#[derive(Debug, Clone)]
pub struct SwarmSeedStartInput {
    pub install_id: String,
    pub upload_cap_bps: Option<u64>,
    pub allow_dht: bool,
    pub explicit_seed_consent: bool,
}

#[derive(Clone)]
pub struct ModelShareService {
    data_dir: PathBuf,
    manager: Arc<ShareRuntimeManager>,
    tor_socks_proxy: Option<String>,
}

macro_rules! verified_download {
    ($method:ident($input:ident: $ty:ty, $onion:expr) => $start:ident($req:ident) { $($f:ident: $v:expr,)+ }) => {
        pub async fn $method(
            &self,
            $input: $ty,
            profile: SecurityProfile,
            offline: bool,
        ) -> Result<LiveTransferStatus, OpenFaceError> {
            let use_p2p = download_uses_p2p(
                profile,
                offline,
                $input.transport_mode,
                $input.explicit_p2p_consent,
            )?;
            let via_tor = $input.via_tor || cm_of::mirror_url_is_tor_onion($onion);
            if via_tor && self.tor_socks_proxy.is_none() {
                return Err(OpenFaceError::PolicyDenied(TOR_PROXY_REQUIRED_MSG.into()));
            }
            self.manager
                .$start(cm_rt::$req {
                    data_dir: self.data_dir.clone(),
                    $($f: $v,)+
                    include_patterns: $input.include_patterns,
                    use_p2p,
                    transport_mode: Some($input.transport_mode),
                    allow_dht: use_p2p && $input.allow_dht,
                    tor_socks_proxy: via_tor.then(|| self.tor_socks_proxy.clone()).flatten(),
                    via_tor,
                    profile,
                    offline_session_enforced: offline,
                    explicit_p2p_consent: use_p2p && $input.explicit_p2p_consent,
                })
                .await
        }
    };
}

macro_rules! dir_forward {
    ($(pub fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty => $target:expr;)+) => {
        $(
            pub fn $name(&self $(, $arg: $ty)*) -> $ret {
                $target(&self.data_dir $(, $arg)*)
            }
        )+
    };
}

macro_rules! mgr_forward {
    ($(pub fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty => $m:ident;)+) => {
        $(
            pub fn $name(&self $(, $arg: $ty)*) -> $ret {
                self.manager.$m(&self.data_dir $(, $arg)*)
            }
        )+
    };
}

impl ModelShareService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            manager: Arc::default(),
            tor_socks_proxy: None,
        }
    }

    pub fn with_runtime(
        data_dir: PathBuf,
        manager: Arc<ShareRuntimeManager>,
        tor_socks_proxy: Option<String>,
    ) -> Self {
        Self {
            data_dir,
            manager,
            tor_socks_proxy,
        }
    }

    dir_forward! {
        pub fn local_snapshot_status(&self) -> Option<SnapshotSyncResult> => cm_sn::snapshot_local_status;
        pub fn search_offline_catalog(&self, q: &OpenFaceBrowseQuery)
            -> Result<OpenFaceBrowseResponse, OpenFaceError> => cm_sn::search_local_snapshot;
        pub fn load_cached_nostrface_catalog(&self)
            -> Option<NostrFaceCatalogResponse> => cloak_model_share::load_cached_nostrface_catalog;
        pub fn list_swarm_proposals(&self)
            -> Result<Vec<SwarmDownloadProposal>, String> => list_swarm_proposals;
        pub fn resolve_swarm_proposal(&self, id: &str, st: &str)
            -> Result<bool, String> => resolve_swarm_proposal;
        pub fn dedupe_local_weights(&self, dirs: &[PathBuf], cow: bool)
            -> Result<WeightDedupeReport, OpenFaceError> => cm_si::scan_and_dedupe_local_weights;
        pub fn export_install_to_hf_cache(&self, id: &str, dir: Option<&Path>, keep: bool)
            -> Result<HfCacheExportResult, OpenFaceError> => export_install_to_hf_cache;
        pub fn export_install_to_ollama(&self, id: &str, name: Option<&str>, cli: bool)
            -> Result<OllamaExportResult, OpenFaceError> => export_install_to_ollama;
        pub fn load_seeding_policy(&self) -> SeedingPolicyConfig => load_seeding_policy;
        pub fn save_seeding_policy(&self, cfg: SeedingPolicyConfig)
            -> Result<SeedingPolicyConfig, String> => save_seeding_policy;
    }

    mgr_forward! {
        pub fn snapshot(&self) -> Result<ShareRuntimeSnapshot, String> => snapshot;
        pub fn ingest_cross_seed_repo(&self, infohash_v2: &str, matched: &[CrossSeedMatchedFile])
            -> Result<cm_si::CrossSeedIngestResult, OpenFaceError> => ingest_cross_seed_repo;
        pub fn pack_local_dir_for_sharing(&self, src: &Path, repo: &str, rev: &str, lic: &str)
            -> Result<CommittedInstallRecord, String> => pack_local_dir_for_sharing;
    }

    pub fn discover_model_cache_dirs(&self) -> Vec<cm_si::DiscoveredModelRoot> {
        cm_si::discover_default_model_dirs()
    }

    pub fn scan_cross_seed_dirs(
        &self,
        dirs: &[PathBuf],
    ) -> Result<CrossSeedScanResult, OpenFaceError> {
        cm_si::scan_local_dirs_for_cross_seed(&self.data_dir, dirs, None)
    }

    pub fn telemetry_flags(&self) -> (bool, bool, bool) {
        self.manager.telemetry_flags()
    }

    pub fn tor_socks_proxy(&self) -> Option<&str> {
        self.tor_socks_proxy.as_deref()
    }

    pub fn verify_serverless_pointer(
        &self,
        raw_json: &str,
    ) -> Result<VerifiedServerlessPointer, OpenFaceError> {
        cm_sl::verify_serverless_pointer_json(raw_json, None)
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
            || fs::read_dir(&self.data_dir).is_ok_and(|mut e| e.next().is_none())
        {
            return Ok(OfflineSha256LookupResult {
                query_sha256: norm,
                ..Default::default()
            });
        }
        let openface_matches = if cm_sn::snapshot_local_status(&self.data_dir).is_some() {
            cm_sn::find_in_local_snapshot_by_sha256(&self.data_dir, &norm)?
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

    fn auto_tor(url: Option<&str>, profile: SecurityProfile, offline: bool) -> bool {
        cm_of::mirror_url_is_tor_onion(url) || (profile == SecurityProfile::AnonCloud && !offline)
    }

    fn catalog_ctx<'a>(
        &'a self,
        url: Option<&str>,
        via_tor: bool,
        offline_only: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<(cm_of::ControlPlaneContext<'a>, bool), OpenFaceError> {
        let tor = !offline_only && (via_tor || cm_of::mirror_url_is_tor_onion(url));
        if !offline_only {
            if tor {
                if offline || profile == SecurityProfile::LocalOnly {
                    return Err(OpenFaceError::PolicyDenied(blocked_transfer_reason(
                        profile, offline,
                    )));
                }
                if self.tor_socks_proxy.is_none() {
                    return Err(OpenFaceError::PolicyDenied(TOR_PROXY_REQUIRED_MSG.into()));
                }
            } else {
                require_direct_transfer(profile, offline).map_err(OpenFaceError::PolicyDenied)?;
            }
        }
        Ok((
            cm_of::ControlPlaneContext {
                tor_socks_proxy: tor.then_some(self.tor_socks_proxy.as_deref()).flatten(),
                via_tor: tor,
                profile,
                offline_session_enforced: offline,
            },
            tor,
        ))
    }

    pub async fn sync_offline_snapshot_with_tor(
        &self,
        mirror_url: Option<&str>,
        force_refresh: bool,
        offline_only: bool,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<SnapshotSyncResult, OpenFaceError> {
        let (ctx, tor) = self.catalog_ctx(mirror_url, via_tor, offline_only, profile, offline)?;
        cm_sn::sync_openface_snapshot(
            &self.data_dir,
            mirror_url.or(tor.then_some(OPENFACE_TOR_ONION_MIRROR)),
            force_refresh,
            offline_only,
            ctx,
        )
        .await
    }

    pub async fn browse_openface_live(
        &self,
        mut query: OpenFaceBrowseQuery,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
        let (ctx, tor) = self.catalog_ctx(
            query.mirror_url.as_deref(),
            via_tor,
            false,
            profile,
            offline,
        )?;
        if tor && query.mirror_url.is_none() {
            query.mirror_url = Some(OPENFACE_TOR_ONION_MIRROR.into());
        }
        cm_of::fetch_openface_browse_with_options(
            &query,
            ctx.profile,
            ctx.offline_session_enforced,
            ctx.tor_socks_proxy,
            ctx.via_tor,
        )
        .await
    }

    pub async fn fetch_openface_endangered(
        &self,
        mirror_url: Option<&str>,
        limit: Option<u32>,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<OpenFaceEndangeredResponse, OpenFaceError> {
        let (ctx, tor) = self.catalog_ctx(mirror_url, via_tor, false, profile, offline)?;
        cm_of::fetch_openface_endangered_slim(
            mirror_url.or(tor.then_some(OPENFACE_TOR_ONION_MIRROR)),
            limit,
            ctx,
        )
        .await
    }

    pub async fn fetch_pirateface_home_with_tor(
        &self,
        api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<PirateFaceHomeResponse, OpenFaceError> {
        let (ctx, _) = self.catalog_ctx(api_base, via_tor, false, profile, offline)?;
        cm_pf::fetch_pirateface_home(Some(&self.data_dir), api_base, ctx).await
    }

    pub async fn fetch_nostrface_catalog_with_tor(
        &self,
        api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let (ctx, tor) = self.catalog_ctx(api_base, via_tor, false, profile, offline)?;
        if !tor && api_base.is_some() && direct_transfers_allowed(profile, offline) {
            cm_nf::validate_nostrface_api_url_with_tor(api_base, false)?;
        }
        cloak_model_share::sync_nostrface_catalog(Some(&self.data_dir), api_base, false, false, ctx)
            .await
    }

    pub async fn fetch_nostrface_from_relays_with_tor(
        &self,
        relays: Option<&[String]>,
        limit: usize,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
        let tor = via_tor || Self::auto_tor(None, profile, offline);
        let (ctx, _) = self.catalog_ctx(None, tor, false, profile, offline)?;
        cloak_model_share::fetch_nostrface_catalog_from_relays(
            Some(&self.data_dir),
            relays,
            limit,
            ctx,
        )
        .await
    }

    pub async fn lookup_pirateface_repo(
        &self,
        api_base: Option<&str>,
        repo_id: &str,
        quant: Option<&str>,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<PirateFaceRepoLookup, OpenFaceError> {
        let tor = Self::auto_tor(api_base, profile, offline);
        self.lookup_pirateface_repo_with_tor(api_base, repo_id, quant, tor, profile, offline)
            .await
    }

    pub async fn lookup_pirateface_repo_with_tor(
        &self,
        api_base: Option<&str>,
        repo_id: &str,
        quant: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<PirateFaceRepoLookup, OpenFaceError> {
        let (ctx, _) = self.catalog_ctx(api_base, via_tor, false, profile, offline)?;
        lookup_pirateface_repo(Some(&self.data_dir), api_base, repo_id, quant, ctx).await
    }

    pub async fn find_sha256_provenance(
        &self,
        sha256_hex: &str,
        include_pirateface: bool,
        pirateface_api_base: Option<&str>,
        via_tor: bool,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<Sha256ProvenanceResponse, OpenFaceError> {
        let (ctx, _) = self.catalog_ctx(
            pirateface_api_base,
            via_tor,
            !include_pirateface,
            profile,
            offline,
        )?;
        find_sha256_provenance(
            &self.data_dir,
            sha256_hex,
            include_pirateface,
            pirateface_api_base,
            ctx,
        )
        .await
    }

    pub fn inspect_torrent_or_magnet(&self, raw_input: &str) -> Result<SwarmInspectResult, String> {
        let s = raw_input.trim();
        if s.is_empty() {
            return Err("Enter a magnet:? URI or local .torrent file path to inspect.".into());
        }
        if s.len() >= 7 && s[..7].eq_ignore_ascii_case("magnet:") {
            return cm_con::inspect_magnet_uri(s, &[])
                .map(SwarmInspectResult::Magnet)
                .map_err(|e| e.to_string());
        }
        let path = Path::new(s);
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
        cm_con::inspect_local_torrent_bytes(&bytes, &[])
            .map(SwarmInspectResult::Torrent)
            .map_err(|e| e.to_string())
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
                .map(|b| {
                    cm_nf::validate_nostrface_api_url_with_tor(
                        Some(&b),
                        input.via_tor || cm_of::mirror_url_is_tor_onion(Some(&b)),
                    )
                })
                .transpose()?,
            repo_id: input.repo_id,
            expected_revision: input.expected_revision,
            expected_infohash_v2: input.expected_infohash_v2,
        }
    }

    pub async fn start_seed_for_install(
        &self,
        input: SwarmSeedStartInput,
        profile: SecurityProfile,
        offline: bool,
    ) -> Result<LiveTransferStatus, String> {
        require_direct_transfer(profile, offline)?;
        if !input.explicit_seed_consent {
            return Err(concat!(
                "Seeding is off by default. Enable seeding explicitly before sharing verified ",
                "model weights."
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
                offline,
                input.explicit_seed_consent,
            )
            .await
    }

    pub async fn stop_transfers(&self, target_id: Option<&str>) -> Result<usize, String> {
        self.manager.stop_transfers(&self.data_dir, target_id).await
    }

    pub async fn stop_active_seeds(&self) -> Result<usize, String> {
        let seeds = self
            .snapshot()?
            .live_transfers
            .into_iter()
            .filter(|t| t.kind == "seed" && is_active_transfer_phase(&t.phase));
        let (mut stopped, mut first_err) = (0usize, None);
        for seed in seeds {
            match self.stop_transfers(Some(&seed.id)).await {
                Ok(n) => stopped = stopped.saturating_add(n),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        first_err.map_or(Ok(stopped), Err)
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
