//! RailOxide Phase 4C: USB-only Ledger & Trezor hardware-derived custody policy guard,
//! DPAPI `.cloakvault` seed wrapping, and `0zk`-only ephemeral vault sweep guard.

use std::{fmt, fs, path::{Path, PathBuf}};
use cloak_core::{make_owner_only_dir, write_owner_only_atomically};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
const MIN_LEDGER_ETH_APP: &str = "1.11.0";

const MIN_FW_VERSIONS: &[(HardwareVendor, &str, &str, &str)] = &[
    (HardwareVendor::Ledger, "nano_s_plus", "ledgerNanoSPlus", "1.1.0"), (HardwareVendor::Ledger, "nano_x", "ledgerNanoX", "2.2.3"),
    (HardwareVendor::Ledger, "stax", "ledgerStax", "1.3.0"), (HardwareVendor::Ledger, "flex", "ledgerFlex", "1.1.0"),
    (HardwareVendor::Trezor, "trezor_one", "trezorOne", "1.12.1"), (HardwareVendor::Trezor, "trezor_model_t", "trezorModelT", "2.6.4"),
    (HardwareVendor::Trezor, "trezor_safe_3", "trezorSafe3", "2.7.0"), (HardwareVendor::Trezor, "trezor_safe_5", "trezorSafe5", "2.7.0"),
];
fn default_true() -> bool { true }

pub fn hardware_minimum_versions_json() -> Value {
    let mut map = serde_json::Map::with_capacity(MIN_FW_VERSIONS.len() + 1);
    map.insert("ledgerEthereumApp".into(), MIN_LEDGER_ETH_APP.into());
    for &(_, _, key, ver) in MIN_FW_VERSIONS { map.insert(key.into(), ver.into()); }
    Value::Object(map)
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum HardwareCustodyError {
    #[error("{0}")] TransportBlocked(String), #[error("{0}")] ModelBlocked(String),
    #[error("{0}")] VersionBlocked(String), #[error("{0}")] DisclosureRequired(String),
    #[error("{0}")] InvalidInput(String), #[error("{0}")] SweepDestinationRefused(String),
    #[error("Vault error: {0}")] Vault(String),
}
impl From<WalletVaultError> for HardwareCustodyError { fn from(err: WalletVaultError) -> Self { Self::Vault(err.to_string()) } }

pub fn hardware_challenge_message(account_index: u32) -> String {
    format!("Cloak Shielded Wallet Key Derivation v1\nAccount: {account_index}\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys.")
}
pub fn hardware_derivation_path(account_index: u32) -> String { format!("m/44'/60'/0'/0/{account_index}") }
pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let s = raw.trim();
    let mut p = s.strip_prefix('v').unwrap_or(s).split(['-', '+']).next()?.trim().split('.');
    let ver = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    p.next().is_none().then_some(ver)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareVendor { Ledger, Trezor }
impl HardwareVendor {
    pub fn as_str(self) -> &'static str { match self { Self::Ledger => "ledger", Self::Trezor => "trezor" } }
    pub fn from_str_strict(raw: &str) -> Option<Self> { match raw.trim().to_ascii_lowercase().as_str() { "ledger" => Some(Self::Ledger), "trezor" => Some(Self::Trezor), _ => None } }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareTransport { UsbHid, Bluetooth, Network, Nfc, Unknown }
impl HardwareTransport {
    pub fn as_str(self) -> &'static str { match self { Self::UsbHid => "usb_hid", Self::Bluetooth => "bluetooth", Self::Network => "network", Self::Nfc => "nfc", Self::Unknown => "unknown" } }
    pub fn parse_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "usb_hid" | "usbhid" | "usb" => Self::UsbHid, "bluetooth" | "ble" | "bt" | "bth" => Self::Bluetooth,
            "network" | "tcp" | "udp" | "http" | "https" | "ws" | "wifi" | "bridge" => Self::Network, "nfc" => Self::Nfc, _ => Self::Unknown,
        }
    }
}

