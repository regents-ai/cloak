//! NEAR AI Cloud response signature verification (`/v1/signature/{id}`), per
//! `docs.near.ai/cloud/verification/cloud-api/response-signatures.md` and
//! `response-signature-verification.md`.
//!
//! Verifies that the exact encrypted request bytes sent by Cloak and the exact
//! uncompressed encrypted response bytes returned by NEAR match an Ed25519
//! signature produced by the already-verified preflight enclave key:
//!
//! - `signature_kind == "provider_tee"`:
//!   `text == "<MODEL_ID>:<sha256(req_bytes)>:<sha256(resp_bytes)>"`
//!   signed by `proof.intel.model_key` (attested model TEE Ed25519 key).
//! - `signature_kind == "gateway"`:
//!   `text == "<sha256(req_bytes)>:<sha256(resp_bytes)>"`
//!   signed by `proof.intel.gateway_key` (attested gateway TEE Ed25519 key).
//!
//! Tampered hashes, invalid Ed25519 signatures, or mismatched preflight signer
//! identities ALWAYS fail closed as [`SignatureError::Invalid`]. Only missing
//! or unavailable signatures (`404`, `error_code` payload, or transient fetch
//! error) return [`SignatureError::Unavailable`], allowing callers to enforce
//! strict fail-closed rejection (`require_signature = true`) or surface an
//! honest "Signature unavailable" status without ever faking verification.

use std::fmt;
use std::thread::sleep;
use std::time::Duration;

use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use rustls::RootCertStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fetch::{connect, percent_encode, request, NEAR};
use crate::{Proof, Route};

/// Maximum size accepted for a `/v1/signature/{id}` JSON payload.
const SIGNATURE_LIMIT: usize = 64 << 10;
/// Timeout for fetching a response signature from NEAR's gateway.
const SIGNATURE_WAIT: Duration = Duration::from_secs(15);
/// Bounded retries on HTTP 404 while NEAR records a newly completed signature.
const NOT_FOUND_RETRIES: u32 = 3;

/// Which attested NEAR identity signed the exact request/response bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureKind {
    #[serde(rename = "provider_tee")]
    ProviderTee,
    #[serde(rename = "gateway")]
    Gateway,
}

/// Cryptographically verified response signature receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerifiedSignature {
    pub kind: SignatureKind,
    pub chat_id: String,
    pub signing_algo: String,
    pub signing_address: String,
    pub request_hash: String,
    pub response_hash: String,
}

/// Final outcome attached to an answered NEAR completion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum SignatureOutcome {
    Verified {
        kind: SignatureKind,
        chat_id: String,
        signing_algo: String,
        signing_address: String,
        request_hash: String,
        response_hash: String,
    },
    Unavailable {
        #[serde(skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
        detail: String,
    },
}

impl From<VerifiedSignature> for SignatureOutcome {
    fn from(v: VerifiedSignature) -> Self {
        SignatureOutcome::Verified {
            kind: v.kind,
            chat_id: v.chat_id,
            signing_algo: v.signing_algo,
            signing_address: v.signing_address,
            request_hash: v.request_hash,
            response_hash: v.response_hash,
        }
    }
}

/// Why response signature verification did not produce a verified receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureError {
    /// Signature was not present or could not be fetched (404, 2xx `error_code`,
    /// unfamiliar `signature_kind`, or network error).
    Unavailable(String),
    /// A signature payload was returned, but cryptographic verification,
    /// request/response byte hashes, or preflight signer binding FAILED.
    /// Callers MUST ALWAYS reject the completion on `Invalid`.
    Invalid(String),
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureError::Unavailable(why) => write!(f, "signature unavailable: {why}"),
            SignatureError::Invalid(why) => write!(f, "invalid response signature: {why}"),
        }
    }
}

impl std::error::Error for SignatureError {}

#[derive(Deserialize)]
struct SignaturePayload {
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    signature_kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    signing_address: Option<String>,
    #[serde(default)]
    signing_algo: Option<String>,
}

