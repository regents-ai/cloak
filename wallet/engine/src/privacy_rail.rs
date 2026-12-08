//! Unified privacy & post-quantum rail registry (`PrivacyRailDescriptor`).
//!
//! Reports all four Cloak wallet rails honestly through ONE registry with explicit
//! layer boundaries (Layer 1 account authorization vs. Layer 2 asset privacy vs.
//! Layer 3 Tor network transport) so no rail ever over-claims PQ privacy or ZK hiding:
//! 1. **RAILGUN v2 (`RailgunKohakuV2`):** Groth16 BN254 classical ZK shielded pool + RailOxide parity.
//! 2. **Privacy Pools v2 SDK (`PrivacyPoolsV2Sdk`):** `@0xbow/privacy-pools-v2-sdk@1.1.0` Groth16
//!    BN254 classical ZK pool + bulk ASP screening + `0o400` verified cache + Seatbelt sandbox.
//! 3. **Experimental PQ Frames (`LeanSphincsFramesAccount`):** Layer 1 stateless Keccak-256
//!    `LeanSPHINCS` (`PROTOCOL_VERSION = 5`, `7,740B` sig) + EIP-8141/8250 Frames on Daisugi
//!    devnet-0 ONLY (disposable software keys; no hardware PQ; no PQ pool privacy claim).
//! 4. **Experimental `leanPCS` WHIR (`LeanPcsPrototypeSynthetic`):** PR #15 `GF(2^192)` synthetic
//!    non-ZK prototype only — hard-blocked from consuming real wallet witnesses.

use serde::{Deserialize, Serialize};

use crate::protocol::{Code, Failure};

/// Identifier of every cryptographic rail registered inside Cloak Shielded Wallet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyRailKind {
    RailgunKohakuV2,
    PrivacyPoolsV2Sdk,
    LeanSphincsFramesAccount,
    LeanPcsPrototypeSynthetic,
}

/// Recovery completeness guard inspired by `0xbow-io/privacy-pools-core`:
/// incomplete recovery is an UNSAFE state that MUST fail closed rather than appearing as
/// a zero balance or allowing spends.
pub fn ensure_recovery_complete(recovery_complete: bool) -> Result<(), Failure> {
    if !recovery_complete {
        return Err(Failure::new(
            Code::IncompleteRecovery,
            "Wallet recovery did not complete; finish recovery before spending.",
            "recovery guard",
        ));
    }
    Ok(())
}

/// Descriptor summarizing one rail's independent cryptographic boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyRailDescriptor {
    pub kind: PrivacyRailKind,
    pub display_name: &'static str,
    pub layer_scope: &'static str,
    pub proof_system: &'static str,
    pub is_zero_knowledge: bool,
    pub post_quantum_account_auth: bool,
    pub post_quantum_proof: bool,
    pub railoxide_vector_parity: bool,
    pub requires_pinned_artifact_hashes: bool,
    pub fail_closed_on_incomplete_recovery: bool,
    #[serde(default)]
    pub production_hardened_eligible: bool,
    pub honest_scope_note: &'static str,
}

pub fn registered_privacy_rails() -> Vec<PrivacyRailDescriptor> {
    #[allow(unused_mut)]
    let mut rails = vec![
        PrivacyRailDescriptor {
            kind: PrivacyRailKind::RailgunKohakuV2,
            display_name: "RAILGUN v2 (Kohaku Rust Engine)",
            layer_scope: "layer2_asset_privacy",
            proof_system: "groth16-bn254",
            is_zero_knowledge: true,
            post_quantum_account_auth: false,
            post_quantum_proof: false,
            railoxide_vector_parity: true,
            requires_pinned_artifact_hashes: true,
            fail_closed_on_incomplete_recovery: true,
            production_hardened_eligible: false,
            honest_scope_note: "Classical Groth16 BN254 ZK pool + local Merkle POI over Tor (subject to Dec 2026 EF BN254 advisory; beta-only, recovery always available).",
        },
        PrivacyRailDescriptor {
            kind: PrivacyRailKind::PrivacyPoolsV2Sdk,
            display_name: "Privacy Pools v2 (@0xbow/privacy-pools-v2-sdk@1.1.0)",
            layer_scope: "layer2_asset_privacy",
            proof_system: "groth16-bn254",
            is_zero_knowledge: true,
            post_quantum_account_auth: false,
            post_quantum_proof: false,
            railoxide_vector_parity: false,
            requires_pinned_artifact_hashes: true,
            fail_closed_on_incomplete_recovery: true,
            production_hardened_eligible: false,
            honest_scope_note: "Classical Groth16 BN254 ZK pool + bulk ASP screening + Seatbelt worker + 0o400 verified cache (subject to Dec 2026 EF BN254 advisory; beta-only, recovery always available).",
        },
        PrivacyRailDescriptor {
            kind: PrivacyRailKind::LeanSphincsFramesAccount,
            display_name: "Experimental LeanSPHINCS + EIP-8141/8250 Frames (Daisugi Devnet)",
            layer_scope: "layer1_account_auth",
            proof_system: "lean-sphincs-keccak256-v5",
            is_zero_knowledge: false,
            post_quantum_account_auth: true,
            post_quantum_proof: false,
            railoxide_vector_parity: false,
            requires_pinned_artifact_hashes: true,
            fail_closed_on_incomplete_recovery: true,
            production_hardened_eligible: false,
            honest_scope_note: "Experimental post-quantum account signing (disposable software-held devnet keys; no hardware PQ or PQ pool privacy claim).",
        },
    ];
    #[cfg(feature = "lean-pcs-experimental")]
    rails.push(PrivacyRailDescriptor {
        kind: PrivacyRailKind::LeanPcsPrototypeSynthetic,
        display_name: "leanPCS PR #15 WHIR Prototype (Synthetic Non-ZK Only)",
        layer_scope: "experimental_pcs_prototype",
        proof_system: "leanpcs-gf192-nonzk-prototype",
        is_zero_knowledge: false,
        post_quantum_account_auth: false,
        post_quantum_proof: true,
        railoxide_vector_parity: false,
        requires_pinned_artifact_hashes: true,
        fail_closed_on_incomplete_recovery: true,
        production_hardened_eligible: false,
        honest_scope_note: "Non-ZK GF(2^192) prototype; real wallet notes are hard-blocked until ZK-WHIR v1.",
    });
    rails
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_recovery_fails_closed() {
        assert!(ensure_recovery_complete(true).is_ok());
        assert!(ensure_recovery_complete(false).is_err());
    }

    #[test]
    fn unified_registry_reports_honest_layer_boundaries() {
        let rails = registered_privacy_rails();
        assert!(
            rails
                .iter()
                .any(|r| r.kind == PrivacyRailKind::RailgunKohakuV2)
        );
        let pp = rails
            .iter()
            .find(|r| r.kind == PrivacyRailKind::PrivacyPoolsV2Sdk)
            .expect("Privacy Pools v2 SDK must be registered");
        assert!(pp.is_zero_knowledge);
        assert!(!pp.post_quantum_proof);
        assert!(!pp.production_hardened_eligible);
        assert!(rails.iter().all(|r| !r.production_hardened_eligible));
        let pq = rails
            .iter()
            .find(|r| r.kind == PrivacyRailKind::LeanSphincsFramesAccount)
            .expect("LeanSPHINCS Frames rail must be registered");
        assert!(pq.post_quantum_account_auth);
        assert!(!pq.is_zero_knowledge);
        assert!(!pq.post_quantum_proof);
    }
}
