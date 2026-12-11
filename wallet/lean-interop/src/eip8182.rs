//! Byte-exact EIP-8250 (Keyed Nonces), EIP-8272 (Recent Roots), and experimental
//! EIP-8182 (`ethereum/EIPs @ da5347cd`) draft codecs and fail-closed grammar validators.
//!
//! # Honest Scope
//! - EIP-8250 (`@ 8f987970`) and EIP-8272 (`@ 5e32ce9a`) match the normative wire formats,
//!   storage keys, hashes, and official upstream reference vectors.
//! - EIP-8182 (`@ da5347cd`, moved to Draft 2026-12-10) omits final domain-separator
//!   literals, ABI selectors, and `SHIELDED_POOL_ADDRESS` until activation; provisional
//!   hashes are explicitly domain-tagged `draft-v0`.
//! - Validation in this module establishes **structural & grammar conformance only**
//!   (`EvidenceLevel::StructurallyValid` under `HidingMode::NonZkPrototypeGf192`) and
//!   NEVER claims cryptographic ZK soundness or mainnet readiness.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{
    InteropError,
    clear_sign::{HumanReadableIntent, assert_zero_witness_egress},
    daisugi_rlp::{
        DEP_VERIFY_FRAME_MODE, DEPENDENCY_TRIPLE_LEN, FRAME_MODE_DEFAULT, FRAME_MODE_SENDER,
        FRAME_MODE_VERIFY, FRAME_TX_TYPE, LEAN_SPHINCS_VERIFICATION_GAS,
        LEAN_STARK_VERIFICATION_GAS, encode_dep_triple_96, rlp_bytes, rlp_list, rlp_u64,
        rlp_u128, rlp_u256_be,
    },
    envelope::{DependencyTriple, compute_deps_hash},
    spec_profile::{HidingMode, ProtocolDialect, SpecFingerprint},
    traits::{EvidenceLevel, HidingAttestation, VerificationEvidence},
};

// ---------------------------------------------------------------------------
// Normative constants (EIP-8141, EIP-8250, EIP-8272, EIP-8182 draft)
// ---------------------------------------------------------------------------

/// EIP-8141 `PROOF` frame mode (`mode = 3`).
pub const FRAME_MODE_PROOF: u8 = 3;

/// EIP-8141 frame approval scope flags (`bits 0..1`) and atomic batch flag (`bit 2`).
pub const APPROVE_NONE: u8 = 0x00;
pub const APPROVE_PAYMENT: u8 = 0x01;
pub const APPROVE_EXECUTION: u8 = 0x02;
pub const APPROVE_EXECUTION_AND_PAYMENT: u8 = 0x03;
pub const ATOMIC_BATCH_FLAG: u8 = 0x04;

/// EIP-8141 public mempool validation prefix caps (`eip-8141.md`).
pub const MAX_VERIFY_GAS: u64 = 100_000;
pub const MAX_VERIFY_STATE_GAS: u64 = 500_000;
pub const EXPIRY_DATA_LENGTH: usize = 8;

/// EIP-8141 canonical expiry verifier address (`0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf`).
pub const EXPIRY_VERIFIER_ADDR: [u8; 20] = [
    0x81, 0x41, 0x3f, 0x0c, 0xf1, 0x2e, 0x9b, 0x6a, 0x49, 0xb1, 0xd0, 0x43, 0x9e, 0x08, 0x1c,
    0x57, 0x7d, 0x57, 0xff, 0xff,
];

/// EIP-8250 `NONCE_MANAGER` address (`0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7`).
pub const NONCE_MANAGER_ADDR: [u8; 20] = [
    0x82, 0x50, 0x96, 0x8c, 0x12, 0xe0, 0x1a, 0x19, 0xd6, 0xf6, 0x67, 0xb9, 0xb2, 0xf3, 0xb3,
    0xa4, 0xd0, 0xe5, 0x1c, 0xb7,
];
pub const MAX_NONCE_KEYS: usize = 16;
pub const MAX_NONCE_SEQ: u64 = u64::MAX;
/// `COLD_STORAGE_ACCESS (2100) + STORAGE_WRITE (10000)` under EIP-8038.
pub const KEYED_NONCE_ACCESS_COST: u64 = 12_100;
/// `STATE_BYTES_PER_STORAGE_SET (64) * CPSB (1530)` under EIP-8037.
pub const KEYED_NONCE_FIRST_USE_STATE_GAS: u64 = 97_920;
pub const TXPARAM_LEGACY_NONCE: u8 = 0x0C;
pub const TXPARAM_NONCE_KEY_COUNT: u8 = 0x0D;
pub const TXPARAM_NONCE_KEYS_HASH: u8 = 0x0E;
pub const TXPARAM_NONCE_KEY_0: u8 = 0x0F;

/// EIP-8272 `RECENT_ROOT_ADDRESS` (`0x8272D9679689Ea2f307140CdF9002D27dC00Ffff`).
pub const RECENT_ROOT_ADDR: [u8; 20] = [
    0x82, 0x72, 0xd9, 0x67, 0x96, 0x89, 0xea, 0x2f, 0x30, 0x71, 0x40, 0xcd, 0xf9, 0x00, 0x2d,
    0x27, 0xdc, 0x00, 0xff, 0xff,
];
pub const RECENT_ROOT_LENGTH: u64 = 8_192;
pub const RECENT_ROOT_USABLE_WINDOW: u64 = 8_191;
pub const MAX_RECENT_ROOT_REFERENCES: usize = 16;
pub const RECENT_ROOT_TUPLE_BYTES: usize = 72;
pub const RECENT_ROOT_WRITE_BYTES: usize = 64;

/// Provisional EIP-8182 `ShieldedPool` placeholder until frozen prior to activation.
pub const PROVISIONAL_SHIELDED_POOL_ADDR: [u8; 20] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x08, 0x18, 0x20,
];
pub const EIP8182_NOTE_ARITY: usize = 3;
pub const EIP8182_NOTE_TREE_DEPTH: u8 = 40;
pub const EIP8182_ACCOUNT_TREE_DEPTH: u8 = 32;
pub const EIP8182_DEFAULT_MAX_ROOT_AGE_SECS: u64 = 3_600;

// ---------------------------------------------------------------------------
// Part A: Byte-exact EIP-8250 (Keyed Nonces) & EIP-8141 FrameTx Codec
// ---------------------------------------------------------------------------

