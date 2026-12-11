//! Cross-rail bridging via Relay Protocol (`https://api.relay.link`) across
//! Arc (5042), Base (8453), Tempo (4217), and Ethereum (1) with zero arbitrary calldata.

use std::time::{SystemTime, UNIX_EPOCH};

use alloy::network::TransactionBuilder;
use alloy::primitives::{Address, Bytes, B256, U256};
use alloy::providers::{Provider, ProviderBuilder};
use alloy::rpc::client::ClientBuilder;
use alloy::rpc::types::TransactionRequest;
use alloy::sol_types::{SolCall, SolStruct};
use mpp::protocol::methods::tempo::CHAIN_ID as TEMPO_CHAIN_ID;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tempo_alloy::contracts::precompiles::ITIP20;
use tempo_alloy::TempoNetwork;

use crate::arc::{
    connect_domain_signer, require_success_receipt, ARC_CHAIN_ID, ARC_DOMAIN,
    ARC_MIN_GAS_RESERVE_MICROS, ETH_CHAIN_ID,
};
use crate::{
    fresh, sign_hash_hex, signer, submit_tempo_call, usdc as tempo_usdc, usdc_on_base,
    with_base_rpc, Amount, Code, Network, Stop, BASE_CHAIN, BASE_USDC, IERC20, TEMPO_RPC_FALLBACK,
    TEMPO_RPC_URL,
};

pub const RELAY_API_BASE: &str = "https://api.relay.link";
pub const TEMPO_MIN_GAS_RESERVE_MICROS: u128 = 10_000;

alloy::sol! {
    struct ReceiveWithAuthorization {
        address from; address to; uint256 value; uint256 validAfter; uint256 validBefore; bytes32 nonce;
    }
}

pub fn is_valid_request_id(id: &str) -> bool {
    id.strip_prefix("0x").is_some_and(|b| (8..=128).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_hexdigit()))
}

pub fn pinned_currency_for_chain(chain_id: u64) -> Option<Address> {
    match chain_id {
        ARC_CHAIN_ID | ETH_CHAIN_ID => Some(Address::ZERO),
        BASE_CHAIN => Some(BASE_USDC),
        TEMPO_CHAIN_ID => Some(tempo_usdc()),
        _ => None,
    }
}

pub fn resolve_relay_route(origin_chain_id: u64, destination_chain_id: u64) -> Result<(Address, Address, bool, bool), Stop> {
    if origin_chain_id == destination_chain_id {
        return Err(Stop::failed("origin and destination networks must be different"));
    }
    let oc = pinned_currency_for_chain(origin_chain_id).ok_or_else(|| Stop::failed(format!("unsupported origin chain ID {origin_chain_id}")))?;
    let dc = pinned_currency_for_chain(destination_chain_id).ok_or_else(|| Stop::failed(format!("unsupported destination chain ID {destination_chain_id}")))?;
    let use_permit = origin_chain_id == BASE_CHAIN;
    Ok((oc, dc, use_permit, !use_permit))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasePermitPayload {
    pub to: Address,
    pub value: String,
    pub valid_after: u64,
    pub valid_before: u64,
    pub nonce: B256,
    pub api: String,
}

pub async fn relay_quote(
    network: &Network, origin_chain_id: u64, destination_chain_id: u64,
    user: Address, recipient: Address, amount_atomic: &str,
) -> Result<Value, Stop> {
    if user.is_zero() || recipient.is_zero() { return Err(Stop::failed("user and recipient addresses cannot be zero")); }
    let amt = amount_atomic.trim();
    if amt.is_empty() || !amt.bytes().all(|b| b.is_ascii_digit()) || amt.bytes().all(|b| b == b'0') {
        return Err(Stop::failed("bridge amount must be a positive integer"));
    }
    let (oc, dc, use_permit, use_deposit_address) = resolve_relay_route(origin_chain_id, destination_chain_id)?;
    let body = json!({
        "user": format!("{user:#x}"), "recipient": format!("{recipient:#x}"), "refundTo": format!("{user:#x}"),
        "originChainId": origin_chain_id, "destinationChainId": destination_chain_id,
        "originCurrency": format!("{oc:#x}"), "destinationCurrency": format!("{dc:#x}"),
        "amount": amt, "tradeType": "EXACT_INPUT", "usePermit": use_permit, "useDepositAddress": use_deposit_address,
    });
    let resp = network.rpc_client(&fresh())?.post(format!("{RELAY_API_BASE}/quote/v2")).json(&body).send().await?;
    let status = resp.status();
    let payload: Value = resp.json().await.map_err(|e| Stop::failed(format!("Relay quote JSON: {e}")))?;
    if !status.is_success() {
        let msg = payload.get("message").and_then(Value::as_str).unwrap_or("Relay quote request failed");
        return Err(Stop::failed(format!("Relay ({status}): {msg}")));
    }
    parse_relay_quote_response(&payload, origin_chain_id, destination_chain_id, user, amt, use_permit)
}

fn ptr_str<'a>(v: &'a Value, path: &str, default: &'a str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).unwrap_or(default)
}

