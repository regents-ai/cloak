use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    extract::Json,
    http::{StatusCode, header::LOCATION},
    routing::post,
};
use cloak_core::poidh::{
    OnChainBountyStage, PoidhCanonicalId, PoidhError, PoidhExpectedSnapshot, PoidhMcpContext,
    PoidhNetwork, PoidhRpcPolicy, PoidhVerificationStatus, REMOTE_MCP_POIDH_READ_TOOLS,
    decode_bounty_tuple, decode_uint256_word, decode_voting_tracker, dispatch_poidh_mcp_tool,
    encode_address_call, encode_empty_call, encode_uint256_call, evaluate_poidh_egress,
    format_wei_exact, function_selector, poidh_v3_contract_registry, preflight_proof_bytes,
    preflight_proof_file, query_pending_withdrawals, validate_proof_url, verify_bounty_on_chain,
};
use cloak_core::{
    SecurityProfile, all_domain_mcp_tool_definitions, domain_mcp_registry, is_remote_mcp_safe_tool,
};
use serde_json::{Value, json};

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

struct TestBounty<'a> {
    id: u64,
    issuer: &'a str,
    name: &'a str,
    desc: &'a str,
    amount_u64: u64,
    claimer: &'a str,
    created_at: u64,
    claim_id: u64,
}

fn encode_bounty_tuple(b: &TestBounty<'_>) -> Vec<u8> {
    let name_tail = encode_abi_string_tail(b.name);
    let desc_tail = encode_abi_string_tail(b.desc);
    let name_offset = 8u64 * 32;
    let desc_offset = name_offset + name_tail.len() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(b.id));
    out.extend_from_slice(&pad_address(b.issuer));
    out.extend_from_slice(&pad_u64(name_offset));
    out.extend_from_slice(&pad_u64(desc_offset));
    out.extend_from_slice(&pad_u64(b.amount_u64));
    out.extend_from_slice(&pad_address(b.claimer));
    out.extend_from_slice(&pad_u64(b.created_at));
    out.extend_from_slice(&pad_u64(b.claim_id));
    out.extend_from_slice(&name_tail);
    out.extend_from_slice(&desc_tail);
    out
}

