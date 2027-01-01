//! Phala's private inference gateway (`inference.phala.com`, the open ACI rules
//! `aci/1`): its model list, the proof of its gateway under a fresh nonce, one
//! chat request on a connection locked to the proven TLS key, and the signed
//! receipt that must match the bytes sent and received.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::thread::sleep;
use std::time::Duration;

use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};
use rustls::RootCertStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sha3::Keccak256;

use crate::chat::{fetch_stop, seconds};
use crate::fetch::{
    check_status, connect_with_policy, fetch_families, mozilla, percent_encode, request,
    retry_tor_get, FetchError, PATHS,
};
use crate::verify::{family, gateway_measurements, pinned, server, Event};
use crate::{random, Collateral, Fetched, GatewayMeasurements, Kept, Refusal, Route, Routes, Stop, TlsSession, Who};

pub(crate) const PHALA: &str = "inference.phala.com";
const CHAT: &str = "/v1/chat/completions";
const API: &str = "aci/1";
const CUSTODY_PURPOSE: &str = "aci.receipt.ed25519.v1";
const REPO_URL: &str = "PRIVATE_AI_GATEWAY_REPO_URL";
const REPO_COMMIT: &str = "PRIVATE_AI_GATEWAY_REPO_COMMIT";
const DAY: u64 = 24 * 60 * 60;
const HOUR: Duration = Duration::from_secs(60 * 60);
const LONGEST_KEYSET: u64 = 366 * DAY;
const CLOCK_SKEW: u64 = 10 * 60;
const REPORT_LIMIT: usize = 1 << 20;
const MODELS_LIMIT: usize = 2 << 20;
const RECEIPT_LIMIT: usize = 1 << 20;
const SESSION_LIMIT: usize = 8 << 20;
const REPLY_LIMIT: usize = 8 << 20;
const REPLY_WAIT: Duration = Duration::from_secs(300);
const NOT_FOUND_RETRIES: u64 = 3;
const FRESH_PROOFS: usize = 3;
const KEPT_KEYSETS: usize = 4;
const KEPT_SESSIONS: usize = 64;
/// Withdrawn Phala Stable release compose hashes (Dec 31 2026 & Jan 1 2027) that must never be trusted.
const WITHDRAWN_STABLE_COMPOSE_HASHES: &[&str] = &[
    "bd4238139a9ab9608036ee0a0671bad2a27575f10ffbf579f86f27d2c9579679",
    "7b9076b232fd2f8cc5ef85356e837c3af1b56864dca1590e0c5601abc3ae7352",
];
/// Known Phala Rapid-channel app IDs that must never be accepted on the Stable host.
const RAPID_CHANNEL_APP_IDS: &[&str] = &["62cd912177da86a54a98a01cab6a5425c96eb127"];

/// What Phala's gateway must measure as: compiled in from
/// `reference/phala-pins.json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhalaPins {
    pub repo_url: String,
    pub kms_roots: Vec<String>,
    pub gateway: Vec<GatewayMeasurements>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhalaRefusal {
    NotAci,
    Keyset,
    Statement,
    Expired,
    FarFuture,
    Keys(String),
    Channel,
    Provenance(&'static str),
    ComposeHash,
    WithdrawnCompose(String),
    CrossChannelApp(String),
    Declares(&'static str),
    Custody(String),
    KmsRoot(String),
}

impl fmt::Display for PhalaRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PhalaRefusal::NotAci => write!(f, "Phala's gateway does not answer as aci/1 on Intel TDX"),
            PhalaRefusal::Keyset => write!(f, "Phala's gateway's keyset does not hash to the digest it names"),
            PhalaRefusal::Statement => write!(f, "Phala's gateway's proof is not over its keyset and our nonce"),
            PhalaRefusal::Expired => write!(f, "Phala's gateway's keyset has expired"),
            PhalaRefusal::FarFuture => write!(f, "Phala's gateway's keyset claims to stay valid for more than 366 days"),
            PhalaRefusal::Keys(w) => write!(f, "Phala's gateway's receipt keys: {w}"),
            PhalaRefusal::Channel => write!(f, "Phala's gateway does not tie its keys to the TLS key on our connection to {PHALA}"),
            PhalaRefusal::Provenance(w) => write!(f, "Phala's gateway's source claim: {w}"),
            PhalaRefusal::ComposeHash => write!(f, "Phala's gateway's measured compose-hash event is missing, repeated or not its compose file"),
            PhalaRefusal::WithdrawnCompose(hash) => {
                write!(f, "Phala's gateway presented a withdrawn compose hash ({hash})")
            }
            PhalaRefusal::CrossChannelApp(app_id) => {
                write!(f, "Phala's gateway presented a Rapid-channel app id ({app_id}) on {PHALA}")
            }
            PhalaRefusal::Declares(name) => write!(f, "Phala's gateway's measured compose file does not set {name} to the claimed value exactly once"),
            PhalaRefusal::Custody(w) => write!(f, "Phala's receipt key custody: {w}"),
            PhalaRefusal::KmsRoot(root) => write!(f, "Phala's receipt key comes from a key service root that is not pinned ({root})"),
        }
    }
}

/// A proof of Phala's gateway that passed: the keyset it established and what
/// the hardware measured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhalaProof {
    pub keyset_digest: [u8; 32],
    pub not_after: u64,
    pub tls_key: [u8; 32],
    pub app_id: Vec<u8>,
    pub compose_sha256: [u8; 32],
    pub repo_url: String,
    pub repo_commit: String,
    pub receipt_keys: Vec<(String, [u8; 32])>,
}

#[derive(Clone, Debug)]
pub struct PhalaPassed {
    pub proof: PhalaProof,
    pub at: u64,
    pub tls: Option<TlsSession>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub id: String,
    pub served_at: u64,
    pub key_id: String,
    pub request_sha256: String,
    pub response_sha256: String,
    pub upstream: Vec<Upstream>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Upstream {
    pub session_id: String,
    pub model_id: String,
    pub host: String,
    pub tee_source: String,
}

#[derive(Debug)]
pub struct PhalaAnswered {
    pub proof: PhalaProof,
    pub proof_passed_at: u64,
    pub tls: Option<TlsSession>,
    pub reply: Value,
    pub receipt: Receipt,
}

/// Phala's proofs, keysets and sessions kept between lines, inside `Kept`.
#[derive(Default)]
pub(crate) struct PhalaKept {
    proofs: HashMap<bool, (PhalaPins, PhalaPassed)>,
    keysets: Vec<PhalaProof>,
    sessions: Vec<(String, Session)>,
}

impl PhalaKept {
    fn proof_for(&self, via_tor: bool, pins: &PhalaPins, proof_age: u64, now: u64) -> Option<PhalaPassed> {
        self.proofs.get(&via_tor)
            .filter(|(p, x)| p == pins && proof_age > 0 && x.at <= now && now - x.at <= proof_age && now < x.proof.not_after)
            .map(|(_, x)| x.clone())
    }

    fn remember(&mut self, proof: &PhalaProof) {
        self.keysets.retain(|k| k.keyset_digest != proof.keyset_digest);
        self.keysets.push(proof.clone());
        if self.keysets.len() > KEPT_KEYSETS { self.keysets.remove(0); }
    }

