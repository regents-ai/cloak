//! Pure GPUI UI controller and rendering for Local Inference Engines & LoRA Studio.
//!
//! All loopback probing, `local-engines.json` persistence, MLX/Muse process management,
//! Python toolchain probing, JSONL dataset scanning, recipe export, and LoRA training child
//! execution live in `cloak_desktop_service::domains::local_runtime`.

#[path = "mlx_backend.rs"]
mod mlx_backend;
#[path = "muse_backend.rs"]
mod muse_backend;

use crate::spheres::local::content_tools::{bordered_alert_card, read_input_trimmed};
use crate::spheres::local::registry::{LocalPage, direct_downloads_allowed};
use crate::spheres::local::state::{
    LocalUiState, LocalWorkspaceGlobal, StudioToolTab, local_ui_entity,
};
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use cloak_core::local_ai_power::{AppleSiliconLoraPlan, estimate_apple_silicon_lora_plan};
use cloak_core::local_ai_wave2::LoraTrainingJob;
use cloak_core::local_models_studio::{ArtifactFormat, ArtifactProvenance, is_apple_silicon_host};
use cloak_core::models::detect_system_memory_gib;
use cloak_desktop_service::HealthProbeInfo;
use cloak_desktop_service::domains::local_runtime::engines::{
    AUTO_SCAN_MIN_INTERVAL, ActiveLoraRunHandle, ActiveScanHandle, DiscoveredLocalServer,
    EvidenceSource, GENERIC_SERVER, LocalEnginesConfig, LoraDatasetPreview, LoraFormValues,
    LoraRunEvent, LoraRunView, LoraRunnerKind, LoraToolchainReport, MAX_CUSTOM_ENDPOINTS,
    MAX_LOG_TAIL_LINES, NANOCODE_CACHE_NOTE, ValidatedLoraForm, discover_local_servers_blocking,
    evidence_source_label, expand_tilde, format_reproducible_lora_cli,
    load_engines_config_readonly, load_lora_jobs_readonly, looks_like_local_path,
    mutate_engines_config_locked, nanocode, parse_lora_form_values, prepare_and_spawn_lora_run,
    probe_lora_toolchain_blocking, save_lora_job_config, scan_lora_dataset,
    schema_incompatibility_reason, server_snapshot, update_lora_job_status, validate_path_token,
};
use cloak_desktop_service::domains::local_runtime::{
    ManagedProcessPollRef, canonicalize_loopback_to_numeric, server_base,
};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, InputCap,
    NoticeTone, PageHeader, ProgressRow, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{button::Button, input::InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const GIB: u64 = 1_073_741_824;

// ============================================================================
// Per-Window State Embedded in `LocalUiState` & BreakUI Preview Fixtures
// ============================================================================

#[derive(Default)]
pub(crate) struct LocalEnginesInputs {
    pub custom_endpoint: Option<Entity<InputState>>,
    pub lora_base_model: Option<Entity<InputState>>,
    pub lora_dataset_path: Option<Entity<InputState>>,
    pub lora_output_dir: Option<Entity<InputState>>,
    pub lora_rank: Option<Entity<InputState>>,
    pub lora_alpha: Option<Entity<InputState>>,
    pub lora_epochs: Option<Entity<InputState>>,
    pub lora_lr: Option<Entity<InputState>>,
}

#[derive(Clone, Copy)]
enum EnginePath {
    Model {
        title: &'static str,
        input: fn(&LocalEnginesState) -> Option<Entity<InputState>>,
        generation: fn(&LocalEnginesState) -> u64,
        busy: fn(&LocalEnginesState) -> bool,
    },
    Dataset(bool),
}

impl LocalEnginesInputs {
    pub(crate) fn init(window: &mut Window, cx: &mut App) -> Self {
        let mut inp = |ph: &'static str, init: &'static str, max: usize| {
            Some(cx.new(|cx| {
                let mut st = InputCap::capped_input(window, cx, ph, max);
                if !init.is_empty() {
                    st.set_value(init.to_owned(), window, cx);
                }
                st
            }))
        };
        Self {
            custom_endpoint: inp(
                "Custom loopback URL (e.g. http://127.0.0.1:8800 for oMLX)",
                "",
                512,
            ),
            lora_base_model: inp(
                "Local model folder or HF repo ID (e.g. mlx-community/Qwen3-4B-4bit)",
                "",
                4_096,
            ),
            lora_dataset_path: inp(
                "Path to scrubbed .jsonl file or folder containing train.jsonl...",
                "",
                4_096,
            ),
            lora_output_dir: inp(
                "Adapter output folder inside Cloak data dir",
                "adapters/lora-run-1",
                4_096,
            ),
            lora_rank: inp("4–128", "16", 32),
            lora_alpha: inp("1–512", "32", 32),
            lora_epochs: inp("1–20", "3", 32),
            lora_lr: inp("1e-6–1e-2", "2e-4", 32),
        }
    }
}

#[derive(Default)]
pub(crate) struct LocalEnginesState {
    pub inputs: LocalEnginesInputs,
    pub last_service_generation: u64,
    pub _workspace_sphere_sub: Option<Subscription>,
    pub scan_gen: u64,
    pub config_gen: u64,
    pub lora_probe_gen: u64,
    pub lora_dataset_gen: u64,
    pub lora_jobs_gen: u64,
    pub lora_run_gen: u64,
    pub scanning_servers: bool,
    pub active_scan: Option<ActiveScanHandle>,
    pub discovered_servers: Vec<DiscoveredLocalServer>,
    pub last_scan_label: Option<String>,
    pub last_scan_at: Option<Instant>,
    pub config_loaded: bool,
    pub config: LocalEnginesConfig,
    pub config_error: Option<String>,
    pub config_notice: Option<String>,
    pub mlx: mlx_backend::MlxBackendState,
    pub muse: muse_backend::MuseBackendState,
    pub lora_probing: bool,
    pub lora_probe_handle: Option<ActiveScanHandle>,
    pub lora_toolchain: LoraToolchainReport,
    pub lora_dataset_loading: bool,
    pub lora_dataset_preview: Option<LoraDatasetPreview>,
    pub lora_dataset_error: Option<String>,
    pub lora_jobs_loaded: bool,
    pub lora_jobs: Vec<LoraTrainingJob>,
    pub lora_jobs_error: Option<String>,
    pub lora_action_notice: Option<String>,
    pub lora_action_error: Option<String>,
    pub lora_run_handle: Option<ActiveLoraRunHandle>,
    pub lora_run: LoraRunView,
    pub lora_run_uses_remote_ref: bool,
}

impl LocalEnginesState {
    fn capture_run(&self, ui: &Entity<LocalUiState>, generation: fn(&Self) -> u64) -> EngineRun {
        EngineRun {
            ui: ui.downgrade(),
            generation,
            expected: generation(self),
        }
    }

    pub(crate) fn cancel_server_scan(&mut self) {
        if self.scanning_servers {
            self.last_scan_at = None;
        }
        self.scan_gen = self.scan_gen.saturating_add(1);
        self.active_scan = None;
        self.scanning_servers = false;
    }

    pub(crate) fn has_active_online_lora(&self) -> bool {
        self.lora_run_uses_remote_ref && (self.lora_run.running || self.lora_run_handle.is_some())
    }

    pub(crate) fn matching_dataset_preview(&self, raw: &str) -> Option<&LoraDatasetPreview> {
        let t = raw.trim();
        (!t.is_empty()).then(|| expand_tilde(t)).and_then(|p| {
            self.lora_dataset_preview
                .as_ref()
                .filter(|d| d.selected_path == p)
        })
    }

    fn selected_lora_dataset(&self, cx: &App) -> Option<&LoraDatasetPreview> {
        self.matching_dataset_preview(&read_input_trimmed(&self.inputs.lora_dataset_path, cx))
    }

    fn read_validated_lora_form(
        &self,
        cx: &App,
    ) -> (LoraFormValues, Result<ValidatedLoraForm, Vec<String>>) {
        let i = &self.inputs;
        let ds_raw = read_input_trimmed(&i.lora_dataset_path, cx);
        let mut errors = Vec::new();
        let values = parse_lora_form_values(
            &read_input_trimmed(&i.lora_rank, cx),
            &read_input_trimmed(&i.lora_alpha, cx),
            &read_input_trimmed(&i.lora_epochs, cx),
            &read_input_trimmed(&i.lora_lr, cx),
            self.matching_dataset_preview(&ds_raw).map(|p| p.row_count),
            &mut errors,
        );
        let mut tok = |lbl, raw: &str| {
            validate_path_token(lbl, raw).unwrap_or_else(|e| {
                errors.push(e);
                String::new()
            })
        };
        let base = tok("Base model", &read_input_trimmed(&i.lora_base_model, cx));
        let dataset = tok("Dataset path", &ds_raw);
        let out_dir = tok(
            "Output directory",
            &read_input_trimmed(&i.lora_output_dir, cx),
        );
        if !errors.is_empty() {
            return (values, Err(errors));
        }
        let is_local = looks_like_local_path(&base);
        let base_model = if is_local {
            expand_tilde(&base).to_string_lossy().into_owned()
        } else {
            base
        };
        (
            values,
            Ok(ValidatedLoraForm {
                base_model,
                is_local_model: is_local,
                dataset_path: expand_tilde(&dataset),
                output_dir_rel_or_abs: out_dir,
                values,
            }),
        )
    }

    pub(crate) fn cancel_online_lora(&mut self) {
        if self.has_active_online_lora() {
            self.stop_lora_run("Stopped LoRA run because privacy mode disallowed remote pulls.");
        }
    }

    fn finish_lora_run(&mut self, summary: String) {
        self.lora_run_handle = None;
        self.lora_run_uses_remote_ref = false;
        self.lora_run.running = false;
        self.lora_run.status_line = Some(summary);
    }

    fn stop_lora_run(&mut self, reason: &str) {
        self.lora_run_gen = self.lora_run_gen.saturating_add(1);
        self.lora_run_handle = None;
        self.lora_run_uses_remote_ref = false;
        if self.lora_run.running {
            self.lora_run.running = false;
            self.lora_run.status_line = Some(reason.into());
        }
    }

    pub(crate) fn on_enter_break_ui(&mut self) {
        if let Some(h) = &self.lora_run_handle {
            h.cancel_before_break_ui(self.lora_run.job_id.as_deref());
            self.lora_jobs.clear();
            self.lora_jobs_loaded = false;
        }
        self.cancel_all(false);
    }

    pub(crate) fn cancel_all(&mut self, locked: bool) {
        self.cancel_server_scan();
        self.config_gen = self.config_gen.saturating_add(1);
        self.lora_probe_gen = self.lora_probe_gen.saturating_add(1);
        self.lora_probe_handle = None;
        self.lora_probing = false;
        self.lora_dataset_gen = self.lora_dataset_gen.saturating_add(1);
        self.lora_dataset_loading = false;
        self.lora_jobs_gen = self.lora_jobs_gen.saturating_add(1);
        self.stop_lora_run(Format::pick(
            locked,
            "Stopped on session lock / system sleep.",
            "Stopped.",
        ));
        self.mlx.cancel_all();
        self.muse.cancel_all();
    }
}

fn break_ui_servers(mode: BreakUiMode) -> Vec<DiscoveredLocalServer> {
    let preview = |kind: &str, port, ctx: Option<u32>| {
        let mut s = server_snapshot(
            kind,
            format!("http://127.0.0.1:{port}"),
            Some("ready".into()),
            (None, vec!["External · Unverified".into()]),
            Vec::new(),
        );
        if ctx.is_some() {
            s.best_evidence = Some(EvidenceSource::ProviderDeclared);
            s.max_context_limit = ctx;
            s.capability_badges = vec!["chat".into(), "tools".into()];
        }
        s
    };
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => {
            let mut s = preview("Ollama", 11434, Some(32_768));
            s.models.push("qwen3:8b".into());
            vec![s]
        }
        BreakUiMode::WorstCase => {
            let mut studio = preview("LM Studio", 1234, Some(131_072));
            studio.models = vec![
                "organization-with-very-long-name/qwen3-vl-235b-a22b-ud-q3-k-xl-preview".into(),
                "nomic-embed-text-v1.5".into(),
            ];
            studio.capability_badges =
                ["chat", "embeddings", "structured_output", "tools", "vision"]
                    .map(str::to_owned)
                    .into();
            studio.server_version = Some("0.3.99".into());
            let mut mlx = preview("mlx-serve", 11234, None);
            mlx.health_status = Some("warming".into());
            mlx.server_version = Some("v26.11.0".into());
            mlx.caveat_badges.extend([
                "Warming model (HTTP 503)".into(),
                "Upgrade v26.11.0 to v26.12.4+".into(),
            ]);
            vec![studio, mlx]
        }
        BreakUiMode::Huge => (0..12)
            .map(|i| DiscoveredLocalServer {
                models: (0..4).map(|m| format!("preview-model-{i}-{m}")).collect(),
                ..preview(
                    Format::pick(i % 2 == 0, "Ollama", "oMLX"),
                    18_000 + i,
                    Some(65_536),
                )
            })
            .collect(),
    }
}

