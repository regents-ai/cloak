//! The shapes of the stdin/stdout contract between the app and the engine.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::network::NetworkRequest;

/// The `op` of a request line. The line is read a second time as the request of that op, so
/// the secret in `open` goes straight into its own zeroized string rather than through the
/// buffer an internally tagged enum would copy it into.
#[derive(Deserialize)]
pub struct Header {
    pub op: Op,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Op {
    Phrase,
    #[serde(alias = "export_viewing_key")]
    ExportViewingKey,
    Open,
    Sync,
    #[serde(alias = "prewarmArtifacts", alias = "prewarm_artifacts")]
    Prewarm,
    Quote,
    Send,
    Faucet,
    // Phase 2 read models (both camelCase and snake_case accepted).
    #[serde(alias = "pool_stats")]
    PoolStats,
    #[serde(alias = "notes_and_utxos")]
    NotesAndUtxos,
    #[serde(alias = "activity_history")]
    ActivityHistory,
    // Phase 3 multi-chain, private swaps & 1-click Private AI funding (both casings + aliases).
    #[serde(alias = "supported_chains")]
    SupportedChains,
    #[serde(alias = "private_swap_quote")]
    PrivateSwapQuote,
    #[serde(alias = "private_swap_execute")]
    PrivateSwapExecute,
    #[serde(
        alias = "private_ai_fund_quote",
        alias = "fundPrivateAiQuote",
        alias = "fund_private_ai_quote"
    )]
    PrivateAiFundQuote,
    #[serde(
        alias = "private_ai_fund_execute",
        alias = "fundPrivateAiExecute",
        alias = "fund_private_ai_execute"
    )]
    PrivateAiFundExecute,
    // Phase 3+ stranded-funds-proof ephemeral vault recovery & live privacy self-audit.
    #[serde(alias = "ephemeral_vaults")]
    EphemeralVaults,
    #[serde(alias = "sweep_ephemeral")]
    SweepEphemeral,
    #[serde(alias = "allocate_ephemeral_recipient")]
    AllocateEphemeralRecipient,
    #[serde(alias = "privacy_audit")]
    PrivacyAudit,
    // Phase 4B USB-only Ledger & Trezor hardware-derived custody (camelCase + snake_case).
    #[serde(alias = "hardware_devices")]
    HardwareDevices,
    #[serde(
        alias = "hardware_derive_wallet",
        alias = "hardwareDeriveSeed",
        alias = "hardware_derive_seed"
    )]
    HardwareDeriveWallet,
    // Privacy Pools v2 live IPC surface (camelCase + snake_case).
    #[serde(alias = "privacy_pools_manifests")]
    PrivacyPoolsManifests,
    #[serde(alias = "privacy_pools_routes")]
    PrivacyPoolsRoutes,
    #[serde(alias = "privacy_pools_phase2_plan")]
    PrivacyPoolsPhase2Plan,
    #[serde(alias = "privacy_pools_state")]
    PrivacyPoolsState,
    #[serde(alias = "privacy_pools_prewarm")]
    PrivacyPoolsPrewarm,
    #[serde(alias = "privacy_pools_sync")]
    PrivacyPoolsSync,
    #[serde(alias = "privacy_pools_prepare")]
    PrivacyPoolsPrepare,
    #[serde(alias = "privacy_pools_execute")]
    PrivacyPoolsExecute,
    #[serde(alias = "privacy_pools_reconcile")]
    PrivacyPoolsReconcile,
    // Experimental PQ LeanSPHINCS + EIP-8141 Frames dev-only IPC surface (Stage C/D).
    #[serde(alias = "pq_frames_capabilities")]
    PqFramesCapabilities,
    #[serde(alias = "pq_frames_plan_preview")]
    PqFramesPlanPreview,
    // Phase 5 experimental leanPCS, Daisugi devnet-0 & ERC-8499 PQ interop.
    #[serde(alias = "lean_pcs_status")]
    LeanPcsStatus,
    #[serde(
        alias = "lean_pcs_prove_prototype_membership",
        alias = "leanPcsProveMembership",
        alias = "lean_pcs_prove_membership"
    )]
    LeanPcsProvePrototypeMembership,
    #[serde(alias = "lean_pcs_prove_whir_claim")]
    LeanPcsProveWhirClaim,
    #[serde(alias = "lean_pcs_build_envelope")]
    LeanPcsBuildEnvelope,
    #[serde(alias = "lean_pcs_benchmark")]
    LeanPcsBenchmark,
    // Kohaku-hardening ops: signed sync-cache-v2, atomic ERC-5564 stealth + Tor ENS,
    // typed constrained intents (blocking raw tail-calls), and BN254 security advisory.
    #[serde(alias = "sync_cache_status")]
    SyncCacheStatus,
    #[serde(alias = "install_sync_cache")]
    InstallSyncCache,
    #[serde(alias = "stealth_address")]
    StealthAddress,
    #[serde(alias = "resolve_ens")]
    ResolveEns,
    #[serde(alias = "prepare_typed_intent")]
    PrepareTypedIntent,
    #[serde(alias = "bn254_advisory")]
    Bn254Advisory,
    // Native wallet-signer upgrade: ERC-7730 clear-signing, allowance revoker, Safe v1.4.1, USB hw tx signing.
    #[serde(alias = "clear_sign_preview")]
    ClearSignPreview,
    #[serde(alias = "allowance_scan")]
    AllowanceScan,
    #[serde(alias = "allowance_revoke_build")]
    AllowanceRevokeBuild,
    #[serde(alias = "allowance_revoke_broadcast")]
    AllowanceRevokeBroadcast,
    #[serde(alias = "eip1559_sign_and_broadcast")]
    Eip1559SignAndBroadcast,
    #[serde(alias = "safe_tx_preview")]
    SafeTxPreview,
    #[serde(alias = "safe_state")]
    SafeState,
    #[serde(alias = "safe_tx_execute")]
    SafeTxExecute,
    #[serde(alias = "hardware_sign_tx")]
    HardwareSignTx,
    #[serde(alias = "personal_sign_message")]
    PersonalSignMessage,
    #[serde(alias = "hardware_sign_message")]
    HardwareSignMessage,
    #[serde(alias = "defi_read_state")]
    DefiReadState,
    #[serde(alias = "defi_build_plan")]
    DefiBuildPlan,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub secret: Secret,
    pub network: NetworkRequest,
    pub state_directory: PathBuf,
    /// When `true`, proving refuses uncached circuit shapes instead of fetching on demand.
    #[serde(default)]
    pub require_prewarmed_artifacts: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrewarmRequest {
    #[serde(default)]
    pub circuits: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteRequest {
    pub action: Action,
    #[serde(default)]
    pub broadcast: BroadcastOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    pub quote: Quote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Secret {
    Phrase(String),
    ViewingKey(String),
}

impl Drop for Secret {
    fn drop(&mut self) {
        match self {
            Secret::Phrase(text) | Secret::ViewingKey(text) => text.zeroize(),
        }
    }
}

/// Broadcast privacy mode matching the shared macOS + Windows Phase 2 contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastMode {
    #[default]
    #[serde(alias = "selfEoa")]
    SelfEoa,
    #[serde(alias = "publicBroadcaster")]
    PublicBroadcaster,
    #[serde(
        rename = "relay_adapt_7702",
        alias = "relay_adapt7702",
        alias = "relayAdapt7702"
    )]
    RelayAdapt7702,
    LeanPcsBuilder,
    DaisugiProofWrapper,
}

