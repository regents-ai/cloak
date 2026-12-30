//! Interactive Agent Home controls for optional Peer Bridge (masked peer handoffs
//! plus governed local Gemini CLI `agy` subagents) without exposing raw prompt bodies.
use super::patch::{PeerPatchState, render_peer_patch_review};
use cloak_desktop_service::domains::peer_bridge::{
    PeerBridgeSummary, PeerCliWorkerSummary, PeerHandoffStatus as S, PeerSpawnStatus as Sp,
};
use cloak_desktop_service::{AgentHomeOp, VerifiedAgentHomeOp};
use cloak_ui_kit::{
    BrandMark, Btn, FormPageBuilder, Format, LucideIcon, NoticeTone as Tone, Row, StatusPill,
    ThemeTokens, UiSurface,
};
use gpui_kit::component::{Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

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
    (peer_patch, live_epoch, selected): (&PeerPatchState, u64, Option<Uuid>),
    (locked, can_mut, normal, cloud_online): (bool, bool, bool, bool),
    (on_simple, on_verified, on_copy_prompt, on_review, on_setup): (
        impl Fn(AgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(VerifiedAgentHomeOp, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(String, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(Option<Uuid>, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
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
            right = right.child(Btn::v_win_act(
                "ah-peer-agy-setup",
                "Set up Gemini",
                Btn::Primary,
                on_setup,
                cx,
            ));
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
            "Install Antigravity CLI to run Gemini subagents.".into()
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
        rows.push(Row::sub("Gemini subagents", sub, right, cx));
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
        if let Some(seq) = w.bus_seq {
            parts.push(format!("Bus #{seq}"));
        }
        if let Some(ref wt_lbl) = w.worktree_status_label {
            if w.worktree_changed_files > 0 {
                parts.push(format!(
                    "{wt_lbl} ({})",
                    Format::plural(w.worktree_changed_files, "file", "files")
                ));
            } else {
                parts.push(wt_lbl.clone());
            }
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
        let active_review = peer_patch
            .review
            .as_ref()
            .filter(|r| w.worktree_can_apply && r.matches_worker(w));
        let is_loading = w.worktree_can_apply && peer_patch.loading == Some(w.worker_id);
        if w.worktree_can_apply && active_review.is_none() {
            let on_r = on_review.clone();
            let id = w.worker_id;
            right = right.child(Btn::view(
                format!("ah-peer-worker-review-{short}"),
                Format::pick(is_loading, "Loading…", "Review"),
                Btn::Primary,
                !can_mut || is_loading,
                move |t, cx| on_r(Some(id), t, cx),
                cx,
            ));
        }
        if w.worktree_can_discard {
            let worker_id = w.worker_id;
            let title = format!("Discard changes from “{}”?", w.title);
            let on_s = on_simple.clone();
            right = right.child(Btn::of(
                format!("ah-peer-worker-discard-{short}"),
                "Discard…",
                Btn::Ghost,
                !can_mut || is_loading,
                cx.listener(move |_, _, window, cx| {
                    let prompt = window.prompt(
                        PromptLevel::Warning,
                        &title,
                        Some(
                            "Only the isolated copy will be deleted. Your project stays unchanged.",
                        ),
                        &["Keep", "Discard"],
                        cx,
                    );
                    let discard = on_s.clone();
                    cx.spawn(async move |weak, cx| {
                        if matches!(prompt.await, Ok(1)) {
                            let _ = weak.update(cx, |t, cx| {
                                discard(AgentHomeOp::DiscardPeerWorkerWorktree { worker_id }, t, cx)
                            });
                        }
                    })
                    .detach();
                }),
            ));
        }
        let row = Row::sub(
            format!("Subagent · {}", w.title),
            parts.join(" · "),
            right,
            cx,
        );
        let has_stat = w
            .worktree_diff_stat
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if has_stat || active_review.is_some() {
            let mut col = v_flex().gap_1().child(row);
            if active_review.is_none()
                && let Some(ref stat) = w.worktree_diff_stat
                && !stat.trim().is_empty()
            {
                col = col.child(
                    UiSurface::sub(cx)
                        .id(format!("ah-peer-worker-diff-{short}"))
                        .children(
                            stat.lines()
                                .take(8)
                                .map(|line| UiSurface::quiet(line.to_owned(), cx)),
                        ),
                );
            }
            if let Some(review) = active_review {
                col = col.child(UiSurface::padded(render_peer_patch_review(
                    review,
                    can_mut,
                    on_review.clone(),
                    on_verified.clone(),
                    cx,
                )));
            }
            col.into_any_element()
        } else {
            row
        }
    }));

    // Staged CLI subagent spawn proposals awaiting 1-click owner approval.
    let mut request = |id, row| {
        if selected == Some(id) {
            rows.insert(0, row);
        } else {
            rows.push(row);
        }
    };
    for item in &summary.spawn_proposals {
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
            Sp::Pending if selected == Some(item.proposal_id) => ("From chat", Tone::InfoBlue),
            Sp::Pending => ("Pending", Tone::InfoBlue),
            Sp::Stale => ("Review expired", Tone::SecurityOrange),
            Sp::Spawned => ("Started", Tone::LiveGreen),
            Sp::Failed => ("Failed", Tone::SecurityOrange),
            Sp::Rejected => ("Declined", Tone::Neutral),
        };
        let short = item.proposal_id.simple().to_string();
        let masked = Format::plural(item.masked_count, "item masked", "items masked");
        let access_desc = if item.isolated_worktree {
            format!("{} (isolated worktree)", item.access_label)
        } else {
            item.access_label.clone()
        };
        let sub = format!(
            "{} · {} · {} · {} · {masked}",
            item.project_name, item.caller_label, item.model, access_desc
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
        request(
            item.proposal_id,
            Row::sub(format!("CLI request · {}", item.title), sub, right, cx),
        );
    }

    // Existing Peer Handoff proposals.
    for item in &summary.items {
        let status =
            if item.status == S::Pending && (live_epoch == 0 || item.policy_epoch != live_epoch) {
                S::Stale
            } else {
                item.status
            };
        let can_approve = status == S::Pending && item.project_enabled;
        let (badge, tone) = match status {
            S::Pending if !item.project_enabled => ("Project off", Tone::SecurityOrange),
            S::Pending if selected == Some(item.proposal_id) => ("From chat", Tone::InfoBlue),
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
        request(
            item.proposal_id,
            Row::sub(item.peer_route.clone(), sub, right, cx),
        );
    }

    page.empty_fallback("No opted-in projects or peer handoffs yet.")
        .rows(rows)
}

/// Compact live CLI subagent monitor for the top-bar Crown popover.
pub(super) fn render_crown_cli_workers<V: 'static>(
    workers: &[PeerCliWorkerSummary],
    active_count: usize,
    on_stop: impl Fn(Uuid, &mut V, &mut Context<V>) + Clone + 'static,
    on_stop_all: impl Fn(&mut V, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if !cfg!(feature = "pack-peer-bridge") || workers.is_empty() {
        return None;
    }
    let theme = ThemeTokens::of(cx);
    let total_tokens: u64 = workers.iter().map(|w| w.total_tokens).sum();
    let heading = h_flex()
        .items_center()
        .gap_2()
        .child(UiSurface::heading_xs(Format::plural(
            workers.len(),
            "CLI subagent",
            "CLI subagents",
        )))
        .when(active_count > 0, |bar| {
            bar.when(!cx.reduce_motion(), |bar| {
                bar.child(Spinner::new().xsmall())
            })
            .child(StatusPill::label(
                format!("{active_count} active"),
                Tone::InfoBlue,
                cx,
            ))
        })
        .when(total_tokens > 0, |bar| {
            bar.child(
                UiSurface::quiet(format_tokens(total_tokens), cx)
                    .font_features(ThemeTokens::tabular_nums()),
            )
        })
        .child(div().flex_1())
        .when(active_count > 0, |bar| {
            let stop_all = on_stop_all.clone();
            bar.child(Btn::view(
                "crown-cli-stop-all",
                Format::pick(active_count == 1, "Stop", "Stop all"),
                Btn::Danger,
                false,
                move |t, cx| stop_all(t, cx),
                cx,
            ))
        });

    let rows = workers.iter().take(6).map(|w| {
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
        let mut meta = vec![w.model.clone(), format_elapsed(w.elapsed_secs)];
        if let Some(ref step) = w.active_step {
            meta.push(step.clone());
        } else if w.worktree_changed_files > 0 && w.worktree_can_apply {
            meta.push(format!(
                "Diff ready ({})",
                Format::plural(w.worktree_changed_files, "file", "files")
            ));
        }
        let wid = w.worker_id;
        let stop_one = on_stop.clone();
        h_flex()
            .id(format!("crown-cli-worker-{short}"))
            .items_center()
            .gap_2()
            .min_w_0()
            .py_1()
            .px_2()
            .rounded(px(7.))
            .bg(theme.control_surface)
            .child(BrandMark::icon(LucideIcon::Terminal, 13.).text_color(theme.muted_fg))
            .child(
                UiSurface::heading_xs(w.title.clone())
                    .min_w_0()
                    .max_w(px(190.))
                    .truncate(),
            )
            .child(
                UiSurface::quiet(meta.join(" · "), cx)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_features(ThemeTokens::tabular_nums()),
            )
            .child(StatusPill::label(w.state_label.clone(), tone, cx))
            .when(w.active, |row| {
                row.child(Btn::view(
                    format!("crown-cli-stop-{short}"),
                    "Stop",
                    Btn::Ghost,
                    false,
                    move |t, cx| stop_one(wid, t, cx),
                    cx,
                ))
            })
    });

    Some(
        v_flex()
            .id("crown-cli-workers-panel")
            .w_full()
            .min_w_0()
            .gap_1p5()
            .pt_2()
            .border_t_1()
            .border_color(theme.divider)
            .child(heading)
            .children(rows)
            .into_any_element(),
    )
}
