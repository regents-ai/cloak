//! Real cryptographic zkTLS proof verifier for Revolut → Aztec handoffs.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, TimeZone, Utc};
use k256::ecdsa::{Signature as K256Sig, VerifyingKey as K256Vk, signature::Verifier as _};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED, ECDSA_P384_SHA384_ASN1,
    ECDSA_P384_SHA384_FIXED, ED25519, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey,
    VerificationAlgorithm,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::aztec::handoff::AztecZkTlsScheme;
use crate::aztec::zkmoney::{cbor_read_arg, cbor_write_head};
use crate::integration_kit::strip_0x;
use crate::jcs::canonical_jcs_bytes;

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
    pub allowed_nitro_pcr0_hex: Vec<String>,
    pub trusted_notary_pubkeys: Vec<String>,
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

fn malformed(m: impl Into<String>) -> ZkTlsVerifyError {
    ZkTlsVerifyError::MalformedEncoding(m.into())
}
fn untrusted(m: impl Into<String>) -> ZkTlsVerifyError {
    ZkTlsVerifyError::UntrustedAnchor(m.into())
}
fn bad_sig(m: impl Into<String>) -> ZkTlsVerifyError {
    ZkTlsVerifyError::InvalidSignature(m.into())
}
fn mismatch(m: impl Into<String>) -> ZkTlsVerifyError {
    ZkTlsVerifyError::ClaimMismatch(m.into())
}
fn sha256_prefixed(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

fn verify_ring(
    alg: &'static dyn VerificationAlgorithm,
    pubkey: &[u8],
    msg: &[u8],
    sig: &[u8],
    err: ZkTlsVerifyError,
) -> Result<(), ZkTlsVerifyError> {
    UnparsedPublicKey::new(alg, pubkey)
        .verify(msg, sig)
        .map_err(|_| err)
}

/// Deterministic SHA-256 commitment binding session, intent, nullifier, currency, and amount.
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

fn finish_verified(
    input: &ZkTlsVerifyInput<'_>,
    attestation_bytes: &[u8],
    trust_anchor_id: String,
    attested_at_unix: i64,
    binding_hex: Option<String>,
) -> VerifiedZkTlsProof {
    let hex_binding = binding_hex.unwrap_or_else(|| {
        hex::encode(compute_zktls_session_binding_digest(
            input.session_id,
            input.intent_hash,
            input.nullifier_hash,
            input.fiat_currency,
            input.fiat_amount_minor,
        ))
    });
    VerifiedZkTlsProof {
        scheme: input.scheme,
        attestation_digest: sha256_prefixed(attestation_bytes),
        trust_anchor_id,
        attested_at_unix,
        session_binding_digest: format!("sha256:{hex_binding}"),
    }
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
    let decoded = B64
        .decode(raw_b64)
        .map_err(|_| malformed("invalid base64 proofPayloadBase64"))?;
    if decoded.is_empty() || decoded.len() > MAX_PROOF_PAYLOAD_BYTES {
        return Err(ZkTlsVerifyError::PayloadSize);
    }
    let b64_commit =
        sha256_prefixed(format!("{}:{raw_b64}", input.session_id.to_ascii_lowercase()).as_bytes());
    let raw_commit = sha256_prefixed(&decoded);
    if !input.proof_commitment.eq_ignore_ascii_case(&b64_commit)
        && !input.proof_commitment.eq_ignore_ascii_case(&raw_commit)
    {
        return Err(mismatch(
            "proofCommitment does not match SHA-256 of submitted proof payload",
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

// 1. AWS Nitro Enclave COSE_Sign1 + CBOR + ASN.1 DER X.509 Chain Verifier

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
        return Err(malformed("trailing CBOR bytes"));
    }
    Ok(val)
}

fn cbor_take_slice<'a>(
    buf: &'a [u8],
    pos: &mut usize,
    arg: u64,
    what: &str,
) -> Result<&'a [u8], ZkTlsVerifyError> {
    let len = usize::try_from(arg).map_err(|_| malformed(format!("CBOR {what} length")))?;
    let end = pos
        .checked_add(len)
        .ok_or_else(|| malformed(format!("CBOR {what} overflow")))?;
    let slice = buf
        .get(*pos..end)
        .ok_or_else(|| malformed(format!("truncated CBOR {what}")))?;
    *pos = end;
    Ok(slice)
}

fn parse_cbor(buf: &[u8], pos: &mut usize, depth: usize) -> Result<Cbor, ZkTlsVerifyError> {
    if depth > MAX_CBOR_DEPTH {
        return Err(malformed("CBOR nesting too deep"));
    }
    let head = *buf
        .get(*pos)
        .ok_or_else(|| malformed("unexpected CBOR EOF"))?;
    *pos += 1;
    let major = head >> 5;
    let addl = head & 0x1f;
    if major == 7 {
        let skip = match addl {
            0..=23 => 0usize,
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return Err(malformed("invalid or indefinite CBOR simple value")),
        };
        let end = pos
            .checked_add(skip)
            .filter(|&e| e <= buf.len())
            .ok_or_else(|| malformed("truncated CBOR simple"))?;
        *pos = end;
        return Ok(Cbor::Simple);
    }
    let arg = cbor_read_arg(buf, pos, addl).ok_or_else(|| {
        malformed(if addl > 27 {
            "indefinite-length CBOR is not permitted"
        } else {
            "truncated CBOR integer"
        })
    })?;
    match major {
        0 => Ok(Cbor::Uint(arg)),
        1 => i64::try_from(arg)
            .ok()
            .and_then(|v| (-1i64).checked_sub(v))
            .map(Cbor::Neg)
            .ok_or_else(|| malformed("CBOR negative overflow")),
        2 => Ok(Cbor::Bytes(
            cbor_take_slice(buf, pos, arg, "bytes")?.to_vec(),
        )),
        3 => String::from_utf8(cbor_take_slice(buf, pos, arg, "text")?.to_vec())
            .map(Cbor::Text)
            .map_err(|_| malformed("invalid UTF-8 in CBOR")),
        4 => {
            let len = usize::try_from(arg)
                .ok()
                .filter(|&l| l <= 64)
                .ok_or_else(|| malformed("CBOR array too large"))?;
            (0..len)
                .map(|_| parse_cbor(buf, pos, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Cbor::Array)
        }
        5 => {
            let len = usize::try_from(arg)
                .ok()
                .filter(|&l| l <= 64)
                .ok_or_else(|| malformed("CBOR map too large"))?;
            (0..len)
                .map(|_| {
                    Ok((
                        parse_cbor(buf, pos, depth + 1)?,
                        parse_cbor(buf, pos, depth + 1)?,
                    ))
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Cbor::Map)
        }
        6 => Ok(Cbor::Tag(arg, Box::new(parse_cbor(buf, pos, depth + 1)?))),
        _ => Err(malformed("unsupported CBOR type")),
    }
}

fn encode_cose_sig_structure(protected: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + protected.len() + payload.len());
    cbor_write_head(&mut out, 4, 4);
    for (major, slice) in [
        (3, b"Signature1".as_slice()),
        (2, protected),
        (2, &[]),
        (2, payload),
    ] {
        cbor_write_head(&mut out, major, slice.len() as u64);
        out.extend_from_slice(slice);
    }
    out
}

struct DerElem<'a> {
    tag: u8,
    full: &'a [u8],
    value: &'a [u8],
}

fn read_der(input: &[u8]) -> Result<(DerElem<'_>, &[u8]), ZkTlsVerifyError> {
    let err = || untrusted("malformed DER X.509 certificate");
    let (&tag, &len_byte) = (
        input.first().ok_or_else(err)?,
        input.get(1).ok_or_else(err)?,
    );
    let (hdr_len, val_len) = if (len_byte & 0x80) == 0 {
        (2usize, usize::from(len_byte))
    } else {
        let count = usize::from(len_byte & 0x7f);
        if count == 0 || count > 4 {
            return Err(err());
        }
        let slice = input.get(2..2 + count).ok_or_else(err)?;
        (
            2 + count,
            slice.iter().fold(0usize, |l, &b| (l << 8) | usize::from(b)),
        )
    };
    let end = hdr_len
        .checked_add(val_len)
        .filter(|&e| e <= input.len())
        .ok_or_else(err)?;
    Ok((
        DerElem {
            tag,
            full: &input[..end],
            value: &input[hdr_len..end],
        },
        &input[end..],
    ))
}

const OID_ECDSA_WITH_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_SECP384R1: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];

