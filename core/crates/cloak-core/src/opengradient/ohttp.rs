//! Pure-Rust RFC 9180 Base HPKE + RFC 9458 Oblivious HTTP + draft-ietf-ohai-chunked-ohttp-08.
//!
//! Fixed ciphersuite matching OpenGradient's `tee-gateway` and `opengradient-ohttp`:
//! - KEM:  DHKEM(X25519, HKDF-SHA256) (`0x0020`)
//! - KDF:  HKDF-SHA256                (`0x0001`)
//! - AEAD: ChaCha20-Poly1305          (`0x0003`)

use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::{Aead, Payload}};
use ring::{agreement, hmac, rand::SystemRandom};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::OpenGradientError;

pub const KEY_CONFIG_ID: u8 = 0x01;
pub const KEM_ID_X25519: u16 = 0x0020;
pub const KDF_ID_HKDF_SHA256: u16 = 0x0001;
pub const AEAD_ID_CHACHA20_POLY1305: u16 = 0x0003;

const NK: usize = 32;
const NN: usize = 12;

const HPKE_VERSION: &[u8] = b"HPKE-v1";
const SUITE_ID_KEM: &[u8] = b"KEM\x00\x20";
const SUITE_ID_HPKE: &[u8] = b"HPKE\x00\x20\x00\x01\x00\x03";

const LABEL_REQUEST: &[u8] = b"message/bhttp request";
const LABEL_RESPONSE: &[u8] = b"message/bhttp response";
const LABEL_CHUNKED_RESPONSE: &[u8] = b"message/bhttp chunked response";

pub const OHTTP_REQUEST_MEDIA_TYPE: &str = "message/ohttp-req";
pub const OHTTP_RESPONSE_MEDIA_TYPE: &str = "message/ohttp-res";
pub const OHTTP_CHUNKED_RESPONSE_MEDIA_TYPE: &str = "message/ohttp-chunked-res";

pub fn header_bytes(key_id: u8) -> [u8; 7] {
    let mut out = [0u8; 7];
    out[0] = key_id;
    out[1..3].copy_from_slice(&KEM_ID_X25519.to_be_bytes());
    out[3..5].copy_from_slice(&KDF_ID_HKDF_SHA256.to_be_bytes());
    out[5..7].copy_from_slice(&AEAD_ID_CHACHA20_POLY1305.to_be_bytes());
    out
}

fn to_array<const N: usize>(slice: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(slice);
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    to_array(hmac::sign(&k, data).as_ref())
}

fn hkdf_expand_sha256(prk: &[u8; 32], info: &[u8], out_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_len);
    let mut prev: Vec<u8> = Vec::new();
    let mut counter: u8 = 1;
    while out.len() < out_len {
        let mut msg = Vec::with_capacity(prev.len() + info.len() + 1);
        msg.extend_from_slice(&prev);
        msg.extend_from_slice(info);
        msg.push(counter);
        let t = hmac_sha256(prk, &msg);
        prev = t.to_vec();
        let take = (out_len - out.len()).min(32);
        out.extend_from_slice(&t[..take]);
        counter = counter.wrapping_add(1);
    }
    out
}

