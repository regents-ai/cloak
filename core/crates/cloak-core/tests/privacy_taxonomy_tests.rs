use cloak_core::{
    CloudPrivacyTag, PlaintextAccess, ProviderRegistry, RetentionPolicyKind,
    RuntimePrivacyContext, VerificationStatus, provider_matches_tags,
};

#[test]
fn mode_first_taxonomy_prevents_false_unions_and_upstream_leakage() {
    let reg = ProviderRegistry::bundled();
    let mut ctx = RuntimePrivacyContext::default();
    let tax = reg.evaluate_taxonomy(&ctx);
    assert_eq!(tax.tags.len(), 6);
    assert_eq!(tax.providers.len(), 14);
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

    // zkAPI: Unlinkable + AnonNet (never E2EE/Attested/ZDR).
    let zk = modes_of("zkapi");
    assert!(provider_matches_tags(&zk, &[CloudPrivacyTag::Unlinkable, CloudPrivacyTag::AnonNet]));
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

    // Boundless (Tor off), OpenRouter (ZDR off), Prime, DeepInfra, AkashML are Standard.
    for id in ["boundless", "openrouter", "prime_inference", "deepinfra", "akashml"] {
        let m = modes_of(id);
        assert!(provider_matches_tags(&m, &[CloudPrivacyTag::Standard]), "{id} should match Standard");
        assert!(!provider_matches_tags(&m, &[CloudPrivacyTag::Zdr]), "{id} must not claim ZDR by default");
    }
    assert_eq!(reg.get("akashml").unwrap().privacy_matrix.retention_policy.kind, RetentionPolicyKind::TransientWithErrorLogException { days: 30 });

    // Enabling Tor + OpenRouter ZDR + Venice All Tiers dynamically updates enforced tags.
    ctx.tor_running = true;
    ctx.token_tor = true;
    ctx.near_tor = true;
    ctx.openrouter_require_zdr = true;
    ctx.venice_all_tiers = true;
    let live = reg.evaluate_taxonomy(&ctx);
    let live_of = |id: &str| live.providers.iter().find(|p| p.provider_id == id).unwrap().modes.clone();
    assert!(provider_matches_tags(&live_of("boundless"), &[CloudPrivacyTag::AnonNet]));
    assert!(!provider_matches_tags(&live_of("boundless"), &[CloudPrivacyTag::Standard]));
    assert!(provider_matches_tags(&live_of("near"), &[CloudPrivacyTag::E2ee, CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr, CloudPrivacyTag::AnonNet]));
    assert!(provider_matches_tags(&live_of("openrouter"), &[CloudPrivacyTag::Zdr]));
    assert!(provider_matches_tags(&live_of("phala"), &[CloudPrivacyTag::Attested, CloudPrivacyTag::Zdr, CloudPrivacyTag::AnonNet]));
    assert!(provider_matches_tags(&live_of("venice"), &[CloudPrivacyTag::AnonNet, CloudPrivacyTag::Zdr]));
}