    fn keyset(&self, digest: &[u8; 32]) -> Option<PhalaProof> {
        self.keysets.iter().find(|k| k.keyset_digest == *digest).cloned()
    }
}

#[derive(Clone, Debug)]
struct Session { established_at: u64, expires_at: u64, upstream_name: String, tee_source: String }

#[derive(Deserialize)]
struct Report { api_version: String, workload_keyset_digest: String, attestation: Attestation }
#[derive(Deserialize)]
struct Attestation { tee_type: String, workload_keyset: Value, report_data: String, source_provenance: Provenance, evidence: Evidence }
#[derive(Deserialize)]
struct Keyset { not_after: u64, receipt_signing_keys: Vec<KeyEntry>, e2ee_public_keys: Vec<KeyEntry>, tls_public_keys: Vec<TlsKey> }
#[derive(Deserialize)]
struct KeyEntry { key_id: String, algo: String, public_key: String }
#[derive(Deserialize)]
struct TlsKey { domain: String, spki_sha256: String }
#[derive(Deserialize)]
struct Provenance { repo_url: String, repo_commit: String }
#[derive(Deserialize)]
struct Evidence { quote: String, event_log: String, app_compose: String, key_custody: Custody, downstream_tls_binding: TlsKey }
#[derive(Deserialize)]
struct Custody { provider: String, keys: Vec<Value> }
#[derive(Deserialize)]
struct CustodyKey { purpose: String, kms_public_key: String, signature_chain: Vec<String> }
#[derive(Deserialize)]
struct AppCompose { docker_compose_file: String }
#[derive(Deserialize)]
struct ReceiptDoc {
    api_version: String, receipt_id: String, workload_keyset_digest: String, endpoint: String,
    method: String, served_at: u64, event_log: Vec<Value>, key_id: String,
}
#[derive(Deserialize)]
struct SessionDoc { upstream_name: String, established_at: u64, expires_at: u64, claims: Claims, evidence: SessionEvidence }
#[derive(Deserialize)]
struct Claims { tee_attested: TeeAttested }
#[derive(Deserialize)]
struct TeeAttested { status: String, source: String }
#[derive(Deserialize)]
struct SessionEvidence { digest: String, data: String }

/// Checks Phala's attestation report, fetched under `nonce` on a connection
/// whose certificate key hashes to `spki_sha256`. Pure: nothing is fetched.
pub fn verify_phala(
    report: &[u8], nonce: &[u8; 32], spki_sha256: &[u8; 32], collateral: &[Collateral], pins: &PhalaPins, now: u64,
) -> Result<PhalaProof, Refusal> {
    let no = Refusal::Phala;
    let malformed = |what: &str, e: &dyn fmt::Display| Refusal::Malformed(format!("Phala's {what}: {e}"));
    let report: Report = serde_json::from_slice(report).map_err(|e| malformed("report", &e))?;
    let a = &report.attestation;
    if report.api_version != API || a.tee_type != "tdx" { return Err(no(PhalaRefusal::NotAci)); }
    let digest = sha256(&jcs(&a.workload_keyset).map_err(|e| malformed("keyset", &e))?);
    if report.workload_keyset_digest != prefixed(&digest) { return Err(no(PhalaRefusal::Keyset)); }
    let bound = sha256(statement(&digest, nonce).as_bytes());
    if hex32(&a.report_data) != Some(bound) { return Err(no(PhalaRefusal::Statement)); }
    let keyset: Keyset = serde_json::from_value(a.workload_keyset.clone()).map_err(|e| malformed("keyset", &e))?;
    if now >= keyset.not_after { return Err(no(PhalaRefusal::Expired)); }
    if keyset.not_after > now + LONGEST_KEYSET { return Err(no(PhalaRefusal::FarFuture)); }
    let receipt_keys = receipt_keys(&keyset).map_err(|w| no(PhalaRefusal::Keys(w)))?;

    let ours = |k: &TlsKey| k.domain == PHALA && hex32(&k.spki_sha256) == Some(*spki_sha256);
    if !ours(&a.evidence.downstream_tls_binding) || !keyset.tls_public_keys.iter().any(ours) {
        return Err(no(PhalaRefusal::Channel));
    }
    let p = &a.source_provenance;
    if p.repo_url != pins.repo_url { return Err(no(PhalaRefusal::Provenance("it names another repository"))); }
    if p.repo_commit.len() != 40 || !lower_hex(&p.repo_commit) {
        return Err(no(PhalaRefusal::Provenance("its commit is not 40 lowercase hex digits")));
    }

    let events: Vec<Event> = serde_json::from_str(&a.evidence.event_log).map_err(|e| malformed("event log", &e))?;
    let compose = sha256(a.evidence.app_compose.as_bytes());
    let compose_hex = hex::encode(compose);
    if WITHDRAWN_STABLE_COMPOSE_HASHES.contains(&compose_hex.as_str()) {
        return Err(no(PhalaRefusal::WithdrawnCompose(compose_hex)));
    }
    for ev in events.iter().filter(|e| e.imr == 3 && e.event == "app-id") {
        let low = ev.event_payload.trim().to_ascii_lowercase();
        if RAPID_CHANNEL_APP_IDS.contains(&low.as_str()) {
            return Err(no(PhalaRefusal::CrossChannelApp(low)));
        }
    }
    let mut slot = [0u8; 64];
    slot[..32].copy_from_slice(&bound);
    let measured = server(Who::Phala, &a.evidence.quote, &events, &a.evidence.app_compose, &slot, collateral, now)?;
    let measured_app_id = hex::encode(&measured.measurements.app_id);
    if RAPID_CHANNEL_APP_IDS.contains(&measured_app_id.as_str()) {
        return Err(no(PhalaRefusal::CrossChannelApp(measured_app_id)));
    }
    let mut hashes = events.iter().filter(|e| e.imr == 3 && e.event == "compose-hash");
    match (hashes.next(), hashes.next()) {
        (Some(e), None) if hex32(&e.event_payload) == Some(compose) => {}
        _ => return Err(no(PhalaRefusal::ComposeHash)),
    }
    pinned(Who::Phala, &gateway_measurements(&measured.measurements), &pins.gateway)?;

    let file = serde_json::from_str::<AppCompose>(&a.evidence.app_compose).map_err(|e| malformed("compose file", &e))?.docker_compose_file;
    for (name, value) in [(REPO_URL, &p.repo_url), (REPO_COMMIT, &p.repo_commit)] {
        if !declares(&a.evidence.app_compose, &file, name, value) { return Err(no(PhalaRefusal::Declares(name))); }
    }
    let app_id = measured.measurements.app_id.clone();
    for root in custody(&a.evidence.key_custody, &receipt_keys, &app_id).map_err(|w| no(PhalaRefusal::Custody(w)))? {
        if !pins.kms_roots.contains(&root) { return Err(no(PhalaRefusal::KmsRoot(root))); }
    }
    Ok(PhalaProof {
        keyset_digest: digest, not_after: keyset.not_after, tls_key: *spki_sha256, app_id, compose_sha256: compose,
        repo_url: p.repo_url.clone(), repo_commit: p.repo_commit.clone(), receipt_keys,
    })
}

/// The statement whose SHA-256 the quote's report data carries.
fn statement(digest: &[u8; 32], nonce: &[u8; 32]) -> String {
    format!(r#"{{"keyset_digest":"sha256:{}","nonce":"{}","purpose":"aci.report_data.v1"}}"#, hex::encode(digest), hex::encode(nonce))
}

fn receipt_keys(keyset: &Keyset) -> Result<Vec<(String, [u8; 32])>, String> {
    if keyset.receipt_signing_keys.is_empty() { return Err("it names none".into()); }
    keyset.receipt_signing_keys.iter().map(|k| {
        let key = hex32(&k.public_key).filter(|_| k.algo == "ed25519")
            .ok_or_else(|| format!("{} is not a 32-byte Ed25519 key", k.key_id))?;
        if keyset.e2ee_public_keys.iter().any(|e| hex::decode(&e.public_key).is_ok_and(|b| b == key)) {
            return Err(format!("{} is also an encryption key", k.key_id));
        }
        Ok((k.key_id.clone(), key))
    }).collect()
}

/// Whether the compose file sets `name` to exactly `value`, as one line of an
/// environment list, and `name` appears nowhere else in what was measured.
fn declares(app_compose: &str, compose_file: &str, name: &str, value: &str) -> bool {
    let line = format!("- {name}={value}");
    app_compose.matches(name).count() == 1 && compose_file.lines().any(|l| l.trim() == line)
}

/// The dstack key service's chain behind each receipt key: the app key signs
/// the key's purpose and its key-service key, and a key-service root signs the
/// measured app id with the app key. Returns each chain's root, compressed hex.
fn custody(custody: &Custody, receipt_keys: &[(String, [u8; 32])], app_id: &[u8]) -> Result<Vec<String>, String> {
    if custody.provider != "dstack-kms" { return Err(format!("the provider is {}, not dstack-kms", custody.provider)); }
    receipt_keys.iter().map(|(id, key)| {
        let entry = custody.keys.iter()
            .find(|k| k["role"] == "receipt" && k["public_key"].as_str().and_then(hex32) == Some(*key))
            .ok_or_else(|| format!("no custody entry for receipt key {id}"))?;
        let entry: CustodyKey = serde_json::from_value(entry.clone()).map_err(|e| format!("the entry for {id}: {e}"))?;
        if entry.purpose != CUSTODY_PURPOSE { return Err(format!("the entry for {id} is for {}", entry.purpose)); }
        let [purpose_sig, root_sig] = entry.signature_chain.as_slice() else {
            return Err(format!("the chain for {id} does not hold two signatures"));
        };
        let kms = hex::decode(&entry.kms_public_key).ok().and_then(|b| VerifyingKey::from_sec1_bytes(&b).ok())
            .ok_or_else(|| format!("the key-service key for {id} is not a secp256k1 key"))?;
        let app = recover(format!("{}:{}", entry.purpose, compressed(&kms)).as_bytes(), purpose_sig)?;
        let issued = [b"dstack-kms-issued:".as_slice(), app_id, app.to_sec1_point(true).as_bytes()].concat();
        Ok(compressed(&recover(&issued, root_sig)?))
    }).collect()
}

fn compressed(key: &VerifyingKey) -> String { hex::encode(key.to_sec1_point(true).as_bytes()) }

/// The secp256k1 key that made a 65-byte recoverable signature over
/// Keccak-256 of `message`.
fn recover(message: &[u8], signature: &str) -> Result<VerifyingKey, String> {
    let sig = hex::decode(signature).ok().filter(|s| s.len() == 65).ok_or("a chain signature is not 65 bytes of hex")?;
    let v = match sig[64] { v @ 0..=3 => v, v @ 27..=30 => v - 27, _ => return Err("a chain signature has an unknown recovery byte".into()) };
    let sig_rs = Signature::from_slice(&sig[..64]).map_err(|_| "a chain signature is not a secp256k1 signature")?;
    let id = RecoveryId::from_byte(v).ok_or("a chain signature has an unknown recovery byte")?;
    VerifyingKey::recover_from_prehash(&Keccak256::digest(message), &sig_rs, id).map_err(|_| "no key can be recovered from a chain signature".into())
}

/// RFC 8785 canonical JSON, for the documents ACI hashes: member names sorted
/// (ASCII only, so byte order is UTF-16 order), no whitespace, integers only.
pub(crate) fn jcs(value: &Value) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    write_jcs(value, &mut out)?;
    Ok(out)
}

fn write_jcs(value: &Value, out: &mut Vec<u8>) -> Result<(), String> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => out.extend(serde_json::to_vec(value).expect("JSON serializes")),
        Value::Number(n) if n.is_i64() || n.is_u64() => out.extend(n.to_string().bytes()),
        Value::Number(n) => return Err(format!("a number that is not an integer ({n})")),
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 { out.push(b','); }
                write_jcs(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut names: Vec<&String> = map.keys().collect();
            if names.iter().any(|n| !n.is_ascii()) { return Err("a member name that is not ASCII".into()); }
            names.sort();
            out.push(b'{');
            for (i, name) in names.into_iter().enumerate() {
                if i > 0 { out.push(b','); }
                out.extend(serde_json::to_vec(name).expect("JSON serializes"));
                out.push(b':');
                write_jcs(&map[name], out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> [u8; 32] { Sha256::digest(bytes).into() }
fn prefixed(digest: &[u8; 32]) -> String { format!("sha256:{}", hex::encode(digest)) }
fn lower_hex(text: &str) -> bool { text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
fn hex32(text: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text, &mut out).ok().map(|()| out)
}
fn attempts(route: &Route) -> u32 { match route { Route::Direct => 1, Route::Tor(_) => PATHS } }

/// Phala's model list, kept to the models served in sealed hardware that
/// answer chat in text; the shape of Phala's own answer otherwise.
pub fn phala_models(route: &Route, require_pq: bool) -> Result<Value, Stop> {
    models_at(route, PHALA, &mozilla(), require_pq)
}

fn models_at(route: &Route, host: &str, roots: &RootCertStore, require_pq: bool) -> Result<Value, Stop> {
    let body = retry_tor_get(route, "models", attempts(route), |r| {
        let (mut tls, _, _) = connect_with_policy(r, host, roots, require_pq)?;
        let answer = request(&mut tls, "GET", host, "/v1/models", &[("Accept", "application/json")], None, MODELS_LIMIT)?;
        Ok(check_status(PHALA, answer, true)?.body)
    }).map_err(Stop::Fetch)?;
    chat_models(&body).ok_or_else(|| Stop::Fetch(FetchError::Malformed("Phala's model list is not an object with a data list".into())))
}

fn chat_models(body: &[u8]) -> Option<Value> {
    let mut list: Value = serde_json::from_slice(body).ok()?;
    let holds = |m: &Value, field: &str, item: &str| m[field].as_array().is_some_and(|a| a.iter().any(|v| v == item));
    list.get_mut("data")?.as_array_mut()?
        .retain(|m| m["is_tee"] == true && holds(m, "supported_endpoints", CHAT) && holds(m, "output_modalities", "text"));
    Some(list)
}

/// Phala's attestation report under a fresh nonce, with the key hash and TLS
/// facts of the connection it came on.
pub fn fetch_phala_attestation(route: &Route, require_pq: bool) -> Result<Fetched, FetchError> {
    attestation_at(route, PHALA, &mozilla(), require_pq)
}

fn attestation_at(route: &Route, host: &str, roots: &RootCertStore, require_pq: bool) -> Result<Fetched, FetchError> {
    let nonce = random().ok_or_else(|| FetchError::Connect("no randomness for the nonce".into()))?;
    let path = format!("/v1/aci/attestation?nonce={}", hex::encode(nonce));
    retry_tor_get(route, "aci", attempts(route), |r| {
        let (mut tls, spki_sha256, tls_session) = connect_with_policy(r, host, roots, require_pq)?;
        let answer = request(&mut tls, "GET", host, &path, &[("Accept", "application/json")], None, REPORT_LIMIT)?;
        Ok(Fetched { report: check_status(PHALA, answer, true)?.body, nonce, spki_sha256, tls: tls_session })
    })
}

/// Intel's collateral for the platform family of Phala's quote, from Intel.
pub fn fetch_phala_collateral(route: &Route, report: &[u8]) -> Result<Vec<Collateral>, FetchError> {
    fetch_families(route, quote_family(report)?)
}

fn quote_family(report: &[u8]) -> Result<BTreeSet<(String, String)>, FetchError> {
    let report: Report = serde_json::from_slice(report).map_err(|e| FetchError::Malformed(format!("Phala's report: {e}")))?;
    let quote = hex::decode(&report.attestation.evidence.quote).map_err(|_| FetchError::Malformed("Phala's quote is not hex".into()))?;
    Ok(BTreeSet::from([family(&quote).map_err(FetchError::Malformed)?]))
}

/// A passed proof of Phala's gateway: a kept one within `proof_age`, or a new
/// one. Nothing is sent to the chat endpoint.
pub fn phala_check(routes: &Routes, pins: &PhalaPins, kept: &mut Kept, proof_age: Duration, require_pq: bool) -> Result<PhalaPassed, Stop> {
    check_at(routes, PHALA, &mozilla(), pins, kept, proof_age, require_pq)
}

fn check_at(
    routes: &Routes, host: &str, roots: &RootCertStore, pins: &PhalaPins, kept: &mut Kept, proof_age: Duration, require_pq: bool,
) -> Result<PhalaPassed, Stop> {
    if proof_age > HOUR { return Err(Stop::Request("the proof age is over an hour".into())); }
    let age = proof_age.as_secs();
    let via_tor = !matches!(routes.service, Route::Direct);
    if let Some(p) = kept.phala.proof_for(via_tor, pins, age, seconds()?) {
        if !require_pq || p.tls.as_ref().is_some_and(TlsSession::is_hybrid_pqc) { return Ok(p); }
    }
    kept.phala.proofs.remove(&via_tor);
    let passed = prove(routes, host, roots, pins, kept, require_pq)?;
    if age > 0 { kept.phala.proofs.insert(via_tor, (pins.clone(), passed.clone())); }
    Ok(passed)
}

fn prove(routes: &Routes, host: &str, roots: &RootCertStore, pins: &PhalaPins, kept: &mut Kept, require_pq: bool) -> Result<PhalaPassed, Stop> {
    let fetched = attestation_at(&routes.service, host, roots, require_pq).map_err(fetch_stop(require_pq))?;
    let families = quote_family(&fetched.report).map_err(Stop::Fetch)?;
    let now = seconds()?;
    let collateral = kept.collateral_for(&routes.intel, families, now)?;
    let proof = verify_phala(&fetched.report, &fetched.nonce, &fetched.spki_sha256, collateral, pins, now).map_err(Stop::Refused)?;
    kept.phala.remember(&proof);
    Ok(PhalaPassed { proof, at: now, tls: Some(fetched.tls) })
}

/// Sends one chat request to Phala, after a passed proof, on a connection
/// showing the proven TLS key; the reply comes back only with a receipt that
/// checks out against the bytes sent and received.
pub fn phala_ask(
    routes: &Routes, api_key: &str, body: &Value, pins: &PhalaPins, kept: &mut Kept, proof_age: Duration, require_pq: bool,
) -> Result<PhalaAnswered, Stop> {
    ask_at(routes, PHALA, &mozilla(), api_key, body, pins, kept, proof_age, require_pq)
}

#[allow(clippy::too_many_arguments)]
fn ask_at(
    routes: &Routes, host: &str, roots: &RootCertStore, api_key: &str, body: &Value, pins: &PhalaPins,
    kept: &mut Kept, proof_age: Duration, require_pq: bool,
) -> Result<PhalaAnswered, Stop> {
    if api_key.is_empty() || !api_key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Stop::Request("the key is empty or holds characters a header cannot carry".into()));
    }
    let sent = prepared(body)?;
    let passed = check_at(routes, host, roots, pins, kept, proof_age, require_pq)?;
    let answered = send(routes, host, roots, api_key, &sent, &passed, pins, kept, require_pq);
    if matches!(answered, Err(Stop::Pin | Stop::Connect(_) | Stop::Reply(_) | Stop::Receipt(_))) {
        kept.phala.proofs.remove(&!matches!(routes.service, Route::Direct));
    }
    answered
}

/// The request bytes, serialized once: the caller's object, not streamed, for
/// zero data retention and verified hardware only.
fn prepared(body: &Value) -> Result<Vec<u8>, Stop> {
    let Value::Object(mut body) = body.clone() else { return Err(Stop::Request("it is not a JSON object".into())); };
    body.insert("stream".into(), Value::Bool(false));
    let Value::Object(provider) = body.entry("provider").or_insert_with(|| json!({})) else {
        return Err(Stop::Request("`provider` is not an object".into()));
    };
    provider.insert("zdr".into(), Value::Bool(true));
    provider.insert("aci_verified".into(), Value::Bool(true));
    Ok(serde_json::to_vec(&body).expect("a JSON map serializes"))
}

#[allow(clippy::too_many_arguments)]
fn send(
    routes: &Routes, host: &str, roots: &RootCertStore, api_key: &str, sent: &[u8], passed: &PhalaPassed,
    pins: &PhalaPins, kept: &mut Kept, require_pq: bool,
) -> Result<PhalaAnswered, Stop> {
    let (mut tls, spki_sha256, tls_session) = connect_with_policy(&routes.service, host, roots, require_pq).map_err(Stop::Connect)?;
    if spki_sha256 != passed.proof.tls_key { return Err(Stop::Pin); }
    tls.sock.set_read_timeout(Some(REPLY_WAIT)).map_err(|e| Stop::Connect(e.into()))?;
    let auth = format!("Bearer {api_key}");
    let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/json"), ("Accept", "application/json")];
    let mut answer = request(&mut tls, "POST", host, CHAT, &headers, Some(sent), REPLY_LIMIT).map_err(|e| match e {
        FetchError::Compressed => Stop::Reply("Phala's reply came compressed, which was not asked for".into()),
        e => Stop::Send(e),
    })?;
    if !(200..300).contains(&answer.status) {
        answer.body = String::from_utf8_lossy(&answer.body).replace(api_key, "[the key]").into_bytes();
        return Err(Stop::Status { service: "Phala", code: answer.status, detail: answer.detail() });
    }
    let reply: Value = serde_json::from_slice(&answer.body).map_err(|_| Stop::Reply("Phala's reply is not JSON".into()))?;
    let id = answer.header("x-receipt-id").ok_or_else(|| Stop::Receipt("Phala sent no receipt id".into()))?.to_owned();
    let gateway = Gateway { routes, host, roots, tls_key: &passed.proof.tls_key, require_pq };
    let receipt = receipt(&gateway, &auth, &id, sent, &answer.body, pins, kept)
        .map_err(|w| Stop::Receipt(w.replace(api_key, "[the key]")))?;
    Ok(PhalaAnswered { proof: passed.proof.clone(), proof_passed_at: passed.at, tls: Some(tls_session), reply, receipt })
}

/// Where the receipt and its sessions are fetched: the gateway the request
/// went to, on connections showing the proven TLS key.
struct Gateway<'a> { routes: &'a Routes<'a>, host: &'a str, roots: &'a RootCertStore, tls_key: &'a [u8; 32], require_pq: bool }

impl Gateway<'_> {
    /// One GET, tried again through Tor on a new circuit when an exit fails
    /// it, and after a short wait when the document is not there yet.
    fn get(&self, path: &str, auth: Option<&str>, limit: usize) -> Result<Vec<u8>, String> {
        let route = &self.routes.service;
        let mut headers = vec![("Accept", "application/json")];
        headers.extend(auth.map(|a| ("Authorization", a)));
        for wait in 0..=NOT_FOUND_RETRIES {
            if wait > 0 { sleep(Duration::from_millis(250 * wait)); }
            let got = retry_tor_get(route, "aci", attempts(route), |r| {
                let (mut tls, spki_sha256, _) = connect_with_policy(r, self.host, self.roots, self.require_pq)?;
                if spki_sha256 != *self.tls_key {
                    return Err(FetchError::Connect("the gateway showed a TLS key other than the proven one".into()));
                }
                let answer = request(&mut tls, "GET", self.host, path, &headers, None, limit)?;
                if answer.status == 404 { return Ok(None); }
                Ok(Some(check_status(PHALA, answer, false)?.body))
            }).map_err(|e| format!("fetching {path}: {e}"))?;
            if let Some(body) = got { return Ok(body); }
        }
        Err(format!("Phala does not have {path}"))
    }
}