/// Computes the exact expected signed payload text for NEAR response signatures.
pub fn expected_signature_text(
    request_bytes: &[u8],
    response_bytes: &[u8],
    model: Option<&str>,
) -> (String, String, String) {
    let request_hash = hex::encode(Sha256::digest(request_bytes));
    let response_hash = hex::encode(Sha256::digest(response_bytes));
    let text = match model {
        Some(model_id) => format!("{model_id}:{request_hash}:{response_hash}"),
        None => format!("{request_hash}:{response_hash}"),
    };
    (text, request_hash, response_hash)
}

/// Pure verifier for a `/v1/signature/{id}` response body against the exact
/// wire request/response bytes and the already-verified preflight [`Proof`].
pub fn verify_response_signature(
    payload_bytes: &[u8],
    chat_id: &str,
    model: &str,
    request_bytes: &[u8],
    response_bytes: &[u8],
    proof: &Proof,
) -> Result<VerifiedSignature, SignatureError> {
    let payload: SignaturePayload = serde_json::from_slice(payload_bytes)
        .map_err(|_| SignatureError::Invalid("signature response is not valid JSON".into()))?;

    // Per NEAR docs: a 2xx response containing `error_code` is an unavailable result.
    if let Some(code) = payload.error_code.filter(|c| !c.is_empty()) {
        let msg = payload
            .message
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| code.clone());
        return Err(SignatureError::Unavailable(format!("{code}: {msg}")));
    }

    // Per NEAR docs: absent or unfamiliar `signature_kind` is treated as unavailable.
    let kind = match payload.signature_kind.as_deref() {
        Some("provider_tee") => SignatureKind::ProviderTee,
        Some("gateway") => SignatureKind::Gateway,
        Some(other) => {
            return Err(SignatureError::Unavailable(format!(
                "unfamiliar signature_kind `{other}`"
            )))
        }
        None => {
            return Err(SignatureError::Unavailable(
                "response omitted signature_kind".into(),
            ))
        }
    };

    let algo = payload
        .signing_algo
        .as_deref()
        .ok_or_else(|| SignatureError::Invalid("signature omitted signing_algo".into()))?;
    if !algo.eq_ignore_ascii_case("ed25519") {
        return Err(SignatureError::Invalid(format!(
            "unsupported signing_algo `{algo}` (expected `ed25519` matching preflight proof)"
        )));
    }

    let text = payload
        .text
        .as_deref()
        .ok_or_else(|| SignatureError::Invalid("signature omitted text".into()))?;
    let sig_hex = payload
        .signature
        .as_deref()
        .ok_or_else(|| SignatureError::Invalid("signature omitted signature bytes".into()))?;
    let addr_hex = payload
        .signing_address
        .as_deref()
        .ok_or_else(|| SignatureError::Invalid("signature omitted signing_address".into()))?;

    let (expected_text, request_hash, response_hash) = match kind {
        SignatureKind::ProviderTee => {
            expected_signature_text(request_bytes, response_bytes, Some(model))
        }
        SignatureKind::Gateway => expected_signature_text(request_bytes, response_bytes, None),
    };
    if text != expected_text {
        return Err(SignatureError::Invalid(
            "signed text does not match the exact request and response SHA-256 hashes".into(),
        ));
    }

    let signer_bytes: [u8; 32] = decode_fixed_hex(addr_hex, "signing_address")?;
    let sig_bytes: [u8; 64] = decode_fixed_hex(sig_hex, "signature")?;

    let expected_key = match kind {
        SignatureKind::ProviderTee => &proof.intel.model_key,
        SignatureKind::Gateway => &proof.intel.gateway_key,
    };
    if !constant_time_eq(&signer_bytes, expected_key) {
        let role = match kind {
            SignatureKind::ProviderTee => "attested model TEE key",
            SignatureKind::Gateway => "attested gateway key",
        };
        return Err(SignatureError::Invalid(format!(
            "signing_address does not match the verified preflight {role}"
        )));
    }

    UnparsedPublicKey::new(&ED25519, expected_key)
        .verify(text.as_bytes(), &sig_bytes)
        .map_err(|_| {
            SignatureError::Invalid(
                "Ed25519 signature failed cryptographic verification over signed text".into(),
            )
        })?;

    Ok(VerifiedSignature {
        kind,
        chat_id: chat_id.to_owned(),
        signing_algo: "ed25519".to_owned(),
        signing_address: hex::encode(expected_key),
        request_hash,
        response_hash,
    })
}