#[derive(Default)]
struct X509Extensions {
    is_ca: bool,
    path_len_constraint: Option<usize>,
    has_key_usage: bool,
    digital_signature: bool,
    key_cert_sign: bool,
}

struct ParsedX509<'a> {
    tbs_der: &'a [u8],
    sig_der: &'a [u8],
    issuer_der: &'a [u8],
    subject_der: &'a [u8],
    ec_pubkey_uncompressed: &'a [u8],
    not_before_unix: i64,
    not_after_unix: i64,
    ext: X509Extensions,
}

fn parse_asn1_time(elem: DerElem<'_>) -> Result<i64, ZkTlsVerifyError> {
    let digits = std::str::from_utf8(elem.value)
        .map_err(|_| untrusted("invalid X.509 time"))?
        .strip_suffix('Z')
        .ok_or_else(|| untrusted("non-UTC X.509 time"))?;
    let (year, rest) = match (elem.tag, digits.len()) {
        (0x17, 12) => {
            let yy: i32 = digits[0..2]
                .parse()
                .map_err(|_| untrusted("bad UTCTime year"))?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &digits[2..])
        }
        (0x18, 14) => (
            digits[0..4]
                .parse()
                .map_err(|_| untrusted("bad GeneralizedTime year"))?,
            &digits[4..],
        ),
        _ => return Err(untrusted("unsupported X.509 validity timestamp")),
    };
    let p = |i: usize| {
        rest[i..i + 2]
            .parse::<u32>()
            .map_err(|_| untrusted("bad X.509 time field"))
    };
    Utc.with_ymd_and_hms(year, p(0)?, p(2)?, p(4)?, p(6)?, p(8)?)
        .single()
        .map(|dt| dt.timestamp())
        .ok_or_else(|| untrusted("invalid X.509 calendar date"))
}

