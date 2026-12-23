use cloak_core::{
    CloudPrivacyTag, PlaintextAccess, PlatformKind, ProviderOverlayEntry, ProviderRegistry,
    RetentionPolicyKind, RuntimePrivacyContext, SecurityProfile, SignedCatalogOverlay,
    VerificationStatus, provider_matches_tags, zkapi_supported_on_platform,
};

#[test]
fn mode_first_taxonomy_prevents_false_unions_and_upstream_leakage() {
    let reg = ProviderRegistry::bundled();
    let mut ctx = RuntimePrivacyContext::default();
    let tax = reg.evaluate_taxonomy(&ctx);
    assert_eq!(tax.tags.len(), 6);
    for required in ["zkapi", "near", "orbio", "opengradient", "venice", "surplus", "chutes", "boundless", "engy", "openrouter", "prime_inference", "deepinfra", "akashml", "malibu", "phala", "pearl", "blackthorn", "gray", "dolphin", "fireworks", "lutheos", "morph"] {
        assert!(tax.providers.iter().any(|p| p.provider_id == required), "missing taxonomy provider {required}");
    }
    let modes_of = |id: &str| {
        tax.providers.iter().find(|p| p.provider_id == id).expect(id).modes.clone()
    };

    // Standard is mutually exclusive with all 5 stronger tags within any single mode.
    for p in &tax.providers {
        for m in &p.modes {
            if m.enforced_tags.contains(&CloudPrivacyTag::Standard) {
                assert_eq!(m.enforced_tags.len(), 1, "mode {}::{} mixes Standard with stronger tags", p.provider_id, m.id);
            }
            if !m.runnable {
                assert!(m.enforced_tags.is_empty(), "non-runnable mode {}::{} must have no enforced tags", p.provider_id, m.id);
            }
        }
    }

    // Orbio Incognito (e2ee+attested+zdr) vs Gateway (standard): NEVER union across modes!
    let orbio = modes_of("orbio");
    assert!(provider_matches_tags(&orbio, &[CloudPrivacyTag::E2ee, CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr]));
    assert!(provider_matches_tags(&orbio, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&orbio, &[CloudPrivacyTag::E2ee, CloudPrivacyTag::Standard]));

    // Venice: Private/TEE enforce ZDR only (no attested/e2ee until Cloak verifies them).
    let venice = modes_of("venice");
    assert!(provider_matches_tags(&venice, &[CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&venice, &[CloudPrivacyTag::Attested]));
    assert!(!provider_matches_tags(&venice, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&venice, &[CloudPrivacyTag::Standard])); // venice_all_tiers = false

    // Chutes: Standard HTTPS only until live E2EE session negotiation is wired.
    let chutes = modes_of("chutes");
    assert!(provider_matches_tags(&chutes, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&chutes, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&chutes, &[CloudPrivacyTag::Attested]));
    assert_eq!(reg.get("chutes").unwrap().privacy_matrix.verification_status, VerificationStatus::None);
    assert_eq!(reg.get("chutes").unwrap().privacy_matrix.plaintext_access, PlaintextAccess::ServingHostOnly);

    // OpenGradient strict: OHTTP enforces AnonNet only (proxy forwards plaintext to commercial upstreams; RSA-PSS != local TDX quote).
    let og = modes_of("opengradient");
    assert!(provider_matches_tags(&og, &[CloudPrivacyTag::AnonNet]));
    assert!(!provider_matches_tags(&og, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&og, &[CloudPrivacyTag::Attested]));

    // zkAPI: requires Tor running (not runnable when tor_running = false); never E2EE/Attested/ZDR.
    let zk = modes_of("zkapi");
    assert!(!provider_matches_tags(&zk, &[CloudPrivacyTag::Unlinkable, CloudPrivacyTag::AnonNet]));
    assert!(!provider_matches_tags(&zk, &[CloudPrivacyTag::E2ee]));
    assert!(!provider_matches_tags(&zk, &[CloudPrivacyTag::Zdr]));

    // Engy TOPLOC is NOT Attested; default engy_require_zdr=true enforces ZDR.
    let engy = modes_of("engy");
    assert!(provider_matches_tags(&engy, &[CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&engy, &[CloudPrivacyTag::Attested]));

    // Phala: gateway hardware checked locally + no-retention requested (attested+zdr), never e2ee; Tor off by default.
    let phala = modes_of("phala");
    assert!(provider_matches_tags(&phala, &[CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&phala, &[CloudPrivacyTag::E2ee]) && !provider_matches_tags(&phala, &[CloudPrivacyTag::AnonNet]));

    // Arcium Blackthorn defaults to Direct CVM API (Intel TDX + Blackwell B300 -> Attested + ZDR).
    let bt = modes_of("blackthorn");
    assert!(provider_matches_tags(&bt, &[CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&bt, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&bt, &[CloudPrivacyTag::Unlinkable]));

    // Boundless enforces ZDR by default (zero-data-retention).
    let bl = modes_of("boundless");
    assert!(provider_matches_tags(&bl, &[CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&bl, &[CloudPrivacyTag::Standard]));

    // OpenRouter (ZDR off), Prime, DeepInfra, AkashML, Malibu, Gray are Standard.
    for id in ["openrouter", "prime_inference", "deepinfra", "akashml", "malibu", "gray"] {
        let m = modes_of(id);
        assert!(provider_matches_tags(&m, &[CloudPrivacyTag::Standard]), "{id} should match Standard");
        assert!(!provider_matches_tags(&m, &[CloudPrivacyTag::Zdr]), "{id} must not claim ZDR by default");
    }
    assert_eq!(reg.get("gray").unwrap().privacy_matrix.verification_status, VerificationStatus::ProofReceivedUnverified);
    assert_eq!(reg.get("gray").unwrap().privacy_matrix.plaintext_access, PlaintextAccess::ServingHostOnly);
    assert_eq!(reg.get("akashml").unwrap().privacy_matrix.retention_policy.kind, RetentionPolicyKind::TransientWithErrorLogException { days: 30 });

    // Enabling Tor + OpenRouter ZDR + Venice All Tiers dynamically updates enforced tags.
    ctx.tor_running = true;
    ctx.token_tor = true;
    ctx.near_tor = true;
    ctx.openrouter_require_zdr = true;
    ctx.venice_all_tiers = true;
    let live = reg.evaluate_taxonomy(&ctx);
    let live_of = |id: &str| live.providers.iter().find(|p| p.provider_id == id).unwrap().modes.clone();
    assert!(provider_matches_tags(&live_of("boundless"), &[CloudPrivacyTag::AnonNet, CloudPrivacyTag::Zdr]));
    assert!(!provider_matches_tags(&live_of("boundless"), &[CloudPrivacyTag::Standard]));
    assert!(provider_matches_tags(&live_of("near"), &[CloudPrivacyTag::E2ee, CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr, CloudPrivacyTag::AnonNet]));
    assert!(provider_matches_tags(&live_of("openrouter"), &[CloudPrivacyTag::Zdr]));
    assert!(provider_matches_tags(&live_of("phala"), &[CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr, CloudPrivacyTag::AnonNet]));
    assert!(provider_matches_tags(&live_of("venice"), &[CloudPrivacyTag::AnonNet, CloudPrivacyTag::Zdr]));
    if cfg!(target_os = "macos") {
        assert!(provider_matches_tags(&live_of("zkapi"), &[CloudPrivacyTag::Unlinkable, CloudPrivacyTag::AnonNet]));
    }
    ctx.chutes_e2ee_enabled = true;
    let chutes_e2ee = reg.evaluated_modes_for("chutes", &ctx);
    assert!(chutes_e2ee.iter().all(|m| !m.runnable));
}

#[test]
fn chutes_https_and_zkapi_tor_and_platform_gates_hold() {
    let reg = ProviderRegistry::bundled();
    let mut ctx = RuntimePrivacyContext::default();

    // Chutes Standard HTTPS is supported on all 3 desktop platforms when chutes_e2ee_enabled == false,
    // while Attested E2EE stays non-runnable until live ML-KEM-768 negotiation is wired.
    assert!(reg.get("chutes").unwrap().supported_platforms.macos);
    assert!(reg.get("chutes").unwrap().supported_platforms.linux);
    assert!(reg.get("chutes").unwrap().supported_platforms.windows);
    let chutes_default = reg.evaluated_modes_for("chutes", &ctx);
    let https = chutes_default.iter().find(|m| m.id == "https").expect("chutes https mode");
    let e2ee = chutes_default.iter().find(|m| m.id == "e2ee-tee").expect("chutes e2ee mode");
    assert!(https.runnable && https.enforced_tags == vec![CloudPrivacyTag::Standard]);
    assert!(!e2ee.runnable && e2ee.enforced_tags.is_empty());
    assert!(e2ee.upstream_tags.contains(&CloudPrivacyTag::E2ee) && e2ee.upstream_tags.contains(&CloudPrivacyTag::Attested));

    // Enabling chutes_e2ee_enabled blocks Standard HTTPS (zero silent downgrade) and leaves no runnable modes.
    ctx.chutes_e2ee_enabled = true;
    let chutes_blocked = reg.evaluated_modes_for("chutes", &ctx);
    assert!(chutes_blocked.iter().all(|m| !m.runnable && m.enforced_tags.is_empty()));
    assert!(!provider_matches_tags(&chutes_blocked, &[CloudPrivacyTag::Standard]));
    assert!(!provider_matches_tags(&chutes_blocked, &[CloudPrivacyTag::E2ee]));

    // zkAPI is blocked whenever tor_running == false, and strictly platform-gated when tor_running == true.
    assert!(zkapi_supported_on_platform(PlatformKind::Macos));
    assert!(!zkapi_supported_on_platform(PlatformKind::Windows));
    assert!(!zkapi_supported_on_platform(PlatformKind::Linux));

    ctx.tor_running = false;
    let zk_no_tor = reg.evaluated_modes_for("zkapi", &ctx);
    assert!(zk_no_tor.iter().all(|m| !m.runnable && m.enforced_tags.is_empty()));
    assert!(!provider_matches_tags(&zk_no_tor, &[CloudPrivacyTag::Unlinkable]));
    assert!(!provider_matches_tags(&zk_no_tor, &[CloudPrivacyTag::AnonNet]));

    ctx.tor_running = true;
    let zk_tor = reg.evaluated_modes_for("zkapi", &ctx);
    let anon = zk_tor.iter().find(|m| m.id == "anon").expect("zkapi anon mode");
    let platform_supported = zkapi_supported_on_platform(PlatformKind::current());
    assert_eq!(anon.runnable, platform_supported);
    if platform_supported {
        assert_eq!(anon.enforced_tags, vec![CloudPrivacyTag::Unlinkable, CloudPrivacyTag::AnonNet]);
        assert!(!provider_matches_tags(&zk_tor, &[CloudPrivacyTag::E2ee]));
        assert!(!provider_matches_tags(&zk_tor, &[CloudPrivacyTag::Standard]));
    } else {
        assert!(anon.enforced_tags.is_empty());
    }
}

#[test]
fn validate_url_enforces_path_boundaries_and_overlay_persists_narrowing() {
    let mut reg = ProviderRegistry::bundled().clone();

    // Path prefix boundary: `/v1/models` must accept `/v1/models` and `/v1/models/...`, never `/v1/models_evil`.
    assert!(reg.validate_url("phala", "https://inference.phala.com/v1/models").is_ok());
    assert!(reg.validate_url("phala", "https://inference.phala.com/v1/models/qwen").is_ok());
    assert!(reg.validate_url("phala", "https://inference.phala.com/v1/models_evil").is_err());

    // Validated overlay narrowing persists `allowed_origins` and raised `required_profile`.
    let overlay = SignedCatalogOverlay {
        catalog_revision: "2026-12-13.1".into(),
        providers: vec![
            ProviderOverlayEntry {
                id: "orbio_incognito".into(),
                display_name: None,
                allowed_origins: Some(vec!["https://api.orbio.so".into()]),
                required_profile: None,
                capabilities: None,
                privacy_matrix: None,
            },
            ProviderOverlayEntry {
                id: "zkapi".into(),
                display_name: None,
                allowed_origins: None,
                required_profile: Some(SecurityProfile::PrivateCloud),
                capabilities: None,
                privacy_matrix: None,
            },
        ],
    };
    reg.apply_overlay(&overlay).expect("valid narrowing overlay should apply");
    assert_eq!(reg.get("orbio_incognito").unwrap().allowed_origins, vec!["https://api.orbio.so"]);
    assert!(reg.validate_url("orbio_incognito", "https://www.orbio.so/api/v1/models").is_err());
    assert_eq!(reg.get("zkapi").unwrap().required_profile, SecurityProfile::PrivateCloud);
}

#[test]
fn provider_catalog_platform_flags_and_streaming_match_runtime_gates() {
    let reg = ProviderRegistry::bundled();
    let zk = reg.get("zkapi").expect("zkapi provider");
    assert_eq!(zk.supported_platforms.macos, zkapi_supported_on_platform(PlatformKind::Macos));
    assert_eq!(zk.supported_platforms.windows, zkapi_supported_on_platform(PlatformKind::Windows));
    assert_eq!(zk.supported_platforms.linux, zkapi_supported_on_platform(PlatformKind::Linux));

    let chutes = reg.get("chutes").expect("chutes provider");
    assert!(chutes.supported_platforms.macos && chutes.supported_platforms.linux && chutes.supported_platforms.windows);
    let mut ctx = RuntimePrivacyContext::default();
    let e2ee = reg.evaluated_modes_for("chutes", &ctx).into_iter().find(|m| m.id == "e2ee-tee").expect("e2ee mode");
    assert!(!e2ee.runnable && e2ee.enforced_tags.is_empty());
    ctx.chutes_e2ee_enabled = true;
    assert!(reg.evaluated_modes_for("chutes", &ctx).iter().all(|m| !m.runnable));

    let near = reg.get("near").expect("near provider");
    assert!(near.capabilities.streaming, "NEAR AI supports E2EE v4 authenticated SSE streaming");
    let near_mode = reg.evaluated_modes_for("near", &RuntimePrivacyContext::default()).into_iter().find(|m| m.id == "confidential").expect("near confidential mode");
    assert!(near_mode.label.contains("E2EE v4"), "NEAR mode label should reflect E2EE v4: {}", near_mode.label);

    let surplus = reg.get("surplus").expect("surplus provider");
    assert!(surplus.capabilities.streaming, "Surplus CloakDoor supports incremental SSE streaming");
}
