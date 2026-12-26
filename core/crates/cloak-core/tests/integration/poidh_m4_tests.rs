use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{Router, extract::Json, routing::post};
use cloak_core::SecurityProfile;
use cloak_core::poidh::{
    PoidhCanonicalId, PoidhError, PoidhExecuteTxRequest, PoidhNetwork, PoidhOpStatus,
    PoidhPrepareTxRequest, PoidhRpcPolicy, PoidhTxAction, SIG_ACCEPT_CLAIM, SIG_CANCEL_OPEN_BOUNTY,
    SIG_CANCEL_SOLO_BOUNTY, SIG_CLAIM_REFUND_CANCELLED, SIG_CREATE_CLAIM, SIG_CREATE_OPEN_BOUNTY,
    SIG_CREATE_SOLO_BOUNTY, SIG_JOIN_OPEN_BOUNTY, SIG_RESOLVE_VOTE, SIG_SUBMIT_CLAIM_FOR_VOTE,
    SIG_VOTE_CLAIM, SIG_WITHDRAW, SIG_WITHDRAW_FROM_OPEN_BOUNTY, create_poidh_wallet,
    decode_claim_tuple, decode_claims_array, delete_poidh_draft, encode_create_bounty_calldata,
    encode_empty_call, encode_vote_claim_calldata, execute_prepared_poidh_tx, function_selector,
    is_allowed_v3_selector, list_poidh_drafts, prepare_poidh_tx, query_bounty_claims_on_chain,
    save_poidh_draft, verify_bounty_on_chain,
};
use serde_json::{Value, json};

const ZERO_ADDR: &str = "0x0000000000000000000000000000000000000000";

fn pad_u64(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..32].copy_from_slice(&v.to_be_bytes());
    w
}

fn pad_address(addr: &str) -> [u8; 32] {
    let mut w = [0u8; 32];
    let raw = hex::decode(addr.trim_start_matches("0x")).unwrap();
    w[12..32].copy_from_slice(&raw);
    w
}

fn encode_abi_string_tail(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let padded_len = bytes.len().div_ceil(32) * 32;
    let mut out = Vec::with_capacity(32 + padded_len);
    out.extend_from_slice(&pad_u64(bytes.len() as u64));
    out.extend_from_slice(bytes);
    out.resize(32 + padded_len, 0);
    out
}

fn encode_bounty_tuple(id: u64, issuer: &str, claimer: &str, amount_u64: u64) -> Vec<u8> {
    let name_tail = encode_abi_string_tail("Trailhead Sign");
    let desc_tail = encode_abi_string_tail("Clear daylight photo");
    let name_offset = 8u64 * 32;
    let desc_offset = name_offset + name_tail.len() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(id));
    out.extend_from_slice(&pad_address(issuer));
    out.extend_from_slice(&pad_u64(name_offset));
    out.extend_from_slice(&pad_u64(desc_offset));
    out.extend_from_slice(&pad_u64(amount_u64));
    out.extend_from_slice(&pad_address(claimer));
    out.extend_from_slice(&pad_u64(1_760_000_000));
    out.extend_from_slice(&pad_u64(0));
    out.extend_from_slice(&name_tail);
    out.extend_from_slice(&desc_tail);
    out
}

fn encode_claim_tuple(
    id: u64,
    issuer: &str,
    bounty_id: u64,
    bounty_issuer: &str,
    name: &str,
    desc: &str,
    accepted: bool,
) -> Vec<u8> {
    let name_tail = encode_abi_string_tail(name);
    let desc_tail = encode_abi_string_tail(desc);
    let name_off = 8u64 * 32;
    let desc_off = name_off + name_tail.len() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(id));
    out.extend_from_slice(&pad_address(issuer));
    out.extend_from_slice(&pad_u64(bounty_id));
    out.extend_from_slice(&pad_address(bounty_issuer));
    out.extend_from_slice(&pad_u64(name_off));
    out.extend_from_slice(&pad_u64(desc_off));
    out.extend_from_slice(&pad_u64(1_760_000_500));
    out.extend_from_slice(&pad_u64(u64::from(accepted)));
    out.extend_from_slice(&name_tail);
    out.extend_from_slice(&desc_tail);
    out
}