fn parse_x509_extensions(ext_wrapper_value: &[u8]) -> Result<X509Extensions, ZkTlsVerifyError> {
    let (ext_seq, ext_tail) = read_der(ext_wrapper_value)?;
    if ext_seq.tag != 0x30 || !ext_tail.is_empty() {
        return Err(untrusted("invalid X.509 Extensions SEQUENCE"));
    }
    let mut out = X509Extensions::default();
    let mut rem = ext_seq.value;
    while !rem.is_empty() {
        let (ext, next) = read_der(rem)?;
        rem = next;
        if ext.tag != 0x30 {
            return Err(untrusted("invalid X.509 Extension entry"));
        }
        let (oid, er) = read_der(ext.value)?;
        if oid.tag != 0x06 {
            return Err(untrusted("invalid X.509 Extension OID"));
        }
        let (maybe_crit, er2) = read_der(er)?;
        let val_octets = if maybe_crit.tag == 0x01 {
            read_der(er2)?.0
        } else {
            maybe_crit
        };
        if val_octets.tag != 0x04 {
            return Err(untrusted("invalid X.509 Extension OCTET STRING"));
        }
        if oid.value == OID_BASIC_CONSTRAINTS {
            let (bc_seq, _) = read_der(val_octets.value)?;
            if bc_seq.tag != 0x30 {
                return Err(untrusted("invalid BasicConstraints SEQUENCE"));
            }
            let mut bcur = bc_seq.value;
            if !bcur.is_empty() {
                let (first, bnext) = read_der(bcur)?;
                if first.tag == 0x01 {
                    out.is_ca = first.value.first().copied().unwrap_or(0) != 0;
                    bcur = bnext;
                }
            }
            if !bcur.is_empty() {
                let (pl, _) = read_der(bcur)?;
                if pl.tag == 0x02
                    && !pl.value.is_empty()
                    && pl.value.len() <= 2
                    && pl.value[0] < 0x80
                {
                    out.path_len_constraint = Some(
                        pl.value
                            .iter()
                            .fold(0usize, |n, &b| (n << 8) | usize::from(b)),
                    );
                }
            }
        } else if oid.value == OID_KEY_USAGE {
            let (ku_bits, _) = read_der(val_octets.value)?;
            if ku_bits.tag != 0x03 || ku_bits.value.len() < 2 {
                return Err(untrusted("invalid KeyUsage BIT STRING"));
            }
            out.has_key_usage = true;
            let b0 = ku_bits.value[1];
            out.digital_signature = (b0 & 0x80) != 0;
            out.key_cert_sign = (b0 & 0x04) != 0;
        }
    }
    Ok(out)
}

