//! Shared Settings form facade collapsed onto Wave 1 `cloak-ui-kit`
//! (`FormPageBuilder`, `Row`, `ConfirmSheet`, `PostureBanner`, `Btn`, `UiSurface`).

use super::schema::{
    AsyncSlot, ExternalConfirmOrigin, PersistedSettings, SettingsGlobal, SettingsInputField,
    SettingsInputs, SettingsUiState,
};
use super::sections::{Sections, SettingsAnchor};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::ui_settings_spec::SettingSpec;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_platform::chrome::{CloakDestination, SettingsSubRoute};
use cloak_ui_kit::{
    AgentDetailsSpec, BrandMark, Btn, ConfirmSheet, FormPageBuilder, Format, LucideIcon,
    NoticeTone, PostureBanner, Row, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy)]
pub(super) enum BStyle {
    Def,
    Pri,
    Ghost,
    Danger,
}

pub(super) fn col(g: f32) -> Div {
    v_flex().w_full().min_w_0().gap(px(g))
}
pub(super) fn hrow(g: f32) -> Div {
    h_flex().w_full().min_w_0().items_center().gap(px(g))
}
pub(super) fn muted(sz: f32, t: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(sz))
        .text_color(cx.theme().muted_foreground)
        .child(t.into())
}

pub(super) fn info_btn(
    id: &'static str,
    title: &'static str,
    note: &'static str,
    cx: &App,
) -> impl IntoElement {
    let hid = format!("{id}-help");
    let trig = Button::new(hid.clone())
        .ghost()
        .xsmall()
        .p_0()
        .size(px(24.))
        .flex_shrink_0()
        .active(|s| s.opacity(0.88))
        .accessibility_id(hid)
        .accessibility_label(format!("About {title}"))
        .child(BrandMark::icon(LucideIcon::Info, 11.).text_color(cx.theme().muted_foreground));
    Popover::new(format!("{id}-info"))
        .trigger(trig)
        .content(move |_, w, _| {
            div()
                .w((w.viewport_size().width - px(64.)).min(px(250.)))
                .text_xs()
                .child(note)
        })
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

pub(super) fn squircle_nav_row(
    id: impl Into<ElementId>,
    (title, sub, tag): (&'static str, &'static str, &'static str),
    (ic, top, bot): (LucideIcon, u32, u32),
    narrow: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let body = v_flex()
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .gap(px(2.))
        .child(div().text_size(px(12.)).font_medium().child(title))
        .child(muted(10., sub, cx));
    let chev =
        BrandMark::icon(LucideIcon::ChevronRight, 11.).text_color(cx.theme().muted_foreground);
    Button::new(id)
        .ghost()
        .w_full()
        .h_auto()
        .px(px(10.))
        .py(px(9.))
        .accessibility_label(format!("{title}, {tag}"))
        .on_click(on_click)
        .child(
            hrow(10.)
                .child(BrandMark::squircle(ic, top, bot, 24.))
                .child(body)
                .when(!narrow, |el| el.child(muted(10., tag, cx)))
                .child(chev),
        )
        .into_any_element()
}

type ActFn<A> = fn(&mut WorkspaceWindow, A, &mut Window, &mut Context<WorkspaceWindow>);

/// Thin generic action-dispatching facade over `cloak_ui_kit::FormPageBuilder` + `Row`.
pub(super) struct Page<'a, 'b, A: Copy + 'static = ()> {
    pub ws: &'a WorkspaceWindow,
    pub cx: &'a mut Context<'b, WorkspaceWindow>,
    pub sections: Sections,
    pub narrow: bool,
    pub tips: bool,
    run: ActFn<A>,
    cur: Option<(Option<SettingsAnchor>, FormPageBuilder)>,
    page: FormPageBuilder,
}

impl<'a, 'b> Page<'a, 'b, ()> {
    pub fn plain(
        ws: &'a WorkspaceWindow,
        id: &'static str,
        sections: Sections,
        narrow: bool,
        tips: bool,
        cx: &'a mut Context<'b, WorkspaceWindow>,
    ) -> Self {
        Self::with_act(ws, id, sections, narrow, tips, |_, _, _, _| {}, cx)
    }
}

impl<'a, 'b, A: Copy + 'static> Page<'a, 'b, A> {
    pub fn with_act(
        ws: &'a WorkspaceWindow,
        id: &'static str,
        sections: Sections,
        narrow: bool,
        tips: bool,
        run: ActFn<A>,
        cx: &'a mut Context<'b, WorkspaceWindow>,
    ) -> Self {
        Self {
            ws,
            cx,
            sections,
            narrow,
            tips,
            run,
            cur: None,
            page: FormPageBuilder::new(id).gap(20.),
        }
    }

    fn flush(&mut self) {
        if let Some((a, sec)) = self.cur.take() {
            let el = sec.finish(self.cx);
            let el = match a {
                Some(x) => self.sections.mark(x, el, self.cx),
                None => el.into_any_element(),
            };
            let page = std::mem::replace(&mut self.page, FormPageBuilder::new("settings-tmp"));
            self.page = page.standalone(el, self.cx);
        }
    }

    pub fn sec(
        &mut self,
        id: &'static str,
        title: impl Into<SharedString>,
        a: Option<SettingsAnchor>,
    ) {
        self.flush();
        let t: SharedString = title.into();
        let w: SharedString = format!("{id}-wrap").into();
        let b = if t.is_empty() {
            FormPageBuilder::new(w).bare_section(id, self.cx)
        } else {
            FormPageBuilder::new(w).section(id, t, self.cx)
        };
        self.cur = Some((a, b));
    }

    pub fn sec_sub(
        &mut self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        a: Option<SettingsAnchor>,
    ) {
        self.flush();
        self.cur = Some((
            a,
            FormPageBuilder::new(format!("{id}-wrap")).section_sub(id, title, sub, self.cx),
        ));
    }

    pub fn mark_active(&mut self, active: bool) {
        if let Some((a, sec)) = self.cur.take() {
            self.cur = Some((a, sec.mark_active(active)));
        }
    }

    pub fn free(&mut self, el: impl IntoElement) {
        self.flush();
        let page = std::mem::replace(&mut self.page, FormPageBuilder::new("settings-tmp"));
        self.page = page.standalone(el, self.cx);
    }

    pub fn free_at(&mut self, a: SettingsAnchor, el: impl IntoElement) {
        let m = self.sections.mark(a, el, self.cx);
        self.free(m);
    }

    pub fn el(&mut self, el: impl IntoElement) {
        if let Some((a, sec)) = self.cur.take() {
            self.cur = Some((a, sec.row(el)));
        } else {
            self.free(el);
        }
    }

    pub fn at(&mut self, a: SettingsAnchor, el: impl IntoElement) {
        let m = self.sections.mark(a, el, self.cx);
        self.el(m);
    }

    pub fn b(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        st: BStyle,
        dis: bool,
        act: A,
    ) -> Button {
        let run = self.run;
        let b = self
            .ws
            .s_btn(id, lbl, dis, move |t, w, cx| run(t, act, w, cx), self.cx);
        match st {
            BStyle::Def => b,
            BStyle::Pri => b.primary(),
            BStyle::Ghost => b.ghost(),
            BStyle::Danger => b.danger(),
        }
    }

    pub fn btn(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        dis: bool,
        act: A,
    ) -> Button {
        self.b(id, lbl, BStyle::Def, dis, act)
    }

    pub fn sw_act(
        &mut self,
        id: &'static str,
        on: bool,
        dis: bool,
        a11y: &'static str,
        f: fn(bool) -> A,
    ) -> Switch {
        let run = self.run;
        self.ws.s_sw_w(
            id,
            on,
            dis,
            a11y,
            move |t, v, w, cx| run(t, f(v), w, cx),
            self.cx,
        )
    }

    pub fn drop_act<T: Copy + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        a11y: &'static str,
        choices: &[(&'static str, T)],
        (active, dis, small): (T, bool, bool),
        f: fn(T) -> A,
    ) -> AnyElement {
        let run = self.run;
        self.ws.dropdown(
            (id, a11y),
            choices.to_vec(),
            (active, dis, small),
            move |t, v, w, cx| run(t, f(v), w, cx),
            self.cx,
        )
    }

    pub fn choices_act<T: Copy + PartialEq + 'static>(
        &mut self,
        items: impl IntoIterator<Item = (T, String, &'static str)>,
        active: T,
        dis: bool,
        f: fn(T) -> A,
    ) -> Div {
        let run = self.run;
        self.ws.choice_bar(
            items,
            active,
            dis,
            move |t, v, w, cx| run(t, f(v), w, cx),
            self.cx,
        )
    }

    pub fn jump(
        &mut self,
        id: &'static str,
        lbl: &'static str,
        from: SettingsSubRoute,
        target: CloakDestination,
        dis: bool,
    ) -> Button {
        self.ws.s_jump(id, lbl, from, target, dis, self.cx)
    }

    pub fn link(&mut self, id: &'static str, lbl: &'static str, url: &'static str) -> Button {
        self.ws.s_link(id, lbl, url, self.cx)
    }

    fn mk_row(
        &self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        stacked: bool,
        right: impl IntoElement,
    ) -> AnyElement {
        let s: SharedString = sub.into();
        Row::new(title)
            .maybe_subtitle((!s.is_empty()).then_some(s))
            .stacked(stacked)
            .trailing(right)
            .render(self.cx)
            .into_any_element()
    }

    pub fn row(
        &mut self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        right: impl IntoElement,
    ) {
        let el = self.mk_row(title, sub, self.narrow, right);
        self.el(el);
    }

    pub fn srow(
        &mut self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        right: impl IntoElement,
    ) {
        let el = self.mk_row(title, sub, true, right);
        self.el(el);
    }

    pub fn act_row(
        &mut self,
        a: Option<SettingsAnchor>,
        (title, sub): (&'static str, impl Into<SharedString>),
        (id, lbl, dis): (&'static str, impl Into<SharedString>, bool),
        act: A,
    ) {
        let b = self.btn(id, lbl, dis, act);
        let el = self.mk_row(title, sub, self.narrow, b);
        if let Some(an) = a {
            self.at(an, el);
        } else {
            self.el(el);
        }
    }

    pub fn banner(
        &mut self,
        tone: NoticeTone,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) {
        let el = PostureBanner::note(tone, title, body, self.cx);
        self.free(el);
    }

    pub fn kv(&mut self, k: impl Into<SharedString>, v: impl Into<SharedString>) {
        let el = Row::kv(k, None, v, self.cx);
        self.el(el);
    }

    pub fn kv_sub(
        &mut self,
        k: impl Into<SharedString>,
        s: impl Into<SharedString>,
        v: impl Into<SharedString>,
    ) {
        let el = Row::kv_sub(k, s, v, self.cx);
        self.el(el);
    }

    pub fn note(&mut self, id: &'static str, text: impl Into<SharedString>, is_muted: bool) {
        let col = if is_muted {
            self.cx.theme().muted_foreground
        } else {
            self.cx.theme().foreground
        };
        self.el(div()
            .id(id)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px_3()
            .py_2()
            .text_xs()
            .text_color(col)
            .child(text.into()));
    }

    fn mk_info(
        &self,
        id: &'static str,
        title: &'static str,
        note: &'static str,
        badge: Option<AnyElement>,
        ctrl: impl IntoElement,
    ) -> AnyElement {
        hrow(4.)
            .px_3()
            .py_2p5()
            .child(
                div()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.35))
                    .font_medium()
                    .child(title),
            )
            .child(info_btn(id, title, note, self.cx))
            .children(badge)
            .child(div().flex_1())
            .child(ctrl)
            .into_any_element()
    }

    pub fn info(
        &mut self,
        id: &'static str,
        title: &'static str,
        note: &'static str,
        ctrl: impl IntoElement,
    ) {
        let el = self.mk_info(id, title, note, None, ctrl);
        self.el(el);
    }

    pub fn info_sw(
        &mut self,
        id: &'static str,
        title: &'static str,
        help: &'static str,
        on: bool,
        dis: bool,
        set: fn(&mut PersistedSettings, bool),
    ) {
        let sw = self.ws.s_sw(
            id,
            on,
            dis,
            title,
            move |t, v, cx| {
                if v != on && t.update_settings_prefs(cx, |p| set(p, v)) {
                    t.play_feedback(
                        cloak_platform::interaction_sound::InteractionSound::toggle(v),
                        cx,
                    );
                }
            },
            self.cx,
        );
        self.info(id, title, help, sw);
    }

    pub fn mk_spec(
        &self,
        spec: &'static SettingSpec,
        on: bool,
        locked: bool,
        ctrl: impl IntoElement,
    ) -> AnyElement {
        let st = if locked {
            "locked"
        } else if on {
            "on"
        } else {
            "off"
        };
        let b = AgentDetailsSpec::context_badge(
            format!("{}-agent-ctx", spec.id),
            spec.element_id,
            spec.agent_markdown(st),
            self.tips,
            self.cx,
        );
        self.mk_info(
            spec.id,
            spec.title,
            spec.human_copy(on, locked),
            b.map(IntoElement::into_any_element),
            ctrl,
        )
    }

    pub fn spec(
        &mut self,
        spec: &'static SettingSpec,
        on: bool,
        locked: bool,
        ctrl: impl IntoElement,
    ) {
        let el = self.mk_spec(spec, on, locked, ctrl);
        self.el(el);
    }

    pub fn spec_act(
        &mut self,
        spec: &'static SettingSpec,
        on: bool,
        locked: bool,
        dis: bool,
        f: fn(bool) -> A,
    ) {
        let sw = self.sw_act(spec.element_id, on, dis, spec.title, f).small();
        self.spec(spec, on, locked, sw);
    }

    pub fn spec_sw(
        &mut self,
        spec: &'static SettingSpec,
        on: bool,
        locked: bool,
        dis: bool,
        set: fn(&mut PersistedSettings, bool),
    ) {
        let sw = self.ws.s_sw(
            spec.element_id,
            on,
            dis,
            spec.title,
            move |t, v, cx| {
                t.update_settings_prefs(cx, |p| set(p, v));
            },
            self.cx,
        );
        self.spec(spec, on, locked, sw);
    }

    pub fn input_save(
        &mut self,
        title: &'static str,
        sub: Option<SharedString>,
        f: SettingsInputField,
        inps: Option<&SettingsInputs>,
        (bid, blbl, dis): (&'static str, &'static str, bool),
    ) {
        let inp = self.ws.native_input(f, inps, self.narrow, self.cx);
        let save = self.ws.s_btn(
            bid,
            blbl,
            dis,
            move |t, w, cx| t.commit_settings_field(f, w, cx),
            self.cx,
        );
        self.row(
            title,
            sub.unwrap_or_default(),
            UiSurface::bar().child(inp).child(save),
        );
    }

    pub fn keys(&mut self, rows: &[(&'static str, &'static str, &'static str)]) {
        let caps = cloak_platform::PlatformCapabilities::current();
        let tok = ThemeTokens::of(self.cx);
        for &(title, mac, other) in rows {
            let pill = muted(11., caps.pick_shortcut_label(mac, other), self.cx)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .bg(tok.control_surface)
                .border_1()
                .border_color(tok.divider)
                .line_height(px(13.))
                .font_medium()
                .flex_shrink_0();
            let el = Row::custom(title, None, pill, self.cx);
            self.el(el);
        }
    }

    pub fn door_extras(&mut self, door: &DoorGatewaySnapshot, dis: bool, err_banner: bool) {
        if door.pause_save_pending {
            let retry = self.ws.s_btn(
                "settings-retry-pause",
                "Retry",
                dis,
                |t, _, cx| {
                    if t.primary_settings_action_allowed(cx) {
                        if t.service.retry_door_pause_save().is_err() {
                            t.sync_settings_door_banner(
                                "Could not save Pause. Try again.".into(),
                                cx,
                            );
                        }
                        cx.notify();
                    }
                },
                self.cx,
            );
            self.row(
                "Pause not saved",
                "Apps are paused. They may resume when Cloak restarts.",
                retry,
            );
        }
        if let Some(err) = door.last_error.as_ref().or(door.policy_error.as_ref()) {
            if err_banner {
                let b = PostureBanner::new(NoticeTone::ErrorRed, "CloakDoor Error")
                    .body(err.clone())
                    .padded(self.cx);
                self.el(b);
            } else {
                self.note(
                    "settings-general-door-error",
                    format!("CloakDoor error: {err}"),
                    false,
                );
            }
        } else if let Some(r) = door.suspend_reason.as_ref() {
            let id = Format::pick(
                err_banner,
                "settings-door-suspended-note",
                "settings-general-door-suspended",
            );
            self.note(id, r.clone(), true);
        }
    }

    pub fn finish(mut self) -> Stateful<Div> {
        self.flush();
        self.page.finish(self.cx)
    }
}

impl WorkspaceWindow {
    pub(super) fn settings_entry<'a>(
        &self,
        cx: &'a mut App,
    ) -> (&'a SettingsUiState, &'a PersistedSettings) {
        SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx)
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

    pub(super) fn open_settings_dialog(
        &self,
        title: &'static str,
        width: f32,
        close_btn: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl Fn(&mut Self, &mut Window, &mut Context<Self>) -> (AnyElement, AnyElement) + 'static,
    ) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, w, cx| {
            let Some(ws) = owner.upgrade() else {
                return dialog;
            };
            ws.update(cx, |this, cx| {
                let (body, footer) = build(this, w, cx);
                ConfirmSheet::dialog(dialog, title, width)
                    .close_button(close_btn)
                    .child(body)
                    .footer(footer)
            })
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
        Btn::of(
            id,
            lbl,
            Btn::Ghost,
            dis,
            cx.listener(move |t, _, w, cx| f(t, w, cx)),
        )
        .with_variant(ButtonVariant::Default)
    }

    pub(super) fn s_sw_w(
        &self,
        id: &'static str,
        on: bool,
        dis: bool,
        a11y: &'static str,
        f: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Switch {
        Switch::new(id)
            .checked(on)
            .disabled(dis)
            .accessibility_id(id)
            .accessibility_label(a11y)
            .on_click(cx.listener(move |t, v: &bool, w, cx| f(t, *v, w, cx)))
    }

    pub(super) fn s_sw(
        &self,
        id: &'static str,
        on: bool,
        dis: bool,
        a11y: &'static str,
        f: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Switch {
        self.s_sw_w(id, on, dis, a11y, move |t, v, _, cx| f(t, v, cx), cx)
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

    pub(super) fn choice_bar<T: Copy + PartialEq + 'static>(
        &self,
        items: impl IntoIterator<Item = (T, String, &'static str)>,
        active: T,
        dis: bool,
        on_pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        UiSurface::row_wrap()
            .gap_1()
            .children(items.into_iter().map(move |(v, id, l)| {
                Btn::choice(
                    id,
                    l,
                    active == v,
                    cx.listener(move |t, _, w, cx| on_pick(t, v, w, cx)),
                )
                .disabled(dis)
            }))
    }

    pub(super) fn dropdown<T: Copy + PartialEq + 'static>(
        &self,
        (id, a11y): (&'static str, &'static str),
        choices: Vec<(&'static str, T)>,
        (active, dis, _small): (T, bool, bool),
        on_pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = choices
            .iter()
            .find(|(_, v)| *v == active)
            .map_or("", |(l, _)| *l);
        let owner = cx.weak_entity();
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(dis)
            .accessibility_id(id)
            .accessibility_label(a11y)
            .label(label)
            .child(BrandMark::icon(LucideIcon::ChevronsUpDown, 12.))
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |m, &(t, n)| {
                    let (ow, op) = (owner.clone(), on_pick.clone());
                    m.item(
                        PopupMenuItem::new(t)
                            .checked(n == active)
                            .on_click(move |_, w, cx| {
                                let _ = ow.update(cx, |ws, cx| op(ws, n, w, cx));
                            }),
                    )
                })
            })
            .into_any_element()
    }

    pub(super) fn native_input(
        &self,
        f: SettingsInputField,
        inps: Option<&SettingsInputs>,
        expand: bool,
        cx: &App,
    ) -> AnyElement {
        let (id, ph, _) = f.spec();
        let inner: AnyElement = match inps {
            Some(arr) => Input::new(&arr[f.idx()])
                .id(id)
                .accessibility_id(id)
                .aria_label(match f {
                    SettingsInputField::Search | SettingsInputField::RemoteHostFilter => ph,
                    SettingsInputField::DeviceLabel => "Device name",
                    SettingsInputField::RemoteHostName => "Remote host name",
                    SettingsInputField::RemoteHostAddr => "Remote host URL",
                    SettingsInputField::DoorPort => "Connected Apps port",
                    SettingsInputField::DailySpendUsd => "Daily spending limit in USD",
                })
                .when(f == SettingsInputField::Search, |i| {
                    i.appearance(false).bordered(false)
                })
                .when(f == SettingsInputField::RemoteHostFilter, |i| {
                    i.cleanable(true)
                })
                .xsmall()
                .w_full()
                .into_any_element(),
            None => UiSurface::quiet(ph, cx).into_any_element(),
        };
        if f == SettingsInputField::DoorPort {
            return div().w(px(80.)).child(inner).into_any_element();
        }
        let w = div().min_w(px(120.)).child(inner);
        if expand {
            w.flex_1().max_w_full()
        } else {
            w.w(px(220.)).max_w_full()
        }
        .into_any_element()
    }

    pub(super) fn door_btns(
        &self,
        (tid, tlbl, prim): (&'static str, &'static str, bool),
        rid: &'static str,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let tog = self.s_btn(tid, tlbl, dis, |t, _, cx| t.toggle_connected_apps(cx), cx);
        let tog = if prim { tog.primary() } else { tog };
        let rst = self
            .s_btn(
                rid,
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
        f: SettingsInputField,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use SettingsInputField as F;
        if matches!(f, F::DoorPort | F::DailySpendUsd) && self.is_any_break_ui_active(cx) {
            let m = Format::pick(
                f == F::DoorPort,
                "BreakUI preview active — real CloakDoor port unchanged.",
                "BreakUI preview active — real Spend Guard cap unchanged.",
            );
            self.sync_settings_door_banner(m.into(), cx);
            return;
        }
        if f == F::DailySpendUsd
            && (!self.primary_settings_action_allowed(cx)
                || self.service.has_external_readonly_host())
        {
            return;
        }
        let (applied, saved) = self.update_settings_both_checked(cx, |ui, p| {
            let ok = ui.save_input_field(f, p);
            (ok.then_some((p.door_port, p.daily_cap_micro_usd)), ok)
        });
        if let Some((port, cap)) = applied {
            match f {
                F::DoorPort if saved => self.apply_door_port_from_settings(port, cx),
                F::DailySpendUsd
                    if saved
                        || cap
                            < self
                                .service
                                .door_gateway_spend_policy()
                                .daily_limit_micro_usd =>
                {
                    self.service.door_gateway_apply_config(DoorGatewayConfig {
                        daily_cap_micro_usd: Some(cap),
                        ..Default::default()
                    });
                }
                F::RemoteHostAddr if saved => w.close_dialog(cx),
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
            self.apply_door_config_from_ui(
                DoorGatewayConfig {
                    cover_traffic: cover,
                    rewrite_mode: rewrite,
                    ..Default::default()
                },
                None,
                cx,
            );
        }
    }

    pub(super) fn spawn_settings_bg_guarded<T: Send + 'static>(
        &self,
        sl: AsyncSlot,
        req_unlock: bool,
        work: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        let (g, _) =
            SettingsGlobal::bump_slot(&self.window_id, &self.service.db_path(), sl, true, cx);
        let bg = cx.background_executor().spawn(work);
        cx.spawn(async move |ow, cx| {
            let out = bg.await;
            let _ = ow.update(cx, |ws, cx| {
                if SettingsGlobal::finish_slot_if_current(&ws.window_id, sl, g, cx)
                    && (!req_unlock || ws.service.snapshot().is_ok_and(|s| !s.locked))
                {
                    apply(ws, out, cx);
                }
            });
        })
        .detach();
        g
    }
}
