//! Shared Work integration/app shell: posture gate, monotonic async slots,
//! per-window sub-panel registry, guarded blocking/picker runners, banners,
//! choice strips, and shared camelCase/snake_case JSON extraction helpers.

#[cfg(feature = "pack-work-markets")]
use super::super::schema::WorkTabId;
#[cfg(feature = "pack-work-markets")]
use super::super::state::WorkWorkbenchView;
pub(crate) use crate::integration_shell::spawn_cancellable_blocking as spawn_blocking_guarded;
#[cfg(feature = "pack-work-markets")]
use crate::shared_shell::ShellHandle;
#[cfg(feature = "pack-work-markets")]
use crate::state::CloakSphere;
pub(crate) use crate::state::SessionPosture as WorkPosture;
use crate::state::{AbortSlot, AppSession};
#[cfg(any(feature = "pack-work-markets", feature = "pack-science-notebooks"))]
use crate::state::{GuardToken, spawn_guarded};
#[cfg(any(feature = "pack-work-markets", feature = "pack-science-notebooks"))]
use cloak_desktop_service::DesktopService;
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::InputCap;
use cloak_ui_kit::{NoticeTone, PostureBanner};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeMap;
#[cfg(any(feature = "pack-work-markets", feature = "pack-science-notebooks"))]
use std::path::PathBuf;

pub(crate) fn session_cloud_allowed(s: &AppSession) -> bool {
    WorkPosture::from_session(s).cloud_allowed()
}

#[cfg(feature = "pack-p2p-serving")]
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
    #[cfg(any(feature = "pack-work-markets", feature = "pack-science-notebooks"))]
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
    shell: &ShellHandle,
    work_view: &WeakEntity<WorkWorkbenchView>,
    tab: WorkTabId,
    cx: &App,
) -> bool {
    let sphere_vis = shell.sphere_visible(CloakSphere::Work, cx).unwrap_or(true);
    let tab_vis = work_view.upgrade().is_none_or(|wb| {
        let w = wb.read(cx);
        w.active_tab == tab && w.is_visible
    });
    sphere_vis && tab_vis
}

/// Prompts for a single file or directory under `spawn_guarded`.
#[cfg(any(feature = "pack-work-markets", feature = "pack-science-notebooks"))]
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

