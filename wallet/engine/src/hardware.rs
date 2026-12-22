//! USB-only Ledger & Trezor hardware-derived custody (`hardware_devices` and
//! `hardware_derive_wallet`).
//!
//! Honest custody boundary:
//! - Hardware devices (Ledger / Trezor) communicate strictly over direct USB HID
//!   (`transport == "usb_hid"`). Bluetooth/BLE, NFC, and wireless bridges are
//!   HARD-BLOCKED fail-closed.
//! - Known unsafe or EOL Ledger Ethereum App versions (`< 1.11.0`), Ledger Nano S
//!   (EOL), and outdated Ledger/Trezor firmware versions are HARD-BLOCKED fail-closed
//!   against an explicit minimum-version allowlist.
//! - The hardware device signs a canonical EIP-191 personal-sign challenge over USB.
//!   The engine verifies `ecrecover(eip191(challenge), sig) == deviceAddress` and
//!   deterministically derives a 12-word BIP-39 seed via `HMAC-SHA256("cloak.shielded.hw.v1", ...)`.
//! - **Important:** RAILGUN Groth16 proving & `0zk` spending happen in software on
//!   this device using the derived keys (encrypted at rest via macOS Keychain +
//!   Secure Enclave / Touch ID or Windows DPAPI `.cloakvault`). This is
//!   *hardware-derived software custody*, NOT on-device `0zk` signing.

use std::fmt;

use alloy::{
    primitives::{Address, B256, Signature, keccak256},
    signers::local::coins_bip39::{English, Entropy, Mnemonic},
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    action::hex_address,
    keys,
    protocol::{Code, Failure},
};

type HmacSha256 = Hmac<Sha256>;

/// Canonical honest disclosure required before persisting hardware-derived keys.
pub const HARDWARE_CUSTODY_DISCLOSURE: &str = "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing. Physical USB device signing has not yet been independently verified on real hardware.";
/// Honest disclosure for on-device USB transaction & EIP-712 signing framing.
pub const HARDWARE_TX_SIGNING_DISCLOSURE: &str = "On-device USB HID transaction (Ledger 0x04 / Trezor 452) and EIP-712 (Ledger 0x0C / Trezor 464) framing is bound to Cloak Clear-Signing review hashes and verified with mock USB HID unit tests. Physical USB Ledger and Trezor transaction signing has NOT yet been independently verified on real hardware devices.";

/// Explicit minimum safe versions (fail-closed allowlist).
pub const MIN_LEDGER_ETH_APP: SemVer = SemVer::new(1, 11, 0);
pub const MIN_LEDGER_NANO_S_PLUS_FW: SemVer = SemVer::new(1, 1, 0);
pub const MIN_LEDGER_NANO_X_FW: SemVer = SemVer::new(2, 2, 3);
pub const MIN_LEDGER_STAX_FW: SemVer = SemVer::new(1, 3, 0);
pub const MIN_LEDGER_FLEX_FW: SemVer = SemVer::new(1, 1, 0);
pub const MIN_TREZOR_ONE_FW: SemVer = SemVer::new(1, 12, 1);
pub const MIN_TREZOR_MODEL_T_FW: SemVer = SemVer::new(2, 6, 4);
pub const MIN_TREZOR_SAFE_3_FW: SemVer = SemVer::new(2, 7, 0);
pub const MIN_TREZOR_SAFE_5_FW: SemVer = SemVer::new(2, 7, 0);

/// Ledger APDU constants (Ethereum app).
pub const LEDGER_CLA_ETH: u8 = 0xE0;
pub const LEDGER_INS_GET_PUBLIC_KEY: u8 = 0x02;
pub const LEDGER_INS_SIGN_TRANSACTION: u8 = 0x04;
pub const LEDGER_INS_GET_APP_CONFIG: u8 = 0x06;
pub const LEDGER_INS_SIGN_PERSONAL_MESSAGE: u8 = 0x08;
pub const LEDGER_INS_SIGN_EIP712: u8 = 0x0C;
pub const LEDGER_HID_CHANNEL: u16 = 0x0101;
pub const LEDGER_HID_TAG_APDU: u8 = 0x05;
pub const HID_PACKET_SIZE: usize = 64;

