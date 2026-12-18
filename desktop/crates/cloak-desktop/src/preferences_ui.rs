//! GPUI Kit 1.0 surfaces for AI Profile (`Local -> AI Profile -> How I work`, Onefold v0.2.3),
//! Chat/Agent preference disclosure & Juniper Pottery two-tool check, and
//! Connected Apps optional Onefold sharing (`Save a copy in this app`).

use crate::spheres::local::{
    WORST_LONG_NAME, adaptive_row, ensure_local_inputs, local_ui_entity, render_virtual_rows,
};
use crate::state::PreferencesStore;
use crate::workspace::WorkspaceWindow;
use cloak_core::ai_profile::AiProfileCategory;
use cloak_desktop_service::domains::preferences::{
    LosslessSaveOutcome, MAX_RUST_PROFILE_ENTRY_CHARS, OnefoldAcceptOutcome,
    OnefoldImportPreviewWithConflicts, PreferenceProvenanceReport, ProvenanceRow,
};
use cloak_desktop_service::{DesktopService, ServiceError};
use cloak_preferences::model::MAX_SHORT_PREFERENCE_CHARS;
use cloak_preferences::{
    GuideSource, OnefoldImportPreview, PreferenceGuide, PreferenceItem, PreferenceScope,
    PreferenceStatus, ResolveRequest, ShareTargetApp, onefold_adapter::SHARE_DISCLOSURE_NOTE,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, PrivacyBadgeTone, act_btn, banner, btn, btn_pair, card_box,
    end_truncate, human_plural, input_bar, labeled_checkbox, middle_truncate, muted_card_box,
    page_header, pick, privacy_pill, quiet_value, row_divider, row_wrap, section_card,
    section_heading_sm, section_heading_xs, settings_group, sub_surface, v_choice, v_ghost,
    v_primary, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::Button,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;

fn toggle_set<T: Ord>(set: &mut BTreeSet<T>, val: T, on: bool) {
    if on {
        set.insert(val);
    } else {
        set.remove(&val);
    }
}

fn apply_onefold_preview_selection(
    s: &mut crate::spheres::local::LocalUiState,
    preview: OnefoldImportPreviewWithConflicts,
) {
    let entries = &preview.preview;
    s.onefold_selected_core = entries.core_fragments.iter().map(|f| f.index).collect();
    s.onefold_selected_guides = entries
        .guide_candidates
        .iter()
        .filter(|g| g.restricted_runtimes.is_empty())
        .map(|g| g.id.clone())
        .collect();
    s.onefold_preview = Some(preview);
    s.onefold_accept_busy = false;
    s.onefold_import_error = None;
}

const CHAT_ONLY_NOTICE: &str =
    "Added a temporary note to this chat. The original proposal stays on this device.";
const GUIDE_SAVED_NOTICE: &str = "Saved the full guide on this device and selected it for Agent.";

#[derive(Clone, Copy)]
enum ProposalAction {
    Save,
    ChatOnly,
    Dismiss,
}

struct ProposalCardSpec {
    prefix: &'static str,
    title: SharedString,
    tier_note: String,
    input: Option<Entity<InputState>>,
}

pub(crate) struct PreferenceEdit {
    original: PreferenceItem,
    category: AiProfileCategory,
    input: Entity<TextareaState>,
    error: Option<String>,
}

fn profile_card(
    id: &'static str,
    title: impl Into<SharedString>,
    description: &'static str,
    cx: &App,
) -> Stateful<Div> {
    section_card(id, title, Some(description.into()), cx)
}

impl PreferencesStore {
    fn pending_proposals(&self) -> (Option<&PreferenceItem>, Option<&PreferenceGuide>) {
        let doc = &self.doc;
        let pending = PreferenceStatus::Pending;
        let item = doc.items.iter().find(|i| i.status == pending);
        let guide = doc.guides.iter().find(|g| g.status == pending);
        (item, guide)
    }
}

impl WorkspaceWindow {
    fn proposal_blocked(&self, cx: &App) -> bool {
        self.is_any_break_ui_active(cx) || self.session.read(cx).locked
    }

    fn agent_provenance(&self, store: &PreferencesStore) -> Option<PreferenceProvenanceReport> {
        let request = ResolveRequest::for_local_agent(store.doc.active_agent_guide_id.clone());
        self.service.provenance_breakdown(&request).ok()
    }

    // Each toggle commits just its own field, then refreshes from the service.
    fn pref_checkbox(
        id: impl Into<ElementId>,
        label: &'static str,
        checked: bool,
        change: impl Fn(&DesktopService, bool) -> Result<(), ServiceError> + 'static,
        cx: &Context<Self>,
    ) -> Checkbox {
        labeled_checkbox(
            id,
            label,
            checked,
            false,
            cx.listener(move |this, on, _, cx| {
                let result = change(&this.service, *on);
                this.apply_pref_result(result, cx);
            }),
        )
    }

    fn pref_action(
        id: impl Into<ElementId>,
        label: &'static str,
        disabled: bool,
        change: impl Fn(&DesktopService) -> Result<(), ServiceError> + 'static,
        cx: &Context<Self>,
    ) -> Button {
        btn(
            id,
            label,
            Btn::Ghost,
            disabled,
            cx.listener(move |this, _, _, cx| {
                this.apply_pref_result(change(&this.service), cx);
            }),
        )
    }

    fn update_prefs(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut PreferencesStore)) {
        self.prefs.update(cx, |p, cx| {
            f(p);
            cx.notify();
        });
        cx.notify();
    }

    fn set_pref_notice(&self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.update_prefs(cx, |p| p.status_notice = Some(msg));
    }

    fn apply_pref_result(
        &mut self,
        res: Result<(), impl std::fmt::Display>,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = res {
            self.set_pref_notice(err.to_string(), cx);
        }
        self.refresh_preferences_store(cx);
    }

    fn finish_proposal_save(
        &mut self,
        res: Result<impl Into<String>, ServiceError>,
        clear_capture: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(msg) => {
                self.set_pref_notice(msg, cx);
                if clear_capture {
                    self.update_local_ui(cx, |s| {
                        s.deliberate_capture_warning = None;
                        s.deliberate_capture_tier = None;
                    });
                }
                self.refresh_preferences_store(cx);
                self.sync_candidate_input(window, cx);
            }
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
        cx.notify();
    }

    pub(crate) fn refresh_preferences_store(&mut self, cx: &mut Context<Self>) {
        let doc = self.service.preferences_snapshot();
        let req = ResolveRequest::for_local_agent(doc.active_agent_guide_id.clone());
        let agent_preview = self.service.preview_preferences_for(&req).ok();
        let last_run = self.service.last_juniper_run();
        self.update_prefs(cx, |store| {
            store.doc = doc;
            store.agent_preview = agent_preview;
            store.last_juniper_run = last_run;
        });
    }

    pub fn preferences_state(&self, cx: &App) -> PreferencesStore {
        self.prefs.read(cx).clone()
    }

    pub fn candidate_input_value(&self, cx: &App) -> String {
        self.candidate_input.read(cx).value().to_string()
    }

    pub fn candidate_input_entity(&self) -> Entity<InputState> {
        self.candidate_input.clone()
    }

    /// Synchronizes `candidate_input` ONLY when the active pending candidate ID changes,
    /// and `pending_guide_edit_input` ONLY when the active pending guide ID changes,
    /// preserving in-progress edits across unrelated store refreshes.
    pub(crate) fn sync_candidate_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ensure_local_inputs(&self.window_id, window, cx);
        let (candidate, guide) = self.prefs.read(cx).pending_proposals();
        let next_id = candidate.map(|item| item.id);
        let next_gid = guide.map(|g| g.id.clone());
        let body = guide.map(|g| g.body.clone()).unwrap_or_default();
        if next_id != self.active_candidate_id {
            self.active_candidate_id = next_id;
            let text = candidate.map(|item| item.text.clone()).unwrap_or_default();
            self.candidate_input
                .update(cx, |inp, cx| inp.set_value(text, window, cx));
        }
        let guide_inp = local_ui_entity(&self.window_id, cx).update(cx, |st, _| {
            if st.active_pending_guide_id != next_gid {
                st.active_pending_guide_id = next_gid;
                st.pending_guide_edit_input.clone()
            } else {
                None
            }
        });
        if let Some(inp) = guide_inp {
            inp.update(cx, |s, cx| s.set_value(body, window, cx));
        }
    }

    pub fn save_pending_candidate(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.proposal_blocked(cx) {
            return;
        }
        let edited = self.candidate_input_value(cx);
        let res = self
            .service
            .save_pending_candidate_for_agent(id, &edited)
            .map(|outcome| match outcome {
                LosslessSaveOutcome::LongGuide(_) => GUIDE_SAVED_NOTICE,
                LosslessSaveOutcome::ShortItem(_) => {
                    "Saved on this device for Cloak Agent. No external app files were written."
                }
            });
        self.finish_proposal_save(res, true, window, cx);
    }

    pub fn save_candidate_just_this_chat(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.proposal_blocked(cx) {
            return;
        }
        let edited = self.candidate_input_value(cx);
        let res = self
            .service
            .save_just_this_chat_preference(&edited, Some(id))
            .map(|_| CHAT_ONLY_NOTICE);
        self.finish_proposal_save(res, true, window, cx);
    }

    pub fn dismiss_pending_candidate(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.proposal_blocked(cx) {
            return;
        }
        let res = self
            .service
            .dismiss_candidate_preference(id)
            .map(|()| "Candidate dismissed.");
        self.finish_proposal_save(res, false, window, cx);
    }

    pub fn run_juniper_check_action(&mut self, cx: &mut Context<Self>) {
        let active_tid = self.service.workspace_agent_snapshot().active_thread_id;
        match self.service.run_juniper_pottery_check(None) {
            Ok(run) => {
                self.update_prefs(cx, |p| {
                    p.last_juniper_run = Some(run);
                    p.juniper_run_thread_id = (!active_tid.is_empty()).then_some(active_tid);
                });
                self.refresh_preferences_store(cx);
            }
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
    }

    pub fn apply_juniper_patch_action(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.prefs.read(cx).last_juniper_run.clone() else {
            return;
        };
        match self
            .service
            .apply_juniper_patch(&run.run_id, &run.pinned_revision)
        {
            Ok(updated) => self.update_prefs(cx, |p| p.last_juniper_run = Some(updated)),
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
    }

    pub fn revoke_juniper_preferences_action(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.prefs.read(cx).last_juniper_run.clone() else {
            return;
        };
        match self.service.revoke_active_agent_preferences(&run.run_id) {
            Ok(_) => {
                self.update_prefs(cx, |p| p.status_notice = None);
                self.refresh_preferences_store(cx);
            }
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
    }

    /// Surface 1: `Local -> AI Profile -> How I work` (Onefold v0.2.3).
    pub(crate) fn render_local_ai_profile_sphere(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let store = self.preferences_state(cx);
        let break_mode = self.break_ui_mode(cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let prefs_scroll = ui.prefs_scroll.clone();
        let capture_input = ui.capture_input.clone();
        let edit_inp = ui.pending_guide_edit_input.clone();
        let capture_warning = ui.deliberate_capture_warning.clone();
        let capture_tier = ui.deliberate_capture_tier.clone();
        let doc = &store.doc;
        let (pending_candidate, pending_guide) = store.pending_proposals();
        let visible_guides = doc
            .guides
            .iter()
            .filter(|g| g.status != PreferenceStatus::Dismissed)
            .collect();
        let limit = match break_mode {
            BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            _ => usize::MAX,
        };
        let approved_items = doc
            .items
            .iter()
            .filter(|i| i.status == PreferenceStatus::Approved)
            .take(limit)
            .collect();
        let ephemeral_notes = self.service.ephemeral_chat_preferences();
        let candidate_chars = self.candidate_input.read(cx).value().chars().count();
        let provenance = self.agent_provenance(&store);

        let column = |id: &'static str| {
            v_flex()
                .id(id)
                .when(narrow_320, |col| col.w_full().min_w_0())
                .when(!narrow_320, |col| {
                    col.min_w(px(280.)).h_full().overflow_y_scroll()
                })
                .gap_3()
        };
        let left_col = column("ai-profile-how-i-work-col")
            .when(!narrow_320, |col| col.flex_1())
            .child(page_header(
                "AI Profile · How I work",
                Some(
                    concat!(
                        "Short preferences stay on this device by default. ",
                        "Project facts like workshop times stay in your project. ",
                        "Powered locally by Onefold v0.2.3."
                    )
                    .into(),
                ),
                Some(
                    act_btn(
                        "ai-profile-revoke-all-btn",
                        "Revoke Active",
                        Btn::Danger,
                        cx.listener(|this, _, _, cx| this.revoke_all_active_prefs_action(cx)),
                    )
                    .into_any_element(),
                ),
                cx,
            ))
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(div().id("ai-profile-status-notice").child(banner(
                    NoticeTone::Neutral,
                    "Preference Update",
                    msg,
                    cx,
                )))
            })
            .child(self.render_deliberate_capture_card(capture_input, capture_warning, cx))
            .when_some(pending_candidate, |el, cand| {
                let cid = cand.id;
                let tier_note = capture_tier.unwrap_or_else(|| {
                    let (limit, tier) = if candidate_chars <= MAX_SHORT_PREFERENCE_CHARS {
                        (MAX_SHORT_PREFERENCE_CHARS, "Short preference")
                    } else {
                        (
                            MAX_RUST_PROFILE_ENTRY_CHARS,
                            "Saved whole without truncation",
                        )
                    };
                    format!("{candidate_chars}/{limit} chars · {tier}")
                });
                el.child(self.render_proposal_review_card(
                    ProposalCardSpec {
                        prefix: "pref-candidate",
                        title: "Save this preference?".into(),
                        tier_note,
                        input: Some(self.candidate_input.clone()),
                    },
                    move |this, action, w, cx| match action {
                        ProposalAction::Save => this.save_pending_candidate(cid, w, cx),
                        ProposalAction::ChatOnly => this.save_candidate_just_this_chat(cid, w, cx),
                        ProposalAction::Dismiss => this.dismiss_pending_candidate(cid, w, cx),
                    },
                    cx,
                ))
            })
            .when_some(pending_guide, |el, pg| {
                let chars = edit_inp
                    .as_ref()
                    .map(|i| i.read(cx).value().chars().count())
                    .unwrap_or_else(|| pg.body.chars().count());
                let tier_note = if chars <= MAX_RUST_PROFILE_ENTRY_CHARS {
                    format!("{chars}/{MAX_RUST_PROFILE_ENTRY_CHARS} chars · Lossless full entry")
                } else {
                    format!("{chars} chars · Separate protected guide (zero truncation)")
                };
                let id = pg.id.clone();
                let body = pg.body.clone();
                el.child(self.render_proposal_review_card(
                    ProposalCardSpec {
                        prefix: "pref-pending-guide",
                        title: format!("Review full-length proposal · {}", pg.title).into(),
                        tier_note,
                        input: edit_inp.clone(),
                    },
                    move |this, action, w, cx| {
                        if this.proposal_blocked(cx) {
                            return;
                        }
                        let edited = || edit_inp.as_ref().map(|i| i.read(cx).value().to_string());
                        let res = match action {
                            ProposalAction::Save => this
                                .service
                                .approve_pending_guide_for_agent(&id, edited().as_deref())
                                .map(|_| GUIDE_SAVED_NOTICE),
                            ProposalAction::ChatOnly => this
                                .service
                                .save_just_this_chat_from_guide(
                                    &id,
                                    edited().as_deref().unwrap_or(&body),
                                )
                                .map(|_| CHAT_ONLY_NOTICE),
                            ProposalAction::Dismiss => this
                                .service
                                .dismiss_guide(&id)
                                .map(|()| "Full-length proposal dismissed."),
                        };
                        this.finish_proposal_save(
                            res,
                            !matches!(action, ProposalAction::Dismiss),
                            w,
                            cx,
                        );
                    },
                    cx,
                ))
            })
            .when(!ephemeral_notes.is_empty(), |el| {
                let card = profile_card(
                    "pref-just-this-chat-card",
                    format!("Just This Chat ({})", ephemeral_notes.len()),
                    "Local Ask can use these notes when Chat personalization is on. \
                     Removing a note keeps the original proposal on this device.",
                    cx,
                )
                .children(ephemeral_notes.into_iter().map(|note| {
                    let nid = note.id;
                    adaptive_row(
                        note.text,
                        Some(
                            format!("Added at {} · Cleared on exit or Revoke", note.created_at)
                                .into(),
                        ),
                        btn(
                            format!("pref-ephemeral-rm-{nid}"),
                            "Remove",
                            Btn::Ghost,
                            self.proposal_blocked(cx),
                            cx.listener(move |this, _, _, cx| {
                                if this.proposal_blocked(cx) {
                                    return;
                                }
                                this.service.remove_ephemeral_chat_preference(nid);
                                cx.notify();
                            }),
                        ),
                        cx,
                    )
                }));
                el.child(card)
            })
            .child(self.render_categories_card(&store, cx))
            .child(self.render_approved_prefs_card(
                approved_items,
                break_mode,
                narrow_320,
                &prefs_scroll,
                cx,
            ))
            .child(self.render_guides_card(
                visible_guides,
                store.doc.active_agent_guide_id.as_deref(),
                cx,
            ));

        let right_col = column("ai-profile-preview-col")
            .when(!narrow_320, |col| col.w(px(320.)))
            .child(
                profile_card(
                    "ai-profile-provenance-card",
                    "Local Agent preview",
                    "See which preferences are eligible and why.",
                    cx,
                )
                .when_some(provenance, |card, rep| {
                    card.child(quiet_value(
                        format!(
                            "{} eligible · {} available · {} excluded · {} / {} B (~{} tok)",
                            rep.included.len(),
                            rep.available.len(),
                            rep.excluded.len(),
                            rep.estimated_bytes,
                            rep.budget_bytes,
                            rep.estimated_tokens
                        ),
                        cx,
                    ))
                    .children(provenance_buckets(&rep, cx))
                }),
            )
            .child(self.render_advanced_onefold_card(&store, cx));

        div()
            .id("local-ai-profile-surface")
            .flex()
            .size_full()
            .min_w_0()
            .gap_3()
            .when(narrow_320, |el| el.flex_col().p_3().overflow_y_scroll())
            .when(!narrow_320, |el| el.flex_row().p_4())
            .child(left_col)
            .child(right_col)
            .into_any_element()
    }

    fn revoke_all_active_prefs_action(&mut self, cx: &mut Context<Self>) {
        // Invalidate any in-flight Onefold folder inspection generation too.
        self.update_local_ui(cx, |s| {
            s.import_gen = s.import_gen.saturating_add(1);
            s.onefold_preview = None;
            s.onefold_import_error = None;
        });
        match self
            .service
            .revoke_all_active_preferences("Owner revoked active preferences.")
        {
            Ok(rep) => {
                self.update_prefs(cx, |p| {
                    p.status_notice = Some(rep.notice);
                    p.pending_share_preview = None;
                });
                self.refresh_preferences_store(cx);
            }
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
    }

    fn render_deliberate_capture_card(
        &self,
        capture_input: Option<Entity<InputState>>,
        capture_warning: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let capture_for_click = capture_input.clone();
        profile_card(
            "pref-deliberate-capture-card",
            "Deliberate Capture",
            "Propose saves your text on this device for review. Agent only uses approved preferences.",
            cx,
        )
        .child(input_bar(
            "pref-deliberate-capture-input",
            capture_input.as_ref(),
            act_btn(
                "pref-deliberate-capture-btn",
                "Propose",
                Btn::Primary,
                cx.listener(move |this, _, window, cx| {
                    let raw = capture_for_click
                        .as_ref()
                        .map(|i| i.read(cx).value().to_string())
                        .unwrap_or_default();
                    match this
                        .service
                        .propose_preference_from_utterance(&raw, "How I work")
                    {
                        Ok(prop) => {
                            if let Some(inp) = &capture_for_click {
                                inp.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                            }
                            this.update_local_ui(cx, |s| {
                                s.deliberate_capture_warning = prop.project_fact_warning;
                                s.deliberate_capture_tier = Some(prop.storage_tier.to_owned());
                            });
                            let msg = format!(
                                "Proposed {} ({} chars). Review below before approving.",
                                prop.storage_tier, prop.char_count
                            );
                            this.finish_proposal_save(Ok(msg), false, window, cx);
                        }
                        Err(err) => this.set_pref_notice(err.to_string(), cx),
                    }
                }),
            ),
        ))
        .when_some(capture_warning, |el, warn| {
            el.child(banner(
                NoticeTone::SecurityOrange,
                "Possible Project Detail or One-Off Fact",
                warn,
                cx,
            ))
        })
    }

    fn render_proposal_review_card(
        &self,
        spec: ProposalCardSpec,
        on_action: impl Fn(&mut Self, ProposalAction, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let blocked = self.proposal_blocked(cx);
        let on_action = Rc::new(on_action);
        let id = |suffix: &str| format!("{}-{suffix}", spec.prefix);
        let button = |action| {
            let (suffix, label, style) = match action {
                ProposalAction::Save => ("save", "Save for Agent", Btn::Primary),
                ProposalAction::ChatOnly => ("just-this-chat", "Just this chat", Btn::Ghost),
                ProposalAction::Dismiss => ("dismiss", "Dismiss", Btn::Ghost),
            };
            let run = Rc::clone(&on_action);
            btn(
                id(suffix),
                label,
                style,
                blocked,
                cx.listener(move |this, _, w, cx| run(this, action, w, cx)),
            )
            .small()
        };
        card_box(id("card"), cx)
            .child(
                wrap_bar()
                    .justify_between()
                    .gap_1()
                    .child(section_heading_xs(spec.title))
                    .child(quiet_value(spec.tier_note, cx)),
            )
            .when_some(spec.input, |el, inp| {
                el.child(Input::new(&inp).id(id("input")).w_full())
            })
            .when(
                !self.prefs.read(cx).doc.agent_personalization_enabled,
                |el| {
                    el.child(quiet_value(
                        "Saving for Agent turns on local Agent personalization.",
                        cx,
                    ))
                },
            )
            .child(
                row_wrap()
                    .gap_2()
                    .child(button(ProposalAction::Save))
                    .child(button(ProposalAction::ChatOnly))
                    .child(button(ProposalAction::Dismiss)),
            )
    }

    fn render_categories_card(
        &self,
        store: &PreferencesStore,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        profile_card(
            "pref-categories-card",
            "Enabled Categories",
            "Agent uses preferences from How I Work and My Instructions. \
             Local Chat can use any enabled category.",
            cx,
        )
        .child(
            wrap_bar().children(AiProfileCategory::ALL.into_iter().map(|cat| {
                Self::pref_checkbox(
                    format!("pref-cat-{}", cat.as_str()),
                    cat.title(),
                    store.doc.enabled_categories.contains(&cat),
                    move |service, on| service.set_preference_category_enabled(cat, on),
                    cx,
                )
            })),
        )
    }

    fn edit_preference(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let items = &self.prefs.read(cx).doc.items;
        let Some(original) = items.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .soft_wrap(true)
                .rows(4)
                .default_value(original.text.clone())
        });
        window.focus(&input.focus_handle(cx), cx);
        self.preference_edit = Some(PreferenceEdit {
            category: original.category,
            original,
            input,
            error: None,
        });
        cx.notify();
    }

    fn save_preference_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = &mut self.preference_edit else {
            return;
        };
        match self.service.edit_approved_preference(
            &edit.original,
            &edit.input.read(cx).value(),
            edit.category,
        ) {
            Ok(()) => self.preference_edit = None,
            Err(err) => edit.error = Some(err.to_string()),
        }
        self.refresh_preferences_store(cx);
    }

    fn render_preference_edit(
        &self,
        edit: &PreferenceEdit,
        current: Option<&PreferenceItem>,
        cx: &mut Context<Self>,
    ) -> Div {
        let original = &edit.original;
        let stale = match current {
            None => Some("This preference was removed. Copy your draft before you cancel."),
            Some(item) if item.text != original.text || item.category != original.category => {
                Some("This preference changed. Copy your draft, then cancel and reopen it.")
            }
            _ => None,
        };
        let disabled = stale.is_some() || self.proposal_blocked(cx);
        let cancel = |this: &mut Self, cx: &mut Context<Self>| {
            this.preference_edit = None;
            cx.notify();
        };
        v_flex()
            .gap_2()
            .child(section_heading_xs(format!(
                "Edit preference · Up to {MAX_SHORT_PREFERENCE_CHARS} characters"
            )))
            .child(
                Textarea::new(&edit.input)
                    .accessibility_id("pref-edit-input")
                    .aria_label("Edit saved preference")
                    .w_full(),
            )
            .child(
                row_wrap().children(AiProfileCategory::ALL.into_iter().map(|cat| {
                    v_choice(
                        format!("pref-edit-cat-{}", cat.as_str()),
                        cat.title(),
                        edit.category == cat,
                        move |this: &mut Self, cx| {
                            if let Some(edit) = &mut this.preference_edit {
                                edit.category = cat;
                                cx.notify();
                            }
                        },
                        cx,
                    )
                })),
            )
            .when_some(stale.or(edit.error.as_deref()), |el, message| {
                el.child(quiet_value(message.to_owned(), cx).text_color(cx.theme().danger))
            })
            .child(btn_pair(
                v_primary(
                    "pref-edit-save",
                    "Save",
                    disabled,
                    Self::save_preference_edit,
                    cx,
                ),
                v_ghost("pref-edit-cancel", "Cancel", cancel, cx),
            ))
    }

    fn render_approved_prefs_card(
        &self,
        approved_items: Vec<&PreferenceItem>,
        break_mode: BreakUiMode,
        narrow_320: bool,
        prefs_scroll: &gpui_kit::component::VirtualListScrollHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let preview_count = match break_mode {
            BreakUiMode::WorstCase => Some(1),
            BreakUiMode::Huge => Some(1_024),
            _ => None,
        };
        let count = preview_count.unwrap_or(approved_items.len());
        let card =
            muted_card_box("pref-approved-list-card", cx).child(section_heading_xs(format!(
                "Saved preferences ({})",
                human_plural(count, "item", "items")
            )));
        if let Some(n) = preview_count {
            let row_h = if narrow_320 { 112.0 } else { 78.0 };
            let list_h = if n > 1 { 260.0 } else { row_h + 12.0 };
            return card.child(render_virtual_rows(
                "pref-break-virtual",
                n,
                row_h,
                list_h,
                prefs_scroll,
                cx,
                move |_, ix, _, cx| {
                    let (text, meta) = if break_mode == BreakUiMode::WorstCase {
                        (
                            format!(
                                "Always lead with exact unified diffs and never truncate {WORST_LONG_NAME} — verify \
                                 https://docs.regents.sh/onefold/v0.2.3/provenance#strict-no-auto-write before summarizing."
                            ),
                            "Manual · How I Work · 500/500 chars · WorstCase stress entry".into(),
                        )
                    } else {
                        let row = ix + 1;
                        (
                            format!(
                                "Preference #{row:04}: Lead with concrete code changes, \
                                 keep summaries concise, and cite local file paths."
                            ),
                            format!("Onefold v0.2.3 · How I Work · 108 chars · row #{row:04}"),
                        )
                    };
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .gap_1()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .font_medium()
                                .child(end_truncate(&text, if narrow_320 { 68 } else { 160 })),
                        )
                        .child(quiet_value(meta, cx))
                },
            ));
        }
        let blocked = self.proposal_blocked(cx);
        let editing = self.preference_edit.as_ref().filter(|_| !blocked);
        if approved_items.is_empty() && editing.is_none() {
            return card.child(quiet_value(
                "No saved preferences yet. Propose one above or review a candidate.",
                cx,
            ));
        }
        let card = card.child(quiet_value(
            "With Chat personalization and the category on, your selected local server \
             can receive enabled preferences marked “Use in Local Chat”.",
            cx,
        ));
        let removed = editing.filter(|edit| {
            !approved_items
                .iter()
                .any(|item| item.id == edit.original.id)
        });
        let card = card.when_some(removed, |card, edit| {
            card.child(self.render_preference_edit(edit, None, cx))
        });
        card.children(approved_items.into_iter().enumerate().map(|(idx, item)| {
            let item_id = item.id;
            let target = ShareTargetApp::ClaudeCode;
            let shared = item.approved_share_targets.contains(&target);
            sub_surface(cx)
                .child(div().text_xs().font_medium().child(item.text.clone()))
                .child(quiet_value(
                    format!(
                        "{} · {} · {} chars",
                        item.source.display_label(),
                        item.category.title(),
                        item.text.chars().count()
                    ),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .items_center()
                        .child(Self::pref_checkbox(
                            format!("pref-enable-{idx}"),
                            "Enabled",
                            item.enabled,
                            move |service, on| service.set_preference_enabled(item_id, on),
                            cx,
                        ))
                        .child(
                            Self::pref_checkbox(
                                format!("pref-local-chat-{idx}"),
                                "Use in Local Chat",
                                item.scopes.contains(&PreferenceScope::LocalChat),
                                move |service, on| service.set_preference_local_chat(item_id, on),
                                cx,
                            )
                            .disabled(blocked),
                        )
                        .child(Self::pref_checkbox(
                            format!("pref-share-claude-{idx}"),
                            "Allow copy to Claude Code",
                            shared,
                            move |service, on| {
                                service.set_preference_share_target(item_id, target, on)
                            },
                            cx,
                        ))
                        .child(btn(
                            format!("pref-edit-{idx}"),
                            "Edit",
                            Btn::Ghost,
                            editing.is_some() || blocked,
                            cx.listener(move |this, _, w, cx| this.edit_preference(item_id, w, cx)),
                        ))
                        .child(Self::pref_action(
                            format!("pref-delete-{idx}"),
                            "Delete",
                            false,
                            move |service| service.delete_preference_item(item_id),
                            cx,
                        )),
                )
                .when_some(editing.filter(|e| e.original.id == item_id), |row, edit| {
                    row.child(self.render_preference_edit(edit, Some(item), cx))
                })
        }))
    }

    fn render_guides_card(
        &self,
        visible_guides: Vec<&PreferenceGuide>,
        active_guide_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        muted_card_box("pref-optional-guides-card", cx)
            .child(section_heading_xs(format!(
                "Optional Guides & Long Entries ({})",
                visible_guides.len()
            )))
            .when(visible_guides.is_empty(), |el| {
                el.child(quiet_value(
                    "No active optional guides. Add a long entry above or import a Onefold folder.",
                    cx,
                ))
            })
            .children(visible_guides.into_iter().map(|guide| {
                let is_selected = active_guide_id == Some(guide.id.as_str());
                let is_pending = guide.status == PreferenceStatus::Pending;
                let is_manual = matches!(guide.source, GuideSource::LocalManual);
                let button_id = |name: &str| format!("pref-guide-{name}-{}", guide.id);
                let actions = row_wrap().flex_shrink_0();
                let actions = if is_pending {
                    let review = |approve: bool| {
                        let id = guide.id.clone();
                        let (name, label, style) = if approve {
                            ("approve", "Approve", Btn::Primary)
                        } else {
                            ("dismiss", "Dismiss", Btn::Ghost)
                        };
                        act_btn(
                            button_id(name),
                            label,
                            style,
                            cx.listener(move |this, _, w, cx| {
                                let res = if approve {
                                    this.service.approve_guide(&id).map(|()| "Guide approved.")
                                } else {
                                    this.service.dismiss_guide(&id).map(|()| "Guide dismissed.")
                                };
                                this.finish_proposal_save(res, false, w, cx);
                            }),
                        )
                    };
                    actions.child(review(true)).child(review(false))
                } else {
                    let (enable_id, select_id) = (guide.id.clone(), guide.id.clone());
                    actions
                        .child(Self::pref_checkbox(
                            button_id("enabled"),
                            "Enabled",
                            guide.enabled,
                            move |service, on| service.set_guide_enabled(&enable_id, on),
                            cx,
                        ))
                        .child(Self::pref_action(
                            button_id("toggle"),
                            pick(is_selected, "Selected for Agent", "Select for Agent"),
                            !guide.enabled,
                            move |service| {
                                service.set_active_agent_guide(
                                    (!is_selected).then(|| select_id.clone()),
                                )
                            },
                            cx,
                        ))
                        .when(is_manual && guide.id != "writing", |el| {
                            let id = guide.id.clone();
                            el.child(Self::pref_action(
                                button_id("delete"),
                                "Delete",
                                false,
                                move |service| service.delete_guide(&id),
                                cx,
                            ))
                        })
                };

                sub_surface(cx)
                    .child(
                        wrap_bar()
                            .justify_between()
                            .child(
                                section_heading_xs(format!(
                                    "{} ({} chars)",
                                    guide.title,
                                    guide.body.chars().count()
                                ))
                                .flex_1()
                                .min_w(px(160.)),
                            )
                            .child(actions),
                    )
                    .child(quiet_value(format!("When: {}", guide.when), cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(end_truncate(guide.body.trim(), 220)),
                    )
                    .when_some(guide.inline_hint.as_ref(), |el, hint| {
                        el.child(quiet_value(format!("Inline index hint: {hint}"), cx))
                    })
            }))
    }

    fn render_advanced_onefold_card(
        &self,
        store: &PreferencesStore,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let path_inp = ui.onefold_path_input.clone();
        let accept_busy = ui.onefold_accept_busy;
        let locked_now = self.session.read(cx).locked;
        muted_card_box("pref-advanced-onefold-card", cx)
            .child(act_btn(
                "pref-toggle-advanced-onefold",
                pick(
                    store.show_advanced_onefold,
                    "Hide Advanced · Onefold v0.2.3 Import",
                    "Advanced · Onefold v0.2.3 Import",
                ),
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.update_prefs(cx, |p| p.show_advanced_onefold = !p.show_advanced_onefold);
                }),
            ))
            .when(store.show_advanced_onefold, |el| {
                el.child(quiet_value(
                    concat!(
                        "Connect an existing Onefold folder strictly read-only. ",
                        "Cloak never writes external instruction files, ",
                        "runs T3 discovery, or installs the Onefold CLI."
                    ),
                    cx,
                ))
                .when_some(path_inp.clone(), |el, inp| {
                    el.child(Input::new(&inp).id("onefold-folder-path-input").w_full())
                })
                .child(act_btn(
                    "onefold-inspect-readonly-btn",
                    "Inspect Folder (Read-Only)",
                    Btn::Primary,
                    cx.listener(move |this, _, _, cx| {
                        let path_str = path_inp
                            .as_ref()
                            .map(|i| i.read(cx).value().trim().to_owned())
                            .unwrap_or_default();
                        this.inspect_onefold_folder_action(&path_str, cx);
                    }),
                ))
                .when_some(ui.onefold_import_error.clone(), |el, err| {
                    el.child(banner(
                        NoticeTone::ErrorRed,
                        "Read-Only Inspection Error",
                        err,
                        cx,
                    ))
                })
                .when_some(ui.onefold_preview.as_ref(), |el, prev| {
                    let conflict_total = prev.conflicts.len();
                    let preview = &prev.preview;
                    let cores = preview.core_fragments.len();
                    let guides = preview.guide_candidates.len();
                    let nothing_selected = ui.onefold_selected_core.is_empty()
                        && ui.onefold_selected_guides.is_empty();
                    let preview_accept = preview.clone();
                    el.child(banner(
                        NoticeTone::InfoBlue,
                        "Read-Only Onefold Preview",
                        format!(
                            "Layers: {} · {} · {} · {}. {}",
                            preview.layer_labels.join(" -> "),
                            human_plural(cores, "core fragment", "core fragments"),
                            human_plural(guides, "guide", "guides"),
                            human_plural(
                                conflict_total,
                                "conflict/boundary note",
                                "conflict/boundary notes"
                            ),
                            prev.standalone_pi_notice
                        ),
                        cx,
                    ))
                    .children(prev.conflicts.iter().take(6).map(|c| {
                        quiet_value(format!("[{}] {}: {}", c.kind, c.target, c.detail), cx)
                    }))
                    .when(conflict_total > 6, |el| {
                        let extra = human_plural(conflict_total - 6, "note", "notes");
                        el.child(quiet_value(format!("+{extra} more in preview"), cx))
                    })
                    .children(preview.core_fragments.iter().map(|frag| {
                        let idx = frag.index;
                        let text = end_truncate(&frag.text, 44);
                        labeled_checkbox(
                            format!("onefold-core-sel-{idx}"),
                            format!("Core ({}) · {text}", frag.layer_label),
                            ui.onefold_selected_core.contains(&idx),
                            false,
                            cx.listener(move |this, on, _, cx| {
                                this.update_local_ui(cx, |s| {
                                    toggle_set(&mut s.onefold_selected_core, idx, *on);
                                });
                            }),
                        )
                    }))
                    .children(preview.guide_candidates.iter().map(|g| {
                        let gid = g.id.clone();
                        labeled_checkbox(
                            format!("onefold-guide-sel-{gid}"),
                            format!("Guide: {} ({})", g.id, g.layer_label),
                            ui.onefold_selected_guides.contains(&gid),
                            false,
                            cx.listener(move |this, on, _, cx| {
                                this.update_local_ui(cx, |s| {
                                    toggle_set(&mut s.onefold_selected_guides, gid.clone(), *on);
                                });
                            }),
                        )
                    }))
                    .child(btn(
                        "onefold-accept-pending-btn",
                        pick(accept_busy, "Importing...", "Import Selected for Review"),
                        Btn::Primary,
                        nothing_selected || accept_busy || locked_now,
                        cx.listener(move |this, _, window, cx| {
                            this.accept_onefold_selection(&preview_accept, window, cx);
                        }),
                    ))
                })
            })
    }

    fn accept_onefold_selection(
        &mut self,
        preview: &OnefoldImportPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.service.snapshot().is_ok_and(|s| s.locked) {
            return;
        }
        let captured_svc_gen = self.service.snapshot().map_or(0, |s| s.service_generation);
        let ent = local_ui_entity(&self.window_id, cx);
        let Some((cores, guides, captured_gen)) = ent.update(cx, |s, cx| {
            if s.onefold_accept_busy
                || (s.onefold_selected_core.is_empty() && s.onefold_selected_guides.is_empty())
            {
                return None;
            }
            s.onefold_accept_busy = true;
            s.import_gen = s.import_gen.saturating_add(1);
            s.onefold_import_error = None;
            cx.notify();
            Some((
                s.onefold_selected_core.clone(),
                s.onefold_selected_guides.clone(),
                s.import_gen,
            ))
        }) else {
            return;
        };
        let svc = self.service.clone();
        let prev = preview.clone();
        let weak_ent = ent.downgrade();
        let win_handle = window.window_handle();
        cx.spawn(async move |weak_self, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    svc.accept_onefold_import_if_unchanged(&prev, &cores, &guides, false)
                })
                .await;
            let is_current = weak_ent
                .update(cx, |s, cx| {
                    if s.import_gen != captured_gen {
                        return false;
                    }
                    s.onefold_accept_busy = false;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !is_current {
                return;
            }
            let _ = cx.update_window(win_handle, |_, window, cx| {
                let _ = weak_self.update(cx, |this, cx| {
                    let snap_ok = this.service.snapshot().is_ok_and(|s| {
                        !s.locked && s.service_generation == captured_svc_gen
                    });
                    if this.session.read(cx).locked || !snap_ok {
                        return;
                    }
                    match res {
                        Ok(OnefoldAcceptOutcome::Imported { items, guides }) => {
                            this.update_local_ui(cx, |s| s.onefold_preview = None);
                            let items = human_plural(items, "preference item", "preference items");
                            let guides = human_plural(guides, "guide", "guides");
                            let msg = format!(
                                "Imported {items} and {guides} as Pending review. Zero external files written."
                            );
                            this.finish_proposal_save(Ok(msg), false, window, cx);
                        }
                        Ok(OnefoldAcceptOutcome::Stale { refreshed }) => {
                            this.update_local_ui(cx, |s| {
                                apply_onefold_preview_selection(s, *refreshed);
                            });
                            this.set_pref_notice(
                                concat!(
                                    "The Onefold folder changed during review. ",
                                    "Review the updated preview before importing."
                                ),
                                cx,
                            );
                        }
                        Err(err) => this.set_pref_notice(err.to_string(), cx),
                    }
                });
            });
        })
        .detach();
    }

    fn inspect_onefold_folder_action(&mut self, raw_path: &str, cx: &mut Context<Self>) {
        if raw_path.is_empty() {
            return self.update_local_ui(cx, |s| {
                s.onefold_import_error = Some(
                    "Enter an explicit Onefold folder path (automatic $HOME discovery stays off)."
                        .into(),
                );
            });
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let captured_gen = ent.update(cx, |s, cx| {
            s.import_gen = s.import_gen.saturating_add(1);
            s.onefold_import_error = None;
            cx.notify();
            s.import_gen
        });
        let path = PathBuf::from(raw_path);
        let svc = self.service.clone();
        let weak_ent = ent.downgrade();
        cx.spawn(async move |_this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.inspect_onefold_folder_root(&path) })
                .await;
            let _ = weak_ent.update(cx, |s, cx| {
                if s.import_gen != captured_gen {
                    return;
                }
                match res {
                    Ok(preview) => apply_onefold_preview_selection(s, preview),
                    Err(err) => {
                        s.onefold_preview = None;
                        s.onefold_import_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Surface 2 (embedded inside `CloakSphere::Chat`): field-scoped toggles, compact summary,
    /// Local Agent preference preview, and Juniper Pottery Check card.
    pub(crate) fn render_chat_preferences_header(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let store = self.prefs.read(cx);
        let summary_text = match &store.agent_preview {
            Some(prev) if prev.personalization_active => {
                format!(
                    "{} eligible on this device",
                    human_plural(prev.eligible.len(), "preference", "preferences")
                )
            }
            _ => "Preferences off".into(),
        };
        let provenance = self.agent_provenance(store);
        let active_tid = self.service.workspace_agent_snapshot().active_thread_id;
        let active_juniper_run = store.last_juniper_run.as_ref().filter(|_| {
            store
                .juniper_run_thread_id
                .as_deref()
                .is_none_or(|tid| tid == active_tid)
        });
        let prefs_changed = active_juniper_run.is_some_and(|run| {
            !run.revoked
                && provenance
                    .as_ref()
                    .is_some_and(|rep| rep.revision != run.pinned_revision)
        });

        let panel = |id: &'static str| muted_card_box(id, cx).p_2().rounded_sm();
        let toolbar = |row: Div| {
            row.p_2()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
        };
        v_flex()
            .id("chat-preferences-panel")
            .gap_2()
            .child(
                toolbar(h_flex().gap_3().items_center().flex_wrap())
                    .child(Self::pref_checkbox(
                        "chat-personalization-toggle",
                        "Chat personalization",
                        store.doc.chat_personalization_enabled,
                        DesktopService::set_chat_personalization_enabled,
                        cx,
                    ))
                    .child(Self::pref_checkbox(
                        "agent-personalization-toggle",
                        "Local Agent",
                        store.doc.agent_personalization_enabled,
                        DesktopService::set_agent_personalization_enabled,
                        cx,
                    ))
                    .child(quiet_value(summary_text, cx).id("agent-prefs-summary"))
                    .child(act_btn(
                        "chat-prefs-details-toggle",
                        "Preview preferences",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.update_prefs(cx, |p| {
                                p.show_preferences_used_details = !p.show_preferences_used_details;
                            });
                        }),
                    ))
                    .child(act_btn(
                        "juniper-run-check",
                        "Try Juniper demo",
                        Btn::Primary,
                        cx.listener(|this, _, _, cx| this.run_juniper_check_action(cx)),
                    )),
            )
            .when(store.show_preferences_used_details, |el| {
                let active_entries = active_juniper_run
                    .map(|r| r.preferences_used.selected_items.as_slice())
                    .or_else(|| store.agent_preview.as_ref().map(|p| p.eligible.as_slice()))
                    .unwrap_or_default();
                el.child(
                    panel("chat-prefs-details-card")
                        .gap_1p5()
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(section_heading_xs(pick(
                                    active_juniper_run.is_some(),
                                    "Juniper demo selection",
                                    "Local Agent preview",
                                )))
                                .child(Self::pref_action(
                                    "chat-prefs-turn-off",
                                    "Turn off",
                                    false,
                                    |service| service.set_agent_personalization_enabled(false),
                                    cx,
                                )),
                        )
                        .when(active_entries.is_empty(), |el| {
                            el.child(quiet_value(
                                "No preferences selected.",
                                cx,
                            ))
                        })
                        .children(active_entries.iter().map(|e| {
                            div()
                                .text_xs()
                                .child(format!("[Selected] \"{}\" — {}", e.text, e.source_label))
                        }))
                        .when_some(provenance, |el, rep| {
                            let available = rep.available.iter().take(3).map(|r| r.label.as_str());
                            let excluded = rep.excluded.iter().take(2).map(|r| r.reason_detail.as_str());
                            el.when(!rep.available.is_empty(), |el| {
                                let names = available.collect::<Vec<_>>().join(", ");
                                el.child(quiet_value(format!("Also available · {names}"), cx))
                            })
                            .when(!rep.excluded.is_empty(), |el| {
                                let count = rep.excluded.len();
                                let reasons = excluded.collect::<Vec<_>>().join(" · ");
                                el.child(quiet_value(format!("Excluded ({count}): {reasons}"), cx))
                            })
                        }),
                )
            })
            .when(prefs_changed, |el| {
                el.child(
                    toolbar(wrap_bar().justify_between())
                        .id("chat-prefs-updated-banner")
                        .child(quiet_value(
                            "Preferences changed since the Juniper demo ran. The demo shows the original selection.",
                            cx,
                        ))
                        .child(act_btn(
                            "chat-prefs-use-updated-new-chat",
                            "Use updated preferences in a new chat",
                            Btn::Primary,
                            cx.listener(|this, _, window, cx| {
                                let prev_tid =
                                    this.service.workspace_agent_snapshot().active_thread_id;
                                if !prev_tid.is_empty() {
                                    this.update_prefs(cx, |p| {
                                        if p.last_juniper_run.is_some()
                                            && p.juniper_run_thread_id.is_none()
                                        {
                                            p.juniper_run_thread_id = Some(prev_tid);
                                        }
                                    });
                                }
                                if this.start_new_local_chat(None, window, cx) {
                                    this.refresh_preferences_store(cx);
                                    this.set_pref_notice(
                                        "Started a fresh conversation with updated preferences.",
                                        cx,
                                    );
                                }
                            }),
                        )),
                )
            })
            .when_some(active_juniper_run, |el, run| {
                el.child(
                    panel("juniper-run-card")
                        .gap_1()
                        .child(section_heading_xs(
                            "Juniper Pottery demo · Simulated reply and edit",
                        ))
                        .child(div().text_xs().child(run.reply_text.clone()))
                        .child(
                            div()
                                .p_1()
                                .rounded_sm()
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .child(run.proposed_diff.clone()),
                        )
                        .when_some(run.notice.clone(), |el, note| el.child(quiet_value(note, cx)))
                        .when(!run.revoked, |el| {
                            el.child(quiet_value(
                                "Revoke turns off Agent personalization, clears temporary notes and \
                                 requests Stop in all active chats. Pending edits will need a new request.",
                                cx,
                            ))
                        })
                        .child(btn_pair(
                            btn(
                                "juniper-apply-patch",
                                pick(run.patch_applied, "Applied", "Apply to demo"),
                                Btn::Primary,
                                run.patch_applied || run.patch_invalidated,
                                cx.listener(|this, _, _, cx| this.apply_juniper_patch_action(cx)),
                            ),
                            btn(
                                "juniper-revoke-prefs",
                                "Revoke in all chats",
                                Btn::Danger,
                                run.revoked,
                                cx.listener(|this, _, _, cx| {
                                    this.revoke_juniper_preferences_action(cx)
                                }),
                            ),
                        )),
                )
            })
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(quiet_value(msg, cx).id("chat-prefs-status-notice"))
            })
    }

    fn share_button<T: 'static>(
        id: &'static str,
        label: &'static str,
        kind: Btn,
        request: impl Fn(&DesktopService) -> Result<T, ServiceError> + 'static,
        apply: impl Fn(&mut PreferencesStore, T) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        act_btn(
            id,
            label,
            kind,
            cx.listener(move |this, _, _, cx| match request(&this.service) {
                Ok(value) => this.update_prefs(cx, |store| apply(store, value)),
                Err(err) => this.set_pref_notice(err.to_string(), cx),
            }),
        )
    }

    /// Surface 3 (inside `CloakSphere::Apps`): Connected Apps optional external sharing card.
    pub(crate) fn render_connected_apps_share_card(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let store = self.prefs.read(cx);
        muted_card_box("apps-share-preferences-card", cx)
            .child(section_heading_sm("Connected Apps · Share preferences"))
            .child(quiet_value(
                concat!(
                    "Allow requests through Cloak (live proxy) is separate from ",
                    "Save a copy in this app (permanent Onefold copy). ",
                    "Saving a Cloak preference never writes external app files."
                ),
                cx,
            ))
            .child(quiet_value(SHARE_DISCLOSURE_NOTE, cx))
            .child(
                row_wrap()
                    .gap_2()
                    .child(Self::share_button(
                        "apps-share-preview-claude",
                        "Preview Share (Claude Code)",
                        Btn::Ghost,
                        |service| service.plan_external_share(&[ShareTargetApp::ClaudeCode]),
                        |p, preview| {
                            p.pending_share_preview = Some(preview);
                            p.status_notice = None;
                        },
                        cx,
                    ))
                    .child(Self::share_button(
                        "apps-share-check",
                        "Check Status",
                        Btn::Ghost,
                        DesktopService::check_external_share,
                        |p, report| p.last_share_check = Some(report),
                        cx,
                    ))
                    .child(Self::share_button(
                        "apps-share-remove-preview",
                        "Preview Removal",
                        Btn::Ghost,
                        DesktopService::plan_external_remove,
                        |p, plan| p.last_remove_preview = Some(plan),
                        cx,
                    )),
            )
            .when_some(store.pending_share_preview.as_ref(), |el, prev| {
                let (pid, dig) = (prev.plan_id.clone(), prev.plan_digest_sha256.clone());
                let shared =
                    human_plural(prev.included_item_ids.len(), "shared item", "shared items");
                let private =
                    human_plural(prev.excluded_private_count, "private item", "private items");
                el.child(
                    sub_surface(cx)
                        .id("apps-share-plan-preview")
                        .child(section_heading_xs(format!(
                            "Plan ready: {shared}, {private} excluded"
                        )))
                        .children(prev.targets.iter().map(|t| {
                            div().text_xs().child(format!(
                                "{} -> {} ({}, {} B)",
                                t.app.label(),
                                middle_truncate(&t.destination_path, 48),
                                t.status,
                                t.projected_bytes
                            ))
                        }))
                        .child(Self::share_button(
                            "apps-share-apply",
                            "Approve & Copy",
                            Btn::Primary,
                            move |service| service.apply_external_share(&pid, &dig, true),
                            |p, applied| {
                                p.pending_share_preview = None;
                                p.last_share_result = Some(applied);
                                p.status_notice = Some("Copied approved preferences.".into());
                            },
                            cx,
                        )),
                )
            })
            .when_some(store.last_share_result.as_ref(), |el, res| {
                el.child(div().text_xs().child(format!(
                    "Copied to {} · Doctor check: {}",
                    human_plural(res.applied_targets.len(), "target", "targets"),
                    pick(res.doctor_ok, "OK", "Needs review")
                )))
            })
            .when_some(store.last_share_check.as_ref(), |el, chk| {
                el.child(div().text_xs().child(format!(
                    "Share status check: {} ({})",
                    pick(chk.ok, "Healthy", "Drift detected"),
                    human_plural(chk.target_statuses.len(), "target", "targets")
                )))
            })
            .when_some(store.last_remove_preview.as_ref(), |el, rem| {
                let blocks =
                    human_plural(rem.items_to_remove.len(), "managed block", "managed blocks");
                let preview = format!("Removal preview: {blocks}. {}", rem.disclosure);
                el.child(sub_surface(cx).child(div().text_xs().child(preview)).child(
                    Self::share_button(
                        "apps-share-remove-apply",
                        "Confirm Remove",
                        Btn::Danger,
                        |service| service.apply_external_remove(true),
                        |p, done| {
                            p.last_remove_preview = None;
                            let removed = human_plural(done.removed_count, "block", "blocks");
                            let kept = human_plural(
                                done.preserved_user_lines_total,
                                "user line",
                                "user lines",
                            );
                            p.status_notice = Some(format!("Removed {removed}; preserved {kept}."));
                        },
                        cx,
                    ),
                ))
            })
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(quiet_value(msg, cx))
            })
    }
}

