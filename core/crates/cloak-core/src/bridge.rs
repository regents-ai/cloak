use std::path::{Path, PathBuf};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::security_profile::SecurityProfile;
use crate::spend_guard::{PaymentNetworkId, SpendPolicy};
use crate::storage::{FailClosedJsonStore, StorageError};
use crate::vault::is_valid_evm_address;

/// Supported cross-rail bridge assets across Cloak's four self-custodial networks:
/// Arc (`5042`), Base (`8453`), Tempo (`4217`), and Ethereum (`1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BridgeAsset {
    #[serde(rename = "arcUSDC")]
    ArcUsdc,
    #[serde(rename = "baseUSDC")]
    BaseUsdc,
    #[serde(rename = "tempoUSDCe")]
    TempoUsdce,
    #[serde(rename = "ethereumETH")]
    EthereumEth,
}

struct AssetMeta {
    id: &'static str,
    chain_id: u64,
    network: PaymentNetworkId,
    chain_name: &'static str,
    symbol: &'static str,
    short_label: &'static str,
    relay_decimals: usize,
    gas_summary: &'static str,
    presets: &'static [&'static str],
}

const STABLE_PRESETS: &[&str] = &["1", "5", "10", "25"];
const ETH_PRESETS: &[&str] = &["0.005", "0.01", "0.02", "0.05"];

