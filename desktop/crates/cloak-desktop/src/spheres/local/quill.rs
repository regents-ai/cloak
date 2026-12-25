//! Quill lives alongside the existing agent supervision controls.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::{Edit, QuillAction};
use cloak_platform::chrome::CloakDestination;
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::component::{
    Sizable as _,
    input::{Input, InputEvent},
};
use gpui_kit::*;

impl WorkspaceWindow {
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
                    if matches!(
                        action,
                        QuillAction::Open
                            | QuillAction::Close
                            | QuillAction::Edit(_, _, Edit::Forget)
                    ) {
                        ui.quill_filter = None;
                    }
                    ui.skycloak_notice = result.err();
                });
            },
            cx,
        )
    }

    pub(super) fn quill_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let card = UiSurface::card("quill-predict", cx).child(UiSurface::section_header(
            "Quill (Predict)",
            Some(
                "Match today’s conversations on this device. Paper bets only. No money moves."
                    .into(),
            ),
            cx,
        ));
        let Some(view) = self.service.quill_view() else {
            return card.child(UiSurface::quiet(
                "Quill is unavailable while locked or in Paranoid Mode.",
                cx,
            ));
        };
        let mut card = card;
        if view.cleanup_failed {
            card = card.child(UiSurface::quiet(
                "Memory cleanup needs attention. Reopen memory to retry.",
                cx,
            ));
        }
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
            if !view.paused {
                bar = bar
                    .child(Self::quill_control(
                        "quill-opt-in",
                        if view.discover {
                            "Conviction · on"
                        } else {
                            "Enable Conviction"
                        },
                        Btn::active_kind(view.discover),
                        QuillAction::Discover(view.thread.clone(), !view.discover),
                        cx,
                    ))
                    .child(Self::quill_control(
                        "quill-research",
                        if view.research {
                            "External Research · on"
                        } else {
                            "Enable External Research"
                        },
                        Btn::active_kind(view.research),
                        QuillAction::Research(view.thread, !view.research),
                        cx,
                    ));
            }
        } else {
            card = card.child(UiSurface::quiet(
                "Select a saved personal chat to enable predictions.",
                cx,
            ));
        }
        if view.paused || view.enabled_chats > 0 || view.board.loaded.is_some() || view.board.busy {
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
        bar = bar.child(Self::quill_control(
            "quill-memory",
            if view.open {
                "Close memory"
            } else {
                "Open memory"
            },
            Btn::Secondary,
            if view.open {
                QuillAction::Close
            } else {
                QuillAction::Open
            },
            cx,
        ));
        card = card
            .child(bar)
            .child(self.quill_markets(view.board, view.paused, cx))
            .child(self.replay_controls(cx));
        if !view.open {
            return card;
        }
        if view.records.is_empty() {
            return card.child(UiSurface::quiet(
                concat!(
                    "No saved predictions. With Conviction on, try “I think Atlas 4 will be public by January 31, 2030.” ",
                    "Then choose Save my call in Chat."
                ),
                cx,
            ));
        }
        let pending = local_ui_entity(&self.window_id, cx).read(cx).quill_forget;
        let unread = view.records.iter().filter(|r| r.unread).count();
        card = card.child(UiSurface::heading_sm(format!(
            "Memory  ·  {} saved  ·  {unread} new",
            view.records.len()
        )));
        let state = local_ui_entity(&self.window_id, cx);
        let filter = state.read(cx).quill_filter.clone().unwrap_or_else(|| {
            let field = cx.new(|cx| {
                cloak_ui_kit::InputCap::capped_input(
                    window,
                    cx,
                    "Filter by subject, date, chat or status",
                    96,
                )
            });
            cx.subscribe(&field, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify()
                }
            })
            .detach();
            state.update(cx, |ui, _| ui.quill_filter = Some(field.clone()));
            field
        });
        card = card.child(Input::new(&filter).small().w_full());
        let query = filter.read(cx).value().trim().to_lowercase();
        let mut found = false;
        for entry in view.records {
            let status = if entry.invalidated {
                "withdrawn"
            } else {
                "open"
            };
            let activity = if entry.unread { "new" } else { "reviewed" };
            let search =
                format!("{status} {activity} {} {}", entry.title, entry.source).to_lowercase();
            if !query.split_whitespace().all(|word| search.contains(word)) {
                continue;
            }
            found = true;
            let key = entry.id;
            let version = entry.version;
            let action = |edit| QuillAction::Edit(key, version, edit);
            let thread = entry.thread;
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
            card = card
                .child(UiSurface::section_header(
                    entry.title,
                    Some(entry.source.into()),
                    cx,
                ))
                .child(UiSurface::selectable_text(
                    format!("quill-words-{key}"),
                    entry.statement,
                    cx,
                ))
                .child(UiSurface::quiet(entry.history, cx))
                .child(controls);
        }
        if !found {
            card = card.child(UiSurface::quiet(
                "No matching predictions. Clear the filter to see all.",
                cx,
            ));
        }
        card
    }
}