fn receipt(gateway: &Gateway, auth: &str, id: &str, sent: &[u8], received: &[u8], pins: &PhalaPins, kept: &mut Kept) -> Result<Receipt, String> {
    let doc = gateway.get(&format!("/v1/aci/receipts/{}", percent_encode(id)), Some(auth), RECEIPT_LIMIT)?;
    let value: Value = serde_json::from_slice(&doc).map_err(|_| "Phala's receipt is not JSON".to_owned())?;
    let r: ReceiptDoc = serde_json::from_value(value.clone()).map_err(|e| format!("Phala's receipt: {e}"))?;
    if r.api_version != API || r.receipt_id != id || r.endpoint != CHAT || r.method != "POST" {
        return Err("the receipt is not for this chat request".into());
    }
    let digest = r.workload_keyset_digest.strip_prefix("sha256:").and_then(hex32).ok_or("the receipt names no keyset digest")?;
    let keyset = match kept.phala.keyset(&digest) {
        Some(k) => k,
        None => fresh_keyset(gateway, pins, kept, &digest)?,
    };
    let key = keyset.receipt_keys.iter().find(|(k, _)| *k == r.key_id).map(|(_, key)| *key)
        .ok_or_else(|| format!("the receipt is signed with {}, which the proven keyset does not hold", r.key_id))?;
    verify_signature(&value, &key)?;
    if r.served_at >= keyset.not_after { return Err("the receipt was signed after its keyset expired".into()); }
    if r.served_at.abs_diff(seconds().map_err(|s| s.to_string())?) > CLOCK_SKEW {
        return Err("the receipt's time is more than ten minutes from this computer's clock".into());
    }
    let mut upstream = Vec::new();
    for (session_id, model_id) in events(&r.event_log, sent, received)? {
        let s = session(gateway, &session_id, kept)?;
        if !(s.established_at <= r.served_at && r.served_at < s.expires_at) {
            return Err(format!("the receipt's time is outside session {session_id}"));
        }
        upstream.push(Upstream { session_id, model_id, host: s.upstream_name, tee_source: s.tee_source });
    }
    Ok(Receipt {
        id: r.receipt_id, served_at: r.served_at, key_id: r.key_id,
        request_sha256: hex::encode(sha256(sent)), response_sha256: hex::encode(sha256(received)), upstream,
    })
}