fn json_u64(v: &Value, key: &str) -> Option<u64> {
    let f = v.get(key)?;
    f.as_u64().or_else(|| f.as_str().and_then(|s| s.parse().ok()))
}

pub fn parse_relay_quote_response(
    payload: &Value, origin_chain_id: u64, destination_chain_id: u64,
    expected_user: Address, expected_amount: &str, expect_base_permit: bool,
) -> Result<Value, Stop> {
    let steps = payload.get("steps").and_then(Value::as_array).ok_or_else(|| Stop::failed("Relay quote missing steps"))?;
    let step = steps.first().ok_or_else(|| Stop::failed("Relay quote returned zero steps"))?;
    let request_id = step.get("requestId").and_then(Value::as_str).filter(|id| is_valid_request_id(id))
        .ok_or_else(|| Stop::failed("Relay quote missing valid requestId"))?;
    let data = step.pointer("/items/0/data").ok_or_else(|| Stop::failed("Relay quote item missing data"))?;

    let (exec_kind, deposit_addr_val, base_permit_val) = if expect_base_permit {
        let sign = data.get("sign").ok_or_else(|| Stop::failed("Relay Base permit quote missing sign payload"))?;
        let ptype = sign.get("primaryType").and_then(Value::as_str).unwrap_or("");
        if ptype != "ReceiveWithAuthorization" { return Err(Stop::failed(format!("unexpected Relay permit primaryType '{ptype}'"))); }
        let domain = sign.get("domain").ok_or_else(|| Stop::failed("Relay permit missing EIP-712 domain"))?;
        let verifying: Address = domain.get("verifyingContract").and_then(Value::as_str).and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid verifyingContract"))?;
        if domain.get("chainId").and_then(Value::as_u64).unwrap_or(0) != BASE_CHAIN || verifying != BASE_USDC {
            return Err(Stop::failed("Relay permit domain does not match Base USDC (chain 8453)"));
        }
        let msg = sign.get("value").ok_or_else(|| Stop::failed("Relay permit missing message value"))?;
        let from: Address = msg.get("from").and_then(Value::as_str).and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid from address"))?;
        let to: Address = msg.get("to").and_then(Value::as_str).and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid to address"))?;
        let value_str = msg.get("value").and_then(Value::as_str).ok_or_else(|| Stop::failed("Relay permit missing value"))?;
        let valid_after = json_u64(msg, "validAfter").unwrap_or(0);
        let valid_before = json_u64(msg, "validBefore").ok_or_else(|| Stop::failed("Relay permit missing validBefore"))?;
        let nonce: B256 = msg.get("nonce").and_then(Value::as_str).and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid bytes32 nonce"))?;
        if from != expected_user { return Err(Stop::failed("Relay permit signer mismatch (from != local Base wallet)")); }
        if to.is_zero() { return Err(Stop::failed("Relay permit recipient cannot be zero")); }
        if value_str != expected_amount { return Err(Stop::failed(format!("Relay permit value mismatch: requested {expected_amount}, got {value_str}"))); }
        let api = ptr_str(data, "/post/body/api", "swap");
        if api != "swap" && api != "bridge" { return Err(Stop::failed(format!("unexpected Relay permit api '{api}'"))); }
        let permit = BasePermitPayload { to, value: value_str.into(), valid_after, valid_before, nonce, api: api.into() };
        ("baseEip3009Permit", Value::Null, serde_json::to_value(permit).map_err(|e| Stop::failed(e.to_string()))?)
    } else {
        let addr_str = step.get("depositAddress").and_then(Value::as_str).filter(|s| !s.is_empty())
            .ok_or_else(|| Stop::failed("Relay quote missing depositAddress"))?;
        let addr: Address = addr_str.parse().map_err(|_| Stop::failed("Relay quote returned invalid depositAddress"))?;
        if addr.is_zero() { return Err(Stop::failed("Relay quote returned zero depositAddress")); }
        ("depositAddress", json!(format!("{addr:#x}")), Value::Null)
    };

    Ok(json!({
        "requestId": request_id,
        "originChainId": origin_chain_id,
        "destinationChainId": destination_chain_id,
        "executionKind": exec_kind,
        "depositAddress": deposit_addr_val,
        "basePermit": base_permit_val,
        "amountInAtomic": expected_amount,
        "amountInFormatted": ptr_str(payload, "/details/currencyIn/amountFormatted", ""),
        "amountInSymbol": ptr_str(payload, "/details/currencyIn/currency/symbol", ""),
        "amountInUsd": ptr_str(payload, "/details/currencyIn/amountUsd", "0"),
        "amountOutFormatted": ptr_str(payload, "/details/currencyOut/amountFormatted", ""),
        "amountOutSymbol": ptr_str(payload, "/details/currencyOut/currency/symbol", ""),
        "amountOutUsd": ptr_str(payload, "/details/currencyOut/amountUsd", "0"),
        "relayerFeeUsd": ptr_str(payload, "/fees/relayer/amountUsd", "0"),
        "gasFeeUsd": ptr_str(payload, "/fees/gas/amountUsd", "0"),
        "timeEstimateSeconds": payload.pointer("/details/timeEstimate").and_then(Value::as_u64).unwrap_or(5),
    }))
}

