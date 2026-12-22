//! `Work -> Darkbloom` thin GPUI shell delegating runtime & view projection to `cloak-pack-p2p-serving`.

#[cfg(feature = "pack-p2p-serving")]
use super::pick;
use super::schema::{WorkItemRow, WorkTabId};
#[cfg(not(feature = "pack-p2p-serving"))]
use super::shell::app_shell::WorkAsyncSlot;
#[cfg(feature = "pack-p2p-serving")]
use super::shell::app_shell::{
    WorkAsyncSlot, WorkPosture, jb, jf, js, obj, render_view_blocks, session_links_allowed, text_or,
};
use super::state::{Cx, WorkWorkbenchView};
#[cfg(feature = "pack-p2p-serving")]
use crate::router::cloud_settings_anchor;
use crate::state::AppSession;
#[cfg(feature = "pack-p2p-serving")]
use crate::state::CloakSphere;
use cloak_core::app_platform::DomainMcpCallContext;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::darkbloom_host::{
    HostPowerThermal, ensure_darkbloom_daemon_blocking, install_verified_darkbloom,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::darkbloom_mcp::dispatch_darkbloom_mcp_tool_with_action_check;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-p2p-serving")]
use cloak_desktop_service::ServiceSnapshot;
#[cfg(feature = "pack-p2p-serving")]
pub(crate) use cloak_pack_p2p_serving::darkbloom::{
    ApOp, CanSend, DarkbloomActiveOp, DarkbloomDaemonSettings, DarkbloomLease, DarkbloomModelEntry,
    DarkbloomProbeOutcome, DarkbloomServingMode, DarkbloomTelemetry, DarkbloomUiSettings,
    LeaseKind, LeaseTone, SettingsApplyOutcome, SettingsApplyRequest, action_state,
    action_succeeded, apply_darkbloom_settings_blocking, evaluate_active_qos_pause,
    evaluate_darkbloom_lease, fetch_darkbloom_snapshot_blocking, is_dev_channel, is_unavail,
    probe_darkbloom_running_blocking, redacted_error, send_darkbloom_control_action_blocking,
    st_pair, st_pin, st_run, teardown_darkbloom_for_posture_blocking,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_pack_p2p_serving::darkbloom_view::{
    CONSOLE_URL, DOCS_URL, DarkbloomConfirm, DarkbloomViewInput, DbCmd, apply_bool_switch,
    build_break_ui_preview,
};
use cloak_platform::PlatformCapabilities;
#[cfg(all(
    feature = "pack-p2p-serving",
    any(debug_assertions, feature = "fixture-pilot")
))]
use cloak_ui_kit::BreakUiHarness;
#[cfg(feature = "pack-p2p-serving")]
use cloak_ui_kit::{
    BrandLogo, BrandMark, BreakUiMode, Btn as B, Format, NoticeTone as T, StatusPill, UiSurface,
};
#[cfg(not(feature = "pack-p2p-serving"))]
use cloak_ui_kit::{EmptyState, UiSurface};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;
#[cfg(not(feature = "pack-p2p-serving"))]
use serde_json::Value;
#[cfg(feature = "pack-p2p-serving")]
use serde_json::{Value, json};
use std::path::Path;
#[cfg(feature = "pack-p2p-serving")]
use std::path::PathBuf;
#[cfg(feature = "pack-p2p-serving")]
use std::sync::Arc;
#[cfg(feature = "pack-p2p-serving")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "pack-p2p-serving")]
use std::time::{Duration, Instant};

pub(crate) fn is_apple_silicon_host(c: &PlatformCapabilities) -> bool {
    c.local_darkbloom_hosting
}

#[cfg(feature = "pack-p2p-serving")]
const EARN_REQUIRES_CLOUD: &str = "Earn mode requires Cloud allowed with Offline Session off.";
#[cfg(feature = "pack-p2p-serving")]
const SWITCH_LOCKED: &str = "Unlock Cloak before switching models.";
#[cfg(feature = "pack-p2p-serving")]
const SAVE_LOCKED: &str = "Unlock Cloak before saving Darkbloom settings.";
#[cfg(feature = "pack-p2p-serving")]
const UNSUPPORTED_APPLY_MSG: &str = "Saved to Cloak locally; your installed Darkbloom daemon does not support remote settings apply";

