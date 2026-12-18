//! Encrypted multi-conversation sidebar: search, new, switch (preserving per-thread draft &
//! scroll offset), inline rename, pin, fork with fresh permissions, compact, export Markdown,
//! tombstoned delete, and clear saved vs unsaved badges (`PRD §4.1, §11.1`).

use super::popout::{self, PopOutCommand};
use super::state::ChatViewCtx;
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, ThreadSidebarSummary};
use cloak_ui_kit::{end_truncate, human_plural};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(crate) fn render_thread_sidebar(
    threads: &[ThreadSidebarSummary],
    active_thread: Option<&ConversationThread>,
    full_width: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let active_id = active_thread.map(|t| t.id.as_str()).unwrap_or("");
    let ui = view_ctx.ui;
    let saved_work = view_ctx.saved_work;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let ui_read = ui.read(cx);
    let dense = view_ctx.dense;
    let query = ui_read.search_input.read(cx).value().to_string();
    let q_norm = normalize_search_text(&query);
    let renaming_id = ui_read.renaming_thread_id.clone();
    let search_input = ui_read.search_input.clone();
    let rename_input = ui_read.rename_input.clone();
    let cached_match_ids = (!parent.read(cx).is_any_break_ui_active(cx))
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
            let matches_text = |s: &str| normalize_search_text(s).contains(&q_norm);
            matches_text(&t.title)
                || matches_text(&t.selected_model)
                || matches_text(&t.search_preview)
        })
        .collect();

    // Derive active thread banner & toggle STRICTLY from the selected thread's own `saved` flag!
    let active_saved = active_thread
        .map(|t| t.saved)
        .unwrap_or(view_ctx.ws.save_history_enabled);
    let active_save_error = active_thread
        .and_then(|t| t.persistence_error.as_deref())
        .or(view_ctx.ws.active_gate_store.last_error.as_deref());
    let default_saved = view_ctx.ws.save_history_enabled;

    v_flex()
        .id("chat-thread-sidebar")
        .when(full_width, |d| d.flex_1().min_w_0())
        .when(!full_width, |d| {
            d.w(px(if dense { 208. } else { 232. }))
                .flex_shrink_0()
                .border_r_1()
        })
        .h_full()
        .p_2p5()
        .gap_2()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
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
                        .font_semibold()
                        .child(format!(
                            "Chats ({})",
                            human_plural(filtered.len(), "thread", "threads")
                        )),
                )
                .child({
                    let svc = service.clone();
                    let sw = saved_work.clone();
                    let ui_c = ui.clone();
                    let par = parent.clone();
                    Button::new("chat-sidebar-new")
                        .xsmall()
                        .primary()
                        .label("+ New")
                        .on_click(move |_, window, cx| {
                            sw.update(cx, |e, cx| e.sync(window, cx));
                            let Some((next_id, _)) = svc.workspace_new_thread(ChatMode::Ask, None)
                            else {
                                return;
                            };
                            ui_c.update(cx, |u, cx| {
                                u.on_thread_changed(next_id.clone(), &svc, window, cx);
                                if full_width {
                                    u.sidebar_open = false;
                                }
                            });
                            par.update(cx, |w, cx| w.bind_chat_thread(&next_id, window, cx));
                        })
                }),
        )
        .child(Input::new(&search_input).id("chat-sidebar-search"))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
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
                        .child({
                            let sw = saved_work.clone();
                            let par = parent.clone();
                            let tid = active_id.to_owned();
                            Button::new("chat-toggle-save-history")
                                .xsmall()
                                .ghost()
                                .disabled(view_ctx.ws.paranoid_mode)
                                .label(if active_saved { "Turn off" } else { "Save" })
                                .on_click(move |_, window, cx| {
                                    if !tid.is_empty() {
                                        sw.update(cx, |e, cx| {
                                            e.set_saved(&tid, !active_saved, window, cx);
                                        });
                                    }
                                    par.update(cx, |_, cx| cx.notify());
                                })
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if default_saved {
                            "New chats default: Encrypted"
                        } else {
                            "New chats default: Unsaved (RAM)"
                        }),
                ),
        )
        .child(
            v_flex()
                .id("chat-thread-list-scroll")
                .flex_1()
                .min_h_0()
                .gap_1()
                .overflow_y_scroll()
                .when(filtered.is_empty(), |el| {
                    el.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("No matching conversations."),
                    )
                })
                .children(filtered.into_iter().map(|t| {
                    let is_active = t.id == active_id;
                    let tid = t.id.clone();
                    let tid_pin = t.id.clone();
                    let tid_pop = t.id.clone();
                    let tid_ren = t.id.clone();
                    let tid_fork = t.id.clone();
                    let tid_del = t.id.clone();
                    let prev_id = active_id.to_owned();
                    let is_popped_out = popout::is_thread_popped_out(&t.id, cx);
                    let is_renaming = renaming_id.as_deref() == Some(t.id.as_str());
                    let title_display = end_truncate(&t.title, 28);
                    let badge = if t.persistence_error.is_some() {
                        "Save error"
                    } else if is_popped_out {
                        "Popped out"
                    } else if t.saved {
                        "Saved"
                    } else {
                        "Unsaved"
                    };
                    let pin_mark = if t.pinned { "★ " } else { "" };

                    v_flex()
                        .id(format!("chat-thread-row-{}", t.id))
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .when(dense, |row| row.py_1())
                        .gap_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(if is_active {cx.theme().primary.opacity(0.28)}else{cx.theme().border})
                        .bg(if is_active {cx.theme().accent}else{cx.theme().background})
                        .child({
                            let svc = service.clone();
                            let sw = saved_work.clone();
                            let par = parent.clone();
                            let ui_c = ui.clone();
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    Button::new(format!("chat-select-{}", t.id))
                                        .xsmall()
                                        .ghost()
                                        .flex_1()
                                        .min_w_0()
                                        .label(format!("{pin_mark}{title_display}"))
                                        .on_click(move |_, window, cx| {
                                            if tid == prev_id {
                                                if full_width {
                                                    ui_c.update(cx, |u, cx| {
                                                        u.sidebar_open = false;
                                                        cx.notify();
                                                    });
                                                }
                                                return;
                                            }
                                            sw.update(cx, |e, cx| e.sync(window, cx));
                                            let next = svc.workspace_select_thread(&tid);
                                            let next_id = next.active_thread_id.clone();
                                            ui_c.update(cx, |u, cx| {
                                                u.on_thread_changed(
                                                    next_id.clone(),
                                                    &svc,
                                                    window,
                                                    cx,
                                                );
                                                if full_width {
                                                    u.sidebar_open = false;
                                                }
                                                cx.notify();
                                            });
                                            par.update(cx, |w, cx| {
                                                w.bind_chat_thread(&next_id, window, cx);
                                            });
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(t.mode.label()),
                                )
                        })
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
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{badge} · {} · {}",
                                            t.run_state_label,
                                            t.updated_at
                                        )),
                                ),
                        )
                        .when(is_renaming, |card| {
                            let svc = service.clone();
                            let ui_c = ui.clone();
                            let par = parent.clone();
                            let r_inp = rename_input.clone();
                            let tid_commit = t.id.clone();
                            card.child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .items_center()
                                    .child(Input::new(&r_inp).id("chat-rename-input").flex_1())
                                    .child(
                                        Button::new("chat-rename-save")
                                            .xsmall()
                                            .primary()
                                            .label("Save")
                                            .on_click(move |_, _, cx| {
                                                let val = r_inp.read(cx).value().to_string();
                                                let _ = svc.workspace_rename_thread(&tid_commit, &val);
                                                ui_c.update(cx, |u, cx| {
                                                    u.renaming_thread_id = None;
                                                    cx.notify();
                                                });
                                                par.update(cx, |_, cx| cx.notify());
                                            }),
                                    ),
                            )
                        })
                        .when(is_active, |card| {
                            let svc_p = service.clone();
                            let svc_f = service.clone();
                            let svc_c = service.clone();
                            let svc_e = service.clone();
                            let par_p = parent.clone();
                            let par_f = parent.clone();
                            let par_c = parent.clone();
                            let par_d = parent.clone();
                            let ui_r = ui.clone();
                            let ui_e = ui.clone();
                            let r_inp = rename_input.clone();
                            let cur_title = t.title.clone();
                            let pinned_now = t.pinned;
                            card.child(
                                h_flex()
                                    .w_full()
                                    .gap_1()
                                    .flex_wrap()
                                    .child({
                                        let par_pop = parent.clone();
                                        let mut btn = Button::new(format!("chat-thread-popout-{tid_pop}"))
                                            .xsmall()
                                            .label(if is_popped_out {
                                                "Focus Window"
                                            } else {
                                                "Pop Out"
                                            })
                                            .on_click(move |_, window, cx| {
                                                let tid_c = tid_pop.clone();
                                                par_pop.update(cx, |ws, cx| {
                                                    let _ = popout::execute_popout_command(
                                                        ws,
                                                        PopOutCommand::PopOutOrFocus(tid_c),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            });
                                        btn = if is_popped_out {
                                            btn.primary()
                                        } else {
                                            btn.ghost()
                                        };
                                        btn
                                    })
                                    .child(
                                        Button::new("chat-thread-pin")
                                            .xsmall()
                                            .ghost()
                                            .label(if pinned_now { "Unpin" } else { "Pin" })
                                            .on_click(move |_, _, cx| {
                                                let _ = svc_p.workspace_toggle_pin_thread(&tid_pin);
                                                par_p.update(cx, |_, cx| cx.notify());
                                            }),
                                    )
                                    .child(
                                        Button::new("chat-thread-rename")
                                            .xsmall()
                                            .ghost()
                                            .label("Rename")
                                            .on_click(move |_, window, cx| {
                                                r_inp.update(cx, |inp, cx| {
                                                    inp.set_value(cur_title.clone(), window, cx);
                                                });
                                                ui_r.update(cx, |u, cx| {
                                                    u.renaming_thread_id = Some(tid_ren.clone());
                                                    cx.notify();
                                                });
                                            }),
                                    )
                                    .child({
                                        let sw_f = saved_work.clone();
                                        let ui_f = ui.clone();
                                        Button::new("chat-thread-fork")
                                            .xsmall()
                                            .ghost()
                                            .label("Fork")
                                            .on_click(move |_, window, cx| {
                                                sw_f.update(cx, |e, cx| e.sync(window, cx));
                                                let next =
                                                    svc_f.workspace_fork_thread(&tid_fork, None);
                                                let next_id = next.active_thread_id.clone();
                                                ui_f.update(cx, |u, cx| {
                                                    u.on_thread_changed(
                                                        next_id.clone(),
                                                        &svc_f,
                                                        window,
                                                        cx,
                                                    );
                                                    if full_width {
                                                        u.sidebar_open = false;
                                                    }
                                                });
                                                par_f.update(cx, |w, cx| {
                                                    w.bind_chat_thread(&next_id, window, cx);
                                                });
                                            })
                                    })
                                    .child(
                                        Button::new("chat-thread-compact")
                                            .xsmall()
                                            .ghost()
                                            .label("Compact")
                                            .on_click(move |_, _, cx| {
                                                let _ = svc_c.workspace_compact_active_thread();
                                                par_c.update(cx, |_, cx| cx.notify());
                                            }),
                                    )
                                    .child(
                                        Button::new("chat-thread-export")
                                            .xsmall()
                                            .ghost()
                                            .label("Export")
                                            .on_click(move |_, _, cx| {
                                                let md = svc_e.workspace_export_active_markdown();
                                                cx.write_to_clipboard(ClipboardItem::new_string(md));
                                                ui_e.update(cx, |u, cx| {
                                                    u.bump_gen_and_toast(
                                                        "Copied conversation Markdown to clipboard.",
                                                    );
                                                    cx.notify();
                                                });
                                            }),
                                    )
                                    .child({
                                        let sw_d = saved_work.clone();
                                        Button::new("chat-thread-delete")
                                            .xsmall()
                                            .danger()
                                            .label("Delete")
                                            .on_click(move |_, window, cx| {
                                                sw_d.update(cx, |e, cx| {
                                                    e.delete(&tid_del, window, cx);
                                                });
                                                par_d.update(cx, |_, cx| cx.notify());
                                            })
                                    }),
                            )
                        })
                })),
        )
}
