//! Exact-effect approval contract (`ApprovalBindingV3`) shared across Rust policy authority,
//! macOS/Windows/Linux desktop shells, Go `handoff/` bridge, and Regents Mobile (iOS/Android).
//!
//! # Invariants
//! 1. **Authentication != Authorization:** Biometric/owner presence does not authorize an arbitrary
//!    action; every consequential execution must bind to an exact `ApprovalBindingV3` digest.
//! 2. **Execution-Time Revalidation:** Immediately before signing, network dispatch, secret release,
//!    process launch, or publication (including after restarts or queued delays), the executor must
//!    revalidate `policy_epoch`, `posture_hash`, `artifact_or_args_sha256`, `destination`,
//!    `max_cost_micro_usd`, `stage`, and `expires_at_rfc3339` against live state.
//! 3. **Two-Stage Claim vs. Publish Separation:** A `ClaimOrFund` approval can never authorize
//!    `FinalPublish` when the final artifact did not exist at claim time.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::agent_home::PolicySnapshot;
use crate::jcs::{canonical_jcs_bytes, sha256_prefixed_jcs};

pub const APPROVAL_BINDING_SCHEMA_VERSION: u32 = 3;

/// Operations advertised as requiring exact-effect `ApprovalBindingV3` before execution.
/// Stored pre-V3 proposals for these operations keep their draft content readable but MUST
/// be re-rehearsed under the live policy before owner approval and execution.
pub const V3_REQUIRED_OPERATION_IDS: &[&str] = &[
    "cloak_pack_save_handoff",
    "cloak_antseed_propose_action",
    "antseed.payout_link",
    "antseed.value_action",
    "agent_patch_apply",
    "cloak_visa_propose_submission",
    "visa.submit_free",
    "visa.settle_task",
    "visa.post_campaign",
    "visa.manage_campaign",
    "visa.card_pay",
    "tacit.starfish.deposit",
    "tacit.starfish.private_send",
    "tacit.starfish.exit",
    "tacit.starfish.successor_migration",
    "tacit.erc8810.backup_register",
    "tacit.prover.local_launch",
    "tacit.prover.pool_mining_launch",
    "monerium.redeem_sepa",
    "aztec.private_send",
    "aztec.revolut_zktls_settle",
    "zama.confidential_action",
    "cloak_gnosis_vpn_propose_switch",
    "gnosis_vpn.start_worker",
    "gnosis_vpn.connect",
    "cloak_coinbase_propose_action",
    "coinbase.execute_action",
];

