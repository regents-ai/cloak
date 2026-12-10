//! Privacy Pools v2 host-owned backend interface, upstream compatibility pins,
//! and zero-network sandboxed worker IPC transport broker (Phase 0–1).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use alloy::transports::http::reqwest::{Method, Url};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    http,
    protocol::{Code, Failure},
    state::csw2,
};

// MARK: - Frozen Upstream Compatibility Pins (Verified 2026-12-06)

pub const PINNED_SDK_PACKAGE: &str = "@0xbow/privacy-pools-v2-sdk";
pub const PINNED_SDK_VERSION: &str = "1.1.0";
pub const PINNED_SDK_INTEGRITY: &str = "sha512-m3cgzdTVF17Lx+cxPTIterqsI+ptT125c5Ate8fTOLSzFQYyUepVZ5wWZR4dmMCsItp9Te6E4SzaDzm0XUfcNA==";
pub const PINNED_SDK_TARBALL_SHA256: &str =
    "eaac81534cbb89e91bace0f08f0e5944648773d009f6a22c8c74372cc9b3a9f2";
pub const PINNED_SDK_GIT_HEAD: &str = "b0b9917d1484dc77ae31f2b51dc12407cd64696f";
/// Upstream `@0xbow/privacy-pools-v2-sdk@1.1.0` EIP-712 salt wire constant.
/// Do NOT rename without verifying `@privacy-pools-v2/sdk@1.2.0` compatibility — changing this alters derived keys.
pub const PINNED_APP_IDENTIFIER: &str = "TODO-privacy-pools-v2";
pub const PINNED_ROOT_DERIVATION_INFO: &str = "Standardized-Secret-Derivation-v1-Root";
pub const PINNED_APP_DERIVATION_INFO: &str = "Standardized-Secret-Derivation-v1-App";
pub const PINNED_CIRCUIT_COUNT: usize = 27;

pub const PROD_DEPOSIT_VERIFIER_CODEHASH: &str =
    "0x4553d31b9e821dd56a5f09a658d79197d88965822e20ec22cb7f29df62af382f";
pub const PROD_RAGEQUIT_VERIFIER_CODEHASH: &str =
    "0x62104936399e7ede06eeb56294c555105eb4e8c81ef60f94570005821052d89b";
pub const SEPOLIA_DEPOSIT_VERIFIER_CODEHASH: &str =
    "0xe658d2e96dcf785acf351f888dab179628e9afb6c33a949de580753e30e8ed77";
pub const SEPOLIA_RAGEQUIT_VERIFIER_CODEHASH: &str =
    "0xabf1d6b0b71704ded1ae8e2fd9784c744e7a0f561a70a76a99e075b84afd4a4a";

