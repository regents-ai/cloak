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
        ManagedMlxKind, MlxDetectionReport, MlxOptions, detect_mlx_binaries_readonly,
        spawn_managed_mlx_process,
    };
    use cloak_desktop_service::domains::local_runtime::{
        ManagedLocalProcessHandle, ManagedProcessPollRef, discover_loopback_model_id,
        probe_loopback_health,
    };
    use cloak_desktop_service::omlx_supports_v088;
    use gpui_kit::component::{button::ButtonVariants as _, input::InputEvent};

    const MLX_START_TIMEOUT: Duration = Duration::from_secs(90);
    const MLX_POLL_INTERVAL: Duration = Duration::from_millis(350);
    const MLX_HEALTH_INTERVAL: Duration = Duration::from_secs(5);

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct RunningMlx {
        pub kind: ManagedMlxKind,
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
        Starting(ManagedMlxKind, String, String),
        Running(Box<RunningMlx>),
        Failed(String),
    }

    impl ManagedMlxPhase {
        fn is_busy(&self) -> bool {
            matches!(self, Self::Starting(..) | Self::Running(_))
        }

        fn running_endpoint(&self) -> Option<(ManagedMlxKind, String)> {
            match self {
                Self::Running(r) => Some((r.kind, r.base_url())),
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
                Self::Starting(kind, model, stage) => (
                    "Starting",
                    NoticeTone::SecurityOrange,
                    format!("{} · {model} · {stage}", kind.label()),
                ),
                Self::Running(r) => {
                    let ver = match (r.kind, r.server_version.as_deref()) {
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
                    let tone = if ok {
                        NoticeTone::LiveGreen
                    } else {
                        NoticeTone::SecurityOrange
                    };
                    (
                        Format::pick(ok, "Running", "Degraded"),
                        tone,
                        format!(
                            "{} (PID {}){ver} · {} · model {} · health: {} (checked {})",
                            match r.kind {
                                ManagedMlxKind::TensorFold if ver.is_empty() =>
                                    find_spec("tensorfold").map_or(r.kind.label(), |p| p.title),
                                _ => r.kind.label(),
                            },
                            r.pid,
                            r.base_url(),
                            r.served_model_id,
                            r.health,
                            r.last_checked,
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

        pub(crate) fn runtime_gen(&self) -> u64 {
            self.runtime_gen
        }

        pub(crate) fn is_busy(&self) -> bool {
            self.phase.is_busy()
        }

        pub(crate) fn needs_probe(&self) -> bool {
            !self.probed && !self.probing
        }

        pub(crate) fn record_health(&mut self, probe: HealthProbeInfo) {
            if let ManagedMlxPhase::Running(r) = &mut self.phase {
                r.health = probe.status.unwrap_or_else(|| "unresponsive".into());
                r.last_checked = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
            }
        }

        pub(crate) fn stop(&mut self) {
            self.runtime_gen = self.runtime_gen.saturating_add(1);
            self.handle = None;
            self.phase = ManagedMlxPhase::Stopped;
            self.error = None;
        }

        pub(crate) fn cancel_all(&mut self) {
            self.probe_gen = self.probe_gen.saturating_add(1);
            self.probing = false;
            self.notice = None;
            self.options = MlxOptions::default();
            self.stop();
        }
    }

    async fn poll_mlx_bg(
        poll: &ManagedProcessPollRef,
        port: u16,
        check_health: bool,
        cx: &AsyncApp,
    ) -> (Option<String>, Option<HealthProbeInfo>) {
        let p = poll.clone();
        cx.background_executor()
            .spawn(async move { p.poll_child_and_health(port, check_health) })
            .await
    }

    impl WorkspaceWindow {
        pub(crate) fn trigger_mlx_detection(&self, cx: &mut Context<Self>) {
            self.trigger_mlx_detection_with_feedback(false, cx);
        }

        fn trigger_mlx_detection_with_feedback(&self, manual: bool, cx: &mut Context<Self>) {
            if self.session.read(cx).locked
                || self.service.is_fixture_mode()
                || self.is_any_break_ui_active(cx)
            {
                return;
            }
            self.bump_and_spawn_local_bg(
                true,
                |s| &mut s.engines.mlx.probe_gen,
                move |s| {
                    s.engines.mlx.probing = true;
                    s.engines.mlx.error = None;
                    if manual {
                        s.engines.mlx.notice = Some("Checking local runtimes…".into());
                    }
                },
                |dir| detect_mlx_binaries_readonly(&dir),
                move |s, rep, _| {
                    let checked = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
                    s.engines.mlx.probed = true;
                    s.engines.mlx.probing = false;
                    s.engines.mlx.last_checked = Some(checked.clone());
                    if manual {
                        let sel = s.engines.mlx.selected_kind;
                        s.engines.mlx.notice =
                            Some(match rep.binaries.iter().find(|b| b.kind == sel) {
                                Some(b) if b.pin_error.is_none() => {
                                    format!("{} is ready.", sel.label())
                                }
                                Some(_) => format!("Check the {} installation.", sel.label()),
                                None => format!("{} is not installed.", sel.label()),
                            });
                    } else {
                        s.engines.mlx.notice = None;
                    }
                    s.engines.mlx.detection = rep;
                },
                cx,
            );
        }

        fn start_managed_mlx_runtime(&self, cx: &mut Context<Self>) {
            self.ensure_local_session_policy_observer(cx);
            let sess = self.session.read(cx).clone();
            if sess.locked
                || self.service.is_fixture_mode()
                || self.break_ui_mode(cx) != BreakUiMode::Normal
            {
                return;
            }
            let ent = local_ui_entity(&self.window_id, cx);
            let (kind, bin, model_raw, options) = {
                let e = &ent.read(cx).engines;
                let k = e.mlx.selected_kind;
                (
                    k,
                    e.mlx
                        .detection
                        .binaries
                        .iter()
                        .find(|b| b.kind == k)
                        .cloned(),
                    read_input_trimmed(&e.mlx.model_path, cx),
                    e.mlx.options.clone(),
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
                s.engines.mlx.runtime_gen = s.engines.mlx.runtime_gen.saturating_add(1);
                s.engines.mlx.error = None;
                s.engines.mlx.phase =
                    ManagedMlxPhase::Starting(kind, label.clone(), "Launching…".into());
                s.engines.mlx.handle = Some(handle);
                cx.notify();
                s.engines.capture_run(&ent, |e| e.mlx.runtime_gen)
            });
            let svc_gen = sess.service_generation;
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
                        this.service.set_managed_mlx_endpoint(None);
                        this.clear_approved_route_if_matching(
                            dead_url,
                            "Cleared stopped runtime route.",
                            cx,
                        );
                        cx.notify();
                    });
                };
                let runtime = service.runtime_bridge().handle();
                let launch_options = options.clone();
                let spawned = cx
                    .background_executor()
                    .spawn(async move {
                        let strategy = service.local_inference_policy().speculative_mode;
                        spawn_managed_mlx_process(
                            &bin,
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
                    e.mlx.phase = ManagedMlxPhase::Starting(kind, label.clone(), stage);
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
                    let (exited, health) = poll_mlx_bg(&poll, port, true, cx).await;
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
                            let (ml, cn) = (label.clone(), Arc::clone(&cancel));
                            let probe_omlx = kind == ManagedMlxKind::Omlx;
                            let (served, ver) = if let Some(connection) = client.clone() {
                                match runtime
                                    .spawn(async move {
                                        connection.served_model(kind, &options).await
                                    })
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
                                cx.background_executor()
                                    .spawn(async move {
                                        discover_loopback_model_id(port, &ml, probe_omlx, &cn)
                                    })
                                    .await
                            };
                            let info = RunningMlx {
                                kind,
                                port,
                                pid,
                                served_model_id: served.clone(),
                                server_version: ver.or(health.version),
                                health: "ready".into(),
                                last_checked: chrono::Utc::now().format("%H:%M:%S UTC").to_string(),
                            };
                            let ep = cloak_desktop_service::ManagedLoopbackEndpoint {
                                base_url: info.base_url(),
                                kind_label: kind.label().to_owned(),
                                model_label: label.clone(),
                                served_model_id: served,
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
                                e.mlx.phase =
                                    ManagedMlxPhase::Starting(kind, label.clone(), stage.into());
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
            let svc_gen = {
                let sess = self.session.read(cx);
                if sess.locked || self.service.is_fixture_mode() || self.is_any_break_ui_active(cx)
                {
                    return;
                }
                sess.service_generation
            };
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
                    !e.mlx.is_busy() && e.mlx.selected_kind == ManagedMlxKind::MlxServe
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
                            if !m.is_busy() {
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
            let live = (break_mode == BreakUiMode::Normal).then_some(&ui.engines);
            let has_live = live.is_some();
            let probed = ui.engines.mlx.probed;
            let probing = live.is_some_and(|s| s.mlx.probing);
            let det = live.map(|s| s.mlx.detection.clone()).unwrap_or_default();
            let selected = ui.engines.mlx.selected_kind;
            let options = live.map(|e| e.mlx.options.clone()).unwrap_or_default();
            let phase = live.map(|s| s.mlx.phase.clone()).unwrap_or_default();
            let model_inp = ui.engines.mlx.model_path.clone();
            let has_model_path = !read_input_trimmed(&model_inp, cx).is_empty();
            let picks = Self::collect_mlx_model_picks(ui, break_mode);
            let active_bin = det.binaries.iter().find(|b| b.kind == selected);
            let bin_ready = active_bin.is_some_and(|b| b.pin_error.is_none());
            let is_running = phase.is_busy();
            let ctrl_dis = locked || fixture || !has_live;
            let sel_dis = ctrl_dis || is_running;
            let choose_first = !sel_dis && bin_ready && !has_model_path;
            let can_start = !sel_dis && bin_ready && has_model_path;
            let (badge, tone, detail) = phase.status_summary();
            let checked_suffix = live
                .and_then(|s| s.mlx.last_checked.as_deref())
                .map(|ts| format!(" · Last checked {ts}"))
                .unwrap_or_default();
            let engine_sub = if fixture && break_mode == BreakUiMode::Normal {
                "Offline fixture mode active — host runtime detection is skipped.".into()
            } else if let Some(b) = active_bin {
                match &b.pin_error {
                    Some(pe) => format!("{} — blocked: {pe}{checked_suffix}", b.path.display()),
                    None => format!(
                        "Installed · {} · {}{checked_suffix}",
                        b.source_label,
                        b.path.display()
                    ),
                }
            } else if probing {
                "Checking installed engines…".into()
            } else if probed && break_mode == BreakUiMode::Normal {
                format!("{} is not installed.{checked_suffix}", selected.label())
            } else {
                "Not checked yet (click Detect Runtimes).".into()
            };
            let running_ep = phase.running_endpoint();
            let stop_url = running_ep.as_ref().map(|(_, u)| u.clone());
            let is_routed = running_ep.as_ref().is_some_and(|(_, u)| {
                ui.engines.config.approved_server_url.as_deref() == Some(u.as_str())
                    && ui.engines.config.routing_enabled
            });
            let mlx_notice = live.and_then(|s| s.mlx.notice.clone());
            let mlx_err = live
                .and_then(|s| s.mlx.error.clone())
                .filter(|msg| msg != &detail);
            let pack_notice = has_live
                .then(|| RuntimePacksGlobal::notice(&self.window_id, cx))
                .flatten();
            let pack_notice = pack_notice.map(|msg| {
                self.render_runtime_pack_notice_banner("mlx-pack-notice-dismiss", msg, cx)
                    .into_any_element()
            });
            let bin_blocked = active_bin.is_some_and(|b| b.pin_error.is_some());
            let settled_missing = active_bin.is_none() && !probing;
            let needs_install = has_live && !fixture && settled_missing;
            let needs_pack_setup = has_live && !fixture && (bin_blocked || settled_missing);
            let detect_kind = if needs_pack_setup {
                Btn::Primary
            } else {
                Btn::Ghost
            };
            let setup_rows: Vec<AnyElement> = if needs_pack_setup
                && selected != ManagedMlxKind::Omlx
            {
                let pack = if selected == ManagedMlxKind::TensorFold {
                    "tensorfold"
                } else {
                    "mlx_serve"
                };
                let sess = self.session.read(cx).clone();
                vec![self.render_inline_runtime_pack_row(pack, "engine-install", &sess, cx)]
            } else if needs_install {
                let install_cmd =
                    "brew tap jundot/omlx https://github.com/jundot/omlx && brew install omlx";
                let copy_btn = Btn::of(
                    "mlx-copy-install-cmd",
                    "Copy Command",
                    Btn::Ghost,
                    locked,
                    cx.listener(move |t, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(install_cmd.to_owned()));
                        t.update_local_ui(cx, |s| {
                            s.engines.mlx.error = None;
                            s.engines.mlx.notice = Some(format!(
                                "Copied {} Homebrew install command to clipboard.",
                                selected.label()
                            ));
                        });
                    }),
                );
                vec![
                    Row::selectable(
                        "mlx-step-1-install",
                        format!("Step 1 · Install {} via Homebrew", selected.label()),
                        install_cmd,
                        true,
                        copy_btn,
                        cx,
                    ),
                    Row::kv_sub(
                        "Step 2 · Detect & Launch",
                        format!(
                            "After installing {}, click Detect Runtimes above, choose a local MLX \
                             model folder below, and click Start.",
                            selected.label()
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
                                    if m.selected_kind != kind && !m.is_busy() {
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
                            generation: |e| e.mlx.runtime_gen(),
                            busy: |e| e.mlx.is_busy(),
                        },
                        sel_dis,
                        cx,
                    )
                    .when(choose_first, |b| b.primary()),
                )
                .child(Btn::v_primary(
                    "mlx-runtime-start-btn",
                    "Start",
                    !can_start,
                    |t, cx| t.start_managed_mlx_runtime(cx),
                    cx,
                ))
                .child(Btn::view(
                    "mlx-runtime-stop-btn",
                    "Stop",
                    Btn::Danger,
                    !is_running,
                    move |t, cx| {
                        t.update_local_ui(cx, |s| s.engines.mlx.stop());
                        t.service.set_managed_mlx_endpoint(None);
                        t.clear_approved_route_if_matching(
                            stop_url.clone(),
                            "Local runtime stopped.",
                            cx,
                        );
                    },
                    cx,
                ))
                .when_some(running_ep, |bar, (kind, url)| {
                    let kind_lbl = kind.label();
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
                            use cloak_desktop_service::domains::local_runtime::{
                                MANAGED_MLX_KIND, MANAGED_TENSORFOLD_KIND,
                            };
                            c.approved_server_kind = Some(
                                match kind {
                                    ManagedMlxKind::TensorFold => MANAGED_TENSORFOLD_KIND,
                                    ManagedMlxKind::MlxServe => MANAGED_MLX_KIND,
                                    ManagedMlxKind::Omlx => kind_lbl,
                                }
                                .to_owned(),
                            );
                            c.routing_enabled = true;
                            Ok(format!("Activated {kind_lbl} ({canon}) for local chat."))
                        },
                        cx,
                    ))
                });

            let streaming = options.stream_experts;
            let file_name = options
                .glp
                .as_deref()
                .and_then(|p| p.file_name())
                .map(|p| p.to_string_lossy().into_owned());
            let model_bar = UiSurface::bar()
                .when_some(model_inp.as_ref(), |el, inp| {
                    el.child(UiSurface::flex_input(
                        "mlx-model-path-input",
                        120.,
                        inp,
                        sel_dis,
                    ))
                })
                .child(div().flex_shrink_0().child(controls));
            FormPageBuilder::new("studio-mlx-managed-root")
                .bare_section("studio-mlx-managed-group", cx)
                .view_action(
                    "Local engine",
                    detail,
                    (
                        "mlx-runtime-detect-btn",
                        Format::pick(probing, "Detecting…", "Detect Runtimes"),
                        detect_kind,
                        probing || ctrl_dis,
                    ),
                    |t, cx| t.trigger_mlx_detection_with_feedback(true, cx),
                    cx,
                )
                .sub("Runtime", engine_sub, kind_strip, cx)
                .rows(engine_notice(
                    "mlx-runtime-notice",
                    NoticeTone::InfoBlue,
                    "Local engine",
                    mlx_notice,
                    cx,
                ))
                .rows(pack_notice)
                .rows(setup_rows)
                .when(!det.skipped_symlinks.is_empty(), |f| {
                    f.row(UiSurface::quiet(
                        format!(
                            "Skipped symlinked runtime paths: {}",
                            det.skipped_symlinks.join(", ")
                        ),
                        cx,
                    ))
                })
                .rows(engine_notice(
                    "mlx-runtime-err",
                    NoticeTone::ErrorRed,
                    "Managed Runtime Error",
                    mlx_err,
                    cx,
                ))
                .row(model_bar)
                .rows(
                    Self::model_quick_picks("mlx-quick-pick", 30, picks, &model_inp, sel_dis, cx)
                        .map(IntoElement::into_any_element),
                )
                .when(selected == ManagedMlxKind::MlxServe && bin_ready && has_model_path, |f| {
                    let stream = cloak_platform::PlatformCapabilities::current().is_macos().then(|| Btn::view(
                        "mlx-stream-experts", "Stream experts", choice_kind(streaming), sel_dis,
                        move |t, cx| t.update_local_ui(cx, |s| s.engines.mlx.options.stream_experts = !streaming),
                        cx,
                    ).toggled(streaming).tooltip("Load experts from disk as needed on supported models."));
                    let clear = file_name.is_some();
                    let vector = Btn::view(
                        "mlx-glp-vector", Format::pick(clear, "Clear GLP", "Choose GLP…"),
                        Btn::Secondary, sel_dis,
                        move |t, cx| {
                            if clear {
                                t.update_local_ui(cx, |s| s.engines.mlx.options.glp = None);
                            } else {
                                t.choose_glp(cx);
                            }
                        },
                        cx,
                    ).tooltip("Use a GGUF control vector with Qwen4 or DeepSeek V4.1 for this session.");
                    let controls = UiSurface::row_wrap().children(stream).child(vector);
                    f.sub("Session options", file_name.unwrap_or_default(), controls, cx)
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