/// A keyset the receipt names that no proof here has established: up to three
/// new proofs, stopping at the first that establishes it.
fn fresh_keyset(gateway: &Gateway, pins: &PhalaPins, kept: &mut Kept, digest: &[u8; 32]) -> Result<PhalaProof, String> {
    let mut last = String::new();
    for _ in 0..FRESH_PROOFS {
        match prove(gateway.routes, gateway.host, gateway.roots, pins, kept, gateway.require_pq) {
            Ok(p) if p.proof.keyset_digest == *digest => return Ok(p.proof),
            Ok(_) => last = "a new proof established another keyset".into(),
            Err(stop) => last = stop.to_string(),
        }
    }
    Err(format!("the receipt names a keyset no proof here established (sha256:{}); last try: {last}", hex::encode(digest)))
}

/// The Ed25519 signature over the canonical receipt without its signature.
fn verify_signature(receipt: &Value, key: &[u8; 32]) -> Result<(), String> {
    let mut unsigned = receipt.clone();
    let signature = unsigned.as_object_mut().and_then(|m| m.remove("signature"))
        .and_then(|s| hex::decode(s.as_str()?).ok()).ok_or("the receipt has no hex signature")?;
    UnparsedPublicKey::new(&ED25519, key).verify(&jcs(&unsigned)?, &signature)
        .map_err(|_| "the receipt's signature does not verify".into())
}

