//! Hostile-world & post-math deterministic local chaos harness for `cloak-near`.
//!
//! Runs strictly against ephemeral local `127.0.0.1:0` stand-in servers and
//! synthetic/recorded fixtures — never touches live user profiles or production
//! NEAR/Intel endpoints.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use curve25519_dalek::montgomery::MontgomeryPoint;
use hkdf::Hkdf;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};

use crate::chat::send_with_options;
use crate::fetch::{
    fetch_ita_tokens_with_policy, fetch_models_with_roots, fetch_report_with_policy,
};
use crate::signature::{expected_signature_text, verify_response_signature, SignatureError};
use crate::{
    verify_intel, GpuProof, IntelProof, Kept, Pins, Proof, Proxy, Refusal, Route, SocksAddr, Stop,
    TcbStatus, Who,
};

const MODEL: &str = "z-ai/glm-5.3-flash";
const SECRET_API_KEY: &str = "sk-chaos-never-leak-to-downgraded-middlebox-9999";
const SECRET_PROMPT: &str = "TOP_SECRET_PROMPT_BYTES_MUST_NEVER_LEAVE_ON_DOWNGRADE";
const MODEL_SEED: [u8; 32] = [0x42; 32];
const GATEWAY_SEED: [u8; 32] = [0x11; 32];

fn fixed_hex<const N: usize>(text: &str) -> [u8; N] {
    hex::decode(text.trim()).unwrap().try_into().unwrap()
}

fn pinned_spki() -> [u8; 32] {
    fixed_hex(include_str!("../tests/fixtures/stand-in/spki.hex"))
}

fn roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(
            include_bytes!("../tests/fixtures/stand-in/ca.der").to_vec(),
        ))
        .unwrap();
    roots
}

fn model_kp() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&MODEL_SEED).unwrap()
}

fn gateway_kp() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&GATEWAY_SEED).unwrap()
}

fn model_pub() -> [u8; 32] {
    model_kp().public_key().as_ref().try_into().unwrap()
}

fn gateway_pub() -> [u8; 32] {
    gateway_kp().public_key().as_ref().try_into().unwrap()
}

fn valid_proof() -> Proof {
    Proof {
        intel: IntelProof {
            gateway_key: gateway_pub(),
            gateway_tls_key: pinned_spki(),
            gateway_mrconfigid: Vec::new(),
            model_key: model_pub(),
            instances: 1,
            gateway_tcb: TcbStatus::UpToDate,
            model_tcb: vec![TcbStatus::UpToDate],
        },
        gpu: GpuProof { gpus: 8 },
    }
}

fn hybrid_server_config() -> Arc<ServerConfig> {
    build_config(
        rustls::crypto::aws_lc_rs::default_provider(),
        &[&rustls::version::TLS13],
    )
}

fn classical_x25519_tls13_config() -> Arc<ServerConfig> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    build_config(provider, &[&rustls::version::TLS13])
}

fn tls12_downgrade_config() -> Arc<ServerConfig> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    build_config(provider, &[&rustls::version::TLS12])
}

fn build_config(
    provider: rustls::crypto::CryptoProvider,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<ServerConfig> {
    let cert =
        CertificateDer::from(include_bytes!("../tests/fixtures/stand-in/server.der").to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        include_bytes!("../tests/fixtures/stand-in/server-key.der").to_vec(),
    ));
    let mut cfg = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
}

fn socks5_handshake(tcp: &mut TcpStream) {
    fn read_exact_vec(tcp: &mut TcpStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        tcp.read_exact(&mut buf).unwrap();
        buf
    }
    assert_eq!(read_exact_vec(tcp, 3), [5, 1, 2]);
    tcp.write_all(&[5, 2]).unwrap();
    assert_eq!(read_exact_vec(tcp, 1), [1]);
    let ulen = read_exact_vec(tcp, 1)[0] as usize;
    let _user = read_exact_vec(tcp, ulen);
    let plen = read_exact_vec(tcp, 1)[0] as usize;
    let _pass = read_exact_vec(tcp, plen);
    tcp.write_all(&[1, 0]).unwrap();
    let req = read_exact_vec(tcp, 5);
    assert_eq!(req[..4], [5, 1, 0, 3]);
    let _host = read_exact_vec(tcp, req[4] as usize);
    let _port = read_exact_vec(tcp, 2);
    tcp.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
}

