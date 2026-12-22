//! Window-scoped Chat & Agent UI entity state, generation tokens, and shared transcript/ctx helpers.

use super::project_rail::ProjectRailEntry;
use super::saved_work::SavedWork;
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::voice::VoiceDomainSnapshot;
use cloak_desktop_service::domains::workspace_agent::{
    WorkTraceStepKind, WorkTraceSummary, WorkTraceVerdict, format_step_duration_ms,
};
use cloak_desktop_service::{
    AgentRunState, ConversationThread, DesktopService, SaveAckScope, StagedPatch,
    WorkspaceAgentSnapshot, WorkspaceMessage,
};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{
    BrandMark, Btn, Format, InputCap, LucideIcon, NoticeTone, PostureBanner, StatusPill,
    ThemeTokens, UiSurface, WindowStore,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{DiffFile, DiffMode, DiffState},
    h_flex,
    input::{InputState, TextareaState},
    live_region::LiveRegion,
    message_scroller::{MessageScroller, MessageScrollerState},
    text::{SelectionFormat, TextView},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
struct ChatPref {
    sb_open: bool,
    rail_open: bool,
    narrow_320: bool,
    importing: bool,
    import_gen: u64,
    import_svc_gen: u64,
}
impl Default for ChatPref {
    fn default() -> Self {
        Self {
            sb_open: true,
            rail_open: false,
            narrow_320: false,
            importing: false,
            import_gen: 0,
            import_svc_gen: 0,
        }
    }
}

cloak_ui_kit::impl_window_store_global!(tuple ChatPrefGlobal, ChatPref);

fn pref_mut<'a>(wid: &str, w: &mut Window, cx: &'a mut App) -> &'a mut ChatPref {
    WindowStore::ensure_eviction::<ChatPref, ChatPrefGlobal>(wid, w, cx);
    cx.default_global::<ChatPrefGlobal>().0.entry_mut(wid)
}
fn read_pref(wid: &str, cx: &App) -> Option<ChatPref> {
    cx.try_global::<ChatPrefGlobal>().map(|g| g.0.read_for(wid))
}

pub(crate) fn load_pane_prefs(wid: &str, w: &mut Window, cx: &mut App) -> (bool, bool) {
    WindowStore::ensure_eviction::<ChatPref, ChatPrefGlobal>(wid, w, cx);
    read_pref(wid, cx).map_or((true, false), |p| (p.sb_open, p.rail_open))
}
pub(crate) fn set_pane_open(wid: &str, rail: bool, open: bool, w: &mut Window, cx: &mut App) {
    let p = pref_mut(wid, w, cx);
    if rail {
        p.rail_open = open;
    } else {
        p.sb_open = open;
    }
}
pub(crate) fn is_chat_narrow_320(wid: &str, cx: &App) -> bool {
    cloak_ui_kit::SHOW_BREAK_UI && read_pref(wid, cx).is_some_and(|p| p.narrow_320)
}
pub(crate) fn toggle_chat_narrow_320(wid: &str, w: &mut Window, cx: &mut App) {
    if cloak_ui_kit::SHOW_BREAK_UI {
        let p = pref_mut(wid, w, cx);
        p.narrow_320 = !p.narrow_320;
    }
}
pub(crate) fn is_chat_model_importing(wid: &str, locked: bool, svc_gen: u64, cx: &App) -> bool {
    !locked && read_pref(wid, cx).is_some_and(|p| p.importing && p.import_svc_gen == svc_gen)
}
pub(crate) fn begin_chat_model_import(
    wid: &str,
    svc_gen: u64,
    w: &mut Window,
    cx: &mut App,
) -> Option<u64> {
    let e = pref_mut(wid, w, cx);
    if e.importing && e.import_svc_gen == svc_gen {
        return None;
    }
    e.import_gen = e.import_gen.saturating_add(1).max(1);
    e.import_svc_gen = svc_gen;
    e.importing = true;
    Some(e.import_gen)
}
pub(crate) fn finish_chat_model_import(wid: &str, import_gen: u64, cx: &mut App) {
    if cx.has_global::<ChatPrefGlobal>() {
        cx.update_global::<ChatPrefGlobal, _>(|g, _| {
            if let Some(e) = g.0.windows.get_mut(wid)
                && e.import_gen == import_gen
            {
                e.importing = false;
            }
        });
    }
}