/// The receipt's events against the bytes sent and received; the verified
/// upstream hops, as session and model.
fn events(log: &[Value], sent: &[u8], received: &[u8]) -> Result<Vec<(String, String)>, String> {
    let of = |kind: &'static str| log.iter().filter(move |e| e["type"] == kind);
    for (kind, bytes, what) in [("request.received", sent, "sent"), ("response.returned", received, "received")] {
        let mut found = of(kind);
        match (found.next(), found.next()) {
            (Some(e), None) if e["body_hash"] == prefixed(&sha256(bytes)) => {}
            (Some(_), None) => return Err(format!("the receipt's {kind} event is over other bytes than Cloak {what}")),
            _ => return Err(format!("the receipt does not hold exactly one {kind} event")),
        }
    }
    let hops = of("upstream.verified").map(|e| {
        let session = e["session_id"].as_str().filter(|s| s.len() == 64 && lower_hex(s));
        match (e["result"].as_str(), e["required"].as_bool(), session, e["model_id"].as_str()) {
            (Some("verified"), Some(true), Some(s), Some(m)) => Ok((s.to_owned(), m.to_owned())),
            _ => Err("the receipt holds an upstream hop that is not a required, verified one with a session".to_owned()),
        }
    }).collect::<Result<Vec<_>, _>>()?;
    if hops.is_empty() { return Err("the receipt holds no verified upstream hop".into()); }
    Ok(hops)
}

fn session(gateway: &Gateway, id: &str, kept: &mut Kept) -> Result<Session, String> {
    if let Some((_, s)) = kept.phala.sessions.iter().find(|(k, _)| k == id) { return Ok(s.clone()); }
    let s = verify_session(id, &gateway.get(&format!("/v1/aci/sessions/{id}"), None, SESSION_LIMIT)?)?;
    kept.phala.sessions.push((id.to_owned(), s.clone()));
    if kept.phala.sessions.len() > KEPT_SESSIONS { kept.phala.sessions.remove(0); }
    Ok(s)
}

/// A session record, which must hash to the id the receipt cites and hold
/// evidence that hashes to its digest, asserted as attested hardware.
fn verify_session(id: &str, doc: &[u8]) -> Result<Session, String> {
    let value: Value = serde_json::from_slice(doc).map_err(|_| format!("session {id} is not JSON"))?;
    if hex::encode(sha256(&jcs(&value)?)) != id { return Err(format!("session {id} does not hash to its id")); }
    let d: SessionDoc = serde_json::from_value(value).map_err(|e| format!("session {id}: {e}"))?;
    let evidence = d.evidence.data.strip_prefix("data:").and_then(|t| t.rsplit_once(";base64,"))
        .and_then(|(_, b)| STANDARD.decode(b).ok()).ok_or_else(|| format!("session {id}'s evidence is not base64 data"))?;
    if prefixed(&sha256(&evidence)) != d.evidence.digest { return Err(format!("session {id}'s evidence does not hash to its digest")); }
    if d.claims.tee_attested.status != "asserted" { return Err(format!("session {id} does not assert attested hardware")); }
    Ok(Session { established_at: d.established_at, expires_at: d.expires_at, upstream_name: d.upstream_name, tee_source: d.claims.tee_attested.source })
}

#[cfg(test)]
mod vectors {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{json, Value};

    use super::*;

