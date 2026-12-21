//! Local, human-operated science workspace. The snapshot, edits, picker and managed
//! runner share one invalidatable slot so a stale read cannot replace an edit.
use super::panels::snapshot_prompt;
use super::schema::WorkTabId;
use super::shell::app_shell::{WorkPosture, choice_set, spawn_blocking_guarded, spawn_path_picker};
use super::state::{BioLocalReadout, Cx, WorkWorkbenchView};
use crate::integration_shell::wipe_secret_string;
use crate::spheres::local::reject_windows_reparse_points;
use crate::state::{AppSession, GuardToken};
use anyhow::{Context as _, Result as BioResult, bail, ensure};
use cloak_core::app_platform::{OwnerOnlyJournal, read_bounded_json};
use cloak_core::notebooks::{
    NotebookService, NotebookTemplateKind, load_hub_config, notebook_template_catalog,
};
use cloak_core::science::{
    BioResearchRequest, COMPILED_SCIENCE_CONTRACTS, DisclosurePreview, EvidenceState,
    FileVisibility, LEGAL_OWNERSHIP_WARNING, MOLECULE_LOCAL_CONFIDENTIAL_LABEL,
    MOLECULE_PRIVATE_ENCRYPTED_LABEL, MOLECULE_PRIVATE_UNENCRYPTED_LABEL, MOLECULE_PUBLIC_LABEL,
    MoleculeLab, MoleculeRole, OpenLabsProject, RIGHTS_INTERPRETATION_NOT_COMPUTED,
    ScienceController, ScienceIdentityKind, ScienceOpKind, ScienceOpPhase, ScienceOperation,
    SciencePrivacyProfile, ScienceRuntimeConfig, ScienceWorkspaceSnapshot, StagedSciencePayload,
    validate_scientific_safety_request,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    FileAccess, make_owner_only_dir, open_verified_regular_file,
    read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};
use cloak_core::{TorSocksResolver, spawn_managed_child};
use cloak_desktop_service::DesktopService;
use cloak_platform::PlatformCapabilities;
use cloak_platform::chrome::{CloakDestination, LocalSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, banner, btn, btn_pair, capped_input, card_box, choice_btn, col,
    grouped_rows, human_plural, kv_sub, pick, quiet_value, row_sub, section_sub, selectable_mono,
    selectable_text, v_primary, wrap_bar,
};
use gpui_kit::component::{
    Disableable as _,
    button::Button,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
use gpui_kit::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum BioTab {
    #[default]
    Explore,
    Research,
    Labs,
    Funding,
}

struct BioInputs {
    query: Entity<InputState>,
    title: Entity<InputState>,
    note: Entity<TextareaState>,
    lab: Entity<InputState>,
    file_name: Entity<InputState>,
    text: Entity<TextareaState>,
    terms: Entity<InputState>,
    window: AnyWindowHandle,
}

struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[derive(Default)]
pub(crate) struct BioPanelState {
    tab: BioTab,
    inputs: Option<BioInputs>,
    key: Option<(ScienceIdentityKind, Entity<InputState>)>,
    results: Option<Vec<OpenLabsProject>>,
    disclosure: Option<DisclosurePreview>,
    selected_lab_id: Option<String>,
    source: Option<PathBuf>,
    stage: Option<StagedSciencePayload>,
    sequence: Option<PathBuf>,
    samples: Option<u8>,
    output: Option<PathBuf>,
    running: Option<RunnerAction>,
    progress: Option<String>,
    retry: Option<RunnerAction>,
    confirm_delete: Option<String>,
}

impl BioPanelState {
    fn clear_key(&mut self, cx: &mut App) {
        if let Some((_, field)) = self.key.take()
            && let Some(inputs) = &self.inputs
        {
            let window = inputs.window;
            // Window updates must happen outside the active render. The old field
            // is detached immediately and never reused, even on a rapid unlock.
            cx.defer(move |cx| {
                let _ = cx.update_window(window, |_, w, cx| {
                    field.update(cx, |input, cx| input.set_value("", w, cx));
                });
            });
        }
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.clear_key(cx);
        if let Some(inputs) = self.inputs.take() {
            cx.defer(move |cx| {
                let _ = cx.update_window(inputs.window, |_, w, cx| {
                    for field in [
                        inputs.query,
                        inputs.title,
                        inputs.lab,
                        inputs.file_name,
                        inputs.terms,
                    ] {
                        field.update(cx, |input, cx| input.set_value("", w, cx));
                    }
                    for area in [inputs.text, inputs.note] {
                        area.update(cx, |input, cx| input.set_value("", w, cx));
                    }
                });
            });
        }
        *self = Self::default();
    }

    fn selected_lab<'a>(&self, snapshot: &'a ScienceWorkspaceSnapshot) -> Option<&'a MoleculeLab> {
        snapshot
            .labs
            .iter()
            .find(|lab| Some(lab.lab_id.as_str()) == self.selected_lab_id.as_deref())
            .or_else(|| snapshot.labs.first())
    }
}

pub(super) struct BioJob {
    pub(super) dir: PathBuf,
    service: DesktopService,
    posture: WorkPosture,
    cancelled: Arc<AtomicBool>,
}

impl BioJob {
    pub(super) fn check(&self) -> BioResult<()> {
        ensure!(
            !self.cancelled.load(Ordering::Acquire)
                && !self.posture.locked
                && self
                    .service
                    .snapshot()
                    .is_ok_and(|s| WorkPosture::from_snapshot(&s) == self.posture),
            "The session changed. Try again."
        );
        Ok(())
    }

    fn controller(&self) -> BioResult<ScienceController> {
        let config = self.dir.join("science/config.json");
        check_path(&config)?;
        let config =
            read_bounded_json::<ScienceRuntimeConfig>(&config, 1024 * 1024)?.unwrap_or_default();
        let mut ctrl = ScienceController::open(&self.dir)?;
        ctrl.config = config;
        let p = self.posture;
        let endpoint = self
            .service
            .discover_managed_tor_endpoint(p.tor_available && p.links_allowed());
        let (port, unix) = match endpoint.as_deref() {
            Some(uri)
                if uri.starts_with("socks5h://127.0.0.1:")
                    || uri.starts_with("socks5://127.0.0.1:") =>
            {
                (uri.rsplit(':').next().and_then(|v| v.parse().ok()), None)
            }
            Some(uri) => (None, Some(uri.trim_start_matches("unix://").to_owned())),
            None => (None, None),
        };
        ctrl.sync_runtime_gate(p.profile, p.offline, port, unix);
        Ok(ctrl)
    }

    pub(super) fn read_workspace(&self) -> BioResult<BioLocalReadout> {
        let ctrl = self.controller()?;
        let snapshot = ctrl.snapshot()?;
        // Proposals can also arrive from an agent. Check the frozen scan, not just
        // ready_for_review, which by itself doesn't exclude unscanned binary data.
        let mut clean_uploads = BTreeMap::new();
        if snapshot.operations.iter().any(|op| {
            op.kind == ScienceOpKind::MoleculeStageUpload && op.phase == ScienceOpPhase::Prepared
        }) {
            let path = self.dir.join("science/staged-uploads.json");
            check_path(&path)?;
            for stage in
                OwnerOnlyJournal::<Vec<StagedSciencePayload>>::new(path).load_read_only()?
            {
                if stage.ready_for_review && scan_clean(&stage.disclosure) {
                    clean_uploads.insert(stage.stage_id, stage.frozen_sha256);
                }
            }
        }
        let mut lab_files = BTreeMap::new();
        let mut lab_roles = BTreeMap::new();
        for lab in &snapshot.labs {
            self.check()?;
            lab_files.insert(lab.lab_id.clone(), ctrl.list_files(&lab.lab_id)?);
            lab_roles.insert(lab.lab_id.clone(), ctrl.list_roles(&lab.lab_id)?);
        }
        self.check()?;
        Ok(BioLocalReadout {
            notebooks: NotebookService::open_live(&self.dir)?.list().to_vec(),
            hub_config: load_hub_config(&self.dir),
            require_tor: ctrl.config.require_tor,
            clean_uploads,
            snapshot,
            lab_files,
            lab_roles,
            runner: apple_silicon().then(|| RunnerProbe::read(&self.dir)),
        })
    }
}

impl WorkWorkbenchView {
    fn bio_token(&self, cx: &App) -> Option<GuardToken> {
        (self.active_tab == WorkTabId::Bio)
            .then(|| self.work_guard(self.local.bio_slot.gen_id, false, cx))
            .flatten()
    }

    fn bio_active(&self, cx: &App) -> bool {
        self.bio_token(cx).is_some()
            && self.service.snapshot().is_ok_and(|s| {
                WorkPosture::from_snapshot(&s) == WorkPosture::from_session(self.session.read(cx))
            })
    }

