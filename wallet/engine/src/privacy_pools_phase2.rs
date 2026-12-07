//! Privacy Pools v2 Phase 2: Base `ppUSDC` → Disjoint Zero-ETH Ephemeral EOA →
//! Venice / Surplus x402 v2 (`EIP-3009 exact` & `Permit2 upto`) Private AI Handoff,
//! plus Stage E Layer-1-PQ-to-Layer-2-Pool Boundary Guard.
//!
//! Security & privacy invariants enforced fail-closed:
//! 1. **Zero EOA linkage & zero ephemeral reuse:** The destination of Base `PPRouter`
//!    `withdrawToUnderlying` (`0x23b370bb`) MUST be a fresh, never-reused ephemeral HD
//!    address strictly disjoint from the user's main EOA and from every prior deposit
//!    or ephemeral address (`pp_p2_ephemeral_reuse_or_eoa_collision`).
//! 2. **Base `1.1.0` Production ceremony & exact yield-share slippage floor:** Converts
//!    18-decimal `ppUSDC` shares to 6-decimal `USDC` using live `ppUSDC.exchangeRate()`
//!    and rejects slippage ceilings above `300 bps` (`HARD_MAX_SLIPPAGE_BPS`).
//! 3. **Exact Base USDC EIP-3009 (`exact`, 0 ETH gasless) & Permit2 (`upto`) EIP-712 parity:**
//!    Matches live Base Mainnet `USDC` (`0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`)
//!    `DOMAIN_SEPARATOR` (`0x02fa7265...`) and Uniswap `Permit2`
//!    (`0x000000000022D473030F116dDEE9F6B43aC78BA3`) `DOMAIN_SEPARATOR` (`0x3b6f35e4...`)
//!    byte-for-byte, matching `SurplusWallet.swift`.
//! 4. **Per-turn spend cap, timeout window (`30..=600s`), & single-flight x402 lock:**
//!    Refuses authorizations exceeding the configured micro-USDC cap, outside `30..=600s`,
//!    or while an earlier x402 authorization for the ephemeral address is still unsettled.
//! 5. **Honest Stage E PQ-to-Pool separation:** Explicitly rejects passing a `LeanSPHINCS`
//!    signature into Privacy Pools v2 `KeystoreManager.fromSignature` (65-byte ECDSA only)
//!    or claiming post-quantum pool proofs.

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
    protocol::{Code, Failure},
};

/// Frozen Base Mainnet (`chainId = 8453`) contracts verified live on-chain.
pub const BASE_CHAIN_ID: u64 = 8_453;
pub const BASE_USDC_ADDRESS: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub const BASE_PP_USDC_ADDRESS: &str = "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094";
pub const BASE_PP_ROUTER_ADDRESS: &str = "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e";
pub const BASE_PERMIT2_ADDRESS: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
pub const BASE_SURPLUS_UPTO_PROXY: &str = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002";

/// Verified live on-chain EIP-712 `DOMAIN_SEPARATOR()` digests on Base Mainnet (`8453`).
pub const BASE_USDC_DOMAIN_SEPARATOR_HEX: &str =
    "0x02fa7265e7c5d81118673727957699e4d68f74cd74b7db77da710fe8a2c7834f";
pub const BASE_PERMIT2_DOMAIN_SEPARATOR_HEX: &str =
    "0x3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07";

/// Default per-turn x402 micro-USDC spend cap ($0.25, matching `SurplusWallet.swift`).
pub const DEFAULT_MAX_TURN_MICRO_USD: u64 = 250_000;
pub const MIN_X402_TIMEOUT_SECS: u64 = 30;
pub const MAX_X402_TIMEOUT_SECS: u64 = 600;

