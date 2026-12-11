//! Attested E2EE v4 chat requests to NEAR AI Cloud.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::RootCertStore;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::e2ee::{ReplyKey, SealKey, CHAT_PATH};
use crate::fetch::{
    connect_with_policy, families, fetch_families, fetch_ita_tokens_with_policy,
    fetch_report_with_policy, mozilla, request, TlsSession, NEAR,
};
use crate::gpu::keys_cover;
use crate::phala::PhalaKept;
use crate::signature::{fetch_and_verify_signature, SignatureError, SignatureOutcome};
use crate::{
    fetch_ita_keys, verify_gpu, verify_intel, Collateral, FetchError, Pins, Proof, Refusal, Route,
    Routes,
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const REPLY_LIMIT: usize = 8 << 20;
const REPLY_WAIT: Duration = Duration::from_secs(300);
const CONTROLS: &[&str] = &[
    "model", "stream", "temperature", "top_p", "max_tokens", "max_completion_tokens",
    "n", "seed", "stop", "presence_penalty", "frequency_penalty", "parallel_tool_calls",
];

#[derive(Debug)]
pub enum Stop {
    Request(String),
    Fetch(FetchError),
    Refused(Refusal),
    Connect(FetchError),
    Pin,
    Send(FetchError),
    Status { service: &'static str, code: u16, detail: String },
    Reply(String),
    Receipt(String),
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stop::Request(w) => write!(f, "the request cannot be sent: {w}"),
            Stop::Fetch(e) => write!(f, "fetching the proof: {e}"),
            Stop::Refused(r) => write!(f, "the proof was refused: {r}"),
            Stop::Connect(e) => write!(f, "connecting to send the request: {e}"),
            Stop::Pin => write!(f, "the gateway showed a certificate key other than the one its proof is tied to"),
            Stop::Send(e) => write!(f, "sending the request: {e}"),
            Stop::Status { service, code, detail } => write!(f, "{service} answered {code}: {detail}"),
            Stop::Reply(w) => write!(f, "the reply was refused: {w}"),
            Stop::Receipt(w) => write!(f, "the reply is withheld because Phala's receipt did not check out; the message was already sent and may have been charged: {w}"),
        }
    }
}
impl std::error::Error for Stop {}

impl Stop {
    pub fn sent(&self) -> bool {
        matches!(self, Stop::Send(_) | Stop::Status { .. } | Stop::Reply(_) | Stop::Receipt(_))
    }
}

pub struct Kept {
    max_age: u64,
    collateral_at: u64,
    collateral: Vec<Collateral>,
    keys_at: u64,
    keys: Vec<u8>,
    proofs: HashMap<(bool, String, [u8; 32]), Passed>,
    pub(crate) phala: PhalaKept,
}

fn pins_key(pins: &Pins) -> [u8; 32] {
    let mut ctx = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let write_bytes = |c: &mut aws_lc_rs::digest::Context, b: &[u8]| {
        c.update(&(b.len() as u64).to_le_bytes());
        c.update(b);
    };
    ctx.update(&(pins.gateway.len() as u64).to_le_bytes());
    for g in &pins.gateway {
        for f in [
            &g.mrtd, &g.rtmr0, &g.rtmr1, &g.rtmr2,
            &g.app_id, &g.key_provider, &g.mr_kms, &g.os_image_hash,
        ] {
            write_bytes(&mut ctx, f);
        }
    }
    ctx.update(&(pins.model.len() as u64).to_le_bytes());
    for m in &pins.model {
        for f in [
            &m.mrtd, &m.rtmr0, &m.rtmr1, &m.rtmr2, &m.compose_sha256_without_label,
            &m.app_id, &m.key_provider, &m.mr_kms, &m.os_image_hash,
        ] {
            write_bytes(&mut ctx, f);
        }
    }
    ctx.finish().as_ref().try_into().expect("SHA-256 is 32 bytes")
}

#[derive(Clone, Debug)]
pub struct Passed {
    pub proof: Proof,
    pub at: u64,
    pub tls: Option<TlsSession>,
}

impl Kept {
    pub fn new(max_age: Duration) -> Option<Kept> {
        (max_age <= DAY).then(|| Kept {
            max_age: max_age.as_secs(),
            collateral_at: 0,
            collateral: Vec::new(),
            keys_at: 0,
            keys: Vec::new(),
            proofs: HashMap::new(),
            phala: PhalaKept::default(),
        })
    }

