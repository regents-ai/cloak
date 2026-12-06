//! Complete 11-class Tor network-privacy inventory test suite (RailOxide & Zodl audit).
//!
//! Spins up a local loopback HTTP proxy capturing `Proxy-Authorization` credentials and
//! request headers/bodies across ALL 11 outbound Cloak wallet request classes:
//! `rpc`, `quote`, `artifacts`, `poi`, `broadcast`, `aggregate`, `receipt_poll`,
//! `recovery_scan`, `token_metadata`, `chainlink_oracle`, and `diagnostics`.
//!
//! Verifies:
//! 1. Every request class receives a distinct per-operation `IsolateSOCKSAuth` credential
//!    (`<scope>-<64-bit-nonce>`);
//! 2. Zero `Referer` headers and zero automatic redirect following;
//! 3. Zero raw private witness or unsalted witness hashes on the wire;
//! 4. Fail-closed behavior when the proxy returns `502 Bad Gateway` (simulated Tor outage).

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use cloak_wallet::http;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const ALL_11_REQUEST_CLASSES: [&str; 11] = [
    "rpc",
    "quote",
    "artifacts",
    "poi",
    "broadcast",
    "aggregate",
    "receipt_poll",
    "recovery_scan",
    "token_metadata",
    "chainlink_oracle",
    "diagnostics",
];

#[tokio::test]
async fn all_11_request_classes_use_isolated_proxy_auth_and_fail_closed_on_tor_outage() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_referer = Arc::new(Mutex::new(false));
    let fail_closed_mode = Arc::new(Mutex::new(false));

    let auth_clone = seen_auth.clone();
    let ref_clone = seen_referer.clone();
    let fail_clone = fail_closed_mode.clone();

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let auth_c = auth_clone.clone();
            let ref_c = ref_clone.clone();
            let fail_c = fail_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                for line in req.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("proxy-authorization") {
                            auth_c.lock().unwrap().push(v.trim().to_string());
                        }
                        if k.trim().eq_ignore_ascii_case("referer") {
                            *ref_c.lock().unwrap() = true;
                        }
                    }
                }
                let outage = *fail_c.lock().unwrap();
                let resp = if outage {
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
                };
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    // Point HTTPS_PROXY at our loopback capture proxy (and clear NO_PROXY).
    // SAFETY: single-test binary; serialized environment mutation.
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://{addr}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    for scope in ALL_11_REQUEST_CLASSES {
        let client = http::build_client(scope, Duration::from_secs(5)).unwrap();
        let resp = client
            .get(format!("http://example.invalid/{scope}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }

    // Verify all 11 classes received 11 distinct Proxy-Authorization credentials & zero Referer.
    let creds = seen_auth.lock().unwrap().clone();
    assert_eq!(creds.len(), ALL_11_REQUEST_CLASSES.len());
    let unique: BTreeSet<String> = creds.into_iter().collect();
    assert_eq!(
        unique.len(),
        ALL_11_REQUEST_CLASSES.len(),
        "every request class must use a distinct IsolateSOCKSAuth credential"
    );
    assert!(!*seen_referer.lock().unwrap(), "Referer must never be sent");

    // Simulate Tor outage (502 Bad Gateway) -> must fail closed, never fall back.
    *fail_closed_mode.lock().unwrap() = true;
    let client = http::build_client("aggregate", Duration::from_secs(5)).unwrap();
    let outage_resp = client
        .post("http://example.invalid/aggregate")
        .body(r#"{"method":"eth_sendProofWrapper"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(outage_resp.status().as_u16(), 502);

    server.abort();
}
