//! Shared Work integration/app shell: posture gate, monotonic async slots,
//! per-window sub-panel registry, guarded blocking/picker runners, banners,
//! choice strips, and shared camelCase/snake_case JSON extraction helpers.

#[cfg(feature = "pack-work-markets")]
use super::super::schema::WorkTabId;
#[cfg(feature = "pack-work-markets")]
use super::super::state::WorkWorkbenchView;
#[cfg(feature = "pack-work-markets")]
use crate::state::CloakSphere;
use crate::state::{AbortSlot, AppSession, CancelTask, GuardToken, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::InputCap;
use cloak_ui_kit::{NoticeTone, PostureBanner};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeMap;
#[cfg(feature = "pack-work-markets")]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkPosture {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl WorkPosture {
    pub(crate) fn from_session(s: &AppSession) -> Self {
        Self {
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub(crate) fn from_snapshot(s: &ServiceSnapshot) -> Self {
        Self {
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub(crate) fn cloud_allowed(self) -> bool {
        !self.offline && self.profile == SecurityProfile::PrivateCloud
    }

    #[cfg(any(feature = "pack-work-markets", feature = "pack-p2p-serving"))]
    pub(crate) fn is_online(self) -> bool {
        !self.locked && self.cloud_allowed()
    }

    #[cfg(any(feature = "pack-work-markets", feature = "pack-p2p-serving"))]
    pub(crate) fn links_allowed(self) -> bool {
        !self.locked && !self.offline && self.profile != SecurityProfile::LocalOnly
    }

    #[cfg(any(
        feature = "pack-p2p-serving",
        feature = "pack-work-markets",
        feature = "pack-regents-network"
    ))]
    pub(crate) fn same_network_posture(self, other: Self) -> bool {
        !self.locked
            && self.policy_epoch == other.policy_epoch
            && self.service_generation == other.service_generation
            && self.profile == other.profile
            && self.offline == other.offline
    }

    pub(crate) fn same_proposal_posture(self, other: Self) -> bool {
        self.policy_epoch == other.policy_epoch
            && self.service_generation == other.service_generation
            && self.profile == other.profile
            && self.offline == other.offline
            && self.tor_available == other.tor_available
    }
}

pub(crate) fn session_cloud_allowed(s: &AppSession) -> bool {
    WorkPosture::from_session(s).cloud_allowed()
}

#[cfg(any(feature = "pack-work-markets", feature = "pack-p2p-serving"))]
pub(crate) fn session_links_allowed(s: &AppSession) -> bool {
    WorkPosture::from_session(s).links_allowed()
}

/// Monotonic generation token + `AbortSlot` + busy flag shared across Work async lanes.
#[derive(Default)]
pub(crate) struct WorkAsyncSlot {
    pub gen_id: u64,
    pub busy: bool,
    pub abort: AbortSlot,
    pub task: Option<Task<()>>,
}

impl WorkAsyncSlot {
    #[cfg(any(feature = "pack-work-markets", feature = "pack-p2p-serving"))]
    pub(crate) fn new(gen_id: u64) -> Self {
        Self {
            gen_id,
            ..Default::default()
        }
    }

    pub(crate) fn cancel(&mut self) -> u64 {
        self.abort.abort_now();
        self.finish();
        self.gen_id = self.gen_id.saturating_add(1);
        self.gen_id
    }

    pub(crate) fn finish(&mut self) {
        self.busy = false;
        self.abort.disarm();
        self.task = None;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.busy || self.abort.is_armed()
    }
}

/// Unified per-panel notice/warning/error banner state.
#[derive(Default)]
pub(crate) struct WorkNotices {
    pub error: Option<String>,
    pub warning: Option<String>,
    pub notice: Option<String>,
}

impl WorkNotices {
    pub(crate) fn succeed(&mut self, msg: impl Into<String>) {
        self.notice = Some(msg.into());
        self.error = None;
    }

    pub(crate) fn fail(&mut self, msg: impl Into<String>) {
        self.notice = None;
        self.error = Some(msg.into());
    }

    pub(crate) fn clear(&mut self) {
        self.error = None;
        self.warning = None;
        self.notice = None;
    }

    pub(crate) fn banners(&self, cx: &App) -> Vec<Div> {
        [
            (&self.error, NoticeTone::ErrorRed),
            (&self.warning, NoticeTone::SecurityOrange),
            (&self.notice, NoticeTone::InfoBlue),
        ]
        .into_iter()
        .filter_map(|(msg, tone)| {
            Some(
                PostureBanner::new(tone, msg.as_ref()?.clone())
                    .maybe_body(None)
                    .render(cx),
            )
        })
        .collect()
    }
}

/// Per-window entity registry for embedded Work sub-panels (`YukonPanelView`, `VisaPanelView`).
#[cfg(feature = "pack-work-markets")]
pub(crate) struct WindowPanelRegistry<V: 'static> {
    windows: BTreeMap<String, Entity<V>>,
}