/// Trezor USB wire framing constants.
pub const TREZOR_MSG_INITIALIZE: u16 = 0;
pub const TREZOR_MSG_ETHEREUM_GET_ADDRESS: u16 = 56;
pub const TREZOR_MSG_ETHEREUM_ADDRESS: u16 = 57;
pub const TREZOR_MSG_ETHEREUM_SIGN_TX: u16 = 58;
pub const TREZOR_MSG_ETHEREUM_SIGN_MESSAGE: u16 = 64;
pub const TREZOR_MSG_ETHEREUM_SIGN_TX_EIP1559: u16 = 452;
pub const TREZOR_MSG_ETHEREUM_SIGN_TYPED_HASH: u16 = 464;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl SemVer {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Strict `major.minor.patch` parser (rejects pre-release suffixes, leading `v`
    /// junk beyond optional single `v`, empty strings, and `0.0.0`).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let mut parts = trimmed.split('.');
        let major = parse_numeric_part(parts.next()?)?;
        let minor = parse_numeric_part(parts.next()?)?;
        let patch = parse_numeric_part(parts.next()?)?;
        if parts.next().is_some() || (major == 0 && minor == 0 && patch == 0) {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

fn parse_numeric_part(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u16>().ok()
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareMinimumVersions {
    pub ledger_ethereum_app: String,
    pub ledger_nano_s_plus: String,
    pub ledger_nano_x: String,
    pub ledger_stax: String,
    pub ledger_flex: String,
    pub trezor_one: String,
    pub trezor_model_t: String,
    pub trezor_safe_3: String,
    pub trezor_safe_5: String,
}

impl Default for HardwareMinimumVersions {
    fn default() -> Self {
        Self {
            ledger_ethereum_app: MIN_LEDGER_ETH_APP.to_string(),
            ledger_nano_s_plus: MIN_LEDGER_NANO_S_PLUS_FW.to_string(),
            ledger_nano_x: MIN_LEDGER_NANO_X_FW.to_string(),
            ledger_stax: MIN_LEDGER_STAX_FW.to_string(),
            ledger_flex: MIN_LEDGER_FLEX_FW.to_string(),
            trezor_one: MIN_TREZOR_ONE_FW.to_string(),
            trezor_model_t: MIN_TREZOR_MODEL_T_FW.to_string(),
            trezor_safe_3: MIN_TREZOR_SAFE_3_FW.to_string(),
            trezor_safe_5: MIN_TREZOR_SAFE_5_FW.to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDevicesRequest {
    #[serde(default, alias = "account_index")]
    pub account_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDeviceInfo {
    pub device_id: String,
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub version_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_address: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDevicesResponse {
    pub usb_only: bool,
    pub bluetooth_blocked: bool,
    pub custody_model: String,
    pub challenge_message: String,
    pub derivation_path: String,
    pub minimum_versions: HardwareMinimumVersions,
    pub devices: Vec<HardwareDeviceInfo>,
    pub disclosure_summary: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDeriveWalletRequest {
    pub vendor: String,
    pub model: String,
    pub transport: String,
    #[serde(alias = "firmware_version")]
    pub firmware_version: String,
    #[serde(default, alias = "app_version")]
    pub app_version: Option<String>,
    #[serde(default, alias = "account_index")]
    pub account_index: u32,
    #[serde(alias = "device_address")]
    pub device_address: String,
    #[serde(alias = "signature_hex")]
    pub signature_hex: String,
    #[serde(default, alias = "disclosure_acknowledged")]
    pub disclosure_acknowledged: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDeriveWalletResponse {
    pub phrase: String,
    #[serde(rename = "walletID")]
    pub wallet_id: String,
    pub private_address: String,
    pub public_address: String,
    pub custody_model: String,
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub account_index: u32,
    pub derivation_path: String,
    pub device_address: String,
    pub disclosure_summary: String,
}

impl Drop for HardwareDeriveWalletResponse {
    fn drop(&mut self) {
        self.phrase.zeroize();
    }
}

/// Canonical EIP-191 personal-sign challenge for deterministic RAILGUN key derivation.
pub fn challenge_message(account_index: u32) -> String {
    format!(
        "Cloak Shielded Wallet Key Derivation v1\nAccount: {account_index}\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys."
    )
}

/// Canonical BIP-44 Ethereum derivation path signed by the hardware device.
pub fn derivation_path(account_index: u32) -> String {
    format!("m/44'/60'/0'/0/{account_index}")
}

/// Computes the canonical EIP-191 Ethereum personal-sign digest (`\x19Ethereum Signed Message:\n`).
pub fn eip191_hash(message: &str) -> B256 {
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
    let mut buf = Vec::with_capacity(prefix.len() + message.len());
    buf.extend_from_slice(prefix.as_bytes());
    buf.extend_from_slice(message.as_bytes());
    keccak256(&buf)
}

/// Enforces USB-only transport and explicit minimum safe firmware & app allowlist
/// (fail-closed on any Bluetooth/wireless transport, EOL device, unknown model, or outdated version).
pub fn validate_device_policy(
    vendor_raw: &str,
    model_raw: &str,
    transport_raw: &str,
    firmware_raw: &str,
    app_raw: Option<&str>,
) -> Result<(String, String, SemVer, Option<SemVer>), Failure> {
    Failure::reject_if(
        !transport_raw.trim().eq_ignore_ascii_case("usb_hid"),
        "Hardware custody requires a direct USB connection. Bluetooth and wireless transports are blocked.",
        "hw transport",
    )?;
    let (vendor, model) = (
        vendor_raw.trim().to_ascii_lowercase(),
        model_raw
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' '], "_"),
    );
    Failure::reject_if(
        vendor == "ledger" && model == "nano_s",
        "Legacy Ledger Nano S firmware is end-of-life and blocked for hardware-derived custody.",
        "hw ledger eol",
    )?;
    let firmware = SemVer::parse(firmware_raw).ok_or_else(|| {
        Failure::rejected(
            "Hardware firmware version could not be verified. Update device firmware and retry.",
            "hw firmware parse",
        )
    })?;
    match vendor.as_str() {
        "ledger" => {
            let min_fw = match model.as_str() {
                "nano_s_plus" => MIN_LEDGER_NANO_S_PLUS_FW,
                "nano_x" => MIN_LEDGER_NANO_X_FW,
                "stax" => MIN_LEDGER_STAX_FW,
                "flex" => MIN_LEDGER_FLEX_FW,
                _ => {
                    return Err(Failure::rejected(
                        "Unsupported or unrecognized Ledger hardware model.",
                        "hw ledger model",
                    ));
                }
            };
            Failure::reject_if(
                firmware < min_fw,
                format!(
                    "Ledger {model} firmware {firmware} is below the minimum safe version {min_fw}."
                ),
                "hw ledger firmware",
            )?;
            let app_str = app_raw
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    Failure::rejected(
                        "Ledger Ethereum app version is required and must be >= 1.11.0.",
                        "hw ledger app missing",
                    )
                })?;
            let app_ver = SemVer::parse(app_str).ok_or_else(|| {
                Failure::rejected(
                    "Ledger Ethereum app version could not be verified.",
                    "hw ledger app parse",
                )
            })?;
            Failure::reject_if(
                app_ver < MIN_LEDGER_ETH_APP,
                format!(
                    "Ledger Ethereum app version {app_ver} is blocked (minimum safe version is {MIN_LEDGER_ETH_APP})."
                ),
                "hw ledger app unsafe",
            )?;
            Ok((vendor, model, firmware, Some(app_ver)))
        }
        "trezor" => {
            let (canon, min_fw) = match model.as_str() {
                "trezor_one" | "one" => ("trezor_one", MIN_TREZOR_ONE_FW),
                "trezor_model_t" | "model_t" => ("trezor_model_t", MIN_TREZOR_MODEL_T_FW),
                "trezor_safe_3" | "safe_3" => ("trezor_safe_3", MIN_TREZOR_SAFE_3_FW),
                "trezor_safe_5" | "safe_5" => ("trezor_safe_5", MIN_TREZOR_SAFE_5_FW),
                _ => {
                    return Err(Failure::rejected(
                        "Unsupported or unrecognized Trezor hardware model.",
                        "hw trezor model",
                    ));
                }
            };
            Failure::reject_if(
                firmware < min_fw,
                format!(
                    "Trezor {canon} firmware {firmware} is below the minimum safe version {min_fw}."
                ),
                "hw trezor firmware",
            )?;
            Ok((
                vendor,
                canon.to_owned(),
                firmware,
                app_raw
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(SemVer::parse),
            ))
        }
        _ => Err(Failure::rejected(
            "Only USB Ledger and Trezor devices are supported for hardware-derived custody.",
            "hw vendor",
        )),
    }
}

/// Evaluates a discovered hardware device against USB-only & version policies.
pub fn inspect_device_status(
    device_id: String,
    vendor: String,
    model: String,
    transport: String,
    firmware_version: String,
    app_version: Option<String>,
) -> HardwareDeviceInfo {
    match validate_device_policy(
        &vendor,
        &model,
        &transport,
        &firmware_version,
        app_version.as_deref(),
    ) {
        Ok((v, m, fw, app)) => HardwareDeviceInfo {
            device_id,
            vendor: v,
            model: m,
            transport: "usb_hid".to_owned(),
            firmware_version: fw.to_string(),
            app_version: app.map(|a| a.to_string()),
            version_allowed: true,
            block_reason: None,
            device_address: None,
        },
        Err(err) => HardwareDeviceInfo {
            device_id,
            vendor,
            model,
            transport,
            firmware_version,
            app_version,
            version_allowed: false,
            block_reason: Some(err.message),
            device_address: None,
        },
    }
}

/// Returns USB-only hardware policy, canonical EIP-191 challenge, and physically attached
/// Ledger/Trezor USB HID devices (or mock test devices when `CLOAK_WALLET_MOCK_HID_DEVICES`
/// is explicitly set in debug/test builds).
pub fn hardware_devices(req: &HardwareDevicesRequest) -> HardwareDevicesResponse {
    #[cfg(any(test, debug_assertions))]
    let devices: Vec<HardwareDeviceInfo> = if let Ok(raw) =
        std::env::var("CLOAK_WALLET_MOCK_HID_DEVICES")
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct MockDeviceSpec {
            device_id: String,
            vendor: String,
            model: String,
            transport: String,
            firmware_version: String,
            app_version: Option<String>,
        }
        serde_json::from_str::<Vec<MockDeviceSpec>>(&raw)
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                inspect_device_status(
                    d.device_id,
                    d.vendor,
                    d.model,
                    d.transport,
                    d.firmware_version,
                    d.app_version,
                )
            })
            .collect()
    } else {
        crate::usb_hid::enumerate_usb_hid_devices(req.account_index)
    };

    #[cfg(not(any(test, debug_assertions)))]
    let devices: Vec<HardwareDeviceInfo> =
        crate::usb_hid::enumerate_usb_hid_devices(req.account_index);

    HardwareDevicesResponse {
        usb_only: true,
        bluetooth_blocked: true,
        custody_model: "hardware_derived_software".to_owned(),
        challenge_message: challenge_message(req.account_index),
        derivation_path: derivation_path(req.account_index),
        minimum_versions: HardwareMinimumVersions::default(),
        devices,
        disclosure_summary: HARDWARE_CUSTODY_DISCLOSURE.to_owned(),
    }
}

pub(crate) fn verify_ecdsa_sig_for_hash(
    expected_addr: Address,
    digest: &B256,
    signature_hex: &str,
    mismatch_place: &'static str,
) -> Result<[u8; 65], Failure> {
    let trimmed = signature_hex.trim();
    let trimmed = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let raw_bytes = Zeroizing::new(hex::decode(trimmed).map_err(|_| {
        Failure::rejected("Hardware signature hex could not be decoded.", "hw sig hex")
    })?);
    Failure::reject_if(
        raw_bytes.len() != 65,
        "Hardware signature must be exactly 65 bytes (r || s || v).",
        "hw sig len",
    )?;
    let mut sig_bytes = [0u8; 65];
    sig_bytes.copy_from_slice(&raw_bytes);
    if sig_bytes[64] < 27 {
        sig_bytes[64] = sig_bytes[64].saturating_add(27);
    }
    Failure::reject_if(
        !matches!(sig_bytes[64], 27 | 28),
        "Hardware signature recovery byte (v) is invalid.",
        "hw sig v",
    )?;
    let parsed = Signature::try_from(sig_bytes.as_slice()).map_err(|_| {
        Failure::rejected("Hardware signature could not be parsed.", "hw sig parse")
    })?;
    let recovered = parsed.recover_address_from_prehash(digest).map_err(|_| {
        Failure::rejected(
            "Hardware signature verification (ecrecover) failed.",
            "hw ecrecover",
        )
    })?;
    Failure::reject_if(
        recovered != expected_addr,
        "Hardware signature does not match the claimed USB device address.",
        mismatch_place,
    )?;
    Ok(sig_bytes)
}

/// Verifies a 65-byte EIP-191 personal_sign signature against `device_address` via
/// `ecrecover`, returning normalized 65-byte `r || s || v` (`v` in `{27, 28}`).
pub fn verify_hardware_signature(
    account_index: u32,
    device_address_raw: &str,
    signature_hex: &str,
) -> Result<(Address, [u8; 65]), Failure> {
    let expected_addr = hex_address(device_address_raw).ok_or_else(|| {
        Failure::new(
            Code::InvalidAddress,
            "The hardware device address is not a valid EIP-55 Ethereum address.",
            "hw device address",
        )
    })?;
    let sig_bytes = verify_ecdsa_sig_for_hash(
        expected_addr,
        &eip191_hash(&challenge_message(account_index)),
        signature_hex,
        "hw signer mismatch",
    )?;
    Ok((expected_addr, sig_bytes))
}

/// Deterministically derives a canonical 12-word BIP-39 phrase from a verified
/// hardware ECDSA signature using domain-separated HMAC-SHA256 (`cloak.shielded.hw.v1`).
pub fn derive_phrase_from_signature(
    vendor: &str,
    account_index: u32,
    sig_65: &[u8; 65],
) -> Zeroizing<String> {
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(b"cloak.shielded.hw.v1").expect("HMAC accepts key");
    mac.update(format!("{vendor}:{account_index}:").as_bytes());
    mac.update(sig_65);
    let digest = Zeroizing::new(mac.finalize().into_bytes());
    let mut entropy = Zeroizing::new([0u8; 16]);
    entropy.copy_from_slice(&digest[..16]);
    let mnemonic = Mnemonic::<English>::new_from_entropy(Entropy::from(*entropy));
    Zeroizing::new(mnemonic.to_phrase())
}

/// Full fail-closed hardware-derived custody verification & deterministic wallet derivation.
pub fn hardware_derive_wallet(
    req: &HardwareDeriveWalletRequest,
) -> Result<HardwareDeriveWalletResponse, Failure> {
    if !req.disclosure_acknowledged {
        return Err(Failure::rejected(
            "You must acknowledge the hardware-derived software custody disclosure before deriving keys.",
            "hw disclosure",
        ));
    }
    let (vendor, model, fw, app) = validate_device_policy(
        &req.vendor,
        &req.model,
        &req.transport,
        &req.firmware_version,
        req.app_version.as_deref(),
    )?;
    let (device_addr, mut sig_bytes) =
        verify_hardware_signature(req.account_index, &req.device_address, &req.signature_hex)?;
    let mut phrase = derive_phrase_from_signature(&vendor, req.account_index, &sig_bytes);
    sig_bytes.zeroize();
    let derived = keys::from_phrase(&phrase).map_err(|_| Failure::internal("hw derive keys"))?;
    let public_address = derived
        .public
        .as_ref()
        .map(|s| s.address().to_checksum(None))
        .ok_or_else(|| Failure::internal("hw derive public"))?;

    Ok(HardwareDeriveWalletResponse {
        phrase: std::mem::take(&mut *phrase),
        wallet_id: derived.wallet_id,
        private_address: derived.railgun.address().to_string(),
        public_address,
        custody_model: "hardware_derived_software".to_owned(),
        vendor,
        model,
        transport: "usb_hid".to_owned(),
        firmware_version: fw.to_string(),
        app_version: app.map(|a| a.to_string()),
        account_index: req.account_index,
        derivation_path: derivation_path(req.account_index),
        device_address: device_addr.to_checksum(None),
        disclosure_summary: HARDWARE_CUSTODY_DISCLOSURE.to_owned(),
    })
}

// MARK: - Canonical Ledger APDU / HID 64-byte Framing & Trezor Wire Framing

/// Builds Ledger Ethereum `GET_APP_CONFIGURATION` APDU (`E0 06 00 00 00`).
pub fn ledger_build_get_app_config_apdu() -> Vec<u8> {
    vec![LEDGER_CLA_ETH, LEDGER_INS_GET_APP_CONFIG, 0x00, 0x00, 0x00]
}

/// Parses Ledger Ethereum `GET_APP_CONFIGURATION` response `[flags, major, minor, patch, 0x90, 0x00]`.
pub fn ledger_parse_app_config_response(resp: &[u8]) -> Result<SemVer, Failure> {
    if resp.len() < 6 || resp[resp.len() - 2..] != [0x90, 0x00] {
        return Err(Failure::rejected(
            "Ledger Ethereum app did not return a valid configuration response.",
            "ledger apdu config",
        ));
    }
    let ver = SemVer::new(u16::from(resp[1]), u16::from(resp[2]), u16::from(resp[3]));
    if ver.major == 0 && ver.minor == 0 && ver.patch == 0 {
        return Err(Failure::rejected(
            "Ledger Ethereum app reported an invalid zero version.",
            "ledger apdu zero",
        ));
    }
    Ok(ver)
}

const fn eth_bip32_components(account_index: u32) -> [u32; 5] {
    [
        44 | 0x8000_0000,
        60 | 0x8000_0000,
        0x8000_0000,
        0,
        account_index,
    ]
}

/// Encodes BIP-32 path `m/44'/60'/0'/0/<account_index>` in Ledger binary format.
pub fn ledger_encode_eth_bip32_path(account_index: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(21);
    out.push(5);
    for c in eth_bip32_components(account_index) {
        out.extend_from_slice(&c.to_be_bytes());
    }
    out
}

fn ledger_chunk_apdus(ins: u8, payload: &[u8]) -> Vec<Vec<u8>> {
    payload
        .chunks(255)
        .enumerate()
        .map(|(i, chunk)| {
            let mut apdu = Vec::with_capacity(5 + chunk.len());
            apdu.extend_from_slice(&[
                LEDGER_CLA_ETH,
                ins,
                if i == 0 { 0x00 } else { 0x80 },
                0x00,
                chunk.len() as u8,
            ]);
            apdu.extend_from_slice(chunk);
            apdu
        })
        .collect()
}

/// Builds Ledger Ethereum `GET_PUBLIC_KEY` (`INS=0x02`, no display confirm) APDU for `account_index`.
pub fn ledger_build_get_address_apdu(account_index: u32) -> Vec<u8> {
    let path = ledger_encode_eth_bip32_path(account_index);
    let mut apdu = Vec::with_capacity(5 + path.len());
    apdu.extend_from_slice(&[LEDGER_CLA_ETH, LEDGER_INS_GET_PUBLIC_KEY, 0x00, 0x00, path.len() as u8]);
    apdu.extend_from_slice(&path);
    apdu
}

/// Builds Ledger Ethereum `SIGN_PERSONAL_MESSAGE` (`INS=0x08`) APDU chunk(s).
pub fn ledger_build_sign_personal_message_apdus(account_index: u32, message: &str) -> Vec<Vec<u8>> {
    let mut payload = ledger_encode_eth_bip32_path(account_index);
    payload.extend_from_slice(&(message.len() as u32).to_be_bytes());
    payload.extend_from_slice(message.as_bytes());
    ledger_chunk_apdus(LEDGER_INS_SIGN_PERSONAL_MESSAGE, &payload)
}

/// Frames a raw Ledger APDU into canonical 64-byte USB HID packets (`0x0101`, tag `0x05`).
pub fn ledger_frame_hid_packets(apdu: &[u8]) -> Vec<[u8; HID_PACKET_SIZE]> {
    let (mut packets, mut seq, mut offset) = (Vec::new(), 0u16, 0usize);
    while offset < apdu.len() || seq == 0 {
        let mut pkt = [0u8; HID_PACKET_SIZE];
        pkt[0..2].copy_from_slice(&LEDGER_HID_CHANNEL.to_be_bytes());
        pkt[2] = LEDGER_HID_TAG_APDU;
        pkt[3..5].copy_from_slice(&seq.to_be_bytes());
        let data_start = if seq == 0 {
            pkt[5..7].copy_from_slice(&(apdu.len() as u16).to_be_bytes());
            7
        } else {
            5
        };
        let take = (HID_PACKET_SIZE - data_start).min(apdu.len().saturating_sub(offset));
        pkt[data_start..data_start + take].copy_from_slice(&apdu[offset..offset + take]);
        packets.push(pkt);
        offset += take;
        seq += 1;
        if offset >= apdu.len() {
            break;
        }
    }
    packets
}

/// Reassembles canonical 64-byte Ledger USB HID packets back into the APDU payload.
pub fn ledger_unframe_hid_packets(packets: &[[u8; HID_PACKET_SIZE]]) -> Result<Vec<u8>, Failure> {
    let first = packets
        .first()
        .ok_or_else(|| Failure::rejected("Empty Ledger HID stream.", "ledger hid"))?;
    Failure::reject_if(
        first[0..2] != LEDGER_HID_CHANNEL.to_be_bytes()
            || first[2] != LEDGER_HID_TAG_APDU
            || first[3..5] != 0u16.to_be_bytes(),
        "Invalid Ledger USB HID framing header.",
        "ledger hid hdr",
    )?;
    let total_len = u16::from_be_bytes([first[5], first[6]]) as usize;
    let mut out = Vec::with_capacity(total_len);
    for (idx, pkt) in packets.iter().enumerate() {
        Failure::reject_if(
            pkt[0..2] != LEDGER_HID_CHANNEL.to_be_bytes() || pkt[2] != LEDGER_HID_TAG_APDU,
            "Invalid Ledger USB HID continuation framing header.",
            "ledger hid hdr",
        )?;
        Failure::reject_if(
            u16::from_be_bytes([pkt[3], pkt[4]]) as usize != idx,
            "Out-of-order Ledger USB HID packet sequence.",
            "ledger hid seq",
        )?;
        let start = if idx == 0 { 7 } else { 5 };
        let take = (HID_PACKET_SIZE - start).min(total_len.saturating_sub(out.len()));
        out.extend_from_slice(&pkt[start..start + take]);
        if out.len() == total_len {
            break;
        }
    }
    Failure::reject_if(
        out.len() != total_len,
        "Truncated Ledger USB HID response.",
        "ledger hid trunc",
    )?;
    Ok(out)
}

/// Frames a Trezor protobuf wire message into canonical 64-byte `?`-prefixed USB HID packets.
pub fn trezor_frame_wire_message(msg_type: u16, payload: &[u8]) -> Vec<[u8; HID_PACKET_SIZE]> {
    let mut wire = Vec::with_capacity(8 + payload.len());
    wire.extend_from_slice(b"##");
    wire.extend_from_slice(&msg_type.to_be_bytes());
    wire.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    wire.extend_from_slice(payload);
    wire.chunks(HID_PACKET_SIZE - 1)
        .map(|chunk| {
            let mut pkt = [0u8; HID_PACKET_SIZE];
            pkt[0] = b'?';
            pkt[1..1 + chunk.len()].copy_from_slice(chunk);
            pkt
        })
        .collect()
}

// MARK: - On-Device USB Transaction (0x04 / 452) & EIP-712 (0x0C / 464) Signing

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareSignTxRequest {
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    pub app_version: Option<String>,
    #[serde(default)]
    pub account_index: u32,
    pub device_address: String,
    pub binding: crate::clear_sign::ClearSignReviewBinding,
    pub tx: Option<crate::clear_sign::UnsignedEip1559Tx>,
    pub safe_tx: Option<crate::safe_vault::SafeTxInput>,
    pub signature_hex: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareSignTxResponse {
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub derivation_path: String,
    pub signing_kind: String,
    pub signing_hash_hex: String,
    pub review_binding_digest_hex: String,
    pub hid_packets_hex: Vec<String>,
    pub signature_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_signer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_hex: Option<String>,
    pub disclosure_summary: String,
}

pub fn ledger_build_sign_tx_apdus(
    account_index: u32,
    unsigned_eip1559: &[u8],
) -> Result<Vec<Vec<u8>>, Failure> {
    Failure::reject_if(
        unsigned_eip1559.first() != Some(&0x02),
        "Ledger EIP-1559 payload must start with type byte 0x02.",
        "ledger tx type",
    )?;
    let mut payload = ledger_encode_eth_bip32_path(account_index);
    payload.extend_from_slice(unsigned_eip1559);
    Ok(ledger_chunk_apdus(LEDGER_INS_SIGN_TRANSACTION, &payload))
}

pub fn ledger_build_sign_eip712_apdu(
    account_index: u32,
    domain_hash: B256,
    message_hash: B256,
) -> Vec<u8> {
    let mut payload = ledger_encode_eth_bip32_path(account_index);
    payload.extend_from_slice(domain_hash.as_slice());
    payload.extend_from_slice(message_hash.as_slice());
    ledger_chunk_apdus(LEDGER_INS_SIGN_EIP712, &payload)
        .pop()
        .unwrap_or_default()
}

pub fn ledger_parse_signature_response(resp: &[u8]) -> Result<[u8; 65], Failure> {
    if resp.len() >= 2 && resp[resp.len() - 2..] == [0x69, 0x85] {
        return Err(Failure::rejected(
            "Signature rejected on Ledger hardware device.",
            "ledger user_rejected",
        ));
    }
    Failure::reject_if(
        resp.len() != 67 || resp[65..67] != [0x90, 0x00],
        "Malformed Ledger signature APDU response.",
        "ledger sig apdu",
    )?;
    Failure::reject_if(
        resp[1..33].iter().all(|&b| b == 0) || resp[33..65].iter().all(|&b| b == 0),
        "Ledger returned zero ECDSA signature component.",
        "ledger sig zero",
    )?;
    let v = if resp[0] < 27 {
        resp[0].saturating_add(27)
    } else {
        resp[0]
    };
    Failure::reject_if(
        !matches!(v, 27 | 28),
        "Ledger signature recovery byte (v) is invalid.",
        "ledger sig v",
    )?;
    let mut out = [0u8; 65];
    out[0..32].copy_from_slice(&resp[1..33]);
    out[32..64].copy_from_slice(&resp[33..65]);
    out[64] = v;
    Ok(out)
}

fn pb_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 0x80 });
        if v == 0 {
            break;
        }
    }
}
fn pb_u64(out: &mut Vec<u8>, field: u32, v: u64) {
    pb_varint(out, u64::from(field << 3));
    pb_varint(out, v);
}
fn pb_bytes(out: &mut Vec<u8>, field: u32, b: &[u8]) {
    pb_varint(out, u64::from((field << 3) | 2));
    pb_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}
fn pb_eth_path(out: &mut Vec<u8>, idx: u32) {
    for c in eth_bip32_components(idx) {
        pb_u64(out, 1, u64::from(c));
    }
}
fn trim_be(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len())..]
}