    pub(super) fn mount_bio_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.local.bio_panel.inputs.is_some()
            || self.local.bio.loaded().is_none()
            || !self.bio_active(cx)
        {
            return;
        }
        let query = cx.new(|cx| capped_input(w, cx, "Literature or evidence", 2048));
        let title = cx.new(|cx| capped_input(w, cx, "Research question", 1024));
        let note = cx.new(|cx| TextareaState::new(w, cx).rows(4).soft_wrap(true));
        let lab = cx.new(|cx| capped_input(w, cx, "Lab name", 120));
        let file_name = cx.new(|cx| capped_input(w, cx, "notes.txt", 180));
        let text = cx.new(|cx| TextareaState::new(w, cx).rows(4).soft_wrap(true));
        let terms = cx.new(|cx| capped_input(w, cx, "Project name, internal identifier", 4096));
        for field in [&query, &title, &lab, &file_name, &terms] {
            cx.subscribe(field, |v, field, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let panel = &mut v.local.bio_panel;
                    if let Some(i) = &panel.inputs {
                        if field == i.query {
                            panel.disclosure = None;
                            panel.results = None;
                        } else if field == i.terms || field == i.file_name {
                            panel.stage = None;
                        }
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&text, |v, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                v.local.bio_panel.stage = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&note, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        self.local.bio_panel.inputs = Some(BioInputs {
            query,
            title,
            note,
            lab,
            file_name,
            text,
            terms,
            window: w.window_handle(),
        });
    }

    pub(super) fn run_bio_task<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&BioJob) -> BioResult<T> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T, String>, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.local.bio_slot.busy || !self.bio_active(cx) {
            return;
        }
        self.local.bio_slot.cancel();
        let service = self.service.clone();
        let posture = WorkPosture::from_session(self.session.read(cx));
        let dir = self.data_dir();
        self.local.bio_slot.busy = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.bio_slot.abort,
            Self::bio_token,
            move |cancelled| {
                let job = BioJob {
                    dir: dir.context("Profile data directory is unavailable.")?,
                    service,
                    posture,
                    cancelled,
                };
                job.check()?;
                work(&job)
            },
            move |view, result, cx| {
                view.local.bio_slot.finish();
                let result = result
                    .unwrap_or_else(|| Err(anyhow::anyhow!("Bio task interrupted. Try again.")));
                apply(view, result.map_err(|e| format!("{e:#}")), cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn with_science<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut ScienceController) -> BioResult<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        self.run_bio_task(
            move |job| {
                let mut ctrl = job.controller()?;
                job.check()?;
                work(&mut ctrl)
            },
            move |v, result, cx| match result {
                Ok(data) => done(v, data, cx),
                Err(e) => v.fail(e, cx),
            },
            cx,
        );
    }

    fn change_science<T>(
        &mut self,
        work: impl FnOnce(&ScienceController) -> Result<T, cloak_core::science::ScienceError>
        + Send
        + 'static,
        cx: &mut Cx,
    ) {
        self.with_science(
            move |ctrl| {
                work(ctrl)?;
                Ok(())
            },
            |v, (), cx| v.load_bio_state(cx),
            cx,
        );
    }

    fn bio_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
        cx: &mut Cx,
    ) -> Button {
        let token = self.bio_token(cx);
        let tab = self.local.bio_panel.tab;
        btn(
            id,
            label,
            kind,
            disabled || self.local.bio_slot.busy || token.is_none(),
            cx.listener(move |v, _, w, cx| {
                if !v.local.bio_slot.busy
                    && v.local.bio_panel.tab == tab
                    && v.bio_token(cx) == token
                    && v.bio_active(cx)
                {
                    action(v, w, cx);
                }
            }),
        )
    }

    fn bio_browser(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        url: String,
        cx: &mut Cx,
    ) -> Button {
        let allowed = WorkPosture::from_session(self.session.read(cx)).is_online()
            && self.local.bio.loaded().is_some_and(|ro| !ro.require_tor);
        self.bio_button(
            id,
            label,
            Btn::Ghost,
            !allowed,
            move |_, _, cx| cx.open_url(&url),
            cx,
        )
    }

    fn bio_navigate(&self, sub: LocalSubRoute, doc: Option<String>, w: &mut Window, cx: &mut App) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if doc.is_some() {
                    ws.stage_pending_notebook_target(doc, cx);
                }
                ws.navigate_with_return(
                    "Work → Bio & Molecule",
                    CloakDestination::Work {
                        sub: WorkSubRoute::Bio,
                        item_id: None,
                    },
                    CloakDestination::Local { sub },
                    w,
                    cx,
                );
            });
        }
    }

    fn select_bio_tab(&mut self, tab: BioTab, cx: &mut Cx) {
        if !self.bio_active(cx) || tab == self.local.bio_panel.tab {
            return;
        }
        self.local.bio_panel.clear_key(cx);
        self.local.bio_panel.confirm_delete = None;
        self.local.bio_panel.tab = tab;
        self.local.bio_viewer.cancel_in_flight();
        self.reset_scroll();
        cx.notify();
    }

    pub(super) fn render_bio_workbench(&self, s: &AppSession, cx: &mut Cx) -> Div {
        use BioTab::*;
        let panel = &self.local.bio_panel;
        let warn = format!(
            "{LEGAL_OWNERSHIP_WARNING} {MOLECULE_PRIVATE_ENCRYPTED_LABEL} (not zero-knowledge). \
             Unscanned files stay Local Confidential."
        );
        let mut top = col().child(banner(
            NoticeTone::SecurityOrange,
            RIGHTS_INTERPRETATION_NOT_COMPUTED,
            warn,
            cx,
        ));
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        if !s.locked && !preview {
            let tabs = [
                (Explore, "Explore"),
                (Research, "Research"),
                (Labs, "Labs"),
                (Funding, "Funding & IP"),
            ];
            top = top.child(choice_set(
                "bio-tab",
                &tabs,
                panel.tab,
                Self::select_bio_tab,
                cx,
            ));
        }
        if panel.tab == Explore || preview || s.locked {
            top = top.child(self.render_bio_molecule_viewer(s, cx));
        }
        if s.locked || preview || (self.local.bio_slot.busy && self.local.bio.loaded().is_none()) {
            let label = match (s.locked, preview) {
                (true, _) => "Unlock to load",
                (_, true) => "Load unavailable in preview",
                _ => "Loading workspace…",
            };
            return top.child(v_primary(
                "bio-load-btn",
                label,
                true,
                Self::load_bio_state,
                cx,
            ));
        }
        let Some(ro) = self.local.bio.loaded() else {
            return snapshot_prompt(
                top,
                &self.local.bio,
                ("bio", "Bio & Molecule local state error"),
                (
                    "Bio & Molecule workspace",
                    "Load local notebooks, labs, research and pending reviews.",
                ),
                (None, None),
                Self::load_bio_state,
                cx,
            );
        };
        if !WorkPosture::from_session(s).is_online() || ro.require_tor {
            top = top.child(quiet_value(
                "Browser links need direct network access. Local work stays available.",
                cx,
            ));
        }
        if panel.running.is_some() && panel.tab != Explore {
            top = top.child(self.runner_progress(cx));
        }
        match (panel.tab, &panel.inputs) {
            (Explore, _) => top.child(self.bio_explore(ro, cx)),
            (Research, Some(i)) => top.child(self.bio_research(ro, i, cx)),
            (Labs, Some(i)) => top.child(self.bio_labs(ro, i, cx)),
            (Funding, _) => top.child(self.bio_funding(&ro.snapshot, cx)),
            _ => top,
        }
    }

    fn bio_explore(&self, ro: &BioLocalReadout, cx: &mut Cx) -> Div {
        let data = &ro.snapshot;
        let gate = &data.network_gate;
        let network = if gate.allowed {
            pick(gate.via_tor, "Allowed via Tor", "Allowed")
        } else {
            "Local only"
        };
        let labs = data
            .labs
            .iter()
            .filter(|lab| lab.category == "localDraft")
            .count();
        let summary = format!(
            "{} · {} · {} · {} · {}",
            human_plural(labs, "local lab", "local labs"),
            human_plural(data.openlabs_drafts.len(), "draft", "drafts"),
            human_plural(
                data.cached_research.len(),
                "research note",
                "research notes"
            ),
            human_plural(ro.notebooks.len(), "notebook", "notebooks"),
            human_plural(data.operations.len(), "operation", "operations")
        );
        let refresh = self.bio_button(
            "bio-refresh-local",
            "Refresh Local",
            Btn::Ghost,
            false,
            |v, _, cx| v.load_bio_state(cx),
            cx,
        );
        let open = self.bio_button(
            "bio-local",
            "Open Local Notebooks",
            Btn::Ghost,
            false,
            |v, w, cx| v.bio_navigate(LocalSubRoute::Notebooks, None, w, cx),
            cx,
        );
        let rows = [
            kv_sub(
                "Science Network Gate",
                gate.reason
                    .as_deref()
                    .unwrap_or("Search uses the local OpenLabs catalog.")
                    .to_owned(),
                network,
                cx,
            ),
            kv_sub(
                "Contract evidence",
                "Read-only registry",
                format!(
                    "{} of {} LiveVerified",
                    count_contracts(EvidenceState::LiveVerified),
                    COMPILED_SCIENCE_CONTRACTS.len()
                ),
                cx,
            ),
            row_sub("Local workspace", summary, refresh, cx),
            row_sub(
                "marimo notebooks",
                pick(
                    ro.hub_config.configured,
                    "Hub configured",
                    "Local workspace",
                ),
                open,
                cx,
            ),
        ];
        let mut body = col()
            .child(grouped_rows("bio-workspace", rows, cx))
            .child(self.bio_runner(ro, cx));
        if let Some(p) = &self.local.bio_preview {
            body = body.child(
                card_box("bio-template-preview", cx)
                    .child(section_sub(
                        p.title.clone(),
                        format!(
                            "{} cells · {} bytes · {} · {}",
                            p.cell_count,
                            p.byte_len,
                            pick(p.wasm_compatible, "WebAssembly", "Native Python"),
                            p.wasm_note
                        ),
                        cx,
                    ))
                    .child(selectable_mono("bio-source", p.source_excerpt.clone(), cx)),
            );
        }
        let mut templates = Vec::new();
        for tpl in notebook_template_catalog() {
            if let Some(kind) = NotebookTemplateKind::parse(&tpl.id) {
                let preview = self.bio_button(
                    format!("bio-preview-tpl-{}", tpl.id),
                    "Preview",
                    Btn::Ghost,
                    false,
                    move |v, _, cx| v.preview_bio_template(kind, cx),
                    cx,
                );
                let stage = self.bio_button(
                    format!("bio-stage-tpl-{}", tpl.id),
                    "Stage Notebook",
                    Btn::Ghost,
                    false,
                    move |v, _, cx| v.stage_bio_template_notebook(kind, cx),
                    cx,
                );
                templates.push(row_sub(
                    tpl.title.clone(),
                    tpl.subtitle.clone(),
                    btn_pair(preview, stage),
                    cx,
                ));
            }
        }
        for doc in &ro.notebooks {
            let id = doc.document_id.clone();
            let open = self.bio_button(
                format!("bio-open-{id}"),
                "Open in Notebooks",
                Btn::Ghost,
                false,
                move |v, w, cx| v.bio_navigate(LocalSubRoute::Notebooks, Some(id.clone()), w, cx),
                cx,
            );
            templates.push(row_sub(doc.title.clone(), "Local notebook", open, cx));
        }
        body.child(grouped_rows("bio-templates", templates, cx))
    }
}

