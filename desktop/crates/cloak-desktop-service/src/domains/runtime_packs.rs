//! UI-agnostic runtime-pack and offline-dataset engine for Regents Cloak.
//!
//! Submodules:
//! - `offline`: bundled offline dataset catalog, disk scan, staging, and publishing.
//! - `manifest`: runtime manifest resolution, read-only disk scanning, and host compatibility.
//! - `install`: Tor/policy-gated HTTPS archive streaming, SHA-256 verification, safe `tar`
//!   validation/extraction, and atomic swap/rollback install & removal.

mod install;
mod manifest;
mod offline;

pub use install::{remove_runtime_pack_files, run_pack_remove, run_pack_verify_or_install};
#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub(crate) use manifest::published_archive;
pub(crate) use manifest::select_private_runtime_pack_root;
pub use manifest::{is_safe_rel_path, pack_supported_on_host};
pub use offline::{DATASETS, Dataset, DatasetDisk, DatasetFile};

use crate::service::ServiceSnapshot;
use cloak_core::security_profile::SecurityProfile;
use manifest::{inspect_pack, load_runtime_manifest_readonly};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) const MAX_PACK_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
// The signed Privacy Pools package includes its Node dependencies (21,219 entries in build 1766).
fn pack_entry_limit(id: &str) -> usize {
    if id == "anon_funds_ppv2" {
        24_576
    } else {
        4_096
    }
}
pub const RELEASES_FALLBACK_URL: &str = "https://github.com/regents-ai/cloak/releases";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimePackGroup {
    LocalAi,
    PrivateCloudSandbox,
    PrivateMoney,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimePackSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub group: RuntimePackGroup,
    pub size_bytes: u64,
    pub requires_tor: bool,
    pub note: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackPolicy {
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl PackPolicy {
    // Keep the session policy intact for in-progress jobs. Only the download controls
    // need to distinguish an allowed Tor connection from a running proxy.
    pub fn for_display(mut self, tor_connected: bool) -> Self {
        self.tor_available &= tor_connected;
        self
    }

    pub fn from_snapshot(s: &ServiceSnapshot) -> Self {
        Self {
            service_generation: s.service_generation,
            policy_epoch: s.policy_epoch,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub fn downloads_allowed(self) -> bool {
        !self.offline && self.profile != SecurityProfile::LocalOnly
    }

    pub fn requires_tor_for(self, pack: RuntimePackSpec) -> bool {
        pack.requires_tor || self.profile == SecurityProfile::AnonCloud
    }
}

const fn pack(
    id: &'static str,
    title: &'static str,
    group: RuntimePackGroup,
    mb: u64,
    requires_tor: bool,
    note: &'static str,
) -> RuntimePackSpec {
    RuntimePackSpec {
        id,
        title,
        group,
        size_bytes: mb * 1024 * 1024,
        requires_tor,
        note,
    }
}

const RUNTIME_PACK_CATALOG: &[RuntimePackSpec] = &[
    pack(
        "vmlx",
        "Apple Silicon MLX Engine",
        RuntimePackGroup::LocalAi,
        184,
        false,
        "High-throughput local Metal inference on Apple Silicon.",
    ),
    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
    ))]
    pack(
        "tensorfold",
        "TensorFold 1.4.9",
        RuntimePackGroup::LocalAi,
        if cfg!(target_os = "macos") { 25 } else { 161 },
        false,
        if cfg!(target_os = "macos") {
            "Run local models on Apple Silicon."
        } else {
            "Run local models on supported NVIDIA GPUs with CUDA."
        },
    ),
    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        all(windows, target_arch = "x86_64")
    ))]
    pack(
        "mlx_serve",
        "mlx-serve 26.12.6",
        RuntimePackGroup::LocalAi,
        if cfg!(target_os = "macos") {
            129
        } else if cfg!(windows) {
            296
        } else if cfg!(target_arch = "aarch64") {
            303
        } else {
            312
        },
        false,
        if cfg!(target_os = "macos") {
            "Serve local models on Apple Silicon."
        } else {
            "Serve local models with an NVIDIA GPU and CUDA 13."
        },
    ),
    pack(
        "linux_vm",
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "Sealed Linux VM"
        } else {
            "Execution-Only Linux Guest Pack"
        },
        RuntimePackGroup::PrivateCloudSandbox,
        312,
        false,
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "Isolated project checks and the Anon Inference payment service."
        } else {
            "Networkless kernel + initramfs for isolated project checks."
        },
    ),
    pack(
        "orbio_incognito",
        "Orbio Incognito Runtime",
        RuntimePackGroup::PrivateCloudSandbox,
        92,
        false,
        "Attested Orbio private enclave transport helper.",
    ),
    pack(
        "anon_funds_ppv2",
        "Privacy Pools v2 Prover",
        RuntimePackGroup::PrivateMoney,
        145,
        true,
        "On-demand Groth16 association-set prover downloaded over Tor.",
    ),
    pack(
        "anon_funds_zcash",
        "Zcash · Testnet",
        RuntimePackGroup::PrivateMoney,
        7,
        true,
        "Shielded Orchard wallet. Downloads over Tor.",
    ),
    pack(
        "anon_funds_aztec",
        "Aztec Private Prover",
        RuntimePackGroup::PrivateMoney,
        268,
        true,
        "Opt-in zk.money preview prover downloaded over Tor.",
    ),
    pack(
        "anon_funds_zama",
        "Zama Confidential Runtime",
        RuntimePackGroup::PrivateMoney,
        84,
        true,
        "Opt-in Zama Sepolia FHE worker downloaded over Tor.",
    ),
    pack(
        "anon_funds_seal",
        "SEAL Sepolia Worker",
        RuntimePackGroup::PrivateMoney,
        18,
        true,
        "Confined seal-cli prover & wallet binary downloaded over Tor.",
    ),
];

