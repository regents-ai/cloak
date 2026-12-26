//! Personal memory and prediction controls for the Quill workspace.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::{Edit, Prediction, QuillAction, daily::Change};
use cloak_platform::chrome::{CloakDestination, LocalSubRoute, QuillSubRoute};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, NoticeTone, PageHeader, UiSurface};
use gpui_kit::component::{
    Sizable as _,
    input::{Input, InputEvent},
    scroll::{Scrollbar, ScrollbarMode},
};
use gpui_kit::*;

impl WorkspaceWindow {
    pub(crate) fn set_quill_page(&mut self, page: Option<QuillSubRoute>, cx: &mut App) {
        if self.quill_page == page {
            return;
        }
        if let Some(state) = super::state::existing_local_ui(&self.window_id, cx) {
            state.update(cx, |ui, _| {
                ui.quill_forget = None;
                ui.quill_notice = None;
                if self.quill_page == Some(QuillSubRoute::Controls) {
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

    pub(super) fn quill_control(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        action: QuillAction,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Btn::view(
            id,
            label,
            kind,
            false,
            move |this, cx| {
                if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                    return;
                }
                let result = this.service.quill_action(action.clone());
                this.update_local_ui(cx, |ui| {
                    ui.quill_forget = None;
                    if result.is_ok() {
                        match &action {
                            QuillAction::Open | QuillAction::Close => ui.close_quill_journal(),
                            QuillAction::Markets(Change::Clear) => {
                                ui.quill_sizing = None;
                                ui.quill_show_all = false;
                            }
                            _ => {}
                        }
                    }
                    ui.quill_notice = result.err();
                });
            },
            cx,
        )
    }

    pub(crate) fn render_quill_journal(
        &self,
        memory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, title, detail) = if memory {
            (
                "quill-memory-page",
                "Memory",
                "Review, correct or forget forecasts you saved on this device.",
            )
        } else {
            (
                "quill-predict-page",
                "Predict",
                "Match conversations to markets on this device. Paper sizing only. No money moves.",
            )
        };
        let mut page = FormPageBuilder::new(id)
            .standalone(PageHeader::new(title).subtitle(detail).render(cx), cx);
        if let Some(message) = super::state::bind_local_window(&self.window_id, window, cx)
            .read(cx)
            .quill_notice
            .clone()
        {
            page = page.banner(NoticeTone::Neutral, "Quill", Some(message.into()), cx);
        }
        page = page.standalone(self.quill_panel(memory, window, cx), cx);
        if memory {
            page = page.section("quill-context", "Personal context", cx);
            for (target, name, detail) in [
                (
                    LocalSubRoute::MemoryProjects,
                    "Project memory",
                    "Inspect the files and context available to your projects.",
                ),
                (
                    LocalSubRoute::AiProfile,
                    "AI profile",
                    "Review what your agent knows about you and your preferences.",
                ),
            ] {
                let open = Btn::v_win_act(
                    format!("quill-{}", target.canonical_slug()),
                    if target == LocalSubRoute::AiProfile {
                        "Open AI profile"
                    } else {
                        "Open project memory"
                    },
                    Btn::Ghost,
                    move |this, w, cx| {
                        this.navigate_with_return(
                            "Memory",
                            CloakDestination::Quill {
                                sub: QuillSubRoute::Memory,
                            },
                            CloakDestination::Local { sub: target },
                            w,
                            cx,
                        )
                    },
                    cx,
                );
                page = page.sub(name, detail, open, cx);
            }
        }
        page.finish_scroll(cx).into_any_element()
    }

    fn quill_panel(
        &self,
        memory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let card = UiSurface::card(
            if memory {
                "quill-journal"
            } else {
                "quill-predict"
            },
            cx,
        );
        let view = self.quill_display(cx);
        if memory
            && !view
                .as_ref()
                .is_some_and(|v| v.open && (!v.records.is_empty() || v.hidden_records > 0))
        {
            // Another window can close the journal or remove its last entry.
            let state = local_ui_entity(&self.window_id, cx);
            let ui = state.read(cx);
            if ui.quill_forget.is_some() || ui.quill_filter.is_some() {
                state.update(cx, |ui, _| ui.close_quill_journal());
            }
        }
        let Some(view) = view else {
            return card.child(UiSurface::quiet(
                "Quill is unavailable while locked or in Paranoid Mode.",
                cx,
            ));
        };
        let mut card = card;
        if view.cleanup_failed {
            card = card.child(UiSurface::quiet(
                "Some forecasts need cleanup. Reopen the journal to retry.",
                cx,
            ));
        }
        if !memory {
            let mut bar = UiSurface::row_wrap();
            if view.eligible {
                let status = if view.paused {
                    "Paused"
                } else if view.discover || view.research {
                    "Discovery on"
                } else {
                    "Off"
                };
                let detail = concat!(
                    "Conviction uses your sent text and voice transcripts. External Research uses completed model replies. ",
                    "Choose either or both for new turns in this chat until lock or quit."
                );
                card = card
                    .child(UiSurface::heading_sm(format!("{}  ·  {status}", view.chat)))
                    .child(UiSurface::quiet(detail, cx));
            } else {
                card = card.child(UiSurface::heading_sm("Conversation sources"))
                    .child(UiSurface::quiet("Choose a saved personal chat to match your own predictions or research from a model.",cx));
                bar = bar.child(Btn::v_win_act(
                    "quill-select-chat",
                    "Open Chat",
                    Btn::Secondary,
                    |this, w, cx| {
                        this.navigate_with_return(
                            "Predict",
                            CloakDestination::Quill {
                                sub: QuillSubRoute::Predict,
                            },
                            CloakDestination::Chat { item_id: None },
                            w,
                            cx,
                        );
                    },
                    cx,
                ));
            }
            let can_enable = view.eligible && !view.paused;
            if can_enable || view.discover {
                bar = bar.child(Self::quill_control(
                    "quill-opt-in",
                    match (can_enable, view.discover) {
                        (false, _) => "Turn off Conviction",
                        (_, true) => "Conviction · on",
                        _ => "Enable Conviction",
                    },
                    Btn::active_kind(can_enable && view.discover),
                    QuillAction::Discover(view.thread.clone(), !view.discover),
                    cx,
                ));
            }
            if can_enable || view.research {
                bar = bar.child(Self::quill_control(
                    "quill-research",
                    match (can_enable, view.research) {
                        (false, _) => "Turn off External Research",
                        (_, true) => "External Research · on",
                        _ => "Enable External Research",
                    },
                    Btn::active_kind(can_enable && view.research),
                    QuillAction::Research(view.thread, !view.research),
                    cx,
                ));
            }
            if view.paused
                || view.enabled_chats > 0
                || view.board.loaded.is_some()
                || view.board.busy
            {
                bar = bar.child(Self::quill_control(
                    "quill-pause",
                    if view.paused {
                        "Resume discovery"
                    } else {
                        "Pause all discovery"
                    },
                    Btn::Secondary,
                    QuillAction::Pause(!view.paused),
                    cx,
                ));
            }
            return card
                .child(bar)
                .child(self.quill_markets(view.board, view.paused, cx))
                .child(UiSurface::divider(cx))
                .child(self.replay_controls(cx));
        }
        card = card
            .child(UiSurface::heading_sm("Saved forecasts"))
            .child(UiSurface::quiet(
                "Only forecasts you save in Chat appear here. Close the journal to hide them.",
                cx,
            ))
            .child(UiSurface::row_wrap().child(Self::quill_control(
                "quill-memory",
                if view.open {
                    "Close journal"
                } else {
                    "Open journal"
                },
                if view.open {
                    Btn::Secondary
                } else {
                    Btn::Primary
                },
                if view.open {
                    QuillAction::Close
                } else {
                    QuillAction::Open
                },
                cx,
            )));
        if !view.open {
            return card;
        }
        if view.hidden_records > 0 {
            card = card.child(UiSurface::quiet(
                "Some forecasts are hidden while their source chats are unavailable.",
                cx,
            ));
            if view.records.is_empty() {
                return card;
            }
        }
        if view.records.is_empty() {
            return card.child(UiSurface::quiet(
                "Nothing saved yet. In Predict, enable Conviction for a saved chat. Choose Save my call on a forecast in Chat.",
                cx,
            ));
        }
        let state = local_ui_entity(&self.window_id, cx);
        let pending = state.read(cx).quill_forget;
        let unread = view.records.iter().filter(|r| r.unread).count();
        card = card.child(UiSurface::heading_sm(format!(
            "{} saved  ·  {} new",
            Format::thousands(view.records.len() as u64),
            Format::thousands(unread as u64)
        )));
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
                return card.child(UiSurface::quiet("No matching forecasts.", cx));
            }
            card = card.child(UiSurface::quiet(
                cloak_ui_kit::Format::plural(records.len(), "match", "matches"),
                cx,
            ));
        }
        // Quotes, revisions and the confirmation row have different heights.
        if records.len() <= 5 {
            return card.children(
                records
                    .iter()
                    .map(|entry| Self::forecast_row(entry, pending, cx)),
            );
        }
        let count = records.len();
        // Unseen rows need space for a fast scroll. GPUI replaces this estimate as it draws them.
        let estimate = window.rem_size() * 10.;
        let scroll = state.update(cx, |ui, _| {
            ui.quill_list
                .get_or_insert_with(|| {
                    ListState::new(count, ListAlignment::Top, estimate)
                        .with_uniform_item_height(estimate)
                })
                .clone()
        });
        if scroll.item_count() != count {
            scroll.reset_with_uniform_height(count, estimate);
        }
        let row = cx.processor(move |_, index: usize, _, cx| {
            Self::forecast_row(&records[index], pending, cx).into_any_element()
        });
        card.child(
            div()
                .id("quill-journal-list")
                .group("quill-journal")
                .relative()
                .w_full()
                .h((window.viewport_size().height * 0.55).clamp(px(200.), px(720.)))
                .child(list(scroll.clone(), row).size_full())
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .invisible()
                        .group_hover("quill-journal", |style| style.visible())
                        .child(
                            Scrollbar::vertical(&scroll)
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout(),
                        ),
                ),
        )
    }