fn png_with_exif_and_text() -> Vec<u8> {
    fn chunk(ctype: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(ctype);
        out.extend_from_slice(payload);
        out.extend_from_slice(&[0u8; 4]);
        out
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&chunk(b"IHDR", &[0u8; 13]));
    png.extend_from_slice(&chunk(b"eXIf", b"GPSLatitude=37.7749"));
    png.extend_from_slice(&chunk(b"tEXt", b"Author\0Alice"));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

#[test]
fn canonical_id_and_contract_registry_enforce_v3_boundaries() {
    let reg = poidh_v3_contract_registry();
    assert_eq!(reg.len(), 3);
    assert_eq!(
        PoidhNetwork::Ethereum.v3_core_contract(),
        "0xE731dFadBFf20542E10D09D26Fc71445C70d4232"
    );
    assert_eq!(
        PoidhNetwork::Base.v3_core_contract(),
        "0x5555Fa783936C260f77385b4E153B9725feF1719"
    );
    assert_eq!(
        PoidhNetwork::Arbitrum.v3_core_contract(),
        "0x5555Fa783936C260f77385b4E153B9725feF1719"
    );

    let base = PoidhCanonicalId::parse_link("https://poidh.xyz/base/bounty/1271/").unwrap();
    assert_eq!(base.network, PoidhNetwork::Base);
    assert_eq!(base.chain_id, 8453);
    assert_eq!(base.contract_id, 285);

    assert!(matches!(
        PoidhCanonicalId::parse_link("https://poidh.xyz/degen/bounty/999"),
        Err(PoidhError::RetiredNetwork)
    ));
    assert!(matches!(
        PoidhCanonicalId::parse_link("https://poidh.xyz/base/bounty/986"),
        Err(PoidhError::LegacyV2)
    ));
    assert!(matches!(
        PoidhCanonicalId::parse_link("https://poidh.xyz/arbitrum/bounty/180"),
        Err(PoidhError::LegacyV2)
    ));
    assert!(matches!(
        PoidhCanonicalId::parse_link("https://poidh.xyz/optimism/bounty/10"),
        Err(PoidhError::UnsupportedNetwork)
    ));
    assert!(matches!(
        PoidhCanonicalId::parse_link("http://poidh.xyz/base/bounty/1271"),
        Err(PoidhError::InvalidLink)
    ));
}

#[test]
fn abi_encoding_decoding_and_lossless_wei_formatting() {
    let sel_pw = function_selector("pendingWithdrawals(address)");
    let call_pw = encode_address_call(
        "pendingWithdrawals(address)",
        "0x1111111111111111111111111111111111111111",
    )
    .unwrap();
    assert!(call_pw.starts_with(&format!("0x{}", hex::encode(sel_pw))));
    assert_eq!(call_pw.len(), 2 + 72);
    assert!(encode_address_call("pendingWithdrawals(address)", "not-an-address").is_err());

    assert_eq!(encode_uint256_call("bounties(uint256)", 285).len(), 2 + 72);
    assert_eq!(encode_empty_call("MIN_BOUNTY_AMOUNT()").len(), 2 + 8);

    let tuple = encode_bounty_tuple(&TestBounty {
        id: 285,
        issuer: "0x1111111111111111111111111111111111111111",
        name: "Trailhead sign",
        desc: "Clear daylight photo",
        amount_u64: 1_500_000_000_000_000_000,
        claimer: "0x0000000000000000000000000000000000000000",
        created_at: 1_760_000_000,
        claim_id: 0,
    });
    let decoded = decode_bounty_tuple(&tuple).unwrap();
    assert_eq!(decoded.id, 285);
    assert_eq!(decoded.issuer, "0x1111111111111111111111111111111111111111");
    assert_eq!(decoded.name, "Trailhead sign");
    assert_eq!(decoded.description, "Clear daylight photo");
    assert_eq!(decoded.amount_wei, "1500000000000000000");
    assert_eq!(format_wei_exact(&decoded.amount_wei), "1.5 ETH");
    assert_eq!(format_wei_exact("1"), "0.000000000000000001 ETH");
    assert_eq!(
        format_wei_exact("12345678912345678901234567"),
        "12,345,678.912345678901234567 ETH"
    );
    assert!(decode_bounty_tuple(&tuple[..64]).is_err());

    let mut vt = Vec::new();
    vt.extend_from_slice(&pad_u64(100));
    vt.extend_from_slice(&pad_u64(25));
    vt.extend_from_slice(&pad_u64(1_797_180_000));
    let tracker = decode_voting_tracker(&vt).unwrap();
    assert_eq!(tracker.yes_wei, "100");
    assert_eq!(tracker.no_wei, "25");
    assert_eq!(tracker.deadline_unix, 1_797_180_000);
    assert_eq!(decode_uint256_word(&pad_u64(42)).unwrap(), "42");
}

#[test]
fn proof_url_ssrf_defense_and_local_exif_sensitive_file_preflight() {
    assert!(
        validate_proof_url("https://example.org/proof.png")
            .unwrap()
            .allowed
    );
    assert!(
        validate_proof_url("ipfs://bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi")
            .unwrap()
            .allowed
    );

    // P1-2 SSRF & scheme regression matrix: trailing dots, .home.arpa, 0.0.0.0/8, CGNAT, 240/4, multicast, IPv4-mapped, NAT64.
    for blocked_url in [
        "javascript:alert(1)",
        "http://example.org/proof.png",
        "https://user:pass@example.org/proof.png",
        "https://127.0.0.1/internal",
        "https://localhost./proof.png",
        "https://foo.localhost./proof.png",
        "https://printer.local./proof.png",
        "https://metadata.internal./proof.png",
        "https://router.home.arpa/proof.png",
        "https://0.1.2.3/proof.png",
        "https://100.64.0.1/proof.png",
        "https://224.0.0.1/proof.png",
        "https://240.0.0.1/proof.png",
        "https://[::ffff:100.64.0.1]/proof.png",
        "https://[::ffff:0.1.2.3]/proof.png",
        "https://[64:ff9b::127.0.0.1]/proof.png",
        "https://[64:ff9b:1::1]/proof.png",
        "https://[ff02::1]/proof.png",
    ] {
        assert!(
            validate_proof_url(blocked_url).is_err(),
            "expected SSRF/scheme block for {blocked_url}"
        );
    }

    let raw_png = png_with_exif_and_text();
    let (scrubbed, report) =
        preflight_proof_bytes(&raw_png, "image/png", "photo.png", &[], &[]).unwrap();
    assert!(report.ready && report.metadata_report.scrubbed);
    assert!(
        report
            .metadata_report
            .removed_fields
            .contains(&"eXIf".to_string())
    );
    assert!(
        report
            .metadata_report
            .removed_fields
            .contains(&"tEXt".to_string())
    );
    assert_ne!(report.original_sha256, report.scrubbed_sha256);
    assert!(scrubbed.len() < raw_png.len());

    // Text proof containing private term + email must be blocked.
    let leaky = b"Submit for Project Aurora contact alice@northwind.example.com";
    let (_, leaky_report) = preflight_proof_bytes(
        leaky,
        "text/plain",
        "notes.txt",
        &["Project Aurora".to_string()],
        &[],
    )
    .unwrap();
    assert!(!leaky_report.ready && !leaky_report.blockers.is_empty());

    // P1-1: Sensitive host files (.env, ~/.ssh/id_ed25519, ~/.aws/credentials, ~/.gnupg, wallet.seal, data_dir/taskmarket) refused.
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    std::fs::create_dir_all(data_dir.join("taskmarket")).unwrap();
    std::fs::create_dir_all(tmp.path().join(".ssh")).unwrap();
    std::fs::create_dir_all(tmp.path().join(".aws")).unwrap();
    std::fs::create_dir_all(tmp.path().join(".gnupg")).unwrap();

    let sensitive_files = [
        tmp.path().join(".env"),
        tmp.path().join(".ssh/id_ed25519"),
        tmp.path().join(".aws/credentials"),
        tmp.path().join(".gnupg/secring.gpg"),
        tmp.path().join("wallet.seal"),
        data_dir.join("taskmarket/state.json"),
    ];
    for sf in &sensitive_files {
        std::fs::write(sf, b"SENSITIVE_MATERIAL").unwrap();
        let err = preflight_proof_file(&data_dir, sf, &[], &[], None).unwrap_err();
        assert!(
            matches!(err, PoidhError::UnsafePath(_)),
            "expected UnsafePath for {}, got {err:?}",
            sf.display()
        );
    }

    // Valid PNG export succeeds outside sensitive/data dirs, while sensitive export destinations are blocked.
    let src_png = tmp.path().join("cleanme.png");
    let out_png = tmp.path().join("scrubbed.png");
    std::fs::write(&src_png, &raw_png).unwrap();
    let saved = preflight_proof_file(&data_dir, &src_png, &[], &[], Some(&out_png)).unwrap();
    assert!(saved.ready && saved.exported_path.is_some() && out_png.exists());

    for bad_export in [
        tmp.path().join(".ssh/authorized_keys"),
        tmp.path().join("export-wallet.seal"),
        data_dir.join("overwrite.png"),
    ] {
        let err =
            preflight_proof_file(&data_dir, &src_png, &[], &[], Some(&bad_export)).unwrap_err();
        assert!(
            matches!(err, PoidhError::UnsafePath(_)),
            "expected blocked export for {}",
            bad_export.display()
        );
    }

    // Unix-only FIFO & symlink regression checks (O_NONBLOCK prevents FIFO hang; reject_symlink_path blocks symlinks).
    #[cfg(unix)]
    {
        let link_png = tmp.path().join("link.png");
        std::os::unix::fs::symlink(&src_png, &link_png).unwrap();
        assert!(matches!(
            preflight_proof_file(&data_dir, &link_png, &[], &[], None),
            Err(PoidhError::UnsafePath(_))
        ));

        let fifo_path = tmp.path().join("proof.fifo");
        if std::process::Command::new("mkfifo")
            .arg(&fifo_path)
            .status()
            .is_ok_and(|s| s.success())
        {
            assert!(matches!(
                preflight_proof_file(&data_dir, &fifo_path, &[], &[], None),
                Err(PoidhError::UnsafePath(_))
            ));
        }
    }
}

#[tokio::test]
async fn live_mock_rpc_verifies_bounty_detects_mismatches_blocks_spoofs_and_enforces_postures() {
    let issuer = "0x1111111111111111111111111111111111111111";
    let tuple_hex = format!(
        "0x{}",
        hex::encode(encode_bounty_tuple(&TestBounty {
            id: 285,
            issuer,
            name: "Trailhead",
            desc: "Take photo",
            amount_u64: 1_000_000_000_000_000_000,
            claimer: "0x0000000000000000000000000000000000000000",
            created_at: 1_760_000_000,
            claim_id: 0,
        }))
    );
    let zero_word = format!("0x{}", hex::encode(pad_u64(0)));
    let min_bounty = format!("0x{}", hex::encode(pad_u64(1_000_000_000_000_000)));
    let min_contrib = format!("0x{}", hex::encode(pad_u64(10_000_000_000_000)));
    let pending_eth = format!("0x{}", hex::encode(pad_u64(250_000_000_000_000_000)));
    let tracker_hex = format!(
        "0x{}{}{}",
        hex::encode(pad_u64(0)),
        hex::encode(pad_u64(0)),
        hex::encode(pad_u64(0))
    );

    let redirect_hits = Arc::new(AtomicUsize::new(0));
    let redirect_hits_clone = Arc::clone(&redirect_hits);
    let (t_hex, z_word, mb, mc, pw, tr) = (
        tuple_hex,
        zero_word,
        min_bounty,
        min_contrib,
        pending_eth,
        tracker_hex,
    );

    let app = Router::new()
        .route(
            "/rpc",
            post(move |Json(reqs): Json<Vec<Value>>| {
                let (t_hex, z_word, mb, mc, pw, tr) = (
                    t_hex.clone(),
                    z_word.clone(),
                    mb.clone(),
                    mc.clone(),
                    pw.clone(),
                    tr.clone(),
                );
                async move {
                    let mut out = Vec::new();
                    for req in reqs {
                        let id = req["id"].as_u64().unwrap();
                        let result = if req["method"].as_str() == Some("eth_chainId") {
                            "0x2105".to_string()
                        } else {
                            let data = req["params"][0]["data"].as_str().unwrap_or("");
                            if data.starts_with(&encode_empty_call("MIN_BOUNTY_AMOUNT()")) {
                                mb.clone()
                            } else if data.starts_with(&encode_empty_call("MIN_CONTRIBUTION()")) {
                                mc.clone()
                            } else if data.starts_with(&format!(
                                "0x{}",
                                hex::encode(function_selector("pendingWithdrawals(address)"))
                            )) {
                                pw.clone()
                            } else if data.starts_with(&format!(
                                "0x{}",
                                hex::encode(function_selector("bountyCurrentVotingClaim(uint256)"))
                            )) {
                                z_word.clone()
                            } else if data.starts_with(&format!(
                                "0x{}",
                                hex::encode(function_selector("bountyVotingTracker(uint256)"))
                            )) {
                                tr.clone()
                            } else {
                                t_hex.clone()
                            }
                        };
                        out.push(json!({"jsonrpc": "2.0", "id": id, "result": result}));
                    }
                    Json(out)
                }
            }),
        )
        .route(
            "/wrong-chain",
            post(|| async { Json(vec![json!({"jsonrpc": "2.0", "id": 1, "result": "0x1"})]) }),
        )
        .route(
            "/redirect",
            post(|| async { (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, "/followed")]) }),
        )
        .route(
            "/followed",
            post(move || {
                let hits = Arc::clone(&redirect_hits_clone);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::OK
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let id = PoidhCanonicalId::parse_link("https://poidh.xyz/base/bounty/1271").unwrap();
    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("http://{addr}/rpc")),
        allow_loopback_rpc_for_test: true,
    };

    // Exact match -> Verified
    let expected = PoidhExpectedSnapshot {
        issuer: Some(issuer.to_string()),
        amount_wei: Some("1000000000000000000".to_string()),
        stage: Some("Open".to_string()),
    };
    let ok = verify_bounty_on_chain(&id, Some(&expected), &policy)
        .await
        .unwrap();
    assert_eq!(ok.status, PoidhVerificationStatus::Verified);
    assert_eq!(ok.on_chain_stage, Some(OnChainBountyStage::Open));
    assert_eq!(ok.on_chain_amount_eth.as_deref(), Some("1 ETH"));
    assert!(ok.mismatches.is_empty());

    // Tampered indexed amount + issuer + unrecognized expectedStage (P2-2) -> Mismatch (3 findings)
    let tampered = PoidhExpectedSnapshot {
        issuer: Some("0x2222222222222222222222222222222222222222".to_string()),
        amount_wei: Some("999000000000000000000".to_string()),
        stage: Some("bogus_stage".to_string()),
    };
    let bad = verify_bounty_on_chain(&id, Some(&tampered), &policy)
        .await
        .unwrap();
    assert_eq!(bad.status, PoidhVerificationStatus::Mismatch);
    assert_eq!(bad.mismatches.len(), 3);

    // Pending withdrawal lookup
    let w = query_pending_withdrawals(PoidhNetwork::Base, issuer, &policy)
        .await
        .unwrap();
    assert!(w.has_withdrawable && w.amount_eth == "0.25 ETH");

    // Wrong chainId spoof & HTTP 307 redirect fail closed
    let mut wrong_chain_policy = policy.clone();
    wrong_chain_policy.rpc_url_override = Some(format!("http://{addr}/wrong-chain"));
    assert!(matches!(
        verify_bounty_on_chain(&id, None, &wrong_chain_policy).await,
        Err(PoidhError::RpcDecode(_))
    ));

    let mut redir_policy = policy.clone();
    redir_policy.rpc_url_override = Some(format!("http://{addr}/redirect"));
    assert!(matches!(
        verify_bounty_on_chain(&id, None, &redir_policy).await,
        Err(PoidhError::RpcUnavailable(_))
    ));
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 0);

    // Production SSRF refuses loopback RPC when allow_loopback_rpc_for_test is false
    let mut ssrf_policy = policy.clone();
    ssrf_policy.allow_loopback_rpc_for_test = false;
    assert!(matches!(
        verify_bounty_on_chain(&id, None, &ssrf_policy).await,
        Err(PoidhError::Blocked(_))
    ));

    // P2-2: LocalOnly, Offline, and AnonCloud (even with Tor proxy) ALL fail closed matching UI allowsCloudIntegrations & IMD.
    for (prof, off, tor_proxy) in [
        (SecurityProfile::LocalOnly, false, None),
        (SecurityProfile::PrivateCloud, true, None),
        (SecurityProfile::AnonCloud, false, None),
        (
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://127.0.0.1:9050"),
        ),
    ] {
        let mut p = policy.clone();
        p.profile = prof;
        p.offline = off;
        p.tor_socks_proxy = tor_proxy.map(str::to_string);
        assert!(
            matches!(
                verify_bounty_on_chain(&id, None, &p).await,
                Err(PoidhError::Blocked(_))
            ),
            "expected block for {prof:?}, off={off}"
        );
        assert!(!evaluate_poidh_egress(prof, off, true, tor_proxy).allowed);
    }

    server.abort();
}

