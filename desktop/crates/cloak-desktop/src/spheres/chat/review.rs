//! Review Card & Isolated Linux Guest Check surface (`PRD §1.2, §4.1, §8, §9`):
//! - Plain-language summary, citations, impacted files with per-file selection checkboxes
//! - Selectable before/after text AND `gpui-component` `Diff` viewer (`Show exact changes`)
//! - Isolated Linux check approval, unavailable (zero host-shell fallback!), failed, or
//!   verified observed exit-0 result (NEVER green unless a real Linux guest exited 0!)
//! - Visible `Apply changes`, `Discard`, `Undo`, and stale-edit `Review again` (no timeout).

use super::state::{ChatUiState, ChatViewCtx, inset_box};
use crate::runtime_packs::pack_supported_on_host;
use crate::spheres::local::local_ui_entity;
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    current_host_has_execution_backend, current_host_supports_isolated_checks,
};
use cloak_desktop_service::domains::workspace_agent::project_commit::ReviewState;
use cloak_desktop_service::{
    AgentRunState, ConversationThread, DesktopService, GuestCheckState, ProjectGrant,
    StagedFileEdit, StagedFileStatus, StagedPatch, is_check_report_stale,
};
use cloak_ui_kit::{Btn, Format, NoticeTone, PostureBanner, ThemeTokens, UiSurface};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::Button,
    checkbox::Checkbox,
    diff::{Diff, DiffMode},
    h_flex,
    text::TextView,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn review_status_banner(
    thread: &ConversationThread,
    patch: &StagedPatch,
    flags: (usize, bool, bool, bool),
    cx: &App,
) -> Div {
    let (selected_count, has_conflict, has_any_pending, can_undo) = flags;
    let (tone, title, detail) = match (&thread.run_state, &thread.review_state) {
        (AgentRunState::Verified { summary }, _) => (
            NoticeTone::LiveGreen,
            "Saved & verified on disk",
            summary.clone(),
        ),
        (AgentRunState::NeedsReview { reason }, _) => (
            NoticeTone::SecurityOrange,
            "Review needed before saving",
            reason.clone(),
        ),
        (_, Some(ReviewState::Conflict(reason))) => (
            NoticeTone::SecurityOrange,
            Format::pick(
                can_undo,
                "Change interrupted — earlier saved files still have Undo",
                "Change interrupted — review before retrying",
            ),
            reason.clone(),
        ),
        _ if has_conflict => (
            NoticeTone::SecurityOrange,
            Format::pick(
                can_undo,
                "File changed externally — earlier saved files still have Undo",
                "File changed externally — nothing was saved",
            ),
            "Click Review again to re-read remaining disk files without overwriting external edits.".into(),
        ),
        _ if can_undo && has_any_pending => (
            NoticeTone::InfoBlue,
            "Partial save active — review remaining changes",
            format!(
                "{} already saved (Undo available) · {} remaining selected · digest {}.",
                Format::plural(patch.undo_records.len(), "file", "files"),
                Format::plural(selected_count, "file", "files"),
                Format::middle_truncate(&patch.candidate_digest, 16)
            ),
        ),
        _ if can_undo => (
            NoticeTone::LiveGreen,
            "Saved & verified on disk",
            format!(
                "{} saved (Undo available) · no pending edits remain.",
                Format::plural(patch.undo_records.len(), "file", "files")
            ),
        ),
        _ => (
            NoticeTone::Neutral,
            "Nothing was saved yet — review before applying",
            format!(
                "{} selected · digest {} · review never times out into consent.",
                Format::plural(selected_count, "file", "files"),
                Format::middle_truncate(&patch.candidate_digest, 16)
            ),
        ),
    };
    PostureBanner::new(tone, title).body(detail).render(cx)
}

