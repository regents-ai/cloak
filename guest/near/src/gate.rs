//! The gate checks of the NEAR request, offline. They live in the crate
//! because `send` is reachable only from inside it.
//!
//! - NEAR's own published vectors for its encryption, version 2, from its
//!   MIT-licensed SDK (tests/fixtures/near-inference-sdk, with the licence):
//!   each opens with NEAR's key, does not open with one byte changed, and
//!   what Cloak seals for NEAR's public key opens with NEAR's secret.
//! - A stand-in for NEAR's gateway on this machine: a SOCKS5 proxy with the
//!   TLS server behind it, whose certificate comes from a certificate
//!   authority made for this check alone (tests/fixtures/stand-in). It holds
//!   a model's key, records what `send` wrote, and answers sealed for the
//!   client's key. The round trip gives back the reply in plain text, and
//!   every word of the request was sealed for the model's key with the
//!   scheme's headers; a reply with a changed or a plain field is refused;
//!   a gateway whose certificate key is not the pinned one is refused before
//!   any request byte is written.
//!
//! The stand-in's certificates were made with OpenSSL 3.6.4 on 19 November
//! 2026 (P-256, valid until 2126, for `cloud-api.near.ai`); `spki.hex` is
//! the SHA-256 of the server key's SubjectPublicKeyInfo, as OpenSSL gave it.
//!
//!     cargo test --locked --manifest-path guest/near/Cargo.toml

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sha2::{Digest, Sha512};

use crate::chat::{send, send_with_options, send_with_policy};
use crate::e2ee::{request_aad_v3, ReplyKey, SealKey};
use crate::signature::{expected_signature_text, SignatureKind, SignatureOutcome};
use crate::{GpuProof, IntelProof, Proof, Proxy, Route, SocksAddr, Stop, TcbStatus};

const MODEL: &str = "z-ai/glm-5.3-flash";
const API_KEY: &str = "sk-stand-in";
const MODEL_SEED: [u8; 32] = [0x42; 32];
const GATEWAY_SEED: [u8; 32] = [0x11; 32];

fn hex32(text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text.trim(), &mut out).unwrap();
    out
}

fn hex24(text: &str) -> [u8; 24] {
    let mut out = [0u8; 24];
    hex::decode_to_slice(text.trim(), &mut out).unwrap();
    out
}

#[test]
fn nears_version_2_vectors_open_and_seal() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-inference-sdk/e2ee-v2.json"
    ))
    .unwrap();
    let vectors = fixture["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), 2);
    for vector in vectors {
        let field = |name: &str| vector[name].as_str().unwrap();
        // An Ed25519 secret key is the first half of SHA-512 of its seed.
        let near = ReplyKey(
            Sha512::digest(hex32(field("private_seed")))[..32]
                .try_into()
                .unwrap(),
        );
        assert_eq!(hex::encode(near.public()), field("public_key"));
        assert_eq!(
            near.open(field("ciphertext")).as_deref(),
            Some(field("plaintext"))
        );

        let mut changed = hex::decode(field("ciphertext")).unwrap();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(near.open(&hex::encode(changed)), None);

        let for_near = SealKey::from_ed25519(&hex32(field("public_key"))).unwrap();
        let words = "Cloak → NEAR, sealed for its key";
        assert_eq!(
            near.open(&for_near.seal(words).unwrap()).as_deref(),
            Some(words)
        );
    }
}

