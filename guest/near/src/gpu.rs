//! Pure GPU attestation verification: Intel Trust Authority PS384 tokens
//! tying the gateway quote, Intel verifier nonce, and NVIDIA GPU claims.

use std::collections::BTreeMap;
use std::fmt;

use aws_lc_rs::signature::{RsaPublicKeyComponents, RSA_PSS_2048_8192_SHA384};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256, Sha512};

use crate::{GpuProof, IntelProof, Pins, Refusal};

const ISSUER: &str = "https://portal.trustauthority.intel.com";
const GPU_VERSION: &str = "3.0";
const EVIDENCE_AGE: u64 = 300;
const TRUE: [&str; 17] = [
    "x-nvidia-gpu-arch-check",
    "x-nvidia-gpu-attestation-report-cert-chain-fwid-match",
    "x-nvidia-gpu-attestation-report-parsed",
    "x-nvidia-gpu-attestation-report-nonce-match",
    "x-nvidia-gpu-attestation-report-signature-verified",
    "x-nvidia-gpu-driver-rim-fetched",
    "x-nvidia-gpu-driver-rim-schema-validated",
    "x-nvidia-gpu-driver-rim-signature-verified",
    "x-nvidia-gpu-driver-rim-version-match",
    "x-nvidia-gpu-driver-rim-measurements-available",
    "x-nvidia-gpu-vbios-rim-fetched",
    "x-nvidia-gpu-vbios-rim-schema-validated",
    "x-nvidia-gpu-vbios-rim-signature-verified",
    "x-nvidia-gpu-vbios-rim-version-match",
    "x-nvidia-gpu-vbios-rim-measurements-available",
    "x-nvidia-gpu-vbios-index-no-conflict",
    "secboot",
];
const TEXT: [(&str, &str); 2] = [("measres", "success"), ("dbgstat", "disabled")];
const CHAINS: [&str; 3] = [
    "x-nvidia-gpu-attestation-report-cert-chain",
    "x-nvidia-gpu-driver-rim-cert-chain",
    "x-nvidia-gpu-vbios-rim-cert-chain",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuRefusal {
    Malformed(String),
    UnknownKey,
    Signature,
    Issuer,
    Time,
    NonceAge,
    ReportData,
    NotGateway,
    Tcb(String),
    Debug,
    Models,
    NoGpus,
    GpuNonce,
    Verdict,
    Claim { gpu: String, claim: &'static str },
}

impl fmt::Display for GpuRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuRefusal::Malformed(w) => write!(f, "malformed: {w}"),
            GpuRefusal::UnknownKey => write!(f, "a token names a key Intel does not publish"),
            GpuRefusal::Signature => write!(f, "a token's signature does not verify"),
            GpuRefusal::Issuer => write!(f, "a token comes from an issuer other than Intel"),
            GpuRefusal::Time => write!(f, "a token is not valid now"),
            GpuRefusal::NonceAge => write!(f, "Intel's nonce is from after its token, or too old"),
            GpuRefusal::ReportData => write!(f, "the gateway's quote is not tied to Intel's nonce, its keys and our nonce"),
            GpuRefusal::NotGateway => write!(f, "the quote Intel appraised is not a pinned gateway's"),
            GpuRefusal::Tcb(s) => write!(f, "Intel rates the gateway's platform {s}"),
            GpuRefusal::Debug => write!(f, "Intel says the gateway can be debugged"),
            GpuRefusal::Models => write!(f, "not exactly one GPU token, for this model"),
            GpuRefusal::NoGpus => write!(f, "the GPU token carries no GPU"),
            GpuRefusal::GpuNonce => write!(f, "the GPU evidence was not made under Intel's nonce"),
            GpuRefusal::Verdict => write!(f, "the overall verdict on the GPUs is not a pass"),
            GpuRefusal::Claim { gpu, claim } => write!(f, "the verdict on {gpu} does not have {claim} as required"),
        }
    }
}

#[derive(Deserialize)] struct Answer { gateway: Signed, models: Vec<ModelSigned> }
#[derive(Deserialize)] struct Signed { token: String }
#[derive(Deserialize)] struct ModelSigned { model: String, token: String }
#[derive(Deserialize)] struct Keys { keys: Vec<Map<String, Value>> }
#[derive(Deserialize)] struct Header { alg: String, kid: String }
#[derive(Deserialize)] struct Claims { iss: String, nbf: u64, iat: u64, exp: u64, tdx: Tdx, nvgpu: Option<Nvgpu> }
#[derive(Deserialize, PartialEq, Eq)] struct VerifierNonce { val: String, iat: String, signature: String }

#[derive(Deserialize)]
struct Tdx {
    attester_tcb_status: String,
    tdx_is_debuggable: bool,
    #[serde(with = "hex")] tdx_report_data: Vec<u8>,
    #[serde(with = "hex")] tdx_mrtd: Vec<u8>,
    #[serde(with = "hex")] tdx_rtmr0: Vec<u8>,
    #[serde(with = "hex")] tdx_rtmr1: Vec<u8>,
    #[serde(with = "hex")] tdx_rtmr2: Vec<u8>,
    #[serde(with = "hex")] tdx_mrconfigid: Vec<u8>,
    verifier_nonce: VerifierNonce,
}

