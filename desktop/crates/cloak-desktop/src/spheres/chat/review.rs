//! Review Card, Isolated Linux Guest Check comparison, & Uncertain Recovery (`PRD §1.2, §4.1, §8, §9`).
//! Plain-language summary, per-file checkboxes, before/after & `Diff` viewer, isolated Linux checks
//! (zero host-shell fallback, NEVER green unless real Linux guest exited 0), and stale-edit recovery.

use super::state::{ChatUiState, banner, inset_box};
use super::{ChatCtx, ChatViewCtx};
use crate::runtime_packs::pack_supported_on_host;
use crate::spheres::local::local_ui_entity;
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    CheckOutcome, CheckReceipt, CheckRecipe, CheckReport, current_host_has_execution_backend,
    current_host_supports_isolated_checks, format_command_line, is_javascript,
};
use cloak_desktop_service::domains::workspace_agent::project_commit::{
    FileDiskState, FileRecoveryStatus, ReviewState,
};
use cloak_desktop_service::{
    AgentRunState, ConversationThread, GuestCheckState, ProjectGrant, StagedFileEdit,
    StagedFileStatus, StagedPatch, compute_check_binding, is_check_report_stale,
};
use cloak_ui_kit::{ActionBar, Btn, Format, NoticeTone, PostureBanner, SectionTabs, UiSurface};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    diff::{Diff, DiffMode},
    h_flex,
    input::InputState,
    text::TextView,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

const STALE_TITLE: &str = "Previous check · Selection, options, files or access changed";
const STALE_WHY: &str = "no longer matches the current selection, disk files, or folder access.";

fn ui_toggle(
    ui: &Entity<ChatUiState>,
    id: impl Into<ElementId>,
    lbl: &'static str,
    f: impl Fn(&mut ChatUiState) + 'static,
) -> gpui_kit::component::button::Button {
    let ui = ui.clone();
    Btn::ghost(id, lbl, move |_, _, cx| {
        ui.update(cx, |s, cx| {
            f(s);
            cx.notify();
        })
    })
}

fn review_status_banner(
    t: &ConversationThread,
    p: &StagedPatch,
    (sel, conflict, pend, undo): (usize, bool, bool, bool),
    cx: &App,
) -> Div {
    let fl = |n| Format::plural(n, "file", "files");
    let (tone, title, detail) = match (&t.run_state, &t.review_state) {
        (_, Some(ReviewState::Undone)) if !pend && !conflict => (
            NoticeTone::LiveGreen,
            "Changes undone",
            "Original files restored and verified.".into(),
        ),
        (AgentRunState::Verified { summary }, Some(ReviewState::Saved)) => (
            NoticeTone::LiveGreen,
            "Saved & verified on disk",
            summary.clone(),
        ),
        (AgentRunState::NeedsReview { reason }, _) => {
            (NoticeTone::SecurityOrange, "Needs review", reason.clone())
        }
        (_, Some(ReviewState::Conflict(r))) => (
            NoticeTone::SecurityOrange,
            Format::pick(
                undo,
                "Change interrupted — earlier saved files still have Undo",
                "Change interrupted — review before retrying",
            ),
            r.clone(),
        ),
        _ if conflict => (
            NoticeTone::SecurityOrange,
            Format::pick(
                undo,
                "File changed externally — earlier saved files still have Undo",
                "File changed externally — nothing was saved",
            ),
            "Refresh the review to see the latest files.".into(),
        ),
        _ if undo && pend => (
            NoticeTone::InfoBlue,
            "Partial save active — review remaining changes",
            format!("{} saved · {} selected", fl(p.undo_records.len()), fl(sel)),
        ),
        _ if undo => (
            NoticeTone::LiveGreen,
            "Saved & verified on disk",
            format!(
                "{} saved (Undo available) · no pending edits remain.",
                fl(p.undo_records.len())
            ),
        ),
        _ => (
            NoticeTone::Neutral,
            "Review changes",
            format!("{} selected · Nothing saved yet", fl(sel)),
        ),
    };
    PostureBanner::note(tone, title, detail, cx)
}

