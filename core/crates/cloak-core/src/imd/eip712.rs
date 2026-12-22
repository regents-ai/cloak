//! Ethereum Mainnet (`eip155:1`) exact Permit2 + distinct EIP-712 `QuoteApproval`
//! signing, full-width 256-bit unsigned atomic token arithmetic, bounded Permit2
//! ERC-20 `approve()` calldata, EOA/EIP-7702 payer validation, strict duplicate-key
//! `402` challenge parsing, and Ambire-style `ReviewedPayloadHash` binding for
//! Cloak Work → IMD (PR 4 paid-requester core).

use std::fmt;

use base64::Engine as _;
use k256::ecdsa::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::credentials::{
    WalletSigningKey, derive_eip55_address, keccak_words, keccak256, to_eip55_checksum,
};
use crate::integration_kit::{encode_erc20_approve, encode_hex_0x, u64_to_word};
use crate::jcs::{canonical_jcs_bytes, parse_strict_json_no_dups};
use crate::surplus::{decimal_uint256_from_bytes, parse_decimal_uint256_be};

pub const IMD_MAINNET_CHAIN_ID: u64 = 1;
pub const IMD_MAINNET_NETWORK: &str = "eip155:1";
pub const IMD_MAINNET_TOKEN: &str = "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7";
pub const IMD_CANONICAL_PAY_TO: &str = "0x4e0fA57bDe726079356537e2f34D671e9F41adbc";
pub const IMD_MAINNET_TOKEN_DECIMALS: u8 = 18;
pub const IMD_MAINNET_TOKEN_SYMBOL: &str = "IMD";
pub const IMD_PERMIT2_CONTRACT: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
pub const IMD_EXACT_PERMIT2_PROXY: &str = "0x402085c248EeA27D92E8b30b2C58ed07f9E20001";
pub const IMD_QUOTE_APPROVAL_NAME: &str = "IdentityMD Paid Action";
pub const IMD_QUOTE_APPROVAL_VERSION: &str = "1";
pub const IMD_EIP7702_DELEGATION_PREFIX: [u8; 3] = [0xef, 0x01, 0x00];

const PERMIT2_DOMAIN_TYPE: &[u8] = b"EIP712Domain(string name,uint256 chainId,address verifyingContract)";
const EXACT_PERMIT2_WITNESS_TYPE: &[u8] = concat!(
    "PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,",
    "uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)",
    "Witness(address to,uint256 validAfter)",
).as_bytes();
const TOKEN_PERMISSIONS_TYPE: &[u8] = b"TokenPermissions(address token,uint256 amount)";
const EXACT_WITNESS_TYPE: &[u8] = b"Witness(address to,uint256 validAfter)";
const QUOTE_APPROVAL_DOMAIN_TYPE: &[u8] = b"EIP712Domain(string name,string version,uint256 chainId)";
const QUOTE_APPROVAL_TYPE: &[u8] = concat!(
    "QuoteApproval(string resource,bytes32 requesterScopeHash,string quoteId,",
    "bytes32 quoteHash,bytes32 paymentHash,string action,address asset,",
    "uint256 amount,address payTo,uint256 expiresAt)",
).as_bytes();

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ImdPaymentError {
    #[error("invalid uint256 decimal: {0}")]
    InvalidUint256(String),
    #[error("uint256 addition overflow")]
    Uint256Overflow,
    #[error("invalid EVM address: {0}")]
    InvalidAddress(String),
    #[error("invalid hex ({label}): {detail}")]
    InvalidHex { label: &'static str, detail: String },
    #[error("unlimited or >= 2^255 ERC-20 Permit2 approval is forbidden")]
    UnlimitedApprovalForbidden,
    #[error("IMD paid checkout requires an EOA or EIP-7702 account; contract wallets are unsupported")]
    UnsupportedContractPayer,
    #[error("invalid IMD 402 payment challenge: {0}")]
    InvalidChallenge(String),
    #[error("payment approval binding mismatch; re-review before signing")]
    ReviewMutationDetected,
    #[error("IMD signing error: {0}")]
    Signing(String),
}

/// Full-width unsigned atomic token amount serialized as decimal strings (never `f64` or `micro_usd`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtomicTokenAmount {
    pub atomic_decimal: String,
    pub chain_id: u64,
    pub token_address: String,
    pub decimals: u8,
    pub symbol: String,
}

