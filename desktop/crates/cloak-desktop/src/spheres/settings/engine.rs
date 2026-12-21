//! Flat declarative Settings engine (`PageBuilder`): single zero-nesting interpreter for
//! sections, rows, toggles, inputs, dropdowns, dialogs, and guarded async operations.

use super::schema::{
    AsyncSlot, ExternalConfirmOrigin, PersistedSettings, SettingsGlobal, SettingsInputField,
    SettingsInputs, SettingsUiState,
};
use super::sections::{Sections, SettingsAnchor};
use crate::state::{GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::ui_settings_spec::SettingSpec;
use cloak_desktop_service::domains::door_gateway::DoorGatewayConfig;
use cloak_platform::chrome::{CloakDestination, SettingsSubRoute};
use cloak_ui_kit::{
    LucideIcon, NoticeTone, a11y_id_from_element_id, agent_context_badge, lucide_icon,
    notice_banner, pick, quiet_value, settings_row, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{Dialog, DialogEntrance},
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn col0() -> Div {
    v_flex().w_full().min_w_0()
}
pub(super) fn col_shrink() -> Div {
    col0().flex_shrink_0()
}
pub(super) fn bar0() -> Div {
    h_flex().w_full().min_w_0().items_center()
}
pub(super) fn flex_row() -> Div {
    h_flex().gap_1().flex_wrap()
}

pub(super) struct ToggleSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub help: &'static str,
    pub a11y: &'static str,
    pub get: fn(&PersistedSettings) -> bool,
    pub set: fn(&mut PersistedSettings, bool),
}

impl ToggleSpec {
    pub(super) const fn new(
        id: &'static str,
        title: &'static str,
        help: &'static str,
        a11y: &'static str,
        get: fn(&PersistedSettings) -> bool,
        set: fn(&mut PersistedSettings, bool),
    ) -> Self {
        Self {
            id,
            title,
            help,
            a11y,
            get,
            set,
        }
    }
}

pub(super) fn muted(sz: f32, text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(sz))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub(super) fn group_rows(
    id: impl Into<ElementId>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let mut g = col_shrink()
        .id(id)
        .rounded(px(12.))
        .overflow_hidden()
        .bg(cx.theme().group_box);
    let line = cx.theme().foreground.opacity(0.06);
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            g = g.child(div().mx(px(10.)).h(px(1.)).flex_shrink_0().bg(line));
        }
        g = g.child(r);
    }
    g
}

pub(super) fn dialog_frame(dialog: Dialog, title: &'static str, width: f32) -> Dialog {
    dialog
        .entrance(DialogEntrance::None)
        .title(title)
        .centered()
        .w(px(width))
}

pub(super) fn info_btn(
    id: &'static str,
    title: &'static str,
    note: &'static str,
    cx: &App,
) -> impl IntoElement {
    let help_id = format!("{id}-help");
    let trig = Button::new(help_id.clone())
        .ghost()
        .xsmall()
        .p_0()
        .w(px(26.))
        .h(px(24.))
        .mx(px(-6.))
        .my(px(-2.))
        .accessibility_id(help_id)
        .accessibility_label(format!("About {title}"))
        .child(lucide_icon(LucideIcon::Info, 11.).text_color(cx.theme().muted_foreground));
    Popover::new(format!("{id}-info"))
        .trigger(trig)
        .content(move |_, w, _| {
            div()
                .w((w.viewport_size().width - px(64.)).min(px(250.)))
                .text_xs()
                .child(note)
        })
}

pub(super) fn label_row(title: &'static str, trailing: impl IntoElement) -> AnyElement {
    bar0()
        .justify_between()
        .flex_wrap()
        .px(px(10.))
        .py(px(9.))
        .gap_2()
        .child(div().text_size(px(13.)).line_height(px(17.)).child(title))
        .child(trailing)
        .into_any_element()
}

pub(super) fn md_row(id: &'static str, md: String) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .p_3()
        .child(gpui_kit::component::text::TextView::markdown(id, md).selectable(true))
        .into_any_element()
}