pub async fn relay_status(network: &Network, request_id: &str) -> Result<Value, Stop> {
    let trimmed = request_id.trim();
    if !is_valid_request_id(trimmed) { return Err(Stop::failed("invalid Relay requestId")); }
    let resp = network.rpc_client(&fresh())?.get(format!("{RELAY_API_BASE}/intents/status/v3?requestId={trimmed}")).send().await?;
    let status = resp.status();
    let payload: Value = resp.json().await.map_err(|e| Stop::failed(format!("Relay status JSON: {e}")))?;
    if !status.is_success() {
        let msg = payload.get("message").and_then(Value::as_str).unwrap_or("Relay status check failed");
        return Err(Stop::failed(format!("Relay status ({status}): {msg}")));
    }
    let str_list = |k: &str| -> Vec<String> {
        payload.get(k).and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(ToString::to_string).collect()).unwrap_or_default()
    };
    Ok(json!({
        "requestId": trimmed,
        "status": payload.get("status").and_then(Value::as_str).unwrap_or("unknown"),
        "inTxHashes": str_list("inTxHashes"),
        "txHashes": str_list("txHashes"),
        "details": payload.get("details").and_then(Value::as_str),
    }))
}

pub async fn relay_arc_deposit(network: &Network, key: &crate::SecretKey, to: Address, amount_micros: Amount) -> Result<Value, Stop> {
    if amount_micros.0 == 0 { return Err(Stop::failed("bridge amount must be greater than zero")); }
    if to.is_zero() { return Err(Stop::failed("Relay deposit address cannot be zero")); }
    let (_, _, from, provider) = connect_domain_signer(network, key, ARC_DOMAIN).await?;
    let scale = U256::from(1_000_000_000_000u64);
    let value_wei = U256::from(amount_micros.0) * scale;
    let balance = provider.get_balance(from).await?;
    if balance < value_wei {
        return Err(Stop::new(Code::NoFunds, "insufficient Arc USDC balance for Relay bridge deposit"));
    }
    if balance - value_wei < U256::from(ARC_MIN_GAS_RESERVE_MICROS) * scale {
        return Err(Stop::new(Code::NoFunds, "leave at least $0.01 Arc USDC for native gas before bridging"));
    }
    let pending = provider.send_transaction(TransactionRequest::default().with_to(to).with_value(value_wei)).await?;
    let tx_hash = *pending.tx_hash();
    let confirmed = match pending.get_receipt().await {
        Ok(r) => { require_success_receipt(r, "Arc Relay deposit")?; true }
        Err(_) => false,
    };
    Ok(json!({ "txHash": format!("{tx_hash:#x}"), "chainId": ARC_CHAIN_ID, "from": format!("{from:#x}"), "to": format!("{to:#x}"), "amountMicros": amount_micros, "confirmed": confirmed }))
}