fn parse_x509_cert(der: &[u8]) -> Result<ParsedX509<'_>, ZkTlsVerifyError> {
    let (cert_seq, tail) = read_der(der)?;
    if cert_seq.tag != 0x30 || !tail.is_empty() {
        return Err(untrusted("invalid X.509 outer SEQUENCE"));
    }
    let (tbs, rem) = read_der(cert_seq.value)?;
    if tbs.tag != 0x30 {
        return Err(untrusted("invalid tbsCertificate"));
    }
    let (outer_sig_alg, rem) = read_der(rem)?;
    let (sig_bits, sig_tail) = read_der(rem)?;
    if outer_sig_alg.tag != 0x30 || !sig_tail.is_empty() {
        return Err(untrusted("invalid certificate signatureAlgorithm"));
    }
    let (outer_alg_oid, _) = read_der(outer_sig_alg.value)?;
    if outer_alg_oid.tag != 0x06 || outer_alg_oid.value != OID_ECDSA_WITH_SHA384 {
        return Err(untrusted("Nitro certificate must use ecdsa-with-SHA384"));
    }
    if sig_bits.tag != 0x03 || sig_bits.value.first() != Some(&0) {
        return Err(untrusted("invalid certificate signature BIT STRING"));
    }
    let (first, next) = read_der(tbs.value)?;
    let cur = if first.tag == 0xa0 { next } else { tbs.value };
    let (_, cur) = read_der(cur)?;
    let (tbs_sig_alg, cur) = read_der(cur)?;
    if tbs_sig_alg.full != outer_sig_alg.full {
        return Err(untrusted("tbsCertificate signature algorithm mismatch"));
    }
    let (issuer, cur) = read_der(cur)?;
    let (validity, cur) = read_der(cur)?;
    let (subject, cur) = read_der(cur)?;
    let (spki, mut ext_cur) = read_der(cur)?;
    if issuer.tag != 0x30 || subject.tag != 0x30 || validity.tag != 0x30 || spki.tag != 0x30 {
        return Err(untrusted("missing issuer, subject, validity, or SPKI"));
    }
    let (nb, v_rem) = read_der(validity.value)?;
    let (na, _) = read_der(v_rem)?;
    let (spki_alg, spki_rem) = read_der(spki.value)?;
    if spki_alg.tag != 0x30 {
        return Err(untrusted("invalid SPKI algorithm SEQUENCE"));
    }
    let (pk_oid, pk_params_rem) = read_der(spki_alg.value)?;
    let (curve_oid, _) = read_der(pk_params_rem)?;
    if pk_oid.tag != 0x06
        || pk_oid.value != OID_EC_PUBLIC_KEY
        || curve_oid.tag != 0x06
        || curve_oid.value != OID_SECP384R1
    {
        return Err(untrusted(
            "Nitro certificate SPKI must specify id-ecPublicKey with secp384r1",
        ));
    }
    let (pk_bits, _) = read_der(spki_rem)?;
    if pk_bits.tag != 0x03 || pk_bits.value.first() != Some(&0) {
        return Err(untrusted("invalid SPKI BIT STRING"));
    }
    let ec_pubkey_uncompressed = &pk_bits.value[1..];
    if ec_pubkey_uncompressed.len() != 97 || ec_pubkey_uncompressed[0] != 0x04 {
        return Err(untrusted(
            "expected uncompressed P-384 public key in Nitro certificate",
        ));
    }
    let mut ext = X509Extensions::default();
    while !ext_cur.is_empty() {
        let (field, next) = read_der(ext_cur)?;
        ext_cur = next;
        if field.tag == 0xa3 {
            ext = parse_x509_extensions(field.value)?;
        }
    }
    Ok(ParsedX509 {
        tbs_der: tbs.full,
        sig_der: &sig_bits.value[1..],
        issuer_der: issuer.full,
        subject_der: subject.full,
        ec_pubkey_uncompressed,
        not_before_unix: parse_asn1_time(nb)?,
        not_after_unix: parse_asn1_time(na)?,
        ext,
    })
}