fn count_contracts(evidence: EvidenceState) -> usize {
    COMPILED_SCIENCE_CONTRACTS
        .iter()
        .filter(|entry| entry.evidence_state == evidence)
        .count()
}

fn scan_clean(preview: &DisclosurePreview) -> bool {
    let scan = &preview.leak_scan;
    scan.passed && !scan.binary_unscanned && scan.corpus_overlap_hits.is_empty()
}

fn scan_report(id: &str, preview: &DisclosurePreview, cx: &App) -> Div {
    let scan = &preview.leak_scan;
    let status = if scan.binary_unscanned {
        "Binary content could not be scanned. Keep this file local."
    } else if scan_clean(preview) {
        "No matches found. Review the contents before sharing."
    } else {
        "Remove flagged content and scan again."
    };
    let counts = format!(
        "{} bytes · {} secrets · {} personal details · {} private term matches",
        preview.byte_len,
        scan.secret_count,
        scan.pii_count,
        scan.private_term_hits.len()
    );
    let mut report = col()
        .child(quiet_value(status, cx))
        .child(quiet_value(counts, cx))
        .child(selectable_mono(
            format!("bio-sha-{id}"),
            format!("SHA-256  {}", preview.payload_sha256),
            cx,
        ));
    if !scan.private_term_hits.is_empty() {
        report = report.child(selectable_text(
            format!("bio-hits-{id}"),
            scan.private_term_hits.join(", "),
            cx,
        ));
    }
    if let Some(m) = &preview.metadata_scrubbed {
        let message = if let Some(warning) = &m.warning {
            warning.clone()
        } else if m.scrubbed {
            format!("Removed metadata · {}", m.removed_fields.join(", "))
        } else {
            format!("No metadata removed · {}", m.format)
        };
        report = report.child(quiet_value(message, cx));
    }
    report
}

fn field(label: &'static str, input: &Entity<InputState>, disabled: bool, cx: &App) -> Div {
    col()
        .gap_1()
        .child(quiet_value(label, cx))
        .child(Input::new(input).disabled(disabled))
}

impl WorkWorkbenchView {
    fn search_bio(&mut self, preview: bool, cx: &mut Cx) {
        let Some(i) = &self.local.bio_panel.inputs else {
            return;
        };
        let request = BioResearchRequest {
            question: i.query.read(cx).value().trim().to_owned(),
            query_kind: "papers".into(),
            raw_capability_override: None,
        };
        if preview {
            self.with_science(
                move |ctrl| {
                    let mut result = ctrl.preview_literature_research(&request)?;
                    Ok(serde_json::from_value(result["disclosurePreview"].take())?)
                },
                |v, result, _| v.local.bio_panel.disclosure = Some(result),
                cx,
            );
        } else {
            self.with_science(
                move |ctrl| {
                    validate_scientific_safety_request(&request)?;
                    Ok(ctrl.search_research(&request.question, 20)?)
                },
                |v, results, _| v.local.bio_panel.results = Some(results),
                cx,
            );
        }
    }

    fn save_bio_note(&mut self, draft: bool, cx: &mut Cx) {
        let Some(i) = &self.local.bio_panel.inputs else {
            return;
        };
        let title = i.title.read(cx).value().to_string();
        let body = i.note.read(cx).value().to_string();
        if draft {
            self.change_science(
                move |ctrl| ctrl.stage_openlabs_post(&title, &body, vec![], &[]),
                cx,
            );
        } else {
            self.change_science(
                move |ctrl| ctrl.save_research_note(&title, "papers", &body, vec![], None),
                cx,
            );
        }
    }

    fn bio_research(&self, ro: &BioLocalReadout, i: &BioInputs, cx: &mut Cx) -> Div {
        let data = &ro.snapshot;
        let panel = &self.local.bio_panel;
        let busy = self.local.bio_slot.busy;
        let empty = i.query.read(cx).value().trim().is_empty();
        let search = self.bio_button(
            "bio-search",
            "Search OpenLabs",
            Btn::Primary,
            empty,
            |v, _, cx| v.search_bio(false, cx),
            cx,
        );
        let preview = self.bio_button(
            "bio-disclose",
            "Preview Disclosure",
            Btn::Ghost,
            empty || !data.network_gate.allowed,
            |v, _, cx| v.search_bio(true, cx),
            cx,
        );
        let mut catalog = card_box("bio-catalog", cx)
            .child(section_sub(
                "OpenLabs",
                "Search the local literature and evidence catalog. No query is sent.",
                cx,
            ))
            .child(field("Literature query", &i.query, busy, cx))
            .child(btn_pair(search, preview));
        if !data.network_gate.allowed {
            catalog = catalog.child(quiet_value(
                "Disclosure preview needs science network access. See Explore for details.",
                cx,
            ));
        }
        if let Some(d) = &panel.disclosure {
            catalog = catalog
                .child(quiet_value(d.destination.clone(), cx))
                .child(selectable_text("bio-exact", d.exact_preview.clone(), cx))
                .child(scan_report("query", d, cx));
        }
        let projects = panel.results.as_ref().unwrap_or(&data.openlabs);
        if projects.is_empty() {
            catalog = catalog.child(quiet_value("No matching projects. Try another term.", cx));
        }
        for project in projects {
            let link = self.bio_browser(
                format!("bio-project-{}", project.project_id),
                "Open openlabs.bio",
                project.browser_url.clone(),
                cx,
            );
            let sub = format!(
                "{} · {} citations",
                project.hypothesis_summary, project.citation_count
            );
            catalog = catalog.child(row_sub(project.title.clone(), sub, link, cx));
        }

        let no_title = i.title.read(cx).value().trim().is_empty();
        let no_body = i.note.read(cx).value().trim().is_empty();
        let save = self.bio_button(
            "bio-save-note",
            "Save Local Note",
            Btn::Primary,
            no_title,
            |v, _, cx| v.save_bio_note(false, cx),
            cx,
        );
        let draft = self.bio_button(
            "bio-stage-post",
            "Stage OpenLabs Draft",
            Btn::Ghost,
            no_title || no_body,
            |v, _, cx| v.save_bio_note(true, cx),
            cx,
        );
        let mut notes = card_box("bio-notes", cx)
            .child(section_sub(
                "Local research notes",
                "Staging scans a separate copy with your configured private terms.",
                cx,
            ))
            .child(field("Question or title", &i.title, busy, cx))
            .child(quiet_value("Evidence synthesis", cx))
            .child(Textarea::new(&i.note).disabled(busy))
            .child(btn_pair(save, draft));
        for note in &data.cached_research {
            let id = note.research_id.clone();
            let confirm = panel.confirm_delete.as_ref() == Some(&id);
            let delete = self.bio_button(
                format!("bio-delete-{id}"),
                pick(confirm, "Delete Note", "Delete"),
                Btn::Ghost,
                false,
                move |v, _, cx| {
                    if confirm {
                        let key = id.clone();
                        v.local.bio_panel.confirm_delete = None;
                        v.change_science(move |ctrl| ctrl.delete_research_note(&key), cx);
                    } else {
                        v.local.bio_panel.confirm_delete = Some(id.clone());
                        cx.notify();
                    }
                },
                cx,
            );
            let mut actions = wrap_bar().child(delete);
            if confirm {
                actions = actions.child(self.bio_button(
                    "bio-keep-note",
                    "Keep Note",
                    Btn::Ghost,
                    false,
                    |v, _, cx| {
                        v.local.bio_panel.confirm_delete = None;
                        cx.notify();
                    },
                    cx,
                ));
            }
            notes = notes
                .child(row_sub(
                    note.question.clone(),
                    note.peer_review_status.clone(),
                    actions,
                    cx,
                ))
                .child(selectable_text(
                    format!("bio-note-{}", note.research_id),
                    note.synthesis_markdown.clone(),
                    cx,
                ));
        }
        let mut body = col().child(catalog).child(notes);
        for draft in &data.openlabs_drafts {
            let id = draft.draft_id.clone();
            let mut card = card_box(format!("bio-post-{id}"), cx)
                .child(section_sub(
                    draft.title.clone(),
                    "OpenLabs draft · Local copy",
                    cx,
                ))
                .child(scan_report(&id, &draft.disclosure, cx));
            if draft.ready_for_review && scan_clean(&draft.disclosure) {
                let queued = data.operations.iter().any(|op| {
                    op.stage_id.as_ref() == Some(&id)
                        && !matches!(op.phase, ScienceOpPhase::Cancelled | ScienceOpPhase::Failed)
                });
                let queue = self.bio_button(
                    format!("bio-propose-{id}"),
                    "Queue Review Op",
                    Btn::Ghost,
                    queued,
                    move |v, _, cx| {
                        let id = id.clone();
                        v.change_science(move |ctrl| ctrl.propose_openlabs_post(&id, None), cx);
                    },
                    cx,
                );
                card = card
                    .child(selectable_text(
                        format!("bio-draft-{}", draft.draft_id),
                        draft.body.clone(),
                        cx,
                    ))
                    .child(queue);
                if queued {
                    card = card.child(quiet_value("Review this draft in Funding & IP.", cx));
                }
            }
            body = body.child(card);
        }
        body
    }
}

