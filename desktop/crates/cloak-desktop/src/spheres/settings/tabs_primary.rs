//! Primary Settings tabs (1–6): General, Remote Hosts, Shortcuts, Notifications
//! (Interface and Themes live in `appearance.rs`).

use super::SettingsAnchor as A;
use super::engine::{BStyle, Page, col, hrow, info_btn, muted, squircle_nav_row};
use super::schema::{
    AsyncSlot, ExternalConfirmOrigin, PersistedSettings, RemoteHostEntry, RemoteHostProtocol,
    SettingsGlobal, SettingsInputField as F, default_shortcuts, effective_remote_hosts,
    profile_wire_str, split_pipe,
};
use crate::shared_shell::is_headless_cli_probe;
use crate::shared_shell::tray::native_tray_status;
use crate::updater::{
    RELEASES_PAGE_URL, UpdateChannel, UpdaterState, cancel_active_update, current_bundle_identity,
    updater_snapshot,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile as SP;
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::voice::VoicePackState;
use cloak_desktop_service::{LifecycleEvent, TrayMenuAction, build_redacted_notification};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination as D, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    QuillSubRoute, RegentsSubRoute, SettingsSubRoute as SR, WorkSubRoute,
};
use cloak_platform::{
    GlobalHotkeyScope, GlobalHotkeySpec, LoginItem, PlatformCapabilities, TrayStatus,
    evaluate_signed_updater_gate,
};
use cloak_ui_kit::{
    ActionBar, BrandMark, BreakUiMode as BM, Btn, ConfirmSheet, EmptyState, Format, LucideIcon,
    NoticeTone, PageHeader, PostureBanner, Row, StatusPill, ThemeTokens, UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    progress::Progress,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::OnceLock;
use wallet_clear_sign_core::DisplayLocale;

pub(crate) enum PageTarget {
    Section(A),
    Model,
    Page(D),
}

pub(crate) struct PageEntry {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub sphere_label: &'static str,
    pub squircle: (LucideIcon, u32, u32),
    pub pinned_in_general: bool,
    pub target: PageTarget,
    keywords: &'static str,
}

type CrossSpec = (&'static str, LucideIcon, u32, u32, bool, fn() -> D);

macro_rules! cross_rows {
    ($( $row:literal => $ic:ident ($c1:literal, $c2:literal) $pin:literal => $dest:expr; )+) => {
        &[$(($row, LucideIcon::$ic, $c1, $c2, $pin, (|| $dest) as fn() -> D)),+]
    };
}

fn page_index() -> &'static [PageEntry] {
    use crate::spheres::cloud::{CloudProviderKey, cloud_provider_display_label, provider_sub_route};
    static LIST: OnceLock<Vec<PageEntry>> = OnceLock::new();
    LIST.get_or_init(|| {
        let specs: &[CrossSpec] = cross_rows! {
            "cross-quill-chat|Quill · Chat|Resume a conversation with your local or cloud model|Quill"
                => MessagesSquare (0x9276CC, 0x5856D6) false => D::Chat { item_id: None };
            "cross-quill-today|Quill · Today|Check task results, pending reviews and market matches|Quill"
                => Activity (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Today };
            "cross-quill-agents|Quill · Agents|Supervise agents and review proposals, jobs and receipts|Quill"
                => Cable (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Agents };
            "cross-quill-memory|Quill · Memory|Find, correct or forget saved forecasts|Quill"
                => Cpu (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Memory };
            "cross-quill-predict|Quill · Predict|Match personal conviction and external research to prediction markets on paper|Quill"
                => Activity (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Predict };
            "cross-quill-research|Quill · Research|Explore Yukon, Patchbay and Techtree|Quill"
                => Compass (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Research };
            "cross-money-accounts|Money · Accounts|View wallets, signers and funding accounts|Money"
                => Landmark (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Overview };
            "cross-money-coinbase|Money · Coinbase for Agents|Device Login, spot balances, x402 approvals and spending limits|Money"
                => Landmark (0x0052FF, 0x248A3D) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Coinbase };
            "cross-money-payments|Money · Payments|Review requests, fund AI, swap and inspect activity|Money"
                => Activity (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Payments };
            "cross-money-private|Money · Private Money|Find privacy protocols and shielded wallets|Money"
                => ShieldLock (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::PrivateMoney };
            "cross-local-swarm|Local · Swarm|Offline witnessed model catalog, 8x HTTPS vs confined P2P, and cache export|Local"
                => GitBranch (0x34C759, 0x30B0C7) true => D::Local { sub: LocalSubRoute::Swarm };
            "cross-local-models|Local · Models|Install, verify, and run on-device GGUF and MLX models privately|Local"
                => Cpu (0x34C759, 0x248A3D) false => D::Local { sub: LocalSubRoute::Models };
            "cross-local-engines|Local · Engines|TensorFold, mlx-serve, oMLX, Ollama and LM Studio|Local"
                => Activity (0x34C759, 0x248A3D) false => D::Local { sub: LocalSubRoute::Engines };
            "cross-local-studio|Local · Model Studio|Import models, inspect adapters and manage the KV cache|Local"
                => SlidersHorizontal (0x34C759, 0x30B0C7) false => D::Local { sub: LocalSubRoute::Studio };
            "cross-local-voice|Local · Voice & Dictation|On-device Supertonic 3 read-aloud and private dictation controls|Local"
                => AudioWaveform (0x007AFF, 0x30B0C7) false => D::Local { sub: LocalSubRoute::Voice };
            "cross-cloud-wallets|Wallets & Recovery|Manage accounts, app connections, backups and agent permissions|Cloud AI"
                => KeyRound (0x34C759, 0x007AFF) false => D::Cloud { sub: CloudSubRoute::Wallets };
            "cross-private-ppv2|Money · Privacy Pools v2|Shielded deposits and relayed withdrawals over isolated Tor|Money"
                => Shield (0xFF9500, 0xFF6B00) true => D::PrivateFunds { sub: PrivateFundsSubRoute::PrivacyPools };
            "cross-private-railgun|Money · RAILGUN|0zk shielded transfers with self-linkability checks over Tor|Money"
                => Shield (0x5856D6, 0xAF52DE) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Railgun };
            "cross-private-zcash|Money · Zcash|Orchard shielded ZEC with dedicated 24-word local recovery seed|Money"
                => ShieldCheck (0xFF9500, 0xE67E00) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Zcash };
            "cross-private-pqai|Money · PQAI Ethereum|Post-quantum hegota-devnet-0 and EIP-8182 preview rail|Money"
                => Atom (0x30B0C7, 0x007AFF) false => D::PrivateFunds { sub: PrivateFundsSubRoute::PqaiEthereum };
            "cross-work-taskmarket|Work · Taskmarket & Idle Compute|Confined work tabs, bounties, and compute scheduling|Work"
                => Briefcase (0x007AFF, 0x32ADE6) true => D::work(WorkSubRoute::Taskmarket);
            "cross-work-darkbloom|Work · Darkbloom|Idle compute provider scheduling and local payout controls|Work"
                => Zap (0xAF52DE, 0xFF2D55) false => D::work(WorkSubRoute::Darkbloom);
            "cross-work-yukon|Work · Yukon|Local benchmark evaluation runs and trace export|Work"
                => Compass (0x30B0C7, 0x34C759) false => D::work(WorkSubRoute::Yukon);
            "cross-apps-firewall|Apps · Firewall & Secret Rules|Per-app routing, secret masking rules and tool permissions|Connected Apps"
                => Cable (0x70859E, 0x4D5C73) false => D::Apps { sub: AppsSubRoute::AppsAndRules };
        };
        let mut entries: Vec<_> = specs
            .iter()
            .map(|&(row, ic, c1, c2, pin, destination)| {
                let f = split_pipe::<4>(row);
                PageEntry {
                    id: f[0],
                    title: f[1],
                    subtitle: f[2],
                    sphere_label: f[3],
                    squircle: (ic, c1, c2),
                    pinned_in_general: pin,
                    target: PageTarget::Page(destination()),
                    keywords: "",
                }
            })
            .collect();
        entries.extend(CloudProviderKey::ALL.iter().map(|&key| PageEntry {
            id: key.id(),
            title: cloud_provider_display_label(key),
            subtitle: key.subtitle(),
            sphere_label: "Cloud",
            squircle: (LucideIcon::Cloud, 0x007AFF, 0x5856D6),
            pinned_in_general: matches!(key, CloudProviderKey::Zkapi | CloudProviderKey::Near),
            target: PageTarget::Page(D::Cloud { sub: provider_sub_route(key) }),
            keywords: key.id(),
        }));
        entries.extend(crate::spheres::local::model_names().map(|(id, title)| PageEntry {
            id, title,
            subtitle: "See size, requirements and installation options",
            sphere_label: "Local model",
            squircle: (LucideIcon::Cpu, 0x34C759, 0x248A3D),
            pinned_in_general: false,
            target: PageTarget::Model,
            keywords: id,
        }));
        entries.extend(super::schema::SEARCH_ROWS.iter().filter_map(|row| {
            let [id, title, subtitle, slug, keywords] = split_pipe::<5>(row);
            let anchor = A::from_slug(slug)?;
            if anchor == A::BreakUi && !cloak_ui_kit::SHOW_BREAK_UI {
                return None;
            }
            let meta = super::schema::tab_meta(anchor.pane());
            Some(PageEntry {
                id, title, subtitle,
                sphere_label: meta.title,
                squircle: BrandMark::settings_squircle_spec(meta.id),
                pinned_in_general: false,
                target: PageTarget::Section(anchor),
                keywords,
            })
        }));
        entries
    })
}

