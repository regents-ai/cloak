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
    render_missing_model_card, render_picker_brand_strip, render_route_lock_banner,
    render_two_part_route_picker,
};
use self::popout::PopOutCommand;
use self::project_rail::{
    MAX_RAIL_DEPTH, MAX_RAIL_ENTRIES, render_project_rail, scan_project_files_bounded,
    should_auto_show_project_rail,
};
use self::review::{
    render_guest_check_comparison_card, render_review_card, render_uncertain_recovery_banner,
};
use self::saved_work::SavedWork;
use self::sidebar::render_thread_sidebar;
use self::state::{
    ChatUiState, CompactPane, MessageLinks, banner, chat_activity_label, h_between, info_box,
    inset_box, load_pane_prefs, marked_btn, render_message_card, render_message_scroller,
    render_running_activity_bar, render_work_trace_section, sent_files, set_pane_open, sr_live,
};
pub(crate) use self::state::{is_chat_narrow_320, toggle_chat_narrow_320};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::format_micro_usd;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::external_mcp::WorkspaceMcpTools;
use cloak_desktop_service::domains::voice::{
    DictationState, PlaybackState, VoiceDomainSnapshot, VoicePackState,
};
use cloak_desktop_service::domains::workspace_agent::catalog::route_by_id;
use cloak_desktop_service::domains::workspace_agent::project_commit::ReviewState;
use cloak_desktop_service::domains::workspace_agent::{
    ReasoningEffort, compute_context_usage_estimate, normalize_search_text,
};
use cloak_desktop_service::{
    AgentRunState, BoundlessRailKind, BoundlessSessionScopeKind, ChatMode, ConversationThread,
    DesktopService, MessageCompletionStatus, ProjectGrant, SaveAckScope, WorkspaceAgentSnapshot,
    WorkspaceMessage, parse_usd_micros_checked, validate_boundless_session_budget,
};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination as Dest, CloudSubRoute, LocalSubRoute, RegentsSubRoute,
    SettingsSubRoute, WorkSubRoute,
};
use cloak_ui_kit::{
    AgentDetailsSpec, BrandLogo, BrandMark, BreakUiHarness, BreakUiMode, Btn, ElementTier,
    EmptyState, Format, InputCap, LucideIcon, MeterCard, NoticeTone, PrivacyBadgeTone,
    SHOW_BREAK_UI, StatusPill, StreamWorkbench, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, TextareaState},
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

const POSTURE_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "chat.posture_pill",
    tier: ElementTier::Notice,
    boundary: "Effective thread privacy posture and active project grant scope",
    mcp_tools: &["cloak_get_profile", "cloak_get_projects"],
};
const PICKER_SPEC: AgentDetailsSpec = AgentDetailsSpec {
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

#[derive(Clone)]
pub(crate) struct ChatCtx {
    pub service: DesktopService,
    pub parent: Entity<WorkspaceWindow>,
    pub ui: Entity<ChatUiState>,
    pub saved_work: Entity<SavedWork>,
}

impl ChatCtx {
    pub fn notify(&self, cx: &mut App) {
        self.parent.update(cx, |_, cx| cx.notify());
    }
    pub fn is_live_unlocked_normal(&self, cx: &App) -> bool {
        let p = self.parent.read(cx);
        !p.session.read(cx).locked && !p.is_any_break_ui_active(cx)
    }
    pub fn navigate(&self, d: Dest, w: &mut Window, cx: &mut App) {
        self.parent
            .update(cx, |ws, cx| _ = ws.navigate_destination(d, w, cx));
    }
    pub fn deep_link(&self, link: &str, w: &mut Window, cx: &mut App) {
        self.parent
            .update(cx, |ws, cx| _ = ws.apply_deep_link(link, w, cx));
    }
    pub fn switch_thread(&self, next_id: String, w: &mut Window, cx: &mut App) {
        let prev_id = self.ui.read(cx).active_draft_thread_id.clone();
        self.ui.update(cx, |u, cx| {
            u.on_thread_changed(next_id.clone(), &self.service, w, cx);
            cx.notify();
        });
        self.parent.update(cx, |ws, cx| {
            if !next_id.is_empty() && prev_id != next_id {
                ws.record_sub_navigation(
                    Dest::Chat {
                        item_id: (!prev_id.is_empty()).then_some(prev_id),
                    },
                    Dest::Chat {
                        item_id: Some(next_id.clone()),
                    },
                    cx,
                );
            }
            ws.bind_chat_thread(&next_id, w, cx);
        });
        self.notify(cx);
    }
}

pub(crate) struct ChatViewCtx<'a> {
    route: &'a str,
    model: String,
    pub ws: &'a WorkspaceAgentSnapshot,
    pub voice: &'a VoiceDomainSnapshot,
    pub sess: &'a AppSession,
    pub ui: &'a Entity<ChatUiState>,
    pub chat_input: &'a Entity<TextareaState>,
    pub saved_work: &'a Entity<SavedWork>,
    pub service: &'a DesktopService,
    pub parent: &'a Entity<WorkspaceWindow>,
}
impl ChatViewCtx<'_> {
    pub fn ctx(&self) -> ChatCtx {
        ChatCtx {
            service: self.service.clone(),
            parent: self.parent.clone(),
            ui: self.ui.clone(),
            saved_work: self.saved_work.clone(),
        }
    }
}

impl ChatSphereSurface {
    fn spawn_sync<T: Send + 'static>(
        &self,
        ui: &Entity<ChatUiState>,
        check_gen: bool,
        w: &Window,
        cx: &mut App,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut ChatUiState, T) -> bool + 'static,
    ) {
        let (w_ui, w_sess, wh) = (ui.downgrade(), self.session.downgrade(), w.window_handle());
        let cap_gen = self.session.read(cx).service_generation;
        cx.spawn(async move |cx| {
            let res = cx.background_executor().spawn(async move { work() }).await;
            let ok = w_sess
                .read_with(cx, |s, _| {
                    !s.locked && (!check_gen || s.service_generation == cap_gen)
                })
                .unwrap_or(false);
            let upd = ok
                && w_ui
                    .update(cx, |u, cx| {
                        let c = apply(u, res);
                        if c {
                            cx.notify();
                        }
                        c
                    })
                    .unwrap_or(false);
            if upd {
                let _ = wh.update(cx, |_, w, _| w.refresh());
            }
        })
        .detach();
    }

    fn sync_search(
        &self,
        ui: &Entity<ChatUiState>,
        ws: &cloak_desktop_service::WorkspaceAgentSnapshot,
        w: &Window,
        cx: &mut App,
    ) {
        let raw = ui.read(cx).search_input.read(cx).value().to_string();
        let draft = self.chat_input.read(cx).value().to_string();
        let popped = !ws.active_thread_id.is_empty()
            && popout::is_thread_popped_out(&ws.active_thread_id, cx);
        let s = &ui.read(cx).search;
        let stale = s.query != raw
            || s.revision != ws.search_revision
            || (!raw.trim().is_empty()
                && (s.live_draft != draft
                    || s.active_thread_id != ws.active_thread_id
                    || s.active_popped_out != popped));
        if !stale {
            return;
        }
        let empty = normalize_search_text(&raw).is_empty();
        let seq = ui.update(cx, |u, _| {
            let s = &mut u.search;
            s.query = raw.clone();
            s.revision = ws.search_revision;
            s.live_draft = draft.clone();
            s.active_thread_id = ws.active_thread_id.clone();
            s.active_popped_out = popped;
            s.seq = s.seq.saturating_add(1);
            if empty {
                s.matched_ids = None;
            }
            s.seq
        });
        if empty {
            return;
        }
        let (svc, tid) = (self.service.clone(), ws.active_thread_id.clone());
        self.spawn_sync(
            ui,
            false,
            w,
            cx,
            move || {
                let ov = (!tid.is_empty() && !popped).then_some((tid.as_str(), draft.as_str()));
                svc.workspace_search_thread_ids_with_draft(&raw, ov)
            },
            move |u, ids| {
                let ok = u.search.seq == seq;
                if ok {
                    u.search.matched_ids = Some(ids);
                }
                ok
            },
        );
    }

    fn sync_voice(
        &self,
        ui: &Entity<ChatUiState>,
        voice: &cloak_desktop_service::domains::voice::VoiceDomainSnapshot,
        w: &mut Window,
        cx: &mut App,
    ) {
        if let Some(gen_id) = ui.read(cx).dictation_generation {
            let cur = self.chat_input.read(cx).value().to_string();
            let last = ui.read(cx).s.last_synced_dictated_draft.clone();
            let apply_draft = |next: String, w: &mut Window, cx: &mut App| {
                self.saved_work
                    .update(cx, |e, cx| e.set_draft(next.clone(), w, cx));
                ui.update(cx, |u, _| u.s.last_synced_dictated_draft = next);
            };
            match &voice.dictation_state {
                DictationState::Listening {
                    composed_draft,
                    generation,
                    ..
                } if *generation == gen_id => {
                    if cur != last {
                        self.service.voice_sync_live_draft(gen_id, &cur);
                        ui.update(cx, |u, _| u.s.last_synced_dictated_draft = cur);
                    } else if composed_draft != &last {
                        apply_draft(composed_draft.clone(), w, cx);
                    }
                }
                DictationState::Error { reason } => {
                    let msg = reason.clone();
                    ui.update(cx, |u, _| {
                        u.dictation_generation = None;
                        u.s.status_toast = Some(msg);
                    });
                }
                DictationState::Idle => {
                    if let Some((dg, fd)) = &voice.dictation_last_completed
                        && *dg == gen_id
                        && cur == last
                        && fd != &last
                    {
                        apply_draft(fd.clone(), w, cx);
                    }
                    ui.update(cx, |u, _| u.dictation_generation = None);
                }
                DictationState::Listening { .. } => {
                    ui.update(cx, |u, _| u.dictation_generation = None)
                }
            }
        }
        match &voice.playback_state {
            PlaybackState::Error { reason }
                if ui.read(cx).s.last_playback_error.as_deref() != Some(reason.as_str()) =>
            {
                let msg = reason.clone();
                ui.update(cx, |u, _| {
                    u.s.last_playback_error = Some(msg.clone());
                    u.s.status_toast = Some(msg);
                });
            }
            PlaybackState::Error { .. } => {}
            _ if ui.read(cx).s.last_playback_error.is_some() => {
                ui.update(cx, |u, _| u.s.last_playback_error = None)
            }
            _ => {}
        }
    }

    fn sync_rail(
        &self,
        ui: &Entity<ChatUiState>,
        grant: Option<&ProjectGrant>,
        w: &Window,
        cx: &mut App,
    ) {
        let active = grant.filter(|g| !g.revoked);
        let key = active.map(|g| (g.id.clone(), g.generation, g.root_path.clone()));
        if ui.read(cx).rail.key == key {
            return;
        }
        let scan_gen = ui.update(cx, |u, _| {
            let next = u.rail.scan_gen.saturating_add(1);
            u.rail = state::ProjectRailCache {
                key: key.clone(),
                scan_gen: next,
                scanning: key.is_some(),
                ..Default::default()
            };
            next
        });
        let Some(g) = active else { return };
        let (root, excl) = (g.root_path.clone(), g.excluded_patterns.clone());
        self.spawn_sync(
            ui,
            true,
            w,
            cx,
            move || scan_project_files_bounded(&root, &excl, MAX_RAIL_ENTRIES, MAX_RAIL_DEPTH),
            move |u, res| {
                let ok = u.rail.scan_gen == scan_gen;
                if ok {
                    u.rail.entries = res.entries;
                    u.rail.truncated = res.truncated;
                    u.rail.error = res.error;
                    u.rail.scanning = false;
                }
                ok
            },
        );
    }
}

