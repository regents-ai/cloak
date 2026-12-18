//! Primary Settings tabs (1–6): General, Remote Hosts, Interface, Themes, Shortcuts, Notifications.

use super::SettingsAnchor;
use super::schema::{
    ExternalConfirmOrigin, PaneDensityPref, RemoteHostEntry, RemoteHostProtocol, SettingsGlobal,
    SettingsInputField, SettingsTab, SettingsUiState, effective_remote_hosts, profile_wire_str,
};
use super::{
    BoolPrefRow, BtnStyle, group_rows, info_button, info_row, responsive_row, row, settings_pane,
    text_note_row, virtual_two_line_row, wide_row,
};
use crate::state::CloakSphere;
use crate::updater::{
    RELEASES_PAGE_URL, UpdateChannel, UpdaterState, cancel_active_update, current_bundle_identity,
    updater_snapshot,
};
use crate::workspace::{WorkspaceWindow, is_headless_cli_probe, native_tray_status};
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_desktop_service::domains::voice::VoicePackState;
use cloak_desktop_service::{LifecycleEvent, TrayMenuAction, build_redacted_notification};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    RegentsSubRoute, SettingsSubRoute, WorkSubRoute,
};
use cloak_platform::{PlatformCapabilities, TrayStatus, evaluate_signed_updater_gate};
use cloak_ui_kit::{
    BreakUiMode, LucideIcon, NoticeTone, banner, format_bytes, human_plural, lucide_icon,
    middle_truncate, pick, quiet_value, row_wrap, settings_group, squircle_icon, v_choice,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use wallet_clear_sign_core::DisplayLocale;

/// Cross-sphere search entry matching Cloak Stable's `SettingsSearchIndex`.
pub(crate) struct CrossSphereSearchEntry {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub sphere_label: &'static str,
    pub squircle: (LucideIcon, u32, u32),
    pub pinned_in_general: bool,
    pub destination: fn() -> CloakDestination,
}

/// Cross-sphere jump targets matching `SettingsSearchIndex` in `SettingsChrome.swift`.
pub(crate) const CROSS_SPHERE_SEARCH_TARGETS: &[CrossSphereSearchEntry] = &[
    CrossSphereSearchEntry {
        id: "cross-local-swarm",
        title: "Local · Swarm",
        subtitle: "Offline witnessed model catalog, 8x HTTPS vs confined P2P, and cache export",
        sphere_label: "Local",
        squircle: (LucideIcon::GitBranch, 0x34C759, 0x30B0C7),
        pinned_in_general: true,
        destination: || CloakDestination::Local {
            sub: LocalSubRoute::Swarm,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-local-models",
        title: "Local · Models",
        subtitle: "Install, verify, and run on-device GGUF and MLX models privately",
        sphere_label: "Local",
        squircle: (LucideIcon::Cpu, 0x34C759, 0x248A3D),
        pinned_in_general: false,
        destination: || CloakDestination::Local {
            sub: LocalSubRoute::Models,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-local-voice",
        title: "Local · Voice & Dictation",
        subtitle: "On-device Supertonic 3 read-aloud and private dictation controls",
        sphere_label: "Local",
        squircle: (LucideIcon::AudioWaveform, 0x007AFF, 0x30B0C7),
        pinned_in_general: false,
        destination: || CloakDestination::Local {
            sub: LocalSubRoute::Voice,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-cloud-zkapi",
        title: "Cloud · Anon Inference",
        subtitle: "Unlinkable one-time tickets over Tor via Sealed VM",
        sphere_label: "Cloud AI",
        squircle: (LucideIcon::Cloud, 0xAF52DE, 0x5856D6),
        pinned_in_general: true,
        destination: || CloakDestination::Cloud {
            sub: CloudSubRoute::ZkApi,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-cloud-near",
        title: "Cloud · NEAR AI",
        subtitle: "Whole-body E2EE with hardware TDX/GPU attestation and signed receipts",
        sphere_label: "Cloud AI",
        squircle: (LucideIcon::ShieldCheck, 0x007AFF, 0x5856D6),
        pinned_in_general: true,
        destination: || CloakDestination::Cloud {
            sub: CloudSubRoute::Near,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-cloud-phala",
        title: "Cloud · Phala",
        subtitle: "Encrypted GPU TEE inference with hardware attestation",
        sphere_label: "Cloud AI",
        squircle: (LucideIcon::ShieldCheck, 0x34C759, 0x007AFF),
        pinned_in_general: false,
        destination: || CloakDestination::Cloud {
            sub: CloudSubRoute::Phala,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-cloud-venice",
        title: "Cloud · Venice",
        subtitle: "Zero-retention private inference with API key or credits",
        sphere_label: "Cloud AI",
        squircle: (LucideIcon::Cloud, 0xFF9500, 0xFF3B30),
        pinned_in_general: false,
        destination: || CloakDestination::Cloud {
            sub: CloudSubRoute::Venice,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-cloud-boundless",
        title: "Cloud · Boundless",
        subtitle: "Per-call Tempo MPP inference over Tor with zero account signup",
        sphere_label: "Cloud AI",
        squircle: (LucideIcon::Sparkles, 0xAF52DE, 0x30B0C7),
        pinned_in_general: false,
        destination: || CloakDestination::Cloud {
            sub: CloudSubRoute::Boundless,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-private-ppv2",
        title: "Private Funds · Privacy Pools v2",
        subtitle: "Shielded deposits and relayed withdrawals over isolated Tor",
        sphere_label: "Private Funds",
        squircle: (LucideIcon::Shield, 0xFF9500, 0xFF6B00),
        pinned_in_general: true,
        destination: || CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::PrivacyPools,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-private-railgun",
        title: "Private Funds · RAILGUN",
        subtitle: "0zk shielded transfers with self-linkability checks over Tor",
        sphere_label: "Private Funds",
        squircle: (LucideIcon::Shield, 0x5856D6, 0xAF52DE),
        pinned_in_general: false,
        destination: || CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::Railgun,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-private-zcash",
        title: "Private Funds · Zcash",
        subtitle: "Orchard shielded ZEC with dedicated 24-word local recovery seed",
        sphere_label: "Private Funds",
        squircle: (LucideIcon::ShieldCheck, 0xFF9500, 0xE67E00),
        pinned_in_general: false,
        destination: || CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::Zcash,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-private-pqai",
        title: "Private Funds · PQAI Ethereum",
        subtitle: "Post-quantum hegota-devnet-0 and EIP-8182 preview rail",
        sphere_label: "Private Funds",
        squircle: (LucideIcon::Atom, 0x30B0C7, 0x007AFF),
        pinned_in_general: false,
        destination: || CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::PqaiEthereum,
        },
    },
    CrossSphereSearchEntry {
        id: "cross-work-taskmarket",
        title: "Work · Taskmarket & Idle Compute",
        subtitle: "Confined work tabs, bounties, and compute scheduling",
        sphere_label: "Work",
        squircle: (LucideIcon::Briefcase, 0x007AFF, 0x32ADE6),
        pinned_in_general: true,
        destination: || CloakDestination::work(WorkSubRoute::Taskmarket),
    },
    CrossSphereSearchEntry {
        id: "cross-work-darkbloom",
        title: "Work · Darkbloom",
        subtitle: "Idle compute provider scheduling and local payout controls",
        sphere_label: "Work",
        squircle: (LucideIcon::Zap, 0xAF52DE, 0xFF2D55),
        pinned_in_general: false,
        destination: || CloakDestination::work(WorkSubRoute::Darkbloom),
    },
    CrossSphereSearchEntry {
        id: "cross-work-yukon",
        title: "Work · Yukon",
        subtitle: "Local benchmark evaluation runs and trace export",
        sphere_label: "Work",
        squircle: (LucideIcon::Compass, 0x30B0C7, 0x34C759),
        pinned_in_general: false,
        destination: || CloakDestination::work(WorkSubRoute::Yukon),
    },
    CrossSphereSearchEntry {
        id: "cross-apps-firewall",
        title: "Apps · Firewall & Secret Rules",
        subtitle: "Per-app routing, secret masking rules, and Agent Home permissions",
        sphere_label: "Connected Apps",
        squircle: (LucideIcon::Cable, 0x70859E, 0x4D5C73),
        pinned_in_general: false,
        destination: || CloakDestination::Apps {
            sub: AppsSubRoute::AppsAndRules,
        },
    },
];

const NOTIF_CATEGORIES: &[BoolPrefRow] = &[
    BoolPrefRow {
        id: "notif-cat-security",
        title: "Security & Firewall Alerts",
        subtitle: "Clipboard scrubs, secret tripwires, and deposit expiry notices.",
        a11y: "Security and firewall alerts",
        get: |p| p.notify_security,
        set: |p, v| p.notify_security = v,
    },
    BoolPrefRow {
        id: "notif-cat-downloads",
        title: "Model Downloads",
        subtitle: "Notify when an offline model or voice pack finishes verifying.",
        a11y: "Model downloads",
        get: |p| p.notify_downloads,
        set: |p, v| p.notify_downloads = v,
    },
    BoolPrefRow {
        id: "notif-cat-chat",
        title: "Background Chat Replies",
        subtitle: "Notify when an answer finishes while Cloak is in the background.",
        a11y: "Background chat replies",
        get: |p| p.notify_chat_replies,
        set: |p, v| p.notify_chat_replies = v,
    },
    BoolPrefRow {
        id: "notif-cat-work",
        title: "Work & Taskmarket Updates",
        subtitle: "Idle compute pauses, job approvals, and Taskmarket status changes.",
        a11y: "Work and Taskmarket updates",
        get: |p| p.notify_work,
        set: |p, v| p.notify_work = v,
    },
];

pub(super) fn door_gateway_short_status(door: &DoorGatewaySnapshot) -> &'static str {
    if door.running {
        "Listening"
    } else if door.offline_session_enforced {
        "Stopped · Offline"
    } else if door.suspended {
        "Suspended · Locked"
    } else if door.paused {
        "Paused"
    } else if door.last_error.is_some() {
        "Error"
    } else {
        "Stopped"
    }
}

pub(super) fn settings_section(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap(px(10.))
        .child(
            div()
                .px(px(10.))
                .text_size(px(13.))
                .line_height(px(16.))
                .font_semibold()
                .child(title.into()),
        )
        .when_some(sub, |el, subtitle| {
            el.child(
                div()
                    .px(px(10.))
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(subtitle),
            )
        })
        .child(group_rows(id, rows, cx))
}

#[derive(IntoElement)]
struct RemoteHostList {
    list: UniformList,
    host_count: usize,
    row_height: f32,
}

impl RenderOnce for RemoteHostList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(("settings-host-scroll", self.host_count), cx, |_, _| {
                UniformListScrollHandle::new()
            });
        let list = state.read(cx);
        let scroll = list.0.borrow().base_handle.clone();
        let top = -scroll.offset().y;
        // Size in whole rows, leaving the filter and Add Host within reach on short windows.
        let rows = (f32::from(window.viewport_size().height) / 3. / self.row_height)
            .floor()
            .clamp(1., self.host_count.min(6) as f32);
        settings_group("settings-group-remote-hosts", cx)
            .flex_shrink_0()
            .child(self.list.track_scroll(list).h(px(rows * self.row_height)))
            .vertical_scrollbar(&scroll)
            .on_scroll(move |event, window, cx| {
                // Hand scrolling back to the pane at either edge.
                let dy = event.delta.pixel_delta(window.line_height()).y;
                if (dy < px(0.) && top < scroll.max_offset().y) || (dy > px(0.) && top > px(0.)) {
                    cx.stop_propagation();
                }
            })
    }
}

impl WorkspaceWindow {
    /// Returns `true` while Settings -> Shortcuts is actively recording a key chord so
    /// `WorkspaceWindow::capture_key_down` does not intercept the chord before the recorder runs.
    pub(crate) fn is_settings_recording_shortcut(&self, cx: &mut App) -> bool {
        if self.active_sphere != CloakSphere::Settings
            || self.help_open
            || !cx.has_global::<SettingsGlobal>()
        {
            return false;
        }
        let db_path = self.service.db_path();
        let st = SettingsGlobal::ensure(&self.window_id, &db_path, cx).0;
        st.active_tab == SettingsTab::Shortcuts && st.d.recording_shortcut_id.is_some()
    }

    pub(crate) fn settings_hidden_spheres(&self, cx: &mut App) -> BTreeSet<String> {
        let db_path = self.service.db_path();
        SettingsGlobal::ensure(&self.window_id, &db_path, cx)
            .1
            .hidden_spheres
            .clone()
    }

    pub(crate) fn settings_pane_density_compact(&self, cx: &mut App) -> bool {
        let db_path = self.service.db_path();
        SettingsGlobal::ensure(&self.window_id, &db_path, cx)
            .1
            .pane_density
            == PaneDensityPref::Compact
    }

    pub(crate) fn settings_door_port(&self, cx: &mut App) -> u16 {
        let db_path = self.service.db_path();
        SettingsGlobal::ensure(&self.window_id, &db_path, cx)
            .1
            .door_port
    }

    pub(crate) fn on_settings_break_ui_mode_changed(&self, cx: &mut App) {
        let preview = self.is_any_break_ui_active(cx);
        SettingsGlobal::mutate_ui(&self.window_id, &self.service.db_path(), cx, |ui| {
            ui.d.recording_shortcut_id = None;
            let field = SettingsInputField::RemoteHostFilter;
            let query = &mut ui.d.drafts[field.idx()];
            if preview {
                ui.d.live_host_filter.get_or_insert(std::mem::take(query));
            } else {
                *query = ui.d.live_host_filter.take().unwrap_or_default();
            }
            ui.d.sync_inputs_mask |= field.bit();
            if ui.active_tab == SettingsTab::RemoteHosts {
                ui.d.sections.scroll.set_offset(Default::default());
            }
        });
    }

    pub(super) fn primary_settings_action_allowed(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    pub(crate) fn settings_notification_allowed(
        &self,
        category: &str,
        ignore_category_toggle: bool,
        cx: &mut App,
    ) -> bool {
        let db_path = self.service.db_path();
        let prefs = SettingsGlobal::ensure(&self.window_id, &db_path, cx).1;
        if !prefs.allow_notifications {
            return false;
        }
        if ignore_category_toggle {
            return true;
        }
        match category {
            "security" => prefs.notify_security,
            "downloads" | "updates" => prefs.notify_downloads,
            "chat" => prefs.notify_chat_replies,
            "work" => prefs.notify_work,
            _ => true,
        }
    }

    pub(crate) fn settings_play_notification_sound(&self, cx: &mut App) -> bool {
        let db_path = self.service.db_path();
        SettingsGlobal::ensure(&self.window_id, &db_path, cx)
            .1
            .play_notification_sound
    }

    pub(crate) fn settings_door_bootstrap_prefs(
        window_id: &str,
        db_path: &std::path::Path,
        cx: &mut App,
    ) -> (u16, bool, u64, u64, u64, FirewallRewriteMode) {
        let prefs = SettingsGlobal::ensure(window_id, db_path, cx).1;
        (
            prefs.door_port,
            prefs.spend_guard_enabled,
            prefs.daily_cap_micro_usd,
            prefs.monthly_cap_micro_usd,
            prefs.per_call_cap_micro_usd,
            prefs.rewrite_mode,
        )
    }

    pub(crate) fn persist_settings_door_toggles(
        &self,
        cover_traffic: Option<bool>,
        rewrite_mode: Option<FirewallRewriteMode>,
        spend_guard_enabled: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.update_settings_prefs(cx, |p| {
            if let Some(v) = cover_traffic {
                p.cover_traffic = v;
            }
            if let Some(v) = rewrite_mode {
                p.rewrite_mode = v;
            }
            if let Some(v) = spend_guard_enabled {
                p.spend_guard_enabled = v;
            }
        });
    }

    pub(crate) fn notify_settings_posture_change(
        profile: SecurityProfile,
        offline: bool,
        cx: &mut App,
    ) {
        SettingsGlobal::on_posture_change(profile_wire_str(profile), offline, cx);
    }

    pub(crate) fn sync_settings_door_banner(&self, msg: String, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |ui| ui.d.status_banner = Some(msg));
    }

    /// Enter and the adjacent button submit the same draft. Apply live changes only after saving.
    pub(super) fn submit_settings_field(
        &mut self,
        field: SettingsInputField,
        cx: &mut Context<Self>,
    ) -> bool {
        use SettingsInputField::{DailySpendUsd, DeviceLabel, DoorPort, RemoteHostAddr};

        let save = match field {
            DeviceLabel => SettingsUiState::save_device_label,
            RemoteHostAddr => SettingsUiState::submit_remote_host,
            DoorPort => SettingsUiState::save_door_port,
            DailySpendUsd => SettingsUiState::save_daily_spend_cap,
            _ => return false,
        };
        if !self.primary_settings_action_allowed(cx)
            || (field == DoorPort && self.service.has_external_readonly_host())
        {
            return false;
        }
        let ((valid, port, cap), saved) = self.update_settings_both_checked(cx, |ui, prefs| {
            let valid = save(ui, prefs);
            ((valid, prefs.door_port, prefs.daily_cap_micro_usd), valid)
        });
        if !valid || !saved {
            return false;
        }
        match field {
            DoorPort => self.apply_door_config_from_ui(
                DoorGatewayConfig {
                    port: Some(port),
                    ..Default::default()
                },
                Some(format!("CloakDoor port updated to localhost:{port}.")),
                cx,
            ),
            DailySpendUsd => self.apply_door_config_from_ui(
                DoorGatewayConfig {
                    daily_cap_micro_usd: Some(cap),
                    ..Default::default()
                },
                None,
                cx,
            ),
            _ => {}
        }
        true
    }

    pub(crate) fn settings_sidebar_auto_collapse(&self, cx: &mut App) -> bool {
        let db_path = self.service.db_path();
        SettingsGlobal::ensure(&self.window_id, &db_path, cx)
            .1
            .sidebar_auto_collapse
    }

    pub(crate) fn set_sidebar_auto_collapse(&self, auto_collapse: bool, cx: &mut Context<Self>) {
        self.update_settings_prefs(cx, |p| p.sidebar_auto_collapse = auto_collapse);
    }
    pub(super) fn render_tab_general(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let store = self.host_readonly.read(cx).clone();
        let db_path = self.service.db_path();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &db_path, cx);
        let sections = st.d.sections.clone();
        let (prefs, inputs) = (prefs.clone(), st.inputs.clone());
        use cloak_platform::LoginItem;
        let login = st.d.login_item;
        let eff = if sess.offline_session_enforced {
            SecurityProfile::LocalOnly
        } else {
            sess.security_profile
        };
        let gate = evaluate_signed_updater_gate(
            profile_wire_str(eff),
            sess.offline_session_enforced,
            prefs.auto_check_updates,
        );
        let door = self.service.door_gateway_snapshot();
        let in_break_ui = break_mode != BreakUiMode::Normal;
        let disabled = sess.locked || in_break_ui;
        let profile_locked = door.paranoid.enabled || sess.offline_session_enforced || disabled;
        let (profile_name, profile_note) = match eff {
            SecurityProfile::LocalOnly => (
                "Local only",
                "Use on-device models and local apps. Cloud providers and account links are unavailable.",
            ),
            SecurityProfile::AnonCloud => (
                "Anon only",
                "Use local models and zkAPI with Tor, cover traffic and prompt rewriting. Account-linked cloud providers are unavailable.",
            ),
            SecurityProfile::PrivateCloud => (
                "All modes",
                "Use local models, anonymous routes and account-linked cloud providers. Select a provider in Chat to see how it handles requests.",
            ),
        };
        let profile_btns = h_flex()
            .w_full()
            .rounded(px(8.))
            .p(px(2.))
            .bg(cx.theme().muted)
            .gap(px(3.))
            .flex_wrap()
            .children(
                [
                    (SecurityProfile::LocalOnly, "settings-prof-local"),
                    (SecurityProfile::AnonCloud, "settings-prof-anon"),
                    (SecurityProfile::PrivateCloud, "settings-prof-private"),
                ]
                .into_iter()
                .map(|(prof, id)| {
                    self.security_profile_button(Button::new(id), prof, cx)
                        .min_w(px(78.))
                        .flex_1()
                        .disabled(profile_locked)
                }),
            );
        let locale_btns = h_flex().gap_1().flex_wrap().children(
            [
                (DisplayLocale::EnUs, "settings-loc-en", "en-US (25.000001)"),
                (DisplayLocale::DeDe, "settings-loc-de", "de-DE (25,000001)"),
                (DisplayLocale::FrFr, "settings-loc-fr", "fr-FR (25,000001)"),
            ]
            .into_iter()
            .map(|(loc, id, label)| {
                v_choice(
                    id,
                    label,
                    sess.display_locale == loc,
                    move |this, cx| {
                        if !this.primary_settings_action_allowed(cx) {
                            return;
                        }
                        this.session.update(cx, |s, cx| {
                            s.display_locale = loc;
                            cx.notify();
                        });
                        cx.notify();
                    },
                    cx,
                )
                .disabled(disabled)
            }),
        );

        let identity = current_bundle_identity(cx);
        let upd_snap = updater_snapshot(cx);
        let upd_blocked = !gate.check_allowed
            || sess.locked
            || in_break_ui
            || self.service.is_fixture_mode()
            || is_headless_cli_probe();
        let channel = upd_snap.channel;
        let owner = cx.weak_entity();
        let channel_menu = Button::new("settings-update-channel")
            .small()
            .ghost()
            .accessibility_label("Update Channel")
            .label(channel.label())
            .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
            .disabled(
                disabled || self.service.has_external_readonly_host() || upd_snap.state.is_busy(),
            )
            .dropdown_menu(move |menu, _, _| {
                [UpdateChannel::Stable, UpdateChannel::Beta]
                    .into_iter()
                    .fold(menu, |menu, ch| {
                        let owner = owner.clone();
                        menu.item(
                            PopupMenuItem::new(ch.label())
                                .checked(channel == ch)
                                .on_click(move |_, _, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        if !updater_snapshot(cx).state.is_busy()
                                            && this.update_settings_prefs(cx, |p| {
                                                p.update_channel = Some(ch);
                                            })
                                        {
                                            this.sync_native_tray_state(cx);
                                        }
                                    });
                                }),
                        )
                    })
            });
        let installed_short = identity.display_version();
        let manual_updates = cfg!(target_os = "linux");
        let (update_title, upd_status_line, upd_controls) = match &upd_snap.state {
            _ if manual_updates => (
                "Cloak Updates".to_owned(),
                "Install Linux updates manually.".to_owned(),
                row_wrap(),
            ),
            UpdaterState::Idle => {
                let (title, detail) = if sess.offline_session_enforced {
                    (
                        "Updates paused under Offline session".to_owned(),
                        "End Strict Offline Session to check over HTTPS.",
                    )
                } else if !gate.check_allowed {
                    (
                        format!("Updates paused under {profile_name}"),
                        "Switch Connections to All modes to check over HTTPS.",
                    )
                } else if self.service.is_fixture_mode() || is_headless_cli_probe() {
                    (
                        "Cloak Updates".to_owned(),
                        "Update checks are disabled in this preview.",
                    )
                } else {
                    ("Cloak Updates".to_owned(), "")
                };
                (
                    title,
                    detail.to_owned(),
                    row_wrap().gap_1().child(self.action_btn(
                        "updater-check-now",
                        "Check Now",
                        BtnStyle::Default,
                        upd_blocked,
                        |this, _, cx| this.trigger_live_update_check(cx),
                        cx,
                    )),
                )
            }
            UpdaterState::Checking => (
                "Checking for updates…".to_owned(),
                String::new(),
                row_wrap().gap_1().child(self.action_btn(
                    "updater-cancel",
                    "Cancel",
                    BtnStyle::Ghost,
                    false,
                    |this, _, cx| {
                        cancel_active_update(Some("Update check cancelled.".into()), cx);
                        this.sync_native_tray_state(cx);
                        cx.notify();
                    },
                    cx,
                )),
            ),
            UpdaterState::UpToDate { latest, .. } => (
                "Cloak is up to date".to_owned(),
                format!("Latest {} release · {latest}", channel.label()),
                row_wrap().gap_1().child(self.action_btn(
                    "updater-check-now",
                    "Check Now",
                    BtnStyle::Default,
                    upd_blocked,
                    |this, _, cx| this.trigger_live_update_check(cx),
                    cx,
                )),
            ),
            UpdaterState::UpdateAvailable(rel) => {
                let rel_dl = rel.clone();
                let notes_url = rel
                    .notes_url
                    .clone()
                    .unwrap_or_else(|| RELEASES_PAGE_URL.to_owned());
                let size_part = rel
                    .expected_bytes
                    .map(|n| format!(" · {}", format_bytes(n)))
                    .unwrap_or_default();
                (
                    format!("Cloak {} is available", rel.display_version()),
                    format!("{} update ready{size_part}", channel.label()),
                    row_wrap()
                        .gap_1()
                        .child(self.action_btn(
                            "updater-download-verify",
                            "Download & Verify",
                            BtnStyle::Primary,
                            upd_blocked,
                            move |this, _, cx| {
                                this.trigger_update_download_and_verify(rel_dl.clone(), cx);
                            },
                            cx,
                        ))
                        .child(self.action_btn(
                            "updater-release-notes",
                            "Release Notes",
                            BtnStyle::Ghost,
                            sess.locked || in_break_ui,
                            move |this, window, cx| {
                                let off = this.session.read(cx).offline_session_enforced;
                                let _ = this.open_shared_external_browser_confirm(
                                    ExternalConfirmOrigin::Settings,
                                    &notes_url,
                                    off,
                                    window,
                                    cx,
                                );
                            },
                            cx,
                        )),
                )
            }
            UpdaterState::Downloading {
                release,
                bytes_done,
                total_bytes,
            } => {
                let progress = if *total_bytes > 0 {
                    format!(
                        "Downloading v{}… {} / {}",
                        release.display_version(),
                        format_bytes(*bytes_done),
                        format_bytes(*total_bytes)
                    )
                } else {
                    format!(
                        "Downloading v{}… {}",
                        release.display_version(),
                        format_bytes(*bytes_done)
                    )
                };
                (
                    "Downloading update…".to_owned(),
                    progress,
                    row_wrap().gap_1().child(self.action_btn(
                        "updater-cancel",
                        "Cancel",
                        BtnStyle::Ghost,
                        false,
                        |this, _, cx| {
                            cancel_active_update(Some("Update download cancelled.".into()), cx);
                            this.sync_native_tray_state(cx);
                            cx.notify();
                        },
                        cx,
                    )),
                )
            }
            UpdaterState::Verifying { release } => (
                "Verifying update…".to_owned(),
                format!(
                    "Verifying signature & SHA-256 for v{}…",
                    release.display_version()
                ),
                row_wrap().gap_1().child(self.action_btn(
                    "updater-cancel",
                    "Cancel",
                    BtnStyle::Ghost,
                    false,
                    |this, _, cx| {
                        cancel_active_update(Some("Update verification cancelled.".into()), cx);
                        this.sync_native_tray_state(cx);
                        cx.notify();
                    },
                    cx,
                )),
            ),
            UpdaterState::Verified {
                release,
                path,
                sha256,
            } => {
                let prefix: String = sha256.chars().take(12).collect();
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("installer");
                (
                    "Update verified".to_owned(),
                    format!(
                        "Verified v{} (sha256:{prefix}…) · staged as {fname}",
                        release.display_version()
                    ),
                    row_wrap()
                        .gap_1()
                        .child(self.action_btn(
                            "updater-install-verified",
                            if identity.is_dev {
                                "Show Verified Installer Path"
                            } else {
                                "Install / Open Verified Installer"
                            },
                            BtnStyle::Primary,
                            sess.locked || in_break_ui || self.service.is_fixture_mode(),
                            |this, _, cx| this.install_verified_update(cx),
                            cx,
                        ))
                        .child(self.action_btn(
                            "updater-check-again",
                            "Check Again",
                            BtnStyle::Ghost,
                            upd_blocked,
                            |this, _, cx| this.trigger_live_update_check(cx),
                            cx,
                        )),
                )
            }
            UpdaterState::Error(msg) => (
                "Update failed".to_owned(),
                msg.clone(),
                row_wrap().gap_1().child(self.action_btn(
                    "updater-check-now",
                    "Check Now",
                    BtnStyle::Default,
                    upd_blocked,
                    |this, _, cx| this.trigger_live_update_check(cx),
                    cx,
                )),
            ),
        };
        let caps = PlatformCapabilities::current();
        let active_port = door.bound_port.unwrap_or(door.configured_port);
        let native_tray_note = match native_tray_status(cx) {
            Some(TrayStatus::Attached { detail, .. }) => format!("OS tray: {detail}"),
            Some(TrayStatus::Unavailable { reason }) => format!("OS tray unavailable: {reason}"),
            None if self.service.has_external_readonly_host() => {
                "OS tray: inactive (read-only host mode)".into()
            }
            None if std::env::var_os("CLOAK_DISABLE_NATIVE_TRAY").is_some() => {
                "OS tray: inactive (disabled via CLOAK_DISABLE_NATIVE_TRAY)".into()
            }
            None => "OS tray: inactive (probe/fixture mode)".into(),
        };
        let update_summary = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .font_semibold()
                    .child(update_title),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(cx.theme().muted_foreground)
                    .line_height(px(13.))
                    .child(format!("Installed: {installed_short}")),
            )
            .when(!upd_status_line.is_empty(), |summary| {
                summary.child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(13.))
                        .text_color(cx.theme().muted_foreground)
                        .child(upd_status_line.clone()),
                )
            });
        let mut update_rows = vec![
            h_flex()
                .w_full()
                .px(px(10.))
                .py(px(12.))
                .min_w_0()
                .items_center()
                .gap(px(10.))
                .flex_wrap()
                .child(squircle_icon(LucideIcon::Download, 0x8295a9, 0x415169, 38.))
                .child(update_summary)
                .when(!manual_updates, |r| r.child(upd_controls))
                .into_any_element(),
            Button::new("settings-release-page")
                .ghost()
                .w_full()
                .h_auto()
                .px(px(10.))
                .py(px(8.))
                .accessibility_label("Cloak releases on GitHub")
                .on_click(cx.listener(|this, _, w, cx| {
                    let offline = this.session.read(cx).offline_session_enforced;
                    let _ = this.open_shared_external_browser_confirm(
                        ExternalConfirmOrigin::Settings,
                        RELEASES_PAGE_URL,
                        offline,
                        w,
                        cx,
                    );
                }))
                .child(
                    h_flex()
                        .min_w_0()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .text_color(cx.theme().link)
                        .child(lucide_icon(LucideIcon::ExternalLink, 12.))
                        .child(div().min_w_0().truncate().text_size(px(10.)).child(
                            if manual_updates {
                                "View GitHub Releases"
                            } else {
                                RELEASES_PAGE_URL
                            },
                        )),
                )
                .into_any_element(),
        ];
        if !manual_updates {
            let help = if channel == UpdateChannel::Stable {
                "Checks the public release feed. Switching back to Stable keeps your installed \
                 version until a newer public update is available."
            } else {
                "Checks a separate feed for beta releases. You can switch back to Stable at any time."
            };
            update_rows.extend([
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .px(px(10.))
                    .py(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(div().text_size(px(13.)).child("Update Channel"))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if channel == UpdateChannel::Stable {
                                        "Releases for everyone."
                                    } else {
                                        "Early access to upcoming releases."
                                    }),
                            ),
                    )
                    .child(channel_menu)
                    .child(info_button("settings-channel", "Update Channels", help, cx))
                    .into_any_element(),
                info_row(
                    "settings-auto-updates",
                    "Check automatically",
                    "Check for signed releases when the current connection allows it.",
                    self.pref_switch(
                        "settings-auto-updates",
                        gate.auto_check_effective,
                        !gate.check_allowed || disabled,
                        "Check automatically",
                        |p, v| p.auto_check_updates = v,
                        cx,
                    ),
                    cx,
                ),
            ]);
            if let Some(notice) = upd_snap.status_notice
                && notice != upd_status_line
            {
                update_rows.push(text_note_row("settings-updater-notice", notice, true, cx));
            }
        }
        let mut host_rows = vec![
            wide_row(
                narrow,
                "Desktop shortcuts",
                &format!(
                    "Tray: {} · {} pending · {} installed · {} bundled",
                    store.tray.profile_label,
                    human_plural(store.tray.pending_inbox_count, "proposal", "proposals"),
                    human_plural(store.tray.installed_model_count, "model", "models"),
                    human_plural(store.tray.installed_pack_count, "pack", "packs"),
                ),
                row_wrap()
                    .gap_1()
                    .child(self.action_btn(
                        "tray-action-toggle-pause",
                        if sess.apps_paused {
                            "Resume Apps"
                        } else {
                            "Pause Apps"
                        },
                        BtnStyle::Ghost,
                        disabled,
                        |this, w, cx| this.execute_tray_action(TrayMenuAction::TogglePause, w, cx),
                        cx,
                    ))
                    .child(self.action_btn(
                        "tray-action-check-updates",
                        "Check for Updates",
                        BtnStyle::Ghost,
                        disabled,
                        |this, w, cx| this.execute_tray_action(TrayMenuAction::CheckUpdates, w, cx),
                        cx,
                    ))
                    .child(self.action_btn(
                        "deeplink-open-models",
                        "Open Local Models",
                        BtnStyle::Ghost,
                        disabled,
                        |this, w, cx| {
                            this.in_workspace(w, cx, |ws, w, cx| {
                                ws.apply_deep_link("cloak://local-models", w, cx);
                            });
                        },
                        cx,
                    )),
                cx,
            ),
            text_note_row("settings-tray-status", native_tray_note, true, cx),
            responsive_row(
                narrow,
                false,
                "System",
                Some(
                    format!(
                        "OS {}/{} · Loopback localhost:{active_port} · Catalog rev {}",
                        caps.os, caps.arch, store.host.catalog_revision
                    )
                    .into(),
                ),
                quiet_value("GPUI 1.0", cx),
                cx,
            ),
        ];
        if let Some(dl) = store.last_deep_link {
            host_rows.push(text_note_row("settings-last-deeplink", dl, false, cx));
        }
        if let Some(note) = store.last_notification {
            host_rows.push(text_note_row(
                "settings-last-notification",
                format!(
                    "Notification [{}]: {} — {}",
                    note.category, note.title, note.body
                ),
                true,
                cx,
            ));
        }

        let device_row = if break_mode == BreakUiMode::Normal {
            let field = SettingsInputField::DeviceLabel;
            responsive_row(
                narrow,
                narrow,
                "Label",
                None,
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(self.native_input(field, inputs.as_ref(), narrow, cx))
                    .child(self.action_btn(
                        "settings-device-label-save",
                        "Save",
                        BtnStyle::Default,
                        false,
                        move |this, _, cx| {
                            this.submit_settings_field(field, cx);
                        },
                        cx,
                    )),
                cx,
            )
        } else {
            let preview = match break_mode {
                BreakUiMode::WorstCase => middle_truncate(
                    "Aleksandra Wiśniewska-Kowalczyk — Primary Studio Workstation (macOS 26.2)",
                    if narrow { 26 } else { 48 },
                ),
                BreakUiMode::Empty => "No device label set".into(),
                BreakUiMode::One => "Jo".into(),
                _ => prefs.device_label.clone(),
            };
            responsive_row(
                narrow,
                narrow,
                "Device Label",
                Some("Identifies this computer for companion pairing and diagnostics.".into()),
                quiet_value(preview, cx),
                cx,
            )
        };
        let mut device_rows = Vec::new();
        host_rows.push(sections.mark(
            SettingsAnchor::Locale,
            wide_row(
                narrow,
                "Display Locale (Presentation Only)",
                "Formats numbers for display without altering exact integer quantities.",
                locale_btns,
                cx,
            ),
            cx,
        ));
        #[cfg(target_os = "macos")]
        {
            let icons = prefs.app_icon_visibility;
            let owner = cx.weak_entity();
            let attached = matches!(native_tray_status(cx), Some(TrayStatus::Attached { .. }));
            let picker = Button::new("settings-icon-visibility")
                .small()
                .ghost()
                .accessibility_label("Show app icon")
                .label(icons.label())
                .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
                .disabled(disabled || !attached)
                .dropdown_menu(move |menu, _, _| {
                    super::AppIconVisibility::ALL
                        .iter()
                        .fold(menu, |menu, &choice| {
                            let owner = owner.clone();
                            menu.item(
                                PopupMenuItem::new(choice.label())
                                    .checked(icons == choice)
                                    .on_click(move |_, _, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            this.update_settings_prefs(cx, |p| {
                                                p.app_icon_visibility = choice
                                            });
                                        });
                                    }),
                            )
                        })
                });
            device_rows.push(responsive_row(
                narrow,
                narrow,
                "Show app icon",
                None,
                picker,
                cx,
            ));
        }
        let login_switch = Switch::new("settings-launch-login")
            .checked(login == LoginItem::On)
            .disabled(
                disabled || matches!(login, LoginItem::Unavailable | LoginItem::NeedsApproval),
            )
            .accessibility_label("Launch at login")
            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                if this.primary_settings_action_allowed(cx) {
                    let actual = LoginItem::set(*enabled);
                    this.update_settings_ui(cx, |ui| {
                        ui.d.login_item = actual;
                        if actual != LoginItem::NeedsApproval
                            && (actual == LoginItem::On) != *enabled
                        {
                            ui.d.status_banner = Some(
                                "Couldn’t change launch at login. Check your system settings."
                                    .into(),
                            );
                        }
                    });
                }
            }));
        device_rows.push(info_row(
            "settings-launch-login",
            "Launch at login",
            match login {
                LoginItem::Unavailable if cfg!(target_os = "macos") => {
                    "Available in the installed macOS app."
                }
                LoginItem::Unavailable => "Cloak couldn’t read its startup entry.",
                LoginItem::NeedsApproval => {
                    "Check your system settings to allow Cloak to open at login."
                }
                _ if cfg!(windows) => {
                    "Registers Cloak for startup. Windows can disable it in Startup Apps."
                }
                _ => "Opens Cloak at login. Local models load on demand.",
            },
            login_switch,
            cx,
        ));
        #[cfg(target_os = "macos")]
        if login == LoginItem::NeedsApproval {
            device_rows.push(responsive_row(
                narrow,
                narrow,
                "Needs your approval in Login Items.",
                None,
                self.action_btn(
                    "settings-open-login-items",
                    "Open Login Items",
                    BtnStyle::Ghost,
                    disabled,
                    |_, _, _| LoginItem::open_settings(),
                    cx,
                ),
                cx,
            ));
        }
        let paranoid = door.paranoid.enabled;
        let save_history = self.pref_switch(
            "settings-save-history",
            !paranoid && prefs.save_chat_history,
            disabled || paranoid,
            "Save chat history",
            |p, v| p.save_chat_history = v,
            cx,
        );
        device_rows.push(info_row(
            "settings-save-history",
            "Save chat history",
            if paranoid {
                "Locked off while Paranoid Mode is on (new chats stay ephemeral)."
            } else {
                "Off keeps new chats strictly in memory until quit."
            },
            save_history,
            cx,
        ));

        let cross_sphere_rows: Vec<AnyElement> = CROSS_SPHERE_SEARCH_TARGETS
            .iter()
            .filter(|entry| entry.pinned_in_general)
            .map(|entry| {
                let dest_fn = entry.destination;
                let (sq_icon, top_rgb, bottom_rgb) = entry.squircle;
                h_flex()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .gap_2p5()
                    .items_center()
                    .justify_between()
                    .when(narrow, |el| el.flex_wrap())
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2p5()
                            .items_center()
                            .child(squircle_icon(sq_icon, top_rgb, bottom_rgb, 22.0))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(div().text_sm().font_medium().child(entry.title))
                                    .child(quiet_value(entry.subtitle, cx)),
                            ),
                    )
                    .child(self.action_btn(
                        entry.id,
                        format!("{} ›", entry.sphere_label),
                        BtnStyle::Ghost,
                        false,
                        move |this, w, cx| {
                            this.navigate_with_return(
                                "Settings",
                                CloakDestination::Settings {
                                    sub: SettingsSubRoute::General,
                                },
                                dest_fn(),
                                w,
                                cx,
                            );
                        },
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();

        let door_label = door_gateway_short_status(&door);
        let door_toggle_label = if door.running {
            "Pause Connected Apps"
        } else if door.paused {
            "Resume Connected Apps"
        } else {
            "Start CloakDoor"
        };
        let mut profile_rows = vec![
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.))
                .p(px(10.))
                .child(profile_btns)
                .child(
                    h_flex()
                        .w_full()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(cx.theme().muted_foreground)
                                .child(profile_summary(eff, sess.offline_session_enforced)),
                        )
                        .child(info_button(
                            "settings-profile",
                            profile_name,
                            profile_note,
                            cx,
                        )),
                )
                .into_any_element(),
        ];
        if door.paranoid.enabled {
            profile_rows.push(text_note_row(
                "settings-paranoid-lock-note",
                if sess.offline_session_enforced {
                    "Strict Offline Session is active — network connections stay off while Paranoid Mode is armed."
                        .into()
                } else {
                    "Locked to Anon only (Tor) while Paranoid Mode is on."
                        .into()
                },
                true,
                cx,
            ));
        }
        profile_rows.push(sections.mark(SettingsAnchor::ParanoidMode, info_row("settings-paranoid","Paranoid Mode",
            "Uses Anon only, Tor, cover traffic and prompt rewriting. Chats stay in memory until you turn it off.",
            Switch::new("settings-paranoid-mode")
                .checked(door.paranoid.enabled)
                .disabled(in_break_ui || sess.locked)
                .accessibility_label(if sess.locked {
                    "Unlock Cloak to change Paranoid Mode"
                } else {
                    "Paranoid Mode"
                })
                .tooltip(if sess.locked {
                    "Unlock Cloak to change Paranoid Mode"
                } else if in_break_ui {
                    "Disabled while BreakUI preview is active"
                } else if door.paranoid.enabled {
                    "Turn off Paranoid Mode and restore previous posture"
                } else {
                    "Use Anon only with Tor, cover traffic, and prompt rewriting"
                })
                .on_click(cx.listener(|this, val: &bool, _, cx| {
                    if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                        return;
                    }
                    this.toggle_paranoid_mode_from_ui(*val, cx);
                })),
            cx,
        ), cx));
        if door.paranoid.enabled {
            let prereq_detail = door
                .paranoid
                .status
                .missing_prerequisite
                .as_deref()
                .unwrap_or(&door.paranoid.status.reason);
            let checks = format!(
                "{} · Local model: {} · Tor SOCKS5: {} · Rewriter: {} · zkAPI: {} — {}",
                door.paranoid.status.pill_label,
                pick(door.paranoid.local_model_ready, "ready", "missing"),
                pick(door.paranoid.tor_ready, "connected", "not running"),
                pick(door.paranoid.rewriter_ready, "ready", "not installed"),
                pick(door.paranoid.zkapi_ready, "ready", "not connected"),
                prereq_detail,
            );
            profile_rows.push(text_note_row(
                "settings-paranoid-prereqs",
                checks,
                false,
                cx,
            ));
        }
        host_rows.extend([
            sections.mark(SettingsAnchor::OfflineSession, row(
                narrow,
                "Offline Session",
                "Pauses all cloud routes, signed updates, CloakDoor, and remote hosts immediately.",
                self.action_btn(
                    "settings-toggle-offline",
                    pick(
                        sess.offline_session_enforced,
                        "Disable Offline Session",
                        "Enforce Offline Session",
                    ),
                    BtnStyle::Default,
                    in_break_ui || sess.locked,
                    |this, _, cx| {
                        if this.is_any_break_ui_active(cx) || this.session.read(cx).locked {
                            return;
                        }
                        let cur = this.session.read(cx).clone();
                        let next = !cur.offline_session_enforced;
                        let _ = this
                            .service
                            .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(next));
                        SettingsGlobal::on_posture_change(
                            profile_wire_str(cur.security_profile),
                            next,
                            cx,
                        );
                        this.refresh_all_stores(cx);
                        this.refresh_host_readonly_store(cx);
                        cx.notify();
                    },
                    cx,
                ),
                cx,
            ), cx),
            wide_row(
                narrow,
                "Connected Apps Server",
                &format!(
                    "CloakDoor on localhost:{active_port} · {door_label} · {} handled",
                    human_plural(door.requests_handled as usize, "request", "requests"),
                ),
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children(self.render_door_toggle_and_restart(
                        "settings-toggle-pause",
                        door_toggle_label,
                        BtnStyle::Default,
                        "settings-door-restart",
                        disabled || sess.offline_session_enforced || door.suspended,
                        cx,
                    ))
                    .child(self.action_btn(
                        "settings-sim-sleep",
                        "Simulate Sleep / Hard Lock",
                        BtnStyle::Danger,
                        disabled,
                        |this, _, cx| {
                            if !this.primary_settings_action_allowed(cx) {
                                return;
                            }
                            let _ = this
                                .service
                                .handle_lifecycle_event(LifecycleEvent::SystemSleep);
                            this.active_review = None;
                            SettingsGlobal::on_hard_lock(cx);
                            this.refresh_all_stores(cx);
                            cx.notify();
                        },
                        cx,
                    )),
                cx,
            ),
        ]);
        if let Some(err) = door.last_error.as_ref().or(door.policy_error.as_ref()) {
            host_rows.push(text_note_row(
                "settings-general-door-error",
                format!("CloakDoor error: {err}"),
                false,
                cx,
            ));
        } else if let Some(reason) = door.suspend_reason.as_ref() {
            host_rows.push(text_note_row(
                "settings-general-door-suspended",
                reason.clone(),
                true,
                cx,
            ));
        }

        let open = |id: &'static str,
                    label: &'static str,
                    target: CloakDestination,
                    cx: &mut Context<Self>| {
            self.action_btn(
                id,
                label,
                BtnStyle::Default,
                disabled,
                move |ws, w, cx| {
                    ws.navigate_with_return(
                        "Settings",
                        CloakDestination::Settings {
                            sub: SettingsSubRoute::General,
                        },
                        target.clone(),
                        w,
                        cx,
                    )
                },
                cx,
            )
        };
        let can_cloud = eff != SecurityProfile::LocalOnly;
        let all_modes = eff == SecurityProfile::PrivateCloud;
        let tor_status = if !can_cloud {
            "Off"
        } else if door.cover_traffic.tor_available {
            "Connected"
        } else {
            "Stopped"
        };
        let tor = group_rows(
            "settings-group-tor",
            [
                info_row(
                    "settings-tor",
                    "Tor",
                    "Connected means Cloak can reach the Tor proxy.",
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(quiet_value(tor_status, cx))
                        .when(can_cloud, |el| {
                            el.child(self.action_btn(
                                "settings-tor-server",
                                if door.running {
                                    "Pause Server"
                                } else {
                                    "Start Server"
                                },
                                BtnStyle::Default,
                                disabled || door.suspended,
                                |ws, _, cx| ws.toggle_connected_apps(cx),
                                cx,
                            ))
                        }),
                    cx,
                ),
                text_note_row(
                    "settings-tor-hint",
                    if can_cloud {
                        "Tor is managed together with the Connected Apps server."
                    } else {
                        "Turn on Anon only or All modes above to use Tor."
                    }
                    .into(),
                    true,
                    cx,
                ),
            ],
            cx,
        );
        let level = self.service.settings_firewall();
        let notes = cloak_core::FirewallLevel::custom_highlights(&level).join(" · ");
        let firewall = settings_section(
            "settings-group-firewall",
            "Firewall",
            None,
            [
                info_row(
                    "settings-firewall-level",
                    "Firewall level",
                    "Based on your current rules for secrets, personal details, traffic and spending.",
                    quiet_value(cloak_core::FirewallLevel::detect(&level).title(), cx),
                    cx,
                ),
                row(
                    narrow,
                    if notes.is_empty() {
                        "Firewall rules"
                    } else {
                        &notes
                    },
                    "Your local files and notes stay on this device.",
                    open(
                        "settings-jump-firewall",
                        "Firewall Rules…",
                        CloakDestination::Apps {
                            sub: AppsSubRoute::AppsAndRules,
                        },
                        cx,
                    ),
                    cx,
                ),
            ],
            cx,
        );
        let remote = info_row(
            "settings-remote-control",
            "Remote Control",
            "Manage which devices can use Cloak through Regents Mobile.",
            open(
                "settings-remote-control-open",
                "Manage…",
                CloakDestination::regents(RegentsSubRoute::Companion),
                cx,
            ),
            cx,
        );
        let account = settings_section(
            "settings-regents-account",
            "Regents Account (Optional)",
            None,
            [info_row(
                "settings-account",
                "Connect Regents Account",
                if all_modes {
                    "Link this device to your Regents account or view linked devices. You can use Cloak without an account."
                } else {
                    "To link an account, switch Connections to All modes."
                },
                open(
                    "settings-account-open",
                    "Open Regents…",
                    CloakDestination::regents(RegentsSubRoute::Gallery),
                    cx,
                )
                .disabled(disabled || !all_modes),
                cx,
            )],
            cx,
        );
        let wallet_rows = [
            (
                "settings-wallet-operating",
                "Operating EVM Wallets",
                "Encrypted .cloakvault backup",
                PrivateFundsSubRoute::Overview,
            ),
            (
                "settings-wallet-evm",
                "Private Funds · EVM",
                "Separate 12-word recovery phrase",
                PrivateFundsSubRoute::PrivacyPools,
            ),
            (
                "settings-wallet-zcash",
                "Private Funds · Zcash",
                "Separate 24-word recovery phrase",
                PrivateFundsSubRoute::Zcash,
            ),
        ]
        .map(|(id, label, detail, sub)| {
            row(
                narrow,
                label,
                detail,
                open(id, "Open…", CloakDestination::PrivateFunds { sub }, cx),
                cx,
            )
        });
        let voice = self.service.voice_snapshot();
        let can_download = crate::spheres::local::direct_downloads_allowed(
            sess.security_profile,
            sess.offline_session_enforced,
        );
        let downloading = matches!(voice.pack_state, VoicePackState::Downloading { .. });
        let action = match &voice.pack_state {
            VoicePackState::Ready { .. } => None,
            VoicePackState::NotInstalled => Some(format!(
                "Download ({})",
                format_bytes(voice.pack_total_bytes)
            )),
            VoicePackState::Downloading {
                downloaded_bytes, ..
            } => Some(format!("Pause ({})", format_bytes(*downloaded_bytes))),
            VoicePackState::Paused { .. } => Some("Resume".to_owned()),
            VoicePackState::Failed { .. } => Some("Retry".to_owned()),
        };
        let mut voice_rows = vec![info_row(
            "settings-read-aloud",
            "Read aloud",
            "Reads new answers aloud on this computer when Supertonic is ready and the chat is active.",
            self.pref_switch(
                "settings-read-aloud",
                prefs.local_voice_auto_speak,
                disabled,
                "Read aloud",
                |p, v| p.local_voice_auto_speak = v,
                cx,
            ),
            cx,
        )];
        let voice_action = if let Some(label) = action {
            self.action_btn(
                "settings-supertonic-download",
                label,
                BtnStyle::Default,
                disabled || (!downloading && !can_download),
                move |this, _, cx| {
                    if !this.primary_settings_action_allowed(cx) {
                        return;
                    }
                    if downloading {
                        this.service.voice_pause_supertonic_download();
                    } else if this.require_local_downloads_allowed(cx)
                        && let Err(error) = this.service.voice_start_supertonic_download()
                    {
                        this.update_settings_ui(cx, |ui| ui.d.status_banner = Some(error));
                    }
                    cx.notify();
                },
                cx,
            )
        } else {
            open(
                "settings-jump-voice",
                "Voice Settings…",
                CloakDestination::Local {
                    sub: LocalSubRoute::Voice,
                },
                cx,
            )
        };
        voice_rows.push(info_row(
            "settings-supertonic",
            "Supertonic 3 (English)",
            "Download the English voice from Hugging Face to read answers offline.",
            voice_action,
            cx,
        ));
        let voice_note = match &voice.pack_state {
            VoicePackState::Failed { reason } => Some(reason.clone()),
            VoicePackState::Ready { .. } if !voice.synthesis_available => {
                voice.speech_output_capability.unavailable_reason
            }
            VoicePackState::NotInstalled | VoicePackState::Paused { .. } if !can_download => Some(
                "Choose All modes and turn off Offline Session to download the voice.".to_owned(),
            ),
            _ => None,
        };
        if let Some(note) = voice_note {
            voice_rows.push(text_note_row("settings-voice-note", note, true, cx));
        }
        // Embedded workspaces expose desktop actions here. The native window starts with Updates.
        let controls = settings_section(
            "settings-extra-tools",
            "Desktop Controls",
            None,
            host_rows,
            cx,
        );
        let mut general = settings_pane("settings-pane-general");
        let embedded = matches!(self.settings_presentation, super::Presentation::Inline);
        let mut controls = Some(controls);
        if embedded {
            general = general.children(controls.take());
        }
        general
            .child(sections.mark(
                SettingsAnchor::Updates,
                group_rows("settings-host-os-section", update_rows, cx),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::RuntimePacks,
                self.render_runtime_packs_col(narrow, break_mode, cx),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::Connections,
                settings_section(
                    "settings-group-profile",
                    "Connections",
                    None,
                    profile_rows,
                    cx,
                ),
                cx,
            ))
            .child(sections.mark(SettingsAnchor::Tor, tor, cx))
            .child(sections.mark(SettingsAnchor::Firewall, firewall, cx))
            .child(settings_section(
                "settings-client-info",
                "Client Info",
                None,
                [device_row, remote],
                cx,
            ))
            .child(account)
            .child(settings_section(
                "settings-group-wallet-boundaries",
                "Wallet Backup Boundaries",
                None,
                wallet_rows,
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::History,
                settings_section(
                    "settings-group-device",
                    "Launch & History",
                    None,
                    device_rows,
                    cx,
                ),
                cx,
            ))
            .child(sections.mark(
                SettingsAnchor::Voice,
                settings_section("settings-group-voice", "Voice", None, voice_rows, cx),
                cx,
            ))
            .children(controls)
            .child(settings_section(
                "settings-group-cross-sphere-jumps",
                "Other Workspace Controls",
                None,
                cross_sphere_rows,
                cx,
            ))
    }

    fn render_remote_hosts_panel(
        &self,
        hosts: Vec<RemoteHostEntry>,
        narrow: bool,
        offline: bool,
        non_loopback_ok: bool,
        live_removable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host_count = hosts.len();
        let max_chars = if narrow { 21 } else { 52 };
        let address = move |host: &RemoteHostEntry| {
            // The protocol has its own label. Keep both the host and port visible.
            let addr = host
                .address
                .split_once("://")
                .map_or(host.address.as_str(), |(_, addr)| addr);
            middle_truncate(addr, if narrow { 30 } else { max_chars })
        };
        if host_count == 0 {
            return div()
                .px(px(10.))
                .py_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No matching hosts")
                .into_any_element();
        }
        if host_count > 25 || (narrow && host_count > 5) {
            let font = f32::from(cx.theme().font_size);
            let row_height = if narrow {
                (font * 4.6).max(72.)
            } else {
                (font * 3.4).max(54.)
            };
            let list = uniform_list(
                "settings-remote-hosts-virtual",
                host_count,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let h = &hosts[ix];
                            let models = h
                                .detected_models
                                .map(|n| human_plural(n, "model", "models"))
                                .unwrap_or_else(|| "Unchecked".into());
                            let blocked = !h.is_loopback() && !non_loopback_ok;
                            let status = if blocked {
                                pick(offline, " · Offline", " · Blocked")
                            } else {
                                ""
                            };
                            let meta = format!("{} · {models}{status}", h.protocol.label());
                            let mut detail = format!("{}\n{}\n{meta}", h.name, h.address);
                            if blocked && !offline {
                                detail.push_str("\nChoose All modes in General to connect.");
                            }
                            let remove = live_removable.then(|| {
                                this.remove_host_btn(
                                    format!("host-vremove-{}", h.id),
                                    h.id.clone(),
                                    false,
                                    cx,
                                )
                            });
                            let id = ("remote-host-vrow", ix);
                            let row = if narrow {
                                v_flex()
                                    .id(id)
                                    .w_full()
                                    .min_w_0()
                                    .h(px(row_height))
                                    .justify_center()
                                    .px(px(10.))
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_semibold()
                                                    .text_sm()
                                                    .child(middle_truncate(&h.name, max_chars)),
                                            )
                                            .children(remove),
                                    )
                                    .child(quiet_value(address(h), cx).truncate())
                                    .child(quiet_value(meta, cx).truncate())
                            } else {
                                virtual_two_line_row(
                                    id,
                                    row_height,
                                    h.name.clone(),
                                    h.address.clone(),
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(quiet_value(meta, cx))
                                        .children(remove),
                                    cx,
                                )
                            };
                            row.tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(detail.clone())
                                    .build(w, cx)
                            })
                        })
                        .collect()
                }),
            );
            return RemoteHostList {
                row_height,
                list,
                host_count,
            }
            .into_any_element();
        }
        let rows: Vec<AnyElement> = hosts
            .iter()
            .map(|host| {
                let host_id = host.id.clone();
                let blocked = (!host.is_loopback() && !non_loopback_ok).then_some(pick(
                    offline,
                    "Unavailable during an offline session.",
                    "Choose All modes in General to connect to remote hosts.",
                ));
                let base = format!(
                    "{} · {}{}",
                    host.protocol.label(),
                    address(host),
                    host.detected_models
                        .map(|n| format!(" · {}", human_plural(n, "model", "models")))
                        .unwrap_or_default()
                );
                let subtitle = match blocked
                    .map(str::to_owned)
                    .or_else(|| host.status_note.clone())
                {
                    Some(note) => format!("{base} — {note}"),
                    None => base,
                };
                let detail = format!("{}\n{}", host.name, host.address);
                div()
                    .id(format!("host-info-{host_id}"))
                    .min_w_0()
                    .w_full()
                    .flex_shrink_0()
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    })
                    .child(row(
                        narrow,
                        middle_truncate(&host.name, max_chars),
                        &subtitle,
                        self.remove_host_btn(
                            format!("host-remove-{host_id}"),
                            host_id,
                            !live_removable,
                            cx,
                        ),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        group_rows("settings-group-remote-hosts", rows, cx).into_any_element()
    }

    fn open_remote_host_form(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |s| {
            s.host_proto_draft = RemoteHostProtocol::Https;
            s.d.host_form_error = None;
            s.clear_draft(SettingsInputField::RemoteHostAddr);
            s.clear_draft(SettingsInputField::RemoteHostName);
        });
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(ws) = owner.upgrade() else {
                return dialog;
            };
            ws.update(cx, |this, cx| {
                let ui = SettingsGlobal::ensure(&this.window_id, &this.service.db_path(), cx).0;
                let proto = ui.host_proto_draft;
                let inputs = ui.inputs.clone();
                let error =
                    ui.d.host_form_error
                        .clone()
                        .or_else(|| ui.d.save_error.clone());
                let owner = cx.weak_entity();
                let protocol = Button::new("host-protocol")
                    .small()
                    .ghost()
                    .label(proto.label())
                    .accessibility_label("Protocol")
                    .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
                    .dropdown_menu(move |menu, _, _| {
                        RemoteHostProtocol::ALL
                            .iter()
                            .copied()
                            .fold(menu, |menu, p| {
                                let owner = owner.clone();
                                menu.item(
                                    PopupMenuItem::new(p.label()).checked(p == proto).on_click(
                                        move |_, _, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.update_settings_ui(cx, |s| {
                                                    s.host_proto_draft = p;
                                                    s.d.host_form_error = None;
                                                })
                                            });
                                        },
                                    ),
                                )
                            })
                    });
                let field = |title: &'static str, ctrl: AnyElement| {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .px(px(10.))
                        .py(px(7.))
                        .gap(px(6.))
                        .justify_between()
                        .child(div().flex_shrink_0().text_size(px(13.)).child(title))
                        .child(ctrl)
                        .into_any_element()
                };
                let rows = [
                    field(
                        "Label",
                        this.native_input(
                            SettingsInputField::RemoteHostName,
                            inputs.as_ref(),
                            true,
                            cx,
                        ),
                    ),
                    field("Protocol", protocol.into_any_element()),
                    field(
                        "Address",
                        this.native_input(
                            SettingsInputField::RemoteHostAddr,
                            inputs.as_ref(),
                            true,
                            cx,
                        ),
                    ),
                ];
                let save = this
                    .action_btn(
                        "settings-host-add-btn",
                        "Add Host",
                        BtnStyle::Primary,
                        !this.primary_settings_action_allowed(cx),
                        |this, w, cx| {
                            if this.submit_settings_field(SettingsInputField::RemoteHostAddr, cx) {
                                w.close_dialog(cx);
                            }
                        },
                        cx,
                    )
                    .small();
                dialog
                    .entrance(gpui_kit::component::dialog::DialogEntrance::None)
                    .title("Add Remote Host")
                    // The address field closes the dialog only after a successful save.
                    .on_ok(|_, _, _| false)
                    .centered()
                    .close_button(false)
                    .w(px(440.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                "Connect to a Mac Studio, Linux GPU box, or SSH-tunneled server.",
                            ),
                    )
                    .child(group_rows("settings-group-add-host", rows, cx))
                    .when_some(error, |d, msg| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(cx.theme().danger)
                                .child(msg),
                        )
                    })
                    .footer(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("settings-host-cancel")
                                    .small()
                                    .label("Cancel")
                                    .on_click(|_, w, cx| w.close_dialog(cx)),
                            )
                            .child(save),
                    )
            })
        });
    }

    pub(super) fn render_tab_remote_hosts(
        &self,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let mode = self.break_ui_mode(cx);
        let (ui, prefs) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        let sections = ui.d.sections.clone();
        let mut hosts = effective_remote_hosts(mode, &prefs.remote_hosts);
        let empty = hosts.is_empty();
        let inputs = ui.inputs.clone();
        let filter = hosts.len() > 5;
        if filter {
            let query = ui
                .draft(SettingsInputField::RemoteHostFilter)
                .trim()
                .to_lowercase();
            if !query.is_empty() {
                hosts.retain(|h| {
                    h.name.to_lowercase().contains(&query)
                        || h.address.to_lowercase().contains(&query)
                });
            }
        }
        let editable = mode == BreakUiMode::Normal && !sess.locked;
        let local_only =
            sess.offline_session_enforced || sess.security_profile != SecurityProfile::PrivateCloud;
        let add = self
            .action_btn(
                "settings-add-remote-host",
                "Add Remote Host…",
                BtnStyle::Primary,
                !editable,
                |this, w, cx| this.open_remote_host_form(w, cx),
                cx,
            )
            .small();
        let hosts_panel = if empty {
            group_rows("settings-group-remote-hosts",[
                v_flex().w_full().min_w_0().items_center().gap(px(8.)).px(px(16.)).pt(px(30.)).pb(px(24.))
                    .child(lucide_icon(LucideIcon::Globe,38.).text_color(cx.theme().muted_foreground))
                    .child(div().text_size(px(13.)).font_semibold().child("No Remote Hosts"))
                    .child(div().text_size(px(12.)).line_height(px(15.)).text_center().max_w(px(340.))
                        .text_color(cx.theme().muted_foreground)
                        .child("Add a Cloak, Ollama, or OpenAI-compatible HTTP, HTTPS, or SSH-tunneled host to share models across machines."))
                    .into_any_element(),
                h_flex().w_full().justify_end().px(px(10.)).py(px(8.)).child(add).into_any_element(),
            ],cx).into_any_element()
        } else {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .when(filter, |panel| {
                    panel.child(h_flex().w_full().child(self.native_input(
                        SettingsInputField::RemoteHostFilter,
                        inputs.as_ref(),
                        true,
                        cx,
                    )))
                })
                .child(self.render_remote_hosts_panel(
                    hosts,
                    // A visible sidebar and the two pane insets also consume horizontal space.
                    narrow
                        || window.viewport_size().width - px(214. + 40.)
                            < cx.theme().font_size * 30.,
                    sess.offline_session_enforced,
                    !local_only,
                    editable,
                    cx,
                ))
                .child(h_flex().w_full().justify_end().child(add))
                .into_any_element()
        };
        let muted = cx.theme().muted_foreground;
        let device = |icon, title: &'static str, button: Button| {
            v_flex()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .py(px(16.))
                .when(!narrow, |d| d.flex_1())
                .child(lucide_icon(icon, 36.).text_color(muted))
                .child(div().text_size(px(12.)).font_medium().child(title))
                .child(button)
        };
        let mobile = self.action_btn(
            "settings-remote-pair",
            "Pair / Install…",
            BtnStyle::Default,
            !editable,
            |this, w, cx| {
                this.navigate_with_return(
                    "Settings",
                    CloakDestination::Settings {
                        sub: SettingsSubRoute::RemoteHosts,
                    },
                    CloakDestination::Regents {
                        sub: RegentsSubRoute::Companion,
                        item_id: None,
                    },
                    w,
                    cx,
                );
            },
            cx,
        );
        let guide = self.action_btn(
            "settings-remote-install-guide",
            "Installation Guide",
            BtnStyle::Default,
            !editable,
            |this, w, cx| {
                let offline = this.session.read(cx).offline_session_enforced;
                let _ = this.open_shared_external_browser_confirm(
                    ExternalConfirmOrigin::Settings,
                    "https://cloak.regents.sh/download",
                    offline,
                    w,
                    cx,
                );
            },
            cx,
        );
        settings_pane("settings-pane-remote-hosts")
            .child(sections.mark(SettingsAnchor::RemoteHosts, hosts_panel, cx))
            .child(settings_section(
                "settings-group-other-devices",
                "Install Cloak on Other Devices",
                None,
                [h_flex()
                    .w_full()
                    .min_w_0()
                    .when(narrow, |d| d.flex_col())
                    .child(device(
                        LucideIcon::Smartphone,
                        "Use on iOS & Android",
                        mobile,
                    ))
                    .child(device(LucideIcon::Monitor, "Set up another machine", guide))
                    .into_any_element()],
                cx,
            ))
    }

    pub(super) fn render_tab_shortcuts(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        let sections = st.d.sections.clone();
        let shortcuts = prefs.shortcuts.clone();
        let recording = st.d.recording_shortcut_id.clone();
        let error = st.d.shortcut_error.clone();
        let recorder_focus = st.focus_handle.clone();
        let fill = cx.theme().foreground.opacity(0.08);
        let muted = cx.theme().muted_foreground;
        let disabled = self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host();
        let mut global = Vec::new();
        let mut app = Vec::new();
        let mac = cfg!(target_os = "macos");
        let keycap = |label: String| {
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .bg(fill)
                .text_color(muted)
                .text_size(px(11.))
                .line_height(px(13.))
                .font_medium()
                .child(label)
        };
        let binding = |title: &'static str, apple: &str, other: &str| {
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .px(px(10.))
                .py(px(10.))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(13.))
                        .line_height(px(16.))
                        .child(title),
                )
                .child(keycap(pick(mac, apple, other).to_owned()).flex_shrink_0())
                .into_any_element()
        };
        app.push(binding("New Private Chat", "⌘N", "Ctrl+N"));
        app.push(binding(
            "Switch Chat Mode (Local / NEAR / Cloud / Anon)",
            "⌘1–4",
            "Ctrl+1–4",
        ));
        app.push(binding(
            "Switch Workspaces (Chat → Regents)",
            "⌘⌥1–7",
            "Ctrl+Alt+1–7",
        ));
        app.push(binding("Toggle Chat Sidebar", "⌘⌥S", "Ctrl+Alt+S"));
        for action in ["quick_bar", "command_wheel", "pop_out_chat"] {
            let shortcut = shortcuts.iter().find(|s| s.action_id == action);
            let (id, title, note) = match action {
                "quick_bar" => (
                    "quick_bar",
                    "Quick Bar",
                    "Summon Cloak over any app for offline answers and opt-in clipboard actions.",
                ),
                "command_wheel" => (
                    "command_wheel",
                    "Radial Command Wheel",
                    "Hold or tap to open a workspace or switch privacy modes.",
                ),
                "pop_out_chat" => (
                    "pop_out_chat",
                    "Pop Out / Dock Conversation",
                    "Move the active conversation into a floating window or return it to Chat.",
                ),
                _ => continue,
            };
            let active = recording.as_deref() == Some(id);
            let focus = recorder_focus.clone();
            let record = self
                .action_btn(
                    format!("shortcut-rec-{id}"),
                    if active {
                        "Press keys…".to_owned()
                    } else {
                        shortcut
                            .map(|s| s.display_keys.clone())
                            .unwrap_or_else(|| "Record Shortcut".into())
                    },
                    BtnStyle::Default,
                    disabled,
                    move |this, w, cx| {
                        this.update_settings_ui(cx, |s| {
                            s.d.recording_shortcut_id = (!active).then(|| id.to_owned());
                            s.d.shortcut_error = None;
                        });
                        w.focus(&focus, cx);
                    },
                    cx,
                )
                .accessibility_label(format!("Record Shortcut for {title}"))
                .when(active, |btn| {
                    btn.on_mouse_down_out(
                        cx.listener(|ws, _, _, cx| ws.cancel_shortcut_recording(cx)),
                    )
                })
                .tooltip(if active {
                    "Press a shortcut or Esc to cancel"
                } else {
                    "Record Shortcut"
                });
            if id == "pop_out_chat" {
                app.push(info_row(id, title, note, record, cx));
            } else {
                let open = self
                    .action_btn(
                        format!("shortcut-open-{id}"),
                        "Open",
                        BtnStyle::Default,
                        disabled || recording.is_some(),
                        move |this, w, cx| {
                            this.in_workspace(w, cx, move |ws, w, cx| {
                                ws.dispatch_shortcut_action(id, w, cx);
                            });
                        },
                        cx,
                    )
                    .accessibility_label(format!("Open {title}"));
                let controls = h_flex()
                    .gap(px(6.))
                    .when(narrow, |el| el.flex_wrap())
                    .items_center()
                    .child(record)
                    .when(mac && id == "quick_bar" && shortcut.is_some(), |el| {
                        el.child(
                            Button::new("shortcut-clear-quick_bar")
                                .ghost()
                                .xsmall()
                                .p_0()
                                .disabled(disabled || recording.is_some())
                                .accessibility_label("Clear Shortcut")
                                .tooltip("Clear Shortcut")
                                .child(lucide_icon(LucideIcon::CircleX, 13.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_settings_both(cx, |ui, prefs| {
                                        prefs.shortcuts.retain(|s| s.action_id != "quick_bar");
                                        ui.d.shortcut_error = None;
                                        ((), true)
                                    });
                                })),
                        )
                    })
                    .child(open);
                let mut controls = v_flex().min_w_0().items_end().gap(px(6.)).child(controls);
                if mac && id == "quick_bar" && shortcut.is_none() {
                    let choices = [
                        (
                            "shortcut-use-option-space",
                            "Use ⌥Space",
                            vec!["alt".into()],
                            "space",
                        ),
                        (
                            "shortcut-use-cmd-shift-k",
                            "Use ⌘⇧K",
                            vec!["cmd".into(), "shift".into()],
                            "k",
                        ),
                    ]
                    .map(|(btn, label, mods, key)| {
                        self.action_btn(
                            btn,
                            label,
                            BtnStyle::Default,
                            disabled || recording.is_some(),
                            move |ws, _, cx| {
                                ws.update_settings_both(cx, |ui, prefs| {
                                    let changed = ui.assign_shortcut(
                                        prefs,
                                        "quick_bar",
                                        mods.clone(),
                                        key.into(),
                                    );
                                    ((), changed)
                                })
                            },
                            cx,
                        )
                    });
                    controls = controls.child(h_flex().flex_wrap().gap(px(6.)).children(choices));
                }
                global.push(info_row(id, title, note, controls, cx));
            }
        }
        app.push(binding("Voice Dictation", "⌘⇧D", "Ctrl+Shift+D"));
        app.push(binding("Back / Forward", "⌘[ / ⌘]", "Ctrl+[ / Ctrl+]"));
        app.push(binding("Open Settings", "⌘,", "Ctrl+,"));
        settings_pane("settings-pane-shortcuts")
            .when_some(error, |el, msg| el.child(banner(NoticeTone::SecurityOrange, "Shortcut Refused", msg, cx)))
            .child(sections.mark(SettingsAnchor::Shortcuts,
                settings_section("settings-group-global-shortcuts", "Global Shortcuts", None, global, cx), cx))
            .child(settings_section("settings-group-app-shortcuts","App & Chat Shortcuts",None,app,cx))
            .when(mac, |el|el.child(settings_section("settings-group-services","macOS Integration",None,[
                info_row("settings-services","Services & Apple Shortcuts","View the Services and keyboard shortcuts installed on this Mac.",
                    self.action_btn("settings-keyboard-shortcuts","Keyboard Shortcuts…",BtnStyle::Default,disabled,|_,_,cx|{
                        cx.open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension");
                    },cx),cx)
            ],cx)))
            .child(group_rows("settings-group-guide-shortcuts",[
                binding("Open Cloak Guide","F1","F1"),
                binding("Close Review or Help","Esc","Esc"),
            ],cx))
    }

    pub(super) fn send_test_alert(&self, expiry: bool, cx: &mut Context<Self>) {
        if !self.primary_settings_action_allowed(cx) || self.service.has_external_readonly_host() {
            return;
        }
        let (id, category, title, body) = if expiry {
            (
                "sh.regents.cloak.expiry.test",
                "security",
                "Test expiry alert",
                "This is a test. No proofs have changed.",
            )
        } else {
            (
                "sh.regents.cloak.test",
                "general",
                "Cloak",
                "Notifications are active on this device.",
            )
        };
        let allowed = self.settings_notification_allowed(category, !expiry, cx);
        let task = self.spawn_redacted_os_notification(id, category, title, body, !expiry, cx);
        let note = if expiry {
            build_redacted_notification(id, category, title, body, task.is_none())
        } else {
            let (_, prefs) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
            let detail = format!("Alerts are configured on {}.", prefs.device_label);
            build_redacted_notification(
                id,
                category,
                "Cloak Notifications Active",
                &detail,
                task.is_none(),
            )
        };
        self.host_readonly.update(cx, |h, cx| {
            h.last_notification = Some(note);
            cx.notify();
        });
        let mut seq = 0;
        let message = if !allowed {
            "Notifications are off for this category. Check notification settings."
        } else if task.is_none() {
            "This mode does not send system notifications."
        } else {
            "Sending test notification…"
        };
        self.update_settings_ui(cx, |s| {
            s.d.test_notif_seq = s.d.test_notif_seq.saturating_add(1);
            seq = s.d.test_notif_seq;
            s.d.last_notification_test = Some((category, message.into()));
        });
        if let Some(task) = task {
            cx.spawn(async move |weak, cx| {
                let result = task.await;
                let _ = weak.update(cx, |this, cx| {
                    if SettingsGlobal::test_notif_seq(&this.window_id, cx) == Some(seq)
                        && this.service.snapshot().is_ok_and(|s| !s.locked)
                    {
                        let message = match result {
                            Ok(()) => "Sent the test notification to the system.".into(),
                            Err(_) => {
                                "Couldn’t send the test. Check notification permissions.".into()
                            }
                        };
                        this.update_settings_ui(cx, |s| {
                            s.d.last_notification_test = Some((category, message))
                        });
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn render_tab_notifications(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let db_path = self.service.db_path();
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &db_path, cx);
        let sections = st.d.sections.clone();
        let last_test =
            st.d.last_notification_test
                .clone()
                .and_then(|(k, text)| (k == "general").then_some(text));
        let prefs = prefs.clone();
        let enabled = prefs.allow_notifications;

        let disabled = self.is_any_break_ui_active(cx);
        let cat_rows = self.toggle_rows(NOTIF_CATEGORIES, &prefs, !enabled || disabled, cx);
        let test_button = self.action_btn(
            "notif-send-test",
            "Send Test Notification",
            BtnStyle::Default,
            !enabled
                || self.session.read(cx).locked
                || disabled
                || self.service.has_external_readonly_host(),
            |this, _, cx| this.send_test_alert(false, cx),
            cx,
        );
        settings_pane("settings-pane-notifications")
            .child(sections.mark(
                SettingsAnchor::Notifications,
                settings_section(
                    "settings-group-notif-master",
                    "General",
                    None,
                    [
                        info_row(
                            "notif-master",
                            "Allow Notifications",
                            "Master switch for all Cloak desktop banners.",
                            self.pref_switch(
                                "notif-master",
                                enabled,
                                disabled,
                                "Allow notifications",
                                |p, v| p.allow_notifications = v,
                                cx,
                            ),
                            cx,
                        ),
                        info_row(
                            "notif-sound",
                            "Play notification sound",
                            "Use the system alert chime when Cloak delivers a banner.",
                            self.pref_switch(
                                "notif-sound",
                                prefs.play_notification_sound,
                                !enabled || disabled,
                                "Play notification sound",
                                |p, v| p.play_notification_sound = v,
                                cx,
                            ),
                            cx,
                        ),
                    ],
                    cx,
                ),
                cx,
            ))
            .child(settings_section(
                "settings-group-notif-cats",
                "Categories",
                None,
                cat_rows,
                cx,
            ))
            .child(group_rows(
                "settings-group-notif-test",
                [h_flex()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .justify_end()
                    .when_some(last_test, |row, status| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(status),
                        )
                    })
                    .child(test_button)
                    .into_any_element()],
                cx,
            ))
    }

    fn remove_host_btn(
        &self,
        btn_id: String,
        host_id: String,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        self.action_btn(
            btn_id,
            "Remove",
            BtnStyle::Ghost,
            disabled,
            move |this, _, cx| {
                let id = host_id.clone();
                this.update_settings_prefs(cx, |p| p.remote_hosts.retain(|h| h.id != id));
            },
            cx,
        )
    }
}

fn profile_summary(profile: SecurityProfile, offline: bool) -> &'static str {
    if offline {
        return "Offline Session blocks network connections until you turn it off.";
    }
    match profile {
        SecurityProfile::LocalOnly => {
            "Use models on this device. Cloud services and external downloads are off."
        }
        SecurityProfile::AnonCloud => {
            "Use local models and anonymous cloud services over Tor. Direct updates are paused."
        }
        SecurityProfile::PrivateCloud => {
            "Every mode. Each cloud provider keeps its own protections and payment."
        }
    }
}