pub fn trezor_build_sign_eip1559_packets(
    account_index: u32,
    tx: &crate::clear_sign::UnsignedEip1559Tx,
) -> Result<Vec<[u8; HID_PACKET_SIZE]>, Failure> {
    let (b, to, data) = crate::clear_sign::to_alloy_eip1559(tx)?;
    Failure::reject_if(
        data.len() > 1024,
        "Trezor EIP-1559 calldata exceeds 1,024-byte single-frame limit; chunked EthereumTxAck streaming is not yet implemented.",
        "trezor tx calldata_too_large",
    )?;
    let mut pb = Vec::new();
    pb_eth_path(&mut pb, account_index);
    for (f, bytes) in [
        (2, trim_be(&b.nonce.to_be_bytes())),
        (3, trim_be(&b.max_fee_per_gas.to_be_bytes())),
        (4, trim_be(&b.max_priority_fee_per_gas.to_be_bytes())),
        (5, trim_be(&b.gas_limit.to_be_bytes())),
        (6, to.to_checksum(None).as_bytes()),
        (7, trim_be(&b.value.to_be_bytes::<32>())),
        (8, data.as_ref()),
    ] {
        pb_bytes(&mut pb, f, bytes);
    }
    pb_u64(&mut pb, 9, data.len() as u64);
    pb_u64(&mut pb, 10, b.chain_id);
    Ok(trezor_frame_wire_message(
        TREZOR_MSG_ETHEREUM_SIGN_TX_EIP1559,
        &pb,
    ))
}

