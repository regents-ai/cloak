//! Integration tests for MegaETH Gray.ai Cloud (`api.gray.ai` / `gray.ai`) + Work (`gray_provider`)
//! registration, honest privacy/verification disclosures, posture gates, Standard v2.9 pre-flight
//! validator, and local-only read-only `app_platform` MCP tools.

use cloak_core::{
    CloudPrivacyTag, DomainMcpCallContext, DoorRoute, GrayEndpointValidationInput,
    GrayProviderAuthHeader, GrayProviderProtocol, GrayRoutingHeaderConfig, GrayRoutingMode,
    PlaintextAccess, ProviderId, ProviderRegistry, RuntimePrivacyContext, SecurityProfile,
    VerificationStatus, all_domain_mcp_tool_definitions, dispatch_domain_mcp_tool_sync,
    domain_mcp_registry, max_supplier_microusd_per_million, provider_matches_tags,
    validate_gray_provider_endpoint,
};
use serde_json::json;

#[test]
fn gray_provider_origin_allowlist_and_honest_privacy_matrix() {
    let reg = ProviderRegistry::bundled();
    let def = reg.get("gray").expect("gray provider definition");
    assert_eq!(def.door_route, Some(DoorRoute::Gray));
    assert_eq!(def.required_profile, SecurityProfile::PrivateCloud);
    assert_eq!(
        def.privacy_matrix.plaintext_access,
        PlaintextAccess::ServingHostOnly
    );
    assert_eq!(
        def.privacy_matrix.verification_status,
        VerificationStatus::ProofReceivedUnverified
    );
    assert_eq!(ProviderId::parse("gray"), ProviderId::Gray);
    assert_eq!(ProviderId::from_route(DoorRoute::Gray), ProviderId::Gray);

    // Pinned origins & paths pass; foreign origins and path prefix smuggling are blocked.
    assert!(
        reg.validate_url("gray", "https://api.gray.ai/v1/models")
            .is_ok()
    );
    assert!(
        reg.validate_url("gray", "https://api.gray.ai/v1/chat/completions")
            .is_ok()
    );
    assert!(
        reg.validate_url("gray", "https://api.gray.ai/v1/key")
            .is_ok()
    );
    assert!(
        reg.validate_url("gray", "https://gray.ai/api/v1/catalog")
            .is_ok()
    );
    assert!(
        reg.validate_url("gray", "https://gray.ai/api/v1/incidents")
            .is_ok()
    );
    assert!(
        reg.validate_url("gray", "https://api.gray.ai/v1/models_evil")
            .is_err()
    );
    assert!(
        reg.validate_url("gray", "https://evil.gray.ai/v1/models")
            .is_err()
    );
    assert!(
        reg.validate_url("gray", "http://api.gray.ai/v1/models")
            .is_err()
    );

    // Posture gates: blocked in LocalOnly and AnonCloud, allowed in PrivateCloud.
    assert!(!SecurityProfile::LocalOnly.allows_route(DoorRoute::Gray));
    assert!(!SecurityProfile::AnonCloud.allows_route(DoorRoute::Gray));
    assert!(SecurityProfile::PrivateCloud.allows_route(DoorRoute::Gray));

    // Taxonomy honesty: never claims inline-verified Attested or Zdr locally.
    let modes = reg.evaluated_modes_for("gray", &RuntimePrivacyContext::default());
    assert!(provider_matches_tags(&modes, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::Attested]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::Zdr]));
}