#[cfg(feature = "pack-p2p-serving")]
const fn to_tone(t: LeaseTone) -> T {
    match t {
        LeaseTone::LiveGreen => T::LiveGreen,
        LeaseTone::InfoBlue => T::InfoBlue,
        LeaseTone::SecurityOrange => T::SecurityOrange,
        LeaseTone::ErrorRed => T::ErrorRed,
        LeaseTone::Neutral => T::Neutral,
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn cloud_on(s: &ServiceSnapshot) -> bool {
    !s.offline_session_enforced && s.security_profile == SecurityProfile::PrivateCloud
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Default)]
pub(crate) struct DarkbloomState {
    pub sub_tab: u8,
    pub model_filter: u8,
    pub activity_filter: u8,
    pub insights_30d: bool,
    pub settings: DarkbloomUiSettings,
    pub applied_settings: DarkbloomUiSettings,
    pub draft_revision: u64,
    pub daemon_settings: Option<DarkbloomDaemonSettings>,
    pub synced_settings_revision: Option<String>,
    pub pending_settings_sync_from_rev: Option<(String, Instant)>,
    saving_settings_draft_rev: Option<u64>,
    pending_op: Option<(String, String)>,
    pub settings_apply_conflict: Option<String>,
    pub pending_confirm: Option<DarkbloomConfirm>,
    pub probe: WorkAsyncSlot,
    pub control: WorkAsyncSlot,
    pub auto_refresh_done: bool,
    pub has_completed_probe: bool,
    pub had_previous_snapshot: bool,
    pub telemetry: DarkbloomTelemetry,
    pub connection_error: Option<(u16, String, String)>,
    pub stale_reason: Option<String>,
    pub last_control_note: Option<(bool, String, String)>,
    pub active_validate_id: Option<String>,
    pub active_local_benchmark: Option<String>,
    pub last_updated_label: Option<String>,
    pub saved_live_draft: Option<(DarkbloomUiSettings, DarkbloomUiSettings, u64)>,
    pub active_operations: Vec<DarkbloomActiveOp>,
    pub host_power: HostPowerThermal,
    pub active_qos_pause: Option<String>,
    pub qos_pause_sent: bool,
}

#[cfg(feature = "pack-p2p-serving")]
impl DarkbloomState {
    pub fn from_loaded_settings(s: DarkbloomUiSettings, bench: Option<String>) -> Self {
        Self {
            applied_settings: s.clone(),
            settings: s,
            active_local_benchmark: bench,
            ..Default::default()
        }
    }
    pub fn reset_draft_from_disk(&mut self, mut loaded: DarkbloomUiSettings) {
        if self.is_live_connected() {
            self.merge_daemon_settings(&mut loaded);
        }
        self.replace_draft(loaded);
    }
    fn merge_daemon_settings(&mut self, draft: &mut DarkbloomUiSettings) {
        if let Some(d) = &self.daemon_settings {
            d.apply_to(draft, self.settings_ram_cap_gb());
            self.synced_settings_revision = Some(d.revision.clone());
        }
    }
    fn replace_draft(&mut self, s: DarkbloomUiSettings) {
        self.settings = s.clone();
        self.applied_settings = s;
        self.pending_settings_sync_from_rev = None;
        self.settings_apply_conflict = None;
        self.draft_revision = self.draft_revision.saturating_add(1);
    }
    fn needs_cloud_for_save(&self, snap: &ServiceSnapshot) -> bool {
        self.settings.serving_mode == DarkbloomServingMode::Earn
            && self.applied_settings.serving_mode != DarkbloomServingMode::Earn
            && !cloud_on(snap)
    }
    pub fn has_unsaved_changes(&self) -> bool {
        self.settings != self.applied_settings
    }
    pub fn dirty_field_labels(&self) -> Vec<&'static str> {
        let (s, d) = (&self.applied_settings, &self.settings);
        let ram = s.idle_max_ram_gb != d.idle_max_ram_gb
            || s.in_use_serve != d.in_use_serve
            || s.in_use_max_ram_gb != d.in_use_max_ram_gb;
        let qos = s.idle_after_minutes != d.idle_after_minutes
            || s.idle_compute_pct != d.idle_compute_pct
            || s.pause_on_battery != d.pause_on_battery
            || s.pause_on_high_thermal != d.pause_on_high_thermal
            || s.quiet_hours_enabled != d.quiet_hours_enabled
            || s.quiet_start_hour != d.quiet_start_hour
            || s.quiet_end_hour != d.quiet_end_hour;
        [
            ("Serving Mode", s.serving_mode != d.serving_mode),
            (
                "Instant Handoff",
                s.darkbloom_local_handoff != d.darkbloom_local_handoff,
            ),
            ("Schedule", !s.same_schedule(d)),
            ("Idle Unload", !s.same_unload(d)),
            ("Auto-Updates", s.auto_update != d.auto_update),
            ("Startup Preload", s.startup_preload != d.startup_preload),
            ("RAM Caps", ram),
            ("QoS", qos),
        ]
        .into_iter()
        .filter_map(|(l, c)| c.then_some(l))
        .collect()
    }
    fn slot(&mut self, ctrl: bool) -> &mut WorkAsyncSlot {
        if ctrl {
            &mut self.control
        } else {
            &mut self.probe
        }
    }
    pub fn cancel_in_flight(&mut self) -> u64 {
        self.active_validate_id = None;
        self.saving_settings_draft_rev = None;
        self.control.cancel();
        self.probe.cancel()
    }
    pub fn clear_pending_confirmations(&mut self) {
        self.pending_confirm = None;
    }
    pub fn clear_cached_telemetry(&mut self) {
        self.telemetry = DarkbloomTelemetry::default();
        self.active_operations.clear();
        self.active_qos_pause = None;
        self.qos_pause_sent = false;
        self.pending_op = None;
        self.daemon_settings = None;
        self.synced_settings_revision = None;
        self.pending_settings_sync_from_rev = None;
        self.settings_apply_conflict = None;
    }
    pub fn on_break_ui_enter(&mut self) {
        if self.saved_live_draft.is_none() {
            self.saved_live_draft = Some((
                self.settings.clone(),
                self.applied_settings.clone(),
                self.draft_revision,
            ));
        }
    }
    pub fn on_break_ui_exit(&mut self, locked: bool, dir: Option<&Path>) {
        if locked {
            self.saved_live_draft = None;
            return;
        }
        if let Some((draft, applied, rev)) = self.saved_live_draft.take() {
            (
                self.settings,
                self.applied_settings,
                self.draft_revision,
                self.settings_apply_conflict,
            ) = (draft, applied, rev, None);
        } else if let Some(dir) = dir {
            self.reset_draft_from_disk(DarkbloomUiSettings::load_readonly(dir));
        }
    }
    pub fn is_live_connected(&self) -> bool {
        self.stale_reason.is_none()
            && self.connection_error.is_none()
            && self.telemetry.status.as_ref().is_some_and(st_run)
    }
    pub fn detected_ram_cap_gb(&self) -> Option<u16> {
        let st = self.telemetry.status.as_ref();
        let even = |v: f64| ((v.floor().min(512.0) as u16) / 2 * 2).max(4);
        let pin = self
            .telemetry
            .pin_budget_gb
            .or_else(|| st.and_then(st_pin))
            .filter(|v| v.is_finite() && *v >= 4.0)
            .map(even);
        let sr = st.and_then(|s| {
            let d = obj(s, "daemon");
            jf(obj(d, "memory"), "totalGb").or_else(|| jf(obj(d, "machine"), "memoryGb"))
        });
        let hr = self
            .telemetry
            .hardware
            .as_ref()
            .and_then(|h| jf(obj(obj(h, "topology"), "memory"), "totalGb"));
        pin.or_else(|| {
            sr.or(hr)
                .filter(|v| v.is_finite() && *v >= 8.0)
                .map(|v| even(v * 0.75))
        })
        .map(|v| v.clamp(4, 512))
    }
    fn settings_ram_cap_gb(&self) -> u16 {
        self.detected_ram_cap_gb().unwrap_or(512)
    }
    pub fn max_ram_cap_gb(&self) -> u16 {
        self.detected_ram_cap_gb()
            .unwrap_or_else(|| 64u16.max(self.settings.idle_max_ram_gb).min(512))
    }
    pub fn on_posture_change(&mut self, s: &AppSession, down: bool, drift: bool) {
        self.cancel_in_flight();
        self.pending_confirm = None;
        if s.locked {
            self.saved_live_draft = None;
        }
        let had = self.had_previous_snapshot || self.telemetry.status.is_some();
        if !down && !drift {
            return;
        }
        self.clear_cached_telemetry();
        (
            self.connection_error,
            self.last_control_note,
            self.auto_refresh_done,
        ) = (None, None, down);
        self.stale_reason = had.then(|| {
            self.had_previous_snapshot = true;
            if !down {
                "Security posture changed — refreshing local service."
            } else if s.locked {
                "Session locked — cached telemetry cleared."
            } else if s.offline_session_enforced {
                "Offline Session active. Cloak cleared Darkbloom telemetry."
            } else if s.security_profile == SecurityProfile::LocalOnly {
                "Local only active. Cloak cleared Darkbloom telemetry."
            } else {
                "Anonymous only active — cached telemetry cleared; click Refresh."
            }
            .into()
        });
    }
    fn apply_outcome(&mut self, res: DarkbloomProbeOutcome) {
        let DarkbloomProbeOutcome {
            telemetry: mut tel,
            daemon_settings,
            active_operations,
            host_power,
            err,
            timestamp: ts,
            ..
        } = res;
        (
            self.auto_refresh_done,
            self.has_completed_probe,
            self.last_updated_label,
            self.host_power,
        ) = (true, true, Some(ts), host_power);
        if let Some((code, kind, det)) = err {
            self.clear_cached_telemetry();
            self.stale_reason =
                (!is_unavail(&kind)).then(|| format!("Loopback error ({kind}): {det}"));
            self.connection_error = Some((code, kind, det));
            return;
        }
        (
            self.connection_error,
            self.stale_reason,
            self.active_operations,
        ) = (None, None, active_operations);
        if tel.status.as_ref().is_some_and(st_run) {
            self.had_previous_snapshot = true;
        } else {
            self.pending_op = None;
        }
        tel.pin_budget_gb = tel
            .pin_budget_gb
            .or_else(|| tel.status.as_ref().and_then(st_pin));
        (self.telemetry, self.daemon_settings) = (tel, daemon_settings);
        if self.saving_settings_draft_rev.is_some() {
            return;
        }
        let Some(ds) = &self.daemon_settings else {
            (
                self.synced_settings_revision,
                self.pending_settings_sync_from_rev,
                self.settings_apply_conflict,
            ) = (None, None, None);
            return;
        };
        if let Some((rev, since)) = &self.pending_settings_sync_from_rev
            && ds.revision == *rev
            && since.elapsed() < Duration::from_secs(15)
        {
            return;
        }
        let advanced = self
            .pending_settings_sync_from_rev
            .take()
            .is_some_and(|(rev, _)| ds.revision != rev);
        let mut from_daemon = self.applied_settings.clone();
        ds.apply_to(&mut from_daemon, self.settings_ram_cap_gb());
        let matches_base = from_daemon.native_daemon_fields_eq(&self.applied_settings);
        self.settings_apply_conflict = if advanced && matches_base {
            None
        } else if !self.has_unsaved_changes() {
            self.settings = from_daemon.clone();
            self.applied_settings = from_daemon;
            None
        } else if self
            .settings
            .native_daemon_fields_eq(&self.applied_settings)
        {
            self.settings.copy_native_from(&from_daemon);
            self.applied_settings.copy_native_from(&from_daemon);
            None
        } else {
            match self.synced_settings_revision.as_deref() {
                Some(prev) if prev != ds.revision => Some(format!(
                    "Darkbloom settings changed outside Cloak (synced {}, live {}). Reload daemon settings before saving.",
                    Format::end_truncate(prev, 20),
                    Format::end_truncate(&ds.revision, 20)
                )),
                None if !matches_base => Some(format!(
                    "Live Darkbloom daemon settings (rev {}) differ from your local draft baseline. Reload daemon settings before saving.",
                    Format::end_truncate(&ds.revision, 20)
                )),
                _ => None,
            }
        };
        if self.settings_apply_conflict.is_none() {
            self.synced_settings_revision = Some(ds.revision.clone());
        }
    }
    pub fn empty_copy(
        &self,
        caps: &PlatformCapabilities,
        l: &DarkbloomLease,
    ) -> (&'static str, String) {
        if !is_apple_silicon_host(caps) {
            return (
                "Apple Silicon Mac required",
                "Darkbloom serving runs on Apple Silicon Macs.".into(),
            );
        }
        if self.probe.busy {
            return (
                "Checking local Darkbloom service",
                "Probing loopback 127.0.0.1.".into(),
            );
        }
        if !self.is_live_connected() {
            return (l.badge, l.detail.clone());
        }
        if let Some(e) = &self.telemetry.models_error {
            return ("Could not load Darkbloom models", e.clone());
        }
        (
            "No serving models reported",
            "Connected with 0 serving models for current RAM cap.".into(),
        )
    }
}