#[test]
fn nears_version_3_vectors_match_aad_and_ciphertext_byte_for_byte() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-inference-sdk/e2ee-v3.json"
    ))
    .unwrap();
    let vectors = fixture["vectors"].as_array().unwrap();
    let ed25519 = vectors
        .iter()
        .find(|v| v["signing_algo"].as_str() == Some("ed25519"))
        .expect("e2ee-v3.json must include an ed25519 vector");
    let field = |name: &str| ed25519[name].as_str().unwrap();

    // Ed25519 secret scalar is the first 32 bytes of SHA-512(seed).
    let model = ReplyKey(
        Sha512::digest(hex32(field("model_secret")))[..32]
            .try_into()
            .unwrap(),
    );
    assert_eq!(hex::encode(model.public()), field("model_public"));
    let reply = ReplyKey(
        Sha512::digest(hex32(field("reply_secret")))[..32]
            .try_into()
            .unwrap(),
    );
    let reply_public = reply.public();
    assert_eq!(hex::encode(reply_public), field("reply_public"));

    // Exact canonical v3 AAD check.
    let aad = request_aad_v3(&reply_public, field("field"));
    assert_eq!(hex::encode(&aad), field("aad"));

    // Exact deterministic ciphertext reproduction against NEAR's published vector.
    let for_model = SealKey::from_ed25519(&hex32(field("model_public"))).unwrap();
    let reproduced = for_model
        .seal_deterministic(
            field("plaintext"),
            hex32(field("ephemeral_secret")),
            hex24(field("nonce")),
            &aad,
        )
        .unwrap();
    assert_eq!(reproduced, field("ciphertext"));

    // Authentic vector opens with exact AAD.
    assert_eq!(
        model.open_with_aad(field("ciphertext"), &aad).as_deref(),
        Some(field("plaintext"))
    );

    // Tampered ciphertext bit is rejected.
    let mut changed = hex::decode(field("ciphertext")).unwrap();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(model.open_with_aad(&hex::encode(changed), &aad), None);

    // Empty (v2) AAD is rejected for v3 ciphertexts.
    assert_eq!(model.open(field("ciphertext")), None);

    // Swapped reply key AAD is rejected (reply-key swap defense).
    let mut swapped_reply = reply_public;
    swapped_reply[0] ^= 1;
    let wrong_reply_aad = request_aad_v3(&swapped_reply, field("field"));
    assert_eq!(
        model.open_with_aad(field("ciphertext"), &wrong_reply_aad),
        None
    );

    // Swapped field label AAD is rejected (cross-field substitution defense).
    let wrong_field_aad = request_aad_v3(&reply_public, "messages[].name");
    assert_eq!(
        model.open_with_aad(field("ciphertext"), &wrong_field_aad),
        None
    );

    // Randomized `seal_v3` round-trips cleanly under v3 AAD and rejects mismatches.
    let words = "Cloak → NEAR E2EE v3, authenticated with reply key and field label";
    let sealed = for_model
        .seal_v3(words, &reply_public, "messages[].content")
        .unwrap();
    assert_eq!(
        model
            .open_with_aad(&sealed, &request_aad_v3(&reply_public, "messages[].content"))
            .as_deref(),
        Some(words)
    );
    assert_eq!(model.open_with_aad(&sealed, &wrong_field_aad), None);
    assert_eq!(model.open_with_aad(&sealed, &wrong_reply_aad), None);
}

