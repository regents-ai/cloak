//! Chutes SN64 (`https://llm.chutes.ai/v1`) provider adapter.
//!
//! Strictly separates:
//! 1. [`ChutesStandardHttpsHooks`]: ordinary HTTPS — NEVER claims client-side E2EE even when a
//!    TEE-labeled model is selected ([`CHUTES_STANDARD_HTTPS_WARNING`]).
//! 2. [`ChutesAttestedE2eeSession`]: pure-Rust pre-plaintext attestation verification gate +
//!    FIPS 203 ML-KEM-768 key encapsulation + ChaCha20-Poly1305 request & streaming SSE decryption,
//!    with ZERO fallback to ordinary HTTPS on any attestation/nonce/measurement/binding failure.

use std::collections::BTreeSet;
use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::{Aead, Payload}};
use chrono::{DateTime, Utc};
use fips203::{ml_kem_768, traits::{Encaps, SerDes}};
use rand::RngCore;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

pub const CHUTES_API_BASE: &str = "https://llm.chutes.ai/v1";
pub const CHUTES_STANDARD_HTTPS_WARNING: &str = "Standard HTTPS — selecting a TEE model here does NOT enable client-side encryption.";
pub const CHUTES_WINDOWS_UNSUPPORTED_NOTE: &str = "Chutes Attested E2EE is available on macOS and Linux; Windows is currently unsupported.";

#[derive(Debug, Clone, Default)]
pub struct ChutesStandardHttpsHooks;

