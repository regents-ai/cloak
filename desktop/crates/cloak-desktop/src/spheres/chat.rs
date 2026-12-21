//! Unified Chat & Nanocode Desktop Agent workspace (`PRD §1.2, §4, §6-§11`, `WP-2A`).

mod break_ui;
mod details;
mod picker;
pub(crate) mod popout;
pub use popout::{
    close_all_popouts_for_lock, flush_all_locked_windows, has_pending_dock_for_window,
    is_chat_popout,
};
mod review;
pub mod saved_work;
mod sidebar;
mod state;

use self::break_ui::{ChatRenderData, build_worst_case_data, synth_huge_message};
use self::details::render_details_drawer;
use self::picker::{
    render_missing_model_card, render_route_lock_banner, render_two_part_route_picker,
};
use self::popout::PopOutCommand;
use self::review::render_review_card;
use self::saved_work::SavedWork;
use self::sidebar::render_thread_sidebar;
use self::state::{ChatUiState, ChatViewCtx, load_sidebar_open, set_sidebar_open};
pub(crate) use self::state::{is_chat_narrow_320, toggle_chat_narrow_320};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::voice::{DictationState, PlaybackState, VoicePackState};
use cloak_desktop_service::domains::workspace_agent::catalog::ROUTE_CATALOG;
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    CheckOutcome, CheckRecipe, CheckReport, format_command_line, is_javascript,
};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::domains::workspace_agent::project_commit::{
    FileDiskState, FileRecoveryStatus, ReviewState,
};
use cloak_desktop_service::{
    AgentRunState, ChatMode, ConversationThread, DesktopService, GuestCheckState,
    MessageCompletionStatus, ProjectGrant, StagedPatch, WorkspaceMessage, compute_check_binding,
    is_check_report_stale,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute, LocalSubRoute, RegentsSubRoute};
use cloak_ui_kit::{
    AgentDetailsSpec, BrandLogo, BreakUiMode, ElementTier, INPUT_MAX_NAME, LucideIcon, NoticeTone,
    PrivacyBadgeTone, SHOW_BREAK_UI, agent_details_badge, agent_details_tooltip_text, brand_logo,
    break_ui_mode_for, capped_input, end_truncate, format_thousands, format_usd_micros,
    human_plural, input_bar, lucide_icon, middle_truncate, notice_banner, privacy_pill,
    zk_api_circle_mark,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, TextareaState},
    live_region::LiveRegion,
    message_scroller::MessageScroller,
    text::{SelectionFormat, TextView},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

pub(crate) fn completion_status_suffix(status: Option<MessageCompletionStatus>) -> &'static str {
    match status {
        Some(MessageCompletionStatus::Stopped) => " · Stopped",
        Some(MessageCompletionStatus::Interrupted) => " · Interrupted",
        None => "",
    }
}

const CHAT_POSTURE_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "chat.posture_pill",
    tier: ElementTier::Notice,
    boundary: "Effective thread privacy posture and active project grant scope",
    mcp_tools: &["cloak_get_profile", "cloak_get_projects"],
};

const CHAT_MODEL_PICKER_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "chat.model_picker",
    tier: ElementTier::Action,
    boundary: "First-turn route lock; local models run on-device, cloud obeys SecurityProfile",
    mcp_tools: &["cloak_models_matrix", "cloak_models_adopt_scan"],
};

fn prompt_chat_path(
    options: PathPromptOptions,
    parent: Entity<WorkspaceWindow>,
    window: &mut Window,
    cx: &mut App,
    on_pick: impl FnOnce(std::path::PathBuf, &mut Window, &mut App) + 'static,
) {
    let blocked =
        parent.read(cx).session.read(cx).locked || parent.read(cx).is_any_break_ui_active(cx);
    if blocked {
        return;
    }
    let win_handle = window.window_handle();
    let rx = cx.prompt_for_paths(options);
    cx.spawn(async move |cx| {
        let picked = rx.await.ok().and_then(|r| r.ok()).flatten();
        let Some(path) = picked.and_then(|mut v| v.pop()) else {
            return;
        };
        let _ = cx.update_window(win_handle, |_, window, cx| {
            let still_blocked = parent.read(cx).session.read(cx).locked
                || parent.read(cx).is_any_break_ui_active(cx);
            if !still_blocked {
                on_pick(path, window, cx);
            }
        });
    })
    .detach();
}

fn prompt_chat_path_into_input(
    options: PathPromptOptions,
    input: Entity<InputState>,
    ui: Entity<ChatUiState>,
    parent: Entity<WorkspaceWindow>,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = &ui;
    let par_done = parent.clone();
    prompt_chat_path(options, parent, window, cx, move |path, window, cx| {
        let display = path.to_string_lossy().into_owned();
        input.update(cx, |st, cx| st.set_value(display, window, cx));
        par_done.update(cx, |_, cx| cx.notify());
    });
}

impl WorkspaceWindow {
    pub(crate) fn render_chat_sphere(&self, cx: &mut Context<Self>) -> impl IntoElement {
        ChatSphereSurface {
            parent: cx.entity().clone(),
            service: self.service.clone(),
            chat_input: self.chat_input.clone(),
            saved_work: self.saved_work.clone(),
            session: self.session.clone(),
            prefs_header: self.render_chat_preferences_header(cx).into_any_element(),
        }
    }
}

#[derive(IntoElement)]
struct ChatSphereSurface {
    parent: Entity<WorkspaceWindow>,
    service: DesktopService,
    chat_input: Entity<TextareaState>,
    saved_work: Entity<SavedWork>,
    session: Entity<AppSession>,
    prefs_header: AnyElement,
}