fn render_review_project_line(
    grant: &ProjectGrant,
    vc: &ChatViewCtx<'_>,
    w: &Window,
    cx: &App,
) -> Stateful<Div> {
    let st = vc.ui.read(cx);
    let focus = st.review_project_focus.clone();
    let full_path = grant.root_path.display().to_string();
    let focused = focus.is_focused(w);
    let show_path = st.s.show_review_project_path;
    let display_name = Format::middle_truncate(&grant.name, if vc.tight { 15 } else { 26 });
    let ui_click = vc.ui.clone();
    let focus_click = focus.clone();
    let a11y = format!("Project: {}. Path: {}", grant.name, full_path);
    let tok = cloak_ui_kit::ThemeTokens::of(cx);
    let row_btn = Btn::interactive("chat-review-project-btn", move |_, w, cx| {
        w.focus(&focus_click, cx);
        ui_click.update(cx, |u, cx| {
            u.s.show_review_project_path = !u.s.show_review_project_path;
            cx.notify();
        });
    })
    .ghost()
    .xsmall()
    .w_full()
    .track_focus(&focus)
    .tooltip(full_path.clone())
    .accessibility_label(a11y)
    .aria_expanded(show_path)
    .child(
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .child(UiSurface::quiet("Project", cx).flex_shrink_0())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(display_name),
            ),
    );
    v_flex()
        .id("chat-review-project-line")
        .w_full()
        .min_w_0()
        .gap_1()
        .px_1p5()
        .py_1()
        .rounded(px(cloak_ui_kit::ThemeTokens::RADIUS_INPUT))
        .bg(tok.canvas)
        .border_1()
        .border_color(if focused {
            cx.theme().primary
        } else {
            tok.border_subtle
        })
        .child(row_btn)
        .when(show_path, |el| {
            el.child(UiSurface::selectable_mono(
                "chat-review-project-path",
                full_path,
                cx,
            ))
        })
}

pub(crate) fn render_review_card(
    t: &Arc<ConversationThread>,
    p: &StagedPatch,
    g: Option<&ProjectGrant>,
    vc: &ChatViewCtx<'_>,
    w: &Window,
    cx: &App,
) -> Stateful<Div> {
    let (ui, ctx, st) = (vc.ui, vc.ctx(), vc.ui.read(cx));
    let (show_exact, ba_path) = (st.s.show_exact_diff, st.s.before_after_path.as_deref());
    let sel = p.selected_count();
    let has = |s| p.edits.iter().any(|e| e.status == s);
    let (conflict, pend, undo) = (
        has(StagedFileStatus::ConflictStale),
        has(StagedFileStatus::Pending),
        !p.undo_records.is_empty(),
    );
    let again = !p.preferences_revoked()
        && (conflict
            || matches!(t.run_state, AgentRunState::NeedsReview { .. })
            || matches!(t.review_state, Some(ReviewState::Conflict(_)))
            || (pend && p.approval_binding.is_none()));
    let finished = !pend
        && !conflict
        && !again
        && matches!(
            t.review_state,
            Some(ReviewState::Saved | ReviewState::Undone)
        );
    let sources = if p.citations.is_empty() {
        "Sources: Granted project files".into()
    } else {
        let joined: Vec<_> = p
            .citations
            .iter()
            .map(|c| Format::middle_truncate(c, 36))
            .collect();
        format!("Sources: {}", joined.join(" · "))
    };
    let toggle = ui_toggle(
        ui,
        "chat-review-toggle-exact-diff",
        Format::pick(show_exact, "Hide exact changes", "Show exact changes"),
        |s| s.s.show_exact_diff = !s.s.show_exact_diff,
    );
    let rows = p.edits.iter().enumerate().map(|(ix, e)| {
        let open = ba_path == Some(e.rel_path.as_str());
        UiSurface::col()
            .gap_1()
            .child(staged_file_row(t, ix, e, open, vc, cx))
            .when(open, |r| r.child(before_after_panel(e, cx)))
    });
    UiSurface::titled_card(
        "chat-review-card",
        if finished {
            "File changes".into()
        } else {
            p.headline.clone()
        },
        Some(sources.into()),
        Some(toggle.into_any_element()),
        cx,
    )
    .when_some(g.filter(|g| !g.revoked), |el, grant| {
        el.child(render_review_project_line(grant, vc, w, cx))
    })
    .child(review_status_banner(t, p, (sel, conflict, pend, undo), cx))
    .when(show_exact, |el| {
        el.child(exact_diff_panel(ui, &p.candidate_digest, cx))
    })
    .child(UiSurface::col().gap_1().children(rows))
    .when(!finished, |el| {
        el.child(guest_check_section(t, p, g, vc, cx))
    })
    .when(!finished || undo, |el| {
        el.child(review_action_bar(&ctx, t, (sel, finished, undo, again), cx))
    })
}