/// Authoritative check for whether an operation requires `ApprovalBindingV3`.
pub fn requires_approval_binding_v3(op_id: &str) -> bool {
    let trimmed = op_id.trim();
    V3_REQUIRED_OPERATION_IDS
        .iter()
        .any(|required| required.eq_ignore_ascii_case(trimmed))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalStage {
    ClaimOrFund,
    FinalPublish,
    Execute,
    Configure,
}

impl ApprovalStage {
    /// Classifies an operation identifier into its default exact-effect approval stage.
    pub fn from_op_id(op_id: &str) -> Self {
        let lower = op_id.trim().to_ascii_lowercase();
        if lower.contains("handoff")
            || lower.contains("publish")
            || lower.contains("submit")
            || lower.contains("post")
            || lower.contains("register")
        {
            Self::FinalPublish
        } else if lower.contains("claim")
            || lower.contains("fund")
            || lower.contains("transfer")
            || lower.contains("sweep")
            || lower.contains("stake")
            || lower.contains("withdraw")
            || lower.contains("payout")
            || lower.contains("redeem")
            || lower.contains("deposit")
            || lower.contains("authorize_self")
            || lower.contains("lock")
        {
            Self::ClaimOrFund
        } else if lower.contains("config")
            || lower.contains("policy")
            || lower.contains("setting")
            || lower.contains("grant")
        {
            Self::Configure
        } else {
            Self::Execute
        }
    }
}

/// Canonical signature scheme decoded from desktop/mobile companion signature prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalSignatureScheme {
    EcdsaP256Sha256,
    Ed25519,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedApprovalSignature {
    pub scheme: ApprovalSignatureScheme,
    pub encoded_payload: String,
}

/// Normalizes desktop, iOS (`ecdsa-p256-sha256=`), Android (`ecdsa-p256-sha256=`), and Go companion
/// (`p256-der-base64:`, `p256-raw-base64:`, `ed25519-base64:`) approval signature encodings into a
/// single canonical scheme + base64/hex payload representation.
pub fn normalize_approval_signature_encoding(
    raw: &str,
) -> Result<NormalizedApprovalSignature, ApprovalRevalidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApprovalRevalidationError::InvalidField("signature"));
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("ecdsa-p256-sha256=") {
        (
            ApprovalSignatureScheme::EcdsaP256Sha256,
            &trimmed["ecdsa-p256-sha256=".len()..],
        )
    } else if lower.starts_with("p256-der-base64:") {
        (
            ApprovalSignatureScheme::EcdsaP256Sha256,
            &trimmed["p256-der-base64:".len()..],
        )
    } else if lower.starts_with("p256-raw-base64:") {
        (
            ApprovalSignatureScheme::EcdsaP256Sha256,
            &trimmed["p256-raw-base64:".len()..],
        )
    } else if lower.starts_with("p256-x963-base64:") {
        (
            ApprovalSignatureScheme::EcdsaP256Sha256,
            &trimmed["p256-x963-base64:".len()..],
        )
    } else if lower.starts_with("p256-spki-base64:") {
        (
            ApprovalSignatureScheme::EcdsaP256Sha256,
            &trimmed["p256-spki-base64:".len()..],
        )
    } else if lower.starts_with("ed25519-base64:") {
        (
            ApprovalSignatureScheme::Ed25519,
            &trimmed["ed25519-base64:".len()..],
        )
    } else {
        (ApprovalSignatureScheme::Raw, trimmed)
    };
    let payload = rest.trim();
    let valid_chars = !payload.is_empty()
        && payload
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'));
    if !valid_chars {
        return Err(ApprovalRevalidationError::InvalidField("signature"));
    }
    Ok(NormalizedApprovalSignature {
        scheme,
        encoded_payload: payload.to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalBindingV3 {
    pub schema_version: u32,
    pub approval_id: Uuid,
    pub operation_kind: String,
    pub stage: ApprovalStage,
    pub destination: String,
    pub artifact_or_args_sha256: String,
    pub max_cost_micro_usd: u64,
    pub currency: String,
    pub expires_at_rfc3339: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub challenge_nonce: String,
    pub approving_principal_id: Uuid,
    pub approving_device_id: String,
}

impl ApprovalBindingV3 {
    /// RFC 8785 JCS canonical UTF-8 bytes signed by desktop or mobile hardware keys.
    pub fn canonical_jcs_bytes(&self) -> Result<Vec<u8>, crate::jcs::JcsError> {
        canonical_jcs_bytes(self)
    }

    /// Deterministic `"sha256:<hex>"` digest over RFC 8785 JCS bytes.
    pub fn canonical_sha256(&self) -> Result<String, crate::jcs::JcsError> {
        sha256_prefixed_jcs(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionRevalidationInput<'a> {
    pub live_policy: &'a PolicySnapshot,
    pub expected_operation_kind: &'a str,
    pub expected_stage: ApprovalStage,
    pub expected_destination: &'a str,
    pub live_artifact_or_args_sha256: &'a str,
    pub actual_cost_micro_usd: u64,
    pub expected_currency: &'a str,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApprovalRevalidationError {
    #[error("unsupported approval schema version {0} (expected 3)")]
    UnsupportedSchema(u32),
    #[error("approval expired at {expires_at}")]
    Expired { expires_at: String },
    #[error("policy epoch drifted (approved={approved}, live={live})")]
    PolicyEpochDrift { approved: u64, live: u64 },
    #[error("policy posture hash drifted")]
    PostureHashDrift,
    #[error("operation kind mismatch (approved={approved}, expected={expected})")]
    OperationMismatch { approved: String, expected: String },
    #[error(
        "approval stage mismatch (approved={approved:?}, expected={expected:?}); claim/funding cannot authorize final publication"
    )]
    StageMismatch {
        approved: ApprovalStage,
        expected: ApprovalStage,
    },
    #[error("destination mismatch")]
    DestinationMismatch,
    #[error("artifact or arguments SHA-256 digest mismatch")]
    ArtifactDigestMismatch,
    #[error("cost {actual} micro-USD exceeds approved ceiling {approved_max} micro-USD")]
    CostLimitExceeded { approved_max: u64, actual: u64 },
    #[error("currency mismatch (approved={approved}, expected={expected})")]
    CurrencyMismatch { approved: String, expected: String },
    #[error("invalid binding field: {0}")]
    InvalidField(&'static str),
}

impl ApprovalRevalidationError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedSchema(_) => "approval_schema_unsupported",
            Self::Expired { .. } => "approval_expired",
            Self::PolicyEpochDrift { .. } => "policy_epoch_drift",
            Self::PostureHashDrift => "posture_hash_drift",
            Self::OperationMismatch { .. } => "approval_operation_mismatch",
            Self::StageMismatch { .. } => "approval_stage_mismatch",
            Self::DestinationMismatch => "approval_destination_mismatch",
            Self::ArtifactDigestMismatch => "artifact_digest_mismatch",
            Self::CostLimitExceeded { .. } => "approval_cost_exceeded",
            Self::CurrencyMismatch { .. } => "approval_currency_mismatch",
            Self::InvalidField(_) => "approval_invalid_field",
        }
    }
}