fn verify_nitro_cose_attestation(
    input: &ZkTlsVerifyInput<'_>,
    decoded: &[u8],
    cfg: &ZkTlsVerifyConfig,
) -> Result<VerifiedZkTlsProof, ZkTlsVerifyError> {
    if cfg.allowed_nitro_pcr0_hex.is_empty() {
        return Err(ZkTlsVerifyError::MissingTrustConfig(
            "AWS Nitro enclave PCR0 allowlist".into(),
        ));
    }
    let cose_bytes: Vec<u8> = if decoded.first() == Some(&b'{') {
        let obj: Value = serde_json::from_slice(decoded)
            .map_err(|_| malformed("invalid Nitro attestation JSON wrapper"))?;
        let doc_b64 = obj
            .get("attestationDocumentBase64")
            .or_else(|| obj.get("attestation_document"))
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("missing attestationDocumentBase64 in Nitro proof wrapper"))?;
        B64.decode(doc_b64.trim())
            .map_err(|_| malformed("invalid base64 attestationDocumentBase64"))?
    } else {
        decoded.to_vec()
    };
    let arr = match decode_cbor(&cose_bytes)? {
        Cbor::Tag(18, inner) => match *inner {
            Cbor::Array(a) => a,
            _ => return Err(malformed("COSE_Sign1 must be array")),
        },
        Cbor::Array(a) => a,
        _ => return Err(malformed("expected COSE_Sign1 CBOR")),
    };
    let [
        Cbor::Bytes(protected),
        _,
        Cbor::Bytes(payload),
        Cbor::Bytes(signature),
    ] = arr.as_slice()
    else {
        return Err(malformed(
            "COSE_Sign1 must have 4 elements with byte protected/payload/signature",
        ));
    };
    let Cbor::Map(prot_map) = decode_cbor(protected)? else {
        return Err(malformed("COSE protected header must be map"));
    };
    if !prot_map
        .iter()
        .any(|p| matches!(p, (Cbor::Uint(1), Cbor::Neg(-35))))
    {
        return Err(bad_sig(
            "COSE_Sign1 protected header must specify ES384 (alg = -35)",
        ));
    }
    let Cbor::Map(doc_map) = decode_cbor(payload)? else {
        return Err(malformed("Nitro attestation payload must be map"));
    };
    let get = |name: &str| {
        doc_map.iter().find_map(|(k, v)| match k {
            Cbor::Text(t) if t == name => Some(v),
            _ => None,
        })
    };
    let attested_unix = match get("timestamp") {
        Some(Cbor::Uint(ms)) => {
            i64::try_from(*ms).map_err(|_| ZkTlsVerifyError::TimestampOutOfWindow)? / 1000
        }
        _ => return Err(malformed("missing Nitro timestamp")),
    };
    check_timestamp_window(attested_unix, input.now)?;
    let Some(Cbor::Bytes(leaf_der)) =
        get("certificate").filter(|v| matches!(v, Cbor::Bytes(b) if !b.is_empty()))
    else {
        return Err(untrusted("missing Nitro leaf certificate"));
    };
    let Some(Cbor::Array(ca_items)) = get("cabundle")
        .filter(|v| matches!(v, Cbor::Array(a) if !a.is_empty() && a.len() <= MAX_CERT_CHAIN_LEN))
    else {
        return Err(untrusted("missing Nitro cabundle"));
    };
    let cabundle: Vec<&[u8]> = ca_items
        .iter()
        .map(|item| match item {
            Cbor::Bytes(b) if !b.is_empty() => Ok(b.as_slice()),
            _ => Err(untrusted("invalid cabundle entry")),
        })
        .collect::<Result<_, _>>()?;
    let root_sha256 = hex::encode(Sha256::digest(cabundle[0]));
    if !root_sha256.eq_ignore_ascii_case(AWS_NITRO_ROOT_CA_G1_SHA256) {
        return Err(untrusted(format!(
            "Nitro root certificate fingerprint mismatch (got {root_sha256})"
        )));
    }
    let now_s = input.now.timestamp();
    let chain: Vec<ParsedX509<'_>> = cabundle
        .iter()
        .copied()
        .chain(std::iter::once(leaf_der.as_slice()))
        .map(|raw| {
            let parsed = parse_x509_cert(raw)?;
            if now_s < parsed.not_before_unix || now_s > parsed.not_after_unix {
                return Err(untrusted("Nitro certificate is expired or not yet valid"));
            }
            Ok(parsed)
        })
        .collect::<Result<_, _>>()?;
    let root = chain.first().ok_or_else(|| untrusted("empty cert chain"))?;
    if !root.ext.is_ca
        || root.issuer_der != root.subject_der
        || (root.ext.has_key_usage && !root.ext.key_cert_sign)
    {
        return Err(untrusted(
            "Nitro root certificate missing CA constraints or self-issuance",
        ));
    }
    verify_ring(
        &ECDSA_P384_SHA384_ASN1,
        root.ec_pubkey_uncompressed,
        root.tbs_der,
        root.sig_der,
        untrusted("Nitro root self-signature invalid"),
    )?;
    for (idx, pair) in chain.windows(2).enumerate() {
        let (issuer, child) = (&pair[0], &pair[1]);
        if !issuer.ext.is_ca || (issuer.ext.has_key_usage && !issuer.ext.key_cert_sign) {
            return Err(untrusted(
                "Nitro issuing certificate lacks BasicConstraints CA:TRUE or keyCertSign",
            ));
        }
        if let Some(max_inter) = issuer.ext.path_len_constraint {
            let remaining_intermediates = chain.len().saturating_sub(idx + 2);
            if remaining_intermediates > max_inter {
                return Err(untrusted("Nitro X.509 pathLenConstraint exceeded"));
            }
        }
        if child.issuer_der != issuer.subject_der {
            return Err(untrusted(
                "Nitro X.509 Issuer DN does not match parent Subject DN",
            ));
        }
        verify_ring(
            &ECDSA_P384_SHA384_ASN1,
            issuer.ec_pubkey_uncompressed,
            child.tbs_der,
            child.sig_der,
            untrusted("Nitro X.509 certificate chain signature invalid"),
        )?;
    }
    let leaf = chain.last().ok_or_else(|| untrusted("empty cert chain"))?;
    if leaf.ext.is_ca || (leaf.ext.has_key_usage && !leaf.ext.digital_signature) {
        return Err(untrusted(
            "Nitro leaf certificate must be a non-CA signing certificate",
        ));
    }
    verify_ring(
        &ECDSA_P384_SHA384_FIXED,
        leaf.ec_pubkey_uncompressed,
        &encode_cose_sig_structure(protected, payload),
        signature,
        bad_sig("Nitro COSE_Sign1 ES384 signature invalid"),
    )?;
    let pcr0 = match get("pcrs") {
        Some(Cbor::Map(pcrs)) => pcrs.iter().find_map(|(k, v)| match (k, v) {
            (Cbor::Uint(0), Cbor::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        }),
        _ => None,
    }
    .ok_or_else(|| untrusted("missing Nitro PCR0 measurement"))?;
    if pcr0.len() != 48 || pcr0.iter().all(|&b| b == 0) {
        return Err(untrusted("Nitro PCR0 is invalid or debug-mode all-zero"));
    }
    let pcr0_hex = hex::encode(pcr0);
    if !cfg
        .allowed_nitro_pcr0_hex
        .iter()
        .any(|p| strip_0x(p).eq_ignore_ascii_case(&pcr0_hex))
    {
        return Err(untrusted(
            "Nitro enclave PCR0 is not in the trusted verifier allowlist",
        ));
    }
    let expected_binding = compute_zktls_session_binding_digest(
        input.session_id,
        input.intent_hash,
        input.nullifier_hash,
        input.fiat_currency,
        input.fiat_amount_minor,
    );
    let Some(Cbor::Bytes(user_data)) =
        get("user_data").filter(|v| matches!(v, Cbor::Bytes(b) if !b.is_empty()))
    else {
        return Err(mismatch(
            "Nitro attestation missing user_data session binding",
        ));
    };
    let expected_hex = hex::encode(expected_binding);
    let binding_ok = user_data.as_slice() == expected_binding.as_slice()
        || std::str::from_utf8(user_data).ok().is_some_and(|s| {
            let t = s.trim();
            t.eq_ignore_ascii_case(&expected_hex)
                || t.eq_ignore_ascii_case(&format!("sha256:{expected_hex}"))
        });
    if !binding_ok {
        return Err(mismatch(
            "Nitro user_data does not match session/intent/nullifier/amount digest",
        ));
    }
    Ok(finish_verified(
        input,
        &cose_bytes,
        format!("aws-nitro-g1:pcr0:{}", &pcr0_hex[..16]),
        attested_unix,
        Some(expected_hex),
    ))
}

