//! Shared cross-rail overlays rendered ONCE inside `VaultWorkbench`:
//! ERC-7730 Clear-Sign, USB HID Hardware Signer, Allowance Manager (4-state), Privacy Audit, Seed.

use std::path::PathBuf;

#[cfg(any(test, feature = "fixture-pilot"))]
use super::state::FixtureSweep;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    CustomAllowanceTarget, DEFAULT_USDC_SPENDERS, LiveAllowanceEntry, LiveClearSignDispatchOutcome,
    SeedCreateResult, SeedImportResult, VaultBackupResult, VaultRestoreResult, ZcashCreateResult,
    ZcashRestoreResult, ZeroizingText,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, HARDWARE_SIGNER_BOUNDARY_NOTICE, PrivateClearSignPlan,
    PrivateFundsPostureDecision, PrivateFundsRailId, evaluate_safe_zodiac_policy,
};
use cloak_desktop_service::{ActivityOutcome, DesktopService, PresenceEvidence, ServiceError};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, ConfirmSheet, EmptyState, FormPageBuilder, Format, NoticeTone,
    PageHeader, PostureBanner, PrivacyBadgeTone, Row, StatusPill, UiSurface, VirtualList,
    WindowStore,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::*;
use wallet_clear_sign_core::parse_eip55_or_hex_address;

use crate::spheres::shared_integration::{
    plain_sel_row, readout_row, session_online_unlocked, spawn_owner_presence_op, wipe_opt_secret,
    wipe_secret_string,
};
use crate::workspace::WorkspaceWindow;

use super::RailClearSignSpec;
use super::models::{activity_outcome_badge, allowances_for_mode, hardware_devices_for_mode};
use super::rail_panels::{ppv2_chain_meta, railgun_chain_meta};
use super::shell::{choice_bar, flex_in};
use super::state::{
    ActivePrivateModal, AllowanceItem, PrivateFundsUiState, SAFE_ZODIAC_CAP_MICRO_USD,
    StagedConfirmEffect, WalletRead, copy_owned_secret_to_clipboard, ensure_window_inputs,
    is_known_mainnet, parse_nonzero_evm_addr, scrub_owned_clipboard_if_matching, with_window_state,
};

const HW_MIN_FW_ROWS: [(&str, &str, &str); 3] = [
    (
        "Ledger Nano S",
        "End-of-life hardware blocked from derivation & clear-sign",
        "Blocked (EOL)",
    ),
    (
        "Ledger Nano S Plus / X / Stax / Flex",
        "USB cable only · Ethereum App >= 1.11.0",
        "USB HID",
    ),
    (
        "Trezor One / T / Safe 3 / Safe 5",
        "USB HID messages 452/464 vector-verified",
        "USB HID",
    ),
];

enum SeedJob {
    Create {
        zcash: bool,
    },
    Open {
        zcash: bool,
        phrase: ZeroizingText,
        chain_id: u64,
        import_gen: Option<u64>,
    },
    Export {
        zcash: bool,
        pass: ZeroizingText,
    },
    Restore {
        path: PathBuf,
        pass: ZeroizingText,
    },
}

enum SeedReply {
    EvmCreated(SeedCreateResult),
    ZcashCreated(ZcashCreateResult),
    EvmOpened(SeedImportResult),
    ZcashRestored(ZcashRestoreResult),
    Backup(VaultBackupResult),
    Restored(VaultRestoreResult),
}

fn run_seed_work(
    svc: DesktopService,
    pres: PresenceEvidence,
    job: SeedJob,
) -> Result<SeedReply, ServiceError> {
    match job {
        SeedJob::Create { zcash: true } => {
            svc.create_zcash_seed(&pres).map(SeedReply::ZcashCreated)
        }
        SeedJob::Create { zcash: false } => svc
            .create_evm_shielded_seed(&pres)
            .map(SeedReply::EvmCreated),
        SeedJob::Open {
            zcash: true,
            phrase,
            ..
        } => svc
            .restore_zcash_seed(&phrase, None, &pres)
            .map(SeedReply::ZcashRestored),
        SeedJob::Open {
            zcash: false,
            phrase,
            chain_id,
            ..
        } => svc
            .import_evm_shielded_seed(&phrase, chain_id, &pres)
            .map(SeedReply::EvmOpened),
        SeedJob::Export { zcash: true, pass } => svc
            .export_zcash_recovery_backup(&pass, &pres)
            .map(SeedReply::Backup),
        SeedJob::Export { zcash: false, pass } => svc
            .export_cloakvault_backup(&pass, &pres)
            .map(SeedReply::Backup),
        SeedJob::Restore { path, pass } => svc
            .restore_cloakvault_backup(&path, &pass, &pres)
            .map(SeedReply::Restored),
    }
}

fn apply_seed_reply(s: &mut PrivateFundsUiState, reply: SeedReply) -> String {
    match reply {
        SeedReply::ZcashCreated(mut c) => {
            let ua = std::mem::take(&mut c.unified_address);
            s.recovery.zcash_seed = Some(std::mem::take(&mut c.mnemonic24));
            s.runtime.zcash_unified_address = (!ua.is_empty()).then_some(ua);
            s.runtime.zcash_spendable_zatoshis = 0;
            s.runtime.zcash_unknown_outcome_txs.clear();
            (s.runtime.zcash_synced_height, s.runtime.zcash_tip_height) = (0, 0);
            format!(
                "Created 24-word Zcash Orchard seed (birthday {}). Record offline, then wipe.",
                c.birthday_height
            )
        }
        SeedReply::EvmCreated(mut c) => {
            s.recovery.evm_seed = Some(std::mem::take(&mut c.phrase));
            format!(
                "Generated {}-word EVM seed in volatile RAM. Record it offline, then wipe.",
                c.word_count
            )
        }
        SeedReply::ZcashRestored(r) => {
            s.runtime.zcash_unified_address =
                (!r.unified_address.is_empty()).then_some(r.unified_address);
            (
                s.runtime.zcash_synced_height,
                s.runtime.zcash_tip_height,
                s.runtime.zcash_spendable_zatoshis,
            ) = (0, 0, 0);
            s.runtime.zcash_unknown_outcome_txs = r.pending_txids;
            format!(
                "Restored Zcash Orchard wallet ({}, birthday {}). Balance unknown until synced.",
                r.network, r.birthday_height
            )
        }
        SeedReply::EvmOpened(o) => {
            s.runtime.chain_id = Some(o.chain_id);
            s.runtime.public_address = o.public_address;
            s.runtime.private_address =
                (!o.private_address.is_empty()).then_some(o.private_address);
            format!(
                "Opened EVM shielded wallet {} (chain {}, block {}).",
                o.wallet_id, o.chain_id, o.synced_block
            )
        }
        SeedReply::Backup(b) => {
            let msg = format!("{} (SHA-256 {}…)", b.summary, b.sha256_prefix);
            s.recovery.last_backup = Some(b);
            msg
        }
        SeedReply::Restored(r) => {
            if r.imported_count > 0 {
                clear_wallet_reviews(s);
            }
            format!(
                "Restored {} wallet(s) ({} duplicate skipped; {} total in store).",
                r.imported_count, r.skipped_duplicates, r.total_wallets
            )
        }
    }
}

fn finish_req(slot: &mut Option<u64>, seq: u64) -> bool {
    slot.take_if(|id| *id == seq).is_some()
}

fn all_acked(st: &PrivateFundsUiState, plan: &PrivateClearSignPlan) -> bool {
    plan.required_acks
        .iter()
        .all(|(id, _)| st.cs.acks.contains(id))
}

fn apply_allowance_scan(s: &mut PrivateFundsUiState, entries: Vec<LiveAllowanceEntry>) {
    use AllowanceBadgeState::{RevokePending, RevokedVerified};
    let count = entries.len();
    s.allow.chain_ids.clear();
    s.allow.items.clear();
    for mut e in entries {
        s.allow.chain_ids.insert(e.id.clone(), e.chain_id);
        if e.state != RevokedVerified
            && let Some((_, prior)) = s.allow.pending_revokes.get_mut(&e.id)
        {
            *prior = e.state;
            e.state = RevokePending;
        }
        s.allow.items.push(AllowanceItem {
            id: e.id,
            token_symbol: e.token_symbol,
            token_decimals: e.token_decimals,
            token_address: e.token_address,
            spender_label: e.spender_label,
            spender_address: e.spender_address,
            amount_display: e.amount_display,
            state: e.state,
        });
    }
    s.allow.pending_revokes.retain(|id, _| {
        s.allow
            .items
            .iter()
            .any(|i| i.id == *id && i.state == RevokePending)
    });
    let n = Format::plural(count, "active approval", "active approvals");
    s.allow.scan_status = Some(format!(
        "Checked {DEFAULT_USDC_SPENDERS} spenders for canonical USDC over Tor. Found {n}."
    ));
}

pub(super) fn clear_wallet_reviews(s: &mut PrivateFundsUiState) {
    s.clear_pool();
    s.clear_overview_data();
    s.dry_run_records.clear();
    s.clear_allowances();
    s.dismiss_clear_sign();
    (
        s.cs.mutated_banner,
        s.cs.dry_run_confirmed,
        s.cs.dispatch_gen,
    ) = (None, false, None);
    (s.cs.staged_effect, s.cs.live_receipt) = (None, None);
}

struct ClearSignGuard {
    posture: PrivateFundsPostureDecision,
    posture_blocked: bool,
    stale: bool,
    zama_revoked: bool,
}

