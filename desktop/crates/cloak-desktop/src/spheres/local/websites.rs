//! `Local -> Websites` pure GPUI state, lifecycle observer, and rendering.
//!
//! All `cloak-web` helper discovery, IPv4/IPv6 + DNS SSRF validation, bounded capture
//! execution, `websites/` owner-only persistence, and SQLite FTS5 RAG indexing live in
//! `cloak_desktop_service::domains::local_runtime::websites`.

use crate::spheres::local::break_ui::websites_for_mode;
use crate::spheres::local::content_tools::{
    ClampedPreviewCard, bordered_alert_card, read_input_raw, read_input_trimmed, ws_cb,
};
use crate::spheres::local::registry::{
    direct_downloads_allowed, render_inline_mode_switch_bar, render_virtual_or_empty, vrow_line,
};
use crate::spheres::local::state::{
    ActiveWebsiteImportHandle, LocalUiState, OpenedWebsiteView, SavedWebsiteRecord,
    WebsiteImportPhase, WebsiteImportScope, WebsitePage, WebsitePreview, WebsiteSearchHit,
    local_ui_entity,
};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::local_runtime::websites::{
    SavedWebsiteEntry, WebsitePageRecord, WebsitePreviewRecord, WebsiteSearchMatch,
    load_saved_websites_readonly as svc_load_websites, parse_website_import_url,
    read_saved_website_pages as svc_read_pages, remove_saved_website as svc_remove_website,
    run_cloak_web_import as svc_run_import, save_website_snapshot as svc_save_snapshot,
    search_saved_websites_offline as svc_search_websites,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, Format, NoticeTone, PageHeader, PostureBanner, PrivacyBadgeTone, Row,
    SearchInput, UiSurface,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn page_count_label(count: usize) -> String {
    Format::plural(count, "page", "pages")
}

fn website_record_meta(rec: &SavedWebsiteRecord) -> String {
    let pages = page_count_label(rec.page_count);
    let status = match (rec.indexed, &rec.index_error) {
        (true, _) => "searchable".into(),
        (false, Some(err)) => format!("not indexed ({})", Format::end_truncate(err, 48)),
        (false, None) => "not indexed".into(),
    };
    format!("Saved offline · {pages} · {status}")
}

fn page_from_svc(p: WebsitePageRecord) -> WebsitePage {
    WebsitePage {
        url: p.url,
        title: p.title,
        text: p.text,
    }
}

fn preview_to_svc(p: &WebsitePreview) -> WebsitePreviewRecord {
    WebsitePreviewRecord {
        pages: p
            .pages
            .iter()
            .map(|pg| WebsitePageRecord {
                url: pg.url.clone(),
                title: pg.title.clone(),
                text: pg.text.clone(),
            })
            .collect(),
        warnings: p.warnings.clone(),
    }
}

fn preview_from_svc(p: WebsitePreviewRecord) -> WebsitePreview {
    WebsitePreview {
        pages: p.pages.into_iter().map(page_from_svc).collect(),
        warnings: p.warnings,
    }
}

fn record_from_svc(r: SavedWebsiteEntry) -> SavedWebsiteRecord {
    SavedWebsiteRecord {
        id: r.id,
        url: r.url,
        title: r.title,
        page_count: r.page_count,
        saved_at: r.saved_at,
        indexed: r.indexed,
        rag_folder_id: r.rag_folder_id,
        index_error: r.index_error,
    }
}

fn record_to_svc(r: &SavedWebsiteRecord) -> SavedWebsiteEntry {
    SavedWebsiteEntry {
        id: r.id.clone(),
        url: r.url.clone(),
        title: r.title.clone(),
        page_count: r.page_count,
        saved_at: r.saved_at.clone(),
        indexed: r.indexed,
        rag_folder_id: r.rag_folder_id.clone(),
        index_error: r.index_error.clone(),
    }
}

fn hit_from_svc(h: WebsiteSearchMatch) -> WebsiteSearchHit {
    WebsiteSearchHit {
        record_id: h.record_id,
        site_title: h.site_title,
        site_url: h.site_url,
        page_ix: h.page_ix,
        citation: h.citation,
        snippet: h.snippet,
    }
}

enum SiteRowItem {
    Live(SavedWebsiteRecord),
    Preview((String, String, String)),
}

impl WebsiteImportPhase {
    fn is_saving(&self) -> bool {
        matches!(self, Self::Preview { saving: true, .. })
    }
}

fn advance_generation(counter: &mut u64) -> u64 {
    *counter = counter.saturating_add(1);
    *counter
}

impl LocalUiState {
    fn set_website_library(&mut self, records: Vec<SavedWebsiteRecord>, notice: Option<String>) {
        self.website_library_loading = false;
        self.website_library_loaded = true;
        self.website_records = records;
        self.website_store_notice = notice;
    }

    fn fail_website_import(&mut self, url: String, scope: WebsiteImportScope, message: String) {
        self.status_notice = Some(message.clone());
        self.website_import_phase = WebsiteImportPhase::Failed {
            url,
            scope,
            message,
        };
    }

    fn show_website_preview(
        &mut self,
        url: String,
        scope: WebsiteImportScope,
        preview: WebsitePreview,
    ) {
        let pages = page_count_label(preview.pages.len());
        self.website_import_phase = WebsiteImportPhase::Preview {
            url,
            scope,
            preview,
            saving: false,
        };
        self.status_notice = Some(format!(
            "Preview ready ({pages}). Review and click Save Snapshot to store on disk."
        ));
    }

    fn discard_website_preview(&mut self) {
        if let WebsiteImportPhase::Preview { saving: false, .. } = self.website_import_phase {
            advance_generation(&mut self.website_save_gen);
            self.website_import_phase = WebsiteImportPhase::Idle;
            self.status_notice = Some("Discarded website preview without saving.".into());
        }
    }

    fn apply_website_change(
        &mut self,
        records: Vec<SavedWebsiteRecord>,
        removed: Option<&str>,
        notice: String,
    ) -> Option<String> {
        advance_generation(&mut self.website_load_gen);
        self.set_website_library(records, None);
        let close_reader = if let Some(id) = removed {
            self.website_search_hits.retain(|h| h.record_id != id);
            self.website_opened
                .as_ref()
                .is_some_and(|v| v.record.id == id)
        } else {
            self.website_import_phase = WebsiteImportPhase::Idle;
            true
        };
        if close_reader {
            advance_generation(&mut self.website_open_gen);
            self.website_opened = None;
        }
        self.status_notice = Some(notice);
        (!self.website_search_query.trim().is_empty()).then(|| self.website_search_query.clone())
    }
}

impl WorkspaceWindow {
    /// Supplies the completed capture without running the website helper or resolving DNS.
    #[cfg(feature = "fixture-pilot")]
    pub fn stage_website_preview_fixture(
        &self,
        url: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> serde_json::Result<()> {
        let preview = serde_json::from_value(payload)?;
        self.update_local_ui(cx, |s| {
            s.show_website_preview(url.to_owned(), s.website_scope, preview)
        });
        Ok(())
    }

    #[cfg(feature = "fixture-pilot")]
    pub fn stage_active_import_fixture(
        &self,
        cx: &mut Context<Self>,
    ) -> (Arc<AtomicBool>, smol::channel::Sender<()>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (done, finished) = smol::channel::bounded(1);
        self.update_local_ui(cx, |s| {
            s.website_import_phase = WebsiteImportPhase::InProgress {
                handle: ActiveWebsiteImportHandle {
                    url: "https://capture.invalid/".into(),
                    scope: s.website_scope,
                    cancel: Arc::clone(&cancel),
                    finished,
                },
            };
        });
        (cancel, done)
    }

    fn websites_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn sync_websites_readonly(&self, force: bool, cx: &mut Context<Self>) {
        let st = local_ui_entity(&self.window_id, cx).read(cx);
        if (!force && (st.website_library_loaded || st.website_library_loading))
            || self.websites_locked(cx)
        {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.website_load_gen,
            |s| s.website_library_loading = true,
            |dir| {
                let (recs, note) = svc_load_websites(&dir);
                (recs.into_iter().map(record_from_svc).collect(), note)
            },
            |s, (records, notice), _| s.set_website_library(records, notice),
            cx,
        );
    }

    fn start_website_import(
        &mut self,
        raw_url: String,
        scope: WebsiteImportScope,
        cx: &mut Context<Self>,
    ) {
        self.ensure_content_tools_observers(cx);
        let ui = local_ui_entity(&self.window_id, cx);
        if ui.read(cx).website_import_phase.is_saving() || !self.require_local_downloads_allowed(cx)
        {
            return;
        }
        let trimmed = raw_url.trim().to_owned();
        if let Err(msg) = parse_website_import_url(&trimmed) {
            return self.update_local_ui(cx, |s| s.fail_website_import(trimmed, scope, msg));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (done, finished) = smol::channel::bounded(1);
        let exp_gen = ui.update(cx, |s, _| {
            let gen_id = advance_generation(&mut s.website_import_gen);
            advance_generation(&mut s.website_save_gen);
            s.website_import_phase = WebsiteImportPhase::InProgress {
                handle: ActiveWebsiteImportHandle {
                    url: trimmed.clone(),
                    scope,
                    cancel: Arc::clone(&cancel),
                    finished,
                },
            };
            s.status_notice = Some(format!(
                "Capturing {} preview via cloak-web…",
                Format::middle_truncate(&trimmed, 52)
            ));
            gen_id
        });
        cx.notify();
        let (url_bg, cancel_chk) = (trimmed.clone(), Arc::clone(&cancel));
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_import_gen, exp_gen),
            move |sess| {
                !sess.locked
                    && direct_downloads_allowed(
                        sess.security_profile,
                        sess.offline_session_enforced,
                    )
                    && !cancel_chk.load(Ordering::Acquire)
            },
            move |dir| {
                let _done = done;
                svc_run_import(&dir, &url_bg, scope.cli_arg(), cancel)
                    .map(|opt| opt.map(preview_from_svc))
            },
            move |s, outcome, _| match outcome {
                Ok(Some(preview)) => s.show_website_preview(trimmed, scope, preview),
                Ok(None) => s.website_import_phase = WebsiteImportPhase::Idle,
                Err(msg) => s.fail_website_import(trimmed, scope, msg),
            },
            |_, (), _| {},
            cx,
        );
    }

    fn cancel_website_import(&self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            advance_generation(&mut s.website_import_gen);
            s.website_import_phase = WebsiteImportPhase::Idle;
            s.status_notice = Some("Cancelled website capture.".into());
        });
    }

    fn requery_websites_if_needed(&mut self, query: Option<String>, cx: &mut Context<Self>) {
        if let Some(q) = query {
            self.launch_website_search(q, cx);
        }
    }

    fn website_edit_blocked(&self, action: &str, cx: &mut Context<Self>) -> bool {
        let blocked = self.websites_locked(cx) || self.is_any_break_ui_active(cx);
        if blocked {
            let notice = format!("Unlock Cloak and exit preview mode before {action}.");
            self.update_local_ui(cx, |s| s.status_notice = Some(notice));
        }
        blocked
    }

    fn commit_website_preview(&self, cx: &mut Context<Self>) {
        if self.website_edit_blocked("saving a website snapshot", cx) {
            return;
        }
        let pending = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            let WebsiteImportPhase::Preview {
                url,
                preview,
                saving,
                ..
            } = &mut s.website_import_phase
            else {
                return None;
            };
            if *saving {
                return None;
            }
            *saving = true;
            let gen_id = advance_generation(&mut s.website_save_gen);
            Some((gen_id, url.clone(), preview.clone()))
        });
        let Some((exp_gen, url, preview)) = pending else {
            return;
        };
        cx.notify();
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_save_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| {
                let svc_preview = preview_to_svc(&preview);
                svc_save_snapshot(&dir, &url, &svc_preview).map(|(rec, all)| {
                    (
                        record_from_svc(rec),
                        all.into_iter().map(record_from_svc).collect(),
                    )
                })
            },
            |s, saved, _| match saved {
                Ok((rec, all)) => {
                    let lbl = Format::pick(
                        rec.indexed,
                        "indexed and searchable offline",
                        "stored offline (search indexing failed)",
                    );
                    let pages = page_count_label(rec.page_count);
                    let notice = format!("Saved '{}' ({pages}, {lbl}).", rec.title);
                    s.apply_website_change(all, None, notice)
                }
                Err(e) => {
                    if let WebsiteImportPhase::Preview { saving, .. } = &mut s.website_import_phase
                    {
                        *saving = false;
                    }
                    s.status_notice = Some(format!("Could not save website snapshot: {e}"));
                    None
                }
            },
            Self::requery_websites_if_needed,
            cx,
        );
    }

    fn open_saved_website(&self, rec: SavedWebsiteRecord, page_ix: usize, cx: &mut Context<Self>) {
        if self.websites_locked(cx) {
            return;
        }
        let id = rec.id.clone();
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.website_open_gen,
            |_| {},
            move |dir| {
                svc_read_pages(&dir, &id)
                    .map(|ps| ps.into_iter().map(page_from_svc).collect::<Vec<_>>())
            },
            move |s, loaded, _| match loaded {
                Ok(_) if !s.website_records.iter().any(|r| r.id == rec.id) => {}
                Ok(pages) => {
                    let selected_page_ix = page_ix.min(pages.len().saturating_sub(1));
                    s.website_opened = Some(OpenedWebsiteView {
                        record: rec,
                        pages,
                        selected_page_ix,
                    });
                }
                Err(e) => s.status_notice = Some(format!("Could not reopen saved website: {e}")),
            },
            cx,
        );
    }

    fn delete_saved_website(&self, id: String, cx: &mut Context<Self>) {
        if self.website_edit_blocked("removing a saved website", cx) {
            return;
        }
        let exp_gen = local_ui_entity(&self.window_id, cx)
            .update(cx, |s, _| advance_generation(&mut s.website_delete_gen));
        let id_bg = id.clone();
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_delete_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| {
                svc_remove_website(&dir, &id_bg)
                    .map(|all| all.into_iter().map(record_from_svc).collect())
            },
            move |s, removed, _| match removed {
                Ok(all) => s.apply_website_change(
                    all,
                    Some(&id),
                    "Removed saved offline website from disk and index.".into(),
                ),
                Err(e) => {
                    s.status_notice = Some(format!(
                        "Could not fully remove saved website (kept so you can retry): {e}"
                    ));
                    None
                }
            },
            Self::requery_websites_if_needed,
            cx,
        );
    }

    fn launch_website_search(&self, query: String, cx: &mut Context<Self>) {
        if self.websites_locked(cx) {
            return;
        }
        let trimmed = query.trim().to_owned();
        let search = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.website_search_query = query;
            let gen_id = advance_generation(&mut s.website_search_gen);
            s.website_searching = !trimmed.is_empty();
            if !s.website_searching {
                s.website_search_hits.clear();
                return None;
            }
            Some((gen_id, s.website_records.clone()))
        });
        let Some((exp_gen, records)) = search else {
            return;
        };
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_search_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| {
                let svc_recs: Vec<_> = records.iter().map(record_to_svc).collect();
                svc_search_websites(&dir, &svc_recs, &trimmed)
                    .map(|hits| hits.into_iter().map(hit_from_svc).collect())
            },
            |s, res, _| {
                s.website_searching = false;
                match res {
                    Ok(hits) => s.website_search_hits = hits,
                    Err(e) => {
                        s.website_search_hits.clear();
                        s.status_notice = Some(format!("Offline website search failed: {e}"));
                    }
                }
            },
            |_, (), _| {},
            cx,
        );
    }

    fn ask_local_ai_about_website_page(
        &mut self,
        page: &WebsitePage,
        question: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) || self.websites_locked(cx) {
            return;
        }
        let ask = Format::pick(
            question.trim().is_empty(),
            "Summarize the key points from this saved page.",
            question.trim(),
        );
        let prompt = format!(
            "Answer the question using this saved page as reference material.\n\nQuestion: {ask}\n\nSaved page: {} ({})\n{}",
            page.title,
            page.url,
            Format::end_truncate(page.text.trim(), 12_000)
        );
        if self.start_new_local_chat(Some(&Format::end_truncate(&page.title, 64)), window, cx) {
            self.set_chat_draft(prompt, window, cx);
        }
    }

    fn website_row_buttons(rec: &SavedWebsiteRecord, locked: bool, cx: &mut Context<Self>) -> Div {
        let (ro, rid) = (rec.clone(), rec.id.clone());
        Btn::pair(
            Btn::view(
                format!("website-open-{}", rec.id),
                "Open",
                Btn::Ghost,
                locked,
                move |t, cx| t.open_saved_website(ro.clone(), 0, cx),
                cx,
            ),
            Btn::view(
                format!("website-remove-{}", rec.id),
                "Remove",
                Btn::Ghost,
                locked,
                move |t, cx| t.delete_saved_website(rid.clone(), cx),
                cx,
            ),
        )
    }

    fn render_website_phase_card(
        &self,
        online_ok: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use WebsiteImportPhase as Phase;
        let pending = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            match &ui.website_import_phase {
                Phase::Idle => return None,
                Phase::InProgress { handle } => {
                    let msg = format!(
                        "Running cloak-web ({}) for {}… Nothing is saved until you review and confirm.",
                        handle.scope.label(),
                        Format::middle_truncate(&handle.url, 64)
                    );
                    return Some(
                        PostureBanner::new(NoticeTone::InfoBlue, "Capturing Website Preview")
                            .body(msg)
                            .render(cx)
                            .into_any_element(),
                    );
                }
                Phase::Preview { saving: true, .. } => {
                    return Some(
                        UiSurface::quiet("Saving and indexing the website…", cx).into_any_element(),
                    );
                }
                Phase::Failed {
                    url,
                    scope,
                    message,
                } => Err((url.clone(), *scope, message.clone())),
                Phase::Preview {
                    url,
                    scope,
                    preview,
                    ..
                } => Ok((url.clone(), *scope, preview.clone())),
            }
        };
        let card = match pending {
            Err((retry_url, sc, msg)) => {
                let acts = Btn::pair(
                    Btn::v_primary(
                        "website-retry-btn",
                        "Retry",
                        !online_ok || locked || retry_url.trim().is_empty(),
                        move |t, cx| t.start_website_import(retry_url.clone(), sc, cx),
                        cx,
                    ),
                    Btn::v_ghost(
                        "website-failed-dismiss-btn",
                        "Dismiss",
                        |t, cx| t.update_local_ui(cx, |s| s.website_import_phase = Phase::Idle),
                        cx,
                    ),
                );
                bordered_alert_card(
                    Some("website-import-failed-card"),
                    NoticeTone::ErrorRed,
                    "Website Capture Failed — Draft Preserved",
                    "website-failed-msg",
                    msg,
                    Some(acts.into_any_element()),
                    cx,
                )
            }
            Ok((url, scope, preview)) => {
                let first = preview.pages.first();
                let title = first.filter(|p| !p.title.trim().is_empty()).map_or_else(
                    || Format::middle_truncate(&url, 48),
                    |p| Format::end_truncate(&p.title, 48),
                );
                let excerpt = first
                    .map(|p| Format::end_truncate(p.text.trim(), 1_400))
                    .unwrap_or_default();
                let warn = if preview.warnings.is_empty() {
                    String::new()
                } else {
                    format!(" Warnings: {}", preview.warnings.join(" "))
                };
                let (pages, scope) = (page_count_label(preview.pages.len()), scope.label());
                let save_btn = Btn::v_primary(
                    "website-save-preview-btn",
                    "Save Snapshot",
                    locked,
                    |t, cx| t.commit_website_preview(cx),
                    cx,
                );
                let discard_cb = ws_cb(
                    |t, cx| t.update_local_ui(cx, LocalUiState::discard_website_preview),
                    cx,
                );
                ClampedPreviewCard::new(
                    "website-preview",
                    (
                        format!("Preview Ready ({pages}) · {title}"),
                        format!("Scope: {scope} · Review below and click Save Snapshot to persist & index.{warn}"),
                        url,
                        excerpt,
                    ),
                    ("Discard Preview", "Discard", discard_cb),
                )
                .primary(Some(save_btn))
                .into_any_element()
            }
        };
        Some(card)
    }

    fn render_website_reader(&self, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let view = ui.website_opened.as_ref()?;
        let q_in = ui.website_question_input.clone();
        let total = view.pages.len();
        let ix = view.selected_page_ix.min(total.saturating_sub(1));
        let mut page = view.pages.get(ix).cloned().unwrap_or_else(|| WebsitePage {
            title: view.record.title.clone(),
            url: view.record.url.clone(),
            text: String::new(),
        });
        if page.title.trim().is_empty() {
            page.title.clone_from(&view.record.title);
        }
        let subtitle = format!(
            "{} · Saved {}",
            website_record_meta(&view.record),
            view.record.saved_at
        );
        let (position, limit) = if total > 1 {
            (format!(" ({}/{total})", ix + 1), 44)
        } else {
            (String::new(), 48)
        };
        let name = Format::end_truncate(&view.record.title, limit);
        let heading = format!("Saved Snapshot{position} · {name}");
        let next_btn = (total > 1).then(|| {
            let next_ix = (ix + 1) % total;
            Btn::v_primary(
                "website-reader-next-page-btn",
                "Next Page",
                false,
                move |t, cx| {
                    t.update_local_ui(cx, |s| {
                        if let Some(open) = &mut s.website_opened {
                            open.selected_page_ix = next_ix;
                        }
                    });
                },
                cx,
            )
        });
        let copy_md = page.text.clone();
        let copy_btn = Btn::view(
            "website-reader-copy-btn",
            "Copy Markdown",
            Btn::Ghost,
            locked,
            move |t, cx| {
                if t.websites_locked(cx) {
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(copy_md.clone()));
                t.set_local_status_notice("Copied saved website Markdown to clipboard.".into(), cx);
            },
            cx,
        );
        let close_cb = ws_cb(
            |t, cx| t.update_local_ui(cx, |s| s.website_opened = None),
            cx,
        );
        let reader = ClampedPreviewCard::new(
            "website-reader",
            (heading, subtitle, page.url.clone(), page.text.clone()),
            ("Close Reader", "Close", close_cb),
        )
        .primary(next_btn)
        .secondary(Some(copy_btn));
        let q_click = q_in.clone();
        let ask = cx.listener(move |this, _, window, cx| {
            let q = read_input_raw(&q_click, cx);
            this.ask_local_ai_about_website_page(&page, q, window, cx);
        });
        let ask_btn = Btn::of(
            "website-ask-ai-btn",
            "Ask Local AI",
            Btn::Primary,
            locked,
            ask,
        );
        let question = UiSurface::input_bar("website-ask-ai-input", q_in.as_ref(), ask_btn);
        Some(
            UiSurface::col()
                .gap_1p5()
                .child(reader)
                .child(question)
                .into_any_element(),
        )
    }

    fn render_website_search_results(
        ui: &LocalUiState,
        query: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if ui.website_searching {
            return Some(
                UiSurface::quiet("Searching indexed offline websites…", cx).into_any_element(),
            );
        }
        if ui.website_search_hits.is_empty() {
            let msg = format!(
                "No indexed offline pages matched '{}'.",
                Format::end_truncate(q, 48)
            );
            return Some(
                PostureBanner::new(NoticeTone::Neutral, "No Offline Website Matches")
                    .body(msg)
                    .render(cx)
                    .into_any_element(),
            );
        }
        let by_id: BTreeMap<_, _> = ui.website_records.iter().map(|r| (&r.id, r)).collect();
        let rows = ui.website_search_hits.iter().enumerate().map(|(ix, hit)| {
            let (rec, page) = (by_id.get(&hit.record_id).copied().cloned(), hit.page_ix);
            let open = Btn::of(
                format!("website-search-open-{ix}"),
                "Open Page",
                Btn::Ghost,
                rec.is_none(),
                cx.listener(move |t, _, _, cx| {
                    if let Some(r) = &rec {
                        t.open_saved_website(r.clone(), page, cx);
                    }
                }),
            );
            let title = Format::end_truncate(&hit.site_title, 44);
            let snippet = Format::end_truncate(&hit.snippet.replace('\n', " "), 220);
            Row::selectable(
                format!("website-search-hit-{ix}"),
                format!("{title} · page {} [{}]", page + 1, hit.citation),
                format!("{}\n{snippet}", hit.site_url),
                false,
                open,
                cx,
            )
        });
        Some(UiSurface::group_rows("websites-search-hits-group", rows, cx).into_any_element())
    }

    pub(crate) fn render_local_websites_page(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.websites_locked(cx) {
            return UiSurface::scroll_pane("local-websites-page")
                .child(UiSurface::quiet("Unlock Cloak to view saved websites.", cx));
        }
        self.ensure_content_tools_observers(cx);
        let sess = self.session.read(cx).clone();
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let mode = self.break_ui_mode(cx);
        let live = mode == BreakUiMode::Normal;
        if live {
            self.sync_websites_readonly(false, cx);
        }
        let ui = ui_ent.read(cx);
        let raw_q = read_input_raw(&ui.website_search_input, cx);
        if live && ui.website_library_loaded && ui.website_search_query != raw_q {
            self.launch_website_search(raw_q.clone(), cx);
        }
        let ui = ui_ent.read(cx);
        let scroll = ui.websites_scroll.clone();
        let scope = ui.website_scope;
        let scopes = [WebsiteImportScope::Page, WebsiteImportScope::Site].map(|s| (s, s.label()));
        let url_in = ui.website_url_input.clone();
        let search_in = ui.website_search_input.clone();
        let store_note = ui.website_store_notice.clone();
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let saving = ui.website_import_phase.is_saving();
        let importing = matches!(
            ui.website_import_phase,
            WebsiteImportPhase::InProgress { .. }
        );
        let locked = sess.locked || !live;
        let records = &ui.website_records;
        let (search_card, items): (_, Vec<_>) = if live {
            (
                Self::render_website_search_results(ui, &raw_q, cx),
                records.iter().cloned().map(SiteRowItem::Live).collect(),
            )
        } else {
            let first = records
                .first()
                .map(|r| (r.url.clone(), r.title.clone(), website_record_meta(r)));
            let previews = websites_for_mode(first.as_slice(), mode)
                .into_iter()
                .map(SiteRowItem::Preview)
                .collect();
            (None, previews)
        };
        let phase_card = self.render_website_phase_card(online_ok, locked, cx);
        let reader_card = self.render_website_reader(locked, cx);
        let count = items.len();
        let row = move |item: &SiteRowItem, ix: usize, cap, cx: &mut Context<Self>| {
            let summary =
                |url: &str, meta: &str| format!("{} · {meta}", Format::middle_truncate(url, cap));
            match item {
                SiteRowItem::Live(r) => (
                    format!("website-row-{}", r.id),
                    Format::end_truncate(&r.title, 64),
                    summary(&r.url, &website_record_meta(r)),
                    Self::website_row_buttons(r, locked, cx),
                ),
                SiteRowItem::Preview((url, title, meta)) => (
                    format!("website-row-{ix}"),
                    Format::end_truncate(title, 64),
                    summary(url, meta),
                    UiSurface::quiet("BreakUI preview", cx),
                ),
            }
        };
        let list_body = if (1..=12).contains(&count) && mode != BreakUiMode::Huge {
            let rows: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(ix, item)| {
                    let (_, title, sub, actions) = row(item, ix, 64, cx);
                    Row::sub(title, sub, actions, cx)
                })
                .collect();
            UiSurface::group_rows("websites-saved-group", rows, cx).into_any_element()
        } else {
            render_virtual_or_empty(
                items,
                (
                    "websites-empty",
                    "No offline websites saved yet",
                    "Import a public http(s) documentation URL via cloak-web when Private cloud is \
                     active, review the preview, and click Save Snapshot.",
                    None,
                ),
                "websites-saved-virtual",
                (if narrow { 126.0 } else { 92.0 }, 320.0),
                &scroll,
                cx,
                move |_, item, ix, _, cx| {
                    let (id, title, sub, actions) = row(item, ix, if narrow { 28 } else { 56 }, cx);
                    vrow_line(id, title, sub, actions, cx)
                },
            )
        };
        let url_c = url_in.clone();
        let cap_btn = if importing {
            Btn::v_ghost(
                "website-cancel-btn",
                "Cancel Capture",
                |t, cx| t.cancel_website_import(cx),
                cx,
            )
        } else {
            Btn::v_primary(
                "website-capture-btn",
                "Import Preview",
                !online_ok || saving || locked,
                move |t, cx| {
                    let raw = read_input_trimmed(&url_c, cx);
                    let sc = local_ui_entity(&t.window_id, cx).read(cx).website_scope;
                    t.start_website_import(raw, sc, cx);
                },
                cx,
            )
        };
        let (status, tone) = if online_ok {
            ("Import ready", PrivacyBadgeTone::PrivateCloud)
        } else {
            ("Offline read-only", PrivacyBadgeTone::LocalOnly)
        };
        UiSurface::scroll_pane("local-websites-page")
            .child(
                PageHeader::new("Websites · Offline Importer")
                    .subtitle(
                        "Capture clean readable Markdown copies of documentation pages via \
                         cloak-web, preview before saving, and index locally for offline search.",
                    )
                    .posture(status, tone)
                    .right(Btn::v_ghost(
                        "websites-reload-btn",
                        "Reload",
                        |t, cx| t.sync_websites_readonly(true, cx),
                        cx,
                    ))
                    .render(cx),
            )
            .when(!online_ok, |el| {
                el.child(render_inline_mode_switch_bar(
                    "websites-mode-switch",
                    "Website snapshot capture",
                    sess.security_profile,
                    sess.offline_session_enforced,
                    cx,
                ))
            })
            .children(store_note.map(|n| {
                PostureBanner::new(NoticeTone::InfoBlue, "Website Library Notice")
                    .body(n)
                    .render(cx)
            }))
            .child(UiSurface::group_rows(
                "websites-scope-group",
                [self.local_choice_row(
                    "Capture Scope",
                    "Uses the local cloak-web helper to preview Markdown pages before saving to disk.",
                    ("website-scope", &scopes, scope),
                    |s, scope| s.website_scope = scope,
                    cx,
                )],
                cx,
            ))
            .child(UiSurface::input_bar("website-capture-url-input", url_in.as_ref(), cap_btn))
            .children(phase_card)
            .children(reader_card)
            .children(search_in.map(|inp| {
                SearchInput::field("websites-offline-search-input", &inp, None, cx)
            }))
            .children(search_card)
            .child(UiSurface::section_header(
                format!("Saved Offline Websites ({})", Format::plural(count, "site", "sites")),
                Some(
                    "Persisted snapshots stay readable offline even in Strict Offline; only \
                     indexed snapshots are searchable."
                        .into(),
                ),
                cx,
            ))
            .child(list_body)
    }
}