impl BridgeAsset {
    pub const ALL: [Self; 4] = [Self::ArcUsdc, Self::BaseUsdc, Self::TempoUsdce, Self::EthereumEth];
    const fn meta(self) -> AssetMeta {
        match self {
            Self::ArcUsdc => AssetMeta {
                id: "arcUSDC", chain_id: 5042, network: PaymentNetworkId::Arc,
                chain_name: "Arc", symbol: "USDC", short_label: "Arc USDC", relay_decimals: 18,
                gas_summary: "Gas paid in Arc USDC (~$0.01 reserve kept)", presets: STABLE_PRESETS,
            },
            Self::BaseUsdc => AssetMeta {
                id: "baseUSDC", chain_id: 8453, network: PaymentNetworkId::Base,
                chain_name: "Base", symbol: "USDC", short_label: "Base USDC", relay_decimals: 6,
                gas_summary: "Gasless EIP-3009 permit — $0 Base ETH needed", presets: STABLE_PRESETS,
            },
            Self::TempoUsdce => AssetMeta {
                id: "tempoUSDCe", chain_id: 4217, network: PaymentNetworkId::Tempo,
                chain_name: "Tempo", symbol: "USDC.e", short_label: "Tempo USDC.e", relay_decimals: 6,
                gas_summary: "Gas paid in Tempo USDC.e (~$0.01 reserve kept)", presets: STABLE_PRESETS,
            },
            Self::EthereumEth => AssetMeta {
                id: "ethereumETH", chain_id: 1, network: PaymentNetworkId::Ethereum,
                chain_name: "Ethereum", symbol: "ETH", short_label: "Ethereum ETH", relay_decimals: 18,
                gas_summary: "Paid via Ethereum ETH Transfer (normal ETH gas)", presets: ETH_PRESETS,
            },
        }
    }
    pub const fn id(self) -> &'static str { self.meta().id }
    pub const fn chain_id(self) -> u64 { self.meta().chain_id }
    pub const fn network_id(self) -> PaymentNetworkId { self.meta().network }
    pub const fn chain_name(self) -> &'static str { self.meta().chain_name }
    pub const fn symbol(self) -> &'static str { self.meta().symbol }
    pub const fn short_label(self) -> &'static str { self.meta().short_label }
    pub const fn is_stablecoin(self) -> bool { !matches!(self, Self::EthereumEth) }
    pub const fn relay_decimals(self) -> usize { self.meta().relay_decimals }
    pub const fn is_gasless_origin(self) -> bool { matches!(self, Self::BaseUsdc) }
    pub const fn gas_summary(self) -> &'static str { self.meta().gas_summary }
    pub const fn presets(self) -> &'static [&'static str] { self.meta().presets }
    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "arcUSDC" | "arc" | "arc-usdc" => Some(Self::ArcUsdc),
            "baseUSDC" | "base" | "base-usdc" => Some(Self::BaseUsdc),
            "tempoUSDCe" | "tempo" | "tempo-usdce" => Some(Self::TempoUsdce),
            "ethereumETH" | "ethereum" | "eth" | "ethereum-eth" => Some(Self::EthereumEth),
            _ => None,
        }
    }
    pub const fn from_chain_id(chain_id: u64) -> Option<Self> {
        match chain_id {
            5042 => Some(Self::ArcUsdc),
            8453 => Some(Self::BaseUsdc),
            4217 => Some(Self::TempoUsdce),
            1 => Some(Self::EthereumEth),
            _ => None,
        }
    }
    pub fn valid_destinations(self) -> Vec<Self> { Self::ALL.into_iter().filter(|&a| a != self).collect() }
    pub fn parse_atomic_amount(self, input: &str) -> Option<String> {
        let (whole_raw, frac_raw) = split_decimal_input(input, self.is_stablecoin())?;
        let max_frac = if self.is_stablecoin() { 6 } else { self.relay_decimals() };
        if frac_raw.len() > max_frac { return None; }
        let pad_len = self.relay_decimals().checked_sub(frac_raw.len())?;
        let mut combined = String::with_capacity(whole_raw.len() + self.relay_decimals());
        combined.push_str(&whole_raw);
        combined.push_str(&frac_raw);
        combined.extend(std::iter::repeat_n('0', pad_len));
        let stripped = combined.trim_start_matches('0');
        (!stripped.is_empty()).then(|| stripped.to_string())
    }
    pub fn parse_stablecoin_micros(self, input: &str) -> Option<u64> {
        if !self.is_stablecoin() { return None; }
        let (whole_str, frac_str) = split_decimal_input(input, true)?;
        if frac_str.len() > 6 { return None; }
        let whole: u64 = whole_str.parse().ok()?;
        let frac: u64 = format!("{frac_str:0<6}").parse().ok()?;
        let total = whole.checked_mul(1_000_000)?.checked_add(frac)?;
        (total > 0).then_some(total)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BridgeExecutionKind {
    #[serde(rename = "depositAddress")]
    DepositAddress,
    #[serde(rename = "baseEip3009Permit")]
    BaseEip3009Permit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayBasePermitPayload {
    pub to: String,
    pub value: String,
    pub valid_after: u64,
    pub valid_before: u64,
    pub nonce: String,
    pub api: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayBridgeQuote {
    pub request_id: String,
    pub origin_chain_id: u64,
    pub destination_chain_id: u64,
    pub execution_kind: BridgeExecutionKind,
    #[serde(default)]
    pub deposit_address: Option<String>,
    #[serde(default)]
    pub base_permit: Option<RelayBasePermitPayload>,
    pub amount_in_atomic: String,
    pub amount_in_formatted: String,
    pub amount_in_symbol: String,
    pub amount_in_usd: String,
    pub amount_out_formatted: String,
    pub amount_out_symbol: String,
    pub amount_out_usd: String,
    pub relayer_fee_usd: String,
    pub gas_fee_usd: String,
    pub time_estimate_seconds: u64,
}

impl RelayBridgeQuote {
    pub fn origin_asset(&self) -> Option<BridgeAsset> { BridgeAsset::from_chain_id(self.origin_chain_id) }
    pub fn destination_asset(&self) -> Option<BridgeAsset> { BridgeAsset::from_chain_id(self.destination_chain_id) }
    pub fn total_fee_usd(&self) -> f64 { parse_non_negative_f64(&self.relayer_fee_usd) + parse_non_negative_f64(&self.gas_fee_usd) }
    pub fn input_usd(&self) -> f64 { parse_non_negative_f64(&self.amount_in_usd) }
    pub fn output_usd(&self) -> f64 { parse_non_negative_f64(&self.amount_out_usd) }
    pub fn fee_ratio(&self) -> f64 {
        let input = self.input_usd();
        if input <= 0.0 { 1.0 } else { self.total_fee_usd() / input }
    }
}

fn split_decimal_input(input: &str, allow_dollar: bool) -> Option<(String, String)> {
    let mut s = input.trim().to_string();
    if s.starts_with('$') {
        if !allow_dollar { return None; }
        s.remove(0);
    }
    s = s.replace(',', "");
    if s.is_empty() || s.starts_with(['-', '+']) { return None; }
    let mut parts = s.split('.');
    let whole = match parts.next()? { "" => "0", w => w };
    let frac = parts.next().unwrap_or("");
    if parts.next().is_some() || !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit())
    { return None; }
    Some((whole.to_string(), frac.to_string()))
}

fn parse_non_negative_f64(raw: &str) -> f64 { raw.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0) }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayIntentStatus {
    pub request_id: String,
    pub status: String,
    #[serde(default)]
    pub in_tx_hashes: Vec<String>,
    #[serde(default)]
    pub tx_hashes: Vec<String>,
    #[serde(default)]
    pub details: Option<String>,
}

impl RelayIntentStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.to_ascii_lowercase().as_str(), "success" | "failure" | "refund" | "refunded")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayDepositReceipt {
    pub tx_hash: String,
    pub chain_id: u64,
    pub from: String,
    pub to: String,
    pub amount_micros: String,
    #[serde(default)]
    pub confirmed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPermitReceipt {
    pub request_id: String,
    pub status: String,
    pub chain_id: u64,
    pub from: String,
    pub to: String,
    pub amount_micros: String,
}

pub const BAD_QUOTE_WORDS: &str = "This bridge quote can't be used. Get a new quote.";

#[derive(Debug, Clone, PartialEq, Error)]
pub enum CrossRailBridgeViolation {
    #[error("Bridging to other chains is disabled under {}. Switch to Cloud allowed in General to enable bridging.", .0.title())]
    ProfileBlocked(SecurityProfile),
    #[error("Choose two different networks to bridge between.")]
    SameChain(BridgeAsset),
    #[error("Blocked by Spend Guardrails: {} is disabled under Allowed networks.", .0.name())]
    NetworkBlocked(PaymentNetworkId),
    #[error("Enter a recipient address that starts with 0x.")]
    InvalidRecipient,
    #[error("This quote would deliver nothing. Get a new quote.")]
    ZeroOutput,
    #[error("The estimated bridge fee (${fee_usd:.2}) is over Cloak's safety cap of ${cap_usd:.0}.")]
    FeeExceedsHardCap { fee_usd: f64, cap_usd: f64 },
    #[error("The estimated bridge fee ({fee_percent:.1}%) is too high for this amount. Cloak allows {limit_percent:.0}%. Try a larger amount.")]
    FeeRatioTooHigh { fee_percent: f64, limit_percent: f64 },
    #[error("{}", BAD_QUOTE_WORDS)]
    MalformedExecutionTarget(String),
}

pub struct CrossRailBridgePolicy;

impl CrossRailBridgePolicy {
    pub const HARD_MAX_FEE_USD: f64 = 25.0;
    pub const MAX_STANDARD_FEE_RATIO: f64 = 0.15;
    pub const MAX_MICRO_FEE_RATIO: f64 = 0.40;
    pub const MICRO_TRANSFER_THRESHOLD_USD: f64 = 5.0;
    pub fn validate(
        profile: SecurityProfile,
        spend_policy: &SpendPolicy,
        origin: BridgeAsset,
        destination: BridgeAsset,
        recipient: &str,
        quote: &RelayBridgeQuote,
    ) -> Result<(), CrossRailBridgeViolation> {
        use CrossRailBridgeViolation as V;
        let bad = |msg: &str| Err(V::MalformedExecutionTarget(msg.into()));
        if profile != SecurityProfile::PrivateCloud { return Err(V::ProfileBlocked(profile)); }
        if origin == destination { return Err(V::SameChain(origin)); }
        if spend_policy.enabled {
            for asset in [origin, destination] {
                if !spend_policy.allowed_networks.contains(&asset.network_id()) { return Err(V::NetworkBlocked(asset.network_id())); }
            }
        }
        if !is_valid_evm_address(recipient) { return Err(V::InvalidRecipient); }
        if !is_valid_relay_request_id(&quote.request_id) { return bad("invalid Relay requestId"); }
        if quote.origin_chain_id != origin.chain_id() || quote.destination_chain_id != destination.chain_id() {
            return bad("quote chain IDs do not match selected route");
        }
        let out_amount: f64 = quote.amount_out_formatted.trim().parse().unwrap_or(0.0);
        if !out_amount.is_finite() || out_amount <= 0.0 { return Err(V::ZeroOutput); }
        let total_fee = quote.total_fee_usd();
        if total_fee > Self::HARD_MAX_FEE_USD {
            return Err(V::FeeExceedsHardCap { fee_usd: total_fee, cap_usd: Self::HARD_MAX_FEE_USD });
        }
        let input_usd = quote.input_usd();
        if input_usd > 0.0 {
            let max_ratio = if input_usd < Self::MICRO_TRANSFER_THRESHOLD_USD {
                Self::MAX_MICRO_FEE_RATIO
            } else { Self::MAX_STANDARD_FEE_RATIO };
            let ratio = total_fee / input_usd;
            if ratio > max_ratio {
                return Err(V::FeeRatioTooHigh { fee_percent: ratio * 100.0, limit_percent: max_ratio * 100.0 });
            }
        }
        match quote.execution_kind {
            BridgeExecutionKind::DepositAddress => {
                if origin == BridgeAsset::BaseUsdc { return bad("Base USDC must execute via gasless EIP-3009 permit"); }
                let dep = quote.deposit_address.as_deref().ok_or_else(|| V::MalformedExecutionTarget("missing Relay depositAddress".into()))?;
                if !is_valid_evm_address(dep) { return bad("invalid Relay depositAddress"); }
            }
            BridgeExecutionKind::BaseEip3009Permit => {
                if origin != BridgeAsset::BaseUsdc { return bad("EIP-3009 permit is only valid for Base USDC origin"); }
                let permit = quote.base_permit.as_ref().ok_or_else(|| V::MalformedExecutionTarget("missing EIP-3009 permit payload".into()))?;
                if !is_valid_evm_address(&permit.to) { return bad("invalid permit recipient"); }
                if permit.value != quote.amount_in_atomic { return bad("permit amount does not match quoted input"); }
                if !is_valid_bytes32_hex(&permit.nonce) { return bad("invalid EIP-3009 permit nonce"); }
                if permit.valid_before <= permit.valid_after {
                    return bad("EIP-3009 permit validBefore must exceed validAfter");
                }
                let now_unix = Utc::now().timestamp().max(0) as u64;
                if permit.valid_before <= now_unix {
                    return bad("EIP-3009 permit has already expired");
                }
                if permit.api != "swap" && permit.api != "bridge" { return bad("unsupported Relay permit API"); }
            }
        }
        Ok(())
    }
    pub fn privacy_notice(origin: BridgeAsset, destination: BridgeAsset) -> String {
        if origin == BridgeAsset::EthereumEth || destination == BridgeAsset::EthereumEth {
            return "This bridge runs in public through Relay.link. Bridging to or from Ethereum links your wallet addresses where anyone can see. zkAPI's privacy starts once you deposit ETH into zkAPI.".into();
        }
        format!(
            "This bridge runs in public through Relay.link ({} to {}). Anyone can see both wallet addresses.",
            origin.chain_name(),
            destination.chain_name()
        )
    }
    pub fn circle_alternative_note(origin: BridgeAsset, destination: BridgeAsset) -> Option<String> {
        match (origin, destination) {
            (BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc) | (BridgeAsset::BaseUsdc, BridgeAsset::ArcUsdc) => {
                Some("Circle Gateway also moves USDC between Arc and Base.".into())
            }
            (BridgeAsset::ArcUsdc | BridgeAsset::BaseUsdc, BridgeAsset::EthereumEth) => {
                Some("Relay turns your USDC into ETH, so you can fund zkAPI without holding ETH for fees first.".into())
            }
            _ => None,
        }
    }
}

pub fn is_valid_relay_request_id(id: &str) -> bool {
    id.strip_prefix("0x").is_some_and(|body| (8..=128).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_valid_bytes32_hex(value: &str) -> bool {
    value.len() == 66 && value.starts_with("0x") && value.as_bytes()[2..].iter().all(|b| b.is_ascii_hexdigit())
}

fn is_terminal_bridge_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "success" | "succeeded" | "completed" | "failure" | "failed" | "refund" | "refunded" | "cancelled" | "canceled"
    )
}

fn upsert_capped_front<T>(
    list: &mut Vec<T>,
    entry: T,
    max: usize,
    matches_same: impl Fn(&T) -> bool,
    is_terminal: impl Fn(&T) -> bool,
) {
    list.retain(|item| !matches_same(item));
    list.insert(0, entry);
    while list.len() > max {
        if let Some(pos) = list.iter().rposition(&is_terminal) {
            list.remove(pos);
        } else {
            list.pop();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeTransferRecord {
    pub request_id: String,
    pub origin: BridgeAsset,
    pub destination: BridgeAsset,
    pub amount_in_formatted: String,
    pub amount_in_symbol: String,
    pub amount_out_formatted: String,
    pub amount_out_symbol: String,
    pub recipient: String,
    #[serde(default)]
    pub deposit_address: Option<String>,
    #[serde(default)]
    pub origin_tx_hash: Option<String>,
    #[serde(default)]
    pub destination_tx_hash: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub gasless_permit: bool,
}

/// Owner-only persistent journal of recent cross-rail bridge transfers (up to 15 records).
#[derive(Debug, Clone)]
pub struct BridgeTransferJournal { store: FailClosedJsonStore<Vec<BridgeTransferRecord>> }

impl BridgeTransferJournal {
    pub const MAX_RECORDS: usize = 15;
    pub fn in_data_dir(data_dir: &Path) -> Self { Self::open(data_dir.join("wallet").join("bridge-journal.json")) }
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self { store: FailClosedJsonStore::open(path, "Bridge transfer journal") }
    }
    pub fn is_corrupted(&self) -> bool { self.store.is_corrupted() }
    pub fn corruption_error(&self) -> Option<&str> { self.store.corruption_error() }
    pub fn quarantined_backup(&self) -> Option<&Path> { self.store.quarantined_backup() }
    pub fn path(&self) -> &Path { self.store.path() }
    pub fn records(&self) -> &[BridgeTransferRecord] { self.store.data() }
    pub fn get(&self, request_id: &str) -> Option<&BridgeTransferRecord> {
        self.store.data().iter().find(|r| r.request_id == request_id)
    }
    pub fn record(&mut self, entry: BridgeTransferRecord) -> Result<(), StorageError> {
        self.store.mutate_and_persist("bridge journal", |records| {
            let id = entry.request_id.clone();
            upsert_capped_front(records, entry, Self::MAX_RECORDS, |r| r.request_id == id, |r| is_terminal_bridge_status(&r.status));
        })
    }
    pub fn update_status(
        &mut self,
        request_id: &str,
        status: &str,
        origin_tx_hash: Option<String>,
        destination_tx_hash: Option<String>,
    ) -> Result<Option<BridgeTransferRecord>, StorageError> {
        if let Some(existing) = self.get(request_id)
            && is_terminal_bridge_status(&existing.status)
            && !existing.status.eq_ignore_ascii_case(status)
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("cannot transition terminal bridge transfer '{}' from '{}' to '{}'", request_id, existing.status, status),
            )));
        }
        self.store.try_mutate_and_persist("bridge journal", |records| {
            let rec = records.iter_mut().find(|r| r.request_id == request_id)?;
            rec.status = status.to_string();
            if let Some(in_tx) = origin_tx_hash { rec.origin_tx_hash = Some(in_tx); }
            if let Some(out_tx) = destination_tx_hash { rec.destination_tx_hash = Some(out_tx); }
            rec.updated_at = Utc::now();
            Some(rec.clone())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCctpBurn {
    pub burn_tx_hash: String,
    pub recipient: String,
    pub amount_micro_units: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayTransferRecord {
    pub transfer_id: String,
    pub recipient: String,
    pub amount_micro_units: u64,
    pub fee_usdc: Option<String>,
    pub status: String,
    pub mint_tx_hash: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArcBridgeSnapshot {
    pub pending_cctp_burns: Vec<PendingCctpBurn>,
    pub recent_gateway_transfers: Vec<GatewayTransferRecord>,
    #[serde(default)]
    pub claimed_cctp_burn_hashes: Vec<String>,
}

/// Owner-only journal of Arc bridges kept across restarts (up to 10 CCTP burns & 10 Gateway transfers).
#[derive(Debug, Clone)]
pub struct ArcBridgeJournal { store: FailClosedJsonStore<ArcBridgeSnapshot> }

impl ArcBridgeJournal {
    pub const MAX_RECORDS: usize = 10;
    pub const MAX_PENDING_CCTP_BURNS: usize = 128;
    pub const MAX_CLAIMED_CCTP_BURNS: usize = 256;
    pub fn in_data_dir(data_dir: &Path) -> Self { Self::open(data_dir.join("wallet").join("arc-bridge-journal.json")) }
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self { store: FailClosedJsonStore::open(path, "Arc bridge journal") }
    }
    pub fn is_corrupted(&self) -> bool { self.store.is_corrupted() }
    pub fn corruption_error(&self) -> Option<&str> { self.store.corruption_error() }
    pub fn quarantined_backup(&self) -> Option<&Path> { self.store.quarantined_backup() }
    pub fn snapshot(&self) -> &ArcBridgeSnapshot { self.store.data() }
    pub fn cctp_burn(&self, burn_tx_hash: &str) -> Option<&PendingCctpBurn> {
        self.store.data().pending_cctp_burns.iter().find(|b| b.burn_tx_hash.eq_ignore_ascii_case(burn_tx_hash))
    }
    pub fn record_cctp_burn(&mut self, entry: PendingCctpBurn) -> Result<(), StorageError> {
        if self.store.data().pending_cctp_burns.len() >= Self::MAX_PENDING_CCTP_BURNS
            && !self.store.data().pending_cctp_burns.iter().any(|b| b.burn_tx_hash.eq_ignore_ascii_case(&entry.burn_tx_hash))
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "too many pending CCTP burns; claim existing burns before recording more",
            )));
        }
        self.store.mutate_and_persist("arc bridge journal", |snap| {
            let hash = entry.burn_tx_hash.clone();
            if snap.claimed_cctp_burn_hashes.iter().any(|h| h.eq_ignore_ascii_case(&hash)) { return; }
            snap.pending_cctp_burns.retain(|b| !b.burn_tx_hash.eq_ignore_ascii_case(&hash));
            snap.pending_cctp_burns.insert(0, entry);
        })
    }
    pub fn remove_cctp_burn(&mut self, burn_tx_hash: &str) -> Result<(), StorageError> {
        self.store.mutate_and_persist("arc bridge journal", |snap| {
            snap.pending_cctp_burns.retain(|b| !b.burn_tx_hash.eq_ignore_ascii_case(burn_tx_hash));
            let lower = burn_tx_hash.to_ascii_lowercase();
            if !snap.claimed_cctp_burn_hashes.iter().any(|h| h.eq_ignore_ascii_case(&lower)) {
                snap.claimed_cctp_burn_hashes.push(lower);
                if snap.claimed_cctp_burn_hashes.len() > Self::MAX_CLAIMED_CCTP_BURNS {
                    let excess = snap.claimed_cctp_burn_hashes.len() - Self::MAX_CLAIMED_CCTP_BURNS;
                    snap.claimed_cctp_burn_hashes.drain(0..excess);
                }
            }
        })
    }
    pub fn record_gateway_transfer(&mut self, entry: GatewayTransferRecord) -> Result<(), StorageError> {
        self.store.mutate_and_persist("arc bridge journal", |snap| {
            let id = entry.transfer_id.clone();
            upsert_capped_front(
                &mut snap.recent_gateway_transfers,
                entry,
                Self::MAX_RECORDS,
                |t| t.transfer_id == id,
                |t| is_terminal_bridge_status(&t.status),
            );
        })
    }
    pub fn update_gateway_status(
        &mut self,
        transfer_id: &str,
        status: &str,
        mint_tx_hash: Option<String>,
    ) -> Result<Option<GatewayTransferRecord>, StorageError> {
        if let Some(existing) = self.store.data().recent_gateway_transfers.iter().find(|t| t.transfer_id == transfer_id)
            && is_terminal_bridge_status(&existing.status)
            && !existing.status.eq_ignore_ascii_case(status)
        {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("cannot transition terminal gateway transfer '{}' from '{}' to '{}'", transfer_id, existing.status, status),
            )));
        }
        self.store.try_mutate_and_persist("arc bridge journal", |snap| {
            let rec = snap.recent_gateway_transfers.iter_mut().find(|t| t.transfer_id == transfer_id)?;
            rec.status = status.to_string();
            if let Some(mint) = mint_tx_hash { rec.mint_tx_hash = Some(mint); }
            Some(rec.clone())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChainId { Arc, Base, Tempo, Ethereum }

impl ChainId {
    pub const fn name(self) -> &'static str {
        match self { Self::Arc => "Arc", Self::Base => "Base", Self::Tempo => "Tempo", Self::Ethereum => "Ethereum" }
    }
    pub const fn asset_label(self) -> &'static str {
        match self {
            Self::Arc => "USDC",
            Self::Base => "USDC · Venice",
            Self::Tempo => "USDC.e · Boundless",
            Self::Ethereum => "ETH · zkAPI",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainBalanceRow {
    pub id: ChainId,
    pub name: String,
    pub asset_label: String,
    pub amount_text: String,
    #[serde(default)]
    pub detail_text: Option<String>,
    pub has_balance: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainBalanceInputs {
    pub profile: SecurityProfile,
    pub boundless_deposit_micro_usd: u64,
    pub boundless_wallet_micro_usd: u64,
    pub venice_credit_micro_usd: u64,
    pub venice_wallet_micro_usd: u64,
    pub venice_key_saved: bool,
    pub venice_uses_key: bool,
    pub arc_bridge_micro_usd: u64,
    pub near_key_saved: bool,
    pub zkapi_private_gwei: u64,
    pub zkapi_funding_wei: u128,
}

impl Default for ChainBalanceInputs {
    fn default() -> Self {
        Self {
            profile: SecurityProfile::PrivateCloud,
            boundless_deposit_micro_usd: 0,
            boundless_wallet_micro_usd: 0,
            venice_credit_micro_usd: 0,
            venice_wallet_micro_usd: 0,
            venice_key_saved: false,
            venice_uses_key: false,
            arc_bridge_micro_usd: 0,
            near_key_saved: false,
            zkapi_private_gwei: 0,
            zkapi_funding_wei: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainBalanceSummary {
    pub total_spendable_micro_usd: u64,
    pub total_formatted_usd: String,
    pub total_zkapi_gwei: u64,
    pub total_eth_text: Option<String>,
    pub is_eth_only: bool,
    pub is_low_balance: bool,
    pub exceeds_beta_guidance: bool,
    pub chains: Vec<ChainBalanceRow>,
}

impl ChainBalanceSummary {
    pub fn compute(inputs: &ChainBalanceInputs) -> Self {
        let allow_token = inputs.profile.allows_token_inference();
        let allow_zk = inputs.profile.allows_zkapi();
        let is_private = inputs.profile == SecurityProfile::PrivateCloud;
        let boundless_total = if allow_token {
            inputs.boundless_deposit_micro_usd.saturating_add(inputs.boundless_wallet_micro_usd)
        } else { 0 };
        let venice_total = if allow_token {
            inputs.venice_credit_micro_usd.saturating_add(inputs.venice_wallet_micro_usd)
        } else { 0 };
        let arc_total = if is_private { inputs.arc_bridge_micro_usd } else { 0 };
        let combined_usd = boundless_total.saturating_add(venice_total).saturating_add(arc_total);
        let funding_gwei = u64::try_from(inputs.zkapi_funding_wei / 1_000_000_000).unwrap_or(u64::MAX);
        let combined_zk_gwei = if allow_zk { inputs.zkapi_private_gwei.saturating_add(funding_gwei) } else { 0 };
        let mut chains = Vec::new();
        let mut push_row = |id: ChainId, amount_text: String, detail_text: Option<String>, has_balance: bool| {
            chains.push(ChainBalanceRow {
                id,
                name: id.name().to_string(),
                asset_label: id.asset_label().to_string(),
                amount_text,
                detail_text,
                has_balance,
            });
        };
        if is_private { push_row(ChainId::Arc, Self::format_usd_2dp(arc_total), None, arc_total > 0); }
        if allow_token {
            let base_detail = if inputs.venice_wallet_micro_usd > 0 && inputs.venice_credit_micro_usd > 0 {
                Some(format!(
                    "{} wallet · {} credit",
                    Self::format_usd_2dp(inputs.venice_wallet_micro_usd),
                    Self::format_usd_2dp(inputs.venice_credit_micro_usd)
                ))
            } else if inputs.venice_uses_key && inputs.venice_credit_micro_usd > 0 && inputs.venice_wallet_micro_usd == 0 {
                Some("Venice API credit".into())
            } else { None };
            push_row(ChainId::Base, Self::format_usd_2dp(venice_total), base_detail, venice_total > 0);
            let tempo_detail = (inputs.boundless_wallet_micro_usd > 0 && inputs.boundless_deposit_micro_usd > 0)
                .then(|| {
                    format!(
                        "{} wallet · {} deposit",
                        Self::format_usd_2dp(inputs.boundless_wallet_micro_usd),
                        Self::format_usd_2dp(inputs.boundless_deposit_micro_usd)
                    )
                });
            push_row(ChainId::Tempo, Self::format_usd_2dp(boundless_total), tempo_detail, boundless_total > 0);
        }
        if allow_zk {
            let eth_detail = (funding_gwei > 0 && inputs.zkapi_private_gwei > 0).then(|| {
                format!(
                    "{} wallet · {} private",
                    Self::format_eth_gwei(funding_gwei),
                    Self::format_eth_gwei(inputs.zkapi_private_gwei)
                )
            });
            push_row(ChainId::Ethereum, Self::format_eth_gwei(combined_zk_gwei), eth_detail, combined_zk_gwei > 0);
        }
        Self {
            total_spendable_micro_usd: combined_usd,
            total_formatted_usd: Self::format_usd_2dp(combined_usd),
            total_zkapi_gwei: combined_zk_gwei,
            total_eth_text: (combined_zk_gwei > 0).then(|| Self::format_eth_gwei(combined_zk_gwei)),
            is_eth_only: inputs.profile == SecurityProfile::AnonCloud,
            is_low_balance: combined_usd > 0 && combined_usd < 1_000_000,
            exceeds_beta_guidance: combined_usd > 50_000_000,
            chains,
        }
    }
    pub fn format_usd_2dp(micro_usd: u64) -> String {
        if micro_usd > 0 && micro_usd < 10_000 { return "<$0.01".into(); }
        let cents = micro_usd.saturating_add(5_000) / 10_000;
        format!("${}.{:02}", cents / 100, cents % 100)
    }
    pub fn format_eth_gwei(gwei: u64) -> String {
        if gwei > 0 && gwei < 100_000 { return "<0.0001 ETH".into(); }
        let eth = (gwei as f64) / 1_000_000_000.0;
        if eth >= 0.1 { format!("{eth:.3} ETH") } else { format!("{eth:.4} ETH") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RECIP: &str = "0x1111111111111111111111111111111111111111";
    fn sample_deposit_quote(origin: BridgeAsset, dest: BridgeAsset) -> RelayBridgeQuote {
        RelayBridgeQuote {
            request_id: "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581".into(),
            origin_chain_id: origin.chain_id(),
            destination_chain_id: dest.chain_id(),
            execution_kind: BridgeExecutionKind::DepositAddress,
            deposit_address: Some("0xccc88a9d1b4ed6b0eaba998850414b24f1c315be".into()),
            base_permit: None,
            amount_in_atomic: "5000000000000000000".into(),
            amount_in_formatted: "5.00".into(),
            amount_in_symbol: origin.symbol().into(),
            amount_in_usd: "5.00".into(),
            amount_out_formatted: "4.95".into(),
            amount_out_symbol: dest.symbol().into(),
            amount_out_usd: "4.95".into(),
            relayer_fee_usd: "0.04".into(),
            gas_fee_usd: "0.01".into(),
            time_estimate_seconds: 5,
        }
    }
    fn sample_base_permit_quote(dest: BridgeAsset) -> RelayBridgeQuote {
        RelayBridgeQuote {
            origin_chain_id: BridgeAsset::BaseUsdc.chain_id(),
            execution_kind: BridgeExecutionKind::BaseEip3009Permit,
            deposit_address: None,
            base_permit: Some(RelayBasePermitPayload {
                to: "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be".into(),
                value: "5000000".into(),
                valid_after: 0,
                valid_before: 1_900_000_000,
                nonce: "0x3358cef1263c4363cefecc1a130d0677e81b42212fade35c1b43ad93208e8efb".into(),
                api: "swap".into(),
            }),
            amount_in_atomic: "5000000".into(),
            amount_in_symbol: "USDC".into(),
            amount_out_formatted: "4.96".into(),
            amount_out_usd: "4.96".into(),
            gas_fee_usd: "0.00".into(),
            time_estimate_seconds: 4,..sample_deposit_quote(BridgeAsset::BaseUsdc, dest)
        }
    }
    fn sample_transfer(request_id: String, origin: BridgeAsset, destination: BridgeAsset) -> BridgeTransferRecord {
        let now = Utc::now();
        BridgeTransferRecord {
            request_id, origin, destination,
            amount_in_formatted: "5.00".into(), amount_in_symbol: origin.symbol().into(),
            amount_out_formatted: "4.95".into(), amount_out_symbol: destination.symbol().into(),
            recipient: RECIP.into(), deposit_address: None,
            origin_tx_hash: None, destination_tx_hash: None,
            status: "pending".into(), created_at: now, updated_at: now, gasless_permit: false,
        }
    }
    #[test]
    fn bridge_asset_serde_and_atomic_amount_parsing() {
        for (asset, wire) in [
            (BridgeAsset::ArcUsdc, "\"arcUSDC\""),
            (BridgeAsset::BaseUsdc, "\"baseUSDC\""),
            (BridgeAsset::TempoUsdce, "\"tempoUSDCe\""),
            (BridgeAsset::EthereumEth, "\"ethereumETH\""),
        ] { assert_eq!(serde_json::to_string(&asset).unwrap(), wire); }
        assert_eq!(BridgeAsset::ArcUsdc.parse_atomic_amount("$5.25").as_deref(), Some("5250000000000000000"));
        assert_eq!(BridgeAsset::BaseUsdc.parse_atomic_amount("5.25").as_deref(), Some("5250000"));
        assert_eq!(BridgeAsset::TempoUsdce.parse_atomic_amount("1,000.000001").as_deref(), Some("1000000001"));
        assert_eq!(BridgeAsset::EthereumEth.parse_atomic_amount("0.005").as_deref(), Some("5000000000000000"));
        for (a, bad) in [
            (BridgeAsset::ArcUsdc, "0"), (BridgeAsset::ArcUsdc, "0.00"),
            (BridgeAsset::ArcUsdc, "-5"), (BridgeAsset::BaseUsdc, "1.1234567"),
            (BridgeAsset::EthereumEth, "$0.01"),
        ] { assert!(a.parse_atomic_amount(bad).is_none()); }
        assert_eq!(BridgeAsset::ArcUsdc.parse_stablecoin_micros("$12.50"), Some(12_500_000));
        assert_eq!(BridgeAsset::EthereumEth.parse_stablecoin_micros("0.01"), None);
    }
    #[test]
    fn bridge_policy_enforces_all_fail_closed_guardrails() {
        let policy = SpendPolicy::default();
        let quote = sample_deposit_quote(BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce);
        let check = |p, sp: &SpendPolicy, o, d, q: &RelayBridgeQuote| { CrossRailBridgePolicy::validate(p, sp, o, d, RECIP, q) };
        assert!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &quote).is_ok());
        assert_eq!(check(SecurityProfile::LocalOnly, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &quote), Err(CrossRailBridgeViolation::ProfileBlocked(SecurityProfile::LocalOnly)));
        assert_eq!(check(SecurityProfile::AnonCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &quote), Err(CrossRailBridgeViolation::ProfileBlocked(SecurityProfile::AnonCloud)));
        let mut restricted = SpendPolicy::default();
        restricted.allowed_networks.remove(&PaymentNetworkId::Tempo);
        assert_eq!(check(SecurityProfile::PrivateCloud, &restricted, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &quote), Err(CrossRailBridgeViolation::NetworkBlocked(PaymentNetworkId::Tempo)));
        let high_fee = RelayBridgeQuote { amount_in_usd: "500.00".into(), relayer_fee_usd: "26.00".into(), ..quote.clone() };
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &high_fee), Err(CrossRailBridgeViolation::FeeExceedsHardCap { .. })));
        let bad_ratio = RelayBridgeQuote { amount_in_usd: "10.00".into(), relayer_fee_usd: "1.60".into(), ..quote.clone() };
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &bad_ratio), Err(CrossRailBridgeViolation::FeeRatioTooHigh { .. })));
        let micro_ok = RelayBridgeQuote { amount_in_usd: "2.00".into(), relayer_fee_usd: "0.70".into(), gas_fee_usd: "0.00".into(), ..quote.clone() };
        assert!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &micro_ok).is_ok());
        let micro_bad = RelayBridgeQuote { relayer_fee_usd: "0.90".into(), ..micro_ok };
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &micro_bad), Err(CrossRailBridgeViolation::FeeRatioTooHigh { .. })));
        let zero_out = RelayBridgeQuote { amount_out_formatted: "0".into(), ..quote };
        assert_eq!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce, &zero_out), Err(CrossRailBridgeViolation::ZeroOutput));
        let mut permit_quote = sample_base_permit_quote(BridgeAsset::TempoUsdce);
        assert!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::BaseUsdc, BridgeAsset::TempoUsdce, &permit_quote).is_ok());
        permit_quote.base_permit.as_mut().unwrap().value = "9999999".into();
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::BaseUsdc, BridgeAsset::TempoUsdce, &permit_quote), Err(CrossRailBridgeViolation::MalformedExecutionTarget(_))));
        let mut expired_permit = sample_base_permit_quote(BridgeAsset::TempoUsdce);
        expired_permit.base_permit.as_mut().unwrap().valid_before = 1_000;
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::BaseUsdc, BridgeAsset::TempoUsdce, &expired_permit), Err(CrossRailBridgeViolation::MalformedExecutionTarget(_))));
        let mut inverted_permit = sample_base_permit_quote(BridgeAsset::TempoUsdce);
        inverted_permit.base_permit.as_mut().unwrap().valid_after = 2_000_000_000;
        assert!(matches!(check(SecurityProfile::PrivateCloud, &policy, BridgeAsset::BaseUsdc, BridgeAsset::TempoUsdce, &inverted_permit), Err(CrossRailBridgeViolation::MalformedExecutionTarget(_))));
    }
    #[test]
    fn bridge_journal_persists_atomically_and_caps_at_15() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = BridgeTransferJournal::in_data_dir(dir.path());
        for i in 0..18 {
            journal.record(sample_transfer(format!("0x{:064x}", i + 1), BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc)).unwrap();
        }
        assert_eq!(journal.records().len(), BridgeTransferJournal::MAX_RECORDS);
        let newest = format!("0x{:064x}", 18);
        let updated = journal.update_status(&newest, "success", Some("0xaaa".into()), Some("0xbbb".into())).unwrap().unwrap();
        assert_eq!(updated.status, "success");
        assert!(journal.update_status(&newest, "pending", None, None).is_err(), "terminal status must not regress to pending");
        let reloaded = BridgeTransferJournal::in_data_dir(dir.path());
        assert_eq!(reloaded.records().len(), 15);
        assert_eq!(reloaded.get(&newest).unwrap().status, "success");
    }
    #[test]
    fn arc_bridge_journal_keeps_burns_and_gateway_transfers_across_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = ArcBridgeJournal::in_data_dir(dir.path());
        for i in 0..12u64 {
            journal.record_gateway_transfer(GatewayTransferRecord {
                transfer_id: format!("transfer-{i}"), recipient: RECIP.into(),
                amount_micro_units: 5_000_000 + i, fee_usdc: Some("0.02".into()),
                status: "forwarding".into(), mint_tx_hash: None, created_at: Utc::now(),
            }).unwrap();
            journal.record_cctp_burn(PendingCctpBurn {
                burn_tx_hash: format!("0x{:064X}", i + 1), recipient: RECIP.into(),
                amount_micro_units: 2_000_000 + i, created_at: Utc::now(),
            }).unwrap();
        }
        journal.record_cctp_burn(PendingCctpBurn {
            burn_tx_hash: format!("0x{:064x}", 12), recipient: String::new(),
            amount_micro_units: 0, created_at: Utc::now(),
        }).unwrap();
        let updated = journal.update_gateway_status("transfer-11", "completed", Some(format!("0x{:064x}", 99))).unwrap().unwrap();
        assert_eq!(updated.amount_micro_units, 5_000_011);
        assert_eq!(journal.update_gateway_status("transfer-0", "completed", None).unwrap(), None);
        let mut reloaded = ArcBridgeJournal::in_data_dir(dir.path());
        let kept = reloaded.snapshot();
        assert_eq!(kept.recent_gateway_transfers.len(), ArcBridgeJournal::MAX_RECORDS);
        assert_eq!(kept.recent_gateway_transfers[0].transfer_id, "transfer-11");
        assert_eq!(kept.recent_gateway_transfers[0].status, "completed");
        assert_eq!(kept.recent_gateway_transfers[0].mint_tx_hash.as_deref(), Some(format!("0x{:064x}", 99).as_str()));
        assert_eq!(kept.recent_gateway_transfers[9].transfer_id, "transfer-2");
        assert_eq!(kept.pending_cctp_burns.len(), 12);
        assert_eq!(kept.pending_cctp_burns[0].amount_micro_units, 0);
        assert_eq!(kept.pending_cctp_burns[1].amount_micro_units, 2_000_010);
        assert!(reloaded.cctp_burn(&format!("0x{:064x}", 11)).is_some());
        reloaded.remove_cctp_burn(&format!("0x{:064x}", 11)).unwrap();
        // Re-recording an already claimed burn must not resurrect it (NoDoubleClaim).
        reloaded.record_cctp_burn(PendingCctpBurn { burn_tx_hash: format!("0x{:064x}", 11), recipient: RECIP.into(), amount_micro_units: 1, created_at: Utc::now() }).unwrap();
        let after_clear = ArcBridgeJournal::in_data_dir(dir.path());
        assert_eq!(after_clear.snapshot().pending_cctp_burns.len(), 11);
        assert!(after_clear.cctp_burn(&format!("0x{:064X}", 11)).is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("wallet").join("arc-bridge-journal.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
    }
    #[test]
    fn chain_balance_summary_respects_profiles_and_exact_micro_math() {
        let inputs = ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            arc_bridge_micro_usd: 10_000_000, venice_wallet_micro_usd: 2_500_000,
            venice_credit_micro_usd: 1_700_000, boundless_wallet_micro_usd: 500_000,
            boundless_deposit_micro_usd: 300_000, zkapi_private_gwei: 5_000_000,
            zkapi_funding_wei: 3_500_000_000_000_000, ..Default::default()
        };
        let summary = ChainBalanceSummary::compute(&inputs);
        assert_eq!(summary.total_spendable_micro_usd, 15_000_000);
        assert_eq!(summary.total_formatted_usd, "$15.00");
        assert_eq!(summary.total_zkapi_gwei, 8_500_000);
        assert_eq!(summary.total_eth_text.as_deref(), Some("0.0085 ETH"));
        assert!(!summary.is_eth_only && !summary.is_low_balance && !summary.exceeds_beta_guidance);
        assert_eq!(summary.chains.len(), 4);
        assert_eq!(summary.chains[1].detail_text.as_deref(), Some("$2.50 wallet · $1.70 credit"));
        assert_eq!(summary.chains[2].detail_text.as_deref(), Some("$0.50 wallet · $0.30 deposit"));
        assert_eq!(summary.chains[3].detail_text.as_deref(), Some("0.0035 ETH wallet · 0.0050 ETH private"));
        let anon_summary = ChainBalanceSummary::compute(&ChainBalanceInputs { profile: SecurityProfile::AnonCloud, ..inputs.clone() });
        assert!(anon_summary.is_eth_only && anon_summary.total_spendable_micro_usd == 0 && anon_summary.total_formatted_usd == "$0.00");
        assert_eq!(anon_summary.chains.len(), 1);
        assert_eq!(anon_summary.chains[0].id, ChainId::Ethereum);
        assert_eq!(anon_summary.total_eth_text.as_deref(), Some("0.0085 ETH"));
        let local_summary = ChainBalanceSummary::compute(&ChainBalanceInputs { profile: SecurityProfile::LocalOnly, ..inputs });
        assert!(!local_summary.is_eth_only && local_summary.chains.is_empty() && local_summary.total_spendable_micro_usd == 0 && local_summary.total_eth_text.is_none());
        let low = ChainBalanceSummary::compute(&ChainBalanceInputs { arc_bridge_micro_usd: 500_000, ..Default::default() });
        assert!(low.is_low_balance && !low.exceeds_beta_guidance);
        let high = ChainBalanceSummary::compute(&ChainBalanceInputs { arc_bridge_micro_usd: 55_000_000, ..Default::default() });
        assert!(!high.is_low_balance && high.exceeds_beta_guidance);
        let dust = ChainBalanceSummary::compute(&ChainBalanceInputs { arc_bridge_micro_usd: 4_200, zkapi_private_gwei: 25_000, ..Default::default() });
        assert_eq!(dust.total_formatted_usd, "<$0.01");
        assert_eq!(dust.total_eth_text.as_deref(), Some("<0.0001 ETH"));
        let large_eth = ChainBalanceSummary::compute(&ChainBalanceInputs { zkapi_funding_wei: 25_000_000_000_000_000_000u128, ..Default::default() });
        assert_eq!(large_eth.total_zkapi_gwei, 25_000_000_000);
        assert_eq!(large_eth.total_eth_text.as_deref(), Some("25.000 ETH"));
    }
    #[test]
    fn corrupt_bridge_journals_preserve_backup_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let wallet_dir = dir.path().join("wallet");
        std::fs::create_dir_all(&wallet_dir).unwrap();
        let (bridge_path, arc_path) = (wallet_dir.join("bridge-journal.json"), wallet_dir.join("arc-bridge-journal.json"));
        std::fs::write(&bridge_path, b"{truncated-bridge-json").unwrap();
        std::fs::write(&arc_path, b"{truncated-arc-json").unwrap();
        let mut bridge_journal = BridgeTransferJournal::in_data_dir(dir.path());
        assert!(bridge_journal.is_corrupted() && bridge_journal.corruption_error().is_some());
        assert_eq!(std::fs::read(bridge_journal.quarantined_backup().unwrap()).unwrap(), b"{truncated-bridge-json");
        assert!(bridge_journal.record(sample_transfer("0x1111111111".into(), BridgeAsset::BaseUsdc, BridgeAsset::TempoUsdce)).is_err());
        assert_eq!(std::fs::read(&bridge_path).unwrap(), b"{truncated-bridge-json");
        let mut arc_journal = ArcBridgeJournal::in_data_dir(dir.path());
        assert!(arc_journal.is_corrupted() && arc_journal.corruption_error().is_some());
        assert_eq!(std::fs::read(arc_journal.quarantined_backup().unwrap()).unwrap(), b"{truncated-arc-json");
        assert!(arc_journal.record_cctp_burn(PendingCctpBurn {
            burn_tx_hash: format!("0x{:064x}", 1), recipient: RECIP.into(),
            amount_micro_units: 1_000_000, created_at: Utc::now(),
        }).is_err());
        assert!(arc_journal.record_gateway_transfer(GatewayTransferRecord {
            transfer_id: "gw-1".into(), recipient: RECIP.into(), amount_micro_units: 1_000_000,
            fee_usdc: None, status: "pending".into(), mint_tx_hash: None, created_at: Utc::now(),
        }).is_err());
        assert_eq!(std::fs::read(&arc_path).unwrap(), b"{truncated-arc-json");
    }
}