fn staged_file_row(
    t: &Arc<ConversationThread>,
    ix: usize,
    e: &StagedFileEdit,
    open: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let (path, prev_p, ctx) = (e.rel_path.clone(), e.rel_path.clone(), vc.ctx());
    let shown = Arc::clone(t);
    let chk = Checkbox::new(format!("chat-staged-chk-{ix}"))
        .checked(e.selected)
        .on_change(move |_, _, cx| {
            ctx.toast_result(
                ctx.service.workspace_toggle_staged_file(&shown, &path),
                None,
                cx,
            );
        });
    let sub = format!(
        "{} · {}",
        Format::middle_truncate(&e.summary, 42),
        e.status.label()
    );
    let ba_btn = ui_toggle(
        vc.ui,
        format!("chat-staged-ba-{ix}"),
        Format::pick(open, "Hide before/after", "Before / After"),
        move |s| {
            let same = s.s.before_after_path.as_deref() == Some(prev_p.as_str());
            s.s.before_after_path = (!same).then(|| prev_p.clone());
        },
    );
    let left = h_flex()
        .flex_1()
        .flex_basis(px(220.))
        .min_w_0()
        .gap_2()
        .items_center()
        .when(e.status == StagedFileStatus::Pending, |el| el.child(chk))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(Format::middle_truncate(&e.rel_path, 34)),
                )
                .child(UiSurface::quiet(sub, cx)),
        );
    inset_box(cx)
        .id(format!("chat-staged-file-{ix}"))
        .py_1p5()
        .child(UiSurface::bar().justify_between().child(left).child(ba_btn))
}

fn exact_diff_panel(ui: &Entity<ChatUiState>, digest: &str, cx: &App) -> Stateful<Div> {
    let st = ui.read(cx);
    let (wrap_on, diff_st, ui_m) = (st.diff_soft_wrap, st.diff_state.clone(), ui.clone());
    let modes = SectionTabs::choices(
        "chat-diff-mode",
        &[(DiffMode::Unified, "Unified"), (DiffMode::Split, "Split")],
        st.diff_mode,
        move |m, _, cx| {
            diff_st.update(cx, |d, cx| d.set_mode(m, cx));
            ui_m.update(cx, |s, cx| {
                s.diff_mode = m;
                cx.notify();
            });
        },
    );
    let wrap = ui_toggle(
        ui,
        "chat-diff-wrap",
        Format::pick(wrap_on, "Wrap: On", "Wrap: Off"),
        |s| s.diff_soft_wrap = !s.diff_soft_wrap,
    );
    let diff = div()
        .w_full()
        .h(px(200.))
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .overflow_hidden()
        .child(
            Diff::new(&st.diff_state)
                .line_number(true)
                .soft_wrap(wrap_on),
        );
    UiSurface::col()
        .id("chat-exact-diff-container")
        .gap_1p5()
        .child(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::heading_xs("Exact changes"))
                .child(UiSurface::row_wrap().gap_1().child(modes).child(wrap)),
        )
        .child(diff)
        .child(UiSurface::quiet(format!("Digest {digest}"), cx))
}

#[derive(Clone, Copy)]
enum ReviewAct {
    Apply,
    RunChecks,
    Discard,
    Undo,
    ReviewAgain,
}

fn run_review_act(act: ReviewAct, shown: &Arc<ConversationThread>, ctx: &ChatCtx, cx: &mut App) {
    let s = &ctx.service;
    ctx.ui_set(cx, |ui| ui.s.status_toast = None);
    let result = match act {
        ReviewAct::Apply => s.workspace_apply_staged_patch(shown),
        ReviewAct::Undo => s.workspace_undo_last_apply(shown),
        ReviewAct::RunChecks => {
            return ctx.toast_result(s.workspace_request_guest_check_for(shown), None, cx);
        }
        ReviewAct::Discard => {
            return ctx.toast_result(s.workspace_discard_staged_patch(shown), None, cx);
        }
        ReviewAct::ReviewAgain => {
            return ctx.toast_result(s.workspace_review_again(shown), None, cx);
        }
    };
    // The review card already shows the service's result, including recovery.
    ctx.toast_result(result, None, cx);
}

fn review_action_bar(
    ctx: &ChatCtx,
    t: &Arc<ConversationThread>,
    (sel, finished, undo, again): (usize, bool, bool, bool),
    cx: &App,
) -> Stateful<Div> {
    let mk = |id: &'static str, lbl: &'static str, kind: Btn, dis: bool, act: ReviewAct| {
        let shown = Arc::clone(t);
        ctx.btn(id, lbl, kind, dis, move |c, _, cx| {
            run_review_act(act, &shown, c, cx)
        })
    };
    let extras = [
        (
            "chat-review-run-checks",
            "Run checks",
            Btn::Ghost,
            sel == 0 || t.has_pending_work(),
            ReviewAct::RunChecks,
            !finished,
        ),
        (
            "chat-review-discard",
            "Discard",
            Btn::Ghost,
            t.run_state.is_active(),
            ReviewAct::Discard,
            !finished,
        ),
        (
            "chat-review-undo",
            "Undo",
            Btn::Ghost,
            t.run_state.is_active(),
            ReviewAct::Undo,
            undo,
        ),
        (
            "chat-review-again",
            "Refresh review",
            Btn::Primary,
            false,
            ReviewAct::ReviewAgain,
            again,
        ),
    ];
    let mut bar = ActionBar::new("chat-review-actions")
        .bordered_top(true)
        .when(!finished, |bar| {
            bar.primary(mk(
                "chat-review-apply",
                "Apply changes",
                Btn::Primary,
                sel == 0 || again || t.run_state.is_active(),
                ReviewAct::Apply,
            ))
        });
    for (id, lbl, kind, dis, act, show) in extras {
        if show {
            bar = bar.secondary(mk(id, lbl, kind, dis, act));
        }
    }
    bar.render(cx)
}

