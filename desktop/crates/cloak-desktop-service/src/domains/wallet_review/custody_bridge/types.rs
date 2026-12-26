//! Data-transfer types, errors, and volatile session state for the custody bridge.

use std::collections::BTreeMap;
use std::fmt;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use uuid::Uuid;
use wallet_clear_sign_core::{TxObservation, parse_checked_decimal, parse_eip55_or_hex_address};

use super::dispatch::is_definitive_pre_broadcast_code;
use super::{j_nonempty, wipe_string};
use crate::domains::types::ServiceError;
use crate::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, PrivateFundsRailId,
};
use crate::ledger::ActivityOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustodySidecarKind {
    CloakWallet,
    CloakZcashWallet,
}

impl CustodySidecarKind {
    pub(super) const ALL: [Self; 2] = [Self::CloakWallet, Self::CloakZcashWallet];

    pub const fn binary_stem(self) -> &'static str {
        match self {
            Self::CloakWallet => "cloak-wallet",
            Self::CloakZcashWallet => "cloak-zcash-wallet",
        }
    }

    pub const fn env_var(self) -> &'static str {
        match self {
            Self::CloakWallet => "CLOAK_WALLET_BIN",
            Self::CloakZcashWallet => "CLOAK_ZCASH_WALLET_BIN",
        }
    }

    pub const fn binary_names(self) -> &'static [&'static str] {
        match (self, cfg!(windows)) {
            (Self::CloakWallet, true) => &["cloak-wallet.exe"],
            (Self::CloakWallet, false) => &["cloak-wallet"],
            (Self::CloakZcashWallet, true) => &["cloak-zcash-wallet.exe"],
            (Self::CloakZcashWallet, false) => &["cloak-zcash-wallet"],
        }
    }

    pub const fn install_rel_dirs(self) -> &'static [&'static str] {
        match self {
            Self::CloakWallet => &[
                "",
                "binaries",
                "../Helpers",
                "../Resources/binaries",
                "../lib/Regents Cloak",
                "../lib/regents-cloak",
                "wallet",
            ],
            Self::CloakZcashWallet => &[
                "",
                "binaries",
                "zcash",
                "runtime-packs/anon_funds_zcash",
                "packs/anon_funds_zcash",
                "../Helpers",
                "../Resources/anon_funds_zcash",
                "../lib/Regents Cloak",
                "../lib/regents-cloak",
            ],
        }
    }

    pub const fn dev_cwd_rel_dirs(self) -> &'static [&'static str] {
        match self {
            Self::CloakWallet => &[
                "wallet/target/release",
                "wallet/target/debug",
                "app/build/Cloak.app/Contents/Helpers",
            ],
            Self::CloakZcashWallet => &[
                "zcash/target/release",
                "zcash/target/debug",
                "packs/anon_funds_zcash",
            ],
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CustodyBridgeError {
    #[error("Custody sidecar not staged ({sidecar}): {detail}")]
    NotStaged { sidecar: String, detail: String },
    #[error("Custody sidecar verification blocked spawn: {0}")]
    IntegrityFailed(String),
    #[error("Private Funds Tor SOCKS5 required: {0}")]
    TorRequired(String),
    #[error("Private Funds posture blocked custody request: {0}")]
    PostureBlocked(String),
    #[error("Custody sidecar rejected request ({code}): {message}")]
    SidecarRejected { code: String, message: String },
    #[error("Custody sidecar I/O error: {0}")]
    Io(String),
    #[error("Custody sidecar protocol error: {0}")]
    Protocol(String),
    #[error("Custody sidecar request timed out: {0}")]
    Timeout(String),
    #[error("Custody sidecar torn down: {0}")]
    TornDown(String),
    #[error("Custody sidecar exited unexpectedly: {0}")]
    ExitedUnexpectedly(String),
}

impl From<CustodyBridgeError> for ServiceError {
    fn from(err: CustodyBridgeError) -> Self {
        match err {
            CustodyBridgeError::NotStaged { .. }
            | CustodyBridgeError::IntegrityFailed(_)
            | CustodyBridgeError::PostureBlocked(_) => Self::ExecutionBlocked(err.to_string()),
            other => Self::Worker(other.to_string()),
        }
    }
}

impl CustodyBridgeError {
    pub fn into_service_error(self) -> ServiceError {
        self.into()
    }

    pub(super) fn is_pre_broadcast(&self) -> bool {
        match self {
            Self::NotStaged { .. }
            | Self::IntegrityFailed(_)
            | Self::TorRequired(_)
            | Self::PostureBlocked(_) => true,
            Self::SidecarRejected { code, message } => {
                is_definitive_pre_broadcast_code(code, message)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustodySidecarStatus {
    pub kind: CustodySidecarKind,
    pub staged: bool,
    pub verified: bool,
    pub running: bool,
    pub binary_path: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHardwareDevice {
    pub device_id: String,
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    pub app_version: Option<String>,
    pub version_allowed: bool,
    pub block_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareScanReport {
    pub sidecar_staged: bool,
    pub usb_only: bool,
    pub bluetooth_blocked: bool,
    pub challenge_message: String,
    pub derivation_path: String,
    pub devices: Vec<LiveHardwareDevice>,
    pub status_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveAllowanceEntry {
    pub id: String,
    pub chain_id: u64,
    pub token_symbol: String,
    pub token_decimals: u8,
    pub token_address: String,
    pub spender_label: String,
    pub spender_address: String,
    pub allowance_raw: String,
    pub amount_display: String,
    pub state: AllowanceBadgeState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnsResolutionResult {
    pub name: String,
    pub namehash: String,
    pub resolver: String,
    pub address: Option<String>,
    pub stealth_meta_address: Option<String>,
    pub routed_via_isolated_tor: bool,
    pub ccip_used: bool,
    #[serde(default)]
    pub wildcard_used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedRailgunQuote {
    pub chain_id: u64,
    pub action_kind: String,
    pub token_symbol: String,
    pub amount_decimal: String,
    pub recipient: Option<String>,
    pub protocol_fee_atomic: String,
    pub arrives_atomic: String,
    pub network_fee_wei: String,
    pub broadcast_mode: String,
    pub expires_at_unix: i64,
    pub quote_json: Value,
    #[serde(skip)]
    pub(super) binding: Option<(OpenedWalletSession, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunArtifactStatus {
    pub ready: bool,
    pub cached_circuits: Vec<String>,
    pub missing_circuits: Vec<String>,
    pub pinned_commit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunTokenBalance {
    pub symbol: String,
    pub decimals: u8,
    pub available_decimal: String,
    pub pending_decimal: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunWalletSnapshot {
    pub chain_id: u64,
    pub synced_block: u64,
    pub private_balances: Vec<RailgunTokenBalance>,
    pub public_balances: Vec<RailgunTokenBalance>,
    pub notes_total: usize,
    pub notes_spendable: usize,
    pub notes_poi_standby: usize,
    pub notes_in_flight: usize,
    pub artifacts: Option<RailgunArtifactStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocatedEphemeralRecipient {
    pub address_index: u32,
    pub address: String,
    pub purpose: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsStatusSummary {
    pub experimental_enabled: bool,
    pub profile_id: String,
    pub dialect: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub interoperating_execution_clients: u8,
    pub unsatisfied_production_gates: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedPrivacyPoolsPlan {
    pub op_id: String,
    pub plan_sha256: String,
    pub chain_id: u64,
    pub kind: String,
    pub asset_symbol: String,
    pub amount_decimal: String,
    pub processor_address: String,
    pub recipient: Option<String>,
    pub fee_decimal: String,
    pub fee_symbol: String,
    pub expires_at_unix: i64,
    pub requires_ragequit_ack: bool,
    pub privacy_impact_summary: Option<String>,
    #[serde(skip)]
    pub(super) binding: Option<(OpenedWalletSession, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsReadiness {
    pub next_action: Option<String>,
    pub trees_loaded_in_memory: bool,
    pub worker_available: bool,
    pub artifacts_ready: bool,
    #[serde(skip)]
    pub in_flight_op_ids: Vec<String>,
    #[serde(default)]
    pub max_spendable_note_by_asset: BTreeMap<String, String>,
    pub spendable_by_asset: BTreeMap<String, String>,
    pub pending_by_asset: BTreeMap<String, String>,
}

impl PrivacyPoolsReadiness {
    pub(super) fn from_state(state: &Value, chain: u64) -> Result<Self, ServiceError> {
        let mut ready: Self = decode_wallet_view(state)?;
        if state["chainId"] != chain {
            return Err(ServiceError::ExecutionBlocked(
                "Refresh the selected network.".into(),
            ));
        }
        for row in decode_wallet_view::<Vec<Value>>(&state["inFlightOps"])? {
            if matches!(
                row["status"].as_str(),
                Some("in_flight" | "outcome_unknown")
            ) {
                let id: String = decode_wallet_view(&row["opId"])?;
                if id.is_empty() {
                    return Err(ServiceError::Worker("Missing wallet operation ID.".into()));
                }
                ready.in_flight_op_ids.push(id);
            }
        }
        Ok(ready)
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsSnapshot {
    pub chain_id: u64,
    pub as_of_block: u64,
    pub as_of_unix: i64,
    pub stale_after_seconds: i32,
    pub protocol: String,
    pub tokens: Vec<PoolTokenStats>,
}

impl PoolStatsSnapshot {
    pub fn is_stale(&self) -> bool {
        let age = Utc::now().timestamp().saturating_sub(self.as_of_unix);
        !(0..i64::from(self.stale_after_seconds)).contains(&age)
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolTokenStats {
    pub token_symbol: String,
    pub pool_balance_decimal: String,
    pub deposits_24h: i64,
    pub exits_24h: i64,
}

#[derive(Clone)]
pub struct PrivateQuoteRequest {
    pub source_chain_id: u64,
    pub source_token_symbol: &'static str,
    pub source_amount_decimal: String,
    pub destination_chain_id: u64,
    pub destination_token_symbol: &'static str,
    pub max_slippage_bps: u32,
    pub recipient_address: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateQuotePreview {
    #[serde(alias = "sellTokenSymbol")]
    pub source_token_symbol: String,
    #[serde(alias = "buyTokenSymbol")]
    pub destination_token_symbol: String,
    #[serde(alias = "minBuyAmountDecimal")]
    pub min_received_decimal: String,
    pub fee_decimal: String,
    pub expires_at_unix: i64,
    pub fresh_ephemeral_address: Option<String>,
    pub estimated_ai_credits_usd: Option<String>,
    pub expected_buy_amount_decimal: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralVaultStatus {
    pub address_index: u32,
    pub ephemeral_address: String,
    pub destination_chain_id: u64,
    pub polled_chain_id: Option<u64>,
    pub live_usdc_decimal: String,
    pub live_eth_decimal: String,
    pub live_weth_decimal: Option<String>,
    pub balance_read_failed: bool,
    pub sweep_blocked_reason: Option<String>,
    pub(super) can_sweep_on_active_network: Option<bool>,
    #[serde(skip)]
    pub sweep_request_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct SweepSimulation {
    pub address_index: u32,
    pub pool: &'static str,
    pub amount_decimal: String,
    pub symbol: &'static str,
}

pub(super) fn decode_wallet_view<T: serde::de::DeserializeOwned>(
    value: &Value,
) -> Result<T, ServiceError> {
    T::deserialize(value).map_err(|_| {
        ServiceError::Worker("Incomplete wallet response. Refresh and try again.".into())
    })
}

impl OpenedWalletSession {
    pub(super) fn is_separate_address(&self, address: &str) -> bool {
        let parse = |s: &str| parse_eip55_or_hex_address(s).ok().filter(|a| *a != [0; 20]);
        self.public_address
            .as_deref()
            .and_then(parse)
            .zip(parse(address))
            .is_some_and(|(owner, other)| owner != other)
    }

    pub(super) fn sweep_id(&self, vault: &EphemeralVaultStatus) -> Uuid {
        let binding = json!([self.instance_id, self.public_address, self.chain_id, vault]);
        let digest = Sha256::digest(binding.to_string().as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        Uuid::from_bytes(bytes)
    }
}

impl PrivateQuoteRequest {
    pub(super) fn preview(&self, reply: Value) -> Result<PrivateQuotePreview, ServiceError> {
        if reply["sourceChainId"] != self.source_chain_id
            || reply["destinationChainId"] != self.destination_chain_id
            || j_nonempty(&reply, "isolatedTorCircuitId").is_none()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        let preview: PrivateQuotePreview = decode_wallet_view(&reply)?;
        if preview.source_token_symbol != self.source_token_symbol
            || preview.destination_token_symbol != self.destination_token_symbol
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        if preview.expires_at_unix <= Utc::now().timestamp()
            || parse_checked_decimal(&preview.min_received_decimal, 18)?.is_zero()
        {
            return Err(ServiceError::Worker(
                "Quote expired or too small. Request another quote.".into(),
            ));
        }
        parse_checked_decimal(&preview.fee_decimal, 18)?;
        for amount in [
            &preview.estimated_ai_credits_usd,
            &preview.expected_buy_amount_decimal,
        ]
        .into_iter()
        .flatten()
        {
            parse_checked_decimal(amount, 18)?;
        }
        Ok(preview)
    }
}

macro_rules! impl_redacted_secret_drop {
    ($ty:ident, $secret:ident, [$($plain:ident),+]) => {
        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field(stringify!($secret), &"[REDACTED]")
                    $(.field(stringify!($plain), &self.$plain))+
                    .finish()
            }
        }
        impl Drop for $ty {
            fn drop(&mut self) {
                wipe_string(&mut self.$secret);
            }
        }
    };
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedCreateResult {
    pub phrase: String,
    pub word_count: usize,
    pub sidecar_kind: CustodySidecarKind,
}
impl_redacted_secret_drop!(SeedCreateResult, phrase, [word_count, sidecar_kind]);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedImportResult {
    pub wallet_id: String,
    pub chain_id: u64,
    pub private_address: String,
    pub public_address: Option<String>,
    pub synced_block: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZcashCreateResult {
    pub wallet_id: String,
    pub mnemonic24: String,
    pub unified_address: String,
    pub birthday_height: u64,
}
impl_redacted_secret_drop!(
    ZcashCreateResult,
    mnemonic24,
    [wallet_id, unified_address, birthday_height]
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZcashRestoreResult {
    pub wallet_id: String,
    pub network: String,
    pub unified_address: String,
    pub birthday_height: u64,
    pub pending_txids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultBackupResult {
    pub path: String,
    #[serde(default)]
    pub partial: bool,
    pub entry_count: usize,
    pub sha256_prefix: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRestoreResult {
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    pub summary: String,
    pub total_wallets: usize,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSafeState {
    pub chain_id: u64,
    pub safe_address: String,
    pub nonce: u64,
    pub threshold: u64,
    pub owners: Vec<String>,
    pub routed_via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiState {
    pub module: String,
    pub chain_id: u64,
    pub owner: String,
    pub routed_via_tor: bool,
    pub summary: String,
    pub fields: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiPlanRequest {
    pub module: String,
    pub action: String,
    pub chain_id: u64,
    pub from: Option<String>,
    pub receiver: Option<String>,
    pub safe_address: Option<String>,
    pub safe_nonce: u64,
    pub reset_approval_after: bool,
    pub vault_address: Option<String>,
    pub asset_token: Option<String>,
    pub amount_raw: Option<String>,
    pub sell_token: Option<String>,
    pub buy_token: Option<String>,
    pub part_sell_amount_raw: Option<String>,
    pub min_part_limit_raw: Option<String>,
    pub num_parts: Option<u64>,
    pub frequency_seconds: Option<u64>,
    pub span_seconds: Option<u64>,
    pub order_hash_hex: Option<String>,
    pub ens_name: Option<String>,
    pub ens_resolver: Option<String>,
    pub ens_target_address: Option<String>,
    pub ens_text_key: Option<String>,
    pub ens_text_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiPlanResult {
    pub module: String,
    pub action: String,
    pub execution_mode: String,
    pub atomic_batch: bool,
    pub chain_id: u64,
    pub target_address: String,
    pub value_wei_dec: String,
    pub calldata_hex: String,
    pub safe_tx: Option<wallet_clear_sign_core::SafeTxInputCore>,
    pub order_hash_hex: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAllowanceTarget {
    pub token: String,
    pub spender: String,
    pub token_symbol: Option<String>,
    pub token_decimals: Option<u8>,
    pub spender_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RailConnectionState {
    ConnectedSynced,
    ConnectedAwaitingSync,
    StagedDisconnected,
    NotConnected,
}

impl RailConnectionState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConnectedSynced => "Connected · Synced",
            Self::ConnectedAwaitingSync => "Connected · Awaiting sync",
            Self::StagedDisconnected => "Sidecar staged · Standby",
            Self::NotConnected => "Sidecar / daemon not connected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailRuntimeStatus {
    pub rail: PrivateFundsRailId,
    pub connection: RailConnectionState,
    pub detail: String,
    pub balance_summary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllRailsRuntimeStatus {
    #[serde(skip)]
    pub wallet_session: Option<Uuid>,
    pub wallet_sidecar: Option<CustodySidecarStatus>,
    pub zcash_sidecar: Option<CustodySidecarStatus>,
    pub tor_endpoint: Option<String>,
    pub wallet_opened_address: Option<String>,
    pub wallet_private_address: Option<String>,
    #[serde(default)]
    pub wallet_chain_id: Option<u64>,
    pub wallet_synced_block: u64,
    #[serde(skip)]
    pub zcash_wallet_exists: bool,
    pub zcash_unified_address: Option<String>,
    pub zcash_spendable_zatoshis: u64,
    pub zcash_synced_height: u64,
    pub zcash_tip_height: u64,
    pub zcash_pending_txids: Vec<String>,
    pub zama_wrapper_valid: bool,
    pub zama_interrupted_count: usize,
    pub gnosis_binaries_verified: bool,
    pub gnosis_daemon_running: bool,
    pub rails: Vec<RailRuntimeStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveClearSignDispatchOutcome {
    #[serde(skip)]
    pub pool_readiness: Option<Box<PrivacyPoolsReadiness>>,
    pub proposal_id: String,
    pub attempt_id: String,
    pub stage: String,
    pub tx_hash: Option<String>,
    pub receipt_verified: bool,
    pub routed_via_tor: bool,
    pub hardware_packets_hex: Vec<String>,
    pub summary: String,
}

impl LiveClearSignDispatchOutcome {
    pub fn activity_outcome(&self) -> ActivityOutcome {
        if self.stage == "asp_screening_pending" {
            ActivityOutcome::Submitted
        } else {
            ActivityOutcome::from_stage(&self.stage, self.receipt_verified)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OpenedWalletSession {
    pub(super) session: Uuid,
    pub(super) wallet_id: String,
    pub(super) instance_id: u64,
    pub(super) chain_id: u64,
    pub(super) private_address: String,
    pub(super) public_address: Option<String>,
    pub(super) synced_block: u64,
    pub(super) balance_summary: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct OpenedZcashSession {
    pub(super) instance_id: u64,
    pub(super) wallet_id: String,
    pub(super) unified_address: String,
    pub(super) spendable_zatoshis: u64,
    pub(super) synced_height: u64,
    pub(super) tip_height: u64,
    pub(super) pending_txids: Vec<String>,
}

pub(crate) struct LiveStatusPoll {
    pub observations: Vec<TxObservation>,
    pub chain_instance: Option<String>,
}

pub(crate) enum LiveAttemptDispatchResult {
    Observations {
        observations: Vec<TxObservation>,
        chain_instance: Option<String>,
    },
    FailedPreBroadcast(String),
    OutcomeUnknown(String),
    TorUnavailable(String),
}
