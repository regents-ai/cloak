//! `Local -> Recipes`: Document-Recipe Shelf (`recipes.sqlite3`) + Scrubbed Chat JSONL builder.

use crate::spheres::local::{
    content_tools::{
        ClampedPreviewCard, bordered_alert_card, read_input_raw, read_input_trimmed, ws_cb,
    },
    library::{CitationTarget, verify_citation_freshness},
    registry::LocalPage,
    state::{
        LocalUiState, RecipePreviewResult, RecipesSubTab, VerifiedRecipeCitation, local_ui_entity,
    },
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::privacy_shield::PrivacyShield;
use cloak_desktop_service::{
    BUILTIN_RENEWAL_RECIPE_ID, ConversationThread, DocumentRecipe, ProjectGrant,
    RecipeComparisonReport, RecipeReadinessCheckItem, RecipeRunResult, SAMPLE_RECIPE_BRIEFS,
    build_recipe_comparison, draft_recipe_locally_from_brief, export_recipe_report_atomic,
    format_recipe_report_json, format_recipe_report_markdown, prepare_cloud_recipe_brief_preview,
    run_document_recipe_on_folder,
};
use cloak_ui_kit::{
    Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, MetricStrip, NoticeTone,
    PageHeader, PostureBanner, PrivacyBadgeTone, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{button::Button, input::Input};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const JSONL_FORMATS: &[(&str, &str)] = &[
    ("ChatML JSONL", "ChatML JSONL"),
    ("ShareGPT JSONL", "ShareGPT JSONL"),
    ("DPO JSONL", "DPO JSONL"),
    ("GRPO JSONL", "GRPO JSONL"),
];

fn format_chat_entries(format: &'static str, entries: &[(&str, &str)]) -> Value {
    let share_gpt = format == "ShareGPT JSONL";
    let msgs: Vec<_> = entries
        .iter()
        .map(|&(role, text)| {
            if !share_gpt {
                return json!({ "role": role, "content": text });
            }
            let from = match role {
                "user" => "human",
                "assistant" => "gpt",
                other => other,
            };
            json!({ "from": from, "value": text })
        })
        .collect();
    json!({ (Format::pick(share_gpt, "conversations", "messages")): msgs })
}

pub(crate) fn build_scrubbed_recipe_preview(
    format: &'static str,
    threads: &[Arc<ConversationThread>],
) -> RecipePreviewResult {
    let (mut thread_count, mut raw_turn_count, mut secrets_redacted, mut deduped_count) =
        (0, 0, 0, 0);
    let (mut seen, mut lines) = (BTreeSet::new(), Vec::new());
    let mut push = |val: Value| {
        if let Ok(line) = serde_json::to_string(&val) {
            if seen.insert(line.clone()) {
                lines.push(line);
            } else {
                deduped_count += 1;
            }
        }
    };
    let is_pref = matches!(format, "DPO JSONL" | "GRPO JSONL");
    for thread in threads {
        let msgs: Vec<_> = thread
            .messages
            .iter()
            .filter_map(|m| {
                let t = m.content.trim();
                (!m.streaming && !t.is_empty()).then(|| {
                    let (clean, n) = PrivacyShield::scrub_secrets(t);
                    secrets_redacted += n;
                    (m.role.to_ascii_lowercase(), clean)
                })
            })
            .collect();
        if msgs.is_empty() {
            continue;
        }
        thread_count += 1;
        raw_turn_count += msgs.len();
        let (mut turns, mut sys_acc) = (msgs.iter().peekable(), Vec::new());
        while let Some((role, content)) = turns.next() {
            if role == "system" {
                sys_acc.push(content.as_str());
                continue;
            }
            let sys = (!sys_acc.is_empty()).then(|| sys_acc.join("\n"));
            sys_acc.clear();
            let reply = turns
                .next_if(|(n, _)| role == "user" && n == "assistant")
                .map(|(_, t)| t.as_str());
            if is_pref {
                if role != "user" {
                    continue;
                }
                let prompt = sys.map_or_else(
                    || content.clone(),
                    |s| format!("[System]\n{s}\n\n{content}"),
                );
                let ans = reply.unwrap_or("");
                push(if format == "DPO JSONL" {
                    json!({ "prompt": prompt, "chosen": ans, "rejected": "" })
                } else {
                    json!({ "prompt": prompt, "reference_answer": ans })
                });
            } else {
                let mut entries = Vec::with_capacity(3);
                entries.extend(sys.as_deref().map(|s| ("system", s)));
                entries.push((role.as_str(), content.as_str()));
                entries.extend(reply.map(|t| ("assistant", t)));
                push(format_chat_entries(format, &entries));
            }
        }
        if !is_pref && !sys_acc.is_empty() {
            push(format_chat_entries(
                format,
                &[("system", &sys_acc.join("\n"))],
            ));
        }
    }
    let full_jsonl = lines.join("\n");
    let output_bytes = full_jsonl.len();
    let (mut chars, mut prev_n) = (0usize, 0usize);
    for line in lines.iter().take(12) {
        let next = chars + line.chars().count();
        if prev_n > 0 && next > 3_600 {
            break;
        }
        prev_n += 1;
        chars = next + 1;
    }
    RecipePreviewResult {
        format,
        thread_count,
        raw_turn_count,
        included_record_count: lines.len(),
        deduped_count,
        secrets_redacted,
        output_bytes,
        approx_tokens: output_bytes.div_ceil(4),
        full_jsonl,
        preview_excerpt: lines[..prev_n].join("\n"),
        truncated_preview: prev_n < lines.len(),
    }
}

fn parse_phrases_field(raw: &str) -> Vec<String> {
    raw.split(['\n', ',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn safe_report_filename(title: &str, ext: &str) -> String {
    let slug: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let base = match slug.trim_matches('-') {
        "" => "recipe",
        s => s,
    };
    format!("{base}-report.{ext}")
}

fn banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &App,
) -> Div {
    PostureBanner::new(tone, title).body(body).render(cx)
}

impl LocalUiState {
    fn recipe_selected(&self, col: Option<&str>, rec: &str) -> bool {
        self.recipes_selected_collection_id.as_deref() == col && self.recipes_selected_id == rec
    }

    fn reconcile_recipe_shelf(&mut self, scope_changed: bool) {
        let missing = !self
            .recipes_shelf
            .iter()
            .any(|r| r.id == self.recipes_selected_id);
        if missing {
            self.recipes_selected_id = BUILTIN_RENEWAL_RECIPE_ID.into();
        }
        if missing || scope_changed {
            self.invalidate_recipes_scoped_state();
        }
    }
}

fn editor_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    kind: Btn,
    disabled: bool,
    edit: impl Fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    let click = cx.listener(move |t, _, w, cx| {
        if !t.recipes_live_locked(cx) {
            edit(t, w, cx);
        }
    });
    Btn::of(id, label, kind, disabled, click)
}

fn recipe_choices(
    prefix: &'static str,
    shelf: &[DocumentRecipe],
    selected: &DocumentRecipe,
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    UiSurface::bar()
        .gap_1()
        .children(shelf.iter().enumerate().map(|(ix, rec)| {
            let id = rec.id.clone();
            Btn::v_choice(
                format!("{prefix}-{ix}"),
                rec.title.clone(),
                rec.id == selected.id,
                move |t, cx| t.select_document_recipe(id.clone(), cx),
                cx,
            )
        }))
}

fn match_row(
    title: String,
    detail: String,
    action: (String, &'static str),
    root: Option<&Path>,
    cit: (String, String, String, &str),
    locked: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let root = root.map(Path::to_path_buf);
    let verified = VerifiedRecipeCitation {
        relative_path: cit.0,
        citation: cit.1,
        passage: cit.2,
        folder_name: cit.3.to_owned(),
    };
    Row::view_action(
        title,
        detail,
        (action.0, action.1, Btn::Ghost, locked || root.is_none()),
        move |t, cx| {
            if let Some(r) = root.clone() {
                t.trigger_verify_recipe_citation(r, verified.clone(), cx);
            }
        },
        cx,
    )
}

fn preview_card(
    prefix: &'static str,
    text: (String, String, String, String),
    copy: (&'static str, &'static str, String, &'static str, bool),
    close: (&'static str, &'static str, fn(&mut LocalUiState)),
    cx: &mut Context<WorkspaceWindow>,
) -> ClampedPreviewCard {
    let copy_btn = CopySecretButton::view_plain(
        copy.0,
        copy.1,
        copy.2,
        copy.4,
        move |t, cx| t.set_local_status_notice(copy.3.into(), cx),
        cx,
    );
    let dismiss = ws_cb(move |t, cx| t.update_local_ui(cx, close.2), cx);
    ClampedPreviewCard::new(prefix, text, (close.0, close.1, dismiss))
        .mono_body()
        .primary(Some(copy_btn))
}

impl WorkspaceWindow {
    fn recipes_live_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn recipes_blocked(&self, cx: &App) -> bool {
        self.recipes_live_locked(cx) || self.is_any_break_ui_active(cx)
    }

    fn recipe_editor_raw(&self, cx: &mut App) -> (String, String) {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        (
            read_input_raw(&ui.recipes_title_input, cx),
            read_input_raw(&ui.recipes_phrases_input, cx),
        )
    }

    fn fill_recipe_editor(&self, rec: Option<&DocumentRecipe>, w: &mut Window, cx: &mut App) {
        let (ti, pi) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.recipes_title_input.clone(),
                ui.recipes_phrases_input.clone(),
            )
        };
        if let Some(i) = ti {
            let v = rec.map(|r| r.title.clone()).unwrap_or_default();
            i.update(cx, |s, cx| s.set_value(v, w, cx));
        }
        if let Some(i) = pi {
            let v = rec.map(|r| r.phrases.join("\n")).unwrap_or_default();
            i.update(cx, |s, cx| s.set_value(v, w, cx));
        }
    }

    fn sync_recipes_shelf(&self, grants: &[ProjectGrant], epoch: u64, cx: &mut Context<Self>) {
        let need_load = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            let pol_chg = s.recipes_last_policy_epoch != 0 && s.recipes_last_policy_epoch != epoch;
            s.recipes_last_policy_epoch = epoch;
            let grant = s
                .recipes_selected_collection_id
                .as_deref()
                .and_then(|id| grants.iter().find(|g| g.id == id))
                .or_else(|| grants.first());
            let fp = grant.map(|g| (g.id.clone(), g.root_path.clone(), g.generation));
            let changed =
                s.recipes_selected_collection_id.as_deref() != grant.map(|g| g.id.as_str());
            let replaced = s.recipes_selected_collection_fp.is_some()
                && s.recipes_selected_collection_fp != fp;
            if changed {
                s.recipes_selected_collection_id = grant.map(|g| g.id.clone());
            }
            s.recipes_selected_collection_fp = fp;
            s.reconcile_recipe_shelf(pol_chg || changed || replaced);
            !s.recipes_loaded
        });
        if need_load {
            let svc = self.service.clone();
            self.bump_and_spawn_local_bg(
                false,
                |s| &mut s.recipes_load_gen,
                |s| s.recipes_loaded = true,
                move |_| svc.recipes_list(),
                |s, res, _| match res {
                    Ok(list) => {
                        s.recipes_shelf_error = None;
                        s.recipes_shelf = list;
                        s.reconcile_recipe_shelf(false);
                    }
                    Err(e) => s.recipes_shelf_error = Some(e),
                },
                cx,
            );
        }
    }

    fn select_recipe_collection(&mut self, g: &ProjectGrant, cx: &mut Context<Self>) {
        let (nid, nfp) = (
            g.id.clone(),
            (g.id.clone(), g.root_path.clone(), g.generation),
        );
        self.update_local_ui(cx, |s| {
            if s.recipes_selected_collection_id.as_deref() != Some(nid.as_str())
                || s.recipes_selected_collection_fp.as_ref() != Some(&nfp)
            {
                s.recipes_selected_collection_id = Some(nid);
                s.recipes_selected_collection_fp = Some(nfp);
                s.invalidate_recipes_scoped_state();
            }
        });
    }

    fn select_document_recipe(&mut self, recipe_id: String, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            if s.recipes_selected_id != recipe_id {
                s.recipes_selected_id = recipe_id;
                s.invalidate_recipes_scoped_state();
            }
        });
    }

    fn open_edit_recipe(&mut self, rec: &DocumentRecipe, w: &mut Window, cx: &mut Context<Self>) {
        self.fill_recipe_editor(Some(rec), w, cx);
        self.update_local_ui(cx, |s| {
            s.recipes_editing_id = Some(rec.id.clone());
            s.recipes_tab = RecipesSubTab::DraftManage;
        });
    }

    fn apply_sample_brief(&mut self, txt: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        let inp = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .recipes_brief_input
            .clone();
        if let Some(i) = inp {
            i.update(cx, |s, cx| s.set_value(txt, w, cx));
        }
        self.update_local_ui(cx, |s| {
            s.recipes_cloud_preview = None;
            s.recipes_cloud_error = None;
        });
    }

    fn draft_recipe_locally(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let inp = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .recipes_brief_input
            .clone();
        match draft_recipe_locally_from_brief(&read_input_trimmed(&inp, cx)) {
            Ok(d) => {
                self.fill_recipe_editor(Some(&d), w, cx);
                let n = Format::plural(d.phrases.len(), "phrase", "phrases");
                self.update_local_ui(cx, |s| {
                    s.recipes_editing_id = None;
                    s.recipes_cloud_error = None;
                    s.status_notice = Some(format!(
                        "Drafted '{}' locally ({n}) — review then Save Recipe.",
                        d.title
                    ));
                });
            }
            Err(e) => self.set_local_status_notice(e, cx),
        }
    }

    fn preview_cloud_brief(&mut self, sess: &AppSession, cx: &mut Context<Self>) {
        let inp = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .recipes_brief_input
            .clone();
        let res = prepare_cloud_recipe_brief_preview(
            &read_input_trimmed(&inp, cx),
            sess.security_profile,
            sess.offline_session_enforced,
        );
        self.update_local_ui(cx, |s| {
            (s.recipes_cloud_preview, s.recipes_cloud_error) = match res {
                Ok(p) => (Some(p), None),
                Err(e) => (None, Some(e)),
            };
        });
    }

    fn clear_recipe_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.fill_recipe_editor(None, w, cx);
        self.update_local_ui(cx, |s| s.recipes_editing_id = None);
    }

    fn trigger_run_recipe(&self, grant: ProjectGrant, rec: DocumentRecipe, cx: &mut Context<Self>) {
        if self.recipes_blocked(cx) {
            return;
        }
        let (ecol, erec, root) = (grant.id, rec.id.clone(), grant.root_path);
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_run_gen,
            |s| {
                s.recipes_running_match = true;
                s.recipes_run_result = None;
                s.recipes_comparison = None;
                s.recipes_verified_citation = None;
                s.recipes_citation_error = None;
                s.recipes_export_notice = None;
            },
            move |_| run_document_recipe_on_folder(&root, &rec),
            move |s, res, _| {
                s.recipes_running_match = false;
                if !s.recipe_selected(Some(&ecol), &erec) {
                    return;
                }
                match res {
                    Ok(run) => {
                        let docs = Format::plural(run.matched_docs, "document", "documents");
                        let hits = Format::plural(run.total_hits, "clause", "clauses");
                        s.status_notice = Some(format!(
                            "Ran '{}' across '{}': {docs} matched ({hits}).",
                            run.recipe_title, run.folder_name
                        ));
                        s.recipes_run_result = Some(run);
                    }
                    Err(e) => s.status_notice = Some(e),
                }
            },
            cx,
        );
        cx.notify();
    }

    fn trigger_verify_recipe_citation(
        &mut self,
        folder_root: PathBuf,
        cit: VerifiedRecipeCitation,
        cx: &mut Context<Self>,
    ) {
        if self.recipes_live_locked(cx) {
            return;
        }
        if !self.grant_still_active_for_root(&folder_root) {
            return self.update_local_ui(cx, |s| {
                s.recipes_verified_citation = None;
                s.recipes_citation_error =
                    Some("Approved folder access was revoked. Re-grant and re-run.".into());
            });
        }
        let (ecol, erec) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.recipes_selected_collection_id.clone(),
                ui.recipes_selected_id.clone(),
            )
        };
        let target = CitationTarget::Passage {
            folder_root,
            relative_path: cit.relative_path.clone(),
            citation: cit.citation.clone(),
            indexed_text: cit.passage.clone(),
        };
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_verify_gen,
            |s| s.recipes_citation_error = None,
            move |_| verify_citation_freshness(&target),
            move |s, res, _| {
                if !s.recipe_selected(ecol.as_deref(), &erec) {
                    return;
                }
                match res {
                    Ok(()) => {
                        s.recipes_citation_error = None;
                        s.status_notice = Some(format!(
                            "Verified fresh on disk: {} [{}].",
                            cit.relative_path, cit.citation
                        ));
                        s.recipes_verified_citation = Some(cit);
                    }
                    Err(e) => {
                        s.recipes_verified_citation = None;
                        s.recipes_citation_error = Some(e.clone());
                        s.status_notice = Some(e);
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    fn trigger_export_recipe_report(&mut self, as_json: bool, cx: &mut Context<Self>) {
        if self.recipes_blocked(cx) {
            let msg = "Unlock Cloak and exit preview mode before exporting a recipe report.";
            return self.set_local_status_notice(msg.into(), cx);
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let Some(run) = ui.recipes_run_result.clone() else {
            return;
        };
        let (cmp, ecol, erec, rgen) = (
            ui.recipes_comparison.clone(),
            ui.recipes_selected_collection_id.clone(),
            ui.recipes_selected_id.clone(),
            ui.recipes_run_gen,
        );
        let name = safe_report_filename(&run.recipe_title, Format::pick(as_json, "json", "md"));
        let rx =
            cx.prompt_for_new_path(&self.service.data_dir().join("recipe-reports"), Some(&name));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(dest))) = rx.await else {
                return;
            };
            let _ = weak.update(cx, |t, cx| {
                if t.recipes_blocked(cx) {
                    return;
                }
                let ui = local_ui_entity(&t.window_id, cx).read(cx);
                if !ui.recipe_selected(ecol.as_deref(), &erec)
                    || ui.recipes_run_gen != rgen
                    || ui.recipes_run_result.is_none()
                {
                    let msg = "Collection or recipe changed — re-run before exporting.";
                    return t.set_local_status_notice(msg.into(), cx);
                }
                if !t.grant_still_active_for_root(&run.folder_root) {
                    let msg = "Folder access was revoked — re-grant and re-run first.";
                    return t.set_local_status_notice(msg.into(), cx);
                }
                t.bump_and_spawn_local_bg(
                    true,
                    |s| &mut s.recipes_export_gen,
                    |s| {
                        s.recipes_exporting = true;
                        s.recipes_export_notice = None;
                    },
                    move |_| {
                        let body = if as_json {
                            format_recipe_report_json(&run, cmp.as_ref())?
                        } else {
                            format_recipe_report_markdown(&run, cmp.as_ref())
                        };
                        let bytes = export_recipe_report_atomic(&dest, body.as_bytes())?;
                        Ok::<_, String>(format!(
                            "Exported owner-only (0600) report ({}) to {}.",
                            Format::bytes(bytes),
                            dest.display()
                        ))
                    },
                    move |s, res, _| {
                        s.recipes_exporting = false;
                        if s.recipe_selected(ecol.as_deref(), &erec) {
                            s.status_notice = Some(match res {
                                Ok(m) => {
                                    s.recipes_export_notice = Some(m.clone());
                                    m
                                }
                                Err(e) => e,
                            });
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn trigger_save_recipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recipes_blocked(cx) {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let replacing = ent.read(cx).recipes_editing_id.clone();
        let saved_raw = self.recipe_editor_raw(cx);
        let (title, phrases) = (
            saved_raw.0.trim().to_owned(),
            parse_phrases_field(saved_raw.1.trim()),
        );
        let (svc, repl_bg) = (self.service.clone(), replacing.clone());
        let egen = ent.update(cx, |s, _| {
            s.recipes_mutate_gen = s.recipes_mutate_gen.saturating_add(1);
            s.recipes_mutate_gen
        });
        let win = window.window_handle();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let saved = svc.recipes_save(&title, phrases, repl_bg.as_deref())?;
                    Ok::<_, String>((saved, svc.recipes_list()?))
                })
                .await;
            let cleared = weak
                .update(cx, |t, cx| {
                    let (locked, live_raw) = (t.recipes_live_locked(cx), t.recipe_editor_raw(cx));
                    let mut cleared = false;
                    local_ui_entity(&t.window_id, cx).update(cx, |s, cx| {
                        if s.recipes_mutate_gen != egen {
                            return;
                        }
                        match res {
                            Ok((saved, shelf)) => {
                                s.recipes_shelf = shelf;
                                s.recipes_shelf_error = None;
                                s.invalidate_recipes_scoped_state();
                                if !locked
                                    && live_raw == saved_raw
                                    && s.recipes_editing_id == replacing
                                {
                                    cleared = true;
                                    s.recipes_selected_id = saved.id.clone();
                                    s.recipes_editing_id = None;
                                    s.recipes_tab = RecipesSubTab::RunRecipe;
                                    let n =
                                        Format::plural(saved.phrases.len(), "phrase", "phrases");
                                    s.status_notice = Some(format!(
                                        "Saved recipe '{}' ({n}) to recipes.sqlite3.",
                                        saved.title
                                    ));
                                } else {
                                    s.status_notice = Some(format!(
                                        "Saved '{}' — kept your newer edits in the editor.",
                                        saved.title
                                    ));
                                }
                            }
                            Err(e) => s.status_notice = Some(e),
                        }
                        cx.notify();
                    });
                    cx.notify();
                    cleared
                })
                .unwrap_or(false);
            if cleared {
                let _ = win.update(cx, |_, w, cx| {
                    let _ = weak.update(cx, |t, cx| {
                        if t.recipe_editor_raw(cx) == saved_raw {
                            t.fill_recipe_editor(None, w, cx);
                        }
                    });
                });
            }
        })
        .detach();
    }

    fn trigger_delete_recipe(&mut self, rec: DocumentRecipe, cx: &mut Context<Self>) {
        if self.recipes_blocked(cx) {
            return;
        }
        let (svc, title) = (self.service.clone(), rec.title);
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_mutate_gen,
            |_| {},
            move |_| Ok::<_, String>((svc.recipes_delete(&rec.id)?, svc.recipes_list()?)),
            move |s, res, _| match res {
                Ok((deleted, shelf)) => {
                    s.recipes_shelf = shelf;
                    s.recipes_selected_id = BUILTIN_RENEWAL_RECIPE_ID.into();
                    s.recipes_editing_id = None;
                    s.invalidate_recipes_scoped_state();
                    s.status_notice = Some(if deleted {
                        format!(
                            "Deleted recipe '{title}' from recipes.sqlite3 (documents unmodified)."
                        )
                    } else {
                        format!("Recipe '{title}' was already removed.")
                    });
                }
                Err(e) => s.status_notice = Some(e),
            },
            cx,
        );
    }

    fn trigger_readiness_checks(
        &self,
        grant: Option<ProjectGrant>,
        rec: DocumentRecipe,
        cx: &mut Context<Self>,
    ) {
        if self.recipes_blocked(cx) {
            return;
        }
        let (svc, ecol, erec) = (
            self.service.clone(),
            grant.as_ref().map(|g| g.id.clone()),
            rec.id.clone(),
        );
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_readiness_gen,
            |s| {
                s.recipes_readiness_running = true;
                s.recipes_readiness_checks.clear();
            },
            move |_| {
                let (lib_ok, lib_msg, scan_ok, scan_msg) = match grant {
                    None => (
                        false,
                        "No approved folder selected. Grant one in Memory & Projects.".into(),
                        false,
                        "Approve and select a collection folder first.".into(),
                    ),
                    Some(g) => match run_document_recipe_on_folder(&g.root_path, &rec) {
                        Ok(run) => {
                            let r = run.sources.iter().filter(|s| s.had_text).count();
                            let d = Format::plural(run.total_docs, "document", "documents");
                            let h = Format::plural(run.total_hits, "clause", "clauses");
                            (
                                run.total_docs > 0 && r > 0,
                                format!("Indexed {d} ({r} readable) in '{}'.", g.name),
                                run.total_docs > 0,
                                format!(
                                    "'{}' scanned {d} ({} matched, {h}).",
                                    run.recipe_title, run.matched_docs
                                ),
                            )
                        }
                        Err(e) => (
                            false,
                            format!("Could not index '{}': {e}", g.name),
                            false,
                            e,
                        ),
                    },
                };
                let models = svc.workspace_agent_snapshot().local_models;
                let run_m: Vec<_> = models
                    .iter()
                    .filter(|m| m.installed && m.runnable_on_host)
                    .map(|m| m.display_name.as_str())
                    .collect();
                let model_msg = if run_m.is_empty() {
                    "No host-runnable local model installed yet. Add one in Local -> Models.".into()
                } else {
                    let n = Format::plural(run_m.len(), "local model", "local models");
                    format!(
                        "{n} ready on this device ({}).",
                        run_m[..run_m.len().min(2)].join(", ")
                    )
                };
                let (shelf_ok, shelf_msg) = match svc.recipes_list() {
                    Ok(l) => (
                        !l.is_empty(),
                        format!(
                            "{} available offline (incl. Renewal Review).",
                            Format::plural(l.len(), "recipe", "recipes")
                        ),
                    ),
                    Err(e) => (false, e),
                };
                [
                    (
                        "readiness-library",
                        "Document Search (FTS5)",
                        lib_ok,
                        lib_msg,
                    ),
                    (
                        "readiness-recipe",
                        "Selected Recipe Scan",
                        scan_ok,
                        scan_msg,
                    ),
                    (
                        "readiness-model",
                        "Local Model Runtime",
                        !run_m.is_empty(),
                        model_msg,
                    ),
                    (
                        "readiness-shelf",
                        "Saved Recipes Shelf (recipes.sqlite3)",
                        shelf_ok,
                        shelf_msg,
                    ),
                ]
                .map(|(id, label, ready, detail)| RecipeReadinessCheckItem {
                    id,
                    label,
                    ready,
                    detail,
                })
                .into()
            },
            move |s, checks: Vec<_>, _| {
                s.recipes_readiness_running = false;
                if !s.recipe_selected(ecol.as_deref(), &erec) {
                    return;
                }
                let ok = checks.iter().filter(|c| c.ready).count();
                s.status_notice = Some(format!(
                    "Offline readiness check complete: {ok}/{} ready.",
                    checks.len()
                ));
                s.recipes_readiness_checks = checks;
            },
            cx,
        );
        cx.notify();
    }

    fn trigger_recipe_preview(&self, fmt: &'static str, cx: &mut Context<Self>) {
        if self.recipes_live_locked(cx) {
            return;
        }
        let threads: Vec<_> = self
            .service
            .workspace_agent_snapshot()
            .thread_summaries
            .iter()
            .filter_map(|s| self.service.workspace_thread_by_id(&s.id))
            .collect();
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipe_gen,
            |s| s.recipe_running = true,
            move |_| build_scrubbed_recipe_preview(fmt, &threads),
            move |s, res, _| {
                s.recipe_running = false;
                s.status_notice = Some(if res.raw_turn_count == 0 {
                    format!("No local conversation turns for {fmt} preview. Start a local chat first.")
                } else {
                    let th = Format::plural(res.thread_count, "thread", "threads");
                    let tu = Format::plural(res.raw_turn_count, "turn", "turns");
                    let sc = Format::plural(res.secrets_redacted, "secret", "secrets");
                    let tk = Format::plural(res.approx_tokens, "token", "tokens");
                    format!(
                        "Built {fmt} from {th} ({tu}, {} unique, {} deduped): {sc} redacted, {} (~{tk}).",
                        res.included_record_count,
                        res.deduped_count,
                        Format::bytes(res.output_bytes as u64)
                    )
                });
                s.recipe_preview = Some(res);
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn render_local_recipes_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        let sess = self.session.read(cx).clone();
        let grants = self.active_project_grants();
        self.sync_recipes_shelf(&grants, sess.policy_epoch, cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (tab, shelf, shelf_err) = (
            ui.recipes_tab,
            ui.recipes_shelf.clone(),
            ui.recipes_shelf_error.clone(),
        );
        let (sel_rec_id, sel_col_id) = (
            ui.recipes_selected_id.clone(),
            ui.recipes_selected_collection_id.clone(),
        );
        let locked = self.recipes_live_locked(cx);
        let body = match tab {
            RecipesSubTab::DraftManage => self.render_draft_tab(&sess, locked, cx),
            RecipesSubTab::ScrubbedJsonl => self.render_jsonl_tab(locked, cx),
            RecipesSubTab::RunRecipe | RecipesSubTab::OfflineReadiness => {
                let rec = shelf
                    .iter()
                    .find(|r| r.id == sel_rec_id)
                    .cloned()
                    .unwrap_or_else(DocumentRecipe::built_in_renewal_review);
                let grant = sel_col_id
                    .as_deref()
                    .and_then(|id| grants.iter().find(|g| g.id == id))
                    .cloned();
                if tab == RecipesSubTab::RunRecipe {
                    self.render_run_tab(&grants, &shelf, grant, rec, locked, cx)
                } else {
                    self.render_readiness_tab(&grants, &shelf, grant, rec, locked, cx)
                }
            }
        };
        let tabs = UiSurface::bar()
            .id("recipes-subtab-bar")
            .gap_1p5()
            .children(RecipesSubTab::ALL.iter().copied().map(|t| {
                Btn::v_choice(
                    t.id(),
                    t.label(),
                    t == tab,
                    move |ws, cx| {
                        ws.update_local_ui(cx, |s| s.recipes_tab = t);
                    },
                    cx,
                )
            }));
        let saved = format!("{} saved", Format::plural(shelf.len(), "recipe", "recipes"));
        let sub = "Review local documents or export scrubbed chats as JSONL.";
        let header = PageHeader::new("Recipes")
            .subtitle(sub)
            .posture(saved, PrivacyBadgeTone::LocalOnly)
            .render(cx);
        let mut page = FormPageBuilder::new("local-recipes-page")
            .standalone(header, cx)
            .standalone(tabs, cx);
        if let Some(err) = shelf_err {
            page = page.banner(
                NoticeTone::ErrorRed,
                "Recipes Shelf Error (recipes.sqlite3)",
                Some(err.into()),
                cx,
            );
        }
        page.standalone(body, cx).finish_scroll(cx)
    }

    fn render_collection_picker(
        &self,
        grants: &[ProjectGrant],
        selected_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if grants.is_empty() {
            let act = Btn::v_primary(
                "recipes-open-projects-btn",
                "Manage Approved Folders",
                false,
                |t, cx| {
                    t.navigate_local_page(LocalPage::MemoryProjects, cx);
                },
                cx,
            );
            return EmptyState::new(
                "recipes-no-collections",
                "No approved collection folders yet",
                "Start in Memory & Projects. Recipes run offline.",
            )
            .action(
                UiSurface::col()
                    .gap_3()
                    .child(act)
                    .child(cloak_ui_kit::StepGuide::RECIPES.inline("recipe-steps", 0x268f7e)),
            )
            .render(cx)
            .into_any_element();
        }
        let btns = UiSurface::bar()
            .gap_1()
            .children(grants.iter().enumerate().map(|(ix, g)| {
                let grant = g.clone();
                Btn::v_choice(
                    format!("recipes-col-{ix}"),
                    g.name.clone(),
                    selected_id == Some(g.id.as_str()),
                    move |t, cx| t.select_recipe_collection(&grant, cx),
                    cx,
                )
            }));
        Row::sub(
            "Approved Collection Folder",
            "Changing the collection invalidates stale match, comparison, and export state.",
            btns,
            cx,
        )
    }

    fn render_run_tab(
        &self,
        grants: &[ProjectGrant],
        shelf: &[DocumentRecipe],
        grant: Option<ProjectGrant>,
        rec: DocumentRecipe,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (running, exporting, only_matched) = (
            ui.recipes_running_match,
            ui.recipes_exporting,
            ui.recipes_only_matched_docs,
        );
        let (run_res, cmp_res) = (ui.recipes_run_result.clone(), ui.recipes_comparison.clone());
        let (verified_cit, cit_err, export_note) = (
            ui.recipes_verified_citation.clone(),
            ui.recipes_citation_error.clone(),
            ui.recipes_export_notice.clone(),
        );
        let dis = locked || running;
        let mut shelf_bar = recipe_choices("recipes-pick", shelf, &rec, cx);
        if !rec.built_in {
            let (ed, del) = (rec.clone(), rec.clone());
            let edit_b = editor_btn(
                "recipes-edit-selected",
                "Edit",
                Btn::Ghost,
                dis,
                move |t, w, cx| {
                    t.open_edit_recipe(&ed, w, cx);
                },
                cx,
            );
            let del_b = Btn::view(
                "recipes-delete-selected",
                "Delete",
                Btn::Danger,
                dis,
                move |t, cx| {
                    t.trigger_delete_recipe(del.clone(), cx);
                },
                cx,
            );
            shelf_bar = shelf_bar.child(Btn::pair(edit_b, del_b));
        }
        let col_picker =
            self.render_collection_picker(grants, grant.as_ref().map(|g| g.id.as_str()), cx);
        let phrases = format!("Search phrases: {}", rec.phrases.join(" · "));
        let run_btn = Btn::v_primary(
            "recipes-run-now",
            Format::pick(running, "Scanning…", "Run on This Device"),
            dis || grant.is_none(),
            move |t, cx| {
                if let Some(g) = grant.clone() {
                    t.trigger_run_recipe(g, rec.clone(), cx);
                }
            },
            cx,
        );
        let run_bar = UiSurface::row_wrap()
            .child(run_btn)
            .when(run_res.is_some(), |bar| {
                let exp_dis = dis || exporting;
                let cmp_b = Btn::view(
                    "recipes-compare-btn",
                    "Compare Across Docs",
                    Btn::Ghost,
                    dis,
                    |t, cx| {
                        t.update_local_ui(cx, |s| {
                            s.recipes_comparison =
                                s.recipes_run_result.as_ref().map(build_recipe_comparison);
                        });
                    },
                    cx,
                );
                let md_lbl = Format::pick(exporting, "Exporting…", "Export Markdown…");
                let md_b = Btn::view(
                    "recipes-export-md-btn",
                    md_lbl,
                    Btn::Ghost,
                    exp_dis,
                    |t, cx| {
                        t.trigger_export_recipe_report(false, cx);
                    },
                    cx,
                );
                let js_b = Btn::view(
                    "recipes-export-json-btn",
                    "Export JSON…",
                    Btn::Ghost,
                    exp_dis,
                    |t, cx| {
                        t.trigger_export_recipe_report(true, cx);
                    },
                    cx,
                );
                bar.child(cmp_b).child(md_b).child(js_b)
            });
        let root_opt = run_res.as_ref().map(|r| r.folder_root.clone());
        let filter_row = self.local_check_row(
            "Filter Matching Documents",
            "Hide documents with 0 matching clauses below.",
            (
                "recipes-only-matched-toggle",
                "Show matched documents only",
                only_matched,
                false,
            ),
            |s, v| s.recipes_only_matched_docs = v,
            cx,
        );
        let mut page = FormPageBuilder::new("recipes-run-tab")
            .gap(8.0)
            .bare_section("recipes-run-controls", cx)
            .sub(
                "Saved Recipe Shelf (recipes.sqlite3)",
                phrases,
                shelf_bar,
                cx,
            )
            .row(col_picker)
            .sub(
                "Run Recipe, Compare & Export",
                "Searches offline and verifies citations against live disk bytes.",
                run_bar,
                cx,
            )
            .row(filter_row);
        if let Some(msg) = export_note {
            page = page.banner(
                NoticeTone::LiveGreen,
                "Report Exported",
                Some(msg.into()),
                cx,
            );
        }
        if let Some(msg) = cit_err {
            let alert = bordered_alert_card(
                Some("recipes-citation-error-card"),
                NoticeTone::ErrorRed,
                "Citation Out of Date — Re-run Recipe Required",
                "recipes-citation-error-text",
                msg,
                None,
                cx,
            );
            page = page.standalone(alert, cx);
        }
        if let Some(cit) = verified_cit {
            let close = ws_cb(
                |t, cx| t.update_local_ui(cx, |s| s.recipes_verified_citation = None),
                cx,
            );
            let card = ClampedPreviewCard::new(
                "recipes-verified-citation",
                (
                    format!("Verified Passage · {}", cit.relative_path),
                    format!("Verified fresh on disk · Collection: {}", cit.folder_name),
                    cit.citation,
                    cit.passage,
                ),
                ("Close Passage", "Close", close),
            );
            page = page.standalone(card, cx);
        }
        if let Some(cmp) = cmp_res {
            page = page.standalone(
                self.render_comparison_card(cmp, root_opt.as_deref(), locked, cx),
                cx,
            );
        }
        if let Some(run) = run_res {
            page = page.standalone(self.render_run_results(run, locked, only_matched, cx), cx);
        }
        page.finish(cx).into_any_element()
    }

    fn render_comparison_card(
        &self,
        cmp: RecipeComparisonReport,
        root: Option<&Path>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = format!("Cross-Document Comparison · {}", cmp.recipe_title);
        let folder = cmp.folder_name;
        UiSurface::titled_card(
            "recipes-comparison-card",
            title,
            Some(cmp.summary.into()),
            None,
            cx,
        )
        .when(!cmp.missing_clause_docs.is_empty(), |el| {
            let h = format!(
                "Documents Missing Matching Clauses ({})",
                cmp.missing_clause_docs.len()
            );
            el.child(banner(
                NoticeTone::SecurityOrange,
                h,
                cmp.missing_clause_docs.join(" · "),
                cx,
            ))
        })
        .children(
            cmp.grounded_findings
                .into_iter()
                .take(24)
                .enumerate()
                .map(|(ix, e)| {
                    let terms = if e.extracted_terms.is_empty() {
                        String::new()
                    } else {
                        format!(" · Key terms: {}", e.extracted_terms.join(", "))
                    };
                    let head = format!(
                        "[{}] {} ({})",
                        e.citation_index,
                        Format::middle_truncate(&e.relative_path, 48),
                        e.citation
                    );
                    match_row(
                        head,
                        format!("Matched: {}{terms}", e.matched_phrases.join(", ")),
                        (format!("recipes-cmp-open-{ix}"), "Verify Citation"),
                        root,
                        (e.relative_path, e.citation, e.passage, &folder),
                        locked,
                        cx,
                    )
                }),
        )
    }

    fn render_run_results(
        &self,
        run: RecipeRunResult,
        locked: bool,
        only_matched: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut visible = run
            .sources
            .into_iter()
            .filter(|d| !only_matched || !d.hits.is_empty())
            .peekable();
        let empty = if run.total_docs == 0 {
            Some((
                "No Supported Documents Indexed",
                "Add text, Markdown, code, or PDF files.",
            ))
        } else if visible.peek().is_none() {
            Some((
                "No Matching Documents",
                "0 matches. Uncheck the filter above to inspect all files.",
            ))
        } else {
            None
        };
        let metrics = [
            (
                "Indexed Documents",
                run.total_docs.to_string(),
                format!("Collection: {}", run.folder_name),
            ),
            (
                "Matched Documents",
                run.matched_docs.to_string(),
                format!("Recipe: {}", run.recipe_title),
            ),
            (
                "Matching Clauses",
                run.total_hits.to_string(),
                format!("Ran at {}", run.ran_at),
            ),
        ];
        UiSurface::col()
            .child(MetricStrip::tuples(metrics, cx))
            .children(empty.map(|(t, d)| banner(NoticeTone::Neutral, t, d, cx)))
            .children(visible.enumerate().map(|(dix, doc)| {
                let doc_title = format!(
                    "{} · {}",
                    Format::middle_truncate(&doc.relative_path, 58),
                    Format::plural(doc.hits.len(), "clause", "clauses")
                );
                UiSurface::titled_card(format!("recipes-doc-{dix}"), doc_title, None, None, cx)
                    .when(doc.hits.is_empty(), |c| {
                        let msg = Format::pick(
                            doc.had_text,
                            "No matching clause found. Review the original.",
                            "No readable passages. Review the original.",
                        );
                        c.child(UiSurface::quiet(msg, cx))
                    })
                    .children(doc.hits.into_iter().enumerate().map(|(hix, hit)| {
                        let row = match_row(
                            format!(
                                "[{}] · matched: {}",
                                hit.citation,
                                hit.matched_phrases.join(", ")
                            ),
                            Format::end_truncate(&hit.passage.replace('\n', " "), 200),
                            (format!("recipes-verify-hit-{dix}-{hix}"), "Verify & Open"),
                            Some(&run.folder_root),
                            (
                                hit.relative_path,
                                hit.citation,
                                hit.passage,
                                &run.folder_name,
                            ),
                            locked,
                            cx,
                        );
                        UiSurface::card(format!("recipes-hit-{dix}-{hix}"), cx).child(row)
                    }))
            }))
    }

    fn render_draft_tab(
        &self,
        sess: &AppSession,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (brief_in, title_in, phrases_in) = (
            ui.recipes_brief_input.clone(),
            ui.recipes_title_input.clone(),
            ui.recipes_phrases_input.clone(),
        );
        let (editing, cloud_err, cloud_prev) = (
            ui.recipes_editing_id.is_some(),
            ui.recipes_cloud_error.clone(),
            ui.recipes_cloud_preview.clone(),
        );
        let live_brief = read_input_trimmed(&brief_in, cx);
        let secret_kinds: BTreeSet<_> = PrivacyShield::detect_secrets(&live_brief)
            .into_iter()
            .map(|h| h.kind)
            .collect();
        let has_secrets = !secret_kinds.is_empty();
        let blocked = if sess.offline_session_enforced {
            Some("Offline Session is enforced: cloud preview disabled. Draft locally or manually.")
        } else if !sess.security_profile.allows_near() {
            Some("NEAR requires Private cloud. You can still draft locally.")
        } else {
            None
        };
        let active_prev = cloud_prev.filter(|p| p.source_brief == live_brief);
        let samples =
            UiSurface::bar()
                .gap_1()
                .children(
                    SAMPLE_RECIPE_BRIEFS
                        .iter()
                        .enumerate()
                        .map(|(ix, &(lbl, txt))| {
                            editor_btn(
                                format!("recipes-sample-brief-{ix}"),
                                lbl,
                                Btn::Ghost,
                                locked,
                                move |t, w, cx| {
                                    t.apply_sample_brief(txt, w, cx);
                                },
                                cx,
                            )
                        }),
                );
        let sess_c = sess.clone();
        let draft_btns = UiSurface::row_wrap()
            .child(editor_btn(
                "recipes-draft-locally-btn",
                "Draft Locally (Offline)",
                Btn::Primary,
                locked,
                Self::draft_recipe_locally,
                cx,
            ))
            .child(editor_btn(
                "recipes-preview-cloud-brief-btn",
                "Review Cloud Brief (NEAR)…",
                Btn::Ghost,
                locked || blocked.is_some() || has_secrets,
                move |t, _, cx| t.preview_cloud_brief(&sess_c, cx),
                cx,
            ));
        let save_b = editor_btn(
            "recipes-save-btn",
            Format::pick(editing, "Update Recipe", "Save Recipe"),
            Btn::Primary,
            locked,
            Self::trigger_save_recipe,
            cx,
        );
        let clear_b = editor_btn(
            "recipes-clear-editor-btn",
            "Clear",
            Btn::Ghost,
            locked,
            Self::clear_recipe_editor,
            cx,
        );
        let ed_title = Format::pick(
            editing,
            "Edit Saved Recipe",
            "Create or Save Recipe (1–12 Phrases)",
        );
        let ed_sub =
            "Saved in recipes.sqlite3. Separate phrases with commas, semicolons, or newlines.";
        let editor_card = UiSurface::titled_card(
            "recipes-manual-editor-card",
            ed_title,
            Some(ed_sub.into()),
            None,
            cx,
        )
        .when_some(title_in.as_ref(), |el, i| {
            el.child(Input::new(i).id("recipes-title-input").w_full())
        })
        .when_some(phrases_in.as_ref(), |el, i| {
            el.child(Input::new(i).id("recipes-phrases-input").w_full())
        })
        .child(Btn::pair(save_b, clear_b));
        let hdr_sub =
            "Describe clauses using fictional terms; no approved folders enter this builder.";
        let mut col = UiSurface::col()
            .child(UiSurface::section_header(
                "Draft from Brief (Local Offline or Reviewed Cloud Preview)",
                Some(hdr_sub.into()),
                cx,
            ))
            .child(samples)
            .when_some(brief_in.as_ref(), |c, i| {
                c.child(Input::new(i).id("recipes-brief-input").w_full())
            });
        if has_secrets {
            let list = secret_kinds.into_iter().collect::<Vec<_>>().join(", ");
            let msg = format!("Remove {list} from this brief before previewing or sending.");
            col = col.child(banner(
                NoticeTone::ErrorRed,
                "Secret Detected in Brief",
                msg,
                cx,
            ));
        }
        if let Some(m) = blocked {
            col = col.child(banner(
                NoticeTone::Neutral,
                "Cloud Recipe Drafting Paused",
                m,
                cx,
            ));
        }
        col = col.child(draft_btns);
        if let Some(e) = cloud_err {
            col = col.child(banner(
                NoticeTone::SecurityOrange,
                "Cloud Brief Preview Blocked",
                e,
                cx,
            ));
        }
        if let Some(p) = active_prev {
            let card = preview_card(
                "recipes-cloud-preview",
                (
                    format!("Reviewed Cloud Brief Preview · {}", p.privacy_profile),
                    format!(
                        "{} · Preview only (nothing sent; zero documents attached).",
                        p.destination
                    ),
                    format!(
                        "secrets_scrubbed={} | zero_library_attached={}",
                        p.secrets_scrubbed, p.zero_library_attached
                    ),
                    p.wire_preview_json,
                ),
                (
                    "recipes-cloud-copy-prompt",
                    "Copy Reviewed Prompt",
                    p.request_prompt,
                    "Copied reviewed NEAR recipe prompt (0 Library files attached).",
                    locked,
                ),
                ("Close Preview", "Close", |s| s.recipes_cloud_preview = None),
                cx,
            );
            col = col.child(card);
        }
        col.child(editor_card).into_any_element()
    }

    fn render_readiness_tab(
        &self,
        grants: &[ProjectGrant],
        shelf: &[DocumentRecipe],
        grant: Option<ProjectGrant>,
        rec: DocumentRecipe,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (running, checks) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.recipes_readiness_running,
                ui.recipes_readiness_checks.clone(),
            )
        };
        let col_row =
            self.render_collection_picker(grants, grant.as_ref().map(|g| g.id.as_str()), cx);
        let choices = recipe_choices("recipes-ready-pick", shelf, &rec, cx);
        let mut page = FormPageBuilder::new("recipes-readiness-tab")
            .gap(8.0)
            .bare_section("recipes-readiness-controls", cx)
            .row(col_row)
            .sub(
                "Recipe to Verify Offline",
                format!("Selected: {}", rec.title),
                choices,
                cx,
            )
            .view_action(
                "Run Honest Offline Readiness Checks",
                "Tests FTS5 indexing, recipe scan, local model, and recipes.sqlite3.",
                (
                    "recipes-run-readiness-btn",
                    Format::pick(running, "Checking…", "Test Offline Readiness"),
                    Btn::Primary,
                    locked || running,
                ),
                move |t, cx| t.trigger_readiness_checks(grant.clone(), rec.clone(), cx),
                cx,
            );
        if !checks.is_empty() {
            page = page
                .bare_section("recipes-readiness-results", cx)
                .rows(checks.into_iter().map(|c| {
                    let (lbl, tone) = if c.ready {
                        ("Ready", PrivacyBadgeTone::LocalOnly)
                    } else {
                        ("Action Needed", PrivacyBadgeTone::Caution)
                    };
                    Row::sub(c.label, c.detail, StatusPill::privacy(lbl, tone, cx), cx)
                }));
        } else if !running {
            let note = "Click Test Offline Readiness above to verify your collection, recipe, model, and shelf.";
            page = page.standalone(
                UiSurface::selectable_text("recipes-readiness-empty-note", note, cx),
                cx,
            );
        }
        page.finish(cx).into_any_element()
    }

    fn render_jsonl_tab(&self, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let (fmt, running, preview) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.recipe_format,
                ui.recipe_running,
                ui.recipe_preview.clone(),
            )
        };
        let ws = self.service.workspace_agent_snapshot();
        let threads = Format::plural(ws.thread_summaries.len(), "thread", "threads");
        let msgs = Format::plural(
            ws.thread_summaries.iter().map(|t| t.message_count).sum(),
            "message",
            "messages",
        );
        let prev_el = preview.map(|res| self.render_jsonl_preview(res, locked, cx));
        let fmt_row = self.local_choice_row(
            "Export Dataset Format",
            "Secrets are scrubbed with PrivacyShield::scrub_secrets before formatting.",
            ("recipe-fmt", JSONL_FORMATS, fmt),
            |s, lbl| {
                if s.recipe_format != lbl {
                    s.recipe_format = lbl;
                    s.recipe_preview = None;
                }
            },
            cx,
        );
        FormPageBuilder::new("recipes-jsonl-tab")
            .gap(8.0)
            .section_sub(
                "recipes-builder-group",
                "Scrubbed Chat JSONL Export",
                "Build scrubbed ChatML, ShareGPT, DPO, and GRPO JSONL over local chats.",
                cx,
            )
            .row(fmt_row)
            .view_action(
                "Generate Scrubbed Recipe Preview",
                format!("Target format: {fmt} · Live workspace: {threads} ({msgs})."),
                (
                    "recipe-preview-run",
                    Format::pick(running, "Scrubbing…", "Preview Recipe"),
                    Btn::Primary,
                    locked || running,
                ),
                move |t, cx| t.trigger_recipe_preview(fmt, cx),
                cx,
            )
            .when_some(prev_el, |f, el| f.standalone(el, cx))
            .finish(cx)
            .into_any_element()
    }

    fn render_jsonl_preview(
        &self,
        res: RecipePreviewResult,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if res.raw_turn_count == 0 {
            let body = format!(
                "Inspected local threads for {} (0 with messages). Start a chat first.",
                res.format
            );
            return banner(
                NoticeTone::InfoBlue,
                "No Local Conversation Turns to Export",
                body,
                cx,
            )
            .into_any_element();
        }
        let trunc = Format::pick(
            res.truncated_preview,
            " Preview shows leading lines; Copy copies full scrubbed JSONL.",
            "",
        );
        let th = Format::plural(res.thread_count, "thread", "threads");
        let tu = Format::plural(res.raw_turn_count, "turn", "turns");
        let sc = Format::plural(res.secrets_redacted, "secret", "secrets");
        let tk = Format::plural(res.approx_tokens, "token", "tokens");
        let metrics = [
            (
                "Threads & Turns",
                format!("{} / {}", res.thread_count, res.raw_turn_count),
                format!(
                    "{} unique ({} deduped)",
                    res.included_record_count, res.deduped_count
                ),
            ),
            (
                "Secrets Redacted",
                res.secrets_redacted.to_string(),
                "PrivacyShield::scrub_secrets".into(),
            ),
            (
                "Scrubbed Output",
                Format::bytes(res.output_bytes as u64),
                format!("~{tk} · {}", res.format),
            ),
        ];
        let meta = format!(
            "format={} | records={} | deduped={} | secrets_redacted={} | bytes={}",
            res.format,
            res.included_record_count,
            res.deduped_count,
            res.secrets_redacted,
            res.output_bytes
        );
        let card = preview_card(
            "recipe-preview",
            (
                format!("Scrubbed {} Preview", res.format),
                format!("Computed locally over {th} ({tu}, {sc} redacted).{trunc}"),
                meta,
                res.preview_excerpt,
            ),
            (
                "recipe-preview-copy-btn",
                "Copy Scrubbed JSONL",
                res.full_jsonl,
                "Copied full scrubbed recipe JSONL.",
                locked,
            ),
            ("Clear Preview", "Clear", |s| s.recipe_preview = None),
            cx,
        );
        UiSurface::col()
            .child(MetricStrip::tuples(metrics, cx))
            .child(card)
            .into_any_element()
    }
}