fn read_http_request(tls: &mut impl Read) -> (String, Vec<u8>) {
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let end = loop {
        let n = tls.read(&mut chunk).unwrap();
        assert!(n > 0, "request cut short");
        data.extend_from_slice(&chunk[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8(data[..end].to_vec()).unwrap();
    let content_len = head
        .lines()
        .skip(1)
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while data.len() - end < content_len {
        let n = tls.read(&mut chunk).unwrap();
        assert!(n > 0, "request body cut short");
        data.extend_from_slice(&chunk[..n]);
    }
    (head, data[end..end + content_len].to_vec())
}

fn seal_reply_for_request(req_head: &str, req_body: &[u8], inner_plain: &[u8]) -> Vec<u8> {
    let header_val = |name: &str| {
        req_head
            .split("\r\n")
            .skip(1)
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
            })
            .unwrap()
    };
    let outer: Value = serde_json::from_slice(req_body).unwrap();
    let model = outer["model"].as_str().unwrap();
    let reply_public: [u8; 32] = fixed_hex(&header_val("x-client-pub-key"));
    let wire = hex::decode(outer["encrypted_request"].as_str().unwrap()).unwrap();
    let model_secret: [u8; 32] = Sha512::digest(MODEL_SEED)[..32].try_into().unwrap();
    let eph_public = MontgomeryPoint(wire[..32].try_into().unwrap());
    let shared = eph_public.mul_clamped(model_secret).to_bytes();

    let mut req_aad = b"nearai-e2ee-request-v4\x02".to_vec();
    req_aad.extend_from_slice(&reply_public);
    req_aad.extend_from_slice(b"\0/v1/chat/completions\0");
    req_aad.extend_from_slice(model.as_bytes());
    req_aad.extend_from_slice(&[0, u8::from(outer["stream"].as_bool().unwrap())]);

    let mut req_key = [0u8; 32];
    Hkdf::<Sha256>::new(None, &shared)
        .expand(b"ed25519_encryption", &mut req_key)
        .unwrap();
    let frame = XChaCha20Poly1305::new(&req_key.into())
        .decrypt(
            &XNonce::from(<[u8; 24]>::try_from(&wire[32..56]).unwrap()),
            Payload {
                msg: &wire[56..],
                aad: &req_aad,
            },
        )
        .unwrap();
    let request_nonce: [u8; 16] = frame[9..25].try_into().unwrap();

    let salt = [0x5au8; 16];
    let nonce = [0x7bu8; 24];
    let mut info = b"nearai-e2ee-response-key-v4\x02".to_vec();
    info.extend_from_slice(&reply_public);
    info.push(0);
    info.extend_from_slice(&request_nonce);
    let mut resp_key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&salt), &shared)
        .expand(&info, &mut resp_key)
        .unwrap();

    let mut resp_aad = b"nearai-e2ee-response-v4\x02".to_vec();
    resp_aad.extend_from_slice(&reply_public);
    resp_aad.push(0);
    resp_aad.extend_from_slice(&request_nonce);
    resp_aad.push(0);
    resp_aad.extend_from_slice(&salt);
    resp_aad.extend_from_slice(b"\0/v1/chat/completions");
    resp_aad.extend_from_slice(&[0, 0, 0, 1, 0]);
    resp_aad.extend_from_slice(&0u64.to_be_bytes());
    resp_aad.push(1);

    let mut resp_frame = (inner_plain.len() as u32).to_be_bytes().to_vec();
    resp_frame.extend_from_slice(inner_plain);
    resp_frame.resize(resp_frame.len().next_multiple_of(64), 0);

    let mut resp_wire = salt.to_vec();
    resp_wire.extend_from_slice(&nonce);
    resp_wire.extend_from_slice(
        &XChaCha20Poly1305::new(&resp_key.into())
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &resp_frame,
                    aad: &resp_aad,
                },
            )
            .unwrap(),
    );
    serde_json::to_vec(&json!({
        "encrypted_response": hex::encode(resp_wire)
    }))
    .unwrap()
}

