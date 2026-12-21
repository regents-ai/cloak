//! Regents Cloak ModelTorrent-compatible distribution contracts, TUF trust verifier,
//! isolated transfer worker transport, and crash-safe model coordinator (PRD v0.2).

pub mod bencode;
pub mod contracts;
pub mod coordinator;
pub mod fastfetch;
#[cfg(target_os = "linux")]
pub mod linux_confine;
pub mod mcp;
pub mod nostr_relay;
pub mod nostrface;
pub mod openface;
pub mod orgs;
pub mod pirateface;
pub mod runtime;
pub mod sandbox;
pub mod serverless;
pub mod snapshot;
pub mod storage_interop;
pub mod transport;
pub mod tuf_trust;
pub mod worker_ipc;

pub use bencode::{
    MAX_METAINFO_BYTES, MAX_PATH_COMPONENTS, MAX_PATH_UTF8_BYTES, MAX_TORRENT_FILES,
    BencodeError, ParsedTorrentV1, TorrentFileInfo, build_v1_torrent_bytes, parse_v1_torrent_bytes,
    sha1_hex, validate_safe_relative_path,
};
pub use contracts::{
    ArtifactContentV1, ArtifactFilePin, ArtifactSourcePin, AuthContext, ContractError,
    DiscoveryPolicy, LocalMagnetInspection, LocalTorrentInspection, ModelTorrentCompatFile,
    ModelTorrentCompatManifest, OriginPolicy, RedistributionRightsDecision, RedistributionScope,
    RuntimeGroupSpec, RuntimeQualificationRecord, TorrentPathMappingEntry, TransportBindingV1,
    TrustBadge, derive_trust_badge, inspect_local_torrent_bytes, inspect_magnet_uri,
    validate_binding_against_torrent,
};
pub use coordinator::{
    ActiveShareRecord, ArtifactLease, ArtifactState, CommittedInstallRecord, CoordinatorError,
    CoordinatorEvent, CoordinatorJournal, CrashPoint, InstallPlan, InstallTransactionIntent,
    LeaseKind, ModelDistributionCoordinator, RuntimeState, SharingState, TransferJobPhase,
    TransferJobRecord, TxStage,
};
pub use nostr_relay::{
    NOSTRFACE_DEFAULT_RELAYS, NOSTRFACE_TOR_ONION_RELAYS, fetch_nostrface_catalog_from_relays,
    fetch_nostrface_event_from_relays, validate_nostr_relay_url,
};
pub use nostrface::{
    NostrFaceCatalogEntry, NostrFaceCatalogResponse, build_nostrface_verified_package_from_parts,
    build_nostrface_webseed_package_from_event, fetch_nostrface_catalog,
    find_in_cached_nostrface_by_sha256, load_cached_nostrface_catalog, sync_nostrface_catalog,
};
pub use sandbox::{
    SandboxConfig, WorkerSandboxPosture, build_macos_seatbelt_profile, linux_posture_for_landlock_abi,
    probe_worker_sandbox_posture,
};
pub use transport::{
    RqbitTransport, TorrentSessionHandle, TorrentTransferStats, TransferMode, TransferSessionSpec,
    TransportCapabilities, TransportError,
};
pub use tuf_trust::{
    MetadataVerifier, RevocationPolicyV1, TufError, TufKey, TufMetadataStore, TufRoleSpec,
    TufRootMetadata, TufSignedEnvelope, TufSnapshotMetadata, TufTargetHash, TufTargetsMetadata,
    TufTimestampMetadata, TufVerifiedTarget,
};
pub use worker_ipc::{
    ConfinedWorkerClient, HostLookup, ProbeOutcome, WorkerClientHandle, WorkerIpcError,
    WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig, launch_confined_worker,
};
