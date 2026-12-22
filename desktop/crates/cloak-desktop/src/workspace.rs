//! Main GPUI Kit 1.0 workspace shell, sidebar navigation, top status bar, and event-driven
//! service wakeup loop (zero 250ms polling timers, zero AB-BA subscriber/service lock inversions).

use crate::onboarding::{OnboardingInit, OnboardingState};
use crate::spheres::chat::saved_work::{CloseWindow, SavedWork, ShowSettings, request_quit};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{
    AppSession, ChatStore, CloakSphere, FundsStore, HostReadOnlyStore, InboxStore,
    PreferencesStore, ReviewSession,
};
use crate::window_frame::{MAIN_WINDOW_FRAME, PersistedWindowFrame, save_window_frame_atomic};
use cloak_core::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::door_gateway::{DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_desktop_service::{
    ContextPermissionPromptDto, DesktopService, EventSubscriber, LifecycleEvent,
    OfflineGuideCatalog, ServiceEventKind, SingleInstanceLock, TrayMenuAction,
};
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, RegentsSubRoute, ShellCommand};
use cloak_platform::{
    NativeNotificationSink, NativeTrayConfig, NativeTrayHandle, PlatformError, TrayAction,
    TrayMenuState, TrayStatus, evaluate_signed_updater_gate,
};
use cloak_preferences::{PreferenceStatus, ResolveRequest};
use cloak_ui_kit::{
    AgentDetailsSpec, BreakUiMode, ElementTier, INPUT_MAX_NAME, INPUT_MAX_PATH, LucideIcon,
    NoticeTone, SHOW_BREAK_UI, agent_details_badge, agent_details_tooltip_text,
    bind_break_ui_window_eviction, break_ui_mode_for, break_ui_toolbar, cap_input_len,
    capped_input, lucide_icon, quiet_value, regents_crown_mark, set_break_ui_mode_for, toggle_btn,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wallet_clear_sign_core::ReviewSemantics;

const MAX_ACTIVATIONS_PER_WAKE: usize = 64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum LayoutTier {
    Compact,
    Medium,
    Wide,
}

impl LayoutTier {
    pub(crate) fn from_viewport(width: Pixels, rem_size: Pixels) -> Self {
        let scale = (f32::from(rem_size) / 16.0).max(1.0);
        let effective_width = f32::from(width) / scale;
        if effective_width < 640.0 {
            Self::Compact
        } else if effective_width < 1024.0 {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    fn rail_width(self, compact: bool) -> f32 {
        match self {
            Self::Compact => 184.,
            Self::Medium => 56.,
            Self::Wide if compact => 64.,
            Self::Wide => 72.,
        }
    }

    pub(crate) fn is_compact(self) -> bool {
        self == Self::Compact
    }

    pub(crate) fn is_narrow(self) -> bool {
        self != Self::Wide
    }
}

const CLOAKDOOR_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "workspace.cloakdoor.status",
    tier: ElementTier::Action,
    boundary: "Loopback-only gateway (127.0.0.1); enforces SecurityProfile and PolicyEpoch",
    mcp_tools: &[
        "cloak_get_profile",
        "cloak_get_projects",
        "cloak_search_library",
    ],
};

const SECURITY_PROFILE_AGENT_SPEC: AgentDetailsSpec = AgentDetailsSpec {
    element_id: "workspace.security_profile",
    tier: ElementTier::Action,
    boundary: "Global posture switch; read-only for agents (modifySecurityPosture blocked)",
    mcp_tools: &["cloak_get_profile"],
};

pub(crate) fn is_headless_cli_probe() -> bool {
    const PROBE_FLAGS: &[&str] = &[
        "--smoke-window-json",
        "--perf-bench-json",
        "--wait-for-activation-json",
        "--bundle-probe-json",
        "--fixture-pilot",
    ];
    std::env::args_os().skip(1).any(|arg| {
        let s = arg.to_string_lossy();
        PROBE_FLAGS
            .iter()
            .any(|flag| s == *flag || s.starts_with(&format!("{flag}=")))
    })
}

#[derive(Default)]
struct StartupNativeHotkeysGlobal {
    targets: BTreeMap<WindowId, (AnyWindowHandle, WeakEntity<WorkspaceWindow>)>,
    task: Option<Task<()>>,
}

impl Global for StartupNativeHotkeysGlobal {}

#[derive(Default)]
struct NotificationDedupeGlobal {
    last_reply_seq: u64,
}

impl Global for NotificationDedupeGlobal {}

/// Returns any currently alive `WorkspaceWindow` entity so app-global async tasks (such as an
/// in-flight update download) continue completing after the initiating window closes.
pub(crate) fn any_workspace_entity(cx: &App) -> Option<Entity<WorkspaceWindow>> {
    cx.try_global::<StartupNativeHotkeysGlobal>()
        .and_then(|g| g.targets.values().find_map(|(_, weak)| weak.upgrade()))
}

pub(crate) fn pick_live_workspace_target(
    cx: &mut App,
) -> Option<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)> {
    let targets: Vec<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)> = cx
        .try_global::<StartupNativeHotkeysGlobal>()
        .map(|g| g.targets.values().cloned().collect())
        .unwrap_or_default();
    let live: Vec<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)> = targets
        .into_iter()
        .filter(|(h, weak)| weak.upgrade().is_some() && cx.update_window(*h, |_, _, _| ()).is_ok())
        .collect();
    live.iter()
        .find(|(h, _)| {
            cx.update_window(*h, |_, w, _| w.is_window_active())
                .unwrap_or(false)
        })
        .or_else(|| live.first())
        .cloned()
}

/// Returns whether any `WorkspaceWindow` is already registered and alive (including mid-open
/// windows whose builder ran before `MainWindowRegistry.active` was populated).
pub fn has_live_workspace_window(cx: &mut App) -> bool {
    pick_live_workspace_target(cx).is_some()
}

#[derive(Default)]
struct PendingTrayActionGlobal(Option<TrayAction>);

impl Global for PendingTrayActionGlobal {}

type ClosedWindowTrayHandler = Arc<dyn Fn(TrayAction, &mut App) + Send + Sync>;

#[derive(Default)]
struct ClosedWindowTrayHandlerGlobal(Option<ClosedWindowTrayHandler>);

impl Global for ClosedWindowTrayHandlerGlobal {}

/// Registers (or clears) the foreground callback invoked when a native tray action arrives with
/// zero live `WorkspaceWindow` instances. Routing through `tray_task` avoids dual-channel races.
pub fn set_closed_window_tray_handler(handler: Option<ClosedWindowTrayHandler>, cx: &mut App) {
    if handler.is_none() && !cx.has_global::<ClosedWindowTrayHandlerGlobal>() {
        return;
    }
    cx.default_global::<ClosedWindowTrayHandlerGlobal>().0 = handler;
}

/// Stores (or clears) a tray action waiting for a reopened `WorkspaceWindow`.
pub fn set_pending_tray_action(action: Option<TrayAction>, cx: &mut App) {
    if action.is_none() && !cx.has_global::<PendingTrayActionGlobal>() {
        return;
    }
    cx.default_global::<PendingTrayActionGlobal>().0 = action;
}

/// Takes and clears any queued tray action for replay after reopening `WorkspaceWindow`.
pub fn take_pending_tray_action(cx: &mut App) -> Option<TrayAction> {
    cx.try_global::<PendingTrayActionGlobal>()
        .and_then(|g| g.0)
        .and_then(|_| cx.default_global::<PendingTrayActionGlobal>().0.take())
}

/// Dispatches a native tray action once on the GPUI foreground context, flushing any queued
/// closed-window action in FIFO order before `action` when a live window exists.
pub fn dispatch_tray_action_on_app(action: TrayAction, cx: &mut App) {
    if let Some((target_handle, target_ent)) = pick_live_workspace_target(cx) {
        let queued = take_pending_tray_action(cx);
        let _ = cx.update_window(target_handle, |_, window, cx| {
            let _ = target_ent.update(cx, |this, cx| {
                if let Some(prev) = queued {
                    this.dispatch_native_tray_action(prev, window, cx);
                }
                this.dispatch_native_tray_action(action, window, cx);
            });
        });
    } else if let Some(handler) = cx
        .try_global::<ClosedWindowTrayHandlerGlobal>()
        .and_then(|g| g.0.clone())
    {
        handler(action, cx);
    } else if action == TrayAction::Quit {
        set_pending_tray_action(None, cx);
        crate::updater::cancel_active_update(None, cx);
        teardown_native_tray(cx);
        if !cfg!(test) {
            cx.quit();
        }
    } else if action == TrayAction::LockNow {
        set_pending_tray_action(None, cx);
        crate::updater::cancel_active_update(None, cx);
    } else {
        cx.activate(true);
    }
}

struct NativeTrayGlobal {
    icons: crate::spheres::settings::AppIconVisibility,
    handle: Option<Arc<NativeTrayHandle>>,
    status: TrayStatus,
    last_state: Option<TrayMenuState>,
    _task: Option<Task<()>>,
}

impl Global for NativeTrayGlobal {}

/// Removes the live OS menu bar / system tray handle cleanly on app exit.
pub fn teardown_native_tray(cx: &mut App) {
    set_closed_window_tray_handler(None, cx);
    if cx.has_global::<NativeTrayGlobal>() {
        cx.update_global::<NativeTrayGlobal, _>(|g, _| {
            g._task = None;
            g.handle = None;
            g.last_state = None;
        });
    }
}

pub(crate) fn native_tray_status(cx: &App) -> Option<TrayStatus> {
    cx.try_global::<NativeTrayGlobal>()
        .map(|g| g.status.clone())
}

pub(crate) fn apply_app_icons(icons: crate::spheres::settings::AppIconVisibility, cx: &mut App) {
    use crate::spheres::settings::AppIconVisibility::{DockOnly, MenuBarOnly};
    use gpui_kit::ActivationPolicy;

    if !cloak_platform::PlatformCapabilities::current().app_icon_visibility_control {
        return;
    }
    let Some(tray) = cx.try_global::<NativeTrayGlobal>() else {
        return;
    };
    if tray.icons == icons || !matches!(tray.status, TrayStatus::Attached { .. }) {
        return;
    }
    let Some(handle) = &tray.handle else { return };
    handle.set_visible(icons != DockOnly);
    let was_accessory = tray.icons == MenuBarOnly;
    cx.global_mut::<NativeTrayGlobal>().icons = icons;
    if icons == MenuBarOnly {
        cx.set_activation_policy(ActivationPolicy::Accessory);
    } else if was_accessory {
        cx.set_activation_policy(ActivationPolicy::Regular);
        cx.activate(true);
    }
}

struct RailItemSpec {
    id: &'static str,
    label: &'static str,
    icon: AnyElement,
    selected: bool,
    compact: bool,
    layout: LayoutTier,
    badge: Option<(usize, Hsla)>,
    unread_dot: bool,
}

fn rail_item_button(
    spec: RailItemSpec,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let RailItemSpec {
        id,
        label,
        icon,
        selected,
        compact,
        layout,
        badge,
        unread_dot,
    } = spec;
    let vertical = layout == LayoutTier::Wide;
    let icon_only = layout == LayoutTier::Medium;
    let primary = cx.theme().primary;
    let label_color = if selected {
        cx.theme().sidebar_accent_foreground
    } else {
        cx.theme().sidebar_foreground
    };

    let icon_box = div()
        .relative()
        .w(px(26.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
        .when_some(badge.filter(|(n, _)| *n > 0), |el, (count, color)| {
            let text = if count > 99 {
                "99+".to_owned()
            } else {
                count.to_string()
            };
            el.child(
                div()
                    .absolute()
                    .top(px(-3.))
                    .right(px(-6.))
                    .px(px(4.))
                    .py(px(0.5))
                    .rounded_full()
                    .bg(color)
                    .text_color(rgb(0xFFFFFF))
                    .text_size(px(9.))
                    .font_semibold()
                    .child(text),
            )
        })
        .when(badge.is_none_or(|(n, _)| n == 0) && unread_dot, |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .right(px(-3.))
                    .size(px(7.))
                    .rounded_full()
                    .bg(primary),
            )
        });

    let content = h_flex()
        .w_full()
        .items_center()
        .rounded(px(10.))
        .when(vertical, |row| {
            row.flex_col().justify_center().h(px(52.)).gap(px(3.))
        })
        .when(icon_only, |row| {
            row.justify_center().h(px(if compact { 32. } else { 36. }))
        })
        .when(layout.is_compact(), |row| {
            row.px_2().gap_2().py(px(if compact { 4. } else { 6. }))
        })
        .when(selected, |row| {
            row.bg(cx.theme().sidebar_accent)
                .border(px(0.75))
                .border_color(primary.opacity(0.34))
        })
        .child(icon_box)
        .children((!icon_only).then(|| {
            div()
                .text_sm()
                .when(vertical, |d| d.text_size(px(10.)).line_height(px(12.)))
                .when(selected, |d| d.font_semibold())
                .when(!selected, |d| d.font_medium())
                .text_color(label_color)
                .truncate()
                .child(label)
        }));

    Button::new(id)
        .ghost()
        .aria_selected(selected)
        .w_full()
        .h_auto()
        .p_0()
        .border_0()
        .rounded(px(10.))
        .accessibility_id(id)
        .accessibility_label(label)
        .when(icon_only, |b| b.tooltip(label))
        .on_click(on_click)
        .child(content)
}

