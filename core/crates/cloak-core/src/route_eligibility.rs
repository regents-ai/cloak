//! Property-matched route eligibility and safe failover engine (`WP5`).
//!
//! Replaces coarse "same Attested tier" failover with a strict two-stage pipeline:
//! 1. **Eligibility Filter:** Match every request requirement (`plaintext_access`,
//!    `attestation_scope`, `retention_basis`, `account_linkage`, `tor_required`,
//!    `capabilities`, and evidence freshness). Unknown or stale evidence NEVER satisfies
//!    a strict requirement, and successful local redaction NEVER widens eligibility.
//! 2. **Scoped Optimization & Safe Retry:** Optimize cost/latency ONLY within the
//!    eligible set, distinguishing pre-accept transport errors from post-accept /
//!    streamed / tool-effectful requests.

use serde::{Deserialize, Serialize};

use crate::harness_adapt::GatewayPermissionMode;
use crate::security_profile::SecurityProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaintextBoundary {
    ThisDeviceOnly,
    EnclaveAfterAttestedE2ee,
    ServingHostOnly,
    GatewayAndServingHost,
}

impl PlaintextBoundary {
    /// Strictness rank (lower = stricter confidentiality boundary).
    pub const fn rank(self) -> u8 {
        match self {
            Self::ThisDeviceOnly => 0,
            Self::EnclaveAfterAttestedE2ee => 1,
            Self::ServingHostOnly => 2,
            Self::GatewayAndServingHost => 3,
        }
    }

