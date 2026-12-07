//! Phase 5 experimental `leanPCS`, Daisugi `devnet-0`, and ERC-8499 post-quantum account
//! integration inside `cloak-wallet`.
//!
//! - When compiled **without** `--features lean-pcs-experimental` (production release builds),
//!   all handlers fail closed with `Code::InvalidRequest` and zero `cloak-lean-interop` symbols
//!   are linked into the binary.
//! - When compiled **with** `--features lean-pcs-experimental` (Dev/CI builds), routes every
//!   outbound aggregator request strictly through `crate::http::build_client("aggregate", ...)`
//!   (dedicated Tor `IsolateSOCKSAuth`, zero TLS session resumption, zero clearnet fallback).

use serde::{Deserialize, Serialize};

use crate::{keys::Keys, protocol::Failure};

/// Decomposed five-layer cryptographic posture (mirrors `cloak_lean_interop::CryptoPosture`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoPostureDto {
    pub account_authorization: String,
    pub application_proof_and_wrapper: String,
    pub privacy_rail_spend_auth: String,
    pub note_encryption: String,
    pub recovery_and_upgrade_authority: String,
}

impl CryptoPostureDto {
    pub fn railgun_classical_baseline() -> Self {
        Self {
            account_authorization: "ecdsa-secp256k1 (or zero-ETH gasless broadcaster; experimental Daisugi LeanSPHINCS software devnet-only)"
                .to_string(),
            application_proof_and_wrapper:
                "railgun-groth16-bn254 + privacy-pools-v2-sdk@1.1.0-groth16-bn254 (classical; leanPCS WHIR synthetic non-ZK lab only)"
                    .to_string(),
            privacy_rail_spend_auth:
                "railgun-babyjubjub-eddsa / privacy-pools-v2-poseidon-asp (classical)".to_string(),
            note_encryption: "railgun-x25519-chacha20 / privacy-pools-v2-x25519 (classical)"
                .to_string(),
            recovery_and_upgrade_authority:
                "bip39-babyjubjub + eip712-secret-derivation + usb-hardware-derived-eip191 (no hardware PQ)"
                    .to_string(),
        }
    }

    pub fn privacy_pools_v2_baseline() -> Self {
        Self {
            account_authorization: "ecdsa-secp256k1 (EIP-1559 Entrypoint/PPRouter + relayer)"
                .to_string(),
            application_proof_and_wrapper:
                "privacy-pools-v2-sdk@1.1.0-groth16-bn254 (classical, 0o400 verified cache)"
                    .to_string(),
            privacy_rail_spend_auth:
                "privacy-pools-v2-poseidon-leanimt + bulk-asp-screening (classical)".to_string(),
            note_encryption: "privacy-pools-v2-x25519 + 0o600-csw2-host-vault (classical)"
                .to_string(),
            recovery_and_upgrade_authority:
                "eip712-standardized-secret-derivation (volatile Seatbelt worker RAM)".to_string(),
        }
    }

    pub fn pq_frames_daisugi_experimental() -> Self {
        Self {
            account_authorization:
                "experimental-leansphincs-keccak256-v5 (7740B sig, disposable software devnet keys)"
                    .to_string(),
            application_proof_and_wrapper:
                "eip-8141/8250/8288-frames (Daisugi devnet-0 only; mainnet/base/sepolia blocked)"
                    .to_string(),
            privacy_rail_spend_auth: "none (Layer 1 account auth only; classical pools separate)"
                .to_string(),
            note_encryption: "none (Layer 1 account auth only; no PQ pool privacy claim)"
                .to_string(),
            recovery_and_upgrade_authority:
                "0o600-csw2-disposable-devnet-keystore (no Ledger/Trezor PQ hardware support)"
                    .to_string(),
        }
    }
}

/// Complete 11-class Tor network-privacy request inventory reported in `PrivacyAuditReport`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPrivacyInventoryDto {
    pub tls_resumption_disabled: bool,
    pub zero_witness_egress_guard: bool,
    pub isolated_tor_request_classes: Vec<String>,
}