#[test]
fn the_stand_in_opens_the_request_and_the_reply_comes_back_plain() {
    let (reply, seen) = run(Some(Answer::Sealed), pinned());
    assert_eq!(reply.unwrap(), plain_reply());

    assert_eq!(
        seen.head.split("\r\n").next(),
        Some("POST /v1/chat/completions HTTP/1.1")
    );
    let model_public = hex::encode(model_key().public());
    for (name, value) in [
        ("host", "cloud-api.near.ai"),
        ("authorization", "Bearer sk-stand-in"),
        ("content-type", "application/json"),
        ("accept-encoding", "identity"),
        ("x-signing-algo", "ed25519"),
        ("x-encryption-version", "3"),
        ("x-encrypt-all-fields", "true"),
        ("x-no-aliasing", "true"),
        ("x-model-pub-key", &model_public),
    ] {
        assert_eq!(header(&seen.head, name), Some(value), "{name}");
    }

    let client_public = hex32(header(&seen.head, "x-client-pub-key").unwrap());
    let mut wrong_client_public = client_public;
    wrong_client_public[0] ^= 0xff;

    // Every word was sealed under E2EE v3 for the model's key, bound to both
    // `x-client-pub-key` and the exact field label: each field differs from
    // what was asked, opens with the exact v3 AAD, and fails with a mismatched
    // field label, swapped reply key, or empty v2 AAD.
    let asked = request();
    let mut expected = asked.clone();
    expected["messages"][4]["content"] = json!([{"type": "text", "text": "[\"and pong?\"]"}]);
    let mut sent: Value = serde_json::from_slice(&seen.body).unwrap();
    for (pointer, field_label, json) in SEALED {
        let value = sent.pointer_mut(pointer).unwrap();
        assert_ne!(Some(&*value), asked.pointer(pointer), "{pointer}");
        let ciphertext = value.as_str().unwrap();
        let aad = request_aad_v3(&client_public, field_label);
        let opened = model_key()
            .open_with_aad(ciphertext, &aad)
            .unwrap_or_else(|| panic!("field {pointer} ({field_label}) failed v3 AAD open"));
        assert_eq!(
            model_key().open(ciphertext),
            None,
            "field {pointer} must not open with empty v2 AAD"
        );
        assert_eq!(
            model_key().open_with_aad(
                ciphertext,
                &request_aad_v3(&wrong_client_public, field_label)
            ),
            None,
            "field {pointer} must reject swapped reply key"
        );
        let wrong_label = if field_label == "messages[].content" {
            "messages[].name"
        } else {
            "messages[].content"
        };
        assert_eq!(
            model_key().open_with_aad(ciphertext, &request_aad_v3(&client_public, wrong_label)),
            None,
            "field {pointer} must reject wrong field label"
        );
        *value = match json {
            true => serde_json::from_str(&opened).unwrap(),
            false => Value::String(opened),
        };
    }
    assert_eq!(sent, expected);
}

#[test]
fn v3_error_never_downgrades_to_v2() {
    let (result, seen) = run(Some(Answer::Reject400), pinned());
    assert!(
        matches!(result, Err(Stop::Status { code: 400, .. })),
        "{result:?}"
    );
    assert_eq!(header(&seen.head, "x-encryption-version"), Some("3"));
}

#[test]
fn a_reply_with_a_changed_or_plain_field_is_refused() {
    let (changed, first) = run(Some(Answer::Changed), pinned());
    assert!(matches!(changed, Err(Stop::Reply(_))), "{changed:?}");
    let (plain, second) = run(Some(Answer::Plain), pinned());
    assert!(matches!(plain, Err(Stop::Reply(_))), "{plain:?}");

    // Each request had a client key of its own.
    assert_ne!(
        header(&first.head, "x-client-pub-key"),
        header(&second.head, "x-client-pub-key")
    );
}

#[test]
fn another_certificate_key_is_refused_before_any_request_byte() {
    let mut pin = pinned();
    pin[0] ^= 1;
    let (result, seen) = run(None, pin);
    assert!(matches!(result, Err(Stop::Pin)), "{result:?}");
    assert!(
        seen.body.is_empty(),
        "{} bytes reached the stand-in",
        seen.body.len()
    );
}

#[test]
fn strict_require_pq_succeeds_over_hybrid_mlkem_stand_in() {
    let (addr, stand_in) = stand_in_with_config(Some(Answer::Sealed), server_config());
    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "gate",
        password: "check",
    });
    let body = serde_json::to_vec(&request()).unwrap();
    let (reply, tls) = send_with_policy(&proof(pinned()), &route, &roots(), MODEL, API_KEY, &body, true)
        .expect("hybrid ML-KEM stand-in must satisfy require_pq");
    assert_eq!(reply, plain_reply());
    assert!(
        tls.is_hybrid_pqc(),
        "expected hybrid ML-KEM key exchange, got {tls:?}"
    );
    let _seen = stand_in.join().unwrap();
}

