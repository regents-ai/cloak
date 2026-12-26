use cloak_core::{
    GrantCaller, SecretStore, SecurityProfile, SiwaEndpointConfig, SiwaError, SiwaIdentityManager,
    SiwaServiceAction,
    regents_account::{RegentsAccountError, RegentsAccountManager},
    regents_work,
    remote_mcp::{
        RemoteMcpLeaseOptions, create_remote_mcp_lease, forward_mcp_jsonrpc_http,
        record_remote_mcp_call, revoke_remote_mcp_lease, validate_remote_mcp_token,
    },
};
use serde_json::json;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
use uuid::Uuid;

#[tokio::test]
async fn regents_work_and_siwa_fail_closed_under_tor_without_burning_grant_slot() {
    assert!(regents_work::valid_url("https://regents.sh/keyfleet/classic/42"));
    assert!(!regents_work::valid_url("https://regents.sh/keyfleet/classic/+42"));
    assert!(!regents_work::valid_url("https://evil.example/patchbay/known-fixes/a"));

    let dir = tempfile::tempdir().unwrap();
    for bad_proxy in [None, Some(""), Some("socks5h://evil.example:9050")] {
        let req: regents_work::Request = serde_json::from_value(json!({ "op": "staking", "input": "" })).unwrap();
        let err = regents_work::run(SecurityProfile::PrivateCloud, false, true, bad_proxy, req, dir.path()).await.err().unwrap();
        assert!(err.contains("Start Tor"), "unexpected error for {bad_proxy:?}: {err}");
    }
    for (profile, offline) in [(SecurityProfile::LocalOnly, false), (SecurityProfile::AnonCloud, false), (SecurityProfile::PrivateCloud, true)] {
        let req: regents_work::Request = serde_json::from_value(json!({ "op": "staking", "input": "" })).unwrap();
        assert!(regents_work::run(profile, offline, false, None, req, dir.path()).await.is_err());
    }

    let endpoints = SiwaEndpointConfig { broker_url: "http://127.0.0.1:1".into(), regents_url: "http://127.0.0.1:1".into(), allow_loopback_http: true };
    let base = SiwaIdentityManager::with_local_key_store(dir.path(), endpoints.clone());
    let agent = base.create_identity("Tor Agent", Some(8453)).unwrap();
    let grant = base.create_action_grant(agent.agent_id, GrantCaller::NativeChat, "regents", vec!["http://127.0.0.1:1".into()], vec![SiwaServiceAction::RegentsCheckIn], 1, Some(30), None).unwrap();
    for bad_proxy in [None, Some("".into()), Some("socks5h://evil.example:9050".into())] {
        let mgr = SiwaIdentityManager::with_local_key_store(dir.path(), endpoints.clone()).with_tor(true, bad_proxy.clone());
        assert!(matches!(mgr.execute_typed_action(agent.agent_id, grant.grant_id, GrantCaller::NativeChat, SiwaServiceAction::RegentsCheckIn, None, SecurityProfile::PrivateCloud).await, Err(SiwaError::ActionRefused { ref code, .. }) if code == "tor_required"));
        assert!(matches!(mgr.pair_with_regents(agent.agent_id, "RGT-1234", SecurityProfile::PrivateCloud).await, Err(SiwaError::ActionRefused { ref code, .. }) if code == "tor_required"));
        let status_req: regents_work::AgentRequest = serde_json::from_value(json!({ "op": "status", "input": agent.agent_id })).unwrap();
        let status_err = regents_work::agent(SecurityProfile::PrivateCloud, false, true, bad_proxy.as_deref(), status_req, dir.path()).await.err().unwrap();
        assert!(status_err.contains("Start Tor"), "unexpected agent status error: {status_err}");
    }
    assert_eq!(base.list_grants(Some(agent.agent_id)).unwrap()[0].used_calls, 0);
}

#[tokio::test]
async fn regents_account_rejects_cross_origin_qr_and_non_2xx_approved_poll() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        for i in 0..3 {
            let Ok((mut s, _)) = listener.accept().await else { break; };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let (code, body) = match i {
                0 => (201, json!({"linkId":"lnk1","shortCode":"RGT-1","qrUrl":"https://evil.example/phish","pollIntervalSeconds":1,"expiresAtUnix":2_000_000_000i64}).to_string()),
                1 => (201, json!({"linkId":"lnk2","shortCode":"RGT-2","qrUrl":format!("http://{addr}/link"),"pollIntervalSeconds":1,"expiresAtUnix":2_000_000_000i64}).to_string()),
                _ => (403, json!({"status":"approved","deviceId":"dev","deviceSessionToken":"tok","sessionExpiresAtUnix":2_000_000_000i64,"account":{"privyUserId":"u","linkedWallets":[],"linkedDevices":[]}}).to_string()),
            };
            let _ = s.write_all(format!("HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let mgr = RegentsAccountManager::with_api_base(dir.path(), SecretStore::with_local_key_file(dir.path()), &format!("http://{addr}"), true).unwrap();
    assert!(matches!(mgr.start_device_link(SecurityProfile::PrivateCloud, "Mac", "macos", "0.9.0").await, Err(RegentsAccountError::InvalidEndpoint(_))));
    let pending = mgr.start_device_link(SecurityProfile::PrivateCloud, "Mac", "macos", "0.9.0").await.unwrap();
    assert!(mgr.poll_device_link(SecurityProfile::PrivateCloud, &pending).await.is_err());
    assert!(!mgr.status(SecurityProfile::PrivateCloud).unwrap().connected);
    let _ = srv.await;
}

#[tokio::test]
async fn remote_mcp_blocks_redirects_prevents_revoke_resurrection_and_enforces_cap() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 1024]; let _ = s.read(&mut b).await;
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        }
    });
    let err = forward_mcp_jsonrpc_http(&format!("http://{addr}/v1/context/mcp"), "cloak-rmcp-sec", b"{}", None, None, false).await.unwrap_err();
    assert!(err.contains("redirect"));
    let _ = srv.await;

    let tmp = tempfile::tempdir().unwrap(); let d = tmp.path();
    let created = create_remote_mcp_lease(d, 8742, &RemoteMcpLeaseOptions::default(), SecurityProfile::PrivateCloud, false).unwrap();
    let lid = Uuid::parse_str(&created.lease.id).unwrap();
    let (d1, d2, id_str) = (d.to_path_buf(), d.to_path_buf(), created.lease.id.clone());
    let t1 = std::thread::spawn(move || { for _ in 0..25 { record_remote_mcp_call(&d1, lid, 1); } });
    let t2 = std::thread::spawn(move || { let _ = revoke_remote_mcp_lease(&d2, Some(&id_str)); });
    t1.join().unwrap(); t2.join().unwrap();
    assert!(validate_remote_mcp_token(d, &created.one_time_token, SecurityProfile::PrivateCloud, false).is_none());
    for i in 0..32 { create_remote_mcp_lease(d, 8742, &RemoteMcpLeaseOptions { label: format!("L{i}"), ..Default::default() }, SecurityProfile::PrivateCloud, false).unwrap(); }
    assert!(create_remote_mcp_lease(d, 8742, &RemoteMcpLeaseOptions::default(), SecurityProfile::PrivateCloud, false).is_err());
}
