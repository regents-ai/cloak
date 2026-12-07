//! Deterministic local chaos harness for `cloak-near` (strictly `127.0.0.1:0`).

use std::io::Read;
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::ServerConfig;
use serde_json::json;

use crate::chat::send_with_options;
use crate::fetch::{fetch_ita_tokens_with_policy, fetch_models_with_roots, fetch_report_with_policy};
use crate::gate::{
    accept_tls, classical_only_server_config, gateway_public, gateway_signing_key, model_public,
    model_signing_key, open_request, pinned, proof, read_request, roots, seal_v4_hex,
    server_config, sig_json, tls12_downgrade_config, write_http_json, Answer, MODEL,
};
use crate::signature::{expected_signature_text, verify_response_signature, SignatureError};
use crate::{verify_intel, Kept, Pins, Proxy, Refusal, Route, SocksAddr, Stop, Who};

const SECRET_API_KEY: &str = "sk-chaos-never-leak-to-downgraded-middlebox-9999";
const SECRET_PROMPT: &str = "TOP_SECRET_PROMPT_BYTES_MUST_NEVER_LEAVE_ON_DOWNGRADE";

fn chaos_route(addr: SocketAddr, user: &'static str) -> Route<'static> {
    Route::Tor(Proxy { addr: SocksAddr::Tcp(addr), user, password: "pw" })
}

fn chat_body() -> Vec<u8> {
    serde_json::to_vec(&json!({ "model": MODEL, "messages": [{"role": "user", "content": SECRET_PROMPT}], "stream": false })).unwrap()
}

fn seal_reply(head: &str, body: &[u8], inner: &[u8]) -> Vec<u8> {
    let (_, session) = open_request(head, body);
    serde_json::to_vec(&json!({ "encrypted_response": seal_v4_hex(&session, inner, Answer::Sealed) })).unwrap()
}

fn spawn_downgrade_middlebox(cfg: Arc<ServerConfig>) -> (SocketAddr, Arc<AtomicUsize>, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let app_bytes = Arc::new(AtomicUsize::new(0));
    let counter = app_bytes.clone();
    let h = thread::spawn(move || {
        let mut tls = accept_tls(&listener, cfg, 5, None);
        let mut received = Vec::new();
        let _ = tls.read_to_end(&mut received);
        counter.store(received.len(), Ordering::SeqCst);
        received
    });
    (addr, app_bytes, h)
}

#[test]
fn chaos_vector1_middlebox_tls_downgrades_abort_before_byte_zero() {
    for (label, cfg) in [("TLS 1.3 classical-only X25519", classical_only_server_config()), ("TLS 1.2 downgrade", tls12_downgrade_config())] {
        let (addr, app_bytes, h) = spawn_downgrade_middlebox(cfg);
        let err = send_with_options(&proof(pinned()), &chaos_route(addr, "chaos"), &roots(), MODEL, SECRET_API_KEY, &chat_body(), true, false)
            .expect_err(&format!("{label} MUST be refused"));
        assert!(!err.sent(), "{label}: {err:?}");
        let wire = h.join().unwrap();
        assert_eq!(app_bytes.load(Ordering::SeqCst), 0, "{label} leaked {} bytes", wire.len());
        let text = String::from_utf8_lossy(&wire);
        assert!(!text.contains(SECRET_API_KEY) && !text.contains(SECRET_PROMPT));
    }
}

#[test]
fn chaos_vector1_preflight_report_ita_and_models_abort_before_byte_zero_on_downgrade() {
    let nonce = [0xABu8; 32];
    for (label, kind) in [("fetch_report_with_policy", 0u8), ("fetch_ita_tokens_with_policy", 1u8), ("fetch_models_with_roots", 2u8)] {
        let (addr, app_bytes, h) = spawn_downgrade_middlebox(classical_only_server_config());
        let route = chaos_route(addr, "chaos-preflight");
        let err = match kind {
            0 => fetch_report_with_policy(&route, MODEL, &roots(), true).err(),
            1 => fetch_ita_tokens_with_policy(&route, MODEL, &nonce, &roots(), true).err(),
            _ => fetch_models_with_roots(&route, &roots(), true).err(),
        }.expect(&format!("{label} MUST refuse classical X25519"));
        assert!(err.to_string().contains("post-quantum"), "{label}: {err}");
        assert_eq!(app_bytes.load(Ordering::SeqCst), 0, "{label} leaked {} bytes", h.join().unwrap().len());
    }
}

#[test]
fn chaos_vector1_signature_followup_downgrade_leaks_zero_bearer_bytes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let sig_bytes = Arc::new(AtomicUsize::new(0));
    let counter = sig_bytes.clone();
    let h = thread::spawn(move || {
        let mut tls1 = accept_tls(&listener, server_config(), 10, None);
        let (head, body) = read_request(&mut tls1);
        let plain = serde_json::to_vec(&json!({
            "id": "chatcmpl-chaos-pq-sig", "object": "chat.completion", "created": 1795125440, "model": MODEL,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}]
        })).unwrap();
        write_http_json(&mut tls1, "200 OK", &seal_reply(&head, &body, &plain));
        drop(tls1);

        let mut tls2 = accept_tls(&listener, classical_only_server_config(), 5, None);
        let mut leaked = Vec::new();
        let _ = tls2.read_to_end(&mut leaked);
        counter.store(leaked.len(), Ordering::SeqCst);
        leaked
    });
    let err = send_with_options(&proof(pinned()), &chaos_route(addr, "chaos"), &roots(), MODEL, SECRET_API_KEY, &chat_body(), true, false)
        .expect_err("downgraded /v1/signature must fail closed");
    assert!(matches!(err, Stop::Reply(_)) && err.to_string().contains("post-quantum"), "{err:?}");
    assert_eq!(sig_bytes.load(Ordering::SeqCst), 0, "leaked {} bytes", h.join().unwrap().len());
}