/// Validates EIP-8250 static decoder rules for `(nonce_keys, nonce_seq)`.
pub fn eip8250_validate_nonce_set(
    nonce_keys: &[[u8; 32]],
    nonce_seq: u64,
) -> Result<(), InteropError> {
    if nonce_keys.len() > MAX_NONCE_KEYS {
        return Err(InteropError::InvalidEnvelope(format!(
            "EIP-8250 nonce_keys count {} exceeds MAX_NONCE_KEYS ({MAX_NONCE_KEYS})",
            nonce_keys.len()
        )));
    }
    if nonce_keys.is_empty() && nonce_seq == MAX_NONCE_SEQ {
        return Err(InteropError::InvalidEnvelope(
            "EIP-8250 forbids nonce_keys == [] with nonce_seq == MAX_NONCE_SEQ".to_string(),
        ));
    }
    for pair in nonce_keys.windows(2) {
        // Unsigned big-endian byte comparison is exact for 256-bit integers.
        if pair[0] >= pair[1] {
            return Err(InteropError::InvalidEnvelope(
                "EIP-8250 nonce_keys MUST be strictly increasing without duplicates".to_string(),
            ));
        }
    }
    Ok(())
}

/// Computes EIP-8250 `NONCE_MANAGER` storage slot: `keccak256(left_pad_32(sender) || nonce_key)`.
pub fn eip8250_storage_slot(sender: &[u8; 20], nonce_key: &[u8; 32]) -> [u8; 32] {
    let mut preimage = [0u8; 64];
    preimage[12..32].copy_from_slice(sender);
    preimage[32..64].copy_from_slice(nonce_key);
    Keccak256::digest(preimage).into()
}

/// Computes EIP-8250 `TXPARAM(0x0E)` canonical `nonce_keys_hash(tx)`.
pub fn eip8250_nonce_keys_hash(nonce_keys: &[[u8; 32]]) -> Result<[u8; 32], InteropError> {
    eip8250_validate_nonce_set(nonce_keys, 0)?;
    let mut h = Keccak256::new();
    let mut len_word = [0u8; 32];
    len_word[24..32].copy_from_slice(&(nonce_keys.len() as u64).to_be_bytes());
    h.update(len_word);
    for key in nonce_keys {
        h.update(key);
    }
    Ok(h.finalize().into())
}

/// Sorts 3 EIP-8182 spend nullifiers into canonical strictly increasing EIP-8250 `nonce_keys`.
pub fn eip8250_single_use_nullifier_keys(
    nullifiers: &[[u8; 32]; EIP8182_NOTE_ARITY],
) -> Result<Vec<[u8; 32]>, InteropError> {
    let mut keys = nullifiers.to_vec();
    keys.sort_unstable();
    eip8250_validate_nonce_set(&keys, MAX_NONCE_SEQ)?;
    Ok(keys)
}

/// EIP-8250 intrinsic gas breakdown and calldata pricing summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8250NonceGasEstimate {
    pub key_count: usize,
    pub single_use_seq_exempt: bool,
    pub priced_nonce_calldata_bytes: Vec<u8>,
    pub keyed_nonce_access_cost: u64,
    pub max_first_use_state_gas: u64,
}

/// Computes EIP-8250 `nonce_calldata` (with `MAX_NONCE_SEQ` exemption), `keyed_nonce_access_cost`,
/// and worst-case first-use EIP-8037 state gas for all selected keys.
pub fn eip8250_nonce_gas(
    nonce_keys: &[[u8; 32]],
    nonce_seq: u64,
) -> Result<Eip8250NonceGasEstimate, InteropError> {
    eip8250_validate_nonce_set(nonce_keys, nonce_seq)?;
    let keys_rlp: Vec<Vec<u8>> = nonce_keys.iter().map(rlp_u256_be).collect();
    let mut calldata = rlp_list(&keys_rlp);
    let single_use_seq_exempt = !nonce_keys.is_empty() && nonce_seq == MAX_NONCE_SEQ;
    if !single_use_seq_exempt {
        calldata.extend_from_slice(&rlp_u64(nonce_seq));
    }
    let count = nonce_keys.len() as u64;
    Ok(Eip8250NonceGasEstimate {
        key_count: nonce_keys.len(),
        single_use_seq_exempt,
        priced_nonce_calldata_bytes: calldata,
        keyed_nonce_access_cost: count * KEYED_NONCE_ACCESS_COST,
        max_first_use_state_gas: count * KEYED_NONCE_FIRST_USE_STATE_GAS,
    })
}

/// Canonical EIP-8141 frame tuple: `[mode, flags, target, [execution_gas, state_gas], value, data]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8250Frame {
    pub mode: u8,
    pub flags: u8,
    /// `None` encodes as `0x80` (empty byte string), resolving to `tx.sender`.
    pub target: Option<[u8; 20]>,
    pub execution_gas_limit: u64,
    pub state_gas_limit: u64,
    pub value_wei: u128,
    pub data: Vec<u8>,
}

impl Eip8250Frame {
    /// Encodes this frame to canonical RLP; when `elide_proof` is true and `mode == PROOF`,
    /// replaces `data = claim(64) || proof` with `RLP([claim(64), len(proof)])` per EIP-8141.
    pub fn rlp_encode(&self, elide_proof: bool) -> Result<Vec<u8>, InteropError> {
        let mut items = Vec::with_capacity(6);
        items.push(rlp_u64(u64::from(self.mode)));
        items.push(rlp_u64(u64::from(self.flags)));
        match self.target {
            Some(addr) => items.push(rlp_bytes(&addr)),
            None => items.push(rlp_bytes(&[])),
        }
        items.push(rlp_list(&[
            rlp_u64(self.execution_gas_limit),
            rlp_u64(self.state_gas_limit),
        ]));
        items.push(rlp_u128(self.value_wei));
        if self.mode == FRAME_MODE_PROOF {
            if self.data.len() < 64 {
                return Err(InteropError::InvalidEnvelope(format!(
                    "EIP-8141 PROOF frame data length {} < 64-byte claim",
                    self.data.len()
                )));
            }
            if elide_proof {
                let claim = &self.data[..64];
                let proof_len = (self.data.len() - 64) as u64;
                items.push(rlp_list(&[rlp_bytes(claim), rlp_u64(proof_len)]));
            } else {
                items.push(rlp_bytes(&self.data));
            }
        } else {
            items.push(rlp_bytes(&self.data));
        }
        Ok(rlp_list(&items))
    }

