//! RailOxide Phase 4C: Windows Tauri v2 USB-only Ledger & Trezor hardware-derived
//! custody policy guard, DPAPI `.cloakvault` seed wrapping, and `0zk`-only ephemeral
//! vault sweep + privacy self-audit DTOs & verifiers.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use cloak_core::{make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

use crate::shielded_phase3::to_eip55_checksum;
use crate::wallet_vault::{ShieldedSecret, ShieldedWalletVault, WalletVaultError};

pub const HW_CUSTODY_MODEL: &str = "hardware_derived_software";
pub const HW_DISCLOSURE_SUMMARY: &str = "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing.";
const CUSTODY_META_FILE_NAME: &str = "custody-meta.json";

pub const LEDGER_USB_VID: u16 = 0x2C97;
pub const TREZOR_LEGACY_USB_VID: u16 = 0x534C;
pub const TREZOR_USB_VID: u16 = 0x1209;

pub const MIN_LEDGER_ETH_APP: &str = "1.11.0";
pub const MIN_LEDGER_NANO_S_PLUS: &str = "1.1.0";
pub const MIN_LEDGER_NANO_X: &str = "2.2.3";
pub const MIN_LEDGER_STAX: &str = "1.3.0";
pub const MIN_LEDGER_FLEX: &str = "1.1.0";
pub const MIN_TREZOR_ONE: &str = "1.12.1";
pub const MIN_TREZOR_MODEL_T: &str = "2.6.4";
pub const MIN_TREZOR_SAFE_3: &str = "2.7.0";
pub const MIN_TREZOR_SAFE_5: &str = "2.7.0";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum HardwareCustodyError {
    #[error("{0}")] TransportBlocked(String),
    #[error("{0}")] ModelBlocked(String),
    #[error("{0}")] VersionBlocked(String),
    #[error("{0}")] DisclosureRequired(String),
    #[error("{0}")] InvalidInput(String),
    #[error("{0}")] SweepDestinationRefused(String),
    #[error("Vault error: {0}")] Vault(String),
}
impl From<WalletVaultError> for HardwareCustodyError {
    fn from(err: WalletVaultError) -> Self { Self::Vault(err.to_string()) }
}

pub fn hardware_challenge_message(account_index: u32) -> String {
    format!("Cloak Shielded Wallet Key Derivation v1\nAccount: {account_index}\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys.")
}

pub fn hardware_derivation_path(account_index: u32) -> String {
    format!("m/44'/60'/0'/0/{account_index}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer { pub major: u32, pub minor: u32, pub patch: u32 }

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let mut parts = trimmed.split(['-', '+']).next()?.trim().split('.');
    let (major, minor, patch) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(SemVer { major, minor, patch })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareVendor { Ledger, Trezor }

impl HardwareVendor {
    pub fn as_str(self) -> &'static str { match self { Self::Ledger => "ledger", Self::Trezor => "trezor" } }
    pub fn from_str_strict(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() { "ledger" => Some(Self::Ledger), "trezor" => Some(Self::Trezor), _ => None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareTransport { UsbHid, Bluetooth, Network, Nfc, Unknown }

impl HardwareTransport {
    pub fn as_str(self) -> &'static str {
        match self { Self::UsbHid => "usb_hid", Self::Bluetooth => "bluetooth", Self::Network => "network", Self::Nfc => "nfc", Self::Unknown => "unknown" }
    }
    pub fn parse_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "usb_hid" | "usbhid" | "usb" => Self::UsbHid,
            "bluetooth" | "ble" | "bt" | "bth" => Self::Bluetooth,
            "network" | "tcp" | "udp" | "http" | "https" | "ws" | "wifi" | "bridge" => Self::Network,
            "nfc" => Self::Nfc,
            _ => Self::Unknown,
        }
    }
}

camel_struct!(pub struct HardwareMinimumVersionsDto {
    #[serde(alias = "ledger_ethereum_app")] pub ledger_ethereum_app: String,
    #[serde(alias = "ledger_nano_s_plus")] pub ledger_nano_s_plus: String,
    #[serde(alias = "ledger_nano_x")] pub ledger_nano_x: String,
    #[serde(alias = "ledger_stax")] pub ledger_stax: String,
    #[serde(alias = "ledger_flex")] pub ledger_flex: String,
    #[serde(alias = "trezor_one")] pub trezor_one: String,
    #[serde(alias = "trezor_model_t")] pub trezor_model_t: String,
    #[serde(alias = "trezor_safe_3")] pub trezor_safe_3: String,
    #[serde(alias = "trezor_safe_5")] pub trezor_safe_5: String,
});
impl Default for HardwareMinimumVersionsDto {
    fn default() -> Self {
        Self {
            ledger_ethereum_app: MIN_LEDGER_ETH_APP.into(), ledger_nano_s_plus: MIN_LEDGER_NANO_S_PLUS.into(),
            ledger_nano_x: MIN_LEDGER_NANO_X.into(), ledger_stax: MIN_LEDGER_STAX.into(),
            ledger_flex: MIN_LEDGER_FLEX.into(), trezor_one: MIN_TREZOR_ONE.into(),
            trezor_model_t: MIN_TREZOR_MODEL_T.into(), trezor_safe_3: MIN_TREZOR_SAFE_3.into(),
            trezor_safe_5: MIN_TREZOR_SAFE_5.into(),
        }
    }
}

camel_struct!(pub struct HardwareDeviceDto {
    #[serde(alias = "device_id")] pub device_id: String,
    pub vendor: String, pub model: String, pub transport: String,
    #[serde(default, alias = "firmware_version")] pub firmware_version: Option<String>,
    #[serde(default, alias = "app_version")] pub app_version: Option<String>,
    #[serde(alias = "version_allowed")] pub version_allowed: bool,
    #[serde(default, alias = "block_reason")] pub block_reason: Option<String>,
});

camel_struct!(pub struct HardwareDevicesResponseDto {
    pub status: String,
    #[serde(default)] pub reason: Option<String>,
    #[serde(alias = "engine_supported", default)] pub engine_supported: bool,
    #[serde(alias = "usb_only")] pub usb_only: bool,
    #[serde(alias = "bluetooth_blocked")] pub bluetooth_blocked: bool,
    #[serde(alias = "custody_model")] pub custody_model: String,
    #[serde(alias = "challenge_message")] pub challenge_message: String,
    #[serde(alias = "derivation_path")] pub derivation_path: String,
    #[serde(alias = "minimum_versions")] pub minimum_versions: HardwareMinimumVersionsDto,
    pub devices: Vec<HardwareDeviceDto>,
    #[serde(alias = "disclosure_summary")] pub disclosure_summary: String,
    #[serde(default, alias = "active_custody")] pub active_custody: Option<HardwareCustodyMetadataDto>,
});

/// Custom `Debug` redacts `signature_hex`; `Drop` zeroizes signature material.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDeriveRequestDto {
    pub vendor: String, pub model: String, pub transport: String,
    #[serde(alias = "firmware_version")] pub firmware_version: String,
    #[serde(default, alias = "app_version")] pub app_version: Option<String>,
    #[serde(default, alias = "account_index")] pub account_index: u32,
    #[serde(alias = "device_address")] pub device_address: String,
    #[serde(alias = "signature_hex")] pub signature_hex: String,
    #[serde(alias = "disclosure_acknowledged")] pub disclosure_acknowledged: bool,
}
impl fmt::Debug for HardwareDeriveRequestDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HardwareDeriveRequestDto")
            .field("vendor", &self.vendor).field("model", &self.model).field("transport", &self.transport)
            .field("firmware_version", &self.firmware_version).field("app_version", &self.app_version)
            .field("account_index", &self.account_index).field("device_address", &self.device_address)
            .field("signature_hex", &"<redacted>").field("disclosure_acknowledged", &self.disclosure_acknowledged).finish()
    }
}
impl Drop for HardwareDeriveRequestDto { fn drop(&mut self) { self.signature_hex.zeroize(); } }

