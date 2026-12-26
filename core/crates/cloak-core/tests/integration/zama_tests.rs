use chrono::{Duration, Utc};
use cloak_core::SecurityProfile;
use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore};
use cloak_core::app_platform::{
    DomainMcpCallContext, OwnerOnlyJournal, PendingProposalStatus, all_domain_mcp_tool_definitions,
    collect_pending_proposals, dispatch_domain_mcp_tool_sync, domain_mcp_registry,
    is_registered_remote_safe_tool,
};
use cloak_core::approval_contract::ApprovalStage;
use cloak_core::zama::journal::ZamaVerifiedWrapperCache;
use cloak_core::zama::{
    SEPOLIA_USDC_ADDRESS, ZAMA_MAINNET_AUDITED, ZamaAccessGrantRequest, ZamaAgentBalanceGrant,
    ZamaApprovalIntent, ZamaEndpointRole, ZamaExecuteRequest, ZamaJournal, ZamaNetwork,
    ZamaOperationKind, ZamaOperationPhase, ZamaOperationRecord, ZamaProposalStatus,
    ZamaWrapperVerificationStatus, advance_unwrap_to_ready_to_finish, complete_unwrap_finalization,
    evaluate_zama_egress, execute_verified_zama_action, is_blocked_zama_telemetry_header,
    load_zama_journal_read_only, manage_zama_access_grant, mark_interrupted_ops_for_reconcile,
    persist_verified_wrapper, prepare_zama_approval_review, record_zama_operation,
    validate_zama_broker_url_for_role, validate_zama_endpoint_url, verify_wrapper_registry_lookup,
};
use serde_json::json;
use tempfile::tempdir;
use uuid::Uuid;

fn sync_live_policy(dir: &std::path::Path, offline: bool) -> u64 {
    let mut store = PolicyEpochStore::open(dir);
    let dims = PolicyDimensions {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: offline,
        ..Default::default()
    };
    store.observe(dims, Utc::now()).unwrap().policy_epoch
}

#[test]
fn zama_egress_blocks_local_offline_anon_plain_socks5_and_unaudited_mainnet() {
    let tor = Some("socks5h://127.0.0.1:9050");
    const { assert!(!ZAMA_MAINNET_AUDITED) };

    // Offline, LocalOnly, and AnonCloud (even with Tor) are hard-blocked.
    assert_eq!(
        evaluate_zama_egress(
            SecurityProfile::PrivateCloud,
            true,
            true,
            tor,
            ZamaNetwork::Sepolia,
            false
        )
        .code,
        "offline_session_active"
    );
    assert_eq!(
        evaluate_zama_egress(
            SecurityProfile::LocalOnly,
            false,
            true,
            tor,
            ZamaNetwork::Sepolia,
            false
        )
        .code,
        "local_only_profile"
    );
    assert_eq!(
        evaluate_zama_egress(
            SecurityProfile::AnonCloud,
            false,
            true,
            tor,
            ZamaNetwork::Sepolia,
            false
        )
        .code,
        "anon_profile_linkable_activity"
    );

    // Plain socks5:// leaks DNS locally and MUST be rejected; socks5h:// succeeds.
    assert_eq!(
        evaluate_zama_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            Some("socks5://127.0.0.1:9050"),
            ZamaNetwork::Sepolia,
            false
        )
        .code,
        "invalid_tor_proxy"
    );
    assert_eq!(
        evaluate_zama_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            None,
            ZamaNetwork::Sepolia,
            false
        )
        .code,
        "tor_not_running"
    );
    let sep_ok = evaluate_zama_egress(
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        ZamaNetwork::Sepolia,
        false,
    );
    assert!(sep_ok.allowed && sep_ok.use_tor && sep_ok.telemetry_disabled);

    // Mainnet is compile-locked off even when a user relayer key is configured.
    let mainnet = evaluate_zama_egress(
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        ZamaNetwork::EthereumMainnet,
        true,
    );
    assert!(!mainnet.allowed);
    assert_eq!(mainnet.code, "mainnet_not_audited");
}