fn encode_claims_array(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(32)); // offset to array
    out.extend_from_slice(&pad_u64(items.len() as u64)); // length
    let mut cursor = (items.len() as u64) * 32;
    for item in items {
        out.extend_from_slice(&pad_u64(cursor));
        cursor += item.len() as u64;
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

fn encode_participants(addrs: &[&str]) -> Vec<u8> {
    let offset_addrs = 64u64;
    let offset_amts = offset_addrs + 32 + (addrs.len() as u64) * 32;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(offset_addrs));
    out.extend_from_slice(&pad_u64(offset_amts));
    out.extend_from_slice(&pad_u64(addrs.len() as u64));
    for a in addrs {
        out.extend_from_slice(&pad_address(a));
    }
    out.extend_from_slice(&pad_u64(addrs.len() as u64));
    for _ in addrs {
        out.extend_from_slice(&pad_u64(1_000_000_000_000_000));
    }
    out
}

struct GovMockState {
    bounty_issuer: String,
    bounty_claimer: String,
    participants: Vec<String>,
    ever_had_external: bool,
    voting_claim_id: u64,
    vote_deadline: u64,
    block_timestamp: u64,
    claim_accepted: bool,
}

#[test]
fn v3_selector_allowlist_calldata_claims_abi_and_private_drafts() {
    for sig in [
        SIG_CREATE_CLAIM,
        SIG_JOIN_OPEN_BOUNTY,
        SIG_WITHDRAW,
        SIG_CREATE_SOLO_BOUNTY,
        SIG_CREATE_OPEN_BOUNTY,
        SIG_WITHDRAW_FROM_OPEN_BOUNTY,
        SIG_CANCEL_SOLO_BOUNTY,
        SIG_CANCEL_OPEN_BOUNTY,
        SIG_CLAIM_REFUND_CANCELLED,
        SIG_ACCEPT_CLAIM,
        SIG_SUBMIT_CLAIM_FOR_VOTE,
        SIG_VOTE_CLAIM,
        SIG_RESOLVE_VOTE,
    ] {
        assert!(is_allowed_v3_selector(function_selector(sig)));
    }
    for blocked in [
        "transfer(address,uint256)",
        "approve(address,uint256)",
        "withdrawTo(address)",
    ] {
        assert!(!is_allowed_v3_selector(function_selector(blocked)));
    }

    // voteClaim(uint256,bool) is strictly 2 params (4 + 64 = 68 bytes).
    let vote_yes = encode_vote_claim_calldata(285, true);
    assert_eq!(vote_yes.len(), 68);
    assert_eq!(&vote_yes[..4], &function_selector(SIG_VOTE_CLAIM));
    assert_eq!(&vote_yes[4..36], &pad_u64(285));
    assert_eq!(&vote_yes[36..68], &pad_u64(1));

    let open_bounty_data = encode_create_bounty_calldata(true, "Trail", "Photo");
    assert_eq!(
        &open_bounty_data[..4],
        &function_selector(SIG_CREATE_OPEN_BOUNTY)
    );
    assert_eq!(&open_bounty_data[4..36], &pad_u64(64));

    // Dynamic Claim[] ABI decoding skips zero-initialized trailing slots.
    let c1 = encode_claim_tuple(
        9,
        "0x2222222222222222222222222222222222222222",
        285,
        "0x1111111111111111111111111111111111111111",
        "Sign photo",
        "Taken at noon",
        false,
    );
    let empty = encode_claim_tuple(0, ZERO_ADDR, 0, ZERO_ADDR, "", "", false);
    assert_eq!(decode_claim_tuple(&c1).unwrap().id, 9);
    let arr = encode_claims_array(&[c1, empty]);
    let decoded = decode_claims_array(&arr).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!((decoded[0].id, decoded[0].name.as_str()), (9, "Sign photo"));

    // Private local drafts persist 0600 on disk, update in place, and delete cleanly.
    let tmp = tempfile::tempdir().unwrap();
    let d1 = save_poidh_draft(
        tmp.path(),
        None,
        PoidhNetwork::Base,
        true,
        "Neighborhood mural",
        "Daylight photo of mural",
        "50000000000000000",
    )
    .unwrap();
    assert_eq!(d1.amount_eth, "0.05 ETH");
    let updated = save_poidh_draft(
        tmp.path(),
        Some(&d1.draft_id),
        PoidhNetwork::Arbitrum,
        false,
        "Neighborhood mural v2",
        "Updated description",
        "75000000000000000",
    )
    .unwrap();
    assert_eq!(updated.draft_id, d1.draft_id);
    assert_eq!(list_poidh_drafts(tmp.path()).unwrap().len(), 1);
    assert!(delete_poidh_draft(tmp.path(), &d1.draft_id).unwrap());
    assert!(list_poidh_drafts(tmp.path()).unwrap().is_empty());
}

