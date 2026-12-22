//! Optional Regents Cloak `work-markets` pack (Yukon follow-on pilot).
//!
//! Binds the existing `cloak_core::yukon` and `cloak_core::yukon_ops` domain engines onto the
//! shared `PackManifestV1` contract while preserving 100% of existing `yukon/` storage paths,
//! Tor-enforced Anonymous Cloud egress, and read-only preflight safety boundaries.

use cloak_core::yukon;
use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackStorageCompatibility, PackWorkbenchBinding,
};

pub const WORK_MARKETS_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: "work-markets",
    name: "Yukon Research Markets",
    version: "0.12.0",
    summary: "Public read-only Yukon benchmark discovery, frontier history, 2D Pareto analysis, \
              and offline PrivacyShield checkout preflight.",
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
    mcp_domains: &[PackMcpDomainSpec {
        domain: "yukon",
        tool_prefix: "cloak_yukon_",
        read_only_only: true,
    }],
    workbenches: &[PackWorkbenchBinding {
        sphere: "work",
        sub_route: "yukon",
        panel_id: "work-yukon-panel",
        display_title: "Yukon",
    }],
    runtimes: &[],
    storage: PackStorageCompatibility {
        data_subdirs: &["yukon"],
        journal_files: &["yukon/catalog-cache.json", "yukon/history-cache.json"],
        preserves_v011_layout: true,
    },
};

/// Declarative pack wrapper for Yukon public research markets.
#[derive(Debug, Default, Clone, Copy)]
pub struct YukonPack;

impl CloakPack for YukonPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &WORK_MARKETS_MANIFEST
    }

    fn mcp_tools(&self) -> Vec<serde_json::Value> {
        yukon::yukon_mcp_tool_definitions()
    }
}