#[test]
fn zama_endpoint_validation_pins_role_origins_blocks_ssrf_and_strips_telemetry() {
    assert!(
        validate_zama_endpoint_url(
            "https://relayer.testnet.zama.org/v1/input-proof",
            ZamaEndpointRole::RelayerApi,
            false
        )
        .is_ok()
    );
    for bad in [
        "http://relayer.testnet.zama.org",
        "https://127.0.0.1:8545",
        "https://169.254.169.254/latest/meta-data",
        "https://[::ffff:127.0.0.1]/rpc",
        "https://0x7f000001/rpc",
        "https://user:pass@relayer.testnet.zama.org",
    ] {
        assert!(validate_zama_endpoint_url(bad, ZamaEndpointRole::ChainRpc, false).is_err());
    }

    // Pinned per-role origin blocks exfiltration to arbitrary public HTTPS hosts!
    assert!(
        validate_zama_broker_url_for_role(
            "https://relayer.testnet.zama.org/v1/public-decrypt",
            ZamaEndpointRole::RelayerApi,
            "https://relayer.testnet.zama.org",
            false
        )
        .is_ok()
    );
    assert!(
        validate_zama_broker_url_for_role(
            "https://evil.example/steal",
            ZamaEndpointRole::RelayerApi,
            "https://relayer.testnet.zama.org",
            false
        )
        .is_err()
    );

    assert!(is_blocked_zama_telemetry_header("X-Zama-SDK-Version"));
    assert!(is_blocked_zama_telemetry_header("Cookie"));
    assert!(!is_blocked_zama_telemetry_header("content-type"));
}

#[test]
fn zama_registry_rejects_revoked_wrappers_and_serializes_camel_case_variants() {
    let wrapper = "0x1111111111111111111111111111111111111111";
    let (revoked_status, revoked_addr) =
        verify_wrapper_registry_lookup(SEPOLIA_USDC_ADDRESS, false, Some(wrapper)).unwrap();
    assert_eq!(revoked_status, ZamaWrapperVerificationStatus::Revoked);
    assert_eq!(revoked_addr.as_deref(), Some(wrapper));

    let (unreg_status, unreg_addr) = verify_wrapper_registry_lookup(
        SEPOLIA_USDC_ADDRESS,
        true,
        Some("0x0000000000000000000000000000000000000000"),
    )
    .unwrap();
    assert_eq!(unreg_status, ZamaWrapperVerificationStatus::Unregistered);
    assert!(unreg_addr.is_none());

    let (valid_status, _) =
        verify_wrapper_registry_lookup(SEPOLIA_USDC_ADDRESS, true, Some(wrapper)).unwrap();
    assert_eq!(valid_status, ZamaWrapperVerificationStatus::VerifiedValid);
}

