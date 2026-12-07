//! Privacy Pools v2 host-owned backend interface, upstream compatibility pins,
//! and zero-network sandboxed worker IPC transport broker (Phase 0–1).
//!
//! Security & architectural invariants:
//! 1. **Replaceable adapter boundary:** All `@0xbow/privacy-pools-v2-sdk` types
//!    live exclusively inside the sandboxed worker (`wallet/privacy-pools-worker`).
//!    Host orchestration talks strictly through the 6-operation
//!    [`PrivacyPoolsBackend`] interface.
//! 2. **Zero direct worker networking & read-only filesystem:** On macOS the
//!    worker executes under `/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))'`
//!    with `HOME` stripped from its environment; non-macOS hosts fail closed
//!    until OS-level sandbox parity lands. Every RPC, ASP, relayer, and artifact
//!    request travels over bounded stdin/stdout IPC through
//!    [`PrivacyPoolsBroker`], which requires `HTTPS_PROXY` (fail-closed) and
//!    dispatches strictly via [`crate::http::build_client`]
//!    (`rustls::client::Resumption::disabled()`, `pool_max_idle_per_host(0)`,
//!    `redirect::Policy::none()`, `referer(false)`, and `Proxy::all(HTTPS_PROXY)`
//!    with per-role/per-operation `IsolateSOCKSAuth`).
//! 3. **Bulk-only ASP privacy firewall:** Individual note status lookups
//!    (`/labels/...`, including percent-encoded variants) are hard-blocked and
//!    ASP requests are restricted to an explicit bulk-only path allowlist before
//!    any socket or Tor proxy is touched.
//! 4. **Honest custody & log hygiene:** Derived protocol keys live strictly in
//!    volatile worker RAM until lock/teardown and are never persisted in
//!    plaintext or emitted in logs/errors.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

use alloy::transports::http::reqwest::{Method, Url};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    http,
    protocol::{Code, Failure},
};

// MARK: - Frozen Upstream Compatibility Pins (Verified 2026-12-06)

pub const PINNED_SDK_PACKAGE: &str = "@0xbow/privacy-pools-v2-sdk";
pub const PINNED_SDK_VERSION: &str = "1.1.0";
pub const PINNED_SDK_INTEGRITY: &str = "sha512-m3cgzdTVF17Lx+cxPTIterqsI+ptT125c5Ate8fTOLSzFQYyUepVZ5wWZR4dmMCsItp9Te6E4SzaDzm0XUfcNA==";
pub const PINNED_SDK_TARBALL_SHA256: &str =
    "eaac81534cbb89e91bace0f08f0e5944648773d009f6a22c8c74372cc9b3a9f2";
pub const PINNED_SDK_GIT_HEAD: &str = "b0b9917d1484dc77ae31f2b51dc12407cd64696f";
pub const PINNED_APP_IDENTIFIER: &str = "TODO-privacy-pools-v2";
pub const PINNED_ROOT_DERIVATION_INFO: &str = "Standardized-Secret-Derivation-v1-Root";
pub const PINNED_APP_DERIVATION_INFO: &str = "Standardized-Secret-Derivation-v1-App";
pub const PINNED_CIRCUIT_COUNT: usize = 27;

/// Verifier bytecode keccak256 hashes verified live on-chain (2026-12-06).
pub const PROD_DEPOSIT_VERIFIER_CODEHASH: &str =
    "0x4553d31b9e821dd56a5f09a658d79197d88965822e20ec22cb7f29df62af382f";
pub const PROD_RAGEQUIT_VERIFIER_CODEHASH: &str =
    "0x62104936399e7ede06eeb56294c555105eb4e8c81ef60f94570005821052d89b";
pub const SEPOLIA_DEPOSIT_VERIFIER_CODEHASH: &str =
    "0xe658d2e96dcf785acf351f888dab179628e9afb6c33a949de580753e30e8ed77";
pub const SEPOLIA_RAGEQUIT_VERIFIER_CODEHASH: &str =
    "0xabf1d6b0b71704ded1ae8e2fd9784c744e7a0f561a70a76a99e075b84afd4a4a";

