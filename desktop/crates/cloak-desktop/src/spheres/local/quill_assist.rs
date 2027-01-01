//! Each mode keeps its own unsent draft. Only the owner can use a suggestion.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{
    assist::{Brief, Suggestion},
    desk::Mode,
};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{Btn, UiSurface as Ui};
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
        let go = cx.listener(move |w, _, _, cx| w.show_predict_page(mode, self.clone(), cx));
        Btn::ghost(id, label, go)
    }
}

impl WorkspaceWindow {
    pub(super) fn show_predict_page(&self, mode: Mode, page: Page, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |ui| {
            ui.predict_page[mode as usize] = page;
            ui.quill_notice = None;
        });
    }

    pub(super) fn refine_prediction(
        id: impl Into<ElementId>,
        mode: Mode,
        topic: String,
        date: String,
        cx: &mut Context<Self>,
    ) -> Button {
        let empty = topic.is_empty();
        let open = cx.listener(move |this, _, _, cx| this.open_ai_draft(mode, &topic, &date, cx));
        Btn::of(id, "Refine with AI", Btn::Primary, empty, open)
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
        if !self.quill_editable(cx) {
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
        if !self.quill_editable(cx) {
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
        let mut panel = Ui::col().gap_3().child(Ui::heading_sm(b.topic.clone()));
        let mut bar = Ui::row_wrap();
        match reply {
            Reply::Choose => {
                panel = panel.child(Ui::quiet_wrap(
                    "Choose where to open a new chat. You can edit the question before sending it.",
                    cx,
                ));
                for (id, label, cloud) in [
                    ("predict-local", "Open local chat", false),
                    ("predict-cloud", "Open cloud chat", true),
                ] {
                    let brief = b.clone();
                    let style = if cloud { Btn::Secondary } else { Btn::Primary };
                    let open = cx.listener(move |this, _, w, cx| {
                        this.request_prediction(&brief, cloud, w, cx)
                    });
                    bar = bar.child(Btn::act(id, label, style, open).small().h_8());
                }
                let copy = cx.listener(move |this, _, _, cx| {
                    if this.quill_editable(cx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(b.desktop_request()));
                        this.show_predict_page(mode, Page::Assist(b.clone(), Reply::Desktop), cx);
                    }
                });
                let button = Btn::ghost("predict-desktop", "Copy prompt", copy);
                bar = bar.child(button.small().h_8());
            }
            Reply::Desktop => {
                panel = panel.child(Ui::quiet_wrap(
                    "Paste the prompt into ChatGPT or Claude, then copy the reply and paste it here.",
                    cx,
                ));
                let brief = b.clone();
                let paste = cx.listener(move |this, _, _, cx| {
                    if this.quill_editable(cx) {
                        let text = cx.read_from_clipboard().and_then(|item| item.text());
                        this.receive_prediction(&brief, text, cx);
                    }
                });
                bar = bar.child(Btn::act(
                    "predict-paste",
                    "Paste reply",
                    Btn::Primary,
                    paste,
                ));
                if mode.watches() {
                    let check =
                        cx.listener(move |this, _, _, cx| this.check_prediction(b.clone(), cx));
                    bar = bar.child(Btn::ghost("predict-inbox", "Check connected agent", check));
                }
            }
            Reply::Chat(id) => {
                if let Some(t) = self.service.workspace_thread_by_id(&id) {
                    if let Some(message) = t.messages.last().filter(|m| {
                        m.role == "assistant" && !m.streaming && m.completion_status.is_none()
                    }) {
                        match b.parse_chat(&message.content) {
                            Ok(draft) => return Self::suggestion(b, draft, cx),
                            Err(e) => panel = panel.child(Ui::quiet_wrap(e, cx)),
                        }
                    }
                    if t.run_state.is_active() {
                        panel = panel.child(Ui::quiet("Waiting for your AI…", cx));
                    }
                    let resume =
                        cx.listener(move |this, _, w, cx| this.predict_chat(id.clone(), w, cx));
                    let button = Btn::act(
                        "predict-resume",
                        "Open draft in Chat",
                        Btn::Secondary,
                        resume,
                    );
                    bar = bar.child(button);
                } else {
                    panel = panel.child(Ui::quiet_wrap("This chat is no longer available.", cx));
                }
            }
            Reply::Ready(draft) => return Self::suggestion(b, draft, cx),
        }
        let back = Page::Home.button("predict-done", "← Back", mode, cx);
        Ui::col()
            .gap_3()
            .child(Ui::row_wrap().child(back))
            .child(panel)
            .child(bar)
    }

    fn suggestion(b: Brief, s: Suggestion, cx: &mut Context<Self>) -> Div {
        let mode = b.mode;
        let mut panel = Ui::col()
            .gap_3()
            .child(Ui::quiet_wrap(format!("Original · {}", b.topic), cx));
        for (id, label, topic, date) in [
            ("use-question", "Use question", s.question, s.until),
            ("use-search", "Use search", s.search, None),
        ] {
            let Some(text) = topic else {
                continue;
            };
            let date = date.map(|d| d.to_string()).unwrap_or_default();
            panel = panel.child(Ui::heading_sm(text.clone()));
            if !date.is_empty() {
                panel = panel.child(Ui::quiet(format!("Through {date} UTC"), cx));
            }
            let use_draft = cx.listener(move |this, _, w, cx| {
                let state = local_ui_entity(&this.window_id, cx);
                if let Some((query, until)) = state.read(cx).quill_question[mode as usize].clone() {
                    query.update(cx, |s, cx| s.set_value(text.clone(), w, cx));
                    if !date.is_empty() {
                        until.update(cx, |s, cx| s.set_value(date.clone(), w, cx));
                    }
                    this.show_predict_page(mode, Page::Home, cx);
                }
            });
            let accept = Btn::act(id, label, Btn::Secondary, use_draft);
            panel = panel.child(Ui::row_wrap().child(accept));
        }
        let discard = Page::Home.button("predict-done", "Discard", mode, cx);
        panel.child(Ui::row_wrap().child(discard))
    }
}