pub(crate) fn render_review_card(
    thread: &ConversationThread,
    patch: &StagedPatch,
    grant: Option<&ProjectGrant>,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ui = view_ctx.ui;
    let state = ui.read(cx);
    let show_exact = state.show_exact_diff;
    let before_after_path = state.before_after_path.as_deref();
    let selected_count = patch.selected_count();
    let has_status = |status| patch.edits.iter().any(|edit| edit.status == status);
    let has_conflict = has_status(StagedFileStatus::ConflictStale);
    let has_any_pending = has_status(StagedFileStatus::Pending);
    let can_apply = selected_count > 0 && !has_conflict && patch.approval_binding.is_some();
    let can_undo = !patch.undo_records.is_empty();
    let is_sample = grant.is_some_and(|g| g.disposable_sample);
    let needs_review_again = has_conflict
        || matches!(thread.run_state, AgentRunState::NeedsReview { .. })
        || matches!(thread.review_state, Some(ReviewState::Conflict(_)))
        || (has_any_pending && patch.approval_binding.is_none());

    let status = review_status_banner(
        thread,
        patch,
        (selected_count, has_conflict, has_any_pending, can_undo),
        cx,
    );
    let file_rows = patch.edits.iter().enumerate().map(|(index, edit)| {
        let open = before_after_path == Some(edit.rel_path.as_str());
        UiSurface::col()
            .gap_1()
            .child(render_staged_file_row(index, edit, open, view_ctx, cx))
            .when(open, |row| row.child(render_before_after_panel(edit, cx)))
    });
    let sources_text = if patch.citations.is_empty() {
        "Sources: Granted project files".to_owned()
    } else {
        format!(
            "Sources: {}",
            patch
                .citations
                .iter()
                .map(|c| Format::middle_truncate(c, 36))
                .collect::<Vec<_>>()
                .join(" · ")
        )
    };
    let exact_label = Format::pick(show_exact, "Hide exact changes", "Show exact changes");
    UiSurface::card("chat-review-card", cx)
        .child(
            UiSurface::bar()
                .items_start()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .flex_basis(px(220.))
                        .min_w_0()
                        .gap_0p5()
                        .child(UiSurface::heading_sm(patch.headline.clone()))
                        .child(UiSurface::quiet(sources_text, cx)),
                )
                .child(diff_toggle(
                    ui,
                    "chat-review-toggle-exact-diff",
                    exact_label,
                    |state| {
                        state.show_exact_diff = !state.show_exact_diff;
                    },
                )),
        )
        .child(status)
        .when(show_exact, |el| el.child(render_exact_diff_panel(ui, cx)))
        // Share the outer scroll so a wheel event never advances two lists at once.
        .child(UiSurface::col().gap_1().children(file_rows))
        .child(render_guest_check_section(
            thread, patch, grant, view_ctx, cx,
        ))
        .child(render_review_action_bar(
            view_ctx,
            (
                selected_count,
                can_apply,
                can_undo,
                needs_review_again,
                cloak_ui_kit::SHOW_BREAK_UI && is_sample && has_any_pending && !has_conflict,
            ),
            cx,
        ))
}

fn render_staged_file_row(
    idx: usize,
    edit: &StagedFileEdit,
    is_ba_open: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let path = edit.rel_path.clone();
    let preview_path = path.clone();
    let service = view_ctx.service.clone();
    let parent = view_ctx.parent.clone();
    UiSurface::bar()
        .id(format!("chat-staged-file-{idx}"))
        .px_2()
        .py_1p5()
        .justify_between()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .flex_1()
                .flex_basis(px(220.))
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    Checkbox::new(format!("chat-staged-chk-{idx}"))
                        .checked(edit.selected)
                        .disabled(edit.status != StagedFileStatus::Pending)
                        .on_change(move |_, _, cx| {
                            let _ = service.workspace_toggle_staged_file(&path);
                            parent.update(cx, |_, cx| cx.notify());
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .child(Format::middle_truncate(&edit.rel_path, 34)),
                        )
                        .child(UiSurface::quiet(
                            format!(
                                "{} · {}",
                                Format::middle_truncate(&edit.summary, 42),
                                edit.status.label()
                            ),
                            cx,
                        )),
                ),
        )
        .child(diff_toggle(
            view_ctx.ui,
            format!("chat-staged-ba-{idx}"),
            Format::pick(is_ba_open, "Hide before/after", "Before / After"),
            move |state| {
                let open = state.before_after_path.as_deref() == Some(preview_path.as_str());
                state.before_after_path = (!open).then(|| preview_path.clone());
            },
        ))
}

fn diff_toggle(
    ui: &Entity<ChatUiState>,
    id: impl Into<ElementId>,
    label: &'static str,
    toggle: impl Fn(&mut ChatUiState) + 'static,
) -> Button {
    let ui = ui.clone();
    Btn::ghost(id, label, move |_, _, cx| {
        ui.update(cx, |state, cx| {
            toggle(state);
            cx.notify();
        });
    })
}

