//! `Local -> Local Access` page implementation:
//! - Connected Apps & Strict Offline Session controls
//! - Permissioned macOS Personal Data connectors (Calendar, Reminders, Contacts)
//! - Apple Foundation Models (on-device) status & opt-in toggle

use crate::spheres::local::profile_security::page_form;
use crate::spheres::settings::SettingsAnchor;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::{LifecycleEvent, LocalAccessSnapshot};
use cloak_platform::{
    APPLE_INTELLIGENCE_SETTINGS_URL, AppleFoundationStatus, PersonalDataAccessStatus,
    PersonalDataSource, PlatformCapabilities,
};
use cloak_ui_kit::{
    Btn, Format as Fmt, NoticeTone as Tone, PrivacyBadgeTone as Badge, StatusPill, UiSurface as Ui,
    WindowStore,
};
use gpui_kit::*;
use std::collections::HashSet;

fn source_idx(source: PersonalDataSource) -> usize {
    match source {
        PersonalDataSource::Calendar => 0,
        PersonalDataSource::Reminders => 1,
        PersonalDataSource::Contacts => 2,
    }
}

#[derive(Default)]
struct LocalAccessUiState {
    snapshot: Option<LocalAccessSnapshot>,
    snapshot_service_gen: Option<u64>,
    snapshot_seq: u64,
    loading: bool,
    refresh_gen: u64,
    busy_sources: HashSet<PersonalDataSource>,
    source_gens: [u64; 3],
    busy_apple_fm: bool,
    apple_fm_gen: u64,
    last_error: Option<String>,
    last_notice: Option<String>,
}

impl LocalAccessUiState {
    fn apply_versioned_snapshot(&mut self, service_gen: u64, seq: u64, snap: LocalAccessSnapshot) {
        if self.snapshot_service_gen != Some(service_gen) || seq >= self.snapshot_seq {
            self.snapshot = Some(snap);
            self.snapshot_service_gen = Some(service_gen);
            self.snapshot_seq = seq;
        }
    }
}

cloak_ui_kit::impl_window_store_global!(LocalAccessUiGlobal, Entity<LocalAccessUiState>);

fn local_access_ui_entity(window_id: &str, cx: &mut App) -> Entity<LocalAccessUiState> {
    WindowStore::entity_for::<LocalAccessUiState, LocalAccessUiGlobal>(window_id, cx)
}

fn personal_data_pill(status: PersonalDataAccessStatus, enabled: bool, cx: &App) -> Div {
    let (label, tone) = match status {
        PersonalDataAccessStatus::Authorized if enabled => ("Enabled", Badge::LocalOnly),
        PersonalDataAccessStatus::Authorized => ("Allowed", Badge::Neutral),
        PersonalDataAccessStatus::NotDetermined => ("Not requested", Badge::Neutral),
        PersonalDataAccessStatus::Denied => ("Denied", Badge::Caution),
        PersonalDataAccessStatus::Restricted => ("Restricted", Badge::Caution),
        PersonalDataAccessStatus::Unavailable => ("Unavailable", Badge::Neutral),
    };
    StatusPill::privacy(label, tone, cx)
}

fn apple_fm_pill(status: &AppleFoundationStatus, enabled: bool, cx: &App) -> Div {
    let (label, tone) = match status {
        AppleFoundationStatus::Available if enabled => ("Active", Badge::LocalOnly),
        AppleFoundationStatus::Available => ("Ready", Badge::LocalOnly),
        AppleFoundationStatus::ModelNotReady => (status.pill_label(), Badge::Caution),
        AppleFoundationStatus::AppleIntelligenceNotEnabled => (status.pill_label(), Badge::Caution),
        AppleFoundationStatus::DeviceNotEligible | AppleFoundationStatus::Unavailable { .. } => {
            (status.pill_label(), Badge::Neutral)
        }
    };
    StatusPill::privacy(label, tone, cx)
}

fn source_description(source: PersonalDataSource) -> &'static str {
    match source {
        PersonalDataSource::Calendar => "Events in the next 7 days.",
        PersonalDataSource::Reminders => "Open reminders.",
        PersonalDataSource::Contacts => "Looks up contacts you name in a local chat.",
    }
}

