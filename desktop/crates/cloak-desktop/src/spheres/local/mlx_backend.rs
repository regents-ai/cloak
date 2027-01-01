//! Pure GPUI UI controller and rendering for managed local runtimes.
//!
//! All binary detection, manifest SHA-256 verification, Seatbelt confinement, ephemeral
//! loopback port reservation, and process reaping live in
//! `cloak_desktop_service::domains::local_runtime::{self, mlx}`.

use super::*;

pub(super) use imp::MlxBackendState;

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
mod imp {
    use super::*;
    use crate::runtime_packs::{RuntimePacksGlobal, find_spec};
    use cloak_desktop_service::domains::local_runtime::mlx::{
        DetectedMlxBinary, ManagedMlxKind, MlxDetectionReport, MlxOptions,
        detect_mlx_binaries_readonly, spawn_managed_mlx_process,
    };
    use cloak_desktop_service::domains::local_runtime::{
        MANAGED_MLX_KIND, MANAGED_TENSORFOLD_KIND, ManagedLocalProcessHandle,
        discover_loopback_model_id, probe_loopback_health,
    };
    use cloak_desktop_service::omlx_supports_v088;
    use gpui_kit::component::{button::ButtonVariants as _, input::InputEvent};

    const MLX_START_TIMEOUT: Duration = Duration::from_secs(90);
    const MLX_POLL_INTERVAL: Duration = Duration::from_millis(350);
    const MLX_HEALTH_INTERVAL: Duration = Duration::from_secs(5);

