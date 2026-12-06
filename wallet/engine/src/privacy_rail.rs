//! Unified privacy-protocol boundary (`PrivacyProtocolAdapter`).
//!
//! Keeps Kohaku/RAILGUN v2, RailOxide vector parity, and clean-room 0xbow Privacy Pools
//! safety contracts completely decoupled from evolving EIP-8141/EIP-8288/leanPCS constants.
//!
//! **License hygiene:** Contains zero GPL or BUSL code from Privacy Pools v2; only
//! clean-room trait contracts and safety invariants (artifact hash checks & incomplete
//! recovery fail-closed).

use serde::{Deserialize, Serialize};

use crate::protocol::{Code, Failure};

/// Identifier of a privacy protocol rail operating above account/proof transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyRailKind {
    RailgunKohakuV2,
    PrivacyPoolsReference,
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

/// Descriptor summarizing a rail's independent cryptographic boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyRailDescriptor {
    pub kind: PrivacyRailKind,
    pub display_name: &'static str,
    pub proof_system: &'static str,
    pub is_zero_knowledge: bool,
    pub post_quantum_proof: bool,
    pub railoxide_vector_parity: bool,
    pub requires_pinned_artifact_hashes: bool,
    pub fail_closed_on_incomplete_recovery: bool,
}

pub fn registered_privacy_rails() -> Vec<PrivacyRailDescriptor> {
    #[allow(unused_mut)]
    let mut rails = vec![
        PrivacyRailDescriptor {
            kind: PrivacyRailKind::RailgunKohakuV2,
            display_name: "RAILGUN v2 (Kohaku Rust Engine)",
            proof_system: "groth16-bn254",
            is_zero_knowledge: true,
            post_quantum_proof: false,
            railoxide_vector_parity: true,
            requires_pinned_artifact_hashes: true,
            fail_closed_on_incomplete_recovery: true,
        },
        PrivacyRailDescriptor {
            kind: PrivacyRailKind::PrivacyPoolsReference,
            display_name: "Privacy Pools (Clean-Room Safety Contract)",
            proof_system: "groth16-bn254-reference",
            is_zero_knowledge: true,
            post_quantum_proof: false,
            railoxide_vector_parity: false,
            requires_pinned_artifact_hashes: true,
            fail_closed_on_incomplete_recovery: true,
        },
    ];
    #[cfg(feature = "lean-pcs-experimental")]
    rails.push(PrivacyRailDescriptor {
        kind: PrivacyRailKind::LeanPcsPrototypeSynthetic,
        display_name: "leanPCS PR #15 Prototype (Synthetic Non-ZK Only)",
        proof_system: "leanpcs-gf192-nonzk-prototype",
        is_zero_knowledge: false,
        post_quantum_proof: true,
        railoxide_vector_parity: false,
        requires_pinned_artifact_hashes: true,
        fail_closed_on_incomplete_recovery: true,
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
}