// ============================================================================
// 6. WorkspaceWindow Lifecycle, Triggers & Wave 1 UI Renderers
// ============================================================================

fn server_model_summary(srv: &DiscoveredLocalServer) -> String {
    if srv.kind == nanocode::KIND {
        return NANOCODE_CACHE_NOTE.into();
    }
    let n = srv.models.len();
    let mut s = Format::plural(n, "model", "models");
    if n == 0 {
        s.push_str(" loaded");
    }
    for (ix, m) in srv.models.iter().take(3).enumerate() {
        s.push_str(Format::pick(ix == 0, ": ", ", "));
        s.push_str(&Format::middle_truncate(m, 44));
    }
    if n > 3 {
        s.push_str(&format!(" (+{} more)", n - 3));
    }
    if let Some(src) = srv.best_evidence {
        s.push_str(&format!(" · {}", evidence_source_label(src)));
    }
    if let Some(limit) = srv.max_context_limit {
        s.push_str(&format!(" · max ctx {limit}"));
    }
    s
}

fn server_badges(srv: &DiscoveredLocalServer, cx: &App) -> Option<Div> {
    if srv.capability_badges.is_empty() && srv.caveat_badges.is_empty() {
        return None;
    }
    let caps = srv
        .capability_badges
        .iter()
        .map(|c| StatusPill::label(c.clone(), NoticeTone::InfoBlue, cx));
    let caveats = srv.caveat_badges.iter().map(|c| {
        let tone = if c.contains("RAM-Only") {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::SecurityOrange
        };
        StatusPill::label(c.clone(), tone, cx)
    });
    Some(UiSurface::bar().gap_1().children(caps).children(caveats))
}

struct EngineRun {
    ui: WeakEntity<LocalUiState>,
    generation: fn(&LocalEnginesState) -> u64,
    expected: u64,
}

impl EngineRun {
    fn active(&self, cx: &AsyncApp, active: impl FnOnce(&LocalEnginesState) -> bool) -> bool {
        self.ui
            .read_with(cx, |s, _| {
                (self.generation)(&s.engines) == self.expected && active(&s.engines)
            })
            .unwrap_or(false)
    }

    fn try_update(
        &self,
        cx: &mut AsyncApp,
        apply: impl FnOnce(&mut LocalEnginesState) -> Option<()>,
    ) -> bool {
        self.ui
            .update(cx, |s, cx| {
                if (self.generation)(&s.engines) != self.expected || apply(&mut s.engines).is_none()
                {
                    return false;
                }
                cx.notify();
                true
            })
            .unwrap_or(false)
    }

    fn update(&self, cx: &mut AsyncApp, apply: impl FnOnce(&mut LocalEnginesState)) {
        self.try_update(cx, |e| {
            apply(e);
            Some(())
        });
    }

    fn install(
        &self,
        window: &WeakEntity<WorkspaceWindow>,
        service_generation: u64,
        cancel: &AtomicBool,
        cx: &mut AsyncApp,
        attach: impl FnOnce(&mut LocalEnginesState) -> Option<()>,
    ) -> bool {
        window
            .read_with(cx, |t, cx| t.engine_session_current(service_generation, cx))
            .unwrap_or(false)
            && !cancel.load(Ordering::Acquire)
            && self.try_update(cx, attach)
    }
}

fn choice_kind(selected: bool) -> Btn {
    if selected { Btn::Primary } else { Btn::Ghost }
}

fn engine_notice(
    id: &'static str,
    tone: NoticeTone,
    title: &'static str,
    body: Option<String>,
    cx: &App,
) -> Option<AnyElement> {
    body.map(|msg| bordered_alert_card(Some(id), tone, title, format!("{id}-text"), msg, None, cx))
}

fn engine_notices(
    items: impl IntoIterator<Item = (&'static str, NoticeTone, &'static str, Option<String>)>,
    cx: &App,
) -> Vec<AnyElement> {
    items
        .into_iter()
        .filter_map(|(id, tone, title, body)| engine_notice(id, tone, title, body, cx))
        .collect()
}