pub(crate) fn inset_box(cx: &App) -> Div {
    let t = ThemeTokens::of(cx);
    v_flex()
        .w_full()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(t.canvas)
        .border_1()
        .border_color(t.border_subtle)
}
pub(crate) fn info_box(title: impl Into<SharedString>, lines: &[String], cx: &App) -> Div {
    inset_box(cx)
        .child(UiSurface::heading_xs(title))
        .children(lines.iter().map(|l| UiSurface::quiet(l.clone(), cx)))
}
pub(crate) fn meta_chip(text: impl Into<SharedString>, fg: Hsla, cx: &App) -> Div {
    div()
        .px_1p5()
        .py_0p5()
        .rounded(px(ThemeTokens::RADIUS_INPUT))
        .bg(cx.theme().secondary)
        .text_xs()
        .text_color(fg)
        .child(text.into())
}
pub(crate) fn h_between(gap_px: f32) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(px(gap_px))
}
pub(crate) fn sr_live(id: &'static str, text: impl Into<SharedString>) -> AnyElement {
    LiveRegion::new(id, text.into())
        .absolute()
        .size_0()
        .overflow_hidden()
        .into_any_element()
}
pub(crate) fn banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: Option<String>,
    act: Option<AnyElement>,
    cx: &App,
) -> Div {
    PostureBanner::new(tone, title)
        .maybe_body(body.map(Into::into))
        .maybe_action(act)
        .render(cx)
}

pub(crate) fn marked_btn(
    id: impl Into<ElementId>,
    mark: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let lbl: SharedString = label.into();
    let txt = div()
        .text_xs()
        .when(active, |d| d.font_semibold())
        .child(lbl.clone());
    let b = Button::new(id)
        .xsmall()
        .disabled(disabled)
        .accessibility_label(lbl)
        .on_click(on_click)
        .child(h_flex().items_center().gap_1p5().child(mark).child(txt));
    if active { b.primary() } else { b.ghost() }
}

pub(crate) fn chat_activity_label(state: &AgentRunState, applying: &str) -> Option<String> {
    match state {
        AgentRunState::Running { activity, .. } => Some(activity.clone()),
        AgentRunState::Preparing => Some("Preparing model and permissions".into()),
        AgentRunState::Applying => Some(applying.into()),
        AgentRunState::Stopping => Some("Stopping cleanly...".into()),
        _ => None,
    }
}