const NATIVE_ETH_SENTINEL: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AssetRoute {
    DirectPoolAsset {
        symbol: String,
        pool_asset_address: String,
        decimals: u8,
        vetting_fee_bps: u32,
        min_amount_raw: String,
    },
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

fn direct_route(
    symbol: &str,
    addr: &str,
    decimals: u8,
    vetting_fee_bps: u32,
    min_amount_raw: &str,
) -> AssetRoute {
    AssetRoute::DirectPoolAsset {
        symbol: symbol.to_owned(),
        pool_asset_address: addr.to_owned(),
        decimals,
        vetting_fee_bps,
        min_amount_raw: min_amount_raw.to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn yield_route(
    ext_sym: &str,
    ext_addr: &str,
    ext_dec: u8,
    share_sym: &str,
    share_addr: &str,
    router: &str,
    zap: &str,
    native_mode: bool,
    min_share_raw: &str,
) -> AssetRoute {
    AssetRoute::YieldShareWrapped {
        external_symbol: ext_sym.to_owned(),
        external_token_address: ext_addr.to_owned(),
        external_decimals: ext_dec,
        share_symbol: share_sym.to_owned(),
        share_token_address: share_addr.to_owned(),
        share_decimals: 18,
        pp_router_address: router.to_owned(),
        zap_address: zap.to_owned(),
        native_mode,
        min_share_amount_raw: min_share_raw.to_owned(),
    }
}

fn prod_manifest(
    chain_id: u64,
    name: &'static str,
    from_block: u64,
    deposit_verifier: &'static str,
    ragequit_verifier: &'static str,
    asset_routes: Vec<AssetRoute>,
) -> PrivacyPoolsChainManifest {
    PrivacyPoolsChainManifest {
        chain_id,
        name,
        from_block,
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
        deposit_verifier,
        deposit_verifier_codehash: PROD_DEPOSIT_VERIFIER_CODEHASH,
        ragequit_verifier,
        ragequit_verifier_codehash: PROD_RAGEQUIT_VERIFIER_CODEHASH,
        asp_base_url: "https://api-v2.0xbow.io",
        asp_x25519_public_key: "0x3f651e2321b9b78c3690064b025b610942cbf755e28d44726378cf853cfd8f34",
        relayer_base_url: "https://relayer-v2-prod-149184580131.us-east1.run.app",
        relayer_signer_eoa: "0x9e2f1B234953F46c6091636290E9035618EA3C07",
        swaps_supported: true,
        asset_routes,
    }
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
                direct_route("ETH", NATIVE_ETH_SENTINEL, 18, 0, "1"),
                direct_route("USDC", "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", 6, 100, "1"),
                direct_route("USDT", "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0", 6, 0, "1"),
            ],
        },
        prod_manifest(
            8_453,
            "base",
            52_818_508,
            "0x2b77560931C0E502e07a1Ed6deEa6595C49b78d4",
            "0x14C1D6213a3EEa5898802Bb0427951e83Ca91BF9",
            vec![
                direct_route("ETH", NATIVE_ETH_SENTINEL, 18, 0, "4000000000000000"),
                yield_route(
                    "USDC", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", 6,
                    "ppUSDC", "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094",
                    "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e",
                    "0x34F9F5c4788a60eae7A8901d83E0bbe56Ab43251",
                    false, "10000000000000000000",
                ),
                yield_route(
                    "ETH", "0x4200000000000000000000000000000000000006", 18,
                    "ppETH", "0x319aBEE703b5f6c3dB9c2f126475ef49B20Fdd49",
                    "0xc0FBB5D5936a6f089C1B30Ff0Fd0BEAd27b9F766",
                    "0x6C17bE9c864254CA4b2d36223f31AdE94B4d64c2",
                    true, "4000000000000000",
                ),
            ],
        ),
        prod_manifest(
            1,
            "ethereum",
            25_893_288,
            "0xEe96Ca04d2Ab2eC9A8803eb78F39b2875dFF6fdf",
            "0x5a06582115953E2cAbeD8e6A0EeAE35BA430118f",
            vec![
                direct_route("ETH", NATIVE_ETH_SENTINEL, 18, 0, "4000000000000000"),
                yield_route(
                    "USDC", "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", 6,
                    "ppUSDC", "0xC246aFb23482fF9596E9cee5f1f678eFe0EB1ad6",
                    "0xe76E793d776c1e207aD7a7fa7C57d27420d85110",
                    "0x9Ea986BcDF6784D85B518b15bEEE1E65b585817B",
                    false, "10000000000000000000",
                ),
                yield_route(
                    "USDT", "0xdAC17F958D2ee523a2206206994597C13D831ec7", 6,
                    "ppUSDT", "0xA4cF419558Ef36CC6FfB666195684dC963910426",
                    "0x13a0b86bac3e0C29bd64fED7BCD2EE84f371f41C",
                    "0xDC3D922df81FC7B7f58229431ED91acB0482f3A5",
                    false, "10000000000000000000",
                ),
                yield_route(
                    "ETH", "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", 18,
                    "ppETH", "0x66051920D25af4E3596A8a46309F4D045F9D83B7",
                    "0x77613D670BB9fD48A9898D0eac8ebf21B566F960",
                    "0x33c1eEf370bBb447414156CFc4fDABD434776EAf",
                    true, "4000000000000000",
                ),
            ],
        ),
    ]
}

// MARK: - Narrow Host-Owned 6-Operation PrivacyPoolsBackend Interface

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustodyAuthorizationModel {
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
            Self::PpRpc => "pp_rpc",
            Self::PpAsp => "pp_asp",
            Self::PpRelayer => "pp_relayer",
            Self::PpArtifact => "pp_artifact",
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

#[derive(Clone, Debug)]
pub struct BrokerPolicy {
    pub allowed_authorities: BTreeMap<BrokerRole, BTreeSet<String>>,
    pub allow_loopback_http_for_tests: bool,
    pub timeout: Duration,
    pub expected_artifact_sha256: BTreeMap<String, String>,
}

const MAX_STANDARD_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARTIFACT_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
const MAX_IPC_LINE_BYTES: usize = 32 * 1024 * 1024;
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
        self.allowed_authorities
            .entry(role)
            .or_default()
            .insert(normalized_authority(&parsed)?);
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
            Failure::invalid_request("Malformed URL in Privacy Pools worker request.", "pp broker")
        })?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Failure::rejected(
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
                return Err(Failure::rejected(
                    "Privacy Pools broker requires HTTPS for all remote endpoints.",
                    "pp broker scheme",
                ));
            }
        }

        let authority = normalized_authority(&url)?;
        if !self
            .allowed_authorities
            .get(&req.role)
            .is_some_and(|set| set.contains(&authority))
        {
            return Err(Failure::rejected(
                "Requested host is not allowlisted for this Privacy Pools service role.",
                "pp broker allowlist",
            ));
        }

        if req.role == BrokerRole::PpAsp {
            let Some(normalized_path) = normalize_asp_path(url.path()) else {
                return Err(Failure::rejected(
                    "Malformed or over-encoded ASP path blocked by bulk-only firewall.",
                    "pp asp bulk-only",
                ));
            };
            if normalized_path.contains("/labels")
                || !is_allowed_bulk_asp_path(&normalized_path, self.allow_loopback_http_for_tests)
            {
                return Err(Failure::rejected(
                    "Non-bulk or individual note ASP lookups are blocked to prevent deposit-to-caller linkage; use bulk association-set sync.",
                    "pp asp bulk-only",
                ));
            }
        }

        if req.role == BrokerRole::PpArtifact
            && !artifact_path_segment(&url)
                .is_some_and(|seg| self.expected_artifact_sha256.contains_key(seg))
        {
            return Err(Failure::rejected(
                "Unpinned Privacy Pools circuit artifact download blocked; pin an exact SHA-256 first.",
                "artifact_unpinned",
            ));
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
            out.push((hex_nibble(bytes[i + 1])? << 4) | hex_nibble(bytes[i + 2])?);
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
    if current.contains(['%', '\\', '\0']) || current.split('/').any(|s| matches!(s, ".." | ".")) {
        return None;
    }
    Some(current.to_ascii_lowercase())
}