#[cfg(feature = "pack-work-markets")]
impl<V: 'static> Default for WindowPanelRegistry<V> {
    fn default() -> Self {
        Self {
            windows: BTreeMap::new(),
        }
    }
}

#[cfg(feature = "pack-work-markets")]
impl<V: 'static> Global for WindowPanelRegistry<V> {}

#[cfg(feature = "pack-work-markets")]
impl<V: 'static> WindowPanelRegistry<V> {
    pub(crate) fn get(window_id: &str, cx: &App) -> Option<Entity<V>> {
        cx.try_global::<Self>()?.windows.get(window_id).cloned()
    }

    pub(crate) fn get_or_insert(
        window_id: &str,
        cx: &mut App,
        build: impl FnOnce(&mut Context<V>) -> V,
    ) -> Entity<V> {
        if let Some(existing) = Self::get(window_id, cx) {
            return existing;
        }
        let created = cx.new(build);
        cx.default_global::<Self>()
            .windows
            .insert(window_id.to_owned(), created.clone());
        created
    }

    pub(crate) fn bind_close(
        window_id: String,
        win_id: WindowId,
        owner: WeakEntity<V>,
        cx: &mut Context<V>,
        on_evict: fn(&mut V),
    ) -> Subscription {
        cx.on_window_closed(move |cx, closed| {
            if closed != win_id || !cx.has_global::<Self>() {
                return;
            }
            let matches = cx
                .global::<Self>()
                .windows
                .get(&window_id)
                .is_some_and(|panel| owner == *panel);
            if matches && let Some(panel) = cx.global_mut::<Self>().windows.remove(&window_id) {
                panel.update(cx, |v, _| on_evict(v));
            }
        })
    }
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn work_subview_visible(
    workspace: &WeakEntity<WorkspaceWindow>,
    work_view: &WeakEntity<WorkWorkbenchView>,
    tab: WorkTabId,
    cx: &App,
) -> bool {
    let sphere_vis = workspace.upgrade().is_none_or(|ws| {
        let w = ws.read(cx);
        w.active_sphere == CloakSphere::Work && !w.help_open
    });
    let tab_vis = work_view.upgrade().is_none_or(|wb| {
        let w = wb.read(cx);
        w.active_tab == tab && w.is_visible
    });
    sphere_vis && tab_vis
}

/// Runs a blocking closure on the service Tokio pool under `spawn_guarded` with an atomic cancel flag.
pub(crate) fn spawn_blocking_guarded<V: 'static, T: Send + 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    work: impl FnOnce(Arc<AtomicBool>) -> T + Send + 'static,
    apply: impl FnOnce(&mut V, Option<T>, &mut Context<V>) + 'static,
) -> bool {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let handle = service.runtime_bridge().handle();
    let abort: CancelTask = Box::new(move || cancel.store(true, Ordering::Release));
    spawn_guarded(
        view,
        cx,
        service,
        (slot, Some(abort)),
        current,
        async move { handle.spawn_blocking(move || work(flag)).await.ok() },
        apply,
    )
}

/// Prompts for a single file or directory under `spawn_guarded`.
#[cfg(any(feature = "pack-work-markets", feature = "pack-p2p-serving"))]
pub(crate) fn spawn_path_picker<V: 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    opts: PathPromptOptions,
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    on_pick: impl FnOnce(&mut V, Result<Option<PathBuf>, ()>, &mut Context<V>) + 'static,
) -> bool {
    let rx = cx.prompt_for_paths(opts);
    spawn_guarded(
        view,
        cx,
        service,
        (slot, None),
        current,
        rx,
        move |this, picked, cx| {
            let mapped = match picked {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                _ => Err(()),
            };
            on_pick(this, mapped, cx);
        },
    )
}

