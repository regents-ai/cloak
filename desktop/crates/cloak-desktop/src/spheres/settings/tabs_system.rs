//! System Settings tabs (7–10): Status & Proofs, Advanced, Developer, Feedback.

use super::SettingsAnchor;
use super::schema::{
    RuntimePackGroup, SettingsGlobal, SettingsInputField, effective_formal_spec_rows,
    profile_wire_str, receipt_schema_version_label,
};
use super::tabs_primary::{door_gateway_short_status, settings_section};
use super::{
    BtnStyle, enum_seg_btns, info_button, info_row, preview_row, responsive_row, row, seg_btns,
    settings_pane, text_note_row, virtual_two_line_row, wide_row,
};
use crate::router::from_core_profile;
use crate::runtime_packs::{
    PackPolicy, RuntimePackGroup as SharedPackGroup, RuntimePackStatus, RuntimePacksGlobal,
    pack_action_view,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::{FreeMemory, ProofFreshness};
use cloak_core::trust_bundle::formal_verification_catalog;
use cloak_desktop_service::domains::door_gateway::{
    CoverLogClear, DoorGatewayConfig, ModelPreferences,
};
use cloak_desktop_service::domains::kv_cache::{KvCacheMode, KvCacheRuntimeSnapshot};
use cloak_platform::chrome::{
    CommandWheelContext, DoorStatusKind, LocalModelTraySlot, RadialCommandWheelSnapshot,
    ShellCommand, TransientSurfaceKind, TrayPanelInput, TrayPanelModel, TripwireDecision,
    TripwirePrompt, WheelPlatform, WheelSector,
};
use cloak_platform::linux::{LinuxConfinementAdapter, LinuxKsniTrayModel};
use cloak_platform::macos::{
    MACOS_APP_INTENTS, MACOS_APPLESCRIPT_COMMANDS, MacOsConfinementAdapter,
};
use cloak_platform::migration::LegacySourcePlatform;
use cloak_platform::windows::WindowsConfinementAdapter;
use cloak_platform::{ConfinementAdapter, PlatformCapabilities};
use cloak_ui_kit::{
    BreakUiMode, Btn, LucideIcon, NoticeTone, banner, btn_pair, format_bytes, format_usd_micros,
    human_plural, lucide_icon, metrics_rows, middle_truncate, pick, quiet_value, row_wrap,
    section_heading_xs, section_sub, settings_group, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogEntrance,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

cloak_ui_kit::impl_window_store_global!(SettingsKvToggleGlobal, (u64, bool));

impl SettingsKvToggleGlobal {
    fn bump_gen_and_mark_pending(window_id: &str, cx: &mut App) -> u64 {
        let entry = cx.default_global::<Self>().inner.entry_mut(window_id);
        entry.0 = entry.0.saturating_add(1);
        entry.1 = true;
        entry.0
    }

    fn clear_pending_if_current(window_id: &str, expected: u64, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        cx.update_global::<Self, _>(|g, _| {
            let Some(entry) = g.inner.windows.get_mut(window_id) else {
                return false;
            };
            if entry.0 != expected {
                return false;
            }
            entry.1 = false;
            true
        })
    }

    fn is_pending(window_id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|g| g.inner.read_for(window_id).1)
    }

    pub(super) fn evict_window(window_id: &str, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|g, _| {
                g.inner.windows.remove(window_id);
            });
        }
    }

    fn invalidate_all(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|g, _| {
                for entry in g.inner.windows.values_mut() {
                    entry.0 = entry.0.saturating_add(1);
                    entry.1 = false;
                }
            });
        }
    }
}

pub(super) fn evict_kv_toggle_state(window_id: &str, cx: &mut App) {
    SettingsKvToggleGlobal::evict_window(window_id, cx);
}

pub(super) fn invalidate_all_kv_toggle_state(cx: &mut App) {
    SettingsKvToggleGlobal::invalidate_all(cx);
}

fn sync_local_kv_snapshot(window_id: &str, snap: KvCacheRuntimeSnapshot, cx: &mut App) {
    let ent = crate::spheres::local::local_ui_entity(window_id, cx);
    ent.update(cx, |s, cx| {
        s.kv_cache_gen = s.kv_cache_gen.saturating_add(1);
        s.kv_cache_entries = snap.entry_count;
        s.kv_cache_bytes = snap.used_bytes;
        s.kv_cache_sealed = snap.active_mode == KvCacheMode::Sealed;
        s.kv_cache_snapshot = Some(snap);
        s.kv_cache_busy = false;
        cx.notify();
    });
}

const fn map_pack_group(group: RuntimePackGroup) -> SharedPackGroup {
    match group {
        RuntimePackGroup::LocalAi => SharedPackGroup::LocalAi,
        RuntimePackGroup::PrivateCloudSandbox => SharedPackGroup::PrivateCloudSandbox,
        RuntimePackGroup::PrivateMoney => SharedPackGroup::PrivateMoney,
    }
}

pub(super) fn label_row(title: &'static str, trailing: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .flex_wrap()
        .px(px(10.))
        .py(px(9.))
        .gap_2()
        .child(div().text_size(px(13.)).line_height(px(17.)).child(title))
        .child(trailing)
        .into_any_element()
}

const DEV_HELPER_SPECS: &[(&str, &str)] = &[
    ("cloak-agent", "Confined local project agent worker"),
    ("cloak-share-worker", "Local share & export helper"),
    ("cloak-dictate", "On-device speech dictation helper"),
    ("cloak-handoff", "Phone Companion pairing & handoff sidecar"),
    ("cloak-web", "Offline website Markdown capture helper"),
];

#[derive(Default)]
struct DevHelperProbeGlobal {
    probed: bool,
    entries: Vec<(&'static str, &'static str, Option<String>)>,
}

impl Global for DevHelperProbeGlobal {}

fn run_dev_helper_probe() -> Vec<(&'static str, &'static str, Option<String>)> {
    let exe = std::env::current_exe().ok();
    DEV_HELPER_SPECS
        .iter()
        .map(|&(bin_name, desc)| {
            let platform_name = if cfg!(windows) {
                format!("{bin_name}.exe")
            } else {
                bin_name.to_owned()
            };
            let found = exe.as_ref().and_then(|e| {
                cloak_core::sidecar_integrity::resolve_sidecar_path(
                    Some(e),
                    None,
                    None,
                    None,
                    &[platform_name.as_str()],
                    &[
                        ".",
                        "../Helpers",
                        "../Resources/web-tools",
                        "binaries",
                        "web-tools",
                        "../lib/regents-cloak",
                        "../lib/regents-cloak/web-tools",
                    ],
                    &[],
                    false,
                    false,
                )
            });
            (bin_name, desc, found.map(|p| p.display().to_string()))
        })
        .collect()
}

impl WorkspaceWindow {
    pub(crate) fn bind_settings_window_eviction(
        window_id: &str,
        db_path: &std::path::Path,
        parent: WeakEntity<WorkspaceWindow>,
        window: &mut Window,
        cx: &mut App,
    ) {
        SettingsGlobal::bind_window_close_eviction(window_id, db_path, window, cx);
        SettingsGlobal::attach_parent_if_missing(window_id, parent, cx);
    }

    pub(crate) fn settings_show_agent_tooltips_for(
        window_id: &str,
        db_path: &std::path::Path,
        cx: &mut App,
    ) -> bool {
        SettingsGlobal::ensure(window_id, db_path, cx)
            .1
            .show_agent_tooltips
    }

    pub(crate) fn settings_show_agent_tooltips(&self, cx: &mut App) -> bool {
        let db_path = self.service.db_path();
        Self::settings_show_agent_tooltips_for(&self.window_id, &db_path, cx)
    }

    pub(crate) fn settings_onboarding_state_for(
        window_id: &str,
        db_path: &std::path::Path,
        cx: &mut App,
    ) -> (bool, bool, bool, bool) {
        let (_, prefs) = SettingsGlobal::ensure(window_id, db_path, cx);
        let completed = prefs.onboarding_completed;
        let dismissed = prefs.tour_dismissed;
        let break_ui = cloak_ui_kit::break_ui_mode_for(window_id, cx) != BreakUiMode::Normal;
        let load_err = SettingsGlobal::has_load_error(db_path, cx);
        (completed, dismissed, break_ui, load_err)
    }

    pub(crate) fn persist_onboarding_flags(
        &self,
        completed: Option<bool>,
        tour_dismissed: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.persist_onboarding_flags_inner(completed, tour_dismissed, false, cx);
    }

    pub(crate) fn persist_onboarding_flags_inner(
        &self,
        completed: Option<bool>,
        tour_dismissed: Option<bool>,
        allow_post_profile_lock: bool,
        cx: &mut Context<Self>,
    ) {
        let db_path = self.service.db_path();
        if self.service.has_external_readonly_host()
            || self.is_any_break_ui_active(cx)
            || (!allow_post_profile_lock && self.session.read(cx).locked)
            || SettingsGlobal::has_load_error(&db_path, cx)
        {
            return;
        }
        let _ = SettingsGlobal::mutate_both_checked(&self.window_id, &db_path, cx, |_, prefs| {
            let mut dirty = false;
            if let Some(done) = completed
                && prefs.onboarding_completed != done
            {
                prefs.onboarding_completed = done;
                dirty = true;
            }
            if let Some(dismissed) = tour_dismissed
                && prefs.tour_dismissed != dismissed
            {
                prefs.tour_dismissed = dismissed;
                dirty = true;
            }
            ((), dirty)
        });
    }