impl AtomicTokenAmount {
    pub fn new(
        atomic_decimal: impl Into<String>,
        chain_id: u64,
        token_address: impl Into<String>,
        decimals: u8,
        symbol: impl Into<String>,
    ) -> Result<Self, ImdPaymentError> {
        let dec = canonicalize_u256_decimal(&atomic_decimal.into())?;
        let token = checksum_addr(&token_address.into())?;
        let sym = symbol.into().trim().to_string();
        if chain_id == 0 || sym.is_empty() || decimals > 36 {
            return Err(ImdPaymentError::InvalidUint256("invalid chain, symbol, or decimals".into()));
        }
        Ok(Self { atomic_decimal: dec, chain_id, token_address: token, decimals, symbol: sym })
    }

    pub fn format_display(&self) -> Result<String, ImdPaymentError> {
        format_atomic_units(&self.atomic_decimal, self.decimals, &self.symbol)
    }
}

pub(crate) fn checksum_addr(raw: &str) -> Result<String, ImdPaymentError> { Ok(to_eip55_checksum(&parse_nonzero_address(raw)?)) }
pub fn parse_u256_be(decimal: &str) -> Result<[u8; 32], ImdPaymentError> {
    parse_decimal_uint256_be(decimal).map_err(|e| ImdPaymentError::InvalidUint256(e.to_string()))
}
pub fn u256_to_decimal(word: &[u8; 32]) -> String { decimal_uint256_from_bytes(word) }
pub fn canonicalize_u256_decimal(decimal: &str) -> Result<String, ImdPaymentError> { Ok(u256_to_decimal(&parse_u256_be(decimal)?)) }
pub fn u256_is_zero(word: &[u8; 32]) -> bool { word.iter().all(|&b| b == 0) }
/// Rejects any approval `>= 2^255` (matching Wallet Phase 2 `clear_sign::UNLIMITED_FLOOR`).
pub fn u256_is_unlimited_approval(word: &[u8; 32]) -> bool { (word[0] & 0x80) != 0 }

pub fn u256_checked_add(a: [u8; 32], b: [u8; 32]) -> Option<[u8; 32]> {
    let (mut out, mut carry) = ([0u8; 32], 0u16);
    for i in (0..32).rev() {
        let sum = u16::from(a[i]) + u16::from(b[i]) + carry;
        out[i] = (sum & 0xff) as u8;
        carry = sum >> 8;
    }
    (carry == 0).then_some(out)
}