camel_struct!(pub struct HardwareCustodyMetadataDto {
    #[serde(alias = "custody_model")] pub custody_model: String,
    pub vendor: String, pub model: String, pub transport: String,
    #[serde(alias = "firmware_version")] pub firmware_version: String,
    #[serde(default, alias = "app_version")] pub app_version: Option<String>,
    #[serde(alias = "account_index")] pub account_index: u32,
    #[serde(alias = "derivation_path")] pub derivation_path: String,
    #[serde(alias = "device_address")] pub device_address: String,
    #[serde(alias = "derived_at_unix")] pub derived_at_unix: i64,
    #[serde(alias = "disclosure_summary")] pub disclosure_summary: String,
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineHardwareDeriveReply {
    pub phrase: String,
    #[serde(alias = "wallet_id", alias = "walletID")] pub wallet_id: String,
    #[serde(alias = "private_address")] pub private_address: String,
    #[serde(alias = "public_address")] pub public_address: String,
    #[serde(default, alias = "custody_model")] pub custody_model: Option<String>,
    #[serde(default, alias = "derivation_path")] pub derivation_path: Option<String>,
    #[serde(default, alias = "disclosure_summary")] pub disclosure_summary: Option<String>,
}
impl Drop for EngineHardwareDeriveReply { fn drop(&mut self) { self.phrase.zeroize(); } }

camel_struct!(pub struct HardwareDeriveResultDto {
    pub wallet_id: String, pub private_address: String, pub public_address: String, pub custody: HardwareCustodyMetadataDto,
});

camel_struct!(pub struct EphemeralVaultStatusDto {
    #[serde(alias = "address_index")] pub address_index: u32,
    #[serde(alias = "ephemeral_address")] pub ephemeral_address: String,
    pub target: String,
    #[serde(alias = "destination_chain_id")] pub destination_chain_id: u64,
    #[serde(alias = "token_symbol")] pub token_symbol: String,
    #[serde(alias = "funded_amount_decimal")] pub funded_amount_decimal: String,
    #[serde(alias = "live_usdc_decimal")] pub live_usdc_decimal: String,
    #[serde(alias = "live_eth_decimal")] pub live_eth_decimal: String,
    #[serde(alias = "funding_tx_hash")] pub funding_tx_hash: String,
    #[serde(default, alias = "destination_deposit_address")] pub destination_deposit_address: Option<String>,
    #[serde(default, alias = "activation_tx_hash")] pub activation_tx_hash: Option<String>,
    #[serde(default, alias = "activation_status")] pub activation_status: Option<String>,
    #[serde(alias = "created_at_unix")] pub created_at_unix: i64,
    pub status: String,
    #[serde(default, alias = "sweep_tx_hash")] pub sweep_tx_hash: Option<String>,
});
camel_struct!(pub struct EphemeralVaultsResponseDto {
    pub status: String, #[serde(default)] pub reason: Option<String>, pub vaults: Vec<EphemeralVaultStatusDto>,
});
camel_struct!(pub struct SweepEphemeralRequestDto {
    #[serde(alias = "address_index")] pub address_index: u32,
    #[serde(default, alias = "destination_private_address")] pub destination_private_address: Option<String>,
});
camel_struct!(pub struct SweepEphemeralResponseDto {
    #[serde(alias = "address_index")] pub address_index: u32,
    #[serde(alias = "ephemeral_address")] pub ephemeral_address: String,
    #[serde(alias = "swept_token_symbol")] pub swept_token_symbol: String,
    #[serde(alias = "swept_amount_decimal")] pub swept_amount_decimal: String,
    #[serde(alias = "destination_private_address")] pub destination_private_address: String,
    #[serde(alias = "tx_hash")] pub tx_hash: String,
    pub status: String,
});

camel_struct!(pub struct PrivacyAuditReportDto {
    #[serde(alias = "chain_id")] pub chain_id: u64,
    #[serde(alias = "audited_at_unix")] pub audited_at_unix: i64,
    #[serde(alias = "state_file_encrypted_v2")] pub state_file_encrypted_v2: bool,
    #[serde(alias = "state_permissions_octal")] pub state_permissions_octal: String,
    #[serde(alias = "opaque_state_filename")] pub opaque_state_filename: bool,
    #[serde(alias = "artifacts_verified_count")] pub artifacts_verified_count: usize,
    #[serde(alias = "artifacts_total_pinned")] pub artifacts_total_pinned: usize,
    #[serde(alias = "tampered_artifact_paths")] pub tampered_artifact_paths: Vec<String>,
    #[serde(alias = "rpc_quorum_count")] pub rpc_quorum_count: usize,
    #[serde(alias = "rpc_quorum_agreed")] pub rpc_quorum_agreed: bool,
    #[serde(alias = "chainlink_live")] pub chainlink_live: bool,
    #[serde(default, alias = "eth_usd_price")] pub eth_usd_price: Option<String>,
    #[serde(default, alias = "usdc_usd_price")] pub usdc_usd_price: Option<String>,
    #[serde(default, alias = "oracle_age_seconds")] pub oracle_age_seconds: Option<i64>,
    #[serde(alias = "poi_posture")] pub poi_posture: String,
    #[serde(alias = "tls_resumption_disabled")] pub tls_resumption_disabled: bool,
    #[serde(alias = "ephemeral_vault_count")] pub ephemeral_vault_count: usize,
    #[serde(alias = "ephemeral_reuse_count")] pub ephemeral_reuse_count: usize,
    #[serde(alias = "main_eoa_collision_count")] pub main_eoa_collision_count: usize,
    #[serde(alias = "consumed_quote_count")] pub consumed_quote_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "crypto_posture")]
    pub crypto_posture: Option<ShieldedCryptoPostureDto>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "network_privacy_inventory")]
    pub network_privacy_inventory: Option<NetworkPrivacyInventoryDto>,
});
camel_struct!(pub struct ShieldedCryptoPostureDto {
    #[serde(alias = "account_authorization")] pub account_authorization: String,
    #[serde(alias = "application_proof_and_wrapper")] pub application_proof_and_wrapper: String,
    #[serde(alias = "privacy_rail_spend_auth")] pub privacy_rail_spend_auth: String,
    #[serde(alias = "note_encryption")] pub note_encryption: String,
    #[serde(alias = "recovery_and_upgrade_authority")] pub recovery_and_upgrade_authority: String,
});
camel_struct!(pub struct NetworkPrivacyInventoryDto {
    #[serde(alias = "tls_resumption_disabled")] pub tls_resumption_disabled: bool,
    #[serde(alias = "zero_witness_egress_guard")] pub zero_witness_egress_guard: bool,
    #[serde(alias = "isolated_tor_request_classes")] pub isolated_tor_request_classes: Vec<String>,
});
camel_struct!(pub struct LeanPcsWhirRequestDto {
    #[serde(alias = "num_variables")] pub num_variables: u8,
    #[serde(default, alias = "synthetic_seed_tag")] pub synthetic_seed_tag: Option<u64>,
    #[serde(default, alias = "witness_classification")] pub witness_classification: Option<String>,
});
camel_struct!(pub struct LeanPcsWhirTelemetryDto {
    #[serde(alias = "profile_id")] pub profile_id: String,
    #[serde(alias = "hiding_mode")] pub hiding_mode: String,
    #[serde(alias = "is_zero_knowledge")] pub is_zero_knowledge: bool,
    #[serde(alias = "num_variables")] pub num_variables: u8,
    #[serde(alias = "committed_words")] pub committed_words: usize,
    #[serde(alias = "claim_wire_bytes")] pub claim_wire_bytes: usize,
    #[serde(alias = "claim_hash_hex")] pub claim_hash_hex: String,
    #[serde(alias = "commit_time_us")] pub commit_time_us: u64,
    #[serde(alias = "open_time_us")] pub open_time_us: u64,
    #[serde(alias = "verify_time_us")] pub verify_time_us: u64,
    #[serde(alias = "stream_elements")] pub stream_elements: usize,
    #[serde(alias = "merkle_batch_count")] pub merkle_batch_count: usize,
    #[serde(alias = "verified_by_upstream_whir")] pub verified_by_upstream_whir: bool,
    #[serde(alias = "peak_rss_bytes")] pub peak_rss_bytes: u64,
    pub warning: String,
});
camel_struct!(pub struct LeanPcsWhirResponseDto {
    pub status: String, #[serde(default)] pub reason: Option<String>, #[serde(default)] pub result: Option<LeanPcsWhirTelemetryDto>,
});
camel_struct!(pub struct PrivacyAuditResponseDto {
    pub status: String, #[serde(default)] pub reason: Option<String>, #[serde(default)] pub report: Option<PrivacyAuditReportDto>,
});