    /// Builds a `DEP_VERIFY_FRAME_MODE` (`mode = 4`) frame for EIP-8288 dependency triples.
    pub fn dep_verify(triples: &[DependencyTriple]) -> Result<Self, InteropError> {
        if triples.is_empty() {
            return Err(InteropError::InvalidEnvelope(
                "DEP_VERIFY frame must carry at least one EIP-8288 triple".to_string(),
            ));
        }
        let mut sorted = triples.to_vec();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != triples.len() {
            return Err(InteropError::InvalidEnvelope(
                "duplicate EIP-8288 triples in DEP_VERIFY frame".to_string(),
            ));
        }
        let mut data = Vec::with_capacity(sorted.len() * DEPENDENCY_TRIPLE_LEN);
        let mut exec_gas = 0u64;
        for t in &sorted {
            data.extend_from_slice(&encode_dep_triple_96(t));
            exec_gas = exec_gas.saturating_add(match t.scheme {
                0x10 => LEAN_SPHINCS_VERIFICATION_GAS,
                0x11 | 0x12 => LEAN_STARK_VERIFICATION_GAS,
                _ => 0,
            });
        }
        Ok(Self {
            mode: DEP_VERIFY_FRAME_MODE,
            flags: APPROVE_NONE,
            target: None,
            execution_gas_limit: exec_gas,
            state_gas_limit: 0,
            value_wei: 0,
            data,
        })
    }
}

/// Complete canonical EIP-8141 + EIP-8250 Frame Transaction (`type 0x06`):
/// `0x06 || RLP([chain_id, nonce_keys, nonce_seq, sender, frames, [max_fee, max_priority], blobs])`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8250FrameTx {
    pub chain_id: u64,
    pub nonce_keys: Vec<[u8; 32]>,
    pub nonce_seq: u64,
    pub sender: [u8; 20],
    pub frames: Vec<Eip8250Frame>,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub blob_versioned_hashes: Vec<[u8; 32]>,
}

impl Eip8250FrameTx {
    fn encode_inner(&self, elide_proofs: bool) -> Result<Vec<u8>, InteropError> {
        eip8250_validate_nonce_set(&self.nonce_keys, self.nonce_seq)?;
        if self.frames.is_empty() {
            return Err(InteropError::InvalidEnvelope(
                "EIP-8141 frame transaction must contain at least one frame".to_string(),
            ));
        }
        if self.max_priority_fee_per_gas > self.max_fee_per_gas {
            return Err(InteropError::InvalidEnvelope(
                "max_priority_fee_per_gas cannot exceed max_fee_per_gas".to_string(),
            ));
        }
        let keys_rlp: Vec<Vec<u8>> = self.nonce_keys.iter().map(rlp_u256_be).collect();
        let mut frames_rlp = Vec::with_capacity(self.frames.len());
        for frame in &self.frames {
            frames_rlp.push(frame.rlp_encode(elide_proofs)?);
        }
        let fees_rlp = rlp_list(&[
            rlp_u128(self.max_fee_per_gas),
            rlp_u128(self.max_priority_fee_per_gas),
        ]);
        let blobs_rlp: Vec<Vec<u8>> = self
            .blob_versioned_hashes
            .iter()
            .map(|h| rlp_bytes(h))
            .collect();
        let body = rlp_list(&[
            rlp_u64(self.chain_id),
            rlp_list(&keys_rlp),
            rlp_u64(self.nonce_seq),
            rlp_bytes(&self.sender),
            rlp_list(&frames_rlp),
            fees_rlp,
            rlp_list(&blobs_rlp),
        ]);
        let mut out = Vec::with_capacity(1 + body.len());
        out.push(FRAME_TX_TYPE);
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// Exact EIP-2718 raw transaction bytes (`0x06 || rlp_payload`).
    pub fn encode_eip2718(&self) -> Result<Vec<u8>, InteropError> {
        self.encode_inner(false)
    }

    /// Exact EIP-8141 + EIP-8250 signing preimage (`0x06 || rlp(elided)`).
    pub fn encode_signing_preimage(&self) -> Result<Vec<u8>, InteropError> {
        self.encode_inner(true)
    }

    /// Canonical `compute_sig_hash(tx)` (`TXPARAM(0x08)`).
    pub fn compute_sig_hash(&self) -> Result<[u8; 32], InteropError> {
        Ok(Keccak256::digest(self.encode_signing_preimage()?).into())
    }

    /// Ordered `keccak256(frame.data[64..])` digests for all `mode == PROOF` frames.
    pub fn proof_digests(&self) -> Result<Vec<[u8; 32]>, InteropError> {
        let mut out = Vec::new();
        for f in &self.frames {
            if f.mode == FRAME_MODE_PROOF {
                if f.data.len() < 64 {
                    return Err(InteropError::InvalidEnvelope(
                        "PROOF frame shorter than 64-byte claim".to_string(),
                    ));
                }
                out.push(Keccak256::digest(&f.data[64..]).into());
            }
        }
        Ok(out)
    }

    /// Canonical EIP-8141 `witness_hash = keccak256(concat(proof_digests))`.
    pub fn witness_hash(&self) -> Result<[u8; 32], InteropError> {
        let digests = self.proof_digests()?;
        let mut h = Keccak256::new();
        for d in digests {
            h.update(d);
        }
        Ok(h.finalize().into())
    }

    /// Canonical EIP-8141 + EIP-8250 identifying hash: `keccak256(0x06 || rlp([sig_hash, witness_hash]))`.
    pub fn compute_tx_hash(&self) -> Result<[u8; 32], InteropError> {
        let sig_hash = self.compute_sig_hash()?;
        let witness_hash = self.witness_hash()?;
        let body = rlp_list(&[rlp_bytes(&sig_hash), rlp_bytes(&witness_hash)]);
        let mut pre = Vec::with_capacity(1 + body.len());
        pre.push(FRAME_TX_TYPE);
        pre.extend_from_slice(&body);
        Ok(Keccak256::digest(pre).into())
    }
}

// ---------------------------------------------------------------------------
// Part B: Byte-exact EIP-8272 (Recent Roots) & EIP-8141 Expiry Frame
// ---------------------------------------------------------------------------

/// `RECENT_ROOT_ENTRY_DOMAIN = keccak256("RECENT_ROOT_ENTRY")`.
pub fn eip8272_entry_domain() -> [u8; 32] {
    Keccak256::digest(b"RECENT_ROOT_ENTRY").into()
}

/// `RECENT_ROOT_STORAGE_DOMAIN = keccak256("RECENT_ROOT_STORAGE")`.
pub fn eip8272_storage_domain() -> [u8; 32] {
    Keccak256::digest(b"RECENT_ROOT_STORAGE").into()
}

/// `source_id = keccak256(source_address(20) || salt(32))`.
pub fn eip8272_source_id(source_address: &[u8; 20], salt: &[u8; 32]) -> [u8; 32] {
    let mut buf = [0u8; 52];
    buf[..20].copy_from_slice(source_address);
    buf[20..52].copy_from_slice(salt);
    Keccak256::digest(buf).into()
}

/// One 72-byte EIP-8272 recent root reference `(source_id, slot, root)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRootTuple {
    pub source_id: [u8; 32],
    pub slot: u64,
    pub root: [u8; 32],
}

