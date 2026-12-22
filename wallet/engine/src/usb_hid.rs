//! Native 3-OS pure-Rust USB HID transport for Ledger & Trezor hardware wallets.
//!
//! Enforces USB-only physical transport on every OS (macOS IOKit `Transport == "USB"`,
//! Linux `hidraw` `BUS_USB == 0x0003`, Windows HID excluding Bluetooth/BLE device paths)
//! with zero external C crates or Swift dependencies.

use std::{
    fs,
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use alloy::primitives::{Address, keccak256};
use serde::{Deserialize, Serialize};

use crate::{
    hardware::{
        HID_PACKET_SIZE, HardwareDeviceInfo, SemVer, TREZOR_MSG_ETHEREUM_ADDRESS,
        inspect_device_status, ledger_build_get_address_apdu, ledger_build_get_app_config_apdu,
        ledger_frame_hid_packets, ledger_parse_app_config_response,
        ledger_parse_signature_response, ledger_unframe_hid_packets,
        trezor_build_get_address_packets, trezor_frame_wire_message, validate_device_policy,
    },
    protocol::Failure,
};

pub const LEDGER_VID: u16 = 0x2c97;
pub const TREZOR_VID: u16 = 0x1209;
pub const TREZOR_LEGACY_VID: u16 = 0x534c;
pub const LEDGER_USAGE_PAGE: u16 = 0xFFA0;
pub const TREZOR_USAGE_PAGE: u16 = 0xFF00;

const TREZOR_MSG_INITIALIZE: u16 = 0;
const TREZOR_MSG_FAILURE: u16 = 3;
const TREZOR_MSG_FEATURES: u16 = 17;
const TREZOR_MSG_BUTTON_REQUEST: u16 = 26;
const TREZOR_MSG_BUTTON_ACK: u16 = 27;
const TREZOR_MSG_ETH_TX_REQUEST: u16 = 59;
const TREZOR_MSG_ETH_TYPED_DATA_SIG: u16 = 465;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const SIGN_TIMEOUT: Duration = Duration::from_secs(60);
const LEDGER_FW_CACHE_TTL_SECS: u64 = 30 * 60;
const LEDGER_FW_CACHE_MAX_BYTES: u64 = 32 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LedgerFwCacheEntry {
    device_id: String,
    vendor_id: u16,
    product_id: u16,
    model: String,
    firmware_version: String,
    verified_at_unix: u64,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn ledger_fw_cache_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|d| d.join("Cloak"));
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".config").join("cloak"));
    base.map(|d| d.join("ledger-fw-cache.json"))
}

fn path_is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn read_ledger_fw_cache() -> Vec<LedgerFwCacheEntry> {
    let Some(path) = ledger_fw_cache_path() else {
        return Vec::new();
    };
    if path.parent().is_some_and(path_is_symlink) || path_is_symlink(&path) {
        return Vec::new();
    }
    let Ok(meta) = fs::metadata(&path) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > LEDGER_FW_CACHE_MAX_BYTES {
        return Vec::new();
    }
    let Ok(raw) = fs::read(&path) else {
        return Vec::new();
    };
    let now = now_unix_secs();
    serde_json::from_slice::<Vec<LedgerFwCacheEntry>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| {
            SemVer::parse(&e.firmware_version).is_some()
                && now.saturating_sub(e.verified_at_unix) <= LEDGER_FW_CACHE_TTL_SECS
        })
        .collect()
}

fn lookup_cached_ledger_fw(cand: &UsbHidCandidate, model: &str) -> Option<String> {
    read_ledger_fw_cache()
        .into_iter()
        .find(|e| {
            e.device_id == cand.device_id
                && e.vendor_id == cand.vendor_id
                && e.product_id == cand.product_id
                && e.model == model
        })
        .map(|e| e.firmware_version)
}

fn store_cached_ledger_fw(cand: &UsbHidCandidate, model: &str, fw: &str) {
    if SemVer::parse(fw).is_none() {
        return;
    }
    let Some(path) = ledger_fw_cache_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if path_is_symlink(parent) || path_is_symlink(&path) {
        return;
    }
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let mut entries = read_ledger_fw_cache();
    entries.retain(|e| {
        !(e.device_id == cand.device_id
            && e.vendor_id == cand.vendor_id
            && e.product_id == cand.product_id
            && e.model == model)
    });
    entries.push(LedgerFwCacheEntry {
        device_id: cand.device_id.clone(),
        vendor_id: cand.vendor_id,
        product_id: cand.product_id,
        model: model.to_owned(),
        firmware_version: fw.to_owned(),
        verified_at_unix: now_unix_secs(),
    });
    if entries.len() > 16 {
        let drop_n = entries.len() - 16;
        entries.drain(0..drop_n);
    }
    let Ok(bytes) = serde_json::to_vec(&entries) else {
        return;
    };
    let tmp = parent.join(format!(".ledger-fw-cache.{}.tmp", std::process::id()));
    if path_is_symlink(&tmp) {
        return;
    }
    #[cfg(unix)]
    let write_ok = {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(&bytes))
            .is_ok()
    };
    #[cfg(not(unix))]
    let write_ok = fs::write(&tmp, &bytes).is_ok();
    if write_ok {
        let _ = fs::rename(&tmp, &path);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

#[derive(Clone, Debug)]
struct UsbHidCandidate {
    device_id: String,
    vendor_id: u16,
    product_id: u16,
    product_name: Option<String>,
    os_path: String,
}

trait HidChannel {
    fn write_packet(&mut self, packet: &[u8; HID_PACKET_SIZE]) -> Result<(), Failure>;
    fn read_packet(&mut self, timeout: Duration) -> Result<[u8; HID_PACKET_SIZE], Failure>;
}

fn classify_ledger_pid(pid: u16) -> Option<&'static str> {
    match pid {
        0x0001 => Some("nano_s"),
        0x0004 => Some("nano_x"),
        0x0005 => Some("nano_s_plus"),
        0x0006 => Some("stax"),
        0x0007 => Some("flex"),
        _ => match pid >> 8 {
            0x10 => Some("nano_s"),
            0x40 => Some("nano_x"),
            0x50 => Some("nano_s_plus"),
            0x60 => Some("stax"),
            0x70 => Some("flex"),
            _ => None,
        },
    }
}

fn classify_trezor_model(
    vid: u16,
    pid: u16,
    name: Option<&str>,
    feature_model: Option<&str>,
) -> Option<&'static str> {
    if let Some(fm) = feature_model.map(str::trim) {
        match fm {
            "1" => return Some("trezor_one"),
            "T" => return Some("trezor_model_t"),
            "T2B1" => return Some("trezor_safe_3"),
            "T3T1" | "T3B1" => return Some("trezor_safe_5"),
            _ => {}
        }
    }
    if vid == TREZOR_LEGACY_VID && pid == 0x0001 {
        return Some("trezor_one");
    }
    if vid == TREZOR_VID && matches!(pid, 0x53c0 | 0x53c1) {
        let lower = name.unwrap_or("").to_ascii_lowercase();
        if lower.contains("safe 5") || lower.contains("safe5") {
            return Some("trezor_safe_5");
        }
        if lower.contains("safe 3") || lower.contains("safe3") {
            return Some("trezor_safe_3");
        }
        if lower.contains("model t") || lower.contains("trezor t") {
            return Some("trezor_model_t");
        }
        if lower.contains("one") {
            return Some("trezor_one");
        }
        return Some("trezor_model_unverified");
    }
    None
}