pub(crate) fn render_running_activity_bar(
    id: impl Into<ElementId>,
    activity: String,
    cx: &App,
) -> Stateful<Div> {
    let t = ThemeTokens::of(cx);
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .gap_2()
        .items_center()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(t.card_surface)
        .border_1()
        .border_color(NoticeTone::InfoBlue.subtle_border(cx))
        .child(StatusPill::dot(NoticeTone::InfoBlue, 6.0, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_medium()
                .text_color(t.fg)
                .child(activity),
        )
}

type LinkHoverCallback = Arc<dyn Fn(Option<&SharedString>, &mut Window, &mut App) + Send + Sync>;

#[derive(Clone)]
pub(crate) struct MessageLinks {
    pub service: DesktopService,
    pub window_id: String,
    pub hover: LinkHoverCallback,
}

fn render_message_text(
    prefix: &str,
    msg: &WorkspaceMessage,
    links: MessageLinks,
    cx: &App,
) -> AnyElement {
    let mid = msg.id;
    let content = SharedString::from(&msg.content);
    if msg.streaming {
        let sel = SelectableText::new(format!("{prefix}-msg-selectable-{mid}"), content)
            .document_order(mid);
        return div()
            .w_full()
            .min_w_0()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(sel)
            .into_any_element();
    }

    // Never fetch a URL or local file just because it appeared in the transcript.
    TextView::markdown(format!("{prefix}-msg-md-{mid}"), content)
        .w_full()
        .min_w_0()
        .selectable(true)
        .selection_format(SelectionFormat::SourceAcrossStyles)
        .image_source(|_| "icons/image-off.svg".into())
        .link(|link, _| {
            let url =
                cloak_core::integration_kit::IntegrationHttp::validate_https_url(&link.url, false)
                    .ok()?;
            let mut link = link.clone();
            link.url = url.to_string().into();
            Some(link)
        })
        .on_link_hover(move |href, w, cx| (links.hover)(href, w, cx))
        .on_link_click(move |href, _, w, cx| {
            crate::spheres::shared_integration::open_external_url_confirm_dialog(
                &links.service,
                links.window_id.clone(),
                "chat-link",
                href.to_string(),
                w,
                cx,
            );
        })
        .code_block_actions(move |block, _, _| {
            let start = block.span.as_ref().map_or(0, |s| s.start);
            cloak_ui_kit::CopySecretButton::plain(
                format!("copy-code-{mid}-{start}"),
                "Copy code",
                "Copy code",
                block.code().to_string(),
                false,
            )
        })
        .into_any_element()
}

fn step_visual(v: WorkTraceVerdict, k: WorkTraceStepKind, cx: &App) -> (LucideIcon, Hsla) {
    let t = cx.theme();
    match v {
        WorkTraceVerdict::Masked => (LucideIcon::ShieldCheck, t.primary),
        WorkTraceVerdict::Staged => (LucideIcon::GitBranch, t.primary),
        WorkTraceVerdict::Blocked => (LucideIcon::MessageSquareWarning, t.warning),
        WorkTraceVerdict::Allowed | WorkTraceVerdict::Approved => (
            match k {
                WorkTraceStepKind::Route => LucideIcon::Shield,
                WorkTraceStepKind::Onefold => LucideIcon::SlidersHorizontal,
                WorkTraceStepKind::McpTool => LucideIcon::Plug,
                WorkTraceStepKind::Nanocode => LucideIcon::CircleCheck,
                WorkTraceStepKind::Skycloak => LucideIcon::Monitor,
                WorkTraceStepKind::Decode => LucideIcon::Cpu,
            },
            t.muted_foreground,
        ),
    }
}

pub(crate) fn render_work_trace_section(
    prefix: &str,
    mid: u64,
    trace: &WorkTraceSummary,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let chev = if expanded {
        LucideIcon::ChevronDown
    } else {
        LucideIcon::ChevronRight
    };
    let steps = Format::plural(trace.steps.len(), "step", "steps");
    let tid = format!("{prefix}-work-trace-toggle-{mid}");
    let t = cx.theme();
    let tnum = ThemeTokens::tabular_nums();
    let row = h_flex()
        .items_center()
        .gap_1()
        .child(BrandMark::icon(chev, 12.).text_color(t.muted_foreground))
        .child(
            UiSurface::quiet(trace.header_label(), cx)
                .font_medium()
                .font_features(tnum.clone()),
        )
        .child(UiSurface::quiet(format!("· {steps}"), cx).font_features(tnum.clone()));
    let trig = Button::new(tid.clone())
        .xsmall()
        .ghost()
        .accessibility_id(tid)
        .accessibility_label(format!("{}, {steps}", trace.header_label()))
        .on_click(on_toggle)
        .child(row);
    let mut wrap = v_flex()
        .id(format!("{prefix}-work-trace-{mid}"))
        .w_full()
        .min_w_0()
        .gap_1()
        .child(h_flex().w_full().min_w_0().child(trig));
    if expanded {
        let rows = trace.steps.iter().enumerate().map(|(ix, st)| {
            let (ic, acc) = step_visual(st.verdict, st.kind, cx);
            let left = h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .child(BrandMark::icon(ic, 12.).text_color(acc))
                .child(meta_chip(st.kind.label(), t.muted_foreground, cx))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(t.foreground)
                        .child(st.tool_name.clone()),
                )
                .child(
                    UiSurface::quiet(Format::middle_truncate(&st.summary, 46), cx)
                        .flex_1()
                        .min_w_0(),
                );
            let mut right = h_flex().flex_shrink_0().items_center().gap_1p5();
            if let Some(d) = format_step_duration_ms(st.elapsed_ms) {
                right = right.child(UiSurface::quiet(d, cx).font_features(tnum.clone()));
            }
            right = right.child(meta_chip(st.verdict.label(), acc, cx));
            if st.redaction_count > 0 {
                right = right.child(
                    meta_chip(format!("{} scrubbed", st.redaction_count), t.primary, cx)
                        .font_medium()
                        .font_features(tnum.clone()),
                );
            }
            UiSurface::bar()
                .id(format!("{prefix}-work-trace-step-{mid}-{ix}"))
                .justify_between()
                .child(left)
                .child(right)
        });
        wrap = wrap.child(
            inset_box(cx)
                .id(format!("{prefix}-work-trace-steps-{mid}"))
                .children(rows),
        );
    }
    wrap.into_any_element()
}