#[tokio::test]
async fn poidh_mcp_tools_are_registered_read_only_and_block_remote_and_sensitive_host_reads() {
    let desc = domain_mcp_registry()
        .iter()
        .find(|d| d.domain_id == "poidh")
        .expect("poidh registered");
    assert!(
        desc.propose_tools == ["cloak_poidh_propose_tx"]
            && desc.remote_safe
            && !desc.remote_propose_safe
    );

    let defs = all_domain_mcp_tool_definitions();
    for tool in REMOTE_MCP_POIDH_READ_TOOLS {
        assert!(
            defs.iter().any(|d| d["name"] == *tool),
            "missing MCP def {tool}"
        );
        assert!(
            is_remote_mcp_safe_tool(tool),
            "expected remote-safe read tool {tool}"
        );
    }
    assert!(defs.iter().any(|d| d["name"] == "cloak_poidh_propose_tx"));
    assert!(!is_remote_mcp_safe_tool("cloak_poidh_propose_tx"));

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(tmp.path().join(".ssh")).unwrap();
    let ssh_key = tmp.path().join(".ssh/id_ed25519");
    std::fs::write(&ssh_key, b"PRIVATE KEY MATERIAL").unwrap();

    // Remote caller: status works, URL preflight works, host filePath returns 403 remote_host_path_forbidden
    let remote_ctx = PoidhMcpContext {
        data_dir: &data_dir,
        is_remote: true,
        security_profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: true,
        tor_socks_proxy: None,
        private_terms: &[],
        private_corpus: &[],
        app_name: Some("RemoteTestAgent"),
        policy_epoch: 1,
    };
    let remote_prop_err = dispatch_poidh_mcp_tool(
        "cloak_poidh_propose_tx",
        &json!({"action": {"kind": "withdraw", "network": "base"}, "rationale": "remote attempt"}),
        &remote_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (remote_prop_err.0, remote_prop_err.1),
        (403, "remote_propose_forbidden")
    );
    let status = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &remote_ctx)
        .await
        .unwrap();
    assert_eq!(status["readOnly"], json!(true));
    assert_eq!(status["canSign"], json!(false));
    assert_eq!(status["contracts"].as_array().unwrap().len(), 3);

    let remote_err = dispatch_poidh_mcp_tool(
        "cloak_poidh_preflight_proof",
        &json!({"filePath": "/tmp/proof.png"}),
        &remote_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (remote_err.0, remote_err.1),
        (403, "remote_host_path_forbidden")
    );

    let url_res = dispatch_poidh_mcp_tool(
        "cloak_poidh_preflight_proof",
        &json!({"proofUrl": "https://example.org/proof.png"}),
        &remote_ctx,
    )
    .await
    .unwrap();
    assert_eq!(url_res["uploaded"], json!(false));
    assert_eq!(url_res["urlReport"]["allowed"], json!(true));

    // P1-1: Even LOCAL MCP caller MUST be refused 403 unsafe_path on ~/.ssh/id_ed25519
    let local_ctx = PoidhMcpContext {
        is_remote: false,
        ..remote_ctx.clone()
    };
    let local_err = dispatch_poidh_mcp_tool(
        "cloak_poidh_preflight_proof",
        &json!({"filePath": ssh_key.display().to_string()}),
        &local_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!((local_err.0, local_err.1), (403, "unsafe_path"));

    // P2-2: AnonCloud status reports egress.allowed == false even with Tor proxy configured
    let anon_ctx = PoidhMcpContext {
        security_profile: SecurityProfile::AnonCloud,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
        ..local_ctx
    };
    let anon_status = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &anon_ctx)
        .await
        .unwrap();
    assert_eq!(anon_status["egress"]["allowed"], json!(false));
}