fn guest_unavailable_footer(
    host_os: &str,
    setup_link: &str,
    arm_mac: bool,
    can_setup: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> AnyElement {
    if can_setup {
        let link = setup_link.to_owned();
        let btn = ctx.act(
            "chat-guest-setup-link",
            "Set up isolated checks",
            Btn::Primary,
            move |c, w, cx| {
                c.parent.update(cx, |ws, cx| {
                    if ws.apply_deep_link(&link, w, cx) {
                        local_ui_entity(&ws.window_id, cx).update(cx, |st, cx| {
                            st.return_deep_link = Some(("Chat Review", "cloak://chat"));
                            cx.notify();
                        });
                    }
                });
            },
        );
        return UiSurface::bar()
            .child(btn)
            .child(
                UiSurface::quiet("Your changes are still available for review.", cx).max_w_full(),
            )
            .into_any_element();
    }
    let pre = if arm_mac {
        "Use a signed Cloak app bundle with Apple Silicon Virtualization \
helpers to run isolated checks."
    } else if host_os.eq_ignore_ascii_case("linux") {
        "Linux (x86_64/aarch64) runs isolated checks via KVM (/dev/kvm) and a pinned \
Firecracker VM with network off (no host shell fallback)."
    } else if host_os.eq_ignore_ascii_case("windows") {
        "Windows (x64) runs isolated checks via Hyper-V HCS (computecore.dll) and AF_HYPERV \
using a verified helper with network off (no host shell fallback; WSL2 untouched)."
    } else if host_os.eq_ignore_ascii_case("macos") {
        "On macOS, isolated Linux checks require Apple Silicon (arm64) Virtualization support."
    } else {
        "No isolated Linux check backend is supported on this host."
    };
    UiSurface::quiet(
        format!("{pre} Reading, diff review, applying changes, and undo stay fully available."),
        cx,
    )
    .into_any_element()
}

fn is_report_stale(t: &ConversationThread, p: &StagedPatch, g: Option<&ProjectGrant>) -> bool {
    t.check_report
        .as_ref()
        .is_some_and(|r| is_check_report_stale(t, p, g, r))
}

fn guest_check_section(
    t: &Arc<ConversationThread>,
    p: &StagedPatch,
    g: Option<&ProjectGrant>,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let stale = is_report_stale(t, p, g)
        || g.is_none_or(|g| g.revoked || g.generation != p.grant_generation)
        || p.edits.iter().any(|e| {
            matches!(
                e.status,
                StagedFileStatus::ConflictStale | StagedFileStatus::Reverted
            )
        });
    let (ctx, id, rg) = (vc.ctx(), t.id.clone(), t.active_run_generation);
    let stop_btn = |bid: &'static str, lbl: &'static str, k: Btn| {
        let id = id.clone();
        ctx.svc_act(bid, lbl, k, move |s| {
            s.workspace_stop_thread_run(&id, Some(rg))
        })
    };
    let mut footer: Option<AnyElement> = None;
    let (tone, title, detail): (NoticeTone, String, String) = match &p.guest_check {
        GuestCheckState::NotRun => (
            NoticeTone::Neutral,
            "Isolated Linux check · Not run".into(),
            "Runs against the staged copy only with network off. \
Click Run checks to inspect command scope."
                .into(),
        ),
        GuestCheckState::AwaitingApproval {
            command,
            files_copied,
            candidate_digest,
            host_backend,
        } => {
            let shown = Arc::clone(t);
            let app = ctx.svc_act(
                "chat-guest-approve-run",
                "Approve & Run checks",
                Btn::Primary,
                move |s| s.workspace_approve_and_run_guest_check_for(&shown),
            );
            footer = Some(
                Btn::pair(app, stop_btn("chat-guest-cancel-run", "Cancel", Btn::Ghost))
                    .into_any_element(),
            );
            let dig = Format::middle_truncate(candidate_digest, 16);
            (
                NoticeTone::SecurityOrange,
                "Run the project checks in an isolated Linux environment?".into(),
                format!(
                    "Backend: {host_backend} · Network: OFF · \
Changes cannot write back automatically.\n\
Command: `{command}` · Copied: {} · Candidate: {dig}",
                    files_copied.join(", ")
                ),
            )
        }
        GuestCheckState::Running {
            command,
            candidate_digest,
        } => {
            footer = t.can_stop().then(|| {
                stop_btn("chat-guest-stop-running", "Stop guest check", Btn::Danger)
                    .into_any_element()
            });
            let head = match t.run_state {
                AgentRunState::Stopping => "Stopping isolated check…",
                AgentRunState::NeedsReview { .. } => "Isolated check needs review",
                _ => "Running in isolated networkless Linux guest...",
            };
            (
                NoticeTone::Neutral,
                head.into(),
                format!(
                    "Command: `{command}` · Candidate: {}",
                    Format::middle_truncate(candidate_digest, 16)
                ),
            )
        }
        GuestCheckState::Passed {
            candidate_digest,
            command,
            summary,
            stdout,
        } => {
            let d = Format::middle_truncate(candidate_digest, 16);
            if stale {
                (
                    NoticeTone::SecurityOrange,
                    STALE_TITLE.into(),
                    format!(
                        "Prior pass (`{command}`, candidate {d}) {STALE_WHY} \
Run checks again before relying on it.\n{summary} · Output: {stdout}"
                    ),
                )
            } else {
                (
                    NoticeTone::LiveGreen,
                    format!("Isolated Linux check passed · `{command}`"),
                    format!("{summary}\nCandidate: {d} · Output: {stdout}"),
                )
            }
        }
        GuestCheckState::Failed {
            candidate_digest,
            command,
            exit_code,
            stdout,
        } => {
            let d = Format::middle_truncate(candidate_digest, 16);
            if stale {
                (
                    NoticeTone::SecurityOrange,
                    STALE_TITLE.into(),
                    format!(
                        "Prior failure (exit {exit_code}, `{command}`, candidate {d}) \
{STALE_WHY} Run checks again.\nOutput: {stdout}"
                    ),
                )
            } else {
                (
                    NoticeTone::ErrorRed,
                    format!("Isolated Linux check failed (exit {exit_code}) · `{command}`"),
                    format!("Candidate: {d} · Output: {stdout}"),
                )
            }
        }
        GuestCheckState::Cancelled => (
            NoticeTone::Neutral,
            "Isolated Linux check cancelled".into(),
            "No changes were applied to the project.".into(),
        ),
        GuestCheckState::Stale { prior_digest } => (
            NoticeTone::SecurityOrange,
            STALE_TITLE.into(),
            format!(
                "Prior digest {} {STALE_WHY} Run checks again if needed.",
                Format::middle_truncate(prior_digest, 16)
            ),
        ),
        GuestCheckState::Unavailable {
            host_os,
            reason,
            setup_link,
        } => {
            let os = match host_os.to_ascii_lowercase().as_str() {
                "macos" => "macOS",
                "windows" => "Windows",
                "linux" => "Linux",
                _ => host_os.as_str(),
            };
            let can_setup = host_supports_isolated_check_setup(host_os, setup_link);
            let arm_mac =
                current_host_supports_isolated_checks() && host_os.eq_ignore_ascii_case("macos");
            let has_be = arm_mac
                || (current_host_has_execution_backend()
                    && host_os.eq_ignore_ascii_case(std::env::consts::OS));
            footer = Some(guest_unavailable_footer(
                host_os, setup_link, arm_mac, can_setup, &ctx, cx,
            ));
            let verb = Format::pick(can_setup || has_be, "unavailable", "not yet available");
            (
                NoticeTone::SecurityOrange,
                format!("Isolated Linux checks {verb} on {os}"),
                reason.clone(),
            )
        }
    };
    UiSurface::col()
        .id("chat-guest-check-panel")
        .gap_1p5()
        .child(banner(tone, title, Some(detail), footer, cx))
}

/// Returns `true` only when installing `linux_vm` can satisfy isolated Linux checks on `host_os`.
pub(crate) fn host_supports_isolated_check_setup(host_os: &str, setup_link: &str) -> bool {
    !setup_link.trim().is_empty()
        && host_os.eq_ignore_ascii_case(std::env::consts::OS)
        && (current_host_supports_isolated_checks()
            || (current_host_has_execution_backend() && pack_supported_on_host("linux_vm")))
}

fn before_after_panel(e: &StagedFileEdit, cx: &App) -> Stateful<Div> {
    let short = Format::middle_truncate(&e.rel_path, 32);
    let pane = |id: &'static str, lbl: &str, text: &str| {
        let max_run = text
            .chars()
            .fold((0usize, 0usize), |(m, c), ch| {
                let n = if ch == '`' { c + 1 } else { 0 };
                (m.max(n), n)
            })
            .0;
        let fence = "`".repeat(max_run.max(2) + 1);
        inset_box(cx)
            .flex_1()
            .flex_basis(px(220.))
            .child(UiSurface::heading_xs(format!("{lbl} · {short}")))
            .child(TextView::markdown(id, format!("{fence}text\n{text}\n{fence}")).selectable(true))
    };
    UiSurface::bar()
        .id("chat-before-after-panel")
        .items_start()
        .child(pane("chat-ba-before", "Before", &e.original_text))
        .child(pane("chat-ba-after", "After", &e.proposed_text))
}

