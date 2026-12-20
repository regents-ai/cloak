//! Encrypted multi-conversation sidebar: search, new, switch (preserving per-thread draft &
//! scroll offset), inline rename, pin, fork with fresh permissions, compact, export Markdown,
//! tombstoned delete, and clear saved vs unsaved badges (`PRD §4.1, §11.1`).

use super::popout::{self, PopOutCommand};
use super::state::{ChatCtx, ChatViewCtx, muted_xs};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, ThreadSidebarSummary};
use cloak_ui_kit::{Btn, col, end_truncate, human_plural, pick, wrap_bar};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn finish_thread_switch(
    ctx: &ChatCtx,
    next_id: String,
    full_width: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if full_width {
        ctx.ui.update(cx, |u, _| u.sidebar_open = false);
    }
    ctx.switch_thread(next_id, window, cx);
}

pub(crate) fn render_thread_sidebar(
    threads: &[ThreadSidebarSummary],
    active_thread: Option<&ConversationThread>,
    full_width: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let active_id = active_thread.map(|t| t.id.as_str()).unwrap_or("");
    let ctx = view_ctx.ctx();
    let ui_read = view_ctx.ui.read(cx);
    let query = ui_read.search_input.read(cx).value().to_string();
    let q_norm = normalize_search_text(&query);
    let renaming_id = ui_read.renaming_thread_id.clone();
    let search_input = ui_read.search_input.clone();
    let rename_input = ui_read.rename_input.clone();
    let cached_match_ids = (!view_ctx.parent.read(cx).is_any_break_ui_active(cx))
        .then_some(ui_read.search_cache_matched_ids.as_ref())
        .flatten();

    let filtered: Vec<&ThreadSidebarSummary> = threads
        .iter()
        .filter(|t| {
            if q_norm.is_empty() {
                return true;
            }
            if let Some(ids) = cached_match_ids {
                return ids.contains(&t.id);
            }
            [&t.title, &t.selected_model, &t.search_preview]
                .iter()
                .any(|s| normalize_search_text(s).contains(&q_norm))
        })
        .collect();

    // Derive active thread banner & toggle STRICTLY from the selected thread's own `saved` flag!
    let active_saved = active_thread
        .map(|t| t.saved)
        .unwrap_or(view_ctx.ws.save_history_enabled);
    let active_save_error = active_thread
        .and_then(|t| t.persistence_error.as_deref())
        .or(view_ctx.ws.active_gate_store.last_error.as_deref());
    let tid_save = active_id.to_owned();

    let header = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_semibold()
                .child(format!(
                    "Chats ({})",
                    human_plural(filtered.len(), "thread", "threads")
                )),
        )
        .child(ctx.act(
            "chat-sidebar-new",
            "+ New",
            Btn::Primary,
            move |ctx, w, cx| {
                ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
                if let Some((next_id, _)) = ctx.service.workspace_new_thread(ChatMode::Ask, None) {
                    finish_thread_switch(ctx, next_id, full_width, w, cx);
                }
            },
        ));

    let save_status = col()
        .gap_1()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(if active_save_error.is_some() {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(if active_save_error.is_some() {
                            "This chat: Save error (RAM)"
                        } else if active_saved {
                            "This chat: Encrypted"
                        } else {
                            "This chat: Unsaved (RAM)"
                        }),
                )
                .child(ctx.btn(
                    "chat-toggle-save-history",
                    pick(active_saved, "Turn off", "Save"),
                    Btn::Ghost,
                    view_ctx.ws.paranoid_mode,
                    move |ctx, w, cx| {
                        if !tid_save.is_empty() {
                            ctx.saved_work
                                .update(cx, |e, cx| e.set_saved(&tid_save, !active_saved, w, cx));
                        }
                        ctx.notify(cx);
                    },
                )),
        )
        .child(muted_xs(
            pick(
                view_ctx.ws.save_history_enabled,
                "New chats default: Encrypted",
                "New chats default: Unsaved (RAM)",
            ),
            cx,
        ));

    v_flex()
        .id("chat-thread-sidebar")
        .when(full_width, |d| d.flex_1().min_w_0())
        .when(!full_width, |d| d.w(px(244.)).flex_shrink_0().border_r_1())
        .h_full()
        .p_2p5()
        .gap_2()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(header)
        .child(Input::new(&search_input).id("chat-sidebar-search"))
        .child(save_status)
        .child(
            v_flex()
                .id("chat-thread-list-scroll")
                .flex_1()
                .min_h_0()
                .gap_1()
                .overflow_y_scroll()
                .when(filtered.is_empty(), |el| {
                    el.child(muted_xs("No matching conversations.", cx).p_2())
                })
                .children(filtered.into_iter().map(|t| {
                    render_thread_row(
                        t,
                        active_id,
                        renaming_id.as_deref() == Some(t.id.as_str()),
                        &rename_input,
                        full_width,
                        &ctx,
                        cx,
                    )
                })),
        )
}