fn render_exact_diff_panel(ui: &Entity<ChatUiState>, cx: &App) -> Stateful<Div> {
    let state = ui.read(cx);
    let soft_wrap = state.diff_soft_wrap;
    let mode_btns = [
        ("chat-diff-unified", "Unified", DiffMode::Unified),
        ("chat-diff-split", "Split", DiffMode::Split),
    ]
    .into_iter()
    .map(|(id, label, mode)| {
        let diff = state.diff_state.clone();
        let ui = ui.clone();
        Btn::choice(id, label, state.diff_mode == mode, move |_, _, cx| {
            diff.update(cx, |diff, cx| diff.set_mode(mode, cx));
            ui.update(cx, |state, cx| {
                state.diff_mode = mode;
                cx.notify();
            });
        })
    });
    let wrap = diff_toggle(
        ui,
        "chat-diff-wrap",
        Format::pick(soft_wrap, "Wrap: On", "Wrap: Off"),
        |state| {
            state.diff_soft_wrap = !state.diff_soft_wrap;
        },
    );
    UiSurface::col()
        .id("chat-exact-diff-container")
        .gap_1p5()
        .child(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::heading_xs("Exact changes"))
                .child(
                    UiSurface::row_wrap()
                        .gap_1()
                        .children(mode_btns)
                        .child(wrap),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(200.))
                .rounded(px(ThemeTokens::RADIUS_ROW))
                .border_1()
                .border_color(cx.theme().border)
                .overflow_hidden()
                .child(
                    Diff::new(&state.diff_state)
                        .line_number(true)
                        .soft_wrap(soft_wrap),
                ),
        )
}

fn render_review_action_bar(
    view_ctx: &ChatViewCtx<'_>,
    flags: (usize, bool, bool, bool, bool),
    cx: &App,
) -> Div {
    let (selected_count, can_apply, can_undo, needs_review_again, show_sim_edit) = flags;
    UiSurface::bar()
        .pt_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            patch_button(
                view_ctx,
                (
                    "chat-review-apply",
                    "Apply changes",
                    Btn::Primary,
                    !can_apply,
                ),
                |service| patch_message(service.workspace_apply_staged_patch(), "Apply refused"),
            )
            .small(),
        )
        .child(
            service_button(
                view_ctx,
                (
                    "chat-review-run-checks",
                    "Run checks",
                    Btn::Ghost,
                    selected_count == 0,
                ),
                DesktopService::workspace_request_guest_check,
            )
            .small(),
        )
        .child(
            service_button(
                view_ctx,
                ("chat-review-discard", "Discard", Btn::Ghost, false),
                DesktopService::workspace_discard_staged_patch,
            )
            .small(),
        )
        .when(can_undo, |el| {
            el.child(
                patch_button(
                    view_ctx,
                    ("chat-review-undo", "Undo", Btn::Ghost, false),
                    |service| patch_message(service.workspace_undo_last_apply(), "Undo refused"),
                )
                .small(),
            )
        })
        .when(needs_review_again, |el| {
            el.child(
                service_button(
                    view_ctx,
                    ("chat-review-again", "Review again", Btn::Primary, false),
                    DesktopService::workspace_review_again,
                )
                .small(),
            )
        })
        .when(show_sim_edit, |el| {
            el.child(patch_button(
                view_ctx,
                (
                    "chat-review-sim-external-edit",
                    "Simulate external edit",
                    Btn::Ghost,
                    false,
                ),
                |service| match service.workspace_simulate_external_edit() {
                    Ok(_) => "Modified index.md externally — click Apply to test conflict refusal."
                        .to_owned(),
                    Err(err) => format!("Could not simulate external edit: {err}"),
                },
            ))
        })
}