#[derive(Deserialize)]
struct Nvgpu {
    #[serde(rename = "x-nvidia-ver")] version: String,
    #[serde(rename = "x-nvidia-overall-att-result")] overall: bool,
    eat_nonce: String,
    verifier_nonce: VerifierNonce,
    claim_details: BTreeMap<String, Map<String, Value>>,
}

pub fn verify_gpu(
    answer: &[u8], nonce: &[u8; 32], model: &str, intel: &IntelProof,
    keys: &[u8], pins: &Pins, now: u64,
) -> Result<GpuProof, Refusal> {
    check(answer, nonce, model, intel, keys, pins, now)
        .map(|gpus| GpuProof { gpus })
        .map_err(Refusal::Gpu)
}

fn check(
    answer: &[u8], nonce: &[u8; 32], model: &str, intel: &IntelProof,
    keys: &[u8], pins: &Pins, now: u64,
) -> Result<usize, GpuRefusal> {
    let answer: Answer = serde_json::from_slice(answer).map_err(|e| GpuRefusal::Malformed(format!("NEAR's answer: {e}")))?;
    let keys: Keys = serde_json::from_slice(keys).map_err(|e| GpuRefusal::Malformed(format!("Intel's key list: {e}")))?;
    let runtime = format!(
        r#"{{"signing_algo":"ed25519","signing_address":"{}","caller_nonce":"{}","tls_cert_fingerprint":"{}"}}"#,
        hex::encode(intel.gateway_key), hex::encode(nonce), hex::encode(intel.gateway_tls_key)
    );
    let gw = token(&answer.gateway.token, &keys, now)?;
    gateway_half(&gw, &runtime, intel, pins, now)?;

    let [entry] = answer.models.as_slice() else { return Err(GpuRefusal::Models); };
    if entry.model != model { return Err(GpuRefusal::Models); }
    let claims = token(&entry.token, &keys, now)?;
    let material = gateway_half(&claims, &runtime, intel, pins, now)?;
    gpu_half(claims.nvgpu.as_ref().ok_or(GpuRefusal::NoGpus)?, &claims.tdx.verifier_nonce, &material)
}

pub(crate) fn keys_cover(answer: &[u8], keys: &[u8]) -> bool {
    let (Ok(answer), Ok(keys)) = (serde_json::from_slice::<Answer>(answer), serde_json::from_slice::<Keys>(keys)) else {
        return false;
    };
    std::iter::once(&answer.gateway.token)
        .chain(answer.models.iter().map(|m| &m.token))
        .filter_map(|t| header(t).ok())
        .all(|h| keys.find(&h.kid).is_some())
}

fn gateway_half(claims: &Claims, runtime: &str, intel: &IntelProof, pins: &Pins, now: u64) -> Result<Vec<u8>, GpuRefusal> {
    let tdx = &claims.tdx;
    let bad = || GpuRefusal::Malformed("Intel's nonce".into());
    let iat = STANDARD.decode(&tdx.verifier_nonce.iat).map_err(|_| bad())?;
    let issued = issued(&iat).ok_or_else(bad)?;
    if issued > claims.iat || now.saturating_sub(issued) >= EVIDENCE_AGE {
        return Err(GpuRefusal::NonceAge);
    }
    let mut material = STANDARD.decode(&tdx.verifier_nonce.val).map_err(|_| bad())?;
    material.extend(iat);

    let expected = Sha512::new().chain_update(&material).chain_update(runtime.as_bytes()).finalize();
    if tdx.tdx_report_data != expected.as_slice() { return Err(GpuRefusal::ReportData); }
    if tdx.tdx_mrconfigid != intel.gateway_mrconfigid
        || !pins.gateway.iter().any(|p| p.mrtd == tdx.tdx_mrtd && p.rtmr0 == tdx.tdx_rtmr0 && p.rtmr1 == tdx.tdx_rtmr1 && p.rtmr2 == tdx.tdx_rtmr2)
    {
        return Err(GpuRefusal::NotGateway);
    }
    if tdx.attester_tcb_status != "UpToDate" { return Err(GpuRefusal::Tcb(tdx.attester_tcb_status.clone())); }
    if tdx.tdx_is_debuggable { return Err(GpuRefusal::Debug); }
    Ok(material)
}

