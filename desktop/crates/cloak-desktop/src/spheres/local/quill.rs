//! Personal memory and prediction controls for the Quill workspace.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_core::predict::desk::{Mode, Prepare};
use cloak_desktop_service::domains::quill::{Edit, Prediction, QuillAction, daily::Change};
use cloak_platform::chrome::{
    CloakDestination as Destination,
    LocalSubRoute::{self, AiProfile, MemoryProjects},
    QuillSubRoute, RegentsSubRoute,
};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, NoticeTone, PageHeader, UiSurface as Ui};
use gpui_kit::component::{
    Sizable as _,
    button::Button,
    input::{Input, InputEvent},
};
use gpui_kit::*;

pub(super) enum Rows {
    Journal,
    Markets,
}

impl WorkspaceWindow {
    pub(crate) fn set_quill_page(&mut self, page: Option<QuillSubRoute>, cx: &mut App) {
        if self.quill_page == page {
            return;
        }
        if let Some(state) = super::state::existing_local_ui(&self.window_id, cx) {
            state.update(cx, |ui, _| {
                ui.quill_forget = None;
                ui.quill_notice = None;
                if matches!(
                    self.quill_page,
                    Some(QuillSubRoute::Controls | QuillSubRoute::Agents)
                ) {
                    ui.quill_focus_task = None;
                }
            });
        }
        self.quill_page = page;
    }

    pub(crate) fn clear_quill_view(&self, cx: &mut App) {
        if let Some(ui) = super::state::existing_local_ui(&self.window_id, cx) {
            ui.update(cx, |ui, cx| {
                ui.clear_quill();
                cx.notify();
            });
        }
    }

    pub(super) fn quill_editable(&self, cx: &App) -> bool {
        !self.session.read(cx).locked && !self.is_any_break_ui_active(cx)
    }

    pub(super) fn quill_control(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        action: QuillAction,
        cx: &mut Context<Self>,
    ) -> Button {
        use QuillAction::{Close, Markets, Open};
        let apply = cx.listener(move |this, _, w, cx| {
            if !this.quill_editable(cx) {
                return;
            }
            let result = this.service.quill_action(action.clone());
            let state = local_ui_entity(&this.window_id, cx);
            let mode = state.read(cx).quill_mode;
            let review = matches!(
                action,
                Markets(Change::Prepare(
                    Prepare::Question(..) | Prepare::Contract(_) | Prepare::H100
                ))
            );
            if result.is_ok() && review && mode.is_some_and(Mode::markets) {
                let watches = Destination::regents_item(RegentsSubRoute::Chainagent, "watches");
                this.navigate_destination(watches, w, cx);
            }
            this.update_local_ui(cx, |ui| {
                ui.quill_forget = None;
                ui.quill_notice = result.err();
                match (&action, &ui.quill_notice, mode) {
                    (Open | Close, None, _) => ui.close_quill_journal(),
                    (Markets(Change::Clear | Change::Samples), None, Some(mode)) => {
                        ui.predict_page[mode as usize] = Default::default();
                        ui.quill_question[mode as usize] = None;
                        ui.quill_sizing = None;
                        ui.quill_markets_scroll = None;
                        ui.quill_expiry = None;
                    }
                    _ => {}
                }
            });
        });
        Btn::act(id, label, kind, apply)
    }

    pub(crate) fn render_quill_journal(
        &self,
        mode: Option<Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = super::state::bind_local_window(&self.window_id, window, cx);
        if state.read(cx).quill_mode != mode {
            state.update(cx, |ui, _| {
                ui.quill_mode = mode;
                ui.quill_notice = None;
            });
        }
        if let Some(mode) = mode {
            return self.predict_page(mode, window, cx);
        }
        let subtitle =
            "Review saved forecasts, project memory, and your AI profile on this device.";
        let header = PageHeader::new("Memory").subtitle(subtitle).render(cx);
        let mut page = FormPageBuilder::new("quill-memory-page").standalone(header, cx);
        if let Some(message) = state.read(cx).quill_notice.clone() {
            page = page.banner(NoticeTone::Neutral, "Memory", Some(message.into()), cx);
        }
        let panel = self.quill_panel(window, cx);
        page = page
            .standalone(panel, cx)
            .section("quill-context", "Personal context", cx);
        let open = |sub: LocalSubRoute, label| {
            let id = format!("quill-{}", sub.canonical_slug());
            let dest = Destination::Local { sub };
            Self::quill_link(id, label, Btn::Ghost, QuillSubRoute::Memory, dest, cx)
        };
        let projects = open(MemoryProjects, "Open project memory");
        let profile = open(AiProfile, "Open AI profile");
        let files = "Inspect the files and context available to your projects.";
        let details = "Review what your agent knows about you and your preferences.";
        page =
            page.sub("Project memory", files, projects, cx)
                .sub("AI profile", details, profile, cx);
        page.finish_scroll(cx).into_any_element()
    }