// ---------------------------------------------------------------------------
// USB HID Descriptor & Policy Evaluation Seam
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHidDescriptor {
    pub device_id: String, pub vendor_id: u16, pub product_id: u16, pub transport: HardwareTransport,
    pub product_name: Option<String>, pub firmware_version: Option<String>, pub app_version: Option<String>,
}

pub trait HidDeviceEnumerator: Send + Sync { fn enumerate(&self) -> Vec<RawHidDescriptor>; }

pub fn identify_usb_hardware_wallet(
    vendor_id: u16, product_id: u16, product_name: Option<&str>,
) -> Option<(HardwareVendor, &'static str, Option<&'static str>)> {
    match vendor_id {
        LEDGER_USB_VID => match product_id {
            0x0001 | 0x1000..=0x101F => Some((HardwareVendor::Ledger, "nano_s", Some("Ledger Nano S is end-of-life and blocked fail-closed for Shielded Wallet key derivation. Use Nano S Plus, Nano X (USB-only), Stax, or Flex."))),
            0x0004 | 0x4000..=0x401F => Some((HardwareVendor::Ledger, "nano_x", None)),
            0x0005 | 0x5000..=0x501F => Some((HardwareVendor::Ledger, "nano_s_plus", None)),
            0x0006 | 0x6000..=0x601F => Some((HardwareVendor::Ledger, "stax", None)),
            0x0007 | 0x7000..=0x701F => Some((HardwareVendor::Ledger, "flex", None)),
            _ => None,
        },
        TREZOR_LEGACY_USB_VID if product_id == 0x0001 => Some((HardwareVendor::Trezor, "trezor_one", None)),
        TREZOR_USB_VID => match product_id {
            0x53C0 => Some((HardwareVendor::Trezor, "trezor_bootloader", Some("Trezor is connected in bootloader mode. Reconnect in normal firmware mode."))),
            0x53C1 => {
                let name = product_name.unwrap_or("").to_ascii_lowercase();
                let model = if name.contains("safe 5") { "trezor_safe_5" } else if name.contains("safe 3") { "trezor_safe_3" } else { "trezor_model_t" };
                Some((HardwareVendor::Trezor, model, None))
            }
            _ => None,
        },
        _ => None,
    }
}