impl RecentRootTuple {
    /// `entry_hash = keccak256(RECENT_ROOT_ENTRY_DOMAIN || source_id || uint64_be(slot) || root)`.
    pub fn entry_hash(&self) -> [u8; 32] {
        let mut h = Keccak256::new();
        h.update(eip8272_entry_domain());
        h.update(self.source_id);
        h.update(self.slot.to_be_bytes());
        h.update(self.root);
        h.finalize().into()
    }

    /// `storage_key = keccak256(RECENT_ROOT_STORAGE_DOMAIN || source_id || uint64_be(slot % 8192))`.
    pub fn storage_key(&self) -> [u8; 32] {
        let mut h = Keccak256::new();
        h.update(eip8272_storage_domain());
        h.update(self.source_id);
        h.update((self.slot % RECENT_ROOT_LENGTH).to_be_bytes());
        h.finalize().into()
    }

    /// Encodes the packed 72-byte tuple: `source_id(32) || uint64_be(slot)(8) || root(32)`.
    pub fn encode_72(&self) -> [u8; RECENT_ROOT_TUPLE_BYTES] {
        let mut out = [0u8; RECENT_ROOT_TUPLE_BYTES];
        out[..32].copy_from_slice(&self.source_id);
        out[32..40].copy_from_slice(&self.slot.to_be_bytes());
        out[40..72].copy_from_slice(&self.root);
        out
    }

    /// Decodes a packed 72-byte tuple.
    pub fn decode_72(raw: &[u8]) -> Result<Self, InteropError> {
        if raw.len() != RECENT_ROOT_TUPLE_BYTES {
            return Err(InteropError::InvalidEnvelope(format!(
                "EIP-8272 tuple length {} != {RECENT_ROOT_TUPLE_BYTES}",
                raw.len()
            )));
        }
        Ok(Self {
            source_id: raw[..32].try_into().unwrap(),
            slot: u64::from_be_bytes(raw[32..40].try_into().unwrap()),
            root: raw[40..72].try_into().unwrap(),
        })
    }

    /// Checks normative EIP-8272 slot window: `slot < current_slot && current_slot - slot <= 8191`.
    pub fn validate_slot_window(&self, current_slot: u64) -> Result<(), InteropError> {
        if self.slot >= current_slot {
            return Err(InteropError::VerifierPrecheckFailed(format!(
                "EIP-8272 tuple slot {} must be strictly before current_slot {current_slot}",
                self.slot
            )));
        }
        let age = current_slot - self.slot;
        if age > RECENT_ROOT_USABLE_WINDOW {
            return Err(InteropError::VerifierPrecheckFailed(format!(
                "EIP-8272 tuple age {age} exceeds RECENT_ROOT_USABLE_WINDOW ({RECENT_ROOT_USABLE_WINDOW})"
            )));
        }
        Ok(())
    }
}

/// Encodes EIP-8272 64-byte write calldata: `salt(32) || root(32)`.
pub fn eip8272_encode_write_calldata(salt: &[u8; 32], root: &[u8; 32]) -> [u8; 64] {
    let mut out = [0u8; RECENT_ROOT_WRITE_BYTES];
    out[..32].copy_from_slice(salt);
    out[32..64].copy_from_slice(root);
    out
}

/// Encodes `1..=16` EIP-8272 validation tuples into `n * 72`-byte calldata.
pub fn eip8272_encode_verify_calldata(tuples: &[RecentRootTuple]) -> Result<Vec<u8>, InteropError> {
    if tuples.is_empty() || tuples.len() > MAX_RECENT_ROOT_REFERENCES {
        return Err(InteropError::InvalidEnvelope(format!(
            "EIP-8272 requires 1..={MAX_RECENT_ROOT_REFERENCES} tuples, got {}",
            tuples.len()
        )));
    }
    let mut out = Vec::with_capacity(tuples.len() * RECENT_ROOT_TUPLE_BYTES);
    for t in tuples {
        out.extend_from_slice(&t.encode_72());
    }
    Ok(out)
}

/// Decodes EIP-8272 validation calldata, rejecting empty, unaligned, or >16-tuple inputs.
pub fn eip8272_decode_verify_calldata(data: &[u8]) -> Result<Vec<RecentRootTuple>, InteropError> {
    if data.is_empty() || data.len() % RECENT_ROOT_TUPLE_BYTES != 0 {
        return Err(InteropError::InvalidEnvelope(format!(
            "EIP-8272 validation data length {} must be a nonzero multiple of {RECENT_ROOT_TUPLE_BYTES}",
            data.len()
        )));
    }
    let count = data.len() / RECENT_ROOT_TUPLE_BYTES;
    if count > MAX_RECENT_ROOT_REFERENCES {
        return Err(InteropError::InvalidEnvelope(format!(
            "EIP-8272 tuple count {count} exceeds MAX_RECENT_ROOT_REFERENCES ({MAX_RECENT_ROOT_REFERENCES})"
        )));
    }
    data.chunks_exact(RECENT_ROOT_TUPLE_BYTES)
        .map(RecentRootTuple::decode_72)
        .collect()
}

/// Builds a canonical EIP-8272 `recent_root_verify` frame.
pub fn eip8272_recent_root_frame(
    tuples: &[RecentRootTuple],
    execution_gas_limit: u64,
) -> Result<Eip8250Frame, InteropError> {
    if execution_gas_limit == 0 {
        return Err(InteropError::InvalidEnvelope(
            "recent_root_verify execution_gas_limit must be non-zero".to_string(),
        ));
    }
    Ok(Eip8250Frame {
        mode: FRAME_MODE_VERIFY,
        flags: APPROVE_NONE,
        target: Some(RECENT_ROOT_ADDR),
        execution_gas_limit,
        state_gas_limit: 0,
        value_wei: 0,
        data: eip8272_encode_verify_calldata(tuples)?,
    })
}

/// Validates a canonical EIP-8272 `recent_root_verify` frame shape and optional slot window.
pub fn eip8272_validate_recent_root_frame(
    frame: &Eip8250Frame,
    current_slot: Option<u64>,
) -> Result<Vec<RecentRootTuple>, InteropError> {
    if frame.mode != FRAME_MODE_VERIFY
        || frame.target != Some(RECENT_ROOT_ADDR)
        || frame.flags != APPROVE_NONE
        || frame.value_wei != 0
        || frame.state_gas_limit != 0
    {
        return Err(InteropError::VerifierPrecheckFailed(
            "recent_root_verify frame violates EIP-8272 canonical shape".to_string(),
        ));
    }
    let tuples = eip8272_decode_verify_calldata(&frame.data)?;
    if let Some(slot_now) = current_slot {
        for t in &tuples {
            t.validate_slot_window(slot_now)?;
        }
    }
    Ok(tuples)
}

