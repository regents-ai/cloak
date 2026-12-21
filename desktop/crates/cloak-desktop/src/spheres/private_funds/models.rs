//! Schema-driven row models & `/break-ui` data-boundary fixtures for all 11 rails.
//! Honesty contract: `BreakUiMode::Normal` NEVER fabricates balances, notes, hardware, or allowances.

use cloak_core::monerium::{MoneriumOrderIntent, MoneriumOrderPhase};
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    EphemeralVaultStatus, PoolStatsSnapshot,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, PrivateFundsRailId, format_eur_cents, format_iban_display,
    format_zatoshis_exact,
};
use cloak_desktop_service::{
    ActivityOutcome, ClearSignActivityRecord, DesktopService, ServiceError,
};
use cloak_ui_kit::{BreakUiMode, Format, NoticeTone};
use wallet_clear_sign_core::{
    DisplayLocale, TxObservation, TxStatus, UntrustedSource, UntrustedText, parse_checked_decimal,
};

use super::state::{AllowanceItem, PrivateFundsUiState};

#[derive(Debug, Clone)]
pub struct PrivateListRow {
    pub id: String,
    pub primary: String,
    pub secondary: String,
    pub trailing_value: String,
    pub status_label: String,
    pub status_tone: NoticeTone,
    pub action_label: Option<&'static str>,
    pub action_payload: Option<String>,
}

