//! NEAR AI Cloud response signature verification (`/v1/signature/{id}`).

use std::fmt;
use std::thread::sleep;
use std::time::Duration;

use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use rustls::RootCertStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fetch::{check_pq, connect, percent_encode, request, NEAR};
use crate::{Proof, Route};

const SIGNATURE_LIMIT: usize = 64 << 10;
const SIGNATURE_WAIT: Duration = Duration::from_secs(15);
const NOT_FOUND_RETRIES: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureKind {
    #[serde(rename = "provider_tee")]
    ProviderTee,
    #[serde(rename = "gateway")]
    Gateway,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerifiedSignature {
    pub kind: SignatureKind,
    pub chat_id: String,
    pub signing_algo: String,
    pub signing_address: String,
    pub request_hash: String,
    pub response_hash: String,
}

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
            kind: v.kind, chat_id: v.chat_id, signing_algo: v.signing_algo,
            signing_address: v.signing_address, request_hash: v.request_hash, response_hash: v.response_hash,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureError {
    Unavailable(String),
    Invalid(String),
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureError::Unavailable(w) => write!(f, "signature unavailable: {w}"),
            SignatureError::Invalid(w) => write!(f, "invalid response signature: {w}"),
        }
    }
}
impl std::error::Error for SignatureError {}

#[derive(Deserialize)]
struct SignaturePayload {
    #[serde(default)] error_code: Option<String>,
    #[serde(default)] message: Option<String>,
    #[serde(default)] signature_kind: Option<String>,
    #[serde(default)] text: Option<String>,
    #[serde(default)] signature: Option<String>,
    #[serde(default)] signing_address: Option<String>,
    #[serde(default)] signing_algo: Option<String>,
}

pub fn expected_signature_text(request_bytes: &[u8], response_bytes: &[u8], model: Option<&str>) -> (String, String, String) {
    let req_hash = hex::encode(Sha256::digest(request_bytes));
    let resp_hash = hex::encode(Sha256::digest(response_bytes));
    let text = match model {
        Some(m) => format!("{m}:{req_hash}:{resp_hash}"),
        None => format!("{req_hash}:{resp_hash}"),
    };
    (text, req_hash, resp_hash)
}