fn render_lora_dataset_preview(p: &LoraDatasetPreview, cx: &App) -> Stateful<Div> {
    let cap = Format::pick(p.row_count_capped, "+", "");
    let bad = if p.invalid_lines > 0 {
        format!(" · {} invalid lines skipped", p.invalid_lines)
    } else {
        String::new()
    };
    let split = Format::pick(p.has_valid_split, " · valid.jsonl present", "");
    let excerpt = if p.excerpt_lines.is_empty() {
        "(no valid JSON object rows)".into()
    } else {
        p.excerpt_lines.join("\n")
    };
    let src = format!(
        "Source: {} ({})",
        Format::middle_truncate(&p.selected_path.display().to_string(), 64),
        Format::pick(
            p.is_directory,
            "directory → train.jsonl",
            "single JSONL file"
        )
    );
    UiSurface::titled_card(
        "lora-ds-preview-card",
        format!(
            "{} · {}{cap} {} · {}{split}{bad}",
            p.schema_label,
            p.row_count,
            Format::pick(p.row_count == 1, "row", "rows"),
            Format::bytes(p.file_bytes)
        ),
        Some(src.into()),
        None,
        cx,
    )
    .child(UiSurface::selectable_mono("lora-ds-excerpt", excerpt, cx))
}

fn render_lora_live_run(run: &LoraRunView, cx: &App) -> Stateful<Div> {
    let title = format!(
        "{} — {}",
        run.runner_label.unwrap_or("LoRA Runner"),
        run.status_line.as_deref().unwrap_or("Active")
    );
    let metric_line = run.latest_metric.as_ref().map(|m| {
        let mut p = vec![format!("Iter {}/{}", m.iter, run.total_iters)];
        for (v, lbl) in [(m.train_loss, "train loss"), (m.val_loss, "val loss")] {
            if let Some(x) = v.filter(|x| x.is_finite()) {
                p.push(format!("{lbl} {x:.4}"));
            }
        }
        if let Some(v) = m.tokens_per_sec.filter(|v| v.is_finite()) {
            p.push(format!("{v:.1} tok/s"));
        }
        if let Some(eta) = m.eta_seconds {
            p.push(format!("ETA {eta}s"));
        }
        p.join(" · ")
    });
    let logs = run.log_tail.iter().cloned().collect::<Vec<_>>().join("\n");
    let card = if let Some(m) = run.latest_metric.as_ref().filter(|_| run.total_iters > 0) {
        let frac = (m.iter as f32 / run.total_iters as f32).clamp(0.0, 1.0);
        let pr = ProgressRow::new(title, frac, format!("{}/{}", m.iter, run.total_iters));
        let pr = metric_line.into_iter().fold(pr, ProgressRow::subtitle);
        UiSurface::card("lora-live-run-card", cx).child(pr.render(cx))
    } else {
        UiSurface::titled_card(
            "lora-live-run-card",
            title,
            metric_line.map(Into::into),
            None,
            cx,
        )
    };
    card.when(!logs.is_empty(), |c| {
        c.child(UiSurface::inset_text(logs, false, cx))
    })
}

fn render_lora_job_rows(jobs: &[LoraTrainingJob], run: &LoraRunView, cx: &App) -> Vec<AnyElement> {
    if jobs.is_empty() {
        return Vec::new();
    }
    let head = UiSurface::quiet(
        format!(
            "Saved LoRA Jobs (lora-jobs.json · {})",
            Format::plural(jobs.len(), "record", "records")
        ),
        cx,
    )
    .into_any_element();
    std::iter::once(head)
        .chain(jobs.iter().take(10).enumerate().map(|(ix, job)| {
            let live = run.running && run.job_id.as_deref() == Some(job.job_id.as_str());
            let st = if job.status == "running" && !live {
                "running (prior session)"
            } else {
                job.status.as_str()
            };
            let short_id: String = job.job_id.chars().take(8).collect();
            div()
                .id(format!("lora-job-row-{ix}"))
                .child(Row::kv_sub(
                    format!(
                        "{short_id} · {}",
                        Format::middle_truncate(&job.spec.model_repo_or_path, 48)
                    ),
                    format!(
                        "r={} · {} iters · lr {:.1e} · out {}",
                        job.spec.lora_rank,
                        job.spec.iters,
                        job.spec.learning_rate,
                        Format::middle_truncate(&job.spec.adapter_out_dir, 48)
                    ),
                    st.to_owned(),
                    cx,
                ))
                .into_any_element()
        }))
        .collect()
}

type ManagedHealthHooks = (
    fn(&LocalEnginesState) -> bool,
    fn(&mut LocalEnginesState, HealthProbeInfo),
);

impl WorkspaceWindow {
    fn is_local_servers_visible(&self, cx: &App) -> bool {
        self.active_sphere == CloakSphere::Local
            && cx
                .try_global::<LocalWorkspaceGlobal>()
                .and_then(|g| g.windows.get(&self.window_id))
                .is_some_and(|e| e.read(cx).active_page == LocalPage::Engines)
    }

    async fn poll_managed_health_loop(
        weak: &WeakEntity<WorkspaceWindow>,
        poll: &ManagedProcessPollRef,
        port: u16,
        interval: Duration,
        run: &EngineRun,
        hooks: ManagedHealthHooks,
        cx: &mut AsyncApp,
    ) -> Option<String> {
        let (is_active, on_health) = hooks;
        loop {
            cx.background_executor().timer(interval).await;
            if poll.is_cancelled() || !run.active(cx, is_active) {
                return None;
            }
            let vis = weak
                .read_with(cx, |t, cx| t.is_local_servers_visible(cx))
                .unwrap_or(false);
            let p = poll.clone();
            let (exited, health) = cx
                .background_executor()
                .spawn(async move { p.poll_child_and_health(port, vis) })
                .await;
            if let Some(code) = exited {
                return Some(code);
            }
            if let Some(h) = health {
                run.update(cx, |e| on_health(e, h));
                let _ = weak.update(cx, |_, cx| cx.notify());
            }
        }
    }

    fn clear_approved_route_if_matching(
        &self,
        url: Option<String>,
        msg: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(url) = url else {
            return;
        };
        let matches = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .engines
            .config
            .approved_server_url
            .as_deref()
            == Some(url.as_str());
        if matches {
            self.mutate_engines_config_async(
                move |cfg| {
                    cfg.forget_approval(&url);
                    Ok(msg.into())
                },
                cx,
            );
        }
    }

    pub(crate) fn select_models_studio_tab(&mut self, tab: StudioToolTab, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        self.update_local_ui(cx, |s| s.studio_tab = tab);
        if tab == StudioToolTab::LoraSpeculative {
            self.maybe_probe_lora_studio(cx);
        }
    }

    pub(crate) fn maybe_auto_refresh_local_engines(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let need_cfg = !ui.engines.config_loaded;
        let scan_due = !ui.engines.scanning_servers
            && ui
                .engines
                .last_scan_at
                .is_none_or(|t| t.elapsed() >= AUTO_SCAN_MIN_INTERVAL);
        let (need_mlx, need_muse) = (ui.engines.mlx.needs_probe(), ui.engines.muse.needs_probe());
        if need_cfg {
            self.load_engines_config_async(cx);
        }
        if !self.service.is_fixture_mode() {
            if scan_due {
                self.trigger_loopback_server_scan(false, cx);
            }
            if need_mlx {
                self.trigger_mlx_detection(cx);
            }
            if need_muse {
                self.trigger_muse_detection(cx);
            }
        }
    }