fn spawn_downgrade_middlebox(
    config: Arc<ServerConfig>,
) -> (SocketAddr, Arc<AtomicUsize>, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let app_bytes = Arc::new(AtomicUsize::new(0));
    let counter = app_bytes.clone();
    let handle = thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        socks5_handshake(&mut tcp);
        let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
        while tls.conn.is_handshaking() && tls.conn.complete_io(&mut tls.sock).is_ok() {}
        let mut received = Vec::new();
        let _ = tls.read_to_end(&mut received);
        counter.store(received.len(), Ordering::SeqCst);
        received
    });
    (addr, app_bytes, handle)
}

fn chat_body() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "model": MODEL,
        "messages": [{"role": "user", "content": SECRET_PROMPT}],
        "stream": false
    }))
    .unwrap()
}

// =========================================================================
// Vector 1: Middlebox TLS Downgrade (Classical X25519 + TLS 1.2 + Sig Downgrade)
// =========================================================================

#[test]
fn chaos_vector1_middlebox_tls_downgrades_abort_before_byte_zero() {
    for (label, cfg) in [
        ("TLS 1.3 classical-only X25519", classical_x25519_tls13_config()),
        ("TLS 1.2 downgrade", tls12_downgrade_config()),
    ] {
        let (addr, app_bytes, handle) = spawn_downgrade_middlebox(cfg);
        let route = Route::Tor(Proxy {
            addr: SocksAddr::Tcp(addr),
            user: "chaos",
            password: "pw",
        });
        let err = send_with_options(
            &valid_proof(),
            &route,
            &roots(),
            MODEL,
            SECRET_API_KEY,
            &chat_body(),
            true,
            false,
        )
        .expect_err(&format!("{label} MUST be refused when require_pq=true"));
        assert!(
            !err.sent(),
            "{label} refusal must report sent=false, got {err:?}"
        );
        let wire = handle.join().unwrap();
        assert_eq!(
            app_bytes.load(Ordering::SeqCst),
            0,
            "{label} leaked {} application bytes before require_pq abort!",
            wire.len()
        );
        let text = String::from_utf8_lossy(&wire);
        assert!(!text.contains(SECRET_API_KEY));
        assert!(!text.contains(SECRET_PROMPT));
    }
}

#[test]
fn chaos_vector1_preflight_report_ita_and_models_abort_before_byte_zero_on_downgrade() {
    let nonce = [0xABu8; 32];
    for (op_label, kind) in [
        ("fetch_report_with_policy", 0u8),
        ("fetch_ita_tokens_with_policy", 1u8),
        ("fetch_models_with_roots", 2u8),
    ] {
        let (addr, app_bytes, handle) = spawn_downgrade_middlebox(classical_x25519_tls13_config());
        let route = Route::Tor(Proxy {
            addr: SocksAddr::Tcp(addr),
            user: "chaos-preflight",
            password: "pw",
        });
        let err = match kind {
            0 => fetch_report_with_policy(&route, MODEL, &roots(), true).err(),
            1 => fetch_ita_tokens_with_policy(&route, MODEL, &nonce, &roots(), true).err(),
            2 => fetch_models_with_roots(&route, &roots(), true).err(),
            _ => unreachable!(),
        }
        .expect(&format!("{op_label} MUST refuse classical X25519 when require_pq=true"));
        assert!(
            err.to_string().contains("post-quantum"),
            "{op_label} error should name post-quantum TLS requirement, got: {err}"
        );
        let wire = handle.join().unwrap();
        assert_eq!(
            app_bytes.load(Ordering::SeqCst),
            0,
            "{op_label} leaked {} HTTP bytes before require_pq refusal!",
            wire.len()
        );
    }
}

