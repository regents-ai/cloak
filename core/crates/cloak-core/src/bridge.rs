use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::security_profile::SecurityProfile;
use crate::spend_guard::{PaymentNetworkId, SpendPolicy};
use crate::storage::{StorageError, write_owner_only_atomically};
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

impl BridgeAsset {
    pub const ALL: [Self; 4] = [
        Self::ArcUsdc,
        Self::BaseUsdc,
        Self::TempoUsdce,
        Self::EthereumEth,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::ArcUsdc => "arcUSDC",
            Self::BaseUsdc => "baseUSDC",
            Self::TempoUsdce => "tempoUSDCe",
            Self::EthereumEth => "ethereumETH",
        }
    }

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

    pub const fn chain_id(self) -> u64 {
        match self {
            Self::ArcUsdc => 5042,
            Self::BaseUsdc => 8453,
            Self::TempoUsdce => 4217,
            Self::EthereumEth => 1,
        }
    }

    pub const fn network_id(self) -> PaymentNetworkId {
        match self {
            Self::ArcUsdc => PaymentNetworkId::Arc,
            Self::BaseUsdc => PaymentNetworkId::Base,
            Self::TempoUsdce => PaymentNetworkId::Tempo,
            Self::EthereumEth => PaymentNetworkId::Ethereum,
        }
    }

    pub const fn chain_name(self) -> &'static str {
        match self {
            Self::ArcUsdc => "Arc",
            Self::BaseUsdc => "Base",
            Self::TempoUsdce => "Tempo",
            Self::EthereumEth => "Ethereum",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::ArcUsdc | Self::BaseUsdc => "USDC",
            Self::TempoUsdce => "USDC.e",
            Self::EthereumEth => "ETH",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ArcUsdc => "Arc USDC",
            Self::BaseUsdc => "Base USDC",
            Self::TempoUsdce => "Tempo USDC.e",
            Self::EthereumEth => "Ethereum ETH",
        }
    }

    pub const fn is_stablecoin(self) -> bool {
        !matches!(self, Self::EthereumEth)
    }

    /// Precision expected by Relay `/quote/v2`:
    /// - Arc native USDC: 18 decimals
    /// - Base ERC-20 USDC: 6 decimals
    /// - Tempo TIP-20 USDC.e: 6 decimals
    /// - Ethereum native ETH: 18 decimals
    pub const fn relay_decimals(self) -> usize {
        match self {
            Self::ArcUsdc | Self::EthereumEth => 18,
            Self::BaseUsdc | Self::TempoUsdce => 6,
        }
    }

    /// True when Cloak executes from this origin with zero native ETH gas via EIP-3009.
    pub const fn is_gasless_origin(self) -> bool {
        matches!(self, Self::BaseUsdc)
    }

    pub const fn gas_summary(self) -> &'static str {
        match self {
            Self::ArcUsdc => "Gas paid in Arc USDC (~$0.01 reserve kept)",
            Self::BaseUsdc => "Gasless EIP-3009 permit — $0 Base ETH needed",
            Self::TempoUsdce => "Gas paid in Tempo USDC.e (~$0.01 reserve kept)",
            Self::EthereumEth => "Paid via Ethereum ETH Transfer (normal ETH gas)",
        }
    }

    pub const fn presets(self) -> &'static [&'static str] {
        match self {
            Self::EthereumEth => &["0.005", "0.01", "0.02", "0.05"],
            Self::ArcUsdc | Self::BaseUsdc | Self::TempoUsdce => &["1", "5", "10", "25"],
        }
    }

    pub fn valid_destinations(self) -> Vec<Self> {
        Self::ALL.into_iter().filter(|a| *a != self).collect()
    }

    /// Parses a human amount (e.g. `"5"`, `"$12.50"`, `"0.005"`) into an exact base-10
    /// atomic integer string matching `relay_decimals()`.
    ///
    /// Rejects zero, negative, non-ASCII, over-precision, and `$` prefix on ETH.
    pub fn parse_atomic_amount(self, input: &str) -> Option<String> {
        let mut s = input.trim().to_string();
        if s.starts_with('$') {
            if !self.is_stablecoin() {
                return None;
            }
            s.remove(0);
        }
        s = s.replace(',', "");
        if s.is_empty() || s.starts_with('-') || s.starts_with('+') {
            return None;
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() > 2 {
            return None;
        }
        let whole_raw = if parts[0].is_empty() { "0" } else { parts[0] };
        let frac_raw = if parts.len() == 2 { parts[1] } else { "" };
        let max_frac = if self.is_stablecoin() {
            6
        } else {
            self.relay_decimals()
        };
        if frac_raw.len() > max_frac {
            return None;
        }
        if !whole_raw.bytes().all(|b| b.is_ascii_digit())
            || !frac_raw.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let pad_len = self.relay_decimals().checked_sub(frac_raw.len())?;
        let mut combined = String::with_capacity(whole_raw.len() + self.relay_decimals());
        combined.push_str(whole_raw);
        combined.push_str(frac_raw);
        for _ in 0..pad_len {
            combined.push('0');
        }
        let stripped = combined.trim_start_matches('0');
        if stripped.is_empty() {
            return None;
        }
        Some(stripped.to_string())
    }

    /// Parses a human stablecoin USD string into exact 6-decimal integer micro-units (`> 0`).
    /// Returns `None` for ETH or invalid/zero/overflow amounts.
    pub fn parse_stablecoin_micros(self, input: &str) -> Option<u64> {
        if !self.is_stablecoin() {
            return None;
        }
        let mut s = input.trim().to_string();
        if let Some(rest) = s.strip_prefix('$') {
            s = rest.to_string();
        }
        s = s.replace(',', "");
        if s.is_empty() || s.starts_with('-') || s.starts_with('+') {
            return None;
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() > 2 {
            return None;
        }
        let whole_str = if parts[0].is_empty() { "0" } else { parts[0] };
        let frac_str = if parts.len() == 2 { parts[1] } else { "" };
        if frac_str.len() > 6
            || !whole_str.bytes().all(|b| b.is_ascii_digit())
            || !frac_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let whole: u64 = whole_str.parse().ok()?;
        let padded_frac = format!("{frac_str:0<6}");
        let frac: u64 = padded_frac.parse().ok()?;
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
    pub fn origin_asset(&self) -> Option<BridgeAsset> {
        BridgeAsset::from_chain_id(self.origin_chain_id)
    }

    pub fn destination_asset(&self) -> Option<BridgeAsset> {
        BridgeAsset::from_chain_id(self.destination_chain_id)
    }

    pub fn total_fee_usd(&self) -> f64 {
        let relayer = parse_non_negative_f64(&self.relayer_fee_usd);
        let gas = parse_non_negative_f64(&self.gas_fee_usd);
        relayer + gas
    }

    pub fn input_usd(&self) -> f64 {
        parse_non_negative_f64(&self.amount_in_usd)
    }

    pub fn output_usd(&self) -> f64 {
        parse_non_negative_f64(&self.amount_out_usd)
    }

    pub fn fee_ratio(&self) -> f64 {
        let input = self.input_usd();
        if input <= 0.0 {
            return 1.0;
        }
        self.total_fee_usd() / input
    }
}

fn parse_non_negative_f64(raw: &str) -> f64 {
    match raw.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => v,
        _ => 0.0,
    }
}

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
        matches!(
            self.status.to_ascii_lowercase().as_str(),
            "success" | "failure" | "refund" | "refunded"
        )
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
    /// `false` if broadcast succeeded and `tx_hash` was captured, but receipt lookup
    /// timed out over RPC (safe to journal and poll Relay intent status directly).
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

/// Said when a bridge quote can't be used as it came back.
pub const BAD_QUOTE_WORDS: &str = "This bridge quote can't be used. Get a new quote.";

/// Why a bridge was refused, in the Mac's words (`CrossRailBridge.swift`). What was wrong with
/// a quote that can't be used shows in `{:?}`.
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

/// Fail-closed policy enforcing security profile, Spend Guard allowed networks,
/// fee ceilings, and execution-target integrity before any funds move.
pub struct CrossRailBridgePolicy;

impl CrossRailBridgePolicy {
    /// Absolute USD fee cap so a manipulated quote can never drain a wallet via fees.
    pub const HARD_MAX_FEE_USD: f64 = 25.0;
    /// Maximum allowed fee fraction (`15%`) for standard transfers `>= $5.00`.
    pub const MAX_STANDARD_FEE_RATIO: f64 = 0.15;
    /// Maximum allowed fee fraction (`40%`) for micro transfers `< $5.00` (fixed L1/L2 gas floor).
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
        if profile != SecurityProfile::PrivateCloud {
            return Err(CrossRailBridgeViolation::ProfileBlocked(profile));
        }
        if origin == destination {
            return Err(CrossRailBridgeViolation::SameChain(origin));
        }
        if spend_policy.enabled {
            if !spend_policy.allowed_networks.contains(&origin.network_id()) {
                return Err(CrossRailBridgeViolation::NetworkBlocked(
                    origin.network_id(),
                ));
            }
            if !spend_policy
                .allowed_networks
                .contains(&destination.network_id())
            {
                return Err(CrossRailBridgeViolation::NetworkBlocked(
                    destination.network_id(),
                ));
            }
        }
        if !is_valid_evm_address(recipient) {
            return Err(CrossRailBridgeViolation::InvalidRecipient);
        }
        if !is_valid_relay_request_id(&quote.request_id) {
            return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                "invalid Relay requestId".to_string(),
            ));
        }
        if quote.origin_chain_id != origin.chain_id()
            || quote.destination_chain_id != destination.chain_id()
        {
            return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                "quote chain IDs do not match selected route".to_string(),
            ));
        }
        let out_amount: f64 = quote.amount_out_formatted.trim().parse().unwrap_or(0.0);
        if !out_amount.is_finite() || out_amount <= 0.0 {
            return Err(CrossRailBridgeViolation::ZeroOutput);
        }

        let total_fee = quote.total_fee_usd();
        if total_fee > Self::HARD_MAX_FEE_USD {
            return Err(CrossRailBridgeViolation::FeeExceedsHardCap {
                fee_usd: total_fee,
                cap_usd: Self::HARD_MAX_FEE_USD,
            });
        }

        let input_usd = quote.input_usd();
        if input_usd > 0.0 {
            let max_ratio = if input_usd < Self::MICRO_TRANSFER_THRESHOLD_USD {
                Self::MAX_MICRO_FEE_RATIO
            } else {
                Self::MAX_STANDARD_FEE_RATIO
            };
            let ratio = total_fee / input_usd;
            if ratio > max_ratio {
                return Err(CrossRailBridgeViolation::FeeRatioTooHigh {
                    fee_percent: ratio * 100.0,
                    limit_percent: max_ratio * 100.0,
                });
            }
        }

        match quote.execution_kind {
            BridgeExecutionKind::DepositAddress => {
                if origin == BridgeAsset::BaseUsdc {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "Base USDC must execute via gasless EIP-3009 permit".to_string(),
                    ));
                }
                let Some(dep) = quote.deposit_address.as_deref() else {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "missing Relay depositAddress".to_string(),
                    ));
                };
                if !is_valid_evm_address(dep) {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "invalid Relay depositAddress".to_string(),
                    ));
                }
            }
            BridgeExecutionKind::BaseEip3009Permit => {
                if origin != BridgeAsset::BaseUsdc {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "EIP-3009 permit is only valid for Base USDC origin".to_string(),
                    ));
                }
                let Some(permit) = &quote.base_permit else {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "missing EIP-3009 permit payload".to_string(),
                    ));
                };
                if !is_valid_evm_address(&permit.to) {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "invalid permit recipient".to_string(),
                    ));
                }
                if permit.value != quote.amount_in_atomic {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "permit amount does not match quoted input".to_string(),
                    ));
                }
                if !is_valid_bytes32_hex(&permit.nonce) {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "invalid EIP-3009 permit nonce".to_string(),
                    ));
                }
                if permit.api != "swap" && permit.api != "bridge" {
                    return Err(CrossRailBridgeViolation::MalformedExecutionTarget(
                        "unsupported Relay permit API".to_string(),
                    ));
                }
            }
        }

        Ok(())
    }

    pub fn privacy_notice(origin: BridgeAsset, destination: BridgeAsset) -> String {
        if origin == BridgeAsset::EthereumEth || destination == BridgeAsset::EthereumEth {
            return "This bridge runs in public through Relay.link. Bridging to or from Ethereum links your wallet addresses where anyone can see. zkAPI's privacy starts once you deposit ETH into zkAPI.".to_string();
        }
        format!(
            "This bridge runs in public through Relay.link ({} to {}). Anyone can see both wallet addresses.",
            origin.chain_name(),
            destination.chain_name()
        )
    }

    pub fn circle_alternative_note(
        origin: BridgeAsset,
        destination: BridgeAsset,
    ) -> Option<String> {
        match (origin, destination) {
            (BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc)
            | (BridgeAsset::BaseUsdc, BridgeAsset::ArcUsdc) => Some(
                "Circle Gateway also moves USDC between Arc and Base.".to_string(),
            ),
            (BridgeAsset::ArcUsdc, BridgeAsset::EthereumEth)
            | (BridgeAsset::BaseUsdc, BridgeAsset::EthereumEth) => Some(
                "Relay turns your USDC into ETH, so you can fund zkAPI without holding ETH for fees first.".to_string(),
            ),
            _ => None,
        }
    }
}

