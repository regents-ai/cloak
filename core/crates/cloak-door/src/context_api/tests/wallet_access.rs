use super::*;
use crate::server::{DoorState, LoopbackUpstreamAdapter};
use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::storage::SecretStore;
use cloak_core::vault::WalletKind;
use cloak_core::{CloakConfig, ConnectedAppRecord, SpendLedger};
use shared_wallet::{LIST, PROPOSE};

#[tokio::test]
async fn local_only_tools_deny_remote_and_legacy_contexts() {
    let tmp = tempfile::tempdir().unwrap();
    let backend: Arc<dyn ContextBackend> = Arc::new(DummyBackend {
        dir: tmp.path().to_owned(),
        allow: true,
    });
    let ctx = build_domain_mcp_ctx(&backend, "trusted", false, false, &None, vec![], vec![]);
    for name in [LIST, PROPOSE] {
        let tool = context_mcp_tools(true)
            .into_iter()
            .find(|t| t["name"] == name)
            .unwrap();
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        let action = discovery::describe_action(&tool, &json!({}), "available");
        assert_eq!(action["access"], "checkWalletGrantAtUse");
        assert!(!context_mcp_tools(false).iter().any(|t| t["name"] == name));
        assert!(!cloak_core::is_remote_mcp_safe_tool(name));
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}});
        let local = call_mcp(&backend, body.clone()).await;
        assert_eq!(local["error"]["data"]["code"], "wallet_access_denied");
        let (response, _) = handle_mcp_jsonrpc_scoped(
            &backend,
            Uuid::new_v4(),
            "trusted",
            body.to_string().as_bytes(),
            Some(&[name.to_string()]),
            false,
        )
        .await;
        let remote: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(remote["error"]["data"]["code"], "remote_mcp_tool_forbidden");
        // A legacy domain call (including a forged trusted caller label) has no Door registration.
        let spoof = json!({"appId":Uuid::new_v4(),"callerLabel":"trusted"});
        assert!(dispatch_domain_mcp_tool_sync(tmp.path(), tmp.path(), name, &spoof, &ctx).is_err());
    }
    let duplicate = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cloak_wallet_propose_usdc","arguments":{"amountMicroUsdc":"1","amountMicroUsdc":"2"}}}"#;
    let response = handle_mcp_jsonrpc(&backend, Uuid::new_v4(), "trusted", duplicate).await;
    let error: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(error["error"]["data"]["code"], "invalid_wallet_request");
    assert!(tmp.path().read_dir().unwrap().next().is_none());
}

#[tokio::test]
async fn only_an_unlocked_current_registration_sees_the_granted_address() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let make_backend = |allow| -> Arc<dyn ContextBackend> {
        Arc::new(DummyBackend {
            dir: dir.to_owned(),
            allow,
        })
    };
    let backend = make_backend(true);
    let mut app = ConnectedAppRecord::new("agent", "test-key");
    let path = dir.join("connected-apps.json");
    std::fs::write(&path, serde_json::to_vec(&[&app]).unwrap()).unwrap();
    let state = DoorState::new(
        CloakConfig::default(),
        SpendLedger::in_memory(),
        Arc::new(LoopbackUpstreamAdapter::new(None).unwrap()),
    )
    .with_apps_path(path.clone());
    let revision = state.file_app_states().0[0].revision;
    let id = app.id;
    let key = (state.clone(), id, Some(revision));
    // Seed a local test fixture directly, independent of the production keyring.
    let store = SecretStore::with_local_key_file(dir);
    let mut wallets = EncryptedCredentialStore::open(
        dir.join("credentials.enc"),
        SecretStore::with_local_key_file(dir),
    )
    .unwrap();
    let account = wallets
        .create_wallet(WalletKind::Venice, "owner only")
        .unwrap();
    wallets
        .create_wallet(WalletKind::Tempo, "another wallet")
        .unwrap();
    let expiry = Utc::now() + chrono::Duration::hours(1);
    let ledger = json!({"entries":[{"account_generation":0,"key_hash":app.key_sha256_hex,"added_at":app.added_at,
        "grant":{"appId":id,"accountId":account.id,"address":account.address,"access":"receive","expiresAt":expiry}}],"requests":[]});
    store
        .save_sealed_json(
            &dir.join("wallet/agent-access.seal"),
            &ledger,
            b"cloak-shared-wallet-grants-v1",
        )
        .unwrap();
    let empty = json!({});
    let call =
        |backend, app_id| dispatch_mcp_tool_call(backend, app_id, "agent", LIST, &empty, false);
    let value = CONTEXT_CALL
        .scope(key.clone(), call(&backend, id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        value,
        json!({"chainId":8453,"asset":"USDC","accounts":[{
        "accountId":account.id,"address":account.address,"canPropose":false,"expiresAt":expiry
    }],"canExecute":false})
    );
    let locked = make_backend(false);
    assert!(
        CONTEXT_CALL
            .scope(key.clone(), call(&locked, id))
            .await
            .is_err()
    );
    assert!(
        CONTEXT_CALL
            .scope(key.clone(), call(&backend, Uuid::new_v4()))
            .await
            .is_err()
    );
    let input = json!({"appId":id});
    assert!(
        CONTEXT_CALL
            .scope(
                key.clone(),
                dispatch_mcp_tool_call(&backend, id, "agent", LIST, &input, false)
            )
            .await
            .is_err()
    );
    app.key_sha256_hex = ConnectedAppRecord::new("agent", "rotated-key").key_sha256_hex;
    std::fs::write(path, serde_json::to_vec(&[&app]).unwrap()).unwrap();
    assert!(CONTEXT_CALL.scope(key, call(&backend, id)).await.is_err());
    let next = state.file_app_states().0[0].revision;
    assert_ne!(revision, next);
    assert!(
        CONTEXT_CALL
            .scope((state, id, Some(next)), call(&backend, id))
            .await
            .is_err()
    );
}
