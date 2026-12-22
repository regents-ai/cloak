//! Live Routing Map (`Apps -> Live Activity -> Routing`) driven strictly by Door's bounded
//! metadata-only snapshot (`door_routing_map_snapshot`). Zero raw prompts or secrets ever leave Door.

use super::super::state::AppsPostureStamp;
use crate::workspace::WorkspaceWindow;
use chrono::{Duration, Utc};
use cloak_core::security_profile::DoorRoute;
use cloak_desktop_service::domains::types::{
    DoorRoutingEvent, DoorRoutingMapSnapshot, DoorRoutingOutcome, DoorTransportKind,
    ProviderCooldownSnapshot, RoutingOutcomeKind, SPEND_LEDGER_RETENTION_CAP, SkippedRouteAttempt,
};
use cloak_ui_kit::{
    BrandMark, BreakUiMode, EmptyState, Format, LucideIcon, MetricItem, MetricStrip, NoticeTone,
    PostureBanner, PrivacyBadgeTone, StatusPill, ThemeTokens, TierCooldown, UiSurface,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

pub(super) fn transport_badge(transport: DoorTransportKind) -> (&'static str, PrivacyBadgeTone) {
    match transport {
        DoorTransportKind::Local => ("Local (On-Device)", PrivacyBadgeTone::LocalOnly),
        DoorTransportKind::Tor => ("Anon Cloud · Tor", PrivacyBadgeTone::AnonymousTor),
        DoorTransportKind::Direct => ("Private Cloud · Direct", PrivacyBadgeTone::PrivateCloud),
    }
}

pub(super) fn outcome_badge(
    outcome: DoorRoutingOutcome,
    masked: usize,
) -> (&'static str, NoticeTone) {
    match outcome {
        DoorRoutingOutcome::Answered if masked > 0 => ("Scrubbed", NoticeTone::LiveGreen),
        DoorRoutingOutcome::Answered => ("Allowed", NoticeTone::LiveGreen),
        DoorRoutingOutcome::Blocked => ("Blocked", NoticeTone::ErrorRed),
        DoorRoutingOutcome::Cancelled => ("Cancelled", NoticeTone::Neutral),
        DoorRoutingOutcome::Error => ("Error", NoticeTone::SecurityOrange),
    }
}

fn cooldown_pill_for_snap(c: &ProviderCooldownSnapshot, cx: &App) -> Option<Div> {
    let tc = if let Some(kind) = c.provider_outcome
        && c.provider_remaining_secs > 0
    {
        let rem_i64 = i64::try_from(c.provider_remaining_secs).unwrap_or(i64::MAX);
        let rem: SharedString = Format::countdown(rem_i64).into();
        match kind {
            RoutingOutcomeKind::FundingRequired => TierCooldown::FundingRequired {
                remaining: Some(rem),
            },
            RoutingOutcomeKind::Unavailable => TierCooldown::Unavailable {
                remaining: Some(rem),
            },
            RoutingOutcomeKind::TemporarilyBusy => TierCooldown::Busy {
                remaining: rem,
                detail: None,
            },
            _ => return None,
        }
    } else if let Some(m) = c.busy_models.iter().max_by_key(|m| m.remaining_secs)
        && m.remaining_secs > 0
    {
        let rem_i64 = i64::try_from(m.remaining_secs).unwrap_or(i64::MAX);
        TierCooldown::Busy {
            remaining: Format::countdown(rem_i64).into(),
            detail: Some(Format::middle_truncate(&m.model_id, 18).into()),
        }
    } else {
        return None;
    };
    Some(
        h_flex()
            .gap_1()
            .items_center()
            .child(UiSurface::quiet(c.route.short_title(), cx))
            .child(tc.pill(cx)),
    )
}

fn preview_routing_snapshot(mode: BreakUiMode, stamp: AppsPostureStamp) -> DoorRoutingMapSnapshot {
    let now = Utc::now();
    let empty = DoorRoutingMapSnapshot {
        events: Vec::new(),
        blocked_events: Vec::new(),
        active_cooldowns: Vec::new(),
        default_route: DoorRoute::Local,
        default_provider: "Local AI".into(),
        default_transport: DoorTransportKind::Local,
        security_profile: stamp.effective_profile,
        offline_session_enforced: stamp.offline,
        door_paused: false,
        smart_auto_failover: true,
        retained_count: 0,
        retention_cap: SPEND_LEDGER_RETENTION_CAP,
        generated_at: Some(now),
        total_answered: 0,
        total_blocked: 0,
        total_fallback_hops: 0,
        total_masked_details: 0,
        total_restored_details: 0,
    };
    if matches!(mode, BreakUiMode::Empty | BreakUiMode::Normal) {
        return empty;
    }
    let mk = |id, app: &str, req, sel, tr, masked, outcome| DoorRoutingEvent {
        id,
        timestamp: now - Duration::seconds(24),
        app_id: None,
        app_name: app.into(),
        endpoint: "/v1/chat/completions".into(),
        requested_route: req,
        requested_provider: req.provider_name().into(),
        selected_route: sel,
        selected_provider: sel.provider_name().into(),
        model: Some("qwen3-coder-30b".into()),
        skipped_alternatives: if req != sel {
            vec![SkippedRouteAttempt {
                route: req,
                provider_name: req.provider_name().into(),
                reason: "Temporarily busy (45s cooldown)".into(),
                error_code: Some("rate_limit_429".into()),
            }]
        } else {
            Vec::new()
        },
        fallback_reason: (req != sel).then(|| "Primary model busy; routed to backup tier".into()),
        transport: tr,
        destination_host: Some(sel.destination_host().into()),
        masked_count: masked,
        restored_count: masked,
        reworded_count: 0,
        blocked_secret_kinds: if outcome == DoorRoutingOutcome::Blocked {
            vec!["AWS Access Key".into()]
        } else {
            Vec::new()
        },
        prompt_tokens: Some(1_420),
        cached_prompt_tokens: Some(980),
        completion_tokens: Some(310),
        duration_ms: 418,
        status_code: if outcome == DoorRoutingOutcome::Blocked {
            403
        } else {
            200
        },
        outcome,
        error_code: (outcome == DoorRoutingOutcome::Blocked).then(|| "secret_blocked".into()),
        summary: if outcome == DoorRoutingOutcome::Blocked {
            "Blocked outbound secret before request left this computer.".into()
        } else {
            "Answered and restored masked personal details locally.".into()
        },
        blocked_action_hint: (outcome == DoorRoutingOutcome::Blocked)
            .then(|| "Review Secret Firewall rules in Apps & Rules.".into()),
    };
    let e1 = mk(
        Uuid::new_v4(),
        "Claude Code",
        DoorRoute::Venice,
        DoorRoute::Near,
        DoorTransportKind::Tor,
        3,
        DoorRoutingOutcome::Answered,
    );
    let e2 = mk(
        Uuid::new_v4(),
        "Codex",
        DoorRoute::Local,
        DoorRoute::Local,
        DoorTransportKind::Local,
        0,
        DoorRoutingOutcome::Answered,
    );
    let b1 = mk(
        Uuid::new_v4(),
        "Cursor Agent",
        DoorRoute::OpenRouter,
        DoorRoute::OpenRouter,
        DoorTransportKind::Direct,
        0,
        DoorRoutingOutcome::Blocked,
    );
    DoorRoutingMapSnapshot {
        events: if mode == BreakUiMode::One {
            vec![e1]
        } else {
            vec![e1, e2]
        },
        blocked_events: if mode == BreakUiMode::One {
            Vec::new()
        } else {
            vec![b1]
        },
        default_route: DoorRoute::Near,
        default_provider: "NEAR AI".into(),
        default_transport: DoorTransportKind::Tor,
        retained_count: 3,
        total_answered: 2,
        total_blocked: usize::from(mode != BreakUiMode::One),
        total_fallback_hops: 1,
        total_masked_details: 3,
        total_restored_details: 3,
        ..empty
    }
}

impl WorkspaceWindow {
    pub(super) fn render_routing_map_view(
        &self,
        stamp: AppsPostureStamp,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap = if mode != BreakUiMode::Normal {
            Some(preview_routing_snapshot(mode, stamp))
        } else {
            self.service
                .door_routing_map_snapshot(stamp.service_generation)
                .ok()
        };
        let Some(snap) = snap else {
            return PostureBanner::new(NoticeTone::Neutral, "Routing map unavailable")
                .body("Unlock Cloak or wait for Cloak Door to finish starting.")
                .render(cx)
                .into_any_element();
        };
        let (def_tr_lbl, _) = transport_badge(snap.default_transport);
        let mode_note = if snap.offline_session_enforced {
            "Offline Session · Local only"
        } else if snap.door_paused {
            "Connected Apps paused"
        } else if snap.smart_auto_failover {
            "Smart failover active"
        } else {
            "Pinned route"
        };
        let metrics = MetricStrip::render(
            [
                MetricItem::new("Default Route", snap.default_provider.clone())
                    .subtitle(format!("{def_tr_lbl} · {mode_note}"))
                    .primary(),
                MetricItem::new("Answered", snap.total_answered.to_string())
                    .subtitle(format!("{} fallback hops", snap.total_fallback_hops)),
                MetricItem::new(
                    "Privacy Shield",
                    format!(
                        "{}/{}",
                        snap.total_masked_details, snap.total_restored_details
                    ),
                )
                .subtitle("Masked / restored locally"),
                MetricItem::new("Blocked", snap.total_blocked.to_string())
                    .subtitle("Stopped before leaving device"),
            ],
            cx,
        );
        let cooldown_pills: Vec<Div> = snap
            .active_cooldowns
            .iter()
            .filter_map(|c| cooldown_pill_for_snap(c, cx))
            .collect();
        let lane = |id: &'static str,
                    title: &'static str,
                    badge: &'static str,
                    tone: PrivacyBadgeTone,
                    items: Vec<&DoorRoutingEvent>,
                    cx: &mut Context<Self>|
         -> Option<Div> {
            if items.is_empty() {
                return None;
            }
            let count = items.len();
            let rows: Vec<AnyElement> = items
                .into_iter()
                .take(25)
                .map(|ev| self.routing_flow_row(ev, false, cx))
                .collect();
            Some(
                UiSurface::col()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(UiSurface::heading_xs(format!("{title} ({count})")))
                            .child(StatusPill::privacy(badge, tone, cx)),
                    )
                    .child(UiSurface::group_rows(id, rows, cx)),
            )
        };
        let local_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Local)
            .collect();
        let tor_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Tor)
            .collect();
        let direct_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Direct)
            .collect();
        let mut lanes = UiSurface::col().gap_3();
        for item in [
            lane(
                "apps-routing-lane-local",
                "Local (On-Device)",
                "0 bytes sent",
                PrivacyBadgeTone::LocalOnly,
                local_evs,
                cx,
            ),
            lane(
                "apps-routing-lane-tor",
                "Anonymous Cloud (Tor)",
                "IP hidden via Tor",
                PrivacyBadgeTone::AnonymousTor,
                tor_evs,
                cx,
            ),
            lane(
                "apps-routing-lane-direct",
                "Private Cloud (Direct HTTPS)",
                "Direct TLS",
                PrivacyBadgeTone::PrivateCloud,
                direct_evs,
                cx,
            ),
        ]
        .into_iter()
        .flatten()
        {
            lanes = lanes.child(item);
        }
        let no_traffic = snap.events.is_empty() && snap.blocked_events.is_empty();
        if no_traffic {
            lanes = lanes.child(
                EmptyState::new(
                    "apps-routing-map-empty",
                    "No routed app traffic recorded yet",
                    "Send a request from any connected coding agent to inspect live paths, fallbacks, and Privacy Shield counts.",
                )
                .render(cx),
            );
        }
        let blocked_lane = (!snap.blocked_events.is_empty()).then(|| {
            let rows: Vec<AnyElement> = snap
                .blocked_events
                .iter()
                .take(25)
                .map(|ev| self.routing_flow_row(ev, true, cx))
                .collect();
            UiSurface::col()
                .id("apps-routing-lane-blocked")
                .p_3()
                .gap_2()
                .rounded(px(ThemeTokens::RADIUS_CARD))
                .border_1()
                .border_color(NoticeTone::ErrorRed.border_color(cx))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(UiSurface::heading_xs(
                            "Blocked Lane — Stopped Before Leaving Device",
                        ))
                        .child(StatusPill::label(
                            format!("{} blocked", snap.blocked_events.len()),
                            NoticeTone::ErrorRed,
                            cx,
                        )),
                )
                .child(UiSurface::group_rows("apps-routing-blocked-rows", rows, cx))
        });
        let scope = format!(
            "Bounded Door ring buffer: showing {} of {} retained events (cap: {}) · Click any row to open Privacy Inspector.",
            snap.events.len() + snap.blocked_events.len(),
            snap.retained_count,
            snap.retention_cap
        );
        UiSurface::scroll_pane("apps-routing-map-scroll")
            .child(
                UiSurface::col()
                    .gap_3()
                    .child(metrics)
                    .when(!cooldown_pills.is_empty(), |col| {
                        col.child(
                            UiSurface::rounded("apps-routing-cooldowns", cx)
                                .p_2p5()
                                .gap_1p5()
                                .child(UiSurface::heading_xs("Active Provider Cooldowns"))
                                .child(UiSurface::row_wrap().gap_2().children(cooldown_pills)),
                        )
                    })
                    .child(lanes)
                    .when_some(blocked_lane, |col, b| col.child(b))
                    .child(UiSurface::quiet(scope, cx)),
            )
            .into_any_element()
    }

    fn routing_flow_row(
        &self,
        ev: &DoorRoutingEvent,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = ev.id;
        let (out_lbl, out_tone) = outcome_badge(ev.outcome, ev.masked_count);
        let fallback = ev.requested_route != ev.selected_route;
        let mut sub_parts = Vec::new();
        if let Some(m) = ev.model.as_deref() {
            sub_parts.push(Format::middle_truncate(m, 30));
        }
        if fallback {
            sub_parts.push(format!("Requested {}", ev.requested_provider));
        }
        if !ev.skipped_alternatives.is_empty() {
            let skipped = ev
                .skipped_alternatives
                .iter()
                .map(|s| format!("{} ({})", s.provider_name, s.reason))
                .collect::<Vec<_>>()
                .join(", ");
            sub_parts.push(format!("Skipped: {}", Format::end_truncate(&skipped, 56)));
        }
        if blocked {
            if !ev.blocked_secret_kinds.is_empty() {
                sub_parts.push(format!("Kinds: {}", ev.blocked_secret_kinds.join(", ")));
            } else if !ev.summary.is_empty() {
                sub_parts.push(Format::end_truncate(&ev.summary, 64));
            }
        } else if let Some(reason) = ev.fallback_reason.as_deref() {
            sub_parts.push(Format::end_truncate(reason, 48));
        }
        let target_label = if blocked {
            ev.requested_provider.clone()
        } else {
            ev.selected_provider.clone()
        };
        let path_head = h_flex()
            .gap_1p5()
            .items_center()
            .min_w_0()
            .child(UiSurface::heading_xs(Format::end_truncate(
                &ev.app_name,
                24,
            )))
            .child(BrandMark::icon(
                if blocked {
                    LucideIcon::ShieldAlert
                } else {
                    LucideIcon::ArrowRight
                },
                12.0,
            ))
            .child(UiSurface::heading_xs(target_label));
        let right = h_flex()
            .gap_1p5()
            .items_center()
            .flex_shrink_0()
            .when(ev.masked_count > 0 && !blocked, |r| {
                r.child(StatusPill::label(
                    format!("{} masked", ev.masked_count),
                    NoticeTone::InfoBlue,
                    cx,
                ))
            })
            .child(StatusPill::label(out_lbl, out_tone, cx))
            .child(
                UiSurface::quiet(
                    format!(
                        "{} ms · {}",
                        ev.duration_ms,
                        ev.timestamp.format("%H:%M:%S")
                    ),
                    cx,
                )
                .font_features(ThemeTokens::tabular_nums()),
            );
        h_flex()
            .id(format!("routing-flow-{id}"))
            .w_full()
            .justify_between()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(format!(
                "Inspect {} -> {} ({out_lbl})",
                ev.app_name, ev.selected_provider
            ))
            .hover(|s| s.bg(cx.theme().accent))
            .on_click(cx.listener(move |t, _, w, cx| t.inspect_door_request(id, &[], w, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(path_head)
                    .when(!sub_parts.is_empty(), |c| {
                        c.child(UiSurface::quiet_trunc(sub_parts.join(" · "), cx))
                    }),
            )
            .child(right)
            .into_any_element()
    }
}