    pub fn parse_catalog(raw: &str) -> Option<Self> {
        match raw {
            "thisDeviceOnly" | "localOnly" => Some(Self::ThisDeviceOnly),
            "enclaveAfterAttestedE2ee" => Some(Self::EnclaveAfterAttestedE2ee),
            "servingHostOnly" => Some(Self::ServingHostOnly),
            "gatewayAndServingHost" => Some(Self::GatewayAndServingHost),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttestationScope {
    None,
    GatewayHardwareOnly,
    EndToEndEnclave,
}

impl AttestationScope {
    pub const fn rank(self) -> u8 {
        match self {
            Self::None => 0,
            Self::GatewayHardwareOnly => 1,
            Self::EndToEndEnclave => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetentionBasis {
    LocalOnly,
    ZeroRetentionContract,
    ProviderStandard,
    Unknown,
}

impl RetentionBasis {
    pub fn parse_catalog(raw: &str) -> Self {
        match raw {
            "localOnly" => Self::LocalOnly,
            "zeroRetentionContract" => Self::ZeroRetentionContract,
            "providerStandard" => Self::ProviderStandard,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetryPhase {
    /// Request was never accepted by upstream (DNS/TLS/connect/503 before receipt).
    PreAcceptTransportFailure,
    /// Upstream may have charged, streamed tokens, or emitted tool effects.
    PostAcceptStreamedOrToolEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteCandidate {
    pub id: String,
    pub required_profile: SecurityProfile,
    pub plaintext_access: Option<PlaintextBoundary>,
    pub attestation_scope: AttestationScope,
    pub attestation_verified_fresh: bool,
    pub evidence_age_secs: Option<u64>,
    pub retention_basis: RetentionBasis,
    pub tor_supported: bool,
    pub allows_account_key_custody_caveat: bool,
    pub supports_tools: bool,
    pub supports_streaming: bool,
    pub healthy: bool,
    pub estimated_latency_ms: u32,
    pub estimated_cost_micro_usd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteRequirements {
    pub active_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub max_plaintext_boundary: PlaintextBoundary,
    pub min_attestation_scope: AttestationScope,
    pub max_evidence_age_secs: u64,
    pub require_zero_retention_or_local: bool,
    pub require_tor: bool,
    pub reject_account_custody_caveats: bool,
    pub require_tools: bool,
    pub require_streaming: bool,
    /// Recorded for telemetry only; successful redaction MUST NEVER relax route eligibility.
    pub local_redaction_succeeded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEligibilityDecision {
    pub eligible: bool,
    pub rejection_reason: Option<&'static str>,
}

pub fn evaluate_route_eligibility(
    candidate: &RouteCandidate,
    req: &RouteRequirements,
) -> RouteEligibilityDecision {
    if !candidate.healthy {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("route_unhealthy") };
    }
    if req.offline_session_enforced && candidate.plaintext_access != Some(PlaintextBoundary::ThisDeviceOnly) {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("offline_session_enforced") };
    }
    match (req.active_profile, candidate.required_profile) {
        (SecurityProfile::LocalOnly, SecurityProfile::LocalOnly) => {}
        (SecurityProfile::LocalOnly, _) => {
            return RouteEligibilityDecision { eligible: false, rejection_reason: Some("profile_local_only_blocked") };
        }
        (SecurityProfile::AnonCloud, SecurityProfile::PrivateCloud) => {
            return RouteEligibilityDecision { eligible: false, rejection_reason: Some("profile_anon_cloud_blocked") };
        }
        _ => {}
    }
    let Some(pt) = candidate.plaintext_access else {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("unknown_plaintext_boundary") };
    };
    if pt.rank() > req.max_plaintext_boundary.rank() {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("plaintext_boundary_widening_blocked") };
    }
    if candidate.attestation_scope.rank() < req.min_attestation_scope.rank() {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("attestation_scope_insufficient") };
    }
    if req.min_attestation_scope != AttestationScope::None {
        if !candidate.attestation_verified_fresh {
            return RouteEligibilityDecision { eligible: false, rejection_reason: Some("attestation_unverified") };
        }
        let Some(age) = candidate.evidence_age_secs else {
            return RouteEligibilityDecision { eligible: false, rejection_reason: Some("attestation_freshness_unknown") };
        };
        if age > req.max_evidence_age_secs {
            return RouteEligibilityDecision { eligible: false, rejection_reason: Some("attestation_evidence_stale") };
        }
    }
    if req.require_zero_retention_or_local
        && !matches!(candidate.retention_basis, RetentionBasis::LocalOnly | RetentionBasis::ZeroRetentionContract)
    {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("retention_basis_insufficient") };
    }
    if req.require_tor && !candidate.tor_supported {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("tor_transport_unsupported") };
    }
    if req.reject_account_custody_caveats && candidate.allows_account_key_custody_caveat {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("account_custody_caveat_rejected") };
    }
    if req.require_tools && !candidate.supports_tools {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("tools_capability_missing") };
    }
    if req.require_streaming && !candidate.supports_streaming {
        return RouteEligibilityDecision { eligible: false, rejection_reason: Some("streaming_capability_missing") };
    }
    // Explicitly ignore `req.local_redaction_succeeded`: redaction never relaxes eligibility.
    let _ = req.local_redaction_succeeded;
    RouteEligibilityDecision { eligible: true, rejection_reason: None }
}

/// Stage 1 + Stage 2: Filter strictly by requirements, then optimize cost & latency within eligible set.
pub fn select_failover_route<'a>(
    candidates: &'a [RouteCandidate],
    req: &RouteRequirements,
    retry_phase: RetryPhase,
    exclude_ids: &[&str],
) -> Result<Option<&'a RouteCandidate>, &'static str> {
    if retry_phase == RetryPhase::PostAcceptStreamedOrToolEffect {
        return Err("post_accept_retry_blocked");
    }
    let mut eligible: Vec<&RouteCandidate> = candidates
        .iter()
        .filter(|c| !exclude_ids.contains(&c.id.as_str()))
        .filter(|c| evaluate_route_eligibility(c, req).eligible)
        .collect();
    eligible.sort_by_key(|c| (c.estimated_cost_micro_usd, c.estimated_latency_ms, c.id.as_str()));
    Ok(eligible.into_iter().next())
}

/// Optional pricing, prefix-cache credit, and quota-pressure signals used strictly inside
/// Stage 2 (after Stage 1 [`evaluate_route_eligibility`] has already passed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePricingProfile {
    pub input_price_micro_per_m: u64,
    pub cached_input_price_micro_per_m: u64,
    pub output_price_micro_per_m: u64,
    pub estimated_cached_prefix_tokens: u64,
    /// Optional fraction `0.0..=1.0` of a renewable daily quota already consumed (e.g. Venice DIEM).
    pub quota_used_fraction: Option<f64>,
    /// Floor shadow price (`L`, micro-USD) when quota is fresh (`z = 0`).
    pub quota_shadow_floor_micro_usd: u64,
    /// Ceiling shadow price (`U`, micro-USD) when quota is nearly exhausted (`z -> 1`).
    pub quota_shadow_ceiling_micro_usd: u64,
}

/// Stage-2 candidate pairing immutable Stage-1 [`RouteCandidate`] requirements with dynamic
/// prefix-cache / quota pricing metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridRouteCandidate {
    pub eligibility: RouteCandidate,
    #[serde(default)]
    pub pricing: RoutePricingProfile,
    #[serde(default)]
    pub is_local_engine: bool,
}