pub struct WorkspaceWindow {
    pub(crate) service: DesktopService,
    pub(crate) window_id: String,
    pub(crate) settings_presentation: crate::spheres::settings::Presentation,
    pub(crate) window_focus: FocusHandle,
    pub(crate) review_heading_focus: FocusHandle,
    pub(crate) active_sphere: CloakSphere,
    pub(crate) session: Entity<AppSession>,
    pub(crate) inbox: Entity<InboxStore>,
    pub(crate) funds: Entity<FundsStore>,
    pub(crate) chat: Entity<ChatStore>,
    pub(crate) prefs: Entity<PreferencesStore>,
    pub(crate) host_readonly: Entity<HostReadOnlyStore>,
    pub(crate) active_review: Option<ReviewSession>,
    pub(crate) active_context_prompt: Option<ContextPermissionPromptDto>,
    pub(crate) context_prompt_focus: [FocusHandle; 4],
    context_prompt_restore: Option<(uuid::Uuid, FocusHandle)>,
    pub(crate) chat_input: Entity<TextareaState>,
    pub(crate) saved_work: Entity<SavedWork>,
    last_locked_title_cleared: bool,
    lock_teardown_applied: bool,
    pub(crate) amount_input: Entity<InputState>,
    pub(crate) candidate_input: Entity<InputState>,
    pub(crate) help_search_input: Entity<InputState>,
    pub(crate) active_candidate_id: Option<uuid::Uuid>,
    pub(crate) instance_lock: Option<Arc<SingleInstanceLock>>,
    pub(crate) help_open: bool,
    pub(crate) help_catalog: OfflineGuideCatalog,
    pub(crate) help_active_key: String,
    pub(crate) help_back_stack: Vec<String>,
    pub(crate) help_forward_stack: Vec<String>,
    pub(crate) help_link_notice: Option<String>,
    subscriber: Arc<Mutex<EventSubscriber>>,
    first_frame_probe: Option<(Instant, Arc<Mutex<Option<f64>>>)>,
    frame_count: u64,
    pending_resync_retry: bool,
    resync_retry_task: Option<Task<()>>,
    pub(crate) presence_request_gen: u64,
    pub(crate) pending_presence_task: Option<Task<()>>,
    pub(crate) rail_peek_open: bool,
    rail_peek_focus: FocusHandle,
    pub(crate) return_link: Option<(String, CloakDestination)>,
    pub(crate) chat_sidebar_toggle_seq: u64,
    has_unread_answer: bool,
    last_seen_reply_seq: u64,
    last_notified_reply_seq: u64,
    last_window_active: bool,
    entered_chat_on_first_click: bool,
    traffic_inspector_open: bool,
    agents_popover_open: bool,
    pub(crate) onboarding: OnboardingState,
    door_action_gen: u64,
    door_cover_gen: u64,
    door_rewrite_gen: u64,
    door_spend_gen: u64,
    _subscriptions: Vec<Subscription>,
    _stream_task: Option<Task<()>>,
}

impl WorkspaceWindow {
    pub fn new(
        service: DesktopService,
        window_id: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_first_frame_probe(service, window_id, None, None, window, cx)
    }