pub(super) fn sent_files(
    t: &ConversationThread,
    msg: &WorkspaceMessage,
    cx: &App,
) -> Option<AnyElement> {
    if msg.role != "user" {
        return None;
    }
    let mut lines = Vec::new();
    let files = t.sent_attachment_names(msg.id);
    if !files.is_empty() {
        lines.push(format!("Attached · {}", files.join(" · ")));
    }
    if let Some(r) = t.earlier_tool_review(msg.id) {
        lines.push(format!("Needs review · {r}"));
    }
    (!lines.is_empty()).then(|| {
        UiSurface::quiet(lines.join("\n"), cx)
            .w_full()
            .into_any_element()
    })
}

pub(crate) fn render_message_card(
    prefix: &str,
    msg: &WorkspaceMessage,
    plain: bool,
    actions: Option<AnyElement>,
    details: Option<AnyElement>,
    links: MessageLinks,
    cx: &App,
) -> AnyElement {
    let (mid, is_user, t) = (msg.id, msg.role == "user", ThemeTokens::of(cx));
    let (who, bg, sfx) = if is_user {
        ("You", t.card_surface, "")
    } else {
        (
            "Cloak",
            t.canvas,
            super::completion_status_suffix(msg.completion_status),
        )
    };
    let mut label = format!("{who} · {}", msg.mode.label());
    if !msg.created_at.is_empty() {
        label.push_str(" · ");
        label.push_str(&msg.created_at);
    }
    label.push_str(sfx);
    let head = UiSurface::quiet(label, cx)
        .font_semibold()
        .font_features(ThemeTokens::tabular_nums());
    let hdr = match actions {
        Some(a) => h_between(8.).child(head).child(a).into_any_element(),
        None => head.into_any_element(),
    };
    let body = if plain {
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .child(SharedString::from(&msg.content))
            .into_any_element()
    } else {
        render_message_text(prefix, msg, links, cx)
    };
    let mut card = UiSurface::rounded(format!("{prefix}-msg-{mid}"), cx)
        .p_2p5()
        .gap_1()
        .bg(bg)
        .child(hdr)
        .children(details)
        .child(body);
    if !msg.citations.is_empty() {
        let cites = msg.citations.iter().map(|c| {
            meta_chip(Format::middle_truncate(c, 34), t.muted_fg, cx)
                .border_1()
                .border_color(t.border_subtle)
        });
        card = card.child(UiSurface::row_wrap().w_full().gap_1().children(cites));
    }
    card.into_any_element()
}

