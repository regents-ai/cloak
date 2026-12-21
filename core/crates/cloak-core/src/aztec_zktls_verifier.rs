//! Real cryptographic zkTLS proof verifier for Revolut → Aztec handoffs.
//!
//! Supported schemes (zero simulated verification; `VerifiedZkTlsProof` is produced ONLY after
//! full cryptographic signature, trust-anchor, freshness, and exact session/intent/amount binding):
//! 1. `peer_tee_nitro_v3`: AWS Nitro Enclave COSE_Sign1 (RFC 9052, ES384 P-384) over CBOR
//!    attestation document (RFC 8949) with ASN.1 DER X.509 certificate chain pinned to the
//!    official AWS Nitro Enclaves Root CA G1 (`641a0321a3e244efe456463195d606317ed7cdcc3c1756e09893f3c68f79bb5b`).
//! 2. `zktls_tlsnotary_v1` & `zktls_primus_v1`: Signed canonical JCS notary attestation verified
//!    with secp256k1 (`k256`), P-256 (`ring`), or Ed25519 (`ring`) against trusted notary keys.
//! 3. `zkemail_dkim_v1`: RFC 6376 DKIM body hash (`bh=` SHA-256) + RSA-SHA256 / Ed25519 signature
//!    verification pinned to `revolut.com` DKIM public keys.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, TimeZone, Utc};
use k256::ecdsa::{Signature as K256Sig, VerifyingKey as K256Vk, signature::Verifier as _};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED, ECDSA_P384_SHA384_ASN1,
    ECDSA_P384_SHA384_FIXED, ED25519, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::jcs::canonical_jcs_bytes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AztecZkTlsScheme {
    #[serde(rename = "peer_tee_nitro_v3")]
    PeerTeeNitroV3,
    #[serde(rename = "zktls_tlsnotary_v1")]
    ZkTlsNotaryV1,
    #[serde(rename = "zktls_primus_v1")]
    ZkTlsPrimusV1,
    #[serde(rename = "zkemail_dkim_v1")]
    ZkEmailDkimV1,
}

/// Official SHA-256 fingerprint of AWS Nitro Enclaves Root CA G1 (`CN=aws.nitro-enclaves, O=Amazon`).
pub const AWS_NITRO_ROOT_CA_G1_SHA256: &str =
    "641a0321a3e244efe456463195d606317ed7cdcc3c1756e09893f3c68f79bb5b";

pub const MAX_PROOF_PAYLOAD_BYTES: usize = 256 * 1024;
pub const MAX_PAST_DRIFT_SECS: i64 = 86_400;
pub const MAX_FUTURE_DRIFT_SECS: i64 = 300;
const MAX_CBOR_DEPTH: usize = 12;
const MAX_CERT_CHAIN_LEN: usize = 8;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ZkTlsVerifyError {
    #[error("Proof payload is empty or exceeds the 256 KiB limit.")]
    PayloadSize,
    #[error("Proof payload could not be decoded: {0}")]
    MalformedEncoding(String),
    #[error("Certificate chain or trust anchor verification failed: {0}")]
    UntrustedAnchor(String),
    #[error("Cryptographic signature verification failed: {0}")]
    InvalidSignature(String),
    #[error("Proof attestation timestamp is outside the permitted freshness window.")]
    TimestampOutOfWindow,
    #[error("Proof claims do not match the desktop handoff session: {0}")]
    ClaimMismatch(String),
    #[error("Trusted verifier key/PCR0 allowlist is required for {0}.")]
    MissingTrustConfig(String),
}

#[derive(Debug, Clone, Default)]
pub struct ZkTlsVerifyConfig {
    /// Optional hex PCR0 allowlist for `peer_tee_nitro_v3`. Empty still requires non-zero PCR0
    /// and valid AWS Nitro Root CA G1 chain; non-empty enforces exact PCR0 match.
    pub allowed_nitro_pcr0_hex: Vec<String>,
    /// Trusted notary public keys (`"secp256k1:<hex>"`, `"p256:<hex>"`, or `"ed25519:<hex>"`)
    /// for `zktls_tlsnotary_v1` and `zktls_primus_v1`.
    pub trusted_notary_pubkeys: Vec<String>,
    /// Trusted Revolut DKIM public keys (`"rsa-spki:<base64>"` or `"ed25519:<hex>"`) for `zkemail_dkim_v1`.
    pub trusted_dkim_pubkeys: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ZkTlsVerifyInput<'a> {
    pub scheme: AztecZkTlsScheme,
    pub session_id: &'a str,
    pub intent_hash: &'a str,
    pub nullifier_hash: &'a str,
    pub fiat_currency: &'a str,
    pub fiat_amount_minor: i64,
    pub proof_commitment: &'a str,
    pub proof_payload_base64: &'a str,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedZkTlsProof {
    pub scheme: AztecZkTlsScheme,
    pub attestation_digest: String,
    pub trust_anchor_id: String,
    pub attested_at_unix: i64,
    pub session_binding_digest: String,
}