// 2. TLSNotary / Primus Signed Notary Attestation Verifier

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
    let env: NotaryProofEnvelope = serde_json::from_slice(decoded)
        .map_err(|_| malformed("invalid notary attestation JSON envelope"))?;
    let key_norm = env.notary_pubkey.trim().to_ascii_lowercase();
    if !cfg
        .trusted_notary_pubkeys
        .iter()
        .any(|k| k.trim().eq_ignore_ascii_case(&key_norm))
    {
        return Err(untrusted(
            "notary public key is not in the trusted allowlist",
        ));
    }
    let c = &env.claims;
    check_timestamp_window(c.timestamp_unix, input.now)?;
    let domain = c.server_domain.trim().to_ascii_lowercase();
    if domain != "revolut.com" && !domain.ends_with(".revolut.com") {
        return Err(mismatch(
            "notary serverDomain must be revolut.com or a revolut.com subdomain",
        ));
    }
    if !c.session_id.eq_ignore_ascii_case(input.session_id)
        || !c.intent_hash.eq_ignore_ascii_case(input.intent_hash)
        || !c.nullifier_hash.eq_ignore_ascii_case(input.nullifier_hash)
        || !c.fiat_currency.eq_ignore_ascii_case(input.fiat_currency)
        || c.fiat_amount_minor != input.fiat_amount_minor
    {
        return Err(mismatch(
            "notary claims do not match session, intent, nullifier, or fiat amount",
        ));
    }
    let canonical = canonical_jcs_bytes(c)
        .map_err(|e| malformed(format!("canonical JCS encoding failed: {e}")))?;
    let sig_bytes = hex::decode(strip_0x(&env.signature_hex))
        .map_err(|_| malformed("invalid notary signatureHex"))?;
    let (key_prefix, raw_pub_hex) = key_norm.split_once(':').ok_or_else(|| {
        untrusted("notaryPubkey must include explicit algorithm prefix (secp256k1:/p256:/ed25519:)")
    })?;
    let sig_alg = env.signature_algorithm.trim().to_ascii_lowercase();
    if key_prefix != sig_alg {
        return Err(bad_sig(
            "notaryPubkey prefix does not match signatureAlgorithm",
        ));
    }
    let pub_hex = strip_0x(raw_pub_hex);
    let pub_bytes = hex::decode(pub_hex).map_err(|_| untrusted("invalid notary pubkey hex"))?;
    match sig_alg.as_str() {
        "secp256k1" => {
            let vk = K256Vk::from_sec1_bytes(&pub_bytes)
                .map_err(|_| untrusted("invalid secp256k1 notary pubkey"))?;
            let sig = K256Sig::from_slice(&sig_bytes)
                .or_else(|_| K256Sig::from_der(&sig_bytes))
                .map_err(|_| bad_sig("invalid secp256k1 signature encoding"))?;
            vk.verify(&canonical, &sig)
                .map_err(|_| bad_sig("secp256k1 notary signature mismatch"))?;
        }
        "p256" => {
            let alg: &'static dyn VerificationAlgorithm = if sig_bytes.len() == 64 {
                &ECDSA_P256_SHA256_FIXED
            } else {
                &ECDSA_P256_SHA256_ASN1
            };
            verify_ring(
                alg,
                &pub_bytes,
                &canonical,
                &sig_bytes,
                bad_sig("P-256 notary signature mismatch"),
            )?;
        }
        "ed25519" => verify_ring(
            &ED25519,
            &pub_bytes,
            &canonical,
            &sig_bytes,
            bad_sig("Ed25519 notary signature mismatch"),
        )?,
        other => {
            return Err(bad_sig(format!(
                "unsupported notary signature algorithm '{other}'"
            )));
        }
    }
    Ok(finish_verified(
        input,
        decoded,
        format!("notary:{}", &pub_hex[..pub_hex.len().min(16)]),
        c.timestamp_unix,
        None,
    ))
}