/// Asset route describing how an external user-facing asset enters/exits the pool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AssetRoute {
    /// Shielded directly as the external token (`ETH`, Sepolia `USDC`/`USDT`).
    DirectPoolAsset {
        symbol: String,
        pool_asset_address: String,
        decimals: u8,
        vetting_fee_bps: u32,
        min_amount_raw: String,
    },
    /// Shielded as an 18-decimal ERC-4626 Aave yield share (`ppUSDC`/`ppUSDT`/`ppETH`)
    /// bridged through `PPRouter` on deposit/withdraw and `PPYieldTokenZap` on ragequit unwrap.
    YieldShareWrapped {
        external_symbol: String,
        external_token_address: String,
        external_decimals: u8,
        share_symbol: String,
        share_token_address: String,
        share_decimals: u8,
        pp_router_address: String,
        zap_address: String,
        native_mode: bool,
        min_share_amount_raw: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsChainManifest {
    pub chain_id: u64,
    pub name: &'static str,
    pub from_block: u64,
    pub pool_vault: &'static str,
    pub pool_vault_impl: &'static str,
    pub entrypoint: &'static str,
    pub entrypoint_impl: &'static str,
    pub keystore: &'static str,
    pub keystore_impl: &'static str,
    pub asp_registry: &'static str,
    pub asp_registry_impl: &'static str,
    pub privacy_pool_relay: &'static str,
    pub relay_swaps: Option<&'static str>,
    pub deposit_verifier: &'static str,
    pub deposit_verifier_codehash: &'static str,
    pub ragequit_verifier: &'static str,
    pub ragequit_verifier_codehash: &'static str,
    pub asp_base_url: &'static str,
    pub asp_x25519_public_key: &'static str,
    pub relayer_base_url: &'static str,
    pub relayer_signer_eoa: &'static str,
    pub swaps_supported: bool,
    pub asset_routes: Vec<AssetRoute>,
}

/// Returns the frozen Phase 0 per-chain deployment manifests verified live on 2026-12-06.
pub fn frozen_chain_manifests() -> Vec<PrivacyPoolsChainManifest> {
    vec![
        PrivacyPoolsChainManifest {
            chain_id: 11_155_111,
            name: "sepolia",
            from_block: 10_994_884,
            pool_vault: "0x09b94d3127019298757A6ceeB7911922085f7C01",
            pool_vault_impl: "0x94515c7469eb8be37a5188f6ebe327bf8a9753a8",
            entrypoint: "0xEB3e3961008952348445513e418ad6F43C23ca9a",
            entrypoint_impl: "0x6370b20d1afdde4a6681f43a3124e863279c4454",
            keystore: "0x6d264aCb9C3A7A3105c29470AfE2F5F1EC203C73",
            keystore_impl: "0x2aa77fa12ec391df772157e223f6b1d9862c20ad",
            asp_registry: "0x35D29EFDCf067599ab4A53cf40229477f0b1cA9c",
            asp_registry_impl: "0x3e98ed1a80d16a92d42314809b5e11a612fb98d2",
            privacy_pool_relay: "0x7430cc030d7eb8C83E76cD983996982C8C054204",
            relay_swaps: None,
            deposit_verifier: "0x6b780f56aa1007AbD19980Cef5b8a68a74F34d06",
            deposit_verifier_codehash: SEPOLIA_DEPOSIT_VERIFIER_CODEHASH,
            ragequit_verifier: "0x03b81C5620A5A736cC7084337BD0eBE272ff6f0a",
            ragequit_verifier_codehash: SEPOLIA_RAGEQUIT_VERIFIER_CODEHASH,
            asp_base_url: "https://api-dev.0xbow.io",
            asp_x25519_public_key: "0x18656ba6d7862cb11d995afe20bf8761edee05ec28aa29bfbcf31ebd19dede71",
            relayer_base_url: "https://relayer-v2-staging-149184580131.us-east1.run.app",
            relayer_signer_eoa: "0x4Ba5fF376865b370790A56276C63e7984DCFf1f7",
            swaps_supported: false,
            asset_routes: vec![
                AssetRoute::DirectPoolAsset {
                    symbol: "ETH".to_owned(),
                    pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".to_owned(),
                    decimals: 18,
                    vetting_fee_bps: 0,
                    min_amount_raw: "1".to_owned(),
                },
                AssetRoute::DirectPoolAsset {
                    symbol: "USDC".to_owned(),
                    pool_asset_address: "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238".to_owned(),
                    decimals: 6,
                    vetting_fee_bps: 100,
                    min_amount_raw: "1".to_owned(),
                },
                AssetRoute::DirectPoolAsset {
                    symbol: "USDT".to_owned(),
                    pool_asset_address: "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0".to_owned(),
                    decimals: 6,
                    vetting_fee_bps: 0,
                    min_amount_raw: "1".to_owned(),
                },
            ],
        },
        PrivacyPoolsChainManifest {
            chain_id: 8_453,
            name: "base",
            from_block: 52_818_508,
            pool_vault: "0x0Eb42804BF897662aF851370eaeAdcDBEC1b97ed",
            pool_vault_impl: "0x5f89cd5c3610c2ad870b1b33126d209fecdb69c7",
            entrypoint: "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3",
            entrypoint_impl: "0xce641ed02c54b074be5d04ce345d1cedeaaf39ed",
            keystore: "0x6E463391c79b7e1A88eF26E0B023f9A6C9938a71",
            keystore_impl: "0x7b915008ffa267271e9e328430fe328ea02c5f04",
            asp_registry: "0x259C0BEa1d783c202509BD3b2688d23b8AEf58B0",
            asp_registry_impl: "0x046991310b099e86af239d3a4f3ab3e196f24ec7",
            privacy_pool_relay: "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461",
            relay_swaps: Some("0xd0395c08DD8eA7671a7A65bDca8E473e8E8260a8"),
            deposit_verifier: "0x2b77560931C0E502e07a1Ed6deEa6595C49b78d4",
            deposit_verifier_codehash: PROD_DEPOSIT_VERIFIER_CODEHASH,
            ragequit_verifier: "0x14C1D6213a3EEa5898802Bb0427951e83Ca91BF9",
            ragequit_verifier_codehash: PROD_RAGEQUIT_VERIFIER_CODEHASH,
            asp_base_url: "https://api-v2.0xbow.io",
            asp_x25519_public_key: "0x3f651e2321b9b78c3690064b025b610942cbf755e28d44726378cf853cfd8f34",
            relayer_base_url: "https://relayer-v2-prod-149184580131.us-east1.run.app",
            relayer_signer_eoa: "0x9e2f1B234953F46c6091636290E9035618EA3C07",
            swaps_supported: true,
            asset_routes: vec![
                AssetRoute::DirectPoolAsset {
                    symbol: "ETH".to_owned(),
                    pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".to_owned(),
                    decimals: 18,
                    vetting_fee_bps: 0,
                    min_amount_raw: "4000000000000000".to_owned(),
                },
                AssetRoute::YieldShareWrapped {
                    external_symbol: "USDC".to_owned(),
                    external_token_address: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".to_owned(),
                    external_decimals: 6,
                    share_symbol: "ppUSDC".to_owned(),
                    share_token_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".to_owned(),
                    share_decimals: 18,
                    pp_router_address: "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e".to_owned(),
                    zap_address: "0x34F9F5c4788a60eae7A8901d83E0bbe56Ab43251".to_owned(),
                    native_mode: false,
                    min_share_amount_raw: "10000000000000000000".to_owned(),
                },
                AssetRoute::YieldShareWrapped {
                    external_symbol: "ETH".to_owned(),
                    external_token_address: "0x4200000000000000000000000000000000000006".to_owned(),
                    external_decimals: 18,
                    share_symbol: "ppETH".to_owned(),
                    share_token_address: "0x319aBEE703b5f6c3dB9c2f126475ef49B20Fdd49".to_owned(),
                    share_decimals: 18,
                    pp_router_address: "0xc0FBB5D5936a6f089C1B30Ff0Fd0BEAd27b9F766".to_owned(),
                    zap_address: "0x6C17bE9c864254CA4b2d36223f31AdE94B4d64c2".to_owned(),
                    native_mode: true,
                    min_share_amount_raw: "4000000000000000".to_owned(),
                },
            ],
        },
        PrivacyPoolsChainManifest {
            chain_id: 1,
            name: "ethereum",
            from_block: 25_893_288,
            pool_vault: "0x0Eb42804BF897662aF851370eaeAdcDBEC1b97ed",
            pool_vault_impl: "0x5f89cd5c3610c2ad870b1b33126d209fecdb69c7",
            entrypoint: "0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3",
            entrypoint_impl: "0xce641ed02c54b074be5d04ce345d1cedeaaf39ed",
            keystore: "0x6E463391c79b7e1A88eF26E0B023f9A6C9938a71",
            keystore_impl: "0x7b915008ffa267271e9e328430fe328ea02c5f04",
            asp_registry: "0x259C0BEa1d783c202509BD3b2688d23b8AEf58B0",
            asp_registry_impl: "0x046991310b099e86af239d3a4f3ab3e196f24ec7",
            privacy_pool_relay: "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461",
            relay_swaps: Some("0xd0395c08DD8eA7671a7A65bDca8E473e8E8260a8"),
            deposit_verifier: "0xEe96Ca04d2Ab2eC9A8803eb78F39b2875dFF6fdf",
            deposit_verifier_codehash: PROD_DEPOSIT_VERIFIER_CODEHASH,
            ragequit_verifier: "0x5a06582115953E2cAbeD8e6A0EeAE35BA430118f",
            ragequit_verifier_codehash: PROD_RAGEQUIT_VERIFIER_CODEHASH,
            asp_base_url: "https://api-v2.0xbow.io",
            asp_x25519_public_key: "0x3f651e2321b9b78c3690064b025b610942cbf755e28d44726378cf853cfd8f34",
            relayer_base_url: "https://relayer-v2-prod-149184580131.us-east1.run.app",
            relayer_signer_eoa: "0x9e2f1B234953F46c6091636290E9035618EA3C07",
            swaps_supported: true,
            asset_routes: vec![
                AssetRoute::DirectPoolAsset {
                    symbol: "ETH".to_owned(),
                    pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".to_owned(),
                    decimals: 18,
                    vetting_fee_bps: 0,
                    min_amount_raw: "4000000000000000".to_owned(),
                },
                AssetRoute::YieldShareWrapped {
                    external_symbol: "USDC".to_owned(),
                    external_token_address: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned(),
                    external_decimals: 6,
                    share_symbol: "ppUSDC".to_owned(),
                    share_token_address: "0xC246aFb23482fF9596E9cee5f1f678eFe0EB1ad6".to_owned(),
                    share_decimals: 18,
                    pp_router_address: "0xe76E793d776c1e207aD7a7fa7C57d27420d85110".to_owned(),
                    zap_address: "0x9Ea986BcDF6784D85B518b15bEEE1E65b585817B".to_owned(),
                    native_mode: false,
                    min_share_amount_raw: "10000000000000000000".to_owned(),
                },
                AssetRoute::YieldShareWrapped {
                    external_symbol: "USDT".to_owned(),
                    external_token_address: "0xdAC17F958D2ee523a2206206994597C13D831ec7".to_owned(),
                    external_decimals: 6,
                    share_symbol: "ppUSDT".to_owned(),
                    share_token_address: "0xA4cF419558Ef36CC6FfB666195684dC963910426".to_owned(),
                    share_decimals: 18,
                    pp_router_address: "0x13a0b86bac3e0C29bd64fED7BCD2EE84f371f41C".to_owned(),
                    zap_address: "0xDC3D922df81FC7B7f58229431ED91acB0482f3A5".to_owned(),
                    native_mode: false,
                    min_share_amount_raw: "10000000000000000000".to_owned(),
                },
                AssetRoute::YieldShareWrapped {
                    external_symbol: "ETH".to_owned(),
                    external_token_address: "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2".to_owned(),
                    external_decimals: 18,
                    share_symbol: "ppETH".to_owned(),
                    share_token_address: "0x66051920D25af4E3596A8a46309F4D045F9D83B7".to_owned(),
                    share_decimals: 18,
                    pp_router_address: "0x77613D670BB9fD48A9898D0eac8ebf21B566F960".to_owned(),
                    zap_address: "0x33c1eEf370bBb447414156CFc4fDABD434776EAf".to_owned(),
                    native_mode: true,
                    min_share_amount_raw: "4000000000000000".to_owned(),
                },
            ],
        },
    ]
}

// MARK: - Narrow Host-Owned 6-Operation PrivacyPoolsBackend Interface

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustodyAuthorizationModel {
    /// Phase 0–1 chosen model: host enforces per-operation owner auth (Touch ID /
    /// Windows Hello / hardware policy) while an unlocked sandboxed worker holds
    /// EIP-712-derived protocol keys strictly in volatile RAM until lock/teardown.
    HostEnforcedPerOpWithVolatileWorkerKeys,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyPoolsOpKind {
    Deposit,
    PrivateTransfer,
    RelayedWithdraw,
    RagequitPublicExit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesSyncRequest {
    pub chain_id: u64,
    pub op_id: String,
    pub from_block: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesSyncResponse {
    pub chain_id: u64,
    pub synced_block: u64,
    pub on_chain_asp_root: String,
    pub asp_root_verified_on_chain: bool,
    pub bulk_sync_only: bool,
    pub supported_routes: Vec<AssetRoute>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareOperationRequest {
    pub op_id: String,
    pub chain_id: u64,
    pub kind: PrivacyPoolsOpKind,
    pub asset_symbol: String,
    pub amount_decimal: String,
    pub recipient: Option<String>,
    pub artifacts_prewarmed: bool,
    pub state_synced: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedOperationPlan {
    pub op_id: String,
    pub chain_id: u64,
    pub kind: PrivacyPoolsOpKind,
    pub processor_address: String,
    pub asset_route: AssetRoute,
    pub quoted_fee_raw: String,
    pub quote_expires_at_unix: i64,
    pub privacy_impact_summary: String,
    pub plan_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostAuthorization {
    pub op_id: String,
    pub approved_plan_sha256: String,
    pub owner_authenticated: bool,
    pub custody_model: CustodyAuthorizationModel,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedOperation {
    pub plan: PreparedOperationPlan,
    pub authorization: HostAuthorization,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmittedOperation {
    pub op_id: String,
    pub tx_hash: Option<String>,
    pub nullifiers: Vec<String>,
    pub persisted_recovery_row: bool,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationState {
    pub op_id: String,
    pub on_chain_nullifier_spent: bool,
    pub safe_to_retry: bool,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultBackupRequest {
    pub mode: String,
    pub encrypted_csw2_blob_base64: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultBackupResult {
    pub restored_note_count: usize,
    pub encrypted_csw2_blob_base64: Option<String>,
}

/// Narrow 6-operation host-owned backend trait isolating Cloak from any specific
/// Privacy Pools v2 SDK implementation (`@0xbow/privacy-pools-v2-sdk`, Kohaku PR #258,
/// or a future native Rust prover).
#[async_trait]
pub trait PrivacyPoolsBackend: Send + Sync {
    async fn capabilities_and_sync(
        &mut self,
        req: &CapabilitiesSyncRequest,
    ) -> Result<CapabilitiesSyncResponse, Failure>;

    async fn prepare(
        &mut self,
        req: &PrepareOperationRequest,
    ) -> Result<PreparedOperationPlan, Failure>;

    async fn authorize(
        &mut self,
        plan: &PreparedOperationPlan,
        authorization: &HostAuthorization,
    ) -> Result<AuthorizedOperation, Failure>;

    async fn prove_and_submit(
        &mut self,
        auth: &AuthorizedOperation,
    ) -> Result<SubmittedOperation, Failure>;

    async fn reconcile(&mut self, op_id: &str) -> Result<ReconciliationState, Failure>;

    async fn export_and_restore(
        &mut self,
        req: &VaultBackupRequest,
    ) -> Result<VaultBackupResult, Failure>;
}

// MARK: - Role-Scoped Rust Transport Broker (Zero Direct Worker Networking)

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerRole {
    PpRpc,
    PpAsp,
    PpRelayer,
    PpArtifact,
}

impl BrokerRole {
    pub fn as_scope(self) -> &'static str {
        match self {
            BrokerRole::PpRpc => "pp_rpc",
            BrokerRole::PpAsp => "pp_asp",
            BrokerRole::PpRelayer => "pp_relayer",
            BrokerRole::PpArtifact => "pp_artifact",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrokerHttpRequest {
    pub role: BrokerRole,
    pub op_id: String,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body_base64: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrokerHttpResponse {
    pub status: u16,
    pub body_base64: String,
    pub sha256_hex: String,
}

/// Audit record emitted by [`PrivacyPoolsBroker`] for every brokered call (redacted:
/// never carries signatures, keys, request bodies, or witness bytes).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrokerTraceEntry {
    pub role: BrokerRole,
    pub op_id: String,
    pub scope_tag: String,
    pub host: String,
    pub path: String,
    pub outcome: String,
}

/// Fail-closed transport policy enforced inside the Rust broker before any HTTP
/// request leaves the process.
#[derive(Clone, Debug)]
pub struct BrokerPolicy {
    pub allowed_authorities: BTreeMap<BrokerRole, BTreeSet<String>>,
    /// Strictly `false` in production; unit/integration tests may enable `http://127.0.0.1`
    /// only for ephemeral local loopback mock servers.
    pub allow_loopback_http_for_tests: bool,
    pub timeout: Duration,
    /// Mandatory SHA-256 integrity pin enforced on `pp_artifact` downloads keyed by exact final URL path segment.
    pub expected_artifact_sha256: BTreeMap<String, String>,
}

const MAX_STANDARD_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARTIFACT_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
const MAX_IPC_LINE_BYTES: usize = 32 * 1024 * 1024;
/// Upper bound for waiting on a single IPC line from the sandboxed Node worker
/// (accommodates Groth16 proving while preventing permanent Tokio hangs on worker deadlock).
const WORKER_IPC_READ_TIMEOUT: Duration = Duration::from_secs(120);
const MACOS_WORKER_SEATBELT_PROFILE: &str = "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal \"/dev/null\"))";

impl BrokerPolicy {
    pub fn new(timeout: Duration) -> Self {
        Self {
            allowed_authorities: BTreeMap::new(),
            allow_loopback_http_for_tests: false,
            timeout,
            expected_artifact_sha256: BTreeMap::new(),
        }
    }

    pub fn allow_url(&mut self, role: BrokerRole, raw_url: &str) -> Result<(), Failure> {
        let parsed = Url::parse(raw_url)
            .map_err(|_| Failure::invalid_request("Invalid broker allowlist URL.", "pp broker"))?;
        let authority = normalized_authority(&parsed)?;
        self.allowed_authorities
            .entry(role)
            .or_default()
            .insert(authority);
        Ok(())
    }

    pub fn validate(&self, req: &BrokerHttpRequest) -> Result<Url, Failure> {
        if req.op_id.trim().is_empty()
            || req.op_id.len() > 64
            || !req
                .op_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Failure::invalid_request(
                "Invalid Privacy Pools operation scope ID.",
                "pp broker op_id",
            ));
        }

        let url = Url::parse(&req.url).map_err(|_| {
            Failure::invalid_request(
                "Malformed URL in Privacy Pools worker request.",
                "pp broker",
            )
        })?;

        if !url.username().is_empty() || url.password().is_some() {
            return Err(Failure::new(
                Code::Rejected,
                "Privacy Pools broker refuses URLs containing embedded userinfo credentials.",
                "pp broker userinfo",
            ));
        }

        match url.scheme() {
            "https" => {}
            "http"
                if self.allow_loopback_http_for_tests
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost")) => {}
            _ => {
                return Err(Failure::new(
                    Code::Rejected,
                    "Privacy Pools broker requires HTTPS for all remote endpoints.",
                    "pp broker scheme",
                ));
            }
        }

        let authority = normalized_authority(&url)?;
        let allowed = self
            .allowed_authorities
            .get(&req.role)
            .is_some_and(|set| set.contains(&authority));
        if !allowed {
            return Err(Failure::new(
                Code::Rejected,
                "Requested host is not allowlisted for this Privacy Pools service role.",
                "pp broker allowlist",
            ));
        }

        // Strict ASP bulk-only privacy firewall: normalize percent-encoding iteratively,
        // reject `/labels` and path traversal, and enforce an explicit bulk-only path allowlist.
        if req.role == BrokerRole::PpAsp {
            let Some(normalized_path) = normalize_asp_path(url.path()) else {
                return Err(Failure::new(
                    Code::Rejected,
                    "Malformed or over-encoded ASP path blocked by bulk-only firewall.",
                    "pp asp bulk-only",
                ));
            };
            if normalized_path.contains("/labels")
                || !is_allowed_bulk_asp_path(&normalized_path, self.allow_loopback_http_for_tests)
            {
                return Err(Failure::new(
                    Code::Rejected,
                    "Non-bulk or individual note ASP lookups are blocked to prevent deposit-to-caller linkage; use bulk association-set sync.",
                    "pp asp bulk-only",
                ));
            }
        }

        // Fail closed on unpinned circuit artifact downloads before touching the network.
        if req.role == BrokerRole::PpArtifact {
            let pinned = artifact_path_segment(&url)
                .is_some_and(|seg| self.expected_artifact_sha256.contains_key(seg));
            if !pinned {
                return Err(Failure::new(
                    Code::Rejected,
                    "Unpinned Privacy Pools circuit artifact download blocked; pin an exact SHA-256 first.",
                    "artifact_unpinned",
                ));
            }
        }

        Ok(url)
    }
}

fn percent_decode_once(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_asp_path(raw_path: &str) -> Option<String> {
    let mut current = raw_path.to_owned();
    for _ in 0..4 {
        let decoded = percent_decode_once(&current)?;
        if decoded == current {
            break;
        }
        current = decoded;
    }
    if current.contains('%') || current.contains('\\') || current.contains('\0') {
        return None;
    }
    if current.split('/').any(|seg| seg == ".." || seg == ".") {
        return None;
    }
    Some(current.to_ascii_lowercase())
}

fn is_allowed_bulk_asp_path(path: &str, allow_loopback_http_for_tests: bool) -> bool {
    if path.starts_with("/association-set/")
        || path == "/public-key"
        || path == "/global/public/entrypoints"
        || path.starts_with("/public/event-snapshot/")
        || path == "/public/note-events"
        || path.starts_with("/public/note-events/")
        || (allow_loopback_http_for_tests && path.starts_with("/asp/"))
    {
        return true;
    }
    // SDK `HttpASPDataProvider` also scopes bulk public endpoints under `/{chainId}/public/...`
    // (e.g., `/11155111/public/event-snapshot/payload`, `/11155111/public/note-events`,
    // `/8453/public/ppusdc-rate-history`, `/8453/public/yield-deposits`).
    if let Some(rest) = path.strip_prefix('/')
        && let Some((chain_seg, tail)) = rest.split_once('/')
        && !chain_seg.is_empty()
        && chain_seg.bytes().all(|b| b.is_ascii_digit())
    {
        return tail == "public/event-snapshot/payload"
            || tail.starts_with("public/event-snapshot/")
            || tail == "public/note-events"
            || tail.starts_with("public/note-events/")
            || tail == "public/ppusdc-rate-history"
            || tail == "public/yield-deposits";
    }
    false
}

fn artifact_path_segment(url: &Url) -> Option<&str> {
    url.path_segments()
        .and_then(|mut segments| segments.rfind(|seg| !seg.is_empty()))
}

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
}

fn is_stripped_worker_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host"
            | "proxy-authorization"
            | "referer"
            | "cookie"
            | "authorization"
            | "x-forwarded-for"
            | "x-real-ip"
            | "origin"
            | "user-agent"
    )
}

fn normalized_authority(url: &Url) -> Result<String, Failure> {
    let host = url
        .host_str()
        .ok_or_else(|| Failure::invalid_request("Missing host in broker URL.", "pp broker host"))?
        .to_ascii_lowercase();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| Failure::invalid_request("Missing port in broker URL.", "pp broker port"))?;
    Ok(format!("{host}:{port}"))
}

/// Rust host broker that executes validated worker HTTP calls strictly via
/// [`crate::http::build_client`] (TLS resumption disabled, zero pooling, zero
/// redirects, `Proxy::all(HTTPS_PROXY)` with per-role/per-op `IsolateSOCKSAuth`).
pub struct PrivacyPoolsBroker {
    policy: BrokerPolicy,
    trace: Vec<BrokerTraceEntry>,
}

impl PrivacyPoolsBroker {
    pub fn new(policy: BrokerPolicy) -> Self {
        Self {
            policy,
            trace: Vec::new(),
        }
    }

    pub fn trace(&self) -> &[BrokerTraceEntry] {
        &self.trace
    }

    pub fn policy(&self) -> &BrokerPolicy {
        &self.policy
    }

    pub fn policy_mut(&mut self) -> &mut BrokerPolicy {
        &mut self.policy
    }

    /// Downloads a single pinned `pp_artifact` payload strictly through the broker,
    /// returning raw verified bytes directly (zero base64 encode/decode overhead for
    /// 50–100 MB `.zkey` ceremony files).
    pub async fn fetch_verified_artifact_bytes(
        &mut self,
        op_id: &str,
        url: &str,
    ) -> Result<(Vec<u8>, String), Failure> {
        let req = BrokerHttpRequest {
            role: BrokerRole::PpArtifact,
            op_id: op_id.to_owned(),
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        let (_status, bytes, sha256_hex) = self.execute_raw(&req).await?;
        Ok((bytes, sha256_hex))
    }

    pub async fn execute(
        &mut self,
        req: &BrokerHttpRequest,
    ) -> Result<BrokerHttpResponse, Failure> {
        let (status, bytes, sha256_hex) = self.execute_raw(req).await?;
        Ok(BrokerHttpResponse {
            status,
            body_base64: base64_encode(&bytes),
            sha256_hex,
        })
    }

    async fn execute_raw(
        &mut self,
        req: &BrokerHttpRequest,
    ) -> Result<(u16, Vec<u8>, String), Failure> {
        let scope_tag = format!("{}-{}", req.role.as_scope(), req.op_id);
        let url = match self.policy.validate(req) {
            Ok(u) => u,
            Err(err) => {
                let (host, path) = Url::parse(&req.url)
                    .map(|u| {
                        (
                            u.host_str().unwrap_or("<invalid>").to_owned(),
                            u.path().to_owned(),
                        )
                    })
                    .unwrap_or_else(|_| ("<invalid>".to_owned(), "<invalid>".to_owned()));
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: format!("blocked:{}", err.place),
                });
                return Err(err);
            }
        };

        let host = url.host_str().unwrap_or("").to_owned();
        let path = url.path().to_owned();

        let method = match req.method.to_ascii_uppercase().as_str() {
            "GET" => Method::GET,
            "POST" => Method::POST,
            _ => {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "blocked:method".to_owned(),
                });
                return Err(Failure::invalid_request(
                    "Privacy Pools broker only allows GET and POST.",
                    "pp broker method",
                ));
            }
        };

        // Enforce fail-closed Tor proxy requirement outside loopback unit tests:
        // missing/empty `HTTPS_PROXY` or non-loopback/target-matching `CLOAK_WALLET_NO_PROXY`
        // must fail closed before constructing any HTTP client.
        if !self.policy.allow_loopback_http_for_tests {
            let proxy_present = std::env::var("HTTPS_PROXY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            if !proxy_present {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "blocked:pp broker proxy_required".to_owned(),
                });
                return Err(Failure::new(
                    Code::Rejected,
                    "Privacy Pools broker requires HTTPS_PROXY to be configured (fail-closed).",
                    "pp broker proxy_required",
                ));
            }

            if let Ok(bypass) = std::env::var("CLOAK_WALLET_NO_PROXY") {
                let target_host_lower = host.to_ascii_lowercase();
                let invalid_bypass = bypass
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .any(|entry| {
                        let entry_host = entry.split(':').next().unwrap_or(entry);
                        !is_loopback_host(entry_host)
                            || entry_host.eq_ignore_ascii_case(&target_host_lower)
                    });
                if invalid_bypass {
                    self.trace.push(BrokerTraceEntry {
                        role: req.role,
                        op_id: req.op_id.clone(),
                        scope_tag,
                        host,
                        path,
                        outcome: "blocked:pp broker no_proxy_bypass".to_owned(),
                    });
                    return Err(Failure::new(
                        Code::Rejected,
                        "Privacy Pools broker refuses CLOAK_WALLET_NO_PROXY bypass.",
                        "pp broker no_proxy_bypass",
                    ));
                }
            }
        }

        // Build a fresh hardened client per (role, op_id):
        // - TLS session resumption disabled
        // - pool_max_idle_per_host(0)
        // - redirect::Policy::none()
        // - Proxy::all(HTTPS_PROXY) with fresh IsolateSOCKSAuth credentials
        let client = http::build_client(&scope_tag, self.policy.timeout)?;
        let mut builder = client.request(method, url.clone());
        for (k, v) in &req.headers {
            if is_stripped_worker_header(k) {
                continue;
            }
            builder = builder.header(k.as_str(), v.as_str());
        }
        if let Some(b64) = &req.body_base64 {
            let decoded = base64_decode(b64).ok_or_else(|| {
                Failure::invalid_request("Invalid base64 request body.", "pp broker body")
            })?;
            builder = builder.body(decoded);
        }

        let mut resp = match builder.send().await {
            Ok(r) => r,
            Err(_) => {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "failed:network".to_owned(),
                });
                return Err(Failure::network("pp broker send"));
            }
        };

        let status = resp.status().as_u16();
        // Fail closed on HTTP redirects (3xx): never follow cross-host or clearnet redirects!
        if (300..400).contains(&status) {
            self.trace.push(BrokerTraceEntry {
                role: req.role,
                op_id: req.op_id.clone(),
                scope_tag,
                host,
                path,
                outcome: format!("blocked:redirect_{status}"),
            });
            return Err(Failure::new(
                Code::Rejected,
                "Privacy Pools broker refuses HTTP redirects to prevent host-allowlist or Tor scope escape.",
                "pp broker redirect",
            ));
        }

        let max_response_bytes = match req.role {
            BrokerRole::PpArtifact => MAX_ARTIFACT_RESPONSE_BYTES,
            BrokerRole::PpRpc | BrokerRole::PpAsp | BrokerRole::PpRelayer => {
                MAX_STANDARD_RESPONSE_BYTES
            }
        };
        if resp
            .content_length()
            .is_some_and(|len| len > max_response_bytes as u64)
        {
            self.trace.push(BrokerTraceEntry {
                role: req.role,
                op_id: req.op_id.clone(),
                scope_tag,
                host,
                path,
                outcome: "blocked:response_too_large".to_owned(),
            });
            return Err(Failure::new(
                Code::Rejected,
                "Privacy Pools broker response exceeded maximum allowed size.",
                "response_too_large",
            ));
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|_| Failure::network("pp broker read"))?
        {
            if bytes.len().saturating_add(chunk.len()) > max_response_bytes {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "blocked:response_too_large".to_owned(),
                });
                return Err(Failure::new(
                    Code::Rejected,
                    "Privacy Pools broker response exceeded maximum allowed size.",
                    "response_too_large",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let sha256_hex = hex::encode(Sha256::digest(&bytes));

        if req.role == BrokerRole::PpArtifact {
            let Some(expected_sha) = artifact_path_segment(&url)
                .and_then(|seg| self.policy.expected_artifact_sha256.get(seg))
            else {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "blocked:artifact_unpinned".to_owned(),
                });
                return Err(Failure::new(
                    Code::Rejected,
                    "Unpinned Privacy Pools circuit artifact download blocked; pin an exact SHA-256 first.",
                    "artifact_unpinned",
                ));
            };
            if !sha256_hex.eq_ignore_ascii_case(expected_sha) {
                self.trace.push(BrokerTraceEntry {
                    role: req.role,
                    op_id: req.op_id.clone(),
                    scope_tag,
                    host,
                    path,
                    outcome: "blocked:artifact_sha256_mismatch".to_owned(),
                });
                return Err(Failure::new(
                    Code::Rejected,
                    "Downloaded Privacy Pools circuit artifact failed SHA-256 verification.",
                    "pp artifact sha256",
                ));
            }
        }

        if status >= 400 {
            self.trace.push(BrokerTraceEntry {
                role: req.role,
                op_id: req.op_id.clone(),
                scope_tag,
                host,
                path,
                outcome: format!("failed:http_{status}"),
            });
            return Err(Failure::network("pp broker http status"));
        }

        self.trace.push(BrokerTraceEntry {
            role: req.role,
            op_id: req.op_id.clone(),
            scope_tag,
            host,
            path,
            outcome: format!("ok:http_{status}"),
        });

        Ok((status, bytes, sha256_hex))
    }
}

// MARK: - Per-Chain Ceremony Manifests & Read-Only Verified Local Artifact Cache

/// Trusted-setup ceremony tier verified live on-chain (`eth_call verifyProof`, 2026-12-06):
/// - `SepoliaStaging`: `@0xbow/privacy-pools-v2-sdk@1.0.0` ceremony matching Sepolia
///   `depositVerifier` (`0x6b780f56...`, codehash `0xe658d2e9...`).
/// - `Production`: `@0xbow/privacy-pools-v2-sdk@1.1.0` ceremony matching Base (`0x2b775609...`)
///   and Ethereum (`0xEe96Ca04...`) `depositVerifier` (codehash `0x4553d31b...`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CeremonyTier {
    SepoliaStaging,
    Production,
}

impl CeremonyTier {
    pub fn as_dir_name(self) -> &'static str {
        match self {
            CeremonyTier::SepoliaStaging => "sepolia-staging-1.0.0",
            CeremonyTier::Production => "production-1.1.0",
        }
    }

    pub fn for_chain_id(chain_id: u64) -> Result<Self, Failure> {
        match chain_id {
            11_155_111 => Ok(CeremonyTier::SepoliaStaging),
            1 | 8_453 => Ok(CeremonyTier::Production),
            _ => Err(Failure::invalid_request(
                "Unsupported Privacy Pools v2 chain ID for ceremony selection.",
                "pp ceremony chain",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CircuitArtifactPin {
    pub circuit: &'static str,
    pub wasm_cid: &'static str,
    pub wasm_sha256: &'static str,
    pub proving_key_cid: &'static str,
    pub proving_key_sha256: &'static str,
    pub verification_key_cid: &'static str,
    pub verification_key_sha256: &'static str,
}

/// Returns the verified ceremony artifact pins for `tier` (core `deposit`, `ragequit`,
/// and `transact_1x1`..`transact_2x2` circuits).
pub fn pinned_circuit_artifacts(tier: CeremonyTier) -> &'static [CircuitArtifactPin] {
    match tier {
        CeremonyTier::SepoliaStaging => &[
            CircuitArtifactPin {
                circuit: "deposit",
                wasm_cid: "QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD",
                wasm_sha256: "833e7b3c44a900a95496009a36284e11f57ba0385fab6b63f92075750817550a",
                proving_key_cid: "QmapgvDJc2ZSA3FLi9YwA7vd7QNThD2LKa17Zyn4pnDQ6S",
                proving_key_sha256: "0e64b6d15ea540b3ab04d5596ab45d1ed6df0872e0261a850039372104837b30",
                verification_key_cid: "QmPiRu7icgKrxer7DRHwiWHwpyT2UxCfm475FSA5z8APuM",
                verification_key_sha256: "cc0c1647983f2ca75b192e5c671b9b2932fd690709922bf32443a4053cd0912a",
            },
            CircuitArtifactPin {
                circuit: "ragequit",
                wasm_cid: "QmfJSLSutPLJgRbtmothHAn3jFpKmXUwFnAdjecCEmJFQz",
                wasm_sha256: "95108046f922d9cb08a1d4e42c88708af03233551a5e13a7118d7a6eff5d31c4",
                proving_key_cid: "Qmeqe43QyQcASay6pkAw66N3ceSWNipVYShbd2hLvHxfZD",
                proving_key_sha256: "3b0d2c3fdf26363be409dc4f01f5beb1c3cbc3b07a0c1ddb9e825e22e46d9bf4",
                verification_key_cid: "QmP46yuoVXH2KyqMBkkCviTzDqUELiRmAPJDic6P4oUeEn",
                verification_key_sha256: "d285bf7a8f2e38d206c5513771d80816969c75b87558df194c1804ed1ec484d7",
            },
            CircuitArtifactPin {
                circuit: "transact_1x1",
                wasm_cid: "QmYLFBpsJzeKXDfxcKdwz4rrhZTDoWiYyHNkDyreFrFrau",
                wasm_sha256: "bd13ab4130320f095cdee83b42e27877fc6c17f18be3fbdfc55436d33689d262",
                proving_key_cid: "QmTwJqccgYF7bVvVDVHFGnB96tXQLyhRLohaFm3drKs1hr",
                proving_key_sha256: "ba00dc63d1ef0b09a49dbf9348430362ef18dca5309ad5b6f06a896349c4c80a",
                verification_key_cid: "QmfN4QBhkz5NAoo9yd4L8gKjNkap2R4LSKE6yVNS26m4Rh",
                verification_key_sha256: "e429d3e895de5cc9d2839a3fd8303fadd30be3759bac06ce7fb063ceda198308",
            },
            CircuitArtifactPin {
                circuit: "transact_1x2",
                wasm_cid: "QmYmzdZR25VGfXnfsKY3tjm4ymjbCt67pgnhdqDBDwvxPR",
                wasm_sha256: "71ffcdc53e5808c89ebf735ef45d0ffabfce9e6f640d565adc4f02e36ad1a72e",
                proving_key_cid: "QmUrciJbUu12kwTPxJEwPHmBT9pgeLkxeG1y4agCuMpFFu",
                proving_key_sha256: "f107598438dee56e053d76724500a58f91457fec14df0f4ee057042a1025bf07",
                verification_key_cid: "QmRyrzFTq7gGcTcBtAnvA6WLBpX1Csi6SZSSJDgDQLjXFi",
                verification_key_sha256: "3bb6f18aa4fec0961151fdc21a74ad9ca7326356cd4a4151b3e808dc12e30ad4",
            },
            CircuitArtifactPin {
                circuit: "transact_2x2",
                wasm_cid: "QmZCCa4bMxB4XesiRQ8Nnxz3PHCdqR9wB14NYz1aaoGmGt",
                wasm_sha256: "578a1241233edffba81ca58c2fd0af48aa6434bd5a667caf02a5e3393a1b3664",
                proving_key_cid: "QmYu1XoUzMAjH4JdUiXdSiRTfgpEDVRceHohhLGigMK8b4",
                proving_key_sha256: "f7c133fd906dae36c88e1052777f03747288c9d4bec2023bf5cd37d315f83355",
                verification_key_cid: "QmTTH1rkq5TVa4z1KQVL3RqvDJhF7xcbbYHARKrCHidGE3",
                verification_key_sha256: "73bc886a46bf4b27e84955960964bc6b622c751504baeb49825de4f6eda8b0ca",
            },
        ],
        CeremonyTier::Production => &[
            CircuitArtifactPin {
                circuit: "deposit",
                wasm_cid: "QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD",
                wasm_sha256: "833e7b3c44a900a95496009a36284e11f57ba0385fab6b63f92075750817550a",
                proving_key_cid: "QmRmMxXerqWixoVcsGzW8ighGLWv65ZMHVeuwYFURaHT78",
                proving_key_sha256: "e6fb5283c7b7511b0422a773d9f054925969e47e8ddf55a6b38b590c951a73a4",
                verification_key_cid: "QmexBLo5WKqq7KZAkGKHwjpFANYU74GBniPcjtShuc2nAp",
                verification_key_sha256: "923f71ca381d6f8ee07c18807f738c4b2617494388efc4b1f914c3253f01da86",
            },
            CircuitArtifactPin {
                circuit: "ragequit",
                wasm_cid: "QmfJSLSutPLJgRbtmothHAn3jFpKmXUwFnAdjecCEmJFQz",
                wasm_sha256: "95108046f922d9cb08a1d4e42c88708af03233551a5e13a7118d7a6eff5d31c4",
                proving_key_cid: "QmS2Xus45NU3opv29DphTkNzEavqQpVjtTNJxcXXm41zyW",
                proving_key_sha256: "044abe871b1b79fecb6b4ca6128d08a142d7ce8665f439032953bae92f6ab076",
                verification_key_cid: "QmYVyUcHm4YDKNPF8Lxa3JXvaFup9ktqdLRPvCqUmtEmaP",
                verification_key_sha256: "ea987f112952f0eda4acd5cfe76ea6a3e8114467b1159207b1aedd8b1c631913",
            },
            CircuitArtifactPin {
                circuit: "transact_1x1",
                wasm_cid: "QmYLFBpsJzeKXDfxcKdwz4rrhZTDoWiYyHNkDyreFrFrau",
                wasm_sha256: "bd13ab4130320f095cdee83b42e27877fc6c17f18be3fbdfc55436d33689d262",
                proving_key_cid: "QmVhz51m6PnfCAo4mi9ufbh9Vp9hx8UZhjbQ8eDrxVg5m4",
                proving_key_sha256: "e92ad88f417c034f073580658839b64fdd1ad3c89a86a9faa926728f80351121",
                verification_key_cid: "QmR8E16n7fcfuGoi7JKdiX1kg2GB65Dy4fgwkybqFJJ7QV",
                verification_key_sha256: "6541ab63bd3859452637989aabfc62949b94952bcdc9dd70ef1d38a4e838c155",
            },
            CircuitArtifactPin {
                circuit: "transact_1x2",
                wasm_cid: "QmYmzdZR25VGfXnfsKY3tjm4ymjbCt67pgnhdqDBDwvxPR",
                wasm_sha256: "71ffcdc53e5808c89ebf735ef45d0ffabfce9e6f640d565adc4f02e36ad1a72e",
                proving_key_cid: "QmTQbU7YjFsTm1CjJdWDnYWAbJM7iTAoXf8t1Fc7nMxfyz",
                proving_key_sha256: "996b738388d50b8e85fa1c84b0733ac70ad3c2f320e226037d91ad8c8bf1335f",
                verification_key_cid: "QmTKP8kLbyM1go6AWZpsdJRpVry9mKKYcqG4c7XMG6DvzV",
                verification_key_sha256: "9d272d508ac04695a99cd89fa93e5fcc979fb8ad9a8db919ea28afd3de7e277e",
            },
            CircuitArtifactPin {
                circuit: "transact_2x2",
                wasm_cid: "QmZCCa4bMxB4XesiRQ8Nnxz3PHCdqR9wB14NYz1aaoGmGt",
                wasm_sha256: "578a1241233edffba81ca58c2fd0af48aa6434bd5a667caf02a5e3393a1b3664",
                proving_key_cid: "QmYCFMhu3quTe6PX18Pq2S8ZAGURRZzGXKDxz4Th38LykM",
                proving_key_sha256: "2083cba8cbeba5eb56756331fc01ce1849ebbec7bc64aaeb7a58a7417264f391",
                verification_key_cid: "QmeDfZrJd6NSmEDHrdwZ5cBu7zeKRAo6XWTd4kDsZC33Nv",
                verification_key_sha256: "71f00aab9752367a94373831c17e8227dd538dfb1bbc3226d5fa0359746a0f32",
            },
        ],
    }
}

/// Verified read-only local file paths handed to the `(deny file-write*)` worker
/// so 50–100 MB `.zkey` files never traverse base64 JSON IPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedCircuitFiles {
    pub circuit: String,
    pub ceremony_tier: CeremonyTier,
    pub wasm_path: PathBuf,
    pub wasm_sha256: String,
    pub proving_key_path: PathBuf,
    pub proving_key_sha256: String,
    pub verification_key_path: PathBuf,
    pub verification_key_sha256: String,
}

/// Host-managed `0o700` read-only ceremony cache: downloads missing artifacts strictly
/// through [`PrivacyPoolsBroker`] (`pp_artifact`), verifies exact SHA-256, writes
/// atomically with read-only permissions (`0o400`), and re-verifies SHA-256 on every load.
pub struct VerifiedArtifactCache {
    root_dir: PathBuf,
    gateway_base_urls: Vec<String>,
}

impl VerifiedArtifactCache {
    pub fn new(root_dir: PathBuf, gateway_base_urls: Vec<String>) -> Result<Self, Failure> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root_dir)
            .map_err(|_| Failure::internal("pp artifact cache mkdir"))?;
        fs::set_permissions(&root_dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| Failure::internal("pp artifact cache chmod"))?;
        Ok(Self {
            root_dir,
            gateway_base_urls,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Ensures `circuit` for `tier` is present in the read-only local cache,
    /// downloading any missing file through `broker` and verifying exact SHA-256
    /// on both cache hit and fresh download.
    pub async fn ensure_circuit(
        &self,
        tier: CeremonyTier,
        circuit: &str,
        op_id: &str,
        broker: &mut PrivacyPoolsBroker,
    ) -> Result<VerifiedCircuitFiles, Failure> {
        let pin = pinned_circuit_artifacts(tier)
            .iter()
            .find(|p| p.circuit == circuit)
            .copied()
            .ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "Requested Privacy Pools circuit is not in the pinned ceremony manifest.",
                    "pp artifact unknown_circuit",
                )
            })?;

        let circuit_dir = self.root_dir.join(tier.as_dir_name()).join(circuit);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&circuit_dir)
            .map_err(|_| Failure::internal("pp artifact circuit dir"))?;

        let wasm_path = self
            .ensure_single_file(
                &circuit_dir.join(format!("{circuit}.wasm")),
                pin.wasm_cid,
                pin.wasm_sha256,
                op_id,
                broker,
            )
            .await?;
        let proving_key_path = self
            .ensure_single_file(
                &circuit_dir.join(format!("{circuit}.zkey")),
                pin.proving_key_cid,
                pin.proving_key_sha256,
                op_id,
                broker,
            )
            .await?;
        let verification_key_path = self
            .ensure_single_file(
                &circuit_dir.join(format!("{circuit}.vkey.json")),
                pin.verification_key_cid,
                pin.verification_key_sha256,
                op_id,
                broker,
            )
            .await?;

        Ok(VerifiedCircuitFiles {
            circuit: circuit.to_owned(),
            ceremony_tier: tier,
            wasm_path,
            wasm_sha256: pin.wasm_sha256.to_owned(),
            proving_key_path,
            proving_key_sha256: pin.proving_key_sha256.to_owned(),
            verification_key_path,
            verification_key_sha256: pin.verification_key_sha256.to_owned(),
        })
    }

    async fn ensure_single_file(
        &self,
        dest: &Path,
        cid: &str,
        expected_sha256: &str,
        op_id: &str,
        broker: &mut PrivacyPoolsBroker,
    ) -> Result<PathBuf, Failure> {
        if dest.is_file() {
            let existing = fs::read(dest).map_err(|_| Failure::internal("pp cache read"))?;
            let actual = hex::encode(Sha256::digest(&existing));
            if actual.eq_ignore_ascii_case(expected_sha256) {
                return Ok(dest.to_path_buf());
            }
            // Tampered or corrupt cached artifact MUST fail closed (never silently trust).
            return Err(Failure::new(
                Code::Rejected,
                "Cached Privacy Pools circuit artifact failed SHA-256 verification.",
                "pp artifact cache_tampered",
            ));
        }

        // Register exact CID -> SHA-256 pin in broker policy before fetching.
        broker
            .policy_mut()
            .expected_artifact_sha256
            .insert(cid.to_owned(), expected_sha256.to_owned());

        let mut last_err = Failure::network("pp artifact download");
        for gw in &self.gateway_base_urls {
            let trimmed = gw.trim_end_matches('/');
            let url = format!("{trimmed}/{cid}");
            match broker.fetch_verified_artifact_bytes(op_id, &url).await {
                Ok((bytes, sha256_hex)) => {
                    if !sha256_hex.eq_ignore_ascii_case(expected_sha256) {
                        return Err(Failure::new(
                            Code::Rejected,
                            "Downloaded Privacy Pools artifact failed SHA-256 verification.",
                            "pp artifact sha256",
                        ));
                    }
                    let mut tmp = dest.as_os_str().to_os_string();
                    tmp.push(".tmp");
                    let tmp_path = PathBuf::from(tmp);
                    {
                        let mut f = OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .mode(0o600)
                            .open(&tmp_path)
                            .map_err(|_| Failure::internal("pp cache tmp open"))?;
                        f.write_all(&bytes)
                            .map_err(|_| Failure::internal("pp cache tmp write"))?;
                        f.sync_all()
                            .map_err(|_| Failure::internal("pp cache tmp sync"))?;
                    }
                    fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o400))
                        .map_err(|_| Failure::internal("pp cache readonly chmod"))?;
                    fs::rename(&tmp_path, dest)
                        .map_err(|_| Failure::internal("pp cache atomic rename"))?;
                    return Ok(dest.to_path_buf());
                }
                Err(err) => {
                    last_err = err;
                }
            }
        }
        Err(last_err)
    }
}