pub fn trezor_build_get_address_packets(account_index: u32) -> Vec<[u8; HID_PACKET_SIZE]> {
    let mut pb = Vec::new();
    pb_eth_path(&mut pb, account_index);
    trezor_frame_wire_message(TREZOR_MSG_ETHEREUM_GET_ADDRESS, &pb)
}

pub fn trezor_build_sign_typed_hash_packets(
    account_index: u32,
    domain_hash: B256,
    message_hash: B256,
) -> Vec<[u8; HID_PACKET_SIZE]> {
    let mut pb = Vec::new();
    pb_eth_path(&mut pb, account_index);
    pb_bytes(&mut pb, 2, domain_hash.as_slice());
    pb_bytes(&mut pb, 3, message_hash.as_slice());
    trezor_frame_wire_message(TREZOR_MSG_ETHEREUM_SIGN_TYPED_HASH, &pb)
}

pub fn hardware_sign_tx(req: &HardwareSignTxRequest) -> Result<HardwareSignTxResponse, Failure> {
    hardware_sign_tx_with_transport(req, None, false)
}

pub fn hardware_sign_tx_with_transport(
    req: &HardwareSignTxRequest,
    device_id: Option<&str>,
    execute_over_usb: bool,
) -> Result<HardwareSignTxResponse, Failure> {
    let (vendor, model, _, _) = validate_device_policy(
        &req.vendor,
        &req.model,
        &req.transport,
        &req.firmware_version,
        req.app_version.as_deref(),
    )?;
    let expected_addr = crate::clear_sign::req_addr(
        &req.device_address,
        true,
        "Valid non-zero hardware device address required.",
        "hw tx addr",
    )?;
    let (signing_kind, signing_hash, ledger_apdus, packets, is_typed_hash) =
        match (&req.tx, &req.safe_tx) {
            (Some(tx), None) => {
                let (_, _, h, _) = crate::clear_sign::verify_eip1559_review_binding(
                    tx,
                    &req.binding,
                    "Hardware signing review binding does not match decoded transaction intent.",
                )?;
                let (apdus, pkts) = if vendor == "ledger" {
                    let apdus = ledger_build_sign_tx_apdus(
                        req.account_index,
                        &crate::clear_sign::encode_eip1559_for_signing(tx)?.0,
                    )?;
                    let pkts = apdus
                        .iter()
                        .flat_map(|a| ledger_frame_hid_packets(a))
                        .collect();
                    (Some(apdus), pkts)
                } else {
                    (None, trezor_build_sign_eip1559_packets(req.account_index, tx)?)
                };
                ("eip1559_tx", h, apdus, pkts, false)
            }
            (None, Some(stx)) => {
                let (_, h, _) = crate::safe_vault::verify_safe_review_binding(
                    stx,
                    None,
                    &req.binding,
                    "Hardware signing review binding does not match decoded Safe transaction intent.",
                    "clear_sign review_intent_mismatch",
                )?;
                let (apdus, pkts) = if vendor == "ledger" {
                    let apdu = ledger_build_sign_eip712_apdu(
                        req.account_index,
                        h.domain,
                        h.struct_hash,
                    );
                    let pkts = ledger_frame_hid_packets(&apdu);
                    (Some(vec![apdu]), pkts)
                } else {
                    (
                        None,
                        trezor_build_sign_typed_hash_packets(
                            req.account_index,
                            h.domain,
                            h.struct_hash,
                        ),
                    )
                };
                ("safe_eip712", h.safe_tx_hash, apdus, pkts, true)
            }
            _ => {
                return Err(Failure::invalid_request(
                    "Provide exactly one of tx or safeTx for hardware signing.",
                    "hw tx payload",
                ));
            }
        };
    let live_sig_hex = if req.signature_hex.is_none() && execute_over_usb {
        let sig_bytes = if vendor == "ledger" {
            let apdus = ledger_apdus.as_deref().unwrap_or(&[]);
            crate::usb_hid::execute_ledger_apdus_over_usb(
                &model,
                device_id,
                req.account_index,
                expected_addr,
                apdus,
            )?
        } else {
            crate::usb_hid::execute_trezor_packets_over_usb(
                &model,
                device_id,
                req.account_index,
                expected_addr,
                &packets,
                is_typed_hash,
            )?
        };
        Some(format!("0x{}", hex::encode(sig_bytes)))
    } else {
        None
    };
    let effective_sig = req.signature_hex.as_deref().or(live_sig_hex.as_deref());
    let verified_signer = effective_sig
        .map(|h| {
            verify_ecdsa_sig_for_hash(expected_addr, &signing_hash, h, "hw tx signer_mismatch")
                .map(|_| expected_addr.to_checksum(None))
        })
        .transpose()?;
    Ok(HardwareSignTxResponse {
        vendor,
        model,
        transport: "usb_hid".to_owned(),
        derivation_path: derivation_path(req.account_index),
        signing_kind: signing_kind.to_owned(),
        signing_hash_hex: format!("{signing_hash:#x}"),
        review_binding_digest_hex: req.binding.local_clear_signing_digest_hex.clone(),
        hid_packets_hex: packets
            .iter()
            .map(|p| format!("0x{}", hex::encode(p)))
            .collect(),
        signature_verified: verified_signer.is_some(),
        verified_signer,
        signature_hex: effective_sig.map(str::to_owned),
        disclosure_summary: HARDWARE_TX_SIGNING_DISCLOSURE.to_owned(),
    })
}

