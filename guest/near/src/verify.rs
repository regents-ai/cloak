//! Pure Intel TDX attestation verification for NEAR AI Cloud gateway and model
//! instances, and the quote check Phala's gateway shares with them.

use std::fmt;

use dcap_qvl::configs::RustCryptoConfig;
use dcap_qvl::intel;
use dcap_qvl::quote::{Quote, TDReport10};
use dcap_qvl::verify::QuoteVerifier;
use dcap_qvl::{QuotePolicy, TcbStatus};
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha384};

use crate::{
    Collateral, GatewayMeasurements, GpuRefusal, IntelProof, Measurements, ModelMeasurements,
    PhalaRefusal, Pins,
};

const LABEL: &[u8] = b"INSTANCE_LABEL=gpu";
const LABEL_DIGITS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Gateway,
    Model(usize),
    Phala,
}

impl fmt::Display for Who {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Who::Gateway => write!(f, "the gateway"),
            Who::Model(i) => write!(f, "model instance {}", i + 1),
            Who::Phala => write!(f, "Phala's gateway"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Malformed(String),
    Algorithm(Who),
    NonceEcho(Who),
    TlsKey,
    NoCollateral(Who),
    Intel { who: Who, reason: String },
    NotTdx(Who),
    Debug(Who),
    ReportData(Who),
    Rtmr3(Who),
    ConfigId(Who),
    Label(Who),
    Event { who: Who, name: &'static str },
    NoModels,
    ModelName { who: Who, name: String },
    KeyNotBound(Who),
    KeysDiffer(Who),
    SameInstance(Who),
    Pin { who: Who, seen: String },
    Gpu(GpuRefusal),
    Phala(PhalaRefusal),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Malformed(w) => write!(f, "the report is malformed: {w}"),
            Refusal::Algorithm(w) => write!(f, "{w} does not sign with Ed25519"),
            Refusal::NonceEcho(w) => write!(f, "{w} sent back a nonce that is not ours"),
            Refusal::TlsKey => write!(f, "the gateway names a TLS key other than the one on the connection"),
            Refusal::NoCollateral(w) => write!(f, "no Intel collateral for {w}'s platform"),
            Refusal::Intel { who, reason } => write!(f, "Intel's check refused {who}: {reason}"),
            Refusal::NotTdx(w) => write!(f, "{w}'s quote is not from a TDX trust domain"),
            Refusal::Debug(w) => write!(f, "{w} runs in debug mode"),
            Refusal::ReportData(w) => write!(f, "{w}'s quote is not tied to its key, the TLS key and our nonce"),
            Refusal::Rtmr3(w) => write!(f, "{w}'s event log does not match its quote"),
            Refusal::ConfigId(w) => write!(f, "{w}'s compose file does not match its quote"),
            Refusal::Label(w) => write!(f, "{w}'s compose file does not name its host once, as INSTANCE_LABEL=gpu and one to four digits"),
            Refusal::Event { who, name } => write!(f, "{who}'s measured event {name} is missing or repeated"),
            Refusal::NoModels => write!(f, "the report lists no instance of the model"),
            Refusal::ModelName { who, name } => write!(f, "{who} is for another model, {name}"),
            Refusal::KeyNotBound(w) => write!(f, "{w}'s encryption key is not the key its quote binds"),
            Refusal::KeysDiffer(w) => write!(f, "{w} holds a different encryption key"),
            Refusal::SameInstance(w) => write!(f, "{w} repeats another instance"),
            Refusal::Pin { who, seen } => write!(f, "{who}'s measurements are not among the pinned ones ({seen})"),
            Refusal::Gpu(r) => write!(f, "Intel's GPU verdict: {r}"),
            Refusal::Phala(r) => write!(f, "{r}"),
        }
    }
}
impl std::error::Error for Refusal {}

#[derive(Deserialize)]
struct Report { gateway_attestation: Gateway, model_attestations: Vec<Model> }

#[derive(Deserialize)]
struct Gateway {
    signing_algo: String, signing_address: String, request_nonce: String,
    tls_cert_fingerprint: String, intel_quote: String, event_log: String, info: Info,
}

#[derive(Deserialize)]
struct Model {
    model_name: String, signing_algo: String, signing_address: String, signing_public_key: String,
    request_nonce: String, tls_cert_fingerprint: String, intel_quote: String,
    event_log: Vec<Event>, info: Info,
}

#[derive(Deserialize)]
struct Info { tcb_info: TcbInfo }
#[derive(Deserialize)]
struct TcbInfo { app_compose: String }
#[derive(Deserialize)]
pub(crate) struct Event { pub(crate) imr: u32, event_type: u32, pub(crate) event: String, pub(crate) event_payload: String }

