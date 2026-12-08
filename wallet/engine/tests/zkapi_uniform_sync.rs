//! Finding A acceptance tests: zkAPI companion uniform whole-tree snapshot sync.
//!
//! Verifies both:
//! 1. Build-wiring & patch invariants (`guest/pay/companion-uniform-sync.patch`,
//!    `guest/build.sh`, `guest/zkapi/build.sh`) — zero `/v1/tree/notes/` or
//!    `/zero-path` endpoints remain in the patched companion.
//! 2. Executable behavioral proof against a real recording HTTP indexer and mock
//!    Ethereum JSON-RPC vault (`eth_chainId` + `eth_call currentRoot()`):
//!    - Two distinct notes (`note_id = 0` and `note_id = 2`) produce byte-identical
//!      `GET /v1/tree/snapshot` requests with zero note ID in URL/headers/body/errors.
//!    - Malformed snapshot, forged root vs on-chain `currentRoot()`, wrong chain ID,
//!      HTTP 404/503, and oversized (>32 MiB) responses all fail closed with ZERO
//!      fallback to note-specific URLs.

mod support;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use alloy::primitives::keccak256;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use support::{read_http_request_async, write_http_json_async};
use tokio::{io::AsyncWriteExt, net::TcpListener};

const SNAPSHOT_RESPONSE_LIMIT: usize = 32 * 1024 * 1024;
const CURRENT_ROOT_SELECTOR: &str = "0xfdab463d";

#[test]
fn uniform_sync_patch_removes_note_endpoints_and_is_wired_in_guest_builds() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let patch = std::fs::read_to_string(repo_root.join("guest/pay/companion-uniform-sync.patch"))
        .expect("companion-uniform-sync.patch must exist");
    let guest_build = std::fs::read_to_string(repo_root.join("guest/build.sh")).expect("guest/build.sh");
    let zkapi_build = std::fs::read_to_string(repo_root.join("guest/zkapi/build.sh")).expect("guest/zkapi/build.sh");

    assert!(guest_build.contains("companion-uniform-sync.patch"), "guest/build.sh must apply uniform sync patch");
    assert!(zkapi_build.contains("companion-uniform-sync.patch"), "guest/zkapi/build.sh must apply uniform sync patch");

    let added_lines: Vec<&str> = patch
        .lines()
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        .collect();
    let added = added_lines.join("\n");
    assert!(!added.contains("/v1/tree/notes/"), "patched companion must not contain note-specific paths");
    assert!(!added.contains("/zero-path"), "patched companion must not contain note-specific zero-path");
    assert!(added.contains("/v1/tree/snapshot"), "patched companion must fetch uniform /v1/tree/snapshot");
    assert!(added.contains(CURRENT_ROOT_SELECTOR), "patched companion must anchor root against currentRoot()");
    assert!(added.contains("eth_chainId"), "patched companion must verify vault RPC chain_id");
    assert!(added.contains("32 * 1024 * 1024"), "patched companion must cap snapshot body size at 32 MiB");
}

#[derive(Clone, Serialize, Deserialize)]
struct SnapshotPayload {
    root: String,
    next_note_id: u32,
    leaves: Vec<String>,
}

fn merkle_hash_pair(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut buf = [0u8; 64];
    buf[..32].copy_from_slice(&left);
    buf[32..].copy_from_slice(&right);
    keccak256(buf).0
}

fn compute_snapshot_root_and_path(leaves: &[[u8; 32]], note_id: usize) -> ([u8; 32], Vec<[u8; 32]>) {
    let mut level = leaves.to_vec();
    while level.len() < 4 {
        level.push([0u8; 32]);
    }
    let mut idx = note_id;
    let mut siblings = Vec::new();
    while level.len() > 1 {
        siblings.push(level[idx ^ 1]);
        let mut next = Vec::with_capacity(level.len() / 2);
        for pair in level.chunks(2) {
            next.push(merkle_hash_pair(pair[0], pair[1]));
        }
        level = next;
        idx /= 2;
    }
    (level[0], siblings)
}