/// Caller-supplied options for gasless broadcasting when requesting a quote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastOptions {
    #[serde(default)]
    pub mode: BroadcastMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcaster: Option<BroadcasterSpec>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "relay_adapt_7702"
    )]
    pub relay_adapt_7702: Option<RelayAdapt7702Spec>,
    /// Optional opaque HMAC key of a pending `RecoveryRow` when retrying through an
    /// alternate broadcaster (enforces shared-nullifier mutual exclusion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_recovery_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcasterFallback {
    pub url: String,
    pub railgun_address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcasterSpec {
    pub url: String,
    pub railgun_address: String,
    pub fee_token: String,
    pub fee_amount: String,
    pub max_fee_cap: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_broadcasters: Vec<BroadcasterFallback>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayAdapt7702Spec {
    pub contract: String,
    pub builder_rpc: String,
    pub max_coinbase_tip: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OracleSanity {
    pub source: String,
    pub fair_gas_fee: String,
    pub max_allowed_fee: String,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    Deposit {
        token: Option<String>,
        amount: String,
    },
    Send {
        token: Option<String>,
        amount: String,
        to: String,
    },
    Withdraw {
        token: Option<String>,
        amount: String,
        to: String,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub action: Action,
    pub protocol_fee: String,
    pub arrives: String,
    pub network_fee: String,
    pub transactions: Vec<Gas>,
    #[serde(default)]
    pub broadcast_mode: BroadcastMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcaster: Option<BroadcasterSpec>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "relay_adapt_7702"
    )]
    pub relay_adapt_7702: Option<RelayAdapt7702Spec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_sanity: Option<OracleSanity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_recovery_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gas {
    pub gas_limit: String,
    pub max_fee_per_gas: String,
    pub max_priority_fee_per_gas: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub block: u64,
    pub private: Vec<PrivateBalance>,
    pub public: Vec<PublicBalance>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PrivateBalance {
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    pub available: String,
    pub pending: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PublicBalance {
    pub token: Option<String>,
    pub symbol: String,
    pub decimals: u8,
    pub amount: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStatus {
    pub ready: bool,
    pub cached_circuits: Vec<String>,
    pub missing_circuits: Vec<String>,
    pub pinned_commit: String,
}

#[derive(Serialize)]
pub struct NewPhrase {
    pub phrase: String,
}

impl Drop for NewPhrase {
    fn drop(&mut self) {
        self.phrase.zeroize();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    #[serde(rename = "walletID")]
    pub wallet_id: String,
    pub private_address: String,
    pub public_address: Option<String>,
    pub can_send: bool,
    pub snapshot: Option<Snapshot>,
    pub artifacts: ArtifactStatus,
    pub poi_posture: String,
    pub rpc_quorum_count: usize,
    #[serde(default)]
    pub synced_block: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_recovery_keys: Vec<String>,
    #[serde(default)]
    pub railgun_execution_allowed_on_chain: bool,
    #[serde(default)]
    pub has_native_railgun_pool: bool,
    #[serde(default)]
    pub recovery_complete: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub transactions: Vec<String>,
    pub snapshot: Snapshot,
    pub broadcast_mode: BroadcastMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcaster_used_url: Option<String>,
    #[serde(default)]
    pub broadcaster_failover_attempts: usize,
}

// MARK: - Phase 2 Read Models (`pool_stats`, `notes_and_utxos`, `activity_history`)

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsRequest {
    #[serde(default)]
    pub protocol: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolBucketStat {
    pub token_symbol: String,
    pub bucket_amount_decimal: String,
    pub deposit_count: i64,
    pub exit_count: i64,
    pub window_days: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolTreeStat {
    pub tree_number: u32,
    pub deposit_count: i64,
    pub fill_percent: u8,
    pub is_current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolSizeRangeBucket {
    pub min_decimal: String,
    pub max_decimal: String,
    pub deposit_count: i64,
    pub exit_count: i64,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub by_tree: std::collections::BTreeMap<u32, i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolExactAmountStat {
    pub amount_decimal: String,
    pub deposit_count: i64,
    pub deposit_count_30d: i64,
    pub exit_count: i64,
    pub exit_count_30d: i64,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub deposits_by_tree: std::collections::BTreeMap<u32, i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolTokenStats {
    pub token_symbol: String,
    pub pool_balance_decimal: String,
    pub deposits_24h: i64,
    pub deposits_30d: i64,
    pub exits_24h: i64,
    pub exits_30d: i64,
    #[serde(default)]
    pub total_deposits: i64,
    #[serde(default)]
    pub total_exits: i64,
    #[serde(default)]
    pub trees: Vec<PoolTreeStat>,
    #[serde(default)]
    pub size_ranges: Vec<PoolSizeRangeBucket>,
    #[serde(default)]
    pub exact_amounts: Vec<PoolExactAmountStat>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsSnapshot {
    pub chain_id: u64,
    pub as_of_unix: i64,
    pub stale_after_seconds: i32,
    pub buckets: Vec<PoolBucketStat>,
    pub is_distinct_depositor_estimate: bool,
    pub disclaimer: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub as_of_block: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asp_approved_leaf_count: Option<u64>,
    #[serde(default)]
    pub tokens: Vec<PoolTokenStats>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoteLockReason {
    Spendable,
    #[serde(rename_all = "camelCase")]
    PoiStandby {
        remaining_seconds: i32,
        standby_ends_at_unix: i64,
    },
    #[serde(rename_all = "camelCase")]
    InFlightBroadcast {
        tx_ref: String,
    },
    #[serde(rename_all = "camelCase")]
    UnconfirmedBlock {
        confirmations: i32,
        required: i32,
    },
    Spent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub id: String,
    pub token_symbol: String,
    pub amount_decimal: String,
    pub chain_id: u64,
    pub lock_reason: NoteLockReason,
    pub received_at_unix: i64,
    pub commitment_prefix: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesSnapshot {
    pub chain_id: u64,
    pub as_of_block: u64,
    pub as_of_unix: i64,
    pub notes: Vec<NoteRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub id: String,
    pub kind: String,
    pub token_symbol: String,
    pub amount_decimal: String,
    pub fee_decimal: String,
    pub status: String,
    pub timestamp_unix: i64,
    pub tx_hash: String,
    pub counterparty_label: String,
    pub broadcast_mode: BroadcastMode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySnapshot {
    pub chain_id: u64,
    pub as_of_unix: i64,
    pub is_encrypted_at_rest: bool,
    pub entries: Vec<ActivityEntry>,
}

// MARK: - Phase 3 Multi-Chain, Verified Private Swaps & 1-Click Private AI Funding

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedChainInfo {
    pub chain_id: u64,
    pub name: String,
    pub native_symbol: String,
    pub is_testnet: bool,
    pub has_native_railgun_pool: bool,
    pub available_rails: Vec<String>,
    pub supported_tokens: Vec<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedChainsResponse {
    pub chains: Vec<SupportedChainInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainlinkOracleReference {
    #[serde(alias = "feed_address")]
    pub feed_address: String,
    #[serde(alias = "pair_label")]
    pub pair_label: String,
    #[serde(alias = "reference_rate_decimal")]
    pub reference_rate_decimal: String,
    #[serde(alias = "updated_at_unix")]
    pub updated_at_unix: i64,
    #[serde(alias = "heartbeat_seconds")]
    pub heartbeat_seconds: i64,
    #[serde(default, alias = "round_id", skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapQuoteRequest {
    #[serde(alias = "source_chain_id")]
    pub source_chain_id: u64,
    #[serde(alias = "destination_chain_id")]
    pub destination_chain_id: u64,
    #[serde(alias = "sell_token_symbol")]
    pub sell_token_symbol: String,
    #[serde(default, alias = "sell_token_address")]
    pub sell_token_address: Option<String>,
    #[serde(alias = "buy_token_symbol")]
    pub buy_token_symbol: String,
    #[serde(default, alias = "buy_token_address")]
    pub buy_token_address: Option<String>,
    #[serde(alias = "sell_amount_decimal")]
    pub sell_amount_decimal: String,
    #[serde(default = "default_slippage_bps", alias = "max_slippage_bps")]
    pub max_slippage_bps: u32,
    #[serde(default, alias = "preferred_rail")]
    pub preferred_rail: Option<String>,
    #[serde(default, alias = "recipient_address")]
    pub recipient_address: Option<String>,
}

fn default_slippage_bps() -> u32 {
    50
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapQuote {
    pub quote_id: String,
    pub rail: String,
    pub source_chain_id: u64,
    pub destination_chain_id: u64,
    pub sell_token_symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sell_token_address: Option<String>,
    pub buy_token_symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buy_token_address: Option<String>,
    pub sell_amount_decimal: String,
    pub expected_buy_amount_decimal: String,
    pub min_buy_amount_decimal: String,
    pub fee_decimal: String,
    pub slippage_bps: u32,
    pub price_impact_bps: u32,
    pub chainlink_oracle: ChainlinkOracleReference,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isolated_tor_circuit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub router_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_address: Option<String>,
    pub expires_at_unix: i64,
    pub exact_quote_sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapExecuteRequest {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(default, alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapExecuteResponse {
    pub quote_id: String,
    pub exact_quote_sha256: String,
    pub tx_hash: String,
    pub status: String,
    pub submitted_at_unix: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAIFundingQuoteRequest {
    pub target: String,
    #[serde(default = "default_source_chain", alias = "source_chain_id")]
    pub source_chain_id: u64,
    #[serde(alias = "source_token_symbol")]
    pub source_token_symbol: String,
    #[serde(default, alias = "source_token_address")]
    pub source_token_address: Option<String>,
    #[serde(alias = "source_amount_decimal")]
    pub source_amount_decimal: String,
    #[serde(default = "default_slippage_bps", alias = "max_slippage_bps")]
    pub max_slippage_bps: u32,
    #[serde(
        default = "crate::clear_sign::default_true",
        alias = "require_isolated_tor_circuit"
    )]
    pub require_isolated_tor_circuit: bool,
    /// Optional verified EIP-55 AI provider deposit/escrow address for automatic Hop 2
    /// activation (`0zk -> ephemeral HD -> destinationDepositAddress`).
    #[serde(default, alias = "destination_deposit_address")]
    pub destination_deposit_address: Option<String>,
}

fn default_source_chain() -> u64 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAIFundingQuote {
    pub quote_id: String,
    pub target: String,
    pub source_chain_id: u64,
    pub destination_chain_id: u64,
    pub source_token_symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_token_address: Option<String>,
    pub source_amount_decimal: String,
    pub destination_token_symbol: String,
    pub fresh_ephemeral_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_deposit_address: Option<String>,
    pub address_index: u32,
    pub isolated_tor_circuit_id: String,
    pub route_summary: String,
    pub estimated_ai_credits_usd: String,
    pub min_received_decimal: String,
    pub fee_decimal: String,
    pub chainlink_reference_rate_decimal: String,
    pub chainlink_oracle: ChainlinkOracleReference,
    pub expires_at_unix: i64,
    pub exact_quote_sha256: String,
    pub privacy_guarantees: Vec<String>,
    pub residual_risks: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAIFundingExecuteRequest {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(alias = "fresh_ephemeral_address")]
    pub fresh_ephemeral_address: String,
    #[serde(alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAIFundingExecuteResponse {
    pub quote_id: String,
    pub exact_quote_sha256: String,
    pub fresh_ephemeral_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_deposit_address: Option<String>,
    pub tx_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_tx_hash: Option<String>,
    pub activation_status: String,
    pub status: String,
    pub submitted_at_unix: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralVaultStatus {
    pub address_index: u32,
    pub ephemeral_address: String,
    pub target: String,
    pub destination_chain_id: u64,
    pub token_symbol: String,
    pub funded_amount_decimal: String,
    pub live_usdc_decimal: String,
    pub live_eth_decimal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_weth_decimal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polled_chain_id: Option<u64>,
    #[serde(default)]
    pub balance_read_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_sweep_on_active_network: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_blocked_reason: Option<String>,
    pub funding_tx_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_deposit_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_status: Option<String>,
    pub created_at_unix: i64,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_tx_hash: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralVaultsResponse {
    pub vaults: Vec<EphemeralVaultStatus>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SweepEphemeralRequest {
    #[serde(default)]
    #[allow(dead_code)]
    pub op: Option<String>,
    #[serde(alias = "address_index")]
    pub address_index: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllocateEphemeralRecipientRequest {
    #[serde(default)]
    #[allow(dead_code)]
    pub op: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default, alias = "destination_label")]
    pub destination_label: Option<String>,
    #[serde(default, alias = "chain_id")]
    pub chain_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocatedEphemeralResponse {
    pub address_index: u32,
    pub address: String,
    pub purpose: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SweepEphemeralResponse {
    pub address_index: u32,
    pub ephemeral_address: String,
    pub swept_token_symbol: String,
    pub swept_amount_decimal: String,
    pub destination_private_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_protocol: Option<String>,
    pub tx_hash: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settlement_status: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyAuditReport {
    pub chain_id: u64,
    pub audited_at_unix: i64,
    pub state_file_encrypted_v2: bool,
    pub state_permissions_octal: String,
    pub opaque_state_filename: bool,
    pub artifacts_verified_count: usize,
    pub artifacts_total_pinned: usize,
    pub tampered_artifact_paths: Vec<String>,
    pub rpc_quorum_count: usize,
    pub rpc_quorum_agreed: bool,
    pub chainlink_live: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eth_usd_price: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usdc_usd_price: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oracle_age_seconds: Option<i64>,
    pub poi_posture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poi_synced: Option<bool>,
    pub tls_resumption_disabled: bool,
    pub ephemeral_vault_count: usize,
    pub ephemeral_reuse_count: usize,
    pub main_eoa_collision_count: usize,
    pub consumed_quote_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crypto_posture: Option<crate::lean_pcs::CryptoPostureDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_privacy_inventory: Option<crate::lean_pcs::NetworkPrivacyInventoryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_cache_installed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_cache_finalized_block: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eip7702_collision_guard_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_tail_calls_blocked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bn254_advisory: Option<crate::typed_intents::Bn254AdvisoryReply>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedViewingKey {
    pub viewing_key: String,
}

impl Drop for ExportedViewingKey {
    fn drop(&mut self) {
        self.viewing_key.zeroize();
    }
}

/// The value of an `ok` line.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Phrase(NewPhrase),
    ViewingKey(ExportedViewingKey),
    Opened(Opened),
    Snapshot(Snapshot),
    Artifacts(ArtifactStatus),
    Quote(Box<Quote>),
    Sent(Sent),
    PoolStats(PoolStatsSnapshot),
    Notes(NotesSnapshot),
    Activity(ActivitySnapshot),
    SupportedChains(SupportedChainsResponse),
    PrivateSwapQuote(Box<PrivateSwapQuote>),
    PrivateSwapExecute(PrivateSwapExecuteResponse),
    PrivateAIFundingQuote(Box<PrivateAIFundingQuote>),
    PrivateAIFundingExecute(PrivateAIFundingExecuteResponse),
    EphemeralVaults(EphemeralVaultsResponse),
    SweepEphemeral(SweepEphemeralResponse),
    AllocatedEphemeral(AllocatedEphemeralResponse),
    PrivacyAudit(Box<PrivacyAuditReport>),
    HardwareDevices(crate::hardware::HardwareDevicesResponse),
    HardwareDeriveWallet(crate::hardware::HardwareDeriveWalletResponse),
    PrivacyPoolsManifests(crate::privacy_pools_tx::PrivacyPoolsManifestsReply),
    PrivacyPoolsRoutes(crate::privacy_pools_tx::PrivacyPoolsRoutesReply),
    PrivacyPoolsPhase2Plan(Box<crate::privacy_pools_phase2::Phase2HandoffPlan>),
    PrivacyPoolsLiveState(Box<crate::privacy_pools_live::PrivacyPoolsLiveState>),
    PrivacyPoolsPreparedPlan(Box<crate::privacy_pools_live::PrivacyPoolsPreparedPlan>),
    PrivacyPoolsExecuted(Box<crate::privacy_pools_live::PrivacyPoolsExecutedReply>),
    PqFramesCapabilities(crate::frames_account::PqFramesCapabilitiesReply),
    PqFramesPlanPreview(Box<crate::frames_account::PreparedFramesPlan>),
    LeanPcsStatus(crate::lean_pcs::LeanPcsStatusResponse),
    LeanPcsProvePrototypeMembership(crate::lean_pcs::LeanPcsProveResponse),
    LeanPcsProveWhirClaim(crate::lean_pcs::LeanPcsWhirResponse),
    LeanPcsBuildEnvelope(crate::lean_pcs::LeanPcsBuildEnvelopeResponse),
    LeanPcsBenchmark(crate::lean_pcs::LeanPcsBenchmarkResponse),
    SyncCacheStatus(crate::sync_cache::SyncCacheStatusReply),
    StealthAddress(crate::stealth::StealthAddressReply),
    ResolvedEns(crate::stealth::ResolvedEnsRecord),
    TypedIntentDryRun(crate::typed_intents::TypedIntentDryRunV1),
    Bn254Advisory(crate::typed_intents::Bn254AdvisoryReply),
    ClearSignPreview(Box<crate::clear_sign::ClearSignPreviewResponse>),
    AllowanceScan(crate::clear_sign::AllowanceScanResponse),
    AllowanceRevokeBuild(Box<crate::clear_sign::AllowanceRevokeBuildResponse>),
    Eip1559Broadcast(crate::clear_sign::Eip1559SignAndBroadcastResponse),
    SafeTxPreview(Box<crate::safe_vault::SafeTxPreviewResponse>),
    SafeState(crate::safe_vault::SafeStateResponse),
    SafeTxExecute(crate::safe_vault::SafeTxExecuteResponse),
    HardwareSignTx(crate::hardware::HardwareSignTxResponse),
    PersonalSignMessage(crate::hardware::PersonalSignMessageResponse),
    HardwareSignMessage(crate::hardware::HardwareSignMessageResponse),
    DefiReadState(crate::defi_modules::DefiReadStateResponse),
    DefiBuildPlan(Box<crate::defi_modules::DefiBuildPlanResponse>),
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum Progress {
    Sync {
        block: u64,
        target: u64,
    },
    Artifact {
        circuit: String,
        done: u64,
        total: u64,
    },
    Step {
        step: Step,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Proving,
    Sending,
    Confirming,
}

/// One JSON line written to standard output.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Line<'a> {
    Progress(&'a Progress),
    Ok(&'a Reply),
    Error { code: Code, message: &'a str },
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Code {
    InvalidRequest,
    InvalidSecret,
    InvalidAddress,
    InvalidAmount,
    ViewOnly,
    InsufficientFunds,
    WrongChain,
    NotTestChain,
    StateUnreadable,
    Network,
    Rejected,
    Reverted,
    SpecMismatch,
    NonZkPrototypeGuard,
    IncompleteRecovery,
    Internal,
}

/// An error ready to cross the wire: `message` is shown to the person, `place` goes only to
/// stderr for diagnosing where it came from.
#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub place: &'static str,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>, place: &'static str) -> Self {
        Self {
            code,
            message: message.into(),
            place,
        }
    }

    pub fn invalid_request(message: impl Into<String>, place: &'static str) -> Self {
        Self::new(Code::InvalidRequest, message, place)
    }

    pub fn rejected(message: impl Into<String>, place: &'static str) -> Self {
        Self::new(Code::Rejected, message, place)
    }

    pub(crate) fn reject_if(
        cond: bool,
        message: impl Into<String>,
        place: &'static str,
    ) -> Result<(), Self> {
        if cond {
            return Err(Self::rejected(message, place));
        }
        Ok(())
    }

    pub(crate) fn reject_any(checks: &[(bool, &str, &'static str)]) -> Result<(), Self> {
        for &(bad, message, place) in checks {
            if bad {
                return Err(Self::rejected(message, place));
            }
        }
        Ok(())
    }

    pub fn network(place: &'static str) -> Self {
        Self::new(
            Code::Network,
            "The network could not be reached. Try again.",
            place,
        )
    }

    pub fn state_unreadable(place: &'static str) -> Self {
        Self::new(
            Code::StateUnreadable,
            "The wallet's saved state could not be read.",
            place,
        )
    }

    pub fn internal(place: &'static str) -> Self {
        Self::new(
            Code::Internal,
            "The wallet ran into an unexpected error.",
            place,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_mode_serializes_canonical_snake_case_and_accepts_legacy_aliases() {
        assert_eq!(
            serde_json::to_string(&BroadcastMode::SelfEoa).unwrap(),
            "\"self_eoa\""
        );
        assert_eq!(
            serde_json::to_string(&BroadcastMode::PublicBroadcaster).unwrap(),
            "\"public_broadcaster\""
        );
        assert_eq!(
            serde_json::to_string(&BroadcastMode::RelayAdapt7702).unwrap(),
            "\"relay_adapt_7702\""
        );
        for (raw, expected) in [
            ("\"self_eoa\"", BroadcastMode::SelfEoa),
            ("\"selfEoa\"", BroadcastMode::SelfEoa),
            ("\"public_broadcaster\"", BroadcastMode::PublicBroadcaster),
            ("\"publicBroadcaster\"", BroadcastMode::PublicBroadcaster),
            ("\"relay_adapt_7702\"", BroadcastMode::RelayAdapt7702),
            ("\"relay_adapt7702\"", BroadcastMode::RelayAdapt7702),
            ("\"relayAdapt7702\"", BroadcastMode::RelayAdapt7702),
        ] {
            assert_eq!(
                serde_json::from_str::<BroadcastMode>(raw).unwrap(),
                expected,
                "raw={raw}"
            );
        }
        let opts: BroadcastOptions = serde_json::from_str(
            r#"{"mode":"relay_adapt_7702","relayAdapt7702":{"contract":"0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405","builderRpc":"https://builder.example","maxCoinbaseTip":"5000000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(opts.mode, BroadcastMode::RelayAdapt7702);
        assert!(opts.relay_adapt_7702.is_some());
    }
}