/// Smooth primal-dual shadow price in `[floor_micro_usd, ceiling_micro_usd]` for renewable
/// daily quotas (`L + (U - L) * (e^{3z} - 1) / (e^3 - 1)`). Non-finite (`NaN`/`Inf`) inputs
/// clamp conservatively to `ceiling_micro_usd`.
pub fn quota_shadow_price_micro_usd(
    used_fraction: f64,
    floor_micro_usd: u64,
    ceiling_micro_usd: u64,
) -> u64 {
    let low = floor_micro_usd.min(ceiling_micro_usd);
    let high = floor_micro_usd.max(ceiling_micro_usd);
    if !used_fraction.is_finite() || used_fraction >= 1.0 {
        return high;
    }
    if used_fraction <= 0.0 || low == high {
        return low;
    }
    let z = used_fraction.clamp(0.0, 1.0);
    let denom = 3.0_f64.exp() - 1.0;
    let weight = ((3.0 * z).exp() - 1.0) / denom;
    if !weight.is_finite() {
        return high;
    }
    let span = (high - low) as f64;
    let delta = (span * weight.clamp(0.0, 1.0)).round();
    if !delta.is_finite() || delta <= 0.0 {
        return low;
    }
    low.saturating_add((delta as u64).min(high - low))
}

/// Computes effective turn cost (micro-USD) accounting for cached prefix hits and quota shadow
/// pricing. Falls back to `fallback_cost_micro_usd` when per-million token rates are unset.
pub fn effective_route_cost_micro_usd(
    pricing: &RoutePricingProfile,
    total_input_tokens: u64,
    est_output_tokens: u64,
    fallback_cost_micro_usd: u64,
) -> u64 {
    let has_rates = pricing.input_price_micro_per_m > 0
        || pricing.cached_input_price_micro_per_m > 0
        || pricing.output_price_micro_per_m > 0;
    let token_cost = if has_rates {
        let cached = pricing.estimated_cached_prefix_tokens.min(total_input_tokens);
        let uncached = total_input_tokens.saturating_sub(cached);
        let num: u128 = (uncached as u128)
            .saturating_mul(pricing.input_price_micro_per_m as u128)
            .saturating_add(
                (cached as u128).saturating_mul(pricing.cached_input_price_micro_per_m as u128),
            )
            .saturating_add(
                (est_output_tokens as u128).saturating_mul(pricing.output_price_micro_per_m as u128),
            );
        (num / 1_000_000).min(u64::MAX as u128) as u64
    } else {
        fallback_cost_micro_usd
    };
    let shadow = match pricing.quota_used_fraction {
        Some(z) if pricing.quota_shadow_ceiling_micro_usd > 0 => quota_shadow_price_micro_usd(
            z,
            pricing.quota_shadow_floor_micro_usd,
            pricing.quota_shadow_ceiling_micro_usd,
        ),
        _ => 0,
    };
    token_cost.saturating_add(shadow)
}

pub const DEFAULT_NIMBUS_TTFT_SLA_MS: u64 = 8_000;
pub const DEFAULT_NIMBUS_MAX_OFFLOAD_INPUT_TOKENS: u64 = 16_384;

/// Inputs for deciding whether a queued local turn may spill pre-accept to an eligible cloud route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NimbusCutoffInput {
    pub permission_mode: GatewayPermissionMode,
    pub app_local_only: bool,
    pub prompt_tokens: u64,
    pub estimated_local_queue_ttft_ms: u64,
    pub estimated_cloud_ttft_ms: u64,
    pub active_local_elephants: usize,
    pub ttft_sla_ms: u64,
    pub max_offload_input_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NimbusCutoffDecision {
    pub should_offload: bool,
    pub reason: &'static str,
}

