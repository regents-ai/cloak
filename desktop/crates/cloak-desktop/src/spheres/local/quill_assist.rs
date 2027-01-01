//! Each mode keeps its own unsent draft. Only the owner can use a suggestion.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{
    assist::{Brief, Suggestion},
    desk::Mode,
};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::{
    component::{Sizable as _, button::Button},
    *,
};

#[derive(Default, Clone)]
pub(super) enum Page {
    #[default]
    Home,
    Options,
    Example,
    Assist(Brief, Reply),
}

#[derive(Clone)]
pub(super) enum Reply {
    Choose,
    Chat(String),
    Desktop,
    Ready(Suggestion),
}

impl Page {
    pub(super) fn button(
        self,
        id: &'static str,
        label: &'static str,
        mode: Mode,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Button {
        Btn::v_ghost(
            id,
            label,
            move |w: &mut WorkspaceWindow, cx| w.show_predict_page(mode, self.clone(), cx),
            cx,
        )
    }
}

impl WorkspaceWindow {
    fn show_predict_page(&self, mode: Mode, page: Page, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |ui| {
            ui.predict_page[mode as usize] = page;
            ui.quill_notice = None;
        });
    }

    pub(super) fn ask_predict(
        id: impl Into<ElementId>,
        label: &'static str,
        mode: Mode,
        topic: String,
        date: String,
        cx: &mut Context<Self>,
    ) -> Button {
        Btn::view(
            id,
            label,
            Btn::Primary,
            topic.is_empty(),
            move |this: &mut Self, cx| this.open_ai_draft(mode, &topic, &date, cx),
            cx,
        )
        .small()
        .h_8()
    }

    pub(super) fn open_ai_draft(
        &self,
        mode: Mode,
        topic: &str,
        date: &str,
        cx: &mut Context<Self>,
    ) {
        match Brief::new(mode, topic, date) {
            Ok(b) => self.show_predict_page(mode, Page::Assist(b, Reply::Choose), cx),
            Err(e) => self.update_local_ui(cx, |ui| ui.quill_notice = Some(e)),
        }
    }

    fn predict_chat(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.bind_chat_thread(&id, w, cx);
        self.navigate_with_return(
            "Predict",
            self.current_destination(cx),
            CloakDestination::Chat { item_id: Some(id) },
            w,
            cx,
        );
    }

    fn receive_prediction(&self, brief: &Brief, reply: Option<String>, cx: &mut Context<Self>) {
        let mode = brief.mode;
        self.update_local_ui(cx, |ui| {
            let Page::Assist(active, Reply::Desktop) = &ui.predict_page[mode as usize] else {
                return;
            };
            if ui.quill_mode != Some(mode) || active.target() != brief.target() {
                return;
            }
            match reply
                .as_deref()
                .ok_or_else(|| "No reply yet. Paste your agent’s answer here.".to_owned())
                .and_then(|s| brief.parse(s))
            {
                Ok(s) => {
                    ui.predict_page[mode as usize] = Page::Assist(brief.clone(), Reply::Ready(s));
                    ui.quill_notice = None;
                }
                Err(e) => ui.quill_notice = Some(e),
            }
        });
    }

    fn request_prediction(
        &mut self,
        b: &Brief,
        cloud: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        self.saved_work.update(cx, |e, cx| e.sync(w, cx));
        if let Some(id) = self.service.workspace_open_predict_draft(b, cloud) {
            self.show_predict_page(b.mode, Page::Assist(b.clone(), Reply::Chat(id.clone())), cx);
            self.predict_chat(id, w, cx);
        } else {
            self.update_local_ui(cx, |ui| {
                ui.quill_notice =
                    Some("This chat is unavailable with your connection settings.".into())
            });
        }
    }

