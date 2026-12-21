//! `Local -> Recipes`: Full `0.11.5` Document-Recipe Shelf (`<data_dir>/recipes.sqlite3`)
//! + Wave 6B Privacy-Shield-scrubbed Chat JSONL dataset builder in its own dedicated sub-tab.
//!
//! Guarantees:
//! - Persistent `recipes.sqlite3` shelf pre-seeded with built-in **Renewal Review** + custom CRUD
//! - Off-UI-thread clause matching over approved collections (`LocalFolderRagIndex`)
//! - Live freshness verification (`library::verify_citation_freshness`) before opening citations
//! - Immediate stale invalidation whenever selected collection, selected recipe, lock, or policy changes
//! - Atomic owner-only (`0600`) off-UI-thread Markdown / JSON report export (locked-session gated)
//! - Local offline brief drafting + Security-Profile-gated reviewed cloud brief preview
//! - Honest offline readiness checks

use crate::spheres::local::content_tools::{
    ClampedPreviewCard, bordered_alert_card, read_input_raw, read_input_trimmed, ws_cb,
};
use crate::spheres::local::library::{CitationTarget, verify_citation_freshness};
use crate::spheres::local::registry::{
    LocalPage, local_boundary_pill, local_page_shell, render_empty_state,
};
use crate::spheres::local::state::{
    LocalUiState, RecipePreviewResult, RecipesSubTab, VerifiedRecipeCitation, local_ui_entity,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::privacy_shield::PrivacyShield;
use cloak_desktop_service::{
    BUILTIN_RENEWAL_RECIPE_ID, CloudRecipeBriefPreview, ConversationThread, DocumentRecipe,
    ProjectGrant, RecipeComparisonReport, RecipeReadinessCheckItem, RecipeRunResult,
    SAMPLE_RECIPE_BRIEFS, build_recipe_comparison, draft_recipe_locally_from_brief,
    export_recipe_report_atomic, format_recipe_report_json, format_recipe_report_markdown,
    prepare_cloud_recipe_brief_preview, run_document_recipe_on_folder,
};
use cloak_ui_kit::{
    Btn, Format, MetricStrip, NoticeTone, PageHeader, PostureBanner, PrivacyBadgeTone, Row,
    UiSurface,
};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ============================================================================
// Wave 6B Scrubbed Chat JSONL Builder (preserved intact)
// ============================================================================

fn format_chat_entries(format: &'static str, entries: &[(&str, &str)]) -> Value {
    let share_gpt = format == "ShareGPT JSONL";
    let messages: Vec<_> = entries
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
    let key = Format::pick(share_gpt, "conversations", "messages");
    json!({ (key): messages })
}

/// Computes a real Privacy-Shield-scrubbed JSONL preview across actual local workspace turns.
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
        let msgs: Vec<(String, String)> = thread
            .messages
            .iter()
            .filter_map(|m| {
                let t = m.content.trim();
                (!m.streaming && !t.is_empty()).then(|| {
                    let (clean, count) = PrivacyShield::scrub_secrets(t);
                    secrets_redacted += count;
                    (m.role.to_ascii_lowercase(), clean)
                })
            })
            .collect();
        if msgs.is_empty() {
            continue;
        }
        thread_count += 1;
        raw_turn_count += msgs.len();
        let mut turns = msgs.iter().peekable();
        let mut system = Vec::new();
        while let Some((role, content)) = turns.next() {
            if role == "system" {
                system.push(content.as_str());
                continue;
            }
            let sys = (!system.is_empty()).then(|| system.join("\n"));
            system.clear();
            let reply = turns
                .next_if(|(next, _)| role == "user" && next == "assistant")
                .map(|(_, text)| text.as_str());
            if is_pref {
                if role != "user" {
                    continue;
                }
                let prompt = match sys {
                    Some(s) => format!("[System]\n{s}\n\n{content}"),
                    None => content.clone(),
                };
                let answer = reply.unwrap_or("");
                push(if format == "DPO JSONL" {
                    json!({ "prompt": prompt, "chosen": answer, "rejected": "" })
                } else {
                    json!({ "prompt": prompt, "reference_answer": answer })
                });
            } else {
                let mut entries = Vec::with_capacity(3);
                entries.extend(sys.as_deref().map(|s| ("system", s)));
                entries.push((role.as_str(), content.as_str()));
                entries.extend(reply.map(|text| ("assistant", text)));
                push(format_chat_entries(format, &entries));
            }
        }
        if !is_pref && !system.is_empty() {
            push(format_chat_entries(
                format,
                &[("system", &system.join("\n"))],
            ));
        }
    }

    let full_jsonl = lines.join("\n");
    let output_bytes = full_jsonl.len();
    let mut used_chars = 0;
    let mut preview_count = 0;
    for line in lines.iter().take(12) {
        let next = used_chars + line.chars().count();
        if preview_count > 0 && next > 3_600 {
            break;
        }
        preview_count += 1;
        used_chars = next + 1;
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
        preview_excerpt: lines[..preview_count].join("\n"),
        truncated_preview: preview_count < lines.len(),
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
    let clean = slug.trim_matches('-');
    let base = if clean.is_empty() { "recipe" } else { clean };
    format!("{base}-report.{ext}")
}

// ============================================================================
// WorkspaceWindow — `Local -> Recipes` Controller & Renderer
// ============================================================================

#[derive(Clone)]
struct RecipeEditor {
    title: Option<Entity<InputState>>,
    phrases: Option<Entity<InputState>>,
}

impl RecipeEditor {
    fn from_ui(ui: &LocalUiState) -> Self {
        Self {
            title: ui.recipes_title_input.clone(),
            phrases: ui.recipes_phrases_input.clone(),
        }
    }

    fn raw(&self, cx: &App) -> (String, String) {
        (
            read_input_raw(&self.title, cx),
            read_input_raw(&self.phrases, cx),
        )
    }

    fn fill(&self, recipe: Option<&DocumentRecipe>, window: &mut Window, cx: &mut App) {
        if let Some(input) = &self.title {
            let title = recipe.map(|r| r.title.clone()).unwrap_or_default();
            input.update(cx, |st, cx| st.set_value(title, window, cx));
        }
        if let Some(input) = &self.phrases {
            let phrases = recipe.map(|r| r.phrases.join("\n")).unwrap_or_default();
            input.update(cx, |st, cx| st.set_value(phrases, window, cx));
        }
    }
}

