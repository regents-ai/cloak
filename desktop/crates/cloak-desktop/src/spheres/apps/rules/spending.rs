//! Per-App Spend Caps (`Apps -> Apps & Rules -> Spending`): independent daily, monthly, and
//! per-request limits with spend + pending-hold progress bars, UTC reset windows, and
//! inherit-global toggles via Door's revision-aware `set_connected_app_spend_limits`.

use super::super::state::{AppsPostureStamp, AppsUiState, CodingToolUiRow, Slot};
use crate::workspace::WorkspaceWindow;
use cloak_core::spend_guard::{AppSpendSummary, SpendPolicy, format_micro_usd};
use cloak_desktop_service::domains::boundless_sessions::{
    CloudAgentRoutingSnapshot, cloud_route_short_label,
};
use cloak_desktop_service::domains::types::ConnectedAppSpendLimits;
use cloak_desktop_service::parse_usd_micros_checked;
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, FormPageBuilder, Format, InputCap, MeterCard, NoticeTone,
    PostureBanner, Row, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::component::{Disableable as _, h_flex, input::Input, switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

struct SpendAppItem {
    app_id: Uuid,
    rev: Uuid,
    tool_id: Option<&'static str>,
    name: String,
    daily_limit: Option<u64>,
    monthly_limit: Option<u64>,
    per_request_limit: Option<u64>,
}

fn pct_of(part: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        part.saturating_mul(100).div_ceil(total).min(100)
    }
}

fn bar_tone(used_pct: u64) -> NoticeTone {
    if used_pct >= 95 {
        NoticeTone::ErrorRed
    } else if used_pct >= 75 {
        NoticeTone::SecurityOrange
    } else {
        NoticeTone::LiveGreen
    }
}

fn micro_to_input(micro: Option<u64>) -> String {
    micro
        .map(|m| format_micro_usd(m).trim_start_matches('$').to_owned())
        .unwrap_or_default()
}

fn parse_optional_usd(raw: &str, label: &str) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = parse_usd_micros_checked(trimmed).map_err(|e| format!("{label}: {e}"))?;
    if val == 0 {
        return Err(format!(
            "{label} must be greater than $0.00 (leave blank to inherit global)."
        ));
    }
    Ok(Some(val))
}

fn spend_meter_line(
    label: &'static str,
    spent: u64,
    held: u64,
    cap: Option<u64>,
    is_custom: bool,
    cx: &App,
) -> Div {
    let scope = Format::pick(is_custom, "custom", "global");
    let hold_str = if held > 0 {
        format!(" (+ {} held)", format_micro_usd(held))
    } else {
        String::new()
    };
    let (pct_spent, pct_held, cap_label, tone) = match cap {
        Some(limit) if limit > 0 => {
            let sp = pct_of(spent, limit);
            let hp = pct_of(held, limit);
            (
                sp,
                hp,
                format!("{} ({scope})", format_micro_usd(limit)),
                bar_tone(sp.saturating_add(hp)),
            )
        }
        _ => (0, 0, "No limit".into(), NoticeTone::Neutral),
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(UiSurface::quiet(label, cx))
                .child(
                    UiSurface::quiet(
                        format!("{}{hold_str} / {cap_label}", format_micro_usd(spent)),
                        cx,
                    )
                    .font_features(ThemeTokens::tabular_nums()),
                ),
        )
        .child(MeterCard::spend_bar(pct_spent, pct_held, tone, cx))
}