pub fn evaluate_hardware_policy(
    vendor: HardwareVendor, model: &str, transport: HardwareTransport,
    firmware_version: Option<&str>, app_version: Option<&str>,
) -> Result<(), HardwareCustodyError> {
    if transport != HardwareTransport::UsbHid {
        return Err(HardwareCustodyError::TransportBlocked(format!(
            "Refused {} transport: Shielded Wallet hardware custody is USB-only (`usb_hid`). Bluetooth/BLE, wireless, NFC, and network bridges are disabled fail-closed. Connect your device directly with a USB cable.",
            transport.as_str()
        )));
    }
    let model_norm = model.trim().to_ascii_lowercase();
    if model_norm == "nano_s" {
        return Err(HardwareCustodyError::ModelBlocked("Ledger Nano S is end-of-life and blocked fail-closed. Upgrade to Nano S Plus, Nano X (USB-only), Stax, or Flex.".into()));
    }
    let min_fw_str = match (vendor, model_norm.as_str()) {
        (HardwareVendor::Ledger, "nano_s_plus") => MIN_LEDGER_NANO_S_PLUS,
        (HardwareVendor::Ledger, "nano_x") => MIN_LEDGER_NANO_X,
        (HardwareVendor::Ledger, "stax") => MIN_LEDGER_STAX,
        (HardwareVendor::Ledger, "flex") => MIN_LEDGER_FLEX,
        (HardwareVendor::Trezor, "trezor_one") => MIN_TREZOR_ONE,
        (HardwareVendor::Trezor, "trezor_model_t") => MIN_TREZOR_MODEL_T,
        (HardwareVendor::Trezor, "trezor_safe_3") => MIN_TREZOR_SAFE_3,
        (HardwareVendor::Trezor, "trezor_safe_5") => MIN_TREZOR_SAFE_5,
        _ => return Err(HardwareCustodyError::ModelBlocked(format!("Unsupported or unrecognized {} hardware model '{}'.", vendor.as_str(), model))),
    };
    let min_fw = parse_semver(min_fw_str).expect("constant semver valid");
    let fw_raw = firmware_version.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
        HardwareCustodyError::VersionBlocked(format!("Device firmware version could not be read. Update {} ({model_norm}) to firmware >= {min_fw_str} before deriving a wallet.", vendor.as_str()))
    })?;
    let fw = parse_semver(fw_raw).ok_or_else(|| {
        HardwareCustodyError::VersionBlocked(format!("Unrecognized firmware version '{fw_raw}'. Update {} ({model_norm}) to firmware >= {min_fw_str}.", vendor.as_str()))
    })?;
    if fw < min_fw {
        return Err(HardwareCustodyError::VersionBlocked(format!("Blocked outdated {} ({model_norm}) firmware {fw_raw}. Minimum allowed firmware is {min_fw_str}; update via the vendor's official USB updater and retry.", vendor.as_str())));
    }
    if vendor == HardwareVendor::Ledger {
        let min_eth_app = parse_semver(MIN_LEDGER_ETH_APP).expect("constant semver valid");
        let app_raw = app_version.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
            HardwareCustodyError::VersionBlocked(format!("Open the Ethereum app (v{MIN_LEDGER_ETH_APP} or newer) on your Ledger over USB before deriving a Shielded Wallet."))
        })?;
        let app = parse_semver(app_raw).ok_or_else(|| {
            HardwareCustodyError::VersionBlocked(format!("Unrecognized Ledger Ethereum app version '{app_raw}'. Update the Ethereum app to >= {MIN_LEDGER_ETH_APP} in Ledger Live over USB."))
        })?;
        if app < min_eth_app {
            return Err(HardwareCustodyError::VersionBlocked(format!("Blocked unsafe Ledger Ethereum app v{app_raw}. Minimum allowed Ethereum app version is v{MIN_LEDGER_ETH_APP}; update the Ethereum app in Ledger Live over USB before signing.")));
        }
    }
    Ok(())
}