fn check_path(path: &Path) -> BioResult<()> {
    reject_symlink_path(path)?;
    reject_windows_reparse_points(path, "Choose a file outside linked folders.")
        .map_err(anyhow::Error::msg)
}

fn regular_file(path: &Path) -> BioResult<()> {
    check_path(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Choose a regular file."
    );
    Ok(())
}

fn file_label(file: &cloak_core::science::LabFileEntry) -> &'static str {
    match file.visibility {
        FileVisibility::Public => MOLECULE_PUBLIC_LABEL,
        FileVisibility::PrivateEncryptedLocally if file.encrypted_locally => {
            MOLECULE_PRIVATE_ENCRYPTED_LABEL
        }
        FileVisibility::PrivateEncryptedLocally => MOLECULE_PRIVATE_UNENCRYPTED_LABEL,
        FileVisibility::LocalConfidential
            if file.encryption_label == MOLECULE_PRIVATE_UNENCRYPTED_LABEL =>
        {
            MOLECULE_PRIVATE_UNENCRYPTED_LABEL
        }
        FileVisibility::LocalConfidential => MOLECULE_LOCAL_CONFIDENTIAL_LABEL,
    }
}

impl WorkWorkbenchView {
    fn pick_bio_file(&mut self, sequence: bool, cx: &mut Cx) {
        if !self.bio_active(cx) || self.local.bio_slot.busy {
            return;
        }
        self.local.bio_slot.cancel();
        let prompt = pick(
            sequence,
            "Choose a local .a3m, .fasta or .fa file",
            "Choose a file to scan",
        );
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        };
        self.local.bio_slot.busy = spawn_path_picker(
            self,
            cx,
            &self.service,
            &self.local.bio_slot.abort,
            options,
            Self::bio_token,
            move |v, picked, cx| {
                v.local.bio_slot.finish();
                match picked {
                    Ok(Some(path)) => v.run_bio_task(
                        move |_| {
                            regular_file(&path)?;
                            if sequence {
                                check_sequence_extension(&path)?;
                            }
                            Ok(path)
                        },
                        move |v, result, cx| match result {
                            Ok(path) => {
                                let panel = &mut v.local.bio_panel;
                                if sequence {
                                    panel.sequence = Some(path);
                                    panel.output = None;
                                } else {
                                    panel.source = Some(path);
                                    panel.stage = None;
                                }
                            }
                            Err(e) => v.fail(e, cx),
                        },
                        cx,
                    ),
                    Ok(None) => {}
                    Err(()) => v.fail("Could not open the file picker. Try again.", cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn scan_bio_file(&mut self, lab: String, cx: &mut Cx) {
        let panel = &mut self.local.bio_panel;
        let Some(i) = &panel.inputs else { return };
        let source = panel.source.clone();
        let terms = Secret(i.terms.read(cx).text().to_string());
        let (name, inline, mime) = if let Some(path) = &source {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                return self.fail("Choose a file with a readable file name.", cx);
            };
            (name.to_owned(), None, "application/octet-stream")
        } else {
            (
                i.file_name.read(cx).value().trim().to_owned(),
                Some(Secret(i.text.read(cx).text().to_string())),
                "text/plain",
            )
        };
        panel.stage = None;
        self.with_science(
            move |ctrl| {
                if let Some(path) = &source {
                    regular_file(path)?;
                }
                ensure!(
                    !name.contains(['/', '\\']) && name != "." && name != "..",
                    "Use a file name without a folder."
                );
                for term in terms.0.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    ensure!(
                        term.chars().count() >= 3,
                        "Private terms need at least three characters."
                    );
                    ctrl.config.private_terms.push(term.to_owned());
                }
                Ok(ctrl.stage_upload(
                    &lab,
                    &name,
                    mime,
                    source.as_deref(),
                    inline.as_ref().map(|s| s.0.as_bytes()),
                    false,
                    &[],
                )?)
            },
            |v, stage, _| v.local.bio_panel.stage = Some(stage),
            cx,
        );
    }

    fn bio_labs(&self, ro: &BioLocalReadout, i: &BioInputs, cx: &mut Cx) -> Div {
        let panel = &self.local.bio_panel;
        let selected = panel.selected_lab(&ro.snapshot);
        let busy = self.local.bio_slot.busy;
        let mut choices = wrap_bar().gap_1();
        for lab in &ro.snapshot.labs {
            let id = lab.lab_id.clone();
            let selected = selected.is_some_and(|l| l.lab_id == id);
            let choose = cx.listener(move |v, _, _, cx| {
                if v.bio_active(cx) && !v.local.bio_slot.busy {
                    v.local.bio_panel.selected_lab_id = Some(id.clone());
                    v.local.bio_panel.stage = None;
                    cx.notify();
                }
            });
            choices = choices.child(
                choice_btn(
                    format!("bio-lab-{}", lab.lab_id),
                    lab.name.clone(),
                    selected,
                    choose,
                )
                .disabled(busy),
            );
        }
        let create = self.bio_button(
            "bio-new-lab",
            "Create Local Lab",
            Btn::Primary,
            i.lab.read(cx).value().trim().is_empty(),
            |v, _, cx| {
                let Some(i) = &v.local.bio_panel.inputs else {
                    return;
                };
                let name = i.lab.read(cx).value().to_string();
                v.with_science(
                    move |ctrl| {
                        Ok(ctrl.create_local_lab(&name, "Local confidential research workspace.")?)
                    },
                    |v, lab, cx| {
                        v.local.bio_panel.selected_lab_id = Some(lab.lab_id);
                        v.local.bio_panel.stage = None;
                        v.load_bio_state(cx);
                    },
                    cx,
                );
            },
            cx,
        );
        let mut labs = card_box("bio-labs", cx)
            .child(section_sub(
                "Molecule Labs",
                "Select a room to review its members and files.",
                cx,
            ))
            .child(choices)
            .child(row_sub(
                "New Local Lab",
                "Stored on this device",
                btn_pair(
                    div().w(px(180.)).child(Input::new(&i.lab).disabled(busy)),
                    create,
                ),
                cx,
            ));
        let Some(lab) = selected else {
            return col().child(labs);
        };
        labs = labs
            .child(section_sub(lab.name.clone(), lab.summary.clone(), cx))
            .child(quiet_value(
                format!(
                    "{:?} · Read-only contract. {}",
                    lab.evidence_state, lab.privacy_note
                ),
                cx,
            ));
        let mut rows = Vec::new();
        for member in ro.lab_roles.get(&lab.lab_id).into_iter().flatten() {
            let role = match member.role {
                MoleculeRole::Owner => "Human Owner",
                MoleculeRole::AgentContributor => "Agent Contributor",
                MoleculeRole::Contributor => "Contributor",
                MoleculeRole::Viewer => "Viewer",
            };
            rows.push(kv_sub(
                member.member_id.clone(),
                member.assigned_by.clone(),
                role,
                cx,
            ));
        }
        for file in ro.lab_files.get(&lab.lab_id).into_iter().flatten() {
            rows.push(kv_sub(
                file.path.clone(),
                file_label(file),
                format!("v{} · {} bytes", file.version, file.size_bytes),
                cx,
            ));
        }
        let body = col().child(labs).child(grouped_rows("bio-room", rows, cx));
        if lab.category != "localDraft" {
            return body.child(quiet_value(
                "Select a local lab to scan and stage files. Watched contracts are read-only.",
                cx,
            ));
        }
        let mut airlock = card_box("bio-airlock", cx)
            .child(section_sub(
                "IP X-Ray Airlock",
                "Scan a local copy before sharing. Staging does not upload the file.",
                cx,
            ))
            .child(self.bio_button(
                "bio-choose-scan",
                "Choose File to Scan…",
                Btn::Ghost,
                false,
                |v, _, cx| v.pick_bio_file(false, cx),
                cx,
            ));
        if let Some(path) = &panel.source {
            let clear = self.bio_button(
                "bio-use-paste",
                "Use Pasted Text",
                Btn::Ghost,
                false,
                |v, _, cx| {
                    v.local.bio_panel.source = None;
                    v.local.bio_panel.stage = None;
                    cx.notify();
                },
                cx,
            );
            airlock = airlock.child(row_sub(
                "Selected file",
                path.display().to_string(),
                clear,
                cx,
            ));
        } else {
            airlock = airlock
                .child(field("File name", &i.file_name, busy, cx))
                .child(quiet_value("Text to scan", cx))
                .child(Textarea::new(&i.text).disabled(busy));
        }
        let missing = panel.source.is_none()
            && (i.file_name.read(cx).value().trim().is_empty()
                || i.text.read(cx).value().trim().is_empty());
        let lab_id = lab.lab_id.clone();
        airlock = airlock
            .child(field(
                "Private terms for this scan · Separate with commas",
                &i.terms,
                busy,
                cx,
            ))
            .child(self.bio_button(
                "bio-scan",
                "Run IP X-Ray Scan & Stage",
                Btn::Primary,
                missing,
                move |v, _, cx| v.scan_bio_file(lab_id.clone(), cx),
                cx,
            ));
        if let Some(stage) = panel
            .stage
            .as_ref()
            .filter(|p| p.lab_id.as_ref() == Some(&lab.lab_id))
        {
            airlock = airlock
                .child(quiet_value(
                    format!("Frozen copy · {}", stage.file_name),
                    cx,
                ))
                .child(scan_report(&stage.stage_id, &stage.disclosure, cx));
            if stage.ready_for_review && scan_clean(&stage.disclosure) {
                let mut actions = wrap_bar();
                for (visibility, label) in [
                    ("localConfidential", "Queue Local Confidential Proposal"),
                    ("public", "Queue Public Proposal"),
                ] {
                    let (id, room) = (stage.stage_id.clone(), lab.lab_id.clone());
                    actions = actions.child(self.bio_button(
                        format!("bio-queue-{visibility}"),
                        label,
                        Btn::Ghost,
                        false,
                        move |v, _, cx| {
                            let (room, id) = (room.clone(), id.clone());
                            v.with_science(
                                move |ctrl| Ok(ctrl.propose_upload(&room, &id, visibility)?),
                                |v, _, cx| {
                                    v.local.bio_panel.stage = None;
                                    v.load_bio_state(cx);
                                },
                                cx,
                            );
                        },
                        cx,
                    ));
                }
                airlock = airlock.child(actions);
            }
        }
        let encrypted = btn(
            "bio-encrypted",
            "Private · Encrypted locally",
            Btn::Ghost,
            true,
            |_, _, _| {},
        );
        body.child(airlock.child(row_sub(
            "Encrypted cloud sync unavailable",
            "Cloak needs verified MoleculeEnvelope specifications before it can share encrypted files.",
            encrypted, cx,
        )))
    }
}

const MOLECULE_SITE: &str = "https://app.molecule.xyz";

impl WorkWorkbenchView {
    fn bio_funding(&self, data: &ScienceWorkspaceSnapshot, cx: &mut Cx) -> Div {
        use EvidenceState::*;
        let registry = [
            (LiveVerified, "Base USDC"),
            (Documented, "Legacy IP-NFT"),
            (SourceObserved, "Base Labs and BIOS x402"),
        ]
        .map(|(state, group)| {
            kv_sub(
                group,
                format!("{state:?}"),
                count_contracts(state).to_string(),
                cx,
            )
        });
        let mut body = col()
            .child(section_sub(
                "Contract evidence",
                "Read-only. Observed contracts still need confirmation from an official registry.",
                cx,
            ))
            .child(grouped_rows("bio-registry", registry, cx));
        let mut launches = Vec::new();
        for item in &data.launches {
            let id = item.launch_id.clone();
            let watch = self.bio_button(
                format!("bio-watch-{id}"),
                pick(item.watched, "Unwatch", "Watch"),
                Btn::Ghost,
                false,
                move |v, _, cx| {
                    let id = id.clone();
                    v.change_science(move |ctrl| ctrl.toggle_launch_watchlist(&id), cx);
                },
                cx,
            );
            let visit = self.bio_browser(
                format!("bio-visit-{}", item.launch_id),
                "Open in Browser",
                item.browser_url.clone(),
                cx,
            );
            launches.push(row_sub(
                item.name.clone(),
                format!("{} · {}", item.thesis_summary, item.funding_status),
                btn_pair(watch, visit),
                cx,
            ));
        }
        body = body
            .child(section_sub(
                "Bio Launchpad",
                "Watchlist changes stay on this device.",
                cx,
            ))
            .child(grouped_rows("bio-launches", launches, cx));
        let mut rights = card_box("bio-rights", cx).child(section_sub(
            "Tokenization",
            RIGHTS_INTERPRETATION_NOT_COMPUTED,
            cx,
        ));
        for item in &data.tokenization {
            let state = &item.onchain_state;
            rights = rights.child(kv_sub(
                item.title.clone(),
                state.observed_summary.clone(),
                format!("{:?}", state.evidence_state),
                cx,
            ));
        }
        if let Some(lab) = self.local.bio_panel.selected_lab(data) {
            let id = lab.lab_id.clone();
            let summary = format!("Review legal documents for {}", lab.name);
            let propose = self.bio_button(
                "bio-handoff",
                "Queue Browser Handoff Proposal",
                Btn::Ghost,
                false,
                move |v, _, cx| {
                    let (id, summary) = (id.clone(), summary.clone());
                    v.change_science(
                        move |ctrl| ctrl.propose_tokenization(&id, &summary, false, None),
                        cx,
                    );
                },
                cx,
            );
            rights = rights.child(row_sub(
                lab.name.clone(),
                "Change the room in Labs. No legal terms are accepted.",
                propose,
                cx,
            ));
        }
        let open = self.bio_browser(
            "bio-molecule",
            "Open app.molecule.xyz",
            MOLECULE_SITE.into(),
            cx,
        );
        body = body
            .child(rights.child(open))
            .child(self.bio_identities(data, cx))
            .child(section_sub(
                "Science operations",
                "Review the exact effect and file hash before approving.",
                cx,
            ));
        if data.operations.is_empty() {
            body = body.child(quiet_value("No operations queued.", cx));
        }
        for op in &data.operations {
            body = body.child(self.bio_operation(op, cx));
        }
        body
    }

    fn bio_identities(&self, data: &ScienceWorkspaceSnapshot, cx: &mut Cx) -> Div {
        let mut rows = Vec::new();
        for identity in &data.identities {
            let kind = identity.kind;
            let detail = format!(
                "{} · {} · {}",
                pick(identity.configured, "Configured", "Not configured"),
                pick(identity.isolated, "Isolated", "Shared"),
                pick(identity.agent_accessible, "Agent access", "No agent access")
            );
            let mut controls = wrap_bar();
            if identity.configurable_in_gui && kind.configurable_in_gui() {
                let editing = self
                    .local
                    .bio_panel
                    .key
                    .as_ref()
                    .is_some_and(|(k, _)| *k == kind);
                controls = controls.child(self.bio_button(
                    format!("bio-edit-{kind:?}"),
                    pick(editing, "Cancel", "Set Key"),
                    Btn::Ghost,
                    false,
                    move |v, w, cx| {
                        v.local.bio_panel.clear_key(cx);
                        if !editing {
                            let input =
                                cx.new(|cx| capped_input(w, cx, "Secret key", 4096).masked(true));
                            cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
                                .detach();
                            w.focus(&input.focus_handle(cx), cx);
                            v.local.bio_panel.key = Some((kind, input));
                        }
                        cx.notify();
                    },
                    cx,
                ));
                if identity.configured {
                    controls = controls.child(self.bio_button(
                        format!("bio-clear-{kind:?}"),
                        "Clear",
                        Btn::Ghost,
                        false,
                        move |v, _, cx| {
                            v.local.bio_panel.clear_key(cx);
                            v.change_science(move |ctrl| ctrl.clear_identity(kind), cx);
                        },
                        cx,
                    ));
                }
            }
            let label = if kind == ScienceIdentityKind::CloakUser {
                "Cloak user".to_owned()
            } else {
                identity.label.clone()
            };
            rows.push(row_sub(label, detail, controls, cx));
            if let Some((_, input)) = self
                .local
                .bio_panel
                .key
                .as_ref()
                .filter(|(k, _)| *k == kind)
            {
                let empty = input.read(cx).value().trim().is_empty();
                let save = self.bio_button(
                    "bio-save-key",
                    "Save Key",
                    Btn::Primary,
                    empty,
                    move |v, w, cx| {
                        let Some((current, input)) = v.local.bio_panel.key.take() else {
                            return;
                        };
                        let secret = Secret(input.read(cx).text().to_string());
                        input.update(cx, |s, cx| s.set_value("", w, cx));
                        if current == kind {
                            v.change_science(
                                move |ctrl| ctrl.configure_identity(kind, &secret.0),
                                cx,
                            );
                        }
                    },
                    cx,
                );
                rows.push(
                    col()
                        .child(field("Secret key", input, self.local.bio_slot.busy, cx))
                        .child(save)
                        .into_any_element(),
                );
            }
        }
        col()
            .child(section_sub(
                "Science identities",
                "Each credential has a separate purpose.",
                cx,
            ))
            .child(grouped_rows("bio-identities", rows, cx))
    }

    fn can_review_disclosure(&self, op: &ScienceOperation) -> bool {
        let Some(ro) = self.local.bio.loaded() else {
            return false;
        };
        match op.kind {
            ScienceOpKind::MoleculeStageUpload => {
                op.stage_id.as_ref().and_then(|id| ro.clean_uploads.get(id))
                    == Some(&op.payload_sha256)
                    && op.target_visibility.as_deref().is_some_and(|v| {
                        v.eq_ignore_ascii_case("localConfidential")
                            || v.eq_ignore_ascii_case("public")
                    })
            }
            ScienceOpKind::StageOpenLabsPost => ro.snapshot.openlabs_drafts.iter().any(|draft| {
                op.stage_id.as_ref() == Some(&draft.draft_id)
                    && draft.frozen_sha256 == op.payload_sha256
                    && draft.ready_for_review
                    && scan_clean(&draft.disclosure)
            }),
            _ => true,
        }
    }

    fn bio_operation(&self, op: &ScienceOperation, cx: &mut Cx) -> impl IntoElement {
        use ScienceOpPhase::*;
        let id = op.op_id;
        let proposer = op
            .proposed_by
            .as_deref()
            .unwrap_or_else(|| op.actor_identity.display_label());
        let detail = format!(
            "{:?} · Proposed by {proposer} · SHA-256 {}",
            op.phase,
            op.payload_sha256.chars().take(16).collect::<String>()
        );
        let mut card = card_box(format!("bio-op-{id}"), cx)
            .child(section_sub(op.summary.clone(), detail, cx))
            .child(selectable_text(
                format!("bio-effect-{id}"),
                op.exact_effect.clone(),
                cx,
            ));
        let mut actions = wrap_bar();
        if op.phase == Prepared {
            if op.privacy_profile == SciencePrivacyProfile::Legal {
                actions = actions.child(self.bio_browser(
                    format!("bio-legal-{id}"),
                    "Open app.molecule.xyz",
                    MOLECULE_SITE.into(),
                    cx,
                ));
            } else if !self.can_review_disclosure(op) {
                card = card.child(quiet_value(
                    "This copy has no matching clean scan. Stage it again before approval.",
                    cx,
                ));
            } else {
                let sha = op.payload_sha256.clone();
                actions = actions.child(self.bio_button(
                    format!("bio-apply-{id}"),
                    "Approve & Apply",
                    Btn::Primary,
                    false,
                    move |v, _, cx| {
                        let sha = sha.clone();
                        v.change_science(
                            move |ctrl| ctrl.approve_and_apply_op(id, &sha, true, false),
                            cx,
                        );
                    },
                    cx,
                ));
            }
        }
        if matches!(
            op.phase,
            ChallengeRequested | PaymentSigned | Dispatched | Reconciling
        ) {
            actions = actions.child(self.bio_button(
                format!("bio-reconcile-{id}"),
                "Reconcile",
                Btn::Ghost,
                false,
                move |v, _, cx| {
                    // The desktop has no remote receipt. Never guess completion or release a reservation.
                    v.change_science(
                        move |ctrl| ctrl.reconcile_op_with_ledger(id, None, None, false),
                        cx,
                    );
                },
                cx,
            ));
            card = card.child(quiet_value(
                "Reconciliation records an uncertain outcome until a receipt is available.",
                cx,
            ));
        }
        if !matches!(op.phase, Completed | Cancelled | Failed) {
            let in_flight = matches!(op.phase, PaymentSigned | Dispatched);
            actions = actions.child(self.bio_button(
                format!("bio-cancel-{id}"),
                "Cancel",
                Btn::Ghost,
                in_flight,
                move |v, _, cx| v.change_science(move |ctrl| ctrl.cancel_op_with_ledger(id), cx),
                cx,
            ));
            if in_flight {
                card = card.child(quiet_value(
                    "Reconcile this in-flight operation before cancelling.",
                    cx,
                ));
            }
        }
        card.child(actions)
    }
}

// The checked-out code and the large-file download must refer to the same revision.
const MODEL_URL: &str = "https://huggingface.co/bios-labs/BioEmu2-MLX";
const REVISION: &str = "798fe717fd5e7592d4fe4b2e6f77c6169927e73f";
const WEIGHTS: &str = "bioemu2-preview-float32.safetensors";
const WEIGHTS_SHA256: &str = "bdd559d0976546c78418940ccd02d4a87070573f761c3db62ee94008c28ca9d0";
const TOOL_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
const TOR_NEEDED: &str = "Start managed Tor before installing BioEmu2-MLX.";
const SANDBOX: &str = "/usr/bin/sandbox-exec";

fn apple_silicon() -> bool {
    PlatformCapabilities::current().is_macos() && cfg!(target_arch = "aarch64")
}

fn weights_url() -> String {
    format!("{MODEL_URL}/resolve/{REVISION}/{WEIGHTS}")
}

fn check_sequence_extension(path: &Path) -> BioResult<()> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "a3m" | "fasta" | "fa"),
        "Choose a local .a3m, .fasta or .fa file."
    );
    Ok(())
}

