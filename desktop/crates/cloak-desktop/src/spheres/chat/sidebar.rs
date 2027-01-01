//! Encrypted multi-conversation sidebar (`PRD §4.1, §11.1`).

use super::popout::{self, PopOutCommand};
use super::state::h_between;
use super::{ChatCtx, ChatViewCtx};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, ThreadSidebarSummary};
use cloak_platform::interaction_sound::InteractionSound;
use cloak_ui_kit::{
    BrandMark, Btn, Format, LucideIcon, NavRow, NoticeTone, SearchInput, SidebarShell, StatusPill,
    UiSurface,
};
use gpui_kit::base::input::{Enter, Escape};
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

const SIDEBAR_VIRTUAL_THRESHOLD: usize = 12;

fn row_badge(t: &ThreadSidebarSummary, popped: bool) -> Option<(&str, NoticeTone)> {
    if t.persistence_error.is_some() {
        Some(("Save failed", NoticeTone::ErrorRed))
    } else if t.draft_unavailable {
        Some(("Draft unavailable", NoticeTone::SecurityOrange))
    } else if popped {
        Some(("In another window", NoticeTone::Neutral))
    } else if !matches!(t.run_state_label.as_str(), "Ready" | "Idle" | "") {
        Some((t.run_state_label.as_str(), NoticeTone::Neutral))
    } else {
        None
    }
}