/// Builds an EIP-8141 canonical `expiry_verify` frame (`8`-byte BE `frame_expiry`).
pub fn eip8141_expiry_verify_frame(frame_expiry: u64, execution_gas_limit: u64) -> Eip8250Frame {
    Eip8250Frame {
        mode: FRAME_MODE_VERIFY,
        flags: APPROVE_NONE,
        target: Some(EXPIRY_VERIFIER_ADDR),
        execution_gas_limit,
        state_gas_limit: 0,
        value_wei: 0,
        data: frame_expiry.to_be_bytes().to_vec(),
    }
}

/// Validates an EIP-8141 canonical `expiry_verify` frame and returns `frame_expiry`.
pub fn eip8141_validate_expiry_frame(frame: &Eip8250Frame) -> Result<u64, InteropError> {
    if frame.mode != FRAME_MODE_VERIFY
        || frame.target != Some(EXPIRY_VERIFIER_ADDR)
        || frame.flags != APPROVE_NONE
        || frame.value_wei != 0
        || frame.state_gas_limit != 0
        || frame.data.len() != EXPIRY_DATA_LENGTH
    {
        return Err(InteropError::VerifierPrecheckFailed(
            "expiry_verify frame violates EIP-8141 canonical shape".to_string(),
        ));
    }
    Ok(u64::from_be_bytes(frame.data.as_slice().try_into().unwrap()))
}

// ---------------------------------------------------------------------------
// Part C: EIP-8182 Draft (da5347cd) 6-Frame Private Spend Builder & Validator
// ---------------------------------------------------------------------------

/// Combined EIP-8182 §2 state root preimage: `(noteRoot, accountRoot, publishedTimestamp)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8182StateRootPreimage {
    pub note_root: [u8; 32],
    pub account_root: [u8; 32],
    pub published_timestamp: u64,
}

impl Eip8182StateRootPreimage {
    /// Provisional domain-separated Keccak-256 commitment (`draft-v0`, pending EIP-8182 literal freeze).
    pub fn provisional_state_root(&self) -> [u8; 32] {
        let mut h = Keccak256::new();
        h.update(b"eip8182/state-root/draft-v0");
        h.update(self.note_root);
        h.update(self.account_root);
        h.update(self.published_timestamp.to_be_bytes());
        h.finalize().into()
    }
}

/// EIP-8182 §3.2 public withdrawal leg (`token == 0` for ETH; `amount < 2^248`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8182PublicWithdrawal {
    pub token_address: [u8; 20],
    pub recipient_address: [u8; 20],
    /// Big-endian 256-bit amount; top byte MUST be `0` (`amount < 2^248`).
    pub amount_be: [u8; 32],
}

impl Eip8182PublicWithdrawal {
    pub fn eth(recipient_address: [u8; 20], amount_wei: u128) -> Self {
        let mut amount_be = [0u8; 32];
        amount_be[16..32].copy_from_slice(&amount_wei.to_be_bytes());
        Self { token_address: [0u8; 20], recipient_address, amount_be }
    }

    pub fn is_zero_amount(&self) -> bool {
        self.amount_be.iter().all(|&b| b == 0)
    }

    /// Enforces EIP-8182 §3.1/§3.2 withdrawal invariants.
    pub fn validate(&self) -> Result<(), InteropError> {
        if self.amount_be[0] != 0 {
            return Err(InteropError::InvalidEnvelope(
                "EIP-8182 public withdrawal amount must be strictly below 2^248".to_string(),
            ));
        }
        let recipient_zero = self.recipient_address.iter().all(|&b| b == 0);
        let token_zero = self.token_address.iter().all(|&b| b == 0);
        if self.is_zero_amount() {
            if !recipient_zero || !token_zero {
                return Err(InteropError::InvalidEnvelope(
                    "EIP-8182 requires zero token and recipient when publicAmountOut == 0"
                        .to_string(),
                ));
            }
        } else if recipient_zero {
            return Err(InteropError::InvalidEnvelope(
                "EIP-8182 requires nonzero publicRecipientAddress when publicAmountOut > 0"
                    .to_string(),
            ));
        }
        Ok(())
    }
}

/// Optional trailing zero-value `DEFAULT` frame (Frame `5+`, e.g., `claim()` or DeFi call).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8182TrailingFrame {
    pub target: [u8; 20],
    pub flags: u8,
    pub execution_gas_limit: u64,
    pub state_gas_limit: u64,
    pub data: Vec<u8>,
}

/// Full input parameters to construct an experimental EIP-8182 §5.2 spend frame transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Eip8182SpendParams {
    pub spec: SpecFingerprint,
    pub shielded_pool: [u8; 20],
    pub pool_source_salt: [u8; 32],
    pub recent_root_slot: u64,
    pub state_root_preimage: Eip8182StateRootPreimage,
    pub frame_expiry: u64,
    pub valid_until: u64,
    pub max_root_age_secs: u64,
    pub nullifiers: [[u8; 32]; EIP8182_NOTE_ARITY],
    pub output_note_bodies: [[u8; 32]; EIP8182_NOTE_ARITY],
    pub public_withdrawal: Eip8182PublicWithdrawal,
    /// Fixed, nonrefundable shielded ETH gas debit (`publicGasFee >= max_tx_fee_wei`).
    pub public_gas_fee_wei: u128,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    /// Transaction-level `tx.max_fee` upper bound checked against `public_gas_fee_wei`.
    pub max_tx_fee_wei: u128,
    /// Opaque wallet-layer encrypted note delivery bytes (bound via `keccak256`).
    pub delivery_data: Vec<u8>,
    pub pool_verify_calldata: Vec<u8>,
    pub pool_settle_calldata: Vec<u8>,
    pub pcs_dependencies: Vec<DependencyTriple>,
    pub expiry_verify_gas: u64,
    pub recent_root_verify_gas: u64,
    pub pool_verify_gas: u64,
    pub pool_verify_state_gas: u64,
    pub pool_settle_exec_gas: u64,
    pub pool_settle_state_gas: u64,
    pub trailing_default_frames: Vec<Eip8182TrailingFrame>,
}

/// Validation context supplied by the wallet / local verifier when checking an EIP-8182 spend tx.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Eip8182ValidationContext {
    pub spec: SpecFingerprint,
    pub shielded_pool: [u8; 20],
    pub pool_source_salt: [u8; 32],
    pub state_root_preimage: Eip8182StateRootPreimage,
    pub valid_until: u64,
    pub max_root_age_secs: u64,
    pub public_withdrawal: Eip8182PublicWithdrawal,
    pub public_gas_fee_wei: u128,
    pub max_tx_fee_wei: u128,
    /// Optional mempool/block `current_slot` for EIP-8272 window checks (`slot < current_slot`, age <= 8191).
    pub current_slot: Option<u64>,
}