// A saved trace records what was proposed, not whether the owner later applied it.
pub(super) fn past_proposal(
    grant: Option<&ProjectGrant>,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<Div> {
    use cloak_desktop_service::domains::workspace_agent::WorkTraceVerdict;
    let t = vc.ws.active_thread.as_ref()?;
    let last = t.messages.last()?;
    if vc.sess.locked
        || t.mode != super::ChatMode::Agent
        || t.review_state.is_some()
        || t.run_state != AgentRunState::Ready
        || last.streaming
        || last.completion_status.is_some()
        || !t
            .work_traces
            .get(&last.id)?
            .steps
            .iter()
            .any(|s| s.tool_name == "propose_patch" && s.verdict == WorkTraceVerdict::Staged)
    {
        return None;
    }
    let ctx = vc.ctx();
    let action = if grant.is_none_or(|g| g.revoked) {
        Some(
            ctx.ui_act("chat-proposal-folder", "Choose folder", Btn::Ghost, |u| {
                u.s.folder_picker_open = true
            }),
        )
    } else {
        let input = vc.chat_input.clone();
        let shown = t.clone();
        (t.draft.is_empty() && input.read(cx).value().is_empty()).then(|| {
            ctx.act("chat-proposal-recheck", "Draft a recheck", Btn::Ghost, move |c, w, cx| {
                let current = c.service.chat_get_thread(&shown.id);
                if c.is_live_unlocked_normal(cx)
                    && current.is_some_and(|v| Arc::ptr_eq(&v.thread, &shown))
                    && c.saved_work.read(cx).attachment_target(&shown, cx).is_some()
                    && input.read(cx).value().is_empty()
                {
                    let ask = "Check the previous proposal against the current file. Suggest a fresh edit only if needed.";
                    c.saved_work.update(cx, |ed, cx| ed.set_draft(ask.into(), w, cx));
                    w.focus(&input.focus_handle(cx), cx);
                }
            })
        })
    };
    Some(banner(
        NoticeTone::Neutral,
        "No pending edit",
        Some("Check the file before requesting another change.".into()),
        action.map(IntoElement::into_any_element),
        cx,
    ))
}

pub(crate) fn render_uncertain_recovery_banner(
    t: &Arc<ConversationThread>,
    statuses: &[FileRecoveryStatus],
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let tid = t.id.clone();
    let ops = ctx
        .service
        .chat_get_thread(&tid)
        .map(|v| v.unresolved_op_ids)
        .unwrap_or_default();
    let dismiss_ops = ops.clone();
    let reconcile = ctx.act(
        "chat-review-reconcile-uncertain",
        "Re-check files on disk",
        Btn::Primary,
        move |c, _, cx| {
            if !tid.is_empty()
                && !c.parent.read(cx).is_any_break_ui_active(cx)
                && let Err(e) = c
                    .service
                    .workspace_reconcile_uncertain_review_for_thread(&tid, &ops)
            {
                c.toast(format!("Disk re-check failed: {e}"), cx);
                return;
            }
            c.notify(cx);
        },
    );
    let shown = Arc::clone(t);
    let dismiss = ctx.act(
        "chat-review-dismiss-uncertain",
        "Acknowledge & dismiss",
        Btn::Ghost,
        move |c, _, cx| {
            c.toast_result(
                c.service
                    .workspace_dismiss_uncertain_review(&shown, &dismiss_ops),
                None,
                cx,
            )
        },
    );
    let rows = statuses.iter().enumerate().map(|(ix, r)| {
        let fg = match r.state {
            FileDiskState::MatchesRequested => cx.theme().primary,
            FileDiskState::Unchanged => cx.theme().muted_foreground,
            FileDiskState::NeedsReview => cx.theme().danger,
        };
        inset_box(cx)
            .id(format!("chat-uncertain-file-{ix}"))
            .py_1()
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .child(Format::middle_truncate(&r.path, 38)),
                    )
                    .child(div().text_xs().text_color(fg).child(format!(
                        "{} · {}",
                        r.state.label(),
                        r.detail
                    ))),
            )
    });
    let note = "An interrupted save or partial rollback could not verify every file. \
Nothing else will be written automatically until you inspect disk contents.";
    UiSurface::card("chat-review-uncertain-banner", cx)
        .p_2p5()
        .gap_1p5()
        .border_color(cx.theme().danger)
        .child(banner(
            NoticeTone::ErrorRed,
            "Uncertain disk state — verify files before writing",
            Some(note.into()),
            Some(Btn::pair(reconcile, dismiss).into_any_element()),
            cx,
        ))
        .child(
            v_flex()
                .id("chat-uncertain-file-list")
                .w_full()
                .min_w_0()
                .max_h(px(150.))
                .overflow_y_scroll()
                .gap_1()
                .children(rows),
        )
}