camel_struct!(pub struct HardwareDeviceDto {
    pub device_id: String, pub vendor: String, pub model: String, pub transport: String,
    #[serde(default)] pub firmware_version: Option<String>, #[serde(default)] pub app_version: Option<String>,
    pub version_allowed: bool, #[serde(default)] pub version_verified: bool, #[serde(default)] pub block_reason: Option<String>,
});
camel_struct!(pub struct HardwareDevicesResponseDto {
    #[serde(default)] pub status: String, #[serde(default)] pub reason: Option<String>, #[serde(default)] pub engine_supported: bool,
    #[serde(default = "default_true", alias = "usb_only")] pub usb_only: bool, #[serde(default = "default_true", alias = "bluetooth_blocked")] pub bluetooth_blocked: bool,
    #[serde(default, alias = "custody_model")] pub custody_model: String, #[serde(default, alias = "challenge_message")] pub challenge_message: String,
    #[serde(default, alias = "derivation_path")] pub derivation_path: String, #[serde(default, alias = "minimum_versions")] pub minimum_versions: Value,
    #[serde(default)] pub devices: Vec<HardwareDeviceDto>, #[serde(default, alias = "disclosure_summary")] pub disclosure_summary: String,
    #[serde(default)] pub active_custody: Option<HardwareCustodyMetadataDto>,
});
impl HardwareDevicesResponseDto {
    pub fn from_scan(status: &str, reason: Option<String>, engine_supported: bool, account_index: u32, devices: Vec<HardwareDeviceDto>, active_custody: Option<HardwareCustodyMetadataDto>) -> Self {
        Self { status: status.into(), reason, engine_supported, usb_only: true, bluetooth_blocked: true, custody_model: HW_CUSTODY_MODEL.into(), challenge_message: hardware_challenge_message(account_index), derivation_path: hardware_derivation_path(account_index), minimum_versions: hardware_minimum_versions_json(), devices, disclosure_summary: HW_DISCLOSURE_SUMMARY.into(), active_custody }
    }
    pub fn finalize_engine_defaults(&mut self, idx: u32) {
        (self.status, self.reason, self.engine_supported, self.active_custody) = (if self.devices.is_empty() { "empty" } else { "available" }.into(), None, true, None);
        for (field, def) in [(&mut self.custody_model, HW_CUSTODY_MODEL.into()), (&mut self.challenge_message, hardware_challenge_message(idx)), (&mut self.derivation_path, hardware_derivation_path(idx)), (&mut self.disclosure_summary, HW_DISCLOSURE_SUMMARY.into())] {
            if field.trim().is_empty() { *field = def; }
        }
        if self.minimum_versions.is_null() { self.minimum_versions = hardware_minimum_versions_json(); }
    }
}

/// Custom `Debug` redacts `signature_hex`; `Drop` zeroizes signature material.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDeriveRequestDto {
    pub vendor: String, pub model: String, pub transport: String, pub firmware_version: String,
    #[serde(default)] pub app_version: Option<String>, #[serde(default)] pub account_index: u32,
    pub device_address: String, pub signature_hex: String, pub disclosure_acknowledged: bool,
}
impl fmt::Debug for HardwareDeriveRequestDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HardwareDeriveRequestDto").field("vendor", &self.vendor).field("model", &self.model)
            .field("transport", &self.transport).field("firmware_version", &self.firmware_version).field("app_version", &self.app_version)
            .field("account_index", &self.account_index).field("device_address", &self.device_address)
            .field("signature_hex", &"<redacted>").field("disclosure_acknowledged", &self.disclosure_acknowledged).finish()
    }
}
impl Drop for HardwareDeriveRequestDto { fn drop(&mut self) { self.signature_hex.zeroize(); } }