    fn load_engines_config_async(&self, cx: &mut Context<Self>) {
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.config_gen,
            |s| {
                s.engines.config_error = None;
                s.engines.config_notice = None;
            },
            |dir| load_engines_config_readonly(&dir),
            |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok(cfg) => s.engines.config = cfg,
                    Err(e) => s.engines.config_error = Some(e),
                }
            },
            cx,
        );
    }

    fn mutate_engines_config_async(
        &self,
        mutate: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.mutate_engines_config_inner(mutate, false, cx);
    }

    fn mutate_engines_config_inner(
        &self,
        mutate: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String> + Send + 'static,
        rescan_after: bool,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let expected_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.engines.config_error = None;
            s.engines.config_notice = None;
            s.engines.config_gen = s.engines.config_gen.saturating_add(1);
            s.engines.config_gen
        });
        self.spawn_local_bg_guarded(
            (|s| &mut s.engines.config_gen, expected_gen),
            |sess| !sess.locked,
            move |dir| mutate_engines_config_locked(&dir, mutate),
            move |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok((cfg, note)) => {
                        s.engines.config = cfg;
                        s.engines.config_notice = Some(note);
                        if rescan_after {
                            s.engines.last_scan_at = None;
                        }
                        true
                    }
                    Err(e) => {
                        s.engines.config_error = Some(e);
                        false
                    }
                }
            },
            move |this, ok, cx| {
                if !ok || this.service.is_fixture_mode() {
                    return;
                }
                this.service.workspace_refresh_local_models_async();
                if rescan_after && this.is_local_servers_visible(cx) {
                    this.trigger_loopback_server_scan(true, cx);
                }
            },
            cx,
        );
    }

    fn engine_session_current(&self, generation: u64, cx: &App) -> bool {
        let live = self.session.read(cx);
        !live.locked && live.service_generation == generation && !self.is_any_break_ui_active(cx)
    }

    fn spawn_engine_probe<T: Send + 'static>(
        &self,
        service_gen: u64,
        cancel: Arc<AtomicBool>,
        run: EngineRun,
        work: impl FnOnce(&Path, &AtomicBool) -> T + Send + 'static,
        apply: impl FnOnce(&mut LocalEnginesState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let data_dir = self.service.data_dir();
        let cancel_bg = Arc::clone(&cancel);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(&data_dir, &cancel_bg) })
                .await;
            if cancel.load(Ordering::Acquire)
                || !weak
                    .read_with(cx, |t, cx| t.engine_session_current(service_gen, cx))
                    .unwrap_or(false)
            {
                return;
            }
            run.update(cx, |e| apply(e, result));
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn trigger_loopback_server_scan(&self, manual: bool, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            if manual {
                self.update_local_ui(cx, |s| {
                    s.engines.last_scan_label =
                        Some("Live port scanning is disabled in offline fixture mode.".into());
                });
            }
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        if !manual
            && ent
                .read(cx)
                .engines
                .last_scan_at
                .is_some_and(|t| t.elapsed() < AUTO_SCAN_MIN_INTERVAL)
        {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (run, eps, cfg_loaded) = ent.update(cx, |s, cx| {
            s.engines.scan_gen = s.engines.scan_gen.saturating_add(1);
            s.engines.active_scan = Some(ActiveScanHandle(Arc::clone(&cancel)));
            s.engines.scanning_servers = true;
            s.engines.last_scan_at = Some(Instant::now());
            cx.notify();
            (
                s.engines.capture_run(&ent, |e| e.scan_gen),
                s.engines.config.custom_endpoints.clone(),
                s.engines.config_loaded,
            )
        });
        self.spawn_engine_probe(
            sess.service_generation,
            cancel,
            run,
            move |dir, cancel| {
                let eps = if cfg_loaded && !manual {
                    eps
                } else {
                    load_engines_config_readonly(dir)
                        .map(|c| c.custom_endpoints)
                        .unwrap_or(eps)
                };
                let db = cloak_core::darkbloom_host::read_darkbloom_local_handoff_enabled(dir);
                discover_local_servers_blocking(&eps, db, cancel)
            },
            |e, (results, probed)| {
                e.scanning_servers = false;
                e.active_scan = None;
                let n = results.len();
                e.discovered_servers = results;
                let ts = chrono::Utc::now().format("%H:%M:%S UTC");
                e.last_scan_label = Some(format!(
                    "Checked {probed} loopback endpoints at {ts} ({n} responding)."
                ));
            },
            cx,
        );
    }

    pub(crate) fn maybe_probe_lora_studio(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let (need_jobs, need_probe) = {
            let e = &local_ui_entity(&self.window_id, cx).read(cx).engines;
            (
                !e.lora_jobs_loaded,
                !e.lora_toolchain.probed && !e.lora_probing,
            )
        };
        if need_jobs {
            self.load_lora_jobs_async(cx);
        }
        if need_probe && !self.service.is_fixture_mode() {
            self.trigger_lora_toolchain_probe(cx);
        }
    }

    fn load_lora_jobs_async(&self, cx: &mut Context<Self>) {
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_jobs_gen,
            |s| s.engines.lora_jobs_error = None,
            |dir| load_lora_jobs_readonly(&dir),
            |s, res, _| {
                s.engines.lora_jobs_loaded = true;
                match res {
                    Ok(jobs) => s.engines.lora_jobs = jobs,
                    Err(e) => s.engines.lora_jobs_error = Some(e),
                }
            },
            cx,
        );
    }

    fn trigger_lora_toolchain_probe(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            return self.update_local_ui(cx, |s| {
                s.engines.lora_action_notice =
                    Some("Host Python/Unsloth probing is disabled in offline fixture mode.".into());
            });
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let cancel = Arc::new(AtomicBool::new(false));
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_probe_gen = s.engines.lora_probe_gen.saturating_add(1);
            s.engines.lora_probe_handle = Some(ActiveScanHandle(Arc::clone(&cancel)));
            s.engines.lora_probing = true;
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_probe_gen)
        });
        self.spawn_engine_probe(
            sess.service_generation,
            cancel,
            run,
            probe_lora_toolchain_blocking,
            |e, rep| {
                e.lora_probing = false;
                e.lora_probe_handle = None;
                e.lora_toolchain = rep;
            },
            cx,
        );
    }

    fn pick_engine_path(&self, target: EnginePath, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let svc_gen = sess.service_generation;
        let ent = local_ui_entity(&self.window_id, cx);
        let e = &ent.read(cx).engines;
        let (title, dirs, run, input) = match target {
            EnginePath::Model {
                title,
                input,
                generation,
                ..
            } => (title, true, e.capture_run(&ent, generation), input(e)),
            EnginePath::Dataset(dirs) => (
                Format::pick(
                    dirs,
                    "Choose Dataset Folder (train.jsonl)",
                    "Choose Scrubbed JSONL Dataset File",
                ),
                dirs,
                e.capture_run(&ent, |e| e.lora_run_gen),
                e.inputs.lora_dataset_path.clone(),
            ),
        };
        let win_h = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !dirs,
            directories: dirs,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let ok = weak
                .read_with(cx, |t, cx| t.engine_session_current(svc_gen, cx))
                .unwrap_or(false)
                && run.active(cx, |e| match target {
                    EnginePath::Model { busy, .. } => !busy(e),
                    EnginePath::Dataset(_) => !e.lora_run.running,
                });
            if !ok {
                return;
            }
            let display = path.to_string_lossy().into_owned();
            let _ = win_h.update(cx, |_, w, cx| {
                if let Some(s) = input.as_ref() {
                    s.update(cx, |st, cx| st.set_value(display, w, cx));
                }
            });
            let _ = weak.update(cx, |t, cx| match target {
                EnginePath::Dataset(_) => t.inspect_lora_dataset_path(path, cx),
                _ => cx.notify(),
            });
        })
        .detach();
    }

    fn inspect_lora_dataset_path(&self, path: PathBuf, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_dataset_gen,
            |s| {
                s.engines.lora_dataset_loading = true;
                s.engines.lora_dataset_error = None;
            },
            move |_| scan_lora_dataset(&path, false),
            |s, res, _| {
                s.engines.lora_dataset_loading = false;
                match res {
                    Ok(prev) => s.engines.lora_dataset_preview = Some(prev),
                    Err(e) => {
                        s.engines.lora_dataset_preview = None;
                        s.engines.lora_dataset_error = Some(e);
                    }
                }
            },
            cx,
        );
    }

    fn lora_action_form(&self, cx: &mut Context<Self>) -> Option<ValidatedLoraForm> {
        match local_ui_entity(&self.window_id, cx)
            .read(cx)
            .engines
            .read_validated_lora_form(cx)
            .1
        {
            Ok(f) => Some(f),
            Err(errs) => {
                self.update_local_ui(cx, |s| s.engines.lora_action_error = Some(errs.join(" ")));
                None
            }
        }
    }

    fn save_lora_config_only(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(form) = self.lora_action_form(cx) else {
            return;
        };
        let e = &local_ui_entity(&self.window_id, cx).read(cx).engines;
        let schema = e
            .selected_lora_dataset(cx)
            .map_or("Uninspected JSONL", |p| p.schema_label);
        let runner = e
            .lora_toolchain
            .active_runner
            .map_or("config-only", LoraRunnerKind::label);
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_jobs_gen,
            |s| {
                s.engines.lora_action_error = None;
                s.engines.lora_action_notice = None;
            },
            move |dir| {
                let (_, recipe, _) = save_lora_job_config(&dir, &form, schema, runner, false)?;
                Ok::<_, String>((recipe, load_lora_jobs_readonly(&dir)?))
            },
            |s, res, _| match res {
                Ok((recipe, jobs)) => {
                    s.engines.lora_jobs = jobs;
                    s.engines.lora_jobs_loaded = true;
                    s.engines.lora_action_notice = Some(format!(
                        "Saved reproducible config & job record (not started): {}",
                        recipe.display()
                    ));
                }
                Err(e) => s.engines.lora_action_error = Some(e),
            },
            cx,
        );
    }

    fn start_lora_training_run(&self, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        if sess.locked || self.service.is_fixture_mode() || self.is_any_break_ui_active(cx) {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let (running, toolchain, schema) = {
            let e = &ent.read(cx).engines;
            (
                e.lora_run.running,
                e.lora_toolchain.clone(),
                e.selected_lora_dataset(cx).map(|p| p.schema_label),
            )
        };
        if running {
            return;
        }
        let set_err = |msg: &str, cx: &mut Context<Self>| {
            self.update_local_ui(cx, |s| s.engines.lora_action_error = Some(msg.into()));
        };
        let Some(runner) = toolchain.active_runner else {
            return set_err("Install Unsloth toolchain to run local fine-tuning.", cx);
        };
        let Some(form) = self.lora_action_form(cx) else {
            return;
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        if !form.is_local_model && !online_ok {
            return set_err(
                "Downloading a Hugging Face base model requires Private cloud \
                 (with Offline Session off). Select a local non-symlink model folder.",
                cx,
            );
        }
        if let Some(reason) = schema.and_then(|s| schema_incompatibility_reason(runner, s)) {
            return set_err(reason, cx);
        }
        let total_iters = form.values.computed_iters;
        let data_dir = self.service.data_dir();
        let (handle, cancel, suppress) = ActiveLoraRunHandle::pending(data_dir.clone());
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_run_gen = s.engines.lora_run_gen.saturating_add(1);
            s.engines.lora_action_error = None;
            s.engines.lora_action_notice = None;
            s.engines.lora_run_uses_remote_ref = !form.is_local_model;
            s.engines.lora_run = LoraRunView {
                running: true,
                runner_label: Some(runner.label()),
                total_iters,
                status_line: Some(format!("Starting {}…", runner.label())),
                ..LoraRunView::default()
            };
            s.engines.lora_run_handle = Some(handle);
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_run_gen)
        });
        let data_dir_done = data_dir.clone();
        let svc_gen = sess.service_generation;
        let offline_env = !online_ok || form.is_local_model;
        let cancel_bg = Arc::clone(&cancel);
        cx.spawn(async move |weak, cx| {
            let prep = cx
                .background_executor()
                .spawn(async move {
                    prepare_and_spawn_lora_run(
                        &data_dir,
                        &form,
                        runner,
                        &toolchain,
                        offline_env,
                        &cancel_bg,
                    )
                })
                .await;
            let spawned = match prep {
                Ok(p) => p,
                Err(err) => {
                    run.update(cx, |e| {
                        e.finish_lora_run("Failed to start.".into());
                        e.lora_action_error = Some(err);
                    });
                    let _ = weak.update(cx, |_, cx| cx.notify());
                    return;
                }
            };
            let (job_id, out_dir_str) = (
                spawned.job.job_id.clone(),
                spawned.job.spec.adapter_out_dir.clone(),
            );
            let mut spawned_opt = Some(spawned);
            let mut rx_opt = None;
            let accepted = run.install(&weak, svc_gen, &cancel, cx, |e| {
                let h = e.lora_run_handle.as_mut()?;
                let s = spawned_opt.take()?;
                rx_opt = Some(h.attach_and_stream(s, total_iters));
                e.lora_run.job_id = Some(job_id.clone());
                e.lora_run.status_line =
                    Some(format!("Running {} → {out_dir_str}", runner.label()));
                Some(())
            });
            if !accepted {
                // Dropping `spawned_opt` automatically kills the child process.
                drop(spawned_opt);
                if !suppress.load(Ordering::Acquire) {
                    cx.background_executor()
                        .spawn(async move {
                            update_lora_job_status(&data_dir_done, &job_id, "cancelled", None, true)
                        })
                        .await;
                }
                return;
            }
            let Some(rx) = rx_opt else {
                return;
            };
            let _ = weak.update(cx, |t, cx| t.load_lora_jobs_async(cx));
            loop {
                let (mut lines, mut metric, mut done, mut drained) = (Vec::new(), None, None, 0);
                let mut next = rx
                    .recv()
                    .await
                    .map_err(|_| smol::channel::TryRecvError::Closed);
                loop {
                    match next {
                        Ok(LoraRunEvent::Line(l)) => lines.push(l),
                        Ok(LoraRunEvent::Metric(pt)) => metric = Some(pt),
                        Ok(LoraRunEvent::Exited { code, status }) => {
                            done = Some(Some((code, status)));
                            break;
                        }
                        Err(smol::channel::TryRecvError::Closed) => {
                            done = Some(None);
                            break;
                        }
                        Err(smol::channel::TryRecvError::Empty) => break,
                    }
                    if drained >= 64 {
                        break;
                    }
                    drained += 1;
                    next = rx.try_recv();
                }
                let state_changed = (!lines.is_empty() || metric.is_some())
                    && run.try_update(cx, |e| {
                        e.lora_run.log_tail.extend(lines);
                        let over = e.lora_run.log_tail.len().saturating_sub(MAX_LOG_TAIL_LINES);
                        e.lora_run.log_tail.drain(..over);
                        if let Some(pt) = metric {
                            e.lora_run.latest_metric = Some(pt);
                        }
                        Some(())
                    });
                if let Some(exit) = done {
                    if let Some((code, status)) = exit {
                        let summary = match status {
                            "completed" => format!("Training completed → {out_dir_str}"),
                            "cancelled" => "Training cancelled.".into(),
                            _ => format!(
                                "Training exited with code {}.",
                                code.map_or_else(|| "unknown".into(), |c| c.to_string())
                            ),
                        };
                        run.update(cx, |e| e.finish_lora_run(summary));
                        let _ = weak.update(cx, |t, cx| {
                            if !t.session.read(cx).locked && !suppress.load(Ordering::Acquire) {
                                t.load_lora_jobs_async(cx);
                            }
                            cx.notify();
                        });
                    } else if run.try_update(cx, |e| {
                        e.lora_run
                            .running
                            .then(|| e.finish_lora_run("Training stream closed.".into()))
                    }) || state_changed
                    {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    }
                    break;
                }
                if !run.active(cx, |e| e.lora_run.running) {
                    break;
                }
                if state_changed {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
                if drained == 64 {
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                }
            }
        })
        .detach();
    }

    fn stop_lora_training_run(&self, cx: &mut Context<Self>) {
        let active_id = local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            let id = s.engines.lora_run.job_id.clone();
            s.engines.stop_lora_run("Training stopped by user.");
            cx.notify();
            id
        });
        if let Some(jid) = active_id
            && !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
        {
            self.bump_and_spawn_local_bg(
                true,
                |s| &mut s.engines.lora_jobs_gen,
                |_| {},
                move |dir| {
                    update_lora_job_status(&dir, &jid, "cancelled", None, true);
                    load_lora_jobs_readonly(&dir)
                },
                |s, res, _| {
                    if let Ok(jobs) = res {
                        s.engines.lora_jobs = jobs;
                    }
                },
                cx,
            );
        }
        cx.notify();
    }

    fn config_button(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        edit: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String> + Clone + Send + 'static,
        cx: &Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            label,
            kind,
            disabled,
            cx.listener(move |t, _, _, cx| t.mutate_engines_config_async(edit.clone(), cx)),
        )
    }

    fn path_button(
        id: &'static str,
        label: &'static str,
        target: EnginePath,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            label,
            Btn::Ghost,
            disabled,
            cx.listener(move |t, _, w, cx| t.pick_engine_path(target, w, cx)),
        )
    }

    fn model_quick_picks(
        prefix: &'static str,
        width: usize,
        picks: Vec<(String, String, u64)>,
        input: &Option<Entity<InputState>>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        (!picks.is_empty()).then(|| {
            UiSurface::bar()
                .gap_1()
                .children(picks.into_iter().enumerate().map(|(ix, (name, path, _))| {
                    let slot = input.clone();
                    Btn::of(
                        format!("{prefix}-{ix}"),
                        Format::middle_truncate(&name, width),
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |_, _, w, cx| {
                            if let Some(s) = slot.as_ref() {
                                s.update(cx, |st, cx| st.set_value(path.clone(), w, cx));
                            }
                        }),
                    )
                }))
        })
    }

    fn collect_mlx_model_picks(ui: &LocalUiState, mode: BreakUiMode) -> Vec<(String, String, u64)> {
        if mode != BreakUiMode::Normal {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        ui.studio_imported_models
            .iter()
            .filter(|m| m.format.eq_ignore_ascii_case("mlx"))
            .map(|m| (m.display_name.clone(), m.path.clone(), m.total_bytes))
            .chain(
                ui.studio_pinned_store
                    .artifacts
                    .iter()
                    .filter(|a| a.format == ArtifactFormat::MlxSnapshot)
                    .filter_map(|a| {
                        let p = a.local_dir.clone().or_else(|| match &a.provenance {
                            ArtifactProvenance::LocalFile { path } => Some(path.clone()),
                            _ => None,
                        })?;
                        Some((
                            a.display_name.clone(),
                            p,
                            a.resource_estimate.download_bytes_known.unwrap_or(0),
                        ))
                    }),
            )
            .filter(|(_, p, _)| !p.is_empty() && seen.insert(p.clone()))
            .take(6)
            .collect()
    }

    fn render_server_card(
        ix: usize,
        srv: &DiscoveredLocalServer,
        cfg: &LocalEnginesConfig,
        disabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let approved = cfg.approved_server_url.as_deref() == Some(srv.base_url.as_str())
            && cfg.approved_server_kind.as_deref() == Some(srv.kind.as_str());
        let ready = cloak_desktop_service::is_discovered_server_ready(
            &srv.models,
            srv.health_status.as_deref(),
        );
        let (tone, status) = match srv.health_status.as_deref() {
            Some("warming") => (NoticeTone::SecurityOrange, "Warming"),
            Some("loading") => (NoticeTone::SecurityOrange, "Loading"),
            Some("failed") => (NoticeTone::ErrorRed, "Startup failed"),
            Some("unavailable") => (NoticeTone::ErrorRed, "Unavailable"),
            _ if !ready => (NoticeTone::Neutral, "No models loaded"),
            _ => (NoticeTone::LiveGreen, "Responding on this device"),
        };
        let mut title = format!("{} · {}", srv.kind, srv.base_url);
        if let Some(v) = &srv.server_version {
            title.push_str(&format!(" · {v}"));
        }
        let (url, kind) = (srv.base_url.clone(), srv.kind.clone());
        let approve = Self::config_button(
            format!("loopback-srv-approve-{ix}"),
            Format::pick(approved, "Approved", "Approve Endpoint"),
            choice_kind(!approved && ready),
            approved || disabled || !ready,
            move |c| {
                let canon =
                    canonicalize_loopback_to_numeric(&url).ok_or("Refused non-loopback URL.")?;
                c.routing_enabled = false;
                c.approved_server_url = Some(canon);
                c.approved_server_kind = Some(kind.clone());
                Ok(format!("{kind} approved. Routing is paused."))
            },
            cx,
        );
        let right = UiSurface::row_wrap()
            .child(StatusPill::label(status, tone, cx))
            .child(approve)
            .children(
                cloak_ui_kit::IntegrationCard::find("local-inference-engines")
                    .map(|c| c.info_for(format!("server-info-{ix}"), srv.kind.clone())),
            )
            .into_any_element();
        UiSurface::titled_card(
            format!("loopback-srv-card-{ix}"),
            title,
            Some(server_model_summary(srv).into()),
            Some(right),
            cx,
        )
        .children(server_badges(srv, cx))
        .child(UiSurface::quiet(srv.locality_note.clone(), cx))
        .into_any_element()
    }

    fn add_custom_endpoint(&self, input: &Option<Entity<InputState>>, cx: &mut Context<Self>) {
        let raw = read_input_trimmed(input, cx);
        let Some(canon) = canonicalize_loopback_to_numeric(server_base(&raw)) else {
            return self.update_local_ui(cx, |s| {
                s.engines.config_notice = None;
                s.engines.config_error = Some(
                    "Refused non-loopback URL. Use plain http://127.0.0.1:<port> or http://[::1]:<port>."
                        .into(),
                );
            });
        };
        self.mutate_engines_config_inner(
            move |c| {
                if c.custom_endpoints.contains(&canon) {
                    return Ok(format!("{canon} is already saved."));
                }
                if c.custom_endpoints.len() >= MAX_CUSTOM_ENDPOINTS {
                    return Err(format!(
                        "Maximum of {MAX_CUSTOM_ENDPOINTS} custom endpoints reached."
                    ));
                }
                c.custom_endpoints.push(canon.clone());
                Ok(format!("Saved custom loopback endpoint {canon}."))
            },
            true,
            cx,
        );
    }

    pub(crate) fn render_local_engines_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let mode = self.break_ui_mode(cx);
        let live = (mode == BreakUiMode::Normal).then_some(&ui.engines);
        let has_live = live.is_some();
        let disabled = sess.locked || !has_live;
        let scanning = live.is_some_and(|s| s.scanning_servers);
        let scan_complete = !scanning && live.is_some_and(|s| s.last_scan_at.is_some());
        let (servers, last_scan) = match live {
            Some(s) => (
                s.discovered_servers.clone(),
                s.last_scan_label
                    .as_deref()
                    .unwrap_or("Refresh to find a local server.")
                    .to_owned(),
            ),
            None => (
                break_ui_servers(mode),
                format!("Preview mode ({}) — live ports not probed.", mode.label()),
            ),
        };
        let nanocode_server = servers.iter().find(|s| s.kind == nanocode::KIND);
        let cfg = live.map(|s| s.config.clone()).unwrap_or_default();
        let cfg_err = live.and_then(|s| s.config_error.clone());
        let cfg_notice = live.and_then(|s| s.config_notice.clone());
        let custom_inp = ui.engines.inputs.custom_endpoint.clone();
        let profile_note = "Cloak connects on this device. Other apps may forward requests.";
        let nanocode_approved = cfg.approved_server_kind.as_deref() == Some(nanocode::KIND)
            && cfg.approved_server_url.is_some();
        let show_command =
            is_apple_silicon_host() && has_live && !fixture && nanocode_server.is_none();
        let copy_command = |cx: &mut Context<Self>| {
            CopySecretButton::view_plain(
                "nanocode-offline-copy",
                "Copy Command",
                "nanocode --model offline".into(),
                disabled,
                |t, cx| {
                    t.update_local_ui(cx, |s| {
                        s.engines.config_notice = Some("Copied nanocode --model offline".into());
                    })
                },
                cx,
            )
        };
        let server_items: Vec<AnyElement> = if servers.is_empty() && !scanning && !nanocode_approved
        {
            vec![
                EmptyState::new(
                    "local-servers-empty",
                    "No local inference servers detected",
                    "Start a server on this device, then refresh. Add its address below if it uses a different port.",
                )
                .render(cx)
                .into_any_element(),
            ]
        } else {
            servers
                .iter()
                .enumerate()
                .map(|(ix, srv)| Self::render_server_card(ix, srv, &cfg, disabled, cx))
                .collect()
        };
        let custom_c = custom_inp.clone();
        let custom_row = UiSurface::col()
            .child(UiSurface::input_bar(
                "local-engines-custom-input",
                custom_inp.as_ref(),
                Btn::view(
                    "local-engines-custom-add",
                    "Add Endpoint",
                    Btn::Ghost,
                    disabled,
                    move |t, cx| t.add_custom_endpoint(&custom_c, cx),
                    cx,
                ),
            ))
            .when(!cfg.custom_endpoints.is_empty(), |el| {
                el.child(UiSurface::bar().gap_1().children(
                    cfg.custom_endpoints.iter().enumerate().map(|(ix, ep)| {
                        let target = ep.clone();
                        Btn::of(
                            format!("local-engines-custom-rm-{ix}"),
                            format!("{ep} ×"),
                            Btn::Ghost,
                            disabled,
                            cx.listener(move |t, _, _, cx| {
                                let target = target.clone();
                                t.mutate_engines_config_inner(
                                    move |c| {
                                        c.custom_endpoints.retain(|u| u != &target);
                                        c.forget_approval(&target);
                                        Ok(format!("Removed {target}."))
                                    },
                                    true,
                                    cx,
                                );
                            }),
                        )
                    }),
                ))
            });

        let notices = engine_notices(
            [
                (
                    "local-engines-cfg-err",
                    NoticeTone::ErrorRed,
                    "Local server settings",
                    cfg_err,
                ),
                (
                    "local-engines-cfg-notice",
                    NoticeTone::Neutral,
                    "Local server",
                    cfg_notice,
                ),
            ],
            cx,
        );
        let header = PageHeader::new("Engines")
            .subtitle("Start a managed engine or connect a loopback server on this device.")
            .render(cx);
        FormPageBuilder::new("studio-local-engines-root")
            .gap(8.0)
            .standalone(header, cx)
            .bare_section("studio-local-servers-group", cx)
            .view_action(
                "Local Inference Servers",
                format!("{profile_note} {last_scan}"),
                (
                    "local-servers-scan-btn",
                    Format::pick(scanning, "Scanning…", "Refresh Servers"),
                    Btn::Primary,
                    scanning || disabled,
                ),
                |t, cx| {
                    t.load_engines_config_async(cx);
                    t.trigger_loopback_server_scan(true, cx);
                },
                cx,
            )
            .rows(notices)
            .when(fixture && has_live, |f| {
                f.row(UiSurface::quiet(
                    "Offline fixture mode active — live host port probing is skipped.",
                    cx,
                ))
            })
            .when_some(cfg.approved_server_url.clone(), |f, approved| {
                let on = cfg.routing_enabled;
                let target = approved.clone();
                let kind = cfg.approved_server_kind.clone();
                let stopped = cloak_desktop_service::ManagedLoopbackEndpoint::route_stopped(
                    kind.as_deref(),
                    &approved,
                    self.service.managed_mlx_endpoint().as_ref(),
                );
                let missing = nanocode_approved
                    && scan_complete
                    && nanocode_server.is_none_or(|s| s.base_url != approved);
                let state = match (on, sess.offline_session_enforced) {
                    _ if missing => "Unavailable",
                    _ if stopped => "Stopped",
                    (false, _) => "Paused",
                    (true, true) => "Paused during Offline Session",
                    (true, false) => "Enabled",
                };
                let kind_lbl = cfg
                    .approved_server_kind
                    .as_deref()
                    .unwrap_or(GENERIC_SERVER);
                let toggle = (!stopped && (!missing || on)).then(|| {
                    Self::config_button(
                        "local-engines-routing-toggle",
                        Format::pick(
                            on,
                            "Pause",
                            if sess.offline_session_enforced {
                                "Use When Online"
                            } else {
                                "Use in Chat"
                            },
                        ),
                        choice_kind(!on),
                        disabled,
                        move |c| {
                            if c.approved_server_url.as_deref() != Some(&target)
                                || c.approved_server_kind != kind
                            {
                                return Ok("Server changed. Review the current choice.".into());
                            }
                            c.routing_enabled = !on;
                            Ok(Format::pick(
                                on,
                                "Server preference paused.",
                                "Server preference saved.",
                            )
                            .into())
                        },
                        cx,
                    )
                });
                f.sub(
                    format!("{kind_lbl} · {state}"),
                    if missing && nanocode_server.is_some() {
                        "Nanocode moved. Approve its new address below.".into()
                    } else if missing {
                        "Start Nanocode if needed, then refresh.".into()
                    } else if stopped {
                        "Start the engine below, then choose Use in Local Chat.".into()
                    } else if kind_lbl == nanocode::KIND {
                        if sess.offline_session_enforced {
                            "External servers are paused during Offline Session.".into()
                        } else if on {
                            "Choose Nanocode Offline in Quill.".into()
                        } else {
                            "Choose Use in Chat to make Nanocode available in Quill.".into()
                        }
                    } else {
                        format!(
                            "{approved} · For external chat or when no built-in model is selected."
                        )
                    },
                    UiSurface::row_wrap()
                        .when(missing && show_command, |r| r.child(copy_command(cx)))
                        .children(toggle)
                        .child(Self::config_button(
                            "local-engines-clear-approved",
                            "Forget",
                            Btn::Ghost,
                            disabled,
                            move |c| {
                                Ok(Format::pick(
                                    c.forget_approval(&approved),
                                    "Server approval removed.",
                                    "Server changed. Review the current choice.",
                                )
                                .into())
                            },
                            cx,
                        )),
                    cx,
                )
            })
            .rows(server_items)
            .when(
                show_command && !nanocode_approved,
                |f| f.sub(
                    nanocode::KIND,
                    "Run in Terminal, then refresh. Requires Nanocode’s offline engine and a 33 GB model download.",
                    copy_command(cx),
                    cx,
                ),
            )
            .row(custom_row)
            .standalone(
                self.render_managed_mlx_section(sess.locked, fixture, mode, cx),
                cx,
            )
            .standalone(
                self.render_managed_muse_section(sess.locked, fixture, mode, cx),
                cx,
            )
            .finish(cx)
            .into_any_element()
    }

    pub(crate) fn render_lora_studio_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let mode = self.break_ui_mode(cx);
        let live = (mode == BreakUiMode::Normal).then_some(&ui.engines);
        let disabled = sess.locked || live.is_none();
        let probing = live.is_some_and(|s| s.lora_probing);
        let toolchain = live.map_or_else(
            || LoraToolchainReport {
                probed: true,
                ram_gib: 32,
                summary: format!(
                    "Preview mode ({}) — host toolchain probing and disk access disabled.",
                    mode.label()
                ),
                ..Default::default()
            },
            |s| s.lora_toolchain.clone(),
        );
        let ds_loading = live.is_some_and(|s| s.lora_dataset_loading);
        let ds_preview = live.and_then(|s| s.selected_lora_dataset(cx)).cloned();
        let ds_err_msg = live.and_then(|s| s.lora_dataset_error.clone());
        let jobs = live.map_or_else(Vec::new, |s| s.lora_jobs.clone());
        let jobs_err_msg = live.and_then(|s| s.lora_jobs_error.clone());
        let action_err = live.and_then(|s| s.lora_action_error.clone());
        let action_notice = live.and_then(|s| s.lora_action_notice.clone());
        let run = live.map(|s| s.lora_run.clone()).unwrap_or_default();
        let inp = &ui.engines.inputs;
        let (base_inp, ds_inp, out_inp) = (
            inp.lora_base_model.clone(),
            inp.lora_dataset_path.clone(),
            inp.lora_output_dir.clone(),
        );
        let fields = [
            ("lora-rank-in", "Rank (4–128)", inp.lora_rank.clone()),
            ("lora-alpha-in", "Alpha (1–512)", inp.lora_alpha.clone()),
            ("lora-epochs-in", "Epochs (1–20)", inp.lora_epochs.clone()),
            ("lora-lr-in", "LR (1e-6–1e-2)", inp.lora_lr.clone()),
        ];
        let local_picks = Self::collect_mlx_model_picks(ui, mode);
        let (vals, form_res) = ui.engines.read_validated_lora_form(cx);
        let form_errors = form_res.as_ref().err().cloned().unwrap_or_default();
        let sel_base = read_input_trimmed(&base_inp, cx);
        let sel_bytes = local_picks
            .iter()
            .find(|(_, p, _)| p == &sel_base)
            .map(|(_, _, b)| *b)
            .filter(|&b| b > 0);
        let ram = if toolchain.ram_gib > 0 {
            toolchain.ram_gib
        } else {
            detect_system_memory_gib()
                .unwrap_or(16)
                .min(u32::MAX as u64) as u32
        };
        let fit: AppleSiliconLoraPlan = estimate_apple_silicon_lora_plan(
            sel_bytes.unwrap_or(4 * GIB),
            4096,
            (ram as u64).saturating_mul(GIB),
            0,
            vals.rank,
            1,
            4,
        );
        let (tc_badge, tc_tone) = if toolchain.active_runner.is_some() {
            ("Toolchain ready", NoticeTone::LiveGreen)
        } else if toolchain.probed {
            ("Not installed", NoticeTone::SecurityOrange)
        } else {
            ("Not checked", NoticeTone::Neutral)
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let remote_blocked = form_res
            .as_ref()
            .is_ok_and(|f| !f.is_local_model && !online_ok);
        let schema_incompat = toolchain.active_runner.and_then(|r| {
            ds_preview
                .as_ref()
                .and_then(|p| schema_incompatibility_reason(r, p.schema_label))
        });
        let in_dis = run.running || disabled;
        let can_save = form_res.is_ok() && !in_dis;
        let can_start = can_save
            && !fixture
            && toolchain.active_runner.is_some()
            && !remote_blocked
            && schema_incompat.is_none();
        let data_dir = self.service.data_dir();
        let cli_cmd = form_res
            .as_ref()
            .map(|f| {
                format_reproducible_lora_cli(
                    &data_dir,
                    f,
                    toolchain.active_runner,
                    ds_preview.as_ref().map(|p| p.schema_label),
                )
            })
            .unwrap_or_default();
        let ds_c = ds_inp.clone();
        let num_fields: Vec<_> = fields
            .iter()
            .filter_map(|(id, lbl, s)| {
                s.as_ref().map(|i| {
                    UiSurface::labeled_input(*id, *lbl, i, in_dis, cx)
                        .w(px(110.))
                        .min_w(px(90.))
                })
            })
            .collect();
        let presets: Vec<_> = [
            ("r=8 / α=16", ["8", "16", "2", "1e-4"]),
            ("r=16 / α=32", ["16", "32", "3", "2e-4"]),
            ("r=32 / α=64", ["32", "64", "3", "1e-4"]),
        ]
        .into_iter()
        .enumerate()
        .map(|(ix, (lbl, vs))| {
            let slots = fields.clone().map(|(_, _, s)| s);
            Btn::of(
                format!("lora-preset-{ix}"),
                lbl,
                Btn::Ghost,
                in_dis,
                cx.listener(move |_, _, w, cx| {
                    for (slot, v) in slots.iter().zip(vs) {
                        if let Some(i) = slot {
                            i.update(cx, |st, cx| st.set_value(v.to_owned(), w, cx));
                        }
                    }
                }),
            )
        })
        .collect();
        let start_lbl = toolchain.active_runner.map_or_else(
            || "Start Training".into(),
            |r| format!("Start Training ({})", r.label()),
        );
        let run_bar = ActionBar::new("lora-plan-actions")
            .secondary(Btn::view(
                "lora-save-config-btn",
                "Save Config / Recipe",
                Btn::Ghost,
                !can_save,
                |t, cx| t.save_lora_config_only(cx),
                cx,
            ))
            .secondary(CopySecretButton::view_plain(
                "lora-copy-cli-btn",
                "Copy CLI",
                cli_cmd,
                form_res.is_err() || disabled,
                |t, cx| {
                    t.update_local_ui(cx, |s| {
                        s.engines.lora_action_notice =
                            Some("Copied reproducible LoRA CLI command.".into())
                    })
                },
                cx,
            ))
            .when(!run.running, |b| {
                b.primary(Btn::v_primary(
                    "lora-start-train-btn",
                    start_lbl,
                    !can_start,
                    |t, cx| t.start_lora_training_run(cx),
                    cx,
                ))
            })
            .when(run.running, |b| {
                b.danger(Btn::view(
                    "lora-stop-train-btn",
                    "Stop Training",
                    Btn::Danger,
                    false,
                    |t, cx| t.stop_lora_training_run(cx),
                    cx,
                ))
            })
            .render(cx);
        let warn_notices = engine_notices(
            [
                (
                    "lora-validation-err",
                    NoticeTone::SecurityOrange,
                    "Check Training Configuration",
                    (!form_errors.is_empty()).then(|| form_errors.join("\n")),
                ),
                (
                    "lora-remote-blocked",
                    NoticeTone::SecurityOrange,
                    "Remote Base Model Blocked",
                    remote_blocked.then(|| {
                        "Switch to Private cloud (with Offline Session off) or pick a local \
                         non-symlink model folder before starting training."
                            .into()
                    }),
                ),
                (
                    "lora-schema-warn",
                    NoticeTone::SecurityOrange,
                    "Dataset Schema Notice",
                    schema_incompat.map(str::to_owned),
                ),
            ],
            cx,
        );
        let action_notices = engine_notices(
            [
                (
                    "lora-action-err",
                    NoticeTone::ErrorRed,
                    "LoRA Action Error",
                    action_err,
                ),
                (
                    "lora-action-notice",
                    NoticeTone::Neutral,
                    "LoRA Studio",
                    action_notice,
                ),
            ],
            cx,
        );
        let live_card = (run.running || run.status_line.is_some() || !run.log_tail.is_empty())
            .then(|| render_lora_live_run(&run, cx));
        let job_rows = render_lora_job_rows(&jobs, &run, cx);

        let base_row = UiSurface::col()
            .when_some(base_inp.as_ref(), |el, i| {
                el.child(UiSurface::labeled_input(
                    "lora-base-model-input",
                    "Base Model (local folder or HF repo ID)",
                    i,
                    in_dis,
                    cx,
                ))
            })
            .children(Self::model_quick_picks(
                "lora-base-pick",
                28,
                local_picks,
                &base_inp,
                in_dis,
                cx,
            ));
        let ds_btns = UiSurface::row_wrap()
            .children(
                [
                    ("lora-pick-jsonl-btn", "Choose JSONL…", false),
                    ("lora-pick-dir-btn", "Choose Folder…", true),
                ]
                .map(|(id, lbl, d)| Self::path_button(id, lbl, EnginePath::Dataset(d), in_dis, cx)),
            )
            .child(Btn::view(
                "lora-inspect-ds-btn",
                Format::pick(ds_loading, "Inspecting…", "Preview"),
                Btn::Ghost,
                ds_loading || in_dis,
                move |t, cx| {
                    let raw = read_input_trimmed(&ds_c, cx);
                    if !raw.is_empty() {
                        t.inspect_lora_dataset_path(expand_tilde(&raw), cx);
                    }
                },
                cx,
            ));
        let ds_row = UiSurface::col()
            .child(UiSurface::quiet(
                "Dataset JSONL (ChatML / ShareGPT / DPO / GRPO)",
                cx,
            ))
            .child(UiSurface::input_bar(
                "lora-dataset-path-input",
                ds_inp.as_ref(),
                ds_btns,
            ));
        let hyper_row = UiSurface::col()
            .child(UiSurface::bar().gap_2().children(num_fields))
            .child(
                UiSurface::bar()
                    .gap_1()
                    .child(UiSurface::quiet(
                        format!("Derived mlx_lm iters: {}", vals.computed_iters),
                        cx,
                    ))
                    .children(presets),
            )
            .when_some(out_inp.as_ref(), |el, i| {
                el.child(UiSurface::labeled_input(
                    "lora-output-dir-input",
                    "Adapter Output Dir (inside Cloak data dir)",
                    i,
                    in_dis,
                    cx,
                ))
            });
        let ds_err = engine_notice(
            "lora-ds-err",
            NoticeTone::ErrorRed,
            "Dataset Error",
            ds_err_msg,
            cx,
        );
        let jobs_err = engine_notice(
            "lora-jobs-err",
            NoticeTone::ErrorRed,
            "Saved LoRA Jobs Issue",
            jobs_err_msg,
            cx,
        );

        FormPageBuilder::new("studio-lora-finetune-root")
            .bare_section("studio-lora-finetune-group", cx)
            .row(UiSurface::section_header(
                "Unsloth & MLX LoRA Fine-Tuning Studio",
                Some("Use a dataset from Local → Recipes. Training requires a local runner.".into()),
                cx,
            ))
            .when(!run.running && jobs.is_empty(), |p| {
                p.row(cloak_ui_kit::StepGuide::LORA.inline("lora-steps", 0x956afc))
            })
            .sub(
                "Local Toolchain & Hardware Fit",
                format!(
                    "{} · Python: {} · unsloth: {} · mlx_lm: {} · torch: {}",
                    if toolchain.summary.is_empty() {
                        "Click Check Toolchain to inspect Python, Unsloth, and mlx_lm."
                    } else {
                        toolchain.summary.as_str()
                    },
                    toolchain.python_version.as_deref().unwrap_or("missing"),
                    Format::pick(toolchain.has_unsloth, "yes", "no"),
                    Format::pick(toolchain.has_mlx_lm, "yes", "no"),
                    Format::pick(toolchain.has_torch, "yes", "no"),
                ),
                UiSurface::row_wrap()
                    .child(StatusPill::label(tc_badge, tc_tone, cx))
                    .child(Btn::view(
                        "lora-probe-toolchain-btn",
                        Format::pick(probing, "Checking…", "Check Toolchain"),
                        Btn::Ghost,
                        probing || disabled,
                        |t, cx| t.trigger_lora_toolchain_probe(cx),
                        cx,
                    )),
                cx,
            )
            .kv(
                format!(
                    "Memory Fit Estimate ({})",
                    sel_bytes.map_or_else(
                        || "4 GB default estimate".into(),
                        |b| format!("{} weights", Format::bytes(b)),
                    )
                ),
                format!(
                    "{} · Weights {} · LoRA {} · AdamW {} · Activations {}",
                    fit.summary,
                    Format::bytes(fit.base_weights_bytes),
                    Format::bytes(fit.lora_adapters_bytes),
                    Format::bytes(fit.optimizer_states_bytes),
                    Format::bytes(fit.activations_kv_bytes),
                ),
                Format::pick(fit.fits, "Fits", "Tight"),
                cx,
            )
            .row(base_row)
            .row(ds_row)
            .rows(ds_err)
            .when_some(ds_preview.as_ref(), |f, p| f.row(render_lora_dataset_preview(p, cx)))
            .row(hyper_row)
            .when(vals.alpha < vals.rank && form_errors.is_empty(), |f| {
                f.row(UiSurface::quiet(
                    "Note: alpha is smaller than rank (standard default is alpha = 2 × rank).",
                    cx,
                ))
            })
            .rows(warn_notices)
            .sub(
                "Run or Export Training Plan",
                Format::pick(
                    toolchain.active_runner.is_none(),
                    "Install Unsloth toolchain to run local fine-tuning. Save Config writes \
                     lora_config.yaml, unsloth_recipe.json, and a durable job record without simulating progress.",
                    "Saves lora_config.yaml + unsloth_recipe.json, appends a durable record to \
                     lora-jobs.json, and streams live stdout/stderr.",
                ),
                run_bar,
                cx,
            )
            .rows(action_notices)
            .when_some(live_card, |f, c| f.row(c))
            .rows(jobs_err)
            .rows(job_rows)
            .finish(cx)
            .into_any_element()
    }
}
