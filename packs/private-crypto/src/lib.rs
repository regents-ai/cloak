//! Optional Regents Cloak `private-crypto` pack.
//!
//! Isolates provider-specific pure data, formatting, validation, ABI/JSON decoding,
//! and presentation adapters for Monerium SEPA <-> EURe, Aztec / zk.money / Revolut zkTLS,
//! Zama Confidential Tokens, SEAL Sepolia, Tacit / STARFISH V2, and Blackthorn bridge
//! diagnostics.
//!
//! Boundary: depends strictly downward on `cloak-core` and `cloak-pack-sdk`.
//! Credentials, custody keys, owner-presence authorization, transaction signing, payment
//! execution, and `DesktopService` orchestration remain strictly in `cloak-desktop-service`.

pub mod aztec;
pub mod blackthorn;
pub mod monerium;
pub mod seal;
pub mod tacit;
pub mod zama;

use cloak_core::aztec::aztec_mcp_tool_definitions;
use cloak_core::blackthorn::blackthorn_mcp_tool_definitions;
use cloak_core::monerium::monerium_mcp_tool_definitions;
use cloak_core::zama::zama_mcp_tool_definitions;
use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackRuntimeSpec, PackStorageCompatibility,
    PackWorkbenchBinding,
};
use serde_json::Value;

pub const PACK_ID: &str = "private-crypto";
pub const PACK_FEATURE_FLAG: &str = "pack-private-crypto";
pub const PACK_UNAVAILABLE_REASON: &str = "The optional Private Crypto pack is not enabled in this \
build. Enable the `pack-private-crypto` feature to use Monerium, Aztec, SEAL, Zama, Tacit, and \
Blackthorn bridge helpers.";

pub const PRIVATE_CRYPTO_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: PACK_ID,
    name: "Private Crypto Rails",
    version: "0.12.0",
    summary: "Optional provider adapters and rail surfaces for Monerium SEPA <-> EURe, \
              Aztec / zk.money / Revolut zkTLS, Zama Confidential Tokens, SEAL Sepolia, \
              Tacit / STARFISH V2, and Blackthorn diagnostics.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::LocalSubprocess,
        PackCapability::LoopbackHttp,
        PackCapability::TorEgress,
        PackCapability::DirectHttpsEgress,
        PackCapability::McpTools,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "private_crypto.monerium_sepa",
            summary: "Connect Monerium OAuth PKCE, inspect EURe balances, and review SEPA orders.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "private_crypto.aztec_zkmoney",
            summary: "Inspect Aztec Testnet/Sandbox accounts, Oxide attestation, and zkTLS handoffs.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "private_crypto.zama_fhe",
            summary: "Verify Zama Sepolia wrappers and review confidential token transfers or ACL grants.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "private_crypto.seal_tacit",
            summary: "Inspect SEAL Sepolia positions and Tacit / STARFISH V2 pools over Tor.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "private_crypto.monerium_review",
            label: "Review Monerium SEPA Order",
            summary: "Validate IBAN/EUR fields locally and prepare an ERC-7730 clear-sign review.",
            mutates_disk: true,
            uses_network: false,
        },
        PackActionSpec {
            id: "private_crypto.aztec_sync",
            label: "Sync Aztec PXE",
            summary: "Sync Aztec notes, balances, and bridge claims over Private Funds Tor.",
            mutates_disk: true,
            uses_network: true,
        },
        PackActionSpec {
            id: "private_crypto.zama_verify_wrapper",
            label: "Verify Zama Wrapper",
            summary: "Check ConfidentialTokenWrappersRegistry validity and observer policy onchain.",
            mutates_disk: true,
            uses_network: true,
        },
    ],
    mcp_domains: &[
        PackMcpDomainSpec {
            domain: "monerium",
            tool_prefix: "cloak_monerium_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "aztec",
            tool_prefix: "cloak_aztec_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "zama",
            tool_prefix: "cloak_zama_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "blackthorn",
            tool_prefix: "cloak_blackthorn_",
            read_only_only: true,
        },
    ],
    workbenches: &[
        PackWorkbenchBinding {
            sphere: "private_funds",
            sub_route: "monerium-sepa",
            panel_id: "monerium-panel",
            display_title: "Monerium",
        },
        PackWorkbenchBinding {
            sphere: "private_funds",
            sub_route: "aztec",
            panel_id: "aztec-panel",
            display_title: "Aztec",
        },
        PackWorkbenchBinding {
            sphere: "private_funds",
            sub_route: "seal",
            panel_id: "seal-panel",
            display_title: "SEAL",
        },
        PackWorkbenchBinding {
            sphere: "private_funds",
            sub_route: "zama",
            panel_id: "zama-panel",
            display_title: "Zama",
        },
        PackWorkbenchBinding {
            sphere: "private_funds",
            sub_route: "tacit",
            panel_id: "tacit-panel",
            display_title: "Tacit",
        },
    ],
    runtimes: &[
        PackRuntimeSpec {
            runtime_id: "anon_funds_aztec",
            pinned_version: "0.12.0",
            install_subdir: "runtime-packs/anon_funds_aztec",
            loopback_only: true,
            sandbox_profile: "aztec-zero-net-helper",
        },
        PackRuntimeSpec {
            runtime_id: "anon_funds_zama",
            pinned_version: "0.12.0",
            install_subdir: "runtime-packs/anon_funds_zama",
            loopback_only: true,
            sandbox_profile: "zama-zero-net-worker",
        },
        PackRuntimeSpec {
            runtime_id: "anon_funds_seal",
            pinned_version: "0.12.0",
            install_subdir: "runtime-packs/anon_funds_seal",
            loopback_only: true,
            sandbox_profile: "seal-confined-cli",
        },
    ],
    storage: PackStorageCompatibility {
        data_subdirs: &["monerium", "aztec", "zama", "seal", "tacit"],
        journal_files: &[
            "monerium/config.json",
            "aztec/status.json",
            "zama/journal.json",
            "starfish-journal.json",
            "blackthorn.json",
        ],
        preserves_v011_layout: true,
    },
};

/// Normalizes a local Tor proxy endpoint by stripping optional `unix://` or `unix:` prefixes.
pub fn normalize_tor_endpoint(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("unix://")
        .or_else(|| trimmed.strip_prefix("unix:"))
        .unwrap_or(trimmed)
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PrivateCryptoPack;

impl CloakPack for PrivateCryptoPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &PRIVATE_CRYPTO_MANIFEST
    }

    fn mcp_tools(&self) -> Vec<Value> {
        let mut tools = monerium_mcp_tool_definitions();
        tools.extend(aztec_mcp_tool_definitions());
        tools.extend(zama_mcp_tool_definitions());
        tools.extend(blackthorn_mcp_tool_definitions());
        tools
    }
}