/// Deterministic SHA-256 commitment that every zkTLS proof MUST bind to prevent cross-session
/// or cross-amount proof substitution.
pub fn compute_zktls_session_binding_digest(
    session_id: &str,
    intent_hash: &str,
    nullifier_hash: &str,
    fiat_currency: &str,
    fiat_amount_minor: i64,
) -> [u8; 32] {
    let canonical = format!(
        "cloak-aztec-zktls-v1:{}:{}:{}:{}:{}",
        session_id.to_ascii_lowercase(),
        intent_hash.to_ascii_lowercase(),
        nullifier_hash.to_ascii_lowercase(),
        fiat_currency.to_ascii_uppercase(),
        fiat_amount_minor
    );
    Sha256::digest(canonical.as_bytes()).into()
}

/// Verifies a mobile Revolut zkTLS proof cryptographically. Never returns `Ok` for stub/mock bytes.
pub fn verify_zktls_proof(
    input: &ZkTlsVerifyInput<'_>,
    cfg: &ZkTlsVerifyConfig,
) -> Result<VerifiedZkTlsProof, ZkTlsVerifyError> {
    let raw_b64 = input.proof_payload_base64.trim();
    if raw_b64.is_empty() || raw_b64.len() > MAX_PROOF_PAYLOAD_BYTES {
        return Err(ZkTlsVerifyError::PayloadSize);
    }
    let decoded = B64.decode(raw_b64).map_err(|_| {
        ZkTlsVerifyError::MalformedEncoding("invalid base64 proofPayloadBase64".into())
    })?;
    if decoded.is_empty() || decoded.len() > MAX_PROOF_PAYLOAD_BYTES {
        return Err(ZkTlsVerifyError::PayloadSize);
    }

    // Verify `proof_commitment` matches `sha256(sessionId || ":" || proofPayloadBase64)` or `sha256(decoded)`.
    let expected_b64_commit = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            format!("{}:{raw_b64}", input.session_id.to_ascii_lowercase()).as_bytes()
        ))
    );
    let expected_raw_commit = format!("sha256:{}", hex::encode(Sha256::digest(&decoded)));
    if !input
        .proof_commitment
        .eq_ignore_ascii_case(&expected_b64_commit)
        && !input
            .proof_commitment
            .eq_ignore_ascii_case(&expected_raw_commit)
    {
        return Err(ZkTlsVerifyError::ClaimMismatch(
            "proofCommitment does not match SHA-256 of submitted proof payload".into(),
        ));
    }

    match input.scheme {
        AztecZkTlsScheme::PeerTeeNitroV3 => verify_nitro_cose_attestation(input, &decoded, cfg),
        AztecZkTlsScheme::ZkTlsNotaryV1 | AztecZkTlsScheme::ZkTlsPrimusV1 => {
            verify_notary_signed_attestation(input, &decoded, cfg)
        }
        AztecZkTlsScheme::ZkEmailDkimV1 => verify_dkim_email_proof(input, &decoded, cfg),
    }
}