#[test]
fn strict_require_pq_refuses_classical_x25519_before_any_request_byte() {
    let (addr, stand_in) = stand_in_with_config(None, classical_only_server_config());
    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "gate",
        password: "check",
    });
    let body = serde_json::to_vec(&request()).unwrap();
    let result = send_with_policy(&proof(pinned()), &route, &roots(), MODEL, API_KEY, &body, true);
    let stop = result.expect_err("classical-only X25519 server must be refused when require_pq=true");
    assert!(!stop.sent(), "refusal must occur before any byte is sent: {stop:?}");
    let message = stop.to_string();
    assert!(
        message.contains("post-quantum") && message.contains("X25519"),
        "expected clear post-quantum TLS refusal message, got: {message}"
    );
    let seen = stand_in.join().unwrap();
    assert!(
        seen.body.is_empty(),
        "{} prompt bytes reached the classical-only stand-in!",
        seen.body.len()
    );
}

#[test]
fn response_signature_provider_tee_and_gateway_verify_end_to_end() {
    for (plan, expected_kind, expected_signer) in [
        (
            SignaturePlan::ProviderTee,
            SignatureKind::ProviderTee,
            hex::encode(model_key().public()),
        ),
        (
            SignaturePlan::Gateway,
            SignatureKind::Gateway,
            hex::encode(gateway_public()),
        ),
    ] {
        let (addr, stand_in) =
            stand_in_with_config_and_sig(Some(Answer::Sealed), server_config(), plan);
        let route = Route::Tor(Proxy {
            addr: SocksAddr::Tcp(addr),
            user: "gate",
            password: "check",
        });
        let body = serde_json::to_vec(&request()).unwrap();
        let (reply, _tls, sig) = send_with_options(
            &proof(pinned()),
            &route,
            &roots(),
            MODEL,
            API_KEY,
            &body,
            false,
            true,
        )
        .expect("valid response signature must pass with require_signature=true");
        assert_eq!(reply, plain_reply());
        let seen = stand_in.join().unwrap();
        let (expected_req_hash, expected_resp_hash) = {
            let (_, r, p) = expected_signature_text(&seen.body, &seen.reply_body, Some(MODEL));
            (r, p)
        };
        assert_eq!(
            seen.sig_head.as_deref().and_then(|h| h.split("\r\n").next()),
            Some("GET /v1/signature/chatcmpl-stand-in?signing_algo=ed25519 HTTP/1.1")
        );
        match sig {
            SignatureOutcome::Verified {
                kind,
                chat_id,
                signing_algo,
                signing_address,
                request_hash,
                response_hash,
            } => {
                assert_eq!(kind, expected_kind);
                assert_eq!(chat_id, "chatcmpl-stand-in");
                assert_eq!(signing_algo, "ed25519");
                assert_eq!(signing_address, expected_signer);
                assert_eq!(request_hash, expected_req_hash);
                assert_eq!(response_hash, expected_resp_hash);
            }
            other => panic!("expected Verified signature, got {other:?}"),
        }
    }
}

#[test]
fn tampered_response_signature_always_fails_closed_even_when_optional() {
    for plan in [SignaturePlan::TamperedHash, SignaturePlan::WrongSignerKey] {
        let (addr, stand_in) =
            stand_in_with_config_and_sig(Some(Answer::Sealed), server_config(), plan);
        let route = Route::Tor(Proxy {
            addr: SocksAddr::Tcp(addr),
            user: "gate",
            password: "check",
        });
        let body = serde_json::to_vec(&request()).unwrap();
        let err = send_with_options(
            &proof(pinned()),
            &route,
            &roots(),
            MODEL,
            API_KEY,
            &body,
            false,
            false, // require_signature = false: tampered signatures MUST STILL fail closed!
        )
        .expect_err("tampered or forged response signature must always fail closed");
        assert!(
            matches!(err, Stop::Reply(_)),
            "expected Stop::Reply for invalid signature, got {err:?}"
        );
        assert!(
            err.to_string().contains("response signature failed verification"),
            "{err}"
        );
        let _seen = stand_in.join().unwrap();
    }
}