pub(crate) struct Measured { tcb: TcbStatus, pub(crate) measurements: Measurements, instance_id: Vec<u8> }

pub fn verify_intel(
    report: &[u8],
    nonce: &[u8; 32],
    spki_sha256: &[u8; 32],
    model: &str,
    collateral: &[Collateral],
    pins: &Pins,
    now: u64,
) -> Result<IntelProof, Refusal> {
    let report: Report = parse(report)?;
    let gw = &report.gateway_attestation;
    let gateway_key = ed25519(Who::Gateway, &gw.signing_algo, &gw.signing_address)?;
    echo(Who::Gateway, &gw.request_nonce, nonce)?;
    if bytes::<32>("the gateway's TLS fingerprint", &gw.tls_cert_fingerprint)? != *spki_sha256 {
        return Err(Refusal::TlsKey);
    }
    let gw_events: Vec<Event> = serde_json::from_str(&gw.event_log)
        .map_err(|e| Refusal::Malformed(format!("the gateway's event log: {e}")))?;
    let gw_m = server(Who::Gateway, &gw.intel_quote, &gw_events, &gw.info.tcb_info.app_compose, &bound(&gateway_key, spki_sha256, nonce), collateral, now)?;

    let first = report.model_attestations.first().ok_or(Refusal::NoModels)?;
    let model_key = bytes::<32>("an encryption key", &first.signing_public_key)?;
    let mut models = Vec::new();
    let mut model_pins = Vec::new();
    for (i, e) in report.model_attestations.iter().enumerate() {
        let who = Who::Model(i);
        if e.model_name != model { return Err(Refusal::ModelName { who, name: e.model_name.clone() }); }
        let key = ed25519(who, &e.signing_algo, &e.signing_address)?;
        if bytes::<32>("an encryption key", &e.signing_public_key)? != key { return Err(Refusal::KeyNotBound(who)); }
        if key != model_key { return Err(Refusal::KeysDiffer(who)); }
        echo(who, &e.request_nonce, nonce)?;
        let tls = bytes::<32>("a model's TLS fingerprint", &e.tls_cert_fingerprint)?;
        let m = server(who, &e.intel_quote, &e.event_log, &e.info.tcb_info.app_compose, &bound(&key, &tls, nonce), collateral, now)?;
        if models.iter().any(|x: &Measured| x.instance_id == m.instance_id) { return Err(Refusal::SameInstance(who)); }
        model_pins.push(model_measurements(who, &m.measurements, &e.info.tcb_info.app_compose)?);
        models.push(m);
    }

    pinned(Who::Gateway, &gateway_measurements(&gw_m.measurements), &pins.gateway)?;
    for (i, pin) in model_pins.iter().enumerate() {
        pinned(Who::Model(i), pin, &pins.model)?;
    }

    Ok(IntelProof {
        gateway_key,
        gateway_tls_key: *spki_sha256,
        gateway_mrconfigid: gw_m.measurements.mrconfigid,
        model_key,
        instances: models.len(),
        gateway_tcb: gw_m.tcb,
        model_tcb: models.iter().map(|m| m.tcb).collect(),
    })
}

pub(crate) fn quotes(report: &[u8]) -> Result<Vec<Vec<u8>>, Refusal> {
    let report: Report = parse(report)?;
    std::iter::once(&report.gateway_attestation.intel_quote)
        .chain(report.model_attestations.iter().map(|m| &m.intel_quote))
        .map(|q| hex::decode(q).map_err(|_| Refusal::Malformed("a quote that is not hex".into())))
        .collect()
}

pub(crate) fn family(quote: &[u8]) -> Result<(String, String), String> {
    let parsed = Quote::parse(quote).map_err(|e| format!("a quote: {e}"))?;
    let fmspc = intel::quote_fmspc(&parsed).map_err(|e| format!("a quote's platform family: {e}"))?;
    let ca = intel::quote_ca(&parsed).map_err(|e| format!("a quote's issuer: {e}"))?;
    Ok((hex::encode_upper(fmspc), ca.as_id_str().to_owned()))
}

fn parse(report: &[u8]) -> Result<Report, Refusal> {
    serde_json::from_slice(report).map_err(|e| Refusal::Malformed(e.to_string()))
}

fn bytes<const N: usize>(what: &str, text: &str) -> Result<[u8; N], Refusal> {
    let mut out = [0u8; N];
    hex::decode_to_slice(text, &mut out).map_err(|_| Refusal::Malformed(format!("{what} is not {N} bytes of hex")))?;
    Ok(out)
}