fn guest_out_card(
    ids: (&'static str, &'static str),
    title: String,
    sub: Option<String>,
    body: String,
    muted: bool,
    cx: &App,
) -> Stateful<Div> {
    let fg = if muted {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    };
    inset_box(cx)
        .id(ids.0)
        .flex_1()
        .min_w(px(200.))
        .child(UiSurface::heading_xs(title))
        .when_some(sub, |el, s| el.child(UiSurface::quiet(s, cx)))
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(fg)
                .child(SelectableText::new(ids.1, body)),
        )
}

fn exec_out_card(
    ids: (&'static str, &'static str),
    side: &str,
    rec: &CheckReceipt,
    recipe: CheckRecipe,
    sub: String,
    cx: &App,
) -> Stateful<Div> {
    let ttl = format!(
        "{side} · {} · Exit {} · {} ms",
        rec.label(recipe),
        rec.exit_code,
        rec.elapsed_ms
    );
    let body = if rec.output.trim().is_empty() {
        "(no output)".into()
    } else if rec.truncated {
        format!("{}\n[Output shortened]", rec.output)
    } else {
        rec.output.clone()
    };
    guest_out_card(ids, ttl, Some(sub), body, false, cx)
}

pub(crate) fn render_guest_check_comparison_card(
    t: &Arc<ConversationThread>,
    p: &StagedPatch,
    g: Option<&ProjectGrant>,
    find_inp: &Entity<InputState>,
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let (recipe, cmp_on) = (t.check_recipe, t.check_compare_original);
    let has_js = p
        .edits
        .iter()
        .any(|e| e.selected && is_javascript(&e.rel_path));
    let has_nb = p.edits.iter().any(|e| {
        e.selected
            && std::path::Path::new(&e.rel_path)
                .file_name()
                .is_some_and(|n| n == "notebook.py")
    });
    let binding = compute_check_binding(p, g);
    let stale = t.check_report.is_some()
        && (matches!(p.guest_check, GuestCheckState::Stale { .. }) || is_report_stale(t, p, g));
    let awaiting = matches!(p.guest_check, GuestCheckState::AwaitingApproval { .. });
    let plan = t
        .check_plan_preview
        .as_ref()
        .filter(|pl| pl.binding == binding);
    let cur_rep = t.check_report.as_ref().filter(|_| !stale && !awaiting);
    let scope_note = cur_rep
        .map(|r| r.scope.summary.clone())
        .or_else(|| plan.map(|pl| pl.scope.summary.clone()))
        .unwrap_or_else(|| {
            format!(
                "Selected files only ({} copied into /work). \
Unselected project files and external dependencies are excluded.",
                Format::plural(p.selected_count(), "file", "files")
            )
        });
    let shown = Arc::clone(t);
    let cmp_btn = ctx.choice(
        "chat-guest-toggle-compare",
        Format::pick(cmp_on, "Comparing both", "Proposed only"),
        cmp_on,
        move |c, _, cx| {
            c.toast_result(
                c.service.workspace_set_guest_check_options(
                    &shown,
                    recipe,
                    &shown.check_search_term,
                    !cmp_on,
                ),
                None,
                cx,
            );
        },
    );
    let recipes = CheckRecipe::ALL.iter().copied().map(|r| {
        let shown = Arc::clone(t);
        let inc = (r.uses_node() && !has_js) || (r == CheckRecipe::Notebook && !has_nb);
        let b = ctx.btn(
            format!("chat-guest-recipe-{r:?}"),
            r.label(),
            Btn::active_kind(recipe == r),
            inc,
            move |c, _, cx| {
                c.toast_result(
                    c.service.workspace_set_guest_check_options(
                        &shown,
                        r,
                        &shown.check_search_term,
                        cmp_on,
                    ),
                    None,
                    cx,
                );
            },
        );
        b.when(inc, |b| {
            b.tooltip(Format::pick(
                r.uses_node(),
                "Requires a selected JavaScript file (.js, .mjs, .cjs).",
                "Requires a selected notebook.py file.",
            ))
        })
    });
    let mut body = v_flex()
        .id("chat-guest-check-comparison-body")
        .max_h(px(200.))
        .w_full()
        .min_w_0()
        .overflow_y_scroll();
    if let Some(pl) = plan.filter(|_| cur_rep.is_none()) {
        let pane = |lbl: &'static str, cmd: String| {
            inset_box(cx)
                .flex_1()
                .min_w(px(180.))
                .p_1p5()
                .gap_0()
                .child(UiSurface::heading_xs(lbl))
                .child(UiSurface::quiet(cmd, cx))
        };
        body = body.child(
            UiSurface::bar()
                .id("chat-guest-plan-comparison")
                .items_start()
                .when_some(pl.original_command.clone(), |b, o| {
                    b.child(pane("Original", o))
                })
                .child(pane("Proposed", pl.proposed_command.clone())),
        );
    }
    if let Some(rep) = &t.check_report {
        body = body.child(report_excerpts(
            rep,
            stale,
            stale || rep.scope.summary != scope_note,
            cx,
        ));
    }
    let mut card = UiSurface::titled_card(
        "chat-guest-check-comparison-card",
        "Isolated Linux Check · Original vs Proposed",
        None,
        Some(cmp_btn.into_any_element()),
        cx,
    )
    .flex_shrink_0()
    .p_2p5()
    .gap_1p5()
    .overflow_hidden()
    .child(UiSurface::bar().gap_1().children(recipes));
    if recipe == CheckRecipe::Find {
        let inp = find_inp.clone();
        let shown = Arc::clone(t);
        let apply = ctx.act(
            "chat-guest-find-term-apply",
            "Set term",
            Btn::Ghost,
            move |c, _, cx| {
                c.toast_result(
                    c.service.workspace_set_guest_check_options(
                        &shown,
                        recipe,
                        &inp.read(cx).value(),
                        cmp_on,
                    ),
                    None,
                    cx,
                );
            },
        );
        card = card.child(
            div()
                .id("chat-guest-find-term-row")
                .w_full()
                .min_w_0()
                .child(UiSurface::input_bar(
                    "chat-guest-find-term-input",
                    Some(find_inp),
                    apply,
                )),
        );
    }
    card.child(
        UiSurface::quiet(format!("Scope: {scope_note}"), cx)
            .id("chat-guest-scope-disclosure")
            .w_full()
            .min_w_0(),
    )
    .child(body)
}

