//! Dev-only `/break-ui` data-boundary preview fixtures for `Work -> Arkhai SCM`.
//!
//! Honesty invariant: `BreakUiMode::Normal` ALWAYS returns `None` and NEVER fabricates escrows,
//! orderbook listings, wallets, agreements, or agent proposals.

use cloak_core::arkhai::{
    ArkhaiSnapshot, ArkhaiWalletStatus, ComputeRouteRecommendation, LiveOrderbookSnapshot,
    QuoteExtractionResult,
};
use cloak_ui_kit::BreakUiMode;

pub(super) struct ArkhaiPreview {
    pub snapshot: ArkhaiSnapshot,
    pub orderbook: Option<LiveOrderbookSnapshot>,
    pub wallet_address: Option<String>,
    pub wallet_status: Option<ArkhaiWalletStatus>,
    pub route: Option<ComputeRouteRecommendation>,
    pub extraction: Option<QuoteExtractionResult>,
    pub contact_reveal: Option<String>,
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(super) fn arkhai_preview(_: BreakUiMode) -> Option<ArkhaiPreview> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub(super) fn arkhai_preview(mode: BreakUiMode) -> Option<ArkhaiPreview> {
    if mode == BreakUiMode::Normal {
        return None;
    }
    use chrono::{Duration, Utc};
    use cloak_core::arkhai::{
        AgentDealProposal, AlkahestDeal, AlkahestSettlementOutcome, AlkahestStage, ArbiterKind,
        ArkhaiActionBlocker, ArkhaiActionGraph, ArkhaiEvidenceState, ArkhaiGpu, ArkhaiNetwork,
        ArkhaiProposalStatus, ArkhaiUserConfig, ComputeIntentRequest, DealTerms,
        LiveRegistryDescriptor, ScmAgreementRecord, ScmAgreementStage, ScmBuyerIdentity,
        ScmCatalogEntry, ScmDomainKind, ScmOfferingMode, ScmRegistryEntry, ScmScheme,
        ScmSellerListingRecord, ScmSellerListingStatus, ScmSettlementMechanism, ScmStopRule,
        compiled_arkhai_contracts, evaluate_arkhai_network_posture, extract_and_scrub_quotes,
        route_compute_intent,
    };
    use cloak_core::security_profile::SecurityProfile;
    use cloak_ui_kit::{BreakUiHarness as H, Format};
    use std::collections::HashMap;

    const HEX: &str = "9f4e2a8c7d10b4c6f891a2e554d0c7e138b6a192e5f0d8a3c4b712e904a6c11f";
    const EVM: &str = "0x1111111111111111111111111111111111111111";
    const REG: &str = "https://registry.arkhai.example.test/v3";
    const PICK: for<'a> fn(bool, &'a str, &'a str) -> &'a str = Format::pick;

    let now = Utc::now();
    let (now_iso, future_iso, past_iso) = (
        now.to_rfc3339(),
        (now + Duration::hours(6)).to_rfc3339(),
        (now - Duration::hours(2)).to_rfc3339(),
    );
    let (empty, worst, huge) = (
        mode == BreakUiMode::Empty,
        mode == BreakUiMode::WorstCase,
        mode == BreakUiMode::Huge,
    );
    let n = match mode {
        BreakUiMode::Empty | BreakUiMode::Normal => 0,
        BreakUiMode::One => 1,
        BreakUiMode::WorstCase => 3,
        BreakUiMode::Huge => 10,
    };
    let (hex0, sha) = (format!("0x{HEX}"), format!("sha256:{HEX}"));
    let posture = evaluate_arkhai_network_posture(SecurityProfile::PrivateCloud, false, true);
    let (mut registries, mut deals, mut agreements) = (Vec::new(), Vec::new(), Vec::new());
    let (mut seller_listings, mut proposals, mut catalog_entries) =
        (Vec::new(), Vec::new(), Vec::new());

    if !empty {
        registries.push(ScmRegistryEntry {
            url: REG.into(),
            label: Some(if worst {
                format!("Northwind SCM Registry · {}", H::WORST_NAME)
            } else {
                "Primary SCM Registry".into()
            }),
            authority_name: Some("Arkhai Preview".into()),
            pinned_principals: Vec::new(),
            schema_id: Some("scm-compute-v3".into()),
            enabled: true,
            filter_spec_etag: None,
        });
        for i in 0..n {
            let (w0, api) = (worst && i == 0, i % 3 == 2);
            let ref_name = if w0 {
                format!("{} · {}", H::WORST_NAME, H::WORST_MARKUP)
            } else if i == 1 && worst {
                H::WORST_SHORT_NAME.into()
            } else {
                format!("h200-node-{:02}", i + 1)
            };
            catalog_entries.push(ScmCatalogEntry {
                listing_id: format!("list-{i:04}"),
                reference: ref_name.clone(),
                registry_url: REG.into(),
                registry_authority: Some("Arkhai Preview".into()),
                storefront_url: Some(if w0 {
                    H::WORST_URL.into()
                } else {
                    format!("https://seller-{i}.arkhai.example.test")
                }),
                domain_kind: if api {
                    ScmDomainKind::ApiCredits
                } else {
                    ScmDomainKind::Compute
                },
                offering_mode: if api {
                    ScmOfferingMode::ApiCredits
                } else {
                    ScmOfferingMode::Vm
                },
                gpu_model: (!api).then(|| "NVIDIA H200 SXM".into()),
                gpu_tier: (!api).then_some(ArkhaiGpu::H200),
                gpu_count: if api {
                    0
                } else if w0 {
                    8
                } else {
                    1
                },
                vcpu_count: Some(64),
                ram_gb: Some(512),
                disk_gb: Some(2000),
                region: Some(PICK(w0, "eu-central-long-zone-a", "us-east").into()),
                gpu_interconnect: Some("NVLink".into()),
                capacity_backing: Some("dedicated".into()),
                asking_rate_display: api.then(|| "$25.00 / 1k credits".into()),
                asking_rate_asset: Some("USDC".into()),
                hourly_vm_cents: (!api).then_some(if w0 { 9_999_900 } else { 385 }),
                fees_cents: if w0 { 12_500 } else { 25 },
                max_hours: 72,
                settlement_mechanisms: vec!["alkahest-v1".into()],
                settlement_chains: vec![1, 84532],
                alkahest_supported: true,
                has_rate_structure: true,
                has_signed_publication: true,
                api_service_name: api.then(|| "Private Inference Credits".into()),
                api_base_url: api.then(|| "https://api.seller.example.test/v1".into()),
                api_openapi_url: None,
                api_description: None,
                warnings: Vec::new(),
            });
            let stage = match i % 4 {
                0 => AlkahestStage::EscrowLocked,
                1 => AlkahestStage::Disputed,
                2 => AlkahestStage::Demand,
                _ => AlkahestStage::Fulfilled,
            };
            let terms = DealTerms {
                reference: ref_name.clone(),
                gpu: ArkhaiGpu::H200,
                gpu_count: if w0 { 8 } else { 1 },
                hours: if w0 { 24 } else { 4 },
                hourly_vm_cents: if w0 { 416_666 } else { 385 },
                fees_cents: if w0 { 1_600 } else { 25 },
                total_cents: if w0 { 99_999_999 } else { 1_565 },
                cap_u256_hex: hex0.clone(),
                reclaim_deadline_utc: if w0 || stage == AlkahestStage::Disputed {
                    past_iso.clone()
                } else {
                    future_iso.clone()
                },
                approval_digest_a: sha.clone(),
                approval_digest_b: sha.clone(),
            };
            deals.push(AlkahestDeal {
                deal_id: format!("deal-{i:04}"),
                terms: terms.clone(),
                max_exposure_after_reclaim_cents: 0,
                arbiter_kind: ArbiterKind::HardwareTruthProbe,
                stage,
                evidence_state: ArkhaiEvidenceState::LiveVerified,
                step_a_approved_at_utc: Some(now_iso.clone()),
                step_b_approved_at_utc: Some(now_iso.clone()),
                hardware_report: None,
                receipt: None,
                proposal_source: Some("local-agent".into()),
                network: ArkhaiNetwork::BaseSepolia,
                live_broadcast: true,
                escrow_contract: Some("0x3333333333333333333333333333333333333333".into()),
                token_address: Some("0x4444444444444444444444444444444444444444".into()),
                arbiter_address: None,
                escrow_uid: (stage != AlkahestStage::Demand).then(|| hex0.clone()),
                approve_tx_hash: None,
                escrow_tx_hash: Some(hex0.clone()),
                reclaim_tx_hash: None,
                arbiter_tx_hash: None,
                fulfillment_uid: None,
                broadcast_status: w0.then(|| "pendingReceipt".into()),
                last_reconciled_at_utc: Some(now_iso.clone()),
                settlement_outcome: (worst && i == 1)
                    .then_some(AlkahestSettlementOutcome::ManualRequired),
            });
            agreements.push(ScmAgreementRecord {
                agreement_id: format!("ag-{i:04}"),
                negotiation_id: Some(format!("neg-{i:04}")),
                request_id: format!("req-{i:04}"),
                listing_id: format!("list-{i:04}"),
                reference: ref_name.clone(),
                storefront_url: format!("https://seller-{i}.arkhai.example.test"),
                domain_kind: ScmDomainKind::Compute,
                mechanism: if i % 2 == 0 {
                    ScmSettlementMechanism::AlkahestV1
                } else {
                    ScmSettlementMechanism::ContactExchangeV1
                },
                stage: match i % 4 {
                    0 => ScmAgreementStage::Active,
                    1 => ScmAgreementStage::Settling,
                    2 => ScmAgreementStage::Negotiating,
                    _ => ScmAgreementStage::Failed,
                },
                vcpu_count: Some(16),
                ram_gb: Some(64),
                disk_gb: Some(250),
                duration_hours: 4,
                recurring_prepaid: i % 2 == 0,
                stop_rule: ScmStopRule::StartedPeriod,
                agreed_amount_display: Some(PICK(w0, "$999,999.99", "$15.65").into()),
                obligation_ref: Some(hex0.clone()),
                reservation_id: Some(format!("res-{i:04}")),
                api_base_url: None,
                door_provider_id: None,
                contact_redacted: false,
                last_status_note: Some(PICK(w0, H::WORST_CJK_RTL, "Escrow verified.").into()),
                updated_at_utc: now_iso.clone(),
            });
            seller_listings.push(ScmSellerListingRecord {
                local_id: format!("sell-{i:04}"),
                remote_listing_id: Some(format!("rem-{i:04}")),
                request_id: format!("sreq-{i:04}"),
                target_url: REG.into(),
                domain_kind: ScmDomainKind::Compute,
                offering_mode: ScmOfferingMode::Vm,
                title: ref_name,
                gpu_model: Some("NVIDIA H200".into()),
                gpu_count: 1,
                hourly_cents: 385,
                mechanisms: vec![ScmSettlementMechanism::AlkahestV1],
                status: match i % 3 {
                    0 => ScmSellerListingStatus::Published,
                    1 => ScmSellerListingStatus::Paused,
                    _ => ScmSellerListingStatus::Draft,
                },
                updated_at_utc: now_iso.clone(),
            });
            proposals.push(AgentDealProposal {
                proposal_id: format!("aprop-{i:04}"),
                caller_label: PICK(w0, H::WORST_EMAIL, "claude-code").into(),
                is_remote: i % 2 == 1,
                terms,
                rationale: if w0 {
                    format!("{} · {}", H::WORST_VIETNAMESE, H::WORST_MARKUP)
                } else {
                    "Overnight H200 benchmark verification run.".into()
                },
                status: match i % 3 {
                    0 => ArkhaiProposalStatus::PendingOwnerApproval,
                    1 => ArkhaiProposalStatus::Approved,
                    _ => ArkhaiProposalStatus::Rejected,
                },
                approval_binding_v3: None,
                approval_binding_sha256: Some(sha.clone()),
            });
        }
    }

    let action_graph = ArkhaiActionGraph {
        stage: PICK(empty, "setup", PICK(worst, "reconcile", "ready")).into(),
        headline: PICK(
            empty,
            "Configure Arkhai registry",
            "Arkhai SCM preview ready",
        )
        .into(),
        next_step: "Inspect Market, Deals, Sell, and Agents tabs in BreakUI preview.".into(),
        blockers: Vec::new(),
        available_agent_tools: vec![
            "cloak_arkhai_route_intent".into(),
            "cloak_arkhai_compare_quotes".into(),
            "cloak_arkhai_propose_deal".into(),
        ],
        blocked_agent_tools: if empty || worst {
            vec![ArkhaiActionBlocker {
                code: "live_escrow_owner_required".into(),
                summary: "Agents cannot lock or release live Alkahest escrows directly.".into(),
                human_action: "Review ERC-7730 terms in Deals and confirm with OS presence.".into(),
            }]
        } else {
            Vec::new()
        },
        expired_demand_count: usize::from(worst),
        expired_proposal_count: 0,
        in_flight_tx_count: if empty {
            0
        } else if huge {
            1_284
        } else if worst {
            7
        } else {
            1
        },
        disputed_awaiting_deadline_count: usize::from(worst),
    };
    let pending_proposal_count = if empty {
        0
    } else if huge {
        17
    } else {
        proposals
            .iter()
            .filter(|p| p.status == ArkhaiProposalStatus::PendingOwnerApproval)
            .count()
    };
    let snapshot = ArkhaiSnapshot {
        evidence_state: ArkhaiEvidenceState::LiveVerified,
        honesty_notice: "BreakUI preview fixture — zero live escrows or funds touched.".into(),
        posture,
        config: ArkhaiUserConfig {
            network: ArkhaiNetwork::BaseSepolia,
            live_mode: !empty,
            registry_url: Some(REG.into()),
            custom_rpc_url: None,
            registries,
        },
        contracts: compiled_arkhai_contracts(),
        active_deal_count: if empty {
            0
        } else if huge {
            1_284
        } else {
            deals.len()
        },
        reclaimable_deal_count: if empty {
            0
        } else if huge {
            42
        } else {
            1
        },
        pending_proposal_count,
        deals,
        proposals,
        action_graph,
        buyer_identity: (!empty).then(|| ScmBuyerIdentity {
            scheme: ScmScheme::Ed25519,
            identifier: "preview-ed25519-id".into(),
            principal: format!("ed25519:{HEX}"),
            storage: "Local Keychain".into(),
        }),
        agreements,
        seller_listings,
    };
    let orderbook = (!empty).then(|| LiveOrderbookSnapshot {
        registry_url: REG.into(),
        fetched_at_utc: now_iso,
        from_cache: false,
        descriptor: None,
        listings: Vec::new(),
        dropped_injection_count: if worst { 14 } else { 1 },
        scrubbed_secret_count: if worst { 3 } else { 1 },
        live_per_gpu_hourly_cents: HashMap::new(),
        protocol_version: 3,
        descriptors: vec![LiveRegistryDescriptor {
            registry_url: REG.into(),
            name: Some("Primary SCM Registry".into()),
            domains: vec!["compute".into(), "api-credits".into()],
            admission: Some("open".into()),
            verified_descriptor: true,
            authority_name: Some("Arkhai Preview".into()),
            authority_principals: Vec::new(),
            operator_identity: None,
            schema_id: Some("scm-compute-v3".into()),
            schema_version: Some("0.5.0".into()),
            access_posture: None,
            acquisition_pointer: None,
            write_gated: false,
            rfqs_offered: true,
            rfq_retention_seconds: Some(3600),
            account_issuers: Vec::new(),
            signature_verified: true,
            filter_spec_etag: None,
        }],
        catalog_entries,
        registry_errors: if worst {
            vec!["https://unreachable.example.test timed out after 8s.".into()]
        } else {
            Vec::new()
        },
    });
    let wallet_status = (!empty).then(|| ArkhaiWalletStatus {
        network: ArkhaiNetwork::BaseSepolia,
        chain_id: 84532,
        rpc_url: "https://sepolia.base.org".into(),
        wallet_address: EVM.into(),
        eth_balance_wei: "50000000000000000".into(),
        eth_balance_display: PICK(worst, "999.9999 ETH", "0.0500 ETH").into(),
        usdc_balance_micro: if worst { 999_999_990_000 } else { 250_000_000 },
        usdc_balance_display: PICK(worst, "999,999.99 USDC", "250.00 USDC").into(),
        usdc_allowance_micro: 100_000_000,
        usdc_allowance_display: "100.00 USDC".into(),
        has_minimum_gas: true,
        escrow_contract: Some("0x3333333333333333333333333333333333333333".into()),
        usdc_contract: "0x4444444444444444444444444444444444444444".into(),
        live_escrow_supported: true,
    });
    let route = (!empty).then(|| {
        let mut rec = route_compute_intent(&ComputeIntentRequest {
            workload_label: "BreakUI Preview".into(),
            required_vram_gb: if worst { 141 } else { 80 },
            hours: 4,
            max_budget_cents: 50_000,
            prefer_private_weights: worst,
            needs_dedicated_vm: worst,
            host_ram_gb_override: Some(32),
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            has_tor_socket: true,
        });
        if mode == BreakUiMode::One {
            rec.rails.truncate(1);
        }
        rec
    });
    let extraction = (!empty)
        .then(|| {
            let sample =
                "northwind-h200: 1 x H200 for 4 hours at $3.85/hr + $0.25 fees (dedicated)";
            extract_and_scrub_quotes(sample, ArkhaiGpu::H200, 1, 4, now, &[], &[]).ok()
        })
        .flatten();
    Some(ArkhaiPreview {
        snapshot,
        orderbook,
        wallet_address: (!empty).then(|| EVM.into()),
        wallet_status,
        route,
        extraction,
        contact_reveal: worst.then(|| format!("Signal: {} · {}", H::WORST_NAME, H::WORST_EMAIL)),
    })
}
