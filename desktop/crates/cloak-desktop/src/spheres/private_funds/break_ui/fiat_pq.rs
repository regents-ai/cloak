//! Monerium & Tacit `/break-ui` data-boundary preview fixtures (dev-only).

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{Duration, Utc};
use cloak_core::monerium::{
    ClearSignPreviewInput, MoneriumAccountKind, MoneriumBalance, MoneriumChain,
    MoneriumDailySpendSummary, MoneriumEnvironment, MoneriumIban, MoneriumJournal, MoneriumOrder,
    MoneriumOrderDraft, MoneriumOrderIntent, MoneriumOrderKind, MoneriumOrderPhase,
    MoneriumOrderState, MoneriumProposalStatus, MoneriumRecipientKind, MoneriumSessionStatus,
    build_clear_sign_preview, evaluate_monerium_egress, format_eur_cents,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::starfish::STARFISH_EXAMPLE_LANDER;
use cloak_core::starfish_journal::{
    StarfishJournal, StarfishJournalView, StarfishOpKind, StarfishOpPhase, StarfishOpRecord,
    StarfishRecoveredNote,
};
use cloak_core::starfish_live::{
    ERC8810_PQ_REGISTRY, PqChainStatus, PqCoverageReport, StarfishLivePool, StarfishLiveSnapshot,
    VanityBatchResult, VanityScheme,
};
use cloak_desktop_service::MoneriumServiceSnapshot;
use cloak_pack_private_crypto::tacit::journal_summary_line;
use cloak_ui_kit::{BreakUiHarness as H, BreakUiMode};

use super::imp::{EVM, HEX, IBAN, PICK, binding, flags};
use super::{MoneriumPreview, TacitPreview};

pub(super) fn monerium(
    mode: BreakUiMode,
    env: MoneriumEnvironment,
    chain: MoneriumChain,
    account_kind: MoneriumAccountKind,
    policy_epoch: u64,
) -> Option<MoneriumPreview> {
    let (empty, worst, _, n) = flags(mode, 10)?;
    let now = Utc::now();
    let (now_iso, today, exp_iso) = (
        now.to_rfc3339(),
        now.date_naive().to_string(),
        (now + Duration::minutes(15)).to_rfc3339(),
    );
    let mut journal = MoneriumJournal::default();
    let mut prepared_order = None;
    if !empty {
        journal.balances.push(MoneriumBalance {
            chain,
            address: EVM.into(),
            currency: "eur".into(),
            amount: PICK(worst, "9999999.99", "1250.50").into(),
            amount_cents: if worst { 999_999_999 } else { 125_050 },
        });
        for i in 0..n {
            let w0 = worst && i == 0;
            journal.ibans.push(MoneriumIban {
                iban: IBAN.into(),
                bic: PICK(worst && i == 1, "", "MALTMTMT").into(),
                address: EVM.into(),
                chain: chain.wire_name_for(env).into(),
                profile: format!("prof-{i}"),
                state: PICK(i == 0, "approved", "pending").into(),
                name: PICK(w0, H::WORST_NAME, "Main IBAN").into(),
                email_notifications: true,
            });
            let r_name = PICK(w0, "Aleksandra Wisniewska-Kowalczyk Northwind Ltd", "Jo");
            let cents = if w0 { 125_000 } else { 4_250 };
            let ok_prev = build_clear_sign_preview(&ClearSignPreviewInput {
                env,
                chain,
                account_kind,
                source_address: EVM,
                recipient_name: r_name,
                recipient_iban: IBAN,
                amount_cents: cents,
                memo: Some(PICK(worst, "Invoice Q4 — Northwind", "Rent")),
                is_first_time_iban: worst,
                via_tor: true,
                placed_at: now,
            });
            if let Ok(prev) = ok_prev {
                let phase = match i % 3 {
                    0 => MoneriumOrderPhase::Prepared,
                    1 => MoneriumOrderPhase::Reconciling,
                    _ => MoneriumOrderPhase::Submitted,
                };
                let intent = MoneriumOrderIntent {
                    intent_id: format!("mon-int-{i:04}"),
                    idempotency_key: format!("idem-{i:04}"),
                    environment: env,
                    chain,
                    account_kind,
                    source_address: EVM.into(),
                    recipient_name: if w0 {
                        format!("{r_name} \u{202E}evil")
                    } else {
                        r_name.into()
                    },
                    recipient_kind: MoneriumRecipientKind::Company,
                    recipient_country: Some("MT".into()),
                    recipient_iban: IBAN.into(),
                    amount_cents: cents,
                    memo: Some("Preview wire".into()),
                    phase,
                    preview: prev.clone(),
                    approval_binding: binding("monerium.sepa_redeem.v3", IBAN, policy_epoch),
                    source_draft_id: (i == 0).then(|| format!("mon-draft-{i:04}")),
                    reservation_day: Some(today.clone()),
                    release_confirmed: false,
                    monerium_order_id: (phase != MoneriumOrderPhase::Prepared)
                        .then(|| format!("ord-{i:04}")),
                    provider_profile: Some("prof-0".into()),
                    provider_tx_hash: None,
                    error_message: None,
                    created_at: now_iso.clone(),
                    updated_at: now_iso.clone(),
                };
                if w0 {
                    prepared_order = Some(intent.clone());
                }
                journal.intents.push(intent);
                journal.drafts.push(MoneriumOrderDraft {
                    draft_id: format!("mon-draft-{i:04}"),
                    environment: env,
                    chain,
                    account_kind,
                    source_address: EVM.into(),
                    recipient_name: r_name.into(),
                    recipient_kind: MoneriumRecipientKind::Company,
                    recipient_country: Some("MT".into()),
                    recipient_iban: IBAN.into(),
                    amount_cents: cents,
                    memo: Some("Invoice #42".into()),
                    rationale: if w0 {
                        format!("{} · {}", H::WORST_EMAIL, H::WORST_MARKUP)
                    } else {
                        "Quarterly vendor settlement".into()
                    },
                    proposed_by: "local-agent".into(),
                    status: MoneriumProposalStatus::PendingOwnerApproval,
                    policy_epoch,
                    preview: prev,
                    created_at: now_iso.clone(),
                    expires_at: exp_iso.clone(),
                });
            }
        }
        journal.orders.push(MoneriumOrder {
            id: "mon-ord-preview-1".into(),
            profile: "prof-0".into(),
            kind: MoneriumOrderKind::Redeem,
            state: MoneriumOrderState::Processed,
            amount: "42.50".into(),
            currency: "eur".into(),
            chain: chain.wire_name_for(env).into(),
            address: EVM.into(),
            counterpart: None,
            memo: Some("Settled preview".into()),
            tx_hash: Some(format!("0x{HEX}")),
            placed_at: now_iso.clone(),
            updated_at: now_iso.clone(),
        });
        journal.last_synced_at = Some(now_iso);
    }
    let (used, limit) = (
        if empty {
            0
        } else if worst {
            495_000
        } else {
            4_250
        },
        500_000,
    );
    let rem = limit - used;
    let snapshot = MoneriumServiceSnapshot {
        environment: env,
        configured_client_id: (!empty).then(|| "cloak-preview-client".into()),
        client_id_source: (!empty).then(|| "Local Keychain".into()),
        use_tor: true,
        active_wallet_address: (!empty).then(|| EVM.into()),
        session: MoneriumSessionStatus {
            revision: 1,
            environment: env,
            connected: !empty,
            has_pending_oauth: false,
            client_id: PICK(empty, "", "cloak-preview-client").into(),
            expires_at_unix: Some(now.timestamp() + 3600),
            user_id: (!empty).then(|| "usr-preview-1".into()),
            email: (!empty).then(|| PICK(worst, H::WORST_EMAIL, "owner@example.test").into()),
            name: (!empty).then(|| PICK(worst, H::WORST_NAME, "Jo").into()),
            default_profile: (!empty).then(|| "prof-0".into()),
            profile_state: (!empty).then(|| "approved".into()),
        },
        egress: evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            Some("socks5h://127.0.0.1:9050"),
            env,
            true,
            false,
        ),
        journal,
        daily_spend: MoneriumDailySpendSummary {
            environment: env,
            utc_day: today,
            used_cents: used,
            limit_cents: limit,
            remaining_cents: rem,
            used_formatted: format_eur_cents(used),
            limit_formatted: format_eur_cents(limit),
            remaining_formatted: format_eur_cents(rem),
        },
        production_unlocked: !empty && !worst,
        has_pending_oauth_callback: false,
        loopback_listening: false,
        last_oauth_error: worst.then(|| {
            format!(
                "OAuth PKCE state mismatch ({}) \u{202E}evil",
                H::WORST_MARKUP
            )
        }),
        service_generation: 1,
        policy_epoch,
    };
    Some(MoneriumPreview {
        snapshot,
        prepared_order,
    })
}