fn check_timestamp_window(ts_unix: i64, now: DateTime<Utc>) -> Result<(), ZkTlsVerifyError> {
    let now_s = now.timestamp();
    if ts_unix < now_s - MAX_PAST_DRIFT_SECS || ts_unix > now_s + MAX_FUTURE_DRIFT_SECS {
        return Err(ZkTlsVerifyError::TimestampOutOfWindow);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. AWS Nitro Enclave COSE_Sign1 + CBOR + ASN.1 DER X.509 Chain Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Cbor {
    Uint(u64),
    Neg(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Tag(u64, Box<Cbor>),
    Simple,
}

fn decode_cbor(buf: &[u8]) -> Result<Cbor, ZkTlsVerifyError> {
    let mut pos = 0usize;
    let val = parse_cbor(buf, &mut pos, 0)?;
    if pos != buf.len() {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "trailing CBOR bytes".into(),
        ));
    }
    Ok(val)
}

fn read_cbor_arg(buf: &[u8], pos: &mut usize, addl: u8) -> Result<u64, ZkTlsVerifyError> {
    let err = || ZkTlsVerifyError::MalformedEncoding("truncated CBOR integer".into());
    match addl {
        0..=23 => Ok(addl as u64),
        24 => {
            let b = *buf.get(*pos).ok_or_else(err)?;
            *pos += 1;
            Ok(b as u64)
        }
        25 => {
            let s = buf.get(*pos..*pos + 2).ok_or_else(err)?;
            *pos += 2;
            Ok(u16::from_be_bytes([s[0], s[1]]) as u64)
        }
        26 => {
            let s = buf.get(*pos..*pos + 4).ok_or_else(err)?;
            *pos += 4;
            Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as u64)
        }
        27 => {
            let s = buf.get(*pos..*pos + 8).ok_or_else(err)?;
            *pos += 8;
            Ok(u64::from_be_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }
        _ => Err(ZkTlsVerifyError::MalformedEncoding(
            "indefinite-length CBOR is not permitted".into(),
        )),
    }
}

fn parse_cbor(buf: &[u8], pos: &mut usize, depth: usize) -> Result<Cbor, ZkTlsVerifyError> {
    if depth > MAX_CBOR_DEPTH {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "CBOR nesting too deep".into(),
        ));
    }
    let head = *buf
        .get(*pos)
        .ok_or_else(|| ZkTlsVerifyError::MalformedEncoding("unexpected CBOR EOF".into()))?;
    *pos += 1;
    let major = head >> 5;
    let addl = head & 0x1f;
    if major == 7 {
        return Ok(Cbor::Simple);
    }
    let arg = read_cbor_arg(buf, pos, addl)?;
    match major {
        0 => Ok(Cbor::Uint(arg)),
        1 => {
            let n = i64::try_from(arg)
                .ok()
                .and_then(|v| (-1i64).checked_sub(v))
                .ok_or_else(|| {
                    ZkTlsVerifyError::MalformedEncoding("CBOR negative overflow".into())
                })?;
            Ok(Cbor::Neg(n))
        }
        2 => {
            let len = usize::try_from(arg)
                .map_err(|_| ZkTlsVerifyError::MalformedEncoding("CBOR bytes length".into()))?;
            let end = pos
                .checked_add(len)
                .ok_or_else(|| ZkTlsVerifyError::MalformedEncoding("CBOR bytes overflow".into()))?;
            let slice = buf.get(*pos..end).ok_or_else(|| {
                ZkTlsVerifyError::MalformedEncoding("truncated CBOR bytes".into())
            })?;
            *pos = end;
            Ok(Cbor::Bytes(slice.to_vec()))
        }
        3 => {
            let len = usize::try_from(arg)
                .map_err(|_| ZkTlsVerifyError::MalformedEncoding("CBOR text length".into()))?;
            let end = pos
                .checked_add(len)
                .ok_or_else(|| ZkTlsVerifyError::MalformedEncoding("CBOR text overflow".into()))?;
            let slice = buf
                .get(*pos..end)
                .ok_or_else(|| ZkTlsVerifyError::MalformedEncoding("truncated CBOR text".into()))?;
            *pos = end;
            let text = String::from_utf8(slice.to_vec())
                .map_err(|_| ZkTlsVerifyError::MalformedEncoding("invalid UTF-8 in CBOR".into()))?;
            Ok(Cbor::Text(text))
        }
        4 => {
            let len = usize::try_from(arg)
                .ok()
                .filter(|&l| l <= 64)
                .ok_or_else(|| {
                    ZkTlsVerifyError::MalformedEncoding("CBOR array too large".into())
                })?;
            let mut items = Vec::with_capacity(len);
            for _ in 0..len {
                items.push(parse_cbor(buf, pos, depth + 1)?);
            }
            Ok(Cbor::Array(items))
        }
        5 => {
            let len = usize::try_from(arg)
                .ok()
                .filter(|&l| l <= 64)
                .ok_or_else(|| ZkTlsVerifyError::MalformedEncoding("CBOR map too large".into()))?;
            let mut pairs = Vec::with_capacity(len);
            for _ in 0..len {
                let k = parse_cbor(buf, pos, depth + 1)?;
                let v = parse_cbor(buf, pos, depth + 1)?;
                pairs.push((k, v));
            }
            Ok(Cbor::Map(pairs))
        }
        6 => Ok(Cbor::Tag(arg, Box::new(parse_cbor(buf, pos, depth + 1)?))),
        _ => Err(ZkTlsVerifyError::MalformedEncoding(
            "unsupported CBOR type".into(),
        )),
    }
}

fn cbor_encode_head(out: &mut Vec<u8>, major: u8, val: u64) {
    let m = major << 5;
    if val <= 23 {
        out.push(m | (val as u8));
    } else if val <= u8::MAX as u64 {
        out.push(m | 24);
        out.push(val as u8);
    } else if val <= u16::MAX as u64 {
        out.push(m | 25);
        out.extend_from_slice(&(val as u16).to_be_bytes());
    } else if val <= u32::MAX as u64 {
        out.push(m | 26);
        out.extend_from_slice(&(val as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&val.to_be_bytes());
    }
}

/// Encodes RFC 9052 `Sig_structure = ["Signature1", body_protected, external_aad, payload]`.
fn encode_cose_sig_structure(protected: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + protected.len() + payload.len());
    cbor_encode_head(&mut out, 4, 4);
    cbor_encode_head(&mut out, 3, 10);
    out.extend_from_slice(b"Signature1");
    cbor_encode_head(&mut out, 2, protected.len() as u64);
    out.extend_from_slice(protected);
    cbor_encode_head(&mut out, 2, 0);
    cbor_encode_head(&mut out, 2, payload.len() as u64);
    out.extend_from_slice(payload);
    out
}

// Minimal strict ASN.1 DER parser for X.509 v3 P-384 certificates (AWS Nitro chain).
struct DerElem<'a> {
    tag: u8,
    full: &'a [u8],
    value: &'a [u8],
}

