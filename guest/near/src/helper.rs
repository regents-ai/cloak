//! JSON-lines protocol for the `cloak-near` helper binary: NEAR AI Cloud and
//! Phala's private inference gateway.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::error::Category;
use serde_json::Value;

use crate::{
    ask_with_options, check_with_policy, fetch_models, phala_ask, phala_check, phala_models, Kept, PhalaPins,
    PhalaProof, Pins, Proof, Proxy, Receipt, Route, Routes, SignatureOutcome, SocksAddr, Stop, TlsSession,
};

const PASSWORD: &str = "cloak";

#[derive(Deserialize)]
#[serde(tag = "request", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Models { route: RouteLine, #[serde(default)] require_pq: bool },
    Check { model: String, route: RouteLine, proof_age: u64, #[serde(default)] require_pq: bool },
    Ask {
        model: String, route: RouteLine, proof_age: u64, key: String, body: Value,
        #[serde(default)] require_pq: bool, #[serde(default)] require_signature: bool,
    },
    #[serde(rename = "phala_models")]
    PhalaModels { route: RouteLine, #[serde(default)] require_pq: bool },
    #[serde(rename = "phala_check")]
    PhalaCheck { route: RouteLine, proof_age: u64, #[serde(default)] require_pq: bool },
    #[serde(rename = "phala_ask")]
    PhalaAsk { route: RouteLine, proof_age: u64, key: String, body: Value, #[serde(default)] require_pq: bool },
}

#[derive(Deserialize)]
#[serde(tag = "via", rename_all = "lowercase", deny_unknown_fields)]
enum RouteLine {
    Direct {},
    Tor { socket: PathBuf, service_identity: String, intel_identity: String },
    #[serde(rename = "tor_tcp")]
    TorTcp { addr: SocketAddr, service_identity: String, intel_identity: String },
}

impl RouteLine {
    fn routes(&self) -> Routes<'_> {
        let tor = |addr, service_id, intel_id| Routes {
            service: Route::Tor(Proxy { addr, user: service_id, password: PASSWORD }),
            intel: Route::Tor(Proxy { addr, user: intel_id, password: PASSWORD }),
        };
        match self {
            RouteLine::Direct {} => Routes { service: Route::Direct, intel: Route::Direct },
            RouteLine::Tor { socket, service_identity, intel_identity } => tor(SocksAddr::Unix(socket), service_identity, intel_identity),
            RouteLine::TorTcp { addr, service_identity, intel_identity } => tor(SocksAddr::Tcp(*addr), service_identity, intel_identity),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "answer", rename_all = "lowercase")]
enum Answer {
    Models { sent: bool, models: Value },
    Passed { sent: bool, proof: ProofLine },
    Replied {
        sent: bool, proof: ProofLine, reply: Value,
        #[serde(skip_serializing_if = "Option::is_none")] signature: Option<SignatureOutcome>,
    },
    #[serde(rename = "passed")]
    PhalaPassed { sent: bool, proof: PhalaProofLine },
    #[serde(rename = "replied")]
    PhalaReplied { sent: bool, proof: PhalaProofLine, reply: Value, receipt: Receipt },
    Stopped {
        sent: bool, stop: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")] code: Option<u16>,
        text: String,
    },
}

#[derive(Serialize)]
struct ProofLine {
    passed_at: u64,
    model_servers: usize,
    gpus: usize,
    model_key: String,
    gateway_tls_key_sha256: String,
    #[serde(flatten)] tls: TlsLine,
}

#[derive(Serialize)]
struct PhalaProofLine {
    passed_at: u64,
    keyset_digest: String,
    not_after: u64,
    tls_key_sha256: String,
    app_id: String,
    compose_sha256: String,
    repo_url: String,
    repo_commit: String,
    #[serde(flatten)] tls: TlsLine,
}

#[derive(Serialize)]
struct TlsLine {
    #[serde(skip_serializing_if = "Option::is_none")] tls_protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] tls_cipher_suite: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] tls_key_exchange: Option<String>,
}

impl TlsLine {
    fn of(tls: Option<&TlsSession>) -> TlsLine {
        TlsLine {
            tls_protocol: tls.map(|t| t.protocol.clone()),
            tls_cipher_suite: tls.map(|t| t.cipher_suite.clone()),
            tls_key_exchange: tls.map(|t| t.key_exchange.clone()),
        }
    }
}

impl ProofLine {
    fn of(proof: &Proof, passed_at: u64, tls: Option<&TlsSession>) -> ProofLine {
        ProofLine {
            passed_at,
            model_servers: proof.intel.instances,
            gpus: proof.gpu.gpus,
            model_key: hex::encode(proof.intel.model_key),
            gateway_tls_key_sha256: hex::encode(proof.intel.gateway_tls_key),
            tls: TlsLine::of(tls),
        }
    }
}

impl PhalaProofLine {
    fn of(proof: &PhalaProof, passed_at: u64, tls: Option<&TlsSession>) -> PhalaProofLine {
        PhalaProofLine {
            passed_at,
            keyset_digest: format!("sha256:{}", hex::encode(proof.keyset_digest)),
            not_after: proof.not_after,
            tls_key_sha256: hex::encode(proof.tls_key),
            app_id: hex::encode(&proof.app_id),
            compose_sha256: hex::encode(proof.compose_sha256),
            repo_url: proof.repo_url.clone(),
            repo_commit: proof.repo_commit.clone(),
            tls: TlsLine::of(tls),
        }
    }
}

pub fn respond(line: &[u8], pins: &Pins, phala_pins: &PhalaPins, kept: &mut Kept) -> String {
    let answer = match serde_json::from_slice::<Request>(line) {
        Ok(req) => run(req, pins, phala_pins, kept),
        Err(e) => Answer::Stopped { sent: false, stop: "line", code: None, text: unreadable(&e) },
    };
    serde_json::to_string(&answer).expect("an answer serializes")
}

fn run(request: Request, pins: &Pins, phala_pins: &PhalaPins, kept: &mut Kept) -> Answer {
    match request {
        Request::Models { route, require_pq } => match fetch_models(&route.routes().service, require_pq) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(models) => Answer::Models { sent: false, models },
                Err(_) => Answer::Stopped { sent: false, stop: "fetch", code: None, text: "unexpected answer: NEAR model catalog is not JSON".into() },
            },
            Err(e) => stopped(&Stop::Fetch(e)),
        },
        Request::Check { model, route, proof_age, require_pq } => {
            match check_with_policy(&route.routes(), &model, pins, kept, Duration::from_secs(proof_age), require_pq) {
                Ok(p) => Answer::Passed { sent: false, proof: ProofLine::of(&p.proof, p.at, p.tls.as_ref()) },
                Err(s) => stopped(&s),
            }
        }
        Request::Ask { model, route, proof_age, key, body, require_pq, require_signature } => {
            match ask_with_options(
                &route.routes(), &model, &key, &serde_json::to_vec(&body).expect("JSON serializes"),
                pins, kept, Duration::from_secs(proof_age), require_pq, require_signature,
            ) {
                Ok(a) => Answer::Replied {
                    sent: true,
                    proof: ProofLine::of(&a.proof, a.proof_passed_at, a.tls.as_ref()),
                    reply: a.reply,
                    signature: a.signature,
                },
                Err(s) => stopped(&s),
            }
        }
        Request::PhalaModels { route, require_pq } => match phala_models(&route.routes().service, require_pq) {
            Ok(models) => Answer::Models { sent: false, models },
            Err(s) => stopped(&s),
        },
        Request::PhalaCheck { route, proof_age, require_pq } => {
            match phala_check(&route.routes(), phala_pins, kept, Duration::from_secs(proof_age), require_pq) {
                Ok(p) => Answer::PhalaPassed { sent: false, proof: PhalaProofLine::of(&p.proof, p.at, p.tls.as_ref()) },
                Err(s) => stopped(&s),
            }
        }
        Request::PhalaAsk { route, proof_age, key, body, require_pq } => {
            match phala_ask(&route.routes(), &key, &body, phala_pins, kept, Duration::from_secs(proof_age), require_pq) {
                Ok(a) => Answer::PhalaReplied {
                    sent: true,
                    proof: PhalaProofLine::of(&a.proof, a.proof_passed_at, a.tls.as_ref()),
                    reply: a.reply,
                    receipt: a.receipt,
                },
                Err(s) => stopped(&s),
            }
        }
    }
}

fn stopped(stop: &Stop) -> Answer {
    let (step, code) = match stop {
        Stop::Request(_) => ("request", None),
        Stop::Fetch(_) => ("fetch", None),
        Stop::Refused(_) => ("refused", None),
        Stop::Connect(_) => ("connect", None),
        Stop::Pin => ("pin", None),
        Stop::Send(_) => ("send", None),
        Stop::Status { code, .. } => ("status", Some(*code)),
        Stop::Reply(_) => ("reply", None),
        Stop::Receipt(_) => ("receipt", None),
    };
    Answer::Stopped { sent: stop.sent(), stop: step, code, text: stop.to_string() }
}

fn unreadable(error: &serde_json::Error) -> String {
    match error.classify() {
        Category::Data => "the line is not a known request".into(),
        Category::Syntax | Category::Eof | Category::Io => "the line is not JSON".into(),
    }
}

#[cfg(all(test, unix))]
mod checks {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::{json, Value};

    use super::respond;
    use crate::gate::{test_passed, MODEL};
    use crate::{Kept, PhalaPins, Pins, TlsSession};

    #[test]
    fn a_check_line_never_opens_the_chat_endpoint() {
        let made = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let folder = std::env::temp_dir().join(format!("cloak-near-check-{}-{}", std::process::id(), made.as_nanos()));
        std::fs::create_dir(&folder).unwrap();
        let socket = folder.join("socks");
        let listener = UnixListener::bind(&socket).unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let counted = connections.clone();
        thread::spawn(move || { for c in listener.incoming() { counted.fetch_add(1, Ordering::SeqCst); drop(c); } });

        let route = json!({"via": "tor", "socket": socket, "service_identity": "service", "intel_identity": "intel"});
        let pins = Pins { gateway: Vec::new(), model: Vec::new() };
        let phala_pins = PhalaPins { repo_url: String::new(), kms_roots: Vec::new(), gateway: Vec::new() };
        let now = made.as_secs();
        let mut kept = Kept::new(Duration::from_secs(3600)).unwrap();
        let tls = Some(TlsSession {
            protocol: "TLS 1.3".into(), cipher_suite: "TLS13_AES_256_GCM_SHA384".into(), key_exchange: "X25519MLKEM768".into(),
        });
        kept.keep(true, MODEL, &pins, &test_passed(now - 5, 3, tls), 600);

        let check = json!({"request": "check", "model": MODEL, "route": route, "proof_age": 600});
        let ans: Value = serde_json::from_str(&respond(check.to_string().as_bytes(), &pins, &phala_pins, &mut kept)).unwrap();
        assert_eq!((&ans["answer"], &ans["sent"], &ans["proof"]["passed_at"], &ans["proof"]["model_servers"], &ans["proof"]["gpus"], &ans["proof"]["tls_protocol"], &ans["proof"]["tls_key_exchange"]),
            (&json!("passed"), &json!(false), &json!(now - 5), &json!(3), &json!(8), &json!("TLS 1.3"), &json!("X25519MLKEM768")));
        assert_eq!(connections.load(Ordering::SeqCst), 0);

        let ask = json!({"request": "ask", "model": MODEL, "route": route, "proof_age": 600, "key": "sk-example", "body": {"model": MODEL, "messages": [{"role": "user", "content": "ping"}]}});
        let ans: Value = serde_json::from_str(&respond(ask.to_string().as_bytes(), &pins, &phala_pins, &mut kept)).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((&ans["answer"], &ans["stop"], &ans["sent"]), (&json!("stopped"), &json!("connect"), &json!(false)));
        assert!(connections.load(Ordering::SeqCst) > 0);
    }
}