#[test]
fn zama_two_phase_approval_binding_detects_policy_drift_and_requires_real_tx_hash() {
    let dir = tempdir().unwrap();
    let now = Utc::now();
    let wrapper = "0x2222222222222222222222222222222222222222";
    let recipient = "0x3333333333333333333333333333333333333333";
    let tor = Some("socks5h://127.0.0.1:9050");
    let principal = Uuid::new_v4();
    let tx_hash_1 = "0x1111111111111111111111111111111111111111111111111111111111111111";
    let tx_hash_2 = "0x2222222222222222222222222222222222222222222222222222222222222222";

    let intent = ZamaApprovalIntent {
        network: ZamaNetwork::Sepolia,
        kind: ZamaOperationKind::ConvertToPublic,
        stage: ApprovalStage::ClaimOrFund,
        wrapper_address: wrapper.into(),
        recipient_or_target: recipient.into(),
        plaintext_amount_atomic: "40000000".into(),
        max_fee_wei: "500000000000000".into(),
        max_cost_micro_usd: 40_000_000,
        currency: "CUSDC".into(),
        prepared_tx_digest:
            "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
    };

    // 1. Fails closed when wrapper is unverified OR PolicyEpochStore is uninitialized.
    assert!(
        prepare_zama_approval_review(
            dir.path(),
            SecurityProfile::PrivateCloud,
            false,
            true,
            tor,
            false,
            &intent,
            None,
            principal,
            "mac-touchid",
            300,
            now
        )
        .is_err()
    );
    persist_verified_wrapper(
        dir.path(),
        ZamaNetwork::Sepolia,
        SEPOLIA_USDC_ADDRESS,
        true,
        Some(wrapper),
        None,
        now,
    )
    .unwrap();
    let no_epoch_err = prepare_zama_approval_review(
        dir.path(),
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        false,
        &intent,
        None,
        principal,
        "mac-touchid",
        300,
        now,
    )
    .unwrap_err();
    assert!(
        no_epoch_err
            .to_string()
            .contains("policy_epoch_uninitialized")
    );

    // 2. Sync live policy, reject non-hex preparedTxDigest & Uuid::nil() principal.
    let _epoch1 = sync_live_policy(dir.path(), false);
    let mut non_hex_intent = intent.clone();
    non_hex_intent.prepared_tx_digest = format!("sha256:{}", "z".repeat(64));
    assert!(
        prepare_zama_approval_review(
            dir.path(),
            SecurityProfile::PrivateCloud,
            false,
            true,
            tor,
            false,
            &non_hex_intent,
            None,
            principal,
            "mac-touchid",
            300,
            now
        )
        .is_err()
    );
    assert!(
        prepare_zama_approval_review(
            dir.path(),
            SecurityProfile::PrivateCloud,
            false,
            true,
            tor,
            false,
            &intent,
            None,
            Uuid::nil(),
            "mac-touchid",
            300,
            now
        )
        .is_err()
    );

    // 3. Phase 1 mints ApprovalBindingV3 bound to live PolicyEpoch.
    let binding = prepare_zama_approval_review(
        dir.path(),
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        false,
        &intent,
        None,
        principal,
        "mac-touchid",
        300,
        now,
    )
    .unwrap();

    // 4. Phase 2 fails closed if broadcastTxHash is missing/invalid (4-state honesty!).
    assert!(
        execute_verified_zama_action(
            dir.path(),
            SecurityProfile::PrivateCloud,
            false,
            true,
            tor,
            false,
            ZamaExecuteRequest {
                binding: binding.clone(),
                intent: intent.clone(),
                asset_symbol: "cUSDC".into(),
                underlying_token: Some(SEPOLIA_USDC_ADDRESS.into()),
                unwrap_request_id: Some("unwrap-req-1".into()),
                burnt_amount_handle: Some("0xhandle-1".into()),
                existing_op_id: None,
                source_proposal_id: None,
                broadcast_tx_hash: "".into(),
                actual_cost_micro_usd: 40_000_000,
            },
            now
        )
        .is_err()
    );

    // 5. Phase 2 succeeds with real broadcastTxHash & persists tx_hash + digest.
    let step1 = execute_verified_zama_action(
        dir.path(),
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        false,
        ZamaExecuteRequest {
            binding: binding.clone(),
            intent: intent.clone(),
            asset_symbol: "cUSDC".into(),
            underlying_token: Some(SEPOLIA_USDC_ADDRESS.into()),
            unwrap_request_id: Some("unwrap-req-1".into()),
            burnt_amount_handle: Some("0xhandle-1".into()),
            existing_op_id: None,
            source_proposal_id: None,
            broadcast_tx_hash: tx_hash_1.into(),
            actual_cost_micro_usd: 40_000_000,
        },
        now,
    )
    .unwrap();
    assert_eq!(
        step1.operation.phase,
        ZamaOperationPhase::WaitingForFinalization
    );
    assert_eq!(step1.operation.tx_hash.as_deref(), Some(tx_hash_1));

    // 6. Duplicate in-flight unwrap_request_id fails closed; reopen marks reconcile.
    let mut dup = step1.operation.clone();
    dup.op_id = "zop-dup".into();
    assert!(record_zama_operation(dir.path(), dup).is_err());
    let mut loaded = load_zama_journal_read_only(dir.path()).unwrap();
    assert_eq!(mark_interrupted_ops_for_reconcile(&mut loaded, now), 1);

    // 7. Policy epoch drift between Phase 1 review and Phase 2 execution fails closed!
    let _epoch2 = sync_live_policy(dir.path(), true);
    let _epoch3 = sync_live_policy(dir.path(), false);
    let drift_err = execute_verified_zama_action(
        dir.path(),
        SecurityProfile::PrivateCloud,
        false,
        true,
        tor,
        false,
        ZamaExecuteRequest {
            binding,
            intent: intent.clone(),
            asset_symbol: "cUSDC".into(),
            underlying_token: Some(SEPOLIA_USDC_ADDRESS.into()),
            unwrap_request_id: Some("unwrap-req-2".into()),
            burnt_amount_handle: None,
            existing_op_id: None,
            source_proposal_id: None,
            broadcast_tx_hash: tx_hash_2.into(),
            actual_cost_micro_usd: 40_000_000,
        },
        now,
    )
    .unwrap_err();
    assert!(drift_err.to_string().contains("policy_epoch_drift"));

    // 8. Step 2 FinalPublish requires fresh Phase 1 binding & valid finalize tx_hash.
    let ready =
        advance_unwrap_to_ready_to_finish(dir.path(), &step1.operation.op_id, "0xhandle-1", now)
            .unwrap();
    assert_eq!(ready.phase, ZamaOperationPhase::ReadyToFinish);
    assert!(
        complete_unwrap_finalization(dir.path(), &step1.operation.op_id, None, false, None, now)
            .is_err()
    );
    let done = complete_unwrap_finalization(
        dir.path(),
        &step1.operation.op_id,
        Some(tx_hash_2),
        false,
        None,
        now,
    )
    .unwrap();
    assert_eq!(done.phase, ZamaOperationPhase::Complete);
    assert_eq!(done.finalize_tx_hash.as_deref(), Some(tx_hash_2));
}

