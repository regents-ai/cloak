//! Shared dev-only `/break-ui` data-boundary preview fixtures for the 5 advanced Private Funds
//! panels (`Aztec`, `SEAL`, `Zama`, `Monerium`, `Tacit`).
//!
//! Honesty invariant: `BreakUiMode::Normal` ALWAYS returns `None` and NEVER fabricates balances,
//! signers, attestations, handoffs, or pending operations.

use std::sync::Arc;

use cloak_core::aztec::{
    AztecNetwork, ZkMoneyFundingQuote, ZkMoneyHandleLookup, ZkMoneyInspectedLink,
};
use cloak_core::monerium::{
    MoneriumAccountKind, MoneriumChain, MoneriumEnvironment, MoneriumOrderIntent,
};
use cloak_core::seal::SealBalanceSnapshot;
use cloak_core::seal_exec::SealSignerStatus;
use cloak_core::starfish_journal::StarfishJournalView;
use cloak_core::starfish_live::{PqCoverageReport, VanityBatchResult};
use cloak_core::zama::ZamaNetwork;
use cloak_desktop_service::domains::wallet_review::{
    private_funds_policy::SealBackupGate,
    seal_backend::{ResolvedSealBinary, SealBoundQuote, SealRailDiskState},
};
use cloak_desktop_service::{AztecServiceSnapshot, MoneriumServiceSnapshot, ZamaServiceSnapshot};
use cloak_ui_kit::{BreakUiMode, QrMatrix};

pub(super) struct AztecPreview {
    pub snapshot: AztecServiceSnapshot,
    pub handle_lookup: Option<ZkMoneyHandleLookup>,
    pub funding_quote: Option<ZkMoneyFundingQuote>,
    pub inspected_link: Option<ZkMoneyInspectedLink>,
    pub generated_request_link: Option<String>,
    pub active_handoff_qr: Option<(String, String, Option<Arc<QrMatrix>>)>,
}

pub(super) struct SealPreview {
    pub disk: SealRailDiskState,
    pub backup_gate: SealBackupGate,
    pub resolved_binary: Option<ResolvedSealBinary>,
    pub binary_note: Option<String>,
    pub signer: Option<SealSignerStatus>,
    pub balances: Option<SealBalanceSnapshot>,
    pub own_seal_address: Option<String>,
    pub quote: Option<SealBoundQuote>,
    pub last_dry_run_summary: Option<String>,
    pub last_payment_file: Option<String>,
    pub last_rfq_precommitment: Option<String>,
}

pub(super) struct MoneriumPreview {
    pub snapshot: MoneriumServiceSnapshot,
    pub prepared_order: Option<MoneriumOrderIntent>,
}