/// Constructed EIP-8182 draft spend transaction with all derived protocol commitments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Eip8182SpendTx {
    pub tx: Eip8250FrameTx,
    pub raw_eip2718: Vec<u8>,
    pub tx_sig_hash: [u8; 32],
    pub tx_hash: [u8; 32],
    pub deps_hash: [u8; 32],
    pub delivery_hash: [u8; 32],
    pub envelope_hash: [u8; 32],
    pub recent_root_tuple: RecentRootTuple,
    pub nonce_gas: Eip8250NonceGasEstimate,
}

/// Result of fail-closed structural & grammar validation for an EIP-8182 draft spend tx.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Eip8182ValidatedSummary {
    pub tx_sig_hash: [u8; 32],
    pub tx_hash: [u8; 32],
    pub deps_hash: [u8; 32],
    pub envelope_hash: [u8; 32],
    pub nonce_keys_hash: [u8; 32],
    pub recent_root_storage_key: [u8; 32],
    pub recent_root_entry_hash: [u8; 32],
    pub frame_expiry: u64,
    pub validation_prefix_exec_gas: u64,
    pub validation_prefix_state_gas: u64,
    pub trailing_default_count: usize,
    /// Honest structural-only evidence (`EvidenceLevel::StructurallyValid`, `NonZkPrototypeGf192`).
    pub evidence: VerificationEvidence,
}

/// Computes provisional EIP-8182 §5.2 `envelopeHash` binding fees, expiry, frame count,
/// non-dependency frame limits, and trailing `DEFAULT` frames' `(target, flags, data)`.
pub fn compute_eip8182_envelope_hash(
    tx: &Eip8250FrameTx,
    frame_expiry: u64,
) -> Result<[u8; 32], InteropError> {
    if tx.frames.len() < 5 {
        return Err(InteropError::InvalidEnvelope(
            "EIP-8182 spend tx requires at least 5 frames (0..=4)".to_string(),
        ));
    }
    let mut h = Keccak256::new();
    h.update(b"eip8182/envelope-hash/draft-v0");
    h.update(tx.max_fee_per_gas.to_be_bytes());
    h.update(tx.max_priority_fee_per_gas.to_be_bytes());
    h.update(frame_expiry.to_be_bytes());
    h.update((tx.frames.len() as u32).to_be_bytes());
    for f in &tx.frames {
        if f.mode != DEP_VERIFY_FRAME_MODE {
            h.update([f.mode]);
            h.update(f.execution_gas_limit.to_be_bytes());
            h.update(f.state_gas_limit.to_be_bytes());
        }
    }
    for f in &tx.frames[5..] {
        h.update(f.target.unwrap_or([0u8; 20]));
        h.update([f.flags]);
        h.update((f.data.len() as u32).to_be_bytes());
        h.update(&f.data);
    }
    Ok(h.finalize().into())
}

/// Builds and self-validates a canonical 6-frame (`0..5+`) EIP-8182 draft private spend tx.
pub fn build_eip8182_spend_tx(params: &Eip8182SpendParams) -> Result<Eip8182SpendTx, InteropError> {
    if params.spec.dialect != ProtocolDialect::Eip8182Draft {
        return Err(InteropError::SpecMismatch {
            expected: "eip8182_draft".to_string(),
            actual: format!("{:?}", params.spec.dialect),
        });
    }
    params.public_withdrawal.validate()?;
    let nonce_keys = eip8250_single_use_nullifier_keys(&params.nullifiers)?;
    let nonce_gas = eip8250_nonce_gas(&nonce_keys, MAX_NONCE_SEQ)?;
    let pool_source_id = eip8272_source_id(&params.shielded_pool, &params.pool_source_salt);
    let recent_root_tuple = RecentRootTuple {
        source_id: pool_source_id,
        slot: params.recent_root_slot,
        root: params.state_root_preimage.provisional_state_root(),
    };
    let deps_hash = compute_deps_hash(params.spec.dialect, &params.pcs_dependencies)?;

    let mut frames = Vec::with_capacity(5 + params.trailing_default_frames.len());
    // Frame 0: expiry_verify
    frames.push(eip8141_expiry_verify_frame(
        params.frame_expiry,
        params.expiry_verify_gas,
    ));
    // Frame 1: recent_root_verify (1 tuple)
    frames.push(eip8272_recent_root_frame(
        &[recent_root_tuple],
        params.recent_root_verify_gas,
    )?);
    // Frame 2: pool_verify (VERIFY + APPROVE_EXECUTION_AND_PAYMENT)
    frames.push(Eip8250Frame {
        mode: FRAME_MODE_VERIFY,
        flags: APPROVE_EXECUTION_AND_PAYMENT,
        target: Some(params.shielded_pool),
        execution_gas_limit: params.pool_verify_gas,
        state_gas_limit: params.pool_verify_state_gas,
        value_wei: 0,
        data: params.pool_verify_calldata.clone(),
    });
    // Frame 3: pool_settle (ONLY SENDER frame, zero value, outside any atomic batch)
    frames.push(Eip8250Frame {
        mode: FRAME_MODE_SENDER,
        flags: APPROVE_NONE,
        target: Some(params.shielded_pool),
        execution_gas_limit: params.pool_settle_exec_gas,
        state_gas_limit: params.pool_settle_state_gas,
        value_wei: 0,
        data: params.pool_settle_calldata.clone(),
    });
    // Frame 4: dep_verify (EIP-8288 DEP_VERIFY_FRAME_MODE carrying leanPCS claims)
    frames.push(Eip8250Frame::dep_verify(&params.pcs_dependencies)?);
    // Frame 5+: optional zero-value DEFAULT frames
    for tf in &params.trailing_default_frames {
        frames.push(Eip8250Frame {
            mode: FRAME_MODE_DEFAULT,
            flags: tf.flags,
            target: Some(tf.target),
            execution_gas_limit: tf.execution_gas_limit,
            state_gas_limit: tf.state_gas_limit,
            value_wei: 0,
            data: tf.data.clone(),
        });
    }

    let tx = Eip8250FrameTx {
        chain_id: params.spec.chain_id,
        nonce_keys,
        nonce_seq: MAX_NONCE_SEQ,
        sender: params.shielded_pool,
        frames,
        max_fee_per_gas: params.max_fee_per_gas,
        max_priority_fee_per_gas: params.max_priority_fee_per_gas,
        blob_versioned_hashes: vec![],
    };

    let ctx = Eip8182ValidationContext {
        spec: params.spec.clone(),
        shielded_pool: params.shielded_pool,
        pool_source_salt: params.pool_source_salt,
        state_root_preimage: params.state_root_preimage,
        valid_until: params.valid_until,
        max_root_age_secs: params.max_root_age_secs,
        public_withdrawal: params.public_withdrawal,
        public_gas_fee_wei: params.public_gas_fee_wei,
        max_tx_fee_wei: params.max_tx_fee_wei,
        current_slot: None,
    };
    let validated = validate_eip8182_spend_tx(&tx, &ctx)?;
    let raw_eip2718 = tx.encode_eip2718()?;
    let delivery_hash: [u8; 32] = Keccak256::digest(&params.delivery_data).into();

    Ok(Eip8182SpendTx {
        tx,
        raw_eip2718,
        tx_sig_hash: validated.tx_sig_hash,
        tx_hash: validated.tx_hash,
        deps_hash,
        delivery_hash,
        envelope_hash: validated.envelope_hash,
        recent_root_tuple,
        nonce_gas,
    })
}