    // Values from spec/test-vectors.md of github.com/Dstack-TEE/private-ai-gateway
    // at commit 7a129d44256ad1e532754a0e8942c81371c6c560.
    const KEYSET: &str = r#"{"e2ee_public_keys":[{"algo":"x25519-aes-256-gcm-hkdf-sha256","key_id":"e2ee-1","public_key":"5dfedd3b6bd47f6fa28ee15d969d5bb0ea53774d488bdaf9df1c6e0124b3ef22"}],"not_after":1800000000,"receipt_signing_keys":[{"algo":"ed25519","key_id":"receipt-1","public_key":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394"}],"subject":"dstack-app://example-app","tls_public_keys":[{"domain":"api.example.com","spki_sha256":"c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0"}]}"#;
    const SESSION: &str = r#"{"api_version":"aci/1","channel_binding":[{"origin":"https://upstream.example.com","spki_sha256":"d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1","type":"tls_spki_sha256"}],"claims":{"extra":{"gpu_arch":"HOPPER","tcb_status":"UpToDate"},"model_weights_provenance":{"status":"unknown"},"no_unattested_accelerators":{"status":"unknown"},"os_known_good":{"status":"unknown"},"serving_software_known_good":{"status":"unknown"},"tcb_up_to_date":{"status":"unknown"},"tee_attested":{"reason":"example quote verified","source":"hardware_proven","status":"asserted"}},"endpoint":"https://upstream.example.com","established_at":1750000000,"evidence":{"data":"data:text/plain;base64,ZXhhbXBsZS1ldmlkZW5jZQ==","digest":"sha256:80d70e44d0ae1e829fd5f37c3ee4a60dfbea8d3aa18407ea3f34cf7ec91da34d"},"expires_at":1750003600,"upstream_name":"demo-upstream","verifier_id":"example/1"}"#;
    const RECEIPT: &str = r#"{"api_version":"aci/1","chat_id":"chatcmpl-123","endpoint":"/v1/chat/completions","event_log":[{"body_hash":"sha256:94d809bf47380d8a2eab0eb6e126d4dda9364b0b4725cdf7ead52dd70b2aa87b","type":"request.received"},{"body_hash":"sha256:94d809bf47380d8a2eab0eb6e126d4dda9364b0b4725cdf7ead52dd70b2aa87b","type":"request.forwarded"},{"model_id":"demo-model","required":true,"result":"verified","session_id":"edb59d422de0973fff92ef0367fe5b2f3d4cd3a257fe709fd00c8996f1610fdf","type":"upstream.verified"},{"body_hash":"sha256:dedfffe5b14d031b8e2c01996d021a15293cb7c63b56be7e4be9e89b6f0a5f61","type":"response.returned"}],"key_id":"receipt-1","method":"POST","model":"demo-model","receipt_id":"rcpt-0001","served_at":1750000000,"signature":"052e083e4ecd4ed0913db0367454ac1d6cf571bcbcd80f70fc8ef148bed2cd8f268f5c2ba7d3ad3fd7197993079148551bdd40c074010b03b91b8a42c5614906","workload_keyset_digest":"sha256:53a5cd44b30dcc51999754c719f2628a041f174ecbf9662a6f8e898a10cd9371"}"#;
    pub(super) const RECEIPT_KEY: &str = "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394";

    #[test]
    fn the_published_digests_reproduce() {
        let keyset: Value = serde_json::from_str(KEYSET).unwrap();
        let shuffled: Value = serde_json::from_str(&serde_json::to_string_pretty(&keyset).unwrap()).unwrap();
        assert_eq!(jcs(&shuffled).unwrap(), KEYSET.as_bytes());
        let digest = sha256(KEYSET.as_bytes());
        assert_eq!(prefixed(&digest), "sha256:53a5cd44b30dcc51999754c719f2628a041f174ecbf9662a6f8e898a10cd9371");
        let nonce: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert_eq!(hex::encode(sha256(statement(&digest, &nonce).as_bytes())), "df2174d28130852b413646a3786927b93e94c11d770268b65def8bdba45cb49e");

        let session = verify_session("edb59d422de0973fff92ef0367fe5b2f3d4cd3a257fe709fd00c8996f1610fdf", SESSION.as_bytes()).unwrap();
        assert_eq!((session.established_at, session.expires_at, session.upstream_name.as_str(), session.tee_source.as_str()),
            (1750000000, 1750003600, "demo-upstream", "hardware_proven"));
        assert!(verify_session(&"0".repeat(64), SESSION.as_bytes()).is_err());
        assert!(jcs(&json!({"a": 1.5})).is_err());
    }

    #[test]
    fn the_published_receipt_verifies_over_the_published_bodies() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
        assert_eq!(hex::encode(key.public_key().as_ref()), RECEIPT_KEY);
        let receipt: Value = serde_json::from_str(RECEIPT).unwrap();
        let mut unsigned = receipt.clone();
        unsigned.as_object_mut().unwrap().remove("signature");
        assert_eq!(hex::encode(sha256(&jcs(&unsigned).unwrap())), "36aedee54c93158af8d7708cdbca47a1e7c0931a8cba531453b21b354a882c68");
        verify_signature(&receipt, &hex32(RECEIPT_KEY).unwrap()).unwrap();
        let mut forged = receipt.clone();
        forged["served_at"] = json!(1750000001);
        assert!(verify_signature(&forged, &hex32(RECEIPT_KEY).unwrap()).is_err());

        let sent = br#"{"messages":[{"content":"hi","role":"user"}],"model":"demo-model"}"#;
        let received = br#"{"choices":[],"id":"chatcmpl-123"}"#;
        let log = receipt["event_log"].as_array().unwrap();
        assert_eq!(events(log, sent, received).unwrap(),
            [("edb59d422de0973fff92ef0367fe5b2f3d4cd3a257fe709fd00c8996f1610fdf".to_owned(), "demo-model".to_owned())]);
        assert!(events(log, received, sent).is_err());
    }

    #[test]
    fn the_published_custody_root_recovers() {
        // Values from crates/aci-verify/src/dstack.rs of the same repository and commit.
        let issued = [
            b"dstack-kms-issued:".as_slice(),
            &hex::decode("0404040404040404040404040404040404040404").unwrap(),
            &hex::decode("024d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766").unwrap(),
        ].concat();
        let signature = "e5dc84b50389f95eb1f783986bbcaffaa1e8f9b34f7b32c89b41cd3b6818a62b3bab7d52439ad6c1ffdb154687a9bef4998a76df810d7ca4ae035d0363e5db4c1b";
        assert_eq!(compressed(&recover(&issued, signature).unwrap()), "031b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f");
    }

    #[test]
    fn the_model_list_keeps_sealed_text_chat_models() {
        let model = |id: &str, tee: bool, endpoint: &str, output: &str| json!({
            "id": id, "is_tee": tee, "supported_endpoints": [endpoint, "/v1/completions"], "output_modalities": [output], "context_length": 262144,
        });
        let list = json!({"data": [
            model("sealed-chat", true, CHAT, "text"),
            model("open-chat", false, CHAT, "text"),
            model("sealed-embeddings", true, "/v1/embeddings", "text"),
            model("sealed-images", true, CHAT, "image"),
            {"id": "unmarked", "supported_endpoints": [CHAT], "output_modalities": ["text"]},
        ]});
        let kept = chat_models(list.to_string().as_bytes()).unwrap();
        assert_eq!(kept, json!({"data": [model("sealed-chat", true, CHAT, "text")]}));
        assert!(chat_models(b"[]").is_none());
    }

    #[test]
    fn the_compose_file_sets_the_commit_exactly_once() {
        let file = |lines: &[&str]| format!("services:\n  gateway:\n    environment:\n{}", lines.iter().map(|l| format!("      - {l}\n")).collect::<String>());
        let check = |f: &str, value: &str| declares(&json!({"docker_compose_file": f}).to_string(), f, REPO_COMMIT, value);
        let commit = "be2eb4164b775d6e52e8a9badb02a1a9232442bf";
        assert!(check(&file(&[&format!("{REPO_COMMIT}={commit}")]), commit));
        assert!(!check(&file(&[&format!("{REPO_COMMIT}={commit}"), &format!("{REPO_COMMIT}={commit}")]), commit));
        assert!(!check(&file(&[&format!("{REPO_COMMIT}={commit}0")]), commit));
        assert!(!check(&file(&[&format!("OTHER={commit}")]), commit));
    }
}