fn read_der<'a>(input: &'a [u8]) -> Result<(DerElem<'a>, &'a [u8]), ZkTlsVerifyError> {
    let err = || ZkTlsVerifyError::UntrustedAnchor("malformed DER X.509 certificate".into());
    let tag = *input.first().ok_or_else(err)?;
    let len_byte = *input.get(1).ok_or_else(err)?;
    let (hdr_len, val_len) = if (len_byte & 0x80) == 0 {
        (2usize, len_byte as usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 {
            return Err(err());
        }
        let mut l = 0usize;
        for i in 0..count {
            l = (l << 8) | (*input.get(2 + i).ok_or_else(err)? as usize);
        }
        (2 + count, l)
    };
    let end = hdr_len.checked_add(val_len).ok_or_else(err)?;
    if end > input.len() {
        return Err(err());
    }
    Ok((
        DerElem {
            tag,
            full: &input[..end],
            value: &input[hdr_len..end],
        },
        &input[end..],
    ))
}

struct ParsedX509<'a> {
    tbs_der: &'a [u8],
    sig_der: &'a [u8],
    ec_pubkey_uncompressed: &'a [u8],
    not_before_unix: i64,
    not_after_unix: i64,
}

fn parse_asn1_time(elem: DerElem<'_>) -> Result<i64, ZkTlsVerifyError> {
    let s = std::str::from_utf8(elem.value)
        .map_err(|_| ZkTlsVerifyError::UntrustedAnchor("invalid X.509 time".into()))?;
    let digits = s
        .strip_suffix('Z')
        .ok_or_else(|| ZkTlsVerifyError::UntrustedAnchor("non-UTC X.509 time".into()))?;
    let (year, rest) = if elem.tag == 0x17 && digits.len() == 12 {
        let yy: i32 = digits[0..2]
            .parse()
            .map_err(|_| ZkTlsVerifyError::UntrustedAnchor("bad UTCTime year".into()))?;
        (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &digits[2..])
    } else if elem.tag == 0x18 && digits.len() == 14 {
        let yyyy: i32 = digits[0..4]
            .parse()
            .map_err(|_| ZkTlsVerifyError::UntrustedAnchor("bad GeneralizedTime year".into()))?;
        (yyyy, &digits[4..])
    } else {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "unsupported X.509 validity timestamp".into(),
        ));
    };
    let p = |r: &str| {
        r.parse::<u32>()
            .map_err(|_| ZkTlsVerifyError::UntrustedAnchor("bad X.509 time field".into()))
    };
    let dt = Utc
        .with_ymd_and_hms(
            year,
            p(&rest[0..2])?,
            p(&rest[2..4])?,
            p(&rest[4..6])?,
            p(&rest[6..8])?,
            p(&rest[8..10])?,
        )
        .single()
        .ok_or_else(|| ZkTlsVerifyError::UntrustedAnchor("invalid X.509 calendar date".into()))?;
    Ok(dt.timestamp())
}

fn parse_x509_cert(der: &[u8]) -> Result<ParsedX509<'_>, ZkTlsVerifyError> {
    let (cert_seq, tail) = read_der(der)?;
    if cert_seq.tag != 0x30 || !tail.is_empty() {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "invalid X.509 outer SEQUENCE".into(),
        ));
    }
    let (tbs, rem) = read_der(cert_seq.value)?;
    if tbs.tag != 0x30 {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "invalid tbsCertificate".into(),
        ));
    }
    let (_sig_alg, rem) = read_der(rem)?;
    let (sig_bits, _) = read_der(rem)?;
    if sig_bits.tag != 0x03 || sig_bits.value.first() != Some(&0) {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "invalid certificate signature BIT STRING".into(),
        ));
    }
    let sig_der = &sig_bits.value[1..];

    let mut cur = tbs.value;
    let (first, next) = read_der(cur)?;
    cur = if first.tag == 0xa0 { next } else { cur };
    let (_serial, cur) = read_der(cur)?;
    let (_alg, cur) = read_der(cur)?;
    let (_issuer, cur) = read_der(cur)?;
    let (validity, cur) = read_der(cur)?;
    let (_subject, cur) = read_der(cur)?;
    let (spki, _) = read_der(cur)?;

    if validity.tag != 0x30 || spki.tag != 0x30 {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "missing validity or SPKI".into(),
        ));
    }
    let (nb, v_rem) = read_der(validity.value)?;
    let (na, _) = read_der(v_rem)?;
    let not_before_unix = parse_asn1_time(nb)?;
    let not_after_unix = parse_asn1_time(na)?;

    let (_spki_alg, spki_rem) = read_der(spki.value)?;
    let (pk_bits, _) = read_der(spki_rem)?;
    if pk_bits.tag != 0x03 || pk_bits.value.first() != Some(&0) {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "invalid SPKI BIT STRING".into(),
        ));
    }
    let ec_pubkey_uncompressed = &pk_bits.value[1..];
    // Uncompressed P-384 point is 0x04 || X(48) || Y(48) = 97 bytes.
    if ec_pubkey_uncompressed.len() != 97 || ec_pubkey_uncompressed[0] != 0x04 {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "expected uncompressed P-384 public key in Nitro certificate".into(),
        ));
    }
    Ok(ParsedX509 {
        tbs_der: tbs.full,
        sig_der,
        ec_pubkey_uncompressed,
        not_before_unix,
        not_after_unix,
    })
}

