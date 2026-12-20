//! Primary Settings tabs (1–6): General, Remote Hosts, Shortcuts, Notifications
//! (Interface and Themes live in `appearance.rs`).

use super::SettingsAnchor;
use super::engine::{
    PageBuilder, ToggleSpec, bar0, col0, dialog_frame, empty_card, flex_row, group_rows, info_btn,
    label_row, muted, resp_row,
};
use super::schema::{
    AsyncSlot, ExternalConfirmOrigin, RemoteHostEntry, RemoteHostProtocol, SettingsGlobal,
    SettingsInputField, effective_remote_hosts, profile_wire_str,
};
use crate::updater::{
    RELEASES_PAGE_URL, UpdateChannel, UpdaterState, cancel_active_update, current_bundle_identity,
    set_updater_channel, updater_snapshot,
};
use crate::workspace::{WorkspaceWindow, is_headless_cli_probe, native_tray_status};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::voice::VoicePackState;
use cloak_desktop_service::{LifecycleEvent, TrayMenuAction, build_redacted_notification};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    RegentsSubRoute, SettingsSubRoute, WorkSubRoute,
};
use cloak_platform::{
    GlobalHotkeyScope, LoginItem, PlatformCapabilities, TrayStatus, evaluate_signed_updater_gate,
};
use cloak_ui_kit::{
    BreakUiMode, LucideIcon, NoticeTone, banner, format_bytes, human_plural, lucide_icon,
    middle_truncate, notice_banner, pick, quiet_value, row_wrap, settings_group, squircle_icon,
    v_choice, vlist_row,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::OnceLock;
use wallet_clear_sign_core::DisplayLocale;

pub(crate) struct CrossSphereSearchEntry {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub sphere_label: &'static str,
    pub squircle: (LucideIcon, u32, u32),
    pub pinned_in_general: bool,
    pub destination: fn() -> CloakDestination,
}

const CROSS_ROWS: &[&str] = &[
    "cross-local-swarm|Local · Swarm|Offline witnessed model catalog, 8x HTTPS vs confined P2P, and cache export|Local|swarm|1",
    "cross-local-models|Local · Models|Install, verify, and run on-device GGUF and MLX models privately|Local|models|0",
    "cross-local-voice|Local · Voice & Dictation|On-device Supertonic 3 read-aloud and private dictation controls|Local|voice|0",
    "cross-cloud-zkapi|Cloud · Anon Inference|Unlinkable one-time tickets over Tor via Sealed VM|Cloud AI|zkapi|1",
    "cross-cloud-near|Cloud · NEAR AI|Whole-body E2EE with hardware TDX/GPU attestation and signed receipts|Cloud AI|near|1",
    "cross-cloud-phala|Cloud · Phala|Encrypted GPU TEE inference with hardware attestation|Cloud AI|phala|0",
    "cross-cloud-venice|Cloud · Venice|Zero-retention private inference with API key or credits|Cloud AI|venice|0",
    "cross-cloud-boundless|Cloud · Boundless|Per-call Tempo MPP inference over Tor with zero account signup|Cloud AI|boundless|0",
    "cross-private-ppv2|Private Funds · Privacy Pools v2|Shielded deposits and relayed withdrawals over isolated Tor|Private Funds|ppv2|1",
    "cross-private-railgun|Private Funds · RAILGUN|0zk shielded transfers with self-linkability checks over Tor|Private Funds|railgun|0",
    "cross-private-zcash|Private Funds · Zcash|Orchard shielded ZEC with dedicated 24-word local recovery seed|Private Funds|zcash|0",
    "cross-private-pqai|Private Funds · PQAI Ethereum|Post-quantum hegota-devnet-0 and EIP-8182 preview rail|Private Funds|pqai|0",
    "cross-work-taskmarket|Work · Taskmarket & Idle Compute|Confined work tabs, bounties, and compute scheduling|Work|taskmarket|1",
    "cross-work-darkbloom|Work · Darkbloom|Idle compute provider scheduling and local payout controls|Work|darkbloom|0",
    "cross-work-yukon|Work · Yukon|Local benchmark evaluation runs and trace export|Work|yukon|0",
    concat!(
        "cross-apps-firewall|Apps · Firewall & Secret Rules|",
        "Per-app routing, secret masking rules, and Agent Home permissions|Connected Apps|firewall|0"
    ),
];

fn cross_meta(key: &str) -> ((LucideIcon, u32, u32), fn() -> CloakDestination) {
    use CloakDestination as D;
    use LucideIcon as I;
    match key {
        "swarm" => ((I::GitBranch, 0x34C759, 0x30B0C7), || D::Local {
            sub: LocalSubRoute::Swarm,
        }),
        "models" => ((I::Cpu, 0x34C759, 0x248A3D), || D::Local {
            sub: LocalSubRoute::Models,
        }),
        "voice" => ((I::AudioWaveform, 0x007AFF, 0x30B0C7), || D::Local {
            sub: LocalSubRoute::Voice,
        }),
        "zkapi" => ((I::Cloud, 0xAF52DE, 0x5856D6), || D::Cloud {
            sub: CloudSubRoute::ZkApi,
        }),
        "near" => ((I::ShieldCheck, 0x007AFF, 0x5856D6), || D::Cloud {
            sub: CloudSubRoute::Near,
        }),
        "phala" => ((I::ShieldCheck, 0x34C759, 0x007AFF), || D::Cloud {
            sub: CloudSubRoute::Phala,
        }),
        "venice" => ((I::Cloud, 0xFF9500, 0xFF3B30), || D::Cloud {
            sub: CloudSubRoute::Venice,
        }),
        "boundless" => ((I::Sparkles, 0xAF52DE, 0x30B0C7), || D::Cloud {
            sub: CloudSubRoute::Boundless,
        }),
        "ppv2" => ((I::Shield, 0xFF9500, 0xFF6B00), || D::PrivateFunds {
            sub: PrivateFundsSubRoute::PrivacyPools,
        }),
        "railgun" => ((I::Shield, 0x5856D6, 0xAF52DE), || D::PrivateFunds {
            sub: PrivateFundsSubRoute::Railgun,
        }),
        "zcash" => ((I::ShieldCheck, 0xFF9500, 0xE67E00), || D::PrivateFunds {
            sub: PrivateFundsSubRoute::Zcash,
        }),
        "pqai" => ((I::Atom, 0x30B0C7, 0x007AFF), || D::PrivateFunds {
            sub: PrivateFundsSubRoute::PqaiEthereum,
        }),
        "taskmarket" => ((I::Briefcase, 0x007AFF, 0x32ADE6), || {
            D::work(WorkSubRoute::Taskmarket)
        }),
        "darkbloom" => ((I::Zap, 0xAF52DE, 0xFF2D55), || {
            D::work(WorkSubRoute::Darkbloom)
        }),
        "yukon" => ((I::Compass, 0x30B0C7, 0x34C759), || {
            D::work(WorkSubRoute::Yukon)
        }),
        _ => ((I::Cable, 0x70859E, 0x4D5C73), || D::Apps {
            sub: AppsSubRoute::AppsAndRules,
        }),
    }
}

pub(crate) fn cross_sphere_targets() -> &'static [CrossSphereSearchEntry] {
    static TARGETS: OnceLock<Vec<CrossSphereSearchEntry>> = OnceLock::new();
    TARGETS.get_or_init(|| {
        CROSS_ROWS
            .iter()
            .map(|raw| {
                let mut it = raw.split('|');
                let (id, title, subtitle, sphere_label, key, pin) = (
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap() == "1",
                );
                let (squircle, destination) = cross_meta(key);
                CrossSphereSearchEntry {
                    id,
                    title,
                    subtitle,
                    sphere_label,
                    squircle,
                    pinned_in_general: pin,
                    destination,
                }
            })
            .collect()
    })
}