pub(crate) fn render_message_scroller(
    id: &'static str,
    st: Entity<MessageScrollerState>,
    f: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> MessageScroller {
    MessageScroller::new(id, st, f).flex_1().min_h_0()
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
    pub fn ui_set(&self, cx: &mut App, f: impl FnOnce(&mut ChatUiState)) {
        self.ui.update(cx, |u, cx| {
            f(u);
            cx.notify();
        });
    }
    pub fn toast(&self, msg: impl Into<String>, cx: &mut App) {
        let m = msg.into();
        self.ui_set(cx, |u| _ = u.bump_gen_and_toast(m));
        self.notify(cx);
    }
    pub fn toast_result<T, E: std::fmt::Display>(
        &self,
        res: Result<T, E>,
        ok: Option<&str>,
        cx: &mut App,
    ) {
        match res {
            Ok(_) => {
                if let Some(m) = ok {
                    self.toast(m, cx);
                } else {
                    self.notify(cx);
                }
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }
    pub fn navigate(&self, d: CloakDestination, w: &mut Window, cx: &mut App) {
        self.parent
            .update(cx, |ws, cx| _ = ws.navigate_destination(d, w, cx));
    }
    pub fn deep_link(&self, link: &str, w: &mut Window, cx: &mut App) {
        self.parent
            .update(cx, |ws, cx| _ = ws.apply_deep_link(link, w, cx));
    }
    pub fn toggle_picker(&self, group: &'static str, w: &mut Window, cx: &mut App) {
        let open = !self.ui.read(cx).s.picker_open;
        let load = open.then(|| {
            self.service.workspace_refresh_local_models_async();
            let dir = self.service.data_dir();
            let ui = self.ui.downgrade();
            cx.spawn(async move |cx| {
                use cloak_desktop_service::domains::workspace_agent::catalog::cached_pearl_models;
                let models = cx
                    .background_executor()
                    .spawn(async move { cached_pearl_models(&dir) })
                    .await;
                let _ = ui.update(cx, |u, cx| {
                    if u.s.picker_open {
                        u.s.picker_pearl = models;
                        cx.notify();
                    }
                });
            })
        });
        self.ui.update(cx, |u, cx| {
            u.picker_group = group;
            u.picker_search_input
                .update(cx, |s, cx| s.set_value("", w, cx));
            u.s.picker_load = load;
            u.s.picker_pearl = None;
            u.s.picker_open = open;
            u.s.show_model_catalog = false;
            u.s.compact_controls_open = false;
            cx.notify();
        });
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
                    CloakDestination::Chat {
                        item_id: (!prev_id.is_empty()).then_some(prev_id),
                    },
                    CloakDestination::Chat {
                        item_id: Some(next_id.clone()),
                    },
                    cx,
                );
            }
            ws.bind_chat_thread(&next_id, w, cx);
        });
        self.notify(cx);
    }
    pub fn pick_route(&self, r: &str, mid: &str, name: &str, cloud: bool, cx: &mut App) {
        let _ = self
            .service
            .workspace_request_route_change_with_id(r, Some(mid), name, cloud);
        self.ui_set(cx, |u| u.s.picker_open = false);
        self.notify(cx);
    }
    pub fn btn(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        k: Btn,
        dis: bool,
        f: impl Fn(&ChatCtx, &mut Window, &mut App) + 'static,
    ) -> Button {
        let c = self.clone();
        Btn::of(id, lbl, k, dis, move |_, w, cx| f(&c, w, cx))
    }
    pub fn act(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        k: Btn,
        f: impl Fn(&ChatCtx, &mut Window, &mut App) + 'static,
    ) -> Button {
        self.btn(id, lbl, k, false, f)
    }
    pub fn choice(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        on: bool,
        f: impl Fn(&ChatCtx, &mut Window, &mut App) + 'static,
    ) -> Button {
        self.act(id, lbl, Btn::active_kind(on), f)
    }
    pub fn ui_act(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        k: Btn,
        f: impl Fn(&mut ChatUiState) + 'static,
    ) -> Button {
        self.act(id, lbl, k, move |c, _, cx| c.ui_set(cx, |u| f(u)))
    }
    pub fn svc_act<R: 'static>(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        k: Btn,
        f: impl Fn(&DesktopService) -> R + 'static,
    ) -> Button {
        self.act(id, lbl, k, move |c, _, cx| {
            f(&c.service);
            c.notify(cx);
        })
    }
    pub fn nav_btn(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        d: CloakDestination,
    ) -> Button {
        self.act(id, lbl, Btn::Ghost, move |c, w, cx| {
            c.navigate(d.clone(), w, cx)
        })
    }
    pub fn nav_tip(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        d: CloakDestination,
        tip: &'static str,
    ) -> Button {
        self.nav_btn(id, lbl, d).tooltip(tip)
    }

    pub fn prompt_path(
        &self,
        opts: PathPromptOptions,
        w: &mut Window,
        cx: &mut App,
        on_pick: impl FnOnce(PathBuf, &ChatCtx, &mut Window, &mut App) + 'static,
    ) {
        let par = self.parent.read(cx);
        if par.session.read(cx).locked || par.is_any_break_ui_active(cx) {
            return;
        }
        let cap_gen = self.service.snapshot().ok().map(|s| s.service_generation);
        let rx = cx.prompt_for_paths(opts);
        let ctx = self.clone();
        w.spawn(cx, async move |cx| {
            let result = rx.await;
            let _ = cx.update(|w, cx| {
                let p = ctx.parent.read(cx);
                let ok = !p.session.read(cx).locked
                    && !p.is_any_break_ui_active(cx)
                    && ctx
                        .service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && Some(s.service_generation) == cap_gen);
                if !ok {
                    return;
                }
                match result {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            on_pick(path, &ctx, w, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => ctx.toast("Couldn’t open the file picker.", cx),
                }
            });
        })
        .detach();
    }

    pub fn prompt_path_into_input(
        &self,
        opts: PathPromptOptions,
        inp: Entity<InputState>,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.prompt_path(opts, w, cx, move |path, ctx, w, cx| {
            inp.update(cx, |s, cx| {
                s.set_value(path.to_string_lossy().into_owned(), w, cx)
            });
            ctx.notify(cx);
        });
    }

    pub fn attach_file_path(
        &self,
        (scope, rev): (SaveAckScope, u64),
        (path, filename): (PathBuf, String),
        ok_msg: Option<&'static str>,
        w: &mut Window,
        cx: &mut App,
    ) {
        let max_b = cloak_desktop_service::domains::workspace_agent::MAX_CHAT_ATTACHMENT_BYTES;
        let cap_gen = self.service.snapshot().ok().map(|s| s.service_generation);
        let ctx = self.clone();
        let bg = cx.background_executor().spawn(async move {
            cloak_core::storage::read_bounded_regular_file_if_present(&path, max_b, "attachment")
        });
        w.spawn(cx, async move |cx| {
            let out = bg.await;
            let _ = cx.update(|_, cx| {
                let p = ctx.parent.read(cx);
                let ok = !p.session.read(cx).locked
                    && !p.is_any_break_ui_active(cx)
                    && ctx.service.snapshot().is_ok_and(|s| {
                        !s.locked
                            && Some(s.service_generation) == cap_gen
                            && s.service_generation == scope.service_gen
                    });
                if !ok {
                    return;
                }
                let res = match out {
                    Ok(Some(b)) => ctx
                        .service
                        .workspace_attach_bytes_to_thread_scoped(&scope, rev, &filename, &b)
                        .map(|_| ()),
                    Ok(None) => Err("Selected file is no longer present.".into()),
                    Err(e) => Err(format!("Could not read file: {e}")),
                };
                ctx.toast_result(res, ok_msg, cx);
            });
        })
        .detach();
    }
}

