//! Authoritative all-provider Cloud Overview helpers: live Door cooldown pills,
//! separated Wallet vs. Account Credit rail balances, settled/pending/estimated/refunded
//! analytics, bounded 200-receipt retention scope, and real formula-safe CSV export.

use super::super::break_ui::{
    build_cloud_activity_events, build_rail_balances, preview_activity_extras,
    preview_provider_cooldown,
};
use super::super::schema::{CloudProviderKey, CloudProviderSchema};
use super::super::state::{CloudPostureStamp, CloudUiState, OpenGradientTab, OrbioModeTab};
use crate::spheres::shared_integration::{ensure, redacted_error};
use crate::workspace::WorkspaceWindow;
use chrono::Utc;
use cloak_core::cloud_usage::{
    ActivityRangeFilter, CloudFundingKind, CloudUsageStatus, build_cloud_spend_analytics,
    format_cloud_activity_csv,
};
use cloak_core::orbio::OrbioConnectionState;
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::storage::{make_owner_only_dir, reject_symlink_path, write_owner_only_atomically};
use cloak_core::vault::WalletKind;
use cloak_desktop_service::domains::types::{
    CloudActivitySnapshot, CloudBalanceFreshness, CloudRailBalanceItem, CloudRailBalancesSnapshot,
    CloudReceiptSummaryRow, CloudRefundStatus, ProviderCooldownSnapshot, RoutingOutcomeKind,
    SPEND_LEDGER_RETENTION_CAP,
};
use cloak_ui_kit::{
    BrandMark, BreakUiMode, EmptyState, Format, LucideIcon, MeterCard, MetricItem, MetricStrip,
    NoticeTone, PostureBanner, StatusPill, ThemeTokens, TierCooldown, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn provider_has_live_config(key: CloudProviderKey, ui: &CloudUiState) -> bool {
    let vault = &ui.vault_snapshot;
    let wallet = |kind| vault.wallet_addresses.contains_key(&kind);
    let has_key = vault.configured_keys.contains_key(key.active_route_id(ui));
    match key {
        CloudProviderKey::Orbio if ui.orbio_mode == OrbioModeTab::Incognito => {
            vault.orbio_oauth_state == Some(OrbioConnectionState::Connected)
        }
        CloudProviderKey::OpenGradient => match ui.og_mode {
            OpenGradientTab::PrivateOhttp => has_key || vault.opengradient_auth_present,
            OpenGradientTab::VerifiedX402 => wallet(WalletKind::OpenGradient),
        },
        CloudProviderKey::Boundless if ui.boundless_method.requires_wallet_payment() => {
            wallet(WalletKind::Tempo)
        }
        CloudProviderKey::Venice if !ui.venice_pays_with_key => wallet(WalletKind::Venice),
        CloudProviderKey::Surplus => has_key || wallet(WalletKind::Surplus),
        _ => has_key,
    }
}

pub(crate) fn cooldown_for_routes(
    routes: &[DoorRoute],
    cooldowns: &[ProviderCooldownSnapshot],
    configured: bool,
) -> TierCooldown {
    let mut best_severity = 0u8;
    let mut best: Option<TierCooldown> = None;
    for &route in routes {
        let Some(snap) = cooldowns.iter().find(|c| c.route == route) else {
            continue;
        };
        if let Some(kind) = snap.provider_outcome
            && snap.provider_remaining_secs > 0
        {
            let rem_i64 = i64::try_from(snap.provider_remaining_secs).unwrap_or(i64::MAX);
            let rem: SharedString = Format::countdown(rem_i64).into();
            let (sev, next) = match kind {
                RoutingOutcomeKind::FundingRequired => (
                    4,
                    TierCooldown::FundingRequired {
                        remaining: Some(rem),
                    },
                ),
                RoutingOutcomeKind::Unavailable => (
                    3,
                    TierCooldown::Unavailable {
                        remaining: Some(rem),
                    },
                ),
                RoutingOutcomeKind::TemporarilyBusy => (
                    2,
                    TierCooldown::Busy {
                        remaining: rem,
                        detail: None,
                    },
                ),
                _ => continue,
            };
            if sev > best_severity {
                best_severity = sev;
                best = Some(next);
            }
        } else if best_severity < 2
            && let Some(m) = snap.busy_models.iter().max_by_key(|m| m.remaining_secs)
            && m.remaining_secs > 0
        {
            let rem_i64 = i64::try_from(m.remaining_secs).unwrap_or(i64::MAX);
            best_severity = 1;
            best = Some(TierCooldown::Busy {
                remaining: Format::countdown(rem_i64).into(),
                detail: Some(Format::middle_truncate(&m.model_id, 18).into()),
            });
        }
    }
    best.unwrap_or(if configured {
        TierCooldown::Configured
    } else {
        TierCooldown::Idle
    })
}

pub(super) fn resolve_provider_cooldown(
    schema: &CloudProviderSchema,
    ui: &CloudUiState,
    stamp: CloudPostureStamp,
    cooldowns: &[ProviderCooldownSnapshot],
    break_mode: BreakUiMode,
) -> TierCooldown {
    let key = schema.key;
    if !schema.platform_supported || (key == CloudProviderKey::Chutes && ui.chutes_e2ee_enabled) {
        return TierCooldown::Disabled;
    }
    if break_mode != BreakUiMode::Normal {
        return preview_provider_cooldown(key, break_mode).unwrap_or(TierCooldown::Idle);
    }
    if stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly {
        return TierCooldown::Disabled;
    }
    if ui.provider_uses_tor(key, stamp.effective_profile) && !schema.tor_ready {
        return TierCooldown::Degraded("Tor not ready".into());
    }
    cooldown_for_routes(
        &[key.active_door_route(ui)],
        cooldowns,
        provider_has_live_config(key, ui),
    )
}

pub(crate) fn resolve_detail_cooldown(
    schema: &CloudProviderSchema,
    ui: &CloudUiState,
    stamp: CloudPostureStamp,
    cooldowns: &[ProviderCooldownSnapshot],
    break_mode: BreakUiMode,
) -> (TierCooldown, Vec<String>) {
    let blocked = stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly;
    let active_route = schema.key.active_door_route(ui);
    let pill = resolve_provider_cooldown(schema, ui, stamp, cooldowns, break_mode);
    if blocked && break_mode == BreakUiMode::Normal {
        return (pill, Vec::new());
    }
    let busy_models = cooldowns
        .iter()
        .find(|c| c.route == active_route)
        .map(|c| {
            c.busy_models
                .iter()
                .filter(|m| m.remaining_secs > 0)
                .map(|m| {
                    let rem_i64 = i64::try_from(m.remaining_secs).unwrap_or(i64::MAX);
                    format!(
                        "{} ({})",
                        Format::middle_truncate(&m.model_id, 28),
                        Format::countdown(rem_i64)
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    (pill, busy_models)
}

pub(crate) fn preview_rail_balances(mode: BreakUiMode) -> CloudRailBalancesSnapshot {
    let raw = build_rail_balances(mode);
    let (mut wallet_rails, mut account_credit_rails) = (Vec::new(), Vec::new());
    for (ix, r) in raw.into_iter().enumerate() {
        let item = CloudRailBalanceItem {
            rail_id: format!("preview-rail-{ix}"),
            rail_name: r.rail_name,
            asset_label: r.asset_label,
            amount_display: r.amount_display,
            amount_micro_usd: None,
            reserved_display: None,
            note: r.note,
            funding_kind: if r.separate_from_wallet {
                CloudFundingKind::AccountCredit
            } else {
                CloudFundingKind::WalletPayment
            },
            separate_from_wallet: r.separate_from_wallet,
            freshness: CloudBalanceFreshness::Cached,
        };
        if item.separate_from_wallet {
            account_credit_rails.push(item);
        } else {
            wallet_rails.push(item);
        }
    }
    CloudRailBalancesSnapshot {
        wallet_rails,
        account_credit_rails,
        wallet_total_micro_usd: None,
        account_credits_total_micro_usd: None,
        sync_note: None,
    }
}

pub(crate) fn preview_activity_snapshot(
    mode: BreakUiMode,
    range: ActivityRangeFilter,
) -> CloudActivitySnapshot {
    let events = build_cloud_activity_events(mode);
    let analytics = build_cloud_spend_analytics(&events, range, None, Utc::now());
    let rows = events
        .iter()
        .map(|ev| CloudReceiptSummaryRow {
            provider_id: ev.provider.clone(),
            provider_name: ev.provider.clone(),
            authorized_max_micro_usd: ev.compute_value_micro_usd.unwrap_or(0),
            actual_charge_micro_usd: ev.compute_value_micro_usd,
            network_fee_micro_usd: None,
            refund_status: CloudRefundStatus::None,
            refunded_micro_usd: 0,
            pending_refund_micro_usd: 0,
            tx_hash: None,
            is_pending: ev.status == CloudUsageStatus::Unresolved,
            event: ev.clone(),
        })
        .collect();
    let (pending_res, est_wallet, ref_ver, ref_cnt, corrupted, corr_reason) =
        preview_activity_extras(mode);
    let retained_count = events.len();
    CloudActivitySnapshot {
        settled_wallet_micro_usd: analytics.wallet_stablecoins_micro_usd,
        settled_account_credits_micro_usd: analytics.account_credits_micro_usd,
        settled_diem_credits_micro_usd: analytics.diem_credits_micro_usd,
        estimated_wallet_micro_usd: est_wallet,
        estimated_account_credits_micro_usd: 0,
        pending_reserved_micro_usd: pending_res,
        pending_ambiguous_micro_usd: 0,
        pending_count: analytics.unresolved_turns + usize::from(pending_res > 0),
        refunded_verified_micro_usd: ref_ver,
        refunded_pending_micro_usd: 0,
        refunded_count: ref_cnt,
        failed_or_released_count: 0,
        retained_count,
        retention_cap: SPEND_LEDGER_RETENTION_CAP,
        ledger_corrupted: corrupted,
        ledger_corruption_reason: corr_reason,
        analytics,
        events,
        rows,
    }
}

fn freshness_label(f: CloudBalanceFreshness) -> &'static str {
    match f {
        CloudBalanceFreshness::Live => "Live",
        CloudBalanceFreshness::Cached => "Cached",
        CloudBalanceFreshness::Stale => "Stale",
        CloudBalanceFreshness::Unavailable => "Unavailable",
    }
}

fn rail_metric_item(ix: usize, r: &CloudRailBalanceItem) -> MetricItem {
    let mut parts = Vec::new();
    if let Some(res) = r.reserved_display.as_deref().filter(|s| !s.is_empty()) {
        parts.push(format!("Held {res}"));
    }
    parts.push(freshness_label(r.freshness).into());
    if !r.note.is_empty() {
        parts.push(r.note.clone());
    }
    let item = MetricItem::new(
        format!(
            "{} · {}",
            Format::end_truncate(&r.rail_name, 30),
            r.asset_label
        ),
        r.amount_display.clone(),
    )
    .subtitle(Format::end_truncate(&parts.join(" · "), 64));
    if ix == 0 { item.primary() } else { item }
}

pub(crate) fn render_rail_balance_groups(
    snap: &CloudRailBalancesSnapshot,
    break_mode: BreakUiMode,
    cx: &App,
) -> AnyElement {
    let empty = snap.wallet_rails.is_empty() && snap.account_credit_rails.is_empty();
    if empty {
        let title = Format::pick(
            break_mode == BreakUiMode::Normal,
            "No funded cloud rails synced yet",
            "No funded cloud rails",
        );
        let body = snap.sync_note.clone().unwrap_or_else(|| {
            "Create a self-custodial wallet rail or save a provider API key below to track live balances."
                .into()
        });
        return EmptyState::new("cloud-rails-empty", title, body)
            .render(cx)
            .into_any_element();
    }
    let mut col = UiSurface::col().gap_2p5();
    let groups = [
        (
            "Self-Custodial Wallet Rails",
            &snap.wallet_rails,
            snap.wallet_total_micro_usd
                .map(|t| format!("Total {}", Format::usd_micros(t))),
        ),
        (
            "Provider Account Credits",
            &snap.account_credit_rails,
            Some(
                snap.account_credits_total_micro_usd
                    .map(|t| format!("Account credits {}", Format::usd_micros(t)))
                    .unwrap_or_else(|| "Separate from wallet rails".into()),
            ),
        ),
    ];
    for (heading, rails, right) in groups {
        if rails.is_empty() {
            continue;
        }
        col = col
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .min_w_0()
                    .gap_2()
                    .child(UiSurface::heading_xs(heading))
                    .children(right.map(|t| {
                        UiSurface::quiet(t, cx).font_features(ThemeTokens::tabular_nums())
                    })),
            )
            .child(MetricStrip::render(
                rails
                    .iter()
                    .enumerate()
                    .map(|(ix, r)| rail_metric_item(ix, r)),
                cx,
            ));
    }
    if let Some(note) = snap.sync_note.as_deref().filter(|s| !s.is_empty()) {
        col = col.child(UiSurface::quiet(note.to_owned(), cx));
    }
    col.into_any_element()
}

pub(crate) fn render_spend_breakdown_strip(snap: &CloudActivitySnapshot, cx: &App) -> Div {
    let wallet = snap.settled_wallet_micro_usd;
    let account = snap.settled_account_credits_micro_usd;
    let diem = snap.settled_diem_credits_micro_usd;
    let settled_total = wallet.saturating_add(account);
    let settled_sub = match (wallet, account) {
        (0, 0) => "No USD charges",
        (0, _) => "Account credit",
        (_, 0) => "Wallet",
        _ => "After refunds",
    };
    let pending_total = snap
        .pending_reserved_micro_usd
        .saturating_add(snap.pending_ambiguous_micro_usd);
    let pending_sub = Format::plural(snap.pending_count, "request", "requests");
    let estimated_total = snap
        .estimated_wallet_micro_usd
        .saturating_add(snap.estimated_account_credits_micro_usd);
    let refunded_sub = if snap.refunded_pending_micro_usd > 0 {
        format!(
            "{} refund pending",
            Format::usd_micros(snap.refunded_pending_micro_usd)
        )
    } else if snap.refunded_count > 0 {
        format!(
            "{} verified",
            Format::plural(snap.refunded_count, "refund", "refunds")
        )
    } else {
        "No refunds in window".into()
    };
    let mut wrap = UiSurface::col().gap_2();
    if snap.ledger_corrupted {
        let body = snap.ledger_corruption_reason.clone().unwrap_or_else(|| {
            "Paid cloud sends are paused until the unreadable ledger file is recovered.".into()
        });
        wrap = wrap.child(PostureBanner::note(
            NoticeTone::ErrorRed,
            "Spending ledger could not be verified",
            body,
            cx,
        ));
    }
    wrap = wrap.child(MetricStrip::render(
        [
            MetricItem::new("Settled", Format::usd_micros(settled_total))
                .icon(LucideIcon::Wallet)
                .subtitle(settled_sub)
                .primary(),
            MetricItem::new("Pending or held", Format::usd_micros(pending_total))
                .icon(LucideIcon::Lock)
                .subtitle(pending_sub),
            MetricItem::new("Estimated", Format::usd_micros(estimated_total))
                .icon(LucideIcon::Activity)
                .subtitle("Token-rate estimates"),
            MetricItem::new(
                "Refunded",
                Format::usd_micros(snap.refunded_verified_micro_usd),
            )
            .icon(LucideIcon::ArrowLeftRight)
            .subtitle(refunded_sub),
        ],
        cx,
    ));
    let mut split = Vec::new();
    if wallet > 0 && account > 0 {
        split.push(format!("Wallet {}", Format::usd_micros(wallet)));
        split.push(format!("Account {}", Format::usd_micros(account)));
    }
    if diem > 0 {
        split.push(format!(
            "{} DIEM",
            cloak_core::spend_guard::format_diem(diem)
        ));
    }
    if !split.is_empty() {
        wrap = wrap.child(UiSurface::quiet(split.join(" · "), cx));
    }
    wrap
}

pub(crate) fn retention_scope_label(snap: &CloudActivitySnapshot, mode: BreakUiMode) -> String {
    if mode != BreakUiMode::Normal {
        return Format::plural(snap.events.len(), "sample receipt", "sample receipts");
    }
    format!(
        "Showing {} of {} retained receipts (window cap: {})",
        Format::thousands(snap.events.len() as u64),
        Format::thousands(snap.retained_count as u64),
        Format::thousands(snap.retention_cap as u64)
    )
}

pub(super) fn recent_receipts(snap: &CloudActivitySnapshot, cx: &App) -> Option<Div> {
    let now = Utc::now();
    let mut hours = [0u32; 24];
    for ev in &snap.events {
        let age = now - ev.timestamp;
        if (chrono::Duration::zero()..chrono::Duration::hours(24)).contains(&age) {
            hours[23 - age.num_hours() as usize] += 1;
        }
    }
    let total = hours.iter().sum::<u32>();
    if total == 0 {
        return None;
    }
    let label = Format::plural(total as usize, "receipt", "receipts");
    Some(
        UiSurface::bar()
            .flex_shrink_0()
            .justify_between()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        BrandMark::icon(LucideIcon::Activity, 14.)
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(UiSurface::heading_sm(format!(
                        "{label} in the last 24 hours"
                    ))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .max_w_full()
                    .child(
                        div()
                            .w(px(164.))
                            .min_w(px(96.))
                            .child(MeterCard::activity_dots(
                                "cloud-receipts-by-hour",
                                &hours,
                                cx,
                            )),
                    )
                    .child(UiSurface::quiet(
                        format!("{} in the last hour", hours[23]),
                        cx,
                    )),
            ),
    )
}

pub(crate) fn render_cloud_receipt_row(
    ix: usize,
    row: &CloudReceiptSummaryRow,
    compact: bool,
    cx: &App,
) -> AnyElement {
    let ev = &row.event;
    let cost = ev
        .compute_value_micro_usd
        .map(Format::usd_micros)
        .or_else(|| {
            row.actual_charge_micro_usd
                .filter(|_| row.is_pending && ev.funding_kind == CloudFundingKind::WalletPayment)
                .map(|amount| format!("{} upfront", Format::usd_micros(amount)))
        })
        .unwrap_or_else(|| "Cost unknown".into());
    let (status_lbl, status_tone) = if row.is_pending {
        ("Pending", NoticeTone::SecurityOrange)
    } else {
        match ev.status {
            CloudUsageStatus::Settled => ("Settled", NoticeTone::LiveGreen),
            CloudUsageStatus::Estimated => ("Estimated", NoticeTone::InfoBlue),
            CloudUsageStatus::Unresolved => ("Pending", NoticeTone::SecurityOrange),
            CloudUsageStatus::Released => ("Released", NoticeTone::Neutral),
            CloudUsageStatus::Failed => ("Failed", NoticeTone::ErrorRed),
        }
    };
    let funding_lbl = match ev.funding_kind {
        CloudFundingKind::WalletPayment => "Wallet",
        CloudFundingKind::AccountCredit => "Account",
    };
    let refund = match row.refund_status {
        CloudRefundStatus::Verified => {
            let lbl = if row.refunded_micro_usd > 0 {
                format!("Refunded {}", Format::usd_micros(row.refunded_micro_usd))
            } else {
                "Refunded".into()
            };
            Some((lbl, NoticeTone::LiveGreen))
        }
        CloudRefundStatus::Pending => {
            let lbl = if row.pending_refund_micro_usd > 0 {
                format!(
                    "Refund {} pending",
                    Format::usd_micros(row.pending_refund_micro_usd)
                )
            } else {
                "Refund pending".into()
            };
            Some((lbl, NoticeTone::SecurityOrange))
        }
        CloudRefundStatus::None => None,
    };
    let settlement = match &refund {
        Some((label, _)) => format!("{status_lbl} · {label}"),
        None => status_lbl.to_owned(),
    };
    let refund = refund.map(|(label, tone)| StatusPill::label(label, tone, cx));
    let status = StatusPill::label(status_lbl, status_tone, cx);
    let mut sub_parts = vec![
        ev.timestamp.format("%b %-d, %Y · %H:%M UTC").to_string(),
        funding_lbl.to_owned(),
        Format::end_truncate(&ev.app_name, 28),
    ];
    if let Some(tx) = row.tx_hash.as_deref().filter(|s| !s.is_empty()) {
        sub_parts.push(format!("tx {}", Format::middle_truncate(tx, 14)));
    }
    if row.refund_status == CloudRefundStatus::None
        && let Some(note) = ev.note.as_deref().filter(|s| !s.is_empty())
    {
        sub_parts.push(Format::end_truncate(note, 36));
    }
    let rail = match ev.rail_label.split_once(" · ") {
        Some((prefix, asset))
            if prefix.ends_with(" account")
                && ev.funding_kind == CloudFundingKind::AccountCredit =>
        {
            asset
        }
        Some((prefix, detail)) if prefix.eq_ignore_ascii_case(&row.provider_name) => detail,
        _ => ev.rail_label.as_str(),
    };
    let key = CloudProviderKey::ALL
        .iter()
        .copied()
        .find(|k| k.id() == row.provider_id || k.catalog_ids().contains(&row.provider_id.as_str()));
    let name = key.map_or(row.provider_name.as_str(), |k| k.short_label());
    let title = format!("{name} · {rail} · {}", ev.model);
    let meta = sub_parts.join(" · ");
    let label = format!("{title} · {meta} · {settlement} · {cost}");
    let identity = h_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .when_some(key, |r, k| {
            r.child(super::super::cloud_provider_mark(k, 17., cx))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_medium()
                .child(title),
        );
    let amount = UiSurface::heading_sm(cost)
        .font_features(ThemeTokens::tabular_nums())
        .flex_shrink_0();
    let details = UiSurface::quiet_trunc(meta.clone(), cx).flex_1();
    let top = h_flex().w_full().gap_2().items_center().child(identity);
    let bottom = h_flex().w_full().gap_2().items_center();
    let receipt = v_flex()
        .id(("cloud-act-row", ix))
        .w_full()
        .min_w_0()
        .role(Role::ListItem)
        .aria_label(label)
        .tooltip(UiSurface::hint(format!("{}\n{meta}", ev.model)))
        .px_3()
        .gap_1()
        .justify_center()
        .border_b_1()
        .border_color(ThemeTokens::of(cx).divider);
    if compact {
        receipt
            .h(rems(5.75))
            .child(top)
            .child(h_flex().w_full().gap_2().child(details).children(refund))
            .child(bottom.justify_between().child(status).child(amount))
    } else {
        receipt.h(rems(4.)).child(top.child(amount)).child(
            bottom
                .child(details)
                .children(refund)
                .when(row.refund_status != CloudRefundStatus::Pending, |r| {
                    r.child(status)
                }),
        )
    }
    .into_any_element()
}

impl WorkspaceWindow {
    pub(crate) fn door_cooldowns_for_posture(
        &self,
        stamp: CloudPostureStamp,
        cx: &App,
    ) -> Vec<ProviderCooldownSnapshot> {
        if self.session.read(cx).locked
            || stamp.offline
            || stamp.effective_profile == SecurityProfile::LocalOnly
        {
            return Vec::new();
        }
        self.service.door_provider_cooldowns()
    }

    pub(super) fn cloud_activity_snapshot_for_mode(
        &self,
        range: ActivityRangeFilter,
        mode: BreakUiMode,
    ) -> CloudActivitySnapshot {
        if mode != BreakUiMode::Normal {
            return preview_activity_snapshot(mode, range);
        }
        self.service.cloud_activity_snapshot(range, None)
    }

    pub(super) fn cloud_rail_balances_for_mode(
        &self,
        stamp: CloudPostureStamp,
        mode: BreakUiMode,
        cx: &App,
    ) -> CloudRailBalancesSnapshot {
        if mode != BreakUiMode::Normal {
            return preview_rail_balances(mode);
        }
        let hidden_note = if self.session.read(cx).locked {
            Some("Unlock Cloak to inspect live cloud rail balances.")
        } else if stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly {
            Some("Cloud rail balances are hidden while Local only or Offline Session is active.")
        } else {
            None
        };
        if let Some(note) = hidden_note {
            return CloudRailBalancesSnapshot {
                wallet_rails: Vec::new(),
                account_credit_rails: Vec::new(),
                wallet_total_micro_usd: None,
                account_credits_total_micro_usd: None,
                sync_note: Some(note.into()),
            };
        }
        self.service.cloud_rail_balances()
    }

    pub(super) fn trigger_cloud_csv_export(
        &self,
        range: ActivityRangeFilter,
        cx: &mut Context<Self>,
    ) {
        let break_mode = self.break_ui_mode(cx);
        if break_mode != BreakUiMode::Normal {
            return;
        }
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        if self.overview_ui_mut(cx).csv_export_op.busy {
            return;
        }
        let snap = self.cloud_activity_snapshot_for_mode(range, break_mode);
        if snap.events.is_empty() {
            return self.update_cloud_ui(cx, |st| {
                st.set_notice("No cloud activity receipts to export in this range.", live);
            });
        }
        let (generation, policy_epoch) = (live.service_generation, live.policy_epoch);
        let row_count = snap.events.len();
        let csv_bytes = format_cloud_activity_csv(&snap.events).into_bytes();
        let dir = self.service.data_dir().join("exports");
        if reject_symlink_path(&dir)
            .and_then(|()| make_owner_only_dir(&dir))
            .is_err()
        {
            return self.update_cloud_ui(cx, |st| {
                st.set_notice(
                    "Could not prepare the exports folder. Check folder permissions.",
                    live,
                );
            });
        }
        let suggested = format!("cloak-cloud-activity-{}.csv", Utc::now().format("%Y%m%d"));
        let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
        let op_gen = self.overview_ui_mut(cx).csv_export_op.begin();
        cx.notify();
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let selected = rx.await.ok().and_then(Result::ok).flatten();
            let Some(path) = selected else {
                let _ = weak.update(cx, |this, cx| {
                    if this.overview_ui_mut(cx).csv_export_op.finish_if(op_gen) {
                        cx.notify();
                    }
                });
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    ensure!(
                        svc.snapshot().is_ok_and(|s| !s.locked
                            && s.service_generation == generation
                            && s.policy_epoch == policy_epoch),
                        "Export cancelled because the session changed."
                    );
                    reject_symlink_path(&path).map_err(redacted_error)?;
                    write_owner_only_atomically(&path, &csv_bytes).map_err(redacted_error)?;
                    Ok::<_, String>(path)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let live_now = this.live_cloud_stamp(cx);
                let in_break = this.is_any_break_ui_active(cx);
                let st = this.overview_ui_mut(cx);
                if !st.csv_export_op.finish_if(op_gen) {
                    return;
                }
                if !in_break
                    && let Some(stamp) = live_now.filter(|s| {
                        s.service_generation == generation && s.policy_epoch == policy_epoch
                    })
                {
                    let msg = match res {
                        Ok(p) => format!(
                            "Exported {} to {} (15-column formula-safe CSV · zero prompts/keys).",
                            Format::plural(row_count, "receipt", "receipts"),
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("cloud-activity.csv")
                        ),
                        Err(e) => format!("CSV export failed: {e}"),
                    };
                    st.set_notice(msg, stamp);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn copy_cloud_csv_to_clipboard(
        &self,
        range: ActivityRangeFilter,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        let snap = self.cloud_activity_snapshot_for_mode(range, BreakUiMode::Normal);
        if snap.events.is_empty() {
            return self.update_cloud_ui(cx, |st| {
                st.set_notice("No cloud activity receipts to copy in this range.", live);
            });
        }
        let csv = format_cloud_activity_csv(&snap.events);
        cx.write_to_clipboard(ClipboardItem::new_string(csv));
        let msg = format!(
            "Copied {} as 15-column formula-safe CSV (zero prompts or API keys).",
            Format::plural(snap.events.len(), "receipt", "receipts")
        );
        self.update_cloud_ui(cx, |st| st.set_notice(msg, live));
    }
}
