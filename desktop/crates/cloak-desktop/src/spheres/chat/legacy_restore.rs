//! Chat-level reviewed discovery and opt-in import of previous Cloak 0.11.x encrypted chats.
//!
//! Strictly read-only during probing (never touches Keychain / DPAPI / Secret Service), respects
//! active and legacy history-saving opt-outs, stays visibly anchored across in-flight, error,
//! and verified-completion states, and persists dismissal / clean completion so prompts do not repeat.

use super::state::banner;
use super::{ChatCtx, ChatViewCtx};
use crate::state::AppSession;
use cloak_desktop_service::domains::legacy_chat_import::{
    LegacyChatImportReport, LegacyChatSource,
};
use cloak_desktop_service::{DesktopService, LegacyChatProbe, WorkspaceAgentSnapshot};
use cloak_platform::chrome::{CloakDestination as Dest, LocalSubRoute};
use cloak_ui_kit::{Btn, ConfirmSheet, Format, NoticeTone, UiSurface};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

#[derive(Default)]
pub(crate) struct LegacyRestoreState {
    probed_svc_gen: u64,
    probed_search_rev: u64,
    probe_in_flight: bool,
    probe: Option<LegacyChatProbe>,
    import_gen: u64,
    importing: bool,
    error: Option<String>,
    report: Option<LegacyChatImportReport>,
    report_dismissed: bool,
}

impl LegacyRestoreState {
    pub(crate) fn reset_for_lock(&mut self) {
        self.probed_svc_gen = 0;
        self.probed_search_rev = 0;
        self.probe_in_flight = false;
        self.probe = None;
        self.import_gen = self.import_gen.saturating_add(1);
        self.importing = false;
        self.error = None;
        self.report = None;
        self.report_dismissed = false;
    }
}