/// Base USDC `transferWithAuthorization(address,address,uint256,uint256,uint256,bytes32,uint8,bytes32,bytes32)` selector.
pub const SELECTOR_USDC_TRANSFER_WITH_AUTH: [u8; 4] = [0xe3, 0xee, 0x16, 0x0e];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum X402PaymentScheme {
    /// Gasless EIP-3009 `TransferWithAuthorization` (requires 0 ETH on ephemeral EOA).
    ExactEip3009,
    /// Exact-usage Uniswap Permit2 `PermitWitnessTransferFrom` targeting `SurplusUptoPermit2Proxy`.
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
    /// Optional facilitator address (required when `scheme == UptoPermit2`).
    #[serde(default)]
    pub facilitator_address: Option<String>,
    /// 18-decimal `ppUSDC` share amount being withdrawn from Base `PoolVault`.
    pub pp_usdc_shares_raw: u128,
    /// Live `ppUSDC.exchangeRate()` (6-decimal USDC micro-units per `1e18` shares).
    pub live_exchange_rate_micro_usdc_per_share: u128,
    pub max_slippage_bps: u32,
    /// Micro-USDC (6-decimal) requested by the 402 payment challenge.
    pub x402_amount_micro_usdc: u64,
    /// Per-turn user micro-USDC spend cap (must be >= `x402_amount_micro_usdc`).
    pub max_turn_cap_micro_usdc: u64,
    pub timeout_seconds: u64,
    /// Must be `false` (fail-closed single-flight lock while an earlier x402 auth is pending).
    #[serde(default)]
    pub has_unsettled_x402_guard: bool,
    /// Must be `true` (Base `1.1.0` production ceremony verified on-chain).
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

/// Validates every Phase 2 security, unlinkability, slippage, ceremony, and spend-cap
/// invariant fail-closed and computes the canonical `Phase2HandoffPlan`.
pub fn build_phase2_handoff_plan(
    req: &Phase2HandoffPlanRequest,
) -> Result<Phase2HandoffPlan, Failure> {
    if !req.base_production_ceremony_verified {
        return Err(Failure::new(
            Code::Rejected,
            "Base 1.1.0 production Groth16 ceremony codehash must be verified before Phase 2 handoff.",
            "pp_p2_ceremony_unverified",
        ));
    }
    if req.has_unsettled_x402_guard {
        return Err(Failure::new(
            Code::Rejected,
            "An earlier x402 authorization for this ephemeral wallet is still unsettled; reconcile before signing another.",
            "pp_p2_double_sign_blocked",
        ));
    }
    if req.max_slippage_bps == 0 || req.max_slippage_bps > HARD_MAX_SLIPPAGE_BPS {
        return Err(Failure::new(
            Code::Rejected,
            "Requested ppUSDC unwrap slippage exceeds the 3.00% hard ceiling.",
            "pp_p2_slippage_exceeded",
        ));
    }
    if req.x402_amount_micro_usdc == 0 || req.x402_amount_micro_usdc > req.max_turn_cap_micro_usdc {
        return Err(Failure::new(
            Code::Rejected,
            "Requested x402 USDC payment is zero or exceeds the per-turn spend cap.",
            "pp_p2_spend_cap_exceeded",
        ));
    }
    if !(MIN_X402_TIMEOUT_SECS..=MAX_X402_TIMEOUT_SECS).contains(&req.timeout_seconds) {
        return Err(Failure::new(
            Code::Rejected,
            "x402 authorization timeout must be within 30..=600 seconds.",
            "pp_p2_invalid_timeout",
        ));
    }

    let main_eoa: Address = req
        .main_eoa_address
        .parse()
        .map_err(|_| Failure::invalid_request("Invalid main EOA address.", "pp_p2_address"))?;
    let ephemeral: Address = req.fresh_ephemeral_address.parse().map_err(|_| {
        Failure::invalid_request("Invalid fresh ephemeral address.", "pp_p2_address")
    })?;
    let pay_to: Address = req
        .pay_to_address
        .parse()
        .map_err(|_| Failure::invalid_request("Invalid x402 payTo address.", "pp_p2_address"))?;

    let used_lower: BTreeSet<String> = req
        .used_ephemeral_addresses
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let eph_lower = format!("{ephemeral:#x}").to_ascii_lowercase();
    if ephemeral == main_eoa || used_lower.contains(&eph_lower) {
        return Err(Failure::new(
            Code::Rejected,
            "Phase 2 exit MUST target a fresh, never-reused ephemeral address disjoint from the main EOA.",
            "pp_p2_ephemeral_reuse_or_eoa_collision",
        ));
    }
    if pay_to == Address::ZERO || pay_to == ephemeral || pay_to == main_eoa {
        return Err(Failure::new(
            Code::Rejected,
            "Invalid x402 payTo settlement destination.",
            "pp_p2_invalid_pay_to",
        ));
    }

    let facilitator_checked = match req.scheme {
        X402PaymentScheme::UptoPermit2 => {
            let fac_str = req.facilitator_address.as_deref().ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "Permit2 upto scheme requires a valid facilitator address.",
                    "pp_p2_missing_facilitator",
                )
            })?;
            let fac: Address = fac_str.parse().map_err(|_| {
                Failure::invalid_request("Invalid Permit2 facilitator address.", "pp_p2_address")
            })?;
            if fac == Address::ZERO {
                return Err(Failure::new(
                    Code::Rejected,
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
    // expected_underlying_micro_usdc = floor(pp_usdc_shares_raw * exchangeRate / 1e18)
    let numerator = U256::from(req.pp_usdc_shares_raw)
        .checked_mul(U256::from(req.live_exchange_rate_micro_usdc_per_share))
        .ok_or_else(|| Failure::internal("pp_p2_overflow"))?;
    let expected_u256 = numerator / U256::from(1_000_000_000_000_000_000u128);
    let expected_underlying: u64 = expected_u256.try_into().map_err(|_| {
        Failure::invalid_request(
            "Underlying USDC amount exceeds u64 micro-units.",
            "pp_p2_overflow",
        )
    })?;
    let min_underlying =
        expected_underlying.saturating_mul(10_000 - u64::from(req.max_slippage_bps)) / 10_000;
    if min_underlying < req.x402_amount_micro_usdc {
        return Err(Failure::new(
            Code::Rejected,
            "Minimum unwrapped USDC after slippage is insufficient to cover the x402 payment.",
            "pp_p2_insufficient_unwrapped_usdc",
        ));
    }

    let canonical_payload = serde_json::json!({
        "domain": "cloak.ppv2.phase2_handoff.v1",
        "opId": req.op_id,
        "chainId": BASE_CHAIN_ID,
        "target": req.target,
        "scheme": req.scheme,
        "ephemeral": ephemeral.to_checksum(None),
        "ephemeralIndex": req.ephemeral_index,
        "payTo": pay_to.to_checksum(None),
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
        fresh_ephemeral_address: ephemeral.to_checksum(None),
        ephemeral_index: req.ephemeral_index,
        pay_to_address: pay_to.to_checksum(None),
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

/// Computes exact Base Mainnet `USD Coin` (`version = "2"`, `chainId = 8453`)
/// EIP-712 `DOMAIN_SEPARATOR`, verified live against `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`.
pub fn base_usdc_domain_separator() -> B256 {
    let typehash = keccak256(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let name_hash = keccak256(b"USD Coin");
    let version_hash = keccak256(b"2");
    let usdc: Address = BASE_USDC_ADDRESS.parse().expect("base usdc");
    let mut buf = [0u8; 32 * 5];
    buf[0..32].copy_from_slice(typehash.as_slice());
    buf[32..64].copy_from_slice(name_hash.as_slice());
    buf[64..96].copy_from_slice(version_hash.as_slice());
    buf[96..128].copy_from_slice(&U256::from(BASE_CHAIN_ID).to_be_bytes::<32>());
    buf[140..160].copy_from_slice(usdc.as_slice());
    keccak256(buf)
}

/// Computes exact Base Mainnet Uniswap `Permit2` (`chainId = 8453`, no `version`)
/// EIP-712 `DOMAIN_SEPARATOR`, verified live against `0x000000000022D473030F116dDEE9F6B43aC78BA3`.
pub fn base_permit2_domain_separator() -> B256 {
    let typehash =
        keccak256(b"EIP712Domain(string name,uint256 chainId,address verifyingContract)");
    let name_hash = keccak256(b"Permit2");
    let permit2: Address = BASE_PERMIT2_ADDRESS.parse().expect("base permit2");
    let mut buf = [0u8; 32 * 4];
    buf[0..32].copy_from_slice(typehash.as_slice());
    buf[32..64].copy_from_slice(name_hash.as_slice());
    buf[64..96].copy_from_slice(&U256::from(BASE_CHAIN_ID).to_be_bytes::<32>());
    buf[108..128].copy_from_slice(permit2.as_slice());
    keccak256(buf)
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
    /// Ready-to-execute Base `USDC.transferWithAuthorization(...)` ABI calldata!
    pub transfer_calldata: Vec<u8>,
}

/// Signs an exact gasless Base `USDC` EIP-3009 `TransferWithAuthorization` with the
/// fresh zero-ETH ephemeral EOA and encodes exact `transferWithAuthorization` calldata.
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

    let typehash = keccak256(
        b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)",
    );
    let mut struct_buf = [0u8; 32 * 7];
    struct_buf[0..32].copy_from_slice(typehash.as_slice());
    struct_buf[44..64].copy_from_slice(from.as_slice());
    struct_buf[76..96].copy_from_slice(to.as_slice());
    struct_buf[96..128].copy_from_slice(&value.to_be_bytes::<32>());
    struct_buf[128..160].copy_from_slice(&U256::from(valid_after).to_be_bytes::<32>());
    struct_buf[160..192].copy_from_slice(&U256::from(valid_before).to_be_bytes::<32>());
    struct_buf[192..224].copy_from_slice(nonce.as_slice());
    let struct_hash = keccak256(struct_buf);

    let domain_sep = base_usdc_domain_separator();
    let mut preimage = [0u8; 2 + 32 + 32];
    preimage[0] = 0x19;
    preimage[1] = 0x01;
    preimage[2..34].copy_from_slice(domain_sep.as_slice());
    preimage[34..66].copy_from_slice(struct_hash.as_slice());
    let digest = keccak256(preimage);

    let sig = ephemeral_signer
        .sign_hash_sync(&digest)
        .map_err(|_| Failure::internal("pp_p2_eip3009_sign"))?;
    let v = if sig.v() { 28u8 } else { 27u8 };
    let r = B256::from(sig.r().to_be_bytes::<32>());
    let s = B256::from(sig.s().to_be_bytes::<32>());
    let mut sig65 = [0u8; 65];
    sig65[0..32].copy_from_slice(r.as_slice());
    sig65[32..64].copy_from_slice(s.as_slice());
    sig65[64] = v;

    // Encode `transferWithAuthorization(address,address,uint256,uint256,uint256,bytes32,uint8,bytes32,bytes32)`.
    let mut calldata = Vec::with_capacity(4 + 9 * 32);
    calldata.extend_from_slice(&SELECTOR_USDC_TRANSFER_WITH_AUTH);
    let mut push_addr = |a: Address| {
        calldata.extend_from_slice(&[0u8; 12]);
        calldata.extend_from_slice(a.as_slice());
    };
    push_addr(from);
    push_addr(to);
    calldata.extend_from_slice(&value.to_be_bytes::<32>());
    calldata.extend_from_slice(&U256::from(valid_after).to_be_bytes::<32>());
    calldata.extend_from_slice(&U256::from(valid_before).to_be_bytes::<32>());
    calldata.extend_from_slice(nonce.as_slice());
    calldata.extend_from_slice(&U256::from(v).to_be_bytes::<32>());
    calldata.extend_from_slice(r.as_slice());
    calldata.extend_from_slice(s.as_slice());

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
        transfer_calldata: calldata,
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

/// Signs an exact Uniswap Permit2 `PermitWitnessTransferFrom` (`upto`) authorization on
/// Base Mainnet (`8453`) matching `SurplusWallet.swift::permit2Authorization` byte-for-byte.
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

    let token_perm_typehash = keccak256(b"TokenPermissions(address token,uint256 amount)");
    let mut tp_buf = [0u8; 96];
    tp_buf[0..32].copy_from_slice(token_perm_typehash.as_slice());
    tp_buf[44..64].copy_from_slice(token.as_slice());
    tp_buf[64..96].copy_from_slice(&amount.to_be_bytes::<32>());
    let tp_hash = keccak256(tp_buf);

    let witness_typehash = keccak256(b"Witness(address to,address facilitator,uint256 validAfter)");
    let mut wit_buf = [0u8; 128];
    wit_buf[0..32].copy_from_slice(witness_typehash.as_slice());
    wit_buf[44..64].copy_from_slice(to.as_slice());
    wit_buf[76..96].copy_from_slice(facilitator.as_slice());
    wit_buf[96..128].copy_from_slice(&U256::from(valid_after).to_be_bytes::<32>());
    let witness_hash = keccak256(wit_buf);

    let main_typehash = keccak256(
        b"PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)",
    );
    let mut main_buf = [0u8; 32 * 6];
    main_buf[0..32].copy_from_slice(main_typehash.as_slice());
    main_buf[32..64].copy_from_slice(tp_hash.as_slice());
    main_buf[76..96].copy_from_slice(spender.as_slice());
    main_buf[96..128].copy_from_slice(&nonce.to_be_bytes::<32>());
    main_buf[128..160].copy_from_slice(&U256::from(deadline).to_be_bytes::<32>());
    main_buf[160..192].copy_from_slice(witness_hash.as_slice());
    let struct_hash = keccak256(main_buf);

    let domain_sep = base_permit2_domain_separator();
    let mut preimage = [0u8; 66];
    preimage[0] = 0x19;
    preimage[1] = 0x01;
    preimage[2..34].copy_from_slice(domain_sep.as_slice());
    preimage[34..66].copy_from_slice(struct_hash.as_slice());
    let digest = keccak256(preimage);

    let sig = ephemeral_signer
        .sign_hash_sync(&digest)
        .map_err(|_| Failure::internal("pp_p2_permit2_sign"))?;
    let v = if sig.v() { 28u8 } else { 27u8 };
    let mut sig65 = [0u8; 65];
    sig65[0..32].copy_from_slice(&sig.r().to_be_bytes::<32>());
    sig65[32..64].copy_from_slice(&sig.s().to_be_bytes::<32>());
    sig65[64] = v;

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

/// Evaluates whether a Layer 1 PQ `LeanSPHINCS` account may interact with Layer 2
/// Privacy Pools v2:
/// - **NEVER** allows feeding a `LeanSPHINCS` signature into Privacy Pools v2
///   `KeystoreManager.fromSignature` (65-byte ECDSA EIP-712 only).
/// - **NEVER** allows claiming post-quantum pool proofs.
/// - Permits only an explicit, honestly disclosed funding/bridge boundary where Layer 1
///   and Layer 2 security assumptions remain strictly separated.
pub fn validate_stage_e_pq_to_pool_bridge(
    layer1_scheme: SignatureScheme,
    attempts_pq_keystore_derivation: bool,
    claims_pq_pool_privacy: bool,
) -> Result<&'static str, Failure> {
    if attempts_pq_keystore_derivation && !matches!(layer1_scheme, SignatureScheme::Secp256k1Ecdsa)
    {
        return Err(Failure::new(
            Code::Rejected,
            "Privacy Pools v2 KeystoreManager.fromSignature strictly requires 65-byte ECDSA EIP-712; LeanSPHINCS cannot derive pool keys directly.",
            "stage_e_pq_keystore_forbidden",
        ));
    }
    if claims_pq_pool_privacy {
        return Err(Failure::new(
            Code::Rejected,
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
        assert_eq!(
            format!("{:#x}", base_usdc_domain_separator()),
            BASE_USDC_DOMAIN_SEPARATOR_HEX
        );
        assert_eq!(
            format!("{:#x}", base_permit2_domain_separator()),
            BASE_PERMIT2_DOMAIN_SEPARATOR_HEX
        );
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
            pp_usdc_shares_raw: 1_000_000_000_000_000_000, // 1.0 ppUSDC
            live_exchange_rate_micro_usdc_per_share: 1_005_526, // live Base exchangeRate
            max_slippage_bps: 100,                         // 1%
            x402_amount_micro_usdc: 250_000,               // $0.25
            max_turn_cap_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD,
            timeout_seconds: 120,
            has_unsettled_x402_guard: false,
            base_production_ceremony_verified: true,
        };
        let plan = build_phase2_handoff_plan(&base_req).unwrap();
        assert_eq!(plan.expected_underlying_micro_usdc, 1_005_526);
        assert_eq!(plan.min_underlying_out_micro_usdc, 995_470);
        assert!(!plan.requires_ephemeral_eth);

        // Main EOA collision must fail closed.
        let mut eoa_req = base_req.clone();
        eoa_req.fresh_ephemeral_address = eoa_req.main_eoa_address.clone();
        assert_eq!(
            build_phase2_handoff_plan(&eoa_req).unwrap_err().place,
            "pp_p2_ephemeral_reuse_or_eoa_collision"
        );

        // Reused ephemeral must fail closed.
        let mut reuse_req = base_req.clone();
        reuse_req.used_ephemeral_addresses = vec![reuse_req.fresh_ephemeral_address.clone()];
        assert_eq!(
            build_phase2_handoff_plan(&reuse_req).unwrap_err().place,
            "pp_p2_ephemeral_reuse_or_eoa_collision"
        );

        // Unsettled x402 single-flight guard must fail closed.
        let mut double_req = base_req.clone();
        double_req.has_unsettled_x402_guard = true;
        assert_eq!(
            build_phase2_handoff_plan(&double_req).unwrap_err().place,
            "pp_p2_double_sign_blocked"
        );

        // Spend cap overflow must fail closed.
        let mut cap_req = base_req.clone();
        cap_req.x402_amount_micro_usdc = 300_000;
        assert_eq!(
            build_phase2_handoff_plan(&cap_req).unwrap_err().place,
            "pp_p2_spend_cap_exceeded"
        );

        // Stage E PQ-to-Pool boundary guards.
        assert_eq!(
            validate_stage_e_pq_to_pool_bridge(SignatureScheme::pinned_lean_sphincs(), true, false)
                .unwrap_err()
                .place,
            "stage_e_pq_keystore_forbidden"
        );
        assert_eq!(
            validate_stage_e_pq_to_pool_bridge(SignatureScheme::pinned_lean_sphincs(), false, true)
                .unwrap_err()
                .place,
            "stage_e_false_pq_pool_claim"
        );
        assert!(
            validate_stage_e_pq_to_pool_bridge(
                SignatureScheme::pinned_lean_sphincs(),
                false,
                false
            )
            .is_ok()
        );
    }
}