/// Request for signing a UTF-8 EIP-191 personal message with the opened local EOA wallet.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSignMessageRequest {
    pub message: String,
    #[serde(default)]
    pub expected_address: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
}

/// Response from `personalSignMessage` with canonical 65-byte EIP-191 ECDSA signature (`v` = 27/28).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSignMessageResponse {
    pub address: String,
    pub digest_hex: String,
    pub signature_hex: String,
    pub purpose: String,
}

/// Request for building USB HID personal-message packets (Ledger/Trezor) and verifying a signature.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareSignMessageRequest {
    pub vendor: String,
    pub model: String,
    pub transport: String,
    #[serde(default)]
    pub firmware_version: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub account_index: u32,
    pub device_address: String,
    pub message: String,
    #[serde(default)]
    pub signature_hex: Option<String>,
}

/// Response from `hardwareSignMessage` with USB HID frames and optional verified signer address.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareSignMessageResponse {
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub derivation_path: String,
    pub signing_hash_hex: String,
    pub hid_packets_hex: Vec<String>,
    pub signature_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_signer: Option<String>,
    pub disclosure_summary: String,
}

pub fn validate_personal_sign_message(msg: &str) -> Result<(), Failure> {
    Failure::reject_if(
        msg.is_empty() || msg.len() > 2_048 || msg.bytes().any(|b| b == 0),
        "Personal sign message must be 1..=2048 UTF-8 bytes with no NUL bytes.",
        "personal_sign message",
    )
}