fn render_guest_check_section(
    thread: &ConversationThread,
    patch: &StagedPatch,
    grant: Option<&ProjectGrant>,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let report_stale = thread
        .check_report
        .as_ref()
        .is_some_and(|r| is_check_report_stale(thread, patch, grant, r))
        || grant.is_none_or(|g| g.revoked || g.generation != patch.grant_generation)
        || patch.edits.iter().any(|e| {
            matches!(
                e.status,
                StagedFileStatus::ConflictStale | StagedFileStatus::Reverted
            )
        });
    let mut footer = None;
    let (tone, title, detail): (NoticeTone, String, String) = match &patch.guest_check {
        GuestCheckState::NotRun => (
            NoticeTone::Neutral,
            "Isolated Linux check · Not run".into(),
            "Runs against the staged copy only with network off. Click Run checks to inspect command scope.".into(),
        ),
        GuestCheckState::AwaitingApproval {
            command,
            files_copied,
            candidate_digest,
            host_backend,
        } => {
            footer = Some(
                Btn::pair(
                    service_button(
                        view_ctx,
                        (
                            "chat-guest-approve-run",
                            "Approve & Run checks",
                            Btn::Primary,
                            false,
                        ),
                        DesktopService::workspace_approve_and_run_guest_check,
                    ),
                    service_button(
                        view_ctx,
                        ("chat-guest-cancel-run", "Cancel", Btn::Ghost, false),
                        DesktopService::workspace_cancel_guest_check,
                    ),
                )
                .into_any_element(),
            );
            (
                NoticeTone::SecurityOrange,
                "Run the project checks in an isolated Linux environment?".into(),
                format!(
                    "Backend: {host_backend} · Network: OFF · Changes cannot write back automatically.\n\
                     Command: `{command}` · Copied: {} · Candidate: {}",
                    files_copied.join(", "),
                    Format::middle_truncate(candidate_digest, 16)
                ),
            )
        }
        GuestCheckState::Running {
            command,
            candidate_digest,
        } => {
            footer = Some(
                service_button(
                    view_ctx,
                    (
                        "chat-guest-stop-running",
                        "Stop guest check",
                        Btn::Danger,
                        false,
                    ),
                    DesktopService::workspace_cancel_guest_check,
                )
                .into_any_element(),
            );
            (
                NoticeTone::Neutral,
                "Running in isolated networkless Linux guest...".into(),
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
            let digest = Format::middle_truncate(candidate_digest, 16);
            if report_stale {
                (
                    NoticeTone::SecurityOrange,
                    STALE_CHECK_TITLE.into(),
                    format!(
                        "Prior pass (`{command}`, candidate {digest}) no longer matches the current selection, \
                         disk files, or folder access. Run checks again before relying on it.\n\
                         {summary} · Output: {stdout}"
                    ),
                )
            } else {
                (
                    NoticeTone::LiveGreen,
                    format!("Isolated Linux check passed · `{command}`"),
                    format!("{summary}\nCandidate: {digest} · Output: {stdout}"),
                )
            }
        }
        GuestCheckState::Failed {
            candidate_digest,
            command,
            exit_code,
            stdout,
        } => {
            let digest = Format::middle_truncate(candidate_digest, 16);
            if report_stale {
                (
                    NoticeTone::SecurityOrange,
                    STALE_CHECK_TITLE.into(),
                    format!(
                        "Prior failure (exit {exit_code}, `{command}`, candidate {digest}) no longer matches \
                         the current selection, disk files, or folder access. Run checks again.\n\
                         Output: {stdout}"
                    ),
                )
            } else {
                (
                    NoticeTone::ErrorRed,
                    format!("Isolated Linux check failed (exit {exit_code}) · `{command}`"),
                    format!("Candidate: {digest} · Output: {stdout}"),
                )
            }
        }
        GuestCheckState::Cancelled => (
            NoticeTone::Neutral,
            "Isolated Linux check cancelled".into(),
            "Writable guest layer destroyed; host files untouched.".into(),
        ),
        GuestCheckState::Stale { prior_digest } => (
            NoticeTone::SecurityOrange,
            STALE_CHECK_TITLE.into(),
            format!(
                "Prior digest {} no longer matches the current selection, disk files, or folder access. \
                 Run checks again if needed.",
                Format::middle_truncate(prior_digest, 16)
            ),
        ),
        GuestCheckState::Unavailable {
            host_os,
            reason,
            setup_link,
        } => {
            let os_label = friendly_host_os_label(host_os);
            let can_setup = host_supports_isolated_check_setup(host_os, setup_link);
            let apple_silicon_host =
                current_host_supports_isolated_checks() && host_os.eq_ignore_ascii_case("macos");
            let has_backend = apple_silicon_host
                || (current_host_has_execution_backend()
                    && host_os.eq_ignore_ascii_case(std::env::consts::OS));
            footer = Some(if can_setup {
                let (parent, link) = (view_ctx.parent.clone(), setup_link.clone());
                let setup = Btn::act(
                    "chat-guest-setup-link",
                    "Set up isolated checks",
                    Btn::Primary,
                    move |_, window, cx| {
                        parent.update(cx, |workspace, cx| {
                            if workspace.apply_deep_link(&link, window, cx) {
                                local_ui_entity(&workspace.window_id, cx).update(cx, |st, cx| {
                                    st.return_deep_link = Some(("Chat Review", "cloak://chat"));
                                    cx.notify();
                                });
                            }
                        });
                    },
                );
                UiSurface::bar()
                    .child(setup)
                    .child(
                        UiSurface::quiet("Your changes are still available for review.", cx)
                            .max_w_full(),
                    )
                    .into_any_element()
            } else {
                UiSurface::quiet(unavailable_host_footer_note(host_os, apple_silicon_host), cx)
                    .into_any_element()
            });
            (
                NoticeTone::SecurityOrange,
                format!(
                    "Isolated Linux checks {} on {os_label}",
                    Format::pick(can_setup || has_backend, "unavailable", "not yet available")
                ),
                reason.clone(),
            )
        }
    };
    PostureBanner::new(tone, title)
        .body(detail)
        .maybe_action(footer)
        .render(cx)
        .id("chat-guest-check-panel")
}

const STALE_CHECK_TITLE: &str = "Previous check · Selection, options, files or access changed";

fn friendly_host_os_label(host_os: &str) -> &str {
    match host_os.to_ascii_lowercase().as_str() {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        _ => host_os,
    }
}

fn unavailable_host_footer_note(host_os: &str, apple_silicon_host: bool) -> String {
    let prefix = if apple_silicon_host {
        "Use a signed Cloak app bundle with Apple Silicon Virtualization helpers to run isolated \
         checks."
    } else if host_os.eq_ignore_ascii_case("linux") {
        "Linux (x86_64/aarch64) runs isolated checks via KVM (/dev/kvm) and a pinned Firecracker \
         VM with network off (no host shell fallback)."
    } else if host_os.eq_ignore_ascii_case("windows") {
        "Windows (x64) runs isolated checks via Hyper-V HCS (computecore.dll) and AF_HYPERV using \
         a verified helper with network off (no host shell fallback; WSL2 untouched)."
    } else if host_os.eq_ignore_ascii_case("macos") {
        "On macOS, isolated Linux checks require Apple Silicon (arm64) Virtualization support."
    } else {
        "No isolated Linux check backend is supported on this host."
    };
    format!("{prefix} Reading, diff review, applying changes, and undo stay fully available.")
}

/// Returns `true` only when installing the `linux_vm` runtime pack can satisfy isolated
/// Linux checks on `host_os` (a matching pinned pack is configured for this host) and
/// `setup_link` is non-empty.
pub(crate) fn host_supports_isolated_check_setup(host_os: &str, setup_link: &str) -> bool {
    !setup_link.trim().is_empty()
        && host_os.eq_ignore_ascii_case(std::env::consts::OS)
        && (current_host_supports_isolated_checks()
            || (current_host_has_execution_backend() && pack_supported_on_host("linux_vm")))
}

fn render_before_after_panel(edit: &StagedFileEdit, cx: &App) -> Stateful<Div> {
    let short = Format::middle_truncate(&edit.rel_path, 32);
    let pane = |id: &'static str, label: &str, text: &str| {
        inset_box(cx)
            .flex_1()
            .flex_basis(px(220.))
            .child(UiSurface::heading_xs(format!("{label} · {short}")))
            .child(TextView::markdown(id, fenced_text_markdown(text)).selectable(true))
    };
    UiSurface::bar()
        .id("chat-before-after-panel")
        .items_start()
        .child(pane("chat-ba-before", "Before", &edit.original_text))
        .child(pane("chat-ba-after", "After", &edit.proposed_text))
}

