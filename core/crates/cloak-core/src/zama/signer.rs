//! Host-side EVM custody signer for `Private → Zama` (Sepolia v1 & audited networks).
//!
//! Security invariants:
//! - Private keys NEVER cross into `wallet/zama-worker/src/worker.mjs`; they enter this module
//!   inside `Zeroizing<String>` and are wiped on drop immediately after secp256k1 signing.
//! - Every EIP-1559 transaction signature MUST pass live egress posture, `VerifiedValid` wrapper,
//!   live `PolicyEpochStore` `ApprovalBindingV3` revalidation, target contract binding (including
//!   exact-amount ERC-20 `approve`, refusing `MaxUint256`), and cumulative
//!   `gas_limit * max_fee_per_gas <= intent.max_fee_wei` ceiling enforcement before signing.
//! - Every EIP-712 `UserDecryptRequestVerification` signature enforces live egress posture,
//!   valid non-zero contract addresses, and bounded decryption session duration (`1..=30` days).

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::approval_contract::ApprovalBindingV3;
use crate::credentials::keccak256;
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

/// Live Cloak posture context passed into host-side Zama signing functions.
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
    /// Cumulative maximum gas fee already committed by earlier steps in the same multi-tx flow.
    pub prior_step_max_fee_wei: String,
    /// Optional ERC-20 token address permitted ONLY for exact-amount `approve(wrapper, amount)`
    /// during `MakeConfidential` step 1.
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
    ZamaError::ApprovalRevalidationFailed {
        code: code.into(),
        message: message.into(),
    }
}

fn decode_prefixed_hex(raw: &str, field: &str, max_bytes: usize) -> Result<Vec<u8>, ZamaError> {
    let trimmed = raw.trim();
    let hex_body = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .ok_or_else(|| signing_err("invalid_hex", format!("{field} must be 0x-prefixed hex")))?;
    if hex_body.is_empty() || !hex_body.len().is_multiple_of(2) {
        return Err(signing_err(
            "invalid_hex",
            format!("{field} must be non-empty even-length hex"),
        ));
    }
    if hex_body.len() / 2 > max_bytes {
        return Err(signing_err(
            "hex_too_large",
            format!("{field} exceeds {max_bytes} bytes"),
        ));
    }
    hex::decode(hex_body)
        .map_err(|e| signing_err("invalid_hex", format!("invalid hex in {field}: {e}")))
}

fn parse_u128_decimal(raw: &str, field: &str) -> Result<u128, ZamaError> {
    raw.trim().parse::<u128>().map_err(|_| {
        signing_err(
            "invalid_fee",
            format!("{field} must be an unsigned integer"),
        )
    })
}

fn addr_word_32(addr: &str) -> Result<[u8; 32], ZamaError> {
    let validated = validate_evm_address(addr, "address")?;
    let bytes =
        hex::decode(&validated[2..]).map_err(|_| ZamaError::InvalidAddress { field: "address" })?;
    let mut word = [0u8; 32];
    word[12..32].copy_from_slice(&bytes);
    Ok(word)
}

fn u64_word_32(v: u64) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[24..32].copy_from_slice(&v.to_be_bytes());
    word
}

fn u128_word_32(v: u128) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[16..32].copy_from_slice(&v.to_be_bytes());
    word
}

/// Encodes `delegateForUserDecryption(address delegate, address contractAddress, uint64 expirationDate)`.
pub fn encode_zama_acl_delegate_calldata(
    delegate: &str,
    wrapper: &str,
    expiration_unix: u64,
) -> Result<String, ZamaError> {
    let mut out = Vec::with_capacity(100);
    out.extend_from_slice(&ACL_DELEGATE_USER_DECRYPT_SELECTOR);
    out.extend_from_slice(&addr_word_32(delegate)?);
    out.extend_from_slice(&addr_word_32(wrapper)?);
    out.extend_from_slice(&u64_word_32(expiration_unix));
    Ok(format!("0x{}", hex::encode(out)))
}