pub(crate) fn action_banner(
    id: impl Into<ElementId>,
    tone: NoticeTone,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    actions: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    PostureBanner::new(tone, title)
        .maybe_body(detail)
        .maybe_action(actions)
        .render(cx)
        .id(id)
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn choice_set<V: 'static, T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: &[(T, &'static str)],
    active: T,
    set: fn(&mut V, T, &mut Context<V>),
    cx: &Context<V>,
) -> Div {
    let weak = cx.weak_entity();
    cloak_ui_kit::SectionTabs::choices(id, items, active, move |val, _, cx| {
        let _ = weak.update(cx, |this, cx| set(this, val, cx));
    })
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn nonblank(value: Option<&str>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty()).map(str::to_owned)
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn read_trimmed_opt(input: &Option<Entity<InputState>>, cx: &App) -> String {
    input
        .as_ref()
        .map(|e| e.read(cx).value().trim().to_owned())
        .unwrap_or_default()
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn read_textarea_opt(input: &Option<Entity<TextareaState>>, cx: &App) -> String {
    input
        .as_ref()
        .map(|e| e.read(cx).value().trim().to_owned())
        .unwrap_or_default()
}

#[cfg(feature = "pack-work-markets")]
pub(crate) fn capped_field<V: 'static>(
    w: &mut Window,
    cx: &mut Context<V>,
    placeholder: &'static str,
    cap: usize,
) -> Entity<InputState> {
    cx.new(|cx| InputCap::capped_input(w, cx, placeholder, cap))
}

// ── Shared camelCase/snake_case JSON extraction helpers ──────────────────────

#[cfg(feature = "pack-p2p-serving")]
pub(crate) use cloak_pack_sdk::json_util::jf;
#[cfg(feature = "pack-work-markets")]
pub(crate) use cloak_pack_sdk::json_util::{arr, ju, vu};
pub(crate) use cloak_pack_sdk::json_util::{jb, js, obj, text_or, vs};

// ── Universal Declarative Pack View-Model Renderer ──────────────────────────

#[cfg(any(
    feature = "pack-p2p-serving",
    feature = "pack-work-markets",
    feature = "pack-regents-network"
))]
mod view_model_render {
    use super::*;
    use cloak_pack_sdk::view_model::{
        ViewAction, ViewBlock, ViewBtn, ViewControl, ViewRow, ViewTone,
    };

    const fn map_tone(tone: ViewTone) -> NoticeTone {
        match tone {
            ViewTone::LiveGreen => NoticeTone::LiveGreen,
            ViewTone::InfoBlue => NoticeTone::InfoBlue,
            ViewTone::SecurityOrange => NoticeTone::SecurityOrange,
            ViewTone::ErrorRed => NoticeTone::ErrorRed,
            ViewTone::Neutral => NoticeTone::Neutral,
        }
    }

    const fn map_btn(style: ViewBtn) -> cloak_ui_kit::Btn {
        match style {
            ViewBtn::Primary => cloak_ui_kit::Btn::Primary,
            ViewBtn::Ghost => cloak_ui_kit::Btn::Ghost,
            ViewBtn::Danger => cloak_ui_kit::Btn::Danger,
        }
    }

    fn render_act<V: 'static, C: Clone + 'static>(
        act: ViewAction<C>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let cmd = act.cmd;
        let btn = cloak_ui_kit::Btn::of(
            act.id,
            act.label,
            map_btn(act.style),
            act.disabled,
            cx.listener(move |this, _, w, cx| dispatch(this, cmd.clone(), w, cx)),
        );
        match act.tooltip {
            Some(tip) => btn.tooltip(tip).into_any_element(),
            None => btn.into_any_element(),
        }
    }

