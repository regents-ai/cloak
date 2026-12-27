//! Live Routing Map (`Apps -> Live Activity -> Routing`) driven strictly by Door's bounded
//! metadata-only snapshot (`door_routing_map_snapshot`). Zero raw prompts or secrets ever leave Door.

use super::super::break_ui::preview_routing_snapshot;
use super::super::state::AppsPostureStamp;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::types::{
    DoorRoutingEvent, DoorRoutingOutcome, DoorTransportKind, ProviderCooldownSnapshot,
    RoutingOutcomeKind,
};
use cloak_ui_kit::{
    BrandMark, BreakUiMode, EmptyState, Format, LucideIcon, MetricItem, MetricStrip, NoticeTone,
    PostureBanner, PrivacyBadgeTone, StatusPill, ThemeTokens, TierCooldown, UiSurface, VirtualList,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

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
            .flex_shrink_0()
            .gap_1()
            .items_center()
            .child(UiSurface::quiet(c.route.short_title(), cx))
            .child(tc.pill(cx)),
    )
}

impl WorkspaceWindow {
    pub(super) fn render_routing_map_view(
        &self,
        stamp: AppsPostureStamp,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if stamp.locked && mode == BreakUiMode::Normal {
            return PostureBanner::note(
                NoticeTone::Neutral,
                "Routing map hidden",
                "Unlock Cloak to inspect live app routing, fallbacks, and cooldowns.",
                cx,
            )
            .into_any_element();
        }
        let snap = if mode != BreakUiMode::Normal {
            Some(preview_routing_snapshot(mode, stamp))
        } else {
            self.service
                .door_routing_map_snapshot(stamp.service_generation)
                .ok()
        };
        let Some(mut snap) = snap else {
            return PostureBanner::new(NoticeTone::Neutral, "Routing map unavailable")
                .body("Unlock Cloak or wait for Cloak Door to finish starting.")
                .render(cx)
                .into_any_element();
        };
        let cloud_hidden = mode == BreakUiMode::Normal
            && (stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly);
        if cloud_hidden {
            snap.active_cooldowns.clear();
            snap.events
                .retain(|e| e.transport == DoorTransportKind::Local);
        }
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
                MetricItem::new("Answered", Format::thousands(snap.total_answered as u64))
                    .subtitle(Format::plural(
                        snap.total_fallback_hops,
                        "fallback hop",
                        "fallback hops",
                    )),
                MetricItem::new(
                    "Privacy Shield",
                    format!(
                        "{}/{}",
                        Format::thousands(snap.total_masked_details as u64),
                        Format::thousands(snap.total_restored_details as u64)
                    ),
                )
                .subtitle("Masked / restored locally"),
                MetricItem::new("Blocked", Format::thousands(snap.total_blocked as u64))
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
                    items: Vec<DoorRoutingEvent>,
                    cx: &mut Context<Self>|
         -> Option<Div> {
            if items.is_empty() {
                return None;
            }
            let count = items.len();
            let shared = Rc::new(items);
            let list = VirtualList::uniform(
                id,
                cx.entity(),
                (count, 54.0, 270.0),
                None,
                move |this, ix, _, cx| this.routing_flow_row(&shared[ix], false, cx),
                cx,
            );
            Some(
                UiSurface::col()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(UiSurface::heading_xs(format!(
                                "{title} ({})",
                                Format::thousands(count as u64)
                            )))
                            .child(StatusPill::privacy(badge, tone, cx)),
                    )
                    .child(list),
            )
        };
        let local_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Local)
            .cloned()
            .collect();
        let tor_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Tor)
            .cloned()
            .collect();
        let direct_evs: Vec<_> = snap
            .events
            .iter()
            .filter(|e| e.transport == DoorTransportKind::Direct)
            .cloned()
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
        let blocked_count = snap.blocked_events.len();
        let blocked_lane = (!snap.blocked_events.is_empty()).then(|| {
            let blocked_rc = Rc::new(snap.blocked_events);
            let list = VirtualList::uniform(
                "apps-routing-blocked-rows",
                cx.entity(),
                (blocked_count, 54.0, 270.0),
                None,
                move |this, ix, _, cx| this.routing_flow_row(&blocked_rc[ix], true, cx),
                cx,
            );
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
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(UiSurface::heading_xs(
                            "Blocked Lane — Stopped Before Leaving Device",
                        ))
                        .child(StatusPill::label(
                            format!("{} blocked", Format::thousands(blocked_count as u64)),
                            NoticeTone::ErrorRed,
                            cx,
                        )),
                )
                .child(list)
        });
        let scope = format!(
            "Bounded Door ring buffer: showing {} of {} retained events (cap: {}) · Click any row to open Privacy Inspector.",
            Format::thousands((snap.events.len() + blocked_count) as u64),
            Format::thousands(snap.retained_count as u64),
            Format::thousands(snap.retention_cap as u64)
        );
        UiSurface::scroll_pane("apps-routing-map-scroll")
            .child(
                UiSurface::col()
                    .gap_3()
                    .when(cloud_hidden, |col| {
                        col.child(PostureBanner::note(
                            NoticeTone::Neutral,
                            "Local only / Offline Session active",
                            "Cloud routes and provider cooldowns are hidden until you switch back to a cloud profile.",
                            cx,
                        ))
                    })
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
        let target_label = Format::end_truncate(
            if blocked {
                &ev.requested_provider
            } else {
                &ev.selected_provider
            },
            28,
        );
        let path_head = h_flex()
            .gap_1p5()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .child(UiSurface::heading_xs(Format::end_truncate(
                &ev.app_name,
                24,
            )))
            .child(div().flex_shrink_0().child(BrandMark::icon(
                if blocked {
                    LucideIcon::ShieldAlert
                } else {
                    LucideIcon::ArrowRight
                },
                12.0,
            )))
            .child(UiSurface::heading_xs(target_label));
        let right = h_flex()
            .gap_1p5()
            .items_center()
            .flex_shrink_0()
            .when(ev.masked_count > 0 && !blocked, |r| {
                r.child(StatusPill::label(
                    format!("{} masked", Format::thousands(ev.masked_count as u64)),
                    NoticeTone::InfoBlue,
                    cx,
                ))
            })
            .child(StatusPill::label(out_lbl, out_tone, cx))
            .child(
                UiSurface::quiet(
                    format!(
                        "{} ms · {}",
                        Format::thousands(ev.duration_ms),
                        ev.timestamp.format("%H:%M:%S")
                    ),
                    cx,
                )
                .font_features(ThemeTokens::tabular_nums()),
            );
        h_flex()
            .id(format!("routing-flow-{id}"))
            .w_full()
            .h(px(54.0))
            .justify_between()
            .items_center()
            .gap_2()
            .px_3()
            .overflow_hidden()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(format!(
                "Inspect {} -> {} ({out_lbl})",
                ev.app_name, ev.selected_provider
            ))
            .tab_index(0)
            .hover(|s| s.bg(cx.theme().accent))
            .focus_visible(|s| s.bg(cx.theme().accent).border_color(cx.theme().ring))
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
            .child(
                BrandMark::icon(LucideIcon::ChevronRight, 14.)
                    .text_color(cx.theme().muted_foreground),
            )
            .into_any_element()
    }
}