// MARK: - Sandboxed Node Worker Process Harness (macOS `sandbox-exec (deny network*)`)

/// Sandboxed Privacy Pools v2 worker subprocess speaking newline-delimited JSON IPC
/// over stdin/stdout with ZERO direct network privileges.
pub struct SandboxedPrivacyPoolsWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    next_cmd_id: u64,
    stderr_log: PathBuf,
}

impl SandboxedPrivacyPoolsWorker {
    /// Spawns `worker_script` using `node_bin` inside macOS `sandbox-exec` with
    /// `(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))`
    /// so no TCP, UDP, local DNS socket, or disk write can ever be performed by
    /// Node, `undici`, or any transitive npm package. Fails closed on non-macOS hosts.
    pub fn spawn(
        node_bin: &Path,
        worker_script: &Path,
        stderr_log: PathBuf,
    ) -> Result<Self, Failure> {
        if !cfg!(target_os = "macos") {
            return Err(Failure::new(
                Code::Rejected,
                "Privacy Pools worker requires an OS-level network/filesystem sandbox (macOS Seatbelt).",
                "pp worker sandbox_unsupported",
            ));
        }
        let stderr_file = std::fs::File::create(&stderr_log)
            .map_err(|_| Failure::internal("pp worker stderr log"))?;
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p")
            .arg(MACOS_WORKER_SEATBELT_PROFILE)
            .arg(node_bin)
            .arg(worker_script);
        // Strip proxy/secret/HOME env vars so worker has zero ambient network or home-dir config.
        cmd.env_clear();
        if let Ok(path) = std::env::var("PATH") {
            cmd.env("PATH", path);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file));