struct WinSync {
    compact: bool,
    wide: bool,
    sb_seq: u64,
}

fn compact_header(
    t: Option<&ConversationThread>,
    flags: (bool, bool, bool, bool),
    ui: &Entity<ChatUiState>,
    cx: &App,
) -> AnyElement {
    let title = t
        .map(|t| Format::end_truncate(&t.title, 20))
        .unwrap_or_else(|| "Chat".into());
    let has_t = t.is_some();
    let panes = [
        (
            "chat-compact-threads",
            "Threads",
            flags.0,
            false,
            CompactPane::Threads,
        ),
        (
            "chat-compact-project",
            "Files",
            flags.1,
            false,
            CompactPane::Project,
        ),
        (
            "chat-compact-details",
            "Details",
            flags.2 && has_t,
            !has_t,
            CompactPane::Details,
        ),
        (
            "chat-compact-tools",
            "Tools",
            flags.3,
            false,
            CompactPane::Controls,
        ),
    ];
    let btns = panes.into_iter().map(|(id, lbl, on, dis, p)| {
        let u = ui.clone();
        Btn::of(
            id,
            lbl,
            if on { Btn::Primary } else { Btn::Ghost },
            dis,
            move |_, _, cx| u.update(cx, |s, cx| s.toggle_compact_pane(p, cx)),
        )
    });
    h_between(4.)
        .id("chat-compact-header")
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_semibold()
                .truncate()
                .child(title),
        )
        .child(h_flex().flex_shrink_0().gap_0p5().children(btns))
        .into_any_element()
}

impl RenderOnce for ChatSphereSurface {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let win_id = self.parent.read(cx).window_id.clone();
        let (saved_sb, saved_rail) = load_pane_prefs(&win_id, w, cx);
        let (vp, fs) = (w.viewport_size(), cx.theme().font_size);
        let narrow_320 = is_chat_narrow_320(&win_id, cx);
        let compact = narrow_320 || vp.width < px(626.) + fs * 18. || vp.height < fs * 33.;
        let tight = narrow_320 || vp.width < px(72.) + fs * 28.;
        let wide_rail = should_auto_show_project_rail(f32::from(vp.width), compact, narrow_320);
        let live_seq = self.parent.read(cx).chat_sidebar_toggle_seq;

        let ui = w.use_keyed_state("cloak-chat-ui-state", cx, |w, cx| {
            let mut st = ChatUiState::new(w, cx);
            st.sidebar_open = !compact && saved_sb;
            st.project_rail_open = wide_rail && saved_rail;
            st
        });
        let sync = w.use_keyed_state("cloak-chat-win-sync", cx, |_, _| WinSync {
            compact: false,
            wide: wide_rail,
            sb_seq: live_seq,
        });
        let (prev_c, prev_w, prev_seq) = {
            let s = sync.read(cx);
            (s.compact, s.wide, s.sb_seq)
        };
        if prev_c != compact || prev_w != wide_rail || prev_seq != live_seq {
            sync.update(cx, |s, _| {
                *s = WinSync {
                    compact,
                    wide: wide_rail,
                    sb_seq: live_seq,
                }
            });
            if prev_c != compact {
                ui.update(cx, |u, _| {
                    u.sidebar_open = !compact && saved_sb;
                    u.project_rail_open = wide_rail && saved_rail;
                    u.details_open = false;
                    u.s.compact_controls_open = false;
                });
            } else if prev_w != wide_rail {
                ui.update(cx, |u, _| u.project_rail_open = wide_rail && saved_rail);
            }
            if prev_seq != live_seq {
                let next = ui.update(cx, |u, _| {
                    u.sidebar_open = !u.sidebar_open;
                    if compact {
                        u.details_open = false;
                        u.s.compact_controls_open = false;
                    }
                    u.sidebar_open
                });
                if !compact {
                    set_pane_open(&win_id, false, next, w, cx);
                }
            }
        }
        let find_inp = w.use_keyed_state("cloak-chat-guest-find-input", cx, |w, cx| {
            InputCap::capped_input(
                w,
                cx,
                "Text to find inside selected files...",
                InputCap::NAME,
            )
        });
        let (ws, voice, sess) = (
            self.service.workspace_agent_snapshot(),
            self.service.voice_snapshot(),
            self.session.read(cx).clone(),
        );
        let prev_gen = ui.read(cx).last_service_generation;
        if sess.locked || (prev_gen != 0 && prev_gen != sess.service_generation) {
            ui.update(cx, |u, cx| {
                u.reset_for_lock(&self.service, &find_inp, w, cx);
                u.last_service_generation = sess.service_generation;
            });
        } else if prev_gen == 0 {
            ui.update(cx, |u, _| {
                u.last_service_generation = sess.service_generation
            });
        }
        if sess.locked {
            return v_flex()
                .id("chat-sphere-locked")
                .size_full()
                .items_center()
                .justify_center()
                .bg(cx.theme().background)
                .child(UiSurface::quiet("Cloak is locked.", cx))
                .into_any_element();
        }