#[cfg(test)]
mod stand_in {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use aws_lc_rs::signature::Ed25519KeyPair;
    use rustls::{ServerConnection, StreamOwned};
    use serde_json::{json, Value};

    use super::vectors::RECEIPT_KEY;
    use super::*;
    use crate::fetch::NEAR;
    use crate::gate::{accept_tls, header, pinned, roots, server_config, socks_accept};
    use crate::{respond, Pins, Proxy, SocksAddr};

    #[derive(Clone, Copy, PartialEq)]
    enum Plan { Good, WrongResponseHash, WrongRequestHash, BadSignature, NoReceiptId, UpstreamFailed, NotRequired, UnknownDigest, SessionMismatch }

    const KEYSET: [u8; 32] = [7; 32];
    const REPLY: &[u8] = br#"{"choices":[{"message":{"role":"assistant","content":"pong"}}],"id":"chatcmpl-1"}"#;
    /// Each request the stand-in read: its head and its body.
    type Requests = Vec<(String, Vec<u8>)>;
    type Seen = Arc<Mutex<Requests>>;

    fn pins() -> PhalaPins { PhalaPins { repo_url: "https://example.invalid/gateway.git".into(), kms_roots: Vec::new(), gateway: Vec::new() } }

    fn kept_with_proof(pins: &PhalaPins, tls_key: [u8; 32], now: u64) -> Kept {
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let proof = PhalaProof {
            keyset_digest: KEYSET, not_after: now + DAY, tls_key, app_id: vec![1; 20], compose_sha256: [3; 32],
            repo_url: pins.repo_url.clone(), repo_commit: "0".repeat(40), receipt_keys: vec![("receipt-1".into(), hex32(RECEIPT_KEY).unwrap())],
        };
        kept.phala.remember(&proof);
        kept.phala.proofs.insert(true, (pins.clone(), PhalaPassed { proof, at: now - 5, tls: None }));
        kept
    }

    fn session_doc(now: u64) -> Value {
        json!({
            "api_version": "aci/1", "claims": {"tee_attested": {"source": "hardware_proven", "status": "asserted"}},
            "endpoint": "https://upstream.example", "established_at": now - 60, "expires_at": now + 3600,
            "evidence": {"data": "data:text/plain;base64,ZXhhbXBsZS1ldmlkZW5jZQ==", "digest": "sha256:80d70e44d0ae1e829fd5f37c3ee4a60dfbea8d3aa18407ea3f34cf7ec91da34d"},
            "upstream_name": "stand-in-upstream", "verifier_id": "stand-in/1",
        })
    }

    fn receipt_doc(plan: Plan, now: u64, sent: &[u8]) -> Vec<u8> {
        let hash = |b: &[u8]| prefixed(&sha256(b));
        let mut doc = json!({
            "api_version": "aci/1", "receipt_id": "rcpt-1", "endpoint": CHAT, "method": "POST", "served_at": now, "key_id": "receipt-1",
            "workload_keyset_digest": prefixed(if plan == Plan::UnknownDigest { &[8; 32] } else { &KEYSET }),
            "event_log": [
                {"type": "request.received", "body_hash": hash(if plan == Plan::WrongRequestHash { b"other" } else { sent })},
                {"type": "upstream.verified", "model_id": "demo-model", "session_id": hex::encode(sha256(&jcs(&session_doc(now)).unwrap())),
                 "result": if plan == Plan::UpstreamFailed { "failed" } else { "verified" }, "required": plan != Plan::NotRequired},
                {"type": "response.returned", "body_hash": hash(if plan == Plan::WrongResponseHash { b"other" } else { REPLY })},
            ],
        });
        let mut signature = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap().sign(&jcs(&doc).unwrap()).as_ref().to_vec();
        if plan == Plan::BadSignature { signature[0] ^= 1; }
        doc["signature"] = json!(hex::encode(signature));
        serde_json::to_vec(&doc).unwrap()
    }

    /// A stand-in for Phala's gateway behind a SOCKS listener on this
    /// machine, answering the chat request, its receipt and its session as
    /// the plan says, and anything else with 404.
    fn gateway(plan: Plan, now: u64) -> (SocketAddr, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Seen = Arc::default();
        let log = seen.clone();
        thread::spawn(move || {
            let mut sent = Vec::new();
            for tcp in listener.incoming() {
                let mut tcp = tcp.unwrap();
                socks_accept(&mut tcp, None);
                let mut tls = StreamOwned::new(ServerConnection::new(server_config()).unwrap(), tcp);
                let Some((head, body)) = read(&mut tls) else { continue };
                let line = head.lines().next().unwrap().to_owned();
                log.lock().unwrap().push((head.clone(), body.clone()));
                let path = line.split(' ').nth(1).unwrap().to_owned();
                let (status, extra, out) = match path.as_str() {
                    CHAT => { sent = body; ("200 OK", if plan == Plan::NoReceiptId { "" } else { "X-Receipt-Id: rcpt-1\r\n" }, REPLY.to_vec()) }
                    "/v1/aci/receipts/rcpt-1" => ("200 OK", "", receipt_doc(plan, now, &sent)),
                    p if p.starts_with("/v1/aci/sessions/") => {
                        let mut doc = session_doc(now);
                        if plan == Plan::SessionMismatch { doc["upstream_name"] = json!("another-upstream"); }
                        ("200 OK", "", serde_json::to_vec(&doc).unwrap())
                    }
                    _ => ("404 Not Found", "", b"{}".to_vec()),
                };
                let _ = write!(tls, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", out.len())
                    .and_then(|()| tls.write_all(&out));
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        });
        (addr, seen)
    }

    fn read(tls: &mut impl Read) -> Option<(String, Vec<u8>)> {
        let mut data = Vec::new();
        let mut chunk = [0u8; 16 << 10];
        loop {
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8(data[..end].to_vec()).ok()?;
                let len: usize = header(&head, "content-length").map_or(0, |v| v.parse().unwrap());
                if data.len() >= end + 4 + len { return Some((head, data[end + 4..end + 4 + len].to_vec())); }
            }
            match tls.read(&mut chunk) { Ok(n) if n > 0 => data.extend_from_slice(&chunk[..n]), _ => return None }
        }
    }

    fn routes(addr: SocketAddr) -> Routes<'static> {
        let proxy = Proxy { addr: SocksAddr::Tcp(addr), user: "phala", password: "cloak" };
        Routes { service: Route::Tor(proxy), intel: Route::Tor(proxy) }
    }

    fn ask(plan: Plan) -> (Result<PhalaAnswered, Stop>, Requests) {
        let now = seconds().unwrap();
        let (addr, seen) = gateway(plan, now);
        let mut kept = kept_with_proof(&pins(), pinned(), now);
        let body = json!({"model": "demo-model", "messages": [{"role": "user", "content": "ping"}], "stream": true, "provider": {"order": ["phala"]}});
        let out = ask_at(&routes(addr), NEAR, &roots(), "sk-stand-in", &body, &pins(), &mut kept, Duration::from_secs(600), false);
        let seen = seen.lock().unwrap().clone();
        (out, seen)
    }