camel_struct!(pub struct HardwareCustodyMetadataDto {
    pub custody_model: String, pub vendor: String, pub model: String, pub transport: String, pub firmware_version: String,
    #[serde(default)] pub app_version: Option<String>, pub account_index: u32, pub derivation_path: String,
    pub device_address: String, pub derived_at_unix: i64, pub disclosure_summary: String,
});
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineHardwareDeriveReply {
    pub phrase: String, #[serde(alias = "walletID")] pub wallet_id: String, pub private_address: String, pub public_address: String,
    #[serde(default)] pub custody_model: Option<String>, #[serde(default)] pub derivation_path: Option<String>, #[serde(default)] pub disclosure_summary: Option<String>,
}
impl Drop for EngineHardwareDeriveReply { fn drop(&mut self) { self.phrase.zeroize(); } }
camel_struct!(pub struct HardwareDeriveResultDto { pub wallet_id: String, pub private_address: String, pub public_address: String, pub custody: HardwareCustodyMetadataDto });
camel_struct!(pub struct SweepEphemeralRequestDto { pub address_index: u32, #[serde(default)] pub destination_private_address: Option<String> });
camel_struct!(pub struct LeanPcsWhirRequestDto { pub num_variables: u8, #[serde(default)] pub synthetic_seed_tag: Option<u64>, #[serde(default)] pub witness_classification: Option<String> });

// --- USB HID Descriptor & Policy Evaluation Seam ---
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHidDescriptor {
    pub device_id: String, pub vendor_id: u16, pub product_id: u16, pub transport: HardwareTransport,
    pub product_name: Option<String>, pub firmware_version: Option<String>, pub app_version: Option<String>,
}
pub trait HidDeviceEnumerator: Send + Sync { fn enumerate(&self) -> Vec<RawHidDescriptor>; }

pub fn identify_usb_hardware_wallet(vid: u16, pid: u16, name: Option<&str>) -> Option<(HardwareVendor, &'static str, Option<&'static str>)> {
    match vid {
        LEDGER_USB_VID => match pid {
            0x0001 | 0x1000..=0x101F => Some((HardwareVendor::Ledger, "nano_s", Some("Ledger Nano S is end-of-life and blocked fail-closed for Shielded Wallet key derivation. Use Nano S Plus, Nano X (USB-only), Stax, or Flex."))),
            0x0004 | 0x4000..=0x401F => Some((HardwareVendor::Ledger, "nano_x", None)),
            0x0005 | 0x5000..=0x501F => Some((HardwareVendor::Ledger, "nano_s_plus", None)),
            0x0006 | 0x6000..=0x601F => Some((HardwareVendor::Ledger, "stax", None)),
            0x0007 | 0x7000..=0x701F => Some((HardwareVendor::Ledger, "flex", None)),
            _ => None,
        },
        TREZOR_LEGACY_USB_VID if pid == 0x0001 => Some((HardwareVendor::Trezor, "trezor_one", None)),
        TREZOR_USB_VID if pid == 0x53C0 => Some((HardwareVendor::Trezor, "trezor_bootloader", Some("Trezor is connected in bootloader mode. Reconnect in normal firmware mode."))),
        TREZOR_USB_VID if pid == 0x53C1 => {
            let n = name.unwrap_or("").to_ascii_lowercase();
            Some((HardwareVendor::Trezor, if n.contains("safe 5") { "trezor_safe_5" } else if n.contains("safe 3") { "trezor_safe_3" } else { "trezor_model_t" }, None))
        }
        _ => None,
    }
}

fn check_min_ver(raw: Option<&str>, min: &str, missing: String, bad_prefix: &str, old_prefix: &str) -> Result<(), HardwareCustodyError> {
    let t = raw.map(str::trim).filter(|s| !s.is_empty()).ok_or(HardwareCustodyError::VersionBlocked(missing))?;
    let parsed = parse_semver(t).ok_or_else(|| HardwareCustodyError::VersionBlocked(format!("{bad_prefix} '{t}'. Update to >= {min}.")))?;
    if parsed < parse_semver(min).expect("const semver") { return Err(HardwareCustodyError::VersionBlocked(format!("{old_prefix} {t}. Minimum allowed version is {min}; update over USB and retry."))); }
    Ok(())
}

pub fn evaluate_hardware_policy(vendor: HardwareVendor, model: &str, transport: HardwareTransport, fw: Option<&str>, app: Option<&str>) -> Result<(), HardwareCustodyError> {
    if transport != HardwareTransport::UsbHid {
        return Err(HardwareCustodyError::TransportBlocked(format!("Refused {} transport: Shielded Wallet hardware custody is USB-only (`usb_hid`). Bluetooth/BLE, wireless, NFC, and network bridges are disabled fail-closed. Connect your device directly with a USB cable.", transport.as_str())));
    }
    let m = model.trim().to_ascii_lowercase();
    if m == "nano_s" { return Err(HardwareCustodyError::ModelBlocked("Ledger Nano S is end-of-life and blocked fail-closed. Upgrade to Nano S Plus, Nano X (USB-only), Stax, or Flex.".into())); }
    let min_fw = MIN_FW_VERSIONS.iter().find(|&&(v, mn, _, _)| v == vendor && mn == m).map(|r| r.3).ok_or_else(|| HardwareCustodyError::ModelBlocked(format!("Unsupported or unrecognized {} hardware model '{model}'.", vendor.as_str())))?;
    let label = format!("{} ({m})", vendor.as_str());
    check_min_ver(fw, min_fw, format!("Device firmware version could not be read. Update {label} to firmware >= {min_fw} before deriving a wallet."), &format!("Unrecognized firmware version for {label}:"), &format!("Blocked outdated {label} firmware"))?;
    if vendor == HardwareVendor::Ledger { check_min_ver(app, MIN_LEDGER_ETH_APP, format!("Open the Ethereum app (v{MIN_LEDGER_ETH_APP} or newer) on your Ledger over USB before deriving a Shielded Wallet."), "Unrecognized Ledger Ethereum app version:", "Blocked unsafe Ledger Ethereum app")?; }
    Ok(())
}

pub fn has_reported_versions(vendor: HardwareVendor, fw: Option<&str>, app: Option<&str>) -> bool {
    let ok = |o: Option<&str>| o.map(str::trim).is_some_and(|s| parse_semver(s).is_some());
    ok(fw) && (vendor != HardwareVendor::Ledger || ok(app))
}
pub fn policy_block_reason(vendor: HardwareVendor, model: &str, transport: HardwareTransport, fw: Option<&str>, app: Option<&str>) -> Option<String> {
    evaluate_hardware_policy(vendor, model, transport, fw, app).err().map(|e| e.to_string())
}

pub fn evaluate_hid_descriptor(desc: &RawHidDescriptor) -> Option<HardwareDeviceDto> {
    let (vendor, model, static_block) = identify_usb_hardware_wallet(desc.vendor_id, desc.product_id, desc.product_name.as_deref())?;
    let version_verified = has_reported_versions(vendor, desc.firmware_version.as_deref(), desc.app_version.as_deref());
    let block_reason = static_block.map(str::to_string).or_else(|| policy_block_reason(vendor, model, desc.transport, desc.firmware_version.as_deref(), desc.app_version.as_deref()));
    Some(HardwareDeviceDto { device_id: desc.device_id.clone(), vendor: vendor.as_str().into(), model: model.into(), transport: desc.transport.as_str().into(), firmware_version: desc.firmware_version.clone(), app_version: desc.app_version.clone(), version_allowed: version_verified && block_reason.is_none(), version_verified, block_reason })
}

pub fn scan_local_hardware_devices(enumerator: &dyn HidDeviceEnumerator, account_index: u32, engine_supported: bool, reason: Option<String>, active_custody: Option<HardwareCustodyMetadataDto>) -> HardwareDevicesResponseDto {
    let devices: Vec<_> = enumerator.enumerate().iter().filter_map(evaluate_hid_descriptor).collect();
    let status = if !engine_supported { "unavailable" } else if devices.is_empty() { "empty" } else { "available" };
    HardwareDevicesResponseDto::from_scan(status, reason, engine_supported, account_index, devices, active_custody)
}

pub fn validate_hardware_derive_request(req: &HardwareDeriveRequestDto) -> Result<(), HardwareCustodyError> {
    if !req.disclosure_acknowledged { return Err(HardwareCustodyError::DisclosureRequired("You must acknowledge the hardware-derived software custody disclosure before deriving keys.".into())); }
    let vendor = HardwareVendor::from_str_strict(&req.vendor).ok_or_else(|| HardwareCustodyError::ModelBlocked(format!("Unsupported hardware vendor '{}'. Only Ledger and Trezor over USB are supported.", req.vendor)))?;
    evaluate_hardware_policy(vendor, &req.model, HardwareTransport::parse_loose(&req.transport), Some(&req.firmware_version), req.app_version.as_deref())?;
    let addr = req.device_address.trim();
    if addr.strip_prefix("0x").or_else(|| addr.strip_prefix("0X")).is_some_and(|h| h.bytes().all(|b| b == b'0')) || to_eip55_checksum(addr).as_deref() != Some(addr) {
        return Err(HardwareCustodyError::InvalidInput("Device Ethereum address must be a valid EIP-55 checksummed 0x address.".into()));
    }
    let sig = req.signature_hex.trim();
    let hex = sig.strip_prefix("0x").or_else(|| sig.strip_prefix("0X")).unwrap_or(sig);
    if hex.len() != 130 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(HardwareCustodyError::InvalidInput("Hardware challenge signature must be a 65-byte hex string (130 hex characters).".into())); }
    Ok(())
}

pub struct WindowsUsbHidEnumerator;
impl HidDeviceEnumerator for WindowsUsbHidEnumerator {
    fn enumerate(&self) -> Vec<RawHidDescriptor> { #[cfg(windows)] { enumerate_windows_hid_registry() } #[cfg(not(windows))] { Vec::new() } }
}

#[cfg(any(windows, test))]
pub fn parse_windows_hid_instance_id(instance_key: &str, bus_hint: Option<&str>) -> Option<(u16, u16, HardwareTransport)> {
    let (u, b) = (instance_key.to_ascii_uppercase(), bus_hint.unwrap_or("").to_ascii_uppercase());
    let has = |ns: &[&str]| ns.iter().any(|n| u.contains(n) || b.contains(n));
    let tr = if has(&["BTHENUM", "BTHLE", "BLUETOOTH"]) { HardwareTransport::Bluetooth } else if has(&["NFC"]) { HardwareTransport::Nfc }
        else if u.contains("TCP") || has(&["NET"]) { HardwareTransport::Network } else if u.contains("VID_") && u.contains("PID_") { HardwareTransport::UsbHid } else { HardwareTransport::Unknown };
    let (vp, pp) = (u.find("VID_")?, u.find("PID_")?);
    Some((u16::from_str_radix(u.get(vp + 4..vp + 8)?, 16).ok()?, u16::from_str_radix(u.get(pp + 4..pp + 8)?, 16).ok()?, tr))
}

#[cfg(windows)]
fn enumerate_windows_hid_registry() -> Vec<RawHidDescriptor> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW}};
    let subkey: Vec<u16> = "SYSTEM\\CurrentControlSet\\Enum\\HID\0".encode_utf16().collect();
    let mut root: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut root) } != ERROR_SUCCESS || root.is_null() { return Vec::new(); }
    let (mut out, mut seen, mut index) = (Vec::new(), std::collections::HashSet::new(), 0u32);
    loop {
        let (mut buf, mut len) = ([0u16; 256], 256u32);
        if unsafe { RegEnumKeyExW(root, index, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } != ERROR_SUCCESS { break; }
        index += 1;
        let name = OsString::from_wide(&buf[..len as usize]).to_string_lossy().into_owned();
        if let Some((vid, pid, transport)) = parse_windows_hid_instance_id(&name, None) && matches!(vid, LEDGER_USB_VID | TREZOR_LEGACY_USB_VID | TREZOR_USB_VID) && seen.insert((vid, pid, transport)) {
            out.push(RawHidDescriptor { device_id: format!("usb-{vid:04x}-{pid:04x}"), vendor_id: vid, product_id: pid, transport, product_name: Some(name), firmware_version: None, app_version: None });
        }
    }
    unsafe { RegCloseKey(root); }
    out
}