/// Fail-closed validator enforcing all EIP-8182 §5.2 frame-grammar, root-freshness,
/// EIP-8250 3-nullifier single-use, EIP-8272 recent-root, and public-mempool gas invariants.
pub fn validate_eip8182_spend_tx(
    tx: &Eip8250FrameTx,
    ctx: &Eip8182ValidationContext,
) -> Result<Eip8182ValidatedSummary, InteropError> {
    if ctx.spec.dialect != ProtocolDialect::Eip8182Draft {
        return Err(InteropError::SpecMismatch {
            expected: "eip8182_draft".to_string(),
            actual: format!("{:?}", ctx.spec.dialect),
        });
    }
    if tx.chain_id != ctx.spec.chain_id {
        return Err(InteropError::SpecMismatch {
            expected: format!("chain_id={}", ctx.spec.chain_id),
            actual: format!("chain_id={}", tx.chain_id),
        });
    }
    if !tx.blob_versioned_hashes.is_empty() {
        return Err(InteropError::InvalidEnvelope(
            "EIP-8182 spend transactions forbid blobs".to_string(),
        ));
    }
    if tx.sender != ctx.shielded_pool {
        return Err(InteropError::VerifierPrecheckFailed(
            "EIP-8182 tx.sender must equal SHIELDED_POOL_ADDRESS".to_string(),
        ));
    }
    if tx.nonce_seq != MAX_NONCE_SEQ || tx.nonce_keys.len() != EIP8182_NOTE_ARITY {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 requires {EIP8182_NOTE_ARITY} single-use EIP-8250 nullifier keys with nonce_seq == MAX_NONCE_SEQ"
        )));
    }
    eip8250_validate_nonce_set(&tx.nonce_keys, tx.nonce_seq)?;
    ctx.public_withdrawal.validate()?;
    if ctx.public_gas_fee_wei < ctx.max_tx_fee_wei {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 publicGasFee ({}) < tx.max_fee ({})",
            ctx.public_gas_fee_wei, ctx.max_tx_fee_wei
        )));
    }
    if tx.frames.len() < 5 {
        return Err(InteropError::InvalidEnvelope(
            "EIP-8182 spend tx requires frames 0..=4 (expiry, recent_root, pool_verify, pool_settle, dep_verify)"
                .to_string(),
        ));
    }

    // Frame 0: expiry_verify + root freshness bounds
    let frame_expiry = eip8141_validate_expiry_frame(&tx.frames[0])?;
    let pub_ts = ctx.state_root_preimage.published_timestamp;
    if frame_expiry < pub_ts {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 frameExpiry ({frame_expiry}) < publishedTimestamp ({pub_ts})"
        )));
    }
    if frame_expiry > ctx.valid_until {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 frameExpiry ({frame_expiry}) > signed validUntil ({})",
            ctx.valid_until
        )));
    }
    let max_expiry = pub_ts.saturating_add(ctx.max_root_age_secs);
    if frame_expiry > max_expiry {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 frameExpiry ({frame_expiry}) exceeds publishedTimestamp + MAX_ROOT_AGE ({max_expiry})"
        )));
    }

    // Frame 1: recent_root_verify (exact single pool tuple)
    let tuples = eip8272_validate_recent_root_frame(&tx.frames[1], ctx.current_slot)?;
    if tuples.len() != 1 {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 recent_root_verify must declare exactly 1 pool tuple, got {}",
            tuples.len()
        )));
    }
    let expected_source_id = eip8272_source_id(&ctx.shielded_pool, &ctx.pool_source_salt);
    let expected_state_root = ctx.state_root_preimage.provisional_state_root();
    if tuples[0].source_id != expected_source_id || tuples[0].root != expected_state_root {
        return Err(InteropError::VerifierPrecheckFailed(
            "EIP-8182 recent_root_verify tuple does not match pool source_id and stateRoot"
                .to_string(),
        ));
    }

    // Frame 2: pool_verify
    let f2 = &tx.frames[2];
    let f2_targets_pool = f2.target.is_none() || f2.target == Some(ctx.shielded_pool);
    let min_nullifier_state_gas = (EIP8182_NOTE_ARITY as u64) * KEYED_NONCE_FIRST_USE_STATE_GAS;
    if f2.mode != FRAME_MODE_VERIFY
        || !f2_targets_pool
        || f2.flags != APPROVE_EXECUTION_AND_PAYMENT
        || f2.value_wei != 0
        || f2.state_gas_limit < min_nullifier_state_gas
    {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 pool_verify frame invalid (requires VERIFY on pool, flags=0x03, value=0, state_gas>={min_nullifier_state_gas})"
        )));
    }

    // Validation-prefix gas caps (EIP-8141 MAX_VERIFY_GAS & MAX_VERIFY_STATE_GAS)
    let prefix_exec = tx.frames[0]
        .execution_gas_limit
        .saturating_add(tx.frames[1].execution_gas_limit)
        .saturating_add(f2.execution_gas_limit);
    let prefix_state = tx.frames[0]
        .state_gas_limit
        .saturating_add(tx.frames[1].state_gas_limit)
        .saturating_add(f2.state_gas_limit);
    if prefix_exec > MAX_VERIFY_GAS {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "validation prefix execution gas {prefix_exec} exceeds MAX_VERIFY_GAS ({MAX_VERIFY_GAS})"
        )));
    }
    if prefix_state > MAX_VERIFY_STATE_GAS {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "validation prefix state gas {prefix_state} exceeds MAX_VERIFY_STATE_GAS ({MAX_VERIFY_STATE_GAS})"
        )));
    }

    // Frame 3: pool_settle (ONLY SENDER frame in the entire tx; outside any atomic batch)
    let f3 = &tx.frames[3];
    let f3_targets_pool = f3.target.is_none() || f3.target == Some(ctx.shielded_pool);
    if f3.mode != FRAME_MODE_SENDER
        || !f3_targets_pool
        || (f3.flags & ATOMIC_BATCH_FLAG) != 0
        || f3.flags != APPROVE_NONE
        || f3.value_wei != 0
        || f3.execution_gas_limit == 0
    {
        return Err(InteropError::VerifierPrecheckFailed(
            "EIP-8182 pool_settle must be non-batched zero-value SENDER frame targeting ShieldedPool"
                .to_string(),
        ));
    }

    // Frame 4: dep_verify (EIP-8288 leanPCS claims)
    let f4 = &tx.frames[4];
    if f4.mode != DEP_VERIFY_FRAME_MODE
        || f4.flags != APPROVE_NONE
        || f4.target.is_some()
        || f4.value_wei != 0
        || f4.state_gas_limit != 0
        || f4.data.is_empty()
        || f4.data.len() % DEPENDENCY_TRIPLE_LEN != 0
    {
        return Err(InteropError::VerifierPrecheckFailed(
            "EIP-8182 dep_verify frame violates EIP-8288 DEP_VERIFY_FRAME_MODE layout".to_string(),
        ));
    }
    let dep_count = f4.data.len() / DEPENDENCY_TRIPLE_LEN;
    if dep_count > usize::from(ctx.spec.max_statements_per_tx) {
        return Err(InteropError::VerifierPrecheckFailed(format!(
            "EIP-8182 dep_verify claim count {dep_count} exceeds max_statements_per_tx ({})",
            ctx.spec.max_statements_per_tx
        )));
    }
    let mut triples = Vec::with_capacity(dep_count);
    for chunk in f4.data.chunks_exact(DEPENDENCY_TRIPLE_LEN) {
        if !chunk[..31].iter().all(|&b| b == 0) {
            return Err(InteropError::InvalidEnvelope(
                "EIP-8288 triple missing 31-byte zero prefix".to_string(),
            ));
        }
        let scheme = chunk[31];
        if scheme != ctx.spec.proof_scheme {
            return Err(InteropError::VerifierPrecheckFailed(format!(
                "EIP-8182 dep_verify scheme 0x{scheme:02x} != expected proof_scheme 0x{:02x}",
                ctx.spec.proof_scheme
            )));
        }
        triples.push(DependencyTriple {
            scheme,
            data_hash: chunk[32..64].try_into().unwrap(),
            verification_key_hash: chunk[64..96].try_into().unwrap(),
        });
    }
    let deps_hash = compute_deps_hash(ctx.spec.dialect, &triples)?;

    // Frame 5+: ONLY zero-value DEFAULT frames (no extra SENDER/VERIFY/DEP_VERIFY/PROOF frames)
    for (idx, f) in tx.frames[5..].iter().enumerate() {
        if f.mode != FRAME_MODE_DEFAULT || f.value_wei != 0 {
            return Err(InteropError::VerifierPrecheckFailed(format!(
                "EIP-8182 trailing frame {} must be zero-value DEFAULT (got mode={}, value={})",
                5 + idx,
                f.mode,
                f.value_wei
            )));
        }
    }

    let tx_sig_hash = tx.compute_sig_hash()?;
    let tx_hash = tx.compute_tx_hash()?;
    let envelope_hash = compute_eip8182_envelope_hash(tx, frame_expiry)?;
    let nonce_keys_hash = eip8250_nonce_keys_hash(&tx.nonce_keys)?;
    let spec_digest_hex = format!("0x{}", hex::encode(ctx.spec.canonical_digest()));
    let hiding = HidingAttestation::new(
        HidingMode::NonZkPrototypeGf192,
        "eip8182-draft-grammar-validator",
        "da5347cd",
        None,
    );
    let evidence = VerificationEvidence::new(
        EvidenceLevel::StructurallyValid,
        spec_digest_hex,
        format!("0x{}", hex::encode(tx_sig_hash)),
        hiding,
        "EIP-8182/8250/8272 frame grammar & static invariants checked (no ZK proof verified)",
    );

    Ok(Eip8182ValidatedSummary {
        tx_sig_hash,
        tx_hash,
        deps_hash,
        envelope_hash,
        nonce_keys_hash,
        recent_root_storage_key: tuples[0].storage_key(),
        recent_root_entry_hash: tuples[0].entry_hash(),
        frame_expiry,
        validation_prefix_exec_gas: prefix_exec,
        validation_prefix_state_gas: prefix_state,
        trailing_default_count: tx.frames.len() - 5,
        evidence,
    })
}

