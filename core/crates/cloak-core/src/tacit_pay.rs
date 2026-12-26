//! Offline format checks for Tacit Pay. No wallet, RPC, name resolution or payment intent.
//! Layout: src-company/tacit @ f8af997, dapp/tacit-address.js (long Bech32m).
use serde::Serialize;
use sha2::{Digest, Sha256};

const ALPHABET: &[u8] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BAD_ADDRESS: &str = "Enter a complete tacit1 or bp1 address. Never paste links or secrets.";
const BAD_AMOUNT: &str = "Enter a positive ETH amount with up to 18 decimal places.";
const BAD_KEY: &str = "A public key in this address is invalid. Ask for a new address.";
const BTC: u8 = 1;
const EVM: u8 = 2;
const POOL: u8 = 4;
const CHAIN: u8 = 8;
const PQ: u8 = 16;
const SHARED: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressFormat {
    pub unified: bool,
    pub pq_key_hash_present: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayReview {
    pub format: AddressFormat,
    pub amount_eth: String,
    pub amount_wei: String,
    pub review_code: String,
}

fn step(check: u32, word: u8) -> u32 {
    let mut next = ((check & 0x01ff_ffff) << 5) ^ u32::from(word);
    for (i, generator) in [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3]
        .into_iter()
        .enumerate()
    {
        if check >> (25 + i) & 1 != 0 {
            next ^= generator;
        }
    }
    next
}

fn decode(hrp: &str, encoded: &str) -> Result<Vec<u8>, &'static str> {
    let data_len = encoded.len().checked_sub(6).ok_or(BAD_ADDRESS)?;
    let mut check = hrp.bytes().map(|b| b >> 5).fold(1, step);
    check = hrp.bytes().map(|b| b & 31).fold(step(check, 0), step);
    let mut bytes = Vec::with_capacity(data_len * 5 / 8);
    let (mut acc, mut bits) = (0u16, 0);
    for (i, c) in encoded.bytes().enumerate() {
        let word = ALPHABET.iter().position(|&b| b == c).ok_or(BAD_ADDRESS)? as u8;
        check = step(check, word);
        if i < data_len {
            acc = (acc << 5) | u16::from(word);
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((acc >> bits) as u8);
            }
        }
    }
    if check != 0x2bc830a3 || bits >= 5 || acc & ((1 << bits) - 1) != 0 {
        return Err("Check the entire address. Its checksum or padding is incorrect.");
    }
    Ok(bytes)
}

fn point(bytes: &[u8]) -> Result<(), &'static str> {
    k256::PublicKey::from_sec1_bytes(bytes)
        .map(|_| ())
        .map_err(|_| BAD_KEY)
}

/// Only the encoding and compressed secp256k1 keys are checked. The pool spend and
/// nullifier keys are opaque here, and no key is derived from a different lane.
pub fn check_address(address: &str) -> Result<AddressFormat, &'static str> {
    if address.len() > 432 || !address.is_ascii() {
        return Err(BAD_ADDRESS);
    }
    let lower = address.to_ascii_lowercase();
    if address != lower && address.bytes().any(|b| b.is_ascii_lowercase()) {
        return Err("Use the original address without mixing upper and lower case.");
    }
    let (hrp, encoded) = lower.split_once('1').ok_or(BAD_ADDRESS)?;
    if !matches!(hrp, "bp" | "tacit") {
        return Err(BAD_ADDRESS);
    }
    let bytes = decode(hrp, encoded)?;
    if hrp == "bp" {
        if bytes.len() != 97 {
            return Err(BAD_ADDRESS);
        }
        point(&bytes[..33])?;
        return Ok(AddressFormat {
            unified: false,
            pq_key_hash_present: false,
        });
    }
    let [0, flags, ..] = bytes.as_slice() else {
        return Err("Unsupported Tacit address version.");
    };
    let flags = *flags;
    if flags & !(BTC | EVM | POOL | CHAIN | PQ | SHARED) != 0
        || flags & BTC == 0
        || flags & (EVM | SHARED) == (EVM | SHARED)
    {
        return Err("Unsupported Tacit address fields. Ask for a current Pay address.");
    }
    if flags & POOL == 0 {
        return Err("No Pay pool keys. Ask the recipient for a Tacit Pay address.");
    }
    let pool = 68 + 33 * usize::from(flags & EVM != 0);
    let hashes = usize::from(flags & CHAIN != 0) + usize::from(flags & PQ != 0);
    if bytes.len() != pool + 97 + 32 * hashes {
        return Err(BAD_ADDRESS);
    }
    for key in bytes[2..pool].as_chunks::<33>().0 {
        point(key)?;
    }
    point(&bytes[pool..pool + 33])?;
    Ok(AddressFormat {
        unified: true,
        pq_key_hash_present: flags & PQ != 0,
    })
}

fn exact_eth(raw: &str) -> Result<(String, u128), &'static str> {
    if raw.len() > 40 {
        return Err(BAD_AMOUNT);
    }
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || raw.ends_with('.')
        || fraction.len() > 18
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(BAD_AMOUNT);
    }
    let wei = format!("{whole}{fraction:0<18}")
        .parse::<u128>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or(BAD_AMOUNT)?;
    let whole = wei / 1_000_000_000_000_000_000;
    let fraction = fraction.trim_end_matches('0');
    let eth = if fraction.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    };
    Ok((eth, wei))
}

pub fn review(address: &str, amount_eth: &str, chain_id: u64) -> Result<PayReview, &'static str> {
    if chain_id != 1 {
        return Err("Pay review supports ETH on Ethereum mainnet only (chain ID 1).");
    }
    let format = check_address(address)?;
    let (amount_eth, wei) = exact_eth(amount_eth)?;
    // Bind the full address including optional key commitments. This display code
    // can compare two drafts but confers no authority to sign or spend.
    let digest = Sha256::new()
        .chain_update(b"cloak-tacit-pay-review-v1\0ETH\0")
        .chain_update(chain_id.to_be_bytes())
        .chain_update(wei.to_be_bytes())
        .chain_update(address.to_ascii_lowercase())
        .finalize();
    let review_code = digest[..10]
        .as_chunks::<2>()
        .0
        .iter()
        .map(hex::encode)
        .collect::<Vec<_>>()
        .join("-");
    Ok(PayReview {
        format,
        amount_eth,
        amount_wei: wei.to_string(),
        review_code,
    })
}

impl PayReview {
    pub fn notice(&self) -> &'static str {
        if self.format.pq_key_hash_present {
            "This address names a PQ key. Verify the matching key in Tacit. Never drop it."
        } else {
            "Confirm the recipient independently. A format check cannot prove ownership."
        }
    }

    pub fn inbox_text(&self) -> String {
        format!(
            "Draft only · {} ETH on Ethereum (chain 1)\n\nComparison code  {}\n\n\
             In Private → Tacit, enter the original address and amount and compare every group. \
             Stop if they differ. {}\n\nNo payment was approved, signed or sent. \
             Deposits and withdrawals can reveal amounts and addresses.",
            self.amount_eth,
            self.review_code,
            self.notice()
        )
    }
}
