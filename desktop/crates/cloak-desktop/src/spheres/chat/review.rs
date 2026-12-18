//! Review Card & Isolated Linux Guest Check surface (`PRD §1.2, §4.1, §8, §9`):
//! - Plain-language summary, citations, impacted files with per-file selection checkboxes
//! - Selectable before/after text AND `gpui-component` `Diff` viewer (`Show exact changes`)
//! - Isolated Linux check approval, unavailable (zero host-shell fallback!), failed, or
//!   verified observed exit-0 result (NEVER green unless a real Linux guest exited 0!)
//! - Visible `Apply changes`, `Discard`, `Undo`, and stale-edit `Review again` (no timeout).

use super::state::{ChatUiState, ChatViewCtx, muted_xs, toggle_xsmall_btn};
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
use cloak_ui_kit::{
    NoticeTone, banner, card_box, col, human_plural, middle_truncate, pick, row_wrap,
    section_heading_sm, section_heading_xs, wrap_bar,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    diff::{Diff, DiffMode},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn replacement_notice(thread: &ConversationThread) -> Option<&'static str> {
    let patch = thread.staged_patch.as_ref()?;
    let pending = patch.edits.iter().any(|edit| {
        matches!(
            edit.status,
            StagedFileStatus::Pending | StagedFileStatus::ConflictStale
        )
    });
    match (pending, !patch.undo_records.is_empty()) {
        (true, true) => Some("A new file proposal replaces this review and clears Undo."),
        (true, false) => Some("A new file proposal replaces this review."),
        (false, true) => Some("A new file proposal clears Undo for the saved changes."),
        (false, false) => None,
    }
}

fn review_status_banner(
    thread: &ConversationThread,
    patch: &StagedPatch,
    flags: (usize, bool, bool, bool),
    cx: &App,
) -> Div {
    let (selected_count, has_conflict, has_any_pending, can_undo) = flags;
    let (tone, title, detail) = match (&thread.run_state, &thread.review_state) {
        (AgentRunState::Verified { summary }, status) => (
            NoticeTone::LiveGreen,
            pick(matches!(status, Some(ReviewState::Undone)), "Changes undone", "Saved & verified on disk"),
            summary.clone(),
        ),
        (AgentRunState::NeedsReview { reason }, _) => (
            NoticeTone::SecurityOrange,
            "Review needed before saving",
            reason.clone(),
        ),
        (_, Some(ReviewState::Conflict(reason))) => (
            NoticeTone::SecurityOrange,
            pick(
                can_undo,
                "Change interrupted — earlier saved files still have Undo",
                "Change interrupted — review before retrying",
            ),
            reason.clone(),
        ),
        _ if has_conflict => (
            NoticeTone::SecurityOrange,
            pick(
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
                human_plural(patch.undo_records.len(), "file", "files"),
                human_plural(selected_count, "file", "files"),
                middle_truncate(&patch.candidate_digest, 16)
            ),
        ),
        _ if can_undo => (
            NoticeTone::LiveGreen,
            "Saved & verified on disk",
            format!(
                "{} saved (Undo available) · no pending edits remain.",
                human_plural(patch.undo_records.len(), "file", "files")
            ),
        ),
        _ => (
            NoticeTone::Neutral,
            "Nothing was saved yet — review before applying",
            format!(
                "{} selected · digest {} · review never times out into consent.",
                human_plural(selected_count, "file", "files"),
                middle_truncate(&patch.candidate_digest, 16)
            ),
        ),
    };
    banner(tone, title, detail, cx)
}