/// Evaluates whether a local turn suffering head-of-line prefill queueing may spill BEFORE local
/// execution begins to a Stage-1-eligible cloud route. Never bypasses `LocalOnly`,
/// `OfflineSession`, per-app `local_only`, `RequestReview`, or Stage-1 attestation/privacy rules.
pub fn evaluate_local_nimbus_cutoff(
    input: &NimbusCutoffInput,
    cloud_candidate: Option<&RouteCandidate>,
    req: &RouteRequirements,
) -> NimbusCutoffDecision {
    let deny = |reason: &'static str| NimbusCutoffDecision {
        should_offload: false,
        reason,
    };
    if req.offline_session_enforced {
        return deny("offline_session_enforced");
    }
    if req.active_profile == SecurityProfile::LocalOnly {
        return deny("profile_local_only_blocked");
    }
    if input.app_local_only {
        return deny("app_local_only_blocked");
    }
    if input.permission_mode == GatewayPermissionMode::RequestReview {
        return deny("permission_request_review");
    }
    if input.prompt_tokens > input.max_offload_input_tokens {
        return deny("prompt_exceeds_offload_cap");
    }
    let Some(cloud) = cloud_candidate else {
        return deny("no_cloud_candidate");
    };
    let stage1 = evaluate_route_eligibility(cloud, req);
    if !stage1.eligible {
        return deny(stage1.rejection_reason.unwrap_or("cloud_ineligible"));
    }
    let sla = input.ttft_sla_ms.max(500);
    if input.estimated_local_queue_ttft_ms > sla
        && input.estimated_cloud_ttft_ms.saturating_mul(2) < input.estimated_local_queue_ttft_ms
    {
        let reason = if input.active_local_elephants > 0 {
            "nimbus_elephant_queue_offload"
        } else {
            "nimbus_ttft_cutoff_offload"
        };
        return NimbusCutoffDecision {
            should_offload: true,
            reason,
        };
    }
    deny("local_within_ttft_sla")
}