pub(super) fn quick_connect_policy_banner(
    cloud: &CloudAgentRoutingSnapshot,
    cx: &App,
) -> Option<AnyElement> {
    if cloud.skipped_local_only_apps.is_empty()
        && cloud.skipped_paused_apps.is_empty()
        && cloud.incompatible_apps.is_empty()
    {
        return None;
    }
    let mut parts = Vec::new();
    if !cloud.skipped_local_only_apps.is_empty() {
        parts.push(format!(
            "Local Only preserved: {}",
            cloud.skipped_local_only_apps.join(", ")
        ));
    }
    if !cloud.skipped_paused_apps.is_empty() {
        parts.push(format!(
            "Paused preserved: {}",
            cloud.skipped_paused_apps.join(", ")
        ));
    }
    if !cloud.incompatible_apps.is_empty() {
        let items: Vec<String> = cloud
            .incompatible_apps
            .iter()
            .map(|a| {
                let alts: Vec<&str> = a
                    .suggested_alternatives
                    .iter()
                    .map(|r| cloud_route_short_label(*r))
                    .collect();
                if alts.is_empty() {
                    format!("{} ({})", a.app_name, a.reason)
                } else {
                    format!("{} (try {})", a.app_name, alts.join(" or "))
                }
            })
            .collect();
        parts.push(format!("Needs compatible route: {}", items.join(" · ")));
    }
    Some(
        PostureBanner::new(
            NoticeTone::InfoBlue,
            "Explicit app posture & route compatibility preserved",
        )
        .body(parts.join(" · "))
        .padded(cx),
    )
}

impl WorkspaceWindow {
    fn save_app_spend_limits(
        &self,
        tool_id: Option<&'static str>,
        name: String,
        (app_id, rev): (Uuid, Uuid),
        limits: ConnectedAppSpendLimits,
        inherited: bool,
        cx: &mut Context<Self>,
    ) {
        self.run_wire_op(
            "updating per-app spend limits",
            tool_id,
            true,
            move |svc, gen_id, _, _| {
                svc.set_connected_app_spend_limits(gen_id, app_id, rev, limits)?;
                Ok(if inherited {
                    format!("{name} now inherits global spend limits.")
                } else {
                    format!("Saved per-app spend caps for {name}.")
                })
            },
            cx,
        );
    }