fn render_thread_row(
    t: &ThreadSidebarSummary,
    active_id: &str,
    is_renaming: bool,
    rename_input: &Entity<gpui_kit::component::input::InputState>,
    full_width: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let is_active = t.id == active_id;
    let is_popped_out = popout::is_thread_popped_out(&t.id, cx);
    let badge = if t.persistence_error.is_some() {
        "Save error"
    } else if is_popped_out {
        "Popped out"
    } else if t.saved {
        "Saved"
    } else {
        "Unsaved"
    };
    let select_label = format!("{}{}", pick(t.pinned, "★ ", ""), end_truncate(&t.title, 28));
    let tid = t.id.clone();
    let prev_id = active_id.to_owned();

    v_flex()
        .id(format!("chat-thread-row-{}", t.id))
        .w_full()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded_sm()
        .border_1()
        .border_color(if is_active {
            cx.theme().primary.opacity(0.28)
        } else {
            cx.theme().border
        })
        .bg(if is_active {
            cx.theme().accent
        } else {
            cx.theme().background
        })
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    ctx.act(
                        format!("chat-select-{}", t.id),
                        select_label,
                        Btn::Ghost,
                        move |ctx, w, cx| {
                            if tid == prev_id {
                                if full_width {
                                    ctx.ui.update(cx, |u, cx| {
                                        u.sidebar_open = false;
                                        cx.notify();
                                    });
                                }
                                return;
                            }
                            ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
                            let next_id =
                                ctx.service.workspace_select_thread(&tid).active_thread_id;
                            finish_thread_switch(ctx, next_id, full_width, w, cx);
                        },
                    )
                    .flex_1(),
                )
                .child(muted_xs(t.mode.label(), cx).flex_shrink_0()),
        )
        .child(
            muted_xs(
                format!("{badge} · {} · {}", t.run_state_label, t.updated_at),
                cx,
            )
            .w_full()
            .min_w_0(),
        )
        .when(is_renaming, |card| {
            let r_inp = rename_input.clone();
            let tid_commit = t.id.clone();
            card.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .child(Input::new(&r_inp).id("chat-rename-input").flex_1())
                    .child(ctx.act(
                        "chat-rename-save",
                        "Save",
                        Btn::Primary,
                        move |ctx, _, cx| {
                            let val = r_inp.read(cx).value().to_string();
                            let _ = ctx.service.workspace_rename_thread(&tid_commit, &val);
                            ctx.ui.update(cx, |u, cx| {
                                u.renaming_thread_id = None;
                                cx.notify();
                            });
                            ctx.notify(cx);
                        },
                    )),
            )
        })
        .when(is_active, |card| {
            let tid_pop = t.id.clone();
            let tid_pin = t.id.clone();
            let tid_ren = t.id.clone();
            let tid_fork = t.id.clone();
            let tid_del = t.id.clone();
            let r_inp = rename_input.clone();
            let cur_title = t.title.clone();
            let pop_kind = if is_popped_out {
                Btn::Primary
            } else {
                Btn::Ghost
            };
            card.child(
                wrap_bar()
                    .gap_1()
                    .child(ctx.act(
                        format!("chat-thread-popout-{tid_pop}"),
                        pick(is_popped_out, "Focus Window", "Pop Out"),
                        pop_kind,
                        move |ctx, w, cx| {
                            let id = tid_pop.clone();
                            ctx.parent.update(cx, |ws, cx| {
                                let _ = popout::execute_popout_command(
                                    ws,
                                    PopOutCommand::PopOutOrFocus(id),
                                    w,
                                    cx,
                                );
                            });
                        },
                    ))
                    .child(ctx.act(
                        "chat-thread-pin",
                        pick(t.pinned, "Unpin", "Pin"),
                        Btn::Ghost,
                        move |ctx, _, cx| {
                            let _ = ctx.service.workspace_toggle_pin_thread(&tid_pin);
                            ctx.notify(cx);
                        },
                    ))
                    .child(ctx.act(
                        "chat-thread-rename",
                        "Rename",
                        Btn::Ghost,
                        move |ctx, w, cx| {
                            r_inp.update(cx, |inp, cx| inp.set_value(cur_title.clone(), w, cx));
                            ctx.ui.update(cx, |u, cx| {
                                u.renaming_thread_id = Some(tid_ren.clone());
                                cx.notify();
                            });
                        },
                    ))
                    .child(
                        ctx.act("chat-thread-fork", "Fork", Btn::Ghost, move |ctx, w, cx| {
                            ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
                            let next_id = ctx
                                .service
                                .workspace_fork_thread(&tid_fork, None)
                                .active_thread_id;
                            finish_thread_switch(ctx, next_id, full_width, w, cx);
                        }),
                    )
                    .child(ctx.act(
                        "chat-thread-compact",
                        "Compact",
                        Btn::Ghost,
                        |ctx, _, cx| {
                            let _ = ctx.service.workspace_compact_active_thread();
                            ctx.notify(cx);
                        },
                    ))
                    .child(
                        ctx.act("chat-thread-export", "Export", Btn::Ghost, |ctx, _, cx| {
                            let md = ctx.service.workspace_export_active_markdown();
                            cx.write_to_clipboard(ClipboardItem::new_string(md));
                            ctx.toast("Copied conversation Markdown to clipboard.", cx);
                        }),
                    )
                    .child(ctx.act(
                        "chat-thread-delete",
                        "Delete",
                        Btn::Danger,
                        move |ctx, w, cx| {
                            ctx.saved_work.update(cx, |e, cx| e.delete(&tid_del, w, cx));
                            ctx.notify(cx);
                        },
                    )),
            )
        })
}