impl PrivateListRow {
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || [
                &self.primary,
                &self.secondary,
                &self.status_label,
                &self.trailing_value,
            ]
            .iter()
            .any(|f| f.to_ascii_lowercase().contains(q))
    }

    fn new(
        id: impl Into<String>,
        primary: impl Into<String>,
        secondary: impl Into<String>,
        trailing_value: impl Into<String>,
        (lbl, status_tone): (&'static str, NoticeTone),
        action: Option<(&'static str, String)>,
    ) -> Self {
        let (action_label, action_payload) = action.unzip();
        Self {
            id: id.into(),
            primary: primary.into(),
            secondary: secondary.into(),
            trailing_value: trailing_value.into(),
            status_label: lbl.into(),
            status_tone,
            action_label,
            action_payload,
        }
    }

    fn activity(id: &str, fields: [&str; 3], outcome: ActivityOutcome, hidden: bool) -> Self {
        let [h, d, a] = fields.map(|v| mask_if_shielded(v, hidden));
        Self::new(id, h, d, a, activity_outcome_badge(outcome), None)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HardwareDeviceRow {
    pub id: &'static str,
    pub model: &'static str,
    pub transport: &'static str,
    pub firmware: &'static str,
    pub allowed: bool,
    pub verified: bool,
    pub note: &'static str,
}

pub fn mask_if_shielded(value: &str, hidden: bool) -> String {
    if hidden {
        "••••••".into()
    } else {
        value.to_owned()
    }
}

pub fn sanitize_untrusted(raw: &str) -> String {
    UntrustedText::new(UntrustedSource::CallerNote, raw).sanitized_display()
}

pub fn pool_summary(stats: &PoolStatsSnapshot, asset: &str) -> String {
    let mut parts = vec![format!("Block {}", stats.as_of_block)];
    if stats.is_stale() {
        parts.push("Sync for recent activity".into());
    }
    if let Some(tok) = stats
        .tokens
        .iter()
        .find(|t| t.token_symbol.eq_ignore_ascii_case(asset))
        .or_else(|| stats.tokens.first())
    {
        parts.push(format!(
            "{} {} · Reported in 24h · {} deposits, {} exits",
            tok.pool_balance_decimal, tok.token_symbol, tok.deposits_24h, tok.exits_24h
        ));
    }
    parts.join(" · ")
}

pub fn vault_summary(v: &EphemeralVaultStatus) -> String {
    let Some(chain) = v.polled_chain_id else {
        return format!(
            "Open the wallet on chain {} to check balances.",
            v.destination_chain_id
        );
    };
    if v.balance_read_failed {
        return "Couldn’t read balances. Refresh vaults to retry.".into();
    }
    let mut out = format!(
        "Chain {chain} · {} USDC · {} ETH",
        v.live_usdc_decimal, v.live_eth_decimal
    );
    if let Some(w) = &v.live_weth_decimal {
        out.push_str(&format!(" · {w} WETH"));
    }
    if let Some(r) = &v.sweep_blocked_reason {
        out.push_str(&format!(" · {}", sanitize_untrusted(r)));
    }
    out
}

pub fn hardware_devices_for_mode(mode: BreakUiMode) -> Vec<HardwareDeviceRow> {
    const ALL: &[&str] = &[
        "ledger-flex-usb|Ledger Flex|USB HID|FW v1.2.0 · ETH v1.12.0|1|1|Vector-verified USB HID framing (physical audit pending).",
        "trezor-safe5-usb|Trezor Safe 5|USB HID|FW v2.8.7|1|1|USB HID 452/464 vector-verified; physical audit pending.",
        "ledger-nanos-eol|Ledger Nano S (EOL)|USB HID|FW v2.1.0|0|0|Blocked by minimum firmware policy: Nano S is end-of-life.",
        "ledger-nanox-ble|Ledger Nano X|Bluetooth (blocked)|FW v2.2.4|0|0|Wireless bridges refused. Connect via USB cable.",
        "trezor-unverified|Trezor Safe 5|USB HID|Unverified firmware|1|0|Firmware unverified; manual device check required.",
    ];
    let rows = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => &[][..],
        BreakUiMode::One => &ALL[..1],
        BreakUiMode::WorstCase => &ALL[2..],
        BreakUiMode::Huge => &ALL[..3],
    };
    rows.iter()
        .map(|row| {
            let mut p = row.split('|');
            let mut next = || p.next().unwrap_or("");
            HardwareDeviceRow {
                id: next(),
                model: next(),
                transport: next(),
                firmware: next(),
                allowed: next() == "1",
                verified: next() == "1",
                note: next(),
            }
        })
        .collect()
}

pub fn allowances_for_mode(base: &[AllowanceItem], mode: BreakUiMode) -> Vec<AllowanceItem> {
    use AllowanceBadgeState::*;
    const ONE: &[&str] = &[concat!(
        "allow-permit2-usdc|USDC|6|0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48|",
        "Uniswap Permit2|0x000000000022D473030F116dDEE9F6B43aC78BA3|Unlimited USDC|u"
    )];
    const WORST: &[&str] = &[
        concat!(
            "allow-worst-1|USDC.e|6|0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913|",
            "Aleksandra Wiśniewska-Kowalczyk Vault\u{202E}evil|",
            "0xdeadbeef00000000000000000000000000000000|",
            "115,792,089,237,316,195,423,570 USDC.e|u"
        ),
        concat!(
            "allow-worst-2|wstETH|18|0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0|",
            "northwind-treasury.long-subdomain.eth|",
            "0x9641d764fc13c8B624c04430C7356C1C7C8102e2|",
            "0.000000000000000001 wstETH|p"
        ),
        concat!(
            "allow-worst-3|J|18|0x1111111111111111111111111111111111111111|",
            "Jo|0x2222222222222222222222222222222222222222|0 J|r"
        ),
    ];
    let parse = |rows: &[&str]| {
        Format::pipe_parse(rows, 8, |p| AllowanceItem {
            id: p[0].into(),
            token_symbol: p[1].into(),
            token_decimals: p[2].parse().unwrap_or(18),
            token_address: p[3].into(),
            spender_label: sanitize_untrusted(p[4]),
            spender_address: p[5].into(),
            amount_display: p[6].into(),
            state: match p[7] {
                "u" => UnlimitedRisk,
                "p" => RevokePending,
                "r" => RevokedVerified,
                _ => BoundedActive,
            },
        })
    };
    match mode {
        BreakUiMode::Normal => base.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One if !base.is_empty() => base.iter().take(1).cloned().collect(),
        BreakUiMode::One => parse(ONE),
        BreakUiMode::WorstCase => parse(WORST),
        BreakUiMode::Huge => (0..1_284usize)
            .map(|i| {
                let (sym, dec) = if i.is_multiple_of(2) {
                    ("USDC", 6)
                } else {
                    ("WETH", 18)
                };
                let (state, amt) = match i % 4 {
                    0 => (UnlimitedRisk, format!("Unlimited {sym}")),
                    1 => (BoundedActive, format!("{}.00 {sym}", i % 500 + 1)),
                    2 => (RevokePending, format!("0 {sym} (pending)")),
                    _ => (RevokedVerified, format!("0 {sym}")),
                };
                AllowanceItem {
                    id: format!("allow-huge-{i}"),
                    token_symbol: sym.into(),
                    token_decimals: dec,
                    token_address: format!("0x{:040x}", i + 0x1000),
                    spender_label: format!("Protocol Spender #{:04}", i + 1),
                    spender_address: format!("0x{:040x}", i + 0x9000),
                    amount_display: amt,
                    state,
                }
            })
            .collect(),
    }
}

pub fn activity_outcome_badge(outcome: ActivityOutcome) -> (&'static str, NoticeTone) {
    use NoticeTone as T;
    let tone = match outcome {
        ActivityOutcome::PreviewDryRun => T::InfoBlue,
        ActivityOutcome::AwaitingSignature
        | ActivityOutcome::Submitted
        | ActivityOutcome::OutcomeUnknown => T::SecurityOrange,
        ActivityOutcome::Confirmed => T::LiveGreen,
        ActivityOutcome::RevertedWithFees => T::ErrorRed,
        ActivityOutcome::Expired => T::Neutral,
    };
    (outcome.label(), tone)
}

pub fn live_clear_sign_row(rec: &ClearSignActivityRecord, hidden: bool) -> PrivateListRow {
    PrivateListRow::activity(
        &rec.attempt_id,
        [&rec.headline, &rec.detail, &rec.amount_display],
        rec.outcome,
        hidden,
    )
}

pub fn rail_rows_for_mode_with_live(
    st: &PrivateFundsUiState,
    rail: PrivateFundsRailId,
    mode: BreakUiMode,
    service_live_outcomes: &[ClearSignActivityRecord],
) -> Vec<PrivateListRow> {
    let h = st.privacy_shield_hidden;
    let raw = match mode {
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::Normal => live_honest_rows(st, rail, h, service_live_outcomes),
        BreakUiMode::One => one_sample_row(rail, h),
        BreakUiMode::WorstCase => worst_case_rows(rail, h),
        BreakUiMode::Huge => huge_rows(rail, h),
    };
    let q = st.filter_query.trim().to_ascii_lowercase();
    raw.into_iter().filter(|r| r.matches(&q)).collect()
}

pub struct ActivityEntry {
    pub source: &'static str,
    pub network: &'static str,
    pub updated: String,
    pub row: PrivateListRow,
}

fn transaction_badge(tx: &TxObservation) -> (&'static str, NoticeTone) {
    let outcome = match tx.status {
        TxStatus::PreparedNotSent => return ("Prepared · Not sent", NoticeTone::Neutral),
        TxStatus::Submitted | TxStatus::AwaitingConfirmation => ActivityOutcome::Submitted,
        TxStatus::Confirmed if tx.receipt_verified => ActivityOutcome::Confirmed,
        TxStatus::RevertedWithFees if tx.receipt_verified => ActivityOutcome::RevertedWithFees,
        TxStatus::Expired => ActivityOutcome::Expired,
        _ => ActivityOutcome::OutcomeUnknown,
    };
    activity_outcome_badge(outcome)
}

pub fn wallet_activity(service: &DesktopService) -> Result<Vec<ActivityEntry>, ServiceError> {
    let mut entries = Vec::new();
    for item in service.snapshot()?.inbox {
        let review = service.open_owner_review(&item.proposal_id)?;
        let Some(op) = review.operation else { continue };
        let network = review.plan.chain_context.network_class.persistent_badge();
        let headline = sanitize_untrusted(&review.plan.headline);
        let title = format!("{network} · {headline}");
        if op.transactions.is_empty()
            && matches!(
                op.execution_stage.as_str(),
                "outcome_unknown" | "reorged_missing" | "submitted" | "dispatch_claimed"
            )
        {
            entries.push(ActivityEntry {
                source: "Transactions",
                network,
                updated: item.updated_at_rfc3339,
                row: PrivateListRow::new(
                    format!("activity-{}-operation", item.proposal_id),
                    title,
                    wallet_clear_sign_core::types::UNCERTAIN_DISPATCH_MESSAGE,
                    "",
                    activity_outcome_badge(ActivityOutcome::OutcomeUnknown),
                    None,
                ),
            });
            continue;
        }
        for (i, tx) in op.transactions.into_iter().enumerate() {
            let fee = tx
                .fee_charged
                .as_ref()
                .and_then(|f| f.format_with_unit(DisplayLocale::EnUs).ok())
                .map(|f| format!("Fee {f}"))
                .unwrap_or_default();
            entries.push(ActivityEntry {
                source: "Transactions",
                network,
                updated: item.updated_at_rfc3339.clone(),
                row: PrivateListRow::new(
                    format!("activity-{}-{i}", item.proposal_id),
                    title.clone(),
                    sanitize_untrusted(&tx.tx_ref),
                    fee,
                    transaction_badge(&tx),
                    None,
                ),
            });
        }
    }
    let review_net = if service.is_fixture_mode() {
        "Fixture"
    } else {
        ""
    };
    let orders = service.monerium_activity()?;
    for intent in &orders {
        entries.push(ActivityEntry {
            source: "Reviews",
            network: intent.environment.display_name(),
            row: monerium_intent_row(intent, false),
            updated: intent.updated_at.clone(),
        });
    }
    for rec in service.list_clear_sign_outcomes() {
        if rec.rail_key == "Monerium"
            && orders.iter().any(|order| order.intent_id == rec.attempt_id)
        {
            continue;
        }
        entries.push(ActivityEntry {
            source: if rec.outcome == ActivityOutcome::PreviewDryRun {
                "Previews"
            } else {
                "Reviews"
            },
            network: review_net,
            row: live_clear_sign_row(&rec, false),
            updated: rec.updated_at,
        });
    }
    entries.sort_by(|a, b| b.updated.cmp(&a.updated));
    Ok(entries)
}

pub fn activity_csv<'a>(entries: impl Iterator<Item = &'a ActivityEntry>) -> String {
    use cloak_core::cloud_usage::csv_formula_safe;
    fn amount_only(v: &str) -> &str {
        match v.split_once(' ') {
            Some((n, "USDC" | "ETH" | "USDC.e" | "ZEC" | "TAZ" | "EUR" | "xDAI"))
                if parse_checked_decimal(n, 18).is_ok() =>
            {
                v
            }
            _ if v.is_empty() => "",
            _ => "[REDACTED]",
        }
    }
    let mut csv = String::from("updated,source,network,status,amount,fee\r\n");
    for e in entries {
        let when = chrono::DateTime::parse_from_rfc3339(&e.updated)
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();
        let (amt, fee) = e
            .row
            .trailing_value
            .strip_prefix("Fee ")
            .map_or((e.row.trailing_value.as_str(), ""), |f| ("", f));
        let fields = [
            when.as_str(),
            e.source,
            e.network,
            &e.row.status_label,
            amount_only(amt),
            amount_only(fee),
        ];
        csv.push_str(&fields.map(csv_formula_safe).join(","));
        csv.push_str("\r\n");
    }
    csv
}

fn monerium_intent_row(intent: &MoneriumOrderIntent, hidden: bool) -> PrivateListRow {
    use MoneriumOrderPhase as P;
    let tone = match intent.phase {
        P::Processed => NoticeTone::LiveGreen,
        P::Submitted => NoticeTone::InfoBlue,
        P::Reconciling | P::Submitting => NoticeTone::SecurityOrange,
        P::Failed => NoticeTone::ErrorRed,
        P::Prepared | P::Cancelled => NoticeTone::Neutral,
    };
    let name = mask_if_shielded(&sanitize_untrusted(&intent.recipient_name), hidden);
    let iban = mask_if_shielded(&intent.preview.recipient_iban_display, hidden);
    PrivateListRow::new(
        format!("monerium-intent-{}", intent.intent_id),
        format!("SEPA {} · {name}", intent.environment.display_name()),
        format!("{iban} · {}", intent.chain.display_name()),
        mask_if_shielded(&intent.preview.amount_eur_formatted, hidden),
        (intent.phase.display_label(), tone),
        None,
    )
}

fn live_honest_rows(
    st: &PrivateFundsUiState,
    rail: PrivateFundsRailId,
    hidden: bool,
    outcomes: &[ClearSignActivityRecord],
) -> Vec<PrivateListRow> {
    let key = format!("{rail:?}");
    let mut rows: Vec<_> = outcomes
        .iter()
        .filter(|r| r.rail_key == key)
        .map(|r| live_clear_sign_row(r, hidden))
        .collect();
    if rail == PrivateFundsRailId::Monerium
        && let Some(ref snap) = st.monerium.snapshot
    {
        rows.retain(|row| {
            !snap
                .journal
                .intents
                .iter()
                .any(|intent| intent.intent_id == row.id)
        });
        rows.extend(
            snap.journal
                .intents
                .iter()
                .map(|order| monerium_intent_row(order, hidden)),
        );
        for order in &snap.journal.orders {
            if snap
                .journal
                .intents
                .iter()
                .any(|intent| intent.monerium_order_id.as_deref() == Some(order.id.as_str()))
            {
                continue;
            }
            use cloak_core::monerium::{MoneriumOrderKind as K, MoneriumOrderState as S};
            let incoming = order.kind == K::Issue;
            let badge = match order.state {
                S::Processed => ("Processed", NoticeTone::LiveGreen),
                S::Placed => ("Placed", NoticeTone::InfoBlue),
                S::Pending => ("Pending", NoticeTone::SecurityOrange),
                S::Rejected => ("Rejected", NoticeTone::ErrorRed),
            };
            let title = if incoming {
                "Incoming SEPA → EURe"
            } else {
                "Outgoing EURe → SEPA"
            };
            let cp_name = order
                .counterpart
                .as_ref()
                .map(|c| sanitize_untrusted(&c.details.name))
                .filter(|s| !s.is_empty());
            let detail = [
                cp_name,
                order.memo.as_deref().map(sanitize_untrusted),
                Some(order.chain.clone()),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            let amt = mask_if_shielded(
                &format!("{}€{}", if incoming { "+" } else { "−" }, order.amount),
                hidden,
            );
            rows.push(PrivateListRow::new(
                format!("monerium-order-{}", order.id),
                title,
                mask_if_shielded(&detail, hidden),
                amt,
                badge,
                None,
            ));
        }
    }
    rows.extend(
        st.dry_run_records
            .iter()
            .filter(|rec| rail == PrivateFundsRailId::Overview || rec.rail == rail)
            .map(|rec| {
                PrivateListRow::activity(
                    &rec.id,
                    [&rec.headline, &rec.detail, &rec.amount_display],
                    ActivityOutcome::PreviewDryRun,
                    hidden,
                )
            }),
    );
    rows
}

fn one_sample_row(rail: PrivateFundsRailId, h: bool) -> Vec<PrivateListRow> {
    let val = match rail {
        PrivateFundsRailId::Zcash => format_zatoshis_exact(100_000_000),
        PrivateFundsRailId::Monerium => format_eur_cents(10_000),
        PrivateFundsRailId::GnosisVpn => "Selected".into(),
        _ => "1.00 USDC".into(),
    };
    vec![PrivateListRow::new(
        format!("{}-one-1", rail.key()),
        format!("{} · Single Entry", rail.spec().short_label),
        "Dev /break-ui single-item fixture (1 entry)",
        mask_if_shielded(&val, h),
        ("Preview", NoticeTone::InfoBlue),
        None,
    )]
}

fn worst_case_rows(rail: PrivateFundsRailId, h: bool) -> Vec<PrivateListRow> {
    let hash = Format::middle_truncate(
        "0xf4e3d2c1b0a99887766554433221100ffeeddccbbaa9988776655443322110ab",
        20,
    );
    let iban = format_iban_display("MT84MALT011000012345MTLCAST001S");
    let bidi = sanitize_untrusted("Treasury Settlement — 日本語 \u{202E}0x0000evil");
    let ua = Format::middle_truncate(
        "utest1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq9z8y7x",
        26,
    );
    let k = rail.key();
    vec![
        PrivateListRow::new(
            format!("{k}-w1"),
            format!("aleksandra-wisniewska-kowalczyk.northwind-holdings.eth · {bidi}"),
            format!("Hash {hash} · IBAN {iban}"),
            mask_if_shielded("999,999,999.99999999", h),
            ("Outcome unknown", NoticeTone::ErrorRed),
            Some(("Reconcile", "worst-1".into())),
        ),
        PrivateListRow::new(
            format!("{k}-w2"),
            "Jo",
            "Missing memo · Zero spendable · Pack missing",
            mask_if_shielded("0.00", h),
            ("Pack missing", NoticeTone::SecurityOrange),
            Some(("Verify Pack", "worst-2".into())),
        ),
        PrivateListRow::new(
            format!("{k}-w3"),
            format!("Long UA/PQ: {ua}"),
            "Locked · Mainnet guard active",
            mask_if_shielded(&format_zatoshis_exact(1), h),
            ("Locked", NoticeTone::Neutral),
            None,
        ),
    ]
}

fn huge_rows(rail: PrivateFundsRailId, h: bool) -> Vec<PrivateListRow> {
    const STATUS: [(&str, NoticeTone); 5] = [
        ("Outcome unknown", NoticeTone::SecurityOrange),
        ("Confirmed", NoticeTone::LiveGreen),
        ("Pending", NoticeTone::InfoBlue),
        ("Reverted", NoticeTone::ErrorRed),
        ("Verified", NoticeTone::Neutral),
    ];
    (0..1_284usize)
        .map(|i| {
            let hash = format!("0x{:064x}", i.wrapping_mul(0x9e37_79b9) + 1);
            let amt = match rail {
                PrivateFundsRailId::Zcash => format_zatoshis_exact(((i as u64) + 1) * 125_000),
                PrivateFundsRailId::Monerium => format_eur_cents(((i as u64) + 1) * 175),
                PrivateFundsRailId::GnosisVpn => format!("{} ms · 2-hop", 28 + (i % 180)),
                _ => format!("{}.{:04} USDC", (i % 5000) + 1, (i * 37) % 10_000),
            };
            PrivateListRow::new(
                format!("{}-row-{i}", rail.key()),
                format!("{} Entry #{:04}", rail.spec().short_label, i + 1),
                format!(
                    "Ref {} · Stress fixture",
                    Format::middle_truncate(&hash, 20)
                ),
                mask_if_shielded(&amt, h),
                STATUS[i % 5],
                (i % 5 == 0).then(|| ("Reconcile", format!("row-{i}"))),
            )
        })
        .collect()
}

#[cfg(test)]
mod n2_activity_projection_tests {
    use super::*;
    use crate::spheres::private_funds::state::LocalDryRunRecord;

    #[test]
    fn live_clear_sign_outcomes_never_render_as_dry_run_only() {
        let mut st = PrivateFundsUiState::default();
        st.dry_run_records.push(LocalDryRunRecord {
            id: "dryrun-1".into(),
            rail: PrivateFundsRailId::NativeSignerDefi,
            headline: "Preview Swap".into(),
            detail: "Not broadcast".into(),
            amount_display: "1.0 USDC".into(),
        });
        let live = [
            ActivityOutcome::AwaitingSignature,
            ActivityOutcome::Submitted,
            ActivityOutcome::Confirmed,
            ActivityOutcome::RevertedWithFees,
            ActivityOutcome::Expired,
            ActivityOutcome::OutcomeUnknown,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, outcome)| ClearSignActivityRecord {
            attempt_id: format!("att-live-{i}"),
            proposal_id: format!("pf-plan-r1-{i:012}"),
            rail_key: format!("{:?}", PrivateFundsRailId::NativeSignerDefi),
            headline: format!("Live #{i}"),
            detail: "0xabc".into(),
            amount_display: "10.0 USDC".into(),
            outcome,
            tx_hash: Some("0xabc".into()),
            updated_at: "2026-12-17T00:00:00Z".into(),
        })
        .collect::<Vec<_>>();

        let rows = rail_rows_for_mode_with_live(
            &st,
            PrivateFundsRailId::NativeSignerDefi,
            BreakUiMode::Normal,
            &live,
        );
        for rec in &live {
            let row = rows
                .iter()
                .find(|r| r.id == rec.attempt_id)
                .expect("live row");
            assert_ne!(row.status_label, "Dry-run only");
            assert_eq!(row.status_label, rec.outcome.label());
        }
        let dry = rows.iter().find(|r| r.id == "dryrun-1").expect("dry row");
        assert_eq!(dry.status_label, "Dry-run only");
    }
}
