//! System Settings tabs (7–9): Status & Proofs, Advanced, Developer
//! (Feedback lives in `feedback.rs`).

use super::SettingsAnchor as A;
use super::engine::{BStyle, Page, col, hrow, info_btn, md_row, muted};
use super::schema::{
    AsyncSlot, SettingsGlobal, SettingsInputField as F, effective_formal_spec_rows,
    profile_wire_str,
};
use super::tabs_primary::door_gateway_short_status;
use crate::router::from_core_profile;
use crate::runtime_packs::{
    PackPolicy, RuntimePackGroup, RuntimePackStatus, RuntimePacksGlobal, pack_action_view,
};
use crate::state::{GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use cloak_core::FirewallRewriteMode as RM;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile as SP;
use cloak_core::state::{FreeMemory, ProofFreshness};
use cloak_core::trust_bundle::{RECEIPT_SCHEMA_VERSION, formal_verification_catalog};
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
    ActionBar, BrandMark, BreakUiMode as BM, Btn, ConfirmSheet, CopySecretButton, EmptyState,
    FormPageBuilder, Format, LucideIcon, MetricStrip, NoticeTone, PostureBanner, Row, ThemeTokens,
    UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

const PACK_GROUPS: [RuntimePackGroup; 3] = [
    RuntimePackGroup::LocalAi,
    RuntimePackGroup::PrivateCloudSandbox,
    RuntimePackGroup::PrivateMoney,
];

fn pack_group_meta(g: RuntimePackGroup) -> (&'static str, &'static str) {
    use cloak_desktop_service::domains::workspace_agent::execution_guest::{
        ExecutionBackendDescriptor, ExecutionHostBackendKind as K,
        current_host_has_execution_backend,
    };
    match g {
        RuntimePackGroup::LocalAi => (
            "Local AI (Optional)",
            "Optional on-device engines — skip if you use GGUF or Cloud only.",
        ),
        RuntimePackGroup::PrivateCloudSandbox => (
            "Private Cloud & Sealed Sandbox (Optional)",
            if !current_host_has_execution_backend() {
                Format::pick(
                    PlatformCapabilities::current().is_macos(),
                    "Orbio runs on all hosts; isolated Linux guest checks are not supported on Intel macOS \
                     (file review, apply, and undo stay available everywhere).",
                    "Orbio runs on all hosts; isolated Linux guest checks are not supported on this architecture \
                     (file review, apply, and undo stay available everywhere).",
                )
            } else {
                match ExecutionBackendDescriptor::current().kind {
                    K::MacOsVirtualizationFramework => {
                        "Optional isolation runtimes for Sealed Agent Box, zkAPI, or Orbio \
                        (Apple Silicon macOS uses Virtualization.framework)."
                    }
                    K::LinuxKvmFirecracker => {
                        "Orbio runs on all hosts; Linux x86_64/aarch64 isolated checks use KVM/Firecracker \
                        once a matching pinned guest pack is staged (file review, apply, and undo stay available everywhere)."
                    }
                    K::WindowsHyperVHcs => {
                        "Orbio runs on all hosts; Windows 11 x64 isolated checks use Hyper-V HCS once a \
                        matching pinned guest pack and helper are staged (file review, apply, and undo stay available everywhere)."
                    }
                }
            },
        ),
        RuntimePackGroup::PrivateMoney => (
            "Private Money (Opt-in · Over Tor)",
            "Downloads strictly over Tor so your opt-in is not linked to your home IP.",
        ),
    }
}

fn sync_local_kv_snapshot(wid: &str, snap: KvCacheRuntimeSnapshot, cx: &mut App) {
    crate::spheres::local::local_ui_entity(wid, cx).update(cx, |s, cx| {
        s.kv_cache_gen = s.kv_cache_gen.saturating_add(1);
        s.kv_cache_entries = snap.entry_count;
        s.kv_cache_bytes = snap.used_bytes;
        s.kv_cache_sealed = snap.active_mode == KvCacheMode::Sealed;
        s.kv_cache_snapshot = Some(snap);
        s.kv_cache_busy = false;
        cx.notify();
    });
}

const DEV_HELPER_SPECS: &[(&str, &str)] = &[
    ("cloak-agent", "Confined local project agent worker"),
    ("cloak-share-worker", "Local share & export helper"),
    ("cloak-dictate", "On-device speech dictation helper"),
    (
        "cloak-near",
        "Hardware enclave attestation & E2EE v4 helper (NEAR AI / Phala)",
    ),
    (
        "cloak-sender",
        "Private cloud Tor & MPP payment sender helper",
    ),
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
    let dirs = [
        ".",
        "../Helpers",
        "../Resources/web-tools",
        "binaries",
        "web-tools",
        "../lib/regents-cloak",
        "../lib/regents-cloak/web-tools",
    ];
    DEV_HELPER_SPECS
        .iter()
        .map(|&(bin, desc)| {
            let name = PlatformCapabilities::current().executable_name(bin);
            let found = exe.as_ref().and_then(|e| {
                cloak_core::sidecar_integrity::resolve_sidecar_path(
                    Some(e),
                    None,
                    None,
                    None,
                    &[name.as_str()],
                    &dirs,
                    &[],
                    false,
                    false,
                )
            });
            (bin, desc, found.map(|p| p.display().to_string()))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum SysAct {
    ToggleProofs,
    OpenDiag,
    ReplayOnb,
    Credits,
    VerifyBundle,
    TestExpiry,
    ToggleTech,
    SetCover(bool),
    ClearCover(CoverLogClear),
    SetFreeMem(FreeMemory),
    SetProofFresh(ProofFreshness),
    SetVenice(bool),
    SetKvPersist(bool),
    ShredKv,
    SetAgentTooltips(bool),
    OpenRestore,
    SetSpendGuard(bool),
    RetrySpendSave,
    SetRewrite(RM),
    SetRewriteOn(bool),
    CommitPort,
    OpenFeedback,
    ReprobeHelpers,
    SetBreakUi(BM),
    SetNarrow320(bool),
    SetMigPlatform(LegacySourcePlatform),
    SetMigLocked(bool),
    RunMigration(bool),
    CycleChrome,
    PreviewTripwire,
    ResolveTripwire(u64, TripwireDecision, &'static str),
    ToggleWheel,
    ToggleQuickBar,
}

impl WorkspaceWindow {
    fn run_sys_act(&mut self, act: SysAct, w: &mut Window, cx: &mut Context<Self>) {
        match act {
            SysAct::ToggleProofs => self.tog_ui(cx, |u| &mut u.show_proofs),
            SysAct::OpenDiag => self.open_diagnostic_report(w, cx),
            SysAct::ReplayOnb => self.in_workspace(w, cx, |ws, w, cx| ws.replay_onboarding_and_tour(w, cx)),
            SysAct::Credits => {
                w.open_dialog(cx, |d, w, _| {
                    let md = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../THIRD_PARTY_NOTICES.md")).into();
                    let body = ConfirmSheet::clamped_scroll("settings-credits-scroll", w)
                        .child(md_row("settings-attribution", md));
                    ConfirmSheet::dialog(d, "Credits", 580.).child(body)
                });
            }
            SysAct::VerifyBundle => {
                let prof = self.session.read(cx).security_profile;
                let rel = crate::updater::current_bundle_identity(cx).display_version();
                self.update_settings_ui(cx, |u| u.generate_and_verify_trust_bundle(prof, rel));
            }
            SysAct::TestExpiry => self.send_test_alert(true, cx),
            SysAct::ToggleTech => self.tog_ui(cx, |u| &mut u.show_technical),
            SysAct::SetCover(v) => self.apply_door_pref(Some(v), None, cx),
            SysAct::ClearCover(which) => {
                if let Err(e) = self.service.clear_cover_entries(which) {
                    self.update_settings_ui(cx, |s| s.status_banner = Some(format!("Could not clear cover log. {e}")));
                }
                cx.notify();
            }
            SysAct::SetFreeMem(free_memory) => {
                let cur = self.service.model_preferences();
                self.save_model_preferences(ModelPreferences { free_memory, ..cur }, cx);
            }
            SysAct::SetProofFresh(proof_freshness) => {
                let cur = self.service.model_preferences();
                self.save_model_preferences(ModelPreferences { proof_freshness, ..cur }, cx);
            }
            SysAct::SetVenice(venice_all_tiers) => {
                let cur = self.service.model_preferences();
                self.save_model_preferences(ModelPreferences { venice_all_tiers, ..cur }, cx);
            }
            SysAct::SetKvPersist(v) => self.set_kv_cache_persist_from_settings(v, cx),
            SysAct::ShredKv => self.trigger_kv_cache_shred_async(cx),
            SysAct::SetAgentTooltips(v) => { self.update_settings_prefs(cx, |pr| pr.show_agent_tooltips = v); }
            SysAct::OpenRestore => self.update_settings_ui(cx, |u| u.restore_confirm_open = true),
            SysAct::SetSpendGuard(v) => self.set_spend_guard(v, cx),
            SysAct::RetrySpendSave => {
                let cur = self.service.door_gateway_spend_policy();
                self.update_settings_prefs(cx, |pr| {
                    pr.spend_guard_enabled = cur.enabled;
                    pr.daily_cap_micro_usd = cur.daily_limit_micro_usd;
                });
            }
            SysAct::SetRewrite(m) => self.apply_door_pref(None, Some(m), cx),
            SysAct::SetRewriteOn(v) => self.apply_door_pref(None, Some(if v { RM::Review } else { RM::Off }), cx),
            SysAct::CommitPort => self.commit_settings_field(F::DoorPort, w, cx),
            SysAct::OpenFeedback => { self.open_settings_at(A::Feedback, w, cx); }
            SysAct::ReprobeHelpers => {
                cx.set_global(DevHelperProbeGlobal { probed: true, entries: run_dev_helper_probe() });
                cx.notify();
            }
            SysAct::SetBreakUi(m) => self.set_break_ui_mode(m, cx),
            SysAct::SetNarrow320(v) => self.update_settings_ui(cx, |u| u.narrow_preview_320 = v),
            SysAct::SetMigPlatform(pl) => self.update_settings_ui(cx, |u| u.migration_platform = pl),
            SysAct::SetMigLocked(v) => self.update_settings_ui(cx, |u| u.migration_sim_locked = v),
            SysAct::RunMigration(sim) => {
                let base = if sim {
                    self.service.db_path().parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf()
                } else {
                    cloak_core::storage::default_data_dir()
                };
                self.update_settings_ui(cx, |u| u.run_migration_dry_run(&base, sim));
            }
            SysAct::CycleChrome => self.update_settings_ui(cx, |u| {
                for _ in 0..10 {
                    let g = u.chrome_manager.show(TransientSurfaceKind::CommandWheel, true);
                    u.chrome_manager.hide(TransientSurfaceKind::CommandWheel, Some(g));
                }
                if let Some(sl) = u.chrome_manager.slot(TransientSurfaceKind::CommandWheel) {
                    u.chrome_preview_notice = Some(format!(
                        "CommandWheel cached handle: allocs={}, reuses={}, hide_purges={}, sensitive={}",
                        sl.alloc_count, sl.reuse_count, sl.hide_purge_count, sl.has_sensitive_state
                    ));
                }
            }),
            SysAct::PreviewTripwire => {
                if !self.session.read(cx).locked {
                    self.update_settings_ui(cx, |u| {
                        u.tripwire_hud.enqueue(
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
                            &mut u.chrome_manager,
                        );
                    });
                }
            }
            SysAct::ResolveTripwire(g, dec, msg) => self.update_settings_ui(cx, |u| {
                let _ = u.tripwire_hud.resolve(g, dec, &mut u.chrome_manager);
                u.chrome_preview_notice = Some(msg.into());
            }),
            SysAct::ToggleWheel => { let _ = self.dispatch_shell_command(ShellCommand::ToggleCommandWheel, w, cx); }
            SysAct::ToggleQuickBar => { let _ = self.dispatch_shell_command(ShellCommand::ToggleQuickBar, w, cx); }
        }
    }

    fn set_kv_cache_persist_from_settings(&mut self, persist: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let (svc, wid) = (self.service.clone(), self.window_id.clone());
        let (g, abort) = SettingsGlobal::bump_slot(
            &self.window_id,
            &self.service.db_path(),
            AsyncSlot::KvToggle,
            true,
            cx,
        );
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            (&abort, None),
            move |ws, cx| {
                (SettingsGlobal::slot_gen(&ws.window_id, AsyncSlot::KvToggle, cx) == Some(g))
                    .then(|| GuardToken::from_session(ws.session.read(cx), g, None, false))?
            },
            async move { svc.kv_cache_set_sealed_persist(persist) },
            move |this, res, cx| {
                if !SettingsGlobal::finish_slot_if_current(&wid, AsyncSlot::KvToggle, g, cx) {
                    return;
                }
                let (snap, msg) = match res {
                    Ok(s) => (
                        s.clone(),
                        format!(
                            "Encrypted KV cache updated: {} ({}).",
                            s.active_mode.label(),
                            Format::pick(
                                s.requested_sealed_persist,
                                "sealed persistence on",
                                "ephemeral default"
                            )
                        ),
                    ),
                    Err(e) => (this.service.kv_cache_snapshot(), e),
                };
                let req = snap.requested_sealed_persist;
                sync_local_kv_snapshot(&wid, snap, cx);
                this.update_settings_prefs(cx, |p| p.persist_kv_cache = req);
                this.update_settings_ui(cx, |u| u.status_banner = Some(msg));
            },
        );
        if !ok {
            SettingsGlobal::finish_slot_if_current(&self.window_id, AsyncSlot::KvToggle, g, cx);
        }
        cx.notify();
    }

    pub(super) fn open_diagnostic_report(&self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = &self.host_readonly.read(cx).host;
        let caps = PlatformCapabilities::current();
        let id = crate::updater::current_bundle_identity(cx);
        let report = redact_diagnostic_text(&format!(
            "{} {}\n{} ({})\nProfile {}\nOffline {}\nConnected Apps port {}\n\
             Providers {}\nLocal models {}\nOffline packs {}\nCatalog {}",
            id.display_name,
            id.display_version(),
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
        self.open_settings_dialog(
            "Diagnostic Report",
            472.,
            true,
            window,
            cx,
            move |_, w, cx| {
                let done = Btn::ghost("settings-close-report", "Done", |_, w, cx| {
                    w.close_dialog(cx)
                })
                .with_variant(ButtonVariant::Default)
                .small();
                let copy = CopySecretButton::labeled(
                    "settings-copy-report",
                    "Copy Report",
                    report.clone(),
                    false,
                )
                .primary()
                .small();
                let body = ConfirmSheet::clamped_scroll("settings-report-scroll", w)
                    .gap_2()
                    .child(UiSurface::quiet(
                        "Review this local report before sharing it. Nothing has been sent.",
                        cx,
                    ))
                    .child(
                        UiSurface::inset_text(report.clone(), false, cx)
                            .id("settings-report-text")
                            .flex_shrink_0()
                            .p_3()
                            .text_sm()
                            .bg(cx.theme().secondary),
                    )
                    .into_any_element();
                let footer = ActionBar::new("settings-report-actions")
                    .secondary(done)
                    .primary(copy)
                    .render(cx)
                    .into_any_element();
                (body, footer)
            },
        );
    }

    fn add_status_model_sec(&self, p: &mut Page<SysAct>) {
        let Ok(pin) = cloak_core::models::rewording_model() else {
            return;
        };
        let Some(url) = pin
            .files
            .iter()
            .find(|f| f.is_weights_gguf())
            .map(|f| f.download_url("https://huggingface.co"))
        else {
            return;
        };
        let state = crate::spheres::local::local_ui_entity(&self.window_id, p.cx).read(p.cx);
        let active = state
            .active_download
            .as_ref()
            .filter(|d| d.matches_model(&pin.name, None));
        let busy = state.active_download.is_some() && active.is_none();
        let sess = self.session.read(p.cx);
        let blocked = active.is_none()
            && !crate::spheres::local::direct_downloads_allowed(
                sess.security_profile,
                sess.offline_session_enforced,
            );
        let msg =
            if blocked {
                Some(Format::pick(
                sess.offline_session_enforced,
                "Turn off Offline Session to download this model.",
                "Choose All modes in General to download this model, or import it from disk.",
            ).into())
            } else {
                active
                    .map(|d| {
                        let v = d.view();
                        match (v.progress_percent(), v.last_progress.as_ref()) {
                            (Some(n), Some(pr)) if pr.overall_total_bytes > 0 => format!(
                                "Downloading model… {} / {} ({n}%)",
                                Format::bytes(pr.overall_bytes_downloaded),
                                Format::bytes(pr.overall_total_bytes)
                            ),
                            (Some(n), _) => format!("Downloading model… {n}%"),
                            (None, _) => "Downloading model…".into(),
                        }
                    })
                    .or_else(|| {
                        state.status_notice.clone().filter(|s| {
                            s.contains(&pin.label)
                                || s.contains(&pin.name)
                                || state.blocked_download_label.as_deref() == Some(&pin.label)
                        })
                    })
            };
        let dis = busy
            || blocked
            || self.is_any_break_ui_active(p.cx)
            || self.service.has_external_readonly_host();
        let (title, size, is_active) = (
            format!("Download {}", pin.label),
            pin.total_bytes,
            active.is_some(),
        );
        let btn = self
            .s_btn(
                "settings-rewriter-download",
                Format::pick(is_active, "Cancel", "Download"),
                dis,
                move |t, _, cx| t.handle_rewriter_download(&pin, cx),
                p.cx,
            )
            .primary();
        p.sec("settings-group-rewriter-download", title, None);
        p.note("settings-download-intro",
            "Tor routes cloud traffic; with rewriting on, Cloak uses this local model alongside Tor \
             to reword prompts on your device before sending them to a cloud provider.", false);
        p.kv("Size", format!("{:.2} GB", size as f64 / 1e9));
        p.kv("From", "huggingface.co");
        p.note("settings-download-source", url, false);
        p.note("settings-download-notice",
            "This download goes directly to huggingface.co and its servers, which see your internet \
             address and the file you request.", true);
        if let Some(m) = msg {
            p.note("settings-download-message", m, true);
        }
        let bar = ActionBar::new("settings-rewriter-dl-bar")
            .padded(true)
            .primary(btn)
            .render(p.cx);
        p.el(bar);
    }

    pub(super) fn render_tab_status_proofs(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let break_mode = self.break_ui_mode(cx);
        let (st, _) = self.settings_entry(cx);
        let (sections, bundle, show_proofs, technical) = (
            st.sections.clone(),
            st.verified_bundle.clone(),
            st.show_proofs,
            st.show_technical,
        );
        let alert_status = match &st.last_notification_test {
            Some(("security", t)) => t.clone(),
            _ => "Send a sample alert without changing your proofs or expiry dates.".into(),
        };
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let caps = PlatformCapabilities::current();
        let expiry_dis =
            sess.locked || break_mode != BM::Normal || self.service.has_external_readonly_host();
        let release = crate::updater::current_bundle_identity(cx);
        let sample = cloak_desktop_service::sample_process_memory_mib();
        let mem = sample
            .phys_footprint_mib
            .or(sample.rss_mib)
            .map(|v| format!("{:.1} MB", v * 1.048576))
            .unwrap_or_else(|| "Unavailable".into());
        let last_check = match crate::updater::updater_snapshot(cx).state {
            crate::updater::UpdaterState::Idle => "Not yet",
            crate::updater::UpdaterState::Checking => "Checking…",
            crate::updater::UpdaterState::Error(_) => "Check failed",
            crate::updater::UpdaterState::UpToDate { .. } => "Up to date",
            _ => "Update available",
        };
        let mut p = Page::with_act(
            self,
            "settings-pane-status-proofs",
            sections,
            narrow,
            false,
            Self::run_sys_act,
            cx,
        );
        if !door.rewrite.model_installed {
            self.add_status_model_sec(&mut p);
        }
        p.sec("settings-group-status", "", Some(A::StatusAndProofs));
        for (k, v) in [
            ("Release", release.display_version()),
            ("Rewriter", door.rewrite.model_label.clone()),
            ("Memory", mem),
            ("Last check", last_check.into()),
        ] {
            p.kv(k, v);
        }
        for (a, t, id, lbl, dis, act) in [
            (
                Some(A::TrustProofs),
                "Trust & Proofs",
                "settings-open-proofs",
                Format::pick(show_proofs, "Hide", "Open…"),
                false,
                SysAct::ToggleProofs,
            ),
            (
                None,
                "Diagnostics",
                "settings-gen-diagnostics",
                "Create Report…",
                false,
                SysAct::OpenDiag,
            ),
            (
                Some(A::Onboarding),
                "Welcome",
                "settings-replay-onboarding",
                "Open…",
                sess.locked,
                SysAct::ReplayOnb,
            ),
            (
                None,
                "Credits",
                "settings-credits",
                "Open…",
                false,
                SysAct::Credits,
            ),
        ] {
            p.act_row(a, (t, ""), (id, lbl, dis), act);
        }

        if show_proofs {
            let v_btn = p.b(
                "settings-verify-trust-bundle",
                "Build & Verify Bundle",
                BStyle::Pri,
                false,
                SysAct::VerifyBundle,
            );
            let exp_btn = p
                .btn(
                    "settings-expiry-test",
                    "Send Test Alert",
                    expiry_dis,
                    SysAct::TestExpiry,
                )
                .accessibility_label(format!("Send Test Alert. {alert_status}"));
            p.sec("settings-group-trust-bundle", "Trust & Proofs", None);
            p.row(
                "Verify a sample receipt bundle",
                "Uses a local example to check the receipt format and digest. \
                 No chat or provider activity is included.",
                v_btn,
            );
            p.row("Expiry notifications", alert_status, exp_btn);
            if let Some(b) = bundle {
                let sub = format!(
                    "{} · SHA-256 {} · {}",
                    Format::plural(b.entry_count, "entry", "entries"),
                    Format::middle_truncate(&b.bundle_sha256, 32),
                    b.check.honesty_summary()
                );
                p.kv_sub(
                    Format::pick(
                        b.check.is_intact(),
                        "Integrity digest matches (unkeyed SHA-256)",
                        "Verification flagged mismatch",
                    ),
                    sub,
                    format!("v{RECEIPT_SCHEMA_VERSION}"),
                );
                p.el(md_row(
                    "trust-bundle-preview",
                    format!("```json\n{}\n```", b.pretty_preview),
                ));
            }
        }
        let packs_col = self.render_runtime_packs_col(narrow, break_mode, p.cx);
        p.free(packs_col);
        p.sec(
            "settings-group-verification",
            "Verification",
            Some(A::Verification),
        );
        for r in self.verification_rows(narrow, p.cx) {
            p.el(r);
        }
        p.sec("settings-group-encryption", "Encryption", None);
        p.kv("NEAR", "None yet");
        let tech_btn = p.b(
            "settings-technical-details",
            Format::pick(technical, "Hide Technical Details", "Technical Details"),
            BStyle::Ghost,
            false,
            SysAct::ToggleTech,
        );
        p.free(tech_btn);

        if technical {
            let catalog = formal_verification_catalog();
            let (headline, spec_rows) = effective_formal_spec_rows(break_mode);
            let conf = match caps.os {
                "macos" => MacOsConfinementAdapter.probe_status(),
                "windows" => WindowsConfinementAdapter.probe_status(),
                _ => LinuxConfinementAdapter.probe_status(),
            };
            let strip = MetricStrip::tuples(
                [
                    (
                        "CloakDoor Loopback",
                        format!("localhost:{port}"),
                        door_gateway_short_status(&door).to_owned(),
                    ),
                    (
                        "Policy Epoch / Gen",
                        format!("{} / {}", sess.policy_epoch, sess.service_generation),
                        format!("OS: {} ({})", caps.os, caps.arch),
                    ),
                    (
                        "Confinement",
                        Format::pick(conf.available, "Ready", "Degraded").to_owned(),
                        conf.vm_hypervisor_label.to_owned(),
                    ),
                ],
                p.cx,
            );
            let hdr = UiSurface::section_header(
                "Formal Verification Catalog (Dynamic from cloak-core)",
                Some(headline.into()),
                p.cx,
            );
            let disc = PostureBanner::new(
                NoticeTone::Neutral,
                "Scope Boundary (Design-Time Verification)",
            )
            .body(catalog.scope_disclaimer)
            .render(p.cx);
            let specs_el = if spec_rows.is_empty() {
                EmptyState::quiet_group(
                    "settings-group-formal-catalog",
                    "No formal verification entries in this dataset.",
                    p.cx,
                )
            } else {
                let (count, data) = (spec_rows.len(), Rc::new(spec_rows));
                let (tcap, scap) = if narrow { (24, 30) } else { (54, 78) };
                let list =
                    uniform_list("settings-formal-specs-list", count, move |range, _, cx| {
                        range
                            .map(|ix| {
                                let (t, s, tag) = &data[ix];
                                VirtualList::row(
                                    ("formal-spec-row", ix),
                                    58.,
                                    cx.theme().border,
                                    Format::middle_truncate(t, tcap),
                                    Some(Format::middle_truncate(s, scap).into()),
                                    UiSurface::quiet(tag.clone(), cx),
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .size_full();
                VirtualList::fixed("settings-group-formal-catalog", 260., list, p.cx)
            };
            p.free(strip);
            p.free(hdr);
            p.free(disc);
            p.free(specs_el.flex_shrink_0());
        }
        p.finish()
    }

    pub(super) fn render_runtime_packs_col(
        &self,
        narrow: bool,
        break_mode: BM,
        cx: &mut Context<Self>,
    ) -> Div {
        let policy = PackPolicy::from_session(self.session.read(cx));
        let ui = self.settings_entry(cx).0;
        let (expanded, fallback) = (ui.expanded_packs, ui.pack_notice.clone());
        let notice = RuntimePacksGlobal::notice(&self.window_id, cx).or(fallback);
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let mut rows = Vec::new();
        if break_mode == BM::Empty {
            rows.push(
                muted(12., "No Optional Runtime Packs", cx)
                    .id("settings-packs-empty")
                    .w_full()
                    .px_3()
                    .py_2()
                    .into_any_element(),
            );
        } else {
            let intro = "Cloak works in any combination of Local AI, Cloud, Work, and Private Money — \
                         install or update only the optional packs you use.";
            rows.push(
                muted(10., intro, cx)
                    .px(px(10.))
                    .py(px(10.))
                    .line_height(px(13.))
                    .into_any_element(),
            );
            for group in PACK_GROUPS {
                let (title, sub) = pack_group_meta(group);
                let bit = 1u8 << (group as u8);
                let open = (expanded & bit) != 0;
                let (mut detail, mut status) = (Vec::new(), None);
                let lim = if break_mode == BM::One { 1 } else { usize::MAX };
                for &pack in crate::runtime_packs::catalog()
                    .iter()
                    .filter(|p| p.group == group)
                    .take(lim)
                {
                    let st = snap
                        .statuses
                        .get(pack.id)
                        .unwrap_or(&RuntimePackStatus::NotInstalled);
                    let view = pack_action_view(pack, st, policy);
                    if view.is_busy || matches!(st, RuntimePackStatus::Error(_)) {
                        status = Some(view.status_label.clone());
                    }
                    if open {
                        let act = Self::render_runtime_pack_action_btn(
                            pack,
                            &view,
                            "pack-btn",
                            Btn::Ghost,
                            cx,
                        );
                        detail.push(
                            Row::new(pack.title)
                                .subtitle(view.detail)
                                .stacked(narrow)
                                .trailing(act)
                                .render(cx)
                                .into_any_element(),
                        );
                    }
                }
                let chev = if open {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                };
                let meta = v_flex()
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
                    .child(muted(10., sub, cx).line_height(px(13.)));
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
                            hrow(10.)
                                .child(BrandMark::icon(chev, 12.))
                                .child(meta)
                                .child(muted(10., status.unwrap_or_else(|| "Optional".into()), cx)),
                        )
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.update_settings_ui(cx, |u| u.expanded_packs ^= bit)
                        }))
                        .into_any_element(),
                );
                rows.extend(detail);
                if break_mode == BM::One {
                    break;
                }
            }
        }
        let help = "Cloak checks the files against the release manifest before installation. \
                    Expand a pack to see what it includes and how to install it.";
        let rescan = self
            .s_btn(
                "pack-rescan-disk",
                "Rescan Disk",
                false,
                |t, _, cx| t.rescan_runtime_packs_on_disk(cx),
                cx,
            )
            .ghost();
        let footer = ActionBar::new("settings-packs-footer")
            .leading(muted(
                10.,
                "All runtime packs are optional and verified against the release manifest.",
                cx,
            ))
            .secondary(info_btn(
                "settings-packs",
                "Optional Runtime Packs",
                help,
                cx,
            ))
            .secondary(rescan)
            .render(cx)
            .px(px(10.));
        let card = FormPageBuilder::new("settings-optional-packs-wrap")
            .section("settings-optional-packs", "Optional Runtime Packs", cx)
            .rows(rows)
            .finish(cx);
        col(6.)
            .flex_shrink_0()
            .when(
                matches!(self.settings_presentation, super::Presentation::Inline),
                |el| el.child(self.mount_runtime_packs_lifecycle_hook(cx)),
            )
            .when_some(notice, |el, m| {
                el.child(self.render_runtime_pack_notice_banner(
                    "settings-pack-notice-dismiss",
                    m,
                    cx,
                ))
            })
            .child(card)
            .child(footer)
    }

    fn save_model_preferences(&self, next: ModelPreferences, cx: &mut Context<Self>) {
        if self.update_settings_prefs(cx, |p| p.model_preferences = Some(next)) {
            self.service.apply_model_preferences(next);
        }
    }

    fn cover_log(&self, p: &mut Page<SysAct>, dis: bool) -> AnyElement {
        let entries = self.service.cover_entries();
        let cutoff = chrono::Utc::now() - chrono::Duration::hours(1);
        let recent = entries.iter().any(|e| {
            chrono::DateTime::parse_from_rfc3339(&e.timestamp).is_ok_and(|dt| dt >= cutoff)
        });
        let mut body = col(4.)
            .id("settings-cover-log")
            .h(px(123.))
            .overflow_y_scroll()
            .text_size(px(11.))
            .font_features(ThemeTokens::tabular_nums())
            .text_color(p.cx.theme().muted_foreground);
        body = if entries.is_empty() {
            body.justify_end()
                .child("Nothing yet. Turn on Cover traffic while Cloak runs to see each request.")
        } else {
            body.children(entries.iter().rev().map(|e| {
                let st = e
                    .status
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "Failed".into());
                div().w_full().flex_shrink_0().child(format!(
                    "{}   {st}   {}   {}",
                    e.timestamp,
                    e.url,
                    Format::bytes(e.bytes)
                ))
            }))
        };
        let b_hr = p.btn(
            "cover-clear-hour",
            "Clear Last Hour",
            dis || !recent,
            SysAct::ClearCover(CoverLogClear::LastHour),
        );
        let b_all = p.btn(
            "cover-clear-all",
            "Clear All",
            dis || entries.is_empty(),
            SysAct::ClearCover(CoverLogClear::All),
        );
        let bar = ActionBar::new("settings-cover-log-bar")
            .leading(muted(
                11.,
                Format::plural(entries.len(), "entry", "entries"),
                p.cx,
            ))
            .secondary(b_hr)
            .secondary(b_all)
            .render(p.cx);
        col(8.)
            .px(px(10.))
            .py(px(8.))
            .child(body)
            .child(bar)
            .into_any_element()
    }

    fn confirm_restore_defaults(&mut self, cx: &mut Context<Self>) {
        if !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(
                "BreakUI preview active — defaults reset skipped.".into(),
                cx,
            );
            return;
        }
        let defaults = super::schema::PersistedSettings::default();
        if !self
            .update_settings_both_checked(cx, |ui, p| ((), ui.restore_defaults(p)))
            .1
        {
            return;
        }
        self.service.apply_model_preferences(Default::default());
        if self.service.kv_cache_snapshot().requested_sealed_persist
            || SettingsGlobal::is_slot_pending(&self.window_id, AsyncSlot::KvToggle, cx)
        {
            self.set_kv_cache_persist_from_settings(false, cx);
        }
        self.service.door_gateway_apply_config(DoorGatewayConfig {
            spend_guard_enabled: Some(defaults.spend_guard_enabled),
            daily_cap_micro_usd: Some(defaults.daily_cap_micro_usd),
            ..Default::default()
        });
        let (svc, win_gen) = (self.service.clone(), self.bump_all_door_field_gens());
        self.spawn_settings_bg_guarded(
            AsyncSlot::RestoreDoor,
            false,
            async move {
                if svc.door_gateway_snapshot().paranoid.enabled {
                    let _ = svc.door_gateway_set_paranoid_mode(false);
                    let _ = svc.workspace_set_default_save_history(defaults.save_chat_history);
                }
                svc.door_gateway_apply_config(DoorGatewayConfig {
                    port: Some(cloak_core::DEFAULT_DOOR_PORT),
                    cover_traffic: Some(true),
                    rewrite_mode: Some(RM::Review),
                    ..Default::default()
                })
            },
            move |t, snap, cx| t.finish_door_action_from_ui(win_gen, snap, None, cx),
            cx,
        );
    }

    pub(super) fn render_tab_advanced(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = self.settings_entry(cx);
        let (sections, prefs, inputs, spend_err, restore_open) = (
            st.sections.clone(),
            prefs.clone(),
            st.inputs.clone(),
            st.spend_error.clone(),
            st.restore_confirm_open,
        );
        let in_break = break_mode != BM::Normal;
        let door = self.service.door_gateway_snapshot();
        let active_port = door.bound_port.unwrap_or(door.configured_port);
        let policy = PackPolicy::from_session(&sess);
        let readonly = in_break || sess.locked || self.service.has_external_readonly_host();
        let mut p = Page::with_act(
            self,
            "settings-pane-advanced",
            sections,
            narrow,
            prefs.show_agent_tooltips,
            Self::run_sys_act,
            cx,
        );

        let cover = &door.cover_traffic;
        let cover_locked = readonly
            || door.paranoid.enabled
            || policy.offline
            || sess.security_profile != SP::PrivateCloud;
        let cover_note = if !cover_locked {
            cover.detail.clone()
        } else if door.paranoid.enabled {
            "Locked on while Paranoid Mode is on.".into()
        } else if policy.offline {
            "Paused while Offline Session is active.".into()
        } else {
            match sess.security_profile {
                SP::LocalOnly => "Off while Local only is active.",
                SP::AnonCloud => "Required with Anon only (Tor).",
                SP::PrivateCloud => {
                    "Periodically fetches allow-listed public web pages over isolated Tor circuits."
                }
            }
            .into()
        };
        let cover_on = !policy.offline
            && (door.paranoid.enabled
                || sess.security_profile == SP::AnonCloud
                || (cover.configured_enabled && sess.security_profile == SP::PrivateCloud));
        let cover_sw = p
            .sw_act(
                "settings-cover-traffic",
                cover_on,
                cover_locked,
                "Tor cover traffic",
                SysAct::SetCover,
            )
            .small();
        let cover_log = self.cover_log(&mut p, readonly);
        p.sec(
            "settings-group-cover-traffic",
            "Cover Traffic",
            Some(A::CoverTraffic),
        );
        p.spec(
            &cloak_core::ui_settings_spec::SETTING_COVER_TRAFFIC,
            cover_on,
            cover_locked,
            cover_sw,
        );
        p.note("settings-cover-traffic-honesty", cover_note, true);
        p.el(cover_log);

        let models = self.service.model_preferences();
        let mem_menu = p.drop_act(
            "settings-free-memory",
            "Free memory",
            &[
                ("After 2 minutes", FreeMemory::TwoMinutes),
                ("After 5 minutes", FreeMemory::FiveMinutes),
                ("After 15 minutes", FreeMemory::FifteenMinutes),
                ("After 1 hour", FreeMemory::OneHour),
                ("Never", FreeMemory::Never),
            ],
            (models.free_memory, readonly, false),
            SysAct::SetFreeMem,
        );
        let proof_menu = p.drop_act(
            "settings-near-proof",
            "NEAR hardware check",
            &[
                ("Every message", ProofFreshness::EveryMessage),
                ("10 minutes", ProofFreshness::TenMinutes),
                ("1 hour", ProofFreshness::OneHour),
            ],
            (
                models.proof_freshness,
                readonly || policy.offline || !sess.security_profile.allows_near(),
                false,
            ),
            SysAct::SetProofFresh,
        );
        let kv = self.service.kv_cache_snapshot();
        let kv_busy = readonly
            || kv.shred_in_flight
            || SettingsGlobal::is_slot_pending(&self.window_id, AsyncSlot::KvToggle, p.cx);
        let venice_dis = readonly || policy.offline || !sess.security_profile.allows_any_cloud();
        let venice_sw = p
            .sw_act(
                "settings-venice-anonymous",
                models.venice_all_tiers,
                venice_dis,
                "Venice Anonymous",
                SysAct::SetVenice,
            )
            .small();
        let shred = p.btn("settings-shred-kv", "Shred Now", kv_busy, SysAct::ShredKv);
        let kv_sw = p
            .sw_act(
                "settings-persist-kv",
                kv.requested_sealed_persist,
                kv_busy,
                "Persist encrypted KV cache",
                SysAct::SetKvPersist,
            )
            .small();
        let kv_ctrl = h_flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(shred)
            .child(kv_sw);
        p.sec("settings-group-models", "Models", Some(A::Models));
        p.info(
            "settings-idle",
            "Free memory",
            "Unload the local model after this much idle time. Applies the next time a model starts.",
            mem_menu,
        );
        p.info(
            "settings-proof-age",
            "NEAR hardware check",
            "How long NEAR’s hardware check stays valid before Cloak checks again.",
            proof_menu,
        );
        p.spec(
            &cloak_core::ui_settings_spec::SETTING_VENICE_ANONYMOUS,
            models.venice_all_tiers,
            venice_dis,
            venice_sw,
        );
        p.spec(
            &cloak_core::ui_settings_spec::SETTING_PERSIST_KV_CACHE,
            kv.requested_sealed_persist,
            kv_busy,
            kv_ctrl,
        );
        if let Some(err) = kv.last_error {
            p.note("settings-cache-error", err, false);
        } else if kv.shred_in_flight || kv.requested_sealed_persist {
            let txt = if kv.shred_in_flight {
                "Shredding encrypted cache…".into()
            } else {
                format!(
                    "{} · {} cached ({})",
                    kv.active_mode.label(),
                    Format::plural(kv.entry_count, "prefix", "prefixes"),
                    Format::bytes(kv.used_bytes)
                )
            };
            p.note("settings-cache-state", txt, true);
        }

        let tip_sw = p
            .sw_act(
                "settings-show-agent-tooltips",
                prefs.show_agent_tooltips,
                readonly,
                "Show Agent Tooltips",
                SysAct::SetAgentTooltips,
            )
            .small();
        p.sec(
            "settings-group-agent-tooltips",
            "Agent Inspection",
            Some(A::AgentTooltips),
        );
        p.spec(
            &cloak_core::ui_settings_spec::SETTING_SHOW_AGENT_TOOLTIPS,
            prefs.show_agent_tooltips,
            readonly,
            tip_sw,
        );

        if restore_open {
            let sheet = ConfirmSheet::inline(
                "settings-restore",
                NoticeTone::SecurityOrange,
                "Restore Settings?",
                Some("Wallets, keys, chats and local models stay on this device.".into()),
                (
                    "settings-restore-cancel",
                    "Cancel",
                    p.cx.listener(|t, _, _, cx| {
                        t.update_settings_ui(cx, |u| u.restore_confirm_open = false)
                    }),
                ),
                (
                    "settings-restore-confirm",
                    "Confirm Reset",
                    Btn::Danger,
                    false,
                    p.cx.listener(|t, _, _, cx| t.confirm_restore_defaults(cx)),
                ),
                p.cx,
            );
            p.free(sheet);
        } else {
            let trigger = p.btn(
                "settings-restore-trigger",
                "Restore Defaults…",
                in_break || self.service.has_external_readonly_host(),
                SysAct::OpenRestore,
            );
            let bar = ActionBar::new("settings-restore-bar")
                .padded(true)
                .secondary(trigger)
                .render(p.cx);
            p.sec("settings-restore", "", None);
            p.el(bar);
        }

        let spend = self.service.door_gateway_spend_policy();
        let eff_daily = match break_mode {
            BM::WorstCase => 999_999_990_000u64,
            BM::Empty => 0,
            BM::One => 1_000_000,
            _ => spend.daily_limit_micro_usd,
        };
        let door_lbl = if door.running {
            "Pause"
        } else if door.paused {
            "Resume"
        } else {
            "Start"
        };
        let door_sub = format!(
            "localhost:{active_port} · {} · {} handled (loopback 127.0.0.1 only).",
            door_gateway_short_status(&door),
            Format::plural(door.requests_handled as usize, "request", "requests")
        );
        let door_bar = UiSurface::row_wrap().gap_1().children(self.door_btns(
            ("settings-adv-door-toggle", door_lbl, !door.running),
            "settings-adv-door-restart",
            in_break || policy.offline || door.suspended,
            p.cx,
        ));
        p.sec(
            "settings-group-door-spend",
            "Connected Apps & Spend Guard",
            Some(A::SpendGuard),
        );
        p.srow("CloakDoor Gateway", door_sub, door_bar);
        p.door_extras(&door, readonly, true);
        let spend_sub = format!(
            "Daily cap: {} · Monthly: {} · Per-call: {}",
            Format::usd_micros(eff_daily),
            spend
                .monthly_limit_micro_usd
                .map(Format::usd_micros)
                .unwrap_or_else(|| "No cap".into()),
            Format::usd_micros(spend.per_call_limit_micro_usd)
        );
        let sp_sw = p.sw_act(
            "settings-spend-guard-toggle",
            spend.enabled,
            readonly,
            "Enable Spend Guard",
            SysAct::SetSpendGuard,
        );
        p.row("Enable Spend Guard", spend_sub, sp_sw);
        p.input_save(
            "Daily Spend Cap (USD)",
            spend_err.map(Into::into),
            F::DailySpendUsd,
            inputs.as_ref(),
            ("settings-daily-spend-save", "Apply Cap", readonly),
        );
        if !in_break
            && (spend.enabled != prefs.spend_guard_enabled
                || spend.daily_limit_micro_usd != prefs.daily_cap_micro_usd)
        {
            let saved = format!(
                "Saved for restart · {} · Daily cap {}. Retry to save the active limits.",
                Format::pick(prefs.spend_guard_enabled, "On", "Off"),
                Format::usd_micros(prefs.daily_cap_micro_usd)
            );
            p.act_row(
                None,
                ("Active limits differ from saved settings", saved),
                ("settings-save-live-limits", "Retry Save", readonly),
                SysAct::RetrySpendSave,
            );
        }

        let eff = if policy.offline {
            SP::LocalOnly
        } else {
            sess.security_profile
        };
        let rw = &door.rewrite;
        let rw_btns = UiSurface::row_wrap().gap_1().children(
            [
                (RM::Review, "settings-rewrite-review", "Review"),
                (RM::Automatic, "settings-rewrite-auto", "Automatic"),
                (RM::Off, "settings-rewrite-off", "Off"),
            ]
            .map(|(m, id, lbl)| {
                let dis = in_break
                    || (rw.locked_by_paranoid && m != RM::Review)
                    || (eff.enforces_prompt_rewriting() && m == RM::Off);
                p.b(
                    id,
                    lbl,
                    if rw.mode == m {
                        BStyle::Pri
                    } else {
                        BStyle::Ghost
                    },
                    dis,
                    SysAct::SetRewrite(m),
                )
            }),
        );
        let rw_sub = if rw.locked_by_paranoid {
            "Locked to Review before sending while Paranoid Mode is on (runs alongside Tor)."
        } else if eff.enforces_prompt_rewriting() {
            "Anon only requires Review or Automatic (runs alongside Tor)."
        } else {
            "Runs alongside Tor to reword outbound cloud prompts locally with a grammar-constrained model."
        };
        let rw_sw = p.sw_act(
            "settings-rewrite-toggle",
            rw.enabled,
            in_break || rw.locked_by_paranoid || eff.enforces_prompt_rewriting(),
            "Enable prompt rewriter",
            SysAct::SetRewriteOn,
        );
        let rw_status = format!(
            "Status: {} · Model: {} ({}) · llama-server: {} — {}",
            rw.status_label,
            rw.model_label,
            Format::pick(rw.model_installed, "installed", "not installed"),
            Format::pick(rw.binary_available, "available", "missing"),
            rw.detail
        );
        p.sec(
            "settings-group-prompt-rewriter",
            "Prompt Rewriter",
            Some(A::PromptRewriter),
        );
        p.row("Enable Prompt Rewriter", rw_sub, rw_sw);
        p.srow(
            "Rewriting Mode",
            "Review lets you inspect the reworded prompt before sending; Automatic rewords inline.",
            rw_btns,
        );
        p.note("settings-rewrite-status", rw_status, false);
        p.finish()
    }

    fn add_dev_migration_sec(
        &self,
        p: &mut Page<SysAct>,
        mig_platform: LegacySourcePlatform,
        (dev_ns, locked, sim): (bool, bool, bool),
        rep: Option<cloak_platform::migration::MigrationRunReport>,
    ) {
        let plats = p.choices_act(
            [
                LegacySourcePlatform::MacOs,
                LegacySourcePlatform::Windows,
                LegacySourcePlatform::Linux,
            ]
            .map(|pl| (pl, format!("mig-plat-{}", pl.label()), pl.label())),
            mig_platform,
            false,
            SysAct::SetMigPlatform,
        );
        let sim_sw = p.sw_act(
            "mig-sim-locked",
            locked,
            false,
            "Simulate locked keychain",
            SysAct::SetMigLocked,
        );
        let ns_sub = format!(
            "Namespace: {} · Simulated preview uses a synthetic vault; Live OS check probes real OS secrets read-only.",
            Format::pick(dev_ns, "dev-isolated", "standard")
        );
        let b1 = p.b(
            "mig-run-dry-run",
            "Simulated Preview (Synthetic Vault)",
            BStyle::Pri,
            false,
            SysAct::RunMigration(true),
        );
        let b2 = p.b(
            "mig-run-host-dry-run",
            "Read-Only Host Vault Check",
            BStyle::Ghost,
            false,
            SysAct::RunMigration(false),
        );
        let mig_sub = "Read-only scan across macOS (.conversation + 14 Keychain services + vaults) \
                       and Windows/Linux (chat-history.sqlite3).";
        p.sec_sub(
            "settings-group-migration",
            "Lossless Legacy Migration Dry-Run Inspector",
            mig_sub,
            Some(A::Migration),
        );
        p.row("Legacy Source Platform", "", plats);
        p.row(
            "Simulate Locked Keychain / Secret Service",
            "Verifies the migrator halts safely without ever generating a replacement key.",
            sim_sw,
        );
        p.srow("Migration Dry-Run & Preview", ns_sub, Btn::pair(b1, b2));
        if let Some(r) = rep {
            let badge = Format::pick(
                sim,
                "Simulated migration preview (synthetic vault — no host files touched)",
                "Read-only host vault dry-run (live OS store — zero bytes written)",
            );
            let sub = format!(
                "{} · {} provider keys · {} vault refs · {} unreadable · source untouched={}",
                r.summary,
                r.inventory.provider_key_count,
                r.inventory.vault_reference_count,
                r.preserved_unreadable_count,
                r.source_preserved_untouched
            );
            p.kv_sub(
                format!(
                    "{badge} · {} ({})",
                    r.phase.label(),
                    r.inventory.platform.label()
                ),
                sub,
                Format::pick(r.inventory.safe_to_proceed, "Safe", "Halted safely"),
            );
        }
    }

    fn add_dev_chrome_sec(
        &self,
        p: &mut Page<SysAct>,
        locked: bool,
        tray: &TrayPanelModel,
        wheel: &RadialCommandWheelSnapshot,
        (tripwire, tw_gen): (Option<TripwirePrompt>, u64),
        slots: &[cloak_platform::chrome::CachedWindowSlot],
    ) {
        let cycle = p.btn(
            "chrome-cycle-10x",
            "Run 10× Handle Reuse Cycle",
            false,
            SysAct::CycleChrome,
        );
        let tw_btn = p.b(
            "chrome-preview-tripwire",
            Format::pick(locked, "Tripwire HUD (Locked)", "Preview Tripwire HUD"),
            BStyle::Ghost,
            locked,
            SysAct::PreviewTripwire,
        );
        let hero_title = format!(
            "Tray Hero: Cloak Incognito {} ({})",
            Format::pick(tray.hero.is_on, "On", "Off"),
            tray.hero.status_label
        );
        let hero_sub = format!(
            "Host: {} (never truncated) · External Apps pill: {}",
            tray.hero.host_display,
            tray.external_apps_pill
                .as_ref()
                .map_or("none (zero duplicate Paused pill)", |(l, _)| l.as_str())
        );
        p.sec("settings-group-chrome-preview", "", Some(A::Chrome));
        p.srow(hero_title, hero_sub, Btn::pair(cycle, tw_btn));
        if let Some(tp) = tripwire {
            let b_blk = p.b(
                "tripwire-block",
                "Block",
                BStyle::Danger,
                false,
                SysAct::ResolveTripwire(
                    tw_gen,
                    TripwireDecision::Block,
                    "Tripwire resolved: Blocked safely.",
                ),
            );
            let b_scr = p.btn(
                "tripwire-scrub",
                "Scrub & Send",
                false,
                SysAct::ResolveTripwire(
                    tw_gen,
                    TripwireDecision::ScrubAndSend,
                    "Tripwire resolved: Scrub & Send.",
                ),
            );
            p.row(
                format!("Tripwire HUD — {} -> {}", tp.app_name, tp.destination),
                format!("Detected: {}", tp.secret_kinds.join(", ")),
                h_flex().gap_1().child(b_blk).child(b_scr),
            );
        }
        let b_cw = p.btn(
            "dev-toggle-command-wheel",
            "Command Wheel",
            false,
            SysAct::ToggleWheel,
        );
        let b_qb = p.b(
            "dev-toggle-quick-bar",
            "Quick Bar",
            BStyle::Ghost,
            false,
            SysAct::ToggleQuickBar,
        );
        let heading = format!(
            "6-Sector Apps Radial Command Wheel · Hub: {} ({})",
            wheel.hub_title, wheel.hub_subtitle
        );
        let wheel_grid =
            h_flex()
                .w_full()
                .gap_2()
                .flex_wrap()
                .children(WheelSector::ALL.into_iter().map(|sec| {
                    let items = wheel.sectors.get(&sec).cloned().unwrap_or_default();
                    let ok = items.iter().filter(|i| i.enabled).count();
                    v_flex()
                        .min_w(px(124.))
                        .flex_1()
                        .p_2()
                        .gap_0p5()
                        .rounded(px(ThemeTokens::RADIUS_ROW))
                        .bg(p.cx.theme().background)
                        .border_1()
                        .border_color(p.cx.theme().border)
                        .child(UiSurface::heading_xs(format!(
                            "{} ({ok}/{})",
                            sec.title(),
                            items.len()
                        )))
                        .children(items.into_iter().map(|it| {
                            let cmd = it.command.clone();
                            let lbl = if it.enabled {
                                it.title
                            } else {
                                format!("{} (gated)", it.title)
                            };
                            self.s_btn(
                                format!("wheel-preview-{}", it.id),
                                lbl,
                                !it.enabled,
                                move |t, w, cx| {
                                    let _ = t.dispatch_shell_command(cmd.clone(), w, cx);
                                },
                                p.cx,
                            )
                            .ghost()
                        }))
                }));
        let wheel_el = v_flex()
            .p_3()
            .gap_2()
            .child(
                ActionBar::new("dev-wheel-bar")
                    .leading(UiSurface::heading_xs(heading))
                    .secondary(b_cw)
                    .secondary(b_qb)
                    .render(p.cx),
            )
            .child(wheel_grid);
        p.el(wheel_el);
        if !slots.is_empty() {
            let sum: Vec<_> = slots
                .iter()
                .map(|sl| {
                    format!(
                        "{} (alloc={}, reuse={}, purge={})",
                        sl.kind.label(),
                        sl.alloc_count,
                        sl.reuse_count,
                        sl.hide_purge_count
                    )
                })
                .collect();
            p.note(
                "settings-chrome-handles",
                format!("Cached Handles: {}", sum.join(" · ")),
                true,
            );
        }
    }

    pub(super) fn render_tab_developer(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = self.settings_entry(cx);
        let (sections, inputs, port_err) = (
            st.sections.clone(),
            st.inputs.clone(),
            st.door_port_error.clone(),
        );
        let port_changed = st.draft(F::DoorPort).trim() != prefs.door_port.to_string();
        let (narrow_preview, mig_plat, mig_dev) = (
            st.narrow_preview_320,
            st.migration_platform,
            st.migration_dev_namespace,
        );
        let (mig_locked, mig_sim, mig_rep, slots, chrome_notice) = (
            st.migration_sim_locked,
            st.migration_report_is_simulated,
            st.migration_report.clone(),
            st.chrome_manager.all_slots(),
            st.chrome_preview_notice.clone(),
        );
        let tripwire = (
            (!sess.locked)
                .then(|| st.tripwire_hud.active().cloned())
                .flatten(),
            st.tripwire_hud.generation(),
        );
        let hidden = prefs.hidden_spheres.clone();
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let door_status = if door.running {
            DoorStatusKind::Open
        } else if let Some(e) = door.last_error {
            DoorStatusKind::Refused(e)
        } else {
            DoorStatusKind::Closed
        };
        let pending = self.inbox.read(cx).pending_count();
        let tray = TrayPanelModel::build(TrayPanelInput {
            door_paused: door.paused,
            door_status,
            port,
            tor_running: door.cover_traffic.tor_available,
            tor_starting: false,
            needs_attention: sess.locked,
            live_grant_count: usize::from(break_mode == BM::One),
            offline_session_enforced: sess.offline_session_enforced,
            pending_proposals: pending,
            local_model: LocalModelTraySlot::Loaded {
                name: Format::pick(
                    break_mode == BM::WorstCase,
                    "DeepSeek-V4.1-Flash-1214-UD-IQ1_M (64GB+ Workstation Quant)",
                    "Qwen3-8B-Q4",
                )
                .into(),
                detail: "~5.4 GB in memory".into(),
            },
        });
        let wheel = RadialCommandWheelSnapshot::build(
            &CommandWheelContext {
                profile: from_core_profile(sess.security_profile),
                offline_session_enforced: sess.offline_session_enforced,
                local_ready: !self.service.workspace_agent_snapshot().missing_local_model,
                connected_apps_count: if break_mode == BM::One { 1 } else { 3 },
                apps_paused: sess.apps_paused,
                pending_proposals_count: pending,
                platform: WheelPlatform::current(),
                pinned_sphere_apps: self.command_wheel_state(cx).pinned_sphere_apps,
                darkbloom_available: self.service.platform_capabilities().local_darkbloom_hosting,
                ..Default::default()
            }
            .with_hidden_spheres(&hidden),
        );
        let ksni = LinuxKsniTrayModel::build(
            &wheel.hub_title,
            sess.apps_paused,
            port,
            sess.locked,
            !sess.offline_session_enforced && sess.security_profile == SP::PrivateCloud,
        );
        let readonly =
            sess.locked || break_mode != BM::Normal || self.service.has_external_readonly_host();

        let local = self.service.running_model_worker();
        let commands: AnyElement =
            if door.rewrite.worker_running || door.cover_traffic.tor_available || local.is_some() {
                col(8.)
                    .min_h(px(167.))
                    .p_3()
                    .text_size(px(13.))
                    .items_center()
                    .justify_center()
                    .when_some(local, |d, t| d.child(format!("llama-server · {t}")))
                    .when(door.rewrite.worker_running, |d| {
                        d.child(format!("Local rewriter · {}", door.rewrite.model_label))
                    })
                    .when(door.cover_traffic.tor_available, |d| {
                        d.child("Tor connection available")
                    })
                    .into_any_element()
            } else {
                EmptyState::new(
                    "settings-dev-no-subprocesses",
                    "No Active Subprocesses",
                    "Tor and local inference worker status appear here while they run.",
                )
                .icon(LucideIcon::Command)
                .centered()
                .render(cx)
                .bg(ThemeTokens::of(cx).card_surface)
                .border_0()
                .min_h(px(167.))
                .into_any_element()
            };

        let host_store = self.host_readonly.read(cx).clone();
        let mut lines = vec![format!(
            "posture={} offline={} locked={} tor={} door=127.0.0.1:{port} epoch={} gen={} rev={}",
            profile_wire_str(sess.security_profile),
            sess.offline_session_enforced,
            sess.locked,
            sess.tor_available,
            sess.policy_epoch,
            sess.service_generation,
            sess.accounting_revision
        )];
        if let Some(ref n) = sess.last_notice {
            lines.push(format!("notice: {n}"));
        }
        if !sess.last_announcement.trim().is_empty() {
            lines.push(format!("announcement: {}", sess.last_announcement));
        }
        if let Some(ref dl) = host_store.last_deep_link {
            lines.push(format!("deep_link: {dl}"));
        }
        if let Some(ref n) = host_store.last_notification {
            lines.push(format!("notification [{}]: {}", n.category, n.title));
        }
        let redacted = redact_diagnostic_text(&lines.join("\n"));

        let helpers = {
            let g = cx.default_global::<DevHelperProbeGlobal>();
            if !g.probed {
                g.entries = run_dev_helper_probe();
                g.probed = true;
            }
            g.entries.clone()
        };
        let staged = helpers.iter().filter(|(_, _, p)| p.is_some()).count();
        let chunks = self.chat.read(cx).replay.total_chunks_emitted;
        let threads = self
            .service
            .workspace_agent_snapshot()
            .thread_summaries
            .len();
        let mut p = Page::with_act(
            self,
            "settings-pane-developer",
            sections,
            narrow,
            false,
            Self::run_sys_act,
            cx,
        );

        let port_save = p.btn(
            "settings-door-port-save",
            "Save",
            readonly || !port_changed,
            SysAct::CommitPort,
        );
        let port_ctrl = h_flex()
            .gap(px(6.))
            .items_center()
            .child(self.native_input(F::DoorPort, inputs.as_ref(), false, p.cx))
            .child(port_save);
        p.sec(
            "settings-group-connected-server",
            "Connected Apps Server",
            Some(A::Server),
        );
        p.info(
            "settings-connected-port",
            "Port",
            "The port Connected Apps use. Only apps on this device can connect.",
            port_ctrl,
        );
        if let Some(e) = port_err {
            p.note("settings-port-error", e, false);
        }

        p.sec("settings-group-spawned-commands", "Spawned Commands", None);
        p.el(commands);

        let copy_log = CopySecretButton::view_plain(
            "dev-copy-session-log",
            "Copy Redacted Log",
            redacted.clone(),
            false,
            |t, cx| {
                t.update_settings_ui(cx, |u| {
                    u.status_banner = Some("Copied redacted session log.".into())
                })
            },
            p.cx,
        );
        p.sec("settings-group-session-log", "Session Log", None);
        p.row(
            "Redacted Live Session Log",
            "Strips secrets, bearer tokens, and keys locally before display or copy.",
            copy_log,
        );
        p.el(md_row(
            "dev-session-log-preview",
            format!("```\n{redacted}\n```"),
        ));

        let fb_btn = p.btn(
            "dev-open-feedback",
            "Open Feedback…",
            false,
            SysAct::OpenFeedback,
        );
        p.sec("settings-group-diagnostics", "Diagnostics", None);
        p.info(
            "settings-developer-feedback",
            "Feedback & Diagnostic Report",
            "Review your report before sharing it.",
            fb_btn,
        );

        p.sec("settings-group-live-diagnostics", "Live Diagnostics", None);
        p.kv_sub(
            "Policy Epoch · Service Gen · Accounting Rev",
            "Live service counters moved out of permanent sidebar chrome.",
            format!(
                "Epoch {} · Gen {} · Rev {}",
                sess.policy_epoch, sess.service_generation, sess.accounting_revision
            ),
        );
        p.kv_sub(
            "Chat Stream Chunks & Thread State",
            format!(
                "Window {} · {threads} saved threads · active sphere {}",
                self.window_id,
                self.active_sphere.full_title()
            ),
            Format::plural(chunks as usize, "chunk", "chunks"),
        );

        let reprobe = p.b(
            "dev-reprobe-helpers",
            "Re-probe Helpers",
            BStyle::Ghost,
            false,
            SysAct::ReprobeHelpers,
        );
        p.sec("settings-group-helpers", "Bundled Helpers", None);
        p.row(
            "Bundled Helper Probe",
            format!("{staged}/{} local helper binaries staged", helpers.len()),
            reprobe,
        );
        for (bin, desc, found) in helpers {
            p.kv_sub(
                bin,
                desc,
                found.map_or_else(
                    || "Not staged in this build".into(),
                    |path| format!("Staged ({})", Format::middle_truncate(&path, 34)),
                ),
            );
        }

        if cloak_ui_kit::SHOW_BREAK_UI {
            let btns = p.choices_act(
                BM::ALL
                    .iter()
                    .copied()
                    .map(|m| (m, m.id().to_owned(), m.label())),
                break_mode,
                false,
                SysAct::SetBreakUi,
            );
            let sw = p.sw_act(
                "dev-narrow-320",
                narrow_preview,
                false,
                "320px narrow pane stress preview",
                SysAct::SetNarrow320,
            );
            let bsub = "Swaps realistic worst-case, empty, singular, and 1,050-row virtualized datasets at the data boundary.";
            p.sec_sub(
                "settings-group-break-ui",
                "BreakUI Worst-Case Stress Mode (Dev-Only)",
                bsub,
                Some(A::BreakUi),
            );
            p.srow(
                "Active Dataset Fixture",
                format!("Current mode: {}", break_mode.label()),
                btns,
            );
            p.row(
                "320px Narrow Pane Stress Preview",
                "Tests worst-case stacked layout without clipping or horizontal scroll.",
                sw,
            );
        }

        self.add_dev_migration_sec(&mut p, mig_plat, (mig_dev, mig_locked, mig_sim), mig_rep);
        let chrome_sub = format!(
            "macOS bridges: {} App Intents + {} AppleScript verbs · Linux ksni zero-GTK3={}",
            MACOS_APP_INTENTS.len(),
            MACOS_APPLESCRIPT_COMMANDS.len(),
            ksni.requires_zero_gtk3
        );
        let hdr = UiSurface::section_header(
            "Shell Chrome, 6-Sector Command Wheel & Cached Transient Handles",
            Some(chrome_sub.into()),
            p.cx,
        );
        p.free(hdr);
        if let Some(m) = chrome_notice {
            let b = PostureBanner::new(NoticeTone::InfoBlue, "Chrome Lifecycle")
                .body(m)
                .render(p.cx);
            p.free(b);
        }
        self.add_dev_chrome_sec(&mut p, sess.locked, &tray, &wheel, tripwire, &slots);
        p.finish()
    }
}
