//! NEAR AI Cloud's end-to-end encryption, version 3, for Ed25519 keys, as
//! NEAR's guide and `nearai/inference-proxy/docs/e2ee.md` document it. Each
//! request field is sealed on its own: X25519 with a fresh ephemeral key
//! against the recipient's Ed25519 key in its X25519 form, HKDF-SHA256 with
//! no salt and the info `ed25519_encryption`, then XChaCha20-Poly1305 with a
//! random 24-byte nonce and v3 request AAD authenticating the canonical
//! 32-byte Ed25519 reply public key and the exact field label:
//!
//! ```text
//! AAD = UTF8("nearai-e2ee-request-v3") || 0x02 || reply_public_key_32B
//!       || 0x00 || UTF8(field_label)
//! ```
//!
//! Responses are opened with the per-request reply key and empty AAD. A
//! sealed field travels as hex of the ephemeral public key (32 bytes), the
//! nonce (24) and the ciphertext with its tag. Nothing is copied from NEAR's
//! code; its published v3 vectors check this byte-for-byte in the gate check.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::montgomery::MontgomeryPoint;
use hkdf::Hkdf;
use sha2::Sha256;

/// What sealing adds to a field: the ephemeral key, the nonce and the tag.
const OVERHEAD: usize = 32 + 24 + 16;
/// Domain prefix for NEAR AI Cloud E2EE v3 request AAD (22 UTF-8 bytes).
const V3_DOMAIN: &[u8] = b"nearai-e2ee-request-v3";
/// Suite ID for Ed25519 + XChaCha20-Poly1305 in E2EE v3.
const ED25519_SUITE_ID: u8 = 0x02;

/// Builds the canonical E2EE v3 request AAD:
/// `UTF8("nearai-e2ee-request-v3") || 0x02 || reply_public_key_32B || 0x00 || UTF8(field_label)`
pub(crate) fn request_aad_v3(reply_public: &[u8; 32], field_label: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(V3_DOMAIN.len() + 1 + 32 + 1 + field_label.len());
    aad.extend_from_slice(V3_DOMAIN);
    aad.push(ED25519_SUITE_ID);
    aad.extend_from_slice(reply_public);
    aad.push(0x00);
    aad.extend_from_slice(field_label.as_bytes());
    aad
}

/// A key fields are sealed for: an Ed25519 key, checked to be a point of the
/// curve's prime-order subgroup, in its X25519 form.
pub(crate) struct SealKey(MontgomeryPoint);

impl SealKey {
    /// None for a key that is not such a point.
    pub(crate) fn from_ed25519(key: &[u8; 32]) -> Option<SealKey> {
        let point = CompressedEdwardsY(*key).decompress()?;
        (!point.is_small_order() && point.is_torsion_free()).then(|| SealKey(point.to_montgomery()))
    }

    /// `text` sealed under E2EE v3 for `field_label`, bound to `reply_public`,
    /// as hex; None only when there is no randomness.
    pub(crate) fn seal_v3(
        &self,
        text: &str,
        reply_public: &[u8; 32],
        field_label: &str,
    ) -> Option<String> {
        let ephemeral = crate::random::<32>()?;
        let nonce = crate::random::<24>()?;
        let aad = request_aad_v3(reply_public, field_label);
        self.seal_with_parts(text, ephemeral, nonce, &aad)
    }

    /// Response-style sealing (empty AAD) used only by offline gate tests
    /// (stand-in server replies and v2 compatibility fixtures). Production
    /// request code can only call [`SealKey::seal_v3`].
    #[cfg(test)]
    pub(crate) fn seal(&self, text: &str) -> Option<String> {
        let ephemeral = crate::random::<32>()?;
        let nonce = crate::random::<24>()?;
        self.seal_with_parts(text, ephemeral, nonce, b"")
    }

    /// Deterministic sealing for exact vector verification against NEAR's
    /// published `e2ee-v3.json` fixture.
    #[cfg(test)]
    pub(crate) fn seal_deterministic(
        &self,
        text: &str,
        ephemeral: [u8; 32],
        nonce: [u8; 24],
        aad: &[u8],
    ) -> Option<String> {
        self.seal_with_parts(text, ephemeral, nonce, aad)
    }

    fn seal_with_parts(
        &self,
        text: &str,
        ephemeral: [u8; 32],
        nonce: [u8; 24],
        aad: &[u8],
    ) -> Option<String> {
        let shared = self.0.mul_clamped(ephemeral);
        if shared.as_bytes() == &[0; 32] {
            return None;
        }
        let cipher = XChaCha20Poly1305::new(&derive(&shared));
        let sealed = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: text.as_bytes(),
                    aad,
                },
            )
            .ok()?;
        let mut out = Vec::with_capacity(OVERHEAD + text.len());
        out.extend_from_slice(MontgomeryPoint::mul_base_clamped(ephemeral).as_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Some(hex::encode(out))
    }
}

/// The client's key for one request's reply: 32 secret bytes, clamped into a
/// scalar when used. A new one is made for every request, and it is never
/// printed or kept.
pub(crate) struct ReplyKey(pub(crate) [u8; 32]);

impl ReplyKey {
    /// None only when there is no randomness.
    pub(crate) fn fresh() -> Option<ReplyKey> {
        crate::random().map(ReplyKey)
    }

    /// Its public half in Ed25519 form, as `X-Client-Pub-Key` carries it;
    /// NEAR seals the reply for its X25519 form.
    pub(crate) fn public(&self) -> [u8; 32] {
        EdwardsPoint::mul_base_clamped(self.0).compress().to_bytes()
    }

    /// A response field sealed for this key (empty AAD), opened; None when it
    /// does not open. NEAR sends an empty field as it is, so an empty string
    /// stays empty.
    pub(crate) fn open(&self, sealed: &str) -> Option<String> {
        if sealed.is_empty() {
            return Some(String::new());
        }
        self.open_with_aad(sealed, b"")
    }

    /// Opens a sealed field authenticating `aad`; None when authentication or
    /// UTF-8 decoding fails.
    pub(crate) fn open_with_aad(&self, sealed: &str, aad: &[u8]) -> Option<String> {
        let data = hex::decode(sealed).ok()?;
        if data.len() < OVERHEAD {
            return None;
        }
        let ephemeral: [u8; 32] = data[..32].try_into().ok()?;
        let shared = MontgomeryPoint(ephemeral).mul_clamped(self.0);
        if shared.as_bytes() == &[0; 32] {
            return None;
        }
        let nonce: [u8; 24] = data[32..56].try_into().ok()?;
        let text = XChaCha20Poly1305::new(&derive(&shared))
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &data[56..],
                    aad,
                },
            )
            .ok()?;
        String::from_utf8(text).ok()
    }
}

/// The field key: HKDF-SHA256 of the shared secret, no salt.
fn derive(shared: &MontgomeryPoint) -> Key {
    let mut key = Key::default();
    Hkdf::<Sha256>::new(None, shared.as_bytes())
        .expand(b"ed25519_encryption", &mut key)
        .expect("32 bytes is a length HKDF-SHA256 gives");
    key
}