fn ed25519(who: Who, algo: &str, key: &str) -> Result<[u8; 32], Refusal> {
    if algo != "ed25519" { return Err(Refusal::Algorithm(who)); }
    bytes::<32>("a signing key", key)
}

fn echo(who: Who, sent_back: &str, nonce: &[u8; 32]) -> Result<(), Refusal> {
    if bytes::<32>("a nonce", sent_back)? == *nonce { Ok(()) } else { Err(Refusal::NonceEcho(who)) }
}

fn bound(key: &[u8; 32], tls: &[u8; 32], nonce: &[u8; 32]) -> [u8; 64] {
    let mut data = [0u8; 64];
    data[..32].copy_from_slice(&Sha256::new().chain_update(key).chain_update(tls).finalize());
    data[32..].copy_from_slice(nonce);
    data
}

fn policy(now: u64) -> QuotePolicy {
    QuotePolicy::strict(now).allow_dynamic_platform(true).allow_cached_keys(true).allow_smt(true)
}

pub(crate) fn server(
    who: Who, quote: &str, events: &[Event], app_compose: &str,
    report_data: &[u8; 64], collateral: &[Collateral], now: u64,
) -> Result<Measured, Refusal> {
    let quote = hex::decode(quote).map_err(|_| Refusal::Malformed(format!("{who}'s quote is not hex")))?;
    let (fmspc, ca) = family(&quote).map_err(Refusal::Malformed)?;
    let col = collateral.iter().find(|c| c.fmspc == fmspc && c.ca == ca).ok_or(Refusal::NoCollateral(who))?;
    let claims = QuoteVerifier::new_prod()
        .with_config::<RustCryptoConfig>()
        .verify_with_policy(&quote, &col.intel, now, &policy(now))
        .map_err(|e| Refusal::Intel { who, reason: format!("{e:#}") })?;
    let td: &TDReport10 = claims.report.as_td10().ok_or(Refusal::NotTdx(who))?;
    if td.td_attributes[0] & 1 != 0 { return Err(Refusal::Debug(who)); }
    if td.report_data != *report_data { return Err(Refusal::ReportData(who)); }

    let mut rtmr3 = [0u8; 48];
    let mut measured = Vec::new();
    for ev in events.iter().filter(|e| e.imr == 3) {
        let payload = hex::decode(&ev.event_payload).map_err(|_| Refusal::Malformed(format!("{who}'s event {} is not hex", ev.event)))?;
        let digest = Sha384::new()
            .chain_update(ev.event_type.to_le_bytes()).chain_update(b":")
            .chain_update(ev.event.as_bytes()).chain_update(b":").chain_update(&payload)
            .finalize();
        rtmr3 = Sha384::new().chain_update(rtmr3).chain_update(digest).finalize().into();
        measured.push((ev.event.as_str(), payload));
    }
    if rtmr3 != td.rt_mr3 { return Err(Refusal::Rtmr3(who)); }
    let mut config_id = [0u8; 48];
    config_id[0] = 1;
    config_id[1..33].copy_from_slice(&Sha256::digest(app_compose.as_bytes()));
    if td.mr_config_id != config_id { return Err(Refusal::ConfigId(who)); }

    let once = |name: &'static str| -> Result<Vec<u8>, Refusal> {
        let mut found = measured.iter().filter(|(n, _)| *n == name);
        match (found.next(), found.next()) {
            (Some((_, payload)), None) => Ok(payload.clone()),
            _ => Err(Refusal::Event { who, name }),
        }
    };
    Ok(Measured {
        tcb: claims.tcb.status,
        measurements: Measurements {
            mrtd: td.mr_td.to_vec(), rtmr0: td.rt_mr0.to_vec(), rtmr1: td.rt_mr1.to_vec(),
            rtmr2: td.rt_mr2.to_vec(), mrconfigid: td.mr_config_id.to_vec(),
            app_id: once("app-id")?, key_provider: once("key-provider")?,
            mr_kms: once("mr-kms")?, os_image_hash: once("os-image-hash")?,
        },
        instance_id: once("instance-id")?,
    })
}

pub(crate) fn gateway_measurements(m: &Measurements) -> GatewayMeasurements {
    GatewayMeasurements {
        mrtd: m.mrtd.clone(), rtmr0: m.rtmr0.clone(), rtmr1: m.rtmr1.clone(), rtmr2: m.rtmr2.clone(),
        app_id: m.app_id.clone(), key_provider: m.key_provider.clone(), mr_kms: m.mr_kms.clone(), os_image_hash: m.os_image_hash.clone(),
    }
}