    fn forecast_row(
        entry: &Prediction,
        pending: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = entry.id;
        let version = entry.version;
        let action = |edit| QuillAction::Edit(key, version, edit);
        let thread = entry.thread.clone();
        let mut controls = UiSurface::row_wrap().child(Btn::ghost(
            format!("quill-source-{key}"),
            "Open source chat",
            cx.listener(move |this, _, w, cx| {
                if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                    this.navigate_destination(
                        CloakDestination::Chat {
                            item_id: Some(thread.clone()),
                        },
                        w,
                        cx,
                    );
                }
            }),
        ));
        if entry.unread {
            controls = controls.child(Self::quill_control(
                format!("quill-review-{key}"),
                "Mark reviewed",
                Btn::Secondary,
                action(Edit::Review),
                cx,
            ));
        }
        if !entry.invalidated {
            controls = controls
                .child(Self::quill_control(
                    format!("quill-change-{key}"),
                    "I changed my mind",
                    Btn::Ghost,
                    action(Edit::Reverse),
                    cx,
                ))
                .child(Self::quill_control(
                    format!("quill-invalid-{key}"),
                    "I didn’t mean that",
                    Btn::Ghost,
                    action(Edit::Invalidate),
                    cx,
                ));
        } else {
            for (yes, label) in [(true, "Correct to Yes"), (false, "Correct to No")] {
                controls = controls.child(Self::quill_control(
                    format!("quill-correct-{key}-{yes}"),
                    label,
                    Btn::Secondary,
                    action(Edit::Correct(yes)),
                    cx,
                ));
            }
        }
        if pending == Some(version) {
            controls = UiSurface::row_wrap()
                .child(UiSurface::quiet(
                    "Erase this prediction and its history? The original chat stays.",
                    cx,
                ))
                .child(Self::quill_control(
                    format!("quill-confirm-{key}"),
                    "Forget permanently",
                    Btn::Danger,
                    action(Edit::Forget),
                    cx,
                ))
                .child(Btn::v_ghost(
                    format!("quill-keep-{key}"),
                    "Cancel",
                    |this, cx| this.update_local_ui(cx, |ui| ui.quill_forget = None),
                    cx,
                ));
        } else {
            controls = controls.child(Btn::v_ghost(
                format!("quill-forget-{key}"),
                "Forget",
                move |this, cx| this.update_local_ui(cx, |ui| ui.quill_forget = Some(version)),
                cx,
            ));
        }
        UiSurface::col()
            .py_2()
            .child(UiSurface::section_header(
                entry.title.clone(),
                Some(entry.source.clone().into()),
                cx,
            ))
            .child(UiSurface::selectable_text(
                format!("quill-words-{key}"),
                entry.statement.clone(),
                cx,
            ))
            .child(UiSurface::quiet(entry.history.clone(), cx))
            .child(controls)
    }
}