pub fn is_valid_relay_request_id(id: &str) -> bool {
    let Some(body) = id.strip_prefix("0x") else {
        return false;
    };
    (8..=128).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_bytes32_hex(value: &str) -> bool {
    value.len() == 66
        && value.starts_with("0x")
        && value.as_bytes()[2..].iter().all(|b| b.is_ascii_hexdigit())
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

/// Owner-only persistent journal of recent cross-rail bridge transfers (up to 15 records),
/// stored atomically at `<data_dir>/wallet/bridge-journal.json`.
#[derive(Debug, Clone)]
pub struct BridgeTransferJournal {
    path: PathBuf,
    records: Vec<BridgeTransferRecord>,
    corruption_error: Option<String>,
    quarantined_backup: Option<PathBuf>,
}

impl BridgeTransferJournal {
    pub const MAX_RECORDS: usize = 15;

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::open(data_dir.join("wallet").join("bridge-journal.json"))
    }

    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<BridgeTransferRecord>>(&bytes) {
                Ok(records) => Self {
                    path,
                    records,
                    corruption_error: None,
                    quarantined_backup: None,
                },
                Err(err) => {
                    let backup = quarantine_corrupt_journal(&path, &bytes);
                    let detail = format!(
                        "Bridge transfer journal is unreadable and was kept intact fail-closed ({err})."
                    );
                    Self {
                        path,
                        records: Vec::new(),
                        corruption_error: Some(detail),
                        quarantined_backup: backup,
                    }
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self {
                path,
                records: Vec::new(),
                corruption_error: None,
                quarantined_backup: None,
            },
            Err(err) => Self {
                path,
                records: Vec::new(),
                corruption_error: Some(format!(
                    "Bridge transfer journal could not be read fail-closed ({err})."
                )),
                quarantined_backup: None,
            },
        }
    }

    pub fn is_corrupted(&self) -> bool {
        self.corruption_error.is_some()
    }

    pub fn corruption_error(&self) -> Option<&str> {
        self.corruption_error.as_deref()
    }

    pub fn quarantined_backup(&self) -> Option<&Path> {
        self.quarantined_backup.as_deref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn records(&self) -> &[BridgeTransferRecord] {
        &self.records
    }

    pub fn get(&self, request_id: &str) -> Option<&BridgeTransferRecord> {
        self.records.iter().find(|r| r.request_id == request_id)
    }

    pub fn record(&mut self, entry: BridgeTransferRecord) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        self.records.retain(|r| r.request_id != entry.request_id);
        self.records.insert(0, entry);
        if self.records.len() > Self::MAX_RECORDS {
            self.records.truncate(Self::MAX_RECORDS);
        }
        self.persist()
    }

    pub fn update_status(
        &mut self,
        request_id: &str,
        status: &str,
        origin_tx_hash: Option<String>,
        destination_tx_hash: Option<String>,
    ) -> Result<Option<BridgeTransferRecord>, StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let Some(rec) = self
            .records
            .iter_mut()
            .find(|r| r.request_id == request_id)
        else {
            return Ok(None);
        };
        rec.status = status.to_string();
        if let Some(in_tx) = origin_tx_hash {
            rec.origin_tx_hash = Some(in_tx);
        }
        if let Some(out_tx) = destination_tx_hash {
            rec.destination_tx_hash = Some(out_tx);
        }
        rec.updated_at = Utc::now();
        let cloned = rec.clone();
        self.persist()?;
        Ok(Some(cloned))
    }

    fn persist(&self) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let bytes = serde_json::to_vec_pretty(&self.records)
            .map_err(|e| StorageError::Crypto(format!("failed to serialize bridge journal: {e}")))?;
        write_owner_only_atomically(&self.path, &bytes)?;
        Ok(())
    }
}

