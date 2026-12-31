//! Each retained request appears in one section, using its recorded outcome and transport.

use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::types::{
    DoorRoutingEvent, DoorRoutingMapSnapshot, DoorRoutingOutcome, DoorTransportKind,
    ProviderCooldownSnapshot, RoutingOutcomeKind,
};
use cloak_ui_kit::{
    BrandMark, EmptyState, Format, LucideIcon, MetricItem, MetricStrip, NoticeTone, PostureBanner,
    PrivacyBadgeTone, StatusPill, ThemeTokens, TierCooldown, UiSurface, VirtualList,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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
        snapshot: Option<DoorRoutingMapSnapshot>,
        cloud_hidden: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snap) = snapshot else {
            return PostureBanner::new(NoticeTone::Neutral, "Routing map unavailable")
                .body("Unlock Cloak or wait for Cloak Door to finish starting.")
                .render(cx)
                .into_any_element();
        };
        let count = snap.events.len();
        let hidden = snap.retained_count.saturating_sub(count);
        let (def_tr_lbl, _) = transport_badge(snap.default_transport);
        let mode_note = if snap.offline_session_enforced {
            "Offline Session · Local only"
        } else if snap.door_paused {
            "Connected Apps paused"
        } else if cloud_hidden {
            "Local only"
        } else if snap.smart_auto_failover {
            "Smart failover active"
        } else {
            "Pinned route"
        };
        let metrics = MetricStrip::render(
            [
                MetricItem::new(
                    "Default route",
                    if cloud_hidden && snap.default_transport != DoorTransportKind::Local {
                        "Hidden".into()
                    } else {
                        snap.default_provider
                    },
                )
                .subtitle(if cloud_hidden {
                    mode_note.to_string()
                } else {
                    format!("{def_tr_lbl} · {mode_note}")
                })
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
                    .subtitle("Requests stopped by Cloak"),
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
            let list = VirtualList::uniform(
                id,
                cx.entity(),
                (count, 54.0, 270.0),
                None,
                move |this, ix, _, cx| this.routing_flow_row(&items[ix], compact, cx),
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
        let (mut local_evs, mut tor_evs, mut direct_evs, mut blocked) =
            (vec![], vec![], vec![], vec![]);
        // A blocked request has a planned transport, but belongs in the blocked list only.
        for event in snap.events {
            if event.outcome == DoorRoutingOutcome::Blocked {
                blocked.push(event);
                continue;
            }
            match event.transport {
                DoorTransportKind::Local => local_evs.push(event),
                DoorTransportKind::Tor => tor_evs.push(event),
                DoorTransportKind::Direct => direct_evs.push(event),
            }
        }
        let mut lanes = UiSurface::col().gap_3();
        for item in [
            lane(
                "apps-routing-lane-local",
                "Local",
                "On this device",
                PrivacyBadgeTone::LocalOnly,
                local_evs,
                cx,
            ),
            lane(
                "apps-routing-lane-tor",
                "Anonymous cloud",
                "Tor",
                PrivacyBadgeTone::AnonymousTor,
                tor_evs,
                cx,
            ),
            lane(
                "apps-routing-lane-direct",
                "Private cloud",
                "Direct HTTPS",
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
        if count == 0 {
            lanes = lanes.child(
                EmptyState::new(
                    "apps-routing-map-empty",
                    "No requests to show",
                    "Requests from connected apps appear here.",
                )
                .render(cx),
            );
        }
        let blocked_count = blocked.len();
        let blocked_lane = (blocked_count > 0).then(|| {
            let list = VirtualList::uniform(
                "apps-routing-blocked-rows",
                cx.entity(),
                (blocked_count, 54.0, 270.0),
                None,
                move |this, ix, _, cx| this.routing_flow_row(&blocked[ix], compact, cx),
                cx,
            );
            UiSurface::col()
                .id("apps-routing-lane-blocked")
                .p_3()
                .gap_2()
                .rounded(px(ThemeTokens::RADIUS_CARD))
                .border_1()
                .border_color(NoticeTone::ErrorRed.border_color(cx))
                .child(UiSurface::heading_xs(format!(
                    "Blocked requests ({})",
                    Format::thousands(blocked_count as u64)
                )))
                .child(list)
        });
        let scope = if hidden > 0 {
            format!(
                "Showing {} of {} recent requests",
                Format::thousands(count as u64),
                Format::thousands(snap.retained_count as u64)
            )
        } else {
            Format::plural(count, "recent request", "recent requests")
        };
        UiSurface::scroll_pane("apps-routing-map-scroll")
            .child(
                UiSurface::col()
                    .gap_3()
                    .when(cloud_hidden, |col| {
                        col.child(PostureBanner::note(
                            NoticeTone::Neutral,
                            if snap.offline_session_enforced {
                                "Offline session"
                            } else {
                                "Local only"
                            },
                            if hidden > 0 {
                                "Totals include earlier cloud requests. Their routes are hidden."
                            } else {
                                "Cloud routes are hidden in this mode."
                            },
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
                    .when(count > 0, |col| {
                        col.child(UiSurface::quiet(
                            format!("{scope} · Select a request for details."),
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    fn routing_flow_row(
        &self,
        ev: &DoorRoutingEvent,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = ev.id;
        let blocked = ev.outcome == DoorRoutingOutcome::Blocked;
        let (out_lbl, out_tone) = outcome_badge(ev.outcome, ev.masked_count);
        let fallback = ev.requested_route != ev.selected_route;
        let mut sub_parts = Vec::new();
        if let Some(m) = ev.model.as_deref() {
            sub_parts.push(Format::middle_truncate(
                &cloak_core::redact_diagnostic_text(m),
                30,
            ));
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
                sub_parts.push(format!("Detected {}", ev.blocked_secret_kinds.join(", ")));
            } else if !ev.summary.is_empty() {
                sub_parts.push(Format::end_truncate(&ev.summary, 64));
            }
        } else if let Some(reason) = ev.fallback_reason.as_deref() {
            sub_parts.push(Format::end_truncate(reason, 48));
        }
        let target = if blocked {
            &ev.requested_provider
        } else {
            &ev.selected_provider
        };
        let target_label = Format::end_truncate(target, 28);
        let path_head = h_flex()
            .gap_1p5()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .child(
                UiSurface::heading_xs(ev.app_name.clone())
                    .min_w_0()
                    .truncate(),
            )
            .when(!compact, |head| {
                head.child(div().flex_shrink_0().child(BrandMark::icon(
                    if blocked {
                        LucideIcon::ShieldAlert
                    } else {
                        LucideIcon::ArrowRight
                    },
                    12.0,
                )))
                .child(UiSurface::heading_xs(target_label.clone()).flex_shrink_0())
            });
        let right = h_flex()
            .gap_1p5()
            .items_center()
            .flex_shrink_0()
            .when(!compact && ev.masked_count > 0 && !blocked, |r| {
                r.child(StatusPill::label(
                    format!("{} masked", Format::thousands(ev.masked_count as u64)),
                    NoticeTone::InfoBlue,
                    cx,
                ))
            })
            .child(StatusPill::label(out_lbl, out_tone, cx))
            .when(!compact, |r| {
                r.child(
                    UiSurface::quiet(
                        format!(
                            "{} ms · {}",
                            Format::thousands(ev.duration_ms),
                            ev.timestamp.format("%H:%M:%S")
                        ),
                        cx,
                    )
                    .font_features(ThemeTokens::tabular_nums()),
                )
            });
        let sub = if compact {
            target_label
        } else {
            sub_parts.join(" · ")
        };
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
                "Inspect {} · {target} · {out_lbl} · {} UTC",
                ev.app_name,
                ev.timestamp.format("%H:%M:%S")
            ))
            .tab_index(0)
            .hover(|s| s.bg(cx.theme().accent))
            .focus_visible(|s| s.bg(cx.theme().accent).border_color(cx.theme().ring))
            .on_click(cx.listener(move |t, _, w, cx| t.inspect_door_request(id, w, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(path_head)
                    .when(!sub.is_empty(), |c| {
                        c.child(UiSurface::quiet_trunc(sub, cx))
                    }),
            )
            .child(right)
            .test_support()
            .into_any_element()
    }
}