/// Stage 1 + Stage 2 hybrid selector balancing effective prefix/quota cost against latency using
/// `budget_alpha_pct` (`0` = cost first, `25` = balanced, `75` = speed first).
/// Never retries or hedges after accept (`RetryPhase::PostAcceptStreamedOrToolEffect`).
pub fn select_hybrid_route<'a>(
    candidates: &'a [HybridRouteCandidate],
    req: &RouteRequirements,
    retry_phase: RetryPhase,
    exclude_ids: &[&str],
    input_tokens: u64,
    est_output_tokens: u64,
    budget_alpha_pct: u8,
) -> Result<Option<(&'a HybridRouteCandidate, u64)>, &'static str> {
    if retry_phase == RetryPhase::PostAcceptStreamedOrToolEffect {
        return Err("post_accept_retry_blocked");
    }
    let eligible: Vec<(&HybridRouteCandidate, u64)> = candidates
        .iter()
        .filter(|c| !exclude_ids.contains(&c.eligibility.id.as_str()))
        .filter(|c| evaluate_route_eligibility(&c.eligibility, req).eligible)
        .map(|c| {
            let eff = effective_route_cost_micro_usd(
                &c.pricing,
                input_tokens,
                est_output_tokens,
                c.eligibility.estimated_cost_micro_usd,
            );
            (c, eff)
        })
        .collect();
    if eligible.is_empty() {
        return Ok(None);
    }
    let alpha = u128::from(budget_alpha_pct.min(100));
    let cost_weight = 100u128.saturating_sub(alpha);
    let max_cost = eligible.iter().map(|(_, cost)| *cost).max().unwrap_or(1).max(1) as u128;
    let max_lat = eligible
        .iter()
        .map(|(c, _)| u64::from(c.eligibility.estimated_latency_ms))
        .max()
        .unwrap_or(1)
        .max(1) as u128;
    let mut ranked = eligible;
    ranked.sort_by_key(|(c, eff_cost)| {
        let norm_cost = u128::from(*eff_cost).saturating_mul(10_000) / max_cost;
        let norm_lat = u128::from(c.eligibility.estimated_latency_ms).saturating_mul(10_000) / max_lat;
        let score = cost_weight
            .saturating_mul(norm_cost)
            .saturating_add(alpha.saturating_mul(norm_lat));
        (score, *eff_cost, c.eligibility.estimated_latency_ms, c.eligibility.id.as_str())
    });
    Ok(ranked.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near_candidate() -> RouteCandidate {
        RouteCandidate {
            id: "near".into(),
            required_profile: SecurityProfile::PrivateCloud,
            plaintext_access: Some(PlaintextBoundary::EnclaveAfterAttestedE2ee),
            attestation_scope: AttestationScope::EndToEndEnclave,
            attestation_verified_fresh: true,
            evidence_age_secs: Some(30),
            retention_basis: RetentionBasis::ZeroRetentionContract,
            tor_supported: true,
            allows_account_key_custody_caveat: false,
            supports_tools: true,
            supports_streaming: true,
            healthy: true,
            estimated_latency_ms: 420,
            estimated_cost_micro_usd: 1_200,
        }
    }

    fn phala_candidate() -> RouteCandidate {
        RouteCandidate {
            id: "phala".into(),
            required_profile: SecurityProfile::PrivateCloud,
            plaintext_access: Some(PlaintextBoundary::GatewayAndServingHost),
            attestation_scope: AttestationScope::GatewayHardwareOnly,
            attestation_verified_fresh: true,
            evidence_age_secs: Some(30),
            retention_basis: RetentionBasis::ZeroRetentionContract,
            tor_supported: true,
            allows_account_key_custody_caveat: false,
            supports_tools: true,
            supports_streaming: false,
            healthy: true,
            estimated_latency_ms: 250,
            estimated_cost_micro_usd: 500,
        }
    }

    fn orbio_candidate() -> RouteCandidate {
        RouteCandidate {
            id: "orbio_incognito".into(),
            required_profile: SecurityProfile::PrivateCloud,
            plaintext_access: Some(PlaintextBoundary::EnclaveAfterAttestedE2ee),
            attestation_scope: AttestationScope::EndToEndEnclave,
            attestation_verified_fresh: true,
            evidence_age_secs: Some(45),
            retention_basis: RetentionBasis::ZeroRetentionContract,
            tor_supported: true,
            allows_account_key_custody_caveat: true,
            supports_tools: true,
            supports_streaming: true,
            healthy: true,
            estimated_latency_ms: 300,
            estimated_cost_micro_usd: 900,
        }
    }

    fn malibu_free_candidate() -> RouteCandidate {
        RouteCandidate {
            id: "malibu".into(),
            required_profile: SecurityProfile::PrivateCloud,
            plaintext_access: Some(PlaintextBoundary::GatewayAndServingHost),
            attestation_scope: AttestationScope::None,
            attestation_verified_fresh: false,
            evidence_age_secs: None,
            retention_basis: RetentionBasis::ProviderStandard,
            tor_supported: false,
            allows_account_key_custody_caveat: false,
            supports_tools: true,
            supports_streaming: true,
            healthy: true,
            estimated_latency_ms: 120,
            estimated_cost_micro_usd: 0,
        }
    }

    #[test]
    fn strict_e2ee_never_silently_downgrades_to_phala_gateway_or_free_malibu() {
        let candidates = vec![near_candidate(), phala_candidate(), orbio_candidate(), malibu_free_candidate()];
        let strict_req = RouteRequirements {
            active_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            max_plaintext_boundary: PlaintextBoundary::EnclaveAfterAttestedE2ee,
            min_attestation_scope: AttestationScope::EndToEndEnclave,
            max_evidence_age_secs: 300,
            require_zero_retention_or_local: true,
            require_tor: true,
            reject_account_custody_caveats: true,
            require_tools: true,
            require_streaming: false,
            local_redaction_succeeded: true, // Even with successful redaction, never widens!
        };
        // With NEAR excluded (e.g. outage), Phala (gateway-only), Orbio (custody caveat), and Malibu (free plaintext) are ALL rejected!
        let picked = select_failover_route(
            &candidates,
            &strict_req,
            RetryPhase::PreAcceptTransportFailure,
            &["near"],
        )
        .unwrap();
        assert!(picked.is_none());

        // When Orbio's custody caveat is explicitly accepted, Orbio becomes eligible while Phala remains rejected.
        let mut allow_orbio = strict_req.clone();
        allow_orbio.reject_account_custody_caveats = false;
        let picked2 = select_failover_route(
            &candidates,
            &allow_orbio,
            RetryPhase::PreAcceptTransportFailure,
            &["near"],
        )
        .unwrap();
        assert_eq!(picked2.map(|c| c.id.as_str()), Some("orbio_incognito"));
    }

    #[test]
    fn stale_evidence_and_post_accept_retries_fail_closed() {
        let mut stale_near = near_candidate();
        stale_near.evidence_age_secs = Some(901);
        let req = RouteRequirements {
            active_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            max_plaintext_boundary: PlaintextBoundary::EnclaveAfterAttestedE2ee,
            min_attestation_scope: AttestationScope::EndToEndEnclave,
            max_evidence_age_secs: 300,
            require_zero_retention_or_local: true,
            require_tor: false,
            reject_account_custody_caveats: false,
            require_tools: false,
            require_streaming: false,
            local_redaction_succeeded: false,
        };
        assert_eq!(
            evaluate_route_eligibility(&stale_near, &req).rejection_reason,
            Some("attestation_evidence_stale")
        );
        let fresh = vec![near_candidate()];
        assert_eq!(
            select_failover_route(&fresh, &req, RetryPhase::PostAcceptStreamedOrToolEffect, &[]),
            Err("post_accept_retry_blocked")
        );
    }
}
