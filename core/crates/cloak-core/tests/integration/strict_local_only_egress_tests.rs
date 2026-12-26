//! Integration tests for strict `SecurityProfile::LocalOnly` zero external egress.

use cloak_core::{
    ModelTransferSource, NetworkPolicyVerdict, SecurityProfile, check_model_transfer_allowed,
    check_provisioning_allowed, evaluate_network_policy_verdict_with_grants,
};

#[test]
fn local_only_denies_all_external_provisioning_and_transfers_fail_closed() {
    for offline in [false, true] {
        let err = check_provisioning_allowed(
            SecurityProfile::LocalOnly,
            offline,
            "Hugging Face model download",
        )
        .expect_err("LocalOnly must deny Hugging Face provisioning fail-closed");
        assert!(
            err.contains("Local only") || err.contains("Offline Session"),
            "unexpected refusal message: {err}"
        );

        assert!(
            check_model_transfer_allowed(
                SecurityProfile::LocalOnly,
                offline,
                ModelTransferSource::HttpsProvisioning,
                "Model download",
            )
            .is_err()
        );
        assert!(
            check_model_transfer_allowed(
                SecurityProfile::LocalOnly,
                offline,
                ModelTransferSource::P2pDownload,
                "P2P download",
            )
            .is_err()
        );
        assert!(
            check_model_transfer_allowed(
                SecurityProfile::LocalOnly,
                offline,
                ModelTransferSource::LocalImport,
                "Local import",
            )
            .is_ok(),
            "Local file import must remain allowed in LocalOnly"
        );
    }

    // AnonCloud blocks direct HTTPS provisioning; PrivateCloud allows when online.
    assert!(
        check_provisioning_allowed(SecurityProfile::AnonCloud, false, "Model download").is_err()
    );
    assert!(
        check_provisioning_allowed(SecurityProfile::PrivateCloud, true, "Model download").is_err()
    );
    assert!(
        check_provisioning_allowed(SecurityProfile::PrivateCloud, false, "Model download").is_ok()
    );
}

#[test]
fn network_policy_verdict_treats_any_local_only_external_egress_as_leak() {
    let (verdict, msg) = evaluate_network_policy_verdict_with_grants(
        SecurityProfile::LocalOnly,
        "off",
        0,
        8192,
        true,
        true,
        Some("cloak -> huggingface.co:443"),
        Some("cloak -> huggingface.co:443"),
        true,
        false,
        false,
        false,
    );
    assert_eq!(verdict, NetworkPolicyVerdict::LocalOnlyLeak);
    assert!(verdict.is_anomaly());
    assert!(msg.is_some());

    let (private_verdict, private_msg) = evaluate_network_policy_verdict_with_grants(
        SecurityProfile::PrivateCloud,
        "off",
        0,
        8192,
        true,
        true,
        Some("cloak -> huggingface.co:443"),
        Some("cloak -> huggingface.co:443"),
        true,
        false,
        false,
        false,
    );
    assert_eq!(
        private_verdict,
        NetworkPolicyVerdict::AuthorizedProvisioning
    );
    assert!(!private_verdict.is_anomaly());
    assert!(private_msg.is_none());
}
