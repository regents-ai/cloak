//! Phase 5 experimental `leanPCS`, Daisugi `devnet-0`, and ERC-8499 post-quantum account
//! integration inside `cloak-wallet`.
//!
//! - Without `--features lean-pcs-experimental`, all handlers fail closed with `Code::InvalidRequest`.
//! - With `--features lean-pcs-experimental`, routes every outbound aggregator request strictly
//!   through `crate::http::build_client("aggregate", ...)` (Tor `IsolateSOCKSAuth`, zero TLS resumption).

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
    fn new(a: &str, b: &str, c: &str, d: &str, e: &str) -> Self {
        Self {
            account_authorization: a.into(),
            application_proof_and_wrapper: b.into(),
            privacy_rail_spend_auth: c.into(),
            note_encryption: d.into(),
            recovery_and_upgrade_authority: e.into(),
        }
    }

    pub fn railgun_classical_baseline() -> Self {
        Self::new(
            "ecdsa-secp256k1 (or zero-ETH gasless broadcaster; experimental Daisugi LeanSPHINCS software devnet-only)",
            "railgun-groth16-bn254 + privacy-pools-v2-sdk@1.1.0-groth16-bn254 (classical; leanPCS WHIR synthetic non-ZK lab only)",
            "railgun-babyjubjub-eddsa / privacy-pools-v2-poseidon-asp (classical)",
            "railgun-x25519-chacha20 / privacy-pools-v2-x25519 (classical)",
            "bip39-babyjubjub + eip712-secret-derivation + usb-hardware-derived-eip191 (no hardware PQ)",
        )
    }

    pub fn privacy_pools_v2_baseline() -> Self {
        Self::new(
            "ecdsa-secp256k1 (EIP-1559 Entrypoint/PPRouter + relayer)",
            "privacy-pools-v2-sdk@1.1.0-groth16-bn254 (classical, 0o400 verified cache)",
            "privacy-pools-v2-poseidon-leanimt + bulk-asp-screening (classical)",
            "privacy-pools-v2-x25519 + 0o600-csw2-host-vault (classical)",
            "eip712-standardized-secret-derivation (volatile Seatbelt worker RAM)",
        )
    }

    pub fn pq_frames_daisugi_experimental() -> Self {
        Self::new(
            "experimental-leansphincs-keccak256-v5 (7740B sig, disposable software devnet keys)",
            "eip-8141/8250/8288-frames (Daisugi devnet-0 only; mainnet/base/sepolia blocked)",
            "none (Layer 1 account auth only; classical pools separate)",
            "none (Layer 1 account auth only; no PQ pool privacy claim)",
            "0o600-csw2-disposable-devnet-keystore (no Ledger/Trezor PQ hardware support)",
        )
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
            isolated_tor_request_classes: [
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

fn default_seed_tag() -> u64 {
    42
}
fn default_classification() -> String {
    "synthetic_test_fixture".to_string()
}
fn default_whir_vars() -> u8 {
    15
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsProveRequest {
    #[serde(default = "default_seed_tag")]
    pub synthetic_seed_tag: u64,
    #[serde(default = "default_classification")]
    pub witness_classification: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsProveResponse {
    pub profile_id: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub evidence_level: String,
    pub backend_id: String,
    pub backend_revision: String,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsWhirResponse {
    pub profile_id: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub evidence_level: String,
    pub backend_id: String,
    pub backend_revision: String,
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
    pub evidence_level: String,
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
mod disabled {
    use super::*;
    fn err() -> Failure {
        Failure::invalid_request("Experimental leanPCS support is not enabled in this build.", "lean_pcs disabled")
    }
    pub fn handle_status(_: &Keys, _: u64, _: &LeanPcsStatusRequest) -> Result<LeanPcsStatusResponse, Failure> { Err(err()) }
    pub fn handle_prove_prototype(_: u64, _: bool, _: &LeanPcsProveRequest) -> Result<LeanPcsProveResponse, Failure> { Err(err()) }
    pub fn handle_prove_whir(_: u64, _: bool, _: &LeanPcsWhirRequest) -> Result<LeanPcsWhirResponse, Failure> { Err(err()) }
    pub async fn handle_build_envelope(_: &Keys, _: u64, _: bool, _: &LeanPcsBuildEnvelopeRequest) -> Result<LeanPcsBuildEnvelopeResponse, Failure> { Err(err()) }
    pub fn handle_benchmark(_: &Keys, _: u64) -> Result<LeanPcsBenchmarkResponse, Failure> { Err(err()) }
}
#[cfg(not(feature = "lean-pcs-experimental"))]
pub use disabled::*;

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
        spec_profile::{ProtocolDialect, SpecFingerprint},
        traits::{AuthorizationProvider, ProofProvider, WitnessClassification},
        verifier::LocalVerifier,
    };

    fn hex0x(bytes: impl AsRef<[u8]>) -> String {
        format!("0x{}", hex::encode(bytes))
    }

    fn parse_classification(s: &str) -> WitnessClassification {
        match s {
            "synthetic_test_fixture" => WitnessClassification::SyntheticTestFixture,
            _ => WitnessClassification::RealWalletNote,
        }
    }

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
            "eip8182-draft" | "eip8182" => SpecFingerprint::eip8182_draft(chain_id),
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

    fn signer_from_keys(keys: &Keys) -> Result<(LeanSphincsProvider, DerivationProfile, u64), Failure> {
        let seed = keys.erc8499_bip39_seed.as_ref().ok_or_else(|| {
            Failure::new(Code::ViewOnly, "A viewing-key wallet cannot derive PQ signing keys.", "lean_pcs view_only")
        })?;
        let root = Erc8499Root::from_bip39_seed(seed.as_slice());
        let deriv = DerivationProfile::erc8499_leansphincs_primary();
        let (signer, keygen_us) = LeanSphincsProvider::from_erc8499(&root, 0, deriv.clone()).map_err(map_err)?;
        Ok((signer, deriv, keygen_us))
    }

    pub fn handle_status(
        keys: &Keys,
        chain_id: u64,
        req: &LeanPcsStatusRequest,
    ) -> Result<LeanPcsStatusResponse, Failure> {
        let spec = resolve_spec(req.profile.as_deref(), chain_id);
        let deriv = DerivationProfile::erc8499_leansphincs_primary();
        let pq_public_key_hex = signer_from_keys(keys).ok().map(|(s, _, _)| hex0x(s.public_key_bytes()));
        let posture = CryptoPosture::railgun_with_experimental_pq_auth(&deriv.derivation_profile_id);
        Ok(LeanPcsStatusResponse {
            experimental_enabled: true,
            profile_id: spec.profile_id.clone(),
            dialect: format!("{:?}", spec.dialect),
            hiding_mode: format!("{:?}", spec.hiding_mode),
            is_zero_knowledge: spec.hiding_mode.is_zero_knowledge(),
            interoperating_execution_clients: spec.interoperating_execution_clients,
            derivation_profile_id: deriv.derivation_profile_id,
            derivation_key_type: deriv.key_type,
            pq_public_key_hex,
            crypto_posture: map_posture(posture),
            unsatisfied_production_gates: spec.unsatisfied_production_gates().into_iter().map(String::from).collect(),
        })
    }

    pub fn handle_prove_prototype(
        chain_id: u64,
        recovery_complete: bool,
        req: &LeanPcsProveRequest,
    ) -> Result<LeanPcsProveResponse, Failure> {
        ensure_recovery_complete(recovery_complete)?;
        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let mut proof_req = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(req.synthetic_seed_tag);
        proof_req.classification = parse_classification(&req.witness_classification);
        let b = PrototypeKeccakMerkleProver::new(spec.clone()).prove_membership(&proof_req).map_err(map_err)?;
        Ok(LeanPcsProveResponse {
            profile_id: spec.profile_id,
            hiding_mode: b.hiding_mode.as_str().into(),
            is_zero_knowledge: b.is_zero_knowledge,
            evidence_level: b.evidence.level().as_str().into(),
            backend_id: b.hiding_attestation.backend_id().into(),
            backend_revision: b.hiding_attestation.backend_revision().into(),
            statement_hex: hex0x(b.statement),
            verifier_key_hex: hex0x(b.verifier_key),
            calldata_bytes: b.calldata_bytes,
            prove_time_us: b.prove_time_us,
            verify_time_us: b.verify_time_us,
            peak_rss_bytes: b.peak_rss_bytes,
            verified_locally: true,
            warning: "Prototype GF(2^192) membership fixture is synthetic_fixture ONLY — NOT zero-knowledge and NOT an application-relation proof.".into(),
        })
    }

    pub fn handle_prove_whir(
        chain_id: u64,
        recovery_complete: bool,
        req: &LeanPcsWhirRequest,
    ) -> Result<LeanPcsWhirResponse, Failure> {
        ensure_recovery_complete(recovery_complete)?;
        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let t = run_upstream_whir_pcs_roundtrip(
            &spec,
            parse_classification(&req.witness_classification),
            req.num_variables,
            req.synthetic_seed_tag,
        )
        .map_err(map_err)?;
        Ok(LeanPcsWhirResponse {
            profile_id: spec.profile_id,
            hiding_mode: t.hiding_mode.as_str().into(),
            is_zero_knowledge: t.is_zero_knowledge,
            evidence_level: t.evidence_level.as_str().into(),
            backend_id: t.hiding_attestation.backend_id().into(),
            backend_revision: t.hiding_attestation.backend_revision().into(),
            num_variables: t.num_variables,
            committed_words: t.committed_words,
            claim_wire_bytes: t.claim_wire_bytes,
            claim_hash_hex: t.claim_hash_hex,
            commit_time_us: t.commit_time_us,
            open_time_us: t.open_time_us,
            verify_time_us: t.verify_time_us,
            stream_elements: t.stream_elements,
            merkle_batch_count: t.merkle_batch_count,
            verified_by_upstream_whir: t.verified_by_upstream_whir,
            peak_rss_bytes: t.peak_rss_bytes,
            warning: "Real upstream leanPCS WHIR pcs_claim (GF(2^64)/GF(2^192)) is pcs_opening_verified ONLY (NOT zero-knowledge, NOT application_relation_verified); synthetic data only until ZK-WHIR v1.".into(),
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

        let (mut frames, mut deps, mut forbidden_witness) = (Vec::new(), Vec::new(), None);
        if spec.dialect != ProtocolDialect::DaisugiDevnet0 {
            let proof_req = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(req.synthetic_seed_tag.unwrap_or(7));
            forbidden_witness = Some(proof_req.leaf_preimage.clone());
            let b = PrototypeKeccakMerkleProver::new(spec.clone()).prove_membership(&proof_req).map_err(map_err)?;
            deps.push(DependencyTriple { scheme: spec.proof_scheme, data_hash: b.statement, verification_key_hash: b.verifier_key });
            frames.push(LeanPcsProofFrame {
                verifier_key: b.verifier_key,
                statement: b.statement,
                piop_address: PROTOTYPE_MERKLE_PIOP_ADDRESS,
                piop_key: b.piop_key,
                transcript: b.transcript,
                pcs_claims: b.pcs_claims,
            });
        }
        deps.push(DependencyTriple {
            scheme: spec.pq_sig_scheme,
            data_hash: keccak256(signer.public_key_bytes()).into(),
            verification_key_hash: [0x10u8; 32],
        });

        let deps_hash = compute_deps_hash(spec.dialect, &deps).map_err(map_err)?;
        let sender_bytes = keys.public.as_ref().map_or([0x11u8; 20], |s| s.address().into_array());
        let (recipient_bytes, recipient_display) = match req.recipient.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let addr = crate::action::hex_address(raw).ok_or_else(|| {
                    Failure::invalid_request("Invalid 0x recipient address for leanPCS envelope.", "lean_pcs recipient")
                })?;
                (addr.into_array(), addr.to_checksum(None))
            }
            None => ([0x22u8; 20], "0x2222222222222222222222222222222222222222".into()),
        };
        let (value_wei, amount_decimal) = match req.amount_decimal.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let wei = crate::phase3_swap_ai::parse_decimal_to_units(raw, 18)?;
                (wei.to_string(), raw.to_owned())
            }
            None => ("0".into(), "0".into()),
        };
        let tx = FrameTransactionPayload {
            chain_id: spec.chain_id,
            nonce_key: [0u8; 24],
            nonce_seq: 0,
            sender: sender_bytes,
            recipient: recipient_bytes,
            value_wei,
            calldata: vec![],
            max_fee_per_gas: 10_000_000_000,
            max_priority_fee_per_gas: 1_000_000_000,
            verification_gas_limit: spec.statement_gas_budget,
            execution_gas_limit: 100_000,
            signature_byte_length: signer.signature_byte_length(),
            frame_order: if frames.is_empty() {
                vec!["verify:leansphincs".into()]
            } else {
                vec!["verify:leansphincs".into(), "proof:leanpcs-proto-merkle-d32".into()]
            },
        };
        let canonical_hash = compute_canonical_signing_hash(&spec, &tx, &deps_hash).map_err(map_err)?;
        let auth = signer.authorize_canonical_hash(&canonical_hash).map_err(map_err)?;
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
            recipient_display,
            asset_symbol: "ETH".into(),
            amount_decimal,
            max_network_fee_wei: "5000000000000000".into(),
            protocol_profile_id: spec.profile_id.clone(),
            crypto_posture: posture.clone(),
        };
        let clear_sign = ClearSigningRecord::bind(intent, &envelope).map_err(map_err)?;

        let verifier = LocalVerifier::new(spec.clone());
        let forbidden_refs: Vec<&[u8]> = forbidden_witness.as_deref().into_iter().collect();
        let (mut lifecycle, verified_deps) =
            AggregationLifecycle::start_verified(&verifier, &envelope, Some(&clear_sign), &forbidden_refs)
                .map_err(map_err)?;

        let mut receipt_id = None;
        if let Some(url) = &req.aggregator_url {
            let client = http::build_client("aggregate", Duration::from_secs(20))?;
            let ack = HttpAggregatorClient::new(url.clone(), client).submit_envelope(&envelope).await.map_err(map_err)?;
            receipt_id = Some(ack.receipt_id.clone());
            lifecycle.submit_and_verify_response(&verifier, &verified_deps, url, &ack).map_err(map_err)?;
        }

        let stage_label = match &lifecycle.stage {
            AggregationStage::LocalAuthAndProofVerified { .. } => "local_auth_and_proof_verified",
            AggregationStage::SubmittedToAggregator { .. } => "submitted_to_aggregator",
            AggregationStage::ReturnedMetadataOpeningVerified { .. } => "returned_metadata_opening_verified",
            AggregationStage::ReturnedAggregateVerified { .. } => "returned_aggregate_verified",
            AggregationStage::IncludedInBlock { .. } => "included_in_block",
            AggregationStage::FinalizedUnderChainPolicy { .. } => "finalized_under_chain_policy",
        };

        let daisugi_wrapper_rlp_hex = if spec.dialect == ProtocolDialect::DaisugiDevnet0 {
            let pk_arr: [u8; 32] = envelope.authorization_public_key.clone().try_into().unwrap_or([0u8; 32]);
            let dtx = DaisugiFrameTx {
                chain_id: spec.chain_id,
                nonce_keys: Some(vec![]),
                nonce: 0,
                sender: sender_bytes,
                frames: vec![DaisugiFrame::dep_verify(&[DependencyTriple {
                    scheme: 0x10,
                    data_hash: [0u8; 32],
                    verification_key_hash: pk_arr,
                }])],
                signatures: vec![],
                max_fee_per_gas: 2_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![],
            };
            let dsig_hash = dtx.compute_sig_hash();
            let dauth = signer.authorize_canonical_hash(&dsig_hash).map_err(map_err)?;
            let mut witness = Vec::with_capacity(32 + dauth.signature_bytes.len());
            witness.extend_from_slice(&pk_arr);
            witness.extend_from_slice(&dauth.signature_bytes);
            DaisugiMempoolWrapper {
                transactions: vec![dtx],
                deps: vec![DependencyTriple { scheme: 0x10, data_hash: dsig_hash, verification_key_hash: pk_arr }],
                content: DaisugiWrapperContent::DirectWitnesses(vec![witness]),
            }
            .encode_rlp()
            .ok()
            .map(hex0x)
        } else {
            None
        };

        Ok(LeanPcsBuildEnvelopeResponse {
            profile_id: spec.profile_id.clone(),
            spec_digest_hex: hex0x(spec.canonical_digest()),
            deps_hash_hex: hex0x(verified_deps),
            canonical_signing_hash_hex: hex0x(canonical_hash),
            local_clear_signing_digest_hex: hex0x(clear_sign.local_clear_signing_digest),
            signature_bytes: auth.signature_bytes.len(),
            lifecycle_stage: stage_label.into(),
            evidence_level: lifecycle.evidence_level.as_str().into(),
            receipt_id,
            daisugi_wrapper_rlp_hex,
            crypto_posture: map_posture(posture),
        })
    }

    pub fn handle_benchmark(keys: &Keys, chain_id: u64) -> Result<LeanPcsBenchmarkResponse, Failure> {
        let (mut signer, _, keygen_us) = signer_from_keys(keys)?;
        signer.clear_cache();
        let msg = [0x5au8; 32];
        let cold = signer.authorize_canonical_hash(&msg).map_err(map_err)?;
        let warm = signer.authorize_canonical_hash(&msg).map_err(map_err)?;
        let spec = SpecFingerprint::leanpcs_draft_pr15(chain_id);
        let b = PrototypeKeccakMerkleProver::new(spec.clone())
            .prove_membership(&PrototypeKeccakMerkleProver::synthetic_depth32_fixture(77))
            .map_err(map_err)?;
        Ok(LeanPcsBenchmarkResponse {
            schema_csp: "ethereum/csp-benchmarks/v1-compatible".into(),
            schema_lean_bench: "leanEthereum/leanBench/v1-compatible".into(),
            profile_id: spec.profile_id,
            hiding_mode: "non_zk_prototype_gf192".into(),
            is_zero_knowledge: false,
            keygen_ms: keygen_us as f64 / 1000.0,
            cold_sign_ms: cold.signing_time_us as f64 / 1000.0,
            warm_sign_ms: warm.signing_time_us as f64 / 1000.0,
            signature_bytes: cold.signature_bytes.len(),
            cache_bytes: cold.cache_bytes,
            prototype_prove_ms: b.prove_time_us as f64 / 1000.0,
            prototype_verify_ms: b.verify_time_us as f64 / 1000.0,
            calldata_bytes: b.calldata_bytes,
            peak_rss_bytes: current_peak_rss_bytes(),
        })
    }
}

#[cfg(feature = "lean-pcs-experimental")]
pub use enabled::{
    handle_benchmark, handle_build_envelope, handle_prove_prototype, handle_prove_whir,
    handle_status,
};
