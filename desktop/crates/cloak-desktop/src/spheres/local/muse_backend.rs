//! 3-OS-unified UI controller for managed Meta `muse-inference` (ExecuTorch) local
//! text/vision/video decoding.
//!
//! Zero raw `#[cfg(target_os)]` or `cfg!(target_os)` in this UI module: all platform capability
//! gating flows through `cloak_platform::PlatformCapabilities::muse_inference_backend` and all
//! process confinement lives in `cloak_desktop_service::domains::muse_inference`.

use super::*;
use crate::state::CloakSphere;
use cloak_desktop_service::{
    MuseInferenceDetectionReport, MuseInferenceLaunchOptions, detect_muse_inference_readonly,
    spawn_managed_muse_inference,
};
use cloak_platform::PlatformCapabilities;
use cloak_ui_kit::{Btn, Format, InputCap, NoticeTone, Row, StatusPill, UiSurface};

const MUSE_START_TIMEOUT: Duration = Duration::from_secs(120);
const MUSE_POLL_INTERVAL: Duration = Duration::from_millis(400);
const MUSE_HEALTH_INTERVAL: Duration = Duration::from_secs(5);

pub(crate) struct ManagedMuseHandle {
    cancel: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    _job: Option<ProcessJobObject>,
    tmp_dir: Option<PathBuf>,
}

impl Drop for ManagedMuseHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        terminate_child_async(&self.child, self.tmp_dir.take());
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ManagedMusePhase {
    #[default]
    Stopped,
    Starting {
        port: u16,
        model_label: String,
        stage: String,
    },
    Running {
        port: u16,
        base_url: String,
        pid: u32,
        model_label: String,
        served_model_id: String,
        health: String,
        export_has_vision: Option<bool>,
        last_checked: String,
    },
    Failed(String),
}

pub(crate) struct MuseBackendState {
    pub probe_gen: u64,
    pub runtime_gen: u64,
    pub probed: bool,
    pub probing: bool,
    pub detection: MuseInferenceDetectionReport,
    pub disable_dflash: bool,
    pub phase: ManagedMusePhase,
    pub handle: Option<ManagedMuseHandle>,
    pub error: Option<String>,
}

impl Default for MuseBackendState {
    fn default() -> Self {
        Self {
            probe_gen: 1,
            runtime_gen: 1,
            probed: false,
            probing: false,
            detection: MuseInferenceDetectionReport::default(),
            disable_dflash: false,
            phase: ManagedMusePhase::Stopped,
            handle: None,
            error: None,
        }
    }
}

impl MuseBackendState {
    pub(crate) fn init_input(window: &mut Window, cx: &mut App) -> Option<Entity<InputState>> {
        PlatformCapabilities::current()
            .supports_muse_inference()
            .then(|| {
                cx.new(|cx| {
                    InputCap::capped_input(
                        window,
                        cx,
                        "Optional .pte / .ptn export folder (leave blank for pulled glimmer_1_5)",
                        4_096,
                    )
                })
            })
    }

    pub(crate) fn runtime_gen(&self) -> u64 {
        self.runtime_gen
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            ManagedMusePhase::Starting { .. } | ManagedMusePhase::Running { .. }
        )
    }

    pub(crate) fn needs_probe(&self) -> bool {
        PlatformCapabilities::current().supports_muse_inference() && !self.probed && !self.probing
    }

    pub(crate) fn stop(&mut self) {
        self.runtime_gen = self.runtime_gen.saturating_add(1);
        self.handle = None;
        self.phase = ManagedMusePhase::Stopped;
        self.error = None;
    }

    pub(crate) fn cancel_all(&mut self) {
        self.probe_gen = self.probe_gen.saturating_add(1);
        self.probing = false;
        self.stop();
    }

    fn record_health(&mut self, probe: HealthProbeInfo) {
        if let ManagedMusePhase::Running {
            ref mut health,
            ref mut last_checked,
            ..
        } = self.phase
        {
            *health = probe.status.unwrap_or_else(|| "unreachable".into());
            *last_checked = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
        }
    }
}

