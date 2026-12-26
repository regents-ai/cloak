//! GPUI Kit 1.0 surfaces for AI Profile (`Local -> AI Profile -> How I work`, Onefold v0.2.3),
//! Chat/Agent preference disclosure & Juniper Pottery two-tool check, and
//! Connected Apps optional Onefold sharing (`Save a copy in this app`).

use crate::spheres::local::{
    CaptureReview, WORST_LONG_NAME, ensure_local_inputs, local_ui_entity, render_virtual_rows,
};
use crate::state::PreferencesStore;
use crate::workspace::WorkspaceWindow;
use cloak_core::ai_profile::AiProfileCategory;
use cloak_desktop_service::domains::preferences::{
    LosslessSaveOutcome, MAX_RUST_PROFILE_ENTRY_CHARS, OnefoldAcceptOutcome,
    OnefoldImportPreviewWithConflicts, PendingPreference, PreferenceProvenanceReport,
    ProvenanceRow,
};
use cloak_desktop_service::{DesktopService, SaveAckScope, ServiceError};
use cloak_preferences::model::MAX_SHORT_PREFERENCE_CHARS;
use cloak_preferences::{
    GuideSource, OnefoldImportPreview, PreferenceGuide, PreferenceItem, PreferenceStatus,
    ResolveRequest, ShareTargetApp, onefold_adapter::SHARE_DISCLOSURE_NOTE,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, Format, NoticeTone, PageHeader, PostureBanner, PrivacyBadgeTone, StatusPill,
    ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::Button,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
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

#[derive(Clone)]
enum ProposalAction {
    Save,
    ChatOnly(SaveAckScope),
    Dismiss,
}

struct ProposalCardSpec {
    chat_scope: Option<SaveAckScope>,
    prefix: &'static str,
    title: SharedString,
    tier_note: String,
    input: Option<Entity<InputState>>,
    save_label: &'static str,
}

fn profile_card(
    id: &'static str,
    title: impl Into<SharedString>,
    description: &'static str,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::titled_card(id, title, Some(description.into()), None, cx)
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

    fn agent_provenance(
        &self,
        store: &PreferencesStore,
        cx: &App,
    ) -> Option<PreferenceProvenanceReport> {
        let request = ResolveRequest::for_local_agent(store.doc.active_agent_guide_id.clone());
        let scope = self.saved_work.read(cx).current_scope()?;
        self.service
            .provenance_breakdown_for_thread(&scope.thread_id, &request)
            .ok()
    }

    // Each toggle commits just its own field, then refreshes from the service.
    fn pref_checkbox(
        id: impl Into<ElementId>,
        label: &'static str,
        checked: bool,
        change: impl Fn(&DesktopService, bool) -> Result<(), ServiceError> + 'static,
        cx: &Context<Self>,
    ) -> Checkbox {
        UiSurface::checkbox(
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
        Btn::of(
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

    pub(crate) fn set_pref_notice(&self, msg: impl Into<String>, cx: &mut Context<Self>) {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(msg) => {
                let msg = msg.into();
                self.update_prefs(cx, |p| p.status_notice = (!msg.is_empty()).then_some(msg));
                self.refresh_preferences_store(cx);
                self.sync_candidate_input(window, cx);
            }
            Err(err) => self.set_pref_notice(err.to_string(), cx),
        }
        cx.notify();
    }

    pub(crate) fn refresh_preferences_store(&mut self, cx: &mut Context<Self>) {
        let doc = self.service.preferences_snapshot();
        let last_run = self.service.last_juniper_run();
        self.update_prefs(cx, |store| {
            store.doc = doc;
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

    fn resolve_preference(
        &mut self,
        pending: Option<Uuid>,
        text: &str,
        action: ProposalAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.proposal_blocked(cx) {
            return;
        }
        let result = match action {
            ProposalAction::Save => {
                self.service
                    .save_preference_for_agent(pending, text)
                    .map(|outcome| match outcome {
                        LosslessSaveOutcome::LongGuide(_) => "Saved as a guide for Cloak Agent.",
                        LosslessSaveOutcome::ShortItem(_) => "Preference saved on this device.",
                    })
            }
            ProposalAction::ChatOnly(scope) => self
                .service
                .save_chat_note(&scope, text, pending.map(PendingPreference::Candidate))
                .map(|_| ""),
            ProposalAction::Dismiss => match pending {
                Some(id) => self.service.dismiss_candidate_preference(id).map(|_| ""),
                None => Ok(""),
            },
        };
        if result.is_ok() && pending.is_none() {
            self.clear_capture(window, cx);
        }
        self.finish_proposal_save(result, window, cx);
    }

    fn clear_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .capture_input
            .clone();
        if let Some(input) = input {
            input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
        }
        self.update_local_ui(cx, |s| s.capture_review = None);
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
            Ok(updated) => {
                self.update_prefs(cx, |p| {
                    p.last_juniper_run = Some(updated);
                    p.status_notice = Some("Changes apply to new conversations.".into());
                });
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
        let importing = ui
            .profile_importing
            .is_some_and(|g| Some(g) == self.local_action_generation(cx));
        let prefs_scroll = ui.prefs_scroll.clone();
        let capture_input = ui.capture_input.clone();
        let edit_inp = ui.pending_guide_edit_input.clone();
        let review = ui.capture_review.clone();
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
        let scope = self.saved_work.read(cx).current_scope().cloned();
        let ephemeral_notes = scope
            .as_ref()
            .map(|sc| {
                self.service
                    .ephemeral_chat_preferences_for_thread(&sc.thread_id)
            })
            .unwrap_or_default();
        let candidate_chars = self.candidate_input.read(cx).value().chars().count();
        let provenance = self.agent_provenance(&store, cx);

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
            .child(PageHeader::new("AI Profile · How I work")
                .maybe_subtitle(Some("Review suggestions from your messages. Only saved preferences are used.".into()))
                .maybe_right(Some(Btn::pair(
                    Btn::v_win(
                        "ai-profile-import-export",
                        if importing { "Reading…" } else { "ChatGPT or Claude…" },
                        Btn::Ghost,
                        self.proposal_blocked(cx) || importing,
                        |this, _, cx| this.import_profile_messages(None, cx),
                        cx,
                    ),
                    Btn::act(
                        "ai-profile-revoke-all-btn",
                        "Revoke Active",
                        Btn::Danger,
                        cx.listener(|this, _, w, cx| this.revoke_all_active_prefs_action(w, cx)),
                    )
                ).into_any_element()))
                .render(cx))
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(div().id("ai-profile-status-notice").child(
                    PostureBanner::note(NoticeTone::Neutral, "Preference Update", msg, cx),
                ))
            })
            .child(self.render_deliberate_capture_card(capture_input, review, cx))
            .when_some(pending_candidate, |el, cand| {
                let cid = cand.id;
                let tier_note = format!("{candidate_chars} characters");
                el.child(self.render_proposal_review_card(
                    ProposalCardSpec {
                        chat_scope: scope.clone(),
                        prefix: "pref-candidate",
                        title: "Save this preference?".into(),
                        tier_note,
                        input: Some(self.candidate_input.clone()),
                        save_label: "Save preference",
                    },
                    move |this, action, w, cx| {
                        let text = this.candidate_input_value(cx);
                        this.resolve_preference(Some(cid), &text, action, w, cx)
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
                        chat_scope: scope.clone(),
                        prefix: "pref-pending-guide",
                        title: format!("Review full-length proposal · {}", pg.title).into(),
                        tier_note,
                        input: edit_inp.clone(),
                        save_label: "Save full entry",
                    },
                    move |this, action, w, cx| {
                        if this.proposal_blocked(cx) {
                            return;
                        }
                        let edited = || edit_inp.as_ref().map(|i| i.read(cx).value().to_string());
                        let res = match action {
                            ProposalAction::Save => this.service
                                .approve_pending_guide_for_agent(&id, edited().as_deref())
                                .map(|_| "Saved full-length entry losslessly on this device (no external files written)."),
                            ProposalAction::ChatOnly(scope) => this.service
                                .save_chat_note(&scope, edited().as_deref().unwrap_or(&body), Some(PendingPreference::Guide(&id)))
                                .map(|_| ""),
                            ProposalAction::Dismiss => this.service
                                .dismiss_guide(&id)
                                .map(|()| "Full-length proposal dismissed."),
                        };
                        this.finish_proposal_save(res, w, cx);
                    },
                    cx,
                ))
            })
            .when(!ephemeral_notes.is_empty(), |el| {
                let card = profile_card(
                    "pref-just-this-chat-card",
                    format!("Just This Chat ({})", ephemeral_notes.len()),
                    "These notes apply only to this chat until you quit or revoke them.",
                    cx,
                )
                .children(ephemeral_notes.into_iter().map(|note| {
                    let nid = note.id;
                    let target = scope.clone();
                    cloak_ui_kit::Row::custom(
                        note.text,
                        Some(format!("Added at {} · Cleared on exit or Revoke", note.created_at).into()),
                        Btn::of(
                            format!("pref-ephemeral-rm-{nid}"),
                            "Remove",
                            Btn::Ghost,
                            self.proposal_blocked(cx),
                            cx.listener(move |this, _, _, cx| {
                                if this.proposal_blocked(cx) {
                                    return;
                                }
                                if let Some(target) = target.as_ref() {
                                    this.service.remove_ephemeral_chat_preference(target,nid);
                                }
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
                    "Provenance · Sample Local Agent Request",
                    "Distinguishes included, available, and excluded items in plain English.",
                    cx,
                )
                .when_some(provenance, |card, rep| {
                    card.child(
                        UiSurface::quiet(
                            format!(
                                "{} included · {} available · {} excluded · {} / {} B (~{} tok)",
                                rep.included.len(),
                                rep.available.len(),
                                rep.excluded.len(),
                                Format::thousands(rep.estimated_bytes as u64),
                                Format::thousands(rep.budget_bytes as u64),
                                Format::thousands(rep.estimated_tokens as u64),
                            ),
                            cx,
                        )
                        .font_features(ThemeTokens::tabular_nums()),
                    )
                    .children(provenance_buckets(&rep, cx))
                }),
            )
            .child(self.render_advanced_onefold_card(&store, cx));

        div()
            .id("local-ai-profile-surface")
            .on_drop(
                cx.listener(|this, drop: &ExternalPaths, _, cx| match drop.paths() {
                    [path] => this.import_profile_messages(Some(path.clone()), cx),
                    _ => this.set_pref_notice("Drop one export at a time.", cx),
                }),
            )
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

    fn revoke_all_active_prefs_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_capture(window, cx);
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
        review: Option<CaptureReview>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = capture_input.clone();
        let current = self.saved_work.read(cx).current_scope().cloned();
        if let Some(review) = review {
            let scope = review.origin.filter(|s| current.as_ref() == Some(s));
            let chars = input
                .as_ref()
                .map_or(0, |i| i.read(cx).value().chars().count());
            let long = chars > MAX_SHORT_PREFERENCE_CHARS;
            return self
                .render_proposal_review_card(
                    ProposalCardSpec {
                        chat_scope: scope,
                        prefix: "pref-capture",
                        title: "Keep this preference?".into(),
                        tier_note: format!("{chars} characters"),
                        input: capture_input,
                        save_label: if long {
                            "Save full entry"
                        } else {
                            "Save preference"
                        },
                    },
                    move |this, action, w, cx| {
                        let Some(input) = &input else { return };
                        let text = input.read(cx).value().to_string();
                        this.resolve_preference(None, &text, action, w, cx);
                    },
                    cx,
                )
                .when_some(review.warning, |el, warn| {
                    el.child(PostureBanner::note(
                        NoticeTone::SecurityOrange,
                        "Possible project detail",
                        warn,
                        cx,
                    ))
                })
                .into_any_element();
        }
        profile_card(
            "pref-deliberate-capture-card",
            "How I work",
            "Review a preference before saving it.",
            cx,
        )
        .child(UiSurface::input_bar(
            "pref-deliberate-capture-input",
            capture_input.as_ref(),
            Btn::of(
                "pref-deliberate-capture-btn",
                "Propose",
                Btn::Primary,
                self.proposal_blocked(cx),
                cx.listener(move |this, _, window, cx| {
                    if this.proposal_blocked(cx) {
                        return;
                    }
                    let Some(input) = &input else { return };
                    let raw = input.read(cx).value();
                    match this.service.propose_preference_from_utterance(&raw) {
                        Ok(prop) => {
                            input.update(cx, |s, cx| s.set_value(prop.proposed_text, window, cx));
                            this.update_prefs(cx, |p| p.status_notice = None);
                            this.update_local_ui(cx, |s| {
                                s.capture_review = Some(CaptureReview {
                                    origin: current.clone(),
                                    warning: prop.project_fact_warning,
                                });
                            });
                        }
                        Err(err) => this.set_pref_notice(err.to_string(), cx),
                    }
                }),
            ),
        ))
        .into_any_element()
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
                ProposalAction::Save => ("save", spec.save_label, Btn::Primary),
                ProposalAction::ChatOnly(_) => ("just-this-chat", "Just this chat", Btn::Ghost),
                ProposalAction::Dismiss => ("dismiss", "Dismiss", Btn::Ghost),
            };
            let run = Rc::clone(&on_action);
            Btn::of(
                id(suffix),
                label,
                style,
                blocked,
                cx.listener(move |this, _, w, cx| run(this, action.clone(), w, cx)),
            )
            .small()
        };
        UiSurface::card(id("card"), cx)
            .child(
                UiSurface::bar()
                    .justify_between()
                    .gap_1()
                    .child(UiSurface::heading_xs(spec.title))
                    .child(UiSurface::quiet(spec.tier_note, cx)),
            )
            .when_some(spec.input, |el, inp| {
                el.child(Input::new(&inp).id(id("input")).w_full())
            })
            .child(
                UiSurface::row_wrap()
                    .gap_2()
                    .child(button(ProposalAction::Save))
                    .when_some(spec.chat_scope, |el, scope| {
                        el.child(button(ProposalAction::ChatOnly(scope)))
                    })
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
            "Local Cloak Agent uses How I Work and My Instructions by default; \
             Biography and Projects stay excluded unless explicitly selected.",
            cx,
        )
        .child(
            UiSurface::bar().children(AiProfileCategory::ALL.into_iter().map(|cat| {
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
        let card = UiSurface::outlined_card("pref-approved-list-card", cx).child(
            UiSurface::heading_xs(format!(
                "Saved preferences ({})",
                Format::plural(count, "item", "items")
            )),
        );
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
                                .child(Format::end_truncate(&text, if narrow_320 { 68 } else { 160 })),
                        )
                        .child(UiSurface::quiet(meta, cx))
                },
            ));
        }
        if approved_items.is_empty() {
            return card.child(UiSurface::quiet(
                "No saved preferences yet. Propose one above or review a candidate.",
                cx,
            ));
        }
        card.children(approved_items.into_iter().enumerate().map(|(idx, item)| {
            let item_id = item.id;
            let target = ShareTargetApp::ClaudeCode;
            let shared = item.approved_share_targets.contains(&target);
            UiSurface::sub(cx)
                .child(div().text_xs().font_medium().child(item.text.clone()))
                .child(UiSurface::quiet(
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
                        .child(Self::pref_checkbox(
                            format!("pref-share-claude-{idx}"),
                            "Allow copy to Claude Code",
                            shared,
                            move |service, on| {
                                service.set_preference_share_target(item_id, target, on)
                            },
                            cx,
                        ))
                        .child(Self::pref_action(
                            format!("pref-delete-{idx}"),
                            "Delete",
                            false,
                            move |service| service.delete_preference_item(item_id),
                            cx,
                        )),
                )
        }))
    }

    fn render_guides_card(
        &self,
        visible_guides: Vec<&PreferenceGuide>,
        active_guide_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        UiSurface::outlined_card("pref-optional-guides-card", cx)
            .child(UiSurface::heading_xs(format!(
                "Optional Guides & Long Entries ({})",
                visible_guides.len()
            )))
            .when(visible_guides.is_empty(), |el| {
                el.child(UiSurface::quiet(
                    "No active optional guides. Add a long entry above or import a Onefold folder.",
                    cx,
                ))
            })
            .children(visible_guides.into_iter().map(|guide| {
                let is_selected = active_guide_id == Some(guide.id.as_str());
                let is_pending = guide.status == PreferenceStatus::Pending;
                let is_manual = matches!(guide.source, GuideSource::LocalManual);
                let button_id = |name: &str| format!("pref-guide-{name}-{}", guide.id);
                let actions = UiSurface::row_wrap().flex_shrink_0();
                let actions = if is_pending {
                    let review = |approve: bool| {
                        let id = guide.id.clone();
                        let (name, label, style) = if approve {
                            ("approve", "Approve", Btn::Primary)
                        } else {
                            ("dismiss", "Dismiss", Btn::Ghost)
                        };
                        Btn::act(
                            button_id(name),
                            label,
                            style,
                            cx.listener(move |this, _, w, cx| {
                                let res = if approve {
                                    this.service.approve_guide(&id).map(|()| "Guide approved.")
                                } else {
                                    this.service.dismiss_guide(&id).map(|()| "Guide dismissed.")
                                };
                                this.finish_proposal_save(res, w, cx);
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
                            Format::pick(is_selected, "Selected for Agent", "Select for Agent"),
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

                UiSurface::sub(cx)
                    .child(
                        UiSurface::bar()
                            .justify_between()
                            .child(
                                UiSurface::heading_xs(format!(
                                    "{} ({} chars)",
                                    guide.title,
                                    guide.body.chars().count()
                                ))
                                .flex_1()
                                .min_w(px(160.)),
                            )
                            .child(actions),
                    )
                    .child(UiSurface::quiet(format!("When: {}", guide.when), cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(Format::end_truncate(guide.body.trim(), 220)),
                    )
                    .when_some(guide.inline_hint.as_ref(), |el, hint| {
                        el.child(UiSurface::quiet(format!("Inline index hint: {hint}"), cx))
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
        UiSurface::outlined_card("pref-advanced-onefold-card", cx)
            .child(Btn::act(
                "pref-toggle-advanced-onefold",
                Format::pick(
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
                el.child(UiSurface::quiet(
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
                .child(Btn::act(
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
                    el.child(
                        PostureBanner::new(NoticeTone::ErrorRed, "Read-Only Inspection Error")
                            .body(err)
                            .render(cx),
                    )
                })
                .when_some(ui.onefold_preview.as_ref(), |el, prev| {
                    let conflict_total = prev.conflicts.len();
                    let preview = &prev.preview;
                    let cores = preview.core_fragments.len();
                    let guides = preview.guide_candidates.len();
                    let nothing_selected = ui.onefold_selected_core.is_empty()
                        && ui.onefold_selected_guides.is_empty();
                    let preview_accept = preview.clone();
                    el.child(
                        PostureBanner::new(NoticeTone::InfoBlue, "Read-Only Onefold Preview")
                            .body(format!(
                                "Layers: {} · {} · {} · {}. {}",
                                preview.layer_labels.join(" -> "),
                                Format::plural(cores, "core fragment", "core fragments"),
                                Format::plural(guides, "guide", "guides"),
                                Format::plural(
                                    conflict_total,
                                    "conflict/boundary note",
                                    "conflict/boundary notes"
                                ),
                                prev.standalone_pi_notice
                            ))
                            .render(cx),
                    )
                    .children(prev.conflicts.iter().take(6).map(|c| {
                        UiSurface::quiet(format!("[{}] {}: {}", c.kind, c.target, c.detail), cx)
                    }))
                    .when(conflict_total > 6, |el| {
                        let extra = Format::plural(conflict_total - 6, "note", "notes");
                        el.child(UiSurface::quiet(format!("+{extra} more in preview"), cx))
                    })
                    .children(preview.core_fragments.iter().map(|frag| {
                        let idx = frag.index;
                        let text = Format::end_truncate(&frag.text, 44);
                        UiSurface::checkbox(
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
                        UiSurface::checkbox(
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
                    .child(Btn::of(
                        "onefold-accept-pending-btn",
                        Format::pick(accept_busy, "Importing...", "Import Selected for Review"),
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
                            let items = Format::plural(items, "preference item", "preference items");
                            let guides = Format::plural(guides, "guide", "guides");
                            let msg = format!(
                                "Imported {items} and {guides} as Pending review. Zero external files written."
                            );
                            this.finish_proposal_save(Ok(msg), window, cx);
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
        crate::integration_shell::spawn_bg_apply(
            cx,
            move || svc.inspect_onefold_folder_root(&path),
            move |_, res, cx| {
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
            },
        );
    }

    /// Surface 2 (embedded inside `CloakSphere::Chat`): field-scoped toggles, compact summary,
    /// `Details -> Preferences used` with 3-bucket provenance, and Juniper Pottery Check card.
    pub(crate) fn render_chat_preferences_header(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let store = self.prefs.read(cx);
        let active_tid = self
            .saved_work
            .read(cx)
            .current_scope()
            .map(|scope| scope.thread_id.clone())
            .unwrap_or_else(|| self.service.workspace_agent_snapshot().active_thread_id);
        let thread = self.service.workspace_thread_by_id(&active_tid);
        let agent = thread
            .as_ref()
            .is_some_and(|t| t.mode == cloak_desktop_service::ChatMode::Agent);
        let request = if agent {
            ResolveRequest::for_local_agent(store.doc.active_agent_guide_id.clone())
        } else {
            ResolveRequest::for_local_chat()
        };
        let provenance = thread
            .as_ref()
            .filter(|t| !t.exclude_personal_context && t.effective_route_id() == "local")
            .and_then(|_| {
                self.service
                    .provenance_breakdown_for_thread(&active_tid, &request)
                    .ok()
            });
        let summary_text = match &provenance {
            Some(report) if report.personalization_active => {
                format!(
                    "Local models · {}",
                    Format::plural(report.included.len(), "preference", "preferences")
                )
            }
            Some(_) => "Preferences off".into(),
            None => "Preferences excluded".into(),
        };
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

        let tokens = ThemeTokens::of(cx);
        let panel = |id: &'static str| {
            UiSurface::outlined_card(id, cx)
                .p_2()
                .rounded(px(ThemeTokens::RADIUS_ROW))
        };
        let toolbar = |row: Div| {
            row.p_2()
                .rounded(px(ThemeTokens::RADIUS_ROW))
                .border_1()
                .border_color(tokens.border_subtle)
                .bg(tokens.card_surface)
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
                    .child(UiSurface::quiet(summary_text, cx).id("agent-prefs-summary"))
                    .child(Btn::act(
                        "chat-prefs-details-toggle",
                        "Preview",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.update_prefs(cx, |p| {
                                p.show_preferences_used_details = !p.show_preferences_used_details;
                            });
                        }),
                    ))
                    .child(Btn::act(
                        "juniper-run-check",
                        "Check Juniper Pottery",
                        Btn::Primary,
                        cx.listener(|this, _, _, cx| this.run_juniper_check_action(cx)),
                    )),
            )
            .when(store.show_preferences_used_details, |el| {
                let active_entries = provenance.as_ref().map(|rep| rep.included.as_slice()).unwrap_or_default();
                el.child(
                    panel("chat-prefs-details-card")
                        .gap_1p5()
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(UiSurface::heading_xs("Eligible for on-device answers"))
                                .child(Self::pref_action(
                                    "chat-prefs-turn-off",
                                    "Turn off",
                                    !provenance.as_ref().is_some_and(|report| report.personalization_active),
                                    move |service| {
                                        if agent {service.set_agent_personalization_enabled(false)}
                                        else {service.set_chat_personalization_enabled(false)}
                                    },
                                    cx,
                                )),
                        )
                        .when(active_entries.is_empty(), |el| {
                            el.child(UiSurface::quiet(
                                "No eligible preferences.",
                                cx,
                            ))
                        })
                        .children(active_entries.iter().map(|e| {
                            div()
                                .text_xs()
                                .child(format!("{} · {}", e.text_preview, e.source_label))
                        }))
                        .when_some(provenance, |el, rep| {
                            let available = rep.available.iter().take(3).map(|r| r.label.as_str());
                            let excluded = rep.excluded.iter().take(2).map(|r| r.reason_detail.as_str());
                            el.when(!rep.available.is_empty(), |el| {
                                let names = available.collect::<Vec<_>>().join(", ");
                                el.child(UiSurface::quiet(format!("Available (not included): {names}"), cx))
                            })
                            .when(!rep.excluded.is_empty(), |el| {
                                let count = rep.excluded.len();
                                let reasons = excluded.collect::<Vec<_>>().join(" · ");
                                el.child(UiSurface::quiet(format!("Excluded ({count}): {reasons}"), cx))
                            })
                        }),
                )
            })
            .when(prefs_changed, |el| {
                let new_chat_btn = Btn::act(
                    "chat-prefs-use-updated-new-chat",
                    "Use updated preferences in a new chat",
                    Btn::Primary,
                    cx.listener(|this, _, window, cx| {
                        let prev_tid = this.service.workspace_agent_snapshot().active_thread_id;
                        if !prev_tid.is_empty() {
                            this.update_prefs(cx, |p| {
                                if p.last_juniper_run.is_some() && p.juniper_run_thread_id.is_none()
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
                );
                el.child(
                    PostureBanner::new(
                        NoticeTone::InfoBlue,
                        "Preferences changed since this conversation started. Active runs keep their initial preferences.",
                    )
                    .action(new_chat_btn)
                    .render(cx)
                    .id("chat-prefs-updated-banner"),
                )
            })
            .when_some(active_juniper_run, |el, run| {
                el.child(
                    panel("juniper-run-card")
                        .gap_1()
                        .child(UiSurface::heading_xs(
                            "Juniper Pottery Check · Tools: read_file, propose_patch",
                        ))
                        .child(div().text_xs().child(run.reply_text.clone()))
                        .child(
                            div()
                                .p_1()
                                .rounded(px(ThemeTokens::RADIUS_INPUT))
                                .bg(tokens.card_surface)
                                .text_xs()
                                .child(run.proposed_diff.clone()),
                        )
                        .when_some(run.notice.clone(), |el, note| el.child(UiSurface::quiet(note, cx)))
                        .child(Btn::pair(
                            Btn::of(
                                "juniper-apply-patch",
                                Format::pick(run.patch_applied, "Applied", "Apply"),
                                Btn::Primary,
                                run.patch_applied || run.patch_invalidated,
                                cx.listener(|this, _, _, cx| this.apply_juniper_patch_action(cx)),
                            ),
                            Btn::of(
                                "juniper-revoke-prefs",
                                "Revoke & Stop",
                                Btn::Ghost,
                                run.revoked,
                                cx.listener(|this, _, _, cx| {
                                    this.revoke_juniper_preferences_action(cx)
                                }),
                            ),
                        )),
                )
            })
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(UiSurface::quiet(msg, cx).id("chat-prefs-status-notice"))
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
        Btn::act(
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
        UiSurface::outlined_card("apps-share-preferences-card", cx)
            .child(UiSurface::heading_sm("Connected Apps · Share preferences"))
            .child(UiSurface::quiet(
                concat!(
                    "Allow requests through Cloak (live proxy) is separate from ",
                    "Save a copy in this app (permanent Onefold copy). ",
                    "Saving a Cloak preference never writes external app files."
                ),
                cx,
            ))
            .child(UiSurface::quiet(SHARE_DISCLOSURE_NOTE, cx))
            .child(
                UiSurface::row_wrap()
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
                    Format::plural(prev.included_item_ids.len(), "shared item", "shared items");
                let private =
                    Format::plural(prev.excluded_private_count, "private item", "private items");
                el.child(
                    UiSurface::sub(cx)
                        .id("apps-share-plan-preview")
                        .child(UiSurface::heading_xs(format!(
                            "Plan ready: {shared}, {private} excluded"
                        )))
                        .children(prev.targets.iter().map(|t| {
                            div()
                                .text_xs()
                                .font_features(ThemeTokens::tabular_nums())
                                .child(format!(
                                    "{} -> {} ({}, {} B)",
                                    t.app.label(),
                                    Format::middle_truncate(&t.destination_path, 48),
                                    t.status,
                                    Format::thousands(t.projected_bytes as u64)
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
                    Format::plural(res.applied_targets.len(), "target", "targets"),
                    Format::pick(res.doctor_ok, "OK", "Needs review")
                )))
            })
            .when_some(store.last_share_check.as_ref(), |el, chk| {
                el.child(div().text_xs().child(format!(
                    "Share status check: {} ({})",
                    Format::pick(chk.ok, "Healthy", "Drift detected"),
                    Format::plural(chk.target_statuses.len(), "target", "targets")
                )))
            })
            .when_some(store.last_remove_preview.as_ref(), |el, rem| {
                let blocks =
                    Format::plural(rem.items_to_remove.len(), "managed block", "managed blocks");
                let preview = format!("Removal preview: {blocks}. {}", rem.disclosure);
                el.child(
                    UiSurface::sub(cx)
                        .child(div().text_xs().child(preview))
                        .child(Self::share_button(
                            "apps-share-remove-apply",
                            "Confirm Remove",
                            Btn::Danger,
                            |service| service.apply_external_remove(true),
                            |p, done| {
                                p.last_remove_preview = None;
                                let removed = Format::plural(done.removed_count, "block", "blocks");
                                let kept = Format::plural(
                                    done.preserved_user_lines_total,
                                    "user line",
                                    "user lines",
                                );
                                p.status_notice =
                                    Some(format!("Removed {removed}; preserved {kept}."));
                            },
                            cx,
                        )),
                )
            })
            .when_some(store.status_notice.clone(), |el, msg| {
                el.child(UiSurface::quiet(msg, cx))
            })
    }
}

fn provenance_buckets(report: &PreferenceProvenanceReport, cx: &App) -> [Stateful<Div>; 3] {
    use PrivacyBadgeTone::{Caution, LocalOnly, Neutral};
    [
        ("Included in this request", LocalOnly, &report.included),
        ("Available (not included)", Neutral, &report.available),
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
    let mut grp = UiSurface::group_box(format!("prov-bucket-{title}"), cx).child(
        h_flex()
            .px_2p5()
            .py_1p5()
            .justify_between()
            .items_center()
            .child(UiSurface::heading_xs(title))
            .child(StatusPill::privacy(rows.len().to_string(), tone, cx)),
    );
    let note = |msg: String| div().px_2p5().py_1p5().child(UiSurface::quiet(msg, cx));
    if rows.is_empty() {
        return grp.child(UiSurface::divider(cx)).child(note("None".into()));
    }
    for row in rows.iter().take(6) {
        let bytes = if row.bytes > 0 {
            format!("{} B", row.bytes)
        } else {
            "—".into()
        };
        grp = grp
            .child(UiSurface::divider(cx))
            .child(cloak_ui_kit::Row::custom(
                format!(
                    "{} · {}",
                    row.label,
                    Format::end_truncate(&row.text_preview, 44)
                ),
                Some(format!("{} — {}", row.source_label, row.reason_detail).into()),
                UiSurface::quiet(bytes, cx).font_features(ThemeTokens::tabular_nums()),
                cx,
            ));
    }
    if rows.len() > 6 {
        let extra = Format::plural(rows.len() - 6, "item", "items");
        grp = grp
            .child(UiSurface::divider(cx))
            .child(note(format!("+{extra} more in this bucket")));
    }
    grp
}
