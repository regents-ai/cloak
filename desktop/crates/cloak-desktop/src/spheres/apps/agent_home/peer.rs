//! Interactive Agent Home controls for optional Peer Bridge without exposing raw message bodies.
use super::{s_btn, v_btn};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::peer_bridge::{PeerBridgeSummary, PeerHandoffStatus as S};
use cloak_desktop_service::{AgentHomeOp, VerifiedAgentHomeOp};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, NoticeTone as Tone, Row, StatusPill, UiSurface};
use gpui_kit::*;

pub(super) fn render_section(
    page: FormPageBuilder,
    summary: &PeerBridgeSummary,
    locked: bool,
    can_mut: bool,
    normal: bool,
    cx: &mut Context<WorkspaceWindow>,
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
        "Projects start off. Enable a project here to review and approve masked peer handoffs.",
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
            let right = UiSurface::row_wrap()
                .gap_1()
                .child(StatusPill::label(badge, tone, cx))
                .child(s_btn(
                    format!("ah-peer-optin-{ix}"),
                    lbl,
                    btn_kind,
                    op,
                    can_mut,
                    cx,
                ));
            Row::sub(
                format!("Project · {}", proj.project_name),
                if proj.enabled {
                    "Masked peer handoffs allowed (each send still requires approval)."
                } else {
                    "Peer handoffs are off for this project."
                },
                right,
                cx,
            )
        })
        .collect();

    rows.extend(summary.items.iter().map(|item| {
        let (badge, tone) = match item.status {
            S::Pending => ("Pending", Tone::InfoBlue),
            S::Stale => ("Policy changed", Tone::SecurityOrange),
            S::Held => ("Held", Tone::SecurityOrange),
            S::Unknown => ("Delivery unknown", Tone::SecurityOrange),
            S::Woken => ("Peer notified", Tone::LiveGreen),
            S::Stored => ("Stored", Tone::InfoBlue),
            S::Rejected => ("Rejected", Tone::Neutral),
        };
        let short = item.proposal_id.simple().to_string();
        let masked = Format::plural(item.masked_count, "item masked", "items masked");
        let sub = if item.status == S::Stale {
            format!(
                "{} · {masked} · Epoch #{} is stale; stage a new handoff.",
                item.project_name, item.policy_epoch
            )
        } else {
            format!(
                "{} · {masked} · Epoch #{}",
                item.project_name, item.policy_epoch
            )
        };
        let mut right = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(badge, tone, cx));
        if item.status == S::Pending {
            let op = VerifiedAgentHomeOp::ApprovePeerHandoff {
                proposal_id: item.proposal_id,
                expected_payload_sha256: item.payload_sha256.clone(),
                expected_policy_epoch: item.policy_epoch,
                route: item.peer_route.clone(),
            };
            right = right.child(v_btn(
                format!("ah-peer-approve-{short}"),
                "Approve",
                op,
                can_mut,
                cx,
            ));
        }
        if matches!(item.status, S::Pending | S::Stale) {
            right = right.child(s_btn(
                format!("ah-peer-decline-{short}"),
                "Decline",
                Btn::Danger,
                AgentHomeOp::RejectPeerHandoff {
                    proposal_id: item.proposal_id,
                },
                can_mut,
                cx,
            ));
        }
        Row::sub(item.peer_route.clone(), sub, right, cx)
    }));

    page.empty_fallback("No opted-in projects or peer handoffs yet.")
        .rows(rows)
}