    fn utc_now() -> String {
        chrono::Utc::now().format("%H:%M:%S UTC").to_string()
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct RunningMlx {
        pub binary: DetectedMlxBinary,
        pub port: u16,
        pub pid: u32,
        pub served_model_id: String,
        pub server_version: Option<String>,
        pub health: String,
        pub last_checked: String,
    }

    impl RunningMlx {
        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) enum ManagedMlxPhase {
        #[default]
        Stopped,
        Starting(DetectedMlxBinary, String, String),
        Running(Box<RunningMlx>),
        Failed(String),
    }

    impl ManagedMlxPhase {
        fn is_busy(&self) -> bool {
            matches!(self, Self::Starting(..) | Self::Running(_))
        }

        fn active_binary(&self) -> Option<&DetectedMlxBinary> {
            match self {
                Self::Starting(bin, ..) => Some(bin),
                Self::Running(r) => Some(&r.binary),
                Self::Stopped | Self::Failed(_) => None,
            }
        }

        fn running_endpoint(&self) -> Option<(ManagedMlxKind, String)> {
            match self {
                Self::Running(r) => Some((r.binary.kind, r.base_url())),
                _ => None,
            }
        }

        fn status_summary(&self) -> (&'static str, NoticeTone, String) {
            match self {
                Self::Stopped => (
                    "Stopped",
                    NoticeTone::Neutral,
                    "Runs on this device. Stops on lock, sleep or window close.".into(),
                ),
                Self::Starting(bin, model, stage) => (
                    "Starting",
                    NoticeTone::SecurityOrange,
                    format!("{} · {model} · {stage}", bin.kind.label()),
                ),
                Self::Running(r) => {
                    let kind = r.binary.kind;
                    let ver = match (kind, r.server_version.as_deref()) {
                        (ManagedMlxKind::Omlx, Some(v)) if omlx_supports_v088(Some(v)) => {
                            format!(" · v{v} (video · per-request LoRA · /v1/systemone cache)")
                        }
                        (ManagedMlxKind::Omlx, Some(v)) => {
                            format!(" · v{v} (upgrade to v0.8.8+ for video & LoRA switching)")
                        }
                        (_, Some(v)) => format!(" · v{v}"),
                        _ => String::new(),
                    };
                    let ok = r.health == "ready";
                    let title = match kind {
                        ManagedMlxKind::TensorFold if ver.is_empty() => {
                            find_spec("tensorfold").map_or(kind.label(), |p| p.title)
                        }
                        _ => kind.label(),
                    };
                    let (badge, tone) = if ok {
                        ("Running", NoticeTone::LiveGreen)
                    } else {
                        ("Degraded", NoticeTone::SecurityOrange)
                    };
                    (
                        badge,
                        tone,
                        format!(
                            "{title} (PID {}){ver} · {} · model {} · health: {} (checked {})",
                            r.pid,
                            r.base_url(),
                            r.served_model_id,
                            r.health,
                            r.last_checked
                        ),
                    )
                }
                Self::Failed(msg) => ("Failed", NoticeTone::ErrorRed, msg.clone()),
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct MlxBackendState {
        model_path: Option<Entity<InputState>>,
        options: MlxOptions,
        _model_path_sub: Option<Subscription>,
        pub probe_gen: u64,
        pub runtime_gen: u64,
        pub probed: bool,
        pub probing: bool,
        pub last_checked: Option<String>,
        pub notice: Option<String>,
        pub detection: MlxDetectionReport,
        pub selected_kind: ManagedMlxKind,
        pub phase: ManagedMlxPhase,
        pub handle: Option<ManagedLocalProcessHandle>,
        pub error: Option<String>,
    }

    impl MlxBackendState {
        pub(crate) fn init_input(&mut self, window: &mut Window, cx: &mut App) {
            self.model_path =
                Some(cx.new(|cx| InputCap::capped_input(window, cx, "Local model folder…", 4_096)));
        }
        pub(crate) fn needs_probe(&self) -> bool {
            !self.probed && !self.probing
        }
        pub(crate) fn record_health(&mut self, probe: HealthProbeInfo) {
            if let ManagedMlxPhase::Running(r) = &mut self.phase {
                r.health = probe.status.unwrap_or_else(|| "unresponsive".into());
                r.last_checked = utc_now();
            }
        }
        pub(crate) fn stop(&mut self) {
            self.runtime_gen = self.runtime_gen.saturating_add(1);
            self.handle = None;
            self.phase = ManagedMlxPhase::Stopped;
            self.error = None;
        }

        pub(crate) fn apply_detection(
            &mut self,
            rep: MlxDetectionReport,
            manual: bool,
        ) -> Option<Option<String>> {
            self.probed = true;
            self.probing = false;
            self.last_checked = Some(utc_now());
            let stale = self.phase.active_binary().and_then(|active| {
                let same = rep
                    .binaries
                    .iter()
                    .find(|b| b.kind == active.kind)
                    .is_some_and(|b| b.same_provenance(active));
                (!same).then(|| (active.kind, self.phase.running_endpoint().map(|(_, u)| u)))
            });
            self.detection = rep;
            if let Some((kind, dead_url)) = stale {
                self.stop();
                self.notice = Some(format!(
                    "Stopped {} because the installed runtime changed. Start it again to use the updated binary.",
                    kind.label()
                ));
                return Some(dead_url);
            }
            self.notice = manual.then(|| {
                let sel = self.selected_kind;
                match self.detection.binaries.iter().find(|b| b.kind == sel) {
                    Some(b) if b.pin_error.is_none() => format!("{} is ready.", sel.label()),
                    Some(_) => format!("Check the {} installation.", sel.label()),
                    None => format!("{} is not installed.", sel.label()),
                }
            });
            None
        }

        pub(crate) fn cancel_all(&mut self) {
            self.probe_gen = self.probe_gen.saturating_add(1);
            self.probing = false;
            self.notice = None;
            self.options = MlxOptions::default();
            self.stop();
        }
    }

    impl WorkspaceWindow {
        fn mlx_blocked(&self, cx: &Context<Self>) -> bool {
            self.session.read(cx).locked
                || self.service.is_fixture_mode()
                || self.is_any_break_ui_active(cx)
        }

        fn clear_managed_mlx_route(
            &self,
            url: Option<String>,
            msg: &'static str,
            cx: &mut Context<Self>,
        ) {
            self.service.set_managed_mlx_endpoint(None);
            self.clear_approved_route_if_matching(url, msg, cx);
        }

        pub(crate) fn trigger_mlx_detection(&self, cx: &mut Context<Self>) {
            self.trigger_mlx_detection_with_feedback(false, cx);
        }

        fn trigger_mlx_detection_with_feedback(&self, manual: bool, cx: &mut Context<Self>) {
            if self.mlx_blocked(cx) {
                return;
            }
            let expected_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
                let m = &mut s.engines.mlx;
                m.probing = true;
                m.error = None;
                m.notice = manual.then(|| "Checking local runtimes…".into());
                m.probe_gen = m.probe_gen.saturating_add(1);
                m.probe_gen
            });
            self.spawn_local_bg_guarded(
                (|s| &mut s.engines.mlx.probe_gen, expected_gen),
                |sess| !sess.locked,
                |dir| detect_mlx_binaries_readonly(&dir),
                move |s, rep, _| s.engines.mlx.apply_detection(rep, manual),
                |this, stale, cx| {
                    if let Some(url) = stale {
                        this.clear_managed_mlx_route(url, "Cleared stopped runtime route.", cx);
                    }
                },
                cx,
            );
        }

        fn start_managed_mlx_runtime(&self, cx: &mut Context<Self>) {
            self.ensure_local_session_policy_observer(cx);
            if self.mlx_blocked(cx) {
                return;
            }
            let svc_gen = self.session.read(cx).service_generation;
            let ent = local_ui_entity(&self.window_id, cx);
            let (kind, bin, model_raw, options) = {
                let m = &ent.read(cx).engines.mlx;
                let k = m.selected_kind;
                let found = m.detection.binaries.iter().find(|b| b.kind == k).cloned();
                (
                    k,
                    found,
                    read_input_trimmed(&m.model_path, cx),
                    m.options.clone(),
                )
            };
            let Some(bin) = bin else {
                let msg = format!(
                    "{} binary is not installed. Detect runtimes after installing.",
                    kind.label()
                );
                return self.update_local_ui(cx, |s| s.engines.mlx.error = Some(msg));
            };
            if model_raw.is_empty() {
                return self.update_local_ui(cx, |s| {
                    s.engines.mlx.error = Some("Choose a local model folder first.".into());
                });
            }
            let model_path = expand_tilde(&model_raw);
            let label = model_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&model_raw)
                .to_owned();
            let service = self.service.clone();
            let data_dir = service.data_dir();
            service.set_managed_mlx_endpoint(None);
            let (handle, poll) = ManagedLocalProcessHandle::pending();
            let cancel = poll.cancel_flag();
            let run = ent.update(cx, |s, cx| {
                s.engines.mlx.stop();
                s.engines.mlx.phase =
                    ManagedMlxPhase::Starting(bin.clone(), label.clone(), "Launching…".into());
                s.engines.mlx.handle = Some(handle);
                cx.notify();
                s.engines.capture_run(&ent, |e| e.mlx.runtime_gen)
            });
            let cancel_bg = Arc::clone(&cancel);
            cx.spawn(async move |weak, cx| {
                let fail = |msg: String, cx: &mut AsyncApp| {
                    let mut dead_url = None;
                    if !run.try_update(cx, |e| {
                        dead_url = e.mlx.phase.running_endpoint().map(|(_, u)| u);
                        e.mlx.handle = None;
                        e.mlx.phase = ManagedMlxPhase::Failed(msg.clone());
                        e.mlx.error = Some(msg);
                        Some(())
                    }) {
                        return;
                    }
                    let _ = weak.update(cx, |this, cx| {
                        this.clear_managed_mlx_route(
                            dead_url,
                            "Cleared stopped runtime route.",
                            cx,
                        );
                        cx.notify();
                    });
                };
                let runtime = service.runtime_bridge().handle();
                let launch_options = options.clone();
                let spawn_bin = bin.clone();
                let spawned = cx
                    .background_executor()
                    .spawn(async move {
                        let strategy = service.local_inference_policy().speculative_mode;
                        spawn_managed_mlx_process(
                            &spawn_bin,
                            &model_path,
                            strategy,
                            &launch_options,
                            &data_dir,
                            &cancel_bg,
                        )
                    })
                    .await;
                let (proc, port) = match spawned {
                    Ok(t) => t,
                    Err(e) => return fail(e, cx),
                };
                let pid = proc.pid();
                let client = proc.managed_client();
                let mut proc_opt = Some(proc);
                let ok = run.install(&weak, svc_gen, &cancel, cx, |e| {
                    let h = e.mlx.handle.as_mut()?;
                    if let Some(p) = proc_opt.take() {
                        h.attach(p);
                    }
                    let stage = format!("Waiting for 127.0.0.1:{port}/health…");
                    e.mlx.phase = ManagedMlxPhase::Starting(bin.clone(), label.clone(), stage);
                    Some(())
                });
                if !ok {
                    // Dropping `proc_opt` automatically kills the child and cleans its temp dir.
                    return;
                }
                let _ = weak.update(cx, |_, cx| cx.notify());

                let deadline = Instant::now() + MLX_START_TIMEOUT;
                let mut ready = false;
                while Instant::now() < deadline {
                    if poll.is_cancelled() {
                        return;
                    }
                    let p = poll.clone();
                    let (exited, health) = cx
                        .background_executor()
                        .spawn(async move { p.poll_child_and_health(port, true) })
                        .await;
                    if poll.is_cancelled() {
                        return;
                    }
                    if let Some(code) = exited {
                        return fail(
                            format!("{} exited before becoming ready ({code}).", kind.label()),
                            cx,
                        );
                    }
                    let health = health.unwrap_or_default();
                    match health.status.as_deref() {
                        Some("ready") => {
                            let (served, ver) = if let Some(connection) = client.clone() {
                                let opts = options.clone();
                                match runtime
                                    .spawn(
                                        async move { connection.served_model(kind, &opts).await },
                                    )
                                    .await
                                {
                                    Ok(Ok(id)) => (id, None),
                                    Ok(Err(message)) => return fail(message, cx),
                                    Err(_) => {
                                        return fail(
                                            format!("{} stopped during startup.", kind.label()),
                                            cx,
                                        );
                                    }
                                }
                            } else {
                                let (ml, cn) = (label.clone(), Arc::clone(&cancel));
                                cx.background_executor()
                                    .spawn(async move {
                                        discover_loopback_model_id(
                                            port,
                                            &ml,
                                            kind == ManagedMlxKind::Omlx,
                                            &cn,
                                        )
                                    })
                                    .await
                            };
                            let info = RunningMlx {
                                binary: bin.clone(),
                                port,
                                pid,
                                served_model_id: served.clone(),
                                server_version: ver.or(health.version),
                                health: "ready".into(),
                                last_checked: utc_now(),
                            };
                            let ep = cloak_desktop_service::ManagedLoopbackEndpoint {
                                base_url: info.base_url(),
                                kind_label: kind.label().to_owned(),
                                model_label: label.clone(),
                                served_model_id: served,
                                provenance_digest: bin.provenance_digest().map(str::to_owned),
                                client: client.clone(),
                            };
                            if !run.install(&weak, svc_gen, &cancel, cx, |e| {
                                e.mlx.phase = ManagedMlxPhase::Running(Box::new(info));
                                Some(())
                            }) {
                                return;
                            }
                            let _ = weak.update(cx, |this, cx| {
                                this.service.set_managed_mlx_endpoint(Some(ep));
                                cx.notify();
                            });
                            ready = true;
                            break;
                        }
                        Some(st @ ("loading" | "warming")) => {
                            let stage =
                                Format::pick(st == "loading", "Loading model…", "Warming up…");
                            run.update(cx, |e| {
                                e.mlx.phase = ManagedMlxPhase::Starting(
                                    bin.clone(),
                                    label.clone(),
                                    stage.into(),
                                );
                            });
                        }
                        _ => {}
                    }
                    cx.background_executor().timer(MLX_POLL_INTERVAL).await;
                }
                if !ready {
                    return fail(format!("{} took too long to start.", kind.label()), cx);
                }
                if let Some(code) = Self::poll_managed_health_loop(
                    &weak,
                    &poll,
                    port,
                    MLX_HEALTH_INTERVAL,
                    &run,
                    (|e| e.mlx.handle.is_some(), |e, h| e.mlx.record_health(h)),
                    cx,
                )
                .await
                {
                    fail(
                        format!("{} exited unexpectedly ({code}).", kind.label()),
                        cx,
                    );
                }
            })
            .detach();
        }

        fn check_managed_mlx_health_now(&self, cx: &mut Context<Self>) {
            if self.mlx_blocked(cx) {
                return;
            }
            let svc_gen = self.session.read(cx).service_generation;
            let ent = local_ui_entity(&self.window_id, cx);
            let (port, cancel, run) = {
                let e = &ent.read(cx).engines;
                let (Some(h), ManagedMlxPhase::Running(r)) = (&e.mlx.handle, &e.mlx.phase) else {
                    return;
                };
                (
                    r.port,
                    h.cancel_flag(),
                    e.capture_run(&ent, |e| e.mlx.runtime_gen),
                )
            };
            self.spawn_engine_probe(
                svc_gen,
                cancel,
                run,
                move |_, cn| probe_loopback_health(port, cn),
                |e, probe| e.mlx.record_health(probe),
                cx,
            );
        }

        fn choose_glp(&self, cx: &mut Context<Self>) {
            let session = self.session.read(cx).service_generation;
            let ent = local_ui_entity(&self.window_id, cx);
            let run = ent
                .read(cx)
                .engines
                .capture_run(&ent, |e| e.mlx.runtime_gen);
            let rx = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose GLP Vector".into()),
            });
            cx.spawn(async move |weak, cx| {
                let Ok(Ok(Some(mut paths))) = rx.await else {
                    return;
                };
                if !run.active(cx, |e| {
                    !e.mlx.phase.is_busy() && e.mlx.selected_kind == ManagedMlxKind::MlxServe
                }) {
                    return;
                }
                let _ = weak.update(cx, |t, cx| {
                    if t.engine_session_current(session, cx) {
                        t.update_local_ui(cx, |s| s.engines.mlx.options.glp = paths.pop());
                    }
                });
            })
            .detach();
        }