fn concat_bytes(parts: &[&[u8]]) -> Vec<u8> {
    let total = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(total);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn labeled_extract(salt: &[u8], label: &[u8], ikm: &[u8], suite_id: &[u8]) -> [u8; 32] {
    hmac_sha256(salt, &concat_bytes(&[HPKE_VERSION, suite_id, label, ikm]))
}

fn labeled_expand(prk: &[u8; 32], label: &[u8], info: &[u8], out_len: usize, suite_id: &[u8]) -> Vec<u8> {
    let len_be = (out_len as u16).to_be_bytes();
    hkdf_expand_sha256(prk, &concat_bytes(&[&len_be, HPKE_VERSION, suite_id, label, info]), out_len)
}

fn key_schedule_base(shared_secret: &[u8; 32], info: &[u8]) -> ([u8; NK], [u8; NN], [u8; 32]) {
    let psk_id_hash = labeled_extract(b"", b"psk_id_hash", b"", SUITE_ID_HPKE);
    let info_hash = labeled_extract(b"", b"info_hash", info, SUITE_ID_HPKE);
    let ks_ctx = concat_bytes(&[&[0x00], &psk_id_hash, &info_hash]); // HPKE Base mode

    let secret = labeled_extract(shared_secret, b"secret", b"", SUITE_ID_HPKE);
    (
        to_array(&labeled_expand(&secret, b"key", &ks_ctx, NK, SUITE_ID_HPKE)),
        to_array(&labeled_expand(&secret, b"base_nonce", &ks_ctx, NN, SUITE_ID_HPKE)),
        to_array(&labeled_expand(&secret, b"exp", &ks_ctx, 32, SUITE_ID_HPKE)),
    )
}

fn hpke_export(exporter_secret: &[u8; 32], context: &[u8]) -> [u8; 32] {
    to_array(&labeled_expand(exporter_secret, b"sec", context, 32, SUITE_ID_HPKE))
}

fn derive_dhkem_shared_secret(dh: &[u8], enc: &[u8], pk_r: &[u8]) -> [u8; 32] {
    let kem_ctx = concat_bytes(&[enc, pk_r]);
    let eae_prk = labeled_extract(b"", b"eae_prk", dh, SUITE_ID_KEM);
    to_array(&labeled_expand(&eae_prk, b"shared_secret", &kem_ctx, 32, SUITE_ID_KEM))
}

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct EncapsulatedRequest {
    #[zeroize(skip)]
    pub wire: Vec<u8>,
    pub enc: [u8; 32],
    pub response_secret: [u8; 32],
    pub chunked_response_secret: [u8; 32],
}

/// Encapsulates `plaintext` to a TEE's raw 32-byte X25519 public key per RFC 9458.
pub fn encapsulate_request(
    recipient_pk_raw: &[u8],
    plaintext: &[u8],
    key_id: u8,
) -> Result<EncapsulatedRequest, OpenGradientError> {
    if recipient_pk_raw.len() != 32 {
        return Err(OpenGradientError::Crypto("X25519 recipient public key must be 32 bytes".into()));
    }
    let rng = SystemRandom::new();
    let eph_sk = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng)
        .map_err(|_| OpenGradientError::Crypto("X25519 ephemeral key generation failed".into()))?;
    let eph_pk = eph_sk
        .compute_public_key()
        .map_err(|_| OpenGradientError::Crypto("X25519 public key computation failed".into()))?;
    let enc: [u8; 32] = to_array(eph_pk.as_ref());

    let peer_pk = agreement::UnparsedPublicKey::new(&agreement::X25519, recipient_pk_raw);
    let shared_secret = agreement::agree_ephemeral(eph_sk, &peer_pk, |dh| {
        derive_dhkem_shared_secret(dh, &enc, recipient_pk_raw)
    })
    .map_err(|_| OpenGradientError::Crypto("X25519 DH agreement failed".into()))?;

    encapsulate_with_shared_secret(enc, shared_secret, plaintext, key_id)
}

pub(crate) fn encapsulate_with_shared_secret(
    enc: [u8; 32],
    shared_secret: [u8; 32],
    plaintext: &[u8],
    key_id: u8,
) -> Result<EncapsulatedRequest, OpenGradientError> {
    let hdr = header_bytes(key_id);
    let info = concat_bytes(&[LABEL_REQUEST, &[0x00], &hdr]);

    let (mut key, base_nonce, mut exporter_secret) = key_schedule_base(&shared_secret, &info);
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|_| OpenGradientError::Crypto("invalid ChaCha20 key".into()))?;
    let ciphertext = cipher
        .encrypt((&base_nonce).into(), Payload { msg: plaintext, aad: b"" })
        .map_err(|_| OpenGradientError::Crypto("OHTTP request AEAD encryption failed".into()))?;

    let response_secret = hpke_export(&exporter_secret, LABEL_RESPONSE);
    let chunked_response_secret = hpke_export(&exporter_secret, LABEL_CHUNKED_RESPONSE);
    key.zeroize();
    exporter_secret.zeroize();

    let wire = concat_bytes(&[&hdr, &enc, &ciphertext]);
    Ok(EncapsulatedRequest { wire, enc, response_secret, chunked_response_secret })
}

fn open_response_cipher(
    response_secret: &[u8; 32],
    enc: &[u8; 32],
    response_nonce: &[u8],
) -> Result<(ChaCha20Poly1305, [u8; NN]), OpenGradientError> {
    let salt = concat_bytes(&[enc, response_nonce]);
    let prk = hmac_sha256(&salt, response_secret);
    let mut key: [u8; NK] = to_array(&hkdf_expand_sha256(&prk, b"key", NK));
    let nonce: [u8; NN] = to_array(&hkdf_expand_sha256(&prk, b"nonce", NN));
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|_| OpenGradientError::Crypto("invalid ChaCha20 response key".into()))?;
    key.zeroize();
    Ok((cipher, nonce))
}

/// Opens a single-shot RFC 9458 OHTTP response (`response_nonce(32) || ciphertext`).
pub fn decrypt_single_response(
    response_secret: &[u8; 32],
    enc: &[u8; 32],
    sealed: &[u8],
) -> Result<Vec<u8>, OpenGradientError> {
    if sealed.len() <= NK + 16 {
        return Err(OpenGradientError::Crypto("malformed or truncated single-shot OHTTP response".into()));
    }
    let (cipher, nonce) = open_response_cipher(response_secret, enc, &sealed[..NK])?;
    cipher
        .decrypt((&nonce).into(), Payload { msg: &sealed[NK..], aad: b"" })
        .map_err(|_| OpenGradientError::VerificationFailed("OHTTP single-shot AEAD tag authentication failed".into()))
}