pub fn evaluate_hid_descriptor(desc: &RawHidDescriptor) -> Option<HardwareDeviceDto> {
    let (vendor, model, static_block) = identify_usb_hardware_wallet(desc.vendor_id, desc.product_id, desc.product_name.as_deref())?;
    let block_reason = if let Some(msg) = static_block {
        Some(msg.to_string())
    } else if desc.transport != HardwareTransport::UsbHid {
        evaluate_hardware_policy(vendor, model, desc.transport, None, None).err().map(|e| e.to_string())
    } else if desc.firmware_version.is_none() && desc.app_version.is_none() {
        evaluate_hardware_policy(vendor, model, desc.transport, Some("99.99.99"), (vendor == HardwareVendor::Ledger).then_some("99.99.99")).err().map(|e| e.to_string())
    } else {
        evaluate_hardware_policy(vendor, model, desc.transport, desc.firmware_version.as_deref(), desc.app_version.as_deref()).err().map(|e| e.to_string())
    };
    Some(HardwareDeviceDto {
        device_id: desc.device_id.clone(), vendor: vendor.as_str().into(), model: model.into(),
        transport: desc.transport.as_str().into(), firmware_version: desc.firmware_version.clone(),
        app_version: desc.app_version.clone(), version_allowed: block_reason.is_none(), block_reason,
    })
}

pub fn scan_local_hardware_devices(
    enumerator: &dyn HidDeviceEnumerator, account_index: u32, engine_supported: bool,
    reason: Option<String>, active_custody: Option<HardwareCustodyMetadataDto>,
) -> HardwareDevicesResponseDto {
    let devices: Vec<HardwareDeviceDto> = enumerator.enumerate().iter().filter_map(evaluate_hid_descriptor).collect();
    let status = if !engine_supported { "unavailable" } else if devices.is_empty() { "empty" } else { "available" };
    HardwareDevicesResponseDto {
        status: status.into(), reason, engine_supported, usb_only: true, bluetooth_blocked: true,
        custody_model: HW_CUSTODY_MODEL.into(), challenge_message: hardware_challenge_message(account_index),
        derivation_path: hardware_derivation_path(account_index), minimum_versions: HardwareMinimumVersionsDto::default(),
        devices, disclosure_summary: HW_DISCLOSURE_SUMMARY.into(), active_custody,
    }
}