fn discover_muse_served_model_id(port: u16, cancel: &AtomicBool) -> String {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    LoopbackProbe::managed(addr, cancel)
        .json("/v1/models", MAX_HEALTH_BODY_BYTES)
        .and_then(|root| {
            root["data"]
                .as_array()?
                .iter()
                .find_map(model_id)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "glimmer_1_5".to_owned())
}

impl WorkspaceWindow {
    fn is_local_servers_visible_for_muse(&self, cx: &App) -> bool {
        self.active_sphere == CloakSphere::Local
            && cx
                .try_global::<crate::spheres::local::state::LocalWorkspaceGlobal>()
                .and_then(|g| g.windows.get(&self.window_id))
                .is_some_and(|e| {
                    let s = e.read(cx);
                    s.active_page == crate::spheres::local::registry::LocalPage::Models
                        && s.studio_tab == StudioToolTab::LocalServers
                })
    }

    pub(in crate::spheres::local::engines) fn trigger_muse_detection(
        &self,
        cx: &mut Context<Self>,
    ) {
        if !PlatformCapabilities::current().supports_muse_inference()
            || self.session.read(cx).locked
            || self.service.is_fixture_mode()
            || self.is_any_break_ui_active(cx)
        {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.muse.probe_gen,
            |s| {
                s.engines.muse.probing = true;
                s.engines.muse.error = None;
            },
            |data_dir| detect_muse_inference_readonly(&data_dir),
            |s, rep, _| {
                s.engines.muse.probed = true;
                s.engines.muse.probing = false;
                s.engines.muse.detection = rep;
            },
            cx,
        );
    }

    fn start_managed_muse_runtime(&self, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        let ent = local_ui_entity(&self.window_id, cx);
        if sess.locked
            || self.service.is_fixture_mode()
            || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return;
        }
        let engines = &ent.read(cx).engines;
        let (disable_dflash, bin) = (
            engines.muse.disable_dflash,
            engines.muse.detection.binary.clone(),
        );
        let model_raw = read_input_trimmed(&engines.inputs.muse_model_path, cx);
        let Some(bin) = bin else {
            return ent.update(cx, |s, cx| {
                s.engines.muse.error = Some(
                    "muse-inference CLI is not installed yet. Install it and click Detect Runtime."
                        .into(),
                );
                cx.notify();
            });
        };
        let model_path = (!model_raw.is_empty()).then(|| expand_tilde(&model_raw));
        let model_label = model_path
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned))
            .unwrap_or_else(|| "glimmer_1_5 (default export)".to_owned());
        let data_dir = self.service.data_dir();
        let cancel = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let run = ent.update(cx, |s, cx| {
            s.engines.muse.stop();
            s.engines.muse.runtime_gen = s.engines.muse.runtime_gen.saturating_add(1);
            s.engines.muse.error = None;
            s.engines.muse.phase = ManagedMusePhase::Starting {
                port: 0,
                model_label: model_label.clone(),
                stage: "Launching confined muse-inference server…".into(),
            };
            s.engines.muse.handle = Some(ManagedMuseHandle {
                cancel: Arc::clone(&cancel),
                child: Arc::clone(&child_slot),
                _job: None,
                tmp_dir: None,
            });
            cx.notify();
            s.engines.capture_run(&ent, |e| e.muse.runtime_gen)
        });
        let expected_svc_gen = sess.service_generation;
        let cancel_spawn = Arc::clone(&cancel);
        let opts = MuseInferenceLaunchOptions {
            model_path,
            disable_dflash,
        };
        cx.spawn(async move |weak_self, cx| {
            let fail_muse = |msg: String, cx: &mut AsyncApp| {
                run.update(cx, |engines| {
                    engines.muse.handle = None;
                    engines.muse.phase = ManagedMusePhase::Failed(msg.clone());
                    engines.muse.error = Some(msg);
                });
                let _ = weak_self.update(cx, |_, cx| cx.notify());
            };
            let spawn_res = cx
                .background_executor()
                .spawn(async move {
                    if cancel_spawn.load(Ordering::Acquire) {
                        return Err("Cancelled before launch.".into());
                    }
                    spawn_managed_muse_inference(&bin, &opts, &data_dir)
                })
                .await;
            let spawned = match spawn_res {
                Ok(s) => s,
                Err(err) => return fail_muse(err, cx),
            };
            let (pid, port, base_url, tmp_dir, export_has_vision, final_label) = (
                spawned.child.id(),
                spawned.port,
                spawned.base_url,
                spawned.tmp_dir,
                spawned.export_has_vision,
                spawned.model_label,
            );
            let job = ProcessJobObject::attach_pid(pid).ok();
            *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(spawned.child);
            let installed = run.install(&weak_self, expected_svc_gen, &cancel, cx, |engines| {
                let handle = engines.muse.handle.as_mut()?;
                handle._job = job;
                handle.tmp_dir = Some(tmp_dir.clone());
                engines.muse.phase = ManagedMusePhase::Starting {
                    port,
                    model_label: final_label.clone(),
                    stage: format!("Loading ExecuTorch weights on 127.0.0.1:{port}…"),
                };
                Some(())
            });
            if !installed {
                terminate_child_async(&child_slot, Some(tmp_dir));
                return;
            }
            let _ = weak_self.update(cx, |_, cx| cx.notify());

            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let deadline = Instant::now() + MUSE_START_TIMEOUT;
            let poll_child = |check_health: bool, cx: &AsyncApp| {
                let (child, cancel) = (Arc::clone(&child_slot), Arc::clone(&cancel));
                cx.background_executor().spawn(async move {
                    let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(exit) = guard.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
                        *guard = None;
                        return (Some(exit.to_string()), None);
                    }
                    drop(guard);
                    let health =
                        check_health.then(|| LoopbackProbe::managed(addr, &cancel).health());
                    (None, health)
                })
            };
            let mut ready = false;
            while Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let (exited, health) = poll_child(true, cx).await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Some(code) = exited {
                    return fail_muse(
                        format!(
                            "muse-inference exited before becoming ready ({code}). \
                             Verify your macOS 26.2+ / GPU driver and pulled export."
                        ),
                        cx,
                    );
                }
                if health.unwrap_or_default().status.as_deref() == Some("ready") {
                    let cn = Arc::clone(&cancel);
                    let served = cx
                        .background_executor()
                        .spawn(async move { discover_muse_served_model_id(port, &cn) })
                        .await;
                    let ts = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
                    run.update(cx, |engines| {
                        engines.muse.phase = ManagedMusePhase::Running {
                            port,
                            base_url: base_url.clone(),
                            pid,
                            model_label: final_label.clone(),
                            served_model_id: served,
                            health: "ready".into(),
                            export_has_vision,
                            last_checked: ts,
                        };
                    });
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    ready = true;
                    break;
                }
                cx.background_executor().timer(MUSE_POLL_INTERVAL).await;
            }
            if !ready {
                return fail_muse(
                    "Timed out waiting for muse-inference /health 200 ready.".into(),
                    cx,
                );
            }
            loop {
                cx.background_executor().timer(MUSE_HEALTH_INTERVAL).await;
                if cancel.load(Ordering::Acquire) || !run.active(cx, |e| e.muse.handle.is_some()) {
                    return;
                }
                let visible = weak_self
                    .read_with(cx, |this, cx| this.is_local_servers_visible_for_muse(cx))
                    .unwrap_or(false);
                let (exited, health) = poll_child(visible, cx).await;
                if let Some(code) = exited {
                    return fail_muse(format!("muse-inference exited unexpectedly ({code})."), cx);
                }
                if let Some(h) = health {
                    run.update(cx, |e| e.muse.record_health(h));
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                }
            }
        })
        .detach();
    }

    fn check_managed_muse_health_now(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || self.service.is_fixture_mode() || self.is_any_break_ui_active(cx) {
            return;
        }
        let expected_svc_gen = sess.service_generation;
        let ent = local_ui_entity(&self.window_id, cx);
        let engines = &ent.read(cx).engines;
        let (Some(handle), ManagedMusePhase::Running { port, .. }) =
            (&engines.muse.handle, &engines.muse.phase)
        else {
            return;
        };
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, *port));
        self.spawn_engine_probe(
            expected_svc_gen,
            Arc::clone(&handle.cancel),
            engines.capture_run(&ent, |e| e.muse.runtime_gen),
            move |_, cancel| LoopbackProbe::managed(addr, cancel).health(),
            |engines, probe| engines.muse.record_health(probe),
            cx,
        );
    }

    pub(in crate::spheres::local::engines) fn render_managed_muse_section(
        &self,
        locked: bool,
        fixture: bool,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let caps = PlatformCapabilities::current();
        if !caps.supports_muse_inference() {
            return UiSurface::group_rows(
                "studio-muse-managed-group",
                [Row::kv_sub(
                    "Managed Local Video Runtime (muse-inference · ExecuTorch)",
                    caps.muse_inference_install_hint(),
                    "macOS arm64 & Linux x86_64",
                    cx,
                )],
                cx,
            )
            .into_any_element();
        }

        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let live = (break_mode == BreakUiMode::Normal).then_some(&ui.engines);
        let has_live = live.is_some();
        let probing = live.is_some_and(|s| s.muse.probing);
        let det = live.map(|s| s.muse.detection.clone()).unwrap_or_default();
        let disable_dflash = ui.engines.muse.disable_dflash;
        let muse_probed = ui.engines.muse.probed;
        let muse_err = live.and_then(|s| s.muse.error.clone());
        let phase = live.map(|s| s.muse.phase.clone()).unwrap_or_default();
        let model_inp = ui.engines.inputs.muse_model_path.clone();
        let approved_url = ui.engines.config.approved_server_url.clone();
        let routing_enabled = ui.engines.config.routing_enabled;
        let is_running = matches!(
            phase,
            ManagedMusePhase::Starting { .. } | ManagedMusePhase::Running { .. }
        );
        let controls_disabled = locked || fixture || !has_live;
        let can_start = !controls_disabled && !is_running && det.binary.is_some();

        let (status_badge, status_tone, status_detail) = match &phase {
            ManagedMusePhase::Stopped => (
                "Stopped",
                NoticeTone::Neutral,
                format!(
                    "{} Strictly bound to 127.0.0.1 with offline env (zero cloud upload). \
                     Stops automatically on Lock or close.",
                    caps.muse_inference_video_pipeline_label()
                ),
            ),
            ManagedMusePhase::Starting {
                model_label, stage, ..
            } => (
                "Starting",
                NoticeTone::SecurityOrange,
                format!("muse-inference · {model_label} · {stage}"),
            ),
            ManagedMusePhase::Running {
                base_url,
                pid,
                served_model_id,
                health,
                export_has_vision,
                last_checked,
                ..
            } => {
                let vision_note = match export_has_vision {
                    Some(true) => "vision+video ready",
                    Some(false) => "text-only export (no pos_embed.bin)",
                    None => "default export",
                };
                (
                    Format::pick(health == "ready", "Running", "Degraded"),
                    if health == "ready" {
                        NoticeTone::LiveGreen
                    } else {
                        NoticeTone::SecurityOrange
                    },
                    format!(
                        "muse-inference (PID {pid}) · {base_url} · model {served_model_id} · \
                         {vision_note} · health: {health} (checked {last_checked})"
                    ),
                )
            }
            ManagedMusePhase::Failed(msg) => ("Failed", NoticeTone::ErrorRed, msg.clone()),
        };

        let install_sub = if fixture && break_mode == BreakUiMode::Normal {
            "Offline fixture mode active — host runtime detection is skipped.".into()
        } else if let Some(ref b) = det.binary {
            format!("Installed · {} · {}", b.source_label, b.path.display())
        } else if muse_probed && break_mode == BreakUiMode::Normal {
            det.install_hint.clone()
        } else {
            "Not checked yet (click Detect Runtime).".into()
        };

        let mut rows: Vec<AnyElement> = vec![
            Row::view_action(
                "Managed Local Video & Vision Runtime (muse-inference · ExecuTorch)",
                status_detail,
                (
                    "muse-runtime-detect-btn",
                    Format::pick(probing, "Detecting…", "Detect Runtime"),
                    Btn::Ghost,
                    probing || controls_disabled,
                ),
                |this, cx| this.trigger_muse_detection(cx),
                cx,
            ),
            Row::sub(
                "Installation & Speculative Decoding",
                install_sub,
                UiSurface::row_wrap()
                    .child(StatusPill::label(status_badge, status_tone, cx))
                    .child(Btn::view(
                        "muse-dflash-toggle",
                        Format::pick(disable_dflash, "DFlash2: Off", "DFlash2: On"),
                        choice_kind(!disable_dflash),
                        locked || is_running || !has_live,
                        |this, cx| {
                            this.update_local_ui(cx, |s| {
                                s.engines.muse.disable_dflash = !s.engines.muse.disable_dflash;
                            });
                        },
                        cx,
                    )),
                cx,
            ),
        ];

        if !det.skipped_symlinks.is_empty() {
            rows.push(
                UiSurface::quiet(
                    format!(
                        "Skipped untrusted symlinked muse-inference paths: {}",
                        det.skipped_symlinks.join(", ")
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        rows.extend(engine_notice(
            "muse-runtime-err",
            NoticeTone::ErrorRed,
            "muse-inference Error",
            muse_err,
            cx,
        ));

        let running_url = match &phase {
            ManagedMusePhase::Running { base_url, .. } => Some(base_url.clone()),
            _ => None,
        };
        let stop_clear_url = running_url.clone();
        let is_routed = running_url
            .as_deref()
            .is_some_and(|u| approved_url.as_deref() == Some(u))
            && routing_enabled;

        let controls = UiSurface::row_wrap()
            .child(Self::path_button(
                "muse-model-browse-btn",
                "Export Folder…",
                EnginePath::Muse,
                locked || is_running || !has_live,
                cx,
            ))
            .child(Btn::view(
                "muse-runtime-start-btn",
                "Start",
                Btn::Primary,
                !can_start,
                |this, cx| this.start_managed_muse_runtime(cx),
                cx,
            ))
            .child(Btn::view(
                "muse-runtime-stop-btn",
                "Stop",
                Btn::Danger,
                !is_running,
                move |this, cx| {
                    this.update_local_ui(cx, |s| s.engines.muse.stop());
                    if let Some(stopped_url) = stop_clear_url.clone()
                        && local_ui_entity(&this.window_id, cx)
                            .read(cx)
                            .engines
                            .config
                            .approved_server_url
                            .as_deref()
                            == Some(stopped_url.as_str())
                    {
                        this.mutate_engines_config_async(
                            move |config| {
                                if config.approved_server_url.as_deref()
                                    == Some(stopped_url.as_str())
                                {
                                    config.approved_server_url = None;
                                    config.approved_server_kind = None;
                                    config.routing_enabled = false;
                                }
                                Ok("Stopped managed muse-inference and cleared its ephemeral route.".into())
                            },
                            cx,
                        );
                    }
                },
                cx,
            ))
            .when_some(running_url, |bar, url| {
                bar.child(Btn::view(
                    "muse-runtime-health-btn",
                    "Check Health",
                    Btn::Ghost,
                    controls_disabled,
                    |this, cx| this.check_managed_muse_health_now(cx),
                    cx,
                ))
                .child(Self::config_button(
                    "muse-runtime-route-btn",
                    Format::pick(is_routed, "Active for Local Video", "Use for Local Video"),
                    choice_kind(!is_routed),
                    is_routed || controls_disabled,
                    move |config| {
                        let Some(canon) = canonicalize_loopback_to_numeric(&url) else {
                            return Err("Refused non-loopback URL.".into());
                        };
                        config.approved_server_url = Some(canon.clone());
                        config.approved_server_kind = Some("muse-inference".into());
                        config.routing_enabled = true;
                        Ok(format!(
                            "Activated muse-inference ({canon}) for local private MP4 video & vision chat."
                        ))
                    },
                    cx,
                ))
            });
        rows.push(
            UiSurface::input_bar("muse-model-path-input", model_inp.as_ref(), controls)
                .into_any_element(),
        );
        UiSurface::group_rows("studio-muse-managed-group", rows, cx).into_any_element()
    }
}
