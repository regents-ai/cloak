use std::ffi::{CStr, c_char};
use std::panic::catch_unwind;

use cloak_core::boundless::{self, Approved, Envelope, Quote};
use serde_json::Value;

use crate::{FfiError, FfiResult, parse_params, to_c_string, val};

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
            let p = ffi_params!(params; header: String, payer: String, network: String, amount_micro_usd: u64);
            val(
                boundless::response(&p.header, &p.payer, &p.network, p.amount_micro_usd)
                    .map_err(error)?,
            )
        }
        "boundless.refund" => {
            let p = ffi_params!(params; line: String, amount_micro_usd: u64);
            val(boundless::refund(&p.line, p.amount_micro_usd).map_err(error)?)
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
