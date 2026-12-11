//! Separately pinned protocol bundles (`SpecFingerprint`).
//!
//! Every mutable draft constant (chain ID, genesis block hash, scheme bytes, verifier IDs,
//! gas budgets, and upstream commit pins) is isolated here so application/privacy-rail
//! code never hard-codes draft protocol assumptions.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::InteropError;

/// Distinct Daisugi `devnet-0` contract roles (never conflated):
/// - `EIP8141_EXPIRY_VERIFIER`: EIP-8141 expiry predeploy (`verifier_id_hex`).
/// - `DAISUGI_NATIVE_LEAN_SPHINCS_VERIFIER`: on-chain EVM `LeanSPHINCS` verifier (`0xde12c640`).
/// - `EIP8250_NONCE_MANAGER`: EIP-8250 keyed-nonce predeploy.
pub const EIP8141_EXPIRY_VERIFIER: &str = "0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf";
pub const DAISUGI_NATIVE_LEAN_SPHINCS_VERIFIER: &str = "0x6965C62Ad830067492f1b5528AAeF376a4AC4f76";
pub const EIP8250_NONCE_MANAGER: &str = "0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7";
pub const EIP8272_RECENT_ROOT_ADDRESS: &str = "0x8272D9679689Ea2f307140CdF9002D27dC00Ffff";
/// Provisional placeholder until EIP-8182 freezes `SHIELDED_POOL_ADDRESS` prior to activation.
pub const EIP8182_PROVISIONAL_SHIELDED_POOL: &str = "0x0000000000000000000000000000000000081820";

/// Explicit zero-knowledge / hiding posture of a protocol profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HidingMode {
    /// Current `leanPCS` draft prototype over `GF(2^192)` — explicitly NOT zero-knowledge.
    /// MUST only run on synthetic test data.
    NonZkPrototypeGf192,
    /// Intended v1 `leanPCS` over `GF(2^128)` ZK-WHIR — gated until spec & composed outputs
    /// are frozen and reviewed.
    ZkWhirGf128V1,
    /// Signature aggregation only (e.g., Daisugi `devnet-0` with EIP-8141 + EIP-8288).
    SignatureAggregationOnly,
}

impl HidingMode {
    pub const fn is_zero_knowledge(self) -> bool {
        matches!(self, Self::ZkWhirGf128V1)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NonZkPrototypeGf192 => "non_zk_prototype_gf192",
            Self::ZkWhirGf128V1 => "zk_whir_gf128_v1",
            Self::SignatureAggregationOnly => "signature_aggregation_only",
        }
    }
}

/// Distinct execution-layer transaction & aggregation dialects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolDialect {
    /// `ethpandaops/daisugi-devnets` `devnet-0` (Nethermind `feature/eip8288-lean` + Lighthouse;
    /// single execution client, `eth_sendProofWrapper`, schemes `0x10` & `0x11`).
    DaisugiDevnet0,
    /// `leanEthereum/leanPCS` PR #15 proof-frame integration with `LEANPCS_VERIFIER` and
    /// unified 31-zero-byte `get_deps_hash` encoding.
    LeanPcsDraftPr15,
    /// `lambdaclass/ethrex` candidate EIP-8141/8288 builder-first aggregation dialect.
    EthrexEip8288Candidate,
    /// Draft EIP-8182 canonical post-quantum `ShieldedPool` (`ethereum/EIPs @ da5347cd`)
    /// combining EIP-8141 frames, EIP-8250 keyed nullifier nonces, EIP-8272 recent roots,
    /// and EIP-8288 `DEP_VERIFY` (`leanPCS`).
    Eip8182Draft,
}

/// Exact upstream repository commits pinned as of 2026-12-06.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamPins {
    pub checked_date_utc: String,
    pub lean_pcs_rev: String,
    pub lean_vm_rev: String,
    pub eels_rev: String,
    pub daisugi_spec_rev: String,
    pub ethrex_rev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eips_rev: Option<String>,
}

impl UpstreamPins {
    pub fn dec_2026_snapshot() -> Self {
        Self {
            checked_date_utc: "2026-12-06".to_string(),
            lean_pcs_rev: "db77697f4c3308ff182c6b7ee11f7b525db2f937".to_string(), // PR #15 head
            lean_vm_rev: "5e77be1c5fc2d4dbade2092993260b10bae593ae".to_string(),  // HEAD
            eels_rev: "95094cfed21c2397c2da6b5f51f64cfaf19e7d37".to_string(),     // HEAD
            daisugi_spec_rev: "abc42c6527e77abca7b601b770322fea0e7f16cb".to_string(), // HEAD
            ethrex_rev: "efe722b2ee37951106fdbaf63c712e84a9510eba".to_string(),   // HEAD
            eips_rev: None,
        }
    }