/// Fetches `GET /v1/signature/{chat_id}?signing_algo=ed25519` over a connection
/// pinned to the verified `proof.intel.gateway_tls_key` (and honoring
/// `require_pq`), retrying briefly on HTTP 404 while NEAR records the signature.
pub(crate) fn fetch_and_verify_signature(
    proof: &Proof,
    route: &Route,
    roots: &RootCertStore,
    model: &str,
    chat_id: &str,
    api_key: &str,
    request_bytes: &[u8],
    response_bytes: &[u8],
    require_pq: bool,
) -> Result<VerifiedSignature, SignatureError> {
    if chat_id.is_empty() {
        return Err(SignatureError::Unavailable(
            "completion reply omitted `id`".into(),
        ));
    }
    let path = format!(
        "/v1/signature/{}?signing_algo=ed25519",
        percent_encode(chat_id)
    );
    let authorization = format!("Bearer {api_key}");

    let mut attempt = 1u32;
    loop {
        let (mut tls, spki_sha256, tls_session) = connect(route, NEAR, roots)
            .map_err(|e| SignatureError::Unavailable(format!("could not connect: {e}")))?;
        if require_pq && !tls_session.is_hybrid_pqc() {
            return Err(SignatureError::Invalid(format!(
                "strict post-quantum TLS required for signature check, got '{}'",
                tls_session.key_exchange
            )));
        }
        if spki_sha256 != proof.intel.gateway_tls_key {
            return Err(SignatureError::Invalid(
                "gateway TLS certificate key changed before signature verification".into(),
            ));
        }
        let _ = tls.sock.set_read_timeout(Some(SIGNATURE_WAIT));
        let answer = request(
            &mut tls,
            "GET",
            NEAR,
            &path,
            &[
                ("Authorization", &authorization),
                ("Accept", "application/json"),
                ("x-no-aliasing", "true"),
            ],
            None,
            SIGNATURE_LIMIT,
        )
        .map_err(|e| SignatureError::Unavailable(format!("signature request failed: {e}")))?;

        match answer.status {
            200 => {
                return verify_response_signature(
                    &answer.body,
                    chat_id,
                    model,
                    request_bytes,
                    response_bytes,
                    proof,
                );
            }
            404 if attempt < NOT_FOUND_RETRIES => {
                sleep(Duration::from_millis(250 * u64::from(attempt)));
                attempt += 1;
            }
            404 => {
                return Err(SignatureError::Unavailable(
                    "signature not found (HTTP 404)".into(),
                ));
            }
            code => {
                return Err(SignatureError::Unavailable(format!(
                    "signature endpoint answered HTTP {code}"
                )));
            }
        }
    }
}