pub fn validate_hardware_derive_request(req: &HardwareDeriveRequestDto) -> Result<(), HardwareCustodyError> {
    if !req.disclosure_acknowledged {
        return Err(HardwareCustodyError::DisclosureRequired("You must acknowledge the hardware-derived software custody disclosure before deriving keys.".into()));
    }
    let vendor = HardwareVendor::from_str_strict(&req.vendor).ok_or_else(|| {
        HardwareCustodyError::ModelBlocked(format!("Unsupported hardware vendor '{}'. Only Ledger and Trezor over USB are supported.", req.vendor))
    })?;
    evaluate_hardware_policy(vendor, &req.model, HardwareTransport::parse_loose(&req.transport), Some(&req.firmware_version), req.app_version.as_deref())?;
    let trimmed_addr = req.device_address.trim();
    let is_zero = trimmed_addr.strip_prefix("0x").or_else(|| trimmed_addr.strip_prefix("0X")).is_some_and(|h| h.bytes().all(|b| b == b'0'));
    if is_zero || to_eip55_checksum(trimmed_addr).as_deref() != Some(trimmed_addr) {
        return Err(HardwareCustodyError::InvalidInput("Device Ethereum address must be a valid EIP-55 checksummed 0x address.".into()));
    }
    let sig = req.signature_hex.trim();
    let sig_hex = sig.strip_prefix("0x").or_else(|| sig.strip_prefix("0X")).unwrap_or(sig);
    if sig_hex.len() != 130 || !sig_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HardwareCustodyError::InvalidInput("Hardware challenge signature must be a 65-byte hex string (130 hex characters).".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Production Windows USB-Only HID Enumerator
// ---------------------------------------------------------------------------

pub struct WindowsUsbHidEnumerator;
impl HidDeviceEnumerator for WindowsUsbHidEnumerator {
    fn enumerate(&self) -> Vec<RawHidDescriptor> {
        #[cfg(windows)] { enumerate_windows_hid_registry() }
        #[cfg(not(windows))] { Vec::new() }
    }
}

#[cfg(any(windows, test))]
pub fn parse_windows_hid_instance_id(instance_key: &str, bus_hint: Option<&str>) -> Option<(u16, u16, HardwareTransport)> {
    let (upper, bus_upper) = (instance_key.to_ascii_uppercase(), bus_hint.unwrap_or("").to_ascii_uppercase());
    let has_any = |needles: &[&str]| needles.iter().any(|n| upper.contains(n) || bus_upper.contains(n));
    let transport = if has_any(&["BTHENUM", "BTHLE", "BLUETOOTH"]) { HardwareTransport::Bluetooth }
        else if has_any(&["NFC"]) { HardwareTransport::Nfc }
        else if upper.contains("TCP") || has_any(&["NET"]) { HardwareTransport::Network }
        else if upper.contains("VID_") && upper.contains("PID_") { HardwareTransport::UsbHid }
        else { HardwareTransport::Unknown };
    let vid_pos = upper.find("VID_")?;
    let pid_pos = upper.find("PID_")?;
    Some((u16::from_str_radix(upper.get(vid_pos + 4..vid_pos + 8)?, 16).ok()?, u16::from_str_radix(upper.get(pid_pos + 4..pid_pos + 8)?, 16).ok()?, transport))
}

#[cfg(windows)]
fn enumerate_windows_hid_registry() -> Vec<RawHidDescriptor> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW};

    let subkey: Vec<u16> = "SYSTEM\\CurrentControlSet\\Enum\\HID\0".encode_utf16().collect();
    let mut root: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut root) } != ERROR_SUCCESS || root.is_null() {
        return Vec::new();
    }
    let (mut out, mut index) = (Vec::new(), 0u32);
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        if unsafe { RegEnumKeyExW(root, index, name_buf.as_mut_ptr(), &mut name_len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } != ERROR_SUCCESS {
            break;
        }
        index += 1;
        let name = OsString::from_wide(&name_buf[..name_len as usize]).to_string_lossy().into_owned();
        if let Some((vid, pid, transport)) = parse_windows_hid_instance_id(&name, None)
            && matches!(vid, LEDGER_USB_VID | TREZOR_LEGACY_USB_VID | TREZOR_USB_VID)
        {
            out.push(RawHidDescriptor {
                device_id: format!("usb-{vid:04x}-{pid:04x}-{index}"), vendor_id: vid, product_id: pid,
                transport, product_name: Some(name), firmware_version: None, app_version: None,
            });
        }
    }
    unsafe { RegCloseKey(root); }
    out
}

// ---------------------------------------------------------------------------
// Hardware-Derived Seed Wrapping & `0zk`-Only Ephemeral Sweep Guard
// ---------------------------------------------------------------------------

pub fn custody_meta_path(data_dir: &Path) -> PathBuf { data_dir.join("Shielded Wallet").join(CUSTODY_META_FILE_NAME) }

pub fn load_custody_metadata(data_dir: &Path) -> Option<HardwareCustodyMetadataDto> {
    let path = custody_meta_path(data_dir);
    let meta = fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() { return None; }
    serde_json::from_slice(&fs::read(&path).ok()?).ok()
}

pub fn save_custody_metadata(data_dir: &Path, metadata: &HardwareCustodyMetadataDto) -> Result<(), HardwareCustodyError> {
    let ve = |e: Box<dyn std::error::Error>| HardwareCustodyError::Vault(e.to_string());
    make_owner_only_dir(&data_dir.join("Shielded Wallet")).map_err(|e| ve(Box::new(e)))?;
    let path = custody_meta_path(data_dir);
    let encoded = serde_json::to_vec_pretty(metadata).map_err(|e| ve(Box::new(e)))?;
    write_owner_only_atomically(&path, &encoded).map_err(|e| ve(Box::new(e)))?;
    set_owner_only_file_permissions(&path).map_err(|e| ve(Box::new(e)))
}

pub fn clear_custody_metadata(data_dir: &Path) { let _ = fs::remove_file(custody_meta_path(data_dir)); }

pub fn wrap_hardware_derived_seed_in_vault(
    vault: &ShieldedWalletVault, data_dir: &Path, derived_phrase: Zeroizing<String>, metadata: &HardwareCustodyMetadataDto,
) -> Result<(), HardwareCustodyError> {
    vault.add_unique(&ShieldedSecret::normalized_phrase(&derived_phrase)?)?;
    if let Err(err) = save_custody_metadata(data_dir, metadata) {
        let _ = vault.forget_all();
        return Err(err);
    }
    Ok(())
}