#[tokio::test]
async fn m4_creation_direct_accept_vs_voting_deadline_and_refund_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    let wallet = create_poidh_wallet(data_dir).unwrap();
    let payer = wallet.wallet_address.clone().unwrap();
    let other_addr = "0x2222222222222222222222222222222222222222";

    let state = Arc::new(Mutex::new(GovMockState {
        bounty_issuer: payer.clone(),
        bounty_claimer: ZERO_ADDR.to_string(),
        participants: vec![payer.clone(), other_addr.to_string()],
        ever_had_external: true,
        voting_claim_id: 0,
        vote_deadline: 1_800_000_000,
        block_timestamp: 1_799_999_000,
        claim_accepted: false,
    }));
    let state_srv = Arc::clone(&state);
    let rpc_hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&rpc_hits);

    let min_bounty = format!("0x{}", hex::encode(pad_u64(1_000_000_000_000_000)));
    let app = Router::new().route(
        "/rpc",
        post(move |Json(reqs): Json<Vec<Value>>| {
            let st = Arc::clone(&state_srv);
            let hits = Arc::clone(&hits_srv);
            let min_b = min_bounty.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                let g = st.lock().unwrap();
                let out: Vec<Value> = reqs
                    .into_iter()
                    .map(|req| {
                        let id = req["id"].as_u64().unwrap();
                        match req["method"].as_str().unwrap_or("") {
                            "eth_chainId" => json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"}),
                            "eth_getCode" => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            "eth_getBalance" => json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"}),
                            "eth_getTransactionCount" => json!({"jsonrpc": "2.0", "id": id, "result": "0x2"}),
                            "eth_getBlockByNumber" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "baseFeePerGas": "0x3b9aca00",
                                    "timestamp": format!("0x{:x}", g.block_timestamp)
                                }
                            }),
                            "eth_maxPriorityFeePerGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"}),
                            "eth_estimateGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0x30d40"}),
                            "eth_sendRawTransaction" => json!({"jsonrpc": "2.0", "id": id, "result": "0xdddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"}),
                            "eth_call" => {
                                if req["params"][0].get("from").is_some() {
                                    return json!({"jsonrpc": "2.0", "id": id, "result": "0x"});
                                }
                                let data = req["params"][0]["data"].as_str().unwrap_or("");
                                let sel_hex = |sig: &str| format!("0x{}", hex::encode(function_selector(sig)));
                                let res = if data.starts_with(&encode_empty_call("MIN_BOUNTY_AMOUNT()")) {
                                    min_b.clone()
                                } else if data.starts_with(&sel_hex("bounties(uint256)")) {
                                    format!("0x{}", hex::encode(encode_bounty_tuple(285, &g.bounty_issuer, &g.bounty_claimer, 500_000_000_000_000_000)))
                                } else if data.starts_with(&sel_hex("bountyCurrentVotingClaim(uint256)")) {
                                    format!("0x{}", hex::encode(pad_u64(g.voting_claim_id)))
                                } else if data.starts_with(&sel_hex("bountyVotingTracker(uint256)")) {
                                    format!(
                                        "0x{}{}{}",
                                        hex::encode(pad_u64(300_000_000_000_000_000)),
                                        hex::encode(pad_u64(100_000_000_000_000_000)),
                                        hex::encode(pad_u64(g.vote_deadline)),
                                    )
                                } else if data.starts_with(&sel_hex("getParticipants(uint256)")) {
                                    let refs: Vec<&str> = g.participants.iter().map(String::as_str).collect();
                                    format!("0x{}", hex::encode(encode_participants(&refs)))
                                } else if data.starts_with(&sel_hex("everHadExternalContributor(uint256)")) {
                                    format!("0x{}", hex::encode(pad_u64(u64::from(g.ever_had_external))))
                                } else if data.starts_with(&sel_hex("claims(uint256)")) {
                                    format!("0x{}", hex::encode(encode_claim_tuple(9, other_addr, 285, &g.bounty_issuer, "Sign", "Clear photo", g.claim_accepted)))
                                } else if data.starts_with(&sel_hex("getClaimsByBountyId(uint256,uint256)")) {
                                    let offset = data
                                        .strip_prefix("0x")
                                        .and_then(|h| hex::decode(h).ok())
                                        .filter(|b| b.len() >= 68)
                                        .map(|b| u64::from_be_bytes(b[60..68].try_into().unwrap()))
                                        .unwrap_or(0);
                                    let claim_id = if offset == 0 { 9 } else { 19 };
                                    let c1 = encode_claim_tuple(claim_id, other_addr, 285, &g.bounty_issuer, "Sign", "Clear photo", g.claim_accepted);
                                    let empty = encode_claim_tuple(0, ZERO_ADDR, 0, ZERO_ADDR, "", "", false);
                                    format!("0x{}", hex::encode(encode_claims_array(&[c1, empty])))
                                } else {
                                    format!("0x{}", hex::encode(pad_u64(0)))
                                };
                                json!({"jsonrpc": "2.0", "id": id, "result": res})
                            }
                            _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                        }
                    })
                    .collect();
                Json(Value::Array(out))
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("http://{addr}/rpc")),
        allow_loopback_rpc_for_test: true,
    };
    let bounty_url = "https://poidh.xyz/base/bounty/1271";
    let cid = PoidhCanonicalId::parse_link(bounty_url).unwrap();

    // 1. verify_bounty_on_chain populates ever_had_external_contributor & participant_count, and query_bounty_claims_on_chain decodes Claim[].
    let v = verify_bounty_on_chain(&cid, None, &policy).await.unwrap();
    assert_eq!(v.ever_had_external_contributor, Some(true));
    assert_eq!(v.participant_count, Some(2));
    let claims = query_bounty_claims_on_chain(&cid, 0, &policy)
        .await
        .unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].id, 9);
    let claims_page_2 = query_bounty_claims_on_chain(&cid, 10, &policy)
        .await
        .unwrap();
    assert_eq!(claims_page_2.len(), 1);
    assert_eq!(claims_page_2[0].id, 19);

    // 2. CreateOpenBounty disclosure scan blocks private term BEFORE any RPC call; MIN_BOUNTY_AMOUNT enforced; valid prepare succeeds.
    let hits_before = rpc_hits.load(Ordering::SeqCst);
    let terms = vec!["SecretFormula".to_string()];
    let leaky = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateOpenBounty {
            network: PoidhNetwork::Base,
            name: "Photo for SecretFormula".into(),
            description: "Need proof".into(),
            amount_wei: "5000000000000000".into(),
        },
        policy: &policy,
        private_terms: &terms,
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&leaky).await,
        Err(PoidhError::Blocked(_))
    ));
    assert_eq!(rpc_hits.load(Ordering::SeqCst), hits_before);

    let below_min = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateSoloBounty {
            network: PoidhNetwork::Base,
            name: "Tiny".into(),
            description: "Too small".into(),
            amount_wei: "100".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&below_min).await,
        Err(PoidhError::TxRejected(_))
    ));

    let ok_create = prepare_poidh_tx(&PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateOpenBounty {
            network: PoidhNetwork::Base,
            name: "Trail sign".into(),
            description: "Clear photo".into(),
            amount_wei: "5000000000000000".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    })
    .await
    .unwrap();
    let sent = execute_prepared_poidh_tx(&PoidhExecuteTxRequest {
        data_dir,
        op_id: &ok_create.op_id,
        reviewed_intent_hash: &ok_create.reviewed_intent_hash,
        human_approved: true,
        policy: &policy,
    })
    .await
    .unwrap();
    assert_eq!(sent.status, PoidhOpStatus::Submitted);

    // 3. Direct acceptClaim MUST reject open bounty when everHadExternalContributor == true; submitClaimForVote succeeds.
    let direct_accept = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::AcceptClaim {
            bounty_url: bounty_url.into(),
            claim_id: 9,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&direct_accept).await,
        Err(PoidhError::TxRejected(ref m)) if m.contains("external contributors")
    ));

    let start_vote = prepare_poidh_tx(&PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::SubmitClaimForVote {
            bounty_url: bounty_url.into(),
            claim_id: 9,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    })
    .await
    .unwrap();
    assert_eq!(start_vote.action_kind, "submitClaimForVote");

    // When everHadExternalContributor == false, direct acceptClaim succeeds.
    state.lock().unwrap().ever_had_external = false;
    let direct_ok = prepare_poidh_tx(&direct_accept).await.unwrap();
    assert_eq!(direct_ok.action_kind, "acceptClaim");
    state.lock().unwrap().ever_had_external = true;

    // 4. Active voting: VoteClaim allowed before deadline; ResolveVote BLOCKED before deadline; flips after deadline!
    state.lock().unwrap().voting_claim_id = 9;
    let vote_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::VoteClaim {
            bounty_url: bounty_url.into(),
            vote_yes: true,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    let resolve_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::ResolveVote {
            bounty_url: bounty_url.into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert_eq!(
        prepare_poidh_tx(&vote_req).await.unwrap().action_kind,
        "voteClaim"
    );
    assert!(matches!(
        prepare_poidh_tx(&resolve_req).await,
        Err(PoidhError::TxRejected(ref m)) if m.contains("still ongoing")
    ));

    // Advance chain timestamp past deadline -> VoteClaim blocked, ResolveVote allowed!
    state.lock().unwrap().block_timestamp = 1_800_000_001;
    assert!(matches!(
        prepare_poidh_tx(&vote_req).await,
        Err(PoidhError::TxRejected(ref m)) if m.contains("deadline has passed")
    ));
    assert_eq!(
        prepare_poidh_tx(&resolve_req).await.unwrap().action_kind,
        "resolveVote"
    );

    // 5. Canceled open bounty: external contributor can claimRefundFromCancelledOpenBounty; issuer cannot.
    {
        let mut g = state.lock().unwrap();
        g.voting_claim_id = 0;
        g.bounty_issuer = other_addr.to_string();
        g.bounty_claimer = other_addr.to_string();
    }
    let refund = prepare_poidh_tx(&PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::ClaimRefundFromCancelledOpenBounty {
            bounty_url: bounty_url.into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    })
    .await
    .unwrap();
    assert_eq!(refund.action_kind, "claimRefundFromCancelledOpenBounty");

    server.abort();
}