pub(crate) struct ChatViewCtx<'a> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompactPane {
    Threads,
    Project,
    Details,
    Controls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsTab {
    #[default]
    Summary,
    Preferences,
    ToolsAndCloud,
    StorageAndGuest,
}
impl DetailsTab {
    pub const ALL: &'static [(Self, &'static str)] = &[
        (Self::Summary, "Summary"),
        (Self::Preferences, "Preferences"),
        (Self::ToolsAndCloud, "Tools & Cloud"),
        (Self::StorageAndGuest, "Storage & Guest"),
    ];
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum TranscriptPosition {
    #[default]
    Latest,
    Reading {
        message_id: Option<u64>,
        top: ListOffset,
    },
}

pub(super) struct TranscriptScroller {
    pub state: Entity<MessageScrollerState>,
    ids: Vec<u64>,
    tail: Option<(usize, bool)>,
}
impl TranscriptScroller {
    pub fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|cx| MessageScrollerState::new(0, cx)),
            ids: Vec::new(),
            tail: None,
        }
    }
    pub fn position(&self, cx: &App) -> TranscriptPosition {
        let sc = self.state.read(cx);
        if sc.is_following_tail() {
            return TranscriptPosition::Latest;
        }
        let top = sc.logical_scroll_top();
        TranscriptPosition::Reading {
            message_id: self.ids.get(top.item_ix).copied(),
            top,
        }
    }
    pub fn sync(
        &mut self,
        msgs: &[WorkspaceMessage],
        count: usize,
        restore: Option<TranscriptPosition>,
        cx: &mut App,
    ) {
        let prev = self.state.read(cx).item_count();
        let pos = restore.unwrap_or_else(|| self.position(cx));
        let moved = match pos {
            TranscriptPosition::Reading {
                message_id: Some(id),
                top,
            } => msgs.get(top.item_ix).map(|m| m.id) != Some(id),
            _ => false,
        };
        let tail = msgs.last().map(|m| (m.content.len(), m.streaming));
        let resized = std::mem::replace(&mut self.tail, tail) != tail;
        let replaced =
            self.ids.last().copied() != msgs.get(..prev).and_then(|r| r.last()).map(|m| m.id);
        if restore.is_some() || moved || count < prev || replaced {
            self.ids.clear();
            self.ids.extend(msgs.iter().map(|m| m.id));
            self.state.update(cx, |sc, cx| {
                sc.reset(count, cx);
                if let TranscriptPosition::Reading { message_id, top } = pos {
                    let off = match message_id {
                        Some(id) if moved => self
                            .ids
                            .iter()
                            .position(|&m| m == id)
                            .map(|item_ix| ListOffset { item_ix, ..top })
                            .unwrap_or_default(),
                        _ => top,
                    };
                    sc.scroll_to_offset(off, cx);
                }
            });
        } else if count > prev {
            self.ids.extend(msgs.iter().skip(prev).map(|m| m.id));
            self.state.update(cx, |sc, cx| sc.append(count - prev, cx));
        } else if resized && count > 0 {
            self.state
                .update(cx, |sc, cx| sc.remeasure_items(count - 1..count, cx));
        }
    }
}

