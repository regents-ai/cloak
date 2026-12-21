use std::ffi::{CStr, c_char};
use std::panic::catch_unwind;

use cloak_core::boundless::{self, Approved, Envelope, Quote};
use serde::Deserialize;
use serde_json::Value;

use crate::{FfiError, FfiResult, parse_params, to_c_string, val};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResponseParams {
    header: String,
    payer: String,
    network: String,
    amount_micro_usd: u64,
    #[serde(default)]
    cap_micro_usd: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundParams {
    line: String,
    amount_micro_usd: u64,
    #[serde(default)]
    cap_micro_usd: Option<u64>,
}

pub(super) fn dispatch(op: &str, params: Value) -> FfiResult {
    let error = |message| FfiError::new("boundless", message);
    match op {
        "boundless.validate_body" => {
            let p = ffi_params!(params; body: String, model: String);
            boundless::validate_body(&p.body, &p.model).map_err(error)?;
            val(true)
        }
        "boundless.prepare" => {
            let p = ffi_params!(params; body: String, envelope: Envelope);
            val(p.envelope.prepare(p.body).map_err(error)?)
        }
        "boundless.quote" => val(parse_params::<Quote>(params)?.review().map_err(error)?),
        "boundless.validate" => {
            parse_params::<Approved>(params)?
                .validate()
                .map_err(error)?;
            val(true)
        }
        "boundless.response" => {
            let p: ResponseParams = parse_params(params)?;
            let out = match p.cap_micro_usd {
                Some(cap) => boundless::response_capped(
                    &p.header,
                    &p.payer,
                    &p.network,
                    p.amount_micro_usd,
                    cap,
                ),
                None => boundless::response(&p.header, &p.payer, &p.network, p.amount_micro_usd),
            };
            val(out.map_err(error)?)
        }
        "boundless.refund" => {
            let p: RefundParams = parse_params(params)?;
            let out = match p.cap_micro_usd {
                Some(cap) => boundless::refund_capped(&p.line, p.amount_micro_usd, cap),
                None => boundless::refund(&p.line, p.amount_micro_usd),
            };
            val(out.map_err(error)?)
        }
        _ => Err(FfiError::new(
            "unknown_op",
            "Unsupported Boundless request.",
        )),
    }
}

/// # Safety
/// `json` must be a NUL-terminated UTF-8 Approved request and `key` readable for 32 bytes.
/// The caller owns both buffers and frees the returned header with cloak_ffi_free_string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloak_ffi_boundless_sign(
    json: *const c_char,
    key: *const u8,
    key_len: usize,
) -> *mut c_char {
    catch_unwind(|| {
        if json.is_null() || key.is_null() || key_len != 32 {
            return None;
        }
        let raw = unsafe { CStr::from_ptr(json) };
        let approved: Approved = serde_json::from_slice(raw.to_bytes()).ok()?;
        let key = unsafe { &*key.cast::<[u8; 32]>() };
        approved.sign(key).ok().map(to_c_string)
    })
    .ok()
    .flatten()
    .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloak_ffi_free_string;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    use std::ffi::CString;

    #[test]
    fn dispatch_and_c_abi_sign_roundtrip_and_reject_invalid_inputs() {
        let body = json!({
            "model": "deepseek/deepseek-v4-flash-0731",
            "messages": [{"role": "user", "content": "Hello"}],
            "max_tokens": 64,
            "stream": true
        })
        .to_string();
        assert_eq!(
            dispatch(
                "boundless.validate_body",
                json!({"body": body, "model": "deepseek/deepseek-v4-flash-0731"})
            )
            .unwrap(),
            json!(true)
        );

        let (payer, key_hex) = cloak_core::generate_secp256k1_evm_keypair();
        let key_bytes: [u8; 32] = hex::decode(key_hex.trim_start_matches("0x"))
            .unwrap()
            .try_into()
            .unwrap();
        let envelope = json!({
            "attemptId": "att-1",
            "caller": "chat",
            "model": "deepseek/deepseek-v4-flash-0731",
            "payer": payer,
            "network": "eip155:8453",
            "transport": "tor",
            "policyRevision": "rev-1",
            "capMicroUsd": 100_000
        });
        let prepared = dispatch(
            "boundless.prepare",
            json!({"body": body, "envelope": envelope}),
        )
        .unwrap();
        let req_hash = prepared["requestHash"].as_str().unwrap().to_string();

        let challenge_body = json!({
            "x402Version": 2,
            "resource": {
                "url": "https://api.inference.boundless.network/x402/v1/chat/completions",
                "description": "Boundless chat",
                "mimeType": "text/event-stream"
            },
            "accepts": [{
                "scheme": "exact",
                "network": "eip155:8453",
                "asset": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                "payTo": "0x0a29D1b5E3064CAca395CC5E687e4736215b5390",
                "amount": "20000",
                "maxTimeoutSeconds": 120,
                "extra": {
                    "name": "USD Coin",
                    "version": "2",
                    "paymentFlow": "upfront",
                    "assetTransferMethod": "eip3009"
                }
            }]
        })
        .to_string();
        let required = STANDARD.encode(challenge_body.as_bytes());
        let quote = json!({
            "body": body,
            "envelope": envelope,
            "requestHash": req_hash,
            "required": required,
            "challengeBody": challenge_body,
            "reservationId": "res-ffi-1",
            "reservedMicroUsd": 50_000
        });
        let approval = dispatch("boundless.quote", quote.clone()).unwrap();
        let approved = json!({"quote": quote, "approval": approval});
        assert_eq!(
            dispatch("boundless.validate", approved.clone()).unwrap(),
            json!(true)
        );

        let approved_cstr = CString::new(approved.to_string()).unwrap();
        // Null/wrong-length key must return null safely without panicking.
        assert!(
            unsafe { cloak_ffi_boundless_sign(approved_cstr.as_ptr(), key_bytes.as_ptr(), 16) }
                .is_null()
        );
        assert!(
            unsafe { cloak_ffi_boundless_sign(std::ptr::null(), key_bytes.as_ptr(), 32) }.is_null()
        );

        let sig_ptr =
            unsafe { cloak_ffi_boundless_sign(approved_cstr.as_ptr(), key_bytes.as_ptr(), 32) };
        assert!(!sig_ptr.is_null());
        let sig = unsafe { CStr::from_ptr(sig_ptr) }
            .to_str()
            .unwrap()
            .to_string();
        unsafe { cloak_ffi_free_string(sig_ptr) };
        assert!(!sig.is_empty());

        let tx = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let resp_hdr = STANDARD.encode(
            json!({"success": true, "transaction": tx, "network": "eip155:8453", "payer": payer})
                .to_string(),
        );
        let resp = dispatch(
            "boundless.response",
            json!({"header": resp_hdr, "payer": payer, "network": "eip155:8453", "amountMicroUsd": 20_000}),
        )
        .unwrap();
        assert_eq!(resp["success"], true);

        let refund = dispatch(
            "boundless.refund",
            json!({"line": format!(": x402 charged 0.005 USD; refund 0.015 USD tx {tx}"), "amountMicroUsd": 20_000}),
        )
        .unwrap();
        assert_eq!(refund["chargedMicroUsd"], 5_000);
        assert_eq!(refund["amountMicroUsd"], 15_000);
    }
}
