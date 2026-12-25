//! Per-App Spend Caps (`Apps -> Apps & Rules -> Spending`): independent daily, monthly, and
//! per-request limits with spend + pending-hold progress bars, UTC reset windows, and
//! inherit-global toggles via Door's revision-aware `set_connected_app_spend_limits`.

use super::super::break_ui::preview_spend_caps;
use super::super::state::{AppsPostureStamp, AppsUiState, Slot};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::DoorRoute;
use cloak_core::spend_guard::{AppSpendSummary, SpendPolicy, format_micro_usd};
use cloak_desktop_service::domains::boundless_sessions::{
    CloudAgentRoutingSnapshot, cloud_route_short_label,
};
use cloak_desktop_service::domains::door_gateway::connected_apps::AppRuleEdit;
use cloak_desktop_service::domains::types::ConnectedAppSpendLimits;
use cloak_desktop_service::parse_usd_micros_checked;
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, FormPageBuilder, Format, InputCap, MeterCard, NoticeTone,
    PostureBanner, Row, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::component::{
    Disableable as _, h_flex,
    input::{InputEvent, InputState},
    switch::Switch,
    v_flex,
};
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
    local_only: bool,
    routed_local: bool,
    paused: bool,
    unsaved: bool,
    pending_removal: bool,
    summary_override: Option<AppSpendSummary>,
}

struct SpendDraft {
    inherit_global: bool,
    daily: Entity<InputState>,
    monthly: Entity<InputState>,
    per_request: Entity<InputState>,
    _subs: [Subscription; 3],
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

fn make_cap_input(
    ph: &'static str,
    init: String,
    w: &mut Window,
    cx: &mut Context<SpendDraft>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut s = InputCap::capped_input(w, cx, ph, 24);
        if !init.is_empty() {
            s.set_value(init, w, cx);
        }
        s
    })
}