#[derive(Default)]
pub(crate) struct SearchCache {
    pub query: String,
    pub revision: u64,
    pub live_draft: String,
    pub active_thread_id: String,
    pub active_popped_out: bool,
    pub matched_ids: Option<BTreeSet<String>>,
    pub seq: u64,
}
#[derive(Default)]
pub(crate) struct ProjectRailCache {
    pub key: Option<(String, u64, PathBuf)>,
    pub scan_gen: u64,
    pub entries: Vec<ProjectRailEntry>,
    pub truncated: bool,
    pub scanning: bool,
    pub error: Option<String>,
}
#[derive(Default)]
pub(crate) struct ChatSessionUi {
    pub(super) scroller_thread_key: String,
    pub(super) saved_scroll_tops: BTreeMap<String, TranscriptPosition>,
    pub diff_cache_key: Option<(String, String)>,
    pub show_exact_diff: bool,
    pub before_after_path: Option<String>,
    pub renaming_thread_id: Option<String>,
    pub folder_picker_open: bool,
    pub compact_controls_open: bool,
    pub picker_open: bool,
    picker_load: Option<Task<()>>,
    pub picker_pearl: Option<Arc<[cloak_core::pearl::PearlModelRecord]>>,
    pub picker_compare_open: bool,
    pub picker_compare: Vec<(String, String)>,
    pub show_model_catalog: bool,
    pub show_model_import: bool,
    pub show_model_source: bool,
    pub model_import_gen: u64,
    pub model_import_session_sub: Option<Subscription>,
    pub expanded_work_traces: BTreeSet<(String, u64)>,
    pub status_toast: Option<(u64, String)>,
    pub last_synced_dictated_draft: String,
    pub last_playback_error: Option<String>,
    pub hovered_link: Option<SharedString>,
}

impl ChatSessionUi {
    pub fn toggle_picker_compare(
        &mut self,
        route_id: &str,
        model_id: &str,
        live: &[(String, String)],
    ) {
        if let Some(pos) = self
            .picker_compare
            .iter()
            .position(|(r, m)| r.as_str() == route_id && m.as_str() == model_id)
        {
            self.picker_compare.remove(pos);
            return;
        }
        self.picker_compare.retain(|k| live.iter().any(|l| l == k));
        if self.picker_compare.len() >= 2 {
            self.picker_compare.remove(0);
        }
        self.picker_compare
            .push((route_id.to_owned(), model_id.to_owned()));
        self.picker_compare_open = true;
    }
}

pub(crate) struct ChatUiState {
    pub(super) scroller: TranscriptScroller,
    pub diff_state: Entity<DiffState>,
    pub diff_mode: DiffMode,
    pub diff_soft_wrap: bool,
    pub search_input: Entity<InputState>,
    pub picker_search_input: Entity<InputState>,
    pub search: SearchCache,
    pub rename_input: Entity<InputState>,
    pub folder_input: Entity<InputState>,
    pub excerpt_input: Entity<InputState>,
    pub model_import_input: Entity<InputState>,
    pub boundless_cap_input: Entity<InputState>,
    pub sidebar_open: bool,
    pub project_rail_open: bool,
    pub details_open: bool,
    pub details_tab: DetailsTab,
    pub picker_group: &'static str,
    pub show_prefs_strip: bool,
    pub rail: ProjectRailCache,
    pub ui_generation: u64,
    pub last_service_generation: u64,
    pub active_draft_thread_id: String,
    pub dictation_generation: Option<u64>,
    pub s: ChatSessionUi,
}