fn decode_quic_varint(buf: &[u8], offset: usize) -> Option<(usize, usize)> {
    let first = *buf.get(offset)?;
    let len = 1usize << (first >> 6);
    if offset + len > buf.len() {
        return None;
    }
    let mut val = usize::from(first & 0x3F);
    for i in 1..len {
        val = (val << 8) | usize::from(buf[offset + i]);
    }
    Some((val, offset + len))
}

#[cfg(test)]
pub(crate) fn encode_quic_varint(value: usize) -> Vec<u8> {
    if value < (1 << 6) {
        vec![value as u8]
    } else if value < (1 << 14) {
        vec![0x40 | ((value >> 8) as u8), (value & 0xFF) as u8]
    } else {
        (0x8000_0000u32 | (value as u32)).to_be_bytes().to_vec()
    }
}

/// Opens a complete `draft-ietf-ohai-chunked-ohttp-08` response buffer (`verify_before_release`).
pub fn decrypt_chunked_response(
    chunked_response_secret: &[u8; 32],
    enc: &[u8; 32],
    sealed: &[u8],
) -> Result<Vec<u8>, OpenGradientError> {
    if sealed.len() <= NK {
        return Err(OpenGradientError::VerificationFailed("chunked OHTTP response ended before header".into()));
    }
    let (cipher, base_nonce) = open_response_cipher(chunked_response_secret, enc, &sealed[..NK])?;

    let mut pos = NK;
    let mut counter: u64 = 0;
    let mut out = Vec::new();
    let mut saw_final = false;

    while pos < sealed.len() {
        let Some((chunk_len, next_pos)) = decode_quic_varint(sealed, pos) else {
            return Err(OpenGradientError::VerificationFailed("truncated chunk length varint in OHTTP stream".into()));
        };
        let mut nonce = base_nonce;
        let ctr_bytes = counter.to_be_bytes();
        for i in 0..8 {
            nonce[4 + i] ^= ctr_bytes[i];
        }
        let (ct, aad, err_msg, next) = if chunk_len == 0 {
            (&sealed[next_pos..], &b"final"[..], "OHTTP final chunk failed AEAD authentication", sealed.len())
        } else {
            let end = next_pos
                .checked_add(chunk_len)
                .filter(|&e| e <= sealed.len())
                .ok_or_else(|| OpenGradientError::VerificationFailed("truncated chunk in OHTTP stream".into()))?;
            (&sealed[next_pos..end], &b""[..], "OHTTP stream chunk failed AEAD authentication", end)
        };
        let pt = cipher
            .decrypt((&nonce).into(), Payload { msg: ct, aad })
            .map_err(|_| OpenGradientError::VerificationFailed(err_msg.into()))?;
        out.extend_from_slice(&pt);
        if chunk_len == 0 {
            saw_final = true;
            break;
        }
        pos = next;
        counter = counter.saturating_add(1);
    }

    if !saw_final {
        return Err(OpenGradientError::VerificationFailed("chunked OHTTP response ended without final chunk".into()));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;

    pub fn encrypt_single_response_for_test(
        response_secret: &[u8; 32],
        enc: &[u8; 32],
        response_nonce: [u8; 32],
        plaintext: &[u8],
    ) -> Vec<u8> {
        let (cipher, nonce) = open_response_cipher(response_secret, enc, &response_nonce).unwrap();
        let ct = cipher.encrypt((&nonce).into(), Payload { msg: plaintext, aad: b"" }).unwrap();
        let mut out = response_nonce.to_vec();
        out.extend_from_slice(&ct);
        out
    }

    pub fn encrypt_chunked_response_for_test(
        chunked_secret: &[u8; 32],
        enc: &[u8; 32],
        response_nonce: [u8; 32],
        chunks: &[&[u8]],
        final_chunk: &[u8],
    ) -> Vec<u8> {
        let (cipher, base_nonce) = open_response_cipher(chunked_secret, enc, &response_nonce).unwrap();
        let mut out = response_nonce.to_vec();
        let mut counter: u64 = 0;
        for ch in chunks {
            let mut nonce = base_nonce;
            let ctr_bytes = counter.to_be_bytes();
            for i in 0..8 { nonce[4 + i] ^= ctr_bytes[i]; }
            let ct = cipher.encrypt((&nonce).into(), Payload { msg: ch, aad: b"" }).unwrap();
            out.extend_from_slice(&encode_quic_varint(ct.len()));
            out.extend_from_slice(&ct);
            counter += 1;
        }
        let mut nonce = base_nonce;
        let ctr_bytes = counter.to_be_bytes();
        for i in 0..8 { nonce[4 + i] ^= ctr_bytes[i]; }
        let ct = cipher.encrypt((&nonce).into(), Payload { msg: final_chunk, aad: b"final" }).unwrap();
        out.push(0x00);
        out.extend_from_slice(&ct);
        out
    }
}