fn gpu_half(nvgpu: &Nvgpu, verifier_nonce: &VerifierNonce, material: &[u8]) -> Result<usize, GpuRefusal> {
    if nvgpu.version != GPU_VERSION {
        return Err(GpuRefusal::Malformed(format!("a GPU claims version other than {GPU_VERSION}")));
    }
    let gpu_nonce: [u8; 32] = Sha256::digest(material).into();
    if nvgpu.verifier_nonce != *verifier_nonce || nonce32(&nvgpu.eat_nonce) != Some(gpu_nonce) {
        return Err(GpuRefusal::GpuNonce);
    }
    if !nvgpu.overall { return Err(GpuRefusal::Verdict); }
    if nvgpu.claim_details.is_empty() { return Err(GpuRefusal::NoGpus); }

    for (gpu, claims) in &nvgpu.claim_details {
        let refused = |claim| GpuRefusal::Claim { gpu: gpu.clone(), claim };
        if claims.get("eat_nonce").and_then(Value::as_str).and_then(nonce32) != Some(gpu_nonce) {
            return Err(GpuRefusal::GpuNonce);
        }
        for claim in TRUE {
            if claims.get(claim) != Some(&Value::Bool(true)) { return Err(refused(claim)); }
        }
        for (claim, text) in TEXT {
            if claims.get(claim).and_then(Value::as_str) != Some(text) { return Err(refused(claim)); }
        }
        for chain in CHAINS {
            let obj = claims.get(chain).and_then(Value::as_object);
            let field = |k| obj.and_then(|c| c.get(k));
            let ok = field("x-nvidia-cert-status").and_then(Value::as_str) == Some("valid")
                && field("x-nvidia-cert-ocsp-status").and_then(Value::as_str) == Some("good")
                && field("x-nvidia-cert-ocsp-response-valid") == Some(&Value::Bool(true))
                && field("x-nvidia-cert-ocsp-nonce-matches") == Some(&Value::Bool(true));
            if !ok { return Err(refused(chain)); }
        }
    }
    Ok(nvgpu.claim_details.len())
}

fn header(token: &str) -> Result<Header, GpuRefusal> {
    serde_json::from_slice(&base64url(token.split('.').next().unwrap_or_default())?)
        .map_err(|_| GpuRefusal::Malformed("a token's header".into()))
}

fn token(token: &str, keys: &Keys, now: u64) -> Result<Claims, GpuRefusal> {
    let bad = |w: &str| GpuRefusal::Malformed(format!("a token's {w}"));
    let (signed, sig) = token.rsplit_once('.').ok_or_else(|| bad("form"))?;
    let (_, claims_b64) = signed.split_once('.').ok_or_else(|| bad("form"))?;
    let hdr = header(token)?;
    if hdr.alg != "PS384" { return Err(GpuRefusal::Signature); }
    let key = keys.find(&hdr.kid).ok_or(GpuRefusal::UnknownKey)??;
    key.verify(&RSA_PSS_2048_8192_SHA384, signed.as_bytes(), &base64url(sig)?).map_err(|_| GpuRefusal::Signature)?;
    let claims: Claims = serde_json::from_slice(&base64url(claims_b64)?)
        .map_err(|e| GpuRefusal::Malformed(format!("a token's claims: {e}")))?;
    if claims.iss != ISSUER { return Err(GpuRefusal::Issuer); }
    if claims.nbf > now || claims.iat > now || claims.exp <= now { return Err(GpuRefusal::Time); }
    Ok(claims)
}

impl Keys {
    fn find(&self, kid: &str) -> Option<Result<RsaPublicKeyComponents<Vec<u8>>, GpuRefusal>> {
        let key = self.keys.iter().find(|k| k.get("kid").and_then(Value::as_str) == Some(kid))?;
        let f = |n| key.get(n).and_then(Value::as_str);
        let c = |n| f(n).and_then(|v| URL_SAFE_NO_PAD.decode(v).ok());
        Some(match (f("kty"), f("alg"), c("n"), c("e")) {
            (Some("RSA"), Some("PS384"), Some(n), Some(e)) => Ok(RsaPublicKeyComponents { n, e }),
            _ => Err(GpuRefusal::Malformed("Intel's key is not an RSA key for PS384".into())),
        })
    }
}

fn issued(text: &[u8]) -> Option<u64> {
    let (date, time) = std::str::from_utf8(text).ok()?.strip_suffix(" +0000 UTC")?.split_once(' ')?;
    let (time, frac) = time.split_once('.').unwrap_or((time, "0"));
    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let nums = |s: &str, sep| -> Option<[u64; 3]> {
        let mut it = s.split(sep).map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok()).flatten());
        let out = [it.next()??, it.next()??, it.next()??];
        it.next().is_none().then_some(out)
    };
    let [y, m, d] = nums(date, '-')?;
    let [hh, mm, ss] = nums(time, ':')?;
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = y.checked_mul(365)?.checked_add(y / 4)?.checked_sub(y / 100)?.checked_add(y / 400)?
        .checked_add((153 * m + 2) / 5)?.checked_add(d - 1)?.checked_sub(719_468)?;
    days.checked_mul(86_400)?.checked_add(hh * 3_600)?.checked_add(mm * 60)?.checked_add(ss)
}

fn base64url(text: &str) -> Result<Vec<u8>, GpuRefusal> {
    URL_SAFE_NO_PAD.decode(text).map_err(|_| GpuRefusal::Malformed("a token that is not base64url".into()))
}

fn nonce32(text: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text, &mut out).ok()?;
    Some(out)
}