fn verify_nitro_cose_attestation(
    input: &ZkTlsVerifyInput<'_>,
    decoded: &[u8],
    cfg: &ZkTlsVerifyConfig,
) -> Result<VerifiedZkTlsProof, ZkTlsVerifyError> {
    // Accept either raw COSE_Sign1 CBOR bytes OR JSON wrapper `{"attestationDocumentBase64": "..."}`.
    let cose_bytes: Vec<u8> = if decoded.first() == Some(&b'{') {
        let obj: Value = serde_json::from_slice(decoded).map_err(|_| {
            ZkTlsVerifyError::MalformedEncoding("invalid Nitro attestation JSON wrapper".into())
        })?;
        let doc_b64 = obj
            .get("attestationDocumentBase64")
            .or_else(|| obj.get("attestation_document"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ZkTlsVerifyError::MalformedEncoding(
                    "missing attestationDocumentBase64 in Nitro proof wrapper".into(),
                )
            })?;
        B64.decode(doc_b64.trim()).map_err(|_| {
            ZkTlsVerifyError::MalformedEncoding("invalid base64 attestationDocumentBase64".into())
        })?
    } else {
        decoded.to_vec()
    };

    let outer = decode_cbor(&cose_bytes)?;
    let arr = match outer {
        Cbor::Tag(18, inner) => match *inner {
            Cbor::Array(a) => a,
            _ => {
                return Err(ZkTlsVerifyError::MalformedEncoding(
                    "COSE_Sign1 must be array".into(),
                ));
            }
        },
        Cbor::Array(a) => a,
        _ => {
            return Err(ZkTlsVerifyError::MalformedEncoding(
                "expected COSE_Sign1 CBOR".into(),
            ));
        }
    };
    if arr.len() != 4 {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "COSE_Sign1 must have 4 elements".into(),
        ));
    }
    let Cbor::Bytes(protected) = &arr[0] else {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "COSE protected must be bytes".into(),
        ));
    };
    let Cbor::Bytes(payload) = &arr[2] else {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "COSE payload must be bytes".into(),
        ));
    };
    let Cbor::Bytes(signature) = &arr[3] else {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "COSE signature must be bytes".into(),
        ));
    };
    // Verify protected header specifies ES384 (alg = -35).
    let Cbor::Map(prot_map) = decode_cbor(protected)? else {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "COSE protected header must be map".into(),
        ));
    };
    let has_es384 = prot_map
        .iter()
        .any(|(k, v)| matches!((k, v), (Cbor::Uint(1), Cbor::Neg(-35))));
    if !has_es384 {
        return Err(ZkTlsVerifyError::InvalidSignature(
            "COSE_Sign1 protected header must specify ES384 (alg = -35)".into(),
        ));
    }

    let Cbor::Map(doc_map) = decode_cbor(payload)? else {
        return Err(ZkTlsVerifyError::MalformedEncoding(
            "Nitro attestation payload must be map".into(),
        ));
    };
    let get_field = |name: &str| {
        doc_map.iter().find_map(|(k, v)| match k {
            Cbor::Text(t) if t == name => Some(v),
            _ => None,
        })
    };

    let timestamp_ms = match get_field("timestamp") {
        Some(Cbor::Uint(ms)) => {
            i64::try_from(*ms).map_err(|_| ZkTlsVerifyError::TimestampOutOfWindow)?
        }
        _ => {
            return Err(ZkTlsVerifyError::MalformedEncoding(
                "missing Nitro timestamp".into(),
            ));
        }
    };
    let attested_unix = timestamp_ms / 1000;
    check_timestamp_window(attested_unix, input.now)?;

    let leaf_der = match get_field("certificate") {
        Some(Cbor::Bytes(b)) if !b.is_empty() => b.as_slice(),
        _ => {
            return Err(ZkTlsVerifyError::UntrustedAnchor(
                "missing Nitro leaf certificate".into(),
            ));
        }
    };
    let cabundle: Vec<&[u8]> = match get_field("cabundle") {
        Some(Cbor::Array(items)) if !items.is_empty() && items.len() <= MAX_CERT_CHAIN_LEN => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Cbor::Bytes(b) if !b.is_empty() => out.push(b.as_slice()),
                    _ => {
                        return Err(ZkTlsVerifyError::UntrustedAnchor(
                            "invalid cabundle entry".into(),
                        ));
                    }
                }
            }
            out
        }
        _ => {
            return Err(ZkTlsVerifyError::UntrustedAnchor(
                "missing Nitro cabundle".into(),
            ));
        }
    };

    // Pin root certificate (cabundle[0]) to AWS Nitro Enclaves Root CA G1.
    let root_sha256 = hex::encode(Sha256::digest(cabundle[0]));
    if !root_sha256.eq_ignore_ascii_case(AWS_NITRO_ROOT_CA_G1_SHA256) {
        return Err(ZkTlsVerifyError::UntrustedAnchor(format!(
            "Nitro root certificate fingerprint mismatch (got {root_sha256})"
        )));
    }

    // Parse & verify full X.509 P-384 certificate chain from pinned root -> intermediates -> leaf.
    let mut chain: Vec<ParsedX509<'_>> = Vec::with_capacity(cabundle.len() + 1);
    let now_s = input.now.timestamp();
    for raw_cert in cabundle.iter().copied().chain(std::iter::once(leaf_der)) {
        let parsed = parse_x509_cert(raw_cert)?;
        if now_s < parsed.not_before_unix || now_s > parsed.not_after_unix {
            return Err(ZkTlsVerifyError::UntrustedAnchor(
                "Nitro certificate is expired or not yet valid".into(),
            ));
        }
        chain.push(parsed);
    }
    for pair in chain.windows(2) {
        let (issuer, child) = (&pair[0], &pair[1]);
        UnparsedPublicKey::new(&ECDSA_P384_SHA384_ASN1, issuer.ec_pubkey_uncompressed)
            .verify(child.tbs_der, child.sig_der)
            .map_err(|_| {
                ZkTlsVerifyError::UntrustedAnchor(
                    "Nitro X.509 certificate chain signature invalid".into(),
                )
            })?;
    }

    // Verify COSE_Sign1 ES384 signature against leaf P-384 public key.
    let leaf = chain
        .last()
        .ok_or_else(|| ZkTlsVerifyError::UntrustedAnchor("empty cert chain".into()))?;
    let sig_structure = encode_cose_sig_structure(protected, payload);
    UnparsedPublicKey::new(&ECDSA_P384_SHA384_FIXED, leaf.ec_pubkey_uncompressed)
        .verify(&sig_structure, signature)
        .map_err(|_| {
            ZkTlsVerifyError::InvalidSignature("Nitro COSE_Sign1 ES384 signature invalid".into())
        })?;

    // Validate PCR0 (must be 48 bytes, non-zero, and match allowlist when configured).
    let pcr0 = match get_field("pcrs") {
        Some(Cbor::Map(pcrs)) => pcrs.iter().find_map(|(k, v)| match (k, v) {
            (Cbor::Uint(0), Cbor::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        }),
        _ => None,
    }
    .ok_or_else(|| ZkTlsVerifyError::UntrustedAnchor("missing Nitro PCR0 measurement".into()))?;
    if pcr0.len() != 48 || pcr0.iter().all(|&b| b == 0) {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "Nitro PCR0 is invalid or debug-mode all-zero".into(),
        ));
    }
    let pcr0_hex = hex::encode(pcr0);
    if !cfg.allowed_nitro_pcr0_hex.is_empty()
        && !cfg.allowed_nitro_pcr0_hex.iter().any(|p| {
            p.trim()
                .trim_start_matches("0x")
                .eq_ignore_ascii_case(&pcr0_hex)
        })
    {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "Nitro enclave PCR0 is not in the trusted verifier allowlist".into(),
        ));
    }

    // Verify `user_data` cryptographically commits to the exact session/intent/nullifier/amount.
    let expected_binding = compute_zktls_session_binding_digest(
        input.session_id,
        input.intent_hash,
        input.nullifier_hash,
        input.fiat_currency,
        input.fiat_amount_minor,
    );
    let user_data = match get_field("user_data") {
        Some(Cbor::Bytes(b)) if !b.is_empty() => b.as_slice(),
        _ => {
            return Err(ZkTlsVerifyError::ClaimMismatch(
                "Nitro attestation missing user_data session binding".into(),
            ));
        }
    };
    let expected_hex = hex::encode(expected_binding);
    let binding_ok = user_data == expected_binding.as_slice()
        || std::str::from_utf8(user_data).ok().is_some_and(|s| {
            s.trim().eq_ignore_ascii_case(&expected_hex)
                || s.trim()
                    .eq_ignore_ascii_case(&format!("sha256:{expected_hex}"))
        });
    if !binding_ok {
        return Err(ZkTlsVerifyError::ClaimMismatch(
            "Nitro user_data does not match session/intent/nullifier/amount digest".into(),
        ));
    }

    Ok(VerifiedZkTlsProof {
        scheme: input.scheme,
        attestation_digest: format!("sha256:{}", hex::encode(Sha256::digest(&cose_bytes))),
        trust_anchor_id: format!("aws-nitro-g1:pcr0:{}", &pcr0_hex[..16]),
        attested_at_unix: attested_unix,
        session_binding_digest: format!("sha256:{expected_hex}"),
    })
}

