//! Links a local answer to its own cloud comparison draft and completed replies.

use super::*;

impl DesktopService {
    /// Starts (or reuses an existing empty/unsent) linked cloud comparison draft from a local
    /// reply ("Ask stronger") without copying local files, memory, preferences, or earlier turns.
    /// Kept unsaved in memory until the first cloud message is actually sent.
    pub fn workspace_start_stronger_comparison_chat(
        &self,
        source_thread_id: &str,
        source_message_id: u64,
        route_id: &str,
        model_id: Option<&str>,
        model_name: &str,
        question: &str,
    ) -> Result<(String, WorkspaceAgentSnapshot), String> {
        let trimmed = question.trim();
        if trimmed.is_empty() {
            return Err("Enter a question before asking a stronger model.".into());
        }
        let mut g = self.lock_inner();
        if g.meta.locked {
            return Err("Unlock Cloak before starting a cloud comparison.".into());
        }
        let paranoid = g.workspace_agent.paranoid_mode || g.door_gateway.is_paranoid_enabled();
        let raw_profile = wire_to_profile(&g.meta.security_profile);
        let profile = if paranoid && raw_profile == SecurityProfile::PrivateCloud {
            SecurityProfile::AnonCloud
        } else {
            raw_profile
        };
        let offline = g.meta.offline_session_enforced;
        let def = route_by_id(route_id);
        if !def.is_cloud || !def.is_allowed(profile, offline) {
            return Err(format!(
                "{} is not allowed under the active privacy settings.",
                def.display_name
            ));
        }
        let src = g
            .workspace_agent
            .thread_by_id(source_thread_id)
            .ok_or_else(|| "Source local conversation was not found.".to_owned())?;
        if !matches!(src.effective_route_id(), "local" | "external_local") {
            return Err("Only local replies can start a stronger cloud comparison.".into());
        }
        let local_answer = src
            .messages
            .iter()
            .find(|m| m.id == source_message_id && m.role == "assistant" && !m.streaming)
            .map(|m| m.content.clone())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "Completed local reply is no longer available to compare.".to_owned())?;
        let source_title = src.title.clone();
        let source_model = src.effective_model_name().to_owned();
        let chosen = g
            .workspace_agent
            .resolve_explicit_selection(route_id, model_id, model_name);
        let target_label = if chosen.display_name.is_empty() {
            def.display_name.to_owned()
        } else {
            chosen.display_name.clone()
        };
        let title = format!("Compare · {}", trimmed.chars().take(36).collect::<String>());
        let link = AnswerComparisonLink {
            source_thread_id: source_thread_id.to_owned(),
            source_thread_title: Some(source_title.clone()),
            source_turn_id: None,
            source_message_id: Some(source_message_id),
            source_model: (!source_model.is_empty()).then_some(source_model),
            question: Some(trimmed.to_owned()),
            local_answer: Some(local_answer),
            target_model: Some(target_label.clone()),
        };
        let log_note = format!(
            "Continued from local chat '{source_title}' on {} ({target_label}). \
             Local files, memory, and earlier messages stayed on this device.",
            def.display_name
        );

        let reusable_id = g
            .workspace_agent
            .threads
            .iter()
            .find(|t| {
                is_unsent_comparison_draft(t)
                    && t.answer_comparison.as_ref().is_some_and(|l| {
                        l.source_thread_id == source_thread_id
                            && l.source_message_id == Some(source_message_id)
                    })
            })
            .map(|t| t.id.clone());

        if let Some(existing_id) = reusable_id {
            let needs_save_sync = if let Some(t) = g.workspace_agent.thread_mut_by_id(&existing_id)
            {
                t.title = title;
                t.mode = ChatMode::Ask;
                t.parent_thread_id = Some(source_thread_id.to_owned());
                t.selected_route_id = route_id.to_owned();
                t.selected_model_id = chosen.model_id;
                t.selected_model = chosen.display_name;
                t.exclude_personal_context = true;
                t.draft = trimmed.to_owned();
                t.answer_comparison = Some(link);
                t.updated_at = short_now();
                t.thread_generation = t.thread_generation.saturating_add(1);
                t.save.draft_rev = t.save.draft_rev.saturating_add(1);
                t.save.content_rev = t.save.content_rev.saturating_add(1);
                t.log_event("compare", log_note);
                t.saved
            } else {
                false
            };
            if g.workspace_agent.active_thread_id != existing_id {
                let prev = g.workspace_agent.active_thread_id.clone();
                g.workspace_agent.previous_active_thread_id = Some(prev);
                g.workspace_agent.active_thread_id = existing_id.clone();
            }
            g.workspace_agent.bump_search_revision();
            if needs_save_sync {
                g = self.save_chat(g, &existing_id, |g| {
                    saved_chat::seed_initial_draft_locked(g, &existing_id)
                });
            }
            if !g.meta.locked {
                g.workspace_agent.active_thread_id = existing_id.clone();
                g.workspace_agent.sync_worker_contract_for_active();
            }
            let snap = finish_ws_update(&mut g, Some(existing_id.clone()));
            return Ok((existing_id, snap));
        }