fn provenance_buckets(report: &PreferenceProvenanceReport, cx: &App) -> [Stateful<Div>; 3] {
    use PrivacyBadgeTone::{Caution, LocalOnly, Neutral};
    [
        ("Eligible", LocalOnly, &report.included),
        ("Also available", Neutral, &report.available),
        ("Excluded", Caution, &report.excluded),
    ]
    .map(|(title, tone, rows)| render_provenance_bucket(title, tone, rows, cx))
}

fn render_provenance_bucket(
    title: &'static str,
    tone: PrivacyBadgeTone,
    rows: &[ProvenanceRow],
    cx: &App,
) -> Stateful<Div> {
    let mut grp = settings_group(format!("prov-bucket-{title}"), cx).child(
        h_flex()
            .px_2p5()
            .py_1p5()
            .justify_between()
            .items_center()
            .child(section_heading_xs(title))
            .child(privacy_pill(rows.len().to_string(), tone, cx)),
    );
    let note = |msg: String| div().px_2p5().py_1p5().child(quiet_value(msg, cx));
    if rows.is_empty() {
        return grp.child(row_divider(cx)).child(note("None".into()));
    }
    for row in rows.iter().take(6) {
        let bytes = if row.bytes > 0 {
            format!("{} B", row.bytes)
        } else {
            "—".into()
        };
        grp = grp.child(row_divider(cx)).child(adaptive_row(
            format!("{} · {}", row.label, end_truncate(&row.text_preview, 44)),
            Some(format!("{} — {}", row.source_label, row.reason_detail).into()),
            quiet_value(bytes, cx),
            cx,
        ));
    }
    if rows.len() > 6 {
        let extra = human_plural(rows.len() - 6, "item", "items");
        grp = grp
            .child(row_divider(cx))
            .child(note(format!("+{extra} more in this bucket")));
    }
    grp
}
