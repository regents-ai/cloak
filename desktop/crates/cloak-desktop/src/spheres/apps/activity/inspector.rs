//! Privacy receipts use the route recorded for this request. An activity summary alone
//! cannot establish which transport, destination or fallback the request used.

use super::super::state::{AppsSubTab, AppsUiState};
use super::routing_map::{outcome_badge, transport_badge};
use crate::spheres::settings::SettingsAnchor;
use crate::spheres::shared_integration::plain_sel_row;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::DoorRoute;
use cloak_desktop_service::domains::types::{DoorRoutingEvent, DoorRoutingOutcome};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute, LocalSubRoute};
use cloak_ui_kit::{ActionBar, Btn, Format, NoticeTone, PostureBanner, Row, StatusPill, UiSurface};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

const NOT_FOUND: &str = "Request details unavailable";

fn token_summary_line(ev: &DoorRoutingEvent) -> Option<String> {
    if ev.prompt_tokens.is_none()
        && ev.cached_prompt_tokens.is_none()
        && ev.completion_tokens.is_none()
    {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(p) = ev.prompt_tokens {
        parts.push(format!("{} input", Format::thousands(p)));
    }
    if let Some(c) = ev.cached_prompt_tokens {
        let pct = ev
            .prompt_tokens
            .filter(|&p| p > 0)
            .map(|p| format!(" ({}% cache hit)", (c.saturating_mul(100) / p).min(100)))
            .unwrap_or_default();
        parts.push(format!("{} cached{pct}", Format::thousands(c)));
    }
    if let Some(o) = ev.completion_tokens {
        parts.push(format!("{} output", Format::thousands(o)));
    }
    Some(parts.join(" · "))
}

enum QuickActionKind {
    Apps(AppsSubTab),
    Connections,
    LocalModels,
    CloudProvider(CloudSubRoute),
}

fn quick_action_for_event(ev: &DoorRoutingEvent) -> QuickActionKind {
    let code = ev.error_code.as_deref().unwrap_or("").to_ascii_lowercase();
    if matches!(code.as_str(), "tool_results_local" | "tool_reply_blocked") {
        QuickActionKind::Apps(AppsSubTab::Permissions)
    } else if code == "local_unavailable" {
        QuickActionKind::LocalModels
    } else if code
        .split('_')
        .any(|part| matches!(part, "tor" | "offline" | "profile"))
    {
        QuickActionKind::Connections
    } else if ev.selected_route == DoorRoute::Local
        || matches!(
            code.as_str(),
            "neural_pii_unavailable" | "route_unavailable" | "app_store_unavailable"
        )
    {
        QuickActionKind::Apps(AppsSubTab::AppsAndRules)
    } else if code.contains("fund")
        || code.contains("credit")
        || code.contains("402")
        || code.contains("unauthorized")
        || code.contains("rate_limit")
        || code.contains("unavailable")
    {
        let sub = CloudSubRoute::from_alias(ev.selected_route.as_str())
            .or_else(|| CloudSubRoute::from_alias(ev.requested_route.as_str()))
            .unwrap_or(CloudSubRoute::Overview);
        QuickActionKind::CloudProvider(sub)
    } else {
        QuickActionKind::Apps(AppsSubTab::AppsAndRules)
    }
}

impl WorkspaceWindow {
    pub(super) fn render_privacy_inspector(
        &self,
        id: Uuid,
        event: Option<&DoorRoutingEvent>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.apps_ui_mut(cx).selected_item_id = event.map(|_| id.to_string());
        let back = Btn::v_ghost(
            "apps-show-all-activity",
            "Back to activity",
            |t, cx| t.update_apps_ui(cx, AppsUiState::clear_request_inspection),
            cx,
        );
        let Some(ev) = event else {
            return UiSurface::v_scroll("apps-inspector-unavailable")
                .child(back)
                .child(
                    PostureBanner::new(NoticeTone::Neutral, NOT_FOUND)
                        .body("The request is no longer in recent activity or is hidden in this privacy mode.")
                        .render(cx)
                        .id("apps-missing-request")
                        .role(Role::Status)
                        .aria_label(NOT_FOUND)
                        .test_support(),
                )
                .into_any_element();
        };
        let blocked = ev.request_blocked();
        let (out_lbl, out_tone) = outcome_badge(ev);
        let (tr_lbl, tr_tone) = transport_badge(ev.transport);
        let model = ev.model.as_deref().map(cloak_core::redact_diagnostic_text);
        let provider = ev.display_provider();
        let target = match model {
            Some(m) if !m.is_empty() => format!("{provider} · {m}"),
            _ => provider.to_owned(),
        };
        let ts_str = ev.timestamp.format("%Y-%m-%d %H:%M:%S UTC").to_string();
        let desc = format!(
            "{} · {out_lbl} · {target} · HTTP {} · {} ms · {} masked / {} restored",
            ev.app_name,
            ev.status_code,
            Format::thousands(ev.duration_ms),
            Format::thousands(ev.masked_count as u64),
            Format::thousands(ev.restored_count as u64)
        );
        let badges = UiSurface::row_wrap()
            .gap_1p5()
            .child(StatusPill::label(out_lbl, out_tone, cx))
            .when(!blocked, |row| {
                row.child(StatusPill::privacy(tr_lbl, tr_tone, cx))
            });
        let mut rows: Vec<AnyElement> = vec![
            Row::sub(
                format!("{} · {}", ev.app_name, ev.endpoint),
                format!(
                    "{ts_str} · HTTP {} · {} ms",
                    ev.status_code,
                    Format::thousands(ev.duration_ms)
                ),
                badges,
                cx,
            ),
            Row::new(if blocked {
                "Requested destination"
            } else {
                "Destination and model"
            })
            .subtitle(match ev.destination_host.as_deref() {
                Some(host) if !blocked && !host.is_empty() => format!("{target} · {host}"),
                _ => target,
            })
            .render(cx)
            .into_any_element(),
            Row::kv_sub(
                "Private data masking",
                format!(
                    "{} masked outbound · {} restored locally{}",
                    Format::plural(ev.masked_count, "detail", "details"),
                    Format::plural(ev.restored_count, "detail", "details"),
                    if ev.reworded_count > 0 {
                        format!(
                            " · {} reworded",
                            Format::thousands(ev.reworded_count as u64)
                        )
                    } else {
                        String::new()
                    }
                ),
                "This receipt excludes message and reply text.",
                cx,
            ),
        ];
        let mut details = Vec::new();
        if ev.requested_route != ev.selected_route {
            details.push(format!(
                "{} → {}",
                ev.requested_provider, ev.selected_provider
            ));
        }
        for skipped in &ev.skipped_alternatives {
            if skipped.route != ev.selected_route || skipped.reason != ev.summary {
                details.push(format!(
                    "Skipped {} ({})",
                    skipped.provider_name, skipped.reason
                ));
            }
        }
        if let Some(reason) = &ev.fallback_reason {
            details.push(reason.clone());
        }
        if !details.is_empty() {
            rows.push(
                Row::new("Routing details")
                    .subtitle(details.join(" · "))
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(tokens) = token_summary_line(ev) {
            rows.push(Row::kv("Token usage", None, tokens, cx));
        } else if !ev.summary.is_empty()
            && matches!(
                ev.outcome,
                DoorRoutingOutcome::Answered | DoorRoutingOutcome::Cancelled
            )
        {
            rows.push(
                Row::new("Result")
                    .subtitle(ev.summary.clone())
                    .render(cx)
                    .into_any_element(),
            );
        }
        rows.push(plain_sel_row(
            "apps-inspector-id",
            "Request ID",
            id.to_string(),
            cx,
        ));
        let action_btn = match quick_action_for_event(ev) {
            QuickActionKind::Apps(tab) => Btn::v_win_act(
                "apps-inspector-open-rules",
                Format::pick(
                    tab == AppsSubTab::Permissions,
                    "Agent Firewall",
                    "Open Apps & Rules",
                ),
                Btn::Primary,
                move |t, w, cx| t.select_apps_tab(tab, w, cx),
                cx,
            ),
            QuickActionKind::LocalModels => Btn::v_win_act(
                "apps-inspector-open-local",
                "Open Local Models",
                Btn::Primary,
                |t, w, cx| {
                    t.navigate_destination(
                        CloakDestination::Local {
                            sub: LocalSubRoute::Models,
                        },
                        w,
                        cx,
                    );
                },
                cx,
            ),
            QuickActionKind::Connections => Btn::act(
                "apps-inspector-open-connections",
                "Open Connections",
                Btn::Primary,
                cx.listener(|t, _, w, cx| {
                    t.open_settings_at(SettingsAnchor::Connections, w, cx);
                }),
            ),
            QuickActionKind::CloudProvider(sub) => Btn::act(
                "apps-inspector-open-cloud",
                "Open Provider in Cloud",
                Btn::Primary,
                cx.listener(move |t, _, w, cx| {
                    t.navigate_destination(CloakDestination::Cloud { sub }, w, cx);
                }),
            ),
        };
        let blocked_banner = matches!(
            ev.outcome,
            DoorRoutingOutcome::Blocked | DoorRoutingOutcome::Error
        )
        .then(|| {
            let mut detail_parts = Vec::new();
            if !ev.blocked_secret_kinds.is_empty() {
                detail_parts.push(format!("Detected {}", ev.blocked_secret_kinds.join(", ")));
            } else if !ev.summary.is_empty() {
                detail_parts.push(ev.summary.clone());
            }
            if let Some(hint) = ev.blocked_action_hint.as_deref() {
                detail_parts.push(hint.to_owned());
            }
            let title = if ev.reply_withheld() {
                "Tool call blocked"
            } else if blocked {
                "Request blocked"
            } else {
                "Request did not complete"
            };
            let body = detail_parts.join(" · ");
            PostureBanner::new(out_tone, title)
                .maybe_body((!body.is_empty()).then(|| body.into()))
                .render(cx)
        });
        let group = UiSurface::group_rows("apps-inspected-request", rows, cx)
            .role(Role::Group)
            .aria_label(format!("Request {id}"))
            .aria_description(desc)
            .test_support();
        let bar = ActionBar::new("apps-inspector-actions")
            .primary(action_btn)
            .secondary(back)
            .render(cx);
        let details = UiSurface::v_scroll(format!("apps-inspector-{id}"))
            .flex_1()
            .min_h_0()
            .when_some(blocked_banner, |col, b| col.child(b.flex_shrink_0()))
            .child(group);
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .child(details)
            .child(bar.flex_shrink_0())
            .into_any_element()
    }
}
