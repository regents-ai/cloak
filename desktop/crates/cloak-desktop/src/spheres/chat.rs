//! Unified Chat & Nanocode Desktop Agent workspace (`PRD §1.2, §4, §6-§11`, `WP-2A`).

mod break_ui;
mod details;
mod picker;
pub(crate) mod popout;
pub use popout::{
    close_all_popouts_for_lock, flush_all_locked_windows, has_pending_dock_for_window,
    is_chat_popout,
};
mod project_rail;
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
use self::project_rail::{
    MAX_RAIL_DEPTH, MAX_RAIL_ENTRIES, render_project_rail, scan_project_files_bounded,
    should_auto_show_project_rail,
};
use self::review::render_review_card;
use self::saved_work::SavedWork;
use self::sidebar::render_thread_sidebar;
use self::state::{
    ChatCtx, ChatUiState, ChatViewCtx, CompactPane, LinkHoverCallback, chat_activity_label,
    inset_box, load_project_rail_open, load_sidebar_open, muted_xs, render_message_card,
    render_running_activity_bar, render_work_trace_section, sent_files, set_project_rail_open,
    set_sidebar_open, toggle_xsmall_btn,
};
pub(crate) use self::state::{is_chat_narrow_320, toggle_chat_narrow_320};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::external_mcp::WorkspaceMcpTools;
use cloak_desktop_service::domains::voice::{DictationState, PlaybackState, VoicePackState};
use cloak_desktop_service::domains::workspace_agent::catalog::ROUTE_CATALOG;
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    CheckOutcome, CheckRecipe, CheckReport, format_command_line, is_javascript,
};
use cloak_desktop_service::domains::workspace_agent::project_commit::{
    FileDiskState, FileRecoveryStatus, ReviewState,
};
use cloak_desktop_service::domains::workspace_agent::{
    ReasoningEffort, compute_context_usage_estimate, normalize_search_text,
};
use cloak_desktop_service::{
    AgentRunState, BoundlessRailKind, BoundlessSessionScopeKind, ChatMode, ConversationThread,
    DesktopService, GuestCheckState, MessageCompletionStatus, ProjectGrant, StagedPatch,
    WorkspaceMessage, compute_check_binding, is_check_report_stale, parse_usd_micros_checked,
    validate_boundless_session_budget,
};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, RegentsSubRoute, SettingsSubRoute,
};
use cloak_ui_kit::{
    AgentDetailsSpec, BrandLogo, BreakUiMode, Btn, ElementTier, Format, INPUT_MAX_NAME,
    LucideIcon, NoticeTone, PostureBanner, PrivacyBadgeTone, SHOW_BREAK_UI, ThemeTokens,
    UiSurface, agent_details_badge, agent_details_tooltip_text, banner, brand_logo,
    break_ui_mode_for, capped_input, card_box, col, end_truncate, format_thousands,
    format_usd_micros, human_plural, input_bar, link_hover_bar, lucide_icon, middle_truncate, pick,
    privacy_pill, row_wrap, section_heading_xs, wrap_bar, zk_api_circle_mark,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, TextareaState},
    live_region::LiveRegion,
    message_scroller::MessageScroller,
    popover::Popover,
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