    /// Snapshot pinned 2026-12-10 against `ethereum/EIPs @ da5347cd` (EIP-8182 Keccak-256 +
    /// EIP-8141/8250/8272/8288 draft), EIP-8250 `@ 8f987970`, and EIP-8272 `@ 5e32ce9a`.
    pub fn dec_10_2026_eip8182_snapshot() -> Self {
        Self {
            checked_date_utc: "2026-12-10".to_string(),
            lean_pcs_rev: "db77697f4c3308ff182c6b7ee11f7b525db2f937".to_string(),
            lean_vm_rev: "5e77be1c5fc2d4dbade2092993260b10bae593ae".to_string(),
            eels_rev: "cd005b0".to_string(), // forks/bogota base for hegota-devnet-0 (EELS #4128/#4069)
            daisugi_spec_rev: "abc42c6527e77abca7b601b770322fea0e7f16cb".to_string(),
            ethrex_rev: "efe722b2ee37951106fdbaf63c712e84a9510eba".to_string(),
            eips_rev: Some("da5347cd".to_string()),
        }
    }
}

/// Coherent, versioned protocol bundle pinned on every request, fixture, and receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecFingerprint {
    pub profile_id: String,
    pub dialect: ProtocolDialect,
    pub chain_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub el_genesis_block_hash: Option<String>,
    pub upstream_pins: UpstreamPins,
    pub hiding_mode: HidingMode,
    /// Exact authorization algorithm parameter ID — never silently aliased to another variant.
    pub auth_param_set: String,
    /// Number of independent execution clients known to interoperate on THIS exact profile.
    pub interoperating_execution_clients: u8,
    /// Explicit EIP-8141 transaction type byte (`0x06`).
    pub frame_tx_type: u8,
    /// RPC submission method (e.g. `"eth_sendProofWrapper"` or `"cloak_submitDependencyEnvelope"`).
    pub submission_rpc_method: String,
    /// EIP-8288 scheme byte for `leanSPHINCS` signatures (`0x10` on Daisugi, `0x13` in early leanPCS draft).
    pub pq_sig_scheme: u8,
    /// EIP-8288 scheme byte for `leanSTARK` / `leanPCS` statements (`0x11` on Daisugi/PR #15, `0x12` in early draft).
    pub proof_scheme: u8,
    /// Optional EIP-8141 verifier precompile / contract identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifier_id_hex: Option<String>,
    /// Provisional per-tx statement limit (`4` in leanPCS PR #15).
    pub max_statements_per_tx: u16,
    /// Provisional per-wrapper statement limit (`1024` in leanPCS PR #15).
    pub max_statements_per_wrapper: u32,
    /// Provisional per-statement gas budget (`60_000` in leanPCS PR #15).
    pub statement_gas_budget: u64,
    /// SHA-256 / Keccak-256 manifest digest of pinned proving/verifier artifacts.
    pub artifact_manifest_digest: String,
}

impl SpecFingerprint {
    /// Separately pinned `ethpandaops/daisugi-devnets` `devnet-0` profile.
    ///
    /// Verified verbatim from `docs/daisugi-devnet-0-spec.md @ abc42c65`:
    /// - Chain ID: `701563864` (`0x29d103d8`)
    /// - EL genesis: `0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d`
    /// - Execution client: Nethermind `feature/eip8288-lean @ af50ed19` (1 client only)
    /// - Schemes: `leanSPHINCS = 0x10`, `leanSTARK = 0x11` (`eip8288/leanstark-deps`)
    pub fn daisugi_devnet_0() -> Self {
        Self {
            profile_id: "daisugi-devnet-0-abc42c65".to_string(),
            dialect: ProtocolDialect::DaisugiDevnet0,
            chain_id: 701_563_864,
            el_genesis_block_hash: Some(
                "0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d".to_string(),
            ),
            upstream_pins: UpstreamPins::dec_2026_snapshot(),
            hiding_mode: HidingMode::SignatureAggregationOnly,
            auth_param_set: "eip-8288/leanSPHINCS-leanvm-daisugi-devnet0".to_string(),
            interoperating_execution_clients: 1, // Nethermind only as of Dec 6, 2026
            frame_tx_type: 0x06,
            submission_rpc_method: "eth_sendProofWrapper".to_string(),
            pq_sig_scheme: 0x10,
            proof_scheme: 0x11,
            verifier_id_hex: Some("0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf".to_string()),
            max_statements_per_tx: 4,
            max_statements_per_wrapper: 1024,
            statement_gas_budget: 500_000, // --TxPool.FrameTxMaxVerifyGas=500000
            artifact_manifest_digest:
                "keccak256:daisugi-devnet-0-nethermind-af50ed19-lighthouse-4b0a11e".to_string(),
        }
    }