fn ledger_exchange_apdu(
    chan: &mut dyn HidChannel,
    apdu: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, Failure> {
    for pkt in ledger_frame_hid_packets(apdu) {
        chan.write_packet(&pkt)?;
    }
    let deadline = Instant::now() + timeout;
    let first = chan.read_packet(timeout)?;
    if first[0] != 0x01 || first[1] != 0x01 || first[2] != 0x05 {
        return Err(Failure::rejected(
            "Unexpected Ledger USB HID frame header.",
            "usb_hid ledger_hdr",
        ));
    }
    let total_len = usize::from(u16::from_be_bytes([first[5], first[6]]));
    if total_len == 0 || total_len > 1024 {
        return Err(Failure::rejected(
            "Invalid Ledger USB HID response length.",
            "usb_hid ledger_len",
        ));
    }
    let mut packets = vec![first];
    let mut received = total_len.min(HID_PACKET_SIZE - 7);
    while received < total_len {
        let rem = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                Failure::rejected(
                    "Timed out waiting for Ledger USB HID response.",
                    "usb_hid ledger_timeout",
                )
            })?;
        let pkt = chan.read_packet(rem)?;
        packets.push(pkt);
        received = received.saturating_add(HID_PACKET_SIZE - 5);
    }
    ledger_unframe_hid_packets(&packets)
}

fn trezor_read_wire_message(
    chan: &mut dyn HidChannel,
    timeout: Duration,
) -> Result<(u16, Vec<u8>), Failure> {
    let deadline = Instant::now() + timeout;
    let first = chan.read_packet(timeout)?;
    if first[0] != b'?' || first[1] != b'#' || first[2] != b'#' {
        return Err(Failure::rejected(
            "Unexpected Trezor USB HID wire header.",
            "usb_hid trezor_hdr",
        ));
    }
    let msg_type = u16::from_be_bytes([first[3], first[4]]);
    let total_len = u32::from_be_bytes([first[5], first[6], first[7], first[8]]) as usize;
    if total_len > 65_536 {
        return Err(Failure::rejected(
            "Trezor USB HID message exceeds maximum safe size.",
            "usb_hid trezor_len",
        ));
    }
    let mut payload = Vec::with_capacity(total_len);
    let first_take = total_len.min(HID_PACKET_SIZE - 9);
    payload.extend_from_slice(&first[9..9 + first_take]);
    while payload.len() < total_len {
        let rem = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                Failure::rejected(
                    "Timed out waiting for Trezor USB HID response.",
                    "usb_hid trezor_timeout",
                )
            })?;
        let pkt = chan.read_packet(rem)?;
        if pkt[0] != b'?' {
            return Err(Failure::rejected(
                "Malformed Trezor USB HID continuation frame.",
                "usb_hid trezor_cont",
            ));
        }
        let take = (total_len - payload.len()).min(HID_PACKET_SIZE - 1);
        payload.extend_from_slice(&pkt[1..1 + take]);
    }
    Ok((msg_type, payload))
}

fn trezor_write_wire_message(
    chan: &mut dyn HidChannel,
    msg_type: u16,
    payload: &[u8],
) -> Result<(), Failure> {
    for pkt in trezor_frame_wire_message(msg_type, payload) {
        chan.write_packet(&pkt)?;
    }
    Ok(())
}

// Minimal protobuf wire reader (varint = 0, length-delimited = 2) for Trezor replies.
struct PbField<'a> {
    number: u32,
    wire_type: u8,
    varint: u64,
    bytes: &'a [u8],
}

fn pb_read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        out |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
        shift += 7;
    }
    None
}

fn pb_decode_fields(buf: &[u8]) -> Vec<PbField<'_>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        let Some(tag) = pb_read_varint(buf, &mut pos) else {
            break;
        };
        let number = (tag >> 3) as u32;
        let wire_type = (tag & 0x07) as u8;
        match wire_type {
            0 => {
                let Some(v) = pb_read_varint(buf, &mut pos) else {
                    break;
                };
                out.push(PbField {
                    number,
                    wire_type,
                    varint: v,
                    bytes: &[],
                });
            }
            1 => {
                if pos + 8 > buf.len() {
                    break;
                }
                pos += 8;
            }
            2 => {
                let Some(len) = pb_read_varint(buf, &mut pos).map(|n| n as usize) else {
                    break;
                };
                if pos + len > buf.len() {
                    break;
                }
                let slice = &buf[pos..pos + len];
                pos += len;
                out.push(PbField {
                    number,
                    wire_type,
                    varint: 0,
                    bytes: slice,
                });
            }
            5 => {
                if pos + 4 > buf.len() {
                    break;
                }
                pos += 4;
            }
            _ => break,
        }
    }
    out
}