        fn ensure_mlx_model_path_sub(&self, cx: &mut Context<Self>) {
            let ent = local_ui_entity(&self.window_id, cx);
            let m = &ent.read(cx).engines.mlx;
            if let Some(input) = m.model_path.clone().filter(|_| m._model_path_sub.is_none()) {
                let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.update_local_ui(cx, |s| {
                            let m = &mut s.engines.mlx;
                            if !m.phase.is_busy() {
                                m.stop();
                                m.options = MlxOptions::default();
                            }
                        });
                    }
                });
                ent.update(cx, |s, _| s.engines.mlx._model_path_sub = Some(sub));
            }
        }

        pub(in crate::spheres::local::engines) fn render_managed_mlx_section(
            &self,
            locked: bool,
            fixture: bool,
            break_mode: BreakUiMode,
            cx: &mut Context<Self>,
        ) -> AnyElement {
            self.ensure_mlx_model_path_sub(cx);
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            let m = &ui.engines.mlx;
            let live = (break_mode == BreakUiMode::Normal).then_some(m);
            let (has_live, probing, selected) = (
                live.is_some(),
                live.is_some_and(|s| s.probing),
                m.selected_kind,
            );
            let det = live.map(|s| s.detection.clone()).unwrap_or_default();
            let options = live.map(|s| s.options.clone()).unwrap_or_default();
            let phase = live.map(|s| s.phase.clone()).unwrap_or_default();
            let model_inp = m.model_path.clone();
            let has_model_path = !read_input_trimmed(&model_inp, cx).is_empty();
            let active_bin = det.binaries.iter().find(|b| b.kind == selected);
            let bin_ready = active_bin.is_some_and(|b| b.pin_error.is_none());
            let ctrl_dis = locked || fixture || !has_live;
            let sel_dis = ctrl_dis || phase.is_busy();
            let (badge, tone, detail) = phase.status_summary();
            let checked = live
                .and_then(|s| s.last_checked.as_deref())
                .map(|ts| format!(" · Last checked {ts}"))
                .unwrap_or_default();
            let engine_sub = if fixture && has_live {
                "Offline fixture mode active — host runtime detection is skipped.".into()
            } else if let Some(b) = active_bin {
                match &b.pin_error {
                    Some(pe) => format!("{} — blocked: {pe}{checked}", b.path.display()),
                    None => format!(
                        "Installed · {} · {}{checked}",
                        b.source_label,
                        b.path.display()
                    ),
                }
            } else if probing {
                "Checking installed engines…".into()
            } else if m.probed && has_live {
                format!("{} is not installed.{checked}", selected.label())
            } else {
                "Not checked yet (click Detect Runtimes).".into()
            };
            let running_ep = phase.running_endpoint();
            let stop_url = running_ep.as_ref().map(|(_, u)| u.clone());
            let is_routed = running_ep.as_ref().is_some_and(|(_, u)| {
                ui.engines.config.approved_server_url.as_deref() == Some(u.as_str())
                    && ui.engines.config.routing_enabled
            });
            let settled_missing = active_bin.is_none() && !probing;
            let needs_pack_setup = has_live
                && !fixture
                && (active_bin.is_some_and(|b| b.pin_error.is_some()) || settled_missing);
            let picks = Self::collect_mlx_model_picks(ui, break_mode);
            let mlx_notice = live.and_then(|s| s.notice.clone());
            let mlx_err = live.and_then(|s| s.error.clone()).filter(|e| e != &detail);
            let pack_notice = has_live
                .then(|| RuntimePacksGlobal::notice(&self.window_id, cx))
                .flatten()
                .map(|msg| {
                    self.render_runtime_pack_notice_banner("mlx-pack-notice-dismiss", msg, cx)
                        .into_any_element()
                });
            let setup_rows: Vec<AnyElement> = if needs_pack_setup
                && selected != ManagedMlxKind::Omlx
            {
                let sess = self.session.read(cx).clone();
                vec![self.render_inline_runtime_pack_row(
                    selected.pack_id(),
                    "engine-install",
                    &sess,
                    cx,
                )]
            } else if has_live && !fixture && settled_missing {
                const OMLX_CMD: &str =
                    "brew tap jundot/omlx https://github.com/jundot/omlx && brew install omlx";
                let lbl = selected.label();
                let copy = Btn::view(
                    "mlx-copy-install-cmd",
                    "Copy Command",
                    Btn::Ghost,
                    locked,
                    move |t, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(OMLX_CMD.into()));
                        t.update_local_ui(cx, |s| {
                            s.engines.mlx.error = None;
                            s.engines.mlx.notice = Some(format!(
                                "Copied {lbl} Homebrew install command to clipboard."
                            ));
                        });
                    },
                    cx,
                );
                vec![
                    Row::selectable(
                        "mlx-step-1-install",
                        format!("Step 1 · Install {lbl} via Homebrew"),
                        OMLX_CMD,
                        true,
                        copy,
                        cx,
                    ),
                    Row::kv_sub(
                        "Step 2 · Detect & Launch",
                        format!(
                            "After installing {lbl}, click Detect Runtimes above, choose a local MLX model folder below, and click Start."
                        ),
                        "Ready after install",
                        cx,
                    ),
                ]
            } else {
                Vec::new()
            };

            let kind_strip = UiSurface::row_wrap()
                .child(StatusPill::label(badge, tone, cx))
                .children(
                    [
                        ("mlx-kind-tensorfold", ManagedMlxKind::TensorFold),
                        ("mlx-kind-serve", ManagedMlxKind::MlxServe),
                        ("mlx-kind-omlx", ManagedMlxKind::Omlx),
                    ]
                    .into_iter()
                    .filter(|(_, kind)| kind.supported_here())
                    .map(|(id, kind)| {
                        Btn::view(
                            id,
                            kind.label(),
                            choice_kind(selected == kind),
                            sel_dis,
                            move |this, cx| {
                                this.update_local_ui(cx, |s| {
                                    let m = &mut s.engines.mlx;
                                    if m.selected_kind != kind && !m.phase.is_busy() {
                                        m.stop();
                                        m.options = MlxOptions::default();
                                        m.selected_kind = kind;
                                        m.notice = None;
                                    }
                                });
                            },
                            cx,
                        )
                    }),
                );

            let controls = UiSurface::row_wrap()
                .child(
                    Self::path_button(
                        "mlx-model-browse-btn",
                        "Choose Model Folder…",
                        EnginePath::Model {
                            title: "Choose Local Model Folder",
                            input: |e| e.mlx.model_path.clone(),
                            generation: |e| e.mlx.runtime_gen,
                            busy: |e| e.mlx.phase.is_busy(),
                        },
                        sel_dis,
                        cx,
                    )
                    .when(!sel_dis && bin_ready && !has_model_path, |b| b.primary()),
                )
                .child(Btn::v_primary(
                    "mlx-runtime-start-btn",
                    "Start",
                    sel_dis || !bin_ready || !has_model_path,
                    |t, cx| t.start_managed_mlx_runtime(cx),
                    cx,
                ))
                .child(Btn::view(
                    "mlx-runtime-stop-btn",
                    "Stop",
                    Btn::Danger,
                    !phase.is_busy(),
                    move |t, cx| {
                        t.update_local_ui(cx, |s| s.engines.mlx.stop());
                        t.clear_managed_mlx_route(stop_url.clone(), "Local runtime stopped.", cx);
                    },
                    cx,
                ))
                .when_some(running_ep, |bar, (kind, url)| {
                    bar.child(Btn::view(
                        "mlx-runtime-health-btn",
                        "Check Health",
                        Btn::Ghost,
                        ctrl_dis,
                        |t, cx| t.check_managed_mlx_health_now(cx),
                        cx,
                    ))
                    .child(Self::config_button(
                        "mlx-runtime-route-btn",
                        Format::pick(is_routed, "Active in Local Chat", "Use in Local Chat"),
                        choice_kind(!is_routed),
                        is_routed || ctrl_dis,
                        move |c| {
                            let canon = canonicalize_loopback_to_numeric(&url)
                                .ok_or("Refused non-loopback URL.")?;
                            c.approved_server_url = Some(canon.clone());
                            let lbl = kind.label();
                            c.approved_server_kind = Some(
                                match kind {
                                    ManagedMlxKind::TensorFold => MANAGED_TENSORFOLD_KIND,
                                    ManagedMlxKind::MlxServe => MANAGED_MLX_KIND,
                                    ManagedMlxKind::Omlx => lbl,
                                }
                                .to_owned(),
                            );
                            c.routing_enabled = true;
                            Ok(format!("Activated {lbl} ({canon}) for local chat."))
                        },
                        cx,
                    ))
                });

            let file_name = options
                .glp
                .as_deref()
                .and_then(Path::file_name)
                .map(|p| p.to_string_lossy().into_owned());
            FormPageBuilder::new("studio-mlx-managed-root")
                .bare_section("studio-mlx-managed-group", cx)
                .view_action(
                    "Local engine",
                    detail,
                    (
                        "mlx-runtime-detect-btn",
                        Format::pick(probing, "Detecting…", "Detect Runtimes"),
                        if needs_pack_setup {
                            Btn::Primary
                        } else {
                            Btn::Ghost
                        },
                        probing || ctrl_dis,
                    ),
                    |t, cx| t.trigger_mlx_detection_with_feedback(true, cx),
                    cx,
                )
                .sub("Runtime", engine_sub, kind_strip, cx)
                .rows(engine_notice("mlx-runtime-notice", NoticeTone::InfoBlue, "Local engine", mlx_notice, cx))
                .rows(pack_notice)
                .rows(setup_rows)
                .when(!det.skipped_symlinks.is_empty(), |f| {
                    f.row(UiSurface::quiet(
                        format!("Skipped symlinked runtime paths: {}", det.skipped_symlinks.join(", ")),
                        cx,
                    ))
                })
                .rows(engine_notice("mlx-runtime-err", NoticeTone::ErrorRed, "Managed Runtime Error", mlx_err, cx))
                .row(
                    UiSurface::bar()
                        .when_some(model_inp.as_ref(), |el, inp| {
                            el.child(UiSurface::flex_input("mlx-model-path-input", 120., inp, sel_dis))
                        })
                        .child(div().flex_shrink_0().child(controls)),
                )
                .rows(
                    Self::model_quick_picks("mlx-quick-pick", 30, picks, &model_inp, sel_dis, cx)
                        .map(IntoElement::into_any_element),
                )
                .when(selected == ManagedMlxKind::MlxServe && bin_ready && has_model_path, |f| {
                    let streaming = options.stream_experts;
                    let clear = file_name.is_some();
                    let row = UiSurface::row_wrap()
                        .children(cloak_platform::PlatformCapabilities::current().is_macos().then(|| {
                            Btn::view(
                                "mlx-stream-experts",
                                "Stream experts",
                                choice_kind(streaming),
                                sel_dis,
                                move |t, cx| t.update_local_ui(cx, |s| s.engines.mlx.options.stream_experts = !streaming),
                                cx,
                            )
                            .toggled(streaming)
                            .tooltip("Load experts from disk as needed on supported models.")
                        }))
                        .child(
                            Btn::view(
                                "mlx-glp-vector",
                                Format::pick(clear, "Clear GLP", "Choose GLP…"),
                                Btn::Secondary,
                                sel_dis,
                                move |t, cx| {
                                    if clear {
                                        t.update_local_ui(cx, |s| s.engines.mlx.options.glp = None);
                                    } else {
                                        t.choose_glp(cx);
                                    }
                                },
                                cx,
                            )
                            .tooltip("Use a GGUF control vector with Qwen4 or DeepSeek V4.1 for this session."),
                        );
                    f.sub("Session options", file_name.unwrap_or_default(), row, cx)
                })
                .finish(cx)
                .into_any_element()
        }
    }
}

#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct MlxBackendState;

    impl MlxBackendState {
        pub(crate) fn init_input(&mut self, _: &mut Window, _: &mut App) {}

        pub(crate) fn needs_probe(&self) -> bool {
            false
        }
        pub(crate) fn cancel_all(&mut self) {}
    }

    impl WorkspaceWindow {
        pub(crate) fn trigger_mlx_detection(&self, _cx: &mut Context<Self>) {}

        pub(in crate::spheres::local::engines) fn render_managed_mlx_section(
            &self,
            _locked: bool,
            _fixture: bool,
            _break_mode: BreakUiMode,
            cx: &mut Context<Self>,
        ) -> AnyElement {
            UiSurface::group_rows(
                "studio-mlx-managed-group",
                [Row::kv_sub(
                    "Local engine",
                    "Connect a local server above. This device does not have a bundled engine.",
                    "External server",
                    cx,
                )],
                cx,
            )
            .into_any_element()
        }
    }
}