/// An Arc to Base CCTP V2 burn still waiting for its Base mint, matching macOS
/// `ArcBridgeJournal.PendingCCTPBurn`. An amount of 0 means the burn was resumed by its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCctpBurn {
    pub burn_tx_hash: String,
    pub recipient: String,
    pub amount_micro_units: u64,
    pub created_at: DateTime<Utc>,
}

/// An Arc to Base Circle Gateway transfer, matching macOS `ArcBridgeJournal.GatewayTransferRecord`.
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
}

/// Owner-only journal of Arc bridges kept across restarts (up to 10 pending CCTP V2 burns and
/// 10 Gateway transfers, newest first), stored atomically at
/// `<data_dir>/wallet/arc-bridge-journal.json` like macOS. It never holds a key.
#[derive(Debug, Clone)]
pub struct ArcBridgeJournal {
    path: PathBuf,
    snapshot: ArcBridgeSnapshot,
    corruption_error: Option<String>,
    quarantined_backup: Option<PathBuf>,
}

impl ArcBridgeJournal {
    pub const MAX_RECORDS: usize = 10;

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::open(data_dir.join("wallet").join("arc-bridge-journal.json"))
    }

    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<ArcBridgeSnapshot>(&bytes) {
                Ok(snapshot) => Self {
                    path,
                    snapshot,
                    corruption_error: None,
                    quarantined_backup: None,
                },
                Err(err) => {
                    let backup = quarantine_corrupt_journal(&path, &bytes);
                    let detail = format!(
                        "Arc bridge journal is unreadable and was kept intact fail-closed ({err})."
                    );
                    Self {
                        path,
                        snapshot: ArcBridgeSnapshot::default(),
                        corruption_error: Some(detail),
                        quarantined_backup: backup,
                    }
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self {
                path,
                snapshot: ArcBridgeSnapshot::default(),
                corruption_error: None,
                quarantined_backup: None,
            },
            Err(err) => Self {
                path,
                snapshot: ArcBridgeSnapshot::default(),
                corruption_error: Some(format!(
                    "Arc bridge journal could not be read fail-closed ({err})."
                )),
                quarantined_backup: None,
            },
        }
    }

    pub fn is_corrupted(&self) -> bool {
        self.corruption_error.is_some()
    }

    pub fn corruption_error(&self) -> Option<&str> {
        self.corruption_error.as_deref()
    }

    pub fn quarantined_backup(&self) -> Option<&Path> {
        self.quarantined_backup.as_deref()
    }

    pub fn snapshot(&self) -> &ArcBridgeSnapshot {
        &self.snapshot
    }

    pub fn cctp_burn(&self, burn_tx_hash: &str) -> Option<&PendingCctpBurn> {
        self.snapshot
            .pending_cctp_burns
            .iter()
            .find(|b| b.burn_tx_hash.eq_ignore_ascii_case(burn_tx_hash))
    }

    pub fn record_cctp_burn(&mut self, entry: PendingCctpBurn) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let burns = &mut self.snapshot.pending_cctp_burns;
        burns.retain(|b| !b.burn_tx_hash.eq_ignore_ascii_case(&entry.burn_tx_hash));
        burns.insert(0, entry);
        burns.truncate(Self::MAX_RECORDS);
        self.persist()
    }

    pub fn remove_cctp_burn(&mut self, burn_tx_hash: &str) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        self.snapshot
            .pending_cctp_burns
            .retain(|b| !b.burn_tx_hash.eq_ignore_ascii_case(burn_tx_hash));
        self.persist()
    }

    pub fn record_gateway_transfer(
        &mut self,
        entry: GatewayTransferRecord,
    ) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let transfers = &mut self.snapshot.recent_gateway_transfers;
        transfers.retain(|t| t.transfer_id != entry.transfer_id);
        transfers.insert(0, entry);
        transfers.truncate(Self::MAX_RECORDS);
        self.persist()
    }

    pub fn update_gateway_status(
        &mut self,
        transfer_id: &str,
        status: &str,
        mint_tx_hash: Option<String>,
    ) -> Result<Option<GatewayTransferRecord>, StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let Some(rec) = self
            .snapshot
            .recent_gateway_transfers
            .iter_mut()
            .find(|t| t.transfer_id == transfer_id)
        else {
            return Ok(None);
        };
        rec.status = status.to_string();
        if let Some(mint) = mint_tx_hash {
            rec.mint_tx_hash = Some(mint);
        }
        let cloned = rec.clone();
        self.persist()?;
        Ok(Some(cloned))
    }

    fn persist(&self) -> Result<(), StorageError> {
        if let Some(ref err) = self.corruption_error {
            return Err(StorageError::Crypto(err.clone()));
        }
        let bytes = serde_json::to_vec_pretty(&self.snapshot).map_err(|e| {
            StorageError::Crypto(format!("failed to serialize arc bridge journal: {e}"))
        })?;
        write_owner_only_atomically(&self.path, &bytes)?;
        Ok(())
    }
}