    fn route_uses_tor(routes: &Routes) -> bool { !matches!(routes.service, Route::Direct) }

    fn proof_for(&self, via_tor: bool, model: &str, pins: &Pins, proof_age: u64, now: u64) -> Option<Passed> {
        self.proofs
            .get(&(via_tor, model.to_owned(), pins_key(pins)))
            .filter(|p| proof_age > 0 && p.at <= now && now - p.at <= proof_age)
            .cloned()
    }

    pub(crate) fn keep(&mut self, via_tor: bool, model: &str, pins: &Pins, passed: &Passed, proof_age: u64) {
        if proof_age > 0 {
            self.proofs.insert((via_tor, model.to_owned(), pins_key(pins)), passed.clone());
        }
    }

    fn merge_collateral(&mut self, fetched: Vec<Collateral>, expired: bool, now: u64) {
        if expired {
            self.collateral = fetched;
            self.collateral_at = now;
        } else {
            for item in fetched {
                if let Some(slot) = self.collateral.iter_mut().find(|c| c.fmspc == item.fmspc && c.ca == item.ca) {
                    *slot = item;
                } else {
                    self.collateral.push(item);
                }
            }
        }
    }

    pub(crate) fn collateral_for(&mut self, intel: &Route, families: BTreeSet<(String, String)>, now: u64) -> Result<&[Collateral], Stop> {
        let expired = self.collateral.is_empty() || self.collateral_at > now || now - self.collateral_at > self.max_age;
        let covered = !expired && families.iter()
            .all(|(f, ca)| self.collateral.iter().any(|c| &c.fmspc == f && &c.ca == ca));
        if !covered {
            let fetched = fetch_families(intel, families).map_err(Stop::Fetch)?;
            self.merge_collateral(fetched, expired, now);
        }
        Ok(&self.collateral)
    }

    fn keys_for(&mut self, intel: &Route, answer: &[u8], now: u64) -> Result<&[u8], Stop> {
        if !keys_cover(answer, &self.keys) || self.keys_at > now || now - self.keys_at > self.max_age {
            self.keys = fetch_ita_keys(intel).map_err(Stop::Fetch)?;
            self.keys_at = now;
        }
        Ok(&self.keys)
    }
}

#[derive(Debug)]
pub struct Answered {
    pub proof: Proof,
    pub proof_passed_at: u64,
    pub tls: Option<TlsSession>,
    pub signature: Option<SignatureOutcome>,
    pub reply: Value,
}

pub fn ask(routes: &Routes, model: &str, api_key: &str, body: &[u8], pins: &Pins, kept: &mut Kept, proof_age: Duration) -> Result<Answered, Stop> {
    ask_with_options(routes, model, api_key, body, pins, kept, proof_age, false, false)
}

#[allow(clippy::too_many_arguments)]
pub fn ask_with_policy(routes: &Routes, model: &str, api_key: &str, body: &[u8], pins: &Pins, kept: &mut Kept, proof_age: Duration, require_pq: bool) -> Result<Answered, Stop> {
    ask_with_options(routes, model, api_key, body, pins, kept, proof_age, require_pq, false)
}

#[allow(clippy::too_many_arguments)]
pub fn ask_with_options(
    routes: &Routes, model: &str, api_key: &str, body: &[u8], pins: &Pins,
    kept: &mut Kept, proof_age: Duration, require_pq: bool, require_signature: bool,
) -> Result<Answered, Stop> {
    checked(body, model, api_key)?;
    let passed = check_with_policy(routes, model, pins, kept, proof_age, require_pq)?;
    let via_tor = Kept::route_uses_tor(routes);
    let pk = pins_key(pins);
    let (reply, tls_session, signature) = send_with_options(
        &passed.proof, &routes.service, &mozilla(), model, api_key, body, require_pq, require_signature,
    )
    .inspect_err(|stop| {
        if matches!(stop, Stop::Pin | Stop::Reply(_) | Stop::Connect(_)) {
            kept.proofs.remove(&(via_tor, model.to_owned(), pk));
        }
    })?;
    Ok(Answered { proof: passed.proof, proof_passed_at: passed.at, tls: Some(tls_session), signature: Some(signature), reply })
}