fn decode_fixed_hex<const N: usize>(value: &str, label: &str) -> Result<[u8; N], SignatureError> {
    let trimmed = value
        .trim()
        .strip_prefix("0x")
        .or_else(|| value.trim().strip_prefix("0X"))
        .unwrap_or(value.trim());
    let mut out = [0u8; N];
    hex::decode_to_slice(trimmed, &mut out)
        .map_err(|_| SignatureError::Invalid(format!("`{label}` is not {N}-byte hex")))?;
    Ok(out)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    use super::*;
    use crate::{GpuProof, IntelProof, TcbStatus};

    fn keypair(seed_byte: u8) -> (Ed25519KeyPair, [u8; 32]) {
        let kp = Ed25519KeyPair::from_seed_unchecked(&[seed_byte; 32]).unwrap();
        let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        (kp, pubkey)
    }

    fn make_proof(gateway_key: [u8; 32], model_key: [u8; 32]) -> Proof {
        Proof {
            intel: IntelProof {
                gateway_key,
                gateway_tls_key: [7; 32],
                gateway_mrconfigid: Vec::new(),
                model_key,
                instances: 1,
                gateway_tcb: TcbStatus::UpToDate,
                model_tcb: vec![TcbStatus::UpToDate],
            },
            gpu: GpuProof { gpus: 8 },
        }
    }

    #[test]
    fn verifies_provider_tee_and_gateway_signatures_and_rejects_tampering() {
        let (gw_kp, gw_pub) = keypair(0x11);
        let (model_kp, model_pub) = keypair(0x22);
        let (other_kp, other_pub) = keypair(0x33);
        let proof = make_proof(gw_pub, model_pub);
        let req_bytes = br#"{"model":"Qwen/Qwen3.8-27B","messages":[]}"#;
        let resp_bytes = br#"{"id":"chatcmpl-123","choices":[]}"#;

        // 1. Valid provider_tee signature passes.
        let (tee_text, req_hash, resp_hash) =
            expected_signature_text(req_bytes, resp_bytes, Some("Qwen/Qwen3.8-27B"));
        let tee_sig = model_kp.sign(tee_text.as_bytes());
        let tee_payload = serde_json::to_vec(&json!({
            "signature_kind": "provider_tee",
            "text": tee_text,
            "signature": hex::encode(tee_sig.as_ref()),
            "signing_address": hex::encode(model_pub),
            "signing_algo": "ed25519"
        }))
        .unwrap();
        let verified = verify_response_signature(
            &tee_payload,
            "chatcmpl-123",
            "Qwen/Qwen3.8-27B",
            req_bytes,
            resp_bytes,
            &proof,
        )
        .unwrap();
        assert_eq!(verified.kind, SignatureKind::ProviderTee);
        assert_eq!(verified.request_hash, req_hash);
        assert_eq!(verified.response_hash, resp_hash);
        assert_eq!(verified.signing_address, hex::encode(model_pub));

        // 2. Tampered response bytes fail closed as Invalid.
        let err = verify_response_signature(
            &tee_payload,
            "chatcmpl-123",
            "Qwen/Qwen3.8-27B",
            req_bytes,
            br#"{"id":"chatcmpl-123","choices":[1]}"#,
            &proof,
        )
        .unwrap_err();
        assert!(matches!(err, SignatureError::Invalid(_)), "{err:?}");

        // 3. Signature by wrong key (not preflight model key) fails closed as Invalid.
        let wrong_sig = other_kp.sign(tee_text.as_bytes());
        let wrong_payload = serde_json::to_vec(&json!({
            "signature_kind": "provider_tee",
            "text": tee_text,
            "signature": hex::encode(wrong_sig.as_ref()),
            "signing_address": hex::encode(other_pub),
            "signing_algo": "ed25519"
        }))
        .unwrap();
        assert!(matches!(
            verify_response_signature(
                &wrong_payload,
                "chatcmpl-123",
                "Qwen/Qwen3.8-27B",
                req_bytes,
                resp_bytes,
                &proof
            ),
            Err(SignatureError::Invalid(_))
        ));

        // 4. Valid gateway signature passes and matches gateway_key.
        let (gw_text, _, _) = expected_signature_text(req_bytes, resp_bytes, None);
        let gw_sig = gw_kp.sign(gw_text.as_bytes());
        let gw_payload = serde_json::to_vec(&json!({
            "signature_kind": "gateway",
            "text": gw_text,
            "signature": hex::encode(gw_sig.as_ref()),
            "signing_address": hex::encode(gw_pub),
            "signing_algo": "ed25519"
        }))
        .unwrap();
        let verified_gw = verify_response_signature(
            &gw_payload,
            "chatcmpl-123",
            "Qwen/Qwen3.8-27B",
            req_bytes,
            resp_bytes,
            &proof,
        )
        .unwrap();
        assert_eq!(verified_gw.kind, SignatureKind::Gateway);

        // 5. 2xx `error_code` payload is classified as Unavailable (not Invalid).
        let unavail_payload = serde_json::to_vec(&json!({
            "error_code": "SIGNATURE_NOT_AVAILABLE",
            "message": "Signature not recorded for this model."
        }))
        .unwrap();
        assert!(matches!(
            verify_response_signature(
                &unavail_payload,
                "chatcmpl-123",
                "Qwen/Qwen3.8-27B",
                req_bytes,
                resp_bytes,
                &proof
            ),
            Err(SignatureError::Unavailable(_))
        ));
    }
}
