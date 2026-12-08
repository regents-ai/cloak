//! Complete 11-class Tor network-privacy inventory test suite (RailOxide & Zodl audit).

mod support;

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use cloak_wallet::http;
use support::{EnvGuard, read_http_request_async, write_http_json_async};
use tokio::net::TcpListener;

const ALL_11_REQUEST_CLASSES: [&str; 11] = [
    "rpc", "quote", "artifacts", "poi", "broadcast", "aggregate",
    "receipt_poll", "recovery_scan", "token_metadata", "chainlink_oracle", "diagnostics",
];

#[tokio::test]
async fn all_11_request_classes_use_isolated_proxy_auth_and_fail_closed_on_tor_outage() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_referer = Arc::new(Mutex::new(false));
    let fail_closed = Arc::new(Mutex::new(false));

    let (auth_c, ref_c, fail_c) = (seen_auth.clone(), seen_referer.clone(), fail_closed.clone());
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (auth_c, ref_c, fail_c) = (auth_c.clone(), ref_c.clone(), fail_c.clone());
            tokio::spawn(async move {
                let Some((head, _)) = read_http_request_async(&mut stream).await else { return };
                for line in head.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("proxy-authorization") {
                            auth_c.lock().unwrap().push(v.trim().to_owned());
                        }
                        if k.trim().eq_ignore_ascii_case("referer") {
                            *ref_c.lock().unwrap() = true;
                        }
                    }
                }
                if *fail_c.lock().unwrap() {
                    write_http_json_async(&mut stream, "502 Bad Gateway", "{}").await;
                } else {
                    write_http_json_async(&mut stream, "200 OK", r#"{"ok":true}"#).await;
                }
            });
        }
    });

    let _env = EnvGuard::with_proxy(addr.port());

    for scope in ALL_11_REQUEST_CLASSES {
        let client = http::build_client(scope, Duration::from_secs(5)).unwrap();
        let resp = client.get(format!("http://example.invalid/{scope}")).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }

    let creds = seen_auth.lock().unwrap().clone();
    assert_eq!(creds.len(), ALL_11_REQUEST_CLASSES.len());
    assert_eq!(creds.into_iter().collect::<BTreeSet<_>>().len(), ALL_11_REQUEST_CLASSES.len());
    assert!(!*seen_referer.lock().unwrap(), "Referer must never be sent");

    *fail_closed.lock().unwrap() = true;
    let client = http::build_client("aggregate", Duration::from_secs(5)).unwrap();
    let outage_resp = client.post("http://example.invalid/aggregate").body(r#"{"method":"eth_sendProofWrapper"}"#).send().await.unwrap();
    assert_eq!(outage_resp.status().as_u16(), 502);
    server.abort();
    drop(_env);

    // Unusable proxy URL must fail closed before client creation (no silent direct fallback).
    assert!(!http::proxy_url_is_usable("socks5h://bücher.example:9050"));
    assert!(!http::proxy_url_is_usable("http://bad{host}:9050"));

    // Closed/refused Tor port must fail closed and NEVER reach a live direct target.
    let direct_target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = direct_target.local_addr().unwrap();
    let direct_hit = Arc::new(Mutex::new(false));
    let hit_c = direct_hit.clone();
    let target_task = tokio::spawn(async move {
        if direct_target.accept().await.is_ok() {
            *hit_c.lock().unwrap() = true;
        }
    });
    let dead_port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let _dead_env = EnvGuard::with_proxy(dead_port);
    let client = http::build_client("rpc", Duration::from_secs(2)).unwrap();
    assert!(client.get(format!("http://{target_addr}/should-not-bypass")).send().await.is_err());
    assert!(!*direct_hit.lock().unwrap(), "Tor outage must never fall back to direct connect");
    target_task.abort();
}