    /// Separately pinned `leanEthereum/leanPCS` PR #15 draft profile (`GF(2^192)` non-ZK prototype).
    pub fn leanpcs_draft_pr15(chain_id: u64) -> Self {
        Self {
            profile_id: "leanpcs-draft-20261206-pr15-db77697f".to_string(),
            dialect: ProtocolDialect::LeanPcsDraftPr15,
            chain_id,
            el_genesis_block_hash: None,
            upstream_pins: UpstreamPins::dec_2026_snapshot(),
            hiding_mode: HidingMode::NonZkPrototypeGf192,
            auth_param_set: "eip-8288/leanSPHINCS-leanvm-v0".to_string(),
            interoperating_execution_clients: 0, // Prototype draft PR #15; EELS/ethrex experimental
            frame_tx_type: 0x06,
            submission_rpc_method: "eth_sendProofWrapper".to_string(),
            pq_sig_scheme: 0x13, // provisional PCS_SIG_SCHEME / EIP-8288 PQ sig
            proof_scheme: 0x11,  // PR #15 maps leanPCS statements to LEANSTARK_SCHEME
            verifier_id_hex: Some(
                "0x0000000000000000000000000000000000008288".to_string(), // provisional LEANPCS_VERIFIER
            ),
            max_statements_per_tx: 4,
            max_statements_per_wrapper: 1024,
            statement_gas_budget: 60_000,
            artifact_manifest_digest: "keccak256:leanpcs-pr15-db77697f-gf192-nonzk-proto"
                .to_string(),
        }
    }

    /// Separately pinned `lambdaclass/ethrex` candidate EIP-8141/8288 builder-aggregation profile.
    pub fn ethrex_eip8288_candidate(chain_id: u64) -> Self {
        Self {
            profile_id: "ethrex-eip8288-candidate-efe722b2".to_string(),
            dialect: ProtocolDialect::EthrexEip8288Candidate,
            chain_id,
            el_genesis_block_hash: None,
            upstream_pins: UpstreamPins::dec_2026_snapshot(),
            hiding_mode: HidingMode::NonZkPrototypeGf192,
            auth_param_set: "eip-8288/leanSPHINCS-leanvm-v0".to_string(),
            interoperating_execution_clients: 1, // ethrex candidate branch
            frame_tx_type: 0x06,
            submission_rpc_method: "eth_sendProofWrapper".to_string(),
            pq_sig_scheme: 0x10,
            proof_scheme: 0x11,
            verifier_id_hex: Some("0x0000000000000000000000000000000000008288".to_string()),
            max_statements_per_tx: 4,
            max_statements_per_wrapper: 1024,
            statement_gas_budget: 60_000,
            artifact_manifest_digest: "keccak256:ethrex-efe722b2-eels-95094cfe".to_string(),
        }
    }

    /// Separately pinned experimental EIP-8182 draft profile (`ethereum/EIPs @ da5347cd`,
    /// merged 2026-12-10) covering EIP-8141 frames, EIP-8250 single-use keyed nullifier
    /// nonces, EIP-8272 recent pool roots, and EIP-8288 `DEP_VERIFY` (`leanPCS`).
    ///
    /// Explicitly retains `HidingMode::NonZkPrototypeGf192` until `leanPCS` v1 (`ZK-WHIR`
    /// over `GF(2^128)`) and a zero-knowledge outer PIOP are specified and audited.
    pub fn eip8182_draft(chain_id: u64) -> Self {
        Self {
            profile_id: "eip8182-draft-20261210-da5347cd".to_string(),
            dialect: ProtocolDialect::Eip8182Draft,
            chain_id,
            el_genesis_block_hash: None,
            upstream_pins: UpstreamPins::dec_10_2026_eip8182_snapshot(),
            hiding_mode: HidingMode::NonZkPrototypeGf192,
            auth_param_set: "eip-8182/rule-leanSPHINCS-keccak256-v0".to_string(),
            interoperating_execution_clients: 0, // No EIP-8182 EL devnet live yet; EIP-8250/8272 in EELS #4128
            frame_tx_type: 0x06,
            submission_rpc_method: "eth_sendProofWrapper".to_string(),
            pq_sig_scheme: 0x10,
            proof_scheme: 0x11,
            verifier_id_hex: Some(EIP8182_PROVISIONAL_SHIELDED_POOL.to_string()),
            max_statements_per_tx: 4,
            max_statements_per_wrapper: 1024,
            statement_gas_budget: 100_000, // EIP-8141 MAX_VERIFY_GAS prefix cap (EIP-8182 §6.5)
            artifact_manifest_digest:
                "keccak256:eip8182-draft-da5347cd-eip8250-8f987970-eip8272-5e32ce9a".to_string(),
        }
    }