impl ChatSphereSurface {
    fn sync_search_cache(
        &self,
        ui: &Entity<ChatUiState>,
        ws: &cloak_desktop_service::WorkspaceAgentSnapshot,
        window: &mut Window,
        cx: &mut App,
    ) {
        let search_raw = ui.read(cx).search_input.read(cx).value().to_string();
        let draft_now = self.chat_input.read(cx).value().to_string();
        let active_popped_out = !ws.active_thread_id.is_empty()
            && popout::is_thread_popped_out(&ws.active_thread_id, cx);
        let needs_refresh = {
            let u = ui.read(cx);
            u.search_cache_query != search_raw
                || u.search_cache_revision != ws.search_revision
                || (!search_raw.trim().is_empty()
                    && (u.search_cache_live_draft != draft_now
                        || u.search_cache_active_thread_id != ws.active_thread_id
                        || u.search_cache_active_popped_out != active_popped_out))
        };
        if !needs_refresh {
            return;
        }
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
        if q_norm.is_empty() {
            return;
        }
        let svc = self.service.clone();
        let active_tid = ws.active_thread_id.clone();
        let weak_ui = ui.downgrade();
        let weak_sess = self.session.downgrade();
        let win_handle = window.window_handle();
        cx.spawn(async move |cx| {
            let matched = cx
                .background_executor()
                .spawn(async move {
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

    fn sync_voice_state(
        &self,
        ui: &Entity<ChatUiState>,
        voice_snap: &cloak_desktop_service::domains::voice::VoiceDomainSnapshot,
        window: &mut Window,
        cx: &mut App,
    ) {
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
                        self.service
                            .voice_sync_live_draft(active_gen, &current_input);
                        ui.update(cx, |u, _| u.last_synced_dictated_draft = current_input);
                    } else if composed_draft != &last_synced {
                        let next = composed_draft.clone();
                        self.saved_work
                            .update(cx, |e, cx| e.set_draft(next.clone(), window, cx));
                        ui.update(cx, |u, _| u.last_synced_dictated_draft = next);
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
                        let next = final_draft.clone();
                        self.saved_work
                            .update(cx, |e, cx| e.set_draft(next.clone(), window, cx));
                        ui.update(cx, |u, _| u.last_synced_dictated_draft = next);
                    }
                    ui.update(cx, |u, _| u.dictation_generation = None);
                }
                DictationState::Listening { .. } => {
                    ui.update(cx, |u, _| u.dictation_generation = None);
                }
            }
        }
        match &voice_snap.playback_state {
            PlaybackState::Error { reason }
                if ui.read(cx).last_playback_error.as_deref() != Some(reason.as_str()) =>
            {
                let msg = reason.clone();
                ui.update(cx, |u, _| {
                    u.last_playback_error = Some(msg.clone());
                    u.bump_gen_and_toast(msg);
                });
            }
            PlaybackState::Error { .. } => {}
            _ if ui.read(cx).last_playback_error.is_some() => {
                ui.update(cx, |u, _| u.last_playback_error = None);
            }
            _ => {}
        }
    }

    fn sync_project_rail_cache(
        &self,
        ui: &Entity<ChatUiState>,
        grant: Option<&ProjectGrant>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let active_grant = grant.filter(|g| !g.revoked);
        let next_key = active_grant.map(|g| (g.id.clone(), g.generation, g.root_path.clone()));
        if ui.read(cx).project_rail_key == next_key {
            return;
        }
        let scan_gen = ui.update(cx, |u, _| {
            u.project_rail_key = next_key.clone();
            u.project_rail_scan_gen = u.project_rail_scan_gen.saturating_add(1);
            u.project_rail_entries.clear();
            u.project_rail_truncated = false;
            u.project_rail_error = None;
            u.project_rail_scanning = next_key.is_some();
            u.project_rail_scan_gen
        });
        let Some(g) = active_grant else {
            return;
        };
        let root_path = g.root_path.clone();
        let excluded = g.excluded_patterns.clone();
        let weak_ui = ui.downgrade();
        let weak_sess = self.session.downgrade();
        let captured_svc_gen = self.session.read(cx).service_generation;
        let win_handle = window.window_handle();
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    scan_project_files_bounded(
                        &root_path,
                        &excluded,
                        MAX_RAIL_ENTRIES,
                        MAX_RAIL_DEPTH,
                    )
                })
                .await;
            let session_ok = weak_sess
                .read_with(cx, |s, _| {
                    !s.locked && s.service_generation == captured_svc_gen
                })
                .unwrap_or(false);
            let mut updated = false;
            let _ = weak_ui.update(cx, |u, cx| {
                if session_ok && u.project_rail_scan_gen == scan_gen {
                    u.project_rail_entries = result.entries;
                    u.project_rail_truncated = result.truncated;
                    u.project_rail_error = result.error;
                    u.project_rail_scanning = false;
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

impl RenderOnce for ChatSphereSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let win_id = self.parent.read(cx).window_id.clone();
        let saved_sidebar_open = load_sidebar_open(&win_id, window, cx);
        let saved_project_rail_open = load_project_rail_open(&win_id, window, cx);
        let viewport = window.viewport_size();
        let narrow_320 = is_chat_narrow_320(&win_id, cx);
        let compact = narrow_320
            || viewport.width < px(626.) + cx.theme().font_size * 18.
            || viewport.height < cx.theme().font_size * 33.;
        let tight = narrow_320 || viewport.width < px(72.) + cx.theme().font_size * 28.;
        let wide_for_rail =
            should_auto_show_project_rail(f32::from(viewport.width), compact, narrow_320);
        let ui = window.use_keyed_state("cloak-chat-ui-state", cx, |window, cx| {
            let mut st = ChatUiState::new(window, cx);
            st.sidebar_open = !compact && saved_sidebar_open;
            st.project_rail_open = wide_for_rail && saved_project_rail_open;
            st
        });
        let was_compact = window.use_keyed_state("cloak-chat-was-compact", cx, |_, _| false);
        if *was_compact.read(cx) != compact {
            was_compact.update(cx, |v, _| *v = compact);
            ui.update(cx, |u, _| {
                u.sidebar_open = !compact && saved_sidebar_open;
                u.project_rail_open = wide_for_rail && saved_project_rail_open;
                u.details_open = false;
                u.compact_controls_open = false;
            });
        }
        let was_wide_rail =
            window.use_keyed_state("cloak-chat-was-wide-rail", cx, |_, _| wide_for_rail);
        if *was_wide_rail.read(cx) != wide_for_rail {
            was_wide_rail.update(cx, |v, _| *v = wide_for_rail);
            ui.update(cx, |u, _| {
                u.project_rail_open = wide_for_rail && saved_project_rail_open;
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
                .child(muted_xs("Cloak is locked.", cx))
                .into_any_element();
        }

        let break_mode = break_ui_mode_for(&win_id, cx);
        let ui_snap = ui.read(cx);
        let (
            raw_sidebar_open,
            raw_project_rail_open,
            raw_details_open,
            compact_controls_open,
            show_prefs_strip,
        ) = (
            ui_snap.sidebar_open,
            ui_snap.project_rail_open,
            ui_snap.details_open,
            ui_snap.compact_controls_open,
            ui_snap.show_prefs_strip,
        );
        let toast_text = ui_snap.status_toast.as_ref().map(|(_, t)| t.clone());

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
        if break_mode == BreakUiMode::Normal {
            if ui.read(cx).active_draft_thread_id != ws.active_thread_id {
                let next_tid = ws.active_thread_id.clone();
                ui.update(cx, |u, cx| {
                    u.on_thread_changed(next_tid, &self.service, window, cx);
                });
                self.saved_work
                    .update(cx, |e, cx| e.bind(&ws.active_thread_id, window, cx));
            }
            self.sync_search_cache(&ui, &ws, window, cx);
        }
        self.sync_voice_state(&ui, &voice_snap, window, cx);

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
        if break_mode == BreakUiMode::Normal {
            self.sync_project_rail_cache(&ui, active_grant, window, cx);
        }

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

        let compact_header = compact.then(|| {
            let compact_title = active_thread
                .map(|t| end_truncate(&t.title, 20))
                .unwrap_or_else(|| "Chat".into());
            let has_thread = active_thread.is_some();
            let pane_btn =
                |id: &'static str, label: &'static str, active: bool, pane: CompactPane| {
                    let (ui_c, wid) = (ui.clone(), win_id.clone());
                    toggle_xsmall_btn(id, label, active).on_click(move |_, _, cx| {
                        ui_c.update(cx, |u, cx| u.toggle_compact_pane(pane, cx));
                    })
                };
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
                        .gap_0p5()
                        .child(pane_btn(
                            "chat-compact-threads",
                            "Threads",
                            raw_sidebar_open,
                            CompactPane::Threads,
                        ))
                        .child(pane_btn(
                            "chat-compact-project",
                            "Files",
                            raw_project_rail_open,
                            CompactPane::Project,
                        ))
                        .child(
                            pane_btn(
                                "chat-compact-details",
                                "Details",
                                raw_details_open && has_thread,
                                CompactPane::Details,
                            )
                            .disabled(!has_thread),
                        )
                        .child(pane_btn(
                            "chat-compact-tools",
                            "Tools",
                            compact_controls_open,
                            CompactPane::Controls,
                        )),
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
                let primary = cloak_platform::PlatformCapabilities::current()
                    .is_primary_key_modifier(k.modifiers.platform, k.modifiers.control);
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
                LiveRegion::new(
                    "chat-run-live-region",
                    build_live_announcement(active_thread),
                )
                .absolute()
                .size_0()
                .overflow_hidden(),
            );
        if let Some(hdr) = compact_header {
            body = body.child(hdr);
            split = if raw_sidebar_open {
                split.child(render_thread_sidebar(
                    &render_data.thread_summaries,
                    active_thread,
                    true,
                    &view_ctx,
                    cx,
                ))
            } else if raw_project_rail_open {
                split.child(render_project_rail(
                    active_thread,
                    active_grant,
                    active_patch_for_sync,
                    true,
                    &view_ctx,
                    cx,
                ))
            } else if raw_details_open && let Some(t) = active_thread {
                split.child(render_details_drawer(t, active_grant, true, &view_ctx, cx))
            } else if compact_controls_open {
                split.child(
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
                )
            } else {
                split.child(render_center_column(
                    &render_data,
                    active_thread,
                    active_grant,
                    &find_input,
                    &view_ctx,
                    tight,
                    cx,
                ))
            };
        } else {
            body = body.child(top_bar).when(show_prefs_strip, |el| {
                el.child(div().w_full().min_w_0().px_3().pt_2().child(prefs_header))
            });
            split = split
                .when(raw_sidebar_open, |el| {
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
                .when_some(active_thread.filter(|_| raw_details_open), |el, t| {
                    el.child(render_details_drawer(t, active_grant, false, &view_ctx, cx))
                })
                .when(!raw_details_open && raw_project_rail_open, |el| {
                    el.child(render_project_rail(
                        active_thread,
                        active_grant,
                        active_patch_for_sync,
                        false,
                        &view_ctx,
                        cx,
                    ))
                });
        }
        let body = body
            .when_some(toast_text, |el, msg| {
                el.child(
                    div().px_3().pt_1().child(
                        muted_xs(msg, cx)
                            .id("chat-status-toast")
                            .max_h(viewport.height * 0.16)
                            .overflow_y_scroll()
                            .px_2p5()
                            .py_1()
                            .rounded_sm()
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border),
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
    let logo = match route_id {
        "zkapi" => return zk_api_circle_mark(size_px, cx),
        "gray" => return super::cloud::gray_brand_mark(size_px, cx),
        "near" => Some(BrandLogo::Near),
        "phala" => Some(BrandLogo::Phala),
        "venice" => Some(BrandLogo::Venice),
        "surplus" => Some(BrandLogo::Surplus),
        "tempo" | "boundless_x402" | "boundless_key" => Some(BrandLogo::Boundless),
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
        brand_logo(mark, size_px, cx.theme().is_dark())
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
    let ctx = view_ctx.ctx();
    let (profile, offline) = (
        view_ctx.sess.security_profile,
        view_ctx.sess.offline_session_enforced,
    );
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
    wrap_bar()
        .id("chat-picker-brand-strip")
        .px_2()
        .py_1p5()
        .gap_1p5()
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
                    let (ctx_c, rid, is_cloud) = (ctx.clone(), r.route_id.to_owned(), r.is_cloud);
                    let chip = Button::new(format!("chat-picker-brand-{}", r.route_id))
                        .xsmall()
                        .disabled(!can_select)
                        .accessibility_label(r.display_name)
                        .on_click(move |_, _, cx| {
                            if let Some((mid, mname)) = target_model.as_ref() {
                                ctx_c.pick_route(&rid, mid, mname, is_cloud, cx);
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
                    if is_active {
                        chip.primary()
                    } else {
                        chip.ghost()
                    }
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
        AgentRunState::Stopped => pick(
            t.messages
                .last()
                .is_some_and(|m| m.completion_status == Some(MessageCompletionStatus::Interrupted)),
            "Interrupted.",
            "Stopped.",
        )
        .into(),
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
    let ctx = view_ctx.ctx();
    let sess = view_ctx.sess;
    let ui_read = view_ctx.ui.read(cx);
    let (details_open, sidebar_open, project_rail_open) = (
        ui_read.details_open,
        ui_read.sidebar_open,
        ui_read.project_rail_open,
    );
    let win_id = view_ctx.parent.read(cx).window_id.clone();
    let door_snap = view_ctx.service.door_gateway_snapshot();
    let (posture_text, posture_tone) =
        build_posture_summary(thread, grant, sess, &door_snap, compact);
    let effective_route = thread
        .and_then(|t| t.locked_route.as_ref().map(|l| l.route_id.as_str()))
        .or_else(|| thread.map(|t| t.selected_route_id.as_str()))
        .unwrap_or("local")
        .to_owned();
    let is_cloud_route = effective_route != "local" && effective_route != "external_local";
    let empty_local = || {
        (!is_cloud_route)
            .then(cloak_desktop_service::domains::workspace_agent::runtime::configured_env_local_server_label)
            .flatten()
            .unwrap_or_else(|| "No local model".to_owned())
    };
    let model_label = thread
        .filter(|t| !t.selected_model.trim().is_empty())
        .map(|t| end_truncate(&t.selected_model, 26))
        .unwrap_or_else(empty_local);
    let break_mode = break_ui_mode_for(&win_id, cx);
    let paranoid_on = door_snap.paranoid.enabled;
    let active_tid = thread.map(|t| t.id.clone()).unwrap_or_default();
    let is_popped_out = !active_tid.is_empty() && popout::is_thread_popped_out(&active_tid, cx);
    let db_path = view_ctx.service.db_path();
    let show_agent_tooltips =
        !sess.locked && WorkspaceWindow::settings_show_agent_tooltips_for(&win_id, &db_path, cx);
    let door_port = door_snap.bound_port.unwrap_or(door_snap.configured_port);
    let models_endpoint = format!("http://127.0.0.1:{door_port}/v1/models");
    let popout_hotkey =
        crate::spheres::settings::shortcut_display_for(&win_id, &db_path, "pop_out_chat", cx);
    let cloud_allowed = !sess.offline_session_enforced && sess.security_profile.allows_any_cloud();
    let project_label = grant
        .filter(|g| !g.revoked)
        .map(|g| format!("Project: {}", end_truncate(&g.name, 16)))
        .unwrap_or_else(|| "No Project".to_owned());
    let (usage_label, credits_label) = build_toolbar_usage_and_credits(thread, cloud_allowed);

    let win_id_sb = win_id.clone();
    let picker_label = format!("Model: {model_label}");
    let picker_btn = {
        let ctx_p = ctx.clone();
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
                let opening = !ctx_p.ui.read(cx).picker_open;
                if opening {
                    ctx_p.service.workspace_refresh_local_models_async();
                }
                ctx_p.ui.update(cx, |u, cx| {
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
    };
    let mode_dest = if is_cloud_route {
        CloakDestination::Cloud {
            sub: CloudSubRoute::from_alias(&effective_route).unwrap_or(CloudSubRoute::Overview),
        }
    } else {
        CloakDestination::Local {
            sub: LocalSubRoute::Models,
        }
    };
    let in_break = break_mode != BreakUiMode::Normal;
    let is_locked = sess.locked;
    let paranoid_label = pick(paranoid_on, "Paranoid: ON", "Paranoid Mode");
    let paranoid_tip = if is_locked {
        "Unlock Cloak to change Paranoid Mode"
    } else if in_break {
        "Disabled while BreakUI preview is active"
    } else if paranoid_on {
        "Turn off Paranoid Mode and restore previous posture"
    } else {
        "Enable 1-click Paranoid Mode (Anonymous cloud, Tor cover traffic, prompt rewriting)"
    };
    let tid_pop = active_tid.clone();
    let sidebar_btn = ctx.act(
        "chat-toggle-sidebar",
        pick(sidebar_open, "Hide chats", "Chats"),
        Btn::Ghost,
        move |ctx, w, cx| {
            let next = ctx.ui.update(cx, |u, cx| {
                u.sidebar_open = !u.sidebar_open;
                cx.notify();
                u.sidebar_open
            });
            if !compact {
                set_sidebar_open(&win_id_sb, next, w, cx);
            }
        },
    );
    let project_btn = ctx
        .nav_btn(
            "chat-toolbar-project-pill",
            project_label,
            CloakDestination::Local {
                sub: LocalSubRoute::MemoryProjects,
            },
        )
        .tooltip("Manage project scopes and memory in Local -> Projects");
    let posture_badge = agent_details_badge(
        "agent-badge-chat-posture",
        &CHAT_POSTURE_AGENT_SPEC,
        Some("cloak capabilities --json"),
        Some(&format!(
            "http://127.0.0.1:{door_port}/v1/context/capabilities"
        )),
        show_agent_tooltips,
        cx,
    );
    let model_badge = agent_details_badge(
        "agent-badge-chat-model-picker",
        &CHAT_MODEL_PICKER_AGENT_SPEC,
        Some("cloak mcp-bridge"),
        Some(&models_endpoint),
        show_agent_tooltips,
        cx,
    );
    let usage_btn = ctx
        .act(
            "chat-toolbar-usage-pill",
            usage_label,
            Btn::Ghost,
            move |ctx, w, cx| {
                if is_cloud_route && cloud_allowed {
                    ctx.navigate(
                        CloakDestination::Cloud {
                            sub: CloudSubRoute::Activity,
                        },
                        w,
                        cx,
                    );
                } else {
                    ctx.ui.update(cx, |u, cx| {
                        u.details_open = true;
                        cx.notify();
                    });
                }
            },
        )
        .tooltip(pick(
            is_cloud_route && cloud_allowed,
            "Inspect thread token usage and Cloud Activity",
            "Inspect thread turn receipts in Details",
        ));
    let nav_specs = [
        (
            "chat-toolbar-credits-readout",
            credits_label,
            "Open Cloud & Credits balances and spend caps",
            CloakDestination::Cloud {
                sub: CloudSubRoute::Overview,
            },
        ),
        (
            "chat-toolbar-phone-handoff",
            "Phone Handoff".into(),
            "Pair Regents Mobile or hand off conversations to your phone",
            CloakDestination::Regents {
                sub: RegentsSubRoute::Companion,
                item_id: None,
            },
        ),
    ];
    let popout_btn = ctx
        .btn(
            "chat-toolbar-popout-toggle",
            format!(
                "{} ({popout_hotkey})",
                pick(is_popped_out, "Dock", "Pop Out")
            ),
            if is_popped_out {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            tid_pop.is_empty(),
            move |ctx, w, cx| {
                let cmd = if is_popped_out {
                    PopOutCommand::Dock(tid_pop.clone())
                } else {
                    PopOutCommand::PopOutOrFocus(tid_pop.clone())
                };
                ctx.parent.update(cx, |v, cx| {
                    _ = popout::execute_popout_command(v, cmd, w, cx)
                });
            },
        )
        .tooltip(format!(
            "{} ({popout_hotkey})",
            pick(
                is_popped_out,
                "Return conversation to Main Window",
                "Open conversation in a separate window",
            )
        ));
    let mode_btn = ctx
        .nav_btn("chat-toolbar-mode-settings", "Mode Settings", mode_dest)
        .tooltip(pick(
            is_cloud_route,
            "Manage Cloud route settings and credentials",
            "Manage Local Models and on-device engines",
        ));
    let paranoid_btn = ctx
        .btn(
            "chat-paranoid-toggle",
            paranoid_label,
            if paranoid_on { Btn::Danger } else { Btn::Ghost },
            in_break || is_locked,
            move |ctx, _, cx| {
                if !in_break && !is_locked {
                    ctx.parent
                        .update(cx, |v, cx| v.toggle_paranoid_mode_from_ui(!paranoid_on, cx));
                }
            },
        )
        .accessibility_label(pick(
            is_locked,
            "Unlock Cloak to change Paranoid Mode",
            paranoid_label,
        ))
        .tooltip(paranoid_tip);
    let win_id_rail = win_id.clone();
    let rail_showing = project_rail_open && !details_open;
    let project_rail_btn = ctx
        .act(
            "chat-project-rail-toggle",
            "Project",
            if rail_showing {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            move |ctx, w, cx| {
                let next = ctx.ui.update(cx, |u, cx| {
                    if u.details_open {
                        u.details_open = false;
                        u.project_rail_open = true;
                    } else {
                        u.project_rail_open = !u.project_rail_open;
                    }
                    cx.notify();
                    u.project_rail_open
                });
                if !compact {
                    set_project_rail_open(&win_id_rail, next, w, cx);
                }
            },
        )
        .tooltip("Show or hide the Project Files rail");
    let details_btn = ctx.act(
        "chat-details-toggle",
        "Details",
        if details_open {
            Btn::Primary
        } else {
            Btn::Ghost
        },
        |ctx, _, cx| {
            ctx.ui.update(cx, |u, cx| {
                u.details_open = !u.details_open;
                cx.notify();
            });
        },
    );
    let demo_btn = SHOW_BREAK_UI.then(|| {
        ctx.act(
            "chat-composer-demo-run",
            "Test Stop",
            Btn::Ghost,
            |ctx, _, cx| {
                let _ = ctx
                    .service
                    .workspace_begin_running_activity("Reading event notes");
                ctx.notify(cx);
            },
        )
    });

    let left = row_wrap()
        .child(sidebar_btn)
        .child(project_btn)
        .child(privacy_pill(posture_text, posture_tone, cx))
        .children(posture_badge)
        .child(picker_btn)
        .children(model_badge);
    let right = row_wrap()
        .child(usage_btn)
        .children(
            nav_specs
                .into_iter()
                .map(|(id, lbl, tip, dest)| ctx.nav_btn(id, lbl, dest).tooltip(tip)),
        )
        .child(popout_btn)
        .child(mode_btn)
        .child(paranoid_btn)
        .child(project_rail_btn)
        .child(details_btn)
        .children(demo_btn);

    wrap_bar()
        .id("chat-top-workspace-bar")
        .px_3()
        .py_2()
        .justify_between()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(left)
        .child(right)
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
        human_plural(turns, "turn", "turns")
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
    (end_truncate(&raw, if narrow_320 { 28 } else { 52 }), base.1)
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
    let ctx = view_ctx.ctx();
    let ui_read = view_ctx.ui.read(cx);
    let (picker_open, folder_picker_open) = (ui_read.picker_open, ui_read.folder_picker_open);
    let in_break_ui = view_ctx.parent.read(cx).is_any_break_ui_active(cx);
    let paranoid_banner = (!in_break_ui)
        .then(|| view_ctx.service.door_gateway_snapshot().paranoid)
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

    let mut guidance_items: Vec<AnyElement> = Vec::new();
    if folder_picker_open {
        let folder_inp = view_ctx.ui.read(cx).folder_input.clone();
        let (f_browse, f_submit) = (folder_inp.clone(), folder_inp.clone());
        let browse_btn = ctx.btn(
            "chat-folder-browse-btn",
            "Browse…",
            Btn::Ghost,
            view_ctx.sess.locked || in_break_ui,
            move |ctx, w, cx| {
                ctx.prompt_path_into_input(
                    PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("Choose a project folder".into()),
                    },
                    f_browse.clone(),
                    w,
                    cx,
                );
            },
        );
        let grant_btn = ctx.act(
            "chat-folder-grant-submit",
            "Grant folder",
            Btn::Primary,
            move |ctx, w, cx| {
                let raw = f_submit.read(cx).value().to_string();
                match ctx.service.workspace_grant_folder_path(&raw) {
                    Ok(_) => {
                        f_submit.update(cx, |s, cx| s.set_value("", w, cx));
                        ctx.ui.update(cx, |u, _| u.folder_picker_open = false);
                        ctx.toast("Granted scoped folder access.", cx);
                    }
                    Err(err) => ctx.toast(format!("Folder grant refused: {err}"), cx),
                }
            },
        );
        guidance_items.push(
            wrap_bar()
                .gap_1p5()
                .child(
                    Input::new(&folder_inp)
                        .id("chat-folder-path-input")
                        .flex_1()
                        .min_w(px(160.)),
                )
                .child(browse_btn)
                .child(grant_btn)
                .into_any_element(),
        );
    }
    if picker_open && let Some(t) = thread {
        let group = view_ctx.ui.read(cx).picker_group.clone();
        guidance_items.push(
            col()
                .gap_1p5()
                .child(render_picker_brand_strip(t, &group, view_ctx, cx))
                .child(render_two_part_route_picker(t, view_ctx, cx))
                .into_any_element(),
        );
    }
    if let Some(el) = thread.and_then(|t| render_route_lock_banner(t, view_ctx, cx)) {
        guidance_items.push(el.into_any_element());
    }
    let mut push_banner = |tone, title: String, body: String| {
        guidance_items.push(banner(tone, title, body, cx).into_any_element());
    };
    if let Some(p) = paranoid_banner {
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
        push_banner(
            tone,
            format!("Paranoid Mode · {}", p.status.pill_label),
            body,
        );
    }
    if let Some(load_err) = view_ctx.ws.storage_load_error.clone() {
        push_banner(
            NoticeTone::SecurityOrange,
            "Could not load one or more earlier saved chats from disk".into(),
            load_err,
        );
    }
    if let Some(t) = thread.filter(|t| t.exclude_personal_context || t.return_destination.is_some())
    {
        let mut label =
            "Isolated Work thread · Local only · Personal AI Profile excluded".to_owned();
        if let Some(src) = t.work_source_context.as_deref() {
            label.push_str(&format!(" · {src}"));
        }
        if let Some(task) = t.work_task_id.as_deref() {
            label.push_str(&format!(" ({task})"));
        }
        let return_btn = t.return_destination.clone().map(|link| {
            ctx.act(
                "chat-return-to-work",
                "Return to Work",
                Btn::Ghost,
                move |ctx, w, cx| {
                    ctx.parent
                        .update(cx, |v, cx| _ = v.apply_deep_link(&link, w, cx));
                },
            )
        });
        guidance_items.push(
            wrap_bar()
                .id("chat-isolated-work-banner")
                .px_2p5()
                .py_1p5()
                .justify_between()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .child(muted_xs(label, cx).flex_1().min_w_0())
                .children(return_btn)
                .into_any_element(),
        );
    }
    if let Some(t) = thread
        && let Some(note) = t.pending_mode_upgrade_prompt.clone()
    {
        let id = t.id.clone();
        let generation = t.active_run_generation;
        guidance_items.push(
            col()
                .gap_1p5()
                .child(banner(
                    NoticeTone::InfoBlue,
                    "Switch to Agent to inspect files and propose edits?",
                    note,
                    cx,
                ))
                .child(ctx.act(
                    "chat-upgrade-to-agent",
                    "Switch to Agent",
                    Btn::Primary,
                    move |ctx, _, cx| {
                        let _ = ctx
                            .service
                            .workspace_accept_mode_upgrade_for(&id, generation);
                        ctx.notify(cx);
                    },
                ))
                .into_any_element(),
        );
    }
    if let Some(t) = thread
        && let Some(preview) = t.cloud_inspector.clone()
    {
        let pending_txt = t.pending_cloud_prompt.clone();
        let generation = t.active_run_generation;
        let id = t.id.clone();
        let approve = ctx.act(
            "chat-cloud-approve-send",
            "Approve & Send",
            Btn::Primary,
            move |ctx, _, cx| {
                let _ = ctx
                    .service
                    .workspace_resolve_cloud_disclosure_for(&id, generation, true, false);
                ctx.notify(cx);
            },
        );
        let id = t.id.clone();
        let exclude = ctx.act(
            "chat-cloud-exclude-folder",
            "Exclude folder",
            Btn::Ghost,
            move |ctx, _, cx| {
                let _ = ctx
                    .service
                    .workspace_resolve_cloud_disclosure_for(&id, generation, false, true);
                ctx.notify(cx);
            },
        );
        let id = t.id.clone();
        let local = ctx.act(
            "chat-cloud-continue-local",
            "Continue locally in new chat",
            Btn::Ghost,
            move |ctx, w, cx| {
                ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
                if ctx
                    .service
                    .workspace_resolve_cloud_disclosure_for(&id, generation, false, false)
                    .is_err()
                {
                    ctx.notify(cx);
                    return;
                }
                let next = ctx.service.workspace_start_new_chat_for_route(
                    "local",
                    "",
                    pending_txt.as_deref(),
                );
                ctx.switch_thread(next.active_thread_id, w, cx);
            },
        );
        guidance_items.push(
            col()
                .id("chat-cloud-disclosure-card")
                .gap_1p5()
                .when_some(t.pending_cloud_prompt.as_deref(), |card, prompt| {
                    let question = end_truncate(prompt, 160).replace(['\r', '\n'], " ");
                    card.child(
                        div()
                            .text_sm()
                            .child(format!("Message to send · “{question}”")),
                    )
                })
                .child(banner(
                    NoticeTone::SecurityOrange,
                    format!(
                        "Send folder excerpts to {} ({})?",
                        preview.provider_name, preview.destination_host
                    ),
                    format!(
                        "Eligible: {} · Excluded: {} · Cap: {} · Est: {}",
                        preview.eligible_categories.join("; "),
                        preview.excluded_categories.join("; "),
                        format_usd_micros(preview.spend_cap_micros),
                        format_usd_micros(preview.estimated_cost_micros)
                    ),
                    cx,
                ))
                .child(wrap_bar().child(approve).child(exclude).child(local))
                .into_any_element(),
        );
    }
    if let Some(t) = thread.filter(|t| t.run_state.is_active()) {
        let activity = chat_activity_label(&t.run_state, "Saving and verifying reviewed files")
            .unwrap_or_else(|| "Working".into());
        guidance_items.push(
            render_running_activity_bar("chat-running-activity-bar", activity, cx)
                .into_any_element(),
        );
    }
    if let Some(summary) = thread.and_then(|t| t.compacted_summary.clone()) {
        guidance_items.push(
            banner(NoticeTone::Neutral, "Conversation compacted", summary, cx).into_any_element(),
        );
    }
    if let Some(AgentRunState::NeedsReview { reason }) = thread
        .filter(|_| active_patch.is_none())
        .map(|t| &t.run_state)
    {
        let is_antseed_recovery = thread.is_some_and(|t| t.selected_route_id == "antseed")
            && (cloak_core::antseed_mcp::parse_verifier_mismatch_error(reason).is_some()
                || reason.contains("@antseed/antseed-verifier")
                || reason.contains("Work → Antseed"));
        let mut review_banner = banner(
            NoticeTone::SecurityOrange,
            if is_antseed_recovery {
                "Antseed verifier or buyer needs attention (draft preserved)"
            } else {
                "Needs review"
            },
            reason.clone(),
            cx,
        );
        if is_antseed_recovery {
            review_banner = review_banner.child(ctx.act(
                "chat-antseed-repair-cta",
                "Open Work → Antseed → Use…",
                Btn::Primary,
                |ctx, w, cx| {
                    ctx.navigate(
                        CloakDestination::Work {
                            sub: cloak_platform::chrome::WorkSubRoute::Antseed,
                            item_id: Some("use".into()),
                        },
                        w,
                        cx,
                    );
                },
            ));
        }
        guidance_items.push(review_banner.into_any_element());
    }
    if view_ctx.ws.missing_local_model && thread.is_none_or(|t| t.selected_route_id == "local") {
        guidance_items.push(render_missing_model_card(view_ctx, cx).into_any_element());
    }
    if welcome {
        guidance_items.push(render_empty_welcome_state(view_ctx, tight, cx).into_any_element());
    }
    let guidance_id = if folder_picker_open {
        "chat-folder-guidance"
    } else if picker_open {
        "chat-picker-guidance"
    } else {
        "chat-guidance"
    };
    let guidance = v_flex()
        .id(guidance_id)
        .w_full()
        .min_w_0()
        .min_h_0()
        .gap_2p5()
        .overflow_y_scroll()
        .when(welcome, |el| el.flex_1())
        .when(!welcome, |el| el.flex_shrink_0().max_h(relative(0.4)))
        .children(guidance_items);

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
                        render_uncertain_recovery_banner(tid, statuses, &ctx, cx).flex_shrink_0(),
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
                            t, patch, grant, find_input, &ctx, cx,
                        ))
                    } else {
                        area
                    }
                }),
        )
        .when_some(view_ctx.ui.read(cx).hovered_link.clone(), |el, href| {
            el.child(link_hover_bar("chat-link-hover-preview", "Link", &href, cx))
        })
        .child(render_unified_composer(thread, grant, tight, view_ctx, cx))
}

fn render_empty_welcome_state(view_ctx: &ChatViewCtx<'_>, tight: bool, cx: &App) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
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
            muted_xs(
                "Your personal AI, under your control. Ask a question or grant a folder so \
                 Agent can read files, propose exact diffs, and run isolated checks before \
                 anything is saved.",
                cx,
            )
            .max_w(px(520.)),
        )
        .child(
            wrap_bar()
                .justify_center()
                .child(
                    ctx.act(
                        "chat-try-sample-juniper",
                        pick(tight, "Try Juniper", "Try a sample (Juniper Pottery)"),
                        Btn::Primary,
                        |ctx, w, cx| {
                            if let Ok(snap) = ctx.service.workspace_try_juniper_sample() {
                                ctx.saved_work.update(cx, |e, cx| {
                                    e.bind(&snap.active_thread_id, w, cx);
                                    e.set_draft(
                                        "Update the workshop page from my event notes. Keep my writing style."
                                            .into(),
                                        w,
                                        cx,
                                    );
                                });
                            }
                            ctx.notify(cx);
                        },
                    )
                    .when(!tight, |b| b.small())
                    .when(tight, |b| {
                        b.accessibility_label("Try a sample (Juniper Pottery)")
                    }),
                )
                .child(
                    ctx.act("chat-empty-choose-folder", "Choose a folder", Btn::Ghost, |ctx, _, cx| {
                        ctx.ui.update(cx, |u, cx| {
                            u.folder_picker_open = true;
                            cx.notify();
                        });
                    })
                    .when(!tight, |b| b.small()),
                )
                .when(SHOW_BREAK_UI, |el| {
                    el.child(ctx.act(
                        "chat-toggle-missing-model-preview",
                        pick(missing_now, "Restore local model", "Preview missing model"),
                        Btn::Ghost,
                        move |ctx, _, cx| {
                            let _ = ctx.service.workspace_set_missing_local_model(!missing_now);
                            ctx.notify(cx);
                        },
                    ))
                }),
        )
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
    let work_traces = thread.map(|t| t.work_traces.clone()).unwrap_or_default();
    let expanded_traces = view_ctx.ui.read(cx).expanded_work_traces.clone();
    let ui_for_trace = view_ctx.ui.clone();
    let ui_for_hover = view_ctx.ui.downgrade();
    let link_hover_cb: LinkHoverCallback = Arc::new(move |href, _window, cx| {
        let next = href.cloned();
        let _ = ui_for_hover.update(cx, |u, cx| {
            if u.hovered_link != next {
                u.hovered_link = next;
                cx.notify();
            }
        });
    });
    let thread_id = thread.map(|t| t.id.clone()).unwrap_or_default();
    // Preview messages can reuse live message IDs.
    let live = view_ctx
        .ws
        .active_thread
        .clone()
        .filter(|t| t.id == thread_id);
    let ctx = view_ctx.ctx();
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
            el.child(muted_xs(
                format!(
                    "Virtualized transcript: {} (zero pagination footers)",
                    human_plural(total, "message", "messages")
                ),
                cx,
            ))
        })
        .child(
            MessageScroller::new("chat-message-scroller", scroller_state, move |index, _, cx| {
                let preview = is_huge.then(|| synth_huge_message(index));
                let Some(msg) = preview.as_ref().or_else(|| messages.get(index)) else {
                    return div().into_any_element();
                };
                let is_user = msg.role == "user";
                let mid = msg.id;
                let turn_id = format!("{thread_id}:{mid}");
                let is_synth = matches!(
                    &playback_state,
                    PlaybackState::Synthesizing { turn_id: t } if t == &turn_id
                );
                let is_playing = matches!(
                    &playback_state,
                    PlaybackState::Playing { turn_id: t } if t == &turn_id
                );
                let pack_downloading = matches!(pack_state, VoicePackState::Downloading { .. });
                let msg_for_tts = SharedString::from(&msg.content);
                let synth_reason = synth_unavail_reason.clone();
                let tid_f = thread_id.clone();

                let actions = h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .items_center()
                    .when(!is_user && !is_huge && !msg_for_tts.trim().is_empty(), |hdr| {
                        let runtime_missing = pack_installed && !synthesis_available;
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
                            "Supertonic 3 voice pack is downloading...".to_owned()
                        } else if !pack_installed {
                            "Install Supertonic 3 in Local -> Voice to read replies aloud offline."
                                .to_owned()
                        } else if runtime_missing {
                            synth_reason.unwrap_or_else(|| {
                                "Offline Supertonic 3 synthesis runtime is not bundled in this build yet."
                                    .to_owned()
                            })
                        } else {
                            "Read reply aloud offline with Supertonic 3".to_owned()
                        };
                        let active = is_synth || is_playing;
                        hdr.child(
                            ctx.btn(
                                format!("chat-read-aloud-{mid}"),
                                lbl,
                                if active { Btn::Primary } else { Btn::Ghost },
                                pack_downloading || (runtime_missing && !active),
                                move |ctx, _, cx| {
                                    if active {
                                        let _ = ctx.service.voice_stop_playback();
                                        ctx.notify(cx);
                                    } else if !pack_installed {
                                        ctx.toast(
                                            "Install Supertonic 3 in Local -> Voice to read replies aloud offline.",
                                            cx,
                                        );
                                    } else {
                                        ctx.toast_result(
                                            ctx.service.voice_toggle_speak(&turn_id, &msg_for_tts),
                                            None,
                                            cx,
                                        );
                                    }
                                },
                            )
                            .tooltip(tip),
                        )
                    })
                    .when(!is_huge && !tid_f.is_empty(), |hdr| {
                        hdr.child(ctx.act(
                            format!("chat-fork-msg-{mid}"),
                            "Fork from here",
                            Btn::Ghost,
                            move |ctx, _, cx| {
                                let _ = ctx.service.workspace_fork_thread(&tid_f, Some(mid));
                                ctx.notify(cx);
                            },
                        ))
                    })
                    .into_any_element();

                let trace_el = (!is_user && !is_huge)
                    .then(|| work_traces.get(&mid))
                    .flatten()
                    .filter(|tr| tr.has_visible_work())
                    .map(|tr| {
                        let key = (thread_id.clone(), mid);
                        let expanded = expanded_traces.contains(&key);
                        let ui_c = ui_for_trace.clone();
                        render_work_trace_section(
                            "chat",
                            mid,
                            tr,
                            expanded,
                            move |_, _, cx| {
                                ui_c.update(cx, |u, cx| {
                                    if !u.expanded_work_traces.remove(&key) {
                                        u.expanded_work_traces.insert(key.clone());
                                    }
                                    u.scroller.state.update(cx, |sc, cx| {
                                        sc.remeasure_items(index..index + 1, cx);
                                    });
                                    cx.notify();
                                });
                            },
                            cx,
                        )
                    });

                render_message_card(
                    "chat",
                    msg,
                    is_huge,
                    Some(actions),
                    trace_el.or_else(|| live.as_deref().and_then(|t| sent_files(t, msg, cx))),
                    Some(link_hover_cb.clone()),
                    cx,
                )
            })
            .flex_1()
            .min_h_0(),
        )
}

fn dictation_toggle(view: &ChatViewCtx<'_>) -> impl Fn(&mut Window, &mut App) + use<> {
    let ctx = view.ctx();
    let input = view.chat_input.clone();
    move |window, cx| {
        let ws = ctx.parent.read(cx);
        if ws.session.read(cx).locked || ws.is_any_break_ui_active(cx) || ws.is_quick_bar_open(cx) {
            return;
        }
        let voice = ctx.service.voice_snapshot();
        let message = if let DictationState::Listening { generation, .. } = voice.dictation_state {
            if ctx.ui.read(cx).dictation_generation != Some(generation) {
                return;
            }
            let draft = ctx.service.voice_stop_dictation();
            ctx.saved_work
                .update(cx, |e, cx| e.set_draft(draft.clone(), window, cx));
            ctx.ui.update(cx, |u, _| {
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
            match ctx.service.voice_start_dictation(&prefix) {
                Ok(DictationState::Listening {
                    generation,
                    composed_draft,
                    ..
                }) => {
                    ctx.ui.update(cx, |u, _| {
                        u.dictation_generation = Some(generation);
                        u.last_synced_dictated_draft = composed_draft;
                    });
                    "Listening on this device. Existing draft preserved.".to_owned()
                }
                Ok(_) => return,
                Err(error) => error,
            }
        };
        ctx.toast(message, cx);
    }
}

pub(super) fn attach_local_file(
    ctx: &ChatCtx,
    scope: cloak_desktop_service::SaveAckScope,
    rev: u64,
    window: &mut Window,
    cx: &mut App,
) {
    let Ok(snap) = ctx.service.snapshot() else {
        return;
    };
    if snap.locked || snap.service_generation != scope.service_gen {
        return;
    }
    ctx.prompt_path(
        PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Attach file to local chat".into()),
        },
        window,
        cx,
        move |path, ctx, window, cx| {
            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let max_b = cloak_desktop_service::domains::workspace_agent::MAX_CHAT_ATTACHMENT_BYTES;
            ctx.spawn_guarded(
                window,
                cx,
                move || {
                    cloak_core::storage::read_bounded_regular_file_if_present(
                        &path,
                        max_b,
                        "attachment",
                    )
                },
                move |outcome, valid, ctx, _, cx| {
                    let still_ok = valid
                        && !ctx.parent.read(cx).is_any_break_ui_active(cx)
                        && ctx
                            .service
                            .snapshot()
                            .is_ok_and(|s| !s.locked && s.service_generation == scope.service_gen);
                    if !still_ok {
                        return;
                    }
                    let res = match outcome {
                        Ok(Some(bytes)) => ctx
                            .service
                            .workspace_attach_bytes_to_thread_scoped(&scope, rev, &filename, &bytes)
                            .map(|_| ()),
                        Ok(None) => Err("Selected file is no longer present.".into()),
                        Err(e) => Err(format!("Could not read file: {e}")),
                    };
                    ctx.toast_result(res, None, cx);
                },
            );
        },
    );
}

fn compact_icon_btn(
    spec: (&'static str, &'static str, LucideIcon, SharedString),
    flags: (bool, bool, bool),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let (id, label, icon, tip) = spec;
    let (tight, disabled, primary) = flags;
    let b = Button::new(id)
        .xsmall()
        .disabled(disabled)
        .map(|b| {
            if tight {
                b.icon(icon).tooltip(tip).accessibility_label(label)
            } else {
                b.label(label).tooltip(tip)
            }
        })
        .on_click(on_click);
    if primary { b.primary() } else { b.ghost() }
}

fn render_shield_mcp_popover(
    thread: Option<&ConversationThread>,
    tools: &WorkspaceMcpTools,
    tight: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Popover {
    let ctx = view_ctx.ctx();
    let door = view_ctx.service.door_gateway_snapshot();
    let builtin_count = if thread.is_some_and(|t| t.mode == ChatMode::Agent) {
        view_ctx.ws.worker_contract.allowed_tools.len()
    } else {
        0
    };
    let total_tools = builtin_count.saturating_add(tools.tools.len());
    let policy = &door.active_policy;
    let profile_label = if door.paranoid.enabled {
        "Paranoid Mode"
    } else if view_ctx.sess.offline_session_enforced {
        "Strict Offline"
    } else {
        match view_ctx.sess.security_profile {
            SecurityProfile::LocalOnly => "Local only",
            SecurityProfile::AnonCloud => "Anonymous cloud",
            SecurityProfile::PrivateCloud => "Private cloud",
        }
    };
    let effective_route = thread
        .and_then(|t| t.locked_route.as_ref().map(|l| l.route_id.as_str()))
        .or_else(|| thread.map(|t| t.selected_route_id.as_str()))
        .unwrap_or("local");
    let route_summary = if effective_route == "local" {
        "On this device · zero network egress".to_owned()
    } else {
        format!("Route: {effective_route}")
    };
    let shield_active = policy.block_secrets || policy.mask_entities || door.paranoid.enabled;
    let trigger_icon = if shield_active {
        LucideIcon::ShieldCheck
    } else {
        LucideIcon::Shield
    };
    let trigger_text = if total_tools > 0 {
        format!("Shield · {}", human_plural(total_tools, "tool", "tools"))
    } else if policy.mask_entities {
        "Shield · PII Mask".to_owned()
    } else {
        "Shield".to_owned()
    };
    let trigger = Button::new("chat-composer-shield-mcp-btn")
        .xsmall()
        .ghost()
        .accessibility_label(trigger_text.clone())
        .tooltip("Privacy posture, PII mask status, and active MCP tools")
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(lucide_icon(trigger_icon, 13.).text_color(if shield_active {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                }))
                .when(!tight, |r| r.child(div().text_xs().child(trigger_text))),
        );
    let block_secrets = policy.block_secrets;
    let mask_entities = policy.mask_entities;
    let neural_pii = policy.neural_pii_enabled;
    let ext_servers = tools.server_count;
    let ext_tools = tools.tools.len();
    let approval_unavailable = tools.approval_unavailable;
    let store_unavailable = tools.store_unavailable;
    Popover::new("chat-shield-mcp-popover")
        .trigger(trigger)
        .content(move |_, w, cx| {
            let ctx_mcp = ctx.clone();
            let ctx_sec = ctx.clone();
            let width = (w.viewport_size().width - px(32.)).min(px(300.));
            v_flex()
                .id("chat-shield-mcp-popover-body")
                .w(width)
                .gap_2()
                .child(
                    col()
                        .gap_0p5()
                        .child(section_heading_xs("Privacy Shield & MCP Tools"))
                        .child(muted_xs(format!("{profile_label} · {route_summary}"), cx)),
                )
                .child(
                    inset_box(cx)
                        .p_2()
                        .gap_1()
                        .child(section_heading_xs("Protection"))
                        .child(muted_xs(
                            format!(
                                "Secret blocking: {} · Entity PII mask: {}",
                                pick(block_secrets, "Active", "Off"),
                                pick(mask_entities, "Active", "Off"),
                            ),
                            cx,
                        ))
                        .child(muted_xs(
                            format!(
                                "Neural PII masking: {}",
                                pick(neural_pii, "Active", "Off (opt-in)"),
                            ),
                            cx,
                        )),
                )
                .child(
                    inset_box(cx)
                        .p_2()
                        .gap_1()
                        .child(section_heading_xs("Active Tools & MCP Hub"))
                        .child(muted_xs(
                            if builtin_count > 0 {
                                format!(
                                    "Confined workspace tools: {} active (Agent mode)",
                                    builtin_count
                                )
                            } else {
                                "No workspace tools available".into()
                            },
                            cx,
                        ))
                        .child(muted_xs(
                            if store_unavailable {
                                "Cloak couldn’t read tool settings. Check MCP Hub.".into()
                            } else if ext_servers > 0 {
                                format!(
                                    "{} available from {}",
                                    human_plural(ext_tools, "tool", "tools"),
                                    human_plural(
                                        ext_servers,
                                        "local MCP server",
                                        "local MCP servers"
                                    )
                                )
                            } else {
                                "No MCP tools available in this chat".into()
                            },
                            cx,
                        ))
                        .when(approval_unavailable, |panel| {
                            panel.child(muted_xs(
                                "Tools set to Ask Each Time are unavailable in Ask.",
                                cx,
                            ))
                        }),
                )
                .child(
                    wrap_bar()
                        .gap_1()
                        .child(ctx_mcp.act(
                            "chat-popover-manage-mcp-hub",
                            "Manage MCP Hub",
                            Btn::Primary,
                            |ctx, w, cx| {
                                ctx.navigate(
                                    CloakDestination::Apps {
                                        sub: AppsSubRoute::McpHub,
                                    },
                                    w,
                                    cx,
                                );
                            },
                        ))
                        .child(ctx_sec.act(
                            "chat-popover-security-settings",
                            "Security",
                            Btn::Ghost,
                            |ctx, w, cx| {
                                ctx.navigate(
                                    CloakDestination::Settings {
                                        sub: SettingsSubRoute::General,
                                    },
                                    w,
                                    cx,
                                );
                            },
                        )),
                )
        })
}

fn render_reasoning_effort_popover(
    thread: Option<&ConversationThread>,
    tight: bool,
    disabled: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Popover {
    let effort = thread.map(|t| t.reasoning_effort).unwrap_or_default();
    let tid = thread.map(|t| t.id.clone()).unwrap_or_default();
    let label = if tight {
        effort.label().to_owned()
    } else {
        format!("Effort: {}", effort.label())
    };
    let trigger = Button::new("chat-composer-effort-pill")
        .xsmall()
        .ghost()
        .disabled(disabled || tid.is_empty())
        .accessibility_label(format!("Reasoning effort: {}", effort.label()))
        .tooltip(format!(
            "Reasoning effort: {} ({})",
            effort.label(),
            effort.detail()
        ))
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(div().text_xs().font_medium().child(label))
                .child(
                    lucide_icon(LucideIcon::ChevronsUpDown, 11.)
                        .text_color(cx.theme().muted_foreground),
                ),
        );
    let ctx_pop = ctx.clone();
    Popover::new("chat-effort-popover")
        .trigger(trigger)
        .content(move |_, w, cx| {
            let width = (w.viewport_size().width - px(32.)).min(px(260.));
            v_flex()
                .id("chat-effort-popover-body")
                .w(width)
                .gap_1()
                .child(section_heading_xs("Reasoning Effort"))
                .child(muted_xs(
                    "Saved per conversation. Controls local thinking budget and cloud reasoning effort.",
                    cx,
                ))
                .children(ReasoningEffort::ALL.iter().copied().map(|level| {
                    let selected = level == effort;
                    let tid_c = tid.clone();
                    let ctx_c = ctx_pop.clone();
                    let row = Button::new(format!("chat-effort-opt-{}", level.wire_value()))
                        .xsmall()
                        .w_full()
                        .on_click(move |_, _, cx| {
                            if !tid_c.is_empty() {
                                let _ = ctx_c
                                    .service
                                    .workspace_set_reasoning_effort(&tid_c, level);
                                ctx_c.notify(cx);
                            }
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_start()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .child(level.label()),
                                        )
                                        .child(muted_xs(level.detail(), cx)),
                                )
                                .when(selected, |r| {
                                    r.child(
                                        lucide_icon(LucideIcon::CircleCheck, 13.)
                                            .text_color(cx.theme().primary),
                                    )
                                }),
                        );
                    if selected {
                        row.primary()
                    } else {
                        row.ghost()
                    }
                }))
        })
}

fn render_composer_footer_bar(
    thread: Option<&ConversationThread>,
    mcp_schema_tokens: u64,
    tight: bool,
    in_break: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
    let effective_route = thread
        .and_then(|t| t.locked_route.as_ref().map(|l| l.route_id.as_str()))
        .or_else(|| thread.map(|t| t.selected_route_id.as_str()))
        .unwrap_or("local")
        .to_owned();
    let model_name = thread
        .filter(|t| !t.selected_model.trim().is_empty())
        .map(|t| end_truncate(&t.selected_model, if tight { 14 } else { 24 }))
        .unwrap_or_else(|| "Select model".to_owned());
    let model_pill = Button::new("chat-composer-model-pill")
        .xsmall()
        .ghost()
        .accessibility_label(format!("Model: {model_name}"))
        .tooltip("Choose local or cloud model")
        .on_click({
            let ctx_p = ctx.clone();
            move |_, _, cx| {
                let opening = !ctx_p.ui.read(cx).picker_open;
                if opening {
                    ctx_p.service.workspace_refresh_local_models_async();
                }
                ctx_p.ui.update(cx, |u, cx| {
                    u.picker_open = opening;
                    u.compact_controls_open = false;
                    cx.notify();
                });
            }
        })
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(chat_route_brand_mark(&effective_route, 12.0, cx))
                .child(div().text_xs().font_medium().child(model_name)),
        );
    let effort_popover =
        render_reasoning_effort_popover(thread, tight, view_ctx.sess.locked || in_break, &ctx, cx);

    let live_draft = view_ctx.chat_input.read(cx).value().to_string();
    let usage = thread
        .map(|t| {
            compute_context_usage_estimate(
                t,
                &view_ctx.ws.local_models,
                &live_draft,
                mcp_schema_tokens,
            )
        })
        .unwrap_or_default();
    let pct = usage.percent_used();
    let meter_color = if pct >= 95 {
        cx.theme().danger
    } else if pct >= 80 {
        cx.theme().warning
    } else {
        cx.theme().muted_foreground
    };
    let fill_px = (f32::from(pct) / 100.0 * 28.0).clamp(0.0, 28.0);
    let context_meter = Button::new("chat-composer-context-meter")
        .xsmall()
        .ghost()
        .accessibility_label(usage.tooltip_text())
        .tooltip(usage.tooltip_text())
        .on_click({
            let ctx_d = ctx.clone();
            move |_, _, cx| {
                ctx_d.ui.update(cx, |u, cx| {
                    u.details_open = true;
                    cx.notify();
                });
            }
        })
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .w(px(28.))
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(cx.theme().border)
                        .overflow_hidden()
                        .child(div().w(px(fill_px)).h_full().bg(if pct >= 80 {
                            meter_color
                        } else {
                            cx.theme().primary
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(meter_color)
                        .child(usage.pill_label()),
                ),
        );

    wrap_bar()
        .id("chat-composer-footer-bar")
        .justify_between()
        .items_center()
        .pt_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .flex_wrap()
                .child(model_pill)
                .child(muted_xs("·", cx))
                .child(effort_popover),
        )
        .child(context_meter)
}

fn render_unified_composer(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    tight: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
    let mode = thread.map(|t| t.mode).unwrap_or(ChatMode::Ask);
    let file_target = thread.and_then(|t| view_ctx.saved_work.read(cx).attachment_target(t, cx));
    let in_break = view_ctx.parent.read(cx).is_any_break_ui_active(cx);
    let files_disabled =
        view_ctx.parent.read(cx).session.read(cx).locked || in_break || file_target.is_none();
    let dict_cap = &view_ctx.voice.dictation_capability;
    let owned_dict_gen = view_ctx.ui.read(cx).dictation_generation;
    let is_chat_dictating = matches!(
        view_ctx.voice.dictation_state,
        DictationState::Listening { generation, .. } if owned_dict_gen == Some(generation)
    );
    let is_any_dictating = matches!(
        view_ctx.voice.dictation_state,
        DictationState::Listening { .. }
    );
    let dict_avail = view_ctx.voice.live_mic_available;
    let dictate = dictation_toggle(view_ctx);
    let dict_lbl = if is_chat_dictating {
        "Stop Dictation"
    } else if dict_avail {
        "Dictate"
    } else if dict_cap.os == "linux" {
        "Dictate (Unavailable on Linux)"
    } else {
        "Dictate (Unavailable)"
    };
    let dict_tip: SharedString = if is_chat_dictating {
        "Stop on-device dictation and keep your draft".into()
    } else if dict_avail {
        "Dictate on this device (appends to your current draft)".into()
    } else {
        dict_cap
            .unavailable_reason
            .clone()
            .unwrap_or_else(|| {
                "On-device dictation runtime is not bundled in this build yet.".to_owned()
            })
            .into()
    };

    let mode_btn = |id: &'static str, label: &'static str, target: ChatMode| {
        ctx.act(
            id,
            label,
            if mode == target {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            move |ctx, _, cx| {
                let _ = ctx.service.workspace_set_mode(target);
                ctx.notify(cx);
            },
        )
    };
    let ctx_folder = ctx.clone();
    let folder_btn = compact_icon_btn(
        (
            "chat-composer-folder-btn",
            "Folder",
            LucideIcon::Folder,
            "Choose a folder".into(),
        ),
        (tight, false, false),
        move |_, _, cx| {
            ctx_folder.ui.update(cx, |u, cx| {
                u.folder_picker_open = !u.folder_picker_open;
                cx.notify();
            });
        },
    );
    let ctx_attach = ctx.clone();
    let attach_btn = compact_icon_btn(
        (
            "chat-composer-attach-btn",
            "+ Attach",
            LucideIcon::Paperclip,
            "Attach a file to this chat".into(),
        ),
        (tight, files_disabled, false),
        move |_, w, cx| {
            if let Some((scope, rev)) = file_target.clone() {
                attach_local_file(&ctx_attach, scope, rev, w, cx);
            }
        },
    );
    let mcp = thread
        .map(|t| view_ctx.service.workspace_ask_mcp_tools(&t.id))
        .unwrap_or_default();
    let shield_mcp_popover = render_shield_mcp_popover(thread, &mcp, tight, view_ctx, cx);
    let dictate_btn = compact_icon_btn(
        (
            "chat-composer-dictate-btn",
            dict_lbl,
            if is_chat_dictating {
                LucideIcon::Square
            } else {
                LucideIcon::Mic
            },
            dict_tip,
        ),
        (
            tight,
            (!dict_avail || is_any_dictating) && !is_chat_dictating,
            is_chat_dictating,
        ),
        move |_, w, cx| dictate(w, cx),
    );

    card_box("chat-unified-composer", cx)
        .flex_shrink_0()
        .max_h(relative(0.82))
        .overflow_y_scroll()
        .map(|el| {
            if tight {
                el.p(px(6.)).gap(px(4.))
            } else {
                el.p_2p5().gap_2()
            }
        })
        .child(
            wrap_bar().justify_between().child(
                h_flex()
                    .map(|r| if tight { r.gap(px(2.)) } else { r.gap_1() })
                    .items_center()
                    .flex_wrap()
                    .child(attach_btn)
                    .child(mode_btn("chat-mode-ask", "Ask", ChatMode::Ask))
                    .child(mode_btn("chat-mode-agent", "Agent", ChatMode::Agent))
                    .child(folder_btn)
                    .child(shield_mcp_popover)
                    .child(dictate_btn)
                    .when_some(grant.filter(|g| !g.revoked), |row, g| {
                        let gid = g.id.clone();
                        row.child(ctx.act(
                            "chat-composer-revoke-grant",
                            format!("{} ×", end_truncate(&g.name, 18)),
                            Btn::Ghost,
                            move |ctx, _, cx| {
                                let _ = ctx.service.workspace_revoke_grant(&gid);
                                ctx.notify(cx);
                            },
                        ))
                    }),
            ),
        )
        .when(is_any_dictating, |el| {
            let bar_msg = pick(
                is_chat_dictating,
                "Listening on this device — appending to your current draft.",
                "On-device dictation active in Local -> Voice (Chat draft untouched).",
            );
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
                            .child(ctx.act(
                                "chat-dictation-stop-btn",
                                "Stop",
                                Btn::Primary,
                                move |ctx, w, cx| {
                                    let final_draft = ctx.service.voice_stop_dictation();
                                    if is_chat_dictating {
                                        ctx.saved_work.update(cx, |e, cx| {
                                            e.set_draft(final_draft.clone(), w, cx);
                                        });
                                    }
                                    ctx.ui.update(cx, |u, _| {
                                        u.dictation_generation = None;
                                        if is_chat_dictating {
                                            u.last_synced_dictated_draft = final_draft;
                                        }
                                    });
                                    ctx.toast("Dictation stopped; draft preserved.", cx);
                                },
                            ))
                            .when(is_chat_dictating, |row| {
                                row.child(ctx.act(
                                    "chat-dictation-cancel-btn",
                                    "Cancel",
                                    Btn::Ghost,
                                    |ctx, w, cx| {
                                        let restored = ctx.service.voice_cancel_dictation();
                                        ctx.saved_work
                                            .update(cx, |e, cx| e.set_draft(restored, w, cx));
                                        ctx.ui.update(cx, |u, _| {
                                            u.dictation_generation = None;
                                            u.last_synced_dictated_draft.clear();
                                        });
                                        ctx.toast(
                                            "Dictation cancelled; original draft restored.",
                                            cx,
                                        );
                                    },
                                ))
                            }),
                    ),
            )
        })
        .when_some(
            thread.and_then(|t| {
                render_boundless_composer_bar(t, mode, tight, in_break, view_ctx, cx)
            }),
            |el, bar| el.child(bar),
        )
        .child(if in_break {
            muted_xs("Composer disabled in preview mode.", cx)
                .w_full()
                .px_2()
                .py_1p5()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .into_any_element()
        } else {
            view_ctx.saved_work.clone().into_any_element()
        })
        .child(render_composer_footer_bar(
            thread,
            mcp.schema_tokens,
            tight,
            in_break,
            view_ctx,
            cx,
        ))
}

fn render_boundless_composer_bar(
    thread: &ConversationThread,
    mode: ChatMode,
    tight: bool,
    in_break: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    let route_id = thread
        .locked_route
        .as_ref()
        .map(|l| l.route_id.as_str())
        .unwrap_or(thread.selected_route_id.as_str());
    let rail = BoundlessRailKind::from_route_id(route_id)?;
    let ctx = view_ctx.ctx();
    let sess = view_ctx.sess;
    let locked = sess.locked || in_break || sess.offline_session_enforced;
    let bsnap = view_ctx.service.boundless_snapshot();
    let tokens = ThemeTokens::of(cx);
    let mode_lbl = Format::pick(mode == ChatMode::Agent, "Nanocode", "Chat");

    if rail == BoundlessRailKind::ApiKey {
        let ready = bsnap.api_key_ready;
        let msg = if ready {
            format!(
                "Boundless API key ready for {mode_lbl} (per-call cap {}).",
                format_micro_usd(bsnap.per_call_cap_micro_usd)
            )
        } else {
            "Add your Boundless API key in Cloud → Boundless (20% plan discount available).".into()
        };
        return Some(
            PostureBanner::new(
                if ready {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::InfoBlue
                },
                msg,
            )
            .action(ctx.nav_btn(
                "chat-boundless-open-cloud-key",
                "Cloud → Boundless",
                CloakDestination::Cloud {
                    sub: CloudSubRoute::Boundless,
                },
            ))
            .render(cx)
            .id("chat-boundless-composer-bar")
            .into_any_element(),
        );
    }

    let matching_session = bsnap
        .active_session
        .as_ref()
        .filter(|s| s.rail == rail)
        .cloned();
    if let Some(active) = matching_session {
        let mins = (active.remaining_secs / 60).max(1);
        let budget = match (active.remaining_micro_usd, active.budget_micro_usd) {
            (Some(rem), Some(tot)) => {
                format!("{} / {} left", format_micro_usd(rem), format_micro_usd(tot))
            }
            _ => "Spend Guard cap".into(),
        };
        let label = format!(
            "{} 1h session · {} · ~{mins}m · {}",
            rail.short_label(),
            budget,
            active.scope.label()
        );
        return Some(
            PostureBanner::new(NoticeTone::LiveGreen, label)
                .action(ctx.act(
                    "chat-boundless-stop-session",
                    "Stop",
                    Btn::Danger,
                    |ctx, _, cx| {
                        ctx.service
                            .revoke_boundless_session("Stopped from Chat composer");
                        ctx.toast("Stopped active 1-hour Boundless session.", cx);
                    },
                ))
                .render(cx)
                .id("chat-boundless-composer-bar")
                .into_any_element(),
        );
    }

    let cap_inp = view_ctx.ui.read(cx).boundless_cap_input.clone();
    let raw_custom = cap_inp.read(cx).value().to_string();
    let custom_valid = (!raw_custom.trim().is_empty()).then(|| {
        parse_usd_micros_checked(&raw_custom).and_then(|m| {
            validate_boundless_session_budget(rail, m, 0, bsnap.max_session_budget_micro_usd)
        })
    });
    let scope = if mode == ChatMode::Agent {
        BoundlessSessionScopeKind::NanocodeAgent {
            thread_id: Some(thread.id.clone()),
            project_grant_id: thread.project_grant_id.clone(),
        }
    } else {
        BoundlessSessionScopeKind::AllBoundless
    };
    let presets = rail.presets_micro_usd();
    let wallet_ok = match rail {
        BoundlessRailKind::Tempo => bsnap.tempo_wallet_ready,
        BoundlessRailKind::BaseX402 => bsnap.base_wallet_ready,
        BoundlessRailKind::ApiKey => true,
    };

    let mut controls = UiSurface::row_wrap().gap_1().items_center();
    for &cap in presets {
        let over = bsnap
            .max_session_budget_micro_usd
            .is_some_and(|max| cap > max);
        let scope_c = scope.clone();
        let ctx_p = ctx.clone();
        controls = controls.child(
            Button::new(format!("chat-boundless-preset-{cap}"))
                .xsmall()
                .ghost()
                .disabled(locked || !wallet_ok || over)
                .label(format_micro_usd(cap))
                .on_click(move |_, _, cx| {
                    match ctx_p.service.grant_boundless_session(
                        rail,
                        scope_c.clone(),
                        String::new(),
                        Some(cap),
                        None,
                    ) {
                        Ok(s) => ctx_p.toast(
                            format!(
                                "Authorized 1h {} session ({}).",
                                s.rail.short_label(),
                                s.budget_micro_usd
                                    .map(format_micro_usd)
                                    .unwrap_or_else(|| "Spend Guard".into())
                            ),
                            cx,
                        ),
                        Err(e) => ctx_p.toast(e.to_string(), cx),
                    }
                }),
        );
    }

    let scope_custom = scope;
    let ctx_custom = ctx.clone();
    let inp_submit = cap_inp.clone();
    let can_submit_custom = !locked && wallet_ok && matches!(custom_valid, Some(Ok(_)));
    controls = controls
        .child(
            div().w(px(if tight { 128. } else { 156. })).child(
                Input::new(&cap_inp)
                    .id("chat-boundless-custom-cap")
                    .xsmall()
                    .w_full(),
            ),
        )
        .child(
            Button::new("chat-boundless-authorize-custom")
                .xsmall()
                .primary()
                .disabled(!can_submit_custom)
                .label("Authorize 1h")
                .on_click(move |_, w, cx| {
                    let raw = inp_submit.read(cx).value().to_string();
                    match ctx_custom.service.grant_boundless_session(
                        rail,
                        scope_custom.clone(),
                        String::new(),
                        None,
                        Some(&raw),
                    ) {
                        Ok(s) => {
                            inp_submit.update(cx, |i, cx| i.set_value(String::new(), w, cx));
                            ctx_custom.toast(
                                format!(
                                    "Authorized custom 1h {} session ({}).",
                                    s.rail.short_label(),
                                    s.budget_micro_usd
                                        .map(format_micro_usd)
                                        .unwrap_or_else(|| "Spend Guard".into())
                                ),
                                cx,
                            );
                        }
                        Err(e) => ctx_custom.toast(e.to_string(), cx),
                    }
                }),
        );

    let hint = if !wallet_ok {
        format!(
            "Create/fund your Boundless {} wallet in Cloud → Boundless first.",
            rail.short_label()
        )
    } else if let Some(Err(err)) = &custom_valid {
        err.clone()
    } else {
        format!(
            "Authorize a 1-hour {} cap for {mode_lbl} (per-call cap {}).",
            rail.short_label(),
            format_micro_usd(bsnap.per_call_cap_micro_usd)
        )
    };

    Some(
        v_flex()
            .id("chat-boundless-composer-bar")
            .w_full()
            .min_w_0()
            .px_2p5()
            .py_1p5()
            .gap_1()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(tokens.canvas)
            .border_1()
            .border_color(tokens.border_subtle)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(UiSurface::quiet(hint, cx))
                    .child(ctx.nav_btn(
                        "chat-boundless-manage-link",
                        "Manage",
                        CloakDestination::Cloud {
                            sub: CloudSubRoute::Boundless,
                        },
                    )),
            )
            .child(controls)
            .into_any_element(),
    )
}

fn render_uncertain_recovery_banner(
    thread_id: &str,
    statuses: &[FileRecoveryStatus],
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let tid = thread_id.to_owned();
    card_box("chat-review-uncertain-banner", cx)
        .p_2p5()
        .gap_1p5()
        .border_color(cx.theme().danger)
        .child(banner(
            NoticeTone::ErrorRed,
            "Uncertain disk state — verify files before writing",
            "An interrupted save or partial rollback could not verify every file. Nothing else \
             will be written automatically until you inspect disk contents.",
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
                    wrap_bar()
                        .id(format!("chat-uncertain-file-{idx}"))
                        .px_2()
                        .py_1()
                        .justify_between()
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
            wrap_bar()
                .child(ctx.act(
                    "chat-review-reconcile-uncertain",
                    "Re-check files on disk",
                    Btn::Primary,
                    move |ctx, _, cx| {
                        if !tid.is_empty() && !ctx.parent.read(cx).is_any_break_ui_active(cx) {
                            let op_ids = ctx
                                .service
                                .chat_get_thread(&tid)
                                .map(|v| v.unresolved_op_ids)
                                .unwrap_or_default();
                            if let Err(err) = ctx
                                .service
                                .workspace_reconcile_uncertain_review_for_thread(&tid, &op_ids)
                            {
                                ctx.toast(format!("Disk re-check failed: {err}"), cx);
                                return;
                            }
                        }
                        ctx.notify(cx);
                    },
                ))
                .child(ctx.act(
                    "chat-review-dismiss-uncertain",
                    "Acknowledge & dismiss",
                    Btn::Ghost,
                    |ctx, _, cx| {
                        let _ = ctx.service.workspace_dismiss_uncertain_review();
                        ctx.notify(cx);
                    },
                )),
        )
}

fn guest_plan_pane(title: &'static str, cmd: String, cx: &App) -> Div {
    inset_box(cx)
        .flex_1()
        .min_w(px(180.))
        .p_1p5()
        .gap_0()
        .child(section_heading_xs(title))
        .child(muted_xs(cmd, cx))
}

fn guest_output_card(
    id: &'static str,
    output_id: &'static str,
    title: String,
    subtitle: Option<String>,
    body: String,
    muted_body: bool,
    cx: &App,
) -> Stateful<Div> {
    let body_color = if muted_body {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    };
    inset_box(cx)
        .id(id)
        .flex_1()
        .min_w(px(200.))
        .child(section_heading_xs(title))
        .when_some(subtitle, |el, sub| el.child(muted_xs(sub, cx)))
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(body_color)
                .child(SelectableText::new(output_id, body)),
        )
}

fn format_guest_output(output: &str, truncated: bool) -> String {
    if output.trim().is_empty() {
        "(no output)".to_owned()
    } else if truncated {
        format!("{output}\n[Output shortened]")
    } else {
        output.to_owned()
    }
}

fn render_guest_check_comparison_card(
    thread: &ConversationThread,
    patch: &StagedPatch,
    grant: Option<&ProjectGrant>,
    find_input: &Entity<InputState>,
    ctx: &ChatCtx,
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
            format!(
                "Selected files only ({} copied into /work). Unselected project files and external dependencies are excluded.",
                human_plural(selected_count, "file", "files")
            )
        });

    card_box("chat-guest-check-comparison-card", cx)
        .flex_shrink_0()
        .p_2p5()
        .gap_1p5()
        .overflow_hidden()
        .child(
            wrap_bar()
                .justify_between()
                .child(
                    section_heading_xs("Isolated Linux Check · Original vs Proposed").max_w_full(),
                )
                .child(ctx.act(
                    "chat-guest-toggle-compare",
                    pick(compare_on, "Comparing both", "Proposed only"),
                    if compare_on { Btn::Primary } else { Btn::Ghost },
                    move |ctx, _, cx| {
                        let _ = ctx
                            .service
                            .workspace_set_guest_check_options(active_recipe, !compare_on);
                        ctx.notify(cx);
                    },
                )),
        )
        .child(
            wrap_bar()
                .gap_1()
                .children(CheckRecipe::ALL.iter().copied().map(|recipe| {
                    let incompatible = (recipe.uses_node() && !has_js)
                        || (recipe == CheckRecipe::Notebook && !has_notebook);
                    let b = ctx.btn(
                        format!("chat-guest-recipe-{recipe:?}"),
                        recipe.label(),
                        if active_recipe == recipe {
                            Btn::Primary
                        } else {
                            Btn::Ghost
                        },
                        incompatible,
                        move |ctx, _, cx| {
                            let _ = ctx
                                .service
                                .workspace_set_guest_check_options(recipe, compare_on);
                            ctx.notify(cx);
                        },
                    );
                    b.when(incompatible, |b| {
                        b.tooltip(pick(
                            recipe.uses_node(),
                            "Requires a selected JavaScript file (.js, .mjs, .cjs).",
                            "Requires a selected notebook.py file.",
                        ))
                    })
                })),
        )
        .when(active_recipe == CheckRecipe::Find, |card| {
            let inp = find_input.clone();
            let apply_btn = ctx.act(
                "chat-guest-find-term-apply",
                "Set term",
                Btn::Ghost,
                move |ctx, _, cx| {
                    let term = inp.read(cx).value().to_string();
                    let _ = ctx.service.workspace_set_guest_check_search_term(&term);
                    ctx.notify(cx);
                },
            );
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
            muted_xs(format!("Scope: {scope_note}"), cx)
                .id("chat-guest-scope-disclosure")
                .w_full()
                .min_w_0(),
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
                            wrap_bar()
                                .id("chat-guest-plan-comparison")
                                .items_start()
                                .when_some(plan.original_command.as_ref(), |row, cmd| {
                                    row.child(guest_plan_pane("Original", cmd.clone(), cx))
                                })
                                .child(guest_plan_pane(
                                    "Proposed",
                                    plan.proposed_command.clone(),
                                    cx,
                                )),
                        )
                    },
                )
                .when_some(thread.check_report.as_ref(), |body, report| {
                    let show_scope = report_stale || report.scope.summary != scope_note;
                    body.child(render_guest_check_report_excerpts(
                        report,
                        report_stale,
                        show_scope,
                        cx,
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
    col()
        .id("chat-guest-check-report-box")
        .gap_1p5()
        .when(report.sources_changed, |el| {
            el.child(banner(
                NoticeTone::SecurityOrange,
                "Project files changed after this check snapshot was prepared",
                "Disk files drifted after this snapshot was prepared. Click Review again before applying.",
                cx,
            ))
        })
        .when(stale && !report.sources_changed, |el| {
            el.child(banner(
                NoticeTone::SecurityOrange,
                "Previous check · Selection, options, files or access changed",
                "Kept for reference only. Run checks again to evaluate the current selection and folder access.",
                cx,
            ))
        })
        .child(section_heading_xs(heading).text_color(if stale {
            cx.theme().muted_foreground
        } else {
            cx.theme().foreground
        }))
        .when(show_scope, |el| {
            el.child(muted_xs(format!("Checked scope: {}", report.scope.summary), cx))
        })
        .child(
            wrap_bar()
                .items_start()
                .when_some(report.original.as_ref(), |row, (orig_argv, orig_receipt)| {
                    row.child(guest_output_card(
                        "chat-guest-original-card",
                        "chat-guest-original-output",
                        format!(
                            "Original · {} · Exit {} · {} ms",
                            orig_receipt.label(report.recipe),
                            orig_receipt.exit_code,
                            orig_receipt.elapsed_ms
                        ),
                        Some(format_command_line(orig_argv)),
                        format_guest_output(&orig_receipt.output, orig_receipt.truncated),
                        false,
                        cx,
                    ))
                })
                .child(match &report.outcome {
                    CheckOutcome::Complete(prop) => guest_output_card(
                        "chat-guest-proposed-card",
                        "chat-guest-proposed-output",
                        format!(
                            "Proposed · {} · Exit {} · {} ms",
                            prop.label(report.recipe),
                            prop.exit_code,
                            prop.elapsed_ms
                        ),
                        Some(format!(
                            "{} · snap {} · img {}",
                            format_command_line(&report.proposed_argv),
                            middle_truncate(&prop.snapshot_sha256, 12),
                            middle_truncate(&prop.image_sha256, 12)
                        )),
                        format_guest_output(&prop.output, prop.truncated),
                        false,
                        cx,
                    ),
                    CheckOutcome::Stopped => guest_output_card(
                        "chat-guest-stopped-card",
                        "chat-guest-stopped-output",
                        "Proposed · Stopped".into(),
                        None,
                        "Stopped before the isolated Linux check finished.".into(),
                        true,
                        cx,
                    ),
                    CheckOutcome::Unavailable(reason) => guest_output_card(
                        "chat-guest-unavailable-card",
                        "chat-guest-unavailable-output",
                        "Proposed · Unavailable".into(),
                        None,
                        reason.clone(),
                        true,
                        cx,
                    ),
                }),
        )
        .child(
            muted_xs(
                format!(
                    "Review binding {} · {}",
                    middle_truncate(&report.binding, 16),
                    human_plural(
                        report.fingerprints.len(),
                        "SHA-256 file fingerprint",
                        "SHA-256 file fingerprints",
                    ),
                ),
                cx,
            )
            .id("chat-guest-check-binding-meta")
            .w_full()
            .min_w_0(),
        )
}
