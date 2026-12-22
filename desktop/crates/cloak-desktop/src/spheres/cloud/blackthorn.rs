//! Blackthorn setup, local bridge controls and live verification evidence.

use super::detail::{ProviderPanel, cloud_action, redacted_error};
use super::schema::{BLACKTHORN_PINNED_MPC_PARTIES, CloudProviderKey, CloudTab};
use super::state::{
    CloudPostureStamp, CloudSphereGlobal, CloudUiState, discover_live_tor_proxy_in,
};
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::state::{Readiness, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use cloak_core::{
    BLACKTHORN_CLI_DOWNLOAD_BASE, BLACKTHORN_CVM_DOCS_URL, BlackthornCliVerifyReport,
    BlackthornConnectionMode, blackthorn_cli_platform_asset, detect_blackthorn_cli_in,
    run_blackthorn_cli_verify_in, validate_blackthorn_port,
};
use cloak_desktop_service::{BlackthornBridgeStatus, DesktopService, RuntimeBridge};
use cloak_ui_kit::{
    ActionBar, Btn, CopySecretButton, FormPageBuilder, Format, InputCap, NoticeTone, PostureBanner,
    Row, UiSurface,
};
use gpui_kit::component::{
    Disableable as _,
    input::{Input, InputEvent},
    link::Link,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;

pub(super) async fn verify_hardware(
    runtime: &RuntimeBridge,
    data_dir: PathBuf,
    live: CloudPostureStamp,
) -> Result<Option<BlackthornCliVerifyReport>, String> {
    let handle = runtime.handle();
    let dir = data_dir.clone();
    let cli = handle
        .spawn_blocking(move || detect_blackthorn_cli_in(Some(&dir)))
        .await
        .map_err(|_| "CLI detection was interrupted. Try again.")?;
    if !cli.installed || !cli.supports_full_attestation {
        return Ok(None);
    }
    // Cancelling a probe during discovery must not leave a queued verification behind.
    handle
        .spawn_blocking(move || {
            run_blackthorn_cli_verify_in(Some(&data_dir), live.effective_profile, live.offline)
                .map(Some)
                .map_err(|err| Format::end_truncate(&redacted_error(err), 240))
        })
        .await
        .map_err(|_| "Verification was interrupted. Try again.")?
}

async fn install_blackthorn_cli_action(
    service: DesktopService,
    live: CloudPostureStamp,
    via_tor: bool,
) -> Result<String, String> {
    let dir = service.data_dir();
    let proxy = discover_live_tor_proxy_in(&dir, live.tor_available);
    if via_tor && proxy.is_none() {
        return Err("Start Tor before installing the Blackthorn CLI.".into());
    }
    cloak_core::install_blackthorn_cli(
        &dir,
        live.effective_profile,
        live.offline,
        via_tor,
        proxy.as_deref(),
    )
    .await
    .map_err(redacted_error)?;
    let handle = service.runtime_bridge().handle();
    let cli = handle
        .spawn_blocking(move || service.refresh_blackthorn_cli_info_blocking())
        .await
        .map_err(|_| "Could not check the installed CLI. Try again.")?;
    if !cli.installed || !cli.supports_full_attestation {
        return Err("Could not confirm the installed Blackthorn CLI version. Try again.".into());
    }
    Ok("Blackthorn CLI installed. Verify the policy and bridge to check the GPU.".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BridgeAction {
    Install,
    Start,
}

impl WorkspaceWindow {
    fn refresh_blackthorn_cli_once(&self, cx: &mut Context<Self>) {
        // Claim the scan after rendering, including when multiple frames queued a refresh.
        cx.spawn(async move |weak, cx| {
            let Ok(Some(service)) = weak.update(cx, |this, cx| {
                if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                    return None;
                }
                let st = this.cloud_state_mut(cx);
                if st.blackthorn_cli_probe_started
                    || st.active_tab != CloudTab::Provider(CloudProviderKey::Blackthorn)
                {
                    return None;
                }
                st.blackthorn_cli_probe_started = true;
                Some(this.service.clone())
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move { service.refresh_blackthorn_cli_info_blocking() })
                .await;
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn run_blackthorn_action(&self, action: BridgeAction, cx: &mut Context<Self>) {
        self.ensure_cloud_session_observer(cx);
        self.sync_cloud_jobs(cx);
        let Some((ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        if ui.active_tab != CloudTab::Provider(CloudProviderKey::Blackthorn) || ui.blackthorn_busy()
        {
            return;
        }
        let (service, via_tor) = (self.service.clone(), ui.blackthorn_via_tor);
        let st = self.cloud_state_mut(cx);
        st.blackthorn_op_gen = st.blackthorn_op_gen.saturating_add(1);
        let slot = st.blackthorn_op_abort.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| this.cloud_guard(cx, live, |st| st.blackthorn_op_gen),
            async move {
                if action == BridgeAction::Install {
                    return install_blackthorn_cli_action(service, live, via_tor).await;
                }
                service
                    .runtime_bridge()
                    .handle()
                    .spawn_blocking(move || {
                        service.start_blackthorn_bridge_blocking(
                            live.service_generation,
                            live.policy_epoch,
                        )
                    })
                    .await
                    .map_err(|_| "Bridge startup was interrupted. Try again.")?
                    .map(|status| format!("Local bridge connected on 127.0.0.1:{}.", status.port))
                    .map_err(|err| Format::end_truncate(&redacted_error(err), 240))
            },
            move |this, result, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.blackthorn_install_busy = false;
                    st.blackthorn_bridge_busy = false;
                    if result.is_ok() && action == BridgeAction::Install {
                        st.clear_blackthorn_checks();
                    }
                    st.set_notice(result.unwrap_or_else(|err| err), live);
                });
            },
        );
        if started {
            self.update_cloud_ui(cx, |st| {
                st.blackthorn_install_busy = action == BridgeAction::Install;
                st.blackthorn_bridge_busy = action == BridgeAction::Start;
                st.status_notice = None;
                if st.blackthorn_bridge_busy {
                    st.provider_health.remove(&CloudProviderKey::Blackthorn);
                }
            });
        }
    }

    fn copy_blackthorn_command(&self, wsl: bool, cx: &mut Context<Self>) {
        let Some((ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        let port = ui.blackthorn_loopback_port;
        let command = if wsl {
            let base = BLACKTHORN_CLI_DOWNLOAD_BASE;
            format!(
                "v=$(curl -fsS {base}/latest | tr -d '\\r\\n ') && [ -n \"$v\" ] && \
                 curl -fsSLo blackthorn \"{base}/blackthorn_$(uname -m)_linux_$v\" && \
                 chmod +x blackthorn && ./blackthorn login && ./blackthorn serve --port {port}"
            )
        } else {
            format!("blackthorn login && blackthorn serve --port {port}")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(command));
        let notice = Format::pick(
            wsl,
            "Copied the Blackthorn install and start command for WSL2.",
            "Copied the Blackthorn login and start command.",
        );
        self.update_cloud_ui(cx, |st| st.set_notice(notice, live));
    }

    pub(super) fn render_blackthorn_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = panel.ui;
        let direct_cvm = ui.blackthorn_connection_mode == BlackthornConnectionMode::DirectCvm;
        let status = self.service.blackthorn_bridge_status();
        let sess_locked = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        if !direct_cvm && !status.cli_checked && !ui.blackthorn_cli_probe_started && !sess_locked {
            self.refresh_blackthorn_cli_once(cx);
        }
        let ready = self.provider_readiness(CloudProviderKey::Blackthorn, ui, panel.stamp, cx)
            == Readiness::Ready;
        let mode_disabled = sess_locked || ui.blackthorn_busy() || ui.provider_key.busy;
        let mode_row = Row::sub(
            "Connection Mode",
            Format::pick(
                direct_cvm,
                "Direct CVM API (bt-api.arcium.com/v1 · Intel TDX + Blackwell B300 · no local CLI required).",
                "Local CLI Bridge (blackthorn serve · Sealed GPU-only MPC or client-attested CVM).",
            ),
            UiSurface::row_wrap()
                .child(Btn::view(
                    "blackthorn-mode-direct-cvm-btn",
                    "Direct CVM API",
                    if direct_cvm { Btn::Primary } else { Btn::Ghost },
                    mode_disabled,
                    |this, cx| {
                        if let Some((ui, live)) = this.live_cloud_ctx(cx) {
                            this.save_blackthorn_profile(
                                BlackthornConnectionMode::DirectCvm,
                                ui.blackthorn_loopback_port,
                                ui.blackthorn_via_tor,
                                live,
                                cx,
                            );
                        }
                    },
                    cx,
                ))
                .child(Btn::view(
                    "blackthorn-mode-local-bridge-btn",
                    "Local CLI Bridge",
                    if !direct_cvm {
                        Btn::Primary
                    } else {
                        Btn::Ghost
                    },
                    mode_disabled,
                    |this, cx| {
                        if let Some((ui, live)) = this.live_cloud_ctx(cx) {
                            this.save_blackthorn_profile(
                                BlackthornConnectionMode::LocalBridge,
                                ui.blackthorn_loopback_port,
                                ui.blackthorn_via_tor,
                                live,
                                cx,
                            );
                        }
                    },
                    cx,
                )),
            cx,
        );
        let ext_btn = |id: &'static str, label: &'static str, url: &'static str| {
            Btn::act(
                id,
                label,
                Btn::Ghost,
                cx.listener(move |this, _, window, cx| {
                    open_external_url_confirm_dialog(
                        &this.service,
                        this.window_id.clone(),
                        id,
                        url.to_owned(),
                        window,
                        cx,
                    );
                }),
            )
        };
        let mut links = ActionBar::new("blackthorn-links-bar")
            .padded(true)
            .secondary(ext_btn(
                "blackthorn-portal-btn",
                "Open Arcium Portal",
                cloak_core::BLACKTHORN_PORTAL_URL,
            ))
            .secondary(ext_btn(
                "blackthorn-cvm-docs-btn",
                "CVM Mode Docs",
                BLACKTHORN_CVM_DOCS_URL,
            ))
            .secondary(ext_btn(
                "blackthorn-docs-btn",
                "Open Docs",
                cloak_core::BLACKTHORN_DOCS_URL,
            ));
        if !direct_cvm {
            links = links.secondary(Btn::v_ghost(
                "blackthorn-copy-command-btn",
                "Copy Manual Command",
                |this, cx| this.copy_blackthorn_command(false, cx),
                cx,
            ));
        }
        let mut setup_rows = vec![mode_row];
        if !direct_cvm {
            setup_rows.push(self.blackthorn_cli_row(
                panel,
                &status,
                !ready || ui.blackthorn_busy(),
                cx,
            ));
            setup_rows.push(self.blackthorn_bridge_row(ui, &status, sess_locked, ready, cx));
        }
        setup_rows.push(links.render(cx).into_any_element());
        let setup = UiSurface::group_rows("blackthorn-bridge-panel", setup_rows, cx);
        UiSurface::col()
            .gap_4()
            .child(setup)
            .child(self.blackthorn_config_panel(ui, sess_locked || ui.provider_key.busy, cx))
            .child(if direct_cvm {
                self.blackthorn_cvm_inspector(panel, ready, cx)
            } else {
                self.blackthorn_inspector(panel, ready, cx)
            })
    }

    fn blackthorn_cli_row(
        &self,
        panel: ProviderPanel<'_>,
        status: &BlackthornBridgeStatus,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = panel.ui;
        let native = blackthorn_cli_platform_asset().is_some();
        let cli = &status.cli;
        let subtitle = if !status.cli_checked {
            "Checking for the Blackthorn CLI…".to_owned()
        } else if cli.installed {
            let version = cli.version.as_deref().unwrap_or("Blackthorn CLI");
            let note = Format::pick(
                cli.supports_full_attestation,
                "ready for local GPU sealing",
                "update to version 0.9.1 or later for hardware checks",
            );
            format!("{version} installed · {note}")
        } else if native {
            "Download Arcium’s official Blackthorn CLI into Cloak’s private runtime folder.".into()
        } else {
            format!(
                "Arcium ships prebuilt CLI binaries for macOS and Linux. Install inside WSL2 \
                 and run `blackthorn serve --port {}`.",
                ui.blackthorn_loopback_port
            )
        };
        let actions = if native {
            let label = Format::pick(cli.installed, "Update CLI", "Install CLI");
            UiSurface::row_wrap()
                .child(Btn::view(
                    "blackthorn-install-cli-btn",
                    Format::pick(ui.blackthorn_install_busy, "Installing…", label),
                    Btn::Ghost,
                    disabled || !status.cli_checked,
                    |this, cx| this.run_blackthorn_action(BridgeAction::Install, cx),
                    cx,
                ))
                .when(ui.blackthorn_install_busy, |row| {
                    row.child(Btn::v_ghost(
                        "blackthorn-install-cancel-btn",
                        "Cancel",
                        |this, cx| {
                            let Some(live) = this.live_cloud_stamp(cx) else {
                                return;
                            };
                            this.update_cloud_ui(cx, |st| {
                                st.abort_blackthorn_op();
                                st.set_notice("Cancelled the Blackthorn download.", live);
                            });
                        },
                        cx,
                    ))
                })
        } else {
            UiSurface::row_wrap().child(Btn::v_ghost(
                "blackthorn-copy-wsl-btn",
                "Copy WSL2 Install",
                |this, cx| this.copy_blackthorn_command(true, cx),
                cx,
            ))
        };
        let source = format!("{BLACKTHORN_CLI_DOWNLOAD_BASE}/latest");
        UiSurface::col()
            .gap_0()
            .child(Row::sub("Blackthorn CLI", subtitle, actions, cx))
            .child(
                Link::new("blackthorn-cli-source")
                    .href(source.clone())
                    .px_3()
                    .pb_2()
                    .min_w_0()
                    .text_xs()
                    .child(source),
            )
            .when(
                native && ui.blackthorn_via_tor && !panel.stamp.tor_available,
                |el| {
                    el.child(
                        UiSurface::quiet("Start Tor to check the policy or download the CLI.", cx)
                            .px_3()
                            .pb_2(),
                    )
                },
            )
            .into_any_element()
    }

    fn blackthorn_bridge_row(
        &self,
        ui: &CloudUiState,
        status: &BlackthornBridgeStatus,
        sess_locked: bool,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let port = ui.blackthorn_loopback_port;
        let subtitle = if ui.blackthorn_bridge_busy {
            format!("Connecting to 127.0.0.1:{port}…")
        } else if status.running {
            let owner = Format::pick(status.managed, "managed by Cloak", "external bridge");
            let mut text = format!("Running ({owner}) on 127.0.0.1:{}", status.port);
            if !status.live_models.is_empty() {
                text.push_str(&format!(" · {}", status.live_models.join(", ")));
            }
            text
        } else if let Some(err) = &status.last_error {
            Format::end_truncate(&redacted_error(err), 240)
        } else {
            "Stopped. Start the local bridge using your saved Blackthorn API key above or `blackthorn login`.".into()
        };
        let action = if status.running && status.managed && !ui.blackthorn_bridge_busy {
            Btn::view(
                "blackthorn-bridge-stop-btn",
                "Stop Bridge",
                Btn::Danger,
                sess_locked || ui.blackthorn_bridge_busy,
                |this, cx| {
                    let Some(live) = this.live_cloud_stamp(cx) else {
                        return;
                    };
                    this.service.stop_blackthorn_bridge();
                    this.update_cloud_ui(cx, |st| {
                        if st.provider_health_busy == Some(CloudProviderKey::Blackthorn) {
                            st.abort_in_flight_network_ops();
                        }
                        st.provider_health.remove(&CloudProviderKey::Blackthorn);
                        st.set_notice("Stopped the local Blackthorn bridge.", live);
                    });
                },
                cx,
            )
        } else if status.running && !status.managed {
            let url = cloak_core::blackthorn_bridge_base_url(port);
            Btn::v_ghost(
                "blackthorn-bridge-reprobe-btn",
                "Recheck Bridge",
                move |this, cx| {
                    this.trigger_provider_health_probe(
                        CloudProviderKey::Blackthorn,
                        url.clone(),
                        None,
                        cx,
                    );
                },
                cx,
            )
            .disabled(!ready || ui.blackthorn_busy())
        } else {
            let start_disabled = sess_locked
                || ui.blackthorn_busy()
                || !status.cli.installed
                || !ui.vault_snapshot.loaded
                || ui.vault_snapshot.vault_error.is_some()
                || ui.provider_key.busy
                || validate_blackthorn_port(port).is_err();
            Btn::view(
                "blackthorn-bridge-start-btn",
                Format::pick(ui.blackthorn_bridge_busy, "Starting…", "Start Local Bridge"),
                Btn::Primary,
                start_disabled,
                |this, cx| this.run_blackthorn_action(BridgeAction::Start, cx),
                cx,
            )
        };
        Row::sub("Local Sealing Bridge", subtitle, action, cx)
    }

    fn focus_blackthorn_port(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ui, _)) = self.live_cloud_ctx(cx) else {
            return;
        };
        let input = ui.blackthorn_port_input.unwrap_or_else(|| {
            let input = cx.new(|cx| {
                let mut state = InputCap::capped_input(window, cx, "8000", 8);
                state.set_value(ui.blackthorn_port_draft, window, cx);
                state
            });
            let sub = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let draft = input.read(cx).value().to_string();
                    this.update_cloud_ui(cx, |st| {
                        st.blackthorn_port_draft = draft;
                        st.blackthorn_port_error = None;
                    });
                }
            });
            let global = cx.default_global::<CloudSphereGlobal>();
            global.entry_mut(&self.window_id).blackthorn_port_input = Some(input.clone());
            global.add_subscription(&self.window_id, sub);
            input
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    // A second window can change the shared port or enable Tor during a check.
    pub(super) fn sync_saved_blackthorn_settings(&self, cx: &mut Context<Self>) {
        let Some(ui) = self.cloud_state(cx) else {
            return;
        };
        if !ui.hydrated_from_config
            || ui.active_tab != CloudTab::Provider(CloudProviderKey::Blackthorn)
        {
            return;
        }
        let saved = self.service.door_route_settings();
        if (
            ui.blackthorn_connection_mode,
            ui.blackthorn_loopback_port,
            ui.blackthorn_via_tor,
        ) == (
            saved.blackthorn_connection_mode,
            saved.blackthorn_port,
            saved.blackthorn_tor,
        ) {
            return;
        }
        let st = self.cloud_state_mut(cx);
        if st.blackthorn_loopback_port != saved.blackthorn_port
            && st.blackthorn_port_draft == st.blackthorn_loopback_port.to_string()
        {
            st.blackthorn_port_input = None;
            st.blackthorn_port_draft = saved.blackthorn_port.to_string();
            st.blackthorn_port_error = None;
        }
        st.blackthorn_connection_mode = saved.blackthorn_connection_mode;
        st.blackthorn_loopback_port = saved.blackthorn_port;
        st.blackthorn_via_tor = saved.blackthorn_tor;
        st.refresh_generation = st.refresh_generation.saturating_add(1);
    }

    fn save_blackthorn_profile(
        &self,
        connection_mode: BlackthornConnectionMode,
        port: u16,
        via_tor: bool,
        live: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Err(err) = self
            .service
            .sync_blackthorn_profile(connection_mode, port, via_tor)
        {
            let msg = format!(
                "Could not save Blackthorn settings. {}",
                redacted_error(err)
            );
            self.update_cloud_ui(cx, |st| st.set_notice(msg, live));
            return false;
        }
        self.update_cloud_ui(cx, |st| {
            st.blackthorn_connection_mode = connection_mode;
            st.blackthorn_loopback_port = port;
            st.blackthorn_via_tor = via_tor;
            st.abort_in_flight_network_ops();
            st.clear_blackthorn_checks();
            st.refresh_generation = st.refresh_generation.saturating_add(1);
            st.status_notice = None;
        });
        true
    }

    fn finish_blackthorn_port_edit(&self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        let Some(input) = ui.blackthorn_port_input else {
            return;
        };
        let port = if save {
            let draft = input.read(cx).value();
            let Some(port) = draft
                .trim()
                .parse::<u16>()
                .ok()
                .and_then(|p| validate_blackthorn_port(p).ok())
            else {
                self.update_cloud_ui(cx, |st| {
                    st.blackthorn_port_error = Some("Enter a port from 1024 to 65535.".into());
                });
                window.focus(&input.focus_handle(cx), cx);
                return;
            };
            if !self.save_blackthorn_profile(
                ui.blackthorn_connection_mode,
                port,
                ui.blackthorn_via_tor,
                live,
                cx,
            ) {
                return;
            }
            port
        } else {
            ui.blackthorn_loopback_port
        };
        input.update(cx, |state, cx| {
            state.set_value(port.to_string(), window, cx)
        });
        self.update_cloud_ui(cx, |st| {
            st.blackthorn_port_draft = port.to_string();
            st.blackthorn_port_error = None;
        });
    }

    fn blackthorn_config_panel(
        &self,
        ui: &CloudUiState,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let direct_cvm = ui.blackthorn_connection_mode == BlackthornConnectionMode::DirectCvm;
        let mut form = FormPageBuilder::new("blackthorn-config-wrap")
            .bare_section("blackthorn-config-panel", cx);
        if !direct_cvm {
            form = form.selectable(
                "blackthorn-saved-port",
                "Local Bridge Port (1024–65535)",
                format!("http://127.0.0.1:{}/v1", ui.blackthorn_loopback_port),
                true,
                Btn::of(
                    "blackthorn-edit-port-btn",
                    Format::pick(
                        ui.blackthorn_port_input.is_some(),
                        "Focus Port",
                        "Edit Port…",
                    ),
                    Btn::Ghost,
                    disabled,
                    cx.listener(|this, _, window, cx| this.focus_blackthorn_port(window, cx)),
                ),
                cx,
            );
            if let Some(input) = &ui.blackthorn_port_input {
                let unchanged = ui.blackthorn_port_draft == ui.blackthorn_loopback_port.to_string();
                let editor = UiSurface::col()
                    .px_3()
                    .py_2()
                    .child(
                        Input::new(input)
                            .id("blackthorn-port-input")
                            .w_full()
                            .min_w_0(),
                    )
                    .when_some(ui.blackthorn_port_error.clone(), |el, error| {
                        el.child(
                            PostureBanner::new(NoticeTone::ErrorRed, "Check the port")
                                .body(error)
                                .render(cx),
                        )
                    })
                    .child(Btn::pair(
                        Btn::of(
                            "blackthorn-save-port-btn",
                            "Save Port",
                            Btn::Primary,
                            disabled || unchanged,
                            cx.listener(|this, _, w, cx| {
                                this.finish_blackthorn_port_edit(true, w, cx)
                            }),
                        ),
                        Btn::of(
                            "blackthorn-discard-port-btn",
                            "Discard",
                            Btn::Ghost,
                            disabled || unchanged,
                            cx.listener(|this, _, w, cx| {
                                this.finish_blackthorn_port_edit(false, w, cx)
                            }),
                        ),
                    ));
                form = form.row(editor);
            }
        }
        form.view_switch(
            Format::pick(
                direct_cvm,
                "Route Direct CVM traffic through Tor",
                "Check policy & download CLI over Tor",
            ),
            Format::pick(
                direct_cvm,
                "Currently using Tor when enabled: Arcium cannot see your IP address for Direct CVM inference or gateway checks.",
                "Remote policy, Sigstore checks, and CLI downloads route over Tor. Local chat connects to 127.0.0.1.",
            ),
            ("blackthorn-tor-switch", ui.blackthorn_via_tor, disabled),
            |this, value, cx| {
                if let Some((ui, live)) = this.live_cloud_ctx(cx) {
                    this.save_blackthorn_profile(
                        ui.blackthorn_connection_mode,
                        ui.blackthorn_loopback_port,
                        value,
                        live,
                        cx,
                    );
                }
            },
            cx,
        )
        .finish(cx)
    }

    fn blackthorn_cvm_inspector(
        &self,
        panel: ProviderPanel<'_>,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ui = panel.ui;
        let checking = ui.provider_health_busy == Some(CloudProviderKey::Blackthorn);
        let cvm = ui.blackthorn_cvm_attestation.as_ref();
        let summary = if checking {
            "Checking Arcium’s Direct CVM models and SEV-SNP gateway attestation…".into()
        } else if let Some(cvm) = cvm {
            cvm.summary.clone()
        } else if ready {
            "Click Check Direct CVM above to verify Arcium’s SEV-SNP gateway attestation nonce and list live CVM models.".into()
        } else {
            "Switch to Cloud allowed with Offline Session off to probe Blackthorn Direct CVM."
                .into()
        };
        let mut rows = vec![Row::sub(
            "Direct CVM Gateway Attestation",
            summary,
            div(),
            cx,
        )];
        if let Some(cvm) = cvm {
            let tee = match &cvm.product {
                Some(p) if !p.is_empty() => format!("{} · {p}", cvm.platform),
                _ => cvm.platform.clone(),
            };
            rows.push(Row::kv_sub("Gateway TEE", tee, "Nonce matched", cx));
            rows.push(Row::selectable(
                "blackthorn-cvm-spki",
                "Gateway TLS SPKI SHA-256",
                Format::middle_truncate(&cvm.tls_spki_sha256, 24),
                true,
                div(),
                cx,
            ));
            rows.push(Row::selectable(
                "blackthorn-cvm-models",
                "Live CVM Models",
                if cvm.cvm_models.is_empty() {
                    "None advertised".into()
                } else {
                    cvm.cvm_models.join(", ")
                },
                true,
                div(),
                cx,
            ));
        }
        UiSurface::group_rows("blackthorn-10x-panel", rows, cx)
    }

    fn blackthorn_inspector(
        &self,
        panel: ProviderPanel<'_>,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ui = panel.ui;
        let checking = ui.provider_health_busy == Some(CloudProviderKey::Blackthorn);
        let verified = ready && ui.blackthorn_policy_verified_stamp == Some(panel.stamp);
        let summary = if checking {
            "Checking Arcium’s live policy and the local bridge…".into()
        } else if verified {
            if let Some(report) = &ui.blackthorn_cli_report {
                format!(
                    "Live policy, Sigstore Fulcio/Rekor proof, and {} hardware GPU checks verified.",
                    report.checks.len()
                )
            } else {
                "Live policy and Sigstore Fulcio/Rekor proof verified (no CPU TEE, NVIDIA GPU CC + 3-party MPC).".into()
            }
        } else if ui
            .blackthorn_cli_report
            .as_ref()
            .is_some_and(|r| !r.verified)
        {
            "Hardware verification failed. Open the details to review the GPU checks.".into()
        } else {
            "Click Verify policy and bridge above to cryptographically check Arcium’s live policy and Rekor proof.".into()
        };
        let mut rows = vec![Row::view_action(
            "Gateway policy & Sigstore",
            summary,
            (
                "blackthorn-toggle-details-btn",
                Format::pick(
                    ui.blackthorn_verify_details_open,
                    "Hide details",
                    "Show details",
                ),
                Btn::Ghost,
                false,
            ),
            cloud_action(|st| {
                st.blackthorn_verify_details_open = !st.blackthorn_verify_details_open
            }),
            cx,
        )];
        if ui.blackthorn_verify_details_open {
            if !checking {
                append_attestation_rows(&mut rows, ui, cx);
                append_hardware_rows(&mut rows, ui, cx);
            }
            let parties = BLACKTHORN_PINNED_MPC_PARTIES
                .iter()
                .enumerate()
                .map(|(i, key)| {
                    UiSurface::selectable_mono(
                        format!("blackthorn-mpc-party-{}", i + 1),
                        format!("Party {} · {key}", i + 1),
                        cx,
                    )
                });
            rows.push(
                UiSurface::col()
                    .id("blackthorn-mpc-roster")
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(UiSurface::heading_xs("Pinned Arcium MPC signing keys"))
                    .children(parties)
                    .into_any_element(),
            );
        }
        UiSurface::group_rows("blackthorn-10x-panel", rows, cx)
    }
}

fn append_attestation_rows(rows: &mut Vec<AnyElement>, ui: &CloudUiState, cx: &App) {
    let bundle = ui.blackthorn_attestation.as_ref();
    let policy = bundle.filter(|b| b.verified && b.sigstore_verified);
    rows.push(Row::selectable(
        "blackthorn-policy-sha256",
        "Policy SHA-256",
        policy.map_or("Not verified yet", |b| b.policy.policy_sha256.as_str()),
        true,
        div(),
        cx,
    ));
    if let Some(bundle) = policy
        && let Some(hash) = &bundle.policy.model_weights_sha256
    {
        let model = bundle
            .transparency_model_name
            .as_deref()
            .unwrap_or("Name unavailable");
        rows.push(Row::selectable(
            "blackthorn-model-weights",
            "Model & weights SHA-256",
            format!("{model} · {}", Format::middle_truncate(hash, 24)),
            true,
            CopySecretButton::labeled(
                "blackthorn-copy-weights-btn",
                "Copy SHA-256",
                hash.clone(),
                false,
            ),
            cx,
        ));
    }
    let proof = if let Some(b) = bundle.filter(|b| b.sigstore_verified) {
        let signer = b.sigstore_signer.as_deref().unwrap_or("Signer unavailable");
        match u64::try_from(ui.blackthorn_rekor_index) {
            Ok(index) => format!("Verified · Rekor #{} · {signer}", Format::thousands(index)),
            Err(_) => format!("Verified · {signer}"),
        }
    } else {
        "Not verified yet".to_owned()
    };
    rows.push(Row::selectable(
        "blackthorn-sigstore",
        "Sigstore Fulcio + Rekor",
        proof,
        false,
        div(),
        cx,
    ));
}

fn append_hardware_rows(rows: &mut Vec<AnyElement>, ui: &CloudUiState, cx: &App) {
    let title = "Hardware GPU Attestation (blackthorn verify)";
    if let Some(report) = &ui.blackthorn_cli_report {
        let passed = report.checks.iter().filter(|c| c.ok).count();
        let device = report
            .gpu_device_name
            .as_deref()
            .unwrap_or("GPU not reported");
        let driver = report.driver_version.as_deref().unwrap_or("unknown");
        let vbios = report.vbios_version.as_deref().unwrap_or("unknown");
        rows.push(Row::kv_sub(
            title,
            format!("{device} · Driver {driver} · VBIOS {vbios}"),
            format!("{passed}/{} checks passed", report.checks.len()),
            cx,
        ));
        rows.extend(report.checks.iter().enumerate().map(|(i, check)| {
            Row::selectable(
                format!("blackthorn-gpu-check-{i}"),
                check.name.clone(),
                check.detail.clone(),
                false,
                UiSurface::quiet(Format::pick(check.ok, "Pass", "Failed"), cx),
                cx,
            )
        }));
    } else {
        let note = Format::pick(
            ui.blackthorn_via_tor,
            "Skipped while Tor-only remote checks are enabled (avoids clearnet CLI probes).",
            "Install the Blackthorn CLI above and re-verify to run full 11-step NVIDIA SPDM, OCSP, and CoRIM hardware checks.",
        );
        rows.push(Row::sub(title, note, div(), cx));
    }
}