pub fn sign_personal_message_local(
    signer: &alloy::signers::local::PrivateKeySigner,
    req: &PersonalSignMessageRequest,
) -> Result<PersonalSignMessageResponse, Failure> {
    use alloy::signers::SignerSync;
    validate_personal_sign_message(&req.message)?;
    if let Some(exp_raw) = req
        .expected_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let exp = crate::clear_sign::req_addr(
            exp_raw,
            true,
            "Valid non-zero expectedAddress required for personal signing.",
            "personal_sign expected_addr",
        )?;
        Failure::reject_if(
            signer.address() != exp,
            "Opened Cloak wallet address does not match the requested signing address.",
            "personal_sign address_mismatch",
        )?;
    }
    let digest = eip191_hash(&req.message);
    let sig = signer
        .sign_hash_sync(&digest)
        .map_err(|_| Failure::internal("personal_sign"))?;
    let mut raw = sig.as_bytes();
    if raw[64] < 27 {
        raw[64] += 27;
    }
    Ok(PersonalSignMessageResponse {
        address: signer.address().to_checksum(None),
        digest_hex: format!("{digest:#x}"),
        signature_hex: format!("0x{}", hex::encode(raw)),
        purpose: req
            .purpose
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("eip191_personal_sign")
            .to_owned(),
    })
}