pub async fn relay_tempo_deposit(network: &Network, key: &crate::SecretKey, to: Address, amount_micros: Amount) -> Result<Value, Stop> {
    if amount_micros.0 == 0 { return Err(Stop::failed("bridge amount must be greater than zero")); }
    if to.is_zero() { return Err(Stop::failed("Relay deposit address cannot be zero")); }
    let pk = signer(key)?;
    let from = pk.address();
    let mut urls = vec![network.rpc.as_str()];
    if network.rpc == TEMPO_RPC_URL { urls.push(TEMPO_RPC_FALLBACK); }
    let (mut selected, mut last_err) = (None, None);
    for raw_url in urls {
        let parsed: reqwest::Url = match raw_url.parse() {
            Ok(u) => u,
            Err(e) => { last_err = Some(Stop::failed(format!("Tempo RPC URL: {e}"))); continue; }
        };
        let cand = ProviderBuilder::<_, _, TempoNetwork>::default()
            .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, parsed));
        match cand.get_chain_id().await {
            Ok(TEMPO_CHAIN_ID) => { selected = Some(cand); break; }
            Ok(other) => last_err = Some(Stop::failed(format!("Tempo RPC chain ID mismatch: expected {TEMPO_CHAIN_ID}, got {other}"))),
            Err(e) => last_err = Some(Stop::from(e)),
        }
    }
    let rpc = selected.ok_or_else(|| last_err.unwrap_or_else(|| Stop::failed("Tempo RPC unavailable")))?;
    let token = tempo_usdc();
    let balance = ITIP20::new(token, &rpc).balanceOf(from).call().await?;
    let value = U256::from(amount_micros.0);
    if balance < value { return Err(Stop::new(Code::NoFunds, "insufficient Tempo USDC.e balance for Relay bridge deposit")); }
    if balance - value < U256::from(TEMPO_MIN_GAS_RESERVE_MICROS) {
        return Err(Stop::new(Code::NoFunds, "leave at least $0.01 Tempo USDC.e for network gas before bridging"));
    }
    let input = Bytes::from(IERC20::transferCall { to, value }.abi_encode());
    let tx_hash = submit_tempo_call(&rpc, &pk, token, input, "Tempo Relay deposit").await?;
    Ok(json!({ "txHash": format!("{tx_hash:#x}"), "chainId": TEMPO_CHAIN_ID, "from": format!("{from:#x}"), "to": format!("{to:#x}"), "amountMicros": amount_micros, "confirmed": true }))
}

const PERMIT_MAX_FUTURE_VALID_AFTER_SECS: u64 = 300;
const PERMIT_MAX_LIFETIME_SECS: u64 = 86_400;