fn sidebar_hashes(
    q: &str,
    rows: &[ThreadSidebarSummary],
    renaming_id: Option<&str>,
    cx: &App,
) -> (u64, u64) {
    let mut qh = DefaultHasher::new();
    q.hash(&mut qh);
    let mut lh = DefaultHasher::new();
    rows.len().hash(&mut lh);
    renaming_id.hash(&mut lh);
    for (ix, t) in rows.iter().enumerate() {
        let popped = popout::is_thread_popped_out(&t.id, cx);
        if row_badge(t, popped).is_some() {
            ix.hash(&mut lh);
        }
    }
    (qh.finish(), lh.finish())
}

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
    let cached = ui.search.matched_ids.as_ref().filter(|_| !preview);
    let filtered: Vec<ThreadSidebarSummary> = threads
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
        .cloned()
        .collect();
    let rows: Vec<AnyElement> = if filtered.is_empty() {
        let label = if q.is_empty() {
            "No chats yet"
        } else if !preview && cached.is_none() {
            "Searching…"
        } else {
            "No matching chats"
        };
        vec![UiSurface::quiet(label, cx).p_2().into_any_element()]
    } else if filtered.len() <= SIDEBAR_VIRTUAL_THRESHOLD {
        filtered
            .iter()
            .map(|t| render_row(t, t.id == active_id, fw, &ctx, cx).into_any_element())
            .collect()
    } else {
        let sig = sidebar_hashes(&q, &filtered, ui.s.renaming_thread_id.as_deref(), cx);
        let scroll = ui.sidebar_list.clone();
        let prev = ui.sidebar_sig.get();
        if scroll.item_count() != filtered.len() || prev.0 != sig.0 {
            scroll.reset_with_uniform_height(filtered.len(), px(34.));
        } else if prev.1 != sig.1 {
            scroll.remeasure();
        }
        ui.sidebar_sig.set(sig);
        let data = Rc::new(filtered);
        let active_owned = active_id.to_owned();
        let list_ctx = ctx.clone();
        let vlist = list(scroll, move |ix, _, cx| {
            let Some(t) = data.get(ix) else {
                return div().into_any_element();
            };
            div()
                .w_full()
                .min_w_0()
                .pb(px(3.))
                .child(render_row(t, t.id == active_owned, fw, &list_ctx, cx))
                .into_any_element()
        })
        .size_full();
        vec![
            div()
                .id("chat-thread-virtual-list")
                .flex_1()
                .min_h(px(120.))
                .w_full()
                .child(vlist)
                .into_any_element(),
        ]
    };

    // Keep the active thread's current state at the composer; label the sidebar control
    // by what it changes.
    let saved = active.map_or(vc.ws.save_history_enabled, |t| t.saved);
    let save_err = active.and_then(|t| t.persistence_error.as_deref()).or(vc
        .ws
        .active_gate_store
        .last_error
        .as_deref());
    let tid_s = active_id.to_owned();
    let toggle_lbl = Format::pick(saved, "Stop saving chat", "Save this chat");
    let toggle = ctx
        .btn(
            "chat-toggle-save-history",
            toggle_lbl,
            Btn::Ghost,
            vc.ws.paranoid_mode || preview || tid_s.is_empty(),
            move |c, w, cx| {
                if !tid_s.is_empty() {
                    c.saved_work
                        .update(cx, |e, cx| e.set_saved(&tid_s, !saved, w, cx));
                }
                c.notify(cx);
            },
        )
        .tooltip(Format::pick(
            saved,
            "Make this conversation temporary",
            "Encrypt and save this conversation on disk",
        ));
    let def_note = if vc.ws.paranoid_mode {
        "Paranoid Mode keeps chats temporary"
    } else if vc.ws.save_history_enabled {
        "Default for new chats: encrypted"
    } else {
        "Default for new chats: temporary"
    };
    let footer = UiSurface::col()
        .gap_1()
        .child(
            h_between(4.)
                .when(save_err.is_some(), |r| {
                    r.child(StatusPill::label("Save failed", NoticeTone::ErrorRed, cx))
                })
                .child(toggle),
        )
        .child(UiSurface::quiet(def_note, cx))
        .when(
            !vc.ws.paranoid_mode
                && active.is_some_and(cloak_desktop_service::domains::quill::eligible),
            |bar| {
                bar.child(ctx.btn(
                    "chat-quill-predictions",
                    "Predict",
                    Btn::Ghost,
                    preview,
                    |c, w, cx| {
                        use cloak_platform::chrome::{CloakDestination, QuillSubRoute};
                        if !c.is_live_unlocked_normal(cx) {
                            return;
                        }
                        c.saved_work.update(cx, |e, cx| e.sync(w, cx));
                        c.parent.update(cx, |ws, cx| {
                            let from = ws.current_destination(cx);
                            ws.navigate_with_return(
                                "Chat",
                                from,
                                CloakDestination::Quill {
                                    sub: QuillSubRoute::Predict,
                                },
                                w,
                                cx,
                            );
                        });
                    },
                ))
            },
        );

    let new_btn = ctx.btn(
        "chat-sidebar-new",
        "+ New",
        Btn::Primary,
        preview,
        move |c, w, cx| {
            c.saved_work.update(cx, |e, cx| e.sync(w, cx));
            if let Some((next_id, _)) = c.service.workspace_new_thread(ChatMode::Ask, None) {
                finish_switch(c, next_id, fw, w, cx);
                c.parent
                    .update(cx, |ws, cx| ws.play_feedback(InteractionSound::New, cx));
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
            let updated = ctx.service.workspace_toggle_pin_thread(tid);
            if let Some(row) = updated.thread_summaries.iter().find(|row| row.id == tid) {
                ctx.parent.update(cx, |ws, cx| {
                    ws.play_feedback(InteractionSound::toggle(row.pinned), cx)
                });
            }
            ctx.notify(cx);
        }
        Cmd::Rename => {
            ctx.ui_set(cx, |u| u.s.renaming_thread_id = Some(tid.to_owned()));
            ctx.ui.read(cx).rename_input.clone().update(cx, |i, cx| {
                i.set_value(title.to_owned(), w, cx);
                i.focus(w, cx);
                i.select_all(w, cx);
            });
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
    active: bool,
    fw: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let preview = ctx.parent.read(cx).is_any_break_ui_active(cx);
    let popped = popout::is_thread_popped_out(&t.id, cx);
    let badge = row_badge(t, popped);
    let tid = t.id.clone();
    let selection = ctx.clone();
    let sel = NavRow::new(
        format!("chat-select-{}", t.id),
        t.title.clone(),
        move |_, w, cx| {
            let c = &selection;
            if active {
                if fw {
                    c.ui_set(cx, |u| u.sidebar_open = false);
                }
                return;
            }
            c.saved_work.update(cx, |e, cx| e.sync(w, cx));
            let next = c.service.workspace_select_thread(&tid).active_thread_id;
            // A clicked row already matches. Refresh results for its draft without erasing the query.
            c.ui_set(cx, |u| u.search.clear());
            finish_switch(c, next, fw, w, cx);
        },
    )
    .disabled(preview)
    .selected(active)
    .pinned(t.pinned)
    .a11y(format!(
        "{} · {} · {}{}",
        t.title,
        t.mode.label(),
        t.updated_at,
        if t.pinned { " · Pinned" } else { "" },
    ))
    .tooltip(t.title.clone());
    let ctx_c = ctx.clone();
    let (id, name) = (t.id.clone(), t.title.clone());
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
            let (c, id, name) = (ctx_c.clone(), id.clone(), name.clone());
            let item = PopupMenuItem::new(label)
                .when(cmd == Cmd::Delete, |item| item.danger())
                .disabled(preview)
                .on_click(move |_, w, cx| {
                    if c.is_live_unlocked_normal(cx) {
                        run_cmd(cmd, (&id, &name), fw, &c, w, cx);
                    }
                });
            m.item(item)
        })
    };
    let mut card = UiSurface::col()
        .id(format!("chat-thread-row-{}", t.id))
        .child(
            sel.trailing(
                Button::new(format!("chat-thread-actions-{}", t.id))
                    .ghost()
                    .xsmall()
                    .size(px(26.))
                    .p_0()
                    .child(BrandMark::icon(LucideIcon::Ellipsis, 15.))
                    .disabled(preview)
                    .accessibility_label("Conversation actions")
                    .tooltip("Conversation actions")
                    .dropdown_menu(menu.clone()),
            )
            .render(cx),
        )
        .when_some(badge, |card, (label, tone)| {
            card.child(
                div()
                    .pl_2()
                    .child(StatusPill::label(label.to_owned(), tone, cx)),
            )
        });
    let ui = ctx.ui.read(cx);
    if ui.s.renaming_thread_id.as_ref() == Some(&t.id) {
        let commit = ctx.clone();
        let cancel = ctx.clone();
        let save = ctx.btn(
            "chat-rename-save",
            "Rename",
            Btn::Primary,
            ui.rename_input.read(cx).value().trim().is_empty(),
            |c, _, cx| save_title(c, cx),
        );
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .items_center()
                .on_action(move |_: &Enter, _, cx| save_title(&commit, cx))
                .on_action(move |_: &Escape, _, cx| {
                    cancel.ui_set(cx, |u| u.s.renaming_thread_id = None);
                })
                .child(
                    Input::new(&ui.rename_input)
                        .id("chat-rename-input")
                        .aria_label("Chat title")
                        .flex_1()
                        .min_w_0(),
                )
                .child(save),
        );
    }
    div()
        .id(format!("chat-thread-actions-row-{}", t.id))
        .w_full()
        .min_w_0()
        .child(card.context_menu(menu))
}

fn save_title(ctx: &ChatCtx, cx: &mut App) {
    let ui = ctx.ui.read(cx);
    let title = ui.rename_input.read(cx).value();
    if let Some(id) = &ui.s.renaming_thread_id
        && !title.trim().is_empty()
    {
        ctx.service.workspace_rename_thread(id, &title);
        ctx.ui_set(cx, |u| u.s.renaming_thread_id = None);
        ctx.notify(cx);
    }
}