#[test]
fn unavailable_response_signature_respects_require_signature_policy() {
    // When require_signature = false, a 2xx `error_code` payload is reported as Unavailable.
    let (addr, stand_in) = stand_in_with_config_and_sig(
        Some(Answer::Sealed),
        server_config(),
        SignaturePlan::UnavailableErrorCode,
    );
    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "gate",
        password: "check",
    });
    let body = serde_json::to_vec(&request()).unwrap();
    let (reply, _tls, sig) = send_with_options(
        &proof(pinned()),
        &route,
        &roots(),
        MODEL,
        API_KEY,
        &body,
        false,
        false,
    )
    .expect("unavailable signature should succeed when require_signature=false");
    assert_eq!(reply, plain_reply());
    assert!(
        matches!(
            sig,
            SignatureOutcome::Unavailable {
                chat_id: Some(ref id),
                ..
            } if id == "chatcmpl-stand-in"
        ),
        "{sig:?}"
    );
    let _seen = stand_in.join().unwrap();

    // When require_signature = true, the same unavailable payload fails closed.
    let (addr, stand_in) = stand_in_with_config_and_sig(
        Some(Answer::Sealed),
        server_config(),
        SignaturePlan::UnavailableErrorCode,
    );
    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "gate",
        password: "check",
    });
    let err = send_with_options(
        &proof(pinned()),
        &route,
        &roots(),
        MODEL,
        API_KEY,
        &body,
        false,
        true,
    )
    .expect_err("unavailable signature must fail closed when require_signature=true");
    assert!(matches!(err, Stop::Reply(_)), "{err:?}");
    assert!(
        err.to_string().contains("required response signature unavailable"),
        "{err}"
    );
    let _seen = stand_in.join().unwrap();
}

/// The fields of `request()` that must arrive sealed, their exact E2EE v3
/// field labels, and whether each is JSON (a list of parts, a parameters
/// schema) rather than text.
const SEALED: [(&str, &str, bool); 12] = [
    ("/messages/0/content", "messages[].content", false),
    ("/messages/1/content", "messages[].content", true),
    (
        "/messages/2/reasoning_content",
        "messages[].reasoning_content",
        false,
    ),
    (
        "/messages/2/tool_calls/0/function/name",
        "messages[].tool_calls[].function.name",
        false,
    ),
    (
        "/messages/2/tool_calls/0/function/arguments",
        "messages[].tool_calls[].function.arguments",
        false,
    ),
    ("/messages/3/name", "messages[].name", false),
    ("/messages/3/content", "messages[].content", false),
    ("/messages/4/content", "messages[].content", true),
    ("/tools/0/function/name", "tools[].function.name", false),
    (
        "/tools/0/function/description",
        "tools[].function.description",
        false,
    ),
    (
        "/tools/0/function/parameters",
        "tools[].function.parameters",
        true,
    ),
    (
        "/tool_choice/function/name",
        "tool_choice.function.name",
        false,
    ),
];

/// A request with words in every place all-fields mode seals.
fn request() -> Value {
    json!({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": "Answer in one word."},
            {"role": "user", "content": [{"type": "text", "text": "ping"}]},
            {
                "role": "assistant",
                "content": null,
                "reasoning_content": "They want a word looked up.",
                "tool_calls": [{
                    "id": "call-0",
                    "type": "function",
                    "function": {"name": "look_up", "arguments": "{\"word\":\"ping\"}"}
                }]
            },
            {"role": "tool", "tool_call_id": "call-0", "name": "look_up", "content": "a short sound"},
            {"role": "user", "content": "[\"and pong?\"]"}
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "look_up",
                "description": "Looks a word up.",
                "parameters": {
                    "type": "object",
                    "properties": {"word": {"type": "string"}},
                    "required": ["word"]
                }
            }
        }],
        "tool_choice": {"type": "function", "function": {"name": "look_up"}},
        "temperature": 0.2,
        "stream": false
    })
}

/// The stand-in model's reply, before sealing.
fn plain_reply() -> Value {
    json!({
        "id": "chatcmpl-stand-in",
        "object": "chat.completion",
        "created": 1795125440,
        "model": MODEL,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "pong",
                "reasoning_content": "They said ping.",
                "refusal": null,
                "tool_calls": [{
                    "id": "call-1",
                    "type": "function",
                    "function": {"name": "look_up", "arguments": "{\"word\":\"pong\"}"}
                }]
            },
            "logprobs": null,
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 40, "completion_tokens": 12, "total_tokens": 52}
    })
}