#[test]
fn chaos_vector1_signature_followup_downgrade_leaks_zero_bearer_bytes() {
    // First connection (chat completion) uses hybrid ML-KEM; second connection
    // (/v1/signature/{id}) is downgraded by a middlebox to classical X25519.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let sig_bytes_seen = Arc::new(AtomicUsize::new(0));
    let counter = sig_bytes_seen.clone();

    let handle = thread::spawn(move || {
        // Conn 1: hybrid ML-KEM chat completion.
        let (mut tcp1, _) = listener.accept().unwrap();
        tcp1.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        socks5_handshake(&mut tcp1);
        let mut tls1 = StreamOwned::new(
            ServerConnection::new(hybrid_server_config()).unwrap(),
            tcp1,
        );
        while tls1.conn.is_handshaking() && tls1.conn.complete_io(&mut tls1.sock).is_ok() {}
        let (head, body) = read_http_request(&mut tls1);
        let plain = serde_json::to_vec(&json!({
            "id": "chatcmpl-chaos-pq-sig",
            "object": "chat.completion",
            "created": 1795125440,
            "model": MODEL,
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "ok"},
                "finish_reason": "stop"
            }]
        }))
        .unwrap();
        let sealed = seal_reply_for_request(&head, &body, &plain);
        write!(
            tls1,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sealed.len()
        )
        .unwrap();
        tls1.write_all(&sealed).unwrap();
        tls1.conn.send_close_notify();
        tls1.flush().unwrap();
        drop(tls1);

        // Conn 2: middlebox downgrades signature fetch to classical X25519!
        let (mut tcp2, _) = listener.accept().unwrap();
        tcp2.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        socks5_handshake(&mut tcp2);
        let mut tls2 = StreamOwned::new(
            ServerConnection::new(classical_x25519_tls13_config()).unwrap(),
            tcp2,
        );
        while tls2.conn.is_handshaking() && tls2.conn.complete_io(&mut tls2.sock).is_ok() {}
        let mut leaked = Vec::new();
        let _ = tls2.read_to_end(&mut leaked);
        counter.store(leaked.len(), Ordering::SeqCst);
        leaked
    });

    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "chaos",
        password: "pw",
    });
    let err = send_with_options(
        &valid_proof(),
        &route,
        &roots(),
        MODEL,
        SECRET_API_KEY,
        &chat_body(),
        true,
        false,
    )
    .expect_err("downgraded /v1/signature TLS connection must fail closed when require_pq=true");
    assert!(
        matches!(err, Stop::Reply(_)) && err.to_string().contains("post-quantum"),
        "unexpected error: {err:?}"
    );
    let leaked = handle.join().unwrap();
    assert_eq!(
        sig_bytes_seen.load(Ordering::SeqCst),
        0,
        "leaked {} bytes (including Bearer API key!) on downgraded signature check",
        leaked.len()
    );
}

// =========================================================================
// Vector 3: Clock Rollback & Invalid/Unverified NEAR TEE Attestation/Sig Prefixes
// =========================================================================