#[cfg(feature = "pack-p2p-serving")]
pub(crate) fn darkbloom_model_to_work_row(m: &DarkbloomModelEntry) -> WorkItemRow {
    let st = m.status(true);
    let facet = if m.in_autopilot_pool || m.pinned {
        "Autopilot"
    } else {
        pick(m.downloaded, "Downloaded", "All")
    };
    WorkItemRow {
        title: m.display_name.clone(),
        subtitle: m.sub(true, false),
        identifier: m.id.clone(),
        facet: facet.into(),
        status_label: st.into(),
        amount_micro_usd: m.chip_median_micro_usd_day,
        amount_display: m.earn(true),
        detail_notes: vec![
            ("Model ID".into(), m.id.clone()),
            ("Status".into(), st.into()),
            (
                "Autopilot".into(),
                m.pool().unwrap_or("Not enrolled").into(),
            ),
        ],
        ..WorkItemRow::base(WorkTabId::Darkbloom, m.id.clone())
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn preview_telemetry(mode: BreakUiMode, net_ok: bool, win_30d: bool) -> DarkbloomTelemetry {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        let code = match mode {
            BreakUiMode::Empty => 1,
            BreakUiMode::One => 2,
            BreakUiMode::Huge => 3,
            BreakUiMode::WorstCase => 4,
            BreakUiMode::Normal => return DarkbloomTelemetry::default(),
        };
        build_break_ui_preview(
            code,
            net_ok,
            win_30d,
            BreakUiHarness::WORST_NAME,
            BreakUiHarness::WORST_CJK_RTL,
        )
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        let _ = (mode, net_ok, win_30d);
        DarkbloomTelemetry::default()
    }
}

#[cfg(feature = "pack-p2p-serving")]
impl WorkWorkbenchView {
    fn exec_db_cmd(&mut self, cmd: DbCmd, w: &mut Window, cx: &mut Cx) {
        match cmd {
            DbCmd::Refresh(_, _) => self.refresh_darkbloom_state(cx),
            DbCmd::Tab(_, t) => {
                self.darkbloom.sub_tab = t;
                cx.notify();
            }
            DbCmd::ModelFilter(f) => {
                self.darkbloom.model_filter = f;
                cx.notify();
            }
            DbCmd::ActivityFilter(f) => {
                self.darkbloom.activity_filter = f;
                cx.notify();
            }
            DbCmd::InsightsWin(v) => {
                if self.darkbloom.insights_30d != v {
                    self.darkbloom.insights_30d = v;
                    if self.break_ui_mode(cx) == BreakUiMode::Normal {
                        self.refresh_darkbloom_state(cx);
                    } else {
                        cx.notify();
                    }
                }
            }
            DbCmd::Settings(_) => {
                let offline = self.session.read(cx).offline_session_enforced;
                self.open_global_settings(cloud_settings_anchor(offline), w, cx);
            }
            DbCmd::LocalModels(_) => {
                if let Some(ws) = self.workspace.upgrade() {
                    ws.update(cx, |ws, cx| {
                        ws.open_local_models_with_return(
                            "Work → Darkbloom",
                            "cloak://work/darkbloom",
                            w,
                            cx,
                        )
                    });
                }
            }
            DbCmd::Funds => {
                if let Some(ws) = self.workspace.upgrade() {
                    ws.update(cx, |ws, cx| {
                        ws.select_sphere(CloakSphere::PrivateFunds, w, cx)
                    });
                }
            }
            DbCmd::OpenAntseed => self.select_tab(WorkTabId::Antseed, w, cx),
            DbCmd::OpenTaskmarket => self.select_tab(WorkTabId::Taskmarket, w, cx),
            DbCmd::Mode(m) => self.select_darkbloom_serving_mode(m, cx),
            DbCmd::Confirm(_) => self.confirm_darkbloom_action(cx),
            DbCmd::Cancel => {
                self.darkbloom.pending_confirm = None;
                cx.notify();
            }
            DbCmd::Ap(op) => self.run_darkbloom_autopilot(op, cx),
            DbCmd::Pin(_, id, p) => {
                self.run_darkbloom_autopilot(if p { ApOp::Unpin(id) } else { ApOp::Pin(id) }, cx)
            }
            DbCmd::Validate(_, id, _) => self.run_darkbloom_switch_model(id, true, cx),
            DbCmd::Switch(_, id, nm) => self.request_darkbloom_switch_model(id, nm, cx),
            DbCmd::DownloadModel(_, id) => self.run_darkbloom_control_action(
                "Download Model",
                json!({ "action": "download", "model": id }),
                true,
                cx,
            ),
            DbCmd::RemoveModel(_, id, nm) => {
                self.darkbloom.pending_confirm = None;
                if self
                    .unlocked_snapshot("Unlock Cloak before removing models.", cx)
                    .is_some()
                {
                    self.arm_confirm(DarkbloomConfirm::RemoveModel { id, name: nm }, cx);
                }
            }
            DbCmd::CancelOp(_, op_id) => self.run_darkbloom_control_action(
                "Cancel Operation",
                json!({ "action": "cancel", "operation": op_id }),
                false,
                cx,
            ),
            DbCmd::InstallVerified(_) => self.request_darkbloom_install_verified(cx),
            DbCmd::EnsureDaemon(_) => self.run_darkbloom_ensure_daemon(cx),
            DbCmd::LinkAccount(_) => self.run_darkbloom_control_action(
                "Link Account",
                json!({ "action": "link" }),
                true,
                cx,
            ),
            DbCmd::AccountSignIn(_) => self.run_darkbloom_control_action(
                "Dashboard Sign-In",
                json!({ "action": "account-signin" }),
                true,
                cx,
            ),
            DbCmd::EnableAutopilot => self.run_darkbloom_enable_autopilot(cx),
            DbCmd::OpenDynamicUrl(_, url) => {
                if !url.starts_with("https://") {
                    return self.fail("Blocked non-HTTPS verification URL.", cx);
                }
                self.request_darkbloom_url(
                    &url.clone(),
                    DarkbloomConfirm::DynamicExternalUrl(url),
                    cx,
                );
            }
            DbCmd::Docs(_) => {
                self.request_darkbloom_url(DOCS_URL, DarkbloomConfirm::ExternalUrl(DOCS_URL), cx)
            }
            DbCmd::Console => self.request_darkbloom_url(
                CONSOLE_URL,
                DarkbloomConfirm::ExternalUrl(CONSOLE_URL),
                cx,
            ),
            DbCmd::Copy(tag, val) => {
                let msg = pick(
                    tag == 2,
                    format!("Copied loopback endpoint: {val}"),
                    format!("Copied {val} to clipboard."),
                );
                cx.write_to_clipboard(ClipboardItem::new_string(val));
                self.darkbloom.pending_confirm = None;
                self.succeed(msg, cx);
            }
            DbCmd::Day(d) => {
                self.mutate_db("Updated Serving Schedule days.", |s| s.toggle_day(d), cx)
            }
            DbCmd::Hour(q, st, d) => self.mutate_db(
                pick(q, "Updated Quiet Hours.", "Updated Serving Window."),
                |s| s.step_hour(q, st, d),
                cx,
            ),
            DbCmd::Ram(iu, d) => {
                let cap = self.darkbloom.max_ram_cap_gb();
                self.mutate_db_fn(move |s| s.step_ram(iu, d, cap), cx);
            }
            DbCmd::ToggleBool(code) => self.mutate_db_fn(
                move |s| {
                    let (t, on) = apply_bool_switch(s, code);
                    format!("{t} turned {} in the draft.", if on { "on" } else { "off" })
                },
                cx,
            ),
            DbCmd::SetUnloadMins(v) => self.mutate_db(
                format!("Idle Unload Timeout set to {v} min."),
                |c| {
                    c.idle_unload_enabled = true;
                    c.idle_unload_minutes = v;
                },
                cx,
            ),
            DbCmd::SetIdleCompute(v) => self.mutate_db(
                format!("Idle Compute Cap set to {v}%."),
                |c| c.idle_compute_pct = v,
                cx,
            ),
            DbCmd::SetIdleAfter(v) => self.mutate_db(
                format!("Idle After set to {v}m."),
                |c| c.idle_after_minutes = v,
                cx,
            ),
            DbCmd::Reset => {
                self.darkbloom.pending_confirm = None;
                self.mutate_db(
                    "Reset Darkbloom draft controls & limits to defaults.",
                    |s| *s = Default::default(),
                    cx,
                );
            }
            DbCmd::DiscardDraft(_) => self.discard_darkbloom_draft(cx),
            DbCmd::SaveToDaemon(_, _) => self.save_darkbloom_settings_to_daemon(cx),
            DbCmd::SaveLocalOnly => self.save_darkbloom_settings_locally(cx),
        }
    }

    pub(crate) fn detect_fg_preemption(&self) -> Option<(&'static str, String)> {
        let (ws, routes) = (
            self.service.workspace_agent_snapshot(),
            self.service.workspace_route_catalog(),
        );
        if let Some(t) = &ws.active_thread
            && t.run_state.is_active()
            && !t.locked_route.as_ref().is_some_and(|r| r.is_cloud)
            && !routes
                .iter()
                .any(|r| r.route_id == t.selected_route_id && r.is_cloud)
        {
            return Some((
                "Foreground Local Chat",
                format!("{} ({})", t.selected_model, t.run_state.label()),
            ));
        }
        if let Some(m) = ws.local_models.iter().find(|m| m.running) {
            return Some((
                "Local AI Runtime",
                format!(
                    "{} resident ({})",
                    m.display_name,
                    pick(
                        m.total_bytes > 0,
                        Format::bytes(m.total_bytes),
                        "active".into()
                    )
                ),
            ));
        }
        if let Some(p) = self.service.active_prover_lease() {
            return Some((
                "MemoryGovernor Prover Lease",
                format!(
                    "Prover {} (#{}{})",
                    p.job_id,
                    p.lease_id,
                    pick(p.stop_pending, ", draining", "")
                ),
            ));
        }
        Some((
            "Local → Models Benchmark",
            self.darkbloom.active_local_benchmark.clone()?,
        ))
    }

    pub(crate) fn live_darkbloom_lease_state(&self) -> DarkbloomLease {
        let (pre, db) = (self.detect_fg_preemption(), &self.darkbloom);
        evaluate_darkbloom_lease(
            db.telemetry.status.as_ref(),
            db.connection_error.as_ref(),
            db.stale_reason.as_deref(),
            db.had_previous_snapshot,
            pre.as_ref(),
        )
    }

    fn db_host_visible(&self) -> bool {
        self.is_visible
            && self.active_tab == WorkTabId::Darkbloom
            && is_apple_silicon_host(&self.service.platform_capabilities())
    }

    pub(crate) fn maybe_auto_refresh_darkbloom(&mut self, s: &AppSession, cx: &mut Cx) {
        if self.db_host_visible()
            && self.break_ui_mode(cx) == BreakUiMode::Normal
            && !s.locked
            && self.is_network_allowed(s)
            && !self.darkbloom.auto_refresh_done
            && !self.darkbloom.probe.busy
        {
            self.refresh_darkbloom_state(cx);
        }
    }
    pub(crate) fn maybe_auto_refresh_darkbloom_from_session(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        self.maybe_auto_refresh_darkbloom(&s, cx);
    }

    fn can_switch(&self, id: &str) -> Result<(), String> {
        match self
            .darkbloom
            .telemetry
            .models
            .iter()
            .find(|m| m.id == id)
            .filter(|m| m.downloaded)
        {
            None => Err(format!("Model '{id}' is not downloaded on this Mac.")),
            Some(m) if m.serving => Err(format!("Model '{id}' is already serving.")),
            Some(m) if !m.eligible => Err(format!("Model '{id}' exceeds the current RAM limit.")),
            Some(_) => Ok(()),
        }
    }
    fn arm_confirm(&mut self, c: DarkbloomConfirm, cx: &mut Cx) {
        self.darkbloom.pending_confirm = Some(c);
        self.notices.error = None;
        cx.notify();
    }
    fn db_ready(
        &mut self,
        msg: &str,
        cx: &mut Cx,
    ) -> Option<(ServiceSnapshot, PathBuf, PathBuf, DomainMcpCallContext)> {
        if !self.db_host_visible() {
            return None;
        }
        let snap = self.unlocked_snapshot(msg, cx)?;
        let Some(data) = self.data_dir() else {
            self.fail("Profile data directory is unavailable.", cx);
            return None;
        };
        let home = self.user_home_dir(&data);
        let ctx = self.darkbloom_mcp_ctx(&AppSession::from_snapshot(&snap));
        Some((snap, data, home, ctx))
    }
    fn db_can_send(&self, snap: &ServiceSnapshot, cancel: &Arc<AtomicBool>) -> CanSend {
        let (service, cap, flag) = (
            self.service.clone(),
            WorkPosture::from_snapshot(snap),
            Arc::clone(cancel),
        );
        Arc::new(move || {
            if !service
                .snapshot()
                .is_ok_and(|l| WorkPosture::from_snapshot(&l).same_network_posture(cap))
            {
                flag.store(true, Ordering::Release);
            }
            !flag.load(Ordering::Acquire)
        })
    }
    fn spawn_db_slot<R: Send + 'static>(
        &mut self,
        ctrl: bool,
        snap: &ServiceSnapshot,
        cancel: Arc<AtomicBool>,
        work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, Option<R>, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if ctrl {
            (
                self.darkbloom.active_validate_id,
                self.darkbloom.saving_settings_draft_rev,
            ) = (None, None);
        }
        let (g, cap) = (
            self.darkbloom.slot(ctrl).cancel(),
            WorkPosture::from_snapshot(snap),
        );
        let join = self.service.runtime_bridge().handle().spawn_blocking(work);
        let abort = join.abort_handle();
        let slot = self.darkbloom.slot(ctrl);
        slot.busy = true;
        slot.abort.arm(move || {
            cancel.store(true, Ordering::Release);
            abort.abort();
        });
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let out = join.await.ok();
            let _ = weak.update(cx, |this, cx| {
                let slot = this.darkbloom.slot(ctrl);
                if slot.gen_id != g {
                    return;
                }
                slot.finish();
                if ctrl {
                    (
                        this.darkbloom.active_validate_id,
                        this.darkbloom.saving_settings_draft_rev,
                    ) = (None, None);
                }
                let live = this
                    .service
                    .snapshot()
                    .ok()
                    .is_some_and(|l| WorkPosture::from_snapshot(&l).same_network_posture(cap));
                if !(this.is_visible
                    && this.active_tab == WorkTabId::Darkbloom
                    && this.break_ui_mode(cx) == BreakUiMode::Normal
                    && live)
                {
                    return cx.notify();
                }
                done(this, out, cx);
            });
        }));
        cx.notify();
    }

    pub(crate) fn refresh_darkbloom_state(&mut self, cx: &mut Cx) {
        if !self.db_host_visible() || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        self.darkbloom.pending_confirm = None;
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        if snap.locked {
            self.live_dots.clear();
            self.darkbloom.cancel_in_flight();
            self.darkbloom.clear_cached_telemetry();
            self.darkbloom.stale_reason = Some("Session locked — unlock Cloak first.".into());
            self.sync_tab_rows(WorkTabId::Darkbloom, cx);
            return self.fail(
                "Unlock Cloak before inspecting local Darkbloom service.",
                cx,
            );
        }
        let Some(data) = self.data_dir() else {
            return self.fail("Profile data directory is unavailable.", cx);
        };
        let (home, ctx) = (
            self.user_home_dir(&data),
            self.darkbloom_mcp_ctx(&AppSession::from_snapshot(&snap)),
        );
        self.darkbloom.auto_refresh_done = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let (cw, win, can_send) = (
            Arc::clone(&cancel),
            self.darkbloom.insights_30d,
            self.db_can_send(&snap, &cancel),
        );
        let pending_op = self.darkbloom.pending_op.clone();
        let probed_op_id = pending_op.as_ref().map(|(_, id)| id.clone());
        self.spawn_db_slot(
            false,
            &snap,
            cancel,
            move || {
                fetch_darkbloom_snapshot_blocking(
                    &home,
                    &ctx,
                    win,
                    &cw,
                    can_send.as_ref(),
                    pending_op.as_ref(),
                )
            },
            move |this, out, cx| {
                match out {
                    Some(mut o) => {
                        let res = o.op_result.take();
                        this.darkbloom.apply_outcome(o);
                        if let Some(res) = res
                            && this.darkbloom.pending_op.as_ref().map(|(_, id)| id)
                                == probed_op_id.as_ref()
                            && let Some((lbl, id)) = this.darkbloom.pending_op.take()
                        {
                            match res {
                                Ok(()) => this.db_success(
                                    &lbl,
                                    format!("{lbl} completed (action {id})."),
                                    false,
                                    cx,
                                ),
                                Err(err) => this.db_error(
                                    &format!("{lbl} Failed"),
                                    format!("Action {id}. {err}"),
                                    cx,
                                ),
                            }
                        }
                    }
                    None => {
                        this.darkbloom.clear_cached_telemetry();
                        this.darkbloom.stale_reason = Some("Loopback probe stopped.".into());
                    }
                }
                let lease = this.live_darkbloom_lease_state();
                this.live_dots.darkbloom_running = matches!(lease.kind, LeaseKind::Running(_));
                if this.darkbloom.is_live_connected() {
                    let fg = this.detect_fg_preemption();
                    if let Some(reason) = evaluate_active_qos_pause(
                        &this.darkbloom.applied_settings,
                        &this.darkbloom.host_power,
                        &this.darkbloom.telemetry,
                        fg.as_ref(),
                    ) {
                        this.darkbloom.active_qos_pause = Some(reason.clone());
                        if matches!(lease.kind, LeaseKind::Running(_))
                            && !this.darkbloom.qos_pause_sent
                            && !this.service.is_fixture_mode()
                            && let Some(dir) = this.data_dir()
                        {
                            this.darkbloom.qos_pause_sent = true;
                            let (home_dir, stop_all) = (this.user_home_dir(&dir), fg.is_some());
                            this.service
                                .runtime_bridge()
                                .handle()
                                .spawn_blocking(move || {
                                    teardown_darkbloom_for_posture_blocking(&home_dir, stop_all)
                                });
                            this.darkbloom.last_control_note = Some((
                                true,
                                "QoS Auto-Pause".into(),
                                format!("{reason} — sent pause to Darkbloom."),
                            ));
                        }
                    } else {
                        (
                            this.darkbloom.active_qos_pause,
                            this.darkbloom.qos_pause_sent,
                        ) = (None, false);
                    }
                }
                this.sync_tab_rows(WorkTabId::Darkbloom, cx);
                cx.notify();
            },
            cx,
        );
    }

    fn spawn_db_ctrl<R: Send + 'static>(
        &mut self,
        snap: &ServiceSnapshot,
        head: &'static str,
        work: impl FnOnce(Arc<AtomicBool>, CanSend) -> Result<R, String> + Send + 'static,
        on_ok: impl FnOnce(&mut Self, R, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (cw, can_send) = (Arc::clone(&cancel), self.db_can_send(snap, &cancel));
        self.spawn_db_slot(
            true,
            snap,
            cancel,
            move || work(cw, can_send),
            move |this, res, cx| match res {
                Some(Ok(v)) => on_ok(this, v, cx),
                Some(Err(err)) => this.db_error(&format!("{head} Failed"), err, cx),
                None => this.db_stopped(head, cx),
            },
            cx,
        );
    }
    fn dispatch_db_mcp(
        &mut self,
        snap: &ServiceSnapshot,
        (head, tool, refresh): (&'static str, &'static str, bool),
        (home, ctx, args): (PathBuf, DomainMcpCallContext, Value),
        fmt_ok: impl FnOnce(Value, &str) -> String + 'static,
        cx: &mut Cx,
    ) {
        self.spawn_db_ctrl(
            snap,
            head,
            move |_, can_send| {
                dispatch_darkbloom_mcp_tool_with_action_check(
                    &home,
                    tool,
                    &args,
                    &ctx,
                    can_send.as_ref(),
                )
                .map_err(redacted_error)
            },
            move |view, v, cx| {
                let ack = obj(&v, "ack");
                let aid = js(ack, "id").unwrap_or_else(|| text_or(&v, "actionId", "accepted"));
                if refresh {
                    match action_state(ack, "", head) {
                        Ok(st) => {
                            view.darkbloom.pending_op =
                                (!action_succeeded(&st)).then(|| (head.into(), aid.clone()))
                        }
                        Err((_, err)) => return view.db_error(&format!("{head} Failed"), err, cx),
                    }
                }
                view.db_success(head, fmt_ok(v, &aid), refresh, cx);
            },
            cx,
        );
    }
    fn db_success(&mut self, title: &str, message: String, refresh: bool, cx: &mut Cx) {
        self.darkbloom.last_control_note = Some((true, title.into(), message.clone()));
        self.succeed(message, cx);
        if refresh {
            self.refresh_darkbloom_state(cx);
        }
    }
    fn db_error(&mut self, title: &str, error: String, cx: &mut Cx) {
        self.darkbloom.last_control_note = Some((false, title.into(), error.clone()));
        self.fail(error, cx);
    }
    fn db_stopped(&mut self, title: &str, cx: &mut Cx) {
        self.darkbloom.last_control_note = Some((false, title.into(), "Stopped.".into()));
        cx.notify();
    }
    fn mutate_db(
        &mut self,
        msg: impl Into<String>,
        f: impl FnOnce(&mut DarkbloomUiSettings),
        cx: &mut Cx,
    ) {
        let m = msg.into();
        self.mutate_db_fn(
            move |s| {
                f(s);
                m
            },
            cx,
        );
    }
    fn mutate_db_fn(&mut self, f: impl FnOnce(&mut DarkbloomUiSettings) -> String, cx: &mut Cx) {
        if self
            .unlocked_snapshot("Unlock Cloak before changing Darkbloom controls.", cx)
            .is_none()
        {
            return;
        }
        let mut next = self.darkbloom.settings.clone();
        let msg = f(&mut next);
        self.darkbloom.settings = next.sanitized(self.darkbloom.settings_ram_cap_gb());
        self.darkbloom.draft_revision = self.darkbloom.draft_revision.saturating_add(1);
        let note = if self.break_ui_mode(cx) != BreakUiMode::Normal {
            format!("{msg} BreakUI preview draft (not saved).")
        } else if self.darkbloom.has_unsaved_changes() {
            format!("{msg} Unsaved draft.")
        } else {
            format!("{msg} Draft matches saved settings.")
        };
        self.succeed(note, cx);
    }
    fn discard_darkbloom_draft(&mut self, cx: &mut Cx) {
        if self
            .unlocked_snapshot(
                "Unlock Cloak before discarding Darkbloom draft changes.",
                cx,
            )
            .is_none()
        {
            return;
        }
        self.darkbloom.pending_confirm = None;
        let mut s = self.darkbloom.applied_settings.clone();
        self.darkbloom.merge_daemon_settings(&mut s);
        self.darkbloom.replace_draft(s);
        self.succeed(
            "Discarded unsaved Darkbloom edits and synced with current settings.",
            cx,
        );
    }
    fn save_darkbloom_settings_locally(&mut self, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        if !self.db_host_visible() || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let Some(snap) = self.unlocked_snapshot(SAVE_LOCKED, cx) else {
            return;
        };
        if self.darkbloom.needs_cloud_for_save(&snap) {
            return self.fail(EARN_REQUIRES_CLOUD, cx);
        }
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile data directory is unavailable.", cx);
        };
        let (base, draft, cap, pending) = (
            &self.darkbloom.applied_settings,
            &self.darkbloom.settings,
            self.darkbloom.settings_ram_cap_gb(),
            self.darkbloom.pending_settings_sync_from_rev.is_some(),
        );
        match DarkbloomUiSettings::save_field_scoped_merge_with_daemon(
            &dir,
            base,
            draft,
            self.darkbloom.daemon_settings.as_ref().filter(|_| !pending),
            pending,
            cap,
        ) {
            Ok(merged) => {
                let sub = self.darkbloom.pending_settings_sync_from_rev.take();
                self.darkbloom.replace_draft(merged);
                self.darkbloom.pending_settings_sync_from_rev = sub;
                self.db_success(
                    "Settings Saved Locally",
                    "Saved on this Mac. Darkbloom settings are unchanged.".into(),
                    false,
                    cx,
                );
            }
            Err(e) => self.fail(e, cx),
        }
    }
    fn save_darkbloom_settings_to_daemon(&mut self, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let Some((snap, data, home, ctx)) = self.db_ready(SAVE_LOCKED, cx) else {
            return;
        };
        if !self.darkbloom.is_live_connected() {
            return self.fail(
                "Connect to your local Darkbloom daemon on 127.0.0.1 before applying settings.",
                cx,
            );
        }
        if let Some(c) = &self.darkbloom.settings_apply_conflict {
            return self.fail(c.clone(), cx);
        }
        if self.darkbloom.needs_cloud_for_save(&snap) {
            return self.fail(EARN_REQUIRES_CLOUD, cx);
        }
        let db = &self.darkbloom;
        if db.settings.native_daemon_fields_eq(&db.applied_settings) {
            return self.save_darkbloom_settings_locally(cx);
        }
        let rev = db.draft_revision;
        let cancel = Arc::new(AtomicBool::new(false));
        let req = SettingsApplyRequest {
            dir: data,
            home,
            ctx,
            base: db.applied_settings.clone(),
            draft: db.settings.clone(),
            expected_rev: db.synced_settings_revision.clone(),
            known_name: db.daemon_settings.as_ref().and_then(|s| s.name.clone()),
            max_cap_gb: db.settings_ram_cap_gb(),
            cancel: Arc::clone(&cancel),
            can_send: self.db_can_send(&snap, &cancel),
        };
        self.spawn_db_slot(true, &snap, cancel, move || apply_darkbloom_settings_blocking(req), move |this, res, cx| {
            use SettingsApplyOutcome::{AppliedToDaemon, Conflict, SavedLocallyUnsupported};
            let db = &mut this.darkbloom;
            let (merged, t, m, rf) = match res {
                Some(Ok(AppliedToDaemon { merged, new_daemon_settings, action_id, pending, pending_revision })) => {
                    db.pending_settings_sync_from_rev = pending_revision.map(|r| (r, Instant::now()));
                    if let Some(s) = new_daemon_settings {
                        db.synced_settings_revision = Some(s.revision.clone());
                        db.daemon_settings = Some(s);
                    }
                    let a = Format::end_truncate(&action_id, 18);
                    let (t, m) = if pending {
                        (
                            "Submitted to Darkbloom",
                            format!(
                                "Submitted supported settings to Darkbloom (action {a}). Refresh to confirm."
                            ),
                        )
                    } else {
                        (
                            "Saved supported settings to Darkbloom",
                            format!(
                                "Action {a}. Serving mode, handoff, limits and pauses stay local to Cloak."
                            ),
                        )
                    };
                    (merged, t, m, true)
                }
                Some(Ok(SavedLocallyUnsupported { merged })) => {
                    db.pending_settings_sync_from_rev = None;
                    (
                        merged,
                        "Settings Saved Locally",
                        UNSUPPORTED_APPLY_MSG.into(),
                        false,
                    )
                }
                Some(Ok(Conflict {
                    detail,
                    live_daemon_settings,
                })) => {
                    db.daemon_settings = Some(live_daemon_settings);
                    db.settings_apply_conflict = Some(detail.clone());
                    return this.db_error("Settings Revision Conflict", detail, cx);
                }
                Some(Err(e)) => return this.db_error("Save to Darkbloom Failed", e, cx),
                None => return this.db_stopped("Save to Darkbloom", cx),
            };
            db.settings_apply_conflict = None;
            if db.draft_revision == rev { db.settings = merged.clone(); }
            db.applied_settings = merged;
            this.db_success(t, m, rf, cx);
        }, cx);
        self.darkbloom.saving_settings_draft_rev = Some(rev);
    }
    fn select_darkbloom_serving_mode(&mut self, target: DarkbloomServingMode, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let Some(snap) = self.unlocked_snapshot("Unlock Cloak before changing Serving Mode.", cx)
        else {
            return;
        };
        if target == DarkbloomServingMode::Earn && !cloud_on(&snap) {
            return self.fail(EARN_REQUIRES_CLOUD, cx);
        }
        if self.darkbloom.settings.serving_mode == target
            && self.darkbloom.applied_settings.serving_mode == target
        {
            return cx.notify();
        }
        if target == DarkbloomServingMode::Earn {
            return self.arm_confirm(DarkbloomConfirm::EarnMode, cx);
        }
        self.apply_darkbloom_serving_mode_live(target, cx);
    }
    fn apply_darkbloom_serving_mode_live(&mut self, target: DarkbloomServingMode, cx: &mut Cx) {
        self.mutate_db(
            format!("Serving Mode set to {}.", target.label()),
            |s| s.serving_mode = target,
            cx,
        );
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        if let Some(dir) = self.data_dir() {
            let (cap, base) = (
                self.darkbloom.settings_ram_cap_gb(),
                self.darkbloom.applied_settings.clone(),
            );
            let mut next = base.clone();
            next.serving_mode = target;
            if let Ok(m) = DarkbloomUiSettings::save_field_scoped_merge(&dir, &base, &next, cap) {
                self.darkbloom.applied_settings.serving_mode = m.serving_mode;
            }
        }
        if !self.darkbloom.is_live_connected() {
            return;
        }
        let ap = self
            .darkbloom
            .telemetry
            .status
            .as_ref()
            .map(|st| obj(obj(st, "daemon"), "autopilot"));
        let (en, paused) = (
            ap.is_some_and(|a| jb(a, "enabled")),
            ap.is_some_and(|a| jb(a, "paused")),
        );
        match target {
            DarkbloomServingMode::Off => {
                let Some((snap, _, home, ctx)) =
                    self.db_ready("Unlock Cloak before stopping Darkbloom.", cx)
                else {
                    return;
                };
                self.spawn_db_ctrl(
                    &snap,
                    "Stop Serving",
                    move |cw, cs| {
                        let _ = send_darkbloom_control_action_blocking(
                            &home,
                            &ctx,
                            json!({ "action": "autopilot_pause" }),
                            "Pause Autopilot",
                            &cw,
                            cs.as_ref(),
                        );
                        send_darkbloom_control_action_blocking(
                            &home,
                            &ctx,
                            json!({ "action": "stop" }),
                            "Stop Serving",
                            &cw,
                            cs.as_ref(),
                        )
                    },
                    |t, (aid, _, _), cx| {
                        t.db_success(
                            "Serving Stopped",
                            format!("Paused Autopilot and stopped serving (action {aid})."),
                            true,
                            cx,
                        )
                    },
                    cx,
                );
            }
            DarkbloomServingMode::Local if en && !paused => {
                self.run_darkbloom_autopilot(ApOp::Pause, cx)
            }
            DarkbloomServingMode::Local => {
                let ms = &self.darkbloom.telemetry.models;
                if !ms.iter().any(|m| m.serving)
                    && let Some(id) = ms
                        .iter()
                        .find(|m| m.downloaded && m.eligible)
                        .map(|m| m.id.clone())
                {
                    self.run_darkbloom_switch_model(id, false, cx);
                }
            }
            DarkbloomServingMode::Earn if en && paused => {
                self.run_darkbloom_autopilot(ApOp::Resume, cx)
            }
            DarkbloomServingMode::Earn if !en => self.run_darkbloom_enable_autopilot(cx),
            DarkbloomServingMode::Earn => {}
        }
    }
    fn run_darkbloom_control_action(
        &mut self,
        head: &'static str,
        payload: Value,
        needs_cloud: bool,
        cx: &mut Cx,
    ) {
        self.darkbloom.pending_confirm = None;
        let Some((snap, _, home, ctx)) =
            self.db_ready("Unlock Cloak before running Darkbloom actions.", cx)
        else {
            return;
        };
        if needs_cloud && !cloud_on(&snap) {
            return self.fail(
                format!("{head} requires Cloud allowed with Offline Session off."),
                cx,
            );
        }
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.succeed(format!("BreakUI preview: {head} simulated."), cx);
        }
        self.spawn_db_ctrl(
            &snap,
            head,
            move |cw, cs| {
                send_darkbloom_control_action_blocking(&home, &ctx, payload, head, &cw, cs.as_ref())
            },
            move |t, (aid, st, vu), cx| {
                if !action_succeeded(&st) {
                    t.darkbloom.pending_op = Some((head.into(), aid.clone()));
                }
                t.db_success(
                    head,
                    format!(
                        "{head} submitted (action {aid}).{}",
                        vu.map(|u| format!(" Verification link ready: {u}"))
                            .unwrap_or_default()
                    ),
                    true,
                    cx,
                );
            },
            cx,
        );
    }
    fn run_darkbloom_enable_autopilot(&mut self, cx: &mut Cx) {
        let elig: Vec<String> = self
            .darkbloom
            .telemetry
            .models
            .iter()
            .filter(|m| m.eligible && m.network)
            .map(|m| m.id.clone())
            .collect();
        if elig.is_empty() {
            return self.fail(
                "No eligible network models fit Darkbloom's memory budget yet.",
                cx,
            );
        }
        let dl: Vec<String> = self
            .darkbloom
            .telemetry
            .models
            .iter()
            .filter(|m| m.downloaded && m.eligible && m.network)
            .map(|m| m.id.clone())
            .collect();
        let dls: Vec<String> = if dl.is_empty() {
            elig.iter().take(1).cloned().collect()
        } else {
            Vec::new()
        };
        self.run_darkbloom_control_action(
            "Enable Autopilot",
            json!({
                "action": "autopilot",
                "models": elig,
                "pinned": dl,
                "downloads": dls,
                "endpoint": true,
            }),
            true,
            cx,
        );
    }
    fn request_darkbloom_install_verified(&mut self, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let Some(snap) = self.unlocked_snapshot("Unlock Cloak before installing Darkbloom.", cx)
        else {
            return;
        };
        if !cloud_on(&snap) {
            return self.fail(
                "Verified Darkbloom install requires Cloud allowed with Offline Session off.",
                cx,
            );
        }
        self.arm_confirm(DarkbloomConfirm::InstallVerified, cx);
    }
    fn run_darkbloom_install_verified(&mut self, cx: &mut Cx) {
        let Some((snap, _, home, _)) =
            self.db_ready("Unlock Cloak before installing Darkbloom.", cx)
        else {
            return;
        };
        if !cloud_on(&snap) {
            return self.fail(
                "Verified Darkbloom install requires Cloud allowed with Offline Session off.",
                cx,
            );
        }
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.succeed("BreakUI preview: Verified Darkbloom install gated.", cx);
        }
        let rt = self.service.runtime_bridge().handle();
        self.spawn_db_ctrl(
            &snap,
            "Verified Install",
            move |cw, cs| {
                Ok((
                    rt.block_on(install_verified_darkbloom(&home, &cw, cs.as_ref()))?,
                    ensure_darkbloom_daemon_blocking(&home).ok(),
                ))
            },
            |t, (v, n), cx| {
                t.db_success(
                    "Installed Verified Darkbloom",
                    format!(
                        "Verified Team SLDQ2GJ6TL release v{v} installed.{}",
                        n.map(|x| format!(" {x}")).unwrap_or_default()
                    ),
                    true,
                    cx,
                );
            },
            cx,
        );
    }
    fn run_darkbloom_ensure_daemon(&mut self, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let Some((snap, _, home, _)) = self.db_ready("Unlock Cloak before starting Darkbloom.", cx)
        else {
            return;
        };
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.succeed("BreakUI preview: Start & Connect Darkbloom gated.", cx);
        }
        self.spawn_db_ctrl(
            &snap,
            "Start Darkbloom",
            move |_, _| ensure_darkbloom_daemon_blocking(&home),
            |t, msg, cx| t.db_success("Darkbloom Connected", msg, true, cx),
            cx,
        );
    }
    fn request_darkbloom_switch_model(&mut self, id: String, name: String, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        if self.unlocked_snapshot(SWITCH_LOCKED, cx).is_none() {
            return;
        }
        if self.break_ui_mode(cx) == BreakUiMode::Normal
            && let Err(e) = self.can_switch(&id)
        {
            return self.fail(e, cx);
        }
        self.arm_confirm(DarkbloomConfirm::SwitchModel { id, name }, cx);
    }
    fn request_darkbloom_url(&mut self, url: &str, confirm: DarkbloomConfirm, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        self.darkbloom.pending_confirm = None;
        if s.locked {
            return self.fail("Unlock Cloak before opening external links.", cx);
        }
        if !session_links_allowed(&s) {
            return self.fail(
                format!(
                    "External links blocked under {}. Copy {url}.",
                    pick(s.offline_session_enforced, "Offline Session", "Local only")
                ),
                cx,
            );
        }
        self.arm_confirm(confirm, cx);
    }
    fn confirm_darkbloom_action(&mut self, cx: &mut Cx) {
        let Some(p) = self.darkbloom.pending_confirm.take() else {
            return;
        };
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        match p {
            DarkbloomConfirm::EarnMode => {
                if snap.locked || !cloud_on(&snap) {
                    self.fail("Blocked: privacy posture or lock state changed.", cx)
                } else {
                    self.apply_darkbloom_serving_mode_live(DarkbloomServingMode::Earn, cx)
                }
            }
            DarkbloomConfirm::SwitchModel { id, .. } => {
                if snap.locked {
                    self.fail(SWITCH_LOCKED, cx)
                } else if self.break_ui_mode(cx) != BreakUiMode::Normal {
                    self.succeed(
                        format!("BreakUI preview: Switch Model confirmed for {id}."),
                        cx,
                    )
                } else {
                    self.run_darkbloom_switch_model(id, false, cx)
                }
            }
            DarkbloomConfirm::RemoveModel { id, .. } => {
                if snap.locked {
                    self.fail("Unlock Cloak before removing models.", cx)
                } else {
                    self.run_darkbloom_control_action(
                        "Remove Model",
                        json!({ "action": "remove", "model": id }),
                        false,
                        cx,
                    )
                }
            }
            DarkbloomConfirm::InstallVerified => {
                if snap.locked || !cloud_on(&snap) {
                    self.fail("Blocked: privacy posture or lock state changed.", cx)
                } else {
                    self.run_darkbloom_install_verified(cx)
                }
            }
            DarkbloomConfirm::ExternalUrl(u) => {
                if !session_links_allowed(&AppSession::from_snapshot(&snap)) {
                    self.fail("Blocked: privacy posture changed before opening link.", cx)
                } else {
                    if !cfg!(test) && !self.service.is_fixture_mode() {
                        cx.open_url(u);
                    }
                    self.succeed(format!("Opened external link: {u}"), cx)
                }
            }
            DarkbloomConfirm::DynamicExternalUrl(u) => {
                if !u.starts_with("https://")
                    || !session_links_allowed(&AppSession::from_snapshot(&snap))
                {
                    self.fail("Blocked: privacy posture changed before opening link.", cx)
                } else {
                    if !cfg!(test) && !self.service.is_fixture_mode() {
                        cx.open_url(&u);
                    }
                    self.succeed(format!("Opened verification link: {u}"), cx)
                }
            }
        }
    }
    fn run_darkbloom_switch_model(&mut self, id: String, dry: bool, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let Some((snap, _, home, ctx)) =
            self.db_ready("Unlock Cloak before switching or validating models.", cx)
        else {
            return;
        };
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.succeed(
                format!(
                    "BreakUI preview: {} simulated for {id}.",
                    pick(dry, "dry-run", "live switch")
                ),
                cx,
            );
        }
        if !dry && let Err(e) = self.can_switch(&id) {
            return self.fail(e, cx);
        }
        let val_id = dry.then(|| id.clone());
        self.dispatch_db_mcp(
            &snap,
            (
                pick(dry, "Validate (Dry-Run)", "Live Model Switch"),
                "cloak_darkbloom_switch_model",
                !dry,
            ),
            (home, ctx, json!({ "model": id, "dryRun": dry })),
            move |v, aid| {
                if dry {
                    format!(
                        "Dry-run validated for {id}: {} (zero daemon mutation).",
                        pick(jb(&v, "downloaded"), "downloaded & ready", "not downloaded")
                    )
                } else {
                    format!("Model switch submitted for {id} (action {aid}). Refresh to confirm.")
                }
            },
            cx,
        );
        self.darkbloom.active_validate_id = val_id;
    }
    fn run_darkbloom_autopilot(&mut self, op: ApOp, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let Some((snap, _, home, ctx)) =
            self.db_ready("Unlock Cloak before controlling Model Autopilot.", cx)
        else {
            return;
        };
        let (wire, lbl, _) = op.wire();
        let mode = self.break_ui_mode(cx);
        let dl = match &op {
            ApOp::Pin(id) | ApOp::Unpin(id) => {
                let prev = (mode != BreakUiMode::Normal)
                    .then(|| preview_telemetry(mode, cloud_on(&snap), self.darkbloom.insights_30d));
                prev.as_ref()
                    .unwrap_or(&self.darkbloom.telemetry)
                    .models
                    .iter()
                    .any(|m| m.id == *id && m.downloaded)
            }
            _ => true,
        };
        if op.needs_net(dl) && !cloud_on(&snap) {
            return self.fail(
                format!("Autopilot '{lbl}' requires Cloud allowed with Offline Session off."),
                cx,
            );
        }
        if mode != BreakUiMode::Normal {
            return self.succeed(format!("BreakUI preview: Autopilot '{lbl}' gated."), cx);
        }
        if self
            .darkbloom
            .telemetry
            .status
            .as_ref()
            .and_then(st_pair)
            .is_some()
        {
            return self.fail("Autopilot paused while two-Mac cluster mode is active.", cx);
        }
        let args = match &op {
            ApOp::Pin(id) | ApOp::Unpin(id) => json!({ "action": wire, "models": [id] }),
            _ => json!({ "action": wire }),
        };
        self.dispatch_db_mcp(
            &snap,
            ("Model Autopilot", "cloak_darkbloom_autopilot", true),
            (home, ctx, args),
            move |_, aid| {
                format!("Autopilot '{lbl}' submitted (action {aid}). Refresh to confirm.")
            },
            cx,
        );
    }

    pub(crate) fn render_darkbloom_panel(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let caps = self.service.platform_capabilities();
        let (net_ok, links_ok, mode) = (
            self.is_network_allowed(s),
            session_links_allowed(s),
            self.break_ui_mode(cx),
        );
        let norm = mode == BreakUiMode::Normal;
        let prev = (!norm).then(|| preview_telemetry(mode, net_ok, self.darkbloom.insights_30d));
        let empty = DarkbloomTelemetry::default();
        let tel = prev.as_ref().unwrap_or(pick(
            !norm
                || (self.darkbloom.stale_reason.is_none()
                    && self.darkbloom.connection_error.is_none()),
            &self.darkbloom.telemetry,
            &empty,
        ));
        let lease = if !norm {
            evaluate_darkbloom_lease(
                tel.status.as_ref(),
                None,
                None,
                false,
                self.detect_fg_preemption().as_ref(),
            )
        } else {
            self.live_darkbloom_lease_state()
        };
        let dirty = self.darkbloom.dirty_field_labels();
        let inp = DarkbloomViewInput {
            locked: s.locked,
            offline: s.offline_session_enforced,
            local_only: s.security_profile == SecurityProfile::LocalOnly,
            net_ok,
            links_ok,
            is_normal: norm,
            is_dev_channel: is_dev_channel(self.service.is_fixture_mode()),
            probe_busy: self.darkbloom.probe.busy,
            control_busy: self.darkbloom.control.busy,
            is_live_connected: self.darkbloom.is_live_connected(),
            has_unsaved: self.darkbloom.has_unsaved_changes(),
            dirty_fields: &dirty,
            sub_tab: self.darkbloom.sub_tab,
            model_filter: self.darkbloom.model_filter,
            activity_filter: self.darkbloom.activity_filter,
            insights_30d: self.darkbloom.insights_30d,
            settings: &self.darkbloom.settings,
            max_ram_cap_gb: self.darkbloom.max_ram_cap_gb(),
            synced_rev: self.darkbloom.synced_settings_revision.as_deref(),
            conflict: self.darkbloom.settings_apply_conflict.as_deref(),
            pending_sync: self.darkbloom.pending_settings_sync_from_rev.is_some(),
            pending_confirm: self.darkbloom.pending_confirm.as_ref(),
            last_control_note: self.darkbloom.last_control_note.as_ref(),
            active_validate_id: self.darkbloom.active_validate_id.as_deref(),
            active_qos_pause: self.darkbloom.active_qos_pause.as_deref(),
            active_operations: &self.darkbloom.active_operations,
            tel,
            lease: &lease,
        };
        let heading = |title: &str, detail: String, cx: &App| {
            h_flex()
                .items_center()
                .gap_2()
                .child(BrandMark::logo(
                    BrandLogo::Darkbloom,
                    18.0,
                    cx.theme().is_dark(),
                ))
                .child(UiSurface::section_header(title, Some(detail.into()), cx))
        };
        if !is_apple_silicon_host(&caps) {
            let blocks = inp.build_non_host_blocks(caps.os, caps.arch);
            return UiSurface::col()
                .child(heading(
                    "Darkbloom Idle Earn",
                    "Apple Silicon Mac only".into(),
                    cx,
                ))
                .child(render_view_blocks(blocks, Self::exec_db_cmd, cx))
                .into_any_element();
        }
        let busy = self.darkbloom.probe.busy;
        let (lbl, tone) = pick(
            norm && busy && lease.kind == LeaseKind::Unavailable(0),
            ("Checking local service…", T::InfoBlue),
            (lease.badge, to_tone(lease.tone)),
        );
        let sub = match (busy, &self.darkbloom.last_updated_label) {
            (true, _) => "Checking local Darkbloom loopback control service…".into(),
            (false, Some(ts)) => format!("Loopback 127.0.0.1 · Checked {ts} · Monitor + Controls"),
            (false, None) => "Loopback 127.0.0.1 control API via 0600 connection.json".into(),
        };
        let rb = B::of(
            "darkbloom-refresh-btn",
            pick(busy, "Checking…", "Refresh Local Service"),
            B::Ghost,
            s.locked || busy || !norm,
            cx.listener(|t, _, _, cx| t.refresh_darkbloom_state(cx)),
        );
        let hdr = UiSurface::bar()
            .justify_between()
            .child(heading("Apple Silicon Host", sub, cx).min_w_0())
            .child(B::pair(StatusPill::label(lbl, tone, cx), rb));
        UiSurface::col()
            .child(hdr)
            .child(render_view_blocks(
                inp.build_macos_blocks(),
                Self::exec_db_cmd,
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct DarkbloomUiSettings;
#[cfg(not(feature = "pack-p2p-serving"))]
impl DarkbloomUiSettings {
    pub fn load_readonly(_dir: &Path) -> Self {
        Self
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LeaseKind {
    Running(bool),
    Unavailable(u8),
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Debug, Clone)]
pub(crate) struct DarkbloomLease {
    pub kind: LeaseKind,
    pub badge: &'static str,
    pub detail: String,
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct DarkbloomModelEntry {
    pub id: String,
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct DarkbloomTelemetry {
    pub status: Option<Value>,
    pub models: Vec<DarkbloomModelEntry>,
}

#[cfg(not(feature = "pack-p2p-serving"))]
#[derive(Default)]
pub(crate) struct DarkbloomState {
    pub probe: WorkAsyncSlot,
    pub auto_refresh_done: bool,
    pub has_completed_probe: bool,
    pub telemetry: DarkbloomTelemetry,
    pub connection_error: Option<(u16, String, String)>,
    pub stale_reason: Option<String>,
    pub active_local_benchmark: Option<String>,
}

#[cfg(not(feature = "pack-p2p-serving"))]
impl DarkbloomState {
    pub fn from_loaded_settings(
        _s: DarkbloomUiSettings,
        active_local_benchmark: Option<String>,
    ) -> Self {
        Self {
            active_local_benchmark,
            ..Default::default()
        }
    }
    pub fn cancel_in_flight(&mut self) -> u64 {
        self.probe.cancel()
    }
    pub fn clear_pending_confirmations(&mut self) {}
    pub fn on_break_ui_enter(&mut self) {}
    pub fn on_break_ui_exit(&mut self, _locked: bool, _dir: Option<&Path>) {}
    pub fn is_live_connected(&self) -> bool {
        false
    }
    pub fn on_posture_change(&mut self, _s: &AppSession, _down: bool, _drift: bool) {
        let _ = (&self.active_local_benchmark, &self.telemetry.models);
    }
    pub fn empty_copy(
        &self,
        _caps: &PlatformCapabilities,
        l: &DarkbloomLease,
    ) -> (&'static str, String) {
        (l.badge, l.detail.clone())
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
pub(crate) fn darkbloom_model_to_work_row(m: &DarkbloomModelEntry) -> WorkItemRow {
    WorkItemRow::base(WorkTabId::Darkbloom, m.id.clone())
}
#[cfg(not(feature = "pack-p2p-serving"))]
pub(crate) fn probe_darkbloom_running_blocking(
    _dir: &Path,
    _home: &Path,
    _ctx: &DomainMcpCallContext,
) -> bool {
    false
}
#[cfg(not(feature = "pack-p2p-serving"))]
pub(crate) fn teardown_darkbloom_for_posture_blocking(_home: &Path, _stop_all: bool) {}

#[cfg(not(feature = "pack-p2p-serving"))]
impl WorkWorkbenchView {
    pub(crate) fn detect_fg_preemption(&self) -> Option<(&'static str, String)> {
        None
    }
    pub(crate) fn live_darkbloom_lease_state(&self) -> DarkbloomLease {
        let _ = LeaseKind::Running(false);
        DarkbloomLease {
            kind: LeaseKind::Unavailable(0),
            badge: "Pack Disabled",
            detail: "Enable the `pack-p2p-serving` feature to use Darkbloom.".into(),
        }
    }
    pub(crate) fn maybe_auto_refresh_darkbloom(&mut self, _s: &AppSession, _cx: &mut Cx) {}
    pub(crate) fn maybe_auto_refresh_darkbloom_from_session(&mut self, _cx: &mut Cx) {}
    pub(crate) fn refresh_darkbloom_state(&mut self, _cx: &mut Cx) {}
    pub(crate) fn render_darkbloom_panel(&self, _s: &AppSession, cx: &mut Cx) -> AnyElement {
        UiSurface::card("darkbloom-pack-disabled", cx)
            .child(
                EmptyState::new(
                    "darkbloom-pack-disabled-empty",
                    "P2P Serving & Swarm Pack Not Installed",
                    "Enable the `pack-p2p-serving` feature to monitor and control Darkbloom.",
                )
                .render(cx),
            )
            .into_any_element()
    }
}