pub(crate) fn sync_legacy_restore_probe(
    state: &Entity<LegacyRestoreState>,
    ws: &WorkspaceAgentSnapshot,
    (sess, normal_mode): (&AppSession, bool),
    (service, session_ent): (&DesktopService, &Entity<AppSession>),
    w: &Window,
    cx: &mut App,
) {
    if !normal_mode || sess.locked || ws.paranoid_mode || !ws.save_history_enabled {
        return;
    }
    let st = state.read(cx);
    if st.probe_in_flight || st.importing {
        return;
    }
    let gen_changed = st.probed_svc_gen != sess.service_generation;
    let active_banner_stale = st
        .probe
        .as_ref()
        .is_some_and(|p| p.pending_conversations > 0 && !p.dismissed)
        && st.probed_search_rev != ws.search_revision;
    if !gen_changed && !active_banner_stale {
        return;
    }
    let cap_gen = sess.service_generation;
    let cap_rev = ws.search_revision;
    let is_dev = crate::updater::current_bundle_identity(cx).is_dev;
    state.update(cx, |s, _| {
        s.probe_in_flight = true;
        s.probed_svc_gen = cap_gen;
        s.probed_search_rev = cap_rev;
    });
    let svc = service.clone();
    let w_st = state.downgrade();
    let w_sess = session_ent.downgrade();
    let wh = w.window_handle();
    cx.spawn(async move |cx| {
        let found = cx
            .background_executor()
            .spawn(async move { svc.probe_legacy_chat_history(is_dev) })
            .await;
        let ok = w_sess
            .read_with(cx, |s, _| !s.locked && s.service_generation == cap_gen)
            .unwrap_or(false);
        let updated = w_st
            .update(cx, |s, cx| {
                s.probe_in_flight = false;
                if ok && s.probed_svc_gen == cap_gen {
                    s.probe = found;
                    cx.notify();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if updated {
            let _ = wh.update(cx, |_, w, _| w.refresh());
        }
    })
    .detach();
}

fn dismiss_legacy_restore(state: &Entity<LegacyRestoreState>, ctx: &ChatCtx, cx: &mut App) {
    match ctx.service.workspace_set_legacy_restore_dismissed(true) {
        Ok(()) => {
            state.update(cx, |s, cx| {
                if let Some(p) = s.probe.as_mut() {
                    p.dismissed = true;
                }
                s.error = None;
                cx.notify();
            });
            ctx.notify(cx);
        }
        Err(err) => ctx.toast(err, cx),
    }
}

fn start_legacy_import(
    state: &Entity<LegacyRestoreState>,
    ctx: &ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    let ws = ctx.service.workspace_agent_snapshot();
    if !ctx.is_live_unlocked_normal(cx) || ws.paranoid_mode || !ws.save_history_enabled {
        return;
    }
    let cap_gen = ctx.parent.read(cx).session.read(cx).service_generation;
    let my_gen = state.update(cx, |s, cx| {
        if s.importing {
            return None;
        }
        s.import_gen = s.import_gen.saturating_add(1).max(1);
        s.importing = true;
        s.error = None;
        s.report = None;
        s.report_dismissed = false;
        cx.notify();
        Some(s.import_gen)
    });
    let Some(my_gen) = my_gen else {
        return;
    };
    let is_dev = crate::updater::current_bundle_identity(cx).is_dev;
    let svc = ctx.service.clone();
    let db_path = svc.db_path();
    let w_st = state.downgrade();
    let w_sess = ctx.parent.read(cx).session.downgrade();
    let ctx_done = ctx.clone();
    let bg = cx.background_executor().spawn(async move {
        let isolated = is_dev || svc.data_dir() != cloak_core::storage::default_data_dir();
        let dir = isolated.then(|| svc.data_dir());
        let source = LegacyChatSource::detect_for_dir(dir, None, isolated);
        svc.import_legacy_chat_history(&source, cap_gen)
    });
    w.spawn(cx, async move |cx| {
        let res = bg.await;
        let _ = cx.update(|w, cx| {
            let live = ctx_done.is_live_unlocked_normal(cx)
                && w_sess
                    .read_with(cx, |s, _| !s.locked && s.service_generation == cap_gen)
                    .unwrap_or(false);
            let mut reloaded = false;
            let _ = w_st.update(cx, |s, cx| {
                if s.import_gen != my_gen {
                    return;
                }
                s.importing = false;
                if !live {
                    return;
                }
                match res {
                    Ok(rep) => {
                        reloaded = true;
                        if rep.unreadable_entries.is_empty()
                            && let Some(p) = s.probe.as_mut()
                        {
                            p.dismissed = true;
                            p.pending_conversations = 0;
                        }
                        s.report = Some(rep);
                        s.error = None;
                        s.report_dismissed = false;
                        cx.notify();
                    }
                    Err(err) => {
                        s.error = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
            if live {
                if reloaded {
                    crate::spheres::settings::reload_persisted_settings_if_healthy(&db_path, cx);
                }
                let active_id = ctx_done.service.workspace_agent_snapshot().active_thread_id;
                let cur_id = ctx_done.ui.read(cx).active_draft_thread_id.clone();
                if !active_id.is_empty() && active_id != cur_id {
                    ctx_done.switch_thread(active_id, w, cx);
                } else {
                    ctx_done.notify(cx);
                }
            }
        });
    })
    .detach();
}

fn open_review_import_dialog(
    probe: LegacyChatProbe,
    state: Entity<LegacyRestoreState>,
    ctx: ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    let ws = ctx.service.workspace_agent_snapshot();
    if w.has_active_dialog(cx) || ws.paranoid_mode || !ws.save_history_enabled {
        return;
    }
    w.open_dialog(cx, move |d, w, cx| {
        if !ctx.is_live_unlocked_normal(cx) {
            return super::receipt_evidence::locked_dialog(
                d,
                "Unlock Cloak to review chat import.",
                cx,
            );
        }
        let ws = ctx.service.workspace_agent_snapshot();
        if ws.paranoid_mode {
            return super::receipt_evidence::locked_dialog(
                d,
                "Turn off Paranoid Mode to import saved chat history.",
                cx,
            );
        }
        if !ws.save_history_enabled {
            return super::receipt_evidence::locked_dialog(
                d,
                "Turn on Save chat history to import previous chats here.",
                cx,
            );
        }
        let p = &probe;
        let mut counts = vec![format!(
            "{} ready to import ({})",
            Format::plural(p.pending_conversations, "chat", "chats"),
            Format::bytes(p.total_bytes),
        )];
        if p.already_imported > 0 {
            counts.push(format!(
                "{} already imported (skipped without duplicates)",
                Format::plural(p.already_imported, "chat", "chats"),
            ));
        }
        if p.skipped_tombstoned > 0 {
            counts.push(format!(
                "{} previously deleted (kept deleted)",
                Format::plural(p.skipped_tombstoned, "chat", "chats"),
            ));
        }
        let pref_line = match p.chat_saving_preference {
            Some(true) => "Previous history setting: Save chats enabled (preserved).",
            Some(false) => "Previous history setting: Save chats off (opt-out preserved).",
            None => "Existing history preferences in this app are preserved.",
        };
        let body = ConfirmSheet::clamped_scroll("chat-legacy-restore-review-scroll", w)
            .gap_2p5()
            .child(UiSurface::quiet(
                "Review the previous encrypted chat store before importing. Cloak copies \
                 messages, receipts, and saved steps into encrypted storage and verifies \
                 they reopen cleanly. Original files stay untouched.",
                cx,
            ))
            .child(
                v_flex()
                    .w_full()
                    .p_2p5()
                    .gap_1()
                    .rounded(px(cloak_ui_kit::ThemeTokens::RADIUS_ROW))
                    .bg(cx.theme().secondary)
                    .child(UiSurface::heading_xs(format!(
                        "Source · {}",
                        p.store_kind.label()
                    )))
                    .child(UiSurface::selectable_mono(
                        "chat-legacy-restore-source-path",
                        p.source_path.display().to_string(),
                        cx,
                    ))
                    .children(counts.into_iter().map(|line| UiSurface::quiet(line, cx)))
                    .child(UiSurface::quiet(pref_line, cx)),
            );

        let st_imp = state.clone();
        let ctx_imp = ctx.clone();
        let st_dis = state.clone();
        let ctx_dis = ctx.clone();
        let import_lbl = format!(
            "Import {}",
            Format::plural(p.pending_conversations, "chat", "chats")
        );
        let foot = h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .child(
                Btn::ghost("chat-legacy-review-not-now", "Not now", move |_, w, cx| {
                    w.close_dialog(cx);
                    dismiss_legacy_restore(&st_dis, &ctx_dis, cx);
                })
                .small(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Btn::ghost("chat-legacy-review-cancel", "Cancel", |_, w, cx| {
                            w.close_dialog(cx);
                        })
                        .small(),
                    )
                    .child(
                        Btn::primary(
                            "chat-legacy-review-confirm",
                            import_lbl,
                            false,
                            move |_, w, cx| {
                                w.close_dialog(cx);
                                start_legacy_import(&st_imp, &ctx_imp, w, cx);
                            },
                        )
                        .small(),
                    ),
            );
        ConfirmSheet::dialog(d, "Review previous chat import", 540.)
            .w((w.viewport_size().width - px(24.)).min(px(540.)))
            .child(body)
            .footer(foot)
            .on_ok(|_, _, _| false)
    });
}

pub(crate) fn render_legacy_restore_banner(
    vc: &ChatViewCtx<'_>,
    in_break: bool,
    cx: &App,
) -> Option<AnyElement> {
    if vc.sess.locked || in_break || vc.ws.paranoid_mode {
        return None;
    }
    let st = vc.legacy_restore.read(cx);
    let state_ent = vc.legacy_restore.clone();
    let ctx = vc.ctx();

    if st.importing {
        return Some(
            banner(
                NoticeTone::InfoBlue,
                "Importing previous Cloak chats…",
                Some(
                    "Copying encrypted history, receipts, and agent steps into encrypted storage \
                     and verifying relaunch visibility. Original files stay untouched."
                        .into(),
                ),
                None,
                cx,
            )
            .id("chat-legacy-restore-importing")
            .into_any_element(),
        );
    }

    if let Some(err) = st.error.clone() {
        let st_r = state_ent.clone();
        let st_d = state_ent;
        let acts = UiSurface::row_wrap()
            .gap_1()
            .child(ctx.act(
                "chat-legacy-restore-retry",
                "Retry import",
                Btn::Primary,
                move |c, w, cx| start_legacy_import(&st_r, c, w, cx),
            ))
            .child(ctx.act(
                "chat-legacy-restore-err-dismiss",
                "Not now",
                Btn::Ghost,
                move |c, _, cx| dismiss_legacy_restore(&st_d, c, cx),
            ))
            .child(ctx.nav_btn(
                "chat-legacy-restore-err-archive",
                "Open Archive…",
                Dest::Local {
                    sub: LocalSubRoute::Archive,
                },
            ))
            .into_any_element();
        return Some(
            banner(
                NoticeTone::SecurityOrange,
                "Previous chat import stopped",
                Some(err),
                Some(acts),
                cx,
            )
            .id("chat-legacy-restore-error")
            .into_any_element(),
        );
    }

    if let Some(rep) = st.report.as_ref().filter(|_| !st.report_dismissed) {
        let st_hide = state_ent.clone();
        if !rep.unreadable_entries.is_empty() {
            let first = &rep.unreadable_entries[0];
            let st_retry = state_ent;
            let title = format!(
                "Imported {} ({} could not be read)",
                Format::plural(rep.conversations_imported, "chat", "chats"),
                Format::plural(rep.unreadable_entries.len(), "item", "items"),
            );
            let body = format!("{} {}", first.reason, first.recovery_guidance);
            let acts = UiSurface::row_wrap()
                .gap_1()
                .child(ctx.act(
                    "chat-legacy-restore-partial-retry",
                    "Retry",
                    Btn::Primary,
                    move |c, w, cx| start_legacy_import(&st_retry, c, w, cx),
                ))
                .child(ctx.nav_btn(
                    "chat-legacy-restore-partial-archive",
                    "Open Archive…",
                    Dest::Local {
                        sub: LocalSubRoute::Archive,
                    },
                ))
                .child(ctx.act(
                    "chat-legacy-restore-partial-dismiss",
                    "Not now",
                    Btn::Ghost,
                    move |c, _, cx| {
                        st_hide.update(cx, |s, cx| {
                            s.report_dismissed = true;
                            cx.notify();
                        });
                        dismiss_legacy_restore(&st_hide, c, cx);
                    },
                ))
                .into_any_element();
            return Some(
                banner(
                    NoticeTone::SecurityOrange,
                    title,
                    Some(body),
                    Some(acts),
                    cx,
                )
                .id("chat-legacy-restore-partial")
                .into_any_element(),
            );
        }
        let title = if rep.conversations_imported > 0 {
            format!(
                "Imported {} from previous Cloak",
                Format::plural(rep.conversations_imported, "chat", "chats")
            )
        } else {
            format!(
                "All {} already imported (no duplicates created)",
                Format::plural(rep.conversations_already_present, "chat", "chats")
            )
        };
        let mut details = vec![
            Format::plural(rep.messages_imported, "message", "messages"),
            format!(
                "{} verified after reopen",
                rep.transcripts_visible_after_relaunch
            ),
            "originals untouched".into(),
        ];
        if rep.conversations_already_present > 0 && rep.conversations_imported > 0 {
            details.push(format!(
                "{} already present",
                rep.conversations_already_present
            ));
        }
        let dismiss = ctx
            .act(
                "chat-legacy-restore-done-dismiss",
                "Dismiss",
                Btn::Ghost,
                move |c, _, cx| {
                    st_hide.update(cx, |s, cx| {
                        s.report_dismissed = true;
                        cx.notify();
                    });
                    c.notify(cx);
                },
            )
            .into_any_element();
        return Some(
            banner(
                NoticeTone::LiveGreen,
                title,
                Some(details.join(" · ")),
                Some(dismiss),
                cx,
            )
            .id("chat-legacy-restore-done")
            .into_any_element(),
        );
    }

    let probe = st.probe.as_ref()?;
    if !vc.ws.save_history_enabled
        || probe.dismissed
        || probe.pending_conversations == 0
        || probe.chat_saving_preference == Some(false)
    {
        return None;
    }

    let p_review = probe.clone();
    let st_rev = state_ent.clone();
    let st_dis = state_ent;
    let title = format!(
        "Previous Cloak history found ({})",
        Format::plural(probe.pending_conversations, "chat", "chats")
    );
    let body = format!(
        "{} ({}) in {}. Review before importing — originals stay untouched.",
        probe.store_kind.label(),
        Format::bytes(probe.total_bytes),
        Format::middle_truncate(&probe.source_path.display().to_string(), 48),
    );
    let acts = UiSurface::row_wrap()
        .gap_1()
        .child(ctx.act(
            "chat-legacy-restore-review",
            "Review & Import…",
            Btn::Primary,
            move |c, w, cx| {
                open_review_import_dialog(p_review.clone(), st_rev.clone(), c.clone(), w, cx);
            },
        ))
        .child(ctx.act(
            "chat-legacy-restore-not-now",
            "Not now",
            Btn::Ghost,
            move |c, _, cx| dismiss_legacy_restore(&st_dis, c, cx),
        ))
        .child(ctx.nav_btn(
            "chat-legacy-restore-open-archive",
            "Archive…",
            Dest::Local {
                sub: LocalSubRoute::Archive,
            },
        ))
        .into_any_element();
    Some(
        banner(NoticeTone::InfoBlue, title, Some(body), Some(acts), cx)
            .id("chat-legacy-restore-prompt")
            .into_any_element(),
    )
}
