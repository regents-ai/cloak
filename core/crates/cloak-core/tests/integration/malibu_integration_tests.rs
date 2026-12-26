//! Integration tests for Malibu Cloud (`api.malibu.tech`) + Work (`malibu_host`)
//! registration, honest privacy/verification disclosures, fail-closed posture gates,
//! and generic `app_platform` MCP + `OwnerOnlyJournal` + `UnifiedProposalQueue` reuse.

use cloak_core::{
    CloudPrivacyTag, DomainMcpCallContext, DoorRoute, MalibuHostJournal, MalibuHostProposal,
    OwnerOnlyJournal, PendingProposalStatus, PlaintextAccess, ProviderId, ProviderRegistry,
    RuntimePrivacyContext, SecurityProfile, VerificationStatus, all_domain_mcp_tool_definitions,
    collect_pending_proposals, dispatch_domain_mcp_tool_sync, domain_mcp_registry,
    provider_matches_tags,
};
use serde_json::json;

#[test]
fn malibu_provider_origin_allowlist_and_honest_privacy_matrix() {
    let reg = ProviderRegistry::bundled();
    let def = reg.get("malibu").expect("malibu provider definition");
    assert_eq!(def.door_route, Some(DoorRoute::Malibu));
    assert_eq!(def.required_profile, SecurityProfile::PrivateCloud);
    assert_eq!(
        def.privacy_matrix.plaintext_access,
        PlaintextAccess::GatewayAndServingHost
    );
    assert_eq!(
        def.privacy_matrix.verification_status,
        VerificationStatus::None
    );
    assert_eq!(ProviderId::parse("malibu"), ProviderId::Malibu);
    assert_eq!(
        ProviderId::from_route(DoorRoute::Malibu),
        ProviderId::Malibu
    );

    // Allowed paths on pinned origin pass; path prefix smuggling & foreign origins fail closed.
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/v1/models")
            .is_ok()
    );
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/v1/chat/completions")
            .is_ok()
    );
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/v1/status")
            .is_ok()
    );
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/v1/stats/models")
            .is_ok()
    );
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/v1/models_evil")
            .is_err()
    );
    assert!(
        reg.validate_url("malibu", "https://evil.malibu.tech/v1/models")
            .is_err()
    );
    assert!(
        reg.validate_url("malibu", "https://api.malibu.tech/auth/github/start")
            .is_err()
    );

    // Posture gates: blocked in LocalOnly and AnonCloud, allowed in PrivateCloud.
    assert!(!SecurityProfile::LocalOnly.allows_route(DoorRoute::Malibu));
    assert!(!SecurityProfile::AnonCloud.allows_route(DoorRoute::Malibu));
    assert!(SecurityProfile::PrivateCloud.allows_route(DoorRoute::Malibu));

    // Taxonomy honesty: Standard only, never Attested / E2ee / Zdr.
    let modes = reg.evaluated_modes_for("malibu", &RuntimePrivacyContext::default());
    assert!(provider_matches_tags(&modes, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::Attested]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&modes, &[CloudPrivacyTag::Zdr]));
}