/// Formats an arbitrary 256-bit atomic decimal string into human token units without `f64`.
pub fn format_atomic_units(atomic_decimal: &str, decimals: u8, symbol: &str) -> Result<String, ImdPaymentError> {
    let canon = canonicalize_u256_decimal(atomic_decimal)?;
    let d = usize::from(decimals);
    let rendered = if d == 0 {
        canon
    } else if canon.len() <= d {
        let frac = format!("{}{canon}", "0".repeat(d - canon.len()));
        let trimmed = frac.trim_end_matches('0');
        if trimmed.is_empty() { "0".into() } else { format!("0.{trimmed}") }
    } else {
        let (whole, frac) = canon.split_at(canon.len() - d);
        let trimmed = frac.trim_end_matches('0');
        if trimmed.is_empty() { whole.into() } else { format!("{whole}.{trimmed}") }
    };
    Ok(format!("{rendered} {symbol}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PayerAccountKind {
    Eoa,
    Eip7702Delegated,
}

/// Verifies `eth_getCode` hex output is an EOA (`0x`) or EIP-7702 delegated account (`0xef0100` + 20B).
pub fn validate_payer_code_hex(code_hex: &str) -> Result<PayerAccountKind, ImdPaymentError> {
    let t = code_hex.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("0x") { return Ok(PayerAccountKind::Eoa); }
    let body = strip_0x_opt(t).ok_or(ImdPaymentError::UnsupportedContractPayer)?;
    if !body.len().is_multiple_of(2) { return Err(ImdPaymentError::UnsupportedContractPayer); }
    let bytes = hex::decode(body).map_err(|_| ImdPaymentError::UnsupportedContractPayer)?;
    if bytes.is_empty() {
        Ok(PayerAccountKind::Eoa)
    } else if bytes.len() == 23 && bytes[..3] == IMD_EIP7702_DELEGATION_PREFIX {
        Ok(PayerAccountKind::Eip7702Delegated)
    } else {
        Err(ImdPaymentError::UnsupportedContractPayer)
    }
}

/// Encodes ERC-20 `approve(IMD_PERMIT2_CONTRACT, cap)` calldata, refusing any cap `>= 2^255`.
pub fn encode_bounded_permit2_approve_calldata(cap_atomic_decimal: &str) -> Result<Vec<u8>, ImdPaymentError> {
    let cap_word = parse_u256_be(cap_atomic_decimal)?;
    if u256_is_unlimited_approval(&cap_word) { return Err(ImdPaymentError::UnlimitedApprovalForbidden); }
    encode_erc20_approve(IMD_PERMIT2_CONTRACT, &cap_word).map_err(ImdPaymentError::Signing)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdExact402Challenge {
    pub chain_id: u64,
    pub network: String,
    pub asset: String,
    pub amount_atomic: String,
    pub pay_to: String,
    pub max_timeout_seconds: u64,
    pub resource_url: Option<String>,
    pub resource_json: Option<Value>,
    pub accepted_json: Value,
}

/// Strictly parses an IMD HTTP `402` challenge using duplicate-key-rejecting JCS parsing.
pub fn parse_exact_402_challenge(raw_json_bytes: &[u8]) -> Result<ImdExact402Challenge, ImdPaymentError> {
    let bad = |msg: &str| ImdPaymentError::InvalidChallenge(msg.into());
    let root = parse_strict_json_no_dups(raw_json_bytes).map_err(|e| ImdPaymentError::InvalidChallenge(e.to_string()))?;
    let obj = root.as_object().ok_or_else(|| bad("challenge must be a JSON object"))?;
    if obj.get("x402Version").and_then(Value::as_u64) != Some(2) { return Err(bad("x402Version must be 2")); }
    reject_non_empty_extensions(obj.get("extensions"))?;
    let first = obj.get("accepts").and_then(Value::as_array).and_then(|a| a.first()).ok_or_else(|| bad("missing accepts[0]"))?;
    let fobj = first.as_object().ok_or_else(|| bad("accepts[0] must be an object"))?;
    reject_non_empty_extensions(fobj.get("extensions"))?;
    let req_str = |k: &str| {
        fobj.get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| ImdPaymentError::InvalidChallenge(format!("missing accepts[0].{k}")))
    };
    if req_str("scheme")? != "exact" { return Err(bad("accepts[0].scheme must be 'exact'")); }
    let (chain_id, asset, pay_to, amount_word) = (
        parse_eip155_chain_id(req_str("network")?)?, checksum_addr(req_str("asset")?)?,
        checksum_addr(req_str("payTo")?)?, parse_u256_be(req_str("amount")?)?,
    );
    if u256_is_zero(&amount_word) { return Err(bad("accepts[0].amount must be > 0")); }
    let max_timeout_seconds = fobj.get("maxTimeoutSeconds").and_then(Value::as_u64).filter(|&s| s > 0)
        .ok_or_else(|| bad("accepts[0].maxTimeoutSeconds must be > 0"))?;
    let (resource_json, resource_url) = match obj.get("resource").filter(|v| !v.is_null()) {
        None => (None, None),
        Some(res) => {
            let url = res.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                .ok_or_else(|| bad("resource.url must be non-empty"))?;
            (Some(res.clone()), Some(url.to_string()))
        }
    };
    Ok(ImdExact402Challenge {
        chain_id, network: format!("eip155:{chain_id}"), asset, amount_atomic: u256_to_decimal(&amount_word),
        pay_to, max_timeout_seconds, resource_url, resource_json, accepted_json: first.clone(),
    })
}

/// Canonical review binding covering every field whose mutation invalidates prior approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewedPaymentInput {
    pub normalized_input_hash: String,
    pub payer: String,
    pub quote_id: String,
    pub quote_hash: String,
    pub action: String,
    pub chain_id: u64,
    pub token_address: String,
    pub amount_atomic: String,
    pub pay_to: String,
    pub expires_at: u64,
}

impl ReviewedPaymentInput {
    pub fn reviewed_payload_hash_hex(&self) -> Result<String, ImdPaymentError> {
        if self.chain_id == 0 || self.quote_id.trim().is_empty() || self.action.trim().is_empty() {
            return Err(ImdPaymentError::Signing("missing quote review binding field".into()));
        }
        let canonical_obj = json!({
            "v": 1,
            "normalizedInputHash": encode_hex_0x(&decode_hex_fixed::<32>(&self.normalized_input_hash, true, "input")?),
            "payer": checksum_addr(&self.payer)?,
            "quoteId": self.quote_id.trim(),
            "quoteHash": encode_hex_0x(&decode_hex_fixed::<32>(&self.quote_hash, true, "quoteHash")?),
            "action": self.action.trim(),
            "chainId": self.chain_id,
            "tokenAddress": checksum_addr(&self.token_address)?,
            "amountAtomic": canonicalize_u256_decimal(&self.amount_atomic)?,
            "payTo": checksum_addr(&self.pay_to)?,
            "expiresAt": self.expires_at,
        });
        let bytes = canonical_jcs_bytes(&canonical_obj)
            .map_err(|e| ImdPaymentError::Signing(format!("canonical review hash: {e}")))?;
        Ok(encode_hex_0x(&keccak256(&bytes)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdExactPermit2Transfer {
    pub chain_id: u64,
    pub from: String,
    pub token: String,
    pub amount_atomic: String,
    pub spender: String,
    pub nonce_decimal: String,
    pub deadline: u64,
    pub to: String,
    pub valid_after: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdQuoteApproval {
    pub chain_id: u64,
    pub resource: String,
    pub requester_scope_hash: String,
    pub quote_id: String,
    pub quote_hash: String,
    pub payment_hash: String,
    pub action: String,
    pub asset: String,
    pub amount_atomic: String,
    pub pay_to: String,
    pub expires_at: u64,
}

pub fn permit2_domain_separator(chain_id: u64) -> Result<[u8; 32], ImdPaymentError> {
    if chain_id == 0 { return Err(ImdPaymentError::Signing("chain_id must be > 0".into())); }
    Ok(keccak_words(&[
        keccak256(PERMIT2_DOMAIN_TYPE), keccak256(b"Permit2"), u64_to_word(chain_id),
        encode_address_word(parse_nonzero_address(IMD_PERMIT2_CONTRACT)?),
    ]))
}

pub fn exact_permit2_signing_digest(t: &ImdExactPermit2Transfer) -> Result<[u8; 32], ImdPaymentError> {
    let spender = parse_nonzero_address(&t.spender)?;
    if spender != parse_nonzero_address(IMD_EXACT_PERMIT2_PROXY)? {
        return Err(ImdPaymentError::Signing("spender must be x402ExactPermit2Proxy".into()));
    }
    let _from = parse_nonzero_address(&t.from)?;
    let (token, to, amount) = (parse_nonzero_address(&t.token)?, parse_nonzero_address(&t.to)?, parse_u256_be(&t.amount_atomic)?);
    if u256_is_zero(&amount) || t.deadline <= t.valid_after {
        return Err(ImdPaymentError::Signing("amount must be > 0 and deadline > validAfter".into()));
    }
    let token_perm = keccak_words(&[keccak256(TOKEN_PERMISSIONS_TYPE), encode_address_word(token), amount]);
    let witness = keccak_words(&[keccak256(EXACT_WITNESS_TYPE), encode_address_word(to), u64_to_word(t.valid_after)]);
    let struct_hash = keccak_words(&[
        keccak256(EXACT_PERMIT2_WITNESS_TYPE), token_perm, encode_address_word(spender),
        parse_u256_be(&t.nonce_decimal)?, u64_to_word(t.deadline), witness,
    ]);
    Ok(eip712_digest(&permit2_domain_separator(t.chain_id)?, &struct_hash))
}

/// EIP-712 domain separator for `IdentityMD Paid Action` v1 (explicitly omits `verifyingContract`).
pub fn quote_approval_domain_separator(chain_id: u64) -> Result<[u8; 32], ImdPaymentError> {
    if chain_id == 0 { return Err(ImdPaymentError::Signing("chain_id must be > 0".into())); }
    Ok(keccak_words(&[
        keccak256(QUOTE_APPROVAL_DOMAIN_TYPE), keccak256(IMD_QUOTE_APPROVAL_NAME.as_bytes()),
        keccak256(IMD_QUOTE_APPROVAL_VERSION.as_bytes()), u64_to_word(chain_id),
    ]))
}

pub fn quote_approval_signing_digest(q: &ImdQuoteApproval) -> Result<[u8; 32], ImdPaymentError> {
    if q.resource.trim().is_empty() || q.quote_id.trim().is_empty() || q.action.trim().is_empty() {
        return Err(ImdPaymentError::Signing("resource, quoteId, and action are required".into()));
    }
    let asset = parse_nonzero_address(&q.asset)?;
    let pay_to = parse_nonzero_address(&q.pay_to)?;
    let amount = parse_u256_be(&q.amount_atomic)?;
    if u256_is_zero(&amount) || q.expires_at == 0 {
        return Err(ImdPaymentError::Signing("amount and expiresAt must be > 0".into()));
    }
    let struct_hash = keccak_words(&[
        keccak256(QUOTE_APPROVAL_TYPE), keccak256(q.resource.as_bytes()),
        decode_hex_fixed::<32>(&q.requester_scope_hash, true, "requesterScopeHash")?,
        keccak256(q.quote_id.as_bytes()),
        decode_hex_fixed::<32>(&q.quote_hash, true, "quoteHash")?,
        decode_hex_fixed::<32>(&q.payment_hash, true, "paymentHash")?,
        keccak256(q.action.as_bytes()), encode_address_word(asset), amount,
        encode_address_word(pay_to), u64_to_word(q.expires_at),
    ]);
    Ok(eip712_digest(&quote_approval_domain_separator(q.chain_id)?, &struct_hash))
}

/// Builds the exact `PAYMENT-SIGNATURE` JSON object (strictly omitting `extensions`).
pub fn build_exact_payment_payload(
    transfer: &ImdExactPermit2Transfer,
    permit2_signature_hex: &str,
    challenge: &ImdExact402Challenge,
) -> Result<Value, ImdPaymentError> {
    let (from, token, spender, to) = (
        checksum_addr(&transfer.from)?, checksum_addr(&transfer.token)?,
        checksum_addr(&transfer.spender)?, checksum_addr(&transfer.to)?,
    );
    let (amount, nonce) = (canonicalize_u256_decimal(&transfer.amount_atomic)?, canonicalize_u256_decimal(&transfer.nonce_decimal)?);
    if transfer.chain_id != challenge.chain_id || !token.eq_ignore_ascii_case(&challenge.asset)
        || !to.eq_ignore_ascii_case(&challenge.pay_to) || amount != challenge.amount_atomic
    {
        return Err(ImdPaymentError::InvalidChallenge("transfer does not match 402 challenge".into()));
    }
    let mut root = Map::from_iter([("x402Version".into(), json!(2))]);
    if let Some(res) = &challenge.resource_json { root.insert("resource".into(), res.clone()); }
    root.insert("accepted".into(), challenge.accepted_json.clone());
    root.insert("payload".into(), json!({
        "signature": permit2_signature_hex,
        "permit2Authorization": {
            "from": from, "permitted": { "token": token, "amount": amount }, "spender": spender,
            "nonce": nonce, "deadline": transfer.deadline.to_string(),
            "witness": { "to": to, "validAfter": transfer.valid_after.to_string() },
        }
    }));
    Ok(Value::Object(root))
}

/// Computes `QuoteApproval.paymentHash = "0x" + hex(SHA-256(JCS(payment_object)))`.
pub fn canonical_payment_hash_sha256(payment_obj: &Value) -> Result<String, ImdPaymentError> {
    let canon = canonical_jcs_bytes(payment_obj)
        .map_err(|e| ImdPaymentError::Signing(format!("canonical payment JSON: {e}")))?;
    Ok(encode_hex_0x(&Sha256::digest(&canon)))
}

pub struct ImdPaidSubmissionRequest<'a> {
    pub review: &'a ReviewedPaymentInput,
    pub expected_review_hash: &'a str,
    pub challenge: &'a ImdExact402Challenge,
    pub resource: &'a str,
    pub requester_scope_hash: &'a str,
    pub nonce_decimal: &'a str,
    pub valid_after: u64,
    pub deadline: u64,
}

/// Result of dual-signing an IMD paid submission; redacts signatures in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedImdSubmission {
    pub payer_address: String,
    pub payment_signature_header: String,
    pub quote_signature_hex: String,
    pub payment_hash_hex: String,
    pub permit2_digest_hex: String,
    pub quote_approval_digest_hex: String,
    pub permit2_deadline: u64,
}

impl fmt::Debug for SignedImdSubmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedImdSubmission")
            .field("payer_address", &self.payer_address).field("payment_hash_hex", &self.payment_hash_hex)
            .field("permit2_digest_hex", &self.permit2_digest_hex)
            .field("quote_approval_digest_hex", &self.quote_approval_digest_hex)
            .field("permit2_deadline", &self.permit2_deadline)
            .field("payment_signature_header", &"[REDACTED]").field("quote_signature_hex", &"[REDACTED]")
            .finish()
    }
}

/// Verifies post-review binding, deadline bounds, and challenge match, then signs both Permit2
/// (`x402ExactPermit2Proxy`, 2-field Witness) and 10-field `QuoteApproval` with the same EOA key.
pub fn sign_imd_paid_submission(
    wallet_key: &WalletSigningKey,
    req: &ImdPaidSubmissionRequest<'_>,
) -> Result<SignedImdSubmission, ImdPaymentError> {
    if !req.review.reviewed_payload_hash_hex()?.eq_ignore_ascii_case(req.expected_review_hash.trim()) {
        return Err(ImdPaymentError::ReviewMutationDetected);
    }
    if req.deadline >= req.review.expires_at {
        return Err(ImdPaymentError::Signing("Permit2 deadline must be < quote expiresAt".into()));
    }
    if req.challenge.resource_url.as_deref().is_some_and(|u| u != req.resource) {
        return Err(ImdPaymentError::InvalidChallenge("resource.url mismatch".into()));
    }
    let key_bytes = Zeroizing::new(decode_hex_fixed::<32>(wallet_key, false, "wallet private key")?);
    let sk = SigningKey::from_bytes((&*key_bytes).into())
        .map_err(|e| ImdPaymentError::Signing(format!("invalid secp256k1 key: {e}")))?;
    let payer = derive_eip55_address(&sk);
    if !payer.eq_ignore_ascii_case(&req.review.payer) {
        return Err(ImdPaymentError::Signing("signing key does not match reviewed payer".into()));
    }
    let transfer = ImdExactPermit2Transfer {
        chain_id: req.review.chain_id, from: payer.clone(), token: req.review.token_address.clone(),
        amount_atomic: req.review.amount_atomic.clone(), spender: IMD_EXACT_PERMIT2_PROXY.into(),
        nonce_decimal: req.nonce_decimal.into(), deadline: req.deadline, to: req.review.pay_to.clone(), valid_after: req.valid_after,
    };
    let permit2_digest = exact_permit2_signing_digest(&transfer)?;
    let permit2_sig = sign_digest(&sk, &permit2_digest)?;
    let payment_obj = build_exact_payment_payload(&transfer, &permit2_sig, req.challenge)?;
    let payment_canon = canonical_jcs_bytes(&payment_obj)
        .map_err(|e| ImdPaymentError::Signing(format!("canonical payment payload: {e}")))?;
    let payment_hash_hex = encode_hex_0x(&Sha256::digest(&payment_canon));
    let approval_digest = quote_approval_signing_digest(&ImdQuoteApproval {
        chain_id: req.review.chain_id, resource: req.resource.into(), requester_scope_hash: req.requester_scope_hash.into(),
        quote_id: req.review.quote_id.clone(), quote_hash: req.review.quote_hash.clone(), payment_hash: payment_hash_hex.clone(),
        action: req.review.action.clone(), asset: req.review.token_address.clone(), amount_atomic: req.review.amount_atomic.clone(),
        pay_to: req.review.pay_to.clone(), expires_at: req.review.expires_at,
    })?;
    Ok(SignedImdSubmission {
        payer_address: payer,
        payment_signature_header: base64::engine::general_purpose::STANDARD.encode(&payment_canon),
        quote_signature_hex: sign_digest(&sk, &approval_digest)?,
        payment_hash_hex, permit2_digest_hex: encode_hex_0x(&permit2_digest),
        quote_approval_digest_hex: encode_hex_0x(&approval_digest), permit2_deadline: req.deadline,
    })
}

fn reject_non_empty_extensions(ext: Option<&Value>) -> Result<(), ImdPaymentError> {
    let Some(v) = ext else { return Ok(()) };
    if !(v.is_null() || v.as_object().is_some_and(Map::is_empty) || v.as_array().is_some_and(Vec::is_empty)) {
        return Err(ImdPaymentError::InvalidChallenge("non-empty extensions are forbidden".into()));
    }
    Ok(())
}

fn strip_0x_opt(raw: &str) -> Option<&str> {
    let t = raw.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
}

fn decode_hex_fixed<const N: usize>(raw: &str, require_0x: bool, label: &'static str) -> Result<[u8; N], ImdPaymentError> {
    let body = match strip_0x_opt(raw) {
        Some(b) => b,
        None if !require_0x => raw.trim(),
        None => return Err(ImdPaymentError::InvalidHex { label, detail: "must start with 0x".into() }),
    };
    if body.len() != N * 2 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ImdPaymentError::InvalidHex { label, detail: format!("expected {N} hex bytes") });
    }
    let mut out = Zeroizing::new([0u8; N]);
    hex::decode_to_slice(body, &mut *out)
        .map_err(|e| ImdPaymentError::InvalidHex { label, detail: e.to_string() })?;
    Ok(*out)
}