pub(super) fn tacit(mode: BreakUiMode, addr: &str) -> Option<TacitPreview> {
    let (empty, worst, huge, n) = flags(mode, 12)?;
    let now = Utc::now();
    let (now_ts, now_iso) = (now.timestamp().max(0) as u64, now.to_rfc3339());
    let (mut journal, mut totals_map) = (StarfishJournal::default(), BTreeMap::new());
    if !empty {
        journal.last_live_snapshot = Some(StarfishLiveSnapshot {
            fetched_at_unix: now_ts,
            rpc_host: "ethereum-rpc.example.test".into(),
            height: if worst { 21_482_913 } else { 42_100 },
            last_landed_unix: now_ts.saturating_sub(42),
            last_block_time_unix: now_ts.saturating_sub(12),
            queued: if huge { 1_284 } else { 18 },
            queue_done: if huge { 1_200 } else { 17 },
            pending_queue: if worst { 1_284 } else { 1 },
            ziren_active: true,
            sp1_active: !worst,
            dropping_verifier: None,
            drop_at_unix: 0,
            retired: false,
            successor: None,
            frozen: false,
            stuck: false,
            backlogged: worst,
            lander: STARFISH_EXAMPLE_LANDER.into(),
            current_leader: format!("0x{HEX}"),
            pools: vec![StarfishLivePool {
                symbol: "ETH".into(),
                pool_units: 420_000_000,
                shares_units: 400_000_000,
                cap_units: Some(1_000_000_000),
                pool_formatted: PICK(worst, "999,999.9999 ETH", "420.00 ETH").into(),
                cap_formatted: "1,000,000.00 ETH".into(),
                utilization_bps: Some(4200),
                share_price_e6: 1_050_000,
                share_price_formatted: "1.050000".into(),
                yield_formatted: "4.85%".into(),
            }],
        });
        for i in 0..n {
            let (w0, bm) = (worst && i == 0, format!("starfish-bm-{i:04}"));
            let t = BTreeMap::from([("ETH".into(), PICK(w0, "999999.12345678", "1.25").into())]);
            totals_map.insert(
                bm.clone(),
                PICK(
                    w0,
                    "999,999.12345678 ETH (public archive)",
                    "1.25 ETH (public archive)",
                )
                .into(),
            );
            journal.notes.push(StarfishRecoveredNote {
                lander: STARFISH_EXAMPLE_LANDER.into(),
                bookmark: bm,
                item: format!("item-{i:04}"),
                block: if w0 { 21_482_913 } else { 42_000 + i },
                position: i + 1,
                destination: format!("0x{:040x}", 0x7000 + i),
                example: i == 0,
                chain_id: 1,
                totals: t,
                discovered_at: now_iso.clone(),
            });
            let phase = match i % 3 {
                0 => StarfishOpPhase::AwaitingExecution,
                1 => StarfishOpPhase::Submitted,
                _ => StarfishOpPhase::Confirmed,
            };
            journal.operations.push(StarfishOpRecord {
                op_id: format!("sf-op-{i:04}"),
                kind: if i % 2 == 0 {
                    StarfishOpKind::StarfishExit
                } else {
                    StarfishOpKind::StarfishPrivateSend
                },
                phase,
                asset: "ETH".into(),
                amount_human: PICK(w0, "999,999.5", "0.5").into(),
                destination: EVM.into(),
                memo: String::new(),
                binary_sha256: None,
                approval_binding: binding("tacit.starfish.exit", EVM, 1),
                approval_binding_digest: format!("sha256:{HEX}"),
                needs_reconcile_on_reopen: phase == StarfishOpPhase::Submitted,
                tx_hash: Some(format!("0x{HEX}")),
                note: None,
                error_message: (worst && i == 1).then(|| "Interrupted RPC read.".into()),
                created_at: now_iso.clone(),
                updated_at: now_iso.clone(),
            });
        }
    }
    let view = Arc::new(StarfishJournalView {
        needs_reconcile_count: journal
            .operations
            .iter()
            .filter(|o| o.needs_reconcile_on_reopen)
            .count(),
        active_op_count: journal.operations.len(),
        journal,
        destination_totals_by_bookmark: totals_map,
        recovery_advisory: None,
        live_policy_epoch: Some(1),
    });
    let pq_addr = if addr.trim().is_empty() {
        EVM
    } else {
        addr.trim()
    };
    Some(TacitPreview {
        archive_summary: journal_summary_line(&view, None),
        journal_view: (!empty).then_some(view),
        pq_report: (!empty).then(|| PqCoverageReport {
            account: pq_addr.into(),
            registry: ERC8810_PQ_REGISTRY.into(),
            fetched_at_unix: now_ts,
            protected_count: if worst { 1 } else { 4 },
            total_chains: 4,
            contested_count: u8::from(worst),
            chains: vec![PqChainStatus {
                chain_id: 1,
                chain_name: "Ethereum".into(),
                rpc_host: "ethereum-rpc.example.test".into(),
                status: PICK(worst, "contested", "protected").into(),
                registered: true,
                permanent: !worst,
                contested: worst,
                key_authorized: true,
                account_kind: "EOA".into(),
                algorithm: "ML-DSA-65".into(),
                commitment: Some(format!("0x{HEX}")),
                rotation_hash: None,
                registered_at_unix: now_ts,
                updated_at_unix: now_ts,
                contested_at_unix: if worst { now_ts } else { 0 },
                nonce: 1,
                error: None,
            }],
        }),
        vanity_best: (!empty).then(|| VanityBatchResult {
            scheme: VanityScheme::TacitCreate3,
            salt: format!("0x{HEX}"),
            predicted_address: "0x00000084a1c92e71f23b9001d234567890abcdef".into(),
            leading_zero_bits: if worst { 24 } else { 1 },
            leading_zero_bytes: if worst { 3 } else { 0 },
            total_zero_bytes: if worst { 6 } else { 1 },
            calldata_gas_saved: if worst { 1_284 } else { 12 },
            iterations_run: 512,
            next_nonce: if worst { 51_200 } else { 1 },
            elapsed_ms: 14,
        }),
        vanity_iterations: if empty {
            0
        } else if worst {
            51_200
        } else {
            1
        },
        prover_binary_verified: !empty && !worst,
    })
}
