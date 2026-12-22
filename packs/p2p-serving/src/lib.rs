//! Optional Regents Cloak `p2p-serving` pack.
//!
//! Owns non-UI runtime, discovery, probing, catalog, and settings engines for
//! Local Swarm / PirateFace / NostrFace, Darkbloom P2P serving, Antseed Cockpit,
//! and Skycloak distributed compute.

pub mod antseed;
pub mod antseed_view;
pub mod colony;
pub mod darkbloom;
pub mod darkbloom_view;
pub mod model_share;
pub mod swarm;

use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackStorageCompatibility, PackWorkbenchBinding,
};

pub const P2P_SERVING_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: "p2p-serving",
    name: "P2P Serving & Swarm",
    version: "0.12.0",
    summary: "Local Swarm / PirateFace / NostrFace model sharing, Darkbloom serving, Antseed \
              cockpit, and Skycloak distributed compute.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::LocalSubprocess,
        PackCapability::LoopbackHttp,
        PackCapability::TorEgress,
        PackCapability::DirectHttpsEgress,
        PackCapability::McpTools,
        PackCapability::P2pSwarm,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "p2p.swarm_transfer",
            summary: "Download or seed verified GGUF weights across peer-to-peer Swarm networks.",
            requires_owner_approval: false,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "p2p.darkbloom_serve",
            summary: "Expose local inference capacity through Darkbloom with memory & QoS guards.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "p2p.antseed_cockpit",
            summary: "Inspect Antseed network offers and local Malibu socket status.",
            requires_owner_approval: false,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "p2p.swarm_refresh",
            label: "Refresh Swarm Catalog",
            summary: "Inspect local Swarm weights, PirateFace catalogs, and peer availability.",
            mutates_disk: false,
            uses_network: true,
        },
        PackActionSpec {
            id: "p2p.darkbloom_probe",
            label: "Probe Darkbloom Runtime",
            summary: "Check local Darkbloom daemon, MCP bridge, and hardware budget.",
            mutates_disk: false,
            uses_network: false,
        },
    ],
    mcp_domains: &[
        PackMcpDomainSpec {
            domain: "darkbloom",
            tool_prefix: "cloak_darkbloom_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "antseed",
            tool_prefix: "cloak_antseed_",
            read_only_only: false,
        },
    ],
    workbenches: &[
        PackWorkbenchBinding {
            sphere: "local",
            sub_route: "swarm",
            panel_id: "local-swarm-panel",
            display_title: "Swarm",
        },
        PackWorkbenchBinding {
            sphere: "local",
            sub_route: "skycloak",
            panel_id: "local-skycloak-panel",
            display_title: "Skycloak",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "darkbloom",
            panel_id: "work-darkbloom-panel",
            display_title: "Darkbloom",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "antseed",
            panel_id: "work-antseed-panel",
            display_title: "Antseed",
        },
    ],
    runtimes: &[],
    storage: PackStorageCompatibility {
        data_subdirs: &["swarm", "darkbloom", "antseed", "skycloak"],
        journal_files: &["darkbloom_ui_settings.json"],
        preserves_v011_layout: true,
    },
};

#[derive(Debug, Default, Clone, Copy)]
pub struct P2pServingPack;

impl CloakPack for P2pServingPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &P2P_SERVING_MANIFEST
    }
}
