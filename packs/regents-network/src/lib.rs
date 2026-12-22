//! Optional Regents Cloak `regents-network` pack.
//!
//! Owns the non-UI runtime for Regents directory lookups, OAuth PKCE account & Techtree
//! delivery sync, local SIWA identity management, Defend record reads, and the `cloak-handoff`
//! Phone Companion sidecar bridge (with strict lock separation and OS/symlink safety).

pub mod account;
pub mod directory;
pub mod handoff;

use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackPermissionSpec, PackRuntimeSpec, PackStorageCompatibility, PackWorkbenchBinding,
};

pub const REGENTS_NETWORK_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: "regents-network",
    name: "Regents Network & Phone Companion",
    version: "0.12.0",
    summary: "Regents app directory, OAuth PKCE account & Techtree deliveries, SIWA local \
              identities, Defend repair validation, and cloak-handoff Phone Companion.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::LocalSubprocess,
        PackCapability::LocalCompanionSidecar,
        PackCapability::LanDiscovery,
        PackCapability::TorEgress,
        PackCapability::DirectHttpsEgress,
        PackCapability::AccountSync,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "regents.public_lookup",
            summary: "Query public Regents products (Techtree, Keyfleet, Patchbay, Autolaunch, Chainagent, Protocol).",
            requires_owner_approval: false,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "regents.account_sync",
            summary: "Link a Regents Account over OAuth PKCE and verify Techtree package downloads.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "regents.phone_companion",
            summary: "Run the signed cloak-handoff sidecar for encrypted LAN/Tailscale phone pairing.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: false,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "regents.lookup",
            label: "Run Regents Lookup",
            summary: "Execute a read-only Regents directory query or offline Defend validation.",
            mutates_disk: false,
            uses_network: true,
        },
        PackActionSpec {
            id: "regents.pkce_link",
            label: "Link Regents Account",
            summary: "Start RFC 7636 PKCE device linking for Techtree package deliveries.",
            mutates_disk: true,
            uses_network: true,
        },
        PackActionSpec {
            id: "regents.companion_invite",
            label: "Create Phone Pairing QR",
            summary: "Start cloak-handoff and mint a 5-minute single-use pairing QR.",
            mutates_disk: true,
            uses_network: true,
        },
    ],
    mcp_domains: &[],
    workbenches: &[PackWorkbenchBinding {
        sphere: "regents",
        sub_route: "gallery",
        panel_id: "regents-workbench-shell",
        display_title: "Regents",
    }],
    runtimes: &[PackRuntimeSpec {
        runtime_id: "cloak-handoff",
        pinned_version: "0.12.0",
        install_subdir: "binaries",
        loopback_only: false,
        sandbox_profile: "cloak-handoff-sidecar",
    }],
    storage: PackStorageCompatibility {
        data_subdirs: &["techtree-downloads"],
        journal_files: &[
            "regents-account.sealed",
            "phone-handoff.key",
            "phone-handoff.sealed",
            "phone-handoff-tailscale.txt",
        ],
        preserves_v011_layout: true,
    },
};

#[derive(Debug, Default, Clone, Copy)]
pub struct RegentsNetworkPack;

impl CloakPack for RegentsNetworkPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &REGENTS_NETWORK_MANIFEST
    }
}
