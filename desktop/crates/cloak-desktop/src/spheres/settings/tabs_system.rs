//! System Settings tabs (7–9): Status & Proofs, Advanced, Developer
//! (Feedback lives in `feedback.rs`).

use super::SettingsAnchor;
use super::engine::{
    PageBuilder, bar0, col_shrink, col0, info_btn, md_row, muted, resp_row, seg_btns,
};
use super::schema::{
    AsyncSlot, RuntimePackGroup, SettingsGlobal, SettingsInputField, effective_formal_spec_rows,
    profile_wire_str, receipt_schema_version_label,
};
use super::tabs_primary::door_gateway_short_status;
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
    BrandMark, BreakUiMode, Btn, ConfirmSheet, CopySecretButton, EmptyState, Format, LucideIcon,
    MetricStrip, NoticeTone, PostureBanner, ThemeTokens, UiSurface, VirtualList, format_usd_micros,
    pick,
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

const fn map_pack_group(g: RuntimePackGroup) -> SharedPackGroup {
    match g {
        RuntimePackGroup::LocalAi => SharedPackGroup::LocalAi,
        RuntimePackGroup::PrivateCloudSandbox => SharedPackGroup::PrivateCloudSandbox,
        RuntimePackGroup::PrivateMoney => SharedPackGroup::PrivateMoney,
    }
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

impl WorkspaceWindow {
    fn set_kv_cache_persist_from_settings(&mut self, persist: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let (svc, wid) = (self.service.clone(), self.window_id.clone());
        self.spawn_settings_guarded(
            AsyncSlot::KvToggle,
            async move { svc.kv_cache_set_sealed_persist(persist) },
            move |this, res, cx| {
                let (snap, msg) = match res {
                    Ok(snap) => (
                        snap.clone(),
                        format!(
                            "Encrypted KV cache updated: {} ({}).",
                            snap.active_mode.label(),
                            Format::pick(
                                snap.requested_sealed_persist,
                                "sealed persistence on",
                                "ephemeral default"
                            )
                        ),
                    ),
                    Err(err) => (this.service.kv_cache_snapshot(), err),
                };
                let req = snap.requested_sealed_persist;
                sync_local_kv_snapshot(&wid, snap, cx);
                this.update_settings_prefs(cx, |p| p.persist_kv_cache = req);
                this.update_settings_ui(cx, |ui| ui.d.status_banner = Some(msg));
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn open_diagnostic_report(&self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = &self.host_readonly.read(cx).host;
        let caps = PlatformCapabilities::current();
        let id = crate::updater::current_bundle_identity(cx);
        let report = redact_diagnostic_text(&format!(
            "{} {}\n{} ({})\nProfile {}\nOffline {}\nConnected Apps port {}\nProviders {}\nLocal models {}\nOffline packs {}\nCatalog {}",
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
        window.open_dialog(cx, move |dialog, window, cx| {
            let text = report.clone();
            let done = Btn::ghost("settings-close-report", "Done", |_, w, cx| {
                w.close_dialog(cx)
            })
            .with_variant(ButtonVariant::Default)
            .small();
            let copy =
                CopySecretButton::labeled("settings-copy-report", "Copy Report", text, false)
                    .primary()
                    .small();
            let body = ConfirmSheet::clamped_scroll("settings-report-scroll", window)
                .gap_2()
                .child(UiSurface::quiet(
                    "Review this local report before sharing it. Nothing has been sent.",
                    cx,
                ))
                .child(
                    div()
                        .id("settings-report-text")
                        .flex_shrink_0()
                        .rounded(px(ThemeTokens::RADIUS_ROW))
                        .bg(cx.theme().secondary)
                        .p_3()
                        .text_sm()
                        .child(report.clone()),
                );
            ConfirmSheet::dialog(dialog, "Diagnostic Report", 472.)
                .child(body)
                .footer(UiSurface::bar().justify_end().child(done).child(copy))
        });
    }

    fn build_status_model(&self, p: &mut PageBuilder<'_, '_>) {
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
        let msg = if blocked {
            Some(
                Format::pick(
                    sess.offline_session_enforced,
                    "Turn off Offline Session to download this model.",
                    "Choose All modes in General to download this model, or import it from disk.",
                )
                .into(),
            )
        } else {
            active
                .map(|d| {
                    let v = d.view();
                    match (v.progress_percent(), v.last_progress.as_ref()) {
                        (Some(n), Some(p)) if p.overall_total_bytes > 0 => format!(
                            "Downloading model… {} / {} ({n}%)",
                            cloak_ui_kit::format_bytes(p.overall_bytes_downloaded),
                            cloak_ui_kit::format_bytes(p.overall_total_bytes),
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
        let intro = "Tor routes cloud traffic; with rewriting on, Cloak uses this local model \
                     alongside Tor to reword prompts on your device before sending them to a cloud provider.";
        let notice = "This download goes directly to huggingface.co and its servers, \
                      which see your internet address and the file you request.";
        p.sec("settings-group-rewriter-download", title);
        p.note("settings-download-intro", intro, false);
        p.kv("Size", format!("{:.2} GB", size as f64 / 1e9));
        p.kv("From", "huggingface.co");
        p.note("settings-download-source", url, false);
        p.note("settings-download-notice", notice, true);
        if let Some(m) = msg {
            p.note("settings-download-message", m, true);
        }
        let btn = p
            .btn(
                "settings-rewriter-download",
                Format::pick(is_active, "Cancel", "Download"),
                dis,
                move |t, _, cx| {
                    t.handle_rewriter_download(&pin, cx);
                },
            )
            .primary();
        p.footer(None, btn);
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
            st.d.sections.clone(),
            st.d.verified_bundle.clone(),
            st.d.show_proofs,
            st.d.show_technical,
        );
        let alert_status = match &st.d.last_notification_test {
            Some(("security", t)) => t.clone(),
            _ => "Send a sample alert without changing your proofs or expiry dates.".into(),
        };
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let caps = PlatformCapabilities::current();
        let expiry_dis = sess.locked
            || break_mode != BreakUiMode::Normal
            || self.service.has_external_readonly_host();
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
        let packs = self.render_runtime_packs_col(narrow, break_mode, cx);
        let verify_rows = self.verification_rows(narrow, cx);

        let mut p = self.page_builder(narrow, sections, cx);
        if !door.rewrite.model_installed {
            self.build_status_model(&mut p);
        }
        p.bare_at("settings-group-status", SettingsAnchor::StatusAndProofs);
        for (k, v) in [
            ("Release", release.display_version()),
            ("Rewriter", door.rewrite.model_label.clone()),
            ("Memory", mem),
            ("Last check", last_check.into()),
        ] {
            p.kv(k, v);
        }
        let b = p.act(
            "settings-open-proofs",
            Format::pick(show_proofs, "Hide", "Open…"),
            |t, _, cx| t.tog_ui(cx, |u| &mut u.d.l.show_proofs),
        );
        p.lbl("Trust & Proofs", b);
        p.mark_last(SettingsAnchor::TrustProofs);
        let b = p.act(
            "settings-gen-diagnostics",
            "Create Report…",
            |t, w, cx| t.open_diagnostic_report(w, cx),
        );
        p.lbl("Diagnostics", b);
        let b = p.btn(
            "settings-replay-onboarding",
            "Open…",
            sess.locked,
            |t, w, cx| {
                t.in_workspace(w, cx, |ws, w, cx| ws.replay_onboarding_and_tour(w, cx));
            },
        );
        p.lbl("Welcome", b);
        p.mark_last(SettingsAnchor::Onboarding);
        let b = p.act("settings-credits", "Open…", |_, w, cx| {
            w.open_dialog(cx, |d, w, _| {
                let md = include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../THIRD_PARTY_NOTICES.md"
                ))
                .into();
                ConfirmSheet::dialog(d, "Credits", 580.).child(
                    ConfirmSheet::clamped_scroll("settings-credits-scroll", w)
                        .child(md_row("settings-attribution", md)),
                )
            });
        });
        p.lbl("Credits", b);

        if show_proofs {
            p.sec("settings-group-trust-bundle", "Trust & Proofs");
            let v_btn = p
                .act(
                    "settings-verify-trust-bundle",
                    "Build & Verify Bundle",
                    |t, _, cx| {
                        let prof = t.session.read(cx).security_profile;
                        let rel = crate::updater::current_bundle_identity(cx).display_version();
                        t.update_settings_ui(cx, |u| u.generate_and_verify_trust_bundle(prof, rel));
                    },
                )
                .primary();
            p.row(
                "Verify a sample receipt bundle",
                "Uses a local example to check the receipt format and digest. \
                 No chat or provider activity is included.",
                v_btn,
            );
            let exp_btn = p
                .btn(
                    "settings-expiry-test",
                    "Send Test Alert",
                    expiry_dis,
                    |t, _, cx| t.send_test_alert(true, cx),
                )
                .accessibility_label(format!("Send Test Alert. {alert_status}"));
            p.row("Expiry notifications", &alert_status, exp_btn);
            if let Some(b) = bundle {
                let sub = format!(
                    "{} · SHA-256 {} · {}",
                    Format::plural(b.entry_count, "entry", "entries"),
                    Format::middle_truncate(&b.bundle_sha256, 32),
                    b.check.honesty_summary()
                );
                p.row_qv(
                    Format::pick(
                        b.check.is_intact(),
                        "Integrity digest matches (unkeyed SHA-256)",
                        "Verification flagged mismatch",
                    ),
                    &sub,
                    receipt_schema_version_label(),
                );
                p.md(
                    "trust-bundle-preview",
                    format!("```json\n{}\n```", b.pretty_preview),
                );
            }
        }
        p.standalone(packs);
        p.sec_at(
            "settings-group-verification",
            "Verification",
            SettingsAnchor::Verification,
        );
        p.extend(verify_rows);
        p.sec("settings-group-encryption", "Encryption");
        p.kv("NEAR", "None yet");
        let tech_btn = p
            .act(
                "settings-technical-details",
                Format::pick(technical, "Hide Technical Details", "Technical Details"),
                |t, _, cx| t.tog_ui(cx, |u| &mut u.d.show_technical),
            )
            .ghost();
        p.standalone(tech_btn);

        if technical {
            let catalog = formal_verification_catalog();
            let (headline, spec_rows) = effective_formal_spec_rows(break_mode);
            let conf = match caps.os {
                "macos" => MacOsConfinementAdapter.probe_status(),
                "windows" => WindowsConfinementAdapter.probe_status(),
                _ => LinuxConfinementAdapter.probe_status(),
            };
            let specs_body = if spec_rows.is_empty() {
                v_flex().p_4().items_center().child(UiSurface::quiet(
                    "No formal verification entries in this dataset.",
                    p.cx,
                ))
            } else {
                let (count, data) = (spec_rows.len(), Rc::new(spec_rows));
                let (tcap, scap) = if narrow { (24, 30) } else { (54, 78) };
                v_flex().w_full().child(
                    uniform_list("settings-formal-specs-list", count, move |range, _, cx| {
                        range
                            .map(|ix| {
                                let r = &data[ix];
                                let tag =
                                    UiSurface::quiet(format!("{} · {}", r.engine, r.scope), cx);
                                VirtualList::row(
                                    ("formal-spec-row", ix),
                                    58.,
                                    cx.theme().border,
                                    Format::middle_truncate(&r.title, tcap),
                                    Some(Format::middle_truncate(&r.summary, scap).into()),
                                    tag,
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .h(px(260.)),
                )
            };
            let metrics = [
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
            ];
            let m_el = MetricStrip::tuples(metrics, p.cx);
            let h_el = UiSurface::section_header(
                "Formal Verification Catalog (Dynamic from cloak-core)",
                Some((headline).into()),
                p.cx,
            );
            let b_el = PostureBanner::new(
                NoticeTone::Neutral,
                "Scope Boundary (Design-Time Verification)",
            )
            .body(catalog.scope_disclaimer)
            .render(p.cx);
            let g_el = UiSurface::group_box("settings-group-formal-catalog", p.cx)
                .flex_shrink_0()
                .child(specs_body);
            p.standalone(m_el);
            p.standalone(h_el);
            p.standalone(b_el);
            p.standalone(g_el);
        }
        p.finish("settings-pane-status-proofs")
    }

    pub(super) fn render_runtime_packs_col(
        &self,
        narrow: bool,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Div {
        let policy = PackPolicy::from_session(self.session.read(cx));
        let ui = self.settings_entry(cx).0;
        let (expanded, fallback) = (ui.d.expanded_packs.clone(), ui.d.pack_notice.clone());
        let notice = RuntimePacksGlobal::notice(&self.window_id, cx).or(fallback);
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let mut rows = Vec::new();
        if break_mode == BreakUiMode::Empty {
            rows.push(
                muted(12., "No Optional Runtime Packs", cx)
                    .id("settings-packs-empty")
                    .w_full()
                    .px_3()
                    .py_2()
                    .into_any_element(),
            );
        } else {
            let intro = "Cloak works in any combination of Local AI, Cloud, Work, and \
                         Private Money — install or update only the optional packs you use.";
            rows.push(
                muted(10., intro, cx)
                    .px(px(10.))
                    .py(px(10.))
                    .line_height(px(13.))
                    .into_any_element(),
            );
            for group in RuntimePackGroup::ALL {
                let (title, sub) = group.meta();
                let open = expanded.contains(&group);
                let (mut detail, mut status) = (Vec::new(), None);
                let limit = if break_mode == BreakUiMode::One {
                    1
                } else {
                    usize::MAX
                };
                for &pack in crate::runtime_packs::catalog()
                    .iter()
                    .filter(|p| p.group == map_pack_group(group))
                    .take(limit)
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
                        detail.push(resp_row(
                            narrow,
                            false,
                            pack.title,
                            Some(view.detail.into()),
                            act,
                            cx,
                        ));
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
                let inner = bar0()
                    .gap(px(10.))
                    .child(BrandMark::icon(chev, 12.))
                    .child(meta)
                    .child(muted(10., status.unwrap_or_else(|| "Optional".into()), cx));
                rows.push(
                    Button::new(format!("settings-packs-{group:?}"))
                        .ghost()
                        .w_full()
                        .h_auto()
                        .px(px(10.))
                        .py(px(13.))
                        .aria_expanded(open)
                        .accessibility_label(title)
                        .child(inner)
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.update_settings_ui(cx, |ui| {
                                if !ui.d.expanded_packs.remove(&group) {
                                    ui.d.expanded_packs.insert(group);
                                }
                            });
                        }))
                        .into_any_element(),
                );
                rows.extend(detail);
                if break_mode == BreakUiMode::One {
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
        let heading = div()
            .px(px(10.))
            .text_size(px(13.))
            .line_height(px(16.))
            .font_semibold()
            .child("Optional Runtime Packs");
        let sec_el = col_shrink()
            .gap(px(10.))
            .child(heading)
            .child(UiSurface::group_rows("settings-optional-packs", rows, cx));
        let footer = UiSurface::bar()
            .px(px(10.))
            .child(
                muted(
                    10.,
                    "All runtime packs are optional and verified against the release manifest.",
                    cx,
                )
                .flex_1()
                .min_w_0(),
            )
            .child(info_btn(
                "settings-packs",
                "Optional Runtime Packs",
                help,
                cx,
            ))
            .child(rescan);
        col_shrink()
            .gap(px(6.))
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
            .child(sec_el)
            .child(footer)
    }

    fn save_model_preferences(&self, next: ModelPreferences, cx: &mut Context<Self>) {
        if self.update_settings_prefs(cx, |p| p.model_preferences = Some(next)) {
            self.service.apply_model_preferences(next);
        }
    }

    fn cover_log(&self, dis: bool, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.service.cover_entries();
        let cutoff = chrono::Utc::now() - chrono::Duration::hours(1);
        let recent = entries.iter().any(|e| {
            chrono::DateTime::parse_from_rfc3339(&e.timestamp).is_ok_and(|dt| dt >= cutoff)
        });
        let mut body = col0()
            .id("settings-cover-log")
            .h(px(123.))
            .overflow_y_scroll()
            .gap_1()
            .text_size(px(11.))
            .font_features(ThemeTokens::tabular_nums())
            .text_color(cx.theme().muted_foreground);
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
        let clear_btns = [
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
        ]
        .map(|(id, lbl, which, empty)| {
            self.s_btn(
                id,
                lbl,
                dis || empty,
                move |t, _, cx| {
                    if let Err(e) = t.service.clear_cover_entries(which) {
                        t.update_settings_ui(cx, |s| {
                            s.d.status_banner = Some(format!("Could not clear cover log. {e}"))
                        });
                    }
                    cx.notify();
                },
                cx,
            )
        });
        let bar = bar0()
            .flex_wrap()
            .gap(px(6.))
            .child(muted(11., Format::plural(entries.len(), "entry", "entries"), cx).flex_1())
            .children(clear_btns);
        col0()
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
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
                    rewrite_mode: Some(FirewallRewriteMode::Review),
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
            st.d.sections.clone(),
            prefs.clone(),
            st.inputs.clone(),
            st.d.spend_error.clone(),
            st.d.restore_confirm_open,
        );
        let in_break = break_mode != BreakUiMode::Normal;
        let door = self.service.door_gateway_snapshot();
        let active_port = door.bound_port.unwrap_or(door.configured_port);
        let policy = PackPolicy::from_session(&sess);
        let readonly = in_break || sess.locked || self.service.has_external_readonly_host();

        let mut p = self.page_builder(narrow, sections, cx);
        p.sec_at(
            "settings-group-cover-traffic",
            "Cover Traffic",
            SettingsAnchor::CoverTraffic,
        );
        let cover = &door.cover_traffic;
        let cover_locked = readonly
            || door.paranoid.enabled
            || policy.offline
            || sess.security_profile != SecurityProfile::PrivateCloud;
        let cover_note = if !cover_locked {
            cover.detail.clone()
        } else if door.paranoid.enabled {
            "Locked on while Paranoid Mode is on.".into()
        } else if policy.offline {
            "Paused while Offline Session is active.".into()
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => "Off while Local only is active.",
                SecurityProfile::AnonCloud => "Required with Anon only (Tor).",
                SecurityProfile::PrivateCloud => {
                    "Periodically fetches allow-listed public web pages over isolated Tor circuits."
                }
            }
            .into()
        };
        let cover_on = !policy.offline
            && (door.paranoid.enabled
                || sess.security_profile == SecurityProfile::AnonCloud
                || (cover.configured_enabled
                    && sess.security_profile == SecurityProfile::PrivateCloud));
        let cover_sw = p
            .sw(
                "settings-cover-traffic",
                cover_on,
                cover_locked,
                "Tor cover traffic",
                |t, v, cx| t.apply_door_pref(Some(v), None, cx),
            )
            .small();
        p.spec_info(
            &cloak_core::ui_settings_spec::SETTING_COVER_TRAFFIC,
            cover_on,
            cover_locked,
            prefs.show_agent_tooltips,
            cover_sw,
        );
        p.note("settings-cover-traffic-honesty", cover_note, true);
        let log = self.cover_log(readonly, p.cx);
        p.push(log);

        p.sec_at("settings-group-models", "Models", SettingsAnchor::Models);
        let models = self.service.model_preferences();
        let mem_choices = [
            ("After 2 minutes", FreeMemory::TwoMinutes),
            ("After 5 minutes", FreeMemory::FiveMinutes),
            ("After 15 minutes", FreeMemory::FifteenMinutes),
            ("After 1 hour", FreeMemory::OneHour),
            ("Never", FreeMemory::Never),
        ]
        .map(|(l, free_memory)| {
            (
                l,
                ModelPreferences {
                    free_memory,
                    ..models
                },
            )
        })
        .to_vec();
        let proof_choices = [
            ("Every message", ProofFreshness::EveryMessage),
            ("10 minutes", ProofFreshness::TenMinutes),
            ("1 hour", ProofFreshness::OneHour),
        ]
        .map(|(l, proof_freshness)| {
            (
                l,
                ModelPreferences {
                    proof_freshness,
                    ..models
                },
            )
        })
        .to_vec();
        let mem_menu = self.dropdown(
            ("settings-free-memory", "Free memory"),
            mem_choices,
            (models, readonly, false),
            |t, n, cx| t.save_model_preferences(n, cx),
            p.cx,
        );
        let proof_dis = readonly || policy.offline || !sess.security_profile.allows_near();
        let proof_menu = self.dropdown(
            ("settings-near-proof", "NEAR hardware check"),
            proof_choices,
            (models, proof_dis, false),
            |t, n, cx| t.save_model_preferences(n, cx),
            p.cx,
        );
        let kv = self.service.kv_cache_snapshot();
        let kv_busy = readonly
            || kv.shred_in_flight
            || SettingsGlobal::is_slot_pending(&self.window_id, AsyncSlot::KvToggle, p.cx);
        let venice_dis = readonly || policy.offline || !sess.security_profile.allows_any_cloud();
        let venice_sw = p
            .sw(
                "settings-venice-anonymous",
                models.venice_all_tiers,
                venice_dis,
                "Venice Anonymous",
                move |t, v, cx| {
                    t.save_model_preferences(
                        ModelPreferences {
                            venice_all_tiers: v,
                            ..models
                        },
                        cx,
                    );
                },
            )
            .small();
        let shred = p.btn("settings-shred-kv", "Shred Now", kv_busy, |t, _, cx| {
            t.trigger_kv_cache_shred_async(cx)
        });
        let persist_sw = p
            .sw(
                "settings-persist-kv",
                kv.requested_sealed_persist,
                kv_busy,
                "Persist encrypted KV cache",
                |t, v, cx| t.set_kv_cache_persist_from_settings(v, cx),
            )
            .small();
        let kv_ctrl = h_flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(shred)
            .child(persist_sw);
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
        p.spec_info(
            &cloak_core::ui_settings_spec::SETTING_VENICE_ANONYMOUS,
            models.venice_all_tiers,
            venice_dis,
            prefs.show_agent_tooltips,
            venice_sw,
        );
        p.spec_info(
            &cloak_core::ui_settings_spec::SETTING_PERSIST_KV_CACHE,
            kv.requested_sealed_persist,
            kv_busy,
            prefs.show_agent_tooltips,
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

        p.sec_at(
            "settings-group-agent-tooltips",
            "Agent Inspection",
            SettingsAnchor::AgentTooltips,
        );
        let tip_sw = p
            .sw(
                "settings-show-agent-tooltips",
                prefs.show_agent_tooltips,
                readonly,
                "Show Agent Tooltips",
                |t, v, cx| {
                    t.update_settings_prefs(cx, |p| p.show_agent_tooltips = v);
                },
            )
            .small();
        p.spec_info(
            &cloak_core::ui_settings_spec::SETTING_SHOW_AGENT_TOOLTIPS,
            prefs.show_agent_tooltips,
            readonly,
            prefs.show_agent_tooltips,
            tip_sw,
        );

        p.bare("settings-restore");
        let rst_ctrl = if restore_open {
            let ok = p
                .act("settings-restore-confirm", "Confirm Reset", |t, _, cx| {
                    t.confirm_restore_defaults(cx)
                })
                .danger();
            let no = p
                .act("settings-restore-cancel", "Cancel", |t, _, cx| {
                    t.update_settings_ui(cx, |u| u.d.restore_confirm_open = false)
                })
                .ghost();
            Btn::pair(ok, no).gap_1()
        } else {
            let dis = in_break || self.service.has_external_readonly_host();
            let b = p.btn(
                "settings-restore-trigger",
                "Restore Defaults…",
                dis,
                |t, _, cx| t.update_settings_ui(cx, |u| u.d.restore_confirm_open = true),
            );
            h_flex().child(b)
        };
        let rst_note = restore_open.then(|| {
            "Restore Settings? Wallets, keys, chats and local models stay on this device.".into()
        });
        p.footer(rst_note, rst_ctrl);

        p.sec_at(
            "settings-group-door-spend",
            "Connected Apps & Spend Guard",
            SettingsAnchor::SpendGuard,
        );
        let spend = self.service.door_gateway_spend_policy();
        let eff_daily = match break_mode {
            BreakUiMode::WorstCase => 999_999_990_000u64,
            BreakUiMode::Empty => 0,
            BreakUiMode::One => 1_000_000,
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
        let door_dis = in_break || policy.offline || door.suspended;
        let door_bar = UiSurface::row_wrap().gap_1().children(self.door_btns(
            ("settings-adv-door-toggle", door_lbl, !door.running),
            "settings-adv-door-restart",
            door_dis,
            p.cx,
        ));
        p.wide("CloakDoor Gateway", &door_sub, door_bar);
        if door.pause_save_pending {
            p.unsaved_pause(readonly);
        }
        if let Some(err) = door.last_error.as_ref().or(door.policy_error.as_ref()) {
            let b = PostureBanner::new(NoticeTone::ErrorRed, "CloakDoor Error")
                .body(err.clone())
                .render(p.cx);
            p.push(
                div()
                    .id("settings-door-error-banner")
                    .w_full()
                    .p_2()
                    .child(b),
            );
        } else if let Some(reason) = door.suspend_reason.as_ref() {
            p.note("settings-door-suspended-note", reason.clone(), true);
        }
        let spend_sub = format!(
            "Daily cap: {} · Monthly: {} · Per-call: {}",
            Format::usd_micros(eff_daily),
            spend
                .monthly_limit_micro_usd
                .map(Format::usd_micros)
                .unwrap_or_else(|| "No cap".into()),
            Format::usd_micros(spend.per_call_limit_micro_usd)
        );
        let spend_sw = p.sw(
            "settings-spend-guard-toggle",
            spend.enabled,
            readonly,
            "Enable Spend Guard",
            |t, v, cx| t.set_spend_guard(v, cx),
        );
        p.row("Enable Spend Guard", &spend_sub, spend_sw);
        p.input_save(
            ("Daily Spend Cap (USD)", spend_err.map(Into::into)),
            SettingsInputField::DailySpendUsd,
            inputs.as_ref(),
            ("settings-daily-spend-save", "Apply Cap", readonly),
        );
        if !in_break
            && (spend.enabled != prefs.spend_guard_enabled
                || spend.daily_limit_micro_usd != prefs.daily_cap_micro_usd)
        {
            let retry = p.btn(
                "settings-save-live-limits",
                "Retry Save",
                readonly,
                |t, _, cx| {
                    let current = t.service.door_gateway_spend_policy();
                    t.update_settings_prefs(cx, |p| {
                        p.spend_guard_enabled = current.enabled;
                        p.daily_cap_micro_usd = current.daily_limit_micro_usd;
                    });
                },
            );
            let saved = format!(
                "Saved for restart · {} · Daily cap {}. Retry to save the active limits.",
                pick(prefs.spend_guard_enabled, "On", "Off"),
                format_usd_micros(prefs.daily_cap_micro_usd),
            );
            p.row("Active limits differ from saved settings", &saved, retry);
        }

        p.sec_at(
            "settings-group-prompt-rewriter",
            "Prompt Rewriter",
            SettingsAnchor::PromptRewriter,
        );
        let eff = if policy.offline {
            SecurityProfile::LocalOnly
        } else {
            sess.security_profile
        };
        let rw = &door.rewrite;
        let rw_btns = UiSurface::row_wrap().gap_1().children(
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
            .map(|(m, id, lbl)| {
                let dis = in_break
                    || (rw.locked_by_paranoid && m != FirewallRewriteMode::Review)
                    || (eff.enforces_prompt_rewriting() && m == FirewallRewriteMode::Off);
                let b = p.btn(id, lbl, dis, move |t, _, cx| {
                    t.apply_door_pref(None, Some(m), cx)
                });
                if rw.mode == m { b.primary() } else { b.ghost() }
            }),
        );
        let rw_sub = if rw.locked_by_paranoid {
            "Locked to Review before sending while Paranoid Mode is on (runs alongside Tor)."
        } else if eff.enforces_prompt_rewriting() {
            "Anon only requires Review or Automatic (runs alongside Tor)."
        } else {
            "Runs alongside Tor to reword outbound cloud prompts locally with a grammar-constrained model."
        };
        let rw_sw = p.sw(
            "settings-rewrite-toggle",
            rw.enabled,
            in_break || rw.locked_by_paranoid || eff.enforces_prompt_rewriting(),
            "Enable prompt rewriter",
            |t, v, cx| {
                t.apply_door_pref(
                    None,
                    Some(if v {
                        FirewallRewriteMode::Review
                    } else {
                        FirewallRewriteMode::Off
                    }),
                    cx,
                );
            },
        );
        let rw_status = format!(
            "Status: {} · Model: {} ({}) · llama-server: {} — {}",
            rw.status_label,
            rw.model_label,
            Format::pick(rw.model_installed, "installed", "not installed"),
            Format::pick(rw.binary_available, "available", "missing"),
            rw.detail,
        );
        p.row("Enable Prompt Rewriter", rw_sub, rw_sw);
        p.wide(
            "Rewriting Mode",
            "Review lets you inspect the reworded prompt before sending; Automatic rewords inline.",
            rw_btns,
        );
        p.note("settings-rewrite-status", rw_status, false);
        p.finish("settings-pane-advanced")
    }

    fn build_dev_migration(
        &self,
        p: &mut PageBuilder<'_, '_>,
        mig_platform: LegacySourcePlatform,
        (dev_ns, locked, simulated): (bool, bool, bool),
        report: Option<cloak_platform::migration::MigrationRunReport>,
    ) {
        let plats = seg_btns(
            [
                LegacySourcePlatform::MacOs,
                LegacySourcePlatform::Windows,
                LegacySourcePlatform::Linux,
            ]
            .map(|pl| (pl, format!("mig-plat-{}", pl.label()), pl.label())),
            mig_platform,
            p.cx,
            |t, pl, _, cx| t.update_settings_ui(cx, |u| u.migration_platform = pl),
        );
        let run = |id: &'static str, lbl: &'static str, sim: bool, p: &mut PageBuilder<'_, '_>| {
            let b = p.act(id, lbl, move |t, _, cx| {
                let base = if sim {
                    t.service
                        .db_path()
                        .parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .to_path_buf()
                } else {
                    cloak_core::storage::default_data_dir()
                };
                t.update_settings_ui(cx, |u| u.run_migration_dry_run(&base, sim));
            });
            if sim { b.primary() } else { b.ghost() }
        };
        let b_sim = run(
            "mig-run-dry-run",
            "Simulated Preview (Synthetic Vault)",
            true,
            p,
        );
        let b_real = run(
            "mig-run-host-dry-run",
            "Read-Only Host Vault Check",
            false,
            p,
        );
        let sim_sw = p.sw(
            "mig-sim-locked",
            locked,
            false,
            "Simulate locked keychain",
            |t, v, cx| t.update_settings_ui(cx, |u| u.d.migration_sim_locked = v),
        );
        let ns_sub = format!(
            "Namespace: {} · Simulated preview uses a synthetic vault; Live OS check probes real OS secrets read-only.",
            Format::pick(dev_ns, "dev-isolated", "standard")
        );
        p.row("Legacy Source Platform", "", plats);
        p.row(
            "Simulate Locked Keychain / Secret Service",
            "Verifies the migrator halts safely without ever generating a replacement key.",
            sim_sw,
        );
        p.wide(
            "Migration Dry-Run & Preview",
            &ns_sub,
            UiSurface::row_wrap().gap_1().child(b_sim).child(b_real),
        );
        if let Some(rep) = report {
            let badge = Format::pick(
                simulated,
                "Simulated migration preview (synthetic vault — no host files touched)",
                "Read-only host vault dry-run (live OS store — zero bytes written)",
            );
            let sub = format!(
                "{} · {} provider keys · {} vault refs · {} unreadable · source untouched={}",
                rep.summary,
                rep.inventory.provider_key_count,
                rep.inventory.vault_reference_count,
                rep.preserved_unreadable_count,
                rep.source_preserved_untouched
            );
            p.row_qv(
                format!(
                    "{badge} · {} ({})",
                    rep.phase.label(),
                    rep.inventory.platform.label()
                ),
                &sub,
                Format::pick(rep.inventory.safe_to_proceed, "Safe", "Halted safely"),
            );
        }
    }

    fn build_dev_chrome(
        &self,
        p: &mut PageBuilder<'_, '_>,
        locked: bool,
        tray: &TrayPanelModel,
        wheel: &RadialCommandWheelSnapshot,
        (tripwire, tw_gen): (Option<TripwirePrompt>, u64),
        slots: &[cloak_platform::chrome::CachedWindowSlot],
    ) {
        let cycle = p.act("chrome-cycle-10x", "Run 10× Handle Reuse Cycle", |t, _, cx| {
            t.update_settings_ui(cx, |u| {
                for _ in 0..10 {
                    let g = u.d.chrome_manager.show(TransientSurfaceKind::CommandWheel, true);
                    u.d.chrome_manager.hide(TransientSurfaceKind::CommandWheel, Some(g));
                }
                if let Some(sl) = u.d.chrome_manager.slot(TransientSurfaceKind::CommandWheel) {
                    u.d.chrome_preview_notice = Some(format!(
                        "CommandWheel cached handle: allocs={}, reuses={}, hide_purges={}, sensitive={}",
                        sl.alloc_count, sl.reuse_count, sl.hide_purge_count, sl.has_sensitive_state
                    ));
                }
            });
        });
        let tw_btn = p
            .btn(
                "chrome-preview-tripwire",
                Format::pick(locked, "Tripwire HUD (Locked)", "Preview Tripwire HUD"),
                locked,
                |t, _, cx| {
                    if !t.session.read(cx).locked {
                        t.update_settings_ui(cx, |u| {
                            let pr = TripwirePrompt {
                                id: "preview-tripwire-1".into(),
                                app_name: "Claude Code".into(),
                                destination: "Venice".into(),
                                secret_kinds: vec!["OpenAI API Key".into(), "Env Secret".into()],
                                can_reroute_local: true,
                                remaining_ms: 8000,
                                total_ms: 8000,
                                is_preview: true,
                            };
                            u.d.tripwire_hud.enqueue(pr, &mut u.d.chrome_manager);
                        });
                    }
                },
            )
            .ghost();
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
        p.wide(hero_title, &hero_sub, Btn::pair(cycle, tw_btn).gap_1());
        if let Some(tp) = tripwire {
            let btns = [
                (
                    "tripwire-block",
                    "Block",
                    true,
                    TripwireDecision::Block,
                    "Tripwire resolved: Blocked safely.",
                ),
                (
                    "tripwire-scrub",
                    "Scrub & Send",
                    false,
                    TripwireDecision::ScrubAndSend,
                    "Tripwire resolved: Scrub & Send.",
                ),
            ]
            .map(|(id, lbl, danger, dec, msg)| {
                let b = p.act(id, lbl, move |t, _, cx| {
                    t.update_settings_ui(cx, |u| {
                        let _ =
                            u.d.tripwire_hud
                                .resolve(tw_gen, dec, &mut u.d.chrome_manager);
                        u.d.chrome_preview_notice = Some(msg.into());
                    });
                });
                if danger { b.danger() } else { b }
            });
            p.row(
                format!("Tripwire HUD — {} -> {}", tp.app_name, tp.destination),
                &format!("Detected: {}", tp.secret_kinds.join(", ")),
                h_flex().gap_1().children(btns),
            );
        }
        let b_cw = p.act("dev-toggle-command-wheel", "Command Wheel", |t, w, cx| {
            let _ = t.dispatch_shell_command(ShellCommand::ToggleCommandWheel, w, cx);
        });
        let b_qb = p
            .act("dev-toggle-quick-bar", "Quick Bar", |t, w, cx| {
                let _ = t.dispatch_shell_command(ShellCommand::ToggleQuickBar, w, cx);
            })
            .ghost();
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
                            p.btn(
                                format!("wheel-preview-{}", it.id),
                                lbl,
                                !it.enabled,
                                move |t, w, cx| {
                                    let _ = t.dispatch_shell_command(cmd.clone(), w, cx);
                                },
                            )
                            .ghost()
                        }))
                }));
        p.push(
            v_flex()
                .p_3()
                .gap_2()
                .child(
                    UiSurface::bar()
                        .justify_between()
                        .child(UiSurface::heading_xs(heading))
                        .child(h_flex().gap_1().child(b_cw).child(b_qb)),
                )
                .child(wheel_grid),
        );
        if !slots.is_empty() {
            let summary: Vec<_> = slots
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
                format!("Cached Handles: {}", summary.join(" · ")),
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
            st.d.sections.clone(),
            st.inputs.clone(),
            st.d.door_port_error.clone(),
        );
        let port_changed =
            st.draft(SettingsInputField::DoorPort).trim() != prefs.door_port.to_string();
        let (narrow_preview, mig_plat, mig_dev) = (
            st.d.narrow_preview_320,
            st.migration_platform,
            st.migration_dev_namespace,
        );
        let (mig_locked, mig_sim, mig_rep, slots, chrome_notice) = (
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
        let hidden = prefs.hidden_spheres.clone();
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let door_status = if door.running {
            DoorStatusKind::Open
        } else if let Some(err) = door.last_error {
            DoorStatusKind::Refused(err)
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
            live_grant_count: usize::from(break_mode == BreakUiMode::One),
            offline_session_enforced: sess.offline_session_enforced,
            pending_proposals: pending,
            local_model: LocalModelTraySlot::Loaded {
                name: Format::pick(
                    break_mode == BreakUiMode::WorstCase,
                    "DeepSeek-V4.1-Flash-1214-UD-IQ1_M (64GB+ Workstation Quant)",
                    "Qwen3-8B-Q4",
                )
                .into(),
                detail: "~5.4 GB in memory".into(),
            },
        });
        let wp = WheelPlatform::current();
        let wheel = RadialCommandWheelSnapshot::build(
            &CommandWheelContext {
                profile: from_core_profile(sess.security_profile),
                offline_session_enforced: sess.offline_session_enforced,
                local_ready: !self.service.workspace_agent_snapshot().missing_local_model,
                connected_apps_count: if break_mode == BreakUiMode::One { 1 } else { 3 },
                apps_paused: sess.apps_paused,
                pending_proposals_count: pending,
                platform: wp,
                pinned_sphere_apps: self.command_wheel_state(cx).pinned_sphere_apps,
                darkbloom_available: self.service.platform_capabilities().local_darkbloom_hosting,
                ..Default::default()
            }
            .with_hidden_spheres(&hidden),
        );
        let ksni_cloud = !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud;
        let ksni = LinuxKsniTrayModel::build(
            &wheel.hub_title,
            sess.apps_paused,
            port,
            sess.locked,
            ksni_cloud,
        );
        let readonly = sess.locked
            || break_mode != BreakUiMode::Normal
            || self.service.has_external_readonly_host();

        let local = self.service.running_model_worker();
        let commands: AnyElement =
            if door.rewrite.worker_running || door.cover_traffic.tor_available || local.is_some() {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .min_h(px(167.))
                    .p_3()
                    .gap_2()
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
            sess.accounting_revision,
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
        let counters = format!(
            "Epoch {} · Gen {} · Rev {}",
            sess.policy_epoch, sess.service_generation, sess.accounting_revision
        );
        let thread_sub = format!(
            "Window {} · {threads} saved threads · active sphere {}",
            self.window_id,
            self.active_sphere.full_title()
        );
        let mig_sub = "Read-only scan across macOS (.conversation + 14 Keychain services + vaults) \
                       and Windows/Linux (chat-history.sqlite3).";
        let chrome_sub = format!(
            "macOS bridges: {} App Intents + {} AppleScript verbs · Linux ksni zero-GTK3={}",
            MACOS_APP_INTENTS.len(),
            MACOS_APPLESCRIPT_COMMANDS.len(),
            ksni.requires_zero_gtk3
        );

        let mut p = self.page_builder(narrow, sections, cx);
        p.sec_at(
            "settings-group-connected-server",
            "Connected Apps Server",
            SettingsAnchor::Server,
        );
        let inp = self.native_input(SettingsInputField::DoorPort, inputs.as_ref(), false, p.cx);
        let save = p.btn(
            "settings-door-port-save",
            "Save",
            readonly || !port_changed,
            |t, w, cx| t.commit_settings_field(SettingsInputField::DoorPort, w, cx),
        );
        p.info(
            "settings-connected-port",
            "Port",
            "The port Connected Apps use. Only apps on this device can connect.",
            h_flex().gap(px(6.)).items_center().child(inp).child(save),
        );
        if let Some(e) = port_err {
            p.note("settings-port-error", e, false);
        }

        p.sec("settings-group-spawned-commands", "Spawned Commands");
        p.push(commands);

        p.sec("settings-group-session-log", "Session Log");
        let copy_btn = CopySecretButton::view_plain(
            "dev-copy-session-log",
            "Copy Redacted Log",
            redacted.clone(),
            false,
            |t, cx| {
                t.update_settings_ui(cx, |u| {
                    u.d.status_banner = Some("Copied redacted session log.".into())
                });
            },
            p.cx,
        );
        p.row(
            "Redacted Live Session Log",
            "Strips secrets, bearer tokens, and keys locally before display or copy.",
            copy_btn,
        );
        p.md("dev-session-log-preview", format!("```\n{redacted}\n```"));

        p.sec("settings-group-diagnostics", "Diagnostics");
        let fb_btn = p.act("dev-open-feedback", "Open Feedback…", |t, w, cx| {
            t.open_settings_at(SettingsAnchor::Feedback, w, cx);
        });
        p.info(
            "settings-developer-feedback",
            "Feedback & Diagnostic Report",
            "Review your report before sharing it.",
            fb_btn,
        );

        p.sec("settings-group-live-diagnostics", "Live Diagnostics");
        p.row_qv(
            "Policy Epoch · Service Gen · Accounting Rev",
            "Live service counters moved out of permanent sidebar chrome.",
            counters,
        );
        p.row_qv(
            "Chat Stream Chunks & Thread State",
            &thread_sub,
            Format::plural(chunks as usize, "chunk", "chunks"),
        );

        p.sec("settings-group-helpers", "Bundled Helpers");
        let h_sub = format!("{staged}/{} local helper binaries staged", helpers.len());
        let reprobe = p
            .act("dev-reprobe-helpers", "Re-probe Helpers", |_, _, cx| {
                cx.set_global(DevHelperProbeGlobal {
                    probed: true,
                    entries: run_dev_helper_probe(),
                });
                cx.notify();
            })
            .ghost();
        p.row("Bundled Helper Probe", &h_sub, reprobe);
        for (bin, desc, found) in helpers {
            let txt = found.map_or_else(
                || "Not staged in this build".into(),
                |path| format!("Staged ({})", Format::middle_truncate(&path, 34)),
            );
            p.row_qv(bin, desc, txt);
        }

        if cloak_ui_kit::SHOW_BREAK_UI {
            let sub = "Swaps realistic worst-case, empty, singular, and 1,050-row virtualized datasets at the data boundary.";
            p.open(
                "settings-group-break-ui",
                Some("BreakUI Worst-Case Stress Mode (Dev-Only)".into()),
                Some(sub.into()),
                false,
                Some(SettingsAnchor::BreakUi),
            );
            let btns = seg_btns(
                BreakUiMode::ALL
                    .iter()
                    .copied()
                    .map(|m| (m, m.id().to_owned(), m.label())),
                break_mode,
                p.cx,
                |t, m, _, cx| t.set_break_ui_mode(m, cx),
            );
            p.wide(
                "Active Dataset Fixture",
                &format!("Current mode: {}", break_mode.label()),
                btns,
            );
            let sw = p.sw(
                "dev-narrow-320",
                narrow_preview,
                false,
                "320px narrow pane stress preview",
                |t, v, cx| t.update_settings_ui(cx, |u| u.d.narrow_preview_320 = v),
            );
            p.row(
                "320px Narrow Pane Stress Preview",
                "Tests worst-case stacked layout without clipping or horizontal scroll.",
                sw,
            );
        }

        p.open(
            "settings-group-migration",
            Some("Lossless Legacy Migration Dry-Run Inspector".into()),
            Some(mig_sub.into()),
            false,
            Some(SettingsAnchor::Migration),
        );
        self.build_dev_migration(&mut p, mig_plat, (mig_dev, mig_locked, mig_sim), mig_rep);

        let chrome_hdr = UiSurface::section_header(
            "Shell Chrome, 6-Sector Command Wheel & Cached Transient Handles",
            Some((chrome_sub).into()),
            p.cx,
        );
        p.standalone(chrome_hdr);
        if let Some(m) = chrome_notice {
            let b = PostureBanner::new(NoticeTone::InfoBlue, "Chrome Lifecycle")
                .body(m)
                .render(p.cx);
            p.standalone(b);
        }
        p.bare_at("settings-group-chrome-preview", SettingsAnchor::Chrome);
        self.build_dev_chrome(&mut p, sess.locked, &tray, &wheel, tripwire, &slots);
        p.finish("settings-pane-developer")
    }
}