    fn quill_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut card = Ui::card("quill-journal", cx);
        let state = local_ui_entity(&self.window_id, cx);
        let view = self.quill_display(Mode::default(), cx);
        // Another window can close the journal or remove its last entry.
        let visible = view
            .as_ref()
            .is_some_and(|v| v.open && (!v.records.is_empty() || v.hidden_records > 0));
        let ui = state.read(cx);
        if !visible && (ui.quill_forget.is_some() || ui.quill_filter.is_some()) {
            state.update(cx, |ui, _| ui.close_quill_journal());
        }
        let Some(view) = view else {
            let locked = "Quill is unavailable while locked or in Paranoid Mode.";
            return card.child(Ui::quiet(locked, cx));
        };
        if view.cleanup_failed {
            let hint = "Some forecasts need cleanup. Reopen the journal to retry.";
            card = card.child(Ui::quiet(hint, cx));
        }
        let (label, kind, action) = if view.open {
            ("Close journal", Btn::Secondary, QuillAction::Close)
        } else {
            ("Open journal", Btn::Primary, QuillAction::Open)
        };
        let toggle = Self::quill_control("quill-memory", label, kind, action, cx);
        let journal_note = "Open the journal to review or forget forecasts you saved in Chat. Close it to hide them.";
        card = card
            .child(Ui::heading_sm("Saved forecasts"))
            .child(Ui::quiet(journal_note, cx))
            .child(Ui::row_wrap().child(toggle));
        if !view.open {
            return card;
        }
        if view.hidden_records > 0 {
            let hidden = "Some forecasts are hidden while their source chats are unavailable.";
            card = card.child(Ui::quiet(hidden, cx));
        } else if view.records.is_empty() {
            let hint = "In Predict options, turn on My words for a saved chat. Then choose Save my call in Chat.";
            return card.child(Ui::quiet(hint, cx));
        }
        if view.records.is_empty() {
            return card;
        }
        let pending = state.read(cx).quill_forget;
        let unread = view.records.iter().filter(|r| r.unread).count();
        let count = Format::thousands(view.records.len() as u64);
        let new = Format::thousands(unread as u64);
        card = card.child(Ui::heading_sm(format!("{count} saved  ·  {new} new")));
        let filter = state.read(cx).quill_filter.clone().unwrap_or_else(|| {
            let field = cx
                .new(|cx| cloak_ui_kit::InputCap::capped_input(window, cx, "Search forecasts", 96));
            cx.subscribe(&field, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.update_local_ui(cx, |ui| {
                        ui.quill_forget = None;
                        ui.quill_list = None;
                    });
                }
            })
            .detach();
            state.update(cx, |ui, _| ui.quill_filter = Some(field.clone()));
            field
        });
        card = card.child(
            Input::new(&filter)
                .id("quill-filter")
                .aria_label("Filter saved forecasts")
                .small()
                .cleanable(true)
                .w_full(),
        );
        let query = filter.read(cx).value().trim().to_lowercase();
        let mut records = view.records;
        if !query.is_empty() {
            records.retain(|entry| {
                let status = if entry.invalidated {
                    "withdrawn"
                } else {
                    "open"
                };
                let activity = if entry.unread { "new" } else { "reviewed" };
                let search = format!(
                    "{status} {activity} {} {} {}",
                    entry.title, entry.source, entry.statement
                )
                .to_lowercase();
                query.split_whitespace().all(|word| search.contains(word))
            });
            if records.is_empty() {
                return card.child(Ui::quiet("No matching forecasts.", cx));
            }
            card = card.child(Ui::quiet(
                Format::plural(records.len(), "match", "matches"),
                cx,
            ));
        }
        let row = move |entry: &Prediction, cx: &mut Context<Self>| {
            Self::forecast_row(entry, pending, cx)
        };
        card.children(self.quill_rows(Rows::Journal, records, row, window, cx))
    }

    // Short lists scroll with the page. For longer lists GPUI measures each
    // visible row and estimates the rest so a long scroll never skips items.
    pub(super) fn quill_rows<T: 'static>(
        &self,
        list: Rows,
        rows: Vec<T>,
        draw: impl Fn(&T, &mut Context<Self>) -> Div + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let count = rows.len();
        if count <= 5 {
            return rows
                .iter()
                .map(|r| draw(r, cx).into_any_element())
                .collect();
        }
        let state = local_ui_entity(&self.window_id, cx);
        let (id, estimate, scroll) = state.update(cx, |ui, _| {
            let (id, height, slot) = match list {
                Rows::Journal => ("quill-journal-list", 10., &mut ui.quill_list),
                Rows::Markets => ("quill-markets-list", 9., &mut ui.quill_markets_scroll),
            };
            let estimate = window.rem_size() * height;
            let scroll =
                slot.get_or_insert_with(|| ListState::new(0, ListAlignment::Top, estimate));
            (id, estimate, scroll.clone())
        });
        let render = cx.processor(move |_, i: usize, _, cx| draw(&rows[i], cx).into_any_element());
        let height = (window.viewport_size().height * 0.55).clamp(px(200.), px(720.));
        let container = div().id(id).w_full().h(height);
        vec![Self::quill_list(container, scroll, count, estimate, render).into_any_element()]
    }

    pub(super) fn predict_open_chat(id: &'static str, cx: &Context<Self>) -> Button {
        let chat = Destination::Chat { item_id: None };
        let from = QuillSubRoute::Predict;
        Self::quill_link(id, "Open Chat", Btn::Secondary, from, chat, cx)
    }

    pub(super) fn quill_source(
        id: String,
        label: &'static str,
        thread: String,
        cx: &mut Context<Self>,
    ) -> Button {
        let open = cx.listener(move |this, _, w, cx| {
            if this.quill_editable(cx) {
                let chat = Destination::Chat {
                    item_id: Some(thread.clone()),
                };
                this.navigate_destination(chat, w, cx);
            }
        });
        Btn::ghost(id, label, open)
    }

    fn forecast_row(
        entry: &Prediction,
        pending: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = entry.id;
        let version = entry.version;
        let edit = |id: String, label: &'static str, style, change, cx: &mut Context<Self>| {
            let action = QuillAction::Edit(key, version, change);
            Self::quill_control(id, label, style, action, cx)
        };
        let mut controls = Ui::row_wrap();
        let confirming = pending == Some(version);
        if confirming {
            let question = "Erase this prediction and its history? The original chat stays.";
            let id = format!("quill-confirm-{key}");
            let erase = edit(id, "Forget permanently", Btn::Danger, Edit::Forget, cx);
            controls = controls.child(Ui::quiet(question, cx)).child(erase);
        } else {
            let id = format!("quill-source-{key}");
            let source = Self::quill_source(id, "Open source chat", entry.thread.clone(), cx);
            controls = controls.child(source);
            if entry.unread {
                let id = format!("quill-review-{key}");
                let review = edit(id, "Mark reviewed", Btn::Secondary, Edit::Review, cx);
                controls = controls.child(review);
            }
            if entry.invalidated {
                for (yes, label) in [(true, "Correct to Yes"), (false, "Correct to No")] {
                    let id = format!("quill-correct-{key}-{yes}");
                    let correct = edit(id, label, Btn::Secondary, Edit::Correct(yes), cx);
                    controls = controls.child(correct);
                }
            } else {
                for (id, label, change) in [
                    ("change", "I changed my mind", Edit::Reverse),
                    ("invalid", "I didn’t mean that", Edit::Invalidate),
                ] {
                    let id = format!("quill-{id}-{key}");
                    controls = controls.child(edit(id, label, Btn::Ghost, change, cx));
                }
            }
        }
        let (name, label) = if confirming {
            ("keep", "Cancel")
        } else {
            ("forget", "Forget")
        };
        let toggle = cx.listener(move |this, _, _, cx| {
            this.update_local_ui(cx, |ui| ui.quill_forget = (!confirming).then_some(version));
        });
        let forget = Btn::ghost(format!("quill-{name}-{key}"), label, toggle);
        let title = Ui::section_header(entry.title.clone(), Some(entry.source.clone().into()), cx);
        let words = Ui::selectable_text(format!("quill-words-{key}"), entry.statement.clone(), cx);
        Ui::col()
            .py_2()
            .child(title)
            .child(words)
            .child(Ui::quiet(entry.history.clone(), cx))
            .child(controls.child(forget))
    }
}