    /// Canonical Keccak-256 commitment over the complete pinned bundle so any single
    /// constant drift (commit, scheme byte, gas cap, hiding mode, or genesis) is detected.
    pub fn canonical_digest(&self) -> [u8; 32] {
        let encoded =
            serde_json::to_vec(self).expect("SpecFingerprint serialization is infallible");
        let mut hasher = Keccak256::new();
        hasher.update(b"cloak-spec-fingerprint-v1:");
        hasher.update(&encoded);
        hasher.finalize().into()
    }

    /// Fail-closed equality check between wallet profile and peer/aggregator profile.
    pub fn assert_matches(&self, other: &Self) -> Result<(), InteropError> {
        if self != other || self.canonical_digest() != other.canonical_digest() {
            return Err(InteropError::SpecMismatch {
                expected: format!(
                    "{} ({})",
                    self.profile_id,
                    hex::encode(&self.canonical_digest()[..8])
                ),
                actual: format!(
                    "{} ({})",
                    other.profile_id,
                    hex::encode(&other.canonical_digest()[..8])
                ),
            });
        }
        Ok(())
    }

    /// Rejects any caller-forged `SpecFingerprint.hiding_mode` that contradicts a prover's
    /// compile-time hiding capability.
    pub fn assert_compiled_hiding_mode(&self, compiled: HidingMode) -> Result<(), InteropError> {
        if self.hiding_mode != compiled {
            return Err(InteropError::SpecMismatch {
                expected: format!("compiled hiding_mode {}", compiled.as_str()),
                actual: format!("caller spec hiding_mode {}", self.hiding_mode.as_str()),
            });
        }
        Ok(())
    }

    /// Evaluates hard production gates — returns unsatisfied gate descriptions.
    pub fn unsatisfied_production_gates(&self) -> Vec<&'static str> {
        let mut gaps = Vec::new();
        if !self.hiding_mode.is_zero_knowledge() {
            gaps.push("PCS is not yet frozen ZK-WHIR over GF(2^128)");
        }
        if self.interoperating_execution_clients < 2 {
            gaps.push(
                "Fewer than 2 independent execution clients interoperate on this exact profile",
            );
        }
        if self.dialect == ProtocolDialect::Eip8182Draft {
            gaps.push("EIP-8182 requires ZK outer PIOP, MULFIELD in VERIFY frames, and keyed-aware EIP-8250 mempool concurrency");
            gaps.push("EIP-8182 ShieldedPool address, domain-separator literals, and ABI selectors remain draft TBD");
        }
        gaps.push("Independent third-party cryptographic review of leanVM/leanPCS not complete");
        gaps.push("Cloak wallet Phase 5 integration & key-lifecycle audit not complete");
        gaps.push("No scheduled Ethereum mainnet fork activation for EIP-8141/EIP-8288/leanPCS");
        gaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daisugi_profile_matches_pinned_spec_parameters() {
        let d = SpecFingerprint::daisugi_devnet_0();
        assert_eq!(d.chain_id, 701_563_864);
        assert_eq!(d.frame_tx_type, 0x06);
        assert_eq!(d.pq_sig_scheme, 0x10);
        assert_eq!(d.proof_scheme, 0x11);
        assert_eq!(d.interoperating_execution_clients, 1);
        assert!(!d.hiding_mode.is_zero_knowledge());
        assert!(!d.unsatisfied_production_gates().is_empty());
    }

    #[test]
    fn spec_mismatch_fails_closed_on_single_constant_drift() {
        let a = SpecFingerprint::leanpcs_draft_pr15(31_337);
        let mut b = a.clone();
        b.statement_gas_budget = 60_001;
        assert!(matches!(
            a.assert_matches(&b),
            Err(InteropError::SpecMismatch { .. })
        ));
    }
}