fn eval_clear_sign_guard(
    svc: &DesktopService,
    st: &PrivateFundsUiState,
    plan: &PrivateClearSignPlan,
    gen_id: u64,
    epoch: u64,
) -> ClearSignGuard {
    let posture = svc.evaluate_rail_posture(plan.rail, plan.is_mainnet, false, true);
    let zama_revoked = plan.rail == PrivateFundsRailId::Zama && st.preview.zama_wrapper_revoked;
    let blocked = if plan.rail == PrivateFundsRailId::PqaiEthereum {
        posture.requires_hard_teardown
    } else {
        !posture.network_allowed || !posture.writes_allowed
    };
    let drifted = (plan.rail == PrivateFundsRailId::PrivacyPoolsV2
        && ppv2_chain_meta(st.ppv2.chain).0 != plan.chain_id)
        || (plan.rail == PrivateFundsRailId::Railgun
            && railgun_chain_meta(st.preview.railgun_chain).0 != plan.chain_id);
    let now = chrono::Utc::now().timestamp();
    let expired = plan
        .prepared_pool
        .as_ref()
        .is_some_and(|q| q.expires_at_unix <= now)
        || plan
            .prepared_railgun
            .as_ref()
            .is_some_and(|q| q.expires_at_unix <= now);
    let stale = st.cs.mutated_banner.is_some()
        || expired
        || plan.revision != st.cs.revision
        || plan.service_generation != gen_id
        || plan.policy_epoch != epoch
        || drifted;
    ClearSignGuard {
        posture,
        posture_blocked: zama_revoked || blocked,
        stale,
        zama_revoked,
    }
}

fn finish_revoke(
    s: &mut PrivateFundsUiState,
    id: &str,
    seq: u64,
    receipt: Option<&LiveClearSignDispatchOutcome>,
    rev: u64,
) {
    use AllowanceBadgeState::{RevokePending, RevokedVerified};
    let Some(&(_, prior)) = s.allow.pending_revokes.get(id).filter(|(r, _)| *r == seq) else {
        return;
    };
    let Some(item) = s
        .allow
        .items
        .iter_mut()
        .find(|a| a.id == id && a.state == RevokePending)
    else {
        return;
    };
    let status = match receipt.map(LiveClearSignDispatchOutcome::activity_outcome) {
        Some(ActivityOutcome::Confirmed) => {
            item.state = RevokedVerified;
            item.amount_display = format!("0 {}", item.token_symbol);
            s.allow.scan_gen = None;
            "Revoke confirmed."
        }
        Some(ActivityOutcome::Submitted) => "Revoke submitted. Waiting for confirmation.",
        Some(ActivityOutcome::OutcomeUnknown) => {
            "Revoke outcome unknown. Check Activity before retrying."
        }
        _ => {
            item.state = prior;
            "Revoke did not complete. The approval is still active."
        }
    };
    if item.state != RevokePending {
        s.allow.pending_revokes.remove(id);
    }
    s.allow.scan_status = Some(format!("{} · {status}", item.spender_label));
    if s.cs.plan.as_ref().is_some_and(|p| p.revision == rev) && s.cs.mutated_banner.is_none() {
        s.cs.live_receipt = receipt.cloned();
    }
}

fn is_live_custody_op(op: &str) -> bool {
    matches!(
        op,
        "evm.allowance.revoke"
            | "ppv2.deposit"
            | "ppv2.relayed_withdraw"
            | "safe.v141.execTransaction"
            | "defi.local.plan"
            | "evm.eoa.call"
            | "ppv2.private_transfer"
            | "ppv2.ragequit_public_exit"
            | "railgun.deposit"
            | "railgun.send"
            | "railgun.withdraw"
    )
}

fn plan_outcome<'a>(
    svc: &DesktopService,
    plan: &PrivateClearSignPlan,
    rec: Option<&'a LiveClearSignDispatchOutcome>,
) -> (
    Option<ActivityOutcome>,
    Option<&'a LiveClearSignDispatchOutcome>,
) {
    let pid = cloak_desktop_service::clear_sign_proposal_id(plan.revision, &plan.plan_jcs_sha256);
    let rec = rec.filter(|r| r.proposal_id == pid);
    let out = rec
        .map(LiveClearSignDispatchOutcome::activity_outcome)
        .or_else(|| {
            svc.list_clear_sign_outcomes()
                .into_iter()
                .find(|r| r.proposal_id == pid)
                .map(|r| r.outcome)
        });
    (out, rec)
}

fn blocks_resubmit(plan: &PrivateClearSignPlan, out: Option<ActivityOutcome>) -> bool {
    use ActivityOutcome::*;
    ((plan.prepared_pool.is_some() || plan.prepared_railgun.is_some()) && out.is_some())
        || matches!(
            out,
            Some(AwaitingSignature | Submitted | Confirmed | OutcomeUnknown)
        )
}

fn clear_sign_outcome_banner(
    outcome: ActivityOutcome,
    receipt: Option<&LiveClearSignDispatchOutcome>,
    cx: &App,
) -> Div {
    let (label, tone) = activity_outcome_badge(outcome);
    let (title, detail) = match receipt {
        Some(r) if r.stage == "asp_screening_pending" => {
            ("Deposit screening pending", r.summary.clone())
        }
        Some(r) if r.stage == "failed" => ("Rejected before broadcast", r.summary.clone()),
        Some(r) if r.stage == "awaiting_hardware_signature" => (
            "Awaiting hardware signature · Not sent",
            format!(
                "{} ({} packets prepared)",
                r.summary,
                r.hardware_packets_hex.len()
            ),
        ),
        Some(r) => (label, r.summary.clone()),
        None if outcome == ActivityOutcome::PreviewDryRun => {
            (label, "Reviewed locally. Nothing was sent.".into())
        }
        None => (
            label,
            "Check the recorded outcome in Activity before retrying.".into(),
        ),
    };
    PostureBanner::new(tone, title).body(detail).render(cx)
}

fn pool_quote_missing_msg(
    st: &PrivateFundsUiState,
    plan: &PrivateClearSignPlan,
    preview: bool,
    live_ready: bool,
    stale: bool,
) -> Option<&'static str> {
    if preview {
        return None;
    }
    match plan.rail {
        PrivateFundsRailId::PrivacyPoolsV2
            if !live_ready
                || plan.prepared_pool.is_none()
                || stale
                || st.ppv2.unknown_outcome_pending =>
        {
            Some("Refresh the wallet and prepare a fresh review.")
        }
        PrivateFundsRailId::Railgun if !live_ready || plan.prepared_railgun.is_none() || stale => {
            Some("Sync RAILGUN and prepare a fresh quote before sending.")
        }
        _ => None,
    }
}

struct SeedMeta {
    pfx: &'static str,
    rev_t: &'static str,
    title: &'static str,
    detail: &'static str,
    cid: &'static str,
    clbl: &'static str,
    oid: &'static str,
    olbl: &'static str,
    lbl: &'static str,
    words: usize,
    create_prompt: &'static str,
    open_prompt: &'static str,
    word_err: &'static str,
}

const SEED_META: [SeedMeta; 2] = [
    SeedMeta {
        pfx: "pf-seed-evm",
        rev_t: "12-Word EVM Shielded Seed (Volatile RAM Only)",
        title: "12-Word EVM Shielded Seed (cloak-wallet)",
        detail: "Generated via verified custody sidecar; zero plaintext seed written to disk or logs.",
        cid: "pf-seed-evm-create",
        clbl: "Create 12-Word Seed",
        oid: "pf-seed-evm-import",
        olbl: "Import & Open (Tor)",
        lbl: "12-word phrase",
        words: 12,
        create_prompt: "Confirm it is you to generate a 12-word EVM shielded seed.",
        open_prompt: "Confirm it is you to import and open a 12-word EVM wallet over Tor.",
        word_err: "Enter an exact 12-word EVM recovery phrase above first.",
    },
    SeedMeta {
        pfx: "pf-seed-zcash",
        rev_t: "24-Word Zcash Orchard Seed (Volatile RAM Only)",
        title: "24-Word Zcash Orchard Seed (cloak-zcash-wallet)",
        detail: "Isolated Zcash Orchard mnemonic (separate from EVM; transparent t-addresses blocked).",
        cid: "pf-seed-zcash-create",
        clbl: "Create 24-Word Seed",
        oid: "pf-seed-zcash-restore",
        olbl: "Restore 24-Word (Tor)",
        lbl: "24-word Zcash phrase",
        words: 24,
        create_prompt: "Confirm it is you to create an isolated 24-word Zcash Orchard seed.",
        open_prompt: "Confirm it is you to restore a 24-word Zcash Orchard wallet over Tor.",
        word_err: "Enter an exact 24-word Zcash recovery phrase above first.",
    },
];

