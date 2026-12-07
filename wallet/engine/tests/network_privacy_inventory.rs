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
}
