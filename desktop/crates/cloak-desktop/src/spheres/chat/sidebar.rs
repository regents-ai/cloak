//! Encrypted multi-conversation sidebar (`PRD §4.1, §11.1`).

use super::popout::{self, PopOutCommand};
use super::state::{ChatCtx, ChatViewCtx, h_between};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, ThreadSidebarSummary};
use cloak_ui_kit::{
    Btn, Format, NoticeTone, SearchInput, SidebarShell, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::component::{h_flex, input::Input};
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

const CMDS: &[(&str, &str, Cmd)] = &[
    ("chat-thread-rename", "Rename", Cmd::Rename),
    ("chat-thread-fork", "Fork", Cmd::Fork),
    ("chat-thread-compact", "Compact", Cmd::Compact),
    ("chat-thread-export", "Export", Cmd::Export),
    ("chat-thread-delete", "Delete", Cmd::Delete),
];

fn finish_switch(ctx: &ChatCtx, next_id: String, fw: bool, w: &mut Window, cx: &mut App) {
    if fw {
        ctx.ui.update(cx, |u, _| u.sidebar_open = false);
    }
    ctx.switch_thread(next_id, w, cx);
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
    let cached = (!vc.parent.read(cx).is_any_break_ui_active(cx))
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
        (true, _) => ("This chat: Save error (RAM)", NoticeTone::ErrorRed),
        (false, true) => ("This chat: Encrypted", NoticeTone::LiveGreen),
        (false, false) => ("This chat: Unsaved (RAM)", NoticeTone::Neutral),
    };
    let tid_s = active_id.to_owned();
    let toggle = ctx.btn(
        "chat-toggle-save-history",
        Format::pick(saved, "Turn off", "Save"),
        Btn::Ghost,
        vc.ws.paranoid_mode,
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
        "New chats default: Encrypted",
        "New chats default: Unsaved (RAM)",
    );
    let footer = UiSurface::col()
        .gap_1()
        .child(
            h_between(4.)
                .child(StatusPill::label(lbl, tone, cx).flex_1())
                .child(toggle),
        )
        .child(UiSurface::quiet(def_note, cx));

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
    let new_btn = ctx.act(
        "chat-sidebar-new",
        "+ New",
        Btn::Primary,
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
        .title(format!(
            "Chats ({})",
            Format::plural(count, "thread", "threads")
        ))
        .header_action(new_btn)
        .search(SearchInput::field(
            "chat-sidebar-search",
            &ui.search_input,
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
            _ = popout::execute_popout_command(
                ws,
                PopOutCommand::PopOutOrFocus(tid.to_owned()),
                w,
                cx,
            )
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
            let _ = ctx.service.workspace_compact_active_thread();
            ctx.notify(cx);
        }
        Cmd::Export => {
            cx.write_to_clipboard(ClipboardItem::new_string(
                ctx.service.workspace_export_active_markdown(),
            ));
            ctx.toast("Copied conversation Markdown to clipboard.", cx);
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
    let popped = popout::is_thread_popped_out(&t.id, cx);
    let tok = ThemeTokens::of(cx);
    let badge = if t.persistence_error.is_some() {
        "Save error"
    } else if popped {
        "Popped out"
    } else {
        Format::pick(t.saved, "Saved", "Unsaved")
    };
    let title = format!(
        "{}{}",
        Format::pick(t.pinned, "★ ", ""),
        Format::end_truncate(&t.title, 28)
    );
    let (tid, prev) = (t.id.clone(), active_id.to_owned());
    let sel = ctx
        .act(
            format!("chat-select-{}", t.id),
            title,
            Btn::Ghost,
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
    let meta = UiSurface::quiet(
        format!("{badge} · {} · {}", t.run_state_label, t.updated_at),
        cx,
    )
    .w_full()
    .min_w_0()
    .font_features(ThemeTokens::tabular_nums());
    let mut card = UiSurface::rounded(format!("chat-thread-row-{}", t.id), cx)
        .p_2()
        .gap_1()
        .border_color(if active {
            tok.accent.opacity(0.28)
        } else {
            tok.border_subtle
        })
        .bg(if active {
            tok.nav_active_bg
        } else {
            tok.canvas
        })
        .child(
            h_between(4.)
                .child(sel)
                .child(UiSurface::quiet(t.mode.label(), cx).flex_shrink_0()),
        )
        .child(meta);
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
    if active {
        let mk = |id: String, lbl: &'static str, kind: Btn, cmd: Cmd| {
            let tid = t.id.clone();
            let ttl = t.title.clone();
            let inp = rename_inp.clone();
            ctx.act(id, lbl, kind, move |c, w, cx| {
                run_cmd(cmd, (&tid, &ttl), &inp, fw, c, w, cx)
            })
        };
        let mut bar = UiSurface::bar()
            .gap_1()
            .child(mk(
                format!("chat-thread-popout-{}", t.id),
                Format::pick(popped, "Focus Window", "Pop Out"),
                if popped { Btn::Primary } else { Btn::Ghost },
                Cmd::PopOut,
            ))
            .child(mk(
                "chat-thread-pin".into(),
                Format::pick(t.pinned, "Unpin", "Pin"),
                Btn::Ghost,
                Cmd::Pin,
            ));
        for &(id, lbl, cmd) in CMDS {
            bar = bar.child(mk(
                id.into(),
                lbl,
                if cmd == Cmd::Delete {
                    Btn::Danger
                } else {
                    Btn::Ghost
                },
                cmd,
            ));
        }
        card = card.child(bar);
    }
    card
}
