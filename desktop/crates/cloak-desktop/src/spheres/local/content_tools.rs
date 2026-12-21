//! Shared primitives for Local content tools (`library`, `websites`, `notebooks`, `recipes`).

use crate::spheres::local::library::ensure_library_rag_observers;
use crate::spheres::local::state::{LocalUiState, local_ui_entity};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::storage::reject_symlink_path;
use cloak_ui_kit::{Btn, ConfirmSheet, NoticeTone, UiSurface, WindowStore};
use gpui_kit::component::{ActiveTheme as _, button::Button, input::InputState, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) type ClickCb = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub(super) fn ws_cb(
    f: impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) + 'static,
    cx: &mut Context<WorkspaceWindow>,
) -> ClickCb {
    Box::new(cx.listener(move |this, _, _, cx| f(this, cx)))
}

pub(super) fn read_input_raw(slot: &Option<Entity<InputState>>, cx: &App) -> String {
    slot.as_ref()
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_default()
}

pub(super) fn read_input_trimmed(slot: &Option<Entity<InputState>>, cx: &App) -> String {
    read_input_raw(slot, cx).trim().to_owned()
}

pub(super) fn is_regular_non_symlink(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
}

#[cfg(windows)]
pub(crate) fn reject_windows_reparse_points(path: &Path, err_msg: &str) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt as _;
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp.as_os_str());
        if matches!(comp, std::path::Component::Normal(_))
            && fs::symlink_metadata(&acc).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
        {
            return Err(err_msg.to_owned());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn reject_windows_reparse_points(_path: &Path, _err_msg: &str) -> Result<(), String> {
    Ok(())
}

pub(super) fn bordered_alert_card(
    id: Option<&'static str>,
    tone: NoticeTone,
    title: impl Into<SharedString>,
    text_id: &'static str,
    body: String,
    right: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let hdr = match right {
        Some(el) => UiSurface::bar()
            .justify_between()
            .child(UiSurface::heading_xs(title))
            .child(el),
        None => div().child(UiSurface::heading_xs(title)),
    };
    let card = v_flex()
        .w_full()
        .min_w_0()
        .px_3()
        .py_2p5()
        .gap_1p5()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(rgb(tone.border_hex(cx.theme().is_dark())))
        .child(hdr)
        .child(UiSurface::selectable_text(text_id, body, cx));
    match id {
        Some(eid) => card.id(eid).into_any_element(),
        None => card.into_any_element(),
    }
}

#[derive(IntoElement)]
pub(super) struct ClampedPreviewCard {
    prefix: &'static str,
    heading: String,
    subtitle: String,
    mono_line: String,
    body: String,
    mono_body: bool,
    primary_btn: Option<Button>,
    secondary_btn: Option<Button>,
    dismiss: (&'static str, &'static str, ClickCb),
}

impl ClampedPreviewCard {
    pub(super) fn new(
        prefix: &'static str,
        text: (String, String, String, String),
        dismiss: (&'static str, &'static str, ClickCb),
    ) -> Self {
        Self {
            prefix,
            heading: text.0,
            subtitle: text.1,
            mono_line: text.2,
            body: text.3,
            mono_body: false,
            primary_btn: None,
            secondary_btn: None,
            dismiss,
        }
    }

    pub(super) fn mono_body(mut self) -> Self {
        self.mono_body = true;
        self
    }

    pub(super) fn primary(mut self, btn: Option<Button>) -> Self {
        self.primary_btn = btn;
        self
    }

    pub(super) fn secondary(mut self, btn: Option<Button>) -> Self {
        self.secondary_btn = btn;
        self
    }
}

impl RenderOnce for ClampedPreviewCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.prefix;
        let (d_full, d_short, on_dismiss) = self.dismiss;
        let controls = UiSurface::row_wrap()
            .when_some(self.primary_btn, |bar, b| bar.child(b))
            .when_some(self.secondary_btn, |bar, b| bar.child(b))
            .child(Btn::act(
                format!("{p}-dismiss-btn"),
                WindowStore::compact_label(window, d_full, d_short),
                Btn::Ghost,
                on_dismiss,
            ));
        UiSurface::card(format!("{p}-card"), cx)
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::heading_xs(self.heading))
                    .child(controls),
            )
            .child(UiSurface::quiet(self.subtitle, cx))
            .child(UiSurface::selectable_mono(
                format!("{p}-meta"),
                self.mono_line,
                cx,
            ))
            .when(!self.body.is_empty(), |card| {
                let bid = format!("{p}-body");
                let inner = if self.mono_body {
                    UiSurface::selectable_mono(bid, self.body, cx)
                } else {
                    UiSurface::selectable_text(bid, self.body, cx)
                };
                card.child(
                    ConfirmSheet::clamped_scroll(format!("{p}-sheet"), window)
                        .p_2()
                        .rounded(px(8.))
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(inner),
                )
            })
    }
}

impl WorkspaceWindow {
    pub(super) fn ensure_content_tools_observers(&self, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        ensure_library_rag_observers(self, cx);
    }

    /// Runs `work(data_dir)` off the UI thread with monotonic generation tokens,
    /// `service_generation` parity, and a caller-provided session guard before committing state.
    pub(super) fn spawn_local_bg_guarded<T: Send + 'static, P: 'static>(
        &self,
        lane: (fn(&mut LocalUiState) -> &mut u64, u64),
        session_ok: impl Fn(&AppSession) -> bool + 'static,
        work: impl FnOnce(PathBuf) -> T + Send + 'static,
        on_state: impl FnOnce(&mut LocalUiState, T, &mut App) -> P + 'static,
        after: impl FnOnce(&mut Self, P, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (gen_slot, expected_gen) = lane;
        let data_dir = self.service.data_dir();
        let expected_svc_gen = self.session.read(cx).service_generation;
        let ui_done = local_ui_entity(&self.window_id, cx);
        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { work(data_dir) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let sess = this.session.read(cx);
                if sess.service_generation != expected_svc_gen || !session_ok(sess) {
                    return;
                }
                let post = ui_done.update(cx, |s, ui_cx| {
                    if *gen_slot(s) != expected_gen {
                        return None;
                    }
                    let res = on_state(s, out, ui_cx);
                    ui_cx.notify();
                    Some(res)
                });
                if let Some(p) = post {
                    after(this, p, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn bump_and_spawn_local_bg<T: Send + 'static>(
        &self,
        require_unlocked: bool,
        gen_slot: fn(&mut LocalUiState) -> &mut u64,
        prepare: impl FnOnce(&mut LocalUiState),
        work: impl FnOnce(PathBuf) -> T + Send + 'static,
        on_state: impl FnOnce(&mut LocalUiState, T, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let expected_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            prepare(s);
            let g = gen_slot(s);
            *g = g.saturating_add(1);
            *g
        });
        self.spawn_local_bg_guarded(
            (gen_slot, expected_gen),
            move |sess| !require_unlocked || !sess.locked,
            work,
            on_state,
            |_, (), _| {},
            cx,
        );
    }
}
