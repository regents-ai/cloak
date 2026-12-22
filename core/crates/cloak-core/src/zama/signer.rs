//! Host-side EVM custody signer for `Private → Zama` (Sepolia v1 & audited networks).

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::approval_contract::ApprovalBindingV3;
use crate::credentials::{keccak_words, keccak256};
use crate::integration_kit::{
    addr_to_word, encode_hex_0x, u64_to_word, u128_to_word, word_to_u64,
};
use crate::security_profile::SecurityProfile;
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner, encode_signed_eip1559_tx};
use crate::zama::journal::{
    ZamaApprovalIntent, ZamaOperationKind, validate_zama_action_preconditions,
    verify_zama_approval_for_execution,
};
use crate::zama::policy::{
    ZamaError, ZamaNetwork, evaluate_zama_egress, validate_evm_address,
    validate_positive_atomic_u128,
};
use crate::zama::registry::reviewed_zama_deployment;

const ERC20_APPROVE_SELECTOR: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];
const SET_OPERATOR_SELECTOR: [u8; 4] = [0xd4, 0xfe, 0xbb, 0x96];
const ACL_DELEGATE_USER_DECRYPT_SELECTOR: [u8; 4] = [0x04, 0xf6, 0x1a, 0x95];
const ACL_REVOKE_USER_DECRYPT_SELECTOR: [u8; 4] = [0x66, 0x9e, 0x63, 0x16];
const MAX_CALLDATA_BYTES: usize = 128 * 1024;
const MIN_GAS_LIMIT: u64 = 21_000;
const MAX_GAS_LIMIT: u64 = 15_000_000;
const MAX_DECRYPT_DURATION_DAYS: u64 = 30;

#[derive(Debug, Clone, Copy)]
pub struct ZamaSigningPosture<'a> {
    pub profile: SecurityProfile,
    pub offline_enforced: bool,
    pub prefer_tor: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub has_user_relayer_api_key: bool,
}