fn model_measurements(who: Who, m: &Measurements, app_compose: &str) -> Result<ModelMeasurements, Refusal> {
    Ok(ModelMeasurements {
        mrtd: m.mrtd.clone(), rtmr0: m.rtmr0.clone(), rtmr1: m.rtmr1.clone(), rtmr2: m.rtmr2.clone(),
        compose_sha256_without_label: without_label(app_compose).ok_or(Refusal::Label(who))?.to_vec(),
        app_id: m.app_id.clone(), key_provider: m.key_provider.clone(), mr_kms: m.mr_kms.clone(), os_image_hash: m.os_image_hash.clone(),
    })
}

fn without_label(app_compose: &str) -> Option<[u8; 32]> {
    let text = app_compose.as_bytes();
    let mut labels = (0..text.len()).filter(|&at| text[at..].starts_with(LABEL));
    let (Some(at), None) = (labels.next(), labels.next()) else { return None; };
    let start = at + LABEL.len();
    let digits = text[start..].iter().take_while(|b| b.is_ascii_digit()).count();
    (1..=LABEL_DIGITS).contains(&digits).then(|| {
        Sha256::new().chain_update(&text[..start]).chain_update(&text[start + digits..]).finalize().into()
    })
}

pub(crate) fn pinned<T: PartialEq + fmt::Display>(who: Who, seen: &T, accepted: &[T]) -> Result<(), Refusal> {
    if accepted.contains(seen) { Ok(()) } else { Err(Refusal::Pin { who, seen: seen.to_string() }) }
}

impl fmt::Display for GatewayMeasurements {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MRTD {}, app-id {}, os-image-hash {}", hex::encode(&self.mrtd), hex::encode(&self.app_id), hex::encode(&self.os_image_hash))
    }
}

impl fmt::Display for ModelMeasurements {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MRTD {}, compose SHA-256 without the label {}, os-image-hash {}", hex::encode(&self.mrtd), hex::encode(&self.compose_sha256_without_label), hex::encode(&self.os_image_hash))
    }
}

#[cfg(test)]
mod label {
    use super::without_label;
    use crate::Pins;

    fn real() -> String {
        let report: serde_json::Value = serde_json::from_slice(include_bytes!("../tests/fixtures/report.json")).unwrap();
        report["model_attestations"][2]["info"]["tcb_info"]["app_compose"].as_str().unwrap().to_owned()
    }

    fn relabelled(label: &str) -> String {
        let r = real();
        assert_eq!(r.matches("INSTANCE_LABEL=gpu23").count(), 1);
        r.replace("INSTANCE_LABEL=gpu23", label)
    }

    fn passes(compose: &str) -> bool {
        let pins: Pins = serde_json::from_str(include_str!("../../../reference/near-pins.json")).unwrap();
        without_label(compose).is_some_and(|h| pins.model[2].compose_sha256_without_label == h)
    }

    #[test]
    fn composes_differing_only_in_label_digits_have_one_pin() {
        assert!(passes(&real()));
        for label in ["gpu04", "gpu7", "gpu1234", "gpu0000"] {
            let c = relabelled(&format!("INSTANCE_LABEL={label}"));
            assert_eq!(without_label(&c), without_label(&real()), "{label}");
            assert!(passes(&c), "{label}");
        }
    }

    #[test]
    fn a_label_with_letters_or_more_than_four_digits_is_refused() {
        for label in ["gpuab", "gpu12345", "gpu2b", "gpu23x", "gpu-23", "gpu 23"] {
            assert!(!passes(&relabelled(&format!("INSTANCE_LABEL={label}"))), "{label}");
        }
        assert_eq!(without_label(&relabelled("INSTANCE_LABEL=gpuab")), None);
        assert_eq!(without_label(&relabelled("INSTANCE_LABEL=gpu12345")), None);
    }

    #[test]
    fn a_compose_without_exactly_one_label_is_refused() {
        for c in [relabelled(""), relabelled("INSTANCE_LABEL=gpu"), relabelled("INSTANCE_LABEL=gpu23 INSTANCE_LABEL=gpu24"), relabelled("INSTANCE_LABEL=gpu23 INSTANCE_LABEL=gpu23")] {
            assert_eq!(without_label(&c), None);
        }
    }

    #[test]
    fn a_compose_differing_anywhere_else_is_refused() {
        let r = real();
        let other = relabelled("INSTANCE_LABEL=gpu04").replace("telemetry-stg.infra.near.ai", "telemetry.infra.near.ai");
        assert_ne!(other, relabelled("INSTANCE_LABEL=gpu04"));
        assert!(!passes(&other) && !passes(&format!(" {r}")) && !passes(&format!("{r} ")));
    }
}
