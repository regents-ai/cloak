//! NEAR AI Cloud E2EE v4 for Ed25519 and non-streaming chat, as specified in
//! nearai/inference-proxy's docs/e2ee.md. Seal the whole JSON body to the
//! attested key and retain the request's X25519 shared secret to open the
//! authenticated final reply.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::montgomery::MontgomeryPoint;
use hkdf::Hkdf;
use sha2::Sha256;

pub(crate) const CHAT_PATH: &str = "/v1/chat/completions";

const ED25519_SUITE_ID: u8 = 0x02;
const NON_STREAMING: u8 = 0;
const JSON_RESPONSE: u8 = 0x01;
const REQUEST_HEADER_LEN: usize = 1 + 8 + 16 + 4;
const REQUEST_BLOCK: usize = 256;
const RESPONSE_HEADER_LEN: usize = 4;
const RESPONSE_BLOCK: usize = 64;

/// A model's attested Ed25519 key in X25519 form.
pub(crate) struct SealKey(MontgomeryPoint);

impl SealKey {
    /// Accept only a point of the curve's prime-order subgroup.
    pub(crate) fn from_ed25519(key: &[u8; 32]) -> Option<Self> {
        let point = CompressedEdwardsY(*key).decompress()?;
        (!point.is_small_order() && point.is_torsion_free()).then(|| Self(point.to_montgomery()))
    }

    /// Return the encrypted request as wire hex and the state for its reply.
    pub(crate) fn seal_v4(
        &self,
        inner_json: &[u8],
        reply_public: [u8; 32],
        model: &str,
        unix_seconds: u64,
    ) -> Option<(String, ResponseKey)> {
        self.seal_v4_with_parts(
            inner_json,
            reply_public,
            model,
            unix_seconds,
            (crate::random()?, crate::random()?, crate::random()?),
        )
    }

    /// Explicit randomness also permits checking the published wire vectors.
    pub(crate) fn seal_v4_with_parts(
        &self,
        inner_json: &[u8],
        reply_public: [u8; 32],
        model: &str,
        unix_seconds: u64,
        (request_nonce, ephemeral_secret, aead_nonce): ([u8; 16], [u8; 32], [u8; 24]),
    ) -> Option<(String, ResponseKey)> {
        let shared = self.0.mul_clamped(ephemeral_secret);
        if shared.as_bytes() == &[0; 32] {
            return None;
        }

        let inner_len = u32::try_from(inner_json.len()).ok()?;
        let payload_end = REQUEST_HEADER_LEN.checked_add(inner_json.len())?;
        let padded_end = padded_len(payload_end, REQUEST_BLOCK)?;
        let mut frame = Vec::with_capacity(padded_end);
        frame.push(4);
        frame.extend_from_slice(&unix_seconds.to_be_bytes());
        frame.extend_from_slice(&request_nonce);
        frame.extend_from_slice(&inner_len.to_be_bytes());
        frame.extend_from_slice(inner_json);
        frame.resize(padded_end, 0);

        let aad = [
            b"nearai-e2ee-request-v4".as_slice(),
            &[ED25519_SUITE_ID],
            &reply_public,
            &[0],
            CHAT_PATH.as_bytes(),
            &[0],
            model.as_bytes(),
            &[0, NON_STREAMING],
        ]
        .concat();
        let cipher = cipher(&shared, None, b"ed25519_encryption")?;
        let sealed = cipher
            .encrypt(
                &XNonce::from(aead_nonce),
                Payload {
                    msg: &frame,
                    aad: &aad,
                },
            )
            .ok()?;
        let ephemeral_public = MontgomeryPoint::mul_base_clamped(ephemeral_secret);
        let wire = [ephemeral_public.as_bytes().as_slice(), &aead_nonce, &sealed].concat();
        Some((
            hex::encode(wire),
            ResponseKey {
                shared,
                reply_public,
                request_nonce,
            },
        ))
    }
}

/// Fresh Ed25519 key per request. In v4 the public half supplies authenticated
/// context while response decryption uses the original X25519 exchange.
pub(crate) struct ReplyKey(pub(crate) [u8; 32]);

impl ReplyKey {
    pub(crate) fn fresh() -> Option<Self> {
        crate::random().map(Self)
    }

    pub(crate) fn public(&self) -> [u8; 32] {
        EdwardsPoint::mul_base_clamped(self.0).compress().to_bytes()
    }
}

pub(crate) struct ResponseKey {
    shared: MontgomeryPoint,
    reply_public: [u8; 32],
    request_nonce: [u8; 16],
}

impl ResponseKey {
    /// Open only frame kind 1, sequence 0, marked final. The decoded bytes
    /// are the entire reply JSON. Outer routing fields carry no authority.
    pub(crate) fn open_v4(&self, sealed: &str) -> Option<Vec<u8>> {
        let wire = hex::decode(sealed).ok()?;
        let (salt, body) = wire.split_at_checked(16)?;
        let (nonce, ciphertext) = body.split_at_checked(24)?;
        let nonce: [u8; 24] = nonce.try_into().ok()?;

        let info = [
            b"nearai-e2ee-response-key-v4".as_slice(),
            &[ED25519_SUITE_ID],
            &self.reply_public,
            &[0],
            &self.request_nonce,
        ]
        .concat();
        let aad = [
            b"nearai-e2ee-response-v4".as_slice(),
            &[ED25519_SUITE_ID],
            &self.reply_public,
            &[0],
            &self.request_nonce,
            &[0],
            salt,
            &[0],
            CHAT_PATH.as_bytes(),
            &[0, NON_STREAMING, 0, JSON_RESPONSE, 0],
            &0u64.to_be_bytes(),
            &[1],
        ]
        .concat();
        let cipher = cipher(&self.shared, Some(salt), &info)?;
        let frame = cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .ok()?;

        let inner_len = u32::from_be_bytes(frame.get(..RESPONSE_HEADER_LEN)?.try_into().ok()?);
        let payload_end = RESPONSE_HEADER_LEN.checked_add(inner_len as usize)?;
        if frame.len() != padded_len(payload_end, RESPONSE_BLOCK)?
            || frame.get(payload_end..)?.iter().any(|&byte| byte != 0)
        {
            return None;
        }
        Some(frame.get(RESPONSE_HEADER_LEN..payload_end)?.to_vec())
    }
}

fn cipher(shared: &MontgomeryPoint, salt: Option<&[u8]>, info: &[u8]) -> Option<XChaCha20Poly1305> {
    let mut key = Key::default();
    Hkdf::<Sha256>::new(salt, shared.as_bytes())
        .expand(info, &mut key)
        .ok()?;
    Some(XChaCha20Poly1305::new(&key))
}

/// Padme with the extra v4 alignment. Both alignments are powers of two, so
/// rounding once to the larger one is equivalent to rounding to both.
fn padded_len(len: usize, block: usize) -> Option<usize> {
    let exponent = len.checked_ilog2()?;
    let significant_bits = u32::BITS - exponent.leading_zeros();
    let padme_block = 1usize << (exponent - significant_bits);
    len.checked_next_multiple_of(block.max(padme_block))
}