fn parse_trezor_features(payload: &[u8]) -> (Option<String>, Option<String>) {
    let mut major = None;
    let mut minor = None;
    let mut patch = None;
    let mut model = None;
    for f in pb_decode_fields(payload) {
        match (f.number, f.wire_type) {
            (2, 0) => major = Some(f.varint),
            (3, 0) => minor = Some(f.varint),
            (4, 0) => patch = Some(f.varint),
            (21, 2) => {
                if let Ok(s) = std::str::from_utf8(f.bytes)
                    && !s.trim().is_empty()
                {
                    model = Some(s.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    let fw = match (major, minor, patch) {
        (Some(a), Some(b), Some(c)) => Some(format!("{a}.{b}.{c}")),
        _ => None,
    };
    (fw, model)
}

fn parse_ledger_get_app_and_version(resp: &[u8]) -> Option<(String, String)> {
    if resp.len() < 5 || resp[resp.len() - 2..] != [0x90, 0x00] || resp[0] != 0x01 {
        return None;
    }
    let name_len = usize::from(resp[1]);
    if 2 + name_len + 1 > resp.len() - 2 {
        return None;
    }
    let name = std::str::from_utf8(&resp[2..2 + name_len]).ok()?.to_owned();
    let ver_pos = 2 + name_len;
    let ver_len = usize::from(resp[ver_pos]);
    if ver_pos + 1 + ver_len > resp.len() - 2 {
        return None;
    }
    let ver = std::str::from_utf8(&resp[ver_pos + 1..ver_pos + 1 + ver_len])
        .ok()?
        .to_owned();
    Some((name, ver))
}

struct LedgerLiveProbe {
    firmware_version: String,
    app_version: Option<String>,
    on_dashboard: bool,
    device_address: Option<Address>,
}

fn parse_ledger_address_response(resp: &[u8]) -> Option<Address> {
    if resp.len() < 44 || resp[resp.len() - 2..] != [0x90, 0x00] {
        return None;
    }
    let body = &resp[..resp.len() - 2];
    let pk_len = usize::from(*body.first()?);
    if 1 + pk_len + 1 > body.len() {
        return None;
    }
    let pk = &body[1..1 + pk_len];
    let addr_len = usize::from(body[1 + pk_len]);
    let addr_start = 2 + pk_len;
    if addr_len != 40 || addr_start + addr_len > body.len() {
        return None;
    }
    let addr_ascii = std::str::from_utf8(&body[addr_start..addr_start + addr_len]).ok()?;
    let addr = Address::from_str(&format!("0x{addr_ascii}")).ok()?;
    if addr.is_zero() {
        return None;
    }
    if pk_len == 65 && pk[0] == 0x04 {
        let derived = Address::from_slice(&keccak256(&pk[1..65])[12..32]);
        if derived != addr {
            return None;
        }
    }
    Some(addr)
}

fn probe_ledger_address(chan: &mut dyn HidChannel, account_index: u32) -> Option<Address> {
    let apdu = ledger_build_get_address_apdu(account_index);
    let resp = ledger_exchange_apdu(chan, &apdu, PROBE_TIMEOUT).ok()?;
    parse_ledger_address_response(&resp)
}

fn probe_ledger_live(
    cand: &UsbHidCandidate,
    model: &str,
    chan: &mut dyn HidChannel,
    account_index: u32,
) -> LedgerLiveProbe {
    let mut eth_app_ver = None;
    let mut fw_ver = "0.0.0".to_owned();
    let mut on_dashboard = false;
    if let Ok(cfg_resp) =
        ledger_exchange_apdu(chan, &ledger_build_get_app_config_apdu(), PROBE_TIMEOUT)
        && let Ok(ver) = ledger_parse_app_config_response(&cfg_resp)
    {
        eth_app_ver = Some(ver.to_string());
    }
    // BOLOS getAppAndVersion (`B0 01 00 00 00`): reports open app name + version (or "BOLOS" + OS version).
    if let Ok(app_resp) = ledger_exchange_apdu(chan, &[0xB0, 0x01, 0x00, 0x00, 0x00], PROBE_TIMEOUT)
        && let Some((name, ver)) = parse_ledger_get_app_and_version(&app_resp)
    {
        if name.eq_ignore_ascii_case("BOLOS") {
            on_dashboard = true;
            fw_ver = ver;
        } else if name.to_ascii_lowercase().contains("ethereum") && eth_app_ver.is_none() {
            eth_app_ver = Some(ver);
        }
    }
    // Best-effort BOLOS getVersion (`E0 01 00 00 00`) for OS firmware version string.
    if fw_ver == "0.0.0"
        && let Ok(v_resp) =
            ledger_exchange_apdu(chan, &[0xE0, 0x01, 0x00, 0x00, 0x00], PROBE_TIMEOUT)
        && v_resp.len() > 7
        && v_resp[v_resp.len() - 2..] == [0x90, 0x00]
    {
        let se_len = usize::from(v_resp[4]);
        if 5 + se_len <= v_resp.len() - 2
            && let Ok(se_str) = std::str::from_utf8(&v_resp[5..5 + se_len])
        {
            let cleaned = se_str.trim_matches('\0').trim();
            if !cleaned.is_empty() {
                fw_ver = cleaned.to_owned();
            }
        }
    }
    if SemVer::parse(&fw_ver).is_some() {
        store_cached_ledger_fw(cand, model, &fw_ver);
    } else if eth_app_ver.is_some()
        && let Some(cached) = lookup_cached_ledger_fw(cand, model)
    {
        fw_ver = cached;
    }
    let device_address = if eth_app_ver.is_some() {
        probe_ledger_address(chan, account_index)
    } else {
        None
    };
    LedgerLiveProbe {
        firmware_version: fw_ver,
        app_version: eth_app_ver,
        on_dashboard,
        device_address,
    }
}

fn probe_trezor_versions(chan: &mut dyn HidChannel) -> (String, Option<String>) {
    if trezor_write_wire_message(chan, TREZOR_MSG_INITIALIZE, &[]).is_ok()
        && let Ok((TREZOR_MSG_FEATURES, payload)) = trezor_read_wire_message(chan, PROBE_TIMEOUT)
    {
        let (fw, model) = parse_trezor_features(&payload);
        return (fw.unwrap_or_else(|| "0.0.0".into()), model);
    }
    ("0.0.0".to_owned(), None)
}

fn probe_trezor_address(chan: &mut dyn HidChannel, account_index: u32) -> Option<Address> {
    for pkt in trezor_build_get_address_packets(account_index) {
        chan.write_packet(&pkt).ok()?;
    }
    let (msg_type, payload) = trezor_read_wire_message(chan, PROBE_TIMEOUT).ok()?;
    if msg_type != TREZOR_MSG_ETHEREUM_ADDRESS {
        return None;
    }
    for f in pb_decode_fields(&payload) {
        if f.wire_type != 2 {
            continue;
        }
        if f.number == 2
            && let Ok(s) = std::str::from_utf8(f.bytes)
            && let Ok(addr) = Address::from_str(s.trim())
            && !addr.is_zero()
        {
            return Some(addr);
        }
        if f.number == 1 && f.bytes.len() == 20 {
            let addr = Address::from_slice(f.bytes);
            if !addr.is_zero() {
                return Some(addr);
            }
        }
    }
    None
}

/// Enumerates physically attached Ledger & Trezor USB HID hardware wallets on macOS, Linux,
/// and Windows, probing live firmware/app versions and Ethereum address at `account_index`.
pub fn enumerate_usb_hid_devices(account_index: u32) -> Vec<HardwareDeviceInfo> {
    let candidates = platform::enumerate_candidates();
    let mut out = Vec::new();
    for cand in candidates {
        if cand.vendor_id == LEDGER_VID {
            let Some(model) = classify_ledger_pid(cand.product_id) else {
                continue;
            };
            if model == "nano_s" {
                out.push(inspect_device_status(
                    cand.device_id,
                    "ledger".into(),
                    model.into(),
                    "usb_hid".into(),
                    "0.0.0".into(),
                    None,
                ));
                continue;
            }
            let probe = if let Ok(mut chan) = platform::open_channel(&cand.os_path) {
                probe_ledger_live(&cand, model, chan.as_mut(), account_index)
            } else {
                LedgerLiveProbe {
                    firmware_version: "0.0.0".into(),
                    app_version: None,
                    on_dashboard: false,
                    device_address: None,
                }
            };
            let mut info = inspect_device_status(
                cand.device_id,
                "ledger".into(),
                model.into(),
                "usb_hid".into(),
                probe.firmware_version.clone(),
                probe.app_version.clone(),
            );
            info.device_address = probe.device_address.map(|a| a.to_checksum(None));
            if !info.version_allowed {
                if probe.on_dashboard && SemVer::parse(&probe.firmware_version).is_some() {
                    if validate_device_policy(
                        "ledger",
                        model,
                        "usb_hid",
                        &probe.firmware_version,
                        Some("1.11.0"),
                    )
                    .is_ok()
                    {
                        info.block_reason = Some(format!(
                            "Firmware {} verified on Ledger Dashboard. Open the Ethereum app and click Rescan USB.",
                            probe.firmware_version
                        ));
                    }
                } else if let Some(ref app_v) = probe.app_version
                    && SemVer::parse(&probe.firmware_version).is_none()
                {
                    info.firmware_version = "unverified".into();
                    info.block_reason = Some(format!(
                        concat!(
                            "Ethereum app {} verified over USB. Exit briefly to Ledger Dashboard ",
                            "and click Rescan USB once to verify OS firmware, then reopen Ethereum."
                        ),
                        app_v
                    ));
                }
            }
            out.push(info);
        } else if matches!(cand.vendor_id, TREZOR_VID | TREZOR_LEGACY_VID) {
            let (fw, feature_model, addr) =
                if let Ok(mut chan) = platform::open_channel(&cand.os_path) {
                    let (fw, fm) = probe_trezor_versions(chan.as_mut());
                    let addr = probe_trezor_address(chan.as_mut(), account_index);
                    (fw, fm, addr)
                } else {
                    ("0.0.0".to_owned(), None, None)
                };
            let Some(model) = classify_trezor_model(
                cand.vendor_id,
                cand.product_id,
                cand.product_name.as_deref(),
                feature_model.as_deref(),
            ) else {
                continue;
            };
            let mut info = inspect_device_status(
                cand.device_id,
                "trezor".into(),
                model.into(),
                "usb_hid".into(),
                fw,
                None,
            );
            info.device_address = addr.map(|a| a.to_checksum(None));
            out.push(info);
        }
    }
    out
}

fn candidate_matches(cand: &UsbHidCandidate, vendor: &str, model: &str) -> bool {
    if vendor == "ledger" {
        cand.vendor_id == LEDGER_VID
            && classify_ledger_pid(cand.product_id).is_some_and(|m| m != "nano_s" && m == model)
    } else if vendor == "trezor" {
        matches!(cand.vendor_id, TREZOR_VID | TREZOR_LEGACY_VID)
            && classify_trezor_model(
                cand.vendor_id,
                cand.product_id,
                cand.product_name.as_deref(),
                None,
            )
            .is_some_and(|m| m == model || m == "trezor_model_unverified")
    } else {
        false
    }
}

fn find_target_candidate(
    vendor: &str,
    model: &str,
    device_id: Option<&str>,
) -> Result<UsbHidCandidate, Failure> {
    if vendor == "ledger" && model == "nano_s" {
        return Err(Failure::rejected(
            "Legacy Ledger Nano S firmware is end-of-life and blocked for USB signing.",
            "usb_hid ledger_eol",
        ));
    }
    let cands = platform::enumerate_candidates();
    if let Some(id) = device_id.map(str::trim).filter(|s| !s.is_empty()) {
        let found = cands.into_iter().find(|c| c.device_id == id).ok_or_else(|| {
            Failure::rejected(
                format!(
                    "Requested USB HID device '{id}' is not connected. Reconnect it or rescan before signing."
                ),
                "usb_hid device_not_found",
            )
        })?;
        if !candidate_matches(&found, vendor, model) {
            return Err(Failure::rejected(
                "Selected USB HID device does not match the requested vendor/model or is blocked.",
                "usb_hid device_mismatch",
            ));
        }
        return Ok(found);
    }
    cands
        .into_iter()
        .find(|c| candidate_matches(c, vendor, model))
        .ok_or_else(|| {
            Failure::rejected(
                format!(
                    "No matching {vendor} {model} USB HID device connected. Plug in over USB cable and open the Ethereum app."
                ),
                "usb_hid device_not_found",
            )
        })
}

/// Executes a Ledger APDU sequence (`0x04` EIP-1559 or `0x0C` EIP-712) over native USB HID
/// after re-verifying live device policy and hardware Ethereum address on the opened channel.
pub fn execute_ledger_apdus_over_usb(
    model: &str,
    device_id: Option<&str>,
    account_index: u32,
    expected_addr: Address,
    apdus: &[Vec<u8>],
) -> Result<[u8; 65], Failure> {
    if apdus.is_empty() {
        return Err(Failure::invalid_request(
            "Ledger signing APDU sequence is empty.",
            "usb_hid ledger_empty",
        ));
    }
    let cand = find_target_candidate("ledger", model, device_id)?;
    let mut chan = platform::open_channel(&cand.os_path)?;
    let probe = probe_ledger_live(&cand, model, chan.as_mut(), account_index);
    validate_device_policy(
        "ledger",
        model,
        "usb_hid",
        &probe.firmware_version,
        probe.app_version.as_deref(),
    )?;
    let live_addr = probe.device_address.ok_or_else(|| {
        Failure::rejected(
            "Could not read Ledger Ethereum address over USB. Unlock the device and open the Ethereum app.",
            "usb_hid ledger_addr_missing",
        )
    })?;
    if live_addr != expected_addr {
        return Err(Failure::rejected(
            format!(
                "Connected Ledger address {} does not match reviewed hardware signer {}.",
                live_addr.to_checksum(None),
                expected_addr.to_checksum(None)
            ),
            "usb_hid ledger_addr_mismatch",
        ));
    }
    for (idx, apdu) in apdus.iter().enumerate() {
        let is_last = idx + 1 == apdus.len();
        let timeout = if is_last { SIGN_TIMEOUT } else { PROBE_TIMEOUT };
        let resp = ledger_exchange_apdu(chan.as_mut(), apdu, timeout)?;
        if is_last {
            return ledger_parse_signature_response(&resp);
        }
        if resp.len() < 2 || resp[resp.len() - 2..] != [0x90, 0x00] {
            return Err(Failure::rejected(
                "Ledger rejected an intermediate transaction chunk over USB HID.",
                "usb_hid ledger_chunk_err",
            ));
        }
    }
    Err(Failure::rejected(
        "Ledger USB HID signing completed without returning a signature.",
        "usb_hid ledger_no_sig",
    ))
}

fn pad_be_32(src: &[u8], place: &'static str) -> Result<[u8; 32], Failure> {
    if src.is_empty() || src.len() > 32 {
        return Err(Failure::rejected(
            "Hardware device returned an invalid ECDSA scalar length.",
            place,
        ));
    }
    let mut out = [0u8; 32];
    out[32 - src.len()..].copy_from_slice(src);
    Ok(out)
}

/// Executes a Trezor framed wire signing sequence (`452` EIP-1559 or `464` EIP-712) over native
/// USB HID after re-verifying live device model/firmware policy and hardware Ethereum address.
pub fn execute_trezor_packets_over_usb(
    model: &str,
    device_id: Option<&str>,
    account_index: u32,
    expected_addr: Address,
    packets: &[[u8; HID_PACKET_SIZE]],
    is_typed_hash: bool,
) -> Result<[u8; 65], Failure> {
    if packets.is_empty() {
        return Err(Failure::invalid_request(
            "Trezor signing packet sequence is empty.",
            "usb_hid trezor_empty",
        ));
    }
    let cand = find_target_candidate("trezor", model, device_id)?;
    let mut chan = platform::open_channel(&cand.os_path)?;
    let (probed_fw, feature_model) = probe_trezor_versions(chan.as_mut());
    let live_model = classify_trezor_model(
        cand.vendor_id,
        cand.product_id,
        cand.product_name.as_deref(),
        feature_model.as_deref(),
    );
    if live_model != Some(model) {
        return Err(Failure::rejected(
            "Connected Trezor model could not be verified against the requested model.",
            "usb_hid trezor_model_mismatch",
        ));
    }
    validate_device_policy("trezor", model, "usb_hid", &probed_fw, None)?;
    let live_addr = probe_trezor_address(chan.as_mut(), account_index).ok_or_else(|| {
        Failure::rejected(
            "Could not read Trezor Ethereum address over USB. Unlock the device and retry.",
            "usb_hid trezor_addr_missing",
        )
    })?;
    if live_addr != expected_addr {
        return Err(Failure::rejected(
            format!(
                "Connected Trezor address {} does not match reviewed hardware signer {}.",
                live_addr.to_checksum(None),
                expected_addr.to_checksum(None)
            ),
            "usb_hid trezor_addr_mismatch",
        ));
    }
    for pkt in packets {
        chan.write_packet(pkt)?;
    }
    let deadline = Instant::now() + SIGN_TIMEOUT;
    loop {
        let rem = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                Failure::rejected(
                    "Timed out waiting for Trezor on-device confirmation.",
                    "usb_hid trezor_confirm_timeout",
                )
            })?;
        let (msg_type, payload) = trezor_read_wire_message(chan.as_mut(), rem)?;
        match msg_type {
            TREZOR_MSG_BUTTON_REQUEST => {
                trezor_write_wire_message(chan.as_mut(), TREZOR_MSG_BUTTON_ACK, &[])?;
            }
            TREZOR_MSG_FAILURE => {
                let reason = pb_decode_fields(&payload)
                    .into_iter()
                    .find(|f| f.number == 2 && f.wire_type == 2)
                    .and_then(|f| std::str::from_utf8(f.bytes).ok())
                    .unwrap_or("Signing cancelled or rejected on Trezor device.");
                return Err(Failure::rejected(reason, "usb_hid trezor_failure"));
            }
            TREZOR_MSG_ETH_TX_REQUEST if !is_typed_hash => {
                let mut v = None;
                let mut r: Option<&[u8]> = None;
                let mut s: Option<&[u8]> = None;
                for f in pb_decode_fields(&payload) {
                    match (f.number, f.wire_type) {
                        (2, 0) => v = Some(f.varint),
                        (3, 2) => r = Some(f.bytes),
                        (4, 2) => s = Some(f.bytes),
                        _ => {}
                    }
                }
                let (Some(v_raw), Some(r_raw), Some(s_raw)) = (v, r, s) else {
                    return Err(Failure::rejected(
                        "Trezor EthereumTxRequest did not include complete (v, r, s) signature.",
                        "usb_hid trezor_tx_incomplete",
                    ));
                };
                let r_arr = pad_be_32(r_raw, "usb_hid trezor_r")?;
                let s_arr = pad_be_32(s_raw, "usb_hid trezor_s")?;
                let v_u8 = u8::try_from(v_raw)
                    .map(|b| if b < 27 { b.saturating_add(27) } else { b })
                    .unwrap_or(0);
                if !matches!(v_u8, 27 | 28) {
                    return Err(Failure::rejected(
                        "Trezor returned an invalid ECDSA recovery byte.",
                        "usb_hid trezor_v",
                    ));
                }
                let mut sig = [0u8; 65];
                sig[0..32].copy_from_slice(&r_arr);
                sig[32..64].copy_from_slice(&s_arr);
                sig[64] = v_u8;
                return Ok(sig);
            }
            TREZOR_MSG_ETH_TYPED_DATA_SIG if is_typed_hash => {
                let raw = pb_decode_fields(&payload)
                    .into_iter()
                    .find(|f| f.number == 2 && f.wire_type == 2)
                    .map(|f| f.bytes)
                    .unwrap_or(&[]);
                if raw.len() != 65 {
                    return Err(Failure::rejected(
                        "Trezor typed-data signature was not 65 bytes.",
                        "usb_hid trezor_eip712_len",
                    ));
                }
                let mut sig = [0u8; 65];
                sig.copy_from_slice(raw);
                if sig[64] < 27 {
                    sig[64] = sig[64].saturating_add(27);
                }
                if !matches!(sig[64], 27 | 28) {
                    return Err(Failure::rejected(
                        "Trezor typed-data signature recovery byte is invalid.",
                        "usb_hid trezor_eip712_v",
                    ));
                }
                return Ok(sig);
            }
            other => {
                return Err(Failure::rejected(
                    format!("Unexpected Trezor USB HID message type {other} during signing."),
                    "usb_hid trezor_unexpected_msg",
                ));
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::ptr;

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFSetRef = *const c_void;
    type CFRunLoopRef = *const c_void;
    type IOHIDManagerRef = *mut c_void;
    type IOHIDDeviceRef = *mut c_void;
    type IOReturn = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    const K_IO_HID_REPORT_TYPE_OUTPUT: u32 = 1;
    const K_IO_RETURN_SUCCESS: IOReturn = 0;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFAllocatorDefault: CFAllocatorRef;
        static kCFRunLoopDefaultMode: CFStringRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_ext: u8,
        ) -> CFStringRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut u8,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFNumberGetValue(number: CFTypeRef, the_type: isize, value_ptr: *mut c_void) -> u8;
        fn CFSetGetCount(the_set: CFSetRef) -> isize;
        fn CFSetGetValues(the_set: CFSetRef, values: *mut CFTypeRef);
        fn CFRunLoopGetCurrent() -> CFRunLoopRef;
        fn CFRunLoopRunInMode(
            mode: CFStringRef,
            seconds: f64,
            return_after_source_handled: u8,
        ) -> i32;
    }

    type IOHIDReportCallback = unsafe extern "C" fn(
        context: *mut c_void,
        result: IOReturn,
        sender: *mut c_void,
        report_type: u32,
        report_id: u32,
        report: *mut u8,
        report_length: isize,
    );

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: u32) -> IOHIDManagerRef;
        fn IOHIDManagerSetDeviceMatching(manager: IOHIDManagerRef, matching: CFTypeRef);
        fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: u32) -> IOReturn;
        fn IOHIDManagerClose(manager: IOHIDManagerRef, options: u32) -> IOReturn;
        fn IOHIDManagerCopyDevices(manager: IOHIDManagerRef) -> CFSetRef;
        fn IOHIDDeviceGetProperty(device: IOHIDDeviceRef, key: CFStringRef) -> CFTypeRef;
        fn IOHIDDeviceOpen(device: IOHIDDeviceRef, options: u32) -> IOReturn;
        fn IOHIDDeviceClose(device: IOHIDDeviceRef, options: u32) -> IOReturn;
        fn IOHIDDeviceSetReport(
            device: IOHIDDeviceRef,
            report_type: u32,
            report_id: isize,
            report: *const u8,
            report_length: isize,
        ) -> IOReturn;
        fn IOHIDDeviceRegisterInputReportCallback(
            device: IOHIDDeviceRef,
            report: *mut u8,
            report_length: isize,
            callback: Option<IOHIDReportCallback>,
            context: *mut c_void,
        );
        fn IOHIDDeviceScheduleWithRunLoop(
            device: IOHIDDeviceRef,
            run_loop: CFRunLoopRef,
            run_loop_mode: CFStringRef,
        );
        fn IOHIDDeviceUnscheduleFromRunLoop(
            device: IOHIDDeviceRef,
            run_loop: CFRunLoopRef,
            run_loop_mode: CFStringRef,
        );
    }

    fn cf_str(s: &str) -> CFStringRef {
        unsafe {
            CFStringCreateWithBytes(
                kCFAllocatorDefault,
                s.as_ptr(),
                s.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        }
    }

    fn prop_i64(dev: IOHIDDeviceRef, key: &str) -> Option<i64> {
        let k = cf_str(key);
        if k.is_null() {
            return None;
        }
        let val = unsafe { IOHIDDeviceGetProperty(dev, k) };
        unsafe { CFRelease(k) };
        if val.is_null() || unsafe { CFGetTypeID(val) != CFNumberGetTypeID() } {
            return None;
        }
        let mut out = 0i64;
        let ok = unsafe {
            CFNumberGetValue(
                val,
                K_CF_NUMBER_SINT64_TYPE,
                (&raw mut out).cast::<c_void>(),
            )
        };
        (ok != 0).then_some(out)
    }

    fn prop_string(dev: IOHIDDeviceRef, key: &str) -> Option<String> {
        let k = cf_str(key);
        if k.is_null() {
            return None;
        }
        let val = unsafe { IOHIDDeviceGetProperty(dev, k) };
        unsafe { CFRelease(k) };
        if val.is_null() || unsafe { CFGetTypeID(val) != CFStringGetTypeID() } {
            return None;
        }
        let mut buf = [0u8; 256];
        let ok = unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        std::str::from_utf8(&buf[..end])
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    fn with_hid_devices<F>(mut visit: F)
    where
        F: FnMut(IOHIDDeviceRef),
    {
        let mgr = unsafe { IOHIDManagerCreate(kCFAllocatorDefault, 0) };
        if mgr.is_null() {
            return;
        }
        unsafe {
            IOHIDManagerSetDeviceMatching(mgr, ptr::null());
        }
        if unsafe { IOHIDManagerOpen(mgr, 0) } != K_IO_RETURN_SUCCESS {
            unsafe { CFRelease(mgr.cast()) };
            return;
        }
        let set = unsafe { IOHIDManagerCopyDevices(mgr) };
        if !set.is_null() {
            let count = unsafe { CFSetGetCount(set) };
            if count > 0 {
                let mut devs = vec![ptr::null(); count as usize];
                unsafe { CFSetGetValues(set, devs.as_mut_ptr()) };
                for dev in devs {
                    if !dev.is_null() {
                        visit(dev as IOHIDDeviceRef);
                    }
                }
            }
            unsafe { CFRelease(set) };
        }
        unsafe {
            IOHIDManagerClose(mgr, 0);
            CFRelease(mgr.cast());
        }
    }

    fn device_matches_usb_wallet(dev: IOHIDDeviceRef) -> Option<UsbHidCandidate> {
        let transport = prop_string(dev, "Transport")?;
        if !transport.eq_ignore_ascii_case("USB") {
            return None;
        }
        let vid = u16::try_from(prop_i64(dev, "VendorID")?).ok()?;
        let pid = u16::try_from(prop_i64(dev, "ProductID")?).ok()?;
        let usage_page = prop_i64(dev, "PrimaryUsagePage").and_then(|v| u16::try_from(v).ok());
        if vid == LEDGER_VID {
            if usage_page != Some(LEDGER_USAGE_PAGE) {
                return None;
            }
        } else if matches!(vid, TREZOR_VID | TREZOR_LEGACY_VID) {
            if usage_page != Some(TREZOR_USAGE_PAGE) {
                return None;
            }
        } else {
            return None;
        }
        let loc = prop_i64(dev, "LocationID").unwrap_or(0) as u64;
        let device_id = format!("usb-{vid:04x}-{pid:04x}-{loc:08x}");
        Some(UsbHidCandidate {
            os_path: device_id.clone(),
            device_id,
            vendor_id: vid,
            product_id: pid,
            product_name: prop_string(dev, "Product"),
        })
    }

    pub(super) fn enumerate_candidates() -> Vec<UsbHidCandidate> {
        let mut out = Vec::new();
        with_hid_devices(|dev| {
            if let Some(c) = device_matches_usb_wallet(dev)
                && !out
                    .iter()
                    .any(|e: &UsbHidCandidate| e.device_id == c.device_id)
            {
                out.push(c);
            }
        });
        out
    }

    struct PacketQueue(VecDeque<[u8; HID_PACKET_SIZE]>);

    struct MacHidChannel {
        dev: IOHIDDeviceRef,
        run_loop: CFRunLoopRef,
        rx_buf: Box<[u8; HID_PACKET_SIZE]>,
        queue: Box<PacketQueue>,
    }

    unsafe extern "C" fn input_report_cb(
        context: *mut c_void,
        result: IOReturn,
        _sender: *mut c_void,
        _report_type: u32,
        _report_id: u32,
        report: *mut u8,
        report_length: isize,
    ) {
        if result != K_IO_RETURN_SUCCESS
            || context.is_null()
            || report.is_null()
            || report_length <= 0
        {
            return;
        }
        let queue = unsafe { &mut *(context as *mut PacketQueue) };
        let mut pkt = [0u8; HID_PACKET_SIZE];
        let copy_len = (report_length as usize).min(HID_PACKET_SIZE);
        unsafe { ptr::copy_nonoverlapping(report, pkt.as_mut_ptr(), copy_len) };
        queue.0.push_back(pkt);
    }

    impl Drop for MacHidChannel {
        fn drop(&mut self) {
            unsafe {
                IOHIDDeviceRegisterInputReportCallback(
                    self.dev,
                    self.rx_buf.as_mut_ptr(),
                    HID_PACKET_SIZE as isize,
                    None,
                    ptr::null_mut(),
                );
                IOHIDDeviceUnscheduleFromRunLoop(self.dev, self.run_loop, kCFRunLoopDefaultMode);
                IOHIDDeviceClose(self.dev, 0);
                CFRelease(self.dev.cast());
            }
        }
    }

    impl HidChannel for MacHidChannel {
        fn write_packet(&mut self, packet: &[u8; HID_PACKET_SIZE]) -> Result<(), Failure> {
            let rc = unsafe {
                IOHIDDeviceSetReport(
                    self.dev,
                    K_IO_HID_REPORT_TYPE_OUTPUT,
                    0,
                    packet.as_ptr(),
                    HID_PACKET_SIZE as isize,
                )
            };
            if rc != K_IO_RETURN_SUCCESS {
                return Err(Failure::rejected(
                    format!("macOS USB HID write failed (IOReturn 0x{rc:08x})."),
                    "usb_hid mac_write",
                ));
            }
            Ok(())
        }

        fn read_packet(&mut self, timeout: Duration) -> Result<[u8; HID_PACKET_SIZE], Failure> {
            let deadline = Instant::now() + timeout;
            loop {
                if let Some(pkt) = self.queue.0.pop_front() {
                    return Ok(pkt);
                }
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(Failure::rejected(
                        "Timed out waiting for macOS USB HID input report.",
                        "usb_hid mac_read_timeout",
                    ));
                };
                if rem.is_zero() {
                    return Err(Failure::rejected(
                        "Timed out waiting for macOS USB HID input report.",
                        "usb_hid mac_read_timeout",
                    ));
                }
                let slice = rem.as_secs_f64().min(0.25);
                unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, slice, 1) };
            }
        }
    }

    pub(super) fn open_channel(os_path: &str) -> Result<Box<dyn HidChannel>, Failure> {
        let mut retained: IOHIDDeviceRef = ptr::null_mut();
        with_hid_devices(|dev| {
            if retained.is_null()
                && let Some(c) = device_matches_usb_wallet(dev)
                && c.os_path == os_path
            {
                unsafe { CFRetain(dev.cast()) };
                retained = dev;
            }
        });
        if retained.is_null() {
            return Err(Failure::rejected(
                "Selected USB HID device is no longer connected.",
                "usb_hid mac_open_missing",
            ));
        }
        let open_rc = unsafe { IOHIDDeviceOpen(retained, 0) };
        if open_rc != K_IO_RETURN_SUCCESS {
            unsafe { CFRelease(retained.cast()) };
            return Err(Failure::rejected(
                format!(
                    "Unable to open macOS USB HID device (IOReturn 0x{open_rc:08x}). Check Input Monitoring / USB access."
                ),
                "usb_hid mac_open",
            ));
        }
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        let mut rx_buf = Box::new([0u8; HID_PACKET_SIZE]);
        let mut queue = Box::new(PacketQueue(VecDeque::new()));
        unsafe {
            IOHIDDeviceScheduleWithRunLoop(retained, run_loop, kCFRunLoopDefaultMode);
            IOHIDDeviceRegisterInputReportCallback(
                retained,
                rx_buf.as_mut_ptr(),
                HID_PACKET_SIZE as isize,
                Some(input_report_cb),
                (&raw mut *queue).cast::<c_void>(),
            );
        }
        Ok(Box::new(MacHidChannel {
            dev: retained,
            run_loop,
            rx_buf,
            queue,
        }))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    const BUS_USB: u32 = 0x0003;
    const POLLIN: i16 = 0x0001;

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }

    fn report_desc_has_usage_page(desc: &[u8], page: u16) -> bool {
        let lo = (page & 0xff) as u8;
        let hi = (page >> 8) as u8;
        desc.windows(3).any(|w| w == [0x06, lo, hi])
    }

    pub(super) fn enumerate_candidates() -> Vec<UsbHidCandidate> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
            return out;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let uevent_path = entry.path().join("device/uevent");
            let Ok(uevent) = fs::read_to_string(&uevent_path) else {
                continue;
            };
            let mut hid_id = None;
            let mut product_name = None;
            for line in uevent.lines() {
                if let Some(v) = line.strip_prefix("HID_ID=") {
                    hid_id = Some(v.trim());
                } else if let Some(v) = line.strip_prefix("HID_NAME=") {
                    let s = v.trim();
                    if !s.is_empty() {
                        product_name = Some(s.to_owned());
                    }
                }
            }
            let Some(id_str) = hid_id else { continue };
            let mut parts = id_str.split(':');
            let (Some(bus_s), Some(vid_s), Some(pid_s)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(bus), Ok(vid), Ok(pid)) = (
                u32::from_str_radix(bus_s, 16),
                u16::from_str_radix(vid_s.trim_start_matches('0').max("0"), 16),
                u16::from_str_radix(pid_s.trim_start_matches('0').max("0"), 16),
            ) else {
                continue;
            };
            // Strictly enforce physical USB bus (`BUS_USB`), rejecting Bluetooth (`0x0005`).
            if bus != BUS_USB {
                continue;
            }
            let expected_page = if vid == LEDGER_VID {
                LEDGER_USAGE_PAGE
            } else if matches!(vid, TREZOR_VID | TREZOR_LEGACY_VID) {
                TREZOR_USAGE_PAGE
            } else {
                continue;
            };
            let Ok(desc) = fs::read(entry.path().join("device/report_descriptor")) else {
                continue;
            };
            if !report_desc_has_usage_page(&desc, expected_page) {
                continue;
            }
            let dev_path = format!("/dev/{name}");
            if !Path::new(&dev_path).exists() {
                continue;
            }
            out.push(UsbHidCandidate {
                device_id: format!("usb-{vid:04x}-{pid:04x}-{name}"),
                vendor_id: vid,
                product_id: pid,
                product_name,
                os_path: dev_path,
            });
        }
        out
    }

    struct LinuxHidChannel {
        file: File,
    }

    impl HidChannel for LinuxHidChannel {
        fn write_packet(&mut self, packet: &[u8; HID_PACKET_SIZE]) -> Result<(), Failure> {
            let mut report = [0u8; HID_PACKET_SIZE + 1];
            report[1..].copy_from_slice(packet);
            self.file.write_all(&report).map_err(|e| {
                Failure::rejected(
                    format!("Linux hidraw USB write failed: {e}"),
                    "usb_hid linux_write",
                )
            })
        }

        fn read_packet(&mut self, timeout: Duration) -> Result<[u8; HID_PACKET_SIZE], Failure> {
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let mut pfd = PollFd {
                fd: self.file.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            let ready = unsafe { poll(&raw mut pfd, 1, ms) };
            if ready == 0 {
                return Err(Failure::rejected(
                    "Timed out waiting for Linux USB HID input report.",
                    "usb_hid linux_timeout",
                ));
            }
            if ready < 0 || (pfd.revents & POLLIN) == 0 {
                return Err(Failure::rejected(
                    "Linux USB HID poll error.",
                    "usb_hid linux_poll",
                ));
            }
            let mut pkt = [0u8; HID_PACKET_SIZE];
            let n = self.file.read(&mut pkt).map_err(|e| {
                Failure::rejected(
                    format!("Linux hidraw USB read failed: {e}"),
                    "usb_hid linux_read",
                )
            })?;
            if n == 0 {
                return Err(Failure::rejected(
                    "Linux USB HID device returned EOF.",
                    "usb_hid linux_eof",
                ));
            }
            Ok(pkt)
        }
    }

    pub(super) fn open_channel(os_path: &str) -> Result<Box<dyn HidChannel>, Failure> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(os_path)
            .map_err(|e| {
                Failure::rejected(
                    format!(
                        "Unable to open Linux USB HID device '{os_path}' ({e}). Ensure udev hidraw permissions are installed."
                    ),
                    "usb_hid linux_open",
                )
            })?;
        Ok(Box::new(LinuxHidChannel { file }))
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const DIGCF_PRESENT: u32 = 0x0000_0002;
    const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const ERROR_IO_PENDING: u32 = 997;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct HiddAttributes {
        size: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
    }

    #[repr(C)]
    #[derive(Default)]
    struct HidpCaps {
        usage: u16,
        usage_page: u16,
        input_report_byte_length: u16,
        output_report_byte_length: u16,
        feature_report_byte_length: u16,
        reserved: [u16; 17],
        number_link_collection_nodes: u16,
        number_input_button_caps: u16,
        number_input_value_caps: u16,
        number_input_data_indices: u16,
        number_output_button_caps: u16,
        number_output_value_caps: u16,
        number_output_data_indices: u16,
        number_feature_button_caps: u16,
        number_feature_value_caps: u16,
        number_feature_data_indices: u16,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    #[link(name = "hid")]
    unsafe extern "system" {
        fn HidD_GetHidGuid(hid_guid: *mut Guid);
        fn HidD_GetAttributes(hid_dev: Handle, attrs: *mut HiddAttributes) -> u8;
        fn HidD_GetProductString(hid_dev: Handle, buf: *mut c_void, buf_len: u32) -> u8;
        fn HidD_GetPreparsedData(hid_dev: Handle, preparsed: *mut *mut c_void) -> u8;
        fn HidD_FreePreparsedData(preparsed: *mut c_void) -> u8;
        fn HidP_GetCaps(preparsed: *mut c_void, caps: *mut HidpCaps) -> i32;
    }

    #[link(name = "setupapi")]
    unsafe extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: Handle,
            flags: u32,
        ) -> Handle;
        fn SetupDiEnumDeviceInterfaces(
            dev_info: Handle,
            dev_info_data: *const c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            dev_interface_data: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            dev_info: Handle,
            dev_interface_data: *mut SpDeviceInterfaceData,
            detail_data: *mut u8,
            detail_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(dev_info: Handle) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            sec_attrs: *const c_void,
            creation_disp: u32,
            flags_and_attrs: u32,
            template: Handle,
        ) -> Handle;
        fn CloseHandle(h: Handle) -> i32;
        fn CreateEventW(
            sec_attrs: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn WriteFile(
            h: Handle,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn ReadFile(
            h: Handle,
            buf: *mut u8,
            len: u32,
            read: *mut u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
        fn GetOverlappedResult(
            h: Handle,
            overlapped: *mut Overlapped,
            transferred: *mut u32,
            wait: i32,
        ) -> i32;
        fn CancelIo(h: Handle) -> i32;
        fn CancelIoEx(h: Handle, overlapped: *const Overlapped) -> i32;
        fn GetLastError() -> u32;
    }

    fn is_bluetooth_device_path(path: &str) -> bool {
        let lower = path.to_ascii_lowercase();
        lower.contains("bthle") || lower.contains("bthenum") || lower.contains("bluetooth")
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn enumerate_candidates() -> Vec<UsbHidCandidate> {
        let mut out = Vec::new();
        let mut guid = Guid::default();
        unsafe { HidD_GetHidGuid(&raw mut guid) };
        let set = unsafe {
            SetupDiGetClassDevsW(
                &raw const guid,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if set.is_null() || set == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut iface = SpDeviceInterfaceData {
                cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                interface_class_guid: Guid::default(),
                flags: 0,
                reserved: 0,
            };
            if unsafe {
                SetupDiEnumDeviceInterfaces(set, ptr::null(), &raw const guid, idx, &raw mut iface)
            } == 0
            {
                break;
            }
            idx += 1;
            let mut req_bytes = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &raw mut iface,
                    ptr::null_mut(),
                    0,
                    &raw mut req_bytes,
                    ptr::null_mut(),
                );
            }
            if req_bytes < 8 || req_bytes > 8192 {
                continue;
            }
            let mut buf = vec![0u8; req_bytes as usize];
            let cb_detail: u32 = if cfg!(target_pointer_width = "64") {
                8
            } else {
                6
            };
            buf[0..4].copy_from_slice(&cb_detail.to_ne_bytes());
            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &raw mut iface,
                    buf.as_mut_ptr(),
                    req_bytes,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                continue;
            }
            let wide_slice: Vec<u16> = buf[4..]
                .chunks_exact(2)
                .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                .take_while(|&w| w != 0)
                .collect();
            let dev_path = String::from_utf16_lossy(&wide_slice);
            if dev_path.is_empty() || is_bluetooth_device_path(&dev_path) {
                continue;
            }
            let wide = to_wide_nul(&dev_path);
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut attrs = HiddAttributes {
                size: std::mem::size_of::<HiddAttributes>() as u32,
                vendor_id: 0,
                product_id: 0,
                version_number: 0,
            };
            let ok_attrs = unsafe { HidD_GetAttributes(h, &raw mut attrs) } != 0;
            let mut usage_page = None;
            let mut preparsed: *mut c_void = ptr::null_mut();
            if ok_attrs && unsafe { HidD_GetPreparsedData(h, &raw mut preparsed) } != 0 {
                let mut caps = HidpCaps::default();
                if unsafe { HidP_GetCaps(preparsed, &raw mut caps) } >= 0 {
                    usage_page = Some(caps.usage_page);
                }
                unsafe { HidD_FreePreparsedData(preparsed) };
            }
            let product_name = if ok_attrs {
                let mut wbuf = [0u16; 128];
                if unsafe {
                    HidD_GetProductString(h, wbuf.as_mut_ptr().cast(), (wbuf.len() * 2) as u32)
                } != 0
                {
                    let len = wbuf.iter().position(|&c| c == 0).unwrap_or(wbuf.len());
                    let s = String::from_utf16_lossy(&wbuf[..len]).trim().to_owned();
                    (!s.is_empty()).then_some(s)
                } else {
                    None
                }
            } else {
                None
            };
            unsafe { CloseHandle(h) };
            if !ok_attrs {
                continue;
            }
            let matches_page = if attrs.vendor_id == LEDGER_VID {
                usage_page == Some(LEDGER_USAGE_PAGE)
            } else if matches!(attrs.vendor_id, TREZOR_VID | TREZOR_LEGACY_VID) {
                usage_page == Some(TREZOR_USAGE_PAGE)
            } else {
                false
            };
            if !matches_page {
                continue;
            }
            out.push(UsbHidCandidate {
                device_id: format!("usb-{:04x}-{:04x}-{idx}", attrs.vendor_id, attrs.product_id),
                vendor_id: attrs.vendor_id,
                product_id: attrs.product_id,
                product_name,
                os_path: dev_path,
            });
        }
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        out
    }

    struct WinHidChannel {
        handle: Handle,
    }

    impl Drop for WinHidChannel {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.handle) };
        }
    }

    impl WinHidChannel {
        fn wait_io(
            &self,
            ov: &mut Overlapped,
            timeout: Duration,
            place: &'static str,
        ) -> Result<u32, Failure> {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let w = unsafe { WaitForSingleObject(ov.h_event, ms) };
            if w != WAIT_OBJECT_0 {
                if unsafe { CancelIoEx(self.handle, ov) } == 0 {
                    unsafe { CancelIo(self.handle) };
                }
                // Wait for the cancelled IRP to complete before CloseHandle(ev) or stack unwind.
                let mut drained = 0u32;
                unsafe { GetOverlappedResult(self.handle, ov, &raw mut drained, 1) };
                return Err(Failure::rejected(
                    "Timed out waiting for Windows USB HID transfer.",
                    place,
                ));
            }
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(self.handle, ov, &raw mut transferred, 0) } == 0 {
                return Err(Failure::rejected("Windows USB HID transfer failed.", place));
            }
            Ok(transferred)
        }
    }

    impl HidChannel for WinHidChannel {
        fn write_packet(&mut self, packet: &[u8; HID_PACKET_SIZE]) -> Result<(), Failure> {
            let mut report = [0u8; HID_PACKET_SIZE + 1];
            report[1..].copy_from_slice(packet);
            let ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if ev.is_null() {
                return Err(Failure::rejected(
                    "Windows event allocation failed.",
                    "usb_hid win_ev",
                ));
            }
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: ev,
            };
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    report.as_ptr(),
                    report.len() as u32,
                    &raw mut written,
                    &raw mut ov,
                )
            };
            let res = if ok != 0 {
                Ok(())
            } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
                self.wait_io(&mut ov, PROBE_TIMEOUT, "usb_hid win_write")
                    .map(|_| ())
            } else {
                Err(Failure::rejected(
                    "Windows USB HID write failed.",
                    "usb_hid win_write",
                ))
            };
            unsafe { CloseHandle(ev) };
            res
        }

        fn read_packet(&mut self, timeout: Duration) -> Result<[u8; HID_PACKET_SIZE], Failure> {
            let mut report = [0u8; HID_PACKET_SIZE + 1];
            let ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if ev.is_null() {
                return Err(Failure::rejected(
                    "Windows event allocation failed.",
                    "usb_hid win_ev",
                ));
            }
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: ev,
            };
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    report.as_mut_ptr(),
                    report.len() as u32,
                    &raw mut read,
                    &raw mut ov,
                )
            };
            let res = if ok != 0 {
                Ok(read)
            } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
                self.wait_io(&mut ov, timeout, "usb_hid win_read")
            } else {
                Err(Failure::rejected(
                    "Windows USB HID read failed.",
                    "usb_hid win_read",
                ))
            };
            unsafe { CloseHandle(ev) };
            let n = res?;
            if (n as usize) < 2 {
                return Err(Failure::rejected(
                    "Windows USB HID device returned an empty report.",
                    "usb_hid win_short_read",
                ));
            }
            let mut pkt = [0u8; HID_PACKET_SIZE];
            pkt.copy_from_slice(&report[1..1 + HID_PACKET_SIZE]);
            Ok(pkt)
        }
    }

    pub(super) fn open_channel(os_path: &str) -> Result<Box<dyn HidChannel>, Failure> {
        if is_bluetooth_device_path(os_path) {
            return Err(Failure::rejected(
                "Bluetooth HID devices are blocked; connect over direct USB cable.",
                "usb_hid win_ble_blocked",
            ));
        }
        let wide = to_wide_nul(os_path);
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return Err(Failure::rejected(
                "Unable to open Windows USB HID device. Close Ledger Live or Trezor Suite and retry.",
                "usb_hid win_open",
            ));
        }
        Ok(Box::new(WinHidChannel { handle: h }))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod platform {
    use super::*;

    pub(super) fn enumerate_candidates() -> Vec<UsbHidCandidate> {
        Vec::new()
    }

    pub(super) fn open_channel(_os_path: &str) -> Result<Box<dyn HidChannel>, Failure> {
        Err(Failure::rejected(
            "USB HID hardware signing is unsupported on this operating system.",
            "usb_hid unsupported_os",
        ))
    }
}