fn validate_permit_window(valid_after: u64, valid_before: u64, now_secs: u64) -> Result<(), Stop> {
    if valid_before <= valid_after {
        return Err(Stop::failed("Relay permit validBefore must exceed validAfter"));
    }
    if valid_before <= now_secs {
        return Err(Stop::failed("Relay permit has already expired (validBefore <= now)"));
    }
    if valid_after > now_secs.saturating_add(PERMIT_MAX_FUTURE_VALID_AFTER_SECS) {
        return Err(Stop::failed("Relay permit validAfter is too far in the future"));
    }
    if valid_before.saturating_sub(now_secs) > PERMIT_MAX_LIFETIME_SECS {
        return Err(Stop::failed("Relay permit validBefore exceeds 24h safety bound"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn relay_base_permit(
    network: &Network, key: &crate::SecretKey, request_id: &str, permit_api: &str,
    to: Address, amount_micros: Amount, valid_after: u64, valid_before: u64, nonce: B256,
) -> Result<Value, Stop> {
    if amount_micros.0 == 0 { return Err(Stop::failed("bridge amount must be greater than zero")); }
    if to.is_zero() { return Err(Stop::failed("Relay permit recipient cannot be zero")); }
    if !is_valid_request_id(request_id) { return Err(Stop::failed("invalid Relay requestId")); }
    if permit_api != "swap" && permit_api != "bridge" { return Err(Stop::failed(format!("unsupported Relay permit api '{permit_api}'"))); }
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Stop::failed("system clock before unix epoch"))?
        .as_secs();
    validate_permit_window(valid_after, valid_before, now_secs)?;
    let pk = signer(key)?;
    let from = pk.address();
    let bal = with_base_rpc(network, |base| async move {
        Ok(IERC20::new(BASE_USDC, &base).balanceOf(from).call().await?)
    }).await?;
    if bal < U256::from(amount_micros.0) {
        return Err(Stop::new(Code::NoFunds, "insufficient Base USDC balance for gasless Relay permit"));
    }
    let digest = base_receive_with_authorization_digest(from, to, amount_micros.0, valid_after, valid_before, nonce);
    let sig_hex = sign_hash_hex(&pk, &digest, Some("EIP-3009 sign failed"))?;
    let resp = network.client(&fresh())?
        .post(format!("{RELAY_API_BASE}/execute/permits?signature={sig_hex}"))
        .json(&json!({ "kind": "eip3009", "requestId": request_id, "api": permit_api }))
        .send().await?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(Stop::failed(format!("Relay permit submit ({status}): {}", &body[..body.len().min(200)])));
    }
    Ok(json!({ "requestId": request_id, "status": "submitted", "chainId": BASE_CHAIN, "from": format!("{from:#x}"), "to": format!("{to:#x}"), "amountMicros": amount_micros }))
}

pub fn base_receive_with_authorization_digest(
    from: Address, to: Address, amount_micros: u128, valid_after: u64, valid_before: u64, nonce: B256,
) -> B256 {
    ReceiveWithAuthorization {
        from, to, value: U256::from(amount_micros), validAfter: U256::from(valid_after), validBefore: U256::from(valid_before), nonce,
    }.eip712_signing_hash(&usdc_on_base())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::primitives::address;

    #[test]
    fn route_resolution_covers_all_four_cloak_chains_and_rejects_same_chain() {
        assert!(resolve_relay_route(ARC_CHAIN_ID, ARC_CHAIN_ID).is_err());
        assert!(resolve_relay_route(999_999, BASE_CHAIN).is_err());
        assert_eq!(resolve_relay_route(BASE_CHAIN, TEMPO_CHAIN_ID).unwrap(), (BASE_USDC, tempo_usdc(), true, false));
        assert_eq!(resolve_relay_route(ARC_CHAIN_ID, ETH_CHAIN_ID).unwrap(), (Address::ZERO, Address::ZERO, false, true));
    }

    #[test]
    fn request_id_validation_rejects_path_traversal_and_malformed_ids() {
        assert!(is_valid_request_id("0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581"));
        for bad in ["not-hex", "0x1234", "0xdeadbeef&extra=1", "../etc/passwd"] {
            assert!(!is_valid_request_id(bad));
        }
    }

    #[test]
    fn permit_window_rejects_inverted_expired_and_unbounded_bounds() {
        let now = 1_800_000_000u64;
        assert!(validate_permit_window(now - 60, now + 600, now).is_ok());
        assert!(validate_permit_window(now + 600, now + 600, now).is_err());
        assert!(validate_permit_window(now + 601, now + 600, now).is_err());
        assert!(validate_permit_window(now - 600, now, now).is_err());
        assert!(validate_permit_window(now + 301, now + 900, now).is_err());
        assert!(validate_permit_window(now, now + PERMIT_MAX_LIFETIME_SECS + 1, now).is_err());
    }

    #[test]
    fn base_permit_parser_rejects_amount_or_domain_tampering() {
        let user = address!("000000000000000000000000000000000000dead");
        let tampered = json!({
            "steps": [{"requestId": "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581", "items": [{"data": {
                "sign": {
                    "primaryType": "ReceiveWithAuthorization",
                    "domain": {"name": "USD Coin", "version": "2", "chainId": 8453, "verifyingContract": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"},
                    "value": {
                        "from": "0x000000000000000000000000000000000000dead", "to": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be",
                        "value": "999999999", "validAfter": 0, "validBefore": 1796097567,
                        "nonce": "0x3358cef1263c4363cefecc1a130d0677e81b42212fade35c1b43ad93208e8efb"
                    }
                },
                "post": {"body": {"api": "swap"}}
            }}]}], "details": {}, "fees": {}
        });
        assert!(parse_relay_quote_response(&tampered, BASE_CHAIN, TEMPO_CHAIN_ID, user, "5000000", true).is_err());
    }

    #[test]
    fn receive_with_authorization_digest_is_deterministic_and_distinct_from_zero() {
        let (from, to) = (address!("000000000000000000000000000000000000dead"), address!("ccc88a9d1b4ed6b0eaba998850414b24f1c315be"));
        let d1 = base_receive_with_authorization_digest(from, to, 5_000_000, 0, 1_796_097_567, B256::ZERO);
        let d2 = base_receive_with_authorization_digest(from, to, 5_000_001, 0, 1_796_097_567, B256::ZERO);
        assert!(d1 != B256::ZERO && d1 != d2);
    }
}