pub fn check(routes: &Routes, model: &str, pins: &Pins, kept: &mut Kept, proof_age: Duration) -> Result<Passed, Stop> {
    check_with_policy(routes, model, pins, kept, proof_age, false)
}

pub fn check_with_policy(
    routes: &Routes, model: &str, pins: &Pins, kept: &mut Kept, proof_age: Duration, require_pq: bool,
) -> Result<Passed, Stop> {
    if proof_age > HOUR {
        return Err(Stop::Request("the proof age is over an hour".into()));
    }
    let age = proof_age.as_secs();
    let via_tor = Kept::route_uses_tor(routes);
    if let Some(p) = kept.proof_for(via_tor, model, pins, age, seconds()?) {
        if !require_pq || p.tls.as_ref().is_some_and(TlsSession::is_hybrid_pqc) {
            return Ok(p);
        }
    }
    kept.proofs.remove(&(via_tor, model.to_owned(), pins_key(pins)));
    let passed = prove_with_policy(routes, model, pins, kept, require_pq)?;
    kept.keep(via_tor, model, pins, &passed, age);
    Ok(passed)
}

/// A failed fetch of a proof as a `Stop`: a refused post-quantum handshake is a
/// connection the caller's policy would not take, anything else a fetch.
pub(crate) fn fetch_stop(require_pq: bool) -> impl Fn(FetchError) -> Stop {
    move |err| {
        if require_pq && matches!(&err, FetchError::Connect(m) if m.contains("post-quantum")) {
            Stop::Connect(err)
        } else {
            Stop::Fetch(err)
        }
    }
}

fn prove_with_policy(routes: &Routes, model: &str, pins: &Pins, kept: &mut Kept, require_pq: bool) -> Result<Passed, Stop> {
    let fetched = fetch_report_with_policy(&routes.service, model, &mozilla(), require_pq).map_err(fetch_stop(require_pq))?;
    let now = seconds()?;
    let collateral = kept.collateral_for(&routes.intel, families(&fetched.report).map_err(Stop::Fetch)?, now)?;
    let intel = verify_intel(&fetched.report, &fetched.nonce, &fetched.spki_sha256, model, collateral, pins, now).map_err(Stop::Refused)?;
    let tokens = fetch_ita_tokens_with_policy(&routes.service, model, &fetched.nonce, &mozilla(), require_pq).map_err(fetch_stop(require_pq))?;
    let now = seconds()?;
    let keys = kept.keys_for(&routes.intel, &tokens, now)?;
    let gpu = verify_gpu(&tokens, &fetched.nonce, model, &intel, keys, pins, now).map_err(Stop::Refused)?;
    Ok(Passed { proof: Proof { intel, gpu }, at: now, tls: Some(fetched.tls) })
}