#[test]
fn chaos_vector3_invalid_near_tee_attestation_and_signature_prefixes_fail_closed() {
    let p = proof(pinned());
    let (req, resp) = (br#"{"model":"z-ai/glm-5.3-flash","encrypted_request":"deadbeef"}"#, br#"{"encrypted_response":"cafebabe"}"#);
    let (tee_text, _, _) = expected_signature_text(req, resp, Some(MODEL));
    let (gw_text, _, _) = expected_signature_text(req, resp, None);
    let tee_sig = hex::encode(model_signing_key().sign(tee_text.as_bytes()).as_ref());
    let gw_sig = hex::encode(gateway_signing_key().sign(gw_text.as_bytes()).as_ref());
    let mp = hex::encode(model_public());

    let invalid_cases = [
        sig_json("provider_tee", &gw_text, &model_signing_key()),
        serde_json::to_vec(&json!({"signature_kind": "gateway", "text": gw_text, "signature": gw_sig, "signing_address": mp, "signing_algo": "ed25519"})).unwrap(),
        serde_json::to_vec(&json!({"signature_kind": "provider_tee", "text": tee_text, "signature": tee_sig, "signing_address": mp, "signing_algo": "ecdsa-secp256k1"})).unwrap(),
        serde_json::to_vec(&json!({"signature_kind": "provider_tee", "text": tee_text, "signature": format!("ed25519:{tee_sig}"), "signing_address": mp, "signing_algo": "ed25519"})).unwrap(),
        serde_json::to_vec(&json!({"signature_kind": "provider_tee", "text": tee_text, "signature": tee_sig, "signing_address": "deadbeef", "signing_algo": "ed25519"})).unwrap(),
        b"{\"signature_kind\":\"provider_tee\"".to_vec(),
    ];
    for payload in invalid_cases {
        assert!(matches!(verify_response_signature(&payload, "chatcmpl-1", MODEL, req, resp, &p), Err(SignatureError::Invalid(_))));
    }
    for kind in ["PROVIDER_TEE", "provider_tee ", " gateway", "enclave_v2", ""] {
        let payload = sig_json(kind, &tee_text, &model_signing_key());
        assert!(matches!(verify_response_signature(&payload, "chatcmpl-1", MODEL, req, resp, &p), Err(SignatureError::Unavailable(_))));
    }

    let (pins, nonce, spki) = (Pins { gateway: vec![], model: vec![] }, [0x5Au8; 32], pinned());
    let report = |algo: &str, addr: String| serde_json::to_vec(&json!({
        "gateway_attestation": {
            "signing_algo": algo, "signing_address": addr, "request_nonce": hex::encode(nonce),
            "tls_cert_fingerprint": hex::encode(spki), "intel_quote": "00", "event_log": "[]", "info": {"tcb_info": {"app_compose": ""}}
        },
        "model_attestations": []
    })).unwrap();
    assert!(matches!(verify_intel(&report("ED25519", hex::encode(gateway_public())), &nonce, &spki, MODEL, &[], &pins, 1_796_558_400), Err(Refusal::Algorithm(Who::Gateway))));
    assert!(matches!(verify_intel(&report("ed25519", format!("0x{}", hex::encode(gateway_public()))), &nonce, &spki, MODEL, &[], &pins, 1_796_558_400), Err(Refusal::Malformed(_))));
    assert!(Kept::new(Duration::from_secs(3600)).is_some() && Kept::new(Duration::from_secs(86_401)).is_none());
}

#[test]
fn chaos_vector4_hostile_malformed_model_outputs_and_error_key_redaction() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let h = thread::spawn(move || {
        for case in 0..4 {
            let mut tls = accept_tls(&listener, server_config(), 10, None);
            let (head, body) = read_request(&mut tls);
            let (status, resp) = match case {
                0 => ("500 Internal Server Error", format!("{{\"error\":\"leaked key {SECRET_API_KEY} in backend error\"}}").into_bytes()),
                1 => ("200 OK", b"{\"encrypted_response\":\"truncated".to_vec()),
                2 => ("200 OK", seal_reply(&head, &body, b"NOT_JSON{{{{")),
                _ => ("200 OK", seal_reply(&head, &body, br#"{"id":"chatcmpl-empty","choices":[]}"#)),
            };
            write_http_json(&mut tls, status, &resp);
        }
    });
    let route = chaos_route(addr, "chaos");
    let msg0 = send_with_options(&proof(pinned()), &route, &roots(), MODEL, SECRET_API_KEY, &chat_body(), true, false).unwrap_err().to_string();
    assert!(!msg0.contains(SECRET_API_KEY) && msg0.contains("[the key]"), "{msg0}");
    for idx in 1..4 {
        let err = send_with_options(&proof(pinned()), &route, &roots(), MODEL, SECRET_API_KEY, &chat_body(), true, false).unwrap_err();
        assert!(matches!(err, Stop::Reply(_)), "case {idx}: {err:?}");
    }
    h.join().unwrap();
}

#[test]
fn chaos_vector4_ten_second_stall_on_signature_endpoint_verifies_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let h = thread::spawn(move || {
        let mut tls1 = accept_tls(&listener, server_config(), 15, None);
        let (head, body) = read_request(&mut tls1);
        let plain = serde_json::to_vec(&json!({
            "id": "chatcmpl-stall-10s", "object": "chat.completion", "created": 1795125440, "model": MODEL,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "survived 10s stall"}, "finish_reason": "stop"}]
        })).unwrap();
        let sealed = seal_reply(&head, &body, &plain);
        write_http_json(&mut tls1, "200 OK", &sealed);
        drop(tls1);

        let mut tls2 = accept_tls(&listener, server_config(), 20, None);
        let _ = read_request(&mut tls2);
        thread::sleep(Duration::from_secs(10));
        let (text, _, _) = expected_signature_text(&body, &sealed, Some(MODEL));
        write_http_json(&mut tls2, "200 OK", &sig_json("provider_tee", &text, &model_signing_key()));
    });
    let start = Instant::now();
    let (reply, tls, sig) = send_with_options(&proof(pinned()), &chaos_route(addr, "chaos"), &roots(), MODEL, SECRET_API_KEY, &chat_body(), true, true).unwrap();
    assert!(start.elapsed() >= Duration::from_secs(9) && tls.is_hybrid_pqc());
    assert_eq!(reply["id"], "chatcmpl-stall-10s");
    assert!(matches!(sig, crate::SignatureOutcome::Verified { .. }));
    h.join().unwrap();
}