/// Preserves an unreadable bridge journal file into an owner-only `.corrupt-<unix>.json`
/// backup copy while leaving the original file untouched on disk.
fn quarantine_corrupt_journal(path: &Path, raw: &[u8]) -> Option<PathBuf> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("journal");
    let ts = Utc::now().timestamp().max(0);
    let backup = path.with_file_name(format!("{stem}.corrupt-{ts}.json"));
    write_owner_only_atomically(&backup, raw).ok().map(|()| backup)
}

/// Self-custodial chain identifiers matching macOS `v0.6.4` `UnifiedBalanceSummary.ChainID`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChainId {
    Arc,
    Base,
    Tempo,
    Ethereum,
}

impl ChainId {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Arc => "Arc",
            Self::Base => "Base",
            Self::Tempo => "Tempo",
            Self::Ethereum => "Ethereum",
        }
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

/// Honest non-custodial per-chain wallet balance summary matching macOS `v0.6.4`.
///
/// - Exact integer micro-USD arithmetic (`1 USD = 1_000_000` micro-USD)
/// - Never invents an ETH/USD exchange rate: ETH is displayed distinctly alongside USD total
/// - Strictly respects `SecurityProfile` (`LocalOnly` hides all chains, `AnonCloud` is ETH-only)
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

        let boundless_total = if allow_token {
            inputs
                .boundless_deposit_micro_usd
                .saturating_add(inputs.boundless_wallet_micro_usd)
        } else {
            0
        };
        let venice_total = if allow_token {
            inputs
                .venice_credit_micro_usd
                .saturating_add(inputs.venice_wallet_micro_usd)
        } else {
            0
        };
        let arc_total = if inputs.profile == SecurityProfile::PrivateCloud {
            inputs.arc_bridge_micro_usd
        } else {
            0
        };

        let combined_usd = boundless_total
            .saturating_add(venice_total)
            .saturating_add(arc_total);
        let funding_gwei = u64::try_from(inputs.zkapi_funding_wei / 1_000_000_000).unwrap_or(u64::MAX);
        let combined_zk_gwei = if allow_zk {
            inputs.zkapi_private_gwei.saturating_add(funding_gwei)
        } else {
            0
        };

        let mut chains = Vec::new();
        if inputs.profile == SecurityProfile::PrivateCloud {
            chains.push(ChainBalanceRow {
                id: ChainId::Arc,
                name: ChainId::Arc.name().to_string(),
                asset_label: ChainId::Arc.asset_label().to_string(),
                amount_text: Self::format_usd_2dp(arc_total),
                detail_text: None,
                has_balance: arc_total > 0,
            });
        }
        if allow_token {
            let base_detail =
                if inputs.venice_wallet_micro_usd > 0 && inputs.venice_credit_micro_usd > 0 {
                    Some(format!(
                        "{} wallet · {} credit",
                        Self::format_usd_2dp(inputs.venice_wallet_micro_usd),
                        Self::format_usd_2dp(inputs.venice_credit_micro_usd)
                    ))
                } else if inputs.venice_uses_key
                    && inputs.venice_credit_micro_usd > 0
                    && inputs.venice_wallet_micro_usd == 0
                {
                    Some("Venice API credit".to_string())
                } else {
                    None
                };
            chains.push(ChainBalanceRow {
                id: ChainId::Base,
                name: ChainId::Base.name().to_string(),
                asset_label: ChainId::Base.asset_label().to_string(),
                amount_text: Self::format_usd_2dp(venice_total),
                detail_text: base_detail,
                has_balance: venice_total > 0,
            });

            let tempo_detail =
                if inputs.boundless_wallet_micro_usd > 0 && inputs.boundless_deposit_micro_usd > 0 {
                    Some(format!(
                        "{} wallet · {} deposit",
                        Self::format_usd_2dp(inputs.boundless_wallet_micro_usd),
                        Self::format_usd_2dp(inputs.boundless_deposit_micro_usd)
                    ))
                } else {
                    None
                };
            chains.push(ChainBalanceRow {
                id: ChainId::Tempo,
                name: ChainId::Tempo.name().to_string(),
                asset_label: ChainId::Tempo.asset_label().to_string(),
                amount_text: Self::format_usd_2dp(boundless_total),
                detail_text: tempo_detail,
                has_balance: boundless_total > 0,
            });
        }
        if allow_zk {
            let eth_detail = if funding_gwei > 0 && inputs.zkapi_private_gwei > 0 {
                Some(format!(
                    "{} wallet · {} private",
                    Self::format_eth_gwei(funding_gwei),
                    Self::format_eth_gwei(inputs.zkapi_private_gwei)
                ))
            } else {
                None
            };
            chains.push(ChainBalanceRow {
                id: ChainId::Ethereum,
                name: ChainId::Ethereum.name().to_string(),
                asset_label: ChainId::Ethereum.asset_label().to_string(),
                amount_text: Self::format_eth_gwei(combined_zk_gwei),
                detail_text: eth_detail,
                has_balance: combined_zk_gwei > 0,
            });
        }

        let total_eth_text = (combined_zk_gwei > 0).then(|| Self::format_eth_gwei(combined_zk_gwei));
        Self {
            total_spendable_micro_usd: combined_usd,
            total_formatted_usd: Self::format_usd_2dp(combined_usd),
            total_zkapi_gwei: combined_zk_gwei,
            total_eth_text,
            is_eth_only: inputs.profile == SecurityProfile::AnonCloud,
            is_low_balance: combined_usd > 0 && combined_usd < 1_000_000,
            exceeds_beta_guidance: combined_usd > 50_000_000,
            chains,
        }
    }

    /// Exact integer micro-USD 2-decimal formatter matching `UnifiedBalanceSummary.formatUSD`
    /// (`1_500_000` -> `"$1.50"`, half-up cent rounding, positive dust `< $0.01` -> `"<$0.01"`).
    pub fn format_usd_2dp(micro_usd: u64) -> String {
        if micro_usd > 0 && micro_usd < 10_000 {
            return "<$0.01".to_string();
        }
        let cents = micro_usd.saturating_add(5_000) / 10_000;
        let dollars = cents / 100;
        let rem = cents % 100;
        format!("${dollars}.{rem:02}")
    }

    /// Formats gwei cleanly as ETH (`1_000_000_000` gwei = `1 ETH`), with an honest
    /// positive dust floor (`<0.0001 ETH`) so small non-zero balances never render as `0.0000 ETH`.
    pub fn format_eth_gwei(gwei: u64) -> String {
        if gwei > 0 && gwei < 100_000 {
            return "<0.0001 ETH".to_string();
        }
        let eth = (gwei as f64) / 1_000_000_000.0;
        if eth >= 0.1 {
            format!("{eth:.3} ETH")
        } else {
            format!("{eth:.4} ETH")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_deposit_quote(origin: BridgeAsset, dest: BridgeAsset) -> RelayBridgeQuote {
        RelayBridgeQuote {
            request_id: "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581"
                .to_string(),
            origin_chain_id: origin.chain_id(),
            destination_chain_id: dest.chain_id(),
            execution_kind: BridgeExecutionKind::DepositAddress,
            deposit_address: Some("0xccc88a9d1b4ed6b0eaba998850414b24f1c315be".to_string()),
            base_permit: None,
            amount_in_atomic: "5000000000000000000".to_string(),
            amount_in_formatted: "5.00".to_string(),
            amount_in_symbol: origin.symbol().to_string(),
            amount_in_usd: "5.00".to_string(),
            amount_out_formatted: "4.95".to_string(),
            amount_out_symbol: dest.symbol().to_string(),
            amount_out_usd: "4.95".to_string(),
            relayer_fee_usd: "0.04".to_string(),
            gas_fee_usd: "0.01".to_string(),
            time_estimate_seconds: 5,
        }
    }

    fn sample_base_permit_quote(dest: BridgeAsset) -> RelayBridgeQuote {
        RelayBridgeQuote {
            request_id: "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581"
                .to_string(),
            origin_chain_id: BridgeAsset::BaseUsdc.chain_id(),
            destination_chain_id: dest.chain_id(),
            execution_kind: BridgeExecutionKind::BaseEip3009Permit,
            deposit_address: None,
            base_permit: Some(RelayBasePermitPayload {
                to: "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be".to_string(),
                value: "5000000".to_string(),
                valid_after: 0,
                valid_before: 1_900_000_000,
                nonce: "0x3358cef1263c4363cefecc1a130d0677e81b42212fade35c1b43ad93208e8efb"
                    .to_string(),
                api: "swap".to_string(),
            }),
            amount_in_atomic: "5000000".to_string(),
            amount_in_formatted: "5.00".to_string(),
            amount_in_symbol: "USDC".to_string(),
            amount_in_usd: "5.00".to_string(),
            amount_out_formatted: "4.96".to_string(),
            amount_out_symbol: dest.symbol().to_string(),
            amount_out_usd: "4.96".to_string(),
            relayer_fee_usd: "0.04".to_string(),
            gas_fee_usd: "0.00".to_string(),
            time_estimate_seconds: 4,
        }
    }

    #[test]
    fn bridge_asset_serde_and_atomic_amount_parsing() {
        assert_eq!(
            serde_json::to_string(&BridgeAsset::ArcUsdc).unwrap(),
            "\"arcUSDC\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeAsset::BaseUsdc).unwrap(),
            "\"baseUSDC\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeAsset::TempoUsdce).unwrap(),
            "\"tempoUSDCe\""
        );
        assert_eq!(
            serde_json::to_string(&BridgeAsset::EthereumEth).unwrap(),
            "\"ethereumETH\""
        );

        // Arc USDC pads to 18 decimals while accepting at most 6 fractional digits.
        assert_eq!(
            BridgeAsset::ArcUsdc.parse_atomic_amount("$5.25").as_deref(),
            Some("5250000000000000000")
        );
        assert_eq!(
            BridgeAsset::BaseUsdc.parse_atomic_amount("5.25").as_deref(),
            Some("5250000")
        );
        assert_eq!(
            BridgeAsset::TempoUsdce
                .parse_atomic_amount("1,000.000001")
                .as_deref(),
            Some("1000000001")
        );
        assert_eq!(
            BridgeAsset::EthereumEth
                .parse_atomic_amount("0.005")
                .as_deref(),
            Some("5000000000000000")
        );

        // Reject zero, negative, over-precision, and `$` on ETH.
        assert!(BridgeAsset::ArcUsdc.parse_atomic_amount("0").is_none());
        assert!(BridgeAsset::ArcUsdc.parse_atomic_amount("0.00").is_none());
        assert!(BridgeAsset::ArcUsdc.parse_atomic_amount("-5").is_none());
        assert!(BridgeAsset::BaseUsdc.parse_atomic_amount("1.1234567").is_none());
        assert!(BridgeAsset::EthereumEth.parse_atomic_amount("$0.01").is_none());

        assert_eq!(
            BridgeAsset::ArcUsdc.parse_stablecoin_micros("$12.50"),
            Some(12_500_000)
        );
        assert_eq!(BridgeAsset::EthereumEth.parse_stablecoin_micros("0.01"), None);
    }

    #[test]
    fn bridge_policy_enforces_all_fail_closed_guardrails() {
        let recipient = "0x1111111111111111111111111111111111111111";
        let policy = SpendPolicy::default();
        let quote = sample_deposit_quote(BridgeAsset::ArcUsdc, BridgeAsset::TempoUsdce);

        assert!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &quote,
            )
            .is_ok()
        );

        // Profile restriction: LocalOnly and AnonCloud must fail closed.
        assert_eq!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::LocalOnly,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &quote,
            ),
            Err(CrossRailBridgeViolation::ProfileBlocked(
                SecurityProfile::LocalOnly
            ))
        );
        assert_eq!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::AnonCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &quote,
            ),
            Err(CrossRailBridgeViolation::ProfileBlocked(
                SecurityProfile::AnonCloud
            ))
        );

        // Allowed network enforcement when SpendPolicy is enabled.
        let mut restricted = SpendPolicy::default();
        restricted.allowed_networks.remove(&PaymentNetworkId::Tempo);
        assert_eq!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &restricted,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &quote,
            ),
            Err(CrossRailBridgeViolation::NetworkBlocked(
                PaymentNetworkId::Tempo
            ))
        );

        // Hard $25 fee cap.
        let mut high_fee = quote.clone();
        high_fee.amount_in_usd = "500.00".to_string();
        high_fee.relayer_fee_usd = "26.00".to_string();
        assert!(matches!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &high_fee,
            ),
            Err(CrossRailBridgeViolation::FeeExceedsHardCap { .. })
        ));

        // 15% ratio limit for >= $5 transfers.
        let mut bad_ratio = quote.clone();
        bad_ratio.amount_in_usd = "10.00".to_string();
        bad_ratio.relayer_fee_usd = "1.60".to_string();
        assert!(matches!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &bad_ratio,
            ),
            Err(CrossRailBridgeViolation::FeeRatioTooHigh { .. })
        ));

        // Micro transfers (< $5) permit up to 40% but reject > 40%.
        let mut micro_ok = quote.clone();
        micro_ok.amount_in_usd = "2.00".to_string();
        micro_ok.relayer_fee_usd = "0.70".to_string();
        micro_ok.gas_fee_usd = "0.00".to_string();
        assert!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &micro_ok,
            )
            .is_ok()
        );
        let mut micro_bad = micro_ok;
        micro_bad.relayer_fee_usd = "0.90".to_string();
        assert!(matches!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &micro_bad,
            ),
            Err(CrossRailBridgeViolation::FeeRatioTooHigh { .. })
        ));

        // Zero output rejected.
        let mut zero_out = quote.clone();
        zero_out.amount_out_formatted = "0".to_string();
        assert_eq!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::ArcUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &zero_out,
            ),
            Err(CrossRailBridgeViolation::ZeroOutput)
        );

        // Base permit integrity checks: tampered value fails closed.
        let mut permit_quote = sample_base_permit_quote(BridgeAsset::TempoUsdce);
        assert!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::BaseUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &permit_quote,
            )
            .is_ok()
        );
        permit_quote.base_permit.as_mut().unwrap().value = "9999999".to_string();
        assert!(matches!(
            CrossRailBridgePolicy::validate(
                SecurityProfile::PrivateCloud,
                &policy,
                BridgeAsset::BaseUsdc,
                BridgeAsset::TempoUsdce,
                recipient,
                &permit_quote,
            ),
            Err(CrossRailBridgeViolation::MalformedExecutionTarget(_))
        ));
    }

    #[test]
    fn bridge_journal_persists_atomically_and_caps_at_15() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = BridgeTransferJournal::in_data_dir(dir.path());
        for i in 0..18 {
            let now = Utc::now();
            journal
                .record(BridgeTransferRecord {
                    request_id: format!("0x{:064x}", i + 1),
                    origin: BridgeAsset::ArcUsdc,
                    destination: BridgeAsset::BaseUsdc,
                    amount_in_formatted: "5.00".to_string(),
                    amount_in_symbol: "USDC".to_string(),
                    amount_out_formatted: "4.95".to_string(),
                    amount_out_symbol: "USDC".to_string(),
                    recipient: "0x1111111111111111111111111111111111111111".to_string(),
                    deposit_address: Some("0x2222222222222222222222222222222222222222".to_string()),
                    origin_tx_hash: None,
                    destination_tx_hash: None,
                    status: "pending".to_string(),
                    created_at: now,
                    updated_at: now,
                    gasless_permit: false,
                })
                .unwrap();
        }
        assert_eq!(journal.records().len(), BridgeTransferJournal::MAX_RECORDS);
        let newest = format!("0x{:064x}", 18);
        let updated = journal
            .update_status(
                &newest,
                "success",
                Some("0xaaa".to_string()),
                Some("0xbbb".to_string()),
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.status, "success");

        let reloaded = BridgeTransferJournal::in_data_dir(dir.path());
        assert_eq!(reloaded.records().len(), 15);
        assert_eq!(reloaded.get(&newest).unwrap().status, "success");
    }

    #[test]
    fn arc_bridge_journal_keeps_burns_and_gateway_transfers_across_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = ArcBridgeJournal::in_data_dir(dir.path());
        for i in 0..12u64 {
            journal
                .record_gateway_transfer(GatewayTransferRecord {
                    transfer_id: format!("transfer-{i}"),
                    recipient: "0x1111111111111111111111111111111111111111".to_string(),
                    amount_micro_units: 5_000_000 + i,
                    fee_usdc: Some("0.02".to_string()),
                    status: "forwarding".to_string(),
                    mint_tx_hash: None,
                    created_at: Utc::now(),
                })
                .unwrap();
            journal
                .record_cctp_burn(PendingCctpBurn {
                    burn_tx_hash: format!("0x{:064X}", i + 1),
                    recipient: "0x1111111111111111111111111111111111111111".to_string(),
                    amount_micro_units: 2_000_000 + i,
                    created_at: Utc::now(),
                })
                .unwrap();
        }
        // The same burn told again in another case replaces the old line instead of adding one.
        journal
            .record_cctp_burn(PendingCctpBurn {
                burn_tx_hash: format!("0x{:064x}", 12),
                recipient: String::new(),
                amount_micro_units: 0,
                created_at: Utc::now(),
            })
            .unwrap();
        let updated = journal
            .update_gateway_status("transfer-11", "completed", Some(format!("0x{:064x}", 99)))
            .unwrap()
            .unwrap();
        assert_eq!(updated.amount_micro_units, 5_000_011);
        assert_eq!(journal.update_gateway_status("transfer-0", "completed", None).unwrap(), None);

        let reloaded = ArcBridgeJournal::in_data_dir(dir.path());
        let kept = reloaded.snapshot();
        assert_eq!(kept.recent_gateway_transfers.len(), ArcBridgeJournal::MAX_RECORDS);
        assert_eq!(kept.recent_gateway_transfers[0].transfer_id, "transfer-11");
        assert_eq!(kept.recent_gateway_transfers[0].status, "completed");
        assert_eq!(
            kept.recent_gateway_transfers[0].mint_tx_hash.as_deref(),
            Some(format!("0x{:064x}", 99).as_str())
        );
        assert_eq!(kept.recent_gateway_transfers[9].transfer_id, "transfer-2");
        assert_eq!(kept.pending_cctp_burns.len(), ArcBridgeJournal::MAX_RECORDS);
        assert_eq!(kept.pending_cctp_burns[0].amount_micro_units, 0);
        assert_eq!(kept.pending_cctp_burns[1].amount_micro_units, 2_000_010);
        assert!(reloaded.cctp_burn(&format!("0x{:064x}", 11)).is_some());

        let mut reloaded = reloaded;
        reloaded.remove_cctp_burn(&format!("0x{:064x}", 11)).unwrap();
        let after_clear = ArcBridgeJournal::in_data_dir(dir.path());
        assert_eq!(after_clear.snapshot().pending_cctp_burns.len(), 9);
        assert!(after_clear.cctp_burn(&format!("0x{:064X}", 11)).is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("wallet").join("arc-bridge-journal.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
    }

    #[test]
    fn chain_balance_summary_respects_profiles_and_exact_micro_math() {
        let inputs = ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            arc_bridge_micro_usd: 10_000_000,
            venice_wallet_micro_usd: 2_500_000,
            venice_credit_micro_usd: 1_700_000,
            boundless_wallet_micro_usd: 500_000,
            boundless_deposit_micro_usd: 300_000,
            zkapi_private_gwei: 5_000_000,
            zkapi_funding_wei: 3_500_000_000_000_000,
            ..Default::default()
        };
        let summary = ChainBalanceSummary::compute(&inputs);
        assert_eq!(summary.total_spendable_micro_usd, 15_000_000);
        assert_eq!(summary.total_formatted_usd, "$15.00");
        assert_eq!(summary.total_zkapi_gwei, 8_500_000);
        assert_eq!(summary.total_eth_text.as_deref(), Some("0.0085 ETH"));
        assert!(!summary.is_eth_only);
        assert!(!summary.is_low_balance);
        assert!(!summary.exceeds_beta_guidance);
        assert_eq!(summary.chains.len(), 4);
        assert_eq!(
            summary.chains[1].detail_text.as_deref(),
            Some("$2.50 wallet · $1.70 credit")
        );
        assert_eq!(
            summary.chains[2].detail_text.as_deref(),
            Some("$0.50 wallet · $0.30 deposit")
        );
        assert_eq!(
            summary.chains[3].detail_text.as_deref(),
            Some("0.0035 ETH wallet · 0.0050 ETH private")
        );

        // AnonCloud: ETH-only mode hides Arc/Base/Tempo and excludes their USD totals.
        let mut anon = inputs.clone();
        anon.profile = SecurityProfile::AnonCloud;
        let anon_summary = ChainBalanceSummary::compute(&anon);
        assert!(anon_summary.is_eth_only);
        assert_eq!(anon_summary.total_spendable_micro_usd, 0);
        assert_eq!(anon_summary.total_formatted_usd, "$0.00");
        assert_eq!(anon_summary.chains.len(), 1);
        assert_eq!(anon_summary.chains[0].id, ChainId::Ethereum);
        assert_eq!(anon_summary.total_eth_text.as_deref(), Some("0.0085 ETH"));

        // LocalOnly: zero chains, zero totals.
        let mut local = inputs;
        local.profile = SecurityProfile::LocalOnly;
        let local_summary = ChainBalanceSummary::compute(&local);
        assert!(!local_summary.is_eth_only);
        assert!(local_summary.chains.is_empty());
        assert_eq!(local_summary.total_spendable_micro_usd, 0);
        assert_eq!(local_summary.total_eth_text, None);

        // Low balance (< $1) and beta guidance (> $50) flags.
        let low = ChainBalanceSummary::compute(&ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            arc_bridge_micro_usd: 500_000,
            ..Default::default()
        });
        assert!(low.is_low_balance);
        assert!(!low.exceeds_beta_guidance);

        let high = ChainBalanceSummary::compute(&ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            arc_bridge_micro_usd: 55_000_000,
            ..Default::default()
        });
        assert!(!high.is_low_balance);
        assert!(high.exceeds_beta_guidance);

        // Positive dust floors and > 18.45 ETH (u128 wei) balances never truncate or display as zero.
        let dust = ChainBalanceSummary::compute(&ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            arc_bridge_micro_usd: 4_200,
            zkapi_private_gwei: 25_000,
            ..Default::default()
        });
        assert_eq!(dust.total_formatted_usd, "<$0.01");
        assert_eq!(dust.total_eth_text.as_deref(), Some("<0.0001 ETH"));

        let large_eth = ChainBalanceSummary::compute(&ChainBalanceInputs {
            profile: SecurityProfile::PrivateCloud,
            zkapi_funding_wei: 25_000_000_000_000_000_000u128,
            ..Default::default()
        });
        assert_eq!(large_eth.total_zkapi_gwei, 25_000_000_000);
        assert_eq!(large_eth.total_eth_text.as_deref(), Some("25.000 ETH"));
    }

    #[test]
    fn corrupt_bridge_journals_preserve_backup_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let wallet_dir = dir.path().join("wallet");
        std::fs::create_dir_all(&wallet_dir).unwrap();

        let bridge_path = wallet_dir.join("bridge-journal.json");
        let arc_path = wallet_dir.join("arc-bridge-journal.json");
        std::fs::write(&bridge_path, b"{truncated-bridge-json").unwrap();
        std::fs::write(&arc_path, b"{truncated-arc-json").unwrap();

        let mut bridge_journal = BridgeTransferJournal::in_data_dir(dir.path());
        assert!(bridge_journal.is_corrupted());
        assert!(bridge_journal.corruption_error().is_some());
        let bridge_backup = bridge_journal
            .quarantined_backup()
            .expect("corrupt bridge backup created")
            .to_path_buf();
        assert_eq!(
            std::fs::read(&bridge_backup).unwrap(),
            b"{truncated-bridge-json"
        );
        assert_eq!(
            std::fs::read(&bridge_path).unwrap(),
            b"{truncated-bridge-json",
            "original corrupt bridge file must remain untouched"
        );
        assert!(
            bridge_journal
                .record(BridgeTransferRecord {
                    request_id: "0x1111111111".into(),
                    origin: BridgeAsset::BaseUsdc,
                    destination: BridgeAsset::TempoUsdce,
                    amount_in_formatted: "1.00".into(),
                    amount_in_symbol: "USDC".into(),
                    amount_out_formatted: "0.99".into(),
                    amount_out_symbol: "USDC.e".into(),
                    recipient: "0x1111111111111111111111111111111111111111".into(),
                    deposit_address: None,
                    origin_tx_hash: None,
                    destination_tx_hash: None,
                    status: "pending".into(),
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                    gasless_permit: false,
                })
                .is_err()
        );
        assert_eq!(
            std::fs::read(&bridge_path).unwrap(),
            b"{truncated-bridge-json"
        );

        let mut arc_journal = ArcBridgeJournal::in_data_dir(dir.path());
        assert!(arc_journal.is_corrupted());
        assert!(arc_journal.corruption_error().is_some());
        let arc_backup = arc_journal
            .quarantined_backup()
            .expect("corrupt arc backup created")
            .to_path_buf();
        assert_eq!(std::fs::read(&arc_backup).unwrap(), b"{truncated-arc-json");
        assert!(
            arc_journal
                .record_cctp_burn(PendingCctpBurn {
                    burn_tx_hash: format!("0x{:064x}", 1),
                    recipient: "0x1111111111111111111111111111111111111111".into(),
                    amount_micro_units: 1_000_000,
                    created_at: Utc::now(),
                })
                .is_err()
        );
        assert!(
            arc_journal
                .record_gateway_transfer(GatewayTransferRecord {
                    transfer_id: "gw-1".into(),
                    recipient: "0x1111111111111111111111111111111111111111".into(),
                    amount_micro_units: 1_000_000,
                    fee_usdc: None,
                    status: "pending".into(),
                    mint_tx_hash: None,
                    created_at: Utc::now(),
                })
                .is_err()
        );
        assert_eq!(std::fs::read(&arc_path).unwrap(), b"{truncated-arc-json");
    }
}