    pub fn new_with_first_frame_probe(
        service: DesktopService,
        window_id: impl Into<String>,
        first_frame_probe: Option<(Instant, Arc<Mutex<Option<f64>>>)>,
        instance_lock: Option<Arc<SingleInstanceLock>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let window_id: String = window_id.into();
        let snap = service.snapshot().expect("initial service snapshot");
        let subscriber = service.subscribe(64);
        let wakeup_rx = subscriber
            .lock()
            .expect("subscriber lock")
            .wakeup_receiver();
        if let Some(lock) = &instance_lock {
            let _ = service.attach_instance_lock(Arc::clone(lock));
            if lock.has_pending_activation_signals()
                && let Ok(sub) = subscriber.lock()
            {
                sub.rearm_wakeup();
            }
        }

        let session = cx.new(|_| AppSession::from_snapshot(&snap));
        let inbox = cx.new(|_| {
            let mut s = InboxStore::default();
            s.apply_snapshot(&snap);
            s
        });
        let funds = cx.new(|_| FundsStore::from_snapshot(&snap));
        let chat = cx.new(|_| ChatStore::new(service.chat_state()));
        let pref_doc = service.preferences_snapshot();
        let pref_req = ResolveRequest::for_local_agent(pref_doc.active_agent_guide_id.clone());
        let pref_preview = service.preview_preferences_for(&pref_req).ok();
        let initial_candidate = pref_doc
            .items
            .iter()
            .find(|i| i.status == PreferenceStatus::Pending)
            .map(|i| (i.id, i.text.clone()));
        let active_candidate_id = initial_candidate.as_ref().map(|(id, _)| *id);
        let initial_candidate_text = initial_candidate.map(|(_, t)| t).unwrap_or_default();
        let prefs = cx.new(|_| PreferencesStore::new(pref_doc, pref_preview));
        let host_snap = service.readonly_host_snapshot();
        let tray_snap = service
            .tray_status_projection()
            .expect("initial tray projection");
        let tray_snap_for_init = tray_snap.profile_label.clone();
        let host_readonly = cx.new(|_| HostReadOnlyStore::new(host_snap, tray_snap));

        let chat_input = SavedWork::composer(window, cx);
        let initial_tid = service.workspace_agent_snapshot().active_thread_id;
        let saved_work = SavedWork::attach(
            service.clone(),
            chat_input.clone(),
            &initial_tid,
            false,
            window,
            cx,
        );
        let amount_input =
            cx.new(|cx| capped_input(window, cx, "Verify exact decimal (e.g. 25.000001)", 64));
        let candidate_input = cx.new(|cx| {
            let mut st = cap_input_len(
                InputState::new(window, cx).placeholder("Edit preference text before saving..."),
                INPUT_MAX_PATH,
            );
            if !initial_candidate_text.is_empty() {
                st.set_value(initial_candidate_text, window, cx);
            }
            st
        });
        let help_search_input =
            cx.new(|cx| capped_input(window, cx, "Search Cloak Guide offline...", INPUT_MAX_NAME));
        let help_catalog = OfflineGuideCatalog::bundled();
        let help_active_key = help_catalog
            .pages
            .first()
            .map(|p| p.key.clone())
            .unwrap_or_else(|| "cloak".into());

        let amount_sub = cx.subscribe_in(
            &amount_input,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let raw = state.read(cx).value().to_string();
                    if let Some(review) = this.active_review.as_mut() {
                        let decimals = match &review.projection.plan.semantics {
                            ReviewSemantics::EvmTransfer { amount, .. } => amount.decimals,
                            _ => 6,
                        };
                        review.update_checked_amount_input(&raw, decimals);
                    }
                    cx.notify();
                }
            },
        );

        let sw_close = saved_work.clone();
        let svc_close = service.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let allow = sw_close.update(cx, |e, cx| e.close(window, cx));
            if allow
                && !cfg!(test)
                && !svc_close.is_fixture_mode()
                && !is_headless_cli_probe()
                && let Some(frame) = PersistedWindowFrame::capture_windowed(window, cx)
            {
                save_window_frame_atomic(&svc_close.data_dir(), MAIN_WINDOW_FRAME, &frame);
            }
            allow
        });

        let my_win_handle = window.window_handle();
        let my_win_id = my_win_handle.window_id();
        if !cx.has_global::<StartupNativeHotkeysGlobal>() {
            cx.set_global(StartupNativeHotkeysGlobal::default());
        }
        let my_weak_hotkey = cx.weak_entity();
        cx.update_global::<StartupNativeHotkeysGlobal, _>(|g, _| {
            g.targets.insert(my_win_id, (my_win_handle, my_weak_hotkey));
        });
        let hotkeys_disabled = std::env::var_os("CLOAK_DISABLE_NATIVE_HOTKEYS")
            .is_some_and(|v| !v.is_empty() && v != "0");
        if !cfg!(test)
            && !service.is_fixture_mode()
            && !is_headless_cli_probe()
            && !hotkeys_disabled
        {
            let db_path = service.db_path();
            if let Some(rx) =
                crate::spheres::settings::init_native_hotkeys(&window_id, &db_path, cx)
            {
                let hotkey_task = cx.spawn(async move |_weak_self, cx| {
                    while let Ok(ev) = rx.recv().await {
                        let action_id = ev.action_id;
                        cx.update(|cx| {
                            if crate::spheres::settings::handle_native_hotkey_while_recording(
                                &action_id, cx,
                            ) {
                                return;
                            }
                            if action_id == "pop_out_chat"
                                && crate::spheres::chat::popout::dock_focused_popout_if_active(cx)
                            {
                                return;
                            }
                            let Some(targets) = cx
                                .try_global::<StartupNativeHotkeysGlobal>()
                                .map(|g| g.targets.values().cloned().collect::<Vec<_>>())
                            else {
                                return;
                            };
                            let chosen = targets
                                .iter()
                                .find(|(h, _)| {
                                    cx.update_window(*h, |_, w, _| w.is_window_active())
                                        .unwrap_or(false)
                                })
                                .or_else(|| targets.first())
                                .cloned();
                            let Some((target_handle, target_ent)) = chosen else {
                                return;
                            };
                            let _ = cx.update_window(target_handle, |_, window, cx| {
                                cx.activate(true);
                                window.activate_window();
                                let _ = target_ent.update(cx, |this, cx| {
                                    if !this.session.read(cx).locked && !this.onboarding.modal_open
                                    {
                                        let _ =
                                            this.dispatch_shortcut_action(&action_id, window, cx);
                                    }
                                });
                            });
                        });
                    }
                });
                cx.update_global::<StartupNativeHotkeysGlobal, _>(|g, _| {
                    g.task = Some(hotkey_task);
                });
            }
        }
        let allow_native_tray = !cfg!(test)
            && !service.is_fixture_mode()
            && !is_headless_cli_probe()
            && !service.has_external_readonly_host()
            && std::env::var_os("CLOAK_DISABLE_NATIVE_TRAY").is_none();
        if allow_native_tray && !cx.has_global::<NativeTrayGlobal>() {
            let ident = crate::updater::current_bundle_identity(cx);
            let door = service.door_gateway_snapshot();
            let initial_state =
                build_tray_menu_state_from(&door, session.read(cx), &tray_snap_for_init, None);
            let cfg = NativeTrayConfig {
                bundle_id: ident.bundle_id,
                display_name: ident.display_name,
                dev_letter: ident.dev_letter,
                is_dev: ident.is_dev,
                initial_state: initial_state.clone(),
            };
            let (tx, rx) = smol::channel::bounded::<TrayAction>(32);
            let handle = Arc::new(NativeTrayHandle::attach(
                cfg,
                Arc::new(move |action| {
                    let _ = tx.try_send(action);
                }),
            ));
            let status = handle.status();
            let tray_task = cx.spawn(async move |_weak, cx| {
                while let Ok(action) = rx.recv().await {
                    cx.update(|cx| dispatch_tray_action_on_app(action, cx));
                }
            });
            cx.set_global(NativeTrayGlobal {
                icons: crate::spheres::settings::AppIconVisibility::DockAndMenuBar,
                handle: Some(handle),
                status,
                last_state: Some(initial_state),
                _task: Some(tray_task),
            });
        } else if allow_native_tray {
            let door = service.door_gateway_snapshot();
            let avail = crate::updater::updater_available_version(cx);
            let next =
                build_tray_menu_state_from(&door, session.read(cx), &tray_snap_for_init, avail);
            apply_native_tray_state(next, cx);
        }

        if !cfg!(test)
            && !service.is_fixture_mode()
            && !is_headless_cli_probe()
            && !service.has_external_readonly_host()
            && std::env::var_os("CLOAK_DISABLE_DOOR_AUTOSTART").is_none()
        {
            let db_path = service.db_path();
            let (boot_port, spend_enabled, daily_cap, monthly_cap, per_call_cap, rewrite_mode) =
                Self::settings_door_bootstrap_prefs(&window_id, &db_path, cx);
            let svc_boot = service.clone();
            crate::integration_shell::spawn_bg_apply(
                cx,
                move || {
                    let _ = svc_boot.door_gateway_bootstrap(
                        boot_port,
                        spend_enabled,
                        daily_cap,
                        monthly_cap,
                        per_call_cap,
                        rewrite_mode,
                    );
                },
                |this, (), cx| {
                    this.refresh_all_stores(cx);
                    cx.notify();
                },
            );
        }
        let weak_close = cx.weak_entity();
        let close_win_key = window_id.clone();
        let close_svc = service.clone();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == my_win_id {
                let mut no_windows_left = false;
                if cx.has_global::<StartupNativeHotkeysGlobal>() {
                    no_windows_left =
                        cx.update_global::<StartupNativeHotkeysGlobal, bool>(|g, _| {
                            g.targets.remove(&closed_id);
                            g.targets.is_empty()
                        });
                }
                if no_windows_left {
                    crate::updater::cancel_active_update(None, cx);
                    let _ = close_svc.handle_lifecycle_event(LifecycleEvent::WindowClosed);
                    close_svc.teardown_custody_sidecars("Last workspace window closed");
                    crate::spheres::settings::SettingsGlobal::on_hard_lock(cx);
                }
                crate::spheres::settings::evict_kv_toggle_state(&close_win_key, cx);
                let weak = weak_close.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this._stream_task = None;
                        this.resync_retry_task = None;
                        this.cancel_pending_presence_task(None);
                        this.teardown_private_funds_on_leave(cx);
                        this.purge_shell_overlays_on_lock_event(cx);
                    });
                });
            }
        });

        // Purely event-driven wakeup loop (zero 250ms/100ms idle polling!).
        let stream_task = cx.spawn(async move |weak_self, cx| {
            while wakeup_rx.recv().await.is_ok() {
                let keep_going = cx.update_window(my_win_handle, |_, window, cx| {
                    let is_active = window.is_window_active();
                    weak_self.update(cx, |this, cx| {
                        this.last_window_active = is_active;
                        this.drain_service_events(cx);
                        let mut drained = 0usize;
                        while drained < MAX_ACTIVATIONS_PER_WAKE
                            && this.poll_activation_signal(window, cx)
                        {
                            drained += 1;
                        }
                        if drained == MAX_ACTIVATIONS_PER_WAKE
                            && this
                                .instance_lock
                                .as_ref()
                                .is_some_and(|lock| lock.has_pending_activation_signals())
                            && let Ok(sub) = this.subscriber.lock()
                        {
                            sub.rearm_wakeup();
                        }
                    })
                });
                if !matches!(keep_going, Ok(Ok(()))) {
                    break;
                }
            }
        });

        let window_focus = cx.focus_handle();
        let review_heading_focus = cx.focus_handle();
        window.focus(&window_focus, cx);

        let initial_reply_seq = service.workspace_completed_assistant_replies();
        bind_break_ui_window_eviction(&window_id, window, cx);
        let init_db_path = service.db_path();
        Self::bind_settings_window_eviction(
            &window_id,
            &init_db_path,
            cx.weak_entity(),
            window,
            cx,
        );
        crate::spheres::settings::apply_appearance(&window_id, &init_db_path, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            crate::spheres::settings::sync_system_appearance(
                &this.window_id,
                &this.service.db_path(),
                window,
                cx,
            );
        })
        .detach();
        let (onboarding_completed, tour_dismissed, settings_break_ui, prefs_load_error) =
            Self::settings_onboarding_state_for(&window_id, &init_db_path, cx);
        let onboarding = OnboardingState::initial(OnboardingInit {
            completed: onboarding_completed,
            tour_dismissed,
            read_only_host: service.has_external_readonly_host(),
            fixture_mode: service.is_fixture_mode(),
            headless_cli_probe: is_headless_cli_probe(),
            locked: snap.locked,
            break_ui_active: settings_break_ui,
            prefs_load_error,
        });
        let active_context_prompt =
            if !snap.locked && break_ui_mode_for(&window_id, cx) == BreakUiMode::Normal {
                service.active_context_permission_prompt()
            } else {
                None
            };
        Self {
            service,
            window_id,
            settings_presentation: Default::default(),
            window_focus,
            review_heading_focus,
            active_sphere: CloakSphere::Apps,
            session,
            inbox,
            funds,
            chat,
            prefs,
            host_readonly,
            active_review: None,
            active_context_prompt,
            context_prompt_focus: std::array::from_fn(|_| cx.focus_handle()),
            context_prompt_restore: None,
            chat_input,
            saved_work,
            last_locked_title_cleared: false,
            lock_teardown_applied: false,
            amount_input,
            candidate_input,
            help_search_input,
            active_candidate_id,
            instance_lock,
            help_open: false,
            help_catalog,
            help_active_key,
            help_back_stack: Vec::new(),
            help_forward_stack: Vec::new(),
            help_link_notice: None,
            subscriber,
            first_frame_probe,
            frame_count: 0,
            pending_resync_retry: false,
            resync_retry_task: None,
            presence_request_gen: 0,
            pending_presence_task: None,
            rail_peek_open: false,
            rail_peek_focus: cx.focus_handle(),
            return_link: None,
            chat_sidebar_toggle_seq: 0,
            has_unread_answer: false,
            last_seen_reply_seq: initial_reply_seq,
            last_notified_reply_seq: initial_reply_seq,
            last_window_active: true,
            entered_chat_on_first_click: false,
            traffic_inspector_open: false,
            agents_popover_open: false,
            onboarding,
            door_action_gen: 0,
            door_cover_gen: 0,
            door_rewrite_gen: 0,
            door_spend_gen: 0,
            _subscriptions: vec![amount_sub, close_sub],
            _stream_task: Some(stream_task),
        }
    }

    pub(crate) fn sync_native_tray_state(&self, cx: &mut App) {
        if !cx.has_global::<NativeTrayGlobal>() {
            return;
        }
        let door = self.service.door_gateway_snapshot();
        let sess = self.session.read(cx);
        let profile_label = self.host_readonly.read(cx).tray.profile_label.clone();
        let avail = crate::updater::updater_available_version(cx);
        let next = build_tray_menu_state_from(&door, sess, &profile_label, avail);
        apply_native_tray_state(next, cx);
    }

    pub fn dispatch_native_tray_action(
        &mut self,
        action: TrayAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let activate_window = |window: &mut Window, cx: &mut Context<Self>| {
            cx.activate(true);
            window.activate_window();
        };
        match action {
            TrayAction::OpenCloak => activate_window(window, cx),
            TrayAction::OpenChat => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowChat, window, cx);
                }
            }
            TrayAction::ToggleDoor => {
                if self.onboarding.modal_open {
                    activate_window(window, cx);
                } else {
                    let sess = self.session.read(cx).clone();
                    let door = self.service.door_gateway_snapshot();
                    if sess.locked
                        || sess.offline_session_enforced
                        || door.suspended
                        || self.is_any_break_ui_active(cx)
                    {
                        activate_window(window, cx);
                        self.execute_tray_action(TrayMenuAction::ShowApps, window, cx);
                    } else {
                        let cfg = if door.running {
                            DoorGatewayConfig {
                                paused: Some(true),
                                ..DoorGatewayConfig::default()
                            }
                        } else {
                            DoorGatewayConfig {
                                enabled: Some(true),
                                paused: Some(false),
                                port: Some(self.settings_door_port(cx)),
                                ..DoorGatewayConfig::default()
                            }
                        };
                        self.apply_door_config_from_ui(cfg, None, cx);
                    }
                }
            }
            TrayAction::OpenQuickBar => {
                activate_window(window, cx);
                if !self.session.read(cx).locked && !self.onboarding.modal_open {
                    let _ = self.dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx);
                }
            }
            TrayAction::OpenCommandWheel => {
                activate_window(window, cx);
                if !self.session.read(cx).locked && !self.onboarding.modal_open {
                    let _ =
                        self.dispatch_shell_command(ShellCommand::ToggleCommandWheel, window, cx);
                }
            }
            TrayAction::ShowLocal => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowLocal, window, cx);
                }
            }
            TrayAction::ShowWork => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowWork, window, cx);
                }
            }
            TrayAction::ShowCloud => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowCloud, window, cx);
                }
            }
            TrayAction::ShowPrivateFunds => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowPrivateFunds, window, cx);
                }
            }
            TrayAction::CheckUpdates => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::CheckUpdates, window, cx);
                    let state = crate::updater::updater_snapshot(cx).state;
                    if matches!(
                        state,
                        crate::updater::UpdaterState::Idle
                            | crate::updater::UpdaterState::UpToDate { .. }
                            | crate::updater::UpdaterState::Error(_)
                    ) {
                        self.trigger_live_update_check(cx);
                    }
                }
            }
            TrayAction::OpenSettings => {
                activate_window(window, cx);
                if !self.onboarding.modal_open {
                    self.execute_tray_action(TrayMenuAction::ShowSettings, window, cx);
                }
            }
            TrayAction::LockNow => {
                self.onboarding.close_for_lock();
                self.execute_tray_action(TrayMenuAction::LockNow, window, cx);
                self.sync_updater_posture(cx);
            }
            TrayAction::Quit => {
                request_quit(self.service.clone(), cx);
            }
        }
        self.sync_native_tray_state(cx);
    }

    /// Spawns a strictly redacted OS notification off the UI thread when permitted by posture,
    /// lock state, BreakUI mode, probe/fixture guards, and user category preferences.
    pub(crate) fn spawn_redacted_os_notification(
        &self,
        id: &str,
        category: &str,
        title: &str,
        body: &str,
        ignore_category_toggle: bool,
        cx: &mut App,
    ) -> Option<Task<Result<(), PlatformError>>> {
        if cfg!(test)
            || self.service.is_fixture_mode()
            || is_headless_cli_probe()
            || self.service.has_external_readonly_host()
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return None;
        }
        if !self.settings_notification_allowed(category, ignore_category_toggle, cx) {
            return None;
        }
        let play_sound = self.settings_play_notification_sound(cx);
        let ident = crate::updater::current_bundle_identity(cx);
        let sink = NativeNotificationSink {
            app_id: ident.bundle_id,
            app_name: ident.display_name,
        };
        let (id, title, body) = (id.to_owned(), title.to_owned(), body.to_owned());
        Some(
            cx.background_executor().spawn(async move {
                sink.post_redacted_with_sound(&id, &title, &body, play_sound)
            }),
        )
    }

    /// Posts a strictly redacted OS notification off the UI thread (fire-and-forget wrapper).
    pub(crate) fn post_redacted_os_notification(
        &self,
        id: &str,
        category: &str,
        title: &str,
        body: &str,
        ignore_category_toggle: bool,
        cx: &mut App,
    ) -> bool {
        if let Some(task) = self.spawn_redacted_os_notification(
            id,
            category,
            title,
            body,
            ignore_category_toggle,
            cx,
        ) {
            task.detach();
            true
        } else {
            false
        }
    }

    fn maybe_notify_background_reply(
        &mut self,
        event_thread_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let (reply_seq, last_reply_tid) = self.service.workspace_completed_assistant_reply_state();
        if reply_seq <= self.last_notified_reply_seq {
            return;
        }
        self.last_notified_reply_seq = reply_seq;
        if !cx.has_global::<NotificationDedupeGlobal>() {
            cx.set_global(NotificationDedupeGlobal::default());
        }
        let already_notified = cx.update_global::<NotificationDedupeGlobal, bool>(|g, _| {
            if reply_seq <= g.last_reply_seq {
                true
            } else {
                g.last_reply_seq = reply_seq;
                false
            }
        });
        if already_notified || self.last_window_active || self.session.read(cx).locked {
            return;
        }
        let my_id = cx.entity_id();
        let other_handles: Vec<AnyWindowHandle> = cx
            .try_global::<StartupNativeHotkeysGlobal>()
            .map(|g| {
                g.targets
                    .values()
                    .filter(|(_, weak)| weak.entity_id() != my_id)
                    .map(|(h, _)| *h)
                    .collect()
            })
            .unwrap_or_default();
        if other_handles.into_iter().any(|h| {
            cx.update_window(h, |_, w, _| w.is_window_active())
                .unwrap_or(false)
        }) {
            return;
        }
        let target_tid = event_thread_id.or(last_reply_tid.as_deref());
        let focused_in_popout = target_tid
            .is_some_and(|tid| crate::spheres::chat::popout::is_popout_chat_focused(Some(tid), cx));
        if !focused_in_popout {
            self.post_redacted_os_notification(
                "sh.regents.cloak.reply",
                "chat",
                "Cloak",
                "New reply ready",
                false,
                cx,
            );
        }
    }

    /// Navigates across spheres while recording a one-click `ReturnBreadcrumbBar` link back.
    pub(crate) fn navigate_with_return(
        &mut self,
        return_label: impl Into<String>,
        return_dest: CloakDestination,
        target: CloakDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let crate::spheres::settings::Presentation::Open { panel, .. } =
            self.settings_presentation
            && panel.window_id() == window.window_handle().window_id()
        {
            self.in_workspace(window, cx, move |ws, w, cx| {
                ws.navigate_destination(target, w, cx);
            });
            return;
        }
        self.return_link = Some((return_label.into(), return_dest.clone()));
        self.sync_current_nav_destination(return_dest, window, cx);
        self.traffic_inspector_open = false;
        self.agents_popover_open = false;
        let _ = self.navigate_destination(target, window, cx);
    }

    pub(crate) fn follow_return_link(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, dest)) = self.return_link.take() else {
            return false;
        };
        if let Some(sphere) = Self::destination_sphere(&dest)
            && sphere != CloakSphere::Chat
            && sphere != CloakSphere::Settings
            && self.settings_hidden_spheres(cx).contains(sphere.id())
        {
            cx.notify();
            return false;
        }
        if self.nav_history_snapshot(cx).back.last() == Some(&dest) {
            return self.navigate_back(window, cx);
        }
        let _ = self.navigate_destination_no_history(dest, window, cx);
        true
    }

    pub(crate) fn navigate_back_button(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.help_open {
            self.close_help_guide(window, cx);
            return true;
        }
        if self.follow_return_link(window, cx) {
            return true;
        }
        self.navigate_back(window, cx)
    }

    fn destination_sphere(dest: &CloakDestination) -> Option<CloakSphere> {
        match dest {
            CloakDestination::Chat { .. } => Some(CloakSphere::Chat),
            CloakDestination::Local { .. } => Some(CloakSphere::Local),
            CloakDestination::Cloud { .. } => Some(CloakSphere::Cloud),
            CloakDestination::Apps { .. } => Some(CloakSphere::Apps),
            CloakDestination::PrivateFunds { .. } => Some(CloakSphere::PrivateFunds),
            CloakDestination::Work { .. } => Some(CloakSphere::Work),
            CloakDestination::Regents { .. } => Some(CloakSphere::Regents),
            CloakDestination::Settings { .. } => Some(CloakSphere::Settings),
            CloakDestination::Help { .. } | CloakDestination::OAuthCallbackRedacted { .. } => None,
        }
    }

    /// Runs immediately when a workspace sphere is toggled hidden in Settings -> Interface:
    /// clears stale return links and forces Private Funds teardown + QR eviction when hidden.
    pub(crate) fn on_sphere_hidden(&mut self, sphere: CloakSphere, cx: &mut Context<Self>) {
        if self
            .return_link
            .as_ref()
            .is_some_and(|(_, dest)| Self::destination_sphere(dest) == Some(sphere))
        {
            self.return_link = None;
        }
        if sphere == CloakSphere::PrivateFunds {
            if let Ok(ack) = self
                .service
                .handle_lifecycle_event(LifecycleEvent::LeavePrivateFunds)
            {
                self.funds.update(cx, |f, cx| {
                    f.deactivated_message = Some(ack.message);
                    cx.notify();
                });
            }
            self.active_review = None;
            self.teardown_private_funds_on_leave(cx);
            self.refresh_all_stores(cx);
        }
        cx.notify();
    }

    fn sync_chat_unread_state(&mut self, event_thread_id: Option<&str>, cx: &App) {
        let (reply_seq, last_reply_tid) = self.service.workspace_completed_assistant_reply_state();
        let chat_visible = self.active_sphere == CloakSphere::Chat
            && !self.help_open
            && !self.session.read(cx).locked;
        if chat_visible {
            self.last_seen_reply_seq = reply_seq;
            self.has_unread_answer = false;
            return;
        }
        if reply_seq > self.last_seen_reply_seq {
            self.last_seen_reply_seq = reply_seq;
            let target_tid = event_thread_id.or(last_reply_tid.as_deref());
            let focused_in_popout = target_tid.is_some_and(|tid| {
                crate::spheres::chat::popout::is_popout_chat_focused(Some(tid), cx)
            });
            if !focused_in_popout {
                self.has_unread_answer = true;
            }
        }
    }

    pub(crate) fn default_destination_for_sphere(sphere: CloakSphere) -> CloakDestination {
        crate::router::default_destination_for_sphere(sphere)
    }

    fn open_workspace_setting(
        &mut self,
        target: SettingsAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.active_sphere;
        if self.open_settings_at(target, window, cx)
            && from != CloakSphere::Settings
            && self.active_sphere == CloakSphere::Settings
        {
            self.return_link = Some((
                from.rail_label().into(),
                Self::default_destination_for_sphere(from),
            ));
        }
    }

    fn current_sphere_return_dest(&self) -> CloakDestination {
        Self::default_destination_for_sphere(self.active_sphere)
    }

    pub(crate) fn sphere_rail_icon(sphere: CloakSphere, color: Hsla) -> AnyElement {
        let (icon, size) = match sphere {
            CloakSphere::Chat => (LucideIcon::MessagesSquare, 20.),
            CloakSphere::Local => (LucideIcon::Laptop, 21.),
            CloakSphere::Cloud => (LucideIcon::Cloud, 20.),
            CloakSphere::Apps => (LucideIcon::Plug, 18.),
            CloakSphere::PrivateFunds => (LucideIcon::ShieldLock, 17.),
            CloakSphere::Work => (LucideIcon::Briefcase, 18.),
            CloakSphere::Regents => return regents_crown_mark(19., color).into_any_element(),
            CloakSphere::Settings => (LucideIcon::Settings, 17.),
        };
        lucide_icon(icon, size).text_color(color).into_any_element()
    }

    pub fn inbox_count(&self, cx: &App) -> usize {
        self.inbox.read(cx).items.len()
    }

    pub fn chat_chunks(&self, cx: &App) -> u64 {
        self.chat.read(cx).replay.total_chunks_emitted
    }

    pub fn active_sphere(&self) -> CloakSphere {
        self.active_sphere
    }

    pub fn active_review(&self) -> Option<&ReviewSession> {
        self.active_review.as_ref()
    }

    pub fn session_state(&self, cx: &App) -> AppSession {
        self.session.read(cx).clone()
    }

    pub fn inbox_items(&self, cx: &App) -> Vec<wallet_clear_sign_core::InboxProposalRef> {
        self.inbox.read(cx).items.clone()
    }

    pub fn chat_input_value(&self, cx: &App) -> String {
        self.chat_input.read(cx).value().to_string()
    }

    pub fn set_amount_text_and_validate(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.amount_input.update(cx, |inp, cx| {
            inp.set_value(text.to_owned(), window, cx);
        });
        if let Some(review) = self.active_review.as_mut() {
            let decimals = match &review.projection.plan.semantics {
                ReviewSemantics::EvmTransfer { amount, .. } => amount.decimals,
                _ => 6,
            };
            review.update_checked_amount_input(text, decimals);
        }
        cx.notify();
    }

    pub fn chat_input_entity(&self) -> Entity<TextareaState> {
        self.chat_input.clone()
    }

    pub(crate) fn bind_chat_thread(
        &mut self,
        thread_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_work
            .update(cx, |e, cx| e.bind(thread_id, window, cx));
        cx.notify();
    }

    pub(crate) fn set_chat_draft(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_work
            .update(cx, |e, cx| e.set_draft(text, window, cx));
        cx.notify();
    }

    /// Lock-order-safe drain: preserves retry state if snapshot resync fails transiently
    /// instead of silently dropping overflow recovery.
    pub(crate) fn drain_service_events(&mut self, cx: &mut Context<Self>) {
        match self.service.drain_subscriber(&self.subscriber) {
            Ok(events) => {
                let recovered = self.pending_resync_retry;
                self.pending_resync_retry = false;
                self.resync_retry_task = None;
                if !events.is_empty() {
                    for ev in events {
                        self.apply_service_event(ev, cx);
                    }
                    cx.notify();
                } else if recovered {
                    cx.notify();
                }
            }
            Err(err) => {
                self.pending_resync_retry = true;
                self.session.update(cx, |s, cx| {
                    s.last_notice = Some(format!(
                        "State resync temporarily unavailable ({err}); retrying automatically."
                    ));
                    cx.notify();
                });
                if self.resync_retry_task.is_none() {
                    let sub = Arc::clone(&self.subscriber);
                    self.resync_retry_task = Some(cx.spawn(async move |weak_self, cx| {
                        smol::Timer::after(Duration::from_millis(250)).await;
                        let _ = weak_self.update(cx, |this, _| {
                            this.resync_retry_task = None;
                        });
                        if let Ok(s) = sub.lock() {
                            s.rearm_wakeup();
                        }
                    }));
                }
                cx.notify();
            }
        }
    }

    /// Callable directly by existing replay/acceptance tests and benchmarks.
    pub fn poll_service_and_chat(&mut self, cx: &mut Context<Self>) {
        let updated_chat = self.service.tick_chat_stream();
        self.chat.update(cx, |store, cx| {
            store.replay = updated_chat;
            cx.notify();
        });
        self.drain_service_events(cx);
    }

    fn sync_context_prompt(&mut self, cx: &App) {
        self.active_context_prompt =
            if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
                None
            } else {
                self.service.active_context_permission_prompt()
            };
    }

    fn apply_lock_teardown_if_needed(&mut self, locked: bool, cx: &mut Context<Self>) {
        if !locked {
            self.lock_teardown_applied = false;
            self.sync_context_prompt(cx);
            return;
        }
        self.active_context_prompt = None;
        self.onboarding.close_for_lock();
        self.close_transient_popovers();
        self.active_review = None;
        self.evict_private_funds_qr_slot(cx);
        self.purge_shell_overlays_on_lock_event(cx);
        if !self.lock_teardown_applied {
            self.lock_teardown_applied = true;
            self.invalidate_local_notebooks(cx);
            self.last_locked_title_cleared = true;
            self.bump_all_door_field_gens();
            let _ = self.service.voice_stop_dictation();
            self.teardown_private_funds_on_leave(cx);
            self.on_voice_ui_session_locked(cx);
            self.on_settings_hard_lock(cx);
            crate::spheres::chat::popout::flush_all_locked_windows(self.service.clone(), cx);
        }
    }

    pub(crate) fn refresh_all_stores(&mut self, cx: &mut Context<Self>) {
        if let Ok(snap) = self.service.snapshot() {
            let (prev_gen, prev_locked) = {
                let s = self.session.read(cx);
                (s.service_generation, s.locked)
            };
            if snap.service_generation != prev_gen || (!prev_locked && snap.locked) {
                self.cancel_pending_presence_task(None);
            }
            self.session.update(cx, |s, cx| {
                s.apply_snapshot(&snap);
                cx.notify();
            });
            self.inbox.update(cx, |i, cx| {
                i.apply_snapshot(&snap);
                cx.notify();
            });
            self.funds.update(cx, |f, cx| {
                f.apply_snapshot(&snap);
                cx.notify();
            });
            self.apply_lock_teardown_if_needed(snap.locked, cx);
        }
        self.refresh_host_readonly_store(cx);
        self.sync_updater_posture(cx);
        self.sync_native_tray_state(cx);
    }

    pub(crate) fn cancel_pending_presence_task(&mut self, cx: Option<&mut Context<Self>>) {
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        self.pending_presence_task = None;
        if let Some(cx) = cx
            && let Ok(snap) = self.service.snapshot()
        {
            self.session.update(cx, |s, cx| {
                s.os_auth_in_progress = snap.os_auth_in_progress;
                cx.notify();
            });
        }
    }

    pub(crate) fn request_verified_unlock(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let _ = self
                .service
                .handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
            self.refresh_all_stores(cx);
            cx.notify();
            return;
        }
        if self.session.read(cx).os_auth_in_progress || self.pending_presence_task.is_some() {
            return;
        }
        let expected_gen = self.session.read(cx).service_generation;
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            s.last_notice = Some("Confirm your identity to unlock Regents Cloak…".into());
            cx.notify();
        });
        cx.notify();
        let rx = self.service.request_owner_presence_async(
            "Confirm it is you to unlock Regents Cloak.",
            expected_gen,
        );
        self.pending_presence_task = Some(cx.spawn(async move |weak_self, cx| {
            let auth_res = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                if this.presence_request_gen != my_gen {
                    return;
                }
                this.pending_presence_task = None;
                let msg = match auth_res {
                    Ok(Ok(presence)) => match this.service.handle_lifecycle_event(
                        LifecycleEvent::UnlockWithVerifiedPresence(presence),
                    ) {
                        Ok(ack) => ack.message,
                        Err(err) => err.to_string(),
                    },
                    Ok(Err(err)) => err.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.session.update(cx, |s, cx| {
                    s.os_auth_in_progress = false;
                    s.last_notice = Some(msg);
                    cx.notify();
                });
                this.refresh_all_stores(cx);
                cx.notify();
            });
        }));
    }

    fn apply_service_event(
        &mut self,
        event: cloak_desktop_service::ServiceEvent,
        cx: &mut Context<Self>,
    ) {
        let live_gen = event.service_generation;
        match event.kind {
            ServiceEventKind::SnapshotResync { snapshot } => {
                let (prev_gen, prev_locked) = {
                    let s = self.session.read(cx);
                    (s.service_generation, s.locked)
                };
                if snapshot.service_generation != prev_gen || (!prev_locked && snapshot.locked) {
                    self.cancel_pending_presence_task(None);
                }
                self.session.update(cx, |s, cx| {
                    s.apply_snapshot(&snapshot);
                    cx.notify();
                });
                self.inbox.update(cx, |i, cx| {
                    i.apply_snapshot(&snapshot);
                    cx.notify();
                });
                self.funds.update(cx, |f, cx| {
                    f.apply_snapshot(&snapshot);
                    cx.notify();
                });
                self.reconcile_active_review_on_resync(&snapshot, cx);
                self.apply_lock_teardown_if_needed(snapshot.locked, cx);
                self.refresh_science_views(cx);
                self.clamp_overlays_for_posture(cx);
                self.refresh_host_readonly_store(cx);
                self.sync_chat_unread_state(None, cx);
                self.sync_updater_posture(cx);
                self.sync_native_tray_state(cx);
            }
            ServiceEventKind::InboxUpdated { .. } => {
                self.refresh_all_stores(cx);
            }
            ServiceEventKind::ProposalMutated {
                proposal_id,
                new_revision,
                announcement,
            } => {
                self.refresh_all_stores(cx);
                self.session.update(cx, |s, cx| {
                    s.last_announcement = announcement;
                    cx.notify();
                });
                if self
                    .active_review
                    .as_ref()
                    .is_some_and(|r| r.proposal_id == proposal_id)
                {
                    self.cancel_pending_presence_task(Some(cx));
                }
                if let Some(review) = self.active_review.as_mut()
                    && review.proposal_id == proposal_id
                    && let Ok(proj) = self.service.open_owner_review(&proposal_id)
                {
                    review.replace_on_update(
                        proj,
                        live_gen,
                        Some(format!(
                            "Proposal changed to rev {new_revision}. Prior review is invalid and acknowledgments were cleared."
                        )),
                    );
                }
            }
            ServiceEventKind::OperationUpdated {
                proposal_id,
                announcement,
                ..
            } => {
                self.refresh_all_stores(cx);
                self.session.update(cx, |s, cx| {
                    s.last_announcement = announcement;
                    cx.notify();
                });
                if let Some(review) = self.active_review.as_mut()
                    && review.proposal_id == proposal_id
                    && let Ok(proj) = self.service.open_owner_review(&proposal_id)
                {
                    review.replace_on_update(proj, live_gen, None);
                }
            }
            ServiceEventKind::LifecycleChanged {
                locked,
                reason,
                os_auth_in_progress,
            } => {
                let (prev_gen, prev_locked) = {
                    let s = self.session.read(cx);
                    (s.service_generation, s.locked)
                };
                if live_gen != prev_gen || (!prev_locked && locked) {
                    self.cancel_pending_presence_task(None);
                }
                if let Ok(snap) = self.service.snapshot() {
                    if snap.service_generation != prev_gen || (!prev_locked && snap.locked) {
                        self.cancel_pending_presence_task(None);
                    }
                    self.session.update(cx, |s, cx| {
                        s.apply_snapshot(&snap);
                        cx.notify();
                    });
                    self.inbox.update(cx, |i, cx| {
                        i.apply_snapshot(&snap);
                        cx.notify();
                    });
                    self.funds.update(cx, |f, cx| {
                        f.apply_snapshot(&snap);
                        cx.notify();
                    });
                    self.refresh_host_readonly_store(cx);
                    self.apply_lock_teardown_if_needed(
                        snap.locked || (locked && live_gen >= snap.service_generation),
                        cx,
                    );
                } else {
                    if locked {
                        self.apply_lock_teardown_if_needed(true, cx);
                    }
                    self.session.update(cx, |s, cx| {
                        s.locked = s.locked || locked;
                        if locked {
                            s.lock_reason = reason;
                        }
                        s.os_auth_in_progress = os_auth_in_progress;
                        cx.notify();
                    });
                }
                self.clamp_overlays_for_posture(cx);
                self.sync_updater_posture(cx);
                self.sync_native_tray_state(cx);
            }
            ServiceEventKind::WorkspaceUpdated { thread_id, .. } => {
                self.sync_chat_unread_state(thread_id.as_deref(), cx);
                self.maybe_notify_background_reply(thread_id.as_deref(), cx);
                cx.notify();
            }
            ServiceEventKind::SaveAck { .. } => {
                cx.notify();
            }
            ServiceEventKind::AgentHomeUpdated { .. } => {
                if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
                    self.trigger_agent_home_refresh(cx);
                    crate::spheres::work::refresh_taskmarket_work_view(cx.entity_id(), cx);
                }
                cx.notify();
            }
            ServiceEventKind::ContextPermissionPromptChanged { prompt } => {
                let session = self.session.read(cx);
                if live_gen == session.service_generation {
                    self.active_context_prompt =
                        prompt.filter(|_| !session.locked && !self.is_any_break_ui_active(cx));
                }
                cx.notify();
            }
            ServiceEventKind::ScienceUpdated { .. } => {
                if live_gen == self.session.read(cx).service_generation {
                    self.refresh_science_views(cx);
                }
            }
            ServiceEventKind::ProgressCoalesced { .. } => {}
        }
    }

    fn refresh_science_views(&self, cx: &mut Context<Self>) {
        if !self.session.read(cx).locked && !self.is_any_break_ui_active(cx) {
            crate::spheres::work::notify_work_science_updated(cx.entity_id(), cx);
            self.notify_local_notebooks_science_updated(cx);
        }
    }

    fn reconcile_active_review_on_resync(
        &mut self,
        snapshot: &cloak_desktop_service::ServiceSnapshot,
        cx: &mut Context<Self>,
    ) {
        if snapshot.locked {
            self.active_review = None;
            return;
        }
        let Some(review) = self.active_review.as_ref() else {
            return;
        };
        let proposal_id = review.proposal_id.clone();
        let prev_rev = review.revision;
        let prev_gen = review.service_generation;
        let prev_state = review.projection.review_state.clone();
        let prev_digest = review.projection.plan_digest_sha256.clone();
        let prev_op = review.projection.operation.clone();

        let is_terminal = |st: &str| {
            matches!(
                st,
                "declined"
                    | "grant_revoked"
                    | "caller_disconnected"
                    | "cancelled"
                    | "cancelled_before_dispatch"
                    | "expired"
                    | "confirmed"
                    | "completed"
                    | "reverted_with_fees"
            )
        };
        let Some(entry) = snapshot
            .inbox
            .iter()
            .find(|item| item.proposal_id == proposal_id)
        else {
            self.active_review = None;
            self.session.update(cx, |s, cx| {
                s.last_notice = Some(format!(
                    "Closed review for {proposal_id}: proposal is no longer present."
                ));
                cx.notify();
            });
            return;
        };
        if is_terminal(&entry.state) {
            self.active_review = None;
            self.session.update(cx, |s, cx| {
                s.last_notice = Some(format!(
                    "Closed review for {proposal_id}: request is now '{}'.",
                    entry.state
                ));
                cx.notify();
            });
            return;
        }
        match self.service.open_owner_review(&proposal_id) {
            Ok(proj) => {
                if is_terminal(&proj.review_state) {
                    self.active_review = None;
                    self.session.update(cx, |s, cx| {
                        s.last_notice = Some(format!(
                            "Closed review for {proposal_id}: request is now '{}'.",
                            proj.review_state
                        ));
                        cx.notify();
                    });
                    return;
                }
                let live_gen = snapshot.service_generation;
                let drifted = proj.plan.revision != prev_rev
                    || live_gen != prev_gen
                    || proj.plan_digest_sha256 != prev_digest
                    || proj.review_state != prev_state;
                let op_changed = proj.operation != prev_op;
                if let Some(active) = self.active_review.as_mut()
                    && (drifted || op_changed)
                {
                    let reason = if drifted {
                        active.checked_acks.clear();
                        Some(format!(
                            "Proposal changed while resyncing (rev {}, state '{}'). Prior review acknowledgments were cleared.",
                            proj.plan.revision, proj.review_state
                        ))
                    } else {
                        None
                    };
                    active.replace_on_update(proj, live_gen, reason);
                }
            }
            Err(_) => {
                self.active_review = None;
            }
        }
    }

    pub(crate) fn close_transient_popovers(&mut self) {
        self.traffic_inspector_open = false;
        self.agents_popover_open = false;
        self.rail_peek_open = false;
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        break_ui_mode_for(&self.window_id, cx)
    }

    pub fn retain_subscriptions(&mut self, subs: impl IntoIterator<Item = Subscription>) {
        self._subscriptions.extend(subs);
    }

    pub(crate) fn is_any_break_ui_active(&self, cx: &App) -> bool {
        self.break_ui_mode(cx) != BreakUiMode::Normal
    }

    pub(crate) fn set_break_ui_mode(&mut self, next: BreakUiMode, cx: &mut Context<Self>) {
        if !SHOW_BREAK_UI {
            return;
        }
        let prev = set_break_ui_mode_for(&self.window_id, next, cx);
        if prev == next {
            return;
        }
        let ws_id = cx.entity_id();
        self.sync_context_prompt(cx);
        self.on_apps_break_ui_mode_changed(next, cx);
        self.on_local_break_ui_mode_changed(prev, next, cx);
        self.on_private_funds_break_ui_mode_changed(prev, next, cx);
        self.on_settings_break_ui_mode_changed(cx);
        crate::spheres::work::notify_work_break_ui_changed(ws_id, next, cx);
        crate::spheres::regents::notify_regents_break_ui_changed(ws_id, next, cx);
        cx.notify();
    }

    fn render_floating_break_ui_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.break_ui_mode(cx);
        let pill = h_flex()
            .id("global-break-ui-pill")
            .occlude()
            .max_w_full()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_0p5()
            .items_center()
            .rounded(px(10.))
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_sm()
            .child(break_ui_toolbar(
                "global",
                mode,
                cx.listener(|this, m: &BreakUiMode, _, cx| {
                    this.set_break_ui_mode(*m, cx);
                }),
                cx,
            ))
            .when(
                !self.help_open && self.active_sphere == CloakSphere::Local,
                |row| row.child(self.render_local_dev_toggles(cx)),
            )
            .when(
                !self.help_open && self.active_sphere == CloakSphere::Chat,
                |row| {
                    let narrow = crate::spheres::chat::is_chat_narrow_320(&self.window_id, cx);
                    row.child(toggle_btn(
                        "break-ui-320px",
                        "320px",
                        narrow,
                        cx.listener(|this, _, window, cx| {
                            crate::spheres::chat::toggle_chat_narrow_320(
                                &this.window_id,
                                window,
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                },
            );
        div()
            .id("global-break-ui-dock")
            .flex_shrink_0()
            .w_full()
            .flex()
            .justify_center()
            .px_2()
            .py_1()
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(pill)
            .into_any_element()
    }

    pub(crate) fn bump_door_action_gen(&mut self) -> u64 {
        self.door_action_gen = self.door_action_gen.saturating_add(1);
        self.door_action_gen
    }

    pub(crate) fn bump_all_door_field_gens(&mut self) -> u64 {
        self.door_cover_gen = self.door_cover_gen.saturating_add(1);
        self.door_rewrite_gen = self.door_rewrite_gen.saturating_add(1);
        self.door_spend_gen = self.door_spend_gen.saturating_add(1);
        self.bump_door_action_gen()
    }

    pub(crate) fn finish_door_action_from_ui(
        &mut self,
        my_gen: u64,
        snap: DoorGatewaySnapshot,
        success_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.door_action_gen != my_gen || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        Self::notify_settings_posture_change(
            snap.security_profile,
            snap.offline_session_enforced,
            cx,
        );
        if let Some(err) = snap.last_error.or(snap.policy_error) {
            self.sync_settings_door_banner(err, cx);
        } else if let Some(msg) = success_notice {
            self.sync_settings_door_banner(msg, cx);
        }
        self.refresh_all_stores(cx);
        cx.notify();
    }

    pub(crate) fn apply_door_config_with_pref_sync(
        &mut self,
        cfg: DoorGatewayConfig,
        sync_cover: Option<bool>,
        sync_rewrite: Option<FirewallRewriteMode>,
        sync_spend_guard: Option<bool>,
        success_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked {
            self.sync_settings_door_banner("Unlock Cloak to change CloakDoor settings.".into(), cx);
            return;
        }
        let Ok(live_snap) = self.service.snapshot() else {
            return;
        };
        if live_snap.locked {
            self.apply_lock_teardown_if_needed(true, cx);
            self.sync_settings_door_banner("Unlock Cloak to change CloakDoor settings.".into(), cx);
            return;
        }
        let expected_svc_gen = live_snap.service_generation;
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(
                "BreakUI preview active — real CloakDoor state unchanged.".into(),
                cx,
            );
            return;
        }
        let my_gen = self.bump_door_action_gen();
        let cover_gen = sync_cover.map(|_| {
            self.door_cover_gen = self.door_cover_gen.saturating_add(1);
            self.door_cover_gen
        });
        let rewrite_gen = sync_rewrite.map(|_| {
            self.door_rewrite_gen = self.door_rewrite_gen.saturating_add(1);
            self.door_rewrite_gen
        });
        let spend_gen = sync_spend_guard.map(|_| {
            self.door_spend_gen = self.door_spend_gen.saturating_add(1);
            self.door_spend_gen
        });
        let svc = self.service.clone();
        crate::integration_shell::spawn_bg_guarded(
            cx,
            move || svc.door_gateway_apply_config(cfg),
            move |this, _| {
                this.door_action_gen == my_gen
                    && this
                        .service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && s.service_generation == expected_svc_gen)
            },
            move |this, snap, cx| {
                if snap.last_error.is_none() && snap.policy_error.is_none() {
                    let cover = sync_cover.filter(|_| cover_gen == Some(this.door_cover_gen));
                    let rewrite =
                        sync_rewrite.filter(|_| rewrite_gen == Some(this.door_rewrite_gen));
                    let spend = sync_spend_guard.filter(|_| spend_gen == Some(this.door_spend_gen));
                    if cover.is_some() || rewrite.is_some() || spend.is_some() {
                        this.persist_settings_door_toggles(cover, rewrite, spend, cx);
                    }
                }
                this.finish_door_action_from_ui(my_gen, snap, success_notice, cx);
            },
        );
    }

    pub(crate) fn apply_door_config_from_ui(
        &mut self,
        cfg: DoorGatewayConfig,
        success_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.apply_door_config_with_pref_sync(cfg, None, None, None, success_notice, cx);
    }

    pub(crate) fn toggle_paranoid_mode_from_ui(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            self.sync_settings_door_banner("Unlock Cloak to change Paranoid Mode.".into(), cx);
            return;
        }
        if self.is_any_break_ui_active(cx) {
            self.sync_settings_door_banner(
                "BreakUI preview active — Paranoid Mode unchanged.".into(),
                cx,
            );
            return;
        }
        let my_gen = self.bump_all_door_field_gens();
        let svc = self.service.clone();
        crate::integration_shell::spawn_bg_guarded(
            cx,
            move || svc.door_gateway_set_paranoid_mode(enable),
            move |this, _| this.door_action_gen == my_gen,
            |this, snap, cx| {
                Self::notify_settings_posture_change(
                    snap.security_profile,
                    snap.offline_session_enforced,
                    cx,
                );
                if let Some(err) = snap.last_error.or(snap.policy_error) {
                    this.sync_settings_door_banner(err, cx);
                } else if let Some(note) = snap.paranoid.last_notice {
                    this.sync_settings_door_banner(note, cx);
                }
                this.refresh_all_stores(cx);
                cx.notify();
            },
        );
    }

    pub(crate) fn set_security_profile_from_ui(
        &mut self,
        prof: SecurityProfile,
        cx: &mut Context<Self>,
    ) {
        let _ = self.set_security_profile_from_ui_checked(prof, cx);
    }

    pub(crate) fn set_security_profile_from_ui_checked(
        &mut self,
        prof: SecurityProfile,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            let msg = "Unlock Cloak before changing Security Profile.".to_owned();
            self.sync_settings_door_banner(msg.clone(), cx);
            return Err(msg);
        }
        if self.is_any_break_ui_active(cx) {
            let msg = "BreakUI preview active — Security Profile unchanged.".to_owned();
            self.sync_settings_door_banner(msg.clone(), cx);
            return Err(msg);
        }
        match self
            .service
            .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(prof))
        {
            Ok(_) => {
                let offline = self.session.read(cx).offline_session_enforced;
                Self::notify_settings_posture_change(prof, offline, cx);
                self.refresh_all_stores(cx);
                cx.notify();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.sync_settings_door_banner(msg.clone(), cx);
                cx.notify();
                Err(msg)
            }
        }
    }

    fn render_sidebar(
        &self,
        door: &DoorGatewaySnapshot,
        layout: LayoutTier,
        compact: bool,
        rail_w: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const TOP_SPHERES: &[CloakSphere] = &[
            CloakSphere::Chat,
            CloakSphere::Local,
            CloakSphere::Cloud,
            CloakSphere::Apps,
            CloakSphere::PrivateFunds,
            CloakSphere::Work,
            CloakSphere::Regents,
        ];
        let pending = self.inbox.read(cx).pending_count();
        let sess = self.session.read(cx).clone();
        let hidden = self.settings_hidden_spheres(cx);
        let show_agent_tooltips = !sess.locked && self.settings_show_agent_tooltips(cx);
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let paranoid_endpoint = format!("http://127.0.0.1:{door_port}/v1/cloak/paranoid/status");
        let icon_only = layout == LayoutTier::Medium;
        let vertical = layout == LayoutTier::Wide;
        let dark = cx.theme().is_dark();
        let orange = rgb(NoticeTone::SecurityOrange.border_hex(dark)).into();
        let green = rgb(NoticeTone::LiveGreen.border_hex(dark)).into();
        let purple = rgb(if dark { 0xdb34f2 } else { 0xcb30e0 }).into();
        let (profile_label, profile_dot) = if door.paranoid.enabled {
            (
                "Paranoid",
                if door.paranoid.status.missing_prerequisite.is_some()
                    || sess.offline_session_enforced
                {
                    orange
                } else {
                    purple
                },
            )
        } else if sess.offline_session_enforced {
            ("Offline", orange)
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => ("Local", green),
                SecurityProfile::AnonCloud => ("Anon", purple),
                SecurityProfile::PrivateCloud => ("All", cx.theme().primary),
            }
        };
        // ButtonCustomVariant fills at 20% of `.color(...)`; 0.30 * 0.20 = 0.06 matching Stable.
        let profile_pill_base = cx.theme().foreground.opacity(0.30);
        let profile_pill_hover = cx.theme().foreground.opacity(0.11);

        let top_items: Vec<AnyElement> = TOP_SPHERES
            .iter()
            .copied()
            .filter(|sphere| {
                *sphere == CloakSphere::Chat
                    || *sphere == self.active_sphere
                    || !hidden.contains(sphere.id())
            })
            .map(|sphere| {
                let selected = !self.help_open && self.active_sphere == sphere;
                let icon_color = if selected {
                    cx.theme().sidebar_primary
                } else {
                    cx.theme().sidebar_foreground
                };
                let badge =
                    (sphere == CloakSphere::Apps && pending > 0).then_some((pending, orange));
                let unread_dot = sphere == CloakSphere::Chat && self.has_unread_answer;
                rail_item_button(
                    RailItemSpec {
                        id: sphere.id(),
                        label: sphere.rail_label(),
                        icon: Self::sphere_rail_icon(sphere, icon_color),
                        selected,
                        compact,
                        layout,
                        badge,
                        unread_dot,
                    },
                    cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.close_transient_popovers();
                        if sphere == CloakSphere::Chat {
                            let is_double =
                                ev.click_count() >= 2 && ev.click_count().is_multiple_of(2);
                            if is_double
                                && this.active_sphere == CloakSphere::Chat
                                && !this.help_open
                            {
                                if this.entered_chat_on_first_click {
                                    this.entered_chat_on_first_click = false;
                                } else {
                                    this.chat_sidebar_toggle_seq =
                                        this.chat_sidebar_toggle_seq.saturating_add(1);
                                }
                                cx.notify();
                            } else {
                                this.entered_chat_on_first_click =
                                    this.active_sphere != CloakSphere::Chat || this.help_open;
                                this.return_link = None;
                                this.select_sphere(CloakSphere::Chat, window, cx);
                            }
                        } else {
                            this.entered_chat_on_first_click = false;
                            this.return_link = None;
                            this.select_sphere(sphere, window, cx);
                        }
                    }),
                    cx,
                )
                .into_any_element()
            })
            .collect();

        let settings_selected = !self.help_open && self.active_sphere == CloakSphere::Settings;
        let settings_color = if settings_selected {
            cx.theme().sidebar_primary
        } else {
            cx.theme().sidebar_foreground
        };
        let help_color = if self.help_open {
            cx.theme().sidebar_primary
        } else {
            cx.theme().sidebar_foreground
        };

        v_flex()
            .id("cloak-sphere-rail")
            .w(rail_w)
            .max_w_full()
            .when(self.rail_peek_open, |rail| {
                rail.absolute().top_0().left_0().occlude()
            })
            .flex_shrink_0()
            .h_full()
            .px(px(if compact || icon_only { 4. } else { 6. }))
            .pt(px(if vertical { 40. } else { 8. }))
            .pb(px(12.))
            .gap(px(if compact { 3. } else { 4. }))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .bg(cx.theme().sidebar)
            .children(top_items)
            .child(
                v_flex()
                    .mt_auto()
                    .pt_2()
                    .gap(px(if compact { 5. } else { 8. }))
                    .items_center()
                    .child(
                        Button::new("rail-security-profile-pill")
                            .xsmall()
                            .h_auto()
                            .max_w_full()
                            .px(px(if compact { 5. } else { 7. }))
                            .when(
                                icon_only || (vertical && profile_label == "Paranoid"),
                                |b| b.px(px(2.)),
                            )
                            .py(px(3.))
                            .rounded(px(999.))
                            .accessibility_id("rail-security-profile-pill")
                            .accessibility_label(format!("Security Profile: {profile_label}"))
                            .when(show_agent_tooltips, |b| {
                                b.tooltip(agent_details_tooltip_text(
                                    &SECURITY_PROFILE_AGENT_SPEC,
                                    Some("cloak capabilities --json"),
                                    Some(&paranoid_endpoint),
                                ))
                            })
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .color(profile_pill_base)
                                    .foreground(cx.theme().muted_foreground)
                                    .hover(profile_pill_hover)
                                    .active(profile_pill_hover),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_workspace_setting(
                                    SettingsAnchor::Connections,
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                h_flex()
                                    .max_w_full()
                                    .gap_1()
                                    .when(icon_only, |row| row.flex_col().gap_0p5())
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .w(px(6.))
                                            .h(px(6.))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(profile_dot),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(9.5))
                                            .font_medium()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(profile_label),
                                    ),
                            ),
                    )
                    .when_some(
                        agent_details_badge(
                            "agent-badge-security-profile",
                            &SECURITY_PROFILE_AGENT_SPEC,
                            Some("cloak capabilities --json"),
                            Some(&paranoid_endpoint),
                            show_agent_tooltips,
                            cx,
                        ),
                        |el, badge| el.child(badge),
                    )
                    .child(rail_item_button(
                        RailItemSpec {
                            id: "sidebar-open-help",
                            label: "Help",
                            icon: lucide_icon(LucideIcon::CircleQuestionMark, 16.0)
                                .text_color(help_color)
                                .into_any_element(),
                            selected: self.help_open,
                            compact,
                            layout,
                            badge: None,
                            unread_dot: false,
                        },
                        cx.listener(move |this, _, window, cx| {
                            this.open_help_guide(None, window, cx);
                            this.rail_peek_open = false;
                        }),
                        cx,
                    ))
                    .child(rail_item_button(
                        RailItemSpec {
                            id: CloakSphere::Settings.id(),
                            label: "Settings",
                            icon: Self::sphere_rail_icon(CloakSphere::Settings, settings_color),
                            selected: settings_selected,
                            compact,
                            layout,
                            badge: None,
                            unread_dot: false,
                        },
                        cx.listener(move |this, _, window, cx| {
                            this.entered_chat_on_first_click = false;
                            this.return_link = None;
                            this.select_sphere(CloakSphere::Settings, window, cx);
                        }),
                        cx,
                    )),
            )
    }

    fn render_return_breadcrumb_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (label, dest) = self.return_link.as_ref()?;
        if let Some(sphere) = Self::destination_sphere(dest)
            && sphere != CloakSphere::Chat
            && sphere != CloakSphere::Settings
            && self.settings_hidden_spheres(cx).contains(sphere.id())
        {
            return None;
        }
        let text = format!("Return to {label}");
        Some(
            h_flex()
                .id("return-breadcrumb-bar")
                .w_full()
                .min_w_0()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .justify_between()
                .bg(cx.theme().secondary)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    Button::new("return-breadcrumb-go")
                        .xsmall()
                        .ghost()
                        .accessibility_label(text.clone())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.follow_return_link(window, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(lucide_icon(LucideIcon::ChevronLeft, 13.0))
                                .child(div().text_xs().font_medium().child(text)),
                        ),
                )
                .child(
                    Button::new("return-breadcrumb-dismiss")
                        .xsmall()
                        .ghost()
                        .accessibility_label("Dismiss return bar")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.return_link = None;
                            cx.notify();
                        }))
                        .child(lucide_icon(LucideIcon::X, 12.0)),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_network_traffic_sigil(
        &self,
        sess: &crate::state::AppSession,
        door: &DoorGatewaySnapshot,
        compact_bar: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let tor_live = door.cover_traffic.tor_available;
        let dark = cx.theme().is_dark();
        let orange = NoticeTone::SecurityOrange.border_hex(dark);
        let green = NoticeTone::LiveGreen.border_hex(dark);
        let gray = if dark { 0x98989d } else { 0x8e8e93 };
        let purple = if dark { 0xdb34f2 } else { 0xcb30e0 };
        let (icon, label, dot_hex, up_active, down_active) = if sess.offline_session_enforced {
            (
                LucideIcon::WifiOff,
                if door.paranoid.enabled {
                    "Paranoid · Off"
                } else {
                    "Offline"
                },
                gray,
                false,
                false,
            )
        } else if door.paranoid.enabled {
            (
                LucideIcon::Shield,
                "Paranoid",
                if door.paranoid.status.missing_prerequisite.is_some() {
                    orange
                } else {
                    purple
                },
                tor_live,
                door.running,
            )
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => (
                    LucideIcon::Lock,
                    "Local",
                    if door.last_error.is_some() {
                        NoticeTone::ErrorRed.border_hex(dark)
                    } else if door.running {
                        green
                    } else {
                        gray
                    },
                    false,
                    door.running,
                ),
                SecurityProfile::AnonCloud => (
                    LucideIcon::Shield,
                    if tor_live { "Tor" } else { "Tor off" },
                    if tor_live { 0x56B4E9u32 } else { orange },
                    tor_live,
                    door.running,
                ),
                SecurityProfile::PrivateCloud => (
                    LucideIcon::Radio,
                    "Cloud",
                    if door.last_error.is_some() {
                        NoticeTone::ErrorRed.border_hex(dark)
                    } else {
                        NoticeTone::InfoBlue.border_hex(dark)
                    },
                    true,
                    door.running,
                ),
            }
        };
        let port_text = if door.running {
            format!("localhost:{door_port}")
        } else if door.suspended {
            format!("localhost:{door_port} · locked")
        } else if door.last_error.is_some() {
            format!("localhost:{door_port} · err")
        } else if door.paused {
            format!("localhost:{door_port} · paused")
        } else {
            format!("localhost:{door_port} · off")
        };
        let port_color = if door.last_error.is_some() {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        let sigil_locked = self.session.read(cx).locked;
        let b = Button::new("topbar-network-traffic-sigil")
            .xsmall()
            .disabled(sigil_locked)
            .rounded(px(999.))
            .accessibility_id("topbar-network-traffic-sigil")
            .accessibility_label(format!("Network posture: {label}, {port_text}"))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.session.read(cx).locked {
                    return;
                }
                if let crate::spheres::settings::Presentation::Open { main, .. } =
                    this.settings_presentation
                {
                    let _ = cx.update_window(main, |_, w, _| w.activate_window());
                }
                this.traffic_inspector_open = !this.traffic_inspector_open;
                this.agents_popover_open = false;
                cx.notify();
            }))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(dot_hex)))
                    .child(lucide_icon(icon, 12.0).text_color(cx.theme().foreground))
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(label),
                    )
                    .when(!compact_bar, |el| {
                        el.child(
                            h_flex()
                                .gap(px(2.))
                                .items_end()
                                .h(px(10.))
                                .child(
                                    div()
                                        .w(px(2.5))
                                        .h(px(if down_active { 9. } else { 4. }))
                                        .rounded_sm()
                                        .bg(if down_active {
                                            Hsla::from(rgb(green))
                                        } else {
                                            cx.theme().muted_foreground.opacity(0.35)
                                        }),
                                )
                                .child(
                                    div()
                                        .w(px(2.5))
                                        .h(px(if up_active { 7. } else { 3. }))
                                        .rounded_sm()
                                        .bg(if up_active {
                                            Hsla::from(rgb(dot_hex))
                                        } else {
                                            cx.theme().muted_foreground.opacity(0.35)
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(port_color)
                                .child(port_text),
                        )
                    }),
            );
        if self.traffic_inspector_open {
            b.outline().custom(
                ButtonCustomVariant::new(cx)
                    .color(cx.theme().primary)
                    .foreground(cx.theme().foreground)
                    .hover(cx.theme().primary.opacity(0.22)),
            )
        } else {
            b.custom(
                ButtonCustomVariant::new(cx)
                    .color(cx.theme().foreground.opacity(0.30))
                    .foreground(cx.theme().foreground)
                    .hover(cx.theme().foreground.opacity(0.11))
                    .active(cx.theme().foreground.opacity(0.15)),
            )
        }
    }

    fn render_topbar_popovers(
        &self,
        sess: &crate::state::AppSession,
        door: &DoorGatewaySnapshot,
        pending_proposals: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.traffic_inspector_open {
            let door_port = door.bound_port.unwrap_or(door.configured_port);
            let in_break_ui = self.is_any_break_ui_active(cx);
            let profile_name = if door.paranoid.enabled && sess.offline_session_enforced {
                "Paranoid Mode armed · Strict Offline Session (zero network egress)"
            } else if door.paranoid.enabled {
                "Paranoid Mode · Anonymous cloud (Tor), Cover Traffic & Review Rewriter locked on"
            } else if sess.offline_session_enforced {
                "Strict Offline Session (zero network egress)"
            } else {
                match sess.security_profile {
                    SecurityProfile::LocalOnly => "Local only (localhost loopback only)",
                    SecurityProfile::AnonCloud => {
                        "Anonymous cloud (Tor-routed anonymous inference)"
                    }
                    SecurityProfile::PrivateCloud => "Private cloud (configured providers allowed)",
                }
            };
            let door_state_str = if door.running {
                format!("listening · {} req", door.requests_handled)
            } else if door.offline_session_enforced {
                "stopped (offline)".to_owned()
            } else if door.suspended {
                "suspended (locked)".to_owned()
            } else if door.paused {
                "paused".to_owned()
            } else if door.last_error.is_some() {
                "error".to_owned()
            } else {
                "stopped".to_owned()
            };
            let tor_str = if door.cover_traffic.tor_available {
                "SOCKS5 connected"
            } else {
                "not running"
            };
            let profile_locked = door.paranoid.enabled
                || sess.offline_session_enforced
                || sess.locked
                || in_break_ui;
            let paranoid_on = door.paranoid.enabled;
            let door_btn_label = if door.running {
                "Pause Door"
            } else if door.paused {
                "Resume Door"
            } else {
                "Start Door"
            };
            let posture_footer = v_flex()
                .w_full()
                .gap_1p5()
                .pt_1p5()
                .border_t_1()
                .border_color(cx.theme().border)
                .items_start()
                .child(
                    h_flex().gap_1().flex_wrap().children(
                        [
                            (
                                SecurityProfile::LocalOnly,
                                "traffic-prof-local",
                                "Local only",
                            ),
                            (SecurityProfile::AnonCloud, "traffic-prof-anon", "Anon only"),
                            (
                                SecurityProfile::PrivateCloud,
                                "traffic-prof-private",
                                "Private",
                            ),
                        ]
                        .into_iter()
                        .map(|(prof, id, lbl)| {
                            let btn = Button::new(id)
                                .xsmall()
                                .disabled(profile_locked)
                                .accessibility_id(id)
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_security_profile_from_ui(prof, cx);
                                }));
                            if sess.security_profile == prof {
                                btn.primary()
                            } else {
                                btn.ghost()
                            }
                        }),
                    ),
                )
                .child({
                    let is_locked = sess.locked;
                    let mut btn = Button::new("traffic-paranoid-toggle")
                        .xsmall()
                        .disabled(in_break_ui || is_locked)
                        .accessibility_id("traffic-paranoid-toggle")
                        .label(if paranoid_on {
                            "Paranoid Mode: ON"
                        } else {
                            "Paranoid Mode"
                        })
                        .accessibility_label(if is_locked {
                            "Unlock Cloak to change Paranoid Mode"
                        } else if paranoid_on {
                            "Paranoid Mode: ON"
                        } else {
                            "Paranoid Mode"
                        })
                        .tooltip(if is_locked {
                            "Unlock Cloak to change Paranoid Mode"
                        } else if in_break_ui {
                            "Disabled while BreakUI preview is active"
                        } else if paranoid_on {
                            "Turn off Paranoid Mode and restore previous posture"
                        } else {
                            "Enable 1-click Paranoid Mode (Anonymous cloud, Tor cover traffic, prompt rewriting)"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                                return;
                            }
                            this.toggle_paranoid_mode_from_ui(!paranoid_on, cx);
                        }));
                    btn = if paranoid_on {
                        btn.danger()
                    } else {
                        btn.outline()
                    };
                    h_flex()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(btn)
                        .when(is_locked, |el| {
                            el.child(quiet_value("Unlock Cloak to change Paranoid Mode", cx))
                        })
                });
            return Some(
                v_flex()
                    .id("network-traffic-inspector-bar")
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .py_2()
                    .gap_1p5()
                    .bg(cx.theme().secondary)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(div().text_xs().font_semibold().child(profile_name))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                concat!(
                                                    "CloakDoor localhost:{} ({}) · ",
                                                    "Tor {} · Cover: {} · Rewriter: {}",
                                                ),
                                                door_port,
                                                door_state_str,
                                                tor_str,
                                                door.cover_traffic.status_label,
                                                door.rewrite.status_label,
                                            )),
                                    )
                                    .when_some(door.last_error.clone(), |el, err| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().danger)
                                                .child(err),
                                        )
                                    })
                                    .when_some(door.suspend_reason.clone(), |el, reason| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().warning)
                                                .child(reason),
                                        )
                                    })
                                    .when_some(
                                        door.paranoid
                                            .enabled
                                            .then(|| {
                                                door.paranoid.status.missing_prerequisite.clone()
                                            })
                                            .flatten(),
                                        |el, prereq| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().warning)
                                                    .child(format!(
                                                        "{}: {prereq}",
                                                        door.paranoid.status.pill_label
                                                    )),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        Button::new("traffic-door-toggle")
                                            .xsmall()
                                            .disabled(
                                                in_break_ui
                                                    || sess.locked
                                                    || sess.offline_session_enforced
                                                    || door.suspended,
                                            )
                                            .label(door_btn_label)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let snap = this.service.door_gateway_snapshot();
                                                let cfg = if snap.running {
                                                    DoorGatewayConfig {
                                                        paused: Some(true),
                                                        ..DoorGatewayConfig::default()
                                                    }
                                                } else {
                                                    DoorGatewayConfig {
                                                        enabled: Some(true),
                                                        paused: Some(false),
                                                        port: Some(this.settings_door_port(cx)),
                                                        ..DoorGatewayConfig::default()
                                                    }
                                                };
                                                this.apply_door_config_from_ui(cfg, None, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("traffic-open-proofs")
                                            .xsmall()
                                            .ghost()
                                            .label("Status & Proofs ›")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_workspace_setting(
                                                    SettingsAnchor::StatusAndProofs,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("traffic-close")
                                            .xsmall()
                                            .ghost()
                                            .accessibility_label("Close network inspector")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.traffic_inspector_open = false;
                                                cx.notify();
                                            }))
                                            .child(lucide_icon(LucideIcon::X, 12.0)),
                                    ),
                            ),
                    )
                    .child(posture_footer)
                    .into_any_element(),
            );
        }

        if self.agents_popover_open {
            return Some(
                h_flex()
                    .id("regents-agents-popover-bar")
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .bg(cx.theme().secondary)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(regents_crown_mark(16.0, cx.theme().primary))
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .child("Regents Agents & Connected Apps"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} pending proposal{} awaiting review",
                                                pending_proposals,
                                                if pending_proposals == 1 { "" } else { "s" }
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Button::new("agents-pop-open-home")
                                    .xsmall()
                                    .ghost()
                                    .label("Agent Home ›")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let label = this.active_sphere.rail_label().to_owned();
                                        let from = this.current_sphere_return_dest();
                                        this.navigate_with_return(
                                            label,
                                            from,
                                            CloakDestination::Apps {
                                                sub: AppsSubRoute::AgentHome,
                                            },
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("agents-pop-open-regents")
                                    .xsmall()
                                    .primary()
                                    .label("Open Regents ›")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let label = this.active_sphere.rail_label().to_owned();
                                        let from = this.current_sphere_return_dest();
                                        this.navigate_with_return(
                                            label,
                                            from,
                                            CloakDestination::regents(RegentsSubRoute::Gallery),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("agents-pop-close")
                                    .xsmall()
                                    .ghost()
                                    .accessibility_label("Close agents popover")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.agents_popover_open = false;
                                        cx.notify();
                                    }))
                                    .child(lucide_icon(LucideIcon::X, 12.0)),
                            ),
                    )
                    .into_any_element(),
            );
        }

        None
    }

    fn render_top_status_strip(
        &self,
        door: &DoorGatewaySnapshot,
        layout_tier: LayoutTier,
        narrow_collapse: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let wheel_open = self.is_command_wheel_open(cx);
        let quick_bar_open = self.is_quick_bar_open(cx);
        let compact_bar = layout_tier.is_compact();
        let show_agent_tooltips = !sess.locked && self.settings_show_agent_tooltips(cx);
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let door_mcp_endpoint = format!("http://127.0.0.1:{door_port}/v1/context/mcp");

        let quick_bar_btn = {
            let b = Button::new("topbar-quick-bar")
                .xsmall()
                .disabled(sess.locked)
                .accessibility_id("topbar-quick-bar")
                .accessibility_label("Toggle Quick Bar")
                .on_click(cx.listener(|this, _, window, cx| {
                    let _ = this.dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx);
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(lucide_icon(LucideIcon::Search, 13.0))
                        .when(!compact_bar, |el| el.child(div().text_xs().child("Quick"))),
                );
            if quick_bar_open {
                b.primary()
            } else {
                b.ghost()
            }
        };
        let wheel_btn = {
            let b = Button::new("topbar-command-wheel")
                .xsmall()
                .disabled(sess.locked)
                .accessibility_id("topbar-command-wheel")
                .accessibility_label("Toggle Command Wheel")
                .on_click(cx.listener(|this, _, window, cx| {
                    let _ =
                        this.dispatch_shell_command(ShellCommand::ToggleCommandWheel, window, cx);
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(lucide_icon(LucideIcon::Compass, 13.0))
                        .when(!compact_bar, |el| el.child(div().text_xs().child("Wheel"))),
                );
            if wheel_open { b.primary() } else { b.ghost() }
        };
        let agents_crown_color = if self.agents_popover_open {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        let agents_btn = {
            let agents_locked = self.session.read(cx).locked;
            let b = Button::new("topbar-regents-agents")
                .xsmall()
                .disabled(agents_locked)
                .accessibility_id("topbar-regents-agents")
                .accessibility_label("Regents Agents")
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.session.read(cx).locked {
                        return;
                    }
                    this.agents_popover_open = !this.agents_popover_open;
                    this.traffic_inspector_open = false;
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(regents_crown_mark(13.0, agents_crown_color))
                        .when(!compact_bar, |el| el.child(div().text_xs().child("Agents"))),
                );
            if self.agents_popover_open {
                b.primary()
            } else {
                b.ghost()
            }
        };

        let nav_history = self.nav_history_snapshot(cx);
        let back_label = if self.help_open {
            Some("previous page".to_owned())
        } else if let Some((lbl, _)) = self.return_link.as_ref() {
            Some(lbl.clone())
        } else {
            nav_history
                .back
                .last()
                .and_then(|d| Self::destination_sphere(d).map(|s| s.full_title().to_owned()))
        };
        let can_go_back = !sess.locked
            && (self.help_open || self.return_link.is_some() || !nav_history.back.is_empty());

        h_flex()
            .id("cloak-top-status-bar")
            .w_full()
            .min_w_0()
            .when(compact_bar, |el| el.px_2().py_1p5())
            .when(!compact_bar, |el| el.px_4().py_2())
            .gap_2()
            .items_center()
            .justify_between()
            .flex_wrap()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .when(narrow_collapse, |el| {
                        el.child(
                            Button::new("topbar-rail-peek")
                                .xsmall()
                                .ghost()
                                .track_focus(&self.rail_peek_focus)
                                .aria_expanded(self.rail_peek_open)
                                .accessibility_id("topbar-rail-peek")
                                .accessibility_label(if self.rail_peek_open {
                                    "Hide sidebar"
                                } else {
                                    "Show sidebar"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.rail_peek_open = !this.rail_peek_open;
                                    window.focus(&this.rail_peek_focus, cx);
                                    cx.notify();
                                }))
                                .child(lucide_icon(LucideIcon::PanelLeft, 14.0)),
                        )
                    })
                    .when(can_go_back, |el| {
                        let tip = match back_label.as_deref() {
                            Some(lbl) => format!("Back to {lbl} (⌘[)"),
                            None => "Back (⌘[)".to_owned(),
                        };
                        el.child(
                            Button::new("topbar-nav-back")
                                .xsmall()
                                .ghost()
                                .accessibility_id("topbar-nav-back")
                                .accessibility_label(tip.clone())
                                .tooltip(tip)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let _ = this.navigate_back_button(window, cx);
                                }))
                                .child(lucide_icon(LucideIcon::ArrowLeft, 14.0)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(compact_bar, |el| el.text_sm())
                            .when(!compact_bar, |el| el.text_base())
                            .font_semibold()
                            .child(if self.help_open {
                                "Cloak Guide"
                            } else if layout_tier.is_narrow()
                                && self.active_sphere == CloakSphere::Apps
                            {
                                self.active_sphere.rail_label()
                            } else {
                                self.active_sphere.full_title()
                            }),
                    )
                    .when(self.help_open, |el| {
                        el.child(
                            Button::new("help-replay-onboarding")
                                .xsmall()
                                .ghost()
                                .disabled(sess.locked)
                                .label("Replay Onboarding & Tour")
                                .tooltip(if sess.locked {
                                    "Unlock Cloak to replay onboarding"
                                } else {
                                    "Reopen the Welcome to Cloak guide and Route Tour"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.replay_onboarding_and_tour(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .flex_wrap()
                    .child(quick_bar_btn)
                    .child(wheel_btn)
                    .child(agents_btn)
                    .child(
                        self.render_network_traffic_sigil(&sess, door, compact_bar, cx)
                            .when(show_agent_tooltips, |b| {
                                b.tooltip(agent_details_tooltip_text(
                                    &CLOAKDOOR_AGENT_SPEC,
                                    Some("cloak home status --json"),
                                    Some(&door_mcp_endpoint),
                                ))
                            }),
                    )
                    .when_some(
                        agent_details_badge(
                            "agent-badge-cloakdoor",
                            &CLOAKDOOR_AGENT_SPEC,
                            Some("cloak home status --json"),
                            Some(&door_mcp_endpoint),
                            show_agent_tooltips,
                            cx,
                        ),
                        |el, badge| el.child(badge),
                    )
                    .when(sess.locked, |el| {
                        el.child(
                            Button::new("topbar-unlock")
                                .xsmall()
                                .primary()
                                .disabled(sess.os_auth_in_progress)
                                .label(if sess.os_auth_in_progress {
                                    "Authenticating…"
                                } else {
                                    "Unlock"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_verified_unlock(cx);
                                })),
                        )
                    }),
            )
    }
}

fn apply_native_tray_state(next: TrayMenuState, cx: &mut App) {
    let handle = cx.update_global::<NativeTrayGlobal, Option<Arc<NativeTrayHandle>>>(|g, _| {
        if g.last_state.as_ref() == Some(&next) {
            return None;
        }
        g.last_state = Some(next.clone());
        g.handle.clone()
    });
    if let Some(h) = handle {
        h.update(&next);
    }
}

/// Refreshes the OS menu bar / tray label after a 0-window background `SessionLock`.
pub fn sync_native_tray_after_lock(
    door: &DoorGatewaySnapshot,
    locked: bool,
    offline_session: bool,
    security_profile: SecurityProfile,
    cx: &mut App,
) {
    if !cx.has_global::<NativeTrayGlobal>() {
        return;
    }
    let profile_label = cx
        .try_global::<NativeTrayGlobal>()
        .and_then(|g| g.last_state.as_ref().map(|s| s.profile_label.clone()))
        .unwrap_or_default();
    let avail = crate::updater::updater_available_version(cx);
    let next = build_tray_menu_state(
        door,
        locked,
        offline_session,
        security_profile,
        profile_label,
        avail,
    );
    apply_native_tray_state(next, cx);
}

fn build_tray_menu_state(
    door: &DoorGatewaySnapshot,
    locked: bool,
    offline_session: bool,
    security_profile: SecurityProfile,
    profile_label: String,
    available_version: Option<String>,
) -> TrayMenuState {
    let profile_wire = match security_profile {
        SecurityProfile::LocalOnly => "localOnly",
        SecurityProfile::AnonCloud => "anonCloud",
        SecurityProfile::PrivateCloud => "privateCloud",
    };
    let gate = evaluate_signed_updater_gate(profile_wire, offline_session, false);
    TrayMenuState {
        door_port: door.bound_port.unwrap_or(door.configured_port),
        door_running: door.running,
        door_paused: door.paused,
        door_suspended: door.suspended,
        offline_session,
        locked,
        update_allowed: gate.check_allowed,
        available_version,
        profile_label,
    }
}

fn build_tray_menu_state_from(
    door: &DoorGatewaySnapshot,
    sess: &AppSession,
    profile_label: &str,
    available_version: Option<String>,
) -> TrayMenuState {
    build_tray_menu_state(
        door,
        sess.locked,
        sess.offline_session_enforced,
        sess.security_profile,
        profile_label.to_owned(),
        available_version,
    )
}

impl Focusable for WorkspaceWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.window_focus.clone()
    }
}

impl Render for WorkspaceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.active_sphere == CloakSphere::Local {
            self.sync_candidate_input(window, cx);
        }
        self.sync_chat_unread_state(None, cx);
        self.frame_count = self.frame_count.saturating_add(1);
        if self.frame_count == 1
            && let Some((start, slot)) = self.first_frame_probe.take()
        {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(ms);
            }
        }

        let layout_tier =
            LayoutTier::from_viewport(window.viewport_size().width, window.rem_size());
        let narrow_collapse = layout_tier.is_compact()
            || (layout_tier == LayoutTier::Medium && self.settings_sidebar_auto_collapse(cx));
        if !narrow_collapse {
            self.rail_peek_open = false;
            if self.rail_peek_focus.is_focused(window) {
                window.focus(&self.window_focus, cx);
            }
        }
        let rail_layout = if self.rail_peek_open {
            LayoutTier::Compact
        } else {
            layout_tier
        };
        let dense = self.settings_pane_density_compact(cx);
        let rail_w = rail_layout.rail_width(dense);
        let rail_w = if rail_layout.is_narrow() {
            px(rail_w).max(window.rem_size() * (rail_w / 16.))
        } else {
            px(rail_w)
        };
        let pane_width =
            window.viewport_size().width - if narrow_collapse { px(0.) } else { rail_w };
        let sess_snap = self.session.read(cx).clone();
        if sess_snap.locked || self.is_any_break_ui_active(cx) {
            self.active_context_prompt = None;
        }
        if let Some(prompt) = &self.active_context_prompt {
            if self.context_prompt_restore.as_ref().map(|(id, _)| *id) != Some(prompt.prompt_id) {
                let previous = self
                    .context_prompt_restore
                    .take()
                    .map(|(_, focus)| focus)
                    .or_else(|| window.focused(cx))
                    .unwrap_or_else(|| self.window_focus.clone());
                self.context_prompt_restore = Some((prompt.prompt_id, previous));
                window.focus(&self.context_prompt_focus[3], cx);
            }
        } else if let Some((_, previous)) = self.context_prompt_restore.take()
            && !sess_snap.locked
        {
            window.focus(&previous, cx);
        }
        if self.last_locked_title_cleared != sess_snap.locked {
            self.last_locked_title_cleared = sess_snap.locked;
            if sess_snap.locked {
                window.set_window_title("Cloak");
                window.close_all_dialogs(cx);
            } else {
                let title = cx
                    .try_global::<crate::updater::AppBundleIdentity>()
                    .map(|id| id.display_name.clone())
                    .unwrap_or_else(|| "Cloak".into());
                window.set_window_title(&title);
                // The lock screen's focused Unlock button has just been removed.
                window.focus(&self.window_focus, cx);
                if matches!(
                    self.settings_presentation,
                    crate::spheres::settings::Presentation::AfterUnlock
                ) {
                    cx.defer_in(window, |ws, w, cx| {
                        ws.show_settings_window(w, cx);
                    });
                }
            }
        }
        if sess_snap.locked && (self.onboarding.modal_open || self.onboarding.tour_open) {
            self.onboarding.close_for_lock();
        }
        if self.onboarding.tour_open {
            self.onboarding.sync_active_sphere(self.active_sphere);
        }
        if self.active_sphere != CloakSphere::PrivateFunds
            || self.help_open
            || sess_snap.locked
            || sess_snap.offline_session_enforced
            || sess_snap.security_profile == SecurityProfile::LocalOnly
        {
            self.evict_private_funds_qr_slot(cx);
        }
        let door_snap = self.service.door_gateway_snapshot();
        let pending_proposals = self.inbox.read(cx).pending_count();
        let breadcrumb = self.render_return_breadcrumb_bar(cx);
        let tour_strip = self.render_route_tour_strip(
            door_snap.bound_port.unwrap_or(door_snap.configured_port),
            cx,
        );
        let popover = self.render_topbar_popovers(&sess_snap, &door_snap, pending_proposals, cx);
        let onboarding_modal = if self.active_context_prompt.is_none() {
            self.render_onboarding_modal(&door_snap, window, cx)
        } else {
            None
        };

        div()
            .id("cloak-desktop-root")
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                if !this.session.read(cx).locked
                    && this.active_context_prompt.is_none()
                    && !this.onboarding.modal_open
                    && !window.has_active_dialog(cx)
                    && !this.is_quick_bar_open(cx)
                    && !this.is_command_wheel_open(cx)
                    && !this.is_settings_recording_shortcut(cx)
                {
                    this.select_sphere(CloakSphere::Settings, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if this.saved_work.update(cx, |e, cx| e.close(window, cx)) {
                    window.remove_window();
                }
            }))
            .relative()
            // Chat hosts the same focus handle while it is visible, so its
            // shortcuts work before the first click in the composer.
            .when(
                self.active_sphere != CloakSphere::Chat || self.help_open || sess_snap.locked,
                |root| root.track_focus(&self.window_focus),
            )
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if let Some(prompt) = &this.active_context_prompt {
                    match ev.keystroke.key.as_str() {
                        "escape" => this.answer_context_prompt(prompt.prompt_id, None, cx),
                        "tab" => {
                            let buttons = &this.context_prompt_focus;
                            let index = buttons
                                .iter()
                                .position(|f| f.is_focused(window))
                                .unwrap_or(3);
                            let step = if ev.keystroke.modifiers.shift {
                                buttons.len() - 1
                            } else {
                                1
                            };
                            window.focus(&buttons[(index + step) % buttons.len()], cx);
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.is_settings_recording_shortcut(cx) {
                    return;
                }
                if this.onboarding.modal_open && !this.session.read(cx).locked {
                    if ev.keystroke.key == "escape" {
                        this.dismiss_onboarding_modal(true, window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if !this.session.read(cx).locked
                    && Self::is_explicit_shell_overlay_chord(&ev.keystroke)
                    && this.handle_shell_shortcut(&ev.keystroke, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.active_context_prompt.is_some() {
                    return;
                }
                if this.is_settings_recording_shortcut(cx) {
                    return;
                }
                if this.onboarding.modal_open && !this.session.read(cx).locked {
                    if ev.keystroke.key == "escape" {
                        this.dismiss_onboarding_modal(true, window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if !this.session.read(cx).locked
                    && this.handle_shell_shortcut(&ev.keystroke, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if ev.keystroke.key == "escape" && this.rail_peek_open {
                    this.rail_peek_open = false;
                    window.focus(&this.rail_peek_focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.session.read(cx).locked {
                    return;
                }
                if ev.keystroke.key == "f1" {
                    if this.help_open {
                        this.close_help_guide(window, cx);
                    } else {
                        this.open_help_guide(None, window, cx);
                    }
                    return;
                }
                if ev.keystroke.key == "escape" {
                    if this.traffic_inspector_open || this.agents_popover_open {
                        this.traffic_inspector_open = false;
                        this.agents_popover_open = false;
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.active_sphere == CloakSphere::Cloud
                        && this.close_cloud_providers_menu(cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                    if this.help_open {
                        this.close_help_guide(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if this.active_review.is_some() {
                        this.close_review(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
                let mods = ev.keystroke.modifiers;
                if (mods.platform || mods.control)
                    && !mods.alt
                    && !mods.shift
                    && ev.keystroke.key == "["
                {
                    if this.follow_return_link(window, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if this.active_sphere == CloakSphere::Cloud && this.cloud_back_to_overview(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if this.active_sphere == CloakSphere::PrivateFunds
                        && this.private_funds_back_to_overview(window, cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                }
                let _ = this.try_handle_sphere_shortcut(ev, window, cx);
            }))
            .child(
                h_flex()
                    .size_full()
                    .when(
                        self.service.platform_capabilities().transparent_titlebar
                            && !window.is_fullscreen()
                            && !matches!(
                                self.settings_presentation,
                                crate::spheres::settings::Presentation::Inline
                            ),
                        |row| row.pt(px(32.)),
                    )
                    .when(!narrow_collapse, |row| {
                        row.child(self.render_sidebar(&door_snap, rail_layout, dense, rail_w, cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_top_status_strip(
                                &door_snap,
                                layout_tier,
                                narrow_collapse,
                                cx,
                            ))
                            .when_some(popover, |col, p| col.child(p))
                            .when_some(breadcrumb, |col, b| col.child(b))
                            .when_some(tour_strip, |col, t| col.child(t))
                            .when_some(
                                self.active_context_prompt
                                    .is_none()
                                    .then(|| self.render_live_context_prompt_banner(cx))
                                    .flatten(),
                                |col, b| col.child(b),
                            )
                            .child(div().flex_1().overflow_hidden().map(|el| {
                                let sess_now = self.session.read(cx);
                                let body = if sess_now.locked {
                                    let reason =
                                        sess_now.lock_reason.clone().unwrap_or_else(|| {
                                            "Locked. Re-authenticate to continue.".into()
                                        });
                                    let auth_busy = sess_now.os_auth_in_progress;
                                    el.child(
                                        v_flex()
                                            .id("workspace-lock-curtain")
                                            .size_full()
                                            .items_center()
                                            .justify_center()
                                            .gap_2()
                                            .p_6()
                                            .bg(cx.theme().background)
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .child("Cloak is locked"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(reason),
                                            )
                                            .child(
                                                Button::new("wallet-unlock-btn")
                                                    .small()
                                                    .primary()
                                                    .disabled(auth_busy)
                                                    .label(if auth_busy {
                                                        "Authenticating…"
                                                    } else {
                                                        "Re-authenticate (Fresh Snapshot)"
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.request_verified_unlock(cx);
                                                    })),
                                            ),
                                    )
                                } else if self.help_open {
                                    el.child(self.render_help_guide_surface(cx))
                                } else {
                                    match self.active_sphere {
                                        CloakSphere::Chat => el.child(self.render_chat_sphere(cx)),
                                        CloakSphere::Local => {
                                            el.child(self.render_local_sphere_with_tabs(
                                                window, pane_width, cx,
                                            ))
                                        }
                                        CloakSphere::Cloud => {
                                            el.child(self.render_cloud_sphere(cx))
                                        }
                                        CloakSphere::Apps => el.child(
                                            self.render_apps_and_review(window, pane_width, cx),
                                        ),
                                        CloakSphere::PrivateFunds => {
                                            el.child(self.render_private_funds_sphere(window, cx))
                                        }
                                        CloakSphere::Work => el.child(self.render_work_sphere(cx)),
                                        CloakSphere::Regents => {
                                            el.child(self.render_regents_sphere(cx))
                                        }
                                        CloakSphere::Settings => {
                                            el.child(self.render_settings_sphere(cx))
                                        }
                                    }
                                };
                                body.when(self.rail_peek_open, |body| {
                                    body.child(self.render_sidebar(
                                        &door_snap,
                                        rail_layout,
                                        dense,
                                        rail_w,
                                        cx,
                                    ))
                                })
                            }))
                            .when(SHOW_BREAK_UI && !self.session.read(cx).locked, |col| {
                                col.child(self.render_floating_break_ui_bar(cx))
                            }),
                    ),
            )
            .children(self.render_shell_overlays(window, cx))
            .when_some(onboarding_modal, |root, modal| root.child(modal))
    }
}