fn pack_path(dir: &Path) -> PathBuf {
    dir.join("packs/bioemu2-mlx")
}

fn owner_dir(path: &Path) -> BioResult<()> {
    check_path(path)?;
    make_owner_only_dir(path)?;
    Ok(())
}

fn tool(name: &str) -> Option<PathBuf> {
    let home_bin = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    std::env::split_paths(TOOL_PATH)
        .chain(home_bin)
        .filter_map(|dir| fs::canonicalize(dir.join(name)).ok())
        .find(|p| p.is_absolute() && p.is_file())
}

#[derive(Clone, Debug)]
pub(crate) struct RunnerProbe {
    git: Option<PathBuf>,
    uv: Option<PathBuf>,
    python: Option<PathBuf>,
    installed: bool,
    local_alignment: bool,
    problem: Option<String>,
}

impl RunnerProbe {
    fn read(dir: &Path) -> Self {
        let pack = pack_path(dir);
        let ready = Self::installed(&pack);
        Self {
            git: tool("git"),
            uv: tool("uv"),
            python: tool("python3"),
            installed: matches!(ready, Ok(true)),
            local_alignment: local_alignment_flag(&pack).is_ok_and(|flag| flag.is_some()),
            problem: ready.err().map(|e| e.to_string()),
        }
    }