pub(crate) fn seconds() -> Result<u64, Stop> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Stop::Request("the clock reads before 1970".into()))?.as_secs())
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn send(proof: &Proof, route: &Route, roots: &RootCertStore, model: &str, api_key: &str, body: &[u8]) -> Result<(Value, TlsSession), Stop> {
    let (r, t, _) = send_with_options(proof, route, roots, model, api_key, body, false, false)?;
    Ok((r, t))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn send_with_policy(proof: &Proof, route: &Route, roots: &RootCertStore, model: &str, api_key: &str, body: &[u8], require_pq: bool) -> Result<(Value, TlsSession), Stop> {
    let (r, t, _) = send_with_options(proof, route, roots, model, api_key, body, require_pq, false)?;
    Ok((r, t))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_with_options(
    proof: &Proof, route: &Route, roots: &RootCertStore, model: &str, api_key: &str,
    body: &[u8], require_pq: bool, require_signature: bool,
) -> Result<(Value, TlsSession, SignatureOutcome), Stop> {
    let body = checked(body, model, api_key)?;
    let model_key = SealKey::from_ed25519(&proof.intel.model_key)
        .ok_or_else(|| Stop::Refused(Refusal::Malformed("the model's key is not one that can be encrypted to".into())))?;
    let reply_public = ReplyKey::fresh().ok_or_else(|| Stop::Request("no randomness for the reply key".into()))?.public();
    let inner_json = serde_json::to_vec(&body).expect("a JSON map serializes");
    let (encrypted_request, response_key) = model_key
        .seal_v4(&inner_json, reply_public, model, seconds()?)
        .ok_or_else(|| Stop::Request("could not seal the request envelope".into()))?;
    let body = serde_json::to_vec(&json!({ "model": model, "stream": false, "encrypted_request": encrypted_request }))
        .expect("a JSON map serializes");

    let (mut tls, spki_sha256, tls_session) = connect_with_policy(route, NEAR, roots, require_pq).map_err(Stop::Connect)?;
    if spki_sha256 != proof.intel.gateway_tls_key {
        return Err(Stop::Pin);
    }
    tls.sock.set_read_timeout(Some(REPLY_WAIT)).map_err(|e| Stop::Connect(e.into()))?;
    let auth = format!("Bearer {api_key}");
    let client_key = hex::encode(reply_public);
    let model_hex = hex::encode(proof.intel.model_key);
    let mut answer = request(
        &mut tls, "POST", NEAR, CHAT_PATH,
        &[
            ("Authorization", &auth), ("Content-Type", "application/json"), ("Accept", "application/json"),
            ("X-Signing-Algo", "ed25519"), ("X-Client-Pub-Key", &client_key), ("X-Model-Pub-Key", &model_hex),
            ("X-Encryption-Version", "4"), ("x-no-aliasing", "true"),
        ],
        Some(&body), REPLY_LIMIT,
    ).map_err(Stop::Send)?;
    if answer.status != 200 {
        answer.body = String::from_utf8_lossy(&answer.body).replace(api_key, "[the key]").into_bytes();
        return Err(Stop::Status { service: "NEAR", code: answer.status, detail: answer.detail() });
    }
    let envelope: EncryptedReply = serde_json::from_slice(&answer.body)
        .map_err(|_| Stop::Reply("it has no v4 response envelope".into()))?;
    let opened = response_key.open_v4(&envelope.encrypted_response)
        .ok_or_else(|| Stop::Reply("the v4 response envelope could not be authenticated".into()))?;
    let reply: Value = serde_json::from_slice(&opened)
        .map_err(|_| Stop::Reply("the authenticated response is not JSON".into()))?;
    check_reply(&reply).map_err(Stop::Reply)?;

    let chat_id = reply.get("id").and_then(Value::as_str).unwrap_or("");
    let signature = match fetch_and_verify_signature(proof, route, roots, model, chat_id, api_key, &body, &answer.body, require_pq) {
        Ok(verified) => SignatureOutcome::from(verified),
        Err(SignatureError::Invalid(why)) => return Err(Stop::Reply(format!("response signature failed verification: {why}"))),
        Err(SignatureError::Unavailable(why)) if require_signature => return Err(Stop::Reply(format!("required response signature unavailable: {why}"))),
        Err(SignatureError::Unavailable(why)) => SignatureOutcome::Unavailable {
            chat_id: (!chat_id.is_empty()).then(|| chat_id.to_owned()),
            detail: why,
        },
    };
    Ok((reply, tls_session, signature))
}

#[derive(Deserialize)]
struct EncryptedReply { encrypted_response: String }

fn checked(body: &[u8], model: &str, api_key: &str) -> Result<Map<String, Value>, Stop> {
    if api_key.is_empty() || !api_key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Stop::Request("the key is empty or holds characters a header cannot carry".into()));
    }
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(body) else {
        return Err(Stop::Request("it is not a JSON object".into()));
    };
    match body.get("model").and_then(Value::as_str) {
        Some(named) if named == model => {}
        Some(named) => return Err(Stop::Request(format!("it is for {named}, not {model}"))),
        None => return Err(Stop::Request("it names no model".into())),
    }
    match body.get("stream") {
        None | Some(Value::Bool(false)) => {}
        Some(Value::Bool(true)) => return Err(Stop::Request("streamed replies are not supported yet".into())),
        Some(_) => return Err(Stop::Request("`stream` is neither true nor false".into())),
    }
    check_request(&body).map_err(Stop::Request)?;
    Ok(body)
}