// 3. zkEmail DKIM Verifier (Revolut email body hash + RSA-SHA256 / Ed25519)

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
}

fn parse_signed_headers(canonical_headers: &str) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut current_key: Option<String> = None;
    for raw_line in canonical_headers.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(ref k) = current_key
                && let Some(val) = map.get_mut(k)
            {
                val.push(' ');
                val.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            map.insert(key.clone(), value.trim().to_string());
            current_key = Some(key);
        }
    }
    map
}

fn parse_dkim_tag_list(header_val: &str) -> BTreeMap<String, String> {
    let mut tags = BTreeMap::new();
    for part in header_val.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            if !key.is_empty() {
                tags.insert(key, val);
            }
        }
    }
    tags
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
    let env: DkimProofEnvelope = serde_json::from_slice(decoded)
        .map_err(|_| malformed("invalid zkEmail DKIM JSON envelope"))?;
    if !env.dkim_domain.trim().eq_ignore_ascii_case("revolut.com") {
        return Err(untrusted("DKIM signing domain must be revolut.com"));
    }
    if !cfg
        .trusted_dkim_pubkeys
        .iter()
        .any(|k| k.trim() == env.dkim_pubkey.trim())
    {
        return Err(untrusted(
            "DKIM public key is not in the trusted Revolut key allowlist",
        ));
    }

    // Parse and verify signed RFC 6376 headers (`DKIM-Signature`, `From`, `Date`, `Subject`).
    let headers = parse_signed_headers(&env.canonical_headers);
    let dkim_hdr = headers
        .get("dkim-signature")
        .ok_or_else(|| bad_sig("canonicalHeaders missing signed DKIM-Signature header"))?;
    let dkim_tags = parse_dkim_tag_list(dkim_hdr);
    let tag_d = dkim_tags.get("d").map(String::as_str).unwrap_or("");
    if !tag_d.eq_ignore_ascii_case("revolut.com") {
        return Err(untrusted("DKIM-Signature d= tag must be revolut.com"));
    }
    let tag_h: Vec<String> = dkim_tags
        .get("h")
        .map(|s| s.split(':').map(|x| x.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    for required_hdr in ["from", "date", "subject"] {
        if !tag_h.iter().any(|h| h == required_hdr) || !headers.contains_key(required_hdr) {
            return Err(bad_sig(format!(
                "DKIM-Signature must sign the '{required_hdr}' header"
            )));
        }
    }
    let from_val = headers
        .get("from")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !from_val.contains("@revolut.com") {
        return Err(mismatch("signed From header must belong to @revolut.com"));
    }
    let date_val = headers.get("date").map(String::as_str).unwrap_or("");
    let signed_date = DateTime::parse_from_rfc2822(date_val)
        .map_err(|_| malformed("signed Date header is not valid RFC 2822"))?;
    let signed_date_unix = signed_date.timestamp();
    check_timestamp_window(signed_date_unix, input.now)?;

    // Verify DKIM `bh=` tag inside DKIM-Signature matches SHA-256(canonical_body).
    let actual_bh = B64.encode(Sha256::digest(env.canonical_body.as_bytes()));
    let tag_bh = dkim_tags.get("bh").map(String::as_str).unwrap_or("");
    if actual_bh != env.expected_body_hash_base64.trim() || tag_bh != actual_bh {
        return Err(bad_sig(
            "DKIM-Signature bh= tag does not match canonical email body SHA-256",
        ));
    }

    // Verify exact session binding digest + fiat currency & decimal amount inside the
    // `bh=`-locked canonical body (never trusting unsigned outer metadata/timestamp).
    let binding = compute_zktls_session_binding_digest(
        input.session_id,
        input.intent_hash,
        input.nullifier_hash,
        input.fiat_currency,
        input.fiat_amount_minor,
    );
    let binding_hex = hex::encode(binding);
    let major = input.fiat_amount_minor / 100;
    let minor = (input.fiat_amount_minor % 100).abs();
    let expected_decimal = format!("{major}.{minor:02}");
    let body_lower = env.canonical_body.to_ascii_lowercase();
    let currency_lower = input.fiat_currency.trim().to_ascii_lowercase();
    if !body_lower.contains(&binding_hex)
        || !body_lower.contains(&currency_lower)
        || !env.canonical_body.contains(&expected_decimal)
    {
        return Err(mismatch(
            "DKIM-signed email body does not contain the exact session binding digest, currency, and amount",
        ));
    }

    let sig_bytes = B64
        .decode(env.signature_base64.trim())
        .map_err(|_| malformed("invalid DKIM signatureBase64"))?;
    let alg = env.algorithm.trim().to_ascii_lowercase();
    let tag_a = dkim_tags
        .get("a")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !tag_a.is_empty() && tag_a != alg && !(tag_a == "ed25519-sha256" && alg == "ed25519") {
        return Err(bad_sig(
            "DKIM-Signature a= tag does not match envelope algorithm",
        ));
    }
    let pk_raw = env.dkim_pubkey.trim();
    match alg.as_str() {
        "rsa-sha256" => {
            let spki_b64 = pk_raw
                .strip_prefix("rsa-spki:")
                .ok_or_else(|| untrusted("rsa-sha256 DKIM key must use rsa-spki: prefix"))?;
            let key_der = B64
                .decode(spki_b64)
                .map_err(|_| untrusted("invalid RSA DKIM public key base64"))?;
            verify_ring(
                &RSA_PKCS1_2048_8192_SHA256,
                &key_der,
                env.canonical_headers.as_bytes(),
                &sig_bytes,
                bad_sig("DKIM RSA-SHA256 signature mismatch"),
            )?;
        }
        "ed25519-sha256" | "ed25519" => {
            let pk_hex = pk_raw
                .strip_prefix("ed25519:")
                .ok_or_else(|| untrusted("ed25519 DKIM key must use ed25519: prefix"))?;
            let pk_bytes = hex::decode(pk_hex)
                .map_err(|_| untrusted("invalid Ed25519 DKIM public key hex"))?;
            verify_ring(
                &ED25519,
                &pk_bytes,
                env.canonical_headers.as_bytes(),
                &sig_bytes,
                bad_sig("DKIM Ed25519 signature mismatch"),
            )?;
        }
        other => return Err(bad_sig(format!("unsupported DKIM algorithm '{other}'"))),
    }
    Ok(finish_verified(
        input,
        decoded,
        "dkim:revolut.com".into(),
        signed_date_unix,
        Some(binding_hex),
    ))
}