    fn installed(pack: &Path) -> BioResult<bool> {
        for name in [
            "repo",
            ".venv",
            "repo/pyproject.toml",
            ".venv/pyvenv.cfg",
            ".venv/bin/python",
            ".venv/bin/python3",
            ".venv/bin/mdconvert",
            ".venv/bin/bioemu2-mlx",
            "source-revision",
            "local-alignment",
            "revision",
            "python",
        ] {
            check_path(&pack.join(name))?;
        }
        let weights = pack.join("repo").join(WEIGHTS);
        check_path(&weights)?;
        let revision =
            read_bounded_regular_file_if_present(&pack.join("revision"), 128, "BioEmu2 revision")?;
        Ok(revision.as_deref() == Some(REVISION.as_bytes())
            && weights.is_file()
            && pack.join("repo/pyproject.toml").is_file()
            && pack.join(".venv/pyvenv.cfg").is_file()
            && pack.join(".venv/bin/python").is_file()
            && pack.join(".venv/bin/mdconvert").is_file()
            && pack.join(".venv/bin/bioemu2-mlx").is_file())
    }

    fn install_blocker(&self, p: WorkPosture, tor: bool) -> Option<&str> {
        if let Some(error) = &self.problem {
            Some(error)
        } else if !p.links_allowed() {
            Some(
                "Installation needs network access. Turn off Offline and leave Local Only to download the pack.",
            )
        } else if tor && !p.tor_available {
            Some(TOR_NEEDED)
        } else if self.git.is_none() || (self.uv.is_none() && self.python.is_none()) {
            Some("Install Git and either uv or Python 3.12 or newer, then refresh Local.")
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunnerAction {
    Install,
    Sample,
}

struct Runner<'a> {
    job: &'a BioJob,
    progress: smol::channel::Sender<String>,
    home: &'a Path,
    proxy: Option<String>,
}

impl Runner<'_> {
    fn command(&self, program: &Path, offline: bool) -> BioResult<Command> {
        let mut cmd = if offline || self.proxy.is_some() {
            let mut profile = "(version 1)(allow default)(deny network*)".to_owned();
            if !offline {
                let proxy = self.proxy.as_deref().context(TOR_NEEDED)?;
                let port = proxy
                    .strip_prefix("socks5h://127.0.0.1:")
                    .and_then(|s| s.parse::<u16>().ok())
                    .filter(|p| *p != 0)
                    .context(TOR_NEEDED)?;
                profile.push_str(&format!(
                    "(allow network-outbound (remote ip \"127.0.0.1:{port}\"))"
                ));
            }
            let mut sandbox = Command::new(SANDBOX);
            sandbox.arg("-p").arg(profile).arg(program);
            sandbox
        } else {
            Command::new(program)
        };
        cmd.env_clear()
            .current_dir(self.home)
            .env("PATH", TOOL_PATH)
            .env("HOME", self.home)
            .env("TMPDIR", self.home)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .env("UV_NO_CONFIG", "1")
            .env("PIP_CONFIG_FILE", "/dev/null")
            .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if offline {
            cmd.env("HF_HUB_OFFLINE", "1")
                .env("BIOEMU2_MLX_NO_SERVER", "1")
                .env("UV_OFFLINE", "1")
                .env("PIP_NO_INDEX", "1");
        } else if let Some(proxy) = &self.proxy {
            for key in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                cmd.env(key, proxy);
            }
        }
        Ok(cmd)
    }