/// Encodes `revokeDelegationForUserDecryption(address delegate, address contractAddress)`.
pub fn encode_zama_acl_revoke_calldata(delegate: &str, wrapper: &str) -> Result<String, ZamaError> {
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&ACL_REVOKE_USER_DECRYPT_SELECTOR);
    out.extend_from_slice(&addr_word_32(delegate)?);
    out.extend_from_slice(&addr_word_32(wrapper)?);
    Ok(format!("0x{}", hex::encode(out)))
}

/// Encodes ERC-7984 `setOperator(address operator, uint48 until)` (`until = 0` revokes).
pub fn encode_zama_set_operator_calldata(
    operator: &str,
    valid_until_u48: u64,
) -> Result<String, ZamaError> {
    if valid_until_u48 > 0xffff_ffff_ffff {
        return Err(signing_err(
            "invalid_operator_expiry",
            "ERC-7984 setOperator validUntil must fit in uint48.",
        ));
    }
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&SET_OPERATOR_SELECTOR);
    out.extend_from_slice(&addr_word_32(operator)?);
    out.extend_from_slice(&u64_word_32(valid_until_u48));
    Ok(format!("0x{}", hex::encode(out)))
}

/// Encodes exact-amount ERC-20 `approve(address spender, uint256 value)`.
pub fn encode_exact_erc20_approve_calldata(
    spender: &str,
    amount_atomic: u128,
) -> Result<String, ZamaError> {
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&ERC20_APPROVE_SELECTOR);
    out.extend_from_slice(&addr_word_32(spender)?);
    out.extend_from_slice(&u128_word_32(amount_atomic));
    Ok(format!("0x{}", hex::encode(out)))
}

fn verify_exact_erc20_approve_calldata(
    calldata: &[u8],
    expected_spender: &str,
    expected_amount: u128,
) -> Result<(), ZamaError> {
    if calldata.len() != 68 || calldata[..4] != ERC20_APPROVE_SELECTOR {
        return Err(signing_err(
            "invalid_approve_calldata",
            "Step-1 token approval calldata must be exact 68-byte ERC-20 approve(address,uint256).",
        ));
    }
    if calldata[4..36] != addr_word_32(expected_spender)? {
        return Err(signing_err(
            "approve_spender_mismatch",
            "ERC-20 approve spender does not match the verified Zama wrapper.",
        ));
    }
    if calldata[36..68] != u128_word_32(expected_amount) {
        return Err(signing_err(
            "approve_amount_mismatch",
            "ERC-20 approve amount must match the exact reviewed amount (unlimited approvals refused).",
        ));
    }
    Ok(())
}