fn check_request(body: &Map<String, Value>) -> Result<(), String> {
    for (name, value) in body {
        match name.as_str() {
            "messages" => for m in objects(value, "messages")? { check_message(m)?; },
            "tools" => for t in objects(value, "tools")? { check_tool(t)?; },
            "tool_choice" if value.is_string() => {}
            "tool_choice" => {
                let c = value.as_object().ok_or("`tool_choice` is neither a word nor an object")?;
                check_fields(c, &["type", "function"])?;
                let f = object(c, "function")?;
                check_fields(f, &["name"])?;
                check_texts(f, &["name"])?;
            }
            other if CONTROLS.contains(&other) => {}
            other => return Err(unsupported(other)),
        }
    }
    Ok(())
}

fn check_message(msg: &Map<String, Value>) -> Result<(), String> {
    for (name, value) in msg {
        match name.as_str() {
            "role" | "tool_call_id" => {}
            "content" if value.is_array() => {}
            "content" | "name" | "reasoning_content" | "reasoning" | "refusal" => check_text(value, name)?,
            "tool_calls" if value.is_null() => {}
            "tool_calls" => for call in objects(value, "tool_calls")? {
                check_fields(call, &["id", "type", "function", "index"])?;
                let f = object(call, "function")?;
                check_fields(f, &["name", "arguments"])?;
                check_texts(f, &["name", "arguments"])?;
            },
            other => return Err(unsupported(other)),
        }
    }
    Ok(())
}

fn check_tool(tool: &Map<String, Value>) -> Result<(), String> {
    if tool.get("type").and_then(Value::as_str) != Some("function") {
        return Err("only function tools can be sent; other kinds have NEAR run a tool itself".into());
    }
    check_fields(tool, &["type", "function"])?;
    let f = object(tool, "function")?;
    check_fields(f, &["name", "description", "parameters", "strict"])?;
    check_texts(f, &["name", "description"])
}

fn check_fields(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for k in map.keys() {
        if !allowed.contains(&k.as_str()) { return Err(unsupported(k)); }
    }
    Ok(())
}

fn check_texts(map: &Map<String, Value>, fields: &[&str]) -> Result<(), String> {
    for name in fields {
        if let Some(v) = map.get(*name) { check_text(v, name)?; }
    }
    Ok(())
}

fn check_text(value: &Value, name: &str) -> Result<(), String> {
    if value.is_null() || value.is_string() { Ok(()) } else { Err(format!("`{name}` is not text")) }
}

fn unsupported(name: &str) -> String { format!("`{name}` is not supported on Cloak's NEAR route") }

fn check_reply(reply: &Value) -> Result<(), String> {
    let items = objects(reply.get("choices").ok_or("it has no choices")?, "choices")?;
    if items.is_empty() { return Err("it has empty choices".into()); }
    for choice in items {
        if choice.get("logprobs").is_some_and(|v| !v.is_null()) {
            return Err("it carries log probabilities, which were not asked for".into());
        }
        let msg = object(choice, "message")?;
        for name in ["audio", "function_call"] {
            if msg.get(name).is_some_and(|v| !v.is_null()) {
                return Err(format!("it carries `{name}`, which was not asked for"));
            }
        }
        check_texts(msg, &["content", "reasoning_content", "reasoning", "refusal"])?;
        if let Some(calls) = msg.get("tool_calls").filter(|v| !v.is_null()) {
            for call in objects(calls, "tool_calls")? {
                check_texts(object(call, "function")?, &["name", "arguments"])?;
            }
        }
    }
    Ok(())
}

fn objects<'a>(value: &'a Value, name: &str) -> Result<Vec<&'a Map<String, Value>>, String> {
    let bad = || format!("`{name}` is not a list of objects");
    value.as_array().ok_or_else(bad)?.iter().map(|i| i.as_object().ok_or_else(bad)).collect()
}

fn object<'a>(map: &'a Map<String, Value>, name: &str) -> Result<&'a Map<String, Value>, String> {
    map.get(name).and_then(Value::as_object).ok_or_else(|| format!("`{name}` is not an object"))
}

#[cfg(test)]
mod proof_age {
    use std::net::{SocketAddr, TcpListener};
    use std::thread;
    use std::time::Duration;

    use serde_json::json;

    use super::{ask, check_request, checked, seconds, Answered, Kept, Stop, DAY, HOUR};
    use crate::gate::{test_passed, MODEL};
    use crate::{Collateral, GatewayMeasurements, Pins, Proxy, QuoteCollateralV3, Route, Routes, SocksAddr};