#[test]
fn gray_mcp_tools_enforce_local_only_posture_and_secret_disclosure_guards() {
    assert!(domain_mcp_registry().iter().any(|d| d.domain_id == "gray"
        && d.posture_support == "privateCloudOnly"
        && !d.remote_safe));
    let defs = all_domain_mcp_tool_definitions();
    for expected in [
        "cloak_gray_describe",
        "cloak_gray_catalog_status",
        "cloak_gray_validate_provider_endpoint",
        "cloak_gray_agent_route_plan",
    ] {
        assert!(
            defs.iter().any(|t| t["name"] == expected),
            "missing MCP tool {expected}"
        );
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let home_dir = tmp.path().join("home");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&home_dir).unwrap();

    // Remote MCP calls are hard-forbidden for Gray domain.
    let remote_ctx = DomainMcpCallContext {
        caller_label: Some("remote-agent".into()),
        is_remote: true,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };
    let remote_err = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_describe",
        &json!({}),
        &remote_ctx,
    )
    .unwrap_err();
    assert_eq!(remote_err.0, 403);
    assert_eq!(remote_err.1, "remote_mcp_tool_forbidden");

    // Local call under LocalOnly reports egress blocked and creates zero disk files.
    let local_ctx = DomainMcpCallContext {
        caller_label: Some("local-agent".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::LocalOnly),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };
    let desc = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_describe",
        &json!({}),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(desc["egress"]["allowed"], json!(false));
    assert_eq!(desc["megaethChainId"], json!(4326));
    assert!(!data_dir.join("gray").exists());

    // Catalog status read is strictly side-effect free when cache is absent.
    let status = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_catalog_status",
        &json!({}),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(status["cached"], json!(false));
    assert!(!data_dir.join("gray").exists());

    // Validator tool runs offline and blocks pasted secrets with 400 disclosure_guard_blocked.
    let valid = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_validate_provider_endpoint",
        &json!({
            "baseUrl": "https://inference.acme.org/v1",
            "protocol": "open_ai_chat",
            "authHeader": "authorization"
        }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(valid["report"]["readyToConnect"], json!(true));

    let secret_err = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_validate_provider_endpoint",
        &json!({
            "baseUrl": "https://api.acme.org/?key=gray_key_secret1234567890",
            "protocol": "open_ai_chat",
            "authHeader": "authorization"
        }),
        &local_ctx,
    )
    .unwrap_err();
    assert_eq!(secret_err.0, 400);
    assert_eq!(secret_err.1, "disclosure_guard_blocked");

    // Agent route plan returns secret-free Cloak Incognito recipes.
    let plan = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_gray_agent_route_plan",
        &json!({ "model": "deepseek/deepseek-v4.1-flash" }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(
        plan["plan"]["cloakBaseUrl"],
        json!("http://127.0.0.1:8742/v1")
    );
    assert!(
        !plan["plan"]["envSnippet"]
            .as_str()
            .unwrap()
            .contains("gray_key_")
    );
}

#[test]
fn gray_direct_api_standard_validator_and_fee_math_are_exact() {
    assert_eq!(max_supplier_microusd_per_million(1_050_000), 1_000_000);
    assert_eq!(max_supplier_microusd_per_million(105_000), 100_000);

    // Rejects IP address & non-443 ports per Standard v2.9 Clauses 1.2/9.3 and 1.5/9.2.
    let ip_res = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
        base_url: "https://203.0.113.10:8443/v1".into(),
        protocol: GrayProviderProtocol::OpenAiChat,
        auth_header: GrayProviderAuthHeader::AuthorizationBearer,
        ..Default::default()
    });
    assert!(!ip_res.ready_to_connect);
    assert!(
        ip_res
            .checks
            .iter()
            .any(|c| c.clause == "1.2/9.3" && !c.passed)
    );
    assert!(
        ip_res
            .checks
            .iter()
            .any(|c| c.clause == "1.5/9.2" && !c.passed)
    );

    // Bedrock ARN auto-fills commercial Region endpoint and passes.
    let arn = "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/abc123";
    let bedrock = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
        base_url: arn.into(),
        protocol: GrayProviderProtocol::AwsBedrock,
        auth_header: GrayProviderAuthHeader::AuthorizationBearer,
        ..Default::default()
    });
    assert!(bedrock.ready_to_connect, "{:?}", bedrock.blocking_issues);
    assert!(bedrock.is_bedrock);

    // Routing header rejects invalid pin ref cleanly.
    let bad_cfg = GrayRoutingHeaderConfig {
        mode: GrayRoutingMode::Standard,
        trusted_hosts: true,
        exclude_relay_changes: false,
        only_refs: vec!["not-hex".into()],
        ..Default::default()
    };
    assert!(bad_cfg.build_header_json().is_err());
}