    fn check_prediction(&self, b: Brief, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let service = self.service.clone();
        let key = b.target();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { service.quill_desktop_reply(&key) })
                .await;
            let _ = this.update(cx, |this, cx| this.receive_prediction(&b, reply, cx));
        })
        .detach();
    }

    pub(super) fn predict_assist(&self, b: Brief, reply: Reply, cx: &mut Context<Self>) -> Div {
        let mode = b.mode;
        let mut panel = UiSurface::col()
            .gap_3()
            .child(UiSurface::heading_sm(b.topic.clone()));
        let mut bar = UiSurface::row_wrap();
        match reply {
            Reply::Choose => {
                panel = panel.child(UiSurface::quiet_wrap(
                    "Choose where to open a new chat. You can edit the question before sending it.",
                    cx,
                ));
                for (id, label, cloud) in [
                    ("predict-local", "Open local chat", false),
                    ("predict-cloud", "Open cloud chat", true),
                ] {
                    let brief = b.clone();
                    bar = bar.child(
                        Btn::v_win_act(
                            id,
                            label,
                            if cloud { Btn::Secondary } else { Btn::Primary },
                            move |this: &mut Self, w, cx| {
                                this.request_prediction(&brief, cloud, w, cx)
                            },
                            cx,
                        )
                        .small()
                        .h_8(),
                    );
                }
                bar = bar.child(
                    Btn::view(
                        "predict-desktop",
                        "Copy prompt",
                        Btn::Ghost,
                        false,
                        move |this: &mut Self, cx| {
                            if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    b.desktop_request(),
                                ));
                                let page = Page::Assist(b.clone(), Reply::Desktop);
                                this.show_predict_page(mode, page, cx);
                            }
                        },
                        cx,
                    )
                    .small()
                    .h_8(),
                );
            }
            Reply::Desktop => {
                panel = panel.child(UiSurface::quiet_wrap(
                    "Paste the prompt into ChatGPT or Claude, then copy the reply and paste it here.",
                    cx,
                ));
                let brief = b.clone();
                bar = bar.child(Btn::v_primary(
                    "predict-paste",
                    "Paste reply",
                    false,
                    move |this: &mut Self, cx| {
                        if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                            let text = cx.read_from_clipboard().and_then(|item| item.text());
                            this.receive_prediction(&brief, text, cx);
                        }
                    },
                    cx,
                ));
                if mode.watches() {
                    bar = bar.child(Btn::v_ghost(
                        "predict-inbox",
                        "Check connected agent",
                        move |this: &mut Self, cx| this.check_prediction(b.clone(), cx),
                        cx,
                    ));
                }
            }
            Reply::Chat(id) => {
                if let Some(t) = self.service.workspace_thread_by_id(&id) {
                    if let Some(message) = t.messages.last().filter(|m| {
                        m.role == "assistant" && !m.streaming && m.completion_status.is_none()
                    }) {
                        match b.parse_chat(&message.content) {
                            Ok(draft) => return Self::suggestion(b, draft, cx),
                            Err(e) => panel = panel.child(UiSurface::quiet_wrap(e, cx)),
                        }
                    }
                    if t.run_state.is_active() {
                        panel = panel.child(UiSurface::quiet("Waiting for your AI…", cx));
                    }
                    bar = bar.child(Btn::act(
                        "predict-resume",
                        "Open draft in Chat",
                        Btn::Secondary,
                        cx.listener(move |this, _, w, cx| this.predict_chat(id.clone(), w, cx)),
                    ));
                } else {
                    panel = panel.child(UiSurface::quiet_wrap(
                        "This chat is no longer available.",
                        cx,
                    ));
                }
            }
            Reply::Ready(draft) => return Self::suggestion(b, draft, cx),
        }
        UiSurface::col()
            .gap_3()
            .child(UiSurface::row_wrap().child(Page::Home.button(
                "predict-done",
                "← Back",
                mode,
                cx,
            )))
            .child(panel)
            .child(bar)
    }

    fn suggestion(b: Brief, s: Suggestion, cx: &mut Context<Self>) -> Div {
        let mode = b.mode;
        let mut panel = UiSurface::col()
            .gap_3()
            .child(UiSurface::quiet_wrap(format!("Original · {}", b.topic), cx));
        for (id, label, topic, date) in [
            ("use-question", "Use question", s.question, s.until),
            ("use-search", "Use search", s.search, None),
        ] {
            let Some(text) = topic else {
                continue;
            };
            let date = date.map(|d| d.to_string()).unwrap_or_default();
            panel = panel.child(UiSurface::heading_sm(text.clone()));
            if !date.is_empty() {
                panel = panel.child(UiSurface::quiet(format!("Through {date} UTC"), cx));
            }
            panel = panel.child(UiSurface::row_wrap().child(Btn::act(
                id,
                label,
                Btn::Secondary,
                cx.listener(move |this, _, w, cx| {
                    let fields = local_ui_entity(&this.window_id, cx).read(cx).quill_question
                        [mode as usize]
                        .clone();
                    if let Some((query, until)) = fields {
                        query.update(cx, |s, cx| s.set_value(text.clone(), w, cx));
                        if !date.is_empty() {
                            until.update(cx, |s, cx| s.set_value(date.clone(), w, cx));
                        }
                        this.show_predict_page(mode, Page::Home, cx);
                    }
                }),
            )));
        }
        let discard = Page::Home.button("predict-done", "Discard", mode, cx);
        panel.child(UiSurface::row_wrap().child(discard))
    }
}