impl ChatUiState {
    pub fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = TranscriptScroller::new(cx);
        let diff_state = cx.new(|cx| DiffState::new(Vec::new(), cx));
        let mut inp = |ph, cap| cx.new(|cx| InputCap::capped_input(w, cx, ph, cap));
        Self {
            scroller,
            diff_state,
            diff_mode: DiffMode::Unified,
            diff_soft_wrap: true,
            search_input: inp("Search conversations...", InputCap::NAME),
            picker_search_input: inp("Search models or providers…", InputCap::NAME),
            search: SearchCache::default(),
            rename_input: inp("Rename conversation...", InputCap::NAME),
            folder_input: inp("Choose a project folder…", InputCap::PATH),
            excerpt_input: inp("Include an excerpt (optional)", 1_200),
            model_import_input: inp("Choose a .gguf model file or MLX folder…", InputCap::PATH),
            boundless_cap_input: inp("Custom 1h USD (e.g. 15.00)", 32),
            sidebar_open: true,
            project_rail_open: false,
            details_open: false,
            details_tab: DetailsTab::Summary,
            picker_group: "Local",
            show_prefs_strip: false,
            rail: ProjectRailCache::default(),
            ui_generation: 1,
            last_service_generation: 0,
            active_draft_thread_id: String::new(),
            dictation_generation: None,
            s: ChatSessionUi::default(),
        }
    }

    pub fn on_thread_changed(
        &mut self,
        next_id: String,
        svc: &DesktopService,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_draft_thread_id == next_id {
            return;
        }
        if self.dictation_generation.take().is_some() {
            let _ = svc.voice_stop_dictation();
        }
        self.s.last_synced_dictated_draft.clear();
        self.s.picker_open = false;
        self.s.picker_load = None;
        self.s.picker_compare_open = false;
        self.s.picker_compare.clear();
        for i in [
            &self.excerpt_input,
            &self.folder_input,
            &self.picker_search_input,
        ] {
            i.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.s.folder_picker_open = false;
        self.s.renaming_thread_id = None;
        self.s.before_after_path = None;
        self.s.hovered_link = None;
        self.active_draft_thread_id = next_id;
    }

    pub fn reset_for_lock(
        &mut self,
        svc: &DesktopService,
        find_inp: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dictation_generation.take().is_some() {
            let _ = svc.voice_stop_dictation();
        }
        self.search = SearchCache {
            seq: self.search.seq.saturating_add(1),
            ..Default::default()
        };
        self.rail = ProjectRailCache {
            scan_gen: self.rail.scan_gen.saturating_add(1),
            ..Default::default()
        };
        self.s = ChatSessionUi::default();
        self.diff_state
            .update(cx, |d, cx| d.set_files(Vec::<DiffFile>::new(), cx));
        for i in [
            &self.search_input,
            &self.picker_search_input,
            &self.rename_input,
            &self.folder_input,
            &self.excerpt_input,
            &self.model_import_input,
            &self.boundless_cap_input,
            find_inp,
        ] {
            i.update(cx, |s, cx| s.set_value("", w, cx));
        }
    }

    pub fn bump_gen_and_toast(&mut self, msg: impl Into<String>) -> u64 {
        self.ui_generation = self.ui_generation.saturating_add(1);
        self.s.status_toast = Some((self.ui_generation, msg.into()));
        self.ui_generation
    }

    pub fn toggle_compact_pane(&mut self, p: CompactPane, cx: &mut Context<Self>) {
        let on = !match p {
            CompactPane::Threads => self.sidebar_open,
            CompactPane::Project => self.project_rail_open,
            CompactPane::Details => self.details_open,
            CompactPane::Controls => self.s.compact_controls_open,
        };
        self.sidebar_open = p == CompactPane::Threads && on;
        self.project_rail_open = p == CompactPane::Project && on;
        self.details_open = p == CompactPane::Details && on;
        self.s.compact_controls_open = p == CompactPane::Controls && on;
        cx.notify();
    }

    pub(super) fn sync_scroller(
        &mut self,
        data: &super::ChatRenderData,
        ret: Option<TranscriptPosition>,
        cx: &mut Context<Self>,
    ) {
        let mut restore = ret;
        if self.s.scroller_thread_key != data.thread_key {
            if !self.s.scroller_thread_key.is_empty() {
                let k = std::mem::take(&mut self.s.scroller_thread_key);
                self.s
                    .saved_scroll_tops
                    .insert(k, self.scroller.position(cx));
            }
            self.s.scroller_thread_key.clone_from(&data.thread_key);
            restore = Some(
                ret.or(self.s.saved_scroll_tops.remove(&data.thread_key))
                    .unwrap_or_default(),
            );
        }
        let msgs = data
            .active_thread
            .as_deref()
            .filter(|_| !data.is_huge_virtual_10k)
            .map_or(&[][..], |t| t.messages.as_ref());
        self.scroller
            .sync(msgs, data.virtual_message_count, restore, cx);
    }

    pub fn sync_patch_diff(&mut self, patch: Option<&StagedPatch>, cx: &mut Context<Self>) {
        let Some(p) = patch else { return };
        if self
            .s
            .diff_cache_key
            .as_ref()
            .is_some_and(|(id, d)| id == &p.patch_id && d == &p.candidate_digest)
        {
            return;
        }
        self.s.diff_cache_key = Some((p.patch_id.clone(), p.candidate_digest.clone()));
        let parsed = DiffFile::parse(&p.combined_unified_diff()).unwrap_or_default();
        self.diff_state
            .update(cx, |ds, cx| ds.set_files(parsed, cx));
    }
}