impl LocalUiState {
    fn recipe_selected(&self, collection: Option<&str>, recipe: &str) -> bool {
        self.recipes_selected_collection_id.as_deref() == collection
            && self.recipes_selected_id == recipe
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

fn recipe_editor_button(
    id: impl Into<ElementId>,
    label: &'static str,
    kind: Btn,
    disabled: bool,
    edit: impl Fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    let click = cx.listener(move |this, _, window, cx| {
        if !this.session.read(cx).locked {
            edit(this, window, cx);
        }
    });
    Btn::of(id, label, kind, disabled, click)
}

fn recipe_copy_button(
    id: &'static str,
    label: &'static str,
    text: String,
    notice: &'static str,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    let copy = move |this: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        this.set_local_status_notice(notice.into(), cx);
    };
    Btn::v_primary(id, label, false, copy, cx)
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
                move |this, cx| this.select_document_recipe(id.clone(), cx),
                cx,
            )
        }))
}

fn recipe_match_row(
    title: String,
    detail: String,
    action: (String, &'static str),
    folder_root: Option<&Path>,
    citation: VerifiedRecipeCitation,
    locked: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let root = folder_root.map(Path::to_path_buf);
    Row::view_action(
        title,
        detail,
        (action.0, action.1, Btn::Ghost, locked || root.is_none()),
        move |this, cx| {
            if let Some(root) = root.clone() {
                this.trigger_verify_recipe_citation(root, citation.clone(), cx);
            }
        },
        cx,
    )
}

impl WorkspaceWindow {
    fn sync_recipes_shelf_and_selection(
        &self,
        grants: &[ProjectGrant],
        policy_epoch: u64,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        let need_load = ent.update(cx, |s, _| {
            let policy_changed =
                s.recipes_last_policy_epoch != 0 && s.recipes_last_policy_epoch != policy_epoch;
            s.recipes_last_policy_epoch = policy_epoch;
            let grant = s
                .recipes_selected_collection_id
                .as_deref()
                .and_then(|id| grants.iter().find(|g| g.id == id))
                .or_else(|| grants.first());
            let fingerprint = grant.map(|g| (g.id.clone(), g.root_path.clone(), g.generation));
            let changed =
                s.recipes_selected_collection_id.as_deref() != grant.map(|g| g.id.as_str());
            let replaced = s.recipes_selected_collection_fp.is_some()
                && s.recipes_selected_collection_fp != fingerprint;
            if changed {
                s.recipes_selected_collection_id = grant.map(|g| g.id.clone());
            }
            s.recipes_selected_collection_fp = fingerprint;
            s.reconcile_recipe_shelf(policy_changed || changed || replaced);
            !s.recipes_loaded
        });
        if need_load {
            self.reload_document_recipes_async(cx);
        }
    }

    fn reload_document_recipes_async(&self, cx: &mut Context<Self>) {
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
                Err(err) => s.recipes_shelf_error = Some(err),
            },
            cx,
        );
    }

    fn select_recipe_collection(&mut self, grant: &ProjectGrant, cx: &mut Context<Self>) {
        let next_id = grant.id.clone();
        let next_fp = (grant.id.clone(), grant.root_path.clone(), grant.generation);
        self.update_local_ui(cx, |s| {
            if s.recipes_selected_collection_id.as_deref() != Some(next_id.as_str())
                || s.recipes_selected_collection_fp.as_ref() != Some(&next_fp)
            {
                s.recipes_selected_collection_id = Some(next_id);
                s.recipes_selected_collection_fp = Some(next_fp);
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

    fn trigger_run_document_recipe(
        &self,
        grant: ProjectGrant,
        recipe: DocumentRecipe,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let expected_col = grant.id;
        let expected_rec = recipe.id.clone();
        let folder_root = grant.root_path;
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
            move |_| run_document_recipe_on_folder(&folder_root, &recipe),
            move |s, res, _| {
                s.recipes_running_match = false;
                if !s.recipe_selected(Some(&expected_col), &expected_rec) {
                    return;
                }
                match res {
                    Ok(run) => {
                        s.status_notice = Some(format!(
                            "Ran '{}' across '{}': {} matched ({}).",
                            run.recipe_title,
                            run.folder_name,
                            Format::plural(run.matched_docs, "document", "documents"),
                            Format::plural(run.total_hits, "clause", "clauses")
                        ));
                        s.recipes_run_result = Some(run);
                    }
                    Err(err) => s.status_notice = Some(err),
                }
            },
            cx,
        );
        cx.notify();
    }

    fn trigger_verify_recipe_citation(
        &mut self,
        folder_root: PathBuf,
        verified_card: VerifiedRecipeCitation,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked {
            return;
        }
        if !self.grant_still_active_for_root(&folder_root) {
            return self.update_local_ui(cx, |s| {
                s.recipes_verified_citation = None;
                s.recipes_citation_error = Some(
                    "Approved folder access was revoked. Re-grant and re-run the recipe.".into(),
                );
            });
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let expected_col = ui.recipes_selected_collection_id.clone();
        let expected_rec = ui.recipes_selected_id.clone();
        let target = CitationTarget::Passage {
            folder_root,
            relative_path: verified_card.relative_path.clone(),
            citation: verified_card.citation.clone(),
            indexed_text: verified_card.passage.clone(),
        };
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_verify_gen,
            |s| s.recipes_citation_error = None,
            move |_| verify_citation_freshness(&target),
            move |s, res, _| {
                if !s.recipe_selected(expected_col.as_deref(), &expected_rec) {
                    return;
                }
                match res {
                    Ok(()) => {
                        s.recipes_citation_error = None;
                        s.status_notice = Some(format!(
                            "Verified fresh on disk: {} [{}].",
                            verified_card.relative_path, verified_card.citation
                        ));
                        s.recipes_verified_citation = Some(verified_card);
                    }
                    Err(err) => {
                        s.recipes_verified_citation = None;
                        s.recipes_citation_error = Some(err.clone());
                        s.status_notice = Some(err);
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    fn trigger_export_recipe_report(&mut self, as_json: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return self.set_local_status_notice(
                "Unlock Cloak and exit preview mode before exporting a recipe report.".into(),
                cx,
            );
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let Some(run) = ui.recipes_run_result.clone() else {
            return;
        };
        let cmp_opt = ui.recipes_comparison.clone();
        let expected_col = ui.recipes_selected_collection_id.clone();
        let expected_rec = ui.recipes_selected_id.clone();
        let run_gen = ui.recipes_run_gen;
        let ext = Format::pick(as_json, "json", "md");
        let suggested = safe_report_filename(&run.recipe_title, ext);
        let default_dir = self.service.data_dir().join("recipe-reports");
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(dest_path))) = rx.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if this.session.read(cx).locked {
                    return;
                }
                let ui = local_ui_entity(&this.window_id, cx).read(cx);
                if !ui.recipe_selected(expected_col.as_deref(), &expected_rec)
                    || ui.recipes_run_gen != run_gen
                    || ui.recipes_run_result.is_none()
                {
                    return this.set_local_status_notice(
                        "Collection or recipe changed before saving — re-run the recipe before \
                         exporting."
                            .into(),
                        cx,
                    );
                }
                if !this.grant_still_active_for_root(&run.folder_root) {
                    return this.set_local_status_notice(
                        "Approved folder access was revoked before export — re-grant and re-run \
                         the recipe first."
                            .into(),
                        cx,
                    );
                }
                this.bump_and_spawn_local_bg(
                    true,
                    |s| &mut s.recipes_export_gen,
                    |s| {
                        s.recipes_exporting = true;
                        s.recipes_export_notice = None;
                    },
                    move |_| {
                        let content = if as_json {
                            format_recipe_report_json(&run, cmp_opt.as_ref())?
                        } else {
                            format_recipe_report_markdown(&run, cmp_opt.as_ref())
                        };
                        let bytes = export_recipe_report_atomic(&dest_path, content.as_bytes())?;
                        Ok::<_, String>(format!(
                            "Exported owner-only (0600) report ({}) to {}.",
                            Format::bytes(bytes),
                            dest_path.display()
                        ))
                    },
                    move |s, result, _| {
                        s.recipes_exporting = false;
                        if s.recipe_selected(expected_col.as_deref(), &expected_rec) {
                            s.status_notice = Some(match result {
                                Ok(message) => {
                                    s.recipes_export_notice = Some(message.clone());
                                    message
                                }
                                Err(err) => err,
                            });
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn trigger_save_document_recipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let ui = ent.read(cx);
        let editor = RecipeEditor::from_ui(ui);
        let replacing_id = ui.recipes_editing_id.clone();
        let saved_raw = editor.raw(cx);
        let title = saved_raw.0.trim().to_owned();
        let phrases = parse_phrases_field(saved_raw.1.trim());
        let svc = self.service.clone();
        let replacing_bg = replacing_id.clone();
        let expected_gen = ent.update(cx, |s, _| {
            s.recipes_mutate_gen = s.recipes_mutate_gen.saturating_add(1);
            s.recipes_mutate_gen
        });
        let weak_ent = ent.downgrade();
        let win_handle = window.window_handle();
        cx.spawn(async move |weak_self, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let saved = svc.recipes_save(&title, phrases, replacing_bg.as_deref())?;
                    let shelf = svc.recipes_list()?;
                    Ok::<_, String>((saved, shelf))
                })
                .await;
            let locked = weak_self
                .read_with(cx, |this, cx| this.session.read(cx).locked)
                .unwrap_or(true);
            let mut cleared = false;
            let _ = weak_ent.update(cx, |s, cx| {
                if s.recipes_mutate_gen != expected_gen {
                    return;
                }
                match res {
                    Ok((saved, shelf)) => {
                        s.recipes_shelf = shelf;
                        s.recipes_shelf_error = None;
                        s.invalidate_recipes_scoped_state();
                        if !locked
                            && editor.raw(cx) == saved_raw
                            && s.recipes_editing_id == replacing_id
                        {
                            cleared = true;
                            s.recipes_selected_id = saved.id.clone();
                            s.recipes_editing_id = None;
                            s.recipes_tab = RecipesSubTab::RunRecipe;
                            s.status_notice = Some(format!(
                                "Saved recipe '{}' ({}) to recipes.sqlite3.",
                                saved.title,
                                Format::plural(saved.phrases.len(), "phrase", "phrases")
                            ));
                        } else {
                            s.status_notice = Some(format!(
                                "Saved recipe '{}' — kept your newer edits in the editor.",
                                saved.title
                            ));
                        }
                    }
                    Err(err) => s.status_notice = Some(err),
                }
                cx.notify();
            });
            if cleared {
                let _ = win_handle.update(cx, |_, window, cx| {
                    if editor.raw(cx) == saved_raw {
                        editor.fill(None, window, cx);
                    }
                });
            }
            let _ = weak_self.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn trigger_delete_document_recipe(&mut self, recipe: DocumentRecipe, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let svc = self.service.clone();
        let target_title = recipe.title;
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_mutate_gen,
            |_| {},
            move |_| {
                let deleted = svc.recipes_delete(&recipe.id)?;
                let shelf = svc.recipes_list()?;
                Ok::<_, String>((deleted, shelf))
            },
            move |s, res, _| match res {
                Ok((deleted, shelf)) => {
                    s.recipes_shelf = shelf;
                    s.recipes_selected_id = BUILTIN_RENEWAL_RECIPE_ID.into();
                    s.recipes_editing_id = None;
                    s.invalidate_recipes_scoped_state();
                    s.status_notice = Some(if deleted {
                        format!(
                            "Deleted recipe '{target_title}' from recipes.sqlite3 (documents \
                             were not modified)."
                        )
                    } else {
                        format!("Recipe '{target_title}' was already removed.")
                    });
                }
                Err(err) => s.status_notice = Some(err),
            },
            cx,
        );
    }

    fn trigger_offline_readiness_checks(
        &self,
        grant: Option<ProjectGrant>,
        recipe: DocumentRecipe,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let svc = self.service.clone();
        let expected_col = grant.as_ref().map(|g| g.id.clone());
        let expected_rec = recipe.id.clone();
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.recipes_readiness_gen,
            |s| {
                s.recipes_readiness_running = true;
                s.recipes_readiness_checks.clear();
            },
            move |_| {
                // 1 & 2. Single-pass symlink- & reparse-safe FTS5 index + selected recipe scan
                let library = |ready, detail| RecipeReadinessCheckItem {
                    id: "readiness-library",
                    label: "Document Search (FTS5)",
                    ready,
                    detail,
                };
                let scan = |ready, detail| RecipeReadinessCheckItem {
                    id: "readiness-recipe",
                    label: "Selected Recipe Scan",
                    ready,
                    detail,
                };
                let mut checks = match grant {
                    None => {
                        let missing = "No approved collection folder selected. Grant a folder in Memory & Projects first.";
                        let approve = "Approve and select a collection folder first.";
                        vec![library(false, missing.into()), scan(false, approve.into())]
                    }
                    Some(g) => match run_document_recipe_on_folder(&g.root_path, &recipe) {
                        Ok(run) => {
                            let readable = run.sources.iter().filter(|s| s.had_text).count();
                            let docs = Format::plural(run.total_docs, "document", "documents");
                            let clauses = Format::plural(run.total_hits, "clause", "clauses");
                            let indexed = format!("Indexed {docs} ({readable} readable) in '{}'.", g.name);
                            let matched = format!(
                                "'{}' scanned {docs} ({} matched, {clauses}).",
                                run.recipe_title, run.matched_docs
                            );
                            let has_docs = run.total_docs > 0;
                            vec![library(has_docs && readable > 0, indexed), scan(has_docs, matched)]
                        }
                        Err(err) => vec![
                            library(false, format!("Could not index '{}': {err}", g.name)),
                            scan(false, err),
                        ],
                    },
                };
                // 3. Local model availability
                let models = svc.workspace_agent_snapshot().local_models;
                let runnable: Vec<_> = models
                    .iter()
                    .filter(|m| m.installed && m.runnable_on_host)
                    .map(|m| m.display_name.as_str())
                    .collect();
                checks.push(RecipeReadinessCheckItem {
                    id: "readiness-model",
                    label: "Local Model Runtime",
                    ready: !runnable.is_empty(),
                    detail: if runnable.is_empty() {
                        "No host-runnable local model installed yet. Download or import one in \
                         Local -> Models."
                            .into()
                    } else {
                        format!(
                            "{} ready on this device ({}).",
                            Format::plural(runnable.len(), "local model", "local models"),
                            runnable[..runnable.len().min(2)].join(", ")
                        )
                    },
                });
                // 4. Recipes SQLite shelf check
                let shelf = svc.recipes_list();
                checks.push(RecipeReadinessCheckItem {
                    id: "readiness-shelf",
                    label: "Saved Recipes Shelf (recipes.sqlite3)",
                    ready: shelf.as_ref().is_ok_and(|list| !list.is_empty()),
                    detail: match shelf {
                        Ok(list) => format!(
                            "{} available offline (including built-in Renewal Review).",
                            Format::plural(list.len(), "recipe", "recipes")
                        ),
                        Err(err) => err,
                    },
                });
                checks
            },
            move |s, checks, _| {
                s.recipes_readiness_running = false;
                if !s.recipe_selected(expected_col.as_deref(), &expected_rec) {
                    return;
                }
                let ready_n = checks.iter().filter(|c| c.ready).count();
                s.status_notice = Some(format!(
                    "Offline readiness check complete: {ready_n}/{} ready.",
                    checks.len()
                ));
                s.recipes_readiness_checks = checks;
            },
            cx,
        );
        cx.notify();
    }

    // --- Wave 6B Scrubbed Chat JSONL handler ---

    fn trigger_recipe_preview(&self, fmt: &'static str, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let threads: Vec<Arc<ConversationThread>> = self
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
                    format!(
                        "No local conversation turns available for {fmt} preview (0 threads with \
                         messages). Start a local chat first."
                    )
                } else {
                    format!(
                        "Built {fmt} preview from {} ({}, {} unique, {} deduped): {} redacted, \
                         {} (~{}).",
                        Format::plural(res.thread_count, "thread", "threads"),
                        Format::plural(res.raw_turn_count, "turn", "turns"),
                        res.included_record_count,
                        res.deduped_count,
                        Format::plural(res.secrets_redacted, "secret", "secrets"),
                        Format::bytes(res.output_bytes as u64),
                        Format::plural(res.approx_tokens, "token", "tokens"),
                    )
                });
                s.recipe_preview = Some(res);
            },
            cx,
        );
        cx.notify();
    }

    fn render_recipe_preview_section(
        &self,
        res: RecipePreviewResult,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if res.raw_turn_count == 0 {
            return PostureBanner::new(
                NoticeTone::InfoBlue,
                "No Local Conversation Turns to Export",
            )
            .body(format!(
                "Inspected local workspace threads for {} (0 threads with messages). Start a \
                     local conversation in Chat first.",
                res.format
            ))
            .render(cx)
            .into_any_element();
        }
        let trunc = Format::pick(
            res.truncated_preview,
            " Preview shows complete leading JSONL lines; Copy copies full scrubbed JSONL.",
            "",
        );
        let copy_btn = recipe_copy_button(
            "recipe-preview-copy-btn",
            "Copy Scrubbed JSONL",
            res.full_jsonl,
            "Copied full scrubbed recipe JSONL to clipboard.",
            cx,
        );
        let clear_cb = ws_cb(
            |t, cx| t.update_local_ui(cx, |s| s.recipe_preview = None),
            cx,
        );
        let threads = format!("{} / {}", res.thread_count, res.raw_turn_count);
        let records = res.included_record_count;
        let deduped = res.deduped_count;
        let secrets = res.secrets_redacted;
        let bytes = res.output_bytes;
        let format = res.format;
        let tokens = Format::plural(res.approx_tokens, "token", "tokens");
        let record_summary = format!("{records} unique ({deduped} deduped)");
        let scrubber = "PrivacyShield::scrub_secrets".to_owned();
        let output = Format::bytes(bytes as u64);
        let estimate = format!("~{tokens} · {format}");
        let metrics = [
            ("Threads & Turns", threads, record_summary),
            ("Secrets Redacted", secrets.to_string(), scrubber),
            ("Scrubbed Output", output, estimate),
        ];
        let subtitle = format!(
            "Computed locally over {} ({}, {} redacted).{trunc}",
            Format::plural(res.thread_count, "thread", "threads"),
            Format::plural(res.raw_turn_count, "turn", "turns"),
            Format::plural(secrets, "secret", "secrets"),
        );
        let metadata = format!(
            "format={format} | records={records} | deduped={deduped} | secrets_redacted={secrets} | bytes={bytes}"
        );
        let card = ClampedPreviewCard::new(
            "recipe-preview",
            (
                format!("Scrubbed {format} Preview"),
                subtitle,
                metadata,
                res.preview_excerpt,
            ),
            ("Clear Preview", "Clear", clear_cb),
        );
        UiSurface::col()
            .child(MetricStrip::tuples(metrics, cx))
            .child(card.mono_body().primary(Some(copy_btn)))
            .into_any_element()
    }

    pub(crate) fn render_local_recipes_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        let sess = self.session.read(cx).clone();
        let grants = self.active_project_grants();
        self.sync_recipes_shelf_and_selection(&grants, sess.policy_epoch, cx);

        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let active_tab = ui.recipes_tab;
        let shelf = ui.recipes_shelf.clone();
        let shelf_err = ui.recipes_shelf_error.clone();
        let body = match active_tab {
            RecipesSubTab::DraftManage => self.render_recipes_draft_tab(&sess, cx),
            RecipesSubTab::ScrubbedJsonl => self.render_recipes_jsonl_tab(sess.locked, cx),
            RecipesSubTab::RunRecipe | RecipesSubTab::OfflineReadiness => {
                let recipe = shelf
                    .iter()
                    .find(|r| r.id == ui.recipes_selected_id)
                    .cloned()
                    .unwrap_or_else(DocumentRecipe::built_in_renewal_review);
                let id = ui.recipes_selected_collection_id.as_deref();
                let grant = id
                    .and_then(|id| grants.iter().find(|g| g.id == id))
                    .cloned();
                if active_tab == RecipesSubTab::RunRecipe {
                    self.render_recipes_run_tab(&grants, &shelf, grant, recipe, &sess, cx)
                } else {
                    self.render_recipes_readiness_tab(&grants, &shelf, grant, recipe, &sess, cx)
                }
            }
        };

        let saved = format!("{} saved", Format::plural(shelf.len(), "recipe", "recipes"));
        let pill = local_boundary_pill(&saved, PrivacyBadgeTone::LocalOnly, cx).into_any_element();
        let description = "Saved document-review recipes (recipes.sqlite3) over approved local \
                           collections with live citation verification, comparison, and report export, \
                           plus Scrubbed Chat JSONL export.";
        local_page_shell("local-recipes-page")
            .child(
                PageHeader::new("Recipes")
                    .maybe_subtitle(Some(description.into()))
                    .maybe_right(Some(pill))
                    .render(cx),
            )
            .child(
                UiSurface::bar()
                    .id("recipes-subtab-bar")
                    .gap_1p5()
                    .children(RecipesSubTab::ALL.iter().copied().map(|tab| {
                        Btn::v_choice(
                            tab.id(),
                            tab.label(),
                            tab == active_tab,
                            move |this, cx| this.update_local_ui(cx, |s| s.recipes_tab = tab),
                            cx,
                        )
                    })),
            )
            .children(shelf_err.map(|err| {
                PostureBanner::new(
                    NoticeTone::ErrorRed,
                    "Recipes Shelf Error (recipes.sqlite3)",
                )
                .body(err)
                .render(cx)
            }))
            .child(body)
    }

    fn render_recipes_collection_picker(
        &self,
        grants: &[ProjectGrant],
        selected_col_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if grants.is_empty() {
            let open_btn = Btn::v_primary(
                "recipes-open-projects-btn",
                "Manage Approved Folders",
                false,
                |t, cx| t.navigate_local_page(LocalPage::MemoryProjects, cx),
                cx,
            )
            .into_any_element();
            return render_empty_state(
                "recipes-no-collections",
                "No approved collection folders yet",
                "Approve a folder in Memory & Projects to run document recipes offline.",
                Some(open_btn),
                cx,
            )
            .into_any_element();
        }
        Row::sub(
            "Approved Collection Folder",
            "Changing the selected collection immediately invalidates stale match, comparison, \
             and export state.",
            UiSurface::bar()
                .gap_1()
                .children(grants.iter().enumerate().map(|(ix, g)| {
                    let grant = g.clone();
                    Btn::v_choice(
                        format!("recipes-col-{ix}"),
                        g.name.clone(),
                        selected_col_id == Some(g.id.as_str()),
                        move |this, cx| this.select_recipe_collection(&grant, cx),
                        cx,
                    )
                })),
            cx,
        )
    }

    fn render_recipes_run_tab(
        &self,
        grants: &[ProjectGrant],
        shelf: &[DocumentRecipe],
        selected_grant: Option<ProjectGrant>,
        selected_recipe: DocumentRecipe,
        sess: &crate::state::AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let running = ui.recipes_running_match;
        let exporting = ui.recipes_exporting;
        let only_matched = ui.recipes_only_matched_docs;
        let run_res = ui.recipes_run_result.clone();
        let cmp_res = ui.recipes_comparison.clone();
        let verified_cit = ui.recipes_verified_citation.clone();
        let cit_err = ui.recipes_citation_error.clone();
        let export_note = ui.recipes_export_notice.clone();
        let locked = sess.locked;
        let collection = self.render_recipes_collection_picker(
            grants,
            selected_grant.as_ref().map(|g| g.id.as_str()),
            cx,
        );
        let phrases = format!("Search phrases: {}", selected_recipe.phrases.join(" · "));
        let disabled = locked || running;
        let mut shelf_actions = recipe_choices("recipes-pick", shelf, &selected_recipe, cx);
        if !selected_recipe.built_in {
            let edit = selected_recipe.clone();
            let delete = selected_recipe.clone();
            let edit_button = recipe_editor_button(
                "recipes-edit-selected",
                "Edit",
                Btn::Ghost,
                disabled,
                move |this, window, cx| {
                    let ui = local_ui_entity(&this.window_id, cx);
                    RecipeEditor::from_ui(ui.read(cx)).fill(Some(&edit), window, cx);
                    this.update_local_ui(cx, |s| {
                        s.recipes_editing_id = Some(edit.id.clone());
                        s.recipes_tab = RecipesSubTab::DraftManage;
                    });
                },
                cx,
            );
            let delete_button = Btn::view(
                "recipes-delete-selected",
                "Delete",
                Btn::Danger,
                disabled,
                move |t, cx| t.trigger_delete_document_recipe(delete.clone(), cx),
                cx,
            );
            shelf_actions = shelf_actions.child(Btn::pair(edit_button, delete_button));
        }

        let run_button = Btn::v_primary(
            "recipes-run-now",
            Format::pick(running, "Scanning…", "Run on This Device"),
            disabled || selected_grant.is_none(),
            move |t, cx| {
                if let Some(g) = selected_grant.clone() {
                    t.trigger_run_document_recipe(g, selected_recipe.clone(), cx);
                }
            },
            cx,
        );
        let mut run_actions = UiSurface::row_wrap().child(run_button);
        if run_res.is_some() {
            let compare = cx.listener(|this, _, _, cx| {
                this.update_local_ui(cx, |s| {
                    s.recipes_comparison =
                        s.recipes_run_result.as_ref().map(build_recipe_comparison);
                });
            });
            let export = |id: &'static str, label: &'static str, json| {
                let click =
                    cx.listener(move |this, _, _, cx| this.trigger_export_recipe_report(json, cx));
                Btn::of(id, label, Btn::Ghost, disabled || exporting, click)
            };
            let markdown = Format::pick(exporting, "Exporting…", "Export Markdown…");
            run_actions = run_actions
                .child(Btn::of(
                    "recipes-compare-btn",
                    "Compare Across Docs",
                    Btn::Ghost,
                    disabled,
                    compare,
                ))
                .child(export("recipes-export-md-btn", markdown, false))
                .child(export("recipes-export-json-btn", "Export JSON…", true));
        }

        let selector_rows = [
            Row::sub(
                "Saved Recipe Shelf (recipes.sqlite3)",
                phrases,
                shelf_actions,
                cx,
            ),
            collection,
            Row::sub(
                "Run Recipe, Compare & Export",
                "Searches the selected approved folder offline and verifies citations against live \
                 disk bytes before opening.",
                run_actions,
                cx,
            ),
            self.local_check_row(
                "Filter Matching Documents",
                "Hide documents with 0 matching clauses in the results list below.",
                (
                    "recipes-only-matched-toggle",
                    "Show matched documents only",
                    only_matched,
                    false,
                ),
                |s, v| s.recipes_only_matched_docs = v,
                cx,
            ),
        ];

        UiSurface::col()
            .child(UiSurface::group_rows(
                "recipes-run-controls",
                selector_rows,
                cx,
            ))
            .when_some(export_note, |el, msg| {
                el.child(
                    PostureBanner::new(NoticeTone::LiveGreen, "Report Exported")
                        .body(msg)
                        .render(cx),
                )
            })
            .when_some(cit_err, |el, msg| {
                el.child(bordered_alert_card(
                    Some("recipes-citation-error-card"),
                    NoticeTone::ErrorRed,
                    "Citation Out of Date — Re-run Recipe Required",
                    "recipes-citation-error-text",
                    msg,
                    None,
                    cx,
                ))
            })
            .when_some(verified_cit, |el, cit| {
                let close_cb = ws_cb(
                    |t, cx| t.update_local_ui(cx, |s| s.recipes_verified_citation = None),
                    cx,
                );
                el.child(ClampedPreviewCard::new(
                    "recipes-verified-citation",
                    (
                        format!("Verified Passage · {}", cit.relative_path),
                        format!("Verified fresh on disk · Collection: {}", cit.folder_name),
                        cit.citation,
                        cit.passage,
                    ),
                    ("Close Passage", "Close", close_cb),
                ))
            })
            .when_some(cmp_res, |el, cmp| {
                let root_opt = run_res.as_ref().map(|r| r.folder_root.as_path());
                el.child(self.render_recipe_comparison_card(cmp, root_opt, locked, cx))
            })
            .when_some(run_res, |el, run| {
                el.child(self.render_recipe_run_results(run, locked, only_matched, cx))
            })
            .into_any_element()
    }

    fn render_recipe_comparison_card(
        &self,
        cmp: RecipeComparisonReport,
        folder_root: Option<&Path>,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        UiSurface::titled_card(
            "recipes-comparison-card",
            format!("Cross-Document Comparison · {}", cmp.recipe_title),
            Some(cmp.summary.into()),
            None,
            cx,
        )
        .when(!cmp.missing_clause_docs.is_empty(), |el| {
            el.child(
                PostureBanner::new(
                    NoticeTone::SecurityOrange,
                    format!(
                        "Documents Missing Matching Clauses ({})",
                        cmp.missing_clause_docs.len()
                    ),
                )
                .body(cmp.missing_clause_docs.join(" · "))
                .render(cx),
            )
        })
        .children(
            cmp.grounded_findings
                .into_iter()
                .take(24)
                .enumerate()
                .map(|(ix, entry)| {
                    let terms_note = if entry.extracted_terms.is_empty() {
                        String::new()
                    } else {
                        format!(" · Key terms: {}", entry.extracted_terms.join(", "))
                    };
                    recipe_match_row(
                        format!(
                            "[{}] {} ({})",
                            entry.citation_index,
                            Format::middle_truncate(&entry.relative_path, 48),
                            entry.citation
                        ),
                        format!("Matched: {}{terms_note}", entry.matched_phrases.join(", ")),
                        (format!("recipes-cmp-open-{ix}"), "Verify Citation"),
                        folder_root,
                        VerifiedRecipeCitation {
                            relative_path: entry.relative_path,
                            citation: entry.citation,
                            passage: entry.passage,
                            folder_name: cmp.folder_name.clone(),
                        },
                        locked,
                        cx,
                    )
                }),
        )
    }

    fn render_recipe_run_results(
        &self,
        run: RecipeRunResult,
        locked: bool,
        only_matched: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut visible_sources = run
            .sources
            .into_iter()
            .filter(|doc| !only_matched || !doc.hits.is_empty())
            .peekable();
        let empty = if run.total_docs == 0 {
            Some((
                "No Supported Documents Indexed",
                "Add readable text, Markdown, code, or PDF files to the approved folder.",
            ))
        } else if visible_sources.peek().is_none() {
            Some((
                "No Matching Documents",
                "0 documents matched the selected recipe. Uncheck 'Show matched documents \
                 only' above to inspect all indexed documents.",
            ))
        } else {
            None
        };
        let collection = format!("Collection: {}", run.folder_name);
        let recipe = format!("Recipe: {}", run.recipe_title);
        let timestamp = format!("Ran at {}", run.ran_at);
        let metrics = [
            ("Indexed Documents", run.total_docs, collection),
            ("Matched Documents", run.matched_docs, recipe),
            ("Matching Clauses", run.total_hits, timestamp),
        ]
        .map(|(label, count, detail)| (label, count.to_string(), detail));
        UiSurface::col()
            .child(MetricStrip::tuples(metrics, cx))
            .children(empty.map(|(title, detail)| {
                PostureBanner::new(NoticeTone::Neutral, title)
                    .body(detail)
                    .render(cx)
            }))
            .children(visible_sources.enumerate().map(|(doc_ix, doc)| {
                UiSurface::titled_card(
                    format!("recipes-doc-{doc_ix}"),
                    format!(
                        "{} · {}",
                        Format::middle_truncate(&doc.relative_path, 58),
                        Format::plural(doc.hits.len(), "clause", "clauses")
                    ),
                    None,
                    None,
                    cx,
                )
                .when(doc.hits.is_empty(), |card| {
                    let detail = Format::pick(
                        doc.had_text,
                        "No matching clause found in indexed passages. Review the original.",
                        "No readable passages. Review the original.",
                    );
                    card.child(UiSurface::quiet(detail, cx))
                })
                .children(doc.hits.into_iter().enumerate().map(|(hit_ix, hit)| {
                    let row = recipe_match_row(
                        format!(
                            "[{}] · matched: {}",
                            hit.citation,
                            hit.matched_phrases.join(", ")
                        ),
                        Format::end_truncate(&hit.passage.replace('\n', " "), 200),
                        (
                            format!("recipes-verify-hit-{doc_ix}-{hit_ix}"),
                            "Verify & Open",
                        ),
                        Some(&run.folder_root),
                        VerifiedRecipeCitation {
                            relative_path: hit.relative_path,
                            citation: hit.citation,
                            passage: hit.passage,
                            folder_name: run.folder_name.clone(),
                        },
                        locked,
                        cx,
                    );
                    UiSurface::card(format!("recipes-hit-{doc_ix}-{hit_ix}"), cx).child(row)
                }))
            }))
    }

    fn render_recipes_draft_tab(
        &self,
        sess: &crate::state::AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let brief_in = ui.recipes_brief_input.clone();
        let editor = RecipeEditor::from_ui(ui);
        let editing = ui.recipes_editing_id.is_some();
        let cloud_err = ui.recipes_cloud_error.clone();
        let locked = sess.locked;
        let profile = sess.security_profile;
        let offline = sess.offline_session_enforced;
        let live_brief = read_input_trimmed(&brief_in, cx);
        let live_secret_kinds: BTreeSet<_> = PrivacyShield::detect_secrets(&live_brief)
            .into_iter()
            .map(|h| h.kind)
            .collect();
        let has_secrets = !live_secret_kinds.is_empty();
        let cloud_blocked_reason = if offline {
            Some(
                "Offline Session is enforced: cloud recipe brief preview is disabled. Use Draft Locally or Write Manually.",
            )
        } else if !profile.allows_near() {
            Some("NEAR requires Private cloud. You can still draft locally.")
        } else {
            None
        };
        // Immediately drop stale cloud previews whenever the user edits the brief text.
        let active_cloud_prev = ui
            .recipes_cloud_preview
            .as_ref()
            .filter(|p| p.source_brief == live_brief)
            .cloned();

        let samples = SAMPLE_RECIPE_BRIEFS
            .iter()
            .enumerate()
            .map(|(ix, &(label, text))| {
                let input = brief_in.clone();
                recipe_editor_button(
                    format!("recipes-sample-brief-{ix}"),
                    label,
                    Btn::Ghost,
                    locked,
                    move |this, window, cx| {
                        if let Some(input) = &input {
                            input.update(cx, |st, cx| st.set_value(text, window, cx));
                        }
                        this.update_local_ui(cx, |s| {
                            s.recipes_cloud_preview = None;
                            s.recipes_cloud_error = None;
                        });
                    },
                    cx,
                )
            });
        let samples = UiSurface::bar().gap_1().children(samples);
        let brief_for_local = brief_in.clone();
        let brief_field = brief_in
            .as_ref()
            .map(|i| Input::new(i).id("recipes-brief-input").w_full());
        let draft_editor = editor.clone();
        UiSurface::col()
            .child(UiSurface::section_header(
                "Draft from Brief (Local Offline or Reviewed Cloud Preview)",
                Some(
                    "Describe what clauses to find using fictional terms. None of your approved \
                     folders, files, or memory ever enter this builder."
                        .into(),
                ),
                cx,
            ))
            .child(samples)
            .children(brief_field)
            .when(has_secrets, |el| {
                el.child(PostureBanner::new(NoticeTone::ErrorRed, "Secret Detected in Brief").body(format!(
                        "Remove {} from this brief before previewing or sending to a cloud model.",
                        live_secret_kinds.into_iter().collect::<Vec<_>>().join(", ")
                    )).render(cx))
            })
            .children(
                cloud_blocked_reason.map(|msg| {
                    PostureBanner::new(NoticeTone::Neutral, "Cloud Recipe Drafting Paused").body(msg).render(cx)
                }),
            )
            .child(
                UiSurface::row_wrap()
                    .child(recipe_editor_button(
                        "recipes-draft-locally-btn",
                        "Draft Locally (Offline)",
                        Btn::Primary,
                        locked,
                        move |this, window, cx| {
                            let brief = read_input_trimmed(&brief_for_local, cx);
                            match draft_recipe_locally_from_brief(&brief) {
                                Ok(draft) => {
                                    draft_editor.fill(Some(&draft), window, cx);
                                    this.update_local_ui(cx, |s| {
                                        s.recipes_editing_id = None;
                                        s.recipes_cloud_error = None;
                                        s.status_notice = Some(format!(
                                            "Drafted '{}' locally with {} — review or edit below \
                                             then click Save Recipe.",
                                            draft.title,
                                            Format::plural(draft.phrases.len(), "phrase", "phrases")
                                        ));
                                    });
                                }
                                Err(err) => this.set_local_status_notice(err, cx),
                            }
                        },
                        cx,
                    ))
                    .child(recipe_editor_button(
                        "recipes-preview-cloud-brief-btn",
                        "Review Cloud Brief (NEAR)…",
                        Btn::Ghost,
                        locked || cloud_blocked_reason.is_some() || has_secrets,
                        move |this, _, cx| {
                            let brief = read_input_trimmed(&brief_in, cx);
                            let preview =
                                prepare_cloud_recipe_brief_preview(&brief, profile, offline);
                            this.update_local_ui(cx, |s| {
                                (s.recipes_cloud_preview, s.recipes_cloud_error) = match preview {
                                    Ok(preview) => (Some(preview), None),
                                    Err(err) => (None, Some(err)),
                                };
                            });
                        },
                        cx,
                    )),
            )
            .children(cloud_err.map(|err| {
                PostureBanner::new(NoticeTone::SecurityOrange, "Cloud Brief Preview Blocked").body(err).render(cx)
            }))
            .children(active_cloud_prev.map(|prev| self.render_cloud_brief_preview_card(prev, cx)))
            .child(
                UiSurface::titled_card("recipes-manual-editor-card", Format::pick(
                        editing,
                        "Edit Saved Recipe",
                        "Create or Save Recipe (1–12 Phrases)",
                    ), Some(
                        "Persisted directly in <data_dir>/recipes.sqlite3. Separate phrases with \
                         commas, semicolons, or newlines."
                            .into(),
                    ), None, cx)
                .when_some(editor.title.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id("recipes-title-input").w_full())
                })
                .when_some(editor.phrases.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id("recipes-phrases-input").w_full())
                })
                .child(Btn::pair(
                    recipe_editor_button(
                        "recipes-save-btn",
                        Format::pick(editing, "Update Recipe", "Save Recipe"),
                        Btn::Primary,
                        locked,
                        Self::trigger_save_document_recipe,
                        cx,
                    ),
                    recipe_editor_button(
                        "recipes-clear-editor-btn",
                        "Clear",
                        Btn::Ghost,
                        locked,
                        move |this, window, cx| {
                            editor.fill(None, window, cx);
                            this.update_local_ui(cx, |s| s.recipes_editing_id = None);
                        },
                        cx,
                    ),
                )),
            )
            .into_any_element()
    }

    fn render_cloud_brief_preview_card(
        &self,
        prev: CloudRecipeBriefPreview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy_btn = recipe_copy_button(
            "recipes-cloud-copy-prompt",
            "Copy Reviewed Prompt",
            prev.request_prompt,
            "Copied reviewed NEAR recipe prompt to clipboard (0 Library files attached).",
            cx,
        );
        let dismiss_cb = ws_cb(
            |t, cx| t.update_local_ui(cx, |s| s.recipes_cloud_preview = None),
            cx,
        );
        ClampedPreviewCard::new(
            "recipes-cloud-preview",
            (
                format!("Reviewed Cloud Brief Preview · {}", prev.privacy_profile),
                format!(
                    "{} · Preview only (nothing has been sent automatically; zero folders or \
                     documents attached).",
                    prev.destination
                ),
                format!(
                    "secrets_scrubbed={} | zero_library_attached={}",
                    prev.secrets_scrubbed, prev.zero_library_attached
                ),
                prev.wire_preview_json,
            ),
            ("Close Preview", "Close", dismiss_cb),
        )
        .mono_body()
        .primary(Some(copy_btn))
        .into_any_element()
    }

    fn render_recipes_readiness_tab(
        &self,
        grants: &[ProjectGrant],
        shelf: &[DocumentRecipe],
        selected_grant: Option<ProjectGrant>,
        selected_recipe: DocumentRecipe,
        sess: &crate::state::AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let running = ui.recipes_readiness_running;
        let checks = ui.recipes_readiness_checks.clone();
        let selected_col_id = selected_grant.as_ref().map(|g| g.id.as_str());
        let has_checks = !checks.is_empty();
        let locked = sess.locked;

        UiSurface::col()
            .child(UiSurface::group_rows(
                "recipes-readiness-controls",
                [
                    self.render_recipes_collection_picker(grants, selected_col_id, cx),
                    Row::sub(
                        "Recipe to Verify Offline",
                        format!("Selected: {}", selected_recipe.title),
                        recipe_choices("recipes-ready-pick", shelf, &selected_recipe, cx),
                        cx,
                    ),
                    Row::view_action(
                        "Run Honest Offline Readiness Checks",
                        "Tests real FTS5 document indexing, selected recipe matching, host-runnable \
                         local model presence, and recipes.sqlite3 readability on this device.",
                        (
                            "recipes-run-readiness-btn",
                            Format::pick(running, "Checking…", "Test Offline Readiness"),
                            Btn::Primary,
                            locked || running,
                        ),
                        move |t, cx| t.trigger_offline_readiness_checks(
                            selected_grant.clone(),
                            selected_recipe.clone(),
                            cx,
                        ),
                        cx,
                    ),
                ],
                cx,
            ))
            .when(has_checks, |el| {
                let rows = checks.into_iter().map(|c| {
                    let (label, tone) = if c.ready {
                        ("Ready", PrivacyBadgeTone::LocalOnly)
                    } else {
                        ("Action Needed", PrivacyBadgeTone::Caution)
                    };
                    Row::sub(c.label, c.detail, local_boundary_pill(label, tone, cx), cx)
                });
                el.child(UiSurface::group_rows("recipes-readiness-results", rows, cx))
            })
            .when(!has_checks && !running, |el| {
                el.child(UiSurface::selectable_text(
                    "recipes-readiness-empty-note",
                    "Click Test Offline Readiness above to verify your selected collection, \
                     recipe, local model, and SQLite shelf before going offline.",
                    cx,
                ))
            })
            .into_any_element()
    }

    fn render_recipes_jsonl_tab(&self, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let fmt = ui.recipe_format;
        let running = ui.recipe_running;
        let preview = ui.recipe_preview.clone();
        let ws = self.service.workspace_agent_snapshot();
        let threads = ws.thread_summaries.len();
        let msgs: usize = ws.thread_summaries.iter().map(|t| t.message_count).sum();
        let preview_el = preview.map(|r| self.render_recipe_preview_section(r, cx));
        const FMTS: &[(&str, &str)] = &[
            ("ChatML JSONL", "ChatML JSONL"),
            ("ShareGPT JSONL", "ShareGPT JSONL"),
            ("DPO JSONL", "DPO JSONL"),
            ("GRPO JSONL", "GRPO JSONL"),
        ];
        UiSurface::col()
            .child(UiSurface::section_header(
                "Scrubbed Chat JSONL Export",
                Some(
                    "Build Privacy-Shield-scrubbed ChatML, ShareGPT, DPO, and GRPO training \
                     JSONL over real local workspace conversations (Wave 6B tool)."
                        .into(),
                ),
                cx,
            ))
            .child(UiSurface::group_rows(
                "recipes-builder-group",
                [
                    self.local_choice_row(
                        "Export Dataset Format",
                        "Secrets are scrubbed with PrivacyShield::scrub_secrets before formatting.",
                        ("recipe-fmt", FMTS, fmt),
                        |s, lbl| {
                            if s.recipe_format != lbl {
                                s.recipe_format = lbl;
                                s.recipe_preview = None;
                            }
                        },
                        cx,
                    ),
                    Row::view_action(
                        "Generate Scrubbed Recipe Preview",
                        format!(
                            "Target format: {fmt} · Live workspace: {} ({}).",
                            Format::plural(threads, "thread", "threads"),
                            Format::plural(msgs, "message", "messages"),
                        ),
                        (
                            "recipe-preview-run",
                            Format::pick(running, "Scrubbing…", "Preview Recipe"),
                            Btn::Primary,
                            locked || running,
                        ),
                        move |t, cx| t.trigger_recipe_preview(fmt, cx),
                        cx,
                    ),
                ],
                cx,
            ))
            .children(preview_el)
            .into_any_element()
    }
}