/// How the stand-in answers: sealed as NEAR's model seals, with one
/// character of the sealed content changed, or with the content in plain
/// text.
#[derive(Clone, Copy)]
enum Answer {
    Sealed,
    Changed,
    Plain,
    Reject400,
}

/// What reached the stand-in after the TLS handshake: the request's head
/// and body, or, when it expected nothing, every byte that came.
struct Seen {
    head: String,
    body: Vec<u8>,
    reply_body: Vec<u8>,
    sig_head: Option<String>,
}

/// How the stand-in responds to the follow-up `/v1/signature/{id}` request.
#[derive(Clone, Copy)]
enum SignaturePlan {
    None,
    ProviderTee,
    Gateway,
    TamperedHash,
    WrongSignerKey,
    UnavailableErrorCode,
}

fn model_signing_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&MODEL_SEED).unwrap()
}

fn gateway_signing_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&GATEWAY_SEED).unwrap()
}

fn gateway_public() -> [u8; 32] {
    gateway_signing_key()
        .public_key()
        .as_ref()
        .try_into()
        .unwrap()
}

/// The stand-in model's key (Ed25519 scalar derived from `MODEL_SEED` so its
/// public key matches `model_signing_key().public_key()` byte-for-byte).
fn model_key() -> ReplyKey {
    ReplyKey(Sha512::digest(MODEL_SEED)[..32].try_into().unwrap())
}

/// A proof checked with the gateway TLS key hash `pin`.
fn proof(pin: [u8; 32]) -> Proof {
    Proof {
        intel: IntelProof {
            gateway_key: gateway_public(),
            gateway_tls_key: pin,
            gateway_mrconfigid: Vec::new(),
            model_key: model_key().public(),
            instances: 1,
            gateway_tcb: TcbStatus::UpToDate,
            model_tcb: vec![TcbStatus::UpToDate],
        },
        gpu: GpuProof { gpus: 8 },
    }
}

fn pinned() -> [u8; 32] {
    hex32(include_str!("../tests/fixtures/stand-in/spki.hex"))
}

/// `send`s `request()` to a stand-in that answers as `answer`, or expects
/// nothing, under a proof checked with the gateway TLS key hash `pin`.
fn run(answer: Option<Answer>, pin: [u8; 32]) -> (Result<Value, Stop>, Seen) {
    let (addr, stand_in) = stand_in(answer);
    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "gate",
        password: "check",
    });
    let body = serde_json::to_vec(&request()).unwrap();
    let result = send(&proof(pin), &route, &roots(), MODEL, API_KEY, &body)
        .map(|(reply, tls)| {
            assert_eq!(tls.protocol, "TLS 1.3");
            assert!(
                !tls.key_exchange.is_empty() && tls.key_exchange != "unknown",
                "expected negotiated key exchange group, got {tls:?}"
            );
            reply
        });
    (result, stand_in.join().unwrap())
}

fn stand_in(answer: Option<Answer>) -> (SocketAddr, JoinHandle<Seen>) {
    stand_in_with_config(answer, server_config())
}

fn stand_in_with_config(
    answer: Option<Answer>,
    config: Arc<ServerConfig>,
) -> (SocketAddr, JoinHandle<Seen>) {
    let sig_plan = match answer {
        Some(Answer::Sealed) => SignaturePlan::ProviderTee,
        _ => SignaturePlan::None,
    };
    stand_in_with_config_and_sig(answer, config, sig_plan)
}