    fn render_ctrls<V: 'static, C: Clone + 'static>(
        controls: Vec<ViewControl<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Div {
        let rendered: Vec<AnyElement> = controls
            .into_iter()
            .map(|ctrl| match ctrl {
                ViewControl::Action(a) => render_act(a, dispatch, cx),
                ViewControl::Pill { label, tone } => {
                    cloak_ui_kit::StatusPill::label(label, map_tone(tone), cx).into_any_element()
                }
                ViewControl::Quiet(text) => {
                    cloak_ui_kit::UiSurface::quiet(text, cx).into_any_element()
                }
                ViewControl::Copy {
                    id,
                    label,
                    value,
                    disabled,
                } => cloak_ui_kit::Btn::of(
                    id,
                    label,
                    cloak_ui_kit::Btn::Ghost,
                    disabled,
                    cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                    }),
                )
                .into_any_element(),
                ViewControl::Checkbox {
                    id,
                    label,
                    checked,
                    disabled,
                    cmd,
                } => cloak_ui_kit::UiSurface::checkbox(
                    id,
                    label,
                    checked,
                    disabled,
                    cx.listener(move |this, _: &bool, w, cx| dispatch(this, cmd.clone(), w, cx)),
                )
                .into_any_element(),
            })
            .collect();
        cloak_ui_kit::UiSurface::row_wrap().children(rendered)
    }

    fn render_ban<V: 'static, C: Clone + 'static>(
        id: Option<String>,
        tone: ViewTone,
        title: String,
        body: Option<String>,
        actions: Vec<ViewAction<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let act_el = (!actions.is_empty()).then(|| {
            let els: Vec<AnyElement> = actions
                .into_iter()
                .map(|a| render_act(a, dispatch, cx))
                .collect();
            cloak_ui_kit::UiSurface::row_wrap()
                .children(els)
                .into_any_element()
        });
        let banner = PostureBanner::new(map_tone(tone), title)
            .maybe_body(body.map(Into::into))
            .maybe_action(act_el)
            .render(cx);
        match id {
            Some(id) => banner.id(id).into_any_element(),
            None => banner.into_any_element(),
        }
    }

    fn render_confirm<V: 'static, C: Clone + 'static>(
        header: (String, ViewTone, String, Option<String>),
        cancel: (String, String, C),
        confirm: (String, String, ViewBtn, bool, C),
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let (id, tone, title, body) = header;
        let (cancel_id, cancel_label, cancel_cmd) = cancel;
        let (confirm_id, confirm_label, confirm_style, confirm_disabled, confirm_cmd) = confirm;
        cloak_ui_kit::ConfirmSheet::inline(
            id,
            map_tone(tone),
            title,
            body.map(Into::into),
            (
                cancel_id,
                cancel_label,
                cx.listener(move |this, _, w, cx| dispatch(this, cancel_cmd.clone(), w, cx)),
            ),
            (
                confirm_id,
                confirm_label,
                map_btn(confirm_style),
                confirm_disabled,
                cx.listener(move |this, _, w, cx| dispatch(this, confirm_cmd.clone(), w, cx)),
            ),
            cx,
        )
        .into_any_element()
    }

    pub(crate) fn render_view_blocks_with_slots<V: 'static, C: Clone + 'static>(
        blocks: Vec<ViewBlock<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        mut slot: impl FnMut(u8, &mut Context<V>) -> Option<AnyElement>,
        cx: &mut Context<V>,
    ) -> Div {
        let mut col = cloak_ui_kit::UiSurface::col();
        for block in blocks {
            let el: Option<AnyElement> = match block {
                ViewBlock::Banner {
                    id,
                    tone,
                    title,
                    body,
                    actions,
                } => Some(render_ban(id, tone, title, body, actions, dispatch, cx)),
                ViewBlock::Section {
                    id,
                    title,
                    subtitle,
                    rows,
                } => {
                    let mut rendered_rows: Vec<AnyElement> = Vec::with_capacity(rows.len());
                    for row in rows {
                        let r = match row {
                            ViewRow::Kv {
                                title,
                                detail,
                                value,
                            } => Some(cloak_ui_kit::Row::kv_sub(title, detail, value, cx)),
                            ViewRow::Controls {
                                title,
                                detail,
                                controls,
                            } => Some(cloak_ui_kit::Row::sub(
                                title,
                                detail,
                                render_ctrls(controls, dispatch, cx),
                                cx,
                            )),
                            ViewRow::Switch {
                                id,
                                title,
                                detail,
                                checked,
                                disabled,
                                on_toggle,
                            } => Some(cloak_ui_kit::Row::switch(
                                title,
                                detail,
                                (id, checked, disabled),
                                cx.listener(move |this, _: &bool, w, cx| {
                                    dispatch(this, on_toggle.clone(), w, cx);
                                }),
                                cx,
                            )),
                            ViewRow::Meter {
                                id,
                                label,
                                percent,
                                detail,
                                tone,
                            } => Some(
                                cloak_ui_kit::MeterCard::linear(
                                    id,
                                    label,
                                    percent,
                                    detail,
                                    None,
                                    map_tone(tone),
                                    cx,
                                )
                                .into_any_element(),
                            ),
                            ViewRow::Banner {
                                id,
                                tone,
                                title,
                                body,
                                actions,
                            } => Some(render_ban(id, tone, title, body, actions, dispatch, cx)),
                            ViewRow::Mono { id, text } => Some(
                                cloak_ui_kit::UiSurface::selectable_mono(id, text, cx)
                                    .into_any_element(),
                            ),
                            ViewRow::Confirm {
                                id,
                                tone,
                                title,
                                body,
                                cancel_id,
                                cancel_label,
                                cancel_cmd,
                                confirm_id,
                                confirm_label,
                                confirm_style,
                                confirm_disabled,
                                confirm_cmd,
                            } => Some(render_confirm(
                                (id, tone, title, body),
                                (cancel_id, cancel_label, cancel_cmd),
                                (
                                    confirm_id,
                                    confirm_label,
                                    confirm_style,
                                    confirm_disabled,
                                    confirm_cmd,
                                ),
                                dispatch,
                                cx,
                            )),
                            ViewRow::Slot(slot_id) => slot(slot_id, cx),
                        };
                        if let Some(el) = r {
                            rendered_rows.push(el);
                        }
                    }
                    let group = cloak_ui_kit::UiSurface::group_rows(id, rendered_rows, cx);
                    Some(match title {
                        Some(t) => cloak_ui_kit::UiSurface::col()
                            .child(cloak_ui_kit::UiSurface::section_header(
                                t,
                                subtitle.map(Into::into),
                                cx,
                            ))
                            .child(group)
                            .into_any_element(),
                        None => group.into_any_element(),
                    })
                }
                ViewBlock::Metrics {
                    id,
                    title,
                    subtitle,
                    items,
                } => {
                    let m_items: Vec<cloak_ui_kit::MetricItem> = items
                        .into_iter()
                        .map(|m| {
                            cloak_ui_kit::MetricItem::new(m.label, m.value).subtitle(m.subtitle)
                        })
                        .collect();
                    let mut wrap = cloak_ui_kit::UiSurface::col();
                    if let Some(t) = title {
                        wrap = wrap.child(cloak_ui_kit::UiSurface::section_header(
                            t,
                            subtitle.map(Into::into),
                            cx,
                        ));
                    }
                    wrap = wrap.child(cloak_ui_kit::MetricStrip::render(m_items, cx));
                    Some(match id {
                        Some(id) => wrap.id(id).into_any_element(),
                        None => wrap.into_any_element(),
                    })
                }
                ViewBlock::HeaderBar {
                    title,
                    subtitle,
                    controls,
                } => Some(
                    cloak_ui_kit::PageHeader::new(title)
                        .compact()
                        .maybe_subtitle(subtitle.map(Into::into))
                        .right(render_ctrls(controls, dispatch, cx))
                        .render(cx)
                        .into_any_element(),
                ),
                ViewBlock::ChoiceStrip { id, choices } => {
                    let btns: Vec<AnyElement> = choices
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (lbl, active, cmd))| {
                            cloak_ui_kit::Btn::choice(
                                format!("{id}-{ix}"),
                                lbl,
                                active,
                                cx.listener(move |this, _, w, cx| {
                                    dispatch(this, cmd.clone(), w, cx)
                                }),
                            )
                            .into_any_element()
                        })
                        .collect();
                    Some(
                        cloak_ui_kit::UiSurface::row_wrap()
                            .children(btns)
                            .into_any_element(),
                    )
                }
                ViewBlock::Confirm {
                    id,
                    tone,
                    title,
                    body,
                    cancel_id,
                    cancel_label,
                    cancel_cmd,
                    confirm_id,
                    confirm_label,
                    confirm_style,
                    confirm_disabled,
                    confirm_cmd,
                } => Some(render_confirm(
                    (id, tone, title, body),
                    (cancel_id, cancel_label, cancel_cmd),
                    (
                        confirm_id,
                        confirm_label,
                        confirm_style,
                        confirm_disabled,
                        confirm_cmd,
                    ),
                    dispatch,
                    cx,
                )),
                ViewBlock::Empty { id, title, body } => Some(
                    cloak_ui_kit::EmptyState::new(id, title, body)
                        .render(cx)
                        .into_any_element(),
                ),
                ViewBlock::Quiet(text) => {
                    Some(cloak_ui_kit::UiSurface::quiet(text, cx).into_any_element())
                }
                ViewBlock::Slot(slot_id) => slot(slot_id, cx),
            };
            if let Some(el) = el {
                col = col.child(el);
            }
        }
        col
    }

    pub(crate) fn render_view_blocks<V: 'static, C: Clone + 'static>(
        blocks: Vec<ViewBlock<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Div {
        render_view_blocks_with_slots(blocks, dispatch, |_, _| None, cx)
    }
}

#[cfg(any(
    feature = "pack-p2p-serving",
    feature = "pack-work-markets",
    feature = "pack-regents-network"
))]
pub(crate) use view_model_render::{render_view_blocks, render_view_blocks_with_slots};
