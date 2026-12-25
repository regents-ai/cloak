//! Interactive Agent Home controls for optional Peer Bridge (masked peer handoffs
//! plus governed local Gemini CLI `agy` subagents) without exposing raw prompt bodies.
use cloak_desktop_service::domains::peer_bridge::{
    PeerBridgeSummary, PeerHandoffStatus as S, PeerSpawnStatus as Sp,
};
use cloak_desktop_service::{AgentHomeOp, VerifiedAgentHomeOp};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, NoticeTone as Tone, Row, StatusPill, UiSurface};
use gpui_kit::*;

fn format_elapsed(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M tok", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k tok", tokens as f64 / 1_000.0)
    } else {
        format!("{tokens} tok")
    }
}

pub(super) fn render_section<V: 'static>(
    page: FormPageBuilder,
    summary: &PeerBridgeSummary,
    live_epoch: u64,
    (locked, can_mut, normal, cloud_online): (bool, bool, bool, bool),
    (on_simple, on_verified, on_copy_prompt): (
        impl Fn(AgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(VerifiedAgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(String, &mut V, &mut Context<V>) + Clone + 'static,
    ),
    cx: &mut Context<V>,
) -> FormPageBuilder {
    if !cfg!(feature = "pack-peer-bridge") || locked || !normal {
        return page;
    }
    let heading = if summary.active_worker_count > 0 {
        format!(
            "Peer Bridge · {} of {} CLI workers active",
            summary.active_worker_count, summary.max_concurrent_workers
        )
    } else if summary.items.len() < summary.total_count {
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
        "Share masked messages with local agents and run sandboxed Gemini CLI subagents.",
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

    let mut rows: Vec<AnyElement> = Vec::new();

    // Gemini CLI (`agy`) quota, tier guidance, Astra prompt copy, and global stop.
    {
        let mut right = UiSurface::row_wrap().gap_1();
        if !summary.agy_installed {
            right = right.child(StatusPill::label("Not installed", Tone::Neutral, cx));
        } else {
            if let Some(w) = summary.agy_weekly_pct {
                let tone = if w <= 15 {
                    Tone::SecurityOrange
                } else {
                    Tone::LiveGreen
                };
                right = right.child(StatusPill::label(format!("Weekly {w}%"), tone, cx));
            }
            if let Some(h) = summary.agy_five_hour_pct {
                let tone = if h <= 15 {
                    Tone::SecurityOrange
                } else {
                    Tone::InfoBlue
                };
                right = right.child(StatusPill::label(format!("5h {h}%"), tone, cx));
            }
            if summary.agy_weekly_pct.is_none() && summary.agy_five_hour_pct.is_none() {
                right = right.child(StatusPill::label("Installed", Tone::LiveGreen, cx));
            }
            if summary.active_worker_count > 0 {
                right = right.child(StatusPill::label(
                    format!(
                        "{}/{} running",
                        summary.active_worker_count, summary.max_concurrent_workers
                    ),
                    Tone::InfoBlue,
                    cx,
                ));
            }
            let on_ref = on_simple.clone();
            right = right.child(Btn::view(
                "ah-peer-agy-refresh",
                "Refresh quota",
                Btn::Ghost,
                !can_mut || !cloud_online,
                move |t, cx| on_ref(AgentHomeOp::RefreshPeerCliUsage, t, cx),
                cx,
            ));
        }
        if !summary.astra_gemini_prompt.is_empty() {
            let prompt = summary.astra_gemini_prompt.clone();
            let on_cp = on_copy_prompt.clone();
            right = right.child(Btn::view(
                "ah-peer-copy-astra-prompt",
                "Copy Astra prompt",
                Btn::Ghost,
                false,
                move |t, cx| on_cp(prompt.clone(), t, cx),
                cx,
            ));
        }
        if summary.active_worker_count > 0 {
            let on_stop_all = on_simple.clone();
            right = right.child(Btn::view(
                "ah-peer-stop-all-workers",
                "Stop all",
                Btn::Danger,
                !can_mut,
                move |t, cx| on_stop_all(AgentHomeOp::StopAllPeerWorkers, t, cx),
                cx,
            ));
        }
        let sub = if !summary.agy_installed {
            "Install `agy` to let Astra delegate sandboxed Gemini subagents through Cloak.".into()
        } else if let Some(ref err) = summary.agy_quota_error {
            err.clone()
        } else if !cloud_online {
            "Switch to Normal Web (online) to check Gemini quota or launch Gemini CLI workers."
                .into()
        } else if !summary.agy_advisory.is_empty() {
            summary.agy_advisory.clone()
        } else {
            format!(
                "Tiers · Deep: {} · Standard: {} · Fast: {}",
                summary.agy_tier_deep, summary.agy_tier_standard, summary.agy_tier_fast
            )
        };
        rows.push(Row::sub("Gemini CLI (agy)", sub, right, cx));
    }

    // Per-project Peer Bridge opt-in + optional 4h PolicyEpoch-pinned Gemini CLI link.
    rows.extend(summary.projects.iter().enumerate().map(|(ix, proj)| {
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
        let mut right = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(badge, tone, cx));
        if proj.enabled && summary.agy_installed {
            if proj.cli_agy_linked
                && let Some(link_id) = proj.cli_agy_link_id
            {
                let link_lbl = proj
                    .cli_agy_expires_label
                    .as_deref()
                    .map_or_else(|| "Gemini linked".into(), |t| format!("Gemini · {t}"));
                let revoke_op = AgentHomeOp::RevokePeerCliLink {
                    project_root: proj.project_root.clone(),
                    link_id,
                };
                let on_rev = on_simple.clone();
                right = right
                    .child(StatusPill::label(link_lbl, Tone::InfoBlue, cx))
                    .child(Btn::view(
                        format!("ah-peer-cli-revoke-{ix}"),
                        "Revoke",
                        Btn::Ghost,
                        !can_mut,
                        move |t, cx| on_rev(revoke_op.clone(), t, cx),
                        cx,
                    ));
            } else if cloud_online && live_epoch > 0 {
                let grant_op = VerifiedAgentHomeOp::GrantPeerCliLink {
                    project_root: proj.project_root.clone(),
                    expected_policy_epoch: live_epoch,
                    project_name: proj.project_name.clone(),
                };
                let on_v = on_verified.clone();
                right = right.child(Btn::view(
                    format!("ah-peer-cli-link-{ix}"),
                    "Allow Gemini (4h)",
                    Btn::Ghost,
                    !can_mut,
                    move |t, cx| on_v(grant_op.clone(), t, cx),
                    cx,
                ));
            }
        }
        right = right.child(Btn::view(
            format!("ah-peer-optin-{ix}"),
            lbl,
            btn_kind,
            !can_mut,
            move |t, cx| on_s(op.clone(), t, cx),
            cx,
        ));
        let sub = if !proj.enabled {
            "Peer handoffs and CLI subagents are off for this project."
        } else if proj.cli_agy_linked {
            "Sandboxed Gemini CLI subagents allowed for this session posture; stops on lock or mode change."
        } else {
            "Review each message or CLI subagent request before it runs."
        };
        Row::sub(format!("Project · {}", proj.project_name), sub, right, cx)
    }));

    // Live and recent governed CLI subagent workers.
    rows.extend(summary.workers.iter().map(|w| {
        let short = w.worker_id.simple().to_string();
        let tone = if w.active {
            Tone::InfoBlue
        } else if w.quota_exhausted || w.state_label == "Failed" || w.state_label == "Timed out" {
            Tone::SecurityOrange
        } else if w.state_label == "Completed" {
            Tone::LiveGreen
        } else {
            Tone::Neutral
        };
        let mut parts = vec![
            w.project_name.clone(),
            w.model.clone(),
            w.access_label.clone(),
            format_elapsed(w.elapsed_secs),
        ];
        if let Some(ref step) = w.active_step {
            parts.push(step.clone());
        }
        if w.total_tokens > 0 {
            parts.push(format_tokens(w.total_tokens));
        }
        if let Some(ref err) = w.error_summary {
            parts.push(err.clone());
        }
        let mut right =
            UiSurface::row_wrap()
                .gap_1()
                .child(StatusPill::label(w.state_label.clone(), tone, cx));
        if w.active {
            let stop_op = AgentHomeOp::StopPeerWorker {
                worker_id: w.worker_id,
            };
            let on_s = on_simple.clone();
            right = right.child(Btn::view(
                format!("ah-peer-worker-stop-{short}"),
                "Stop",
                Btn::Danger,
                !can_mut,
                move |t, cx| on_s(stop_op.clone(), t, cx),
                cx,
            ));
        }
        Row::sub(
            format!("Subagent · {}", w.title),
            parts.join(" · "),
            right,
            cx,
        )
    }));

    // Staged CLI subagent spawn proposals awaiting 1-click owner approval.
    rows.extend(summary.spawn_proposals.iter().map(|item| {
        let status =
            if item.status == Sp::Pending && (live_epoch == 0 || item.policy_epoch != live_epoch) {
                Sp::Stale
            } else {
                item.status
            };
        let can_approve = status == Sp::Pending && item.project_enabled && cloud_online;
        let (badge, tone) = match status {
            Sp::Pending if !item.project_enabled => ("Project off", Tone::SecurityOrange),
            Sp::Pending if !cloud_online => ("Cloud off", Tone::SecurityOrange),
            Sp::Pending => ("Pending", Tone::InfoBlue),
            Sp::Stale => ("Review expired", Tone::SecurityOrange),
            Sp::Spawned => ("Started", Tone::LiveGreen),
            Sp::Failed => ("Failed", Tone::SecurityOrange),
            Sp::Rejected => ("Declined", Tone::Neutral),
        };
        let short = item.proposal_id.simple().to_string();
        let masked = Format::plural(item.masked_count, "item masked", "items masked");
        let sub = format!(
            "{} · {} · {} · {} · {masked}",
            item.project_name, item.caller_label, item.model, item.access_label
        );
        let mut right = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(badge, tone, cx));
        if can_approve {
            let op = VerifiedAgentHomeOp::ApprovePeerSpawn {
                proposal_id: item.proposal_id,
                expected_payload_sha256: item.payload_sha256.clone(),
                expected_policy_epoch: item.policy_epoch,
                title: item.title.clone(),
            };
            let on_v = on_verified.clone();
            right = right.child(Btn::v_primary(
                format!("ah-peer-spawn-approve-{short}"),
                "Approve",
                !can_mut,
                move |t, cx| on_v(op.clone(), t, cx),
                cx,
            ));
        }
        if matches!(status, Sp::Pending | Sp::Stale) {
            let op = AgentHomeOp::RejectPeerSpawn {
                proposal_id: item.proposal_id,
            };
            let on_s = on_simple.clone();
            right = right.child(Btn::view(
                format!("ah-peer-spawn-decline-{short}"),
                "Decline",
                Btn::Danger,
                !can_mut,
                move |t, cx| on_s(op.clone(), t, cx),
                cx,
            ));
        }
        Row::sub(format!("CLI request · {}", item.title), sub, right, cx)
    }));

    // Existing Peer Handoff proposals.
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