    const OTHER: &str = "Qwen/Qwen3.8-27B";
    const TEN_MIN: Duration = Duration::from_secs(600);

    fn empty_pins() -> Pins { Pins { gateway: Vec::new(), model: Vec::new() } }

    fn attempt_with_pins(kept: &mut Kept, model: &str, pins: &Pins, proof_age: Duration) -> Result<Answered, Stop> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        thread::spawn(move || { for c in listener.incoming() { drop(c); } });
        let route = Route::Tor(Proxy { addr: SocksAddr::Tcp(addr), user: "proof", password: "age" });
        let body = json!({"model": model, "messages": [{"role": "user", "content": "ping"}]}).to_string();
        ask(&Routes { service: route, intel: route }, model, "sk-stand-in", body.as_bytes(), pins, kept, proof_age)
    }

    fn attempt(kept: &mut Kept, model: &str, proof_age: Duration) -> Result<Answered, Stop> {
        attempt_with_pins(kept, model, &empty_pins(), proof_age)
    }

    fn reuses(kept: &mut Kept, model: &str, proof_age: Duration) -> bool {
        match attempt(kept, model, proof_age) {
            Err(Stop::Connect(_)) => true,
            Err(Stop::Fetch(_)) => false,
            other => panic!("expected failed connection, got {other:?}"),
        }
    }

    #[test]
    fn a_proof_older_than_the_proof_age_is_not_used() {
        let now = seconds().unwrap();
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins, &test_passed(now - 590, 1, None), 600);
        assert!(reuses(&mut kept, MODEL, TEN_MIN));
        kept.keep(true, MODEL, &pins, &test_passed(now - 590, 1, None), 600);
        assert!(!reuses(&mut kept, MODEL, Duration::from_secs(589)));
        kept.keep(true, MODEL, &pins, &test_passed(now - 601, 1, None), 600);
        assert!(!reuses(&mut kept, MODEL, TEN_MIN));
        kept.keep(true, MODEL, &pins, &test_passed(now + 60, 1, None), 600);
        assert!(!reuses(&mut kept, MODEL, TEN_MIN));
        kept.keep(true, MODEL, &pins, &test_passed(1_000_000, 1, None), 600);
        assert!(kept.proof_for(true, MODEL, &pins, 600, 1_000_600).is_some());
        assert!(kept.proof_for(true, MODEL, &pins, 600, 1_000_601).is_none());
        assert!(kept.proof_for(true, MODEL, &pins, 600, 999_999).is_none());
    }

    #[test]
    fn a_direct_proof_is_never_reused_for_tor() {
        let now = seconds().unwrap();
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(false, MODEL, &pins, &test_passed(now, 1, None), 600);
        assert!(kept.proof_for(false, MODEL, &pins, 600, now).is_some());
        assert!(kept.proof_for(true, MODEL, &pins, 600, now).is_none());
        assert!(!reuses(&mut kept, MODEL, TEN_MIN));
    }

    #[test]
    fn a_new_check_that_fails_leaves_no_proof_kept() {
        let now = seconds().unwrap();
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins, &test_passed(now - 590, 1, None), 600);
        assert!(!reuses(&mut kept, MODEL, Duration::from_secs(60)));
        assert!(!reuses(&mut kept, MODEL, HOUR));
    }

    #[test]
    fn a_proof_kept_for_one_model_is_never_used_for_another() {
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins, &test_passed(seconds().unwrap(), 1, None), 3600);
        assert!(!reuses(&mut kept, OTHER, HOUR));
        assert!(reuses(&mut kept, MODEL, HOUR));
    }

    #[test]
    fn a_proof_age_of_zero_uses_and_keeps_nothing() {
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins, &test_passed(seconds().unwrap(), 1, None), 0);
        assert!(kept.proofs.is_empty());
        kept.keep(true, MODEL, &pins, &test_passed(seconds().unwrap(), 1, None), 600);
        assert!(!reuses(&mut kept, MODEL, Duration::ZERO));
        assert!(kept.proofs.is_empty());
    }

    #[test]
    fn a_proof_age_over_an_hour_is_refused_before_anything_is_fetched() {
        let pins = empty_pins();
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins, &test_passed(seconds().unwrap(), 1, None), 3600);
        assert!(matches!(attempt(&mut kept, MODEL, HOUR + Duration::from_secs(1)), Err(Stop::Request(_))));
        assert!(reuses(&mut kept, MODEL, HOUR));
    }

    #[test]
    fn changing_pins_misses_cache_and_connect_error_evicts_cached_proof() {
        let now = seconds().unwrap();
        let pins_a = empty_pins();
        let pins_b = Pins {
            gateway: vec![GatewayMeasurements {
                mrtd: vec![1], rtmr0: vec![2], rtmr1: vec![3], rtmr2: vec![4],
                app_id: vec![5], key_provider: vec![6], mr_kms: vec![7], os_image_hash: vec![8],
            }],
            model: Vec::new(),
        };
        let mut kept = Kept::new(DAY).unwrap();
        kept.keep(true, MODEL, &pins_a, &test_passed(now, 1, None), 3600);
        // Different pins must NOT hit cached proof (goes straight to fetch -> Stop::Fetch).
        assert!(matches!(attempt_with_pins(&mut kept, MODEL, &pins_b, HOUR), Err(Stop::Fetch(_))));
        // Matching pins hit once, fail with Stop::Connect, and evict the cached proof.
        assert!(matches!(attempt_with_pins(&mut kept, MODEL, &pins_a, HOUR), Err(Stop::Connect(_))));
        assert!(kept.proof_for(true, MODEL, &pins_a, 3600, now).is_none());
        assert!(matches!(attempt_with_pins(&mut kept, MODEL, &pins_a, HOUR), Err(Stop::Fetch(_))));
    }

    #[test]
    fn collateral_merge_preserves_other_families_until_cache_expires() {
        let dummy = |fmspc: &str, ca: &str| Collateral {
            fmspc: fmspc.into(),
            ca: ca.into(),
            intel: QuoteCollateralV3 {
                pck_certificate_chain: None,
                tcb_info_issuer_chain: String::new(),
                tcb_info: String::new(),
                tcb_info_signature: Vec::new(),
                qe_identity_issuer_chain: String::new(),
                qe_identity: String::new(),
                qe_identity_signature: Vec::new(),
                pck_crl_issuer_chain: String::new(),
                root_ca_crl: Vec::new(),
                pck_crl: Vec::new(),
            },
        };
        let mut kept = Kept::new(DAY).unwrap();
        kept.merge_collateral(vec![dummy("001122334455", "platform")], true, 100);
        kept.merge_collateral(vec![dummy("aabbccddeeff", "processor")], false, 150);
        assert_eq!(kept.collateral.len(), 2);
        assert_eq!(kept.collateral_at, 100);
        kept.merge_collateral(vec![dummy("ffeeddccbbaa", "platform")], true, 90_000);
        assert_eq!(kept.collateral.len(), 1);
        assert_eq!(kept.collateral[0].fmspc, "ffeeddccbbaa");
        assert_eq!(kept.collateral_at, 90_000);
    }

    #[test]
    fn nested_tool_and_choice_extra_fields_are_refused_fail_closed() {
        for bad in [
            json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "tools": [{"type": "function", "function": {"name": "read", "description": "read file", "extra_leak": "secret"}}]}),
            json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "tool_choice": {"type": "function", "function": {"name": "read"}, "smuggled": "secret"}}),
            json!({"model": MODEL, "messages": [{"role": "assistant", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read", "arguments": "{}", "leaked": "secret"}}]}]}),
            json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "return_token_ids": true}),
            json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "return_prompt_text": true}),
            json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}], "prompt_logprobs": 0}),
        ] {
            assert!(check_request(bad.as_object().unwrap()).is_err(), "must refuse {bad}");
        }
        let ok = json!({
            "model": MODEL, "messages": [{"role": "user", "content": "hello"}],
            "tools": [{"type": "function", "function": {"name": "read", "description": "desc", "parameters": {"type": "object"}, "strict": true}}],
            "tool_choice": {"type": "function", "function": {"name": "read"}}
        });
        assert_eq!(serde_json::Value::Object(checked(&serde_json::to_vec(&ok).unwrap(), MODEL, "key").unwrap()), ok);
    }
}