#[cfg(feature = "pack-science-notebooks")]
pub(crate) fn choice_set<V: 'static, T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: &[(T, &'static str)],
    active: T,
    set: fn(&mut V, T, &mut Context<V>),
    cx: &Context<V>,
) -> Div {
    cloak_ui_kit::SectionTabs::view_choices(id, items, active, set, cx)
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

#[cfg(feature = "pack-work-markets")]
pub(crate) use cloak_pack_sdk::json_util::ju;
pub(crate) use cloak_pack_sdk::json_util::{jb, js, obj, text_or};
#[cfg(feature = "pack-p2p-serving")]
pub(crate) use cloak_pack_sdk::json_util::{jf, vs};

// ── Universal Declarative Pack View-Model Renderer ──────────────────────────

#[cfg(any(feature = "pack-p2p-serving", feature = "pack-work-markets"))]
mod view_model_render {
    use super::*;
    use cloak_pack_sdk::view_model::{
        ViewAction, ViewBanner, ViewBlock, ViewBtn, ViewConfirm, ViewControl, ViewRow, ViewTone,
    };

    pub(crate) const fn map_tone(tone: ViewTone) -> NoticeTone {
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
            ViewBtn::Segment(active) => cloak_ui_kit::Btn::active_kind(active),
        }
    }

    fn render_act<V: 'static, C: Clone + 'static>(
        act: ViewAction<C>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let cmd = act.cmd;
        let on_click = cx.listener(move |this, _, w, cx| dispatch(this, cmd.clone(), w, cx));
        let btn = match act.style {
            ViewBtn::Segment(active) => {
                cloak_ui_kit::Btn::segment(act.id, act.label, active, act.disabled, on_click, cx)
            }
            other => {
                cloak_ui_kit::Btn::of(act.id, act.label, map_btn(other), act.disabled, on_click)
            }
        };
        let tip = if act.disabled {
            act.disabled_reason.or(act.tooltip)
        } else {
            act.tooltip
        };
        match tip {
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
        b: ViewBanner<C>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let act_el = (!b.actions.is_empty()).then(|| {
            let els: Vec<AnyElement> = b
                .actions
                .into_iter()
                .map(|a| render_act(a, dispatch, cx))
                .collect();
            cloak_ui_kit::UiSurface::row_wrap()
                .children(els)
                .into_any_element()
        });
        let banner = PostureBanner::new(map_tone(b.tone), b.title)
            .maybe_body(b.body.map(Into::into))
            .maybe_action(act_el)
            .render(cx);
        match b.id {
            Some(id) => banner.id(id).into_any_element(),
            None => banner.into_any_element(),
        }
    }

    fn render_confirm<V: 'static, C: Clone + 'static>(
        c: ViewConfirm<C>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> AnyElement {
        let (cancel_cmd, confirm_cmd) = (c.cancel_cmd, c.confirm_cmd);
        cloak_ui_kit::ConfirmSheet::inline(
            c.id,
            map_tone(c.tone),
            c.title,
            c.body.map(Into::into),
            (
                c.cancel_id,
                c.cancel_label,
                cx.listener(move |this, _, w, cx| dispatch(this, cancel_cmd.clone(), w, cx)),
            ),
            (
                c.confirm_id,
                c.confirm_label,
                map_btn(c.confirm_style),
                c.confirm_disabled,
                cx.listener(move |this, _, w, cx| dispatch(this, confirm_cmd.clone(), w, cx)),
            ),
            cx,
        )
        .into_any_element()
    }

    fn row_el(
        title: impl Into<SharedString>,
        detail: String,
        help: Option<String>,
        trailing: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        cloak_ui_kit::Row::new(title)
            .subtitle(detail)
            .maybe_help(help.map(Into::into))
            .trailing(trailing)
            .render(cx)
            .into_any_element()
    }

    fn render_view_rows<V: 'static, C: Clone + 'static>(
        rows: Vec<ViewRow<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        slot: &mut impl FnMut(u8, &mut Context<V>) -> Option<AnyElement>,
        cx: &mut Context<V>,
    ) -> Vec<AnyElement> {
        let mut rendered_rows: Vec<AnyElement> = Vec::with_capacity(rows.len());
        for row in rows {
            let r = match row {
                ViewRow::Kv {
                    title,
                    detail,
                    value,
                    help,
                } => Some(
                    cloak_ui_kit::Row::new(title)
                        .subtitle(detail)
                        .maybe_help(help.map(Into::into))
                        .value(value, cx)
                        .render(cx)
                        .into_any_element(),
                ),
                ViewRow::Controls {
                    title,
                    detail,
                    controls,
                    help,
                } => Some(row_el(
                    title,
                    detail,
                    help,
                    render_ctrls(controls, dispatch, cx),
                    cx,
                )),
                ViewRow::Switch {
                    id,
                    title,
                    detail,
                    checked,
                    disabled,
                    disabled_reason,
                    help,
                    on_toggle,
                } => {
                    let title_ss: SharedString = title.into();
                    let sw = cloak_ui_kit::UiSurface::switch_with_tip(
                        (id, checked, disabled),
                        title_ss.clone(),
                        disabled_reason.map(Into::into),
                        cx.listener(move |this, _: &bool, w, cx| {
                            dispatch(this, on_toggle.clone(), w, cx);
                        }),
                    );
                    Some(row_el(title_ss, detail, help, sw, cx))
                }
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
                ViewRow::Banner(b) => Some(render_ban(b, dispatch, cx)),
                ViewRow::Mono { id, text } => {
                    Some(cloak_ui_kit::UiSurface::selectable_mono(id, text, cx).into_any_element())
                }
                ViewRow::Steps { id, steps } => {
                    let refs: Vec<(&str, u8)> =
                        steps.iter().map(|(l, s)| (l.as_str(), *s)).collect();
                    Some(
                        cloak_ui_kit::UiSurface::padded(cloak_ui_kit::UiSurface::step_progress(
                            id, &refs, cx,
                        ))
                        .into_any_element(),
                    )
                }
                ViewRow::Confirm(c) => Some(render_confirm(*c, dispatch, cx)),
                ViewRow::Slot(slot_id) => slot(slot_id, cx),
            };
            if let Some(el) = r {
                rendered_rows.push(el);
            }
        }
        rendered_rows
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
                ViewBlock::Banner(b) => Some(render_ban(b, dispatch, cx)),
                ViewBlock::Section {
                    id,
                    title,
                    subtitle,
                    rows,
                } => {
                    let rendered_rows = render_view_rows(rows, dispatch, &mut slot, cx);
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
                ViewBlock::Disclosure {
                    id,
                    title,
                    detail,
                    open,
                    toggle_cmd,
                    rows,
                } => {
                    let mut items = vec![cloak_ui_kit::UiSurface::disclosure_row(
                        format!("{id}-toggle"),
                        title,
                        detail.map(Into::into),
                        open,
                        cx.listener(move |this, _, w, cx| {
                            dispatch(this, toggle_cmd.clone(), w, cx);
                        }),
                        cx,
                    )];
                    if open {
                        items.extend(render_view_rows(rows, dispatch, &mut slot, cx));
                    }
                    Some(cloak_ui_kit::UiSurface::group_rows(id, items, cx).into_any_element())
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
                            cloak_ui_kit::MetricItem::new(m.label, m.value)
                                .subtitle(m.subtitle)
                                .maybe_help(m.help.map(Into::into))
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
                            cloak_ui_kit::Btn::segment(
                                format!("{id}-{ix}"),
                                lbl,
                                active,
                                false,
                                cx.listener(move |this, _, w, cx| {
                                    if !active {
                                        dispatch(this, cmd.clone(), w, cx);
                                    }
                                }),
                                cx,
                            )
                            .into_any_element()
                        })
                        .collect();
                    let seg = cloak_ui_kit::UiSurface::segmented_bar(cx).children(btns);
                    if id == "imd-section"
                        && let Some(card) = WorkTabId::Imd.value_card()
                    {
                        Some(
                            cloak_ui_kit::UiSurface::row_wrap()
                                .w_full()
                                .child(seg)
                                .child(card.guide(cx).ml_auto())
                                .into_any_element(),
                        )
                    } else {
                        Some(seg.into_any_element())
                    }
                }
                ViewBlock::Confirm(c) => Some(render_confirm(*c, dispatch, cx)),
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

    #[cfg(feature = "pack-p2p-serving")]
    pub(crate) fn render_view_blocks<V: 'static, C: Clone + 'static>(
        blocks: Vec<ViewBlock<C>>,
        dispatch: fn(&mut V, C, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Div {
        render_view_blocks_with_slots(blocks, dispatch, |_, _| None, cx)
    }
}

#[cfg(any(feature = "pack-p2p-serving", feature = "pack-work-markets"))]
pub(crate) use view_model_render::render_view_blocks_with_slots;
#[cfg(feature = "pack-p2p-serving")]
pub(crate) use view_model_render::{map_tone, render_view_blocks};
