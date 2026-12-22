//! Privacy Inspector (`Apps -> Live Activity -> Select request`): human-readable metadata-only
//! privacy receipt joining `ActivityEntryDto` with Door's routing snapshot. Never stores or
//! displays raw prompts, replies, or secrets.

use super::super::state::{AppsPostureStamp, AppsSubTab, AppsUiState};
use super::routing_map::{outcome_badge, transport_badge};
use crate::spheres::settings::SettingsAnchor;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::state::ActivityEntryDto;
use cloak_desktop_service::domains::types::{
    DoorRoutingEvent, DoorRoutingMapSnapshot, DoorRoutingOutcome, DoorTransportKind,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, Format, NoticeTone, PostureBanner, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

const NOT_FOUND: &str = "Request not found in recent activity";

fn fallback_event_from_activity(e: &ActivityEntryDto) -> DoorRoutingEvent {
    let outcome = match e.stage.as_str() {
        "answered" => DoorRoutingOutcome::Answered,
        "blocked" => DoorRoutingOutcome::Blocked,
        "cancelled" | "canceled" => DoorRoutingOutcome::Cancelled,
        _ => DoorRoutingOutcome::Error,
    };
    let transport = if e.route == DoorRoute::Local {
        DoorTransportKind::Local
    } else if e.route == DoorRoute::Zkapi {
        DoorTransportKind::Tor
    } else {
        DoorTransportKind::Direct
    };
    let provider = e.route.provider_name().to_owned();
    DoorRoutingEvent {
        id: e.id,
        timestamp: e.timestamp,
        app_id: e.app_id,
        app_name: cloak_core::redact_diagnostic_text(&e.app_name),
        endpoint: e.endpoint.clone(),
        requested_route: e.route,
        requested_provider: provider.clone(),
        selected_route: e.route,
        selected_provider: provider,
        model: e.model.clone(),
        skipped_alternatives: Vec::new(),
        fallback_reason: None,
        transport,
        destination_host: Some(e.route.destination_host().to_owned()),
        masked_count: e.shielded_count,
        restored_count: e.restored_count,
        reworded_count: 0,
        blocked_secret_kinds: e.blocked_secret_kinds.clone(),
        prompt_tokens: e.prompt_tokens,
        cached_prompt_tokens: e.cached_prompt_tokens,
        completion_tokens: e.completion_tokens,
        duration_ms: e.duration_ms,
        status_code: e.status_code,
        outcome,
        error_code: e.error_code.clone(),
        summary: e.summary.clone(),
        blocked_action_hint: None,
    }
}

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
    AppsRules,
    Connections,
    CloudProvider(CloudSubRoute),
}

fn quick_action_for_event(ev: &DoorRoutingEvent) -> QuickActionKind {
    let code = ev.error_code.as_deref().unwrap_or("").to_ascii_lowercase();
    if code.contains("tor") || code.contains("offline") || code.contains("profile") {
        QuickActionKind::Connections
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
        QuickActionKind::AppsRules
    }
}

