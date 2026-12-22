//! Pure Zama Confidential Tokens ABI/RPC decoders, validation, and presentation adapters.

use cloak_core::integration_kit::{evm_selector, strip_0x};
use cloak_core::trust_bundle::sha256_hex;
use cloak_core::zama::journal::ZamaVerifiedWrapperCache;
use cloak_core::zama::{
    SEPOLIA_WRAPPER_REGISTRY_ADDRESS, ZamaAccessGrantRequest, ZamaEndpointRole, ZamaOperationKind,
    ZamaTokenObserverPolicy, ZamaWrapperVerificationStatus, validate_evm_address,
};
use cloak_pack_sdk::path_safety::middle_truncate;
use serde_json::Value;

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn zama_key_file(address: &str) -> String {
    format!("zama/wallet-{}.enc", address.to_ascii_lowercase())
}

pub fn zama_data_digest(data: &str) -> String {
    format!("sha256:{}", sha256_hex(data.as_bytes()))
}

pub fn parse_rpc_hex_u128(val: &Value) -> Option<u128> {
    let s = strip_0x(val.as_str()?);
    if s.is_empty() {
        Some(0)
    } else {
        u128::from_str_radix(s, 16).ok()
    }
}

pub fn encode_abi_addr_call(sig: &str, addr: &str) -> Result<String, String> {
    let valid = validate_evm_address(addr, "address").map_err(|e| e.to_string())?;
    Ok(format!(
        "0x{}{:0>64}",
        hex_lower(&evm_selector(sig)),
        &valid[2..]
    ))
}

pub fn decode_wrapper_registry_reply(bytes: &[u8]) -> (Option<String>, Option<bool>) {
    let wrapper = (bytes.len() >= 32).then(|| format!("0x{}", hex_lower(&bytes[12..32])));
    let valid_flag = (bytes.len() >= 64).then(|| bytes[63] != 0);
    (wrapper, valid_flag)
}

pub fn decode_observer_reply(
    bytes: &[u8],
    block_num: u64,
    checked_at_rfc3339: String,
) -> ZamaTokenObserverPolicy {
    if bytes.len() >= 32 && bytes[12..32].iter().any(|&x| x != 0) {
        ZamaTokenObserverPolicy::Appointed {
            observer_address: format!("0x{}", hex_lower(&bytes[12..32])),
            checked_at_block: block_num,
            checked_at_rfc3339,
            holder_revocable: false,
        }
    } else if bytes.len() >= 32 {
        ZamaTokenObserverPolicy::NoneDetected {
            checked_at_block: block_num,
            checked_at_rfc3339,
            holder_revocable: false,
        }
    } else {
        ZamaTokenObserverPolicy::Unknown {
            reason: "Wrapper did not expose observer(address).".into(),
            holder_revocable: false,
        }
    }
}

pub fn parse_endpoint_role(role_str: &str) -> Option<ZamaEndpointRole> {
    match role_str {
        "zama_chain_rpc" => Some(ZamaEndpointRole::ChainRpc),
        "zama_fhe_rpc" => Some(ZamaEndpointRole::FheCoprocessorRpc),
        "zama_relayer" => Some(ZamaEndpointRole::RelayerApi),
        _ => None,
    }
}

pub fn extract_prepared_tx_fields(
    prep: &Value,
    default_to: &str,
    missing_err: &str,
) -> Result<(String, String, String), String> {
    let tx = prep.get("transaction").unwrap_or(&Value::Null);
    let to = tx
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or(default_to)
        .to_owned();
    let data = tx
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| missing_err.to_owned())?
        .to_owned();
    let digest = prep
        .get("preparedTxDigest")
        .and_then(Value::as_str)
        .unwrap_or("sha256:0000000000000000000000000000000000000000000000000000000000000000")
        .to_owned();
    Ok((to, data, digest))
}

pub fn clamp_grant_hours(raw: &str, is_decryption: bool) -> u64 {
    let cap = if is_decryption { 24 * 90 } else { 24 * 30 };
    raw.trim().parse::<u64>().unwrap_or(24).clamp(1, cap)
}