const NOTIF_CATEGORIES: &[ToggleSpec] = &[
    ToggleSpec::new(
        "notif-cat-security",
        "Security & Firewall Alerts",
        "Clipboard scrubs, secret tripwires, and deposit expiry notices.",
        "Security and firewall alerts",
        |p| p.notify_security,
        |p, v| p.notify_security = v,
    ),
    ToggleSpec::new(
        "notif-cat-downloads",
        "Model Downloads",
        "Notify when an offline model or voice pack finishes verifying.",
        "Model downloads",
        |p| p.notify_downloads,
        |p, v| p.notify_downloads = v,
    ),
    ToggleSpec::new(
        "notif-cat-chat",
        "Background Chat Replies",
        "Notify when an answer finishes while Cloak is in the background.",
        "Background chat replies",
        |p| p.notify_chat_replies,
        |p, v| p.notify_chat_replies = v,
    ),
    ToggleSpec::new(
        "notif-cat-work",
        "Work & Taskmarket Updates",
        "Idle compute pauses, job approvals, and Taskmarket status changes.",
        "Work and Taskmarket updates",
        |p| p.notify_work,
        |p, v| p.notify_work = v,
    ),
];

const APP_SHORTCUT_TOP: &[(&str, &str, &str)] = &[
    ("New Private Chat", "⌘N", "Ctrl+N"),
    (
        "Switch Chat Mode (Local / NEAR / Cloud / Anon)",
        "⌘1–4",
        "Ctrl+1–4",
    ),
    (
        "Switch Workspaces (Chat → Regents)",
        "⌘⌥1–7",
        "Ctrl+Alt+1–7",
    ),
    ("Toggle Chat Sidebar", "⌘⌥S", "Ctrl+Alt+S"),
];

const APP_SHORTCUT_BOTTOM: &[(&str, &str, &str)] = &[
    ("Voice Dictation", "⌘⇧D", "Ctrl+Shift+D"),
    ("Back / Forward", "⌘[ / ⌘]", "Ctrl+[ / Ctrl+]"),
    ("Open Settings", "⌘,", "Ctrl+,"),
];

const RECORDABLE_SHORTCUTS: &[(&str, &str, &str)] = &[
    (
        "quick_bar",
        "Quick Bar",
        "Summon Cloak over any app for offline answers and opt-in clipboard actions.",
    ),
    (
        "command_wheel",
        "Radial Command Wheel",
        "Hold or tap to open a workspace or switch privacy modes.",
    ),
    (
        "pop_out_chat",
        "Pop Out / Dock Conversation",
        "Move the active conversation into a floating window or return it to Chat.",
    ),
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
        let rows = (f32::from(window.viewport_size().height) / 3. / self.row_height)
            .floor()
            .clamp(1., self.host_count.min(6) as f32);
        settings_group("settings-group-remote-hosts", cx)
            .flex_shrink_0()
            .child(self.list.track_scroll(list).h(px(rows * self.row_height)))
            .vertical_scrollbar(&scroll)
            .on_scroll(move |ev, w, cx| {
                let dy = ev.delta.pixel_delta(w.line_height()).y;
                if (dy < px(0.) && top < scroll.max_offset().y) || (dy > px(0.) && top > px(0.)) {
                    cx.stop_propagation();
                }
            })
    }
}