        let mut fresh = new_empty_thread(
            &title,
            ChatMode::Ask,
            false,
            Some(source_thread_id.to_owned()),
            chosen,
        );
        fresh.selected_route_id = route_id.to_owned();
        fresh.exclude_personal_context = true;
        fresh.draft = trimmed.to_owned();
        fresh.answer_comparison = Some(link);
        fresh.log_event("compare", log_note);
        let id = g.workspace_agent.insert_and_activate_thread(fresh, 0);
        saved_chat::seed_initial_draft_locked(&mut g, &id);
        g.workspace_agent.active_thread_id = id.clone();
        g.workspace_agent.sync_worker_contract_for_active();
        let snap = finish_ws_update(&mut g, Some(id.clone()));
        Ok((id, snap))
    }

    /// Safely discards an empty, unstarted "Ask stronger" comparison draft and switches back to
    /// its source local chat without modifying the original local conversation or writing tombstones.
    pub fn workspace_discard_unsent_comparison_chat(
        &self,
        thread_id: &str,
    ) -> Result<(String, WorkspaceAgentSnapshot), String> {
        let mut g = self.lock_chat_writer(thread_id);
        if g.meta.locked {
            return Err("Unlock Cloak first.".into());
        }
        let (source_id, was_saved) = {
            let t = g
                .workspace_agent
                .thread_by_id(thread_id)
                .ok_or_else(|| "Comparison draft was already removed.".to_owned())?;
            if !is_unsent_comparison_draft(t) {
                return Err(
                    "This comparison chat already has messages or files and cannot be cancelled as an empty draft."
                        .into(),
                );
            }
            (
                t.answer_comparison
                    .as_ref()
                    .map(|l| l.source_thread_id.clone()),
                t.saved,
            )
        };
        if was_saved {
            g = self.apply_thread_saved(g, thread_id, false);
            if g.meta.locked {
                return Err("Unlock Cloak first.".into());
            }
            let still_ok = g.workspace_agent.thread_by_id(thread_id).is_some_and(|t| {
                is_unsent_comparison_draft(t) && !t.saved && t.persistence_error.is_none()
            });
            if !still_ok {
                return Err(
                    "Couldn’t remove the saved draft. Retry or delete it from the sidebar.".into(),
                );
            }
        }
        crate::domains::preferences::clear_chat_notes_for_thread(&mut g, thread_id);
        let wa = &mut g.workspace_agent;
        wa.before_paranoid.remove(thread_id);
        wa.threads.retain(|t| t.id != thread_id);
        if wa.previous_active_thread_id.as_deref() == Some(thread_id) {
            wa.previous_active_thread_id = None;
        }
        let next_id = if let Some(src_id) = source_id
            .as_deref()
            .filter(|sid| wa.threads.iter().any(|t| t.id == *sid))
        {
            src_id.to_owned()
        } else if let Some(first) = wa.threads.first() {
            first.id.clone()
        } else {
            let saved = wa.default_saved();
            let choice = wa.resolve_default_local_model_choice();
            let fresh = new_empty_thread("New conversation", ChatMode::Ask, saved, None, choice);
            wa.insert_and_activate_thread(fresh, 0)
        };
        wa.active_thread_id = next_id.clone();
        wa.bump_search_revision();
        wa.sync_worker_contract_for_active();
        let snap = finish_ws_update(&mut g, Some(next_id.clone()));
        Ok((next_id, snap))
    }

    /// Lists cloud comparison threads linked from a local conversation that already have
    /// a completed cloud reply (excluding unsent drafts so the local chat never shows a
    /// false "Compare" action).
    pub fn workspace_comparison_peers(
        &self,
        source_thread_id: &str,
    ) -> Vec<(String, String, Option<u64>)> {
        let g = self.lock_inner();
        if g.meta.locked {
            return Vec::new();
        }
        let mut answered = Vec::new();
        for t in &g.workspace_agent.threads {
            let Some(link) = t.answer_comparison.as_ref() else {
                continue;
            };
            if link.source_thread_id != source_thread_id {
                continue;
            }
            let has_reply = t
                .messages
                .iter()
                .any(|m| m.role == "assistant" && !m.streaming && !m.content.trim().is_empty());
            if !has_reply {
                continue;
            }
            let model = t.effective_model_name();
            let label = if model.is_empty() {
                t.title.clone()
            } else {
                model.to_owned()
            };
            answered.push((t.id.clone(), label, link.source_message_id));
        }
        answered
    }

    /// Promotes an unsaved Ask Stronger comparison thread to encrypted disk persistence only after
    /// its first cloud turn has actually been sent/committed (never before network dispatch).
    pub(super) fn promote_comparison_thread_saved(&self, thread_id: &str, run_gen: u64) {
        let mut g = self.lock_chat_writer(thread_id);
        if g.meta.locked
            || g.workspace_agent.paranoid_mode
            || g.door_gateway.is_paranoid_enabled()
            || !g.workspace_agent.default_saved()
            || g.workspace_agent.gate_store.is_tombstoned(thread_id)
        {
            return;
        }
        let eligible = g.workspace_agent.thread_by_id(thread_id).is_some_and(|t| {
            !t.saved
                && !t.messages.is_empty()
                && t.save.pending_retention.is_none()
                && t.answer_comparison.as_ref().is_some_and(|link| {
                    g.workspace_agent
                        .thread_by_id(&link.source_thread_id)
                        .is_some_and(|src| src.saved)
                })
        });
        if !eligible {
            return;
        }
        g = self.apply_thread_saved(g, thread_id, true);
        let clear_partial = !g.meta.locked
            && g.workspace_agent.thread_by_id(thread_id).is_some_and(|t| {
                t.saved
                    && t.persistence_error.is_none()
                    && t.save
                        .partial_turn
                        .as_ref()
                        .is_some_and(|p| p.run_gen == run_gen && p.completed)
            });
        if clear_partial {
            if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id) {
                t.save.partial_turn = None;
                t.save.content_changed();
            }
            g = self.save_chat(g, thread_id, |g| {
                saved_chat::request_sidecar(g, thread_id);
            });
        }
        broadcast_workspace_update(&mut g, Some(thread_id.to_owned()));
    }
}