pub fn verify_response_signature(
    payload_bytes: &[u8], chat_id: &str, model: &str,
    request_bytes: &[u8], response_bytes: &[u8], proof: &Proof,
) -> Result<VerifiedSignature, SignatureError> {
    let p: SignaturePayload = serde_json::from_slice(payload_bytes)
        .map_err(|_| SignatureError::Invalid("signature response is not valid JSON".into()))?;
    if let Some(code) = p.error_code.filter(|c| !c.is_empty()) {
        let msg = p.message.filter(|m| !m.is_empty()).unwrap_or_else(|| code.clone());
        return Err(SignatureError::Unavailable(format!("{code}: {msg}")));
    }
    let kind = match p.signature_kind.as_deref() {
        Some("provider_tee") => SignatureKind::ProviderTee,
        Some("gateway") => SignatureKind::Gateway,
        Some(other) => return Err(SignatureError::Unavailable(format!("unfamiliar signature_kind `{other}`"))),
        None => return Err(SignatureError::Unavailable("response omitted signature_kind".into())),
    };
    let algo = p.signing_algo.as_deref().ok_or_else(|| SignatureError::Invalid("signature omitted signing_algo".into()))?;
    if !algo.eq_ignore_ascii_case("ed25519") {
        return Err(SignatureError::Invalid(format!("unsupported signing_algo `{algo}` (expected `ed25519` matching preflight proof)")));
    }
    let text = p.text.as_deref().ok_or_else(|| SignatureError::Invalid("signature omitted text".into()))?;
    let sig_hex = p.signature.as_deref().ok_or_else(|| SignatureError::Invalid("signature omitted signature bytes".into()))?;
    let addr_hex = p.signing_address.as_deref().ok_or_else(|| SignatureError::Invalid("signature omitted signing_address".into()))?;

    let (expected_text, request_hash, response_hash) = match kind {
        SignatureKind::ProviderTee => expected_signature_text(request_bytes, response_bytes, Some(model)),
        SignatureKind::Gateway => expected_signature_text(request_bytes, response_bytes, None),
    };
    if text != expected_text {
        return Err(SignatureError::Invalid("signed text does not match the exact request and response SHA-256 hashes".into()));
    }
    let signer_bytes: [u8; 32] = decode_fixed_hex(addr_hex, "signing_address")?;
    let sig_bytes: [u8; 64] = decode_fixed_hex(sig_hex, "signature")?;
    let (expected_key, role) = match kind {
        SignatureKind::ProviderTee => (&proof.intel.model_key, "attested model TEE key"),
        SignatureKind::Gateway => (&proof.intel.gateway_key, "attested gateway key"),
    };
    if !constant_time_eq(&signer_bytes, expected_key) {
        return Err(SignatureError::Invalid(format!("signing_address does not match the verified preflight {role}")));
    }
    UnparsedPublicKey::new(&ED25519, expected_key)
        .verify(text.as_bytes(), &sig_bytes)
        .map_err(|_| SignatureError::Invalid("Ed25519 signature failed cryptographic verification over signed text".into()))?;

    Ok(VerifiedSignature {
        kind, chat_id: chat_id.to_owned(), signing_algo: "ed25519".to_owned(),
        signing_address: hex::encode(expected_key), request_hash, response_hash,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_and_verify_signature(
    proof: &Proof, route: &Route, roots: &RootCertStore, model: &str, chat_id: &str,
    api_key: &str, request_bytes: &[u8], response_bytes: &[u8], require_pq: bool,
) -> Result<VerifiedSignature, SignatureError> {
    if chat_id.is_empty() {
        return Err(SignatureError::Unavailable("completion reply omitted `id`".into()));
    }
    let path = format!("/v1/signature/{}?signing_algo=ed25519", percent_encode(chat_id));
    let auth = format!("Bearer {api_key}");
    let mut attempt = 1u32;
    loop {
        let (mut tls, spki, tls_session) = connect(route, NEAR, roots)
            .map_err(|e| SignatureError::Unavailable(format!("could not connect: {e}")))?;
        check_pq(&tls_session, require_pq).map_err(|e| SignatureError::Invalid(e.to_string()))?;
        if spki != proof.intel.gateway_tls_key {
            return Err(SignatureError::Invalid("gateway TLS certificate key changed before signature verification".into()));
        }
        let _ = tls.sock.set_read_timeout(Some(SIGNATURE_WAIT));
        let ans = request(
            &mut tls, "GET", NEAR, &path,
            &[("Authorization", &auth), ("Accept", "application/json"), ("x-no-aliasing", "true")],
            None, SIGNATURE_LIMIT,
        ).map_err(|e| SignatureError::Unavailable(format!("signature request failed: {e}")))?;
        match ans.status {
            200 => return verify_response_signature(&ans.body, chat_id, model, request_bytes, response_bytes, proof),
            404 if attempt < NOT_FOUND_RETRIES => {
                sleep(Duration::from_millis(250 * u64::from(attempt)));
                attempt += 1;
            }
            404 => return Err(SignatureError::Unavailable("signature not found (HTTP 404)".into())),
            code => return Err(SignatureError::Unavailable(format!("signature endpoint answered HTTP {code}"))),
        }
    }
}

fn decode_fixed_hex<const N: usize>(value: &str, label: &str) -> Result<[u8; N], SignatureError> {
    let t = value.trim();
    let trimmed = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let mut out = [0u8; N];
    hex::decode_to_slice(trimmed, &mut out).map_err(|_| SignatureError::Invalid(format!("`{label}` is not {N}-byte hex")))?;
    Ok(out)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0u8, |d, (&a, &b)| d | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::Ed25519KeyPair;
    use serde_json::json;

    use super::*;
    use crate::gate::{keypair_pub, proof_with_keys, sig_json};

    #[test]
    fn verifies_provider_tee_and_gateway_signatures_and_rejects_tampering() {
        let gw_kp = Ed25519KeyPair::from_seed_unchecked(&[0x11; 32]).unwrap();
        let model_kp = Ed25519KeyPair::from_seed_unchecked(&[0x22; 32]).unwrap();
        let other_kp = Ed25519KeyPair::from_seed_unchecked(&[0x33; 32]).unwrap();
        let model_pub = keypair_pub(&model_kp);
        let proof = proof_with_keys(keypair_pub(&gw_kp), model_pub, [7; 32]);
        let req = br#"{"model":"Qwen/Qwen3.8-27B","messages":[]}"#;
        let resp = br#"{"id":"chatcmpl-123","choices":[]}"#;

        let (tee_text, req_hash, resp_hash) = expected_signature_text(req, resp, Some("Qwen/Qwen3.8-27B"));
        let tee_payload = sig_json("provider_tee", &tee_text, &model_kp);
        let verified = verify_response_signature(&tee_payload, "chatcmpl-123", "Qwen/Qwen3.8-27B", req, resp, &proof).unwrap();
        assert_eq!((verified.kind, verified.request_hash, verified.response_hash, verified.signing_address),
            (SignatureKind::ProviderTee, req_hash, resp_hash, hex::encode(model_pub)));

        let err = verify_response_signature(&tee_payload, "chatcmpl-123", "Qwen/Qwen3.8-27B", req, br#"{"id":"chatcmpl-123","choices":[1]}"#, &proof).unwrap_err();
        assert!(matches!(err, SignatureError::Invalid(_)), "{err:?}");

        let wrong = sig_json("provider_tee", &tee_text, &other_kp);
        assert!(matches!(verify_response_signature(&wrong, "chatcmpl-123", "Qwen/Qwen3.8-27B", req, resp, &proof), Err(SignatureError::Invalid(_))));

        let (gw_text, _, _) = expected_signature_text(req, resp, None);
        let verified_gw = verify_response_signature(&sig_json("gateway", &gw_text, &gw_kp), "chatcmpl-123", "Qwen/Qwen3.8-27B", req, resp, &proof).unwrap();
        assert_eq!(verified_gw.kind, SignatureKind::Gateway);

        let unavail = serde_json::to_vec(&json!({"error_code": "SIGNATURE_NOT_AVAILABLE", "message": "Signature not recorded for this model."})).unwrap();
        assert!(matches!(verify_response_signature(&unavail, "chatcmpl-123", "Qwen/Qwen3.8-27B", req, resp, &proof), Err(SignatureError::Unavailable(_))));
    }
}