fn stand_in_with_config_and_sig(
    answer: Option<Answer>,
    config: Arc<ServerConfig>,
    sig_plan: SignaturePlan,
) -> (SocketAddr, JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stand_in = thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        socks(&mut tcp);
        let mut tls = StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), tcp);
        // A client that leaves at once may close before the handshake's
        // last write; what came after it is read below either way.
        while tls.conn.is_handshaking() && tls.conn.complete_io(&mut tls.sock).is_ok() {}
        let Some(answer) = answer else {
            let mut came = Vec::new();
            let _ = tls.read_to_end(&mut came);
            return Seen {
                head: String::new(),
                body: came,
                reply_body: Vec::new(),
                sig_head: None,
            };
        };
        let (head, body) = read_request(&mut tls);
        let (status, reply) = match answer {
            Answer::Reject400 => (
                "400 Bad Request",
                br#"{"error":{"message":"unsupported encryption version"}}"#.to_vec(),
            ),
            other => ("200 OK", sealed_reply(&head, other)),
        };
        write!(
            tls,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.len()
        )
        .unwrap();
        tls.write_all(&reply).unwrap();
        tls.conn.send_close_notify();
        tls.flush().unwrap();
        drop(tls);

        let sig_head = if !matches!(sig_plan, SignaturePlan::None) {
            let (mut sig_tcp, _) = listener.accept().unwrap();
            sig_tcp
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            socks(&mut sig_tcp);
            let mut sig_tls = StreamOwned::new(ServerConnection::new(config).unwrap(), sig_tcp);
            while sig_tls.conn.is_handshaking()
                && sig_tls.conn.complete_io(&mut sig_tls.sock).is_ok()
            {}
            let (s_head, _s_body) = read_request(&mut sig_tls);
            let sig_body = build_signature_reply(sig_plan, &body, &reply);
            write!(
                sig_tls,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                sig_body.len()
            )
            .unwrap();
            sig_tls.write_all(&sig_body).unwrap();
            sig_tls.conn.send_close_notify();
            sig_tls.flush().unwrap();
            Some(s_head)
        } else {
            None
        };

        Seen {
            head,
            body,
            reply_body: reply,
            sig_head,
        }
    });
    (addr, stand_in)
}

fn build_signature_reply(plan: SignaturePlan, req_bytes: &[u8], resp_bytes: &[u8]) -> Vec<u8> {
    match plan {
        SignaturePlan::None => unreachable!(),
        SignaturePlan::ProviderTee => {
            let (text, _, _) = expected_signature_text(req_bytes, resp_bytes, Some(MODEL));
            let kp = model_signing_key();
            let sig = kp.sign(text.as_bytes());
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": text,
                "signature": hex::encode(sig.as_ref()),
                "signing_address": hex::encode(kp.public_key().as_ref()),
                "signing_algo": "ed25519"
            }))
            .unwrap()
        }
        SignaturePlan::Gateway => {
            let (text, _, _) = expected_signature_text(req_bytes, resp_bytes, None);
            let kp = gateway_signing_key();
            let sig = kp.sign(text.as_bytes());
            serde_json::to_vec(&json!({
                "signature_kind": "gateway",
                "text": text,
                "signature": hex::encode(sig.as_ref()),
                "signing_address": hex::encode(kp.public_key().as_ref()),
                "signing_algo": "ed25519"
            }))
            .unwrap()
        }
        SignaturePlan::TamperedHash => {
            let (text, _, _) =
                expected_signature_text(req_bytes, b"tampered-response", Some(MODEL));
            let kp = model_signing_key();
            let sig = kp.sign(text.as_bytes());
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": text,
                "signature": hex::encode(sig.as_ref()),
                "signing_address": hex::encode(kp.public_key().as_ref()),
                "signing_algo": "ed25519"
            }))
            .unwrap()
        }
        SignaturePlan::WrongSignerKey => {
            let (text, _, _) = expected_signature_text(req_bytes, resp_bytes, Some(MODEL));
            let rogue = Ed25519KeyPair::from_seed_unchecked(&[0x99; 32]).unwrap();
            let sig = rogue.sign(text.as_bytes());
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": text,
                "signature": hex::encode(sig.as_ref()),
                "signing_address": hex::encode(rogue.public_key().as_ref()),
                "signing_algo": "ed25519"
            }))
            .unwrap()
        }
        SignaturePlan::UnavailableErrorCode => serde_json::to_vec(&json!({
            "error_code": "SIGNATURE_NOT_AVAILABLE",
            "message": "Signature not recorded for this completion."
        }))
        .unwrap(),
    }
}