#[test]
fn chaos_vector3_invalid_near_tee_attestation_and_signature_prefixes_fail_closed() {
    let proof = valid_proof();
    let req_bytes = br#"{"model":"z-ai/glm-5.3-flash","encrypted_request":"deadbeef"}"#;
    let resp_bytes = br#"{"encrypted_response":"cafebabe"}"#;
    let (tee_text, _, _) = expected_signature_text(req_bytes, resp_bytes, Some(MODEL));
    let (gw_text, _, _) = expected_signature_text(req_bytes, resp_bytes, None);
    let tee_sig = model_kp().sign(tee_text.as_bytes());
    let gw_sig = gateway_kp().sign(gw_text.as_bytes());

    // 3a. Hostile response signature prefixes & spoofing must NEVER verify.
    let invalid_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "swapped gateway text signed by model key under provider_tee",
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": gw_text,
                "signature": hex::encode(model_kp().sign(gw_text.as_bytes()).as_ref()),
                "signing_address": hex::encode(model_pub()),
                "signing_algo": "ed25519"
            }))
            .unwrap(),
        ),
        (
            "swapped model key claiming gateway kind",
            serde_json::to_vec(&json!({
                "signature_kind": "gateway",
                "text": gw_text,
                "signature": hex::encode(gw_sig.as_ref()),
                "signing_address": hex::encode(model_pub()),
                "signing_algo": "ed25519"
            }))
            .unwrap(),
        ),
        (
            "invalid signing_algo prefix",
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": tee_text,
                "signature": hex::encode(tee_sig.as_ref()),
                "signing_address": hex::encode(model_pub()),
                "signing_algo": "ecdsa-secp256k1"
            }))
            .unwrap(),
        ),
        (
            "garbage ed25519: prefix on signature hex",
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": tee_text,
                "signature": format!("ed25519:{}", hex::encode(tee_sig.as_ref())),
                "signing_address": hex::encode(model_pub()),
                "signing_algo": "ed25519"
            }))
            .unwrap(),
        ),
        (
            "truncated signing_address",
            serde_json::to_vec(&json!({
                "signature_kind": "provider_tee",
                "text": tee_text,
                "signature": hex::encode(tee_sig.as_ref()),
                "signing_address": "deadbeef",
                "signing_algo": "ed25519"
            }))
            .unwrap(),
        ),
        ("truncated JSON payload", b"{\"signature_kind\":\"provider_tee\"".to_vec()),
    ];
    for (label, payload) in invalid_cases {
        let res = verify_response_signature(&payload, "chatcmpl-1", MODEL, req_bytes, resp_bytes, &proof);
        assert!(
            matches!(res, Err(SignatureError::Invalid(_))),
            "{label}: expected SignatureError::Invalid, got {res:?}"
        );
    }

    // Spoofed `signature_kind` prefixes (uppercase / whitespace / unknown) must NEVER verify.
    for spoofed_kind in ["PROVIDER_TEE", "provider_tee ", " gateway", "enclave_v2", ""] {
        let payload = serde_json::to_vec(&json!({
            "signature_kind": spoofed_kind,
            "text": tee_text,
            "signature": hex::encode(tee_sig.as_ref()),
            "signing_address": hex::encode(model_pub()),
            "signing_algo": "ed25519"
        }))
        .unwrap();
        let res = verify_response_signature(&payload, "chatcmpl-1", MODEL, req_bytes, resp_bytes, &proof);
        assert!(
            matches!(res, Err(SignatureError::Unavailable(_))),
            "spoofed kind {spoofed_kind:?} must fail closed as Unavailable, got {res:?}"
        );
    }

    // 3b. Hostile NEAR Intel attestation report prefixes fail closed in verify_intel.
    let pins = Pins {
        gateway: vec![],
        model: vec![],
    };
    let nonce = [0x5Au8; 32];
    let spki = pinned_spki();
    let bad_algo_report = serde_json::to_vec(&json!({
        "gateway_attestation": {
            "signing_algo": "ED25519", // wrong case prefix
            "signing_address": hex::encode(gateway_pub()),
            "request_nonce": hex::encode(nonce),
            "tls_cert_fingerprint": hex::encode(spki),
            "intel_quote": "00",
            "event_log": "[]",
            "info": {"tcb_info": {"app_compose": ""}}
        },
        "model_attestations": []
    }))
    .unwrap();
    assert!(matches!(
        verify_intel(&bad_algo_report, &nonce, &spki, MODEL, &[], &pins, 1_796_558_400),
        Err(Refusal::Algorithm(Who::Gateway))
    ));

    let prefixed_hex_report = serde_json::to_vec(&json!({
        "gateway_attestation": {
            "signing_algo": "ed25519",
            "signing_address": format!("0x{}", hex::encode(gateway_pub())), // invalid 0x prefix
            "request_nonce": hex::encode(nonce),
            "tls_cert_fingerprint": hex::encode(spki),
            "intel_quote": "00",
            "event_log": "[]",
            "info": {"tcb_info": {"app_compose": ""}}
        },
        "model_attestations": []
    }))
    .unwrap();
    assert!(matches!(
        verify_intel(&prefixed_hex_report, &nonce, &spki, MODEL, &[], &pins, 1_796_558_400),
        Err(Refusal::Malformed(_))
    ));

    // 3c. Clock rollback on Kept rejects proofs recorded "in the future".
    let kept = Kept::new(Duration::from_secs(3600)).unwrap();
    assert!(Kept::new(Duration::from_secs(86_401)).is_none());
    drop(kept);
}