fn is_allowed_bulk_asp_path(path: &str, allow_loopback_http_for_tests: bool) -> bool {
    if path.starts_with("/association-set/")
        || matches!(
            path,
            "/public-key"
                | "/global/public/entrypoints"
                | "/public/note-events"
                | "/state-tree/leaves"
                | "/keystore-tree/leaves"
        )
        || path.starts_with("/public/event-snapshot/")
        || path.starts_with("/public/note-events/")
        || (allow_loopback_http_for_tests && path.starts_with("/asp/"))
    {
        return true;
    }
    if let Some(rest) = path.strip_prefix('/')
        && let Some((chain_seg, tail)) = rest.split_once('/')
        && !chain_seg.is_empty()
        && chain_seg.bytes().all(|b| b.is_ascii_digit())
    {
        return matches!(
            tail,
            "public/event-snapshot/payload"
                | "public/note-events"
                | "public/ppusdc-rate-history"
                | "public/yield-deposits"
        ) || tail.starts_with("public/event-snapshot/")
            || tail.starts_with("public/note-events/");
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

fn looks_like_edge_tor_block(status: u16, content_type: &str, body: &[u8]) -> bool {
    if !matches!(status, 403 | 429 | 503) {
        return false;
    }
    if content_type.contains("text/html") {
        return true;
    }
    let prefix = std::str::from_utf8(&body[..body.len().min(64)]).unwrap_or("").trim_start();
    prefix.len() >= 5 && (prefix[..5].eq_ignore_ascii_case("<html") || (prefix.len() >= 14 && prefix[..14].eq_ignore_ascii_case("<!doctype html")))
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

    fn record_trace(
        &mut self,
        req: &BrokerHttpRequest,
        scope_tag: String,
        host: String,
        path: String,
        outcome: impl Into<String>,
    ) {
        self.trace.push(BrokerTraceEntry {
            role: req.role,
            op_id: req.op_id.clone(),
            scope_tag,
            host,
            path,
            outcome: outcome.into(),
        });
    }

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
                    .map(|u| (u.host_str().unwrap_or("<invalid>").to_owned(), u.path().to_owned()))
                    .unwrap_or_else(|_| ("<invalid>".to_owned(), "<invalid>".to_owned()));
                self.record_trace(req, scope_tag, host, path, format!("blocked:{}", err.place));
                return Err(err);
            }
        };

        let host = url.host_str().unwrap_or("").to_owned();
        let path = url.path().to_owned();
        let method = match req.method.to_ascii_uppercase().as_str() {
            "GET" => Method::GET,
            "POST" => Method::POST,
            _ => {
                self.record_trace(req, scope_tag, host, path, "blocked:method");
                return Err(Failure::invalid_request(
                    "Privacy Pools broker only allows GET and POST.",
                    "pp broker method",
                ));
            }
        };

        if !self.policy.allow_loopback_http_for_tests {
            let proxy_present = std::env::var("HTTPS_PROXY").is_ok_and(|v| !v.trim().is_empty());
            if !proxy_present {
                self.record_trace(req, scope_tag, host, path, "blocked:pp broker proxy_required");
                return Err(Failure::rejected(
                    "Privacy Pools broker requires HTTPS_PROXY to be configured (fail-closed).",
                    "pp broker proxy_required",
                ));
            }
            if let Ok(bypass) = std::env::var("CLOAK_WALLET_NO_PROXY") {
                let target_host_lower = host.to_ascii_lowercase();
                let invalid_bypass = bypass
                    .split(',')
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .any(|entry| {
                        let eh = entry.split(':').next().unwrap_or(entry);
                        !is_loopback_host(eh) || eh.eq_ignore_ascii_case(&target_host_lower)
                    });
                if invalid_bypass {
                    self.record_trace(req, scope_tag, host, path, "blocked:pp broker no_proxy_bypass");
                    return Err(Failure::rejected(
                        "Privacy Pools broker refuses CLOAK_WALLET_NO_PROXY bypass.",
                        "pp broker no_proxy_bypass",
                    ));
                }
            }
        }

        let decoded_body = match &req.body_base64 {
            Some(b64) => Some(base64_decode(b64).ok_or_else(|| {
                Failure::invalid_request("Invalid base64 request body.", "pp broker body")
            })?),
            None => None,
        };
        let max_response_bytes = match req.role {
            BrokerRole::PpArtifact => MAX_ARTIFACT_RESPONSE_BYTES,
            _ => MAX_STANDARD_RESPONSE_BYTES,
        };
        let max_attempts: usize = if !self.policy.allow_loopback_http_for_tests && http::has_active_proxy() { 8 } else { 1 };
        let mut status = 0u16;
        let mut bytes = Vec::new();
        let mut used_scope = scope_tag.clone();

        for attempt in 0..max_attempts {
            used_scope = if attempt == 0 { scope_tag.clone() } else { format!("{scope_tag}-r{attempt}") };
            let client = http::build_client(&used_scope, self.policy.timeout)?;
            let mut builder = client.request(method.clone(), url.clone());
            for (k, v) in &req.headers {
                if !is_stripped_worker_header(k) {
                    builder = builder.header(k.as_str(), v.as_str());
                }
            }
            if let Some(body) = &decoded_body {
                builder = builder.body(body.clone());
            }

            let Ok(mut resp) = builder.send().await else {
                if method == Method::GET && attempt < 2 && attempt + 1 < max_attempts {
                    self.record_trace(req, used_scope.clone(), host.clone(), path.clone(), "retry:tor_circuit_network");
                    continue;
                }
                self.record_trace(req, used_scope, host, path, "failed:network");
                return Err(Failure::network("pp broker send"));
            };

            status = resp.status().as_u16();
            if (300..400).contains(&status) {
                self.record_trace(req, used_scope, host, path, format!("blocked:redirect_{status}"));
                return Err(Failure::rejected(
                    "Privacy Pools broker refuses HTTP redirects to prevent host-allowlist or Tor scope escape.",
                    "pp broker redirect",
                ));
            }
            if resp.content_length().is_some_and(|len| len > max_response_bytes as u64) {
                self.record_trace(req, used_scope, host, path, "blocked:response_too_large");
                return Err(Failure::rejected(
                    "Privacy Pools broker response exceeded maximum allowed size.",
                    "response_too_large",
                ));
            }

            let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
            bytes.clear();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|_| Failure::network("pp broker read"))?
            {
                if bytes.len().saturating_add(chunk.len()) > max_response_bytes {
                    self.record_trace(req, used_scope, host, path, "blocked:response_too_large");
                    return Err(Failure::rejected(
                        "Privacy Pools broker response exceeded maximum allowed size.",
                        "response_too_large",
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }

            if attempt + 1 < max_attempts && looks_like_edge_tor_block(status, &content_type, &bytes) {
                self.record_trace(req, used_scope.clone(), host.clone(), path.clone(), format!("retry:tor_exit_block_{status}"));
                continue;
            }
            break;
        }
        let scope_tag = used_scope;
        let sha256_hex = hex::encode(Sha256::digest(&bytes));

        if req.role == BrokerRole::PpArtifact {
            let Some(expected_sha) = artifact_path_segment(&url)
                .and_then(|seg| self.policy.expected_artifact_sha256.get(seg))
            else {
                self.record_trace(req, scope_tag, host, path, "blocked:artifact_unpinned");
                return Err(Failure::rejected(
                    "Unpinned Privacy Pools circuit artifact download blocked; pin an exact SHA-256 first.",
                    "artifact_unpinned",
                ));
            };
            if !sha256_hex.eq_ignore_ascii_case(expected_sha) {
                self.record_trace(req, scope_tag, host, path, "blocked:artifact_sha256_mismatch");
                return Err(Failure::rejected(
                    "Downloaded Privacy Pools circuit artifact failed SHA-256 verification.",
                    "pp artifact sha256",
                ));
            }
        }

        if status >= 400 {
            self.record_trace(req, scope_tag, host, path, format!("failed:http_{status}"));
            return Err(Failure::network("pp broker http status"));
        }

        self.record_trace(req, scope_tag, host, path, format!("ok:http_{status}"));
        Ok((status, bytes, sha256_hex))
    }
}

// MARK: - Per-Chain Ceremony Manifests & Read-Only Verified Local Artifact Cache

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CeremonyTier {
    SepoliaStaging,
    Production,
}

impl CeremonyTier {
    pub fn as_dir_name(self) -> &'static str {
        match self {
            Self::SepoliaStaging => "sepolia-staging-1.0.0",
            Self::Production => "production-1.1.0",
        }
    }

    pub fn for_chain_id(chain_id: u64) -> Result<Self, Failure> {
        match chain_id {
            11_155_111 => Ok(Self::SepoliaStaging),
            1 | 8_453 => Ok(Self::Production),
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

const fn cpin(
    circuit: &'static str,
    wasm_cid: &'static str,
    wasm_sha256: &'static str,
    proving_key_cid: &'static str,
    proving_key_sha256: &'static str,
    verification_key_cid: &'static str,
    verification_key_sha256: &'static str,
) -> CircuitArtifactPin {
    CircuitArtifactPin {
        circuit,
        wasm_cid,
        wasm_sha256,
        proving_key_cid,
        proving_key_sha256,
        verification_key_cid,
        verification_key_sha256,
    }
}

const SEPOLIA_CIRCUIT_PINS: &[CircuitArtifactPin] = &[
    cpin("deposit", "QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD", "833e7b3c44a900a95496009a36284e11f57ba0385fab6b63f92075750817550a", "QmapgvDJc2ZSA3FLi9YwA7vd7QNThD2LKa17Zyn4pnDQ6S", "0e64b6d15ea540b3ab04d5596ab45d1ed6df0872e0261a850039372104837b30", "QmPiRu7icgKrxer7DRHwiWHwpyT2UxCfm475FSA5z8APuM", "cc0c1647983f2ca75b192e5c671b9b2932fd690709922bf32443a4053cd0912a"),
    cpin("ragequit", "QmfJSLSutPLJgRbtmothHAn3jFpKmXUwFnAdjecCEmJFQz", "95108046f922d9cb08a1d4e42c88708af03233551a5e13a7118d7a6eff5d31c4", "Qmeqe43QyQcASay6pkAw66N3ceSWNipVYShbd2hLvHxfZD", "3b0d2c3fdf26363be409dc4f01f5beb1c3cbc3b07a0c1ddb9e825e22e46d9bf4", "QmP46yuoVXH2KyqMBkkCviTzDqUELiRmAPJDic6P4oUeEn", "d285bf7a8f2e38d206c5513771d80816969c75b87558df194c1804ed1ec484d7"),
    cpin("transact_1x1", "QmYLFBpsJzeKXDfxcKdwz4rrhZTDoWiYyHNkDyreFrFrau", "bd13ab4130320f095cdee83b42e27877fc6c17f18be3fbdfc55436d33689d262", "QmTwJqccgYF7bVvVDVHFGnB96tXQLyhRLohaFm3drKs1hr", "ba00dc63d1ef0b09a49dbf9348430362ef18dca5309ad5b6f06a896349c4c80a", "QmfN4QBhkz5NAoo9yd4L8gKjNkap2R4LSKE6yVNS26m4Rh", "e429d3e895de5cc9d2839a3fd8303fadd30be3759bac06ce7fb063ceda198308"),
    cpin("transact_1x2", "QmYmzdZR25VGfXnfsKY3tjm4ymjbCt67pgnhdqDBDwvxPR", "71ffcdc53e5808c89ebf735ef45d0ffabfce9e6f640d565adc4f02e36ad1a72e", "QmUrciJbUu12kwTPxJEwPHmBT9pgeLkxeG1y4agCuMpFFu", "f107598438dee56e053d76724500a58f91457fec14df0f4ee057042a1025bf07", "QmRyrzFTq7gGcTcBtAnvA6WLBpX1Csi6SZSSJDgDQLjXFi", "3bb6f18aa4fec0961151fdc21a74ad9ca7326356cd4a4151b3e808dc12e30ad4"),
    cpin("transact_2x2", "QmZCCa4bMxB4XesiRQ8Nnxz3PHCdqR9wB14NYz1aaoGmGt", "578a1241233edffba81ca58c2fd0af48aa6434bd5a667caf02a5e3393a1b3664", "QmYu1XoUzMAjH4JdUiXdSiRTfgpEDVRceHohhLGigMK8b4", "f7c133fd906dae36c88e1052777f03747288c9d4bec2023bf5cd37d315f83355", "QmTTH1rkq5TVa4z1KQVL3RqvDJhF7xcbbYHARKrCHidGE3", "73bc886a46bf4b27e84955960964bc6b622c751504baeb49825de4f6eda8b0ca"),
];

const PROD_CIRCUIT_PINS: &[CircuitArtifactPin] = &[
    cpin("deposit", "QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD", "833e7b3c44a900a95496009a36284e11f57ba0385fab6b63f92075750817550a", "QmRmMxXerqWixoVcsGzW8ighGLWv65ZMHVeuwYFURaHT78", "e6fb5283c7b7511b0422a773d9f054925969e47e8ddf55a6b38b590c951a73a4", "QmexBLo5WKqq7KZAkGKHwjpFANYU74GBniPcjtShuc2nAp", "923f71ca381d6f8ee07c18807f738c4b2617494388efc4b1f914c3253f01da86"),
    cpin("ragequit", "QmfJSLSutPLJgRbtmothHAn3jFpKmXUwFnAdjecCEmJFQz", "95108046f922d9cb08a1d4e42c88708af03233551a5e13a7118d7a6eff5d31c4", "QmS2Xus45NU3opv29DphTkNzEavqQpVjtTNJxcXXm41zyW", "044abe871b1b79fecb6b4ca6128d08a142d7ce8665f439032953bae92f6ab076", "QmYVyUcHm4YDKNPF8Lxa3JXvaFup9ktqdLRPvCqUmtEmaP", "ea987f112952f0eda4acd5cfe76ea6a3e8114467b1159207b1aedd8b1c631913"),
    cpin("transact_1x1", "QmYLFBpsJzeKXDfxcKdwz4rrhZTDoWiYyHNkDyreFrFrau", "bd13ab4130320f095cdee83b42e27877fc6c17f18be3fbdfc55436d33689d262", "QmVhz51m6PnfCAo4mi9ufbh9Vp9hx8UZhjbQ8eDrxVg5m4", "e92ad88f417c034f073580658839b64fdd1ad3c89a86a9faa926728f80351121", "QmR8E16n7fcfuGoi7JKdiX1kg2GB65Dy4fgwkybqFJJ7QV", "6541ab63bd3859452637989aabfc62949b94952bcdc9dd70ef1d38a4e838c155"),
    cpin("transact_1x2", "QmYmzdZR25VGfXnfsKY3tjm4ymjbCt67pgnhdqDBDwvxPR", "71ffcdc53e5808c89ebf735ef45d0ffabfce9e6f640d565adc4f02e36ad1a72e", "QmTQbU7YjFsTm1CjJdWDnYWAbJM7iTAoXf8t1Fc7nMxfyz", "996b738388d50b8e85fa1c84b0733ac70ad3c2f320e226037d91ad8c8bf1335f", "QmTKP8kLbyM1go6AWZpsdJRpVry9mKKYcqG4c7XMG6DvzV", "9d272d508ac04695a99cd89fa93e5fcc979fb8ad9a8db919ea28afd3de7e277e"),
    cpin("transact_2x2", "QmZCCa4bMxB4XesiRQ8Nnxz3PHCdqR9wB14NYz1aaoGmGt", "578a1241233edffba81ca58c2fd0af48aa6434bd5a667caf02a5e3393a1b3664", "QmYCFMhu3quTe6PX18Pq2S8ZAGURRZzGXKDxz4Th38LykM", "2083cba8cbeba5eb56756331fc01ce1849ebbec7bc64aaeb7a58a7417264f391", "QmeDfZrJd6NSmEDHrdwZ5cBu7zeKRAo6XWTd4kDsZC33Nv", "71f00aab9752367a94373831c17e8227dd538dfb1bbc3226d5fa0359746a0f32"),
];

pub fn pinned_circuit_artifacts(tier: CeremonyTier) -> &'static [CircuitArtifactPin] {
    match tier {
        CeremonyTier::SepoliaStaging => SEPOLIA_CIRCUIT_PINS,
        CeremonyTier::Production => PROD_CIRCUIT_PINS,
    }
}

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

pub struct VerifiedArtifactCache {
    root_dir: PathBuf,
    gateway_base_urls: Vec<String>,
}

impl VerifiedArtifactCache {
    pub fn new(root_dir: PathBuf, gateway_base_urls: Vec<String>) -> Result<Self, Failure> {
        csw2::prepare_owner_dir(&root_dir, "pp artifact cache")?;
        Ok(Self {
            root_dir,
            gateway_base_urls,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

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
                Failure::rejected(
                    "Requested Privacy Pools circuit is not in the pinned ceremony manifest.",
                    "pp artifact unknown_circuit",
                )
            })?;

        let circuit_dir = self.root_dir.join(tier.as_dir_name()).join(circuit);
        csw2::prepare_owner_dir(&circuit_dir, "pp artifact circuit dir")?;

        let wasm_path = self
            .ensure_single_file(&circuit_dir.join(format!("{circuit}.wasm")), pin.wasm_cid, pin.wasm_sha256, op_id, broker)
            .await?;
        let proving_key_path = self
            .ensure_single_file(&circuit_dir.join(format!("{circuit}.zkey")), pin.proving_key_cid, pin.proving_key_sha256, op_id, broker)
            .await?;
        let verification_key_path = self
            .ensure_single_file(&circuit_dir.join(format!("{circuit}.vkey.json")), pin.verification_key_cid, pin.verification_key_sha256, op_id, broker)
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
            let existing = fs::read(dest).ok();
            if existing
                .as_deref()
                .is_some_and(|b| hex::encode(Sha256::digest(b)).eq_ignore_ascii_case(expected_sha256))
            {
                return Ok(dest.to_path_buf());
            }
            #[cfg(unix)]
            let _ = fs::set_permissions(dest, fs::Permissions::from_mode(0o600));
            let _ = fs::remove_file(dest);
            if self.gateway_base_urls.is_empty() {
                return Err(Failure::rejected(
                    "Cached Privacy Pools circuit artifact failed SHA-256 verification.",
                    "pp artifact cache_tampered",
                ));
            }
        }

        broker
            .policy_mut()
            .expected_artifact_sha256
            .insert(cid.to_owned(), expected_sha256.to_owned());

        let mut last_err = Failure::network("pp artifact download");
        for gw in &self.gateway_base_urls {
            let url = format!("{}/{cid}", gw.trim_end_matches('/'));
            match broker.fetch_verified_artifact_bytes(op_id, &url).await {
                Ok((bytes, sha256_hex)) => {
                    if !sha256_hex.eq_ignore_ascii_case(expected_sha256) {
                        return Err(Failure::rejected(
                            "Downloaded Privacy Pools artifact failed SHA-256 verification.",
                            "pp artifact sha256",
                        ));
                    }
                    let mut tmp = dest.as_os_str().to_os_string();
                    tmp.push(".tmp");
                    let tmp_path = PathBuf::from(tmp);
                    if tmp_path.exists() {
                        #[cfg(unix)]
                        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
                        let _ = fs::remove_file(&tmp_path);
                    }
                    {
                        let mut opts = OpenOptions::new();
                        opts.write(true).create(true).truncate(true);
                        #[cfg(unix)]
                        opts.mode(0o600);
                        let mut f = opts
                            .open(&tmp_path)
                            .map_err(|_| Failure::internal("pp cache tmp open"))?;
                        f.write_all(&bytes).map_err(|_| Failure::internal("pp cache tmp write"))?;
                        f.sync_all().map_err(|_| Failure::internal("pp cache tmp sync"))?;
                    }
                    fs::rename(&tmp_path, dest)
                        .map_err(|_| Failure::internal("pp cache atomic rename"))?;
                    #[cfg(unix)]
                    fs::set_permissions(dest, fs::Permissions::from_mode(0o400))
                        .map_err(|_| Failure::internal("pp cache readonly chmod"))?;
                    return Ok(dest.to_path_buf());
                }
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }
}

// MARK: - Sandboxed Node Worker Process Harness (macOS `sandbox-exec (deny network*)`)

pub struct SandboxedPrivacyPoolsWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    next_cmd_id: u64,
    stderr_log: PathBuf,
}

impl SandboxedPrivacyPoolsWorker {
    pub fn spawn(
        node_bin: &Path,
        worker_script: &Path,
        stderr_log: PathBuf,
    ) -> Result<Self, Failure> {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.arg("-p")
                .arg(MACOS_WORKER_SEATBELT_PROFILE)
                .arg(node_bin)
                .arg(worker_script);
            c
        };
        #[cfg(target_os = "linux")]
        let mut cmd = {
            let bwrap = Path::new("/usr/bin/bwrap");
            let bwrap_bin = if bwrap.is_file() {
                bwrap.to_path_buf()
            } else {
                std::env::var_os("PATH")
                    .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join("bwrap")).find(|p| p.is_file()))
                    .ok_or_else(|| Failure::rejected(
                        "Privacy Pools v2 worker requires bubblewrap (bwrap) with user namespaces for zero-network isolation.",
                        "pp worker bwrap_missing",
                    ))?
            };
            let mut c = Command::new(bwrap_bin);
            c.args(["--unshare-net", "--die-with-parent", "--new-session", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"])
                .arg(node_bin)
                .arg(worker_script);
            c
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (node_bin, worker_script, stderr_log);
            return Err(Failure::rejected(
                "Privacy Pools v2 local worker sandboxing on Windows requires AppContainer isolation (pending); RAILGUN Kohaku, Private Swaps, Fund Private AI, and Pool Explorer remain available.",
                "pp worker sandbox_unsupported",
            ));
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let stderr_file =
                fs::File::create(&stderr_log).map_err(|_| Failure::internal("pp worker stderr log"))?;
            cmd.env_clear();
            if let Ok(path) = std::env::var("PATH") {
                cmd.env("PATH", path);
            }
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(stderr_file));

            let mut child = cmd.spawn().map_err(|_| Failure::internal("pp worker spawn"))?;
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
    }

    pub fn stderr_contents(&self) -> String {
        fs::read_to_string(&self.stderr_log).unwrap_or_default()
    }

    pub fn child_id(&self) -> u32 {
        self.child.id()
    }

    fn write_json_line(&mut self, value: &Value, place: &'static str) -> Result<(), Failure> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| Failure::internal("pp worker closed"))?;
        writeln!(stdin, "{value}").map_err(|_| Failure::internal(place))?;
        stdin.flush().map_err(|_| Failure::internal(place))
    }

    pub async fn call(
        &mut self,
        op: &str,
        params: Value,
        broker: &mut PrivacyPoolsBroker,
    ) -> Result<Value, Failure> {
        let cmd_id = self.next_cmd_id;
        self.next_cmd_id += 1;
        self.write_json_line(
            &json!({ "type": "cmd", "id": cmd_id, "op": op, "params": params }),
            "pp worker write",
        )?;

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
            if read_res.map_err(|_| Failure::internal("pp worker read"))? == 0 {
                return Err(Failure::internal("pp worker exited unexpectedly"));
            }
            if raw.len() > MAX_IPC_LINE_BYTES {
                return Err(Failure::rejected(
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
                        Ok(ok) => json!({ "type": "broker_http_reply", "id": broker_id, "ok": ok }),
                        Err(err) => json!({
                            "type": "broker_http_reply",
                            "id": broker_id,
                            "error": { "code": format!("{:?}", err.code), "message": err.message, "place": err.place }
                        }),
                    };
                    self.write_json_line(&reply, "pp worker broker reply")?;
                }
                Some("reply") if msg["id"].as_u64() == Some(cmd_id) => {
                    if let Some(ok) = msg.get("ok") {
                        return Ok(ok.clone());
                    }
                    let message = msg["error"]["message"]
                        .as_str()
                        .unwrap_or("Privacy Pools worker error")
                        .to_owned();
                    return Err(Failure::rejected(message, "pp worker"));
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

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let (b0, b1, b2) = (chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0));
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(b2 & 0x3f) as usize] as char } else { '=' });
    }
    out
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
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
        let (a, b) = (val(chunk[0])?, val(chunk[1])?);
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                out.push(((c & 0x03) << 6) | val(chunk[3])?);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(role: BrokerRole, op_id: &str, url: impl Into<String>) -> BrokerHttpRequest {
        BrokerHttpRequest {
            role,
            op_id: op_id.to_owned(),
            method: "GET".to_owned(),
            url: url.into(),
            headers: BTreeMap::new(),
            body_base64: None,
        }
    }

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
            AssetRoute::YieldShareWrapped { external_symbol, share_symbol, share_decimals: 18, external_decimals: 6, .. }
            if external_symbol == "USDC" && share_symbol == "ppUSDC"
        )));

        let eth = manifests.iter().find(|m| m.chain_id == 1).unwrap();
        assert_eq!(eth.pool_vault_impl, base.pool_vault_impl);
        assert_eq!(eth.deposit_verifier_codehash, base.deposit_verifier_codehash);
        assert_ne!(sepolia.deposit_verifier_codehash, base.deposit_verifier_codehash);
    }

    #[test]
    fn broker_policy_blocks_individual_asp_label_lookups_and_cross_role_hosts() {
        let mut policy = BrokerPolicy::new(Duration::from_secs(5));
        policy.allow_url(BrokerRole::PpAsp, "https://api-v2.0xbow.io").unwrap();
        policy
            .allow_url(BrokerRole::PpRelayer, "https://relayer-v2-prod-149184580131.us-east1.run.app")
            .unwrap();

        assert!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://api-v2.0xbow.io/association-set/leaves?chainId=8453")).is_ok());
        assert!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://api-v2.0xbow.io/state-tree/leaves?chainId=8453&poolVault=0x01")).is_ok());
        assert!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://api-v2.0xbow.io/keystore-tree/leaves?chainId=8453&keystore=0x02")).is_ok());
        assert_eq!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://api-v2.0xbow.io/labels/123456789/status")).unwrap_err().place, "pp asp bulk-only");
        assert_eq!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://relayer-v2-prod-149184580131.us-east1.run.app/v1/details")).unwrap_err().place, "pp broker allowlist");
        assert_eq!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "http://api-v2.0xbow.io/public-key")).unwrap_err().place, "pp broker scheme");
        assert_eq!(policy.validate(&req(BrokerRole::PpAsp, "sync-001", "https://user:pass@api-v2.0xbow.io/public-key")).unwrap_err().place, "pp broker userinfo");

        for bad_path in ["/%6cabels/123/status", "/%256cabels/123/status", "/association-set/../labels/123/status", "/unknown-endpoint"] {
            assert_eq!(
                policy.validate(&req(BrokerRole::PpAsp, "sync-001", format!("https://api-v2.0xbow.io{bad_path}"))).unwrap_err().place,
                "pp asp bulk-only",
                "failed for {bad_path}"
            );
        }

        policy.allow_url(BrokerRole::PpArtifact, "https://ipfs.example").unwrap();
        policy.expected_artifact_sha256.insert("good.wasm".to_owned(), "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned());
        assert!(policy.validate(&req(BrokerRole::PpArtifact, "art-1", "https://ipfs.example/ipfs/good.wasm")).is_ok());
        for unpinned_url in ["https://ipfs.example/ipfs/unpinned.wasm", "https://ipfs.example/ipfs/evil-good.wasm"] {
            assert_eq!(policy.validate(&req(BrokerRole::PpArtifact, "art-2", unpinned_url)).unwrap_err().place, "artifact_unpinned", "failed for {unpinned_url}");
        }

        for hdr in ["Cookie", "Authorization", "X-Forwarded-For", "X-Real-IP", "Origin", "User-Agent", "Host", "Proxy-Authorization", "Referer"] {
            assert!(is_stripped_worker_header(hdr), "{hdr} must be stripped");
        }
        assert!(!is_stripped_worker_header("Content-Type"));
    }

    #[test]
    fn edge_tor_block_detector_matches_html_403_and_ignores_json_api_errors() {
        assert!(looks_like_edge_tor_block(403, "text/html; charset=UTF-8", b"<html><h1>403 Forbidden</h1></html>"));
        assert!(looks_like_edge_tor_block(429, "", b"  <!DOCTYPE html><html>Rate limited</html>"));
        assert!(looks_like_edge_tor_block(503, "text/html", b"Cloudflare challenge"));
        assert!(!looks_like_edge_tor_block(403, "application/json", br#"{"error":"forbidden"}"#));
        assert!(!looks_like_edge_tor_block(400, "text/html", b"<html>Bad request</html>"));
        assert!(!looks_like_edge_tor_block(200, "text/html", b"<html>OK</html>"));
    }

    #[test]
    fn base64_roundtrip_matches_arbitrary_binary_payloads() {
        for sample in [b"".as_slice(), b"a", b"ab", b"abc", b"privacy-pools-v2-broker-bytes-\x00\xff\xfe"] {
            assert_eq!(base64_decode(&base64_encode(sample)).unwrap(), sample);
        }
    }
}
