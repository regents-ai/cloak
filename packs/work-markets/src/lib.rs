//! Optional Regents Cloak `work-markets` pack covering Yukon, IMD, Arkhai SCM, POIDH,
//! Taskmarket, Visa CLI Work, and Pearl tools in Cloud.
//!
//! Binds existing `cloak_core` market engines onto `PackManifestV1` while preserving 100% of
//! v0.11 storage paths, Tor/Offline posture gating, and owner-presence approval boundaries.

pub mod arkhai;
pub mod arkhai_view;
pub mod catalog;
pub mod imd;
pub mod imd_view;
pub mod pearl;
pub mod poidh;
pub mod poidh_view;
pub mod taskmarket;
pub mod taskmarket_view;
pub(crate) mod view_dsl;
pub mod visa;
pub mod visa_view;
pub mod yukon;
pub mod yukon_view;

use cloak_core::yukon as core_yukon;
use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackStorageCompatibility, PackWorkbenchBinding,
};

pub const WORK_MARKETS_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: "work-markets",
    name: "Work Markets & Research Pack",
    version: "0.12.0",
    summary: "Yukon research markets, IMD, Arkhai SCM, POIDH bounties, Taskmarket 10x, Visa CLI Work, and Pearl tools in Cloud.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::TorEgress,
        PackCapability::DirectHttpsEgress,
        PackCapability::McpTools,
        PackCapability::ResearchMarketReadOnly,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "yukon.public_discovery",
            summary: "Read public benchmark catalogs, leaderboards, and pinned guidance from Yukon.",
            requires_owner_approval: false,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "yukon.checkout_preflight",
            summary: "Scan a local benchmark checkout offline with PrivacyShield before submission.",
            requires_owner_approval: false,
            blocked_in_offline: false,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "work_markets.owner_approved_ops",
            summary: "Execute owner-confirmed Taskmarket, Arkhai SCM, POIDH, IMD, Pearl, and Visa actions.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "yukon.refresh_catalog",
            label: "Refresh Yukon Catalog",
            summary: "Fetch public read-only Yukon benchmarks and pinned solver guidance.",
            mutates_disk: true,
            uses_network: true,
        },
        PackActionSpec {
            id: "yukon.fetch_history",
            label: "Load Benchmark History",
            summary: "Decode lossless decimal leaderboard and 2D Pareto frontier snapshots.",
            mutates_disk: true,
            uses_network: true,
        },
        PackActionSpec {
            id: "yukon.preflight_checkout",
            label: "Run Local Preflight Scan",
            summary: "Offline PrivacyShield scan over a local benchmark checkout folder.",
            mutates_disk: false,
            uses_network: false,
        },
    ],
    mcp_domains: &[
        PackMcpDomainSpec {
            domain: "yukon",
            tool_prefix: "cloak_yukon_",
            read_only_only: true,
        },
        PackMcpDomainSpec {
            domain: "taskmarket",
            tool_prefix: "cloak_tm_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "arkhai",
            tool_prefix: "cloak_arkhai_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "poidh",
            tool_prefix: "cloak_poidh_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "imd",
            tool_prefix: "cloak_imd_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "pearl",
            tool_prefix: "cloak_pearl_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "visa",
            tool_prefix: "cloak_visa_",
            read_only_only: false,
        },
    ],
    workbenches: &[
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "yukon",
            panel_id: "work-yukon-panel",
            display_title: "Yukon",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "taskmarket",
            panel_id: "work-taskmarket-panel",
            display_title: "Taskmarket",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "arkhai",
            panel_id: "work-arkhai-panel",
            display_title: "Arkhai SCM",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "poidh",
            panel_id: "work-poidh-panel",
            display_title: "POIDH",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "imd",
            panel_id: "work-imd-panel",
            display_title: "IMD",
        },
        PackWorkbenchBinding {
            sphere: "cloud",
            sub_route: "pearl",
            panel_id: "cloud-pearl-panel",
            display_title: "Pearl",
        },
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "visa",
            panel_id: "work-visa-panel",
            display_title: "Visa CLI Work",
        },
    ],
    runtimes: &[],
    storage: PackStorageCompatibility {
        data_subdirs: &[
            "yukon",
            "taskmarket",
            "arkhai",
            "poidh",
            "imd",
            "pearl",
            "visa",
        ],
        journal_files: &["yukon/catalog-cache.json", "yukon/history-cache.json"],
        preserves_v011_layout: true,
    },
};

/// Declarative pack wrapper for Work Markets.
#[derive(Debug, Default, Clone, Copy)]
pub struct YukonPack;

impl CloakPack for YukonPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &WORK_MARKETS_MANIFEST
    }

    fn mcp_tools(&self) -> Vec<serde_json::Value> {
        core_yukon::yukon_mcp_tool_definitions()
    }
}
