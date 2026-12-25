//! Encrypted multi-conversation sidebar (`PRD §4.1, §11.1`).

use super::popout::{self, PopOutCommand};
use super::state::h_between;
use super::{ChatCtx, ChatViewCtx};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, ThreadSidebarSummary};
use cloak_ui_kit::{
    Btn, Format, NoticeTone, SearchInput, SidebarShell, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cmd {
    PopOut,
    Pin,
    Rename,
    Fork,
    Compact,
    Export,
    Delete,
}

fn finish_switch(ctx: &ChatCtx, next_id: String, fw: bool, w: &mut Window, cx: &mut App) {
    if fw {
        ctx.ui.update(cx, |u, _| u.sidebar_open = false);
    }
    ctx.switch_thread(next_id, w, cx);
    w.focus(&ctx.parent.read(cx).chat_input.focus_handle(cx), cx);
}

pub(crate) fn render_thread_sidebar(
    threads: &[ThreadSidebarSummary],
    active: Option<&ConversationThread>,
    fw: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let active_id = active.map_or("", |t| t.id.as_str());
    let ctx = vc.ctx();
    let ui = vc.ui.read(cx);
    let q = normalize_search_text(&ui.search_input.read(cx).value());
    let preview = vc.parent.read(cx).is_any_break_ui_active(cx);
    let cached = (!preview)
        .then_some(ui.search.matched_ids.as_ref())
        .flatten();
    let filtered: Vec<_> = threads
        .iter()
        .filter(|t| {
            q.is_empty()
                || cached.map_or_else(
                    || {
                        [&t.title, &t.selected_model, &t.search_preview]
                            .iter()
                            .any(|s| normalize_search_text(s).contains(&q))
                    },
                    |ids| ids.contains(&t.id),
                )
        })
        .collect();

    // Strictly derive active thread save banner/toggle from the selected thread's own `saved` flag.
    let saved = active.map_or(vc.ws.save_history_enabled, |t| t.saved);
    let save_err = active.and_then(|t| t.persistence_error.as_deref()).or(vc
        .ws
        .active_gate_store
        .last_error
        .as_deref());
    let (lbl, tone) = match (save_err.is_some(), saved) {
        (true, _) => ("Save failed", NoticeTone::ErrorRed),
        (false, true) => ("Saved · Encrypted", NoticeTone::LiveGreen),
        (false, false) => ("Temporary chat", NoticeTone::Neutral),
    };
    let tid_s = active_id.to_owned();
    let toggle = ctx.btn(
        "chat-toggle-save-history",
        Format::pick(saved, "Turn off", "Save"),
        Btn::Ghost,
        vc.ws.paranoid_mode || preview,
        move |c, w, cx| {
            if !tid_s.is_empty() {
                c.saved_work
                    .update(cx, |e, cx| e.set_saved(&tid_s, !saved, w, cx));
            }
            c.notify(cx);
        },
    );
    let def_note = Format::pick(
        vc.ws.save_history_enabled,
        "New chats are encrypted",
        "New chats are temporary",
    );
    let footer = UiSurface::col()
        .gap_1()
        .child(
            h_between(4.)
                .child(StatusPill::label(lbl, tone, cx).flex_1())
                .child(toggle),
        )
        .child(UiSurface::quiet(def_note, cx))
        .when(
            !vc.ws.paranoid_mode
                && active.is_some_and(cloak_desktop_service::domains::quill::eligible),
            |bar| {
                bar.child(ctx.btn(
                    "chat-quill-predictions",
                    "Predictions",
                    Btn::Ghost,
                    preview,
                    |c, w, cx| {
                        use cloak_desktop_service::domains::quill::QuillAction;
                        use cloak_platform::chrome::{CloakDestination, LocalSubRoute};
                        if !c.is_live_unlocked_normal(cx) {
                            return;
                        }
                        c.saved_work.update(cx, |e, cx| e.sync(w, cx));
                        c.parent.update(cx, |ws, cx| {
                            let to = CloakDestination::Local {
                                sub: LocalSubRoute::Skycloak,
                            };
                            ws.navigate_with_return(
                                "Chat",
                                CloakDestination::Chat { item_id: None },
                                to.clone(),
                                w,
                                cx,
                            );
                            if ws.current_local_destination(cx) == to {
                                let result = c.service.quill_action(QuillAction::Open);
                                ws.update_local_ui(cx, |ui| {
                                    ui.skycloak_notice = result.err();
                                    ui.quill_forget = None;
                                    ui.quill_filter = None;
                                });
                            }
                        });
                    },
                ))
            },
        );

    let count = filtered.len();
    let renaming = ui.s.renaming_thread_id.as_deref();
    let rows: Vec<AnyElement> = if count == 0 {
        vec![
            UiSurface::quiet("No matching conversations.", cx)
                .p_2()
                .into_any_element(),
        ]
    } else {
        filtered
            .into_iter()
            .map(|t| {
                render_row(
                    t,
                    active_id,
                    renaming == Some(t.id.as_str()),
                    &ui.rename_input,
                    fw,
                    &ctx,
                    cx,
                )
                .into_any_element()
            })
            .collect()
    };
    let new_btn = ctx.btn(
        "chat-sidebar-new",
        "+ New",
        Btn::Primary,
        preview,
        move |c, w, cx| {
            c.saved_work.update(cx, |e, cx| e.sync(w, cx));
            if let Some((next_id, _)) = c.service.workspace_new_thread(ChatMode::Ask, None) {
                finish_switch(c, next_id, fw, w, cx);
            }
        },
    );
    SidebarShell::new("chat-thread-sidebar")
        .width(244.0)
        .full_width(fw)
        .title("Chats")
        .header_action(new_btn)
        .search(SearchInput::labeled(
            "chat-sidebar-search",
            &ui.search_input,
            "Search chats",
            None,
            cx,
        ))
        .items(rows)
        .footer(footer)
        .render(cx)
}

fn run_cmd(
    cmd: Cmd,
    (tid, title): (&str, &str),
    inp: &Entity<gpui_kit::component::input::InputState>,
    fw: bool,
    ctx: &ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    match cmd {
        Cmd::PopOut => ctx.parent.update(cx, |ws, cx| {
            _ = ws.execute_popout_command(PopOutCommand::PopOutOrFocus(tid.to_owned()), w, cx)
        }),
        Cmd::Pin => {
            let _ = ctx.service.workspace_toggle_pin_thread(tid);
            ctx.notify(cx);
        }
        Cmd::Rename => {
            inp.update(cx, |i, cx| i.set_value(title.to_owned(), w, cx));
            ctx.ui_set(cx, |u| u.s.renaming_thread_id = Some(tid.to_owned()));
        }
        Cmd::Fork => {
            ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
            let next = ctx
                .service
                .workspace_fork_thread(tid, None)
                .active_thread_id;
            finish_switch(ctx, next, fw, w, cx);
        }
        Cmd::Compact => {
            let _ = ctx.service.workspace_compact_thread(tid);
            ctx.notify(cx);
        }
        Cmd::Export => {
            if let Some(text) = ctx.service.workspace_export_markdown(tid) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                ctx.toast("Copied as Markdown.", cx);
            }
        }
        Cmd::Delete => {
            ctx.saved_work.update(cx, |e, cx| e.delete(tid, w, cx));
            ctx.notify(cx);
        }
    }
}