    fn set_kv_cache_persist_from_settings(&mut self, persist: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let win_id = self.window_id.clone();
        let my_gen = SettingsKvToggleGlobal::bump_gen_and_mark_pending(&win_id, cx);
        let svc = self.service.clone();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.kv_cache_set_sealed_persist(persist) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !SettingsKvToggleGlobal::clear_pending_if_current(&win_id, my_gen, cx)
                    || !this.service.snapshot().is_ok_and(|s| !s.locked)
                {
                    return;
                }
                match res {
                    Ok(snap) => {
                        let req = snap.requested_sealed_persist;
                        let mode_lbl = snap.active_mode.label();
                        sync_local_kv_snapshot(&win_id, snap, cx);
                        this.update_settings_prefs(cx, |p| p.persist_kv_cache = req);
                        this.update_settings_ui(cx, |ui| {
                            ui.d.status_banner = Some(format!(
                                "Encrypted KV cache updated: {mode_lbl} ({}).",
                                pick(req, "sealed persistence on", "ephemeral default")
                            ));
                        });
                    }
                    Err(err) => {
                        let snap = this.service.kv_cache_snapshot();
                        let req = snap.requested_sealed_persist;
                        sync_local_kv_snapshot(&win_id, snap, cx);
                        this.update_settings_prefs(cx, |p| p.persist_kv_cache = req);
                        this.update_settings_ui(cx, |ui| {
                            ui.d.status_banner = Some(err);
                        });
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn open_diagnostic_report(&self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = &self.host_readonly.read(cx).host;
        let caps = PlatformCapabilities::current();
        let identity = crate::updater::current_bundle_identity(cx);
        let report = redact_diagnostic_text(&format!(
            "{} {}\n{} ({})\nProfile {}\nOffline {}\nConnected Apps port {}\nProviders {}\nLocal models {}\nOffline packs {}\nCatalog {}",
            identity.display_name,
            identity.display_version(),
            caps.os,
            caps.arch,
            profile_wire_str(snap.effective_profile),
            snap.offline_session_enforced,
            snap.door_port,
            snap.provider_count,
            snap.local_models.len(),
            snap.offline_packs.len(),
            snap.catalog_revision
        ));
        window.open_dialog(cx, move |dialog, _, cx| {
            let text = report.clone();
            dialog
                .entrance(DialogEntrance::None)
                .title("Diagnostic Report")
                .centered()
                .w(px(472.))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Review this local report before sharing it. Nothing has been sent.",
                        ),
                )
                .child(
                    div()
                        .id("settings-report-text")
                        .flex_shrink_0()
                        .rounded(px(8.))
                        .bg(cx.theme().secondary)
                        .p_3()
                        .text_sm()
                        .child(report.clone()),
                )
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("settings-close-report")
                                .small()
                                .label("Done")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            Button::new("settings-copy-report")
                                .small()
                                .primary()
                                .label("Copy Report")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                }),
                        ),
                )
        });
    }

    fn status_model(&self, cx: &mut Context<Self>) -> Option<Div> {
        let pin = cloak_core::models::rewording_model().ok()?;
        let url = pin
            .files
            .iter()
            .find(|f| f.is_weights_gguf())?
            .download_url("https://huggingface.co");
        let local = crate::spheres::local::local_ui_entity(&self.window_id, cx);
        let state = local.read(cx);
        let active = state
            .active_download
            .as_ref()
            .filter(|d| d.matches_model(&pin.name, None));
        let busy = state.active_download.is_some() && active.is_none();
        let progress = active.and_then(|d| d.view().progress_percent());
        let msg = progress
            .map(|n| format!("Downloading {} · {n}%", pin.label))
            .or_else(|| {
                state.status_notice.clone().filter(|s| {
                    s.contains(&pin.label)
                        || s.contains(&pin.name)
                        || state.blocked_download_label.as_deref() == Some(&pin.label)
                })
            });
        let sess = self.session.read(cx);
        let blocked = active.is_none()
            && !crate::spheres::local::direct_downloads_allowed(
                sess.security_profile,
                sess.offline_session_enforced,
            );
        let msg =
            if blocked {
                Some(if sess.offline_session_enforced {
                "Turn off Offline Session to download this model."
            } else {
                "Choose All modes in General to download this model, or import it from disk."
            }.to_owned())
            } else {
                msg
            };
        let disabled = busy
            || blocked
            || self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host();
        let title = format!("Download {}", pin.label);
        let size = pin.total_bytes;
        let open = self.action_btn(
            "settings-rewriter-download",
            if active.is_some() {
                "Cancel"
            } else {
                "Download"
            },
            BtnStyle::Primary,
            disabled,
            move |this, _, cx| this.handle_rewriter_download(&pin, cx),
            cx,
        );
        let from = text_note_row("settings-download-source", url, false, cx);
        let mut rows=vec![
            text_note_row("settings-download-intro","With rewriting on, Cloak uses this model to rewrite prompts on your device before sending them to a cloud provider.".into(),false,cx),
            label_row("Size",quiet_value(format!("{:.2} GB",size as f64/1e9),cx)),
            label_row("From",quiet_value("huggingface.co",cx)),
            from,
            text_note_row("settings-download-notice","This download goes directly to huggingface.co and its servers, which see your internet address and the file you request.".into(),true,cx)
        ];
        if let Some(msg) = msg {
            rows.push(text_note_row("settings-download-message", msg, true, cx));
        }
        rows.push(
            h_flex()
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .justify_end()
                .child(open)
                .into_any_element(),
        );
        Some(settings_section(
            "settings-group-rewriter-download",
            title,
            None,
            rows,
            cx,
        ))
    }

    pub(super) fn render_tab_status_proofs(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let db_path = self.service.db_path();
        let break_mode = self.break_ui_mode(cx);
        let (st, _) = SettingsGlobal::ensure(&self.window_id, &db_path, cx);
        let sections = st.d.sections.clone();
        let bundle = st.d.verified_bundle.clone();
        let show_proofs = st.d.show_proofs;
        let alert_status = match &st.d.last_notification_test {
            Some(("security", text)) => text.clone(),
            _ => "Send a sample alert without changing your proofs or expiry dates.".to_owned(),
        };
        let technical = st.d.show_technical;
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let door_label = door_gateway_short_status(&door);
        let caps = PlatformCapabilities::current();
        let catalog = formal_verification_catalog();
        let (formal_headline, spec_rows) = effective_formal_spec_rows(break_mode);
        let confinement = match caps.os {
            "macos" => MacOsConfinementAdapter.probe_status(),
            "windows" => WindowsConfinementAdapter.probe_status(),
            _ => LinuxConfinementAdapter.probe_status(),
        };

        let specs_body = if spec_rows.is_empty() {
            v_flex().p_4().items_center().child(quiet_value(
                "No formal verification entries in this dataset.",
                cx,
            ))
        } else {
            let count = spec_rows.len();
            let data = Rc::new(spec_rows);
            let (title_cap, sum_cap) = if narrow { (24, 30) } else { (54, 78) };
            v_flex().w_full().child(
                uniform_list("settings-formal-specs-list", count, move |range, _, cx| {
                    range
                        .map(|ix| {
                            let r = &data[ix];
                            virtual_two_line_row(
                                ("formal-spec-row", ix),
                                58.,
                                middle_truncate(&r.title, title_cap),
                                middle_truncate(&r.summary, sum_cap),
                                quiet_value(format!("{} · {}", r.engine, r.scope), cx),
                                cx,
                            )
                        })
                        .collect()
                })
                .h(px(260.)),
            )
        };

        let mut bundle_rows = vec![row(
            narrow,
            "Verify a sample receipt bundle",
            "Uses a local example to check the receipt format and digest. No chat or provider activity is included.",
            self.action_btn(
                "settings-verify-trust-bundle",
                "Build & Verify Bundle",
                BtnStyle::Primary,
                false,
                |this, _, cx| {
                    let prof = this.session.read(cx).security_profile;
                    let release = crate::updater::current_bundle_identity(cx).display_version();
                    this.update_settings_ui(cx, |s| {
                        s.generate_and_verify_trust_bundle(prof, release)
                    });
                },
                cx,
            ),
            cx,
        )];
        bundle_rows.push(row(
            narrow,
            "Expiry notifications",
            &alert_status,
            self.action_btn(
                "settings-expiry-test",
                "Send Test Alert",
                BtnStyle::Default,
                sess.locked
                    || break_mode != BreakUiMode::Normal
                    || self.service.has_external_readonly_host(),
                |this, _, cx| this.send_test_alert(true, cx),
                cx,
            )
            .accessibility_label(format!("Send Test Alert. {alert_status}")),
            cx,
        ));
        if let Some(b) = bundle {
            bundle_rows.extend([
                row(
                    narrow,
                    pick(
                        b.check.is_intact(),
                        "Integrity digest matches (unkeyed SHA-256)",
                        "Verification flagged mismatch",
                    ),
                    &format!(
                        "{} · SHA-256 {} · {}",
                        human_plural(b.entry_count, "entry", "entries"),
                        middle_truncate(&b.bundle_sha256, 32),
                        b.check.honesty_summary()
                    ),
                    quiet_value(receipt_schema_version_label(), cx),
                    cx,
                ),
                code_preview("trust-bundle-preview", &b.pretty_preview),
            ]);
        }

        let release = crate::updater::current_bundle_identity(cx);
        let sample = cloak_desktop_service::sample_process_memory_mib();
        let mem = sample
            .phys_footprint_mib
            .or(sample.rss_mib)
            .map(|v| format!("{:.1} MB", v * 1.048576))
            .unwrap_or_else(|| "Unavailable".to_owned());
        let last_check = match crate::updater::updater_snapshot(cx).state {
            crate::updater::UpdaterState::Idle => "Not yet",
            crate::updater::UpdaterState::Checking => "Checking…",
            crate::updater::UpdaterState::Error(_) => "Check failed",
            crate::updater::UpdaterState::UpToDate { .. } => "Up to date",
            _ => "Update available",
        };
        let status = super::group_rows(
            "settings-group-status",
            [
                label_row("Release", quiet_value(release.display_version(), cx)),
                label_row(
                    "Rewriter",
                    quiet_value(door.rewrite.model_label.clone(), cx),
                ),
                label_row("Memory", quiet_value(mem, cx)),
                label_row("Last check", quiet_value(last_check, cx)),
                sections.mark(
                    SettingsAnchor::TrustProofs,
                    label_row(
                        "Trust & Proofs",
                        self.action_btn(
                            "settings-open-proofs",
                            pick(show_proofs, "Hide", "Open…"),
                            BtnStyle::Default,
                            false,
                            |this, _, cx| {
                                this.update_settings_ui(cx, |s| s.d.show_proofs = !s.d.show_proofs)
                            },
                            cx,
                        ),
                    ),
                    cx,
                ),
                label_row(
                    "Diagnostics",
                    self.action_btn(
                        "settings-gen-diagnostics",
                        "Create Report…",
                        BtnStyle::Default,
                        false,
                        |this, w, cx| this.open_diagnostic_report(w, cx),
                        cx,
                    ),
                ),
                sections.mark(
                    SettingsAnchor::Onboarding,
                    label_row(
                        "Welcome",
                        self.action_btn(
                            "settings-replay-onboarding",
                            "Open…",
                            BtnStyle::Default,
                            sess.locked,
                            |this, w, cx| {
                                this.in_workspace(w, cx, |ws, w, cx| {
                                    ws.replay_onboarding_and_tour(w, cx)
                                })
                            },
                            cx,
                        ),
                    ),
                    cx,
                ),
                label_row(
                    "Credits",
                    self.action_btn(
                        "settings-credits",
                        "Open…",
                        BtnStyle::Default,
                        false,
                        |_, w, cx| {
                            w.open_dialog(cx, |dialog, _, _| {
                                dialog
                                    .entrance(DialogEntrance::None)
                                    .centered()
                                    .title("Credits")
                                    .w(px(580.))
                                    .child(
                                        div().id("settings-credits-scroll").flex_shrink_0().child(
                                            preview_row(
                                                crate::spheres::offline_markdown(
                                                    "settings-attribution",
                                                    include_str!(concat!(
                                                        env!("CARGO_MANIFEST_DIR"),
                                                        "/../../../THIRD_PARTY_NOTICES.md"
                                                    )),
                                                )
                                                .link(|_, _| None),
                                            ),
                                        ),
                                    )
                            });
                        },
                        cx,
                    ),
                ),
            ],
            cx,
        );
        let verify_rows = self.verification_rows(narrow, cx);
        settings_pane("settings-pane-status-proofs")
            .when(!door.rewrite.model_installed, |el| {
                el.children(self.status_model(cx))
            })
            .child(sections.mark(SettingsAnchor::StatusAndProofs, status, cx))
            .when(show_proofs, |el| {
                el.child(settings_section(
                    "settings-group-trust-bundle",
                    "Trust & Proofs",
                    None,
                    bundle_rows,
                    cx,
                ))
            })
            .child(self.render_runtime_packs_col(narrow, break_mode, cx))
            .child(sections.mark(
                SettingsAnchor::Verification,
                settings_section(
                    "settings-group-verification",
                    "Verification",
                    None,
                    verify_rows,
                    cx,
                ),
                cx,
            ))
            .child(settings_section(
                "settings-group-encryption",
                "Encryption",
                None,
                [label_row("NEAR", quiet_value("None yet", cx))],
                cx,
            ))
            .child(self.action_btn(
                "settings-technical-details",
                pick(technical, "Hide Technical Details", "Technical Details"),
                BtnStyle::Ghost,
                false,
                |this, _, cx| {
                    this.update_settings_ui(cx, |s| s.d.show_technical = !s.d.show_technical)
                },
                cx,
            ))
            .when(technical, |el| {
                el.child(metrics_rows(
                    [
                        (
                            "CloakDoor Loopback",
                            format!("localhost:{port}"),
                            door_label.to_owned(),
                        ),
                        (
                            "Policy Epoch / Gen",
                            format!("{} / {}", sess.policy_epoch, sess.service_generation),
                            format!("OS: {} ({})", caps.os, caps.arch),
                        ),
                        (
                            "Confinement",
                            pick(confinement.available, "Ready", "Degraded").to_owned(),
                            confinement.vm_hypervisor_label.to_owned(),
                        ),
                    ],
                    cx,
                ))
                .child(section_sub(
                    "Formal Verification Catalog (Dynamic from cloak-core)",
                    formal_headline,
                    cx,
                ))
                .child(banner(
                    NoticeTone::Neutral,
                    "Scope Boundary (Design-Time Verification)",
                    catalog.scope_disclaimer,
                    cx,
                ))
                .child(
                    settings_group("settings-group-formal-catalog", cx)
                        .flex_shrink_0()
                        .child(specs_body),
                )
            })
    }

    pub(super) fn render_runtime_packs_col(
        &self,
        narrow: bool,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Div {
        let policy = PackPolicy::from_session(self.session.read(cx));
        let ui = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx).0;
        let expanded = ui.d.expanded_packs.clone();
        let fallback = ui.d.pack_notice.clone();
        let notice = RuntimePacksGlobal::notice(&self.window_id, cx).or(fallback);
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let mut rows = Vec::new();
        if break_mode == BreakUiMode::Empty {
            rows.push(text_note_row(
                "settings-packs-empty",
                "No Optional Runtime Packs".into(),
                true,
                cx,
            ));
        } else {
            rows.push(div().px(px(10.)).py(px(10.)).text_size(px(10.)).line_height(px(13.))
                .text_color(cx.theme().muted_foreground)
                .child("Cloak works in any combination of Local AI, Cloud, Work, and Private Money — install or update only the optional packs you use.")
                .into_any_element());
            for group in RuntimePackGroup::ALL {
                let (title, subtitle) = group.meta();
                let open = expanded.contains(&group);
                let specs = crate::runtime_packs::catalog()
                    .iter()
                    .filter(|p| p.group == map_pack_group(group))
                    .take(if break_mode == BreakUiMode::One {
                        1
                    } else {
                        usize::MAX
                    });
                let mut detail = Vec::new();
                let mut status = None;
                for &pack in specs {
                    let st = snap
                        .statuses
                        .get(pack.id)
                        .unwrap_or(&RuntimePackStatus::NotInstalled);
                    let view = pack_action_view(pack, st, policy);
                    if view.is_busy || matches!(st, RuntimePackStatus::Error(_)) {
                        status = Some(view.status_label.clone());
                    }
                    if open {
                        let control = Self::render_runtime_pack_action_btn(
                            pack,
                            &view,
                            "pack-btn",
                            Btn::Ghost,
                            cx,
                        );
                        detail.push(row(narrow, pack.title, &view.detail, control, cx));
                    }
                }
                rows.push(
                    Button::new(format!("settings-packs-{group:?}"))
                        .ghost()
                        .w_full()
                        .h_auto()
                        .px(px(10.))
                        .py(px(13.))
                        .aria_expanded(open)
                        .accessibility_label(title)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(10.))
                                .items_center()
                                .child(lucide_icon(
                                    if open {
                                        LucideIcon::ChevronDown
                                    } else {
                                        LucideIcon::ChevronRight
                                    },
                                    12.,
                                ))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .line_height(px(15.))
                                                .font_medium()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .line_height(px(13.))
                                                .text_color(cx.theme().muted_foreground)
                                                .child(subtitle),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(status.unwrap_or_else(|| "Optional".into())),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_settings_ui(cx, |ui| {
                                if !ui.d.expanded_packs.remove(&group) {
                                    ui.d.expanded_packs.insert(group);
                                }
                            })
                        }))
                        .into_any_element(),
                );
                rows.extend(detail);
                if break_mode == BreakUiMode::One {
                    break;
                }
            }
        }
        v_flex().w_full().min_w_0().gap(px(6.)).flex_shrink_0()
            .when(matches!(self.settings_presentation,super::Presentation::Inline),|el|
                el.child(self.mount_runtime_packs_lifecycle_hook(cx)))
            .when_some(notice, |el,msg|el.child(self.render_runtime_pack_notice_banner("settings-pack-notice-dismiss",msg,cx)))
            .child(settings_section("settings-optional-packs","Optional Runtime Packs",None,rows,cx))
            .child(h_flex().items_center().w_full().px(px(10.)).gap_2().flex_wrap()
                .child(div().flex_1().min_w_0().text_size(px(10.)).text_color(cx.theme().muted_foreground)
                    .child("All runtime packs are optional and verified against the release manifest."))
                .child(info_button("settings-packs", "Optional Runtime Packs", "Cloak checks the files against the release manifest before installation. Expand a pack to see what it includes and how to install it.", cx))
                .child(self.action_btn("pack-rescan-disk","Rescan Disk",BtnStyle::Ghost,false,
                    |this,_,cx|this.rescan_runtime_packs_on_disk(cx),cx)))
    }

    fn model_menu(
        &self,
        id: &'static str,
        label: &'static str,
        choices: Vec<(&'static str, ModelPreferences)>,
        active: ModelPreferences,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(disabled)
            .accessibility_label(label)
            .label(
                choices
                    .iter()
                    .find(|(_, choice)| *choice == active)
                    .map(|c| c.0)
                    .unwrap_or_default(),
            )
            .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, &(title, next)| {
                    let owner = owner.clone();
                    menu.item(PopupMenuItem::new(title).checked(next == active).on_click(
                        move |_, _, cx| {
                            let _ = owner.update(cx, |ws, cx| ws.save_model_preferences(next, cx));
                        },
                    ))
                })
            })
    }

    fn save_model_preferences(&self, next: ModelPreferences, cx: &mut Context<Self>) {
        if self.update_settings_prefs(cx, |p| p.model_preferences = Some(next)) {
            self.service.apply_model_preferences(next);
        }
    }

    fn cover_log(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.service.cover_entries();
        let cutoff = chrono::Utc::now() - chrono::Duration::hours(1);
        let recent = entries.iter().any(|e| {
            chrono::DateTime::parse_from_rfc3339(&e.timestamp).is_ok_and(|dt| dt >= cutoff)
        });
        let mut body = v_flex()
            .id("settings-cover-log")
            .w_full()
            .h(px(123.))
            .min_w_0()
            .overflow_y_scroll()
            .gap_1()
            .text_size(px(11.))
            .text_color(cx.theme().muted_foreground);
        if entries.is_empty() {
            body = body
                .justify_end()
                .child("Nothing yet. Turn on Cover traffic while Cloak runs to see each request.");
        } else {
            body = body.children(entries.iter().rev().map(|e| {
                let status = e
                    .status
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "Failed".into());
                div().w_full().flex_shrink_0().child(format!(
                    "{}   {status}   {}   {}",
                    e.timestamp,
                    e.url,
                    format_bytes(e.bytes)
                ))
            }));
        }
        let mut bar = h_flex()
            .min_w_0()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(human_plural(entries.len(), "entry", "entries")),
            );
        for (id, title, which, empty) in [
            (
                "cover-clear-hour",
                "Clear Last Hour",
                CoverLogClear::LastHour,
                !recent,
            ),
            (
                "cover-clear-all",
                "Clear All",
                CoverLogClear::All,
                entries.is_empty(),
            ),
        ] {
            bar = bar.child(self.action_btn(
                id,
                title,
                BtnStyle::Default,
                disabled || empty,
                move |this, _, cx| {
                    if let Err(error) = this.service.clear_cover_entries(which) {
                        this.update_settings_ui(cx, |s| {
                            s.d.status_banner = Some(format!("Could not clear cover log. {error}"))
                        });
                    }
                    cx.notify();
                },
                cx,
            ));
        }
        v_flex()
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .w_full()
            .min_w_0()
            .child(body)
            .child(bar)
            .into_any_element()
    }

    pub(super) fn render_tab_advanced(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let db_path = self.service.db_path();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &db_path, cx);
        let sections = st.d.sections.clone();
        let (prefs, inputs) = (prefs.clone(), st.inputs.clone());
        let in_break_ui = break_mode != BreakUiMode::Normal;
        let door = self.service.door_gateway_snapshot();
        let active_port = door.bound_port.unwrap_or(door.configured_port);
        let door_label = door_gateway_short_status(&door);
        let spend_err = st.d.spend_error.clone();
        let restore_open = st.d.restore_confirm_open;
        let policy = PackPolicy::from_session(&sess);
        let eff_daily = match break_mode {
            BreakUiMode::WorstCase => 999_999_990_000u64,
            BreakUiMode::Empty => 0,
            BreakUiMode::One => 1_000_000,
            _ => prefs.daily_cap_micro_usd,
        };

        let restore_ctrl = if restore_open {
            btn_pair(
                self.action_btn(
                    "settings-restore-confirm",
                    "Confirm Reset",
                    BtnStyle::Danger,
                    false,
                    |this, _, cx| {
                        if !this.service.snapshot().is_ok_and(|s| !s.locked) {
                            return;
                        }
                        if this.is_any_break_ui_active(cx) {
                            this.sync_settings_door_banner(
                                "BreakUI preview active — defaults reset skipped.".into(),
                                cx,
                            );
                            return;
                        }
                        let default_save_history =
                            super::schema::PersistedSettings::default().save_chat_history;
                        let (_, saved) = this
                            .update_settings_both_checked(cx, |ui, p| ((), ui.restore_defaults(p)));
                        if saved {
                            this.sync_native_tray_state(cx);
                            this.service.apply_model_preferences(Default::default());
                            if this.service.kv_cache_snapshot().requested_sealed_persist
                                || SettingsKvToggleGlobal::is_pending(&this.window_id, cx)
                            {
                                this.set_kv_cache_persist_from_settings(false, cx);
                            }
                            let svc_reset = this.service.clone();
                            let win_gen = this.bump_all_door_field_gens();
                            cx.spawn(async move |weak, cx| {
                                let snap = cx
                                    .background_executor()
                                    .spawn(async move {
                                        if svc_reset.door_gateway_snapshot().paranoid.enabled {
                                            let _ = svc_reset.door_gateway_set_paranoid_mode(false);
                                            let _ = svc_reset.workspace_set_default_save_history(
                                                default_save_history,
                                            );
                                        }
                                        svc_reset.door_gateway_apply_config(DoorGatewayConfig {
                                            port: Some(cloak_core::DEFAULT_DOOR_PORT),
                                            cover_traffic: Some(true),
                                            rewrite_mode: Some(FirewallRewriteMode::Review),
                                            spend_guard_enabled: Some(true),
                                            daily_cap_micro_usd: Some(10_000_000),
                                            ..DoorGatewayConfig::default()
                                        })
                                    })
                                    .await;
                                let _ = weak.update(cx, |this, cx| {
                                    this.finish_door_action_from_ui(win_gen, snap, None, cx);
                                });
                            })
                            .detach();
                        }
                    },
                    cx,
                ),
                self.action_btn(
                    "settings-restore-cancel",
                    "Cancel",
                    BtnStyle::Ghost,
                    false,
                    |this, _, cx| this.update_settings_ui(cx, |s| s.d.restore_confirm_open = false),
                    cx,
                ),
            )
            .gap_1()
        } else {
            h_flex().child(self.action_btn(
                "settings-restore-trigger",
                "Restore Defaults…",
                BtnStyle::Default,
                in_break_ui || self.service.has_external_readonly_host(),
                |this, _, cx| this.update_settings_ui(cx, |s| s.d.restore_confirm_open = true),
                cx,
            ))
        };
        let readonly = in_break_ui || sess.locked || self.service.has_external_readonly_host();
        let models = self.service.model_preferences();
        let memory = self.model_menu(
            "settings-free-memory",
            "Free memory",
            [
                ("After 2 minutes", FreeMemory::TwoMinutes),
                ("After 5 minutes", FreeMemory::FiveMinutes),
                ("After 15 minutes", FreeMemory::FifteenMinutes),
                ("After 1 hour", FreeMemory::OneHour),
                ("Never", FreeMemory::Never),
            ]
            .map(|(label, free_memory)| {
                (
                    label,
                    ModelPreferences {
                        free_memory,
                        ..models
                    },
                )
            })
            .to_vec(),
            models,
            readonly,
            cx,
        );
        let proof = self.model_menu(
            "settings-near-proof",
            "NEAR hardware check",
            [
                ("Every message", ProofFreshness::EveryMessage),
                ("10 minutes", ProofFreshness::TenMinutes),
                ("1 hour", ProofFreshness::OneHour),
            ]
            .map(|(label, proof_freshness)| {
                (
                    label,
                    ModelPreferences {
                        proof_freshness,
                        ..models
                    },
                )
            })
            .to_vec(),
            models,
            readonly || policy.offline || !sess.security_profile.allows_near(),
            cx,
        );
        let kv_snap = self.service.kv_cache_snapshot();
        let kv_busy = readonly
            || kv_snap.shred_in_flight
            || SettingsKvToggleGlobal::is_pending(&self.window_id, cx);
        let mut model_rows = vec![
            info_row(
                "settings-idle",
                "Free memory",
                "Unload the local model after this much idle time. Applies the next time a model starts.",
                memory,
                cx,
            ),
            info_row(
                "settings-proof-age",
                "NEAR hardware check",
                "How long NEAR’s hardware check stays valid before Cloak checks again.",
                proof,
                cx,
            ),
            info_row(
                "settings-venice",
                "Venice Anonymous",
                "Include Venice’s Anonymous models, run by third-party providers, alongside private and secure hardware models.",
                Switch::new("settings-venice-anonymous")
                    .small()
                    .checked(models.venice_all_tiers)
                    .disabled(
                        readonly || policy.offline || !sess.security_profile.allows_any_cloud(),
                    )
                    .accessibility_label("Venice Anonymous")
                    .on_click(cx.listener(move |this, val: &bool, _, cx| {
                        this.save_model_preferences(
                            ModelPreferences {
                                venice_all_tiers: *val,
                                ..models
                            },
                            cx,
                        )
                    })),
                cx,
            ),
            info_row(
                "settings-cache",
                "Persist encrypted KV cache",
                "Keep encrypted prompt prefix caches across restarts. Shred Now removes the cached data on this device.",
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(self.action_btn(
                        "settings-shred-kv",
                        "Shred Now",
                        BtnStyle::Default,
                        kv_busy,
                        |this, _, cx| this.trigger_kv_cache_shred_async(cx),
                        cx,
                    ))
                    .child(
                        Switch::new("settings-persist-kv")
                            .small()
                            .checked(kv_snap.requested_sealed_persist)
                            .disabled(kv_busy)
                            .accessibility_label("Persist encrypted KV cache")
                            .on_click(cx.listener(|this, val: &bool, _, cx| {
                                this.set_kv_cache_persist_from_settings(*val, cx)
                            })),
                    ),
                cx,
            ),
        ];
        if let Some(err) = kv_snap.last_error {
            model_rows.push(text_note_row("settings-cache-error", err, false, cx));
        } else if kv_snap.shred_in_flight || kv_snap.requested_sealed_persist {
            let state = if kv_snap.shred_in_flight {
                "Shredding encrypted cache…".into()
            } else {
                format!(
                    "{} · {} cached ({})",
                    kv_snap.active_mode.label(),
                    human_plural(kv_snap.entry_count, "prefix", "prefixes"),
                    format_bytes(kv_snap.used_bytes)
                )
            };
            model_rows.push(text_note_row("settings-cache-state", state, true, cx));
        }
        let inspection = info_row(
            "settings-agent-inspection",
            "Show Agent Tooltips",
            "Show shortcuts, element IDs and commands for coding agents.",
            self.pref_switch(
                "settings-show-agent-tooltips",
                prefs.show_agent_tooltips,
                readonly,
                "Show Agent Tooltips",
                |p, v| p.show_agent_tooltips = v,
                cx,
            )
            .small(),
            cx,
        );
        let restore_row = h_flex()
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .justify_end()
            .items_center()
            .flex_wrap()
            .gap_2()
            .when(restore_open, |el| {
                el.child(div().flex_1().min_w_0().text_xs().child(
                    "Restore Settings? Wallets, keys, chats and local models stay on this device.",
                ))
            })
            .child(restore_ctrl)
            .into_any_element();

        let cover = &door.cover_traffic;
        let cover_locked = readonly
            || door.paranoid.enabled
            || policy.offline
            || sess.security_profile != SecurityProfile::PrivateCloud;
        let cover_sub = if door.paranoid.enabled {
            "Locked on while Paranoid Mode is on."
        } else if policy.offline {
            "Paused while Offline Session is active."
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => "Off while Local only is active.",
                SecurityProfile::AnonCloud => "Required with Anon only (Tor).",
                SecurityProfile::PrivateCloud => {
                    "Periodically fetches allow-listed public web pages over isolated Tor circuits."
                }
            }
        };
        let cover_checked = !policy.offline
            && (door.paranoid.enabled
                || sess.security_profile == SecurityProfile::AnonCloud
                || (cover.configured_enabled
                    && sess.security_profile == SecurityProfile::PrivateCloud));
        let cover_rows = vec![
            info_row(
                "settings-cover",
                "Cover traffic",
                "Opens public pages at intervals over isolated Tor circuits. No chat text is sent.",
                Switch::new("settings-cover-traffic")
                    .small()
                    .checked(cover_checked)
                    .disabled(cover_locked)
                    .accessibility_label("Tor cover traffic")
                    .on_click(cx.listener(|this, val: &bool, _, cx| {
                        let next = *val;
                        if this.is_any_break_ui_active(cx) {
                            return;
                        }
                        this.apply_door_config_with_pref_sync(
                            DoorGatewayConfig {
                                cover_traffic: Some(next),
                                ..DoorGatewayConfig::default()
                            },
                            Some(next),
                            None,
                            None,
                            None,
                            cx,
                        );
                    })),
                cx,
            ),
            text_note_row(
                "settings-cover-traffic-honesty",
                if cover_locked {
                    cover_sub.to_string()
                } else {
                    cover.detail.clone()
                },
                true,
                cx,
            ),
            self.cover_log(readonly, cx),
        ];

        let eff = if policy.offline {
            SecurityProfile::LocalOnly
        } else {
            sess.security_profile
        };
        let rw = &door.rewrite;
        let rw_toggle_disabled =
            in_break_ui || rw.locked_by_paranoid || eff.enforces_prompt_rewriting();
        let rw_mode_btns = h_flex().gap_1().flex_wrap().children(
            [
                (
                    FirewallRewriteMode::Review,
                    "settings-rewrite-review",
                    "Review",
                ),
                (
                    FirewallRewriteMode::Automatic,
                    "settings-rewrite-auto",
                    "Automatic",
                ),
                (FirewallRewriteMode::Off, "settings-rewrite-off", "Off"),
            ]
            .into_iter()
            .map(|(mode, id, label)| {
                let dis = in_break_ui
                    || (rw.locked_by_paranoid && mode != FirewallRewriteMode::Review)
                    || (eff.enforces_prompt_rewriting() && mode == FirewallRewriteMode::Off);
                let btn = Button::new(id)
                    .xsmall()
                    .disabled(dis)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.is_any_break_ui_active(cx) {
                            return;
                        }
                        this.apply_door_config_with_pref_sync(
                            DoorGatewayConfig {
                                rewrite_mode: Some(mode),
                                ..DoorGatewayConfig::default()
                            },
                            None,
                            Some(mode),
                            None,
                            None,
                            cx,
                        );
                    }));
                if rw.mode == mode {
                    btn.primary()
                } else {
                    btn.ghost()
                }
            }),
        );
        let rw_sub = if rw.locked_by_paranoid {
            "Locked to Review before sending while Paranoid Mode is on."
        } else if eff.enforces_prompt_rewriting() {
            "Anon only requires Review or Automatic."
        } else {
            "Rewords outbound cloud prompts locally with a grammar-constrained model."
        };
        let rewriter_rows = vec![
            row(
                narrow,
                "Enable Prompt Rewriter",
                rw_sub,
                Switch::new("settings-rewrite-toggle")
                    .checked(rw.enabled)
                    .disabled(rw_toggle_disabled)
                    .accessibility_label("Enable prompt rewriter")
                    .on_click(cx.listener(|this, val: &bool, _, cx| {
                        if this.is_any_break_ui_active(cx) {
                            return;
                        }
                        let mode = if *val {
                            FirewallRewriteMode::Review
                        } else {
                            FirewallRewriteMode::Off
                        };
                        this.apply_door_config_with_pref_sync(
                            DoorGatewayConfig {
                                rewrite_mode: Some(mode),
                                ..DoorGatewayConfig::default()
                            },
                            None,
                            Some(mode),
                            None,
                            None,
                            cx,
                        );
                    })),
                cx,
            ),
            wide_row(
                narrow,
                "Rewriting Mode",
                "Review lets you inspect the reworded prompt before sending; Automatic rewords inline.",
                rw_mode_btns,
                cx,
            ),
            text_note_row(
                "settings-rewrite-status",
                format!(
                    "Status: {} · Model: {} ({}) · llama-server: {} — {}",
                    rw.status_label,
                    rw.model_label,
                    pick(rw.model_installed, "installed", "not installed"),
                    pick(rw.binary_available, "available", "missing"),
                    rw.detail,
                ),
                false,
                cx,
            ),
        ];

        let door_toggle_label = if door.running {
            "Pause"
        } else if door.paused {
            "Resume"
        } else {
            "Start"
        };
        let mut door_spend_rows = vec![wide_row(
            narrow,
            "CloakDoor Gateway",
            &format!(
                "localhost:{active_port} · {door_label} · {} handled (loopback 127.0.0.1 only).",
                human_plural(door.requests_handled as usize, "request", "requests"),
            ),
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(self.render_door_toggle_and_restart(
                    "settings-adv-door-toggle",
                    door_toggle_label,
                    if door.running {
                        BtnStyle::Default
                    } else {
                        BtnStyle::Primary
                    },
                    "settings-adv-door-restart",
                    in_break_ui || policy.offline || door.suspended,
                    cx,
                )),
            cx,
        )];
        if let Some(err) = door.last_error.as_ref().or(door.policy_error.as_ref()) {
            door_spend_rows.push(
                div()
                    .id("settings-door-error-banner")
                    .w_full()
                    .p_2()
                    .child(banner(
                        NoticeTone::ErrorRed,
                        "CloakDoor Error",
                        err.clone(),
                        cx,
                    ))
                    .into_any_element(),
            );
        } else if let Some(reason) = door.suspend_reason.as_ref() {
            door_spend_rows.push(text_note_row(
                "settings-door-suspended-note",
                reason.clone(),
                true,
                cx,
            ));
        }
        door_spend_rows.extend([
            row(
                narrow,
                "Enable Spend Guard",
                &format!(
                    "Daily cap: {} · Monthly: {} · Per-call: {}",
                    format_usd_micros(eff_daily),
                    format_usd_micros(prefs.monthly_cap_micro_usd),
                    format_usd_micros(prefs.per_call_cap_micro_usd),
                ),
                Switch::new("settings-spend-guard-toggle")
                    .checked(prefs.spend_guard_enabled)
                    .disabled(in_break_ui)
                    .accessibility_label("Enable Spend Guard")
                    .on_click(cx.listener(|this, val: &bool, _, cx| {
                        if this.is_any_break_ui_active(cx) {
                            return;
                        }
                        let next = *val;
                        this.apply_door_config_with_pref_sync(
                            DoorGatewayConfig {
                                spend_guard_enabled: Some(next),
                                ..DoorGatewayConfig::default()
                            },
                            None,
                            None,
                            Some(next),
                            None,
                            cx,
                        );
                    })),
                cx,
            ),
            responsive_row(
                narrow,
                narrow,
                "Daily Spend Cap (USD)",
                spend_err.map(Into::into),
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(self.native_input(
                        SettingsInputField::DailySpendUsd,
                        inputs.as_ref(),
                        narrow,
                        cx,
                    ))
                    .child(self.action_btn(
                        "settings-daily-spend-save",
                        "Apply Cap",
                        BtnStyle::Default,
                        in_break_ui,
                        |this, _, cx| {
                            if this.is_any_break_ui_active(cx) {
                                this.sync_settings_door_banner(
                                    "BreakUI preview active — real Spend Guard cap unchanged."
                                        .into(),
                                    cx,
                                );
                                return;
                            }
                            let (cap, saved) = this.update_settings_both_checked(cx, |ui, p| {
                                let ok = ui.save_daily_spend_cap(p);
                                (ok.then_some(p.daily_cap_micro_usd), ok)
                            });
                            if saved && let Some(daily) = cap {
                                this.apply_daily_spend_from_settings(daily, cx);
                            }
                        },
                        cx,
                    )),
                cx,
            ),
        ]);

        settings_pane("settings-pane-advanced")
            .child(sections.mark(
                SettingsAnchor::CoverTraffic,
                settings_section(
                    "settings-group-cover-traffic",
                    "Cover Traffic",
                    None,
                    cover_rows,
                    cx,
                ),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::Models,
                settings_section("settings-group-models", "Models", None, model_rows, cx),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::AgentTooltips,
                settings_section(
                    "settings-group-agent-tooltips",
                    "Agent Inspection",
                    None,
                    [inspection],
                    cx,
                ),
                cx,
            ))
            .child(super::group_rows("settings-restore", [restore_row], cx))
            .child(sections.mark(
                SettingsAnchor::SpendGuard,
                settings_section(
                    "settings-group-door-spend",
                    "Connected Apps & Spend Guard",
                    None,
                    door_spend_rows,
                    cx,
                ),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::PromptRewriter,
                settings_section(
                    "settings-group-prompt-rewriter",
                    "Prompt Rewriter",
                    None,
                    rewriter_rows,
                    cx,
                ),
                cx,
            ))
    }

    fn render_developer_migration_rows(
        &self,
        narrow: bool,
        mig_platform: LegacySourcePlatform,
        flags: (bool, bool, bool),
        mig_report: Option<cloak_platform::migration::MigrationRunReport>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (mig_dev_ns, mig_locked, mig_simulated) = flags;
        let mig_plat_btns = enum_seg_btns(
            &[
                LegacySourcePlatform::MacOs,
                LegacySourcePlatform::Windows,
                LegacySourcePlatform::Linux,
            ],
            "mig-plat-",
            LegacySourcePlatform::label,
            mig_platform,
            cx,
            |this, plat, _, cx| this.update_settings_ui(cx, |s| s.migration_platform = plat),
        );
        let dry_run_btns: Vec<_> = [
            (
                "mig-run-dry-run",
                "Simulated Preview (Synthetic Vault)",
                BtnStyle::Primary,
                true,
            ),
            (
                "mig-run-host-dry-run",
                "Read-Only Host Vault Check",
                BtnStyle::Ghost,
                false,
            ),
        ]
        .into_iter()
        .map(|(id, label, style, simulated)| {
            self.action_btn(
                id,
                label,
                style,
                false,
                move |this, _, cx| {
                    let db = this.service.db_path();
                    let base = db
                        .parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .to_path_buf();
                    this.update_settings_ui(cx, |s| {
                        if simulated {
                            s.run_simulated_migration_preview(&base);
                        } else {
                            let legacy = cloak_core::storage::default_data_dir();
                            s.run_real_host_dry_run(&legacy);
                        }
                    });
                },
                cx,
            )
        })
        .collect();
        let mut mig_rows = vec![
            row(narrow, "Legacy Source Platform", "", mig_plat_btns, cx),
            row(
                narrow,
                "Simulate Locked Keychain / Secret Service",
                "Verifies the migrator halts safely without ever generating a replacement key.",
                self.ui_switch(
                    "mig-sim-locked",
                    mig_locked,
                    "Simulate locked keychain",
                    |s, v| s.d.migration_sim_locked = v,
                    cx,
                ),
                cx,
            ),
            wide_row(
                narrow,
                "Migration Dry-Run & Preview",
                &format!(
                    "Namespace: {} · Simulated preview uses a synthetic vault; Live OS check probes real OS secrets read-only.",
                    pick(mig_dev_ns, "dev-isolated", "standard")
                ),
                row_wrap().gap_1().children(dry_run_btns),
                cx,
            ),
        ];
        if let Some(rep) = mig_report {
            let mode_badge = pick(
                mig_simulated,
                "Simulated migration preview (synthetic vault — no host files touched)",
                "Read-only host vault dry-run (live OS store — zero bytes written)",
            );
            mig_rows.push(row(
                narrow,
                format!(
                    "{mode_badge} · {} ({})",
                    rep.phase.label(),
                    rep.inventory.platform.label()
                ),
                &format!(
                    "{} · {} provider keys · {} vault refs · {} unreadable · source untouched={}",
                    rep.summary,
                    rep.inventory.provider_key_count,
                    rep.inventory.vault_reference_count,
                    rep.preserved_unreadable_count,
                    rep.source_preserved_untouched
                ),
                quiet_value(
                    pick(rep.inventory.safe_to_proceed, "Safe", "Halted safely"),
                    cx,
                ),
                cx,
            ));
        }
        mig_rows
    }

    fn render_developer_chrome_rows(
        &self,
        flags: (bool, bool),
        tray_preview: &TrayPanelModel,
        wheel_snapshot: &RadialCommandWheelSnapshot,
        tripwire: (Option<TripwirePrompt>, u64),
        chrome_slots: &[cloak_platform::chrome::CachedWindowSlot],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let ((narrow, locked), (tripwire_active, tripwire_gen)) = (flags, tripwire);
        let mut chrome_rows = vec![wide_row(
            narrow,
            format!(
                "Tray Hero: Cloak Incognito {} ({})",
                pick(tray_preview.hero.is_on, "On", "Off"),
                tray_preview.hero.status_label
            ),
            &format!(
                "Host: {} (never truncated) · External Apps pill: {}",
                tray_preview.hero.host_display,
                tray_preview
                    .external_apps_pill
                    .as_ref()
                    .map(|(l, _)| l.as_str())
                    .unwrap_or("none (zero duplicate Paused pill)")
            ),
            btn_pair(
                self.action_btn(
                    "chrome-cycle-10x",
                    "Run 10× Handle Reuse Cycle",
                    BtnStyle::Default,
                    false,
                    |this, _, cx| {
                        this.update_settings_ui(cx, |s| {
                            for _ in 0..10 {
                                let g = s
                                    .d
                                    .chrome_manager
                                    .show(TransientSurfaceKind::CommandWheel, true);
                                s.d.chrome_manager
                                    .hide(TransientSurfaceKind::CommandWheel, Some(g));
                            }
                            if let Some(slot) =
                                s.d.chrome_manager.slot(TransientSurfaceKind::CommandWheel)
                            {
                                s.d.chrome_preview_notice = Some(format!(
                                    "CommandWheel cached handle: allocs={}, reuses={}, hide_purges={}, sensitive={}",
                                    slot.alloc_count,
                                    slot.reuse_count,
                                    slot.hide_purge_count,
                                    slot.has_sensitive_state
                                ));
                            }
                        });
                    },
                    cx,
                ),
                self.action_btn(
                    "chrome-preview-tripwire",
                    pick(locked, "Tripwire HUD (Locked)", "Preview Tripwire HUD"),
                    BtnStyle::Ghost,
                    locked,
                    |this, _, cx| {
                        if this.session.read(cx).locked {
                            return;
                        }
                        this.update_settings_ui(cx, |s| {
                            s.d.tripwire_hud.enqueue(
                                TripwirePrompt {
                                    id: "preview-tripwire-1".into(),
                                    app_name: "Claude Code".into(),
                                    destination: "Venice".into(),
                                    secret_kinds: vec!["OpenAI API Key".into(), "Env Secret".into()],
                                    can_reroute_local: true,
                                    remaining_ms: 8000,
                                    total_ms: 8000,
                                    is_preview: true,
                                },
                                &mut s.d.chrome_manager,
                            );
                        });
                    },
                    cx,
                ),
            )
            .gap_1(),
            cx,
        )];
        if let Some(tp) = tripwire_active {
            let resolve_btns = [
                (
                    "tripwire-block",
                    "Block",
                    BtnStyle::Danger,
                    TripwireDecision::Block,
                    "Tripwire resolved: Blocked safely.",
                ),
                (
                    "tripwire-scrub",
                    "Scrub & Send",
                    BtnStyle::Default,
                    TripwireDecision::ScrubAndSend,
                    "Tripwire resolved: Scrub & Send.",
                ),
            ]
            .into_iter()
            .map(|(id, lbl, style, dec, msg)| {
                self.action_btn(
                    id,
                    lbl,
                    style,
                    false,
                    move |this, _, cx| {
                        this.update_settings_ui(cx, |s| {
                            let _ = s.d.tripwire_hud.resolve(
                                tripwire_gen,
                                dec,
                                &mut s.d.chrome_manager,
                            );
                            s.d.chrome_preview_notice = Some(msg.into());
                        });
                    },
                    cx,
                )
            });
            chrome_rows.push(row(
                narrow,
                format!("Tripwire HUD — {} -> {}", tp.app_name, tp.destination),
                &format!("Detected: {}", tp.secret_kinds.join(", ")),
                h_flex().gap_1().children(resolve_btns),
                cx,
            ));
        }
        let shell_toggles: Vec<_> = [
            (
                "dev-toggle-command-wheel",
                "Command Wheel",
                BtnStyle::Default,
                ShellCommand::ToggleCommandWheel,
            ),
            (
                "dev-toggle-quick-bar",
                "Quick Bar",
                BtnStyle::Ghost,
                ShellCommand::ToggleQuickBar,
            ),
        ]
        .into_iter()
        .map(|(id, lbl, style, cmd)| {
            self.action_btn(
                id,
                lbl,
                style,
                false,
                move |this, w, cx| {
                    let _ = this.dispatch_shell_command(cmd.clone(), w, cx);
                },
                cx,
            )
        })
        .collect();
        chrome_rows.push(
            v_flex()
                .p_3()
                .gap_2()
                .child(
                    wrap_bar()
                        .justify_between()
                        .child(section_heading_xs(format!(
                            "6-Sector Apps Radial Command Wheel · Hub: {} ({})",
                            wheel_snapshot.hub_title, wheel_snapshot.hub_subtitle
                        )))
                        .child(h_flex().gap_1().children(shell_toggles)),
                )
                .child(h_flex().w_full().gap_2().flex_wrap().children(
                    WheelSector::ALL.into_iter().map(|sector| {
                        let items = wheel_snapshot
                            .sectors
                            .get(&sector)
                            .cloned()
                            .unwrap_or_default();
                        let enabled_cnt = items.iter().filter(|i| i.enabled).count();
                        v_flex()
                            .min_w(px(124.))
                            .flex_1()
                            .p_2()
                            .gap_0p5()
                            .rounded(px(8.))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(section_heading_xs(format!(
                                "{} ({}/{})",
                                sector.title(),
                                enabled_cnt,
                                items.len()
                            )))
                            .children(items.into_iter().map(|it| {
                                let cmd = it.command.clone();
                                self.action_btn(
                                    format!("wheel-preview-{}", it.id),
                                    if it.enabled {
                                        it.title
                                    } else {
                                        format!("{} (gated)", it.title)
                                    },
                                    BtnStyle::Ghost,
                                    !it.enabled,
                                    move |this, w, cx| {
                                        let _ = this.dispatch_shell_command(cmd.clone(), w, cx);
                                    },
                                    cx,
                                )
                            }))
                    }),
                ))
                .into_any_element(),
        );
        if !chrome_slots.is_empty() {
            let summary: Vec<String> = chrome_slots
                .iter()
                .map(|s| {
                    format!(
                        "{} (alloc={}, reuse={}, purge={})",
                        s.kind.label(),
                        s.alloc_count,
                        s.reuse_count,
                        s.hide_purge_count
                    )
                })
                .collect();
            chrome_rows.push(text_note_row(
                "settings-chrome-handles",
                format!("Cached Handles: {}", summary.join(" · ")),
                true,
                cx,
            ));
        }
        chrome_rows
    }

    pub(super) fn render_tab_developer(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let db_path = self.service.db_path();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &db_path, cx);
        let sections = st.d.sections.clone();
        let inputs = st.inputs.clone();
        let port_error = st.d.door_port_error.clone();
        let port_changed =
            st.draft(SettingsInputField::DoorPort).trim() != prefs.door_port.to_string();
        let (narrow_preview, mig_platform, mig_dev_ns) = (
            st.d.narrow_preview_320,
            st.migration_platform,
            st.migration_dev_namespace,
        );
        let (mig_locked, mig_simulated, mig_report, chrome_slots, chrome_notice) = (
            st.d.migration_sim_locked,
            st.d.migration_report_is_simulated,
            st.d.migration_report.clone(),
            st.d.chrome_manager.all_slots(),
            st.d.chrome_preview_notice.clone(),
        );
        let tripwire = (
            (!sess.locked)
                .then(|| st.d.tripwire_hud.active().cloned())
                .flatten(),
            st.d.tripwire_hud.generation(),
        );
        let door = self.service.door_gateway_snapshot();
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let hidden_spheres = prefs.hidden_spheres.clone();
        let door_status = if door.running {
            DoorStatusKind::Open
        } else if let Some(err) = door.last_error {
            DoorStatusKind::Refused(err)
        } else {
            DoorStatusKind::Closed
        };

        let pending_proposals = self.inbox.read(cx).pending_count();
        let tray_preview = TrayPanelModel::build(TrayPanelInput {
            door_paused: door.paused,
            door_status,
            port: door_port,
            tor_running: door.cover_traffic.tor_available,
            tor_starting: false,
            needs_attention: sess.locked,
            live_grant_count: usize::from(break_mode == BreakUiMode::One),
            offline_session_enforced: sess.offline_session_enforced,
            pending_proposals,
            local_model: LocalModelTraySlot::Loaded {
                name: pick(
                    break_mode == BreakUiMode::WorstCase,
                    "DeepSeek-V4.1-Flash-1214-UD-IQ1_M (64GB+ Workstation Quant)",
                    "Qwen3-8B-Q4",
                )
                .into(),
                detail: "~5.4 GB in memory".into(),
            },
        });
        let wheel_platform = WheelPlatform::current();
        let wheel_snapshot = RadialCommandWheelSnapshot::build(
            &CommandWheelContext {
                profile: from_core_profile(sess.security_profile),
                offline_session_enforced: sess.offline_session_enforced,
                local_ready: !self.service.workspace_agent_snapshot().missing_local_model,
                connected_apps_count: if break_mode == BreakUiMode::One { 1 } else { 3 },
                apps_paused: sess.apps_paused,
                pending_proposals_count: pending_proposals,
                platform: wheel_platform,
                pinned_sphere_apps: self.command_wheel_state(cx).pinned_sphere_apps,
                darkbloom_available: wheel_platform == WheelPlatform::MacOs,
                ..CommandWheelContext::default()
            }
            .with_hidden_spheres(&hidden_spheres),
        );
        let ksni_tray = LinuxKsniTrayModel::build(
            &wheel_snapshot.hub_title,
            sess.apps_paused,
            door_port,
            sess.locked,
            !sess.offline_session_enforced
                && sess.security_profile == SecurityProfile::PrivateCloud,
        );
        let break_btns = seg_btns(
            BreakUiMode::ALL
                .iter()
                .copied()
                .map(|m| (m, m.id().to_owned(), m.label())),
            break_mode,
            cx,
            |this, mode, _, cx| this.set_break_ui_mode(mode, cx),
        );
        let mig_rows = self.render_developer_migration_rows(
            narrow,
            mig_platform,
            (mig_dev_ns, mig_locked, mig_simulated),
            mig_report,
            cx,
        );
        let chrome_rows = self.render_developer_chrome_rows(
            (narrow, sess.locked),
            &tray_preview,
            &wheel_snapshot,
            tripwire,
            &chrome_slots,
            cx,
        );

        let chat_chunks = self.chat.read(cx).replay.total_chunks_emitted;
        let host_store = self.host_readonly.read(cx).clone();
        let ws_agent = self.service.workspace_agent_snapshot();
        let live_diag_rows = vec![
            row(
                narrow,
                "Policy Epoch · Service Gen · Accounting Rev",
                "Live service counters moved out of permanent sidebar chrome.",
                quiet_value(
                    format!(
                        "Epoch {} · Gen {} · Rev {}",
                        sess.policy_epoch, sess.service_generation, sess.accounting_revision
                    ),
                    cx,
                ),
                cx,
            ),
            row(
                narrow,
                "Chat Stream Chunks & Thread State",
                &format!(
                    "Window {} · {} saved threads · active sphere {}",
                    self.window_id,
                    ws_agent.thread_summaries.len(),
                    self.active_sphere.full_title()
                ),
                quiet_value(
                    cloak_ui_kit::human_plural(chat_chunks as usize, "chunk", "chunks"),
                    cx,
                ),
                cx,
            ),
        ];

        let probed_helpers = {
            let g = cx.default_global::<DevHelperProbeGlobal>();
            if !g.probed {
                g.entries = run_dev_helper_probe();
                g.probed = true;
            }
            g.entries.clone()
        };
        let staged_count = probed_helpers
            .iter()
            .filter(|(_, _, p)| p.is_some())
            .count();
        let mut helper_rows: Vec<AnyElement> = vec![row(
            narrow,
            "Bundled Helper Probe",
            &format!(
                "{staged_count}/{} local helper binaries staged",
                probed_helpers.len()
            ),
            self.action_btn(
                "dev-reprobe-helpers",
                "Re-probe Helpers",
                BtnStyle::Ghost,
                false,
                |_, _, cx| {
                    let entries = run_dev_helper_probe();
                    cx.set_global(DevHelperProbeGlobal {
                        probed: true,
                        entries,
                    });
                    cx.notify();
                },
                cx,
            ),
            cx,
        )];
        helper_rows.extend(probed_helpers.into_iter().map(|(bin_name, desc, found)| {
            let status_txt = match found {
                Some(p) => format!("Staged ({})", middle_truncate(&p, 34)),
                None => "Not staged in this build".into(),
            };
            row(narrow, bin_name, desc, quiet_value(status_txt, cx), cx)
        }));

        let mut session_log_lines = vec![format!(
            "posture={} offline={} locked={} tor={} door=127.0.0.1:{} epoch={} gen={} rev={}",
            profile_wire_str(sess.security_profile),
            sess.offline_session_enforced,
            sess.locked,
            sess.tor_available,
            door_port,
            sess.policy_epoch,
            sess.service_generation,
            sess.accounting_revision,
        )];
        if let Some(ref note) = sess.last_notice {
            session_log_lines.push(format!("notice: {note}"));
        }
        if !sess.last_announcement.trim().is_empty() {
            session_log_lines.push(format!("announcement: {}", sess.last_announcement));
        }
        if let Some(ref dl) = host_store.last_deep_link {
            session_log_lines.push(format!("deep_link: {dl}"));
        }
        if let Some(ref n) = host_store.last_notification {
            session_log_lines.push(format!("notification [{}]: {}", n.category, n.title));
        }
        let redacted_session_log = redact_diagnostic_text(&session_log_lines.join("\n"));
        let copy_log = redacted_session_log.clone();
        let session_log_rows = vec![
            row(
                narrow,
                "Redacted Live Session Log",
                "Strips secrets, bearer tokens, and keys locally before display or copy.",
                self.action_btn(
                    "dev-copy-session-log",
                    "Copy Redacted Log",
                    BtnStyle::Ghost,
                    false,
                    move |this, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_log.clone()));
                        this.update_settings_ui(cx, |s| {
                            s.d.status_banner = Some("Copied redacted session log.".into());
                        });
                    },
                    cx,
                ),
                cx,
            ),
            code_preview("dev-session-log-preview", &redacted_session_log),
        ];

        let readonly = sess.locked
            || break_mode != BreakUiMode::Normal
            || self.service.has_external_readonly_host();
        let save = self.action_btn(
            "settings-door-port-save",
            "Save",
            BtnStyle::Default,
            readonly || !port_changed,
            |this, _, cx| {
                if this.is_any_break_ui_active(cx) {
                    this.sync_settings_door_banner(
                        "BreakUI preview active — real CloakDoor port unchanged.".into(),
                        cx,
                    );
                    return;
                }
                let (applied, saved) = this.update_settings_both_checked(cx, |ui, p| {
                    let ok = ui.save_door_port(p);
                    (ok.then_some(p.door_port), ok)
                });
                if saved && let Some(port) = applied {
                    this.apply_door_port_from_settings(port, cx);
                }
            },
            cx,
        );
        let mut ports = vec![info_row(
            "settings-connected-port",
            "Port",
            "The port Connected Apps use. Only apps on this device can connect.",
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(self.native_input(SettingsInputField::DoorPort, inputs.as_ref(), false, cx))
                .child(save),
            cx,
        )];
        if let Some(error) = port_error {
            ports.push(text_note_row("settings-port-error", error, false, cx));
        }
        let local = self.service.running_model_worker();
        let commands = if door.rewrite.worker_running
            || door.cover_traffic.tor_available
            || local.is_some()
        {
            v_flex()
                .gap_2()
                .items_center()
                .justify_center()
                .when_some(local, |d, title| d.child(format!("llama-server · {title}")))
                .when(door.rewrite.worker_running, |d| {
                    d.child(format!("Local rewriter · {}", door.rewrite.model_label))
                })
                .when(door.cover_traffic.tor_available, |d| {
                    d.child("Tor connection available")
                })
        } else {
            v_flex()
                .items_center()
                .justify_center()
                .gap_1()
                .child(
                    lucide_icon(LucideIcon::Command, 32.).text_color(cx.theme().muted_foreground),
                )
                .child(div().font_medium().child("No Active Subprocesses"))
                .child(
                    div()
                        .max_w(px(354.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child("Tor and local inference worker status appear here while they run."),
                )
        };
        let feedback = info_row(
            "settings-developer-feedback",
            "Feedback & Diagnostic Report",
            "Review your report before sharing it.",
            self.action_btn(
                "dev-open-feedback",
                "Open Feedback…",
                BtnStyle::Default,
                false,
                |this, window, cx| {
                    this.open_settings_at(SettingsAnchor::Feedback, window, cx);
                },
                cx,
            ),
            cx,
        );
        settings_pane("settings-pane-developer")
            .child(sections.mark(SettingsAnchor::Server,
                settings_section("settings-group-connected-server", "Connected Apps Server", None, ports, cx), cx))
            .child(settings_section("settings-group-spawned-commands","Spawned Commands",None,[
                commands.w_full().min_w_0().min_h(px(167.)).p_3().text_size(px(13.)).into_any_element()
            ],cx))
            .child(settings_section("settings-group-session-log","Session Log",None,session_log_rows,cx))
            .child(settings_section("settings-group-diagnostics","Diagnostics",None,[feedback],cx))
            .child(settings_section("settings-group-live-diagnostics","Live Diagnostics",None,live_diag_rows,cx))
            .child(settings_section("settings-group-helpers","Bundled Helpers",None,helper_rows,cx))
            .when(cloak_ui_kit::SHOW_BREAK_UI, |el| {
                el.child(sections.mark(SettingsAnchor::BreakUi, settings_section(
                    "settings-group-break-ui",
                    "BreakUI Worst-Case Stress Mode (Dev-Only)",
                    Some(
                        "Swaps realistic worst-case, empty, singular, and 1,050-row virtualized datasets at the data boundary."
                            .into(),
                    ),
                    [
                        wide_row(
                            narrow,
                            "Active Dataset Fixture",
                            &format!("Current mode: {}", break_mode.label()),
                            break_btns,
                            cx,
                        ),
                        row(
                            narrow,
                            "320px Narrow Pane Stress Preview",
                            "Tests worst-case stacked layout without clipping or horizontal scroll.",
                            self.ui_switch(
                                "dev-narrow-320",
                                narrow_preview,
                                "320px narrow pane stress preview",
                                |s, v| s.d.narrow_preview_320 = v,
                                cx,
                            ),
                            cx,
                        ),
                    ],
                    cx,
                ), cx))
            })
            .child(sections.mark(SettingsAnchor::Migration, settings_section(
                "settings-group-migration",
                "Lossless Legacy Migration Dry-Run Inspector",
                Some(
                    "Read-only scan across macOS (.conversation + 14 Keychain services + vaults) \
                     and Windows/Linux (chat-history.sqlite3)."
                        .into(),
                ),
                mig_rows,
                cx,
            ), cx))
            .child(section_sub(
                "Shell Chrome, 6-Sector Command Wheel & Cached Transient Handles",
                format!(
                    "macOS bridges: {} App Intents + {} AppleScript verbs · Linux ksni zero-GTK3={}",
                    MACOS_APP_INTENTS.len(),
                    MACOS_APPLESCRIPT_COMMANDS.len(),
                    ksni_tray.requires_zero_gtk3
                ),
                cx,
            ))
            .when_some(chrome_notice, |el, msg| {
                el.child(banner(NoticeTone::InfoBlue, "Chrome Lifecycle", msg, cx))
            })
            .child(sections.mark(SettingsAnchor::Chrome, super::group_rows("settings-group-chrome-preview", chrome_rows, cx), cx))
    }
}

// Logs and receipts are literal text, even when an entry contains Markdown fences.
fn code_preview(id: &'static str, body: &str) -> AnyElement {
    let longest = body.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    preview_row(
        crate::spheres::offline_markdown(id, format!("{fence}text\n{body}\n{fence}"))
            .link(|_, _| None),
    )
}