        let mut child = cmd
            .spawn()
            .map_err(|_| Failure::internal("pp worker spawn"))?;
        let stdin = child.stdin.take();
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| Failure::internal("pp worker stdout"))?,
        );
        Ok(Self {
            child,
            stdin,
            stdout: Some(stdout),
            next_cmd_id: 1,
            stderr_log,
        })
    }

    pub fn stderr_contents(&self) -> String {
        std::fs::read_to_string(&self.stderr_log).unwrap_or_default()
    }

    /// Sends one typed command to the sandboxed worker and services any `broker_http`
    /// IPC callbacks through `broker` until the command finishes.
    pub async fn call(
        &mut self,
        op: &str,
        params: Value,
        broker: &mut PrivacyPoolsBroker,
    ) -> Result<Value, Failure> {
        let cmd_id = self.next_cmd_id;
        self.next_cmd_id += 1;

        let req_line = json!({
            "type": "cmd",
            "id": cmd_id,
            "op": op,
            "params": params,
        });
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| Failure::internal("pp worker closed"))?;
        writeln!(stdin, "{req_line}").map_err(|_| Failure::internal("pp worker write"))?;
        stdin
            .flush()
            .map_err(|_| Failure::internal("pp worker flush"))?;

        loop {
            let mut stdout = self
                .stdout
                .take()
                .ok_or_else(|| Failure::internal("pp worker stdout closed"))?;
            let read_future = tokio::task::spawn_blocking(move || {
                let mut raw = Vec::new();
                let res = stdout
                    .by_ref()
                    .take((MAX_IPC_LINE_BYTES as u64) + 1)
                    .read_until(b'\n', &mut raw);
                (stdout, raw, res)
            });
            let (stdout, raw, read_res) =
                match tokio::time::timeout(WORKER_IPC_READ_TIMEOUT, read_future).await {
                    Ok(Ok(tuple)) => tuple,
                    Ok(Err(_)) => {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        return Err(Failure::internal("pp worker read join"));
                    }
                    Err(_) => {
                        drop(self.stdin.take());
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        return Err(Failure::new(
                            Code::Network,
                            "Privacy Pools worker timed out while waiting for an IPC response.",
                            "pp worker timeout",
                        ));
                    }
                };
            self.stdout = Some(stdout);
            let n = read_res.map_err(|_| Failure::internal("pp worker read"))?;
            if n == 0 {
                return Err(Failure::internal("pp worker exited unexpectedly"));
            }
            if raw.len() > MAX_IPC_LINE_BYTES {
                return Err(Failure::new(
                    Code::Rejected,
                    "Privacy Pools worker IPC line exceeded maximum allowed size.",
                    "pp ipc line_too_large",
                ));
            }
            let line = std::str::from_utf8(&raw)
                .map_err(|_| Failure::internal("pp worker invalid utf8"))?;
            let msg: Value = serde_json::from_str(line)
                .map_err(|_| Failure::internal("pp worker invalid json"))?;
            match msg["type"].as_str() {
                Some("broker_http") => {
                    let broker_id = msg["id"].as_u64().unwrap_or(0);
                    let req: BrokerHttpRequest = serde_json::from_value(msg.clone())
                        .map_err(|_| Failure::invalid_request("Bad broker_http IPC.", "pp ipc"))?;
                    let reply = match broker.execute(&req).await {
                        Ok(ok) => json!({
                            "type": "broker_http_reply",
                            "id": broker_id,
                            "ok": ok,
                        }),
                        Err(err) => json!({
                            "type": "broker_http_reply",
                            "id": broker_id,
                            "error": {
                                "code": format!("{:?}", err.code),
                                "message": err.message,
                                "place": err.place,
                            }
                        }),
                    };
                    let stdin = self
                        .stdin
                        .as_mut()
                        .ok_or_else(|| Failure::internal("pp worker closed"))?;
                    writeln!(stdin, "{reply}")
                        .map_err(|_| Failure::internal("pp worker broker reply write"))?;
                    stdin
                        .flush()
                        .map_err(|_| Failure::internal("pp worker broker reply flush"))?;
                }
                Some("reply") if msg["id"].as_u64() == Some(cmd_id) => {
                    if let Some(ok) = msg.get("ok") {
                        return Ok(ok.clone());
                    }
                    let message = msg["error"]["message"]
                        .as_str()
                        .unwrap_or("Privacy Pools worker error")
                        .to_owned();
                    return Err(Failure::new(Code::Rejected, message, "pp worker"));
                }
                _ => {}
            }
        }
    }

    pub fn shutdown(mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

impl Drop for SandboxedPrivacyPoolsWorker {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// MARK: - Minimal Base64 Codec (Zero Extra Crate Dependencies)

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_manifests_cover_sepolia_base_ethereum_with_explicit_yield_routes() {
        let manifests = frozen_chain_manifests();
        assert_eq!(manifests.len(), 3);

        let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();
        assert_eq!(sepolia.name, "sepolia");
        assert!(!sepolia.swaps_supported);
        assert!(sepolia.asset_routes.iter().any(|r| matches!(
            r,
            AssetRoute::DirectPoolAsset { symbol, vetting_fee_bps: 100, .. } if symbol == "USDC"
        )));

        let base = manifests.iter().find(|m| m.chain_id == 8_453).unwrap();
        assert_eq!(base.name, "base");
        assert!(base.asset_routes.iter().any(|r| matches!(
            r,
            AssetRoute::YieldShareWrapped {
                external_symbol,
                share_symbol,
                share_decimals: 18,
                external_decimals: 6,
                ..
            } if external_symbol == "USDC" && share_symbol == "ppUSDC"
        )));

        let eth = manifests.iter().find(|m| m.chain_id == 1).unwrap();
        assert_eq!(eth.pool_vault_impl, base.pool_vault_impl);
        assert_eq!(
            eth.deposit_verifier_codehash,
            base.deposit_verifier_codehash
        );
        assert_ne!(
            sepolia.deposit_verifier_codehash,
            base.deposit_verifier_codehash
        );
    }

    #[test]
    fn broker_policy_blocks_individual_asp_label_lookups_and_cross_role_hosts() {
        let mut policy = BrokerPolicy::new(Duration::from_secs(5));
        policy
            .allow_url(BrokerRole::PpAsp, "https://api-v2.0xbow.io")
            .unwrap();
        policy
            .allow_url(
                BrokerRole::PpRelayer,
                "https://relayer-v2-prod-149184580131.us-east1.run.app",
            )
            .unwrap();

        // Bulk ASP snapshot allowed.
        assert!(
            policy
                .validate(&BrokerHttpRequest {
                    role: BrokerRole::PpAsp,
                    op_id: "sync-001".to_owned(),
                    method: "GET".to_owned(),
                    url: "https://api-v2.0xbow.io/association-set/leaves?chainId=8453".to_owned(),
                    headers: BTreeMap::new(),
                    body_base64: None,
                })
                .is_ok()
        );

        // Individual note ASP lookup MUST fail closed!
        let err = policy
            .validate(&BrokerHttpRequest {
                role: BrokerRole::PpAsp,
                op_id: "sync-001".to_owned(),
                method: "GET".to_owned(),
                url: "https://api-v2.0xbow.io/labels/123456789/status".to_owned(),
                headers: BTreeMap::new(),
                body_base64: None,
            })
            .unwrap_err();
        assert_eq!(err.place, "pp asp bulk-only");

        // Cross-role host (relayer host called under pp_asp) MUST fail closed!
        let err = policy
            .validate(&BrokerHttpRequest {
                role: BrokerRole::PpAsp,
                op_id: "sync-001".to_owned(),
                method: "GET".to_owned(),
                url: "https://relayer-v2-prod-149184580131.us-east1.run.app/v1/details".to_owned(),
                headers: BTreeMap::new(),
                body_base64: None,
            })
            .unwrap_err();
        assert_eq!(err.place, "pp broker allowlist");

        // Plain HTTP on non-loopback MUST fail closed!
        let err = policy
            .validate(&BrokerHttpRequest {
                role: BrokerRole::PpAsp,
                op_id: "sync-001".to_owned(),
                method: "GET".to_owned(),
                url: "http://api-v2.0xbow.io/public-key".to_owned(),
                headers: BTreeMap::new(),
                body_base64: None,
            })
            .unwrap_err();
        assert_eq!(err.place, "pp broker scheme");

        // Embedded userinfo MUST fail closed!
        let err = policy
            .validate(&BrokerHttpRequest {
                role: BrokerRole::PpAsp,
                op_id: "sync-001".to_owned(),
                method: "GET".to_owned(),
                url: "https://user:pass@api-v2.0xbow.io/public-key".to_owned(),
                headers: BTreeMap::new(),
                body_base64: None,
            })
            .unwrap_err();
        assert_eq!(err.place, "pp broker userinfo");

        // Percent-encoded `/labels` bypasses, traversal, and non-bulk paths MUST fail closed!
        for bad_path in [
            "/%6cabels/123/status",
            "/%256cabels/123/status",
            "/association-set/../labels/123/status",
            "/unknown-endpoint",
        ] {
            let err = policy
                .validate(&BrokerHttpRequest {
                    role: BrokerRole::PpAsp,
                    op_id: "sync-001".to_owned(),
                    method: "GET".to_owned(),
                    url: format!("https://api-v2.0xbow.io{bad_path}"),
                    headers: BTreeMap::new(),
                    body_base64: None,
                })
                .unwrap_err();
            assert_eq!(err.place, "pp asp bulk-only", "failed for {bad_path}");
        }

        // Unpinned and suffix-confused artifact downloads MUST fail closed!
        policy
            .allow_url(BrokerRole::PpArtifact, "https://ipfs.example")
            .unwrap();
        policy.expected_artifact_sha256.insert(
            "good.wasm".to_owned(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        );
        assert!(
            policy
                .validate(&BrokerHttpRequest {
                    role: BrokerRole::PpArtifact,
                    op_id: "art-1".to_owned(),
                    method: "GET".to_owned(),
                    url: "https://ipfs.example/ipfs/good.wasm".to_owned(),
                    headers: BTreeMap::new(),
                    body_base64: None,
                })
                .is_ok()
        );
        for unpinned_url in [
            "https://ipfs.example/ipfs/unpinned.wasm",
            "https://ipfs.example/ipfs/evil-good.wasm",
        ] {
            let err = policy
                .validate(&BrokerHttpRequest {
                    role: BrokerRole::PpArtifact,
                    op_id: "art-2".to_owned(),
                    method: "GET".to_owned(),
                    url: unpinned_url.to_owned(),
                    headers: BTreeMap::new(),
                    body_base64: None,
                })
                .unwrap_err();
            assert_eq!(err.place, "artifact_unpinned", "failed for {unpinned_url}");
        }

        // Sensitive worker-supplied headers MUST be stripped.
        for hdr in [
            "Cookie",
            "Authorization",
            "X-Forwarded-For",
            "X-Real-IP",
            "Origin",
            "User-Agent",
            "Host",
            "Proxy-Authorization",
            "Referer",
        ] {
            assert!(is_stripped_worker_header(hdr), "{hdr} must be stripped");
        }
        assert!(!is_stripped_worker_header("Content-Type"));
    }

    #[test]
    fn base64_roundtrip_matches_arbitrary_binary_payloads() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"privacy-pools-v2-broker-bytes-\x00\xff\xfe",
        ] {
            let enc = base64_encode(sample);
            let dec = base64_decode(&enc).unwrap();
            assert_eq!(dec, sample);
        }
    }
}