#[derive(Debug, Clone)]
pub struct ZamaSignEip1559Request {
    pub binding: ApprovalBindingV3,
    pub intent: ZamaApprovalIntent,
    pub source_proposal_id: Option<String>,
    pub private_key_hex: Zeroizing<String>,
    pub to: String,
    pub data_hex: String,
    pub value_wei: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub max_priority_fee_per_gas_wei: String,
    pub max_fee_per_gas_wei: String,
    pub prior_step_max_fee_wei: String,
    pub allowed_approve_token: Option<String>,
    pub actual_cost_micro_usd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaSignedTxOutcome {
    pub signed_raw_tx_hex: String,
    pub tx_hash: String,
    pub signer_address: String,
    pub max_possible_fee_wei: String,
    pub approval_binding_digest: String,
}

#[derive(Debug, Clone)]
pub struct ZamaUserDecryptSignRequest {
    pub network: ZamaNetwork,
    pub private_key_hex: Zeroizing<String>,
    pub verifying_contract: String,
    pub public_key_hex: String,
    pub contract_addresses: Vec<String>,
    pub start_timestamp: u64,
    pub duration_days: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaSignedTypedDataOutcome {
    pub signature: String,
    pub digest: String,
    pub signer_address: String,
}

fn signing_err(code: &'static str, message: impl Into<String>) -> ZamaError {
    ZamaError::ApprovalRevalidationFailed { code: code.into(), message: message.into() }
}
fn ensure_sign(cond: bool, code: &'static str, msg: impl Into<String>) -> Result<(), ZamaError> {
    if cond { Ok(()) } else { Err(signing_err(code, msg)) }
}

fn decode_prefixed_hex(raw: &str, field: &str, max_bytes: usize) -> Result<Vec<u8>, ZamaError> {
    let t = raw.trim();
    let body = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
        .ok_or_else(|| signing_err("invalid_hex", format!("{field} must be 0x-prefixed hex")))?;
    ensure_sign(
        !body.is_empty() && body.len().is_multiple_of(2),
        "invalid_hex",
        format!("{field} must be non-empty even-length hex"),
    )?;
    ensure_sign(body.len() / 2 <= max_bytes, "hex_too_large", format!("{field} exceeds {max_bytes} bytes"))?;
    hex::decode(body).map_err(|e| signing_err("invalid_hex", format!("invalid hex in {field}: {e}")))
}

fn parse_u128_decimal(raw: &str, field: &str) -> Result<u128, ZamaError> {
    raw.trim().parse::<u128>().map_err(|_| signing_err("invalid_fee", format!("{field} must be an unsigned integer")))
}

fn addr_word_32(addr: &str) -> Result<[u8; 32], ZamaError> {
    addr_to_word(addr, true).map_err(|_| ZamaError::InvalidAddress { field: "address" })
}

fn encode_sel(sel: [u8; 4], words: &[[u8; 32]]) -> String {
    let mut out = Vec::with_capacity(4 + words.len() * 32);
    out.extend_from_slice(&sel);
    for w in words { out.extend_from_slice(w); }
    encode_hex_0x(&out)
}

pub fn encode_zama_acl_delegate_calldata(delegate: &str, wrapper: &str, expiration_unix: u64) -> Result<String, ZamaError> {
    Ok(encode_sel(
        ACL_DELEGATE_USER_DECRYPT_SELECTOR,
        &[addr_word_32(delegate)?, addr_word_32(wrapper)?, u64_to_word(expiration_unix)],
    ))
}

pub fn encode_zama_acl_revoke_calldata(delegate: &str, wrapper: &str) -> Result<String, ZamaError> {
    Ok(encode_sel(ACL_REVOKE_USER_DECRYPT_SELECTOR, &[addr_word_32(delegate)?, addr_word_32(wrapper)?]))
}

pub fn encode_zama_set_operator_calldata(operator: &str, valid_until_u48: u64) -> Result<String, ZamaError> {
    ensure_sign(
        valid_until_u48 <= 0xffff_ffff_ffff,
        "invalid_operator_expiry",
        "ERC-7984 setOperator validUntil must fit in uint48.",
    )?;
    Ok(encode_sel(SET_OPERATOR_SELECTOR, &[addr_word_32(operator)?, u64_to_word(valid_until_u48)]))
}

pub fn encode_exact_erc20_approve_calldata(spender: &str, amount_atomic: u128) -> Result<String, ZamaError> {
    Ok(encode_sel(ERC20_APPROVE_SELECTOR, &[addr_word_32(spender)?, u128_to_word(amount_atomic)]))
}

fn verify_exact_erc20_approve_calldata(calldata: &[u8], expected_spender: &str, expected_amount: u128) -> Result<(), ZamaError> {
    ensure_sign(calldata.len() == 68 && calldata[..4] == ERC20_APPROVE_SELECTOR,
        "invalid_approve_calldata", "Step-1 token approval calldata must be exact 68-byte ERC-20 approve(address,uint256).")?;
    ensure_sign(calldata[4..36] == addr_word_32(expected_spender)?,
        "approve_spender_mismatch", "ERC-20 approve spender does not match the verified Zama wrapper.")?;
    ensure_sign(calldata[36..68] == u128_to_word(expected_amount),
        "approve_amount_mismatch", "ERC-20 approve amount must match the exact reviewed amount (unlimited approvals refused).")
}

fn verify_acl_delegation_calldata(
    kind: ZamaOperationKind,
    calldata: &[u8],
    delegate: &str,
    wrapper: &str,
    now_unix: u64,
) -> Result<(), ZamaError> {
    ensure_sign(!delegate.eq_ignore_ascii_case(wrapper),
        "delegate_cannot_be_contract", "Delegated viewer address cannot equal the confidential token wrapper contract.")?;
    let (dw, ww) = (addr_word_32(delegate)?, addr_word_32(wrapper)?);
    let (want_len, want_sel, bad_msg, arg_msg) = match kind {
        ZamaOperationKind::GrantDecryption => (
            100, ACL_DELEGATE_USER_DECRYPT_SELECTOR,
            "GrantDecryption calldata must be 100-byte ACL delegateForUserDecryption(address,address,uint64).",
            "ACL delegation arguments do not match the reviewed viewer and wrapper.",
        ),
        ZamaOperationKind::RevokeDecryption => (
            68, ACL_REVOKE_USER_DECRYPT_SELECTOR,
            "RevokeDecryption calldata must be 68-byte ACL revokeDelegationForUserDecryption(address,address).",
            "ACL revocation arguments do not match the reviewed viewer and wrapper.",
        ),
        _ => return Ok(()),
    };
    ensure_sign(calldata.len() == want_len && calldata[..4] == want_sel, "invalid_acl_calldata", bad_msg)?;
    ensure_sign(calldata[4..36] == dw && calldata[36..68] == ww, "acl_args_mismatch", arg_msg)?;
    if kind == ZamaOperationKind::GrantDecryption {
        let exp = word_to_u64(&calldata[68..100])
            .map_err(|_| signing_err("invalid_acl_expiry", "ACL expirationDate must fit in uint64."))?;
        ensure_sign(
            exp > now_unix,
            "expiration_in_the_past",
            "ACL delegated decryption expirationDate must be strictly in the future.",
        )?;
    }
    Ok(())
}

fn verify_set_operator_calldata(kind: ZamaOperationKind, calldata: &[u8], operator: &str, now_unix: u64) -> Result<(), ZamaError> {
    ensure_sign(calldata.len() == 68 && calldata[..4] == SET_OPERATOR_SELECTOR,
        "invalid_operator_calldata", "Operator calldata must be 68-byte ERC-7984 setOperator(address,uint48).")?;
    ensure_sign(calldata[4..36] == addr_word_32(operator)? && calldata[36..62] == [0u8; 26],
        "operator_args_mismatch", "ERC-7984 setOperator arguments do not match the reviewed spender or uint48 expiry.")?;
    let until = word_to_u64(&calldata[36..68]).map_err(|_| signing_err("operator_args_mismatch", "invalid uint48 expiry"))?;
    ensure_sign(!(kind == ZamaOperationKind::RevokeOperator && until != 0),
        "revoke_operator_nonzero_expiry", "RevokeOperator must set validUntil == 0.")?;
    ensure_sign(!(kind == ZamaOperationKind::SetOperator && until <= now_unix),
        "operator_expiry_in_past", "SetOperator validUntil must be strictly in the future.")
}

/// Signs a Zama EIP-1559 (Type-2) transaction inside Cloak's host custody boundary.
pub fn sign_zama_eip1559_tx(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    req: ZamaSignEip1559Request,
    now: DateTime<Utc>,
) -> Result<ZamaSignedTxOutcome, ZamaError> {
    let live_policy = validate_zama_action_preconditions(data_dir, posture, &req.intent, req.source_proposal_id.as_deref(), now)?;
    verify_zama_approval_for_execution(&req.binding, &req.intent, &live_policy, req.actual_cost_micro_usd, now)?;

    let to = validate_evm_address(&req.to, "to")?;
    let calldata = decode_prefixed_hex(&req.data_hex, "dataHex", MAX_CALLDATA_BYTES)?;
    ensure_sign(calldata.len() >= 4, "invalid_calldata", "Zama contract transaction must include a 4-byte function selector.")?;
    let value_wei = parse_u128_decimal(&req.value_wei, "valueWei")?;
    ensure_sign(value_wei == 0, "nonzero_eth_value_refused", "Zama confidential token transactions must have valueWei == 0.")?;
    ensure_sign((MIN_GAS_LIMIT..=MAX_GAS_LIMIT).contains(&req.gas_limit),
        "invalid_gas_limit", format!("gasLimit must be within {MIN_GAS_LIMIT}..={MAX_GAS_LIMIT}"))?;
    let max_priority = parse_u128_decimal(&req.max_priority_fee_per_gas_wei, "maxPriorityFeePerGasWei")?;
    let max_fee_per_gas = parse_u128_decimal(&req.max_fee_per_gas_wei, "maxFeePerGasWei")?;
    ensure_sign(max_fee_per_gas > 0 && max_priority <= max_fee_per_gas,
        "invalid_fee_bounds", "maxFeePerGasWei must be > 0 and >= maxPriorityFeePerGasWei.")?;
    let approved_cap = validate_positive_atomic_u128(&req.intent.max_fee_wei, "maxFeeWei")?;
    let prior_fee = parse_u128_decimal(&req.prior_step_max_fee_wei, "priorStepMaxFeeWei")?;
    let max_possible_fee = u128::from(req.gas_limit).checked_mul(max_fee_per_gas)
        .ok_or_else(|| signing_err("fee_overflow", "gasLimit * maxFeePerGasWei overflowed"))?;
    let cumulative_fee = prior_fee.checked_add(max_possible_fee)
        .ok_or_else(|| signing_err("fee_overflow", "cumulative multi-tx gas fee overflowed"))?;
    ensure_sign(cumulative_fee <= approved_cap, "tx_fee_exceeds_approval_cap",
        format!("Combined maximum transaction fee ({cumulative_fee} wei) exceeds approved ceiling ({approved_cap} wei)."))?;

    let now_unix = now.timestamp().max(0) as u64;
    if matches!(req.intent.kind, ZamaOperationKind::GrantDecryption | ZamaOperationKind::RevokeDecryption) {
        let acl = reviewed_zama_deployment(req.intent.network).acl_contract_address
            .ok_or_else(|| signing_err("acl_contract_unavailable", "No reviewed Zama ACL contract is configured for this network."))?;
        ensure_sign(to.eq_ignore_ascii_case(&acl),
            "tx_target_mismatch", "Delegated decryption transaction target must match the reviewed Zama ACL contract.")?;
        verify_acl_delegation_calldata(
            req.intent.kind, &calldata, &req.intent.recipient_or_target, &req.intent.wrapper_address, now_unix,
        )?;
    } else if !to.eq_ignore_ascii_case(&req.intent.wrapper_address) {
        let allowed_token = req.allowed_approve_token.as_deref()
            .filter(|_| req.intent.kind == ZamaOperationKind::MakeConfidential)
            .map(|t| validate_evm_address(t, "allowedApproveToken")).transpose()?;
        if allowed_token.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(&to)) {
            let amount = validate_positive_atomic_u128(&req.intent.plaintext_amount_atomic, "plaintextAmountAtomic")?;
            verify_exact_erc20_approve_calldata(&calldata, &req.intent.wrapper_address, amount)?;
        } else {
            return Err(signing_err("tx_target_mismatch", "Transaction target does not match the verified Zama wrapper contract."));
        }
    } else if matches!(req.intent.kind, ZamaOperationKind::SetOperator | ZamaOperationKind::RevokeOperator) {
        verify_set_operator_calldata(req.intent.kind, &calldata, &req.intent.recipient_or_target, now_unix)?;
    }

    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;
    let self_grant = req.intent.kind == ZamaOperationKind::GrantDecryption
        && signer.payer_address().eq_ignore_ascii_case(&req.intent.recipient_or_target);
    ensure_sign(!self_grant,
        "sender_cannot_be_delegate", "You cannot delegate user decryption to your own signing address.")?;
    let signed_bytes = encode_signed_eip1559_tx(
        &signer, req.intent.network.chain_id(), req.nonce, max_priority, max_fee_per_gas, req.gas_limit, &to, value_wei, &calldata,
    ).map_err(|e| signing_err("eip1559_sign_failed", e.to_string()))?;
    let binding_digest = req.binding.canonical_sha256().map_err(|e| signing_err("jcs_error", e.to_string()))?;
    Ok(ZamaSignedTxOutcome {
        tx_hash: encode_hex_0x(&keccak256(&signed_bytes)), signed_raw_tx_hex: encode_hex_0x(&signed_bytes),
        signer_address: signer.payer_address().into(), max_possible_fee_wei: max_possible_fee.to_string(),
        approval_binding_digest: binding_digest,
    })
}

/// Computes the canonical Zama Protocol EIP-712 digest for `UserDecryptRequestVerification`.
pub fn compute_zama_user_decrypt_eip712_digest(
    chain_id: u64,
    verifying_contract: &str,
    public_key_bytes: &[u8],
    contract_addresses: &[String],
    start_timestamp: u64,
    duration_days: u64,
) -> Result<[u8; 32], ZamaError> {
    ensure_sign((32..=1024).contains(&public_key_bytes.len()), "invalid_decrypt_public_key", "publicKey must be 32..=1024 bytes")?;
    ensure_sign(!contract_addresses.is_empty() && contract_addresses.len() <= 16,
        "invalid_contract_addresses", "contractAddresses must contain 1..=16 verified EVM addresses")?;
    ensure_sign(start_timestamp > 0 && duration_days > 0 && duration_days <= MAX_DECRYPT_DURATION_DAYS,
        "invalid_decrypt_window", format!("durationDays must be 1..={MAX_DECRYPT_DURATION_DAYS} and startTimestamp > 0"))?;
    let domain_sep = keccak_words(&[
        keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
        keccak256(b"Decryption"), keccak256(b"1"), u64_to_word(chain_id), addr_word_32(verifying_contract)?,
    ]);
    let addr_words: Vec<[u8; 32]> = contract_addresses.iter().map(|a| addr_word_32(a)).collect::<Result<_, _>>()?;
    let struct_hash = keccak_words(&[
        keccak256(
            b"UserDecryptRequestVerification(bytes publicKey,address[] contractAddresses,uint256 startTimestamp,uint256 durationDays)",
        ),
        keccak256(public_key_bytes), keccak_words(&addr_words), u64_to_word(start_timestamp), u64_to_word(duration_days),
    ]);
    let mut preimage = [0u8; 66];
    preimage[..2].copy_from_slice(&[0x19, 0x01]);
    preimage[2..34].copy_from_slice(&domain_sep);
    preimage[34..66].copy_from_slice(&struct_hash);
    Ok(keccak256(&preimage))
}

/// Signs a Zama EIP-712 `UserDecryptRequestVerification` session request on the host.
pub fn sign_zama_user_decrypt_eip712(
    posture: ZamaSigningPosture<'_>,
    req: ZamaUserDecryptSignRequest,
) -> Result<ZamaSignedTypedDataOutcome, ZamaError> {
    let egress = evaluate_zama_egress(
        posture.profile, posture.offline_enforced, posture.prefer_tor,
        posture.tor_socks_proxy, req.network, posture.has_user_relayer_api_key,
    );
    if !egress.allowed {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: egress.code,
            message: egress.reason.unwrap_or_else(|| "Zama decryption signing blocked by live security posture.".into()),
        });
    }
    let pk_bytes = decode_prefixed_hex(&req.public_key_hex, "publicKeyHex", 1024)?;
    let digest = compute_zama_user_decrypt_eip712_digest(
        req.network.chain_id(), &req.verifying_contract, &pk_bytes, &req.contract_addresses, req.start_timestamp, req.duration_days,
    )?;
    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;
    let sig65 = signer.sign_digest_raw_65(&digest).map_err(|e| signing_err("eip712_sign_failed", e.to_string()))?;
    Ok(ZamaSignedTypedDataOutcome {
        signature: encode_hex_0x(&sig65),
        digest: encode_hex_0x(&digest),
        signer_address: signer.payer_address().into(),
    })
}