fn clear_sign_field_rows(
    st: &PrivateFundsUiState,
    plan: &PrivateClearSignPlan,
    preview: bool,
    sidecar: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let (pool, railgun) = (
        plan.prepared_pool.as_deref(),
        plan.prepared_railgun.as_deref(),
    );
    let t_lbl = match pool {
        Some(q) if q.kind == "deposit" => "Deposit Processor",
        Some(q) if q.kind == "private_transfer" => "Private Transfer Processor",
        Some(q) if q.kind == "ragequit_public_exit" => "Ragequit Pool Vault",
        Some(_) => "Relayer Processor",
        None if railgun.is_some() => "RAILGUN Target",
        None => "Target / Counterparty",
    };
    let t_val = pool.map_or(plan.target_display.as_str(), |q| {
        q.processor_address.as_str()
    });
    let mut rows = vec![
        Row::kv_sub(
            "Rail & Chain",
            format!("Rev {} · Policy epoch {}", plan.revision, plan.policy_epoch),
            format!("{} · Chain {}", plan.rail.spec().short_label, plan.chain_id),
            cx,
        ),
        Row::kv_sub(
            "Exact Amount",
            "Exact integer / U256 units (zero float rounding)",
            &plan.amount_display,
            cx,
        ),
    ];
    let mut add_sel = |items: &[(&'static str, &'static str, &str)]| {
        for &(id, title, val) in items {
            rows.push(plain_sel_row(id, title, val, cx));
        }
    };
    add_sel(&[
        ("pf-cs-target", t_lbl, t_val),
        (
            "pf-cs-jcs-digest",
            "RFC 8785 JCS Digest",
            &plan.plan_jcs_sha256,
        ),
    ]);
    let fmt_exp = |ts: i64| {
        chrono::DateTime::from_timestamp(ts, 0).map_or_else(|| ts.to_string(), |t| t.to_rfc3339())
    };
    if let Some(q) = pool {
        if let Some(rec) = &q.recipient {
            add_sel(&[("pf-pool-recipient", "Recipient", rec)]);
        }
        let fee = format!("{} {}", q.fee_decimal, q.fee_symbol);
        let exp = fmt_exp(q.expires_at_unix);
        let hash = Format::middle_truncate(&q.plan_sha256, 24);
        add_sel(&[
            ("pf-pool-fee", "Fee", &fee),
            ("pf-pool-expiry", "Expires", &exp),
            ("pf-pool-op", "Wallet operation", &q.op_id),
            ("pf-pool-hash", "Wallet plan SHA-256", &hash),
        ]);
    } else if let Some(rg) = railgun {
        if let Some(rec) = &rg.recipient {
            add_sel(&[("pf-rg-recipient", "Recipient", rec)]);
        }
        let exp = fmt_exp(rg.expires_at_unix);
        add_sel(&[
            ("pf-rg-mode", "Broadcast mode", &rg.broadcast_mode),
            (
                "pf-rg-proto-fee",
                "Protocol fee (atomic)",
                &rg.protocol_fee_atomic,
            ),
            ("pf-rg-arrives", "Arrives (atomic)", &rg.arrives_atomic),
            (
                "pf-rg-net-fee",
                "Max network fee (wei)",
                &rg.network_fee_wei,
            ),
            ("pf-rg-expiry", "Quote expires", &exp),
        ]);
    } else if let Some(ref dec) = plan.decoded_call {
        let act = Format::pick(dec.blind_calldata_warning, "Blind calldata", &dec.action);
        rows.push(Row::kv_sub(
            format!("ERC-7730 Decode · {}", dec.protocol),
            &dec.summary,
            act,
            cx,
        ));
    }
    if let Some(ref sh) = plan.safe_hashes {
        let pol = evaluate_safe_zodiac_policy(
            &plan.target_display,
            plan.safe_operation.unwrap_or(0),
            plan.requested_micro_usd.unwrap_or(0),
            SAFE_ZODIAC_CAP_MICRO_USD,
        );
        rows.push(readout_row(
            "pf-cs-safe-tx-hash",
            "Safe v1.4.1 EIP-712 Hash",
            &sh.safe_tx_hash_hex,
            pol.reason,
            cx,
        ));
    }
    let note = if preview {
        "Preview only. Nothing will be sent."
    } else if sidecar {
        "Verified cloak-wallet sidecar staged (Tor-only broadcast)."
    } else {
        "Custody sidecar not staged — local Clear-Sign dry-run review only."
    };
    rows.push(Row::kv_sub(
        "Custody Sidecar",
        note,
        Format::pick(sidecar, "Staged · Verified", "Not staged"),
        cx,
    ));
    if !preview
        && !plan.operation_kind.starts_with("ppv2.")
        && !plan.operation_kind.starts_with("railgun.")
        && let Some(hw) = st.selected_hardware_device()
    {
        rows.push(Row::kv_sub(
            "USB Hardware Signer",
            format!("{} {} · FW {}", hw.vendor, hw.model, hw.firmware_version),
            hw.transport,
            cx,
        ));
    }
    rows
}