fn report_excerpts(rep: &CheckReport, stale: bool, show_scope: bool, cx: &App) -> Stateful<Div> {
    let head = if stale {
        format!("Previous · {}", rep.label())
    } else {
        rep.label()
    };
    let t = cx.theme();
    let mut bx = UiSurface::col().id("chat-guest-check-report-box").gap_1p5();
    if rep.sources_changed {
        bx = bx.child(PostureBanner::note(
            NoticeTone::SecurityOrange,
            "Project files changed after this check snapshot was prepared",
            "Refresh the review before applying changes.",
            cx,
        ));
    } else if stale {
        bx = bx.child(PostureBanner::note(
            NoticeTone::SecurityOrange,
            STALE_TITLE,
            "Kept for reference only. Run checks again to evaluate \
the current selection and folder access.",
            cx,
        ));
    }
    bx = bx.child(UiSurface::heading_xs(head).text_color(if stale {
        t.muted_foreground
    } else {
        t.foreground
    }));
    if show_scope {
        bx = bx.child(UiSurface::quiet(
            format!("Checked scope: {}", rep.scope.summary),
            cx,
        ));
    }
    let mut row = UiSurface::bar().items_start();
    if let Some((argv, rec)) = &rep.original {
        row = row.child(exec_out_card(
            ("chat-guest-original-card", "chat-guest-original-output"),
            "Original",
            rec,
            rep.recipe,
            format_command_line(argv),
            cx,
        ));
    }
    let proposed = match &rep.outcome {
        CheckOutcome::Complete(p) => exec_out_card(
            ("chat-guest-proposed-card", "chat-guest-proposed-output"),
            "Proposed",
            p,
            rep.recipe,
            format!(
                "{} · snap {} · img {}",
                format_command_line(&rep.proposed_argv),
                Format::middle_truncate(&p.snapshot_sha256, 12),
                Format::middle_truncate(&p.image_sha256, 12)
            ),
            cx,
        ),
        CheckOutcome::Stopped => guest_out_card(
            ("chat-guest-stopped-card", "chat-guest-stopped-output"),
            "Proposed · Stopped".into(),
            None,
            "Stopped before the isolated Linux check finished.".into(),
            true,
            cx,
        ),
        CheckOutcome::Unavailable(r) => guest_out_card(
            (
                "chat-guest-unavailable-card",
                "chat-guest-unavailable-output",
            ),
            "Proposed · Unavailable".into(),
            None,
            r.clone(),
            true,
            cx,
        ),
    };
    let meta = format!(
        "Review binding {} · {}",
        Format::middle_truncate(&rep.binding, 16),
        Format::plural(
            rep.fingerprints.len(),
            "SHA-256 file fingerprint",
            "SHA-256 file fingerprints"
        )
    );
    bx.child(row.child(proposed)).child(
        UiSurface::quiet(meta, cx)
            .id("chat-guest-check-binding-meta")
            .w_full()
            .min_w_0(),
    )
}