fn service_button<ResultType: 'static>(
    view_ctx: &ChatViewCtx<'_>,
    spec: (&'static str, &'static str, Btn, bool),
    action: fn(&DesktopService) -> ResultType,
) -> Button {
    let ctx = view_ctx.ctx();
    Btn::of(spec.0, spec.1, spec.2, spec.3, move |_, _, cx| {
        action(&ctx.service);
        ctx.notify(cx);
    })
}

fn patch_button(
    view_ctx: &ChatViewCtx<'_>,
    spec: (&'static str, &'static str, Btn, bool),
    action: impl Fn(&DesktopService) -> String + 'static,
) -> Button {
    let ctx = view_ctx.ctx();
    Btn::of(spec.0, spec.1, spec.2, spec.3, move |_, _, cx| {
        let message = action(&ctx.service);
        ctx.toast(message, cx);
    })
}

fn patch_message(
    res: Result<cloak_desktop_service::WorkspaceAgentSnapshot, cloak_desktop_service::ServiceError>,
    err_prefix: &str,
) -> String {
    match res {
        Ok(snap) => match snap.active_thread.as_deref().map(|t| &t.run_state) {
            Some(AgentRunState::Verified { summary }) => summary.clone(),
            Some(AgentRunState::NeedsReview { reason }) => reason.clone(),
            Some(AgentRunState::Stopped) => "Operation stopped.".into(),
            _ => "Review updated.".into(),
        },
        Err(err) => format!("{err_prefix}: {err}"),
    }
}

fn fenced_text_markdown(body: &str) -> String {
    let (mut max_run, mut cur) = (0usize, 0usize);
    for ch in body.chars() {
        cur = if ch == '`' { cur + 1 } else { 0 };
        max_run = max_run.max(cur);
    }
    let fence = "`".repeat(max_run.max(2) + 1);
    format!("{fence}text\n{body}\n{fence}")
}