pub const fn catalog() -> &'static [RuntimePackSpec] {
    RUNTIME_PACK_CATALOG
}

pub fn find_spec(id: &str) -> Option<RuntimePackSpec> {
    catalog().iter().copied().find(|p| p.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackDiskStatus {
    Unpublished,
    NotInstalled,
    InstalledUnverified {
        bytes_on_disk: u64,
    },
    InstalledVerified {
        bytes_on_disk: u64,
        sha_prefix: String,
    },
    InstalledNeedsReinstall {
        bytes_on_disk: u64,
        reason: String,
        unpublished: bool,
    },
    Checking,
    Cancelling,
    Removing,
    Downloading {
        bytes_done: u64,
        total_bytes: u64,
        via_tor: bool,
    },
    Error(String),
}

impl PackDiskStatus {
    pub fn bytes_on_disk(&self) -> Option<u64> {
        match self {
            Self::InstalledUnverified { bytes_on_disk }
            | Self::InstalledVerified { bytes_on_disk, .. }
            | Self::InstalledNeedsReinstall { bytes_on_disk, .. } => Some(*bytes_on_disk),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PackCardMeta {
    pub installed_files: usize,
    pub total_files: usize,
    pub source_url: String,
}

pub struct PackDiskCatalogScan {
    pub statuses: BTreeMap<&'static str, PackDiskStatus>,
    pub card_meta: BTreeMap<&'static str, PackCardMeta>,
    pub dataset_installed: BTreeMap<&'static str, DatasetDisk>,
}

pub fn inspect_single_pack_and_meta_readonly(
    data_dir: &Path,
    id: &str,
) -> (PackDiskStatus, PackCardMeta) {
    inspect_pack(
        data_dir,
        id,
        load_runtime_manifest_readonly(data_dir).as_ref(),
    )
}

pub fn inspect_single_pack_readonly(data_dir: &Path, pack_id: &str) -> PackDiskStatus {
    inspect_single_pack_and_meta_readonly(data_dir, pack_id).0
}

pub fn scan_all_packs_and_datasets_readonly(data_dir: &Path) -> PackDiskCatalogScan {
    let manifest_pair = load_runtime_manifest_readonly(data_dir);
    let (mut statuses, mut card_meta) = (BTreeMap::new(), BTreeMap::new());
    for spec in catalog() {
        let (status, meta) = inspect_pack(data_dir, spec.id, manifest_pair.as_ref());
        statuses.insert(spec.id, status);
        card_meta.insert(spec.id, meta);
    }
    PackDiskCatalogScan {
        statuses,
        card_meta,
        dataset_installed: DATASETS
            .iter()
            .map(|ds| (ds.id, ds.scan(data_dir)))
            .collect(),
    }
}

pub fn pack_err(msg: String) -> (PackDiskStatus, String) {
    (PackDiskStatus::Error(msg.clone()), msg)
}

/// Enforces Offline Session, Local-only, and mandatory Tor rules before ANY network egress.
pub fn check_pack_download_policy(
    pack: RuntimePackSpec,
    data_dir: &Path,
    policy: PackPolicy,
) -> Result<(bool, Option<String>), (String, bool)> {
    let title = pack.title;
    let blocked = |msg| Err((msg, false));
    if policy.offline {
        return blocked(format!(
            "Offline Session is active — blocked download for '{title}' (zero network traffic)."
        ));
    }
    if policy.profile == SecurityProfile::LocalOnly {
        return blocked(format!(
            "Local only mode blocks downloading '{title}'. Switch to Cloud allowed to install."
        ));
    }
    let must_use_tor = policy.requires_tor_for(pack);
    let tor_proxy = crate::domains::door_gateway::discover_managed_tor_endpoint_in(data_dir, true);
    if must_use_tor && (!policy.tor_available || tor_proxy.is_none()) {
        let msg = format!(
            "Start Tor before installing '{title}'. Clearnet fallback is blocked for Private Money \
             and Anonymous Cloud packs."
        );
        return Err((msg, true));
    }
    Ok((must_use_tor, tor_proxy))
}