fn source_row_id(source: PersonalDataSource) -> &'static str {
    match source {
        PersonalDataSource::Calendar => "local-access-toggle-calendar",
        PersonalDataSource::Reminders => "local-access-toggle-reminders",
        PersonalDataSource::Contacts => "local-access-toggle-contacts",
    }
}

fn source_settings_btn_id(source: PersonalDataSource) -> &'static str {
    match source {
        PersonalDataSource::Calendar => "local-access-open-calendar-settings",
        PersonalDataSource::Reminders => "local-access-open-reminders-settings",
        PersonalDataSource::Contacts => "local-access-open-contacts-settings",
    }
}

impl WorkspaceWindow {
    /// Clears cached Local Access state and invalidates all in-flight probes/toggles on lock so
    /// locked sessions never retain or apply an earlier session's snapshot or replies.
    pub(crate) fn on_local_access_ui_session_locked(&self, cx: &mut App) {
        let Some(ent) = cx
            .try_global::<LocalAccessUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id).cloned())
        else {
            return;
        };
        ent.update(cx, |st, cx| {
            st.snapshot = None;
            st.snapshot_service_gen = None;
            st.snapshot_seq = 0;
            st.loading = false;
            st.refresh_gen = st.refresh_gen.saturating_add(1);
            st.busy_sources.clear();
            for sgen in &mut st.source_gens {
                *sgen = sgen.saturating_add(1);
            }
            st.busy_apple_fm = false;
            st.apple_fm_gen = st.apple_fm_gen.saturating_add(1);
            st.last_error = None;
            st.last_notice = None;
            cx.notify();
        });
    }

    /// Triggers an asynchronous, generation-scoped Local Access refresh outside `render`.
    pub(crate) fn refresh_local_access_snapshot(&self, force: bool, cx: &mut Context<Self>) {
        if !PlatformCapabilities::current().is_macos() {
            return;
        }
        let Some(action_gen) = self.local_unlocked_generation(cx) else {
            return;
        };
        let ui = local_access_ui_entity(&self.window_id, cx);
        let (has_fresh, loading) = {
            let st = ui.read(cx);
            (
                st.snapshot.is_some() && st.snapshot_service_gen == Some(action_gen),
                st.loading,
            )
        };
        if loading || (has_fresh && !force) {
            return;
        }
        let req_gen = ui.update(cx, |st, _| {
            st.loading = true;
            st.refresh_gen = st.refresh_gen.saturating_add(1);
            st.refresh_gen
        });
        cx.notify();
        let service = self.service.clone();
        let window_id = self.window_id.clone();
        cx.spawn(async move |weak, cx| {
            let (seq, snap) = cx
                .background_executor()
                .spawn(async move { service.local_access_snapshot_versioned() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let ent = local_access_ui_entity(&window_id, cx);
                let live_gen = this.local_unlocked_generation(cx);
                let mut refreshed = false;
                ent.update(cx, |st, _| {
                    if st.refresh_gen != req_gen {
                        return;
                    }
                    st.loading = false;
                    if live_gen == Some(action_gen) && seq > 0 {
                        st.apply_versioned_snapshot(action_gen, seq, snap);
                        refreshed = true;
                    }
                });
                if refreshed {
                    this.sync_native_tray_state(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_personal_data_source(
        &mut self,
        source: PersonalDataSource,
        next_enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(action_gen) = self.local_action_generation(cx) else {
            return;
        };
        let ui = local_access_ui_entity(&self.window_id, cx);
        if ui.read(cx).busy_sources.contains(&source) {
            return;
        }
        let idx = source_idx(source);
        let req_gen = ui.update(cx, |st, _| {
            st.busy_sources.insert(source);
            st.last_error = None;
            st.last_notice = None;
            st.source_gens[idx] = st.source_gens[idx].saturating_add(1);
            st.source_gens[idx]
        });
        cx.notify();

        let service = self.service.clone();
        let window_id = self.window_id.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let result = service.set_local_access_source_enabled(source, next_enabled);
                    let (seq, latest) = service.local_access_snapshot_versioned();
                    (result, seq, latest)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let ent = local_access_ui_entity(&window_id, cx);
                let live_gen = this.local_action_generation(cx);
                ent.update(cx, |st, _| {
                    if st.source_gens[idx] != req_gen {
                        return;
                    }
                    st.busy_sources.remove(&source);
                    if live_gen != Some(action_gen) {
                        return;
                    }
                    if res.1 > 0 {
                        st.apply_versioned_snapshot(action_gen, res.1, res.2);
                    }
                    match res.0 {
                        Ok(_) => {
                            let state = Fmt::pick(next_enabled, "enabled", "turned off");
                            st.last_notice = Some(format!(
                                "{} {state} for on-device local chats.",
                                source.title()
                            ));
                            st.last_error = None;
                        }
                        Err(err) => {
                            st.last_error = Some(err.to_string());
                            st.last_notice = None;
                        }
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_apple_foundation_models(&mut self, next_enabled: bool, cx: &mut Context<Self>) {
        let Some(action_gen) = self.local_action_generation(cx) else {
            return;
        };
        let ui = local_access_ui_entity(&self.window_id, cx);
        if ui.read(cx).busy_apple_fm {
            return;
        }
        let req_gen = ui.update(cx, |st, _| {
            st.busy_apple_fm = true;
            st.last_error = None;
            st.last_notice = None;
            st.apple_fm_gen = st.apple_fm_gen.saturating_add(1);
            st.apple_fm_gen
        });
        cx.notify();

        let service = self.service.clone();
        let window_id = self.window_id.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let result = service.set_local_use_apple_foundation_models(next_enabled);
                    let (seq, latest) = service.local_access_snapshot_versioned();
                    (result, seq, latest)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let ent = local_access_ui_entity(&window_id, cx);
                let live_gen = this.local_action_generation(cx);
                let mut applied = false;
                ent.update(cx, |st, _| {
                    if st.apple_fm_gen != req_gen {
                        return;
                    }
                    st.busy_apple_fm = false;
                    if live_gen != Some(action_gen) {
                        return;
                    }
                    if res.1 > 0 {
                        st.apply_versioned_snapshot(action_gen, res.1, res.2);
                        applied = true;
                    }
                    match res.0 {
                        Ok(_) => {
                            let state = Fmt::pick(next_enabled, "enabled", "turned off");
                            st.last_notice = Some(format!(
                                "Apple Foundation Models {state} for local answers."
                            ));
                            st.last_error = None;
                        }
                        Err(err) => {
                            st.last_error = Some(err.to_string());
                            st.last_notice = None;
                        }
                    }
                });
                if applied {
                    this.sync_native_tray_state(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_local_access_page_impl(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let caps = PlatformCapabilities::current();
        let sess = self.session.read(cx).clone();
        let ro = sess.locked || self.service.has_external_readonly_host();
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let status = sess.door_status_label(door.paused, &door);
        let ui = local_access_ui_entity(&self.window_id, cx);
        let (snap_opt, snap_service_gen, loading, busy_sources, busy_fm, err_msg, notice_msg) = {
            let st = ui.read(cx);
            (
                st.snapshot.clone(),
                st.snapshot_service_gen,
                st.loading,
                st.busy_sources.clone(),
                st.busy_apple_fm,
                st.last_error.clone(),
                st.last_notice.clone(),
            )
        };
        let fresh_snap = (!sess.locked)
            .then(|| snap_opt.filter(|_| snap_service_gen == Some(sess.service_generation)))
            .flatten();
        let win_hook_id = self.window_id.clone();

        let mut form = page_form(
            "local-access-page",
            "Device Access",
            "Manage connections and opt-in on-device sources for Local chats.",
            None,
            None,
            cx,
        )
        .standalone(
            WindowStore::mount_hook(move |window, cx| {
                WindowStore::ensure_eviction::<Entity<LocalAccessUiState>, LocalAccessUiGlobal>(
                    &win_hook_id,
                    window,
                    cx,
                );
            }),
            cx,
        )
        .banner(
            Tone::InfoBlue,
            "Strictly Local-Only Context",
            Some(
                "Only Local chats and Quick Bar local answers use what you turn on here. \
                 Cloud providers never read it."
                    .into(),
            ),
            cx,
        )
        .when_some((!sess.locked).then_some(err_msg).flatten(), |f, msg| {
            f.banner(Tone::SecurityOrange, "Local Access", Some(msg.into()), cx)
        })
        .when_some((!sess.locked).then_some(notice_msg).flatten(), |f, msg| {
            f.banner(
                Tone::LiveGreen,
                "Local Access Updated",
                Some(msg.into()),
                cx,
            )
        })
        .bare_section("local-access-group", cx)
        .sub(
            "Connected Apps",
            format!("{status} · 127.0.0.1:{port}"),
            Btn::pair(
                Btn::v_win_act(
                    "local-access-open-apps",
                    "Manage Apps",
                    Btn::Ghost,
                    |this, w, cx| this.select_sphere(crate::state::CloakSphere::Apps, w, cx),
                    cx,
                ),
                Btn::v_win_act(
                    "local-access-open-remote-hosts",
                    "Remote Hosts",
                    Btn::Ghost,
                    |this, w, cx| {
                        let _ = this.open_settings_at(SettingsAnchor::RemoteHosts, w, cx);
                    },
                    cx,
                ),
            ),
            cx,
        )
        .view_action(
            "Strict Offline Session",
            "Blocks all internet connections across models, packs, websites, and cloud services.",
            (
                "local-access-toggle-offline",
                Fmt::pick(
                    sess.offline_session_enforced,
                    "Turn Off Offline Session",
                    "Enable Strict Offline",
                ),
                Btn::Primary,
                sess.locked,
            ),
            |this, cx| {
                if this.local_action_generation(cx).is_none() {
                    return;
                }
                let next = !this.session.read(cx).offline_session_enforced;
                let _ = this
                    .service
                    .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(next));
                this.refresh_all_stores(cx);
                cx.notify();
            },
            cx,
        );

        if caps.is_macos() {
            let has_fresh_snap = fresh_snap.is_some();
            let pending_label = if sess.locked {
                "Locked"
            } else if loading {
                "Checking…"
            } else {
                "Not checked"
            };
            let refresh_disabled = sess.locked || loading;

            // Apple Foundation Models (on-device) section (#25)
            let (fm_pill, fm_desc, fm_enabled, fm_available, fm_open_settings) = match fresh_snap
                .as_ref()
            {
                Some(snap) => {
                    let enabled = snap.settings.use_apple_foundation_models;
                    let avail = snap.apple_foundation_status.is_available();
                    let active = snap.apple_foundation_ready && avail;
                    (
                        apple_fm_pill(&snap.apple_foundation_status, active, cx),
                        snap.apple_foundation_status.explanation().to_owned(),
                        enabled,
                        avail,
                        snap.apple_foundation_status.can_open_system_settings(),
                    )
                }
                None => (
                    StatusPill::privacy(pending_label, Badge::Neutral, cx),
                    if sess.locked {
                        "Unlock Cloak to inspect or change Apple Intelligence access.".into()
                    } else if loading {
                        "Checking Apple Intelligence availability on this Mac…".into()
                    } else {
                        "Click Refresh to check Apple Intelligence availability on this Mac.".into()
                    },
                    false,
                    false,
                    false,
                ),
            };
            let fm_toggle_disabled =
                ro || !has_fresh_snap || busy_fm || (!fm_enabled && !fm_available);
            let mut fm_controls = Ui::row_wrap()
                .gap_2()
                .child(fm_pill)
                .child(Btn::view(
                    "local-access-toggle-apple-fm",
                    if busy_fm {
                        "Updating…"
                    } else if fm_enabled {
                        "Turn Off"
                    } else {
                        "Enable"
                    },
                    if fm_enabled { Btn::Ghost } else { Btn::Primary },
                    fm_toggle_disabled,
                    move |this, cx| this.toggle_apple_foundation_models(!fm_enabled, cx),
                    cx,
                ))
                .child(Btn::view(
                    "local-access-refresh-apple-fm",
                    Fmt::pick(loading, "Checking…", "Refresh"),
                    Btn::Ghost,
                    refresh_disabled,
                    |this, cx| this.refresh_local_access_snapshot(true, cx),
                    cx,
                ));
            if fm_open_settings {
                fm_controls = fm_controls.child(Btn::of(
                    "local-access-open-apple-fm-settings",
                    "Open Settings",
                    Btn::Ghost,
                    false,
                    |_, _, cx| {
                        // System Settings URL (`x-apple.systempreferences:`) only.
                        cx.open_url(APPLE_INTELLIGENCE_SETTINGS_URL);
                    },
                ));
            }
            form = form
                .section_sub(
                    "local-access-apple-fm-group",
                    "Apple Intelligence (On-Device)",
                    "Use Apple’s built-in on-device model for Quick Bar and local file answers \
                     without downloading a separate Cloak model.",
                    cx,
                )
                .sub("Apple Foundation Models", fm_desc, fm_controls, cx);

            // Permissioned macOS Personal Data connectors section (#24)
            form = form
                .section_sub(
                    "local-access-personal-data-group",
                    "Personal Data",
                    "Grant or revoke Calendar, Reminders, and Contacts independently. Each source \
                     stays outside Local answers until you enable it here.",
                    cx,
                )
                .sub(
                    "Permission Status",
                    "Re-check macOS privacy permissions after changing System Settings.",
                    Btn::view(
                        "local-access-refresh-personal-data",
                        Fmt::pick(loading, "Refreshing…", "Refresh Permissions"),
                        Btn::Ghost,
                        refresh_disabled,
                        |this, cx| this.refresh_local_access_snapshot(true, cx),
                        cx,
                    ),
                    cx,
                );

            for source in PersonalDataSource::ALL {
                let is_busy = busy_sources.contains(&source);
                let (pill, persisted_on, is_active, src_unavailable, open_settings) =
                    match fresh_snap.as_ref() {
                        Some(snap) => {
                            let src_status = snap.statuses.status_for(source);
                            let persisted = snap.settings.is_source_enabled(source);
                            let active = persisted && src_status.is_authorized();
                            (
                                personal_data_pill(src_status, active, cx),
                                persisted,
                                active,
                                matches!(src_status, PersonalDataAccessStatus::Unavailable),
                                src_status.needs_system_settings(),
                            )
                        }
                        None => (
                            StatusPill::privacy(pending_label, Badge::Neutral, cx),
                            false,
                            false,
                            false,
                            false,
                        ),
                    };
                let next_enabled = !persisted_on;
                let btn_label = if is_busy {
                    if persisted_on {
                        "Updating…"
                    } else {
                        "Waiting for macOS…"
                    }
                } else if is_active {
                    "Revoke"
                } else if persisted_on {
                    "Turn Off"
                } else {
                    "Enable"
                };
                let btn_disabled =
                    ro || !has_fresh_snap || is_busy || (!persisted_on && src_unavailable);
                let mut row_controls = Ui::row_wrap().gap_2().child(pill).child(Btn::view(
                    source_row_id(source),
                    btn_label,
                    if persisted_on {
                        Btn::Ghost
                    } else {
                        Btn::Primary
                    },
                    btn_disabled,
                    move |this, cx| this.toggle_personal_data_source(source, next_enabled, cx),
                    cx,
                ));
                // An older preference can be on before macOS has granted this app access.
                if persisted_on && !is_active && !open_settings && !src_unavailable {
                    row_controls = row_controls.child(Btn::view(
                        format!("{}-allow", source_row_id(source)),
                        "Allow…",
                        Btn::Primary,
                        btn_disabled,
                        move |this, cx| this.toggle_personal_data_source(source, true, cx),
                        cx,
                    ));
                }
                if open_settings {
                    let settings_url = source.privacy_settings_url();
                    row_controls = row_controls.child(Btn::of(
                        source_settings_btn_id(source),
                        "Open Settings",
                        Btn::Ghost,
                        false,
                        move |_, _, cx| {
                            // System Settings URL (`x-apple.systempreferences:`) only.
                            cx.open_url(settings_url);
                        },
                    ));
                }
                form = form.sub(source.title(), source_description(source), row_controls, cx);
            }
        }

        form.finish_scroll(cx)
    }
}