fn verify_acl_delegation_calldata(
    kind: ZamaOperationKind,
    calldata: &[u8],
    delegate: &str,
    wrapper: &str,
    now_unix: u64,
) -> Result<(), ZamaError> {
    if delegate.eq_ignore_ascii_case(wrapper) {
        return Err(signing_err(
            "delegate_cannot_be_contract",
            "Delegated viewer address cannot equal the confidential token wrapper contract.",
        ));
    }
    let delegate_word = addr_word_32(delegate)?;
    let wrapper_word = addr_word_32(wrapper)?;
    match kind {
        ZamaOperationKind::GrantDecryption => {
            if calldata.len() != 100 || calldata[..4] != ACL_DELEGATE_USER_DECRYPT_SELECTOR {
                return Err(signing_err(
                    "invalid_acl_calldata",
                    "GrantDecryption calldata must be 100-byte ACL delegateForUserDecryption(address,address,uint64).",
                ));
            }
            if calldata[4..36] != delegate_word || calldata[36..68] != wrapper_word {
                return Err(signing_err(
                    "acl_args_mismatch",
                    "ACL delegation arguments do not match the reviewed viewer and wrapper.",
                ));
            }
            if calldata[68..92] != [0u8; 24] {
                return Err(signing_err(
                    "invalid_acl_expiry",
                    "ACL expirationDate must fit in uint64.",
                ));
            }
            let exp = u64::from_be_bytes(calldata[92..100].try_into().unwrap_or([0u8; 8]));
            if exp <= now_unix {
                return Err(signing_err(
                    "expiration_in_the_past",
                    "ACL delegated decryption expirationDate must be strictly in the future.",
                ));
            }
            Ok(())
        }
        ZamaOperationKind::RevokeDecryption => {
            if calldata.len() != 68 || calldata[..4] != ACL_REVOKE_USER_DECRYPT_SELECTOR {
                return Err(signing_err(
                    "invalid_acl_calldata",
                    "RevokeDecryption calldata must be 68-byte ACL revokeDelegationForUserDecryption(address,address).",
                ));
            }
            if calldata[4..36] != delegate_word || calldata[36..68] != wrapper_word {
                return Err(signing_err(
                    "acl_args_mismatch",
                    "ACL revocation arguments do not match the reviewed viewer and wrapper.",
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn verify_set_operator_calldata(
    kind: ZamaOperationKind,
    calldata: &[u8],
    operator: &str,
    now_unix: u64,
) -> Result<(), ZamaError> {
    if calldata.len() != 68 || calldata[..4] != SET_OPERATOR_SELECTOR {
        return Err(signing_err(
            "invalid_operator_calldata",
            "Operator calldata must be 68-byte ERC-7984 setOperator(address,uint48).",
        ));
    }
    if calldata[4..36] != addr_word_32(operator)? || calldata[36..62] != [0u8; 26] {
        return Err(signing_err(
            "operator_args_mismatch",
            "ERC-7984 setOperator arguments do not match the reviewed spender or uint48 expiry.",
        ));
    }
    let mut ts_bytes = [0u8; 8];
    ts_bytes[2..8].copy_from_slice(&calldata[62..68]);
    let until = u64::from_be_bytes(ts_bytes);
    if kind == ZamaOperationKind::RevokeOperator && until != 0 {
        return Err(signing_err(
            "revoke_operator_nonzero_expiry",
            "RevokeOperator must set validUntil == 0.",
        ));
    }
    if kind == ZamaOperationKind::SetOperator && until <= now_unix {
        return Err(signing_err(
            "operator_expiry_in_past",
            "SetOperator validUntil must be strictly in the future.",
        ));
    }
    Ok(())
}

/// Signs a Zama EIP-1559 (Type-2) transaction inside Cloak's host custody boundary ONLY after
/// live posture, `VerifiedValid` wrapper, live `PolicyEpochStore` `ApprovalBindingV3`, target
/// contract binding, and cumulative gas fee ceiling checks all pass.
pub fn sign_zama_eip1559_tx(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    req: ZamaSignEip1559Request,
    now: DateTime<Utc>,
) -> Result<ZamaSignedTxOutcome, ZamaError> {
    let live_policy = validate_zama_action_preconditions(
        data_dir,
        posture.profile,
        posture.offline_enforced,
        posture.prefer_tor,
        posture.tor_socks_proxy,
        posture.has_user_relayer_api_key,
        &req.intent,
        req.source_proposal_id.as_deref(),
        now,
    )?;
    verify_zama_approval_for_execution(
        &req.binding,
        &req.intent,
        &live_policy,
        req.actual_cost_micro_usd,
        now,
    )?;

    let to = validate_evm_address(&req.to, "to")?;
    let calldata = decode_prefixed_hex(&req.data_hex, "dataHex", MAX_CALLDATA_BYTES)?;
    if calldata.len() < 4 {
        return Err(signing_err(
            "invalid_calldata",
            "Zama contract transaction must include a 4-byte function selector.",
        ));
    }
    let value_wei = parse_u128_decimal(&req.value_wei, "valueWei")?;
    if value_wei != 0 {
        return Err(signing_err(
            "nonzero_eth_value_refused",
            "Zama confidential token transactions must have valueWei == 0.",
        ));
    }
    if !(MIN_GAS_LIMIT..=MAX_GAS_LIMIT).contains(&req.gas_limit) {
        return Err(signing_err(
            "invalid_gas_limit",
            format!("gasLimit must be within {MIN_GAS_LIMIT}..={MAX_GAS_LIMIT}"),
        ));
    }
    let max_priority =
        parse_u128_decimal(&req.max_priority_fee_per_gas_wei, "maxPriorityFeePerGasWei")?;
    let max_fee_per_gas = parse_u128_decimal(&req.max_fee_per_gas_wei, "maxFeePerGasWei")?;
    if max_fee_per_gas == 0 || max_priority > max_fee_per_gas {
        return Err(signing_err(
            "invalid_fee_bounds",
            "maxFeePerGasWei must be > 0 and >= maxPriorityFeePerGasWei.",
        ));
    }
    let approved_cap = validate_positive_atomic_u128(&req.intent.max_fee_wei, "maxFeeWei")?;
    let prior_fee = parse_u128_decimal(&req.prior_step_max_fee_wei, "priorStepMaxFeeWei")?;
    let max_possible_fee = (req.gas_limit as u128)
        .checked_mul(max_fee_per_gas)
        .ok_or_else(|| signing_err("fee_overflow", "gasLimit * maxFeePerGasWei overflowed"))?;
    let cumulative_fee = prior_fee
        .checked_add(max_possible_fee)
        .ok_or_else(|| signing_err("fee_overflow", "cumulative multi-tx gas fee overflowed"))?;
    if cumulative_fee > approved_cap {
        return Err(signing_err(
            "tx_fee_exceeds_approval_cap",
            format!(
                "Combined maximum transaction fee ({cumulative_fee} wei) exceeds approved ceiling ({approved_cap} wei)."
            ),
        ));
    }

    let now_unix = now.timestamp().max(0) as u64;
    if matches!(
        req.intent.kind,
        ZamaOperationKind::GrantDecryption | ZamaOperationKind::RevokeDecryption
    ) {
        let acl = reviewed_zama_deployment(req.intent.network)
            .acl_contract_address
            .ok_or_else(|| {
                signing_err(
                    "acl_contract_unavailable",
                    "No reviewed Zama ACL contract is configured for this network.",
                )
            })?;
        if !to.eq_ignore_ascii_case(&acl) {
            return Err(signing_err(
                "tx_target_mismatch",
                "Delegated decryption transaction target must match the reviewed Zama ACL contract.",
            ));
        }
        verify_acl_delegation_calldata(
            req.intent.kind,
            &calldata,
            &req.intent.recipient_or_target,
            &req.intent.wrapper_address,
            now_unix,
        )?;
    } else if !to.eq_ignore_ascii_case(&req.intent.wrapper_address) {
        let allowed_token = req
            .allowed_approve_token
            .as_deref()
            .filter(|_| req.intent.kind == ZamaOperationKind::MakeConfidential)
            .map(|t| validate_evm_address(t, "allowedApproveToken"))
            .transpose()?;
        if allowed_token
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(&to))
        {
            let amount = validate_positive_atomic_u128(
                &req.intent.plaintext_amount_atomic,
                "plaintextAmountAtomic",
            )?;
            verify_exact_erc20_approve_calldata(&calldata, &req.intent.wrapper_address, amount)?;
        } else {
            return Err(signing_err(
                "tx_target_mismatch",
                "Transaction target does not match the verified Zama wrapper contract.",
            ));
        }
    } else if matches!(
        req.intent.kind,
        ZamaOperationKind::SetOperator | ZamaOperationKind::RevokeOperator
    ) {
        verify_set_operator_calldata(
            req.intent.kind,
            &calldata,
            &req.intent.recipient_or_target,
            now_unix,
        )?;
    }

    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;
    if req.intent.kind == ZamaOperationKind::GrantDecryption
        && signer
            .payer_address()
            .eq_ignore_ascii_case(&req.intent.recipient_or_target)
    {
        return Err(signing_err(
            "sender_cannot_be_delegate",
            "You cannot delegate user decryption to your own signing address.",
        ));
    }
    let signed_bytes = encode_signed_eip1559_tx(
        &signer,
        req.intent.network.chain_id(),
        req.nonce,
        max_priority,
        max_fee_per_gas,
        req.gas_limit,
        &to,
        value_wei,
        &calldata,
    )
    .map_err(|e| signing_err("eip1559_sign_failed", e.to_string()))?;

    let tx_hash = format!("0x{}", hex::encode(keccak256(&signed_bytes)));
    let binding_digest = req
        .binding
        .canonical_sha256()
        .map_err(|e| signing_err("jcs_error", e.to_string()))?;

    Ok(ZamaSignedTxOutcome {
        signed_raw_tx_hex: format!("0x{}", hex::encode(signed_bytes)),
        tx_hash,
        signer_address: signer.payer_address().to_string(),
        max_possible_fee_wei: max_possible_fee.to_string(),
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
    if public_key_bytes.len() < 32 || public_key_bytes.len() > 1024 {
        return Err(signing_err(
            "invalid_decrypt_public_key",
            "publicKey must be 32..=1024 bytes",
        ));
    }
    if contract_addresses.is_empty() || contract_addresses.len() > 16 {
        return Err(signing_err(
            "invalid_contract_addresses",
            "contractAddresses must contain 1..=16 verified EVM addresses",
        ));
    }
    if start_timestamp == 0 || duration_days == 0 || duration_days > MAX_DECRYPT_DURATION_DAYS {
        return Err(signing_err(
            "invalid_decrypt_window",
            format!("durationDays must be 1..={MAX_DECRYPT_DURATION_DAYS} and startTimestamp > 0"),
        ));
    }

    let domain_typehash = keccak256(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let mut domain_buf = Vec::with_capacity(5 * 32);
    domain_buf.extend_from_slice(&domain_typehash);
    domain_buf.extend_from_slice(&keccak256(b"Decryption"));
    domain_buf.extend_from_slice(&keccak256(b"1"));
    domain_buf.extend_from_slice(&u64_word_32(chain_id));
    domain_buf.extend_from_slice(&addr_word_32(verifying_contract)?);
    let domain_sep = keccak256(&domain_buf);

    let struct_typehash = keccak256(
        b"UserDecryptRequestVerification(bytes publicKey,address[] contractAddresses,uint256 startTimestamp,uint256 durationDays)",
    );
    let mut addr_concat = Vec::with_capacity(contract_addresses.len() * 32);
    for addr in contract_addresses {
        addr_concat.extend_from_slice(&addr_word_32(addr)?);
    }
    let mut struct_buf = Vec::with_capacity(5 * 32);
    struct_buf.extend_from_slice(&struct_typehash);
    struct_buf.extend_from_slice(&keccak256(public_key_bytes));
    struct_buf.extend_from_slice(&keccak256(&addr_concat));
    struct_buf.extend_from_slice(&u64_word_32(start_timestamp));
    struct_buf.extend_from_slice(&u64_word_32(duration_days));
    let struct_hash = keccak256(&struct_buf);

    let mut preimage = [0u8; 66];
    preimage[0] = 0x19;
    preimage[1] = 0x01;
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
        posture.profile,
        posture.offline_enforced,
        posture.prefer_tor,
        posture.tor_socks_proxy,
        req.network,
        posture.has_user_relayer_api_key,
    );
    if !egress.allowed {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: egress.code,
            message: egress.reason.unwrap_or_else(|| {
                "Zama decryption signing blocked by live security posture.".into()
            }),
        });
    }
    let pk_bytes = decode_prefixed_hex(&req.public_key_hex, "publicKeyHex", 1024)?;
    let digest = compute_zama_user_decrypt_eip712_digest(
        req.network.chain_id(),
        &req.verifying_contract,
        &pk_bytes,
        &req.contract_addresses,
        req.start_timestamp,
        req.duration_days,
    )?;
    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;
    let sig65 = signer
        .sign_digest_raw_65(&digest)
        .map_err(|e| signing_err("eip712_sign_failed", e.to_string()))?;
    Ok(ZamaSignedTypedDataOutcome {
        signature: format!("0x{}", hex::encode(sig65)),
        digest: format!("0x{}", hex::encode(digest)),
        signer_address: signer.payer_address().to_string(),
    })
}