pub(crate) fn render_review_card(
    thread: &ConversationThread,
    patch: &StagedPatch,
    grant: Option<&ProjectGrant>,
    find_input: &Entity<super::InputState>,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Div {
    if thread.run_state.is_active() && !matches!(patch.guest_check, GuestCheckState::Running { .. })
    {
        return muted_xs("Review file changes when this task finishes.", cx).flex_shrink_0();
    }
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
    let window = view_ctx.parent.read(cx);
    let needs_new_edit = (has_any_pending || has_conflict)
        && patch.approval_binding.is_none()
        && !window.is_any_break_ui_active(cx)
        && patch.preference_revision != window.prefs.read(cx).doc.revision_counter;
    let needs_review_again = has_conflict
        || matches!(thread.run_state, AgentRunState::NeedsReview { .. })
        || matches!(thread.review_state, Some(ReviewState::Conflict(_)))
        || (has_any_pending && patch.approval_binding.is_none());

    let status = if needs_new_edit {
        banner(
            NoticeTone::SecurityOrange,
            "Preferences changed",
            "Discard the pending changes and request a new edit.",
            cx,
        )
    } else {
        review_status_banner(
            thread,
            patch,
            (selected_count, has_conflict, has_any_pending, can_undo),
            cx,
        )
    };
    let file_rows = patch.edits.iter().enumerate().map(|(index, edit)| {
        let open = before_after_path == Some(edit.rel_path.as_str());
        col()
            .gap_1()
            .child(render_staged_file_row(
                index,
                edit,
                open,
                !needs_new_edit,
                view_ctx,
                cx,
            ))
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
                .map(|c| middle_truncate(c, 36))
                .collect::<Vec<_>>()
                .join(" · ")
        )
    };
    let exact_label = pick(show_exact, "Hide exact changes", "Show exact changes");
    let can_check = grant.is_some() && !needs_new_edit;
    let card = card_box("chat-review-card", cx)
        .child(
            wrap_bar()
                .items_start()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .flex_basis(px(220.))
                        .min_w_0()
                        .gap_0p5()
                        .child(section_heading_sm(patch.headline.clone()))
                        .child(muted_xs(sources_text, cx)),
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
        .child(col().gap_1().children(file_rows))
        .when(can_check, |el| {
            el.child(render_guest_check_section(
                thread, patch, grant, view_ctx, cx,
            ))
        })
        .child(render_review_action_bar(
            view_ctx,
            grant.is_some(),
            needs_new_edit,
            (
                selected_count,
                can_apply,
                can_undo,
                needs_review_again,
                cloak_ui_kit::SHOW_BREAK_UI && is_sample && has_any_pending && !has_conflict,
            ),
            cx,
        ));
    col()
        .gap_2()
        .flex_shrink_0()
        .child(card.min_h(px(240.)))
        .when(can_check, |panel| {
            panel.child(super::render_guest_check_comparison_card(
                thread,
                patch,
                grant,
                find_input,
                view_ctx.service,
                view_ctx.parent,
                cx,
            ))
        })
}

fn render_staged_file_row(
    idx: usize,
    edit: &StagedFileEdit,
    is_ba_open: bool,
    selectable: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let path = edit.rel_path.clone();
    let preview_path = path.clone();
    let service = view_ctx.service.clone();
    let parent = view_ctx.parent.clone();
    wrap_bar()
        .id(format!("chat-staged-file-{idx}"))
        .px_2()
        .py_1p5()
        .justify_between()
        .rounded_sm()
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
                        .disabled(!selectable || edit.status != StagedFileStatus::Pending)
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
                                .child(middle_truncate(&edit.rel_path, 34)),
                        )
                        .child(muted_xs(
                            format!(
                                "{} · {}",
                                middle_truncate(&edit.summary, 42),
                                edit.status.label()
                            ),
                            cx,
                        )),
                ),
        )
        .child(diff_toggle(
            view_ctx.ui,
            format!("chat-staged-ba-{idx}"),
            pick(is_ba_open, "Hide before/after", "Before / After"),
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
    toggle_xsmall_btn(id, label, false).on_click(move |_, _, cx| {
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
        toggle_xsmall_btn(id, label, state.diff_mode == mode).on_click(move |_, _, cx| {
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
        pick(soft_wrap, "Wrap: On", "Wrap: Off"),
        |state| {
            state.diff_soft_wrap = !state.diff_soft_wrap;
        },
    );
    col()
        .id("chat-exact-diff-container")
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(section_heading_xs("Exact changes"))
                .child(row_wrap().gap_1().children(mode_btns).child(wrap)),
        )
        .child(
            div()
                .w_full()
                .h(px(200.))
                .rounded_sm()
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
    connected: bool,
    needs_new_edit: bool,
    flags: (usize, bool, bool, bool, bool),
    cx: &App,
) -> Div {
    let (selected_count, can_apply, can_undo, needs_review_again, show_sim_edit) = flags;
    let small = |id: &'static str, label: &'static str| Button::new(id).small().label(label);
    let discard = service_button(
        view_ctx,
        small("chat-review-discard", "Discard").ghost(),
        DesktopService::workspace_discard_staged_patch,
    );
    let row = h_flex()
        .w_full()
        .pt_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .gap_2()
        .items_center()
        .flex_wrap();
    let undo = |el: Div| {
        el.child(patch_button(
            view_ctx,
            small("chat-review-undo", "Undo").ghost(),
            |service| patch_message(service.workspace_undo_last_apply(), "Undo refused"),
        ))
    };
    if needs_new_edit {
        return row.child(discard).when(can_undo, undo);
    }
    if !connected {
        let ui = view_ctx.ui.clone();
        return row
            .child(
                small("chat-review-folder", "Choose original folder")
                    .primary()
                    .on_click(move |_, _, cx| {
                        ui.update(cx, |state, cx| {
                            state.folder_picker_open = true;
                            cx.notify();
                        })
                    }),
            )
            .child(discard);
    }
    row.child(patch_button(
        view_ctx,
        small("chat-review-apply", "Apply changes")
            .primary()
            .disabled(!can_apply),
        |service| patch_message(service.workspace_apply_staged_patch(), "Apply refused"),
    ))
    .child(service_button(
        view_ctx,
        small("chat-review-run-checks", "Run checks")
            .ghost()
            .disabled(selected_count == 0),
        DesktopService::workspace_request_guest_check,
    ))
    .child(discard)
    .when(can_undo, undo)
    .when(needs_review_again, |el| {
        el.child(patch_button(
            view_ctx,
            small("chat-review-again", "Review again").primary(),
            |service| {
                patch_message(
                    service.workspace_review_again(),
                    "Could not refresh the review",
                )
            },
        ))
    })
    .when(show_sim_edit, |el| {
        el.child(patch_button(
            view_ctx,
            Button::new("chat-review-sim-external-edit")
                .xsmall()
                .ghost()
                .label("Simulate external edit"),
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
    let previous_check = |detail: String| {
        banner(
            NoticeTone::SecurityOrange,
            "Previous check · Selection, options, files or access changed",
            detail,
            cx,
        )
    };
    let button = |id: &'static str, label: &'static str| Button::new(id).xsmall().label(label);
    let mut footer = None;
    let notice = match &patch.guest_check {
        GuestCheckState::NotRun => banner(
            NoticeTone::Neutral,
            "Isolated Linux check · Not run",
            "Runs against the staged copy only with network off. Click Run checks to inspect command scope.",
            cx,
        ),
        GuestCheckState::AwaitingApproval {
            command,
            files_copied,
            candidate_digest,
            host_backend,
        } => {
            let actions = h_flex()
                .gap_2()
                .flex_wrap()
                .child(service_button(
                    view_ctx,
                    button("chat-guest-approve-run", "Approve & Run checks").primary(),
                    DesktopService::workspace_approve_and_run_guest_check,
                ))
                .child(service_button(
                    view_ctx,
                    button("chat-guest-cancel-run", "Cancel").ghost(),
                    DesktopService::workspace_cancel_guest_check,
                ));
            footer = Some(actions.into_any_element());
            banner(
                NoticeTone::SecurityOrange,
                "Run the project checks in an isolated Linux environment?",
                format!(
                    "Backend: {host_backend} · Network: OFF · Changes cannot write back automatically.\n\
                     Command: `{command}` · Copied: {} · Candidate: {}",
                    files_copied.join(", "),
                    middle_truncate(candidate_digest, 16)
                ),
                cx,
            )
        }
        GuestCheckState::Running {
            command,
            candidate_digest,
        } => {
            let stop = service_button(
                view_ctx,
                button("chat-guest-stop-running", "Stop guest check").danger(),
                DesktopService::workspace_cancel_guest_check,
            );
            footer = Some(stop.into_any_element());
            banner(
                NoticeTone::Neutral,
                "Running in isolated networkless Linux guest...",
                format!(
                    "Command: `{command}` · Candidate: {}",
                    middle_truncate(candidate_digest, 16)
                ),
                cx,
            )
        }
        GuestCheckState::Passed {
            candidate_digest,
            command,
            summary,
            stdout,
        } => {
            let digest = middle_truncate(candidate_digest, 16);
            if report_stale {
                previous_check(format!(
                    "Prior pass (`{command}`, candidate {digest}) no longer matches the current selection, \
                     disk files, or folder access. Run checks again before relying on it.\n\
                     {summary} · Output: {stdout}"
                ))
            } else {
                banner(
                    NoticeTone::LiveGreen,
                    format!("Isolated Linux check passed · `{command}`"),
                    format!("{summary}\nCandidate: {digest} · Output: {stdout}"),
                    cx,
                )
            }
        }
        GuestCheckState::Failed {
            candidate_digest,
            command,
            exit_code,
            stdout,
        } => {
            let digest = middle_truncate(candidate_digest, 16);
            if report_stale {
                previous_check(format!(
                    "Prior failure (exit {exit_code}, `{command}`, candidate {digest}) no longer matches \
                     the current selection, disk files, or folder access. Run checks again.\n\
                     Output: {stdout}"
                ))
            } else {
                banner(
                    NoticeTone::ErrorRed,
                    format!("Isolated Linux check failed (exit {exit_code}) · `{command}`"),
                    format!("Candidate: {digest} · Output: {stdout}"),
                    cx,
                )
            }
        }
        GuestCheckState::Cancelled => banner(
            NoticeTone::Neutral,
            "Isolated Linux check cancelled",
            "Writable guest layer destroyed; host files untouched.",
            cx,
        ),
        GuestCheckState::Stale { prior_digest } => previous_check(format!(
            "Prior digest {} no longer matches the current selection, disk files, or folder access. \
             Run checks again if needed.",
            middle_truncate(prior_digest, 16)
        )),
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
            let title = if can_setup || has_backend {
                format!("Isolated Linux checks unavailable on {os_label}")
            } else {
                format!("Isolated Linux checks not yet available on {os_label}")
            };
            let foot = if can_setup {
                let (parent, link) = (view_ctx.parent.clone(), setup_link.clone());
                let setup = button("chat-guest-setup-link", "Set up isolated checks")
                    .primary()
                    .on_click(move |_, window, cx| {
                        parent.update(cx, |workspace, cx| {
                            if workspace.apply_deep_link(&link, window, cx) {
                                local_ui_entity(&workspace.window_id, cx).update(
                                    cx,
                                    |state, cx| {
                                        state.return_deep_link =
                                            Some(("Chat Review", "cloak://chat"));
                                        cx.notify();
                                    },
                                );
                            }
                        });
                    });
                wrap_bar()
                    .child(setup)
                    .child(
                        muted_xs("Your changes are still available for review.", cx).max_w_full(),
                    )
                    .into_any_element()
            } else {
                let msg = unavailable_host_footer_note(host_os, apple_silicon_host);
                muted_xs(msg, cx).into_any_element()
            };
            footer = Some(foot);
            banner(NoticeTone::SecurityOrange, title, reason.clone(), cx)
        }
    };
    col()
        .id("chat-guest-check-panel")
        .gap_1p5()
        .child(notice)
        .children(footer)
}

fn friendly_host_os_label(host_os: &str) -> &str {
    match host_os.to_ascii_lowercase().as_str() {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        _ => host_os,
    }
}

fn unavailable_host_footer_note(host_os: &str, apple_silicon_host: bool) -> &'static str {
    if apple_silicon_host {
        "Use a signed Cloak app bundle with Apple Silicon Virtualization helpers to run isolated \
         checks. Reading, diff review, applying changes, and undo stay fully available."
    } else if host_os.eq_ignore_ascii_case("linux") {
        "Linux (x86_64/aarch64) runs isolated checks via KVM (/dev/kvm) and a pinned Firecracker \
         VM with network off (no host shell fallback). Reading, diff review, applying changes, \
         and undo stay fully available."
    } else if host_os.eq_ignore_ascii_case("windows") {
        "Windows (x64) runs isolated checks via Hyper-V HCS (computecore.dll) and AF_HYPERV using \
         a verified helper with network off (no host shell fallback; WSL2 untouched). Reading, \
         diff review, applying changes, and undo stay fully available."
    } else if host_os.eq_ignore_ascii_case("macos") {
        "On macOS, isolated Linux checks require Apple Silicon (arm64) Virtualization support. \
         Reading, diff review, applying changes, and undo stay fully available."
    } else {
        "No isolated Linux check backend is supported on this host. Reading, diff review, \
         applying changes, and undo stay fully available."
    }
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
    let short = middle_truncate(&edit.rel_path, 32);
    let pane = |id: &'static str, label: &str, text: &str| {
        v_flex()
            .flex_1()
            .flex_basis(px(220.))
            .min_w_0()
            .p_2()
            .gap_1()
            .rounded_sm()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .child(section_heading_xs(format!("{label} · {short}")))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(SelectableText::new(id, text.to_owned())),
            )
    };
    wrap_bar()
        .id("chat-before-after-panel")
        .items_start()
        .child(pane("chat-ba-before", "Before", &edit.original_text))
        .child(pane("chat-ba-after", "After", &edit.proposed_text))
}

fn service_button<ResultType: 'static>(
    view_ctx: &ChatViewCtx<'_>,
    button: Button,
    action: fn(&DesktopService) -> ResultType,
) -> Button {
    let service = view_ctx.service.clone();
    let parent = view_ctx.parent.clone();
    button.on_click(move |_, _, cx| {
        action(&service);
        parent.update(cx, |_, cx| cx.notify());
    })
}

fn patch_button(
    view_ctx: &ChatViewCtx<'_>,
    button: Button,
    action: impl Fn(&DesktopService) -> String + 'static,
) -> Button {
    let service = view_ctx.service.clone();
    let parent = view_ctx.parent.clone();
    let ui = view_ctx.ui.clone();
    button.on_click(move |_, _, cx| {
        let message = action(&service);
        ui.update(cx, |state, cx| {
            state.bump_gen_and_toast(message);
            cx.notify();
        });
        parent.update(cx, |_, cx| cx.notify());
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
        Err(cloak_desktop_service::ServiceError::Runtime(message)) => message,
        Err(err) => format!("{err_prefix}: {err}"),
    }
}
