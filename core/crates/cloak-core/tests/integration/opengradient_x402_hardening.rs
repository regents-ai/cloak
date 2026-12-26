use cloak_core::{
    opengradient::{
        opg_decimal_to_wei_string, opg_decimal_to_wei_string_allowing_zero,
        service::validate_x402_spend_policy,
        x402::{
            build_pinned_tee_http_client, classify_tx_receipt_status,
            encode_opg_permit2_approve_calldata,
        },
    },
    spend_guard::{PaymentNetworkId, SpendPolicy},
};

#[test]
fn opg_permit2_revoke_zero_pinned_tor_isolation_and_spend_policy_hold() {
    assert_eq!(opg_decimal_to_wei_string_allowing_zero("0").unwrap(), "0");
    assert_eq!(opg_decimal_to_wei_string_allowing_zero("0.0").unwrap(), "0");
    assert!(
        opg_decimal_to_wei_string("0").is_err()
            && opg_decimal_to_wei_string_allowing_zero("-1").is_err()
    );
    let revoke_data = encode_opg_permit2_approve_calldata("0").expect("zero revoke encodes");
    assert_eq!(revoke_data.len(), 68);
    assert_eq!(&revoke_data[36..], &[0u8; 32]);
    assert!(build_pinned_tee_http_client(&[1, 2, 3], Some("http://127.0.0.1:8080"), true).is_err());
    assert!(
        build_pinned_tee_http_client(&[1, 2, 3], Some("socks5h://127.0.0.1:9050"), true).is_ok()
    );
    let recipient = "0x1111111111111111111111111111111111111111";
    let mut pol = SpendPolicy::enabled_defaults();
    assert!(validate_x402_spend_policy(&pol, recipient).is_ok());
    pol.allowed_networks.remove(&PaymentNetworkId::Base);
    assert!(validate_x402_spend_policy(&pol, recipient).is_err());
    pol.allowed_networks.insert(PaymentNetworkId::Base);
    pol.allowed_recipients
        .insert("0x2222222222222222222222222222222222222222".into());
    assert!(validate_x402_spend_policy(&pol, recipient).is_err());
    pol.allowed_recipients.insert(recipient.to_uppercase());
    assert!(validate_x402_spend_policy(&pol, recipient).is_ok());
    pol.per_call_limit_micro_usd = 0;
    assert!(validate_x402_spend_policy(&pol, recipient).is_err());
}

#[test]
fn classify_tx_receipt_status_distinguishes_pending_success_and_revert() {
    use serde_json::{Value, json};
    assert_eq!(classify_tx_receipt_status(&Value::Null), None);
    assert_eq!(classify_tx_receipt_status(&json!({})), None);
    assert_eq!(classify_tx_receipt_status(&json!("0x1")), None);
    assert_eq!(
        classify_tx_receipt_status(&json!({ "status": "0x1" })),
        Some(true)
    );
    assert_eq!(
        classify_tx_receipt_status(&json!({ "status": "0X1" })),
        Some(true)
    );
    assert_eq!(
        classify_tx_receipt_status(&json!({ "status": "1" })),
        Some(true)
    );
    assert_eq!(
        classify_tx_receipt_status(&json!({ "status": "0x0" })),
        Some(false)
    );
    assert_eq!(
        classify_tx_receipt_status(&json!({ "status": "0" })),
        Some(false)
    );
}