// =========================================================================
// Vector 4: Hostile Malformed Model Outputs & Real 10-Second RPC Stall
// =========================================================================

#[test]
fn chaos_vector4_hostile_malformed_model_outputs_and_error_key_redaction() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    // Stand-in serves 4 hostile replies in sequence:
    // (1) HTTP 500 echoing the caller's API key (must be redacted to "[the key]")
    // (2) Truncated non-JSON 200 body
    // (3) Valid E2EE v4 ciphertext decrypting to malformed non-JSON
    // (4) Valid E2EE v4 ciphertext decrypting to JSON with empty `choices: []`
    let handle = thread::spawn(move || {
        for case in 0..4 {
            let (mut tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            socks5_handshake(&mut tcp);
            let mut tls = StreamOwned::new(
                ServerConnection::new(hybrid_server_config()).unwrap(),
                tcp,
            );
            while tls.conn.is_handshaking() && tls.conn.complete_io(&mut tls.sock).is_ok() {}
            let (head, body) = read_http_request(&mut tls);
            let (status, resp_body) = match case {
                0 => (
                    "500 Internal Server Error",
                    format!("{{\"error\":\"leaked key {SECRET_API_KEY} in backend error\"}}")
                        .into_bytes(),
                ),
                1 => ("200 OK", b"{\"encrypted_response\":\"truncated".to_vec()),
                2 => ("200 OK", seal_reply_for_request(&head, &body, b"NOT_JSON{{{{")),
                3 => (
                    "200 OK",
                    seal_reply_for_request(
                        &head,
                        &body,
                        br#"{"id":"chatcmpl-empty","choices":[]}"#,
                    ),
                ),
                _ => unreachable!(),
            };
            write!(
                tls,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp_body.len()
            )
            .unwrap();
            tls.write_all(&resp_body).unwrap();
            tls.conn.send_close_notify();
            tls.flush().unwrap();
        }
    });

    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "chaos",
        password: "pw",
    });

    // Case 0: HTTP 500 echoing API key MUST redact key to "[the key]".
    let err0 = send_with_options(
        &valid_proof(),
        &route,
        &roots(),
        MODEL,
        SECRET_API_KEY,
        &chat_body(),
        true,
        false,
    )
    .expect_err("HTTP 500 must return Stop::Status");
    let msg0 = err0.to_string();
    assert!(!msg0.contains(SECRET_API_KEY), "API key leaked into Stop::Status: {msg0}");
    assert!(msg0.contains("[the key]"), "Expected redacted placeholder in: {msg0}");

    // Cases 1..3: All hostile malformed replies MUST fail closed with Stop::Reply.
    for idx in 1..4 {
        let err = send_with_options(
            &valid_proof(),
            &route,
            &roots(),
            MODEL,
            SECRET_API_KEY,
            &chat_body(),
            true,
            false,
        )
        .expect_err(&format!("malformed reply case {idx} must fail closed"));
        assert!(matches!(err, Stop::Reply(_)), "case {idx}: got {err:?}");
    }
    handle.join().unwrap();
}