impl OpenAiCompatHooks for ChutesStandardHttpsHooks {
    fn provider_id(&self) -> &'static str { "chutes" }
    fn base_url(&self) -> String { CHUTES_API_BASE.into() }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ChutesE2eeError {
    #[error("chutes attestation nonce mismatch or replay")] NonceMismatch,
    #[error("chutes attestation quote expired or future-dated")] QuoteStale,
    #[error("chutes attestation root key untrusted or signature invalid")] UntrustedAttestation,
    #[error("chutes enclave measurement digest is not in approved allowlist")] UnapprovedMeasurement,
    #[error("chutes attestation does not bind the supplied ML-KEM-768 public key")] KemKeyBindingMismatch,
    #[error("invalid ML-KEM-768 encapsulation key or KEM failure: {0}")] KemError(String),
    #[error("chutes E2EE AEAD encryption/decryption failed")] AeadFailed,
    #[error("chutes E2EE request encryption already consumed for this session (one-shot seq=0)")] RequestAlreadyEncrypted,
    #[error("chutes E2EE stream sequence error (expected {expected}, got {got})")] StreamSequenceMismatch { expected: u64, got: u64 },
}

impl From<ChutesE2eeError> for DoorFailure {
    fn from(err: ChutesE2eeError) -> Self {
        DoorFailure::new(StatusCode::BAD_GATEWAY, "chutes_attestation_failed",
            format!("Chutes Attested E2EE aborted before sending plaintext ({err}). Cloak will NOT fall back to standard HTTPS."))
    }
}

#[derive(Debug, Clone)]
pub struct ChutesAttestationPolicy {
    pub trusted_root_pubkeys_ed25519: Vec<[u8; 32]>,
    pub approved_measurements_sha256: BTreeSet<String>,
    pub max_quote_age_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ChutesAttestationBundle {
    pub nonce_hex: String,
    pub measurement_sha256: String,
    pub issued_at: DateTime<Utc>,
    pub root_pubkey_hex: String,
    pub quote_signature_hex: String,
    pub kem_ek_sha256: String,
    pub ml_kem_768_ek_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EncryptedE2eeRequest {
    pub nonce_hex: String,
    pub kem_ciphertext_b64: String,
    pub aead_nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EncryptedE2eeChunk {
    pub seq: u64,
    pub aead_nonce_b64: String,
    pub ciphertext_b64: String,
}

pub fn attestation_transcript(nonce_hex: &str, measurement_sha256: &str, issued_at: DateTime<Utc>, kem_ek_sha256: &str) -> Vec<u8> {
    format!("chutes-attestation-v1\n{nonce_hex}\n{}\n{}\n{}\n",
        measurement_sha256.to_ascii_lowercase(), issued_at.timestamp(), kem_ek_sha256.to_ascii_lowercase()).into_bytes()
}

pub fn fresh_challenge_nonce() -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

fn derive_session_key(shared_secret: &[u8], nonce_hex: &str, ek_sha256: &str) -> Zeroizing<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"chutes-e2ee-session-v1\0");
    h.update(shared_secret);
    h.update(nonce_hex.as_bytes());
    h.update(ek_sha256.as_bytes());
    Zeroizing::new(h.finalize().into())
}

fn stream_aad(nonce_hex: &str, measurement: &str, seq: u64) -> Vec<u8> {
    format!("chutes-e2ee-v1:{nonce_hex}:{}:{seq}", measurement.to_ascii_lowercase()).into_bytes()
}

/// Verified ML-KEM-768 + ChaCha20-Poly1305 session. Can ONLY be constructed after passing all
/// attestation checks — structurally impossible to encrypt or send plaintext before verification!
pub struct ChutesAttestedE2eeSession {
    nonce_hex: String,
    measurement: String,
    kem_ct_bytes: Vec<u8>,
    session_key: Zeroizing<[u8; 32]>,
    request_encrypted: bool,
    next_rx_seq: u64,
}

impl ChutesAttestedE2eeSession {
    /// Pre-plaintext verification gate: verifies fresh nonce, freshness window, trusted root
    /// Ed25519 signature over canonical transcript, approved measurement digest, and cryptographic
    /// binding to the exact ML-KEM-768 encapsulation key, then runs FIPS 203 ML-KEM-768 encapsulation.
    pub fn verify_and_establish(
        expected_nonce_hex: &str, bundle: &ChutesAttestationBundle, policy: &ChutesAttestationPolicy, now: DateTime<Utc>,
    ) -> Result<Self, ChutesE2eeError> {
        if expected_nonce_hex.len() < 32 || !cloak_core::constant_time_eq(expected_nonce_hex.as_bytes(), bundle.nonce_hex.as_bytes()) {
            return Err(ChutesE2eeError::NonceMismatch);
        }
        let age = (now - bundle.issued_at).num_seconds();
        if age < -30 || age > policy.max_quote_age_secs.max(1) { return Err(ChutesE2eeError::QuoteStale); }
        let root_pk = hex::decode(bundle.root_pubkey_hex.trim()).ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok()).ok_or(ChutesE2eeError::UntrustedAttestation)?;
        if !policy.trusted_root_pubkeys_ed25519.iter().any(|k| cloak_core::constant_time_eq(k, &root_pk)) {
            return Err(ChutesE2eeError::UntrustedAttestation);
        }
        let meas_l = bundle.measurement_sha256.trim().to_ascii_lowercase();
        if !policy.approved_measurements_sha256.contains(&meas_l) { return Err(ChutesE2eeError::UnapprovedMeasurement); }
        let ek_raw = B64.decode(bundle.ml_kem_768_ek_b64.trim()).map_err(|e| ChutesE2eeError::KemError(e.to_string()))?;
        let actual_ek_sha = hex::encode(Sha256::digest(&ek_raw));
        if !cloak_core::constant_time_eq(actual_ek_sha.as_bytes(), bundle.kem_ek_sha256.trim().to_ascii_lowercase().as_bytes()) {
            return Err(ChutesE2eeError::KemKeyBindingMismatch);
        }
        let sig = hex::decode(bundle.quote_signature_hex.trim()).map_err(|_| ChutesE2eeError::UntrustedAttestation)?;
        let msg = attestation_transcript(&bundle.nonce_hex, &meas_l, bundle.issued_at, &actual_ek_sha);
        UnparsedPublicKey::new(&ED25519, &root_pk).verify(&msg, &sig).map_err(|_| ChutesE2eeError::UntrustedAttestation)?;

        let ek_arr: [u8; ml_kem_768::EK_LEN] = ek_raw.try_into().map_err(|_| ChutesE2eeError::KemError("bad ML-KEM-768 EK length".into()))?;
        let ek = ml_kem_768::EncapsKey::try_from_bytes(ek_arr).map_err(|e| ChutesE2eeError::KemError(format!("{e:?}")))?;
        let (ssk, ct) = ek.try_encaps().map_err(|e| ChutesE2eeError::KemError(format!("{e:?}")))?;
        let session_key = derive_session_key(&ssk.into_bytes(), &bundle.nonce_hex, &actual_ek_sha);
        Ok(Self { nonce_hex: bundle.nonce_hex.clone(), measurement: meas_l, kem_ct_bytes: ct.into_bytes().to_vec(), session_key, request_encrypted: false, next_rx_seq: 0 })
    }