pub fn parse_nonzero_address(raw: &str) -> Result<[u8; 20], ImdPaymentError> {
    let arr = decode_hex_fixed::<20>(raw, true, "address").map_err(|_| ImdPaymentError::InvalidAddress(raw.into()))?;
    if arr == [0u8; 20] { return Err(ImdPaymentError::InvalidAddress("zero address is forbidden".into())); }
    Ok(arr)
}

fn parse_eip155_chain_id(network: &str) -> Result<u64, ImdPaymentError> {
    let raw = network.trim().strip_prefix("eip155:")
        .ok_or_else(|| ImdPaymentError::InvalidChallenge("network must start with eip155:".into()))?;
    raw.parse::<u64>().ok().filter(|&n| n > 0 && raw.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| ImdPaymentError::InvalidChallenge("invalid eip155 chainId".into()))
}

fn sign_digest(sk: &SigningKey, digest: &[u8; 32]) -> Result<String, ImdPaymentError> {
    let bytes = crate::credentials::sign_secp256k1_digest_65(sk, digest)
        .map_err(|e| ImdPaymentError::Signing(format!("secp256k1 sign failed: {e}")))?;
    Ok(encode_hex_0x(&bytes))
}

fn encode_address_word(addr: [u8; 20]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[12..32].copy_from_slice(&addr);
    out
}

fn eip712_digest(domain_separator: &[u8; 32], struct_hash: &[u8; 32]) -> [u8; 32] {
    let mut pre = [0u8; 66];
    pre[0..2].copy_from_slice(&[0x19, 0x01]);
    pre[2..34].copy_from_slice(domain_separator);
    pre[34..66].copy_from_slice(struct_hash);
    keccak256(&pre)
}