#[test]
fn preflight_proof_bytes_pluralizes_blocker_counts_cleanly() {
    let one_term = vec!["ProjectOrion".to_string()];
    let (_bytes, one_report) = preflight_proof_bytes(
        b"Proof note mentioning ProjectOrion and key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890abcd",
        "text/plain",
        "proof.txt",
        &one_term,
        &[],
    )
    .unwrap();
    assert!(!one_report.ready);
    assert!(
        one_report
            .blockers
            .iter()
            .any(|b| b == "Blocked: 1 secret finding detected."),
        "expected singular secret finding blocker, got: {:?}",
        one_report.blockers
    );
    assert!(
        one_report
            .blockers
            .iter()
            .any(|b| b == "Blocked: 1 private project term matched."),
        "expected singular private term blocker, got: {:?}",
        one_report.blockers
    );
    for b in &one_report.blockers {
        assert!(
            !b.contains("(s)"),
            "unexpected pseudo-plural in blocker: {b}"
        );
    }

    let two_terms = vec!["ProjectOrion".to_string(), "SecretMolecule".to_string()];
    let (_bytes2, multi_report) = preflight_proof_bytes(
        b"ProjectOrion SecretMolecule sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890abcd ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD",
        "text/plain",
        "proof2.txt",
        &two_terms,
        &[],
    )
    .unwrap();
    assert!(
        multi_report
            .blockers
            .iter()
            .any(|b| b == "Blocked: 2 secret findings detected."),
        "expected plural secret findings blocker, got: {:?}",
        multi_report.blockers
    );
    assert!(
        multi_report
            .blockers
            .iter()
            .any(|b| b == "Blocked: 2 private project terms matched."),
        "expected plural private terms blocker, got: {:?}",
        multi_report.blockers
    );
}