#[test]
fn malibu_app_platform_mcp_tools_and_proposal_queue_fail_closed() {
    assert!(domain_mcp_registry().iter().any(|d| d.domain_id == "malibu"
        && d.posture_support == "privateCloudOnly"
        && !d.remote_safe));
    let defs = all_domain_mcp_tool_definitions();
    assert!(defs.iter().any(|t| t["name"] == "cloak_malibu_describe"));
    assert!(defs.iter().any(|t| t["name"] == "cloak_malibu_host_status"));
    assert!(defs.iter().any(|t| t["name"] == "cloak_malibu_pool_status"));
    assert!(
        defs.iter()
            .any(|t| t["name"] == "cloak_malibu_agent_route_plan")
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let home_dir = tmp.path().join("home");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&home_dir).unwrap();

    // Remote MCP calls are hard-forbidden for Malibu domain (remote_safe = false).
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
        "cloak_malibu_describe",
        &json!({}),
        &remote_ctx,
    )
    .unwrap_err();
    assert_eq!(remote_err.0, 403);
    assert_eq!(remote_err.1, "remote_mcp_tool_forbidden");

    // Local call under AnonCloud reports egress blocked fail-closed (never allows host egress under Tor-only).
    let anon_ctx = DomainMcpCallContext {
        caller_label: Some("local-agent".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::AnonCloud),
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
        "cloak_malibu_describe",
        &json!({}),
        &anon_ctx,
    )
    .unwrap();
    assert_eq!(desc["egress"]["allowed"], json!(false));
    assert_eq!(desc["egress"]["code"], json!("profile_blocked"));

    // Clean read-only host status NEVER creates malibu/journal.json on disk.
    let status = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_host_status",
        &json!({}),
        &anon_ctx,
    )
    .unwrap();
    assert_eq!(status["localHost"]["homeCliBinaryPresent"], json!(false));
    assert_eq!(status["localHost"]["installManifestPresent"], json!(false));
    assert!(!data_dir.join("malibu").join("journal.json").exists());

    // Canonical MalibuAI/malibu-apple install path (~/macprovider/macprovider-cli) is detected when regular file.
    let canonical_dir = home_dir.join("macprovider");
    std::fs::create_dir_all(&canonical_dir).unwrap();
    let canonical_cli = canonical_dir.join("macprovider-cli");
    std::fs::write(&canonical_cli, b"#!/bin/sh\n").unwrap();
    let status_with_cli = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_host_status",
        &json!({}),
        &anon_ctx,
    )
    .unwrap();
    assert_eq!(
        status_with_cli["localHost"]["homeCliBinaryPresent"],
        json!(true)
    );
    assert_eq!(
        status_with_cli["localHost"]["cliBinaryPresent"],
        json!(true)
    );
    std::fs::remove_file(&canonical_cli).unwrap();

    // Verified installer proposal stored via OwnerOnlyJournal flows into collect_pending_proposals
    // and marks Stale whenever posture is not PrivateCloud or offline is enforced.
    let journal =
        OwnerOnlyJournal::<MalibuHostJournal>::new(data_dir.join("malibu").join("journal.json"));
    journal
        .mutate(|j| {
            j.schema_version = 1;
            j.proposals.push(MalibuHostProposal {
                id: "malibu-install-1".into(),
                kind: "install".into(),
                title: "Run verified Malibu host installer".into(),
                exact_effect: "Execute SHA-256 verified install.sh after dry-run review.".into(),
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
                proposed_by: "Malibu Workbench".into(),
                status: "pending".into(),
                created_at: "2026-12-13T21:00:00Z".into(),
                policy_epoch: 7,
            });
            Ok(())
        })
        .unwrap();

    let snap_anon = collect_pending_proposals(&data_dir, SecurityProfile::AnonCloud, false, 7);
    let item_anon = snap_anon
        .items
        .iter()
        .find(|i| i.id == "malibu-install-1")
        .expect("malibu proposal");
    assert_eq!(item_anon.status, PendingProposalStatus::Stale);

    let snap_cloud = collect_pending_proposals(&data_dir, SecurityProfile::PrivateCloud, false, 7);
    let item_cloud = snap_cloud
        .items
        .iter()
        .find(|i| i.id == "malibu-install-1")
        .expect("malibu proposal");
    assert_eq!(item_cloud.status, PendingProposalStatus::Pending);

    // Epoch drift marks proposal Stale even in PrivateCloud.
    let snap_drift = collect_pending_proposals(&data_dir, SecurityProfile::PrivateCloud, false, 8);
    let item_drift = snap_drift
        .items
        .iter()
        .find(|i| i.id == "malibu-install-1")
        .expect("malibu proposal");
    assert_eq!(item_drift.status, PendingProposalStatus::Stale);

    // Malibu-specific credential prefixes (synthetic) are blocked fail-closed from MCP inputs.
    let secret_err = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_describe",
        &json!({ "note": "MAL1-S-k1-example-TEST0000000000000000000000" }),
        &anon_ctx,
    )
    .unwrap_err();
    assert_eq!(secret_err.0, 400);
    assert_eq!(secret_err.1, "disclosure_guard_blocked");

    // cloak_malibu_pool_status reads cached snapshot side-effect-free and blocks remote MCP.
    let pool_empty = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_pool_status",
        &json!({}),
        &anon_ctx,
    )
    .unwrap();
    assert_eq!(pool_empty["cachedSnapshotPresent"], json!(false));
    assert!(!data_dir.join("malibu").join("pool_cache.json").exists());
    assert_eq!(
        pool_empty["clientPlatforms"],
        json!(["macos", "windows", "linux"])
    );
    assert_eq!(
        pool_empty["hostingPlatforms"],
        json!(["macos-apple-silicon"])
    );

    // cloak_malibu_agent_route_plan blocks raw mp_ keys and builds a 127.0.0.1:8742 recipe.
    let key_err = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_agent_route_plan",
        &json!({ "model": "mp_secret_should_never_pass" }),
        &anon_ctx,
    )
    .unwrap_err();
    assert_eq!(key_err.0, 400);
    assert_eq!(key_err.1, "disclosure_guard_blocked");

    let cloud_ctx = DomainMcpCallContext {
        security_profile: Some(SecurityProfile::PrivateCloud),
        ..anon_ctx.clone()
    };
    let plan = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_agent_route_plan",
        &json!({ "model": "glm-5.3-flash-uncensored", "harness": "codex", "doorPort": 8742 }),
        &cloud_ctx,
    )
    .unwrap();
    assert_eq!(plan["plan"]["allowedByPosture"], json!(true));
    assert_eq!(plan["plan"]["privacyShieldEnabled"], json!(null));
    assert_eq!(plan["plan"]["apiKeyConfigured"], json!(null));
    assert_eq!(
        plan["plan"]["cloakBaseUrl"],
        json!("http://127.0.0.1:8742/v1")
    );
    assert_eq!(plan["plan"]["recipes"][0]["id"], json!("codex"));

    let injected = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_agent_route_plan",
        &json!({ "model": "bad\"$(id)`id`\n" }),
        &cloud_ctx,
    )
    .unwrap();
    assert_eq!(
        injected["plan"]["modelId"],
        json!("glm-5.3-flash-uncensored")
    );

    let remote_pool_err = dispatch_domain_mcp_tool_sync(
        &data_dir,
        &home_dir,
        "cloak_malibu_pool_status",
        &json!({}),
        &remote_ctx,
    )
    .unwrap_err();
    assert_eq!(remote_pool_err.0, 403);
    assert_eq!(remote_pool_err.1, "remote_mcp_tool_forbidden");
}