impl NetworkPrivacyInventoryDto {
    pub fn default_cloak_inventory() -> Self {
        Self {
            tls_resumption_disabled: true,
            zero_witness_egress_guard: true,
            isolated_tor_request_classes: vec![
                "rpc",
                "quote",
                "artifacts",
                "poi",
                "broadcast",
                "aggregate",
                "receipt_poll",
                "recovery_scan",
                "token_metadata",
                "chainlink_oracle",
                "diagnostics",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsStatusRequest {
    /// Optional profile selector: `"daisugi-devnet-0"` | `"leanpcs-draft-pr15"` | `"ethrex-eip8288"`.
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsStatusResponse {
    pub experimental_enabled: bool,
    pub profile_id: String,
    pub dialect: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub interoperating_execution_clients: u8,
    pub derivation_profile_id: String,
    pub derivation_key_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq_public_key_hex: Option<String>,
    pub crypto_posture: CryptoPostureDto,
    pub unsatisfied_production_gates: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsProveRequest {
    #[serde(default = "default_seed_tag")]
    pub synthetic_seed_tag: u64,
    /// Must be `"synthetic_test_fixture"` under `NonZkPrototypeGf192`; `"real_wallet_note"` fails closed.
    #[serde(default = "default_classification")]
    pub witness_classification: String,
}

fn default_seed_tag() -> u64 {
    42
}

fn default_classification() -> String {
    "synthetic_test_fixture".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsProveResponse {
    pub profile_id: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub statement_hex: String,
    pub verifier_key_hex: String,
    pub calldata_bytes: usize,
    pub prove_time_us: u64,
    pub verify_time_us: u64,
    pub peak_rss_bytes: u64,
    pub verified_locally: bool,
    pub warning: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsWhirRequest {
    #[serde(default = "default_whir_vars")]
    pub num_variables: u8,
    #[serde(default = "default_seed_tag")]
    pub synthetic_seed_tag: u64,
    #[serde(default = "default_classification")]
    pub witness_classification: String,
}

fn default_whir_vars() -> u8 {
    15
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsWhirResponse {
    pub profile_id: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub num_variables: u8,
    pub committed_words: usize,
    pub claim_wire_bytes: usize,
    pub claim_hash_hex: String,
    pub commit_time_us: u64,
    pub open_time_us: u64,
    pub verify_time_us: u64,
    pub stream_elements: usize,
    pub merkle_batch_count: usize,
    pub verified_by_upstream_whir: bool,
    pub peak_rss_bytes: u64,
    pub warning: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsBuildEnvelopeRequest {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub recipient: Option<String>,
    #[serde(default)]
    pub amount_decimal: Option<String>,
    #[serde(default)]
    pub synthetic_seed_tag: Option<u64>,
    /// Optional builder/Daisugi aggregator URL; when present, submitted over isolated Tor `"aggregate"` scope.
    #[serde(default)]
    pub aggregator_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsBuildEnvelopeResponse {
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub deps_hash_hex: String,
    pub canonical_signing_hash_hex: String,
    pub local_clear_signing_digest_hex: String,
    pub signature_bytes: usize,
    pub lifecycle_stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daisugi_wrapper_rlp_hex: Option<String>,
    pub crypto_posture: CryptoPostureDto,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsBenchmarkResponse {
    pub schema_csp: String,
    pub schema_lean_bench: String,
    pub profile_id: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub keygen_ms: f64,
    pub cold_sign_ms: f64,
    pub warm_sign_ms: f64,
    pub signature_bytes: usize,
    pub cache_bytes: usize,
    pub prototype_prove_ms: f64,
    pub prototype_verify_ms: f64,
    pub calldata_bytes: usize,
    pub peak_rss_bytes: u64,
}

#[cfg(not(feature = "lean-pcs-experimental"))]
fn disabled_err() -> Failure {
    Failure::invalid_request(
        "Experimental leanPCS support is not enabled in this build.",
        "lean_pcs disabled",
    )
}

#[cfg(not(feature = "lean-pcs-experimental"))]
pub fn handle_status(
    _keys: &Keys,
    _chain_id: u64,
    _req: &LeanPcsStatusRequest,
) -> Result<LeanPcsStatusResponse, Failure> {
    Err(disabled_err())
}

#[cfg(not(feature = "lean-pcs-experimental"))]
pub fn handle_prove_prototype(
    _chain_id: u64,
    _recovery_complete: bool,
    _req: &LeanPcsProveRequest,
) -> Result<LeanPcsProveResponse, Failure> {
    Err(disabled_err())
}

#[cfg(not(feature = "lean-pcs-experimental"))]
pub fn handle_prove_whir(
    _chain_id: u64,
    _recovery_complete: bool,
    _req: &LeanPcsWhirRequest,
) -> Result<LeanPcsWhirResponse, Failure> {
    Err(disabled_err())
}

#[cfg(not(feature = "lean-pcs-experimental"))]
pub async fn handle_build_envelope(
    _keys: &Keys,
    _chain_id: u64,
    _recovery_complete: bool,
    _req: &LeanPcsBuildEnvelopeRequest,
) -> Result<LeanPcsBuildEnvelopeResponse, Failure> {
    Err(disabled_err())
}

#[cfg(not(feature = "lean-pcs-experimental"))]
pub fn handle_benchmark(_keys: &Keys, _chain_id: u64) -> Result<LeanPcsBenchmarkResponse, Failure> {
    Err(disabled_err())
}

#[cfg(feature = "lean-pcs-experimental")]
mod enabled {
    use std::time::Duration;

    use super::*;
    use crate::{http, privacy_rail::ensure_recovery_complete, protocol::Code};
    use alloy::primitives::keccak256;
    use cloak_lean_interop::{
        CryptoPosture, InteropError,
        aggregator::{AggregationLifecycle, AggregationStage, HttpAggregatorClient},
        auth_pq::LeanSphincsProvider,
        clear_sign::{ClearSigningRecord, HumanReadableIntent},
        daisugi_rlp::{DaisugiFrame, DaisugiFrameTx, DaisugiMempoolWrapper, DaisugiWrapperContent},
        derivation::{DerivationProfile, Erc8499Root},
        envelope::{
            DependencyEnvelope, DependencyTriple, FrameTransactionPayload, LeanPcsProofFrame,
            WrapperProofMode, compute_canonical_signing_hash, compute_deps_hash,
        },
        prover::{
            PROTOTYPE_MERKLE_PIOP_ADDRESS, PrototypeKeccakMerkleProver, current_peak_rss_bytes,
            run_upstream_whir_pcs_roundtrip,
        },
        spec_profile::SpecFingerprint,
        traits::{AuthorizationProvider, ProofProvider, WitnessClassification},
        verifier::LocalVerifier,
    };

    fn map_err(err: InteropError) -> Failure {
        let code = match err {
            InteropError::SpecMismatch { .. } => Code::SpecMismatch,
            InteropError::NonZkPrototypeGuard(_) => Code::NonZkPrototypeGuard,
            InteropError::IncompleteRecovery(_) => Code::IncompleteRecovery,
            InteropError::TransportError(_) => Code::Network,
            _ => Code::Rejected,
        };
        Failure::new(code, err.to_string(), "lean_pcs")
    }

    fn resolve_spec(profile: Option<&str>, chain_id: u64) -> SpecFingerprint {
        match profile.unwrap_or("leanpcs-draft-pr15") {
            "daisugi-devnet-0" | "daisugi" => SpecFingerprint::daisugi_devnet_0(),
            "ethrex-eip8288" | "ethrex" => SpecFingerprint::ethrex_eip8288_candidate(chain_id),
            _ => SpecFingerprint::leanpcs_draft_pr15(chain_id),
        }
    }

    fn map_posture(p: CryptoPosture) -> CryptoPostureDto {
        CryptoPostureDto {
            account_authorization: p.account_authorization,
            application_proof_and_wrapper: p.application_proof_and_wrapper,
            privacy_rail_spend_auth: p.privacy_rail_spend_auth,
            note_encryption: p.note_encryption,
            recovery_and_upgrade_authority: p.recovery_and_upgrade_authority,
        }
    }

    fn signer_from_keys(
        keys: &Keys,
    ) -> Result<(LeanSphincsProvider, DerivationProfile, u64), Failure> {
        let seed = keys.erc8499_bip39_seed.as_ref().ok_or_else(|| {
            Failure::new(
                Code::ViewOnly,
                "A viewing-key wallet cannot derive PQ signing keys.",
                "lean_pcs view_only",
            )
        })?;
        let root = Erc8499Root::from_bip39_seed(seed.as_slice());
        let deriv = DerivationProfile::erc8499_leansphincs_primary();
        let (signer, keygen_us) =
            LeanSphincsProvider::from_erc8499(&root, 0, deriv.clone()).map_err(map_err)?;
        Ok((signer, deriv, keygen_us))
    }

    pub fn handle_status(
        keys: &Keys,
        chain_id: u64,
        req: &LeanPcsStatusRequest,
    ) -> Result<LeanPcsStatusResponse, Failure> {
        let spec = resolve_spec(req.profile.as_deref(), chain_id);
        let deriv = DerivationProfile::erc8499_leansphincs_primary();
        let pq_pk = signer_from_keys(keys)
            .ok()
            .map(|(s, _, _)| format!("0x{}", hex::encode(s.public_key_bytes())));
        let posture =
            CryptoPosture::railgun_with_experimental_pq_auth(&deriv.derivation_profile_id);
        Ok(LeanPcsStatusResponse {
            experimental_enabled: true,
            profile_id: spec.profile_id.clone(),
            dialect: format!("{:?}", spec.dialect),
            hiding_mode: format!("{:?}", spec.hiding_mode),
            is_zero_knowledge: spec.hiding_mode.is_zero_knowledge(),
            interoperating_execution_clients: spec.interoperating_execution_clients,
            derivation_profile_id: deriv.derivation_profile_id,
            derivation_key_type: deriv.key_type,
            pq_public_key_hex: pq_pk,
            crypto_posture: map_posture(posture),
            unsatisfied_production_gates: spec
                .unsatisfied_production_gates()
                .into_iter()
                .map(String::from)
                .collect(),
        })
    }

    pub fn handle_prove_prototype(
        chain_id: u64,
        recovery_complete: bool,
        req: &LeanPcsProveRequest,
    ) -> Result<LeanPcsProveResponse, Failure> {
        ensure_recovery_complete(recovery_complete)?;
        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let prover = PrototypeKeccakMerkleProver::new(spec.clone());
        let mut proof_req =
            PrototypeKeccakMerkleProver::synthetic_depth32_fixture(req.synthetic_seed_tag);
        proof_req.classification = match req.witness_classification.as_str() {
            "synthetic_test_fixture" => WitnessClassification::SyntheticTestFixture,
            _ => WitnessClassification::RealWalletNote,
        };
        let bundle = prover.prove_membership(&proof_req).map_err(map_err)?;
        Ok(LeanPcsProveResponse {
            profile_id: spec.profile_id,
            hiding_mode: "non_zk_prototype_gf192".to_string(),
            is_zero_knowledge: bundle.is_zero_knowledge,
            statement_hex: format!("0x{}", hex::encode(bundle.statement)),
            verifier_key_hex: format!("0x{}", hex::encode(bundle.verifier_key)),
            calldata_bytes: bundle.calldata_bytes,
            prove_time_us: bundle.prove_time_us,
            verify_time_us: bundle.verify_time_us,
            peak_rss_bytes: bundle.peak_rss_bytes,
            verified_locally: true,
            warning: "Prototype GF(2^192) membership proof is NOT zero-knowledge; synthetic test data only."
                .to_string(),
        })
    }

    pub fn handle_prove_whir(
        chain_id: u64,
        recovery_complete: bool,
        req: &LeanPcsWhirRequest,
    ) -> Result<LeanPcsWhirResponse, Failure> {
        ensure_recovery_complete(recovery_complete)?;
        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let classification = match req.witness_classification.as_str() {
            "synthetic_test_fixture" => WitnessClassification::SyntheticTestFixture,
            _ => WitnessClassification::RealWalletNote,
        };
        let tel = run_upstream_whir_pcs_roundtrip(
            &spec,
            classification,
            req.num_variables,
            req.synthetic_seed_tag,
        )
        .map_err(map_err)?;
        Ok(LeanPcsWhirResponse {
            profile_id: spec.profile_id,
            hiding_mode: "non_zk_prototype_gf192".to_string(),
            is_zero_knowledge: tel.is_zero_knowledge,
            num_variables: tel.num_variables,
            committed_words: tel.committed_words,
            claim_wire_bytes: tel.claim_wire_bytes,
            claim_hash_hex: tel.claim_hash_hex,
            commit_time_us: tel.commit_time_us,
            open_time_us: tel.open_time_us,
            verify_time_us: tel.verify_time_us,
            stream_elements: tel.stream_elements,
            merkle_batch_count: tel.merkle_batch_count,
            verified_by_upstream_whir: tel.verified_by_upstream_whir,
            peak_rss_bytes: tel.peak_rss_bytes,
            warning: "Real upstream leanPCS WHIR pcs_claim (GF(2^64)/GF(2^192)) is NOT zero-knowledge; synthetic data only until ZK-WHIR v1."
                .to_string(),
        })
    }

    pub async fn handle_build_envelope(
        keys: &Keys,
        chain_id: u64,
        recovery_complete: bool,
        req: &LeanPcsBuildEnvelopeRequest,
    ) -> Result<LeanPcsBuildEnvelopeResponse, Failure> {
        ensure_recovery_complete(recovery_complete)?;
        let spec = resolve_spec(req.profile.as_deref(), chain_id);
        let (mut signer, deriv, _) = signer_from_keys(keys)?;

        let mut frames = Vec::new();
        let mut deps = Vec::new();
        let mut forbidden_witness: Option<Vec<u8>> = None;

        if spec.dialect != cloak_lean_interop::spec_profile::ProtocolDialect::DaisugiDevnet0 {
            let prover = PrototypeKeccakMerkleProver::new(spec.clone());
            let proof_req = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(
                req.synthetic_seed_tag.unwrap_or(7),
            );
            forbidden_witness = Some(proof_req.leaf_preimage.clone());
            let bundle = prover.prove_membership(&proof_req).map_err(map_err)?;
            let frame = LeanPcsProofFrame {
                verifier_key: bundle.verifier_key,
                statement: bundle.statement,
                piop_address: PROTOTYPE_MERKLE_PIOP_ADDRESS,
                piop_key: bundle.piop_key,
                transcript: bundle.transcript,
                pcs_claims: bundle.pcs_claims,
            };
            deps.push(DependencyTriple {
                scheme: spec.proof_scheme,
                data_hash: frame.statement,
                verification_key_hash: frame.verifier_key,
            });
            frames.push(frame);
        }

        deps.push(DependencyTriple {
            scheme: spec.pq_sig_scheme,
            data_hash: keccak256(signer.public_key_bytes()).into(),
            verification_key_hash: [0x10u8; 32],
        });

        let deps_hash = compute_deps_hash(spec.dialect, &deps).map_err(map_err)?;
        let sender_bytes = keys
            .public
            .as_ref()
            .map(|s| s.address().into_array())
            .unwrap_or([0x11u8; 20]);

        let tx = FrameTransactionPayload {
            chain_id: spec.chain_id,
            nonce_key: [0u8; 24],
            nonce_seq: 0,
            sender: sender_bytes,
            recipient: [0x22u8; 20],
            value_wei: "0".to_string(),
            calldata: vec![],
            max_fee_per_gas: 10_000_000_000,
            max_priority_fee_per_gas: 1_000_000_000,
            verification_gas_limit: spec.statement_gas_budget,
            execution_gas_limit: 100_000,
            signature_byte_length: signer.signature_byte_length(),
            frame_order: if frames.is_empty() {
                vec!["verify:leansphincs".to_string()]
            } else {
                vec![
                    "verify:leansphincs".to_string(),
                    "proof:leanpcs-proto-merkle-d32".to_string(),
                ]
            },
        };

        let canonical_hash =
            compute_canonical_signing_hash(&spec, &tx, &deps_hash).map_err(map_err)?;
        let auth = signer
            .authorize_canonical_hash(&canonical_hash)
            .map_err(map_err)?;

        let envelope = DependencyEnvelope {
            spec: spec.clone(),
            tx,
            wrapper_mode: WrapperProofMode::PerStatement,
            dependencies: deps,
            lean_pcs_frames: frames,
            canonical_signing_hash: canonical_hash,
            authorization_signature: auth.signature_bytes.clone(),
            authorization_public_key: auth.public_key_bytes,
            wrapper_proof_bytes: vec![],
        };

        let posture = if envelope.lean_pcs_frames.is_empty() {
            CryptoPosture::railgun_with_experimental_pq_auth(&deriv.derivation_profile_id)
        } else {
            CryptoPosture::prototype_non_zk_membership(&deriv.derivation_profile_id)
        };
        let intent = HumanReadableIntent {
            action_summary: format!("Experimental {} envelope", spec.profile_id),
            chain_id: spec.chain_id,
            recipient_display: req
                .recipient
                .clone()
                .unwrap_or_else(|| "0x2222222222222222222222222222222222222222".to_string()),
            asset_symbol: "ETH".to_string(),
            amount_decimal: req
                .amount_decimal
                .clone()
                .unwrap_or_else(|| "0".to_string()),
            max_network_fee_wei: "5000000000000000".to_string(),
            protocol_profile_id: spec.profile_id.clone(),
            crypto_posture: posture.clone(),
        };
        let clear_sign = ClearSigningRecord::bind(intent, &envelope).map_err(map_err)?;

        let verifier = LocalVerifier::new(spec.clone());
        let forbidden_refs: Vec<&[u8]> = forbidden_witness.as_deref().into_iter().collect();
        let (mut lifecycle, verified_deps) = AggregationLifecycle::start_verified(
            &verifier,
            &envelope,
            Some(&clear_sign),
            &forbidden_refs,
        )
        .map_err(map_err)?;

        let mut receipt_id = None;
        if let Some(url) = &req.aggregator_url {
            // Every aggregator submission uses Cloak's Tor-isolated hardened TLS client.
            let client = http::build_client("aggregate", Duration::from_secs(20))?;
            let agg_client = HttpAggregatorClient::new(url.clone(), client);
            let ack = agg_client
                .submit_envelope(&envelope)
                .await
                .map_err(map_err)?;
            receipt_id = Some(ack.receipt_id.clone());
            lifecycle
                .submit_and_verify_response(&verifier, &verified_deps, url, &ack)
                .map_err(map_err)?;
        }

        let stage_label = match &lifecycle.stage {
            AggregationStage::LocalAuthAndProofVerified { .. } => "local_auth_and_proof_verified",
            AggregationStage::SubmittedToAggregator { .. } => "submitted_to_aggregator",
            AggregationStage::ReturnedAggregateVerified { .. } => "returned_aggregate_verified",
            AggregationStage::IncludedInBlock { .. } => "included_in_block",
            AggregationStage::FinalizedUnderChainPolicy { .. } => "finalized_under_chain_policy",
        };

        let daisugi_wrapper_rlp_hex =
            if spec.dialect == cloak_lean_interop::spec_profile::ProtocolDialect::DaisugiDevnet0 {
                let pk_arr: [u8; 32] = envelope
                    .authorization_public_key
                    .clone()
                    .try_into()
                    .unwrap_or([0u8; 32]);
                let frame_dep = DependencyTriple {
                    scheme: 0x10,
                    data_hash: [0u8; 32],
                    verification_key_hash: pk_arr,
                };
                let dtx = DaisugiFrameTx {
                    chain_id: spec.chain_id,
                    nonce_keys: Some(vec![]),
                    nonce: 0,
                    sender: sender_bytes,
                    frames: vec![DaisugiFrame::dep_verify(&[frame_dep])],
                    signatures: vec![],
                    max_fee_per_gas: 2_000_000_000,
                    max_priority_fee_per_gas: 1_000_000_000,
                    blob_versioned_hashes: vec![],
                };
                let dsig_hash = dtx.compute_sig_hash();
                let dauth = signer
                    .authorize_canonical_hash(&dsig_hash)
                    .map_err(map_err)?;
                let mut witness = Vec::with_capacity(32 + dauth.signature_bytes.len());
                witness.extend_from_slice(&pk_arr);
                witness.extend_from_slice(&dauth.signature_bytes);
                let wrapper = DaisugiMempoolWrapper {
                    transactions: vec![dtx],
                    deps: vec![DependencyTriple {
                        scheme: 0x10,
                        data_hash: dsig_hash,
                        verification_key_hash: pk_arr,
                    }],
                    content: DaisugiWrapperContent::DirectWitnesses(vec![witness]),
                };
                wrapper
                    .encode_rlp()
                    .ok()
                    .map(|b| format!("0x{}", hex::encode(b)))
            } else {
                None
            };

        Ok(LeanPcsBuildEnvelopeResponse {
            profile_id: spec.profile_id.clone(),
            spec_digest_hex: format!("0x{}", hex::encode(spec.canonical_digest())),
            deps_hash_hex: format!("0x{}", hex::encode(verified_deps)),
            canonical_signing_hash_hex: format!("0x{}", hex::encode(canonical_hash)),
            local_clear_signing_digest_hex: format!(
                "0x{}",
                hex::encode(clear_sign.local_clear_signing_digest)
            ),
            signature_bytes: auth.signature_bytes.len(),
            lifecycle_stage: stage_label.to_string(),
            receipt_id,
            daisugi_wrapper_rlp_hex,
            crypto_posture: map_posture(posture),
        })
    }

    pub fn handle_benchmark(
        keys: &Keys,
        chain_id: u64,
    ) -> Result<LeanPcsBenchmarkResponse, Failure> {
        let (mut signer, _, keygen_us) = signer_from_keys(keys)?;
        signer.clear_cache();
        let msg = [0x5au8; 32];
        let cold = signer.authorize_canonical_hash(&msg).map_err(map_err)?;
        let warm = signer.authorize_canonical_hash(&msg).map_err(map_err)?;

        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let prover = PrototypeKeccakMerkleProver::new(spec.clone());
        let bundle = prover
            .prove_membership(&PrototypeKeccakMerkleProver::synthetic_depth32_fixture(77))
            .map_err(map_err)?;

        Ok(LeanPcsBenchmarkResponse {
            schema_csp: "ethereum/csp-benchmarks/v1-compatible".to_string(),
            schema_lean_bench: "leanEthereum/leanBench/v1-compatible".to_string(),
            profile_id: spec.profile_id,
            hiding_mode: "non_zk_prototype_gf192".to_string(),
            is_zero_knowledge: false,
            keygen_ms: keygen_us as f64 / 1000.0,
            cold_sign_ms: cold.signing_time_us as f64 / 1000.0,
            warm_sign_ms: warm.signing_time_us as f64 / 1000.0,
            signature_bytes: cold.signature_bytes.len(),
            cache_bytes: cold.cache_bytes,
            prototype_prove_ms: bundle.prove_time_us as f64 / 1000.0,
            prototype_verify_ms: bundle.verify_time_us as f64 / 1000.0,
            calldata_bytes: bundle.calldata_bytes,
            peak_rss_bytes: current_peak_rss_bytes(),
        })
    }
}

#[cfg(feature = "lean-pcs-experimental")]
pub use enabled::{
    handle_benchmark, handle_build_envelope, handle_prove_prototype, handle_prove_whir,
    handle_status,
};