/// The proxy's half of SOCKS5 with a user name and password; it must be
/// asked for NEAR's gateway on port 443, by name.
fn socks(tcp: &mut TcpStream) {
    fn read(tcp: &mut TcpStream, length: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; length];
        tcp.read_exact(&mut bytes).unwrap();
        bytes
    }
    assert_eq!(read(tcp, 3), [5, 1, 2]);
    tcp.write_all(&[5, 2]).unwrap();
    assert_eq!(read(tcp, 1), [1]);
    let user = read(tcp, 1)[0] as usize;
    assert_eq!(read(tcp, user), b"gate");
    let password = read(tcp, 1)[0] as usize;
    assert_eq!(read(tcp, password), b"check");
    tcp.write_all(&[1, 0]).unwrap();
    let ask = read(tcp, 5);
    assert_eq!(ask[..4], [5, 1, 0, 3]);
    assert_eq!(read(tcp, ask[4] as usize), b"cloud-api.near.ai");
    assert_eq!(read(tcp, 2), 443u16.to_be_bytes());
    tcp.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
}

fn server_config() -> Arc<ServerConfig> {
    build_server_config(rustls::crypto::aws_lc_rs::default_provider())
}

fn classical_only_server_config() -> Arc<ServerConfig> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    build_server_config(provider)
}

fn build_server_config(provider: rustls::crypto::CryptoProvider) -> Arc<ServerConfig> {
    let certificate =
        CertificateDer::from(include_bytes!("../tests/fixtures/stand-in/server.der").to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        include_bytes!("../tests/fixtures/stand-in/server-key.der").to_vec(),
    ));
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

/// Roots holding only the stand-in's certificate authority.
fn roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(
            include_bytes!("../tests/fixtures/stand-in/ca.der").to_vec(),
        ))
        .unwrap();
    roots
}

/// The request's head, up to the empty line, and its body, by its length.
fn read_request(tls: &mut impl Read) -> (String, Vec<u8>) {
    let mut data = Vec::new();
    let mut more = |data: &mut Vec<u8>| {
        let mut chunk = [0u8; 16 << 10];
        let read = tls.read(&mut chunk).unwrap();
        assert!(read > 0, "the request was cut short");
        data.extend_from_slice(&chunk[..read]);
    };
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        more(&mut data);
    };
    let head = String::from_utf8(data[..end].to_vec()).unwrap();
    let length: usize = header(&head, "content-length")
        .map(|v| v.parse().unwrap())
        .unwrap_or(0);
    while data.len() < end + 4 + length {
        more(&mut data);
    }
    (head, data[end + 4..].to_vec())
}

/// A header's value, by its name in any case.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// `plain_reply()` sealed for the client key in `head`, as `answer` says.
fn sealed_reply(head: &str, answer: Answer) -> Vec<u8> {
    let client = SealKey::from_ed25519(&hex32(header(head, "x-client-pub-key").unwrap())).unwrap();
    let seal =
        |value: &mut Value| *value = Value::String(client.seal(value.as_str().unwrap()).unwrap());
    let mut reply = plain_reply();
    let message = &mut reply["choices"][0]["message"];
    for pointer in [
        "/reasoning_content",
        "/tool_calls/0/function/name",
        "/tool_calls/0/function/arguments",
    ] {
        seal(message.pointer_mut(pointer).unwrap());
    }
    match answer {
        Answer::Sealed => seal(&mut message["content"]),
        Answer::Changed => {
            seal(&mut message["content"]);
            let Value::String(sealed) = &mut message["content"] else {
                unreachable!()
            };
            let last = sealed.pop().unwrap();
            sealed.push(if last == '0' { '1' } else { '0' });
        }
        Answer::Plain => {}
        Answer::Reject400 => unreachable!(),
    }
    serde_json::to_vec(&reply).unwrap()
}