/// Keep exact words ahead of fragments like "tor" in "history".
fn page_match_rank(q: &str, title: &str, keywords: &str, rest: &str) -> Option<u8> {
    let title = title.to_lowercase();
    let words = |text: &str| text.split(|c: char| !c.is_alphanumeric()).any(|word| word == q);
    if title == q { return Some(0); }
    if words(&title) { return Some(1); }
    if title.starts_with(q) { return Some(2); }
    if words(keywords) { return Some(3); }
    let rest = rest.to_lowercase();
    if words(&rest) { return Some(4); }
    if title.contains(q) { return Some(5); }
    if q.split_whitespace().all(|w| title.contains(w) || rest.contains(w) || keywords.contains(w)) {
        return Some(6);
    }
    // Acronyms and omitted vowels, e.g. "bndlss". Only use names for loose matches.
    let mut letters = title.chars();
    (q.chars().count() >= 3 && !q.contains(char::is_whitespace)
        && q.chars().all(|c| letters.any(|ch| ch == c))).then_some(7)
}

pub(crate) fn search_pages(query: &str) -> Vec<&'static PageEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() { return Vec::new(); }
    let mut hits = Vec::new();
    for e in page_index() {
        let extra = if matches!(e.target, PageTarget::Model) {
            String::new()
        } else {
            format!("{} {}", e.sphere_label, e.subtitle)
        };
        if let Some(rank) = page_match_rank(&q, e.title, e.keywords, &extra) {
            hits.push((rank, e));
        }
    }
    hits.sort_by_key(|(rank, e)| (*rank, !matches!(e.target, PageTarget::Model)));
    hits.into_iter().map(|(_, entry)| entry).collect()
}

type PrefToggle = (
    &'static str,
    &'static str,
    &'static str,
    fn(&PersistedSettings) -> bool,
    fn(&mut PersistedSettings, bool),
);

const NOTIF_CATEGORIES: &[PrefToggle] = &[
    (
        "notif-cat-security",
        "Security & Firewall Alerts",
        "Clipboard scrubs, secret tripwires, and deposit expiry notices.",
        |p| p.notify_security,
        |p, v| p.notify_security = v,
    ),
    (
        "notif-cat-downloads",
        "Model Downloads",
        "Notify when an offline model or voice pack finishes verifying.",
        |p| p.notify_downloads,
        |p, v| p.notify_downloads = v,
    ),
    (
        "notif-cat-chat",
        "Background Chat Replies",
        "Notify when an answer finishes while Cloak is in the background.",
        |p| p.notify_chat_replies,
        |p, v| p.notify_chat_replies = v,
    ),
    (
        "notif-cat-work",
        "Work & Taskmarket Updates",
        "Idle compute pauses, job approvals, and Taskmarket status changes.",
        |p| p.notify_work,
        |p, v| p.notify_work = v,
    ),
];

