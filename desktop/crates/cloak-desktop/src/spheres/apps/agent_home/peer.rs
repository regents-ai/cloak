//! Show local peer handoffs without copying the message contents into the inbox.
use cloak_desktop_service::domains::peer_bridge::{PeerBridgeSummary, PeerHandoffStatus as S};
use cloak_ui_kit::{FormPageBuilder, Format, NoticeTone as Tone, Row};
use gpui_kit::App;

pub(super) fn render_section(
    page: FormPageBuilder,
    summary: &PeerBridgeSummary,
    locked: bool,
    normal: bool,
    cx: &App,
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
    let page = page.section("agent-home-peer-bridge", heading, cx);
    if let Some(error) = &summary.read_error {
        return page.row(Row::detail_badge(
            "Handoffs",
            error.clone(),
            "Unavailable",
            Tone::SecurityOrange,
            cx,
        ));
    }
    page.empty_fallback("No peer handoffs yet.")
        .rows(summary.items.iter().map(|item| {
            let (badge, tone) = match item.status {
                S::Pending => ("Pending", Tone::InfoBlue),
                S::Stale => ("Policy changed", Tone::SecurityOrange),
                S::Held => ("Held", Tone::SecurityOrange),
                S::Unknown => ("Delivery unknown", Tone::SecurityOrange),
                S::Woken => ("Peer notified", Tone::LiveGreen),
                S::Stored => ("Stored", Tone::InfoBlue),
                S::Rejected => ("Rejected", Tone::Neutral),
            };
            let masked = Format::plural(item.masked_count, "item masked", "items masked");
            Row::detail_badge(
                item.peer_route.clone(),
                format!("{} · {masked}", item.project_name),
                badge,
                tone,
                cx,
            )
        }))
}