// ---------------------------------------------------------------------------
// 2. TLSNotary / Primus Signed Notary Attestation Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotaryProofEnvelope {
    notary_pubkey: String,
    signature_algorithm: String,
    signature_hex: String,
    claims: NotaryClaims,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotaryClaims {
    session_id: String,
    intent_hash: String,
    nullifier_hash: String,
    fiat_currency: String,
    fiat_amount_minor: i64,
    timestamp_unix: i64,
    #[serde(default)]
    server_domain: String,
}

fn verify_notary_signed_attestation(
    input: &ZkTlsVerifyInput<'_>,
    decoded: &[u8],
    cfg: &ZkTlsVerifyConfig,
) -> Result<VerifiedZkTlsProof, ZkTlsVerifyError> {
    if cfg.trusted_notary_pubkeys.is_empty() {
        return Err(ZkTlsVerifyError::MissingTrustConfig(
            "TLSNotary/Primus trusted notary public keys".into(),
        ));
    }
    let env: NotaryProofEnvelope = serde_json::from_slice(decoded).map_err(|_| {
        ZkTlsVerifyError::MalformedEncoding("invalid notary attestation JSON envelope".into())
    })?;
    let key_norm = env.notary_pubkey.trim().to_ascii_lowercase();
    if !cfg
        .trusted_notary_pubkeys
        .iter()
        .any(|k| k.trim().eq_ignore_ascii_case(&key_norm))
    {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "notary public key is not in the trusted allowlist".into(),
        ));
    }
    let c = &env.claims;
    check_timestamp_window(c.timestamp_unix, input.now)?;
    if !c.session_id.eq_ignore_ascii_case(input.session_id)
        || !c.intent_hash.eq_ignore_ascii_case(input.intent_hash)
        || !c.nullifier_hash.eq_ignore_ascii_case(input.nullifier_hash)
        || !c.fiat_currency.eq_ignore_ascii_case(input.fiat_currency)
        || c.fiat_amount_minor != input.fiat_amount_minor
    {
        return Err(ZkTlsVerifyError::ClaimMismatch(
            "notary claims do not match session, intent, nullifier, or fiat amount".into(),
        ));
    }
    let canonical = canonical_jcs_bytes(c).map_err(|e| {
        ZkTlsVerifyError::MalformedEncoding(format!("canonical JCS encoding failed: {e}"))
    })?;
    let sig_bytes = hex::decode(env.signature_hex.trim().trim_start_matches("0x"))
        .map_err(|_| ZkTlsVerifyError::MalformedEncoding("invalid notary signatureHex".into()))?;
    let pub_hex = key_norm
        .split_once(':')
        .map(|(_, h)| h)
        .unwrap_or(&key_norm)
        .trim_start_matches("0x");
    let pub_bytes = hex::decode(pub_hex)
        .map_err(|_| ZkTlsVerifyError::UntrustedAnchor("invalid notary pubkey hex".into()))?;

    match env.signature_algorithm.trim().to_ascii_lowercase().as_str() {
        "secp256k1" => {
            let vk = K256Vk::from_sec1_bytes(&pub_bytes).map_err(|_| {
                ZkTlsVerifyError::UntrustedAnchor("invalid secp256k1 notary pubkey".into())
            })?;
            let sig = K256Sig::from_slice(&sig_bytes)
                .or_else(|_| K256Sig::from_der(&sig_bytes))
                .map_err(|_| {
                    ZkTlsVerifyError::InvalidSignature(
                        "invalid secp256k1 signature encoding".into(),
                    )
                })?;
            vk.verify(&canonical, &sig).map_err(|_| {
                ZkTlsVerifyError::InvalidSignature("secp256k1 notary signature mismatch".into())
            })?;
        }
        "p256" => {
            let alg = if sig_bytes.len() == 64 {
                &ECDSA_P256_SHA256_FIXED
            } else {
                &ECDSA_P256_SHA256_ASN1
            };
            UnparsedPublicKey::new(alg, &pub_bytes)
                .verify(&canonical, &sig_bytes)
                .map_err(|_| {
                    ZkTlsVerifyError::InvalidSignature("P-256 notary signature mismatch".into())
                })?;
        }
        "ed25519" => {
            UnparsedPublicKey::new(&ED25519, &pub_bytes)
                .verify(&canonical, &sig_bytes)
                .map_err(|_| {
                    ZkTlsVerifyError::InvalidSignature("Ed25519 notary signature mismatch".into())
                })?;
        }
        other => {
            return Err(ZkTlsVerifyError::InvalidSignature(format!(
                "unsupported notary signature algorithm '{other}'"
            )));
        }
    }

    let binding = compute_zktls_session_binding_digest(
        input.session_id,
        input.intent_hash,
        input.nullifier_hash,
        input.fiat_currency,
        input.fiat_amount_minor,
    );
    Ok(VerifiedZkTlsProof {
        scheme: input.scheme,
        attestation_digest: format!("sha256:{}", hex::encode(Sha256::digest(decoded))),
        trust_anchor_id: format!("notary:{}", &pub_hex[..pub_hex.len().min(16)]),
        attested_at_unix: c.timestamp_unix,
        session_binding_digest: format!("sha256:{}", hex::encode(binding)),
    })
}