pub fn trezor_build_sign_message_packets(
    account_index: u32,
    message: &str,
) -> Vec<[u8; HID_PACKET_SIZE]> {
    let mut pb = Vec::new();
    pb_eth_path(&mut pb, account_index);
    pb_bytes(&mut pb, 2, message.as_bytes());
    trezor_frame_wire_message(TREZOR_MSG_ETHEREUM_SIGN_MESSAGE, &pb)
}

pub fn hardware_sign_message(
    req: &HardwareSignMessageRequest,
) -> Result<HardwareSignMessageResponse, Failure> {
    validate_personal_sign_message(&req.message)?;
    let (vendor, model, _, _) = validate_device_policy(
        &req.vendor,
        &req.model,
        &req.transport,
        req.firmware_version.as_deref().unwrap_or(""),
        req.app_version.as_deref(),
    )?;
    let expected_addr = crate::clear_sign::req_addr(
        &req.device_address,
        true,
        "Valid non-zero hardware device address required.",
        "hw msg addr",
    )?;
    let digest = eip191_hash(&req.message);
    let packets: Vec<[u8; HID_PACKET_SIZE]> = if vendor == "ledger" {
        ledger_build_sign_personal_message_apdus(req.account_index, &req.message)
            .into_iter()
            .flat_map(|a| ledger_frame_hid_packets(&a))
            .collect()
    } else {
        trezor_build_sign_message_packets(req.account_index, &req.message)
    };
    let verified_signer = req
        .signature_hex
        .as_deref()
        .map(|h| {
            verify_ecdsa_sig_for_hash(expected_addr, &digest, h, "hw msg signer_mismatch")
                .map(|_| expected_addr.to_checksum(None))
        })
        .transpose()?;
    Ok(HardwareSignMessageResponse {
        vendor,
        model,
        transport: "usb_hid".to_owned(),
        derivation_path: derivation_path(req.account_index),
        signing_hash_hex: format!("{digest:#x}"),
        hid_packets_hex: packets
            .iter()
            .map(|p| format!("0x{}", hex::encode(p)))
            .collect(),
        signature_verified: verified_signer.is_some(),
        verified_signer,
        disclosure_summary: HARDWARE_TX_SIGNING_DISCLOSURE.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use alloy::signers::{SignerSync, local::PrivateKeySigner};

    use super::*;

    fn sign_challenge(signer: &PrivateKeySigner, account_index: u32) -> String {
        let digest = eip191_hash(&challenge_message(account_index));
        let sig = signer.sign_hash_sync(&digest).expect("signs challenge");
        let mut raw = sig.as_bytes();
        if raw[64] < 27 {
            raw[64] += 27;
        }
        format!("0x{}", hex::encode(raw))
    }

    fn sample_ledger_req(signer: &PrivateKeySigner) -> HardwareDeriveWalletRequest {
        HardwareDeriveWalletRequest {
            vendor: "ledger".to_owned(),
            model: "nano_x".to_owned(),
            transport: "usb_hid".to_owned(),
            firmware_version: "2.2.4".to_owned(),
            app_version: Some("1.12.0".to_owned()),
            account_index: 0,
            device_address: signer.address().to_checksum(None),
            signature_hex: sign_challenge(signer, 0),
            disclosure_acknowledged: true,
        }
    }

    #[test]
    fn blocks_bluetooth_unsafe_versions_eol_nano_s_and_unacknowledged_disclosure() {
        let signer = PrivateKeySigner::random();
        let base = sample_ledger_req(&signer);
        let other = PrivateKeySigner::random();

        // 1. Bluetooth / BLE, 2. unsafe Ledger app (< 1.11.0), 3. outdated Nano X fw (< 2.2.3),
        // 4. EOL Nano S, 5. outdated Trezor Safe 3 fw (< 2.7.0), 6. unacknowledged disclosure,
        // 7. tampered / mismatched hardware signature MUST all fail closed.
        let cases = [
            HardwareDeriveWalletRequest {
                transport: "bluetooth".to_owned(),
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                app_version: Some("1.10.4".to_owned()),
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                firmware_version: "2.1.0".to_owned(),
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                model: "nano_s".to_owned(),
                firmware_version: "2.1.0".to_owned(),
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                vendor: "trezor".to_owned(),
                model: "trezor_safe_3".to_owned(),
                firmware_version: "2.6.9".to_owned(),
                app_version: None,
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                disclosure_acknowledged: false,
                ..base.clone()
            },
            HardwareDeriveWalletRequest {
                device_address: other.address().to_checksum(None),
                ..base
            },
        ];
        for req in &cases {
            assert!(hardware_derive_wallet(req).is_err());
        }
    }

    #[test]
    fn usb_ledger_and_trezor_deterministically_derive_verified_railgun_wallets() {
        let signer = PrivateKeySigner::random();
        let ledger_req = sample_ledger_req(&signer);
        let d1 = hardware_derive_wallet(&ledger_req).expect("safe USB Ledger derives cleanly");
        assert_eq!(d1.custody_model, "hardware_derived_software");
        assert!(d1.private_address.starts_with("0zk"));
        assert_eq!(d1.phrase.split_whitespace().count(), 12);

        // Upgrading from Nano X to Stax with same Ledger seed recovers IDENTICAL 0zk wallet!
        let stax_req = HardwareDeriveWalletRequest {
            model: "stax".to_owned(),
            firmware_version: "1.4.0".to_owned(),
            ..ledger_req.clone()
        };
        let d2 =
            hardware_derive_wallet(&stax_req).expect("safe USB Stax recovers identical wallet");
        assert_eq!(d1.wallet_id, d2.wallet_id);
        assert_eq!(d1.private_address, d2.private_address);

        // Safe USB Trezor Safe 3 derives cleanly with distinct vendor domain separation!
        let trezor_req = HardwareDeriveWalletRequest {
            vendor: "trezor".to_owned(),
            model: "trezor_safe_3".to_owned(),
            firmware_version: "2.8.0".to_owned(),
            app_version: None,
            ..ledger_req
        };
        let d3 = hardware_derive_wallet(&trezor_req).expect("safe USB Trezor derives cleanly");
        assert!(d3.private_address.starts_with("0zk"));
        assert_ne!(d1.wallet_id, d3.wallet_id);
    }

    #[test]
    fn ledger_hid_apdu_and_trezor_wire_framing_round_trip() {
        let cfg_apdu = ledger_build_get_app_config_apdu();
        assert_eq!(cfg_apdu, [0xE0, 0x06, 0x00, 0x00, 0x00]);
        let parsed = ledger_parse_app_config_response(&[0x01, 1, 12, 0, 0x90, 0x00]).unwrap();
        assert_eq!(parsed, SemVer::new(1, 12, 0));

        let sign_apdus = ledger_build_sign_personal_message_apdus(0, &challenge_message(0));
        assert!(!sign_apdus.is_empty());
        let hid_packets = ledger_frame_hid_packets(&sign_apdus[0]);
        assert!(hid_packets.len() >= 2);
        let unframed = ledger_unframe_hid_packets(&hid_packets).expect("HID unframes cleanly");
        assert_eq!(unframed, sign_apdus[0]);

        let trezor_pkts = trezor_frame_wire_message(TREZOR_MSG_INITIALIZE, &[]);
        assert_eq!(trezor_pkts.len(), 1);
        assert_eq!(&trezor_pkts[0][0..3], b"?##");
    }
}