fn is_valid_sha256_prefixed(raw: &str) -> bool {
    let Some(hex_part) = raw.strip_prefix("sha256:") else {
        return false;
    };
    hex_part.len() == 64
        && hex_part
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Fail-closed execution-time revalidation gate. Must run immediately prior to executing
/// any consequential effect, including after app restarts or queued approvals.
pub fn verify_approval_binding_for_execution(
    binding: &ApprovalBindingV3,
    input: &ExecutionRevalidationInput<'_>,
) -> Result<(), ApprovalRevalidationError> {
    if binding.schema_version != APPROVAL_BINDING_SCHEMA_VERSION {
        return Err(ApprovalRevalidationError::UnsupportedSchema(
            binding.schema_version,
        ));
    }
    if binding.challenge_nonce.trim().is_empty() {
        return Err(ApprovalRevalidationError::InvalidField("challenge_nonce"));
    }
    if binding.approving_device_id.trim().is_empty() {
        return Err(ApprovalRevalidationError::InvalidField(
            "approving_device_id",
        ));
    }
    if !is_valid_sha256_prefixed(&binding.artifact_or_args_sha256)
        || !is_valid_sha256_prefixed(input.live_artifact_or_args_sha256)
    {
        return Err(ApprovalRevalidationError::InvalidField(
            "artifact_or_args_sha256",
        ));
    }
    if !is_valid_sha256_prefixed(&binding.posture_hash) {
        return Err(ApprovalRevalidationError::InvalidField("posture_hash"));
    }
    let expires_at = DateTime::parse_from_rfc3339(&binding.expires_at_rfc3339)
        .map_err(|_| ApprovalRevalidationError::InvalidField("expires_at_rfc3339"))?
        .with_timezone(&Utc);
    if input.now >= expires_at {
        return Err(ApprovalRevalidationError::Expired {
            expires_at: binding.expires_at_rfc3339.clone(),
        });
    }
    if binding.policy_epoch != input.live_policy.policy_epoch {
        return Err(ApprovalRevalidationError::PolicyEpochDrift {
            approved: binding.policy_epoch,
            live: input.live_policy.policy_epoch,
        });
    }
    let live_posture_hash = input
        .live_policy
        .dimensions
        .canonical_hash()
        .map_err(|_| ApprovalRevalidationError::InvalidField("live_policy.dimensions"))?;
    if binding.posture_hash != input.live_policy.posture_hash
        || binding.posture_hash != live_posture_hash
    {
        return Err(ApprovalRevalidationError::PostureHashDrift);
    }
    if binding.operation_kind != input.expected_operation_kind {
        return Err(ApprovalRevalidationError::OperationMismatch {
            approved: binding.operation_kind.clone(),
            expected: input.expected_operation_kind.into(),
        });
    }
    if binding.stage != input.expected_stage {
        return Err(ApprovalRevalidationError::StageMismatch {
            approved: binding.stage,
            expected: input.expected_stage,
        });
    }
    if binding.destination != input.expected_destination {
        return Err(ApprovalRevalidationError::DestinationMismatch);
    }
    if binding.artifact_or_args_sha256 != input.live_artifact_or_args_sha256 {
        return Err(ApprovalRevalidationError::ArtifactDigestMismatch);
    }
    if !binding
        .currency
        .eq_ignore_ascii_case(input.expected_currency)
    {
        return Err(ApprovalRevalidationError::CurrencyMismatch {
            approved: binding.currency.clone(),
            expected: input.expected_currency.into(),
        });
    }
    if input.actual_cost_micro_usd > binding.max_cost_micro_usd {
        return Err(ApprovalRevalidationError::CostLimitExceeded {
            approved_max: binding.max_cost_micro_usd,
            actual: input.actual_cost_micro_usd,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_home::PolicyDimensions;
    use chrono::Duration;
    use serde_json::Value;

    const SHARED_JCS_VECTORS: &str =
        include_str!("../../../../reference/fixtures/jcs-policy-vectors.v1.json");

    fn sample_policy(epoch: u64) -> PolicySnapshot {
        let dims = PolicyDimensions::default();
        let hash = dims.canonical_hash().unwrap();
        PolicySnapshot {
            policy_epoch: epoch,
            posture_hash: hash,
            dimensions: dims,
            hard_blocked_scopes: crate::agent_home::CapabilityScope::HARD_BLOCKED.to_vec(),
            captured_at: Utc::now(),
        }
    }

    fn sample_binding(policy: &PolicySnapshot, now: DateTime<Utc>) -> ApprovalBindingV3 {
        ApprovalBindingV3 {
            schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: Uuid::nil(),
            operation_kind: "tm.claim".into(),
            stage: ApprovalStage::ClaimOrFund,
            destination: "base:0x1111111111111111111111111111111111111111".into(),
            artifact_or_args_sha256:
                "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            max_cost_micro_usd: 2_500_000,
            currency: "USDC".into(),
            expires_at_rfc3339: (now + Duration::minutes(5)).to_rfc3339(),
            policy_epoch: policy.policy_epoch,
            posture_hash: policy.posture_hash.clone(),
            challenge_nonce: "nonce-test-1".into(),
            approving_principal_id: Uuid::nil(),
            approving_device_id: "mac-local-touchid".into(),
        }
    }

    #[test]
    fn shared_cross_language_jcs_vectors_match_rust_jcs_exactly() {
        use sha2::{Digest, Sha256};

        let doc: Value = serde_json::from_str(SHARED_JCS_VECTORS).expect("valid vectors json");
        let vectors = doc["vectors"].as_array().expect("vectors array");
        assert!(vectors.len() >= 9, "expected >= 9 cross-language JCS vectors");
        for v in vectors {
            let name = v["name"].as_str().unwrap();
            let expected_canon = v["canonicalJson"].as_str().unwrap();
            let expected_hash = v["sha256"].as_str().unwrap();
            let actual_canon = crate::jcs::canonical_jcs_string(&v["payload"]).unwrap();
            let actual_hash = sha256_prefixed_jcs(&v["payload"]).unwrap();
            assert_eq!(actual_canon, expected_canon, "canonical mismatch on {name}");
            assert_eq!(actual_hash, expected_hash, "sha256 mismatch on {name}");
            if let Some(signing_map) = v.get("decisionSigningPayloads").and_then(Value::as_object) {
                let binding: ApprovalBindingV3 =
                    serde_json::from_value(v["payload"].clone()).unwrap();
                let binding_canon = String::from_utf8(binding.canonical_jcs_bytes().unwrap()).unwrap();
                assert_eq!(binding_canon, expected_canon, "ApprovalBindingV3 canonical mismatch on {name}");
                assert_eq!(binding.canonical_sha256().unwrap(), expected_hash);
                for (decision, expected_sig) in signing_map {
                    let payload = format!("v3|{decision}|{binding_canon}");
                    assert_eq!(payload, expected_sig["payload"].as_str().unwrap(), "signing payload mismatch on {name}/{decision}");
                    let digest = format!("sha256:{}", hex::encode(Sha256::digest(payload.as_bytes())));
                    assert_eq!(digest, expected_sig["sha256"].as_str().unwrap(), "signing sha256 mismatch on {name}/{decision}");
                }
            }
        }
        // Verify default PolicyDimensions matches the vector directly.
        let default_vec = vectors
            .iter()
            .find(|v| v["name"].as_str() == Some("default_policy_dimensions"))
            .unwrap();
        assert_eq!(
            PolicyDimensions::default().canonical_hash().unwrap(),
            default_vec["sha256"].as_str().unwrap()
        );
        // Verify Unicode UTF-16BE key-ordering vector is present.
        assert!(vectors.iter().any(|v| v["name"].as_str() == Some("unicode_utf16be_key_ordering")));
        // Verify all negative invalidPayloads fail closed in Rust strict parser + JCS serializer.
        let invalids = doc["invalidPayloads"].as_array().expect("invalidPayloads array");
        assert!(invalids.len() >= 4);
        for bad in invalids {
            let name = bad["name"].as_str().unwrap();
            let raw = bad["rawJson"].as_str().unwrap().as_bytes();
            let expected_err = bad["expectedError"].as_str().unwrap();
            let res = crate::jcs::parse_strict_json_no_dups(raw)
                .and_then(|val| crate::jcs::canonical_jcs_bytes(&val));
            match expected_err {
                "duplicateKey" => assert!(matches!(res, Err(crate::jcs::JcsError::DuplicateKey(_))), "expected DuplicateKey on {name}"),
                "unsupportedNumber" => assert!(matches!(res, Err(crate::jcs::JcsError::UnsupportedNumber)), "expected UnsupportedNumber on {name}"),
                other => panic!("unexpected expectedError {other} on {name}"),
            }
        }
    }

    #[test]
    fn execution_revalidation_enforces_stage_epoch_digest_cost_and_expiry() {
        let now = Utc::now();
        let policy = sample_policy(7);
        let binding = sample_binding(&policy, now);
        let base_in = ExecutionRevalidationInput {
            live_policy: &policy,
            expected_operation_kind: "tm.claim",
            expected_stage: ApprovalStage::ClaimOrFund,
            expected_destination: "base:0x1111111111111111111111111111111111111111",
            live_artifact_or_args_sha256: &binding.artifact_or_args_sha256,
            actual_cost_micro_usd: 2_500_000,
            expected_currency: "USDC",
            now,
        };
        assert!(verify_approval_binding_for_execution(&binding, &base_in).is_ok());

        // ClaimOrFund can NEVER authorize FinalPublish.
        let mut publish_in = base_in.clone();
        publish_in.expected_stage = ApprovalStage::FinalPublish;
        assert_eq!(
            verify_approval_binding_for_execution(&binding, &publish_in)
                .unwrap_err()
                .code(),
            "approval_stage_mismatch"
        );

        // Policy epoch drift rejects cleanly.
        let bumped_policy = sample_policy(8);
        let mut drift_in = base_in.clone();
        drift_in.live_policy = &bumped_policy;
        assert_eq!(
            verify_approval_binding_for_execution(&binding, &drift_in)
                .unwrap_err()
                .code(),
            "policy_epoch_drift"
        );

        // Artifact digest drift rejects cleanly.
        let mut digest_in = base_in.clone();
        digest_in.live_artifact_or_args_sha256 =
            "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        assert_eq!(
            verify_approval_binding_for_execution(&binding, &digest_in)
                .unwrap_err()
                .code(),
            "artifact_digest_mismatch"
        );

        // Cost above max rejects cleanly.
        let mut cost_in = base_in.clone();
        cost_in.actual_cost_micro_usd = 2_500_001;
        assert_eq!(
            verify_approval_binding_for_execution(&binding, &cost_in)
                .unwrap_err()
                .code(),
            "approval_cost_exceeded"
        );

        // Expired binding rejects cleanly.
        let mut exp_in = base_in.clone();
        exp_in.now = now + Duration::minutes(6);
        assert_eq!(
            verify_approval_binding_for_execution(&binding, &exp_in)
                .unwrap_err()
                .code(),
            "approval_expired"
        );
    }

    #[test]
    fn signature_prefix_normalization_handles_ios_android_and_go_companion_encodings() {
        let ios = normalize_approval_signature_encoding("ecdsa-p256-sha256=MEUCIQAB+c/=").unwrap();
        assert_eq!(ios.scheme, ApprovalSignatureScheme::EcdsaP256Sha256);
        assert_eq!(ios.encoded_payload, "MEUCIQAB+c/=");

        let go_p256 = normalize_approval_signature_encoding("p256-der-base64:MEUCIQAB").unwrap();
        assert_eq!(go_p256.scheme, ApprovalSignatureScheme::EcdsaP256Sha256);
        assert_eq!(go_p256.encoded_payload, "MEUCIQAB");

        let go_ed = normalize_approval_signature_encoding("ed25519-base64:AAAA").unwrap();
        assert_eq!(go_ed.scheme, ApprovalSignatureScheme::Ed25519);
        assert_eq!(go_ed.encoded_payload, "AAAA");

        assert!(normalize_approval_signature_encoding("ecdsa-p256-sha256=").is_err());
        assert!(normalize_approval_signature_encoding("   ").is_err());
        assert!(normalize_approval_signature_encoding("bad sig!").is_err());

        assert_eq!(
            ApprovalStage::from_op_id("cloak_pack_save_handoff"),
            ApprovalStage::FinalPublish
        );
        assert_eq!(
            ApprovalStage::from_op_id("tm.claim"),
            ApprovalStage::ClaimOrFund
        );
        assert_eq!(
            ApprovalStage::from_op_id("policy.update"),
            ApprovalStage::Configure
        );
        assert_eq!(
            ApprovalStage::from_op_id("malibu.start"),
            ApprovalStage::Execute
        );
        assert!(requires_approval_binding_v3("agent_patch_apply"));
        assert_eq!(
            ApprovalStage::from_op_id("agent_patch_apply"),
            ApprovalStage::Execute
        );
    }
}