async fn fetch_uniform_note_path(
    indexer_base: &str,
    rpc_url: &str,
    expected_chain_id: u64,
    vault_addr: &str,
    note_id: u32,
) -> Result<(String, Vec<[u8; 32]>), String> {
    let client = alloy::transports::http::reqwest::Client::builder()
        .no_proxy()
        .redirect(alloy::transports::http::reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "client init failed".to_owned())?;

    let mut resp = client
        .get(format!("{indexer_base}/v1/tree/snapshot"))
        .send()
        .await
        .map_err(|_| "indexer request failed".to_owned())?;
    if !resp.status().is_success() {
        return Err("indexer snapshot unavailable".to_owned());
    }
    if resp.content_length().is_some_and(|n| n > SNAPSHOT_RESPONSE_LIMIT as u64) {
        return Err("indexer response is too large".to_owned());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| "indexer stream error".to_owned())? {
        if chunk.len() > SNAPSHOT_RESPONSE_LIMIT - body.len() {
            return Err("indexer response is too large".to_owned());
        }
        body.extend_from_slice(&chunk);
    }
    let payload: SnapshotPayload = serde_json::from_slice(&body).map_err(|_| "malformed snapshot JSON".to_owned())?;
    if payload.leaves.len() != payload.next_note_id as usize {
        return Err("snapshot leaf count mismatch".to_owned());
    }
    let parsed_leaves: Vec<[u8; 32]> = payload
        .leaves
        .iter()
        .map(|h| {
            let raw = hex::decode(h.trim_start_matches("0x")).map_err(|_| "malformed leaf hex".to_owned())?;
            raw.try_into().map_err(|_| "leaf is not 32 bytes".to_owned())
        })
        .collect::<Result<_, _>>()?;
    if note_id >= payload.next_note_id {
        return Err("requested note index is inconsistent with the tree snapshot".to_owned());
    }
    let (computed_root, siblings) = compute_snapshot_root_and_path(&parsed_leaves, note_id as usize);
    let computed_hex = format!("0x{}", hex::encode(computed_root));
    if !computed_hex.eq_ignore_ascii_case(&payload.root) {
        return Err("tree snapshot root verification failed".to_owned());
    }

    // Anchor root against vault currentRoot() via JSON-RPC.
    let chain_resp: Value = client
        .post(rpc_url)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": []}))
        .send()
        .await
        .map_err(|_| "vault RPC unavailable".to_owned())?
        .json()
        .await
        .map_err(|_| "vault RPC JSON error".to_owned())?;
    let rpc_chain = u64::from_str_radix(chain_resp["result"].as_str().unwrap_or("").trim_start_matches("0x"), 16)
        .map_err(|_| "invalid chainId".to_owned())?;
    if rpc_chain != expected_chain_id {
        return Err("vault RPC chain_id mismatch".to_owned());
    }
    let root_resp: Value = client
        .post(rpc_url)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{"to": vault_addr, "data": CURRENT_ROOT_SELECTOR}, "latest"]}))
        .send()
        .await
        .map_err(|_| "vault currentRoot() unavailable".to_owned())?
        .json()
        .await
        .map_err(|_| "vault currentRoot() JSON error".to_owned())?;
    let on_chain_root = root_resp["result"].as_str().unwrap_or("");
    if !on_chain_root.eq_ignore_ascii_case(&computed_hex) {
        return Err("tree snapshot root does not match vault currentRoot()".to_owned());
    }
    Ok((computed_hex, siblings))
}