/// Shared layout for ERC-7730 clear-sign confirmation sheets across all Private Funds rails.
pub(super) struct ClearSignConfirmLayout {
    pub id: &'static str,
    pub title: SharedString,
    pub subtitle: Option<SharedString>,
    pub close_id: &'static str,
    pub posture: Option<(&'static str, PrivacyBadgeTone)>,
    pub warning: Option<(NoticeTone, &'static str, Option<SharedString>)>,
    pub top_banners: Vec<AnyElement>,
    pub fields_id: &'static str,
    pub fields: Vec<AnyElement>,
    pub after_fields: Vec<AnyElement>,
    pub checks: Vec<AnyElement>,
    pub footer_banners: Vec<AnyElement>,
}

pub(super) fn render_clear_sign_confirm_sheet(
    layout: ClearSignConfirmLayout,
    bar: ActionBar,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let mut sheet = ConfirmSheet::clear_sign(layout.id, layout.title, layout.close_id, close);
    if let Some(sub) = layout.subtitle {
        sheet = sheet.subtitle(sub);
    }
    if let Some((lbl, tone)) = layout.posture {
        sheet = sheet.posture(lbl, tone);
    }
    if let Some((tone, title, body)) = layout.warning {
        sheet = sheet.warning(tone, title, body);
    }
    sheet = sheet
        .extras(layout.top_banners)
        .extra(UiSurface::group_rows(layout.fields_id, layout.fields, cx))
        .extras(layout.after_fields);
    if !layout.checks.is_empty() {
        sheet = sheet.extra(v_flex().gap_1p5().children(layout.checks));
    }
    sheet
        .extras(layout.footer_banners)
        .action_bar(bar, cx)
        .render(cx)
}

impl WorkspaceWindow {
    pub(super) fn render_active_private_modal(
        &self,
        st: &PrivateFundsUiState,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use ActivePrivateModal as M;
        let close = cx.listener(|t, _, _, cx| {
            t.close_private_modal(cx);
        });
        if st.active_modal == M::ClearSign
            && let Some(plan) = st.cs.plan.as_ref()
            && plan.rail != PrivateFundsRailId::Overview
        {
            return Some(
                self.render_clear_sign_sheet(st, plan, off, close, cx)
                    .into_any_element(),
            );
        }
        let (id, title, sub, body): (&str, &str, &str, AnyElement) = match st.active_modal {
            M::None => return None,
            M::ClearSign => match &st.cs.plan {
                Some(plan) => {
                    let (t, s, b) = self.render_overview_quote_modal(st, plan, cx);
                    ("private-clear-sign-modal", t, s, b.into_any_element())
                }
                None => (
                    "private-clear-sign-modal",
                    "ERC-7730 Clear-Sign Review",
                    "Local calldata decoder, Safe v1.4.1 EIP-712 verifier, and ApprovalBindingV3 digest.",
                    PostureBanner::new(NoticeTone::Neutral, "No ERC-7730 clear-sign plan staged")
                        .body("Stage a transfer, revoke, or Safe batch from any rail.")
                        .render(cx)
                        .into_any_element(),
                ),
            },
            M::HardwareSigner => (
                "private-hardware-modal",
                "USB HID Hardware Signer (Ledger & Trezor)",
                "Direct USB cable only; wireless bridges and EOL Nano S are blocked.",
                self.render_hardware_signer_modal(st, cx).into_any_element(),
            ),
            M::AllowanceManager => (
                "private-allowance-modal",
                "Allowance Manager & Clear-Signed Revoke",
                "Check USDC approvals over Tor and review each revoke before signing.",
                self.render_allowance_manager_modal(st, tor, off, cx)
                    .into_any_element(),
            ),
            M::PrivacyAudit => (
                "private-audit-modal",
                "Vaults and privacy",
                "Wallet status and privacy settings. Sweep previews are read-only.",
                self.render_privacy_audit_modal(st, tor, off, cx)
                    .into_any_element(),
            ),
            M::SeedRecovery => (
                "private-seed-recovery-modal",
                "Seed Creation, Import & .cloakvault Recovery",
                "12-word EVM shielded seed, 24-word Zcash Orchard seed, and 0600 encrypted backups.",
                self.render_seed_recovery_modal(st, tor, off, cx)
                    .into_any_element(),
            ),
        };
        Some(
            ConfirmSheet::modal(
                id,
                title,
                Some(sub.into()),
                format!("{id}-close"),
                close,
                cx,
            )
            .child(body)
            .into_any_element(),
        )
    }

    pub(crate) fn close_private_modal(&mut self, cx: &mut Context<Self>) -> bool {
        let wid = self.window_id.clone();
        let (was_open, had_seed) = with_window_state(cx, &wid, |s| {
            if s.active_modal == ActivePrivateModal::None {
                return (false, false);
            }
            let rev = s.recovery.evm_seed.is_some()
                || s.recovery.zcash_seed.is_some()
                || s.owned_clipboard_digest.is_some();
            s.clear_recovery_secrets();
            s.cs.dispatch_gen = None;
            if s.recovery.busy_gen.take().is_some() {
                s.recovery.status_note = None;
            }
            s.bump_generation();
            s.pending_input_sync = Some(s.active_rail);
            s.active_modal = ActivePrivateModal::None;
            (true, rev)
        });
        if was_open {
            if had_seed {
                scrub_owned_clipboard_if_matching(cx, &wid, None, &self.service);
            }
            cx.notify();
        }
        was_open
    }

    fn render_overview_quote_modal(
        &self,
        st: &PrivateFundsUiState,
        plan: &PrivateClearSignPlan,
        cx: &mut Context<Self>,
    ) -> (&'static str, &'static str, Stateful<Div>) {
        let quoted = st.wallet_views.quote.as_ref();
        let exp = super::state::quote_expiry(plan, quoted)
            .map_or_else(|| "Expired".into(), |t| t.to_rfc3339());
        let mut p = FormPageBuilder::new("pf-overview-quote-modal")
            .gap(10.)
            .bare_section("pf-quote-fields", cx)
            .kv("Request", &plan.headline, &plan.amount_display, cx)
            .row(plain_sel_row(
                "pf-quote-recipient",
                "Destination",
                &plan.target_display,
                cx,
            ))
            .when(
                matches!(st.wallet_views.pending, Some((WalletRead::Quote, _))),
                |p| p.row(UiSurface::quiet("Getting a quote over Tor…", cx)),
            );
        if let Some(q) = quoted {
            p = p.kv(
                "Minimum received",
                format!("Fee · {} {}", q.fee_decimal, q.source_token_symbol),
                format!("{} {}", q.min_received_decimal, q.destination_token_symbol),
                cx,
            );
            if let Some(v) = &q.expected_buy_amount_decimal {
                p = p.kv(
                    "Expected amount",
                    "Before slippage",
                    format!("{v} {}", q.destination_token_symbol),
                    cx,
                );
            }
            if let Some(c) = &q.estimated_ai_credits_usd {
                p = p.kv(
                    "Estimated credits",
                    "Provider pricing may vary.",
                    format!("${c}"),
                    cx,
                );
            }
            if let Some(a) = &q.fresh_ephemeral_address {
                p = p.row(plain_sel_row(
                    "pf-quote-one-time",
                    "One-time address · Preview only",
                    a,
                    cx,
                ));
            }
        }
        p = p.kv(
            "Expires",
            "Editing any field cancels this preview.",
            exp,
            cx,
        );
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            p = p.child(self.fixture_quote(st, plan, cx));
        }
        (
            "Review request",
            "Preview only. No funds will move.",
            p.finish(cx),
        )
    }

    fn render_clear_sign_sheet(
        &self,
        st: &PrivateFundsUiState,
        plan: &PrivateClearSignPlan,
        off: bool,
        close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let g = eval_clear_sign_guard(
            &self.service,
            st,
            plan,
            st.sync.service_generation,
            st.sync.policy_epoch,
        );
        let sidecar = st.wallet_sidecar_ready();
        let preview = self.service.is_fixture_mode() || self.is_any_break_ui_active(cx);
        let live = !preview && sidecar && is_live_custody_op(&plan.operation_kind);
        let busy = st.cs.dispatch_gen.is_some();
        let needs_pool = pool_quote_missing_msg(st, plan, preview, sidecar, g.stale).is_some();
        let (eff, rec) = plan_outcome(&self.service, plan, st.cs.live_receipt.as_ref());
        let pend_rev = matches!(
            &st.cs.staged_effect,
            Some((_, StagedConfirmEffect::AllowanceRevoke { allowance_id }))
                if st.allow.pending_revokes.contains_key(allowance_id)
        );
        let blocked = busy
            || needs_pool
            || pend_rev
            || off
            || blocks_resubmit(plan, eff)
            || g.stale
            || g.posture_blocked
            || st.cs.dry_run_confirmed;
        let lbl = if busy {
            "Authorizing & Broadcasting…"
        } else if needs_pool && eff.is_none() {
            "Refresh and prepare a new review"
        } else if pend_rev {
            "Revoke pending"
        } else if let Some(out) = eff {
            match out {
                ActivityOutcome::RevertedWithFees | ActivityOutcome::Expired
                    if plan.prepared_pool.is_none() =>
                {
                    Format::pick(live, "Retry Transaction", "Retry Dry-Run")
                }
                _ => out.label(),
            }
        } else if st.cs.dry_run_confirmed {
            "Dry-Run Recorded"
        } else if live {
            "Confirm with Owner Presence & Broadcast"
        } else {
            "Verify Plan & Record Dry-Run"
        };
        let confirm = Btn::v_primary(
            "pf-cs-confirm-plan",
            lbl,
            blocked || !all_acked(st, plan),
            Self::confirm_staged_clear_sign,
            cx,
        )
        .small();
        let bar = ActionBar::new("pf-cs-actions").primary(confirm);
        #[cfg(any(test, feature = "fixture-pilot"))]
        let bar = if self.service.is_fixture_mode() {
            bar.secondary(Btn::v_ghost(
                "pf-cs-sim-mutation",
                "Simulate Revision Mutation",
                |t: &mut Self, cx| {
                    t.pf_update(cx, |s| {
                        let rev = s.cs.bump_revision();
                        s.invalidate_clear_sign(&format!(
                            "Mutated to rev {rev}; all checkboxes cleared."
                        ));
                    });
                },
                cx,
            ))
        } else {
            bar
        };
        let mut top_banners = Vec::new();
        if let Some(msg) = st.cs.mutated_banner.clone() {
            top_banners.push(
                PostureBanner::new(NoticeTone::ErrorRed, "Plan mutated — acks cleared")
                    .body(msg)
                    .render(cx)
                    .into_any_element(),
            );
        }
        if g.posture_blocked && !g.stale {
            let (t, d) = if g.zama_revoked {
                (
                    "Zama wrapper revoked — action blocked".into(),
                    "Revoked wrapper contracts are blocked even with a staged plan.".into(),
                )
            } else {
                (g.posture.headline, g.posture.detail)
            };
            top_banners.push(
                PostureBanner::new(NoticeTone::SecurityOrange, t)
                    .body(d)
                    .render(cx)
                    .into_any_element(),
            );
        }
        let warning = plan.is_mainnet.then_some((
            NoticeTone::SecurityOrange,
            "Mainnet live funds guard",
            Some("Explicit opt-in required per tx; pressing Enter never confirms.".into()),
        ));
        let fields = clear_sign_field_rows(st, plan, preview, sidecar, cx);
        let bound = format!(
            "{} {}",
            plan.disclosure_note, plan.honest_execution_boundary
        );
        let after_fields = vec![
            PostureBanner::new(NoticeTone::Neutral, "Privacy & Execution Boundary")
                .body(bound)
                .render(cx)
                .into_any_element(),
        ];
        let checks = plan
            .required_acks
            .iter()
            .map(|(id, lbl)| {
                let aid = id.clone();
                UiSurface::checkbox(
                    format!("pf-cs-ack-{id}"),
                    lbl.clone(),
                    st.cs.acks.contains(id),
                    blocked,
                    cx.listener(move |t, chk, _, cx| {
                        t.pf_update(cx, |s| {
                            if *chk {
                                s.cs.acks.insert(aid.clone());
                            } else {
                                s.cs.acks.remove(&aid);
                            }
                        });
                    }),
                )
                .into_any_element()
            })
            .collect();
        let footer_banners = eff
            .or(st
                .cs
                .dry_run_confirmed
                .then_some(ActivityOutcome::PreviewDryRun))
            .map(|out| clear_sign_outcome_banner(out, rec, cx).into_any_element())
            .into_iter()
            .collect();
        render_clear_sign_confirm_sheet(
            ClearSignConfirmLayout {
                id: "private-clear-sign-modal",
                title: "ERC-7730 Clear-Sign Review".into(),
                subtitle: Some(
                    "Local calldata decoder, Safe v1.4.1 EIP-712 verifier, and ApprovalBindingV3 digest."
                        .into(),
                ),
                close_id: "private-clear-sign-modal-close",
                posture: None,
                warning,
                top_banners,
                fields_id: "clear-sign-fields-group",
                fields,
                after_fields,
                checks,
                footer_banners,
            },
            bar,
            close,
            cx,
        )
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn fixture_quote(
        &self,
        st: &PrivateFundsUiState,
        plan: &PrivateClearSignPlan,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use wallet_clear_sign_core::format_exact_decimal;
        let (src, dst) = (st.quote_source, st.quote_target);
        let (id, ai) = (
            plan.approval_binding.approval_id,
            plan.operation_kind == "preview.fund_ai",
        );
        let min = super::state::parse_positive_decimal_units(
            &st.amount_draft,
            src.relay_decimals() as u8,
        )
        .ok()
        .and_then(|u| match (src.is_stablecoin(), dst.is_stablecoin()) {
            (true, false) => u.checked_mul_u64(500_000_000),
            (false, true) => Some(u.div_rem_u64(500_000_000).0),
            _ => Some(u),
        })
        .and_then(|u| u.checked_mul_u64(10_000 - st.slippage_bps))
        .map(|u| u.div_rem_u64(10_000).0)
        .filter(|m| !m.is_zero());
        let Some(min) = min else {
            return FormPageBuilder::new("pf-fixture-quote-empty")
                .child(UiSurface::quiet(
                    "Choose an amount with a nonzero simulated return.",
                    cx,
                ))
                .finish(cx);
        };
        let out = format!(
            "{} {}",
            format_exact_decimal(min, dst.relay_decimals() as u8, true),
            dst.symbol()
        );
        FormPageBuilder::new("pf-fixture-quote")
            .gap(8.)
            .bare_section("pf-fixture-quote-rows", cx)
            .kv(
                "Simulated minimum",
                "Sample rate of $2,000 per ETH and no fees.",
                out,
                cx,
            )
            .when(ai, |p| {
                p.kv(
                    "One-time test address",
                    "Cannot receive funds.",
                    format!("fixture:{id}"),
                    cx,
                )
            })
            .child(Btn::v_ghost(
                "pf-quote-simulate",
                "Simulate settlement",
                move |t: &mut Self, cx| {
                    let Ok(now) = t.service.snapshot() else {
                        return;
                    };
                    t.pf_update(cx, |s| {
                        let Some(cur) = &s.cs.plan else { return };
                        let g = eval_clear_sign_guard(
                            &t.service,
                            s,
                            cur,
                            now.service_generation,
                            now.policy_epoch,
                        );
                        if cur.approval_binding.approval_id != id
                            || super::state::quote_expiry(cur, None).is_none()
                            || g.stale
                            || g.posture_blocked
                            || s.active_modal != ActivePrivateModal::ClearSign
                        {
                            return;
                        }
                        if ai {
                            s.fixture_vaults.insert(id, FixtureSweep::Ready);
                        }
                        s.discard_quote();
                        s.set_status(Format::pick(
                            ai,
                            "Simulation complete. Open Audit to review the test vault.",
                            "Swap simulated. No funds moved.",
                        ));
                    });
                },
                cx,
            ))
            .finish(cx)
    }

    fn confirm_staged_clear_sign(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        let snap = match svc.snapshot() {
            Ok(s) => s,
            Err(e) => {
                return self.pf_update(cx, |s| {
                    s.set_error(format!("Cannot verify live session posture: {e}"))
                });
            }
        };
        let wid = self.window_id.clone();
        let preview = self.is_any_break_ui_active(cx) || svc.is_fixture_mode();
        let prep = with_window_state(cx, &wid, |s| {
            let p = s.cs.plan.clone()?;
            let prev_out = plan_outcome(&svc, &p, s.cs.live_receipt.as_ref()).0;
            if p.rail == PrivateFundsRailId::Overview
                || s.cs.dry_run_confirmed
                || s.cs.dispatch_gen.is_some()
                || s.cs.mutated_banner.is_some()
                || !all_acked(s, &p)
                || blocks_resubmit(&p, prev_out)
            {
                return None;
            }
            let g = eval_clear_sign_guard(&svc, s, &p, snap.service_generation, snap.policy_epoch);
            if !session_online_unlocked(&snap) || g.stale || g.posture_blocked {
                s.cs.acks.clear();
                (s.cs.dry_run_confirmed, s.cs.staged_effect) = (false, None);
                s.cs.mutated_banner = Some(if g.zama_revoked {
                    "Zama wrapper revoked before confirm; acknowledgments cleared.".into()
                } else if g.posture_blocked {
                    g.posture.detail
                } else {
                    "Session, revision, environment, or policy changed before confirm; acks cleared."
                        .into()
                });
                return None;
            }
            let use_live =
                !preview && s.wallet_sidecar_ready() && is_live_custody_op(&p.operation_kind);
            if let Some(msg) = pool_quote_missing_msg(s, &p, preview, use_live, false) {
                s.set_error(msg);
                return None;
            }
            if !use_live {
                s.cs.staged_effect = None;
                s.record_local_preview(&p);
                s.cs.dry_run_confirmed = true;
                s.set_status("Clear-Sign dry-run recorded (not broadcast).");
                return None;
            }
            let revoke = if p.operation_kind == "evm.allowance.revoke" {
                let (rev, StagedConfirmEffect::AllowanceRevoke { allowance_id }) =
                    s.cs.staged_effect.as_ref()?;
                if *rev != p.revision || s.allow.pending_revokes.contains_key(allowance_id) {
                    return None;
                }
                Some((allowance_id.clone(), s.runtime.public_address.clone()?))
            } else {
                None
            };
            let seq = s.next_async_seq();
            s.cs.dispatch_gen = Some(seq);
            let hw = (!p.operation_kind.starts_with("ppv2.")
                && !p.operation_kind.starts_with("railgun."))
            .then(|| s.selected_hardware_device())
            .flatten();
            let safe_passkey_signer = if p.operation_kind == "safe.v141.execTransaction"
                && s.safe_use_passkey
                && hw.is_none()
            {
                let raw = s.safe_passkey_signer_draft.trim();
                if raw.is_empty() {
                    s.set_error(
                        "Enter your SafeWebAuthnSigner contract address before signing with Passkey.",
                    );
                    finish_req(&mut s.cs.dispatch_gen, seq);
                    return None;
                }
                Some(raw.to_owned())
            } else {
                None
            };
            s.set_status("Requested identity verification to sign and broadcast over Tor.");
            Some((
                s.ui_generation,
                seq,
                p,
                hw,
                safe_passkey_signer,
                revoke,
                s.cs.acks.clone(),
            ))
        });
        cx.notify();
        let Some((ui_gen, seq, plan, hw, safe_passkey_signer, revoke, acks)) = prep else {
            return;
        };
        let (rev, pool) = (
            plan.revision,
            plan.prepared_pool.is_some() || plan.prepared_railgun.is_some(),
        );
        let fence = (snap.service_generation, snap.policy_epoch, pool);
        let prompt = format!("Confirm it is you to authorize {}", plan.headline);
        let (p_chk, a_chk, r_chk) = (plan.clone(), acks.clone(), revoke.clone());
        let (wid_b, wid_d) = (wid.clone(), wid);

        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            fence,
            move |t, msg, live_ok, cx| {
                let restricted = t.is_any_break_ui_active(cx) || !live_ok;
                t.pf_update(cx, |s| {
                    if finish_req(&mut s.cs.dispatch_gen, seq)
                        && !restricted
                        && s.ui_generation == ui_gen
                        && s.cs.revision == rev
                    {
                        s.set_error(msg);
                    }
                });
            },
            move |t, now_opt, cx| {
                let Some(now) = now_opt else {
                    t.pf_update(cx, |s| {
                        finish_req(&mut s.cs.dispatch_gen, seq);
                    });
                    return false;
                };
                let preview = t.is_any_break_ui_active(cx);
                let ok = with_window_state(cx, &wid_b, |s| {
                    let g = eval_clear_sign_guard(
                        &t.service,
                        s,
                        &p_chk,
                        now.service_generation,
                        now.policy_epoch,
                    );
                    let po = plan_outcome(&t.service, &p_chk, s.cs.live_receipt.as_ref()).0;
                    let cur = !preview
                        && s.ui_generation == ui_gen
                        && s.cs.dispatch_gen == Some(seq)
                        && s.active_modal == ActivePrivateModal::ClearSign
                        && s.cs.revision == p_chk.revision
                        && s.cs.mutated_banner.is_none()
                        && all_acked(s, &p_chk)
                        && s.cs.acks == a_chk
                        && (!pool || !s.ppv2.unknown_outcome_pending)
                        && !g.stale
                        && !g.posture_blocked
                        && !blocks_resubmit(&p_chk, po)
                        && s.cs.plan.as_ref() == Some(&p_chk);
                    if !cur {
                        finish_req(&mut s.cs.dispatch_gen, seq);
                        return false;
                    }
                    if let Some((id, owner)) = &r_chk {
                        use AllowanceBadgeState::{BoundedActive, RevokePending, UnlimitedRisk};
                        let active = s.allow.items.iter_mut().find(|a| {
                            a.id == *id && matches!(a.state, BoundedActive | UnlimitedRisk)
                        });
                        if let Some(item) = active
                            && s.runtime.public_address.as_ref() == Some(owner)
                            && s.allow.chain_ids.get(id) == Some(&p_chk.chain_id)
                        {
                            s.allow
                                .pending_revokes
                                .insert(id.clone(), (seq, item.state));
                            item.state = RevokePending;
                        } else {
                            finish_req(&mut s.cs.dispatch_gen, seq);
                            s.set_error("Wallet or approval changed. Scan USDC approvals again.");
                            return false;
                        }
                    }
                    s.cs.live_receipt = None;
                    if pool {
                        (s.ppv2.readiness, s.wallet_views.pending) = (None, None);
                        s.preview.railgun_snapshot = None;
                    }
                    s.set_status("Identity verified. Check Activity for the transaction status.");
                    true
                });
                cx.notify();
                ok
            },
            move |svc_bg, pres| {
                svc_bg.dispatch_live_clear_sign_plan_ext(
                    &plan,
                    &pres,
                    &acks,
                    hw.as_ref(),
                    None,
                    safe_passkey_signer.as_deref(),
                )
            },
            move |t, outcome, live_ok, cx| {
                if t.is_any_break_ui_active(cx) || !live_ok {
                    if with_window_state(cx, &wid_d, |s| finish_req(&mut s.cs.dispatch_gen, seq)) {
                        cx.notify();
                    }
                    return;
                }
                let applied = with_window_state(cx, &wid_d, |s| {
                    let rel = finish_req(&mut s.cs.dispatch_gen, seq);
                    let cur = rel && s.ui_generation == ui_gen && s.cs.revision == rev;
                    if let Some((id, owner)) = &revoke {
                        if s.runtime.public_address.as_ref() != Some(owner) {
                            return false;
                        }
                        finish_revoke(s, id, seq, outcome.as_ref().ok(), rev);
                    }
                    if !cur {
                        return rel || revoke.is_some();
                    }
                    match outcome {
                        Ok(mut rec) => {
                            if let Some(ready) = rec.pool_readiness.take() {
                                s.apply_pool_readiness(*ready);
                            } else if pool && rec.stage == "outcome_unknown" {
                                s.ppv2.unknown_outcome_pending = true;
                            }
                            let failed =
                                matches!(rec.stage.as_str(), "failed" | "reverted_with_fees");
                            if !failed
                                && !matches!(
                                    rec.stage.as_str(),
                                    "awaiting_hardware_signature" | "expired"
                                )
                            {
                                s.cs.staged_effect = None;
                            }
                            if failed {
                                s.set_error(rec.summary.clone());
                            } else {
                                s.set_status(rec.summary.clone());
                            }
                            s.cs.live_receipt = Some(rec);
                        }
                        Err(e) => s.set_error(e.to_string()),
                    }
                    true
                });
                if applied {
                    t.refresh_all_stores(cx);
                    cx.notify();
                }
            },
        );
    }

    /// Scans USB HID hardware signers off the UI thread via `cloak-wallet`'s `hardwareDevices` RPC.
    pub(super) fn scan_hardware_devices_live(&mut self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        self.pf_update(cx, |s| {
            s.hw.scan_status = Some("Scanning USB HID devices via cloak-wallet…".into())
        });
        self.pf_spawn_bg(
            false,
            |s| &mut s.hw.scan_gen,
            |s| {
                s.hw.scan_status = Some(
                    "USB hardware scan blocked while locked, Offline Session, or Local only."
                        .into(),
                )
            },
            |s| s.scan_hardware_devices(0),
            |_, s, res, ok| {
                if !ok {
                    s.hw.scan_status = None;
                    return false;
                }
                s.hw.scanned_once = true;
                match res {
                    Ok(r) => {
                        s.hw.sidecar_staged = Some(r.sidecar_staged);
                        s.hw.challenge_message = Some(r.challenge_message);
                        s.hw.derivation_path = Some(r.derivation_path);
                        s.hw.scan_status = Some(r.status_message);
                        s.hw.live_devices = r.devices;
                        if let Some(ref sel) = s.hw.selected_device_id
                            && !s
                                .hw
                                .live_devices
                                .iter()
                                .any(|d| &d.device_id == sel && d.version_allowed)
                        {
                            s.hw.selected_device_id = None;
                        }
                    }
                    Err(e) => {
                        s.hw.live_devices.clear();
                        s.hw.selected_device_id = None;
                        s.hw.scan_status = Some(e.to_string());
                    }
                }
                true
            },
            cx,
        );
    }

    fn render_hardware_signer_modal(
        &self,
        st: &PrivateFundsUiState,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mode = self.break_ui_mode(cx);
        let (scanning, preview) = (st.hw.scan_gen.is_some(), mode != BreakUiMode::Normal);
        let mut rows = Vec::new();
        let id_row = |id: String, row: AnyElement| div().id(id).child(row).into_any_element();
        let count = if preview {
            let devs = hardware_devices_for_mode(mode);
            for d in &devs {
                let badge = Format::pick(
                    d.allowed,
                    Format::pick(d.verified, "USB Verified", "Manual verify"),
                    "Blocked",
                );
                let row = Row::kv_sub(
                    format!("{} · {}", d.model, d.transport),
                    format!("{} — {}", d.firmware, d.note),
                    badge,
                    cx,
                );
                rows.push(id_row(format!("hw-dev-{}", d.id), row));
            }
            devs.len()
        } else if st.hw.live_devices.is_empty() {
            let status = st.hw.scan_status.as_deref();
            let (t, d, tag) = if st.hw.sidecar_staged == Some(false) {
                (
                    "Custody sidecar not staged",
                    status.unwrap_or(
                        "Install signed cloak-wallet binary to enumerate USB HID hardware signers.",
                    ),
                    "Not staged",
                )
            } else if st.hw.scanned_once {
                (
                    "No USB hardware wallet detected",
                    status.unwrap_or("Connect a Ledger or Trezor over USB cable, unlock the Ethereum app, and click Scan USB Devices."),
                    "0 devices",
                )
            } else {
                (
                    "No USB HID hardware device scanned yet",
                    "Click Scan USB Devices to query cloak-wallet over direct USB HID (wireless bridges refused).",
                    "USB only",
                )
            };
            rows.push(Row::kv_sub(t, d.to_owned(), tag, cx));
            0
        } else {
            for (i, d) in st.hw.live_devices.iter().enumerate() {
                let sub = match (&d.app_version, &d.block_reason) {
                    (Some(a), Some(r)) => format!("FW {} · App {a} — {r}", d.firmware_version),
                    (Some(a), None) => format!("FW {} · App {a}", d.firmware_version),
                    (None, Some(r)) => format!("FW {} — {r}", d.firmware_version),
                    (None, None) => format!("FW {} · Verified USB HID", d.firmware_version),
                };
                let right = if d.version_allowed {
                    let did = d.device_id.clone();
                    let sel = st.hw.selected_device_id.as_ref() == Some(&did);
                    Btn::view(
                        format!("hw-select-{i}"),
                        Format::pick(sel, "Selected for Clear-Sign", "Use USB Signer"),
                        if sel { Btn::Primary } else { Btn::Ghost },
                        false,
                        move |t: &mut Self, cx| {
                            t.pf_update(cx, |s| {
                                s.hw.selected_device_id = (s.hw.selected_device_id.as_ref()
                                    != Some(&did))
                                .then(|| did.clone());
                            });
                        },
                        cx,
                    )
                    .into_any_element()
                } else {
                    StatusPill::label("Blocked", NoticeTone::ErrorRed, cx).into_any_element()
                };
                let row = Row::sub(
                    format!("{} {} · {}", d.vendor, d.model, d.transport),
                    sub,
                    right,
                    cx,
                );
                rows.push(id_row(format!("hw-dev-{i}"), row));
            }
            st.hw.live_devices.len()
        };
        let scan_btn = Btn::v_primary(
            "pf-hw-scan-usb",
            Format::pick(scanning, "Scanning USB…", "Scan USB Devices"),
            scanning || self.is_any_break_ui_active(cx),
            Self::scan_hardware_devices_live,
            cx,
        );
        let status_tone = if st.hw.sidecar_staged == Some(false) {
            NoticeTone::SecurityOrange
        } else if st.hw.live_devices.iter().any(|d| d.version_allowed) {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::Neutral
        };
        FormPageBuilder::new("private-hw-modal-body")
            .gap(12.)
            .banner(
                NoticeTone::SecurityOrange,
                "Honest Hardware Protocol Boundary",
                Some(HARDWARE_SIGNER_BOUNDARY_NOTICE.into()),
                cx,
            )
            .child(
                PageHeader::new(format!(
                    "Detected Devices ({})",
                    Format::plural(count, "device", "devices")
                ))
                .compact()
                .maybe_subtitle(
                    st.hw
                        .derivation_path
                        .as_ref()
                        .map(|p| format!("Derivation {p} · USB HID only").into()),
                )
                .right(scan_btn)
                .render(cx),
            )
            .when_some(st.hw.scan_status.clone(), |p, msg| {
                p.banner(status_tone, "USB HID Scan Status", Some(msg.into()), cx)
            })
            .section("private-hw-devices-group", "USB HID Hardware Devices", cx)
            .rows(rows)
            .section("private-hw-min-fw", "Minimum Firmware Policy", cx)
            .kv_rows(HW_MIN_FW_ROWS, cx)
            .finish(cx)
    }

    fn scan_allowances_over_tor(&mut self, custom_only: bool, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let targets = if custom_only {
                let tok = match parse_nonzero_evm_addr(&s.custom_allowance_token_draft) {
                    Ok(a) => a,
                    Err(e) => {
                        s.allow.scan_status = Some(format!("Custom token address invalid: {e}"));
                        return None;
                    }
                };
                let sp = match parse_nonzero_evm_addr(&s.custom_allowance_spender_draft) {
                    Ok(a) => a,
                    Err(e) => {
                        s.allow.scan_status = Some(format!("Custom spender address invalid: {e}"));
                        return None;
                    }
                };
                vec![CustomAllowanceTarget {
                    token: tok,
                    spender: sp,
                    token_symbol: None,
                    token_decimals: None,
                    spender_label: None,
                }]
            } else {
                Vec::new()
            };
            s.allow.scan_status = Some(
                Format::pick(
                    custom_only,
                    "Checking custom ERC-20 approval over Tor…",
                    "Checking USDC approvals over Tor…",
                )
                .into(),
            );
            Some((s.runtime.public_address.clone(), targets))
        });
        cx.notify();
        let Some((owner, targets)) = prep else {
            return;
        };
        let owner_req = owner.clone();
        self.pf_spawn_bg(
            true,
            |s| &mut s.allow.scan_gen,
            |s| {
                s.allow.scan_status = Some(
                    "Unlock Private Funds and connect to the Tor proxy to scan approvals.".into(),
                )
            },
            move |s| s.scan_token_allowances_with_targets(owner_req.as_deref(), &targets),
            move |_, s, res, ok| {
                if !ok || s.runtime.public_address != owner {
                    s.allow.scan_status = None;
                    return false;
                }
                match res {
                    Ok(e) => apply_allowance_scan(s, e),
                    Err(e) => s.allow.scan_status = Some(e.to_string()),
                }
                true
            },
            cx,
        );
    }

    fn render_allowance_manager_modal(
        &self,
        st: &PrivateFundsUiState,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mode = self.break_ui_mode(cx);
        let items = allowances_for_mode(&st.allow.items, mode);
        let (total, preview, scanning) = (
            items.len(),
            mode != BreakUiMode::Normal,
            st.allow.scan_gen.is_some(),
        );
        let needs_wallet =
            !preview && !self.service.is_fixture_mode() && st.runtime.public_address.is_none();
        let scan_dis = off || !tor || scanning || self.is_any_break_ui_active(cx);
        let scan_btn = Btn::of(
            "pf-allow-scan-tor",
            Format::pick(scanning, "Scanning Tor…", "Scan Allowances (Tor)"),
            Btn::Primary,
            scan_dis,
            cx.listener(|this, _, _, cx| this.scan_allowances_over_tor(false, cx)),
        );
        let custom_strip = if let Some(inputs) = st.inputs.as_ref() {
            Row::field_strip([
                flex_in("pf-allow-tok-in", 120., &inputs.custom_token),
                flex_in("pf-allow-sp-in", 120., &inputs.custom_spender),
                Btn::of(
                    "pf-allow-scan-custom-tor",
                    Format::pick(scanning, "Scanning…", "Scan Custom (Tor)"),
                    Btn::Ghost,
                    scan_dis,
                    cx.listener(|this, _, _, cx| this.scan_allowances_over_tor(true, cx)),
                )
                .into_any_element(),
            ])
        } else {
            Row::field_strip([self.edit_inputs(
                "pf-allow-init-custom-inputs",
                "Scan Custom Token & Spender…",
                cx,
            )])
        };
        let weak_self = cx.weak_entity();
        let list_el = VirtualList::uniform_or_empty(
            "private-modal-allowance",
            cx.entity(),
            (total, 66.0, 264.0),
            Some(&st.modal_allowance_scroll),
            EmptyState::new(
                "private-modal-allowance-empty",
                "No token approvals loaded",
                "Scan the wallet’s default USDC spenders or enter any custom ERC-20 token + spender pair above.",
            ),
            move |_, idx, _, cx| {
                use AllowanceBadgeState::*;
                let item = &items[idx];
                let tone = match item.state {
                    UnlimitedRisk => NoticeTone::ErrorRed,
                    BoundedActive => NoticeTone::InfoBlue,
                    RevokePending => NoticeTone::SecurityOrange,
                    RevokedVerified => NoticeTone::LiveGreen,
                };
                let can = !off
                    && !needs_wallet
                    && (tor || preview)
                    && !matches!(item.state, RevokedVerified | RevokePending);
                let (target, weak) = (item.clone(), weak_self.clone());
                let rev = Btn::of(
                    format!("modal-allow-revoke-{idx}"),
                    "Revoke…",
                    Btn::Primary,
                    !can,
                    move |_, w, cx| {
                        let _ = weak.update(cx, |t, cx| t.stage_allowance_revoke(&target, w, cx));
                    },
                );
                let pill = StatusPill::label(item.state.label(), tone, cx)
                    .id(format!("modal-allow-badge-{idx}"));
                let sub = format!(
                    "{} · {}",
                    Format::middle_truncate(&item.amount_display, 26),
                    Format::middle_truncate(&item.spender_address, 12)
                );
                VirtualList::row(
                    format!("modal-allow-{idx}"),
                    66.0,
                    cx.theme().border,
                    Format::end_truncate(&item.spender_label, 32),
                    Some(sub.into()),
                    Btn::pair(pill, rev),
                    cx,
                )
                .into_any_element()
            },
            cx,
        );
        let sub = Format::pick(
            needs_wallet && total > 0,
            "Open the wallet and scan again before revoking an approval.",
            "Scans default USDC spenders or any custom ERC-20 token + spender over Tor.",
        );
        FormPageBuilder::new("private-allow-modal-body")
            .gap(10.)
            .child(
                PageHeader::new("Token Allowances")
                    .compact()
                    .subtitle(sub)
                    .right(scan_btn)
                    .render(cx),
            )
            .child(custom_strip)
            .when_some(st.allow.scan_status.clone(), |p, msg| {
                p.banner(NoticeTone::Neutral, "Allowance Scan", Some(msg.into()), cx)
            })
            .child(list_el)
            .finish(cx)
    }

    fn seed_note(&self, note: &str, cx: &mut Context<Self>) {
        self.pf_update(cx, |s| s.recovery.status_note = Some(note.into()));
    }

    fn take_secret_draft(
        &self,
        pick_field: fn(&mut PrivateFundsUiState) -> &mut String,
        trim: bool,
        cx: &mut Context<Self>,
    ) -> ZeroizingText {
        let out = with_window_state(cx, &self.window_id, |s| {
            let f = pick_field(s);
            let val = ZeroizingText::new(if trim { f.trim().to_owned() } else { f.clone() });
            wipe_secret_string(f);
            s.pending_input_sync = Some(s.active_rail);
            val
        });
        cx.notify();
        out
    }

    fn run_seed_job(
        &self,
        prompt: &'static str,
        require_tor: bool,
        job: SeedJob,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live) {
            return self.seed_note(
                "Seed and recovery operations require an unlocked session (not Local only / Offline).",
                cx,
            );
        }
        if require_tor && !live.tor_available {
            return self.seed_note(
                "Connect to the Private Funds Tor proxy before opening or restoring a seed.",
                cx,
            );
        }
        let import_gen = match &job {
            SeedJob::Open { import_gen, .. } => *import_gen,
            _ => None,
        };
        let wid = self.window_id.clone();
        let (ui_gen, seq) = with_window_state(cx, &wid, |s| {
            let seq = s.next_async_seq();
            s.recovery.busy_gen = Some(seq);
            s.recovery.status_note = Some("Confirm your identity to continue…".into());
            (s.ui_generation, seq)
        });
        let is_cur = move |s: &PrivateFundsUiState| {
            s.ui_generation == ui_gen
                && s.active_modal == ActivePrivateModal::SeedRecovery
                && import_gen.is_none_or(|g| g == s.recovery.import_generation)
        };
        cx.notify();
        let fence = (live.service_generation, live.policy_epoch, require_tor);
        let (wid_b, wid_d) = (wid.clone(), wid);
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt.to_owned(),
            fence,
            move |t, msg, ok, cx| {
                t.pf_update(cx, |s| {
                    if finish_req(&mut s.recovery.busy_gen, seq) {
                        s.recovery.status_note = (ok && is_cur(s)).then_some(msg);
                    }
                });
            },
            move |_, now_opt, cx| {
                let ok = with_window_state(cx, &wid_b, |s| {
                    if s.recovery.busy_gen != Some(seq) {
                        return false;
                    }
                    if now_opt.is_none() || !is_cur(s) {
                        (s.recovery.busy_gen, s.recovery.status_note) = (None, None);
                        return false;
                    }
                    if import_gen.is_some() {
                        clear_wallet_reviews(s);
                        wipe_opt_secret(&mut s.preview.railgun_viewing_key_revealed);
                        (
                            s.runtime.chain_id,
                            s.runtime.public_address,
                            s.runtime.private_address,
                        ) = (None, None, None);
                        (s.runtime.all.wallet_session, s.runtime.status_gen) = (None, None);
                        use PrivateFundsRailId as R;
                        s.runtime.all.rails.retain(|r| {
                            !matches!(
                                r.rail,
                                R::Railgun | R::PrivacyPoolsV2 | R::NativeSignerDefi | R::Zama
                            )
                        });
                    }
                    true
                });
                cx.notify();
                ok
            },
            move |svc, pres| run_seed_work(svc, pres, job),
            move |t, res, ok, cx| {
                let refresh = with_window_state(cx, &wid_d, |s| {
                    if !finish_req(&mut s.recovery.busy_gen, seq) {
                        return false;
                    }
                    if !ok || !is_cur(s) {
                        s.recovery.status_note = None;
                        return false;
                    }
                    let do_ref = res.is_ok() || import_gen.is_some();
                    s.recovery.status_note = Some(match res {
                        Ok(r) => apply_seed_reply(s, r),
                        Err(e) => e.to_string(),
                    });
                    do_ref
                });
                if refresh {
                    t.refresh_private_rails_runtime_status(cx);
                }
                cx.notify();
            },
        );
    }

    fn seed_section_row(
        &self,
        st: &PrivateFundsUiState,
        zc: bool,
        gated: bool,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = &SEED_META[usize::from(zc)];
        let phrase = if zc {
            &st.recovery.zcash_seed
        } else {
            &st.recovery.evm_seed
        };
        if let Some(phrase) = phrase {
            let copy = Btn::view(
                format!("{}-copy", m.pfx),
                "Copy (Auto-Scrub)",
                Btn::Ghost,
                off,
                move |t: &mut Self, cx| {
                    let wid = t.window_id.clone();
                    if let Some(sec) = with_window_state(cx, &wid, |s| {
                        s.recovery_seed_mut(zc).clone().map(ZeroizingText::new)
                    }) {
                        copy_owned_secret_to_clipboard(cx, &wid, &t.service, &sec);
                        let msg = format!(
                            "Copied {} to Cloak-owned clipboard (auto-scrubs in 30s or on close/lock).",
                            m.lbl
                        );
                        t.seed_note(&msg, cx);
                    }
                },
                cx,
            );
            let hide = Btn::view(
                format!("{}-hide", m.pfx),
                "Hide & Wipe",
                Btn::Danger,
                false,
                move |t: &mut Self, cx| {
                    scrub_owned_clipboard_if_matching(cx, &t.window_id, None, &t.service);
                    t.pf_update(cx, |s| {
                        wipe_opt_secret(s.recovery_seed_mut(zc));
                        s.recovery.status_note =
                            Some(format!("Wiped {} from RAM and owned clipboard.", m.lbl));
                    });
                },
                cx,
            );
            return Row::selectable(
                format!("{}-revealed", m.pfx),
                m.rev_t,
                phrase.clone(),
                true,
                Btn::pair(copy, hide),
                cx,
            );
        }
        let mk = Btn::view(
            m.cid,
            m.clbl,
            if zc { Btn::Ghost } else { Btn::Primary },
            gated,
            move |t: &mut Self, cx| {
                t.run_seed_job(m.create_prompt, false, SeedJob::Create { zcash: zc }, cx);
            },
            cx,
        );
        let open = Btn::view(
            m.oid,
            m.olbl,
            Btn::Ghost,
            gated || !tor,
            move |t: &mut Self, cx| {
                let phrase = t.take_secret_draft(|s| &mut s.recovery.import_draft, true, cx);
                if phrase.split_whitespace().count() != m.words {
                    drop(phrase);
                    return t.seed_note(m.word_err, cx);
                }
                let (chain_id, import_gen) = if zc {
                    (0, None)
                } else {
                    let (c, g) = with_window_state(cx, &t.window_id, |s| {
                        (s.recovery.evm_chain_id, s.recovery.import_generation)
                    });
                    (c, Some(g))
                };
                let job = SeedJob::Open {
                    zcash: zc,
                    phrase,
                    chain_id,
                    import_gen,
                };
                t.run_seed_job(m.open_prompt, true, job, cx);
            },
            cx,
        );
        Row::sub(m.title, m.detail, Btn::pair(mk, open), cx)
    }

    fn render_seed_recovery_modal(
        &self,
        st: &PrivateFundsUiState,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let gated = off || st.recovery.busy_gen.is_some() || self.is_any_break_ui_active(cx);
        let export_btn = |id: &'static str,
                          lbl: &'static str,
                          style: Btn,
                          zc: bool,
                          cx: &mut Context<Self>| {
            Btn::view(
                id,
                lbl,
                style,
                gated,
                move |t: &mut Self, cx| {
                    let pass = t.take_secret_draft(|s| &mut s.recovery.passphrase_draft, false, cx);
                    if pass.trim().chars().count() < 12 {
                        drop(pass);
                        return t.seed_note(
                            Format::pick(
                                zc,
                                "Enter a passphrase of at least 12 characters for .cloakzcash export.",
                                "Enter a backup passphrase of at least 12 characters first.",
                            ),
                            cx,
                        );
                    }
                    let p = Format::pick(
                        zc,
                        "Confirm it is you to export an encrypted 0600 Zcash recovery backup.",
                        "Confirm it is you to export an encrypted 0600 .cloakvault backup.",
                    );
                    t.run_seed_job(p, false, SeedJob::Export { zcash: zc, pass }, cx);
                },
                cx,
            )
        };
        let exp_evm = export_btn(
            "pf-vault-export",
            "Export .cloakvault (0600)",
            Btn::Primary,
            false,
            cx,
        );
        let rst_evm = Btn::view(
            "pf-vault-restore",
            "Restore .cloakvault",
            Btn::Ghost,
            gated,
            |t: &mut Self, cx| {
                let pass = t.take_secret_draft(|s| &mut s.recovery.passphrase_draft, false, cx);
                let raw = with_window_state(cx, &t.window_id, |s| {
                    s.recovery.restore_path_draft.trim().to_owned()
                });
                if raw.is_empty() || pass.trim().is_empty() {
                    drop(pass);
                    return t.seed_note(
                        "Enter both the .cloakvault file path and passphrase above.",
                        cx,
                    );
                }
                t.run_seed_job(
                    "Confirm it is you to decrypt and restore a .cloakvault backup.",
                    false,
                    SeedJob::Restore {
                        path: PathBuf::from(raw),
                        pass,
                    },
                    cx,
                );
            },
            cx,
        );
        let exp_zc = export_btn(
            "pf-seed-zcash-export",
            "Export .cloakzcash",
            Btn::Ghost,
            true,
            cx,
        );
        let bars = choice_bar(
            "pf-seed-evm-chain",
            st.recovery.evm_chain_id,
            &[
                (11_155_111, "Sepolia (Testnet)"),
                (1, "Ethereum"),
                (8_453, "Base"),
            ],
            &self.window_id,
            PrivateFundsUiState::select_import_chain,
            cx,
        );
        let mut p = FormPageBuilder::new("private-seed-modal-body")
            .gap(10.)
            .banner(
                NoticeTone::SecurityOrange,
                "Fresh OS Owner Presence & Zero Plaintext Disk Storage",
                Some(
                    "Every seed creation, import, and encrypted backup export requires fresh \
                     Owner Presence. Revealed seeds stay strictly in volatile RAM and wipe on \
                     close, lock, or rail switch."
                        .into(),
                ),
                cx,
            )
            .when_some(st.recovery.status_note.clone(), |p, note| {
                p.banner(
                    NoticeTone::InfoBlue,
                    "Vault & Seed Status",
                    Some(note.into()),
                    cx,
                )
            })
            .child(bars);
        if let Some(inp) = st.inputs.as_ref() {
            if st.pending_modal_focus {
                let fields = [inp.seed_import.clone(), inp.vault_passphrase.clone()];
                p = p.child(WindowStore::mount_hook(move |w, cx| {
                    for f in fields {
                        f.update(cx, |i, cx| i.set_masked(true, w, cx));
                    }
                }));
            }
            p = p
                .field_strip([UiSurface::masked_input(
                    "pf-seed-import-input",
                    &inp.seed_import,
                    false,
                )
                .into_any_element()])
                .field_strip([
                    UiSurface::masked_input(
                        "pf-vault-passphrase-input",
                        &inp.vault_passphrase,
                        false,
                    )
                    .into_any_element(),
                    flex_in("pf-vault-path-input", 180., &inp.vault_path),
                ]);
        } else {
            p = p.field_strip([self.edit_inputs(
                "pf-seed-init-inputs",
                "Open Recovery Input Fields…",
                cx,
            )]);
        }
        p.bare_section("private-seed-recovery-group", cx)
            .row(self.seed_section_row(st, false, gated, tor, off, cx))
            .row(self.seed_section_row(st, true, gated, tor, off, cx))
            .sub(
                "Encrypted .cloakvault Backup (PBKDF2 600k + ChaCha20-Poly1305)",
                "Exports owner-only 0600 encrypted archive into Cloak's backups folder; zero plaintext secrets.",
                Btn::pair(exp_evm, rst_evm),
                cx,
            )
            .sub(
                "Encrypted 0600 Zcash Recovery Envelope",
                "Exports an encrypted .cloakzcash recovery file via cloak-zcash-wallet using the passphrase above.",
                exp_zc,
                cx,
            )
            .when_some(st.recovery.last_backup.as_ref(), |p, bkp| {
                p.row(readout_row(
                    "pf-vault-last-backup",
                    "Latest Encrypted 0600 Backup",
                    format!("{} · SHA-256 {}…", bkp.path, bkp.sha256_prefix),
                    Format::plural(bkp.entry_count, "entry", "entries"),
                    cx,
                ))
            })
            .finish(cx)
    }

    fn render_privacy_audit_modal(
        &self,
        st: &PrivateFundsUiState,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let conn = Format::pick(
            off,
            "Offline",
            Format::pick(tor, "Proxy reachable", "Tor required"),
        );
        let (fixture, preview) = (
            self.service.is_fixture_mode(),
            self.break_ui_mode(cx) != BreakUiMode::Normal,
        );
        let blocked = off || !tor || st.privacy_shield_hidden;
        let views = &st.wallet_views;
        let detail = if blocked {
            "Unlock Private Funds, show balances and connect through Tor."
        } else if fixture {
            "Fixture preview. Settle a Fund AI sample to add a test vault."
        } else if preview {
            "Leave the preview to check wallet balances."
        } else if st.runtime.chain_id.is_none() {
            "Open a wallet in Vault & Seed to check balances."
        } else if views.vaults.as_ref().is_some_and(|r| r.is_empty()) {
            "No one-time vaults in this wallet."
        } else {
            "Check balances over Tor. Sweep previews never move funds."
        };
        let probing = matches!(views.pending, Some((WalletRead::Vaults, _)));
        let dis = blocked
            || views.pending.is_some()
            || (!fixture && (preview || st.runtime.chain_id.is_none()));
        let refresh = Btn::view(
            "pf-audit-refresh",
            Format::pick(probing, "Refreshing…", "Refresh vaults"),
            Btn::Ghost,
            dis,
            |t: &mut Self, cx| {
                #[cfg(any(test, feature = "fixture-pilot"))]
                if t.service.is_fixture_mode() {
                    return t.pf_update(cx, |s| {
                        for st in s.fixture_vaults.values_mut() {
                            if *st == FixtureSweep::ReadFailed {
                                *st = FixtureSweep::Pending;
                            }
                        }
                    });
                }
                t.load_wallet_view(
                    WalletRead::Vaults,
                    DesktopService::ephemeral_vaults,
                    |s, v| s.wallet_views.vaults = Some(v.into()),
                    cx,
                );
            },
            cx,
        );
        let mut p = FormPageBuilder::new("private-audit-modal-body")
            .gap(12.)
            .bare_section("private-audit-vaults", cx)
            .sub("One-time vaults", detail, refresh, cx);
        if !blocked && !fixture && !preview {
            for v in views.vaults.as_deref().unwrap_or_default() {
                let idx = v.address_index;
                let chk = matches!(views.pending, Some((WalletRead::Sweep(i), _)) if i == idx);
                let mut d = format!(
                    "{} · {}",
                    v.ephemeral_address,
                    super::models::vault_summary(v)
                );
                if let Some(sim) = views.sweep.as_ref().filter(|s| s.address_index == idx) {
                    d += &format!(
                        " · Preview only · {} {} to your {} pool. Exact fees unavailable.",
                        sim.amount_decimal, sim.symbol, sim.pool
                    );
                }
                let right = match v.sweep_request_id {
                    Some(id) => Btn::view(
                        format!("pf-sweep-preview-{idx}"),
                        Format::pick(chk, "Checking…", "Preview sweep to my pool"),
                        Btn::Ghost,
                        views.pending.is_some(),
                        move |t: &mut Self, cx| {
                            t.load_wallet_view(
                                WalletRead::Sweep(idx),
                                move |s| s.simulate_owner_pool_sweep(idx, id),
                                |s, sim| s.wallet_views.sweep = Some(sim),
                                cx,
                            );
                        },
                        cx,
                    )
                    .into_any_element(),
                    None => div().into_any_element(),
                };
                p = p.selectable(
                    format!("pf-vault-{idx}"),
                    format!("Vault #{idx}"),
                    d,
                    true,
                    right,
                    cx,
                );
            }
        }
        #[cfg(any(test, feature = "fixture-pilot"))]
        if !blocked && fixture {
            for (&id, &state) in &st.fixture_vaults {
                p = p.row(self.fixture_sweep_row(id, state, cx));
            }
        }
        let reads = Format::pick(tor && !off, "Tor available", "Blocked");
        p.section("private-audit-checklist", "Privacy checks", cx)
            .kv_rows(
                [
                    ("Wallet storage", "Owner-only encrypted files", "Policy"),
                    ("Proof files", "Hash check before use", "On demand"),
                    ("Private Funds Tor", "Separate from AI traffic", conn),
                    ("Network reads", "Multiple providers over Tor", reads),
                    ("Proofs", "Local proofs and bulk screening", "Policy"),
                ],
                cx,
            )
            .finish(cx)
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn fixture_sweep_row(
        &self,
        id: uuid::Uuid,
        state: FixtureSweep,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use FixtureSweep::*;
        let (status, acts): (_, &[(&str, FixtureSweep)]) = match state {
            Ready => ("Ready", &[("Simulate sweep to my pool", Pending)]),
            ReadFailed => ("Balance read failed", &[("Retry read", Pending)]),
            Reverted => ("Reverted · Balance remains in vault", &[]),
            Confirmed => ("Confirmed in your test pool", &[]),
            Pending => (
                "Pending",
                &[
                    ("Confirm", Confirmed),
                    ("Revert", Reverted),
                    ("Fail read", ReadFailed),
                ],
            ),
        };
        let req = format!("sweep-{id}");
        let mut bar = UiSurface::bar();
        for &(lbl, next) in acts {
            bar = bar.child(Btn::v_ghost(
                format!("{req}-{lbl}"),
                lbl,
                move |t: &mut Self, cx| {
                    t.pf_update(cx, |s| {
                        if let Some(cur) = s.fixture_vaults.get_mut(&id)
                            && *cur == state
                        {
                            *cur = next;
                        }
                    });
                },
                cx,
            ));
        }
        Row::sub(format!("Simulated vault · {status}"), req, bar, cx)
    }

    pub(super) fn stage_allowance_revoke(
        &mut self,
        item: &AllowanceItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wid = self.window_id.clone();
        ensure_window_inputs(window, cx, &wid);
        let err =
            |msg: &'static str, cx: &mut Context<Self>| self.pf_update(cx, |s| s.set_error(msg));
        let Ok(sp_bytes) = parse_eip55_or_hex_address(&item.spender_address) else {
            return err("Invalid spender address for allowance revoke.", cx);
        };
        if sp_bytes == [0u8; 20] {
            return err("Zero spender address is blocked.", cx);
        }
        let Ok(token) = parse_nonzero_evm_addr(&item.token_address) else {
            return err("Invalid or zero token address for allowance revoke.", cx);
        };
        let sp: String = sp_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let Some(cid) = with_window_state(cx, &wid, |s| {
            s.cs.live_receipt = None;
            s.allow
                .chain_ids
                .get(&item.id)
                .copied()
                .or(s.runtime.chain_id)
        }) else {
            return err(
                "Rescan allowances to confirm the chain ID before revoking.",
                cx,
            );
        };
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::NativeSignerDefi,
            "evm.allowance.revoke",
            format!(
                "Revoke {} allowance for {}",
                item.token_symbol, item.spender_label
            ),
            (cid, is_known_mainnet(cid)),
            token,
            format!("0 {} (Revoke)", item.token_symbol),
            "Sets ERC-20 allowance strictly to 0 over Tor.",
        )
        .live_token(item.token_symbol.clone(), item.token_decimals);
        spec.calldata_hex = format!("0x095ea7b3{sp:0>64}{:0>64}", "0");
        spec.requested_micro_usd = Some(0);
        self.stage_rail_clear_sign(
            spec,
            Some(StagedConfirmEffect::AllowanceRevoke {
                allowance_id: item.id.clone(),
            }),
            cx,
        );
    }
}