    pub fn encrypt_request(&mut self, plaintext_json: &[u8]) -> Result<EncryptedE2eeRequest, ChutesE2eeError> {
        if self.request_encrypted {
            return Err(ChutesE2eeError::RequestAlreadyEncrypted);
        }
        self.request_encrypted = true;
        let cipher = ChaCha20Poly1305::new((&*self.session_key).into());
        let mut nonce_bytes = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let aad = stream_aad(&self.nonce_hex, &self.measurement, 0);
        let ct = cipher.encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: plaintext_json, aad: &aad })
            .map_err(|_| ChutesE2eeError::AeadFailed)?;
        Ok(EncryptedE2eeRequest {
            nonce_hex: self.nonce_hex.clone(), kem_ciphertext_b64: B64.encode(&self.kem_ct_bytes),
            aead_nonce_b64: B64.encode(nonce_bytes), ciphertext_b64: B64.encode(ct),
        })
    }

    pub fn decrypt_stream_chunk(&mut self, chunk: &EncryptedE2eeChunk) -> Result<Vec<u8>, ChutesE2eeError> {
        if chunk.seq != self.next_rx_seq {
            return Err(ChutesE2eeError::StreamSequenceMismatch { expected: self.next_rx_seq, got: chunk.seq });
        }
        let nonce_raw = B64.decode(&chunk.aead_nonce_b64).map_err(|_| ChutesE2eeError::AeadFailed)?;
        if nonce_raw.len() != 12 { return Err(ChutesE2eeError::AeadFailed); }
        let ct = B64.decode(&chunk.ciphertext_b64).map_err(|_| ChutesE2eeError::AeadFailed)?;
        let cipher = ChaCha20Poly1305::new((&*self.session_key).into());
        let aad = stream_aad(&self.nonce_hex, &self.measurement, chunk.seq);
        let pt = cipher.decrypt(Nonce::from_slice(&nonce_raw), Payload { msg: &ct, aad: &aad })
            .map_err(|_| ChutesE2eeError::AeadFailed)?;
        self.next_rx_seq += 1;
        Ok(pt)
    }

    /// Executes an attested E2EE send using caller-supplied fetch/send closures.
    /// Structurally guarantees 0 bytes are passed to `send_encrypted` if verification fails.
    pub fn prepare_and_send<F>(
        expected_nonce_hex: &str, bundle: &ChutesAttestationBundle, policy: &ChutesAttestationPolicy,
        now: DateTime<Utc>, plaintext_json: &[u8], send_encrypted: F,
    ) -> Result<(Self, Vec<EncryptedE2eeChunk>), DoorFailure>
    where F: FnOnce(&EncryptedE2eeRequest) -> Result<Vec<EncryptedE2eeChunk>, DoorFailure> {
        let mut session = Self::verify_and_establish(expected_nonce_hex, bundle, policy, now).map_err(DoorFailure::from)?;
        let enc = session.encrypt_request(plaintext_json).map_err(DoorFailure::from)?;
        let chunks = send_encrypted(&enc)?;
        Ok((session, chunks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fips203::traits::{Decaps, KeyGen};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture(nonce: &str, measurement: &str, now: DateTime<Utc>) -> (Ed25519KeyPair, ml_kem_768::DecapsKey, ChutesAttestationBundle, ChutesAttestationPolicy) {
        let kp = Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
        let root_pk: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        let (ek, dk) = ml_kem_768::KG::try_keygen().unwrap();
        let ek_bytes = ek.into_bytes();
        let ek_sha = hex::encode(Sha256::digest(ek_bytes));
        let msg = attestation_transcript(nonce, measurement, now, &ek_sha);
        let sig = kp.sign(&msg);
        let bundle = ChutesAttestationBundle {
            nonce_hex: nonce.into(), measurement_sha256: measurement.into(), issued_at: now,
            root_pubkey_hex: hex::encode(root_pk), quote_signature_hex: hex::encode(sig.as_ref()),
            kem_ek_sha256: ek_sha, ml_kem_768_ek_b64: B64.encode(ek_bytes),
        };
        let policy = ChutesAttestationPolicy { trusted_root_pubkeys_ed25519: vec![root_pk], approved_measurements_sha256: BTreeSet::from([measurement.into()]), max_quote_age_secs: 120 };
        (kp, dk, bundle, policy)
    }

    #[test]
    fn attested_ml_kem_768_e2ee_roundtrip_hides_canary_and_decrypts_sse_stream() {
        let now = Utc::now();
        let nonce = fresh_challenge_nonce();
        let meas = "aa".repeat(32);
        let (_, dk, bundle, policy) = fixture(&nonce, &meas, now);
        let canary = b"{\"model\":\"chutes-tee\",\"messages\":[{\"role\":\"user\",\"content\":\"SECRET_CANARY_PLAINTEXT_98765\"}]}";
        let (mut session, chunks) = ChutesAttestedE2eeSession::prepare_and_send(&nonce, &bundle, &policy, now, canary, |enc| {
            let wire = serde_json::to_string(enc).unwrap();
            assert!(!wire.contains("SECRET_CANARY_PLAINTEXT_98765"));
            // Simulated enclave decapsulates ML-KEM-768 ciphertext, verifies plaintext, and returns encrypted SSE chunks.
            let ct_raw: [u8; ml_kem_768::CT_LEN] = B64.decode(&enc.kem_ciphertext_b64).unwrap().try_into().unwrap();
            let ssk = dk.try_decaps(&ml_kem_768::CipherText::try_from_bytes(ct_raw).unwrap()).unwrap();
            let key = derive_session_key(&ssk.into_bytes(), &enc.nonce_hex, &bundle.kem_ek_sha256);
            let cipher = ChaCha20Poly1305::new((&*key).into());
            let req_pt = cipher.decrypt(Nonce::from_slice(&B64.decode(&enc.aead_nonce_b64).unwrap()),
                Payload { msg: &B64.decode(&enc.ciphertext_b64).unwrap(), aad: &stream_aad(&nonce, &meas, 0) }).unwrap();
            assert_eq!(req_pt, canary);
            let mut out = Vec::new();
            for (seq, sse) in [(0u64, b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n".as_slice()), (1, b"data: [DONE]\n\n".as_slice())] {
                let mut n = [0u8; 12]; n[0] = (seq + 1) as u8;
                let c = cipher.encrypt(Nonce::from_slice(&n), Payload { msg: sse, aad: &stream_aad(&nonce, &meas, seq) }).unwrap();
                out.push(EncryptedE2eeChunk { seq, aead_nonce_b64: B64.encode(n), ciphertext_b64: B64.encode(c) });
            }
            Ok(out)
        }).unwrap();
        let decrypted: String = chunks.iter().map(|c| String::from_utf8(session.decrypt_stream_chunk(c).unwrap()).unwrap()).collect();
        assert!(decrypted.contains("Hello ") && decrypted.contains("[DONE]"));
        assert_eq!(session.decrypt_stream_chunk(&chunks[0]).unwrap_err(), ChutesE2eeError::StreamSequenceMismatch { expected: 2, got: 0 });
        assert_eq!(session.encrypt_request(b"{}").unwrap_err(), ChutesE2eeError::RequestAlreadyEncrypted);
    }

    #[test]
    fn adversarial_attestation_failures_abort_before_transmission_with_zero_fallback() {
        let now = Utc::now();
        let nonce = fresh_challenge_nonce();
        let meas = "bb".repeat(32);
        let (_, _, base, policy) = fixture(&nonce, &meas, now);
        let calls = AtomicUsize::new(0);
        let try_send = |expected: &str, b: &ChutesAttestationBundle| {
            ChutesAttestedE2eeSession::prepare_and_send(expected, b, &policy, now, b"TOP_SECRET_CANARY", |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            })
        };
        // (a) Mismatched/replayed nonce
        assert_eq!(try_send(&"ff".repeat(32), &base).err().unwrap().code, "chutes_attestation_failed");
        // (b) Stale quote (> max_quote_age_secs)
        let mut stale = base.clone(); stale.issued_at = now - chrono::Duration::seconds(600);
        assert_eq!(try_send(&nonce, &stale).err().unwrap().code, "chutes_attestation_failed");
        // (c) Untrusted root key / tampered signature
        let mut bad_sig = base.clone(); bad_sig.quote_signature_hex = "00".repeat(64);
        assert_eq!(try_send(&nonce, &bad_sig).err().unwrap().code, "chutes_attestation_failed");
        let mut bad_root = base.clone(); bad_root.root_pubkey_hex = "11".repeat(32);
        assert_eq!(try_send(&nonce, &bad_root).err().unwrap().code, "chutes_attestation_failed");
        // (d) Unapproved measurement digest
        let mut bad_meas = base.clone(); bad_meas.measurement_sha256 = "cc".repeat(32);
        assert_eq!(try_send(&nonce, &bad_meas).err().unwrap().code, "chutes_attestation_failed");
        // (e) Mismatched ML-KEM-768 encapsulation key binding (attacker swaps EK)
        let (other_ek, _) = ml_kem_768::KG::try_keygen().unwrap();
        let mut bad_ek = base.clone(); bad_ek.ml_kem_768_ek_b64 = B64.encode(other_ek.into_bytes());
        assert_eq!(try_send(&nonce, &bad_ek).err().unwrap().code, "chutes_attestation_failed");
        // ZERO plaintext bytes or HTTP fallback calls ever reached the wire!
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