const APP_SHORTCUT_TOP: &[(&str, &str, &str)] = &[
    ("New Chat", "⌘N", "Ctrl+N"),
    (
        "Switch Chat Mode (Local / NEAR / Cloud / Anon)",
        "⌘1–4",
        "Ctrl+1–4",
    ),
    (
        "Switch Workspaces (Quill → Regents)",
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

#[derive(Clone, Copy)]
enum PriAct {
    CheckUpdate,
    CancelUpdate(&'static str),
    DownloadUpdate,
    OpenReleaseNotes,
    InstallUpdate,
    SetChannel(UpdateChannel),
    Tray(TrayMenuAction),
    OpenLocalModels,
    SetLocale(DisplayLocale),
    ToggleOffline,
    SimSleep,
    SetParanoid(bool),
    ToggleApps,
    SetIconVis(super::AppIconVisibility),
    SetLoginItem(bool),
    OpenLoginItems,
    VoiceDl(bool),
    OpenKbPrefs,
    ResetShortcuts,
    ClearQuickBar,
    QuickBarPreset(bool),
    SendTestNotif,
    OpenShortcut(&'static str),
}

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

impl WorkspaceWindow {
    fn run_pri_act(&mut self, act: PriAct, w: &mut Window, cx: &mut Context<Self>) {
        match act {
            PriAct::CheckUpdate => self.trigger_live_update_check(cx),
            PriAct::CancelUpdate(m) => {
                cancel_active_update(Some(m.into()), cx);
                self.sync_native_tray_state(cx);
                cx.notify();
            }
            PriAct::DownloadUpdate => match updater_snapshot(cx).state {
                UpdaterState::UpdateAvailable(rel) => {
                    self.trigger_update_download_and_verify(rel, cx)
                }
                UpdaterState::Verified(_) => self.save_update_copy(cx),
                _ => {}
            },
            PriAct::OpenReleaseNotes => {
                let snap = updater_snapshot(cx);
                let url = snap
                    .state
                    .release()
                    .and_then(|r| r.notes_url.as_deref())
                    .unwrap_or(RELEASES_PAGE_URL);
                self.open_update_url(url, w, cx);
            }
            PriAct::InstallUpdate => self.install_verified_update(cx),
            PriAct::SetChannel(next) => {
                if self.primary_settings_action_allowed(cx) && !updater_snapshot(cx).state.is_busy()
                {
                    self.update_settings_prefs(cx, |prefs| prefs.update_channel = Some(next));
                }
            }
            PriAct::Tray(a) => self.execute_tray_action(a, w, cx),
            PriAct::OpenLocalModels => self.in_workspace(w, cx, |ws, w, cx| {
                let _ = ws.apply_deep_link("cloak://local-models", w, cx);
            }),
            PriAct::SetLocale(loc) => {
                if self.primary_settings_action_allowed(cx) {
                    self.session.update(cx, |s, cx| {
                        s.display_locale = loc;
                        cx.notify();
                    });
                    cx.notify();
                }
            }
            PriAct::ToggleOffline => {
                if !self.is_any_break_ui_active(cx) && !self.session.read(cx).locked {
                    let cur = self.session.read(cx).clone();
                    let next = !cur.offline_session_enforced;
                    let _ = self
                        .service
                        .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(next));
                    SettingsGlobal::on_posture_change(
                        profile_wire_str(cur.security_profile),
                        next,
                        cx,
                    );
                    self.refresh_all_stores(cx);
                    self.refresh_host_readonly_store(cx);
                    cx.notify();
                }
            }
            PriAct::SimSleep => {
                if self.primary_settings_action_allowed(cx) {
                    let _ = self
                        .service
                        .handle_lifecycle_event(LifecycleEvent::SystemSleep);
                    self.active_review = None;
                    self.refresh_all_stores(cx);
                    if self.session.read(cx).locked {
                        SettingsGlobal::on_hard_lock(cx);
                    }
                    cx.notify();
                }
            }
            PriAct::SetParanoid(val) => {
                if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
                    self.toggle_paranoid_mode_from_ui(val, cx);
                }
            }
            PriAct::ToggleApps => self.toggle_connected_apps(cx),
            PriAct::SetIconVis(c) => {
                self.update_settings_prefs(cx, |pr| pr.app_icon_visibility = c);
            }
            PriAct::SetLoginItem(en) => {
                if self.primary_settings_action_allowed(cx) {
                    let act = LoginItem::set(en);
                    self.update_settings_ui(cx, |u| {
                        u.login_item = act;
                        if act != LoginItem::NeedsApproval && (act == LoginItem::On) != en {
                            u.status_banner = Some(
                                "Couldn’t change launch at login. Check your system settings."
                                    .into(),
                            );
                        }
                    });
                }
            }
            PriAct::OpenLoginItems => LoginItem::open_settings(),
            PriAct::VoiceDl(active) => {
                if self.primary_settings_action_allowed(cx) {
                    if active {
                        self.service.voice_pause_supertonic_download();
                    } else if self.require_local_downloads_allowed(cx)
                        && let Err(e) = self.service.voice_start_supertonic_download()
                    {
                        self.update_settings_ui(cx, |u| u.status_banner = Some(e));
                    }
                    cx.notify();
                }
            }
            PriAct::OpenKbPrefs => {
                cx.open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension")
            }
            PriAct::ResetShortcuts => {
                if !self.session.read(cx).locked
                    && !self.service.has_external_readonly_host()
                    && !self.is_any_break_ui_active(cx)
                {
                    self.update_settings_both(cx, |u, p| {
                        p.shortcuts = default_shortcuts();
                        u.recording_shortcut_id = None;
                        u.shortcut_error = None;
                        u.status_banner = Some("Global shortcuts restored to defaults.".into());
                        ((), true)
                    });
                }
            }
            PriAct::ClearQuickBar => {
                self.update_settings_both(cx, |ui, pr| {
                    pr.shortcuts.retain(|x| x.action_id != "quick_bar");
                    ui.shortcut_error = None;
                    ((), true)
                });
            }
            PriAct::QuickBarPreset(cmd_k) => {
                let (mods, key) = if cmd_k {
                    (vec!["cmd".into(), "shift".into()], "k")
                } else {
                    (vec!["alt".into()], "space")
                };
                self.update_settings_both(cx, |ui, pr| {
                    ((), ui.assign_shortcut(pr, "quick_bar", mods, key.into()))
                });
            }
            PriAct::SendTestNotif => self.send_test_alert(false, cx),
            PriAct::OpenShortcut(id) => self.in_workspace(w, cx, move |ws, w, cx| {
                let _ = ws.dispatch_shortcut_action(id, w, cx);
            }),
        }
    }

    pub(super) fn open_update_url(&mut self, url: &str, w: &mut Window, cx: &mut Context<Self>) {
        let off = self.session.read(cx).offline_session_enforced;
        let _ = self.open_shared_external_browser_confirm(
            ExternalConfirmOrigin::Settings,
            url,
            off,
            w,
            cx,
        );
    }

    fn add_updater_sec(
        &self,
        p: &mut Page<PriAct>,
        eff: SP,
        prof_name: &str,
        paranoid: bool,
        auto_check: bool,
        dis: bool,
    ) {
        let sess = self.session.read(p.cx).clone();
        let gate = evaluate_signed_updater_gate(
            profile_wire_str(eff),
            sess.offline_session_enforced,
            auto_check,
        );
        let id = current_bundle_identity(p.cx);
        let snap = updater_snapshot(p.cx);
        let preview = self.service.is_fixture_mode() || is_headless_cli_probe();
        let blocked = !gate.check_allowed || dis || preview;
        let (ch, manual) = (
            snap.channel,
            self.service
                .platform_capabilities()
                .updater_requires_manual_install_current(),
        );
        let paused = if manual || preview || gate.check_allowed {
            None
        } else if sess.offline_session_enforced {
            Some((
                "Offline Session",
                "End the session to use Normal Web.",
                "Offline Session…",
                Some(A::OfflineSession),
            ))
        } else if paranoid {
            Some((
                "Paranoid Mode",
                "Turn off Paranoid Mode to use Normal Web.",
                "Paranoid Mode…",
                Some(A::ParanoidMode),
            ))
        } else {
            Some((
                prof_name,
                "Normal Web allows direct connections across Cloak.",
                "Use Normal Web",
                None,
            ))
        };
        type BtnSpec = (&'static str, &'static str, BStyle, bool, PriAct);
        let check = (
            "updater-check-now",
            "Check for Updates",
            BStyle::Def,
            blocked,
            PriAct::CheckUpdate,
        );
        let download = |style, disabled| {
            (
                "updater-download-verify",
                "Download",
                style,
                disabled,
                PriAct::DownloadUpdate,
            )
        };
        let cancel = |message| {
            vec![(
                "updater-cancel",
                "Cancel",
                BStyle::Def,
                false,
                PriAct::CancelUpdate(message),
            )]
        };
        let local_disabled = dis || self.service.is_fixture_mode() || is_headless_cli_probe();
        let mut percent = None;
        let (title, line, specs): (String, String, Vec<BtnSpec>) = match &snap.state {
            _ if manual => (
                "Cloak Updates".into(),
                "Install Linux updates manually.".into(),
                vec![],
            ),
            _ if snap.install_pending => (
                "Preparing update…".into(),
                "Checking the app before installation.".into(),
                cancel("Installation cancelled."),
            ),
            UpdaterState::Idle => {
                let (title, detail) = if preview {
                    (
                        "Cloak Updates".into(),
                        "Update checks are disabled in this preview.",
                    )
                } else if let Some((mode, reason, ..)) = paused {
                    (format!("Updates paused · {mode}"), reason)
                } else {
                    ("Cloak Updates".into(), "")
                };
                (
                    title,
                    detail.into(),
                    vec![check, download(BStyle::Def, true)],
                )
            }
            UpdaterState::Checking => (
                "Checking for updates…".into(),
                String::new(),
                cancel("Update check cancelled."),
            ),
            UpdaterState::UpToDate { latest, .. } => (
                "Cloak is up to date".into(),
                format!("Latest {} release · {latest}", ch.label()),
                vec![check, download(BStyle::Def, true)],
            ),
            UpdaterState::UpdateAvailable(rel) => {
                let sz = rel
                    .expected_bytes
                    .map(|n| format!(" · {}", Format::bytes(n)))
                    .unwrap_or_default();
                (
                    format!("Cloak {} is available", rel.display_version()),
                    format!("{}{sz}", ch.label()),
                    vec![check, download(BStyle::Pri, blocked)],
                )
            }
            UpdaterState::Downloading {
                release,
                bytes_done,
                total_bytes,
            } => {
                let mut progress = Format::bytes(*bytes_done);
                if *total_bytes > 0 {
                    let pct = (bytes_done.saturating_mul(100) / total_bytes).min(100);
                    percent = Some(pct as f32);
                    progress.push_str(&format!(" of {} · {pct}%", Format::bytes(*total_bytes)));
                }
                (
                    format!("Downloading Cloak {}…", release.display_version()),
                    progress,
                    cancel("Update download cancelled."),
                )
            }
            UpdaterState::Verifying { release } => (
                format!("Verifying Cloak {}…", release.display_version()),
                "Checking signature and SHA-256…".into(),
                cancel("Update verification cancelled."),
            ),
            UpdaterState::Verified(update) => {
                let install = if id.is_dev {
                    "Show Path"
                } else if self.service.platform_capabilities().updater_uses_appcast() {
                    "Install and Restart"
                } else {
                    "Install Update"
                };
                (
                    format!("Cloak {} is ready", update.release.display_version()),
                    String::new(),
                    vec![
                        check,
                        download(BStyle::Def, local_disabled),
                        (
                            "updater-install-verified",
                            install,
                            BStyle::Pri,
                            local_disabled,
                            PriAct::InstallUpdate,
                        ),
                    ],
                )
            }
            UpdaterState::Error(m) => (
                "Update failed".into(),
                m.clone(),
                vec![check, download(BStyle::Def, true)],
            ),
        };
        let mut actions = UiSurface::row_wrap().gap_2();
        for (key, label, style, disabled, act) in specs {
            let mut button = p.b(key, label, style, disabled, act);
            if matches!(act, PriAct::DownloadUpdate) {
                if matches!(&snap.state, UpdaterState::Verified(_)) {
                    button = button.tooltip("Save a verified copy");
                } else if disabled && !blocked {
                    button = button.tooltip("No update available");
                }
            }
            actions = actions.child(button);
        }
        let connection_action =
            paused
                .filter(|_| !dis && !snap.state.is_busy())
                .map(|(_, _, label, target)| {
                    let shown = crate::state::SessionPosture::from_session(&sess);
                    self.s_btn(
                        "updater-connection",
                        label,
                        false,
                        move |t, _, cx| {
                            if let Some(anchor) = target {
                                t.update_settings_ui(cx, |ui| ui.reveal(anchor));
                            } else {
                                let _ = t.set_security_profile_from_ui_checked(
                                    SP::PrivateCloud,
                                    shown,
                                    cx,
                                );
                            }
                        },
                        p.cx,
                    )
                    .small()
                });
        actions = actions.children(connection_action);
        let mut sub = format!("Installed · {}", id.display_version());
        if !line.is_empty() {
            sub.push_str(&format!("\n{line}"));
        }
        let mark = BrandMark::squircle(LucideIcon::Download, 0x8295a9, 0x415169, 38.)
            .relative()
            .when(
                matches!(snap.state, UpdaterState::UpToDate { .. }),
                |mark| {
                    mark.child(
                        h_flex()
                            .absolute()
                            .bottom(px(-2.))
                            .right(px(-2.))
                            .size(px(16.))
                            .rounded_full()
                            .justify_center()
                            .bg(p.cx.theme().success)
                            .child(
                                BrandMark::icon(LucideIcon::Check, 11.)
                                    .text_color(p.cx.theme().success_foreground),
                            ),
                    )
                },
            );
        let progress = (snap.state.is_busy() || snap.install_pending).then(|| {
            Progress::new("updater-progress")
                .accessibility_label(title.clone())
                .xsmall()
                .loading(percent.is_none())
                .value(percent.unwrap_or_default())
        });
        let mut header = PageHeader::new(title).compact().subtitle(sub);
        if !p.narrow {
            header = header.mark(mark);
        }
        if !snap.install_pending
            && let UpdaterState::Verified(update) = &snap.state
        {
            let label = Format::pick(
                update.has_signed_checksum(),
                "Checksum Verified",
                "View Checksum",
            );
            let link = Button::new("updater-checksum")
                .ghost()
                .small()
                .accessibility_id("updater-checksum")
                .accessibility_label(label)
                .on_click(p.cx.listener(|ws, _, w, cx| ws.open_update_checksum(w, cx)))
                .child(
                    h_flex()
                        .gap_1()
                        .text_color(p.cx.theme().link)
                        .child(BrandMark::icon(LucideIcon::CircleCheck, 13.))
                        .child(div().underline().child(label)),
                );
            let dismiss = Btn::close_icon(
                "updater-dismiss",
                "Dismiss update",
                13.,
                p.cx.listener(|ws, _, _, cx| ws.dismiss_verified_update(cx)),
            )
            .tooltip("Dismiss update");
            header = header.maybe_right(Some(
                h_flex()
                    .gap_1()
                    .child(link)
                    .child(dismiss)
                    .into_any_element(),
            ));
        }
        if !manual
            && matches!(
                snap.state,
                UpdaterState::UpdateAvailable(_) | UpdaterState::Verified(_)
            )
            && !snap.install_pending
        {
            actions = actions.child(p.b(
                "updater-release-notes",
                "Release Notes",
                BStyle::Ghost,
                dis,
                PriAct::OpenReleaseNotes,
            ));
        }
        let hero = col(10.)
            .px_3()
            .py_3()
            .child(header.render(p.cx))
            .children(progress)
            .when(!manual, |el| el.child(actions));
        let source = snap
            .state
            .release()
            .map(|r| r.download_url.as_str())
            .unwrap_or(RELEASES_PAGE_URL);
        let destination = source.to_owned();
        let rel_link = Button::new("settings-release-page")
            .ghost()
            .w_full()
            .h_auto()
            .px_3()
            .py_2p5()
            .accessibility_id("settings-release-page")
            .accessibility_label(source.to_owned())
            .disabled(dis)
            .on_click(p.cx.listener(move |t, _, w, cx| {
                t.open_update_url(&destination, w, cx);
            }))
            .child(
                hrow(8.)
                    .text_color(p.cx.theme().link)
                    .child(BrandMark::icon(LucideIcon::ExternalLink, 12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .child(source.to_owned()),
                    ),
            );
        p.sec("settings-host-os-section", "", Some(A::Updates));
        p.el(hero);
        p.el(rel_link);
        if !manual {
            let stable = ch == UpdateChannel::Stable;
            let help = Format::pick(
                stable,
                "Checks the public release feed. Switching back to Stable keeps your installed version \
                 until a newer public update is available.",
                "Checks a separate feed for beta releases. You can switch back to Stable at any time.",
            );
            let menu = p.drop_act(
                "settings-update-channel",
                "Update Channel",
                &[
                    (UpdateChannel::Stable.label(), UpdateChannel::Stable),
                    (UpdateChannel::Beta.label(), UpdateChannel::Beta),
                ],
                (
                    ch,
                    dis || snap.state.is_busy() || snap.install_pending,
                    true,
                ),
                PriAct::SetChannel,
            );
            let ch_ctrl = h_flex().items_center().gap_2().child(menu).child(info_btn(
                "settings-channel",
                "Update Channels",
                help,
                p.cx,
            ));
            let ch_row = Row::sub(
                "Update Channel",
                Format::pick(
                    stable,
                    "Releases for everyone.",
                    "Early access to upcoming releases.",
                ),
                ch_ctrl,
                p.cx,
            );
            p.el(ch_row);
            p.info_sw(
                "settings-auto-updates",
                "Check automatically",
                "Check when Cloak opens or becomes active, at most every 30 minutes during a session.",
                gate.auto_check_effective,
                !gate.check_allowed || dis,
                |pr, v| pr.auto_check_updates = v,
            );
            if let Some(n) = snap.status_notice
                && n != line
            {
                p.note("settings-updater-notice", n, true);
            }
        }
    }

    fn add_desktop_controls_sec(&self, p: &mut Page<PriAct>, dis: bool) {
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
        let tray_sub = format!(
            "{} · {} pending",
            store.tray.profile_label,
            Format::plural(store.tray.pending_inbox_count, "proposal", "proposals"),
        );
        let tray_bar = UiSurface::row_wrap().gap_1().children(
            [
                (
                    "tray-action-toggle-pause",
                    Format::pick(sess.apps_paused, "Resume Apps", "Pause Apps"),
                    PriAct::Tray(TrayMenuAction::TogglePause),
                ),
                (
                    "tray-action-check-updates",
                    "Check for Updates",
                    PriAct::Tray(TrayMenuAction::CheckUpdates),
                ),
                (
                    "deeplink-open-models",
                    "Open Local Models",
                    PriAct::OpenLocalModels,
                ),
            ]
            .map(|(id, lbl, act)| p.b(id, lbl, BStyle::Ghost, dis, act)),
        );
        let locale_btns = p.choices_act(
            [
                (
                    DisplayLocale::EnUs,
                    "settings-loc-en".into(),
                    "en-US (25.000001)",
                ),
                (
                    DisplayLocale::DeDe,
                    "settings-loc-de".into(),
                    "de-DE (25,000001)",
                ),
                (
                    DisplayLocale::FrFr,
                    "settings-loc-fr".into(),
                    "fr-FR (25,000001)",
                ),
            ],
            sess.display_locale,
            dis,
            PriAct::SetLocale,
        );
        let door_lbl = if door.running {
            "Pause Connected Apps"
        } else if door.paused {
            "Resume Connected Apps"
        } else {
            "Start CloakDoor"
        };
        let sleep_btn = p.b(
            "settings-sim-sleep",
            "Simulate Sleep / Hard Lock",
            BStyle::Danger,
            dis,
            PriAct::SimSleep,
        );
        let door_bar = UiSurface::row_wrap()
            .gap_1()
            .children(self.door_btns(
                ("settings-toggle-pause", door_lbl, false),
                "settings-door-restart",
                dis || sess.offline_session_enforced || door.suspended,
                p.cx,
            ))
            .child(sleep_btn);
        let sys_sub = format!(
            "OS {}/{} · Loopback localhost:{port} · Catalog rev {}",
            caps.os, caps.arch, store.host.catalog_revision
        );
        let door_sub = format!(
            "CloakDoor on localhost:{port} · {} · {} handled",
            door_gateway_short_status(&door),
            Format::plural(door.requests_handled as usize, "request", "requests")
        );
        p.sec("settings-extra-tools", "Desktop Controls", None);
        p.srow("Desktop shortcuts", tray_sub, tray_bar);
        p.note("settings-tray-status", tray_note, true);
        p.kv_sub(
            "System",
            sys_sub,
            concat!("Cloak ", env!("CARGO_PKG_VERSION")),
        );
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
        let loc_row = Row::new("Display Locale (Presentation Only)")
            .subtitle("Formats numbers for display without altering exact integer quantities.")
            .stacked(true)
            .trailing(locale_btns)
            .render(p.cx);
        p.at(A::Locale, loc_row);
        p.srow("Connected Apps Server", door_sub, door_bar);
        p.door_extras(&door, dis, false);
    }

    pub(super) fn render_tab_general(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let break_mode = self.break_ui_mode(cx);
        let (st, prefs) = self.settings_entry(cx);
        let (sections, prefs, inputs, login) = (
            st.sections.clone(),
            prefs.clone(),
            st.inputs.clone(),
            st.login_item,
        );
        let eff = if sess.offline_session_enforced {
            SP::LocalOnly
        } else {
            sess.security_profile
        };
        let door = self.service.door_gateway_snapshot();
        let in_break = break_mode != BM::Normal;
        let dis = sess.locked || in_break;
        let (prof_name, prof_note) = match eff {
            SP::LocalOnly if sess.offline_session_enforced => {
                ("Offline Session", "Connected apps and cloud AI are paused.")
            }
            SP::LocalOnly => ("Local only", crate::state::LOCAL_ONLY_SUMMARY),
            SP::AnonCloud => ("Anon only", "Cloud AI routed through Tor."),
            SP::PrivateCloud => ("Normal Web", "Local AI and private cloud providers."),
        };
        let (can_cloud, all_modes) = (eff != SP::LocalOnly, eff == SP::PrivateCloud);
        let embedded = matches!(self.settings_presentation, super::Presentation::Inline);
        let mut p = Page::with_act(
            self,
            "settings-pane-general",
            sections,
            narrow,
            prefs.show_agent_tooltips,
            Self::run_pri_act,
            cx,
        );

        if embedded {
            self.add_desktop_controls_sec(&mut p, dis);
        }
        self.add_updater_sec(
            &mut p,
            eff,
            prof_name,
            door.paranoid.enabled,
            prefs.auto_check_updates,
            dis,
        );
        let packs_col = self.render_runtime_packs_col(
            narrow,
            break_mode,
            door.cover_traffic.tor_available,
            p.cx,
        );
        p.free_at(A::RuntimePacks, packs_col);

        let tok = ThemeTokens::of(p.cx);
        let shown = crate::state::SessionPosture::from_session(&sess);
        let prof_locked = door.paranoid.enabled || sess.offline_session_enforced || dis;
        let prof_btns = h_flex()
            .w_full()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .p(px(3.))
            .bg(tok.control_surface)
            .border_1()
            .border_color(tok.divider)
            .gap(px(3.))
            .flex_wrap()
            .children(
                [
                    (SP::PrivateCloud, "settings-prof-private", "Normal Web"),
                    (SP::AnonCloud, "settings-prof-anon", "Anon only"),
                    (SP::LocalOnly, "settings-prof-local", "Local only"),
                ]
                .map(|(prof, id, lbl)| {
                    Btn::v_choice(
                        id,
                        lbl,
                        sess.security_profile == prof,
                        move |t, cx| {
                            let _ = t.set_security_profile_from_ui_checked(prof, shown, cx);
                        },
                        p.cx,
                    )
                    .min_w(px(78.))
                    .flex_1()
                    .disabled(prof_locked)
                }),
            );
        let tip = if sess.locked {
            "Unlock Cloak to change Paranoid Mode"
        } else if in_break {
            "Disabled while BreakUI preview is active"
        } else if door.paranoid.enabled {
            "Turn off Paranoid Mode and restore previous posture"
        } else {
            "Use Anon only with Tor, cover traffic, and prompt rewriting"
        };
        let p_sw = p
            .sw_act(
                "settings-paranoid-mode",
                door.paranoid.enabled,
                dis,
                Format::pick(
                    sess.locked,
                    "Unlock Cloak to change Paranoid Mode",
                    "Paranoid Mode",
                ),
                PriAct::SetParanoid,
            )
            .tooltip(tip);
        let prof_card = col(10.).px_3().py_2p5().child(prof_btns).child(
            hrow(4.)
                .child(
                    muted(
                        12.,
                        profile_summary(eff, sess.offline_session_enforced),
                        p.cx,
                    )
                    .min_w_0()
                    .line_height(px(16.)),
                )
                .child(info_btn("settings-profile", prof_name, prof_note, p.cx)),
        );
        p.sec(
            "settings-group-profile",
            "Connections",
            Some(A::Connections),
        );
        p.el(prof_card);
        let offline = sess.offline_session_enforced;
        let offline_note = if offline {
            match sess.security_profile {
                SP::LocalOnly => "Connections paused. Your saved mode is Local only.",
                SP::AnonCloud => "Connections paused. Resume with Tor in Anon only.",
                SP::PrivateCloud => "Connections paused. Resume on Normal Web.",
            }
        } else {
            "Pause cloud routes, updates, connected apps and remote hosts."
        };
        p.act_row(
            Some(A::OfflineSession),
            ("Offline Session", offline_note),
            (
                "settings-toggle-offline",
                Format::pick(offline, "End Offline Session", "Go Offline"),
                dis,
            ),
            PriAct::ToggleOffline,
        );
        if door.paranoid.enabled && !offline {
            p.note(
                "settings-paranoid-lock-note",
                "Paranoid Mode keeps Anon only selected.",
                true,
            );
        }
        let p_row = p.mk_spec(
            &cloak_core::ui_settings_spec::SETTING_PARANOID_MODE,
            door.paranoid.enabled,
            sess.locked,
            p_sw,
        );
        p.at(A::ParanoidMode, p_row);
        if door.paranoid.enabled {
            let det = door
                .paranoid
                .status
                .missing_prerequisite
                .as_deref()
                .unwrap_or(&door.paranoid.status.reason);
            p.note(
                "settings-paranoid-prereqs",
                format!(
                    "{} · Local model: {} · Tor SOCKS5: {} · Rewriter: {} · zkAPI: {} — {det}",
                    door.paranoid.status.pill_label,
                    Format::pick(door.paranoid.local_model_ready, "ready", "missing"),
                    Format::pick(door.paranoid.tor_ready, "connected", "not running"),
                    Format::pick(door.paranoid.rewriter_ready, "ready", "not installed"),
                    Format::pick(door.paranoid.zkapi_ready, "ready", "not connected"),
                ),
                false,
            );
        }

        let (tor_st, tor_tone) = if !can_cloud {
            ("Off", NoticeTone::Neutral)
        } else if door.cover_traffic.tor_available {
            ("Connected", NoticeTone::LiveGreen)
        } else {
            ("Stopped", NoticeTone::SecurityOrange)
        };
        let tor_btn = can_cloud.then(|| {
            p.btn(
                "settings-tor-server",
                Format::pick(door.running, "Pause Server", "Start Server"),
                dis || door.suspended,
                PriAct::ToggleApps,
            )
        });
        let tor_ctrl = h_flex()
            .gap_2()
            .items_center()
            .child(StatusPill::label(tor_st, tor_tone, p.cx))
            .children(tor_btn);
        p.sec("settings-group-tor", "", Some(A::Tor));
        p.info(
            "settings-tor",
            "Tor",
            "Connected means Cloak can reach the Tor proxy.",
            tor_ctrl,
        );
        let tor_hint = if offline {
            "Tor is paused during an offline session."
        } else if can_cloud {
            "Tor is managed with the Connected Apps server."
        } else {
            "Choose Anon only or Normal Web to use Tor."
        };
        p.note("settings-tor-hint", tor_hint, true);

        let level = self.service.settings_firewall();
        let notes = cloak_core::FirewallLevel::custom_highlights(&level).join(" · ");
        let fw_btn = p.jump(
            "settings-jump-firewall",
            "Firewall Rules…",
            SR::General,
            D::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            dis,
        );
        let fw_lvl = UiSurface::quiet(cloak_core::FirewallLevel::detect(&level).title(), p.cx);
        p.sec("settings-group-firewall", "Firewall", Some(A::Firewall));
        p.info(
            "settings-firewall-level",
            "Firewall level",
            "Based on your current rules for secrets, personal details, traffic and spending.",
            fw_lvl,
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

        p.sec("settings-client-info", "Client Info", None);
        if break_mode == BM::Normal {
            p.input_save(
                "Label",
                None,
                F::DeviceLabel,
                inputs.as_ref(),
                ("settings-device-label-save", "Save", false),
            );
        } else {
            let preview = match break_mode {
                BM::WorstCase => Format::middle_truncate(
                    "Aleksandra Wiśniewska-Kowalczyk — Primary Studio Workstation (macOS 26.2)",
                    if narrow { 26 } else { 48 },
                ),
                BM::Empty => "No device label set".into(),
                BM::One => "Jo".into(),
                _ => prefs.device_label.clone(),
            };
            let q = UiSurface::quiet(preview, p.cx);
            p.row(
                "Device Label",
                "Identifies this computer for companion pairing and diagnostics.",
                q,
            );
        }
        let rc = p.jump(
            "settings-remote-control-open",
            "Manage…",
            SR::General,
            D::regents(RegentsSubRoute::Companion),
            dis,
        );
        p.info(
            "settings-remote-control",
            "Remote Control",
            "Manage which devices can use Cloak through Regents Mobile.",
            rc,
        );

        let acc_btn = p.jump(
            "settings-account-open",
            "Open Regents…",
            SR::General,
            D::regents(RegentsSubRoute::Gallery),
            dis || !all_modes,
        );
        let acc_help = if all_modes {
            "Link this device or view linked devices. No account required to use Cloak."
        } else if offline {
            "Account linking is paused during an offline session."
        } else {
            "Choose Normal Web to link an account."
        };
        p.sec(
            "settings-regents-account",
            "Regents Account (Optional)",
            None,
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
            None,
        );
        let wallets = p.jump(
            "settings-wallet-operating",
            "Open…",
            SR::General,
            D::Cloud {
                sub: CloudSubRoute::Wallets,
            },
            dis,
        );
        p.row(
            "Wallets & Recovery",
            "Manage accounts, backups, app connections and agent access",
            wallets,
        );
        for (id, lbl, detail, sub) in [
            (
                "settings-wallet-evm",
                "Money · EVM",
                "Separate 12-word recovery phrase",
                PrivateFundsSubRoute::PrivacyPools,
            ),
            (
                "settings-wallet-zcash",
                "Money · Zcash",
                "Separate 24-word recovery phrase",
                PrivateFundsSubRoute::Zcash,
            ),
        ] {
            let b = p.jump(id, "Open…", SR::General, D::PrivateFunds { sub }, dis);
            p.row(lbl, detail, b);
        }

        let caps = self.service.platform_capabilities();
        p.sec(
            "settings-group-device",
            "Launch & History",
            Some(A::History),
        );
        if caps.app_icon_visibility_control {
            let attached = matches!(native_tray_status(p.cx), Some(TrayStatus::Attached { .. }));
            let vis: Vec<_> = super::AppIconVisibility::ALL
                .iter()
                .map(|&c| (c.label(), c))
                .collect();
            let picker = p.drop_act(
                "settings-icon-visibility",
                "Show app icon",
                &vis,
                (prefs.app_icon_visibility, dis || !attached, true),
                PriAct::SetIconVis,
            );
            p.row("Show app icon", "", picker);
        }
        let login_sw = p.sw_act(
            "settings-launch-login",
            login == LoginItem::On,
            dis || matches!(login, LoginItem::Unavailable | LoginItem::NeedsApproval),
            "Launch at login",
            PriAct::SetLoginItem,
        );
        p.info(
            "settings-launch-login",
            "Launch at login",
            caps.login_item_help_text(login),
            login_sw,
        );
        if caps.login_item_requires_system_approval && login == LoginItem::NeedsApproval {
            let b = p.b(
                "settings-open-login-items",
                "Open Login Items",
                BStyle::Ghost,
                dis,
                PriAct::OpenLoginItems,
            );
            p.row("Needs your approval in Login Items.", "", b);
        }
        let paranoid = door.paranoid.enabled;
        p.spec_sw(
            &cloak_core::ui_settings_spec::SETTING_SAVE_CHAT_HISTORY,
            !paranoid && prefs.save_chat_history.unwrap_or_default(),
            paranoid,
            dis || paranoid,
            |pr, v| pr.save_chat_history = Some(v),
        );

        let voice = self.service.voice_snapshot();
        let can_dl = crate::spheres::local::direct_downloads_allowed(
            sess.security_profile,
            sess.offline_session_enforced,
        );
        let dl_active = matches!(voice.pack_state, VoicePackState::Downloading { .. });
        let voice_btn = match &voice.pack_state {
            VoicePackState::Ready { .. } => p.jump(
                "settings-jump-voice",
                "Voice Settings…",
                SR::General,
                D::Local {
                    sub: LocalSubRoute::Voice,
                },
                dis,
            ),
            other => {
                let lbl = match other {
                    VoicePackState::NotInstalled => {
                        format!("Download ({})", Format::bytes(voice.pack_total_bytes))
                    }
                    VoicePackState::Downloading {
                        downloaded_bytes, ..
                    } => format!("Pause ({})", Format::bytes(*downloaded_bytes)),
                    VoicePackState::Paused { .. } => "Resume".into(),
                    _ => "Retry".into(),
                };
                p.btn(
                    "settings-supertonic-download",
                    lbl,
                    dis || (!dl_active && !can_dl),
                    PriAct::VoiceDl(dl_active),
                )
            }
        };
        p.sec("settings-group-voice", "Voice", Some(A::Voice));
        p.info_sw(
            "settings-read-aloud",
            "Read aloud",
            "Reads new answers aloud on this computer when Supertonic is ready and the chat is active.",
            prefs.local_voice_auto_speak,
            dis,
            |pr, v| pr.local_voice_auto_speak = v,
        );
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
                Some("Choose Normal Web and turn off Offline Session to download the voice.".into())
            }
            _ => None,
        } {
            p.note("settings-voice-note", note, true);
        }
        if !embedded {
            self.add_desktop_controls_sec(&mut p, dis);
        }
        p.sec(
            "settings-group-cross-sphere-jumps",
            "Other Workspace Controls",
            None,
        );
        for e in page_index()
            .iter()
            .filter(|e| e.pinned_in_general)
        {
            let PageTarget::Page(dest) = &e.target else { continue; };
            let click = p.cx.listener(move |t, _, w, cx| {
                t.navigate_with_return("Settings", D::Settings { sub: SR::General }, dest.clone(), w, cx)
            });
            let r = squircle_nav_row(
                e.id,
                (e.title, e.subtitle, e.sphere_label),
                e.squircle,
                narrow,
                click,
                p.cx,
            );
            p.el(r);
        }
        p.finish()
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
        if count == 0 {
            return EmptyState::padded_quiet("No matching hosts", cx);
        }
        if count > 25 || (narrow && count > 5) {
            let rh = (f32::from(cx.theme().font_size) * if narrow { 4.2 } else { 3.4 }).max(54.);
            let list = uniform_list(
                "settings-remote-hosts-virtual",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let h = &hosts[ix];
                            let info = host_row_summary(h, narrow, offline, non_loopback_ok);
                            let rm = live_removable.then(|| {
                                this.remove_host_btn(
                                    format!("host-vremove-{}", h.id),
                                    h.id.clone(),
                                    false,
                                    cx,
                                )
                            });
                            let right = h_flex()
                                .gap_2()
                                .items_center()
                                .child(UiSurface::quiet(info.meta, cx))
                                .children(rm);
                            let tip = info.tooltip;
                            VirtualList::row(
                                ("remote-host-vrow", ix),
                                rh,
                                cx.theme().border,
                                info.title,
                                Some(info.addr.into()),
                                right,
                                cx,
                            )
                            .tooltip(UiSurface::hint(tip))
                        })
                        .collect()
                }),
            )
            .size_full();
            return VirtualList::fixed(
                "settings-group-remote-hosts",
                (count.min(6) as f32) * rh + 4.,
                list,
                cx,
            )
            .flex_shrink_0()
            .into_any_element();
        }
        let rows: Vec<_> = hosts
            .iter()
            .map(|h| {
                let hid = h.id.clone();
                let info = host_row_summary(h, narrow, offline, non_loopback_ok);
                let rm = self.remove_host_btn(
                    format!("host-remove-{hid}"),
                    hid.clone(),
                    !live_removable,
                    cx,
                );
                let tip = info.tooltip;
                div()
                    .id(format!("host-info-{hid}"))
                    .min_w_0()
                    .w_full()
                    .flex_shrink_0()
                    .tooltip(UiSurface::hint(tip))
                    .child(
                        Row::new(info.title)
                            .subtitle(info.subtitle)
                            .stacked(narrow)
                            .trailing(rm)
                            .render(cx),
                    )
                    .into_any_element()
            })
            .collect();
        UiSurface::group_rows("settings-group-remote-hosts", rows, cx).into_any_element()
    }

    fn open_remote_host_form(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_settings_ui(cx, |s| {
            s.host_proto_draft = RemoteHostProtocol::Https;
            s.host_form_error = None;
            s.clear_draft(F::RemoteHostAddr);
            s.clear_draft(F::RemoteHostName);
        });
        self.open_settings_dialog("Add Remote Host", 440., false, window, cx, |this, w, cx| {
            let ui = this.settings_entry(cx).0;
            let (proto, inputs) = (ui.host_proto_draft, ui.inputs.clone());
            let err = ui.host_form_error.clone().or_else(|| ui.save_error.clone());
            let protocol = this.dropdown(
                ("host-protocol", "Protocol"),
                RemoteHostProtocol::ALL
                    .iter()
                    .map(|&p| (p.label(), p))
                    .collect(),
                (proto, false, true),
                |t, p, _, cx| {
                    t.update_settings_ui(cx, |s| {
                        s.host_proto_draft = p;
                        s.host_form_error = None;
                    })
                },
                cx,
            );
            let rows = [
                Row::custom(
                    "Label",
                    None,
                    this.native_input(F::RemoteHostName, inputs.as_ref(), true, cx),
                    cx,
                )
                .into_any_element(),
                Row::custom("Protocol", None, protocol, cx).into_any_element(),
                Row::custom(
                    "Address",
                    None,
                    this.native_input(F::RemoteHostAddr, inputs.as_ref(), true, cx),
                    cx,
                )
                .into_any_element(),
            ];
            let save = this
                .s_btn(
                    "settings-host-add-btn",
                    "Add Host",
                    !this.primary_settings_action_allowed(cx),
                    |t, w, cx| t.commit_settings_field(F::RemoteHostAddr, w, cx),
                    cx,
                )
                .primary()
                .small();
            let cancel = Btn::ghost("settings-host-cancel", "Cancel", |_, w, cx| {
                w.close_dialog(cx)
            })
            .with_variant(ButtonVariant::Default)
            .small();
            let body = ConfirmSheet::clamped_scroll("settings-add-host-scroll", w)
                .gap_2()
                .child(UiSurface::quiet(
                    "Connect to a Mac Studio, Linux GPU box, or SSH-tunneled server.",
                    cx,
                ))
                .child(UiSurface::group_rows("settings-group-add-host", rows, cx))
                .when_some(err, |d, m| {
                    d.child(PostureBanner::new(NoticeTone::ErrorRed, m).render(cx))
                })
                .into_any_element();
            let footer = ActionBar::new("settings-host-footer")
                .secondary(cancel)
                .primary(save)
                .render(cx)
                .into_any_element();
            (body, footer)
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
        let (sections, inputs) = (ui.sections.clone(), ui.inputs.clone());
        let mut hosts = effective_remote_hosts(mode, &prefs.remote_hosts);
        let (empty, filter) = (hosts.is_empty(), hosts.len() > 5);
        if filter {
            let q = ui.draft(F::RemoteHostFilter).trim().to_lowercase();
            if !q.is_empty() {
                hosts.retain(|h| {
                    h.name.to_lowercase().contains(&q) || h.address.to_lowercase().contains(&q)
                });
            }
        }
        let editable = mode == BM::Normal && !sess.locked;
        let local_only = sess.offline_session_enforced || sess.security_profile != SP::PrivateCloud;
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
        let tight = narrow || window.viewport_size().width - px(254.) < cx.theme().font_size * 30.;
        let panel = if empty {
            let msg = "Add a Cloak, Ollama, or OpenAI-compatible HTTP, HTTPS, or SSH-tunneled host \
                       to share models across machines.";
            UiSurface::group_rows(
                "settings-group-remote-hosts",
                [
                    EmptyState::new("settings-hosts-empty-state", "No Remote Hosts", msg)
                        .icon(LucideIcon::Globe)
                        .centered()
                        .render(cx)
                        .bg(cx.theme().transparent)
                        .border_0()
                        .px(px(16.))
                        .pt(px(28.))
                        .pb(px(22.))
                        .into_any_element(),
                    ActionBar::new("settings-hosts-empty-bar")
                        .padded(true)
                        .primary(add)
                        .render(cx)
                        .into_any_element(),
                ],
                cx,
            )
            .into_any_element()
        } else {
            col(8.)
                .when(filter, |c| {
                    c.child(h_flex().w_full().child(self.native_input(
                        F::RemoteHostFilter,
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
                .child(
                    ActionBar::new("settings-hosts-add-bar")
                        .primary(add)
                        .render(cx),
                )
                .into_any_element()
        };
        let mc = cx.theme().muted_foreground;
        let dev = |ic, title: &'static str, btn: Button| {
            v_flex()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .py(px(16.))
                .when(!narrow, |d| d.flex_1())
                .child(BrandMark::icon(ic, 36.).text_color(mc))
                .child(div().text_size(px(12.)).font_medium().child(title))
                .child(btn)
        };
        let mobile = self.s_jump(
            "settings-remote-pair",
            "Pair / Install…",
            SR::RemoteHosts,
            D::regents(RegentsSubRoute::Companion),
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
        let devices = h_flex()
            .w_full()
            .min_w_0()
            .when(narrow, |d| d.flex_col())
            .child(dev(LucideIcon::Smartphone, "Use on iOS & Android", mobile))
            .child(dev(LucideIcon::Monitor, "Set up another machine", guide));
        let mut p = Page::plain(
            self,
            "settings-pane-remote-hosts",
            sections,
            narrow,
            false,
            cx,
        );
        p.free_at(A::RemoteHosts, panel);
        p.sec(
            "settings-group-other-devices",
            "Install Cloak on Other Devices",
            None,
        );
        p.el(devices);
        p.finish()
    }

    fn shortcut_rec_btn(
        &self,
        id: &'static str,
        title: &'static str,
        shortcuts: &[GlobalHotkeySpec],
        recording: Option<&str>,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let active = recording == Some(id);
        let lbl = if active {
            "Press keys…".into()
        } else {
            shortcuts
                .iter()
                .find(|x| x.action_id == id)
                .map_or_else(|| "Record Shortcut".into(), |x| x.display_keys.clone())
        };
        self.s_btn(
            format!("shortcut-rec-{id}"),
            lbl,
            dis,
            move |t, w, cx| {
                t.update_settings_ui(cx, |u| {
                    u.recording_shortcut_id = (!active).then(|| id.to_owned());
                    u.shortcut_error = None;
                });
                let focus = t.settings_entry(cx).0.focus_handle.clone();
                w.focus(&focus, cx);
            },
            cx,
        )
        .accessibility_label(format!("Record Shortcut for {title}"))
        .tooltip(Format::pick(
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
        let (sections, shortcuts, recording, error) = (
            st.sections.clone(),
            prefs.shortcuts.clone(),
            st.recording_shortcut_id.clone(),
            st.shortcut_error.clone(),
        );
        let dis = self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host();
        let caps = self.service.platform_capabilities();
        let allow_clear = caps.allows_clearing_quick_bar_hotkey();
        let (status, errs) = SettingsGlobal::hotkey_status(cx);
        let tone = if status.scope == GlobalHotkeyScope::Global {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::SecurityOrange
        };
        let conflict = (!errs.is_empty()).then(|| {
            errs.iter()
                .map(|(a, m)| format!("{a}: {m}"))
                .collect::<Vec<_>>()
                .join(" · ")
        });
        let mut p = Page::with_act(
            self,
            "settings-pane-shortcuts",
            sections,
            narrow,
            false,
            Self::run_pri_act,
            cx,
        );

        if let Some(m) = error {
            p.banner(NoticeTone::SecurityOrange, "Shortcut unavailable", m);
        }
        p.sec(
            "settings-group-global-shortcuts",
            "Global Shortcuts",
            Some(A::Shortcuts),
        );
        for &(id, title, note) in &RECORDABLE_SHORTCUTS[..2] {
            let has_sc = shortcuts.iter().any(|x| x.action_id == id);
            let rec = self.shortcut_rec_btn(id, title, &shortcuts, recording.as_deref(), dis, p.cx);
            let open = p
                .btn(
                    format!("shortcut-open-{id}"),
                    "Open",
                    dis || recording.is_some(),
                    PriAct::OpenShortcut(id),
                )
                .accessibility_label(format!("Open {title}"));
            let clear = (allow_clear && id == "quick_bar" && has_sc).then(|| {
                Button::new("shortcut-clear-quick_bar")
                    .ghost()
                    .xsmall()
                    .p_0()
                    .disabled(dis || recording.is_some())
                    .accessibility_id("shortcut-clear-quick_bar")
                    .accessibility_label("Clear Shortcut")
                    .tooltip("Clear Shortcut")
                    .child(BrandMark::icon(LucideIcon::CircleX, 13.))
                    .on_click(
                        p.cx.listener(|t, _, w, cx| t.run_pri_act(PriAct::ClearQuickBar, w, cx)),
                    )
            });
            let mut c = v_flex().min_w_0().items_end().gap(px(6.)).child(
                h_flex()
                    .gap(px(6.))
                    .when(narrow, |el| el.flex_wrap())
                    .items_center()
                    .child(rec)
                    .children(clear)
                    .child(open),
            );
            if allow_clear && id == "quick_bar" && !has_sc {
                let b1 = p.btn(
                    "shortcut-use-option-space",
                    "Use ⌥Space",
                    dis || recording.is_some(),
                    PriAct::QuickBarPreset(false),
                );
                let b2 = p.btn(
                    "shortcut-use-cmd-shift-k",
                    "Use ⌘⇧K",
                    dis || recording.is_some(),
                    PriAct::QuickBarPreset(true),
                );
                c = c.child(Btn::pair(b1, b2));
            }
            p.info(id, title, note, c);
        }

        let &(pid, ptitle, pnote) = &RECORDABLE_SHORTCUTS[2];
        let pbtn = self.shortcut_rec_btn(pid, ptitle, &shortcuts, recording.as_deref(), dis, p.cx);
        p.sec("settings-group-app-shortcuts", "App & Chat Shortcuts", None);
        p.keys(APP_SHORTCUT_TOP);
        p.info(pid, ptitle, pnote, pbtn);
        p.keys(APP_SHORTCUT_BOTTOM);

        if caps.app_intents {
            let kb = p.btn(
                "settings-keyboard-shortcuts",
                "Keyboard Shortcuts…",
                dis,
                PriAct::OpenKbPrefs,
            );
            p.sec("settings-group-services", "macOS Integration", None);
            p.info(
                "settings-services",
                "Services & Apple Shortcuts",
                "View the Services and keyboard shortcuts installed on this Mac.",
                kb,
            );
        }
        p.sec("settings-group-guide-shortcuts", "", None);
        p.keys(&[
            ("Open Cloak Guide", "F1", "F1"),
            ("Close Review or Help", "Esc", "Esc"),
        ]);
        if let Some(m) = conflict {
            p.banner(NoticeTone::SecurityOrange, "OS Global Hotkey Conflict", m);
        }
        let badge = StatusPill::label(status.status_label, tone, p.cx)
            .id("settings-hotkey-backend-status")
            .test_support();
        let rst = p.b(
            "shortcut-reset-defaults",
            "Reset Defaults",
            BStyle::Ghost,
            dis,
            PriAct::ResetShortcuts,
        );
        p.sec("settings-group-hotkey-backend", "", None);
        p.row("Global Hotkey Delivery", status.detail, badge);
        p.row(
            "Reset Global Shortcuts",
            "Restores Quick Bar, Command Wheel, and Pop-Out Chat to platform defaults.",
            rst,
        );
        p.finish()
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
        self.update_settings_ui(cx, |s| s.last_notification_test = Some((cat, msg.into())));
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
                        let m = Format::pick(
                            res.is_ok(),
                            "Sent the test notification to the system.",
                            "Couldn’t send the test. Check notification permissions.",
                        );
                        this.update_settings_ui(cx, |s| {
                            s.last_notification_test = Some((cat, m.into()))
                        });
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn render_tab_notifications(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (sections, prefs) = (st.sections.clone(), prefs.clone());
        let last_test = st
            .last_notification_test
            .clone()
            .and_then(|(k, t)| (k == "general").then_some(t));
        let (enabled, dis) = (prefs.allow_notifications, self.is_any_break_ui_active(cx));
        let test_dis = !enabled
            || self.session.read(cx).locked
            || dis
            || self.service.has_external_readonly_host();
        let mut p = Page::with_act(
            self,
            "settings-pane-notifications",
            sections,
            false,
            false,
            Self::run_pri_act,
            cx,
        );
        p.sec(
            "settings-group-notif-master",
            "General",
            Some(A::Notifications),
        );
        p.info_sw(
            "notif-master",
            "Allow Notifications",
            "Master switch for all Cloak desktop banners.",
            enabled,
            dis,
            |pr, v| pr.allow_notifications = v,
        );
        p.info_sw(
            "notif-sound",
            "Play notification sound",
            "Use the system alert chime when Cloak delivers a banner.",
            prefs.play_notification_sound,
            !enabled || dis,
            |pr, v| pr.play_notification_sound = v,
        );
        p.sec("settings-group-notif-cats", "Categories", None);
        for &(id, t, h, g, s) in NOTIF_CATEGORIES {
            p.info_sw(id, t, h, g(&prefs), !enabled || dis, s);
        }
        let btn = p.btn(
            "notif-send-test",
            "Send Test Notification",
            test_dis,
            PriAct::SendTestNotif,
        );
        let bar = ActionBar::new("settings-notif-test-bar")
            .maybe_leading(last_test.map(|s| muted(12., s, p.cx).into_any_element()))
            .secondary(btn)
            .padded(true)
            .render(p.cx);
        p.sec("settings-group-notif-test", "", None);
        p.el(bar);
        p.finish()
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

struct HostRowSummary {
    title: String,
    addr: String,
    meta: String,
    subtitle: String,
    tooltip: String,
}

fn host_row_summary(
    h: &RemoteHostEntry,
    narrow: bool,
    offline: bool,
    non_loopback_ok: bool,
) -> HostRowSummary {
    let max_chars = if narrow { 21 } else { 52 };
    let raw = h
        .address
        .split_once("://")
        .map_or(h.address.as_str(), |(_, a)| a);
    let addr = Format::middle_truncate(raw, if narrow { 30 } else { max_chars });
    let title = Format::middle_truncate(&h.name, max_chars);
    let models = h
        .detected_models
        .map(|n| Format::plural(n, "model", "models"));
    let blocked = !h.is_loopback() && !non_loopback_ok;
    let status = if blocked {
        Format::pick(offline, " · Offline", " · Blocked")
    } else {
        ""
    };
    let proto = h.protocol.label();
    let meta = format!(
        "{proto} · {}{status}",
        models.as_deref().unwrap_or("Unchecked")
    );
    let base = match &models {
        Some(m) => format!("{proto} · {addr} · {m}"),
        None => format!("{proto} · {addr}"),
    };
    let note = blocked
        .then(|| {
            Format::pick(
                offline,
                "Unavailable during an offline session.",
                "Choose Normal Web in General to connect to remote hosts.",
            )
            .to_owned()
        })
        .or_else(|| h.status_note.clone());
    let subtitle = match note {
        Some(n) => format!("{base} — {n}"),
        None => base,
    };
    let mut tooltip = format!("{}\n{}\n{meta}", h.name, h.address);
    if blocked && !offline {
        tooltip.push_str("\nChoose Normal Web in General to connect.");
    }
    HostRowSummary {
        title,
        addr,
        meta,
        subtitle,
        tooltip,
    }
}

fn profile_summary(profile: SP, offline: bool) -> &'static str {
    if offline {
        return "Offline Session blocks network connections until you turn it off.";
    }
    match profile {
        SP::LocalOnly => {
            "Use models on this device. Cloud services and external downloads are off."
        }
        SP::AnonCloud => {
            "Use local models and anonymous cloud services over Tor. Direct updates are paused."
        }
        SP::PrivateCloud => {
            "Every mode. Each cloud provider keeps its own protections and payment."
        }
    }
}