    #[test]
    fn a_matching_receipt_returns_the_reply() {
        let (out, seen) = ask(Plan::Good);
        let answered = out.unwrap();
        let (chat_head, sent) = &seen[0];
        assert!(chat_head.starts_with("POST /v1/chat/completions "));
        assert_eq!(header(chat_head, "authorization"), Some("Bearer sk-stand-in"));
        let sent_json: Value = serde_json::from_slice(sent).unwrap();
        assert_eq!((&sent_json["stream"], &sent_json["provider"]), (&json!(false), &json!({"order": ["phala"], "zdr": true, "aci_verified": true})));
        assert_eq!(answered.reply, serde_json::from_slice::<Value>(REPLY).unwrap());
        assert_eq!((answered.receipt.request_sha256, answered.receipt.response_sha256), (hex::encode(sha256(sent)), hex::encode(sha256(REPLY))));
        assert_eq!(answered.receipt.upstream, [Upstream {
            session_id: hex::encode(sha256(&jcs(&session_doc(answered.receipt.served_at)).unwrap())),
            model_id: "demo-model".into(), host: "stand-in-upstream".into(), tee_source: "hardware_proven".into(),
        }]);
        let paths: Vec<&str> = seen.iter().map(|(h, _)| h.split(' ').nth(1).unwrap()).collect();
        assert_eq!(paths[1], "/v1/aci/receipts/rcpt-1");
        assert!(paths[2].starts_with("/v1/aci/sessions/"));
        assert!(seen[2].0.lines().all(|l| !l.to_ascii_lowercase().starts_with("authorization")));
    }

    #[test]
    fn a_receipt_that_does_not_match_withholds_the_reply() {
        for (plan, why) in [
            (Plan::WrongResponseHash, "response.returned"), (Plan::WrongRequestHash, "request.received"),
            (Plan::BadSignature, "signature"), (Plan::NoReceiptId, "no receipt id"), (Plan::UpstreamFailed, "upstream hop"),
            (Plan::NotRequired, "upstream hop"), (Plan::UnknownDigest, "no proof here established"), (Plan::SessionMismatch, "does not hash"),
        ] {
            let (out, _) = ask(plan);
            match out {
                Err(stop @ Stop::Receipt(_)) => {
                    assert!(stop.sent());
                    assert!(stop.to_string().contains(why), "{stop}");
                    assert!(!stop.to_string().contains("sk-stand-in"));
                }
                other => panic!("expected a receipt stop for {why}, got {:?}", other.map(|a| a.reply)),
            }
        }
    }

    #[test]
    fn another_connection_key_sends_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || loop { drop(accept_tls(&listener, server_config(), 5, None)); });
        let now = seconds().unwrap();
        let mut kept = kept_with_proof(&pins(), [9; 32], now);
        let body = json!({"model": "demo-model", "messages": [{"role": "user", "content": "ping"}]});
        let out = ask_at(&routes(addr), NEAR, &roots(), "sk-stand-in", &body, &pins(), &mut kept, Duration::from_secs(600), false);
        assert!(matches!(out, Err(Stop::Pin)));
        assert!(!out.unwrap_err().sent());
        assert!(kept.phala.proofs.is_empty());
    }

    fn counting() -> (Value, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        thread::spawn(move || for c in listener.incoming() { counted.fetch_add(1, Ordering::SeqCst); drop(c); });
        (json!({"via": "tor_tcp", "addr": addr.to_string(), "service_identity": "phala", "intel_identity": "intel"}), count)
    }

    #[test]
    fn a_kept_proof_answers_a_check_line_without_a_connection() {
        let (route, count) = counting();
        let now = seconds().unwrap();
        let mut kept = kept_with_proof(&pins(), pinned(), now);
        let near = Pins { gateway: Vec::new(), model: Vec::new() };
        let line = json!({"request": "phala_check", "route": route, "proof_age": 600});
        let ans: Value = serde_json::from_str(&respond(line.to_string().as_bytes(), &near, &pins(), &mut kept)).unwrap();
        assert_eq!(ans, json!({"answer": "passed", "sent": false, "proof": {
            "passed_at": now - 5, "keyset_digest": prefixed(&KEYSET), "not_after": now + DAY, "tls_key_sha256": hex::encode(pinned()),
            "app_id": hex::encode([1; 20]), "compose_sha256": hex::encode([3; 32]), "repo_url": pins().repo_url, "repo_commit": "0".repeat(40),
        }}));
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn proof_age_zero_never_uses_a_kept_proof() {
        let (route, count) = counting();
        let near = Pins { gateway: Vec::new(), model: Vec::new() };
        let now = seconds().unwrap();
        for line in [
            json!({"request": "phala_check", "route": route, "proof_age": 0}),
            json!({"request": "phala_ask", "route": route, "proof_age": 0, "key": "sk-stand-in", "body": {"model": "demo-model", "messages": []}}),
        ] {
            let mut kept = kept_with_proof(&pins(), pinned(), now);
            let before = count.load(Ordering::SeqCst);
            let ans: Value = serde_json::from_str(&respond(line.to_string().as_bytes(), &near, &pins(), &mut kept)).unwrap();
            assert_eq!((&ans["answer"], &ans["stop"], &ans["sent"]), (&json!("stopped"), &json!("fetch"), &json!(false)));
            assert!(count.load(Ordering::SeqCst) > before);
            assert!(kept.phala.proofs.is_empty());
        }
    }
}

/// Read-only checks against the live gateway, with no key; run with
/// `cargo test --locked -- --ignored live`.
#[cfg(test)]
mod live {
    use serde_json::{json, Value};

    use super::*;
    use crate::{respond, Pins};

    fn pins() -> PhalaPins { serde_json::from_str(include_str!("../../../reference/phala-pins.json")).unwrap() }
    fn line(line: Value, kept: &mut Kept) -> Value {
        let near = Pins { gateway: Vec::new(), model: Vec::new() };
        serde_json::from_str(&respond(line.to_string().as_bytes(), &near, &pins(), kept)).unwrap()
    }

    #[test]
    #[ignore]
    fn live_phala_check_passes_over_direct() {
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let ans = line(json!({"request": "phala_check", "route": {"via": "direct"}, "proof_age": 600}), &mut kept);
        println!("{ans}");
        assert_eq!((&ans["answer"], &ans["sent"]), (&json!("passed"), &json!(false)));
    }

    #[test]
    #[ignore]
    fn live_phala_models_lists_sealed_chat_models() {
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let ans = line(json!({"request": "phala_models", "route": {"via": "direct"}}), &mut kept);
        let models = ans["models"]["data"].as_array().unwrap();
        println!("{} sealed text chat models", models.len());
        assert!(!models.is_empty());
    }

    #[test]
    #[ignore]
    fn live_phala_sessions_recompute_to_their_ids() {
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let routes = Routes { service: Route::Direct, intel: Route::Direct };
        let passed = phala_check(&routes, &pins(), &mut kept, HOUR, false).unwrap();
        let gateway = Gateway { routes: &routes, host: PHALA, roots: &mozilla(), tls_key: &passed.proof.tls_key, require_pq: false };
        let list: Value = serde_json::from_slice(&gateway.get("/v1/aci/sessions", None, SESSION_LIMIT).unwrap()).unwrap();
        let ids: Vec<String> = list["sessions"].as_array().unwrap().iter().map(|s| s["session_id"].as_str().unwrap().to_owned()).collect();
        let good = ids.iter().filter(|id| gateway.get(&format!("/v1/aci/sessions/{id}"), None, SESSION_LIMIT).and_then(|d| verify_session(id, &d)).is_ok()).count();
        println!("{good} of {} sessions recompute to their ids", ids.len());
        assert_eq!(good, ids.len());
    }

    #[test]
    #[ignore]
    fn live_phala_ask_with_a_fake_key_stops_at_status_401() {
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let ans = line(json!({"request": "phala_ask", "route": {"via": "direct"}, "proof_age": 600, "key": "sk-not-a-key",
            "body": {"model": "google/gemma-4-31b-it", "messages": [{"role": "user", "content": "hello"}]}}), &mut kept);
        println!("{ans}");
        assert_eq!((&ans["answer"], &ans["stop"], &ans["code"], &ans["sent"]), (&json!("stopped"), &json!("status"), &json!(401), &json!(true)));
    }
}