/// Enforces that an ephemeral sweep destination is strictly the wallet's own `0zk` address (refuses `0x` EOA).
pub fn validate_sweep_destination_is_0zk(destination: &str, expected_wallet_private_address: &str) -> Result<(), HardwareCustodyError> {
    let (dest, expected) = (destination.trim(), expected_wallet_private_address.trim());
    if dest.is_empty() {
        return Err(HardwareCustodyError::SweepDestinationRefused("Sweep destination is missing. Ephemeral funds may only be swept back to your own 0zk shielded address.".into()));
    }
    if dest.starts_with("0x") || dest.starts_with("0X") {
        return Err(HardwareCustodyError::SweepDestinationRefused("Refusing to sweep ephemeral funds to a public 0x EOA address. Ephemeral vaults may only be swept back into your own 0zk shielded pool.".into()));
    }
    if !dest.starts_with("0zk") || dest.len() < 32 {
        return Err(HardwareCustodyError::SweepDestinationRefused("Refusing invalid sweep destination: expected your RAILGUN 0zk shielded address.".into()));
    }
    if !expected.starts_with("0zk") || dest != expected {
        return Err(HardwareCustodyError::SweepDestinationRefused("Refusing sweep destination that does not match your currently opened 0zk shielded address.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet_vault::VaultProtector;

    struct MockHidEnumerator { descriptors: Vec<RawHidDescriptor> }
    impl HidDeviceEnumerator for MockHidEnumerator { fn enumerate(&self) -> Vec<RawHidDescriptor> { self.descriptors.clone() } }

    struct DeterministicTestProtector;
    impl VaultProtector for DeterministicTestProtector {
        fn cipher_id(&self) -> &'static str { "mock-dpapi-test" }
        fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
            let mut out = Vec::with_capacity(4 + plaintext.len() + entropy.len());
            out.extend_from_slice(&(entropy.len() as u32).to_be_bytes());
            out.extend_from_slice(entropy);
            out.extend_from_slice(plaintext);
            Ok(out)
        }
        fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
            if ciphertext.len() < 4 { return Err("short".into()); }
            let len = u32::from_be_bytes(ciphertext[0..4].try_into().unwrap()) as usize;
            if ciphertext.len() < 4 + len || &ciphertext[4..4 + len] != entropy { return Err("entropy mismatch".into()); }
            Ok(ciphertext[4 + len..].to_vec())
        }
    }

    fn hid(id: &str, vid: u16, pid: u16, transport: HardwareTransport, name: &str, fw: Option<&str>, app: Option<&str>) -> RawHidDescriptor {
        RawHidDescriptor {
            device_id: id.into(), vendor_id: vid, product_id: pid, transport,
            product_name: Some(name.into()), firmware_version: fw.map(Into::into), app_version: app.map(Into::into),
        }
    }

    #[test]
    fn mock_usb_hid_enumerates_allowed_devices_and_blocks_bluetooth_and_eol_models() {
        let enumerator = MockHidEnumerator {
            descriptors: vec![
                hid("usb-ledger-x-1", LEDGER_USB_VID, 0x4011, HardwareTransport::UsbHid, "Ledger Nano X", Some("2.2.4"), Some("1.12.0")),
                hid("ble-ledger-x-2", LEDGER_USB_VID, 0x4011, HardwareTransport::Bluetooth, "Ledger Nano X BLE", Some("2.2.4"), Some("1.12.0")),
                hid("usb-ledger-s-eol", LEDGER_USB_VID, 0x1011, HardwareTransport::UsbHid, "Ledger Nano S", Some("2.1.0"), Some("1.12.0")),
                hid("usb-trezor-safe5", TREZOR_USB_VID, 0x53C1, HardwareTransport::UsbHid, "Trezor Safe 5", Some("2.8.0"), None),
                hid("usb-kbd", 0x046D, 0xC52B, HardwareTransport::UsbHid, "Logitech Receiver", None, None),
            ],
        };
        let resp = scan_local_hardware_devices(&enumerator, 0, true, None, None);
        assert!(resp.usb_only && resp.bluetooth_blocked && resp.custody_model == HW_CUSTODY_MODEL);
        assert_eq!(resp.derivation_path, "m/44'/60'/0'/0/0");
        assert_eq!(resp.devices.len(), 4);
        assert!(resp.devices[0].version_allowed && resp.devices[0].model == "nano_x" && resp.devices[0].transport == "usb_hid");
        assert!(!resp.devices[1].version_allowed && resp.devices[1].block_reason.as_deref().unwrap_or("").contains("USB-only"));
        assert!(!resp.devices[2].version_allowed && resp.devices[2].model == "nano_s" && resp.devices[2].block_reason.as_deref().unwrap_or("").contains("end-of-life"));
        assert!(resp.devices[3].version_allowed && resp.devices[3].model == "trezor_safe_5");
    }

    #[test]
    fn unsafe_ledger_eth_app_and_outdated_firmware_are_refused_fail_closed() {
        let err = evaluate_hardware_policy(HardwareVendor::Ledger, "nano_x", HardwareTransport::UsbHid, Some("2.2.4"), Some("1.10.9")).unwrap_err();
        assert!(matches!(err, HardwareCustodyError::VersionBlocked(_)) && err.to_string().contains("1.11.0"));
        assert!(matches!(evaluate_hardware_policy(HardwareVendor::Ledger, "nano_s_plus", HardwareTransport::UsbHid, Some("1.1.2"), None), Err(HardwareCustodyError::VersionBlocked(_))));
        let old_fw = evaluate_hardware_policy(HardwareVendor::Ledger, "nano_x", HardwareTransport::UsbHid, Some("2.2.2"), Some("1.12.0")).unwrap_err();
        assert!(matches!(old_fw, HardwareCustodyError::VersionBlocked(_)) && old_fw.to_string().contains("2.2.3"));
        assert!(matches!(evaluate_hardware_policy(HardwareVendor::Trezor, "trezor_safe_3", HardwareTransport::UsbHid, Some("2.6.9"), None), Err(HardwareCustodyError::VersionBlocked(_))));
        assert!(matches!(evaluate_hardware_policy(HardwareVendor::Trezor, "trezor_safe_5", HardwareTransport::Network, Some("2.8.0"), None), Err(HardwareCustodyError::TransportBlocked(_))));
        assert!(evaluate_hardware_policy(HardwareVendor::Ledger, "nano_x", HardwareTransport::UsbHid, Some("2.2.3"), Some("1.11.0")).is_ok());
        assert!(evaluate_hardware_policy(HardwareVendor::Trezor, "trezor_safe_3", HardwareTransport::UsbHid, Some("2.7.0"), None).is_ok());
    }

    #[test]
    fn derive_request_requires_disclosure_eip55_and_65_byte_signature_and_redacts_debug() {
        let mut req = HardwareDeriveRequestDto {
            vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(),
            firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()), account_index: 0,
            device_address: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into(),
            signature_hex: format!("0x{}", "ab".repeat(65)), disclosure_acknowledged: false,
        };
        assert!(matches!(validate_hardware_derive_request(&req), Err(HardwareCustodyError::DisclosureRequired(_))));
        req.disclosure_acknowledged = true;
        req.device_address = "0x742d35cc6634c0532925a3b844bc454e4438f44e".into();
        assert!(matches!(validate_hardware_derive_request(&req), Err(HardwareCustodyError::InvalidInput(_))));
        req.device_address = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into();
        assert!(validate_hardware_derive_request(&req).is_ok());
        let dbg = format!("{req:?}");
        assert!(!dbg.contains("abababab") && dbg.contains("<redacted>"));
    }

    #[test]
    fn hardware_derived_seed_wraps_into_dpapi_vault_without_overwriting_and_forgets_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ShieldedWalletVault::with_protector(dir.path(), Box::new(DeterministicTestProtector));
        let meta = HardwareCustodyMetadataDto {
            custody_model: HW_CUSTODY_MODEL.into(), vendor: "ledger".into(), model: "nano_x".into(),
            transport: "usb_hid".into(), firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()),
            account_index: 0, derivation_path: hardware_derivation_path(0),
            device_address: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into(),
            derived_at_unix: 1_764_700_000, disclosure_summary: HW_DISCLOSURE_SUMMARY.into(),
        };
        let phrase = Zeroizing::new("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about".to_string());
        wrap_hardware_derived_seed_in_vault(&vault, dir.path(), phrase.clone(), &meta).unwrap();
        assert!(vault.exists().unwrap());
        assert!(matches!(wrap_hardware_derived_seed_in_vault(&vault, dir.path(), phrase, &meta), Err(HardwareCustodyError::Vault(_))));
        assert!(!fs::read_to_string(custody_meta_path(dir.path())).unwrap().contains("abandon"));
        assert_eq!(load_custody_metadata(dir.path()).as_ref(), Some(&meta));
        clear_custody_metadata(dir.path());
        assert!(load_custody_metadata(dir.path()).is_none());
    }

    #[test]
    fn ephemeral_sweep_refuses_public_eoa_and_foreign_0zk_fail_closed() {
        let own_0zk = "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd";
        let eoa_err = validate_sweep_destination_is_0zk("0x742d35Cc6634C0532925a3b844Bc454e4438f44e", own_0zk).unwrap_err();
        assert!(matches!(eoa_err, HardwareCustodyError::SweepDestinationRefused(_)) && eoa_err.to_string().contains("0x EOA"));
        assert!(matches!(validate_sweep_destination_is_0zk("0zk1qzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", own_0zk), Err(HardwareCustodyError::SweepDestinationRefused(_))));
        assert!(validate_sweep_destination_is_0zk(own_0zk, own_0zk).is_ok());
    }

    #[test]
    fn windows_hid_instance_parser_distinguishes_usb_from_bluetooth() {
        assert_eq!(parse_windows_hid_instance_id("VID_2C97&PID_4011&MI_00", None), Some((LEDGER_USB_VID, 0x4011, HardwareTransport::UsbHid)));
        assert_eq!(parse_windows_hid_instance_id("BTHLEDEVICE\\VID_2C97&PID_4011", None), Some((LEDGER_USB_VID, 0x4011, HardwareTransport::Bluetooth)));
    }

    #[test]
    fn bip44_derivation_path_matches_wallet_engine_for_all_account_indices() {
        assert_eq!(hardware_derivation_path(0), "m/44'/60'/0'/0/0");
        assert_eq!(hardware_derivation_path(1), "m/44'/60'/0'/0/1");
        assert_eq!(hardware_derivation_path(7), "m/44'/60'/0'/0/7");
    }

    #[test]
    fn registry_usb_scan_without_live_firmware_remains_selectable_while_derive_fails_closed() {
        let usb_registry_ledger = hid("win-hid-ledger-x", LEDGER_USB_VID, 0x4011, HardwareTransport::UsbHid, "Ledger Nano X", None, None);
        let dto = evaluate_hid_descriptor(&usb_registry_ledger).expect("ledger detected");
        assert!(dto.version_allowed && dto.block_reason.is_none());
        assert!(!evaluate_hid_descriptor(&RawHidDescriptor { transport: HardwareTransport::Bluetooth, ..usb_registry_ledger.clone() }).unwrap().version_allowed);
        assert!(!evaluate_hid_descriptor(&RawHidDescriptor { product_id: 0x1011, product_name: Some("Ledger Nano S".into()), ..usb_registry_ledger }).unwrap().version_allowed);
        let bad_derive = HardwareDeriveRequestDto {
            vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(),
            firmware_version: String::new(), app_version: None, account_index: 1,
            device_address: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into(),
            signature_hex: format!("0x{}", "ab".repeat(65)), disclosure_acknowledged: true,
        };
        assert!(matches!(validate_hardware_derive_request(&bad_derive), Err(HardwareCustodyError::VersionBlocked(_))));
    }
}