pub(super) struct TacitPreview {
    pub journal_view: Option<Arc<StarfishJournalView>>,
    pub archive_summary: String,
    pub pq_report: Option<PqCoverageReport>,
    pub vanity_best: Option<VanityBatchResult>,
    pub vanity_iterations: u64,
    pub prover_binary_verified: bool,
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
mod imp {
    use super::*;
    pub(super) fn aztec(_: BreakUiMode, _: AztecNetwork) -> Option<AztecPreview> {
        None
    }
    pub(super) fn seal(_: BreakUiMode) -> Option<SealPreview> {
        None
    }
    pub(super) fn zama(_: BreakUiMode, _: ZamaNetwork) -> Option<ZamaServiceSnapshot> {
        None
    }
    pub(super) fn monerium(
        _: BreakUiMode,
        _: MoneriumEnvironment,
        _: MoneriumChain,
        _: MoneriumAccountKind,
        _: u64,
    ) -> Option<MoneriumPreview> {
        None
    }
    pub(super) fn tacit(_: BreakUiMode, _: &str) -> Option<TacitPreview> {
        None
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod fiat_pq;

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod imp {
    use super::*;
    use std::collections::BTreeMap;
    use std::time::Instant;

    use chrono::{Duration, Utc};
    use cloak_core::approval_contract::{ApprovalBindingV3, ApprovalStage};
    use cloak_core::aztec::{
        AztecActionGraph, AztecActionGraphInput, AztecFiatCurrency, AztecTargetAsset,
        AztecZkTlsAction, AztecZkTlsHandoffSession, AztecZkTlsScheme, AztecZkTlsStatus,
        V3RequestLinkInput, ZkMoneyFundingAsset, ZkMoneyOxideVerification, ZkMoneyProfile,
        encode_v3_request_link, inspect_zkmoney_url,
    };
    use cloak_core::seal::{SealBalanceRow, SealPendingPayment};
    use cloak_core::seal_exec::SealVerifiedBinary;
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::storage::{SecretBacking, SecretBackingStatus};
    use cloak_core::zama::journal::ZamaVerifiedWrapperCache;
    use cloak_core::zama::{
        SEPOLIA_USDC_ADDRESS, ZamaAgentBalanceGrant, ZamaAgentProposal, ZamaDecryptionGrant,
        ZamaDecryptionScope, ZamaGrantStatus, ZamaJournal, ZamaOperationKind, ZamaOperationPhase,
        ZamaOperationRecord, ZamaOperatorGrant, ZamaProposalStatus, ZamaTokenObserverPolicy,
        ZamaWrapperVerificationStatus, build_zama_disclosure_summary, evaluate_zama_egress,
        reviewed_zama_deployment,
    };
    use cloak_desktop_service::domains::aztec::{
        AztecAuthWitView, AztecBridgeClaimView, AztecTokenBalanceView, AztecTxView,
    };
    use cloak_desktop_service::domains::wallet_review::seal_backend::{
        SealBinarySource, SealDeploymentBackup, SealQuoteKind, deployment_id,
    };
    use cloak_ui_kit::{BreakUiHarness as H, Format, QrCard};
    use uuid::Uuid;

    pub(super) const HEX: &str = "9f4e2a8c7d10b4c6f891a2e554d0c7e138b6a192e5f0d8a3c4b712e904a6c11f";
    pub(super) const EVM: &str = "0x1111111111111111111111111111111111111111";
    const WRAP: &str = "0x2222222222222222222222222222222222222222";
    pub(super) const IBAN: &str = "MT84MALT011000012345MTLCAST001S";
    pub(super) const PICK: for<'a> fn(bool, &'a str, &'a str) -> &'a str = Format::pick;

    pub(super) fn flags(m: BreakUiMode, huge_n: usize) -> Option<(bool, bool, bool, usize)> {
        if m == BreakUiMode::Normal {
            return None;
        }
        let (e, w, h) = (
            m == BreakUiMode::Empty,
            m == BreakUiMode::WorstCase,
            m == BreakUiMode::Huge,
        );
        let n = match m {
            BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase => 3,
            BreakUiMode::Huge => huge_n,
            BreakUiMode::Normal => 0,
        };
        Some((e, w, h, n))
    }

    pub(super) fn binding(op: &str, dest: &str, epoch: u64) -> ApprovalBindingV3 {
        let sha = format!("sha256:{HEX}");
        ApprovalBindingV3 {
            schema_version: 3,
            approval_id: Uuid::from_u128(0x1234_5678),
            operation_kind: op.into(),
            stage: ApprovalStage::Execute,
            destination: dest.into(),
            artifact_or_args_sha256: sha.clone(),
            max_cost_micro_usd: 25_000_000,
            currency: "USD".into(),
            expires_at_rfc3339: (Utc::now() + Duration::minutes(15)).to_rfc3339(),
            policy_epoch: epoch,
            posture_hash: sha,
            challenge_nonce: "preview-nonce-01".into(),
            approving_principal_id: Uuid::from_u128(0xABCD_EF01),
            approving_device_id: "breakui-preview-device".into(),
        }
    }

    pub(super) fn aztec(mode: BreakUiMode, network: AztecNetwork) -> Option<AztecPreview> {
        let (empty, worst, _, count) = flags(mode, 16)?;
        let (now, hex0) = (Utc::now(), format!("0x{HEX}"));
        let (now_iso, exp_iso) = (now.to_rfc3339(), (now + Duration::minutes(20)).to_rfc3339());
        let balances: Vec<_> = (0..count.min(6))
            .map(|i| AztecTokenBalanceView {
                symbol: if worst && i == 0 {
                    "OXDAI-STRESS".into()
                } else if i == 0 {
                    "OXDAI".into()
                } else {
                    format!("TOK{i}")
                },
                contract_address: format!("0x{:064x}", 0x100 + i),
                balance_atomic: if worst && i == 0 {
                    "999999999999999999999999999".into()
                } else {
                    format!("{}000000000000000000", (i + 1) * 25)
                },
                decimals: 18,
            })
            .collect();
        let pending_claims: Vec<_> = (0..count)
            .map(|i| AztecBridgeClaimView {
                claim_id: format!("claim-{i:04}-abcdef1234567890"),
                symbol: "OXDAI".into(),
                amount_atomic: PICK(
                    worst && i == 0,
                    "2500000000000000000000",
                    "100000000000000000000",
                )
                .into(),
                status: PICK(i % 3 == 1, "outcome_unknown", "prepared").into(),
            })
            .collect();
        let authwits: Vec<_> = (0..count)
            .map(|i| AztecAuthWitView {
                id: format!("aw-{i:04}"),
                caller_address: format!("0x{:064x}", 0x500 + i),
                action_label: if worst && i == 0 {
                    format!(
                        "transfer_in_private · {} · {}",
                        H::WORST_NAME,
                        H::WORST_MARKUP
                    )
                } else {
                    "transfer_in_private".into()
                },
                status: PICK(i % 2 == 0, "active", "expiring").into(),
            })
            .collect();
        let handoffs: Vec<_> = (0..count)
            .map(|i| {
                let status = match i % 4 {
                    0 => AztecZkTlsStatus::AwaitingDesktopApproval,
                    1 => AztecZkTlsStatus::ProvingAztecNote,
                    2 => AztecZkTlsStatus::IntentReady,
                    _ => AztecZkTlsStatus::SettledShielded,
                };
                let w0 = worst && i == 0;
                AztecZkTlsHandoffSession {
                    session_id: format!("zktls-{i:04}-{HEX}"),
                    status,
                    action: AztecZkTlsAction::Fund,
                    network: network.wire_name().into(),
                    is_preview_network: network != AztecNetwork::Mainnet,
                    fiat_rail: "Revolut".into(),
                    revolut_revtag: Some(PICK(w0, "@aleksandra_long", "@jo").into()),
                    revolut_pay_url: None,
                    expected_amount_display: PICK(w0, "€99,999.99 EUR", "€50.00 EUR").into(),
                    fiat_currency: AztecFiatCurrency::Eur,
                    fiat_amount_minor: if w0 { 9_999_999 } else { 5_000 },
                    target_asset: AztecTargetAsset::Oxdai,
                    zk_tls_scheme: AztecZkTlsScheme::PeerTeeNitroV3,
                    notary_label: if w0 {
                        format!("Nitro TEE · {}", H::WORST_VIETNAMESE)
                    } else {
                        "AWS Nitro TEE v3".into()
                    },
                    intent_hash: hex0.clone(),
                    recipient_commitment: hex0.clone(),
                    aztec_recipient_short: Some("0x1111…2222".into()),
                    qr_url: Some(format!("cloak://zktls/preview-{i}")),
                    tor_routed: true,
                    local_proof_verified: status == AztecZkTlsStatus::AwaitingDesktopApproval,
                    verified_trust_anchor: Some("AWS Nitro Root CA G1".into()),
                    proof_commitment: Some(hex0.clone()),
                    nullifier_hash: None,
                    approval_id: None,
                    claim_account: None,
                    claim_id: (status == AztecZkTlsStatus::ProvingAztecNote)
                        .then(|| format!("claim-{i:04}")),
                    deposit_nonce: Some(i as u64 + 1),
                    secret_hash_hex: Some(hex0.clone()),
                    claim_started: status == AztecZkTlsStatus::ProvingAztecNote,
                    note_commitment: None,
                    tx_hash: None,
                    memo_tag: Some(PICK(w0, H::WORST_CJK_RTL, "coffee").into()),
                    revision: 1,
                    created_at: now_iso.clone(),
                    expires_at: exp_iso.clone(),
                    updated_at: now_iso.clone(),
                    error_message: (worst && i == 1)
                        .then(|| "Proof expired before PXE claim.".into()),
                }
            })
            .collect();
        let oxide = (!empty).then(|| ZkMoneyOxideVerification {
            verified_at_unix: now.timestamp(),
            pcr0_matches_on_chain: !worst,
            on_chain_pcr0_hash_hex: hex0.clone(),
            expected_pcr0_hash_hex: hex0.clone(),
            portal_rollup_version: Some(6),
            portal_tx_cap_atomic: Some("2500000000000000000000".into()),
            portal_available_atomic: Some("184000000000000000000000".into()),
            portal_global_limit_atomic: Some("250000000000000000000000".into()),
        });
        let action_graph = AztecActionGraph::evaluate(&AztecActionGraphInput {
            network,
            online: !empty,
            tor_available: !empty,
            pack_installed: !empty,
            has_local_helper_binary: !empty,
            has_wallet: !empty,
            account_open: !empty,
            needs_reconcile: worst,
            funded_token_count: balances.len(),
            pending_claim_count: pending_claims.len(),
            active_authwit_count: authwits.len(),
            oxide_verified: oxide.as_ref().is_some_and(|o| o.pcr0_matches_on_chain),
            pending_handoff_count: handoffs.len(),
            ..Default::default()
        });
        let tag = PICK(worst, "aleksandra-northwind", "jo");
        let gen_link = (!empty)
            .then(|| {
                encode_v3_request_link(&V3RequestLinkInput {
                    requester_tag: tag,
                    amount_atomic: if worst { 99_999 } else { 25 } * 1_000_000_000_000_000_000u128,
                    token_symbol: "DAI",
                    token_decimals: 18,
                    note: Some(PICK(worst, H::WORST_NAME, "Split bill")),
                    network_id: network.wire_name(),
                    requester_address_hex: None,
                    expires_at_unix_ms: None,
                })
            })
            .flatten();
        let inspected_link = gen_link.as_deref().and_then(inspect_zkmoney_url);
        let qr_url = format!(
            "https://regents.sh/handoff/zktls#v=1&sid=preview-{}&net={}",
            mode.id(),
            network.wire_name()
        );
        let active_handoff_qr = (!empty).then(|| {
            let qr = QrCard::encode(qr_url.as_bytes());
            (format!("zktls-{}-{HEX}", mode.id()), qr_url, qr)
        });
        let snapshot = AztecServiceSnapshot {
            network,
            helper_staged: !empty,
            helper_running: !empty,
            has_wallet: !empty,
            account_open: !empty,
            account_address: (!empty).then(|| hex0.clone()),
            account_type: (!empty).then(|| "Schnorr (SQLCipher)".into()),
            needs_reconcile: worst,
            synced_block: if empty {
                0
            } else if worst {
                21_482_913
            } else {
                4_208
            },
            balances,
            pending_claims,
            authwits,
            recent_txs: if empty {
                Vec::new()
            } else {
                vec![AztecTxView {
                    tx_id: "az-tx-01".into(),
                    kind: "send".into(),
                    status: PICK(worst, "outcome_unknown", "confirmed").into(),
                    tx_hash: Some(hex0.clone()),
                    updated_at: now_iso,
                }]
            },
            oxide,
            action_graph,
            handoffs,
            tor_available: !empty,
            service_generation: 1,
            policy_epoch: 1,
        };
        let handle = format!("{tag}.{}", ZkMoneyProfile::ENS_DOMAIN);
        Some(AztecPreview {
            snapshot,
            handle_lookup: (!empty).then(|| ZkMoneyHandleLookup::Resolved {
                bare_tag: tag.into(),
                handle,
                l1_oxide_account: EVM.into(),
                l2_address: hex0,
                rollup_version: 6,
                has_sipa_stealth_key: true,
                is_current_rollup: !worst,
            }),
            funding_quote: (!empty)
                .then(|| {
                    ZkMoneyFundingQuote::evaluate(
                        ZkMoneyFundingAsset::Dai,
                        PICK(worst, "9999.99", "250.00"),
                        Some("2500000000000000000000"),
                    )
                    .ok()
                })
                .flatten(),
            inspected_link,
            generated_request_link: gen_link,
            active_handoff_qr,
        })
    }

    pub(super) fn seal(mode: BreakUiMode) -> Option<SealPreview> {
        let (empty, worst, huge, pay_n) = flags(mode, 12)?;
        let mut disk = SealRailDiskState::default();
        let backup_gate = if empty {
            SealBackupGate::NotExported
        } else {
            let path = if worst {
                format!(
                    "/Users/aleksandra/{}/seal-sepolia-backup.json",
                    H::WORST_SHORT_NAME
                )
            } else {
                "/Users/owner/Backups/seal-sepolia-backup.json".into()
            };
            let bkp = SealDeploymentBackup {
                path: path.clone(),
                sha256_hex: HEX.into(),
                mode_octal: "0600".into(),
                verified_by_binary_sha256: HEX.into(),
                verified_at_unix: Utc::now().timestamp().max(0) as u64,
                stale_reason: worst.then(|| "Newer shielded notes exist since last export.".into()),
            };
            disk.backups_by_deployment.insert(deployment_id(), bkp);
            if worst {
                SealBackupGate::ExportedUnverified { backup_path: path }
            } else {
                SealBackupGate::VerifiedByBinary {
                    backup_sha256_prefix: HEX[..12].into(),
                    binary_sha256_prefix: HEX[..12].into(),
                }
            }
        };
        let row = |id: &str, sym: &str, m: &str, s: &str, a: &str| SealBalanceRow {
            position_id: id.into(),
            token: SEPOLIA_USDC_ADDRESS.into(),
            symbol: sym.into(),
            decimals: 6,
            mode: m.into(),
            shares: s.into(),
            assets: a.into(),
        };
        let balances = (!empty).then(|| SealBalanceSnapshot {
            block: PICK(worst, "21482913", "7410220").into(),
            block_hash: format!("0x{HEX}"),
            idle_balances: vec![row(
                "usdc-idle",
                "USDC",
                "idle",
                PICK(worst, "999999999999999", "250000000"),
                PICK(worst, "999999999999999", "250000000"),
            )],
            aave_earn_balances: vec![row(
                "usdc-aave",
                "aUSDC",
                "aave",
                PICK(worst, "420000000000", "100000000"),
                PICK(worst, "428910123456", "102150000"),
            )],
            note_count: if huge {
                1_284
            } else if worst {
                42
            } else {
                1
            },
            reserved_note_count: if worst { 7 } else { 0 },
            payments: (0..pay_n)
                .map(|i| SealPendingPayment {
                    direction: PICK(i % 2 == 0, "incoming", "outgoing").into(),
                    status: PICK(i % 2 == 0, "claimable", "pending_reclaim").into(),
                    commitment: format!("0x{:064x}", 0xA000 + i),
                    position: "usdc-idle".into(),
                    shares: PICK(worst && i == 0, "99999999999", "50000000").into(),
                    source: "preview".into(),
                })
                .collect(),
        });
        Some(SealPreview {
            disk,
            backup_gate,
            resolved_binary: (!empty).then(|| {
                (
                    SealVerifiedBinary {
                        executable_path:
                            "/Library/Application Support/Cloak/packs/anon_funds_seal/seal".into(),
                        sha256_hex: HEX.into(),
                        size_bytes: 18_432_000,
                    },
                    SealBinarySource::RuntimePack,
                )
            }),
            binary_note: empty.then(|| "No SEAL worker binary staged yet.".into()),
            signer: (!empty).then(|| SealSignerStatus {
                configured: true,
                address: Some(EVM.into()),
                backing: SecretBackingStatus::from_backing(SecretBacking::MacosKeychain),
            }),
            balances,
            own_seal_address: (!empty).then(|| {
                if worst {
                    format!("SEAL_{}", "a1b2c3d4e5f60718".repeat(109))
                } else {
                    format!("SEAL_{HEX}{HEX}")
                }
            }),
            quote: worst.then(|| SealBoundQuote {
                kind: SealQuoteKind::Deposit,
                position_id: "usdc-idle".into(),
                dest_position_id: None,
                amount_atomic: "250000000".into(),
                recipient_lower: None,
                quoted_out_atomic: "249850000".into(),
                min_out_atomic: "248600000".into(),
                out_decimals: 6,
                out_symbol: "USDC".into(),
                created_at: Instant::now(),
            }),
            last_dry_run_summary: worst
                .then(|| "Dry-run: 3 notes consolidated into 1 spendable note.".into()),
            last_payment_file: (!empty).then(|| "/tmp/seal-payment-0600-preview.json".into()),
            last_rfq_precommitment: (!empty).then(|| format!("0x{HEX}")),
        })
    }

    pub(super) fn zama(mode: BreakUiMode, network: ZamaNetwork) -> Option<ZamaServiceSnapshot> {
        let (empty, worst, _, n) = flags(mode, 12)?;
        let (now, sha) = (Utc::now(), format!("sha256:{HEX}"));
        let (now_iso, exp_iso) = (now.to_rfc3339(), (now + Duration::hours(24)).to_rfc3339());
        let obs = if worst {
            ZamaTokenObserverPolicy::Appointed {
                observer_address: "0x3333333333333333333333333333333333333333".into(),
                checked_at_block: 7_482_913,
                checked_at_rfc3339: now_iso.clone(),
                holder_revocable: false,
            }
        } else {
            ZamaTokenObserverPolicy::NoneDetected {
                checked_at_block: 7_482_913,
                checked_at_rfc3339: now_iso.clone(),
                holder_revocable: false,
            }
        };
        let mut journal = ZamaJournal::default();
        if !empty {
            journal.verified_wrappers.push(ZamaVerifiedWrapperCache {
                network,
                underlying_address: SEPOLIA_USDC_ADDRESS.into(),
                wrapper_address: WRAP.into(),
                verification_status: ZamaWrapperVerificationStatus::VerifiedValid,
                observer_policy: obs.clone(),
                checked_at: now_iso.clone(),
            });
            for i in 0..n {
                let w0 = worst && i == 0;
                journal.decryption_grants.push(ZamaDecryptionGrant {
                    grant_id: format!("dec-{i:04}"),
                    delegate_address: format!("0x{:040x}", 0x3000 + i),
                    label: if w0 {
                        format!("{} · {}", H::WORST_NAME, H::WORST_MARKUP)
                    } else {
                        format!("Auditor #{i}")
                    },
                    scope: ZamaDecryptionScope::ContractScoped {
                        wrapper_address: WRAP.into(),
                    },
                    expires_at_unix: Some(now.timestamp() + 86_400),
                    status: if i % 2 == 0 {
                        ZamaGrantStatus::Active
                    } else {
                        ZamaGrantStatus::Expired
                    },
                    holder_revocable: true,
                });
                journal.operator_grants.push(ZamaOperatorGrant {
                    grant_id: format!("opg-{i:04}"),
                    operator_address: format!("0x{:040x}", 0x4000 + i),
                    label: PICK(w0, H::WORST_EMAIL, "Payroll Bot").into(),
                    wrapper_address: WRAP.into(),
                    valid_until_unix: now.timestamp() + 86_400,
                    status: ZamaGrantStatus::Active,
                    holder_revocable: true,
                    budget_cap_caveat: "Operator can move up to full wrapper balance until expiry."
                        .into(),
                });
                journal.agent_balance_grants.push(ZamaAgentBalanceGrant {
                    grant_id: format!("ag-{i:04}"),
                    caller_label: PICK(w0, H::WORST_ZWJ_EMOJI, "Local Coding Agent").into(),
                    network,
                    wrapper_address: WRAP.into(),
                    granted_at: now_iso.clone(),
                    expires_at: exp_iso.clone(),
                    revoked: i % 3 == 2,
                });
                let phase = match i % 4 {
                    0 => ZamaOperationPhase::ReadyToFinish,
                    1 => ZamaOperationPhase::Submitted,
                    2 => ZamaOperationPhase::Complete,
                    _ => ZamaOperationPhase::Failed,
                };
                journal.operations.push(ZamaOperationRecord {
                    op_id: format!("zop-{i:04}-{HEX}"),
                    network,
                    kind: if i % 2 == 0 {
                        ZamaOperationKind::ConvertToPublic
                    } else {
                        ZamaOperationKind::ConfidentialTransfer
                    },
                    phase,
                    asset_symbol: "cUSDC".into(),
                    wrapper_address: WRAP.into(),
                    underlying_token: Some(SEPOLIA_USDC_ADDRESS.into()),
                    recipient: Some(EVM.into()),
                    public_transition_amount_atomic: Some("25000000".into()),
                    tx_hash: Some(format!("0x{HEX}")),
                    unwrap_request_id: Some(format!("req-{i}")),
                    burnt_amount_handle: None,
                    finalize_tx_hash: None,
                    approval_binding_digest: Some(sha.clone()),
                    needs_reconcile_on_reopen: phase == ZamaOperationPhase::Submitted,
                    note: Some(if w0 {
                        format!("{} \u{202E}0xevil", H::WORST_VIETNAMESE)
                    } else {
                        "Decryption proof ready for finalization.".into()
                    }),
                    error_message: (phase == ZamaOperationPhase::Failed)
                        .then(|| "Relayer timeout; reconcile before retrying.".into()),
                    created_at: now_iso.clone(),
                    updated_at: now_iso.clone(),
                });
                journal.proposals.push(ZamaAgentProposal {
                    proposal_id: format!("zprop-{i:04}"),
                    batch_id: None,
                    batch_label: w0.then(|| "Q4-Payroll-Stress".into()),
                    network,
                    asset_symbol: "cUSDC".into(),
                    wrapper_address: WRAP.into(),
                    recipient: format!("0x{:040x}", 0x6000 + i),
                    amount_atomic: PICK(w0, "999999999999", "5000000").into(),
                    max_fee_wei: "5000000000000000".into(),
                    max_cost_micro_usd: 5_000_000,
                    proposed_by: PICK(w0, H::WORST_EMAIL, "claude-code").into(),
                    rationale: if w0 {
                        format!("{} · {}", H::WORST_CJK_RTL, H::WORST_MARKUP)
                    } else {
                        "Monthly contributor invoice".into()
                    },
                    status: ZamaProposalStatus::PendingOwnerApproval,
                    policy_epoch: 1,
                    posture_hash: sha.clone(),
                    step_a_digest: sha.clone(),
                    step_b_digest: sha.clone(),
                    disclosure: build_zama_disclosure_summary(1, &obs, false),
                    created_at: now_iso.clone(),
                    expires_at: exp_iso.clone(),
                });
            }
        }
        let mut volatile_balances = BTreeMap::new();
        if !empty {
            volatile_balances.insert(
                WRAP.into(),
                PICK(worst, "999999999999999", "125000000").into(),
            );
        }
        Some(ZamaServiceSnapshot {
            network,
            wallet_address: (!empty).then(|| EVM.into()),
            is_watch_only: false,
            saved_signers: if empty {
                Vec::new()
            } else {
                vec![
                    EVM.into(),
                    "0x4444444444444444444444444444444444444444".into(),
                ]
            },
            has_original_signer: !empty,
            has_relayer_api_key: !empty,
            worker_staged: !empty,
            deployment: reviewed_zama_deployment(network),
            egress: evaluate_zama_egress(
                SecurityProfile::PrivateCloud,
                false,
                true,
                Some("socks5h://127.0.0.1:9050"),
                network,
                !empty,
            ),
            journal,
            volatile_balances,
            service_generation: 1,
            policy_epoch: 1,
        })
    }
}

pub(super) fn aztec_preview(mode: BreakUiMode, network: AztecNetwork) -> Option<AztecPreview> {
    imp::aztec(mode, network)
}

pub(super) fn seal_preview(mode: BreakUiMode) -> Option<SealPreview> {
    imp::seal(mode)
}

pub(super) fn zama_preview(mode: BreakUiMode, network: ZamaNetwork) -> Option<ZamaServiceSnapshot> {
    imp::zama(mode, network)
}

pub(super) fn monerium_preview(
    mode: BreakUiMode,
    env: MoneriumEnvironment,
    chain: MoneriumChain,
    account_kind: MoneriumAccountKind,
    policy_epoch: u64,
) -> Option<MoneriumPreview> {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        fiat_pq::monerium(mode, env, chain, account_kind, policy_epoch)
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        imp::monerium(mode, env, chain, account_kind, policy_epoch)
    }
}

pub(super) fn tacit_preview(mode: BreakUiMode, addr: &str) -> Option<TacitPreview> {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        fiat_pq::tacit(mode, addr)
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        imp::tacit(mode, addr)
    }
}