pub fn clamp_agent_grant_hours(raw: &str) -> i64 {
    raw.trim().parse::<i64>().unwrap_or(24).clamp(1, 24 * 30)
}

pub fn agent_balance_grant_request(
    action: &str,
    wrap: Option<String>,
    label: Option<String>,
    gid: Option<String>,
    exp: Option<i64>,
) -> ZamaAccessGrantRequest {
    ZamaAccessGrantRequest {
        action: action.into(),
        network: Some("sepolia".into()),
        target_address: None,
        wrapper_address: wrap,
        label,
        grant_id: gid,
        expires_at_unix: exp,
        allow_wildcard: false,
        allow_unbounded_expiry: false,
        broadcast_tx_hash: None,
    }
}

pub fn format_wrapper_status_subtitle(verified: Option<&ZamaVerifiedWrapperCache>) -> String {
    match verified {
        Some(w) if w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid => {
            format!(
                "Verified Valid (isValid=true) · Wrapper {}",
                middle_truncate(&w.wrapper_address, 22)
            )
        }
        Some(w) if w.verification_status == ZamaWrapperVerificationStatus::Revoked => {
            format!(
                "REVOKED WRAPPER ({}) — All actions blocked",
                middle_truncate(&w.wrapper_address, 22)
            )
        }
        _ => {
            let reg = middle_truncate(SEPOLIA_WRAPPER_REGISTRY_ADDRESS, 18);
            format!("Unverified · Registry {reg} · Telemetry OFF")
        }
    }
}

pub fn format_observer_access_summary(verified: Option<&ZamaVerifiedWrapperCache>) -> String {
    match verified.map(|w| &w.observer_policy) {
        Some(ZamaTokenObserverPolicy::Appointed {
            observer_address,
            checked_at_block,
            ..
        }) => format!(
            "Observer appointed by wrapper owner: {} (block {checked_at_block}). \
             Holders cannot revoke wrapper-owner observers.",
            middle_truncate(observer_address, 22)
        ),
        Some(ZamaTokenObserverPolicy::NoneDetected {
            checked_at_block, ..
        }) => format!("None detected at block {checked_at_block} (controlled by wrapper owner)."),
        Some(ZamaTokenObserverPolicy::Unknown { reason, .. }) => format!("Unknown — {reason}"),
        None => {
            "Unknown — run Verify Wrapper Onchain to inspect wrapper-owner observer policy.".into()
        }
    }
}

pub fn format_asset_action_target_and_prompt(
    kind: ZamaOperationKind,
    amt: &str,
    recip: &str,
    holder: &str,
) -> (String, String) {
    match kind {
        ZamaOperationKind::MakeConfidential => (
            holder.to_owned(),
            format!("Make {amt} atomic Sepolia USDC confidential (exact approve + wrap)"),
        ),
        ZamaOperationKind::ConfidentialTransfer => (
            recip.to_owned(),
            format!(
                "Send {amt} atomic cUSDC confidentially to {}",
                middle_truncate(recip, 20)
            ),
        ),
        _ => {
            let target = if recip.is_empty() { holder } else { recip };
            (
                target.to_owned(),
                format!("Convert {amt} atomic cUSDC to public USDC (transfer will be public)"),
            )
        }
    }
}

pub fn format_access_grant_prompt(kind: ZamaOperationKind, target: &str, hours: u64) -> String {
    let short = middle_truncate(target, 18);
    if kind == ZamaOperationKind::GrantDecryption {
        format!("Grant contract-scoped Zama ACL read access to {short} for {hours}h")
    } else {
        format!("Grant time-limited ERC-7984 spend operator to {short} (no spending budget cap)")
    }
}

pub fn format_revoke_prompt(kind: ZamaOperationKind, target: &str) -> String {
    let short = middle_truncate(target, 18);
    if kind == ZamaOperationKind::RevokeDecryption {
        format!("Revoke Zama ACL read delegation for {short}")
    } else {
        format!("Revoke ERC-7984 operator {short}")
    }
}