impl RenderOnce for ChatSphereSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let win_id = self.parent.read(cx).window_id.clone();
        let saved_sidebar_open = load_sidebar_open(&win_id, window, cx);
        let ui = window.use_keyed_state("cloak-chat-ui-state", cx, |window, cx| {
            let mut st = ChatUiState::new(window, cx);
            st.sidebar_open = saved_sidebar_open;
            st
        });
        // Leave room for the rail, thread list, details and a usable editor.
        let viewport = window.viewport_size();
        let narrow_320 = is_chat_narrow_320(&win_id, cx);
        let compact = narrow_320
            || viewport.width < px(626.) + cx.theme().font_size * 18.
            || viewport.height < cx.theme().font_size * 33.;
        let tight = narrow_320 || viewport.width < px(72.) + cx.theme().font_size * 28.;
        let was_compact = window.use_keyed_state("cloak-chat-was-compact", cx, |_, _| false);
        if *was_compact.read(cx) != compact {
            was_compact.update(cx, |v, _| *v = compact);
            ui.update(cx, |u, _| {
                u.sidebar_open = !compact && saved_sidebar_open;
                u.details_open = false;
                u.compact_controls_open = false;
            });
        }
        let live_toggle_seq = self.parent.read(cx).chat_sidebar_toggle_seq;
        let last_toggle_seq =
            window.use_keyed_state("cloak-chat-sidebar-toggle-seq", cx, |_, _| live_toggle_seq);
        if *last_toggle_seq.read(cx) != live_toggle_seq {
            last_toggle_seq.update(cx, |seq, _| *seq = live_toggle_seq);
            let next = ui.update(cx, |u, _| {
                u.sidebar_open = !u.sidebar_open;
                if compact {
                    u.details_open = false;
                    u.compact_controls_open = false;
                }
                u.sidebar_open
            });
            if !compact {
                set_sidebar_open(&win_id, next, window, cx);
            }
        }
        let find_input = window.use_keyed_state("cloak-chat-guest-find-input", cx, |window, cx| {
            capped_input(
                window,
                cx,
                "Text to find inside selected files...",
                INPUT_MAX_NAME,
            )
        });
        let ws = self.service.workspace_agent_snapshot();
        let voice_snap = self.service.voice_snapshot();
        let sess = self.session.read(cx).clone();
        let prev_svc_gen = ui.read(cx).last_service_generation;
        if sess.locked || (prev_svc_gen != 0 && prev_svc_gen != sess.service_generation) {
            ui.update(cx, |u, cx| {
                u.reset_for_lock(&self.service, &find_input, window, cx);
                u.last_service_generation = sess.service_generation;
            });
        } else if prev_svc_gen == 0 {
            ui.update(cx, |u, _| {
                u.last_service_generation = sess.service_generation;
            });
        }
        if sess.locked {
            return v_flex()
                .id("chat-sphere-locked")
                .size_full()
                .items_center()
                .justify_center()
                .bg(cx.theme().background)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Cloak is locked."),
                )
                .into_any_element();
        }
        let break_mode = break_ui_mode_for(&win_id, cx);
        let raw_sidebar_open = ui.read(cx).sidebar_open;
        let raw_details_open = ui.read(cx).details_open;
        let compact_controls_open = ui.read(cx).compact_controls_open;
        let sidebar_open = raw_sidebar_open && !compact;
        let details_open = raw_details_open && !compact;
        let show_prefs_strip = ui.read(cx).show_prefs_strip;
        let toast_text = ui.read(cx).status_toast.as_ref().map(|(_, t)| t.clone());

        let render_data = build_worst_case_data(ws.active_thread.as_ref(), break_mode)
            .unwrap_or_else(|| {
                let active = ws.active_thread.clone();
                let count = active.as_deref().map_or(0, |t| t.messages.len());
                ChatRenderData {
                    thread_key: format!("live:{}", ws.active_thread_id),
                    thread_summaries: ws.thread_summaries.clone(),
                    active_thread: active,
                    virtual_message_count: count,
                    is_huge_virtual_10k: false,
                    huge_patch_override: None,
                }
            });

        // Synchronize GPUI Kit virtualized scroller and cached DiffState (only recomputes diff
        // string when `(patch_id, candidate_digest)` actually changes!).
        let active_patch_for_sync = render_data.huge_patch_override.as_ref().or_else(|| {
            render_data
                .active_thread
                .as_deref()
                .and_then(|t| t.staged_patch.as_ref())
        });
        let diff_sync_args = active_patch_for_sync.and_then(|p| {
            ui.read(cx)
                .needs_diff_sync(&p.patch_id, &p.candidate_digest)
                .then(|| {
                    (
                        p.patch_id.clone(),
                        p.candidate_digest.clone(),
                        p.combined_unified_diff(),
                    )
                })
        });
        // Preserve prior thread's draft on external thread switch (e.g. Work -> Chat handoff),
        // resync composer after a bound pop-out closes/docks, AND restore any draft rolled back
        // by an async `NotSent` runtime failure.
        if break_mode == BreakUiMode::Normal {
            let prev_draft_tid = ui.read(cx).active_draft_thread_id.clone();
            if prev_draft_tid != ws.active_thread_id {
                let next_tid = ws.active_thread_id.clone();
                ui.update(cx, |u, cx| {
                    u.on_thread_changed(next_tid, &self.service, window, cx);
                });
                self.saved_work
                    .update(cx, |e, cx| e.bind(&ws.active_thread_id, window, cx));
            }
            // Refresh whole-thread Unicode sidebar search cache ONLY when query, thread revision,
            // active thread ID, pop-out ownership, or live active composer draft changes (off-lock
            // scan with live draft override so erasing a saved draft eliminates ghost matches).
            let search_raw = ui.read(cx).search_input.read(cx).value().to_string();
            let draft_now = self.chat_input.read(cx).value().to_string();
            let active_popped_out = !ws.active_thread_id.is_empty()
                && popout::is_thread_popped_out(&ws.active_thread_id, cx);
            let needs_search_refresh = {
                let u = ui.read(cx);
                u.search_cache_query != search_raw
                    || u.search_cache_revision != ws.search_revision
                    || (!search_raw.trim().is_empty()
                        && (u.search_cache_live_draft != draft_now
                            || u.search_cache_active_thread_id != ws.active_thread_id
                            || u.search_cache_active_popped_out != active_popped_out))
            };
            if needs_search_refresh {
                let q_norm = normalize_search_text(&search_raw);
                let search_gen = ui.update(cx, |u, _| {
                    u.search_cache_query = search_raw.clone();
                    u.search_cache_revision = ws.search_revision;
                    u.search_cache_live_draft = draft_now.clone();
                    u.search_cache_active_thread_id = ws.active_thread_id.clone();
                    u.search_cache_active_popped_out = active_popped_out;
                    u.search_cache_gen = u.search_cache_gen.saturating_add(1);
                    if q_norm.is_empty() {
                        u.search_cache_matched_ids = None;
                    }
                    u.search_cache_gen
                });
                if !q_norm.is_empty() {
                    let svc = self.service.clone();
                    let active_tid = ws.active_thread_id.clone();
                    let weak_ui = ui.downgrade();
                    let weak_sess = self.session.downgrade();
                    let win_handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let matched = cx
                            .background_executor()
                            .spawn(async move {
                                // When the active thread is popped out, its live draft lives in the
                                // pop-out window (synced into service `t.draft`), not `chat_input`.
                                let ov = (!active_tid.is_empty() && !active_popped_out)
                                    .then_some((active_tid.as_str(), draft_now.as_str()));
                                svc.workspace_search_thread_ids_with_draft(&search_raw, ov)
                            })
                            .await;
                        let locked = weak_sess.read_with(cx, |s, _| s.locked).unwrap_or(true);
                        let mut updated = false;
                        let _ = weak_ui.update(cx, |u, cx| {
                            if !locked && u.search_cache_gen == search_gen {
                                u.search_cache_matched_ids = Some(matched);
                                updated = true;
                                cx.notify();
                            }
                        });
                        if updated {
                            let _ = win_handle.update(cx, |_, window, _| window.refresh());
                        }
                    })
                    .detach();
                }
            }
        }
        if let Some(active_gen) = ui.read(cx).dictation_generation {
            let current_input = self.chat_input.read(cx).value().to_string();
            let last_synced = ui.read(cx).last_synced_dictated_draft.clone();
            match &voice_snap.dictation_state {
                DictationState::Listening {
                    composed_draft,
                    generation,
                    ..
                } if *generation == active_gen => {
                    if current_input != last_synced {
                        // User manually edited draft while listening: sync into service first so
                        // subsequent dictation chunks append instead of clobbering manual edits.
                        self.service
                            .voice_sync_live_draft(active_gen, &current_input);
                        ui.update(cx, |u, _| {
                            u.last_synced_dictated_draft = current_input;
                        });
                    } else if composed_draft != &last_synced {
                        let next_draft = composed_draft.clone();
                        self.saved_work
                            .update(cx, |e, cx| e.set_draft(next_draft.clone(), window, cx));
                        ui.update(cx, |u, _| {
                            u.last_synced_dictated_draft = next_draft;
                        });
                    }
                }
                DictationState::Error { reason } => {
                    let msg = reason.clone();
                    ui.update(cx, |u, _| {
                        u.dictation_generation = None;
                        u.bump_gen_and_toast(msg);
                    });
                }
                DictationState::Idle => {
                    if let Some((done_gen, final_draft)) = &voice_snap.dictation_last_completed
                        && *done_gen == active_gen
                        && current_input == last_synced
                        && final_draft != &last_synced
                    {
                        let next_draft = final_draft.clone();
                        self.saved_work
                            .update(cx, |e, cx| e.set_draft(next_draft.clone(), window, cx));
                        ui.update(cx, |u, _| {
                            u.last_synced_dictated_draft = next_draft;
                        });
                    }
                    ui.update(cx, |u, _| {
                        u.dictation_generation = None;
                    });
                }
                DictationState::Listening { .. } => {
                    // Another surface superseded our dictation generation; detach cleanly.
                    ui.update(cx, |u, _| {
                        u.dictation_generation = None;
                    });
                }
            }
        }
        match &voice_snap.playback_state {
            PlaybackState::Error { reason } => {
                if ui.read(cx).last_playback_error.as_deref() != Some(reason.as_str()) {
                    let msg = reason.clone();
                    ui.update(cx, |u, _| {
                        u.last_playback_error = Some(msg.clone());
                        u.bump_gen_and_toast(msg);
                    });
                }
            }
            _ => {
                if ui.read(cx).last_playback_error.is_some() {
                    ui.update(cx, |u, _| {
                        u.last_playback_error = None;
                    });
                }
            }
        }
        let live_thread = (break_mode == BreakUiMode::Normal && !ws.active_thread_id.is_empty())
            .then_some(ws.active_thread_id.as_str());
        let returned = live_thread.and_then(|id| popout::take_returned_scroll(id, cx));
        ui.update(cx, |u, cx| {
            u.sync_scroller(&render_data, returned, cx);
            if let Some((pid, dig, diff_txt)) = diff_sync_args {
                u.sync_diff(&pid, &dig, &diff_txt, cx);
            }
        });
        if let Some(id) = live_thread {
            popout::record_main_scroll_top(id, ui.read(cx).scroller.position(cx), cx);
        }

        let active_thread_arc = render_data.active_thread.clone();
        let active_thread = active_thread_arc.as_deref();
        let active_grant = active_thread.and_then(|t| {
            t.project_grant_id
                .as_deref()
                .and_then(|gid| ws.grants.iter().find(|g| g.id == gid))
        });

        let live_announcement = build_live_announcement(active_thread);
        let view_ctx = ChatViewCtx {
            ws: &ws,
            voice: &voice_snap,
            sess: &sess,
            ui: &ui,
            chat_input: &self.chat_input,
            saved_work: &self.saved_work,
            service: &self.service,
            parent: &self.parent,
        };

        let top_bar = render_top_workspace_bar(active_thread, active_grant, &view_ctx, compact, cx);
        let prefs_header = self.prefs_header;
        let compact_title = active_thread
            .map(|t| end_truncate(&t.title, 20))
            .unwrap_or_else(|| "Chat".into());
        let compact_header = compact.then(|| {
            let ui_s = ui.clone();
            let ui_d = ui.clone();
            let ui_t = ui.clone();
            let has_thread = active_thread.is_some();
            h_flex()
                .id("chat-compact-header")
                .w_full()
                .min_w_0()
                .px_2()
                .py_1p5()
                .gap_1()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_semibold()
                        .truncate()
                        .child(compact_title),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_1()
                        .child(
                            self::state::toggle_xsmall_btn(
                                "chat-compact-threads",
                                "Threads",
                                raw_sidebar_open,
                            )
                            .on_click(move |_, _, cx| {
                                ui_s.update(cx, |u, cx| {
                                    u.sidebar_open = !u.sidebar_open;
                                    if u.sidebar_open {
                                        u.details_open = false;
                                        u.compact_controls_open = false;
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            self::state::toggle_xsmall_btn(
                                "chat-compact-details",
                                "Details",
                                raw_details_open && has_thread,
                            )
                            .disabled(!has_thread)
                            .on_click(move |_, _, cx| {
                                ui_d.update(cx, |u, cx| {
                                    u.details_open = !u.details_open;
                                    if u.details_open {
                                        u.sidebar_open = false;
                                        u.compact_controls_open = false;
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            self::state::toggle_xsmall_btn(
                                "chat-compact-tools",
                                "Tools",
                                compact_controls_open,
                            )
                            .on_click(move |_, _, cx| {
                                ui_t.update(cx, |u, cx| {
                                    u.compact_controls_open = !u.compact_controls_open;
                                    if u.compact_controls_open {
                                        u.sidebar_open = false;
                                        u.details_open = false;
                                    }
                                    cx.notify();
                                });
                            }),
                        ),
                )
        });

        let mut split = h_flex()
            .id("chat-workspace-split")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden();
        let dictate = dictation_toggle(&view_ctx);
        let mut body = v_flex()
            .id("chat-sphere-surface")
            .track_focus(&self.parent.read(cx).window_focus)
            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                let k = &event.keystroke;
                let primary = if cfg!(target_os = "macos") {
                    k.modifiers.platform
                } else {
                    k.modifiers.control
                };
                if primary && k.modifiers.shift && !k.modifiers.alt && k.key == "d" {
                    if !event.is_held {
                        dictate(w, cx);
                    }
                    cx.stop_propagation();
                }
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(
                LiveRegion::new("chat-run-live-region", live_announcement)
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            );
        if let Some(hdr) = compact_header {
            body = body.child(hdr);
            if raw_sidebar_open {
                split = split.child(render_thread_sidebar(
                    &render_data.thread_summaries,
                    active_thread,
                    true,
                    &view_ctx,
                    cx,
                ));
            } else if raw_details_open && let Some(t) = active_thread {
                split = split.child(render_details_drawer(t, active_grant, true, &view_ctx, cx));
            } else if compact_controls_open {
                split = split.child(
                    v_flex()
                        .id("chat-compact-tools-pane")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .p_2()
                        .gap_2()
                        .child(top_bar)
                        .when(show_prefs_strip, |el| el.child(prefs_header)),
                );
            } else {
                split = split.child(render_center_column(
                    &render_data,
                    active_thread,
                    active_grant,
                    &find_input,
                    &view_ctx,
                    tight,
                    cx,
                ));
            }
        } else {
            body = body.child(top_bar).when(show_prefs_strip, |el| {
                el.child(div().w_full().min_w_0().px_3().pt_2().child(prefs_header))
            });
            split = split
                .when(sidebar_open, |el| {
                    el.child(render_thread_sidebar(
                        &render_data.thread_summaries,
                        active_thread,
                        false,
                        &view_ctx,
                        cx,
                    ))
                })
                .child(render_center_column(
                    &render_data,
                    active_thread,
                    active_grant,
                    &find_input,
                    &view_ctx,
                    tight,
                    cx,
                ))
                .when(details_open, |el| {
                    if let Some(t) = active_thread {
                        el.child(render_details_drawer(t, active_grant, false, &view_ctx, cx))
                    } else {
                        el
                    }
                });
        }
        let body = body
            .when_some(toast_text, |el, msg| {
                el.child(
                    div().px_3().pt_1().child(
                        div()
                            .id("chat-status-toast")
                            .max_h(viewport.height * 0.16)
                            .overflow_y_scroll()
                            .px_2p5()
                            .py_1()
                            .rounded_sm()
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(msg),
                    ),
                )
            })
            .child(split);

        if narrow_320 {
            div()
                .size_full()
                .flex()
                .justify_center()
                .bg(cx.theme().secondary)
                .child(
                    div()
                        .w(px(320.))
                        .h_full()
                        .border_x_1()
                        .border_color(cx.theme().border)
                        .overflow_hidden()
                        .child(body),
                )
                .into_any_element()
        } else {
            body.into_any_element()
        }
    }
}

fn chat_route_brand_mark(route_id: &str, size_px: f32, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let logo = match route_id {
        "zkapi" => return zk_api_circle_mark(size_px, cx),
        "gray" => return super::cloud::gray_brand_mark(size_px, cx),
        "near" => Some(BrandLogo::Near),
        "phala" => Some(BrandLogo::Phala),
        "venice" => Some(BrandLogo::Venice),
        "surplus" => Some(BrandLogo::Surplus),
        "tempo" => Some(BrandLogo::Boundless),
        "pearl" => Some(BrandLogo::Pearl),
        "prime_inference" => Some(BrandLogo::Prime),
        "openrouter" => Some(BrandLogo::OpenRouter),
        "engy" => Some(BrandLogo::Engy),
        "deepinfra" => Some(BrandLogo::DeepInfra),
        "akashml" => Some(BrandLogo::AkashMl),
        "malibu" => Some(BrandLogo::Malibu),
        "antseed" => Some(BrandLogo::Antseed),
        "chutes" => Some(BrandLogo::Chutes),
        "blackthorn" => Some(BrandLogo::Blackthorn),
        "orbio_incognito" | "orbio_gateway" => Some(BrandLogo::Orbio),
        "opengradient_private" | "opengradient_verified" => Some(BrandLogo::OpenGradient),
        _ => None,
    };
    if let Some(mark) = logo {
        brand_logo(mark, size_px, is_dark)
    } else {
        lucide_icon(LucideIcon::Laptop, size_px)
            .text_color(cx.theme().muted_foreground)
            .into_any_element()
    }
}

fn render_picker_brand_strip(
    thread: &ConversationThread,
    selected_group: &str,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let profile = view_ctx.sess.security_profile;
    let offline = view_ctx.sess.offline_session_enforced;
    let active_route = thread
        .locked_route
        .as_ref()
        .map(|l| l.route_id.as_str())
        .unwrap_or(thread.selected_route_id.as_str());
    let first_local = view_ctx
        .ws
        .local_models
        .iter()
        .find(|m| m.running || (m.installed && m.runnable_on_host))
        .or_else(|| view_ctx.ws.local_models.first());
    h_flex()
        .id("chat-picker-brand-strip")
        .w_full()
        .min_w_0()
        .px_2()
        .py_1p5()
        .gap_1p5()
        .flex_wrap()
        .items_center()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .children(
            ROUTE_CATALOG
                .iter()
                .filter(|r| r.provider_group == selected_group)
                .map(|r| {
                    let is_active = r.route_id == active_route;
                    let allowed = r.is_allowed(profile, offline);
                    let target_model: Option<(String, String)> = if r.route_id == "local" {
                        first_local.map(|m| (m.model_id.clone(), m.display_name.clone()))
                    } else if r.route_id == "blackthorn"
                        && let Some(model) =
                            view_ctx.service.blackthorn_live_models().into_iter().next()
                    {
                        Some(picker::blackthorn_model_choice(&model))
                    } else {
                        r.models
                            .first()
                            .map(|m| (m.id.to_owned(), m.display_name.to_owned()))
                    };
                    let can_select = allowed && target_model.is_some();
                    let svc = view_ctx.service.clone();
                    let par = view_ctx.parent.clone();
                    let ui_c = view_ctx.ui.clone();
                    let rid = r.route_id.to_owned();
                    let is_cloud = r.is_cloud;
                    let mut chip = Button::new(format!("chat-picker-brand-{}", r.route_id))
                        .xsmall()
                        .disabled(!can_select)
                        .accessibility_label(r.display_name)
                        .on_click(move |_, _, cx| {
                            if let Some((mid, mname)) = target_model.as_ref() {
                                let _ = svc.workspace_request_route_change_with_id(
                                    &rid,
                                    Some(mid),
                                    mname,
                                    is_cloud,
                                );
                                ui_c.update(cx, |u, cx| {
                                    u.picker_open = false;
                                    cx.notify();
                                });
                                par.update(cx, |_, cx| cx.notify());
                            }
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .when(!allowed, |d| d.opacity(0.45))
                                .child(chat_route_brand_mark(r.route_id, 14.0, cx))
                                .child(
                                    div()
                                        .text_xs()
                                        .when(is_active, |d| d.font_semibold())
                                        .child(r.display_name),
                                ),
                        );
                    chip = if is_active {
                        chip.primary()
                    } else {
                        chip.ghost()
                    };
                    chip
                }),
        )
}

fn build_live_announcement(thread: Option<&ConversationThread>) -> String {
    let Some(t) = thread else {
        return "No active conversation.".into();
    };
    match &t.run_state {
        AgentRunState::Ready => String::new(),
        AgentRunState::Preparing => "Preparing request.".into(),
        AgentRunState::Running { activity, .. } => format!("Working: {activity}"),
        AgentRunState::AwaitingApproval { reason } => format!("Approval required: {reason}"),
        AgentRunState::ReviewReady => "Staged changes ready for review. Nothing saved yet.".into(),
        AgentRunState::Applying => "Applying reviewed changes.".into(),
        AgentRunState::Verified { summary } => summary.clone(),
        AgentRunState::NeedsReview { reason } => format!("Needs review: {reason}"),
        AgentRunState::Stopping => "Stopping active run.".into(),
        AgentRunState::Stopped => {
            if t.messages
                .last()
                .is_some_and(|m| m.completion_status == Some(MessageCompletionStatus::Interrupted))
            {
                "Interrupted.".into()
            } else {
                "Stopped.".into()
            }
        }
        AgentRunState::Reconciling { reason } => format!("Reconciling: {reason}"),
    }
}

fn render_top_workspace_bar(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    view_ctx: &ChatViewCtx<'_>,
    compact: bool,
    cx: &mut App,
) -> Stateful<Div> {
    let sess = view_ctx.sess;
    let ui = view_ctx.ui;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let ui_read = ui.read(cx);
    let win_id = parent.read(cx).window_id.clone();
    let door_snap = service.door_gateway_snapshot();
    let (posture_text, posture_tone) =
        build_posture_summary(thread, grant, sess, &door_snap, compact);
    let effective_route = thread
        .and_then(|t| t.locked_route.as_ref().map(|l| l.route_id.as_str()))
        .or_else(|| thread.map(|t| t.selected_route_id.as_str()))
        .unwrap_or("local")
        .to_owned();
    let is_cloud_route = effective_route != "local" && effective_route != "external_local";
    let empty_local_label = || {
        if !is_cloud_route {
            cloak_desktop_service::domains::workspace_agent::runtime::configured_env_local_server_label()
                .unwrap_or_else(|| "No local model".to_owned())
        } else {
            "No local model".to_owned()
        }
    };
    let model_label = thread
        .map(|t| {
            if t.selected_model.trim().is_empty() {
                empty_local_label()
            } else {
                end_truncate(&t.selected_model, 26)
            }
        })
        .unwrap_or_else(empty_local_label);
    let details_open = ui_read.details_open;
    let sidebar_open = ui_read.sidebar_open;
    let break_mode = break_ui_mode_for(&win_id, cx);
    let paranoid_on = door_snap.paranoid.enabled;
    let active_tid = thread.map(|t| t.id.clone()).unwrap_or_default();
    let is_popped_out = !active_tid.is_empty() && popout::is_thread_popped_out(&active_tid, cx);
    let db_path = service.db_path();
    let show_agent_tooltips =
        !sess.locked && WorkspaceWindow::settings_show_agent_tooltips_for(&win_id, &db_path, cx);
    let door_port = door_snap.bound_port.unwrap_or(door_snap.configured_port);
    let models_endpoint = format!("http://127.0.0.1:{door_port}/v1/models");
    let popout_hotkey =
        crate::spheres::settings::shortcut_display_for(&win_id, &db_path, "pop_out_chat", cx);
    let cloud_allowed = !sess.offline_session_enforced && sess.security_profile.allows_any_cloud();
    let project_label = match grant.filter(|g| !g.revoked) {
        Some(g) => format!("Project: {}", end_truncate(&g.name, 16)),
        None => "No Project".to_owned(),
    };
    let (usage_label, credits_label) = build_toolbar_usage_and_credits(thread, cloud_allowed);

    h_flex()
        .id("chat-top-workspace-bar")
        .w_full()
        .min_w_0()
        .px_3()
        .py_2()
        .gap_2()
        .items_center()
        .justify_between()
        .flex_wrap()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .flex_wrap()
                .min_w_0()
                .child({
                    let ui_c = ui.clone();
                    let win_id_sb = win_id.clone();
                    Button::new("chat-toggle-sidebar")
                        .xsmall()
                        .ghost()
                        .label(if sidebar_open { "Hide chats" } else { "Chats" })
                        .on_click(move |_, window, cx| {
                            let next = ui_c.update(cx, |u, cx| {
                                u.sidebar_open = !u.sidebar_open;
                                cx.notify();
                                u.sidebar_open
                            });
                            if !compact {
                                set_sidebar_open(&win_id_sb, next, window, cx);
                            }
                        })
                })
                .child({
                    let par = parent.clone();
                    Button::new("chat-toolbar-project-pill")
                        .xsmall()
                        .ghost()
                        .label(project_label)
                        .tooltip("Manage project scopes and memory in Local -> Projects")
                        .on_click(move |_, window, cx| {
                            par.update(cx, |v, cx| {
                                let _ = v.navigate_destination(
                                    CloakDestination::Local {
                                        sub: LocalSubRoute::MemoryProjects,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                })
                .child(privacy_pill(posture_text, posture_tone, cx))
                .when_some(
                    agent_details_badge(
                        "agent-badge-chat-posture",
                        &CHAT_POSTURE_AGENT_SPEC,
                        Some("cloak capabilities --json"),
                        Some(&format!("http://127.0.0.1:{door_port}/v1/context/capabilities")),
                        show_agent_tooltips,
                        cx,
                    ),
                    |el, badge| el.child(badge),
                )
                .child({
                    let ui_c = ui.clone();
                    let svc_p = service.clone();
                    let picker_label = format!("Model: {model_label}");
                    Button::new("chat-open-model-picker")
                        .xsmall()
                        .ghost()
                        .accessibility_label(picker_label.clone())
                        .when(show_agent_tooltips, |b| {
                            b.tooltip(agent_details_tooltip_text(
                                &CHAT_MODEL_PICKER_AGENT_SPEC,
                                Some("cloak mcp-bridge"),
                                Some(&models_endpoint),
                            ))
                        })
                        .on_click(move |_, _, cx| {
                            let opening = !ui_c.read(cx).picker_open;
                            if opening {
                                svc_p.workspace_refresh_local_models_async();
                            }
                            ui_c.update(cx, |u, cx| {
                                u.picker_open = opening;
                                u.compact_controls_open = false;
                                cx.notify();
                            });
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(chat_route_brand_mark(&effective_route, 14.0, cx))
                                .child(div().text_xs().child(picker_label)),
                        )
                })
                .when_some(
                    agent_details_badge(
                        "agent-badge-chat-model-picker",
                        &CHAT_MODEL_PICKER_AGENT_SPEC,
                        Some("cloak mcp-bridge"),
                        Some(&models_endpoint),
                        show_agent_tooltips,
                        cx,
                    ),
                    |el, badge| el.child(badge),
                ),
        )
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .flex_wrap()
                .child({
                    let par = parent.clone();
                    let ui_c = ui.clone();
                    Button::new("chat-toolbar-usage-pill")
                        .xsmall()
                        .ghost()
                        .label(usage_label)
                        .tooltip(if is_cloud_route && cloud_allowed {
                            "Inspect thread token usage and Cloud Activity"
                        } else {
                            "Inspect thread turn receipts in Details"
                        })
                        .on_click(move |_, window, cx| {
                            if is_cloud_route && cloud_allowed {
                                par.update(cx, |v, cx| {
                                    let _ = v.navigate_destination(
                                        CloakDestination::Cloud {
                                            sub: CloudSubRoute::Activity,
                                        },
                                        window,
                                        cx,
                                    );
                                });
                            } else {
                                ui_c.update(cx, |u, cx| {
                                    u.details_open = true;
                                    cx.notify();
                                });
                            }
                        })
                })
                .child({
                    let par = parent.clone();
                    Button::new("chat-toolbar-credits-readout")
                        .xsmall()
                        .ghost()
                        .label(credits_label)
                        .tooltip("Open Cloud & Credits balances and spend caps")
                        .on_click(move |_, window, cx| {
                            par.update(cx, |v, cx| {
                                let _ = v.navigate_destination(
                                    CloakDestination::Cloud {
                                        sub: CloudSubRoute::Overview,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                })
                .child({
                    let par = parent.clone();
                    Button::new("chat-toolbar-phone-handoff")
                        .xsmall()
                        .ghost()
                        .label("Phone Handoff")
                        .tooltip("Pair Regents Mobile or hand off conversations to your phone")
                        .on_click(move |_, window, cx| {
                            par.update(cx, |v, cx| {
                                let _ = v.navigate_destination(
                                    CloakDestination::Regents {
                                        sub: RegentsSubRoute::Companion,
                                        item_id: None,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                })
                .child({
                    let par = parent.clone();
                    let tid = active_tid.clone();
                    let mut btn = Button::new("chat-toolbar-popout-toggle")
                        .xsmall()
                        .disabled(tid.is_empty())
                        .label(if is_popped_out {
                            format!("Dock ({popout_hotkey})")
                        } else {
                            format!("Pop Out ({popout_hotkey})")
                        })
                        .tooltip(if is_popped_out {
                            format!("Return conversation to Main Window ({popout_hotkey})")
                        } else {
                            format!("Open conversation in a separate window ({popout_hotkey})")
                        })
                        .on_click(move |_, window, cx| {
                            let cmd = if is_popped_out {
                                PopOutCommand::Dock(tid.clone())
                            } else {
                                PopOutCommand::PopOutOrFocus(tid.clone())
                            };
                            par.update(cx, |v, cx| {
                                let _ = popout::execute_popout_command(v, cmd, window, cx);
                            });
                        });
                    btn = if is_popped_out {
                        btn.primary()
                    } else {
                        btn.ghost()
                    };
                    btn
                })
                .child({
                    let par = parent.clone();
                    let route_copy = effective_route.clone();
                    Button::new("chat-toolbar-mode-settings")
                        .xsmall()
                        .ghost()
                        .label("Mode Settings")
                        .tooltip(if is_cloud_route {
                            "Manage Cloud route settings and credentials"
                        } else {
                            "Manage Local Models and on-device engines"
                        })
                        .on_click(move |_, window, cx| {
                            let dest = if is_cloud_route {
                                CloakDestination::Cloud {
                                    sub: CloudSubRoute::from_alias(&route_copy)
                                        .unwrap_or(CloudSubRoute::Overview),
                                }
                            } else {
                                CloakDestination::Local {
                                    sub: LocalSubRoute::Models,
                                }
                            };
                            par.update(cx, |v, cx| {
                                let _ = v.navigate_destination(dest, window, cx);
                            });
                        })
                })
                .child({
                    let par = parent.clone();
                    let in_break = break_mode != BreakUiMode::Normal;
                    let is_locked = sess.locked;
                    let mut btn = Button::new("chat-paranoid-toggle")
                        .xsmall()
                        .disabled(in_break || is_locked)
                        .label(if paranoid_on {
                            "Paranoid: ON"
                        } else {
                            "Paranoid Mode"
                        })
                        .accessibility_label(if is_locked {
                            "Unlock Cloak to change Paranoid Mode"
                        } else if paranoid_on {
                            "Paranoid: ON"
                        } else {
                            "Paranoid Mode"
                        })
                        .tooltip(if is_locked {
                            "Unlock Cloak to change Paranoid Mode"
                        } else if in_break {
                            "Disabled while BreakUI preview is active"
                        } else if paranoid_on {
                            "Turn off Paranoid Mode and restore previous posture"
                        } else {
                            "Enable 1-click Paranoid Mode (Anonymous cloud, Tor cover traffic, prompt rewriting)"
                        })
                        .on_click(move |_, _, cx| {
                            if in_break || is_locked {
                                return;
                            }
                            par.update(cx, |v, cx| {
                                v.toggle_paranoid_mode_from_ui(!paranoid_on, cx);
                            });
                        });
                    btn = if paranoid_on {
                        btn.danger()
                    } else {
                        btn.ghost()
                    };
                    btn
                })
                .child({
                    let ui_c = ui.clone();
                    let mut btn = Button::new("chat-details-toggle")
                        .xsmall()
                        .label("Details")
                        .on_click(move |_, _, cx| {
                            ui_c.update(cx, |u, cx| {
                                u.details_open = !u.details_open;
                                cx.notify();
                            });
                        });
                    btn = if details_open {
                        btn.primary()
                    } else {
                        btn.ghost()
                    };
                    btn
                })
                .when(SHOW_BREAK_UI, |row| {
                        let svc = service.clone();
                        let par = parent.clone();
                        row.child(
                            Button::new("chat-composer-demo-run")
                                .xsmall()
                                .ghost()
                                .label("Test Stop")
                                .on_click(move |_, _, cx| {
                                    let _ =
                                        svc.workspace_begin_running_activity("Reading event notes");
                                    par.update(cx, |_, cx| cx.notify());
                                }),
                        )
                    },
                ),
        )
}

fn build_toolbar_usage_and_credits(
    thread: Option<&ConversationThread>,
    cloud_allowed: bool,
) -> (String, String) {
    let Some(t) = thread else {
        return ("0 turns".into(), "Credits".into());
    };
    let total_tokens: u64 = t
        .turn_receipts
        .iter()
        .map(|r| r.input_tokens.unwrap_or(0) + r.output_tokens.unwrap_or(0))
        .sum();
    let turns = t.turn_receipts.len();
    let usage = if total_tokens > 0 {
        format!("{} tok", format_thousands(total_tokens))
    } else if turns > 0 {
        format!("{turns} {}", if turns == 1 { "turn" } else { "turns" })
    } else {
        "Usage: 0".into()
    };
    let credits = if !cloud_allowed {
        "Credits · Local".into()
    } else if t.estimated_cost_micros > 0 {
        format!("Credits · {}", format_usd_micros(t.estimated_cost_micros))
    } else {
        "Credits · $0.00".into()
    };
    (usage, credits)
}

fn build_posture_summary(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    sess: &AppSession,
    door: &DoorGatewaySnapshot,
    narrow_320: bool,
) -> (String, PrivacyBadgeTone) {
    build_posture_summary_for(
        thread,
        grant,
        sess.security_profile,
        sess.offline_session_enforced,
        door,
        narrow_320,
    )
}

pub(super) fn build_posture_summary_for(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    door: &DoorGatewaySnapshot,
    narrow_320: bool,
) -> (String, PrivacyBadgeTone) {
    let effective_route = thread
        .and_then(|t| t.locked_route.as_ref().map(|l| l.route_id.as_str()))
        .or_else(|| thread.map(|t| t.selected_route_id.as_str()))
        .unwrap_or("local");
    let paranoid_label;
    let base = if door.paranoid.enabled {
        let tone = if offline_session_enforced {
            PrivacyBadgeTone::LocalOnly
        } else {
            PrivacyBadgeTone::AnonymousTor
        };
        paranoid_label = if offline_session_enforced {
            "Paranoid · Offline · RAM only".to_owned()
        } else {
            format!("Paranoid · {}", door.paranoid.status.pill_label)
        };
        (paranoid_label.as_str(), tone)
    } else if offline_session_enforced {
        ("Strict Offline", PrivacyBadgeTone::LocalOnly)
    } else if effective_route == "external_local" {
        // PRD §7.3.5: Distinguish built-in on-device engine from an external loopback server.
        ("Loopback server", PrivacyBadgeTone::PrivateCloud)
    } else if let Some(lock) = thread.and_then(|t| t.locked_route.as_ref()) {
        if lock.is_cloud {
            (lock.privacy_label.as_str(), PrivacyBadgeTone::PrivateCloud)
        } else {
            ("On this device", PrivacyBadgeTone::LocalOnly)
        }
    } else {
        match security_profile {
            SecurityProfile::LocalOnly => ("On this device", PrivacyBadgeTone::LocalOnly),
            SecurityProfile::AnonCloud => ("Anonymous cloud", PrivacyBadgeTone::AnonymousTor),
            SecurityProfile::PrivateCloud => ("Cloud allowed", PrivacyBadgeTone::PrivateCloud),
        }
    };
    let raw = match grant {
        Some(g) if !g.revoked => format!(
            "{} · {} · Changes need approval",
            base.0,
            end_truncate(&g.name, if narrow_320 { 12 } else { 20 })
        ),
        _ => base.0.to_owned(),
    };
    let max_len = if narrow_320 { 28 } else { 52 };
    (end_truncate(&raw, max_len), base.1)
}

fn render_center_column(
    data: &ChatRenderData,
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    find_input: &Entity<InputState>,
    view_ctx: &ChatViewCtx<'_>,
    tight: bool,
    cx: &App,
) -> Stateful<Div> {
    let ws = view_ctx.ws;
    let ui = view_ctx.ui;
    let picker_open = ui.read(cx).picker_open;
    let folder_picker_open = ui.read(cx).folder_picker_open;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let in_break_ui = parent.read(cx).is_any_break_ui_active(cx);
    let paranoid_banner = (!in_break_ui)
        .then(|| service.door_gateway_snapshot().paranoid)
        .filter(|p| p.enabled);
    let active_patch = data
        .huge_patch_override
        .as_ref()
        .or_else(|| thread.and_then(|t| t.staged_patch.as_ref()));

    let recovery = thread.and_then(|t| match t.review_state.as_ref() {
        Some(ReviewState::Uncertain(rows)) => Some((t.id.as_str(), rows.as_slice())),
        _ => None,
    });
    let reviewing = active_patch.is_some() || recovery.is_some();
    let welcome = data.virtual_message_count == 0 && !reviewing;
    let guidance = v_flex()
        .id(if folder_picker_open {
            "chat-folder-guidance"
        } else if picker_open {
            "chat-picker-guidance"
        } else {
            "chat-guidance"
        })
        .w_full()
        .min_w_0()
        .min_h_0()
        .gap_2p5()
        .overflow_y_scroll()
        .when(welcome, |el| el.flex_1())
        .when(!welcome, |el| el.flex_shrink_0().max_h(relative(0.4)))
        // Optional Folder Grant Input row
        .when(folder_picker_open, |el| {
            let folder_inp = ui.read(cx).folder_input.clone();
            let svc = service.clone();
            let par = parent.clone();
            let par_browse = parent.clone();
            let ui_c = ui.clone();
            let ui_browse = ui.clone();
            let f_inp = folder_inp.clone();
            let f_inp_browse = folder_inp.clone();
            let browse_disabled =
                view_ctx.sess.locked || parent.read(cx).is_any_break_ui_active(cx);
            el.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .flex_wrap()
                    .child(
                        Input::new(&folder_inp)
                            .id("chat-folder-path-input")
                            .flex_1()
                            .min_w(px(160.)),
                    )
                    .child(
                        Button::new("chat-folder-browse-btn")
                            .xsmall()
                            .ghost()
                            .disabled(browse_disabled)
                            .label("Browse…")
                            .on_click(move |_, window, cx| {
                                prompt_chat_path_into_input(
                                    PathPromptOptions {
                                        files: false,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some("Choose a project folder".into()),
                                    },
                                    f_inp_browse.clone(),
                                    ui_browse.clone(),
                                    par_browse.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new("chat-folder-grant-submit")
                            .xsmall()
                            .primary()
                            .label("Grant folder")
                            .on_click(move |_, window, cx| {
                                let raw = f_inp.read(cx).value().to_string();
                                match svc.workspace_grant_folder_path(&raw) {
                                    Ok(_) => {
                                        f_inp.update(cx, |s, cx| s.set_value("", window, cx));
                                        ui_c.update(cx, |u, cx| {
                                            u.folder_picker_open = false;
                                            u.bump_gen_and_toast("Granted scoped folder access.");
                                            cx.notify();
                                        });
                                    }
                                    Err(err) => {
                                        ui_c.update(cx, |u, cx| {
                                            u.bump_gen_and_toast(format!(
                                                "Folder grant refused: {err}"
                                            ));
                                            cx.notify();
                                        });
                                    }
                                }
                                par.update(cx, |_, cx| cx.notify());
                            }),
                    ),
            )
        })
        // Optional 2-part Cloud Provider / Model Picker with bundled provider brand marks
        .when(picker_open, |el| {
            if let Some(t) = thread {
                let selected_group = ui.read(cx).picker_group.clone();
                el.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1p5()
                        .child(render_picker_brand_strip(t, &selected_group, view_ctx, cx))
                        .child(render_two_part_route_picker(t, view_ctx, cx)),
                )
            } else {
                el
            }
        })
        // First-Turn Route Lock banner
        .when_some(
            thread.and_then(|t| render_route_lock_banner(t, view_ctx, cx)),
            |el, banner| el.child(banner),
        )
        // Per-thread persistence/delete error banner (NEVER hide save errors behind "Encrypted")
        .when_some(
            thread.and_then(|t| t.persistence_error.clone()),
            |el, err_msg| {
                el.child(notice_banner(
                    NoticeTone::ErrorRed,
                    "Encrypted chat history error — check storage permissions",
                    Some(err_msg.into()),
                    cx,
                ))
            },
        )
        // Paranoid Mode honest readiness / prerequisite banner
        .when_some(paranoid_banner, |el, p| {
            let (tone, body) = match p.status.missing_prerequisite {
                Some(ref prereq) => (NoticeTone::SecurityOrange, prereq.clone()),
                None if view_ctx.sess.offline_session_enforced => (
                    NoticeTone::InfoBlue,
                    format!(
                        "{} · {} Ephemeral history locked on.",
                        p.status.live_readiness, p.status.reason
                    ),
                ),
                None => (
                    NoticeTone::InfoBlue,
                    format!(
                        "{} · Ephemeral history · Cover traffic & review-before-send locked on.",
                        p.status.live_readiness
                    ),
                ),
            };
            el.child(notice_banner(
                tone,
                format!("Paranoid Mode · {}", p.status.pill_label),
                Some(body.into()),
                cx,
            ))
        })
        // Store-level cold-restart load error banner (kept distinct from healthy active threads)
        .when_some(ws.storage_load_error.clone(), |el, load_err| {
            el.child(notice_banner(
                NoticeTone::SecurityOrange,
                "Could not load one or more earlier saved chats from disk",
                Some(load_err.into()),
                cx,
            ))
        })
        // Isolated Work thread notice + deep-link Return to Work (`Work -> Chat` handoff)
        .when_some(
            thread.filter(|t| t.exclude_personal_context || t.return_destination.is_some()),
            |el, t| {
                let dest = t.return_destination.clone();
                let par = parent.clone();
                let mut label =
                    "Isolated Work thread · Local only · Personal AI Profile excluded".to_owned();
                if let Some(ctx) = t.work_source_context.as_deref() {
                    label.push_str(&format!(" · {ctx}"));
                }
                if let Some(task) = t.work_task_id.as_deref() {
                    label.push_str(&format!(" ({task})"));
                }
                el.child(
                    h_flex()
                        .id("chat-isolated-work-banner")
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_1p5()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(label),
                        )
                        .when_some(dest, |row, link| {
                            row.child(
                                Button::new("chat-return-to-work")
                                    .xsmall()
                                    .ghost()
                                    .label("Return to Work")
                                    .on_click(move |_, window, cx| {
                                        par.update(cx, |v, cx| {
                                            let _ = v.apply_deep_link(&link, window, cx);
                                        });
                                    }),
                            )
                        }),
                )
            },
        )
        // Ask -> Agent explicit upgrade prompt (never silent!)
        .when_some(
            thread.and_then(|t| t.pending_mode_upgrade_prompt.clone()),
            |el, note| {
                let svc = service.clone();
                let par = parent.clone();
                el.child(
                    v_flex()
                        .gap_1p5()
                        .child(notice_banner(
                            NoticeTone::InfoBlue,
                            "Switch to Agent to inspect files and propose edits?",
                            Some(note.into()),
                            cx,
                        ))
                        .child(
                            Button::new("chat-upgrade-to-agent")
                                .xsmall()
                                .primary()
                                .label("Switch to Agent")
                                .on_click(move |_, _, cx| {
                                    let _ = svc.workspace_set_mode(ChatMode::Agent);
                                    par.update(cx, |_, cx| cx.notify());
                                }),
                        ),
                )
            },
        )
        // Cloud Folder Disclosure pre-flight approval card (`PRD §4.2, §7.3`)
        .when_some(
            thread.and_then(|t| t.cloud_inspector.clone()),
            |el, preview| {
                let svc_ok = service.clone();
                let svc_ex = service.clone();
                let svc_loc = service.clone();
                let par_ok = parent.clone();
                let par_ex = parent.clone();
                let par_loc = parent.clone();
                el.child(
                    v_flex()
                        .id("chat-cloud-disclosure-card")
                        .gap_1p5()
                        .child(notice_banner(
                            NoticeTone::SecurityOrange,
                            format!(
                                "Send folder excerpts to {} ({})?",
                                preview.provider_name, preview.destination_host
                            ),
                            Some(
                                format!(
                                    "Eligible: {} · Excluded: {} · Cap: {} · Est: {}",
                                    preview.eligible_categories.join("; "),
                                    preview.excluded_categories.join("; "),
                                    format_usd_micros(preview.spend_cap_micros),
                                    format_usd_micros(preview.estimated_cost_micros)
                                )
                                .into(),
                            ),
                            cx,
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new("chat-cloud-approve-send")
                                        .xsmall()
                                        .primary()
                                        .label("Approve & Send")
                                        .on_click(move |_, _, cx| {
                                            let _ = svc_ok
                                                .workspace_resolve_cloud_disclosure(true, false);
                                            par_ok.update(cx, |_, cx| cx.notify());
                                        }),
                                )
                                .child(
                                    Button::new("chat-cloud-exclude-folder")
                                        .xsmall()
                                        .ghost()
                                        .label("Exclude folder")
                                        .on_click(move |_, _, cx| {
                                            let _ = svc_ex
                                                .workspace_resolve_cloud_disclosure(false, true);
                                            par_ex.update(cx, |_, cx| cx.notify());
                                        }),
                                )
                                .child({
                                    let ui_loc = ui.clone();
                                    let sw_loc = view_ctx.saved_work.clone();
                                    let pending_txt =
                                        thread.and_then(|t| t.pending_cloud_prompt.clone());
                                    Button::new("chat-cloud-continue-local")
                                        .xsmall()
                                        .ghost()
                                        .label("Continue locally in new chat")
                                        .on_click(move |_, window, cx| {
                                            sw_loc.update(cx, |e, cx| e.sync(window, cx));
                                            let _ = svc_loc
                                                .workspace_resolve_cloud_disclosure(false, false);
                                            let next = svc_loc.workspace_start_new_chat_for_route(
                                                "local",
                                                "",
                                                pending_txt.as_deref(),
                                            );
                                            let next_id = next.active_thread_id.clone();
                                            ui_loc.update(cx, |u, cx| {
                                                u.on_thread_changed(
                                                    next_id.clone(),
                                                    &svc_loc,
                                                    window,
                                                    cx,
                                                );
                                            });
                                            par_loc.update(cx, |w, cx| {
                                                w.bind_chat_thread(&next_id, window, cx);
                                            });
                                        })
                                }),
                        ),
                )
            },
        )
        // While running: single plain activity line (`SavedWork` owns Stop & waiting queue).
        .when_some(thread.filter(|t| t.run_state.is_active()), |el, t| {
            el.child(render_running_activity_bar(t, cx))
        })
        // Compaction summary pill (user-visible retention summary, zero hidden reasoning)
        .when_some(
            thread.and_then(|t| t.compacted_summary.clone()),
            |el, summary| {
                el.child(notice_banner(
                    NoticeTone::Neutral,
                    "Conversation compacted",
                    Some(summary.into()),
                    cx,
                ))
            },
        )
        // Honest runtime/policy notice when a turn could not run (always preserves user draft)
        .when_some(
            thread
                .filter(|_| active_patch.is_none())
                .and_then(|t| match &t.run_state {
                    AgentRunState::NeedsReview { reason } => Some(reason.clone()),
                    _ => None,
                }),
            |el, reason| {
                el.child(notice_banner(
                    NoticeTone::SecurityOrange,
                    "Action needed before sending",
                    Some(reason.into()),
                    cx,
                ))
            },
        )
        // Missing-model inline guidance (when local route has no local model ready yet)
        .when(
            ws.missing_local_model && thread.is_none_or(|t| t.selected_route_id == "local"),
            |el| el.child(render_missing_model_card(view_ctx, cx)),
        )
        .when(welcome, |el| {
            el.child(render_empty_welcome_state(view_ctx, tight, cx))
        });

    // Long setup and diagnostic text can scroll without displacing the draft or the transcript.
    v_flex()
        .id("chat-center-column")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .p_3()
        .gap_2p5()
        .overflow_hidden()
        .child(
            v_flex()
                .id("chat-transcript-scroll")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .gap_2()
                .overflow_y_scroll()
                .child(guidance)
                .when(data.virtual_message_count > 0, |area| {
                    area.child(
                        render_virtualized_transcript(data, thread, view_ctx, cx)
                            .when(reviewing, |el| el.min_h(px(148.))),
                    )
                })
                .when_some(recovery, |area, (tid, statuses)| {
                    area.child(
                        render_uncertain_recovery_banner(tid, statuses, ui, service, parent, cx)
                            .flex_shrink_0(),
                    )
                })
                .when_some(active_patch, |area, patch| {
                    if let Some(t) = thread {
                        area.child(
                            render_review_card(t, patch, grant, view_ctx, cx)
                                .flex_shrink_0()
                                .min_h(px(240.)),
                        )
                        .child(render_guest_check_comparison_card(
                            t, patch, grant, find_input, service, parent, cx,
                        ))
                    } else {
                        area
                    }
                }),
        )
        // ONE Predictable Composer Bar at the bottom (`PRD §4.1`)
        .child(render_unified_composer(thread, grant, tight, view_ctx, cx))
}

fn render_running_activity_bar(thread: &ConversationThread, cx: &App) -> Stateful<Div> {
    let activity = match &thread.run_state {
        AgentRunState::Running { activity, .. } => activity.clone(),
        AgentRunState::Preparing => "Preparing model and permissions".into(),
        AgentRunState::Applying => "Saving and verifying reviewed files".into(),
        AgentRunState::Stopping => "Stopping cleanly...".into(),
        _ => "Working".into(),
    };
    h_flex()
        .id("chat-running-activity-bar")
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().primary)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_medium()
                .child(activity),
        )
}

fn render_empty_welcome_state(view_ctx: &ChatViewCtx<'_>, tight: bool, cx: &App) -> Stateful<Div> {
    let svc_sample = view_ctx.service.clone();
    let par_sample = view_ctx.parent.clone();
    let sw_sample = view_ctx.saved_work.clone();
    let ui_folder = view_ctx.ui.clone();
    let svc_missing = view_ctx.service.clone();
    let par_missing = view_ctx.parent.clone();
    let missing_now = view_ctx.ws.missing_local_model;

    v_flex()
        .id("chat-empty-state")
        .flex_grow(1.)
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_center()
        .map(|el| if tight { el.p_2() } else { el.p_6() })
        .gap_3()
        .child(
            div()
                .max_w_full()
                .text_xl()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("What would you like to work on?"),
        )
        .child(
            div()
                .max_w(px(520.))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(concat!(
                    "Your personal AI, under your control. Ask a question or grant a folder so ",
                    "Agent can read files, propose exact diffs, and run isolated checks before ",
                    "anything is saved."
                )),
        )
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .flex_wrap()
                .justify_center()
                .child(
                    Button::new("chat-try-sample-juniper")
                        .small()
                        .primary()
                        .label(if tight { "Try Juniper" } else { "Try a sample (Juniper Pottery)" })
                        .when(tight, |btn| btn.xsmall().accessibility_label("Try a sample (Juniper Pottery)"))
                        .on_click(move |_, window, cx| {
                            if let Ok(snap) = svc_sample.workspace_try_juniper_sample() {
                                sw_sample.update(cx, |e, cx| {
                                    e.bind(&snap.active_thread_id, window, cx);
                                    e.set_draft(
                                        "Update the workshop page from my event notes. Keep my writing style."
                                            .into(),
                                        window,
                                        cx,
                                    );
                                });
                            }
                            par_sample.update(cx, |_, cx| cx.notify());
                        }),
                )
                .child(
                    Button::new("chat-empty-choose-folder")
                        .small()
                        .ghost()
                        .label("Choose a folder")
                        .when(tight, |btn| btn.xsmall())
                        .on_click(move |_, _, cx| {
                            ui_folder.update(cx, |u, cx| {
                                u.folder_picker_open = true;
                                cx.notify();
                            });
                        }),
                )
                .when(SHOW_BREAK_UI, |el| {
                    el.child(
                        Button::new("chat-toggle-missing-model-preview")
                            .xsmall()
                            .ghost()
                            .label(if missing_now {
                                "Restore local model"
                            } else {
                                "Preview missing model"
                            })
                            .on_click(move |_, _, cx| {
                                let _ = svc_missing.workspace_set_missing_local_model(!missing_now);
                                par_missing.update(cx, |_, cx| cx.notify());
                            }),
                    )
                }),
        )
}

fn render_message_text(
    prefix: &str,
    mid: u64,
    is_user: bool,
    content: SharedString,
    cx: &App,
) -> AnyElement {
    if is_user {
        TextView::markdown(format!("{prefix}-msg-md-{mid}"), content)
            .w_full()
            .min_w_0()
            .selectable(true)
            .selection_format(SelectionFormat::SourceAcrossStyles)
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(
                SelectableText::new(format!("{prefix}-msg-selectable-{mid}"), content)
                    .document_order(mid),
            )
            .into_any_element()
    }
}

fn render_virtualized_transcript(
    data: &ChatRenderData,
    thread: Option<&ConversationThread>,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let scroller_state = view_ctx.ui.read(cx).scroller.state.clone();
    let is_huge = data.is_huge_virtual_10k;
    let total = data.virtual_message_count;
    let messages: Arc<[WorkspaceMessage]> = thread
        .map(|t| Arc::clone(&t.messages))
        .unwrap_or_else(|| Arc::from(Vec::new()));
    let thread_id = thread.map(|t| t.id.clone()).unwrap_or_default();
    let svc_row = view_ctx.service.clone();
    let par_row = view_ctx.parent.clone();
    let ui_row = view_ctx.ui.clone();
    let pack_state = view_ctx.voice.pack_state.clone();
    let pack_installed = view_ctx.voice.pack_installed;
    let synthesis_available = view_ctx.voice.synthesis_available;
    let synth_unavail_reason = view_ctx
        .voice
        .speech_output_capability
        .unavailable_reason
        .clone();
    let playback_state = view_ctx.voice.playback_state.clone();

    v_flex()
        .id("chat-virtual-transcript-wrap")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .gap_1()
        .when(is_huge, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "Virtualized transcript: {} (zero pagination footers)",
                        human_plural(total, "message", "messages")
                    )),
            )
        })
        .child(
            MessageScroller::new(
                "chat-message-scroller",
                scroller_state,
                move |index, _, cx| {
                    let preview = is_huge.then(|| synth_huge_message(index));
                    let Some(msg) = preview.as_ref().or_else(|| messages.get(index)) else {
                        return div().into_any_element();
                    };
                    let is_user = msg.role == "user";
                    let svc_f = svc_row.clone();
                    let par_f = par_row.clone();
                    let tid_f = thread_id.clone();
                    let mid = msg.id;
                    let turn_id = format!("{tid_f}:{mid}");
                    let is_synth = matches!(
                        &playback_state,
                        PlaybackState::Synthesizing { turn_id: t } if t == &turn_id
                    );
                    let is_playing = matches!(
                        &playback_state,
                        PlaybackState::Playing { turn_id: t } if t == &turn_id
                    );
                    let pack_downloading =
                        matches!(pack_state, VoicePackState::Downloading { .. });
                    let content = SharedString::from(&msg.content);
                    let msg_for_tts = content.clone();
                    let svc_tts = svc_row.clone();
                    let par_tts = par_row.clone();
                    let ui_tts = ui_row.clone();
                    let synth_reason = synth_unavail_reason.clone();

                    v_flex()
                        .id(format!("chat-msg-{}", msg.id))
                        .w_full()
                        .min_w_0()
                        .p_2p5()
                        .gap_1()
                        .rounded(px(10.))
                        .bg(if is_user {
                            cx.theme().secondary
                        } else {
                            cx.theme().background
                        })
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{} · {} · {}{}",
                                            if is_user { "You" } else { "Cloak" },
                                            msg.mode.label(),
                                            msg.created_at,
                                            if is_user {
                                                ""
                                            } else {
                                                completion_status_suffix(msg.completion_status)
                                            }
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_1()
                                        .items_center()
                                        .when(
                                            !is_user && !is_huge && !msg_for_tts.trim().is_empty(),
                                            |hdr| {
                                                let runtime_missing =
                                                    pack_installed && !synthesis_available;
                                                let lbl = if is_synth {
                                                    "Synthesizing..."
                                                } else if is_playing {
                                                    "Stop"
                                                } else if pack_downloading {
                                                    "Voice installing..."
                                                } else if runtime_missing {
                                                    "Read Aloud (Runtime N/A)"
                                                } else {
                                                    "Read Aloud"
                                                };
                                                let tip = if is_synth || is_playing {
                                                    "Stop offline read-aloud".to_owned()
                                                } else if pack_downloading {
                                                    "Supertonic 3 voice pack is downloading..."
                                                        .to_owned()
                                                } else if !pack_installed {
                                                    "Install Supertonic 3 in Local -> Voice to \
                                                     read replies aloud offline."
                                                        .to_owned()
                                                } else if runtime_missing {
                                                    synth_reason.unwrap_or_else(|| {
                                                        "Offline Supertonic 3 synthesis runtime \
                                                         is not bundled in this build yet."
                                                            .to_owned()
                                                    })
                                                } else {
                                                    "Read reply aloud offline with Supertonic 3"
                                                        .to_owned()
                                                };
                                                let mut b = Button::new(format!(
                                                    "chat-read-aloud-{mid}"
                                                ))
                                                .xsmall()
                                                .disabled(
                                                    pack_downloading
                                                        || (runtime_missing
                                                            && !is_synth
                                                            && !is_playing),
                                                )
                                                .tooltip(tip)
                                                .label(lbl)
                                                .on_click(move |_, _, cx| {
                                                    if is_synth || is_playing {
                                                        let _ = svc_tts.voice_stop_playback();
                                                    } else if !pack_installed {
                                                        ui_tts.update(cx, |u, cx| {
                                                            u.bump_gen_and_toast(
                                                                "Install Supertonic 3 in Local -> Voice to read replies aloud offline.",
                                                            );
                                                            cx.notify();
                                                        });
                                                    } else if let Err(err) =
                                                        svc_tts.voice_toggle_speak(
                                                            &turn_id,
                                                            &msg_for_tts,
                                                        )
                                                    {
                                                        ui_tts.update(cx, |u, cx| {
                                                            u.bump_gen_and_toast(err);
                                                            cx.notify();
                                                        });
                                                    }
                                                    par_tts.update(cx, |_, cx| cx.notify());
                                                });
                                                b = if is_synth || is_playing {
                                                    b.primary()
                                                } else {
                                                    b.ghost()
                                                };
                                                hdr.child(b)
                                            },
                                        )
                                        .when(!is_huge && !tid_f.is_empty(), |hdr| {
                                            hdr.child(
                                                Button::new(format!("chat-fork-msg-{mid}"))
                                                    .xsmall()
                                                    .ghost()
                                                    .label("Fork from here")
                                                    .on_click(move |_, _, cx| {
                                                        let _ = svc_f
                                                            .workspace_fork_thread(&tid_f, Some(mid));
                                                        par_f.update(cx, |_, cx| cx.notify());
                                                    }),
                                            )
                                        }),
                                ),
                        )
                        .child(if is_huge {
                            div()
                                .w_full()
                                .min_w_0()
                                .text_sm()
                                .child(content)
                                .into_any_element()
                        } else {
                            render_message_text("chat", mid, is_user, content, cx)
                        })
                        .when(!msg.citations.is_empty(), |card| {
                            card.child(h_flex().w_full().gap_1().flex_wrap().children(
                                msg.citations.iter().map(|c| {
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(cx.theme().secondary)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(middle_truncate(c, 34))
                                }),
                            ))
                        })
                        .into_any_element()
                },
            )
            .flex_1()
            .min_h_0(),
        )
}

fn dictation_toggle(view: &ChatViewCtx<'_>) -> impl Fn(&mut Window, &mut App) + use<> {
    let (ui, parent, input, editor) = (
        view.ui.clone(),
        view.parent.clone(),
        view.chat_input.clone(),
        view.saved_work.clone(),
    );
    move |window, cx| {
        let ws = parent.read(cx);
        if ws.session.read(cx).locked || ws.is_any_break_ui_active(cx) || ws.is_quick_bar_open(cx) {
            return;
        }
        let svc = &ws.service;
        let voice = svc.voice_snapshot();
        let message = if let DictationState::Listening { generation, .. } = voice.dictation_state {
            if ui.read(cx).dictation_generation != Some(generation) {
                return;
            }
            let draft = svc.voice_stop_dictation();
            editor.update(cx, |e, cx| e.set_draft(draft.clone(), window, cx));
            ui.update(cx, |u, _| {
                u.dictation_generation = None;
                u.last_synced_dictated_draft = draft;
            });
            "Stopped on-device dictation. Draft preserved.".to_owned()
        } else if !voice.live_mic_available {
            voice
                .dictation_capability
                .unavailable_reason
                .unwrap_or_else(|| "On-device dictation is unavailable.".to_owned())
        } else {
            let prefix = input.read(cx).value().to_string();
            match svc.voice_start_dictation(&prefix) {
                Ok(DictationState::Listening {
                    generation,
                    composed_draft,
                    ..
                }) => {
                    ui.update(cx, |u, _| {
                        u.dictation_generation = Some(generation);
                        u.last_synced_dictated_draft = composed_draft;
                    });
                    "Listening on this device. Existing draft preserved.".to_owned()
                }
                Ok(_) => return,
                Err(error) => error,
            }
        };
        ui.update(cx, |u, cx| {
            u.bump_gen_and_toast(message);
            cx.notify();
        });
        parent.update(cx, |_, cx| cx.notify());
    }
}

fn render_unified_composer(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    tight: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ui = view_ctx.ui;
    let saved_work = view_ctx.saved_work;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let mode = thread.map(|t| t.mode).unwrap_or(ChatMode::Ask);
    let file_target = thread.and_then(|t| saved_work.read(cx).attachment_target(t, cx));
    let files_disabled = parent.read(cx).session.read(cx).locked
        || parent.read(cx).is_any_break_ui_active(cx)
        || file_target.is_none();
    let dict_cap = &view_ctx.voice.dictation_capability;
    let owned_dict_gen = ui.read(cx).dictation_generation;
    let is_chat_dictating = matches!(
        view_ctx.voice.dictation_state,
        DictationState::Listening { generation, .. } if owned_dict_gen == Some(generation)
    );
    let is_any_dictating = matches!(
        view_ctx.voice.dictation_state,
        DictationState::Listening { .. }
    );
    let dict_avail = view_ctx.voice.live_mic_available;
    let dict_os = dict_cap.os.clone();
    let dict_unavailable_msg = dict_cap.unavailable_reason.clone();

    v_flex()
        .id("chat-unified-composer")
        .flex_shrink_0()
        .max_h(relative(0.82))
        .overflow_y_scroll()
        .w_full()
        .min_w_0()
        .map(|el| if tight { el.p(px(6.)).gap(px(4.)) } else { el.p_2p5().gap_2() })
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        // Composer controls row: Ask / Agent toggle, Folder & Attachment pickers, Grant chip
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    h_flex()
                        .map(|row| if tight { row.gap(px(2.)) } else { row.gap_1() })
                        .items_center()
                        .flex_wrap()
                        .child({
                            let svc = service.clone();
                            let par = parent.clone();
                            let mut b = Button::new("chat-mode-ask")
                                .xsmall()
                                .label("Ask")
                                .on_click(move |_, _, cx| {
                                    let _ = svc.workspace_set_mode(ChatMode::Ask);
                                    par.update(cx, |_, cx| cx.notify());
                                });
                            b = if mode == ChatMode::Ask {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b
                        })
                        .child({
                            let svc = service.clone();
                            let par = parent.clone();
                            let mut b = Button::new("chat-mode-agent")
                                .xsmall()
                                .label("Agent")
                                .on_click(move |_, _, cx| {
                                    let _ = svc.workspace_set_mode(ChatMode::Agent);
                                    par.update(cx, |_, cx| cx.notify());
                                });
                            b = if mode == ChatMode::Agent {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b
                        })
                        .child({
                            let ui_c = ui.clone();
                            Button::new("chat-composer-folder-btn")
                                .xsmall()
                                .ghost()
                                .map(|b| if tight {
                                    b.icon(LucideIcon::Folder).tooltip("Choose a folder").accessibility_label("Folder")
                                } else {
                                    b.label("Folder")
                                })
                                .on_click(move |_, _, cx| {
                                    ui_c.update(cx, |u, cx| {
                                        u.folder_picker_open = !u.folder_picker_open;
                                        cx.notify();
                                    });
                                })
                        })
                        .child({
                            let svc = service.clone();
                            let par = parent.clone();
                            let ui_a = ui.clone();
                            let target = file_target;
                            Button::new("chat-composer-attach-btn")
                                .xsmall()
                                .ghost()
                                .map(|b| if tight {
                                    b.icon(LucideIcon::Paperclip).tooltip("Attach a file").accessibility_label("Attach")
                                } else {
                                    b.label("Attach")
                                })
                                .disabled(files_disabled)
                                .on_click(move |_, window, cx| {
                                    let Some((scope, rev)) = target.clone() else {
                                        return;
                                    };
                                    let Ok(snap) = svc.snapshot() else {
                                        return;
                                    };
                                    if snap.locked || snap.service_generation != scope.service_gen {
                                        return;
                                    }
                                    let svc_p = svc.clone();
                                    let par_p = par.clone();
                                    let ui_p = ui_a.clone();
                                    let opts = PathPromptOptions {
                                        files: true,
                                        directories: false,
                                        multiple: false,
                                        prompt: Some("Attach file to local chat".into()),
                                    };
                                    prompt_chat_path(
                                        opts,
                                        par.clone(),
                                        window,
                                        cx,
                                        move |path, window, cx| {
                                            let win_handle = window.window_handle();
                                            let filename = path
                                                .file_name()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_default();
                                            let max_b = cloak_desktop_service::domains::workspace_agent::MAX_CHAT_ATTACHMENT_BYTES;
                                            let read_task = cx.background_executor().spawn(async move {
                                                cloak_core::storage::read_bounded_regular_file_if_present(
                                                    &path,
                                                    max_b,
                                                    "attachment",
                                                )
                                            });
                                            cx.spawn(async move |cx| {
                                                let outcome = read_task.await;
                                                let _ = cx.update_window(win_handle, |_, _, cx| {
                                                    let still_ok = !par_p.read(cx).is_any_break_ui_active(cx)
                                                        && svc_p.snapshot().is_ok_and(|s| {
                                                            !s.locked && s.service_generation == scope.service_gen
                                                        });
                                                    if !still_ok {
                                                        return;
                                                    }
                                                    let res = match outcome {
                                                        Ok(Some(bytes)) => svc_p
                                                            .workspace_attach_bytes_to_thread_scoped(
                                                                &scope, rev, &filename, &bytes,
                                                            )
                                                            .map(|_| ()),
                                                        Ok(None) => Err("Selected file is no longer present.".into()),
                                                        Err(e) => Err(format!("Could not read file: {e}")),
                                                    };
                                                    if let Err(err) = res {
                                                        ui_p.update(cx, |u, cx| {
                                                            u.bump_gen_and_toast(err);
                                                            cx.notify();
                                                        });
                                                    }
                                                    par_p.update(cx, |_, cx| cx.notify());
                                                });
                                            })
                                            .detach();
                                        },
                                    );
                                })
                        })
                        .child({
                            let dictate = dictation_toggle(view_ctx);
                            let unavail_msg = dict_unavailable_msg.clone();
                            let lbl = if is_chat_dictating {
                                "Stop Dictation"
                            } else if dict_avail {
                                "Dictate"
                            } else if dict_os == "linux" {
                                "Dictate (Unavailable on Linux)"
                            } else {
                                "Dictate (Unavailable)"
                            };
                            let tip = if is_chat_dictating {
                                "Stop on-device dictation and keep your draft".to_owned()
                            } else if dict_avail {
                                "Dictate on this device (appends to your current draft)".to_owned()
                            } else {
                                unavail_msg.clone().unwrap_or_else(|| {
                                    "On-device dictation runtime is not bundled in this build yet."
                                        .to_owned()
                                })
                            };
                            let mut b = Button::new("chat-composer-dictate-btn")
                                .xsmall()
                                .disabled((!dict_avail || is_any_dictating) && !is_chat_dictating)
                                .tooltip(tip)
                                .map(|b| if tight {
                                    b.icon(if is_chat_dictating { LucideIcon::Square } else { LucideIcon::Mic }).accessibility_label(lbl)
                                } else {
                                    b.label(lbl)
                                })
                                .on_click(move |_, window, cx| dictate(window, cx));
                            b = if is_chat_dictating {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b
                        })
                        .when_some(grant.filter(|g| !g.revoked), |row, g| {
                            let gid = g.id.clone();
                            let svc = service.clone();
                            let par = parent.clone();
                            row.child(
                                Button::new("chat-composer-revoke-grant")
                                    .xsmall()
                                    .ghost()
                                    .label(format!("{} ×", end_truncate(&g.name, 18)))
                                    .on_click(move |_, _, cx| {
                                        let _ = svc.workspace_revoke_grant(&gid);
                                        par.update(cx, |_, cx| cx.notify());
                                    }),
                            )
                        }),
                )
        )
        // Active on-device dictation bar (only restores Chat draft when Chat owns the session!)
        .when(is_any_dictating, |el| {
            let svc_stop = service.clone();
            let par_stop = parent.clone();
            let ui_stop = ui.clone();
            let sw_stop = saved_work.clone();
            let svc_cancel = service.clone();
            let par_cancel = parent.clone();
            let ui_cancel = ui.clone();
            let sw_cancel = saved_work.clone();
            let bar_msg = if is_chat_dictating {
                "Listening on this device — appending to your current draft."
            } else {
                "On-device dictation active in Local -> Voice (Chat draft untouched)."
            };
            el.child(
                h_flex()
                    .id("chat-dictation-active-bar")
                    .w_full()
                    .min_w_0()
                    .px_2p5()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .rounded_sm()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().primary)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(bar_msg),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(
                                Button::new("chat-dictation-stop-btn")
                                    .xsmall()
                                    .primary()
                                    .label("Stop")
                                    .on_click(move |_, window, cx| {
                                        let final_draft = svc_stop.voice_stop_dictation();
                                        if is_chat_dictating {
                                            sw_stop.update(cx, |e, cx| {
                                                e.set_draft(final_draft.clone(), window, cx);
                                            });
                                        }
                                        ui_stop.update(cx, |u, cx| {
                                            u.dictation_generation = None;
                                            if is_chat_dictating {
                                                u.last_synced_dictated_draft = final_draft;
                                            }
                                            u.bump_gen_and_toast(
                                                "Dictation stopped; draft preserved.",
                                            );
                                            cx.notify();
                                        });
                                        par_stop.update(cx, |_, cx| cx.notify());
                                    }),
                            )
                            .when(is_chat_dictating, |row| {
                                row.child(
                                    Button::new("chat-dictation-cancel-btn")
                                        .xsmall()
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, window, cx| {
                                            let restored = svc_cancel.voice_cancel_dictation();
                                            sw_cancel.update(cx, |e, cx| {
                                                e.set_draft(restored, window, cx);
                                            });
                                            ui_cancel.update(cx, |u, cx| {
                                                u.dictation_generation = None;
                                                u.last_synced_dictated_draft.clear();
                                                u.bump_gen_and_toast(
                                                    "Dictation cancelled; original draft restored.",
                                                );
                                                cx.notify();
                                            });
                                            par_cancel.update(cx, |_, cx| cx.notify());
                                        }),
                                )
                            }),
                    ),
            )
        })
        .child(if parent.read(cx).is_any_break_ui_active(cx) {
            div()
                .w_full()
                .px_2()
                .py_1p5()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Composer disabled in preview mode.")
                .into_any_element()
        } else {
            saved_work.clone().into_any_element()
        })
}

fn render_uncertain_recovery_banner(
    thread_id: &str,
    statuses: &[FileRecoveryStatus],
    ui: &Entity<ChatUiState>,
    service: &DesktopService,
    parent: &Entity<WorkspaceWindow>,
    cx: &App,
) -> Stateful<Div> {
    let tid = thread_id.to_owned();
    let ui_c = ui.clone();
    let svc = service.clone();
    let par = parent.clone();
    let svc_dismiss = service.clone();
    let par_dismiss = parent.clone();
    v_flex()
        .id("chat-review-uncertain-banner")
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_1p5()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().danger)
        .child(notice_banner(
            NoticeTone::ErrorRed,
            "Uncertain disk state — verify files before writing",
            Some(
                concat!(
                    "An interrupted save or partial rollback could not verify every file. ",
                    "Nothing else will be written automatically until you inspect disk contents."
                )
                .into(),
            ),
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
                .children(statuses.iter().enumerate().map(|(idx, row)| {
                    let badge_color = match row.state {
                        FileDiskState::MatchesRequested => cx.theme().primary,
                        FileDiskState::Unchanged => cx.theme().muted_foreground,
                        FileDiskState::NeedsReview => cx.theme().danger,
                    };
                    h_flex()
                        .id(format!("chat-uncertain-file-{idx}"))
                        .w_full()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .rounded_sm()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .child(middle_truncate(&row.path, 38)),
                        )
                        .child(div().text_xs().text_color(badge_color).child(format!(
                            "{} · {}",
                            row.state.label(),
                            row.detail
                        )))
                })),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("chat-review-reconcile-uncertain")
                        .xsmall()
                        .primary()
                        .label("Re-check files on disk")
                        .on_click(move |_, _, cx| {
                            if !tid.is_empty() && !par.read(cx).is_any_break_ui_active(cx) {
                                let op_ids = svc
                                    .chat_get_thread(&tid)
                                    .map(|v| v.unresolved_op_ids)
                                    .unwrap_or_default();
                                if let Err(err) = svc
                                    .workspace_reconcile_uncertain_review_for_thread(&tid, &op_ids)
                                {
                                    ui_c.update(cx, |u, cx| {
                                        u.bump_gen_and_toast(format!(
                                            "Disk re-check failed: {err}"
                                        ));
                                        cx.notify();
                                    });
                                }
                            }
                            par.update(cx, |_, cx| cx.notify());
                        }),
                )
                .child(
                    Button::new("chat-review-dismiss-uncertain")
                        .xsmall()
                        .ghost()
                        .label("Acknowledge & dismiss")
                        .on_click(move |_, _, cx| {
                            let _ = svc_dismiss.workspace_dismiss_uncertain_review();
                            par_dismiss.update(cx, |_, cx| cx.notify());
                        }),
                ),
        )
}

fn render_guest_check_comparison_card(
    thread: &ConversationThread,
    patch: &StagedPatch,
    grant: Option<&ProjectGrant>,
    find_input: &Entity<InputState>,
    service: &DesktopService,
    parent: &Entity<WorkspaceWindow>,
    cx: &App,
) -> Stateful<Div> {
    let active_recipe = thread.check_recipe;
    let compare_on = thread.check_compare_original;
    let selected_count = patch.selected_count();
    let has_js = patch
        .edits
        .iter()
        .any(|e| e.selected && is_javascript(&e.rel_path));
    let has_notebook = patch.edits.iter().any(|e| {
        e.selected
            && std::path::Path::new(&e.rel_path)
                .file_name()
                .is_some_and(|n| n == "notebook.py")
    });
    let current_binding = compute_check_binding(patch, grant);
    let report_stale = thread.check_report.as_ref().is_some_and(|report| {
        matches!(patch.guest_check, GuestCheckState::Stale { .. })
            || is_check_report_stale(thread, patch, grant, report)
    });
    let awaiting = matches!(patch.guest_check, GuestCheckState::AwaitingApproval { .. });
    let current_plan = thread
        .check_plan_preview
        .as_ref()
        .filter(|plan| plan.binding == current_binding);
    let current_report = thread
        .check_report
        .as_ref()
        .filter(|_| !report_stale && !awaiting);
    let scope_note = current_report
        .map(|r| r.scope.summary.clone())
        .or_else(|| current_plan.map(|p| p.scope.summary.clone()))
        .unwrap_or_else(|| {
            let noun = if selected_count == 1 { "file" } else { "files" };
            format!(
                concat!(
                    "Selected files only ({} {} copied into /work). ",
                    "Unselected project files and external dependencies are excluded."
                ),
                selected_count, noun
            )
        });

    v_flex()
        .id("chat-guest-check-comparison-card")
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .p_2p5()
        .gap_1p5()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .overflow_hidden()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .max_w_full()
                        .text_xs()
                        .font_semibold()
                        .child("Isolated Linux Check · Original vs Proposed"),
                )
                .child({
                    let svc = service.clone();
                    let par = parent.clone();
                    let mut btn = Button::new("chat-guest-toggle-compare")
                        .xsmall()
                        .label(if compare_on {
                            "Comparing both"
                        } else {
                            "Proposed only"
                        })
                        .on_click(move |_, _, cx| {
                            let _ =
                                svc.workspace_set_guest_check_options(active_recipe, !compare_on);
                            par.update(cx, |_, cx| cx.notify());
                        });
                    btn = if compare_on {
                        btn.primary()
                    } else {
                        btn.ghost()
                    };
                    btn
                }),
        )
        .child(h_flex().w_full().gap_1().flex_wrap().children(
            CheckRecipe::ALL.iter().copied().map(|recipe| {
                let svc = service.clone();
                let par = parent.clone();
                let incompatible = (recipe.uses_node() && !has_js)
                    || (recipe == CheckRecipe::Notebook && !has_notebook);
                let mut btn = Button::new(format!("chat-guest-recipe-{recipe:?}"))
                    .xsmall()
                    .disabled(incompatible)
                    .label(recipe.label())
                    .on_click(move |_, _, cx| {
                        let _ = svc.workspace_set_guest_check_options(recipe, compare_on);
                        par.update(cx, |_, cx| cx.notify());
                    });
                if incompatible {
                    btn = btn.tooltip(if recipe.uses_node() {
                        "Requires a selected JavaScript file (.js, .mjs, .cjs)."
                    } else {
                        "Requires a selected notebook.py file."
                    });
                }
                btn = if active_recipe == recipe {
                    btn.primary()
                } else {
                    btn.ghost()
                };
                btn
            }),
        ))
        .when(active_recipe == CheckRecipe::Find, |card| {
            let svc = service.clone();
            let par = parent.clone();
            let inp = find_input.clone();
            let apply_btn = Button::new("chat-guest-find-term-apply")
                .xsmall()
                .ghost()
                .label("Set term")
                .on_click(move |_, _, cx| {
                    let term = inp.read(cx).value().to_string();
                    let _ = svc.workspace_set_guest_check_search_term(&term);
                    par.update(cx, |_, cx| cx.notify());
                });
            card.child(
                div()
                    .id("chat-guest-find-term-row")
                    .w_full()
                    .min_w_0()
                    .child(input_bar(
                        "chat-guest-find-term-input",
                        Some(find_input),
                        apply_btn,
                    )),
            )
        })
        .child(
            div()
                .id("chat-guest-scope-disclosure")
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Scope: {scope_note}")),
        )
        .child(
            v_flex()
                .id("chat-guest-check-comparison-body")
                .max_h(px(200.))
                .w_full()
                .min_w_0()
                .overflow_y_scroll()
                .when_some(
                    current_plan.filter(|_| current_report.is_none()),
                    |body, plan| {
                        body.child(
                            h_flex()
                                .id("chat-guest-plan-comparison")
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .flex_wrap()
                                .when_some(plan.original_command.as_ref(), |row, orig_cmd| {
                                    row.child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(180.))
                                            .p_1p5()
                                            .rounded_sm()
                                            .bg(cx.theme().background)
                                            .border_1()
                                            .border_color(cx.theme().border)
                                            .child(
                                                div().text_xs().font_semibold().child("Original"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(orig_cmd.clone()),
                                            ),
                                    )
                                })
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(180.))
                                        .p_1p5()
                                        .rounded_sm()
                                        .bg(cx.theme().background)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .child(div().text_xs().font_semibold().child("Proposed"))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(plan.proposed_command.clone()),
                                        ),
                                ),
                        )
                    },
                )
                .when_some(thread.check_report.as_ref(), |body, report| {
                    let stale = report_stale;
                    let show_scope = stale || report.scope.summary != scope_note;
                    body.child(render_guest_check_report_excerpts(
                        report, stale, show_scope, cx,
                    ))
                }),
        )
}

fn render_guest_check_report_excerpts(
    report: &CheckReport,
    stale: bool,
    show_scope: bool,
    cx: &App,
) -> Stateful<Div> {
    let heading = if stale {
        format!("Previous · {}", report.label())
    } else {
        report.label()
    };
    v_flex()
        .id("chat-guest-check-report-box")
        .w_full()
        .min_w_0()
        .gap_1p5()
        .when(report.sources_changed, |el| {
            el.child(notice_banner(
                NoticeTone::SecurityOrange,
                "Project files changed after this check snapshot was prepared",
                Some(
                    "Disk files drifted after this snapshot was prepared. Click Review again before applying."
                        .into(),
                ),
                cx,
            ))
        })
        .when(stale && !report.sources_changed, |el| {
            el.child(notice_banner(
                NoticeTone::SecurityOrange,
                "Previous check · Selection, options, files or access changed",
                Some(
                    "Kept for reference only. Run checks again to evaluate the current selection and folder access."
                        .into(),
                ),
                cx,
            ))
        })
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(if stale {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().foreground
                })
                .child(heading),
        )
        .when(show_scope, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Checked scope: {}", report.scope.summary)),
            )
        })
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .flex_wrap()
                .when_some(report.original.as_ref(), |row, (orig_argv, orig_receipt)| {
                    let body = if orig_receipt.output.trim().is_empty() {
                        "(no output)".to_owned()
                    } else if orig_receipt.truncated {
                        format!("{}\n[Output shortened]", orig_receipt.output)
                    } else {
                        orig_receipt.output.clone()
                    };
                    row.child(
                        v_flex()
                            .id("chat-guest-original-card")
                            .flex_1()
                            .min_w(px(200.))
                            .p_2()
                            .gap_1()
                            .rounded_sm()
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(div().text_xs().font_semibold().child(format!(
                                "Original · {} · Exit {} · {} ms",
                                orig_receipt.label(report.recipe),
                                orig_receipt.exit_code,
                                orig_receipt.elapsed_ms
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format_command_line(orig_argv)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .child(SelectableText::new("chat-guest-original-output", body)),
                            ),
                    )
                })
                .child(match &report.outcome {
                    CheckOutcome::Complete(prop_receipt) => {
                        let body = if prop_receipt.output.trim().is_empty() {
                            "(no output)".to_owned()
                        } else if prop_receipt.truncated {
                            format!("{}\n[Output shortened]", prop_receipt.output)
                        } else {
                            prop_receipt.output.clone()
                        };
                        v_flex()
                            .id("chat-guest-proposed-card")
                            .flex_1()
                            .min_w(px(200.))
                            .p_2()
                            .gap_1()
                            .rounded_sm()
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(div().text_xs().font_semibold().child(format!(
                                "Proposed · {} · Exit {} · {} ms",
                                prop_receipt.label(report.recipe),
                                prop_receipt.exit_code,
                                prop_receipt.elapsed_ms
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} · snap {} · img {}",
                                        format_command_line(&report.proposed_argv),
                                        middle_truncate(&prop_receipt.snapshot_sha256, 12),
                                        middle_truncate(&prop_receipt.image_sha256, 12)
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .child(SelectableText::new("chat-guest-proposed-output", body)),
                            )
                    }
                    CheckOutcome::Stopped => v_flex()
                        .id("chat-guest-stopped-card")
                        .flex_1()
                        .min_w(px(200.))
                        .p_2()
                        .rounded_sm()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(div().text_xs().font_semibold().child("Proposed · Stopped"))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(SelectableText::new(
                                    "chat-guest-stopped-output",
                                    "Stopped before the isolated Linux check finished.",
                                )),
                        ),
                    CheckOutcome::Unavailable(reason) => v_flex()
                        .id("chat-guest-unavailable-card")
                        .flex_1()
                        .min_w(px(200.))
                        .p_2()
                        .rounded_sm()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child("Proposed · Unavailable"),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(SelectableText::new(
                                    "chat-guest-unavailable-output",
                                    reason.clone(),
                                )),
                        ),
                }),
        )
        .child(
            div()
                .id("chat-guest-check-binding-meta")
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "Review binding {} · {}",
                    middle_truncate(&report.binding, 16),
                    human_plural(
                        report.fingerprints.len(),
                        "SHA-256 file fingerprint",
                        "SHA-256 file fingerprints",
                    ),
                )),
        )
}