#[test]
fn zama_mcp_and_access_grants_enforce_verified_wrappers_and_onchain_tx_honesty() {
    let dir = tempdir().unwrap();
    let home = tempdir().unwrap();
    let now = Utc::now();
    let wrapper = "0x4444444444444444444444444444444444444444";
    let recipient = "0x5555555555555555555555555555555555555555";
    let _epoch = sync_live_policy(dir.path(), false);

    let desc = domain_mcp_registry()
        .iter()
        .find(|d| d.domain_id == "zama")
        .expect("default build registers zama domain");
    assert!(!desc.remote_safe);
    assert!(!is_registered_remote_safe_tool("cloak_zama_status"));
    assert!(
        all_domain_mcp_tool_definitions()
            .iter()
            .any(|v| v["name"] == "cloak_zama_propose_payment")
    );

    let local_ctx = DomainMcpCallContext {
        caller_label: Some("Claude Code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: Some(9050),
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };

    // Remote MCP forbidden.
    let mut remote_ctx = local_ctx.clone();
    remote_ctx.is_remote = true;
    assert_eq!(
        dispatch_domain_mcp_tool_sync(
            dir.path(),
            home.path(),
            "cloak_zama_status",
            &json!({}),
            &remote_ctx
        )
        .unwrap_err()
        .1,
        "remote_mcp_tool_forbidden"
    );

    // Unverified wrapper blocks cloak_zama_propose_payment fail-closed!
    assert_eq!(
        dispatch_domain_mcp_tool_sync(
            dir.path(),
            home.path(),
            "cloak_zama_propose_payment",
            &json!({
                "assetSymbol": "cUSDC",
                "wrapperAddress": wrapper,
                "recipient": recipient,
                "amountAtomic": "40000000",
                "maxFeeWei": "500000000000000"
            }),
            &local_ctx
        )
        .unwrap_err()
        .1,
        "wrapper_revoked_or_invalid"
    );

    // Balance disclosure fails closed without explicit owner grant; local grant unlocks it.
    assert_eq!(
        dispatch_domain_mcp_tool_sync(
            dir.path(),
            home.path(),
            "cloak_zama_read_balance_status",
            &json!({ "wrapperAddress": wrapper }),
            &local_ctx
        )
        .unwrap_err()
        .1,
        "balance_disclosure_grant_required"
    );
    let grant_res = manage_zama_access_grant(
        dir.path(),
        ZamaAccessGrantRequest {
            action: "grant_agent_balance".into(),
            network: Some("sepolia".into()),
            target_address: None,
            wrapper_address: Some(wrapper.into()),
            label: Some("Claude Code".into()),
            grant_id: None,
            expires_at_unix: Some((now + Duration::minutes(15)).timestamp()),
            allow_wildcard: false,
            allow_unbounded_expiry: false,
            broadcast_tx_hash: None,
        },
        now,
    )
    .unwrap();
    assert!(grant_res["grantId"].as_str().unwrap().starts_with("zbal_"));
    assert_eq!(
        dispatch_domain_mcp_tool_sync(
            dir.path(),
            home.path(),
            "cloak_zama_read_balance_status",
            &json!({ "wrapperAddress": wrapper }),
            &local_ctx
        )
        .unwrap()["disclosureAuthorized"],
        true
    );

    // Onchain operator revoke WITHOUT broadcastTxHash fails closed (never fakes onchain revocation).
    assert_eq!(
        manage_zama_access_grant(
            dir.path(),
            ZamaAccessGrantRequest {
                action: "revoke_operator".into(),
                network: None,
                target_address: None,
                wrapper_address: None,
                label: None,
                grant_id: Some("zop_1".into()),
                expires_at_unix: None,
                allow_wildcard: false,
                allow_unbounded_expiry: false,
                broadcast_tx_hash: None,
            },
            now
        )
        .unwrap_err()
        .code(),
        "onchain_tx_hash_required"
    );

    // Once wrapper is VerifiedValid, agent proposal succeeds and flips Stale under AnonCloud.
    persist_verified_wrapper(
        dir.path(),
        ZamaNetwork::Sepolia,
        SEPOLIA_USDC_ADDRESS,
        true,
        Some(wrapper),
        None,
        now,
    )
    .unwrap();
    let prop_res = dispatch_domain_mcp_tool_sync(
        dir.path(),
        home.path(),
        "cloak_zama_propose_payment",
        &json!({
            "assetSymbol": "cUSDC",
            "wrapperAddress": wrapper,
            "recipient": recipient,
            "amountAtomic": "40000000",
            "maxFeeWei": "500000000000000",
            "rationale": "Pay contractor 40 cUSDC"
        }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(prop_res["signedOrBroadcast"], false);

    let snap_cloud = collect_pending_proposals(dir.path(), SecurityProfile::PrivateCloud, false, 1);
    assert_eq!(
        snap_cloud
            .items
            .iter()
            .find(|i| i.domain_id == "zama")
            .unwrap()
            .status,
        PendingProposalStatus::Pending
    );
    let snap_anon = collect_pending_proposals(dir.path(), SecurityProfile::AnonCloud, false, 1);
    assert_eq!(
        snap_anon
            .items
            .iter()
            .find(|i| i.domain_id == "zama")
            .unwrap()
            .status,
        PendingProposalStatus::Stale
    );

    // Unused helper check to ensure ZamaVerifiedWrapperCache & ZamaOperationRecord stay cleanly typed.
    let _ = (
        ZamaProposalStatus::PendingOwnerApproval,
        std::any::type_name::<ZamaVerifiedWrapperCache>(),
        std::any::type_name::<ZamaOperationRecord>(),
        std::any::type_name::<ZamaAgentBalanceGrant>(),
        std::any::type_name::<OwnerOnlyJournal<ZamaJournal>>(),
    );
}