    pub(super) fn add_per_app_spending(
        &self,
        mut b: FormPageBuilder,
        ui: &AppsUiState,
        tools: &[CodingToolUiRow],
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let mode = self.break_ui_mode(cx);
        let policy: SpendPolicy = self.service.door_gateway_spend_policy();
        let snap = self.service.door_spend_snapshot();
        let global_monthly = policy
            .monthly_limit_micro_usd
            .map(format_micro_usd)
            .unwrap_or_else(|| "None".into());
        let sec_sub = if policy.enabled {
            format!(
                "Global defaults: {}/day · {global_monthly}/mo · {}/req · Resets 00:00 UTC daily & 1st UTC monthly.",
                format_micro_usd(policy.daily_limit_micro_usd),
                format_micro_usd(policy.per_call_limit_micro_usd)
            )
        } else {
            "Global Spend Guardrails are off; per-app caps below still enforce independent app limits."
                .into()
        };
        b = b.section_sub(
            "apps-per-app-spending-group",
            "Per-App Spend Caps & Pending Holds",
            sec_sub,
            cx,
        );
        if let Some(corr) = &snap.corruption {
            b = b.row(
                PostureBanner::new(
                    NoticeTone::ErrorRed,
                    "Spending ledger verification required",
                )
                .body(corr.reason.clone())
                .padded(cx),
            );
        }
        let mut registered: Vec<SpendAppItem> = if mode == BreakUiMode::Empty {
            Vec::new()
        } else {
            tools
                .iter()
                .filter_map(|t| {
                    let (app_id, rev) = t.registration.filter(|_| !t.removed)?;
                    Some(SpendAppItem {
                        app_id,
                        rev,
                        tool_id: Some(t.id),
                        name: t.name.to_owned(),
                        daily_limit: t.daily_limit_micro_usd,
                        monthly_limit: t.monthly_limit_micro_usd,
                        per_request_limit: t.per_request_limit_micro_usd,
                    })
                })
                .collect()
        };
        if mode == BreakUiMode::Normal && !stamp.locked {
            let (live_apps, _) = self.service.connected_app_rules();
            for app in live_apps {
                let Some(pol) = app.effective else {
                    continue;
                };
                if registered.iter().any(|r| r.app_id == app.saved.id) {
                    continue;
                }
                registered.push(SpendAppItem {
                    app_id: app.saved.id,
                    rev: app.revision,
                    tool_id: None,
                    name: app.saved.name,
                    daily_limit: pol.daily_limit_micro_usd,
                    monthly_limit: pol.monthly_limit_micro_usd,
                    per_request_limit: pol.per_request_limit_micro_usd,
                });
            }
        }
        if registered.is_empty() {
            return b.row(Row::kv_sub(
                "No connected apps registered yet",
                "Wire an app above to configure independent daily, monthly, and per-request spend caps.",
                "Per-app limits never modify routing, Local Only, or pause state.",
                cx,
            ));
        }
        let w_busy = ui.slot(Slot::Wire).busy;
        for item in registered {
            let (app_id, rev, tool_id) = (item.app_id, item.rev, item.tool_id);
            let name = item.name;
            let summary: AppSpendSummary = snap.spend_summary_for(app_id);
            let is_custom = item.daily_limit.is_some()
                || item.monthly_limit.is_some()
                || item.per_request_limit.is_some();
            let eff_daily = item
                .daily_limit
                .or(policy.enabled.then_some(policy.daily_limit_micro_usd));
            let eff_monthly = item.monthly_limit.or(policy
                .enabled
                .then_some(policy.monthly_limit_micro_usd)
                .flatten());
            let eff_per_req = item
                .per_request_limit
                .or(policy.enabled.then_some(policy.per_call_limit_micro_usd));
            let expanded = ui.expanded_spend_app == Some(app_id);
            let pending_hold = summary
                .reserved_micro_usd
                .max(summary.reserved_this_month_micro_usd);
            let per_req_lbl = eff_per_req
                .map(|m| format!("Per-request cap {}", format_micro_usd(m)))
                .unwrap_or_else(|| "Per-request cap: None".into());
            let ctrl = UiSurface::row_wrap()
                .gap_1p5()
                .child(StatusPill::label(
                    Format::pick(is_custom, "Custom caps", "Inherits global"),
                    if is_custom {
                        NoticeTone::InfoBlue
                    } else {
                        NoticeTone::Neutral
                    },
                    cx,
                ))
                .when(pending_hold > 0, |r| {
                    r.child(StatusPill::label(
                        format!("{} held", format_micro_usd(pending_hold)),
                        NoticeTone::SecurityOrange,
                        cx,
                    ))
                })
                .child(Btn::v_ghost(
                    format!("app-spend-edit-toggle-{app_id}"),
                    Format::pick(expanded, "Hide", "Edit Caps"),
                    move |t, cx| {
                        t.update_apps_ui(cx, |st| {
                            st.expanded_spend_app =
                                (st.expanded_spend_app != Some(app_id)).then_some(app_id);
                        });
                    },
                    cx,
                ));
            let meters = v_flex()
                .px_3()
                .pb_2p5()
                .gap_2()
                .child(spend_meter_line(
                    "Daily budget",
                    summary.spent_today_micro_usd,
                    summary.reserved_micro_usd,
                    eff_daily,
                    item.daily_limit.is_some(),
                    cx,
                ))
                .child(spend_meter_line(
                    "Monthly budget",
                    summary.spent_this_month_micro_usd,
                    summary.reserved_this_month_micro_usd,
                    eff_monthly,
                    item.monthly_limit.is_some(),
                    cx,
                ));
            b = b.row(
                v_flex()
                    .id(format!("app-spend-row-{app_id}"))
                    .child(Row::sub(name.clone(), per_req_lbl, ctrl, cx))
                    .child(meters),
            );
            if expanded {
                let d_init = micro_to_input(item.daily_limit);
                let m_init = micro_to_input(item.monthly_limit);
                let p_init = micro_to_input(item.per_request_limit);
                let d_in = window.use_keyed_state(
                    format!("app-cap-d-{app_id}-{rev}-{}", stamp.service_generation),
                    cx,
                    |w, cx| {
                        let mut s = InputCap::capped_input(w, cx, "Daily USD (blank = global)", 24);
                        if !d_init.is_empty() {
                            s.set_value(d_init.clone(), w, cx);
                        }
                        s
                    },
                );
                let m_in = window.use_keyed_state(
                    format!("app-cap-m-{app_id}-{rev}-{}", stamp.service_generation),
                    cx,
                    |w, cx| {
                        let mut s =
                            InputCap::capped_input(w, cx, "Monthly USD (blank = global)", 24);
                        if !m_init.is_empty() {
                            s.set_value(m_init.clone(), w, cx);
                        }
                        s
                    },
                );
                let p_in = window.use_keyed_state(
                    format!("app-cap-p-{app_id}-{rev}-{}", stamp.service_generation),
                    cx,
                    |w, cx| {
                        let mut s =
                            InputCap::capped_input(w, cx, "Per-request USD (blank = global)", 24);
                        if !p_init.is_empty() {
                            s.set_value(p_init.clone(), w, cx);
                        }
                        s
                    },
                );
                let (d_read, m_read, p_read) = (d_in.clone(), m_in.clone(), p_in.clone());
                let save_name = name.clone();
                let save_btn = Btn::v_primary(
                    format!("app-spend-save-{app_id}"),
                    "Save Caps",
                    !can_mut || w_busy,
                    move |t, cx| {
                        let parsed = (|| {
                            Ok::<_, String>(ConnectedAppSpendLimits {
                                daily_limit_micro_usd: parse_optional_usd(
                                    &d_read.read(cx).value(),
                                    "Daily cap",
                                )?,
                                monthly_limit_micro_usd: parse_optional_usd(
                                    &m_read.read(cx).value(),
                                    "Monthly cap",
                                )?,
                                per_request_limit_micro_usd: parse_optional_usd(
                                    &p_read.read(cx).value(),
                                    "Per-request cap",
                                )?,
                            })
                        })();
                        match parsed {
                            Ok(limits) => {
                                let inh = limits.daily_limit_micro_usd.is_none()
                                    && limits.monthly_limit_micro_usd.is_none()
                                    && limits.per_request_limit_micro_usd.is_none();
                                t.save_app_spend_limits(
                                    tool_id,
                                    save_name.clone(),
                                    (app_id, rev),
                                    limits,
                                    inh,
                                    cx,
                                );
                            }
                            Err(err) => t.apps_note(NoticeTone::SecurityOrange, err, cx),
                        }
                    },
                    cx,
                );
                let inherit_name = name.clone();
                let seed_daily = policy.daily_limit_micro_usd;
                let seed_monthly = policy.monthly_limit_micro_usd;
                let seed_per_call = policy.per_call_limit_micro_usd;
                let inherit_sw = Switch::new(format!("app-spend-inherit-sw-{app_id}"))
                    .accessibility_label(format!("Inherit global spend limits for {name}"))
                    .checked(!is_custom)
                    .disabled(!can_mut || w_busy)
                    .on_click(cx.listener(move |t, inherit: &bool, _, cx| {
                        let limits = if *inherit {
                            ConnectedAppSpendLimits {
                                daily_limit_micro_usd: None,
                                monthly_limit_micro_usd: None,
                                per_request_limit_micro_usd: None,
                            }
                        } else {
                            ConnectedAppSpendLimits {
                                daily_limit_micro_usd: Some(seed_daily.max(1_000)),
                                monthly_limit_micro_usd: seed_monthly.filter(|&v| v > 0),
                                per_request_limit_micro_usd: Some(seed_per_call.max(1_000)),
                            }
                        };
                        t.save_app_spend_limits(
                            tool_id,
                            inherit_name.clone(),
                            (app_id, rev),
                            limits,
                            *inherit,
                            cx,
                        );
                    }));
                b = b.row(
                    v_flex()
                        .id(format!("app-spend-editor-{app_id}"))
                        .px_3()
                        .pb_3()
                        .gap_2()
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(UiSurface::quiet(
                                    concat!(
                                        "Inherit global defaults (turn off or enter custom USD ",
                                        "caps below; never alters route, Local Only, or pause state)."
                                    ),
                                    cx,
                                ))
                                .child(inherit_sw),
                        )
                        .child(
                            UiSurface::bar()
                                .child(Input::new(&d_in).flex_1().min_w(px(120.)))
                                .child(Input::new(&m_in).flex_1().min_w(px(120.)))
                                .child(Input::new(&p_in).flex_1().min_w(px(120.))),
                        )
                        .child(
                            ActionBar::new(format!("app-spend-actions-{app_id}"))
                                .primary(save_btn)
                                .render(cx),
                        ),
                );
            }
        }
        b
    }
}