impl WorkspaceWindow {
    fn build_updater_sec(
        &self,
        p: &mut PageBuilder<'_, '_>,
        eff: SecurityProfile,
        profile_name: &str,
        auto_check: bool,
        dis: bool,
    ) {
        enum Act {
            None,
            Check,
            Cancel(&'static str),
            Pair(Box<(Button, Button)>),
        }
        let sess = self.session.read(p.cx).clone();
        let gate = evaluate_signed_updater_gate(
            profile_wire_str(eff),
            sess.offline_session_enforced,
            auto_check,
        );
        let id = current_bundle_identity(p.cx);
        let snap = updater_snapshot(p.cx);
        let blocked =
            !gate.check_allowed || dis || self.service.is_fixture_mode() || is_headless_cli_probe();
        let (ch, manual) = (snap.channel, cfg!(target_os = "linux"));
        let (title, line, act): (String, String, Act) = match &snap.state {
            _ if manual => (
                "Cloak Updates".into(),
                "Install Linux updates manually.".into(),
                Act::None,
            ),
            UpdaterState::Idle => {
                let (t, d) = if sess.offline_session_enforced {
                    (
                        "Updates paused under Offline session".into(),
                        "End Strict Offline Session to check over HTTPS.",
                    )
                } else if !gate.check_allowed {
                    (
                        format!("Updates paused under {profile_name}"),
                        "Switch Connections to All modes to check over HTTPS.",
                    )
                } else if self.service.is_fixture_mode() || is_headless_cli_probe() {
                    (
                        "Cloak Updates".into(),
                        "Update checks are disabled in this preview.",
                    )
                } else {
                    ("Cloak Updates".into(), "")
                };
                (t, d.into(), Act::Check)
            }
            UpdaterState::Checking => (
                "Checking for updates…".into(),
                String::new(),
                Act::Cancel("Update check cancelled."),
            ),
            UpdaterState::UpToDate { latest, .. } => (
                "Cloak is up to date".into(),
                format!("Latest {} release · {latest}", ch.label()),
                Act::Check,
            ),
            UpdaterState::UpdateAvailable(rel) => {
                let (rel_dl, url) = (
                    rel.clone(),
                    rel.notes_url
                        .clone()
                        .unwrap_or_else(|| RELEASES_PAGE_URL.to_owned()),
                );
                let sz = rel
                    .expected_bytes
                    .map(|n| format!(" · {}", format_bytes(n)))
                    .unwrap_or_default();
                let dl = p
                    .btn(
                        "updater-download-verify",
                        "Download & Verify",
                        blocked,
                        move |t, _, cx| {
                            t.trigger_update_download_and_verify(rel_dl.clone(), cx);
                        },
                    )
                    .primary();
                let notes = p
                    .btn(
                        "updater-release-notes",
                        "Release Notes",
                        dis,
                        move |t, w, cx| {
                            let off = t.session.read(cx).offline_session_enforced;
                            let _ = t.open_shared_external_browser_confirm(
                                ExternalConfirmOrigin::Settings,
                                &url,
                                off,
                                w,
                                cx,
                            );
                        },
                    )
                    .ghost();
                (
                    format!("Cloak {} is available", rel.display_version()),
                    format!("{} update ready{sz}", ch.label()),
                    Act::Pair(Box::new((dl, notes))),
                )
            }
            UpdaterState::Downloading {
                release,
                bytes_done,
                total_bytes,
            } => {
                let prog = if *total_bytes > 0 {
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
                    "Downloading update…".into(),
                    prog,
                    Act::Cancel("Update download cancelled."),
                )
            }
            UpdaterState::Verifying { release } => (
                "Verifying update…".into(),
                format!(
                    "Verifying signature & SHA-256 for v{}…",
                    release.display_version()
                ),
                Act::Cancel("Update verification cancelled."),
            ),
            UpdaterState::Verified {
                release,
                path,
                sha256,
            } => {
                let pfx: String = sha256.chars().take(12).collect();
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("installer");
                let lbl = pick(
                    id.is_dev,
                    "Show Verified Installer Path",
                    "Install / Open Verified Installer",
                );
                let inst = p
                    .btn(
                        "updater-install-verified",
                        lbl,
                        dis || self.service.is_fixture_mode(),
                        |t, _, cx| t.install_verified_update(cx),
                    )
                    .primary();
                let again = p
                    .btn("updater-check-again", "Check Again", blocked, |t, _, cx| {
                        t.trigger_live_update_check(cx)
                    })
                    .ghost();
                (
                    "Update verified".into(),
                    format!(
                        "Verified v{} (sha256:{pfx}…) · staged as {fname}",
                        release.display_version()
                    ),
                    Act::Pair(Box::new((inst, again))),
                )
            }
            UpdaterState::Error(msg) => ("Update failed".into(), msg.clone(), Act::Check),
        };
        let ctrls = match act {
            Act::None => row_wrap(),
            Act::Check => row_wrap().gap_1().child(p.btn(
                "updater-check-now",
                "Check Now",
                blocked,
                |t, _, cx| t.trigger_live_update_check(cx),
            )),
            Act::Cancel(msg) => row_wrap().gap_1().child(
                p.act("updater-cancel", "Cancel", move |t, _, cx| {
                    cancel_active_update(Some(msg.into()), cx);
                    t.sync_native_tray_state(cx);
                    cx.notify();
                })
                .ghost(),
            ),
            Act::Pair(pair) => row_wrap().gap_1().child(pair.0).child(pair.1),
        };
        let summary = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .font_semibold()
                    .child(title),
            )
            .child(
                muted(10., format!("Installed: {}", id.display_version()), p.cx)
                    .line_height(px(13.)),
            )
            .when(!line.is_empty(), |el| {
                el.child(muted(10., line.clone(), p.cx).line_height(px(13.)))
            });
        p.push(
            bar0()
                .px(px(10.))
                .py(px(12.))
                .gap(px(10.))
                .flex_wrap()
                .child(squircle_icon(LucideIcon::Download, 0x8295a9, 0x415169, 38.))
                .child(summary)
                .when(!manual, |r| r.child(ctrls)),
        );
        let gh_lbl = pick(manual, "View GitHub Releases", RELEASES_PAGE_URL);
        let gh_inner = bar0()
            .gap_2()
            .text_color(p.cx.theme().link)
            .child(lucide_icon(LucideIcon::ExternalLink, 12.))
            .child(div().min_w_0().truncate().text_size(px(10.)).child(gh_lbl));
        let gh_btn = Button::new("settings-release-page")
            .ghost()
            .w_full()
            .h_auto()
            .px(px(10.))
            .py(px(8.))
            .accessibility_label("Cloak releases on GitHub")
            .on_click(p.cx.listener(|t, _, w, cx| {
                let off = t.session.read(cx).offline_session_enforced;
                let _ = t.open_shared_external_browser_confirm(
                    ExternalConfirmOrigin::Settings,
                    RELEASES_PAGE_URL,
                    off,
                    w,
                    cx,
                );
            }))
            .child(gh_inner);
        p.push(gh_btn);
        if !manual {
            let stable = ch == UpdateChannel::Stable;
            let help = pick(
                stable,
                "Checks the public release feed. Switching back to Stable keeps your installed \
                 version until a newer public update is available.",
                "Checks a separate feed for beta releases. You can switch back to Stable at any time.",
            );
            let menu = self.dropdown(
                ("settings-update-channel", "Update Channel"),
                vec![
                    (UpdateChannel::Stable.label(), UpdateChannel::Stable),
                    (UpdateChannel::Beta.label(), UpdateChannel::Beta),
                ],
                (ch, dis || snap.state.is_busy(), true),
                |t, next, cx| {
                    if t.primary_settings_action_allowed(cx)
                        && !updater_snapshot(cx).state.is_busy()
                    {
                        set_updater_channel(next, cx);
                        t.sync_native_tray_state(cx);
                        cx.notify();
                    }
                },
                p.cx,
            );
            let sub = muted(
                10.,
                pick(
                    stable,
                    "Releases for everyone.",
                    "Early access to upcoming releases.",
                ),
                p.cx,
            );
            let ch_row = bar0()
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
                        .child(sub),
                )
                .child(menu)
                .child(info_btn("settings-channel", "Update Channels", help, p.cx));
            p.push(ch_row);
            p.info_sw(
                "settings-auto-updates",
                "Check automatically",
                "Check for signed releases when the current connection allows it.",
                gate.auto_check_effective,
                !gate.check_allowed || dis,
                |p, v| p.auto_check_updates = v,
            );
            if let Some(notice) = snap.status_notice
                && notice != line
            {
                p.note("settings-updater-notice", notice, true);
            }
        }
    }

    fn build_desktop_controls(&self, p: &mut PageBuilder<'_, '_>, dis: bool) {
        let sess = self.session.read(p.cx).clone();
        let store = self.host_readonly.read(p.cx).clone();
        let door = self.service.door_gateway_snapshot();
        let caps = PlatformCapabilities::current();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let tray_note = match native_tray_status(p.cx) {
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
        let locale_btns = flex_row().children(
            [
                (DisplayLocale::EnUs, "settings-loc-en", "en-US (25.000001)"),
                (DisplayLocale::DeDe, "settings-loc-de", "de-DE (25,000001)"),
                (DisplayLocale::FrFr, "settings-loc-fr", "fr-FR (25,000001)"),
            ]
            .map(|(loc, id, lbl)| {
                v_choice(
                    id,
                    lbl,
                    sess.display_locale == loc,
                    move |t, cx| {
                        if t.primary_settings_action_allowed(cx) {
                            t.session.update(cx, |s, cx| {
                                s.display_locale = loc;
                                cx.notify();
                            });
                            cx.notify();
                        }
                    },
                    p.cx,
                )
                .disabled(dis)
            }),
        );
        let door_lbl = if door.running {
            "Pause Connected Apps"
        } else if door.paused {
            "Resume Connected Apps"
        } else {
            "Start CloakDoor"
        };
        let tray_sub = format!(
            "Tray: {} · {} pending · {} installed · {} bundled",
            store.tray.profile_label,
            human_plural(store.tray.pending_inbox_count, "proposal", "proposals"),
            human_plural(store.tray.installed_model_count, "model", "models"),
            human_plural(store.tray.installed_pack_count, "pack", "packs"),
        );
        let tray_bar = row_wrap()
            .gap_1()
            .child(
                p.btn(
                    "tray-action-toggle-pause",
                    pick(sess.apps_paused, "Resume Apps", "Pause Apps"),
                    dis,
                    |t, w, cx| t.execute_tray_action(TrayMenuAction::TogglePause, w, cx),
                )
                .ghost(),
            )
            .child(
                p.btn(
                    "tray-action-check-updates",
                    "Check for Updates",
                    dis,
                    |t, w, cx| t.execute_tray_action(TrayMenuAction::CheckUpdates, w, cx),
                )
                .ghost(),
            )
            .child(
                p.btn(
                    "deeplink-open-models",
                    "Open Local Models",
                    dis,
                    |t, w, cx| {
                        t.in_workspace(w, cx, |ws, w, cx| {
                            ws.apply_deep_link("cloak://local-models", w, cx);
                        });
                    },
                )
                .ghost(),
            );
        let sys_sub = format!(
            "OS {}/{} · Loopback localhost:{port} · Catalog rev {}",
            caps.os, caps.arch, store.host.catalog_revision
        );
        p.wide("Desktop shortcuts", &tray_sub, tray_bar);
        p.note("settings-tray-status", tray_note, true);
        p.row_qv("System", &sys_sub, "GPUI 1.0");
        if let Some(dl) = store.last_deep_link {
            p.note("settings-last-deeplink", dl, false);
        }
        if let Some(n) = store.last_notification {
            p.note(
                "settings-last-notification",
                format!("Notification [{}]: {} — {}", n.category, n.title, n.body),
                true,
            );
        }
        p.wide(
            "Display Locale (Presentation Only)",
            "Formats numbers for display without altering exact integer quantities.",
            locale_btns,
        );
        p.mark_last(SettingsAnchor::Locale);
        let off_btn = p.btn(
            "settings-toggle-offline",
            pick(
                sess.offline_session_enforced,
                "Disable Offline Session",
                "Enforce Offline Session",
            ),
            dis,
            |t, _, cx| {
                if !t.is_any_break_ui_active(cx) && !t.session.read(cx).locked {
                    let cur = t.session.read(cx).clone();
                    let next = !cur.offline_session_enforced;
                    let _ = t
                        .service
                        .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(next));
                    SettingsGlobal::on_posture_change(
                        profile_wire_str(cur.security_profile),
                        next,
                        cx,
                    );
                    t.refresh_all_stores(cx);
                    t.refresh_host_readonly_store(cx);
                    cx.notify();
                }
            },
        );
        p.row(
            "Offline Session",
            "Pauses all cloud routes, signed updates, CloakDoor, and remote hosts immediately.",
            off_btn,
        );
        p.mark_last(SettingsAnchor::OfflineSession);
        let sleep_btn = p
            .btn(
                "settings-sim-sleep",
                "Simulate Sleep / Hard Lock",
                dis,
                |t, _, cx| {
                    if t.primary_settings_action_allowed(cx) {
                        let _ = t
                            .service
                            .handle_lifecycle_event(LifecycleEvent::SystemSleep);
                        t.active_review = None;
                        SettingsGlobal::on_hard_lock(cx);
                        t.refresh_all_stores(cx);
                        cx.notify();
                    }
                },
            )
            .danger();
        let door_dis = dis || sess.offline_session_enforced || door.suspended;
        let door_bar = flex_row()
            .children(self.door_btns(
                ("settings-toggle-pause", door_lbl, false),
                "settings-door-restart",
                door_dis,
                p.cx,
            ))
            .child(sleep_btn);
        let door_sub = format!(
            "CloakDoor on localhost:{port} · {} · {} handled",
            door_gateway_short_status(&door),
            human_plural(door.requests_handled as usize, "request", "requests")
        );
        p.wide("Connected Apps Server", &door_sub, door_bar);
        if let Some(err) = door.last_error.as_ref().or(door.policy_error.as_ref()) {
            p.note(
                "settings-general-door-error",
                format!("CloakDoor error: {err}"),
                false,
            );
        } else if let Some(reason) = door.suspend_reason.as_ref() {
            p.note("settings-general-door-suspended", reason.clone(), true);
        }
    }

    pub(super) fn render_tab_general(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = self.settings_entry(cx);
        let (sections, prefs, inputs, login) = (
            st.d.sections.clone(),
            prefs.clone(),
            st.inputs.clone(),
            st.d.login_item,
        );
        let eff = if sess.offline_session_enforced {
            SecurityProfile::LocalOnly
        } else {
            sess.security_profile
        };
        let door = self.service.door_gateway_snapshot();
        let in_break = break_mode != BreakUiMode::Normal;
        let dis = sess.locked || in_break;
        let (prof_name, prof_note) = match eff {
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
                "Use local models, anonymous routes and account-linked cloud providers. \
                 Select a provider in Chat to see how it handles requests.",
            ),
        };
        let (can_cloud, all_modes) = (
            eff != SecurityProfile::LocalOnly,
            eff == SecurityProfile::PrivateCloud,
        );
        let tor_status = if !can_cloud {
            "Off"
        } else if door.cover_traffic.tor_available {
            "Connected"
        } else {
            "Stopped"
        };
        let level = self.service.settings_firewall();
        let notes = cloak_core::FirewallLevel::custom_highlights(&level).join(" · ");
        let voice = self.service.voice_snapshot();
        let can_dl = crate::spheres::local::direct_downloads_allowed(
            sess.security_profile,
            sess.offline_session_enforced,
        );
        let dl_active = matches!(voice.pack_state, VoicePackState::Downloading { .. });
        let embedded = matches!(self.settings_presentation, super::Presentation::Inline);
        let packs_col = self.render_runtime_packs_col(narrow, break_mode, cx);

        let mut p = self.page_builder(narrow, sections, cx);
        if embedded {
            p.sec("settings-extra-tools", "Desktop Controls");
            self.build_desktop_controls(&mut p, dis);
        }
        p.bare_at("settings-host-os-section", SettingsAnchor::Updates);
        self.build_updater_sec(&mut p, eff, prof_name, prefs.auto_check_updates, dis);
        p.standalone_at(SettingsAnchor::RuntimePacks, packs_col);

        p.sec_at(
            "settings-group-profile",
            "Connections",
            SettingsAnchor::Connections,
        );
        let prof_locked = door.paranoid.enabled || sess.offline_session_enforced || dis;
        let prof_btns =
            h_flex()
                .w_full()
                .rounded(px(8.))
                .p(px(2.))
                .bg(p.cx.theme().muted)
                .gap(px(3.))
                .flex_wrap()
                .children(
                    [
                        (
                            SecurityProfile::LocalOnly,
                            "settings-prof-local",
                            "Local only",
                        ),
                        (
                            SecurityProfile::AnonCloud,
                            "settings-prof-anon",
                            "Anon only",
                        ),
                        (
                            SecurityProfile::PrivateCloud,
                            "settings-prof-private",
                            "All modes",
                        ),
                    ]
                    .map(|(prof, id, lbl)| {
                        let sel = sess.security_profile == prof;
                        Button::new(id)
                            .xsmall()
                            .min_w(px(78.))
                            .flex_1()
                            .label(lbl)
                            .aria_selected(sel)
                            .when(!sel, |b| b.ghost())
                            .on_click(p.cx.listener(move |t, _, _, cx| {
                                t.set_security_profile_from_ui(prof, cx)
                            }))
                            .disabled(prof_locked)
                    }),
                );
        let sum = muted(
            12.,
            profile_summary(eff, sess.offline_session_enforced),
            p.cx,
        )
        .min_w_0()
        .line_height(px(16.));
        let ib = info_btn("settings-profile", prof_name, prof_note, p.cx);
        p.push(
            col0()
                .gap(px(10.))
                .p(px(10.))
                .child(prof_btns)
                .child(bar0().gap_1().child(sum).child(ib)),
        );
        if door.paranoid.enabled {
            let txt = pick(
                sess.offline_session_enforced,
                "Strict Offline Session is active — network connections stay off while Paranoid Mode is armed.",
                "Locked to Anon only (Tor) while Paranoid Mode is on.",
            );
            p.note("settings-paranoid-lock-note", txt, true);
        }
        let tip = if sess.locked {
            "Unlock Cloak to change Paranoid Mode"
        } else if in_break {
            "Disabled while BreakUI preview is active"
        } else if door.paranoid.enabled {
            "Turn off Paranoid Mode and restore previous posture"
        } else {
            "Use Anon only with Tor, cover traffic, and prompt rewriting"
        };
        let p_a11y = pick(
            sess.locked,
            "Unlock Cloak to change Paranoid Mode",
            "Paranoid Mode",
        );
        let p_sw = p
            .sw(
                "settings-paranoid-mode",
                door.paranoid.enabled,
                dis,
                p_a11y,
                |t, val, cx| {
                    if !t.session.read(cx).locked && !t.is_any_break_ui_active(cx) {
                        t.toggle_paranoid_mode_from_ui(val, cx);
                    }
                },
            )
            .tooltip(tip);
        let p_help = "Uses Anon only, Tor, cover traffic and prompt rewriting. Chats stay in memory until you turn it off.";
        p.info("settings-paranoid", "Paranoid Mode", p_help, p_sw);
        p.mark_last(SettingsAnchor::ParanoidMode);
        if door.paranoid.enabled {
            let detail = door
                .paranoid
                .status
                .missing_prerequisite
                .as_deref()
                .unwrap_or(&door.paranoid.status.reason);
            let txt = format!(
                "{} · Local model: {} · Tor SOCKS5: {} · Rewriter: {} · zkAPI: {} — {detail}",
                door.paranoid.status.pill_label,
                pick(door.paranoid.local_model_ready, "ready", "missing"),
                pick(door.paranoid.tor_ready, "connected", "not running"),
                pick(door.paranoid.rewriter_ready, "ready", "not installed"),
                pick(door.paranoid.zkapi_ready, "ready", "not connected"),
            );
            p.note("settings-paranoid-prereqs", txt, false);
        }

        p.bare_at("settings-group-tor", SettingsAnchor::Tor);
        let tor_btn = can_cloud.then(|| {
            p.btn(
                "settings-tor-server",
                pick(door.running, "Pause Server", "Start Server"),
                dis || door.suspended,
                |ws, _, cx| ws.toggle_connected_apps(cx),
            )
        });
        let tor_ctrl = h_flex()
            .gap_2()
            .items_center()
            .child(quiet_value(tor_status, p.cx))
            .children(tor_btn);
        p.info(
            "settings-tor",
            "Tor",
            "Connected means Cloak can reach the Tor proxy.",
            tor_ctrl,
        );
        let hint = pick(
            can_cloud,
            "Tor is managed together with the Connected Apps server.",
            "Turn on Anon only or All modes above to use Tor.",
        );
        p.note("settings-tor-hint", hint, true);

        p.sec_at(
            "settings-group-firewall",
            "Firewall",
            SettingsAnchor::Firewall,
        );
        let lv = quiet_value(cloak_core::FirewallLevel::detect(&level).title(), p.cx);
        p.info(
            "settings-firewall-level",
            "Firewall level",
            "Based on your current rules for secrets, personal details, traffic and spending.",
            lv,
        );
        let fw_btn = p.jump(
            "settings-jump-firewall",
            "Firewall Rules…",
            SettingsSubRoute::General,
            CloakDestination::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            dis,
        );
        p.row(
            if notes.is_empty() {
                "Firewall rules"
            } else {
                &notes
            },
            "Your local files and notes stay on this device.",
            fw_btn,
        );

        p.sec("settings-client-info", "Client Info");
        if break_mode == BreakUiMode::Normal {
            p.input_save(
                ("Label", None),
                SettingsInputField::DeviceLabel,
                inputs.as_ref(),
                ("settings-device-label-save", "Save", false),
            );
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
            let qv = quiet_value(preview, p.cx);
            p.row_opt(
                narrow,
                "Device Label",
                Some("Identifies this computer for companion pairing and diagnostics.".into()),
                qv,
            );
        }
        let rc = p.jump(
            "settings-remote-control-open",
            "Manage…",
            SettingsSubRoute::General,
            CloakDestination::regents(RegentsSubRoute::Companion),
            dis,
        );
        p.info(
            "settings-remote-control",
            "Remote Control",
            "Manage which devices can use Cloak through Regents Mobile.",
            rc,
        );

        p.sec("settings-regents-account", "Regents Account (Optional)");
        let acc_help = pick(
            all_modes,
            "Link this device to your Regents account or view linked devices. You can use Cloak without an account.",
            "To link an account, switch Connections to All modes.",
        );
        let acc_btn = p.jump(
            "settings-account-open",
            "Open Regents…",
            SettingsSubRoute::General,
            CloakDestination::regents(RegentsSubRoute::Gallery),
            dis || !all_modes,
        );
        p.info(
            "settings-account",
            "Connect Regents Account",
            acc_help,
            acc_btn,
        );

        p.sec(
            "settings-group-wallet-boundaries",
            "Wallet Backup Boundaries",
        );
        for (id, lbl, detail, sub) in [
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
        ] {
            let b = p.jump(
                id,
                "Open…",
                SettingsSubRoute::General,
                CloakDestination::PrivateFunds { sub },
                dis,
            );
            p.row(lbl, detail, b);
        }

        p.sec_at(
            "settings-group-device",
            "Launch & History",
            SettingsAnchor::History,
        );
        #[cfg(target_os = "macos")]
        {
            let attached = matches!(native_tray_status(p.cx), Some(TrayStatus::Attached { .. }));
            let picker = self.dropdown(
                ("settings-icon-visibility", "Show app icon"),
                super::AppIconVisibility::ALL
                    .iter()
                    .map(|&c| (c.label(), c))
                    .collect(),
                (prefs.app_icon_visibility, dis || !attached, true),
                |t, c, cx| {
                    t.update_settings_prefs(cx, |p| p.app_icon_visibility = c);
                },
                p.cx,
            );
            p.row_opt(narrow, "Show app icon", None, picker);
        }
        let login_help = match login {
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
        };
        let login_dis = dis || matches!(login, LoginItem::Unavailable | LoginItem::NeedsApproval);
        let login_sw = p.sw(
            "settings-launch-login",
            login == LoginItem::On,
            login_dis,
            "Launch at login",
            |t, en, cx| {
                if t.primary_settings_action_allowed(cx) {
                    let actual = LoginItem::set(en);
                    t.update_settings_ui(cx, |ui| {
                        ui.d.login_item = actual;
                        if actual != LoginItem::NeedsApproval && (actual == LoginItem::On) != en {
                            ui.d.status_banner = Some(
                                "Couldn’t change launch at login. Check your system settings."
                                    .into(),
                            );
                        }
                    });
                }
            },
        );
        p.info(
            "settings-launch-login",
            "Launch at login",
            login_help,
            login_sw,
        );
        #[cfg(target_os = "macos")]
        if login == LoginItem::NeedsApproval {
            let b = p
                .btn(
                    "settings-open-login-items",
                    "Open Login Items",
                    dis,
                    |_, _, _| LoginItem::open_settings(),
                )
                .ghost();
            p.row_opt(narrow, "Needs your approval in Login Items.", None, b);
        }
        let paranoid = door.paranoid.enabled;
        let hist_help = pick(
            paranoid,
            "Locked off while Paranoid Mode is on (new chats stay ephemeral).",
            "Off keeps new chats strictly in memory until quit.",
        );
        p.info_sw(
            "settings-save-history",
            "Save chat history",
            hist_help,
            !paranoid && prefs.save_chat_history,
            dis || paranoid,
            |p, v| p.save_chat_history = v,
        );

        p.sec_at("settings-group-voice", "Voice", SettingsAnchor::Voice);
        let aloud_help = "Reads new answers aloud on this computer when Supertonic is ready and the chat is active.";
        p.info_sw(
            "settings-read-aloud",
            "Read aloud",
            aloud_help,
            prefs.local_voice_auto_speak,
            dis,
            |p, v| p.local_voice_auto_speak = v,
        );
        let voice_btn = match &voice.pack_state {
            VoicePackState::Ready { .. } => p.jump(
                "settings-jump-voice",
                "Voice Settings…",
                SettingsSubRoute::General,
                CloakDestination::Local {
                    sub: LocalSubRoute::Voice,
                },
                dis,
            ),
            other => {
                let lbl = match other {
                    VoicePackState::NotInstalled => {
                        format!("Download ({})", format_bytes(voice.pack_total_bytes))
                    }
                    VoicePackState::Downloading {
                        downloaded_bytes, ..
                    } => format!("Pause ({})", format_bytes(*downloaded_bytes)),
                    VoicePackState::Paused { .. } => "Resume".into(),
                    _ => "Retry".into(),
                };
                p.btn(
                    "settings-supertonic-download",
                    lbl,
                    dis || (!dl_active && !can_dl),
                    move |t, _, cx| {
                        if !t.primary_settings_action_allowed(cx) {
                            return;
                        }
                        if dl_active {
                            t.service.voice_pause_supertonic_download();
                        } else if t.require_local_downloads_allowed(cx)
                            && let Err(e) = t.service.voice_start_supertonic_download()
                        {
                            t.update_settings_ui(cx, |ui| ui.d.status_banner = Some(e));
                        }
                        cx.notify();
                    },
                )
            }
        };
        p.info(
            "settings-supertonic",
            "Supertonic 3 (English)",
            "Download the English voice from Hugging Face to read answers offline.",
            voice_btn,
        );
        if let Some(note) = match &voice.pack_state {
            VoicePackState::Failed { reason } => Some(reason.clone()),
            VoicePackState::Ready { .. } if !voice.synthesis_available => {
                voice.speech_output_capability.unavailable_reason.clone()
            }
            VoicePackState::NotInstalled | VoicePackState::Paused { .. } if !can_dl => {
                Some("Choose All modes and turn off Offline Session to download the voice.".into())
            }
            _ => None,
        } {
            p.note("settings-voice-note", note, true);
        }

        if !embedded {
            p.sec("settings-extra-tools", "Desktop Controls");
            self.build_desktop_controls(&mut p, dis);
        }
        p.sec(
            "settings-group-cross-sphere-jumps",
            "Other Workspace Controls",
        );
        for e in cross_sphere_targets()
            .iter()
            .filter(|e| e.pinned_in_general)
        {
            let (ic, top, bot) = e.squircle;
            let btn = p
                .jump(
                    e.id,
                    format!("{} ›", e.sphere_label),
                    SettingsSubRoute::General,
                    (e.destination)(),
                    false,
                )
                .ghost();
            let meta = v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_sm().font_medium().child(e.title))
                .child(quiet_value(e.subtitle, p.cx));
            let left = h_flex()
                .flex_1()
                .min_w_0()
                .gap_2p5()
                .items_center()
                .child(squircle_icon(ic, top, bot, 22.0))
                .child(meta);
            p.push(
                bar0()
                    .px_3()
                    .py_2()
                    .gap_2p5()
                    .justify_between()
                    .when(narrow, |el| el.flex_wrap())
                    .child(left)
                    .child(btn),
            );
        }
        p.finish("settings-pane-general")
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
        let count = hosts.len();
        let max_chars = if narrow { 21 } else { 52 };
        let addr_of = move |h: &RemoteHostEntry| {
            let raw = h
                .address
                .split_once("://")
                .map_or(h.address.as_str(), |(_, a)| a);
            middle_truncate(raw, if narrow { 30 } else { max_chars })
        };
        if count == 0 {
            return muted(14., "No matching hosts", cx)
                .px(px(10.))
                .py_2()
                .into_any_element();
        }
        if count > 25 || (narrow && count > 5) {
            let font = f32::from(cx.theme().font_size);
            let rh = if narrow {
                (font * 4.6).max(72.)
            } else {
                (font * 3.4).max(54.)
            };
            let list = uniform_list(
                "settings-remote-hosts-virtual",
                count,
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
                            let rm = live_removable.then(|| {
                                this.remove_host_btn(
                                    format!("host-vremove-{}", h.id),
                                    h.id.clone(),
                                    false,
                                    cx,
                                )
                            });
                            let id = ("remote-host-vrow", ix);
                            let r = if narrow {
                                let top = bar0()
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
                                    .children(rm);
                                col0()
                                    .id(id)
                                    .h(px(rh))
                                    .justify_center()
                                    .px(px(10.))
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(top)
                                    .child(quiet_value(addr_of(h), cx).truncate())
                                    .child(quiet_value(meta, cx).truncate())
                            } else {
                                let right = h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(quiet_value(meta, cx))
                                    .children(rm);
                                vlist_row(
                                    id,
                                    rh,
                                    cx.theme().border,
                                    h.name.clone(),
                                    Some(h.address.clone().into()),
                                    right,
                                    cx,
                                )
                            };
                            r.tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(detail.clone())
                                    .build(w, cx)
                            })
                        })
                        .collect()
                }),
            );
            return RemoteHostList {
                row_height: rh,
                list,
                host_count: count,
            }
            .into_any_element();
        }
        let rows: Vec<_> = hosts
            .iter()
            .map(|h| {
                let hid = h.id.clone();
                let blocked = (!h.is_loopback() && !non_loopback_ok).then_some(pick(
                    offline,
                    "Unavailable during an offline session.",
                    "Choose All modes in General to connect to remote hosts.",
                ));
                let base = format!(
                    "{} · {}{}",
                    h.protocol.label(),
                    addr_of(h),
                    h.detected_models
                        .map(|n| format!(" · {}", human_plural(n, "model", "models")))
                        .unwrap_or_default()
                );
                let sub = match blocked.map(str::to_owned).or_else(|| h.status_note.clone()) {
                    Some(n) => format!("{base} — {n}"),
                    None => base,
                };
                let detail = format!("{}\n{}", h.name, h.address);
                let rm = self.remove_host_btn(
                    format!("host-remove-{hid}"),
                    hid.clone(),
                    !live_removable,
                    cx,
                );
                div()
                    .id(format!("host-info-{hid}"))
                    .min_w_0()
                    .w_full()
                    .flex_shrink_0()
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    })
                    .child(resp_row(
                        narrow,
                        false,
                        middle_truncate(&h.name, max_chars),
                        Some(sub.into()),
                        rm,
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
                let ui = this.settings_entry(cx).0;
                let (proto, inputs) = (ui.host_proto_draft, ui.inputs.clone());
                let err =
                    ui.d.host_form_error
                        .clone()
                        .or_else(|| ui.d.save_error.clone());
                let protocol = this.dropdown(
                    ("host-protocol", "Protocol"),
                    RemoteHostProtocol::ALL
                        .iter()
                        .map(|&p| (p.label(), p))
                        .collect(),
                    (proto, false, true),
                    |t, p, cx| {
                        t.update_settings_ui(cx, |s| {
                            s.host_proto_draft = p;
                            s.d.host_form_error = None;
                        })
                    },
                    cx,
                );
                let rows = [
                    label_row(
                        "Label",
                        this.native_input(
                            SettingsInputField::RemoteHostName,
                            inputs.as_ref(),
                            true,
                            cx,
                        ),
                    ),
                    label_row("Protocol", protocol),
                    label_row(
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
                    .s_btn(
                        "settings-host-add-btn",
                        "Add Host",
                        !this.primary_settings_action_allowed(cx),
                        |t, w, cx| {
                            t.commit_settings_field(SettingsInputField::RemoteHostAddr, w, cx);
                        },
                        cx,
                    )
                    .primary()
                    .small();
                let cancel = Button::new("settings-host-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, w, cx| w.close_dialog(cx));
                dialog_frame(dialog, "Add Remote Host", 440.)
                    .close_button(false)
                    .child(muted(
                        10.,
                        "Connect to a Mac Studio, Linux GPU box, or SSH-tunneled server.",
                        cx,
                    ))
                    .child(group_rows("settings-group-add-host", rows, cx))
                    .when_some(err, |d, msg| {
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
                            .child(cancel)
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
        let (ui, prefs) = self.settings_entry(cx);
        let (sections, inputs) = (ui.d.sections.clone(), ui.inputs.clone());
        let mut hosts = effective_remote_hosts(mode, &prefs.remote_hosts);
        let (empty, filter) = (hosts.is_empty(), hosts.len() > 5);
        if filter {
            let q = ui
                .draft(SettingsInputField::RemoteHostFilter)
                .trim()
                .to_lowercase();
            if !q.is_empty() {
                hosts.retain(|h| {
                    h.name.to_lowercase().contains(&q) || h.address.to_lowercase().contains(&q)
                });
            }
        }
        let editable = mode == BreakUiMode::Normal && !sess.locked;
        let local_only =
            sess.offline_session_enforced || sess.security_profile != SecurityProfile::PrivateCloud;
        let add = self
            .s_btn(
                "settings-add-remote-host",
                "Add Remote Host…",
                !editable,
                |t, w, cx| t.open_remote_host_form(w, cx),
                cx,
            )
            .primary()
            .small();
        let tight =
            narrow || window.viewport_size().width - px(214. + 40.) < cx.theme().font_size * 30.;
        let panel = if empty {
            let body = "Add a Cloak, Ollama, or OpenAI-compatible HTTP, HTTPS, or SSH-tunneled host to share models across machines.";
            group_rows(
                "settings-group-remote-hosts",
                [
                    empty_card(LucideIcon::Globe, 38., "No Remote Hosts", body, 340., cx)
                        .px(px(16.))
                        .pt(px(30.))
                        .pb(px(24.))
                        .into_any_element(),
                    h_flex()
                        .w_full()
                        .justify_end()
                        .px(px(10.))
                        .py(px(8.))
                        .child(add)
                        .into_any_element(),
                ],
                cx,
            )
            .into_any_element()
        } else {
            col0()
                .gap_2()
                .when(filter, |p| {
                    p.child(h_flex().w_full().child(self.native_input(
                        SettingsInputField::RemoteHostFilter,
                        inputs.as_ref(),
                        true,
                        cx,
                    )))
                })
                .child(self.render_remote_hosts_panel(
                    hosts,
                    tight,
                    sess.offline_session_enforced,
                    !local_only,
                    editable,
                    cx,
                ))
                .child(h_flex().w_full().justify_end().child(add))
                .into_any_element()
        };
        let muted_col = cx.theme().muted_foreground;
        let dev_card = |ic, title: &'static str, btn: Button| {
            v_flex()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .py(px(16.))
                .when(!narrow, |d| d.flex_1())
                .child(lucide_icon(ic, 36.).text_color(muted_col))
                .child(div().text_size(px(12.)).font_medium().child(title))
                .child(btn)
        };
        let mobile = self.s_jump(
            "settings-remote-pair",
            "Pair / Install…",
            SettingsSubRoute::RemoteHosts,
            CloakDestination::regents(RegentsSubRoute::Companion),
            !editable,
            cx,
        );
        let guide = self
            .s_link(
                "settings-remote-install-guide",
                "Installation Guide",
                "https://cloak.regents.sh/download",
                cx,
            )
            .disabled(!editable);

        let mut p = self.page_builder(narrow, sections, cx);
        p.standalone_at(SettingsAnchor::RemoteHosts, panel);
        p.sec(
            "settings-group-other-devices",
            "Install Cloak on Other Devices",
        );
        p.push(
            h_flex()
                .w_full()
                .min_w_0()
                .when(narrow, |d| d.flex_col())
                .child(dev_card(
                    LucideIcon::Smartphone,
                    "Use on iOS & Android",
                    mobile,
                ))
                .child(dev_card(
                    LucideIcon::Monitor,
                    "Set up another machine",
                    guide,
                )),
        );
        p.finish("settings-pane-remote-hosts")
    }

    fn shortcut_rec_btn(
        &self,
        (id, title): (&'static str, &'static str),
        display: Option<String>,
        (active, dis): (bool, bool),
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Button {
        let lbl = if active {
            "Press keys…".into()
        } else {
            display.unwrap_or_else(|| "Record Shortcut".into())
        };
        self.s_btn(
            format!("shortcut-rec-{id}"),
            lbl,
            dis,
            move |t, w, cx| {
                t.update_settings_ui(cx, |u| {
                    u.d.recording_shortcut_id = (!active).then(|| id.to_owned());
                    u.d.shortcut_error = None;
                });
                w.focus(&focus, cx);
            },
            cx,
        )
        .accessibility_label(format!("Record Shortcut for {title}"))
        .tooltip(pick(
            active,
            "Press a shortcut or Esc to cancel",
            "Record Shortcut",
        ))
    }

    pub(super) fn render_tab_shortcuts(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (sections, shortcuts, recording, error, rec_focus) = (
            st.d.sections.clone(),
            prefs.shortcuts.clone(),
            st.d.recording_shortcut_id.clone(),
            st.d.shortcut_error.clone(),
            st.focus_handle.clone(),
        );
        let dis = self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host();
        let mac = cfg!(target_os = "macos");
        let status = SettingsGlobal::hotkey_backend_status(cx);
        let errs = SettingsGlobal::hotkey_registration_errors(cx);
        let tone = if status.scope == GlobalHotkeyScope::Global {
            cx.theme().green
        } else {
            cx.theme().warning
        };
        let conflict = (!errs.is_empty()).then(|| {
            errs.iter()
                .map(|(a, m)| format!("{a}: {m}"))
                .collect::<Vec<_>>()
                .join(" · ")
        });

        let mut p = self.page_builder(narrow, sections, cx);
        if let Some(m) = error {
            let b = banner(NoticeTone::SecurityOrange, "Shortcut Refused", m, p.cx);
            p.standalone(b);
        }
        p.sec_at(
            "settings-group-global-shortcuts",
            "Global Shortcuts",
            SettingsAnchor::Shortcuts,
        );
        for &(id, title, note) in RECORDABLE_SHORTCUTS
            .iter()
            .filter(|r| r.0 != "pop_out_chat")
        {
            let sc = shortcuts.iter().find(|x| x.action_id == id);
            let active = recording.as_deref() == Some(id);
            let rec = self.shortcut_rec_btn(
                (id, title),
                sc.map(|x| x.display_keys.clone()),
                (active, dis),
                rec_focus.clone(),
                p.cx,
            );
            let open = p
                .btn(
                    format!("shortcut-open-{id}"),
                    "Open",
                    dis || recording.is_some(),
                    move |t, w, cx| {
                        t.in_workspace(w, cx, move |ws, w, cx| {
                            ws.dispatch_shortcut_action(id, w, cx);
                        });
                    },
                )
                .accessibility_label(format!("Open {title}"));
            let clear = (mac && id == "quick_bar" && sc.is_some()).then(|| {
                Button::new("shortcut-clear-quick_bar")
                    .ghost()
                    .xsmall()
                    .p_0()
                    .disabled(dis || recording.is_some())
                    .accessibility_label("Clear Shortcut")
                    .tooltip("Clear Shortcut")
                    .child(lucide_icon(LucideIcon::CircleX, 13.))
                    .on_click(p.cx.listener(|t, _, _, cx| {
                        t.update_settings_both(cx, |ui, p| {
                            p.shortcuts.retain(|x| x.action_id != "quick_bar");
                            ui.d.shortcut_error = None;
                            ((), true)
                        });
                    }))
            });
            let row_ctrl = h_flex()
                .gap(px(6.))
                .when(narrow, |el| el.flex_wrap())
                .items_center()
                .child(rec)
                .children(clear)
                .child(open);
            let mut col = v_flex().min_w_0().items_end().gap(px(6.)).child(row_ctrl);
            if mac && id == "quick_bar" && sc.is_none() {
                let presets = [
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
                .map(|(bid, lbl, mods, key)| {
                    p.btn(bid, lbl, dis || recording.is_some(), move |ws, _, cx| {
                        ws.update_settings_both(cx, |ui, p| {
                            (
                                (),
                                ui.assign_shortcut(p, "quick_bar", mods.clone(), key.into()),
                            )
                        });
                    })
                });
                col = col.child(h_flex().flex_wrap().gap(px(6.)).children(presets));
            }
            p.info(id, title, note, col);
        }

        p.sec("settings-group-app-shortcuts", "App & Chat Shortcuts");
        for &(t, a, o) in APP_SHORTCUT_TOP {
            p.key(t, a, o);
        }
        let &(id, title, note) = &RECORDABLE_SHORTCUTS[2];
        let sc = shortcuts
            .iter()
            .find(|x| x.action_id == id)
            .map(|x| x.display_keys.clone());
        let rec = self.shortcut_rec_btn(
            (id, title),
            sc,
            (recording.as_deref() == Some(id), dis),
            rec_focus,
            p.cx,
        );
        p.info(id, title, note, rec);
        for &(t, a, o) in APP_SHORTCUT_BOTTOM {
            p.key(t, a, o);
        }

        if mac {
            p.sec("settings-group-services", "macOS Integration");
            let kb = p.btn(
                "settings-keyboard-shortcuts",
                "Keyboard Shortcuts…",
                dis,
                |_, _, cx| {
                    cx.open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension");
                },
            );
            p.info(
                "settings-services",
                "Services & Apple Shortcuts",
                "View the Services and keyboard shortcuts installed on this Mac.",
                kb,
            );
        }
        p.bare("settings-group-guide-shortcuts");
        p.key("Open Cloak Guide", "F1", "F1");
        p.key("Close Review or Help", "Esc", "Esc");
        if let Some(m) = conflict {
            let b = notice_banner(
                NoticeTone::SecurityOrange,
                "OS Global Hotkey Conflict",
                Some(m.into()),
                p.cx,
            );
            p.standalone(b);
        }
        p.bare("settings-group-hotkey-backend");
        let badge = div()
            .id("settings-hotkey-backend-status")
            .px_2()
            .py_0p5()
            .rounded(px(6.))
            .bg(p.cx.theme().background)
            .border_1()
            .border_color(tone)
            .text_xs()
            .font_semibold()
            .text_color(tone)
            .child(status.status_label)
            .test_support();
        p.row("Global Hotkey Delivery", &status.detail, badge);
        let rst = p
            .btn(
                "shortcut-reset-defaults",
                "Reset Defaults",
                dis,
                |t, _, cx| {
                    if !t.session.read(cx).locked
                        && !t.service.has_external_readonly_host()
                        && !t.is_any_break_ui_active(cx)
                    {
                        let _ = SettingsGlobal::reset_shortcuts_to_defaults(
                            &t.window_id,
                            &t.service.db_path(),
                            cx,
                        );
                        cx.notify();
                    }
                },
            )
            .ghost();
        p.row(
            "Reset Global Shortcuts",
            "Restores Quick Bar, Command Wheel, and Pop-Out Chat to platform defaults.",
            rst,
        );
        p.finish("settings-pane-shortcuts")
    }

    pub(super) fn send_test_alert(&self, expiry: bool, cx: &mut Context<Self>) {
        if !self.primary_settings_action_allowed(cx) || self.service.has_external_readonly_host() {
            return;
        }
        let (id, cat, title, body) = if expiry {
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
        let allowed = self.settings_notification_allowed(cat, !expiry, cx);
        let task = self.spawn_redacted_os_notification(id, cat, title, body, !expiry, cx);
        let note = if expiry {
            build_redacted_notification(id, cat, title, body, task.is_none())
        } else {
            let detail = format!(
                "Alerts are configured on {}.",
                self.settings_entry(cx).1.device_label
            );
            build_redacted_notification(
                id,
                cat,
                "Cloak Notifications Active",
                &detail,
                task.is_none(),
            )
        };
        self.host_readonly.update(cx, |h, cx| {
            h.last_notification = Some(note);
            cx.notify();
        });
        let msg = if !allowed {
            "Notifications are off for this category. Check notification settings."
        } else if task.is_none() {
            "This mode does not send system notifications."
        } else {
            "Sending test notification…"
        };
        let (seq, _) = SettingsGlobal::bump_slot(
            &self.window_id,
            &self.service.db_path(),
            AsyncSlot::NotifTest,
            task.is_some(),
            cx,
        );
        self.update_settings_ui(cx, |s| s.d.last_notification_test = Some((cat, msg.into())));
        if let Some(task) = task {
            cx.spawn(async move |weak, cx| {
                let res = task.await;
                let _ = weak.update(cx, |this, cx| {
                    if SettingsGlobal::finish_slot_if_current(
                        &this.window_id,
                        AsyncSlot::NotifTest,
                        seq,
                        cx,
                    ) && this.service.snapshot().is_ok_and(|s| !s.locked)
                    {
                        let m = pick(
                            res.is_ok(),
                            "Sent the test notification to the system.",
                            "Couldn’t send the test. Check notification permissions.",
                        );
                        this.update_settings_ui(cx, |s| {
                            s.d.last_notification_test = Some((cat, m.into()))
                        });
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn render_tab_notifications(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (sections, prefs) = (st.d.sections.clone(), prefs.clone());
        let last_test =
            st.d.last_notification_test
                .clone()
                .and_then(|(k, t)| (k == "general").then_some(t.into()));
        let (enabled, dis) = (prefs.allow_notifications, self.is_any_break_ui_active(cx));
        let test_dis = !enabled
            || self.session.read(cx).locked
            || dis
            || self.service.has_external_readonly_host();

        let mut p = self.page_builder(false, sections, cx);
        p.sec_at(
            "settings-group-notif-master",
            "General",
            SettingsAnchor::Notifications,
        );
        let master = p.sw(
            "notif-master",
            enabled,
            dis,
            "Allow notifications",
            |t, v, cx| {
                t.update_settings_prefs(cx, |p| p.allow_notifications = v);
            },
        );
        p.info(
            "notif-master",
            "Allow Notifications",
            "Master switch for all Cloak desktop banners.",
            master,
        );
        p.info_sw(
            "notif-sound",
            "Play notification sound",
            "Use the system alert chime when Cloak delivers a banner.",
            prefs.play_notification_sound,
            !enabled || dis,
            |p, v| p.play_notification_sound = v,
        );
        p.sec("settings-group-notif-cats", "Categories");
        p.toggles(NOTIF_CATEGORIES, &prefs, !enabled || dis);
        p.bare("settings-group-notif-test");
        let btn = p.btn(
            "notif-send-test",
            "Send Test Notification",
            test_dis,
            |t, _, cx| t.send_test_alert(false, cx),
        );
        p.footer(last_test, btn);
        p.finish("settings-pane-notifications")
    }

    fn remove_host_btn(
        &self,
        btn_id: String,
        host_id: String,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        self.s_btn(
            btn_id,
            "Remove",
            dis,
            move |t, _, cx| {
                let id = host_id.clone();
                t.update_settings_prefs(cx, |p| p.remote_hosts.retain(|h| h.id != id));
            },
            cx,
        )
        .ghost()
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