impl WorkspaceWindow {
    pub(super) fn render_privacy_inspector(
        &self,
        id: Uuid,
        recent: &[ActivityEntryDto],
        routing: Option<&DoorRoutingMapSnapshot>,
        stamp: AppsPostureStamp,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cloud_hidden = mode == BreakUiMode::Normal
            && (stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly);
        let allowed_ev = |ev: &DoorRoutingEvent| {
            !cloud_hidden
                || ev.transport == DoorTransportKind::Local
                || ev.outcome == DoorRoutingOutcome::Blocked
        };
        let matched = routing
            .and_then(|snap| {
                snap.events
                    .iter()
                    .chain(snap.blocked_events.iter())
                    .find(|e| e.id == id && allowed_ev(e))
                    .cloned()
            })
            .or_else(|| {
                recent
                    .iter()
                    .find(|r| r.id == id)
                    .map(fallback_event_from_activity)
                    .filter(allowed_ev)
            });
        self.apps_ui_mut(cx).selected_item_id = matched.as_ref().map(|_| id.to_string());
        let back = Btn::v_ghost(
            "apps-show-all-activity",
            "Back to Live Activity",
            |t, cx| t.update_apps_ui(cx, AppsUiState::clear_request_inspection),
            cx,
        );
        let Some(ev) = matched else {
            return v_flex()
                .gap_3()
                .child(
                    PostureBanner::new(NoticeTone::Neutral, NOT_FOUND)
                        .body(
                            "This request aged out of the 200-event ring buffer or is unavailable \
                             in the current privacy mode. Return to Live Activity to inspect current requests.",
                        )
                        .render(cx)
                        .id("apps-missing-request")
                        .role(Role::Status)
                        .aria_label(NOT_FOUND)
                        .test_support(),
                )
                .child(back)
                .into_any_element();
        };
        let (out_lbl, out_tone) = outcome_badge(ev.outcome, ev.masked_count);
        let (tr_lbl, tr_tone) = transport_badge(ev.transport);
        let model = ev.model.as_deref().unwrap_or("auto");
        let dest_host = ev
            .destination_host
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("This device (loopback)");
        let ts_str = ev.timestamp.format("%Y-%m-%d %H:%M:%S UTC").to_string();
        let desc = format!(
            "{} · {} · {} ({}) · HTTP {} · {} ms · {} masked / {} restored",
            ev.app_name,
            out_lbl,
            ev.selected_provider,
            tr_lbl,
            ev.status_code,
            Format::thousands(ev.duration_ms),
            Format::thousands(ev.masked_count as u64),
            Format::thousands(ev.restored_count as u64)
        );
        let mut rows: Vec<AnyElement> = vec![
            Row::sub(
                format!(
                    "{} · {}",
                    Format::end_truncate(&ev.app_name, 36),
                    Format::middle_truncate(&ev.endpoint, 42)
                ),
                format!(
                    "{ts_str} · HTTP {} · {} ms",
                    ev.status_code,
                    Format::thousands(ev.duration_ms)
                ),
                h_flex()
                    .flex_shrink_0()
                    .gap_1p5()
                    .child(StatusPill::privacy(tr_lbl, tr_tone, cx))
                    .child(StatusPill::label(out_lbl, out_tone, cx)),
                cx,
            ),
            Row::kv_sub(
                "Destination & Model",
                format!(
                    "{} · {}",
                    Format::end_truncate(&ev.selected_provider, 28),
                    Format::middle_truncate(model, 42)
                ),
                format!("Host: {}", Format::middle_truncate(dest_host, 44)),
                cx,
            ),
            Row::kv_sub(
                "Personal Details Protected",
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
                concat!(
                    "Metadata-only privacy receipt. Raw prompts, replies, ",
                    "and secrets are never stored or displayed."
                ),
                cx,
            ),
        ];
        if ev.requested_route != ev.selected_route
            || !ev.skipped_alternatives.is_empty()
            || ev.fallback_reason.is_some()
        {
            let skipped = if ev.skipped_alternatives.is_empty() {
                "None".into()
            } else {
                ev.skipped_alternatives
                    .iter()
                    .map(|s| format!("{} ({})", s.provider_name, s.reason))
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let fallback_tail = format!(
                "Skipped: {skipped}{}",
                ev.fallback_reason
                    .as_deref()
                    .map(|r| format!(" · {r}"))
                    .unwrap_or_default()
            );
            rows.push(Row::kv_sub(
                "Routing & Fallback",
                format!(
                    "Requested {} -> {}",
                    Format::end_truncate(&ev.requested_provider, 24),
                    Format::end_truncate(&ev.selected_provider, 24)
                ),
                Format::end_truncate(&fallback_tail, 96),
                cx,
            ));
        }
        if let Some(toks) = token_summary_line(&ev) {
            rows.push(Row::kv_sub(
                "Tokens & Prompt Cache",
                toks,
                format!(
                    "Request ID: {}",
                    Format::middle_truncate(&id.to_string(), 24)
                ),
                cx,
            ));
        } else {
            rows.push(Row::kv_sub(
                "Request Receipt",
                Format::middle_truncate(&id.to_string(), 24),
                Format::end_truncate(&ev.summary, 96),
                cx,
            ));
        }
        let action_btn = match quick_action_for_event(&ev) {
            QuickActionKind::AppsRules => Btn::v_primary(
                "apps-inspector-open-rules",
                "Open Apps & Rules",
                false,
                |t, cx| {
                    t.update_apps_ui(cx, |st| {
                        st.clear_request_inspection();
                        st.active_tab = AppsSubTab::AppsAndRules;
                    });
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
                detail_parts.push(format!(
                    "Blocked kinds: {}",
                    ev.blocked_secret_kinds.join(", ")
                ));
            }
            if !ev.summary.is_empty() {
                detail_parts.push(ev.summary.clone());
            }
            if let Some(hint) = ev.blocked_action_hint.as_deref() {
                detail_parts.push(hint.to_owned());
            }
            let title = if ev.outcome == DoorRoutingOutcome::Blocked {
                "Request blocked before leaving this computer"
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
        v_flex()
            .gap_3()
            .when_some(blocked_banner, |col, b| col.child(b))
            .child(group)
            .child(bar)
            .into_any_element()
    }
}