#[test]
fn opengradient_upstream_error_url_allowlists_and_service_guards_hold() {
    use cloak_core::{
        opengradient::{
            OpenGradientAuthKind, OpenGradientError, OpenGradientSettlementMode,
            service::OpenGradientService, validate_opengradient_relay_url,
            validate_registry_rpc_url, validate_supabase_url, validate_tee_endpoint_url,
        },
        security_profile::SecurityProfile,
    };
    use serde_json::json;

    let up = OpenGradientError::upstream(502, "tee_stream_error", "bad stream");
    assert_eq!(up.http_status(), 502);
    assert_eq!(up.code(), "opengradient_upstream_error");
    assert!(!up.is_definite_pre_dispatch());

    // Relay, registry, Supabase, and TEE endpoint allowlists reject downgrade/SSRF/traversal.
    assert!(validate_opengradient_relay_url("https://chat-api.memchat.io/api/v1/developer/ohttp").is_ok());
    assert!(validate_opengradient_relay_url("https://chat-api.opengradient.ai/api/v1/chat/ohttp").is_ok());
    for bad_relay in [
        "http://chat-api.memchat.io/api/v1/developer/ohttp",
        "https://user:pass@chat-api.memchat.io/api/v1/developer/ohttp",
        "https://chat-api.memchat.io/api/v1/developer/ohttp#frag",
        "https://chat-api.memchat.io/api/v1/../developer/ohttp",
        "https://chat-api.memchat.io/api/v1/other",
        "https://evil.example/api/v1/developer/ohttp",
    ] {
        assert!(validate_opengradient_relay_url(bad_relay).is_err(), "must reject relay {bad_relay}");
    }

    assert!(validate_registry_rpc_url("https://ogevmdevnet.opengradient.ai").is_ok());
    assert!(validate_registry_rpc_url("http://ogevmdevnet.opengradient.ai").is_err());
    assert!(validate_registry_rpc_url("https://evil.example").is_err());

    assert!(validate_supabase_url("https://demo.supabase.co").is_ok());
    for bad_sb in [
        "https://127.0.0.1",
        "https://demo.supabase.co?x=1",
        "https://demo.supabase.co#f",
        "https://evil.example",
    ] {
        assert!(validate_supabase_url(bad_sb).is_err(), "must reject supabase {bad_sb}");
    }

    assert!(validate_tee_endpoint_url("https://tee-1.opengradient.ai").is_ok());
    for bad_tee in [
        "http://tee-1.opengradient.ai",
        "https://localhost:443",
        "https://node.local",
        "https://svc.internal",
        "https://127.0.0.1:443",
        "https://10.0.0.1:443",
        "https://[::ffff:127.0.0.1]:443",
    ] {
        assert!(validate_tee_endpoint_url(bad_tee).is_err(), "must reject TEE {bad_tee}");
    }

    // Service profile gating, settlement default, PCR pin validation, and CLI-auth guards.
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = OpenGradientService::new(dir.path().to_path_buf(), None);
    assert!(!svc.suite_status(SecurityProfile::LocalOnly, None).allowed_in_current_profile);
    assert!(!svc.suite_status(SecurityProfile::AnonCloud, None).allowed_in_current_profile);
    let st = svc.suite_status(SecurityProfile::PrivateCloud, None);
    assert!(st.allowed_in_current_profile);
    assert_eq!(st.settlement_mode, OpenGradientSettlementMode::Private);
    assert_eq!(st.auth_kind, OpenGradientAuthKind::None);

    assert!(svc.set_pcr_pin(Some("0x1234".into())).is_err());
    let pin = format!("0x{}", "cd".repeat(32));
    assert_eq!(svc.set_pcr_pin(Some(pin.clone())).unwrap().expected_pcr_hash, Some(pin));
    assert_eq!(svc.set_pcr_pin(None).unwrap().expected_pcr_hash, None);

    assert!(svc.ingest_cli_auth_bundle(&json!({
        "type": "opengradient-cli-auth",
        "access_token": "tok",
        "config": { "chat_api_base_url": "https://evil.example" }
    })).is_err());
    svc.ingest_cli_auth_bundle(&json!({
        "type": "opengradient-cli-auth",
        "access_token": "tok_ok",
        "user": { "email": "audit@example.com" },
        "config": { "supabase_url": "https://demo.supabase.co" }
    })).unwrap();
    assert_eq!(svc.suite_status(SecurityProfile::PrivateCloud, None).auth_kind, OpenGradientAuthKind::ChatSession);
    svc.disconnect().unwrap();
    assert_eq!(svc.suite_status(SecurityProfile::PrivateCloud, None).auth_kind, OpenGradientAuthKind::None);
}

#[tokio::test]
async fn opengradient_fail_closed_dispatch_blocks_untrusted_via_tor_and_wallet_overrides() {
    use cloak_core::{
        opengradient::{
            OpenGradientError,
            service::{OpenGradientDispatchCtx, OpenGradientService},
        },
        security_profile::SecurityProfile,
    };
    use serde_json::json;

    let dir = tempfile::tempdir().expect("tempdir");
    let svc = OpenGradientService::new(dir.path().to_path_buf(), None);
    let pol = SpendPolicy::enabled_defaults();
    let ctx = OpenGradientDispatchCtx::fail_closed(
        SecurityProfile::PrivateCloud,
        true,
        None,
        None,
        &pol,
        None,
    );

    let tor_err = svc
        .dispatch_shared_action("list_active_tees", &json!({ "viaTor": false }), &ctx)
        .await
        .unwrap_err();
    assert!(matches!(tor_err, OpenGradientError::TorNotQualified(_)));

    let wallet_err = svc
        .dispatch_shared_action(
            "opg_approve_permit2",
            &json!({
                "address": "0x1111111111111111111111111111111111111111",
                "privateKeyHex": "0x1111111111111111111111111111111111111111111111111111111111111111",
                "opgCap": "1.0"
            }),
            &ctx,
        )
        .await
        .unwrap_err();
    assert!(matches!(wallet_err, OpenGradientError::WalletMissing));
}
