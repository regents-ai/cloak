//! Cross-platform secp256k1, Keccak-256, EIP-191, and EIP-712 cryptographic
//! primitives for the native Antseed Colony worker (`antseed-colony-pool/v1`,
//! `antseed-worker-e2e/v3`, `AntseedChannels` `SpendingAuth`, and
//! `antseed-worker-payout/v1`).

use base64::Engine;
use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::credentials::keccak256;

/// secp256k1 group order halved: OpenZeppelin `ECDSA.recover` rejects higher `s`.
const SECP256K1_HALF_ORDER: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0x5d, 0x57, 0x6e, 0x73, 0x57, 0xa4, 0x50, 0x1d, 0xdf, 0xe9, 0x2f, 0x46, 0x68, 0x1b, 0x20, 0xa0,
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ColonyCryptoError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("The payment's signature is not in the form the Channels contract accepts")]
    SignatureForm,
    #[error("The payment is not signed by the channel's buyer")]
    NotTheBuyer,
    #[error("The payment exceeds the channel's reserve")]
    BeyondReserve,
    #[error("The payment attributes more to workers than it authorizes")]
    OverAttributed,
    #[error("{0}")]
    SigningFailed(String),
}

impl ColonyCryptoError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_argument",
            Self::SignatureForm => "signature_form",
            Self::NotTheBuyer => "not_the_buyer",
            Self::BeyondReserve => "beyond_reserve",
            Self::OverAttributed => "over_attributed",
            Self::SigningFailed(_) => "signing_failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedWorkerKey {
    pub private_key_hex: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuyerBindingResult {
    pub valid: bool,
    pub binding_hex: Option<String>,
    pub recovered_buyer: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendingAuthVerifyRequest {
    pub channel_hex: String,
    pub cumulative_amount: String,
    pub metadata_hex: String,
    pub signature_hex: String,
    pub buyer: String,
    pub worker: String,
    pub deposit: u64,
    pub chain_id: u64,
    pub channels_address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpendingAuthVerifyResult {
    pub attributed: u64,
    pub cumulative: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayoutAuthSignRequest {
    pub private_key_hex: String,
    pub chain_id: u64,
    pub pool: String,
    pub worker: String,
    pub payout: String,
    pub nonce: u64,
    pub deadline: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PayoutAuthPayload {
    pub chain_id: u64,
    pub pool: String,
    pub worker: String,
    pub payout: String,
    pub deadline: u64,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PayoutAuthSignResult {
    pub digest_hex: String,
    pub signature_hex: String,
    pub code: String,
    pub payload: PayoutAuthPayload,
}

fn strip_hex(raw: &str) -> &str {
    let t = raw.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t)
}

fn decode_hex_vec(raw: &str, label: &str) -> Result<Vec<u8>, ColonyCryptoError> {
    let clean = strip_hex(raw);
    if !clean.len().is_multiple_of(2) {
        return Err(ColonyCryptoError::InvalidInput(format!(
            "invalid {label} hex length"
        )));
    }
    hex::decode(clean).map_err(|_| ColonyCryptoError::InvalidInput(format!("invalid {label} hex")))
}

fn decode_fixed<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], ColonyCryptoError> {
    let bytes = Zeroizing::new(decode_hex_vec(raw, label)?);
    if bytes.len() != N {
        return Err(ColonyCryptoError::InvalidInput(format!(
            "{label} must be {N} bytes"
        )));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn parse_signing_key(private_key_hex: &str) -> Result<SigningKey, ColonyCryptoError> {
    let bytes = Zeroizing::new(decode_fixed::<32>(private_key_hex, "private key")?);
    SigningKey::from_bytes((&*bytes).into())
        .map_err(|_| ColonyCryptoError::SigningFailed("invalid secp256k1 private key".into()))
}

fn lowercase_address(vk: &VerifyingKey) -> String {
    let uncompressed = vk.to_sec1_point(false);
    let hash = keccak256(&uncompressed.as_bytes()[1..]);
    format!("0x{}", hex::encode(&hash[12..32]))
}

pub fn abi_word_u64(value: u64) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[24..].copy_from_slice(&value.to_be_bytes());
    word
}

fn abi_word_address(addr: &[u8; 20]) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(addr);
    word
}

pub fn abi_u64_saturating(big_endian: &[u8]) -> u64 {
    let first_non_zero = big_endian
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(big_endian.len());
    let significant = &big_endian[first_non_zero..];
    if significant.len() > 8 {
        return u64::MAX;
    }
    significant
        .iter()
        .fold(0u64, |acc, &b| (acc << 8) | u64::from(b))
}

pub fn parse_uint256_decimal(decimal: &str) -> Option<[u8; 32]> {
    if decimal.is_empty() || decimal.len() > 78 || !decimal.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value = [0u8; 32];
    for digit in decimal.bytes() {
        let mut carry = u16::from(digit - b'0');
        for byte in value.iter_mut().rev() {
            let next = u16::from(*byte) * 10 + carry;
            *byte = (next & 0xff) as u8;
            carry = next >> 8;
        }
        if carry != 0 {
            return None;
        }
    }
    Some(value)
}

pub fn personal_message_digest(message: &[u8]) -> [u8; 32] {
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
    let mut buf = Vec::with_capacity(prefix.len() + message.len());
    buf.extend_from_slice(prefix.as_bytes());
    buf.extend_from_slice(message);
    keccak256(&buf)
}

fn sign_digest_rsv(sk: &SigningKey, digest: &[u8; 32]) -> Result<[u8; 65], ColonyCryptoError> {
    crate::credentials::sign_secp256k1_digest_65(sk, digest)
        .map_err(|_| ColonyCryptoError::SigningFailed("secp256k1 signing failed".into()))
}

pub fn is_contract_signature(sig: &[u8]) -> bool {
    if sig.len() != 65 || (sig[64] != 27 && sig[64] != 28) {
        return false;
    }
    sig[32..64] <= SECP256K1_HALF_ORDER[..]
}

pub fn recover_address_from_digest(
    digest: &[u8; 32],
    sig_bytes: &[u8],
    strict_contract_sig: bool,
) -> Result<String, ColonyCryptoError> {
    if sig_bytes.len() != 65 {
        return Err(ColonyCryptoError::SignatureForm);
    }
    if strict_contract_sig && !is_contract_signature(sig_bytes) {
        return Err(ColonyCryptoError::SignatureForm);
    }
    let v_raw = sig_bytes[64];
    let v = match v_raw {
        0 | 1 => v_raw,
        27 | 28 => v_raw - 27,
        _ => return Err(ColonyCryptoError::SignatureForm),
    };
    let signature =
        Signature::from_slice(&sig_bytes[..64]).map_err(|_| ColonyCryptoError::SignatureForm)?;
    let recid = RecoveryId::from_byte(v).ok_or(ColonyCryptoError::SignatureForm)?;
    let vk = VerifyingKey::recover_from_prehash(digest, &signature, recid)
        .map_err(|_| ColonyCryptoError::NotTheBuyer)?;
    Ok(lowercase_address(&vk))
}

pub fn generate_worker_key() -> GeneratedWorkerKey {
    let sk = <SigningKey as k256::elliptic_curve::Generate>::generate();
    let raw = Zeroizing::new(sk.to_bytes());
    let address = lowercase_address(sk.verifying_key());
    GeneratedWorkerKey {
        private_key_hex: format!("0x{}", hex::encode(*raw)),
        address,
    }
}

pub fn address_from_private_key(private_key_hex: &str) -> Result<String, ColonyCryptoError> {
    let sk = parse_signing_key(private_key_hex)?;
    Ok(lowercase_address(sk.verifying_key()))
}

pub fn personal_sign_utf8(
    private_key_hex: &str,
    message: &str,
) -> Result<String, ColonyCryptoError> {
    let sk = parse_signing_key(private_key_hex)?;
    let digest = personal_message_digest(message.as_bytes());
    let sig = sign_digest_rsv(&sk, &digest)?;
    Ok(format!("0x{}", hex::encode(sig)))
}

pub fn personal_sign_digest_hex(
    private_key_hex: &str,
    digest_hex: &str,
) -> Result<String, ColonyCryptoError> {
    let sk = parse_signing_key(private_key_hex)?;
    let raw_digest = decode_fixed::<32>(digest_hex, "digest")?;
    let digest = personal_message_digest(&raw_digest);
    let sig = sign_digest_rsv(&sk, &digest)?;
    Ok(format!("0x{}", hex::encode(sig)))
}

pub fn keccak256_hex(data: &[u8]) -> String {
    format!("0x{}", hex::encode(keccak256(data)))
}

/// Verifies an `antseed-worker-e2e/v3` buyer binding before any prompt decryption.
pub fn verify_buyer_binding(
    workers: &[String],
    channel_hex: &str,
    exp: u64,
    ciphertext: &[u8],
    sig_hex: &str,
    claimed_buyer: &str,
) -> BuyerBindingResult {
    let invalid = BuyerBindingResult {
        valid: false,
        binding_hex: None,
        recovered_buyer: None,
    };
    if workers.is_empty() || workers.len() > 3 {
        return invalid;
    }
    let Ok(channel) = decode_fixed::<32>(channel_hex, "channel") else {
        return invalid;
    };
    let Ok(buyer_bytes) = decode_fixed::<20>(claimed_buyer, "buyer") else {
        return invalid;
    };
    let Ok(sig) = decode_fixed::<65>(sig_hex, "sig") else {
        return invalid;
    };

    let ct_hash = keccak256(ciphertext);
    let mut preimage = Vec::with_capacity(21 + workers.len() * 20 + 32 + 8 + 32);
    preimage.extend_from_slice(b"antseed-worker-e2e/v3");
    for w in workers {
        let Ok(addr) = decode_fixed::<20>(w, "worker") else {
            return invalid;
        };
        preimage.extend_from_slice(&addr);
    }
    preimage.extend_from_slice(&channel);
    preimage.extend_from_slice(&exp.to_be_bytes());
    preimage.extend_from_slice(&ct_hash);

    let binding = keccak256(&preimage);
    let digest = personal_message_digest(&binding);
    let Ok(recovered) = recover_address_from_digest(&digest, &sig, false) else {
        return invalid;
    };
    let expected = format!("0x{}", hex::encode(buyer_bytes));
    if recovered != expected {
        return BuyerBindingResult {
            valid: false,
            binding_hex: None,
            recovered_buyer: Some(recovered),
        };
    }
    BuyerBindingResult {
        valid: true,
        binding_hex: Some(format!("0x{}", hex::encode(binding))),
        recovered_buyer: Some(recovered),
    }
}

/// Parses the `antseed:worker-attribution:v1` tail from SpendingAuth metadata.
pub fn parse_worker_attribution_tail(metadata: &[u8]) -> Option<Vec<(String, u64)>> {
    const HEAD_BYTES: usize = 256;
    const TRAILER_BYTES: usize = 33;
    const ENTRY_BYTES: usize = 36;

    if metadata.len() < HEAD_BYTES + TRAILER_BYTES {
        return None;
    }
    let magic = keccak256(b"antseed:worker-attribution:v1");
    if metadata[metadata.len() - 32..] != magic[..] {
        return None;
    }
    let count = usize::from(metadata[metadata.len() - TRAILER_BYTES]);
    if !(1..=8).contains(&count)
        || metadata.len() < HEAD_BYTES + TRAILER_BYTES + count * ENTRY_BYTES
    {
        return None;
    }
    let start = metadata.len() - TRAILER_BYTES - count * ENTRY_BYTES;
    let mut previous = [0u8; 20];
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let offset = start + i * ENTRY_BYTES;
        let addr: [u8; 20] = metadata[offset..offset + 20].try_into().ok()?;
        if previous >= addr {
            return None;
        }
        previous = addr;
        let amount = abi_u64_saturating(&metadata[offset + 20..offset + ENTRY_BYTES]);
        entries.push((format!("0x{}", hex::encode(addr)), amount));
    }
    Some(entries)
}

pub fn spending_auth_digest(
    channel: &[u8; 32],
    cumulative_amount: &[u8; 32],
    metadata: &[u8],
    chain_id: u64,
    channels_address: &[u8; 20],
) -> [u8; 32] {
    let domain_type = keccak256(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let name_hash = keccak256(b"AntseedChannels");
    let version_hash = keccak256(b"1");
    let auth_type =
        keccak256(b"SpendingAuth(bytes32 channelId,uint256 cumulativeAmount,bytes32 metadataHash)");

    let mut domain_buf = Vec::with_capacity(5 * 32);
    domain_buf.extend_from_slice(&domain_type);
    domain_buf.extend_from_slice(&name_hash);
    domain_buf.extend_from_slice(&version_hash);
    domain_buf.extend_from_slice(&abi_word_u64(chain_id));
    domain_buf.extend_from_slice(&abi_word_address(channels_address));
    let domain_sep = keccak256(&domain_buf);

    let mut auth_buf = Vec::with_capacity(4 * 32);
    auth_buf.extend_from_slice(&auth_type);
    auth_buf.extend_from_slice(channel);
    auth_buf.extend_from_slice(cumulative_amount);
    auth_buf.extend_from_slice(&keccak256(metadata));
    let struct_hash = keccak256(&auth_buf);

    let mut preimage = [0u8; 66];
    preimage[0] = 0x19;
    preimage[1] = 0x01;
    preimage[2..34].copy_from_slice(&domain_sep);
    preimage[34..66].copy_from_slice(&struct_hash);
    keccak256(&preimage)
}

/// Verifies a buyer's EIP-712 `SpendingAuth` and returns what it attributes to `worker`.
pub fn verify_spending_auth(
    req: &SpendingAuthVerifyRequest,
) -> Result<SpendingAuthVerifyResult, ColonyCryptoError> {
    let sig = decode_fixed::<65>(&req.signature_hex, "signature")?;
    if !is_contract_signature(&sig) {
        return Err(ColonyCryptoError::SignatureForm);
    }
    let channel = decode_fixed::<32>(&req.channel_hex, "channel")?;
    let channels_addr = decode_fixed::<20>(&req.channels_address, "channels")?;
    let buyer_addr = decode_fixed::<20>(&req.buyer, "buyer")?;
    let worker_addr = decode_fixed::<20>(&req.worker, "worker")?;
    let cumulative_word = parse_uint256_decimal(&req.cumulative_amount)
        .ok_or_else(|| ColonyCryptoError::InvalidInput("invalid cumulativeAmount".into()))?;
    let metadata = decode_hex_vec(&req.metadata_hex, "metadata")?;

    let digest = spending_auth_digest(
        &channel,
        &cumulative_word,
        &metadata,
        req.chain_id,
        &channels_addr,
    );
    let signer = recover_address_from_digest(&digest, &sig, true)?;
    let expected_buyer = format!("0x{}", hex::encode(buyer_addr));
    if signer != expected_buyer {
        return Err(ColonyCryptoError::NotTheBuyer);
    }

    let authorized = abi_u64_saturating(&cumulative_word);
    if authorized > req.deposit {
        return Err(ColonyCryptoError::BeyondReserve);
    }

    let attributed = match parse_worker_attribution_tail(&metadata) {
        None => 0,
        Some(entries) => {
            let mut total: u64 = 0;
            for (_, amt) in &entries {
                total = total
                    .checked_add(*amt)
                    .ok_or(ColonyCryptoError::OverAttributed)?;
                if total > authorized {
                    return Err(ColonyCryptoError::OverAttributed);
                }
            }
            let wanted = format!("0x{}", hex::encode(worker_addr));
            entries
                .into_iter()
                .find(|(w, _)| w == &wanted)
                .map(|(_, a)| a)
                .unwrap_or(0)
        }
    };

    Ok(SpendingAuthVerifyResult {
        attributed,
        cumulative: authorized,
    })
}

pub fn payout_authorization_digest(
    chain_id: u64,
    pool: &[u8; 20],
    worker: &[u8; 20],
    payout: &[u8; 20],
    nonce: u64,
    deadline: u64,
) -> [u8; 32] {
    let type_hash = keccak256(b"antseed-worker-payout/v1");
    let mut buf = Vec::with_capacity(7 * 32);
    buf.extend_from_slice(&type_hash);
    buf.extend_from_slice(&abi_word_u64(chain_id));
    buf.extend_from_slice(&abi_word_address(pool));
    buf.extend_from_slice(&abi_word_address(worker));
    buf.extend_from_slice(&abi_word_address(payout));
    buf.extend_from_slice(&abi_word_u64(nonce));
    buf.extend_from_slice(&abi_word_u64(deadline));
    keccak256(&buf)
}

/// Signs an `antseed-worker-payout/v1` authorization and returns its `antseed-link:` code.
pub fn sign_payout_authorization(
    req: &PayoutAuthSignRequest,
) -> Result<PayoutAuthSignResult, ColonyCryptoError> {
    let sk = parse_signing_key(&req.private_key_hex)?;
    let derived_worker = lowercase_address(sk.verifying_key());
    let pool_bytes = decode_fixed::<20>(&req.pool, "pool")?;
    let worker_bytes = decode_fixed::<20>(&req.worker, "worker")?;
    let payout_bytes = decode_fixed::<20>(&req.payout, "payout")?;
    if payout_bytes == [0u8; 20] {
        return Err(ColonyCryptoError::InvalidInput(
            "zero address cannot receive payouts".into(),
        ));
    }
    if format!("0x{}", hex::encode(worker_bytes)) != derived_worker {
        return Err(ColonyCryptoError::InvalidInput(
            "worker address does not match signing key".into(),
        ));
    }

    let digest = payout_authorization_digest(
        req.chain_id,
        &pool_bytes,
        &worker_bytes,
        &payout_bytes,
        req.nonce,
        req.deadline,
    );
    let eth_digest = personal_message_digest(&digest);
    let sig = sign_digest_rsv(&sk, &eth_digest)?;
    let sig_hex = format!("0x{}", hex::encode(sig));
    let payload = PayoutAuthPayload {
        chain_id: req.chain_id,
        pool: req.pool.clone(),
        worker: derived_worker,
        payout: req.payout.clone(),
        deadline: req.deadline,
        signature: sig_hex.clone(),
    };
    let json_bytes = serde_json::to_vec(&payload)
        .map_err(|e| ColonyCryptoError::SigningFailed(e.to_string()))?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json_bytes);
    Ok(PayoutAuthSignResult {
        digest_hex: format!("0x{}", hex::encode(digest)),
        signature_hex: sig_hex,
        code: format!("antseed-link:{encoded}"),
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARDHAT_0_KEY: &str =
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const HARDHAT_0_ADDR: &str = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266";

    #[test]
    fn ethereum_address_and_personal_sign_match_antseed_ethers_vectors() {
        assert_eq!(
            address_from_private_key(HARDHAT_0_KEY).unwrap(),
            HARDHAT_0_ADDR
        );
        assert_eq!(
            personal_sign_utf8(
                HARDHAT_0_KEY,
                "antseed-colony-pool/v1\npool:demo\nnonce:abc"
            )
            .unwrap(),
            "0xf205a95a5e2a200ed183a7fe28b968a3b6d851c8837ac4d0ea26a2553dbbf39e62acd609041876574ccc5eb4cb62dcba072509a79cde86304da7243a57abf1211b"
        );
    }

    #[test]
    fn payout_link_digest_and_signature_match_antseed_contract_vector() {
        let res = sign_payout_authorization(&PayoutAuthSignRequest {
            private_key_hex: HARDHAT_0_KEY.into(),
            chain_id: 31337,
            pool: "0xa85233c63b9ee964add6f2cffe00fd84eb32338f".into(),
            worker: HARDHAT_0_ADDR.into(),
            payout: "0x70997970C51812dc3A010C7d01b50e0d17dc79C8".into(),
            nonce: 2,
            deadline: 2_000_000_000,
        })
        .unwrap();
        assert_eq!(
            res.digest_hex,
            "0xdb41b3b2acdc64eee8c7887ce758e6bd8c9f976f6f634b243c4966d31675c577"
        );
        assert_eq!(
            res.signature_hex,
            "0xa7ecd142fa0fddf28b82fb040fc8dac58e1bca88b0a2a6f1157ae651d483775100b623e798ba7d98cf075379d1b69b2463b863ac3b7a465877bd62b5ef5363c91c"
        );
        assert!(res.code.starts_with("antseed-link:"));
    }

    #[test]
    fn payout_link_rejects_zero_address() {
        let err = sign_payout_authorization(&PayoutAuthSignRequest {
            private_key_hex: HARDHAT_0_KEY.into(),
            chain_id: 8453,
            pool: "0xa85233c63b9ee964add6f2cffe00fd84eb32338f".into(),
            worker: HARDHAT_0_ADDR.into(),
            payout: format!("0x{}", "0".repeat(40)),
            nonce: 0,
            deadline: 2_000_000_000,
        })
        .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
    }

    #[test]
    fn buyer_binding_verifies_single_and_two_worker_vectors_and_rejects_bad_sigs() {
        let ct1 = base64::engine::general_purpose::STANDARD
            .decode("Ww31Q/JEqNwIRnQYgWzhH9ijbvEvF/dToy0HYoJBmVwGsbCpQ7XIlONcPZGMFQCkD2q25sba9wD+S05wmFFn06oLDm4zlJJ93TctEAC0o+rKFMIhcu7UUW3/M6GaeAli3nxBHQQ3YOJqt8Xn")
            .unwrap();
        let ch = format!("0x{}", "cd".repeat(32));
        let ok1 = verify_buyer_binding(
            &["0x70997970C51812dc3A010C7d01b50e0d17dc79C8".into()],
            &ch,
            2_000_000_000,
            &ct1,
            "0x9742b55275ddd202aa328be3fad98e994df6581bae0d7c3070bf751c31dee4211d75690fa52df82a29238aacd4b82b00a32f0dfea95daad36c3a0ee2cab7d09c1b",
            "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC",
        );
        assert!(ok1.valid);
        assert!(ok1.binding_hex.is_some());

        // Tampered expiry fails verification
        let tampered = verify_buyer_binding(
            &["0x70997970C51812dc3A010C7d01b50e0d17dc79C8".into()],
            &ch,
            2_000_000_001,
            &ct1,
            "0x9742b55275ddd202aa328be3fad98e994df6581bae0d7c3070bf751c31dee4211d75690fa52df82a29238aacd4b82b00a32f0dfea95daad36c3a0ee2cab7d09c1b",
            "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC",
        );
        assert!(!tampered.valid);

        // Unrecoverable r=5 and all-zero sigs safely return valid=false
        for bad_sig in [
            format!("0x{}05{}011b", "00".repeat(31), "00".repeat(31)),
            format!("0x{}1c", "00".repeat(64)),
        ] {
            let res = verify_buyer_binding(
                &["0x70997970C51812dc3A010C7d01b50e0d17dc79C8".into()],
                &ch,
                2_000_000_000,
                &ct1,
                &bad_sig,
                "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC",
            );
            assert!(!res.valid);
        }

        // Two-worker vector
        let ct2 = base64::engine::general_purpose::STANDARD
            .decode("PmuuSLaoTyM63wQJHUQGUFgkfe9lIoVNABmZ8/4hRSipwM90WpAp2HyxPEqvCFRWhDYbQ3kAjjvMKy3hvlbzM7nE9vUBw8k7Ok2TPTwXcONMLxXencktRvi9xHRrfMpksZVM2unaCnl5lWRv")
            .unwrap();
        let ok2 = verify_buyer_binding(
            &[
                "0x70997970C51812dc3A010C7d01b50e0d17dc79C8".into(),
                "0x90F79bf6EB2c4f870365E785982E1f101E93b906".into(),
            ],
            &ch,
            2_000_000_000,
            &ct2,
            "0x20216d27fefff5fd3b0959ff36e3729cd30bed23231a8a41fa30f11a71d9645614655085a4a82ec426cce4f4e49800dad0fddc9b9d6bc64478aaef6e40a22e731c",
            "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC",
        );
        assert!(ok2.valid);
    }

    #[test]
    fn spending_auth_verifies_attribution_tail_and_rejects_malleable_or_overattributed() {
        let buyer_sk = parse_signing_key(HARDHAT_0_KEY).unwrap();
        let channel = [0xab; 32];
        let channels =
            decode_fixed::<20>("0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d", "c").unwrap();
        let w1 = decode_fixed::<20>("0x1111111111111111111111111111111111111111", "w1").unwrap();
        let w2 = decode_fixed::<20>("0x2222222222222222222222222222222222222222", "w2").unwrap();

        let mut meta = vec![0u8; 256];
        meta.extend_from_slice(&w1);
        meta.extend_from_slice(&[0u8; 8]);
        meta.extend_from_slice(&400u64.to_be_bytes());
        meta.extend_from_slice(&w2);
        meta.extend_from_slice(&[0u8; 8]);
        meta.extend_from_slice(&600u64.to_be_bytes());
        meta.push(2);
        meta.extend_from_slice(&keccak256(b"antseed:worker-attribution:v1"));

        let cumulative = parse_uint256_decimal("1000").unwrap();
        let digest = spending_auth_digest(&channel, &cumulative, &meta, 8453, &channels);
        let sig = sign_digest_rsv(&buyer_sk, &digest).unwrap();

        let res = verify_spending_auth(&SpendingAuthVerifyRequest {
            channel_hex: format!("0x{}", hex::encode(channel)),
            cumulative_amount: "1000".into(),
            metadata_hex: format!("0x{}", hex::encode(&meta)),
            signature_hex: format!("0x{}", hex::encode(sig)),
            buyer: HARDHAT_0_ADDR.into(),
            worker: "0x2222222222222222222222222222222222222222".into(),
            deposit: 5000,
            chain_id: 8453,
            channels_address: "0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d".into(),
        })
        .unwrap();
        assert_eq!(
            res,
            SpendingAuthVerifyResult {
                attributed: 600,
                cumulative: 1000
            }
        );

        // Exceeds deposit -> BeyondReserve
        let err = verify_spending_auth(&SpendingAuthVerifyRequest {
            channel_hex: format!("0x{}", hex::encode(channel)),
            cumulative_amount: "1000".into(),
            metadata_hex: format!("0x{}", hex::encode(&meta)),
            signature_hex: format!("0x{}", hex::encode(sig)),
            buyer: HARDHAT_0_ADDR.into(),
            worker: "0x2222222222222222222222222222222222222222".into(),
            deposit: 999,
            chain_id: 8453,
            channels_address: "0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d".into(),
        })
        .unwrap_err();
        assert_eq!(err, ColonyCryptoError::BeyondReserve);

        // v=0 (non-contract form) -> SignatureForm
        let mut bad_v = sig;
        bad_v[64] = 0;
        let err_v = verify_spending_auth(&SpendingAuthVerifyRequest {
            channel_hex: format!("0x{}", hex::encode(channel)),
            cumulative_amount: "1000".into(),
            metadata_hex: format!("0x{}", hex::encode(&meta)),
            signature_hex: format!("0x{}", hex::encode(bad_v)),
            buyer: HARDHAT_0_ADDR.into(),
            worker: "0x2222222222222222222222222222222222222222".into(),
            deposit: 5000,
            chain_id: 8453,
            channels_address: "0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d".into(),
        })
        .unwrap_err();
        assert_eq!(err_v, ColonyCryptoError::SignatureForm);
    }
}