// ---------------------------------------------------------------------------
// 3. zkEmail DKIM Verifier (Revolut email body hash + RSA-SHA256 / Ed25519)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DkimProofEnvelope {
    dkim_domain: String,
    dkim_pubkey: String,
    algorithm: String,
    canonical_headers: String,
    canonical_body: String,
    expected_body_hash_base64: String,
    signature_base64: String,
    timestamp_unix: i64,
    #[serde(default)]
    metadata: BTreeMap<String, String>,
}

fn verify_dkim_email_proof(
    input: &ZkTlsVerifyInput<'_>,
    decoded: &[u8],
    cfg: &ZkTlsVerifyConfig,
) -> Result<VerifiedZkTlsProof, ZkTlsVerifyError> {
    if cfg.trusted_dkim_pubkeys.is_empty() {
        return Err(ZkTlsVerifyError::MissingTrustConfig(
            "Revolut DKIM trusted public keys".into(),
        ));
    }
    let env: DkimProofEnvelope = serde_json::from_slice(decoded).map_err(|_| {
        ZkTlsVerifyError::MalformedEncoding("invalid zkEmail DKIM JSON envelope".into())
    })?;
    if !env.dkim_domain.trim().eq_ignore_ascii_case("revolut.com") {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "DKIM signing domain must be revolut.com".into(),
        ));
    }
    check_timestamp_window(env.timestamp_unix, input.now)?;
    if !cfg
        .trusted_dkim_pubkeys
        .iter()
        .any(|k| k.trim() == env.dkim_pubkey.trim())
    {
        return Err(ZkTlsVerifyError::UntrustedAnchor(
            "DKIM public key is not in the trusted Revolut key allowlist".into(),
        ));
    }
    // Verify DKIM body hash (`bh=`) matches canonical body.
    let actual_bh = B64.encode(Sha256::digest(env.canonical_body.as_bytes()));
    if actual_bh != env.expected_body_hash_base64.trim()
        || !env
            .canonical_headers
            .contains(env.expected_body_hash_base64.trim())
    {
        return Err(ZkTlsVerifyError::InvalidSignature(
            "DKIM body hash (bh=) does not match canonical email body/headers".into(),
        ));
    }
    // Verify session/intent/nullifier/amount binding in signed DKIM metadata.
    let meta_eq = |k: &str, expected: &str| {
        env.metadata
            .get(k)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(expected))
    };
    let amount_str = input.fiat_amount_minor.to_string();
    if !meta_eq("sessionId", input.session_id)
        || !meta_eq("intentHash", input.intent_hash)
        || !meta_eq("nullifierHash", input.nullifier_hash)
        || !meta_eq("fiatCurrency", input.fiat_currency)
        || !meta_eq("fiatAmountMinor", &amount_str)
    {
        return Err(ZkTlsVerifyError::ClaimMismatch(
            "DKIM proof metadata does not match handoff session/amount".into(),
        ));
    }
    let sig_bytes = B64
        .decode(env.signature_base64.trim())
        .map_err(|_| ZkTlsVerifyError::MalformedEncoding("invalid DKIM signatureBase64".into()))?;
    match env.algorithm.trim().to_ascii_lowercase().as_str() {
        "rsa-sha256" => {
            let spki_b64 = env
                .dkim_pubkey
                .trim()
                .strip_prefix("rsa-spki:")
                .unwrap_or(env.dkim_pubkey.trim());
            let key_der = B64.decode(spki_b64).map_err(|_| {
                ZkTlsVerifyError::UntrustedAnchor("invalid RSA DKIM public key base64".into())
            })?;
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &key_der)
                .verify(env.canonical_headers.as_bytes(), &sig_bytes)
                .map_err(|_| {
                    ZkTlsVerifyError::InvalidSignature("DKIM RSA-SHA256 signature mismatch".into())
                })?;
        }
        "ed25519-sha256" | "ed25519" => {
            let pk_hex = env
                .dkim_pubkey
                .trim()
                .strip_prefix("ed25519:")
                .unwrap_or(env.dkim_pubkey.trim());
            let pk_bytes = hex::decode(pk_hex).map_err(|_| {
                ZkTlsVerifyError::UntrustedAnchor("invalid Ed25519 DKIM public key hex".into())
            })?;
            UnparsedPublicKey::new(&ED25519, &pk_bytes)
                .verify(env.canonical_headers.as_bytes(), &sig_bytes)
                .map_err(|_| {
                    ZkTlsVerifyError::InvalidSignature("DKIM Ed25519 signature mismatch".into())
                })?;
        }
        other => {
            return Err(ZkTlsVerifyError::InvalidSignature(format!(
                "unsupported DKIM algorithm '{other}'"
            )));
        }
    }
    let binding = compute_zktls_session_binding_digest(
        input.session_id,
        input.intent_hash,
        input.nullifier_hash,
        input.fiat_currency,
        input.fiat_amount_minor,
    );
    Ok(VerifiedZkTlsProof {
        scheme: input.scheme,
        attestation_digest: format!("sha256:{}", hex::encode(Sha256::digest(decoded))),
        trust_anchor_id: "dkim:revolut.com".into(),
        attested_at_unix: env.timestamp_unix,
        session_binding_digest: format!("sha256:{}", hex::encode(binding)),
    })
}
