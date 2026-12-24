//! Interactive Agent Home controls for optional Peer Bridge without exposing raw message bodies.
use cloak_desktop_service::domains::peer_bridge::{PeerBridgeSummary, PeerHandoffStatus as S};
use cloak_desktop_service::{AgentHomeOp, VerifiedAgentHomeOp};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, NoticeTone as Tone, Row, StatusPill, UiSurface};
use gpui_kit::*;

pub(super) fn render_section<V: 'static>(
    page: FormPageBuilder,
    summary: &PeerBridgeSummary,
    live_epoch: u64,
    (locked, can_mut, normal): (bool, bool, bool),
    (on_simple, on_verified): (
        impl Fn(AgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(VerifiedAgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
    ),
    cx: &mut Context<V>,
) -> FormPageBuilder {
    if !cfg!(feature = "pack-peer-bridge") || locked || !normal {
        return page;
    }
    let heading = if summary.items.len() < summary.total_count {
        format!(
            "Peer Bridge · {} of {}",
            summary.items.len(),
            summary.total_count
        )
    } else {
        "Peer Bridge".into()
    };
    let page = page.section_sub(
        "agent-home-peer-bridge",
        heading,
        "Choose which projects can share masked messages with local agents.",
        cx,
    );
    if let Some(error) = &summary.read_error {
        return page.row(Row::detail_badge(
            "Handoffs",
            error.clone(),
            "Unavailable",
            Tone::SecurityOrange,
            cx,
        ));
    }
    let mut rows: Vec<AnyElement> = summary
        .projects
        .iter()
        .enumerate()
        .map(|(ix, proj)| {
            let (badge, tone, lbl, btn_kind) = if proj.enabled {
                ("Enabled", Tone::LiveGreen, "Turn off", Btn::Ghost)
            } else {
                ("Off", Tone::Neutral, "Enable", Btn::Primary)
            };
            let op = AgentHomeOp::SetPeerProjectEnabled {
                project_root: proj.project_root.clone(),
                enabled: !proj.enabled,
            };
            let on_s = on_simple.clone();
            let right = UiSurface::row_wrap()
                .gap_1()
                .child(StatusPill::label(badge, tone, cx))
                .child(Btn::view(
                    format!("ah-peer-optin-{ix}"),
                    lbl,
                    btn_kind,
                    !can_mut,
                    move |t, cx| on_s(op.clone(), t, cx),
                    cx,
                ));
            Row::sub(
                format!("Project · {}", proj.project_name),
                if proj.enabled {
                    "Review each message unless a timed link is active."
                } else {
                    "Peer handoffs are off for this project."
                },
                right,
                cx,
            )
        })
        .collect();

    rows.extend(summary.items.iter().map(|item| {
        let status =
            if item.status == S::Pending && (live_epoch == 0 || item.policy_epoch != live_epoch) {
                S::Stale
            } else {
                item.status
            };
        let can_approve = status == S::Pending && item.project_enabled;
        let (badge, tone) = match status {
            S::Pending if !item.project_enabled => ("Project off", Tone::SecurityOrange),
            S::Pending => ("Pending", Tone::InfoBlue),
            S::Stale => ("Review expired", Tone::SecurityOrange),
            S::Held => ("Held", Tone::SecurityOrange),
            S::Unknown => ("Delivery unknown", Tone::SecurityOrange),
            S::Woken => ("Peer notified", Tone::LiveGreen),
            S::Stored => ("Stored", Tone::InfoBlue),
            S::Rejected => ("Rejected", Tone::Neutral),
        };
        let short = item.proposal_id.simple().to_string();
        let masked = Format::plural(item.masked_count, "item masked", "items masked");
        let sub = if status == S::Stale {
            format!("{} · {masked} · Request a new handoff.", item.project_name)
        } else if status == S::Pending && !item.project_enabled {
            format!(
                "{} · {masked} · Peer handoffs are off for this project.",
                item.project_name
            )
        } else {
            format!("{} · {masked}", item.project_name)
        };
        let mut right = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(badge, tone, cx));
        if can_approve {
            let op = VerifiedAgentHomeOp::ApprovePeerHandoff {
                proposal_id: item.proposal_id,
                expected_payload_sha256: item.payload_sha256.clone(),
                expected_policy_epoch: item.policy_epoch,
                route: item.peer_route.clone(),
            };
            let on_v = on_verified.clone();
            right = right.child(Btn::v_primary(
                format!("ah-peer-approve-{short}"),
                "Approve",
                !can_mut,
                move |t, cx| on_v(op.clone(), t, cx),
                cx,
            ));
        }
        if matches!(status, S::Pending | S::Stale) {
            let op = AgentHomeOp::RejectPeerHandoff {
                proposal_id: item.proposal_id,
            };
            let on_s = on_simple.clone();
            right = right.child(Btn::view(
                format!("ah-peer-decline-{short}"),
                "Decline",
                Btn::Danger,
                !can_mut,
                move |t, cx| on_s(op.clone(), t, cx),
                cx,
            ));
        }
        Row::sub(item.peer_route.clone(), sub, right, cx)
    }));

    page.empty_fallback("No opted-in projects or peer handoffs yet.")
        .rows(rows)
}