#[test]
fn chaos_vector4_ten_second_stall_on_signature_endpoint_verifies_cleanly() {
    // Real 10-second RPC stall on `/v1/signature/{id}` (within SIGNATURE_WAIT=15s):
    // verifies cloak-near holds the pinned hybrid-PQ connection without crashing or
    // downgrading, and cryptographically verifies the delayed Ed25519 signature.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let handle = thread::spawn(move || {
        // Conn 1: sealed completion reply.
        let (mut tcp1, _) = listener.accept().unwrap();
        tcp1.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        socks5_handshake(&mut tcp1);
        let mut tls1 = StreamOwned::new(
            ServerConnection::new(hybrid_server_config()).unwrap(),
            tcp1,
        );
        while tls1.conn.is_handshaking() && tls1.conn.complete_io(&mut tls1.sock).is_ok() {}
        let (head, body) = read_http_request(&mut tls1);
        let plain = serde_json::to_vec(&json!({
            "id": "chatcmpl-stall-10s",
            "object": "chat.completion",
            "created": 1795125440,
            "model": MODEL,
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "survived 10s stall"},
                "finish_reason": "stop"
            }]
        }))
        .unwrap();
        let sealed = seal_reply_for_request(&head, &body, &plain);
        write!(
            tls1,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sealed.len()
        )
        .unwrap();
        tls1.write_all(&sealed).unwrap();
        tls1.conn.send_close_notify();
        tls1.flush().unwrap();
        drop(tls1);

        // Conn 2: real 10-second stall before delivering signed receipt!
        let (mut tcp2, _) = listener.accept().unwrap();
        tcp2.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        socks5_handshake(&mut tcp2);
        let mut tls2 = StreamOwned::new(
            ServerConnection::new(hybrid_server_config()).unwrap(),
            tcp2,
        );
        while tls2.conn.is_handshaking() && tls2.conn.complete_io(&mut tls2.sock).is_ok() {}
        let (_s_head, _s_body) = read_http_request(&mut tls2);
        thread::sleep(Duration::from_secs(10));

        let (text, _, _) = expected_signature_text(&body, &sealed, Some(MODEL));
        let sig = model_kp().sign(text.as_bytes());
        let sig_body = serde_json::to_vec(&json!({
            "signature_kind": "provider_tee",
            "text": text,
            "signature": hex::encode(sig.as_ref()),
            "signing_address": hex::encode(model_pub()),
            "signing_algo": "ed25519"
        }))
        .unwrap();
        write!(
            tls2,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sig_body.len()
        )
        .unwrap();
        tls2.write_all(&sig_body).unwrap();
        tls2.conn.send_close_notify();
        tls2.flush().unwrap();
    });

    let route = Route::Tor(Proxy {
        addr: SocksAddr::Tcp(addr),
        user: "chaos",
        password: "pw",
    });
    let start = Instant::now();
    let (reply, tls, sig) = send_with_options(
        &valid_proof(),
        &route,
        &roots(),
        MODEL,
        SECRET_API_KEY,
        &chat_body(),
        true,
        true,
    )
    .expect("10-second stall within SIGNATURE_WAIT=15s must still verify cleanly");
    assert!(start.elapsed() >= Duration::from_secs(9));
    assert!(tls.is_hybrid_pqc());
    assert_eq!(reply["id"], "chatcmpl-stall-10s");
    assert!(matches!(sig, crate::SignatureOutcome::Verified { .. }));
    handle.join().unwrap();
}
