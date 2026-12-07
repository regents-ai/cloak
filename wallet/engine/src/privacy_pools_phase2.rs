//! Privacy Pools v2 Phase 2: Base `ppUSDC` → Disjoint Zero-ETH Ephemeral EOA →
//! Venice / Surplus x402 v2 (`EIP-3009 exact` & `Permit2 upto`) Private AI Handoff,
//! plus Stage E Layer-1-PQ-to-Layer-2-Pool Boundary Guard.

use std::collections::BTreeSet;

use alloy::{
    primitives::{Address, B256, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    phase3_swap_ai::HARD_MAX_SLIPPAGE_BPS,
    pq_frames::{PQ_HONEST_SECURITY_LABEL, SignatureScheme},
    privacy_pools::CeremonyTier,
    privacy_pools_tx::SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING,
    protocol::Failure,
};

pub const BASE_CHAIN_ID: u64 = 8_453;
pub const BASE_USDC_ADDRESS: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub const BASE_PP_USDC_ADDRESS: &str = "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094";
pub const BASE_PP_ROUTER_ADDRESS: &str = "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e";
pub const BASE_PERMIT2_ADDRESS: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
pub const BASE_SURPLUS_UPTO_PROXY: &str = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002";

pub const BASE_USDC_DOMAIN_SEPARATOR_HEX: &str =
    "0x02fa7265e7c5d81118673727957699e4d68f74cd74b7db77da710fe8a2c7834f";
pub const BASE_PERMIT2_DOMAIN_SEPARATOR_HEX: &str =
    "0x3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07";

pub const DEFAULT_MAX_TURN_MICRO_USD: u64 = 250_000;
pub const MIN_X402_TIMEOUT_SECS: u64 = 30;
pub const MAX_X402_TIMEOUT_SECS: u64 = 600;
pub const SELECTOR_USDC_TRANSFER_WITH_AUTH: [u8; 4] = [0xe3, 0xee, 0x16, 0x0e];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum X402PaymentScheme {
    ExactEip3009,
    UptoPermit2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase2AiTarget {
    VeniceBaseUsdc,
    SurplusBaseUsdc,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase2HandoffPlanRequest {
    pub op_id: String,
    pub target: Phase2AiTarget,
    pub scheme: X402PaymentScheme,
    pub main_eoa_address: String,
    pub fresh_ephemeral_address: String,
    pub ephemeral_index: u32,
    pub used_ephemeral_addresses: Vec<String>,
    pub pay_to_address: String,
    #[serde(default)]
    pub facilitator_address: Option<String>,
    pub pp_usdc_shares_raw: u128,
    pub live_exchange_rate_micro_usdc_per_share: u128,
    pub max_slippage_bps: u32,
    pub x402_amount_micro_usdc: u64,
    pub max_turn_cap_micro_usdc: u64,
    pub timeout_seconds: u64,
    #[serde(default)]
    pub has_unsettled_x402_guard: bool,
    pub base_production_ceremony_verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase2HandoffPlan {
    pub op_id: String,
    pub chain_id: u64,
    pub ceremony_tier: CeremonyTier,
    pub target: Phase2AiTarget,
    pub scheme: X402PaymentScheme,
    pub pp_router_address: String,
    pub pp_router_withdraw_selector: String,
    pub pp_usdc_address: String,
    pub usdc_address: String,
    pub fresh_ephemeral_address: String,
    pub ephemeral_index: u32,
    pub pay_to_address: String,
    pub facilitator_address: Option<String>,
    pub pp_usdc_shares_raw: String,
    pub expected_underlying_micro_usdc: u64,
    pub min_underlying_out_micro_usdc: u64,
    pub x402_amount_micro_usdc: u64,
    pub max_turn_cap_micro_usdc: u64,
    pub timeout_seconds: u64,
    pub requires_ephemeral_eth: bool,
    pub plan_sha256: String,
    pub honest_scope_note: String,
}

pub fn build_phase2_handoff_plan(
    req: &Phase2HandoffPlanRequest,
) -> Result<Phase2HandoffPlan, Failure> {
    if !req.base_production_ceremony_verified {
        return Err(Failure::rejected(
            "Base 1.1.0 production Groth16 ceremony codehash must be verified before Phase 2 handoff.",
            "pp_p2_ceremony_unverified",
        ));
    }
    if req.has_unsettled_x402_guard {
        return Err(Failure::rejected(
            "An earlier x402 authorization for this ephemeral wallet is still unsettled; reconcile before signing another.",
            "pp_p2_double_sign_blocked",
        ));
    }
    if req.max_slippage_bps == 0 || req.max_slippage_bps > HARD_MAX_SLIPPAGE_BPS {
        return Err(Failure::rejected(
            "Requested ppUSDC unwrap slippage exceeds the 3.00% hard ceiling.",
            "pp_p2_slippage_exceeded",
        ));
    }
    if req.x402_amount_micro_usdc == 0 || req.x402_amount_micro_usdc > req.max_turn_cap_micro_usdc {
        return Err(Failure::rejected(
            "Requested x402 USDC payment is zero or exceeds the per-turn spend cap.",
            "pp_p2_spend_cap_exceeded",
        ));
    }
    if !(MIN_X402_TIMEOUT_SECS..=MAX_X402_TIMEOUT_SECS).contains(&req.timeout_seconds) {
        return Err(Failure::rejected(
            "x402 authorization timeout must be within 30..=600 seconds.",
            "pp_p2_invalid_timeout",
        ));
    }

    let parse_addr = |raw: &str, msg: &str| {
        raw.parse::<Address>()
            .map_err(|_| Failure::invalid_request(msg, "pp_p2_address"))
    };
    let main_eoa = parse_addr(&req.main_eoa_address, "Invalid main EOA address.")?;
    let ephemeral = parse_addr(&req.fresh_ephemeral_address, "Invalid fresh ephemeral address.")?;
    let pay_to = parse_addr(&req.pay_to_address, "Invalid x402 payTo address.")?;

    let used_lower: BTreeSet<String> = req
        .used_ephemeral_addresses
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    if ephemeral == main_eoa || used_lower.contains(&format!("{ephemeral:#x}").to_ascii_lowercase()) {
        return Err(Failure::rejected(
            "Phase 2 exit MUST target a fresh, never-reused ephemeral address disjoint from the main EOA.",
            "pp_p2_ephemeral_reuse_or_eoa_collision",
        ));
    }
    if pay_to == Address::ZERO || pay_to == ephemeral || pay_to == main_eoa {
        return Err(Failure::rejected(
            "Invalid x402 payTo settlement destination.",
            "pp_p2_invalid_pay_to",
        ));
    }

    let facilitator_checked = match req.scheme {
        X402PaymentScheme::UptoPermit2 => {
            let fac_str = req.facilitator_address.as_deref().ok_or_else(|| {
                Failure::rejected(
                    "Permit2 upto scheme requires a valid facilitator address.",
                    "pp_p2_missing_facilitator",
                )
            })?;
            let fac = parse_addr(fac_str, "Invalid Permit2 facilitator address.")?;
            if fac == Address::ZERO {
                return Err(Failure::rejected(
                    "Permit2 facilitator cannot be the zero address.",
                    "pp_p2_missing_facilitator",
                ));
            }
            Some(fac.to_checksum(None))
        }
        X402PaymentScheme::ExactEip3009 => None,
    };

    if req.pp_usdc_shares_raw == 0 || req.live_exchange_rate_micro_usdc_per_share == 0 {
        return Err(Failure::invalid_request(
            "ppUSDC share amount and live exchangeRate must be positive.",
            "pp_p2_invalid_amount",
        ));
    }
    let expected_u256 = U256::from(req.pp_usdc_shares_raw)
        .checked_mul(U256::from(req.live_exchange_rate_micro_usdc_per_share))
        .ok_or_else(|| Failure::internal("pp_p2_overflow"))?
        / U256::from(1_000_000_000_000_000_000u128);
    let expected_underlying: u64 = expected_u256.try_into().map_err(|_| {
        Failure::invalid_request("Underlying USDC amount exceeds u64 micro-units.", "pp_p2_overflow")
    })?;
    let min_underlying =
        expected_underlying.saturating_mul(10_000 - u64::from(req.max_slippage_bps)) / 10_000;
    if min_underlying < req.x402_amount_micro_usdc {
        return Err(Failure::rejected(
            "Minimum unwrapped USDC after slippage is insufficient to cover the x402 payment.",
            "pp_p2_insufficient_unwrapped_usdc",
        ));
    }

    let ephemeral_cs = ephemeral.to_checksum(None);
    let pay_to_cs = pay_to.to_checksum(None);
    let canonical_payload = serde_json::json!({
        "domain": "cloak.ppv2.phase2_handoff.v1",
        "opId": req.op_id,
        "chainId": BASE_CHAIN_ID,
        "target": req.target,
        "scheme": req.scheme,
        "ephemeral": ephemeral_cs,
        "ephemeralIndex": req.ephemeral_index,
        "payTo": pay_to_cs,
        "facilitator": facilitator_checked,
        "ppUsdcSharesRaw": req.pp_usdc_shares_raw.to_string(),
        "minUnderlyingOutMicroUsdc": min_underlying,
        "x402AmountMicroUsdc": req.x402_amount_micro_usdc,
        "timeoutSeconds": req.timeout_seconds,
    });
    let plan_sha256 = hex::encode(Sha256::digest(
        serde_json::to_vec(&canonical_payload).map_err(|_| Failure::internal("pp_p2_sha"))?,
    ));

    Ok(Phase2HandoffPlan {
        op_id: req.op_id.clone(),
        chain_id: BASE_CHAIN_ID,
        ceremony_tier: CeremonyTier::Production,
        target: req.target,
        scheme: req.scheme,
        pp_router_address: BASE_PP_ROUTER_ADDRESS.to_owned(),
        pp_router_withdraw_selector: SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING.to_owned(),
        pp_usdc_address: BASE_PP_USDC_ADDRESS.to_owned(),
        usdc_address: BASE_USDC_ADDRESS.to_owned(),
        fresh_ephemeral_address: ephemeral_cs,
        ephemeral_index: req.ephemeral_index,
        pay_to_address: pay_to_cs,
        facilitator_address: facilitator_checked,
        pp_usdc_shares_raw: req.pp_usdc_shares_raw.to_string(),
        expected_underlying_micro_usdc: expected_underlying,
        min_underlying_out_micro_usdc: min_underlying,
        x402_amount_micro_usdc: req.x402_amount_micro_usdc,
        max_turn_cap_micro_usdc: req.max_turn_cap_micro_usdc,
        timeout_seconds: req.timeout_seconds,
        requires_ephemeral_eth: matches!(req.scheme, X402PaymentScheme::UptoPermit2),
        plan_sha256,
        honest_scope_note: "Base Privacy Pools v2 (Groth16 BN254 classical) -> PPRouter.withdrawToUnderlying -> disjoint ephemeral EOA -> x402 Base USDC".to_owned(),
    })
}

// MARK: - Exact Base Mainnet EIP-3009 (`exact`) & Permit2 (`upto`) EIP-712 Signers

fn word_addr(addr: Address) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..32].copy_from_slice(addr.as_slice());
    w
}

fn word_u64(v: u64) -> [u8; 32] {
    U256::from(v).to_be_bytes::<32>()
}

fn hash_words(words: &[[u8; 32]]) -> B256 {
    keccak256(words.as_flattened())
}

fn eip712_digest(domain_sep: B256, struct_hash: B256) -> B256 {
    let mut preimage = [0u8; 66];
    preimage[0] = 0x19;
    preimage[1] = 0x01;
    preimage[2..34].copy_from_slice(domain_sep.as_slice());
    preimage[34..66].copy_from_slice(struct_hash.as_slice());
    keccak256(preimage)
}

fn sign_eip712_65(
    signer: &PrivateKeySigner,
    digest: B256,
    place: &'static str,
) -> Result<(u8, B256, B256, [u8; 65]), Failure> {
    let sig = signer.sign_hash_sync(&digest).map_err(|_| Failure::internal(place))?;
    let v = if sig.v() { 28u8 } else { 27u8 };
    let r = B256::from(sig.r().to_be_bytes::<32>());
    let s = B256::from(sig.s().to_be_bytes::<32>());
    let mut sig65 = [0u8; 65];
    sig65[0..32].copy_from_slice(r.as_slice());
    sig65[32..64].copy_from_slice(s.as_slice());
    sig65[64] = v;
    Ok((v, r, s, sig65))
}

pub fn base_usdc_domain_separator() -> B256 {
    hash_words(&[
        keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)").0,
        keccak256(b"USD Coin").0,
        keccak256(b"2").0,
        word_u64(BASE_CHAIN_ID),
        word_addr(BASE_USDC_ADDRESS.parse().expect("base usdc")),
    ])
}

pub fn base_permit2_domain_separator() -> B256 {
    hash_words(&[
        keccak256(b"EIP712Domain(string name,uint256 chainId,address verifyingContract)").0,
        keccak256(b"Permit2").0,
        word_u64(BASE_CHAIN_ID),
        word_addr(BASE_PERMIT2_ADDRESS.parse().expect("base permit2")),
    ])
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedEip3009Transfer {
    pub from: Address,
    pub to: Address,
    pub value: U256,
    pub valid_after: u64,
    pub valid_before: u64,
    pub nonce: B256,
    pub v: u8,
    pub r: B256,
    pub s: B256,
    pub signature_hex: String,
    pub digest: B256,
    pub transfer_calldata: Vec<u8>,
}

pub fn sign_base_usdc_eip3009(
    ephemeral_signer: &PrivateKeySigner,
    to: Address,
    value_micro_usdc: u64,
    valid_after: u64,
    valid_before: u64,
    nonce: B256,
) -> Result<SignedEip3009Transfer, Failure> {
    if value_micro_usdc == 0 || valid_before <= valid_after {
        return Err(Failure::invalid_request(
            "Invalid EIP-3009 value or validity window.",
            "pp_p2_eip3009",
        ));
    }
    let from = ephemeral_signer.address();
    let value = U256::from(value_micro_usdc);
    let struct_hash = hash_words(&[
        keccak256(b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)").0,
        word_addr(from),
        word_addr(to),
        value.to_be_bytes::<32>(),
        word_u64(valid_after),
        word_u64(valid_before),
        nonce.0,
    ]);
    let digest = eip712_digest(base_usdc_domain_separator(), struct_hash);
    let (v, r, s, sig65) = sign_eip712_65(ephemeral_signer, digest, "pp_p2_eip3009_sign")?;

    let mut transfer_calldata = Vec::with_capacity(4 + 9 * 32);
    transfer_calldata.extend_from_slice(&SELECTOR_USDC_TRANSFER_WITH_AUTH);
    for w in [
        word_addr(from),
        word_addr(to),
        value.to_be_bytes::<32>(),
        word_u64(valid_after),
        word_u64(valid_before),
        nonce.0,
        word_u64(u64::from(v)),
        r.0,
        s.0,
    ] {
        transfer_calldata.extend_from_slice(&w);
    }

    Ok(SignedEip3009Transfer {
        from,
        to,
        value,
        valid_after,
        valid_before,
        nonce,
        v,
        r,
        s,
        signature_hex: format!("0x{}", hex::encode(sig65)),
        digest,
        transfer_calldata,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedPermit2Upto {
    pub from: Address,
    pub token: Address,
    pub amount: U256,
    pub spender: Address,
    pub nonce: U256,
    pub deadline: u64,
    pub to: Address,
    pub facilitator: Address,
    pub valid_after: u64,
    pub digest: B256,
    pub signature_hex: String,
}

#[allow(clippy::too_many_arguments)]
pub fn sign_base_permit2_upto(
    ephemeral_signer: &PrivateKeySigner,
    amount_micro_usdc: u64,
    nonce: U256,
    deadline: u64,
    to: Address,
    facilitator: Address,
    valid_after: u64,
) -> Result<SignedPermit2Upto, Failure> {
    if amount_micro_usdc == 0 || deadline <= valid_after {
        return Err(Failure::invalid_request(
            "Invalid Permit2 upto amount or deadline.",
            "pp_p2_permit2",
        ));
    }
    let from = ephemeral_signer.address();
    let token: Address = BASE_USDC_ADDRESS.parse().expect("base usdc");
    let spender: Address = BASE_SURPLUS_UPTO_PROXY.parse().expect("surplus proxy");
    let amount = U256::from(amount_micro_usdc);

    let tp_hash = hash_words(&[
        keccak256(b"TokenPermissions(address token,uint256 amount)").0,
        word_addr(token),
        amount.to_be_bytes::<32>(),
    ]);
    let witness_hash = hash_words(&[
        keccak256(b"Witness(address to,address facilitator,uint256 validAfter)").0,
        word_addr(to),
        word_addr(facilitator),
        word_u64(valid_after),
    ]);
    let struct_hash = hash_words(&[
        keccak256(b"PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)").0,
        tp_hash.0,
        word_addr(spender),
        nonce.to_be_bytes::<32>(),
        word_u64(deadline),
        witness_hash.0,
    ]);
    let digest = eip712_digest(base_permit2_domain_separator(), struct_hash);
    let (_, _, _, sig65) = sign_eip712_65(ephemeral_signer, digest, "pp_p2_permit2_sign")?;

    Ok(SignedPermit2Upto {
        from,
        token,
        amount,
        spender,
        nonce,
        deadline,
        to,
        facilitator,
        valid_after,
        digest,
        signature_hex: format!("0x{}", hex::encode(sig65)),
    })
}

// MARK: - Stage E PQ-Account-to-Pool Boundary Guard

pub fn validate_stage_e_pq_to_pool_bridge(
    layer1_scheme: SignatureScheme,
    attempts_pq_keystore_derivation: bool,
    claims_pq_pool_privacy: bool,
) -> Result<&'static str, Failure> {
    if attempts_pq_keystore_derivation && !matches!(layer1_scheme, SignatureScheme::Secp256k1Ecdsa)
    {
        return Err(Failure::rejected(
            "Privacy Pools v2 KeystoreManager.fromSignature strictly requires 65-byte ECDSA EIP-712; LeanSPHINCS cannot derive pool keys directly.",
            "stage_e_pq_keystore_forbidden",
        ));
    }
    if claims_pq_pool_privacy {
        return Err(Failure::rejected(
            "Refusing false PQ privacy claim: Privacy Pools v2 Groth16 BN254 proofs and X25519 notes remain classical.",
            "stage_e_false_pq_pool_claim",
        ));
    }
    Ok(PQ_HONEST_SECURITY_LABEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_domain_separators_match_live_mainnet_contracts_byte_for_byte() {
        assert_eq!(format!("{:#x}", base_usdc_domain_separator()), BASE_USDC_DOMAIN_SEPARATOR_HEX);
        assert_eq!(format!("{:#x}", base_permit2_domain_separator()), BASE_PERMIT2_DOMAIN_SEPARATOR_HEX);
    }

    #[test]
    fn phase2_handoff_enforces_unlinkability_slippage_cap_ceremony_and_stage_e_bridge_guards() {
        let base_req = Phase2HandoffPlanRequest {
            op_id: "p2_handoff_1".to_owned(),
            target: Phase2AiTarget::SurplusBaseUsdc,
            scheme: X402PaymentScheme::ExactEip3009,
            main_eoa_address: "0x1111111111111111111111111111111111111111".to_owned(),
            fresh_ephemeral_address: "0x2222222222222222222222222222222222222222".to_owned(),
            ephemeral_index: 0,
            used_ephemeral_addresses: Vec::new(),
            pay_to_address: "0x3333333333333333333333333333333333333333".to_owned(),
            facilitator_address: None,
            pp_usdc_shares_raw: 1_000_000_000_000_000_000,
            live_exchange_rate_micro_usdc_per_share: 1_005_526,
            max_slippage_bps: 100,
            x402_amount_micro_usdc: 250_000,
            max_turn_cap_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD,
            timeout_seconds: 120,
            has_unsettled_x402_guard: false,
            base_production_ceremony_verified: true,
        };
        let plan = build_phase2_handoff_plan(&base_req).unwrap();
        assert_eq!(plan.expected_underlying_micro_usdc, 1_005_526);
        assert_eq!(plan.min_underlying_out_micro_usdc, 995_470);
        assert!(!plan.requires_ephemeral_eth);

        let eoa_req = Phase2HandoffPlanRequest { fresh_ephemeral_address: base_req.main_eoa_address.clone(), ..base_req.clone() };
        assert_eq!(build_phase2_handoff_plan(&eoa_req).unwrap_err().place, "pp_p2_ephemeral_reuse_or_eoa_collision");

        let reuse_req = Phase2HandoffPlanRequest { used_ephemeral_addresses: vec![base_req.fresh_ephemeral_address.clone()], ..base_req.clone() };
        assert_eq!(build_phase2_handoff_plan(&reuse_req).unwrap_err().place, "pp_p2_ephemeral_reuse_or_eoa_collision");

        let double_req = Phase2HandoffPlanRequest { has_unsettled_x402_guard: true, ..base_req.clone() };
        assert_eq!(build_phase2_handoff_plan(&double_req).unwrap_err().place, "pp_p2_double_sign_blocked");

        let cap_req = Phase2HandoffPlanRequest { x402_amount_micro_usdc: 300_000, ..base_req };
        assert_eq!(build_phase2_handoff_plan(&cap_req).unwrap_err().place, "pp_p2_spend_cap_exceeded");

        let pq = SignatureScheme::pinned_lean_sphincs();
        assert_eq!(validate_stage_e_pq_to_pool_bridge(pq, true, false).unwrap_err().place, "stage_e_pq_keystore_forbidden");
        assert_eq!(validate_stage_e_pq_to_pool_bridge(pq, false, true).unwrap_err().place, "stage_e_false_pq_pool_claim");
        assert!(validate_stage_e_pq_to_pool_bridge(pq, false, false).is_ok());
    }
}