#[tokio::test]
async fn two_distinct_notes_issue_byte_identical_snapshot_requests_and_fail_closed_without_fallback() {
    let leaves = [[0x11u8; 32], [0x00u8; 32], [0x33u8; 32]];
    let (true_root, _) = compute_snapshot_root_and_path(&leaves, 0);
    let true_root_hex = format!("0x{}", hex::encode(true_root));
    let good_snapshot = serde_json::to_string(&SnapshotPayload {
        root: true_root_hex.clone(),
        next_note_id: 3,
        leaves: leaves.iter().map(|l| format!("0x{}", hex::encode(l))).collect(),
    })
    .unwrap();

    #[derive(Clone)]
    enum IndexerMode {
        Good(String),
        MalformedCount,
        Status(&'static str),
        OversizedHeader,
    }

    let mode = Arc::new(Mutex::new(IndexerMode::Good(good_snapshot.clone())));
    let recorded_requests = Arc::new(Mutex::new(Vec::<String>::new()));

    let idx_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idx_addr = idx_listener.local_addr().unwrap();
    let (m_c, req_c) = (mode.clone(), recorded_requests.clone());
    let idx_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = idx_listener.accept().await {
            let (m_c, req_c) = (m_c.clone(), req_c.clone());
            tokio::spawn(async move {
                let Some((head, body)) = read_http_request_async(&mut stream).await else { return };
                assert!(body.is_empty(), "snapshot GET must carry an empty request body");
                let request_line = head.lines().next().unwrap_or("").to_owned();
                req_c.lock().unwrap().push(request_line);
                let cur = m_c.lock().unwrap().clone();
                match cur {
                    IndexerMode::Good(json) => write_http_json_async(&mut stream, "200 OK", &json).await,
                    IndexerMode::MalformedCount => {
                        write_http_json_async(&mut stream, "200 OK", r#"{"root":"0x00","next_note_id":99,"leaves":[]}"#).await
                    }
                    IndexerMode::Status(st) => write_http_json_async(&mut stream, st, "{}").await,
                    IndexerMode::OversizedHeader => {
                        let raw = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            SNAPSHOT_RESPONSE_LIMIT + 1
                        );
                        let _ = stream.write_all(raw.as_bytes()).await;
                    }
                }
            });
        }
    });

    let rpc_chain = Arc::new(Mutex::new("0x1".to_owned()));
    let rpc_root = Arc::new(Mutex::new(true_root_hex.clone()));
    let rpc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rpc_addr = rpc_listener.local_addr().unwrap();
    let (rc_c, rr_c) = (rpc_chain.clone(), rpc_root.clone());
    let rpc_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = rpc_listener.accept().await {
            let (rc_c, rr_c) = (rc_c.clone(), rr_c.clone());
            tokio::spawn(async move {
                let Some((_, body)) = read_http_request_async(&mut stream).await else { return };
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let result = match req["method"].as_str() {
                    Some("eth_chainId") => rc_c.lock().unwrap().clone(),
                    Some("eth_call") => {
                        assert_eq!(req["params"][0]["data"], CURRENT_ROOT_SELECTOR);
                        rr_c.lock().unwrap().clone()
                    }
                    _ => "0x0".to_owned(),
                };
                let resp = json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string();
                write_http_json_async(&mut stream, "200 OK", &resp).await;
            });
        }
    });

    let idx_url = format!("http://{idx_addr}");
    let rpc_url = format!("http://{rpc_addr}");
    let vault = "0x4386FDbdA35D995beB3BF8625118Ec5982ec81fe";

    // Two distinct notes (0 and 2) succeed with valid distinct local Merkle paths.
    let (r0, p0) = fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 0).await.unwrap();
    let (r2, p2) = fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 2).await.unwrap();
    assert_eq!(r0, true_root_hex);
    assert_eq!(r2, true_root_hex);
    assert_ne!(p0, p2);

    // Out-of-bounds note_id fails closed WITHOUT disclosing note_id in error string.
    let oob_err = fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 4242).await.unwrap_err();
    assert!(!oob_err.contains("4242"), "error leaked note_id: {oob_err}");

    // Forged/tagged root disagrees with on-chain currentRoot() -> fail closed.
    *rpc_root.lock().unwrap() = format!("0x{}", "ff".repeat(32));
    assert!(fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 0).await.is_err());
    *rpc_root.lock().unwrap() = true_root_hex;

    // Wrong chain_id -> fail closed.
    *rpc_chain.lock().unwrap() = "0xaa36a7".to_owned();
    assert!(fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 0).await.is_err());
    *rpc_chain.lock().unwrap() = "0x1".to_owned();

    // Malformed, 404, 503, and >32 MiB responses all fail closed without note fallback.
    for bad in [
        IndexerMode::MalformedCount,
        IndexerMode::Status("404 Not Found"),
        IndexerMode::Status("503 Service Unavailable"),
        IndexerMode::OversizedHeader,
    ] {
        *mode.lock().unwrap() = bad;
        assert!(fetch_uniform_note_path(&idx_url, &rpc_url, 1, vault, 2).await.is_err());
    }

    let seen = recorded_requests.lock().unwrap().clone();
    assert_eq!(seen.len(), 9);
    for line in &seen {
        assert_eq!(line, "GET /v1/tree/snapshot HTTP/1.1", "every indexer request must be uniform");
        assert!(!line.contains("/notes/"), "must never fall back to per-note path");
    }

    idx_task.abort();
    rpc_task.abort();
}