pub fn custody_meta_path(data_dir: &Path) -> PathBuf { data_dir.join("Shielded Wallet").join(CUSTODY_META_FILE_NAME) }
pub fn clear_custody_metadata(data_dir: &Path) { let _ = fs::remove_file(custody_meta_path(data_dir)); }
pub fn load_custody_metadata(data_dir: &Path) -> Option<HardwareCustodyMetadataDto> {
    let path = custody_meta_path(data_dir);
    let meta = fs::symlink_metadata(&path).ok()?;
    (!meta.file_type().is_symlink() && meta.is_file()).then(|| serde_json::from_slice(&fs::read(&path).ok()?).ok()).flatten()
}
pub fn save_custody_metadata(data_dir: &Path, metadata: &HardwareCustodyMetadataDto) -> Result<(), HardwareCustodyError> {
    let verr = |e: &dyn fmt::Display| HardwareCustodyError::Vault(e.to_string());
    make_owner_only_dir(&data_dir.join("Shielded Wallet")).map_err(|e| verr(&e))?;
    write_owner_only_atomically(&custody_meta_path(data_dir), &serde_json::to_vec_pretty(metadata).map_err(|e| verr(&e))?).map_err(|e| verr(&e))
}
pub fn wrap_hardware_derived_seed_in_vault(vault: &ShieldedWalletVault, data_dir: &Path, derived_phrase: Zeroizing<String>, metadata: &HardwareCustodyMetadataDto) -> Result<(), HardwareCustodyError> {
    vault.add_unique(&ShieldedSecret::normalized_phrase(&derived_phrase)?)?;
    if let Err(err) = save_custody_metadata(data_dir, metadata) { let _ = vault.forget_all(); return Err(err); }
    Ok(())
}
pub fn validate_sweep_destination_is_0zk(destination: &str, expected_wallet_private_address: &str) -> Result<(), HardwareCustodyError> {
    let (dest, expected) = (destination.trim(), expected_wallet_private_address.trim());
    for (fail, msg) in [
        (dest.is_empty(), "Sweep destination is missing. Ephemeral funds may only be swept back to your own 0zk shielded address."),
        (dest.starts_with("0x") || dest.starts_with("0X"), "Refusing to sweep ephemeral funds to a public 0x EOA address. Ephemeral vaults may only be swept back into your own 0zk shielded pool."),
        (!dest.starts_with("0zk") || dest.len() < 32, "Refusing invalid sweep destination: expected your RAILGUN 0zk shielded address."),
        (!expected.starts_with("0zk") || dest != expected, "Refusing sweep destination that does not match your currently opened 0zk shielded address."),
    ] { if fail { return Err(HardwareCustodyError::SweepDestinationRefused(msg.into())); } }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet_vault::VaultProtector;
    const EIP55_ADDR: &str = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e";

    struct MockHid(Vec<RawHidDescriptor>);
    impl HidDeviceEnumerator for MockHid { fn enumerate(&self) -> Vec<RawHidDescriptor> { self.0.clone() } }
    struct TestProtector;
    impl VaultProtector for TestProtector {
        fn cipher_id(&self) -> &'static str { "mock-dpapi-test" }
        fn protect(&self, pt: &[u8], ent: &[u8]) -> Result<Vec<u8>, String> { Ok([&(ent.len() as u32).to_be_bytes()[..], ent, pt].concat()) }
        fn unprotect(&self, ct: &[u8], ent: &[u8]) -> Result<Vec<u8>, String> {
            let n = u32::from_be_bytes(ct.get(0..4).ok_or("short")?.try_into().unwrap()) as usize;
            (ct.get(4..4 + n) == Some(ent)).then(|| ct[4 + n..].to_vec()).ok_or_else(|| "entropy mismatch".into())
        }
    }
    fn hid(id: &str, vid: u16, pid: u16, tr: HardwareTransport, name: &str, fw: Option<&str>, app: Option<&str>) -> RawHidDescriptor {
        RawHidDescriptor { device_id: id.into(), vendor_id: vid, product_id: pid, transport: tr, product_name: Some(name.into()), firmware_version: fw.map(Into::into), app_version: app.map(Into::into) }
    }
    fn sample_req() -> HardwareDeriveRequestDto {
        HardwareDeriveRequestDto { vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(), firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()), account_index: 0, device_address: EIP55_ADDR.into(), signature_hex: format!("0x{}", "ab".repeat(65)), disclosure_acknowledged: true }
    }

    #[test]
    fn hid_policy_derive_vault_and_sweep_invariants() {
        use HardwareTransport::{Bluetooth, Network, UsbHid};
        use HardwareVendor::{Ledger, Trezor};
        let resp = scan_local_hardware_devices(&MockHid(vec![
            hid("usb-ledger-x-1", LEDGER_USB_VID, 0x4011, UsbHid, "Ledger Nano X", Some("2.2.4"), Some("1.12.0")),
            hid("ble-ledger-x-2", LEDGER_USB_VID, 0x4011, Bluetooth, "Ledger Nano X BLE", Some("2.2.4"), Some("1.12.0")),
            hid("usb-ledger-s-eol", LEDGER_USB_VID, 0x1011, UsbHid, "Ledger Nano S", Some("2.1.0"), Some("1.12.0")),
            hid("usb-trezor-safe5", TREZOR_USB_VID, 0x53C1, UsbHid, "Trezor Safe 5", Some("2.8.0"), None),
            hid("usb-kbd", 0x046D, 0xC52B, UsbHid, "Logitech Receiver", None, None),
        ]), 0, true, None, None);
        assert!(resp.usb_only && resp.bluetooth_blocked && resp.custody_model == HW_CUSTODY_MODEL && resp.derivation_path == "m/44'/60'/0'/0/0" && resp.devices.len() == 4);
        assert!(resp.devices[0].version_allowed && resp.devices[0].model == "nano_x" && resp.devices[0].transport == "usb_hid");
        assert!(!resp.devices[1].version_allowed && resp.devices[1].block_reason.as_deref().unwrap_or("").contains("USB-only"));
        assert!(!resp.devices[2].version_allowed && resp.devices[2].model == "nano_s" && resp.devices[2].block_reason.as_deref().unwrap_or("").contains("end-of-life"));
        assert!(resp.devices[3].version_allowed && resp.devices[3].model == "trezor_safe_5");

        for (v, m, tr, fw, app, kind, needle) in [
            (Ledger, "nano_x", UsbHid, Some("2.2.4"), Some("1.10.9"), Some("ver"), "1.11.0"), (Ledger, "nano_s_plus", UsbHid, Some("1.1.2"), None, Some("ver"), ""),
            (Ledger, "nano_x", UsbHid, Some("2.2.2"), Some("1.12.0"), Some("ver"), "2.2.3"), (Trezor, "trezor_safe_3", UsbHid, Some("2.6.9"), None, Some("ver"), ""),
            (Trezor, "trezor_safe_5", Network, Some("2.8.0"), None, Some("tr"), ""), (Ledger, "nano_x", UsbHid, Some("2.2.3"), Some("1.11.0"), None, ""),
            (Trezor, "trezor_safe_3", UsbHid, Some("2.7.0"), None, None, ""),
        ] {
            match (kind, evaluate_hardware_policy(v, m, tr, fw, app)) {
                (None, Ok(())) => {}
                (Some("ver"), Err(e @ HardwareCustodyError::VersionBlocked(_))) => assert!(e.to_string().contains(needle)),
                (Some("tr"), Err(HardwareCustodyError::TransportBlocked(_))) => {}
                other => panic!("unexpected for {m}: {other:?}"),
            }
        }

        let mut req = sample_req(); req.disclosure_acknowledged = false;
        assert!(matches!(validate_hardware_derive_request(&req), Err(HardwareCustodyError::DisclosureRequired(_))));
        req.disclosure_acknowledged = true; req.device_address = EIP55_ADDR.to_ascii_lowercase();
        assert!(matches!(validate_hardware_derive_request(&req), Err(HardwareCustodyError::InvalidInput(_))));
        req.device_address = EIP55_ADDR.into();
        assert!(validate_hardware_derive_request(&req).is_ok() && !format!("{req:?}").contains("abababab") && format!("{req:?}").contains("<redacted>"));

        let dir = tempfile::tempdir().unwrap();
        let vault = ShieldedWalletVault::with_protector(dir.path(), Box::new(TestProtector));
        let meta = HardwareCustodyMetadataDto { custody_model: HW_CUSTODY_MODEL.into(), vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(), firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()), account_index: 0, derivation_path: hardware_derivation_path(0), device_address: EIP55_ADDR.into(), derived_at_unix: 1_764_700_000, disclosure_summary: HW_DISCLOSURE_SUMMARY.into() };
        let phrase = Zeroizing::new("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about".to_string());
        wrap_hardware_derived_seed_in_vault(&vault, dir.path(), phrase.clone(), &meta).unwrap();
        assert!(vault.exists().unwrap() && matches!(wrap_hardware_derived_seed_in_vault(&vault, dir.path(), phrase, &meta), Err(HardwareCustodyError::Vault(_))));
        assert!(!fs::read_to_string(custody_meta_path(dir.path())).unwrap().contains("abandon") && load_custody_metadata(dir.path()).as_ref() == Some(&meta));
        clear_custody_metadata(dir.path());
        assert!(load_custody_metadata(dir.path()).is_none());

        let own_0zk = "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd";
        let eoa_err = validate_sweep_destination_is_0zk(EIP55_ADDR, own_0zk).unwrap_err();
        assert!(matches!(eoa_err, HardwareCustodyError::SweepDestinationRefused(_)) && eoa_err.to_string().contains("0x EOA"));
        assert!(matches!(validate_sweep_destination_is_0zk("0zk1qzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", own_0zk), Err(HardwareCustodyError::SweepDestinationRefused(_))));
        assert!(validate_sweep_destination_is_0zk(own_0zk, own_0zk).is_ok());

        for (raw, exp) in [("VID_2C97&PID_4011&MI_00", Some((LEDGER_USB_VID, 0x4011, UsbHid))), ("BTHLEDEVICE\\VID_2C97&PID_4011", Some((LEDGER_USB_VID, 0x4011, Bluetooth)))] { assert_eq!(parse_windows_hid_instance_id(raw, None), exp); }
        for (idx, path) in [(0, "m/44'/60'/0'/0/0"), (1, "m/44'/60'/0'/0/1"), (7, "m/44'/60'/0'/0/7")] { assert_eq!(hardware_derivation_path(idx), path); }
        let usb_reg = hid("win-hid-ledger-x", LEDGER_USB_VID, 0x4011, UsbHid, "Ledger Nano X", None, None);
        assert!(evaluate_hid_descriptor(&usb_reg).is_some_and(|d| !d.version_verified && !d.version_allowed && d.block_reason.as_deref().unwrap_or("").contains("firmware version could not be read")));
        assert!(evaluate_hid_descriptor(&RawHidDescriptor { firmware_version: Some("2.2.4".into()), app_version: Some("1.12.0".into()), ..usb_reg.clone() }).is_some_and(|d| d.version_verified && d.version_allowed && d.block_reason.is_none()));
        assert!(resp.devices[0].version_verified && resp.devices[3].version_verified);
        assert!(!evaluate_hid_descriptor(&RawHidDescriptor { transport: Bluetooth, ..usb_reg.clone() }).unwrap().version_allowed);
        assert!(!evaluate_hid_descriptor(&RawHidDescriptor { product_id: 0x1011, product_name: Some("Ledger Nano S".into()), ..usb_reg }).unwrap().version_allowed);
        let mut bad_ver = sample_req(); bad_ver.firmware_version.clear(); bad_ver.app_version = None; bad_ver.account_index = 1;
        assert!(matches!(validate_hardware_derive_request(&bad_ver), Err(HardwareCustodyError::VersionBlocked(_))));
    }
}