/// Verifies clear-signing intent binding and zero raw-witness egress for an EIP-8182 spend tx.
///
/// Per EIP-8182 Rationale ("Bounded Root Age and Fixed Fees"), wallets SHOULD display
/// `publicGasFee` as the actual fee debited (`intent.max_network_fee_wei`).
pub fn verify_eip8182_clear_signing(
    intent: &HumanReadableIntent,
    spend: &Eip8182SpendTx,
    ctx: &Eip8182ValidationContext,
    forbidden_raw_witnesses: &[&[u8]],
) -> Result<[u8; 32], InteropError> {
    if intent.chain_id != spend.tx.chain_id {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed chain_id {} != tx chain_id {}",
            intent.chain_id, spend.tx.chain_id
        )));
    }
    if intent.protocol_profile_id != ctx.spec.profile_id {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed profile {} != {}",
            intent.protocol_profile_id, ctx.spec.profile_id
        )));
    }
    let reviewed_fee = intent.max_network_fee_wei.trim().parse::<u128>().map_err(|_| {
        InteropError::ReviewMutationDetected("malformed max_network_fee_wei".to_string())
    })?;
    if reviewed_fee != ctx.public_gas_fee_wei {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed publicGasFee ({reviewed_fee}) != spend public_gas_fee_wei ({})",
            ctx.public_gas_fee_wei
        )));
    }
    if !ctx.public_withdrawal.is_zero_amount() {
        let expected_recipient = format!("0x{}", hex::encode(ctx.public_withdrawal.recipient_address));
        if !intent
            .recipient_display
            .trim()
            .eq_ignore_ascii_case(&expected_recipient)
        {
            return Err(InteropError::ReviewMutationDetected(format!(
                "reviewed withdrawal recipient {} != {expected_recipient}",
                intent.recipient_display
            )));
        }
    }
    assert_zero_witness_egress(&spend.raw_eip2718, forbidden_raw_witnesses)?;
    Ok(crate::clear_sign::compute_local_clear_signing_digest(
        intent,
        &spend.tx_sig_hash,
    ))
}