        let bmode = BreakUiHarness::mode_for(&win_id, cx);
        let u = ui.read(cx);
        let (sb_open, rail_open, det_open, ctrl_open, show_prefs) = (
            u.sidebar_open,
            u.project_rail_open,
            u.details_open,
            u.s.compact_controls_open,
            u.show_prefs_strip,
        );
        let data = build_worst_case_data(ws.active_thread.as_ref(), bmode).unwrap_or_else(|| {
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
        let patch = data.huge_patch_override.as_ref().or_else(|| {
            data.active_thread
                .as_deref()
                .and_then(|t| t.staged_patch.as_ref())
        });
        if bmode == BreakUiMode::Normal {
            if ui.read(cx).active_draft_thread_id != ws.active_thread_id {
                let tid = ws.active_thread_id.clone();
                ui.update(cx, |u, cx| u.on_thread_changed(tid, &self.service, w, cx));
                self.saved_work
                    .update(cx, |e, cx| e.bind(&ws.active_thread_id, w, cx));
            }
            self.sync_search(&ui, &ws, w, cx);
        }
        self.sync_voice(&ui, &voice, w, cx);
        let toast = ui.read(cx).s.status_toast.clone();
        let live_tid = (bmode == BreakUiMode::Normal && !ws.active_thread_id.is_empty())
            .then_some(ws.active_thread_id.as_str());
        let ret = live_tid.and_then(|id| popout::take_returned_scroll(id, cx));
        ui.update(cx, |u, cx| {
            u.sync_scroller(&data, ret, cx);
            u.sync_patch_diff(patch, cx);
        });
        if let Some(id) = live_tid {
            popout::record_main_scroll_top(id, ui.read(cx).scroller.position(cx), cx);
        }

        let active_t = data.active_thread.as_deref();
        let active_g = active_t
            .and_then(|t| t.project_grant_id.as_deref())
            .and_then(|gid| ws.grants.iter().find(|g| g.id == gid));
        if bmode == BreakUiMode::Normal {
            self.sync_rail(&ui, active_g, w, cx);
        }
        let (route, model) = self
            .service
            .workspace_chat_destination(active_t, &ws.local_models);
        let vc = ChatViewCtx {
            route,
            model,
            ws: &ws,
            voice: &voice,
            sess: &sess,
            ui: &ui,
            chat_input: &self.chat_input,
            saved_work: &self.saved_work,
            service: &self.service,
            parent: &self.parent,
        };
        let (top_bar, prefs_hdr, dictate) = (
            render_top_workspace_bar(active_t, active_g, &vc, compact, cx),
            self.prefs_header,
            dictation_toggle(&vc),
        );
        let mk_sb = |fw| {
            render_thread_sidebar(&data.thread_summaries, active_t, fw, &vc, cx).into_any_element()
        };
        let mk_rail =
            |fw| render_project_rail(active_t, active_g, patch, fw, &vc, cx).into_any_element();
        let mk_det = |t, fw| render_details_drawer(t, active_g, fw, &vc, cx).into_any_element();
        let mk_wb = |sides| {
            render_chat_workbench(
                &data,
                (active_t, active_g),
                sides,
                &find_inp,
                &vc,
                tight,
                cx,
            )
        };

        let (header, split): (AnyElement, AnyElement) = if compact {
            let pane = if sb_open {
                mk_sb(true)
            } else if rail_open {
                mk_rail(true)
            } else if det_open && let Some(t) = active_t {
                mk_det(t, true)
            } else if ctrl_open {
                UiSurface::v_scroll("chat-compact-tools-pane")
                    .flex_1()
                    .p_2()
                    .gap_2()
                    .child(top_bar)
                    .child(prefs_hdr)
                    .into_any_element()
            } else {
                mk_wb((None, None)).into_any_element()
            };
            (
                compact_header(active_t, (sb_open, rail_open, det_open, ctrl_open), &ui, cx),
                h_flex()
                    .id("chat-workspace-split")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .overflow_hidden()
                    .child(pane)
                    .into_any_element(),
            )
        } else {
            let left = sb_open.then(|| mk_sb(false));
            let right = if det_open && let Some(t) = active_t {
                Some(mk_det(t, false))
            } else if !det_open && rail_open {
                Some(mk_rail(false))
            } else {
                None
            };
            (
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(top_bar)
                    .when(show_prefs, |el| {
                        el.child(div().w_full().min_w_0().px_3().pt_2().child(prefs_hdr))
                    })
                    .into_any_element(),
                mk_wb((left, right)).flex_1().min_h_0().into_any_element(),
            )
        };
        let find_ui = ui.clone();
        let body = v_flex()
            .id("chat-sphere-surface")
            .on_action(move |_: &crate::shared_shell::FindInPage, w, cx| {
                let focus = find_ui.update(cx, |u, cx| {
                    u.sidebar_open = true;
                    if compact {
                        u.details_open = false;
                        u.s.compact_controls_open = false;
                    }
                    cx.notify();
                    u.search_input.focus_handle(cx)
                });
                w.focus(&focus, cx);
            })
            .track_focus(&self.parent.read(cx).window_focus)
            .on_key_down(move |ev: &KeyDownEvent, w, cx| {
                let k = &ev.keystroke;
                let pri = cloak_platform::PlatformCapabilities::current()
                    .is_primary_key_modifier(k.modifiers.platform, k.modifiers.control);
                if pri && k.modifiers.shift && !k.modifiers.alt && k.key == "d" {
                    if !ev.is_held {
                        dictate(w, cx);
                    }
                    cx.stop_propagation();
                }
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(sr_live(
                "chat-run-live-region",
                build_live_announcement(active_t, &self.service),
            ))
            .child(header)
            .when_some(toast, |el, msg| {
                let pill = UiSurface::quiet(msg, cx)
                    .id("chat-status-toast")
                    .max_h(vp.height * 0.16)
                    .overflow_y_scroll()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .bg(cx.theme().secondary)
                    .border_1()
                    .border_color(cx.theme().border);
                el.child(div().px_3().pt_1().child(pill))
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

pub(super) fn chat_route_brand_mark(route_id: &str, size_px: f32, cx: &App) -> AnyElement {
    let logo = match route_id {
        "zkapi" => return BrandMark::zk_api_circle(size_px, cx),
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
        "dolphin" => Some(BrandLogo::Dolphin),
        "fireworks" => Some(BrandLogo::Fireworks),
        "lutheos" => Some(BrandLogo::Lutheos),
        "morph" => Some(BrandLogo::Morph),
        "malibu" => Some(BrandLogo::Malibu),
        "antseed" => Some(BrandLogo::Antseed),
        "chutes" => Some(BrandLogo::Chutes),
        "blackthorn" => Some(BrandLogo::Blackthorn),
        "orbio_incognito" | "orbio_gateway" => Some(BrandLogo::Orbio),
        "opengradient_private" | "opengradient_verified" => Some(BrandLogo::OpenGradient),
        _ => None,
    };
    match logo {
        Some(m) => BrandMark::logo(m, size_px, cx.theme().is_dark()),
        None => BrandMark::icon(LucideIcon::Laptop, size_px)
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
    }
}

fn build_live_announcement(t: Option<&ConversationThread>, service: &DesktopService) -> String {
    let Some(t) = t else {
        return "No active conversation.".into();
    };
    match &t.run_state {
        AgentRunState::Ready => String::new(),
        AgentRunState::Preparing => "Preparing request.".into(),
        AgentRunState::Running { .. } => chat_activity_label(t, service, "").unwrap_or_default(),
        AgentRunState::AwaitingApproval { reason } => format!("Approval required: {reason}"),
        AgentRunState::ReviewReady => "Staged changes ready for review. Nothing saved yet.".into(),
        AgentRunState::Applying => "Applying reviewed changes.".into(),
        AgentRunState::Verified { summary } => summary.clone(),
        AgentRunState::NeedsReview { reason } => format!("Needs review: {reason}"),
        AgentRunState::Stopping => "Stopping active run.".into(),
        AgentRunState::Stopped => Format::pick(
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
    t: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    vc: &ChatViewCtx<'_>,
    compact: bool,
    cx: &mut App,
) -> Stateful<Div> {
    let (ctx, sess, ui) = (vc.ctx(), vc.sess, vc.ui.read(cx));
    let tools = compact || ui.show_prefs_strip;
    let (det_open, sb_open, rail_open) = (ui.details_open, ui.sidebar_open, ui.project_rail_open);
    let (win_id, door) = (
        vc.parent.read(cx).window_id.clone(),
        vc.service.door_gateway_snapshot(),
    );
    let (ptxt, ptone) = build_posture_summary_for(
        vc.route,
        grant,
        sess.security_profile,
        sess.offline_session_enforced,
        &door,
        compact,
    );
    let eff = vc.route;
    let is_cloud = route_by_id(eff).is_cloud;
    let mlbl = Format::end_truncate(
        Format::pick(vc.model.is_empty(), "Select model", &vc.model),
        26,
    );
    let in_break = BreakUiHarness::mode_for(&win_id, cx) != BreakUiMode::Normal;
    let (paranoid, locked) = (door.paranoid.enabled, sess.locked);
    let tid = t.map(|t| t.id.clone()).unwrap_or_default();
    let popped = !tid.is_empty() && popout::is_thread_popped_out(&tid, cx);
    let db = vc.service.db_path();
    let tips = !locked && WorkspaceWindow::settings_show_agent_tooltips_for(&win_id, &db, cx);
    let port = door.bound_port.unwrap_or(door.configured_port);
    let (models_ep, cap_ep) = (
        format!("http://127.0.0.1:{port}/v1/models"),
        format!("http://127.0.0.1:{port}/v1/context/capabilities"),
    );
    let pop_hk = crate::spheres::settings::shortcut_display_for(&win_id, &db, "pop_out_chat", cx);
    let cloud_ok = !sess.offline_session_enforced && sess.security_profile.allows_any_cloud();
    let proj_lbl = grant
        .filter(|g| !g.revoked)
        .map(|g| format!("Project: {}", Format::end_truncate(&g.name, 16)))
        .unwrap_or_else(|| "No Project".into());
    let (usage_lbl, credits_lbl) = toolbar_usage_credits(t, cloud_ok);
    let (wid_sb, ctx_p) = (win_id.clone(), ctx.clone());
    let picker_group = route_by_id(eff).provider_group;

    let picker = marked_btn(
        "chat-open-model-picker",
        chat_route_brand_mark(eff, 14.0, cx),
        format!("{mlbl} ▾"),
        false,
        false,
        move |_, w, cx| ctx_p.toggle_picker(picker_group, w, cx),
    )
    .when(tips, |b| {
        b.tooltip(PICKER_SPEC.tooltip_text(Some("cloak mcp-bridge"), Some(&models_ep)))
    });
    let sb_btn = ctx.act(
        "chat-toggle-sidebar",
        Format::pick(sb_open, "Hide chats", "Chats"),
        Btn::Ghost,
        move |c, w, cx| {
            let next = c.ui.update(cx, |u, cx| {
                u.sidebar_open = !u.sidebar_open;
                cx.notify();
                u.sidebar_open
            });
            if !compact {
                set_pane_open(&wid_sb, false, next, w, cx);
            }
        },
    );
    let left = UiSurface::row_wrap()
        .child(sb_btn)
        .when(grant.is_some() || tools, |el| {
            el.child(ctx.nav_tip(
                "chat-toolbar-project-pill",
                proj_lbl,
                Dest::Local {
                    sub: LocalSubRoute::MemoryProjects,
                },
                "Manage project scopes and memory in Local → Projects",
            ))
        })
        .child(StatusPill::privacy(ptxt, ptone, cx))
        .children(POSTURE_SPEC.badge(
            "agent-badge-chat-posture",
            Some("cloak capabilities --json"),
            Some(&cap_ep),
            tips,
            cx,
        ))
        .child(picker)
        .children(PICKER_SPEC.badge(
            "agent-badge-chat-model-picker",
            Some("cloak mcp-bridge"),
            Some(&models_ep),
            tips,
            cx,
        ));

    let mode_dest = if is_cloud {
        Dest::Cloud {
            sub: CloudSubRoute::from_alias(eff).unwrap_or(CloudSubRoute::Overview),
        }
    } else {
        Dest::Local {
            sub: LocalSubRoute::Models,
        }
    };
    let p_lbl = Format::pick(paranoid, "Paranoid: ON", "Paranoid Mode");
    let p_tip = match (locked, in_break, paranoid) {
        (true, ..) => "Unlock Cloak to change Paranoid Mode",
        (_, true, _) => "Disabled while BreakUI preview is active",
        (_, _, true) => "Turn off Paranoid Mode and restore previous posture",
        _ => "Enable 1-click Paranoid Mode (Anonymous cloud, Tor cover traffic, prompt rewriting)",
    };
    let usage = ctx
        .act(
            "chat-toolbar-usage-pill",
            usage_lbl,
            Btn::Ghost,
            move |c, w, cx| {
                if is_cloud && cloud_ok {
                    c.navigate(
                        Dest::Cloud {
                            sub: CloudSubRoute::Activity,
                        },
                        w,
                        cx,
                    );
                } else {
                    c.ui_set(cx, |u| u.details_open = true);
                }
            },
        )
        .tooltip(Format::pick(
            is_cloud && cloud_ok,
            "Inspect thread token usage and Cloud Activity",
            "Inspect thread turn receipts in Details",
        ));
    let pop = ctx
        .btn(
            "chat-toolbar-popout-toggle",
            format!("{} ({pop_hk})", Format::pick(popped, "Dock", "Pop Out")),
            if popped { Btn::Primary } else { Btn::Ghost },
            tid.is_empty(),
            move |c, w, cx| {
                let cmd = if popped {
                    PopOutCommand::Dock(tid.clone())
                } else {
                    PopOutCommand::PopOutOrFocus(tid.clone())
                };
                c.parent
                    .update(cx, |v, cx| _ = v.execute_popout_command(cmd, w, cx));
            },
        )
        .tooltip(format!(
            "{} ({pop_hk})",
            Format::pick(
                popped,
                "Return conversation to Main Window",
                "Open conversation in a separate window"
            )
        ));
    let para = ctx
        .btn(
            "chat-paranoid-toggle",
            p_lbl,
            if paranoid { Btn::Danger } else { Btn::Ghost },
            in_break || locked,
            move |c, _, cx| {
                if !in_break && !locked {
                    c.parent
                        .update(cx, |v, cx| v.toggle_paranoid_mode_from_ui(!paranoid, cx));
                }
            },
        )
        .accessibility_label(Format::pick(
            locked,
            "Unlock Cloak to change Paranoid Mode",
            p_lbl,
        ))
        .tooltip(p_tip);
    let rail = ctx
        .choice(
            "chat-project-rail-toggle",
            "Project",
            rail_open && !det_open,
            move |c, w, cx| {
                let next = c.ui.update(cx, |u, cx| {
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
                    set_pane_open(&win_id, true, next, w, cx);
                }
            },
        )
        .tooltip("Show or hide the Project Files rail");
    let right = UiSurface::row_wrap()
        .when(tools, |el| {
            el.child(usage)
                .child(ctx.nav_tip(
                    "chat-toolbar-credits-readout",
                    credits_lbl,
                    Dest::Cloud {
                        sub: CloudSubRoute::Overview,
                    },
                    "Open Cloud & Credits balances and spend caps",
                ))
                .child(ctx.nav_tip(
                    "chat-toolbar-phone-handoff",
                    "Phone Handoff",
                    Dest::Regents {
                        sub: RegentsSubRoute::Companion,
                        item_id: None,
                    },
                    "Pair Regents Mobile or hand off conversations to your phone",
                ))
                .child(pop)
                .child(ctx.nav_tip(
                    "chat-toolbar-mode-settings",
                    "Mode Settings",
                    mode_dest,
                    Format::pick(
                        is_cloud,
                        "Manage Cloud route settings and credentials",
                        "Manage Local Models and on-device engines",
                    ),
                ))
                .child(para)
        })
        .when(!compact, |el| {
            el.child(
                ctx.ui_act(
                    "chat-tools-toggle",
                    "Tools",
                    if tools { Btn::Primary } else { Btn::Ghost },
                    |u| u.show_prefs_strip = !u.show_prefs_strip,
                )
                .tooltip("Personalization, usage, privacy and window controls"),
            )
        })
        .child(rail)
        .child(ctx.ui_act(
            "chat-details-toggle",
            "Details",
            if det_open { Btn::Primary } else { Btn::Ghost },
            |u| u.details_open = !u.details_open,
        ))
        .when(SHOW_BREAK_UI, |r| {
            r.child(
                ctx.svc_act("chat-composer-demo-run", "Test Stop", Btn::Ghost, |s| {
                    s.workspace_begin_running_activity("Reading event notes")
                }),
            )
        });
    UiSurface::bar()
        .id("chat-top-workspace-bar")
        .px_3()
        .py_2()
        .justify_between()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(left)
        .child(right)
}

fn toolbar_usage_credits(t: Option<&ConversationThread>, cloud_ok: bool) -> (String, String) {
    let Some(t) = t else {
        return ("0 turns".into(), "Credits".into());
    };
    let tok: u64 = t
        .turn_receipts
        .iter()
        .map(|r| r.input_tokens.unwrap_or(0) + r.output_tokens.unwrap_or(0))
        .sum();
    let usage = if tok > 0 {
        format!("{} tok", Format::thousands(tok))
    } else if !t.turn_receipts.is_empty() {
        Format::plural(t.turn_receipts.len(), "turn", "turns")
    } else {
        "Usage: 0".into()
    };
    let credits = if !cloud_ok {
        "Credits · Local".into()
    } else if t.estimated_cost_micros > 0 {
        format!("Credits · {}", Format::usd_micros(t.estimated_cost_micros))
    } else {
        "Credits · $0.00".into()
    };
    (usage, credits)
}

pub(super) fn build_posture_summary_for(
    eff: &str,
    g: Option<&ProjectGrant>,
    profile: SecurityProfile,
    offline: bool,
    door: &DoorGatewaySnapshot,
    narrow: bool,
) -> (String, PrivacyBadgeTone) {
    let route = route_by_id(eff);
    let (lbl, tone): (String, PrivacyBadgeTone) = if door.paranoid.enabled {
        if offline {
            (
                "Paranoid · Offline · RAM only".into(),
                PrivacyBadgeTone::LocalOnly,
            )
        } else {
            (
                format!("Paranoid · {}", door.paranoid.status.pill_label),
                PrivacyBadgeTone::AnonymousTor,
            )
        }
    } else if offline {
        ("Strict Offline".into(), PrivacyBadgeTone::LocalOnly)
    } else if route.route_id != eff || !route.is_allowed(profile, offline) {
        ("Route unavailable".into(), PrivacyBadgeTone::PrivateCloud)
    } else {
        let tone =
            if route.requires_tor || (route.is_cloud && profile == SecurityProfile::AnonCloud) {
                PrivacyBadgeTone::AnonymousTor
            } else if route.is_cloud || route.is_external_loopback {
                PrivacyBadgeTone::PrivateCloud
            } else {
                PrivacyBadgeTone::LocalOnly
            };
        (route.privacy_label.to_owned(), tone)
    };
    let raw = match g {
        Some(g) if !g.revoked => format!(
            "{lbl} · {} · Review before saving",
            Format::end_truncate(&g.name, if narrow { 12 } else { 20 })
        ),
        _ => lbl,
    };
    (
        Format::end_truncate(&raw, if narrow { 28 } else { 52 }),
        tone,
    )
}

fn render_chat_workbench(
    data: &ChatRenderData,
    (t, g): (Option<&ConversationThread>, Option<&ProjectGrant>),
    (left, right): (Option<AnyElement>, Option<AnyElement>),
    find_inp: &Entity<InputState>,
    vc: &ChatViewCtx<'_>,
    tight: bool,
    cx: &App,
) -> Stateful<Div> {
    let (ctx, u) = (vc.ctx(), vc.ui.read(cx));
    let (picker_open, folder_open, hovered) = (
        u.s.picker_open,
        u.s.folder_picker_open,
        u.s.hovered_link.clone(),
    );
    let in_break = vc.parent.read(cx).is_any_break_ui_active(cx);
    let patch = data
        .huge_patch_override
        .as_ref()
        .or_else(|| t.and_then(|t| t.staged_patch.as_ref()));
    let recovery = t.and_then(|t| match t.review_state.as_ref() {
        Some(ReviewState::Uncertain(rows)) => Some(rows.as_slice()),
        _ => None,
    });
    let reviewing = patch.is_some() || recovery.is_some();
    let welcome = data.virtual_message_count == 0 && !reviewing;
    let items = collect_guidance_items(
        t,
        GuidanceFlags {
            has_patch: patch.is_some(),
            welcome,
            folder_open,
            picker_open,
            in_break,
            tight,
        },
        vc,
        cx,
    );
    let gid = if folder_open {
        "chat-folder-guidance"
    } else if picker_open {
        "chat-picker-guidance"
    } else {
        "chat-guidance"
    };
    let guidance = v_flex()
        .id(gid)
        .w_full()
        .min_w_0()
        .min_h_0()
        .gap_2p5()
        .overflow_y_scroll()
        .when(welcome, |el| el.flex_1())
        .when(!welcome, |el| {
            let height = if picker_open { 1.0 } else { 0.4 };
            el.flex_shrink_0().max_h(relative(height))
        })
        .children(items);
    let mut scroll = v_flex()
        .id("chat-transcript-scroll")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .gap_2()
        .overflow_y_scroll()
        .child(guidance);
    if data.virtual_message_count > 0 {
        scroll = scroll.child(
            render_virtualized_transcript(data, t, vc, cx).when(reviewing, |el| el.min_h(px(148.))),
        );
    }
    if let Some((tr, rows)) = data.active_thread.as_ref().zip(recovery) {
        scroll = scroll.child(render_uncertain_recovery_banner(tr, rows, &ctx, cx).flex_shrink_0());
    } else if let Some((p, tr)) = patch.zip(data.active_thread.as_ref()) {
        scroll = scroll
            .child(
                render_review_card(tr, p, g, vc, cx)
                    .flex_shrink_0()
                    .min_h(px(240.)),
            )
            .child(render_guest_check_comparison_card(
                tr, p, g, find_inp, &ctx, cx,
            ));
    } else if !in_break && let Some(note) = review::past_proposal(g, vc, cx) {
        scroll = scroll.child(note.flex_shrink_0());
    }
    let body = v_flex()
        .id("chat-center-column")
        .size_full()
        .min_w_0()
        .min_h_0()
        .p_3()
        .pb_2()
        .overflow_hidden()
        .child(scroll);
    let comp = div()
        .w_full()
        .min_w_0()
        .px_3()
        .pb_3()
        .child(render_unified_composer(t, g, tight, vc, cx));
    StreamWorkbench::new("chat-workspace-split")
        .left_sidebar(left)
        .right_drawer(right)
        .stream_body(body)
        .maybe_link_preview("chat-link-hover-preview", "Link", hovered.as_deref(), cx)
        .composer(comp)
        .render(cx)
}

struct GuidanceFlags {
    has_patch: bool,
    welcome: bool,
    folder_open: bool,
    picker_open: bool,
    in_break: bool,
    tight: bool,
}

fn cloud_disclosure_card(t: &ConversationThread, ctx: &ChatCtx, cx: &App) -> Option<AnyElement> {
    let prev = t.cloud_inspector.as_ref()?;
    let (pending, rg) = (t.pending_cloud_prompt.clone(), t.active_run_generation);
    let (id1, id2, id3) = (t.id.clone(), t.id.clone(), t.id.clone());
    let approve = ctx.svc_act(
        "chat-cloud-approve-send",
        "Approve & Send",
        Btn::Primary,
        move |s| s.workspace_resolve_cloud_disclosure_for(&id1, rg, true, false),
    );
    let exclude = ctx.svc_act(
        "chat-cloud-exclude-folder",
        "Exclude folder",
        Btn::Ghost,
        move |s| s.workspace_resolve_cloud_disclosure_for(&id2, rg, false, true),
    );
    let local = ctx.act(
        "chat-cloud-continue-local",
        "Continue locally in new chat",
        Btn::Ghost,
        move |c, w, cx| {
            c.saved_work.update(cx, |e, cx| e.sync(w, cx));
            if c.service
                .workspace_resolve_cloud_disclosure_for(&id3, rg, false, false)
                .is_err()
            {
                c.notify(cx);
                return;
            }
            let next =
                c.service
                    .workspace_start_new_chat_for_route("local", "", pending.as_deref());
            c.switch_thread(next.active_thread_id, w, cx);
        },
    );
    let body = format!(
        "Eligible: {} · Excluded: {} · Cap: {} · Est: {}",
        prev.eligible_categories.join("; "),
        prev.excluded_categories.join("; "),
        Format::usd_micros(prev.spend_cap_micros),
        Format::usd_micros(prev.estimated_cost_micros)
    );
    let acts = UiSurface::row_wrap()
        .child(approve)
        .child(exclude)
        .child(local)
        .into_any_element();
    let title = format!(
        "Send folder excerpts to {} ({})?",
        prev.provider_name, prev.destination_host
    );
    Some(
        UiSurface::col()
            .id("chat-cloud-disclosure-card")
            .gap_1p5()
            .when_some(t.pending_cloud_prompt.as_deref(), |c, p| {
                c.child(div().text_sm().child(format!(
                    "Message to send · “{}”",
                    Format::end_truncate(p, 160).replace(['\r', '\n'], " ")
                )))
            })
            .child(banner(
                NoticeTone::SecurityOrange,
                title,
                Some(body),
                Some(acts),
                cx,
            ))
            .into_any_element(),
    )
}

fn collect_guidance_items(
    t: Option<&ConversationThread>,
    f: GuidanceFlags,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Vec<AnyElement> {
    let ctx = vc.ctx();
    let mut items: Vec<AnyElement> = Vec::new();
    let push_b = |out: &mut Vec<AnyElement>,
                  tone,
                  title: String,
                  body: Option<String>,
                  act: Option<AnyElement>| {
        out.push(banner(tone, title, body, act, cx).into_any_element());
    };
    if f.folder_open {
        let inp = vc.ui.read(cx).folder_input.clone();
        let (fb, fs) = (inp.clone(), inp.clone());
        let browse = ctx.btn(
            "chat-folder-browse-btn",
            "Browse…",
            Btn::Ghost,
            vc.sess.locked || f.in_break,
            move |c, w, cx| {
                let opts = PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Choose a project folder".into()),
                };
                c.prompt_path_into_input(opts, fb.clone(), w, cx);
            },
        );
        let scope = vc.saved_work.read(cx).current_scope().cloned();
        let grant = ctx.act(
            "chat-folder-grant-submit",
            "Grant folder",
            Btn::Primary,
            move |c, w, cx| {
                let Some(scope) = scope
                    .as_ref()
                    .filter(|s| c.saved_work.read(cx).current_scope() == Some(*s))
                else {
                    return c.toast("Choose a chat first.", cx);
                };
                match c
                    .service
                    .workspace_grant_folder_path_scoped(scope, &fs.read(cx).value())
                {
                    Ok(_) => {
                        fs.update(cx, |s, cx| s.set_value("", w, cx));
                        c.ui.update(cx, |u, _| u.s.folder_picker_open = false);
                        c.toast("Granted scoped folder access.", cx);
                    }
                    Err(e) => c.toast(format!("Folder grant refused: {e}"), cx),
                }
            },
        );
        items.push(
            UiSurface::input_bar(
                "chat-folder-path-input",
                Some(&inp),
                Btn::pair(browse, grant),
            )
            .into_any_element(),
        );
    }
    if f.picker_open
        && let Some(tr) = t
    {
        let grp = vc.ui.read(cx).picker_group;
        items.push(
            UiSurface::col()
                .gap_1p5()
                .child(render_picker_brand_strip(tr, grp, vc, cx))
                .child(render_two_part_route_picker(tr, vc, cx))
                .into_any_element(),
        );
    }
    if let Some(el) = t.and_then(|tr| render_route_lock_banner(tr, vc, cx)) {
        items.push(el.into_any_element());
    }
    if let Some(p) = (!f.in_break)
        .then(|| vc.service.door_gateway_snapshot().paranoid)
        .filter(|p| p.enabled)
    {
        let (tone, body) = match &p.status.missing_prerequisite {
            Some(pre) => (NoticeTone::SecurityOrange, pre.clone()),
            None if vc.sess.offline_session_enforced => (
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
        push_b(
            &mut items,
            tone,
            format!("Paranoid Mode · {}", p.status.pill_label),
            Some(body),
            None,
        );
    }
    if let Some(err) = vc.ws.storage_load_error.clone() {
        push_b(
            &mut items,
            NoticeTone::SecurityOrange,
            "Some saved content couldn’t be opened".into(),
            Some(err),
            None,
        );
    }
    if let Some(tr) = t.filter(|t| t.exclude_personal_context || t.return_destination.is_some()) {
        let mut lbl = "Local only · Personal profile excluded".to_owned();
        if let Some(s) = tr.work_source_context.as_deref() {
            lbl.push_str(&format!(" · {s}"));
        }
        if let Some(k) = tr.work_task_id.as_deref() {
            lbl.push_str(&format!(" ({k})"));
        }
        let ret = tr.return_destination.clone().map(|l| {
            ctx.act(
                "chat-return-to-work",
                "Return to Work",
                Btn::Ghost,
                move |c, w, cx| c.deep_link(&l, w, cx),
            )
            .into_any_element()
        });
        items.push(
            banner(NoticeTone::Neutral, lbl, None, ret, cx)
                .id("chat-isolated-work-banner")
                .into_any_element(),
        );
    }
    if let Some(tr) = t
        && let Some(note) = tr.pending_mode_upgrade_prompt.clone()
    {
        let (id, rg) = (tr.id.clone(), tr.active_run_generation);
        let btn = ctx
            .svc_act(
                "chat-upgrade-to-agent",
                "Switch to Agent",
                Btn::Primary,
                move |s| s.workspace_accept_mode_upgrade_for(&id, rg),
            )
            .into_any_element();
        push_b(
            &mut items,
            NoticeTone::InfoBlue,
            "Switch to Agent to inspect files and propose edits?".into(),
            Some(note),
            Some(btn),
        );
    }
    if let Some(el) = t.and_then(|tr| cloud_disclosure_card(tr, &ctx, cx)) {
        items.push(el);
    }
    if let Some(tr) = t.filter(|t| t.run_state.is_active()) {
        let act = chat_activity_label(tr, &ctx.service, "Saving and verifying reviewed files")
            .unwrap_or_else(|| "Working".into());
        items.push(
            render_running_activity_bar("chat-running-activity-bar", act, cx).into_any_element(),
        );
    }
    if let Some(sum) = t.and_then(|t| t.compacted_summary.clone()) {
        push_b(
            &mut items,
            NoticeTone::Neutral,
            "Conversation compacted".into(),
            Some(sum),
            None,
        );
    }
    if let Some(AgentRunState::NeedsReview { reason }) =
        t.filter(|_| !f.has_patch).map(|t| &t.run_state)
    {
        let ant = t.is_some_and(|t| t.selected_route_id == "antseed")
            && (cloak_core::antseed_mcp::parse_verifier_mismatch_error(reason).is_some()
                || reason.contains("@antseed/antseed-verifier")
                || reason.contains("Work → Antseed"));
        let cta = ant.then(|| {
            ctx.act(
                "chat-antseed-repair-cta",
                "Open Work → Antseed → Use…",
                Btn::Primary,
                |c, w, cx| {
                    c.navigate(
                        Dest::Work {
                            sub: WorkSubRoute::Antseed,
                            item_id: Some("use".into()),
                        },
                        w,
                        cx,
                    );
                },
            )
            .into_any_element()
        });
        let ttl = Format::pick(
            ant,
            "Antseed verifier or buyer needs attention (draft preserved)",
            "Needs review",
        );
        push_b(
            &mut items,
            NoticeTone::SecurityOrange,
            ttl.into(),
            Some(reason.clone()),
            cta,
        );
    }
    if vc.ws.missing_local_model && t.is_none_or(|t| t.selected_route_id == "local") {
        items.push(render_missing_model_card(vc, cx).into_any_element());
    }
    if f.welcome {
        items.push(render_empty_welcome_state(vc, f.tight, cx).into_any_element());
    }
    items
}

fn render_empty_welcome_state(vc: &ChatViewCtx<'_>, tight: bool, cx: &App) -> Stateful<Div> {
    let (ctx, missing) = (vc.ctx(), vc.ws.missing_local_model);
    let juniper_ready = !missing || vc.service.is_fixture_mode();
    let on_local = vc
        .ws
        .active_thread
        .as_deref()
        .is_none_or(|t| t.selected_route_id == "local");
    let sample = ctx
        .btn(
            "chat-try-sample-juniper",
            Format::pick(tight, "Try Juniper", "Try a sample (Juniper Pottery)"),
            Btn::Primary,
            !juniper_ready,
            move |c, w, cx| {
                if !juniper_ready {
                    return;
                }
                if let Ok(snap) = c.service.workspace_try_juniper_sample() {
                    c.saved_work.update(cx, |e, cx| {
                        e.bind(&snap.active_thread_id, w, cx);
                        e.set_draft(
                            "Update the workshop page from my event notes. Keep my writing style."
                                .into(),
                            w,
                            cx,
                        );
                    });
                }
                c.notify(cx);
            },
        )
        .when(!tight, |b| b.small())
        .when(tight, |b| {
            b.accessibility_label("Try a sample (Juniper Pottery)")
        });
    let folder = ctx
        .ui_act(
            "chat-empty-choose-folder",
            "Choose a folder",
            Btn::Ghost,
            |u| u.s.folder_picker_open = true,
        )
        .when(!tight, |b| b.small());
    let acts = UiSurface::row_wrap()
        .justify_center()
        .when(juniper_ready, |el| el.child(sample))
        .child(folder)
        .when(SHOW_BREAK_UI, |el| {
            el.child(ctx.svc_act(
                "chat-toggle-missing-model-preview",
                Format::pick(missing, "Restore local model", "Preview missing model"),
                Btn::Ghost,
                move |s| s.workspace_set_missing_local_model(!missing),
            ))
        });
    let desc = if !juniper_ready && on_local {
        "Choose a local model or a project folder."
    } else {
        "Ask a question or choose a folder to work with an agent."
    };
    EmptyState::new("chat-empty-state", "What would you like to work on?", desc)
        .centered()
        .action(acts)
        .render(cx)
        .flex_grow(1.)
        .border_0()
        .bg(ThemeTokens::of(cx).canvas)
        .when(tight, |el| el.p_2())
}

fn tts_spec(
    synth: bool,
    play: bool,
    dl: bool,
    inst: bool,
    ok: bool,
    err: Option<&str>,
) -> (&'static str, String, bool, bool) {
    let (active, rt_miss) = (synth || play, inst && !ok);
    let lbl = match (synth, play, dl, rt_miss) {
        (true, ..) => "Synthesizing...",
        (_, true, ..) => "Stop",
        (_, _, true, _) => "Voice installing...",
        (_, _, _, true) => "Read Aloud (Runtime N/A)",
        _ => "Read Aloud",
    };
    let tip = match (active, dl, !inst, rt_miss) {
        (true, ..) => "Stop offline read-aloud".into(),
        (_, true, ..) => "Supertonic 3 voice pack is downloading...".into(),
        (_, _, true, _) => {
            "Install Supertonic 3 in Local -> Voice to read replies aloud offline.".into()
        }
        (_, _, _, true) => err
            .unwrap_or("Offline Supertonic 3 synthesis runtime is not bundled in this build yet.")
            .into(),
        _ => "Read reply aloud offline with Supertonic 3".into(),
    };
    (lbl, tip, active, dl || (rt_miss && !active))
}

fn render_virtualized_transcript(
    data: &ChatRenderData,
    t: Option<&ConversationThread>,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let (sc_st, is_huge) = (
        vc.ui.read(cx).scroller.state.clone(),
        data.is_huge_virtual_10k,
    );
    let msgs: Arc<[WorkspaceMessage]> = t
        .map(|t| Arc::clone(&t.messages))
        .unwrap_or_else(|| Arc::from(Vec::new()));
    let traces = t.map(|t| t.work_traces.clone()).unwrap_or_default();
    let (exp, ui_tr, ui_hv) = (
        vc.ui.read(cx).s.expanded_work_traces.clone(),
        vc.ui.clone(),
        vc.ui.downgrade(),
    );
    let links = MessageLinks {
        service: vc.service.clone(),
        window_id: vc.parent.read(cx).window_id.clone(),
        hover: Arc::new(move |href, _, cx| {
            let next = href.cloned();
            let _ = ui_hv.update(cx, |u, cx| {
                if u.s.hovered_link != next {
                    u.s.hovered_link = next;
                    cx.notify();
                }
            });
        }),
    };
    let tid = t.map(|t| t.id.clone()).unwrap_or_default();
    let (live, ctx) = (
        vc.ws.active_thread.clone().filter(|t| t.id == tid),
        vc.ctx(),
    );
    let (dl, inst, s_ok) = (
        matches!(vc.voice.pack_state, VoicePackState::Downloading { .. }),
        vc.voice.pack_installed,
        vc.voice.synthesis_available,
    );
    let (s_err, pb) = (
        vc.voice.speech_output_capability.unavailable_reason.clone(),
        vc.voice.playback_state.clone(),
    );
    v_flex()
        .id("chat-virtual-transcript-wrap")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .gap_1()
        .when(is_huge, |el| {
            el.child(UiSurface::quiet(
                format!(
                    "Virtualized transcript: {} (zero pagination footers)",
                    Format::plural(data.virtual_message_count, "message", "messages")
                ),
                cx,
            ))
        })
        .child(render_message_scroller("chat-message-scroller", sc_st, move |ix, _, cx| {
            let preview = is_huge.then(|| synth_huge_message(ix));
            let Some(msg) = preview.as_ref().or_else(|| msgs.get(ix)) else {
                return div().into_any_element();
            };
            let (is_user, mid) = (msg.role == "user", msg.id);
            let turn_id = format!("{tid}:{mid}");
            let synth = matches!(&pb, PlaybackState::Synthesizing { turn_id: t } if t == &turn_id);
            let play = matches!(&pb, PlaybackState::Playing { turn_id: t } if t == &turn_id);
            let text_tts = SharedString::from(&msg.content);
            let mut acts = h_flex().flex_shrink_0().gap_1().items_center();
            if !is_user && !is_huge && !text_tts.trim().is_empty() {
                let (lbl, tip, active, dis) = tts_spec(synth, play, dl, inst, s_ok, s_err.as_deref());
                let kind = if active { Btn::Primary } else { Btn::Ghost };
                acts = acts.child(
                    ctx.btn(format!("chat-read-aloud-{mid}"), lbl, kind, dis, move |c, _, cx| {
                        if active {
                            let _ = c.service.voice_stop_playback();
                            c.notify(cx);
                        } else if !inst {
                            c.toast("Install Supertonic 3 in Local -> Voice to read replies aloud offline.", cx);
                        } else {
                            c.toast_result(c.service.voice_toggle_speak(&turn_id, &text_tts), None, cx);
                        }
                    })
                    .tooltip(tip),
                );
            }
            if !is_huge && !tid.is_empty() {
                let tf = tid.clone();
                acts = acts.child(ctx.svc_act(format!("chat-fork-msg-{mid}"), "Fork from here", Btn::Ghost, move |s| {
                    s.workspace_fork_thread(&tf, Some(mid))
                }));
            }
            let trace = (!is_user && !is_huge)
                .then(|| traces.get(&mid))
                .flatten()
                .filter(|tr| tr.has_visible_work())
                .map(|tr| {
                    let (key, uc) = ((tid.clone(), mid), ui_tr.clone());
                    render_work_trace_section("chat", mid, tr, exp.contains(&key), move |_, _, cx| {
                        uc.update(cx, |u, cx| {
                            if !u.s.expanded_work_traces.remove(&key) {
                                u.s.expanded_work_traces.insert(key.clone());
                            }
                            u.scroller.state.update(cx, |sc, cx| sc.remeasure_items(ix..ix + 1, cx));
                            cx.notify();
                        });
                    }, cx)
                });
            let det = trace.or_else(|| live.as_deref().and_then(|t| sent_files(t, msg, cx)));
            render_message_card("chat", msg, is_huge, Some(acts.into_any_element()), det, links.clone(), cx)
        }))
}

fn finish_dictation(
    c: &ChatCtx,
    draft: Option<String>,
    clear: bool,
    msg: &str,
    w: &mut Window,
    cx: &mut App,
) {
    if let Some(d) = &draft {
        c.saved_work
            .update(cx, |e, cx| e.set_draft(d.clone(), w, cx));
    }
    c.ui.update(cx, |u, _| {
        u.dictation_generation = None;
        if clear {
            u.s.last_synced_dictated_draft.clear();
        } else if let Some(d) = draft {
            u.s.last_synced_dictated_draft = d;
        }
    });
    c.toast(msg, cx);
}

fn dictation_toggle(vc: &ChatViewCtx<'_>) -> impl Fn(&mut Window, &mut App) + use<> {
    let (ctx, inp) = (vc.ctx(), vc.chat_input.clone());
    move |w, cx| {
        let ws = ctx.parent.read(cx);
        if ws.session.read(cx).locked || ws.is_any_break_ui_active(cx) || ws.is_quick_bar_open(cx) {
            return;
        }
        let voice = ctx.service.voice_snapshot();
        if let DictationState::Listening { generation, .. } = voice.dictation_state {
            if ctx.ui.read(cx).dictation_generation == Some(generation) {
                let draft = ctx.service.voice_stop_dictation();
                finish_dictation(
                    &ctx,
                    Some(draft),
                    false,
                    "Stopped on-device dictation. Draft preserved.",
                    w,
                    cx,
                );
            }
            return;
        }
        let msg = if !voice.live_mic_available {
            voice
                .dictation_capability
                .unavailable_reason
                .unwrap_or_else(|| "On-device dictation is unavailable.".into())
        } else {
            match ctx.service.voice_start_dictation(&inp.read(cx).value()) {
                Ok(DictationState::Listening {
                    generation,
                    composed_draft,
                    ..
                }) => {
                    ctx.ui.update(cx, |u, _| {
                        u.dictation_generation = Some(generation);
                        u.s.last_synced_dictated_draft = composed_draft;
                    });
                    "Listening on this device. Existing draft preserved.".into()
                }
                Ok(_) => return,
                Err(e) => e,
            }
        };
        ctx.toast(msg, cx);
    }
}

pub(super) fn attach_local_file(
    ctx: &ChatCtx,
    scope: SaveAckScope,
    rev: u64,
    w: &mut Window,
    cx: &mut App,
) {
    if !ctx
        .service
        .snapshot()
        .is_ok_and(|s| !s.locked && s.service_generation == scope.service_gen)
    {
        return;
    }
    let opts = PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Attach file to local chat".into()),
    };
    ctx.prompt_path(opts, w, cx, move |path, c, w, cx| {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        c.attach_file_path((scope, rev), (path, name), None, w, cx);
    });
}

fn compact_icon_btn(
    (id, lbl, icon, tip): (&'static str, &'static str, LucideIcon, SharedString),
    (tight, dis, pri): (bool, bool, bool),
    f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let b = Button::new(id).xsmall().disabled(dis).on_click(f).map(|b| {
        if tight {
            b.icon(icon).tooltip(tip).accessibility_label(lbl)
        } else {
            b.label(lbl).tooltip(tip)
        }
    });
    if pri { b.primary() } else { b.ghost() }
}

fn render_shield_mcp_popover(
    t: Option<&ConversationThread>,
    tools: &WorkspaceMcpTools,
    tight: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Popover {
    let (ctx, door) = (vc.ctx(), vc.service.door_gateway_snapshot());
    let builtin = if t.is_some_and(|t| t.mode == ChatMode::Agent) {
        vc.ws.worker_contract.allowed_tools.len()
    } else {
        0
    };
    let (total, p) = (
        builtin.saturating_add(tools.tools.len()),
        &door.active_policy,
    );
    let prof = if door.paranoid.enabled {
        "Paranoid Mode"
    } else if vc.sess.offline_session_enforced {
        "Strict Offline"
    } else {
        match vc.sess.security_profile {
            SecurityProfile::LocalOnly => "Local only",
            SecurityProfile::AnonCloud => "Anonymous cloud",
            SecurityProfile::PrivateCloud => "Private cloud",
        }
    };
    let route = route_by_id(vc.route).privacy_label;
    let on = p.block_secrets || p.mask_entities || door.paranoid.enabled;
    let trig_txt = if total > 0 {
        format!("Shield · {}", Format::plural(total, "tool", "tools"))
    } else if p.mask_entities {
        "Shield · PII Mask".into()
    } else {
        "Shield".into()
    };
    let (ic, fg) = if on {
        (LucideIcon::ShieldCheck, cx.theme().primary)
    } else {
        (LucideIcon::Shield, cx.theme().muted_foreground)
    };
    let trig = Button::new("chat-composer-shield-mcp-btn")
        .xsmall()
        .ghost()
        .accessibility_label(trig_txt.clone())
        .tooltip("Privacy posture, PII mask status, and active MCP tools")
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(BrandMark::icon(ic, 13.).text_color(fg))
                .when(!tight, |r| r.child(div().text_xs().child(trig_txt))),
        );
    let sub = format!("{prof} · {route}");
    let prot = vec![
        format!(
            "Secret blocking: {} · Entity PII mask: {}",
            Format::pick(p.block_secrets, "Active", "Off"),
            Format::pick(p.mask_entities, "Active", "Off")
        ),
        format!(
            "Neural PII masking: {}",
            Format::pick(p.neural_pii_enabled, "Active", "Off (opt-in)")
        ),
    ];
    let mut mcp_lines = vec![
        if builtin > 0 {
            format!("Confined workspace tools: {builtin} active (Agent mode)")
        } else {
            "No workspace tools available".into()
        },
        if tools.store_unavailable {
            "Cloak couldn’t read tool settings. Check MCP Hub.".into()
        } else if tools.server_count > 0 {
            format!(
                "{} available from {}",
                Format::plural(tools.tools.len(), "tool", "tools"),
                Format::plural(tools.server_count, "local MCP server", "local MCP servers")
            )
        } else {
            "No MCP tools available in this chat".into()
        },
    ];
    if tools.approval_unavailable {
        mcp_lines.push("Tools set to Ask Each Time are unavailable in Ask.".into());
    }
    Popover::new("chat-shield-mcp-popover")
        .trigger(trig)
        .content(move |_, w, cx| {
            let mcp = ctx.act(
                "chat-popover-manage-mcp-hub",
                "Manage MCP Hub",
                Btn::Primary,
                |c, w, cx| {
                    c.navigate(
                        Dest::Apps {
                            sub: AppsSubRoute::McpHub,
                        },
                        w,
                        cx,
                    )
                },
            );
            let sec = ctx.nav_btn(
                "chat-popover-security-settings",
                "Security",
                Dest::Settings {
                    sub: SettingsSubRoute::General,
                },
            );
            v_flex()
                .id("chat-shield-mcp-popover-body")
                .w((w.viewport_size().width - px(32.)).min(px(300.)))
                .gap_2()
                .child(
                    UiSurface::col()
                        .gap_0p5()
                        .child(UiSurface::heading_xs("Privacy Shield & MCP Tools"))
                        .child(UiSurface::quiet(sub.clone(), cx)),
                )
                .child(info_box("Protection", &prot, cx))
                .child(info_box("Active Tools & MCP Hub", &mcp_lines, cx))
                .child(Btn::pair(mcp, sec))
        })
}

fn render_reasoning_effort_popover(
    t: Option<&ConversationThread>,
    tight: bool,
    dis: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Popover {
    let eff = t.map(|t| t.reasoning_effort).unwrap_or_default();
    let tid = t.map(|t| t.id.clone()).unwrap_or_default();
    let lbl = if tight {
        eff.label().into()
    } else {
        format!("Effort: {}", eff.label())
    };
    let trig = Button::new("chat-composer-effort-pill")
        .xsmall()
        .ghost()
        .disabled(dis || tid.is_empty())
        .accessibility_label(format!("Reasoning effort: {}", eff.label()))
        .tooltip(format!(
            "Reasoning effort: {} ({})",
            eff.label(),
            eff.detail()
        ))
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(div().text_xs().font_medium().child(lbl))
                .child(
                    BrandMark::icon(LucideIcon::ChevronsUpDown, 11.)
                        .text_color(cx.theme().muted_foreground),
                ),
        );
    let ctx_p = ctx.clone();
    Popover::new("chat-effort-popover").trigger(trig).content(move |_, w, cx| {
        let rows = ReasoningEffort::ALL.iter().copied().map(|lvl| {
            let (sel, tc, cc) = (lvl == eff, tid.clone(), ctx_p.clone());
            let left = v_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .child(div().text_xs().font_medium().child(lvl.label()))
                .child(UiSurface::quiet(lvl.detail(), cx));
            let inner = h_between(8.)
                .child(left)
                .when(sel, |r| r.child(BrandMark::icon(LucideIcon::CircleCheck, 13.).text_color(cx.theme().primary)));
            let b = Button::new(format!("chat-effort-opt-{}", lvl.wire_value()))
                .xsmall()
                .w_full()
                .child(inner)
                .on_click(move |_, _, cx| {
                    if !tc.is_empty() {
                        let _ = cc.service.workspace_set_reasoning_effort(&tc, lvl);
                        cc.notify(cx);
                    }
                });
            if sel { b.primary() } else { b.ghost() }
        });
        v_flex()
            .id("chat-effort-popover-body")
            .w((w.viewport_size().width - px(32.)).min(px(260.)))
            .gap_1()
            .child(UiSurface::heading_xs("Reasoning Effort"))
            .child(UiSurface::quiet(
                "Saved per conversation. Controls local thinking budget and cloud reasoning effort.",
                cx,
            ))
            .children(rows)
    })
}

fn render_composer_footer_bar(
    t: Option<&ConversationThread>,
    mcp_tok: u64,
    tight: bool,
    in_break: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let (ctx, eff) = (vc.ctx(), vc.route);
    let mname = Format::end_truncate(
        Format::pick(vc.model.is_empty(), "Select model", &vc.model),
        if tight { 14 } else { 24 },
    );
    let ctx_p = ctx.clone();
    let picker_group = route_by_id(eff).provider_group;
    let mpill = marked_btn(
        "chat-composer-model-pill",
        chat_route_brand_mark(eff, 12.0, cx),
        mname,
        false,
        false,
        move |_, w, cx| ctx_p.toggle_picker(picker_group, w, cx),
    )
    .tooltip("Choose local or cloud model");
    let draft = vc.chat_input.read(cx).value().to_string();
    let usage = t
        .map(|t| compute_context_usage_estimate(t, &vc.ws.local_models, &draft, mcp_tok))
        .unwrap_or_default();
    let pct = usage.percent_used();
    let (tone, fg) = if pct >= 95 {
        (NoticeTone::ErrorRed, cx.theme().danger)
    } else if pct >= 80 {
        (NoticeTone::SecurityOrange, cx.theme().warning)
    } else {
        (NoticeTone::InfoBlue, cx.theme().muted_foreground)
    };
    let ctx_d = ctx.clone();
    let meter = Button::new("chat-composer-context-meter")
        .xsmall()
        .ghost()
        .accessibility_label(usage.tooltip_text())
        .tooltip(usage.tooltip_text())
        .on_click(move |_, _, cx| ctx_d.ui_set(cx, |u| u.details_open = true))
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .w(px(28.))
                        .child(MeterCard::bar(u64::from(pct), tone, cx)),
                )
                .child(div().text_xs().text_color(fg).child(usage.pill_label())),
        );
    let left = UiSurface::row_wrap()
        .gap_1()
        .child(mpill)
        .child(UiSurface::quiet("·", cx))
        .child(render_reasoning_effort_popover(
            t,
            tight,
            vc.sess.locked || in_break,
            &ctx,
            cx,
        ));
    UiSurface::bar()
        .id("chat-composer-footer-bar")
        .justify_between()
        .pt_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(left)
        .child(meter)
}

fn dictation_banner(is_chat_dict: bool, ctx: &ChatCtx, cx: &App) -> Stateful<Div> {
    let stop = ctx.act(
        "chat-dictation-stop-btn",
        "Stop",
        Btn::Primary,
        move |c, w, cx| {
            let draft = c.service.voice_stop_dictation();
            finish_dictation(
                c,
                is_chat_dict.then_some(draft),
                false,
                "Dictation stopped; draft preserved.",
                w,
                cx,
            );
        },
    );
    let acts = h_flex()
        .flex_shrink_0()
        .gap_1()
        .child(stop)
        .when(is_chat_dict, |r| {
            r.child(ctx.act(
                "chat-dictation-cancel-btn",
                "Cancel",
                Btn::Ghost,
                |c, w, cx| {
                    let restored = c.service.voice_cancel_dictation();
                    finish_dictation(
                        c,
                        Some(restored),
                        true,
                        "Dictation cancelled; original draft restored.",
                        w,
                        cx,
                    );
                },
            ))
        });
    let msg = Format::pick(
        is_chat_dict,
        "Listening on this device — appending to your current draft.",
        "On-device dictation active in Local -> Voice (Chat draft untouched).",
    );
    banner(
        NoticeTone::InfoBlue,
        msg,
        None,
        Some(acts.into_any_element()),
        cx,
    )
    .id("chat-dictation-active-bar")
}

fn render_unified_composer(
    t: Option<&ConversationThread>,
    g: Option<&ProjectGrant>,
    tight: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let (ctx, mode) = (vc.ctx(), t.map_or(ChatMode::Ask, |t| t.mode));
    if let Some(scope) = t
        .and_then(|t| vc.saved_work.read(cx).protected_draft(&t.id, cx))
        .cloned()
    {
        let copy = ctx.btn(
            "chat-copy-protected",
            "Continue in a copy",
            Btn::Primary,
            !ctx.is_live_unlocked_normal(cx),
            move |c, w, cx| {
                if c.is_live_unlocked_normal(cx)
                    && c.saved_work.read(cx).protected_draft(&scope.thread_id, cx) == Some(&scope)
                {
                    let next = c.service.workspace_fork_thread(&scope.thread_id, None);
                    c.switch_thread(next.active_thread_id, w, cx);
                }
            },
        );
        return UiSurface::card("chat-unified-composer", cx).p_2().child(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::quiet(
                    "Draft unavailable. The original file is unchanged.",
                    cx,
                ))
                .child(copy),
        );
    }
    let target = t.and_then(|t| vc.saved_work.read(cx).attachment_target(t, cx));
    let par = vc.parent.read(cx);
    let in_break = par.is_any_break_ui_active(cx);
    let files_dis = par.session.read(cx).locked || in_break || target.is_none();
    let owned_gen = vc.ui.read(cx).dictation_generation;
    let is_chat_dict = matches!(vc.voice.dictation_state, DictationState::Listening { generation, .. } if owned_gen == Some(generation));
    let (is_any_dict, dict_ok, dictate) = (
        matches!(vc.voice.dictation_state, DictationState::Listening { .. }),
        vc.voice.live_mic_available,
        dictation_toggle(vc),
    );
    let dict_lbl = if is_chat_dict {
        "Stop Dictation"
    } else if dict_ok {
        "Dictate"
    } else if vc.voice.dictation_capability.os == "linux" {
        "Dictate (Unavailable on Linux)"
    } else {
        "Dictate (Unavailable)"
    };
    let dict_tip: SharedString = if is_chat_dict {
        "Stop on-device dictation and keep your draft".into()
    } else if dict_ok {
        "Dictate on this device (appends to your current draft)".into()
    } else {
        vc.voice
            .dictation_capability
            .unavailable_reason
            .clone()
            .unwrap_or_else(|| {
                "On-device dictation runtime is not bundled in this build yet.".into()
            })
            .into()
    };
    let mode_btn = |id: &'static str, lbl: &'static str, m: ChatMode| {
        ctx.choice(id, lbl, mode == m, move |c, _, cx| {
            let _ = c.service.workspace_set_mode(m);
            c.notify(cx);
        })
    };
    let (ctx_f, ctx_a) = (ctx.clone(), ctx.clone());
    let mcp = t
        .map(|t| vc.service.workspace_ask_mcp_tools(&t.id))
        .unwrap_or_default();
    let att_b = compact_icon_btn(
        (
            "chat-composer-attach-btn",
            "+ Attach",
            LucideIcon::Paperclip,
            "Attach a file to this chat".into(),
        ),
        (tight, files_dis, false),
        move |_, w, cx| {
            if let Some((s, r)) = target.clone() {
                attach_local_file(&ctx_a, s, r, w, cx);
            }
        },
    );
    let fld_b = compact_icon_btn(
        (
            "chat-composer-folder-btn",
            "Folder",
            LucideIcon::Folder,
            "Choose a folder".into(),
        ),
        (tight, false, false),
        move |_, _, cx| ctx_f.ui_set(cx, |u| u.s.folder_picker_open = !u.s.folder_picker_open),
    );
    let dic_b = compact_icon_btn(
        (
            "chat-composer-dictate-btn",
            dict_lbl,
            if is_chat_dict {
                LucideIcon::Square
            } else {
                LucideIcon::Mic
            },
            dict_tip,
        ),
        (
            tight,
            (!dict_ok || is_any_dict) && !is_chat_dict,
            is_chat_dict,
        ),
        move |_, w, cx| dictate(w, cx),
    );
    let mut row = h_flex()
        .gap(px(if tight { 2. } else { 4. }))
        .items_center()
        .flex_wrap()
        .child(att_b)
        .child(mode_btn("chat-mode-ask", "Ask", ChatMode::Ask))
        .child(mode_btn("chat-mode-agent", "Agent", ChatMode::Agent))
        .child(fld_b)
        .child(render_shield_mcp_popover(t, &mcp, tight, vc, cx))
        .child(dic_b);
    if let Some(g) = g.filter(|g| !g.revoked) {
        let gid = g.id.clone();
        row = row.child(ctx.svc_act(
            "chat-composer-revoke-grant",
            format!("{} ×", Format::end_truncate(&g.name, 18)),
            Btn::Ghost,
            move |s| s.workspace_revoke_grant(&gid),
        ));
    }
    let editor = if in_break {
        UiSurface::inset_text("Composer disabled in preview mode.", true, cx).into_any_element()
    } else {
        vc.saved_work.clone().into_any_element()
    };
    UiSurface::card("chat-unified-composer", cx)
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
        .child(UiSurface::bar().justify_between().child(row))
        .when(is_any_dict, |c| {
            c.child(dictation_banner(is_chat_dict, &ctx, cx))
        })
        .when_some(
            t.and_then(|t| render_boundless_composer_bar(t, mode, tight, in_break, vc, cx)),
            |c, b| c.child(b),
        )
        .child(editor)
        .child(render_composer_footer_bar(
            t,
            mcp.schema_tokens,
            tight,
            in_break,
            vc,
            cx,
        ))
}

fn toast_boundless_grant(
    ctx: &ChatCtx,
    res: Result<
        cloak_desktop_service::BoundlessSessionSnapshot,
        cloak_desktop_service::ServiceError,
    >,
    prefix: &str,
    cx: &mut App,
) {
    let msg = match res {
        Ok(s) => format!(
            "Authorized {prefix}1h {} session ({}).",
            s.rail.short_label(),
            s.budget_micro_usd
                .map(format_micro_usd)
                .unwrap_or_else(|| "Spend Guard".into())
        ),
        Err(e) => e.to_string(),
    };
    ctx.toast(msg, cx);
}

fn render_boundless_composer_bar(
    t: &ConversationThread,
    mode: ChatMode,
    tight: bool,
    in_break: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<AnyElement> {
    let rail = BoundlessRailKind::from_route_id(vc.route)?;
    let (ctx, bs) = (vc.ctx(), vc.service.boundless_snapshot());
    let locked = vc.sess.locked || in_break || vc.sess.offline_session_enforced;
    let mode_lbl = Format::pick(mode == ChatMode::Agent, "Nanocode", "Chat");
    if rail == BoundlessRailKind::ApiKey {
        let msg = if bs.api_key_ready {
            if bs.spend_guard_enabled {
                format!(
                    "API key · {mode_lbl} · {} per request",
                    format_micro_usd(bs.per_call_cap_micro_usd)
                )
            } else {
                format!("API key · {mode_lbl} · Spend Guard off")
            }
        } else {
            "Add a Boundless API key.".into()
        };
        let btn = ctx
            .nav_btn(
                "chat-boundless-open-cloud-key",
                "Cloud → Boundless",
                Dest::Cloud {
                    sub: CloudSubRoute::Boundless,
                },
            )
            .into_any_element();
        let tone = if bs.api_key_ready {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::InfoBlue
        };
        return Some(
            banner(tone, msg, None, Some(btn), cx)
                .id("chat-boundless-composer-bar")
                .into_any_element(),
        );
    }
    if let Some(act) = bs.active_session.as_ref().filter(|s| s.rail == rail) {
        let mins = (act.remaining_secs / 60).max(1);
        let budget = match (act.remaining_micro_usd, act.budget_micro_usd) {
            (Some(r), Some(tot)) => {
                format!("{} / {} left", format_micro_usd(r), format_micro_usd(tot))
            }
            _ => "Spend Guard cap".into(),
        };
        let stop = ctx
            .act(
                "chat-boundless-stop-session",
                "Stop",
                Btn::Danger,
                |c, _, cx| {
                    c.service
                        .revoke_boundless_session("Stopped from Chat composer");
                    c.toast("Stopped active 1-hour Boundless session.", cx);
                },
            )
            .into_any_element();
        let title = format!(
            "{} 1h session · {budget} · ~{mins}m · {}",
            rail.short_label(),
            act.scope.label()
        );
        return Some(
            banner(NoticeTone::LiveGreen, title, None, Some(stop), cx)
                .id("chat-boundless-composer-bar")
                .into_any_element(),
        );
    }
    let cap_inp = vc.ui.read(cx).boundless_cap_input.clone();
    let raw = cap_inp.read(cx).value().to_string();
    let valid = (!raw.trim().is_empty()).then(|| {
        parse_usd_micros_checked(&raw).and_then(|m| {
            validate_boundless_session_budget(rail, m, 0, bs.max_session_budget_micro_usd)
        })
    });
    let scope = if mode == ChatMode::Agent {
        BoundlessSessionScopeKind::NanocodeAgent {
            thread_id: Some(t.id.clone()),
            project_grant_id: t.project_grant_id.clone(),
        }
    } else {
        BoundlessSessionScopeKind::AllBoundless
    };
    let wallet_ok = match rail {
        BoundlessRailKind::Tempo => bs.tempo_wallet_ready,
        BoundlessRailKind::BaseX402 => bs.base_wallet_ready,
        BoundlessRailKind::ApiKey => true,
    };
    let presets: Vec<_> = rail
        .presets_micro_usd()
        .iter()
        .copied()
        .map(|cap| {
            let (over, sc) = (
                bs.max_session_budget_micro_usd.is_some_and(|m| cap > m),
                scope.clone(),
            );
            ctx.btn(
                format!("chat-boundless-preset-{cap}"),
                format_micro_usd(cap),
                Btn::Ghost,
                locked || !wallet_ok || over,
                move |c, _, cx| {
                    toast_boundless_grant(
                        c,
                        c.service.grant_boundless_session(
                            rail,
                            sc.clone(),
                            String::new(),
                            Some(cap),
                            None,
                        ),
                        "",
                        cx,
                    );
                },
            )
        })
        .collect();
    let inp_s = cap_inp.clone();
    let auth = ctx.btn(
        "chat-boundless-authorize-custom",
        "Authorize 1h",
        Btn::Primary,
        locked || !wallet_ok || !matches!(valid, Some(Ok(_))),
        move |c, w, cx| {
            let raw = inp_s.read(cx).value().to_string();
            let res = c.service.grant_boundless_session(
                rail,
                scope.clone(),
                String::new(),
                None,
                Some(&raw),
            );
            if res.is_ok() {
                inp_s.update(cx, |i, cx| i.set_value(String::new(), w, cx));
            }
            toast_boundless_grant(c, res, "custom ", cx);
        },
    );
    let controls = UiSurface::row_wrap()
        .gap_1()
        .items_center()
        .children(presets)
        .child(
            div().w(px(if tight { 128. } else { 156. })).child(
                Input::new(&cap_inp)
                    .id("chat-boundless-custom-cap")
                    .xsmall()
                    .w_full(),
            ),
        )
        .child(auth);
    let hint = if !wallet_ok {
        format!(
            "Create/fund your Boundless {} wallet in Cloud → Boundless first.",
            rail.short_label()
        )
    } else if let Some(Err(e)) = &valid {
        e.clone()
    } else if bs.spend_guard_enabled {
        format!(
            "{} · {mode_lbl} · 1 hour · {} per request",
            rail.short_label(),
            format_micro_usd(bs.per_call_cap_micro_usd)
        )
    } else {
        format!(
            "{} · {mode_lbl} · 1 hour · Spend Guard off",
            rail.short_label()
        )
    };
    let manage = ctx.nav_btn(
        "chat-boundless-manage-link",
        "Manage",
        Dest::Cloud {
            sub: CloudSubRoute::Boundless,
        },
    );
    Some(
        inset_box(cx)
            .id("chat-boundless-composer-bar")
            .px_2p5()
            .py_1p5()
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::quiet(hint, cx))
                    .child(manage),
            )
            .child(controls)
            .into_any_element(),
    )
}