pub(super) fn empty_card(
    icon: LucideIcon,
    icon_size: f32,
    title: &'static str,
    body: &'static str,
    max_w: f32,
    cx: &App,
) -> Div {
    col0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(lucide_icon(icon, icon_size).text_color(cx.theme().muted_foreground))
        .child(div().text_size(px(13.)).font_semibold().child(title))
        .child(
            muted(12., body, cx)
                .line_height(px(15.))
                .text_center()
                .max_w(px(max_w)),
        )
}

pub(super) fn copy_btn(
    id: &'static str,
    a11y: &'static str,
    tip: impl Into<SharedString>,
    text: String,
    dis: bool,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .disabled(dis)
        .accessibility_id(id)
        .accessibility_label(a11y)
        .tooltip(tip)
        .child(lucide_icon(LucideIcon::Copy, 13.))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

pub(super) fn resp_row(
    narrow: bool,
    stack: bool,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    trailing: impl IntoElement,
    cx: &App,
) -> AnyElement {
    if !narrow && !stack {
        return settings_row(title, sub, trailing, cx).into_any_element();
    }
    let head = col0()
        .gap_0p5()
        .child(div().text_sm().font_medium().child(title.into()))
        .when_some(sub, |el, s| el.child(muted(12., s, cx)));
    col0()
        .px_3()
        .py_2p5()
        .gap_2()
        .child(head)
        .child(h_flex().w_full().min_w_0().flex_wrap().child(trailing))
        .into_any_element()
}

pub(super) fn seg_btns<T: Copy + PartialEq + 'static>(
    items: impl IntoIterator<Item = (T, String, &'static str)>,
    active: T,
    cx: &mut Context<WorkspaceWindow>,
    on_pick: impl Fn(&mut WorkspaceWindow, T, &mut Window, &mut Context<WorkspaceWindow>)
    + Copy
    + 'static,
) -> Div {
    flex_row().children(items.into_iter().map(move |(val, id, lbl)| {
        let b = Button::new(id.clone())
            .xsmall()
            .accessibility_id(id)
            .label(lbl)
            .on_click(cx.listener(move |t, _, w, cx| on_pick(t, val, w, cx)));
        if active == val {
            b.primary()
        } else {
            b.ghost()
        }
    }))
}

struct OpenSec {
    id: ElementId,
    title: Option<SharedString>,
    sub: Option<SharedString>,
    active: bool,
    anchor: Option<SettingsAnchor>,
    rows: Vec<AnyElement>,
}

/// Flat zero-nesting Settings page/section interpreter.
pub(super) struct PageBuilder<'a, 'c> {
    pub ws: &'a WorkspaceWindow,
    pub cx: &'a mut Context<'c, WorkspaceWindow>,
    pub narrow: bool,
    pub sections: Sections,
    items: Vec<AnyElement>,
    cur: Option<OpenSec>,
}

impl PageBuilder<'_, '_> {
    fn flush(&mut self) {
        let Some(s) = self.cur.take() else { return };
        let grp = group_rows(s.id, s.rows, self.cx);
        let body: AnyElement = match s.title {
            None => grp.into_any_element(),
            Some(title) => {
                let head = h_flex()
                    .gap(px(6.))
                    .px(px(10.))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .font_semibold()
                    .child(title)
                    .when(s.active, |el| el.child(muted(13., "— Active", self.cx)));
                col_shrink()
                    .gap(px(10.))
                    .child(head)
                    .when_some(s.sub, |el, sub| {
                        el.child(muted(11., sub, self.cx).px(px(10.)))
                    })
                    .child(grp)
                    .into_any_element()
            }
        };
        let el = match s.anchor {
            Some(a) => self.sections.mark(a, body, self.cx),
            None => body,
        };
        self.items.push(el);
    }

    pub(super) fn sec(&mut self, id: impl Into<ElementId>, title: impl Into<SharedString>) {
        self.open(id, Some(title.into()), None, false, None);
    }
    pub(super) fn sec_at(
        &mut self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        a: SettingsAnchor,
    ) {
        self.open(id, Some(title.into()), None, false, Some(a));
    }
    pub(super) fn bare(&mut self, id: impl Into<ElementId>) {
        self.open(id, None, None, false, None);
    }
    pub(super) fn bare_at(&mut self, id: impl Into<ElementId>, a: SettingsAnchor) {
        self.open(id, None, None, false, Some(a));
    }

    pub(super) fn open(
        &mut self,
        id: impl Into<ElementId>,
        title: Option<SharedString>,
        sub: Option<SharedString>,
        active: bool,
        anchor: Option<SettingsAnchor>,
    ) {
        self.flush();
        self.cur = Some(OpenSec {
            id: id.into(),
            title,
            sub,
            active,
            anchor,
            rows: Vec::new(),
        });
    }

    pub(super) fn standalone(&mut self, el: impl IntoElement) {
        self.flush();
        self.items.push(el.into_any_element());
    }

    pub(super) fn standalone_at(&mut self, a: SettingsAnchor, el: impl IntoElement) {
        self.flush();
        let marked = self.sections.mark(a, el, self.cx);
        self.items.push(marked);
    }

    pub(super) fn push(&mut self, el: impl IntoElement) {
        self.cur
            .as_mut()
            .expect("open section")
            .rows
            .push(el.into_any_element());
    }

    pub(super) fn extend(&mut self, els: impl IntoIterator<Item = AnyElement>) {
        self.cur.as_mut().expect("open section").rows.extend(els);
    }

    pub(super) fn mark_last(&mut self, a: SettingsAnchor) {
        if let Some(last) = self.cur.as_mut().and_then(|s| s.rows.last_mut()) {
            let inner = std::mem::replace(last, div().into_any_element());
            *last = self.sections.mark(a, inner, self.cx);
        }
    }

    pub(super) fn btn(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: impl Fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
    ) -> Button {
        self.ws.s_btn(id, lbl, dis, f, self.cx)
    }

    pub(super) fn act(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        f: impl Fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
    ) -> Button {
        self.ws.s_btn(id, lbl, false, f, self.cx)
    }

    pub(super) fn link(
        &mut self,
        id: &'static str,
        lbl: &'static str,
        url: &'static str,
    ) -> Button {
        self.ws.s_link(id, lbl, url, self.cx)
    }

    pub(super) fn jump(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        from: SettingsSubRoute,
        dest: CloakDestination,
        dis: bool,
    ) -> Button {
        self.ws.s_jump(id, lbl, from, dest, dis, self.cx)
    }

    pub(super) fn sw(
        &mut self,
        id: &'static str,
        on: bool,
        dis: bool,
        a11y: &'static str,
        f: impl Fn(&mut WorkspaceWindow, bool, &mut Context<WorkspaceWindow>) + 'static,
    ) -> Switch {
        Switch::new(id)
            .checked(on)
            .disabled(dis)
            .accessibility_id(id)
            .accessibility_label(a11y)
            .on_click(self.cx.listener(move |t, v: &bool, _, cx| f(t, *v, cx)))
    }

    pub(super) fn row(
        &mut self,
        title: impl Into<SharedString>,
        sub: &str,
        ctrl: impl IntoElement,
    ) {
        let s = (!sub.is_empty()).then(|| sub.to_owned().into());
        let el = resp_row(self.narrow, false, title, s, ctrl, self.cx);
        self.push(el);
    }

    pub(super) fn wide(
        &mut self,
        title: impl Into<SharedString>,
        sub: &str,
        ctrl: impl IntoElement,
    ) {
        let s = (!sub.is_empty()).then(|| sub.to_owned().into());
        let el = resp_row(self.narrow, true, title, s, ctrl, self.cx);
        self.push(el);
    }

    pub(super) fn row_opt(
        &mut self,
        stack: bool,
        title: impl Into<SharedString>,
        sub: Option<SharedString>,
        ctrl: impl IntoElement,
    ) {
        let el = resp_row(self.narrow, stack, title, sub, ctrl, self.cx);
        self.push(el);
    }

    pub(super) fn row_qv(
        &mut self,
        title: impl Into<SharedString>,
        sub: &str,
        val: impl Into<SharedString>,
    ) {
        let qv = quiet_value(val, self.cx);
        self.row(title, sub, qv);
    }

    pub(super) fn info(
        &mut self,
        id: &'static str,
        title: &'static str,
        note: &'static str,
        ctrl: impl IntoElement,
    ) {
        let el = bar0()
            .px(px(10.))
            .py(px(8.))
            .gap(px(4.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .child(title),
            )
            .child(info_btn(id, title, note, self.cx))
            .child(div().flex_1())
            .child(ctrl);
        self.push(el);
    }

    /// Renders a setting row backed by a dual-context `SettingSpec`:
    /// state-aware plain human copy in the info popover, plus an opt-in Agent Context badge
    /// mounted only when `show_agent_tooltips` is enabled.
    pub(super) fn spec_info(
        &mut self,
        spec: &'static SettingSpec,
        is_on: bool,
        is_locked: bool,
        show_agent_tooltips: bool,
        ctrl: impl IntoElement,
    ) {
        let state_label = if is_locked {
            "locked"
        } else if is_on {
            "on"
        } else {
            "off"
        };
        let badge = agent_context_badge(
            format!("{}-agent-ctx", spec.id),
            spec.element_id,
            spec.agent_markdown(state_label),
            show_agent_tooltips,
            self.cx,
        );
        let el = bar0()
            .px(px(10.))
            .py(px(8.))
            .gap(px(4.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .child(spec.title),
            )
            .child(info_btn(
                spec.id,
                spec.title,
                spec.human_copy(is_on, is_locked),
                self.cx,
            ))
            .children(badge)
            .child(div().flex_1())
            .child(ctrl);
        self.push(el);
    }

    pub(super) fn lbl(&mut self, title: &'static str, ctrl: impl IntoElement) {
        self.push(label_row(title, ctrl));
    }

    pub(super) fn kv(&mut self, title: &'static str, val: impl Into<SharedString>) {
        let qv = quiet_value(val, self.cx);
        self.push(label_row(title, qv));
    }

    pub(super) fn note(&mut self, id: &'static str, text: impl Into<SharedString>, is_muted: bool) {
        let col = if is_muted {
            self.cx.theme().muted_foreground
        } else {
            self.cx.theme().foreground
        };
        let el = div()
            .id(id)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px_3()
            .py_2()
            .text_xs()
            .text_color(col)
            .child(text.into());
        self.push(el);
    }

    pub(super) fn md(&mut self, id: &'static str, md: String) {
        self.push(md_row(id, md));
    }

    pub(super) fn key(
        &mut self,
        title: &'static str,
        mac_keys: &'static str,
        other_keys: &'static str,
    ) {
        let pill = muted(
            11.,
            cloak_platform::PlatformCapabilities::current()
                .pick_shortcut_label(mac_keys, other_keys),
            self.cx,
        )
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .bg(self.cx.theme().foreground.opacity(0.08))
        .line_height(px(13.))
        .font_medium()
        .flex_shrink_0();
        let el = bar0()
            .justify_between()
            .gap_2()
            .px(px(10.))
            .py(px(10.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .child(title),
            )
            .child(pill);
        self.push(el);
    }

    pub(super) fn footer(&mut self, note: Option<SharedString>, ctrl: impl IntoElement) {
        let el = wrap_bar()
            .px(px(10.))
            .py(px(8.))
            .justify_end()
            .when_some(note, |r, s| {
                r.child(muted(12., s, self.cx).flex_1().min_w_0())
            })
            .child(ctrl);
        self.push(el);
    }

    pub(super) fn unsaved_pause(&mut self, disabled: bool) {
        let retry = self.btn("settings-retry-pause", "Retry", disabled, |t, _, cx| {
            if t.primary_settings_action_allowed(cx) {
                if t.service.retry_door_pause_save().is_err() {
                    t.sync_settings_door_banner("Could not save Pause. Try again.".into(), cx);
                }
                cx.notify();
            }
        });
        self.row(
            "Pause not saved",
            "Apps are paused. They may resume when Cloak restarts.",
            retry,
        );
    }

    pub(super) fn info_sw(
        &mut self,
        id: &'static str,
        title: &'static str,
        help: &'static str,
        on: bool,
        dis: bool,
        set: fn(&mut PersistedSettings, bool),
    ) {
        let sw = self.sw(id, on, dis, title, move |t, v, cx| {
            t.update_settings_prefs(cx, |p| set(p, v));
        });
        self.info(id, title, help, sw);
    }

    pub(super) fn spec_sw(
        &mut self,
        spec: &'static SettingSpec,
        on: bool,
        locked: bool,
        dis: bool,
        show_agent_tooltips: bool,
        set: fn(&mut PersistedSettings, bool),
    ) {
        let sw = self.sw(spec.element_id, on, dis, spec.title, move |t, v, cx| {
            t.update_settings_prefs(cx, |p| set(p, v));
        });
        self.spec_info(spec, on, locked, show_agent_tooltips, sw);
    }

    pub(super) fn toggles(&mut self, specs: &[ToggleSpec], prefs: &PersistedSettings, dis: bool) {
        for r in specs {
            let set = r.set;
            let sw = self.sw(r.id, (r.get)(prefs), dis, r.a11y, move |t, v, cx| {
                t.update_settings_prefs(cx, |p| set(p, v));
            });
            self.info(r.id, r.title, r.help, sw);
        }
    }

    pub(super) fn input_save(
        &mut self,
        (title, sub): (&'static str, Option<SharedString>),
        field: SettingsInputField,
        inputs: Option<&SettingsInputs>,
        (btn_id, btn_lbl, dis): (&'static str, &'static str, bool),
    ) {
        let inp = self.ws.native_input(field, inputs, self.narrow, self.cx);
        let save = self.btn(btn_id, btn_lbl, dis, move |t, w, cx| {
            t.commit_settings_field(field, w, cx)
        });
        self.row_opt(self.narrow, title, sub, wrap_bar().child(inp).child(save));
    }

    pub(super) fn finish(mut self, id: &'static str) -> Stateful<Div> {
        self.flush();
        col_shrink().id(id).gap(px(30.)).children(self.items)
    }
}

impl WorkspaceWindow {
    pub(super) fn settings_entry<'a>(
        &self,
        cx: &'a mut App,
    ) -> (&'a SettingsUiState, &'a PersistedSettings) {
        SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx)
    }

    pub(super) fn page_builder<'a, 'c>(
        &'a self,
        narrow: bool,
        sections: Sections,
        cx: &'a mut Context<'c, Self>,
    ) -> PageBuilder<'a, 'c> {
        PageBuilder {
            ws: self,
            cx,
            narrow,
            sections,
            items: Vec::new(),
            cur: None,
        }
    }

    pub(super) fn tog_ui(
        &self,
        cx: &mut Context<Self>,
        slot: fn(&mut SettingsUiState) -> &mut bool,
    ) {
        self.update_settings_ui(cx, |s| {
            let b = slot(s);
            *b = !*b;
        });
    }

    pub(super) fn s_btn(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        let el_id: ElementId = id.into();
        let a11y_id = a11y_id_from_element_id(&el_id);
        Button::new(el_id)
            .xsmall()
            .disabled(dis)
            .when_some(a11y_id, |b, aid| b.accessibility_id(aid))
            .label(lbl)
            .on_click(cx.listener(move |t, _, w, cx| f(t, w, cx)))
    }

    pub(super) fn s_link(
        &self,
        id: &'static str,
        lbl: &'static str,
        url: &'static str,
        cx: &mut Context<Self>,
    ) -> Button {
        let dis = self.is_any_break_ui_active(cx);
        self.s_btn(
            id,
            lbl,
            dis,
            move |t, w, cx| {
                let off = t.session.read(cx).offline_session_enforced;
                let _ = t.open_shared_external_browser_confirm(
                    ExternalConfirmOrigin::Settings,
                    url,
                    off,
                    w,
                    cx,
                );
            },
            cx,
        )
    }

    pub(super) fn s_jump(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        from: SettingsSubRoute,
        target: CloakDestination,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        self.s_btn(
            id,
            lbl,
            dis,
            move |ws, w, cx| {
                ws.navigate_with_return(
                    "Settings",
                    CloakDestination::Settings { sub: from },
                    target.clone(),
                    w,
                    cx,
                )
            },
            cx,
        )
    }

    pub(super) fn dropdown<T: Copy + PartialEq + 'static>(
        &self,
        (id, a11y): (&'static str, &'static str),
        choices: Vec<(&'static str, T)>,
        (active, dis, small): (T, bool, bool),
        on_pick: impl Fn(&mut Self, T, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = choices
            .iter()
            .find(|(_, v)| *v == active)
            .map_or("", |(l, _)| *l);
        let owner = cx.weak_entity();
        let b = Button::new(id)
            .ghost()
            .disabled(dis)
            .accessibility_id(id)
            .accessibility_label(a11y);
        (if small { b.small() } else { b.xsmall() })
            .label(label)
            .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, &(title, next)| {
                    let (owner, on_pick) = (owner.clone(), on_pick.clone());
                    menu.item(PopupMenuItem::new(title).checked(next == active).on_click(
                        move |_, _, cx| {
                            let _ = owner.update(cx, |t, cx| on_pick(t, next, cx));
                        },
                    ))
                })
            })
            .into_any_element()
    }

    pub(super) fn dismissible_banner(
        &self,
        ids: (&'static str, &'static str),
        content: (NoticeTone, &'static str, String),
        on_dismiss: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = notice_banner(content.0, content.1, Some(content.2.into()), cx);
        let btn = self
            .s_btn(
                ids.1,
                "Dismiss",
                false,
                move |t, _, cx| on_dismiss(t, cx),
                cx,
            )
            .ghost();
        h_flex()
            .id(ids.0)
            .w_full()
            .flex_shrink_0()
            .gap_2()
            .items_start()
            .child(div().flex_1().min_w_0().child(body))
            .child(btn)
            .into_any_element()
    }

    pub(super) fn native_input(
        &self,
        field: SettingsInputField,
        inputs: Option<&SettingsInputs>,
        expand: bool,
        cx: &App,
    ) -> AnyElement {
        let spec = field.spec();
        let inner: AnyElement = if let Some(arr) = inputs {
            Input::new(&arr[field.idx()])
                .id(spec.id)
                .accessibility_id(spec.id)
                .when(field == SettingsInputField::Search, |i| {
                    i.appearance(false).bordered(false)
                })
                .when(field == SettingsInputField::RemoteHostFilter, |i| {
                    i.cleanable(true)
                })
                .xsmall()
                .w_full()
                .into_any_element()
        } else {
            quiet_value(spec.placeholder, cx).into_any_element()
        };
        if field == SettingsInputField::DoorPort {
            return div().w(px(80.)).child(inner).into_any_element();
        }
        let wrap = div().min_w(px(120.)).child(inner);
        if expand {
            wrap.flex_1().max_w_full()
        } else {
            wrap.w(px(220.)).max_w_full()
        }
        .into_any_element()
    }

    pub(super) fn door_btns(
        &self,
        (tog_id, tog_lbl, tog_primary): (&'static str, &'static str, bool),
        rst_id: &'static str,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let tog = self.s_btn(
            tog_id,
            tog_lbl,
            dis,
            |t, _, cx| t.toggle_connected_apps(cx),
            cx,
        );
        let tog = if tog_primary { tog.primary() } else { tog };
        let rst = self
            .s_btn(
                rst_id,
                "Restart",
                dis,
                |t, _, cx| {
                    if !t.is_any_break_ui_active(cx) {
                        let port = t.settings_door_port(cx);
                        let cfg = DoorGatewayConfig {
                            enabled: Some(true),
                            paused: Some(false),
                            port: Some(port),
                            restart: true,
                            ..Default::default()
                        };
                        t.apply_door_config_from_ui(
                            cfg,
                            Some(format!("Restarted CloakDoor on localhost:{port}.")),
                            cx,
                        );
                    }
                },
                cx,
            )
            .ghost();
        [tog.into_any_element(), rst.into_any_element()]
    }

    pub(super) fn commit_settings_field(
        &mut self,
        field: SettingsInputField,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            field,
            SettingsInputField::DoorPort | SettingsInputField::DailySpendUsd
        ) && self.is_any_break_ui_active(cx)
        {
            let msg = pick(
                field == SettingsInputField::DoorPort,
                "BreakUI preview active — real CloakDoor port unchanged.",
                "BreakUI preview active — real Spend Guard cap unchanged.",
            );
            self.sync_settings_door_banner(msg.into(), cx);
            return;
        }
        if field == SettingsInputField::DailySpendUsd
            && (!self.primary_settings_action_allowed(cx)
                || self.service.has_external_readonly_host())
        {
            return;
        }
        let (applied, saved) = self.update_settings_both_checked(cx, |ui, p| {
            let ok = ui.save_input_field(field, p);
            (ok.then_some((p.door_port, p.daily_cap_micro_usd)), ok)
        });
        if let Some((port, cap)) = applied {
            match field {
                SettingsInputField::DoorPort if saved => {
                    self.apply_door_port_from_settings(port, cx)
                }
                SettingsInputField::DailySpendUsd => {
                    if saved
                        || cap
                            < self
                                .service
                                .door_gateway_spend_policy()
                                .daily_limit_micro_usd
                    {
                        self.service.door_gateway_apply_config(DoorGatewayConfig {
                            daily_cap_micro_usd: Some(cap),
                            ..Default::default()
                        });
                    }
                }
                SettingsInputField::RemoteHostAddr if saved => w.close_dialog(cx),
                _ => {}
            }
        }
    }

    pub(super) fn apply_door_pref(
        &mut self,
        cover: Option<bool>,
        rewrite: Option<FirewallRewriteMode>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_any_break_ui_active(cx) {
            let cfg = DoorGatewayConfig {
                cover_traffic: cover,
                rewrite_mode: rewrite,
                ..Default::default()
            };
            self.apply_door_config_from_ui(cfg, None, cx);
        }
    }

    /// Runs a Tokio-backed async Settings op via `spawn_guarded` with per-slot monotonic gen & abort.
    pub(super) fn spawn_settings_guarded<T: Send + 'static>(
        &self,
        slot: AsyncSlot,
        work: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let db = self.service.db_path();
        let (my_gen, abort) = SettingsGlobal::bump_slot(&self.window_id, &db, slot, true, cx);
        let wid = self.window_id.clone();
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            (&abort, None),
            move |ws, cx| {
                (SettingsGlobal::slot_gen(&ws.window_id, slot, cx) == Some(my_gen))
                    .then(|| GuardToken::from_session(ws.session.read(cx), my_gen, None, false))?
            },
            work,
            move |ws, out, cx| {
                if SettingsGlobal::finish_slot_if_current(&wid, slot, my_gen, cx) {
                    apply(ws, out, cx);
                }
            },
        );
        if !ok {
            SettingsGlobal::finish_slot_if_current(&self.window_id, slot, my_gen, cx);
        }
        ok
    }

    /// Runs a GPUI `background_executor` async task guarded by per-slot monotonic gen + lock check.
    pub(super) fn spawn_settings_bg_guarded<T: Send + 'static>(
        &self,
        slot: AsyncSlot,
        require_unlocked: bool,
        work: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        let db = self.service.db_path();
        let (my_gen, _) = SettingsGlobal::bump_slot(&self.window_id, &db, slot, true, cx);
        let bg = cx.background_executor().spawn(work);
        cx.spawn(async move |owner, cx| {
            let out = bg.await;
            let _ = owner.update(cx, |ws, cx| {
                if SettingsGlobal::finish_slot_if_current(&ws.window_id, slot, my_gen, cx)
                    && (!require_unlocked || ws.service.snapshot().is_ok_and(|s| !s.locked))
                {
                    apply(ws, out, cx);
                }
            });
        })
        .detach();
        my_gen
    }
}