    fn run(&self, mut cmd: Command, phase: &str, download: Option<&Path>) -> BioResult<()> {
        self.job.check()?;
        let _ = self.progress.try_send(phase.to_owned());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        let mut child =
            spawn_managed_child(cmd).with_context(|| format!("Could not start {phase}"))?;
        let mut last_mb = 0;
        loop {
            let status = self
                .job
                .check()
                .and_then(|_| child.try_wait().map_err(Into::into));
            match status {
                Ok(Some(exit)) => {
                    ensure!(
                        exit.success(),
                        "{phase} stopped ({exit}). Check the runtime and try again."
                    );
                    return Ok(());
                }
                Ok(None) => {
                    if let Some(path) = download
                        && let Ok(meta) = fs::symlink_metadata(path)
                        && meta.len() / 1_000_000 != last_mb
                    {
                        last_mb = meta.len() / 1_000_000;
                        let _ = self.progress.try_send(format!("{phase} · {last_mb} MB"));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => {
                    // The Apple Silicon child owns a new process group. Kill helpers
                    // before reaping its leader, while its PID cannot be recycled.
                    #[cfg(unix)]
                    if let Ok(pid) = i32::try_from(child.id())
                        && pid > 1
                    {
                        unsafe extern "C" {
                            fn kill(pid: i32, signal: i32) -> i32;
                        }
                        // SAFETY: process_group(0) above makes this child's PID its group ID.
                        unsafe {
                            let _ = kill(-pid, 9);
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            }
        }
    }

    fn install(&self, pack: &Path, tools: &RunnerProbe) -> BioResult<()> {
        let git = tools
            .git
            .as_deref()
            .context("Install Git and refresh Local.")?;
        let repo = pack.join("repo");
        let venv = pack.join(".venv");
        let python = venv.join("bin/python");
        let weights = repo.join(WEIGHTS);
        let marker = pack.join("source-revision");
        check_path(&marker)?;
        if !repo.try_exists()? {
            let checkout = self.home.join("repo");
            let mut clone = self.command(git, false)?;
            clone
                .args(["clone", "--no-checkout", "--", MODEL_URL])
                .arg(&checkout);
            self.run(clone, "Downloading BioEmu2-MLX", None)?;
            let mut checkout_cmd = self.command(git, true)?;
            checkout_cmd.arg("-C").arg(&checkout).args([
                "-c",
                "core.symlinks=false",
                "checkout",
                "--detach",
                REVISION,
            ]);
            self.run(checkout_cmd, "Checking out the pinned release", None)?;
            self.job.check()?;
            regular_file(&checkout.join("pyproject.toml"))?;
            write_owner_only_atomically(&marker, REVISION.as_bytes())?;
            fs::rename(checkout, &repo)?;
        }
        let version =
            read_bounded_regular_file_if_present(&marker, 128, "BioEmu2 source revision")?;
        ensure!(
            version.as_deref() == Some(REVISION.as_bytes()),
            "The existing BioEmu2 folder has an unknown revision."
        );
        regular_file(&repo.join("pyproject.toml"))?;
        regular_file(&weights)?;
        self.job.check()?;
        self.job.check()?;
        owner_dir(&venv)?;
        check_path(&python)?;
        let mut create = if let Some(uv) = &tools.uv {
            let mut create = self.command(uv, false)?;
            create
                .env("UV_PYTHON_INSTALL_DIR", pack.join("python"))
                .args(["run", "--no-project", "--python", "3.12", "python"]);
            create
        } else {
            self.command(
                tools
                    .python
                    .as_deref()
                    .context("Install Python 3.12 or uv.")?,
                false,
            )?
        };
        create.args(["-I", "-m", "venv", "--copies"]).arg(&venv);
        self.run(create, "Creating the isolated Python environment", None)?;
        regular_file(&python)?;
        regular_file(&venv.join("pyvenv.cfg"))?;
        let mut install = if let Some(uv) = &tools.uv {
            let mut install = self.command(uv, false)?;
            install.args(["pip", "install", "--python"]).arg(&python);
            install
        } else {
            let mut install = self.command(&python, false)?;
            install.args(["-I", "-m", "pip", "install"]);
            install
        };
        install.args(["mdtraj", "-e"]).arg(&repo);
        self.run(install, "Installing BioEmu2-MLX and its dependencies", None)?;
        self.inspect_sampler(pack)?;
        self.job.check()?;
        if cloak_core::trust_bundle::sha256_file_hex(&weights)? != WEIGHTS_SHA256 {
            let tmp = self.home.join(WEIGHTS);
            let mut fetch = self.command(Path::new("/usr/bin/curl"), false)?;
            fetch
                .args([
                    "--disable",
                    "--fail",
                    "--location",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--output",
                ])
                .arg(&tmp)
                .arg(weights_url());
            self.run(fetch, "Downloading weights", Some(&tmp))?;
            regular_file(&tmp)?;
            let _ = self.progress.try_send("Verifying SHA-256…".into());
            ensure!(
                cloak_core::trust_bundle::sha256_file_hex(&tmp)? == WEIGHTS_SHA256,
                "The weight checksum did not match. Retry the download."
            );
            self.job.check()?;
            check_path(&weights)?;
            fs::rename(tmp, &weights)?;
        }
        self.job.check()?;
        write_owner_only_atomically(&pack.join("revision"), REVISION.as_bytes())?;
        Ok(())
    }
}

impl BioJob {
    fn run_pack(
        &self,
        action: RunnerAction,
        input: Option<PathBuf>,
        samples: u8,
        progress: smol::channel::Sender<String>,
    ) -> BioResult<Option<PathBuf>> {
        ensure!(
            apple_silicon() && !self.service.is_fixture_mode(),
            "This runner requires an Apple Silicon Mac."
        );
        let pack = pack_path(&self.dir);
        let tools = RunnerProbe::read(&self.dir);
        if let Some(error) = &tools.problem {
            bail!("{error}");
        }
        let requires_tor = self.posture.profile == SecurityProfile::AnonCloud
            || self.controller()?.config.require_tor;
        if action == RunnerAction::Install
            && let Some(reason) = tools.install_blocker(self.posture, requires_tor)
        {
            bail!("{reason}");
        }
        self.check()?;
        if action == RunnerAction::Install {
            owner_dir(&self.dir.join("packs"))?;
            owner_dir(&pack)?;
        } else {
            ensure!(tools.installed, "Install BioEmu2-MLX before sampling.");
        }
        // One installer or sampler per pack, including other windows and a still-reaping child.
        let lock = pack.join("runner.lock");
        check_path(&lock)?;
        let lock = open_verified_regular_file(&lock, FileAccess::Lock, "BioEmu2 runner")?
            .context("Cannot acquire the BioEmu2 runner lock.")?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("The local runner is busy. Wait a moment and retry."))?;
        self.check()?;
        let home = tempfile::tempdir_in(&pack)?;
        let resolver;
        let proxy = if action == RunnerAction::Install && requires_tor {
            resolver = TorSocksResolver::new(
                self.service
                    .discover_managed_tor_endpoint(self.posture.tor_available),
            );
            let handle = self.service.runtime_bridge().handle();
            let _entered = handle.enter();
            Some(
                resolver
                    .resolve_proxy_url(TOR_NEEDED)
                    .map_err(anyhow::Error::msg)?,
            )
        } else {
            None
        };
        let runner = Runner {
            job: self,
            progress,
            home: home.path(),
            proxy,
        };
        match action {
            RunnerAction::Install => {
                runner.install(&pack, &tools)?;
                Ok(None)
            }
            RunnerAction::Sample => {
                let file = input.context("Choose a local alignment or sequence file.")?;
                runner.sample(&pack, &file, samples).map(Some)
            }
        }
    }
}

impl WorkWorkbenchView {
    fn start_bio_runner(&mut self, action: RunnerAction, cx: &mut Cx) {
        if self.local.bio_slot.busy || !self.bio_active(cx) || !apple_silicon() {
            return;
        }
        let panel = &self.local.bio_panel;
        let samples = panel.samples.unwrap_or(10);
        let input = panel.sequence.clone();
        let (tx, rx) = smol::channel::unbounded();
        self.run_bio_task(
            move |job| job.run_pack(action, input, samples, tx),
            move |v, res, cx| {
                let panel = &mut v.local.bio_panel;
                panel.running = None;
                match res {
                    Ok(Some(path)) => {
                        panel.progress = Some("Sampling complete. Network stayed off.".into());
                        panel.output = Some(path);
                    }
                    Ok(None) => {
                        panel.progress =
                            Some("Installation complete. Model weights verified.".into());
                        v.load_bio_state(cx);
                    }
                    Err(error) => {
                        panel.retry = Some(action);
                        panel.progress = Some(error);
                    }
                }
            },
            cx,
        );
        if !self.local.bio_slot.busy {
            return;
        }
        let panel = &mut self.local.bio_panel;
        panel.retry = None;
        panel.running = Some(action);
        panel.progress = Some("Preparing the local runner…".into());
        let token = self.bio_token(cx);
        self.local.bio_slot.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(message) = rx.recv().await {
                let keep = weak.update(cx, |v, cx| {
                    if v.bio_token(cx) != token
                        || !v.bio_active(cx)
                        || v.local.bio_panel.running != Some(action)
                    {
                        return false;
                    }
                    v.local.bio_panel.progress = Some(message);
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn runner_progress(&self, cx: &mut Cx) -> Div {
        let panel = &self.local.bio_panel;
        let mut row = wrap_bar().gap_2();
        if let Some(message) = &panel.progress {
            row = row.child(quiet_value(message.clone(), cx));
        }
        let token = self.bio_token(cx);
        let label = match panel.running {
            Some(RunnerAction::Install) => "Cancel Install",
            Some(RunnerAction::Sample) => "Cancel Run",
            None => "Dismiss",
        };
        row.child(btn(
            "bio-stop",
            label,
            Btn::Ghost,
            false,
            cx.listener(move |v, _, _, cx| {
                if v.bio_token(cx) != token || !v.bio_active(cx) {
                    return;
                }
                if v.local.bio_panel.running.take().is_some() {
                    v.local.bio_slot.cancel();
                    v.local.bio_panel.progress = Some("Cancellation requested.".into());
                } else {
                    v.local.bio_panel.progress = None;
                }
                cx.notify();
            }),
        ))
    }

    fn open_bio_studio(&mut self, path: PathBuf, window: &mut Window, cx: &mut Cx) {
        let handle = window.window_handle();
        self.run_bio_task(
            move |job| {
                regular_file(&path)?;
                let mut notebooks = NotebookService::open_live(&job.dir)?;
                job.check()?;
                let doc = notebooks.create_from_template(NotebookTemplateKind::BioEmu2Mlx, None)?;
                job.check()?;
                notebooks.attach_file(
                    &doc.document_id,
                    &path,
                    "BioEmu2 samples",
                    true,
                    false,
                    false,
                )?;
                Ok(doc.document_id)
            },
            move |v, result, cx| match result {
                Ok(id) => {
                    let _ = cx.update_window(handle, |_, w, cx| {
                        v.bio_navigate(LocalSubRoute::Notebooks, Some(id), w, cx)
                    });
                }
                Err(e) => v.fail(e, cx),
            },
            cx,
        );
    }

    fn bio_runner(&self, ro: &BioLocalReadout, cx: &mut Cx) -> Div {
        let panel = &self.local.bio_panel;
        let Some(probe) = &ro.runner else {
            let models = self.bio_button(
                "bio-models",
                "Open Local Models",
                Btn::Ghost,
                false,
                |v, w, cx| v.bio_navigate(LocalSubRoute::Models, None, w, cx),
                cx,
            );
            let note = "BioEmu2-MLX requires Apple Silicon and Metal. Use the 3D viewer, marimo notebooks, \
                IP X-Ray, Molecule Labs and local GGUF models such as BioMistral 7B on this computer.";
            return col().child(grouped_rows(
                "bio-host",
                [row_sub("BioEmu2-MLX", note, models, cx)],
                cx,
            ));
        };
        let state = WorkPosture::from_session(self.session.read(cx));
        let tor = state.profile == SecurityProfile::AnonCloud || ro.require_tor;
        let mut card = card_box("bio-runner", cx).child(section_sub(
            "BioEmu2-MLX",
            "Local conformational sampling · Apple Silicon · Metal",
            cx,
        ));
        if panel.progress.is_some() {
            card = card.child(self.runner_progress(cx));
        }
        if !probe.installed {
            let reason = probe.install_blocker(state, tor);
            card = card.child(quiet_value(
                "Installation downloads the runtime, dependencies and about 2 GB of MIT-licensed weights. Sampling runs offline.", cx));
            for (id, url) in [
                ("bio-source-link", MODEL_URL.to_owned()),
                ("bio-weight-link", weights_url()),
            ] {
                let link = gpui_kit::component::link::Link::new(id)
                    .text_xs()
                    .child(url.clone());
                let token = self.bio_token(cx);
                let on_click = cx.listener(move |v, _, _, cx| {
                    if v.bio_token(cx) == token && v.bio_active(cx) {
                        if state.is_online() && !tor {
                            cx.open_url(&url);
                        } else {
                            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                            v.succeed("Copied the download URL.", cx);
                        }
                    }
                });
                card = card.child(link.on_click(on_click));
            }
            if let Some(reason) = reason {
                card = card.child(quiet_value(reason.to_owned(), cx));
            }
            if panel.running.is_none() {
                card = card.child(self.bio_button(
                    "bio-install",
                    pick(
                        panel.retry == Some(RunnerAction::Install),
                        "Retry Install",
                        "Install BioEmu2-MLX",
                    ),
                    Btn::Primary,
                    reason.is_some(),
                    |v, _, cx| v.start_bio_runner(RunnerAction::Install, cx),
                    cx,
                ));
            }
        } else if !probe.local_alignment {
            card = card.child(quiet_value(
                "This build has no local alignment option. Sampling is unavailable because remote sequence lookup is blocked.", cx));
        } else {
            let path = panel
                .sequence
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Choose an .a3m, .fasta or .fa file from this Mac.".into());
            let choose = self.bio_button(
                "bio-sequence",
                "Choose Sequence…",
                Btn::Ghost,
                false,
                |v, _, cx| v.pick_bio_file(true, cx),
                cx,
            );
            card = card.child(row_sub("Network off", path, choose, cx));
            let counts = [(5, "5"), (10, "10"), (20, "20"), (50, "50")];
            let samples = choice_set(
                "bio-sample-count",
                &counts,
                panel.samples.unwrap_or(10),
                |v, n, cx| {
                    if v.bio_active(cx) && !v.local.bio_slot.busy {
                        v.local.bio_panel.samples = Some(n);
                        cx.notify();
                    }
                },
                cx,
            );
            card = card.child(row_sub("Samples", "Saved as a local PDB file", samples, cx));
            if panel.running.is_none() {
                card = card.child(self.bio_button(
                    "bio-sample",
                    pick(
                        panel.retry == Some(RunnerAction::Sample),
                        "Retry Run",
                        "Run Sampling",
                    ),
                    Btn::Primary,
                    panel.sequence.is_none(),
                    |v, _, cx| v.start_bio_runner(RunnerAction::Sample, cx),
                    cx,
                ));
            }
            if let Some(pdb) = &panel.output {
                let path = pdb.clone();
                let load = self.bio_button(
                    "bio-show-pdb",
                    "Load in 3D Viewer",
                    Btn::Ghost,
                    false,
                    move |v, _, cx| v.load_bio_structure_path(path.clone(), cx),
                    cx,
                );
                let path = pdb.clone();
                let open = self.bio_button(
                    "bio-studio",
                    "Open BioEmu2 Studio Notebook",
                    Btn::Ghost,
                    false,
                    move |v, w, cx| v.open_bio_studio(path.clone(), w, cx),
                    cx,
                );
                card = card
                    .child(selectable_text("bio-output", pdb.display().to_string(), cx))
                    .child(btn_pair(load, open));
            }
        }
        col().child(card)
    }
}

// Only take the local-file path advertised by the installed command. Omitting
// the alignment lets upstream start a remote lookup, even for a single sequence.
const LOCAL_MSA_FLAGS: &[&str] = &["--msa", "--msa-file", "--msa-path", "--a3m"];

fn local_alignment_flag(pack: &Path) -> BioResult<Option<&'static str>> {
    let path = pack.join("local-alignment");
    check_path(&path)?;
    let flag = read_bounded_regular_file_if_present(&path, 48, "Local alignment option")?;
    Ok(LOCAL_MSA_FLAGS
        .iter()
        .copied()
        .find(|name| Some(name.as_bytes()) == flag.as_deref()))
}

impl Runner<'_> {
    fn inspect_sampler(&self, pack: &Path) -> BioResult<()> {
        let help = self.home.join("sample-help");
        let bin = pack.join(".venv/bin/bioemu2-mlx");
        regular_file(&bin)?;
        regular_file(&pack.join(".venv/bin/mdconvert"))?;
        let mut inspect = self.command(&bin, true)?;
        inspect
            .args(["sample", "--help"])
            .stdout(fs::File::create_new(&help)?);
        self.run(inspect, "Checking offline alignment support", None)?;
        let help = read_bounded_regular_file_if_present(&help, 256 * 1024, "Sampler options")?
            .unwrap_or_default();
        let options = std::str::from_utf8(&help)?;
        let flag = LOCAL_MSA_FLAGS.iter().copied().find(|name| {
            options
                .split_ascii_whitespace()
                .any(|word| word.trim_matches(['[', ']', ',']) == *name)
        });
        self.job.check()?;
        let flag = flag.context(
            "This sampler does not advertise local alignment input. Installation stopped before downloading weights.",
        )?;
        let path = pack.join("local-alignment");
        check_path(&path)?;
        write_owner_only_atomically(&path, flag.as_bytes())?;
        Ok(())
    }

    fn sample(&self, pack: &Path, file: &Path, count: u8) -> BioResult<PathBuf> {
        let flag = local_alignment_flag(pack)?
            .context("The installed sampler has no local alignment option.")?;
        check_sequence_extension(file)?;
        regular_file(file)?;
        let raw = read_bounded_regular_file_if_present(file, 16 * 1024 * 1024, "Alignment")?
            .context("The alignment file is no longer available.")?;
        let text = std::str::from_utf8(&raw).context("Choose a text alignment or FASTA file.")?;
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'));
        ensure!(
            lines.next().is_some_and(|header| header.starts_with('>')),
            "The file needs a FASTA header."
        );
        let query: String = lines.take_while(|line| !line.starts_with('>')).collect();
        ensure!(
            !query.is_empty() && query.bytes().all(|b| b.is_ascii_alphabetic()),
            "Choose a single ungapped protein query."
        );
        let alignment = self.home.join("input.a3m");
        self.job.check()?;
        write_owner_only_atomically(&alignment, &raw)?;
        let bin = pack.join(".venv/bin/bioemu2-mlx");
        regular_file(&bin)?;
        let _ = self.progress.try_send("Verifying local weights…".into());
        ensure!(
            cloak_core::trust_bundle::sha256_file_hex(&pack.join("repo").join(WEIGHTS))?
                == WEIGHTS_SHA256,
            "The local weights changed. Reinstall the pack before sampling."
        );
        let out = self.home.join("output");
        let mut cmd = self.command(&bin, true)?;
        cmd.arg("sample")
            .arg("--sequence")
            .arg(query.to_ascii_uppercase())
            .arg("--no-server")
            .arg(flag)
            .arg(alignment)
            .arg("--num-samples")
            .arg(count.to_string())
            .arg("--out")
            .arg(&out);
        self.run(cmd, "Sampling with network access off", None)?;
        let pdb = out.join("samples.pdb");
        check_path(&pdb)?;
        if !pdb.try_exists()? {
            let trajectory = out.join("samples.xtc");
            let topology = out.join("topology.cif");
            let convert = pack.join(".venv/bin/mdconvert");
            for path in [&trajectory, &topology, &convert] {
                regular_file(path)?;
            }
            let mut cmd = self.command(&convert, true)?;
            cmd.arg("-t")
                .arg(topology)
                .arg("-o")
                .arg(&pdb)
                .arg(trajectory);
            self.run(cmd, "Converting local samples to PDB", None)?;
        }
        regular_file(&pdb)?;
        let bytes = read_bounded_regular_file_if_present(&pdb, 16 * 1024 * 1024, "Sample PDB")?
            .context("The sampler did not produce a PDB file.")?;
        ensure!(
            bytes
                .split(|b| *b == b'\n')
                .any(|line| line.starts_with(b"ATOM  ")),
            "The sample has no readable atoms."
        );
        self.job.check()?;
        let runs = self.job.dir.join("science/bioemu2-runs");
        owner_dir(&runs)?;
        let run = runs.join(chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ").to_string());
        fs::create_dir(&run)?;
        let final_path = run.join("samples.pdb");
        check_path(&final_path)?;
        self.job.check()?;
        write_owner_only_atomically(&final_path, &bytes)?;
        Ok(final_path)
    }
}