fn spend_meter_line(
    label: &'static str,
    spent: u64,
    held: u64,
    cap: Option<u64>,
    corrupted: bool,
    cx: &App,
) -> Div {
    let hold_str = if held > 0 {
        format!(" (+ {} held)", format_micro_usd(held))
    } else {
        String::new()
    };
    let (pct_spent, pct_held, cap_label, tone) = match cap {
        Some(_) if corrupted => (
            100,
            0,
            "Blocked (ledger error)".into(),
            NoticeTone::ErrorRed,
        ),
        Some(0) => (100, 0, "$0.00".into(), NoticeTone::ErrorRed),
        Some(limit) => {
            let sp = pct_of(spent, limit);
            let hp = pct_of(held, limit).min(100u64.saturating_sub(sp));
            (
                sp,
                hp,
                format_micro_usd(limit),
                bar_tone(sp.saturating_add(hp)),
            )
        }
        None => (0, 0, "No app cap".into(), NoticeTone::Neutral),
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .flex_wrap()
                .min_w_0()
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
    if !cloud.enabled
        || (cloud.skipped_local_only_apps.is_empty()
            && cloud.skipped_paused_apps.is_empty()
            && cloud.incompatible_apps.is_empty())
    {
        return None;
    }
    let mut parts = Vec::new();
    if !cloud.skipped_local_only_apps.is_empty() {
        parts.push(format!(
            "Local only · {}",
            cloud.skipped_local_only_apps.join(", ")
        ));
    }
    if !cloud.skipped_paused_apps.is_empty() {
        parts.push(format!("Paused · {}", cloud.skipped_paused_apps.join(", ")));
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
        parts.push(format!("Incompatible · {}", items.join(" · ")));
    }
    Some(
        PostureBanner::new(NoticeTone::InfoBlue, "Excluded from cloud routing")
            .body(parts.join(" · "))
            .padded(cx),
    )
}

impl WorkspaceWindow {
    pub(crate) fn clear_stale_spend_cap_error(&self, cx: &mut Context<Self>) {
        let (err_entry, exp_id, key_id) = match self.apps_ui(cx) {
            Some(st) => {
                let key = st.one_time_lease.as_ref().and_then(|k| match k.target {
                    super::KeyTarget::Local { app, .. } => Some(app),
                    _ => None,
                });
                (st.spend_cap_error.clone(), st.expanded_spend_app, key)
            }
            None => return,
        };
        if err_entry.is_none() && exp_id.is_none() && key_id.is_none() {
            return;
        }
        let live_gen = self.session.read(cx).service_generation;
        let (apps, apps_err) = self.service.connected_app_snapshot();
        if key_id.is_some_and(|id| {
            apps_err.is_some()
                || !apps
                    .iter()
                    .any(|a| a.saved.id == id && a.effective.is_some())
        }) {
            self.dismiss_one_time_lease(cx);
        }
        let clear_err = err_entry.is_some_and(|(app_id, rev, err_gen, _)| {
            err_gen != live_gen
                || apps_err.is_some()
                || !apps
                    .iter()
                    .any(|a| a.saved.id == app_id && a.revision == rev && a.effective.is_some())
        });
        let clear_exp = exp_id.is_some_and(|app_id| {
            !apps
                .iter()
                .any(|a| a.saved.id == app_id && a.effective.is_some())
        });
        if clear_err || clear_exp {
            self.update_apps_ui(cx, |st| {
                if clear_err {
                    st.spend_cap_error = None;
                }
                if clear_exp {
                    st.expanded_spend_app = None;
                }
            });
        }
    }

    fn save_app_spend_limits(
        &self,
        tool_id: Option<&'static str>,
        name: String,
        (app_id, rev): (Uuid, Uuid),
        limits: ConnectedAppSpendLimits,
        inherited: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_apps_ui(cx, |st| st.spend_cap_error = None);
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

    fn retry_app_rule_save(
        &self,
        tool_id: Option<&'static str>,
        name: String,
        (app_id, rev): (Uuid, Uuid),
        pending_removal: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_apps_ui(cx, |st| st.spend_cap_error = None);
        self.run_wire_op(
            "retrying app rule save",
            tool_id,
            true,
            move |svc, gen_id, _, _| {
                svc.edit_connected_app(gen_id, app_id, rev, AppRuleEdit::Retry)?;
                Ok(if pending_removal {
                    format!("Saved removal of {name}.")
                } else {
                    format!("Saved pending rules for {name}.")
                })
            },
            cx,
        );
    }

    pub(super) fn add_per_app_spending(
        &self,
        mut b: FormPageBuilder,
        ui: &AppsUiState,
        registrations: (Vec<super::FileAppState>, Option<String>),
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let mode = self.break_ui_mode(cx);
        if mode == BreakUiMode::Normal && stamp.locked {
            return b
                .section_sub(
                    "apps-per-app-spending-group",
                    "Per-App Spend Caps & Pending Holds",
                    "Unlock Cloak to inspect or edit per-app spend caps.",
                    cx,
                )
                .row(Row::kv_sub(
                    "Spend caps hidden while locked",
                    "Unlock Cloak to view live per-app budgets and pending holds.",
                    "Locked",
                    cx,
                ));
        }
        let policy: SpendPolicy = self.service.door_gateway_spend_policy();
        let snap = if mode == BreakUiMode::Normal {
            self.service.door_spend_snapshot()
        } else {
            Default::default()
        };
        let (preview_items, preview_corruption) = if mode != BreakUiMode::Normal {
            preview_spend_caps(mode)
        } else {
            (Vec::new(), None)
        };
        let sec_sub = if policy.enabled {
            format!(
                "Shared across apps · {} per request · Resets at 00:00 UTC",
                format_micro_usd(policy.per_call_limit_micro_usd)
            )
        } else {
            "Shared limits off · Individual app caps still apply".into()
        };
        b = b.section_sub(
            "apps-per-app-spending-group",
            "Per-App Spend Caps & Pending Holds",
            sec_sub,
            cx,
        );
        let corruption_reason = if mode == BreakUiMode::Normal {
            snap.corruption.as_ref().map(|c| c.reason.clone())
        } else {
            preview_corruption
        };
        let corrupted = corruption_reason.is_some();
        if let Some(reason) = corruption_reason {
            b = b.row(
                PostureBanner::new(
                    NoticeTone::ErrorRed,
                    "Spending ledger verification required",
                )
                .body(reason)
                .padded(cx),
            );
        }
        if policy.enabled && mode == BreakUiMode::Normal {
            let shared = v_flex()
                .px_3()
                .py_2()
                .gap_2()
                .child(spend_meter_line(
                    "Shared daily budget",
                    snap.spent_today_micro_usd,
                    snap.reserved_micro_usd,
                    Some(policy.daily_limit_micro_usd),
                    corrupted,
                    cx,
                ))
                .when_some(policy.monthly_limit_micro_usd, |row, cap| {
                    row.child(spend_meter_line(
                        "Shared monthly budget",
                        snap.spent_this_month_micro_usd,
                        snap.reserved_this_month_micro_usd,
                        Some(cap),
                        corrupted,
                        cx,
                    ))
                });
            b = b.row(shared);
        }
        let door_paused =
            mode == BreakUiMode::Normal && self.service.door_gateway_snapshot().paused;
        let readonly_host =
            mode == BreakUiMode::Normal && self.service.has_external_readonly_host();
        let (registered, live_err): (Vec<SpendAppItem>, Option<String>) =
            if mode != BreakUiMode::Normal {
                let items = preview_items
                    .into_iter()
                    .map(|p| SpendAppItem {
                        app_id: p.app_id,
                        rev: p.rev,
                        tool_id: None,
                        name: p.name,
                        daily_limit: p.daily_limit,
                        monthly_limit: p.monthly_limit,
                        per_request_limit: p.per_request_limit,
                        local_only: false,
                        routed_local: false,
                        paused: false,
                        unsaved: false,
                        pending_removal: false,
                        summary_override: Some(p.summary),
                    })
                    .collect();
                (items, None)
            } else {
                let (live_apps, live_err) = registrations;
                let items = live_apps
                    .into_iter()
                    .map(|app| {
                        let pending_removal = app.effective.is_none();
                        let unsaved = app.effective.as_ref() != Some(&app.saved.policy);
                        let pol = app.effective.as_ref().unwrap_or(&app.saved.policy);
                        let tool_id = ui
                            .scan_snap
                            .tools
                            .iter()
                            .find(|t| {
                                t.registration.is_some_and(|(id, _)| id == app.saved.id)
                                    || t.name == app.saved.name
                            })
                            .map(|t| t.id);
                        SpendAppItem {
                            app_id: app.saved.id,
                            rev: app.revision,
                            tool_id,
                            name: app.saved.name,
                            daily_limit: pol.daily_limit_micro_usd,
                            monthly_limit: pol.monthly_limit_micro_usd,
                            per_request_limit: pol.per_request_limit_micro_usd,
                            local_only: pol.local_only,
                            routed_local: !pol.local_only && pol.route == Some(DoorRoute::Local),
                            paused: pol.is_paused,
                            unsaved,
                            pending_removal,
                            summary_override: None,
                        }
                    })
                    .collect();
                (items, live_err)
            };
        let can_edit_store = can_mut && !readonly_host && live_err.is_none();
        if let Some(ref err) = live_err {
            let body = if registered.is_empty() {
                err.clone()
            } else {
                format!("{err} · Showing last loaded rules read-only until resolved.")
            };
            b = b.row(
                PostureBanner::new(NoticeTone::ErrorRed, "Connected Apps store unreadable")
                    .body(body)
                    .padded(cx),
            );
        } else if readonly_host {
            b = b.row(PostureBanner::note(
                NoticeTone::InfoBlue,
                "Read-only session",
                "Per-app spend caps are view-only while inspecting an external host directory.",
                cx,
            ));
        }
        if registered.is_empty() {
            if live_err.is_some() {
                return b;
            }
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
            let summary: AppSpendSummary = item
                .summary_override
                .unwrap_or_else(|| snap.spend_summary_for(app_id));
            let is_custom = item.daily_limit.is_some()
                || item.monthly_limit.is_some()
                || item.per_request_limit.is_some();
            let per_request = match (item.per_request_limit, policy.enabled) {
                (Some(cap), true) => Some(cap.min(policy.per_call_limit_micro_usd)),
                (None, true) => Some(policy.per_call_limit_micro_usd),
                (custom, false) => custom,
            };
            let expanded = !item.pending_removal && ui.expanded_spend_app == Some(app_id);
            let pending_hold = summary
                .reserved_micro_usd
                .max(summary.reserved_this_month_micro_usd);
            let row_sub = if item.pending_removal {
                "Access revoked in memory; removal not saved to disk yet.".to_owned()
            } else {
                let mut parts = vec![if item.local_only {
                    "Local only · $0 (cloud spend caps inactive)".to_owned()
                } else if let Some(lim) = per_request {
                    format!("{} per request", format_micro_usd(lim))
                } else {
                    "No per-request cap".to_owned()
                }];
                if item.routed_local {
                    parts.push("Routed local ($0)".into());
                }
                if item.paused {
                    parts.push("Paused · requests blocked".into());
                } else if door_paused {
                    parts.push("All apps paused".into());
                }
                if item.unsaved {
                    parts.push("Unsaved · restart may restore prior limits".into());
                }
                parts.join(" · ")
            };
            let retry_name = name.clone();
            let retry_removal = item.pending_removal;
            let ctrl = if item.pending_removal {
                UiSurface::row_wrap()
                    .gap_1p5()
                    .child(StatusPill::label(
                        "Pending removal",
                        NoticeTone::SecurityOrange,
                        cx,
                    ))
                    .child(
                        Btn::v_primary(
                            format!("app-spend-retry-{app_id}"),
                            "Retry Save",
                            !can_edit_store || w_busy,
                            move |t, cx| {
                                t.retry_app_rule_save(
                                    tool_id,
                                    retry_name.clone(),
                                    (app_id, rev),
                                    retry_removal,
                                    cx,
                                );
                            },
                            cx,
                        )
                        .accessibility_label(format!("Retry saving {}", name)),
                    )
            } else {
                let (scope_lbl, scope_tone) = if item.local_only {
                    ("Local only", NoticeTone::InfoBlue)
                } else if is_custom {
                    ("Custom caps", NoticeTone::InfoBlue)
                } else {
                    (
                        Format::pick(policy.enabled, "Inherits global", "Inherits global (off)"),
                        NoticeTone::Neutral,
                    )
                };
                UiSurface::row_wrap()
                    .gap_1p5()
                    .child(StatusPill::label(scope_lbl, scope_tone, cx))
                    .when(item.paused, |r| {
                        r.child(StatusPill::label("Paused", NoticeTone::SecurityOrange, cx))
                    })
                    .when(item.unsaved, |r| {
                        r.child(StatusPill::label("Unsaved", NoticeTone::SecurityOrange, cx))
                    })
                    .when(pending_hold > 0, |r| {
                        r.child(StatusPill::label(
                            format!("{} held", format_micro_usd(pending_hold)),
                            NoticeTone::SecurityOrange,
                            cx,
                        ))
                    })
                    .when(item.unsaved, |r| {
                        r.child(
                            Btn::v_primary(
                                format!("app-spend-retry-{app_id}"),
                                "Retry Save",
                                !can_edit_store || w_busy,
                                move |t, cx| {
                                    t.retry_app_rule_save(
                                        tool_id,
                                        retry_name.clone(),
                                        (app_id, rev),
                                        false,
                                        cx,
                                    );
                                },
                                cx,
                            )
                            .accessibility_label(format!("Retry saving {}", name)),
                        )
                    })
                    .child(
                        Btn::v_ghost(
                            format!("app-spend-edit-toggle-{app_id}"),
                            Format::pick(expanded, "Hide", "Edit Caps"),
                            move |t, cx| {
                                t.update_apps_ui(cx, |st| {
                                    st.expanded_spend_app =
                                        (st.expanded_spend_app != Some(app_id)).then_some(app_id);
                                    st.spend_cap_error = None;
                                });
                            },
                            cx,
                        )
                        .aria_expanded(expanded)
                        .accessibility_label(format!(
                            "{} caps for {name}",
                            Format::pick(expanded, "Hide", "Edit")
                        )),
                    )
            };
            let meters = v_flex()
                .px_3()
                .pb_2p5()
                .gap_2()
                .child(spend_meter_line(
                    "App · daily",
                    summary.spent_today_micro_usd,
                    summary.reserved_micro_usd,
                    item.daily_limit,
                    corrupted,
                    cx,
                ))
                .child(spend_meter_line(
                    "App · monthly",
                    summary.spent_this_month_micro_usd,
                    summary.reserved_this_month_micro_usd,
                    item.monthly_limit,
                    corrupted,
                    cx,
                ));
            b = b.row(
                v_flex()
                    .id(format!("app-spend-row-{app_id}"))
                    .child(Row::sub(Format::end_truncate(&name, 42), row_sub, ctrl, cx))
                    .when(!item.pending_removal, |el| el.child(meters)),
            );
            if expanded {
                let d_init = micro_to_input(item.daily_limit);
                let m_init = micro_to_input(item.monthly_limit);
                let p_init = micro_to_input(item.per_request_limit);
                let init_inherit = !is_custom;
                let (d0, m0, p0) = (d_init.clone(), m_init.clone(), p_init.clone());
                let ws = cx.weak_entity();
                let draft = window.use_keyed_state(
                    format!(
                        "app-spend-draft-{app_id}-{rev}-{}",
                        stamp.service_generation
                    ),
                    cx,
                    move |w, cx| {
                        let daily = make_cap_input("Global limit", d0, w, cx);
                        let monthly = make_cap_input("Global limit", m0, w, cx);
                        let per_request = make_cap_input("Global limit", p0, w, cx);
                        let _subs = [&daily, &monthly, &per_request].map(|ent| {
                            let ws = ws.clone();
                            cx.subscribe(ent, move |_: &mut SpendDraft, _, ev, cx| {
                                if matches!(ev, InputEvent::Change) {
                                    let _ = ws.update(cx, |this, cx| {
                                        let has_err = this.apps_ui(cx).is_some_and(|st| {
                                            st.spend_cap_error
                                                .as_ref()
                                                .is_some_and(|(aid, ..)| *aid == app_id)
                                        });
                                        if has_err {
                                            this.update_apps_ui(cx, |st| st.spend_cap_error = None);
                                        } else {
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                        });
                        SpendDraft {
                            inherit_global: init_inherit,
                            daily,
                            monthly,
                            per_request,
                            _subs,
                        }
                    },
                );
                let (draft_inherit, d_in, m_in, p_in) = {
                    let s = draft.read(cx);
                    (
                        s.inherit_global,
                        s.daily.clone(),
                        s.monthly.clone(),
                        s.per_request.clone(),
                    )
                };
                let d_val = d_in.read(cx).value();
                let m_val = m_in.read(cx).value();
                let p_val = p_in.read(cx).value();
                let dirty = draft_inherit != init_inherit
                    || (!draft_inherit
                        && (d_val.trim() != d_init
                            || m_val.trim() != m_init
                            || p_val.trim() != p_init));
                let can_edit_row = can_edit_store && !item.local_only;
                let inputs_disabled = !can_edit_row || w_busy || draft_inherit;
                let draft_apply = draft.clone();
                let save_name = name.clone();
                let save_gen = stamp.service_generation;
                let save_btn = Btn::v_primary(
                    format!("app-spend-save-{app_id}"),
                    "Apply Caps",
                    !can_edit_row || w_busy || !dirty,
                    move |t, cx| {
                        let (inh, d_raw, m_raw, p_raw) = {
                            let s = draft_apply.read(cx);
                            (
                                s.inherit_global,
                                s.daily.read(cx).value(),
                                s.monthly.read(cx).value(),
                                s.per_request.read(cx).value(),
                            )
                        };
                        if inh {
                            t.save_app_spend_limits(
                                tool_id,
                                save_name.clone(),
                                (app_id, rev),
                                ConnectedAppSpendLimits {
                                    daily_limit_micro_usd: None,
                                    monthly_limit_micro_usd: None,
                                    per_request_limit_micro_usd: None,
                                },
                                true,
                                cx,
                            );
                            return;
                        }
                        let parsed = (|| {
                            let limits = ConnectedAppSpendLimits {
                                daily_limit_micro_usd: parse_optional_usd(&d_raw, "Daily cap")?,
                                monthly_limit_micro_usd: parse_optional_usd(&m_raw, "Monthly cap")?,
                                per_request_limit_micro_usd: parse_optional_usd(
                                    &p_raw,
                                    "Per-request cap",
                                )?,
                            };
                            if limits.daily_limit_micro_usd.is_none()
                                && limits.monthly_limit_micro_usd.is_none()
                                && limits.per_request_limit_micro_usd.is_none()
                            {
                                return Err(
                                    "Enter at least one custom USD cap, or turn Inherit global on."
                                        .into(),
                                );
                            }
                            limits.validate()?;
                            Ok::<_, String>(limits)
                        })();
                        match parsed {
                            Ok(limits) => t.save_app_spend_limits(
                                tool_id,
                                save_name.clone(),
                                (app_id, rev),
                                limits,
                                false,
                                cx,
                            ),
                            Err(err) => t.update_apps_ui(cx, |st| {
                                st.spend_cap_error = Some((app_id, rev, save_gen, err));
                            }),
                        }
                    },
                    cx,
                );
                let draft_sw = draft.clone();
                let inherit_sw = Switch::new(format!("app-spend-inherit-sw-{app_id}"))
                    .accessibility_label(format!("Inherit global spend limits for {name}"))
                    .checked(draft_inherit)
                    .disabled(!can_edit_row || w_busy)
                    .on_click(cx.listener(move |t, inherit: &bool, _, cx| {
                        draft_sw.update(cx, |s, cx| {
                            s.inherit_global = *inherit;
                            cx.notify();
                        });
                        t.update_apps_ui(cx, |st| st.spend_cap_error = None);
                    }));
                let staged_note = if item.local_only {
                    Some("Local only")
                } else if dirty && draft_inherit {
                    Some("Apply to remove custom limits.")
                } else if dirty {
                    Some("Unsaved changes")
                } else {
                    None
                };
                let inline_err = ui
                    .spend_cap_error
                    .as_ref()
                    .filter(|(aid, r, g, _)| {
                        *aid == app_id && *r == rev && *g == stamp.service_generation
                    })
                    .map(|(_, _, _, msg)| msg.clone());
                let mut actions = ActionBar::new(format!("app-spend-actions-{app_id}"))
                    .primary(save_btn.accessibility_label(format!("Apply caps for {name}")));
                if dirty && can_edit_row {
                    let draft_rst = draft.clone();
                    let (d_r, m_r, p_r) = (d_in.clone(), m_in.clone(), p_in.clone());
                    let (dr, mr, pr) = (d_init.clone(), m_init.clone(), p_init.clone());
                    let reset_btn = Btn::v_win(
                        format!("app-spend-reset-{app_id}"),
                        "Reset",
                        Btn::Ghost,
                        w_busy,
                        move |t, w, cx| {
                            draft_rst.update(cx, |s, cx| {
                                s.inherit_global = init_inherit;
                                cx.notify();
                            });
                            d_r.update(cx, |i, cx| i.set_value(dr.clone(), w, cx));
                            m_r.update(cx, |i, cx| i.set_value(mr.clone(), w, cx));
                            p_r.update(cx, |i, cx| i.set_value(pr.clone(), w, cx));
                            t.update_apps_ui(cx, |st| st.spend_cap_error = None);
                        },
                        cx,
                    );
                    actions = actions
                        .secondary(reset_btn.accessibility_label(format!("Reset caps for {name}")));
                }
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
                                .child(UiSurface::quiet("Use global limits", cx))
                                .child(inherit_sw),
                        )
                        .child(
                            UiSurface::row_wrap()
                                .gap_2()
                                .child(UiSurface::labeled_input(
                                    format!("app-cap-d-{app_id}"),
                                    "Daily · USD",
                                    &d_in,
                                    inputs_disabled,
                                    cx,
                                ))
                                .child(UiSurface::labeled_input(
                                    format!("app-cap-m-{app_id}"),
                                    "Monthly · USD",
                                    &m_in,
                                    inputs_disabled,
                                    cx,
                                ))
                                .child(UiSurface::labeled_input(
                                    format!("app-cap-p-{app_id}"),
                                    "Per request · USD",
                                    &p_in,
                                    inputs_disabled,
                                    cx,
                                )),
                        )
                        .when_some(staged_note, |el, note| el.child(UiSurface::quiet(note, cx)))
                        .when_some(inline_err, |el, msg| {
                            el.child(PostureBanner::note(
                                NoticeTone::SecurityOrange,
                                "Invalid spend cap",
                                msg,
                                cx,
                            ))
                        })
                        .child(actions.render(cx)),
                );
            }
        }
        b
    }
}