fn render_row(
    t: &ThreadSidebarSummary,
    active_id: &str,
    renaming: bool,
    rename_inp: &Entity<gpui_kit::component::input::InputState>,
    fw: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let active = t.id == active_id;
    let preview = ctx.parent.read(cx).is_any_break_ui_active(cx);
    let popped = popout::is_thread_popped_out(&t.id, cx);
    let tok = ThemeTokens::of(cx);
    let badge = if t.persistence_error.is_some() {
        Some(("Save failed", NoticeTone::ErrorRed))
    } else if t.draft_unavailable {
        Some(("Draft unavailable", NoticeTone::SecurityOrange))
    } else if popped {
        Some(("In another window", NoticeTone::Neutral))
    } else if !matches!(t.run_state_label.as_str(), "Ready" | "Idle" | "") {
        Some((t.run_state_label.as_str(), NoticeTone::Neutral))
    } else {
        None
    };
    let title = format!(
        "{}{}",
        Format::pick(t.pinned, "★ ", ""),
        Format::end_truncate(&t.title, 28)
    );
    let (tid, prev) = (t.id.clone(), active_id.to_owned());
    let sel = ctx
        .btn(
            format!("chat-select-{}", t.id),
            title,
            Btn::Ghost,
            preview,
            move |c, w, cx| {
                if tid == prev {
                    if fw {
                        c.ui_set(cx, |u| u.sidebar_open = false);
                    }
                    return;
                }
                c.saved_work.update(cx, |e, cx| e.sync(w, cx));
                let next = c.service.workspace_select_thread(&tid).active_thread_id;
                finish_switch(c, next, fw, w, cx);
            },
        )
        .flex_1();
    let ctx_c = ctx.clone();
    let (id, name, input) = (t.id.clone(), t.title.clone(), rename_inp.clone());
    let items = [
        (Format::pick(popped, "Focus Window", "Pop Out"), Cmd::PopOut),
        (Format::pick(t.pinned, "Unpin", "Pin"), Cmd::Pin),
        ("Rename", Cmd::Rename),
        ("Fork", Cmd::Fork),
        ("Compact", Cmd::Compact),
        ("Copy as Markdown", Cmd::Export),
        ("Delete", Cmd::Delete),
    ];
    let menu = move |m: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
        items.iter().fold(m, |m, &(label, cmd)| {
            let (c, id, name, inp) = (ctx_c.clone(), id.clone(), name.clone(), input.clone());
            let item = PopupMenuItem::new(label)
                .when(cmd == Cmd::Delete, |item| item.danger())
                .disabled(preview)
                .on_click(move |_, w, cx| {
                    if !c.parent.read(cx).session.read(cx).locked
                        && !c.parent.read(cx).is_any_break_ui_active(cx)
                    {
                        run_cmd(cmd, (&id, &name), &inp, fw, &c, w, cx);
                    }
                });
            m.item(item)
        })
    };
    let mut card = UiSurface::col()
        .id(format!("chat-thread-row-{}", t.id))
        .p_1()
        .rounded_md()
        .when(active, |el| el.bg(tok.nav_active_bg))
        .child(
            h_between(4.)
                .child(sel.tooltip(format!(
                    "{} · {} · {}",
                    t.title,
                    t.mode.label(),
                    t.updated_at
                )))
                .child(
                    Button::new(format!("chat-thread-actions-{}", t.id))
                        .ghost()
                        .small()
                        .label("•••")
                        .disabled(preview)
                        .accessibility_label("Conversation actions")
                        .dropdown_menu(menu.clone()),
                ),
        )
        .when_some(badge, |card, (label, tone)| {
            card.child(StatusPill::label(label.to_owned(), tone, cx))
        });
    if renaming {
        let r_inp = rename_inp.clone();
        let tid_c = t.id.clone();
        let save = ctx.act("chat-rename-save", "Save", Btn::Primary, move |c, _, cx| {
            let _ = c
                .service
                .workspace_rename_thread(&tid_c, &r_inp.read(cx).value());
            c.ui_set(cx, |u| u.s.renaming_thread_id = None);
            c.notify(cx);
        });
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .items_center()
                .child(Input::new(rename_inp).id("chat-rename-input").flex_1())
                .child(save),
        );
    }
    div()
        .id(format!("chat-thread-actions-row-{}", t.id))
        .w_full()
        .min_w_0()
        .child(card.context_menu(menu))
}
